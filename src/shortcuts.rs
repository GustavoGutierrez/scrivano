//! Global keyboard shortcuts and the guard that keeps them away from text fields.

use egui::{Key, Modifiers};

/// What a key press asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    /// Ctrl+K: focus the library search.
    FocusSearch,
    /// Space: play or pause the open recording.
    TogglePlayback,
    /// Left arrow: back 10 s.
    SeekBack,
    /// Right arrow: forward 10 s.
    SeekForward,
}

/// Keyboard focus at the moment of the key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FocusState {
    /// A text field has focus: every key belongs to it.
    pub text_input: bool,
    /// Another widget (button, row…) has focus: Space activates it.
    pub widget: bool,
}

/// Maps a key press to a shortcut. Never fires while a text field has focus, so typing
/// can't trigger anything, and Space is left to a focused button.
pub fn resolve_shortcut(key: Key, modifiers: Modifiers, focus: FocusState) -> Option<Shortcut> {
    if focus.text_input {
        return None;
    }
    if modifiers.command && !modifiers.shift && !modifiers.alt && key == Key::K {
        return Some(Shortcut::FocusSearch);
    }
    if !modifiers.is_none() {
        return None;
    }
    match key {
        Key::Space if !focus.widget => Some(Shortcut::TogglePlayback),
        Key::ArrowLeft => Some(Shortcut::SeekBack),
        Key::ArrowRight => Some(Shortcut::SeekForward),
        _ => None,
    }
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
    fn nothing_fires_while_typing() {
        for (key, m) in [
            (Key::Space, Modifiers::NONE),
            (Key::ArrowLeft, Modifiers::NONE),
            (Key::ArrowRight, Modifiers::NONE),
            (Key::K, Modifiers::COMMAND),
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
}
