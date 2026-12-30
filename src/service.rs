use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::path::Path;
use std::rc::{Rc, Weak};

use chrono::{DateTime, Duration, Utc};
use gettextrs::gettext;
use gio::prelude::*;

use crate::config::APP_ID;
use crate::location::{self, Fix, Tracker};
use crate::model::{Place, Task};
use crate::notify::{self, action as notify_action};
use crate::reminders::{self, ReminderSettings};
use crate::store::Store;
use crate::sync_times::{SyncTimes, sync_times};
use crate::wake_timer::WallClockTimer;
use crate::{actions, background, dates, settings, waked};

pub mod action {
    pub const RELOAD: &str = "reload";
    /// Takes effect once the service has finished its work.
    pub const QUIT: &str = "quit";
    pub const SYNC: &str = "sync";
    pub const SYNC_SOON: &str = "sync-soon";
    /// Takes a task ID.
    pub const HOLD: &str = "hold";
    /// Takes a task ID.
    pub const RELEASE: &str = "release";
    pub const RENOTIFY: &str = "renotify";
    /// Stateful, holding the running version. Missing before 0.1.6.
    pub const VERSION: &str = "version";
}

const SYNC_DELAY_SECONDS: u32 = 10;

/// A task being edited gets no reminders until this long after the last touch,
/// or until its editor closes.
const HOLD_SECONDS: i64 = 60;

/// Flatpak creates this in a running app's files once another version has
/// replaced it.
const UPDATED_MARKER: &str = "/app/.updated";
/// Flatpak is still finishing the update when the marker appears.
const UPDATE_SETTLE_SECONDS: u32 = 5;
const RESTART_RETRY_SECONDS: u32 = 60;
const RESTART_RETRIES: u32 = 3;

const LOCATION_SECONDS: u32 = 60;
const LOCATION_METERS: u32 = 25;

/// Deleted tasks are kept this long for undo before they are removed.
const KEEP_DELETED_DAYS: i64 = 7;

/// The service owns the app ID, so notification actions and the shell's
/// activations reach it rather than the window.
pub fn id() -> String {
    APP_ID.to_owned()
}

pub fn window_id() -> String {
    format!("{APP_ID}.Window")
}

/// The object path GApplication exports an application ID's actions on.
pub fn object_path(id: &str) -> String {
    format!("/{}", id.replace('.', "/").replace('-', "_"))
}

pub fn run() -> glib::ExitCode {
    let app = gio::Application::new(Some(&id()), gio::ApplicationFlags::ALLOW_REPLACEMENT);
    let service: Rc<RefCell<Option<Rc<Service>>>> = Rc::default();
    let started = service.clone();
    app.connect_startup(move |app| match Service::new(app) {
        Ok(created) => {
            created.start();
            started.replace(Some(created));
        }
        Err(err) => log::error!("Could not open the task database: {err}"),
    });
    app.connect_name_lost(move |_| {
        service
            .borrow()
            .as_ref()
            .is_some_and(|service| service.finish_after_replacement())
    });
    // Phosh activates a notification's app on every tap, so this is
    // ignored. GLib warns when `activate` has no handler.
    app.connect_activate(|_| {});
    app.run()
}

/// Child processes die with the service's sandbox, so exiting waits for them.
#[derive(Debug, Clone, Copy, Default)]
struct Work {
    syncing: bool,
    sync_waiting: bool,
    speaking: bool,
    editing: bool,
}

/// The accounts to sync.
#[derive(Debug, Clone)]
enum Scope {
    All,
    Only(BTreeSet<i64>),
}

