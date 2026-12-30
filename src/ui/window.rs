use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use adw::prelude::*;
use chrono::{Local, Utc};
use gettextrs::{gettext, ngettext};
use gtk::gio;

use tasku::actions::{self, Undo};
use tasku::dates;
use tasku::model::{Account, Geofence, Task, When};
use tasku::query::{self, Data, GroupKey, GroupMode, Item, View};
use tasku::settings;
use tasku::store::Store;

use super::reminders_page::RemindersPage;
use super::task_page::TaskPage;
use super::{dialogs, object, priority_name, service_link, symbols, task_row};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sidebar {
    /// The index of its key in `sidebar_sections`.
    Header(usize),
    View(View),
}

pub struct Window {
    pub app: adw::Application,
    pub window: adw::ApplicationWindow,
    pub settings: gio::Settings,
    pub store: RefCell<Store>,
    pub data: RefCell<Data>,
    view: Cell<View>,
    items: gio::ListStore,
    split: adw::OverlaySplitView,
    content_nav: adw::NavigationView,
    list_page: adw::NavigationPage,
    sidebar_list: gtk::ListBox,
    sidebar_views: RefCell<Vec<Sidebar>>,
    sidebar_sections: RefCell<Vec<String>>,
    list_stack: gtk::Stack,
    empty_page: adw::StatusPage,
    empty_button: gtk::Button,
    search_entry: gtk::SearchEntry,
    search_bar: gtk::SearchBar,
    view_menu_button: gtk::MenuButton,
    task_list: gtk::ListView,
    message_label: gtk::Label,
    undo_button: gtk::Button,
    undo: RefCell<Option<Undo>>,
    quick_add: gtk::Entry,
    editors: RefCell<Vec<Rc<TaskPage>>>,
    reminders: RefCell<Option<Rc<RemindersPage>>>,
    /// The reminder the window was opened for, until anything else is done.
    opened_for: Cell<Option<i64>>,
    /// The task being dragged, and where the drag started in its row.
    drag: Cell<Option<(i64, f64)>>,

    /// Tasks whose reminders the service holds while their editor is open.
    held: RefCell<BTreeSet<i64>>,
    last_hold: Cell<Option<std::time::Instant>>,
    list_header: adw::HeaderBar,
    selection_header: adw::HeaderBar,
    selection_title: gtk::Label,
    selection_bar: gtk::ActionBar,
    quick_box: gtk::Box,
    selecting: Cell<bool>,
    selected: RefCell<BTreeSet<i64>>,
    pub accounts: RefCell<Vec<Account>>,
    shown_errors: RefCell<HashMap<i64, String>>,
}

impl Window {
    pub fn new(app: &adw::Application, store: Store) -> Rc<Self> {
        let builder = gtk::Builder::from_resource("/net/dunevent/Tasku/ui/window.ui");
        let window: adw::ApplicationWindow = object(&builder, "window");
        window.set_application(Some(app));
        let settings = settings::new();
        bind_sidebar_toggles(&builder);

        let this = Rc::new(Self {
            app: app.clone(),
            window,
            settings,
            store: RefCell::new(store),
            data: RefCell::default(),
            view: Cell::new(View::MyTasks),
            items: gio::ListStore::new::<glib::BoxedAnyObject>(),
            split: object(&builder, "split"),
            content_nav: object(&builder, "content_nav"),
            list_page: object(&builder, "list_page"),
            sidebar_list: object(&builder, "sidebar_list"),
            sidebar_views: RefCell::default(),
            sidebar_sections: RefCell::default(),
            list_stack: object(&builder, "list_stack"),
            empty_page: object(&builder, "empty_page"),
            empty_button: object(&builder, "empty_button"),
            search_entry: object(&builder, "search_entry"),
            search_bar: object(&builder, "search_bar"),
            view_menu_button: object(&builder, "view_menu_button"),
            task_list: object(&builder, "task_list"),
            message_label: object(&builder, "message_label"),
            undo_button: object(&builder, "undo_button"),
            undo: RefCell::default(),
            quick_add: object(&builder, "quick_add"),
            editors: RefCell::default(),
            reminders: RefCell::default(),
            opened_for: Cell::new(None),
            drag: Cell::new(None),

            held: RefCell::default(),
            last_hold: Cell::new(None),
            list_header: object(&builder, "list_header"),
            selection_header: object(&builder, "selection_header"),
            selection_title: object(&builder, "selection_title"),
            selection_bar: object(&builder, "selection_bar"),
            quick_box: object(&builder, "quick_box"),
            selecting: Cell::new(false),
            selected: RefCell::default(),
            accounts: RefCell::default(),
            shown_errors: RefCell::default(),
        });
        this.connect_selection(&builder);
        this.setup();
        this
    }

