//! Speech regions of a track and the short Whisper windows built from them.
//!
//! Sending a whole track (often 40+ minutes) to one Whisper call let whisper.cpp feed
//! each 30 s window the text of the previous one. On a near-silent stretch it invented
//! a phrase ("Si usted quiere hacer un poco de tiempo.") and then repeated it for minutes,
//! even over real speech that followed. Here the silence is cut out first: only the
//! stretches with speech are packed, in order, into windows of at most one Whisper window
//! (30 s), and each window is transcribed by its own call, so no text carries over.
//!
//! # Voice gate
//!
//! The energy regions alone are not enough. On a track with almost no sound (the system
//! track of a meeting nobody spoke in, a microphone picking up room noise) the relative
//! threshold collapses to its floor, so Meet's join chime or a fan becomes a "region",
//! and Whisper invents text for it: "Gracias por ver el video.", "¡Suscríbete al
//! canal!", "Sous-titrage Société Radio-Canada", or "Gracias." every 30 s. Each region is
//! therefore checked by the bundled Silero VAD ([`crate::voice_activity`]), run on the
//! raw track: a region is kept, whole, only when the VAD hears at least 0.1 s of voice
//! inside it, and dropped otherwise. Regions are not cut to the VAD's boundaries, so
//! the padding that protects first and last syllables survives.
//!
//! Filtering Whisper's own output was rejected: the invented phrases come out with high
//! confidence (average token probability around 0.9) and a no-speech probability of 0,
//! the same as real speech, and a blocklist of phrases would never be complete. When the
//! VAD cannot run, every energy region is transcribed, as before the gate existed.

use std::ops::Range;

use crate::transcription::TranscriptSegment;

/// How speech is told apart from silence in a track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionConfig {
    /// Length of the frames whose level is measured.
    pub frame_ms: u32,
    /// A frame is speech when it is no more than this many dB below the track's loud
    /// speech (the 95th percentile of the frame levels).
    pub relative_db: f32,
    /// Lowest speech threshold, whatever the track's level (dBFS).
    pub floor_min_db: f32,
    /// Highest speech threshold, so quiet voices on a loud track still count (dBFS).
    pub floor_max_db: f32,
    /// Pauses shorter than this stay inside one region.
    pub merge_gap_s: f32,
    /// Audio kept before and after each region, so first and last syllables survive.
    pub pad_s: f32,
    /// Regions with less speech than this are clicks or breaths and are dropped.
    pub min_voiced_s: f32,
    /// Longest region before padding; longer ones are split at their quietest frame.
    pub max_region_s: f32,
}

impl Default for RegionConfig {
    /// Measured on a 42-minute two-track meeting (30 ms frames): silence sits at -75 to
    /// -93 dBFS, microphone speech at -22 to -38 and system speech at -10 to -27. The
    /// loudest 5 % of the frames is -26.6 (microphone) and -16.2 (system), so 35 dB below
    /// it gives -61.6 (clamped to -60) and -51.2: both well above the silence and well
    /// below the speech. Regions stay under 28 s so that, padded, a region fits in one
    /// 30 s Whisper window.
    fn default() -> Self {
        Self {
            frame_ms: 30,
            relative_db: 35.0,
            floor_min_db: -60.0,
            floor_max_db: -40.0,
            merge_gap_s: 1.5,
            pad_s: 0.3,
            min_voiced_s: 0.3,
            max_region_s: 28.0,
        }
    }
}

/// Longest audio in one Whisper call: whisper.cpp decodes in 30 s windows, and only a
/// call longer than one window feeds the previous window's text forward.
pub const WINDOW_SECONDS: f32 = 30.0;

/// Silence put between two packed regions so Whisper hears them as separate phrases.
pub const JOIN_SILENCE_SECONDS: f32 = 0.5;

/// RMS level of every frame in dBFS.
fn frame_levels(samples: &[f32], frame: usize) -> Vec<f32> {
    samples
        .chunks(frame.max(1))
        .map(|chunk| {
            let power = chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32;
            10.0 * (power + 1e-12).log10()
        })
        .collect()
}

