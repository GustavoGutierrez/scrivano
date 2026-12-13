//! Relative dates said in a meeting ("el viernes", "mañana", "22 de octubre") resolved
//! against the meeting's own local date (spec §7). The original expression is always
//! kept; only clear expressions are resolved and nothing is ever guessed: "la semana que
//! viene" or "el viernes" said on a Friday stay unresolved.
//!
//! The words are parse data, not interface text: Spanish and English expressions are
//! both understood ("by Friday", "tomorrow", "October 22nd"), since the meeting and the
//! model's answer may be in either language. Only [`short_label`] is shown.
//! i18n-ignore-file

use chrono::{Datelike, Duration, NaiveDate, Weekday};

use super::text::normalize_for_match;

/// Result of reading a date expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueDate {
    /// One clear calendar day.
    Date(NaiveDate),
    /// Could mean more than one day (shown as said).
    Ambiguous,
    /// Not a date we understand (shown as said).
    Unknown,
}

const WEEKDAYS: [(&str, Weekday); 14] = [
    ("lunes", Weekday::Mon),
    ("martes", Weekday::Tue),
    ("miercoles", Weekday::Wed),
    ("jueves", Weekday::Thu),
    ("viernes", Weekday::Fri),
    ("sabado", Weekday::Sat),
    ("domingo", Weekday::Sun),
    ("monday", Weekday::Mon),
    ("tuesday", Weekday::Tue),
    ("wednesday", Weekday::Wed),
    ("thursday", Weekday::Thu),
    ("friday", Weekday::Fri),
    ("saturday", Weekday::Sat),
    ("sunday", Weekday::Sun),
];

const MONTHS: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

/// English month names (normalized; three-letter abbreviations also count). "may" and
/// "march" are also common verbs, so an English month only counts next to a day number.
const MONTHS_EN: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// Month number (1–12) of a normalized word, and whether it is an English name.
fn month_of(word: &str) -> Option<(u32, bool)> {
    if let Some(i) = MONTHS.iter().position(|m| *m == word) {
        return Some((i as u32 + 1, false));
    }
    if word == "sept" {
        return Some((9, true));
    }
    MONTHS_EN
        .iter()
        .position(|m| *m == word || (word.len() == 3 && m.starts_with(word)))
        .map(|i| (i as u32 + 1, true))
}

/// A day of the month, with or without an English ordinal suffix ("22", "22nd").
fn day_number(word: &str) -> Option<u32> {
    let digits = ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|suffix| word.strip_suffix(suffix))
        .unwrap_or(word);
    digits.parse().ok().filter(|d| (1..=31).contains(d))
}

/// Resolves `expression` said on `meeting_day` (the local date of the recording).
pub fn resolve(expression: &str, meeting_day: NaiveDate) -> DueDate {
    let raw = expression.trim();
    if let Some(date) = numeric_date(raw, meeting_day) {
        return date;
    }
    let text = normalize_for_match(raw);
    let words: Vec<&str> = text.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return DueDate::Unknown;
    }
    let has = |w: &str| words.contains(&w);
    let phrase = |p: &str| format!(" {text} ").contains(&format!(" {p} "));

    if phrase("pasado manana") || phrase("day after tomorrow") {
        return DueDate::Date(meeting_day + Duration::days(2));
    }
    // "mañana" alone is tomorrow; "por la mañana" / "esta mañana" are a time of day.
    if (has("manana") && !phrase("la manana") && !phrase("esta manana")) || has("tomorrow") {
        return DueDate::Date(meeting_day + Duration::days(1));
    }
    if has("hoy")
        || phrase("esta tarde")
        || phrase("esta noche")
        || has("today")
        || has("tonight")
        || phrase("this afternoon")
        || phrase("this evening")
        || phrase("end of the day")
        || phrase("end of day")
    {
        return DueDate::Date(meeting_day);
    }
    if let Some(date) = day_of_month(&words, meeting_day) {
        return date;
    }
    if let Some((_, weekday)) = WEEKDAYS.iter().find(|(name, _)| has(name)) {
        return weekday_date(*weekday, meeting_day, &words);
    }
    if phrase("semana que viene")
        || phrase("proxima semana")
        || phrase("fin de mes")
        || phrase("pronto")
        || has("luego")
        || phrase("next week")
        || phrase("this week")
        || phrase("end of the month")
        || phrase("end of month")
        || has("soon")
        || has("later")
    {
        return DueDate::Ambiguous;
    }
    DueDate::Unknown
}

/// "el viernes" / "by Friday": the next Friday after the meeting day. Said on a Friday it
/// could be today or next week, so it stays ambiguous. "el próximo viernes" / "el viernes
/// que viene" / "next Friday" can mean this week's or next week's Friday depending on the
/// speaker, so they stay ambiguous too.
fn weekday_date(weekday: Weekday, day: NaiveDate, words: &[&str]) -> DueDate {
    let ahead = (weekday.num_days_from_monday() as i64
        - day.weekday().num_days_from_monday() as i64)
        .rem_euclid(7);
    let next_marker = words.contains(&"proximo")
        || words.contains(&"proxima")
        || words.contains(&"next")
        || words.windows(2).any(|w| w == ["que", "viene"]);
    if ahead == 0 {
        return DueDate::Ambiguous;
    }
    if next_marker {
        return DueDate::Ambiguous;
    }
    DueDate::Date(day + Duration::days(ahead))
}

