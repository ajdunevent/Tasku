use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use chrono::Utc;
use gettextrs::gettext;
use gtk::gio;

use tasku::config::{APP_ID, VERSION};
use tasku::notify::{self, action};
use tasku::store::Store;
use tasku::{actions, service, settings};

use super::window::Window;
use super::{preferences, reminder_popup, service_link};

thread_local! {
    static WINDOW: RefCell<Option<Rc<Window>>> = const { RefCell::new(None) };
}

fn current_window() -> Option<Rc<Window>> {
    WINDOW.with(|window| window.borrow().clone())
}

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(service::window_id())
        .resource_base_path("/net/dunevent/Tasku")
        .build();
    app.add_main_option(
        "new-task",
        glib::Char::from(b'n'),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        &gettext("Open with a new task"),
        None,
    );
    app.connect_handle_local_options(|app, options| {
        if !options.contains("new-task") {
            return std::ops::ControlFlow::Continue(());
        }
        if let Err(err) = app.register(None::<&gio::Cancellable>) {
            log::warn!("Could not start Tasku: {err}");
            return std::ops::ControlFlow::Break(glib::ExitCode::FAILURE);
        }
        app.activate_action("new-task", None);
        std::ops::ControlFlow::Break(glib::ExitCode::SUCCESS)
    });
    app.connect_startup(startup);
    app.connect_activate(|app| {
        present(app);
    });
    app.run()
}

fn present(app: &adw::Application) -> Option<Rc<Window>> {
    if let Some(window) = current_window() {
        window.present();
        return Some(window);
    }
    let store = match Store::open_default() {
        Ok(store) => store,
        Err(err) => {
            log::error!("Could not open the task database: {err}");
            let dialog = adw::AlertDialog::new(
                Some(&gettext("Tasks Could Not Be Opened")),
                Some(&err.to_string()),
            );
            dialog.add_response("close", &gettext("_Close"));
            let window = adw::ApplicationWindow::builder().application(app).build();
            window.present();
            dialog.connect_response(None, move |_, _| window.close());
            if let Some(window) = app.active_window() {
                dialog.present(Some(&window));
            }
            return None;
        }
    };
    let window = Window::new(app, store);
    window.window.connect_destroy(|_| {
        WINDOW.with(|window| window.replace(None));
    });
    WINDOW.with(|cell| cell.replace(Some(window.clone())));
    window.present();
    service_link::connect();
    if window.settings.boolean("run-in-background") {
        service_link::request_background(true);
    }
    Some(window)
}

/// Notification buttons can start this process without a window, so the
/// change is made directly when there is none.
pub(super) fn without_window(f: impl FnOnce(&mut Store) -> tasku::store::Result<()>) {
    match Store::open_default() {
        Ok(mut store) => {
            if let Err(err) = f(&mut store) {
                log::warn!("Could not change the task: {err}");
            }
        }
        Err(err) => log::warn!("Could not open the task database: {err}"),
    }
    service_link::reload();
    service_link::sync_soon();
}

fn task_action(app: &adw::Application, name: &str, f: impl Fn(&adw::Application, i64) + 'static) {
    let action = gio::SimpleAction::new(name, Some(glib::VariantTy::INT64));
    let app_weak = app.downgrade();
    action.connect_activate(move |_, value| {
        let (Some(app), Some(id)) = (app_weak.upgrade(), value.and_then(|v| v.get::<i64>())) else {
            return;
        };
        f(&app, id);
    });
    app.add_action(&action);
}