impl Scope {
    fn and(self, other: Scope) -> Scope {
        match (self, other) {
            (Scope::Only(mut ids), Scope::Only(more)) => {
                ids.extend(more);
                Scope::Only(ids)
            }
            _ => Scope::All,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Exit {
    Quit,
    Restart,
}

impl Work {
    fn is_done(self) -> bool {
        !(self.syncing || self.sync_waiting || self.speaking || self.editing)
    }

    fn exit(self, quit: bool, updated: bool) -> Option<Exit> {
        match (self.is_done(), quit, updated) {
            (true, true, _) => Some(Exit::Quit),
            (true, false, true) => Some(Exit::Restart),
            _ => None,
        }
    }
}

type Handler = Box<dyn Fn(&Rc<Service>, Option<&glib::Variant>)>;

pub struct Service {
    app: gio::Application,
    settings: gio::Settings,
    store: RefCell<Store>,
    timer: RefCell<Option<WallClockTimer>>,
    hold: RefCell<Option<gio::ApplicationHoldGuard>>,
    next: Cell<Option<DateTime<Utc>>>,
    syncing: Cell<bool>,
    sync_next: RefCell<Option<Scope>>,
    /// When all accounts, and when single ones, last began to sync.
    synced: Cell<DateTime<Utc>>,
    synced_accounts: RefCell<HashMap<i64, DateTime<Utc>>>,
    sync_soon: RefCell<Option<glib::SourceId>>,
    sync_timer: RefCell<Option<glib::SourceId>>,
    shown: RefCell<BTreeSet<i64>>,
    summary: Cell<Option<usize>>,
    /// Whether the screen is locked, so reminders use discreet titles.
    locked: Cell<bool>,
    lock_watch: RefCell<Option<gio::SignalSubscription>>,
    update_watch: RefCell<Option<gio::FileMonitor>>,
    update_seen: Cell<bool>,
    restart: Cell<bool>,
    restarts_failed: Cell<u32>,
    replacing: Cell<bool>,
    quit: Cell<bool>,
    /// Whether another copy has taken the name and handles reminders now.
    replaced: Cell<bool>,
    first_show: Cell<bool>,
    tracker: RefCell<Option<Rc<Tracker>>>,
    tracked: RefCell<Vec<Place>>,
    /// Which side of each tracked place the last clear fix was on.
    inside: RefCell<HashMap<i64, bool>>,
    reasons: RefCell<HashMap<i64, String>>,
    shown_timers: RefCell<Vec<i64>>,
    holds: RefCell<HashMap<i64, DateTime<Utc>>>,
    speech: Rc<Speech>,
}

impl Service {
    fn new(app: &gio::Application) -> Result<Rc<Self>, rusqlite::Error> {
        let store = Store::open_default()?;
        store.use_small_cache()?;
        Ok(Rc::new_cyclic(|service| Self {
            app: app.clone(),
            settings: settings::new(),
            store: RefCell::new(store),
            timer: RefCell::default(),
            hold: RefCell::default(),
            next: Cell::new(None),
            syncing: Cell::new(false),
            sync_next: RefCell::default(),
            synced: Cell::new(Utc::now()),
            synced_accounts: RefCell::default(),
            sync_soon: RefCell::default(),
            sync_timer: RefCell::default(),
            shown: RefCell::default(),
            summary: Cell::new(None),
            locked: Cell::new(false),
            lock_watch: RefCell::new(None),
            update_watch: RefCell::new(None),
            update_seen: Cell::new(false),
            restart: Cell::new(false),
            restarts_failed: Cell::new(0),
            replacing: Cell::new(false),
            quit: Cell::new(false),
            replaced: Cell::new(false),
            first_show: Cell::new(true),
            tracker: RefCell::default(),
            tracked: RefCell::default(),
            inside: RefCell::default(),
            reasons: RefCell::default(),
            shown_timers: RefCell::default(),
            holds: RefCell::default(),
            speech: Rc::new(Speech {
                app: app.clone(),
                speaking: RefCell::default(),
                queue: RefCell::default(),
                service: service.clone(),
            }),
        }))
    }

    fn start(self: &Rc<Self>) {
        settings::apply_display(&self.settings);
        self.setup_actions();
        quit_old_service();
        self.watch_lock();
        self.watch_updates();
        let weak = Rc::downgrade(self);
        self.tracker.replace(Some(Tracker::new(move |fix| {
            if let Some(this) = weak.upgrade() {
                this.located(fix);
            }
        })));
        let weak = Rc::downgrade(self);
        match WallClockTimer::new(move || {
            if let Some(this) = weak.upgrade() {
                this.check();
            }
        }) {
            Ok(timer) => {
                self.timer.replace(Some(timer));
            }
            Err(err) => log::warn!("No wall-clock timer, reminders may be late: {err}"),
        }
        let weak = Rc::downgrade(self);
        self.settings.connect_changed(None, move |_, key| {
            let Some(this) = weak.upgrade() else { return };
            match key {
                "full-dates" | "markdown" => settings::apply_display(&this.settings),
                "run-in-background" => this.check_lifetime(),
                "sync-interval" => this.schedule_sync(),
                "silence-eds-reminders" => this.apply_eds(),
                "wake-for-reminders"
                | "default-reminder-time"
                | "quiet-hours"
                | "quiet-hours-start"
                | "quiet-hours-end" => this.check(),
                "group-reminders-at" | "persistent-reminders" => {
                    this.summary.set(None);
                    this.shown.borrow_mut().clear();
                    this.show_notifications(&[]);
                }
                _ => {}
            }
        });
        let cutoff = Utc::now() - Duration::days(KEEP_DELETED_DAYS);
        if let Err(err) = self.store.borrow().purge_deleted(cutoff) {
            log::warn!("Could not remove old deleted tasks: {err}");
        }
        crate::files::prune(&self.store.borrow());
        self.check_lifetime();
        self.check();
        self.schedule_sync();
        self.apply_eds();
    }

    /// Posts every waiting reminder's notification again, replacing those
    /// still showing.
    fn renotify(self: &Rc<Self>) {
        self.shown.borrow_mut().clear();
        self.summary.set(None);
        self.check();
    }

    /// Follows the session's lock state, which Phosh reports to logind.
    fn watch_lock(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(session) = crate::lockscreen::session().await else {
                log::debug!("The session's lock state is unavailable");
                return;
            };
            let Some(this) = weak.upgrade() else { return };
            this.set_locked(session.locked);
            let weak = Rc::downgrade(&this);
            let subscription = crate::lockscreen::watch(&session, move |locked| {
                if let Some(this) = weak.upgrade() {
                    this.set_locked(locked);
                }
            });
            this.lock_watch.replace(Some(subscription));
        });
    }

    /// Restarts as the newer version once one is installed, since an update
    /// leaves this process running.
    fn watch_updates(self: &Rc<Self>) {
        if !background::is_flatpak() {
            return;
        }
        let marker = gio::File::for_path(UPDATED_MARKER);
        match marker.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
            Ok(monitor) => {
                let weak = Rc::downgrade(self);
                monitor.connect_changed(move |_, _, _, _| {
                    if let Some(this) = weak.upgrade() {
                        this.check_updated();
                    }
                });
                self.update_watch.replace(Some(monitor));
            }
            Err(err) => log::warn!("Could not watch for updates: {err}"),
        }
        self.check_updated();
    }

