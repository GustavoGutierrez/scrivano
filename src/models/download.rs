//! Downloading a catalog model: resumable, verified while it streams and atomic.
//!
//! The bytes go to `<file>.part`. An interrupted or cancelled download keeps that file
//! and the next attempt asks the server only for the rest (HTTP `Range`); the bytes
//! already there are hashed again first, so the final SHA-256 covers the whole file.
//! When the size and the SHA-256 match the catalog, the file is synced to disk and
//! renamed into place; a wrong file is deleted. Nothing is written when the disk does
//! not have room for the rest of the file.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::catalog::CatalogModel;
use super::store::ModelStore;

/// Why a download did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// No connection, or it dropped: the partial file is kept to resume.
    Offline,
    /// The server answered something else than the file.
    Http(u16),
    /// The file is not the expected one (size or SHA-256): it was deleted.
    Corrupt,
    /// The person stopped it: the partial file is kept to resume.
    Cancelled,
    /// Not enough free space for the rest of the file.
    NoSpace { needed: u64, free: u64 },
    /// The models folder cannot be written.
    Io(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            DownloadError::Offline => crate::tr!(es: "sin conexión", en: "offline").to_string(),
            DownloadError::Http(code) => crate::trf!(
                es: "respuesta inesperada del servidor ({code})",
                en: "unexpected server response ({code})"
            ),
            DownloadError::Corrupt => crate::tr!(
                es: "el archivo descargado no es correcto",
                en: "the downloaded file is not correct"
            )
            .to_string(),
            DownloadError::Cancelled => {
                crate::tr!(es: "descarga cancelada", en: "download cancelled").to_string()
            }
            DownloadError::NoSpace { .. } => {
                crate::tr!(es: "no hay espacio suficiente", en: "not enough free space").to_string()
            }
            DownloadError::Io(reason) => crate::trf!(
                es: "no se puede escribir en la carpeta de modelos: {reason}",
                en: "cannot write to the models folder: {reason}"
            ),
        };
        f.write_str(&text)
    }
}

impl std::error::Error for DownloadError {}

impl DownloadError {
    /// One plain sentence for the UI.
    pub fn message(&self) -> String {
        match self {
            DownloadError::Offline => crate::tr!(
                es: "Se perdió la conexión. Pulsa «Continuar» para seguir \
                                       donde se quedó.",
                en: "The connection was lost. Press \"Continue\" to pick up where it left off."
            )
            .to_string(),
            DownloadError::Http(_) => crate::tr!(
                es: "El servidor de descargas no respondió bien. Inténtalo \
                                       de nuevo más tarde.",
                en: "The download server did not respond properly. Try again later."
            )
            .to_string(),
            DownloadError::Corrupt => crate::tr!(
                es: "El archivo descargado no es correcto y se ha borrado. \
                                       Vuelve a descargarlo.",
                en: "The downloaded file was not correct and has been deleted. Download it again."
            )
            .to_string(),
            DownloadError::Cancelled => {
                crate::tr!(es: "Descarga en pausa.", en: "Download paused.").to_string()
            }
            DownloadError::NoSpace { needed, free } => {
                let needed = crate::health::format_bytes(*needed);
                let free = crate::health::format_bytes(*free);
                crate::trf!(
                    es: "No hay espacio suficiente: hacen falta {needed} y quedan {free} libres.",
                    en: "Not enough free space: {needed} needed and {free} free."
                )
            }
            DownloadError::Io(_) => crate::tr!(
                es: "No se puede guardar en la carpeta de modelos.",
                en: "Cannot save to the models folder."
            )
            .to_string(),
        }
    }

    /// Whether the partial file stays (the download can continue later).
    pub fn resumable(&self) -> bool {
        matches!(self, DownloadError::Offline | DownloadError::Cancelled)
    }
}

fn io(e: impl std::fmt::Display) -> DownloadError {
    DownloadError::Io(e.to_string())
}

/// The body of a GET, from some offset.
pub struct Body {
    /// Where the bytes start: the requested offset when the server honoured the range,
    /// 0 when it sends the whole file again.
    pub start: u64,
    pub reader: Box<dyn Read + Send>,
}

/// A GET over HTTPS (faked in tests).
pub trait Fetch: Send + Sync {
    /// Opens `url` asking for the bytes from `from` on.
    ///
    /// # Errors
    /// [`DownloadError::Offline`] without a connection, [`DownloadError::Http`] for an
    /// answer that is not the file.
    fn open(&self, url: &str, from: u64) -> Result<Body, DownloadError>;
}

