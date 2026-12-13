//! Pure helpers behind the recordings library: accent-insensitive search, date grouping
//! (Hoy / Ayer / Esta semana / Anteriores) and local timestamps.
//!
//! Kept free of UI code; "today" is always injected so the grouping is testable.

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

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

pub(crate) fn fold_char(c: char) -> char {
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

    /// User-facing label in the interface language.
    pub fn label(self) -> &'static str {
        match self {
            DateGroup::Today => tr!(es: "Hoy", en: "Today"),
            DateGroup::Yesterday => tr!(es: "Ayer", en: "Yesterday"),
            DateGroup::ThisWeek => tr!(es: "Esta semana", en: "This week"),
            DateGroup::Earlier => tr!(es: "Anteriores", en: "Earlier"),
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

// ── Multi-selection ─────────────────────────────────────────────────────────

/// Selected recordings of the library plus the anchor used by Shift+click ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub ids: BTreeSet<i64>,
    pub anchor: Option<i64>,
}

/// Modifier keys held during a click on a row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClickModifiers {
    pub ctrl: bool,
    pub shift: bool,
}

/// New selection after clicking `clicked`. `ordered` lists the visible ids in display
/// order. Plain click selects only that row; Ctrl toggles it; Shift selects the range
/// from the anchor (Ctrl+Shift adds the range to the selection).
pub fn apply_click(
    selection: &Selection,
    ordered: &[i64],
    clicked: i64,
    modifiers: ClickModifiers,
) -> Selection {
    let anchor_index = selection
        .anchor
        .and_then(|anchor| ordered.iter().position(|id| *id == anchor));
    match (modifiers.shift, anchor_index) {
        (true, Some(anchor_index)) => {
            let Some(clicked_index) = ordered.iter().position(|id| *id == clicked) else {
                return selection.clone();
            };
            let (from, to) = if anchor_index <= clicked_index {
                (anchor_index, clicked_index)
            } else {
                (clicked_index, anchor_index)
            };
            let mut ids = if modifiers.ctrl {
                selection.ids.clone()
            } else {
                BTreeSet::new()
            };
            ids.extend(ordered[from..=to].iter().copied());
            Selection {
                ids,
                anchor: selection.anchor,
            }
        }
        _ if modifiers.ctrl => {
            let mut ids = selection.ids.clone();
            if !ids.remove(&clicked) {
                ids.insert(clicked);
            }
            Selection {
                ids,
                anchor: Some(clicked),
            }
        }
        _ => Selection {
            ids: BTreeSet::from([clicked]),
            anchor: Some(clicked),
        },
    }
}

// ── Virtualised row model ───────────────────────────────────────────────────

/// One line of the library list: a date-group header or a recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryRow {
    Header {
        group: DateGroup,
        count: usize,
        collapsed: bool,
    },
    /// Index into the entries slice given to [`build_rows`].
    Item(usize),
}

