//! "Transcripción" tab: segments with relative timestamps, accent-insensitive search
//! with highlighted matches, click-to-listen, the line that is playing, and reversible
//! edits stored next to the original text.

use eframe::egui::{self, text::LayoutJob, Align, FontId, Layout, TextFormat};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle};
use super::player::PlayerMode;
use super::theme::*;
use super::{App, SegmentEdit};
use crate::database::{RecordingEntry, TranscriptSegment};
use crate::notebook::voices::{self, VoiceNames};
use crate::transcript_view::{
    active_segment, anchor_rows, format_offset, match_ranges, segment_matches,
};

/// Buttons the tool column of a segment has room for (voice, edit, copy).
const SEGMENT_TOOL_SLOTS: f32 = 3.0;

/// Id of the transcript search field.
const TRANSCRIPT_SEARCH_ID: &str = "transcript_search";

/// User intents collected while drawing the list and applied afterwards.
enum TranscriptAction {
    PlayFrom(f64),
    StartEdit {
        segment_id: i64,
        text: String,
    },
    SaveEdit,
    CancelEdit,
    Restore(i64),
    /// A segment's text was put on the clipboard: show the confirmation.
    Copied,
    /// Manual reassignment of a segment to another voice.
    SetSpeaker {
        segment_id: i64,
        key: String,
    },
}

impl App {
    pub(super) fn transcript_tab(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        let segments = match self.segments_cache.take() {
            Some((id, segments)) if id == entry.id => segments,
            _ => self.load_segments(entry.id),
        };
        let mut actions = Vec::new();

        if segments.is_empty() {
            self.plain_transcript(ui, entry);
        } else {
            let names = self.voice_names(entry.id);
            let keys = voices::keys_in_use(&segments);
            self.transcript_toolbar(ui, &segments, &names, !keys.is_empty());
            ui.add_space(SPACE_12);
            if self.nb.voices_open {
                self.voices_card(ui, entry, &keys);
                ui.add_space(SPACE_12);
            }
            self.segment_list(ui, entry, &segments, &names, &keys, &mut actions);
        }

        self.segments_cache = Some((entry.id, segments));
        for action in actions {
            self.apply_transcript_action(entry, action);
        }
    }

    /// Older recordings without timestamps: the saved text, read-only.
    fn plain_transcript(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        let text = self.transcript_text(entry);
        if text.trim().is_empty() {
            components::empty_state(
                ui,
                icons::ARTICLE,
                tr!(es: "No hay texto", en: "No text"),
                tr!(
                    es: "Esta grabación no tiene transcripción.",
                    en: "This recording has no transcript."
                ),
            );
            return;
        }
        ui.horizontal(|ui| {
            ui.label(meta(
                ui,
                tr!(
                    es: "Esta grabación no tiene marcas de tiempo, así que se muestra el texto \
                         completo.",
                    en: "This recording has no timestamps, so the full text is shown."
                ),
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let copy = tr!(es: "Copiar texto", en: "Copy text");
                if components::secondary_button(ui, Some(icons::COPY), copy).clicked() {
                    ui.output_mut(|o| o.copied_text = text.clone());
                }
            });
        });
        ui.add_space(SPACE_8);
        let mut view = text.as_str();
        ui.add(
            egui::TextEdit::multiline(&mut view)
                .desired_width(f32::INFINITY)
                .desired_rows(12)
                .font(editor_font()),
        );
    }

