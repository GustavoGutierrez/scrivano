//! Pure classification logic for the recordings list: favorites, categories and filters.
//!
//! Kept free of UI code so it can be unit-tested and reused by any view that renders
//! recording entries.

use crate::database::RecordingEntry;

/// Categories offered by default in the category selector, even if no recording uses them yet.
/// These are the values stored in the library (data): show them with [`category_label`].
pub const DEFAULT_CATEGORIES: [&str; 4] = ["Trabajo", "Clase", "Reunión", "Personal"]; // i18n-ignore

/// How a stored category reads in the interface language: the default categories are
/// translated, anything the person typed is shown as stored.
pub fn category_label(stored: &str) -> &str {
    if crate::i18n::lang() == crate::i18n::Lang::Es {
        return stored;
    }
    // Stored default category names (data). i18n-ignore
    match stored.trim().to_lowercase().as_str() {
        "trabajo" => "Work",
        "clase" => "Class",
        "reunión" => "Meeting", // i18n-ignore
        _ => stored,
    }
}

/// Filter applied to the recordings list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RecordingFilter {
    #[default]
    All,
    Favorites,
    Category(String),
}

/// Returns `true` when `entry` must be shown under `filter`.
///
/// Category matching ignores case and surrounding whitespace.
pub fn matches_filter(entry: &RecordingEntry, filter: &RecordingFilter) -> bool {
    match filter {
        RecordingFilter::All => true,
        RecordingFilter::Favorites => entry.is_favorite,
        RecordingFilter::Category(wanted) => entry
            .category
            .as_deref()
            .is_some_and(|category| same_category(category, wanted)),
    }
}

/// Case- and whitespace-insensitive category comparison.
pub fn same_category(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Merges [`DEFAULT_CATEGORIES`] with the categories stored in the database, removing
/// case-insensitive duplicates (the first spelling wins, defaults first) and blank values.
pub fn category_options(existing: &[String]) -> Vec<String> {
    let mut options: Vec<String> = Vec::new();
    let candidates = DEFAULT_CATEGORIES
        .iter()
        .copied()
        .chain(existing.iter().map(String::as_str));
    for candidate in candidates {
        let candidate = candidate.trim();
        if candidate.is_empty() || options.iter().any(|o| same_category(o, candidate)) {
            continue;
        }
        options.push(candidate.to_string());
    }
    options
}

/// Resets a category filter to [`RecordingFilter::All`] when no recording uses that
/// category anymore, so the list never gets stuck on an empty, unselectable filter.
pub fn sanitize_filter(filter: RecordingFilter, categories: &[String]) -> RecordingFilter {
    match &filter {
        RecordingFilter::Category(wanted)
            if !categories.iter().any(|c| same_category(c, wanted)) =>
        {
            RecordingFilter::All
        }
        _ => filter,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(is_favorite: bool, category: Option<&str>) -> RecordingEntry {
        RecordingEntry {
            id: 1,
            filename: "rec.wav".to_string(),
            filepath: "/tmp/rec.wav".to_string(),
            created_at: "2026-01-01 10:00:00".to_string(),
            duration_secs: 10.0,
            ollama_used: false,
            ollama_model: None,
            title: None,
            tags: None,
            meeting_id: None,
            source_app: None,
            sample_rate: None,
            channels: None,
            language: None,
            has_transcript: false,
            has_summaries: false,
            is_favorite,
            category: category.map(str::to_string),
            deleted_at: None,
            title_source: None,
            transcript_revision: 0,
        }
    }

    #[test]
    fn all_filter_matches_every_entry() {
        assert!(matches_filter(&entry(false, None), &RecordingFilter::All));
        assert!(matches_filter(
            &entry(true, Some("Clase")),
            &RecordingFilter::All
        ));
    }

    #[test]
    fn favorites_filter_matches_only_favorites() {
        assert!(matches_filter(
            &entry(true, None),
            &RecordingFilter::Favorites
        ));
        assert!(!matches_filter(
            &entry(false, Some("Clase")),
            &RecordingFilter::Favorites
        ));
    }

    #[test]
    fn category_filter_matches_case_insensitively() {
        let filter = RecordingFilter::Category("reunión".to_string());
        assert!(matches_filter(&entry(false, Some("Reunión")), &filter));
        assert!(matches_filter(&entry(false, Some(" REUNIÓN ")), &filter));
        assert!(!matches_filter(&entry(false, Some("Clase")), &filter));
        assert!(!matches_filter(&entry(true, None), &filter));
    }

    #[test]
    fn category_options_merges_defaults_and_dedupes_case_insensitively() {
        let existing = vec![
            "trabajo".to_string(),
            "Proyecto X".to_string(),
            "  ".to_string(),
            "proyecto x".to_string(),
        ];
        assert_eq!(
            category_options(&existing),
            vec!["Trabajo", "Clase", "Reunión", "Personal", "Proyecto X"]
        );
    }

    #[test]
    fn sanitize_filter_resets_unknown_category_to_all() {
        let categories = vec!["Clase".to_string()];
        assert_eq!(
            sanitize_filter(RecordingFilter::Category("CLASE".into()), &categories),
            RecordingFilter::Category("CLASE".into())
        );
        assert_eq!(
            sanitize_filter(RecordingFilter::Category("Trabajo".into()), &categories),
            RecordingFilter::All
        );
        assert_eq!(
            sanitize_filter(RecordingFilter::Favorites, &categories),
            RecordingFilter::Favorites
        );
    }

    #[test]
    fn default_categories_are_translated_for_display_only() {
        use crate::i18n::{with_lang, Lang};
        assert_eq!(category_label("Reunión"), "Reunión");
        with_lang(Lang::En, || {
            assert_eq!(category_label("Reunión"), "Meeting");
            assert_eq!(category_label(" trabajo "), "Work");
            assert_eq!(category_label("Proyecto X"), "Proyecto X");
        });
    }
}