/// "22 de octubre" (optionally "de 2026"), "October 22nd" / "22nd of October"
/// (optionally ", 2026"): that day, in the meeting's year or the next one when the day
/// already passed.
fn day_of_month(words: &[&str], meeting_day: NaiveDate) -> Option<DueDate> {
    let year_at = |j: usize| {
        words
            .get(j)
            .and_then(|y| y.parse::<i32>().ok())
            .filter(|y| *y >= 1000)
    };
    for (i, word) in words.iter().enumerate() {
        let Some((month, english)) = month_of(word) else {
            continue;
        };
        let before = match i.checked_sub(1).map(|j| words[j]) {
            Some("de") | Some("of") => i.checked_sub(2).and_then(|j| day_number(words[j])),
            Some(d) => day_number(d),
            None => None,
        };
        let (day, year) = if let Some(day) = before {
            // "22 de octubre de 2026" / "22 October 2026".
            let year = if words.get(i + 1) == Some(&"de") {
                year_at(i + 2)
            } else {
                year_at(i + 1)
            };
            (day, year)
        } else if let Some(day) = words.get(i + 1).and_then(|w| day_number(w)) {
            // "October 22, 2026".
            (day, year_at(i + 2))
        } else if english {
            // "we may ship on Friday": not a month.
            continue;
        } else if i == 0 {
            return Some(DueDate::Unknown);
        } else {
            return None;
        };
        return Some(calendar_day(day, month, year, meeting_day));
    }
    None
}

/// "22/10" or "22/10/2026".
fn numeric_date(raw: &str, meeting_day: NaiveDate) -> Option<DueDate> {
    let token = raw
        .split_whitespace()
        .find(|t| t.contains('/') && t.chars().any(|c| c.is_ascii_digit()))?;
    let parts: Vec<&str> = token
        .trim_matches(|c: char| !c.is_ascii_digit())
        .split('/')
        .collect();
    let day = parts.first()?.parse().ok()?;
    let month = parts.get(1)?.parse().ok()?;
    let year = match parts.get(2) {
        Some(y) => {
            let y: i32 = y.parse().ok()?;
            Some(if y < 100 { 2000 + y } else { y })
        }
        None => None,
    };
    Some(calendar_day(day, month, year, meeting_day))
}

fn calendar_day(day: u32, month: u32, year: Option<i32>, meeting_day: NaiveDate) -> DueDate {
    if let Some(year) = year {
        return NaiveDate::from_ymd_opt(year, month, day).map_or(DueDate::Unknown, DueDate::Date);
    }
    match NaiveDate::from_ymd_opt(meeting_day.year(), month, day) {
        Some(date) if date >= meeting_day => DueDate::Date(date),
        Some(_) => NaiveDate::from_ymd_opt(meeting_day.year() + 1, month, day)
            .map_or(DueDate::Unknown, DueDate::Date),
        None => DueDate::Unknown,
    }
}