    fn transcript_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        segments: &[TranscriptSegment],
        names: &VoiceNames,
        has_voices: bool,
    ) {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if has_voices
                    && ui
                        .add(
                            ActionButton::new(
                                ButtonKind::Secondary,
                                tr!(es: "Voces", en: "Voices"),
                            )
                            .icon(icons::USERS)
                            .tooltip(tr!(
                                es: "Poner nombre a las voces de esta grabación",
                                en: "Name the voices in this recording"
                            )),
                        )
                        .clicked()
                {
                    self.nb.voices_open = !self.nb.voices_open;
                    self.nb.voice_buffers.clear();
                }
                if ui
                    .add(
                        ActionButton::new(
                            ButtonKind::Secondary,
                            tr!(es: "Copiar texto", en: "Copy text"),
                        )
                        .icon(icons::COPY)
                        .tooltip(tr!(
                            es: "Copiar toda la transcripción, con tus correcciones",
                            en: "Copy the whole transcript, with your corrections"
                        )),
                    )
                    .clicked()
                {
                    let text = transcript_copy_text(segments, names);
                    ui.output_mut(|o| o.copied_text = text);
                    self.show_info(tr!(es: "Se copió la transcripción.", en: "Transcript copied."));
                }
                let width = ui.available_width().min(FIELD_MAX_WIDTH);
                ui.allocate_ui_with_layout(
                    egui::vec2(width, MIN_TARGET),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let id = egui::Id::new(TRANSCRIPT_SEARCH_ID);
                        let field = components::search_field(
                            ui,
                            id,
                            &mut self.transcript_query,
                            tr!(es: "Buscar en la transcripción…", en: "Search the transcript…"),
                            |ui, text| {
                                if !text.is_empty()
                                    && components::ghost_icon_button(
                                        ui,
                                        icons::X,
                                        tr!(es: "Borrar búsqueda", en: "Clear search"),
                                    )
                                    .clicked()
                                {
                                    text.clear();
                                }
                            },
                        );
                        if field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            self.transcript_query.clear();
                        }
                    },
                );
            });
        });

        if !self.transcript_query.trim().is_empty() {
            let count = segments
                .iter()
                .filter(|s| segment_matches(s.display_text(), &self.transcript_query))
                .count();
            ui.add_space(SPACE_4);
            let text = match count {
                0 => {
                    let query = self.transcript_query.trim();
                    trf!(es: "Nada coincide con «{query}».", en: "Nothing matches \"{query}\".")
                }
                n => trn!(
                    n,
                    es: ["{n} fragmento coincide.", "{n} fragmentos coinciden."],
                    en: ["{n} segment matches.", "{n} segments match."]
                ),
            };
            ui.label(meta(ui, text));
        }
    }

    fn segment_list(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        segments: &[TranscriptSegment],
        names: &VoiceNames,
        keys: &[(String, usize)],
        actions: &mut Vec<TranscriptAction>,
    ) {
        let p = palette(ui);
        let focused = self
            .nb
            .focus_segment
            .filter(|(rid, _)| *rid == entry.id)
            .map(|(_, segment)| segment);
        // Voices offered when reassigning a segment: those in use, then the manual ones.
        let mut voice_keys: Vec<String> = keys.iter().map(|(k, _)| k.clone()).collect();
        for key in voices::MANUAL_KEYS {
            if !voice_keys.iter().any(|k| k == key) {
                voice_keys.push(key.to_string());
            }
        }
        let active = if self.is_playback_active(entry) {
            let starts: Vec<f64> = segments.iter().map(|s| s.start_sec).collect();
            active_segment(&starts, self.playback_position(entry))
        } else {
            None
        };
        let scroll_to_active =
            active.is_some() && self.last_active_segment != active.map(|index| (entry.id, index));
        self.last_active_segment = active.map(|index| (entry.id, index));
        let can_listen = self.player_mode() == PlayerMode::Full;
        let query = self.transcript_query.clone();
        // Chapters and marked moments sit above the segment where they happen (hidden
        // while searching: the rows around them are filtered out).
        let timeline = if query.trim().is_empty() {
            self.recording_timeline(entry)
        } else {
            super::moments::RecordingTimeline::default()
        };
        let starts: Vec<f64> = segments.iter().map(|s| s.start_sec).collect();
        let chapter_rows = anchor_rows(
            &starts,
            &timeline
                .chapters
                .iter()
                .map(|c| c.start_sec)
                .collect::<Vec<_>>(),
        );
        let moment_rows = anchor_rows(
            &starts,
            &timeline
                .moments
                .iter()
                .map(|m| m.offset_sec)
                .collect::<Vec<_>>(),
        );

        for (index, segment) in segments.iter().enumerate() {
            if !segment_matches(segment.display_text(), &query) {
                continue;
            }
            for (chapter, _) in timeline
                .chapters
                .iter()
                .zip(&chapter_rows)
                .filter(|(_, row)| **row == Some(index))
            {
                ui.push_id(("chapter", chapter.start_sec.to_bits()), |ui| {
                    if super::moments::chapter_divider(ui, chapter, can_listen) {
                        actions.push(TranscriptAction::PlayFrom(chapter.start_sec));
                    }
                });
            }
            for (moment, _) in timeline
                .moments
                .iter()
                .zip(&moment_rows)
                .filter(|(_, row)| **row == Some(index))
            {
                ui.push_id(("moment_marker", moment.id), |ui| {
                    if super::moments::moment_marker(ui, moment, can_listen) {
                        actions.push(TranscriptAction::PlayFrom(moment.offset_sec));
                    }
                });
            }
            let is_active = active == Some(index);
            let is_focused = focused == Some(segment.id);
            let row_id = egui::Id::new(("transcript_row", segment.id));
            let hovered = ui
                .data(|d| d.get_temp::<egui::Rect>(row_id))
                .is_some_and(|rect| ui.rect_contains_pointer(rect));
            let fill = if is_active {
                p.selection
            } else if is_focused {
                // Evidence followed from a summary, task, decision or answer.
                p.highlight
            } else if hovered {
                p.surface_hover
            } else {
                egui::Color32::TRANSPARENT
            };
            // A per-segment id scope: the hover-only tools of another row must not shift
            // the ids of this row's buttons between press and release.
            let row = ui
                .push_id(("transcript_segment", segment.id), |ui| {
                    egui::Frame::none()
                        .fill(fill)
                        .rounding(RADIUS)
                        .inner_margin(egui::Margin::symmetric(SPACE_8, SPACE_4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_top(|ui| {
                                let tooltip = if can_listen {
                                    tr!(es: "Escuchar desde aquí", en: "Listen from here")
                                } else {
                                    tr!(es: "Elegir este momento", en: "Go to this moment")
                                };
                                let stamp = format_offset(segment.start_sec);
                                let stamp_response = ui.add(
                                    ActionButton::new(ButtonKind::Ghost, &stamp)
                                        .icon(if is_active {
                                            icons::SPEAKER_HIGH
                                        } else {
                                            icons::PLAY
                                        })
                                        .tooltip(tooltip)
                                        .min_width(TIMESTAMP_WIDTH),
                                );
                                if stamp_response.clicked() {
                                    actions.push(TranscriptAction::PlayFrom(segment.start_sec));
                                }
                                let editing = self
                                    .segment_edit
                                    .as_ref()
                                    .is_some_and(|e| e.segment_id == segment.id);
                                if editing {
                                    self.segment_editor(ui, actions);
                                } else {
                                    let show_tools = hovered || stamp_response.has_focus();
                                    let tools = SegmentTools {
                                        show: show_tools,
                                        names,
                                        voice_keys: &voice_keys,
                                    };
                                    segment_text(ui, segment, &query, &tools, actions, p);
                                }
                            });
                        })
                })
                .inner;
            ui.data_mut(|d| d.insert_temp(row_id, row.response.rect));
            if is_active && scroll_to_active {
                row.response.scroll_to_me(Some(Align::Center));
            }
            if is_focused && self.nb.focus_scroll_pending {
                self.nb.focus_scroll_pending = false;
                row.response.scroll_to_me(Some(Align::Center));
            }
        }
    }

    /// Puts the whole transcript of `recording_id` on the clipboard, exactly as the
    /// transcript tab's "Copiar texto" does (row and header menus).
    pub(super) fn copy_transcript(&mut self, recording_id: i64) {
        let segments = self.load_segments(recording_id);
        let text = if segments.is_empty() {
            // Older recordings without timestamps: the saved text, as in the tab.
            match self
                .recordings
                .iter()
                .find(|r| r.id == recording_id)
                .cloned()
            {
                Some(entry) => self.transcript_text(&entry),
                None => String::new(),
            }
        } else {
            let names = self.voice_names(recording_id);
            transcript_copy_text(&segments, &names)
        };
        if text.trim().is_empty() {
            self.show_error(tr!(
                es: "Esta grabación todavía no tiene transcripción.",
                en: "This recording doesn't have a transcript yet."
            ));
            return;
        }
        if let Some(ctx) = &self.egui_ctx {
            ctx.output_mut(|o| o.copied_text = text);
        }
        self.show_info(tr!(es: "Se copió la transcripción.", en: "Transcript copied."));
    }

    /// Multi-line editor for the segment being corrected. Escape cancels.
    fn segment_editor(&mut self, ui: &mut egui::Ui, actions: &mut Vec<TranscriptAction>) {
        let Some(edit) = self.segment_edit.as_mut() else {
            return;
        };
        ui.vertical(|ui| {
            let field = ui.add(
                egui::TextEdit::multiline(&mut edit.buffer)
                    .desired_width(f32::INFINITY)
                    .desired_rows(2)
                    .font(editor_font()),
            );
            if edit.focus_pending {
                field.request_focus();
                edit.focus_pending = false;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                actions.push(TranscriptAction::CancelEdit);
            }
            ui.horizontal(|ui| {
                if components::primary_button(
                    ui,
                    Some(icons::CHECK),
                    tr!(es: "Guardar", en: "Save"),
                )
                .clicked()
                {
                    actions.push(TranscriptAction::SaveEdit);
                }
                if components::ghost_button(ui, None, tr!(es: "Cancelar", en: "Cancel")).clicked() {
                    actions.push(TranscriptAction::CancelEdit);
                }
                ui.label(meta(
                    ui,
                    tr!(
                        es: "Esc para cancelar. El texto original se conserva.",
                        en: "Esc to cancel. The original text is kept."
                    ),
                ));
            });
        });
    }

    fn apply_transcript_action(&mut self, entry: &RecordingEntry, action: TranscriptAction) {
        match action {
            TranscriptAction::PlayFrom(secs) => self.play_from(entry, secs),
            TranscriptAction::StartEdit { segment_id, text } => {
                self.segment_edit = Some(SegmentEdit {
                    segment_id,
                    buffer: text,
                    focus_pending: true,
                });
            }
            TranscriptAction::CancelEdit => self.segment_edit = None,
            TranscriptAction::SaveEdit => {
                if let Some(edit) = self.segment_edit.take() {
                    self.persist_segment_change(entry.id, |db| {
                        db.update_segment_text(edit.segment_id, Some(&edit.buffer))
                    });
                }
            }
            TranscriptAction::Copied => {
                self.show_info(tr!(es: "Se copió el fragmento.", en: "Segment copied."));
            }
            TranscriptAction::Restore(segment_id) => {
                self.persist_segment_change(entry.id, |db| db.restore_segment_text(segment_id));
            }
            TranscriptAction::SetSpeaker { segment_id, key } => {
                self.persist_segment_change(entry.id, |db| {
                    db.set_segment_speaker(segment_id, &key)
                });
            }
        }
    }

    fn persist_segment_change(
        &mut self,
        recording_id: i64,
        op: impl FnOnce(&crate::database::Database) -> rusqlite::Result<()>,
    ) {
        let result = match &self.db {
            Some(db) => op(db),
            None => Err(rusqlite::Error::InvalidQuery),
        };
        if let Err(e) = result {
            eprintln!("[db] Error guardando la corrección: {}", e);
            self.show_error(tr!(
                es: "No se pudo guardar la corrección. Inténtalo de nuevo.",
                en: "Couldn't save the correction. Please try again."
            ));
        } else if let Some(db) = &self.db {
            // The text file mirrors the segments; results made before become stale.
            if let Err(e) = crate::notebook::worker::write_transcript_mirror(db, recording_id) {
                eprintln!("[db] Error actualizando el archivo de texto: {}", e);
            }
        }
        self.nb.dirty = true;
        self.detail_transcript = None;
        self.segments_cache = Some((recording_id, self.load_segments(recording_id)));
    }

    /// Segments of a recording from the database (empty on error, which is reported).
    fn load_segments(&mut self, recording_id: i64) -> Vec<TranscriptSegment> {
        let Some(db) = &self.db else {
            return Vec::new();
        };
        match db.get_segments_by_recording(recording_id) {
            Ok(segments) => segments,
            Err(e) => {
                eprintln!("[db] Error cargando el texto de {}: {}", recording_id, e);
                self.show_error(tr!(
                    es: "No se pudo cargar la transcripción de esta grabación.",
                    en: "Couldn't load this recording's transcript."
                ));
                Vec::new()
            }
        }
    }
}

