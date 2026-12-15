//! Interface language: Spanish or English, chosen in Ajustes → Sistema.
//!
//! Every user-facing string is written next to its use with both languages, through
//! three macros exported at the crate root:
//!
//! - [`tr!`](crate::tr) `(es: "…", en: "…")` → `&'static str`. A literal with `{` or `}`
//!   is a compile error (it would be shown raw): use `trf!` for templates.
//! - [`trf!`](crate::trf) `(es: "{name} …", en: "… {name}")` → `String`, formatted with
//!   `format!` in the active language. Both templates are checked by the compiler, so a
//!   missing argument or a typo in either language does not build.
//! - [`trn!`](crate::trn) `(count, es: ["{count} grabación", "{count} grabaciones"],
//!   en: ["{count} recording", "{count} recordings"])` → `String`, with the plural form
//!   for `count` (Spanish and English share the rule: exactly 1 is singular).
//!
//! A translation cannot go missing: the macros require both languages. The audit in
//! `tests/i18n_audit.rs` also rejects empty or untranslated (identical Spanish) pairs and
//! Spanish literals in UI code that bypass the macros.
//!
//! The active language is a process-wide value read when a string is built, so changing
//! the setting applies on the next frame without restarting. Tests pin a language for one
//! thread with [`with_lang`].

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering};

use chrono::{Datelike, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};

/// A language the interface is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Es,
    En,
}

impl Lang {
    /// ISO 639-1 code (`es`, `en`).
    pub fn code(self) -> &'static str {
        match self {
            Lang::Es => "es",
            Lang::En => "en",
        }
    }

    /// The language's own name, as written in prompts to the AI.
    pub fn english_name(self) -> &'static str {
        match self {
            Lang::Es => "Spanish",
            Lang::En => "English",
        }
    }

    /// Parses a language code or locale such as `es`, `es_AR.UTF-8` or `en-US`.
    /// Returns `None` for anything that is neither Spanish nor English.
    pub fn from_code(code: &str) -> Option<Lang> {
        let primary = code
            .trim()
            .split(['_', '-', '.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match primary.as_str() {
            "es" => Some(Lang::Es),
            "en" => Some(Lang::En),
            _ => None,
        }
    }
}

/// The persisted preference (`ui_language` in `settings.toml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiLanguage {
    Es,
    En,
    /// Follow the system locale (`LC_ALL`, `LC_MESSAGES`, `LANG`). Also what an unknown
    /// value (written by a newer version) reads as, so the other settings still load.
    /// (Last because serde requires it of the `other` variant.)
    #[default]
    #[serde(other)]
    System,
}

impl UiLanguage {
    /// All options in the order they are offered in Ajustes → Sistema.
    pub const ALL: [UiLanguage; 3] = [UiLanguage::System, UiLanguage::Es, UiLanguage::En];

    /// Label in the settings. The language names are always written in their own
    /// language, so a person who cannot read the current one still finds theirs.
    pub fn label(self) -> &'static str {
        match self {
            UiLanguage::System => crate::tr!(es: "Sistema", en: "System"),
            UiLanguage::Es => "Español",
            UiLanguage::En => "English",
        }
    }

    /// The concrete language, reading the process environment for `System`.
    pub fn resolve(self) -> Lang {
        self.resolve_with(|key| std::env::var(key).ok())
    }

    /// Like [`resolve`](Self::resolve) with an injected environment (testable).
    pub fn resolve_with(self, env: impl Fn(&str) -> Option<String>) -> Lang {
        match self {
            UiLanguage::System => detect_system_lang(env),
            UiLanguage::Es => Lang::Es,
            UiLanguage::En => Lang::En,
        }
    }
}

/// The language of the system locale, with POSIX precedence: the first non-empty of
/// `LC_ALL`, `LC_MESSAGES` and `LANG` decides. Spanish locales (`es*`) give Spanish;
/// anything else (including `C`, `POSIX` or no locale at all) gives English.
pub fn detect_system_lang(env: impl Fn(&str) -> Option<String>) -> Lang {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|key| env(key))
        .find(|value| !value.trim().is_empty());
    match locale.as_deref().and_then(Lang::from_code) {
        Some(Lang::Es) => Lang::Es,
        _ => Lang::En,
    }
}

