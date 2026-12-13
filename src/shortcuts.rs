//! In-app keyboard shortcuts, the key map the person can change in Ajustes → Sistema,
//! and the guard that keeps them away from text fields.
//!
//! Rules (spec §2 "atajos inactivos al editar"):
//! - Nothing fires while a text field has focus: typing never triggers anything.
//! - Space and Enter are left to a focused button (they activate it).
//! - Recording shortcuts need Ctrl or Alt, so a stray letter never starts or ends one.

use std::collections::BTreeMap;

use egui::{Key, Modifiers};

/// What a key press asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Shortcut {
    /// Start a recording (opens the recorder and starts it), or go back to it.
    StartRecording,
    /// Pause or resume the running recording.
    PauseResume,
    /// Finish the running recording (always saves).
    FinishRecording,
    /// Add a marker at the current moment of the recording.
    AddMarker,
    /// Focus the library search.
    FocusSearch,
    /// Play or pause the open recording.
    TogglePlayback,
    /// Back 10 s.
    SeekBack,
    /// Forward 10 s.
    SeekForward,
}

impl Shortcut {
    pub const ALL: [Shortcut; 8] = [
        Shortcut::StartRecording,
        Shortcut::PauseResume,
        Shortcut::FinishRecording,
        Shortcut::AddMarker,
        Shortcut::FocusSearch,
        Shortcut::TogglePlayback,
        Shortcut::SeekBack,
        Shortcut::SeekForward,
    ];

    /// Stable id used in `settings.toml`.
    pub fn id(self) -> &'static str {
        match self {
            Shortcut::StartRecording => "start_recording",
            Shortcut::PauseResume => "pause_resume",
            Shortcut::FinishRecording => "finish_recording",
            Shortcut::AddMarker => "add_marker",
            Shortcut::FocusSearch => "focus_search",
            Shortcut::TogglePlayback => "toggle_playback",
            Shortcut::SeekBack => "seek_back",
            Shortcut::SeekForward => "seek_forward",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    /// What it does, in plain words (interface language).
    pub fn label(self) -> &'static str {
        match self {
            Shortcut::StartRecording => tr!(es: "Empezar a grabar", en: "Start recording"),
            Shortcut::PauseResume => tr!(
                es: "Pausar o reanudar la grabación",
                en: "Pause or resume the recording",
            ),
            Shortcut::FinishRecording => {
                tr!(es: "Finalizar la grabación", en: "Finish the recording")
            }
            Shortcut::AddMarker => tr!(es: "Añadir un marcador", en: "Add a marker"),
            Shortcut::FocusSearch => tr!(es: "Buscar en la biblioteca", en: "Search the library"),
            Shortcut::TogglePlayback => {
                tr!(es: "Reproducir o pausar el audio", en: "Play or pause the audio")
            }
            Shortcut::SeekBack => tr!(es: "Retroceder 10 segundos", en: "Back 10 seconds"),
            Shortcut::SeekForward => tr!(es: "Avanzar 10 segundos", en: "Forward 10 seconds"),
        }
    }

    /// Recording actions must use Ctrl or Alt.
    fn needs_modifier(self) -> bool {
        matches!(
            self,
            Shortcut::StartRecording
                | Shortcut::PauseResume
                | Shortcut::FinishRecording
                | Shortcut::AddMarker
                | Shortcut::FocusSearch
        )
    }

    fn default_chord(self) -> Chord {
        let ctrl_shift = |key| Chord {
            key,
            ctrl: true,
            shift: true,
            alt: false,
        };
        match self {
            Shortcut::StartRecording => ctrl_shift(Key::R),
            Shortcut::PauseResume => ctrl_shift(Key::P),
            Shortcut::FinishRecording => ctrl_shift(Key::F),
            Shortcut::AddMarker => ctrl_shift(Key::M),
            Shortcut::FocusSearch => Chord {
                key: Key::K,
                ctrl: true,
                shift: false,
                alt: false,
            },
            Shortcut::TogglePlayback => Chord::plain(Key::Space),
            Shortcut::SeekBack => Chord::plain(Key::ArrowLeft),
            Shortcut::SeekForward => Chord::plain(Key::ArrowRight),
        }
    }
}

