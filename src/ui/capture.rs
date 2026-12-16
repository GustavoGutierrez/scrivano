//! Capture controller of the recorder (no rendering): pre-check choices, the live
//! two-track capture, finishing (audio saved first, then text in the background),
//! recovery of interrupted sessions, live level previews and the 10-second test.
//! The views that show these states live in `recording.rs` and `settings.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

use super::App;
use crate::capture::analysis::{TrackViz, ViewNeeds, VizSnapshot};
use crate::capture::engine::{
    lock, CaptureEngine, ConsumerOutput, OpenState, Sink, TrackPhase, TrackRequest, TrackStatus,
};
use crate::capture::level::{
    amplitude_to_dbfs, meter_fraction, SignalState, METER_FLOOR_DBFS, RING_LEN,
};
use crate::capture::manifest::{self, ManifestTrack, SessionManifest};
use crate::capture::{CaptureMode, TrackKind, SAMPLE_RATE};
use crate::coordinator::{Action, Command, Phase, SessionId};
use crate::database::Database;
use crate::library_index::local_now_string;
use crate::mic_gain::{LiveVoiceCheck, SourceVolume, TestVoice};
use crate::processing::{self, Job, SaveDetails, Stage};
use crate::recording_control::{ControlHub, Origin, Outcome, RecorderControl};
use crate::settings_store::TranscribeWhen;

/// Declared origins offered in "Nueva grabación" (stored as `source_app`, never inferred).
// i18n-ignore
pub(super) const SOURCE_APPS: [&str; 5] = ["Google Meet", "Zoom", "Teams", "Presencial", "Otro"];

/// How a stored [`SOURCE_APPS`] value is shown (the stored value stays Spanish).
pub(super) fn source_app_label(app: &str) -> &str {
    match app {
        "Presencial" => tr!(es: "Presencial", en: "In person"), // i18n-ignore
        "Otro" => tr!(es: "Otro", en: "Other"),                 // i18n-ignore
        other => other,
    }
}

/// Length of "Probar 10 segundos".
pub(super) const TEST_SECONDS: u64 = 10;

/// How often the free space shown before recording is measured again.
const FREE_SPACE_REFRESH: Duration = Duration::from_secs(30);

/// How long "Marcador en …" stays next to the timer.
const MARK_CONFIRMATION: Duration = Duration::from_secs(4);

/// Server alias of the default output's monitor (used only for the placeholder output).
const DEFAULT_MONITOR: &str = "@DEFAULT_MONITOR@";

/// Path of the library database.
pub(super) fn db_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Scrivano")
        .join("recordings.db")
}

/// A track of a metered engine and the device it records.
pub(super) struct TrackMeter {
    pub track: TrackKind,
    /// Descriptive device name shown next to the track.
    pub device: String,
}

/// An engine plus the latest live analysis of its tracks.
pub(super) struct Metered {
    pub engine: CaptureEngine,
    pub meters: Vec<TrackMeter>,
    /// Latest analysis snapshot (kept when the engine is publishing a new one).
    snapshot: Arc<VizSnapshot>,
}

impl Metered {
    fn open(requests: Vec<(TrackRequest, String)>, sink: Sink) -> Self {
        let meters = requests
            .iter()
            .map(|(r, device)| TrackMeter {
                track: r.track,
                device: device.clone(),
            })
            .collect();
        let engine = CaptureEngine::open(requests.into_iter().map(|(r, _)| r).collect(), sink);
        Self {
            engine,
            meters,
            snapshot: Arc::default(),
        }
    }

    /// Levels-only capture (microphone test, live meters in the settings).
    pub fn open_levels(requests: Vec<(TrackRequest, String)>) -> Self {
        Self::open(requests, Sink::LevelsOnly)
    }

    /// Picks up the latest analysis snapshot (never waits for the analysis thread).
    pub fn pump(&mut self) {
        if let Some(snapshot) = self.engine.snapshot() {
            self.snapshot = snapshot;
        }
    }

    /// A view draws these tracks this frame and needs `needs`. Without it the waveform
    /// and spectrum stop being computed (window hidden, other view).
    pub fn watch(&self, needs: ViewNeeds) {
        self.engine.watch(needs);
    }

    pub fn status(&self, track: TrackKind) -> Option<TrackStatus> {
        self.engine
            .statuses()
            .into_iter()
            .find(|(t, _)| *t == track)
            .map(|(_, s)| s)
    }

    fn analysis(&self, track: TrackKind) -> Option<&TrackViz> {
        self.snapshot.track(track)
    }

    /// What the track row says: the phase wins over the level analysis.
    pub fn signal(&self, track: TrackKind) -> SignalState {
        let Some(status) = self.status(track) else {
            return SignalState::Disconnected;
        };
        match status.phase {
            TrackPhase::Failed | TrackPhase::Reconnecting { .. } | TrackPhase::Stopped => {
                SignalState::Disconnected
            }
            TrackPhase::Opening | TrackPhase::Ready => SignalState::Waiting,
            TrackPhase::Running | TrackPhase::Paused => {
                if track == TrackKind::Mic && self.engine.mic_muted() {
                    return SignalState::Muted;
                }
                self.analysis(track)
                    .map(|t| t.state)
                    .unwrap_or(SignalState::Waiting)
            }
        }
    }

    /// Meter position (0–100) of the RMS readout.
    pub fn meter_percent(&self, track: TrackKind) -> i32 {
        self.analysis(track)
            .map(|t| (meter_fraction(t.rms_dbfs) * 100.0).round() as i32)
            .unwrap_or(0)
    }
}

/// What a track row shows (copied out so drawing never holds engine locks).
pub(super) struct TrackMeterView {
    pub track: TrackKind,
    pub device: String,
    pub state: SignalState,
    pub paused: bool,
    /// RMS and held peak readouts (dBFS).
    pub rms_dbfs: f32,
    pub peak_dbfs: f32,
    /// Waveform bar heights (0..=1), oldest first, padded to the ring length.
    pub waveform: Vec<f32>,
    /// Spectrum bar heights (0..=1), lowest band first.
    pub spectrum: Vec<f32>,
}

impl TrackMeterView {
    pub fn of(metered: &Metered, track: TrackKind, paused: bool) -> Self {
        let analysis = (!paused).then(|| metered.analysis(track)).flatten();
        Self {
            track,
            device: metered
                .meters
                .iter()
                .find(|m| m.track == track)
                .map(|m| m.device.clone())
                .unwrap_or_default(),
            state: metered.signal(track),
            paused,
            rms_dbfs: analysis.map_or(METER_FLOOR_DBFS, |t| t.rms_dbfs),
            peak_dbfs: analysis.map_or(METER_FLOOR_DBFS, |t| t.peak_dbfs),
            waveform: analysis
                .map(|t| waveform_heights(&t.waveform))
                .unwrap_or_default(),
            spectrum: analysis.map(|t| t.spectrum.clone()).unwrap_or_default(),
        }
    }

