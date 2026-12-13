//! Live analysis of the capture tracks for the screen: waveform, spectrum, meters and the
//! textual state (spec §5). Runs on its own thread, never on the capture callback.
//!
//! ```text
//!  capture thread ──(lossy VizFrame: peak/RMS of the 48 kHz fragment
//!                    + a pooled copy of the samples while a view is watching)──►
//!  analysis thread ── LevelTracker (state), MeterBallistics (dBFS readout),
//!                     WaveformRing (20 ms max-abs), LiveSpectrum (16 kHz FFT)
//!                  ──► SnapshotSlot (only the latest snapshot) ──► UI (try_lock)
//! ```
//!
//! * Peak, RMS and clipping are measured on the original 48 kHz fragment by the capture
//!   thread, before any resampling, so saturation is real saturation.
//! * The screen says what it needs with [`VizControl::watch`] every frame it draws the
//!   tracks (snapshots then come at ~30 Hz, otherwise at 4 Hz). When nobody watched for [`WATCH_TIMEOUT`] (window minimized or hidden, other
//!   view) the capture threads stop copying samples and the waveform and FFT are skipped;
//!   only the cheap level summaries keep flowing. The files are written by another thread
//!   and never depend on any of this.
//! * While paused the meters are cleared and the snapshot says so.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::engine::{lock, EngineShared};
use super::level::{LevelTracker, MeterBallistics, RmsWindow, SignalState, WaveformRing};
use super::spectrum::LiveSpectrum;
use super::{TrackKind, VizFrame, BLOCK_SAMPLES};

/// A view that stopped calling [`VizControl::watch`] this long ago is considered gone.
pub const WATCH_TIMEOUT: Duration = Duration::from_millis(500);
/// Snapshot rate while a view is watching (~30 Hz).
pub const PUBLISH_EVERY: Duration = Duration::from_millis(33);
/// Snapshot rate when nobody watches (state and meters only).
pub const IDLE_PUBLISH_EVERY: Duration = Duration::from_millis(250);
/// Sample buffers lent to the capture threads.
pub const POOL_BUFFERS: usize = 64;

/// Live visualization of the recording card ("Onda / Espectro"), saved in the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveView {
    /// Amplitude over time (mirrored bars).
    #[default]
    Waveform,
    /// Frequency from left to right.
    Spectrum,
}

impl LiveView {
    pub const ALL: [LiveView; 2] = [LiveView::Waveform, LiveView::Spectrum];

    pub fn label(self) -> &'static str {
        match self {
            LiveView::Waveform => crate::tr!(es: "Onda", en: "Waveform"),
            LiveView::Spectrum => crate::tr!(es: "Espectro", en: "Spectrum"),
        }
    }

    /// What a row drawing this view needs; numbers only with reduced motion.
    pub fn needs(self, reduce_motion: bool) -> ViewNeeds {
        if reduce_motion {
            return ViewNeeds::NONE;
        }
        ViewNeeds {
            waveform: self == LiveView::Waveform,
            spectrum: self == LiveView::Spectrum,
        }
    }
}

/// What the screen draws, which decides what gets computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewNeeds {
    pub waveform: bool,
    pub spectrum: bool,
}

impl ViewNeeds {
    pub const NONE: ViewNeeds = ViewNeeds {
        waveform: false,
        spectrum: false,
    };

    /// Whether the capture threads must send samples (not just level summaries).
    pub fn samples(self) -> bool {
        self.waveform || self.spectrum
    }
}

/// Heartbeat of the views drawing the tracks (atomics only: read by the capture threads).
#[derive(Debug, Default)]
pub struct VizControl {
    /// Milliseconds (engine time) of the last watch, plus one; 0 = never.
    last_watch_ms: AtomicU64,
    waveform: AtomicBool,
    spectrum: AtomicBool,
}

impl VizControl {
    pub fn new() -> Self {
        Self::default()
    }