    fn setup(self: &Rc<Self>) {
        let width = self.settings.int("window-width");
        let height = self.settings.int("window-height");
        self.window.set_default_size(width, height);
        if self.settings.boolean("is-maximized") {
            self.window.maximize();
        }
        {
            let weak = Rc::downgrade(self);
            self.window.connect_close_request(move |window| {
                if let Some(this) = weak.upgrade() {
                    this.commit_editor();
                    let (width, height) = window.default_size();
                    let _ = this.settings.set_int("window-width", width);
                    let _ = this.settings.set_int("window-height", height);
                    let _ = this
                        .settings
                        .set_boolean("is-maximized", window.is_maximized());
                }
                glib::Propagation::Proceed
            });
        }

        for key in [
            "sort-mode",
            "sort-ascending",
            "group-mode",
            "show-completed",
            "show-hidden",
            "subtask-sort",
            "subtask-ascending",
            "completed-sort",
            "completed-ascending",
            "show-completed-subtasks",
            "completed-at-bottom",
        ] {
            self.window.add_action(&self.settings.create_action(key));
        }
        {
            let weak = Rc::downgrade(self);
            self.settings.connect_changed(None, move |_, key| {
                let Some(this) = weak.upgrade() else { return };
                if matches!(
                    key,
                    "sort-mode"
                        | "sort-ascending"
                        | "group-mode"
                        | "show-completed"
                        | "show-hidden"
                        | "completed-expanded"
                        | "subtask-sort"
                        | "subtask-ascending"
                        | "completed-sort"
                        | "completed-ascending"
                        | "show-completed-subtasks"
                        | "completed-at-bottom"
                ) {
                    this.rebuild_items();
                }
                if matches!(
                    key,
                    "show-today"
                        | "show-recent"
                        | "hide-unused-tags"
                        | "hide-unused-places"
                        | "local-account"
                        | "show-filters"
                        | "show-tags"
                        | "show-places"
                ) {
                    this.rebuild_sidebar();
                }
                if matches!(key, "text-size" | "row-spacing") {
                    this.apply_list_style();
                }
                if matches!(
                    key,
                    "chip-appearance"
                        | "show-notes"
                        | "full-notes"
                        | "full-titles"
                        | "show-subtask-chips"
                        | "show-start-chips"
                        | "show-list-chips"
                        | "show-tag-chips"
                        | "show-place-chips"
                        | "list-links"
                ) {
                    this.rebuild_items();
                }
                if key == "editor-links" {
                    super::markdown_view::set_links(this.settings.boolean("editor-links"));
                    if let Some(editor) = this.editor_page() {
                        editor.load();
                    }
                }
                if matches!(key, "full-dates" | "markdown" | "list-links") {
                    settings::apply_display(&this.settings);
                    this.rebuild_items();
                    this.rebuild_sidebar();
                    if let Some(editor) = this.editor_page() {
                        editor.load();
                    }
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            adw::StyleManager::default().connect_dark_notify(move |_| {
                if let Some(this) = weak.upgrade()
                    && this.settings.string("chip-appearance") == "text"
                {
                    this.rebuild_items();
                }
            });
        }
        self.add_window_actions();
        self.watch_interaction();

        let reminders = RemindersPage::new(self);
        self.list_stack
            .add_named(reminders.widget(), Some("notifications"));
        self.reminders.replace(Some(reminders));

        let selection = gtk::NoSelection::new(Some(self.items.clone()));
        self.task_list.set_model(Some(&selection));
        self.task_list.set_factory(Some(&task_row::factory(self)));
        self.apply_list_style();
        super::markdown_view::set_links(self.settings.boolean("editor-links"));
        {
            let weak = Rc::downgrade(self);
            self.task_list.connect_activate(move |_, position| {
                let Some(this) = weak.upgrade() else { return };
                let Some(object) = this
                    .items
                    .item(position)
                    .and_downcast::<glib::BoxedAnyObject>()
                else {
                    return;
                };
                let item = object.borrow::<Item>().clone();
                if let Item::Task { id, .. } = item {
                    if this.is_selecting() {
                        this.toggle_selected(id);
                    } else {
                        this.open_task(id);
                    }
                }
            });
        }

        {
            let weak = Rc::downgrade(self);
            self.sidebar_list.connect_row_activated(move |_, row| {
                let Some(this) = weak.upgrade() else { return };
                let entry = this
                    .sidebar_views
                    .borrow()
                    .get(row.index() as usize)
                    .copied();
                match entry {
                    Some(Sidebar::View(view)) => {
                        this.set_view(view);
                        this.show_content();
                    }
                    Some(Sidebar::Header(index)) => this.toggle_section(index),
                    None => {}
                }
            });
        }

        self.search_bar.connect_entry(&self.search_entry);
        self.search_bar.set_key_capture_widget(Some(&self.window));
        {
            let weak = Rc::downgrade(self);
            self.search_entry.connect_search_changed(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.rebuild_items();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.search_bar
                .connect_search_mode_enabled_notify(move |bar| {
                    let Some(this) = weak.upgrade() else { return };
                    if !bar.is_search_mode() {
                        this.search_entry.set_text("");
                    }
                    this.update_title();
                });
        }

        {
            let weak = Rc::downgrade(self);
            self.quick_add.connect_activate(move |entry| {
                if let Some(this) = weak.upgrade() {
                    this.quick_add_task(entry);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.quick_add.connect_icon_release(move |entry, _| {
                if let Some(this) = weak.upgrade() {
                    this.quick_add_task(entry);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.undo_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.apply_undo();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.content_nav.connect_popped(move |_, page| {
                let Some(this) = weak.upgrade() else { return };
                let popped = {
                    let mut editors = this.editors.borrow_mut();
                    let index = editors.iter().position(|editor| editor.page() == *page);
                    index.map(|index| editors.remove(index))
                };
                if let Some(editor) = popped {
                    editor.save();
                    if this.held.borrow_mut().remove(&editor.id()) {
                        service_link::release(editor.id());
                    }
                }

                if let Some(top) = this.editor_page() {
                    top.load();
                }
            });
        }

        if self.settings.boolean("local-account")
            && let Err(err) = self.store.borrow().ensure_list(&gettext("Default list"))
        {
            log::warn!("Could not make the first list: {err}");
        }
        self.reload_data();
        let view = View::from_key(&self.settings.string(
            if self.settings.boolean("open-last-view") {
                "last-view"
            } else {
                "launch-view"
            },
        ));
        self.set_view(self.valid_view(view));
        self.show_content();
    }

    fn add_window_actions(self: &Rc<Self>) {
        let add = |name: &str, f: fn(&Rc<Self>)| {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    f(&this);
                }
            });
            self.window.add_action(&action);
        };
        add("new-list", |this| {
            if this.settings.boolean("local-account") {
                this.new_list(None);
            } else {
                let first = this.accounts.borrow().first().map(|account| account.id);
                match first {
                    Some(account) => this.new_list(Some(account)),
                    None => this.show_accounts(),
                }
            }
        });
        add("add-account", Self::show_accounts);
        {
            let action = gio::SimpleAction::new("new-list-in", Some(glib::VariantTy::INT64));
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, value| {
                let (Some(this), Some(account)) =
                    (weak.upgrade(), value.and_then(|v| v.get::<i64>()))
                else {
                    return;
                };
                this.new_list((account != 0).then_some(account));
            });
            self.window.add_action(&action);
        }
        add("edit-list", Self::edit_current_list);
        add("delete-list", Self::delete_current_list);
        add("edit-tag", Self::edit_current_tag);
        add("edit-place", Self::edit_current_place);
        add("open-map", Self::open_current_place_map);
        add("customize-editor", super::editor_layout::customize);
        add("new-filter", |this| super::filter_dialog::edit(this, None));
        add("edit-filter", |this| {
            let View::Filter(id) = this.view.get() else {
                return;
            };
            let filter = this.data.borrow().filter(id).cloned();
            if let Some(filter) = filter {
                super::filter_dialog::edit(this, Some(filter));
            }
        });
        add("delete-filter", Self::delete_current_filter);
        add("clear-completed", Self::clear_completed);
        add("expand-all", |this| this.set_all_collapsed(false));
        add("collapse-all", |this| this.set_all_collapsed(true));
        add("search", |this| {
            this.search_bar.set_search_mode(true);
            this.search_entry.grab_focus();
        });
        add("add-task", |this| {
            this.quick_add.grab_focus();
        });
        self.app
            .set_accels_for_action("win.search", &["<Control>f"]);
        self.app
            .set_accels_for_action("win.add-task", &["<Control>n"]);
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn view(&self) -> View {
        self.view.get()
    }

    fn valid_view(&self, view: View) -> View {
        let data = self.data.borrow();
        match view {
            View::List(id) if data.list(id).is_none() => View::MyTasks,
            View::Tag(id) if data.tag(id).is_none() => View::MyTasks,
            View::Filter(id) if data.filter(id).is_none() => View::MyTasks,
            View::Place(id) if data.place(id).is_none() => View::MyTasks,
            view => view,
        }
    }

    fn reload_data(&self) {
        let store = self.store.borrow();
        let loaded = (|| -> tasku::store::Result<Data> {
            let mut data = Data::new(
                store.tasks()?,
                store.lists()?,
                store.tags()?,
                store.task_tags()?,
            );
            data.filters = store.filters()?;
            let alarms = store.alarms()?;
            let now = Utc::now();
            data.snoozed = alarms
                .iter()
                .filter(|(_, alarms)| {
                    alarms.iter().any(|alarm| {
                        matches!(alarm.kind, tasku::model::AlarmKind::Snooze(time) if time > now)
                    })
                })
                .map(|(task, _)| *task)
                .collect();
            data.alarmed = alarms
                .into_iter()
                .filter(|(_, alarms)| !alarms.is_empty())
                .map(|(task, _)| task)
                .collect();
            data.notified = store
                .notifications()?
                .into_iter()
                .map(|notification| notification.task_id)
                .collect();
            data.places = store.places()?;
            data.task_places = store
                .geofences()?
                .into_values()
                .map(|geofence| (geofence.task_id, geofence.place_id))
                .collect();
            data.running = store
                .timers()?
                .into_values()
                .filter(|timer| timer.is_running())
                .map(|timer| timer.task_id)
                .collect();
            Ok(data)
        })();
        match loaded {
            Ok(data) => {
                self.data.replace(data);
            }
            Err(err) => log::warn!("Could not read tasks: {err}"),
        }
        match store.accounts() {
            Ok(accounts) => {
                self.accounts.replace(accounts);
            }
            Err(err) => log::warn!("Could not read accounts: {err}"),
        }
    }

    /// After a change made here: tells the service, and syncs soon.
    pub fn changed(&self) {
        let editing: Vec<i64> = self.editors.borrow().iter().map(|e| e.id()).collect();
        for id in editing {
            self.held.borrow_mut().insert(id);
            service_link::hold(id);
        }
        self.last_hold.set(Some(std::time::Instant::now()));
        self.refresh_ui();
        service_link::reload();
        if !self.accounts.borrow().is_empty() {
            service_link::sync_soon();
        }
    }

    /// After a sync changed the database.
    pub fn refresh(&self) {
        self.refresh_ui();
        if let Some(editor) = self.editor_page() {
            editor.load();
        }
        let errors: Vec<(String, String)> = {
            let mut shown = self.shown_errors.borrow_mut();
            self.accounts
                .borrow()
                .iter()
                .filter_map(|account| {
                    let previous = shown.insert(account.id, account.last_error.clone());
                    (!account.last_error.is_empty()
                        && previous.as_ref() != Some(&account.last_error))
                    .then(|| (account.name.clone(), account.last_error.clone()))
                })
                .collect()
        };
        if let Some((name, error)) = errors.first() {
            self.show_message(
                &gettext("Could not sync “{name}”: {error}")
                    .replace("{name}", name)
                    .replace("{error}", error),
                None,
            );
        }
    }

    fn refresh_ui(&self) {
        self.reload_data();
        {
            let data = self.data.borrow();
            self.selected
                .borrow_mut()
                .retain(|id| data.tasks.contains_key(id));
        }
        if self.is_selecting() && self.selected.borrow().is_empty() {
            self.leave_selection();
        }
        let view = self.valid_view(self.view.get());
        if view != self.view.get() {
            self.view.set(view);
            let _ = self.settings.set_string("last-view", &view.to_key());
        }
        self.rebuild_sidebar();
        self.rebuild_items();
        self.update_title();
        self.rebuild_view_menu();
    }

    pub fn set_view(&self, view: View) {
        self.opened_for.set(None);
        self.clear_message();
        self.leave_selection();
        self.view.set(view);
        let _ = self.settings.set_string("last-view", &view.to_key());
        self.search_bar.set_search_mode(false);
        self.pop_to_list();
        self.rebuild_sidebar();
        self.rebuild_items();
        self.update_title();
        self.rebuild_view_menu();
    }

    pub fn view_title(&self, view: View) -> String {
        let data = self.data.borrow();
        match view {
            View::MyTasks => gettext("My Tasks"),
            View::Today => gettext("Today"),
            View::Recent => gettext("Recently Modified"),
            View::List(id) => data
                .list(id)
                .map(|list| list.name.clone())
                .unwrap_or_default(),
            View::Tag(id) => data.tag(id).map(|tag| tag.name.clone()).unwrap_or_default(),
            View::Filter(id) => data
                .filter(id)
                .map(|filter| filter.name.clone())
                .unwrap_or_default(),
            View::Place(id) => data
                .place(id)
                .map(|place| place.display_name())
                .unwrap_or_default(),
            View::Snoozed => gettext("Snoozed"),
            View::Timers => gettext("Timers"),
            View::Notifications => gettext("Notifications"),
        }
    }

    fn update_title(&self) {
        let title = if self.search_bar.is_search_mode() {
            gettext("Search")
        } else {
            self.view_title(self.view.get())
        };
        self.list_page.set_title(&title);
    }

    pub fn group_title(&self, key: &GroupKey) -> String {
        let today = Local::now().date_naive();
        match key {
            GroupKey::Overdue => gettext("Overdue"),
            GroupKey::NoDate => gettext("No Date"),
            GroupKey::Day(date) => match (*date - today).num_days() {
                -1..=1 => dates::relative_date(*date, today),
                _ => dates::long_date(*date),
            },
            GroupKey::Priority(priority) => priority_name(*priority),
            GroupKey::List(id) => self
                .data
                .borrow()
                .list(*id)
                .map(|list| list.name.clone())
                .unwrap_or_default(),
        }
    }

    fn rebuild_sidebar(&self) {
        while let Some(child) = self.sidebar_list.first_child() {
            self.sidebar_list.remove(&child);
        }
        let data = self.data.borrow();
        let now = Utc::now();
        let count = |view: View| {
            let options = query::Options {
                show_completed: false,
                show_hidden: false,
                group: query::GroupMode::None,
                ..Default::default()
            };
            query::build(view, options, &data, "", now)
                .iter()
                .filter(|item| matches!(item, Item::Task { depth: 0, .. }))
                .count()
        };
        let collapsed: Vec<String> = self
            .settings
            .strv("collapsed-sections")
            .iter()
            .map(|key| key.to_string())
            .collect();
        let mut sections: Vec<String> = Vec::new();

        let mut views = Vec::new();
        let add_row =
            |views: &mut Vec<Sidebar>, entry: Sidebar, prefix: gtk::Widget, title: &str| {
                let row_box = gtk::Box::builder().spacing(12).build();
                row_box.append(&prefix);
                row_box.append(
                    &gtk::Label::builder()
                        .label(title)
                        .xalign(0.0)
                        .hexpand(true)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .build(),
                );
                let total = match entry {
                    Sidebar::View(View::Recent) | Sidebar::Header(_) => 0,
                    Sidebar::View(view) => count(view),
                };
                if total > 0 {
                    row_box.append(
                        &gtk::Label::builder()
                            .label(total.to_string())
                            .css_classes(["dim-label", "numeric"])
                            .build(),
                    );
                }
                let row = gtk::ListBoxRow::builder().child(&row_box).build();
                self.sidebar_list.append(&row);
                views.push(entry);
                if entry == Sidebar::View(self.view.get()) {
                    self.sidebar_list.select_row(Some(&row));
                }
            };
        let icon = |name: &str| gtk::Image::from_icon_name(name).upcast::<gtk::Widget>();
        // Returns whether the section is open.
        let mut header = |views: &mut Vec<Sidebar>,
                          key: String,
                          title: &str,
                          button: Option<gtk::Button>|
         -> bool {
            let open = !collapsed.contains(&key);
            let header_box = gtk::Box::builder().spacing(6).margin_top(12).build();
            header_box.append(
                &gtk::Image::builder()
                    .icon_name(if open {
                        "pan-down-symbolic"
                    } else {
                        "pan-end-symbolic"
                    })
                    .css_classes(["dim-label"])
                    .build(),
            );
            header_box.append(
                &gtk::Label::builder()
                    .label(title)
                    .xalign(0.0)
                    .hexpand(true)
                    .css_classes(["heading", "dim-label"])
                    .build(),
            );
            if let Some(button) = button {
                header_box.append(&button);
            }
            let row = gtk::ListBoxRow::builder()
                .child(&header_box)
                .selectable(false)
                .tooltip_text(if open {
                    gettext("Collapse")
                } else {
                    gettext("Expand")
                })
                .build();
            self.sidebar_list.append(&row);
            views.push(Sidebar::Header(sections.len()));
            sections.push(key);
            open
        };

        add_row(
            &mut views,
            Sidebar::View(View::MyTasks),
            icon("view-list-bullet-symbolic"),
            &gettext("My Tasks"),
        );
        if self.settings.boolean("show-today") {
            add_row(
                &mut views,
                Sidebar::View(View::Today),
                icon("task-due-symbolic"),
                &gettext("Today"),
            );
        }
        if self.settings.boolean("show-recent") {
            add_row(
                &mut views,
                Sidebar::View(View::Recent),
                icon("document-open-recent-symbolic"),
                &gettext("Recently Modified"),
            );
        }
        let current = self.view.get();
        for (view, icon_name, title, shown) in [
            (
                View::Snoozed,
                "alarm-symbolic",
                gettext("Snoozed"),
                !data.snoozed.is_empty(),
            ),
            (
                View::Timers,
                "tasku-timer-symbolic",
                gettext("Timers"),
                !data.running.is_empty(),
            ),
            (
                View::Notifications,
                "preferences-system-notifications-symbolic",
                gettext("Notifications"),
                !data.notified.is_empty(),
            ),
        ] {
            if shown || current == view {
                add_row(&mut views, Sidebar::View(view), icon(icon_name), &title);
            }
        }

        let add_button = |account: i64| {
            gtk::Button::builder()
                .icon_name("list-add-symbolic")
                .tooltip_text(gettext("New List"))
                .action_name("win.new-list-in")
                .action_target(&account.to_variant())
                .css_classes(["flat", "circular"])
                .valign(gtk::Align::Center)
                .build()
        };
        let add_filter = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(gettext("New Filter"))
            .action_name("win.new-filter")
            .css_classes(["flat", "circular"])
            .valign(gtk::Align::Center)
            .build();
        if self.settings.boolean("show-filters")
            && header(
                &mut views,
                "filters".into(),
                &gettext("Filters"),
                Some(add_filter),
            )
        {
            for filter in &data.filters {
                let prefix = symbols::icon(&filter.icon, &filter.color).unwrap_or_else(|| {
                    if filter.color.is_empty() {
                        icon("tasku-filter-symbolic")
                    } else {
                        super::color_dot(&filter.color)
                    }
                });
                add_row(
                    &mut views,
                    Sidebar::View(View::Filter(filter.id)),
                    prefix,
                    &filter.name,
                );
            }
        }
        let hide_unused_tags = self.settings.boolean("hide-unused-tags");
        let tags: Vec<_> = data
            .tags
            .iter()
            .filter(|tag| {
                !hide_unused_tags || current == View::Tag(tag.id) || count(View::Tag(tag.id)) > 0
            })
            .collect();
        if self.settings.boolean("show-tags")
            && !tags.is_empty()
            && header(&mut views, "tags".into(), &gettext("Tags"), None)
        {
            for tag in tags {
                let prefix = symbols::icon(&tag.icon, &tag.color).unwrap_or_else(|| {
                    if tag.color.is_empty() {
                        icon("tasku-tag-symbolic")
                    } else {
                        super::color_dot(&tag.color)
                    }
                });
                add_row(
                    &mut views,
                    Sidebar::View(View::Tag(tag.id)),
                    prefix,
                    &tag.name,
                );
            }
        }
        let hide_unused_places = self.settings.boolean("hide-unused-places");
        let places: Vec<_> = data
            .places
            .iter()
            .filter(|place| {
                !hide_unused_places
                    || current == View::Place(place.id)
                    || count(View::Place(place.id)) > 0
            })
            .collect();
        if self.settings.boolean("show-places")
            && !places.is_empty()
            && header(&mut views, "places".into(), &gettext("Places"), None)
        {
            for place in places {
                add_row(
                    &mut views,
                    Sidebar::View(View::Place(place.id)),
                    symbols::icon(&place.icon, &place.color).unwrap_or_else(|| {
                        if place.color.is_empty() {
                            icon("mark-location-symbolic")
                        } else {
                            super::color_dot(&place.color)
                        }
                    }),
                    &place.display_name(),
                );
            }
        }
        for account in self.accounts.borrow().iter() {
            let title = if account.last_error.is_empty() {
                account.name.clone()
            } else {
                gettext("{name} · Not Synced").replace("{name}", &account.name)
            };
            if !header(
                &mut views,
                format!("account:{}", account.id),
                &title,
                Some(add_button(account.id)),
            ) {
                continue;
            }
            for list in data
                .lists
                .iter()
                .filter(|list| list.account_id == Some(account.id))
            {
                add_row(
                    &mut views,
                    Sidebar::View(View::List(list.id)),
                    symbols::icon(&list.icon, &list.color)
                        .unwrap_or_else(|| super::color_dot(&list.color)),
                    &list.name,
                );
            }
        }
        if self.settings.boolean("local-account")
            && header(
                &mut views,
                "local".into(),
                &gettext("On This Device"),
                Some(add_button(0)),
            )
        {
            for list in data.lists.iter().filter(|list| list.account_id.is_none()) {
                add_row(
                    &mut views,
                    Sidebar::View(View::List(list.id)),
                    symbols::icon(&list.icon, &list.color)
                        .unwrap_or_else(|| super::color_dot(&list.color)),
                    &list.name,
                );
            }
        }
        self.sidebar_views.replace(views);
        self.sidebar_sections.replace(sections);
    }

    fn toggle_section(&self, index: usize) {
        let Some(key) = self.sidebar_sections.borrow().get(index).cloned() else {
            return;
        };
        let mut collapsed: Vec<String> = self
            .settings
            .strv("collapsed-sections")
            .iter()
            .map(|key| key.to_string())
            .collect();
        if let Some(position) = collapsed.iter().position(|existing| *existing == key) {
            collapsed.remove(position);
        } else {
            collapsed.push(key);
        }
        let refs: Vec<&str> = collapsed.iter().map(String::as_str).collect();
        let _ = self.settings.set_strv("collapsed-sections", refs);
        self.rebuild_sidebar();
    }

    fn rebuild_view_menu(&self) {
        let menu = gio::Menu::new();
        if self.view.get() == View::Notifications {
            let manage = gio::Menu::new();
            manage.append(Some(&gettext("_New List…")), Some("win.new-list"));
            menu.append_section(None, &manage);
            self.view_menu_button.set_menu_model(Some(&menu));
            return;
        }

        let sort = gio::Menu::new();
        let mut sorts = vec![
            ("smart", gettext("Smart")),
            ("due", gettext("Due Date")),
            ("start", gettext("Start Date")),
            ("priority", gettext("Priority")),
            ("title", gettext("Title")),
            ("modified", gettext("Modified")),
            ("created", gettext("Created")),
        ];
        if matches!(self.view.get(), View::List(_)) {
            sorts.push(("manual", gettext("Manual")));
        }
        for (value, label) in sorts {
            sort.append(Some(&label), Some(&format!("win.sort-mode::{value}")));
        }
        sort.append(Some(&gettext("Ascending")), Some("win.sort-ascending"));
        menu.append_submenu(Some(&gettext("Sort By")), &sort);

        let group = gio::Menu::new();
        for (value, label) in [
            ("none", gettext("None")),
            ("due", gettext("Due Date")),
            ("start", gettext("Start Date")),
            ("priority", gettext("Priority")),
            ("list", gettext("List")),
            ("modified", gettext("Modified")),
            ("created", gettext("Created")),
        ] {
            group.append(Some(&label), Some(&format!("win.group-mode::{value}")));
        }
        menu.append_submenu(Some(&gettext("Group By")), &group);

        let common = [
            ("smart", gettext("Smart")),
            ("due", gettext("Due Date")),
            ("start", gettext("Start Date")),
            ("priority", gettext("Priority")),
            ("title", gettext("Title")),
            ("modified", gettext("Modified")),
            ("created", gettext("Created")),
        ];
        let subtasks = gio::Menu::new();
        let subtask_sorts = gio::Menu::new();
        for (value, label) in
            std::iter::once(("manual", gettext("Manual"))).chain(common.iter().cloned())
        {
            subtask_sorts.append(Some(&label), Some(&format!("win.subtask-sort::{value}")));
        }
        subtasks.append_section(None, &subtask_sorts);
        subtasks.append(Some(&gettext("Ascending")), Some("win.subtask-ascending"));
        subtasks.append(
            Some(&gettext("Show Completed Subtasks")),
            Some("win.show-completed-subtasks"),
        );
        menu.append_submenu(Some(&gettext("Subtasks")), &subtasks);

        let completed = gio::Menu::new();
        let completed_sorts = gio::Menu::new();
        for (value, label) in
            std::iter::once(("completed", gettext("Completion Time"))).chain(common.iter().cloned())
        {
            completed_sorts.append(Some(&label), Some(&format!("win.completed-sort::{value}")));
        }
        completed.append_section(None, &completed_sorts);
        completed.append(Some(&gettext("Ascending")), Some("win.completed-ascending"));
        completed.append(
            Some(&gettext("Move Completed to Bottom")),
            Some("win.completed-at-bottom"),
        );
        menu.append_submenu(Some(&gettext("Completed Tasks")), &completed);

        let show = gio::Menu::new();
        show.append(Some(&gettext("Show Completed")), Some("win.show-completed"));
        show.append(Some(&gettext("Show Unstarted")), Some("win.show-hidden"));
        menu.append_section(None, &show);

        let tasks = gio::Menu::new();
        tasks.append(
            Some(&gettext("_Expand All Subtasks")),
            Some("win.expand-all"),
        );
        tasks.append(
            Some(&gettext("C_ollapse All Subtasks")),
            Some("win.collapse-all"),
        );
        tasks.append(
            Some(&gettext("C_lear Completed…")),
            Some("win.clear-completed"),
        );
        menu.append_section(None, &tasks);

        let manage = gio::Menu::new();
        match self.view.get() {
            View::List(_) => {
                manage.append(Some(&gettext("_Edit List…")), Some("win.edit-list"));
                manage.append(Some(&gettext("_Delete List…")), Some("win.delete-list"));
            }
            View::Tag(_) => {
                manage.append(Some(&gettext("_Edit Tag…")), Some("win.edit-tag"));
            }
            View::Place(_) => {
                manage.append(Some(&gettext("_Edit Place…")), Some("win.edit-place"));
                manage.append(Some(&gettext("Open in _Maps")), Some("win.open-map"));
            }
            View::Filter(_) => {
                manage.append(Some(&gettext("_Edit Filter…")), Some("win.edit-filter"));
                manage.append(Some(&gettext("_Delete Filter…")), Some("win.delete-filter"));
            }
            _ => {}
        }
        manage.append(Some(&gettext("_New List…")), Some("win.new-list"));
        if !self.accounts.borrow().is_empty() {
            manage.append(Some(&gettext("S_ync Now")), Some("app.sync"));
        }
        menu.append_section(None, &manage);

        self.view_menu_button.set_menu_model(Some(&menu));
    }

    pub fn rebuild_items(&self) {
        let options = settings::view_options(&self.settings);
        let search = self.search_entry.text();
        if self.view.get() == View::Notifications && search.is_empty() {
            self.reminders_page().load();
            self.list_stack.set_visible_child_name("notifications");
            return;
        }
        let items = {
            let data = self.data.borrow();
            query::build(self.view.get(), options, &data, &search, Utc::now())
        };
        let objects: Vec<glib::BoxedAnyObject> =
            items.into_iter().map(glib::BoxedAnyObject::new).collect();
        let empty = objects.is_empty();
        self.items.splice(0, self.items.n_items(), &objects);
        let no_lists = self.data.borrow().lists.is_empty();
        self.quick_add.set_sensitive(!no_lists);
        self.empty_button.set_visible(no_lists && search.is_empty());
        if empty {
            let (title, description) = if no_lists && search.is_empty() {
                (
                    gettext("No Lists"),
                    gettext("Add an account to start adding tasks"),
                )
            } else if !search.is_empty() {
                (gettext("No Results"), gettext("No task matches the search"))
            } else if self.view.get() == View::Today {
                (gettext("Nothing Due Today"), String::new())
            } else {
                (gettext("No Tasks"), gettext("Add one below"))
            };
            self.empty_page.set_title(&title);
            self.empty_page.set_description(Some(&description));
            self.list_stack.set_visible_child_name("empty");
        } else {
            self.list_stack.set_visible_child_name("tasks");
        }
    }

    pub fn show_message(&self, text: &str, undo: Option<Undo>) {
        let can_undo = undo.as_ref().is_some_and(|undo| !undo.is_empty());
        self.message_label.set_label(text);
        self.message_label.set_tooltip_text(Some(text));
        self.undo_button.set_visible(can_undo);
        self.undo.replace(undo);
    }

    pub fn clear_message(&self) {
        self.show_message("", None);
    }

    pub fn apply_undo(&self) {
        let Some(undo) = self.undo.take() else { return };
        if let Err(err) = undo.apply(&mut self.store.borrow_mut()) {
            log::warn!("Could not undo: {err}");
        }
        self.clear_message();
        self.changed();
        if let Some(editor) = self.editor_page() {
            editor.load();
        }
    }

    pub fn new_task(&self, title: &str, parent: Option<&Task>) -> Option<i64> {
        let today = Local::now().date_naive();
        let data = self.data.borrow();
        let default_list = self.settings.int64("default-list");
        let list_id = if data.list(default_list).is_some() {
            default_list
        } else {
            data.lists.first()?.id
        };
        let mut task = Task::new(list_id, title);
        task.priority = settings::default_priority(&self.settings);
        let mut alarms = settings::default_alarms(&self.settings);
        match parent {
            Some(parent) => {
                task.list_id = parent.list_id;
                task.parent_id = Some(parent.id);
                alarms.clear();
            }
            None => {
                query::new_task_defaults(self.view.get(), &mut task, today);
                settings::apply_date_defaults(&self.settings, &mut task, today);
            }
        }
        let tags: Vec<String> = match self.view.get() {
            _ if parent.is_some() => Vec::new(),
            View::Tag(id) => data
                .tag(id)
                .map(|tag| tag.name.clone())
                .into_iter()
                .collect(),
            _ => self
                .settings
                .strv("default-tags")
                .iter()
                .map(|tag| tag.to_string())
                .collect(),
        };
        let default_place = self.settings.int64("default-place");
        let place = match self.view.get() {
            _ if parent.is_some() => None,
            View::Place(id) => Some(id),
            _ => data.place(default_place).map(|place| place.id),
        };
        let (arrival, departure) = settings::default_location_reminder(&self.settings);
        drop(data);
        let top = self.settings.boolean("new-tasks-at-top") && parent.is_none();
        let mut store = self.store.borrow_mut();
        let result = store.transaction(|store| {
            task.sort_order = store.edge_order(task.list_id, task.parent_id, top)?;
            let id = store.insert_task(&mut task)?;
            store.set_alarms(id, &alarms)?;
            if !tags.is_empty() {
                store.set_tags(id, &tags)?;
            }
            if let Some(place_id) = place {
                store.set_geofence(
                    id,
                    Some(&Geofence {
                        task_id: id,
                        place_id,
                        arrival,
                        departure,
                    }),
                )?;
            }
            Ok(id)
        });
        drop(store);
        match result {
            Ok(id) => {
                self.changed();
                Some(id)
            }
            Err(err) => {
                log::warn!("Could not add the task: {err}");
                None
            }
        }
    }

    fn quick_add_task(&self, entry: &gtk::Entry) {
        let title = entry.text().trim().to_owned();
        if title.is_empty() {
            return;
        }
        self.clear_message();
        if self.new_task(&title, None).is_some() {
            entry.set_text("");
            self.show_message(&gettext("Added “{}”").replace("{}", &title), None);
        }
    }

    pub fn set_completed(&self, id: i64, completed: bool) {
        self.clear_message();
        let title = self
            .data
            .borrow()
            .tasks
            .get(&id)
            .map(|task| tasku::markdown::display_plain(&task.title))
            .unwrap_or_default();
        let result =
            actions::set_completed(&mut self.store.borrow_mut(), id, completed, Utc::now());
        match result {
            Ok(completion) => {
                if completed {
                    tasku::feedback::task_completed(&self.settings);
                }
                let text = match (completed, completion.repeated) {
                    (true, Some(next)) => gettext("“{title}” repeats {when}")
                        .replace("{title}", &title)
                        .replace("{when}", &dates::format_when(next, Utc::now())),
                    (true, None) => gettext("Completed “{}”").replace("{}", &title),
                    (false, _) => gettext("Reopened “{}”").replace("{}", &title),
                };
                self.app.withdraw_notification(&tasku::notify::id(id));
                self.show_message(&text, Some(completion.undo));
            }
            Err(err) => log::warn!("Could not change task {id}: {err}"),
        }
        self.changed();
    }

    pub fn delete_task(&self, id: i64) {
        let title = self
            .data
            .borrow()
            .tasks
            .get(&id)
            .map(|task| tasku::markdown::display_plain(&task.title))
            .unwrap_or_default();
        match actions::delete(&mut self.store.borrow_mut(), id, Utc::now()) {
            Ok(undo) => {
                self.app.withdraw_notification(&tasku::notify::id(id));
                self.show_message(&gettext("Deleted “{}”").replace("{}", &title), Some(undo));
            }
            Err(err) => log::warn!("Could not delete task {id}: {err}"),
        }
        self.changed();
    }

    fn task_title(&self, id: i64) -> String {
        self.data
            .borrow()
            .tasks
            .get(&id)
            .map(|task| tasku::markdown::display_plain(&task.title))
            .unwrap_or_default()
    }

    pub fn snooze_until(&self, ids: &[i64], at: chrono::DateTime<Utc>) {
        let now = Utc::now();
        if let Err(err) = actions::snooze_until(&mut self.store.borrow_mut(), ids, at, now) {
            log::warn!("Could not snooze: {err}");
        }
        let when = dates::format_when(tasku::model::When::Time(at), now);
        let text = match ids {
            [id] => gettext("Snoozed “{title}” until {when}")
                .replace("{title}", &self.task_title(*id))
                .replace("{when}", &when),
            _ => gettext("Snoozed until {when}").replace("{when}", &when),
        };
        self.show_message(&text, None);
        self.changed();
    }

    pub fn dismiss_reminders(&self, ids: &[i64]) {
        if let Err(err) = actions::dismiss(&mut self.store.borrow_mut(), ids, Utc::now()) {
            log::warn!("Could not dismiss: {err}");
        }
        if let [id] = ids {
            self.show_message(
                &gettext("Dismissed “{}”").replace("{}", &self.task_title(*id)),
                None,
            );
        }
        self.changed();
    }

    pub fn reminder_ids(&self) -> Vec<i64> {
        self.store
            .borrow()
            .notifications()
            .unwrap_or_default()
            .iter()
            .map(|notification| notification.task_id)
            .collect()
    }

    fn reminders_page(&self) -> Rc<RemindersPage> {
        self.reminders
            .borrow()
            .clone()
            .expect("The reminders drawer is made in setup")
    }

    pub fn show_reminders(self: &Rc<Self>, focus: Option<i64>, snooze: bool) {
        if self.view.get() == View::Notifications {
            self.pop_to_list();
            self.show_content();
            match focus {
                Some(id) => self.reminders_page().focus(id, snooze),
                None => self.reminders_page().arrange(None, false),
            }
            return;
        }
        self.set_view(View::Notifications);
        self.show_content();
        self.reminders_page().arrange(focus, snooze);
    }

    /// The window closes once that reminder is handled, unless something
    /// else is done first.
    pub fn open_for_reminder(&self, id: i64) {
        self.opened_for.set(Some(id));
    }

    pub fn reminder_handled(&self, id: i64) {
        if self.opened_for.take() == Some(id) {
            self.window.close();
        }
    }

    /// Any touch while a held task's editor is open keeps the hold going.
    fn watch_interaction(self: &Rc<Self>) {
        let controller = gtk::EventControllerLegacy::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        controller.connect_event(move |_, event| {
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let touched = matches!(
                event.event_type(),
                gtk::gdk::EventType::ButtonPress
                    | gtk::gdk::EventType::TouchBegin
                    | gtk::gdk::EventType::KeyPress
                    | gtk::gdk::EventType::Scroll
            );
            let recent = this
                .last_hold
                .get()
                .is_some_and(|last| last.elapsed() < std::time::Duration::from_secs(10));
            if touched && !recent && !this.held.borrow().is_empty() {
                this.last_hold.set(Some(std::time::Instant::now()));
                for id in this.held.borrow().iter() {
                    service_link::hold(*id);
                }
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(controller);
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            if let Some(this) = weak.upgrade() {
                for id in std::mem::take(&mut *this.held.borrow_mut()) {
                    service_link::release(id);
                }
            }
            glib::Propagation::Proceed
        });
    }

    pub fn stop_timer(&self, id: Option<i64>) {
        let now = Utc::now();
        let result = match id {
            Some(id) => actions::stop_timer(&mut self.store.borrow_mut(), id, now),
            None => actions::stop_all_timers(&mut self.store.borrow_mut(), now),
        };
        if let Err(err) = result {
            log::warn!("Could not stop the timer: {err}");
        }
        self.changed();
        if let Some(editor) = self.editor_page() {
            editor.load();
        }
    }

    pub fn delete_all_data(self: &Rc<Self>) {
        self.pop_to_list();
        let accounts = match self.store.borrow_mut().delete_all() {
            Ok(accounts) => accounts,
            Err(err) => {
                log::warn!("Could not delete the data: {err}");
                return;
            }
        };
        for id in accounts {
            glib::spawn_future_local(async move {
                let _ = tasku::secrets::remove(id).await;
            });
        }
        tasku::files::prune(&self.store.borrow());
        let _ = self.settings.set_boolean("local-account", true);
        if let Err(err) = self.store.borrow().ensure_list(&gettext("Default list")) {
            log::warn!("Could not make the first list: {err}");
        }
        self.reload_data();
        self.set_view(View::MyTasks);
        self.show_message(&gettext("All data deleted"), None);
        self.changed();
    }

    pub fn location_changed(&self) {
        self.changed();
        if let Some(editor) = self.editor_page() {
            editor.load();
        }
    }

    pub fn edit_from_reminders(self: &Rc<Self>, id: i64) {
        self.open_task(id);
    }

    pub fn toggle_collapsed(&self, id: i64) {
        let task = self.data.borrow().tasks.get(&id).cloned();
        if let Some(mut task) = task {
            task.collapsed = !task.collapsed;
            let store = self.store.borrow();
            if let Err(err) = store.write_task(&task).and_then(|()| store.touch(id)) {
                log::warn!("Could not save task {id}: {err}");
            }
            drop(store);
            self.reload_data();
            self.rebuild_items();
        }
    }

    pub fn toggle_completed_section(&self) {
        let expanded = self.settings.boolean("completed-expanded");
        let _ = self.settings.set_boolean("completed-expanded", !expanded);
    }

    fn pop_to_list(&self) {
        self.commit_editor();
        if self.content_nav.visible_page().as_ref() != Some(&self.list_page) {
            self.content_nav.pop_to_page(&self.list_page);
        }
        self.editors.borrow_mut().clear();
    }

    pub fn editor_page(&self) -> Option<Rc<TaskPage>> {
        self.editors.borrow().last().cloned()
    }

    pub fn open_task(self: &Rc<Self>, id: i64) {
        self.clear_message();
        self.pop_to_list();
        self.push_editor(id);
    }

    /// Opens a subtask over its parent's editor, so back returns to it.
    pub fn open_subtask(self: &Rc<Self>, id: i64) {
        self.commit_editor();
        self.push_editor(id);
    }

    fn push_editor(self: &Rc<Self>, id: i64) {
        self.opened_for.set(None);
        let Some(editor) = TaskPage::new(self, id) else {
            return;
        };
        self.editors.borrow_mut().push(editor.clone());
        self.content_nav.push(&editor.page());
        self.show_content();
    }

    pub fn commit_editor(&self) {
        if let Some(editor) = self.editor_page() {
            editor.save();
        }
    }

    /// Leaves the editor without saving again, after the task is gone.
    pub fn close_editor(&self) {
        if self.editors.borrow_mut().pop().is_some() {
            self.content_nav.pop();
        }
    }

    fn connect_selection(self: &Rc<Self>, builder: &gtk::Builder) {
        let connect = |id: &str, f: fn(&Rc<Self>, &gtk::Button)| {
            let button: gtk::Button = object(builder, id);
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |button| {
                if let Some(this) = weak.upgrade() {
                    f(&this, button);
                }
            });
        };
        connect("selection_cancel", |this, _| this.leave_selection());
        connect("select_complete", |this, _| this.complete_selected());
        connect("select_delete", |this, _| this.delete_selected());
        connect("select_due", |this, button| this.set_due_selected(button));
        connect("select_move", |this, button| this.move_selected(button));
        connect("select_tags", |this, button| this.tag_selected(button));
        connect("select_priority", |this, button| {
            this.prioritize_selected(button)
        });
        connect("select_copy", |this, _| this.copy_selected());
        connect("select_all", |this, _| this.select_all());
    }

    pub fn is_selecting(&self) -> bool {
        self.selecting.get()
    }

    pub fn is_selected(&self, id: i64) -> bool {
        self.selected.borrow().contains(&id)
    }

    pub fn begin_selection(&self, id: i64) {
        if self.is_selecting() {
            self.toggle_selected(id);
            return;
        }
        self.clear_message();
        self.selecting.set(true);
        self.selected.borrow_mut().insert(id);
        self.search_bar.set_search_mode(false);
        self.update_selection_ui();
    }

    pub fn toggle_selected(&self, id: i64) {
        {
            let mut selected = self.selected.borrow_mut();
            if !selected.remove(&id) {
                selected.insert(id);
            }
        }
        if self.selected.borrow().is_empty() {
            self.leave_selection();
        } else {
            self.update_selection_ui();
        }
    }

    fn leave_selection(&self) {
        if !self.is_selecting() {
            return;
        }
        self.selecting.set(false);
        self.selected.borrow_mut().clear();
        self.update_selection_ui();
    }

    fn update_selection_ui(&self) {
        let selecting = self.is_selecting();
        let count = self.selected.borrow().len();
        self.selection_title.set_label(
            &gettextrs::ngettext("{} Selected", "{} Selected", count as u32)
                .replace("{}", &count.to_string()),
        );
        self.list_header.set_visible(!selecting);
        self.selection_header.set_visible(selecting);
        self.selection_bar.set_revealed(selecting);
        self.quick_box.set_visible(!selecting);
        self.rebuild_items();
    }

    fn selected_ids(&self) -> Vec<i64> {
        self.selected.borrow().iter().copied().collect()
    }

    fn complete_selected(&self) {
        let ids = self.selected_ids();
        let mut undo = Undo::default();
        let now = Utc::now();
        for id in &ids {
            match actions::set_completed(&mut self.store.borrow_mut(), *id, true, now) {
                Ok(completion) => undo.merge(completion.undo),
                Err(err) => log::warn!("Could not complete task {id}: {err}"),
            }
            self.app.withdraw_notification(&tasku::notify::id(*id));
        }
        self.leave_selection();
        tasku::feedback::task_completed(&self.settings);
        let count = ids.len() as u32;
        self.show_message(
            &gettextrs::ngettext("Completed {} task", "Completed {} tasks", count)
                .replace("{}", &count.to_string()),
            Some(undo),
        );
        self.changed();
    }

    fn delete_selected(&self) {
        let ids = self.selected_ids();
        let mut undo = Undo::default();
        let now = Utc::now();
        for id in &ids {
            match actions::delete(&mut self.store.borrow_mut(), *id, now) {
                Ok(deleted) => undo.merge(deleted),
                Err(err) => log::warn!("Could not delete task {id}: {err}"),
            }
            self.app.withdraw_notification(&tasku::notify::id(*id));
        }
        self.leave_selection();
        let count = ids.len() as u32;
        self.show_message(
            &gettextrs::ngettext("Deleted {} task", "Deleted {} tasks", count)
                .replace("{}", &count.to_string()),
            Some(undo),
        );
        self.changed();
    }

    fn edit_selected(&self, edit: impl Fn(&mut Task)) -> Undo {
        let mut undo = Undo::default();
        let tasks: Vec<Task> = {
            let data = self.data.borrow();
            self.selected_ids()
                .iter()
                .filter_map(|id| data.tasks.get(id).cloned())
                .collect()
        };
        let mut store = self.store.borrow_mut();
        let result = store.transaction(|store| {
            for task in tasks {
                let mut changed = task.clone();
                edit(&mut changed);
                if changed != task {
                    store.update_task(&mut changed)?;
                    undo.tasks.push(task);
                }
            }
            Ok(())
        });
        if let Err(err) = result {
            log::warn!("Could not change the selected tasks: {err}");
        }
        undo
    }

    fn set_due_selected(self: &Rc<Self>, button: &gtk::Button) {
        let default_time = settings::reminder_settings(&self.settings).default_time;
        let weak = Rc::downgrade(self);
        dialogs::pick_date(
            button,
            &gettext("Due Date"),
            None,
            true,
            false,
            default_time,
            move |when| {
                let Some(this) = weak.upgrade() else { return };
                let undo = this.edit_selected(|task| {
                    task.set_due_keeping_start(when);
                    task.reminder_last = None;
                });
                this.leave_selection();
                this.show_message(&gettext("Changed the due date"), Some(undo));
                this.changed();
            },
        );
    }

    fn select_all(&self) {
        let ids: Vec<i64> = (0..self.items.n_items())
            .filter_map(|index| {
                self.items
                    .item(index)
                    .and_downcast::<glib::BoxedAnyObject>()
            })
            .filter_map(|object| match *object.borrow::<Item>() {
                Item::Task { id, .. } => Some(id),
                _ => None,
            })
            .collect();
        self.selected.borrow_mut().extend(ids);
        self.update_selection_ui();
        self.rebuild_items();
    }

    fn tag_selected(self: &Rc<Self>, button: &gtk::Button) {
        let ids = self.selected_ids();
        let (all, common) = {
            let data = self.data.borrow();
            let all: Vec<String> = data.tags.iter().map(|tag| tag.name.clone()).collect();
            let names = |id: &i64| -> Vec<String> {
                data.tags_of(*id)
                    .iter()
                    .map(|tag| tag.name.clone())
                    .collect()
            };
            let first = ids.first().map(names).unwrap_or_default();
            let common: Vec<String> = first
                .into_iter()
                .filter(|tag| ids.iter().all(|id| names(id).contains(tag)))
                .collect();
            (all, common)
        };
        let weak = Rc::downgrade(self);
        dialogs::edit_tags(button, all, common, move |chosen| {
            let Some(this) = weak.upgrade() else { return };
            let ids = this.selected_ids();
            let result = actions::set_tags_of_many(&mut this.store.borrow_mut(), &ids, &chosen);
            this.leave_selection();
            match result {
                Ok(undo) => this.show_message(&gettext("Tags changed"), Some(undo)),
                Err(err) => log::warn!("Could not change the tags: {err}"),
            }
            this.changed();
        });
    }

    fn prioritize_selected(self: &Rc<Self>, button: &gtk::Button) {
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        let popover = gtk::Popover::builder()
            .child(&column)
            .css_classes(["menu"])
            .build();
        for priority in tasku::model::Priority::ALL {
            let line = gtk::Box::builder().spacing(12).build();
            line.append(
                &gtk::Box::builder()
                    .css_classes(["priority-choice", "small", super::priority_class(priority)])
                    .valign(gtk::Align::Center)
                    .build(),
            );
            line.append(&gtk::Label::new(Some(&super::priority_name(priority))));
            let choice = gtk::Button::builder()
                .child(&line)
                .css_classes(["flat", "snooze-choice"])
                .build();
            let weak = Rc::downgrade(self);
            let popover_weak = popover.downgrade();
            choice.connect_clicked(move |_| {
                if let Some(popover) = popover_weak.upgrade() {
                    popover.popdown();
                }
                let Some(this) = weak.upgrade() else { return };
                let undo = this.edit_selected(|task| task.priority = priority);
                this.leave_selection();
                this.show_message(
                    &gettext("Priority set to {}").replace("{}", &super::priority_name(priority)),
                    Some(undo),
                );
                this.changed();
            });
            column.append(&choice);
        }
        popover.set_parent(button);
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
    }

    fn copy_selected(&self) {
        let ids = self.selected_ids();
        let top = self.settings.boolean("new-tasks-at-top");
        let result = actions::duplicate(&mut self.store.borrow_mut(), &ids, top, Utc::now());
        self.leave_selection();
        match result {
            Ok(undo) => {
                let count = undo.created.len();
                self.show_message(
                    &ngettext("Copied {} task", "Copied {} tasks", count as u32)
                        .replace("{}", &count.to_string()),
                    Some(undo),
                );
            }
            Err(err) => log::warn!("Could not copy the tasks: {err}"),
        }
        self.changed();
    }

    fn clear_completed(self: &Rc<Self>) {
        let ids: Vec<i64> = {
            let data = self.data.borrow();
            let now = Utc::now();
            let view = self.view.get();
            data.tasks
                .values()
                .filter(|task| task.is_completed() && query::in_view(task, view, &data, now))
                .map(|task| task.id)
                .collect()
        };
        if ids.is_empty() {
            self.show_message(&gettext("No completed tasks to clear"), None);
            return;
        }
        let weak = Rc::downgrade(self);
        let count = ids.len();
        dialogs::confirm(
            &self.window,
            &gettext("Clear Completed Tasks?"),
            &ngettext(
                "{} task will be deleted",
                "{} tasks will be deleted",
                count as u32,
            )
            .replace("{}", &count.to_string()),
            &gettext("_Clear"),
            move || {
                let Some(this) = weak.upgrade() else { return };
                match actions::delete_many(&mut this.store.borrow_mut(), &ids, Utc::now()) {
                    Ok(undo) => this.show_message(
                        &ngettext("Cleared {} task", "Cleared {} tasks", count as u32)
                            .replace("{}", &count.to_string()),
                        Some(undo),
                    ),
                    Err(err) => log::warn!("Could not clear completed tasks: {err}"),
                }
                this.changed();
            },
        );
    }

    fn set_all_collapsed(&self, collapsed: bool) {
        let tasks: Vec<Task> = {
            let data = self.data.borrow();
            let now = Utc::now();
            let view = self.view.get();
            data.tasks
                .values()
                .filter(|task| {
                    task.collapsed != collapsed
                        && !data.children_of(task.id).is_empty()
                        && query::in_view(task, view, &data, now)
                })
                .cloned()
                .collect()
        };
        {
            let store = self.store.borrow();
            for mut task in tasks {
                task.collapsed = collapsed;
                if let Err(err) = store.write_task(&task).and_then(|()| store.touch(task.id)) {
                    log::warn!("Could not save task {}: {err}", task.id);
                }
            }
        }
        self.changed();
    }

    fn move_selected(self: &Rc<Self>, button: &gtk::Button) {
        let lists = self.data.borrow().lists.clone();
        let weak = Rc::downgrade(self);
        dialogs::pick_list(button, &lists, move |list_id| {
            let Some(this) = weak.upgrade() else { return };
            let mut ids = this.selected_ids();
            {
                let store = this.store.borrow();
                let subtasks: Vec<i64> = ids
                    .iter()
                    .flat_map(|id| store.with_descendants(*id).unwrap_or_default())
                    .collect();
                ids.extend(subtasks);
            }
            this.selected.borrow_mut().extend(ids.iter().copied());
            let moving: BTreeSet<i64> = ids.into_iter().collect();
            let name = this
                .data
                .borrow()
                .list(list_id)
                .map(|list| list.name.clone())
                .unwrap_or_default();
            let undo = this.edit_selected(|task| {
                if task.list_id != list_id {
                    task.list_id = list_id;
                    if task
                        .parent_id
                        .is_some_and(|parent| !moving.contains(&parent))
                    {
                        task.parent_id = None;
                    }
                }
            });
            this.leave_selection();
            this.show_message(&gettext("Moved to “{}”").replace("{}", &name), Some(undo));
            this.changed();
        });
    }

    pub fn can_drag(&self) -> bool {
        self.view.get() != View::Recent && !self.search_bar.is_search_mode() && !self.is_selecting()
    }

    /// `x` is where the drag started, in the row's coordinates.
    pub fn begin_drag(&self, id: i64, x: f64) {
        self.drag.set(Some((id, x)));
    }

    pub fn end_drag(&self) {
        self.drag.set(None);
    }

    fn shown_items(&self) -> Vec<Item> {
        (0..self.items.n_items())
            .filter_map(|index| {
                self.items
                    .item(index)
                    .and_downcast::<glib::BoxedAnyObject>()
            })
            .map(|object| object.borrow::<Item>().clone())
            .collect()
    }

    /// Where the dragged task would land next to `target`, with the
    /// pointer at `x` in the row's coordinates.
    pub fn drop_position(&self, target: i64, after: bool, x: f64) -> Option<query::DropSpot> {
        let (dragged, start) = self.drag.get()?;
        let shift = ((x - start) / f64::from(super::task_row::INDENT)).round() as i32;
        query::drop_position(
            &self.shown_items(),
            &self.data.borrow(),
            dragged,
            target,
            after,
            shift,
        )
    }

    pub fn drop_task(&self, target: i64, after: bool, x: f64) {
        let Some((dragged, _)) = self.drag.get() else {
            return;
        };
        let Some(spot) = self.drop_position(target, after, x) else {
            return;
        };
        let options = settings::view_options(&self.settings);
        let (mut moved, parent_list, subtasks) = {
            let data = self.data.borrow();
            let Some(moved) = data.tasks.get(&dragged).cloned() else {
                return;
            };
            let parent_list = spot
                .parent
                .and_then(|parent| data.tasks.get(&parent))
                .map(|parent| parent.list_id);
            let subtasks = self
                .store
                .borrow()
                .with_descendants(dragged)
                .unwrap_or_default();
            (moved, parent_list, subtasks)
        };
        moved.parent_id = spot.parent;
        let mut list = parent_list.unwrap_or(moved.list_id);
        if spot.parent.is_none() {
            match (&spot.group, options.group) {
                (Some(GroupKey::Day(date)), GroupMode::Due) => {
                    let due = moved
                        .due
                        .map_or(When::Date(*date), |due| due.with_date(*date));
                    moved.set_due_keeping_start(Some(due));
                }
                (Some(GroupKey::NoDate), GroupMode::Due) => moved.set_due_keeping_start(None),
                (Some(GroupKey::Day(date)), GroupMode::Start) => {
                    moved.start = Some(
                        moved
                            .start
                            .map_or(When::Date(*date), |start| start.with_date(*date)),
                    );
                }
                (Some(GroupKey::NoDate), GroupMode::Start) => moved.start = None,
                (Some(GroupKey::Priority(priority)), GroupMode::Priority) => {
                    moved.priority = *priority;
                }
                (Some(GroupKey::List(id)), GroupMode::List) => list = *id,
                _ => {}
            }
        }
        let manual = if spot.depth == 0 {
            options.sort == query::SortMode::Manual && matches!(self.view.get(), View::List(_))
        } else {
            options.subtask_sort == query::SortMode::Manual
        };
        let siblings: Vec<Task> = if manual {
            let data = self.data.borrow();
            let mut siblings: Vec<Task> = data
                .tasks
                .values()
                .filter(|task| {
                    task.parent_id == spot.parent && task.list_id == list && task.id != dragged
                })
                .cloned()
                .collect();
            siblings.sort_by_key(|task| (task.sort_order, task.created));
            siblings
        } else {
            Vec::new()
        };
        let list_changed = list != moved.list_id;
        moved.list_id = list;
        let mut store = self.store.borrow_mut();
        let result = store.transaction(|store| {
            if manual {
                let mut ordered = siblings;
                let index = spot
                    .after
                    .and_then(|after| ordered.iter().position(|task| task.id == after))
                    .map_or(0, |index| index + 1);
                ordered.insert(index, moved.clone());
                for (order, task) in ordered.iter_mut().enumerate() {
                    let order = order as i64;
                    if task.sort_order != order || task.id == dragged {
                        task.sort_order = order;
                        store.update_task(task)?;
                    }
                }
            } else {
                store.update_task(&mut moved)?;
            }
            if list_changed {
                for id in subtasks.iter().filter(|id| **id != dragged) {
                    if let Some(mut task) = store.task(*id)? {
                        task.list_id = list;
                        store.update_task(&mut task)?;
                    }
                }
            }
            Ok(())
        });
        drop(store);
        if let Err(err) = result {
            log::warn!("Could not move the task: {err}");
        }
        self.changed();
    }

    fn new_list(self: &Rc<Self>, account: Option<i64>) {
        let weak = Rc::downgrade(self);
        dialogs::edit_named(
            &self.window,
            &gettext("New List"),
            "",
            Some(""),
            "",
            None,
            move |name, color, icon| {
                let Some(this) = weak.upgrade() else { return };
                let result = this.store.borrow().add_list_in(account, &name, &color);
                match result {
                    Ok(id) => {
                        if !icon.is_empty() {
                            let list = this
                                .store
                                .borrow()
                                .lists()
                                .ok()
                                .and_then(|lists| lists.into_iter().find(|list| list.id == id));
                            if let Some(mut list) = list {
                                list.icon = icon;
                                if let Err(err) = this.store.borrow().update_list(&list) {
                                    log::warn!("Could not save the list: {err}");
                                }
                            }
                        }
                        this.changed();
                        this.set_view(View::List(id));
                        this.show_content();
                    }
                    Err(err) => log::warn!("Could not add the list: {err}"),
                }
            },
        );
    }

    fn edit_current_list(self: &Rc<Self>) {
        let View::List(id) = self.view.get() else {
            return;
        };
        let Some(list) = self.data.borrow().list(id).cloned() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let (name, color, icon) = (list.name.clone(), list.color.clone(), list.icon.clone());
        dialogs::edit_named(
            &self.window,
            &gettext("Edit List"),
            &name,
            Some(&color),
            &icon,
            None,
            move |name, color, icon| {
                let Some(this) = weak.upgrade() else { return };
                let mut list = list.clone();
                list.name = name;
                list.color = color;
                list.icon = icon;
                if let Err(err) = this.store.borrow().update_list(&list) {
                    log::warn!("Could not save the list: {err}");
                }
                this.changed();
            },
        );
    }

    fn delete_current_list(self: &Rc<Self>) {
        let View::List(id) = self.view.get() else {
            return;
        };
        let (name, count, last) = {
            let data = self.data.borrow();
            let Some(list) = data.list(id) else { return };
            let count = data
                .tasks
                .values()
                .filter(|task| task.list_id == id)
                .count();
            (list.name.clone(), count, data.lists.len() == 1)
        };
        if last {
            self.show_message(&gettext("The last list cannot be deleted"), None);
            return;
        }
        let body = gettextrs::ngettext(
            "Its {} task is deleted with it.",
            "Its {} tasks are deleted with it.",
            count as u32,
        )
        .replace("{}", &count.to_string());
        let weak = Rc::downgrade(self);
        dialogs::confirm(
            &self.window,
            &gettext("Delete “{}”?").replace("{}", &name),
            &body,
            &gettext("_Delete"),
            move || {
                let Some(this) = weak.upgrade() else { return };
                if let Err(err) = this.store.borrow().delete_list(id) {
                    log::warn!("Could not delete the list: {err}");
                }
                this.set_view(View::MyTasks);
                this.changed();
            },
        );
    }

    fn delete_current_filter(self: &Rc<Self>) {
        let View::Filter(id) = self.view.get() else {
            return;
        };
        let Some(name) = self.data.borrow().filter(id).map(|f| f.name.clone()) else {
            return;
        };
        let weak = Rc::downgrade(self);
        dialogs::confirm(
            &self.window,
            &gettext("Delete “{}”?").replace("{}", &name),
            &gettext("Its tasks are not deleted"),
            &gettext("_Delete"),
            move || {
                let Some(this) = weak.upgrade() else { return };
                if let Err(err) = this.store.borrow().delete_filter(id) {
                    log::warn!("Could not delete the filter: {err}");
                }
                this.set_view(View::MyTasks);
                this.changed();
            },
        );
    }

    fn edit_current_tag(self: &Rc<Self>) {
        let View::Tag(id) = self.view.get() else {
            return;
        };
        let Some(tag) = self.data.borrow().tag(id).cloned() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let delete = {
            let weak = weak.clone();
            Box::new(move || {
                let Some(this) = weak.upgrade() else { return };
                if let Err(err) = this.store.borrow().delete_tag(id) {
                    log::warn!("Could not delete the tag: {err}");
                }
                this.set_view(View::MyTasks);
                this.changed();
            })
        };
        let (name, color, icon) = (tag.name.clone(), tag.color.clone(), tag.icon.clone());
        dialogs::edit_named(
            &self.window,
            &gettext("Edit Tag"),
            &name,
            Some(&color),
            &icon,
            Some(delete),
            move |name, color, icon| {
                let Some(this) = weak.upgrade() else { return };
                let mut tag = tag.clone();
                tag.name = name;
                tag.color = color;
                tag.icon = icon;
                if let Err(err) = this.store.borrow().update_tag(&tag) {
                    log::warn!("Could not save the tag: {err}");
                    this.show_message(&gettext("A tag with that name exists"), None);
                }
                this.changed();
            },
        );
    }

    fn open_current_place_map(self: &Rc<Self>) {
        let View::Place(id) = self.view.get() else {
            return;
        };
        let Some(uri) = self.data.borrow().place(id).map(|place| place.geo_uri()) else {
            return;
        };
        let weak = Rc::downgrade(self);
        gtk::UriLauncher::new(&uri).launch(
            Some(&self.window),
            gio::Cancellable::NONE,
            move |result| {
                if let (Err(err), Some(this)) = (result, weak.upgrade()) {
                    log::warn!("Could not open the map: {err}");
                    this.show_message(&gettext("No app could open the map"), None);
                }
            },
        );
    }

    fn apply_list_style(&self) {
        for class in [
            "text-small",
            "text-large",
            "text-larger",
            "spacing-compact",
            "spacing-comfortable",
        ] {
            self.task_list.remove_css_class(class);
        }
        let size = self.settings.string("text-size");
        if size != "default" {
            self.task_list.add_css_class(&format!("text-{size}"));
        }
        let spacing = self.settings.string("row-spacing");
        if spacing != "default" {
            self.task_list.add_css_class(&format!("spacing-{spacing}"));
        }
    }

    fn show_accounts(self: &Rc<Self>) {
        super::preferences::show_accounts(self);
    }

    /// While the sidebar slides over the list, going anywhere closes it.
    fn show_content(&self) {
        if self.split.is_collapsed() {
            self.split.set_show_sidebar(false);
        }
    }

    pub fn focus_quick_add(&self) {
        self.opened_for.set(None);
        self.show_content();
        self.quick_add.grab_focus();
    }

    fn edit_current_place(self: &Rc<Self>) {
        let View::Place(id) = self.view.get() else {
            return;
        };
        let Some(place) = self.data.borrow().place(id).cloned() else {
            return;
        };
        super::place_settings::present(self, place);
    }
}

fn bind_sidebar_toggles(builder: &gtk::Builder) {
    let split: adw::OverlaySplitView = object(builder, "split");
    let show: gtk::ToggleButton = object(builder, "sidebar_button");
    let hide: gtk::ToggleButton = object(builder, "sidebar_hide_button");
    for toggle in [&show, &hide] {
        split
            .bind_property("show-sidebar", toggle, "active")
            .bidirectional()
            .sync_create()
            .build();
    }
    split
        .bind_property("show-sidebar", &show, "tooltip-text")
        .transform_to(|_, shown: bool| {
            Some(if shown {
                gettext("Hide Sidebar")
            } else {
                gettext("Show Sidebar")
            })
        })
        .sync_create()
        .build();
    split
        .bind_property("collapsed", &hide, "visible")
        .sync_create()
        .build();
}
