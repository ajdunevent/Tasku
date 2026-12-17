use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use chrono::{DateTime, Utc};
use gettextrs::gettext;
use gtk::gio;

use super::reminder_card::{self, Card, Handler};
use super::window::Window;

const SPACING: i32 = 12;

struct WindowHandler(Weak<Window>);

impl Handler for WindowHandler {
    fn complete(&self, id: i64) {
        if let Some(window) = self.0.upgrade() {
            window.set_completed(id, true);
            window.reminder_handled(id);
        }
    }

    fn snooze(&self, id: i64, at: DateTime<Utc>) {
        if let Some(window) = self.0.upgrade() {
            window.snooze_until(&[id], at);
            window.reminder_handled(id);
        }
    }

    fn edit(&self, id: i64) {
        if let Some(window) = self.0.upgrade() {
            window.edit_from_reminders(id);
        }
    }

    fn dismiss(&self, id: i64) {
        if let Some(window) = self.0.upgrade() {
            window.dismiss_reminders(&[id]);
            window.reminder_handled(id);
        }
    }

    fn settings(&self) -> gio::Settings {
        self.0
            .upgrade()
            .map_or_else(tasku::settings::new, |window| window.settings.clone())
    }

    fn parent(&self) -> Option<gtk::Widget> {
        self.0
            .upgrade()
            .map(|window| window.window.clone().upcast())
    }
}

pub struct RemindersPage {
    window: Weak<Window>,
    handler: Rc<dyn Handler>,
    stack: gtk::Stack,
    scrolled: gtk::ScrolledWindow,
    list: gtk::Box,
    cards: RefCell<Vec<Card>>,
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
            handler: Rc::new(WindowHandler(Rc::downgrade(window))),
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
            let card = reminder_card::build(task, notification.fired, &self.handler);
            card.row.set_expanded(expanded.contains(&task.id));
            self.list.append(&card.card);
            cards.push(card);
        }
        self.stack
            .set_visible_child_name(if cards.is_empty() { "empty" } else { "list" });
        self.cards.replace(cards);
    }

    pub fn focus(&self, id: i64, snooze: bool) {
        let Some((card, row, toggle)) = self
            .cards
            .borrow()
            .iter()
            .find(|card| card.id == id)
            .map(|card| (card.card.clone(), card.row.clone(), card.snooze.clone()))
        else {
            return;
        };
        row.set_expanded(true);
        if snooze {
            toggle.set_active(true);
        }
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
    pub fn arrange(self: &Rc<Self>, focus: Option<i64>, snooze: bool) {
        let weak = Rc::downgrade(self);
        self.scrolled.add_tick_callback(move |scrolled, _| {
            let Some(this) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if scrolled.height() <= 0 || this.list.width() <= 0 {
                return glib::ControlFlow::Continue;
            }
            this.expand_to_fit(focus, snooze);
            glib::ControlFlow::Break
        });
    }

    fn height(widget: &impl IsA<gtk::Widget>, width: i32) -> i32 {
        widget.measure(gtk::Orientation::Vertical, width).1
    }

    /// Expands cards from the top while the header of the next one still
    /// shows.
    fn expand_to_fit(&self, focus: Option<i64>, snooze: bool) {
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
            self.focus(id, snooze);
        }
    }
}