    /// A view drew the tracks at `now` (engine time) and needs `needs`.
    pub fn watch(&self, needs: ViewNeeds, now: Duration) {
        self.waveform.store(needs.waveform, Ordering::Relaxed);
        self.spectrum.store(needs.spectrum, Ordering::Relaxed);
        let ms = u64::try_from(now.as_millis()).unwrap_or(u64::MAX - 1);
        self.last_watch_ms.store(ms + 1, Ordering::Relaxed);
    }

    /// Whether a view watched within [`WATCH_TIMEOUT`] before `now`.
    pub fn is_watched(&self, now: Duration) -> bool {
        let last = self.last_watch_ms.load(Ordering::Relaxed);
        if last == 0 {
            return false;
        }
        let now_ms = u64::try_from(now.as_millis()).unwrap_or(u64::MAX);
        Duration::from_millis(now_ms.saturating_sub(last - 1)) <= WATCH_TIMEOUT
    }

    /// What is needed at `now`: nothing once the view stopped watching.
    pub fn needs(&self, now: Duration) -> ViewNeeds {
        if !self.is_watched(now) {
            return ViewNeeds::NONE;
        }
        ViewNeeds {
            waveform: self.waveform.load(Ordering::Relaxed),
            spectrum: self.spectrum.load(Ordering::Relaxed),
        }
    }
}

/// Sample buffers shared by the capture threads (take, never blocking) and the analysis
/// thread (gives them back), so the capture path does not allocate.
#[derive(Debug, Default)]
pub struct VizPool {
    free: Mutex<Vec<Vec<f32>>>,
}

impl VizPool {
    /// A pool with `buffers` preallocated buffers.
    pub fn new(buffers: usize) -> Self {
        let pool = Self::default();
        pool.refill(buffers);
        pool
    }

    /// A free buffer, or `None` when the pool is empty or busy (the frame then goes
    /// without samples: this channel is lossy by design).
    pub fn take(&self) -> Option<Vec<f32>> {
        self.free.try_lock().ok()?.pop()
    }

    /// Returns a buffer without blocking (dropped if the pool is busy; `refill` replaces
    /// it later).
    pub fn try_give(&self, buffer: Vec<f32>) {
        if let Ok(mut free) = self.free.try_lock() {
            free.push(buffer);
        }
    }

    /// Returns a buffer (analysis thread).
    pub fn give(&self, buffer: Vec<f32>) {
        lock(&self.free).push(buffer);
    }

    /// Tops the pool up to `buffers` free buffers.
    pub fn refill(&self, buffers: usize) {
        let mut free = lock(&self.free);
        while free.len() < buffers {
            free.push(Vec::with_capacity(BLOCK_SAMPLES * 4));
        }
    }

    pub fn available(&self) -> usize {
        lock(&self.free).len()
    }
}

/// What the screen shows for one track.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackViz {
    pub track: TrackKind,
    pub state: SignalState,
    /// RMS readout (dBFS, with meter ballistics).
    pub rms_dbfs: f32,
    /// Held peak readout (dBFS).
    pub peak_dbfs: f32,
    /// 20 ms block peaks (0..=1), oldest first; empty when not computed.
    pub waveform: Vec<f32>,
    /// Spectrum bars (0..=1), lowest band first; empty when not computed.
    pub spectrum: Vec<f32>,
}

impl TrackViz {
    fn empty(track: TrackKind) -> Self {
        Self {
            track,
            state: SignalState::Waiting,
            rms_dbfs: super::level::METER_FLOOR_DBFS,
            peak_dbfs: super::level::METER_FLOOR_DBFS,
            waveform: Vec::new(),
            spectrum: Vec::new(),
        }
    }
}

/// Everything the screen needs, published as a whole.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VizSnapshot {
    /// Increases with every publication.
    pub seq: u64,
    pub paused: bool,
    pub tracks: Vec<TrackViz>,
}

