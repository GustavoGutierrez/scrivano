//! Paths inside the snap's per-revision data folder (`~/snap/<name>/<revision>/…`).
//!
//! Inside a strict snap `$HOME` is `$SNAP_USER_DATA`, a folder named after the
//! revision (`~/snap/scrivano/14`, `~/snap/scrivano/x4`…). On every refresh snapd
//! copies it to the new revision's folder and, later, deletes the old one; AppArmor
//! only lets the app write to the CURRENT revision's folder. Any absolute path saved
//! while running revision 14 (settings, database rows) therefore breaks after the next
//! store update: writes fail and files look missing although they were copied.
//!
//! We keep storing the real paths (writing through `~/snap/<name>/current/…` would not
//! help: AppArmor resolves the `current` symlink and judges the real revision folder)
//! and instead rebase every stored path on load with [`rebase_snap_revision_path`].
//! `~/snap/<name>/common` is shared by all revisions and is never rewritten.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

/// The snap environment that decides how stored paths are rebased.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapEnv {
    /// The person's real home (`$SNAP_REAL_HOME`), not the snap's `$HOME`.
    pub real_home: PathBuf,
    /// Folder name under `~/snap` (`$SNAP_INSTANCE_NAME`, else `$SNAP_NAME`).
    pub name: String,
    /// The current revision's writable data folder (`$SNAP_USER_DATA`).
    pub user_data: PathBuf,
}

impl SnapEnv {
    /// Reads the snap variables; `None` outside a snap (then nothing is rebased).
    pub fn from_env() -> Option<Self> {
        Self::from_vars(|key| std::env::var(key).ok())
    }

    /// [`SnapEnv::from_env`] with an injected variable lookup (tests).
    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let non_empty = |key: &str| get(key).filter(|v| !v.trim().is_empty());
        non_empty("SNAP")?;
        let user_data = PathBuf::from(non_empty("SNAP_USER_DATA")?);
        let name = non_empty("SNAP_INSTANCE_NAME").or_else(|| non_empty("SNAP_NAME"))?;
        // `$SNAP_USER_DATA` is `<real home>/snap/<name>/<revision>`.
        let real_home = non_empty("SNAP_REAL_HOME")
            .map(PathBuf::from)
            .or_else(|| user_data.ancestors().nth(3).map(Path::to_path_buf))?;
        Some(Self {
            real_home,
            name,
            user_data,
        })
    }

    /// `<real home>/snap/<name>`: the parent of every revision folder.
    pub fn snap_dir(&self) -> PathBuf {
        self.real_home.join("snap").join(&self.name)
    }

    /// `<real home>/snap/<name>/common`, shared by all revisions.
    pub fn common_dir(&self) -> PathBuf {
        self.snap_dir().join("common")
    }
}

/// If `path` is inside a revision folder of this snap (`<home>/snap/<name>/<rev>/rest`,
/// any `<rev>` but `common`) that is not the current `$SNAP_USER_DATA`, returns
/// `$SNAP_USER_DATA/rest`. Any other path (the current revision, `common`, paths outside
/// the snap folder, relative paths) is returned unchanged.
pub fn rebase_snap_revision_path(path: &Path, env: &SnapEnv) -> PathBuf {
    rebased(path, env).unwrap_or_else(|| path.to_path_buf())
}

/// [`rebase_snap_revision_path`] that returns `None` when nothing changes.
pub fn rebased(path: &Path, env: &SnapEnv) -> Option<PathBuf> {
    if path.starts_with(&env.user_data) {
        return None;
    }
    let rest = path.strip_prefix(env.snap_dir()).ok()?;
    let mut parts = rest.components();
    let revision = match parts.next()? {
        Component::Normal(revision) => revision,
        _ => return None,
    };
    if revision == OsStr::new("common") {
        return None;
    }
    let target = env.user_data.join(parts.as_path());
    (target != path).then_some(target)
}

/// [`rebased`] on text (database columns, settings values).
pub fn rebased_str(text: &str, env: &SnapEnv) -> Option<String> {
    rebased(Path::new(text), env).map(|p| p.to_string_lossy().into_owned())
}

/// Read-time fallback for a stored path: when it does not exist but its rebased form
/// (see [`rebase_snap_revision_path`]) does, returns the rebased one. Outside a snap,
/// or for paths outside the snap folder, the text comes back untouched (no disk access).
pub fn resolve_stored_path(text: &str) -> String {
    match SnapEnv::from_env() {
        Some(env) => resolve_stored_path_in(text, &env),
        None => text.to_string(),
    }
}

/// [`resolve_stored_path`] with an explicit environment (tests).
pub fn resolve_stored_path_in(text: &str, env: &SnapEnv) -> String {
    match rebased_str(text, env) {
        Some(new) if !Path::new(text).exists() && Path::new(&new).exists() => new,
        _ => text.to_string(),
    }
}

/// Where a folder chosen for writing sits, as seen by a strict snap with the `home`
/// and `removable-media` plugs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapLocation {
    /// The app may write there (the snap's own data, visible home folders, external
    /// disks, document portal folders).
    Allowed,
    /// The snap rules block it: hidden folders of the home, or outside the home and
    /// the external disks.
    Blocked,
}

