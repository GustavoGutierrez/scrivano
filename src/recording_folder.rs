//! On-disk layout of a recording: one folder per recording inside the recordings folder.
//!
//! ```text
//! <recordings>/
//!     2026-12-13_1405_k3f9x2/     one recording (see [`folder_name`])
//!         session.json            capture manifest (format, tracks, labels)
//!         mic_0000.wav            raw capture parts, 60 s each (`.part` while open)
//!         system_0000.wav
//!         mic_0000.recovered.wav  repaired copy of an open part (after a crash)
//!         finished                marker: audio saved and registered
//!         recording.wav           listening mix ([`MIX_FILE`])
//!         transcript.txt          transcript ([`TRANSCRIPT_FILE`], stored in the database)
//!         escucha_mic.wav         single-track listening copies made by the player
//!         <exports>               exports written "next to the recording"
//!     grabacion_<ts>.wav          older recordings (flat layout), never moved
//!     grabacion_<ts>.txt
//!     sessions/<session_id>/      raw parts of older recordings, never moved
//! ```
//!
//! The folder name is portable to Linux, macOS and Windows by construction: exactly
//! [`FOLDER_NAME_LEN`] characters of `[0-9a-z_-]`, all lowercase (no case-only collisions
//! on case-insensitive file systems), so it can never be a reserved Windows name nor end
//! with a dot or a space. It is `<YYYY-MM-DD>_<HHMM>_<id6>` in the local time of the
//! start, where `id6` is six characters of a Crockford-style lowercase base32 alphabet
//! (no `i`, `l`, `o`, `u`) from a random source; on collision another one is drawn.
//!
//! Recordings made before this layout keep their stored paths and keep working: every
//! helper here falls back to the flat layout when a path is not a per-recording folder.

use std::hash::{BuildHasher, Hasher};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::NaiveDateTime;

/// Listening mix of a per-recording folder.
pub const MIX_FILE: &str = "recording.wav";
/// Transcript of a per-recording folder (the path stored in the database).
pub const TRANSCRIPT_FILE: &str = "transcript.txt";
/// Length of every per-recording folder name (`2026-12-13_1405_k3f9x2`).
pub const FOLDER_NAME_LEN: usize = 22;
/// Length of the random part of the folder name.
pub const ID_LEN: usize = 6;
/// Crockford-style base32, lowercase, without `i`, `l`, `o` and `u`.
pub const ID_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
/// Names drawn before giving up when every candidate already exists.
const MAX_ATTEMPTS: usize = 64;

/// Name of the folder of a recording started at `start` (local time) with random part
/// `id` (expected to be [`ID_LEN`] characters of [`ID_ALPHABET`]).
pub fn folder_name(start: NaiveDateTime, id: &str) -> String {
    format!("{}_{id}", start.format("%Y-%m-%d_%H%M"))
}

/// Six random characters of [`ID_ALPHABET`].
pub fn random_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    // `RandomState` is seeded from the OS once per thread and changes on every call;
    // time and a counter make two draws in the same instant differ as well.
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    hasher.write_u128(nanos);
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_u32(std::process::id());
    id_from_bits(hasher.finish())
}

/// Encodes the low 30 bits of `bits` as [`ID_LEN`] characters of [`ID_ALPHABET`].
fn id_from_bits(bits: u64) -> String {
    (0..ID_LEN)
        .map(|i| char::from(ID_ALPHABET[((bits >> (5 * i)) & 0x1f) as usize]))
        .collect()
}

/// `true` when `name` has exactly the shape produced by [`folder_name`].
pub fn is_folder_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() != FOLDER_NAME_LEN {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && bytes[10] == b'_'
        && digits(11..15)
        && bytes[15] == b'_'
        && bytes[16..].iter().all(|b| ID_ALPHABET.contains(b))
}

/// `true` when the last component of `dir` is a per-recording folder name.
pub fn is_recording_folder(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(is_folder_name)
}

