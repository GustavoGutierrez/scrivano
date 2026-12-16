//! UI module for the Scrivano desktop application.
//!
//! `App` owns all state. Rendering is split by screen region:
//! - `shell`: panels, theme sync, shortcuts, recording strip, delete dialog
//! - `library`: left sidebar (search, groups, rows) and settings navigation
//! - `recording`: recorder view (central)
//! - `detail`: selected recording (central): header and tabs
//! - `transcript`: transcript tab (search, timestamps, reversible edits)
//! - `player`: single bottom player (waveform, seek, speed, volume)
//! - `trash`: trash screen and permanent-delete confirmation
//! - `settings` / `about`: settings sections (central)
//! - `health`: "Estado y ayuda" (environment checks, permission guide, FAQ)
//! - `onboarding`: first-run assistant
//! - `actions` / `capture`: non-rendering behaviour (capture controller, background job)
//! - `window`: window policy while recording (hide/minimize, show requests, close dialog)

use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

use eframe::egui;

use crate::appearance::{detect_desktop_theme, ResolvedTheme};
use crate::audio_devices::{get_devices, saved_device_index, AppSettings};
use crate::coordinator::SessionId;
use crate::database::{Database, RecordingEntry, Summary, TranscriptSegment};
use crate::library_index::{DateGroup, LibraryRow, Selection};
use crate::ollama;
use crate::recording_control::{ControlHub, Wake};
use crate::recording_filter::{sanitize_filter, RecordingFilter};
use crate::window_bridge::WindowBridge;

#[path = "ui/about.rs"]
mod about;
#[path = "ui/actions.rs"]
mod actions;
mod audio_export;
#[path = "ui/browser.rs"]
mod browser;
#[path = "ui/capture.rs"]
mod capture;
#[path = "ui/components.rs"]
mod components;
#[path = "ui/detail.rs"]
mod detail;
#[path = "ui/health.rs"]
mod health;
#[path = "ui/library.rs"]
mod library;
/// Downloadable models (catalog lists, assistant step).
#[path = "ui/models_ui.rs"]
mod models_ui;
#[path = "ui/moments.rs"]
mod moments;
#[path = "ui/notebook.rs"]
mod notebook;
#[path = "ui/onboarding.rs"]
mod onboarding;
#[path = "ui/player.rs"]
mod player;
#[path = "ui/recording.rs"]
mod recording;
#[path = "ui/settings.rs"]
mod settings;
/// Ajustes → IA, Resúmenes and Prompts.
#[path = "ui/settings_ai.rs"]
mod settings_ai;
/// Ajustes → IA: remote providers, keys and sign-ins.
#[path = "ui/settings_remote.rs"]
mod settings_remote;
/// Ajustes → Sistema (appearance, shortcuts, folder, trash, backups).
#[path = "ui/settings_system.rs"]
mod settings_system;
#[path = "ui/shell.rs"]
mod shell;
#[path = "ui/terms.rs"]
mod terms;
#[path = "ui/theme.rs"]
mod theme;
#[path = "ui/transcript.rs"]
mod transcript;
#[path = "ui/trash.rs"]
mod trash;
#[path = "ui/viz.rs"]
mod viz;
#[path = "ui/window.rs"]
mod window;

/// Font family name under which the Phosphor *Fill* variant is registered.
const PHOSPHOR_FILL_FAMILY: &str = "phosphor-fill";

/// Logo shown in the sidebar header and used as the window icon.
pub const LOGO_PNG: &[u8] = include_bytes!("../assets/favicons/favicon-192x192.png");

/// High-resolution logo (rendered from `assets/Scrivano.svg`) for the sidebar header.
const SIDEBAR_LOGO_PNG: &[u8] = include_bytes!("../assets/favicons/favicon-512x512.png");

// ── App struct ────────────────────────────────────────────────────────────────

/// What the left panel shows.
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum ShellView {
    Library,
    Settings,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum SettingsSection {
    Audio,
    Transcription,
    Ollama,
    Summaries,
    Prompts,
    System,
}

/// Tab of the recording detail view. All tabs show the same recording.
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum DetailTab {
    Transcript,
    Summary,
    Tasks,
    Decisions,
}

/// Summary shown in the "Resumen" tab when both exist.
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum SummaryVariant {
    Executive,
    Complete,
}

/// Message shown at the top of the central panel (errors in plain Spanish, undo).
#[derive(Debug, Clone)]
struct Notice {
    kind: components::NoticeKind,
    text: String,
    /// Recordings that "Deshacer" brings back from the trash.
    undo_trash: Vec<i64>,
    /// Offer "Ver cómo arreglarlo" (opens "Estado y ayuda").
    open_health: bool,
}

/// Segment being edited in the transcript tab.
#[derive(Debug, Clone)]
struct SegmentEdit {
    segment_id: i64,
    buffer: String,
    focus_pending: bool,
}

/// Waveform peaks of one audio file, computed in a background thread.
#[derive(Debug, Clone)]
enum PeaksState {
    Loading,
    Ready(crate::waveform::WavPeaks),
    Failed,
}

/// Single-track listening copy written for the player ("Micrófono" / "Sistema").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IsolatedState {
    Building,
    Ready,
    Failed,
}

