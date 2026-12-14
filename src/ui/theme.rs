//! Scrivano design tokens: light/dark palettes, type scale, spacing and shapes.
//!
//! Single source of truth for every visual value used under `src/ui/`. The rules that
//! govern these tokens live in `.agents/rules/design-system.md`.

use eframe::egui::{Color32, FontId, RichText, Stroke, Ui, Visuals};

use crate::appearance::ResolvedTheme;

/// Semantic colours of one theme. Read it with [`palette`] so widgets follow the active theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// Window / panel background.
    pub bg: Color32,
    /// Cards, inputs, menus.
    pub surface: Color32,
    /// Hovered surface (rows, ghost and secondary buttons).
    pub surface_hover: Color32,
    /// Pressed surface.
    pub surface_pressed: Color32,
    /// Decorative separators and card borders.
    pub border: Color32,
    /// Borders of interactive controls (inputs, outlined buttons). ≥ 3:1 against `bg`.
    pub border_strong: Color32,
    /// Body text and headings.
    pub text: Color32,
    /// Metadata, captions, hints.
    pub text_secondary: Color32,
    /// Primary action fill (and accent text on surfaces).
    pub action: Color32,
    pub action_hover: Color32,
    pub action_pressed: Color32,
    /// Text and icons on top of `action`.
    pub on_action: Color32,
    /// Selected rows / nav items background.
    pub selection: Color32,
    /// Highlight of selected text (premultiplied, translucent). egui paints it OVER the
    /// glyphs at half strength, so it must tint the background without washing out the
    /// text (an opaque pale colour turned dark text pale: 1.8:1).
    pub text_selection: Color32,
    /// Keyboard focus ring and text cursor.
    pub focus: Color32,
    /// System / information accent (system-audio track, links, info notes).
    pub info: Color32,
    /// Destructive actions and errors.
    pub destructive: Color32,
    pub destructive_hover: Color32,
    pub destructive_pressed: Color32,
    /// Text and icons on top of `destructive`.
    pub on_destructive: Color32,
    /// Pause state, favourites and warnings.
    pub warning: Color32,
    /// Microphone track (waveforms, meters).
    pub track_mic: Color32,
    /// System-audio track (waveforms, meters).
    pub track_system: Color32,
    /// Background behind search matches in text. `text` stays readable on it.
    pub highlight: Color32,
}

impl Palette {
    pub const LIGHT: Palette = Palette {
        bg: Color32::from_rgb(0xF3, 0xF6, 0xF8),
        surface: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        surface_hover: Color32::from_rgb(0xE8, 0xEE, 0xF1),
        surface_pressed: Color32::from_rgb(0xD9, 0xE2, 0xE7),
        border: Color32::from_rgb(0xD5, 0xDD, 0xE2),
        border_strong: Color32::from_rgb(0x7A, 0x89, 0x95),
        text: Color32::from_rgb(0x16, 0x23, 0x2A),
        text_secondary: Color32::from_rgb(0x49, 0x58, 0x66),
        action: Color32::from_rgb(0x00, 0x66, 0x43),
        action_hover: Color32::from_rgb(0x00, 0x55, 0x38),
        action_pressed: Color32::from_rgb(0x00, 0x44, 0x2D),
        on_action: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        selection: Color32::from_rgb(0xDD, 0xF3, 0xE8),
        // `action` green at 60 %.
        text_selection: Color32::from_rgba_premultiplied(0x00, 0x3D, 0x28, 0x99),
        focus: Color32::from_rgb(0x00, 0x66, 0x43),
        info: Color32::from_rgb(0x11, 0x68, 0x9B),
        destructive: Color32::from_rgb(0xB5, 0x22, 0x33),
        destructive_hover: Color32::from_rgb(0x9C, 0x1B, 0x2B),
        destructive_pressed: Color32::from_rgb(0x82, 0x15, 0x23),
        on_destructive: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        warning: Color32::from_rgb(0x8A, 0x5A, 0x00),
        track_mic: Color32::from_rgb(0x00, 0x87, 0x58),
        track_system: Color32::from_rgb(0x11, 0x68, 0x9B),
        highlight: Color32::from_rgb(0xFB, 0xE6, 0xA2),
    };

