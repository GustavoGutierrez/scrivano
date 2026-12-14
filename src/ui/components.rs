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
    /// Ghost button that sits on a hovered or raised surface (`surface_hover`, e.g. the
    /// tools of a hovered transcript row), where the plain ghost hover fill would be
    /// invisible: hover adds a stronger fill and an outline, pressed a darker outline.
    GhostRaised,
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
        ButtonKind::GhostRaised => ButtonColors {
            fill: pick(Color32::TRANSPARENT, p.surface_pressed, p.surface_pressed),
            // border_strong is under 3:1 on surface_pressed (light), so the outline
            // uses the text colours, which pass on both surface_hover and surface_pressed.
            stroke: match state {
                InteractState::Hovered => Stroke::new(BORDER_WIDTH, p.text_secondary),
                InteractState::Pressed => Stroke::new(BORDER_WIDTH, p.text),
                _ => none,
            },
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
    accessible: Option<&'a str>,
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
            accessible: None,
        }
    }

    /// Accessible label when it differs from the tooltip (e.g. no tooltip while a
    /// popover is open).
    pub fn accessible(mut self, label: &'a str) -> Self {
        self.accessible = Some(label);
        self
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
        let style = IconTextStyle {
            icon_color: self.icon_color.unwrap_or(color),
            icon_family: self.icon_family.clone(),
            ..IconTextStyle::body(color)
        };
        let job = icon_text_job(self.icon.unwrap_or(""), self.label, &style);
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
        let accessible = self
            .accessible
            .or(self.tooltip)
            .unwrap_or(self.label)
            .to_string();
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

/// [`ghost_icon_button`] for controls on a hovered or raised surface (row tools that
/// appear on hover): see [`ButtonKind::GhostRaised`].
pub fn ghost_icon_button_raised(ui: &mut Ui, icon: &str, tooltip: &str) -> Response {
    ui.add(
        ActionButton::new(ButtonKind::GhostRaised, "")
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

/// Sizes and colours of an icon + text pair laid out by [`icon_text_job`].
#[derive(Clone, Debug, PartialEq)]
pub struct IconTextStyle {
    pub icon_size: f32,
    pub text_size: f32,
    pub text_color: Color32,
    pub icon_color: Color32,
    /// Font family of the icon (e.g. the Phosphor fill family); proportional by default.
    pub icon_family: Option<egui::FontFamily>,
}

impl IconTextStyle {
    /// Standard icon with body-size text, both in `color`.
    pub fn body(color: Color32) -> Self {
        Self {
            icon_size: ICON_SIZE,
            text_size: FONT_BODY,
            text_color: color,
            icon_color: color,
            icon_family: None,
        }
    }

    /// Body-size icon with metadata-size text (captions, inline status).
    pub fn meta(color: Color32) -> Self {
        Self {
            icon_size: FONT_BODY,
            text_size: FONT_META,
            ..Self::body(color)
        }
    }

    /// Standard icon with section-heading text (card titles).
    pub fn section(text_color: Color32, icon_color: Color32) -> Self {
        Self {
            text_size: FONT_SECTION,
            text_color,
            icon_color,
            ..Self::body(text_color)
        }
    }

    pub fn icon_color(mut self, color: Color32) -> Self {
        self.icon_color = color;
        self
    }
}

/// Icon, `SPACE_8` gap and text as ONE layout job with both sections vertically
/// centred on the same row (`valign: Center`). Every icon + text pair in the app goes
/// through here (buttons, menus, chips, metadata rows) so they all share one alignment.
pub fn icon_text_job(icon: &str, text: &str, style: &IconTextStyle) -> LayoutJob {
    let mut job = LayoutJob::default();
    let format = |size: f32, color: Color32| TextFormat {
        font_id: FontId::proportional(size),
        color,
        valign: Align::Center,
        ..Default::default()
    };
    if !icon.is_empty() {
        let mut icon_format = format(style.icon_size, style.icon_color);
        if let Some(family) = &style.icon_family {
            icon_format.font_id.family = family.clone();
        }
        job.append(icon, 0.0, icon_format);
    }
    if !text.is_empty() {
        let gap = if icon.is_empty() { 0.0 } else { SPACE_8 };
        job.append(text, gap, format(style.text_size, style.text_color));
    }
    job
}

/// Non-interactive icon + text label, vertically aligned (see [`icon_text_job`]).
/// Never place an icon and its text as two separate labels.
pub fn icon_text(ui: &mut Ui, icon: &str, text: &str, style: IconTextStyle) -> Response {
    ui.add(egui::Label::new(icon_text_job(icon, text, &style)))
}

/// Wrapping row of items beside [`MIN_TARGET`]-high controls (buttons, menus, links):
/// a metadata line with "Ver versiones", a job status with "Cancelar"… The row is
/// `MIN_TARGET` high and plain labels inside don't wrap, so each one is laid out as a
/// block and centred on the controls. Without it egui lays wrapping labels out as
/// flowing text from the TOP of the row, about 8 pt above the buttons' text. Items still
/// move to the next line as a whole when the row runs out of space; keep long prose out
/// of it (use [`label_beside_target`]).
pub fn control_row<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal_wrapped(|ui| {
        ui.set_row_height(MIN_TARGET);
        ui.style_mut().wrap = Some(false);
        add_contents(ui)
    })
    .inner
}

/// [`icon_text`] for one item of a wrapping row that also holds [`MIN_TARGET`]-high
/// controls (a metadata line with a menu button). egui lays wrapping labels out as
/// flowing text from the TOP of the row, ignoring the row's vertical centring, so they
/// sat above the button. As one non-breaking block the item is centred like a widget and
/// still moves to the next line as a whole when the row runs out of space.
pub fn icon_text_inline(ui: &mut Ui, icon: &str, text: &str, style: IconTextStyle) -> Response {
    ui.add(egui::Label::new(icon_text_job(icon, text, &style)).wrap(false))
}

/// Space above a text whose first line has height `first_line` so that line is centred
/// on a [`MIN_TARGET`]-high control beside it (pure; see [`label_beside_target`]).
pub fn first_line_padding(first_line: f32) -> f32 {
    ((MIN_TARGET - first_line) / 2.0).max(0.0)
}

/// Wrapping label laid out next to a [`MIN_TARGET`]-high control (a time link, a
/// checkbox row…): it is padded so its FIRST line is centred on the control, as
/// `icon_text_job` centres an icon on its text. Without it, a top-aligned row put the
/// control's label about 8 pt below the first line of text.
pub fn label_beside_target(ui: &mut Ui, mut job: LayoutJob) -> Response {
    job.wrap.max_width = ui.available_width();
    let galley = ui.fonts(|f| f.layout_job(job));
    let first = galley.rows.first().map_or(0.0, |r| r.height());
    ui.add_space(first_line_padding(first));
    ui.add(egui::Label::new(galley))
}

/// Exclusive option with a title and a one-line description (radio button).
pub fn radio_option(ui: &mut Ui, selected: bool, title: &str, description: &str) -> Response {
    let response = clickable(ui.radio(selected, body(title)));
    let indent = ui.spacing().icon_width + ui.spacing().icon_spacing;
    egui::Frame::none()
        .inner_margin(egui::Margin {
            left: indent,
            ..Default::default()
        })
        .show(ui, |ui| ui.label(meta(ui, description)));
    response
}

/// "·" separator for rows of [`icon_text`] items. It shares their row metrics (a space
/// at icon size sets the row height), so it stays centred on the text.
pub fn icon_text_separator(ui: &mut Ui, style: &IconTextStyle) -> Response {
    let mut job = icon_text_job(" ", "·", style);
    if let Some(text) = job.sections.last_mut() {
        text.leading_space = 0.0;
    }
    // A separator never breaks, and stays centred on rows that hold taller controls.
    ui.add(egui::Label::new(job).wrap(false))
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

/// Single-line secret input (shown as dots) with the minimum target height.
pub fn password_input(ui: &mut Ui, text: &mut String, width: f32) -> Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .password(true)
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
    // Placeholder colour: the menu button paints it with its hover/pressed state colour.
    let color = Color32::PLACEHOLDER;
    let text: WidgetText = if label.is_empty() {
        RichText::new(icon).size(ICON_SIZE).into()
    } else {
        icon_text_job(icon, label, &IconTextStyle::body(color)).into()
    };
    // egui 0.27 returns `None` from `menu_button` while the menu stays open (only
    // `Some` on the closing frame), so "open" is detected by the contents running.
    let mut open_now = false;
    let inner = ui.menu_button(text, |ui| {
        open_now = true;
        close_menu_on_escape(ui);
        fit_menu_width(ui, add_contents)
    });
    let accessible = if label.is_empty() { tooltip } else { label }.to_string();
    inner
        .response
        .widget_info(|| WidgetInfo::labeled(WidgetType::Button, accessible.clone()));
    let response = clickable(inner.response);
    // Hide the tooltip while the menu is open, including the frames around opening
    // and closing (it would cover the first menu items).
    let was_open_id = response.id.with("menu_was_open");
    let was_open = ui.data(|d| d.get_temp::<bool>(was_open_id).unwrap_or(false));
    ui.data_mut(|d| d.insert_temp(was_open_id, open_now));
    if open_now || was_open || response.clicked() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// Entry of a menu that opens a submenu ("Categoría ▸", "Exportar ▸"). egui draws
/// nested menu buttons with the theme's `button_padding`, which put their icon left of
/// the [`menu_item`] icons; this gives them the same left inset (`SPACE_16`), icon,
/// gap and [`MIN_TARGET`] height, with egui's arrow right-aligned.
pub fn submenu_item<R>(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    tooltip: &str,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Response {
    let padding = ui.spacing().button_padding;
    ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = SPACE_16;
        menu_button(ui, icon, label, tooltip, |ui| {
            ui.spacing_mut().button_padding = padding;
            add_contents(ui)
        })
    })
    .inner
}

/// Lays out a menu body at least [`MENU_WIDTH`] wide and as wide as its widest item was
/// on the previous frame. egui sizes a separator to the width the menu has when the
/// separator is drawn, so items wider than `MENU_WIDTH` that came AFTER it (for example
/// "Mostrar el audio (.wav) en su carpeta") left the separator short of the edge. Use it
/// for every menu and context-menu body ([`menu_button`] already does).
pub fn fit_menu_width<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let width_id = ui.id().with("scrivano_menu_width");
    let previous = ui.data(|d| d.get_temp::<f32>(width_id)).unwrap_or(0.0);
    ui.set_min_width(menu_body_width(previous));
    let inner = add_contents(ui);
    let width = ui.min_rect().width();
    if width > previous + 0.5 {
        ui.data_mut(|d| d.insert_temp(width_id, width));
        // One more frame so the separators drawn before the widest item reach the edge.
        ui.ctx().request_repaint();
    }
    inner
}

/// Width a menu body starts with: [`MENU_WIDTH`], or the widest it has been (pure).
pub fn menu_body_width(previous: f32) -> f32 {
    MENU_WIDTH.max(previous)
}

/// Closes the menu `ui` belongs to when Escape is pressed (egui 0.27 menus ignore it).
/// Call at the top of every menu / context-menu body.
pub fn close_menu_on_escape(ui: &mut Ui) {
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        ui.close_menu();
    }
}