/// Library rows built for one combination of inputs (rebuilt only when one changes).
struct LibraryRowsCache {
    key: (
        u64,
        String,
        RecordingFilter,
        Vec<DateGroup>,
        chrono::NaiveDate,
    ),
    /// Ids of the rows shown as items, top to bottom (order of Shift+click ranges).
    visible_ids: Vec<i64>,
    /// Index in `App::recordings` of every filtered entry; `LibraryRow::Item(i)` refers
    /// to `item_indices[i]`. Valid while the generation in `key` is current.
    item_indices: Vec<usize>,
    rows: Vec<LibraryRow>,
    offsets: Vec<f32>,
    /// Transcript fragments that match the search (Ctrl+K also searches the text).
    text_hits: Vec<crate::notebook::search::LibraryHit>,
}

/// Theme currently applied to the egui context, plus the eframe-reported system theme at
/// that moment (eframe overwrites the visuals when the OS theme changes, so a change there
/// must trigger a re-apply).
type AppliedTheme = (ResolvedTheme, Option<eframe::Theme>);

/// Meeting of a recording, its speaking times (see `meeting::speaking_times`) and the
/// recording notices sent in its chat.
type DetailMeeting = (
    crate::meeting::MeetingRecord,
    Vec<(String, f64)>,
    Vec<crate::meeting::ConsentNotice>,
);

