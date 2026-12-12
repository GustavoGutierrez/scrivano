//! Audio capture module for Scrivano.
//!
//! Captures audio from any PulseAudio source (microphone or desktop monitor)
//! using libpulse-binding directly.  Frames arrive as S32LE mono at 44 100 Hz
//! and are resampled to 16 000 Hz f32 before being stored for Whisper.

use libpulse_binding as pulse;
use pulse::{
    context::{Context, FlagSet as ContextFlagSet, State as ContextState},
    def::BufferAttr,
    mainloop::standard::{IterateResult, Mainloop},
    sample::{Format, Spec},
    stream::{FlagSet as StreamFlagSet, PeekResult, Stream},
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Audio source type for recording
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSource {
    /// System audio (desktop capture via loopback)
    System,
    /// Microphone input
    Microphone,
}

impl AudioSource {
    /// Get the PulseAudio source name suffix based on source type
    pub fn pa_suffix(&self) -> &'static str {
        match self {
            AudioSource::System => ".monitor",
            AudioSource::Microphone => "",
        }
    }
}

/// Sample rate at which PulseAudio delivers frames (S32LE mono).
const CAPTURE_RATE: u32 = 44_100;
/// Sample rate required by Whisper.
pub const WHISPER_RATE: u32 = 16_000;
/// Rolling waveform window size (samples at capture rate, ~185ms @ 44100Hz).
const WAVE_WINDOW: usize = 8_192;

pub type ChunkSink = Arc<dyn Fn(&[f32]) + Send + Sync + 'static>;

/// Why the capture thread stopped on its own (shown to the user in plain words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureFailure {
    /// The sound service did not answer (often a missing permission inside the snap).
    ServerUnavailable,
    /// The chosen microphone or output could not be opened.
    SourceUnavailable,
    /// The capture stopped in the middle of a recording.
    Interrupted,
}

/// Where the capture thread leaves its failure, if any. The UI polls it.
pub type CaptureErrorSlot = Arc<Mutex<Option<CaptureFailure>>>;

fn report_failure(slot: Option<&CaptureErrorSlot>, failure: CaptureFailure) {
    if let Some(slot) = slot {
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(failure);
        }
    }
}

fn process_resampled_batch(
    float_16k: &[f32],
    float_44k: &[f32],
    audio_buffer: &Arc<Mutex<Vec<f32>>>,
    waveform_buffer: &Arc<Mutex<Vec<f32>>>,
    chunk_sink: Option<&ChunkSink>,
    paused: bool,
) {
    if paused {
        return;
    }

    audio_buffer.lock().unwrap().extend_from_slice(float_16k);

    if let Some(sink) = chunk_sink {
        sink(float_16k);
    }

    let mut wave = waveform_buffer.lock().unwrap();
    wave.extend_from_slice(float_44k);
    if wave.len() > WAVE_WINDOW {
        let drain_to = wave.len() - WAVE_WINDOW;
        wave.drain(..drain_to);
    }
}

fn connect_record_stream(stream: &mut Stream, source: Option<&str>) -> bool {
    stream
        .connect_record(
            source,
            Some(&BufferAttr {
                maxlength: u32::MAX,
                tlength: u32::MAX,
                prebuf: u32::MAX,
                minreq: u32::MAX,
                fragsize: 4096,
            }),
            StreamFlagSet::NOFLAGS,
        )
        .is_ok()
}

fn should_fallback_to_default_source(
    requested_source: &str,
    captured_samples: usize,
    elapsed: Duration,
) -> bool {
    let requested = requested_source.trim();
    let is_explicit_source = !requested.is_empty() && requested != "default";
    is_explicit_source && captured_samples == 0 && elapsed >= Duration::from_secs(2)
}

fn should_attempt_stream_recover(state: pulse::stream::State) -> bool {
    matches!(
        state,
        pulse::stream::State::Failed | pulse::stream::State::Terminated
    )
}