/// Borderless icon-only menu button (e.g. "⋯" in list rows). Returns the response and
/// whether the menu is open this frame, so callers can keep the button visible while
/// its menu is shown.
pub fn ghost_menu_button(
    ui: &mut Ui,
    icon: &str,
    tooltip: &str,
    add_contents: impl FnOnce(&mut Ui),
) -> (Response, bool) {
    ghost_menu_label_button(ui, icon, "", tooltip, add_contents)
}

/// Icon-only menu button for a hovered or raised surface, styled like
/// [`ghost_icon_button_raised`] (colours from [`button_colors`] with
/// [`ButtonKind::GhostRaised`]).
pub fn ghost_menu_button_raised(
    ui: &mut Ui,
    icon: &str,
    tooltip: &str,
    add_contents: impl FnOnce(&mut Ui),
) -> (Response, bool) {
    let p = palette(ui);
    let mut open = false;
    let response = ui
        .scope(|ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            for (visuals, state) in [
                (&mut widgets.inactive, InteractState::Idle),
                (&mut widgets.hovered, InteractState::Hovered),
                (&mut widgets.active, InteractState::Pressed),
                (&mut widgets.open, InteractState::Pressed),
            ] {
                let colors = button_colors(p, ButtonKind::GhostRaised, state);
                visuals.weak_bg_fill = colors.fill;
                visuals.bg_fill = colors.fill;
                visuals.bg_stroke = colors.stroke;
                visuals.fg_stroke = Stroke::new(visuals.fg_stroke.width, colors.text);
            }
            menu_button(ui, icon, "", tooltip, |ui| {
                open = true;
                // Menu contents use the normal styles again.
                ui.style_mut().visuals = ui.ctx().style().visuals.clone();
                add_contents(ui);
            })
        })
        .inner;
    (response, open)
}

