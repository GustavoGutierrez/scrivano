//! Downloads in the background for the UI: one thread per model being downloaded,
//! progress and cancel shared with the UI, and a cached view of what is installed so
//! drawing a frame never touches the disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use super::catalog::{CatalogModel, CATALOG};
use super::download::{download, DownloadError, Fetch, FreeSpace, Progress};
use super::store::ModelStore;

/// What the UI shows for one catalog model.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelState {
    Installed(PathBuf),
    Downloading(Progress),
    /// Stopped part-way (cancelled, offline or interrupted): it can continue.
    Paused {
        done: u64,
        total: u64,
    },
    NotDownloaded,
}

struct Job {
    model: &'static CatalogModel,
    progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
    done: Receiver<Result<PathBuf, DownloadError>>,
}

/// Starts, follows and cancels model downloads.
pub struct DownloadManager {
    store: ModelStore,
    fetch: Arc<dyn Fetch>,
    free_space: Arc<FreeSpace>,
    notify: Arc<dyn Fn() + Send + Sync>,
    jobs: HashMap<&'static str, Job>,
    errors: HashMap<&'static str, DownloadError>,
    installed: HashMap<&'static str, PathBuf>,
    partial: HashMap<&'static str, u64>,
    free: Option<u64>,
}

impl DownloadManager {
    /// `notify` is called from the download threads when something changed (repaint).
    pub fn new(
        store: ModelStore,
        fetch: Arc<dyn Fetch>,
        free_space: Arc<FreeSpace>,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let mut manager = Self {
            store,
            fetch,
            free_space,
            notify,
            jobs: HashMap::new(),
            errors: HashMap::new(),
            installed: HashMap::new(),
            partial: HashMap::new(),
            free: None,
        };
        manager.refresh();
        manager
    }

    pub fn store(&self) -> &ModelStore {
        &self.store
    }

    /// Reads the disk again (installed files, partial downloads, free space).
    pub fn refresh(&mut self) {
        self.installed = CATALOG
            .iter()
            .filter_map(|m| self.store.locate(m).map(|path| (m.id, path)))
            .collect();
        self.partial = CATALOG
            .iter()
            .map(|m| (m.id, self.store.partial_bytes(m)))
            .filter(|(_, bytes)| *bytes > 0)
            .collect();
        self.free = (self.free_space)(self.store.dir());
    }

    /// Free bytes where models are stored (as of the last refresh).
    pub fn free_bytes(&self) -> Option<u64> {
        self.free
    }

    pub fn state(&self, model: &CatalogModel) -> ModelState {
        if let Some(job) = self.jobs.get(model.id) {
            return ModelState::Downloading(job.progress.lock().map_or(
                Progress {
                    done: 0,
                    total: model.bytes,
                    bytes_per_sec: 0.0,
                },
                |p| *p,
            ));
        }
        if let Some(path) = self.installed.get(model.id) {
            return ModelState::Installed(path.clone());
        }
        match self.partial.get(model.id) {
            Some(done) => ModelState::Paused {
                done: *done,
                total: model.bytes,
            },
            None => ModelState::NotDownloaded,
        }
    }

    pub fn installed_path(&self, model: &CatalogModel) -> Option<&Path> {
        self.installed.get(model.id).map(PathBuf::as_path)
    }

    /// The last failure of `model` (cleared when it starts again).
    pub fn error(&self, model: &CatalogModel) -> Option<&DownloadError> {
        self.errors.get(model.id)
    }

    pub fn is_downloading(&self, model: &CatalogModel) -> bool {
        self.jobs.contains_key(model.id)
    }

    pub fn any_downloading(&self) -> bool {
        !self.jobs.is_empty()
    }

