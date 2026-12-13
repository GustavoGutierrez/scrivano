//! Capture engine: one capture thread and one consumer thread per track.
//!
//! ```text
//!               ┌────────────── EngineShared (clock, stop, mute, events) ──────────────┐
//!  mic source ──► capture thread ─(bounded 256 blocks)─► writer thread ─► mic_NNNN.wav
//!  monitor    ──► capture thread ─(bounded 256 blocks)─► writer thread ─► system_NNNN.wav
//!                      │  └─(lossy 512 frames)─► analysis thread ─► latest snapshot ─► UI
//!                      └── blocks come from a per-track pool the writer refills
//! ```
//!
//! The consumer is a disk writer ([`Sink::Disk`]), an in-memory collector for
//! "Probar 10 segundos" ([`Sink::Memory`]) or nothing at all for live level meters
//! ([`Sink::LevelsOnly`]). The UI talks to the engine only through short locks on the
//! clock and status cells, and reads the live analysis ([`super::analysis`]) as the latest
//! published snapshot.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::analysis::{self, ViewNeeds, VizShared, VizSnapshot};
use super::clock::UsefulClock;
use super::manifest::SessionManifest;
use super::parts::{ClosedPart, PartWriter, TrackFiles};
use super::{
    AudioBlock, CaptureEvent, EventKind, TrackKind, VizFrame, BLOCK_SAMPLES, PART_SAMPLES,
    SAMPLE_RATE,
};
use crate::database::Database;

/// Blocks a writer may fall behind before the capture thread starts dropping (~5 s).
pub const BLOCK_QUEUE: usize = 256;
/// Level frames kept for the UI before older ones are dropped.
pub const VIZ_QUEUE: usize = 512;
/// Blocks preallocated per track.
pub const POOL_BLOCKS: usize = 64;
/// How often the writer rewrites the header of the open part.
pub const FLUSH_EVERY: Duration = Duration::from_secs(5);

/// Locks a mutex even if another thread panicked while holding it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// State shared by the engine, its threads and the UI.
pub struct EngineShared {
    pub epoch: Instant,
    pub clock: Mutex<UsefulClock>,
    /// Mirrors the clock generation so threads only lock when it changed.
    pub clock_generation: AtomicU64,
    pub stop: AtomicBool,
    pub mic_muted: AtomicBool,
    pub events: Mutex<Vec<CaptureEvent>>,
}

impl EngineShared {
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            clock: Mutex::new(UsefulClock::new(SAMPLE_RATE)),
            clock_generation: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            mic_muted: AtomicBool::new(false),
            events: Mutex::new(Vec::new()),
        }
    }

    /// Time since the engine started.
    pub fn now(&self) -> Duration {
        self.epoch.elapsed()
    }

    pub fn clock(&self) -> UsefulClock {
        *lock(&self.clock)
    }

    fn update_clock(&self, change: impl FnOnce(&mut UsefulClock, Duration)) -> UsefulClock {
        let mut clock = lock(&self.clock);
        change(&mut clock, self.now());
        self.clock_generation
            .store(clock.generation(), Ordering::SeqCst);
        *clock
    }

    pub fn push_event(
        &self,
        position: u64,
        kind: EventKind,
        track: Option<TrackKind>,
        note: Option<String>,
    ) {
        lock(&self.events).push(CaptureEvent {
            position,
            wall_time: crate::library_index::local_now_string(),
            kind,
            track,
            note,
        });
    }

    /// Pauses at a common cut. Returns the cut (useful samples), `None` when the clock
    /// was not running. Safe from any thread (the tray and the UI share it).
    pub fn pause(&self) -> Option<u64> {
        let mut cut = None;
        self.update_clock(|c, now| cut = c.pause(now));
        if let Some(position) = cut {
            self.push_event(position, EventKind::Pause, None, None);
        }
        cut
    }

    /// End of the recording: stops the useful clock *without* recording a pause and
    /// returns the end position. Idempotent: once cut, the frozen position is returned,
    /// so "Finalizar" can freeze the audio at the click (from the tray, any thread) and
    /// [`CaptureEngine::finish`] closes the files later at the same cut.
    pub fn final_cut(&self) -> u64 {
        let mut cut = None;
        self.update_clock(|c, now| cut = c.pause(now));
        cut.unwrap_or_else(|| self.useful_position())
    }

    /// Resumes a paused clock; `false` when it was not paused.
    pub fn resume(&self) -> bool {
        let mut resumed = false;
        let clock = self.update_clock(|c, now| resumed = c.resume(now));
        if resumed {
            self.push_event(clock.position_at(self.now()), EventKind::Resume, None, None);
        }
        resumed
    }

    pub fn is_started(&self) -> bool {
        self.clock().is_started()
    }

    pub fn is_paused(&self) -> bool {
        self.clock().is_paused()
    }

    /// Useful (recorded) seconds so far; frozen while paused.
    pub fn useful_secs(&self) -> f64 {
        self.clock().useful_secs(self.now())
    }

    /// Current useful position in samples (for markers).
    pub fn useful_position(&self) -> u64 {
        self.clock().position_at(self.now())
    }

    /// Records a marker at the current useful position and returns it (seconds).
    pub fn mark(&self, note: Option<String>) -> f64 {
        let position = self.useful_position();
        self.push_event(position, EventKind::Marker, None, note);
        super::samples_to_secs(position)
    }
}