/// Borderless menu button with an icon and a label (e.g. an editable value inside a
/// metadata line). Hover and pressed still show the button fill. Same return value as
/// [`ghost_menu_button`].
pub fn ghost_menu_label_button(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    tooltip: &str,
    add_contents: impl FnOnce(&mut Ui),
) -> (Response, bool) {
    let mut open = false;
    let response = ui
        .scope(|ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            widgets.inactive.bg_stroke = Stroke::NONE;
            menu_button(ui, icon, label, tooltip, |ui| {
                open = true;
                // Menu contents use the normal (bordered) styles again.
                ui.style_mut().visuals = ui.ctx().style().visuals.clone();
                add_contents(ui);
            })
        })
        .inner;
    (response, open)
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

/// [`collapsible`] whose header row also holds actions (e.g. "Copiar"), right-aligned
/// and usable while the section is collapsed. The toggle and title fill the rest of
/// the row as one [`MIN_TARGET`]-high control (pointer, hover, pressed, focus ring;
/// Enter or Space toggles), vertically centred with the actions.
pub fn collapsible_with_actions<R>(
    ui: &mut Ui,
    id_source: impl std::hash::Hash,
    heading: impl Into<WidgetText>,
    default_open: bool,
    header_actions: impl FnOnce(&mut Ui),
    add_contents: impl FnOnce(&mut Ui) -> R,
) {
    let id = ui.make_persistent_id(id_source);
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        id,
        default_open,
    );
    let heading = heading.into();
    let header = ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), MIN_TARGET),
        egui::Layout::right_to_left(Align::Center),
        |ui| {
            header_actions(ui);
            let p = palette(ui);
            let indent = ui.spacing().indent;
            let galley = heading.into_galley(ui, Some(false), f32::INFINITY, egui::TextStyle::Body);
            let width = ui.available_width().max(indent + galley.size().x);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(width, MIN_TARGET), Sense::click());
            let response = clickable(response);
            if response.clicked() {
                state.toggle(ui);
            }
            let fill = match interact_state(ui, &response) {
                InteractState::Pressed => p.surface_pressed,
                InteractState::Hovered => p.surface_hover,
                _ => Color32::TRANSPARENT,
            };
            ui.painter().rect_filled(rect, RADIUS, fill);
            paint_focus_ring(ui, &response, rect);
            let icon_size = ui.spacing().icon_width;
            let icon_rect = Rect::from_center_size(
                egui::pos2(rect.left() + indent / 2.0, rect.center().y),
                Vec2::splat(icon_size),
            );
            let openness = state.openness(ui.ctx());
            egui::collapsing_header::paint_default_icon(
                ui,
                openness,
                &response.clone().with_new_rect(icon_rect),
            );
            let text_pos = egui::pos2(
                rect.left() + indent,
                rect.center().y - galley.size().y / 2.0,
            );
            let text = galley.text().to_string();
            ui.painter().galley(text_pos, galley, p.text);
            response
                .widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, text.clone()));
        },
    );
    state.show_body_indented(&header.response, ui, add_contents);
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

