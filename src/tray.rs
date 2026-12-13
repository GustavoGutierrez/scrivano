//! System tray (Linux, feature `tray-icon`): a StatusNotifierItem over D-Bus through
//! tray-icon's `ksni` backend, so no GTK main loop is needed (the GTK/AppIndicator
//! backend is not compiled in; the two are never mixed).
//!
//! One thread owns the tray objects (muda menus are not `Send`). Every tick it reads the
//! [`ControlHub`] snapshot and:
//! - creates or drops the icon ([`tray_model::icon_wanted`]);
//! - rebuilds the menu only when the menu key changes (phase, session, pending
//!   transition) or the interface language changes, never toggling items blindly;
//! - updates the status line text ("Grabando 18:42") in place once a second;
//! - checks over D-Bus that a tray host really shows *our* item, and publishes it with
//!   [`ControlHub::set_tray_verified`] (the window only hides when this is true).
//!
//! Menu clicks are parsed into [`Command`]s and dispatched to the hub from the D-Bus
//! thread. Any failure here is logged and the app carries on without a tray.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::coordinator::Command;
use crate::recording_control::{ControlHub, Origin};
use crate::tray_icons::{render, TRAY_ICON_SIZE};
use crate::tray_model::{
    self, badge, menu_entries, menu_key, parse_item_id, status_text, TrayBadge, TrayEntry,
    TrayState, STATUS_ID,
};

const TICK: Duration = Duration::from_millis(250);
const VERIFY_EVERY: Duration = Duration::from_secs(2);
/// Wait before trying to create the icon again after a failure.
const RETRY_AFTER: Duration = Duration::from_secs(10);

type MenuKey = (
    Option<crate::coordinator::SessionId>,
    crate::coordinator::Phase,
    Option<crate::coordinator::Action>,
    bool,
);

/// Running tray thread; dropping it removes the icon.
pub struct TrayService {
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for TrayService {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Starts the tray thread. `None` (logged) when it can't start: recording never needs it.
pub fn spawn(hub: Arc<ControlHub>) -> Option<TrayService> {
    let handler_hub = hub.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let id = event.id().as_ref();
        match parse_item_id(id) {
            Some(command) => {
                let outcome = handler_hub.dispatch(command, Origin::Tray);
                if let Command::Control(..) = command {
                    eprintln!("[tray] {id}: {outcome:?}");
                }
            }
            None if id == STATUS_ID => {}
            None => eprintln!("[tray] elemento desconocido: {id}"),
        }
    })));
    // Icon clicks are not used (the host opens the menu); drop them instead of queueing.
    TrayIconEvent::set_event_handler(Some(|_event: TrayIconEvent| {}));
    let (stop, stop_rx) = mpsc::channel();
    match std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || run(&hub, stop_rx))
    {
        Ok(thread) => Some(TrayService {
            stop,
            thread: Some(thread),
        }),
        Err(e) => {
            eprintln!("[tray] no se pudo iniciar: {e}");
            None
        }
    }
}

/// Icon, menu and the status item whose text is updated in place.
struct Live {
    tray: TrayIcon,
    key: MenuKey,
    /// Language the menu labels were built in (a change rebuilds the menu).
    lang: crate::i18n::Lang,
    badge: TrayBadge,
    status: Option<MenuItem>,
    status_text: String,
}

fn run(hub: &ControlHub, stop: mpsc::Receiver<()>) {
    let mut live: Option<Live> = None;
    let mut last_verify: Option<Instant> = None;
    let mut failed_at: Option<Instant> = None;
    let dbus = zbus::blocking::Connection::session()
        .map_err(|e| eprintln!("[tray] sin bus de sesión: {e}"))
        .ok();
    loop {
        match stop.recv_timeout(TICK) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let snapshot = hub.snapshot();
        let state = snapshot.tray_state();
        if !tray_model::icon_wanted(snapshot.tray_mode, snapshot.phase, snapshot.window_hidden) {
            if live.take().is_some() {
                hub.set_tray_verified(false);
            }
            continue;
        }
        if live.is_none() {
            if failed_at.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
                continue;
            }
            match Live::create(&state) {
                Ok(created) => {
                    live = Some(created);
                    failed_at = None;
                    last_verify = None;
                }
                Err(e) => {
                    eprintln!("[tray] no se pudo crear el icono: {e}");
                    failed_at = Some(Instant::now());
                    hub.set_tray_verified(false);
                    continue;
                }
            }
        }
        let Some(current) = live.as_mut() else {
            continue;
        };
        if let Err(e) = current.sync(&state) {
            eprintln!("[tray] no se pudo actualizar el menú: {e}");
        }
        if last_verify.is_none_or(|at| at.elapsed() >= VERIFY_EVERY) {
            last_verify = Some(Instant::now());
            let verified = dbus.as_ref().is_some_and(|conn| match host_shows_us(conn) {
                Ok(shown) => shown,
                Err(e) => {
                    eprintln!("[tray] no se pudo comprobar la bandeja: {e}");
                    false
                }
            });
            if hub.set_tray_verified(verified) != verified {
                eprintln!("[tray] icono visible en la bandeja: {verified}");
            }
        }
    }
    drop(live);
    hub.set_tray_verified(false);
}