pub struct App {
    /// Speech to text: loads its model on demand and releases it when idle. Without a
    /// model recording still works, transcription not.
    speech: Arc<crate::speech::WhisperRecognizer>,
    /// Model downloads and what is installed (see `models_ui.rs`).
    models: crate::models::DownloadManager,
    /// What this computer can run (detected in the background at start).
    machine: Arc<std::sync::Mutex<Option<crate::models::MachineProfile>>>,
    /// Models UI state (confirmations).
    mx: models_ui::ModelsUi,
    /// The assistant's model step found a usable model (or one downloading).
    onboarding_model_ready: bool,
    /// The Terms of Use checkbox (assistant or the one-time screen) is ticked.
    terms_checked: bool,
    // ── Navigation ────────────────────────────────────────────────────────────
    shell_view: ShellView,
    settings_section: SettingsSection,
    /// Central panel shows the recorder instead of the selected recording.
    show_recorder: bool,
    selected_recording_id: Option<i64>,
    /// Select the newest recording once the background worker has saved it.
    select_newest_pending: bool,
    /// Library panel opened manually while the window is narrow.
    library_open_narrow: bool,
    library_query: String,
    focus_search_pending: bool,
    collapsed_groups: HashSet<DateGroup>,
    /// Multi-selection of the library (Ctrl/Shift + click).
    library_selection: Selection,
    library_rows_cache: Option<LibraryRowsCache>,
    /// Bumped on every reload so cached rows are rebuilt.
    recordings_generation: u64,
    /// Central panel shows the trash.
    show_trash: bool,
    /// Central panel shows "Estado y ayuda".
    show_health: bool,
    trash_entries: Vec<RecordingEntry>,
    /// Recordings waiting for the permanent-delete confirmation.
    pending_purge: Option<Vec<i64>>,
    notice: Option<Notice>,
    /// `egui` time when the current notice first showed (for auto-hide).
    notice_shown_at: Option<f64>,
    // ── Detail view ───────────────────────────────────────────────────────────
    detail_tab: DetailTab,
    summary_variant: SummaryVariant,
    transcript_query: String,
    /// Transcript segments of the selected recording, cached by recording id.
    segments_cache: Option<(i64, Vec<TranscriptSegment>)>,
    segment_edit: Option<SegmentEdit>,
    /// Last segment highlighted while playing (to scroll only when it changes).
    last_active_segment: Option<(i64, usize)>,
    // ── Theme ─────────────────────────────────────────────────────────────────
    applied_theme: Option<AppliedTheme>,
    desktop_theme: Option<ResolvedTheme>,
    /// Language of the system locale, read once at startup (for `UiLanguage::System`).
    system_lang: crate::i18n::Lang,
    window_focused: bool,
    /// Sidebar logo texture and the `pixels_per_point` it was rasterized for.
    logo: Option<(egui::TextureHandle, f32)>,
    /// Decoded 512 px logo, kept to re-rasterize when the display scale changes.
    logo_source: Option<image::RgbaImage>,
    // ── Devices and models ───────────────────────────────────────────────────
    input_devices: Vec<(String, String)>,
    output_devices: Vec<(String, String)>,
    selected_input_index: usize,
    selected_output_index: usize,
    settings: AppSettings,
    /// Monitor source of every output (sink name → source the server reported).
    output_monitors: HashMap<String, String>,
    default_sink: Option<String>,
    // ── Ollama ────────────────────────────────────────────────────────────────
    ollama_available: bool,
    ollama_models: Vec<String>,
    ollama_selected_index: usize,
    ollama_enabled: bool,
    // ── Capture (see `capture.rs`) ─────────────────────────────────────────────
    /// Recording in progress, from "Iniciar" until "Finalizar".
    capture: Option<capture::LiveCapture>,
    precheck: capture::Precheck,
    /// Saving and processing of the last finished (or recovered) recording.
    job: Option<crate::processing::Job>,
    job_reported: bool,
    write_error_reported: bool,
    /// Interrupted sessions offered for recovery.
    recoverable: Vec<capture::RecoverableSession>,
    /// Live levels shown in Ajustes → Audio (closed when not drawn).
    preview: Option<capture::Metered>,
    preview_wanted: bool,
    audio_test: Option<capture::AudioTest>,
    /// Volume of the chosen microphone and the "Subir volumen" action.
    mic_gain: capture::MicGain,
    free_space: Arc<Mutex<Option<u64>>>,
    free_space_checked: Option<Instant>,
    // ── Database & library ────────────────────────────────────────────────────
    db: Option<Database>,
    recordings: Vec<RecordingEntry>,
    recordings_dirty: Arc<AtomicBool>,
    current_summary_recording_id: Option<i64>,
    /// Transcript text of the selected recording, cached by recording id.
    detail_transcript: Option<(i64, String)>,
    /// Google Meet data of the selected recording (meeting and speaking times), read
    /// from the database once per recording; `None` inside when it has no meeting.
    detail_meeting: Option<(i64, Option<DetailMeeting>)>,
    /// Marked moments and chapters of the selected recording, read once per recording.
    detail_timeline: Option<(i64, moments::RecordingTimeline)>,
    // ── Recording organization (rename / favorites / categories) ────────────
    recording_categories: Vec<String>,
    recording_filter: RecordingFilter,
    editing_recording_id: Option<i64>,
    rename_buffer: String,
    rename_focus_pending: bool,
    new_category_buffer: String,
    // ── Audio playback ──────────────────────────────────────────────────────
    #[cfg(feature = "audio-playback")]
    audio_player: Option<crate::playback::AudioPlayer>,
    current_playing_id: Option<i64>,
    // ── Notifications ─────────────────────────────────────────────────────
    config_save_notification: Option<(String, bool)>, // (message, is_error)
    playback_volume: f32,
    playback_muted: bool,
    playback_speed: f32,
    /// Waveform position being dragged (0..=1), applied when the drag ends.
    waveform_drag: Option<f32>,
    /// Chosen moment of the selected recording when there is no playback
    /// ("Copiar tiempo" in builds without the player).
    player_cursor: (i64, f64),
    /// Waveform peaks by audio file path.
    waveform_peaks: Arc<Mutex<HashMap<String, PeaksState>>>,
    /// What the player plays of a dual-track recording ("Mezcla / Micrófono / Sistema").
    player_track: (i64, crate::playback::PlayerTrack),
    /// Capture tracks of recordings (from the database; empty for single-file ones).
    player_sources: HashMap<i64, Vec<crate::capture::assemble::TrackSource>>,
    /// Tracks each recording has (export menus; refreshed with the library).
    recording_tracks: HashMap<i64, Vec<crate::capture::TrackKind>>,
    /// "Exportar → Audio (WAV)" running on its thread.
    audio_export: Option<audio_export::AudioExportRun>,
    /// Single-track copies being written or ready, by path.
    isolated_tracks: Arc<Mutex<HashMap<std::path::PathBuf, IsolatedState>>>,
    /// Track switched while playing: play from this position once the file is ready.
    pending_track_switch: Option<(i64, f64)>,
    // ── Summaries ──────────────────────────────────────────────────────────
    summaries_cache: HashMap<i64, Vec<Summary>>,
    generating_summaries: Arc<Mutex<HashMap<i64, Vec<String>>>>, // recording_id -> templates
    summary_generation_complete: Arc<AtomicBool>,
    // ── Environment checks and first-run assistant ───────────────────────────
    health: health::HealthState,
    onboarding: Option<onboarding::OnboardingStep>,
    mic_test: Option<onboarding::MicTest>,
    /// Port field of the Ollama settings (text while editing).
    ollama_port_text: String,
    // ── Recording control (shared with the tray and a second launch) ──────────
    hub: Arc<ControlHub>,
    /// Browser extension bridge (Google Meet). Optional: idle while integration is off.
    bridge: crate::bridge::Bridge,
    /// Meet code of the automatic start in progress (read by `begin_capture`).
    bridge_auto_for: Option<String>,
    /// Result of installing or removing the browser connection (Ajustes → Sistema).
    bridge_install: browser::BridgeInstallView,
    /// Session of `capture` in the hub.
    session: Option<SessionId>,
    /// Hidden by the close policy (only while the tray icon is verified visible).
    window_hidden: bool,
    /// "La grabación sigue en curso" after closing the window while recording.
    close_dialog: bool,
    /// "Finalizar y salir": close as soon as the audio is saved.
    exit_after_save: bool,
    // ── Smart notebook (see `notebook.rs`) ─────────────────────────────────────
    /// Background jobs: transcription, correction and AI results.
    worker: Option<crate::notebook::worker::Worker>,
    /// Answers "send this text to the remote provider?" from the UI.
    consent_gate: crate::notebook::worker::PromptGate,
    /// API keys and sign-in sessions of remote providers (keyring, cached).
    credentials: crate::credentials::Credentials,
    nb: notebook::NotebookUi,
    egui_ctx: Option<egui::Context>,
    /// Prompts edited in Ajustes → Prompts (shared with the worker).
    prompts: Arc<crate::notebook::prompts::PromptStore>,
    /// Settings screen: draft, dialogs and background checks (see `settings.rs`).
    sx: settings::SettingsUi,
    /// In-app keyboard shortcuts (defaults plus the ones changed in Ajustes → Sistema).
    keymap: crate::shortcuts::Keymap,
    /// Our X11 window id, so native dialogs (folder chooser) open on top of it.
    x11_window: Option<u32>,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        settings: AppSettings,
        hub: Arc<ControlHub>,
    ) -> Self {
        install_fonts(&cc.egui_ctx);
        install_waker(cc, &hub);
        hub.set_tray_mode(settings.tray_icon_mode);
        ollama::set_endpoint(&settings.ollama_host, settings.ollama_port);
        ollama::set_remote_allowed(settings.ollama_remote_allowed);
        let logo_source = decode_sidebar_logo();

        let mut settings = settings;
        let credentials = crate::credentials::Credentials::system();
        // Keys saved in settings.toml by older versions move to the keyring (once).
        if crate::credentials::migrate_plaintext_key(&mut settings, &credentials) {
            if let Err(e) = settings.save() {
                eprintln!("[settings] could not save after moving the key: {e}");
            }
        }
        {
            let repaint = cc.egui_ctx.clone();
            credentials.preload(
                crate::credentials::referenced_accounts(&settings),
                move || repaint.request_repaint(),
            );
        }
        let probe = get_devices();
        let input_devices: Vec<(String, String)> = device_pairs(&probe.inputs);
        let selected_input_index =
            saved_device_index(&probe.inputs, settings.input_device_id.as_deref()).unwrap_or(0);
        let output_devices: Vec<(String, String)> = device_pairs(&probe.outputs);
        let selected_output_index =
            saved_device_index(&probe.outputs, settings.output_device_id.as_deref()).unwrap_or(0);
        // Outputs used to be saved as "<sink>.monitor"; they are keyed by sink name now.
        if let Some((_, id)) = output_devices.get(selected_output_index) {
            if settings.output_device_id.is_some() {
                settings.output_device_id = Some(id.clone());
            }
        }
        let output_monitors: HashMap<String, String> = probe
            .outputs
            .iter()
            .filter_map(|d| d.monitor_source.clone().map(|m| (d.id.clone(), m)))
            .collect();
        let default_sink = probe.default_sink.clone();
        let recoverable =
            capture::find_recoverable(std::path::Path::new(&settings.recordings_folder));
        let precheck = capture::Precheck {
            title: String::new(),
            source_app: settings
                .last_source_app
                .as_deref()
                .and_then(|app| capture::SOURCE_APPS.iter().position(|a| *a == app)),
            confirm_system: false,
        };

        let ollama_available = ollama::is_available();
        let ollama_models = if ollama_available {
            ollama::list_models()
        } else {
            Vec::new()
        };
        let saved_ollama_model = settings.ollama_model.clone();
        let ollama_selected_index = ollama_models
            .iter()
            .position(|m| *m == saved_ollama_model)
            .unwrap_or(0);
        let ollama_enabled = settings.ollama_enabled && ollama_available;

        std::fs::create_dir_all(&settings.recordings_folder).ok();

        // ── Database ──────────────────────────────────────────────────────────
        let db_path = dirs::config_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("Scrivano")
            .join("recordings.db");
        // Ensure the config directory exists before SQLite tries to create the file
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let db = Database::open(&db_path).ok();
        let recordings = db
            .as_ref()
            .and_then(|d| d.list_recordings().ok())
            .unwrap_or_default();
        let recording_categories = db
            .as_ref()
            .and_then(|d| d.list_categories().ok())
            .unwrap_or_default();
        let trash_entries = db
            .as_ref()
            .and_then(|d| d.list_trash().ok())
            .unwrap_or_default();
        let recording_tracks = audio_export::load_recording_tracks(db.as_ref());
        // Nothing recorded yet: start on the recorder so the first action is obvious.
        let show_recorder = recordings.is_empty();
        // First launch: the assistant (people who already recorded are not first-timers).
        let onboarding = (!settings.onboarding_completed && recordings.is_empty())
            .then_some(onboarding::OnboardingStep::Welcome);
        let ollama_port_text = settings.ollama_port.to_string();
        let prompts = settings::load_prompts(&settings);

        let speech = Arc::new(crate::speech::WhisperRecognizer::new(
            &settings.whisper_model,
            settings.whisper_use_gpu,
            Some(AppSettings::config_dir().join("speech-backend.toml")),
        ));
        let repaint = cc.egui_ctx.clone();
        let models = crate::models::DownloadManager::new(
            crate::models::ModelStore::from_env(),
            Arc::new(crate::models::online::UreqFetch::new()),
            Arc::new(crate::models::free_space_near),
            Arc::new(move || repaint.request_repaint()),
        );
        let machine = models_ui::detect_machine_in_background(&cc.egui_ctx);
        let keymap = crate::shortcuts::Keymap::from_settings(&settings.shortcuts);
        // Optional: with integration off it only holds the settings (no socket, no thread).
        let bridge = browser::new_bridge(&hub, &settings);
        let mut app = Self {
            speech,
            models,
            machine,
            mx: models_ui::ModelsUi::default(),
            onboarding_model_ready: false,
            terms_checked: false,
            shell_view: ShellView::Library,
            settings_section: SettingsSection::Audio,
            show_recorder,
            selected_recording_id: None,
            select_newest_pending: false,
            library_open_narrow: false,
            library_query: String::new(),
            focus_search_pending: false,
            collapsed_groups: HashSet::new(),
            library_selection: Selection::default(),
            library_rows_cache: None,
            recordings_generation: 0,
            show_trash: false,
            show_health: false,
            trash_entries,
            pending_purge: None,
            notice: None,
            notice_shown_at: None,
            detail_tab: DetailTab::Transcript,
            summary_variant: SummaryVariant::Executive,
            transcript_query: String::new(),
            segments_cache: None,
            segment_edit: None,
            last_active_segment: None,
            applied_theme: None,
            desktop_theme: detect_desktop_theme(),
            system_lang: crate::i18n::UiLanguage::System.resolve(),
            window_focused: true,
            logo: None,
            logo_source,
            input_devices,
            output_devices,
            selected_input_index,
            selected_output_index,
            settings,
            output_monitors,
            default_sink,
            ollama_available,
            ollama_models,
            ollama_selected_index,
            ollama_enabled,
            capture: None,
            precheck,
            job: None,
            job_reported: false,
            write_error_reported: false,
            recoverable,
            preview: None,
            preview_wanted: false,
            audio_test: None,
            mic_gain: capture::MicGain::default(),
            free_space: Arc::new(Mutex::new(None)),
            free_space_checked: None,
            db,
            recordings,
            recordings_dirty: Arc::new(AtomicBool::new(false)),
            current_summary_recording_id: None,
            detail_transcript: None,
            detail_meeting: None,
            detail_timeline: None,
            recording_categories,
            recording_filter: RecordingFilter::All,
            editing_recording_id: None,
            rename_buffer: String::new(),
            rename_focus_pending: false,
            new_category_buffer: String::new(),
            #[cfg(feature = "audio-playback")]
            audio_player: crate::playback::AudioPlayer::new(),
            current_playing_id: None,
            playback_volume: 0.8,
            playback_muted: false,
            playback_speed: 1.0,
            waveform_drag: None,
            player_cursor: (0, 0.0),
            waveform_peaks: Arc::new(Mutex::new(HashMap::new())),
            player_track: (0, crate::playback::PlayerTrack::Mix),
            player_sources: HashMap::new(),
            recording_tracks,
            audio_export: None,
            isolated_tracks: Arc::new(Mutex::new(HashMap::new())),
            pending_track_switch: None,
            config_save_notification: None,
            summaries_cache: HashMap::new(),
            generating_summaries: Arc::new(Mutex::new(HashMap::new())),
            summary_generation_complete: Arc::new(AtomicBool::new(false)),
            health: health::HealthState::default(),
            onboarding,
            mic_test: None,
            ollama_port_text,
            bridge,
            bridge_auto_for: None,
            bridge_install: browser::BridgeInstallView::default(),
            hub,
            session: None,
            window_hidden: false,
            close_dialog: false,
            exit_after_save: false,
            worker: None,
            consent_gate: crate::notebook::worker::PromptGate::default(),
            credentials,
            nb: notebook::NotebookUi::default(),
            egui_ctx: Some(cc.egui_ctx.clone()),
            prompts: Arc::new(prompts),
            sx: settings::SettingsUi::default(),
            keymap,
            x11_window: {
                use raw_window_handle::HasWindowHandle;
                cc.window_handle()
                    .ok()
                    .and_then(|h| crate::window_bridge::x11_window_id(h.as_raw()))
            },
        };
        app.start_worker(&cc.egui_ctx);
        app
    }

    /// Starts the background worker (it resumes jobs left by a previous run).
    fn start_worker(&mut self, ctx: &egui::Context) {
        use crate::notebook::worker::{provider_factory, Worker};
        let repaint = ctx.clone();
        self.consent_gate
            .set_notify(Box::new(move || repaint.request_repaint()));
        self.consent_gate
            .set_always(self.settings.remote_send_without_asking.clone());
        let repaint = ctx.clone();
        let factory = provider_factory(
            Arc::new(self.consent_gate.clone()),
            self.credentials.clone(),
        );
        self.worker = Some(Worker::start(
            self.worker_config(),
            factory,
            Box::new(move || repaint.request_repaint()),
        ));
    }

    fn reload_recordings(&mut self) {
        let previous_max_id = self.recordings.iter().map(|r| r.id).max();
        // The meeting of a recording can end or gain participants after it was saved.
        self.detail_meeting = None;
        self.detail_timeline = None;
        let mut failed = false;
        if let Some(db) = &self.db {
            match db.list_recordings() {
                Ok(recordings) => self.recordings = recordings,
                Err(e) => {
                    eprintln!("[db] Error cargando grabaciones: {}", e);
                    failed = true;
                }
            }
            match db.list_trash() {
                Ok(trash) => self.trash_entries = trash,
                Err(e) => {
                    eprintln!("[db] Error cargando la papelera: {}", e);
                    failed = true;
                }
            }
            match db.list_categories() {
                Ok(categories) => self.recording_categories = categories,
                Err(e) => eprintln!("[db] Error cargando categorías: {}", e),
            }
        }
        self.reload_recording_tracks();
        if failed {
            self.show_error(tr!(
                es: "No se pudo leer la biblioteca. Cierra y vuelve a abrir Scrivano.",
                en: "Couldn't read the library. Close and reopen Scrivano.",
            ));
        }
        self.recordings_generation = self.recordings_generation.wrapping_add(1);
        let existing: HashSet<i64> = self.recordings.iter().map(|r| r.id).collect();
        self.library_selection
            .ids
            .retain(|id| existing.contains(id));
        self.recording_filter = sanitize_filter(
            std::mem::take(&mut self.recording_filter),
            &self.recording_categories,
        );
        if self.select_newest_pending {
            let newest = self.recordings.iter().map(|r| r.id).max();
            if newest.is_some() && newest > previous_max_id {
                self.select_newest_pending = false;
                self.select_recording(newest);
            }
        }
        if let Some(id) = self.selected_recording_id {
            if !self.recordings.iter().any(|r| r.id == id) {
                self.selected_recording_id = None;
            }
        }
        self.recordings_dirty.store(false, Ordering::SeqCst);
    }

    /// Shows `id` in the central panel (or the empty state for `None`).
    fn select_recording(&mut self, id: Option<i64>) {
        if self.selected_recording_id != id {
            self.cancel_rename();
            self.segment_edit = None;
            self.transcript_query.clear();
            self.waveform_drag = None;
            // One player: switching recordings stops the previous one.
            if self.current_playing_id.is_some() && self.current_playing_id != id {
                self.stop_playback();
            }
        }
        self.selected_recording_id = id;
        self.library_selection = Selection {
            ids: id.into_iter().collect(),
            anchor: id,
        };
        self.show_recorder = false;
        self.show_trash = false;
        self.show_health = false;
        self.shell_view = ShellView::Library;
        self.library_open_narrow = false;
    }

    /// Shows an error at the top of the central panel (already in plain Spanish).
    fn show_error(&mut self, text: &str) {
        self.notice_shown_at = None;
        self.notice = Some(Notice {
            kind: components::NoticeKind::Error,
            text: text.to_string(),
            undo_trash: Vec::new(),
            open_health: false,
        });
    }

    fn show_info(&mut self, text: &str) {
        self.notice_shown_at = None;
        self.notice = Some(Notice {
            kind: components::NoticeKind::Info,
            text: text.to_string(),
            undo_trash: Vec::new(),
            open_health: false,
        });
    }

    /// Error with a "Ver cómo arreglarlo" button that opens "Estado y ayuda".
    fn show_error_with_help(&mut self, text: &str) {
        self.notice_shown_at = None;
        self.notice = Some(Notice {
            kind: components::NoticeKind::Error,
            text: text.to_string(),
            undo_trash: Vec::new(),
            open_health: true,
        });
    }

    /// "Actualizar dispositivos": reads the devices again and keeps the selection by
    /// its stable name.
    fn refresh_audio_devices(&mut self) {
        let current_input = self
            .input_devices
            .get(self.selected_input_index)
            .map(|(_, id)| id.clone())
            .or_else(|| self.settings.input_device_id.clone());
        let current_output = self
            .output_devices
            .get(self.selected_output_index)
            .map(|(_, id)| id.clone())
            .or_else(|| self.settings.output_device_id.clone());
        let probe = get_devices();
        self.input_devices = device_pairs(&probe.inputs);
        self.output_devices = device_pairs(&probe.outputs);
        self.selected_input_index =
            saved_device_index(&probe.inputs, current_input.as_deref()).unwrap_or(0);
        self.selected_output_index =
            saved_device_index(&probe.outputs, current_output.as_deref()).unwrap_or(0);
        self.adopt_probe_extras(&probe);
    }
}

