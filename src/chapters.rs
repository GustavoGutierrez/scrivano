//! Chapters of a recording from Google Meet's screen sharing: "Ana presents 10:05–10:22".
//! Pure functions over [`crate::meeting::PresentationEvent`]s (stored by the browser
//! bridge while the recording runs), used by the transcript view, the recording detail,
//! the AI notes context and the exports.
//!
//! Participant join/leave chapters are not built: the app keeps only the current
//! participant list of a meeting, with no times.

use crate::meeting::PresentationEvent;
use crate::transcript_view::format_offset;

/// Shortest chapter kept (shorter ones are flicker the extension did not filter).
pub const MIN_CHAPTER_SECS: f64 = 1.0;

/// One stretch of the recording in which someone presented.
#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub start_sec: f64,
    pub end_sec: f64,
    /// Who presented; `None` when the extension could not read the name.
    pub presenter: Option<String>,
}

/// Chapters from presentation changes, in time order, within `0..until_sec` (the useful
/// length of the recording).
///
/// - A start opens a chapter; a stop closes it.
/// - A start while someone else presents closes the previous chapter there (Meet shows
///   one presentation in front; the latest wins). A repeated start of the same presenter
///   continues the chapter.
/// - A presentation still running when the recording ends closes at `until_sec`.
/// - Blank names count as unknown; chapters shorter than [`MIN_CHAPTER_SECS`] and
///   events that are not finite are dropped.
pub fn chapters(events: &[PresentationEvent], until_sec: f64) -> Vec<Chapter> {
    if !until_sec.is_finite() || until_sec <= 0.0 {
        return Vec::new();
    }
    let mut sorted: Vec<&PresentationEvent> =
        events.iter().filter(|e| e.offset_sec.is_finite()).collect();
    sorted.sort_by(|a, b| a.offset_sec.total_cmp(&b.offset_sec));
    let mut out = Vec::new();
    let mut open: Option<(f64, Option<String>)> = None;
    let mut close = |open: &mut Option<(f64, Option<String>)>, at: f64| {
        if let Some((start, presenter)) = open.take() {
            let end = at.min(until_sec);
            if end - start >= MIN_CHAPTER_SECS {
                out.push(Chapter {
                    start_sec: start,
                    end_sec: end,
                    presenter,
                });
            }
        }
    };
    for event in sorted {
        let at = event.offset_sec.max(0.0);
        if at >= until_sec {
            break;
        }
        if !event.presenting {
            close(&mut open, at);
            continue;
        }
        let presenter = event
            .presenter
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        match &mut open {
            Some((_, current)) if *current == presenter => {}
            // The name arrived after the start: same presentation.
            Some((_, current)) if current.is_none() => *current = presenter,
            _ => {
                close(&mut open, at);
                open = Some((at, presenter));
            }
        }
    }
    close(&mut open, until_sec);
    out
}

/// "Ana presenta" / "Alguien presenta" (interface language).
pub fn presenter_text(chapter: &Chapter) -> String {
    match chapter.presenter.as_deref() {
        Some(name) => crate::trf!(es: "{name} presenta", en: "{name} presents"),
        None => crate::tr!(es: "Alguien presenta", en: "Someone presents").to_string(),
    }
}

/// "10:05–10:22" of a chapter.
pub fn span_text(chapter: &Chapter) -> String {
    format!(
        "{}–{}",
        format_offset(chapter.start_sec),
        format_offset(chapter.end_sec)
    )
}

/// "Ana presenta · 10:05–10:22" (interface language).
pub fn chapter_label(chapter: &Chapter) -> String {
    format!("{} · {}", presenter_text(chapter), span_text(chapter))
}

