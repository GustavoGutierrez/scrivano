//! Bridge to the native window system for the one thing egui can't do while minimized:
//! eframe 0.27 stops calling `update` for a minimized window (it skips the redraw), so
//! a `ViewportCommand` sent then is never processed. To show the window from the tray
//! or from a second launch, this asks the X11 window manager directly to activate it
//! (`_NET_ACTIVE_WINDOW`, which also unminimizes). Once restored, eframe runs again.
//!
//! Wayland has no equivalent (activation needs a token from the compositor): there the
//! bridge does nothing and the window stays reachable from the taskbar/dock.

use std::time::{Duration, Instant};

use raw_window_handle::RawWindowHandle;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt, CreateWindowAux, EventMask, PropMode, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Activation attempts of [`WindowBridge::restore`] and the pause between them.
const RESTORE_ATTEMPTS: u32 = 4;
const RESTORE_RETRY: Duration = Duration::from_millis(250);
/// Longest wait for the X server to report its current time.
const TIMESTAMP_WAIT: Duration = Duration::from_millis(500);

/// `_NET_ACTIVE_WINDOW` source indication "pager": a user request from a panel, which
/// window managers honour without focus-stealing prevention.
const SOURCE_PAGER: u32 = 2;

/// X11 window id of a window handle (`None` on Wayland and other platforms).
pub fn x11_window_id(handle: RawWindowHandle) -> Option<u32> {
    match handle {
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok().filter(|w| *w != 0),
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    }
}

/// Data words of the `_NET_ACTIVE_WINDOW` client message (EWMH): source, timestamp of
/// the request, requestor's active window. A real timestamp matters: Mutter treats 0
/// as a buggy client and then sometimes leaves the window minimized.
pub fn activation_data(timestamp: u32) -> [u32; 5] {
    [SOURCE_PAGER, timestamp, 0, 0, 0]
}

/// Can raise one X11 window from any thread.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowBridge {
    window: Option<u32>,
}

impl WindowBridge {
    pub fn new(handle: Option<RawWindowHandle>) -> Self {
        Self {
            window: handle.and_then(x11_window_id),
        }
    }

    /// Whether raising is possible here (X11).
    pub fn available(&self) -> bool {
        self.window.is_some()
    }

    /// Whether the window manager has the window minimized (`_NET_WM_STATE_HIDDEN`).
    /// Read from X11 because egui can't tell: `update` stops right after minimizing.
    pub fn is_minimized(&self) -> Result<bool, String> {
        let (conn, _, window) = self.connect()?;
        let state = atom(&conn, b"_NET_WM_STATE")?;
        let hidden = atom(&conn, b"_NET_WM_STATE_HIDDEN")?;
        let reply = conn
            .get_property(false, window, state, AtomEnum::ATOM, 0, 64)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        Ok(reply
            .value32()
            .is_some_and(|mut atoms| atoms.any(|a| a == hidden)))
    }

    /// Restores (unminimizes) and focuses the window through the window manager.
    pub fn raise(&self) -> Result<(), String> {
        let (conn, screen, window) = self.connect()?;
        let root = conn
            .setup()
            .roots
            .get(screen)
            .map(|s| s.root)
            .ok_or("pantalla X11 desconocida")?; // i18n-ignore (log only)
        let timestamp = server_time(&conn, root).unwrap_or(0);
        let active = atom(&conn, b"_NET_ACTIVE_WINDOW")?;
        let event = ClientMessageEvent::new(32, window, active, activation_data(timestamp));
        conn.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            event,
        )
        .map_err(|e| e.to_string())?;
        conn.flush().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// [`WindowBridge::raise`] until the window manager reports it restored. Mutter
    /// sometimes ignores a single activation; a few spaced attempts make it reliable.
    pub fn restore(&self) -> Result<(), String> {
        for attempt in 0..RESTORE_ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(RESTORE_RETRY);
            }
            if !self.is_minimized()? {
                return Ok(());
            }
            self.raise()?;
        }
        std::thread::sleep(RESTORE_RETRY);
        if self.is_minimized()? {
            // i18n-ignore (log only)
            Err("el gestor de ventanas no restauró la ventana".to_string())
        } else {
            Ok(())
        }
    }

    fn connect(&self) -> Result<(RustConnection, usize, u32), String> {
        let Some(window) = self.window else {
            return Err("sin ventana X11".to_string()); // i18n-ignore (log only)
        };
        let (conn, screen) = x11rb::connect(None).map_err(|e| e.to_string())?;
        Ok((conn, screen, window))
    }
}

/// Current X server time: touch a property of a private, never-mapped window and read
/// the time stamped on the resulting `PropertyNotify` (the usual ICCCM technique).
fn server_time(conn: &RustConnection, root: u32) -> Result<u32, String> {
    let probe = conn.generate_id().map_err(|e| e.to_string())?;
    conn.create_window(
        0,
        probe,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .map_err(|e| e.to_string())?;
    let name = atom(conn, b"_SCRIVANO_TIMESTAMP")?;
    conn.change_property8(PropMode::APPEND, probe, name, AtomEnum::STRING, &[])
        .map_err(|e| e.to_string())?;
    conn.flush().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + TIMESTAMP_WAIT;
    let mut time = None;
    while time.is_none() && Instant::now() < deadline {
        match conn.poll_for_event().map_err(|e| e.to_string())? {
            Some(Event::PropertyNotify(e)) if e.window == probe => time = Some(e.time),
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    let _ = conn.destroy_window(probe);
    let _ = conn.flush();
    time.ok_or_else(|| "el servidor X no respondió".to_string()) // i18n-ignore (log only)
}

fn atom(conn: &RustConnection, name: &[u8]) -> Result<u32, String> {
    Ok(conn
        .intern_atom(false, name)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?
        .atom)
}

#[cfg(test)]
mod tests {
    use super::*;
    use raw_window_handle::{WaylandWindowHandle, XcbWindowHandle, XlibWindowHandle};
    use std::num::NonZeroU32;
    use std::ptr::NonNull;

    #[test]
    fn x11_handles_give_the_window_id() {
        let xlib = RawWindowHandle::Xlib(XlibWindowHandle::new(0x1c0_0007));
        assert_eq!(x11_window_id(xlib), Some(0x1c0_0007));
        let xcb = RawWindowHandle::Xcb(XcbWindowHandle::new(NonZeroU32::MIN));
        assert_eq!(x11_window_id(xcb), Some(1));
        assert_eq!(
            x11_window_id(RawWindowHandle::Xlib(XlibWindowHandle::new(0))),
            None
        );
    }

    #[test]
    fn wayland_has_no_bridge() {
        let surface = NonNull::<u8>::dangling().cast();
        let wayland = RawWindowHandle::Wayland(WaylandWindowHandle::new(surface));
        let bridge = WindowBridge::new(Some(wayland));
        assert!(!bridge.available());
        assert!(bridge.raise().is_err());
        assert!(!WindowBridge::new(None).available());
    }

    #[test]
    fn activation_is_a_pager_request_with_its_timestamp() {
        assert_eq!(activation_data(1234), [2, 1234, 0, 0, 0]);
    }
}