    fn check_updated(self: &Rc<Self>) {
        if self.update_seen.get() || !Path::new(UPDATED_MARKER).exists() {
            return;
        }
        self.update_seen.set(true);
        self.restart_in(UPDATE_SETTLE_SECONDS);
    }

    fn restart_in(self: &Rc<Self>, seconds: u32) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local_once(seconds, move || {
            if let Some(this) = weak.upgrade() {
                this.restart.set(true);
                this.exit_when_done();
            }
        });
    }

    fn work(&self) -> Work {
        Work {
            syncing: self.syncing.get(),
            sync_waiting: self.sync_next.borrow().is_some() || self.sync_soon.borrow().is_some(),
            speaking: self.speech.speaking.borrow().is_some(),
            editing: !self.holds.borrow().is_empty(),
        }
    }

    /// Decided when idle, since callers may start more work after this.
    fn exit_when_done(self: &Rc<Self>) {
        if !self.quit.get() && !self.restart.get() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(this) = weak.upgrade() else { return };
            match this.work().exit(this.quit.get(), this.restart.get()) {
                Some(Exit::Quit) => this.app.quit(),
                Some(Exit::Restart) => {
                    if let Some(bus) = this.app.dbus_connection() {
                        this.replace_with_installed(&bus);
                    }
                }
                None => log::debug!("Waiting to exit: {:?}", this.work()),
            }
        });
    }

    /// Work can begin between asking for the newer copy and losing the name to
    /// it. Returns whether any is left to finish.
    fn finish_after_replacement(self: &Rc<Self>) -> bool {
        self.replaced.set(true);
        self.holds.borrow_mut().clear();
        if self.work().is_done() {
            return false;
        }
        log::info!("Replaced; finishing up first");
        if let Some(timer) = self.timer.take() {
            let _ = timer.disarm();
        }
        if let Some(source) = self.sync_timer.take() {
            source.remove();
        }
        if let Some(tracker) = self.tracker.take() {
            tracker.stop();
        }
        self.hold.replace(Some(self.app.hold()));
        self.quit.set(true);
        true
    }

    fn replace_with_installed(self: &Rc<Self>, bus: &gio::DBusConnection) {
        if self.replacing.replace(true) {
            return;
        }
        log::info!("A newer version is installed; restarting as it");
        let bytes = |s: &str| {
            let mut v = s.as_bytes().to_vec();
            v.push(0);
            v
        };
        let empty = |ty: &str| {
            glib::Variant::parse(Some(glib::VariantTy::new(ty).expect("type")), "{}")
                .expect("empty dict")
        };
        let parameters = glib::Variant::tuple_from_iter([
            bytes("/").to_variant(),
            vec![bytes("tasku-service"), bytes("--gapplication-replace")].to_variant(),
            empty("a{uh}"),
            empty("a{ss}"),
            SPAWN_LATEST_VERSION.to_variant(),
            glib::VariantDict::new(None).end(),
        ]);
        let bus = bus.clone();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let Err(err) = bus
                .call_future(
                    Some(FLATPAK_PORTAL),
                    FLATPAK_PATH,
                    FLATPAK_PORTAL,
                    "Spawn",
                    Some(&parameters),
                    Some(glib::VariantTy::new("(u)").expect("type")),
                    gio::DBusCallFlags::NONE,
                    10_000,
                )
                .await
            {
                log::warn!("Could not start the newer version: {err}");
                let Some(this) = weak.upgrade() else { return };
                this.restart.set(false);
                this.replacing.set(false);
                let failed = this.restarts_failed.get() + 1;
                this.restarts_failed.set(failed);
                if failed <= RESTART_RETRIES {
                    this.restart_in(RESTART_RETRY_SECONDS);
                }
            }
        });
    }

    fn set_locked(self: &Rc<Self>, locked: bool) {
        if self.locked.replace(locked) != locked {
            self.renotify();
        }
    }

    fn apply_eds(&self) {
        let urls: Vec<String> = self
            .store
            .borrow()
            .lists()
            .unwrap_or_default()
            .into_iter()
            .filter(|list| list.account_id.is_some())
            .filter_map(|list| list.remote_url)
            .collect();
        let silence = self.settings.boolean("silence-eds-reminders");
        let silenced: Vec<String> = self
            .settings
            .strv("eds-silenced")
            .iter()
            .map(|uid| uid.to_string())
            .collect();
        if !silence && silenced.is_empty() {
            return;
        }
        let settings = self.settings.clone();
        glib::spawn_future_local(async move {
            let now = crate::eds::apply(&urls, silence, &silenced).await;
            if now != silenced {
                let refs: Vec<&str> = now.iter().map(String::as_str).collect();
                let _ = settings.set_strv("eds-silenced", refs);
            }
        });
    }

    fn setup_actions(self: &Rc<Self>) {
        let add = |name: &str, parameter: Option<&glib::VariantTy>, f: Handler| {
            let action = gio::SimpleAction::new(name, parameter);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, value| {
                if let Some(this) = weak.upgrade() {
                    f(&this, value);
                }
            });
            self.app.add_action(&action);
        };
        add(action::RELOAD, None, Box::new(|this, _| this.check()));
        self.app.add_action(&gio::SimpleAction::new_stateful(
            action::VERSION,
            None,
            &crate::config::VERSION.to_variant(),
        ));
        add(action::RENOTIFY, None, Box::new(|this, _| this.renotify()));
        add(action::SYNC, None, Box::new(|this, _| this.sync()));
        add(
            action::SYNC_SOON,
            None,
            Box::new(|this, _| this.sync_soon()),
        );
        add(
            action::QUIT,
            None,
            Box::new(|this, _| {
                this.quit.set(true);
                this.exit_when_done();
            }),
        );
        let id = glib::VariantTy::INT64;
        add(
            notify_action::COMPLETE,
            Some(id),
            Box::new(|this, value| {
                if let Some(task) = value.and_then(|v| v.get::<i64>()) {
                    this.complete(task);
                    this.sync_soon();
                    refresh_window_app();
                }
            }),
        );
        add(
            action::HOLD,
            Some(id),
            Box::new(|this, value| {
                if let Some(task) = value.and_then(|v| v.get::<i64>()) {
                    log::debug!("Holding reminders for task {task}");
                    let until = Utc::now() + Duration::seconds(HOLD_SECONDS);
                    this.holds.borrow_mut().insert(task, until);
                    this.check();
                }
            }),
        );
        add(
            action::RELEASE,
            Some(id),
            Box::new(|this, value| {
                if let Some(task) = value.and_then(|v| v.get::<i64>())
                    && this.holds.borrow_mut().remove(&task).is_some()
                {
                    log::debug!("Released reminders for task {task}");
                    this.check();
                }
            }),
        );
        add(
            notify_action::DISMISS,
            Some(id),
            Box::new(|this, value| {
                if let Some(task) = value.and_then(|v| v.get::<i64>()) {
                    if let Err(err) =
                        actions::dismiss(&mut this.store.borrow_mut(), &[task], Utc::now())
                    {
                        log::warn!("Could not dismiss task {task}: {err}");
                    }
                    this.check();
                    this.sync_soon();
                    refresh_window_app();
                }
            }),
        );
        add(
            notify_action::STOP_TIMER,
            Some(id),
            Box::new(|this, value| {
                if let Some(task) = value.and_then(|v| v.get::<i64>()) {
                    if let Err(err) =
                        actions::stop_timer(&mut this.store.borrow_mut(), task, Utc::now())
                    {
                        log::warn!("Could not stop the timer: {err}");
                    }
                    this.check();
                    refresh_window_app();
                }
            }),
        );
        add(
            notify_action::STOP_TIMERS,
            None,
            Box::new(|this, _| {
                if let Err(err) = actions::stop_all_timers(&mut this.store.borrow_mut(), Utc::now())
                {
                    log::warn!("Could not stop the timers: {err}");
                }
                this.check();
                refresh_window_app();
            }),
        );
        for name in [
            notify_action::OPEN_TASK,
            notify_action::SHOW_REMINDERS,
            notify_action::SNOOZE,
        ] {
            add(
                name,
                Some(id),
                Box::new(move |_, value| {
                    if let Some(task) = value.and_then(|v| v.get::<i64>()) {
                        forward_to_window_app(name, task);
                    }
                }),
            );
        }
    }

    fn has_accounts(&self) -> bool {
        self.store
            .borrow()
            .accounts()
            .is_ok_and(|accounts| !accounts.is_empty())
    }

    fn schedule_sync(self: &Rc<Self>) {
        if let Some(source) = self.sync_timer.take() {
            source.remove();
        }
        let minutes = self.settings.int("sync-interval");
        if minutes <= 0 {
            return;
        }
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_seconds_local(minutes as u32 * 60, move || {
            if let Some(this) = weak.upgrade() {
                this.sync();
            }
            glib::ControlFlow::Continue
        });
        self.sync_timer.replace(Some(source));
    }

    /// Syncs a little after the last of a burst of edits.
    fn sync_soon(self: &Rc<Self>) {
        if let Some(source) = self.sync_soon.take() {
            source.remove();
        }
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_seconds_local_once(SYNC_DELAY_SECONDS, move || {
            if let Some(this) = weak.upgrade() {
                this.sync_soon.replace(None);
                this.sync();
                this.exit_when_done();
            }
        });
        self.sync_soon.replace(Some(source));
    }

    fn sync(self: &Rc<Self>) {
        if self.has_accounts() {
            self.sync_scope(Scope::All);
        }
    }

    /// Runs `tasku-sync` in its own process, so none of its memory stays here.
    fn sync_scope(self: &Rc<Self>, scope: Scope) {
        let mut args = vec![];
        match &scope {
            Scope::All => self.synced.set(Utc::now()),
            Scope::Only(ids) => {
                for id in ids {
                    self.synced_accounts.borrow_mut().insert(*id, Utc::now());
                    args.extend(["--account".to_owned(), id.to_string()]);
                }
            }
        }
        if self.syncing.get() {
            let waiting = self.sync_next.take();
            self.sync_next.replace(Some(match waiting {
                Some(waiting) => waiting.and(scope),
                None => scope,
            }));
            return;
        }
        let program = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("tasku-sync")))
            .unwrap_or_else(|| "tasku-sync".into());
        log::debug!("Syncing {scope:?}");
        let mut command = vec![program.as_os_str()];
        command.extend(args.iter().map(OsStr::new));
        let process = match gio::Subprocess::newv(&command, gio::SubprocessFlags::NONE) {
            Ok(process) => process,
            Err(err) => {
                log::warn!("Could not start tasku-sync: {err}");
                return;
            }
        };
        self.syncing.set(true);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let _ = process.wait_future().await;
            let Some(this) = weak.upgrade() else { return };
            this.syncing.set(false);
            this.check();
            this.apply_eds();
            refresh_window_app();
            let waiting = this.sync_next.take();
            if let Some(scope) = waiting {
                this.sync_scope(scope);
            }
            this.exit_when_done();
        });
    }

    /// Kept alive while reminders should run in the background; otherwise it
    /// exits a little after the window app stops asking.
    fn check_lifetime(&self) {
        if self.settings.boolean("run-in-background") {
            if self.hold.borrow().is_none() {
                self.hold.replace(Some(self.app.hold()));
            }
        } else {
            self.app.set_inactivity_timeout(30_000);
            self.hold.replace(None);
        }
    }

    fn reminder_settings(&self) -> ReminderSettings {
        settings::reminder_settings(&self.settings)
    }

    fn complete(self: &Rc<Self>, task: i64) {
        match actions::set_completed(&mut self.store.borrow_mut(), task, true, Utc::now()) {
            Ok(_) => crate::feedback::task_completed(&self.settings),
            Err(err) => log::warn!("Could not complete task {task}: {err}"),
        }
        self.check();
    }

    /// Grouped reminders stay grouped until one is left, so handling one does
    /// not repost the rest as new notifications.
    fn show_notifications(&self, fresh: &[i64]) {
        let (rows, tasks) = {
            let store = self.store.borrow();
            if let Err(err) = store.prune_notifications() {
                log::warn!("Could not clear handled reminders: {err}");
            }
            let rows = match store.notifications() {
                Ok(rows) => rows,
                Err(err) => {
                    log::warn!("Could not read reminders: {err}");
                    return;
                }
            };
            let tasks: HashMap<i64, crate::model::Task> = rows
                .iter()
                .filter_map(|row| store.task(row.task_id).ok().flatten())
                .map(|task| (task.id, task))
                .collect();
            (rows, tasks)
        };
        let rows: Vec<i64> = rows
            .iter()
            .map(|row| row.task_id)
            .filter(|id| tasks.contains_key(id))
            .collect();
        self.reasons.borrow_mut().retain(|id, _| rows.contains(id));
        // Phosh's portal forgets a resident notification once it is tapped,
        // leaving it stuck in the tray and duplicated when posted again.
        let persistent = self.settings.boolean("persistent-reminders") && !background::is_phosh();
        let group_at = usize::try_from(self.settings.int("group-reminders-at")).unwrap_or(0);
        let grouped = group_at > 0
            && (rows.len() >= group_at || (self.summary.get().is_some() && rows.len() > 1));

        let wanted: BTreeSet<i64> = if grouped {
            BTreeSet::new()
        } else {
            rows.iter().copied().collect()
        };
        let stale: Vec<i64> = self.shown.borrow().difference(&wanted).copied().collect();
        for id in stale {
            notify::withdraw(&self.app, &notify::id(id));
        }
        for id in &wanted {
            if fresh.contains(id) || !self.shown.borrow().contains(id) {
                let reason = self.reasons.borrow().get(id).cloned();
                notify::send(
                    &self.app,
                    &notify::reminder(&tasks[id], reason.as_deref(), persistent, self.locked.get()),
                );
            }
        }
        self.shown.replace(wanted);
        if self.settings.boolean("speak-reminders") {
            self.speech.queue.borrow_mut().extend(
                fresh
                    .iter()
                    .filter_map(|id| tasks.get(id))
                    .map(|task| crate::markdown::display_plain(task.public_title())),
            );
            self.speech.start();
        }

        if grouped {
            if !fresh.is_empty() || self.summary.get() != Some(rows.len()) {
                let list: Vec<&crate::model::Task> = rows.iter().map(|id| &tasks[id]).collect();
                notify::send(
                    &self.app,
                    &notify::summary(&list, persistent, self.locked.get()),
                );
            }
            self.summary.set(Some(rows.len()));
        } else if self.summary.take().is_some() || self.first_show.get() {
            notify::withdraw(&self.app, notify::SUMMARY_ID);
        }
        self.first_show.set(false);
    }

    fn update_tracking(&self, tasks: &[Task]) {
        let (geofences, places) = {
            let store = self.store.borrow();
            match (store.geofences(), store.places()) {
                (Ok(geofences), Ok(places)) => (geofences, places),
                (Err(err), _) | (_, Err(err)) => {
                    log::warn!("Could not read places: {err}");
                    return;
                }
            }
        };
        let open: Vec<i64> = tasks
            .iter()
            .filter(|task| !task.is_completed() && task.deleted.is_none())
            .map(|task| task.id)
            .collect();
        let tracked: Vec<Place> = places
            .into_iter()
            .filter(|place| {
                geofences.values().any(|geofence| {
                    geofence.place_id == place.id
                        && (geofence.arrival || geofence.departure)
                        && open.contains(&geofence.task_id)
                })
            })
            .collect();
        self.inside
            .borrow_mut()
            .retain(|id, _| tracked.iter().any(|place| place.id == *id));
        let tracker = self.tracker.borrow().clone();
        if let Some(tracker) = tracker {
            if tracked.is_empty() {
                tracker.stop();
            } else if !tracker.is_running() {
                tracker.start(false, LOCATION_SECONDS, LOCATION_METERS);
            }
        }
        self.tracked.replace(tracked);
    }

    fn show_timers(&self, tasks: &[Task]) {
        let timers = self.store.borrow().timers().unwrap_or_default();
        let mut running: Vec<(&Task, DateTime<Utc>)> = tasks
            .iter()
            .filter(|task| !task.is_completed() && task.deleted.is_none())
            .filter_map(|task| Some((task, timers.get(&task.id)?.started?)))
            .collect();
        running.sort_by_key(|(_, started)| *started);
        let ids: Vec<i64> = running.iter().map(|(task, _)| task.id).collect();
        if *self.shown_timers.borrow() == ids {
            return;
        }
        match notify::timers(&running) {
            Some(content) => notify::send(&self.app, &content),
            None => notify::withdraw(&self.app, notify::TIMERS_ID),
        }
        self.shown_timers.replace(ids);
    }

    /// The first clear fix for a place only records the side, as Tasks.org
    /// does not fire for where the phone already is.
    fn located(self: &Rc<Self>, fix: Fix) {
        let mut crossed: Vec<(i64, bool)> = Vec::new();
        for place in self.tracked.borrow().iter() {
            let distance = place.distance_to(fix.latitude, fix.longitude);
            let Some(now_inside) = location::side(distance, f64::from(place.radius), fix.accuracy)
            else {
                continue;
            };
            let before = self.inside.borrow_mut().insert(place.id, now_inside);
            if before.is_some_and(|before| before != now_inside) {
                crossed.push((place.id, now_inside));
            }
        }
        if crossed.is_empty() {
            return;
        }
        let now = Utc::now();
        let mut fired = Vec::new();
        {
            let store = self.store.borrow();
            let geofences = store.geofences().unwrap_or_default();
            let tracked = self.tracked.borrow();
            for (place_id, arrived) in crossed {
                let Some(place) = tracked.iter().find(|place| place.id == place_id) else {
                    continue;
                };
                let reason = if arrived {
                    gettext("Arrived at {place}")
                } else {
                    gettext("Left {place}")
                }
                .replace("{place}", &place.display_name());
                for geofence in geofences.values().filter(|geofence| {
                    geofence.place_id == place_id
                        && if arrived {
                            geofence.arrival
                        } else {
                            geofence.departure
                        }
                }) {
                    let open = store
                        .task(geofence.task_id)
                        .ok()
                        .flatten()
                        .is_some_and(|task| !task.is_completed() && task.deleted.is_none());
                    if !open {
                        continue;
                    }
                    if let Err(err) = store.add_notification(geofence.task_id, now, true) {
                        log::warn!("Could not record the reminder: {err}");
                        continue;
                    }
                    self.reasons
                        .borrow_mut()
                        .insert(geofence.task_id, reason.clone());
                    fired.push(geofence.task_id);
                }
            }
        }
        if !fired.is_empty() {
            self.show_notifications(&fired);
            refresh_window_app();
            let tasks: Vec<Task> = {
                let store = self.store.borrow();
                fired
                    .iter()
                    .filter_map(|id| store.task(*id).ok().flatten())
                    .collect()
            };
            let accounts: BTreeSet<i64> = self.accounts_of(&tasks).into_values().collect();
            if !accounts.is_empty() {
                self.sync_scope(Scope::Only(accounts));
            }
        }
    }

    /// Fires what is due and sets the timer for the next reminder.
    fn check(self: &Rc<Self>) {
        if self.replaced.get() {
            return;
        }
        let now = Utc::now();
        let settings = self.reminder_settings();
        let (tasks, alarms) = {
            let store = self.store.borrow();
            match (store.tasks(), store.alarms()) {
                (Ok(tasks), Ok(alarms)) => (tasks, alarms),
                (Err(err), _) | (_, Err(err)) => {
                    log::warn!("Could not read reminders: {err}");
                    return;
                }
            }
        };
        self.holds.borrow_mut().retain(|_, until| *until > now);
        let held: Vec<i64> = self.holds.borrow().keys().copied().collect();
        let free: Vec<Task> = tasks
            .iter()
            .filter(|task| !held.contains(&task.id))
            .cloned()
            .collect();
        let plan = reminders::plan(&free, &alarms, &settings, now);
        self.drop_stale(&free, &alarms, &settings, now);
        for id in &plan.fire {
            let Some(task) = tasks.iter().find(|task| task.id == *id) else {
                continue;
            };
            if let Err(err) = self.store.borrow().add_notification(task.id, now, false) {
                log::warn!("Could not record the reminder for task {id}: {err}");
            }
            let mut fired = task.clone();
            fired.reminder_last = Some(now);
            let store = self.store.borrow();
            let result = store
                .write_task(&fired)
                .and_then(|()| store.clear_snoozes(task.id));
            if let Err(err) = result {
                log::warn!("Could not record the reminder for task {id}: {err}");
            }
        }
        self.show_notifications(&plan.fire);
        self.update_tracking(&tasks);
        self.show_timers(&tasks);
        let plan = if plan.fire.is_empty() {
            plan
        } else {
            // Firing moved the tasks' last reminder, which changes their next one.
            let tasks: Vec<Task> = self
                .store
                .borrow()
                .tasks()
                .unwrap_or_default()
                .into_iter()
                .filter(|task| !held.contains(&task.id))
                .collect();
            reminders::plan(&tasks, &alarms, &settings, now)
        };
        let sync = self.sync_for_reminders(&tasks, &plan.coming, now);
        let hold_ends = self.holds.borrow().values().min().copied();
        let next = match (plan.next, hold_ends) {
            (Some(next), Some(end)) => Some(next.min(end)),
            (next, end) => next.or(end),
        };
        self.arm(next, &sync);
        self.exit_when_done();
    }

    /// Syncs the accounts whose reminders are about to fire or still show.
    fn sync_for_reminders(
        self: &Rc<Self>,
        tasks: &[Task],
        coming: &[(i64, DateTime<Utc>)],
        now: DateTime<Utc>,
    ) -> SyncTimes {
        let accounts = self.accounts_of(tasks);
        if accounts.is_empty() {
            return SyncTimes::default();
        }
        let of_account = |(task, time): (i64, DateTime<Utc>)| Some((*accounts.get(&task)?, time));
        let showing: Vec<_> = self
            .store
            .borrow()
            .notifications()
            .unwrap_or_default()
            .iter()
            .filter_map(|row| of_account((row.task_id, row.fired)))
            .collect();
        let coming: Vec<_> = coming.iter().copied().filter_map(of_account).collect();
        let last = |account: i64| {
            let single = self.synced_accounts.borrow().get(&account).copied();
            single.map_or(self.synced.get(), |single| single.max(self.synced.get()))
        };
        let times = sync_times(&coming, &showing, last, now);
        if !times.due.is_empty() {
            self.sync_scope(Scope::Only(times.due.clone()));
        }
        times
    }

    /// The account of each task that is in a synced list.
    fn accounts_of(&self, tasks: &[Task]) -> HashMap<i64, i64> {
        let lists: HashMap<i64, i64> = self
            .store
            .borrow()
            .lists()
            .unwrap_or_default()
            .iter()
            .filter_map(|list| Some((list.id, list.account_id?)))
            .collect();
        tasks
            .iter()
            .filter_map(|task| Some((task.id, *lists.get(&task.list_id)?)))
            .collect()
    }

    /// Unhandled time reminders whose reason went away, as when the due date
    /// moved later.
    fn drop_stale(
        &self,
        tasks: &[Task],
        alarms: &HashMap<i64, Vec<crate::model::Alarm>>,
        settings: &ReminderSettings,
        now: DateTime<Utc>,
    ) {
        let store = self.store.borrow();
        for row in store.notifications().unwrap_or_default() {
            if row.location {
                continue;
            }
            let Some(task) = tasks.iter().find(|task| task.id == row.task_id) else {
                continue;
            };
            let task_alarms = alarms.get(&task.id).map_or(&[][..], Vec::as_slice);
            if !reminders::still_due(task, task_alarms, settings, now)
                && let Err(err) = store.remove_notification(task.id)
            {
                log::warn!("Could not clear the reminder for task {}: {err}", task.id);
            }
        }
    }

    fn arm(&self, next: Option<DateTime<Utc>>, sync: &SyncTimes) {
        let earliest = |times: &[Option<DateTime<Utc>>]| times.iter().flatten().min().copied();
        let wake_at = earliest(&[next, sync.next_before_reminder]);
        let timer_at = earliest(&[wake_at, sync.next_while_showing]);
        self.next.set(next);
        if let Some(timer) = self.timer.borrow().as_ref() {
            let result = match timer_at {
                Some(next) => timer.arm(next),
                None => timer.disarm(),
            };
            if let Err(err) = result {
                log::warn!("Could not set the reminder timer: {err}");
            }
        }
        let wake = self.settings.boolean("wake-for-reminders");
        glib::spawn_future_local(async move {
            match wake_at {
                Some(wake_at) if wake => waked::update(wake_at.timestamp()).await,
                _ => waked::remove().await,
            }
        });
        log::debug!("Next reminder: {next:?}, timer: {timer_at:?}");
        if background::is_flatpak() {
            let status = match next {
                Some(next) => gettext("Next reminder {when}").replace(
                    "{when}",
                    &dates::format_when(crate::model::When::Time(next), Utc::now()),
                ),
                None => gettext("No reminders scheduled"),
            };
            glib::spawn_future_local(async move {
                if let Err(err) = background::set_status(&status).await {
                    log::debug!("Could not set the background status: {err}");
                }
            });
        }
    }
}