impl VizSnapshot {
    pub fn track(&self, track: TrackKind) -> Option<&TrackViz> {
        self.tracks.iter().find(|t| t.track == track)
    }
}

/// Holds only the latest snapshot. The writer swaps an `Arc` under a very short lock; the
/// UI reads with `try_lock` and keeps its previous snapshot on contention.
#[derive(Debug, Default)]
pub struct SnapshotSlot {
    latest: Mutex<Arc<VizSnapshot>>,
}

impl SnapshotSlot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn publish(&self, snapshot: VizSnapshot) {
        let snapshot = Arc::new(snapshot);
        *lock(&self.latest) = snapshot;
    }

    /// The latest snapshot, or `None` if the writer holds the lock right now.
    pub fn try_latest(&self) -> Option<Arc<VizSnapshot>> {
        self.latest.try_lock().ok().map(|s| s.clone())
    }
}

/// Analysis state of one track.
pub struct TrackAnalyzer {
    track: TrackKind,
    levels: LevelTracker,
    rms: RmsWindow,
    meter: MeterBallistics,
    waveform: WaveformRing,
    spectrum: LiveSpectrum,
    last_at: Option<f64>,
    needs: ViewNeeds,
    /// FFTs run since creation (diagnostics and tests).
    transforms: u64,
}

impl TrackAnalyzer {
    pub fn new(track: TrackKind) -> Self {
        Self {
            track,
            levels: LevelTracker::new(),
            rms: RmsWindow::new(),
            meter: MeterBallistics::new(),
            waveform: WaveformRing::new(),
            spectrum: LiveSpectrum::new(),
            last_at: None,
            needs: ViewNeeds::NONE,
            transforms: 0,
        }
    }

    pub fn track(&self) -> TrackKind {
        self.track
    }

    /// Applies what the view needs now: what is no longer drawn is dropped, so it starts
    /// fresh when shown again.
    pub fn set_needs(&mut self, needs: ViewNeeds) {
        if !needs.waveform && self.needs.waveform {
            self.waveform.clear();
        }
        if !needs.spectrum && self.needs.spectrum {
            self.spectrum.reset();
        }
        self.needs = needs;
    }

    /// Adds one fragment: levels always, waveform and spectrum only when needed and the
    /// samples came along.
    pub fn push(&mut self, frame: &VizFrame) {
        let dt = self
            .last_at
            .map(|last| (frame.at - last).max(0.0) as f32)
            .unwrap_or(0.0);
        self.last_at = Some(frame.at);
        self.levels.push(frame.peak, frame.rms, frame.at);
        let rms = self.rms.push(frame.rms, frame.len);
        self.meter.update(rms, frame.peak, dt);
        if let Some(samples) = frame.samples.as_deref() {
            if self.needs.waveform {
                self.waveform.push(samples);
            }
            if self.needs.spectrum {
                self.transforms += self.spectrum.push(samples) as u64;
            }
        }
    }

    /// Forgets everything (pause clears the meters).
    pub fn clear(&mut self) {
        self.levels.clear();
        self.rms.clear();
        self.meter.clear();
        self.waveform.clear();
        self.spectrum.reset();
        self.last_at = None;
    }

    pub fn transforms(&self) -> u64 {
        self.transforms
    }

    /// What the screen shows at `now` (engine seconds).
    pub fn view(&self, now: f64) -> TrackViz {
        TrackViz {
            track: self.track,
            state: self.levels.state(now),
            rms_dbfs: self.meter.rms_dbfs(),
            peak_dbfs: self.meter.peak_dbfs(),
            waveform: if self.needs.waveform {
                self.waveform.values().collect()
            } else {
                Vec::new()
            },
            spectrum: if self.needs.spectrum {
                self.spectrum.bars().to_vec()
            } else {
                Vec::new()
            },
        }
    }
}