/// `(descriptive name, stable id)` pairs for the pickers.
fn device_pairs(devices: &[crate::audio_devices::AudioDevice]) -> Vec<(String, String)> {
    devices
        .iter()
        .map(|d| (d.name.clone(), d.id.clone()))
        .collect()
}

/// Lets the tray thread and a second launch wake the UI. eframe stops calling `update`
/// while the window is minimized, so "raise" also asks the X11 window manager to restore
/// it (see `window_bridge`).
fn install_waker(cc: &eframe::CreationContext<'_>, hub: &ControlHub) {
    use raw_window_handle::HasWindowHandle;
    let bridge = WindowBridge::new(cc.window_handle().ok().map(|h| h.as_raw()));
    let ctx = cc.egui_ctx.clone();
    hub.set_waker(Box::new(move |wake| {
        ctx.request_repaint();
        if wake != Wake::Raise || !bridge.available() {
            return;
        }
        // Off the caller's thread (tray D-Bus or socket): restoring may retry briefly.
        let spawned = std::thread::Builder::new()
            .name("window-raise".into())
            .spawn(move || match bridge.is_minimized() {
                Ok(false) => {}
                Ok(true) => {
                    eprintln!("[window] restaurando la ventana minimizada");
                    if let Err(e) = bridge.restore() {
                        eprintln!("[window] no se pudo traer la ventana al frente: {e}");
                    }
                }
                Err(e) => eprintln!("[window] no se pudo consultar la ventana: {e}"),
            });
        if let Err(e) = spawned {
            eprintln!("[window] no se pudo traer la ventana al frente: {e}");
        }
    }));
}

