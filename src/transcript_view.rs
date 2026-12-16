//! Pure helpers for the transcript tab: relative timestamps, accent-insensitive search
//! with highlight ranges, and the segment that is playing at a given position.

use std::ops::Range;

use crate::library_index::fold_char;

/// Relative timestamp of a transcript line: `mm:ss` below one hour, `h:mm:ss` above.
/// Negative or non-finite values show as `00:00`.
pub fn format_offset(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "00:00".to_string();
    }
    let total = secs as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Byte ranges of `text` where `query` appears, ignoring case and accents. The query is
/// trimmed; a blank query has no matches. Ranges never overlap and always fall on
/// character boundaries of `text`.
pub fn match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = query.trim().chars().flat_map(fold).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    // Folded characters of `text`, each with the byte range of its source character.
    let mut folded: Vec<(char, Range<usize>)> = Vec::with_capacity(text.len());
    for (start, c) in text.char_indices() {
        let end = start + c.len_utf8();
        folded.extend(fold(c).map(|f| (f, start..end)));
    }
    let mut ranges = Vec::new();
    let mut i = 0;
    while i + needle.len() <= folded.len() {
        let window = &folded[i..i + needle.len()];
        if window.iter().map(|(c, _)| *c).eq(needle.iter().copied()) {
            let start = window[0].1.start;
            let end = window[needle.len() - 1].1.end;
            if ranges.last().is_none_or(|r: &Range<usize>| r.end <= start) {
                ranges.push(start..end);
            }
            i += needle.len();
        } else {
            i += 1;
        }
    }
    ranges
}

/// `true` when a blank query or a match: segments shown while searching.
pub fn segment_matches(text: &str, query: &str) -> bool {
    query.trim().is_empty() || !match_ranges(text, query).is_empty()
}

/// Index of the segment playing at `position` (seconds): the last one that has started.
/// `starts` must be sorted ascending. `None` before the first segment.
pub fn active_segment(starts: &[f64], position: f64) -> Option<usize> {
    let started = starts.partition_point(|start| *start <= position);
    started.checked_sub(1)
}

/// Row of the transcript each timeline item (marked moment, chapter start) is drawn
/// above: the segment playing at its time, or the first segment for items before the
/// transcript starts. `starts` must be sorted ascending; `None` for every item when
/// there are no segments or the time is not finite.
pub fn anchor_rows(starts: &[f64], times: &[f64]) -> Vec<Option<usize>> {
    times
        .iter()
        .map(|t| {
            if starts.is_empty() || !t.is_finite() {
                None
            } else {
                Some(active_segment(starts, *t).unwrap_or(0))
            }
        })
        .collect()
}

/// Lowercase + accent folding of one character (lowercasing may yield several chars).
fn fold(c: char) -> impl Iterator<Item = char> {
    c.to_lowercase().map(fold_char)
}

#[cfg(test)]
mod tests {
    #[test]
    fn timeline_items_sit_above_the_segment_where_they_happen() {
        let starts = [0.0, 10.0, 20.0];
        assert_eq!(
            anchor_rows(&starts, &[-1.0, 0.0, 12.0, 20.0, 99.0, f64::NAN]),
            vec![Some(0), Some(0), Some(1), Some(2), Some(2), None]
        );
        assert_eq!(anchor_rows(&[], &[1.0]), vec![None]);
        assert!(anchor_rows(&starts, &[]).is_empty());
    }

    use super::*;

    #[test]
    fn offsets_use_mm_ss_below_an_hour() {
        assert_eq!(format_offset(0.0), "00:00");
        assert_eq!(format_offset(5.9), "00:05");
        assert_eq!(format_offset(65.0), "01:05");
        assert_eq!(format_offset(3599.9), "59:59");
    }

    #[test]
    fn offsets_use_h_mm_ss_from_one_hour() {
        assert_eq!(format_offset(3600.0), "1:00:00");
        assert_eq!(format_offset(3661.0), "1:01:01");
        assert_eq!(format_offset(36_000.0 + 59.0), "10:00:59");
    }

    #[test]
    fn offsets_never_go_negative_or_nan() {
        assert_eq!(format_offset(-3.0), "00:00");
        assert_eq!(format_offset(f64::NAN), "00:00");
        assert_eq!(format_offset(f64::INFINITY), "00:00");
    }

    #[test]
    fn matches_ignore_case_and_accents_and_map_to_original_bytes() {
        let text = "La Reunión de diseño, otra reunion";
        let ranges = match_ranges(text, "REUNION");
        assert_eq!(ranges.len(), 2);
        assert_eq!(&text[ranges[0].clone()], "Reunión");
        assert_eq!(&text[ranges[1].clone()], "reunion");
        let accented_query = match_ranges(text, "diséño");
        assert_eq!(&text[accented_query[0].clone()], "diseño");
    }

    #[test]
    fn blank_query_has_no_ranges_but_matches_every_segment() {
        assert!(match_ranges("hola", "   ").is_empty());
        assert!(segment_matches("hola", ""));
        assert!(segment_matches("Año nuevo", "ano"));
        assert!(!segment_matches("hola", "adiós"));
    }

    #[test]
    fn matches_do_not_overlap_and_handle_multibyte_text() {
        assert_eq!(match_ranges("aaaa", "aa"), vec![0..2, 2..4]);
        let text = "ññ ñ";
        let ranges = match_ranges(text, "n");
        assert_eq!(ranges.len(), 3);
        for r in ranges {
            assert_eq!(&text[r], "ñ");
        }
    }

    #[test]
    fn active_segment_is_the_last_started_one() {
        let starts = [0.0, 4.5, 10.0];
        assert_eq!(active_segment(&starts, 0.0), Some(0));
        assert_eq!(active_segment(&starts, 4.4), Some(0));
        assert_eq!(active_segment(&starts, 4.5), Some(1));
        assert_eq!(active_segment(&starts, 99.0), Some(2));
        assert_eq!(active_segment(&[2.0, 3.0], 1.0), None);
        assert_eq!(active_segment(&[], 1.0), None);
    }
}