/// Titles are read one batch at a time, so voices never overlap.
struct Speech {
    app: gio::Application,
    speaking: RefCell<Option<gio::ApplicationHoldGuard>>,
    queue: RefCell<Vec<String>>,
    service: Weak<Service>,
}

impl Speech {
    fn start(self: &Rc<Self>) {
        if self.speaking.borrow().is_some() || self.queue.borrow().is_empty() {
            return;
        }
        let titles = self.queue.take();
        let program = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("tasku-speak")))
            .unwrap_or_else(|| "tasku-speak".into());
        let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
        launcher.setenv("PULSE_PROP", "media.role=event", true);
        let mut argv: Vec<&std::ffi::OsStr> = vec![program.as_os_str()];
        argv.extend(titles.iter().map(std::ffi::OsStr::new));
        let process = match launcher.spawn(&argv) {
            Ok(process) => process,
            Err(err) => {
                log::warn!("Could not start tasku-speak: {err}");
                return;
            }
        };
        self.speaking.replace(Some(self.app.hold()));
        let this = self.clone();
        glib::spawn_future_local(async move {
            let _ = process.wait_future().await;
            this.speaking.replace(None);
            this.start();
            if let Some(service) = this.service.upgrade() {
                service.exit_when_done();
            }
        });
    }
}

