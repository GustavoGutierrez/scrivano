---
name: ui-redesign-scrivano
description: "Trigger: rediseñar UI, implementar diseño, componentes visuales, tema claro, tema oscuro, ui theme scrivano, aplicar diseño, crear componente, nueva funcionalidad UI, modificar interfaz, arreglar UI. Implements and enforces the light/dark meeting-notebook design system with the shared egui component helpers for ongoing UI development."
version: 2.0.0
category: design
triggers:
  - 'rediseñar UI'
  - 'implementar diseño'
  - 'componentes visuales'
  - 'tema claro'
  - 'tema oscuro'
  - 'ui theme scrivano'
  - 'aplicar diseño'
  - 'crear componente'
  - 'nueva funcionalidad UI'
  - 'modificar interfaz'
  - 'arreglar UI'
  - 'agregar botón'
  - 'nueva sección'
dependencies:
  required_mcps: []
  required_tools: []
  required_integrations: []
---

# UI Development Skill — Meeting Notebook Design System

## Activation Contract

Use this skill for **ANY** UI work in Scrivano: new screens or sections, new buttons,
menus or dialogs, visual fixes, and theme work.

Do NOT use it for business logic, database, audio capture or transcription pipeline changes
(use `rust-engineer`).

## Hard Rules

These rules are **NON-NEGOTIABLE** and are defined in full in `.agents/rules/design-system.md`.

1. **Read `.agents/rules/design-system.md` FIRST.**
2. **Colours only from the palette:** `let p = palette(ui);` then `p.text`, `p.action` and
   so on. Never `Color32::from_rgb` outside `src/ui/theme.rs`.
3. **Sizes only from constants:** `FONT_TITLE`, `FONT_SECTION`, `FONT_BODY`, `FONT_META`,
   `ICON_SIZE`. Never below 12.
4. **Spacing and shape only from constants:** `SPACE_4..SPACE_32`, `RADIUS`, `BORDER_WIDTH`,
   `FOCUS_WIDTH`, `MIN_TARGET`.
5. **Helpers only:** buttons, menus, inputs, cards and badges come from `src/ui/components.rs`.
6. **Every clickable:** pointing-hand cursor, hover, pressed, focus ring, disabled, and an
   accessible label or tooltip.
7. **Contrast:** new colour pairs get a test in `src/ui/theme.rs` (text ≥ 4.5:1, non-text ≥ 3:1).
8. **Never call `apply_theme` outside `App::sync_theme`.**
9. **Phosphor icons only.** No emoji and no Unicode arrows.
10. **Both themes:** verify every change in light and dark.
11. **Copy:** plain, neutral Spanish for non-technical users. Code and comments in English.
12. **No regressions:** existing features must keep working.

## Decision Gates

| Scenario | Use |
|---|---|
| Screen's main action | `primary_button(ui, Some(icons::X), "…")` |
| Secondary action | `secondary_button` / `ghost_button` |
| Icon-only action | `ghost_icon_button(ui, icon, "tooltip")` |
| Delete / discard | `danger_button`, `danger_menu_item`, plus a confirmation naming what is lost |
| Button needing width, stretch, disabled or fill icon | `ActionButton::new(ButtonKind::…, label)` builder |
| Popup menu | `menu_button(ui, icon, label, tooltip, \|ui\| …)` + `menu_item` |
| Side navigation | `nav_item` |
| 2–4 exclusive options | `segmented` |
| Text field / dropdown / checkbox | `text_input` / `combo_box` + `combo_option` / `checkbox` |
| Card section | `card_frame(ui).show(ui, \|ui\| { card_title(…); … })` |
| Screen title | `screen_header(ui, "Título", Some("subtítulo"))` |
| Status or progress | `status_badge`, `progress_bar` |
| Nothing to show | `empty_state` |
| Other egui clickable widget | wrap the response in `components::clickable` |
| Need a new colour | add it to both palettes, the rules table and the contrast tests |
| DB mutation while rendering | a deferred action enum (see `RecordingAction` in `library.rs`) |

When a helper is missing, compose existing ones first. Otherwise add it to `components.rs`,
using theme constants only, and document it in Rule 5 of the rules file.

## Pre-Work Checklist

```
□ Read .agents/rules/design-system.md
□ Pick the helpers to reuse (table above)
□ Confirm the needed tokens and constants exist
```

## Post-Work Checklist

```
□ No colour, size, spacing or radius literals outside theme.rs
□ Pointer, hover, pressed, focus, disabled and label on every clickable
□ No emoji; Phosphor icons only
□ Contrast tests updated for new pairs
□ Checked in light AND dark (Ajustes → Sistema → Tema)
□ cargo fmt --check, cargo clippy --all-targets, cargo check --no-default-features, cargo test
```

## Module Map

| File | Responsibility |
|---|---|
| `src/ui/theme.rs` | `Palette` (LIGHT/DARK), type, spacing, shape and layout constants, text helpers, contrast tests |
| `src/ui/components.rs` | `ActionButton`, `button_colors`, helpers, `visuals_for`, `apply_theme` |
| `src/ui/shell.rs` | `eframe::App::update`, theme sync, panels, recording strip, delete dialog |
| `src/ui/library.rs` | Library sidebar, search, groups, rows, settings nav |
| `src/ui/detail.rs` | Recording detail: header, player, summaries, transcript |
| `src/ui/recording.rs` | Recorder view |
| `src/ui/settings.rs`, `about.rs` | Settings sections, "Acerca de" card |
| `src/appearance.rs`, `src/library_index.rs` | Pure, tested logic: theme resolution, search, date groups |

## References

- `.agents/rules/design-system.md`: **mandatory**, all rules and tokens.
- `PRPs/prp-design-system-meeting-notebook.md`: requirements and migration from Nebula Dark.
- `references/design-spec.md`: superseded Nebula Dark spec, kept only as history.