impl Default for EngineShared {
    fn default() -> Self {
        Self::new()
    }
}

/// Life cycle of one track's source.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackPhase {
    Opening,
    /// Connected, waiting for the recording to start.
    Ready,
    Running,
    Paused,
    /// Lost after it worked: retrying the same source.
    Reconnecting {
        attempt: u32,
        retry_in: Duration,
    },
    /// Could not be opened at start (see `last_error`).
    Failed,
    Stopped,
}

/// What the UI shows about a track.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackStatus {
    pub phase: TrackPhase,
    /// Negotiated format, e.g. "f32le 1ch 48000 Hz".
    pub negotiated: Option<String>,
    pub latency_ms: Option<f64>,
    /// Blocks dropped because the writer queue was full.
    pub dropped_blocks: u64,
    pub reconnections: u32,
    /// Technical reason of the last failure (logs, "Opciones avanzadas").
    pub last_error: Option<String>,
    /// The writer could not write (disk full…): persistent error.
    pub write_error: Option<String>,
    pub parts_closed: u32,
}

impl Default for TrackStatus {
    fn default() -> Self {
        Self {
            phase: TrackPhase::Opening,
            negotiated: None,
            latency_ms: None,
            dropped_blocks: 0,
            reconnections: 0,
            last_error: None,
            write_error: None,
            parts_closed: 0,
        }
    }
}

pub type StatusCell = Arc<Mutex<TrackStatus>>;

/// Where captured blocks go.
#[derive(Debug, Clone)]
pub enum Sink {
    /// WAV parts in `dir`; closed parts are registered under `session_id` when a database
    /// path is given.
    Disk {
        dir: PathBuf,
        db_path: Option<PathBuf>,
        session_id: String,
    },
    /// Keep up to `max_samples` per track in memory ("Probar 10 segundos").
    Memory { max_samples: u64 },
    /// Only feed the level meters.
    LevelsOnly,
}

/// A track to open: kind and exact PulseAudio source name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackRequest {
    pub track: TrackKind,
    pub source: String,
}

/// What a consumer thread produced.
#[derive(Debug, Clone, PartialEq)]
pub enum ConsumerOutput {
    Disk(TrackFiles),
    Memory(Vec<f32>),
    Nothing,
}

/// Everything the capture thread needs (see `pulse::spawn_track_capture`).
pub struct TrackChannels {
    /// Set to stop only this track (the engine-wide flag is `EngineShared::stop`).
    pub stop: Arc<AtomicBool>,
    pub blocks: Option<SyncSender<AudioBlock>>,
    pub pool: Receiver<Vec<f32>>,
    pub viz: SyncSender<VizFrame>,
    /// View heartbeat and sample buffers of the live analysis.
    pub viz_shared: Arc<VizShared>,
}