/// A key with its modifiers (Ctrl, Shift, Alt).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Chord {
    pub fn plain(key: Key) -> Self {
        Self {
            key,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    /// From an egui key event (`command` is Ctrl on Linux).
    pub fn from_event(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            ctrl: modifiers.ctrl || modifiers.command,
            shift: modifiers.shift,
            alt: modifiers.alt,
        }
    }

    /// Parses `"Ctrl+Shift+R"` (as stored in `settings.toml`).
    pub fn parse(text: &str) -> Option<Self> {
        let mut chord = Chord::plain(Key::Space);
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => chord.ctrl = true,
                "shift" => chord.shift = true,
                "alt" => chord.alt = true,
                "" => return None,
                _ if key.is_none() => key = Some(Key::from_name(part)?),
                _ => return None,
            }
        }
        chord.key = key?;
        Some(chord)
    }

    /// Text stored in `settings.toml`.
    pub fn to_setting(self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.alt {
            parts.push("Alt");
        }
        parts.push(self.key.name());
        parts.join("+")
    }

    /// Text shown to the person (key names in the interface language, no symbols the
    /// font may lack).
    pub fn label(self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push(tr!(es: "Mayús", en: "Shift"));
        }
        if self.alt {
            parts.push("Alt");
        }
        let key = match self.key {
            Key::Space => tr!(es: "Espacio", en: "Space"),
            Key::ArrowLeft => tr!(es: "Flecha izquierda", en: "Left arrow"),
            Key::ArrowRight => tr!(es: "Flecha derecha", en: "Right arrow"),
            Key::ArrowUp => tr!(es: "Flecha arriba", en: "Up arrow"),
            Key::ArrowDown => tr!(es: "Flecha abajo", en: "Down arrow"),
            Key::Enter => tr!(es: "Intro", en: "Enter"),
            Key::Escape => "Esc",
            Key::Tab => "Tab",
            Key::Backspace => tr!(es: "Retroceso", en: "Backspace"),
            Key::Delete => tr!(es: "Supr", en: "Delete"),
            other => other.name(),
        };
        parts.push(key);
        parts.join("+")
    }

    fn has_modifier(self) -> bool {
        self.ctrl || self.alt
    }
}

/// Keyboard focus at the moment of the key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FocusState {
    /// A text field has focus: every key belongs to it.
    pub text_input: bool,
    /// Another widget (button, row…) has focus: Space and Enter activate it.
    pub widget: bool,
}

/// Why a new binding is refused (plain words, interface language).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingError {
    /// Already used by another action.
    Conflict(Shortcut),
    /// Recording actions need Ctrl or Alt.
    NeedsModifier,
    /// Keys the app or the desktop already use (Tab, Escape, copy/paste…).
    Reserved,
}

impl BindingError {
    pub fn message(&self) -> String {
        match self {
            BindingError::Conflict(other) => {
                let action = other.label();
                trf!(
                    es: "Esa combinación ya se usa para «{action}».",
                    en: "That combination is already used for \"{action}\".",
                )
            }
            BindingError::NeedsModifier => tr!(
                es: "Usa Ctrl o Alt con esta acción, para que no se active al escribir.",
                en: "Use Ctrl or Alt with this action, so it doesn't trigger while typing.",
            )
            .to_string(),
            BindingError::Reserved => tr!(
                es: "Esa tecla ya la usa la aplicación o el escritorio. Elige otra.",
                en: "The app or the desktop already uses that key. Choose another.",
            )
            .to_string(),
        }
    }
}

/// The current shortcut of every action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    chords: BTreeMap<Shortcut, Chord>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self {
            chords: Shortcut::ALL
                .into_iter()
                .map(|s| (s, s.default_chord()))
                .collect(),
        }
    }
}