/// No network at all.
pub struct NoNetwork;

impl Fetch for NoNetwork {
    fn open(&self, _url: &str, _from: u64) -> Result<Body, DownloadError> {
        Err(DownloadError::Offline)
    }
}

/// How far a download is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    /// Average speed of this attempt (bytes per second), 0 at the start.
    pub bytes_per_sec: f64,
}

impl Progress {
    /// 0.0–1.0.
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.done as f64 / self.total as f64).clamp(0.0, 1.0) as f32
        }
    }

    /// Seconds left at the current speed (`None` until there is a speed).
    pub fn remaining_secs(&self) -> Option<u64> {
        (self.bytes_per_sec >= 1.0).then(|| {
            (self.total.saturating_sub(self.done) as f64 / self.bytes_per_sec).ceil() as u64
        })
    }

    /// Whole percent (0–100).
    pub fn percent(&self) -> i32 {
        (self.fraction() * 100.0).floor() as i32
    }

    /// "44 % · 258 MB de 574 MB · 12 MB/s · quedan 27 s".
    pub fn label(&self) -> String {
        format!("{} % · {}", self.percent(), self.detail())
    }

    /// [`Progress::label`] without the percentage (shown next to a progress bar).
    pub fn detail(&self) -> String {
        let done = crate::health::format_bytes(self.done);
        let total = crate::health::format_bytes(self.total);
        let mut parts = vec![crate::trf!(es: "{done} de {total}", en: "{done} of {total}")];
        if self.bytes_per_sec >= 1.0 {
            parts.push(format!(
                "{}/s",
                crate::health::format_bytes(self.bytes_per_sec as u64)
            ));
        }
        if let Some(secs) = self.remaining_secs() {
            let left = format_duration(secs);
            parts.push(crate::trf!(es: "quedan {left}", en: "{left} left"));
        }
        parts.join(" · ")
    }
}

/// "26 s", "4 min", "1 h 5 min".
pub fn format_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} s")
    } else if secs < 3600 {
        format!("{} min", secs.div_ceil(60))
    } else {
        let minutes = secs.div_ceil(60);
        format!("{} h {} min", minutes / 60, minutes % 60)
    }
}

/// Room left on the disk of a folder (`None` when unknown: the download goes on).
pub type FreeSpace = dyn Fn(&Path) -> Option<u64> + Send + Sync;

/// Spare room kept free after a download.
pub const SPACE_MARGIN: u64 = 100_000_000;

/// Downloads `model` into `store`, resuming a partial file, and returns its path.
/// Already installed models return at once. `progress` is called at most about a
/// hundred times; `cancel` is checked before every chunk.
///
/// # Errors
/// See [`DownloadError`]: offline and cancelled keep the partial file.
pub fn download(
    fetch: &dyn Fetch,
    store: &ModelStore,
    model: &CatalogModel,
    free_space: &FreeSpace,
    progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
) -> Result<PathBuf, DownloadError> {
    if let Some(path) = store.locate(model) {
        progress(Progress {
            done: model.bytes,
            total: model.bytes,
            bytes_per_sec: 0.0,
        });
        return Ok(path);
    }
    std::fs::create_dir_all(store.dir()).map_err(io)?;
    let part = store.part(model);
    let mut have = store.partial_bytes(model);
    if have > model.bytes {
        std::fs::remove_file(&part).map_err(io)?;
        have = 0;
    }
    let needed = model.bytes - have;
    if let Some(free) = free_space(store.dir()) {
        if free < needed + SPACE_MARGIN {
            return Err(DownloadError::NoSpace {
                needed: needed + SPACE_MARGIN,
                free,
            });
        }
    }

    let mut hasher = ring::digest::Context::new(&ring::digest::SHA256);
    if have > 0 {
        hash_existing(&part, have, &mut hasher, cancel)?;
    }
    if have < model.bytes {
        let body = fetch.open(&model.url(), have)?;
        if body.start != have {
            // The server sends the whole file again: start over.
            have = 0;
            hasher = ring::digest::Context::new(&ring::digest::SHA256);
        }
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(have == 0)
            .append(have > 0)
            .open(&part)
            .map_err(io)?;
        let streamed = stream(
            body.reader,
            &mut file,
            &mut hasher,
            have,
            model.bytes,
            progress,
            cancel,
        );
        // Whatever arrived is on disk before deciding anything.
        let synced = file.sync_all().map_err(io);
        match streamed {
            Ok(count) => have = count,
            Err(e) => {
                if !e.resumable() {
                    let _ = std::fs::remove_file(&part);
                }
                return Err(e);
            }
        }
        synced?;
    }

    let digest = hasher.finish();
    if have != model.bytes || hex(digest.as_ref()) != model.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(DownloadError::Corrupt);
    }
    let target = store.target(model);
    std::fs::rename(&part, &target).map_err(io)?;
    if let Ok(dir) = File::open(store.dir()) {
        // Make the rename itself durable (best effort; not all systems allow it).
        let _ = dir.sync_all();
    }
    progress(Progress {
        done: model.bytes,
        total: model.bytes,
        bytes_per_sec: 0.0,
    });
    Ok(target)
}

