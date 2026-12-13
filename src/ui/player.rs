//! Single bottom player of the detail view: play/pause, ±10 s, waveform seek, speed,
//! mute and volume. Builds without `audio-playback` (or without a sound device) get
//! "Abrir archivo" and "Copiar tiempo" instead.

use std::path::Path;
use std::time::Duration;

use eframe::egui::{self, Align, Layout, Rect, Sense, Stroke, Vec2};
use egui_phosphor::regular as icons;

use super::actions::wav_path_of;
use super::components::{self, ActionButton, ButtonKind};
use super::theme::*;
use super::{App, IsolatedState, PeaksState};
use crate::capture::assemble::{isolated_track_path, session_dir_of, write_isolated_track};
use crate::capture::engine::lock;
use crate::database::RecordingEntry;
use crate::playback::{skip_target, speed_label, PlayerTrack, PLAYBACK_SPEEDS, SKIP_SECS};
use crate::shortcuts::{with_shortcut, Shortcut};
use crate::transcript_view::format_offset;
use crate::waveform::{aggregate_peaks, played_fraction, read_wav_peaks, seek_position, Peak};

/// Waveforms kept in memory (each is ~32 KB); older ones are dropped when exceeded.
const MAX_CACHED_WAVEFORMS: usize = 32;

/// What the player can do with this build and sound backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlayerMode {
    /// rodio: seek, speed and volume.
    Full,
    /// External `paplay`: only play from the start and stop.
    Basic,
    /// No playback in this build or no sound device: open the file instead.
    Unavailable,
}