/// Plain explanation of [`SnapLocation::Blocked`] in the interface language.
pub fn snap_blocked_message() -> &'static str {
    crate::tr!(
        es: "Por las reglas de seguridad de Snap, Scrivano solo \
     puede guardar en carpetas de tu carpeta personal que no estén ocultas, o en discos \
     externos (/media).",
        en: "Because of Snap security rules, Scrivano can only save to folders in your home \
     folder that are not hidden, or to external disks (/media)."
    )
}

/// Classifies `path` (absolute) for a snap: the snap's current data and `common`
/// folders, non-hidden folders of the real home, external disks (`/media`, `/mnt`,
/// `/run/media`) and document portal folders are allowed; anything else is blocked.
pub fn classify_snap_location(path: &Path, env: &SnapEnv) -> SnapLocation {
    if path.starts_with(&env.user_data) || path.starts_with(env.common_dir()) {
        return SnapLocation::Allowed;
    }
    if is_document_portal_path(path) {
        return SnapLocation::Allowed;
    }
    if let Ok(rest) = path.strip_prefix(&env.real_home) {
        // Older revision folders are read-only for the running revision.
        if rest.starts_with(Path::new("snap").join(&env.name)) {
            return SnapLocation::Blocked;
        }
        let hidden = rest.components().any(|c| match c {
            Component::Normal(name) => name.to_string_lossy().starts_with('.'),
            _ => false,
        });
        return if hidden {
            SnapLocation::Blocked
        } else {
            SnapLocation::Allowed
        };
    }
    let external = ["/media", "/mnt", "/run/media"]
        .iter()
        .any(|root| path.starts_with(root) && path != Path::new(root));
    if external {
        SnapLocation::Allowed
    } else {
        SnapLocation::Blocked
    }
}