    pub const DARK: Palette = Palette {
        bg: Color32::from_rgb(0x10, 0x14, 0x17),
        surface: Color32::from_rgb(0x19, 0x1F, 0x23),
        surface_hover: Color32::from_rgb(0x23, 0x2B, 0x31),
        surface_pressed: Color32::from_rgb(0x2D, 0x37, 0x3E),
        border: Color32::from_rgb(0x2E, 0x38, 0x3F),
        border_strong: Color32::from_rgb(0x6C, 0x7B, 0x86),
        text: Color32::from_rgb(0xF3, 0xF6, 0xF7),
        text_secondary: Color32::from_rgb(0xB1, 0xBE, 0xC7),
        action: Color32::from_rgb(0x45, 0xE3, 0xA0),
        action_hover: Color32::from_rgb(0x6C, 0xEB, 0xB6),
        action_pressed: Color32::from_rgb(0x2F, 0xC4, 0x86),
        on_action: Color32::from_rgb(0x09, 0x24, 0x1B),
        selection: Color32::from_rgb(0x15, 0x3F, 0x33),
        // `action` mint at 30 %.
        text_selection: Color32::from_rgba_premultiplied(0x15, 0x44, 0x30, 0x4D),
        focus: Color32::from_rgb(0x63, 0xED, 0xB3),
        info: Color32::from_rgb(0x68, 0xC4, 0xFF),
        destructive: Color32::from_rgb(0xFF, 0x81, 0x87),
        destructive_hover: Color32::from_rgb(0xFF, 0x9C, 0xA1),
        destructive_pressed: Color32::from_rgb(0xE8, 0x6A, 0x71),
        on_destructive: Color32::from_rgb(0x2B, 0x08, 0x0B),
        warning: Color32::from_rgb(0xF5, 0xB8, 0x3D),
        track_mic: Color32::from_rgb(0x45, 0xE3, 0xA0),
        track_system: Color32::from_rgb(0x68, 0xC4, 0xFF),
        highlight: Color32::from_rgb(0x5C, 0x46, 0x00),
    };

    /// Palette for a resolved theme.
    pub const fn for_theme(theme: ResolvedTheme) -> &'static Palette {
        match theme {
            ResolvedTheme::Light => &Palette::LIGHT,
            ResolvedTheme::Dark => &Palette::DARK,
        }
    }
}

/// Palette matching the visuals currently applied to `ui` (set by `apply_theme`).
pub fn palette(ui: &Ui) -> &'static Palette {
    palette_for_visuals(ui.visuals())
}

/// Palette matching `visuals.dark_mode`.
pub fn palette_for_visuals(visuals: &Visuals) -> &'static Palette {
    if visuals.dark_mode {
        &Palette::DARK
    } else {
        &Palette::LIGHT
    }
}

// ── Type scale (points) ─────────────────────────────────────────────────────
/// Screen titles (24–28 pt band).
pub const FONT_TITLE: f32 = 26.0;
/// Section and card titles.
pub const FONT_SECTION: f32 = 18.0;
/// Body text, buttons, inputs.
pub const FONT_BODY: f32 = 15.0;
/// Metadata, captions, hints. Never go below this (absolute floor is 12).
pub const FONT_META: f32 = 13.0;
/// Phosphor icon size inside buttons and rows.
pub const ICON_SIZE: f32 = 18.0;
/// Large icons for empty states.
pub const ICON_SIZE_LARGE: f32 = 40.0;

// ── Spacing scale (points) ──────────────────────────────────────────────────
pub const SPACE_4: f32 = 4.0;
pub const SPACE_8: f32 = 8.0;
pub const SPACE_12: f32 = 12.0;
pub const SPACE_16: f32 = 16.0;
pub const SPACE_24: f32 = 24.0;
pub const SPACE_32: f32 = 32.0;