const LANG_ES: u8 = 0;
const LANG_EN: u8 = 1;

/// The language of the whole process. Spanish until the settings are applied, which keeps
/// the reviewed Spanish texts as the reference in tests.
static CURRENT: AtomicU8 = AtomicU8::new(LANG_ES);

thread_local! {
    /// A language pinned for the current thread only (tests, previews).
    static OVERRIDE: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// Sets the interface language for the whole process (applies on the next frame).
pub fn set_lang(lang: Lang) {
    let value = match lang {
        Lang::Es => LANG_ES,
        Lang::En => LANG_EN,
    };
    CURRENT.store(value, Ordering::Relaxed);
}

/// The language strings are built in right now.
pub fn lang() -> Lang {
    if let Some(pinned) = OVERRIDE.with(Cell::get) {
        return pinned;
    }
    match CURRENT.load(Ordering::Relaxed) {
        LANG_EN => Lang::En,
        _ => Lang::Es,
    }
}

/// Runs `f` with `lang` pinned for the current thread, restoring the previous value
/// afterwards (also when `f` unwinds).
pub fn with_lang<R>(lang: Lang, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Lang>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OVERRIDE.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(OVERRIDE.with(|cell| cell.replace(Some(lang))));
    f()
}

/// Picks the text of the active language. Used by [`tr!`](crate::tr).
#[doc(hidden)]
pub fn pick(es: &'static str, en: &'static str) -> &'static str {
    match lang() {
        Lang::Es => es,
        Lang::En => en,
    }
}

/// `true` when a `tr!` literal contains a format brace (it would be shown raw).
#[doc(hidden)]
pub const fn has_brace(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' || bytes[i] == b'}' {
            return true;
        }
        i += 1;
    }
    false
}

/// A count that selects a plural form.
pub trait PluralCount {
    /// `true` for the singular form. Spanish and English agree: only exactly 1.
    fn is_singular(&self) -> bool;
}

macro_rules! plural_count_int {
    ($($t:ty),*) => {
        $(impl PluralCount for $t {
            fn is_singular(&self) -> bool {
                *self == 1
            }
        })*
    };
}
plural_count_int!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

impl PluralCount for f32 {
    fn is_singular(&self) -> bool {
        *self == 1.0
    }
}

impl PluralCount for f64 {
    fn is_singular(&self) -> bool {
        *self == 1.0
    }
}

impl<T: PluralCount + ?Sized> PluralCount for &T {
    fn is_singular(&self) -> bool {
        (**self).is_singular()
    }
}

/// Static text in both languages: `tr!(es: "Guardar", en: "Save")` → `&'static str`.
#[macro_export]
macro_rules! tr {
    (es: $es:literal, en: $en:literal $(,)?) => {{
        const _: () = assert!(
            !$crate::i18n::has_brace($es) && !$crate::i18n::has_brace($en),
            "tr! texts cannot contain braces: use trf! for templates"
        );
        $crate::i18n::pick($es, $en)
    }};
}

/// A template in both languages, formatted like `format!`:
/// `trf!(es: "Hola, {name}", en: "Hi, {name}")` → `String`.
#[macro_export]
macro_rules! trf {
    (es: $es:literal, en: $en:literal $(,)?) => {
        match $crate::i18n::lang() {
            $crate::i18n::Lang::Es => format!($es),
            $crate::i18n::Lang::En => format!($en),
        }
    };
    (es: $es:literal, en: $en:literal, $($arg:tt)+) => {
        match $crate::i18n::lang() {
            $crate::i18n::Lang::Es => format!($es, $($arg)+),
            $crate::i18n::Lang::En => format!($en, $($arg)+),
        }
    };
}