impl App {
    /// Bottom player for `entry`. Call it before the content of the central panel; it
    /// does nothing when the recording has no audio file.
    pub(super) fn show_player_panel(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        let wav = wav_path_of(entry);
        if !Path::new(&wav).exists() {
            return;
        }
        let p = palette(ui);
        egui::TopBottomPanel::bottom(egui::Id::new(("player_panel", entry.id)))
            .show_separator_line(false)
            .frame(egui::Frame::none().inner_margin(egui::Margin {
                top: SPACE_12,
                ..Default::default()
            }))
            .show_inside(ui, |ui| {
                components::card_frame(ui)
                    .inner_margin(egui::Margin::symmetric(SPACE_12, SPACE_8))
                    .fill(p.surface)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.player_contents(ui, entry, &wav);
                    });
            });
    }

    fn player_contents(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry, mix: &str) {
        let mode = self.player_mode();
        let choices = self.track_choices(entry);
        let ready = self.ensure_player_wav(entry);
        if ready.is_none() {
            if self.isolated_state(entry) == Some(IsolatedState::Failed) {
                self.forget_isolated(entry);
                self.player_track = (entry.id, PlayerTrack::Mix);
                self.pending_track_switch = None;
                self.show_error(tr!(
                    es: "No se pudo preparar esa pista. Se escucha la mezcla.",
                    en: "Couldn't prepare that track. Playing the mix."
                ));
            } else {
                // Writing the single-track copy: look again shortly.
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
        } else {
            self.resume_track_switch(entry);
        }
        let wav = ready.unwrap_or_else(|| mix.to_string());
        let wav = wav.as_str();
        let total = self.recording_duration(entry);
        let position = self.playback_position(entry);
        if self.is_playback_active(entry) {
            self.player_cursor = (entry.id, position);
        }
        self.apply_volume();

        if ui.available_width() < COMPACT_WIDTH {
            let width = ui.available_width();
            self.waveform(ui, entry, width, position, total, mode);
            ui.horizontal(|ui| {
                self.transport(ui, entry, mode, position, total);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.output_controls(ui, mode, wav, position);
                    self.track_menu(ui, entry, &choices);
                });
            });
        } else {
            ui.horizontal(|ui| {
                self.transport(ui, entry, mode, position, total);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.output_controls(ui, mode, wav, position);
                    self.track_menu(ui, entry, &choices);
                    ui.add_space(SPACE_8);
                    let width = ui.available_width() - SPACE_8;
                    self.waveform(ui, entry, width, position, total, mode);
                });
            });
        }
    }

    pub(super) fn player_mode(&self) -> PlayerMode {
        #[cfg(feature = "audio-playback")]
        {
            match &self.audio_player {
                Some(player) if player.supports_controls() => PlayerMode::Full,
                Some(_) => PlayerMode::Basic,
                None => PlayerMode::Unavailable,
            }
        }
        #[cfg(not(feature = "audio-playback"))]
        PlayerMode::Unavailable
    }

    /// `entry` is loaded in the player and playing or paused.
    pub(super) fn is_playback_active(&self, entry: &RecordingEntry) -> bool {
        #[cfg(feature = "audio-playback")]
        {
            self.current_playing_id == Some(entry.id)
                && self
                    .audio_player
                    .as_ref()
                    .is_some_and(|p| p.is_playing() || p.is_paused())
        }
        #[cfg(not(feature = "audio-playback"))]
        {
            let _ = entry;
            false
        }
    }

    fn is_playing(&self, entry: &RecordingEntry) -> bool {
        #[cfg(feature = "audio-playback")]
        {
            self.current_playing_id == Some(entry.id)
                && self.audio_player.as_ref().is_some_and(|p| p.is_playing())
        }
        #[cfg(not(feature = "audio-playback"))]
        {
            let _ = entry;
            false
        }
    }

    /// Current position of `entry` in seconds: the player's when it is loaded, otherwise
    /// the last chosen moment.
    pub(super) fn playback_position(&self, entry: &RecordingEntry) -> f64 {
        #[cfg(feature = "audio-playback")]
        if self.is_playback_active(entry) {
            if let Some(player) = &self.audio_player {
                return player.get_elapsed_secs();
            }
        }
        if self.player_cursor.0 == entry.id {
            self.player_cursor.1
        } else {
            0.0
        }
    }

    /// Duration from the WAV header once its waveform is read, else the stored one.
    fn recording_duration(&self, entry: &RecordingEntry) -> f64 {
        let path = self.chosen_wav_path(entry);
        self.waveform_peaks
            .lock()
            .ok()
            .and_then(|map| match map.get(&path) {
                Some(PeaksState::Ready(peaks)) if peaks.duration_secs > 0.0 => {
                    Some(peaks.duration_secs)
                }
                _ => None,
            })
            .unwrap_or(entry.duration_secs)
    }

    fn apply_volume(&self) {
        #[cfg(feature = "audio-playback")]
        if let Some(player) = &self.audio_player {
            let volume = if self.playback_muted {
                0.0
            } else {
                self.playback_volume
            };
            player.set_volume(volume);
        }
    }

    /// Moves to `secs` keeping the play/pause state. When nothing is loaded the moment is
    /// remembered and playback starts there.
    pub(super) fn seek_to(&mut self, entry: &RecordingEntry, secs: f64) {
        let secs = secs.max(0.0);
        self.player_cursor = (entry.id, secs);
        #[cfg(feature = "audio-playback")]
        if self.is_playback_active(entry) && self.player_mode() == PlayerMode::Full {
            if let Some(player) = self.audio_player.as_mut() {
                if let Err(e) = player.seek(secs) {
                    eprintln!("[playback] Error seeking to {secs:.1}s: {e:#}");
                    self.show_error(tr!(
                        es: "No se pudo saltar a ese momento del audio.",
                        en: "Couldn't jump to that point in the audio."
                    ));
                }
            }
        }
    }

    /// Plays `entry` from `secs` (a transcript timestamp was clicked).
    pub(super) fn play_from(&mut self, entry: &RecordingEntry, secs: f64) {
        match self.player_mode() {
            PlayerMode::Full =>
            {
                #[cfg(feature = "audio-playback")]
                if self.is_playback_active(entry) {
                    self.seek_to(entry, secs);
                    if let Some(player) = self.audio_player.as_mut() {
                        player.resume();
                    }
                } else {
                    self.start_playback(entry, Some(secs));
                }
            }
            // Without seeking the best we can do is remember the moment.
            PlayerMode::Basic | PlayerMode::Unavailable => {
                self.player_cursor = (entry.id, secs.max(0.0))
            }
        }
    }

    fn skip(&mut self, entry: &RecordingEntry, delta: f64) {
        let total = self.recording_duration(entry);
        let target = skip_target(self.playback_position(entry), delta, total);
        self.seek_to(entry, target);
    }

    /// Play/pause (or play/stop with the basic backend).
    fn play_pause(&mut self, entry: &RecordingEntry) {
        #[cfg(feature = "audio-playback")]
        match self.player_mode() {
            PlayerMode::Full => {
                if self.is_playback_active(entry) {
                    self.toggle_playback(entry);
                } else {
                    let from = (self.player_cursor.0 == entry.id)
                        .then_some(self.player_cursor.1)
                        .filter(|secs| *secs < self.recording_duration(entry) - 0.5);
                    self.start_playback(entry, from);
                }
            }
            PlayerMode::Basic => {
                if self.is_playing(entry) {
                    self.stop_playback();
                } else {
                    self.start_playback(entry, None);
                }
            }
            PlayerMode::Unavailable => {}
        }
        #[cfg(not(feature = "audio-playback"))]
        let _ = entry;
    }

    /// Recording shown in the detail view, if it has audio (target of player shortcuts).
    fn player_entry(&self) -> Option<RecordingEntry> {
        if !self.detail_visible() {
            return None;
        }
        let id = self.selected_recording_id?;
        let entry = self.recordings.iter().find(|r| r.id == id)?;
        Path::new(&wav_path_of(entry))
            .exists()
            .then(|| entry.clone())
    }

    /// Space, ← and → from the shell (already filtered for text fields).
    pub(super) fn apply_player_shortcut(&mut self, shortcut: Shortcut) {
        let Some(entry) = self.player_entry() else {
            return;
        };
        let mode = self.player_mode();
        match shortcut {
            Shortcut::TogglePlayback if mode != PlayerMode::Unavailable => self.play_pause(&entry),
            Shortcut::SeekBack if mode != PlayerMode::Basic => self.skip(&entry, -SKIP_SECS),
            Shortcut::SeekForward if mode != PlayerMode::Basic => self.skip(&entry, SKIP_SECS),
            _ => {}
        }
    }

    /// −10 s, play/pause, +10 s and "elapsed / total".
    fn transport(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        mode: PlayerMode,
        position: f64,
        total: f64,
    ) {
        let can_seek = mode != PlayerMode::Basic;
        let keys = &self.keymap;
        let back_tip = with_shortcut(
            tr!(es: "Retroceder 10 segundos", en: "Back 10 seconds"),
            keys,
            Shortcut::SeekBack,
        );
        let forward_tip = with_shortcut(
            tr!(es: "Avanzar 10 segundos", en: "Forward 10 seconds"),
            keys,
            Shortcut::SeekForward,
        );
        if can_seek
            && ui
                .add(
                    ActionButton::new(ButtonKind::Ghost, "10 s")
                        .icon(icons::ARROW_COUNTER_CLOCKWISE)
                        .tooltip(&back_tip),
                )
                .clicked()
        {
            self.skip(entry, -SKIP_SECS);
        }
        if mode != PlayerMode::Unavailable {
            let playing = self.is_playing(entry);
            let (glyph, text) = match (playing, mode) {
                (true, PlayerMode::Basic) => (icons::STOP, tr!(es: "Detener", en: "Stop")),
                (true, _) => (icons::PAUSE, tr!(es: "Pausar", en: "Pause")),
                (false, _) => (icons::PLAY, tr!(es: "Reproducir", en: "Play")),
            };
            let tooltip = with_shortcut(text, &self.keymap, Shortcut::TogglePlayback);
            if ui
                .add(
                    ActionButton::new(ButtonKind::Primary, "")
                        .icon(glyph)
                        .tooltip(&tooltip),
                )
                .clicked()
            {
                self.play_pause(entry);
            }
        }
        if can_seek
            && ui
                .add(
                    ActionButton::new(ButtonKind::Ghost, "10 s")
                        .icon(icons::ARROW_CLOCKWISE)
                        .tooltip(&forward_tip),
                )
                .clicked()
        {
            self.skip(entry, SKIP_SECS);
        }
        ui.label(body(format!(
            "{} / {}",
            format_offset(position),
            format_offset(total)
        )));
    }

    /// Right-hand controls, added right to left: volume, mute and speed (or the
    /// fallback actions when there is no playback).
    fn output_controls(&mut self, ui: &mut egui::Ui, mode: PlayerMode, wav: &str, position: f64) {
        match mode {
            PlayerMode::Full => {
                let slider = ui.add_sized(
                    Vec2::new(VOLUME_SLIDER_WIDTH, MIN_TARGET),
                    egui::Slider::new(&mut self.playback_volume, 0.0..=1.0).show_value(false),
                );
                let slider =
                    components::clickable(slider).on_hover_text(tr!(es: "Volumen", en: "Volume"));
                if slider.changed() && self.playback_volume > 0.0 {
                    self.playback_muted = false;
                }
                let (glyph, tooltip) = if self.playback_muted || self.playback_volume <= 0.0 {
                    (
                        icons::SPEAKER_SLASH,
                        tr!(es: "Activar el sonido", en: "Unmute"),
                    )
                } else {
                    (icons::SPEAKER_HIGH, tr!(es: "Silenciar", en: "Mute"))
                };
                if components::ghost_icon_button(ui, glyph, tooltip).clicked() {
                    self.playback_muted = !self.playback_muted;
                }
                self.speed_menu(ui);
            }
            PlayerMode::Basic => {
                ui.label(icon(icons::INFO).color(palette(ui).text_secondary))
                    .on_hover_text(tr!(
                        es: "Con el sistema de sonido de este equipo solo se puede reproducir \
                         desde el principio. Saltar, la velocidad y el volumen no están \
                         disponibles.",
                        en: "This computer's sound system can only play from the start. \
                         Skipping, speed and volume are not available."
                    ));
            }
            PlayerMode::Unavailable => {
                if ui
                    .add(
                        ActionButton::new(
                            ButtonKind::Ghost,
                            tr!(es: "Copiar tiempo", en: "Copy time"),
                        )
                        .icon(icons::COPY)
                        .tooltip(tr!(
                            es: "Copiar el momento elegido en la onda",
                            en: "Copy the point chosen on the waveform"
                        )),
                    )
                    .clicked()
                {
                    let time = format_offset(position);
                    ui.output_mut(|o| o.copied_text = time.clone());
                    self.show_info(
                        &trf!(es: "Se copió el tiempo {time}.", en: "Copied the time {time}."),
                    );
                }
                if ui
                    .add(
                        ActionButton::new(
                            ButtonKind::Secondary,
                            tr!(es: "Abrir archivo", en: "Open file"),
                        )
                        .icon(icons::FILE_AUDIO)
                        .tooltip(tr!(
                            es: "Abrir el audio con otra aplicación",
                            en: "Open the audio in another app"
                        )),
                    )
                    .clicked()
                {
                    if let Err(e) = std::process::Command::new("xdg-open").arg(wav).spawn() {
                        eprintln!("[ui] No se pudo abrir {}: {}", wav, e);
                        self.show_error(tr!(
                            es: "No se pudo abrir el archivo de audio.",
                            en: "Couldn't open the audio file."
                        ));
                    }
                }
            }
        }
    }

    fn speed_menu(&mut self, ui: &mut egui::Ui) {
        let label = speed_label(self.playback_speed);
        let mut chosen = None;
        components::menu_button(
            ui,
            icons::GAUGE,
            &label,
            tr!(es: "Velocidad de reproducción", en: "Playback speed"),
            |ui| {
                for speed in PLAYBACK_SPEEDS {
                    let glyph = if (speed - self.playback_speed).abs() < f32::EPSILON {
                        icons::CHECK
                    } else {
                        icons::DOT_OUTLINE
                    };
                    if components::menu_item(ui, glyph, &speed_label(speed)).clicked() {
                        chosen = Some(speed);
                        ui.close_menu();
                    }
                }
            },
        );
        if let Some(speed) = chosen {
            self.playback_speed = speed;
            #[cfg(feature = "audio-playback")]
            if let Some(player) = self.audio_player.as_mut() {
                player.set_speed(speed);
            }
        }
    }

    /// Clickable/draggable waveform. Falls back to a plain track while the peaks load or
    /// when the file can't be read.
    fn waveform(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        width: f32,
        position: f64,
        total: f64,
        mode: PlayerMode,
    ) {
        let p = palette(ui);
        let interactive = mode != PlayerMode::Basic && total > 0.0;
        let sense = if interactive {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        };
        let width = width.max(MIN_TARGET * 2.0);
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, WAVEFORM_HEIGHT), sense);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Slider,
                tr!(es: "Posición de la reproducción", en: "Playback position"),
            )
        });

        let fraction_at = |x: f32| ((x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        if interactive {
            if response.dragged() {
                if let Some(pos) = response.interact_pointer_pos() {
                    self.waveform_drag = Some(fraction_at(pos.x));
                }
            }
            let released = response.drag_stopped() || response.clicked();
            if released {
                let fraction = response
                    .interact_pointer_pos()
                    .map(|pos| fraction_at(pos.x))
                    .or(self.waveform_drag);
                self.waveform_drag = None;
                if let Some(fraction) = fraction {
                    self.seek_to(entry, seek_position(total, fraction));
                }
            }
        }

        let shown = self
            .waveform_drag
            .map(|f| seek_position(total, f))
            .unwrap_or(position);
        let played = played_fraction(shown, total);
        let columns = (width / (WAVEFORM_BAR_WIDTH + WAVEFORM_BAR_GAP)).floor() as usize;
        let peaks = self.waveform_columns(ui.ctx(), entry, columns);

        if ui.is_rect_visible(rect) {
            let painter = ui.painter_at(rect.expand(FOCUS_WIDTH * 2.0));
            let played_x = rect.left() + rect.width() * played;
            match peaks {
                Some(peaks) if !peaks.is_empty() => {
                    paint_bars(&painter, rect, &peaks, played_x, p);
                }
                _ => {
                    let track =
                        Rect::from_center_size(rect.center(), Vec2::new(rect.width(), SPACE_4));
                    painter.rect_filled(track, SPACE_4 / 2.0, p.border_strong);
                    let done = Rect::from_min_max(track.min, egui::pos2(played_x, track.max.y));
                    painter.rect_filled(done, SPACE_4 / 2.0, p.track_mic);
                }
            }
            if interactive {
                if let Some(hover) = response.hover_pos() {
                    painter.vline(
                        hover.x,
                        rect.y_range(),
                        Stroke::new(BORDER_WIDTH, p.text_secondary),
                    );
                }
            }
            painter.vline(played_x, rect.y_range(), Stroke::new(FOCUS_WIDTH, p.text));
            painter.circle(
                egui::pos2(played_x, rect.center().y),
                SPACE_4 + BORDER_WIDTH,
                p.surface,
                Stroke::new(FOCUS_WIDTH, p.text),
            );
            components::paint_focus_ring(ui, &response, rect);
        }

        if interactive {
            let hover_time = response
                .hover_pos()
                .map(|pos| format_offset(seek_position(total, fraction_at(pos.x))));
            let response = components::clickable(response);
            if let Some(time) = hover_time {
                response.on_hover_text_at_pointer(trf!(es: "Ir a {time}", en: "Go to {time}"));
            }
        }
    }

    /// Peaks of `entry` re-aggregated to `columns`, starting the background read the
    /// first time. `None` while loading or when the file can't be read.
    fn waveform_columns(
        &self,
        ctx: &egui::Context,
        entry: &RecordingEntry,
        columns: usize,
    ) -> Option<Vec<Peak>> {
        let mut map = match self.waveform_peaks.lock() {
            Ok(map) => map,
            Err(e) => {
                eprintln!("[waveform] Estado bloqueado: {}", e);
                return None;
            }
        };
        let path = self.chosen_wav_path(entry);
        if !Path::new(&path).exists() {
            // A single-track copy still being written.
            return None;
        }
        match map.get(&path) {
            Some(PeaksState::Ready(peaks)) => Some(aggregate_peaks(&peaks.peaks, columns)),
            Some(PeaksState::Loading | PeaksState::Failed) => None,
            None => {
                if map.len() >= MAX_CACHED_WAVEFORMS {
                    map.retain(|_, state| matches!(state, PeaksState::Loading));
                }
                map.insert(path.clone(), PeaksState::Loading);
                let shared = self.waveform_peaks.clone();
                let ctx = ctx.clone();
                let key = path.clone();
                std::thread::spawn(move || {
                    let state = match read_wav_peaks(Path::new(&path)) {
                        Ok(peaks) => PeaksState::Ready(peaks),
                        Err(e) => {
                            eprintln!("[waveform] No se pudo leer {}: {:#}", path, e);
                            PeaksState::Failed
                        }
                    };
                    if let Ok(mut map) = shared.lock() {
                        map.insert(key, state);
                    }
                    ctx.request_repaint();
                });
                None
            }
        }
    }
}