/// Feeds the first `len` bytes of `part` to the hasher.
fn hash_existing(
    part: &Path,
    len: u64,
    hasher: &mut ring::digest::Context,
    cancel: &AtomicBool,
) -> Result<(), DownloadError> {
    let mut file = File::open(part).map_err(io)?.take(len);
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        match file.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) => return Err(io(e)),
        }
    }
}

/// Copies `reader` to `file` from `have` bytes on, hashing and counting. Returns the
/// total bytes in the file.
fn stream(
    mut reader: Box<dyn Read + Send>,
    file: &mut File,
    hasher: &mut ring::digest::Context,
    mut have: u64,
    total: u64,
    progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
) -> Result<u64, DownloadError> {
    let started = Instant::now();
    let first = have;
    let mut told = u64::MAX;
    let mut last_report: Option<Instant> = None;
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        let n = match reader.read(&mut buffer) {
            Ok(0) => return Ok(have),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(DownloadError::Offline),
        };
        have += n as u64;
        if have > total {
            return Err(DownloadError::Corrupt);
        }
        hasher.update(&buffer[..n]);
        file.write_all(&buffer[..n]).map_err(io)?;
        // At most one report per percent, and never more than 4 per second.
        let pct = have * 100 / total.max(1);
        let due = last_report.is_none_or(|at| at.elapsed() >= Duration::from_millis(250));
        if pct != told && due {
            told = pct;
            last_report = Some(Instant::now());
            let secs = started.elapsed().as_secs_f64();
            progress(Progress {
                done: have,
                total,
                bytes_per_sec: if secs > 0.5 {
                    (have - first) as f64 / secs
                } else {
                    0.0
                },
            });
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::models::catalog::{Engine, Tier};

    /// Serves `bytes`; optionally fails after `cut` bytes, or ignores ranges.
    pub(crate) struct FakeServer {
        pub bytes: Vec<u8>,
        pub cut: Mutex<Option<usize>>,
        pub honour_range: bool,
        pub requests: Mutex<Vec<u64>>,
    }

    impl FakeServer {
        pub(crate) fn new(bytes: Vec<u8>) -> Self {
            Self {
                bytes,
                cut: Mutex::new(None),
                honour_range: true,
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    /// Gives its bytes in small chunks, then an error when `fail` is set.
    struct Chunks {
        data: Vec<u8>,
        at: usize,
        fail: bool,
    }

    impl Read for Chunks {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.at >= self.data.len() {
                return if self.fail {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::ConnectionReset,
                        "cut",
                    ))
                } else {
                    Ok(0)
                };
            }
            let n = buf.len().min(7).min(self.data.len() - self.at);
            buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
    }

    impl Fetch for FakeServer {
        fn open(&self, _url: &str, from: u64) -> Result<Body, DownloadError> {
            self.requests.lock().expect("lock").push(from);
            let start = if self.honour_range { from as usize } else { 0 };
            let cut = self.cut.lock().expect("lock").take();
            let end = cut.map_or(self.bytes.len(), |c| c.min(self.bytes.len()));
            Ok(Body {
                start: start as u64,
                reader: Box::new(Chunks {
                    data: self.bytes[start.min(end)..end].to_vec(),
                    at: 0,
                    fail: cut.is_some(),
                }),
            })
        }
    }

    #[test]
    fn messages_follow_the_interface_language() {
        use crate::i18n::{with_lang, Lang};
        assert_eq!(DownloadError::Cancelled.message(), "Descarga en pausa.");
        with_lang(Lang::En, || {
            assert_eq!(DownloadError::Cancelled.message(), "Download paused.");
            assert_eq!(
                DownloadError::Http(503).to_string(),
                "unexpected server response (503)"
            );
            let progress = Progress {
                done: 0,
                total: 0,
                bytes_per_sec: 0.0,
            };
            assert!(progress.detail().contains(" of "), "{}", progress.detail());
        });
    }

    pub(crate) fn model_for(bytes: &[u8]) -> CatalogModel {
        let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
        CatalogModel {
            id: "test",
            name: "Test",
            name_en: "Test",
            about: "",
            about_en: "",
            engine: Engine::WhisperCpp,
            tier: Tier::Light,
            repo: "owner/repo",
            commit: "0000000000000000000000000000000000000000",
            file: "ggml-test.bin",
            bytes: bytes.len() as u64,
            sha256: Box::leak(hex(digest.as_ref()).into_boxed_str()),
            license: "mit",
            min_ram: 0,
        }
    }

    fn data() -> Vec<u8> {
        (0..10_000u32).map(|i| (i * 31 % 251) as u8).collect()
    }

    fn plenty(_: &Path) -> Option<u64> {
        Some(u64::MAX / 2)
    }

    fn run(
        server: &dyn Fetch,
        store: &ModelStore,
        model: &CatalogModel,
        cancel: &AtomicBool,
    ) -> Result<PathBuf, DownloadError> {
        download(server, store, model, &plenty, &mut |_| {}, cancel)
    }

    #[test]
    fn a_download_is_verified_and_moved_into_place() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().join("models"), vec![]);
        let bytes = data();
        let model = model_for(&bytes);
        let server = FakeServer::new(bytes.clone());
        let mut reports = Vec::new();
        let path = download(
            &server,
            &store,
            &model,
            &plenty,
            &mut |p| reports.push(p),
            &AtomicBool::new(false),
        )
        .expect("download");
        assert_eq!(path, store.target(&model));
        assert_eq!(std::fs::read(&path).expect("read"), bytes);
        assert!(!store.part(&model).exists());
        assert!(reports.len() <= 102, "{} reports", reports.len());
        assert_eq!(reports.last().map(|p| p.done), Some(model.bytes));
        // Installed: a second call does not touch the network.
        run(&server, &store, &model, &AtomicBool::new(false)).expect("again");
        assert_eq!(server.requests.lock().expect("lock").len(), 1);
    }

    #[test]
    fn an_interrupted_download_resumes_from_where_it_stopped() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().to_path_buf(), vec![]);
        let bytes = data();
        let model = model_for(&bytes);
        let server = FakeServer::new(bytes.clone());
        *server.cut.lock().expect("lock") = Some(4_000);
        let first = run(&server, &store, &model, &AtomicBool::new(false));
        assert_eq!(first, Err(DownloadError::Offline));
        assert_eq!(store.partial_bytes(&model), 4_000);
        let path = run(&server, &store, &model, &AtomicBool::new(false)).expect("resume");
        assert_eq!(std::fs::read(path).expect("read"), bytes);
        assert_eq!(*server.requests.lock().expect("lock"), [0, 4_000]);
    }

    #[test]
    fn a_server_that_ignores_the_range_restarts_the_file() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().to_path_buf(), vec![]);
        let bytes = data();
        let model = model_for(&bytes);
        std::fs::write(store.part(&model), &bytes[..3_000]).expect("part");
        let mut server = FakeServer::new(bytes.clone());
        server.honour_range = false;
        let path = run(&server, &store, &model, &AtomicBool::new(false)).expect("restart");
        assert_eq!(std::fs::read(path).expect("read"), bytes);
    }

    #[test]
    fn a_cancelled_download_keeps_its_part_for_later() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().to_path_buf(), vec![]);
        let bytes = data();
        let model = model_for(&bytes);
        let server = FakeServer::new(bytes.clone());
        let cancel = AtomicBool::new(false);
        let mut seen = 0;
        let result = download(
            &server,
            &store,
            &model,
            &plenty,
            &mut |p| {
                seen += 1;
                if p.done > 0 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            &cancel,
        );
        assert_eq!(result, Err(DownloadError::Cancelled));
        assert!(seen >= 1);
        assert!(store.partial_bytes(&model) > 0);
        assert!(!store.is_installed(&model));
        run(&server, &store, &model, &AtomicBool::new(false)).expect("resume");
        assert!(store.is_installed(&model));
    }

    #[test]
    fn a_wrong_file_is_deleted() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().to_path_buf(), vec![]);
        let bytes = data();
        let model = model_for(&bytes);
        let mut other = bytes.clone();
        other[5_000] ^= 0xff;
        let result = run(
            &FakeServer::new(other),
            &store,
            &model,
            &AtomicBool::new(false),
        );
        assert_eq!(result, Err(DownloadError::Corrupt));
        let longer = [bytes.clone(), vec![1]].concat();
        let result = run(
            &FakeServer::new(longer),
            &store,
            &model,
            &AtomicBool::new(false),
        );
        assert_eq!(result, Err(DownloadError::Corrupt));
        let shorter = bytes[..9_000].to_vec();
        let result = run(
            &FakeServer::new(shorter),
            &store,
            &model,
            &AtomicBool::new(false),
        );
        assert_eq!(result, Err(DownloadError::Corrupt));
        assert!(!store.part(&model).exists());
        assert!(!store.target(&model).exists());
    }

    #[test]
    fn a_corrupt_partial_file_fails_the_check_and_is_removed() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().to_path_buf(), vec![]);
        let bytes = data();
        let model = model_for(&bytes);
        std::fs::write(store.part(&model), vec![0u8; 2_000]).expect("part");
        let result = run(
            &FakeServer::new(bytes),
            &store,
            &model,
            &AtomicBool::new(false),
        );
        assert_eq!(result, Err(DownloadError::Corrupt));
        assert_eq!(store.partial_bytes(&model), 0);
    }

    #[test]
    fn a_complete_part_is_verified_without_downloading() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().to_path_buf(), vec![]);
        let bytes = data();
        let model = model_for(&bytes);
        std::fs::write(store.part(&model), &bytes).expect("part");
        run(&NoNetworkServer, &store, &model, &AtomicBool::new(false)).expect("verified");
        assert!(store.is_installed(&model));
    }

    struct NoNetworkServer;
    impl Fetch for NoNetworkServer {
        fn open(&self, url: &str, from: u64) -> Result<Body, DownloadError> {
            NoNetwork.open(url, from)
        }
    }

    #[test]
    fn without_room_nothing_is_written() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().join("models"), vec![]);
        let bytes = data();
        let model = model_for(&bytes);
        let server = FakeServer::new(bytes);
        let result = download(
            &server,
            &store,
            &model,
            &|_: &Path| Some(1_000),
            &mut |_| {},
            &AtomicBool::new(false),
        );
        assert_eq!(
            result,
            Err(DownloadError::NoSpace {
                needed: model.bytes + SPACE_MARGIN,
                free: 1_000
            })
        );
        assert!(server.requests.lock().expect("lock").is_empty());
        assert_eq!(store.partial_bytes(&model), 0);
        let message = result.err().map(|e| e.message()).unwrap_or_default();
        assert!(
            message.starts_with("No hay espacio suficiente"),
            "{message}"
        );
    }

    #[test]
    fn offline_is_reported_and_resumable() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().to_path_buf(), vec![]);
        let model = model_for(&data());
        let result = run_with(&NoNetworkServer, &store, &model);
        assert_eq!(result, Err(DownloadError::Offline));
        assert!(DownloadError::Offline.resumable());
        assert!(!DownloadError::Corrupt.resumable());
    }

    fn run_with(
        fetch: &dyn Fetch,
        store: &ModelStore,
        model: &CatalogModel,
    ) -> Result<PathBuf, DownloadError> {
        download(
            fetch,
            store,
            model,
            &plenty,
            &mut |_| {},
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn progress_reads_in_plain_words() {
        let p = Progress {
            done: 258_000_000,
            total: 574_041_195,
            bytes_per_sec: 12_000_000.0,
        };
        assert_eq!(p.label(), "44 % · 258 MB de 574 MB · 12 MB/s · quedan 27 s");
        let start = Progress {
            done: 0,
            total: 574_041_195,
            bytes_per_sec: 0.0,
        };
        assert_eq!(start.remaining_secs(), None);
        assert_eq!(start.label(), "0 % · 0 KB de 574 MB");
        assert_eq!(format_duration(59), "59 s");
        assert_eq!(format_duration(61), "2 min");
        assert_eq!(format_duration(3_900), "1 h 5 min");
    }
}
