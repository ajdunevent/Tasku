use gio::prelude::*;

use crate::config::APP_ID;
use crate::dates::minutes_to_time;
use chrono::{Duration, NaiveDate};

use crate::model::{Alarm, Priority, RepeatFrom, Task, When};
use crate::query::{GroupMode, Options, SortMode};
use crate::reminders::ReminderSettings;

pub fn new() -> gio::Settings {
    gio::Settings::new(APP_ID)
}

pub fn reminder_settings(settings: &gio::Settings) -> ReminderSettings {
    ReminderSettings {
        default_time: minutes_to_time(settings.int("default-reminder-time")),
        quiet_hours: settings.boolean("quiet-hours").then(|| {
            (
                minutes_to_time(settings.int("quiet-hours-start")),
                minutes_to_time(settings.int("quiet-hours-end")),
            )
        }),
    }
}

pub fn view_options(settings: &gio::Settings) -> Options {
    Options {
        sort: SortMode::parse(&settings.string("sort-mode")),
        ascending: settings.boolean("sort-ascending"),
        group: GroupMode::parse(&settings.string("group-mode")),
        show_completed: settings.boolean("show-completed"),
        show_hidden: settings.boolean("show-hidden"),
        completed_expanded: settings.boolean("completed-expanded"),
        subtask_sort: SortMode::parse(&settings.string("subtask-sort")),
        subtask_ascending: settings.boolean("subtask-ascending"),
        completed_sort: SortMode::parse(&settings.string("completed-sort")),
        completed_ascending: settings.boolean("completed-ascending"),
        show_completed_subtasks: settings.boolean("show-completed-subtasks"),
        completed_at_bottom: settings.boolean("completed-at-bottom"),
    }
}

pub fn default_priority(settings: &gio::Settings) -> Priority {
    Priority::parse(&settings.string("default-priority"))
}

pub fn default_alarms(settings: &gio::Settings) -> Vec<Alarm> {
    let mut alarms = Vec::new();
    if settings.boolean("remind-at-start") {
        alarms.push(Alarm::when_started());
    }
    if settings.boolean("remind-when-due") {
        alarms.push(Alarm::when_due());
    }
    if settings.boolean("remind-when-overdue") {
        alarms.push(Alarm::when_overdue());
    }
    alarms
}

pub fn snooze_times(settings: &gio::Settings) -> crate::snooze::Times {
    let minutes = |key: &str| u32::try_from(settings.int(key)).unwrap_or(0);
    crate::snooze::Times {
        morning: minutes("date-morning"),
        afternoon: minutes("date-afternoon"),
        evening: minutes("date-evening"),
        night: minutes("date-night"),
    }
}

/// Applies the display settings that live in the library.
pub fn apply_display(settings: &gio::Settings) {
    crate::dates::set_full_dates(settings.boolean("full-dates"));
    crate::markdown::set_enabled(settings.boolean("markdown"));
    crate::markdown::set_links(settings.boolean("list-links"));
}

/// New-task due date, start date, and repeat basis from Preferences. A due
/// date already set, as by the Today view, is kept.
pub fn apply_date_defaults(settings: &gio::Settings, task: &mut Task, today: NaiveDate) {
    if task.due.is_none() {
        let days = match settings.string("default-due").as_str() {
            "today" => Some(0),
            "tomorrow" => Some(1),
            "day-after" => Some(2),
            "next-week" => Some(7),
            "two-weeks" => Some(14),
            _ => None,
        };
        task.due = days.map(|days| When::Date(today + Duration::days(days)));
    }
    if task.start.is_none()
        && let Some(due) = task.due
    {
        task.start = match settings.string("default-start").as_str() {
            "due-date" => Some(When::Date(due.local_date())),
            "due-time" => Some(due),
            "day-before" => Some(When::Date(due.local_date() - Duration::days(1))),
            "week-before" => Some(When::Date(due.local_date() - Duration::days(7))),
            _ => None,
        };
    }
    task.repeat_from = default_repeat_from(settings);
    let rule = settings.string("default-repeat");
    if task.recurrence.is_none() && !rule.is_empty() {
        task.recurrence = Some(rule.to_string());
    }
}

pub fn default_repeat_from(settings: &gio::Settings) -> RepeatFrom {
    if settings.string("default-repeat-from") == "completion" {
        RepeatFrom::Completion
    } else {
        RepeatFrom::DueDate
    }
}

/// Arriving and leaving, for a new location reminder.
pub fn default_location_reminder(settings: &gio::Settings) -> (bool, bool) {
    match settings.string("default-location-reminder").as_str() {
        "departure" => (false, true),
        "both" => (true, true),
        _ => (true, false),
    }
}