/// Level above which a frame counts as speech.
pub fn speech_threshold_db(levels: &[f32], cfg: &RegionConfig) -> f32 {
    if levels.is_empty() {
        return cfg.floor_min_db;
    }
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    // Nearest-rank 95th percentile.
    let rank = ((sorted.len() as f32 * 0.95).ceil() as usize).clamp(1, sorted.len());
    let loud = sorted[rank - 1];
    (loud - cfg.relative_db).clamp(cfg.floor_min_db, cfg.floor_max_db)
}

/// Sample ranges of `samples` (at `rate` Hz) that contain speech, in order and without
/// overlap. Measure the raw track, before any gain: amplified silence looks like speech.
pub fn speech_regions(samples: &[f32], rate: u32, cfg: &RegionConfig) -> Vec<Range<usize>> {
    if samples.is_empty() || rate == 0 {
        return Vec::new();
    }
    let frame = ((rate as usize * cfg.frame_ms as usize) / 1000).max(1);
    let frame_s = frame as f32 / rate as f32;
    let levels = frame_levels(samples, frame);
    let threshold = speech_threshold_db(&levels, cfg);
    let frames_for = |s: f32| (s / frame_s).round() as usize;

    // Voiced runs, as frame ranges, joined across short pauses.
    let mut runs: Vec<(Range<usize>, usize)> = Vec::new();
    for (i, level) in levels.iter().enumerate() {
        if *level < threshold {
            continue;
        }
        match runs.last_mut() {
            Some((run, voiced)) if i - run.end < frames_for(cfg.merge_gap_s) => {
                run.end = i + 1;
                *voiced += 1;
            }
            _ => runs.push((i..i + 1, 1)),
        }
    }
    let min_voiced = frames_for(cfg.min_voiced_s);
    let max_frames = frames_for(cfg.max_region_s).max(2);
    let mut regions: Vec<Range<usize>> = Vec::new();
    for (run, _) in runs.into_iter().filter(|(_, voiced)| *voiced >= min_voiced) {
        split_long(run, max_frames, &levels, &mut regions);
    }

    // Frames to samples, padded, clamped to the track and without overlap.
    let pad = (cfg.pad_s * rate as f32) as usize;
    let mut out: Vec<Range<usize>> = Vec::with_capacity(regions.len());
    for region in regions {
        let mut start = (region.start * frame).saturating_sub(pad);
        let end = (region.end * frame + pad).min(samples.len());
        if let Some(prev) = out.last() {
            start = start.max(prev.end);
        }
        if start < end {
            out.push(start..end);
        }
    }
    out
}

/// Pushes `run` (frames) into `out`, cut at its quietest frame in the second half of
/// every `max` frames so no piece is longer than `max`.
fn split_long(mut run: Range<usize>, max: usize, levels: &[f32], out: &mut Vec<Range<usize>>) {
    while run.len() > max {
        let from = run.start + max / 2;
        let to = run.start + max;
        let cut = (from..to)
            .min_by(|a, b| levels[*a].total_cmp(&levels[*b]))
            .unwrap_or(to);
        out.push(run.start..cut);
        run.start = cut + 1;
    }
    if !run.is_empty() {
        out.push(run);
    }
}

/// One region placed in a packed window.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// Samples of the track.
    pub source: Range<usize>,
    /// Where they start in the window.
    pub packed_start: usize,
}

/// Regions packed back to back (with [`JOIN_SILENCE_SECONDS`] between them) into the
/// audio of one Whisper call.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub pieces: Vec<Piece>,
    /// Length of the packed audio in samples.
    pub len: usize,
}

impl Window {
    /// The packed audio: each region's samples, separated by silence.
    pub fn audio(&self, samples: &[f32]) -> Vec<f32> {
        let mut audio = vec![0.0; self.len];
        for piece in &self.pieces {
            let source = piece.source.start.min(samples.len())..piece.source.end.min(samples.len());
            let at = piece.packed_start;
            audio[at..at + source.len()].copy_from_slice(&samples[source]);
        }
        audio
    }