fn startup(app: &adw::Application) {
    gtk::Window::set_default_icon_name(APP_ID);
    let display_settings = settings::new();
    settings::apply_display(&display_settings);
    super::appearance::watch(display_settings);
    let add = |name: &str, f: fn(&adw::Application)| {
        let action = gio::SimpleAction::new(name, None);
        let app_weak = app.downgrade();
        action.connect_activate(move |_, _| {
            if let Some(app) = app_weak.upgrade() {
                f(&app);
            }
        });
        app.add_action(&action);
    };
    add("quit", |app| match current_window() {
        Some(window) if window.settings.boolean("run-in-background") => confirm_quit(&window),
        Some(window) => quit(&window),
        None => app.quit(),
    });
    add("preferences", |app| {
        if let Some(window) = present(app) {
            preferences::show(&window);
        }
    });
    add("about", |_| show_about());
    add("new-task", |app| {
        if let Some(window) = present(app) {
            window.focus_quick_add();
        }
    });
    add("sync", |_| service_link::sync());
    add("refresh", |_| {
        if let Some(window) = current_window() {
            window.refresh();
        }
    });
    app.set_accels_for_action("app.quit", &["<Control>q"]);
    app.set_accels_for_action("app.preferences", &["<Control>comma"]);
    app.set_accels_for_action("window.close", &["<Control>w"]);

    task_action(app, action::OPEN_TASK, |app, id| {
        if let Some(window) = present(app) {
            window.open_task(id);
        }
    });
    task_action(app, action::SHOW_REMINDERS, |app, id| {
        show_reminder(app, (id != 0).then_some(id), false);
    });
    task_action(app, action::STOP_TIMER, |_, id| match current_window() {
        Some(window) => window.stop_timer(Some(id)),
        None => without_window(|store| actions::stop_timer(store, id, Utc::now())),
    });
    {
        let stop_all = gio::SimpleAction::new(action::STOP_TIMERS, None);
        stop_all.connect_activate(|_, _| match current_window() {
            Some(window) => window.stop_timer(None),
            None => without_window(|store| actions::stop_all_timers(store, Utc::now())),
        });
        app.add_action(&stop_all);
    }
    task_action(app, action::COMPLETE, |app, id| {
        app.withdraw_notification(&notify::id(id));
        match current_window() {
            Some(window) => window.set_completed(id, true),
            None => {
                without_window(|store| {
                    actions::set_completed(store, id, true, Utc::now()).map(drop)
                });
                tasku::feedback::task_completed(&settings::new());
            }
        }
    });
    task_action(app, action::SNOOZE, |app, id| {
        show_reminder(app, Some(id), true);
    });
    task_action(app, action::DISMISS, |app, id| {
        app.withdraw_notification(&notify::id(id));
        match current_window() {
            Some(window) => window.dismiss_reminders(&[id]),
            None => without_window(|store| actions::dismiss(store, &[id], Utc::now())),
        }
    });
}

/// On Phosh with no window open, a reminder opens on its own over the
/// wallpaper; otherwise the window shows it.
fn show_reminder(app: &adw::Application, focus: Option<i64>, snooze: bool) {
    let fresh = current_window().is_none();
    if fresh && tasku::background::is_phosh() {
        reminder_popup::show(app, focus, snooze);
        return;
    }
    if let Some(window) = present(app) {
        window.show_reminders(focus, snooze);
        if fresh && let Some(id) = focus {
            window.open_for_reminder(id);
        }
    }
}

fn confirm_quit(window: &Rc<Window>) {
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Quit Tasku?"))
        .body(gettext(
            "Until Tasku is opened again or you next log in, reminders won't arrive, \
             location reminders won't be checked, and tasks won't sync.",
        ))
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("quit", &gettext("_Quit"));
    dialog.set_response_appearance("quit", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let target = window.clone();
    dialog.connect_response(Some("quit"), move |_, _| quit(&target));
    dialog.present(Some(&window.window));
}

/// Closing first lets the window's last calls reach the service before it
/// is told to quit.
fn quit(window: &Window) {
    window.window.close();
    service_link::quit_service();
}

fn show_about() {
    let about = adw::AboutDialog::builder()
        .application_name(gettext("Tasku"))
        .application_icon(APP_ID)
        .developer_name("Tasku contributors")
        .version(VERSION)
        .website("https://dev.dunevent.net/aj/Tasku")
        .issue_url("https://dev.dunevent.net/aj/Tasku/issues")
        .license_type(gtk::License::Gpl30)
        .comments(gettext(
            "A task manager for Linux phones, inspired by Tasks.org for Android",
        ))
        .build();
    about.add_link(&gettext("Donate"), "https://dunevent.net/donate");
    about.add_credit_section(
        Some(&gettext("Inspired by")),
        &["Tasks.org by Alex Baker https://tasks.org"],
    );
    let parent = current_window().map(|window| window.window.clone());
    about.present(parent.as_ref());
}