/// Creates a new, empty folder for a recording started at `start` inside `root` and
/// returns it. Names come from `next_id`; a name that already exists (or is malformed)
/// is skipped and another is drawn. Existing folders are never reused nor modified.
pub fn create_recording_folder(
    root: &Path,
    start: NaiveDateTime,
    mut next_id: impl FnMut() -> String,
) -> io::Result<PathBuf> {
    std::fs::create_dir_all(root)?;
    for _ in 0..MAX_ATTEMPTS {
        let name = folder_name(start, &next_id());
        if !is_folder_name(&name) {
            continue;
        }
        let dir = root.join(name);
        // `create_dir` (not `create_dir_all`) fails if it exists: the check is atomic.
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free name for a new recording folder",
    ))
}

/// The per-recording folder that owns the transcript at `transcript`, if it uses the
/// per-recording layout (`<folder>/transcript.txt`).
pub fn folder_of_transcript(transcript: &Path) -> Option<&Path> {
    if transcript.file_name()? != TRANSCRIPT_FILE {
        return None;
    }
    transcript.parent().filter(|dir| is_recording_folder(dir))
}

/// Listening mix of the recording whose stored transcript path is `transcript`:
/// `<folder>/recording.wav`, or the flat layout's `grabacion_<ts>.wav` next to
/// `grabacion_<ts>.txt`. Other paths are returned unchanged.
pub fn mix_path_for_transcript(transcript: &str) -> PathBuf {
    let path = Path::new(transcript);
    if let Some(dir) = folder_of_transcript(path) {
        return dir.join(MIX_FILE);
    }
    match transcript.strip_suffix(".txt") {
        Some(base) => PathBuf::from(format!("{base}.wav")),
        None => path.to_path_buf(),
    }
}

/// The per-recording folder of `transcript` that may be deleted as a whole, or `None`
/// when any safety check fails (then only individual files may be deleted):
///
/// * the path uses the per-recording layout ([`folder_of_transcript`]);
/// * it is absolute and has no `.`/`..` components (it cannot escape its folder);
/// * the folder is neither one of `protected` (the recordings folders, home…) nor an
///   ancestor of one;
/// * the folder is a real directory, not a symbolic link.
pub fn removable_folder(transcript: &Path, protected: &[PathBuf]) -> Option<PathBuf> {
    let clean = transcript.is_absolute()
        && transcript.components().all(|c| {
            matches!(
                c,
                Component::RootDir | Component::Prefix(_) | Component::Normal(_)
            )
        });
    if !clean {
        return None;
    }
    let dir = folder_of_transcript(transcript)?;
    if protected.iter().any(|p| p.starts_with(dir)) {
        return None;
    }
    let meta = std::fs::symlink_metadata(dir).ok()?;
    (meta.is_dir() && !meta.file_type().is_symlink()).then(|| dir.to_path_buf())
}

/// What [`remove_recording_files`] could not delete.
#[derive(Debug, Default)]
pub struct RemovalReport {
    /// The whole per-recording folder that was deleted, if any.
    pub removed_folder: Option<PathBuf>,
    /// Paths that exist but could not be deleted.
    pub failed: Vec<(PathBuf, io::Error)>,
}

