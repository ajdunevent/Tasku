use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use chrono::{Duration, Local, NaiveTime, Timelike, Utc};
use gettextrs::gettext;

use tasku::dates;
use tasku::model::{Task, When};
use tasku::snooze;

use super::window::Window;
use super::{dialogs, priority_class, priority_name};

const SPACING: i32 = 12;

struct Card {
    id: i64,
    card: gtk::ListBox,
    row: adw::ExpanderRow,
    actions: gtk::ListBoxRow,
}

pub struct RemindersPage {
    window: Weak<Window>,
    stack: gtk::Stack,
    scrolled: gtk::ScrolledWindow,
    list: gtk::Box,
    cards: RefCell<Vec<Card>>,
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

impl RemindersPage {
    pub fn new(window: &Rc<Window>) -> Rc<Self> {
        let list = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(SPACING)
            .valign(gtk::Align::Start)
            .build();
        let clamp = adw::Clamp::builder()
            .child(&list)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .vexpand(true)
            .build();
        let empty = adw::StatusPage::builder()
            .icon_name("alarm-symbolic")
            .title(gettext("No Notifications"))
            .description(gettext("Reminders that need attention appear here"))
            .css_classes(["compact"])
            .build();
        let stack = gtk::Stack::new();
        stack.add_named(&scrolled, Some("list"));
        stack.add_named(&empty, Some("empty"));

        Rc::new(Self {
            window: Rc::downgrade(window),
            stack,
            scrolled,
            list,
            cards: RefCell::default(),
        })
    }

    pub fn widget(&self) -> &gtk::Stack {
        &self.stack
    }

    pub fn load(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let expanded: Vec<i64> = self
            .cards
            .borrow()
            .iter()
            .filter(|card| card.row.is_expanded())
            .map(|card| card.id)
            .collect();
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let notifications = window.store.borrow().notifications().unwrap_or_default();
        let data = window.data.borrow();
        let mut cards = Vec::new();
        for notification in notifications.iter().rev() {
            let Some(task) = data.tasks.get(&notification.task_id) else {
                continue;
            };
            if task.is_completed() || task.deleted.is_some() {
                continue;
            }
            let card = self.card(task, notification.fired);
            card.row.set_expanded(expanded.contains(&task.id));
            self.list.append(&card.card);
            cards.push(card);
        }
        self.stack
            .set_visible_child_name(if cards.is_empty() { "empty" } else { "list" });
        self.cards.replace(cards);
    }

    pub fn focus(&self, id: i64) {
        let Some(card) = self
            .cards
            .borrow()
            .iter()
            .find(|card| card.id == id)
            .map(|card| (card.card.clone(), card.row.clone()))
        else {
            return;
        };
        let (card, row) = card;
        row.set_expanded(true);
        row.grab_focus();
        let list = self.list.clone();
        let start = std::cell::Cell::new(None);
        // Followed until the expander finishes growing, since the scrollable
        // height is short of the target until then.
        self.scrolled.add_tick_callback(move |scrolled, clock| {
            let now = clock.frame_time();
            let began = start.get().unwrap_or(now);
            start.set(Some(began));
            if let Some(bounds) = card.compute_bounds(&list) {
                scrolled.vadjustment().set_value(f64::from(bounds.y()));
            }
            if now - began < 500_000 {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    /// Runs once the drawer has its size, since the rule depends on it.
    pub fn arrange(self: &Rc<Self>, focus: Option<i64>) {
        let weak = Rc::downgrade(self);
        self.scrolled.add_tick_callback(move |scrolled, _| {
            let Some(this) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if scrolled.height() <= 0 || this.list.width() <= 0 {
                return glib::ControlFlow::Continue;
            }
            this.expand_to_fit(focus);
            glib::ControlFlow::Break
        });
    }

    fn height(widget: &impl IsA<gtk::Widget>, width: i32) -> i32 {
        widget.measure(gtk::Orientation::Vertical, width).1
    }

    /// Expands cards from the top while the header of the next one still
    /// shows.
    fn expand_to_fit(&self, focus: Option<i64>) {
        let cards = self.cards.borrow();
        let width = self.list.width();
        let available = self.scrolled.height() - 2 * SPACING;
        for card in cards.iter() {
            card.row.set_expanded(false);
        }
        let collapsed: Vec<i32> = cards
            .iter()
            .map(|card| Self::height(&card.card, width))
            .collect();
        let mut used = 0;
        for (index, card) in cards.iter().enumerate() {
            let expanded = collapsed[index] + Self::height(&card.actions, width);
            let next = collapsed
                .get(index + 1)
                .map_or(0, |height| SPACING + height);
            if index > 0 && used + expanded + next > available {
                break;
            }
            card.row.set_expanded(true);
            used += expanded + SPACING;
        }
        drop(cards);
        if let Some(id) = focus {
            self.focus(id);
        }
    }

    fn card(self: &Rc<Self>, task: &Task, fired: chrono::DateTime<Utc>) -> Card {
        let now = Utc::now();
        let mut subtitle = vec![dates::format_when(When::Time(fired), now)];
        if let Some(due) = task.due {
            subtitle.push(gettext("Due {when}").replace("{when}", &dates::format_when(due, now)));
        }
        let row = adw::ExpanderRow::builder()
            .title(tasku::markdown::display_markup(&task.title))
            .subtitle(subtitle.join(" · "))
            .build();
        let dot = gtk::Image::builder()
            .icon_name("alarm-symbolic")
            .css_classes(["reminder-icon", priority_class(task.priority)])
            .tooltip_text(gettext("Priority: {}").replace("{}", &priority_name(task.priority)))
            .build();
        row.add_prefix(&dot);

        let actions = gtk::Box::builder()
            .homogeneous(true)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();
        let id = task.id;

        let complete = action_button("object-select-symbolic", &gettext("Complete"));
        let window = self.window.clone();
        complete.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                window.set_completed(id, true);
            }
        });
        actions.append(&complete);

        let snooze = gtk::MenuButton::builder()
            .child(&action_content("alarm-symbolic", &gettext("Snooze")))
            .hexpand(true)
            .css_classes(["flat", "reminder-action"])
            .build();
        let weak = Rc::downgrade(self);
        snooze.set_create_popup_func(move |button| {
            if let Some(this) = weak.upgrade() {
                button.set_popover(Some(&this.snooze_popover(id)));
            }
        });
        actions.append(&snooze);

        let edit = action_button("document-edit-symbolic", &gettext("Edit"));
        let window = self.window.clone();
        edit.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                window.edit_from_reminders(id);
            }
        });
        actions.append(&edit);

