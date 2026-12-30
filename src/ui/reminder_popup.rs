//! Phosh draws only the wallpaper under the top maximized window, so this
//! window's dimmed background shows the wallpaper.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use chrono::{DateTime, Utc};
use gtk::{gio, glib};

use tasku::store::Store;
use tasku::{actions, notify, settings};

use super::application::without_window;
use super::reminder_card::{self, Card, Handler};
use super::service_link;

thread_local! {
    static POPUP: RefCell<Option<Rc<Popup>>> = const { RefCell::new(None) };
}

struct Popup {
    app: adw::Application,
    window: adw::ApplicationWindow,
    list: gtk::Box,
    cards: RefCell<Vec<Card>>,
    settings: gio::Settings,
}

struct PopupHandler(Weak<Popup>);

impl Popup {
    fn handled(&self, id: i64) {
        self.app.withdraw_notification(&notify::id(id));
        let mut cards = self.cards.borrow_mut();
        if let Some(index) = cards.iter().position(|card| card.id == id) {
            self.list.remove(&cards.remove(index).card);
        }
        if cards.is_empty() {
            self.window.close();
        }
    }
}

impl Handler for PopupHandler {
    fn complete(&self, id: i64) {
        let Some(popup) = self.0.upgrade() else {
            return;
        };
        without_window(|store| actions::set_completed(store, id, true, Utc::now()).map(drop));
        tasku::feedback::task_completed(&popup.settings);
        popup.handled(id);
    }

    fn snooze(&self, id: i64, at: DateTime<Utc>) {
        if let Some(popup) = self.0.upgrade() {
            without_window(|store| actions::snooze_until(store, &[id], at, Utc::now()));
            popup.handled(id);
        }
    }

    fn edit(&self, id: i64) {
        if let Some(popup) = self.0.upgrade() {
            popup.window.close();
            popup
                .app
                .activate_action(notify::action::OPEN_TASK, Some(&id.to_variant()));
        }
    }

    fn dismiss(&self, id: i64) {
        if let Some(popup) = self.0.upgrade() {
            without_window(|store| actions::dismiss(store, &[id], Utc::now()));
            popup.handled(id);
        }
    }

    fn settings(&self) -> gio::Settings {
        self.0
            .upgrade()
            .map_or_else(settings::new, |popup| popup.settings.clone())
    }

    fn parent(&self) -> Option<gtk::Widget> {
        self.0.upgrade().map(|popup| popup.window.clone().upcast())
    }
}

/// One reminder, or every waiting reminder for `None`.
pub fn show(app: &adw::Application, focus: Option<i64>, snooze: bool) {
    if let Some(popup) = POPUP.with(|popup| popup.borrow_mut().take()) {
        popup.window.close();
    }
    let store = match Store::open_default() {
        Ok(store) => store,
        Err(err) => {
            log::warn!("Could not open the task database: {err}");
            return;
        }
    };
    let reminders: Vec<_> = store
        .notifications()
        .unwrap_or_default()
        .into_iter()
        .rev()
        .filter(|notification| focus.is_none_or(|id| notification.task_id == id))
        .filter_map(|notification| {
            let task = store.task(notification.task_id).ok().flatten()?;
            (!task.is_completed() && task.deleted.is_none()).then_some((task, notification.fired))
        })
        .collect();
    if reminders.is_empty() {
        return;
    }

    let list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(
            &adw::Clamp::builder()
                .child(&list)
                .margin_top(12)
                .margin_bottom(6)
                .margin_start(12)
                .margin_end(12)
                .build(),
        )
        .build();
    let close = gtk::Button::builder()
        .child(&gtk::Image::from_icon_name("pan-up-symbolic"))
        .tooltip_text(gettextrs::gettext("Close"))
        .height_request(44)
        .css_classes(["card"])
        .build();
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    column.append(&scrolled);
    column.append(
        &adw::Clamp::builder()
            .child(&backed(&close))
            .margin_top(6)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build(),
    );
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .content(&column)
        .build();
    window.add_css_class("reminder-popup");
    window.maximize();

    let popup = Rc::new(Popup {
        app: app.clone(),
        window: window.clone(),
        list: list.clone(),
        cards: RefCell::default(),
        settings: settings::new(),
    });
    let handler: Rc<dyn Handler> = Rc::new(PopupHandler(Rc::downgrade(&popup)));
    let single = reminders.len() == 1;
    let mut cards = Vec::new();
    for (task, fired) in &reminders {
        let card = reminder_card::build(task, *fired, &handler);
        if single || focus.is_some() {
            card.row.set_expanded(true);
            card.snooze.set_active(snooze);
        }
        list.append(&backed(&card.card));
        cards.push(card);
    }
    popup.cards.replace(cards);

    let weak = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape
            && let Some(window) = weak.upgrade()
        {
            window.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    window.connect_close_request(|_| {
        // Phosh closed the notification when it was tapped, so a reminder
        // left unhandled is posted again.
        if let Some(popup) = POPUP.with(|popup| popup.borrow_mut().take())
            && !popup.cards.borrow().is_empty()
        {
            service_link::renotify();
        }
        glib::Propagation::Proceed
    });
    POPUP.with(|slot| slot.replace(Some(popup)));
    window.present();
}

/// Cards are translucent in dark styles, so each sits on an opaque backing
/// to keep the dimmed background out of it.
fn backed(widget: &impl IsA<gtk::Widget>) -> gtk::Box {
    let backing = gtk::Box::builder()
        .css_classes(["reminder-popup-backing"])
        .build();
    backing.append(widget);
    widget.set_hexpand(true);
    backing
}
