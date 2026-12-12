//! Reusable UI components for Scrivano.
//!
//! Every clickable element in the app is built from these helpers so that it always gets
//! the pointing-hand cursor, distinct idle / hover / pressed / focus / disabled states and
//! an accessible label. See `.agents/rules/design-system.md` (Rule 5 and Rule 6).

use eframe::egui::{
    self, text::LayoutJob, Align, Align2, Color32, CursorIcon, FontId, Rect, Response, RichText,
    Sense, Stroke, TextFormat, Ui, Vec2, WidgetInfo, WidgetText, WidgetType,
};

use super::theme::*;
use crate::appearance::ResolvedTheme;

// ── Button state model (pure) ───────────────────────────────────────────────

/// Visual family of an [`ActionButton`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// Filled with the action colour. One per screen region.
    Primary,
    /// Outlined neutral button.
    Secondary,
    /// Filled destructive button (confirmations, stop recording).
    Danger,
    /// Borderless; used for icon buttons, menu items and toolbars.
    Ghost,
    /// Borderless text in the destructive colour (e.g. "Eliminar" inside a menu).
    GhostDanger,
    /// Navigation / segmented item; `selected` shows the selection fill and accent bar.
    Nav { selected: bool },
}

/// Interaction state of a widget for a single frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractState {
    Idle,
    Hovered,
    Pressed,
    Disabled,
}

/// Colours used to paint a button in a given state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ButtonColors {
    pub fill: Color32,
    pub stroke: Stroke,
    pub text: Color32,
}

/// Resolves the colours of a button. Pure so the state matrix can be unit-tested.
pub fn button_colors(p: &Palette, kind: ButtonKind, state: InteractState) -> ButtonColors {
    let none = Stroke::NONE;
    let outline = Stroke::new(BORDER_WIDTH, p.border_strong);
    if state == InteractState::Disabled {
        let filled = matches!(kind, ButtonKind::Primary | ButtonKind::Danger);
        return ButtonColors {
            fill: if filled {
                p.surface_pressed
            } else {
                Color32::TRANSPARENT
            },
            stroke: if kind == ButtonKind::Secondary {
                Stroke::new(BORDER_WIDTH, p.border)
            } else {
                none
            },
            text: p.text_secondary.gamma_multiply(0.7),
        };
    }
    let pick = |idle: Color32, hover: Color32, pressed: Color32| match state {
        InteractState::Hovered => hover,
        InteractState::Pressed => pressed,
        _ => idle,
    };
    match kind {
        ButtonKind::Primary => ButtonColors {
            fill: pick(p.action, p.action_hover, p.action_pressed),
            stroke: none,
            text: p.on_action,
        },
        ButtonKind::Danger => ButtonColors {
            fill: pick(p.destructive, p.destructive_hover, p.destructive_pressed),
            stroke: none,
            text: p.on_destructive,
        },
        ButtonKind::Secondary => ButtonColors {
            fill: pick(p.surface, p.surface_hover, p.surface_pressed),
            stroke: match state {
                InteractState::Idle => outline,
                _ => Stroke::new(BORDER_WIDTH, p.text_secondary),
            },
            text: p.text,
        },
        ButtonKind::Ghost => ButtonColors {
            fill: pick(Color32::TRANSPARENT, p.surface_hover, p.surface_pressed),
            stroke: none,
            text: p.text,
        },
        ButtonKind::GhostDanger => ButtonColors {
            fill: pick(Color32::TRANSPARENT, p.surface_hover, p.surface_pressed),
            stroke: none,
            text: p.destructive,
        },
        ButtonKind::Nav { selected: true } => ButtonColors {
            fill: p.selection,
            stroke: match state {
                InteractState::Hovered => Stroke::new(BORDER_WIDTH, p.border_strong),
                InteractState::Pressed => Stroke::new(BORDER_WIDTH, p.focus),
                _ => none,
            },
            text: p.text,
        },
        ButtonKind::Nav { selected: false } => ButtonColors {
            fill: pick(Color32::TRANSPARENT, p.surface_hover, p.surface_pressed),
            stroke: none,
            text: p.text,
        },
    }
}

fn interact_state(ui: &Ui, response: &Response) -> InteractState {
    if !ui.is_enabled() || !response.sense.click {
        InteractState::Disabled
    } else if response.is_pointer_button_down_on() {
        InteractState::Pressed
    } else if response.hovered() {
        InteractState::Hovered
    } else {
        InteractState::Idle
    }
}

