#![allow(dead_code)]

// First, so `tr!`, `trf!` and `trn!` are in textual scope for every module below.
#[macro_use]
pub mod i18n;
pub mod appearance;
pub mod audio;
pub mod audio_chunker;
pub mod audio_devices;
pub mod bridge;
pub mod capture;
pub mod chunk_transcription;
pub mod coordinator;
pub mod credentials;
pub mod database;
pub mod export;
pub mod folder_picker;
pub mod gpu_lease;
pub mod health;
pub mod library_index;
pub mod meeting;
pub mod mic_gain;
pub mod model_catalog;
pub mod models;
pub mod notebook;
pub mod oauth;
pub mod ollama;
pub mod ollama_block;
pub mod perf_metrics;
pub mod playback;
pub mod process_util;
pub mod processing;
pub mod recording_control;
pub mod recording_filter;
pub mod recording_folder;
pub mod recording_session;
pub mod settings_store;
pub mod shortcuts;
pub mod single_instance;
pub mod snap_paths;
pub mod speaker_split;
pub mod speech;
pub mod speech_regions;
pub mod summarization;
pub mod system_open;
pub mod transcript_view;
pub mod transcription;
pub mod trash_retention;
#[cfg(all(target_os = "linux", feature = "tray-icon"))]
pub mod tray;
pub mod tray_icons;
pub mod tray_model;
pub mod ui;
pub mod voice_activity;
pub mod waveform;
pub mod window_bridge;
pub mod window_policy;
