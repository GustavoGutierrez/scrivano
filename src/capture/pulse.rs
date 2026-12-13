//! PulseAudio / pipewire-pulse access: device discovery and one capture thread per track.
//!
//! Discovery uses the introspection API (`get_source_info_list`, `get_sink_info_list`,
//! `get_server_info`). The system track records the sink's `monitor_source_name`, as the
//! server reports it; names are never built by appending suffixes.
//!
//! Every thread owns its own mainloop, context and stream, so a device that disappears
//! only affects its own track. Streams are connected with `DONT_MOVE`: when a device is
//! unplugged the server must not silently move the recording to another microphone
//! (spec §4.7); the thread retries the same source with a bounded backoff instead.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::TrySendError;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use libpulse_binding as pa;
use pa::callbacks::ListResult;
use pa::context::{Context, FlagSet as ContextFlags, State as ContextState};
use pa::def::BufferAttr;
use pa::mainloop::standard::{IterateResult, Mainloop};
use pa::sample::{Format, Spec};
use pa::stream::{FlagSet as StreamFlags, Latency, PeekResult, State as StreamState, Stream};
use pa::volume::{ChannelVolumes, Volume};

use super::align::{estimate_first_sample_time, TrackTimeline};
use super::backoff::retry_delay;
use super::clock::{admitted_len, ClockPhase, UsefulClock};
use super::engine::{lock, EngineShared, StatusCell, TrackChannels, TrackPhase, TrackRequest};
use super::level::peak_and_rms;
use super::{AudioBlock, EventKind, TrackKind, VizFrame, SAMPLE_RATE};
use crate::audio_devices::{descriptive_name, AudioDevice, AudioProbe};
use crate::mic_gain::{source_query_name, volume_percent, SourceVolume, TARGET_VOLUME_PERCENT};

/// Longest wait for the server to answer a connection or a query.
const SERVER_TIMEOUT: Duration = Duration::from_secs(3);
/// Without fragments for this long while recording, the stream is reopened.
const STALL_RECONNECT: Duration = Duration::from_secs(10);
/// After "Pausar", keep reading until the cut is reached, at most this long.
const PAUSE_DRAIN: Duration = Duration::from_millis(300);
/// How often a running track checks that its source still exists. PipeWire keeps a
/// stream whose device vanished alive (it delivers silence and relinks later), so the
/// loss is only visible by asking.
const PRESENCE_EVERY: Duration = Duration::from_secs(1);
/// Consecutive "source not found" answers before the track counts as lost.
const PRESENCE_MISSES: u32 = 2;
/// Requested fragment: 20 ms of F32 mono.
const FRAGMENT_BYTES: u32 = (SAMPLE_RATE / 50) * 4;

