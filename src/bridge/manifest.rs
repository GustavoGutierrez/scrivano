//! Native messaging host manifest (`com.scrivano.bridge.json`) for Chrome, Chromium,
//! Brave and Edge: what it contains, where each browser looks for it, and installing or
//! removing it.
//!
//! A strict snap cannot write hidden folders of the real home, so inside the snap the
//! manifest goes to `$SNAP_USER_COMMON` and the person gets the exact copy command.

use std::io;
use std::path::{Path, PathBuf};

use scrivano_bridge_protocol::{BRIDGE_BINARY, EXTENSION_ID, HOST_NAME};

/// Browsers whose per-user manifest folder is known on Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Browser {
    Chrome,
    Chromium,
    Brave,
    Edge,
}

impl Browser {
    pub const ALL: [Browser; 4] = [
        Browser::Chrome,
        Browser::Chromium,
        Browser::Brave,
        Browser::Edge,
    ];

    /// Product name (not translated).
    pub fn label(self) -> &'static str {
        match self {
            Browser::Chrome => "Google Chrome",
            Browser::Chromium => "Chromium",
            Browser::Brave => "Brave",
            Browser::Edge => "Microsoft Edge",
        }
    }

    /// Profile folder of the browser, relative to the home folder.
    pub fn config_dir_relative(self) -> &'static str {
        match self {
            Browser::Chrome => ".config/google-chrome",
            Browser::Chromium => ".config/chromium",
            Browser::Brave => ".config/BraveSoftware/Brave-Browser",
            Browser::Edge => ".config/microsoft-edge",
        }
    }

    pub fn config_dir(self, home: &Path) -> PathBuf {
        home.join(self.config_dir_relative())
    }

    /// Where the browser reads the host manifest.
    pub fn manifest_path(self, home: &Path) -> PathBuf {
        self.config_dir(home)
            .join("NativeMessagingHosts")
            .join(manifest_file_name())
    }
}

/// `com.scrivano.bridge.json`.
pub fn manifest_file_name() -> String {
    format!("{HOST_NAME}.json")
}

/// The only origin allowed to start the host.
pub fn allowed_origin() -> String {
    format!("chrome-extension://{EXTENSION_ID}/")
}

/// Manifest content for a host at `binary` (absolute path, as Chrome requires).
pub fn host_manifest(binary: &Path) -> String {
    let value = serde_json::json!({
        "name": HOST_NAME,
        "description": "Scrivano browser bridge", // i18n-ignore
        "path": binary.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": [allowed_origin()],
    });
    let mut text = serde_json::to_string_pretty(&value).unwrap_or_default();
    text.push('\n');
    text
}

/// Where Scrivano runs from, for the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallEnv {
    /// The real home folder (not the snap's per-revision home).
    pub home: PathBuf,
    /// Inside a snap: instance name and `$SNAP_USER_COMMON`.
    pub snap: Option<SnapInstall>,
    /// Folder of the running app executable (the host binary sits next to it).
    pub exe_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapInstall {
    pub instance_name: String,
    pub user_common: PathBuf,
}

impl InstallEnv {
    /// From environment variables (`get`) and the executable folder.
    pub fn from_vars(
        get: impl Fn(&str) -> Option<String>,
        exe_dir: Option<PathBuf>,
    ) -> Option<Self> {
        let non_empty = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let snap = non_empty("SNAP").and_then(|_| {
            Some(SnapInstall {
                instance_name: non_empty("SNAP_INSTANCE_NAME")
                    .or_else(|| non_empty("SNAP_NAME"))
                    .unwrap_or_else(|| "scrivano".into()),
                user_common: PathBuf::from(non_empty("SNAP_USER_COMMON")?),
            })
        });
        let home = match &snap {
            Some(_) => non_empty("SNAP_REAL_HOME").or_else(|| non_empty("HOME")),
            None => non_empty("HOME"),
        }?;
        Some(InstallEnv {
            home: PathBuf::from(home),
            snap,
            exe_dir,
        })
    }