/// A template with a singular and a plural form in each language, chosen by `count`:
/// `trn!(n, es: ["{n} tarea", "{n} tareas"], en: ["{n} task", "{n} tasks"])` → `String`.
#[macro_export]
macro_rules! trn {
    ($count:expr, es: [$es1:literal, $esn:literal], en: [$en1:literal, $enn:literal] $(,)?) => {
        match (
            $crate::i18n::lang(),
            $crate::i18n::PluralCount::is_singular(&$count),
        ) {
            ($crate::i18n::Lang::Es, true) => format!($es1),
            ($crate::i18n::Lang::Es, false) => format!($esn),
            ($crate::i18n::Lang::En, true) => format!($en1),
            ($crate::i18n::Lang::En, false) => format!($enn),
        }
    };
    ($count:expr, es: [$es1:literal, $esn:literal], en: [$en1:literal, $enn:literal],
     $($arg:tt)+) => {
        match (
            $crate::i18n::lang(),
            $crate::i18n::PluralCount::is_singular(&$count),
        ) {
            ($crate::i18n::Lang::Es, true) => format!($es1, $($arg)+),
            ($crate::i18n::Lang::Es, false) => format!($esn, $($arg)+),
            ($crate::i18n::Lang::En, true) => format!($en1, $($arg)+),
            ($crate::i18n::Lang::En, false) => format!($enn, $($arg)+),
        }
    };
}

// ---------------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------------

const WEEKDAYS_ES: [&str; 7] = ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"];
const WEEKDAYS_EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS_EN: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Short weekday name: `mié` (es) or `Wed` (en).
pub fn weekday_short(lang: Lang, date: NaiveDate) -> &'static str {
    let index = date.weekday().num_days_from_monday() as usize;
    match lang {
        Lang::Es => WEEKDAYS_ES[index],
        Lang::En => WEEKDAYS_EN[index],
    }
}

/// A calendar date: `13/12/2026` (es) or `Dec 13, 2026` (en).
pub fn format_date(lang: Lang, date: NaiveDate) -> String {
    match lang {
        Lang::Es => date.format("%d/%m/%Y").to_string(),
        Lang::En => {
            let month = MONTHS_EN[date.month0() as usize];
            format!("{month} {}, {}", date.day(), date.year())
        }
    }
}

/// A date and a 24-hour time: `13/12/2026 · 15:30` or `Dec 13, 2026 · 15:30`.
pub fn format_date_time(lang: Lang, value: NaiveDateTime) -> String {
    format!(
        "{} · {}",
        format_date(lang, value.date()),
        value.format("%H:%M")
    )
}

/// A decimal number with the language's separator: `1,5` (es) or `1.5` (en).
pub fn format_decimal(lang: Lang, value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    match lang {
        Lang::Es => text.replace('.', ","),
        Lang::En => text,
    }
}

// ---------------------------------------------------------------------------------
// Lists
// ---------------------------------------------------------------------------------