/// "Mié, 22 oct" / "Wed, Oct 22" (the mockup's due-date link), in the interface language.
pub fn short_label(date: NaiveDate) -> String {
    const DAYS: [&str; 7] = ["Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom"];
    const MONTHS_SHORT: [&str; 12] = [
        "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
    ];
    const MONTHS_SHORT_EN: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let weekday = date.weekday().num_days_from_monday() as usize;
    let month = date.month0() as usize;
    match crate::i18n::lang() {
        crate::i18n::Lang::Es => {
            format!("{}, {} {}", DAYS[weekday], date.day(), MONTHS_SHORT[month])
        }
        crate::i18n::Lang::En => format!(
            "{}, {} {}",
            crate::i18n::weekday_short(crate::i18n::Lang::En, date),
            MONTHS_SHORT_EN[month],
            date.day()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).expect("valid date")
    }

    // Tuesday 20 October 2026.
    const MEETING: (i32, u32, u32) = (2026, 10, 20);

    fn meeting() -> NaiveDate {
        d(MEETING.0, MEETING.1, MEETING.2)
    }

    #[test]
    fn plain_weekdays_resolve_to_the_next_one() {
        assert_eq!(
            resolve("el viernes", meeting()),
            DueDate::Date(d(2026, 10, 23))
        );
        assert_eq!(
            resolve("el Miércoles", meeting()),
            DueDate::Date(d(2026, 10, 21))
        );
        assert_eq!(
            resolve("el lunes", meeting()),
            DueDate::Date(d(2026, 10, 26))
        );
        assert_eq!(
            resolve("el martes", meeting()),
            DueDate::Ambiguous,
            "today or next week"
        );
    }

    #[test]
    fn ambiguous_expressions_are_never_guessed() {
        assert_eq!(resolve("el próximo viernes", meeting()), DueDate::Ambiguous);
        assert_eq!(
            resolve("el viernes que viene", meeting()),
            DueDate::Ambiguous
        );
        assert_eq!(
            resolve("la semana que viene", meeting()),
            DueDate::Ambiguous
        );
        assert_eq!(resolve("a fin de mes", meeting()), DueDate::Ambiguous);
        assert_eq!(resolve("cuando se pueda", meeting()), DueDate::Unknown);
        assert_eq!(resolve("", meeting()), DueDate::Unknown);
    }

    #[test]
    fn today_tomorrow_and_the_day_after() {
        assert_eq!(resolve("hoy", meeting()), DueDate::Date(meeting()));
        assert_eq!(resolve("mañana", meeting()), DueDate::Date(d(2026, 10, 21)));
        assert_eq!(
            resolve("pasado mañana", meeting()),
            DueDate::Date(d(2026, 10, 22))
        );
        assert_eq!(
            resolve("por la mañana", meeting()),
            DueDate::Unknown,
            "a time of day"
        );
    }

    #[test]
    fn calendar_dates_use_the_meeting_year_or_the_next() {
        assert_eq!(
            resolve("el 22 de octubre", meeting()),
            DueDate::Date(d(2026, 10, 22))
        );
        assert_eq!(
            resolve("3 de enero", meeting()),
            DueDate::Date(d(2027, 1, 3))
        );
        assert_eq!(
            resolve("1 de marzo de 2028", meeting()),
            DueDate::Date(d(2028, 3, 1))
        );
        assert_eq!(resolve("31 de febrero", meeting()), DueDate::Unknown);
        assert_eq!(
            resolve("antes del 24/10", meeting()),
            DueDate::Date(d(2026, 10, 24))
        );
        assert_eq!(
            resolve("24/10/27", meeting()),
            DueDate::Date(d(2027, 10, 24))
        );
    }

    #[test]
    fn english_expressions_resolve_like_the_spanish_ones() {
        assert_eq!(resolve("today", meeting()), DueDate::Date(meeting()));
        assert_eq!(
            resolve("by end of day", meeting()),
            DueDate::Date(meeting())
        );
        assert_eq!(
            resolve("tomorrow", meeting()),
            DueDate::Date(d(2026, 10, 21))
        );
        assert_eq!(
            resolve("the day after tomorrow", meeting()),
            DueDate::Date(d(2026, 10, 22))
        );
        assert_eq!(
            resolve("by Friday", meeting()),
            DueDate::Date(d(2026, 10, 23))
        );
        assert_eq!(
            resolve("on Wednesday", meeting()),
            DueDate::Date(d(2026, 10, 21))
        );
        assert_eq!(resolve("Monday", meeting()), DueDate::Date(d(2026, 10, 26)));
        assert_eq!(
            resolve("this Thursday", meeting()),
            DueDate::Date(d(2026, 10, 22))
        );
        assert_eq!(
            resolve("Tuesday", meeting()),
            DueDate::Ambiguous,
            "today or next week"
        );
        assert_eq!(resolve("next Friday", meeting()), DueDate::Ambiguous);
        assert_eq!(resolve("next week", meeting()), DueDate::Ambiguous);
        assert_eq!(
            resolve("by the end of the month", meeting()),
            DueDate::Ambiguous
        );
        assert_eq!(resolve("soon", meeting()), DueDate::Ambiguous);
        assert_eq!(resolve("when possible", meeting()), DueDate::Unknown);
    }

    #[test]
    fn english_calendar_dates() {
        assert_eq!(
            resolve("October 22", meeting()),
            DueDate::Date(d(2026, 10, 22))
        );
        assert_eq!(
            resolve("by Oct 22nd", meeting()),
            DueDate::Date(d(2026, 10, 22))
        );
        assert_eq!(
            resolve("by October 22nd", meeting()),
            DueDate::Date(d(2026, 10, 22))
        );
        assert_eq!(
            resolve("the 3rd of January", meeting()),
            DueDate::Date(d(2027, 1, 3))
        );
        assert_eq!(
            resolve("1 March 2028", meeting()),
            DueDate::Date(d(2028, 3, 1))
        );
        assert_eq!(
            resolve("March 1, 2028", meeting()),
            DueDate::Date(d(2028, 3, 1))
        );
        assert_eq!(resolve("February 31", meeting()), DueDate::Unknown);
        assert_eq!(
            resolve("we may ship it on Friday", meeting()),
            DueDate::Date(d(2026, 10, 23)),
            "\"may\" is not a month here"
        );
    }

    #[test]
    fn short_labels_follow_the_interface_language() {
        use crate::i18n::{with_lang, Lang};
        assert_eq!(
            with_lang(Lang::En, || short_label(d(2026, 10, 21))),
            "Wed, Oct 21"
        );
    }

    #[test]
    fn short_labels_match_the_mockup() {
        assert_eq!(short_label(d(2026, 10, 21)), "Mié, 21 oct");
        assert_eq!(short_label(d(2026, 10, 23)), "Vie, 23 oct");
    }
}