    /// Rows of every track of `metered`.
    pub fn all(metered: &Metered) -> Vec<Self> {
        metered
            .meters
            .iter()
            .map(|m| Self::of(metered, m.track, false))
            .collect()
    }
}

/// Waveform block peaks (amplitudes, oldest first) as bar heights on the meter's dB scale,
/// right-aligned in a full ring so the newest block is always at the right edge.
pub(super) fn waveform_heights(peaks: &[f32]) -> Vec<f32> {
    let shown = &peaks[peaks.len().saturating_sub(RING_LEN)..];
    let mut heights = vec![0.0; RING_LEN - shown.len()];
    heights.extend(shown.iter().map(|a| meter_fraction(amplitude_to_dbfs(*a))));
    heights
}

/// The recording in progress (from "Iniciar" until "Finalizar" hands it to the job).
pub(super) struct LiveCapture {
    pub metered: Metered,
    pub session_dir: PathBuf,
    /// Mode chosen in the pre-check (the session may continue with fewer tracks).
    pub requested: CaptureMode,
    pub details: SaveDetails,
    /// Output whose monitor is recorded (playback through it is blocked meanwhile).
    pub captured_sink: Option<String>,
    /// Paused by Scrivano because every source was lost.
    pub auto_paused: bool,
    /// "Descartar" was pressed once: the next press confirms.
    pub discard_confirm: bool,
    /// Last moment a lost track was announced (to announce each loss once).
    pub announced_losses: Vec<TrackKind>,
}

impl LiveCapture {
    pub fn started(&self) -> bool {
        self.metered.engine.is_started()
    }

    pub fn paused(&self) -> bool {
        self.metered.engine.is_paused()
    }

    /// Tracks still in the session.
    pub fn tracks(&self) -> Vec<TrackKind> {
        self.metered.engine.track_kinds()
    }

    /// The session continues with fewer tracks than requested.
    pub fn reduced(&self) -> bool {
        self.tracks().len() < self.requested.tracks().len()
    }

    /// First persistent write failure of any track (disk full…).
    pub fn write_error(&self) -> Option<String> {
        self.metered
            .engine
            .statuses()
            .into_iter()
            .find_map(|(_, s)| s.write_error)
    }
}

/// What "Nueva grabación" asks before starting.
#[derive(Debug, Clone, Default)]
pub(super) struct Precheck {
    pub title: String,
    /// Index in [`SOURCE_APPS`] (`None` = not declared).
    pub source_app: Option<usize>,
    /// Waiting for the one-time confirmation to also record the system sound.
    pub confirm_system: bool,
}

/// "Probar 10 segundos": records both tracks to memory, then offers each and the mix.
pub(super) enum AudioTest {
    Recording {
        metered: Metered,
        started: Instant,
    },
    /// Writing the temporary files in the background.
    Saving(TestSlot),
    Ready {
        files: Vec<TestFile>,
        dir: PathBuf,
        /// How loud the voice was on the microphone track (`None` without that track).
        voice: Option<TestVoice>,
    },
    Failed(String),
}

/// What the background writer leaves: the files and the microphone measurement.
pub(super) type TestOutput = (Vec<TestFile>, Option<TestVoice>);

/// Where the background writer leaves the test files.
pub(super) type TestSlot = Arc<Mutex<Option<Result<TestOutput, String>>>>;

/// How often the volume of the chosen microphone is read again while it is on screen
/// (catches changes made in the system settings).
const MIC_VOLUME_REFRESH: Duration = Duration::from_secs(3);

/// Answer of a background volume read or change, for the source it was about.
type VolumeReply = (String, Result<SourceVolume, String>);

/// Volume of the chosen microphone and the "Subir volumen del micrófono" action
/// (Ajustes > Audio and the pre-check), plus the live "Voz baja" check.
#[derive(Default)]
pub(super) struct MicGain {
    /// Last reading, for the source it was about.
    reading: Option<(String, SourceVolume)>,
    read_at: Option<Instant>,
    /// Source of the last read started.
    read_for: Option<String>,
    pending_read: Option<Receiver<VolumeReply>>,
    pending_raise: Option<Receiver<VolumeReply>>,
    /// Outcome of the last press of the button.
    pub result: Option<VolumeReply>,
    /// Warning closed by the person: (source, volume it showed).
    pub dismissed: Option<(String, Option<u32>)>,
    /// Live check of the recording card, and when it was last fed.
    pub live: LiveVoiceCheck,
    live_fed: Option<Instant>,
}

impl MicGain {
    /// Volume last read for `source`.
    pub fn volume_of(&self, source: &str) -> Option<SourceVolume> {
        self.reading
            .as_ref()
            .filter(|(s, _)| s == source)
            .map(|(_, v)| *v)
    }

    pub fn raising(&self) -> bool {
        self.pending_raise.is_some()
    }

