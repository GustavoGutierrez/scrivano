//! Recording lifecycle: start, pause, resume, cancel and stop + background transcription.

use std::sync::{atomic::Ordering, Arc, Mutex};

use hound::{WavSpec, WavWriter};

use super::{char_prefix, choose_capture_source, App, ChunkPipeline, ChunkUiState};
use crate::audio::{spawn_system_audio_recorder, ChunkSink};
use crate::database::{Database, NewRecording};
use crate::library_index::local_now_string;
use crate::ollama;
use crate::ollama_block;
use crate::recording_session::RecordingSession;
use crate::transcription::{transcribe_with_segments, TranscriptionLanguage};

/// Transcript text when no Whisper model is loaded (the audio is still saved).
const NO_MODEL_TEXT: &str = "Sin transcripción: falta el modelo que convierte la voz en texto. \
     El audio se guardó. Abre «Estado y ayuda» para añadir el modelo";

impl App {
    pub(super) fn start_recording(&mut self) {
        if let Some(handle) = self.recorder_thread.take() {
            let _ = handle.join();
        }

        self.audio_buffer.lock().unwrap().clear();
        self.waveform_buffer.lock().unwrap().clear();
        self.pending_highlights.lock().unwrap().clear();
        *self.chunk_ui_state.lock().unwrap() = ChunkUiState::default();
        self.recording_paused.store(false, Ordering::SeqCst);
        self.is_stopping = false;
        self.stop_requested_time = None;
        self.transcript_edit = "Grabando...".to_string();
        *self.transcript.lock().unwrap() = "Grabando...".to_string();
        if let Ok(mut slot) = self.capture_error.lock() {
            *slot = None;
        }
        // The microphone test and a recording never share the device.
        self.stop_mic_test();
        self.recording.store(true, Ordering::SeqCst);
        self.recording_start_timestamp = Some(local_now_string());

        let output_monitor = self
            .output_devices
            .get(self.selected_output_index)
            .map(|(_, id)| id.clone())
            .unwrap_or_default();

        let input_source = self
            .input_devices
            .get(self.selected_input_index)
            .map(|(_, id)| id.clone())
            .unwrap_or_default();

        let source_name = choose_capture_source(&input_source, &output_monitor);

        let chunk_sessions_root =
            std::path::PathBuf::from(&self.settings.recordings_folder).join("chunk_sessions");
        let session_seed = format!(
            "{}-{}",
            self.recording_start_timestamp
                .as_deref()
                .unwrap_or("recording-session"),
            std::process::id()
        );

        let chunk_sink: Option<ChunkSink> =
            match RecordingSession::open(&chunk_sessions_root, &session_seed) {
                Ok(session) => {
                    let pipeline = Arc::new(Mutex::new(ChunkPipeline::new(
                        session,
                        self.chunk_ui_state.clone(),
                    )));
                    self.chunk_pipeline = Some(pipeline.clone());

                    Some(Arc::new(move |samples: &[f32]| {
                        if let Ok(mut guard) = pipeline.lock() {
                            guard.push_samples(samples);
                        }
                    }))
                }
                Err(_) => {
                    self.chunk_pipeline = None;
                    None
                }
            };

        eprintln!("[ui] Grabando desde: {:?}", source_name);

        self.recorder_thread = Some(spawn_system_audio_recorder(
            self.recording.clone(),
            self.recording_paused.clone(),
            self.audio_buffer.clone(),
            self.waveform_buffer.clone(),
            source_name,
            chunk_sink,
            Some(self.capture_error.clone()),
        ));
    }