// ── Shape ───────────────────────────────────────────────────────────────────
/// Corner radius of cards, buttons, inputs and rows.
pub const RADIUS: f32 = 8.0;
/// Pill radius for badges and chips (half of their height).
pub const RADIUS_PILL: f32 = 12.0;
/// Width of borders.
pub const BORDER_WIDTH: f32 = 1.0;
/// Width of the keyboard focus ring.
pub const FOCUS_WIDTH: f32 = 2.0;
/// Minimum side of any clickable target.
pub const MIN_TARGET: f32 = 36.0;
/// Height of a library row.
pub const ROW_HEIGHT: f32 = 64.0;

// ── Layout ──────────────────────────────────────────────────────────────────
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 300.0;
pub const SIDEBAR_MIN_WIDTH: f32 = 240.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 380.0;
/// Below this window width the library collapses into a toggleable panel.
pub const NARROW_WINDOW_WIDTH: f32 = 960.0;
/// Maximum width of the central reading column.
pub const CONTENT_MAX_WIDTH: f32 = 880.0;
/// Maximum width of single form fields (combo boxes, text inputs).
pub const FIELD_MAX_WIDTH: f32 = 420.0;
/// Height of the spectrum canvas in the recorder.
pub const SPECTRUM_HEIGHT: f32 = 80.0;
/// Width of the category menu and its input.
pub const MENU_WIDTH: f32 = 220.0;
/// Width of the popover opened by a help tip ("?").
pub const HELP_TIP_WIDTH: f32 = 320.0;
/// Width of the first-run assistant card.
pub const ONBOARDING_WIDTH: f32 = 640.0;
/// Content width of dialogs with three actions (e.g. closing while recording).
pub const DIALOG_WIDTH: f32 = 600.0;
/// Width of the app-wide notice toast (top-right of the central panel).
pub const TOAST_WIDTH: f32 = 400.0;
/// Height of multi-line prompt editors.
pub const PROMPT_EDITOR_HEIGHT: f32 = 96.0;
/// Width of the playback volume slider.
pub const VOLUME_SLIDER_WIDTH: f32 = 96.0;
/// Width of the logo image in the sidebar header.
pub const LOGO_SIZE: f32 = 40.0;
/// Below this width of the central column the detail header and the player stack
/// their parts on two lines.
pub const COMPACT_WIDTH: f32 = 720.0;
/// Scroll offset after which a long view shows its floating "back to top" button.
pub const BACK_TO_TOP_OFFSET: f32 = 480.0;
/// Height of the player waveform.
pub const WAVEFORM_HEIGHT: f32 = 44.0;
/// Width of one waveform bar and of the gap after it.
pub const WAVEFORM_BAR_WIDTH: f32 = 2.0;
pub const WAVEFORM_BAR_GAP: f32 = 1.0;
/// Thickness of the selected tab underline.
pub const TAB_UNDERLINE: f32 = 3.0;
/// Height of a library group header row (button plus spacing).
pub const GROUP_HEADER_HEIGHT: f32 = 44.0;
/// Width of the transcript timestamp column.
pub const TIMESTAMP_WIDTH: f32 = 84.0;
/// Live track rows: segmented level meter (width, height, number of segments).
pub const LEVEL_METER_WIDTH: f32 = 112.0;
pub const LEVEL_METER_HEIGHT: f32 = 16.0;
pub const LEVEL_METER_SEGMENTS: usize = 14;
/// Live track rows: width of the "-18 dBFS" readout.
pub const LEVEL_READOUT_WIDTH: f32 = 72.0;
/// Live waveform and spectrum bars fill this fraction of their slot (the rest is gap).
pub const VIZ_BAR_FILL: f32 = 0.68;

/// Decorative 1 pt border.
pub fn border_stroke(ui: &Ui) -> Stroke {
    Stroke::new(BORDER_WIDTH, palette(ui).border)
}

/// Screen title.
pub fn title(text: impl Into<String>) -> RichText {
    RichText::new(text).size(FONT_TITLE).strong()
}

/// Section / card title.
pub fn section(text: impl Into<String>) -> RichText {
    RichText::new(text).size(FONT_SECTION).strong()
}