    pub fn from_env() -> Option<Self> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        Self::from_vars(|k| std::env::var(k).ok(), exe_dir)
    }

    /// Absolute path of the host for the manifest. In a snap, the `bridge` app command.
    pub fn bridge_binary(&self) -> Option<PathBuf> {
        match &self.snap {
            Some(snap) => Some(PathBuf::from(format!(
                "/snap/bin/{}.bridge",
                snap.instance_name
            ))),
            None => self.exe_dir.as_ref().map(|d| d.join(BRIDGE_BINARY)),
        }
    }

    /// Browsers whose profile folder exists (unknown inside a snap: empty).
    pub fn detected_browsers(&self) -> Vec<Browser> {
        if self.snap.is_some() {
            return Vec::new();
        }
        Browser::ALL
            .into_iter()
            .filter(|b| b.config_dir(&self.home).is_dir())
            .collect()
    }
}

/// State of the manifest of one browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestState {
    Missing,
    Installed,
    /// Present but for another path or extension (older install, other build).
    Outdated,
    /// Cannot be read from here (inside the snap).
    Unknown,
}

/// Compares the manifest at `path` with the one this build would write.
pub fn manifest_state(path: &Path, binary: &Path) -> ManifestState {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let found: Option<serde_json::Value> = serde_json::from_str(&text).ok();
            let expected: Option<serde_json::Value> =
                serde_json::from_str(&host_manifest(binary)).ok();
            if found.is_some() && found == expected {
                ManifestState::Installed
            } else {
                ManifestState::Outdated
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => ManifestState::Missing,
        Err(_) => ManifestState::Unknown,
    }
}

/// Manifest state per detected browser (empty in a snap or without browsers).
pub fn states(env: &InstallEnv) -> Vec<(Browser, ManifestState)> {
    let Some(binary) = env.bridge_binary() else {
        return Vec::new();
    };
    env.detected_browsers()
        .into_iter()
        .map(|b| (b, manifest_state(&b.manifest_path(&env.home), &binary)))
        .collect()
}

/// Result of [`install`].
#[derive(Debug)]
pub enum InstallOutcome {
    /// Written for these browsers; failures are listed with their error.
    Written {
        installed: Vec<Browser>,
        failed: Vec<(Browser, String)>,
    },
    /// No supported browser profile was found.
    NoBrowser,
    /// The host binary is not next to the app (development build without it).
    MissingBinary(PathBuf),
    /// Inside a snap: the manifest was written to `staged`; run `command` to copy it.
    SnapCommand { staged: PathBuf, command: String },
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

/// Shell command that copies the staged manifest into every browser profile that exists.
pub fn snap_copy_command(staged: &Path) -> String {
    let dirs = Browser::ALL
        .iter()
        .map(|b| format!("\"$HOME/{}\"", b.config_dir_relative()))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "for d in {dirs}; do if [ -d \"$d\" ]; then mkdir -p \"$d/NativeMessagingHosts\" && \
         cp {} \"$d/NativeMessagingHosts/\"; fi; done",
        shell_quote(staged)
    )
}