    pub(super) fn pause_recording(&mut self) {
        if self.recording.load(Ordering::SeqCst) {
            self.recording_paused.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn resume_recording(&mut self) {
        if self.recording.load(Ordering::SeqCst) {
            self.recording_paused.store(false, Ordering::SeqCst);
        }
    }

    pub(super) fn cancel_recording(&mut self) {
        self.recording.store(false, Ordering::SeqCst);
        self.recording_paused.store(false, Ordering::SeqCst);
        self.is_stopping = false;
        self.stop_requested_time = None;

        if let Some(handle) = self.recorder_thread.take() {
            let _ = handle.join();
        }

        if let Some(pipeline) = self.chunk_pipeline.take() {
            if let Ok(guard) = pipeline.lock() {
                let _ = guard.session.cancel();
            }
        }

        self.audio_buffer.lock().unwrap().clear();
        self.waveform_buffer.lock().unwrap().clear();
        self.pending_highlights.lock().unwrap().clear();
        *self.chunk_ui_state.lock().unwrap() = ChunkUiState::default();
        self.recording_start = None;
        self.last_recording_duration = 0.0;
        self.transcript_edit.clear();
        *self.transcript.lock().unwrap() = String::new();
    }

    pub(super) fn stop_and_transcribe(&mut self) {
        self.recording.store(false, Ordering::SeqCst);

        if let Some(handle) = self.recorder_thread.take() {
            let _ = handle.join();
        }

        if let Some(pipeline) = self.chunk_pipeline.take() {
            if let Ok(guard) = pipeline.lock() {
                let _ = guard.session.finalize();
            }
        }

        let pending_highlights = self.pending_highlights.clone();
        let buffer = self.audio_buffer.clone();
        let transcript = self.transcript.clone();
        let ctx = self.whisper_ctx.clone();
        let is_transcribing = self.is_transcribing.clone();
        let is_improving = self.is_improving.clone();
        let folder = self.settings.recordings_folder.clone();
        let ollama_enabled = self.ollama_enabled;
        let ollama_model = self
            .ollama_models
            .get(self.ollama_selected_index)
            .cloned()
            .unwrap_or_default();
        let duration_secs = self.last_recording_duration;
        let recordings_dirty = self.recordings_dirty.clone();
        let transcribe_progress = self.transcribe_progress.clone();
        let ollama_progress = self.ollama_progress.clone();
        let language_default = self.settings.language_default.clone();

        // DB path for inserting the new entry
        let db_path = dirs::config_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("Scrivano")
            .join("recordings.db");

        is_transcribing.store(true, Ordering::SeqCst);
        transcribe_progress.store(0, Ordering::SeqCst);

        std::thread::spawn(move || {
            let audio_data = buffer.lock().unwrap().clone();
            eprintln!(
                "[transcribe] {} muestras ({:.1}s a 16 kHz)",
                audio_data.len(),
                audio_data.len() as f32 / 16_000.0
            );

            // ── Paso 1: Whisper ──────────────────────────────────────────────
            let tp = transcribe_progress.clone();
            let (raw_text, segments) = if audio_data.is_empty() {
                tp.store(100, Ordering::SeqCst);
                (
                    "(Buffer vacío — no se capturó audio)".to_string(),
                    Vec::new(),
                )
            } else {
                let tp2 = tp.clone();
                let language = TranscriptionLanguage::from_code(&language_default)
                    .unwrap_or(TranscriptionLanguage::Spanish);
                let result = match ctx.as_deref() {
                    Some(ctx) => transcribe_with_segments(ctx, &audio_data, language, move |pct| {
                        tp2.store(pct, Ordering::SeqCst);
                    }),
                    None => Err(anyhow::anyhow!(NO_MODEL_TEXT)),
                };
                match result {
                    Ok((text, segs)) => {
                        if text.trim().is_empty() {
                            ("(Whisper no detectó habla)".to_string(), segs)
                        } else {
                            (text, segs)
                        }
                    }
                    Err(_) if ctx.is_none() => {
                        tp.store(100, Ordering::SeqCst);
                        (format!("({})", NO_MODEL_TEXT), Vec::new())
                    }
                    Err(e) => {
                        eprintln!("Error transcripción: {}", e);
                        (format!("Error transcripción: {}", e), Vec::new())
                    }
                }
            };

            is_transcribing.store(false, Ordering::SeqCst);
            transcribe_progress.store(-1, Ordering::SeqCst);

            *transcript.lock().unwrap() = raw_text.clone();

            // ── Paso 2: Mejora con Ollama (opcional) ─────────────────────────
            let ollama_model_used: Option<String>;
            let final_text = if ollama_enabled
                && !ollama_model.is_empty()
                && !raw_text.starts_with('(')
                && !raw_text.starts_with("Error")
            {
                is_improving.store(true, Ordering::SeqCst);
                ollama_progress.store(0, Ordering::SeqCst);
                *transcript.lock().unwrap() =
                    format!("{}\n\n[Mejorando transcripción por bloques…]", raw_text);

                let op = ollama_progress.clone();
                let improved = match ollama_block::improve_transcript_blocks(
                    &ollama_model,
                    &raw_text,
                    &segments,
                    5, // 5-minute blocks
                    move |block_idx, total_blocks, block_pct| {
                        // Map block progress to overall percentage for UI
                        let overall: i32 = if total_blocks > 0 {
                            ((block_idx as i32) * 100 / total_blocks as i32)
                                + (block_pct / total_blocks as i32)
                        } else {
                            100
                        };
                        op.store(overall.clamp(0, 100), Ordering::SeqCst);
                    },
                    None,
                ) {
                    Ok(t) => {
                        eprintln!("[ollama_block] mejora completada ({} chars)", t.len());
                        t
                    }
                    Err(e) => {
                        eprintln!("[ollama_block] error: {}", e);
                        raw_text.clone()
                    }
                };

                is_improving.store(false, Ordering::SeqCst);
                ollama_progress.store(-1, Ordering::SeqCst);
                ollama_model_used = Some(ollama_model.clone());
                improved
            } else {
                ollama_model_used = None;
                raw_text.clone()
            };

            // ── Guardar archivo ──────────────────────────────────────────────
            if !final_text.starts_with('(') && !final_text.starts_with("Error") {
                // Format datetime for filename and DB
                let now = local_now_string();
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let filename = format!("grabacion_{}.txt", ts);
                let wav_filename = format!("grabacion_{}.wav", ts);
                let path = format!("{}/{}", folder, filename);
                let wav_path = format!("{}/{}", folder, wav_filename);

                // Save transcript
                if std::fs::write(&path, &final_text).is_ok() {
                    eprintln!("[transcribe] guardado en {}", path);

                    // Save WAV audio
                    if !audio_data.is_empty() {
                        let spec = WavSpec {
                            channels: 1,
                            sample_rate: 16000,
                            bits_per_sample: 16,
                            sample_format: hound::SampleFormat::Int,
                        };
                        if let Ok(mut writer) = WavWriter::create(&wav_path, spec) {
                            for sample in &audio_data {
                                let sample_i16 = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                                let _ = writer.write_sample(sample_i16);
                            }
                            drop(writer);
                            eprintln!("[audio] WAV guardado en {}", wav_path);
                        } else {
                            eprintln!("[audio] Error creando archivo WAV");
                        }
                    }

                    // Insert into DB
                    if let Ok(db) = Database::open(&db_path) {
                        let recording_id = db.insert_recording(NewRecording {
                            filename: &filename,
                            filepath: &path,
                            created_at: &now,
                            duration_secs,
                            ollama_used: ollama_model_used.is_some(),
                            ollama_model: ollama_model_used.as_deref(),
                            title: None, // title - will be generated later
                            tags: None,  // tags - will be generated later
                        });

                        if let Ok(rid) = recording_id {
                            // Save transcript segments with timestamps
                            if !segments.is_empty() {
                                for segment in &segments {
                                    if let Err(e) = db.insert_segment(
                                        rid,
                                        segment.start_sec,
                                        segment.end_sec,
                                        &segment.text,
                                    ) {
                                        eprintln!("[segment] Error saving: {}", e);
                                    }
                                }
                                eprintln!("[segment] Saved {} segments", segments.len());
                            }

                            // Save pending highlights after recording is created
                            let highlights_to_save = pending_highlights.lock().unwrap().clone();
                            for (timestamp, label) in highlights_to_save {
                                if let Err(e) =
                                    db.insert_highlight(rid, timestamp, label.as_deref())
                                {
                                    eprintln!("[highlight] Error saving: {}", e);
                                } else {
                                    eprintln!("[highlight] Saved at {:.2}s", timestamp);
                                }
                            }

                            // Generate title and tags with Ollama if available
                            if ollama_enabled
                                && !ollama_model.is_empty()
                                && !final_text.starts_with('(')
                                && !final_text.starts_with("Error")
                            {
                                eprintln!("[ollama] Generando título y tags...");

                                // Generate title
                                let title_prompt = format!(
                                    "Genera un título corto (máximo 6 palabras) que resuma la siguiente reunión. Solo responde con el título, sin comillas, sin explicaciones:\n\n{}",
                                    char_prefix(&final_text, 1500)
                                );

                                match ollama::generate_text(&ollama_model, &title_prompt, |_| {}) {
                                    Ok(title) => {
                                        let clean_title =
                                            title.trim().replace('"', "").replace('\n', " ");
                                        eprintln!("[ollama] Título generado: {}", clean_title);

                                        // Generate tags
                                        let tags_prompt = format!(
                                            "Genera exactamente 5 palabras clave (tags) separadas por comas para esta reunión. Los tags deben describir: sentimiento, 3 temas principales, tipo de reunión. Solo las 5 palabras separadas por comas, sin explicaciones:\n\n{}",
                                            char_prefix(&final_text, 1500)
                                        );

                                        match ollama::generate_text(
                                            &ollama_model,
                                            &tags_prompt,
                                            |_| {},
                                        ) {
                                            Ok(tags) => {
                                                let clean_tags = tags
                                                    .trim()
                                                    .replace('"', "")
                                                    .replace('\n', ", ");
                                                eprintln!(
                                                    "[ollama] Tags generados: {}",
                                                    clean_tags
                                                );

                                                // Update recording with title and tags
                                                if let Err(e) = db.update_recording_title_and_tags(
                                                    rid,
                                                    Some(&clean_title),
                                                    Some(&clean_tags),
                                                ) {
                                                    eprintln!(
                                                        "[db] Error updating title/tags: {}",
                                                        e
                                                    );
                                                }
                                            }
                                            Err(e) => {
                                                eprintln!("[ollama] Error generando tags: {}", e);
                                                // Still save the title even if tags failed
                                                if let Err(e) = db.update_recording_title_and_tags(
                                                    rid,
                                                    Some(&clean_title),
                                                    None,
                                                ) {
                                                    eprintln!("[db] Error updating title: {}", e);
                                                }
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        eprintln!("[ollama] Error generando título: {}", e);
                                    }
                                }
                            }
                        }

                        recordings_dirty.store(true, Ordering::SeqCst);
                    }
                }
            }

            *transcript.lock().unwrap() = final_text;
        });
    }
}
