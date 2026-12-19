//! Inside Flatpak the portal activates notification actions on the window
//! app's ID; elsewhere they reach the process that sent them, so both
//! processes handle them.

use chrono::{DateTime, Utc};
use gettextrs::{gettext, ngettext};
use gio::prelude::*;

use crate::background::is_flatpak;
use crate::dates;
use crate::model::{Priority, Task};

pub mod action {
    pub const COMPLETE: &str = "complete";
    pub const SNOOZE: &str = "snooze";
    pub const DISMISS: &str = "dismiss";
    pub const OPEN_TASK: &str = "open-task";
    /// Takes a task ID, or 0 for none.
    pub const SHOW_REMINDERS: &str = "show-reminders";
    pub const STOP_TIMER: &str = "stop-timer";
    pub const STOP_TIMERS: &str = "stop-timers";
}

pub const SUMMARY_ID: &str = "reminders";
pub const TIMERS_ID: &str = "timers";

const SUMMARY_LINES: usize = 5;

const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_INTERFACE: &str = "org.freedesktop.portal.Notification";

pub fn id(task_id: i64) -> String {
    format!("task-{task_id}")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub label: String,
    pub action: String,
    pub target: Option<glib::Variant>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Content {
    pub id: String,
    pub title: String,
    pub body: String,
    pub priority: Priority,
    pub default_action: String,
    pub default_target: glib::Variant,
    pub buttons: Vec<Button>,
    pub persistent: bool,
    /// Sent at low priority, so it does not sound.
    pub quiet: bool,
}

fn app_action(name: &str) -> String {
    format!("app.{name}")
}

/// `reason` leads the body, for reminders that are not about a time.
/// `locked` shows the discreet title, if there is one, and no notes.
pub fn reminder(task: &Task, reason: Option<&str>, persistent: bool, locked: bool) -> Content {
    let discreet = locked && !task.discreet_title.trim().is_empty();
    let mut body: Vec<String> = reason.map(str::to_owned).into_iter().collect();
    if let Some(due) = task.due {
        body.push(gettext("Due {when}").replace("{when}", &dates::format_when(due, Utc::now())));
    }
    if !discreet && let Some(line) = crate::markdown::first_line(&task.notes) {
        body.push(line);
    }
    let target = task.id.to_variant();
    Content {
        id: id(task.id),
        title: crate::markdown::display_plain(if discreet {
            &task.discreet_title
        } else {
            &task.title
        }),
        body: body.join("\n"),
        priority: task.priority,
        default_action: app_action(action::SHOW_REMINDERS),
        default_target: target.clone(),
        buttons: vec![
            Button {
                label: gettext("Complete"),
                action: app_action(action::COMPLETE),
                target: Some(target.clone()),
            },
            Button {
                label: gettext("Snooze"),
                action: app_action(action::SNOOZE),
                target: Some(target.clone()),
            },
            Button {
                label: gettext("Dismiss"),
                action: app_action(action::DISMISS),
                target: Some(target),
            },
        ],
        persistent,
        quiet: false,
    }
}

pub fn summary(tasks: &[&Task], persistent: bool, locked: bool) -> Content {
    let count = tasks.len();
    let mut lines: Vec<String> = tasks
        .iter()
        .take(SUMMARY_LINES)
        .map(|task| {
            crate::markdown::display_plain(if locked {
                task.public_title()
            } else {
                &task.title
            })
        })
        .collect();
    if count > SUMMARY_LINES {
        let more = count - SUMMARY_LINES;
        lines.push(
            ngettext("and {} more", "and {} more", more as u32).replace("{}", &more.to_string()),
        );
    }
    let priority = tasks
        .iter()
        .map(|task| task.priority)
        .min_by_key(|priority| priority.rank())
        .unwrap_or(Priority::None);
    Content {
        id: SUMMARY_ID.to_owned(),
        title: ngettext("{} Task", "{} Tasks", count as u32).replace("{}", &count.to_string()),
        body: lines.join("\n"),
        priority,
        default_action: app_action(action::SHOW_REMINDERS),
        default_target: 0i64.to_variant(),
        buttons: vec![Button {
            label: gettext("View All…"),
            action: app_action(action::SHOW_REMINDERS),
            target: Some(0i64.to_variant()),
        }],
        persistent,
        quiet: false,
    }
}

pub fn timers(running: &[(&Task, DateTime<Utc>)]) -> Option<Content> {
    let (first, _) = running.first()?;
    let started = |time: DateTime<Utc>| {
        gettext("Started {time}").replace(
            "{time}",
            &dates::format_when(crate::model::When::Time(time), Utc::now()),
        )
    };
    let (title, body, button) = if let [(task, time)] = running {
        (
            crate::markdown::display_plain(&task.title),
            started(*time),
            Button {
                label: gettext("Stop"),
                action: app_action(action::STOP_TIMER),
                target: Some(task.id.to_variant()),
            },
        )
    } else {
        (
            ngettext(
                "{} Timer Running",
                "{} Timers Running",
                running.len() as u32,
            )
            .replace("{}", &running.len().to_string()),
            running
                .iter()
                .map(|(task, _)| crate::markdown::display_plain(&task.title))
                .collect::<Vec<_>>()
                .join("\n"),
            Button {
                label: gettext("Stop All"),
                action: app_action(action::STOP_TIMERS),
                target: None,
            },
        )
    };
    Some(Content {
        id: TIMERS_ID.to_owned(),
        title,
        body,
        priority: first.priority,
        default_action: app_action(action::OPEN_TASK),
        default_target: first.id.to_variant(),
        buttons: vec![button],
        persistent: !crate::background::is_phosh(),
        quiet: true,
    })
}

fn priority_color(priority: Priority) -> &'static str {
    match priority {
        Priority::High => "#e01b24",
        Priority::Medium => "#ff7800",
        Priority::Low => "#3584e4",
        Priority::None => "#9a9996",
    }
}