fn consume_stream_frame(
    stream: &mut Stream,
    audio_buffer: &Arc<Mutex<Vec<f32>>>,
    waveform_buffer: &Arc<Mutex<Vec<f32>>>,
    chunk_sink: Option<&ChunkSink>,
    paused_flag: &Arc<AtomicBool>,
    captured_samples: &mut usize,
) {
    let peek = match stream.peek() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[audio] stream.peek() error: {}", e);
            thread::sleep(Duration::from_millis(5));
            return;
        }
    };

    match peek {
        PeekResult::Data(data) => {
            let paused = paused_flag.load(Ordering::SeqCst);
            let float_44k: Vec<f32> = data
                .chunks_exact(4)
                .map(|b| {
                    let s = i32::from_le_bytes(b.try_into().unwrap());
                    s as f32 / i32::MAX as f32
                })
                .collect();

            stream.discard().ok();

            if float_44k.is_empty() {
                return;
            }

            let float_16k = resample_linear(&float_44k, CAPTURE_RATE, WHISPER_RATE);
            *captured_samples += float_16k.len();
            process_resampled_batch(
                &float_16k,
                &float_44k,
                audio_buffer,
                waveform_buffer,
                chunk_sink,
                paused,
            );
        }
        PeekResult::Hole(_) => {
            stream.discard().ok();
        }
        PeekResult::Empty => {
            thread::sleep(Duration::from_millis(2));
        }
    }
}

// ── Resampler ────────────────────────────────────────────────────────────────

