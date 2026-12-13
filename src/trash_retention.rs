//! Automatic emptying of the trash (Ajustes → Sistema → "Vaciar la papelera
//! automáticamente"). Off by default; when on, recordings that have been in the trash
//! longer than the chosen number of days are deleted for good. Dates that cannot be read
//! are never purged.

use chrono::{Duration, NaiveDateTime};

/// Format of `recordings.deleted_at` (SQLite `datetime('now', 'localtime')`).
const DELETED_AT_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// Choices offered for the retention (0 = off). The texts are the Spanish reference:
/// show them through [`retention_label`], which follows the interface language.
pub const RETENTION_CHOICES: [(u32, &str); 5] = [
    (0, "Nunca"),         // i18n-ignore
    (7, "Tras 7 días"),   // i18n-ignore
    (30, "Tras 30 días"), // i18n-ignore
    (90, "Tras 90 días"), // i18n-ignore
    (365, "Tras 1 año"),  // i18n-ignore
];

/// Ids of trashed recordings older than `days` at `now`. `days == 0` purges nothing.
pub fn expired(trashed: &[(i64, Option<&str>)], now: NaiveDateTime, days: u32) -> Vec<i64> {
    if days == 0 {
        return Vec::new();
    }
    let limit = now - Duration::days(i64::from(days));
    trashed
        .iter()
        .filter_map(|(id, at)| {
            let at =
                NaiveDateTime::parse_from_str(at.as_deref()?.trim(), DELETED_AT_FORMAT).ok()?;
            (at <= limit).then_some(*id)
        })
        .collect()
}

/// Label of a retention value ("Tras 30 días"), in the interface language.
pub fn retention_label(days: u32) -> String {
    match days {
        0 => tr!(es: "Nunca", en: "Never").to_string(),
        365 => tr!(es: "Tras 1 año", en: "After 1 year").to_string(),
        _ => trn!(
            days,
            es: ["Tras {days} día", "Tras {days} días"],
            en: ["After {days} day", "After {days} days"],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDateTime::parse_from_str("2026-12-12 12:00:00", DELETED_AT_FORMAT).expect("date")
    }

    #[test]
    fn nothing_is_purged_when_retention_is_off() {
        let trashed = [(1, Some("2020-01-01 00:00:00"))];
        assert!(expired(&trashed, now(), 0).is_empty());
    }

    #[test]
    fn only_recordings_older_than_the_limit_are_purged() {
        let trashed = [
            (1, Some("2026-11-12 11:59:59")), // 30 days and a second
            (2, Some("2026-11-12 12:00:00")), // exactly 30 days
            (3, Some("2026-11-12 12:00:01")), // a second short
            (4, Some("2026-12-12 09:00:00")),
        ];
        assert_eq!(expired(&trashed, now(), 30), vec![1, 2]);
    }

    #[test]
    fn unreadable_or_missing_dates_are_never_purged() {
        let trashed = [(1, None), (2, Some("ayer")), (3, Some(""))];
        assert!(expired(&trashed, now(), 1).is_empty());
    }

    #[test]
    fn labels_cover_the_choices_and_other_values() {
        assert_eq!(retention_label(0), "Nunca");
        assert_eq!(retention_label(30), "Tras 30 días");
        assert_eq!(retention_label(12), "Tras 12 días");
        for (days, label) in RETENTION_CHOICES {
            assert_eq!(retention_label(days), label);
        }
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            assert_eq!(retention_label(0), "Never");
            assert_eq!(retention_label(30), "After 30 days");
            assert_eq!(retention_label(1), "After 1 day");
        });
    }
}