    /// Starts (or continues) downloading `model` in the background.
    pub fn start(&mut self, model: &'static CatalogModel) {
        if self.jobs.contains_key(model.id) || self.installed.contains_key(model.id) {
            return;
        }
        self.errors.remove(model.id);
        let done = self.partial.get(model.id).copied().unwrap_or(0);
        let progress = Arc::new(Mutex::new(Progress {
            done,
            total: model.bytes,
            bytes_per_sec: 0.0,
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (store, fetch, free_space, notify) = (
            self.store.clone(),
            self.fetch.clone(),
            self.free_space.clone(),
            self.notify.clone(),
        );
        let (shared, stop) = (progress.clone(), cancel.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("download-{}", model.id))
            .spawn(move || {
                let result = download(
                    fetch.as_ref(),
                    &store,
                    model,
                    free_space.as_ref(),
                    &mut |p| {
                        if let Ok(mut slot) = shared.lock() {
                            *slot = p;
                        }
                        notify();
                    },
                    &stop,
                );
                let _ = tx.send(result);
                notify();
            });
        match spawned {
            Ok(_) => {
                self.jobs.insert(
                    model.id,
                    Job {
                        model,
                        progress,
                        cancel,
                        done: rx,
                    },
                );
            }
            Err(e) => {
                eprintln!("[models] no se pudo iniciar la descarga: {e}");
                self.errors
                    .insert(model.id, DownloadError::Io(e.to_string()));
            }
        }
    }

    /// Stops the download of `model` (its partial file stays to continue later).
    pub fn cancel(&self, model: &CatalogModel) {
        if let Some(job) = self.jobs.get(model.id) {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Stops every download (closing the app).
    pub fn cancel_all(&self) {
        for job in self.jobs.values() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Collects finished downloads. Returns the models installed since the last call.
    pub fn poll(&mut self) -> Vec<(&'static CatalogModel, PathBuf)> {
        let mut finished = Vec::new();
        let mut installed = Vec::new();
        for (id, job) in &self.jobs {
            match job.done.try_recv() {
                Ok(result) => finished.push((*id, job.model, result)),
                Err(TryRecvError::Disconnected) => finished.push((
                    *id,
                    job.model,
                    Err(DownloadError::Io(
                        crate::tr!(es: "hilo terminado", en: "thread ended").into(),
                    )),
                )),
                Err(TryRecvError::Empty) => {}
            }
        }
        if finished.is_empty() {
            return installed;
        }
        for (id, model, result) in finished {
            self.jobs.remove(id);
            match result {
                Ok(path) => installed.push((model, path)),
                Err(DownloadError::Cancelled) => {}
                Err(e) => {
                    eprintln!("[models] descarga de {id}: {e}");
                    self.errors.insert(id, e);
                }
            }
        }
        self.refresh();
        installed
    }

    /// Deletes `model` from disk.
    ///
    /// # Errors
    /// The file cannot be deleted.
    pub fn remove(&mut self, model: &CatalogModel) -> std::io::Result<()> {
        if self.jobs.contains_key(model.id) {
            return Ok(());
        }
        let result = self.store.remove(model);
        self.errors.remove(model.id);
        self.refresh();
        result
    }
}

impl Drop for DownloadManager {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::models::catalog::by_id;
    use crate::models::download::tests::FakeServer;

    fn manager(dir: &Path, server: FakeServer) -> DownloadManager {
        DownloadManager::new(
            ModelStore::new(dir.to_path_buf(), vec![]),
            Arc::new(server),
            Arc::new(|_: &Path| Some(500_000_000_000)),
            Arc::new(|| {}),
        )
    }

    fn wait_until_idle(manager: &mut DownloadManager) -> Vec<(&'static CatalogModel, PathBuf)> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut installed = Vec::new();
        while manager.any_downloading() && Instant::now() < deadline {
            installed.extend(manager.poll());
            std::thread::sleep(Duration::from_millis(5));
        }
        installed
    }

    #[test]
    fn states_follow_the_disk() {
        let tmp = tempfile::tempdir().expect("tmp");
        let small = by_id("whisper-small-q5_1").expect("small");
        let mut m = manager(tmp.path(), FakeServer::new(vec![]));
        assert_eq!(m.state(small), ModelState::NotDownloaded);
        std::fs::write(m.store().part(small), [0u8; 10]).expect("part");
        m.refresh();
        assert_eq!(
            m.state(small),
            ModelState::Paused {
                done: 10,
                total: small.bytes
            }
        );
        let file = std::fs::File::create(m.store().target(small)).expect("file");
        file.set_len(small.bytes).expect("len");
        m.refresh();
        assert_eq!(
            m.state(small),
            ModelState::Installed(m.store().target(small))
        );
        assert_eq!(m.free_bytes(), Some(500_000_000_000));
        m.remove(small).expect("remove");
        assert_eq!(m.state(small), ModelState::NotDownloaded);
    }

    #[test]
    fn a_finished_download_is_handed_over_once() {
        let tmp = tempfile::tempdir().expect("tmp");
        let bytes: Vec<u8> = (0..5_000u32).map(|i| (i % 253) as u8).collect();
        let model: &'static CatalogModel =
            Box::leak(Box::new(crate::models::download::tests::model_for(&bytes)));
        let mut m = manager(tmp.path(), FakeServer::new(bytes.clone()));
        m.start(model);
        let installed = wait_until_idle(&mut m);
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].1, m.store().target(model));
        assert_eq!(std::fs::read(&installed[0].1).expect("read"), bytes);
        assert!(m.poll().is_empty());
    }

    #[test]
    fn a_wrong_download_is_reported_once_finished() {
        let tmp = tempfile::tempdir().expect("tmp");
        let small = by_id("whisper-small-q5_1").expect("small");
        let mut m = manager(tmp.path(), FakeServer::new(vec![1, 2, 3]));
        m.start(small);
        assert!(m.is_downloading(small));
        assert!(matches!(m.state(small), ModelState::Downloading(_)));
        let installed = wait_until_idle(&mut m);
        assert!(installed.is_empty());
        assert_eq!(m.error(small), Some(&DownloadError::Corrupt));
        assert_eq!(m.state(small), ModelState::NotDownloaded);
    }

    #[test]
    fn a_cancelled_download_pauses_without_an_error() {
        let tmp = tempfile::tempdir().expect("tmp");
        let small = by_id("whisper-small-q5_1").expect("small");
        // A large body so the download is still running when it is cancelled.
        let mut m = manager(tmp.path(), FakeServer::new(vec![0u8; 50_000_000]));
        m.start(small);
        m.cancel(small);
        wait_until_idle(&mut m);
        assert_eq!(m.error(small), None);
        assert!(!m.is_downloading(small));
    }
}