fn wait_ready_context(mainloop: &mut Mainloop, context: &Context) -> Result<(), String> {
    let deadline = Instant::now() + SERVER_TIMEOUT;
    loop {
        if let IterateResult::Err(e) = mainloop.iterate(false) {
            return Err(format!("mainloop: {e}"));
        }
        match context.get_state() {
            ContextState::Ready => return Ok(()),
            ContextState::Failed | ContextState::Terminated => {
                return Err(crate::tr!(es: "el servidor de sonido rechazó la conexión", en: "the sound server refused the connection").to_string())
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            return Err(crate::tr!(es: "el servidor de sonido no respondió", en: "the sound server did not respond").to_string());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn connect_context(name: &str) -> Result<(Mainloop, Context), String> {
    let mainloop = Mainloop::new().ok_or(crate::tr!(es: "no se pudo crear el bucle de sonido", en: "could not create the sound loop"))?;
    let mut context = Context::new(&mainloop, name).ok_or(
        crate::tr!(es: "no se pudo crear el contexto", en: "could not create the sound context"),
    )?;
    context
        .connect(None, ContextFlags::NOFLAGS, None)
        .map_err(|e| crate::trf!(es: "conexión: {e}", en: "connection: {e}"))?;
    let mut mainloop = mainloop;
    wait_ready_context(&mut mainloop, &context)?;
    Ok((mainloop, context))
}

/// Human bus name from the `device.bus` property.
fn bus_of(proplist: &pa::proplist::Proplist) -> Option<String> {
    proplist.get_str("device.bus")
}

/// Lists inputs (monitors excluded) and outputs with their monitor sources.
pub fn discover_devices() -> Result<AudioProbe, String> {
    let (mut mainloop, context) = connect_context("Scrivano-devices")?;
    let inputs: Rc<RefCell<Vec<AudioDevice>>> = Rc::new(RefCell::new(Vec::new()));
    let outputs: Rc<RefCell<Vec<AudioDevice>>> = Rc::new(RefCell::new(Vec::new()));
    let defaults: Rc<RefCell<(Option<String>, Option<String>)>> =
        Rc::new(RefCell::new((None, None)));
    let pending = Rc::new(RefCell::new(3u8));

    let introspect = context.introspect();
    {
        let inputs = inputs.clone();
        let pending = pending.clone();
        introspect.get_source_info_list(move |result| match result {
            ListResult::Item(info) => {
                if info.monitor_of_sink.is_some() {
                    return;
                }
                let Some(name) = info.name.as_deref() else {
                    return;
                };
                let description = info.description.as_deref().unwrap_or(name);
                let bus = bus_of(&info.proplist);
                inputs.borrow_mut().push(AudioDevice {
                    name: descriptive_name(description, bus.as_deref()),
                    id: name.to_string(),
                    is_input: true,
                    detail: name.to_string(),
                    monitor_source: None,
                });
            }
            ListResult::End | ListResult::Error => *pending.borrow_mut() -= 1,
        });
    }
    {
        let outputs = outputs.clone();
        let pending = pending.clone();
        introspect.get_sink_info_list(move |result| match result {
            ListResult::Item(info) => {
                let Some(name) = info.name.as_deref() else {
                    return;
                };
                let description = info.description.as_deref().unwrap_or(name);
                let bus = bus_of(&info.proplist);
                outputs.borrow_mut().push(AudioDevice {
                    name: descriptive_name(description, bus.as_deref()),
                    id: name.to_string(),
                    is_input: false,
                    detail: name.to_string(),
                    monitor_source: info.monitor_source_name.as_deref().map(str::to_string),
                });
            }
            ListResult::End | ListResult::Error => *pending.borrow_mut() -= 1,
        });
    }
    {
        let defaults = defaults.clone();
        let pending = pending.clone();
        introspect.get_server_info(move |info| {
            *defaults.borrow_mut() = (
                info.default_source_name.as_deref().map(str::to_string),
                info.default_sink_name.as_deref().map(str::to_string),
            );
            *pending.borrow_mut() -= 1;
        });
    }

    let deadline = Instant::now() + SERVER_TIMEOUT;
    while *pending.borrow() > 0 {
        if let IterateResult::Err(e) = mainloop.iterate(false) {
            return Err(format!("mainloop: {e}"));
        }
        if Instant::now() >= deadline {
            return Err(crate::tr!(es: "el servidor de sonido no respondió a tiempo", en: "the sound server did not respond in time").to_string());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let (default_source, default_sink) = defaults.borrow().clone();
    let probe = AudioProbe {
        server_reachable: true,
        inputs: inputs.borrow().clone(),
        outputs: outputs.borrow().clone(),
        default_source,
        default_sink,
    };
    let mut context = context;
    context.disconnect();
    Ok(probe)
}

/// Runs `mainloop` until `done` holds a value, or fails after [`SERVER_TIMEOUT`].
fn wait_for<T: Clone>(mainloop: &mut Mainloop, done: &Rc<RefCell<Option<T>>>) -> Result<T, String> {
    let deadline = Instant::now() + SERVER_TIMEOUT;
    loop {
        if let Some(value) = done.borrow().clone() {
            return Ok(value);
        }
        if let IterateResult::Err(e) = mainloop.iterate(false) {
            return Err(format!("mainloop: {e}"));
        }
        if Instant::now() >= deadline {
            return Err(crate::tr!(es: "el servidor de sonido no respondió a tiempo", en: "the sound server did not respond in time").to_string());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn query_source_volume(
    mainloop: &mut Mainloop,
    context: &Context,
    name: &str,
) -> Result<SourceVolume, String> {
    let found: Rc<RefCell<Option<Option<SourceVolume>>>> = Rc::new(RefCell::new(None));
    let seen = Rc::new(RefCell::new(None::<SourceVolume>));
    {
        let found = found.clone();
        context
            .introspect()
            .get_source_info_by_name(name, move |result| match result {
                ListResult::Item(info) => {
                    *seen.borrow_mut() = Some(SourceVolume {
                        percent: volume_percent(info.volume.avg().0, Volume::NORMAL.0),
                        channels: info.volume.len(),
                        muted: info.mute,
                    });
                }
                ListResult::End | ListResult::Error => {
                    *found.borrow_mut() = Some(*seen.borrow());
                }
            });
    }
    wait_for(mainloop, &found)?.ok_or_else(
        || crate::trf!(es: "no existe la entrada {name}", en: "input {name} does not exist"),
    )
}

/// Volume of the input `source` (its id in the device list), read by introspection.
pub fn source_volume(source: &str) -> Result<SourceVolume, String> {
    let name = source_query_name(source)
        .ok_or(crate::tr!(es: "nombre de entrada no válido", en: "invalid input name"))?;
    let (mut mainloop, context) = connect_context("Scrivano-volume")?;
    let result = query_source_volume(&mut mainloop, &context, name);
    let mut context = context;
    context.disconnect();
    result
}

/// Sets the input `source` to [`TARGET_VOLUME_PERCENT`] on all its channels (the channel
/// count is kept), unmutes it, and returns the volume read back afterwards. Only called
/// when the person presses "Subir volumen del micrófono".
pub fn raise_source_volume(source: &str) -> Result<SourceVolume, String> {
    let name = source_query_name(source)
        .ok_or(crate::tr!(es: "nombre de entrada no válido", en: "invalid input name"))?;
    let (mut mainloop, context) = connect_context("Scrivano-volume")?;
    let result = (|| {
        let before = query_source_volume(&mut mainloop, &context, name)?;
        let target =
            Volume((u64::from(Volume::NORMAL.0) * u64::from(TARGET_VOLUME_PERCENT) / 100) as u32);
        let mut volumes = ChannelVolumes::default();
        volumes.set(before.channels.max(1), target);
        let mut introspect = context.introspect();
        let set_done: Rc<RefCell<Option<bool>>> = Rc::new(RefCell::new(None));
        {
            let set_done = set_done.clone();
            introspect.set_source_volume_by_name(
                name,
                &volumes,
                Some(Box::new(move |ok| *set_done.borrow_mut() = Some(ok))),
            );
        }
        if !wait_for(&mut mainloop, &set_done)? {
            return Err(crate::tr!(es: "el servidor de sonido no aceptó el cambio de volumen", en: "the sound server did not accept the volume change").to_string());
        }
        if before.muted {
            let mute_done: Rc<RefCell<Option<bool>>> = Rc::new(RefCell::new(None));
            {
                let mute_done = mute_done.clone();
                introspect.set_source_mute_by_name(
                    name,
                    false,
                    Some(Box::new(move |ok| *mute_done.borrow_mut() = Some(ok))),
                );
            }
            if !wait_for(&mut mainloop, &mute_done)? {
                return Err(crate::tr!(es: "el servidor de sonido no quitó el silencio", en: "the sound server did not unmute the input").to_string());
            }
        }
        query_source_volume(&mut mainloop, &context, name)
    })();
    let mut context = context;
    context.disconnect();
    result
}

/// An open record stream with its own mainloop and context.
struct Connection {
    mainloop: Mainloop,
    context: Context,
    stream: Stream,
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.stream.disconnect();
        self.context.disconnect();
    }
}

/// Server aliases (`@DEFAULT_SOURCE@`…) always resolve; real names can vanish.
fn is_alias(source: &str) -> bool {
    source.starts_with('@')
}

/// Answer of an asynchronous "does this source exist?" query.
#[derive(Default)]
struct Presence {
    found: bool,
    done: bool,
}

/// Starts a presence query for `source`; the answer lands in the returned cell.
fn query_presence(context: &Context, source: &str) -> Rc<RefCell<Presence>> {
    let presence = Rc::new(RefCell::new(Presence::default()));
    let cell = presence.clone();
    context
        .introspect()
        .get_source_info_by_name(source, move |result| {
            let mut p = cell.borrow_mut();
            match result {
                ListResult::Item(_) => p.found = true,
                ListResult::End | ListResult::Error => p.done = true,
            }
        });
    presence
}

/// Waits for a presence answer (opening only; the capture loop polls instead).
fn source_present(
    mainloop: &mut Mainloop,
    context: &Context,
    source: &str,
) -> Result<bool, String> {
    if is_alias(source) {
        return Ok(true);
    }
    let presence = query_presence(context, source);
    let deadline = Instant::now() + SERVER_TIMEOUT;
    loop {
        if let IterateResult::Err(e) = mainloop.iterate(false) {
            return Err(format!("mainloop: {e}"));
        }
        if presence.borrow().done {
            return Ok(presence.borrow().found);
        }
        if Instant::now() >= deadline {
            return Err(crate::tr!(es: "el servidor de sonido no respondió", en: "the sound server did not respond").to_string());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn format_name(format: Format) -> &'static str {
    match format {
        Format::F32le => "f32le",
        Format::S16le => "s16le",
        _ => crate::tr!(es: "otro", en: "other"),
    }
}

fn open_stream(track: TrackKind, source: &str) -> Result<(Connection, String), String> {
    let (mut mainloop, mut context) = connect_context("Scrivano")?;
    // PipeWire accepts a stream for a source that does not exist and waits for it.
    if !source_present(&mut mainloop, &context, source)? {
        return Err(
            crate::trf!(es: "{source} no está disponible", en: "{source} is not available"),
        );
    }
    let spec = Spec {
        format: Format::F32le,
        channels: 1,
        rate: SAMPLE_RATE,
    };
    if !spec.is_valid() {
        return Err(
            crate::tr!(es: "formato de captura no válido", en: "invalid capture format")
                .to_string(),
        );
    }
    let mut stream = Stream::new(
        &mut context,
        &format!("Scrivano {}", track.speaker_label()),
        &spec,
        None,
    )
    .ok_or(crate::tr!(es: "no se pudo crear el flujo de grabación", en: "could not create the recording stream"))?;
    let attr = BufferAttr {
        maxlength: u32::MAX,
        tlength: u32::MAX,
        prebuf: u32::MAX,
        minreq: u32::MAX,
        fragsize: FRAGMENT_BYTES,
    };
    let flags = StreamFlags::ADJUST_LATENCY
        | StreamFlags::AUTO_TIMING_UPDATE
        | StreamFlags::INTERPOLATE_TIMING
        | StreamFlags::DONT_MOVE;
    stream
        .connect_record(Some(source), Some(&attr), flags)
        .map_err(|e| crate::trf!(es: "no se pudo abrir {source}: {e}", en: "could not open {source}: {e}"))?;

    let deadline = Instant::now() + SERVER_TIMEOUT;
    loop {
        if let IterateResult::Err(e) = mainloop.iterate(false) {
            return Err(format!("mainloop: {e}"));
        }
        match stream.get_state() {
            StreamState::Ready => break,
            StreamState::Failed | StreamState::Terminated => {
                return Err(
                    crate::trf!(es: "no se pudo abrir {source}", en: "could not open {source}"),
                );
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            return Err(crate::trf!(es: "{source} no respondió", en: "{source} did not respond"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let negotiated = stream
        .get_sample_spec()
        .copied()
        .ok_or(crate::tr!(es: "formato desconocido", en: "unknown format"))?;
    let description = format!(
        "{} {}ch {} Hz",
        format_name(negotiated.format),
        negotiated.channels,
        negotiated.rate
    );
    if negotiated.rate != SAMPLE_RATE
        || negotiated.channels != 1
        || !matches!(negotiated.format, Format::F32le | Format::S16le)
    {
        return Err(
            crate::trf!(es: "formato no compatible: {description}", en: "unsupported format: {description}"),
        );
    }
    Ok((
        Connection {
            mainloop,
            context,
            stream,
        },
        description,
    ))
}

/// Why a stream loop ended.
enum StreamEnd {
    Stopped,
    Lost(String),
}

/// Starts the capture thread of one track (see the module docs).
pub fn spawn_track_capture(
    request: TrackRequest,
    shared: Arc<EngineShared>,
    status: StatusCell,
    channels: TrackChannels,
) -> JoinHandle<()> {
    let name = format!("scrivano-capture-{}", request.track.key());
    let spawn = std::thread::Builder::new().name(name).spawn({
        let status = status.clone();
        move || capture_thread(request, shared, status, channels)
    });
    match spawn {
        Ok(handle) => handle,
        Err(e) => {
            let mut s = lock(&status);
            s.phase = TrackPhase::Failed;
            s.last_error = Some(
                crate::trf!(es: "no se pudo iniciar el hilo de captura: {e}", en: "could not start the capture thread: {e}"),
            );
            drop(s);
            std::thread::spawn(|| {})
        }
    }
}

fn stopping(shared: &EngineShared, channels: &TrackChannels) -> bool {
    shared.stop.load(Ordering::SeqCst) || channels.stop.load(Ordering::SeqCst)
}

fn capture_thread(
    request: TrackRequest,
    shared: Arc<EngineShared>,
    status: StatusCell,
    channels: TrackChannels,
) {
    let mut connected_once = false;
    let mut attempt = 0u32;
    // Useful position where the source was lost (start of the gap).
    let mut lost_at: Option<u64> = None;
    loop {
        if stopping(&shared, &channels) {
            break;
        }
        match open_stream(request.track, &request.source) {
            Ok((connection, negotiated)) => {
                {
                    let mut s = lock(&status);
                    s.negotiated = Some(negotiated);
                    s.last_error = None;
                    s.phase = if shared.clock().is_started() {
                        TrackPhase::Running
                    } else {
                        TrackPhase::Ready
                    };
                    if connected_once {
                        s.reconnections += 1;
                    }
                }
                if connected_once {
                    shared.push_event(
                        shared.clock().position_at(shared.now()),
                        EventKind::DeviceChange,
                        Some(request.track),
                        Some(
                            crate::tr!(es: "Fuente recuperada", en: "Source recovered").to_string(),
                        ),
                    );
                }
                connected_once = true;
                attempt = 0;
                match run_stream(
                    connection,
                    &request,
                    &shared,
                    &status,
                    &channels,
                    &mut lost_at,
                ) {
                    StreamEnd::Stopped => break,
                    StreamEnd::Lost(reason) => {
                        eprintln!("[capture] {} perdida: {reason}", request.track.key());
                        let position = shared.clock().position_at(shared.now());
                        lost_at.get_or_insert(position);
                        shared.push_event(
                            position,
                            EventKind::DeviceChange,
                            Some(request.track),
                            Some(crate::trf!(es: "Fuente perdida: {reason}", en: "Source lost: {reason}")),
                        );
                        lock(&status).last_error = Some(reason);
                    }
                }
            }
            Err(reason) => {
                eprintln!("[capture] {}: {reason}", request.track.key());
                if !connected_once {
                    let mut s = lock(&status);
                    s.phase = TrackPhase::Failed;
                    s.last_error = Some(reason);
                    return;
                }
                lock(&status).last_error = Some(reason);
            }
        }
        // Lost after working: retry the same source after a growing, bounded wait.
        let delay = retry_delay(attempt);
        lock(&status).phase = TrackPhase::Reconnecting {
            attempt: attempt + 1,
            retry_in: delay,
        };
        attempt = attempt.saturating_add(1);
        let until = Instant::now() + delay;
        while Instant::now() < until {
            if stopping(&shared, &channels) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    // A gap still open at the end lasts until the end of the recording.
    if let Some(start) = lost_at {
        let end = shared.clock().position_at(shared.now());
        if end > start {
            shared.push_event(
                start,
                EventKind::Gap,
                Some(request.track),
                Some(crate::trn!(end - start, es: ["{} muestra sin audio", "{} muestras sin audio"], en: ["{} sample without audio", "{} samples without audio"], end - start)),
            );
        }
    }
    lock(&status).phase = TrackPhase::Stopped;
}

/// Converts the bytes of a fragment into `out` (cleared first).
fn decode(bytes: &[u8], format: Format, out: &mut Vec<f32>) {
    out.clear();
    match format {
        Format::S16le => out.extend(
            bytes
                .chunks_exact(2)
                .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / f32::from(i16::MAX)),
        ),
        _ => out.extend(
            bytes
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        ),
    }
}

/// Hands the level summary of a fragment (measured here, on the original 48 kHz signal)
/// to the analysis thread, with a pooled copy of the samples while a view draws them.
/// Never blocks: a full channel or an empty pool just loses this frame's details.
fn send_viz(channels: &TrackChannels, track: TrackKind, buf: &[f32], arrival: Duration) {
    let (peak, rms) = peak_and_rms(buf);
    let viz = &channels.viz_shared;
    let samples = if viz.control.needs(arrival).samples() {
        viz.pool.take().map(|mut copy| {
            copy.clear();
            copy.extend_from_slice(buf);
            copy
        })
    } else {
        None
    };
    let frame = VizFrame {
        track,
        peak,
        rms,
        len: buf.len(),
        at: arrival.as_secs_f64(),
        samples,
    };
    if let Err(TrySendError::Full(frame) | TrySendError::Disconnected(frame)) =
        channels.viz.try_send(frame)
    {
        if let Some(copy) = frame.samples {
            viz.pool.try_give(copy);
        }
    }
}

fn latency_of(stream: &Stream) -> Option<Duration> {
    match stream.get_latency() {
        Ok(Latency::Positive(us)) => Some(Duration::from_micros(us.0)),
        // Monitor streams may report negative latency: the sample was taken at arrival.
        Ok(Latency::Negative(_)) => Some(Duration::ZERO),
        _ => None,
    }
}

fn run_stream(
    mut conn: Connection,
    request: &TrackRequest,
    shared: &EngineShared,
    status: &StatusCell,
    channels: &TrackChannels,
    lost_at: &mut Option<u64>,
) -> StreamEnd {
    let track = request.track;
    let format = conn
        .stream
        .get_sample_spec()
        .map(|s| s.format)
        .unwrap_or(Format::F32le);
    let bytes_per_sample = if format == Format::S16le { 2 } else { 4 };
    let mut timeline = TrackTimeline::new();
    let mut generation = u64::MAX;
    let mut clock = UsefulClock::new(SAMPLE_RATE);
    let mut corked = false;
    let mut pause_since: Option<Instant> = None;
    let mut last_data = Instant::now();
    let mut seq = 0u64;
    let mut dropping = false;
    let mut scratch: Vec<f32> = Vec::with_capacity(super::BLOCK_SAMPLES * 4);
    let mut presence: Option<Rc<RefCell<Presence>>> = None;
    let mut next_presence = Instant::now() + PRESENCE_EVERY;
    let mut presence_misses = 0u32;

    loop {
        if let IterateResult::Err(e) = conn.mainloop.iterate(false) {
            return StreamEnd::Lost(format!("mainloop: {e}"));
        }
        match conn.context.get_state() {
            ContextState::Failed | ContextState::Terminated => {
                return StreamEnd::Lost(crate::tr!(es: "se perdió la conexión con el sonido", en: "the connection to the sound server was lost").to_string())
            }
            _ => {}
        }
        match conn.stream.get_state() {
            StreamState::Failed | StreamState::Terminated => {
                return StreamEnd::Lost(crate::tr!(es: "el dispositivo dejó de estar disponible", en: "the device is no longer available").to_string())
            }
            _ => {}
        }

        // The device may vanish without the stream failing (PipeWire): ask now and then.
        if !is_alias(&request.source) {
            if presence.is_none() && Instant::now() >= next_presence {
                presence = Some(query_presence(&conn.context, &request.source));
            }
            let answered = presence.as_ref().is_some_and(|p| p.borrow().done);
            if answered {
                let found = presence.take().is_some_and(|p| p.borrow().found);
                next_presence = Instant::now() + PRESENCE_EVERY;
                presence_misses = if found { 0 } else { presence_misses + 1 };
                if presence_misses >= PRESENCE_MISSES {
                    return StreamEnd::Lost(crate::tr!(es: "el dispositivo se desconectó", en: "the device was disconnected").to_string());
                }
            }
        }

        // Pick up clock changes (start, pause, resume) with one short lock.
        let g = shared.clock_generation.load(Ordering::SeqCst);
        if g != generation {
            generation = g;
            clock = shared.clock();
            match clock.phase() {
                ClockPhase::Running { .. } => {
                    if corked {
                        conn.stream.uncork(None);
                        corked = false;
                        // The stall timer restarts with the stream: a pause longer than
                        // STALL_RECONNECT must not count as "no data" right on resume.
                        last_data = Instant::now();
                    }
                    // Start or resume: a new segment, anchored again on its first fragment.
                    timeline.reset();
                    pause_since = None;
                    lock(status).phase = TrackPhase::Running;
                }
                ClockPhase::Paused { .. } => {
                    pause_since.get_or_insert_with(Instant::now);
                }
                ClockPhase::NotStarted => {}
            }
        }

        let mut got_data = false;
        loop {
            let peek = match conn.stream.peek() {
                Ok(p) => p,
                Err(e) => return StreamEnd::Lost(crate::trf!(es: "lectura: {e}", en: "read: {e}")),
            };
            match peek {
                PeekResult::Empty => break,
                PeekResult::Hole(bytes) => {
                    timeline.skip(bytes / bytes_per_sample);
                    let _ = conn.stream.discard();
                }
                PeekResult::Data(bytes) => {
                    let arrival = shared.now();
                    // A pooled block (refilled by the writer), else the reusable scratch.
                    let mut buf = channels
                        .pool
                        .try_recv()
                        .unwrap_or_else(|_| std::mem::take(&mut scratch));
                    decode(bytes, format, &mut buf);
                    let _ = conn.stream.discard();
                    got_data = true;
                    if corked {
                        scratch = buf;
                        continue;
                    }
                    if track == TrackKind::Mic && shared.mic_muted.load(Ordering::Relaxed) {
                        buf.fill(0.0);
                    }
                    if !clock.is_paused() {
                        send_viz(channels, track, &buf, arrival);
                    }
                    if !clock.is_started() || channels.blocks.is_none() {
                        scratch = buf;
                        continue;
                    }
                    let len = buf.len();
                    let t_first = estimate_first_sample_time(
                        arrival,
                        latency_of(&conn.stream),
                        len,
                        SAMPLE_RATE,
                    );
                    let placed = timeline.place(&clock, t_first, len);
                    if let Some(jump) = placed.discontinuity {
                        shared.push_event(
                            placed.position,
                            if jump > 0 {
                                EventKind::Gap
                            } else {
                                EventKind::Discontinuity
                            },
                            Some(track),
                            Some(crate::trn!(jump, es: ["{jump} muestra de desfase corregida", "{jump} muestras de desfase corregidas"], en: ["{jump} sample of drift corrected", "{jump} samples of drift corrected"])),
                        );
                    }
                    if let Some(start) = lost_at.take() {
                        if placed.position > start {
                            shared.push_event(
                                start,
                                EventKind::Gap,
                                Some(track),
                                Some(crate::trn!(placed.position - start, es: ["{} muestra sin audio", "{} muestras sin audio"], en: ["{} sample without audio", "{} samples without audio"], placed.position - start)),
                            );
                        }
                    }
                    let keep = admitted_len(
                        placed.position,
                        len.saturating_sub(placed.trim),
                        clock.admission_limit(),
                    );
                    if keep == 0 {
                        scratch = buf;
                        continue;
                    }
                    buf.drain(..placed.trim);
                    buf.truncate(keep);
                    let block = AudioBlock {
                        track,
                        seq,
                        position: placed.position,
                        samples: buf,
                    };
                    seq += 1;
                    if let Some(tx) = channels.blocks.as_ref() {
                        match tx.try_send(block) {
                            Ok(()) => dropping = false,
                            Err(std::sync::mpsc::TrySendError::Full(block)) => {
                                lock(status).dropped_blocks += 1;
                                if !dropping {
                                    dropping = true;
                                    shared.push_event(
                                        block.position,
                                        EventKind::Gap,
                                        Some(track),
                                        Some(crate::tr!(es: "La escritura no daba abasto", en: "Writing could not keep up").to_string()),
                                    );
                                }
                            }
                            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {}
                        }
                    }
                }
            }
        }
        if got_data {
            last_data = Instant::now();
            if let Some(ms) = latency_of(&conn.stream) {
                lock(status).latency_ms = Some(ms.as_secs_f64() * 1_000.0);
            }
        }

        // Pause: once the cut is reached (or after a short drain), cork and flush.
        if let (Some(since), ClockPhase::Paused { cut }) = (pause_since, clock.phase()) {
            let reached = timeline.next_position().is_none_or(|next| next >= cut);
            if !corked && (reached || since.elapsed() >= PAUSE_DRAIN) {
                conn.stream.cork(None);
                conn.stream.flush(None);
                corked = true;
                lock(status).phase = TrackPhase::Paused;
            }
            if corked && stopping(shared, channels) {
                return StreamEnd::Stopped;
            }
        }
        if stopping(shared, channels) && !clock.is_started() {
            return StreamEnd::Stopped;
        }
        let clock_unchanged = shared.clock_generation.load(Ordering::SeqCst) == generation;
        if stopping(shared, channels) && clock_unchanged && !clock.is_paused() {
            // Stop without a pause (engine dropped): leave right away.
            return StreamEnd::Stopped;
        }
        if !got_data {
            if !corked && clock.is_started() && last_data.elapsed() >= STALL_RECONNECT {
                return StreamEnd::Lost(crate::tr!(es: "no llegan datos del dispositivo", en: "no data is arriving from the device").to_string());
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_reads_both_negotiated_formats() {
        let mut out = Vec::new();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0.5f32.to_le_bytes());
        bytes.extend_from_slice(&(-1.0f32).to_le_bytes());
        decode(&bytes, Format::F32le, &mut out);
        assert_eq!(out, vec![0.5, -1.0]);
        decode(&[0xff, 0x7f, 0x00, 0x00, 0x01], Format::S16le, &mut out);
        assert_eq!(out, vec![1.0, 0.0], "trailing half sample ignored");
    }

    #[test]
    fn fragment_is_20_ms_of_float_mono() {
        assert_eq!(FRAGMENT_BYTES, 3_840);
    }
}

/// Real-hardware checks: `cargo test --lib real_ -- --ignored --nocapture`.
#[cfg(test)]
mod real_hardware {
    use super::*;
    use crate::capture::engine::{CaptureEngine, ConsumerOutput, OpenState, Sink};

    /// Run against a PRIVATE server only, never the desktop's, e.g.:
    /// `pulseaudio -n --daemonize=no --exit-idle-time=-1 -L "module-native-protocol-unix
    /// socket=$DIR/pa.sock" -L "module-null-source source_name=testmic channels=2"`, then
    /// `PULSE_SERVER=unix:$DIR/pa.sock SCRIVANO_TEST_SOURCE=testmic cargo test -- --ignored
    /// raise_volume_on_a_private_server`.
    #[test]
    #[ignore = "needs a private sound server (PULSE_SERVER + SCRIVANO_TEST_SOURCE)"]
    fn raise_volume_on_a_private_server() {
        let (Ok(server), Ok(source)) = (
            std::env::var("PULSE_SERVER"),
            std::env::var("SCRIVANO_TEST_SOURCE"),
        ) else {
            panic!("set PULSE_SERVER to a private server and SCRIVANO_TEST_SOURCE");
        };
        assert!(server.starts_with("unix:"), "private socket only");
        let before = source_volume(&source).expect("read");
        eprintln!("before: {before:?}");
        assert!(
            before.is_low(),
            "start the test with the source low or muted"
        );
        let after = raise_source_volume(&source).expect("raise");
        eprintln!("after: {after:?}");
        assert_eq!(after.percent, TARGET_VOLUME_PERCENT);
        assert_eq!(after.channels, before.channels);
        assert!(!after.muted);
        assert_eq!(source_volume(&source).expect("re-read"), after);
        assert!(source_volume("no_such_source").is_err());
    }

    #[test]
    #[ignore = "needs a running sound server"]
    fn real_discovery_and_two_track_capture() {
        let probe = discover_devices().expect("introspection");
        eprintln!("inputs: {:#?}", probe.inputs);
        eprintln!("outputs: {:#?}", probe.outputs);
        let mic = probe.default_source.clone().expect("default source");
        let sink = probe.default_sink.clone().expect("default sink");
        let monitor = probe.monitor_of(&sink).expect("monitor").to_string();
        let engine = CaptureEngine::open(
            vec![
                TrackRequest {
                    track: TrackKind::Mic,
                    source: mic,
                },
                TrackRequest {
                    track: TrackKind::System,
                    source: monitor,
                },
            ],
            Sink::Memory {
                max_samples: 48_000 * 5,
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.open_state() == OpenState::Opening && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            engine.open_state(),
            OpenState::Ready,
            "{:?}",
            engine.statuses()
        );
        engine.start();
        std::thread::sleep(Duration::from_secs(2));
        eprintln!("statuses: {:#?}", engine.statuses());
        let output = engine.finish();
        for (track, result) in output.tracks {
            let Ok(ConsumerOutput::Memory(samples)) = result else {
                panic!("{track:?}: {result:?}");
            };
            eprintln!("{track:?}: {} samples", samples.len());
            assert!(samples.len() > 48_000);
        }
    }
}

/// Alignment of the two tracks on a real server, fed with the same signal:
/// `SCRIVANO_TEST_MIC=<source> SCRIVANO_TEST_SYSTEM=<monitor> cargo test --lib
/// real_offset -- --ignored --nocapture` while clicks play into that output.
#[cfg(test)]
mod real_offset {
    use super::*;
    use crate::capture::engine::{CaptureEngine, ConsumerOutput, OpenState, Sink};

    /// Lag (samples) of `b` relative to `a` that maximises their correlation.
    fn best_lag(a: &[f32], b: &[f32], max_lag: i64) -> (i64, f32) {
        let mut best = (0, f32::MIN);
        for lag in -max_lag..=max_lag {
            let mut sum = 0.0f32;
            for (i, x) in a.iter().enumerate() {
                let j = i as i64 + lag;
                if j >= 0 && (j as usize) < b.len() {
                    sum += x * b[j as usize];
                }
            }
            if sum > best.1 {
                best = (lag, sum);
            }
        }
        best
    }

    #[test]
    #[ignore = "needs a virtual source and output fed with the same clicks"]
    fn real_offset_between_tracks() {
        let (Ok(mic), Ok(system)) = (
            std::env::var("SCRIVANO_TEST_MIC"),
            std::env::var("SCRIVANO_TEST_SYSTEM"),
        ) else {
            return;
        };
        let engine = CaptureEngine::open(
            vec![
                TrackRequest {
                    track: TrackKind::Mic,
                    source: mic,
                },
                TrackRequest {
                    track: TrackKind::System,
                    source: system,
                },
            ],
            Sink::Memory {
                max_samples: 48_000 * 8,
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.open_state() == OpenState::Opening && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(engine.open_state(), OpenState::Ready);
        engine.start();
        std::thread::sleep(Duration::from_secs(6));
        let output = engine.finish();
        let tracks: Vec<Vec<f32>> = output
            .tracks
            .into_iter()
            .map(|(_, r)| match r {
                Ok(ConsumerOutput::Memory(s)) => s,
                other => panic!("{other:?}"),
            })
            .collect();
        if let Ok(dir) = std::env::var("SCRIVANO_TEST_DUMP") {
            for (name, samples) in [("mic", &tracks[0]), ("system", &tracks[1])] {
                let spec = hound::WavSpec {
                    channels: 1,
                    sample_rate: 48_000,
                    bits_per_sample: 32,
                    sample_format: hound::SampleFormat::Float,
                };
                let path = std::path::Path::new(&dir).join(format!("{name}.wav"));
                let mut w = hound::WavWriter::create(path, spec).expect("dump");
                for s in samples.iter() {
                    w.write_sample(*s).expect("dump");
                }
                w.finalize().expect("dump");
            }
        }
        let (a, b) = (&tracks[0], &tracks[1]);
        eprintln!("lengths: mic {} system {}", a.len(), b.len());
        // Compare a 3 s window in the middle (envelopes of the clicks).
        let env =
            |x: &[f32]| -> Vec<f32> { x[48_000..48_000 * 4].iter().map(|v| v.abs()).collect() };
        let (lag, score) = best_lag(&env(a), &env(b), 4_800);
        eprintln!(
            "system lags mic by {lag} samples ({:.2} ms), score {score:.1}",
            lag as f64 / 48.0
        );
    }
}
