//! Opening things on the desktop without a terminal: the permission page of Scrivano,
//! folders and web pages.
//!
//! A strict snap cannot connect its own permissions, so "Abrir permisos de Scrivano"
//! tries, in order, the ways a desktop can show them (see [`permission_strategies`]).
//! Verified on Ubuntu 22.04 (GNOME Settings 41.7):
//!
//! 1. `gnome-control-center applications <snap>_<app>` opens Configuración →
//!    Aplicaciones → Scrivano with one switch per permission (host programs only;
//!    inside a strict snap the binary is not visible, so it fails at once).
//! 2. The same panel through D-Bus (`org.gtk.Actions.Activate launch-panel`) on
//!    `org.gnome.Settings` (GNOME 42+) and `org.gnome.ControlCenter` (GNOME ≤ 41).
//! 3. `xdg-open snap://<snap>` opens the store page (inside a snap, snapd forwards the
//!    `snap` scheme to the host). Older Ubuntu Software shows a "Permisos" button there;
//!    the newer App Center only shows the page.
//!
//! When everything fails the UI shows illustrated manual steps.

use std::path::Path;
use std::time::Duration;

use crate::process_util::{launch_detached, LaunchOutcome};

/// Time a launcher gets to fail before it counts as "opened".
const LAUNCH_GRACE: Duration = Duration::from_millis(1500);

/// Name of the app inside the snap (`apps: scrivano:` in snapcraft.yaml).
const SNAP_APP_NAME: &str = "scrivano";

/// Download page of Ollama.
pub const OLLAMA_DOWNLOAD_URL: &str = "https://ollama.com/download";

/// What a strategy opens, for the confirmation message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenedPage {
    /// Configuración → Aplicaciones → Scrivano.
    SystemSettings,
    /// The store page of Scrivano.
    AppStore,
}

/// One way of opening the permission page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchStrategy {
    pub program: String,
    pub args: Vec<String>,
    pub opens: OpenedPage,
}

/// Result of "Abrir permisos de Scrivano".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionLaunch {
    Opened(OpenedPage),
    /// No strategy worked: show the manual steps.
    NotOpened,
}

/// Desktop id of the snap's app (`scrivano_scrivano`), as GNOME Settings knows it.
pub fn snap_desktop_id(snap_name: &str) -> String {
    format!("{}_{}", snap_name, SNAP_APP_NAME)
}

/// Ordered strategies to open the permission page of `snap_name`.
pub fn permission_strategies(snap_name: &str) -> Vec<LaunchStrategy> {
    let desktop_id = snap_desktop_id(snap_name);
    let mut strategies = vec![LaunchStrategy {
        program: "gnome-control-center".to_string(),
        args: vec!["applications".to_string(), desktop_id.clone()],
        opens: OpenedPage::SystemSettings,
    }];
    for (name, path) in [
        ("org.gnome.Settings", "/org/gnome/Settings"),
        ("org.gnome.ControlCenter", "/org/gnome/ControlCenter"),
    ] {
        strategies.push(LaunchStrategy {
            program: "gdbus".to_string(),
            args: vec![
                "call".to_string(),
                "--session".to_string(),
                "--dest".to_string(),
                name.to_string(),
                "--object-path".to_string(),
                path.to_string(),
                "--method".to_string(),
                "org.gtk.Actions.Activate".to_string(),
                "launch-panel".to_string(),
                format!("[<('applications', [<'{}'>])>]", desktop_id),
                "{}".to_string(),
            ],
            opens: OpenedPage::SystemSettings,
        });
    }
    strategies.push(LaunchStrategy {
        program: "xdg-open".to_string(),
        args: vec![format!("snap://{}", snap_name)],
        opens: OpenedPage::AppStore,
    });
    strategies
}

/// Tries `strategies` in order with `launch` and stops at the first that opens.
pub fn run_strategies(
    strategies: &[LaunchStrategy],
    mut launch: impl FnMut(&LaunchStrategy) -> LaunchOutcome,
) -> PermissionLaunch {
    for strategy in strategies {
        let outcome = launch(strategy);
        eprintln!(
            "[permissions] {} {:?} -> {:?}",
            strategy.program,
            strategy.args.first(),
            outcome
        );
        if outcome.opened() {
            return PermissionLaunch::Opened(strategy.opens);
        }
    }
    PermissionLaunch::NotOpened
}