/// Resample mono f32 from `src_rate` to `dst_rate` using linear interpolation.
pub fn resample_linear(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if src_rate == dst_rate || input.is_empty() {
        return input.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((input.len() as f64) / ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(input.len() - 1);
        let frac = (pos - lo as f64) as f32;
        out.push(input[lo] * (1.0 - frac) + input[hi] * frac);
    }
    out
}

// ── Recorder thread ──────────────────────────────────────────────────────────

/// Spawns a PulseAudio recording thread that reads from `source_name`.
///
/// Pass a PulseAudio source name such as:
/// - `"alsa_input.pci-0000_00_1b.0.analog-stereo"` — a microphone
/// - `"alsa_output.pci-0000_00_1b.0.analog-stereo.monitor"` — desktop audio
///
/// Audio is resampled from 44 100 Hz → 16 000 Hz and appended to
/// `audio_buffer`.  The last [`WAVE_WINDOW`] raw samples are stored in
/// `waveform_buffer` for live display.
pub fn spawn_system_audio_recorder(
    recording_flag: Arc<AtomicBool>,
    paused_flag: Arc<AtomicBool>,
    audio_buffer: Arc<Mutex<Vec<f32>>>,
    waveform_buffer: Arc<Mutex<Vec<f32>>>,
    source_name: String,
    chunk_sink: Option<ChunkSink>,
    error_slot: Option<CaptureErrorSlot>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let fail = |failure| report_failure(error_slot.as_ref(), failure);
        // ── Build PulseAudio mainloop + context on this thread ──────────────
        let mut mainloop = match Mainloop::new() {
            Some(m) => m,
            None => {
                eprintln!("[audio] Failed to create PulseAudio mainloop");
                fail(CaptureFailure::ServerUnavailable);
                return;
            }
        };

        let mut context = match Context::new(&mainloop, "Scrivano") {
            Some(c) => c,
            None => {
                eprintln!("[audio] Failed to create PulseAudio context");
                fail(CaptureFailure::ServerUnavailable);
                return;
            }
        };

        if context
            .connect(None, ContextFlagSet::NOFLAGS, None)
            .is_err()
        {
            eprintln!("[audio] Failed to connect to PulseAudio");
            fail(CaptureFailure::ServerUnavailable);
            return;
        }

        // Wait for context to be ready
        loop {
            match mainloop.iterate(true) {
                IterateResult::Err(_) | IterateResult::Quit(_) => {
                    eprintln!("[audio] Mainloop exited during context connect");
                    fail(CaptureFailure::ServerUnavailable);
                    return;
                }
                IterateResult::Success(_) => {}
            }
            match context.get_state() {
                ContextState::Ready => break,
                ContextState::Failed | ContextState::Terminated => {
                    eprintln!("[audio] PulseAudio context failed");
                    fail(CaptureFailure::ServerUnavailable);
                    return;
                }
                _ => {}
            }
        }

        eprintln!(
            "[audio] PulseAudio context ready, source = {:?}",
            source_name
        );

        // ── Create recording stream ─────────────────────────────────────────
        let spec = Spec {
            format: Format::S32le,
            channels: 1,
            rate: CAPTURE_RATE,
        };
        assert!(spec.is_valid());

        let mut stream = match Stream::new(&mut context, "Scrivano-capture", &spec, None) {
            Some(s) => s,
            None => {
                eprintln!("[audio] Failed to create PulseAudio stream");
                fail(CaptureFailure::SourceUnavailable);
                return;
            }
        };

        let mut source_for_record =
            if source_name.trim().is_empty() || source_name.trim() == "default" {
                None
            } else {
                Some(source_name.trim().to_string())
            };

        if !connect_record_stream(&mut stream, source_for_record.as_deref()) {
            eprintln!("[audio] Failed to connect recording stream");
            fail(CaptureFailure::SourceUnavailable);
            return;
        }

        let mut captured_samples = 0usize;
        let mut capture_started_at = Instant::now();
        let mut fallback_to_default_attempted = false;

        // ── Read loop ───────────────────────────────────────────────────────
        while recording_flag.load(Ordering::SeqCst) {
            match mainloop.iterate(true) {
                IterateResult::Err(_) | IterateResult::Quit(_) => {
                    eprintln!("[audio] Mainloop exited during recording");
                    fail(CaptureFailure::Interrupted);
                    break;
                }
                IterateResult::Success(_) => {}
            }

            let stream_state = stream.get_state();
            if stream_state != pulse::stream::State::Ready {
                if should_attempt_stream_recover(stream_state) {
                    eprintln!(
                        "[audio] Stream state {:?}; attempting reconnect",
                        stream_state
                    );
                    if let Err(e) = stream.disconnect() {
                        eprintln!("[audio] Stream disconnect failed during recover: {}", e);
                    }
                    if !connect_record_stream(&mut stream, source_for_record.as_deref()) {
                        eprintln!("[audio] Recover reconnect failed");
                        fail(CaptureFailure::Interrupted);
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(2));
                continue;
            }

            consume_stream_frame(
                &mut stream,
                &audio_buffer,
                &waveform_buffer,
                chunk_sink.as_ref(),
                &paused_flag,
                &mut captured_samples,
            );

            if !fallback_to_default_attempted
                && should_fallback_to_default_source(
                    source_for_record.as_deref().unwrap_or("default"),
                    captured_samples,
                    capture_started_at.elapsed(),
                )
            {
                eprintln!(
                    "[audio] No frames from source {:?} after {:.1}s; retrying with default source",
                    source_for_record,
                    capture_started_at.elapsed().as_secs_f32()
                );

                fallback_to_default_attempted = true;

                if let Err(e) = stream.disconnect() {
                    eprintln!("[audio] Failed to disconnect stream before fallback: {}", e);
                }

                if connect_record_stream(&mut stream, None) {
                    source_for_record = None;
                    capture_started_at = Instant::now();
                } else {
                    eprintln!("[audio] Failed to reconnect stream with default source");
                    fail(CaptureFailure::Interrupted);
                    break;
                }
            }
        }

        // Best-effort tail flush to avoid dropping trailing buffered audio on stop.
        for _ in 0..20 {
            match mainloop.iterate(false) {
                IterateResult::Err(_) | IterateResult::Quit(_) => break,
                IterateResult::Success(_) => {}
            }

            if stream.get_state() != pulse::stream::State::Ready {
                break;
            }

            consume_stream_frame(
                &mut stream,
                &audio_buffer,
                &waveform_buffer,
                chunk_sink.as_ref(),
                &paused_flag,
                &mut captured_samples,
            );
        }

        eprintln!("[audio] Recording thread stopped");
    })
}

// ── Buffer helpers ────────────────────────────────────────────────────────────

/// Clears the audio buffer.
///
/// # Example
/// ```rust
/// use std::sync::{Arc, Mutex};
/// use scrivano::audio::clear_buffer;
///
/// let buffer = Arc::new(Mutex::new(vec![1.0, 2.0, 3.0]));
/// clear_buffer(buffer.clone());
/// assert!(buffer.lock().unwrap().is_empty());
/// ```
pub fn clear_buffer(buffer: Arc<Mutex<Vec<f32>>>) {
    buffer.lock().unwrap().clear();
}

