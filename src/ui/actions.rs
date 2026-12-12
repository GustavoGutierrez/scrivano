//! Recording actions triggered from the detail view: playback, delete, export and
//! summary generation. No rendering code lives here.

use std::sync::atomic::Ordering;

use super::{format_srt_timestamp, format_time_simple, format_vtt_timestamp, App};
use crate::database::{Database, RecordingEntry};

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
            self.show_error("No se encontró una salida de sonido para reproducir el audio.");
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
            self.show_error("No se encontró el archivo de audio de esta grabación.");
            return;
        }
        let Some(player) = self.audio_player.as_mut() else {
            self.show_error("No se encontró una salida de sonido para reproducir el audio.");
            return;
        };
        player.set_speed(self.playback_speed);
        if let Err(e) = player.play(&wav_path) {
            eprintln!("[playback] Error starting playback: {e:#}");
            self.show_error("No se pudo reproducir el audio. Comprueba que el archivo existe.");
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
    pub(super) fn export_recording_transcript(&mut self, entry: &RecordingEntry, format: &str) {
        match self.write_transcript_export(entry, format) {
            Ok(path) => {
                if let Err(e) = std::process::Command::new("xdg-open").arg(&path).spawn() {
                    eprintln!("[export] No se pudo abrir {}: {}", path, e);
                }
                let name = std::path::Path::new(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or(path);
                self.show_info(&format!("Se guardó «{}» junto a la grabación.", name));
            }
            Err(e) => {
                eprintln!("[export] Error exportando {}: {}", entry.id, e);
                self.show_error(
                    "No se pudo guardar la exportación. Comprueba que la carpeta de \
                     grabaciones existe y tiene espacio.",
                );
            }
        }
    }

    fn write_transcript_export(
        &self,
        entry: &RecordingEntry,
        format: &str,
    ) -> std::io::Result<String> {
        let folder = std::path::Path::new(&entry.filepath)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let transcript_text = std::fs::read_to_string(&entry.filepath).unwrap_or_default();

        // Segments (with the user's edits) and highlights for MD/JSON/SRT/VTT. TXT and MD
        // keep the saved file, which may hold the text improved by the local AI.
        let (segments, highlights) = match &self.db {
            Some(db) => (
                db.get_segments_by_recording(entry.id).unwrap_or_default(),
                db.get_highlights_by_recording(entry.id).unwrap_or_default(),
            ),
            None => (Vec::new(), Vec::new()),
        };

        let (final_text, ext) = match format {
            "txt" => (transcript_text.clone(), "txt"),
            "md" => {
                let mut content = format!(
                    "# {}\n\n**Fecha:** {}\n**Duración:** {}\n**Tags:** {}\n\n---\n\n",
                    entry.title.as_ref().unwrap_or(&entry.filename),
                    entry.created_at,
                    entry.duration_display(),
                    entry.tags.as_ref().unwrap_or(&"Sin tags".to_string())
                );

                // Add highlights section if available
                if !highlights.is_empty() {
                    content.push_str("## Highlights\n\n");
                    for highlight in &highlights {
                        let time_str = format_time_simple(highlight.timestamp_sec);
                        let label_str = highlight
                            .label
                            .as_ref()
                            .map(|l| format!(" - {}", l))
                            .unwrap_or_default();
                        content.push_str(&format!("- **{}**{}\n", time_str, label_str));
                    }
                    content.push_str("\n---\n\n");
                }

                content.push_str(&transcript_text);
                (content, "md")
            }
            "json" => {
                let json = serde_json::json!({
                    "recording": {
                        "filename": entry.filename,
                        "created_at": entry.created_at,
                        "duration_secs": entry.duration_secs,
                        "title": entry.title,
                        "tags": entry.tags,
                    },
                    "highlights": highlights.iter().map(|h| {
                        serde_json::json!({
                            "timestamp_sec": h.timestamp_sec,
                            "label": h.label,
                        })
                    }).collect::<Vec<_>>(),
                    "segments": segments.iter().map(|s| {
                        serde_json::json!({
                            "start_sec": s.start_sec,
                            "end_sec": s.end_sec,
                            "text": s.display_text(),
                        })
                    }).collect::<Vec<_>>(),
                });
                (
                    serde_json::to_string_pretty(&json).unwrap_or_default(),
                    "json",
                )
            }
            "srt" => {
                // Generate SRT with real timestamps from segments
                let mut srt_content = String::new();
                if !segments.is_empty() {
                    for (i, segment) in segments.iter().enumerate() {
                        let start = format_srt_timestamp(segment.start_sec);
                        let end = format_srt_timestamp(segment.end_sec);
                        srt_content.push_str(&format!(
                            "{}\n{} --> {}\n{}\n\n",
                            i + 1,
                            start,
                            end,
                            segment.display_text()
                        ));
                    }
                } else {
                    // Fallback: create a single entry with full text
                    srt_content =
                        format!("1\n00:00:00,000 --> 00:00:00,000\n{}\n\n", transcript_text);
                }
                (srt_content, "srt")
            }
            "vtt" => {
                // Generate WebVTT with real timestamps from segments
                let mut vtt_content = "WEBVTT\n\n".to_string();
                if !segments.is_empty() {
                    for (i, segment) in segments.iter().enumerate() {
                        let start = format_vtt_timestamp(segment.start_sec);
                        let end = format_vtt_timestamp(segment.end_sec);
                        vtt_content.push_str(&format!(
                            "{}\n{} --> {}\n{}\n\n",
                            i + 1,
                            start,
                            end,
                            segment.display_text()
                        ));
                    }
                } else {
                    // Fallback: create a single entry with full text
                    vtt_content = format!(
                        "WEBVTT\n\n1\n00:00:00.000 --> 00:00:00.000\n{}\n\n",
                        transcript_text
                    );
                }
                (vtt_content, "vtt")
            }
            _ => (transcript_text, "txt"),
        };

        let output_path = format!("{}/export_{}_{}.{}", folder, entry.id, timestamp, ext);
        std::fs::write(&output_path, &final_text)?;
        Ok(output_path)
    }

    pub(super) fn export_recording_audio(&self, entry: &RecordingEntry, format: &str) {
        let output_path = entry.filepath.replace(".txt", &format!(".{}", format));
        if std::path::Path::new(&output_path).exists() {
            let parent = std::path::Path::new(&output_path)
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_default();
            let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
        }
    }

    /// Creates again every summary the recording already has (or the executive one).
    pub(super) fn regenerate_summaries(&mut self, recording_id: i64) {
        let mut templates: Vec<String> = self
            .load_summaries(recording_id)
            .iter()
            .map(|s| s.template.clone())
            .collect();
        templates.sort();
        templates.dedup();
        if templates.is_empty() {
            templates.push("executive".to_string());
        }
        for template in templates {
            self.generate_summary_for_recording(recording_id, &template);
        }
    }

    pub(super) fn generate_summary_for_recording(&mut self, recording_id: i64, template: &str) {
        eprintln!("[summary] ===== INICIANDO GENERACIÓN =====");
        eprintln!(
            "[summary] Recording ID: {}, Template: {}",
            recording_id, template
        );

        if !self.ollama_available {
            eprintln!("[summary] ERROR: Ollama no está disponible");
            self.show_error("Para crear resúmenes hace falta la IA local (Ollama) en marcha.");
            return;
        }
        let already_running = self
            .generating_summaries
            .lock()
            .map(|g| {
                g.get(&recording_id)
                    .is_some_and(|t| t.iter().any(|t| t == template))
            })
            .unwrap_or(false);
        if already_running {
            return;
        }

        let entry = self
            .recordings
            .iter()
            .find(|e| e.id == recording_id)
            .cloned();
        if let Some(entry) = entry {
            eprintln!(
                "[summary] Found entry: {} ({})",
                entry.filename, entry.filepath
            );
            let transcript = std::fs::read_to_string(&entry.filepath).unwrap_or_default();
            eprintln!("[summary] Transcript length: {} chars", transcript.len());
            if transcript.is_empty() {
                eprintln!("[summary] ERROR: Transcripción vacía");
                self.show_error("Esta grabación no tiene texto, así que no se puede resumir.");
                return;
            }

            // Use summary model from settings, fallback to ollama model
            let model = if !self.settings.summary_model.is_empty() {
                self.settings.summary_model.clone()
            } else {
                self.ollama_models
                    .get(self.ollama_selected_index)
                    .cloned()
                    .unwrap_or_else(|| "llama3.2".to_string())
            };

            let summary_template = match template {
                "executive" => crate::summarization::SummaryTemplate::Executive,
                "complete" => crate::summarization::SummaryTemplate::Complete,
                "tasks" => crate::summarization::SummaryTemplate::Tasks,
                "jira" => crate::summarization::SummaryTemplate::Jira,
                "decisions" => crate::summarization::SummaryTemplate::Decisions,
                _ => crate::summarization::SummaryTemplate::Executive,
            };

            // Mark this summary as generating
            match self.generating_summaries.lock() {
                Ok(mut gen) => gen
                    .entry(recording_id)
                    .or_default()
                    .push(template.to_string()),
                Err(e) => eprintln!("[summary] Estado de generación bloqueado: {}", e),
            }

            // Clear cache to force reload when generation completes
            self.summaries_cache.remove(&recording_id);

            // Get custom prompt from settings if available (clone for thread)
            let custom_prompt_str: Option<String> = match template {
                "executive" => {
                    let s = &self.settings.custom_prompt_executive;
                    if s.is_empty() {
                        None
                    } else {
                        Some(s.clone())
                    }
                }
                "tasks" => {
                    let s = &self.settings.custom_prompt_tasks;
                    if s.is_empty() {
                        None
                    } else {
                        Some(s.clone())
                    }
                }
                "decisions" => {
                    let s = &self.settings.custom_prompt_decisions;
                    if s.is_empty() {
                        None
                    } else {
                        Some(s.clone())
                    }
                }
                _ => None,
            };

            self.current_summary_recording_id = Some(recording_id);
            let recording_id_copy = recording_id;
            let template_string = template.to_string();
            let model_clone = model.to_string();
            let db_path = dirs::config_dir()
                .unwrap_or_else(|| std::path::PathBuf::from("."))
                .join("Scrivano")
                .join("recordings.db");
            let generating_clone = self.generating_summaries.clone();
            let complete_flag = self.summary_generation_complete.clone();

            std::thread::spawn(move || {
                let client = crate::ollama::OllamaClient::default_client();

                // Convert Option<String> to Option<String> (owned) for the thread
                let custom_prompt_ref: Option<String> = custom_prompt_str;

                let result = crate::summarization::generate_summary(
                    &client,
                    &transcript,
                    summary_template,
                    &model_clone,
                    custom_prompt_ref.as_deref(),
                );

                match result {
                    Ok(summary_result) => {
                        eprintln!("[summary] ===== RESUMEN GENERADO =====");
                        eprintln!(
                            "[summary] Template: {}, Recording: {}",
                            template_string, recording_id_copy
                        );
                        eprintln!(
                            "[summary] Content length: {} chars",
                            summary_result.content.len()
                        );
                        eprintln!(
                            "[summary] Content preview: '{}'",
                            summary_result
                                .content
                                .chars()
                                .take(100)
                                .collect::<String>()
                                .replace('\n', " ")
                        );
                        eprintln!(
                            "[summary] Is thinking model: {}, Has raw_thinking: {}",
                            summary_result.is_thinking_model,
                            summary_result.raw_thinking.is_some()
                        );

                        if summary_result.content.is_empty() {
                            eprintln!("[summary] WARNING: Content is EMPTY!");
                        }

                        // Save summary to database
                        eprintln!("[summary] Opening database at {:?}", db_path);
                        if let Ok(db) = Database::open(&db_path) {
                            eprintln!("[summary] Database opened successfully");
                            match db.insert_summary(
                                recording_id_copy,
                                &template_string,
                                &summary_result.content,
                                Some(&summary_result.model_name),
                                summary_result.is_thinking_model,
                                summary_result.raw_thinking.as_deref(),
                            ) {
                                Ok(id) => {
                                    eprintln!("[summary] Guardado en BD exitosamente, ID: {}", id);
                                }
                                Err(e) => {
                                    eprintln!("[summary] ERROR guardando en BD: {}", e);
                                }
                            }
                        } else {
                            eprintln!("[summary] ERROR: No se pudo abrir la base de datos");
                        }
                    }
                    Err(e) => {
                        eprintln!("[summary] ===== ERROR GENERANDO RESUMEN =====");
                        eprintln!("[summary] Error: {:?}", e);
                    }
                }

                // Remove from generating list and mark complete
                if let Ok(mut gen) = generating_clone.lock() {
                    if let Some(templates) = gen.get_mut(&recording_id_copy) {
                        templates.retain(|t| t != &template_string);
                        if templates.is_empty() {
                            gen.remove(&recording_id_copy);
                        }
                    }
                }
                eprintln!("[summary] Setting complete flag to trigger UI reload");
                complete_flag.store(true, Ordering::SeqCst);
                eprintln!("[summary] ===== THREAD COMPLETE =====");
            });
        } else {
            eprintln!(
                "[summary] ERROR: No se encontró la grabación con ID {}",
                recording_id
            );
        }
    }
}

/// Audio file of a recording (the transcript path with a `.wav` extension).
pub(super) fn wav_path_of(entry: &RecordingEntry) -> String {
    entry.filepath.replace(".txt", ".wav")
}