/// The chapter as the AI model reads it next to the transcript, e.g.
/// "[10:05–10:22] Ana presenta su pantalla". Spanish, like the prompts.
pub fn ai_note(chapter: &Chapter) -> String {
    let span = format!(
        "[{}–{}]",
        format_offset(chapter.start_sec),
        format_offset(chapter.end_sec)
    );
    let who = chapter.presenter.as_deref().unwrap_or("alguien"); // i18n-ignore: AI prompt
    format!("{span} {who} presenta su pantalla") // i18n-ignore: AI prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(at: f64, presenting: bool, presenter: Option<&str>) -> PresentationEvent {
        PresentationEvent {
            offset_sec: at,
            presenting,
            presenter: presenter.map(str::to_string),
        }
    }

    fn ch(start: f64, end: f64, presenter: Option<&str>) -> Chapter {
        Chapter {
            start_sec: start,
            end_sec: end,
            presenter: presenter.map(str::to_string),
        }
    }

    #[test]
    fn starts_and_stops_make_chapters() {
        let events = [
            ev(605.0, true, Some("Ana")),
            ev(1342.0, false, None),
            ev(1500.0, true, Some("Luis")),
            ev(1600.0, false, None),
        ];
        assert_eq!(
            chapters(&events, 3600.0),
            vec![
                ch(605.0, 1342.0, Some("Ana")),
                ch(1500.0, 1600.0, Some("Luis"))
            ]
        );
        assert!(chapters(&[], 100.0).is_empty());
        assert!(chapters(&events, 0.0).is_empty());
        assert!(chapters(&events, f64::NAN).is_empty());
    }

    #[test]
    fn a_new_presenter_closes_the_previous_chapter() {
        let events = [
            ev(10.0, true, Some("Ana")),
            ev(20.0, true, Some("Ana")), // same presenter again: one chapter
            ev(30.0, true, Some("Luis")),
            ev(50.0, false, None),
        ];
        assert_eq!(
            chapters(&events, 100.0),
            vec![ch(10.0, 30.0, Some("Ana")), ch(30.0, 50.0, Some("Luis"))]
        );
    }

    #[test]
    fn unknown_presenters_and_late_names() {
        let events = [
            ev(10.0, true, None),
            ev(12.0, true, Some("Ana")), // the name arrived later: same chapter
            ev(20.0, false, None),
            ev(30.0, true, Some("  ")),
            ev(40.0, false, None),
        ];
        assert_eq!(
            chapters(&events, 100.0),
            vec![ch(10.0, 20.0, Some("Ana")), ch(30.0, 40.0, None)]
        );
    }

    #[test]
    fn the_recording_ending_mid_presentation_closes_the_chapter() {
        let events = [ev(50.0, true, Some("Ana")), ev(150.0, false, None)];
        assert_eq!(chapters(&events, 90.0), vec![ch(50.0, 90.0, Some("Ana"))]);
        // Events after the end are ignored; unordered input is sorted.
        let events = [
            ev(200.0, true, Some("Luis")),
            ev(40.0, false, None),
            ev(10.0, true, Some("Ana")),
        ];
        assert_eq!(chapters(&events, 100.0), vec![ch(10.0, 40.0, Some("Ana"))]);
    }

    #[test]
    fn flicker_and_bad_offsets_are_dropped() {
        let events = [
            ev(10.0, true, Some("Ana")),
            ev(10.4, false, None),
            ev(f64::NAN, true, Some("X")),
            ev(-5.0, true, Some("Luis")),
            ev(-1.0, false, None),
            ev(20.0, false, None), // stop with nothing open
        ];
        assert!(chapters(&events, 100.0).is_empty());
    }

    #[test]
    fn labels_and_ai_notes() {
        use crate::i18n::{with_lang, Lang};
        let ana = ch(605.0, 1342.0, Some("Ana"));
        assert_eq!(
            with_lang(Lang::Es, || chapter_label(&ana)),
            "Ana presenta · 10:05–22:22"
        );
        assert_eq!(
            with_lang(Lang::En, || chapter_label(&ch(5.0, 65.0, None))),
            "Someone presents · 00:05–01:05"
        );
        let note = "[10:05–22:22] Ana presenta su pantalla";
        assert_eq!(with_lang(Lang::En, || ai_note(&ana)), note);
        assert_eq!(
            ai_note(&ch(5.0, 65.0, None)),
            "[00:05–01:05] alguien presenta su pantalla"
        );
    }
}