/// What the tools of a segment row need.
struct SegmentTools<'a> {
    show: bool,
    names: &'a VoiceNames,
    voice_keys: &'a [String],
}

/// Segment text with highlighted matches, plus edit / restore / voice tools.
fn segment_text(
    ui: &mut egui::Ui,
    segment: &TranscriptSegment,
    query: &str,
    tools: &SegmentTools<'_>,
    actions: &mut Vec<TranscriptAction>,
    p: &Palette,
) {
    let show_tools = tools.show;
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        // The tool column always keeps its width, visible or not, so hovering a row never
        // re-wraps its text (that changed the row's width and height under the pointer).
        let tools_width = SEGMENT_TOOL_SLOTS * MIN_TARGET
            + (SEGMENT_TOOL_SLOTS - 1.0) * ui.spacing().item_spacing.x;
        ui.allocate_ui_with_layout(
            egui::vec2(tools_width, MIN_TARGET),
            Layout::right_to_left(Align::Min),
            |ui| {
                ui.set_min_width(tools_width);
                if show_tools && segment.speaker_label.is_some() {
                    components::ghost_menu_button_raised(
                        ui,
                        icons::USER_SWITCH,
                        tr!(
                            es: "Cambiar la voz de este texto",
                            en: "Change the voice of this text"
                        ),
                        |ui| {
                            for key in tools.voice_keys {
                                let current =
                                    segment.speaker_label.as_deref() == Some(key.as_str());
                                let glyph = if current {
                                    icons::CHECK
                                } else {
                                    icons::DOT_OUTLINE
                                };
                                if components::menu_item(ui, glyph, tools.names.display_label(key))
                                    .clicked()
                                {
                                    if !current {
                                        actions.push(TranscriptAction::SetSpeaker {
                                            segment_id: segment.id,
                                            key: key.clone(),
                                        });
                                    }
                                    ui.close_menu();
                                }
                            }
                        },
                    );
                }
                if (show_tools || segment.is_edited())
                    && components::ghost_icon_button_raised(
                        ui,
                        icons::PENCIL_SIMPLE,
                        tr!(es: "Corregir este texto", en: "Correct this text"),
                    )
                    .clicked()
                {
                    actions.push(TranscriptAction::StartEdit {
                        segment_id: segment.id,
                        text: segment.display_text().trim().to_string(),
                    });
                }
                if show_tools
                    && components::ghost_icon_button_raised(
                        ui,
                        icons::COPY,
                        tr!(es: "Copiar este fragmento", en: "Copy this segment"),
                    )
                    .clicked()
                {
                    let text = segment.display_text().trim().to_string();
                    ui.output_mut(|o| o.copied_text = text);
                    actions.push(TranscriptAction::Copied);
                }
            },
        );
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.add_space(SPACE_8);
            // Dual-track recordings: whose voice it is (icon + text, colour of the track).
            if let Some(label) = tools.names.label_of_segment(segment) {
                let (glyph, color) = match segment.track.as_deref() {
                    Some("system") => (icons::SPEAKER_HIGH, p.track_system),
                    _ => (icons::MICROPHONE, p.track_mic),
                };
                components::icon_text(
                    ui,
                    glyph,
                    label,
                    IconTextStyle::meta(p.text_secondary).icon_color(color),
                );
            }
            let job = highlighted_job(segment.display_text().trim(), query, p);
            ui.add(egui::Label::new(job).wrap(true));
            if segment.is_edited() {
                // Restoring sits with its notice, outside the fixed tool column.
                ui.horizontal(|ui| {
                    ui.label(meta(
                        ui,
                        tr!(es: "Corregido por ti", en: "Corrected by you"),
                    ));
                    if components::ghost_icon_button_raised(
                        ui,
                        icons::ARROW_U_UP_LEFT,
                        tr!(es: "Restaurar el texto original", en: "Restore the original text"),
                    )
                    .clicked()
                    {
                        actions.push(TranscriptAction::Restore(segment.id));
                    }
                });
            } else if segment.is_ai_corrected() {
                ui.label(meta(
                    ui,
                    tr!(es: "Corregido por la IA local", en: "Corrected by local AI"),
                ));
            }
        });
    });
}