/// Adds the pointing-hand cursor to any clickable response. Use it on every egui built-in
/// clickable that is not an [`ActionButton`] (selectable labels, combo boxes, checkboxes…).
pub fn clickable(response: Response) -> Response {
    if response.enabled() {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Paints the 2 pt keyboard focus ring around `rect` when `response` has focus.
pub fn paint_focus_ring(ui: &Ui, response: &Response, rect: Rect) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(FOCUS_WIDTH),
            RADIUS + FOCUS_WIDTH,
            Stroke::new(FOCUS_WIDTH, palette(ui).focus),
        );
    }
}

// ── ActionButton widget ─────────────────────────────────────────────────────

/// Custom button with explicit state colours, pointer cursor, focus ring and tooltip.
#[must_use = "add it with ui.add(..)"]
pub struct ActionButton<'a> {
    kind: ButtonKind,
    icon: Option<&'a str>,
    label: &'a str,
    tooltip: Option<&'a str>,
    min_width: f32,
    full_width: bool,
    align_left: bool,
    icon_family: Option<egui::FontFamily>,
    icon_color: Option<Color32>,
    enabled: bool,
}

impl<'a> ActionButton<'a> {
    pub fn new(kind: ButtonKind, label: &'a str) -> Self {
        Self {
            kind,
            icon: None,
            label,
            tooltip: None,
            min_width: 0.0,
            full_width: false,
            align_left: false,
            icon_family: None,
            icon_color: None,
            enabled: true,
        }
    }

    pub fn icon(mut self, icon: &'a str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn tooltip(mut self, tooltip: &'a str) -> Self {
        self.tooltip = Some(tooltip);
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// Disables the button without wrapping it in a child `Ui` (which would break
    /// `horizontal_wrapped` layouts).
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Stretch to the available width keeping the content centered.
    pub fn stretch(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// Font family for the icon glyph (e.g. the Phosphor *Fill* family).
    pub fn icon_family(mut self, family: egui::FontFamily) -> Self {
        self.icon_family = Some(family);
        self
    }

    /// Fixed icon colour (e.g. warning for a filled favourite star). Text keeps the state colour.
    pub fn icon_color(mut self, color: Color32) -> Self {
        self.icon_color = Some(color);
        self
    }

    /// Stretch to the available width with left-aligned content (menus, navigation).
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self.align_left = true;
        self
    }

    fn layout(&self, ui: &Ui, color: Color32) -> std::sync::Arc<egui::Galley> {
        let mut job = LayoutJob::default();
        let text_format = |size: f32| TextFormat {
            font_id: FontId::proportional(size),
            color,
            valign: Align::Center,
            ..Default::default()
        };
        if let Some(icon) = self.icon {
            let mut format = text_format(ICON_SIZE);
            if let Some(family) = &self.icon_family {
                format.font_id.family = family.clone();
            }
            if let Some(icon_color) = self.icon_color {
                format.color = icon_color;
            }
            job.append(icon, 0.0, format);
        }
        if !self.label.is_empty() {
            let gap = if self.icon.is_some() { SPACE_8 } else { 0.0 };
            job.append(self.label, gap, text_format(FONT_BODY));
        }
        ui.fonts(|f| f.layout_job(job))
    }
}

impl egui::Widget for ActionButton<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let p = palette(ui);
        let icon_only = self.label.is_empty();
        let probe = self.layout(ui, p.text);
        let padding = if icon_only {
            Vec2::splat(SPACE_8)
        } else {
            Vec2::new(SPACE_16, SPACE_8)
        };
        let mut desired = probe.size() + padding * 2.0;
        desired.x = desired.x.max(self.min_width).max(MIN_TARGET);
        desired.y = desired.y.max(MIN_TARGET);
        if self.full_width {
            desired.x = desired.x.max(ui.available_width());
        }

        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(desired, sense);
        let accessible = self.tooltip.unwrap_or(self.label).to_string();
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, accessible.clone()));

        if ui.is_rect_visible(rect) {
            let state = interact_state(ui, &response);
            let colors = button_colors(p, self.kind, state);
            ui.painter().rect(rect, RADIUS, colors.fill, colors.stroke);
            if let ButtonKind::Nav { selected: true } = self.kind {
                let bar = Rect::from_min_size(
                    rect.left_top() + Vec2::new(0.0, SPACE_8),
                    Vec2::new(SPACE_4, rect.height() - SPACE_16),
                );
                ui.painter().rect_filled(bar, SPACE_4 / 2.0, p.focus);
            }
            let galley = self.layout(ui, colors.text);
            let pos = if self.align_left {
                egui::pos2(
                    rect.left() + padding.x,
                    rect.center().y - galley.size().y / 2.0,
                )
            } else {
                rect.center() - galley.size() / 2.0
            };
            ui.painter().galley(pos, galley, colors.text);
            paint_focus_ring(ui, &response, rect);
        }

        let mut response = clickable(response);
        if let Some(tooltip) = self.tooltip {
            response = response
                .on_hover_text(tooltip)
                .on_disabled_hover_text(tooltip);
        }
        response
    }
}

