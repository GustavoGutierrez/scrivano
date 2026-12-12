#![allow(dead_code)]

pub mod appearance;
pub mod audio;
pub mod audio_chunker;
pub mod audio_devices;
pub mod capture;
pub mod chunk_transcription;
pub mod coordinator;
pub mod database;
pub mod export;
pub mod health;
pub mod library_index;
pub mod notebook;
pub mod ollama;
pub mod ollama_block;
pub mod perf_metrics;
pub mod playback;
pub mod process_util;
pub mod processing;
pub mod recording_control;
pub mod recording_filter;
pub mod recording_session;
pub mod shortcuts;
pub mod single_instance;
pub mod summarization;
pub mod system_open;
pub mod transcript_view;
pub mod transcription;
#[cfg(all(target_os = "linux", feature = "tray-icon"))]
pub mod tray;
pub mod tray_icons;
pub mod tray_model;
pub mod ui;
pub mod waveform;
pub mod window_bridge;
pub mod window_policy;