/// Registers the Phosphor icon fonts (regular in the default families, fill in its own).
fn install_fonts(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
}

/// Default fonts plus Phosphor (regular in the standard families, fill in its own family).
fn font_definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    // Fill variant lives in its own family (same codepoints as Regular).
    fonts.font_data.insert(
        PHOSPHOR_FILL_FAMILY.to_owned(),
        egui_phosphor::Variant::Fill.font_data(),
    );
    // The fill family needs text fonts as fallback: epaint panics when a family has no
    // replacement glyph ('◻' or '?') and the Phosphor font has neither.
    let mut fill_family = vec![PHOSPHOR_FILL_FAMILY.to_owned()];
    fill_family.extend(
        fonts
            .families
            .get(&egui::FontFamily::Proportional)
            .cloned()
            .unwrap_or_default(),
    );
    fonts.families.insert(
        egui::FontFamily::Name(PHOSPHOR_FILL_FAMILY.into()),
        fill_family,
    );
    fonts
}

/// Physical pixel size of the sidebar logo for a logical size and a display scale.
fn logo_pixel_size(logo_pt: f32, ppp: f32) -> u32 {
    let px = (logo_pt * ppp).round();
    if px.is_finite() && px >= 1.0 {
        px as u32
    } else {
        1
    }
}