/// Row of tabs with an underline under the selected one (detail view). Returns `true`
/// when the value changed. Each tab has hover, pressed and focus states.
pub fn tab_bar<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str, &str)],
) -> bool {
    let p = palette(ui);
    let mut changed = false;
    let response = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SPACE_4;
        for (option, glyph, label) in options {
            let selected = *value == *option;
            if tab(ui, glyph, label, selected).clicked() && !selected {
                *value = *option;
                changed = true;
            }
        }
    });
    let rect = response.response.rect;
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(BORDER_WIDTH, p.border),
    );
    changed
}

/// Floating "back to top" button over the bottom-right corner of a scroll viewport.
///
/// Shown only once `offset_y` (the scroll offset of that viewport) passes
/// [`BACK_TO_TOP_OFFSET`]. Anchor it to the scroll output's `inner_rect` so it never
/// covers panels outside the scroll area. Returns `true` when clicked.
pub fn back_to_top_button(ui: &Ui, id: egui::Id, viewport: Rect, offset_y: f32) -> bool {
    if offset_y < BACK_TO_TOP_OFFSET {
        return false;
    }
    let anchor = viewport.right_bottom() - egui::vec2(SPACE_16, SPACE_16);
    egui::Area::new(id)
        .order(egui::Order::Middle)
        .pivot(Align2::RIGHT_BOTTOM)
        .fixed_pos(anchor)
        .show(ui.ctx(), |ui| {
            ui.add(
                ActionButton::new(ButtonKind::Secondary, "")
                    .icon(egui_phosphor::regular::ARROW_UP)
                    .tooltip(tr!(es: "Ir arriba", en: "Back to top")),
            )
        })
        .inner
        .clicked()
}