struct TrackRuntime {
    request: TrackRequest,
    status: StatusCell,
    stop: Arc<AtomicBool>,
    capture: Option<JoinHandle<()>>,
    consumer: Option<JoinHandle<Result<ConsumerOutput, String>>>,
}

/// Opening result of the requested tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenState {
    Opening,
    Ready,
    /// These tracks could not be opened.
    Blocked(Vec<TrackKind>),
}

/// Result of [`CaptureEngine::finish`].
#[derive(Debug, Clone)]
pub struct EngineOutput {
    pub tracks: Vec<(TrackKind, Result<ConsumerOutput, String>)>,
    pub useful_samples: u64,
    pub events: Vec<CaptureEvent>,
}

/// Function that starts the capture thread of a track. Injected so tests can feed
/// synthetic audio without a sound server.
pub type CaptureSpawner =
    fn(TrackRequest, Arc<EngineShared>, StatusCell, TrackChannels) -> JoinHandle<()>;

pub struct CaptureEngine {
    shared: Arc<EngineShared>,
    tracks: Vec<TrackRuntime>,
    viz_tx: SyncSender<VizFrame>,
    viz: Arc<VizShared>,
    analysis: Option<JoinHandle<()>>,
    sink: Sink,
    spawner: CaptureSpawner,
}

impl CaptureEngine {
    /// Opens the requested tracks with the PulseAudio capture threads.
    pub fn open(requests: Vec<TrackRequest>, sink: Sink) -> Self {
        Self::open_with(requests, sink, super::pulse::spawn_track_capture)
    }

    /// Same as [`CaptureEngine::open`] with a custom capture thread (tests).
    pub fn open_with(requests: Vec<TrackRequest>, sink: Sink, spawner: CaptureSpawner) -> Self {
        let (viz_tx, viz_rx) = mpsc::sync_channel(VIZ_QUEUE);
        let shared = Arc::new(EngineShared::new());
        let viz = Arc::new(VizShared::new());
        let analysis = {
            let shared = shared.clone();
            let viz = viz.clone();
            std::thread::Builder::new()
                .name("scrivano-analysis".to_string())
                .spawn(move || analysis::run_analysis(viz_rx, shared, viz))
                .ok()
        };
        let mut engine = Self {
            shared,
            tracks: Vec::new(),
            viz_tx,
            viz,
            analysis,
            sink,
            spawner,
        };
        for request in requests {
            let runtime = engine.spawn_track(request, Arc::new(Mutex::new(TrackStatus::default())));
            engine.tracks.push(runtime);
        }
        engine
    }