/// Filled primary button (the main action of a region).
pub fn primary_button(ui: &mut Ui, icon: Option<&str>, label: &str) -> Response {
    ui.add(with_icon(
        ActionButton::new(ButtonKind::Primary, label),
        icon,
    ))
}

/// Outlined secondary button.
pub fn secondary_button(ui: &mut Ui, icon: Option<&str>, label: &str) -> Response {
    ui.add(with_icon(
        ActionButton::new(ButtonKind::Secondary, label),
        icon,
    ))
}

/// Filled destructive button.
pub fn danger_button(ui: &mut Ui, icon: Option<&str>, label: &str) -> Response {
    ui.add(with_icon(
        ActionButton::new(ButtonKind::Danger, label),
        icon,
    ))
}

/// Borderless text button.
pub fn ghost_button(ui: &mut Ui, icon: Option<&str>, label: &str) -> Response {
    ui.add(with_icon(ActionButton::new(ButtonKind::Ghost, label), icon))
}

/// Square icon-only button. `tooltip` is required: it is also the accessible label.
pub fn ghost_icon_button(ui: &mut Ui, icon: &str, tooltip: &str) -> Response {
    ui.add(
        ActionButton::new(ButtonKind::Ghost, "")
            .icon(icon)
            .tooltip(tooltip),
    )
}

