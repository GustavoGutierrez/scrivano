# Scrivano Design System — MANDATORY Rules

> **ENFORCEMENT LEVEL: ABSOLUTE**
> These rules apply to ALL UI changes in any file under `src/ui/` and `src/ui.rs`.
> No agent, subagent, or human may override them without approval documented in a PRP.
> Violations are bugs, not style preferences.
>
> Source of truth: `PRPs/prp-design-system-meeting-notebook.md` ("meeting notebook" system,
> light and dark). It supersedes the former "Nebula Dark" system.

---

## Rule 1: Colours come ONLY from the palette

`src/ui/theme.rs` defines `Palette::LIGHT` and `Palette::DARK`. Code reads the active palette
at runtime:

```rust
let p = palette(ui);            // resolved from ui.visuals().dark_mode
ui.label(RichText::new("…").color(p.text_secondary));
```

| Token | Role | Light | Dark |
|---|---|---|---|
| `bg` | Window and panel background | #F3F6F8 | #101417 |
| `surface` | Cards, sidebar, inputs, popups | #FFFFFF | #191F23 |
| `surface_hover` | Hovered rows and controls | #E8EEF1 | #232B31 |
| `surface_pressed` | Pressed rows and controls | #D9E2E7 | #2D373E |
| `border` | Card borders, separators | #D5DDE2 | #2E383F |
| `border_strong` | Control borders (inputs, secondary buttons) | #7A8995 | #6C7B86 |
| `text` | Body and headings | #16232A | #F3F6F7 |
| `text_secondary` | Metadata, hints | #495866 | #B1BEC7 |
| `action` / `_hover` / `_pressed` | Primary action, accent text, links | #006643 / #005538 / #00442D | #45E3A0 / #6CEBB6 / #2FC486 |
| `on_action` | Text on `action` | #FFFFFF | #09241B |
| `selection` | Selected row or nav item | #DDF3E8 | #153F33 |
| `text_selection` | Selected-text highlight (translucent, painted over the glyphs by egui) | `action` at 60 % | `action` at 30 % |
| `highlight` | Search matches behind text (transcript) | #FBE6A2 | #5C4600 |
| `focus` | Keyboard focus ring | #006643 | #63EDB3 |
| `info` | System and informational states | #11689B | #68C4FF |
| `destructive` / `_hover` / `_pressed` | Delete and discard | #B52233 / #9C1B2B / #821523 | #FF8187 / #FF9CA1 / #E86A71 |
| `on_destructive` | Text on `destructive` | #FFFFFF | #2B080B |
| `warning` | Warnings, favourite star | #8A5A00 | #F5B83D |
| `track_mic` / `track_system` | Audio tracks, spectrum | #008758 / #11689B | #45E3A0 / #68C4FF |

- NEVER write `Color32::from_rgb`, `from_gray` or hex values outside `src/ui/theme.rs`.
- To add a token, add it to BOTH palettes, to this table and to the contrast tests, all in
  the same change.
- State is never conveyed by colour alone. Pair it with an icon or text.

## Rule 2: Contrast is tested, not eyeballed

Tests in `src/ui/theme.rs` must keep passing:

- `text` and `text_secondary` ≥ **4.5:1** on `bg`, `surface` and `surface_hover`.
- `on_action` on every `action*` state, and `on_destructive` on every `destructive*` state,
  ≥ **4.5:1**.
- `action`, `destructive`, `info` and `warning` used as text ≥ **4.5:1** on `bg` and `surface`.
- `focus`, `border_strong` and the track colours ≥ **3:1** (non-text UI, WCAG 1.4.11).

## Rule 3: Type, spacing and shape come from constants

