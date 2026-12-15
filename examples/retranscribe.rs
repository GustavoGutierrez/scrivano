//! Transcribes a recording again with the current pipeline (speech windows, no
//! repetition loops) and compares it with the stored transcript.
//!
//! ```text
//! cargo run --release --example retranscribe -- \
//!     --db ~/.config/Scrivano/recordings.db --recording 31 \
//!     --model ~/models/ggml-large-v3-turbo-q5_0.bin [--glossary "A, B"] [--apply]
//! ```
//!
//! Without `--apply` nothing is written. With it, the database is copied first to
//! `<db>.bak-<timestamp>`, the segments are replaced (the transcript revision goes up, so
//! notes made from the old text are marked out of date), the transcript mirror is
//! rewritten and the user's edits are put back on the matching new segments. Close
//! Scrivano before applying.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use anyhow::{bail, Context, Result};

use scrivano::capture::assemble::read_track_16k;
use scrivano::database::{Database, NewSegment, TranscriptSegment as StoredSegment};
use scrivano::notebook::worker::{whisper_samples, write_transcript_mirror};
use scrivano::processing::{merge_segments, tracks_of_recording, TrackSegment};
use scrivano::speech_regions::transcribe_windows;
use scrivano::transcription::{
    glossary_prompt, init_whisper, snap_starts_to_speech, transcribe_with_prompt,
    TranscriptionLanguage,
};

struct Args {
    db: PathBuf,
    recording: i64,
    model: String,
    glossary: String,
    apply: bool,
    gpu: bool,
}

fn parse_args() -> Result<Args> {
    let mut db = None;
    let mut recording = None;
    let mut model = None;
    let mut glossary = String::new();
    let mut apply = false;
    let mut gpu = false;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--db" => db = it.next().map(PathBuf::from),
            "--recording" => recording = it.next().and_then(|v| v.parse().ok()),
            "--model" => model = it.next(),
            "--glossary" => glossary = it.next().unwrap_or_default(),
            "--apply" => apply = true,
            "--gpu" => gpu = true,
            other => bail!("unknown argument: {other}"),
        }
    }
    Ok(Args {
        db: db.context("--db is required")?,
        recording: recording.context("--recording <id> is required")?,
        model: model.context("--model is required")?,
        glossary,
        apply,
        gpu,
    })
}

fn normalized(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Segments whose text appears more than twice, most repeated first.
fn top_repeats<'a>(texts: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<(usize, String)> {
    let mut counts: HashMap<(String, String), usize> = HashMap::new();
    for (track, text) in texts {
        *counts
            .entry((track.to_string(), text.to_string()))
            .or_default() += 1;
    }
    let mut top: Vec<(usize, String)> = counts
        .into_iter()
        .filter(|(_, n)| *n > 2)
        .map(|((track, text), n)| (n, format!("{track} | {text}")))
        .collect();
    top.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    top.truncate(15);
    top
}

fn excerpt(segments: &[TrackSegment], track: &str, from: f64, to: f64) {
    println!("--- {track} {from:.0}-{to:.0} s ---");
    for s in segments
        .iter()
        .filter(|s| s.track.key() == track && s.start_sec >= from && s.start_sec <= to)
    {
        println!("{:7.1}-{:7.1}  {}", s.start_sec, s.end_sec, s.text);
    }
}