impl App {
    /// "Mezcla / Micrófono / Sistema" of `entry` (empty unless it has two tracks).
    fn track_choices(&mut self, entry: &RecordingEntry) -> Vec<PlayerTrack> {
        if !self.player_sources.contains_key(&entry.id) {
            let sources = self
                .db
                .as_ref()
                .and_then(|db| crate::processing::tracks_of_recording(db, entry.id).ok())
                .unwrap_or_default();
            self.player_sources.insert(entry.id, sources);
        }
        let tracks: Vec<_> = self
            .player_sources
            .get(&entry.id)
            .map(|s| s.iter().map(|t| t.track).collect())
            .unwrap_or_default();
        PlayerTrack::choices(&tracks)
    }

    fn chosen_track(&self, entry: &RecordingEntry) -> PlayerTrack {
        if self.player_track.0 == entry.id {
            self.player_track.1
        } else {
            PlayerTrack::Mix
        }
    }

    /// Path of the single-track copy of the chosen track, if a track is chosen.
    fn isolated_path(&self, entry: &RecordingEntry) -> Option<std::path::PathBuf> {
        let PlayerTrack::Track(track) = self.chosen_track(entry) else {
            return None;
        };
        let source = self
            .player_sources
            .get(&entry.id)?
            .iter()
            .find(|s| s.track == track)?;
        Some(isolated_track_path(&session_dir_of(source)?, track))
    }