/// Full-width navigation item (sidebar, settings sections).
pub fn nav_item(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> Response {
    ui.add(
        ActionButton::new(ButtonKind::Nav { selected }, label)
            .icon(icon)
            .full_width(),
    )
}

/// Full-width, left-aligned item for menus.
pub fn menu_item(ui: &mut Ui, icon: &str, label: &str) -> Response {
    ui.add(
        ActionButton::new(ButtonKind::Ghost, label)
            .icon(icon)
            .full_width(),
    )
}

/// Full-width destructive item for menus.
pub fn danger_menu_item(ui: &mut Ui, icon: &str, label: &str) -> Response {
    ui.add(
        ActionButton::new(ButtonKind::GhostDanger, label)
            .icon(icon)
            .full_width(),
    )
}

fn with_icon<'a>(button: ActionButton<'a>, icon: Option<&'a str>) -> ActionButton<'a> {
    match icon {
        Some(icon) => button.icon(icon),
        None => button,
    }
}

/// Row of mutually exclusive options inside a bordered group (e.g. theme selector).
/// Returns `true` when the value changed.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = palette(ui);
    let mut changed = false;
    egui::Frame::none()
        .stroke(Stroke::new(BORDER_WIDTH, p.border_strong))
        .rounding(RADIUS)
        .inner_margin(egui::Margin::same(SPACE_4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = SPACE_4;
                for (option, label) in options {
                    let selected = *value == *option;
                    let response = ui.add(
                        ActionButton::new(ButtonKind::Nav { selected }, label)
                            .min_width(MIN_TARGET * 3.0),
                    );
                    if response.clicked() && !selected {
                        *value = *option;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Single-line text input with the minimum target height.
pub fn text_input(ui: &mut Ui, text: &mut String, width: f32) -> Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .desired_width(width)
            .margin(Vec2::new(SPACE_8, SPACE_8)),
    )
}

// ── Wrappers for egui built-in clickables (always with pointer cursor) ─────

/// Menu button (popup) with icon, label and tooltip. The tooltip is also the accessible
/// label of icon-only menus and is hidden while the menu is open.
pub fn menu_button<R>(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    tooltip: &str,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Response {
    let text = if label.is_empty() {
        RichText::new(icon).size(ICON_SIZE)
    } else {
        RichText::new(format!("{}  {}", icon, label)).size(FONT_BODY)
    };
    let inner = ui.menu_button(text, |ui| {
        ui.set_min_width(MENU_WIDTH);
        add_contents(ui)
    });
    let accessible = if label.is_empty() { tooltip } else { label }.to_string();
    inner
        .response
        .widget_info(|| WidgetInfo::labeled(WidgetType::Button, accessible.clone()));
    let response = clickable(inner.response);
    if inner.inner.is_none() {
        response.on_hover_text(tooltip)
    } else {
        response
    }
}

/// Combo box sized to `width`, with pointer cursor on the closed box.
pub fn combo_box(
    ui: &mut Ui,
    id_source: &str,
    selected_text: impl Into<WidgetText>,
    width: f32,
    add_contents: impl FnOnce(&mut Ui),
) -> Response {
    let inner = egui::ComboBox::from_id_source(id_source)
        .selected_text(selected_text)
        .width(width)
        .show_ui(ui, add_contents);
    clickable(inner.response)
}

/// One option inside a [`combo_box`] or list.
pub fn combo_option(ui: &mut Ui, selected: bool, text: impl Into<WidgetText>) -> Response {
    clickable(ui.selectable_label(selected, text))
}

/// Checkbox with pointer cursor.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, text: impl Into<WidgetText>) -> Response {
    clickable(ui.checkbox(checked, text))
}

/// Collapsible section whose header shows the pointer cursor.
pub fn collapsible<R>(
    ui: &mut Ui,
    id_source: impl std::hash::Hash,
    heading: impl Into<WidgetText>,
    default_open: bool,
    add_contents: impl FnOnce(&mut Ui) -> R,
) {
    let response = egui::CollapsingHeader::new(heading)
        .id_source(id_source)
        .default_open(default_open)
        .show(ui, add_contents);
    let _ = clickable(response.header_response);
}

/// Pill-shaped filter chip.
pub fn chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let p = palette(ui);
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(FONT_META),
        Color32::PLACEHOLDER,
    );
    let size = Vec2::new(galley.size().x + SPACE_24, MIN_TARGET - SPACE_8);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, selected, label));
    if ui.is_rect_visible(rect) {
        let state = interact_state(ui, &response);
        let colors = button_colors(p, ButtonKind::Nav { selected }, state);
        let stroke = if selected {
            Stroke::new(BORDER_WIDTH, p.focus)
        } else {
            Stroke::new(BORDER_WIDTH, p.border_strong)
        };
        ui.painter().rect(rect, RADIUS_PILL, colors.fill, stroke);
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, colors.text);
        paint_focus_ring(ui, &response, rect);
    }
    clickable(response)
}

// ── Layout helpers ──────────────────────────────────────────────────────────

/// Card container: surface fill, 1 pt border, 8 pt radius, 16 pt padding.
pub fn card_frame(ui: &Ui) -> egui::Frame {
    let p = palette(ui);
    egui::Frame::none()
        .fill(p.surface)
        .stroke(Stroke::new(BORDER_WIDTH, p.border))
        .rounding(RADIUS)
        .inner_margin(egui::Margin::same(SPACE_16))
}

/// Screen header: title plus optional one-line description.
pub fn screen_header(ui: &mut Ui, heading: &str, subtitle: Option<&str>) {
    ui.label(title(heading));
    if let Some(sub) = subtitle {
        ui.add_space(SPACE_4);
        ui.label(body_secondary(ui, sub));
    }
    ui.add_space(SPACE_16);
}

/// Card title with a Phosphor icon.
pub fn card_title(ui: &mut Ui, glyph: &str, heading: &str) {
    ui.horizontal(|ui| {
        ui.label(icon(glyph).color(palette(ui).text_secondary));
        ui.label(section(heading));
    });
    ui.add_space(SPACE_8);
}

/// Label above a form field.
pub fn field_label(ui: &mut Ui, text: &str) {
    ui.label(body(text).strong());
    ui.add_space(SPACE_4);
}

/// Width for single form fields.
pub fn field_width(ui: &Ui) -> f32 {
    FIELD_MAX_WIDTH.min(ui.available_width())
}

/// Status pill: icon/text in `color` on a tinted background. Never rely on colour alone:
/// the text must say the state.
pub fn status_badge(ui: &mut Ui, text: &str, color: Color32) {
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_string(), FontId::proportional(FONT_META), color);
    let size = Vec2::new(galley.size().x + SPACE_16, galley.size().y + SPACE_8);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, RADIUS_PILL, color.gamma_multiply(0.14));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
}