        let dismiss = action_button("window-close-symbolic", &gettext("Dismiss"));
        let window = self.window.clone();
        dismiss.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                window.dismiss_reminders(&[id]);
            }
        });
        actions.append(&dismiss);

        let actions = gtk::ListBoxRow::builder()
            .activatable(false)
            .child(&actions)
            .build();
        row.add_row(&actions);
        let card = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        card.append(&row);
        Card {
            id: task.id,
            card,
            row,
            actions,
        }
    }

    fn snooze_popover(self: &Rc<Self>, id: i64) -> gtk::Popover {
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        let popover = gtk::Popover::builder()
            .child(&column)
            .css_classes(["menu"])
            .build();
        let now = Utc::now();
        let times = self
            .window
            .upgrade()
            .map(|window| tasku::settings::snooze_times(&window.settings))
            .unwrap_or_default();
        let mut choices: Vec<(String, Option<chrono::DateTime<Utc>>)> = snooze::options(now, times)
            .into_iter()
            .map(|(choice, at)| (choice.label(), Some(at)))
            .collect();
        choices.push((gettext("Pick a Date and Time…"), None));
        for (label, at) in choices {
            let line = gtk::Box::builder().spacing(12).build();
            line.append(
                &gtk::Label::builder()
                    .label(&label)
                    .xalign(0.0)
                    .hexpand(true)
                    .build(),
            );
            if let Some(at) = at {
                line.append(
                    &gtk::Label::builder()
                        .label(dates::format_time(at.with_timezone(&Local).time()))
                        .css_classes(["dim-label", "numeric"])
                        .build(),
                );
            }
            let button = gtk::Button::builder()
                .child(&line)
                .css_classes(["flat", "snooze-choice"])
                .build();
            let window = self.window.clone();
            let weak_popover = popover.downgrade();
            button.connect_clicked(move |_| {
                if let Some(popover) = weak_popover.upgrade() {
                    popover.popdown();
                }
                let Some(window) = window.upgrade() else {
                    return;
                };
                match at {
                    Some(at) => window.snooze_until(&[id], at),
                    None => pick_snooze(&window, id),
                }
            });
            column.append(&button);
        }
        popover
    }
}

fn pick_snooze(window: &Rc<Window>, id: i64) {
    let initial = Local::now() + Duration::hours(1);
    let time = initial.time();
    let time = NaiveTime::from_hms_opt(time.hour(), time.minute(), 0).unwrap_or(time);
    let weak = Rc::downgrade(window);
    dialogs::pick_date(
        &window.window,
        &gettext("Snooze Until"),
        Some(When::Time(initial.with_timezone(&Utc))),
        false,
        true,
        time,
        move |when| {
            let (Some(window), Some(When::Time(at))) = (weak.upgrade(), when) else {
                return;
            };
            window.snooze_until(&[id], at);
        },
    );
}
