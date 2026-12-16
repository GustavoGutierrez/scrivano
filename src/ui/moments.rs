//! Marked moments and chapters of a recording: the "Momentos y capítulos" card of the
//! detail (jump to a moment, change its kind, delete it) and the markers and chapter
//! dividers drawn between the transcript segments.

use eframe::egui;
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle};
use super::player::PlayerMode;
use super::theme::*;
use super::App;
use crate::chapters::Chapter;
use crate::database::RecordingEntry;
use crate::moments::{Moment, MomentKind};
use crate::transcript_view::format_offset;

/// Moments and chapters of the selected recording (read once per recording).
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct RecordingTimeline {
    pub moments: Vec<Moment>,
    pub chapters: Vec<Chapter>,
}

impl RecordingTimeline {
    pub fn is_empty(&self) -> bool {
        self.moments.is_empty() && self.chapters.is_empty()
    }
}

/// User intents collected while drawing and applied afterwards.
pub(super) enum MomentAction {
    PlayFrom(f64),
    SetKind(i64, MomentKind),
    Delete(i64),
}

/// Icon of a moment kind (always shown with its name: never colour alone).
pub(super) fn kind_icon(kind: MomentKind) -> &'static str {
    match kind {
        MomentKind::None => icons::BOOKMARK_SIMPLE,
        MomentKind::Decision => icons::GAVEL,
        MomentKind::Task => icons::CHECK_CIRCLE,
        MomentKind::Important => icons::STAR,
    }
}

fn jump_tooltip(can_listen: bool) -> &'static str {
    if can_listen {
        tr!(es: "Escuchar desde aquí", en: "Listen from here")
    } else {
        tr!(es: "Elegir este momento", en: "Go to this moment")
    }
}

/// A moment between transcript segments: one ghost button that jumps to it.
pub(super) fn moment_marker(ui: &mut egui::Ui, moment: &Moment, can_listen: bool) -> bool {
    let text = crate::moments::moment_line(moment);
    let tip = format!(
        "{} · {}",
        jump_tooltip(can_listen),
        crate::moments::source_label(moment.source)
    );
    ui.add(
        ActionButton::new(ButtonKind::Ghost, &text)
            .icon(kind_icon(moment.kind))
            .tooltip(&tip),
    )
    .clicked()
}

/// A chapter divider between transcript segments: a rule and a button that jumps to its
/// start ("Ana presenta · 10:05–10:22").
pub(super) fn chapter_divider(ui: &mut egui::Ui, chapter: &Chapter, can_listen: bool) -> bool {
    ui.add_space(SPACE_4);
    ui.separator();
    let text = crate::chapters::chapter_label(chapter);
    let clicked = ui
        .add(
            ActionButton::new(ButtonKind::Ghost, &text)
                .icon(icons::PRESENTATION)
                .tooltip(jump_tooltip(can_listen)),
        )
        .clicked();
    ui.add_space(SPACE_4);
    clicked
}

impl App {
    /// Moments and chapters of `entry`, read from the database once per recording (empty
    /// on error, which is logged: they are a bonus).
    pub(super) fn recording_timeline(&mut self, entry: &RecordingEntry) -> RecordingTimeline {
        if let Some((id, cached)) = &self.detail_timeline {
            if *id == entry.id {
                return cached.clone();
            }
        }
        let loaded = self
            .db
            .as_ref()
            .map(|db| {
                let moments =
                    crate::moments::of_recording(db.conn(), entry.id).unwrap_or_else(|e| {
                        eprintln!("[ui] Error cargando los momentos de {}: {}", entry.id, e);
                        Vec::new()
                    });
                let events = crate::meeting::presentation_events_of_recording(db.conn(), entry.id)
                    .unwrap_or_else(|e| {
                        eprintln!(
                            "[ui] Error cargando las presentaciones de {}: {}",
                            entry.id, e
                        );
                        Vec::new()
                    });
                RecordingTimeline {
                    moments,
                    chapters: crate::chapters::chapters(&events, entry.duration_secs),
                }
            })
            .unwrap_or_default();
        self.detail_timeline = Some((entry.id, loaded.clone()));
        loaded
    }