/// Shell command that removes the manifest from every browser profile.
pub fn snap_remove_command() -> String {
    let files = Browser::ALL
        .iter()
        .map(|b| {
            format!(
                "\"$HOME/{}/NativeMessagingHosts/{}\"",
                b.config_dir_relative(),
                manifest_file_name()
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!("rm -f {files}")
}

fn write_manifest(path: &Path, content: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)
}

/// Writes the manifest for every detected browser (or stages it inside a snap).
pub fn install(env: &InstallEnv) -> InstallOutcome {
    let Some(binary) = env.bridge_binary() else {
        return InstallOutcome::MissingBinary(PathBuf::from(BRIDGE_BINARY));
    };
    let content = host_manifest(&binary);
    if let Some(snap) = &env.snap {
        let staged = snap.user_common.join(manifest_file_name());
        return match write_manifest(&staged, &content) {
            Ok(()) => InstallOutcome::SnapCommand {
                command: snap_copy_command(&staged),
                staged,
            },
            Err(e) => InstallOutcome::Written {
                installed: Vec::new(),
                failed: vec![(Browser::Chrome, e.to_string())],
            },
        };
    }
    if !binary.is_file() {
        return InstallOutcome::MissingBinary(binary);
    }
    let browsers = env.detected_browsers();
    if browsers.is_empty() {
        return InstallOutcome::NoBrowser;
    }
    let mut installed = Vec::new();
    let mut failed = Vec::new();
    for browser in browsers {
        match write_manifest(&browser.manifest_path(&env.home), &content) {
            Ok(()) => installed.push(browser),
            Err(e) => failed.push((browser, e.to_string())),
        }
    }
    InstallOutcome::Written { installed, failed }
}

/// Removes the manifest from every browser. Returns the browsers it was removed from.
/// Inside a snap only the staged copy can be removed (see [`snap_remove_command`]).
pub fn remove(env: &InstallEnv) -> io::Result<Vec<Browser>> {
    if let Some(snap) = &env.snap {
        match std::fs::remove_file(snap.user_common.join(manifest_file_name())) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        return Ok(Vec::new());
    }
    let mut removed = Vec::new();
    for browser in Browser::ALL {
        match std::fs::remove_file(browser.manifest_path(&env.home)) {
            Ok(()) => removed.push(browser),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_in(home: &Path, exe_dir: &Path) -> InstallEnv {
        InstallEnv {
            home: home.to_path_buf(),
            snap: None,
            exe_dir: Some(exe_dir.to_path_buf()),
        }
    }

    #[test]
    fn manifest_has_the_host_name_path_and_only_our_origin() {
        let text = host_manifest(Path::new("/opt/scrivano/scrivano-bridge"));
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["name"], "com.scrivano.bridge");
        assert_eq!(value["type"], "stdio");
        assert_eq!(value["path"], "/opt/scrivano/scrivano-bridge");
        assert_eq!(
            value["allowed_origins"],
            serde_json::json!(["chrome-extension://fengdkpabpjfamabjklednejcjoabhaa/"])
        );
    }

    #[test]
    fn each_browser_has_its_own_folder() {
        let home = Path::new("/home/u");
        let paths: Vec<String> = Browser::ALL
            .iter()
            .map(|b| b.manifest_path(home).to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            paths,
            vec![
                "/home/u/.config/google-chrome/NativeMessagingHosts/com.scrivano.bridge.json",
                "/home/u/.config/chromium/NativeMessagingHosts/com.scrivano.bridge.json",
                "/home/u/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts/com.scrivano.bridge.json",
                "/home/u/.config/microsoft-edge/NativeMessagingHosts/com.scrivano.bridge.json",
            ]
        );
    }

    #[test]
    fn snap_is_detected_and_uses_the_bridge_app() {
        let vars = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        let snap = InstallEnv::from_vars(
            vars(&[
                ("SNAP", "/snap/scrivano/12"),
                ("SNAP_INSTANCE_NAME", "scrivano"),
                ("SNAP_USER_COMMON", "/home/u/snap/scrivano/common"),
                ("SNAP_REAL_HOME", "/home/u"),
                ("HOME", "/home/u/snap/scrivano/12"),
            ]),
            Some("/snap/scrivano/12".into()),
        )
        .expect("env");
        assert_eq!(snap.home, Path::new("/home/u"));
        assert_eq!(
            snap.bridge_binary(),
            Some(PathBuf::from("/snap/bin/scrivano.bridge"))
        );
        assert!(snap.detected_browsers().is_empty());
        let plain = InstallEnv::from_vars(vars(&[("HOME", "/home/u")]), Some("/opt/s".into()))
            .expect("env");
        assert!(plain.snap.is_none());
        assert_eq!(
            plain.bridge_binary(),
            Some(PathBuf::from("/opt/s/scrivano-bridge"))
        );
        assert!(InstallEnv::from_vars(vars(&[]), None).is_none());
    }

    #[test]
    fn install_writes_detected_browsers_and_remove_cleans_up() {
        let home = tempfile::tempdir().expect("home");
        let exe = tempfile::tempdir().expect("exe");
        let env = env_in(home.path(), exe.path());
        assert!(matches!(install(&env), InstallOutcome::MissingBinary(_)));
        std::fs::write(exe.path().join(BRIDGE_BINARY), b"#!").expect("binary");
        assert!(matches!(install(&env), InstallOutcome::NoBrowser));
        std::fs::create_dir_all(home.path().join(".config/chromium")).expect("chromium");
        std::fs::create_dir_all(home.path().join(".config/BraveSoftware/Brave-Browser"))
            .expect("brave");
        assert_eq!(
            states(&env),
            vec![
                (Browser::Chromium, ManifestState::Missing),
                (Browser::Brave, ManifestState::Missing)
            ]
        );
        match install(&env) {
            InstallOutcome::Written { installed, failed } => {
                assert_eq!(installed, vec![Browser::Chromium, Browser::Brave]);
                assert!(failed.is_empty());
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(states(&env)
            .iter()
            .all(|(_, s)| *s == ManifestState::Installed));
        // Another build's manifest is reported as outdated.
        std::fs::write(
            Browser::Chromium.manifest_path(home.path()),
            host_manifest(Path::new("/elsewhere/scrivano-bridge")),
        )
        .expect("other");
        assert_eq!(
            states(&env)[0],
            (Browser::Chromium, ManifestState::Outdated)
        );
        assert_eq!(
            remove(&env).expect("remove"),
            vec![Browser::Chromium, Browser::Brave]
        );
        assert!(states(&env)
            .iter()
            .all(|(_, s)| *s == ManifestState::Missing));
    }

    #[test]
    fn snap_install_stages_the_manifest_and_gives_a_copy_command() {
        let common = tempfile::tempdir().expect("common");
        let env = InstallEnv {
            home: "/home/u".into(),
            snap: Some(SnapInstall {
                instance_name: "scrivano".into(),
                user_common: common.path().to_path_buf(),
            }),
            exe_dir: None,
        };
        let InstallOutcome::SnapCommand { staged, command } = install(&env) else {
            panic!("snap command expected");
        };
        let text = std::fs::read_to_string(&staged).expect("staged");
        assert!(text.contains("/snap/bin/scrivano.bridge"));
        assert!(command.contains("\"$HOME/.config/google-chrome\""));
        assert!(command.contains("\"$HOME/.config/microsoft-edge\""));
        assert!(command.contains(&format!("cp '{}'", staged.display())));
        assert!(snap_remove_command().starts_with("rm -f \"$HOME/.config/google-chrome/"));
        remove(&env).expect("remove staged");
        assert!(!staged.exists());
    }

    #[test]
    fn quotes_in_paths_are_escaped() {
        let cmd = snap_copy_command(Path::new("/home/o'neil/snap/common/x.json"));
        assert!(cmd.contains(r"'/home/o'\''neil/snap/common/x.json'"));
    }

    /// The extension ID in `allowed_origins` must be the one Chrome derives from the
    /// public key in the extension's `manifest.json`.
    #[test]
    fn extension_id_matches_the_manifest_key() {
        let manifest = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/browser-extension/chrome/manifest.json"
        ))
        .expect("extension manifest");
        let value: serde_json::Value = serde_json::from_str(&manifest).expect("json");
        let key = value["key"].as_str().expect("key");
        let der = base64_decode(key).expect("base64");
        let digest = ring::digest::digest(&ring::digest::SHA256, &der);
        let id: String = digest.as_ref()[..16]
            .iter()
            .flat_map(|b| [b >> 4, b & 0x0f])
            .map(|n| (b'a' + n) as char)
            .collect();
        assert_eq!(id, EXTENSION_ID);
    }

    fn base64_decode(text: &str) -> Option<Vec<u8>> {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bits = 0u32;
        let mut count = 0;
        let mut out = Vec::new();
        for c in text.bytes().filter(|c| *c != b'=') {
            let value = ALPHABET.iter().position(|a| *a == c)? as u32;
            bits = (bits << 6) | value;
            count += 6;
            if count >= 8 {
                count -= 8;
                out.push((bits >> count) as u8);
                bits &= (1 << count) - 1;
            }
        }
        Some(out)
    }
}