| Group | Constants |
|---|---|
| Type | `FONT_TITLE` 26, `FONT_SECTION` 18, `FONT_BODY` 15, `FONT_META` 13, `ICON_SIZE` 18, `ICON_SIZE_LARGE` 40 |
| Spacing | `SPACE_4`, `SPACE_8`, `SPACE_12`, `SPACE_16`, `SPACE_24`, `SPACE_32` |
| Shape | `RADIUS` 8, `RADIUS_PILL` 12, `BORDER_WIDTH` 1, `FOCUS_WIDTH` 2 |
| Targets | `MIN_TARGET` 36 (minimum height of every interactive control), `ROW_HEIGHT` 64 |
| Layout | `SIDEBAR_DEFAULT/MIN/MAX_WIDTH` 300/240/380, `NARROW_WINDOW_WIDTH` 960, `CONTENT_MAX_WIDTH` 880, `FIELD_MAX_WIDTH` 420, `MENU_WIDTH`, `HELP_TIP_WIDTH` 320, `ONBOARDING_WIDTH` 640, `DIALOG_WIDTH` 600, `TOAST_WIDTH` 400, `SPECTRUM_HEIGHT`, `LOGO_SIZE`, `BACK_TO_TOP_OFFSET` 480 |
| Live tracks | `WAVEFORM_HEIGHT` 44, `LEVEL_METER_WIDTH` 112, `LEVEL_METER_HEIGHT` 16, `LEVEL_METER_SEGMENTS` 14, `LEVEL_READOUT_WIDTH` 72, `VIZ_BAR_FILL` 0.68 |

- Text helpers: `title`, `section`, `body`, `body_secondary(ui, …)`, `meta(ui, …)`, `icon(glyph)`.
- NEVER use a font size below **12**, and never write literal sizes in `.size(N)`,
  `add_space(N)` or `rounding(N)`.
- Icons are Phosphor (`egui_phosphor::regular`; filled glyphs use `PHOSPHOR_FILL_FAMILY`).
  No emoji, and no Unicode arrows or symbols the font may lack (for example "→").
- egui has no bold weight. Emphasise with size or colour.

## Rule 4: Every clickable shows the cursor and all four states

Every interactive element MUST have:

1. **The pointing-hand cursor** on hover. `ActionButton` and the wrappers already do this.
   Any other egui widget (`TextEdit` excluded) must go through `components::clickable(resp)`.
2. **A visible hover state** (`surface_hover`, or `action_hover` / `destructive_hover`).
3. **A visible pressed state**, different from hover (`surface_pressed`, `*_pressed`, or a
   stronger stroke).
4. **A visible keyboard focus state**: a 2 pt `focus` ring (`paint_focus_ring`). Enter or
   Space activates it.
5. **A disabled state**: muted colours, no pointer cursor, tooltip still shown.
6. **An accessible label.** Icon-only controls pass a tooltip, which also becomes their
   `widget_info` label.

The pure function `button_colors(palette, kind, state)` defines these colours and is
unit-tested. Change it there, never per call site.

Controls that sit on a hovered or raised surface (`surface_hover`, e.g. the tools of a
hovered transcript row) use `ButtonKind::GhostRaised`: a plain ghost hover fill equals the
row and would be invisible. Rest: transparent; hover: `surface_pressed` fill +
`text_secondary` outline; pressed: `surface_pressed` + `text` outline (`border_strong` is
under 3:1 on `surface_pressed` in light, so it is not used there).

## Rule 5: Use the component helpers (`src/ui/components.rs`)