    /// File the player uses for `entry` (no side effects): the mix or the chosen track.
    pub(super) fn chosen_wav_path(&self, entry: &RecordingEntry) -> String {
        self.isolated_path(entry)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| wav_path_of(entry))
    }

    fn isolated_state(&self, entry: &RecordingEntry) -> Option<IsolatedState> {
        let path = self.isolated_path(entry)?;
        lock(&self.isolated_tracks).get(&path).copied()
    }

    fn forget_isolated(&mut self, entry: &RecordingEntry) {
        if let Some(path) = self.isolated_path(entry) {
            lock(&self.isolated_tracks).remove(&path);
        }
    }

    /// The file to play now, or `None` while the chosen track's copy is being written in
    /// the background (started here the first time) or could not be written.
    pub(super) fn ensure_player_wav(&mut self, entry: &RecordingEntry) -> Option<String> {
        let PlayerTrack::Track(track) = self.chosen_track(entry) else {
            return Some(wav_path_of(entry));
        };
        let Some(path) = self.isolated_path(entry) else {
            return Some(wav_path_of(entry));
        };
        let shown = path.to_string_lossy().into_owned();
        let mut map = lock(&self.isolated_tracks);
        match map.get(&path) {
            Some(IsolatedState::Ready) => return Some(shown),
            Some(IsolatedState::Building | IsolatedState::Failed) => return None,
            None if path.exists() => {
                map.insert(path, IsolatedState::Ready);
                return Some(shown);
            }
            None => {}
        }
        let source = self
            .player_sources
            .get(&entry.id)?
            .iter()
            .find(|s| s.track == track)?
            .clone();
        map.insert(path.clone(), IsolatedState::Building);
        let shared = self.isolated_tracks.clone();
        std::thread::spawn(move || {
            let state = match write_isolated_track(&source, &path) {
                Ok(_) => IsolatedState::Ready,
                Err(e) => {
                    eprintln!("[playback] No se pudo escribir {}: {e}", path.display());
                    IsolatedState::Failed
                }
            };
            lock(&shared).insert(path, state);
        });
        None
    }

    /// Changes the track keeping the position; playback continues on the new file.
    fn select_player_track(&mut self, entry: &RecordingEntry, choice: PlayerTrack) {
        if choice == self.chosen_track(entry) {
            return;
        }
        let position = self.playback_position(entry);
        let playing = self.is_playing(entry);
        if self.is_playback_active(entry) {
            self.stop_playback();
        }
        self.player_track = (entry.id, choice);
        self.player_cursor = (entry.id, position);
        self.pending_track_switch = playing.then_some((entry.id, position));
    }

    /// Starts the pending track switch once its file is ready.
    fn resume_track_switch(&mut self, entry: &RecordingEntry) {
        let Some((id, position)) = self.pending_track_switch else {
            return;
        };
        if id != entry.id {
            self.pending_track_switch = None;
            return;
        }
        self.pending_track_switch = None;
        #[cfg(feature = "audio-playback")]
        self.start_playback(entry, Some(position));
        #[cfg(not(feature = "audio-playback"))]
        let _ = position;
    }

    /// "Mezcla / Micrófono / Sistema" menu (only for dual-track recordings).
    fn track_menu(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry, choices: &[PlayerTrack]) {
        if choices.is_empty() {
            return;
        }
        let current = self.chosen_track(entry);
        let mut chosen = None;
        components::menu_button(
            ui,
            icons::WAVEFORM,
            current.label(),
            tr!(
                es: "Qué pista se escucha: la mezcla o cada fuente por separado",
                en: "Which track plays: the mix or each source on its own"
            ),
            |ui| {
                for choice in choices {
                    let glyph = if *choice == current {
                        icons::CHECK
                    } else {
                        icons::DOT_OUTLINE
                    };
                    if components::menu_item(ui, glyph, choice.label()).clicked() {
                        chosen = Some(*choice);
                        ui.close_menu();
                    }
                }
            },
        );
        if self.isolated_state(entry) == Some(IsolatedState::Building) {
            ui.spinner()
                .on_hover_text(tr!(es: "Preparando la pista…", en: "Preparing the track…"));
        }
        if let Some(choice) = chosen {
            self.select_player_track(entry, choice);
        }
    }
}

/// Mirrored min/max bars; the played part uses the track colour.
fn paint_bars(painter: &egui::Painter, rect: Rect, peaks: &[Peak], played_x: f32, p: &Palette) {
    let step = rect.width() / peaks.len() as f32;
    let half = rect.height() / 2.0;
    for (i, peak) in peaks.iter().enumerate() {
        let x = rect.left() + step * i as f32 + WAVEFORM_BAR_WIDTH / 2.0;
        let top = rect.center().y - peak.max.clamp(0.0, 1.0).max(0.04) * half;
        let bottom = rect.center().y - peak.min.clamp(-1.0, 0.0).min(-0.04) * half;
        let color = if x <= played_x {
            p.track_mic
        } else {
            p.border_strong
        };
        painter.line_segment(
            [egui::pos2(x, top), egui::pos2(x, bottom)],
            Stroke::new(WAVEFORM_BAR_WIDTH, color),
        );
    }
}