/// All the track analyzers plus pause handling; the thread loop drives it.
pub struct Analyzer {
    tracks: Vec<TrackAnalyzer>,
    paused: bool,
    seq: u64,
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        Self {
            tracks: TrackKind::ALL
                .iter()
                .map(|t| TrackAnalyzer::new(*t))
                .collect(),
            paused: false,
            seq: 0,
        }
    }

    pub fn set_needs(&mut self, needs: ViewNeeds) {
        for t in &mut self.tracks {
            t.set_needs(needs);
        }
    }

    /// Entering a pause clears every meter; frames are ignored while paused.
    pub fn set_paused(&mut self, paused: bool) {
        if paused && !self.paused {
            for t in &mut self.tracks {
                t.clear();
            }
        }
        self.paused = paused;
    }

    pub fn push(&mut self, frame: &VizFrame) {
        if self.paused {
            return;
        }
        if let Some(t) = self.tracks.iter_mut().find(|t| t.track == frame.track) {
            t.push(frame);
        }
    }

    pub fn transforms(&self, track: TrackKind) -> u64 {
        self.tracks
            .iter()
            .find(|t| t.track == track)
            .map_or(0, TrackAnalyzer::transforms)
    }

    /// Snapshot at `now` (engine seconds).
    pub fn snapshot(&mut self, now: f64) -> VizSnapshot {
        self.seq += 1;
        VizSnapshot {
            seq: self.seq,
            paused: self.paused,
            tracks: if self.paused {
                self.tracks
                    .iter()
                    .map(|t| TrackViz::empty(t.track))
                    .collect()
            } else {
                self.tracks.iter().map(|t| t.view(now)).collect()
            },
        }
    }
}

/// Everything the analysis thread shares with the engine and the UI.
#[derive(Debug)]
pub struct VizShared {
    pub control: VizControl,
    pub pool: VizPool,
    pub slot: SnapshotSlot,
}

impl Default for VizShared {
    fn default() -> Self {
        Self::new()
    }
}

impl VizShared {
    pub fn new() -> Self {
        Self {
            control: VizControl::new(),
            pool: VizPool::new(POOL_BUFFERS),
            slot: SnapshotSlot::new(),
        }
    }
}

