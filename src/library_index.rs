//! Pure helpers behind the recordings library: accent-insensitive search, date grouping
//! (Hoy / Ayer / Esta semana / Anteriores) and local timestamps.
//!
//! Kept free of UI code; "today" is always injected so the grouping is testable.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime};

use crate::database::RecordingEntry;

/// Format used for `recordings.created_at` (local wall-clock time, no zone).
pub const CREATED_AT_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// Current local time formatted as [`CREATED_AT_FORMAT`].
pub fn local_now_string() -> String {
    chrono::Local::now().format(CREATED_AT_FORMAT).to_string()
}

/// Today's date in the local time zone.
pub fn local_today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

/// Lowercases `text` and strips the diacritics of Latin letters (á→a, ñ→n, ü→u…), so
/// "reunion" matches "Reunión".
pub fn fold_for_search(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(fold_char)
        .collect()
}

fn fold_char(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        'ý' | 'ÿ' => 'y',
        other => other,
    }
}

/// Title shown for a recording: its title, or the file name when it has none.
pub fn display_title(entry: &RecordingEntry) -> &str {
    entry
        .title
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(&entry.filename)
}

/// Returns `true` when every word of `query` appears in the title, category or tags of
/// `entry`, ignoring case and accents. A blank query matches everything.
pub fn matches_query(entry: &RecordingEntry, query: &str) -> bool {
    let words: Vec<String> = query.split_whitespace().map(fold_for_search).collect();
    if words.is_empty() {
        return true;
    }
    let haystack = fold_for_search(&format!(
        "{} {} {}",
        display_title(entry),
        entry.category.as_deref().unwrap_or_default(),
        entry.tags.as_deref().unwrap_or_default(),
    ));
    words.iter().all(|word| haystack.contains(word.as_str()))
}

/// Date buckets of the library, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DateGroup {
    Today,
    Yesterday,
    ThisWeek,
    Earlier,
}

impl DateGroup {
    pub const ALL: [DateGroup; 4] = [
        DateGroup::Today,
        DateGroup::Yesterday,
        DateGroup::ThisWeek,
        DateGroup::Earlier,
    ];

    /// User-facing Spanish label.
    pub fn label(self) -> &'static str {
        match self {
            DateGroup::Today => "Hoy",
            DateGroup::Yesterday => "Ayer",
            DateGroup::ThisWeek => "Esta semana",
            DateGroup::Earlier => "Anteriores",
        }
    }
}

