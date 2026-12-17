use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use chrono::{DateTime, Duration, Local, NaiveTime, Timelike, Utc};
use gettextrs::gettext;
use gtk::gio;

use tasku::model::{Task, When};
use tasku::{dates, snooze};

use super::{dialogs, priority_class, priority_name};

/// What a card's buttons do, so a card works with or without the window.
pub trait Handler {
    fn complete(&self, id: i64);
    fn snooze(&self, id: i64, at: DateTime<Utc>);
    fn edit(&self, id: i64);
    fn dismiss(&self, id: i64);
    fn settings(&self) -> gio::Settings;
    /// The parent for the date picker.
    fn parent(&self) -> Option<gtk::Widget>;
}

pub struct Card {
    pub id: i64,
    pub card: gtk::ListBox,
    pub row: adw::ExpanderRow,
    pub actions: gtk::ListBoxRow,
    pub snooze: gtk::ToggleButton,
}

fn action_content(icon: &str, label: &str) -> gtk::Box {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();
    content.append(&gtk::Image::from_icon_name(icon));
    content.append(
        &gtk::Label::builder()
            .label(label)
            .css_classes(["caption"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    content
}

fn action_button(icon: &str, label: &str) -> gtk::Button {
    gtk::Button::builder()
        .child(&action_content(icon, label))
        .hexpand(true)
        .css_classes(["flat", "reminder-action"])
        .build()
}

/// Snooze choices for now, with None for picking a date and time.
fn choices(settings: &gio::Settings) -> Vec<(String, Option<DateTime<Utc>>)> {
    let mut choices: Vec<(String, Option<DateTime<Utc>>)> =
        snooze::options(Utc::now(), tasku::settings::snooze_times(settings))
            .into_iter()
            .map(|(choice, at)| (choice.label(), Some(at)))
            .collect();
    choices.push((gettext("Pick a Date and Time…"), None));
    choices
}

fn pick(parent: &impl IsA<gtk::Widget>, done: impl Fn(DateTime<Utc>) + 'static) {
    let initial = Local::now() + Duration::hours(1);
    let time = initial.time();
    let time = NaiveTime::from_hms_opt(time.hour(), time.minute(), 0).unwrap_or(time);
    dialogs::pick_date(
        parent,
        &gettext("Snooze Until"),
        Some(When::Time(initial.with_timezone(&Utc))),
        false,
        true,
        time,
        move |when| {
            if let Some(When::Time(at)) = when {
                done(at);
            }
        },
    );
}

fn snooze_rows(handler: &Rc<dyn Handler>, id: i64) -> Vec<adw::ActionRow> {
    choices(&handler.settings())
        .into_iter()
        .map(|(label, at)| {
            let row = adw::ActionRow::builder()
                .title(&label)
                .activatable(true)
                .css_classes(["nested-setting", "snooze-choice"])
                .build();
            match at {
                Some(at) => row.add_suffix(
                    &gtk::Label::builder()
                        .label(dates::format_time(at.with_timezone(&Local).time()))
                        .css_classes(["dim-label", "numeric"])
                        .build(),
                ),
                None => row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic")),
            }
            let handler = handler.clone();
            row.connect_activated(move |_| match at {
                Some(at) => handler.snooze(id, at),
                None => {
                    if let Some(parent) = handler.parent() {
                        let handler = handler.clone();
                        pick(&parent, move |at| handler.snooze(id, at));
                    }
                }
            });
            row
        })
        .collect()
}

pub fn build(task: &Task, fired: DateTime<Utc>, handler: &Rc<dyn Handler>) -> Card {
    let now = Utc::now();
    let mut subtitle = vec![dates::format_when(When::Time(fired), now)];
    if let Some(due) = task.due {
        subtitle.push(gettext("Due {when}").replace("{when}", &dates::format_when(due, now)));
    }
    let row = adw::ExpanderRow::builder()
        .title(tasku::markdown::display_markup(&task.title))
        .subtitle(subtitle.join(" · "))
        .build();
    row.add_css_class("reminder-card");
    row.add_prefix(
        &gtk::Image::builder()
            .icon_name("alarm-symbolic")
            .css_classes(["reminder-icon", priority_class(task.priority)])
            .tooltip_text(gettext("Priority: {}").replace("{}", &priority_name(task.priority)))
            .build(),
    );

    let actions = gtk::Box::builder()
        .homogeneous(true)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    let id = task.id;

    let complete = action_button("object-select-symbolic", &gettext("Complete"));
    let h = handler.clone();
    complete.connect_clicked(move |_| h.complete(id));
    actions.append(&complete);

    let snooze = gtk::ToggleButton::builder()
        .child(&action_content("alarm-symbolic", &gettext("Snooze")))
        .hexpand(true)
        .css_classes(["flat", "reminder-action"])
        .build();
    let shown: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
    {
        let handler = handler.clone();
        let row = row.downgrade();
        snooze.connect_toggled(move |snooze| {
            let Some(row) = row.upgrade() else {
                return;
            };
            for choice in shown.borrow_mut().drain(..) {
                row.remove(&choice);
            }
            if snooze.is_active() {
                let rows = snooze_rows(&handler, id);
                for choice in &rows {
                    row.add_row(choice);
                }
                shown.replace(rows);
            }
        });
    }
    {
        let snooze = snooze.downgrade();
        row.connect_expanded_notify(move |row| {
            if let Some(snooze) = snooze.upgrade()
                && !row.is_expanded()
            {
                snooze.set_active(false);
            }
        });
    }
    actions.append(&snooze);

    let edit = action_button("document-edit-symbolic", &gettext("Edit"));
    let h = handler.clone();
    edit.connect_clicked(move |_| h.edit(id));
    actions.append(&edit);

    let dismiss = action_button("window-close-symbolic", &gettext("Dismiss"));
    let h = handler.clone();
    dismiss.connect_clicked(move |_| h.dismiss(id));
    actions.append(&dismiss);

    let actions = gtk::ListBoxRow::builder()
        .activatable(false)
        .child(&actions)
        .css_classes(["reminder-actions"])
        .build();
    row.add_row(&actions);
    let card = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    card.append(&row);
    Card {
        id,
        card,
        row,
        actions,
        snooze,
    }
}