/// Deletes the files of a permanently deleted recording. When its transcript lives in a
/// per-recording folder that passes [`removable_folder`], the whole folder goes (raw
/// tracks, mix, transcript, markers, exports); listed files outside it are deleted one by
/// one. Otherwise (older flat layout) only the listed `files` are deleted. Missing files
/// are ignored. Nothing outside the recording's folder or the listed files is touched.
pub fn remove_recording_files(
    transcript: &Path,
    files: &[PathBuf],
    protected: &[PathBuf],
) -> RemovalReport {
    let mut report = RemovalReport::default();
    let folder = removable_folder(transcript, protected);
    for path in files {
        if folder.as_ref().is_some_and(|dir| path.starts_with(dir)) || !path.exists() {
            continue;
        }
        if let Err(e) = std::fs::remove_file(path) {
            report.failed.push((path.clone(), e));
        }
    }
    if let Some(dir) = folder {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => report.removed_folder = Some(dir),
            Err(e) => report.failed.push((dir, e)),
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 13)
            .and_then(|d| d.and_hms_opt(14, 5, 59))
            .expect("valid date")
    }

    #[test]
    fn folder_name_has_the_date_time_and_id() {
        let name = folder_name(start(), "k3f9x2");
        assert_eq!(name, "2026-12-13_1405_k3f9x2");
        assert_eq!(name.len(), FOLDER_NAME_LEN);
        assert!(is_folder_name(&name));
    }

    #[test]
    fn random_ids_are_portable_lowercase_and_fixed_length() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..2_000 {
            let id = random_id();
            assert_eq!(id.len(), ID_LEN);
            assert!(id.bytes().all(|b| ID_ALPHABET.contains(&b)), "{id}");
            assert_eq!(id, id.to_lowercase());
            assert!(!id.contains(['i', 'l', 'o', 'u']), "{id}");
            seen.insert(id);
        }
        assert!(seen.len() > 1_990, "ids repeat too often: {}", seen.len());
        let name = folder_name(start(), &random_id());
        assert!(name
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase() || b == b'_' || b == b'-'));
        assert!(!name.ends_with('.') && !name.ends_with(' '));
    }

    #[test]
    fn id_encoding_covers_the_whole_alphabet() {
        assert_eq!(id_from_bits(0), "000000");
        assert_eq!(id_from_bits(u64::MAX), "zzzzzz");
        assert_eq!(id_from_bits(1 | (31 << 5)), "1z0000");
    }

    #[test]
    fn only_exact_folder_names_are_recognized() {
        for bad in [
            "",
            "sessions",
            "2026-12-13_1405_k3f9x",
            "2026-12-13_1405_k3f9x2a",
            "2026-12-13_1405_K3F9X2",
            "2026-12-13_1405_k3f9xi",
            "2026-12-13_1405_k3f9xu",
            "2026-12-13-1405_k3f9x2",
            "2026_12_13_1405_k3f9x2",
            "20a6-12-13_1405_k3f9x2",
            "2026-12-13_1405_k3f9x.",
            "grabacion_1765631000.txt",
            "../../../etc/passwdxx",
        ] {
            assert!(!is_folder_name(bad), "{bad:?}");
        }
        assert!(is_recording_folder(Path::new("/r/2026-12-13_1405_k3f9x2")));
        assert!(!is_recording_folder(Path::new("/r/sessions")));
    }

    #[test]
    fn creation_retries_on_collision_and_never_reuses_a_folder() {
        let root = tempfile::tempdir().expect("tempdir");
        let taken = root.path().join("2026-12-13_1405_aaaaaa");
        std::fs::create_dir(&taken).expect("dir");
        std::fs::write(taken.join("keep.txt"), "old").expect("file");
        let mut ids = vec!["bbbbbb", "BAD!!!", "aaaaaa"];
        let dir = create_recording_folder(root.path(), start(), || {
            ids.pop().expect("an id").to_string()
        })
        .expect("created");
        assert_eq!(dir, root.path().join("2026-12-13_1405_bbbbbb"));
        assert!(dir.is_dir());
        assert_eq!(std::fs::read_dir(&dir).expect("read").count(), 0);
        assert_eq!(
            std::fs::read_to_string(taken.join("keep.txt")).expect("kept"),
            "old"
        );
    }

    #[test]
    fn creation_gives_up_when_every_name_is_taken() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(root.path().join("2026-12-13_1405_cccccc")).expect("dir");
        let err = create_recording_folder(root.path(), start(), || "cccccc".to_string())
            .expect_err("no free name");
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn creation_makes_the_recordings_folder_if_missing() {
        let root = tempfile::tempdir().expect("tempdir");
        let nested = root.path().join("new").join("Scrivano");
        let dir = create_recording_folder(&nested, start(), random_id).expect("created");
        assert_eq!(dir.parent(), Some(nested.as_path()));
        assert!(is_recording_folder(&dir));
    }

    #[test]
    fn mix_path_follows_each_layout() {
        assert_eq!(
            mix_path_for_transcript("/r/2026-12-13_1405_k3f9x2/transcript.txt"),
            PathBuf::from("/r/2026-12-13_1405_k3f9x2/recording.wav")
        );
        assert_eq!(
            mix_path_for_transcript("/r/grabacion_5.txt"),
            PathBuf::from("/r/grabacion_5.wav")
        );
        // A transcript.txt that is not in a recording folder is a flat-layout file.
        assert_eq!(
            mix_path_for_transcript("/r/notes/transcript.txt"),
            PathBuf::from("/r/notes/transcript.wav")
        );
        assert_eq!(
            mix_path_for_transcript("/r/old.mp3"),
            PathBuf::from("/r/old.mp3")
        );
    }

    fn recording(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).expect("dir");
        for file in [TRANSCRIPT_FILE, MIX_FILE, "mic_0000.wav", "session.json"] {
            std::fs::write(dir.join(file), "x").expect("file");
        }
        dir
    }

    #[test]
    fn deleting_removes_the_whole_recording_folder_only() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = recording(root.path(), "2026-12-13_1405_k3f9x2");
        let sibling = recording(root.path(), "2026-12-13_1406_aaaaaa");
        std::fs::write(root.path().join("grabacion_1.wav"), "old").expect("file");
        let transcript = dir.join(TRANSCRIPT_FILE);
        let files = vec![
            dir.join(MIX_FILE),
            transcript.clone(),
            dir.join("mic_0000.wav"),
        ];
        let report = remove_recording_files(&transcript, &files, &[root.path().to_path_buf()]);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.removed_folder.as_deref(), Some(dir.as_path()));
        assert!(!dir.exists());
        assert!(root.path().is_dir(), "the recordings folder stays");
        assert!(sibling.join(MIX_FILE).exists(), "other recordings stay");
        assert!(root.path().join("grabacion_1.wav").exists());
    }

    #[test]
    fn deleting_never_removes_a_protected_folder() {
        let root = tempfile::tempdir().expect("tempdir");
        // The user chose a recordings folder whose name looks like a recording folder.
        let odd_root = recording(root.path(), "2026-12-13_1405_k3f9x2");
        let transcript = odd_root.join(TRANSCRIPT_FILE);
        assert_eq!(
            removable_folder(&transcript, std::slice::from_ref(&odd_root)),
            None
        );
        // Nor an ancestor of a protected folder.
        let inner = odd_root.join("nested");
        assert_eq!(removable_folder(&transcript, &[inner]), None);
        let report = remove_recording_files(
            &transcript,
            std::slice::from_ref(&transcript),
            std::slice::from_ref(&odd_root),
        );
        assert!(report.removed_folder.is_none());
        assert!(
            odd_root.join(MIX_FILE).exists(),
            "only the listed file went"
        );
        assert!(!transcript.exists());
    }

    #[test]
    fn deleting_never_follows_dot_dot_or_relative_paths() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = recording(root.path(), "2026-12-13_1405_k3f9x2");
        let escaping = dir
            .join("..")
            .join("2026-12-13_1405_k3f9x2")
            .join(TRANSCRIPT_FILE);
        assert_eq!(removable_folder(&escaping, &[]), None);
        let relative = Path::new("2026-12-13_1405_k3f9x2").join(TRANSCRIPT_FILE);
        assert_eq!(removable_folder(&relative, &[]), None);
        assert_eq!(
            removable_folder(&dir.join(TRANSCRIPT_FILE), &[]),
            Some(dir.clone())
        );
        assert!(dir.exists());
    }

    #[cfg(unix)]
    #[test]
    fn deleting_never_follows_a_symlinked_folder() {
        let root = tempfile::tempdir().expect("tempdir");
        let target = root.path().join("precious");
        std::fs::create_dir(&target).expect("dir");
        std::fs::write(target.join(TRANSCRIPT_FILE), "keep").expect("file");
        let link = root.path().join("2026-12-13_1405_k3f9x2");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        assert_eq!(removable_folder(&link.join(TRANSCRIPT_FILE), &[]), None);
        assert!(target.join(TRANSCRIPT_FILE).exists());
    }

    #[test]
    fn flat_layout_deletes_only_the_listed_files() {
        let root = tempfile::tempdir().expect("tempdir");
        let txt = root.path().join("grabacion_7.txt");
        let wav = root.path().join("grabacion_7.wav");
        let other = root.path().join("grabacion_8.wav");
        for f in [&txt, &wav, &other] {
            std::fs::write(f, "x").expect("file");
        }
        let missing = root.path().join("sessions").join("s").join("mic_0000.wav");
        let report = remove_recording_files(
            &txt,
            &[wav.clone(), txt.clone(), missing],
            &[root.path().to_path_buf()],
        );
        assert!(report.failed.is_empty());
        assert!(report.removed_folder.is_none());
        assert!(!txt.exists() && !wav.exists());
        assert!(other.exists() && root.path().is_dir());
    }
}
