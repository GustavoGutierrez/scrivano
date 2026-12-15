//! Splits a transcript segment where the speaker set of a Google Meet call changes, at
//! the word boundary closest to each change (pure; Whisper's word times come in as
//! [`WordTiming`]s, the speaker timeline as [`SpeakerEvent`]s).
//!
//! Rules:
//! - No timeline, no change inside the segment, or no word times → the segment as is.
//! - Each change inside the segment cuts before the word whose start is closest to it
//!   (ties: the earlier word).
//! - Pieces shorter than [`MIN_PIECE_SECS`] or without text are merged into their
//!   neighbour (the previous one; the next one for the first piece).
//! - Neighbouring pieces that get the same speaker set (see
//!   [`crate::meeting::assign_speakers`]) are merged again: a cut only stays where the
//!   label changes.
//! - When one piece is left, the original segment comes back unchanged.

use crate::meeting::{assign_speakers, set_change_offsets, SpeakerEvent};
use crate::transcription::WordTiming;

/// Shortest piece a split may create, in seconds.
pub const MIN_PIECE_SECS: f64 = 0.5;

/// One piece of a segment, in the same time base as the segment.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub start_sec: f64,
    pub end_sec: f64,
    pub text: String,
}

/// A piece as a range of words: `words[from..to]`, from `start` to `end`.
#[derive(Debug, Clone, Copy)]
struct Span {
    from: usize,
    to: usize,
    start: f64,
    end: f64,
}

fn text_of(words: &[WordTiming]) -> String {
    words
        .iter()
        .map(|w| w.text.as_str())
        .collect::<String>()
        .trim()
        .to_string()
}