    /// Track time (seconds) of a time in the packed audio. Times in the silence between
    /// two regions belong to the end of the earlier one.
    pub fn source_time(&self, packed_sec: f64, rate: u32) -> f64 {
        let rate = f64::from(rate.max(1));
        let packed = (packed_sec.max(0.0) * rate) as usize;
        let Some(piece) = self
            .pieces
            .iter()
            .rev()
            .find(|p| p.packed_start <= packed)
            .or(self.pieces.first())
        else {
            return packed_sec;
        };
        let offset = packed
            .saturating_sub(piece.packed_start)
            .min(piece.source.len());
        (piece.source.start + offset) as f64 / rate
    }
}

/// Packs `regions` in order into windows of at most `max_len` samples, with `join`
/// samples of silence between two regions. A region longer than `max_len` gets a window
/// of its own.
pub fn pack_windows(regions: &[Range<usize>], max_len: usize, join: usize) -> Vec<Window> {
    let mut windows: Vec<Window> = Vec::new();
    for region in regions.iter().filter(|r| !r.is_empty()) {
        if let Some(window) = windows.last_mut() {
            let at = window.len + join;
            if at + region.len() <= max_len {
                window.pieces.push(Piece {
                    source: region.clone(),
                    packed_start: at,
                });
                window.len = at + region.len();
                continue;
            }
        }
        windows.push(Window {
            pieces: vec![Piece {
                source: region.clone(),
                packed_start: 0,
            }],
            len: region.len(),
        });
    }
    windows
}

