//! Recording actions triggered from the detail view: playback, delete, export and
//! summary generation. No rendering code lives here.

use std::sync::atomic::Ordering;

use super::{format_srt_timestamp, format_time_simple, format_vtt_timestamp, App};
use crate::database::{Database, RecordingEntry};

impl App {
    /// Plays, pauses or resumes `entry`. Only compiled with the `audio-playback` feature.
    #[cfg(feature = "audio-playback")]
    pub(super) fn toggle_playback(&mut self, entry: &RecordingEntry) {
        #[cfg(feature = "audio-playback")]
        {
            // Find the .wav file for this recording
            let wav_path = entry.filepath.replace(".txt", ".wav");

            if let Some(ref mut player) = self.audio_player {
                if self.current_playing_id == Some(entry.id) {
                    if player.is_playing() {
                        player.pause();
                    } else if player.is_paused() {
                        player.resume();
                    } else {
                        // Start playing from beginning - use .wav file
                        if std::path::Path::new(&wav_path).exists() {
                            match player.play(&wav_path) {
                                Ok(_) => {
                                    self.current_playing_id = Some(entry.id);
                                }
                                Err(e) => {
                                    eprintln!("[playback] Error starting playback: {e}");
                                }
                            }
                        } else {
                            eprintln!("[playback] WAV file not found: {}", wav_path);
                        }
                    }
                } else {
                    // Play new file - use .wav file
                    if std::path::Path::new(&wav_path).exists() {
                        match player.play(&wav_path) {
                            Ok(_) => {
                                self.current_playing_id = Some(entry.id);
                            }
                            Err(e) => {
                                eprintln!("[playback] Error starting playback: {e}");
                            }
                        }
                    } else {
                        eprintln!("[playback] WAV file not found: {}", wav_path);
                    }
                }
            } else {
                eprintln!("[playback] Audio player backend is not available");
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

    pub(super) fn delete_recording(&mut self, recording_id: i64) {
        eprintln!(
            "[delete] Iniciando eliminación de grabación {}",
            recording_id
        );

        // Find the recording to get file paths
        let recording = self
            .recordings
            .iter()
            .find(|r| r.id == recording_id)
            .cloned();

        if let Some(rec) = recording {
            // Delete associated files
            let base_path = rec.filepath.replace(".txt", "");

            // Files to delete
            let files_to_delete = vec![
                format!("{}.txt", base_path),
                format!("{}.wav", base_path),
                format!("{}.mp3", base_path),
                format!("{}.flac", base_path),
            ];

            for file_path in files_to_delete {
                if std::path::Path::new(&file_path).exists() {
                    match std::fs::remove_file(&file_path) {
                        Ok(_) => eprintln!("[delete] Archivo eliminado: {}", file_path),
                        Err(e) => eprintln!("[delete] Error eliminando {}: {}", file_path, e),
                    }
                }
            }

            // Delete from database
            if let Some(db) = &self.db {
                match db.delete_recording(recording_id) {
                    Ok(_) => {
                        eprintln!(
                            "[delete] Grabación {} eliminada de la base de datos",
                            recording_id
                        );
                    }
                    Err(e) => {
                        eprintln!("[delete] Error eliminando de DB: {}", e);
                    }
                }
            }

            // Clear from cache
            self.summaries_cache.remove(&recording_id);

            // Reload recordings list
            self.reload_recordings();

            // If currently playing this recording, stop playback
            if self.current_playing_id == Some(recording_id) {
                self.stop_playback();
            }

            // If this was selected, clear the detail view
            if self.selected_recording_id == Some(recording_id) {
                self.selected_recording_id = None;
                self.detail_transcript = None;
            }

            // Leave rename mode if the renamed recording no longer exists
            if self.editing_recording_id == Some(recording_id) {
                self.cancel_rename();
            }

            eprintln!(
                "[delete] Eliminación completada para grabación {}",
                recording_id
            );
        }
    }

    pub(super) fn export_recording_transcript(&self, entry: &RecordingEntry, format: &str) {
        let folder = std::path::Path::new(&entry.filepath)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let transcript_text = std::fs::read_to_string(&entry.filepath).unwrap_or_default();

        // Load segments and highlights from database for SRT/VTT/JSON
        let db_path = dirs::config_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("Scrivano")
            .join("recordings.db");

        let (segments, highlights) = if let Ok(db) = Database::open(&db_path) {
            let segs = db.get_segments_by_recording(entry.id).unwrap_or_default();
            let highs = db.get_highlights_by_recording(entry.id).unwrap_or_default();
            (segs, highs)
        } else {
            (Vec::new(), Vec::new())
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
                            "text": s.text,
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
                            segment.text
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
                            segment.text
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
        if std::fs::write(&output_path, &final_text).is_ok() {
            let _ = std::process::Command::new("xdg-open")
                .arg(&output_path)
                .spawn();
        }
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

    pub(super) fn generate_summary_for_recording(&mut self, recording_id: i64, template: &str) {
        eprintln!("[summary] ===== INICIANDO GENERACIÓN =====");
        eprintln!(
            "[summary] Recording ID: {}, Template: {}",
            recording_id, template
        );

        if !self.ollama_available {
            eprintln!("[summary] ERROR: Ollama no está disponible");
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
            {
                let mut gen = self.generating_summaries.lock().unwrap();
                gen.entry(recording_id)
                    .or_default()
                    .push(template.to_string());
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
                let client = crate::ollama::OllamaClient::new("localhost", 11434);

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
                {
                    let mut gen = generating_clone.lock().unwrap();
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