/// Decodes the high-resolution sidebar logo. Returns `None` (no logo) if decoding fails.
fn decode_sidebar_logo() -> Option<image::RgbaImage> {
    match image::load_from_memory(SIDEBAR_LOGO_PNG) {
        Ok(image) => Some(image.to_rgba8()),
        Err(e) => {
            eprintln!("[ui] No se pudo cargar el logo: {}", e);
            None
        }
    }
}

/// Uploads `source` resized (Lanczos3) to exactly `px` × `px` physical pixels, so the
/// GPU never minifies it (no mipmaps in egui → aliasing).
fn rasterize_logo(ctx: &egui::Context, source: &image::RgbaImage, px: u32) -> egui::TextureHandle {
    let resized = image::imageops::resize(source, px, px, image::imageops::FilterType::Lanczos3);
    let size = [resized.width() as usize, resized.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, resized.as_raw());
    ctx.load_texture("scrivano-logo", color, egui::TextureOptions::LINEAR)
}

impl App {
    /// Sidebar logo texture for the current display scale; rebuilt when it changes
    /// (moving the window to another monitor, scale settings).
    fn sidebar_logo(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        let source = self.logo_source.as_ref()?;
        let ppp = ctx.pixels_per_point();
        let stale = self
            .logo
            .as_ref()
            .is_none_or(|(_, built_for)| (*built_for - ppp).abs() > f32::EPSILON);
        if stale {
            let px = logo_pixel_size(theme::LOGO_SIZE, ppp);
            self.logo = Some((rasterize_logo(ctx, source, px), ppp));
        }
        self.logo.as_ref().map(|(texture, _)| texture.clone())
    }
}