impl Keymap {
    /// Defaults plus the changes saved in `settings.toml`.
    ///
    /// # Errors
    /// A plain-language reason when an entry is unknown, unreadable, reserved or
    /// conflicting (the settings are then not saved).
    pub fn from_overrides(overrides: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut map = Keymap::default();
        for (id, text) in overrides {
            let Some(action) = Shortcut::from_id(id) else {
                return Err(trf!(
                    es: "Atajo desconocido: «{id}».",
                    en: "Unknown shortcut: \"{id}\".",
                ));
            };
            let Some(chord) = Chord::parse(text) else {
                return Err(trf!(
                    es: "No se entiende el atajo «{text}».",
                    en: "Can't understand the shortcut \"{text}\".",
                ));
            };
            map.chords.insert(action, chord);
        }
        for action in Shortcut::ALL {
            if let Err(e) = map.check(action, map.chord(action)) {
                return Err(e.message());
            }
        }
        Ok(map)
    }

    /// Keymap for the settings, falling back to the defaults when they are invalid.
    pub fn from_settings(overrides: &BTreeMap<String, String>) -> Self {
        Self::from_overrides(overrides).unwrap_or_default()
    }

    pub fn chord(&self, action: Shortcut) -> Chord {
        self.chords
            .get(&action)
            .copied()
            .unwrap_or_else(|| action.default_chord())
    }

    /// Label of an action's shortcut, for tooltips ("Pausar (Ctrl+Mayús+P)").
    pub fn label(&self, action: Shortcut) -> String {
        self.chord(action).label()
    }

    /// Whether `chord` may be used for `action`.
    pub fn check(&self, action: Shortcut, chord: Chord) -> Result<(), BindingError> {
        let reserved_plain = matches!(
            chord.key,
            Key::Tab | Key::Escape | Key::Enter | Key::Backspace
        ) && !chord.has_modifier();
        let reserved_ctrl = chord.ctrl
            && !chord.shift
            && !chord.alt
            && matches!(
                chord.key,
                Key::A | Key::C | Key::V | Key::X | Key::Z | Key::Y | Key::Q
            );
        if reserved_plain || reserved_ctrl {
            return Err(BindingError::Reserved);
        }
        if action.needs_modifier() && !chord.has_modifier() {
            return Err(BindingError::NeedsModifier);
        }
        if let Some((other, _)) = self
            .chords
            .iter()
            .find(|(other, c)| **other != action && **c == chord)
        {
            return Err(BindingError::Conflict(*other));
        }
        Ok(())
    }

    /// Changes one shortcut after checking it.
    pub fn rebind(&mut self, action: Shortcut, chord: Chord) -> Result<(), BindingError> {
        self.check(action, chord)?;
        self.chords.insert(action, chord);
        Ok(())
    }

    /// What `settings.toml` stores: only the shortcuts that differ from the defaults.
    pub fn overrides(&self) -> BTreeMap<String, String> {
        self.chords
            .iter()
            .filter(|(action, chord)| action.default_chord() != **chord)
            .map(|(action, chord)| (action.id().to_string(), chord.to_setting()))
            .collect()
    }

    /// Maps a key press to an action, following the focus rules of this module.
    pub fn resolve(&self, key: Key, modifiers: Modifiers, focus: FocusState) -> Option<Shortcut> {
        if focus.text_input {
            return None;
        }
        let pressed = Chord::from_event(key, modifiers);
        if focus.widget && !pressed.has_modifier() && matches!(key, Key::Space | Key::Enter) {
            return None;
        }
        self.chords
            .iter()
            .find(|(_, chord)| **chord == pressed)
            .map(|(action, _)| *action)
    }
}

/// [`Keymap::resolve`] with the default shortcuts.
pub fn resolve_shortcut(key: Key, modifiers: Modifiers, focus: FocusState) -> Option<Shortcut> {
    Keymap::default().resolve(key, modifiers, focus)
}

