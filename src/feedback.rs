//! Haptic and sound feedback through feedbackd, which honors the phone's quiet and silent profiles.

use chrono::Utc;
use gio::prelude::*;

use crate::config::APP_ID;
use crate::reminders::in_quiet_hours;
use crate::settings::reminder_settings;

/// feedbackd's default theme has no event for a finished task; this one plays the "complete" sound.
const COMPLETED_EVENT: &str = "timeout-completed";

pub fn task_completed(settings: &gio::Settings) {
    if !settings.boolean("completion-sound")
        || in_quiet_hours(Utc::now(), &reminder_settings(settings))
    {
        return;
    }
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return;
    };
    let hints = glib::VariantDict::new(None).end();
    bus.call(
        Some("org.sigxcpu.Feedback"),
        "/org/sigxcpu/Feedback",
        "org.sigxcpu.Feedback",
        "TriggerFeedback",
        Some(&(APP_ID, COMPLETED_EVENT, hints, -1i32).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        2000,
        gio::Cancellable::NONE,
        |result| {
            if let Err(err) = result {
                log::debug!("No completion feedback: {err}");
            }
        },
    );
}