/// See the module documentation.
pub fn split_at_speaker_changes(
    start_sec: f64,
    end_sec: f64,
    text: &str,
    words: &[WordTiming],
    events: &[SpeakerEvent],
) -> Vec<Piece> {
    let whole = || {
        vec![Piece {
            start_sec,
            end_sec,
            text: text.to_string(),
        }]
    };
    let timed = words
        .iter()
        .all(|w| w.start_sec.is_finite() && w.end_sec.is_finite());
    if events.is_empty()
        || words.len() < 2
        || !timed
        || !(start_sec.is_finite() && end_sec.is_finite())
        || end_sec <= start_sec
        || text_of(words).is_empty()
    {
        return whole();
    }
    let changes: Vec<f64> = set_change_offsets(events)
        .into_iter()
        .filter(|c| *c > start_sec && *c < end_sec)
        .collect();
    if changes.is_empty() {
        return whole();
    }
    // Boundary before word i (1..n): where that word starts, inside the segment.
    let boundary = |i: usize| words[i].start_sec.clamp(start_sec, end_sec);
    let mut cuts: Vec<usize> = changes
        .iter()
        .map(|&change| {
            (1..words.len())
                .min_by(|&a, &b| {
                    (boundary(a) - change)
                        .abs()
                        .total_cmp(&(boundary(b) - change).abs())
                })
                .unwrap_or(1)
        })
        .collect();
    cuts.sort_unstable();
    cuts.dedup();

    let mut spans: Vec<Span> = Vec::with_capacity(cuts.len() + 1);
    let mut from = 0;
    for &cut in cuts.iter().chain(std::iter::once(&words.len())) {
        spans.push(Span {
            from,
            to: cut,
            start: if from == 0 { start_sec } else { boundary(from) },
            end: if cut == words.len() {
                end_sec
            } else {
                boundary(cut)
            },
        });
        from = cut;
    }

    // Too short or empty pieces join a neighbour.
    while spans.len() > 1 {
        let Some(i) = spans.iter().position(|s| {
            s.end - s.start < MIN_PIECE_SECS || text_of(&words[s.from..s.to]).is_empty()
        }) else {
            break;
        };
        let j = if i == 0 { 1 } else { i - 1 };
        let (a, b) = (i.min(j), i.max(j));
        spans[a] = Span {
            from: spans[a].from,
            to: spans[b].to,
            start: spans[a].start,
            end: spans[b].end,
        };
        spans.remove(b);
    }

    // Cuts only stay where the speaker set changes.
    let ranges: Vec<(f64, f64)> = spans.iter().map(|s| (s.start, s.end)).collect();
    let labels = assign_speakers(&ranges, events);
    let mut merged: Vec<(Span, Option<Vec<String>>)> = Vec::new();
    for (span, label) in spans.into_iter().zip(labels) {
        match merged.last_mut() {
            Some((last, last_label)) if *last_label == label => {
                last.to = span.to;
                last.end = span.end;
            }
            _ => merged.push((span, label)),
        }
    }
    if merged.len() < 2 {
        return whole();
    }
    merged
        .into_iter()
        .map(|(s, _)| Piece {
            start_sec: s.start,
            end_sec: s.end,
            text: text_of(&words[s.from..s.to]),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(start: f64, end: f64, text: &str) -> WordTiming {
        WordTiming {
            start_sec: start,
            end_sec: end,
            text: text.to_string(),
        }
    }

    fn ev(offset_sec: f64, names: &[&str]) -> SpeakerEvent {
        SpeakerEvent {
            offset_sec,
            names: names.iter().map(|n| n.to_string()).collect(),
        }
    }

    /// "Hola a todos. Gracias Ana, empiezo yo." over 0–6 s.
    fn words() -> Vec<WordTiming> {
        vec![
            word(0.0, 0.5, " Hola"),
            word(0.5, 0.8, " a"),
            word(0.8, 1.6, " todos."),
            word(2.0, 2.6, " Gracias"),
            word(2.6, 3.0, " Ana,"),
            word(3.2, 4.0, " empiezo"),
            word(4.0, 5.8, " yo."),
        ]
    }

    const TEXT: &str = "Hola a todos. Gracias Ana, empiezo yo.";

    fn pieces(events: &[SpeakerEvent]) -> Vec<(f64, f64, String)> {
        split_at_speaker_changes(0.0, 6.0, TEXT, &words(), events)
            .into_iter()
            .map(|p| (p.start_sec, p.end_sec, p.text))
            .collect()
    }

    fn unchanged() -> Vec<(f64, f64, String)> {
        vec![(0.0, 6.0, TEXT.to_string())]
    }

    #[test]
    fn a_change_inside_the_segment_cuts_at_the_closest_word_boundary() {
        // Luis takes over at 1.9 s: the closest boundary is " Gracias" (2.0).
        let events = [ev(0.0, &["Ana"]), ev(1.9, &["Luis"])];
        assert_eq!(
            pieces(&events),
            vec![
                (0.0, 2.0, "Hola a todos.".to_string()),
                (2.0, 6.0, "Gracias Ana, empiezo yo.".to_string()),
            ]
        );
    }

    #[test]
    fn several_changes_give_several_pieces_and_sets_count_as_speakers() {
        let events = [
            ev(0.0, &["Ana"]),
            ev(2.1, &["Luis", "Marta"]),
            ev(3.3, &["Ana"]),
        ];
        assert_eq!(
            pieces(&events),
            vec![
                (0.0, 2.0, "Hola a todos.".to_string()),
                (2.0, 3.2, "Gracias Ana,".to_string()),
                (3.2, 6.0, "empiezo yo.".to_string()),
            ]
        );
    }

    #[test]
    fn no_timeline_no_change_or_no_words_keep_the_segment() {
        assert_eq!(pieces(&[]), unchanged());
        // The only change is before the segment.
        assert_eq!(pieces(&[ev(-1.0, &["Ana"])]), unchanged());
        // Same set again (another order) is not a change.
        assert_eq!(
            pieces(&[ev(0.0, &["Ana", "Luis"]), ev(3.0, &["Luis", "Ana"])]),
            unchanged()
        );
        let events = [ev(0.0, &["Ana"]), ev(3.0, &["Luis"])];
        assert_eq!(
            split_at_speaker_changes(0.0, 6.0, TEXT, &[], &events),
            vec![Piece {
                start_sec: 0.0,
                end_sec: 6.0,
                text: TEXT.into()
            }]
        );
        let untimed = vec![word(f64::NAN, 1.0, " a"), word(1.0, 2.0, " b")];
        assert_eq!(
            split_at_speaker_changes(0.0, 6.0, TEXT, &untimed, &events).len(),
            1
        );
    }

    #[test]
    fn short_pieces_are_merged_into_their_neighbour() {
        // Luis only for 0.3 s at the very start: the 0.5 s piece "Hola" is too short
        // (0–0.5 s is not shorter, so make the first word tiny).
        let mut ws = words();
        ws[0] = word(0.0, 0.2, " Hola");
        ws[1] = word(0.2, 0.8, " a");
        let events = [ev(0.0, &["Luis"]), ev(0.25, &["Ana"])];
        let got = split_at_speaker_changes(0.0, 6.0, TEXT, &ws, &events);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].text, TEXT);
        // A change near the end that leaves 0.2 s is merged back too.
        let late = [ev(0.0, &["Ana"]), ev(5.9, &["Luis"])];
        assert_eq!(pieces(&late), unchanged());
    }

    #[test]
    fn pieces_with_the_same_label_join_again() {
        // A short burst of Luis that the cut cannot isolate: both sides are mostly Ana.
        let events = [ev(0.0, &["Ana"]), ev(2.9, &["Luis"]), ev(3.1, &["Ana"])];
        assert_eq!(pieces(&events), unchanged());
    }

    #[test]
    fn nobody_speaking_is_a_label_too() {
        // Ana until 2 s, then nobody (Meet saw no ring): the rest keeps the channel label.
        let events = [ev(0.0, &["Ana"]), ev(2.0, &[])];
        assert_eq!(
            pieces(&events),
            vec![
                (0.0, 2.0, "Hola a todos.".to_string()),
                (2.0, 6.0, "Gracias Ana, empiezo yo.".to_string()),
            ]
        );
    }
}
