# PRP: Meeting Notebook Design System and App Shell (wave 1)

Status: approved by the owner through the mockups and the spec.
Supersedes: the "Nebula Dark" system from `PRPs/prp-ui-redesign.md`.
Spec: `/home/meridian/Descargas/Scrivano/Scrivano.md` (sections 2 "Sistema visual" and 3),
mockups in `/home/meridian/Descargas/Scrivano/vistas/`.

## 1. Project Overview

**Pattern:** B (feature enhancement, system redesign).
Replace the dark-only Nebula theme and tab layout with a light/dark "meeting notebook" design:
a recordings library on the left and the recorder, a recording's detail or settings in the
centre. The audience is non-technical people who record meetings, so the UI copy is plain,
neutral Spanish.

## 2. Problem Statement

- There is only a dark theme, and it ignores the desktop's light/dark preference.
- Hardcoded colours, sizes and emoji are spread across `src/ui.rs`, so states drift.
- Hover, pressed and focus states and the pointing-hand cursor are inconsistent, and
  keyboard users cannot see focus.
- Recordings live in a tab with a flat list, with no search, date groups or detail view.
- Timestamps were computed by hand and are wrong for UTC-5.
- The delete confirmation does not say what gets deleted.

## 3. Success Criteria

- Both palettes pass WCAG AA: text ≥ 4.5:1 on bg, surface and hover; focus ring, strong
  borders and audio tracks ≥ 3:1. Unit tests enforce this.
- The theme (System/Light/Dark) persists in `settings.toml`. System follows the desktop.
- Every clickable shows the pointing hand and has visible hover, pressed and focus states.
- No `Color32::from_rgb`, literal font sizes or literal spacing outside `src/ui/theme.rs`.
- All previous features still work: record, pause, mark, stop, transcribe, play, export,
  summaries, rename, favourite, category, delete and settings.
- `cargo fmt --check`, `cargo clippy --all-targets` (0 warnings),
  `cargo check --no-default-features` and `cargo test` all pass.

## 4. User Stories

- As a user with a light desktop, I want Scrivano to look light without configuring it.
- As a user, I want to find yesterday's meeting by typing part of its title, even without
  accents (Ctrl+K).
- As a user, I want to see exactly which files are removed before deleting a recording.
- As a keyboard user, I want to see where focus is and activate buttons with Enter.

## 5. Functional Requirements

| ID | Requirement |
|---|---|
| FR-1 | `ThemeMode {System, Light, Dark}` in `AppSettings` (serde default System). |
| FR-2 | System mode resolves from `gsettings` (color-scheme, then gtk-theme), then the eframe/winit system theme, then Dark. It re-checks when the window regains focus. |
| FR-3 | Visuals are applied in one place (`apply_theme`) and only when the resolved theme changes. |
| FR-4 | Panel order: recording strip (bottom), library SidePanel, CentralPanel. |
| FR-5 | Library: logo and name; "Nueva grabación", which becomes "Volver a la grabación" while recording; Ctrl+K search that ignores accents and matches title, category and tags; groups Hoy / Ayer / Esta semana / Anteriores; 64 pt rows; favourites/category filter; "Ajustes" at the bottom. |
| FR-6 | Sidebar is 300 pt wide, resizable from 240 to 380, and collapsible below 960 pt. |
| FR-7 | Central panel shows the recorder, the selected recording's detail, or an empty state. |
| FR-8 | Settings: navigation in the left panel and the section in the centre. "Acerca de" moves into Sistema. |
| FR-9 | Local timestamps come from `chrono`. |
| FR-10 | The delete dialog names the recording and lists its affected files. |

## 6. Non-Functional Requirements

- Accessibility: contrast as in section 3; font ≥ 12 pt; target ≥ 36 pt; 2 pt focus ring;
  every widget has an accessible label (`widget_info`), and icon-only controls carry a tooltip.
- State is never shown by colour alone (icon or text too).
- No `unwrap()`, panics or new `unsafe` in production UI code.
- Theme work happens once per change, not every frame.