/// `true` for folders served by the document portal (`/run/user/<uid>/doc/…`): what
/// the desktop file chooser hands to sandboxed apps for places they cannot reach.
pub fn is_document_portal_path(path: &Path) -> bool {
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::RootDir))
        && parts.next() == Some(Component::Normal(OsStr::new("run")))
        && parts.next() == Some(Component::Normal(OsStr::new("user")))
        && matches!(parts.next(), Some(Component::Normal(uid))
            if uid.to_string_lossy().chars().all(|c| c.is_ascii_digit()))
        && parts.next() == Some(Component::Normal(OsStr::new("doc")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> SnapEnv {
        SnapEnv {
            real_home: PathBuf::from("/home/ana"),
            name: "scrivano".into(),
            user_data: PathBuf::from("/home/ana/snap/scrivano/x4"),
        }
    }

    fn rebase(path: &str) -> PathBuf {
        rebase_snap_revision_path(Path::new(path), &env())
    }

    #[test]
    fn per_recording_folder_paths_are_rebased_and_keep_their_layout() {
        let old = "/home/ana/snap/scrivano/14/Scrivano/2026-12-13_1405_k3f9x2/transcript.txt";
        let rebased = rebase(old);
        assert_eq!(
            rebased,
            PathBuf::from(
                "/home/ana/snap/scrivano/x4/Scrivano/2026-12-13_1405_k3f9x2/transcript.txt"
            )
        );
        assert_eq!(
            crate::recording_folder::mix_path_for_transcript(&rebased.to_string_lossy()),
            PathBuf::from(
                "/home/ana/snap/scrivano/x4/Scrivano/2026-12-13_1405_k3f9x2/recording.wav"
            )
        );
        let common = "/home/ana/snap/scrivano/common/Scrivano/2026-12-13_1405_k3f9x2/mic_0000.wav";
        assert_eq!(rebase(common), PathBuf::from(common));
    }

    #[test]
    fn an_old_numbered_revision_moves_to_the_current_one() {
        assert_eq!(
            rebase("/home/ana/snap/scrivano/14/Scrivano/recordings/a.txt"),
            PathBuf::from("/home/ana/snap/scrivano/x4/Scrivano/recordings/a.txt")
        );
    }

    #[test]
    fn an_old_local_revision_and_the_current_symlink_move_too() {
        assert_eq!(
            rebase("/home/ana/snap/scrivano/x3/models/m.bin"),
            PathBuf::from("/home/ana/snap/scrivano/x4/models/m.bin")
        );
        assert_eq!(
            rebase("/home/ana/snap/scrivano/current/Scrivano"),
            PathBuf::from("/home/ana/snap/scrivano/x4/Scrivano")
        );
    }

    #[test]
    fn the_revision_folder_itself_and_trailing_slashes_are_rebased() {
        assert_eq!(
            rebase("/home/ana/snap/scrivano/14"),
            PathBuf::from("/home/ana/snap/scrivano/x4")
        );
        assert_eq!(
            rebase("/home/ana/snap/scrivano/14/Scrivano/recordings/"),
            PathBuf::from("/home/ana/snap/scrivano/x4/Scrivano/recordings")
        );
    }

    #[test]
    fn current_common_and_outside_paths_are_untouched() {
        for path in [
            "/home/ana/snap/scrivano/x4/Scrivano/a.wav",
            "/home/ana/snap/scrivano/common/a.wav",
            "/home/ana/Scrivano/recordings/a.wav",
            "/home/ana/snap/otra-app/14/a.wav",
            "/home/ana/snap/scrivano",
            "/media/ana/disco/a.wav",
            "relative/14/a.wav",
        ] {
            assert_eq!(rebase(path), PathBuf::from(path), "{path}");
            assert_eq!(rebased_str(path, &env()), None, "{path}");
        }
    }

    #[test]
    fn the_environment_is_read_only_inside_a_snap() {
        let vars = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(SnapEnv::from_vars(vars(&[("HOME", "/home/ana")])), None);
        assert_eq!(
            SnapEnv::from_vars(vars(&[
                ("SNAP_USER_DATA", "/home/ana/snap/scrivano/x4"),
                ("SNAP_NAME", "scrivano"),
            ])),
            None,
            "without $SNAP we are not inside a snap"
        );
        let inside = SnapEnv::from_vars(vars(&[
            ("SNAP", "/snap/scrivano/x4"),
            ("SNAP_USER_DATA", "/home/ana/snap/scrivano/x4"),
            ("SNAP_NAME", "scrivano"),
            ("SNAP_REAL_HOME", "/home/ana"),
        ]));
        assert_eq!(inside, Some(env()));
        let derived_home = SnapEnv::from_vars(vars(&[
            ("SNAP", "/snap/scrivano/x4"),
            ("SNAP_USER_DATA", "/home/ana/snap/scrivano/x4"),
            ("SNAP_NAME", "scrivano"),
        ]));
        assert_eq!(derived_home, Some(env()));
        let instance = SnapEnv::from_vars(vars(&[
            ("SNAP", "/snap/scrivano_beta/x1"),
            ("SNAP_USER_DATA", "/home/ana/snap/scrivano_beta/x1"),
            ("SNAP_NAME", "scrivano"),
            ("SNAP_INSTANCE_NAME", "scrivano_beta"),
            ("SNAP_REAL_HOME", "/home/ana"),
        ]))
        .expect("instance");
        assert_eq!(instance.name, "scrivano_beta");
    }

    #[test]
    fn a_missing_stored_path_resolves_to_its_rebased_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().to_path_buf();
        let env = SnapEnv {
            real_home: home.clone(),
            name: "scrivano".into(),
            user_data: home.join("snap/scrivano/x4"),
        };
        let current = env.user_data.join("Scrivano/a.wav");
        std::fs::create_dir_all(current.parent().expect("parent")).expect("mkdir");
        std::fs::write(&current, b"x").expect("write");
        let old = home.join("snap/scrivano/14/Scrivano/a.wav");
        let old_text = old.to_string_lossy();
        assert_eq!(
            resolve_stored_path_in(&old_text, &env),
            current.to_string_lossy()
        );
        // Both missing: keep what was stored.
        let gone = home.join("snap/scrivano/14/Scrivano/b.wav");
        assert_eq!(
            resolve_stored_path_in(&gone.to_string_lossy(), &env),
            gone.to_string_lossy()
        );
        // The old file still exists: keep it.
        std::fs::create_dir_all(old.parent().expect("parent")).expect("mkdir");
        std::fs::write(&old, b"x").expect("write");
        assert_eq!(resolve_stored_path_in(&old_text, &env), old_text);
    }

    #[test]
    fn snap_locations_are_classified_for_writing() {
        let env = env();
        let allowed = [
            "/home/ana/Scrivano/recordings",
            "/home/ana/Documentos",
            "/home/ana/snap/scrivano/x4/Scrivano/recordings",
            "/home/ana/snap/scrivano/x4/.config/Scrivano",
            "/home/ana/snap/scrivano/common/rec",
            "/media/ana/USB/rec",
            "/mnt/datos",
            "/run/media/ana/USB",
            "/run/user/1000/doc/a1b2c3/rec",
        ];
        for path in allowed {
            assert_eq!(
                classify_snap_location(Path::new(path), &env),
                SnapLocation::Allowed,
                "{path}"
            );
        }
        let blocked = [
            "/home/ana/.local/share/Scrivano",
            "/home/ana/Documentos/.ocultas/rec",
            "/home/ana/snap/scrivano/14/Scrivano/recordings",
            "/tmp/rec",
            "/opt/rec",
            "/media",
            "/home/otra/rec",
            "/run/user/1000/rec",
        ];
        for path in blocked {
            assert_eq!(
                classify_snap_location(Path::new(path), &env),
                SnapLocation::Blocked,
                "{path}"
            );
        }
    }

    #[test]
    fn document_portal_paths_are_detected() {
        assert!(is_document_portal_path(Path::new(
            "/run/user/1000/doc/abc123/carpeta"
        )));
        assert!(!is_document_portal_path(Path::new("/run/user/1000/gvfs")));
        assert!(!is_document_portal_path(Path::new("/run/user/me/doc/x")));
        assert!(!is_document_portal_path(Path::new("/home/ana/doc")));
    }
}