/// Text of "Copiar texto": one line per segment, prefixed by its voice when it has one,
/// with the user's corrections. Shared by the transcript tab and the row menus.
pub(super) fn transcript_copy_text(segments: &[TranscriptSegment], names: &VoiceNames) -> String {
    segments
        .iter()
        .map(|s| match names.label_of_segment(s) {
            Some(voice) => format!("{voice}: {}", s.display_text().trim()),
            None => s.display_text().trim().to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Text with every match of `query` on the highlight colour.
fn highlighted_job(text: &str, query: &str, p: &Palette) -> LayoutJob {
    let plain = TextFormat {
        font_id: FontId::proportional(FONT_BODY),
        color: p.text,
        ..Default::default()
    };
    let marked = TextFormat {
        background: p.highlight,
        ..plain.clone()
    };
    let mut job = LayoutJob::default();
    let mut cursor = 0;
    for range in match_ranges(text, query) {
        if range.start > cursor {
            job.append(&text[cursor..range.start], 0.0, plain.clone());
        }
        job.append(&text[range.clone()], 0.0, marked.clone());
        cursor = range.end;
    }
    if cursor < text.len() {
        job.append(&text[cursor..], 0.0, plain);
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(text: &str, voice: Option<&str>, edited: Option<&str>) -> TranscriptSegment {
        TranscriptSegment {
            id: 1,
            recording_id: 1,
            start_sec: 0.0,
            end_sec: 1.0,
            text: text.to_string(),
            speaker_label: voice.map(str::to_string),
            edited_text: edited.map(str::to_string),
            track: None,
            corrected_text: None,
        }
    }

    #[test]
    fn copied_transcript_has_one_line_per_segment_with_its_voice_and_edits() {
        let segments = [
            seg(" Hola. ", Some("Ana"), None),
            seg("Está bien.", None, Some("Todo bien.")),
        ];
        let text = transcript_copy_text(&segments, &VoiceNames::default());
        assert_eq!(text, "Ana: Hola.\nTodo bien.");
    }
}
