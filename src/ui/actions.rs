//! Recording actions triggered from the detail view: playback, delete, export and
//! AI requests. No rendering code lives here.

use super::App;
use crate::database::RecordingEntry;
use crate::export;
use crate::notebook::model::ArtifactKind;
use crate::notebook::worker::AUTO_KINDS;

impl App {
    /// Plays, pauses or resumes `entry`. Errors are shown to the user.
    #[cfg(feature = "audio-playback")]
    pub(super) fn toggle_playback(&mut self, entry: &RecordingEntry) {
        let playing = self.current_playing_id == Some(entry.id)
            && self.audio_player.as_ref().is_some_and(|p| p.is_playing());
        if !playing {
            if let Some(reason) = self.playback_blocked_reason() {
                self.show_info(reason);
                return;
            }
        }
        let Some(player) = self.audio_player.as_mut() else {
            self.show_error(tr!(
                es: "No se encontró una salida de sonido para reproducir el audio.",
                en: "No sound output was found to play the audio.",
            ));
            return;
        };
        if self.current_playing_id == Some(entry.id) {
            if player.is_playing() {
                player.pause();
                return;
            }
            if player.is_paused() {
                player.resume();
                return;
            }
        }
        self.start_playback(entry, None);
    }

    /// Starts `entry` from the beginning, or from `from_secs`.
    #[cfg(feature = "audio-playback")]
    pub(super) fn start_playback(&mut self, entry: &RecordingEntry, from_secs: Option<f64>) {
        if let Some(reason) = self.playback_blocked_reason() {
            self.show_info(reason);
            return;
        }
        // The chosen track ("Micrófono" / "Sistema") may still be being written: start
        // as soon as it is ready.
        let Some(wav_path) = self.ensure_player_wav(entry) else {
            self.pending_track_switch = Some((entry.id, from_secs.unwrap_or(0.0)));
            return;
        };
        if !std::path::Path::new(&wav_path).exists() {
            eprintln!("[playback] WAV file not found: {}", wav_path);
            self.show_error(tr!(
                es: "No se encontró el archivo de audio de esta grabación.",
                en: "The audio file of this recording wasn't found.",
            ));
            return;
        }
        let Some(player) = self.audio_player.as_mut() else {
            self.show_error(tr!(
                es: "No se encontró una salida de sonido para reproducir el audio.",
                en: "No sound output was found to play the audio.",
            ));
            return;
        };
        player.set_speed(self.playback_speed);
        if let Err(e) = player.play(&wav_path) {
            eprintln!("[playback] Error starting playback: {e:#}");
            self.show_error(tr!(
                es: "No se pudo reproducir el audio. Comprueba que el archivo existe.",
                en: "Couldn't play the audio. Check that the file exists.",
            ));
            return;
        }
        self.current_playing_id = Some(entry.id);
        if let Some(secs) = from_secs.filter(|s| *s > 0.0) {
            if let Err(e) = player.seek(secs) {
                eprintln!("[playback] Error seeking to {secs:.1}s: {e:#}");
            }
        }
    }

    pub(super) fn stop_playback(&mut self) {
        #[cfg(feature = "audio-playback")]
        {
            if let Some(ref mut player) = self.audio_player {
                player.stop();
            }
            self.current_playing_id = None;
        }
    }

    /// Writes the transcript of `entry` in `format` next to the recording and opens it.
    /// Every format comes from the same exporter: the stored segments with the
    /// corrections and the voice names (old recordings without segments: the saved text).
    pub(super) fn export_recording_transcript(&mut self, entry: &RecordingEntry, format: &str) {
        let doc = match &self.db {
            Some(db) => crate::export::load_doc(db, entry),
            None => Err(anyhow::anyhow!("sin biblioteca")), // i18n-ignore (log only)
        };
        let content = doc.map(|doc| match format {
            "md" => (export::to_markdown(&doc), "md"),
            "json" => (export::to_json(&doc), "json"),
            "srt" => (export::to_srt(&doc), "srt"),
            "vtt" => (export::to_vtt(&doc), "vtt"),
            _ => (export::to_txt(&doc), "txt"),
        });
        match content {
            Ok((text, ext)) => self.save_export(entry, "export", ext, &text),
            Err(e) => {
                eprintln!(
                    "[export] no se pudo preparar la exportación de {}: {e}",
                    entry.id
                );
                self.show_error(tr!(
                    es: "No se pudo leer la grabación para exportarla.",
                    en: "Couldn't read the recording to export it.",
                ));
            }
        }
    }

    /// Writes `content` next to the recording, opens it and tells the user.
    pub(super) fn save_export(
        &mut self,
        entry: &RecordingEntry,
        stem: &str,
        ext: &str,
        content: &str,
    ) {
        let folder = std::path::Path::new(&entry.filepath)
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default();
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = folder.join(format!("{stem}_{}_{timestamp}.{ext}", entry.id));
        match std::fs::write(&path, content) {
            Ok(()) => {
                if let Err(e) = std::process::Command::new("xdg-open").arg(&path).spawn() {
                    eprintln!("[export] no se pudo abrir el archivo: {e}");
                }
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.show_info(&trf!(
                    es: "Se guardó «{name}» junto a la grabación.",
                    en: "Saved \"{name}\" next to the recording.",
                ));
            }
            Err(e) => {
                eprintln!("[export] error exportando {}: {e}", entry.id);
                self.show_error(tr!(
                    es: "No se pudo guardar la exportación. Comprueba que la carpeta de \
                     grabaciones existe y tiene espacio.",
                    en: "Couldn't save the export. Check that the recordings folder exists \
                     and has free space.",
                ));
            }
        }
    }

    pub(super) fn export_recording_audio(&self, entry: &RecordingEntry, format: &str) {
        let output_path = crate::recording_folder::mix_path_for_transcript(&entry.filepath)
            .with_extension(format);
        if std::path::Path::new(&output_path).exists() {
            let parent = std::path::Path::new(&output_path)
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_default();
            let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
        }
    }

    /// "Recalcular resúmenes": asks again for every result the recording has (or the
    /// automatic ones). Results whose input did not change are kept.
    pub(super) fn regenerate_summaries(&mut self, recording_id: i64) {
        let existing: Vec<ArtifactKind> = match &self.db {
            Some(db) => ArtifactKind::PER_RECORDING
                .into_iter()
                .filter(|k| {
                    crate::notebook::artifacts::latest(db.conn(), recording_id, *k)
                        .ok()
                        .flatten()
                        .is_some()
                })
                .collect(),
            None => Vec::new(),
        };
        let kinds = if existing.is_empty() {
            AUTO_KINDS.to_vec()
        } else {
            existing
        };
        for kind in kinds {
            self.request_artifact(recording_id, kind);
        }
    }

    /// Queues one AI result of a recording (from a menu or a "Crear" button).
    pub(super) fn generate_summary_for_recording(&mut self, recording_id: i64, template: &str) {
        if let Some(kind) = ArtifactKind::from_key(template) {
            self.request_artifact(recording_id, kind);
        }
    }
}

/// Audio mix of a recording, in either layout (see [`crate::recording_folder`]).
pub(super) fn wav_path_of(entry: &RecordingEntry) -> String {
    crate::recording_folder::mix_path_for_transcript(&entry.filepath)
        .to_string_lossy()
        .into_owned()
}