/// Determinate progress bar with a text label (`label 42 %`).
pub fn progress_bar(ui: &mut Ui, pct: i32, color: Color32, label: &str) {
    let p = palette(ui);
    let pct = pct.clamp(0, 100);
    ui.label(meta(ui, format!("{} · {} %", label, pct)));
    ui.add_space(SPACE_4);
    let width = ui.available_width().min(FIELD_MAX_WIDTH);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, SPACE_8), Sense::hover());
    ui.painter().rect_filled(rect, SPACE_4, p.surface_pressed);
    let fill_w = rect.width() * pct as f32 / 100.0;
    if fill_w > 0.0 {
        let fill = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        ui.painter().rect_filled(fill, SPACE_4, color);
    }
}

/// Centered empty state with a large icon, a title and one line of guidance.
pub fn empty_state(ui: &mut Ui, glyph: &str, heading: &str, message: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(SPACE_32 * 2.0);
        ui.label(
            RichText::new(glyph)
                .size(ICON_SIZE_LARGE)
                .color(palette(ui).text_secondary),
        );
        ui.add_space(SPACE_12);
        ui.label(section(heading));
        ui.add_space(SPACE_4);
        ui.label(body_secondary(ui, message));
    });
}

/// Small non-interactive label badge (About section).
pub fn tech_badge(ui: &mut Ui, label: &str) {
    let p = palette(ui);
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), FontId::proportional(FONT_META), p.text);
    let size = Vec2::new(galley.size().x + SPACE_16, galley.size().y + SPACE_8);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(
        rect,
        RADIUS,
        p.surface_hover,
        Stroke::new(BORDER_WIDTH, p.border),
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, p.text);
}