/// Body text in the default text colour.
pub fn body(text: impl Into<String>) -> RichText {
    RichText::new(text).size(FONT_BODY)
}

/// Secondary body-size text.
pub fn body_secondary(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .size(FONT_BODY)
        .color(palette(ui).text_secondary)
}

/// Metadata / caption text in the secondary colour.
pub fn meta(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text)
        .size(FONT_META)
        .color(palette(ui).text_secondary)
}

/// A Phosphor icon at the standard icon size.
pub fn icon(glyph: &str) -> RichText {
    RichText::new(glyph).size(ICON_SIZE)
}

/// Font for multi-line text editors.
pub fn editor_font() -> FontId {
    FontId::proportional(FONT_BODY)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG 2.x relative luminance of an sRGB colour.
    fn relative_luminance(c: Color32) -> f64 {
        let channel = |v: u8| {
            let s = f64::from(v) / 255.0;
            if s <= 0.039_28 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }

    /// WCAG contrast ratio between two colours (1.0–21.0).
    fn contrast_ratio(a: Color32, b: Color32) -> f64 {
        let (la, lb) = (relative_luminance(a), relative_luminance(b));
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// `src` (premultiplied) blended over opaque `dst`, as the GPU does.
    fn blend(src: Color32, dst: Color32) -> Color32 {
        let keep = 1.0 - f32::from(src.a()) / 255.0;
        let mix = |s: u8, d: u8| (f32::from(s) + f32::from(d) * keep).round().min(255.0) as u8;
        Color32::from_rgb(
            mix(src.r(), dst.r()),
            mix(src.g(), dst.g()),
            mix(src.b(), dst.b()),
        )
    }

    #[test]
    fn selected_text_stays_readable_and_the_selection_visible() {
        for (name, p) in both() {
            // egui 0.27 paints the text selection over the glyphs at half strength.
            let overlay = p.text_selection.linear_multiply(0.5);
            for (bg_name, bg) in [("bg", p.bg), ("surface", p.surface)] {
                let text = blend(overlay, p.text);
                let under = blend(overlay, bg);
                assert_min(
                    name,
                    &format!("selected text/{bg_name}"),
                    text,
                    under,
                    TEXT_MIN,
                );
                let shift = contrast_ratio(under, bg);
                assert!(
                    shift >= 1.15,
                    "{name}: selection on {bg_name} barely shows ({shift:.2})"
                );
            }
            // Selected list options paint it under the text instead.
            let option = blend(p.text_selection, p.surface);
            assert_min(name, "text/selected option", p.text, option, TEXT_MIN);
        }
    }

    const TEXT_MIN: f64 = 4.5;
    const NON_TEXT_MIN: f64 = 3.0;

    fn both() -> [(&'static str, &'static Palette); 2] {
        [("light", &Palette::LIGHT), ("dark", &Palette::DARK)]
    }

    fn assert_min(name: &str, pair: &str, fg: Color32, bg: Color32, min: f64) {
        let ratio = contrast_ratio(fg, bg);
        assert!(
            ratio >= min,
            "{name}: {pair} contrast {ratio:.2}:1 is below {min}:1"
        );
    }

    #[test]
    fn contrast_ratio_matches_known_values() {
        let black_white = contrast_ratio(Color32::BLACK, Color32::WHITE);
        assert!((black_white - 21.0).abs() < 0.01);
        assert!((contrast_ratio(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 1e-9);
        // Order does not matter.
        let a = Color32::from_rgb(0x00, 0x66, 0x43);
        assert!(
            (contrast_ratio(a, Color32::WHITE) - contrast_ratio(Color32::WHITE, a)).abs() < 1e-9
        );
    }

    #[test]
    fn text_is_readable_on_background_and_surfaces() {
        for (name, p) in both() {
            for (bg_name, bg) in [
                ("bg", p.bg),
                ("surface", p.surface),
                ("surface_hover", p.surface_hover),
                ("selection", p.selection),
                ("highlight", p.highlight),
            ] {
                assert_min(name, &format!("text/{bg_name}"), p.text, bg, TEXT_MIN);
            }
            for (bg_name, bg) in [
                ("bg", p.bg),
                ("surface", p.surface),
                ("hover", p.surface_hover),
            ] {
                assert_min(
                    name,
                    &format!("text_secondary/{bg_name}"),
                    p.text_secondary,
                    bg,
                    TEXT_MIN,
                );
            }
        }
    }

    #[test]
    fn text_on_filled_buttons_is_readable_in_every_state() {
        for (name, p) in both() {
            for fill in [p.action, p.action_hover, p.action_pressed] {
                assert_min(name, "on_action/action*", p.on_action, fill, TEXT_MIN);
            }
            for fill in [p.destructive, p.destructive_hover, p.destructive_pressed] {
                assert_min(
                    name,
                    "on_destructive/destructive*",
                    p.on_destructive,
                    fill,
                    TEXT_MIN,
                );
            }
        }
    }

    #[test]
    fn accent_text_is_readable_on_surfaces() {
        for (name, p) in both() {
            for (label, fg) in [
                ("destructive", p.destructive),
                ("action", p.action),
                ("info", p.info),
                ("warning", p.warning),
            ] {
                assert_min(name, &format!("{label}/surface"), fg, p.surface, TEXT_MIN);
                assert_min(name, &format!("{label}/bg"), fg, p.bg, TEXT_MIN);
            }
        }
    }

    #[test]
    fn focus_ring_and_control_borders_are_visible() {
        for (name, p) in both() {
            assert_min(name, "focus/bg", p.focus, p.bg, NON_TEXT_MIN);
            assert_min(name, "focus/surface", p.focus, p.surface, NON_TEXT_MIN);
            assert_min(
                name,
                "border_strong/bg",
                p.border_strong,
                p.bg,
                NON_TEXT_MIN,
            );
            assert_min(
                name,
                "border_strong/surface",
                p.border_strong,
                p.surface,
                NON_TEXT_MIN,
            );
            // Raised ghost buttons sit on hovered rows: hover outlines them with
            // text_secondary over surface_pressed, pressed with text.
            for (label, bg) in [
                ("surface_hover", p.surface_hover),
                ("surface_pressed", p.surface_pressed),
            ] {
                for (fg_label, fg) in [("text_secondary", p.text_secondary), ("text", p.text)] {
                    assert_min(name, &format!("{fg_label}/{label}"), fg, bg, NON_TEXT_MIN);
                }
            }
        }
    }

    #[test]
    fn audio_tracks_are_visible_on_surfaces() {
        for (name, p) in both() {
            assert_min(
                name,
                "track_mic/surface",
                p.track_mic,
                p.surface,
                NON_TEXT_MIN,
            );
            assert_min(
                name,
                "track_system/surface",
                p.track_system,
                p.surface,
                NON_TEXT_MIN,
            );
        }
    }

    #[test]
    fn spec_tokens_are_exact() {
        let l = &Palette::LIGHT;
        let d = &Palette::DARK;
        assert_eq!(l.bg, Color32::from_rgb(0xF3, 0xF6, 0xF8));
        assert_eq!(d.bg, Color32::from_rgb(0x10, 0x14, 0x17));
        assert_eq!(l.action, Color32::from_rgb(0x00, 0x66, 0x43));
        assert_eq!(d.action, Color32::from_rgb(0x45, 0xE3, 0xA0));
        assert_eq!(l.destructive, Color32::from_rgb(0xB5, 0x22, 0x33));
        assert_eq!(d.destructive, Color32::from_rgb(0xFF, 0x81, 0x87));
        assert_eq!(d.focus, Color32::from_rgb(0x63, 0xED, 0xB3));
    }

    #[test]
    fn type_scale_never_goes_below_twelve_points() {
        for size in [FONT_TITLE, FONT_SECTION, FONT_BODY, FONT_META, ICON_SIZE] {
            assert!(size >= 12.0);
        }
        assert!((24.0..=28.0).contains(&FONT_TITLE));
    }
}