/// Tooltip text with the shortcut appended: `"Pausar (Ctrl+Mayús+P)"`.
pub fn with_shortcut(text: &str, keymap: &Keymap, action: Shortcut) -> String {
    format!("{text} ({})", keymap.label(action))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: FocusState = FocusState {
        text_input: false,
        widget: false,
    };
    const TYPING: FocusState = FocusState {
        text_input: true,
        widget: true,
    };
    const BUTTON: FocusState = FocusState {
        text_input: false,
        widget: true,
    };
    const CTRL_SHIFT: Modifiers = Modifiers {
        alt: false,
        ctrl: true,
        shift: true,
        mac_cmd: false,
        command: true,
    };

    #[test]
    fn plain_keys_map_to_player_shortcuts() {
        let m = Modifiers::NONE;
        assert_eq!(
            resolve_shortcut(Key::Space, m, NONE),
            Some(Shortcut::TogglePlayback)
        );
        assert_eq!(
            resolve_shortcut(Key::ArrowLeft, m, NONE),
            Some(Shortcut::SeekBack)
        );
        assert_eq!(
            resolve_shortcut(Key::ArrowRight, m, NONE),
            Some(Shortcut::SeekForward)
        );
        assert_eq!(resolve_shortcut(Key::A, m, NONE), None);
    }

    #[test]
    fn ctrl_k_focuses_search() {
        assert_eq!(
            resolve_shortcut(Key::K, Modifiers::COMMAND, NONE),
            Some(Shortcut::FocusSearch)
        );
        assert_eq!(resolve_shortcut(Key::K, Modifiers::NONE, NONE), None);
    }

    #[test]
    fn recording_shortcuts_use_ctrl_shift() {
        for (key, action) in [
            (Key::R, Shortcut::StartRecording),
            (Key::P, Shortcut::PauseResume),
            (Key::F, Shortcut::FinishRecording),
            (Key::M, Shortcut::AddMarker),
        ] {
            assert_eq!(resolve_shortcut(key, CTRL_SHIFT, NONE), Some(action));
            assert_eq!(resolve_shortcut(key, Modifiers::NONE, NONE), None);
            assert_eq!(
                resolve_shortcut(key, CTRL_SHIFT, BUTTON),
                Some(action),
                "a focused button does not block chords with Ctrl"
            );
        }
    }

    #[test]
    fn nothing_fires_while_typing() {
        for (key, m) in [
            (Key::Space, Modifiers::NONE),
            (Key::ArrowLeft, Modifiers::NONE),
            (Key::ArrowRight, Modifiers::NONE),
            (Key::K, Modifiers::COMMAND),
            (Key::R, CTRL_SHIFT),
            (Key::M, CTRL_SHIFT),
        ] {
            assert_eq!(resolve_shortcut(key, m, TYPING), None, "{key:?}");
        }
    }

    #[test]
    fn space_is_left_to_a_focused_button_but_arrows_still_seek() {
        assert_eq!(resolve_shortcut(Key::Space, Modifiers::NONE, BUTTON), None);
        assert_eq!(
            resolve_shortcut(Key::ArrowRight, Modifiers::NONE, BUTTON),
            Some(Shortcut::SeekForward)
        );
    }

    #[test]
    fn modified_arrows_and_space_are_ignored() {
        assert_eq!(resolve_shortcut(Key::Space, Modifiers::CTRL, NONE), None);
        assert_eq!(
            resolve_shortcut(Key::ArrowLeft, Modifiers::SHIFT, NONE),
            None
        );
        assert_eq!(
            resolve_shortcut(Key::ArrowRight, Modifiers::ALT, NONE),
            None
        );
    }

    #[test]
    fn chords_round_trip_through_settings_text() {
        for action in Shortcut::ALL {
            let chord = action.default_chord();
            assert_eq!(Chord::parse(&chord.to_setting()), Some(chord), "{action:?}");
        }
        assert_eq!(
            Chord::parse("ctrl + alt + m"),
            Some(Chord {
                key: Key::M,
                ctrl: true,
                shift: false,
                alt: true
            })
        );
        assert_eq!(Chord::parse("Ctrl+"), None);
        assert_eq!(Chord::parse("Ctrl+R+T"), None);
        assert_eq!(Chord::parse("Hyper+R"), None);
    }

    #[test]
    fn labels_use_spanish_names_without_symbols() {
        assert_eq!(
            Keymap::default().label(Shortcut::PauseResume),
            "Ctrl+Mayús+P"
        );
        assert_eq!(
            Keymap::default().label(Shortcut::SeekBack),
            "Flecha izquierda"
        );
        assert_eq!(Keymap::default().label(Shortcut::TogglePlayback), "Espacio");
    }

    #[test]
    fn rebinding_checks_conflicts_modifiers_and_reserved_keys() {
        let mut map = Keymap::default();
        let ctrl_alt_m = Chord {
            key: Key::M,
            ctrl: true,
            shift: false,
            alt: true,
        };
        assert_eq!(map.rebind(Shortcut::AddMarker, ctrl_alt_m), Ok(()));
        assert_eq!(
            map.resolve(Key::M, Modifiers::CTRL | Modifiers::ALT, NONE),
            Some(Shortcut::AddMarker)
        );
        assert_eq!(map.resolve(Key::M, CTRL_SHIFT, NONE), None, "old one freed");
        assert_eq!(
            map.rebind(Shortcut::PauseResume, ctrl_alt_m),
            Err(BindingError::Conflict(Shortcut::AddMarker))
        );
        assert_eq!(
            map.rebind(Shortcut::FinishRecording, Chord::plain(Key::F)),
            Err(BindingError::NeedsModifier)
        );
        let ctrl_c = Chord {
            key: Key::C,
            ctrl: true,
            shift: false,
            alt: false,
        };
        assert_eq!(
            map.rebind(Shortcut::AddMarker, ctrl_c),
            Err(BindingError::Reserved)
        );
        assert_eq!(
            map.rebind(Shortcut::TogglePlayback, Chord::plain(Key::Tab)),
            Err(BindingError::Reserved)
        );
        assert_eq!(
            map.rebind(Shortcut::TogglePlayback, Chord::plain(Key::P)),
            Ok(()),
            "player keys may be plain"
        );
    }

    #[test]
    fn only_changed_shortcuts_are_stored_and_they_load_back() {
        let mut map = Keymap::default();
        assert!(map.overrides().is_empty());
        let chord = Chord {
            key: Key::B,
            ctrl: false,
            shift: false,
            alt: true,
        };
        map.rebind(Shortcut::AddMarker, chord).expect("rebind");
        let stored = map.overrides();
        assert_eq!(stored.get("add_marker").map(String::as_str), Some("Alt+B"));
        assert_eq!(stored.len(), 1);
        assert_eq!(Keymap::from_overrides(&stored), Ok(map));
    }

    #[test]
    fn broken_overrides_are_rejected_and_fall_back_to_defaults() {
        let mut stored = BTreeMap::new();
        stored.insert("add_marker".to_string(), "Ctrl+Shift+P".to_string());
        assert!(Keymap::from_overrides(&stored).is_err(), "conflict");
        assert_eq!(Keymap::from_settings(&stored), Keymap::default());
        let mut unknown = BTreeMap::new();
        unknown.insert("dance".to_string(), "Ctrl+D".to_string());
        assert!(Keymap::from_overrides(&unknown).is_err());
    }

    #[test]
    fn labels_and_errors_follow_english() {
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            let map = Keymap::default();
            assert_eq!(
                with_shortcut("Add marker", &map, Shortcut::AddMarker),
                "Add marker (Ctrl+Shift+M)"
            );
            assert_eq!(map.label(Shortcut::TogglePlayback), "Space");
            assert_eq!(
                BindingError::Conflict(Shortcut::AddMarker).message(),
                "That combination is already used for \"Add a marker\"."
            );
        });
    }

    #[test]
    fn tooltips_show_the_current_shortcut() {
        let map = Keymap::default();
        assert_eq!(
            with_shortcut("Añadir marcador", &map, Shortcut::AddMarker),
            "Añadir marcador (Ctrl+Mayús+M)"
        );
    }
}