/// Paints `text` left-aligned at `pos` (vertical center), clipped to `max_width` with "…".
pub fn paint_text_clipped(
    ui: &Ui,
    pos: egui::Pos2,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) {
    let mut job = LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap.max_width = max_width.max(0.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts(|f| f.layout_job(job));
    ui.painter().galley(
        Align2::LEFT_CENTER.anchor_size(pos, galley.size()).min,
        galley,
        color,
    );
}

// ── Theme application ───────────────────────────────────────────────────────

/// Builds egui [`egui::Visuals`] from the palette of `theme`.
pub fn visuals_for(theme: ResolvedTheme) -> egui::Visuals {
    let p = Palette::for_theme(theme);
    let mut v = match theme {
        ResolvedTheme::Dark => egui::Visuals::dark(),
        ResolvedTheme::Light => egui::Visuals::light(),
    };
    let rounding = egui::Rounding::same(RADIUS);
    v.override_text_color = None;
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(BORDER_WIDTH, p.border);
    v.window_rounding = rounding;
    v.menu_rounding = rounding;
    v.extreme_bg_color = p.surface;
    v.faint_bg_color = p.surface_hover;
    v.code_bg_color = p.surface_hover;
    v.hyperlink_color = p.info;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.destructive;
    v.selection.bg_fill = p.selection;
    v.selection.stroke = Stroke::new(BORDER_WIDTH, p.text);
    v.text_cursor = Stroke::new(FOCUS_WIDTH, p.focus);
    v.interact_cursor = Some(CursorIcon::PointingHand);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(BORDER_WIDTH, p.border);
    w.noninteractive.fg_stroke = Stroke::new(BORDER_WIDTH, p.text);
    w.noninteractive.rounding = rounding;

    w.inactive.bg_fill = p.surface_pressed;
    w.inactive.weak_bg_fill = p.surface;
    w.inactive.bg_stroke = Stroke::new(BORDER_WIDTH, p.border_strong);
    w.inactive.fg_stroke = Stroke::new(BORDER_WIDTH, p.text);
    w.inactive.rounding = rounding;

    w.hovered.bg_fill = p.surface_hover;
    w.hovered.weak_bg_fill = p.surface_hover;
    w.hovered.bg_stroke = Stroke::new(BORDER_WIDTH, p.text_secondary);
    w.hovered.fg_stroke = Stroke::new(1.5, p.text);
    w.hovered.rounding = rounding;

    // `active` is also used by egui for keyboard focus, so it carries the focus ring colour.
    w.active.bg_fill = p.surface_pressed;
    w.active.weak_bg_fill = p.surface_pressed;
    w.active.bg_stroke = Stroke::new(FOCUS_WIDTH, p.focus);
    w.active.fg_stroke = Stroke::new(2.0, p.text);
    w.active.rounding = rounding;

    w.open.bg_fill = p.surface_hover;
    w.open.weak_bg_fill = p.surface_hover;
    w.open.bg_stroke = Stroke::new(BORDER_WIDTH, p.focus);
    w.open.fg_stroke = Stroke::new(BORDER_WIDTH, p.text);
    w.open.rounding = rounding;
    v
}

/// Applies `theme` to the context: visuals, text sizes and spacing. Call it only when the
/// resolved theme changes (see `App::sync_theme`), never every frame.
pub fn apply_theme(ctx: &egui::Context, theme: ResolvedTheme) {
    let visuals = visuals_for(theme);
    ctx.style_mut(|style| {
        style.visuals = visuals;
        use egui::{FontFamily, TextStyle};
        style.text_styles = [
            (
                TextStyle::Heading,
                FontId::new(FONT_TITLE, FontFamily::Proportional),
            ),
            (
                TextStyle::Body,
                FontId::new(FONT_BODY, FontFamily::Proportional),
            ),
            (
                TextStyle::Button,
                FontId::new(FONT_BODY, FontFamily::Proportional),
            ),
            (
                TextStyle::Small,
                FontId::new(FONT_META, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(FONT_META, FontFamily::Monospace),
            ),
        ]
        .into();
        style.spacing.item_spacing = Vec2::new(SPACE_8, SPACE_8);
        style.spacing.button_padding = Vec2::new(SPACE_12, SPACE_8);
        style.spacing.interact_size.y = MIN_TARGET;
        style.spacing.menu_margin = egui::Margin::same(SPACE_8);
        style.spacing.window_margin = egui::Margin::same(SPACE_24);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [ButtonKind; 7] = [
        ButtonKind::Primary,
        ButtonKind::Secondary,
        ButtonKind::Danger,
        ButtonKind::Ghost,
        ButtonKind::GhostDanger,
        ButtonKind::Nav { selected: true },
        ButtonKind::Nav { selected: false },
    ];

    fn palettes() -> [&'static Palette; 2] {
        [&Palette::LIGHT, &Palette::DARK]
    }

    #[test]
    fn hover_and_pressed_are_visually_distinct_from_idle() {
        for p in palettes() {
            for kind in KINDS {
                let idle = button_colors(p, kind, InteractState::Idle);
                let hover = button_colors(p, kind, InteractState::Hovered);
                let pressed = button_colors(p, kind, InteractState::Pressed);
                assert_ne!(idle, hover, "{kind:?}: hover equals idle");
                assert_ne!(hover, pressed, "{kind:?}: pressed equals hover");
            }
        }
    }

    #[test]
    fn disabled_differs_from_idle_and_uses_secondary_text() {
        for p in palettes() {
            for kind in KINDS {
                let idle = button_colors(p, kind, InteractState::Idle);
                let disabled = button_colors(p, kind, InteractState::Disabled);
                assert_ne!(idle.text, disabled.text, "{kind:?}");
            }
        }
    }

    #[test]
    fn filled_buttons_use_on_colour_text() {
        for p in palettes() {
            for state in [
                InteractState::Idle,
                InteractState::Hovered,
                InteractState::Pressed,
            ] {
                assert_eq!(
                    button_colors(p, ButtonKind::Primary, state).text,
                    p.on_action
                );
                assert_eq!(
                    button_colors(p, ButtonKind::Danger, state).text,
                    p.on_destructive
                );
            }
        }
    }

    #[test]
    fn visuals_enable_pointer_cursor_and_track_dark_mode() {
        let dark = visuals_for(ResolvedTheme::Dark);
        let light = visuals_for(ResolvedTheme::Light);
        assert_eq!(dark.interact_cursor, Some(CursorIcon::PointingHand));
        assert_eq!(light.interact_cursor, Some(CursorIcon::PointingHand));
        assert!(dark.dark_mode);
        assert!(!light.dark_mode);
        assert_eq!(palette_for_visuals(&dark), &Palette::DARK);
        assert_eq!(palette_for_visuals(&light), &Palette::LIGHT);
        assert_eq!(dark.panel_fill, Palette::DARK.bg);
    }
}