/// Words shared by two texts, as a share of the longer one.
fn overlap(a: &str, b: &str) -> f64 {
    let a: Vec<String> = normalized(a).split(' ').map(str::to_string).collect();
    let b: Vec<String> = normalized(b).split(' ').map(str::to_string).collect();
    let shared = a.iter().filter(|w| b.contains(w)).count();
    shared as f64 / a.len().max(b.len()).max(1) as f64
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let db = Database::open(&args.db).context("open database")?;
    let before = db.get_segments_by_recording(args.recording)?;
    println!("stored: {} segments", before.len());
    for (n, line) in top_repeats(
        before
            .iter()
            .map(|s| (s.track.as_deref().unwrap_or("-"), s.text.as_str())),
    ) {
        println!("  {n:4}x {line}");
    }

    let tracks = tracks_of_recording(&db, args.recording)?;
    if tracks.is_empty() {
        bail!(
            "recording {} has no tracks (legacy recording)",
            args.recording
        );
    }
    let (ctx, backend) = init_whisper(&args.model, args.gpu)?;
    println!("whisper on {}", backend.label());
    let prompt = glossary_prompt(&args.glossary);
    let cancel = AtomicBool::new(false);
    let mut found = Vec::new();
    for track in &tracks {
        let input = read_track_16k(track, &cancel)?;
        let Some(audio) = whisper_samples(input, scrivano::voice_activity::detect_voice) else {
            println!("{}: silent, skipped", track.track.key());
            continue;
        };
        let speech: usize = audio
            .windows
            .iter()
            .flat_map(|w| &w.pieces)
            .map(|p| p.source.len())
            .sum();
        println!(
            "{}: {:.0} s of speech in {} windows (track {:.0} s)",
            track.track.key(),
            speech as f64 / 16_000.0,
            audio.windows.len(),
            audio.samples.len() as f64 / 16_000.0
        );
        let started = std::time::Instant::now();
        let total = audio.windows.len();
        let mut segments = transcribe_windows(&audio.samples, 16_000, &audio.windows, |i, w| {
            if i % 10 == 0 {
                eprintln!("  window {}/{total} ({:.0?})", i + 1, started.elapsed());
            }
            transcribe_with_prompt(
                &ctx,
                w,
                TranscriptionLanguage::Spanish,
                prompt.as_deref(),
                |_| {},
                None,
            )
            .map(|(_, segments)| segments)
        })?;
        snap_starts_to_speech(&mut segments, &audio.samples, 16_000);
        println!(
            "{}: {} segments in {:.0?}",
            track.track.key(),
            segments.len(),
            started.elapsed()
        );
        found.extend(segments.into_iter().map(|s| TrackSegment {
            track: track.track,
            start_sec: s.start_sec,
            end_sec: s.end_sec,
            text: s.text,
        }));
    }
    let merged = merge_segments(found);
    println!("new: {} segments", merged.len());
    for (n, line) in top_repeats(merged.iter().map(|s| (s.track.key(), s.text.as_str()))) {
        println!("  {n:4}x {line}");
    }
    excerpt(&merged, "system", 860.0, 1090.0);
    excerpt(&merged, "mic", 40.0, 110.0);

    let edits: Vec<&StoredSegment> = before.iter().filter(|s| s.edited_text.is_some()).collect();
    if !args.apply {
        println!(
            "dry run: nothing written ({} user edits would be carried over)",
            edits.len()
        );
        return Ok(());
    }

    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let backup = PathBuf::from(format!("{}.bak-{stamp}", args.db.display()));
    drop(db);
    std::fs::copy(&args.db, &backup).context("back up database")?;
    println!("backup: {}", backup.display());
    let db = Database::open(&args.db).context("reopen database")?;
    let rows: Vec<NewSegment<'_>> = merged
        .iter()
        .map(|s| NewSegment {
            start_sec: s.start_sec,
            end_sec: s.end_sec,
            text: &s.text,
            track: Some(s.track.key()),
            speaker_label: Some(s.track.speaker_label()),
        })
        .collect();
    db.replace_segments(args.recording, &rows)?;
    let after = db.get_segments_by_recording(args.recording)?;
    for edit in edits {
        let Some(edited) = edit.edited_text.as_deref() else {
            continue;
        };
        let best = after
            .iter()
            .filter(|s| s.track == edit.track && (s.start_sec - edit.start_sec).abs() <= 2.0)
            .map(|s| (overlap(&s.text, &edit.text), s))
            .filter(|(score, _)| *score >= 0.5)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        match best {
            Some((_, target)) => {
                db.update_segment_text(target.id, Some(edited))?;
                println!(
                    "edit kept: {:.1} s \"{}\" -> \"{edited}\"",
                    target.start_sec, target.text
                );
            }
            None => println!(
                "edit NOT carried over: {:.1} s \"{}\" -> \"{edited}\"",
                edit.start_sec, edit.text
            ),
        }
    }
    write_transcript_mirror(&db, args.recording)?;
    println!("applied: {} segments written", after.len());
    Ok(())
}
