//! The session's lock state, as the shell reports it to logind.

use std::cell::Cell;

use gio::prelude::*;

const LOGIND: &str = "org.freedesktop.login1";
const SESSION: &str = "org.freedesktop.login1.Session";

pub struct Session {
    pub bus: gio::DBusConnection,
    pub path: String,
    pub locked: bool,
}

/// Finds this session, or `None` when its lock state can't be read.
pub async fn session() -> Option<Session> {
    let bus = gio::bus_get_future(gio::BusType::System).await.ok()?;
    let reply = bus
        .call_future(
            Some(LOGIND),
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "GetSession",
            Some(&("auto",).to_variant()),
            Some(glib::VariantTy::new("(o)").expect("type")),
            gio::DBusCallFlags::NONE,
            5_000,
        )
        .await
        .ok()?;
    let path = reply.child_value(0).str()?.to_owned();
    let locked = bus
        .call_future(
            Some(LOGIND),
            &path,
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&(SESSION, "LockedHint").to_variant()),
            Some(glib::VariantTy::new("(v)").expect("type")),
            gio::DBusCallFlags::NONE,
            5_000,
        )
        .await
        .ok()?
        .child_value(0)
        .as_variant()?
        .get::<bool>()?;
    Some(Session { bus, path, locked })
}

/// Calls `changed` with each new lock state.
pub fn watch(session: &Session, changed: impl Fn(bool) + 'static) -> gio::SignalSubscription {
    session.bus.subscribe_to_signal(
        Some(LOGIND),
        Some("org.freedesktop.DBus.Properties"),
        Some("PropertiesChanged"),
        Some(&session.path),
        Some(SESSION),
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let changed_props = glib::VariantDict::new(Some(&signal.parameters.child_value(1)));
            if let Some(locked) = changed_props.lookup::<bool>("LockedHint").ok().flatten() {
                changed(locked);
            }
        },
    )
}

thread_local! {
    static AVAILABLE: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Whether the lock state can be followed, checked once per process.
pub async fn available() -> bool {
    if let Some(known) = AVAILABLE.get() {
        return known;
    }
    let known = session().await.is_some();
    AVAILABLE.set(Some(known));
    known
}