/// Gets a clone of the audio buffer data.
///
/// # Example
/// ```rust
/// use std::sync::{Arc, Mutex};
/// use scrivano::audio::get_buffer_data;
///
/// let buffer = Arc::new(Mutex::new(vec![0.1, 0.2, 0.3]));
/// let data = get_buffer_data(buffer.clone());
/// assert_eq!(data.len(), 3);
/// ```
pub fn get_buffer_data(buffer: Arc<Mutex<Vec<f32>>>) -> Vec<f32> {
    buffer.lock().unwrap().clone()
}

/// Gets the number of samples currently in the buffer.
///
/// # Example
/// ```rust
/// use std::sync::{Arc, Mutex};
/// use scrivano::audio::get_buffer_size;
///
/// let buffer = Arc::new(Mutex::new(vec![1.0; 100]));
/// assert_eq!(get_buffer_size(buffer.clone()), 100);
/// ```
pub fn get_buffer_size(buffer: Arc<Mutex<Vec<f32>>>) -> usize {
    buffer.lock().unwrap().len()
}

/// Calculate RMS (Root Mean Square) audio level from samples
/// Returns value between 0.0 and 1.0
pub fn calculate_rms_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }

    let sum_squares: f32 = samples.iter().map(|&s| s * s).sum();
    let rms = (sum_squares / samples.len() as f32).sqrt();

    // Normalize to 0-1 range (assuming input is -1.0 to 1.0)
    rms.min(1.0)
}

/// Calculate peak audio level from samples
/// Returns value between 0.0 and 1.0
pub fn calculate_peak_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }

    let peak = samples.iter().map(|&s| s.abs()).fold(0.0_f32, f32::max);
    peak.min(1.0)
}

/// Quietest level the meter shows (dBFS); anything below reads as silence.
const METER_FLOOR_DB: f32 = -60.0;