/// One tab of [`tab_bar`].
fn tab(ui: &mut Ui, glyph: &str, label: &str, selected: bool) -> Response {
    let p = palette(ui);
    let text_color = if selected { p.text } else { p.text_secondary };
    let mut job = LayoutJob::default();
    let format = |size: f32| TextFormat {
        font_id: FontId::proportional(size),
        color: text_color,
        valign: Align::Center,
        ..Default::default()
    };
    job.append(glyph, 0.0, format(ICON_SIZE));
    job.append(label, SPACE_8, format(FONT_BODY));
    let galley = ui.fonts(|f| f.layout_job(job));
    let size = Vec2::new(
        galley.size().x + SPACE_16 * 2.0,
        (galley.size().y + SPACE_12 * 2.0).max(MIN_TARGET),
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, selected, label));
    if ui.is_rect_visible(rect) {
        let state = interact_state(ui, &response);
        let colors = button_colors(p, ButtonKind::Ghost, state);
        ui.painter().rect_filled(rect, RADIUS, colors.fill);
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, text_color);
        if selected {
            let bar = Rect::from_min_max(
                egui::pos2(rect.left(), rect.bottom() - TAB_UNDERLINE),
                rect.right_bottom(),
            );
            ui.painter().rect_filled(bar, TAB_UNDERLINE / 2.0, p.action);
        }
        paint_focus_ring(ui, &response, rect);
    }
    clickable(response)
}

/// Framed single-line search field with a magnifier icon. `trailing` adds content at
/// the right edge (e.g. a shortcut hint or a clear button); the field takes the rest.
pub fn search_field(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    trailing: impl FnOnce(&mut Ui, &mut String),
) -> Response {
    let p = palette(ui);
    let focused = ui.memory(|m| m.has_focus(id));
    let stroke = if focused {
        Stroke::new(FOCUS_WIDTH, p.focus)
    } else {
        Stroke::new(BORDER_WIDTH, p.border_strong)
    };
    egui::Frame::none()
        .fill(p.surface)
        .stroke(stroke)
        .rounding(RADIUS)
        .inner_margin(egui::Margin::symmetric(SPACE_8, 0.0))
        .show(ui, |ui| {
            // Exactly as tall as an ActionButton (text row + its padding); the content,
            // including a "clear" button, is centred inside.
            ui.spacing_mut().interact_size.y = 0.0;
            ui.set_height(control_height(ui));
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                ui.label(icon(egui_phosphor::regular::MAGNIFYING_GLASS).color(p.text_secondary));
                // Right-to-left: the trailing content is placed first so the text field
                // takes exactly the remaining width (never widens its parent).
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    trailing(ui, text);
                    ui.add(
                        egui::TextEdit::singleline(text)
                            .id(id)
                            .frame(false)
                            .margin(Vec2::ZERO)
                            .hint_text(hint)
                            .desired_width(ui.available_width()),
                    )
                })
                .inner
            })
            .inner
        })
        .inner
}