pub fn icon_svg(priority: Priority) -> String {
    let color = priority_color(priority);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"64\" height=\"64\" viewBox=\"0 0 64 64\">\
         <circle cx=\"32\" cy=\"32\" r=\"27\" fill=\"none\" stroke=\"{color}\" stroke-width=\"6\"/>\
         <path d=\"M20 33l8 8 16-17\" fill=\"none\" stroke=\"{color}\" stroke-width=\"6\" \
         stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"
    )
}

fn icon(priority: Priority) -> gio::BytesIcon {
    gio::BytesIcon::new(&glib::Bytes::from_owned(icon_svg(priority).into_bytes()))
}

/// Display hints cannot be sent through `GNotification`.
pub fn portal_notification(content: &Content) -> glib::Variant {
    let dict = glib::VariantDict::new(None);
    dict.insert("title", &content.title);
    if !content.body.is_empty() {
        dict.insert("body", &content.body);
    }
    dict.insert("priority", if content.quiet { "low" } else { "high" });
    dict.insert_value(
        "icon",
        &icon(content.priority)
            .serialize()
            .unwrap_or_else(|| ("themed", vec![crate::config::APP_ID]).to_variant()),
    );
    dict.insert("default-action", &content.default_action);
    dict.insert_value("default-action-target", &content.default_target);
    let buttons = content.buttons.iter().map(|button| {
        let entry = glib::VariantDict::new(None);
        entry.insert("label", &button.label);
        entry.insert("action", &button.action);
        if let Some(target) = &button.target {
            entry.insert_value("target", target);
        }
        entry.end()
    });
    dict.insert_value(
        "buttons",
        &glib::Variant::array_from_iter_with_type(glib::VariantTy::VARDICT, buttons),
    );
    if content.persistent {
        dict.insert("display-hint", vec!["persistent"]);
    }
    dict.end()
}

fn gio_notification(content: &Content) -> gio::Notification {
    let notification = gio::Notification::new(&content.title);
    if !content.body.is_empty() {
        notification.set_body(Some(&content.body));
    }
    notification.set_icon(&icon(content.priority));
    notification.set_default_action_and_target_value(
        &content.default_action,
        Some(&content.default_target),
    );
    for button in &content.buttons {
        notification.add_button_with_target_value(
            &button.label,
            &button.action,
            button.target.as_ref(),
        );
    }
    notification.set_priority(if content.quiet {
        gio::NotificationPriority::Low
    } else {
        gio::NotificationPriority::High
    });
    notification
}

