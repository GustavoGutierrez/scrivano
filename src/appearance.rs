//! Appearance preferences: the persisted theme mode and how it resolves to a concrete
//! light or dark theme.
//!
//! Pure logic (no egui types) so it can be unit-tested and stored in [`AppSettings`].
//!
//! [`AppSettings`]: crate::audio_devices::AppSettings

use serde::{Deserialize, Serialize};

/// Theme preference chosen by the user in Settings → Sistema.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Follow the desktop preference (falls back to dark when it is unknown).
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    /// All modes in the order they are offered in the UI.
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

    /// User-facing label in the interface language.
    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::System => tr!(es: "Sistema", en: "System"),
            ThemeMode::Light => tr!(es: "Claro", en: "Light"),
            ThemeMode::Dark => tr!(es: "Oscuro", en: "Dark"),
        }
    }
}

/// Concrete theme actually painted on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResolvedTheme {
    Light,
    Dark,
}

/// Resolves the user preference against the desktop theme.
///
/// `system` is `None` when the desktop preference is unknown; dark is used then.
pub fn resolve_theme(mode: ThemeMode, system: Option<ResolvedTheme>) -> ResolvedTheme {
    match mode {
        ThemeMode::Light => ResolvedTheme::Light,
        ThemeMode::Dark => ResolvedTheme::Dark,
        ThemeMode::System => system.unwrap_or(ResolvedTheme::Dark),
    }
}

/// Parses the output of `gsettings get org.gnome.desktop.interface color-scheme`.
///
/// Returns `None` for anything that is not a known value so the caller can try another source.
pub fn parse_gnome_color_scheme(output: &str) -> Option<ResolvedTheme> {
    match output.trim().trim_matches('\'').trim_matches('"') {
        "prefer-dark" => Some(ResolvedTheme::Dark),
        "prefer-light" => Some(ResolvedTheme::Light),
        _ => None,
    }
}

/// Infers the theme from a GTK theme name such as `'Yaru-dark'` or `'Adwaita'`.
///
/// Only a `dark` suffix/segment is treated as dark; any other non-empty name is light.
pub fn parse_gtk_theme_name(output: &str) -> Option<ResolvedTheme> {
    let name = output.trim().trim_matches('\'').trim_matches('"').trim();
    if name.is_empty() {
        return None;
    }
    let lower = name.to_lowercase();
    let is_dark = lower
        .split(['-', '_', ':', ' '])
        .any(|segment| segment == "dark");
    Some(if is_dark {
        ResolvedTheme::Dark
    } else {
        ResolvedTheme::Light
    })
}

/// Asks the desktop (GNOME-compatible `gsettings`) for its light/dark preference.
///
/// Returns `None` when `gsettings` is missing or reports nothing conclusive. Never panics.
pub fn detect_desktop_theme() -> Option<ResolvedTheme> {
    let read = |key: &str| -> Option<String> {
        let output = std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", key])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    };

    if let Some(theme) = read("color-scheme").and_then(|out| parse_gnome_color_scheme(&out)) {
        return Some(theme);
    }
    read("gtk-theme").and_then(|out| parse_gtk_theme_name(&out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_modes_ignore_the_system_theme() {
        assert_eq!(
            resolve_theme(ThemeMode::Light, Some(ResolvedTheme::Dark)),
            ResolvedTheme::Light
        );
        assert_eq!(
            resolve_theme(ThemeMode::Dark, Some(ResolvedTheme::Light)),
            ResolvedTheme::Dark
        );
    }

    #[test]
    fn system_mode_follows_the_desktop_and_defaults_to_dark() {
        assert_eq!(
            resolve_theme(ThemeMode::System, Some(ResolvedTheme::Light)),
            ResolvedTheme::Light
        );
        assert_eq!(resolve_theme(ThemeMode::System, None), ResolvedTheme::Dark);
    }

    #[test]
    fn gnome_color_scheme_is_parsed_with_quotes_and_newline() {
        assert_eq!(
            parse_gnome_color_scheme("'prefer-dark'\n"),
            Some(ResolvedTheme::Dark)
        );
        assert_eq!(
            parse_gnome_color_scheme("'prefer-light'"),
            Some(ResolvedTheme::Light)
        );
        assert_eq!(parse_gnome_color_scheme("'default'\n"), None);
        assert_eq!(parse_gnome_color_scheme(""), None);
    }

    #[test]
    fn gtk_theme_name_detects_dark_segment_only() {
        assert_eq!(
            parse_gtk_theme_name("'Yaru-dark'\n"),
            Some(ResolvedTheme::Dark)
        );
        assert_eq!(
            parse_gtk_theme_name("'Adwaita:dark'"),
            Some(ResolvedTheme::Dark)
        );
        assert_eq!(
            parse_gtk_theme_name("'Adwaita'"),
            Some(ResolvedTheme::Light)
        );
        // "darkness" is not a dark marker.
        assert_eq!(
            parse_gtk_theme_name("'Darkness-Blue'"),
            Some(ResolvedTheme::Light)
        );
        assert_eq!(parse_gtk_theme_name("''"), None);
    }

    #[test]
    fn theme_mode_serde_round_trip_uses_lowercase_names() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Wrapper {
            mode: ThemeMode,
        }
        for mode in ThemeMode::ALL {
            let text = toml::to_string(&Wrapper { mode }).expect("serialize");
            let back: Wrapper = toml::from_str(&text).expect("deserialize");
            assert_eq!(back.mode, mode);
        }
        let parsed: Wrapper = toml::from_str("mode = \"light\"").expect("deserialize");
        assert_eq!(parsed.mode, ThemeMode::Light);
        assert_eq!(ThemeMode::default(), ThemeMode::System);
    }
}