/// Height of an [`ActionButton`] with icon and label: the taller of the label and icon
/// rows plus its vertical padding, never below [`MIN_TARGET`].
pub fn control_height(ui: &Ui) -> f32 {
    // Measured with the very layout ActionButton uses, so both always match.
    let probe = ActionButton::new(ButtonKind::Secondary, "Ag")
        .icon(egui_phosphor::regular::MAGNIFYING_GLASS)
        .layout(ui, palette(ui).text);
    (probe.size().y + 2.0 * SPACE_8).max(MIN_TARGET)
}

/// Kind of a [`notice_banner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Warning,
    Error,
}

/// What the user did with a [`notice_banner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeResponse {
    None,
    Dismissed,
    Action,
}

/// Dismissable message at the top of a view: an icon plus text (never colour alone),
/// an optional action button (e.g. "Deshacer") and a close button.
pub fn notice_banner(
    ui: &mut Ui,
    kind: NoticeKind,
    text: &str,
    action: Option<(&str, &str)>,
) -> NoticeResponse {
    let p = palette(ui);
    let (glyph, color) = notice_style(p, kind);
    let mut result = NoticeResponse::None;
    egui::Frame::none()
        .fill(p.surface)
        .stroke(Stroke::new(BORDER_WIDTH, color))
        .rounding(RADIUS)
        .inner_margin(egui::Margin::symmetric(SPACE_12, SPACE_4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ghost_icon_button(
                        ui,
                        egui_phosphor::regular::X,
                        tr!(es: "Cerrar aviso", en: "Close notice"),
                    )
                    .clicked()
                    {
                        result = NoticeResponse::Dismissed;
                    }
                    if let Some((glyph, label)) = action {
                        if secondary_button(ui, Some(glyph), label).clicked() {
                            result = NoticeResponse::Action;
                        }
                    }
                    // Icon and message as one wrapped job, centred on the buttons' row.
                    ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                        let style =
                            IconTextStyle::body(ui.visuals().text_color()).icon_color(color);
                        let mut job = icon_text_job(glyph, text, &style);
                        job.wrap.max_width = ui.available_width();
                        ui.add(egui::Label::new(job).wrap(true));
                    });
                });
            });
        });
    result
}

/// [`notice_banner`] floating over the top-right corner of `within` (the central panel), so
/// showing or hiding it never moves the content under the pointer. Its buttons stay
/// clickable; the shadow separates it from the content it covers.
pub fn toast(
    ctx: &egui::Context,
    id: egui::Id,
    within: egui::Rect,
    kind: NoticeKind,
    text: &str,
    action: Option<(&str, &str)>,
) -> NoticeResponse {
    let width = TOAST_WIDTH.min(within.width()).max(0.0);
    // Top-right: on wide windows that is free space beside the content column, away
    // from the header's buttons, the back-to-top button and the player at the bottom.
    let pos = egui::pos2(within.right() - width, within.top());
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            ui.set_max_width(width);
            egui::Frame::none()
                .rounding(RADIUS)
                .shadow(ui.visuals().popup_shadow)
                .show(ui, |ui| notice_banner(ui, kind, text, action))
                .inner
        })
        .inner
}

/// Glyph and colour of a notice kind.
fn notice_style(p: &Palette, kind: NoticeKind) -> (&'static str, Color32) {
    match kind {
        NoticeKind::Info => (egui_phosphor::regular::INFO, p.info),
        NoticeKind::Warning => (egui_phosphor::regular::WARNING, p.warning),
        NoticeKind::Error => (egui_phosphor::regular::WARNING_CIRCLE, p.destructive),
    }
}

/// Inline message inside a card (icon + wrapped text, bordered in the kind's colour).
/// Unlike [`notice_banner`] it cannot be dismissed: it explains the current state.
pub fn callout(ui: &mut Ui, kind: NoticeKind, text: &str) {
    let p = palette(ui);
    let (glyph, color) = notice_style(p, kind);
    egui::Frame::none()
        .fill(p.surface)
        .stroke(Stroke::new(BORDER_WIDTH, color))
        .rounding(RADIUS)
        .inner_margin(egui::Margin::symmetric(SPACE_12, SPACE_8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let style = IconTextStyle::body(ui.visuals().text_color()).icon_color(color);
            let mut job = icon_text_job(glyph, text, &style);
            job.wrap.max_width = ui.available_width();
            ui.add(egui::Label::new(job).wrap(true));
        });
}