    /// Collects finished reads and changes; `true` while one is still running.
    fn poll(&mut self) -> bool {
        if let Some(rx) = &self.pending_read {
            match rx.try_recv() {
                Ok((source, Ok(volume))) => {
                    self.reading = Some((source, volume));
                    self.pending_read = None;
                }
                Ok((source, Err(e))) => {
                    eprintln!("[mic-gain] no se pudo leer el volumen de {source}: {e}");
                    self.reading = None;
                    self.pending_read = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.pending_read = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.pending_raise {
            match rx.try_recv() {
                Ok((source, outcome)) => {
                    if let Err(e) = &outcome {
                        eprintln!("[mic-gain] no se pudo subir el volumen de {source}: {e}");
                    }
                    if let Ok(volume) = &outcome {
                        self.reading = Some((source.clone(), *volume));
                        self.read_at = Some(Instant::now());
                    }
                    self.result = Some((source, outcome));
                    self.pending_raise = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.pending_raise = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        self.pending_read.is_some() || self.pending_raise.is_some()
    }

    /// Feeds the live check with the microphone's current level.
    pub fn feed_live(&mut self, rms_dbfs: Option<f32>, now: Instant) {
        let dt = self
            .live_fed
            .map(|t| now.duration_since(t).as_secs_f64())
            .unwrap_or(0.0);
        self.live_fed = Some(now);
        match rms_dbfs {
            // Long gaps (window hidden) are not counted as speech.
            Some(level) if dt <= 0.5 => self.live.push(level, dt),
            Some(_) => {}
            None => self.live_fed = None,
        }
    }

    pub fn reset_live(&mut self) {
        self.live.clear();
        self.live_fed = None;
    }
}

/// One listenable file of the test.
#[derive(Debug, Clone)]
pub(super) struct TestFile {
    pub label: String,
    pub path: PathBuf,
}

/// Temporary folder of the audio test (deleted when leaving the section).
fn test_dir() -> PathBuf {
    std::env::temp_dir().join(format!("scrivano-prueba-{}", std::process::id()))
}

/// Writes the test samples as 48 kHz WAV files: one per track plus the mix.
fn write_test_files(tracks: Vec<(TrackKind, Vec<f32>)>) -> Result<TestOutput, String> {
    let voice = tracks
        .iter()
        .find(|(t, _)| *t == TrackKind::Mic)
        .map(|(_, samples)| TestVoice::measure(samples, SAMPLE_RATE));
    let dir = test_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let write = |path: &Path, samples: &[f32]| -> Result<(), String> {
        let mut writer = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
        for s in samples {
            writer
                .write_sample(crate::capture::mix::to_pcm16(*s))
                .map_err(|e| e.to_string())?;
        }
        writer.finalize().map_err(|e| e.to_string())
    };
    let mut files = Vec::new();
    for (track, samples) in &tracks {
        let path = dir.join(format!("{}.wav", track.key()));
        write(&path, samples)?;
        files.push(TestFile {
            label: track.display_label().to_string(),
            path,
        });
    }
    if tracks.len() == 2 {
        // Same normalized mix as the saved recordings.
        let mixed =
            crate::capture::loudness::mix_normalized(&[&tracks[0].1, &tracks[1].1], SAMPLE_RATE);
        let path = dir.join("mezcla.wav"); // i18n-ignore (file name)
        write(&path, &mixed)?;
        files.push(TestFile {
            label: tr!(es: "Mezcla", en: "Mix").to_string(),
            path,
        });
    }
    Ok((files, voice))
}

/// What a background job starts from.
enum JobInput {
    Finish {
        engine: CaptureEngine,
        details: Box<SaveDetails>,
        /// Hub session told when the audio is saved (or could not be).
        session: (Arc<ControlHub>, SessionId),
    },
    Recover {
        dir: PathBuf,
        folder: PathBuf,
    },
}

/// An interrupted session found at start-up.
#[derive(Debug, Clone)]
pub(super) struct RecoverableSession {
    pub dir: PathBuf,
    pub started_at: String,
    pub title: Option<String>,
}

/// Unfinished sessions with audio in `recordings_folder`.
pub(super) fn find_recoverable(recordings_folder: &Path) -> Vec<RecoverableSession> {
    crate::capture::recovery::find_unfinished_sessions(recordings_folder)
        .into_iter()
        .filter_map(|dir| {
            let scan = crate::capture::recovery::scan_session(&dir).ok()?;
            scan.has_audio().then(|| RecoverableSession {
                dir,
                started_at: scan.manifest.started_at.clone(),
                title: scan.manifest.title.clone(),
            })
        })
        .collect()
}

/// Output picked for the system track: its sink and the monitor that records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SystemSource {
    pub sink: String,
    /// Source to record; `None` when the server reported no monitor for that output.
    pub monitor: Option<String>,
    pub label: String,
}

impl App {
    // ── Sources ─────────────────────────────────────────────────────────────

    /// Selected microphone: source name and descriptive name.
    pub(super) fn mic_source(&self) -> Option<(String, String)> {
        self.input_devices
            .get(self.selected_input_index)
            .map(|(name, id)| (id.clone(), name.clone()))
    }

    /// Output recorded by the system track (the chosen one, or the default output when
    /// "Opciones avanzadas" says so). The monitor is always the one the server reported.
    pub(super) fn system_source(&self) -> Option<SystemSource> {
        let monitor_of = |sink: &str| -> Option<String> {
            self.output_monitors.get(sink).cloned().or_else(|| {
                (sink == "default" || sink == "@DEFAULT_SINK@").then(|| DEFAULT_MONITOR.to_string())
            })
        };
        if self.settings.follow_default_output {
            let sink = self
                .default_sink
                .clone()
                .unwrap_or_else(|| "@DEFAULT_SINK@".to_string());
            let name = self
                .output_devices
                .iter()
                .find(|(_, id)| *id == sink)
                .map(|(n, _)| n.clone())
                .unwrap_or_else(|| {
                    tr!(es: "Salida predeterminada", en: "Default output").to_string()
                });
            return Some(SystemSource {
                monitor: monitor_of(&sink),
                label: name,
                sink,
            });
        }
        self.output_devices
            .get(self.selected_output_index)
            .map(|(name, id)| SystemSource {
                sink: id.clone(),
                monitor: monitor_of(id),
                label: name.clone(),
            })
    }

    /// Track requests for `mode` with their descriptive device names. A missing monitor
    /// becomes a request that fails to open (never a guessed source name).
    fn track_requests(&self, mode: CaptureMode) -> Vec<(TrackRequest, String)> {
        let mut requests = Vec::new();
        if mode.includes(TrackKind::Mic) {
            let (source, name) = self.mic_source().unwrap_or_else(|| {
                (
                    "@DEFAULT_SOURCE@".to_string(),
                    tr!(es: "Micrófono", en: "Microphone").to_string(),
                )
            });
            requests.push((
                TrackRequest {
                    track: TrackKind::Mic,
                    source,
                },
                name,
            ));
        }
        if mode.includes(TrackKind::System) {
            let system = self.system_source();
            let (source, name) = match system {
                Some(s) => (s.monitor.unwrap_or(s.sink), s.label),
                None => (
                    DEFAULT_MONITOR.to_string(),
                    tr!(es: "Salida predeterminada", en: "Default output").to_string(),
                ),
            };
            requests.push((
                TrackRequest {
                    track: TrackKind::System,
                    source,
                },
                name,
            ));
        }
        requests
    }

    /// Remembers the outputs' monitors and the server defaults from a device probe.
    pub(super) fn adopt_probe_extras(&mut self, probe: &crate::audio_devices::AudioProbe) {
        self.output_monitors = probe
            .outputs
            .iter()
            .filter_map(|d| d.monitor_source.clone().map(|m| (d.id.clone(), m)))
            .collect::<HashMap<_, _>>();
        if probe.default_sink.is_some() {
            self.default_sink = probe.default_sink.clone();
        }
    }

    // ── Pre-check ───────────────────────────────────────────────────────────

    /// People who recorded before dual-track capture are asked once before the system
    /// sound is recorded too.
    pub(super) fn needs_system_confirmation(&self) -> bool {
        !self.settings.system_capture_confirmed
            && self.settings.capture_mode.includes(TrackKind::System)
            && !self.recordings.is_empty()
    }

    pub(super) fn answer_system_confirmation(&mut self, record_system: bool) {
        self.precheck.confirm_system = false;
        self.settings.system_capture_confirmed = true;
        if !record_system {
            self.settings.capture_mode = CaptureMode::MicOnly;
        }
        self.persist_capture_choices();
        if record_system {
            self.begin_capture();
        }
    }

    /// Saves the last valid selection (devices, mode, origin) without a visible notice.
    pub(super) fn persist_capture_choices(&mut self) {
        self.settings.input_device_id = self.mic_source().map(|(id, _)| id);
        self.settings.output_device_id = self
            .output_devices
            .get(self.selected_output_index)
            .map(|(_, id)| id.clone());
        if let Err(e) = self.settings.save() {
            eprintln!("[capture] no se pudieron guardar los ajustes: {e}");
        }
    }

    /// Free space of the recordings folder, measured in the background now and then.
    pub(super) fn free_space(&mut self) -> Option<u64> {
        let stale = self
            .free_space_checked
            .is_none_or(|t| t.elapsed() >= FREE_SPACE_REFRESH);
        if stale {
            self.free_space_checked = Some(Instant::now());
            let slot = self.free_space.clone();
            let folder = PathBuf::from(&self.settings.recordings_folder);
            std::thread::spawn(move || {
                let free = crate::health::free_space(&folder);
                *lock(&slot) = free;
            });
        }
        *lock(&self.free_space)
    }

    // ── Live capture ────────────────────────────────────────────────────────

    pub(super) fn is_recording(&self) -> bool {
        self.capture.is_some()
    }

    /// Recording started (sources open and the timer running).
    pub(super) fn capture_started(&self) -> bool {
        self.capture.as_ref().is_some_and(LiveCapture::started)
    }

    pub(super) fn capture_paused(&self) -> bool {
        self.capture.as_ref().is_some_and(LiveCapture::paused)
    }

    /// "Iniciar grabación": opens the sources; recording starts once all of them answer.
    pub(super) fn begin_capture(&mut self) {
        if self.capture.is_some() {
            return;
        }
        // Every start (button, shortcut, tray, automatic start for Meet) comes here.
        if !self.terms_accepted() {
            self.show_info(tr!(
                es: "Acepta los Términos de uso para empezar a grabar.",
                en: "Accept the Terms of Use to start recording."
            ));
            return;
        }
        self.mic_gain.reset_live();
        if !matches!(self.hub.snapshot().phase, Phase::Idle | Phase::Failed) {
            self.show_info(tr!(
                es: "Espera un momento: se está guardando la grabación anterior.",
                en: "One moment: the previous recording is still being saved.",
            ));
            return;
        }
        if self.needs_system_confirmation() {
            self.precheck.confirm_system = true;
            return;
        }
        self.stop_mic_test();
        self.stop_previews();
        let mode = self.settings.capture_mode;
        self.settings.system_capture_confirmed |= mode.includes(TrackKind::System);
        self.settings.last_source_app = self
            .precheck
            .source_app
            .and_then(|i| SOURCE_APPS.get(i))
            .map(|s| s.to_string());
        self.persist_capture_choices();

        let folder = PathBuf::from(&self.settings.recordings_folder);
        let started = chrono::Local::now();
        let compact = started.format("%Y%m%d-%H%M%S").to_string();
        let session_id = manifest::session_id(&compact, std::process::id());
        let requests = self.track_requests(mode);
        let created_at = local_now_string();
        let title = Some(self.precheck.title.trim().to_string()).filter(|t| !t.is_empty());
        let mut session_manifest = SessionManifest::new(
            &session_id,
            &created_at,
            mode,
            requests
                .iter()
                .map(|(r, name)| ManifestTrack {
                    kind: r.track,
                    source: r.source.clone(),
                    device_label: name.clone(),
                })
                .collect(),
        );
        session_manifest.title = title.clone();
        session_manifest.source_app = self.settings.last_source_app.clone();
        // Every artifact of this recording lives in its own new folder.
        let prepared = crate::recording_folder::create_recording_folder(
            &folder,
            started.naive_local(),
            crate::recording_folder::random_id,
        )
        .and_then(|dir| match session_manifest.write(&dir) {
            Ok(()) => Ok(dir),
            Err(e) => {
                // The folder was created just now and holds nothing of value.
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        });
        let session_dir = match prepared {
            Ok(dir) => dir,
            Err(e) => {
                eprintln!("[capture] no se pudo preparar la sesión: {e}");
                self.show_error(tr!(
                    es: "No se puede guardar en la carpeta de grabaciones. Elige otra carpeta \
                     en Ajustes, sección Sistema.",
                    en: "Can't save to the recordings folder. Choose another folder in \
                     Settings, System section.",
                ));
                return;
            }
        };
        let db = db_path();
        if let Ok(database) = Database::open(&db) {
            if let Err(e) =
                database.insert_recording_session(&session_id, &session_dir.to_string_lossy())
            {
                eprintln!("[capture] no se pudo registrar la sesión: {e}");
            }
        }
        let captured_sink = mode
            .includes(TrackKind::System)
            .then(|| self.system_source().map(|s| s.sink))
            .flatten();
        if self.playback_conflicts(captured_sink.as_deref()) {
            self.stop_playback();
        }
        let metered = Metered::open(
            requests,
            Sink::Disk {
                dir: session_dir.clone(),
                db_path: Some(db),
                session_id: session_id.clone(),
            },
        );
        let control: Arc<dyn RecorderControl> = metered.engine.shared().clone();
        let Some(session) = self.hub.begin(control) else {
            // Another session became active meanwhile: nothing was recorded yet.
            drop(metered);
            remove_session(&session_dir, &session_id);
            self.show_info(tr!(
                es: "Espera un momento: se está guardando la grabación anterior.",
                en: "One moment: the previous recording is still being saved.",
            ));
            return;
        };
        self.session = Some(session);
        // The browser bridge attaches a current Meet call to this recording (no-op while
        // integration is off).
        self.bridge
            .shared
            .capture_started(session, &session_id, self.bridge_auto_for.take());
        self.capture = Some(LiveCapture {
            metered,
            session_dir: session_dir.clone(),
            requested: mode,
            details: SaveDetails {
                session_id,
                session_dir,
                recordings_folder: folder,
                title,
                source_app: self.settings.last_source_app.clone(),
                created_at,
            },
            captured_sink,
            auto_paused: false,
            discard_confirm: false,
            announced_losses: Vec::new(),
        });
    }

    /// Runs every frame: levels, start once ready, losses, write errors.
    pub(super) fn poll_capture(&mut self, ctx: &egui::Context) {
        let mut announce = Vec::new();
        let mut write_error = None;
        if let Some(capture) = self.capture.as_mut() {
            capture.metered.pump();
            if !capture.started() && capture.metered.engine.open_state() == OpenState::Ready {
                capture.metered.engine.start();
                if let Some(id) = self.session {
                    self.hub.started(id);
                }
            }
            if !capture.paused() {
                // Resumed (from here or from the tray): the "all sources lost" notice goes.
                capture.auto_paused = false;
            }
            if capture.started() {
                let statuses = capture.metered.engine.statuses();
                let lost: Vec<TrackKind> = statuses
                    .iter()
                    .filter(|(_, s)| matches!(s.phase, TrackPhase::Reconnecting { .. }))
                    .map(|(t, _)| *t)
                    .collect();
                // Every source lost: pause and ask for help (nothing useful arrives).
                if !lost.is_empty() && lost.len() == statuses.len() && !capture.paused() {
                    if let Some(id) = self.session {
                        let outcome = self
                            .hub
                            .dispatch(Command::Control(id, Action::Pause), Origin::Window);
                        capture.auto_paused = outcome == Outcome::Done;
                    }
                }
                for track in &lost {
                    if !capture.announced_losses.contains(track) {
                        capture.announced_losses.push(*track);
                        announce.push(*track);
                    }
                }
                capture.announced_losses.retain(|t| lost.contains(t));
                write_error = capture.write_error();
            }
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        for track in announce {
            eprintln!("[capture] se perdió la pista {}", track.key());
        }
        if let Some(error) = write_error {
            if !self.write_error_reported {
                self.write_error_reported = true;
                eprintln!("[capture] error de escritura: {error}");
                self.show_error(tr!(
                    es: "No se puede seguir guardando el audio: el disco está lleno o no se puede \
                     escribir. Lo grabado hasta ahora está a salvo: pulsa Finalizar.",
                    en: "Can't keep saving the audio: the disk is full or can't be written to. \
                     What was recorded so far is safe: press Finish.",
                ));
            }
        }
        // "Finalizar" confirmed (here or from the tray): close the files now.
        if let Some(id) = self.hub.take_finalize() {
            self.finalize_capture(id, ctx);
        }
        self.poll_job(ctx);
    }

    /// Sends a recording action through the hub shared with the tray. Refusals are
    /// silent (the buttons already reflect the state); engine failures are shown.
    pub(super) fn control(&mut self, action: Action) -> Outcome {
        let Some(id) = self.session else {
            return Outcome::Rejected(crate::coordinator::Rejection::Obsolete);
        };
        let outcome = self
            .hub
            .dispatch(Command::Control(id, action), Origin::Window);
        if let Outcome::Failed(cause) = &outcome {
            eprintln!("[capture] {action:?}: {cause}");
            self.show_error(&trf!(
                es: "No se pudo completar la acción. {cause}",
                en: "Couldn't complete the action. {cause}",
            ));
        }
        outcome
    }

    /// A recording transition is waiting for the engine (buttons are disabled).
    pub(super) fn control_pending(&self) -> bool {
        self.hub.snapshot().pending.is_some()
    }

    pub(super) fn toggle_pause(&mut self) {
        if !self.capture_started() {
            return;
        }
        let action = if self.hub.snapshot().phase == Phase::Paused {
            Action::Resume
        } else {
            Action::Pause
        };
        self.control(action);
    }

    /// "Marcar": marker at the current useful time (debounced by the coordinator).
    /// The confirmation is shown next to the timer (a notice above would move the
    /// buttons under the pointer).
    pub(super) fn mark_moment(&mut self) {
        if self.capture_started() {
            self.control(Action::Mark);
        }
    }

    /// "Marcador en 00:20" for a few seconds after "Marcar" (window or tray).
    pub(super) fn recent_mark(&self) -> Option<f64> {
        self.hub
            .snapshot()
            .last_mark
            .filter(|(_, at)| at.elapsed() < MARK_CONFIRMATION)
            .map(|(secs, _)| secs)
    }

    pub(super) fn toggle_mic_mute(&mut self) {
        if let Some(capture) = self.capture.as_ref() {
            let engine = &capture.metered.engine;
            engine.set_mic_muted(!engine.mic_muted());
        }
    }

    /// Useful (recorded) seconds: frozen while paused, pauses excluded.
    pub(super) fn useful_secs(&self) -> f64 {
        self.capture
            .as_ref()
            .map(|c| c.metered.engine.useful_secs())
            .unwrap_or(0.0)
    }

    /// "Reintentar" for the sources that did not open.
    pub(super) fn retry_failed_tracks(&mut self) {
        if let Some(capture) = self.capture.as_mut() {
            if let OpenState::Blocked(failed) = capture.metered.engine.open_state() {
                for track in failed {
                    capture.metered.engine.retry(track);
                }
            }
        }
    }

    /// "Continuar solo con la disponible": the whole session keeps the reduced scope.
    pub(super) fn continue_with_available(&mut self) {
        if let Some(capture) = self.capture.as_mut() {
            if let OpenState::Blocked(failed) = capture.metered.engine.open_state() {
                if failed.len() >= capture.tracks().len() {
                    return;
                }
                for track in failed {
                    capture.metered.engine.drop_track(track);
                }
            }
        }
    }

    /// Gives up a capture that has not started (sources did not open). Nothing was kept.
    pub(super) fn abandon_capture(&mut self) {
        let Some(capture) = self.capture.take() else {
            return;
        };
        if let Some(id) = self.session.take() {
            self.hub.abandon(id);
            self.bridge.shared.capture_ended(id);
        }
        let dir = capture.session_dir.clone();
        let session_id = capture.details.session_id.clone();
        std::thread::spawn(move || {
            drop(capture.metered.engine.finish());
            remove_session(&dir, &session_id);
            // Meeting details (participant names) of a discarded recording go too.
            if let Ok(db) = Database::open(&db_path()) {
                if let Err(e) = crate::meeting::delete_session(db.conn(), &session_id) {
                    eprintln!("[capture] no se pudieron borrar los datos de la reunión: {e}");
                }
                if let Err(e) = crate::moments::delete_session(db.conn(), &session_id) {
                    eprintln!("[capture] no se pudieron borrar los momentos marcados: {e}");
                }
            }
        });
    }

    /// "Descartar" (second press): stops and deletes this recording's audio.
    pub(super) fn discard_capture(&mut self) {
        let confirmed = self
            .capture
            .as_mut()
            .map(|c| std::mem::replace(&mut c.discard_confirm, true))
            .unwrap_or(false);
        if confirmed {
            self.abandon_capture();
            self.show_info(tr!(es: "Grabación descartada.", en: "Recording discarded."));
        }
    }

    /// "Finalizar": through the hub (the same path as the tray), which freezes the audio
    /// at the click; then the files are closed and saved, and the text is created
    /// afterwards in the background. A second press is refused by the coordinator.
    pub(super) fn finish_capture(&mut self, ctx: &egui::Context) {
        let Some(capture) = self.capture.as_ref() else {
            return;
        };
        if !capture.started() {
            self.abandon_capture();
            return;
        }
        self.control(Action::Finish);
        if let Some(id) = self.hub.take_finalize() {
            self.finalize_capture(id, ctx);
        }
    }

    /// Finish confirmed for `id`: hands the engine to the background job.
    fn finalize_capture(&mut self, id: SessionId, ctx: &egui::Context) {
        if self.session != Some(id) {
            return;
        }
        let Some(capture) = self.capture.take() else {
            return;
        };
        self.session = None;
        self.bridge.shared.capture_ended(id);
        self.write_error_reported = false;
        self.select_newest_pending = true;
        self.spawn_job(
            JobInput::Finish {
                engine: capture.metered.engine,
                details: Box::new(capture.details),
                session: (self.hub.clone(), id),
            },
            ctx,
        );
    }

    // ── Background job ──────────────────────────────────────────────────────

    fn spawn_job(&mut self, input: JobInput, ctx: &egui::Context) {
        let job = Job::new();
        self.job = Some(job.clone());
        self.job_reported = false;
        let db_path = db_path();
        let worker = self.worker.clone();
        let ctx = ctx.clone();
        // "Cuándo transcribir" (Ajustes → Transcripción): manual leaves only the audio.
        let transcribe = self.settings.transcribe_when == TranscribeWhen::OnFinish;
        std::thread::spawn(move || {
            let saved = match input {
                JobInput::Finish {
                    engine,
                    details,
                    session: (hub, id),
                } => {
                    let output = engine.finish();
                    let saved = processing::save_session(output, &details, &db_path);
                    match &saved {
                        Ok(_) => hub.saved(id),
                        Err(e) => hub.save_failed(id, format!("{e}")),
                    }
                    saved
                }
                JobInput::Recover { dir, folder } => {
                    processing::recover_session(&dir, &folder, &db_path)
                }
            };
            match saved {
                Ok(saved) => {
                    {
                        let mut state = lock(&job.state);
                        state.recording_id = Some(saved.recording_id);
                        state.saved = Some(saved.clone());
                        state.audio_saved_notice = true;
                    }
                    // The text is a resumable job of the notebook worker: if the app
                    // quits now ("Finalizar y salir"), it continues on the next start.
                    let queued = if transcribe {
                        crate::database::Database::open(&db_path).and_then(|db| {
                            crate::notebook::worker::request_transcription(&db, saved.recording_id)
                                .map(|_| ())
                        })
                    } else {
                        Ok(())
                    };
                    if let Err(e) = queued {
                        eprintln!("[capture] no se pudo encolar la transcripción: {e}");
                    }
                    if let Some(worker) = &worker {
                        worker.wake();
                    }
                    job.set_stage(Stage::Done);
                }
                Err(e) => {
                    eprintln!("[capture] no se pudo guardar: {e:#}");
                    lock(&job.state).save_error = Some(format!("{e}"));
                    job.set_stage(Stage::Failed(format!("{e}")));
                }
            }
            ctx.request_repaint();
        });
    }

    /// Reads the job state: "Audio guardado", errors, end of processing.
    fn poll_job(&mut self, ctx: &egui::Context) {
        let Some(job) = self.job.clone() else {
            return;
        };
        let snapshot = job.snapshot();
        if snapshot.audio_saved_notice {
            lock(&job.state).audio_saved_notice = false;
            self.recordings_dirty
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.show_info(tr!(
                es: "Audio guardado. Ahora se crea el texto; puedes seguir trabajando.",
                en: "Audio saved. The text is being created now; you can keep working.",
            ));
        }
        if let Some(error) = snapshot.save_error.clone() {
            if !self.job_reported {
                self.job_reported = true;
                self.select_newest_pending = false;
                self.show_error(&trf!(
                    es: "No se pudo guardar el audio. {error} Lo que llegó a escribirse \
                     se ofrecerá \
                     para recuperar al volver a abrir Scrivano.",
                    en: "Couldn't save the audio. {error} Whatever was written will be offered \
                     for recovery the next time you open Scrivano.",
                ));
                self.recoverable = find_recoverable(Path::new(&self.settings.recordings_folder));
            }
            return;
        }
        if snapshot.stage.is_running() {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if !self.job_reported {
            self.job_reported = true;
            self.recordings_dirty
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.segments_cache = None;
            self.detail_transcript = None;
            self.nb.dirty = true;
            match &snapshot.stage {
                Stage::Done => {
                    // Progress of the text is shown by the notebook card of the recording.
                    self.job = None;
                }
                Stage::Failed(reason) => {
                    eprintln!("[processing] {reason}");
                }
                _ => {}
            }
        }
    }

    pub(super) fn is_busy_processing(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|j| j.snapshot().stage.is_running())
    }

    /// Recording the job works on, once its audio is saved.
    pub(super) fn job_recording_id(&self) -> Option<i64> {
        self.job.as_ref().and_then(|j| j.snapshot().recording_id)
    }

    /// "Reintentar": queues the text again for the saved audio.
    pub(super) fn retry_job(&mut self, _ctx: &egui::Context) {
        let saved = self.job.as_ref().and_then(|j| j.snapshot().saved);
        if let Some(saved) = saved {
            self.job = None;
            self.request_transcription(saved.recording_id);
        }
    }

    pub(super) fn dismiss_job(&mut self) {
        if !self.is_busy_processing() {
            self.job = None;
            self.hub.acknowledge_failure();
        }
    }

    // ── Recovery ────────────────────────────────────────────────────────────

    /// "Recuperar grabación": keeps the valid parts, repairs copies, marks the gaps.
    pub(super) fn recover_session(&mut self, dir: &Path, ctx: &egui::Context) {
        self.recoverable.retain(|r| r.dir != dir);
        self.select_newest_pending = true;
        self.spawn_job(
            JobInput::Recover {
                dir: dir.to_path_buf(),
                folder: PathBuf::from(&self.settings.recordings_folder),
            },
            ctx,
        );
    }

    /// "Descartar" on the recovery prompt: no longer offered; the files stay on disk.
    pub(super) fn dismiss_recovery(&mut self, dir: &Path) {
        self.recoverable.retain(|r| r.dir != dir);
        if let Err(e) = manifest::mark_finished(dir, None) {
            eprintln!("[recovery] no se pudo marcar la sesión: {e}");
        }
        if let Ok(manifest) = SessionManifest::read(dir) {
            if let Ok(db) = Database::open(&db_path()) {
                let _ = db.set_session_status(&manifest.session_id, "dismissed");
            }
        }
    }

    // ── Playback during capture ─────────────────────────────────────────────

    /// Playing through the output being recorded would put the playback in the recording.
    pub(super) fn playback_conflicts(&self, captured_sink: Option<&str>) -> bool {
        let Some(sink) = captured_sink else {
            return false;
        };
        match self.default_sink.as_deref() {
            Some(default) => sink == default || sink == "default" || sink == "@DEFAULT_SINK@",
            None => true,
        }
    }

    /// Why playback is not possible now (shown instead of playing).
    pub(super) fn playback_blocked_reason(&self) -> Option<&'static str> {
        let capture = self.capture.as_ref()?;
        self.playback_conflicts(capture.captured_sink.as_deref())
            .then(|| {
                tr!(
                    es: "Mientras se graba el sonido del equipo no se puede reproducir audio, \
                     porque \
                     también quedaría grabado. Podrás escucharlo al finalizar.",
                    en: "Audio can't be played while the computer's sound is being recorded, \
                     because it would be recorded too. You can listen once you finish.",
                )
            })
    }

    // ── Previews (live levels outside a recording) ──────────────────────────

    /// Live levels of the chosen sources while the Audio settings are visible.
    pub(super) fn ensure_preview(&mut self) {
        self.preview_wanted = true;
        if self.capture.is_some() || matches!(self.audio_test, Some(AudioTest::Recording { .. })) {
            self.stop_previews();
            return;
        }
        let requests = self.track_requests(self.settings.capture_mode);
        let sources: Vec<String> = requests.iter().map(|(r, _)| r.source.clone()).collect();
        let current = self.preview.as_ref().map(|p| {
            p.meters
                .iter()
                .filter_map(|m| p.engine.source_of(m.track).map(str::to_string))
                .collect::<Vec<_>>()
        });
        if current.as_ref() != Some(&sources) {
            self.preview = Some(Metered::open(requests, Sink::LevelsOnly));
        }
        if let Some(preview) = self.preview.as_mut() {
            if !preview.engine.is_started() && preview.engine.open_state() == OpenState::Ready {
                preview.engine.start();
            }
            preview.pump();
        }
    }

    /// Stops the level preview (dropping the engine joins its threads).
    pub(super) fn stop_previews(&mut self) {
        self.preview = None;
    }

    /// Called once per frame after drawing: previews nobody looked at are closed, and the
    /// test files are deleted when leaving the section.
    pub(super) fn end_frame_previews(&mut self) {
        if !self.preview_wanted {
            self.stop_previews();
            if self.audio_test.is_some() {
                self.discard_audio_test();
            }
        }
        self.preview_wanted = false;
    }

    // ── Microphone volume ───────────────────────────────────────────────────

    /// Input whose volume matters now: the chosen microphone, when the mode records it.
    pub(super) fn mic_volume_source(&self) -> Option<String> {
        if !self.settings.capture_mode.includes(TrackKind::Mic) {
            return None;
        }
        self.mic_source().map(|(id, _)| id)
    }

    /// Reads the chosen microphone's volume in the background when it changed or the
    /// last reading is old. Never changes anything.
    pub(super) fn refresh_mic_volume(&mut self, ctx: &egui::Context) {
        let busy = self.mic_gain.poll();
        let Some(source) = self.mic_volume_source() else {
            return;
        };
        let changed = self.mic_gain.read_for.as_deref() != Some(source.as_str());
        let stale = self
            .mic_gain
            .read_at
            .is_none_or(|t| t.elapsed() >= MIC_VOLUME_REFRESH);
        if !busy && (stale || changed) {
            self.mic_gain.read_for = Some(source.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            let wanted = source.clone();
            std::thread::spawn(move || {
                let outcome = crate::capture::pulse::source_volume(&wanted);
                let _ = tx.send((wanted, outcome));
            });
            self.mic_gain.pending_read = Some(rx);
            self.mic_gain.read_at = Some(Instant::now());
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    /// "Subir volumen del micrófono": sets the chosen input to 100 % in the background
    /// and reads it back. Only runs on that button.
    pub(super) fn raise_mic_volume(&mut self) {
        if self.mic_gain.raising() {
            return;
        }
        let Some(source) = self.mic_volume_source() else {
            return;
        };
        self.mic_gain.result = None;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let outcome = crate::capture::pulse::raise_source_volume(&source);
            let _ = tx.send((source, outcome));
        });
        self.mic_gain.pending_raise = Some(rx);
    }

    /// Microphone measurement of the finished "Probar 10 segundos", if any.
    pub(super) fn test_voice(&self) -> Option<TestVoice> {
        match &self.audio_test {
            Some(AudioTest::Ready { voice, .. }) => *voice,
            _ => None,
        }
    }

    // ── "Probar 10 segundos" ────────────────────────────────────────────────

    pub(super) fn start_audio_test(&mut self) {
        if self.capture.is_some() {
            return;
        }
        self.discard_audio_test();
        self.stop_previews();
        let requests = self.track_requests(self.settings.capture_mode);
        let metered = Metered::open(
            requests,
            Sink::Memory {
                max_samples: u64::from(SAMPLE_RATE) * (TEST_SECONDS + 1),
            },
        );
        self.audio_test = Some(AudioTest::Recording {
            metered,
            started: Instant::now(),
        });
    }

    /// Advances the test: start when ready, stop after 10 s, collect the files.
    pub(super) fn poll_audio_test(&mut self, ctx: &egui::Context) {
        let Some(test) = self.audio_test.take() else {
            return;
        };
        self.audio_test = Some(match test {
            AudioTest::Recording {
                mut metered,
                started,
            } => {
                metered.pump();
                match metered.engine.open_state() {
                    OpenState::Blocked(_) => AudioTest::Failed(
                        tr!(
                            es: "No se pudo abrir una de las fuentes. Revisa los dispositivos \
                                 elegidos.",
                            en: "Couldn't open one of the sources. Check the chosen devices.",
                        )
                        .to_string(),
                    ),
                    OpenState::Ready if !metered.engine.is_started() => {
                        metered.engine.start();
                        AudioTest::Recording {
                            metered,
                            started: Instant::now(),
                        }
                    }
                    _ if metered.engine.is_started()
                        && started.elapsed() >= Duration::from_secs(TEST_SECONDS) =>
                    {
                        let slot = Arc::new(Mutex::new(None));
                        let out = slot.clone();
                        let ctx = ctx.clone();
                        std::thread::spawn(move || {
                            let output = metered.engine.finish();
                            let tracks = output
                                .tracks
                                .into_iter()
                                .filter_map(|(t, r)| match r {
                                    Ok(ConsumerOutput::Memory(samples)) => Some((t, samples)),
                                    _ => None,
                                })
                                .collect();
                            *lock(&out) = Some(write_test_files(tracks));
                            ctx.request_repaint();
                        });
                        AudioTest::Saving(slot)
                    }
                    _ => {
                        ctx.request_repaint_after(Duration::from_millis(33));
                        AudioTest::Recording { metered, started }
                    }
                }
            }
            AudioTest::Saving(slot) => {
                let done = lock(&slot).take();
                match done {
                    Some(Ok((files, voice))) => AudioTest::Ready {
                        files,
                        dir: test_dir(),
                        voice,
                    },
                    Some(Err(e)) => {
                        eprintln!("[audio-test] {e}");
                        AudioTest::Failed(
                            tr!(
                                es: "No se pudo preparar la prueba para escucharla.",
                                en: "Couldn't prepare the test for listening.",
                            )
                            .into(),
                        )
                    }
                    None => AudioTest::Saving(slot),
                }
            }
            other => other,
        });
    }

    /// Ends the test and deletes its temporary files.
    pub(super) fn discard_audio_test(&mut self) {
        if let Some(AudioTest::Ready { dir, files, .. }) = self.audio_test.take() {
            #[cfg(feature = "audio-playback")]
            if self.current_playing_id.is_none() {
                if let Some(player) = self.audio_player.as_mut() {
                    player.stop();
                }
            }
            for file in files {
                let _ = std::fs::remove_file(file.path);
            }
            let _ = std::fs::remove_dir(dir);
        }
    }

    /// Plays one file of the test.
    #[cfg(feature = "audio-playback")]
    pub(super) fn play_test_file(&mut self, path: &Path) {
        if self.current_playing_id.is_some() {
            self.stop_playback();
        }
        if let Some(player) = self.audio_player.as_mut() {
            if let Err(e) = player.play(&path.to_string_lossy()) {
                eprintln!("[audio-test] {e:#}");
                self.show_error(tr!(
                    es: "No se pudo reproducir la prueba.",
                    en: "Couldn't play the test.",
                ));
            }
        }
    }
}

/// Deletes the folder of a session that never started and marks it discarded.
fn remove_session(dir: &Path, session_id: &str) {
    if let Err(e) = std::fs::remove_dir_all(dir) {
        eprintln!("[capture] no se pudo borrar la sesión: {e}");
    }
    if let Ok(db) = Database::open(&db_path()) {
        let _ = db.set_session_status(session_id, "discarded");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_files_include_each_track_and_the_mix_and_measure_the_voice() {
        let (files, voice) = write_test_files(vec![
            (TrackKind::Mic, vec![0.5; 480]),
            (TrackKind::System, vec![-0.5; 240]),
        ])
        .expect("files");
        let voice = voice.expect("mic measured");
        assert!((voice.peak_dbfs + 6.0).abs() < 0.1);
        assert_eq!(voice.active_dbfs, None, "10 ms is not speech");
        let labels: Vec<&str> = files.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, vec!["Micrófono", "Sistema", "Mezcla"]);
        let mix = hound::WavReader::open(&files[2].path).expect("mix");
        assert_eq!(mix.spec().sample_rate, SAMPLE_RATE);
        assert_eq!(mix.duration(), 480);
        for f in &files {
            let _ = std::fs::remove_file(&f.path);
        }
        let _ = std::fs::remove_dir(test_dir());
    }

    #[test]
    fn live_voice_check_counts_only_steady_frames() {
        let start = Instant::now();
        let mut gain = MicGain::default();
        let mut now = start;
        // 11 s of quiet speech at 20 ms frames: "Voz baja".
        for _ in 0..550 {
            now += Duration::from_millis(20);
            gain.feed_live(Some(-40.0), now);
        }
        assert!(gain.live.is_quiet());
        gain.reset_live();
        // A long gap (hidden window) is not counted as speech.
        gain.feed_live(Some(-40.0), start);
        gain.feed_live(Some(-40.0), start + Duration::from_secs(30));
        assert!(!gain.live.is_quiet());
        assert_eq!(gain.volume_of("testmic"), None);
        assert!(!gain.raising());
    }

    #[test]
    fn recoverable_sessions_need_audio() {
        let root = tempfile::tempdir().expect("tempdir");
        let sessions = manifest::sessions_root(root.path());
        let empty = sessions.join("empty");
        std::fs::create_dir_all(&empty).expect("dir");
        SessionManifest::new(
            "empty",
            "2026-12-12 10:00:00",
            CaptureMode::MicOnly,
            Vec::new(),
        )
        .write(&empty)
        .expect("manifest");
        assert!(find_recoverable(root.path()).is_empty());
    }

    #[test]
    fn recoverable_sessions_include_per_recording_folders() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("2026-12-13_1405_k3f9x2");
        std::fs::create_dir_all(&dir).expect("dir");
        let mut m = SessionManifest::new(
            "new",
            "2026-12-13 14:05:00",
            CaptureMode::MicOnly,
            vec![ManifestTrack {
                kind: TrackKind::Mic,
                source: "mic".into(),
                device_label: "Mic".into(),
            }],
        );
        m.title = Some("Daily".into());
        m.write(&dir).expect("manifest");
        let mut writer = crate::capture::parts::PartWriter::new(
            &dir,
            TrackKind::Mic,
            crate::capture::assemble::session_format(),
            crate::capture::PART_SAMPLES,
        );
        writer.write_at(0, &[0.1; 480]).expect("write");
        writer.finish().expect("finish");
        let found = find_recoverable(root.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].dir, dir);
        assert_eq!(found[0].title.as_deref(), Some("Daily"));
    }

    #[test]
    fn waveform_heights_are_right_aligned_on_the_db_scale() {
        let heights = waveform_heights(&[1.0, 0.031_622_8, 0.0]);
        assert_eq!(heights.len(), RING_LEN);
        assert!(heights[..RING_LEN - 3].iter().all(|h| *h == 0.0));
        assert!((heights[RING_LEN - 3] - 1.0).abs() < 1e-6, "0 dBFS is full");
        assert!(
            (heights[RING_LEN - 2] - 0.5).abs() < 1e-3,
            "-30 dBFS is half"
        );
        assert_eq!(heights[RING_LEN - 1], 0.0, "silence draws nothing");
        let long = vec![0.5; RING_LEN + 30];
        assert_eq!(waveform_heights(&long).len(), RING_LEN);
        assert_eq!(waveform_heights(&[]), vec![0.0; RING_LEN]);
    }
}