/// Text used to compare segments: lower case, letters and digits only.
fn normalized(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Removes Whisper's repetition loops: a segment whose text (ignoring case and
/// punctuation) is the same as the segment just before it, starting less than `max_gap_s`
/// after that one ends, is dropped. A loop of 160 copies becomes its first copy; the same
/// words said again later in the meeting stay. Segments must be in order.
pub fn collapse_repetitions(
    segments: Vec<TranscriptSegment>,
    max_gap_s: f64,
) -> Vec<TranscriptSegment> {
    let mut out: Vec<TranscriptSegment> = Vec::with_capacity(segments.len());
    // The previous segment seen (kept or dropped): a loop is judged copy by copy.
    let mut previous: Option<(String, f64)> = None;
    for segment in segments {
        let key = normalized(&segment.text);
        let repeat = previous
            .as_ref()
            .is_some_and(|(text, end)| *text == key && segment.start_sec - end < max_gap_s);
        previous = Some((key, segment.end_sec));
        if !repeat {
            out.push(segment);
        }
    }
    out
}

/// Gap under which two equal consecutive segments are one loop.
pub const REPEAT_GAP_SECONDS: f64 = 3.0;

/// Transcribes the speech of one track: each window goes to `run` (its index and its
/// packed audio), the segments come back in track time, sorted, without repetition loops.
pub fn transcribe_windows<E>(
    samples: &[f32],
    rate: u32,
    windows: &[Window],
    mut run: impl FnMut(usize, &[f32]) -> Result<Vec<TranscriptSegment>, E>,
) -> Result<Vec<TranscriptSegment>, E> {
    let mut segments = Vec::new();
    for (i, window) in windows.iter().enumerate() {
        let audio = window.audio(samples);
        for segment in run(i, &audio)? {
            let start_sec = window.source_time(segment.start_sec, rate);
            let end_sec = window.source_time(segment.end_sec, rate).max(start_sec);
            let words = segment
                .words
                .iter()
                .map(|w| w.mapped(|t| window.source_time(t, rate)))
                .collect();
            segments.push(TranscriptSegment {
                start_sec,
                end_sec,
                text: segment.text,
                words,
            });
        }
    }
    segments.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    Ok(collapse_repetitions(segments, REPEAT_GAP_SECONDS))
}

/// Windows for a whole track: its speech regions packed into 30 s Whisper windows.
/// `raw` is the track before gain; the windows' sample ranges apply to the prepared
/// samples too, since preparing does not move audio in time.
///
/// `voice` holds the spans where the VAD heard a voice (`None` when it is unavailable):
/// a region is kept, whole, only when at least
/// [`MIN_VOICE_OVERLAP_SECONDS`](crate::voice_activity::MIN_VOICE_OVERLAP_SECONDS) of
/// voice overlaps it.
pub fn plan_windows(raw: &[f32], rate: u32, voice: Option<&[Range<usize>]>) -> Vec<Window> {
    let mut regions = speech_regions(raw, rate, &RegionConfig::default());
    if let Some(voice) = voice {
        let min_overlap =
            (crate::voice_activity::MIN_VOICE_OVERLAP_SECONDS * rate as f32).round() as usize;
        regions = crate::voice_activity::keep_voiced_regions(&regions, voice, min_overlap);
    }
    let max_len = (WINDOW_SECONDS * rate as f32) as usize;
    let join = (JOIN_SILENCE_SECONDS * rate as f32) as usize;
    pack_windows(&regions, max_len, join)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 16_000;

    fn secs(s: f32) -> usize {
        (s * RATE as f32) as usize
    }

    /// `secs` of a 220 Hz tone at `dbfs` RMS.
    fn tone(dbfs: f32, seconds: f32) -> Vec<f32> {
        let amp = 10f32.powf(dbfs / 20.0) * std::f32::consts::SQRT_2;
        (0..secs(seconds))
            .map(|i| amp * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / RATE as f32).sin())
            .collect()
    }

    /// Low noise standing in for a quiet room (about -85 dBFS).
    fn quiet(seconds: f32) -> Vec<f32> {
        tone(-85.0, seconds)
    }

    fn track(parts: &[(bool, f32)]) -> Vec<f32> {
        parts
            .iter()
            .flat_map(|&(speech, s)| if speech { tone(-25.0, s) } else { quiet(s) })
            .collect()
    }

    fn seg(start: f64, end: f64, text: &str) -> TranscriptSegment {
        TranscriptSegment {
            start_sec: start,
            end_sec: end,
            text: text.to_string(),
            ..Default::default()
        }
    }

    fn close(a: usize, b: usize) -> bool {
        a.abs_diff(b) <= secs(0.03)
    }

    #[test]
    fn silence_has_no_speech() {
        let cfg = RegionConfig::default();
        assert!(speech_regions(&quiet(20.0), RATE, &cfg).is_empty());
        assert!(speech_regions(&vec![0.0; secs(5.0)], RATE, &cfg).is_empty());
        assert!(speech_regions(&[], RATE, &cfg).is_empty());
    }

    #[test]
    fn threshold_follows_the_loud_speech_within_bounds() {
        let cfg = RegionConfig::default();
        let mut levels = vec![-85.0; 90];
        levels.extend(vec![-16.0; 10]);
        assert!((speech_threshold_db(&levels, &cfg) - -51.0).abs() < 0.5);
        let soft: Vec<f32> = vec![-30.0; 100];
        assert_eq!(speech_threshold_db(&soft, &cfg), -60.0);
        let loud: Vec<f32> = vec![-1.0; 100];
        assert_eq!(speech_threshold_db(&loud, &cfg), -40.0);
    }

    #[test]
    fn a_burst_becomes_one_padded_region() {
        let samples = track(&[(false, 5.0), (true, 2.0), (false, 5.0)]);
        let regions = speech_regions(&samples, RATE, &RegionConfig::default());
        assert_eq!(regions.len(), 1);
        assert!(close(regions[0].start, secs(4.7)), "{regions:?}");
        assert!(close(regions[0].end, secs(7.3)), "{regions:?}");
    }

    #[test]
    fn a_short_pause_stays_inside_the_region() {
        let samples = track(&[
            (false, 2.0),
            (true, 2.0),
            (false, 1.0),
            (true, 2.0),
            (false, 2.0),
        ]);
        let regions = speech_regions(&samples, RATE, &RegionConfig::default());
        assert_eq!(regions.len(), 1, "{regions:?}");
    }

    #[test]
    fn a_long_pause_separates_regions() {
        let samples = track(&[
            (false, 2.0),
            (true, 2.0),
            (false, 4.0),
            (true, 2.0),
            (false, 2.0),
        ]);
        let regions = speech_regions(&samples, RATE, &RegionConfig::default());
        assert_eq!(regions.len(), 2, "{regions:?}");
        assert!(regions[0].end <= regions[1].start);
    }

    #[test]
    fn clicks_are_dropped() {
        let samples = track(&[(false, 3.0), (true, 0.1), (false, 3.0)]);
        assert!(speech_regions(&samples, RATE, &RegionConfig::default()).is_empty());
    }

    #[test]
    fn long_speech_is_split_into_window_sized_regions() {
        // 70 s of speech with brief dips every 10 s.
        let mut parts = Vec::new();
        for _ in 0..7 {
            parts.push((true, 9.9));
            parts.push((false, 0.1));
        }
        let samples = track(&parts);
        let regions = speech_regions(&samples, RATE, &RegionConfig::default());
        assert!(regions.len() >= 3, "{regions:?}");
        for r in &regions {
            assert!(r.len() <= secs(WINDOW_SECONDS), "{r:?}");
        }
        for pair in regions.windows(2) {
            assert!(pair[0].end <= pair[1].start, "{regions:?}");
        }
        let covered: usize = regions.iter().map(|r| r.len()).sum();
        assert!(covered >= secs(69.0), "speech lost: {covered}");
    }

    #[test]
    fn regions_at_the_edges_are_clamped() {
        let samples = track(&[(true, 1.0), (false, 3.0), (true, 1.0)]);
        let regions = speech_regions(&samples, RATE, &RegionConfig::default());
        assert_eq!(regions.first().map(|r| r.start), Some(0));
        assert_eq!(regions.last().map(|r| r.end), Some(samples.len()));
    }

    #[test]
    fn packing_fills_windows_in_order() {
        let regions = vec![
            0..secs(10.0),
            secs(20.0)..secs(30.0),
            secs(40.0)..secs(55.0),
        ];
        let windows = pack_windows(&regions, secs(30.0), secs(0.5));
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].pieces.len(), 2);
        assert_eq!(windows[0].pieces[1].packed_start, secs(10.5));
        assert_eq!(windows[0].len, secs(20.5));
        assert_eq!(windows[1].pieces[0].source, secs(40.0)..secs(55.0));
        assert_eq!(windows[1].len, secs(15.0));
        assert!(pack_windows(&[], secs(30.0), secs(0.5)).is_empty());
    }

    #[test]
    fn packed_audio_has_silence_between_regions() {
        let samples: Vec<f32> = (0..100).map(|i| i as f32).collect();
        let windows = pack_windows(&[10..13, 50..52], 100, 2);
        assert_eq!(
            windows[0].audio(&samples),
            vec![10.0, 11.0, 12.0, 0.0, 0.0, 50.0, 51.0]
        );
    }

    #[test]
    fn packed_times_map_back_to_the_track() {
        let windows = pack_windows(
            &[secs(100.0)..secs(105.0), secs(200.0)..secs(210.0)],
            secs(30.0),
            secs(0.5),
        );
        let w = &windows[0];
        assert!((w.source_time(0.0, RATE) - 100.0).abs() < 1e-6);
        assert!((w.source_time(2.0, RATE) - 102.0).abs() < 1e-6);
        // Inside the joining silence: the end of the first region.
        assert!((w.source_time(5.2, RATE) - 105.0).abs() < 1e-6);
        assert!((w.source_time(6.5, RATE) - 201.0).abs() < 1e-6);
        // Past the end: clamped to the last region's end.
        assert!((w.source_time(29.0, RATE) - 210.0).abs() < 1e-6);
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // voice spans
    fn the_voice_gate_keeps_only_regions_with_voice() {
        let samples = track(&[
            (false, 2.0),
            (true, 2.0),
            (false, 4.0),
            (true, 2.0),
            (false, 2.0),
        ]);
        // Without the gate (VAD unavailable): both regions.
        let ungated = plan_windows(&samples, RATE, None);
        assert_eq!(ungated[0].pieces.len(), 2);
        // Voice only during the second burst: the first region goes, the second stays whole.
        let voice = [secs(8.5)..secs(9.5)];
        let gated = plan_windows(&samples, RATE, Some(&voice));
        assert_eq!(gated.len(), 1);
        assert_eq!(gated[0].pieces.len(), 1);
        assert_eq!(gated[0].pieces[0].source, ungated[0].pieces[1].source);
        // A chime with no voice at all: nothing to transcribe.
        assert!(plan_windows(&samples, RATE, Some(&[])).is_empty());
        // A sliver of voice (under 0.1 s) does not keep a region.
        assert!(plan_windows(&samples, RATE, Some(&[secs(3.0)..secs(3.05)])).is_empty());
    }

    #[test]
    fn a_repetition_loop_collapses_to_its_first_copy() {
        let mut segments = vec![seg(870.0, 877.0, "Puede hacer cualquier cosa.")];
        for i in 0..160 {
            let t = 877.8 + f64::from(i);
            segments.push(seg(t, t + 1.0, "Si usted quiere hacer un poco de tiempo."));
        }
        segments.push(seg(1085.0, 1086.0, "Que eso es lo que oigo."));
        let out = collapse_repetitions(segments, REPEAT_GAP_SECONDS);
        let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Puede hacer cualquier cosa.",
                "Si usted quiere hacer un poco de tiempo.",
                "Que eso es lo que oigo."
            ]
        );
    }

    #[test]
    fn repeats_ignore_case_and_punctuation() {
        let segments = vec![
            seg(1.0, 2.0, "¿Cómo es?"),
            seg(2.0, 3.0, "cómo es"),
            seg(3.5, 4.0, "Cómo es..."),
        ];
        assert_eq!(collapse_repetitions(segments, REPEAT_GAP_SECONDS).len(), 1);
    }

    #[test]
    fn the_same_words_later_or_after_other_words_are_kept() {
        let segments = vec![
            seg(1.0, 2.0, "Gracias."),
            seg(60.0, 61.0, "Gracias."),
            seg(61.5, 62.0, "Bueno."),
            seg(62.5, 63.0, "Gracias."),
        ];
        assert_eq!(collapse_repetitions(segments, REPEAT_GAP_SECONDS).len(), 4);
    }

    #[test]
    fn windows_are_transcribed_in_track_time_without_loops() {
        let samples = vec![0.0f32; secs(300.0)];
        let windows = pack_windows(
            &[
                secs(10.0)..secs(14.0),
                secs(100.0)..secs(104.0),
                secs(200.0)..secs(230.0),
            ],
            secs(30.0),
            secs(0.5),
        );
        assert_eq!(windows.len(), 2);
        let mut seen = Vec::new();
        let result: Result<_, ()> = transcribe_windows(&samples, RATE, &windows, |i, audio| {
            seen.push((i, audio.len()));
            Ok(match i {
                0 => vec![
                    seg(0.5, 3.5, "Hola."),
                    seg(4.6, 7.0, "Hola."),
                    seg(4.6, 8.0, "Adiós."),
                ],
                _ => vec![seg(1.0, 2.0, "Fin.")],
            })
        });
        let out = result.unwrap_or_default();
        assert_eq!(seen, vec![(0, secs(8.5)), (1, secs(30.0))]);
        let summary: Vec<(i64, &str)> = out
            .iter()
            .map(|s| ((s.start_sec * 10.0).round() as i64, s.text.as_str()))
            .collect();
        // "Hola." at 10.5 s and again at 100.1 s: far apart, both kept.
        assert_eq!(
            summary,
            vec![
                (105, "Hola."),
                (1001, "Hola."),
                (1001, "Adiós."),
                (2010, "Fin.")
            ]
        );
    }

    #[test]
    fn a_failing_window_stops_the_track() {
        let samples = vec![0.0f32; secs(60.0)];
        let windows = pack_windows(
            &[0..secs(20.0), secs(30.0)..secs(55.0)],
            secs(30.0),
            secs(0.5),
        );
        let mut calls = 0;
        let result = transcribe_windows(&samples, RATE, &windows, |_, _| {
            calls += 1;
            Err::<Vec<TranscriptSegment>, _>("boom")
        });
        assert_eq!(result.err(), Some("boom"));
        assert_eq!(calls, 1);
    }
}