/// Live level bar (0–100) without a percentage: shows that sound arrives.
pub fn level_meter(ui: &mut Ui, percent: i32, color: Color32, accessible: &str) -> Response {
    let p = palette(ui);
    let width = ui.available_width().min(FIELD_MAX_WIDTH);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, SPACE_12), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::ProgressIndicator, accessible));
    ui.painter()
        .rect_filled(rect, RADIUS_PILL, p.surface_pressed);
    let fill_w = rect.width() * percent.clamp(0, 100) as f32 / 100.0;
    if fill_w > 0.0 {
        let fill = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        ui.painter().rect_filled(fill, RADIUS_PILL, color);
    }
    response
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
    let style =
        IconTextStyle::section(ui.visuals().strong_text_color(), palette(ui).text_secondary);
    icon_text(ui, glyph, heading, style);
    ui.add_space(SPACE_8);
}

/// Card title followed by a [`help_tip`].
pub fn card_title_help(ui: &mut Ui, glyph: &str, heading: &str, help: &str) {
    ui.horizontal(|ui| {
        let style =
            IconTextStyle::section(ui.visuals().strong_text_color(), palette(ui).text_secondary);
        icon_text(ui, glyph, heading, style);
        help_tip(ui, help);
    });
    ui.add_space(SPACE_4);
}

/// Small "?" button for contextual help: the text shows as a tooltip on hover and as a
/// popover on click (Enter/Space when focused). The popover closes on Escape or a click
/// elsewhere. Use it next to settings and controls whose purpose is not obvious.
pub fn help_tip(ui: &mut Ui, text: &str) -> Response {
    let popup_id = ui.make_persistent_id(("help_tip", text));
    let open = ui.memory(|m| m.is_popup_open(popup_id));
    let button = ActionButton::new(ButtonKind::Ghost, "")
        .icon(egui_phosphor::regular::QUESTION)
        .icon_color(palette(ui).text_secondary)
        .accessible(tr!(es: "Ayuda", en: "Help"));
    // While the popover is open the same text as a tooltip would only cover it.
    let response = if open {
        ui.add(button)
    } else {
        ui.add(button.tooltip(text))
    };
    if response.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }
    egui::popup::popup_below_widget(ui, popup_id, &response, |ui| {
        ui.set_max_width(HELP_TIP_WIDTH);
        // Popups lay out justified; plain left-aligned text reads better.
        ui.with_layout(egui::Layout::top_down(Align::Min), |ui| {
            ui.add(egui::Label::new(body(text)).wrap(true));
        });
    });
    response
}