async fn portal_call(method: &'static str, parameters: glib::Variant) {
    let result = async {
        let connection = gio::bus_get_future(gio::BusType::Session).await?;
        connection
            .call_future(
                Some(PORTAL_BUS),
                PORTAL_PATH,
                PORTAL_INTERFACE,
                method,
                Some(&parameters),
                None,
                gio::DBusCallFlags::NONE,
                10_000,
            )
            .await
    }
    .await;
    if let Err(err) = result {
        log::warn!("Notification portal {method} failed: {err}");
    }
}

pub fn send(app: &gio::Application, content: &Content) {
    if is_flatpak() {
        let parameters =
            glib::Variant::tuple_from_iter([content.id.to_variant(), portal_notification(content)]);
        glib::spawn_future_local(portal_call("AddNotification", parameters));
    } else {
        app.send_notification(Some(&content.id), &gio_notification(content));
    }
}

pub fn withdraw(app: &gio::Application, id: &str) {
    if is_flatpak() {
        let parameters = glib::Variant::tuple_from_iter([id.to_variant()]);
        glib::spawn_future_local(portal_call("RemoveNotification", parameters));
    } else {
        app.withdraw_notification(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_reminders_use_the_discreet_title() {
        let mut task = Task::new(1, "Consult divorce attorney");
        task.notes = "Bring the papers".into();
        assert_eq!(
            reminder(&task, None, false, true).title,
            "Consult divorce attorney"
        );
        task.discreet_title = "Schedule a meeting with Mr. Gregg".into();
        let locked = reminder(&task, None, false, true);
        assert_eq!(locked.title, "Schedule a meeting with Mr. Gregg");
        assert!(!locked.body.contains("papers"));
        let unlocked = reminder(&task, None, false, false);
        assert_eq!(unlocked.title, "Consult divorce attorney");
        assert!(unlocked.body.contains("papers"));
    }

    fn task(id: i64, title: &str, priority: Priority) -> Task {
        let mut task = Task::new(1, title);
        task.id = id;
        task.priority = priority;
        task
    }

    #[test]
    fn portal_notification_has_hints_and_buttons() {
        let task = task(7, "Water plants", Priority::High);
        let value = portal_notification(&reminder(&task, None, true, false));
        let dict = glib::VariantDict::new(Some(&value));
        assert_eq!(
            dict.lookup::<Vec<String>>("display-hint").unwrap(),
            Some(vec!["persistent".to_owned()])
        );
        assert_eq!(
            dict.lookup::<String>("default-action").unwrap().as_deref(),
            Some("app.show-reminders")
        );
        let target = dict.lookup_value("default-action-target", None).unwrap();
        assert_eq!(target.get::<i64>(), Some(7));
        let buttons = dict
            .lookup_value("buttons", Some(glib::VariantTy::new("aa{sv}").unwrap()))
            .unwrap();
        assert_eq!(buttons.n_children(), 3);
        let icon = dict.lookup_value("icon", None).unwrap();
        assert_eq!(icon.child_value(0).str(), Some("bytes"));

        let value = portal_notification(&reminder(&task, None, false, false));
        let dict = glib::VariantDict::new(Some(&value));
        assert!(!dict.contains("display-hint"));
    }

    #[test]
    fn summary_lists_titles_and_takes_top_priority() {
        let tasks: Vec<Task> = (1..=7)
            .map(|n| {
                let priority = if n == 3 {
                    Priority::Medium
                } else {
                    Priority::Low
                };
                task(n, &format!("Task {n}"), priority)
            })
            .collect();
        let refs: Vec<&Task> = tasks.iter().collect();
        let content = summary(&refs, false, false);
        assert_eq!(content.title, "7 Tasks");
        assert_eq!(content.body.lines().count(), SUMMARY_LINES + 1);
        assert!(content.body.ends_with("and 2 more"));
        assert_eq!(content.priority, Priority::Medium);
        assert_eq!(content.buttons.len(), 1);
        assert_eq!(content.buttons[0].action, "app.show-reminders");
    }

    #[test]
    fn icon_uses_priority_color() {
        assert!(icon_svg(Priority::High).contains("#e01b24"));
        assert!(icon_svg(Priority::None).contains("#9a9996"));
    }
}
