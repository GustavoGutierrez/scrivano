//! Where model files live and which ones are installed.
//!
//! Downloads go to one shared folder:
//! - inside the snap, `$SNAP_USER_COMMON/models` (`~/snap/scrivano/common/models`), which
//!   every revision shares, so a store update never copies or loses gigabytes;
//! - on Linux otherwise, `$XDG_DATA_HOME/scrivano/models` (`~/.local/share/scrivano/models`);
//! - on Windows and macOS, the platform data folder (`…/Scrivano/models`).
//!
//! Older versions kept the model elsewhere (`$SNAP_USER_DATA/models`, `models/` next to
//! the program or in the working folder). Those files are still found and used in place:
//! nothing is copied automatically.

use std::path::{Path, PathBuf};

use super::catalog::{self, CatalogModel, ModelKind};

/// Suffix of a download in progress (kept to resume it).
pub const PART_SUFFIX: &str = ".part";

/// The models folder and the older places to look in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelStore {
    dir: PathBuf,
    legacy: Vec<PathBuf>,
}

impl ModelStore {
    /// A store downloading to `dir` that also finds models in `legacy` folders.
    pub fn new(dir: PathBuf, legacy: Vec<PathBuf>) -> Self {
        let legacy = legacy.into_iter().filter(|d| *d != dir).collect();
        Self { dir, legacy }
    }

    /// The store of this installation (environment, platform folders).
    pub fn from_env() -> Self {
        let get = |key: &str| std::env::var(key).ok();
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(Path::to_path_buf));
        Self::new(
            default_dir(get, platform_data_dir()),
            legacy_dirs(get, exe_dir.as_deref()),
        )
    }

    /// The folder downloads go to.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Older folders searched for already installed models.
    pub fn legacy_dirs(&self) -> &[PathBuf] {
        &self.legacy
    }

    /// Where `model` is stored once downloaded.
    pub fn target(&self, model: &CatalogModel) -> PathBuf {
        self.dir.join(model.file)
    }

    /// The partial download of `model`.
    pub fn part(&self, model: &CatalogModel) -> PathBuf {
        self.dir.join(format!("{}{PART_SUFFIX}", model.file))
    }

    /// Bytes of `model` already downloaded (0 when there is no partial file).
    pub fn partial_bytes(&self, model: &CatalogModel) -> u64 {
        std::fs::metadata(self.part(model)).map_or(0, |m| m.len())
    }

    /// The installed file of `model`: in the models folder, else in an older folder.
    /// Only a file of exactly the expected size counts (a cut copy does not).
    pub fn locate(&self, model: &CatalogModel) -> Option<PathBuf> {
        std::iter::once(&self.dir)
            .chain(&self.legacy)
            .map(|dir| dir.join(model.file))
            .find(|path| {
                std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == model.bytes)
            })
    }

    pub fn is_installed(&self, model: &CatalogModel) -> bool {
        self.locate(model).is_some()
    }

    /// Installed models of `kind`, in catalog order.
    pub fn installed(&self, kind: ModelKind) -> Vec<(&'static CatalogModel, PathBuf)> {
        catalog::of_kind(kind)
            .filter_map(|m| self.locate(m).map(|path| (m, path)))
            .collect()
    }

    /// The best installed speech model (recommended first), if any.
    pub fn best_speech(&self) -> Option<PathBuf> {
        let mut found = self.installed(ModelKind::Speech);
        found.sort_by_key(|(m, _)| catalog::speech_preference(m));
        found.into_iter().next().map(|(_, path)| path)
    }

    /// The speech model to use: `saved` while its file exists, else the best installed
    /// one, else where the recommended one will be downloaded.
    pub fn choose_speech_model(&self, saved: &Path) -> PathBuf {
        if saved.is_file() {
            return saved.to_path_buf();
        }
        self.best_speech()
            .unwrap_or_else(|| self.target(catalog::recommended(ModelKind::Speech)))
    }

    /// whisper.cpp files people added themselves (`ggml-*.bin` not in the catalog), in
    /// every folder, sorted by name.
    pub fn other_speech_files(&self) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::iter::once(&self.dir)
            .chain(&self.legacy)
            .filter_map(|dir| std::fs::read_dir(dir).ok())
            .flat_map(|entries| entries.flatten().map(|e| e.path()))
            .filter(|path| {
                path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    n.starts_with("ggml-") && n.ends_with(".bin") && catalog::by_file(n).is_none()
                })
            })
            .filter(|path| path.is_file())
            .collect();
        found.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
        found.dedup_by(|a, b| a.file_name() == b.file_name());
        found
    }

    /// Deletes `model` (its installed file wherever it is, and any partial download).
    ///
    /// # Errors
    /// A file exists but cannot be deleted.
    pub fn remove(&self, model: &CatalogModel) -> std::io::Result<()> {
        if let Some(path) = self.locate(model) {
            remove_if_present(&path)?;
        }
        remove_if_present(&self.part(model))
    }
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The platform's per-user data folder (`None` when unknown).
fn platform_data_dir() -> Option<PathBuf> {
    if cfg!(target_os = "windows") {
        dirs::data_local_dir()
    } else {
        dirs::data_dir()
    }
}