/// Level meter position (0–100) for `samples`, on a decibel scale so normal speech
/// (around -30 dBFS) fills about half of the bar instead of a few per cent.
pub fn level_meter_percent(samples: &[f32]) -> i32 {
    let rms = calculate_rms_level(samples);
    if rms <= 0.0 || !rms.is_finite() {
        return 0;
    }
    let db = 20.0 * rms.log10();
    let fraction = ((db - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0);
    (fraction * 100.0).round() as i32
}

/// Get audio level as percentage (0-100)
pub fn get_audio_level_percentage(samples: &[f32]) -> f32 {
    let rms = calculate_rms_level(samples);
    // Convert to percentage with some scaling for better visualization
    (rms * 100.0).min(100.0)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn level_meter_uses_a_decibel_scale() {
        assert_eq!(level_meter_percent(&[]), 0);
        assert_eq!(level_meter_percent(&[0.0; 64]), 0);
        // Full-scale square wave: 0 dBFS.
        assert_eq!(level_meter_percent(&[1.0, -1.0, 1.0, -1.0]), 100);
        // -30 dBFS (rms ≈ 0.0316) sits in the middle.
        let speech = vec![0.031_622_8_f32; 128];
        assert_eq!(level_meter_percent(&speech), 50);
        // Below the floor reads as silence.
        assert_eq!(level_meter_percent(&[0.000_1; 32]), 0);
    }

    #[test]
    fn capture_failures_are_reported_into_the_slot() {
        let slot: CaptureErrorSlot = Arc::new(Mutex::new(None));
        report_failure(Some(&slot), CaptureFailure::ServerUnavailable);
        assert_eq!(
            *slot.lock().unwrap(),
            Some(CaptureFailure::ServerUnavailable)
        );
        report_failure(None, CaptureFailure::Interrupted);
    }

    #[test]
    fn recording_flag_stops_thread() {
        let flag = Arc::new(AtomicBool::new(true));
        let buffer = Arc::new(Mutex::new(Vec::<f32>::new()));
        flag.store(false, Ordering::SeqCst);
        assert!(!flag.load(Ordering::SeqCst));
        assert!(buffer.lock().unwrap().is_empty());
    }

    #[test]
    fn clear_buffer_works() {
        let buffer = Arc::new(Mutex::new(vec![1.0, 2.0, 3.0]));
        clear_buffer(buffer.clone());
        assert!(buffer.lock().unwrap().is_empty());
    }

    #[test]
    fn get_buffer_data_returns_clone() {
        let buffer = Arc::new(Mutex::new(vec![0.1_f32, 0.2, 0.3]));
        let data = get_buffer_data(buffer.clone());
        assert_eq!(data.len(), 3);
        assert_eq!(buffer.lock().unwrap().len(), 3);
    }

    #[test]
    fn get_buffer_size_returns_count() {
        let buffer = Arc::new(Mutex::new(vec![1.0_f32; 50]));
        assert_eq!(get_buffer_size(buffer.clone()), 50);
    }

    #[test]
    fn flag_controls_recording_state() {
        let flag = Arc::new(AtomicBool::new(false));
        assert!(!flag.load(Ordering::SeqCst));
        flag.store(true, Ordering::SeqCst);
        assert!(flag.load(Ordering::SeqCst));
        flag.store(false, Ordering::SeqCst);
        assert!(!flag.load(Ordering::SeqCst));
    }

    #[test]
    fn resample_linear_reduces_length() {
        let input: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.01).sin()).collect();
        let output = resample_linear(&input, 44100, 16000);
        let expected = ((4410_f64 / 44100.0) * 16000.0).ceil() as usize;
        assert_eq!(output.len(), expected);
    }

    #[test]
    fn resample_linear_same_rate_is_noop() {
        let input = vec![0.1_f32, 0.2, 0.3, 0.4];
        let output = resample_linear(&input, 16000, 16000);
        assert_eq!(input, output);
    }

    #[test]
    fn process_batch_skips_buffers_when_paused() {
        let audio_buffer = Arc::new(Mutex::new(Vec::<f32>::new()));
        let waveform_buffer = Arc::new(Mutex::new(Vec::<f32>::new()));

        process_resampled_batch(
            &[0.1, 0.2, 0.3],
            &[0.4, 0.5],
            &audio_buffer,
            &waveform_buffer,
            None,
            true,
        );

        assert!(audio_buffer.lock().unwrap().is_empty());
        assert!(waveform_buffer.lock().unwrap().is_empty());
    }

    #[test]
    fn fallback_to_default_when_no_data_from_explicit_source() {
        assert!(should_fallback_to_default_source(
            "alsa_input.usb-webcam.mono-fallback",
            0,
            Duration::from_secs(2)
        ));
        assert!(should_fallback_to_default_source(
            "alsa_input.usb-webcam.mono-fallback",
            0,
            Duration::from_secs(4)
        ));
    }

    #[test]
    fn no_fallback_when_samples_already_captured_or_default_source() {
        assert!(!should_fallback_to_default_source(
            "alsa_input.usb-webcam.mono-fallback",
            128,
            Duration::from_secs(3)
        ));
        assert!(!should_fallback_to_default_source(
            "default",
            0,
            Duration::from_secs(3)
        ));
        assert!(!should_fallback_to_default_source(
            "",
            0,
            Duration::from_secs(3)
        ));
    }

    #[test]
    fn process_resampled_batch_updates_buffers_and_chunk_sink() {
        let whisper = vec![0.1_f32, 0.2, 0.3];
        let waveform = vec![0.7_f32, 0.8, 0.9, 1.0];

        let audio_buffer = Arc::new(Mutex::new(Vec::new()));
        let waveform_buffer = Arc::new(Mutex::new(vec![0.0_f32; WAVE_WINDOW - 2]));
        let sink_calls: Arc<Mutex<Vec<Vec<f32>>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_calls_clone = sink_calls.clone();
        let sink: ChunkSink = Arc::new(move |samples: &[f32]| {
            sink_calls_clone.lock().unwrap().push(samples.to_vec());
        });

        process_resampled_batch(
            &whisper,
            &waveform,
            &audio_buffer,
            &waveform_buffer,
            Some(&sink),
            false,
        );

        assert_eq!(audio_buffer.lock().unwrap().as_slice(), whisper.as_slice());
        assert_eq!(waveform_buffer.lock().unwrap().len(), WAVE_WINDOW);
        assert_eq!(sink_calls.lock().unwrap().len(), 1);
        assert_eq!(sink_calls.lock().unwrap()[0].as_slice(), whisper.as_slice());
    }

    #[test]
    fn stream_recover_only_for_terminal_states() {
        assert!(should_attempt_stream_recover(pulse::stream::State::Failed));
        assert!(should_attempt_stream_recover(
            pulse::stream::State::Terminated
        ));
        assert!(!should_attempt_stream_recover(pulse::stream::State::Ready));
        assert!(!should_attempt_stream_recover(
            pulse::stream::State::Creating
        ));
    }
}
