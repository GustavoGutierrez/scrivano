//! Native "choose a folder" dialog through the XDG Desktop Portal (`FileChooser`).
//!
//! The portal draws the desktop's own file chooser, so it works inside a strict snap
//! (through the `desktop` plug) without GTK. The request blocks until the person
//! answers, so [`spawn`] runs it on a worker thread and hands the outcome back through
//! a channel; the window stays responsive meanwhile.
//!
//! Inside a sandbox the portal may answer with a document portal folder
//! (`/run/user/<uid>/doc/<id>/<name>`) instead of the real path: the desktop shares
//! that one folder with the app. It is writable while the permission lasts; see
//! [`document_portal_note`].

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

/// What the folder chooser answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickOutcome {
    /// The person chose this folder.
    Chosen(PathBuf),
    /// The person closed the dialog without choosing.
    Cancelled,
    /// There is no usable portal (no D-Bus session, no portal service, or it answered
    /// something we cannot read). The text field remains.
    Unavailable,
}

/// Shown when the chooser cannot open (in the interface language).
pub fn picker_unavailable_message() -> &'static str {
    tr!(
        es: "No se pudo abrir el selector de carpetas del \
     escritorio. Escribe la ruta de la carpeta con «Escribir ruta».",
        en: "Couldn't open the desktop folder chooser. Type the folder path with \
     \"Type path\".",
    )
}

/// Shown when the chooser returned a document portal folder (interface language).
pub fn document_portal_note() -> &'static str {
    tr!(
        es: "El escritorio ha compartido esa carpeta con Scrivano \
     mediante un acceso especial (/run/user/…/doc). Funciona mientras ese permiso siga \
     activo. Si prefieres guardar la ruta normal, escríbela con «Escribir ruta».",
        en: "The desktop shared that folder with Scrivano through special access \
     (/run/user/…/doc). It works while that permission stays active. If you'd rather save \
     the normal path, type it with \"Type path\".",
    )
}

/// One folder request.
#[derive(Debug, Clone, Default)]
pub struct PickRequest {
    /// Dialog title.
    pub title: String,
    /// Folder shown first (when it exists).
    pub start: Option<PathBuf>,
    /// Our X11 window, so the dialog opens on top of it.
    pub parent_x11: Option<u32>,
}

/// Opens the folder chooser on a worker thread. `notify` runs after the outcome is
/// sent (use it to repaint the UI).
pub fn spawn(
    request: PickRequest,
    notify: impl FnOnce() + Send + 'static,
) -> Receiver<PickOutcome> {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("folder-picker".into())
        .spawn(move || {
            let outcome = pick_blocking(&request);
            let _ = tx.send(outcome);
            notify();
        });
    if let Err(e) = spawned {
        eprintln!("[picker] no se pudo iniciar el selector: {e}");
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(PickOutcome::Unavailable);
        return rx;
    }
    rx
}

/// Local path of a `file://` URI (percent-decoded). `None` for other schemes, remote
/// hosts or malformed escapes.
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // `file:///path` or `file://localhost/path`.
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            let text = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(text, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// Outcome for the URIs the portal returned: the first local folder, or
/// [`PickOutcome::Unavailable`] when there is none we can use.
pub fn outcome_from_uris<'a>(uris: impl IntoIterator<Item = &'a str>) -> PickOutcome {
    let mut uris = uris.into_iter().peekable();
    if uris.peek().is_none() {
        return PickOutcome::Cancelled;
    }
    uris.find_map(file_uri_to_path)
        .map_or(PickOutcome::Unavailable, PickOutcome::Chosen)
}

#[cfg(target_os = "linux")]
/// Maps a portal error: a closed dialog is [`PickOutcome::Cancelled`] (GNOME reports
/// Escape as "other"), anything else means the portal is not usable.
pub fn outcome_from_error(error: &ashpd::Error) -> PickOutcome {
    use ashpd::desktop::ResponseError;
    match error {
        ashpd::Error::Response(ResponseError::Cancelled | ResponseError::Other) => {
            PickOutcome::Cancelled
        }
        _ => PickOutcome::Unavailable,
    }
}

/// Without the XDG portal (macOS) there is no chooser yet: the text field remains.
#[cfg(not(target_os = "linux"))]
fn pick_blocking(_request: &PickRequest) -> PickOutcome {
    PickOutcome::Unavailable
}

