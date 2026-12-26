use std::time::{Duration, Instant};

use gettextrs::gettext;
use gtk::gio;
use gtk::prelude::*;

use tasku::{background, service, version};

/// An older service finishes a sync before it quits.
const REPLACE_TIMEOUT: Duration = Duration::from_secs(300);

fn activate(action: &'static str) {
    activate_with(action, None);
}

/// The app is held until the call is sent, so a call made while the window
/// closes is not lost when the app exits.
fn activate_with(action: &'static str, parameter: Option<glib::Variant>) {
    let guard = gio::Application::default().map(|app| app.hold());
    glib::spawn_future_local(async move {
        let _guard = guard;
        let Ok(connection) = gio::bus_get_future(gio::BusType::Session).await else {
            return;
        };
        let id = service::id();
        let parameters = glib::Variant::tuple_from_iter([
            action.to_variant(),
            parameter.into_iter().collect::<Vec<_>>().to_variant(),
            glib::VariantDict::new(None).end(),
        ]);
        if let Err(err) = connection
            .call_future(
                Some(&id),
                &service::object_path(&id),
                "org.freedesktop.Application",
                "ActivateAction",
                Some(&parameters),
                None,
                gio::DBusCallFlags::NONE,
                10_000,
            )
            .await
        {
            log::warn!("Could not reach the reminder service: {err}");
        }
    });
}

/// Replaces a service left running from an older version, then has the
/// current one read the database and sync.
pub fn connect() {
    let guard = gio::Application::default().map(|app| app.hold());
    glib::spawn_future_local(async move {
        let _guard = guard;
        if let Ok(connection) = gio::bus_get_future(gio::BusType::Session).await {
            replace_outdated(&connection).await;
        }
        reload();
        sync();
    });
}

async fn replace_outdated(connection: &gio::DBusConnection) {
    let id = service::id();
    let path = service::object_path(&id);
    let call = |interface: &'static str, method: &'static str, parameters: glib::Variant| {
        connection.call_future(
            Some(&id),
            &path,
            interface,
            method,
            Some(&parameters),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            5_000,
        )
    };
    let running = match call(
        "org.gtk.Actions",
        "Describe",
        (service::action::VERSION,).to_variant(),
    )
    .await
    {
        Ok(reply) => reply
            .child_value(0)
            .child_value(2)
            .iter()
            .next()
            .and_then(|state| state.as_variant().unwrap_or(state).get::<String>()),
        Err(err) => {
            let remote = gio::DBusError::remote_error(&err);
            if remote.as_deref() != Some("org.freedesktop.DBus.Error.InvalidArgs") {
                log::debug!("The reminder service gave no version: {err}");
                return;
            }
            None
        }
    };
    if !version::is_older(running.as_deref(), tasku::config::VERSION) {
        return;
    }
    let Some(old) = owner(connection, &id).await else {
        return;
    };
    log::info!(
        "Replacing the reminder service from version {}",
        running.as_deref().unwrap_or("0.1.5 or older")
    );
    let quit = glib::Variant::tuple_from_iter([
        service::action::QUIT.to_variant(),
        Vec::<glib::Variant>::new().to_variant(),
        glib::VariantDict::new(None).end(),
    ]);
    if call("org.freedesktop.Application", "ActivateAction", quit)
        .await
        .is_err()
    {
        return;
    }
    let started = Instant::now();
    while started.elapsed() < REPLACE_TIMEOUT
        && owner(connection, &id).await.as_deref() == Some(old.as_str())
    {
        glib::timeout_future(Duration::from_millis(100)).await;
    }
}

async fn owner(connection: &gio::DBusConnection, name: &str) -> Option<String> {
    connection
        .call_future(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetNameOwner",
            Some(&(name,).to_variant()),
            Some(glib::VariantTy::new("(s)").expect("type")),
            gio::DBusCallFlags::NONE,
            1_000,
        )
        .await
        .ok()?
        .child_value(0)
        .get()
}

/// Asks the service to read the database again.
pub fn reload() {
    activate(service::action::RELOAD);
}

/// Holds a task's reminders while it is being edited.
pub fn hold(task: i64) {
    activate_with(service::action::HOLD, Some(task.to_variant()));
}

pub fn release(task: i64) {
    activate_with(service::action::RELEASE, Some(task.to_variant()));
}

/// Stops the background service until Tasku is opened again or the next login.
pub fn quit_service() {
    activate_with(service::action::QUIT, None);
}

/// Posts every waiting reminder's notification again.
pub fn renotify() {
    activate(service::action::RENOTIFY);
}

pub fn sync() {
    activate(service::action::SYNC);
}

pub fn sync_soon() {
    activate(service::action::SYNC_SOON);
}

pub fn request_background(run: bool) {
    if !background::is_flatpak() {
        return;
    }
    glib::spawn_future_local(async move {
        let reason = gettext("Tasku delivers reminders while its window is closed");
        match background::request(run, &reason).await {
            Ok(granted) => log::debug!("Background portal: {granted:?}"),
            Err(err) => log::warn!("Background portal request failed: {err}"),
        }
    });
}