/// Parses a stored `created_at` value. Accepts `YYYY-MM-DD HH:MM:SS` or just the date.
pub fn parse_created_at(created_at: &str) -> Option<NaiveDateTime> {
    let trimmed = created_at.trim();
    NaiveDateTime::parse_from_str(trimmed, CREATED_AT_FORMAT)
        .ok()
        .or_else(|| {
            let date_part = trimmed.get(..10)?;
            NaiveDate::parse_from_str(date_part, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
        })
}

/// Classifies `date` relative to `today`. Weeks start on Monday. Future dates (clock
/// changes) count as today; unparseable dates belong to [`DateGroup::Earlier`].
pub fn date_group(date: NaiveDate, today: NaiveDate) -> DateGroup {
    if date >= today {
        return DateGroup::Today;
    }
    if date == today - Duration::days(1) {
        return DateGroup::Yesterday;
    }
    let week_start = today - Duration::days(i64::from(today.weekday().num_days_from_monday()));
    if date >= week_start {
        DateGroup::ThisWeek
    } else {
        DateGroup::Earlier
    }
}

/// Groups `entries` by date relative to `today`.
///
/// Returns only non-empty groups, in [`DateGroup::ALL`] order. Each entry index appears in
/// exactly one group and keeps its original relative order.
pub fn group_entries(
    entries: &[&RecordingEntry],
    today: NaiveDate,
) -> Vec<(DateGroup, Vec<usize>)> {
    let mut buckets: Vec<(DateGroup, Vec<usize>)> =
        DateGroup::ALL.iter().map(|g| (*g, Vec::new())).collect();
    for (index, entry) in entries.iter().enumerate() {
        let group = parse_created_at(&entry.created_at)
            .map(|dt| date_group(dt.date(), today))
            .unwrap_or(DateGroup::Earlier);
        if let Some((_, items)) = buckets.iter_mut().find(|(g, _)| *g == group) {
            items.push(index);
        }
    }
    buckets.retain(|(_, items)| !items.is_empty());
    buckets
}

const WEEKDAYS_ES: [&str; 7] = ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"];

/// Short time label for a library row: `15:30`, `Ayer, 15:30`, `mié 15:30` or `03/10/2026`.
pub fn row_time_label(created_at: &str, today: NaiveDate) -> String {
    let Some(dt) = parse_created_at(created_at) else {
        return created_at.to_string();
    };
    let time = dt.format("%H:%M");
    match date_group(dt.date(), today) {
        DateGroup::Today => time.to_string(),
        DateGroup::Yesterday => format!("Ayer, {}", time),
        DateGroup::ThisWeek => {
            let day = WEEKDAYS_ES[dt.weekday().num_days_from_monday() as usize];
            format!("{} {}", day, time)
        }
        DateGroup::Earlier => dt.format("%d/%m/%Y").to_string(),
    }
}

/// Long date label for the detail header, e.g. `12/12/2026 · 15:30`.
pub fn long_date_label(created_at: &str) -> String {
    match parse_created_at(created_at) {
        Some(dt) => dt.format("%d/%m/%Y · %H:%M").to_string(),
        None => created_at.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: i64, created_at: &str) -> RecordingEntry {
        RecordingEntry {
            id,
            filename: format!("grabacion_{}.txt", id),
            filepath: format!("/tmp/grabacion_{}.txt", id),
            created_at: created_at.to_string(),
            duration_secs: 60.0,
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
            is_favorite: false,
            category: None,
        }
    }

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).expect("valid date")
    }

    #[test]
    fn fold_removes_accents_and_case() {
        assert_eq!(
            fold_for_search("Reunión DISEÑO Pingüino"),
            "reunion diseno pinguino"
        );
    }

    #[test]
    fn query_matches_title_category_and_tags_ignoring_accents() {
        let mut e = entry(1, "2026-12-12 10:00:00");
        e.title = Some("Planificación del sprint".into());
        e.category = Some("Reunión".into());
        e.tags = Some("equipo, métricas".into());

        assert!(matches_query(&e, "planificacion"));
        assert!(matches_query(&e, "REUNION"));
        assert!(matches_query(&e, "metricas sprint"));
        assert!(matches_query(&e, "   "));
        assert!(!matches_query(&e, "retrospectiva"));
        // Every word must match somewhere.
        assert!(!matches_query(&e, "sprint retro"));
    }

    #[test]
    fn query_falls_back_to_filename_without_title() {
        let e = entry(42, "2026-12-12 10:00:00");
        assert!(matches_query(&e, "grabacion_42"));
        let mut blank = entry(43, "2026-12-12 10:00:00");
        blank.title = Some("  ".into());
        assert_eq!(display_title(&blank), "grabacion_43.txt");
    }

    #[test]
    fn date_group_handles_today_yesterday_and_future() {
        let today = date(2026, 12, 10); // Thursday
        assert_eq!(date_group(today, today), DateGroup::Today);
        assert_eq!(date_group(date(2026, 12, 11), today), DateGroup::Today);
        assert_eq!(date_group(date(2026, 12, 9), today), DateGroup::Yesterday);
    }

    #[test]
    fn this_week_starts_on_monday() {
        let thursday = date(2026, 12, 10);
        assert_eq!(date_group(date(2026, 12, 7), thursday), DateGroup::ThisWeek); // Monday
        assert_eq!(date_group(date(2026, 12, 8), thursday), DateGroup::ThisWeek);
        assert_eq!(date_group(date(2026, 12, 6), thursday), DateGroup::Earlier);
        // Sunday
    }

    #[test]
    fn on_monday_yesterday_wins_over_last_week() {
        let monday = date(2026, 12, 7);
        assert_eq!(date_group(date(2026, 12, 6), monday), DateGroup::Yesterday);
        assert_eq!(date_group(date(2026, 12, 5), monday), DateGroup::Earlier);
        let tuesday = date(2026, 12, 8);
        assert_eq!(date_group(date(2026, 12, 7), tuesday), DateGroup::Yesterday);
        assert_eq!(date_group(date(2026, 12, 6), tuesday), DateGroup::Earlier);
    }

    #[test]
    fn group_entries_has_no_duplicates_and_keeps_order() {
        let today = date(2026, 12, 10);
        let items = [
            entry(1, "2026-12-10 15:30:00"),
            entry(2, "2026-12-09 09:00:00"),
            entry(3, "2026-12-10 08:00:00"),
            entry(4, "2026-12-07 12:00:00"),
            entry(5, "2026-11-01 12:00:00"),
            entry(6, "garbage"),
        ];
        let refs: Vec<&RecordingEntry> = items.iter().collect();
        let groups = group_entries(&refs, today);

        assert_eq!(
            groups,
            vec![
                (DateGroup::Today, vec![0, 2]),
                (DateGroup::Yesterday, vec![1]),
                (DateGroup::ThisWeek, vec![3]),
                (DateGroup::Earlier, vec![4, 5]),
            ]
        );
        let total: usize = groups.iter().map(|(_, v)| v.len()).sum();
        assert_eq!(total, items.len());
    }

    #[test]
    fn group_entries_omits_empty_groups() {
        let today = date(2026, 12, 10);
        let items = [entry(1, "2026-12-10 15:30:00")];
        let refs: Vec<&RecordingEntry> = items.iter().collect();
        assert_eq!(
            group_entries(&refs, today),
            vec![(DateGroup::Today, vec![0])]
        );
        assert!(group_entries(&[], today).is_empty());
    }

    #[test]
    fn parse_created_at_accepts_date_only_values() {
        assert_eq!(
            parse_created_at("2026-03-04").map(|d| d.date()),
            Some(date(2026, 3, 4))
        );
        assert!(parse_created_at("not a date").is_none());
    }

    #[test]
    fn row_time_label_depends_on_group() {
        let today = date(2026, 12, 10);
        assert_eq!(row_time_label("2026-12-10 15:30:00", today), "15:30");
        assert_eq!(row_time_label("2026-12-09 16:20:00", today), "Ayer, 16:20");
        assert_eq!(row_time_label("2026-12-08 09:05:00", today), "mar 09:05");
        assert_eq!(row_time_label("2026-10-03 09:05:00", today), "03/10/2026");
        assert_eq!(row_time_label("???", today), "???");
    }

    #[test]
    fn local_now_string_round_trips_through_parser() {
        let now = local_now_string();
        assert!(parse_created_at(&now).is_some(), "unparseable: {now}");
    }
}