#[cfg(target_os = "linux")]
fn pick_blocking(request: &PickRequest) -> PickOutcome {
    use ashpd::desktop::file_chooser::SelectedFiles;
    use ashpd::WindowIdentifier;
    let start = request.start.as_ref().filter(|p| p.is_dir());
    let result = async_io::block_on(async {
        let files = SelectedFiles::open_file()
            .identifier(
                request
                    .parent_x11
                    .map(|xid| WindowIdentifier::from_xid(xid.into())),
            )
            .title(request.title.as_str())
            .accept_label(tr!(es: "Elegir", en: "Choose"))
            .modal(true)
            .directory(true)
            .multiple(false)
            .current_folder::<&PathBuf>(start)?
            .send()
            .await?
            .response()?;
        Ok::<_, ashpd::Error>(files)
    });
    match result {
        Ok(files) => outcome_from_uris(files.uris().iter().map(|u| u.as_str())),
        Err(e) => {
            let outcome = outcome_from_error(&e);
            if outcome == PickOutcome::Unavailable {
                eprintln!("[picker] selector de carpetas no disponible: {e}");
            }
            outcome
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn file_uris_become_local_paths() {
        assert_eq!(
            file_uri_to_path("file:///home/ana/Grabaciones"),
            Some(PathBuf::from("/home/ana/Grabaciones"))
        );
        assert_eq!(
            file_uri_to_path("file:///home/ana/Mis%20grabaciones/reuni%C3%B3n"),
            Some(PathBuf::from("/home/ana/Mis grabaciones/reunión"))
        );
        assert_eq!(
            file_uri_to_path("file://localhost/media/USB"),
            Some(PathBuf::from("/media/USB"))
        );
        assert_eq!(
            file_uri_to_path("file:///run/user/1000/doc/ab12/rec"),
            Some(PathBuf::from("/run/user/1000/doc/ab12/rec"))
        );
    }

    #[test]
    fn non_local_or_malformed_uris_are_rejected() {
        assert_eq!(file_uri_to_path("sftp://server/home"), None);
        assert_eq!(file_uri_to_path("file://server/share"), None);
        assert_eq!(file_uri_to_path("file:///bad%2"), None);
        assert_eq!(file_uri_to_path("file:///bad%zz"), None);
        assert_eq!(file_uri_to_path("/home/ana"), None);
    }

    #[test]
    fn the_first_local_folder_is_the_outcome() {
        assert_eq!(
            outcome_from_uris(["sftp://x/y", "file:///home/ana/a"]),
            PickOutcome::Chosen(PathBuf::from("/home/ana/a"))
        );
        assert_eq!(outcome_from_uris([]), PickOutcome::Cancelled);
        assert_eq!(outcome_from_uris(["sftp://x/y"]), PickOutcome::Unavailable);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn closing_the_dialog_is_not_an_error() {
        use ashpd::desktop::ResponseError;
        assert_eq!(
            outcome_from_error(&ashpd::Error::Response(ResponseError::Cancelled)),
            PickOutcome::Cancelled
        );
        assert_eq!(
            outcome_from_error(&ashpd::Error::Response(ResponseError::Other)),
            PickOutcome::Cancelled
        );
        assert_eq!(
            outcome_from_error(&ashpd::Error::NoResponse),
            PickOutcome::Unavailable
        );
        assert_eq!(
            outcome_from_error(&ashpd::Error::IO(std::io::Error::other("x"))),
            PickOutcome::Unavailable
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn without_a_session_bus_the_picker_reports_unavailable() {
        // An unreachable bus: the request fails at once instead of hanging. The
        // environment is process-wide, so the check runs in a child test process.
        let exe = std::env::current_exe().expect("test binary");
        let out = std::process::Command::new(exe)
            .args([
                "--exact",
                "folder_picker::tests::picker_child_without_bus",
                "--ignored",
                "--nocapture",
            ])
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                "unix:path=/nonexistent/scrivano-bus",
            )
            .output()
            .expect("child");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("OUTCOME Unavailable"), "{stdout}");
    }

    #[test]
    #[ignore = "run by without_a_session_bus_the_picker_reports_unavailable"]
    fn picker_child_without_bus() {
        let rx = spawn(
            PickRequest {
                title: "x".into(),
                start: Some(Path::new("/").to_path_buf()),
                parent_x11: None,
            },
            || {},
        );
        let outcome = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("outcome");
        println!("OUTCOME {outcome:?}");
    }
}