/// Flattens the grouped entries into rows (headers plus the items of open groups).
pub fn build_rows(
    entries: &[&RecordingEntry],
    today: NaiveDate,
    collapsed: &HashSet<DateGroup>,
) -> Vec<LibraryRow> {
    let mut rows = Vec::with_capacity(entries.len() + DateGroup::ALL.len());
    for (group, indices) in group_entries(entries, today) {
        let is_collapsed = collapsed.contains(&group);
        rows.push(LibraryRow::Header {
            group,
            count: indices.len(),
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            rows.extend(indices.into_iter().map(LibraryRow::Item));
        }
    }
    rows
}

/// Top offset of every row plus the total height as the last element
/// (`rows.len() + 1` values), given the header and item heights.
pub fn row_offsets(rows: &[LibraryRow], header_height: f32, item_height: f32) -> Vec<f32> {
    let mut offsets = Vec::with_capacity(rows.len() + 1);
    let mut y = 0.0;
    offsets.push(y);
    for row in rows {
        y += match row {
            LibraryRow::Header { .. } => header_height,
            LibraryRow::Item(_) => item_height,
        };
        offsets.push(y);
    }
    offsets
}

/// Rows that intersect the vertical span `top..bottom`, given [`row_offsets`].
pub fn visible_rows(offsets: &[f32], top: f32, bottom: f32) -> Range<usize> {
    let count = offsets.len().saturating_sub(1);
    // First row whose bottom edge is below `top`, last row whose top edge is above `bottom`.
    let first = offsets[1.min(offsets.len())..]
        .partition_point(|bottom_edge| *bottom_edge <= top)
        .min(count);
    let end = offsets[..count]
        .partition_point(|top_edge| *top_edge < bottom)
        .max(first);
    first..end
}

/// Short time label for a library row, in the interface language: `15:30`,
/// `Ayer, 15:30` / `Yesterday, 15:30`, `mié 15:30` / `Wed 15:30`, or the date
/// (`03/10/2026` / `Oct 3, 2026`).
pub fn row_time_label(created_at: &str, today: NaiveDate) -> String {
    let Some(dt) = parse_created_at(created_at) else {
        return created_at.to_string();
    };
    let time = dt.format("%H:%M");
    let lang = crate::i18n::lang();
    match date_group(dt.date(), today) {
        DateGroup::Today => time.to_string(),
        DateGroup::Yesterday => format!("{}, {}", DateGroup::Yesterday.label(), time),
        DateGroup::ThisWeek => {
            format!("{} {}", crate::i18n::weekday_short(lang, dt.date()), time)
        }
        DateGroup::Earlier => crate::i18n::format_date(lang, dt.date()),
    }
}

/// Long date label for the detail header, e.g. `12/12/2026 · 15:30` or
/// `Dec 12, 2026 · 15:30`.
pub fn long_date_label(created_at: &str) -> String {
    match parse_created_at(created_at) {
        Some(dt) => crate::i18n::format_date_time(crate::i18n::lang(), dt),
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
            deleted_at: None,
            title_source: None,
            transcript_revision: 0,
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
    fn date_labels_follow_the_interface_language() {
        use crate::i18n::{with_lang, Lang};
        let today = date(2026, 12, 10);
        with_lang(Lang::En, || {
            assert_eq!(DateGroup::Today.label(), "Today");
            assert_eq!(DateGroup::Yesterday.label(), "Yesterday");
            assert_eq!(DateGroup::ThisWeek.label(), "This week");
            assert_eq!(DateGroup::Earlier.label(), "Earlier");
            assert_eq!(
                row_time_label("2026-12-09 16:20:00", today),
                "Yesterday, 16:20"
            );
            assert_eq!(row_time_label("2026-12-08 09:05:00", today), "Tue 09:05");
            assert_eq!(row_time_label("2026-10-03 09:05:00", today), "Oct 3, 2026");
            assert_eq!(
                long_date_label("2026-12-13 15:30:00"),
                "Dec 13, 2026 · 15:30"
            );
        });
        with_lang(Lang::Es, || {
            assert_eq!(DateGroup::Today.label(), "Hoy");
            assert_eq!(long_date_label("2026-12-13 15:30:00"), "13/12/2026 · 15:30");
        });
    }

    fn ids(values: &[i64]) -> BTreeSet<i64> {
        values.iter().copied().collect()
    }

    const PLAIN: ClickModifiers = ClickModifiers {
        ctrl: false,
        shift: false,
    };
    const CTRL: ClickModifiers = ClickModifiers {
        ctrl: true,
        shift: false,
    };
    const SHIFT: ClickModifiers = ClickModifiers {
        ctrl: false,
        shift: true,
    };

    #[test]
    fn plain_click_selects_only_the_row() {
        let start = Selection {
            ids: ids(&[1, 2]),
            anchor: Some(1),
        };
        let next = apply_click(&start, &[5, 4, 3, 2, 1], 3, PLAIN);
        assert_eq!(next.ids, ids(&[3]));
        assert_eq!(next.anchor, Some(3));
    }

    #[test]
    fn ctrl_click_toggles_and_moves_the_anchor() {
        let order = [5, 4, 3, 2, 1];
        let one = apply_click(&Selection::default(), &order, 4, CTRL);
        let two = apply_click(&one, &order, 2, CTRL);
        assert_eq!(two.ids, ids(&[2, 4]));
        assert_eq!(two.anchor, Some(2));
        let back = apply_click(&two, &order, 4, CTRL);
        assert_eq!(back.ids, ids(&[2]));
    }

    #[test]
    fn shift_click_selects_the_range_in_display_order() {
        let order = [50, 40, 30, 20, 10];
        let start = apply_click(&Selection::default(), &order, 40, PLAIN);
        let range = apply_click(&start, &order, 10, SHIFT);
        assert_eq!(range.ids, ids(&[40, 30, 20, 10]));
        assert_eq!(range.anchor, Some(40), "Shift keeps the anchor");
        // Shift again replaces the range from the same anchor (upwards too).
        let up = apply_click(&range, &order, 50, SHIFT);
        assert_eq!(up.ids, ids(&[50, 40]));
    }

    #[test]
    fn ctrl_shift_adds_the_range_and_missing_anchor_acts_as_plain() {
        let order = [1, 2, 3, 4, 5, 6];
        let mut sel = apply_click(&Selection::default(), &order, 1, PLAIN);
        sel = apply_click(&sel, &order, 4, CTRL);
        let both = ClickModifiers {
            ctrl: true,
            shift: true,
        };
        sel = apply_click(&sel, &order, 6, both);
        assert_eq!(sel.ids, ids(&[1, 4, 5, 6]));

        let orphan = Selection {
            ids: ids(&[99]),
            anchor: Some(99),
        };
        let fixed = apply_click(&orphan, &order, 3, SHIFT);
        assert_eq!(fixed.ids, ids(&[3]));
        assert_eq!(fixed.anchor, Some(3));
    }

    #[test]
    fn rows_flatten_groups_and_skip_collapsed_items() {
        let today = date(2026, 12, 10);
        let items = [
            entry(1, "2026-12-10 15:30:00"),
            entry(2, "2026-12-09 09:00:00"),
            entry(3, "2026-12-10 08:00:00"),
        ];
        let refs: Vec<&RecordingEntry> = items.iter().collect();
        let collapsed: HashSet<DateGroup> = [DateGroup::Yesterday].into_iter().collect();
        assert_eq!(
            build_rows(&refs, today, &collapsed),
            vec![
                LibraryRow::Header {
                    group: DateGroup::Today,
                    count: 2,
                    collapsed: false
                },
                LibraryRow::Item(0),
                LibraryRow::Item(2),
                LibraryRow::Header {
                    group: DateGroup::Yesterday,
                    count: 1,
                    collapsed: true
                },
            ]
        );
    }

    #[test]
    fn offsets_and_visible_range_follow_row_heights() {
        let rows = [
            LibraryRow::Header {
                group: DateGroup::Today,
                count: 2,
                collapsed: false,
            },
            LibraryRow::Item(0),
            LibraryRow::Item(1),
        ];
        let offsets = row_offsets(&rows, 40.0, 64.0);
        assert_eq!(offsets, vec![0.0, 40.0, 104.0, 168.0]);
        assert_eq!(visible_rows(&offsets, 0.0, 30.0), 0..1);
        assert_eq!(visible_rows(&offsets, 50.0, 110.0), 1..3);
        assert_eq!(visible_rows(&offsets, 500.0, 600.0), 3..3);
        assert_eq!(visible_rows(&[0.0], 0.0, 100.0), 0..0);
    }

    #[test]
    fn row_model_for_ten_thousand_entries_is_fast() {
        let today = date(2026, 12, 10);
        let items: Vec<RecordingEntry> = (0..10_000)
            .map(|i| {
                let day = 1 + (i % 28) as u32;
                entry(i, &format!("2026-11-{day:02} 10:{:02}:00", i % 60))
            })
            .collect();
        let refs: Vec<&RecordingEntry> = items.iter().collect();
        let started = std::time::Instant::now();
        let rows = build_rows(&refs, today, &HashSet::new());
        let offsets = row_offsets(&rows, 40.0, 64.0);
        let visible = visible_rows(&offsets, 320_000.0, 321_000.0);
        let elapsed = started.elapsed();
        assert_eq!(rows.len(), 10_000 + 1);
        assert!(
            visible.len() <= 17,
            "only on-screen rows are drawn: {visible:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_millis(250),
            "row model took {elapsed:?}"
        );
    }

    #[test]
    fn local_now_string_round_trips_through_parser() {
        let now = local_now_string();
        assert!(parse_created_at(&now).is_some(), "unparseable: {now}");
    }
}