    fn spawn_track(&self, request: TrackRequest, status: StatusCell) -> TrackRuntime {
        let (pool_tx, pool_rx) = mpsc::sync_channel::<Vec<f32>>(POOL_BLOCKS * 2);
        for _ in 0..POOL_BLOCKS {
            let _ = pool_tx.try_send(Vec::with_capacity(BLOCK_SAMPLES * 4));
        }
        let (blocks, consumer) = match &self.sink {
            Sink::LevelsOnly => (None, None),
            sink => {
                let (tx, rx) = mpsc::sync_channel::<AudioBlock>(BLOCK_QUEUE);
                let sink = sink.clone();
                let track = request.track;
                let status = status.clone();
                let handle = std::thread::Builder::new()
                    .name(format!("scrivano-writer-{}", track.key()))
                    .spawn(move || run_consumer(sink, track, rx, pool_tx, status))
                    .ok();
                (Some(tx), handle)
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        let channels = TrackChannels {
            stop: stop.clone(),
            blocks,
            pool: pool_rx,
            viz: self.viz_tx.clone(),
            viz_shared: self.viz.clone(),
        };
        let capture = (self.spawner)(
            request.clone(),
            self.shared.clone(),
            status.clone(),
            channels,
        );
        TrackRuntime {
            request,
            status,
            stop,
            capture: Some(capture),
            consumer,
        }
    }

    pub fn shared(&self) -> &Arc<EngineShared> {
        &self.shared
    }

    /// Tracks still part of the session.
    pub fn track_kinds(&self) -> Vec<TrackKind> {
        self.tracks.iter().map(|t| t.request.track).collect()
    }

    pub fn source_of(&self, track: TrackKind) -> Option<&str> {
        self.tracks
            .iter()
            .find(|t| t.request.track == track)
            .map(|t| t.request.source.as_str())
    }

    /// Whether every requested track opened.
    pub fn open_state(&self) -> OpenState {
        let mut failed = Vec::new();
        let mut opening = false;
        for t in &self.tracks {
            match lock(&t.status).phase {
                TrackPhase::Opening => opening = true,
                TrackPhase::Failed => failed.push(t.request.track),
                _ => {}
            }
        }
        if opening {
            OpenState::Opening
        } else if failed.is_empty() {
            OpenState::Ready
        } else {
            OpenState::Blocked(failed)
        }
    }

    /// Starts the common clock: from now on samples are kept.
    pub fn start(&self) {
        self.shared.update_clock(|c, now| c.start(now));
    }

    pub fn is_started(&self) -> bool {
        self.shared.is_started()
    }

    /// Opens a failed track again (same source).
    pub fn retry(&mut self, track: TrackKind) {
        let Some(index) = self.tracks.iter().position(|t| t.request.track == track) else {
            return;
        };
        let old = self.tracks.remove(index);
        let request = old.request.clone();
        let status = old.status.clone();
        let _ = join_runtime(old);
        *lock(&status) = TrackStatus::default();
        let runtime = self.spawn_track(request, status);
        self.tracks.insert(index, runtime);
    }

    /// Removes a track from the session ("Continuar solo con la disponible").
    pub fn drop_track(&mut self, track: TrackKind) {
        if let Some(index) = self.tracks.iter().position(|t| t.request.track == track) {
            let runtime = self.tracks.remove(index);
            let _ = join_runtime(runtime);
        }
    }

    /// Pauses at a common cut. Returns the cut (useful samples).
    pub fn pause(&self) -> Option<u64> {
        self.shared.pause()
    }

    pub fn resume(&self) -> bool {
        self.shared.resume()
    }

    pub fn is_paused(&self) -> bool {
        self.shared.is_paused()
    }

    /// Useful (recorded) seconds so far; frozen while paused.
    pub fn useful_secs(&self) -> f64 {
        self.shared.useful_secs()
    }

    /// Current useful position in samples (for markers).
    pub fn useful_position(&self) -> u64 {
        self.shared.useful_position()
    }

    /// Records a marker at the current useful position and returns it (seconds).
    pub fn mark(&self, note: Option<String>) -> f64 {
        self.shared.mark(note)
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.shared.mic_muted.store(muted, Ordering::SeqCst);
    }

    pub fn mic_muted(&self) -> bool {
        self.shared.mic_muted.load(Ordering::SeqCst)
    }

    /// Status of every track (short locks).
    pub fn statuses(&self) -> Vec<(TrackKind, TrackStatus)> {
        self.tracks
            .iter()
            .map(|t| (t.request.track, lock(&t.status).clone()))
            .collect()
    }

    /// A view is drawing the tracks now and needs `needs` (call it every frame it draws;
    /// without calls the waveform and spectrum stop being computed).
    pub fn watch(&self, needs: ViewNeeds) {
        self.viz.control.watch(needs, self.shared.now());
    }

    /// Latest published analysis, or `None` if it is being replaced right now (keep the
    /// previous one).
    pub fn snapshot(&self) -> Option<Arc<VizSnapshot>> {
        self.viz.slot.try_latest()
    }

    /// Seconds since the engine started (time base of [`VizFrame::at`]).
    pub fn now_secs(&self) -> f64 {
        self.shared.now().as_secs_f64()
    }

    /// Events recorded so far (kept in the engine until [`CaptureEngine::finish`]).
    pub fn events(&self) -> Vec<CaptureEvent> {
        lock(&self.shared.events).clone()
    }

    /// Stops at a common end cut, waits for every thread and returns what was written.
    /// Blocks: call it from a background thread.
    pub fn finish(mut self) -> EngineOutput {
        // The end cut records no pause event (the end of a recording is not a pause).
        let useful_samples = self.shared.final_cut();
        self.shared.stop.store(true, Ordering::SeqCst);
        let mut tracks = Vec::new();
        for runtime in self.tracks.drain(..) {
            let track = runtime.request.track;
            tracks.push((track, join_runtime(runtime)));
        }
        let events = lock(&self.shared.events).clone();
        EngineOutput {
            tracks,
            useful_samples,
            events,
        }
    }
}

impl Drop for CaptureEngine {
    fn drop(&mut self) {
        // Dropping without finish (discard, closing the settings meters): stop threads.
        self.shared.stop.store(true, Ordering::SeqCst);
        for runtime in self.tracks.drain(..) {
            let _ = join_runtime(runtime);
        }
        if let Some(analysis) = self.analysis.take() {
            let _ = analysis.join();
        }
    }
}

fn join_runtime(runtime: TrackRuntime) -> Result<ConsumerOutput, String> {
    runtime.stop.store(true, Ordering::SeqCst);
    if let Some(handle) = runtime.capture {
        if handle.join().is_err() {
            eprintln!("[capture] capture thread panicked");
        }
    }
    match runtime.consumer {
        Some(handle) => handle
            .join()
            .unwrap_or_else(|_| Err(crate::tr!(es: "el proceso de escritura se detuvo", en: "the writer process stopped").to_string())),
        None => Ok(ConsumerOutput::Nothing),
    }
}

/// Consumer thread body.
fn run_consumer(
    sink: Sink,
    track: TrackKind,
    rx: Receiver<AudioBlock>,
    pool: SyncSender<Vec<f32>>,
    status: StatusCell,
) -> Result<ConsumerOutput, String> {
    match sink {
        Sink::Disk {
            dir,
            db_path,
            session_id,
        } => run_disk_writer(&dir, db_path, &session_id, track, rx, pool, status),
        Sink::Memory { max_samples } => {
            let mut samples: Vec<f32> = Vec::new();
            for mut block in rx.iter() {
                let start = block.position.min(max_samples) as usize;
                let end = (block.position + block.samples.len() as u64).min(max_samples) as usize;
                if samples.len() < end {
                    samples.resize(end, 0.0);
                }
                if end > start {
                    samples[start..end].copy_from_slice(&block.samples[..end - start]);
                }
                block.samples.clear();
                let _ = pool.try_send(block.samples);
            }
            Ok(ConsumerOutput::Memory(samples))
        }
        Sink::LevelsOnly => Ok(ConsumerOutput::Nothing),
    }
}

/// Registers a closed part (best effort: recovery also works from the files alone).
fn register_part(
    db: &mut Option<Database>,
    db_path: &Option<PathBuf>,
    session: &str,
    part: &ClosedPart,
) {
    let Some(path) = db_path else { return };
    if db.is_none() {
        match Database::open(path) {
            Ok(opened) => *db = Some(opened),
            Err(e) => {
                eprintln!("[capture] no se pudo abrir la base de datos: {e}");
                return;
            }
        }
    }
    if let Some(db) = db.as_ref() {
        if let Err(e) = db.upsert_track_part(&crate::database::TrackPartRow {
            session_id: session.to_string(),
            track: part.track.key().to_string(),
            part_index: i64::from(part.index),
            path: part.path.to_string_lossy().into_owned(),
            start_sample: part.start_sample as i64,
            length: part.length as i64,
            sample_rate: i64::from(part.sample_rate),
            status: "complete".to_string(),
            hash: Some(part.hash.clone()),
            recording_id: None,
        }) {
            eprintln!("[capture] no se pudo registrar la parte: {e}");
        }
    }
}

fn run_disk_writer(
    dir: &std::path::Path,
    db_path: Option<PathBuf>,
    session_id: &str,
    track: TrackKind,
    rx: Receiver<AudioBlock>,
    pool: SyncSender<Vec<f32>>,
    status: StatusCell,
) -> Result<ConsumerOutput, String> {
    let format = SessionManifest::read(dir)
        .map(|m| m.format())
        .unwrap_or_else(|_| super::assemble::session_format());
    let mut writer = Some(PartWriter::new(dir, track, format, PART_SAMPLES));
    let mut db: Option<Database> = None;
    let mut last_flush = Instant::now();
    let mut failure: Option<String> = None;
    let mut saved: Option<TrackFiles> = None;

    let fail =
        |writer: &mut Option<PartWriter>, e: std::io::Error, failure: &mut Option<String>| {
            let message = e.to_string();
            eprintln!("[capture] error de escritura ({}): {message}", track.key());
            lock(&status).write_error = Some(message.clone());
            *failure = Some(message);
            // Save what is available: close the open part if the disk still allows it.
            writer.take().and_then(|w| w.finish().ok())
        };

    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(mut block) => {
                if let Some(w) = writer.as_mut() {
                    match w.write_at(block.position, &block.samples) {
                        Ok(closed) => {
                            for part in &closed {
                                register_part(&mut db, &db_path, session_id, part);
                            }
                            if !closed.is_empty() {
                                lock(&status).parts_closed += closed.len() as u32;
                            }
                        }
                        Err(e) => saved = fail(&mut writer, e, &mut failure),
                    }
                }
                block.samples.clear();
                let _ = pool.try_send(block.samples);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if last_flush.elapsed() >= FLUSH_EVERY {
            last_flush = Instant::now();
            if let Some(w) = writer.as_mut() {
                if let Err(e) = w.flush() {
                    saved = fail(&mut writer, e, &mut failure);
                }
            }
        }
    }

    if let Some(w) = writer.take() {
        match w.finish() {
            Ok(files) => saved = Some(files),
            Err(e) => {
                lock(&status).write_error = Some(e.to_string());
                failure = Some(e.to_string());
            }
        }
    }
    if let Some(files) = &saved {
        // Register the last part (and any closed before a failure) once more: idempotent.
        for part in &files.parts {
            register_part(&mut db, &db_path, session_id, part);
        }
    }
    match (saved, failure) {
        (Some(files), _) => Ok(ConsumerOutput::Disk(files)),
        (None, Some(message)) => Err(message),
        (None, None) => Ok(ConsumerOutput::Disk(TrackFiles::default())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::align::{estimate_first_sample_time, TrackTimeline};
    use crate::capture::clock::admitted_len;
    use crate::capture::level::SignalState;
    use crate::capture::manifest::ManifestTrack;
    use crate::capture::CaptureMode;

    #[test]
    fn final_cut_is_idempotent_and_records_no_pause() {
        let shared = EngineShared::new();
        shared.update_clock(|c, now| c.start(now));
        std::thread::sleep(Duration::from_millis(20));
        let end = shared.final_cut();
        assert!(end > 0);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(shared.final_cut(), end, "frozen after the cut");
        assert!(shared.is_paused());
        assert!(lock(&shared.events).is_empty(), "the end is not a pause");
    }

    #[test]
    fn shared_pause_resume_and_mark_work_without_the_engine() {
        let shared = EngineShared::new();
        assert_eq!(shared.pause(), None, "not started");
        shared.update_clock(|c, now| c.start(now));
        assert!(shared.pause().is_some());
        assert!(shared.resume());
        assert!(!shared.is_paused());
        assert!(!shared.resume(), "already running");
        shared.mark(None);
        let kinds: Vec<EventKind> = lock(&shared.events).iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            [EventKind::Pause, EventKind::Resume, EventKind::Marker]
        );
    }

    /// Fake capture thread: produces a 20 ms block of a constant level per track every
    /// 20 ms of real time, positioned like the real one.
    fn fake_spawner(
        request: TrackRequest,
        shared: Arc<EngineShared>,
        status: StatusCell,
        channels: TrackChannels,
    ) -> JoinHandle<()> {
        std::thread::spawn(move || {
            if request.source == "missing" {
                let mut s = lock(&status);
                s.phase = TrackPhase::Failed;
                s.last_error = Some("no existe".into());
                return;
            }
            lock(&status).phase = TrackPhase::Ready;
            let value = if request.track == TrackKind::Mic {
                0.25
            } else {
                0.5
            };
            let mut timeline = TrackTimeline::new();
            let mut seq = 0;
            let mut generation = u64::MAX;
            while !shared.stop.load(Ordering::SeqCst) && !channels.stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
                let g = shared.clock_generation.load(Ordering::SeqCst);
                let clock = shared.clock();
                if g != generation {
                    generation = g;
                    timeline.reset();
                }
                if !clock.is_started() || clock.is_paused() {
                    continue;
                }
                let t = estimate_first_sample_time(shared.now(), None, 960, SAMPLE_RATE);
                let placed = timeline.place(&clock, t, 960);
                let keep =
                    admitted_len(placed.position, 960 - placed.trim, clock.admission_limit());
                let mut buf = channels.pool.try_recv().unwrap_or_default();
                buf.clear();
                buf.resize(keep, value);
                let samples = channels
                    .viz_shared
                    .control
                    .needs(shared.now())
                    .samples()
                    .then(|| channels.viz_shared.pool.take())
                    .flatten()
                    .map(|mut v| {
                        v.clear();
                        v.resize(960, value);
                        v
                    });
                let _ = channels.viz.try_send(VizFrame {
                    track: request.track,
                    peak: value,
                    rms: value,
                    len: 960,
                    at: shared.now().as_secs_f64(),
                    samples,
                });
                if let Some(tx) = channels.blocks.as_ref() {
                    let _ = tx.try_send(AudioBlock {
                        track: request.track,
                        seq,
                        position: placed.position,
                        samples: buf,
                    });
                }
                seq += 1;
            }
            lock(&status).phase = TrackPhase::Stopped;
        })
    }

    fn wait_open(engine: &CaptureEngine) -> OpenState {
        for _ in 0..200 {
            let state = engine.open_state();
            if state != OpenState::Opening {
                return state;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        engine.open_state()
    }

    fn disk_session(dir: &std::path::Path) -> Sink {
        SessionManifest::new(
            "t",
            "2026-12-12 10:00:00",
            CaptureMode::MicAndSystem,
            vec![ManifestTrack {
                kind: TrackKind::Mic,
                source: "mic".into(),
                device_label: "Mic".into(),
            }],
        )
        .write(dir)
        .expect("manifest");
        Sink::Disk {
            dir: dir.to_path_buf(),
            db_path: None,
            session_id: "t".into(),
        }
    }

    fn requests() -> Vec<TrackRequest> {
        vec![
            TrackRequest {
                track: TrackKind::Mic,
                source: "mic".into(),
            },
            TrackRequest {
                track: TrackKind::System,
                source: "monitor".into(),
            },
        ]
    }

    #[test]
    fn two_tracks_are_written_to_parts_and_pause_excludes_audio() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = CaptureEngine::open_with(requests(), disk_session(dir.path()), fake_spawner);
        assert_eq!(wait_open(&engine), OpenState::Ready);
        engine.start();
        std::thread::sleep(Duration::from_millis(400));
        let cut = engine.pause().expect("paused");
        let frozen = engine.useful_secs();
        std::thread::sleep(Duration::from_millis(300));
        assert!((engine.useful_secs() - frozen).abs() < 1e-9, "timer frozen");
        assert!(engine.resume());
        std::thread::sleep(Duration::from_millis(300));
        let marker = engine.mark(Some("idea".into()));
        assert!(
            marker > 0.5 && marker < 0.9,
            "marker on useful time: {marker}"
        );
        let output = engine.finish();

        // ~0.7 s of useful audio, not ~1.0 s of wall time.
        let secs = crate::capture::samples_to_secs(output.useful_samples);
        assert!(secs > 0.55 && secs < 0.9, "useful {secs}");
        assert!(cut < output.useful_samples);
        let kinds: Vec<EventKind> = output.events.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![EventKind::Pause, EventKind::Resume, EventKind::Marker]
        );
        for (track, result) in output.tracks {
            let Ok(ConsumerOutput::Disk(files)) = result else {
                panic!("disk output expected for {track:?}");
            };
            assert_eq!(files.parts.len(), 1);
            assert!(files.samples <= output.useful_samples + 960);
            assert!(files.parts[0].path.exists());
        }
    }

    /// Polls the published snapshot until `check` passes (or about 2 s).
    fn wait_snapshot(
        engine: &CaptureEngine,
        needs: ViewNeeds,
        check: impl Fn(&VizSnapshot) -> bool,
    ) -> bool {
        for _ in 0..100 {
            engine.watch(needs);
            std::thread::sleep(Duration::from_millis(20));
            if engine.snapshot().is_some_and(|s| check(&s)) {
                return true;
            }
        }
        false
    }

    #[test]
    fn analysis_publishes_waveform_while_watched_and_clears_on_pause() {
        let engine = CaptureEngine::open_with(requests(), Sink::LevelsOnly, fake_spawner);
        assert_eq!(wait_open(&engine), OpenState::Ready);
        engine.start();
        let needs = ViewNeeds {
            waveform: true,
            spectrum: true,
        };
        assert!(wait_snapshot(&engine, needs, |s| {
            s.track(TrackKind::Mic)
                .is_some_and(|t| t.waveform.len() > 5)
                && s.track(TrackKind::System)
                    .is_some_and(|t| (t.peak_dbfs + 6.02).abs() < 0.1 && t.spectrum.len() == 32)
        }));
        engine.pause();
        assert!(wait_snapshot(&engine, needs, |s| s.paused
            && s.tracks.iter().all(|t| t.waveform.is_empty())));
        engine.resume();
        assert!(wait_snapshot(&engine, needs, |s| !s.paused));
    }

    #[test]
    fn unwatched_analysis_gets_no_samples() {
        let engine = CaptureEngine::open_with(requests(), Sink::LevelsOnly, fake_spawner);
        assert_eq!(wait_open(&engine), OpenState::Ready);
        engine.start();
        // Levels and state still flow without any view.
        assert!(wait_snapshot(&engine, ViewNeeds::NONE, |s| {
            s.track(TrackKind::Mic)
                .is_some_and(|t| t.state == SignalState::Signal && t.waveform.is_empty())
        }));
        assert_eq!(engine.viz.pool.available(), analysis::POOL_BUFFERS);
    }

    #[test]
    fn failed_track_blocks_until_dropped_or_retried() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut reqs = requests();
        reqs[1].source = "missing".into();
        let mut engine = CaptureEngine::open_with(reqs, disk_session(dir.path()), fake_spawner);
        assert_eq!(
            wait_open(&engine),
            OpenState::Blocked(vec![TrackKind::System])
        );
        engine.retry(TrackKind::System);
        assert_eq!(
            wait_open(&engine),
            OpenState::Blocked(vec![TrackKind::System])
        );
        engine.drop_track(TrackKind::System);
        assert_eq!(engine.open_state(), OpenState::Ready);
        assert_eq!(engine.track_kinds(), vec![TrackKind::Mic]);
        engine.start();
        std::thread::sleep(Duration::from_millis(100));
        let output = engine.finish();
        assert_eq!(output.tracks.len(), 1);
    }

    #[test]
    fn memory_sink_keeps_samples_and_levels_only_keeps_none() {
        let engine = CaptureEngine::open_with(
            requests(),
            Sink::Memory { max_samples: 4_800 },
            fake_spawner,
        );
        assert_eq!(wait_open(&engine), OpenState::Ready);
        engine.start();
        std::thread::sleep(Duration::from_millis(300));
        let output = engine.finish();
        for (track, result) in output.tracks {
            let Ok(ConsumerOutput::Memory(samples)) = result else {
                panic!("memory output expected");
            };
            assert!(!samples.is_empty() && samples.len() <= 4_800, "{track:?}");
        }

        let levels = CaptureEngine::open_with(requests(), Sink::LevelsOnly, fake_spawner);
        assert_eq!(wait_open(&levels), OpenState::Ready);
        drop(levels); // stops its threads without hanging
    }
}