    /// "Momentos y capítulos" card of the summary tab. Nothing when the recording has
    /// neither.
    pub(super) fn moments_card(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        let timeline = self.recording_timeline(entry);
        if timeline.is_empty() {
            return;
        }
        let can_listen = self.player_mode() == PlayerMode::Full;
        let mut actions = Vec::new();
        let p = palette(ui);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(
                ui,
                icons::BOOKMARK_SIMPLE,
                tr!(es: "Momentos y capítulos", en: "Moments and chapters"),
            );
            for chapter in &timeline.chapters {
                if ui
                    .add(
                        ActionButton::new(
                            ButtonKind::Ghost,
                            &crate::chapters::chapter_label(chapter),
                        )
                        .icon(icons::PRESENTATION)
                        .tooltip(jump_tooltip(can_listen)),
                    )
                    .clicked()
                {
                    actions.push(MomentAction::PlayFrom(chapter.start_sec));
                }
            }
            if !timeline.chapters.is_empty() && !timeline.moments.is_empty() {
                ui.add_space(SPACE_8);
            }
            for moment in &timeline.moments {
                ui.push_id(("moment", moment.id), |ui| {
                    moment_row(ui, moment, can_listen, &mut actions);
                });
            }
            ui.add_space(SPACE_4);
            components::icon_text(
                ui,
                icons::INFO,
                tr!(
                    es: "Marca momentos mientras grabas con «Marcar», el menú de la bandeja o \
                         el atajo de teclado. Las notas con IA les dan prioridad.",
                    en: "Mark moments while recording with \"Mark\", the tray menu or the \
                         keyboard shortcut. AI notes give them priority."
                ),
                IconTextStyle::meta(p.text_secondary),
            );
        });
        ui.add_space(SPACE_16);
        for action in actions {
            self.apply_moment_action(entry, action);
        }
    }

    pub(super) fn apply_moment_action(&mut self, entry: &RecordingEntry, action: MomentAction) {
        let result = match (&action, &self.db) {
            (MomentAction::PlayFrom(secs), _) => {
                self.play_from(entry, *secs);
                return;
            }
            (_, None) => Err(rusqlite::Error::InvalidQuery),
            (MomentAction::SetKind(id, kind), Some(db)) => {
                crate::moments::set_kind(db.conn(), *id, *kind)
            }
            (MomentAction::Delete(id), Some(db)) => crate::moments::delete(db.conn(), *id),
        };
        match result {
            Ok(()) => {
                if matches!(action, MomentAction::Delete(_)) {
                    self.show_info(tr!(es: "Momento borrado.", en: "Moment deleted."));
                }
            }
            Err(e) => {
                eprintln!("[db] Error guardando el momento: {e}");
                self.show_error(tr!(
                    es: "No se pudo guardar el cambio. Inténtalo de nuevo.",
                    en: "Couldn't save the change. Please try again."
                ));
            }
        }
        // AI notes read the moments: their input changed.
        self.nb.dirty = true;
        self.detail_timeline = None;
    }
}

/// One moment of the card: time (jumps to it), kind (menu to change it), label, delete.
fn moment_row(
    ui: &mut egui::Ui,
    moment: &Moment,
    can_listen: bool,
    actions: &mut Vec<MomentAction>,
) {
    ui.horizontal(|ui| {
        ui.set_min_height(MIN_TARGET);
        let tip = format!(
            "{} · {}",
            jump_tooltip(can_listen),
            crate::moments::source_label(moment.source)
        );
        if ui
            .add(
                ActionButton::new(ButtonKind::Ghost, &format_offset(moment.offset_sec))
                    .icon(icons::PLAY)
                    .tooltip(&tip)
                    .min_width(TIMESTAMP_WIDTH),
            )
            .clicked()
        {
            actions.push(MomentAction::PlayFrom(moment.offset_sec));
        }
        components::ghost_menu_label_button(
            ui,
            kind_icon(moment.kind),
            crate::moments::kind_label(moment.kind),
            tr!(es: "Cambiar el tipo", en: "Change the type"),
            |ui| {
                for kind in MomentKind::ALL {
                    if components::menu_item(ui, kind_icon(kind), crate::moments::kind_label(kind))
                        .clicked()
                    {
                        if kind != moment.kind {
                            actions.push(MomentAction::SetKind(moment.id, kind));
                        }
                        ui.close_menu();
                    }
                }
            },
        );
        if let Some(label) = moment.label.as_deref() {
            ui.label(body_secondary(ui, label));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if components::ghost_icon_button(
                ui,
                icons::TRASH,
                tr!(es: "Borrar este momento", en: "Delete this moment"),
            )
            .clicked()
            {
                actions.push(MomentAction::Delete(moment.id));
            }
        });
    });
}