/// Names as one list in the active language: `Ana`, `Ana y Luis`, `Ana, Luis y Marta`
/// (`Ana and Luis`, `Ana, Luis and Marta`). Empty input gives an empty string.
pub fn join_names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [only] => (*only).to_string(),
        [init @ .., last] => format!(
            "{}{}{last}",
            init.join(", "),
            crate::tr!(es: " y ", en: " and ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let owned: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| owned.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn spanish_locales_select_spanish() {
        for value in ["es_ES.UTF-8", "es_AR.UTF-8", "es", "es-MX", "ES_es"] {
            assert_eq!(
                detect_system_lang(env_of(&[("LANG", value)])),
                Lang::Es,
                "{value}"
            );
        }
    }

    #[test]
    fn other_locales_and_no_locale_select_english() {
        for value in [
            "en_US.UTF-8",
            "de_DE.UTF-8",
            "pt_BR.UTF-8",
            "C",
            "POSIX",
            "C.UTF-8",
        ] {
            assert_eq!(
                detect_system_lang(env_of(&[("LANG", value)])),
                Lang::En,
                "{value}"
            );
        }
        assert_eq!(detect_system_lang(env_of(&[])), Lang::En);
    }

    #[test]
    fn lc_all_wins_over_lc_messages_which_wins_over_lang() {
        let env = env_of(&[
            ("LC_ALL", "en_GB.UTF-8"),
            ("LC_MESSAGES", "es_ES.UTF-8"),
            ("LANG", "es_ES.UTF-8"),
        ]);
        assert_eq!(detect_system_lang(env), Lang::En);
        let env = env_of(&[("LC_MESSAGES", "es_CL.UTF-8"), ("LANG", "en_US.UTF-8")]);
        assert_eq!(detect_system_lang(env), Lang::Es);
    }

    #[test]
    fn empty_variables_are_skipped() {
        let env = env_of(&[
            ("LC_ALL", ""),
            ("LC_MESSAGES", "  "),
            ("LANG", "es_PE.UTF-8"),
        ]);
        assert_eq!(detect_system_lang(env), Lang::Es);
    }

    #[test]
    fn explicit_preferences_ignore_the_environment() {
        let env = || env_of(&[("LANG", "es_ES.UTF-8")]);
        assert_eq!(UiLanguage::En.resolve_with(env()), Lang::En);
        assert_eq!(UiLanguage::Es.resolve_with(env_of(&[])), Lang::Es);
        assert_eq!(UiLanguage::System.resolve_with(env()), Lang::Es);
    }

    #[test]
    fn ui_language_serializes_with_lowercase_names() {
        #[derive(Serialize, Deserialize)]
        struct Holder {
            ui_language: UiLanguage,
        }
        for (value, name) in [
            (UiLanguage::System, "system"),
            (UiLanguage::Es, "es"),
            (UiLanguage::En, "en"),
        ] {
            let text = toml::to_string(&Holder { ui_language: value }).expect("serialize");
            assert_eq!(text.trim(), format!("ui_language = \"{name}\""));
            let back: Holder = toml::from_str(&text).expect("parse");
            assert_eq!(back.ui_language, value);
        }
    }

    #[test]
    fn unknown_ui_language_values_read_as_system() {
        #[derive(Deserialize)]
        struct Holder {
            ui_language: UiLanguage,
        }
        let back: Holder = toml::from_str("ui_language = \"fr\"").expect("parse");
        assert_eq!(back.ui_language, UiLanguage::System);
    }

    #[test]
    fn from_code_parses_codes_and_locales() {
        assert_eq!(Lang::from_code("es"), Some(Lang::Es));
        assert_eq!(Lang::from_code("en-US"), Some(Lang::En));
        assert_eq!(Lang::from_code("es_ES.UTF-8@euro"), Some(Lang::Es));
        assert_eq!(Lang::from_code("fr"), None);
        assert_eq!(Lang::from_code(""), None);
    }

    #[test]
    fn tr_picks_the_pinned_language() {
        assert_eq!(
            with_lang(Lang::Es, || tr!(es: "Guardar", en: "Save")),
            "Guardar"
        );
        assert_eq!(
            with_lang(Lang::En, || tr!(es: "Guardar", en: "Save")),
            "Save"
        );
    }

    #[test]
    fn with_lang_restores_the_previous_value_and_nests() {
        with_lang(Lang::En, || {
            assert_eq!(lang(), Lang::En);
            with_lang(Lang::Es, || assert_eq!(lang(), Lang::Es));
            assert_eq!(lang(), Lang::En);
        });
    }

    #[test]
    fn with_lang_restores_after_a_panic() {
        let before = lang();
        let result = std::panic::catch_unwind(|| with_lang(Lang::En, || panic!("boom")));
        assert!(result.is_err());
        assert_eq!(lang(), before);
    }

    #[test]
    fn trf_formats_captured_and_explicit_arguments() {
        let name = "Laura";
        let minutes = 5;
        let text = || trf!(es: "{name} habló {} min", en: "{name} spoke for {} min", minutes);
        assert_eq!(with_lang(Lang::Es, text), "Laura habló 5 min");
        assert_eq!(with_lang(Lang::En, text), "Laura spoke for 5 min");
        let plain = || trf!(es: "{name}", en: "{name}!");
        assert_eq!(with_lang(Lang::En, plain), "Laura!");
    }

    #[test]
    fn trn_uses_the_singular_only_for_exactly_one() {
        fn label(n: usize) -> String {
            trn!(n, es: ["{n} grabación", "{n} grabaciones"],
                    en: ["{n} recording", "{n} recordings"])
        }
        assert_eq!(with_lang(Lang::Es, || label(0)), "0 grabaciones");
        assert_eq!(with_lang(Lang::Es, || label(1)), "1 grabación");
        assert_eq!(with_lang(Lang::Es, || label(2)), "2 grabaciones");
        assert_eq!(with_lang(Lang::En, || label(0)), "0 recordings");
        assert_eq!(with_lang(Lang::En, || label(1)), "1 recording");
        assert_eq!(with_lang(Lang::En, || label(21)), "21 recordings");
    }

    #[test]
    fn trn_accepts_signed_float_and_borrowed_counts_and_extra_arguments() {
        let gb = 1.0_f64;
        let text = with_lang(
            Lang::En,
            || trn!(gb, es: ["{} GB", "{} GB"], en: ["{} gigabyte", "{} gigabytes"], gb),
        );
        assert_eq!(text, "1 gigabyte");
        let days = &-1_i64;
        let text = with_lang(Lang::Es, || {
            trn!(days, es: ["{days} día", "{days} días"],
                                                     en: ["{days} day", "{days} days"])
        });
        assert_eq!(text, "-1 días");
    }

    #[test]
    fn has_brace_detects_templates() {
        assert!(has_brace("{n} tareas"));
        assert!(has_brace("a}"));
        assert!(!has_brace("Guardar"));
    }

    #[test]
    fn dates_follow_the_language() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 13).expect("valid date");
        assert_eq!(format_date(Lang::Es, date), "13/12/2026");
        assert_eq!(format_date(Lang::En, date), "Dec 13, 2026");
        let first = NaiveDate::from_ymd_opt(2026, 1, 5).expect("valid date");
        assert_eq!(format_date(Lang::Es, first), "05/01/2026");
        assert_eq!(format_date(Lang::En, first), "Jan 5, 2026");
        assert_eq!(weekday_short(Lang::Es, date), "dom");
        assert_eq!(weekday_short(Lang::En, date), "Sun");
        let time = date.and_hms_opt(15, 30, 0).expect("valid time");
        assert_eq!(format_date_time(Lang::Es, time), "13/12/2026 · 15:30");
        assert_eq!(format_date_time(Lang::En, time), "Dec 13, 2026 · 15:30");
    }

    #[test]
    fn names_are_joined_as_a_list_in_the_language() {
        let join = |lang, names: &[&str]| with_lang(lang, || join_names(names));
        assert_eq!(join(Lang::Es, &[]), "");
        assert_eq!(join(Lang::Es, &["Ana"]), "Ana");
        assert_eq!(join(Lang::Es, &["Ana", "Luis"]), "Ana y Luis");
        assert_eq!(
            join(Lang::Es, &["Ana", "Luis", "Marta"]),
            "Ana, Luis y Marta"
        );
        assert_eq!(join(Lang::En, &["Ana", "Luis"]), "Ana and Luis");
        assert_eq!(
            join(Lang::En, &["Ana", "Luis", "Marta"]),
            "Ana, Luis and Marta"
        );
    }

    #[test]
    fn decimals_use_the_language_separator() {
        assert_eq!(format_decimal(Lang::Es, 1.25, 1), "1,2");
        assert_eq!(format_decimal(Lang::En, 1.5, 1), "1.5");
        assert_eq!(format_decimal(Lang::En, 3.0, 0), "3");
    }

    #[test]
    fn language_labels_name_each_language_in_itself() {
        assert_eq!(with_lang(Lang::En, || UiLanguage::Es.label()), "Español");
        assert_eq!(with_lang(Lang::Es, || UiLanguage::En.label()), "English");
        assert_eq!(with_lang(Lang::En, || UiLanguage::System.label()), "System");
    }
}