const FLATPAK_PORTAL: &str = "org.freedesktop.portal.Flatpak";
const FLATPAK_PATH: &str = "/org/freedesktop/portal/Flatpak";
const SPAWN_LATEST_VERSION: u32 = 2;

/// Before 0.1.2 the service ran as `<app ID>.Service`; one left running from
/// an update would keep sending its own reminders.
fn quit_old_service() {
    glib::spawn_future_local(async move {
        let Ok(connection) = gio::bus_get_future(gio::BusType::Session).await else {
            return;
        };
        let old = format!("{APP_ID}.Service");
        let parameters = glib::Variant::tuple_from_iter([
            action::QUIT.to_variant(),
            Vec::<glib::Variant>::new().to_variant(),
            glib::VariantDict::new(None).end(),
        ]);
        if connection
            .call_future(
                Some(&old),
                &object_path(&old),
                "org.freedesktop.Application",
                "ActivateAction",
                Some(&parameters),
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                5_000,
            )
            .await
            .is_ok()
        {
            log::info!("Stopped the service left running by an older version");
        }
    });
}

/// Tells a running window app to read the database again, without starting
/// one.
fn refresh_window_app() {
    glib::spawn_future_local(async move {
        let Ok(connection) = gio::bus_get_future(gio::BusType::Session).await else {
            return;
        };
        let parameters = glib::Variant::tuple_from_iter([
            "refresh".to_variant(),
            Vec::<glib::Variant>::new().to_variant(),
            glib::VariantDict::new(None).end(),
        ]);
        let _ = connection
            .call_future(
                Some(&window_id()),
                &object_path(&window_id()),
                "org.freedesktop.Application",
                "ActivateAction",
                Some(&parameters),
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                5_000,
            )
            .await;
    });
}

