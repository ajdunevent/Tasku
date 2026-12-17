use std::path::Path;
use std::sync::OnceLock;

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveTime, Timelike, Utc};
use gettextrs::gettext;
use gio::prelude::*;

use crate::model::When;
use crate::recurrence::{weekday_name, weekday_short};

/// Inside the sandbox GSettings gives the runtime's default, so the host's
/// clock format is read through the settings portal.
fn read_clock_format() -> Option<String> {
    if Path::new("/.flatpak-info").exists() {
        let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
        let reply = conn
            .call_sync(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.Settings",
                "Read",
                Some(&("org.gnome.desktop.interface", "clock-format").to_variant()),
                Some(glib::VariantTy::new("(v)").unwrap()),
                gio::DBusCallFlags::NONE,
                1000,
                gio::Cancellable::NONE,
            )
            .ok()?;
        // Read wraps the value in a second variant.
        return reply
            .child_value(0)
            .as_variant()?
            .as_variant()?
            .str()
            .map(str::to_owned);
    }
    let source = gio::SettingsSchemaSource::default()?;
    source.lookup("org.gnome.desktop.interface", true)?;
    Some(
        gio::Settings::new("org.gnome.desktop.interface")
            .string("clock-format")
            .to_string(),
    )
}

pub fn uses_12h_clock() -> bool {
    static TWELVE: OnceLock<bool> = OnceLock::new();
    *TWELVE.get_or_init(|| read_clock_format().as_deref() == Some("12h"))
}

pub fn format_time(time: NaiveTime) -> String {
    if uses_12h_clock() {
        let hour = match time.hour() % 12 {
            0 => 12,
            hour => hour,
        };
        let suffix = if time.hour() < 12 { "AM" } else { "PM" };
        format!("{hour}:{:02} {suffix}", time.minute())
    } else {
        format!("{:02}:{:02}", time.hour(), time.minute())
    }
}

fn month_short(month: u32) -> String {
    match month {
        1 => gettext("Jan"),
        2 => gettext("Feb"),
        3 => gettext("Mar"),
        4 => gettext("Apr"),
        5 => gettext("May"),
        6 => gettext("Jun"),
        7 => gettext("Jul"),
        8 => gettext("Aug"),
        9 => gettext("Sep"),
        10 => gettext("Oct"),
        11 => gettext("Nov"),
        _ => gettext("Dec"),
    }
}

/// "Dec 16", or "Dec 16, 2027" outside the current year.
pub fn format_date(date: NaiveDate) -> String {
    let today = Local::now().date_naive();
    let text = gettext("{month} {day}")
        .replace("{month}", &month_short(date.month()))
        .replace("{day}", &date.day().to_string());
    if date.year() == today.year() {
        text
    } else {
        gettext("{date}, {year}")
            .replace("{date}", &text)
            .replace("{year}", &date.year().to_string())
    }
}

static FULL_DATES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Dates show in full rather than as "Tomorrow" or a weekday.
pub fn set_full_dates(full: bool) {
    FULL_DATES.store(full, std::sync::atomic::Ordering::Relaxed);
}

/// "Today", "Tomorrow", "Yesterday", a weekday within the coming week, or a
/// date.
pub fn relative_date(date: NaiveDate, today: NaiveDate) -> String {
    if FULL_DATES.load(std::sync::atomic::Ordering::Relaxed) {
        return format_date(date);
    }
    match (date - today).num_days() {
        0 => gettext("Today"),
        1 => gettext("Tomorrow"),
        -1 => gettext("Yesterday"),
        2..=6 => weekday_name(date.weekday()),
        _ => format_date(date),
    }
}

pub fn long_date(date: NaiveDate) -> String {
    gettext("{weekday}, {date}")
        .replace("{weekday}", &weekday_short(date.weekday()))
        .replace("{date}", &format_date(date))
}

pub fn format_when(when: When, now: DateTime<Utc>) -> String {
    let today = now.with_timezone(&Local).date_naive();
    let date = relative_date(when.local_date(), today);
    match when.local_time() {
        Some(time) => gettext("{date}, {time}")
            .replace("{date}", &date)
            .replace("{time}", &format_time(time)),
        None => date,
    }
}

/// Minutes after midnight as a time.
pub fn minutes_to_time(minutes: i32) -> NaiveTime {
    let minutes = minutes.clamp(0, 24 * 60 - 1) as u32;
    NaiveTime::from_hms_opt(minutes / 60, minutes % 60, 0).unwrap()
}

pub fn format_duration(seconds: i64) -> String {
    let seconds = seconds.abs();
    let (count, singular, plural) = if seconds % crate::model::DAY == 0 && seconds > 0 {
        (seconds / crate::model::DAY, "{} day", "{} days")
    } else if seconds % crate::model::HOUR == 0 && seconds > 0 {
        (seconds / crate::model::HOUR, "{} hour", "{} hours")
    } else {
        (seconds / crate::model::MINUTE, "{} minute", "{} minutes")
    };
    gettextrs::ngettext(singular, plural, count as u32).replace("{}", &count.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_dates() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        assert_eq!(relative_date(today, today), "Today");
        assert_eq!(relative_date(today.succ_opt().unwrap(), today), "Tomorrow");
        assert_eq!(relative_date(today.pred_opt().unwrap(), today), "Yesterday");
        let friday = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        assert_eq!(relative_date(friday, today), "Friday");
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(15 * 60), "15 minutes");
        assert_eq!(format_duration(-3600), "1 hour");
        assert_eq!(format_duration(2 * 86400), "2 days");
    }
}