/// Label above a form field, with a [`help_tip`] after it.
pub fn field_label_help(ui: &mut Ui, text: &str, help: &str) {
    ui.horizontal(|ui| {
        ui.label(body(text).strong());
        help_tip(ui, help);
    });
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
    v.selection.bg_fill = p.text_selection;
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

    #[test]
    fn menu_body_starts_at_menu_width_and_keeps_its_widest_size() {
        assert_eq!(menu_body_width(0.0), MENU_WIDTH);
        assert_eq!(menu_body_width(MENU_WIDTH - 40.0), MENU_WIDTH);
        assert_eq!(menu_body_width(MENU_WIDTH + 90.0), MENU_WIDTH + 90.0);
    }

    use super::*;

    #[test]
    fn the_search_field_is_as_tall_as_a_button_beside_it() {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        ctx.set_fonts(fonts);
        // The app's own text sizes and spacing (min control height included).
        apply_theme(&ctx, ResolvedTheme::Light);
        let mut heights = (0.0, 0.0);
        let mut cleared = 0.0;
        // Fonts are loaded on the first frame: measure on the second.
        for _ in 0..2 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        let button = ui.add(
                            ActionButton::new(ButtonKind::Secondary, "Copiar texto")
                                .icon(egui_phosphor::regular::COPY),
                        );
                        let mut empty = String::new();
                        let field = ui
                            .scope(|ui| {
                                search_field(
                                    ui,
                                    egui::Id::new("s"),
                                    &mut empty,
                                    "Buscar",
                                    |_, _| {},
                                )
                            })
                            .response;
                        // With text typed, the "clear" button shows inside the field.
                        let mut typed = String::from("presupuesto");
                        let with_clear = ui
                            .scope(|ui| {
                                search_field(
                                    ui,
                                    egui::Id::new("t"),
                                    &mut typed,
                                    "Buscar",
                                    |ui, _| {
                                        ghost_icon_button(ui, egui_phosphor::regular::X, "Borrar");
                                    },
                                )
                            })
                            .response;
                        heights = (button.rect.height(), field.rect.height());
                        cleared = with_clear.rect.height();
                    });
                });
            });
        }
        assert!(heights.0 >= MIN_TARGET);
        assert_eq!(heights.1, heights.0, "button vs search field: {heights:?}");
        assert_eq!(cleared, heights.0, "with the clear button: {cleared}");
    }

    #[test]
    fn icon_text_job_centres_both_sections_with_a_fixed_gap() {
        let style = IconTextStyle::meta(Color32::RED).icon_color(Color32::BLUE);
        let job = icon_text_job("I", "texto", &style);
        assert_eq!(job.text, "Itexto");
        assert_eq!(job.sections.len(), 2);
        let (icon, text) = (&job.sections[0], &job.sections[1]);
        assert_eq!(icon.format.valign, Align::Center);
        assert_eq!(text.format.valign, Align::Center);
        assert_eq!(icon.format.font_id.size, FONT_BODY);
        assert_eq!(text.format.font_id.size, FONT_META);
        assert_eq!(icon.format.color, Color32::BLUE);
        assert_eq!(text.format.color, Color32::RED);
        assert_eq!(icon.leading_space, 0.0);
        assert_eq!(text.leading_space, SPACE_8);
    }

    #[test]
    fn icon_text_job_without_icon_has_no_gap() {
        let job = icon_text_job("", "solo texto", &IconTextStyle::body(Color32::RED));
        assert_eq!(job.sections.len(), 1);
        assert_eq!(job.sections[0].leading_space, 0.0);
        let job = icon_text_job("I", "", &IconTextStyle::body(Color32::RED));
        assert_eq!(job.sections.len(), 1);
        assert_eq!(job.sections[0].format.font_id.size, ICON_SIZE);
    }

    const KINDS: [ButtonKind; 8] = [
        ButtonKind::Primary,
        ButtonKind::Secondary,
        ButtonKind::Danger,
        ButtonKind::Ghost,
        ButtonKind::GhostRaised,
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
    fn raised_ghost_hover_shows_on_a_hovered_row() {
        for p in palettes() {
            let idle = button_colors(p, ButtonKind::GhostRaised, InteractState::Idle);
            let hover = button_colors(p, ButtonKind::GhostRaised, InteractState::Hovered);
            let pressed = button_colors(p, ButtonKind::GhostRaised, InteractState::Pressed);
            // At rest it is as borderless as a ghost button.
            assert_eq!(idle.fill, Color32::TRANSPARENT);
            assert_eq!(idle.stroke, Stroke::NONE);
            // The row under it is already `surface_hover`: hover must differ from it and
            // carry a visible outline.
            assert_ne!(hover.fill, p.surface_hover);
            assert_eq!(hover.stroke, Stroke::new(BORDER_WIDTH, p.text_secondary));
            // Pressed differs from hover by its stroke, not only by fill.
            assert_ne!(pressed.stroke, hover.stroke);
            assert!(pressed.stroke.width > 0.0);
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

    #[test]
    fn text_next_to_a_control_is_padded_to_centre_its_first_line() {
        // A 20 pt first line next to a 36 pt control: 8 pt above it.
        assert_eq!(first_line_padding(20.0), 8.0);
        assert_eq!(first_line_padding(MIN_TARGET), 0.0);
        assert_eq!(first_line_padding(50.0), 0.0, "never negative");
    }
}