// ── UI helpers ────────────────────────────────────────────────────────────────

// ── UI helpers ────────────────────────────────────────────────────────────────

fn format_time_simple(secs: f64) -> String {
    let total = secs as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{:02}:{:02}:{:02}", h, m, s)
    } else {
        format!("{:02}:{:02}", m, s)
    }
}

/// Format seconds to SRT timestamp: HH:MM:SS,mmm
fn format_srt_timestamp(secs: f64) -> String {
    let total_ms = (secs * 1000.0) as u64;
    let hours = total_ms / 3_600_000;
    let minutes = (total_ms % 3_600_000) / 60_000;
    let seconds = (total_ms % 60_000) / 1_000;
    let millis = total_ms % 1_000;
    format!("{:02}:{:02}:{:02},{:03}", hours, minutes, seconds, millis)
}

/// Format seconds to WebVTT timestamp: HH:MM:SS.mmm
fn format_vtt_timestamp(secs: f64) -> String {
    let total_ms = (secs * 1000.0) as u64;
    let hours = total_ms / 3_600_000;
    let minutes = (total_ms % 3_600_000) / 60_000;
    let seconds = (total_ms % 60_000) / 1_000;
    let millis = total_ms % 1_000;
    format!("{:02}:{:02}:{:02}.{:03}", hours, minutes, seconds, millis)
}