| Need | Helper |
|---|---|
| Main action of a screen (one per view) | `primary_button(ui, Some(icon), label)` |
| Other actions | `secondary_button`, `ghost_button`, `ghost_icon_button(ui, icon, tooltip)` |
| Icon button / icon menu on a hovered row (row tools) | `ghost_icon_button_raised`, `ghost_menu_button_raised` (`ButtonKind::GhostRaised`) |
| Destructive action | `danger_button`; in menus `danger_menu_item` |
| Custom button (width, stretch, disabled, fill icon) | `ActionButton::new(kind, label).icon().tooltip().min_width().stretch().full_width().enabled().icon_family().icon_color()` |
| Side navigation | `nav_item(ui, icon, label, selected)` |
| Popup menu | `menu_button(ui, icon, label, tooltip, \|ui\| …)` + `menu_item` |
| Entry that opens a submenu inside a menu (same inset, icon column and height as `menu_item`) | `submenu_item(ui, icon, label, tooltip, \|ui\| …)` |
| Wrapping row of text beside 36 pt controls (status + "Cancelar", version line + "Ver versiones") | `control_row(ui, \|ui\| …)`: row height `MIN_TARGET`, labels inside don't wrap and are centred |
| Borderless "⋯" row menu | `ghost_menu_button(ui, icon, tooltip, \|ui\| …)` → `(Response, open)` |
| Borderless menu with icon + label (editable value inside a metadata line, e.g. the recording origin) | `ghost_menu_label_button(ui, icon, label, tooltip, \|ui\| …)` → `(Response, open)` |
| Escape closes a menu / context menu | `close_menu_on_escape(ui)` at the top of the menu body (built into `menu_button`) |
| Menu body width (separators reach the edge even when a wide item comes after them) | `fit_menu_width(ui, \|ui\| …)` (built into `menu_button`; use it in `context_menu` bodies) |
| Icon + text (labels, metadata, status lines) | `icon_text(ui, icon, text, IconTextStyle::body/meta/section(..))`; separators `icon_text_separator` |
| Icon + text item in a wrapping row beside 36 pt controls (centred on the row, wraps as a whole; plain wrapping labels are top-aligned there) | `icon_text_inline`; give the row `ui.set_row_height(MIN_TARGET)` |
| Tabs | `tab_bar(ui, &mut value, &[(v, icon, "Label")])` |
| Floating "back to top" over a long scroll view (shown past `BACK_TO_TOP_OFFSET`, anchored to the scroll output's `inner_rect`) | `back_to_top_button(ui, id, viewport, offset_y)` → clicked |
| Search box with clear button | `search_field(ui, id, &mut query, hint, trailing)` |
| Inline notice (info / warning / error, optional action) | `notice_banner(ui, NoticeKind, text, action)` → `NoticeResponse` |
| App-wide notice floating over the content (never shifts layout) | `toast(ctx, id, within, NoticeKind, text, action)` → `NoticeResponse` (used by `App::notice_area`) |
| Non-dismissable message inside a card | `callout(ui, NoticeKind, text)` |
| Contextual help ("?" with tooltip + click popover) | `help_tip(ui, text)`; with a label `field_label_help(ui, label, help)`, with a card title `card_title_help(ui, icon, title, help)` |
| Live level bar (no percentage) | `level_meter(ui, percent, color, accessible_label)` |
| Capture track row (icon + name + device, state in words, waveform or spectrum, segmented meter, dBFS readout; numbers only with reduced motion; cleared while paused) | `recording::track_row(ui, &TrackMeterView, RowStyle)` — track colours `track_mic` / `track_system` |
| Live waveform / spectrum bars (mirrored from the centre or from the bottom; silence draws only the baseline) | `viz::draw_bars(ui, values, color, mirrored, accessible)` |
| Segmented level meter (RMS segments + held peak segment; top segments `warning` / `destructive`, always next to a number) | `viz::segmented_meter(ui, rms_dbfs, peak_dbfs, color, accessible)` + `viz::format_dbfs` |
| Exclusive choice (2–4 options) | `segmented(ui, &mut value, &[(v, "Label")])` |
| Exclusive choice with a one-line description per option | `radio_option(ui, selected, title, description)` |
| Wrapping text beside a 36 pt control (time link, row button): first line centred on the control | `label_beside_target(ui, job)` (padding from `first_line_padding`) |
| Text field | `text_input(ui, &mut text, width)` |
| Dropdown | `combo_box(ui, id, text, width, \|ui\| …)` + `combo_option` |
| Checkbox / collapsible / chip | `checkbox`, `collapsible`, `chip` |
| Collapsible card section with header actions (e.g. "Copiar"), usable while collapsed | `collapsible_with_actions(ui, id, heading, default_open, \|ui\| actions, \|ui\| body)` |
| Card / screen header / card title | `card_frame(ui).show(…)`, `screen_header`, `card_title` |
| Field label and width | `field_label`, `field_width` |
| Status, progress, empty state | `status_badge`, `progress_bar`, `empty_state` |
| Single-line clipped painted text | `paint_text_clipped` |

**Icon + text pairs: use `icon_text` (or a helper built on `icon_text_job`, such as
`ActionButton`). Never place an icon and its text as two separate labels.** Separate labels
of different sizes are centred by their boxes, not by their ink, which left Phosphor glyphs
2–3.5 px below the text's cap-height centre. `icon_text_job` puts both into ONE layout job
with `valign: Center`, which measured within ±1 px at 13/15/18 pt (light and dark). The
Phosphor `FontTweak` is therefore left at its default (`y_offset_factor = 0`); a global
offset would misalign every widget that is already correct.

If a helper is missing, compose existing ones. Only when that is impossible, add a new
helper to `components.rs`, using theme constants only, and list it here.

## Rule 6: The theme is applied in ONE place

- `components::apply_theme(ctx, ResolvedTheme)` sets visuals, text styles and spacing.
  Only `App::sync_theme` (`src/ui/shell.rs`) calls it, and only when the key
  `(resolved theme, eframe system theme)` changes. Never call it every frame.
- `ThemeMode {System, Light, Dark}` (`src/appearance.rs`) persists as `theme_mode` in
  `settings.toml`. System resolves from `gsettings`, then the eframe/winit theme, then Dark,
  and re-checks when the window regains focus.
- Fonts (Phosphor regular and fill) are installed once in `App::new`.

## Rule 7: Layout and structure

- Panel order in `update`: bottom recording strip, then the library `SidePanel`, then the
  `CentralPanel`.
- The sidebar collapses below `NARROW_WINDOW_WIDTH`. Content columns use
  `CONTENT_MAX_WIDTH.min(ui.available_width())`.
- Modules: `health.rs` ("Estado y ayuda": checks, permission guide, FAQ, sidebar health
  indicator), `onboarding.rs` (first-run assistant), `shell.rs` (frame, theme sync, dialogs, shortcuts, notices), `library.rs`
  (sidebar, virtualized list, row menus, selection, settings nav), `detail.rs` (header and
  tabs), `audio_export.rs` ("Exportar → Audio (WAV)" items and the background export), `browser.rs` (Ajustes → Sistema "Integración con el navegador" card, automatic start for Meet calls, bridge health data), `transcript.rs` (transcript tab), `player.rs` (bottom audio player), `trash.rs`
  (Papelera and purge dialog), `window.rs` (window policy while recording: hide or
  minimize, show requests from the tray or a second launch, close dialog), `recording.rs`, `settings.rs`, `about.rs`, `viz.rs` (live waveform, spectrum and meters),
  `actions.rs` / `lifecycle.rs` (side effects), `components.rs`, `theme.rs`.
- Pure logic (search, grouping, selection, virtual rows, dates, theme resolution,
  transcript timestamps and matches, waveform peaks, keyboard shortcuts, environment
  checks, permission-opening strategies) lives outside `src/ui/` (`library_index.rs`,
  `appearance.rs`, `transcript_view.rs`, `waveform.rs`, `shortcuts.rs`, `health.rs`,
  `system_open.rs`) and is unit-tested. External programs run through
  `process_util::run_with_timeout` (never block the UI thread).
- Below `COMPACT_WIDTH` the detail header moves its metadata to a second line and the
  player switches to its two-row layout; recording controls stay visible.
- Mutating the database while rendering goes through a deferred action enum, for example
  `RecordingAction`.

## Rule 8: Copy

- The UI is bilingual (Ajustes → Sistema → "Idioma de la interfaz": System / Español /
  English). Every user-facing string goes through `tr!` / `trf!` / `trn!` (`src/i18n.rs`)
  with both languages; counts always use `trn!` (singular only for exactly 1). The audit in
  `tests/i18n_audit.rs` fails on empty or untranslated pairs and on Spanish literals that
  bypass the macros (mark data, not copy, with `// i18n-ignore`).
- Spanish copy is plain and neutral; English copy is natural and concise for
  non-technical users (sentence case, not a literal translation). English is often
  longer: check buttons, tabs and segmented controls at 1024×700 in both languages.
- Dates and numbers follow the language (`i18n::format_date`, `format_decimal`).
- Code, comments and tests are in English.
- Confirmation dialogs name the object and the consequences (for example, the files that
  get deleted). Escape cancels.

## Enforcement checklist (before review)

```
□ No colour, font size, spacing or radius literals outside theme.rs
□ All clickables: pointer, hover, pressed, focus, disabled, accessible label
□ Helpers from components.rs used; new helpers documented in Rule 5
□ Icon + text pairs go through icon_text / icon_text_job (no separate icon label)
□ New colour pairs added to the contrast tests
□ Checked in BOTH light and dark themes
□ cargo fmt --check && cargo clippy --all-targets && cargo test
```