/// Analysis thread body: consumes level frames until the engine stops.
pub fn run_analysis(rx: Receiver<VizFrame>, shared: Arc<EngineShared>, viz: Arc<VizShared>) {
    let mut analyzer = Analyzer::new();
    let mut last_publish: Option<Duration> = None;
    while !shared.stop.load(Ordering::Relaxed) {
        let first = match rx.recv_timeout(PUBLISH_EVERY) {
            Ok(frame) => Some(frame),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let now = shared.now();
        let needs = viz.control.needs(now);
        analyzer.set_needs(needs);
        analyzer.set_paused(shared.is_paused());
        for mut frame in first.into_iter().chain(rx.try_iter()) {
            analyzer.push(&frame);
            if let Some(buffer) = frame.samples.take() {
                viz.pool.give(buffer);
            }
        }
        viz.pool.refill(POOL_BUFFERS);
        let every = if viz.control.is_watched(now) {
            PUBLISH_EVERY
        } else {
            IDLE_PUBLISH_EVERY
        };
        if last_publish.is_none_or(|last| now.saturating_sub(last) >= every) {
            viz.slot.publish(analyzer.snapshot(now.as_secs_f64()));
            last_publish = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::level::WAVE_BLOCK_SAMPLES;

    fn frame(track: TrackKind, samples: Option<Vec<f32>>, at: f64) -> VizFrame {
        let (peak, rms) = samples
            .as_deref()
            .map(crate::capture::level::peak_and_rms)
            .unwrap_or((0.3, 0.1));
        VizFrame {
            track,
            peak,
            rms,
            len: samples.as_ref().map_or(960, Vec::len),
            at,
            samples,
        }
    }

    fn sine_block(index: usize) -> Vec<f32> {
        (0..WAVE_BLOCK_SAMPLES)
            .map(|i| {
                let n = index * WAVE_BLOCK_SAMPLES + i;
                0.5 * (std::f32::consts::TAU * 1_000.0 * n as f32 / 48_000.0).sin()
            })
            .collect()
    }

    const ALL: ViewNeeds = ViewNeeds {
        waveform: true,
        spectrum: true,
    };

    #[test]
    fn watch_expires_after_the_timeout() {
        let control = VizControl::new();
        assert_eq!(control.needs(Duration::ZERO), ViewNeeds::NONE);
        control.watch(ALL, Duration::from_secs(10));
        assert_eq!(control.needs(Duration::from_secs(10)), ALL);
        assert_eq!(control.needs(Duration::from_millis(10_400)), ALL);
        assert_eq!(
            control.needs(Duration::from_millis(10_600)),
            ViewNeeds::NONE
        );
        assert!(!control.is_watched(Duration::from_millis(10_600)));
        // A view drawing only numbers is watching but needs no samples.
        control.watch(ViewNeeds::NONE, Duration::from_secs(11));
        assert!(control.is_watched(Duration::from_secs(11)));
        assert!(!control.needs(Duration::from_secs(11)).samples());
        // Watching at time zero still counts.
        let control = VizControl::new();
        control.watch(ALL, Duration::ZERO);
        assert_eq!(control.needs(Duration::from_millis(100)), ALL);
    }

    #[test]
    fn pool_lends_and_takes_back_buffers_without_blocking() {
        let pool = VizPool::new(2);
        let a = pool.take().expect("first");
        let b = pool.take().expect("second");
        assert!(pool.take().is_none(), "empty pool lends nothing");
        assert!(a.capacity() >= BLOCK_SAMPLES);
        {
            // While the pool is busy, take and try_give never wait.
            let _guard = lock(&pool.free);
            assert!(pool.take().is_none());
            pool.try_give(b);
        }
        pool.give(a);
        assert_eq!(pool.available(), 1, "the busy try_give dropped its buffer");
        pool.refill(2);
        assert_eq!(pool.available(), 2);
    }

    #[test]
    fn slot_keeps_only_the_latest_snapshot() {
        let slot = SnapshotSlot::new();
        assert_eq!(slot.try_latest().expect("free").seq, 0);
        for seq in 1..=5 {
            slot.publish(VizSnapshot {
                seq,
                ..VizSnapshot::default()
            });
        }
        assert_eq!(slot.try_latest().expect("free").seq, 5);
        let _guard = lock(&slot.latest);
        assert!(
            slot.try_latest().is_none(),
            "reader never waits for the writer"
        );
    }

    #[test]
    fn analyzer_builds_waveform_and_spectrum_when_watched() {
        let mut a = Analyzer::new();
        a.set_needs(ALL);
        for i in 0..50 {
            a.push(&frame(TrackKind::Mic, Some(sine_block(i)), i as f64 * 0.02));
        }
        let snap = a.snapshot(1.0);
        let mic = snap.track(TrackKind::Mic).expect("mic");
        assert_eq!(mic.waveform.len(), 50);
        assert!(mic.waveform.iter().all(|v| (v - 0.5).abs() < 0.01));
        assert_eq!(mic.spectrum.len(), crate::capture::spectrum::BANDS);
        let strongest = mic
            .spectrum
            .iter()
            .enumerate()
            .fold((0, 0.0f32), |b, (i, v)| if *v > b.1 { (i, *v) } else { b })
            .0;
        assert_eq!(strongest, 17);
        assert!((mic.peak_dbfs + 6.02).abs() < 0.05);
        assert!((mic.rms_dbfs + 9.03).abs() < 0.05);
        assert_eq!(mic.state, SignalState::Signal);
        assert!(a.transforms(TrackKind::Mic) > 0);
        let system = snap.track(TrackKind::System).expect("system");
        assert_eq!(system.state, SignalState::Waiting);
        assert!(system.waveform.is_empty());
    }

    #[test]
    fn no_fft_or_waveform_while_nobody_watches() {
        let mut a = Analyzer::new();
        a.set_needs(ViewNeeds::NONE);
        for i in 0..50 {
            a.push(&frame(TrackKind::Mic, Some(sine_block(i)), i as f64 * 0.02));
        }
        assert_eq!(a.transforms(TrackKind::Mic), 0);
        let snap = a.snapshot(1.0);
        let mic = snap.track(TrackKind::Mic).expect("mic");
        assert!(mic.waveform.is_empty() && mic.spectrum.is_empty());
        // Levels and state keep working without samples.
        assert_eq!(mic.state, SignalState::Signal);
        assert!(mic.rms_dbfs > -10.0);
    }

    #[test]
    fn waveform_only_view_skips_the_fft() {
        let mut a = Analyzer::new();
        a.set_needs(ViewNeeds {
            waveform: true,
            spectrum: false,
        });
        for i in 0..20 {
            a.push(&frame(
                TrackKind::System,
                Some(sine_block(i)),
                i as f64 * 0.02,
            ));
        }
        assert_eq!(a.transforms(TrackKind::System), 0);
        let snap = a.snapshot(1.0);
        assert_eq!(
            snap.track(TrackKind::System)
                .expect("system")
                .waveform
                .len(),
            20
        );
    }

    #[test]
    fn hiding_the_view_drops_stale_bars() {
        let mut a = Analyzer::new();
        a.set_needs(ALL);
        for i in 0..20 {
            a.push(&frame(TrackKind::Mic, Some(sine_block(i)), i as f64 * 0.02));
        }
        a.set_needs(ViewNeeds::NONE);
        a.set_needs(ALL);
        let snap = a.snapshot(1.0);
        let mic = snap.track(TrackKind::Mic).expect("mic");
        assert!(mic.waveform.is_empty());
        assert!(mic.spectrum.iter().all(|b| *b == 0.0));
    }

    #[test]
    fn pause_clears_the_meters_and_ignores_frames() {
        let mut a = Analyzer::new();
        a.set_needs(ALL);
        for i in 0..20 {
            a.push(&frame(TrackKind::Mic, Some(sine_block(i)), i as f64 * 0.02));
        }
        a.set_paused(true);
        a.push(&frame(TrackKind::Mic, Some(sine_block(21)), 0.5));
        let snap = a.snapshot(0.6);
        assert!(snap.paused);
        let mic = snap.track(TrackKind::Mic).expect("mic");
        assert!(mic.waveform.is_empty() && mic.spectrum.is_empty());
        assert_eq!(mic.rms_dbfs, crate::capture::level::METER_FLOOR_DBFS);
        a.set_paused(false);
        let snap = a.snapshot(0.7);
        let mic = snap.track(TrackKind::Mic).expect("mic");
        assert!(!snap.paused);
        assert_eq!(
            mic.state,
            SignalState::Waiting,
            "starts fresh after resuming"
        );
        assert!(mic.waveform.is_empty());
    }

    #[test]
    fn live_view_needs_only_what_it_draws() {
        assert_eq!(LiveView::default(), LiveView::Waveform);
        assert!(LiveView::Waveform.needs(false).waveform);
        assert!(!LiveView::Waveform.needs(false).spectrum);
        assert!(LiveView::Spectrum.needs(false).spectrum);
        assert_eq!(LiveView::Spectrum.needs(true), ViewNeeds::NONE);
        assert_eq!(LiveView::Spectrum.label(), "Espectro");
        #[derive(serde::Serialize, serde::Deserialize)]
        struct Wrapper {
            view: LiveView,
        }
        let text = toml::to_string(&Wrapper {
            view: LiveView::Spectrum,
        })
        .expect("serialize");
        assert!(text.contains("spectrum"));
    }

    #[test]
    fn snapshots_count_up() {
        let mut a = Analyzer::new();
        let first = a.snapshot(0.0).seq;
        assert_eq!(a.snapshot(0.1).seq, first + 1);
    }
}
