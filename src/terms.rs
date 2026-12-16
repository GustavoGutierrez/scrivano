//! Terms of Use acceptance (clickwrap) and the responsible-use text.
//!
//! The person accepts the Terms of Use once per [`TERMS_VERSION`]: in the first-run
//! assistant, or in a dialog on the next launch for people who set Scrivano up before the
//! terms were shown (or accepted an older version). Until then no recording starts, from
//! any origin (button, shortcut, tray, automatic start for a Meet call). The accepted
//! version and the moment are kept in `settings.toml` (`terms_version`,
//! `terms_accepted_at`); settings written by older versions have neither, which reads as
//! not accepted.

use crate::i18n::Lang;

/// Version of the Terms of Use the app asks to accept (ISO date it takes effect). Bump it
/// when the terms change: everyone is asked again.
pub const TERMS_VERSION: &str = "2026-12-16";

/// Public site with the legal pages.
pub const SITE_URL: &str = "https://gustavogutierrez.github.io/scrivano";

/// `YYYY-MM-DD` with digits where they belong.
fn is_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// Whether the stored version covers [`TERMS_VERSION`]: present, a valid date, and not
/// older. Missing, malformed or older versions are not accepted.
pub fn version_accepted(stored: Option<&str>) -> bool {
    match stored.map(str::trim) {
        // ISO dates compare correctly as text.
        Some(version) if is_iso_date(version) => version >= TERMS_VERSION,
        _ => false,
    }
}

/// Whether a recording may start: only once the current terms were accepted.
pub fn may_record(stored: Option<&str>) -> bool {
    version_accepted(stored)
}

fn locale(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "es",
        Lang::En => "en",
    }
}

/// Terms of Use page in the interface language.
pub fn terms_url(lang: Lang) -> String {
    format!("{SITE_URL}/{}/terms/", locale(lang))
}

/// Privacy Policy page in the interface language.
pub fn privacy_url(lang: Lang) -> String {
    format!("{SITE_URL}/{}/privacy/", locale(lang))
}

/// Who is responsible for telling participants and for the legal use of recordings
/// (interface language). The same text is on the website and in the browser extension.
pub fn responsibility_text() -> &'static str {
    crate::tr!(
        es: "Quien usa Scrivano es responsable de informar a todos los participantes, de forma \
             oportuna y antes de empezar, que la reunión se está grabando y transcribiendo, de \
             obtener su consentimiento cuando la ley lo exija y de cumplir las leyes de su país. \
             Scrivano es una herramienta: sus autores no se hacen responsables del uso que se dé \
             a las grabaciones ni de sus consecuencias legales.",
        en: "If you use Scrivano, you are responsible for telling every participant, in good \
             time and before you start, that the meeting is being recorded and transcribed, for \
             getting their consent where the law requires it, and for complying with the laws \
             of your country. Scrivano is a tool: its authors are not responsible for how \
             recordings are used or for their legal consequences."
    )
}

/// Label of the required acceptance checkbox.
pub fn acceptance_label() -> &'static str {
    crate::tr!(
        es: "He leído y acepto los Términos de uso, y entiendo que soy responsable de informar \
             a los participantes y de obtener su consentimiento.",
        en: "I have read and accept the Terms of Use, and I understand that I am responsible \
             for informing participants and getting their consent."
    )
}

/// "Términos aceptados el 16 dic 2026 (versión 2026-12-16)"; `None` when not accepted.
pub fn accepted_label(version: Option<&str>, accepted_at: Option<&str>) -> Option<String> {
    let version = version.filter(|v| version_accepted(Some(v)))?;
    let date = accepted_at
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| {
            let local = at.with_timezone(&chrono::Local).date_naive();
            crate::i18n::format_date(crate::i18n::lang(), local)
        });
    Some(match date {
        Some(date) => crate::trf!(
            es: "Términos aceptados el {date} (versión {version})",
            en: "Terms accepted on {date} (version {version})"
        ),
        None => crate::trf!(
            es: "Términos aceptados (versión {version})",
            en: "Terms accepted (version {version})"
        ),
    })
}

/// What to store when the person accepts now: `(TERMS_VERSION, RFC 3339 timestamp)`.
pub fn acceptance_now() -> (String, String) {
    (TERMS_VERSION.to_string(), chrono::Utc::now().to_rfc3339())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::with_lang;

    #[test]
    fn only_the_current_or_a_newer_version_counts() {
        assert!(version_accepted(Some(TERMS_VERSION)));
        assert!(version_accepted(Some(" 2027-01-01 ")));
        assert!(!version_accepted(Some("2026-12-15")));
        assert!(!version_accepted(Some("2025-12-31")));
        assert!(!version_accepted(None));
        for bad in [
            "",
            "yes",
            "2026-1-16",
            "2026/12/16",
            "9999-99-9x",
            "2026-12-16T00",
        ] {
            assert!(!version_accepted(Some(bad)), "{bad}");
        }
        assert!(is_iso_date(TERMS_VERSION), "the constant itself is a date");
    }

    #[test]
    fn recording_is_guarded_by_acceptance() {
        assert!(!may_record(None), "old settings: not accepted");
        assert!(!may_record(Some("2026-01-01")));
        assert!(may_record(Some(TERMS_VERSION)));
    }

    #[test]
    fn links_follow_the_interface_language() {
        assert_eq!(
            terms_url(Lang::Es),
            "https://gustavogutierrez.github.io/scrivano/es/terms/"
        );
        assert_eq!(
            terms_url(Lang::En),
            "https://gustavogutierrez.github.io/scrivano/en/terms/"
        );
        assert_eq!(
            privacy_url(Lang::Es),
            "https://gustavogutierrez.github.io/scrivano/es/privacy/"
        );
    }

    #[test]
    fn texts_in_both_languages() {
        assert!(with_lang(Lang::Es, responsibility_text).starts_with("Quien usa Scrivano"));
        assert!(with_lang(Lang::En, responsibility_text).starts_with("If you use Scrivano"));
        assert!(with_lang(Lang::Es, acceptance_label).starts_with("He leído y acepto"));
        assert!(with_lang(Lang::En, acceptance_label).starts_with("I have read and accept"));
    }

    #[test]
    fn accepted_label_needs_a_current_version() {
        assert_eq!(accepted_label(None, None), None);
        assert_eq!(accepted_label(Some("2020-01-01"), None), None);
        assert_eq!(
            with_lang(Lang::En, || accepted_label(
                Some(TERMS_VERSION),
                Some("bad")
            )),
            Some(format!("Terms accepted (version {TERMS_VERSION})"))
        );
        let (version, at) = acceptance_now();
        assert_eq!(version, TERMS_VERSION);
        let label =
            with_lang(Lang::Es, || accepted_label(Some(&version), Some(&at))).expect("label");
        assert!(label.starts_with("Términos aceptados el "), "{label}");
        assert!(
            label.ends_with(&format!("(versión {TERMS_VERSION})")),
            "{label}"
        );
    }
}