## 7. Technical Constraints

- egui/eframe 0.27.2. `visuals.interact_cursor` only covers `egui::Button`; other widgets
  must use `components::clickable`.
- eframe calls `set_visuals` on `ThemeChanged`, so the applied key includes eframe's system
  theme.
- winit 0.29 on X11 does not report a theme, which is why `gsettings` is the primary source.
- Phosphor icons (regular plus a fill family) are installed once in `App::new`.

## 8. Data Requirements

- `settings.toml` gains `theme_mode = "system" | "light" | "dark"`.
  `#[serde(default)]` on `AppSettings` lets older files load instead of resetting.
- No database schema change. `created_at` keeps the `%Y-%m-%d %H:%M:%S` local format.

## 9. UI/UX Requirements — tokens

| Token | Light | Dark |
|---|---|---|
| bg / surface | #F3F6F8 / #FFFFFF | #101417 / #191F23 |
| surface hover / pressed | #E8EEF1 / #D9E2E7 | #232B31 / #2D373E |
| border / border strong | #D5DDE2 / #7A8995 | #2E383F / #6C7B86 |
| text / secondary | #16232A / #495866 | #F3F6F7 / #B1BEC7 |
| action / hover / pressed | #006643 / #005538 / #00442D | #45E3A0 / #6CEBB6 / #2FC486 |
| on action | #FFFFFF | #09241B |
| selection / focus | #DDF3E8 / #006643 | #153F33 / #63EDB3 |
| info (system) | #11689B | #68C4FF |
| destructive / hover / pressed | #B52233 / #9C1B2B / #821523 | #FF8187 / #FF9CA1 / #E86A71 |
| on destructive | #FFFFFF | #2B080B |
| warning | #8A5A00 | #F5B83D |
| track mic / system | #008758 / #11689B | #45E3A0 / #68C4FF |

- Type: title 26, section 18, body 15, meta 13, icons 18 (40 for empty states).
- Spacing: 4, 8, 12, 16, 24, 32. Radius 8 (pill 12), border 1, focus 2, min target 36, row 64.
- Interaction: see `.agents/rules/design-system.md`, Rule 4.

### Migration from Nebula Dark

| Nebula | New |
|---|---|
| `BG_VOID` / `BG_NEBULA` / `BG_STARDUST` | `palette.bg` / `palette.bg` (side panel) / `palette.surface` |
| `ACCENT_CYAN*` | `palette.action*`, `palette.focus` |
| `ACCENT_PURPLE*` (AI) | removed; AI features use `action` plus a sparkle icon |
| `ACCENT_RED*` | `palette.destructive*` |
| `FONT_H1..FONT_CAPTION` | `FONT_TITLE`, `FONT_SECTION`, `FONT_BODY`, `FONT_META` |
| `SPACING_*` | `SPACE_4..SPACE_32` |
| `accent_button` | `primary_button` / `secondary_button` / `danger_button` / `ActionButton` |
| `apply_nebula_theme` (every frame) | `apply_theme` (on change only) |
| Spectrum gradient and fake animation | solid `track_mic` bars, no bars in silence or pause |

## 10. Risks & Assumptions

- `gsettings` may be missing on non-GNOME desktops. Detection then falls back to winit,
  then Dark.
- egui only renders a regular weight, so emphasis uses size and colour, not bold.

## 11. Out of Scope (wave 1b and later)

- Tabbed detail (Resumen/Transcripción/Tareas/Decisiones) and a fixed bottom player.
- Dual-track capture, per-track waveform and meters, and the Onda/Espectro toggle.
- Trash/restore, multi-select, `ScrollArea::show_rows` virtualization, and the < 720 pt layout.
- The settings draft with Cancelar/Descartar, global hotkeys, and suppressing shortcuts while editing.

## 12. Open Questions

- Should the sidebar width be persisted between sessions?
- Should UI scale (100/150/200 %) be a setting in Sistema or follow the desktop only?
