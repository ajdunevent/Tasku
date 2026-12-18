use gettextrs::gettext;
use gtk::gio;
use gtk::prelude::*;

use tasku::{background, service};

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