/// Hands a notification click to the window app, starting it if needed.
fn forward_to_window_app(action: &'static str, task: i64) {
    glib::spawn_future_local(async move {
        let Ok(connection) = gio::bus_get_future(gio::BusType::Session).await else {
            return;
        };
        let parameters = glib::Variant::tuple_from_iter([
            action.to_variant(),
            vec![task.to_variant()].to_variant(),
            glib::VariantDict::new(None).end(),
        ]);
        if let Err(err) = connection
            .call_future(
                Some(&window_id()),
                &object_path(&window_id()),
                "org.freedesktop.Application",
                "ActivateAction",
                Some(&parameters),
                None,
                gio::DBusCallFlags::NONE,
                -1,
            )
            .await
        {
            log::warn!("Could not open the task in Tasku: {err}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{Exit, Work};

    #[test]
    fn exits_only_when_asked() {
        assert_eq!(Work::default().exit(false, false), None);
        assert_eq!(Work::default().exit(false, true), Some(Exit::Restart));
        assert_eq!(Work::default().exit(true, false), Some(Exit::Quit));
        assert_eq!(Work::default().exit(true, true), Some(Exit::Quit));
    }

    #[test]
    fn any_work_delays_the_exit() {
        let idle = Work::default();
        for work in [
            Work {
                syncing: true,
                ..idle
            },
            Work {
                sync_waiting: true,
                ..idle
            },
            Work {
                speaking: true,
                ..idle
            },
            Work {
                editing: true,
                ..idle
            },
        ] {
            assert_eq!(work.exit(false, true), None, "{work:?}");
            assert_eq!(work.exit(true, false), None, "{work:?}");
        }
    }
}