/// Opens the permission page of `snap_name` with the real desktop. Blocks for a few
/// seconds at most: call it from a background thread.
pub fn open_permissions(snap_name: &str) -> PermissionLaunch {
    run_strategies(&permission_strategies(snap_name), |strategy| {
        let args: Vec<&str> = strategy.args.iter().map(String::as_str).collect();
        launch_detached(&strategy.program, &args, LAUNCH_GRACE)
    })
}

/// Opens a web page in the browser, in the background.
pub fn open_url_in_background(url: &str) {
    let url = url.to_string();
    std::thread::spawn(move || {
        let outcome = launch_detached("xdg-open", &[url.as_str()], LAUNCH_GRACE);
        if !outcome.opened() {
            eprintln!("[open] could not open {}: {:?}", url, outcome);
        }
    });
}

/// Opens a sign-in page in the browser, in the background. Unlike
/// [`open_url_in_background`] it never logs the address (it carries sign-in values).
pub fn open_sign_in_page(url: &str) {
    let url = url.to_string();
    std::thread::spawn(move || {
        let outcome = launch_detached("xdg-open", &[url.as_str()], LAUNCH_GRACE);
        if !outcome.opened() {
            eprintln!("[open] could not open the sign-in page: {:?}", outcome);
        }
    });
}

/// Creates `folder` if needed and opens it in the file manager, in the background.
pub fn open_folder_in_background(folder: &Path) {
    let folder = folder.to_path_buf();
    std::thread::spawn(move || {
        if let Err(e) = std::fs::create_dir_all(&folder) {
            eprintln!("[open] could not create {}: {}", folder.display(), e);
        }
        let target = folder.to_string_lossy().into_owned();
        let outcome = launch_detached("xdg-open", &[target.as_str()], LAUNCH_GRACE);
        if !outcome.opened() {
            eprintln!("[open] could not open {}: {:?}", target, outcome);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_id_joins_snap_and_app_names() {
        assert_eq!(snap_desktop_id("scrivano"), "scrivano_scrivano");
        assert_eq!(snap_desktop_id("scrivano_beta"), "scrivano_beta_scrivano");
    }

    #[test]
    fn strategies_try_settings_first_and_the_store_last() {
        let strategies = permission_strategies("scrivano");
        assert_eq!(strategies.len(), 4);
        assert_eq!(strategies[0].program, "gnome-control-center");
        assert_eq!(
            strategies[0].args,
            vec!["applications", "scrivano_scrivano"]
        );
        assert!(strategies[1]
            .args
            .contains(&"org.gnome.Settings".to_string()));
        assert!(strategies[2]
            .args
            .contains(&"org.gnome.ControlCenter".to_string()));
        assert!(strategies[1]
            .args
            .contains(&"[<('applications', [<'scrivano_scrivano'>])>]".to_string()));
        let last = strategies.last().unwrap();
        assert_eq!(last.program, "xdg-open");
        assert_eq!(last.args, vec!["snap://scrivano"]);
        assert_eq!(last.opens, OpenedPage::AppStore);
    }

    #[test]
    fn run_strategies_stops_at_the_first_that_opens() {
        let strategies = permission_strategies("scrivano");
        let mut tried = Vec::new();
        let result = run_strategies(&strategies, |s| {
            tried.push(s.program.clone());
            if s.program == "gdbus" {
                LaunchOutcome::ExitedOk
            } else {
                LaunchOutcome::SpawnFailed
            }
        });
        assert_eq!(result, PermissionLaunch::Opened(OpenedPage::SystemSettings));
        assert_eq!(tried, vec!["gnome-control-center", "gdbus"]);
    }

    #[test]
    fn run_strategies_falls_back_to_the_store() {
        let strategies = permission_strategies("scrivano");
        let result = run_strategies(&strategies, |s| match s.program.as_str() {
            "xdg-open" => LaunchOutcome::StillRunning,
            "gdbus" => LaunchOutcome::ExitedWithError,
            _ => LaunchOutcome::SpawnFailed,
        });
        assert_eq!(result, PermissionLaunch::Opened(OpenedPage::AppStore));
    }

    #[test]
    fn run_strategies_reports_when_nothing_opens() {
        let strategies = permission_strategies("scrivano");
        let result = run_strategies(&strategies, |_| LaunchOutcome::ExitedWithError);
        assert_eq!(result, PermissionLaunch::NotOpened);
    }
}