/// Folder name under the data folder: lowercase on Linux (XDG custom), capitalised
/// elsewhere.
const APP_DIR: &str = if cfg!(any(target_os = "windows", target_os = "macos")) {
    "Scrivano"
} else {
    "scrivano"
};

/// The downloads folder for these environment variables and platform data folder.
pub fn default_dir(get: impl Fn(&str) -> Option<String>, data_dir: Option<PathBuf>) -> PathBuf {
    let non_empty = |key: &str| get(key).filter(|v| !v.trim().is_empty());
    if non_empty("SNAP").is_some() {
        if let Some(common) = non_empty("SNAP_USER_COMMON") {
            return PathBuf::from(common).join("models");
        }
        if let Some(env) = crate::snap_paths::SnapEnv::from_vars(&get) {
            return env.common_dir().join("models");
        }
    }
    if let Some(data) = non_empty("XDG_DATA_HOME").filter(|_| cfg!(target_os = "linux")) {
        return PathBuf::from(data).join(APP_DIR).join("models");
    }
    data_dir
        .or_else(|| non_empty("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR)
        .join("models")
}

/// Folders where older versions kept models: the snap revision folder, the folder
/// bundled in older snaps, `models/` in the working folder and next to the program.
pub fn legacy_dirs(get: impl Fn(&str) -> Option<String>, exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let non_empty = |key: &str| get(key).filter(|v| !v.trim().is_empty());
    let mut dirs = Vec::new();
    if let Some(data) = non_empty("SNAP_USER_DATA") {
        dirs.push(PathBuf::from(data).join("models"));
    }
    if let Some(snap) = non_empty("SNAP") {
        dirs.push(PathBuf::from(snap).join("models"));
    }
    dirs.push(PathBuf::from("models"));
    if let Some(exe) = exe_dir {
        dirs.push(exe.join("models"));
    }
    dirs.dedup();
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::catalog::by_id;

    fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn inside_the_snap_models_go_to_the_folder_shared_by_revisions() {
        let dir = default_dir(
            vars(&[
                ("SNAP", "/snap/scrivano/x4"),
                ("SNAP_USER_DATA", "/home/ana/snap/scrivano/x4"),
                ("SNAP_USER_COMMON", "/home/ana/snap/scrivano/common"),
                ("HOME", "/home/ana/snap/scrivano/x4"),
            ]),
            Some(PathBuf::from("/home/ana/snap/scrivano/x4/.local/share")),
        );
        assert_eq!(dir, PathBuf::from("/home/ana/snap/scrivano/common/models"));
        // Without SNAP_USER_COMMON it is derived from the revision folder.
        let derived = default_dir(
            vars(&[
                ("SNAP", "/snap/scrivano/x4"),
                ("SNAP_NAME", "scrivano"),
                ("SNAP_USER_DATA", "/home/ana/snap/scrivano/x4"),
            ]),
            None,
        );
        assert_eq!(
            derived,
            PathBuf::from("/home/ana/snap/scrivano/common/models")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn outside_the_snap_models_go_to_the_xdg_data_folder() {
        let dir = default_dir(
            vars(&[("XDG_DATA_HOME", "/home/ana/.datos"), ("HOME", "/home/ana")]),
            Some(PathBuf::from("/home/ana/.local/share")),
        );
        assert_eq!(dir, PathBuf::from("/home/ana/.datos/scrivano/models"));
        let dir = default_dir(
            vars(&[("HOME", "/home/ana")]),
            Some(PathBuf::from("/home/ana/.local/share")),
        );
        assert_eq!(dir, PathBuf::from("/home/ana/.local/share/scrivano/models"));
        let no_platform = default_dir(vars(&[("HOME", "/home/ana")]), None);
        assert_eq!(
            no_platform,
            PathBuf::from("/home/ana/.local/share/scrivano/models")
        );
    }

    #[test]
    fn older_folders_are_still_searched() {
        let dirs = legacy_dirs(
            vars(&[
                ("SNAP", "/snap/scrivano/x4"),
                ("SNAP_USER_DATA", "/home/ana/snap/scrivano/x4"),
            ]),
            Some(Path::new("/snap/scrivano/x4")),
        );
        assert_eq!(
            dirs,
            [
                PathBuf::from("/home/ana/snap/scrivano/x4/models"),
                PathBuf::from("/snap/scrivano/x4/models"),
                PathBuf::from("models"),
                PathBuf::from("/snap/scrivano/x4/models"),
            ]
        );
        assert_eq!(legacy_dirs(vars(&[]), None), [PathBuf::from("models")]);
    }

    fn sized(path: &Path, len: u64) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        let file = std::fs::File::create(path).expect("create");
        file.set_len(len).expect("len");
    }

    #[test]
    fn a_model_counts_as_installed_only_with_its_exact_size() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().join("common"), vec![]);
        let small = by_id("whisper-small-q5_1").expect("small");
        assert!(!store.is_installed(small));
        sized(&store.target(small), small.bytes - 1);
        assert!(!store.is_installed(small), "a cut file is not installed");
        sized(&store.target(small), small.bytes);
        assert_eq!(store.locate(small), Some(store.target(small)));
        assert_eq!(store.installed(ModelKind::Speech).len(), 1);
        assert!(store.installed(ModelKind::Text).is_empty());
    }

    #[test]
    fn a_legacy_model_is_used_in_place_and_turbo_is_preferred() {
        let tmp = tempfile::tempdir().expect("tmp");
        let old = tmp.path().join("snap/scrivano/x4/models");
        let store = ModelStore::new(tmp.path().join("common"), vec![old.clone()]);
        let medium = by_id("whisper-medium-q5_0").expect("medium");
        sized(&old.join(medium.file), medium.bytes);
        assert_eq!(store.locate(medium), Some(old.join(medium.file)));
        assert_eq!(store.best_speech(), Some(old.join(medium.file)));
        let turbo = by_id("whisper-large-v3-turbo-q5_0").expect("turbo");
        sized(&store.target(turbo), turbo.bytes);
        assert_eq!(store.best_speech(), Some(store.target(turbo)));
    }

    #[test]
    fn the_saved_model_wins_while_it_exists() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().join("common"), vec![]);
        let turbo = by_id("whisper-large-v3-turbo-q5_0").expect("turbo");
        // Nothing installed: where the recommended one will be.
        assert_eq!(
            store.choose_speech_model(Path::new("")),
            store.target(turbo)
        );
        let custom = tmp.path().join("ggml-large-v3.bin");
        sized(&custom, 10);
        assert_eq!(store.choose_speech_model(&custom), custom);
        let small = by_id("whisper-small-q5_1").expect("small");
        sized(&store.target(small), small.bytes);
        assert_eq!(
            store.choose_speech_model(&tmp.path().join("gone.bin")),
            store.target(small)
        );
    }

    #[test]
    fn other_whisper_files_are_listed_once() {
        let tmp = tempfile::tempdir().expect("tmp");
        let old = tmp.path().join("old");
        let store = ModelStore::new(tmp.path().join("new"), vec![old.clone()]);
        sized(&store.dir().join("ggml-large-v3.bin"), 10);
        sized(&old.join("ggml-large-v3.bin"), 10);
        sized(&old.join("ggml-base.en.bin"), 10);
        sized(&old.join("ggml-small-q5_1.bin"), 10);
        sized(&old.join("notes.txt"), 10);
        let names: Vec<_> = store
            .other_speech_files()
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names, ["ggml-base.en.bin", "ggml-large-v3.bin"]);
    }

    #[test]
    fn removing_deletes_the_file_and_the_partial_download() {
        let tmp = tempfile::tempdir().expect("tmp");
        let store = ModelStore::new(tmp.path().to_path_buf(), vec![]);
        let small = by_id("whisper-small-q5_1").expect("small");
        sized(&store.target(small), small.bytes);
        sized(&store.part(small), 5);
        assert_eq!(store.partial_bytes(small), 5);
        store.remove(small).expect("remove");
        assert!(!store.is_installed(small));
        assert_eq!(store.partial_bytes(small), 0);
        store.remove(small).expect("removing twice is fine");
    }

    #[test]
    fn the_download_folder_is_not_listed_as_legacy() {
        let store = ModelStore::new(PathBuf::from("models"), vec![PathBuf::from("models")]);
        assert!(store.legacy_dirs().is_empty());
    }
}