fn truncate_ui_text(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let preview: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}...", preview)
    } else {
        preview
    }
}

/// Truncates `text` to at most `max_chars` characters (including the trailing `...`).
/// Counts Unicode scalar values, so it never splits a multibyte character.
fn truncate_with_ellipsis(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let keep = max_chars.saturating_sub(3);
    let mut out: String = text.chars().take(keep).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::{font_definitions, logo_pixel_size, truncate_with_ellipsis, PHOSPHOR_FILL_FAMILY};

    #[test]
    fn fill_icon_family_can_lay_out_text_without_panicking() {
        // Regression: the fill family used to contain only Phosphor, so any glyph it lacked
        // made epaint panic looking for a replacement character.
        let ctx = egui::Context::default();
        ctx.set_fonts(font_definitions());
        let family = egui::FontFamily::Name(PHOSPHOR_FILL_FAMILY.into());
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            ctx.fonts(|fonts| {
                let galley = fonts.layout_no_wrap(
                    format!("{} Favorita ?", egui_phosphor::fill::STAR),
                    egui::FontId::new(15.0, family.clone()),
                    egui::Color32::WHITE,
                );
                assert!(galley.size().x > 0.0);
            });
        });
    }

    #[test]
    fn logo_pixel_size_matches_the_display_scale() {
        assert_eq!(logo_pixel_size(40.0, 1.0), 40);
        assert_eq!(logo_pixel_size(40.0, 1.25), 50);
        assert_eq!(logo_pixel_size(40.0, 2.0), 80);
        assert_eq!(logo_pixel_size(40.0, 1.1), 44);
        assert_eq!(logo_pixel_size(0.0, 1.0), 1, "never zero");
        assert_eq!(logo_pixel_size(40.0, f32::NAN), 1);
    }

    #[test]
    fn truncate_with_ellipsis_is_utf8_safe_for_accented_titles() {
        // 'ó' / 'ñ' are 2 bytes each; byte slicing at the limit would panic.
        let title = "Reunión de planificación con diseño y señalización ósea";
        let truncated = truncate_with_ellipsis(title, 40);
        assert!(truncated.ends_with("..."));
        assert_eq!(truncated.chars().count(), 40);
        assert!(truncated.starts_with("Reunión de planificación"));
    }

    #[test]
    fn truncate_with_ellipsis_keeps_short_text_untouched() {
        assert_eq!(
            truncate_with_ellipsis("Clase de música", 40),
            "Clase de música"
        );
        let exactly = "ó".repeat(40);
        assert_eq!(truncate_with_ellipsis(&exactly, 40), exactly);
    }
}