impl Live {
    fn create(state: &TrayState) -> Result<Self, String> {
        let entries = menu_entries(state);
        let (menu, status) = build_menu(&entries)?;
        let badge = badge(state.phase);
        let text = status_text(state);
        let tray = TrayIconBuilder::new()
            .with_id("scrivano")
            .with_title("Scrivano")
            .with_tooltip(&text)
            .with_icon(icon(badge)?)
            .with_menu(Box::new(menu))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            tray,
            key: menu_key(state),
            lang: crate::i18n::lang(),
            badge,
            status,
            status_text: text,
        })
    }

    /// Rebuilds the menu on a transition; otherwise only refreshes the status text.
    fn sync(&mut self, state: &TrayState) -> Result<(), String> {
        let key = menu_key(state);
        let lang = crate::i18n::lang();
        let text = status_text(state);
        if key != self.key || lang != self.lang {
            let (menu, status) = build_menu(&menu_entries(state))?;
            self.tray.set_menu(Some(Box::new(menu)));
            self.status = status;
            self.key = key;
            self.lang = lang;
            self.status_text = text.clone();
        } else if text != self.status_text {
            // Same structure: change the label in place (the host refreshes it without
            // rebuilding the whole menu).
            if let Some(item) = &self.status {
                item.set_text(&text);
            }
            self.status_text = text.clone();
        }
        let new_badge = badge(state.phase);
        if new_badge != self.badge {
            self.tray
                .set_icon(Some(icon(new_badge)?))
                .map_err(|e| e.to_string())?;
            self.badge = new_badge;
        }
        self.tray
            .set_tooltip(Some(&text))
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn icon(badge: TrayBadge) -> Result<Icon, String> {
    let rgba = render(badge, TRAY_ICON_SIZE)?;
    Icon::from_rgba(rgba, TRAY_ICON_SIZE, TRAY_ICON_SIZE).map_err(|e| e.to_string())
}

fn build_menu(entries: &[TrayEntry]) -> Result<(Menu, Option<MenuItem>), String> {
    let menu = Menu::new();
    let mut status = None;
    for entry in entries {
        let appended = match entry {
            TrayEntry::Status(text) => {
                let item = MenuItem::with_id(STATUS_ID, text, false, None);
                let result = menu.append(&item);
                status = Some(item);
                result
            }
            TrayEntry::Item { id, label, enabled } => {
                menu.append(&MenuItem::with_id(id.as_str(), *label, *enabled, None))
            }
            TrayEntry::Separator => menu.append(&PredefinedMenuItem::separator()),
        };
        appended.map_err(|e| e.to_string())?;
    }
    Ok((menu, status))
}

/// Whether a StatusNotifierHost is registered and lists an item owned by this process.
fn host_shows_us(conn: &zbus::blocking::Connection) -> zbus::Result<bool> {
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    let get = |property: &str| -> zbus::Result<zbus::zvariant::OwnedValue> {
        conn.call_method(
            Some(WATCHER),
            "/StatusNotifierWatcher",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(WATCHER, property),
        )?
        .body()
        .deserialize()
    };
    let host =
        bool::try_from(get("IsStatusNotifierHostRegistered")?).map_err(zbus::Error::Variant)?;
    if !host {
        return Ok(false);
    }
    let items = Vec::<String>::try_from(get("RegisteredStatusNotifierItems")?)
        .map_err(zbus::Error::Variant)?;
    let pid = std::process::id();
    for item in &items {
        let owner: zbus::Result<u32> = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetConnectionUnixProcessID",
                &(tray_model::sni_item_bus_name(item),),
            )
            .and_then(|reply| reply.body().deserialize());
        if owner.is_ok_and(|owner| owner == pid) {
            return Ok(true);
        }
    }
    Ok(false)
}
