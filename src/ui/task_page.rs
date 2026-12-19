use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use chrono::{Local, Utc};
use gettextrs::gettext;
use gtk::{gio, glib};

use tasku::dates;
use tasku::model::{Alarm, AlarmKind, Priority, RepeatFrom, Task, When};
use tasku::recurrence;
use tasku::settings;

use super::window::Window;
use super::{dialogs, object, priority_class, priority_name};

pub struct TaskPage {
    window: Weak<Window>,
    page: adw::NavigationPage,
    task: RefCell<Task>,
    alarms: RefCell<Vec<Alarm>>,
    tags: RefCell<Vec<String>>,
    loading: Cell<bool>,
    done_check: gtk::CheckButton,
    title_view: gtk::TextView,
    title_placeholder: gtk::Label,
    due_row: adw::ActionRow,
    due_clear: gtk::Button,
    start_row: adw::ActionRow,
    start_clear: gtk::Button,
    priority_buttons: Vec<(Priority, gtk::ToggleButton)>,
    repeat_row: adw::ActionRow,
    list_row: adw::ComboRow,
    list_ids: RefCell<Vec<i64>>,
    list_looks: Rc<RefCell<Vec<(String, String)>>>,
    tags_row: adw::ActionRow,
    discreet_row: adw::ActionRow,
    lock_screen: Cell<bool>,
    reminders_group: adw::PreferencesGroup,
    reminder_rows: RefCell<Vec<adw::ActionRow>>,
    notes_view: gtk::TextView,
    subtasks_group: adw::PreferencesGroup,
    subtask_rows: RefCell<Vec<adw::ActionRow>>,
    add_subtask: adw::EntryRow,
    info_label: gtk::Label,
    location_row: adw::ActionRow,
    _layout: Rc<super::editor_layout::Layout>,
    extras: Rc<super::task_extras::Extras>,
}

impl TaskPage {
    pub fn new(window: &Rc<Window>, id: i64) -> Option<Rc<Self>> {
        let task = window.store.borrow().task(id).ok().flatten()?;
        let builder = gtk::Builder::from_resource("/net/dunevent/Tasku/ui/task-page.ui");
        let priority_box: gtk::Box = object(&builder, "priority_box");
        let mut priority_buttons = Vec::new();
        for priority in Priority::ALL {
            let button = gtk::ToggleButton::builder()
                .css_classes(["priority-choice", priority_class(priority)])
                .tooltip_text(priority_name(priority))
                .valign(gtk::Align::Center)
                .build();
            if let Some((_, first)) = priority_buttons.first() {
                button.set_group(Some(first));
            }
            priority_box.append(&button);
            priority_buttons.push((priority, button));
        }

        let location_row = adw::ActionRow::builder()
            .title(gettext("Location"))
            .activatable(true)
            .build();
        location_row.add_prefix(&gtk::Image::from_icon_name("mark-location-symbolic"));
        location_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let widgets: std::collections::HashMap<&'static str, gtk::Widget> = [
            ("due", object::<gtk::Widget>(&builder, "due_row")),
            ("start", object(&builder, "start_row")),
            ("priority", object(&builder, "priority_row")),
            ("repeat", object(&builder, "repeat_row")),
            ("list", object(&builder, "list_row")),
            ("tags", object(&builder, "tags_row")),
            ("discreet", object(&builder, "discreet_row")),
            ("reminders", object(&builder, "reminders_group")),
            ("location", location_row.clone().upcast()),
            ("notes", object(&builder, "notes_group")),
            ("subtasks", object(&builder, "subtasks_group")),
            ("time", object(&builder, "time_group")),
            ("comments", object(&builder, "comments_group")),
            ("attachments", object(&builder, "attachments_group")),
            ("info", object(&builder, "info_label")),
        ]
        .into_iter()
        .collect();
        let sections: gtk::Box = object(&builder, "sections");
        let details: gtk::Widget = object(&builder, "details_group");
        sections.remove(&details);
        let layout = Rc::new(super::editor_layout::Layout::new(sections, widgets));
        layout.arrange(&window.settings);
        super::editor_layout::watch(&window.settings, &layout);

        let this = Rc::new(Self {
            window: Rc::downgrade(window),
            page: object(&builder, "page"),
            task: RefCell::new(task),
            alarms: RefCell::default(),
            tags: RefCell::default(),
            loading: Cell::new(false),
            done_check: object(&builder, "done_check"),
            title_view: object(&builder, "title_view"),
            title_placeholder: object(&builder, "title_placeholder"),
            due_row: object(&builder, "due_row"),
            due_clear: object(&builder, "due_clear"),
            start_row: object(&builder, "start_row"),
            start_clear: object(&builder, "start_clear"),
            priority_buttons,
            repeat_row: object(&builder, "repeat_row"),
            list_row: object(&builder, "list_row"),
            list_ids: RefCell::default(),
            list_looks: Rc::default(),
            tags_row: object(&builder, "tags_row"),
            discreet_row: object(&builder, "discreet_row"),
            lock_screen: Cell::new(false),
            reminders_group: object(&builder, "reminders_group"),
            reminder_rows: RefCell::default(),
            notes_view: object(&builder, "notes_view"),
            subtasks_group: object(&builder, "subtasks_group"),
            subtask_rows: RefCell::default(),
            add_subtask: object(&builder, "add_subtask"),
            info_label: object(&builder, "info_label"),
            location_row,
            _layout: layout,
            extras: super::task_extras::Extras::new(window, &builder, id),
        });
        this.connect();
        this.load();
        Some(this)
    }

    pub fn page(&self) -> adw::NavigationPage {
        self.page.clone()
    }

    fn window(&self) -> Option<Rc<Window>> {
        self.window.upgrade()
    }

    pub fn id(&self) -> i64 {
        self.task.borrow().id
    }

    fn connect(self: &Rc<Self>) {
        super::markdown_view::attach(&self.notes_view);
        {
            let weak = self.window.clone();
            let task = self.id();
            self.location_row.connect_activated(move |_| {
                if let Some(window) = weak.upgrade() {
                    if let Some(editor) = window.editor_page() {
                        editor.save();
                    }
                    super::place_picker::pick(&window, task);
                }
            });
        }
        self.list_row.set_factory(Some(&self.list_factory()));
        let actions = gio::SimpleActionGroup::new();
        let delete = gio::SimpleAction::new("delete", None);
        {
            let weak = Rc::downgrade(self);
            delete.connect_activate(move |_, _| {
                let Some(this) = weak.upgrade() else { return };
                let Some(window) = this.window() else { return };
                let id = this.id();
                window.close_editor();
                window.delete_task(id);
            });
        }
        actions.add_action(&delete);
        self.page.insert_action_group("task", Some(&actions));

        {
            let weak = Rc::downgrade(self);
            self.done_check.connect_toggled(move |check| {
                let Some(this) = weak.upgrade() else { return };
                if this.loading.get() {
                    return;
                }
                this.save();
                if let Some(window) = this.window() {
                    window.set_completed(this.id(), check.is_active());
                }
                this.load();
            });
        }
        {
            let placeholder = self.title_placeholder.downgrade();
            let view = self.title_view.downgrade();
            self.title_view.buffer().connect_changed(move |buffer| {
                if let Some(placeholder) = placeholder.upgrade() {
                    placeholder.set_visible(buffer.char_count() == 0);
                }
                // Wrapped text otherwise keeps the height of one line after set_text.
                let view = view.clone();
                glib::idle_add_local_once(move || {
                    if let Some(view) = view.upgrade() {
                        view.queue_resize();
                    }
                });
            });
        }
        {
            let weak = Rc::downgrade(self);
            let keys = gtk::EventControllerKey::new();
            keys.connect_key_pressed(move |_, key, _, state| {
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let enter = matches!(
                    key,
                    gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter | gtk::gdk::Key::ISO_Enter
                );
                if !enter || state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                    return glib::Propagation::Proceed;
                }
                if this.multiline_title() {
                    return glib::Propagation::Proceed;
                }
                this.save();
                glib::Propagation::Stop
            });
            self.title_view.add_controller(keys);
        }

        let date_editor = |row: &adw::ActionRow, clear: &gtk::Button, is_due: bool| {
            let weak = Rc::downgrade(self);
            row.connect_activated(move |row| {
                let Some(this) = weak.upgrade() else { return };
                let Some(window) = this.window() else { return };
                let current = if is_due {
                    this.task.borrow().due
                } else {
                    this.task.borrow().start
                };
                let title = if is_due {
                    gettext("Due Date")
                } else {
                    gettext("Start Date")
                };
                let default_time = settings::reminder_settings(&window.settings).default_time;
                let weak = Rc::downgrade(&this);
                dialogs::pick_date(
                    row,
                    &title,
                    current,
                    true,
                    false,
                    default_time,
                    move |when| {
                        let Some(this) = weak.upgrade() else { return };
                        this.set_date(is_due, when);
                    },
                );
            });
            let weak = Rc::downgrade(self);
            clear.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.set_date(is_due, None);
                }
            });
        };
        date_editor(&self.due_row, &self.due_clear, true);
        date_editor(&self.start_row, &self.start_clear, false);

        for (priority, button) in &self.priority_buttons {
            let weak = Rc::downgrade(self);
            let priority = *priority;
            button.connect_toggled(move |button| {
                let Some(this) = weak.upgrade() else { return };
                if this.loading.get() || !button.is_active() {
                    return;
                }
                this.task.borrow_mut().priority = priority;
                this.save();
            });
        }

        {
            let weak = Rc::downgrade(self);
            self.repeat_row.connect_activated(move |row| {
                let Some(this) = weak.upgrade() else { return };
                let (current, from, anchor) = {
                    let task = this.task.borrow();
                    (
                        task.recurrence.clone(),
                        task.repeat_from,
                        task.due
                            .map(|due| due.local_date())
                            .unwrap_or_else(|| Local::now().date_naive()),
                    )
                };
                let weak = Rc::downgrade(&this);
                dialogs::edit_repeat(row, current.as_deref(), from, anchor, move |result| {
                    let Some(this) = weak.upgrade() else { return };
                    {
                        let mut task = this.task.borrow_mut();
                        match result {
                            Some((rule, from)) => {
                                task.recurrence = Some(rule);
                                task.repeat_from = from;
                                if task.due.is_none() && from == RepeatFrom::DueDate {
                                    task.due = Some(When::Date(Local::now().date_naive()));
                                }
                            }
                            None => {
                                task.recurrence = None;
                                task.repeat_from = RepeatFrom::DueDate;
                            }
                        }
                    }
                    this.save();
                    this.load();
                });
            });
        }

        {
            let weak = Rc::downgrade(self);
            self.list_row.connect_selected_notify(move |row| {
                let Some(this) = weak.upgrade() else { return };
                if this.loading.get() {
                    return;
                }
                let Some(list) = this.list_ids.borrow().get(row.selected() as usize).copied()
                else {
                    return;
                };
                let moved = {
                    let mut task = this.task.borrow_mut();
                    let moved = task.list_id != list;
                    task.list_id = list;
                    moved
                };
                if moved {
                    this.save();
                    this.move_subtasks(list);
                }
            });
        }

        {
            let weak = Rc::downgrade(self);
            let lock_weak = weak.clone();
            glib::spawn_future_local(async move {
                let available = tasku::lockscreen::available().await;
                if let Some(this) = lock_weak.upgrade() {
                    this.lock_screen.set(available);
                    this.show_discreet_title();
                }
            });
            let discreet_weak = weak.clone();
            self.discreet_row.connect_activated(move |row| {
                let Some(this) = discreet_weak.upgrade() else {
                    return;
                };
                let current = this.task.borrow().discreet_title.clone();
                let weak = Rc::downgrade(&this);
                let hint = this.discreet_hint();
                dialogs::edit_discreet_title(row, &current, &hint, move |title| {
                    let Some(this) = weak.upgrade() else { return };
                    this.task.borrow_mut().discreet_title = title;
                    this.show_discreet_title();
                    this.save();
                });
            });
            self.tags_row.connect_activated(move |row| {
                let Some(this) = weak.upgrade() else { return };
                let Some(window) = this.window() else { return };
                let all: Vec<String> = window
                    .data
                    .borrow()
                    .tags
                    .iter()
                    .map(|tag| tag.name.clone())
                    .collect();
                let selected = this.tags.borrow().clone();
                let weak = Rc::downgrade(&this);
                dialogs::edit_tags(row, all, selected, move |tags| {
                    let Some(this) = weak.upgrade() else { return };
                    this.tags.replace(tags);
                    this.save();
                    this.load();
                });
            });
        }

        {
            let weak = Rc::downgrade(self);
            let add: gtk::Button = self
                .reminders_group
                .header_suffix()
                .and_downcast()
                .expect("the add reminder button");
            add.connect_clicked(move |button| {
                let Some(this) = weak.upgrade() else { return };
                let Some(window) = this.window() else { return };
                let (has_start, has_due) = {
                    let task = this.task.borrow();
                    (task.start.is_some(), task.due.is_some())
                };
                let default_time = settings::reminder_settings(&window.settings).default_time;
                let weak = Rc::downgrade(&this);
                dialogs::add_reminder(button, has_start, has_due, default_time, move |alarm| {
                    let Some(this) = weak.upgrade() else { return };
                    {
                        let mut alarms = this.alarms.borrow_mut();
                        if !alarms.iter().any(|existing| existing.same(&alarm)) {
                            alarms.push(alarm);
                            alarms.sort_by_key(Alarm::sort_key);
                        }
                    }
                    this.save();
                    this.load();
                });
            });
        }

        {
            let weak = Rc::downgrade(self);
            self.add_subtask.connect_apply(move |entry| {
                let Some(this) = weak.upgrade() else { return };
                let Some(window) = this.window() else { return };
                let title = entry.text().trim().to_owned();
                if title.is_empty() {
                    return;
                }
                this.save();
                let parent = this.task.borrow().clone();
                if window.new_task(&title, Some(&parent)).is_some() {
                    entry.set_text("");
                    this.load();
                }
            });
        }
    }

    fn set_date(&self, is_due: bool, when: Option<When>) {
        {
            let mut task = self.task.borrow_mut();
            if is_due {
                task.set_due_keeping_start(when);
            } else {
                task.start = when;
            }
            task.reminder_last = None;
        }
        self.save();
        self.load();
    }

    fn move_subtasks(&self, list: i64) {
        let Some(window) = self.window() else { return };
        let store = window.store.borrow();
        let ids = store.with_descendants(self.id()).unwrap_or_default();
        for id in ids.into_iter().skip(1) {
            if let Ok(Some(mut child)) = store.task(id) {
                child.list_id = list;
                let _ = store.update_task(&mut child);
            }
        }
        drop(store);
        window.changed();
    }

    fn list_factory(&self) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            item.set_child(Some(&gtk::Box::builder().spacing(6).build()));
        });
        let looks = self.list_looks.clone();
        let combo = self.list_row.downgrade();
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let (Some(row), Some(name)) = (
                item.child().and_downcast::<gtk::Box>(),
                item.item()
                    .and_downcast::<gtk::StringObject>()
                    .map(|s| s.string()),
            ) else {
                return;
            };
            while let Some(child) = row.first_child() {
                row.remove(&child);
            }
            let looks = looks.borrow();
            let object = item.item();
            let position = combo
                .upgrade()
                .and_then(|combo| combo.model())
                .and_then(|model| (0..model.n_items()).find(|&index| model.item(index) == object))
                .unwrap_or(0);
            let (icon, color) = looks
                .get(position as usize)
                .map_or(("", ""), |(icon, color)| (icon.as_str(), color.as_str()));
            row.append(&super::symbols::icon_or(icon, super::symbols::LIST, color));
            row.append(&gtk::Label::new(Some(&name)));
        });
        factory
    }

    pub fn load(&self) {
        let Some(window) = self.window() else { return };
        let id = self.id();
        let (task, alarms, tags, lists, children, all_tags) = {
            let store = window.store.borrow();
            let Ok(Some(task)) = store.task(id) else {
                return;
            };
            let data = window.data.borrow();
            let children: Vec<Task> = data
                .children_of(id)
                .iter()
                .filter_map(|child| data.tasks.get(child).cloned())
                .collect();
            (
                task,
                store.alarms_of(id).unwrap_or_default(),
                store.tags_of(id).unwrap_or_default(),
                data.lists.clone(),
                children,
                data.tags.clone(),
            )
        };
        self.loading.set(true);
        let now = Utc::now();

        self.done_check.set_active(task.is_completed());
        for priority in Priority::ALL {
            self.done_check.remove_css_class(priority_class(priority));
        }
        self.done_check.add_css_class(priority_class(task.priority));
        if self.title_text() != task.title {
            self.title_view.buffer().set_text(&task.title);
        }
        let notes = self.notes_view.buffer();
        if notes.text(&notes.start_iter(), &notes.end_iter(), false) != task.notes {
            notes.set_text(&task.notes);
        }
        super::markdown_view::restyle(&self.notes_view);

        let describe = |when: Option<When>| match when {
            Some(when) => dates::format_when(when, now),
            None => gettext("None"),
        };
        self.due_row.set_subtitle(&describe(task.due));
        self.due_clear.set_visible(task.due.is_some());
        self.start_row.set_subtitle(&describe(task.start));
        self.start_clear.set_visible(task.start.is_some());
        if task.is_overdue(now) {
            self.due_row.add_css_class("error");
        } else {
            self.due_row.remove_css_class("error");
        }

        for (priority, button) in &self.priority_buttons {
            button.set_active(*priority == task.priority);
        }

        self.repeat_row
            .set_subtitle(&match task.recurrence.as_deref() {
                Some(rule) if task.is_recurring() => recurrence::summary(rule, task.repeat_from),
                _ => gettext("Does not repeat"),
            });

        self.list_looks.replace(
            lists
                .iter()
                .map(|list| (list.icon.clone(), list.color.clone()))
                .collect(),
        );
        let names: Vec<&str> = lists.iter().map(|list| list.name.as_str()).collect();
        self.list_row.set_model(Some(&gtk::StringList::new(&names)));
        self.list_ids
            .replace(lists.iter().map(|list| list.id).collect());
        if let Some(index) = lists.iter().position(|list| list.id == task.list_id) {
            self.list_row.set_selected(index as u32);
        }
        self.list_row.set_sensitive(task.parent_id.is_none());

        self.tags_row.set_subtitle(&if tags.is_empty() {
            gettext("None")
        } else {
            tags.iter()
                .map(|name| {
                    let tag = all_tags.iter().find(|tag| &tag.name == name);
                    format!(
                        "{} {}",
                        super::symbols::inline_markup(
                            tag.map_or("", |t| t.icon.as_str()),
                            super::symbols::LABEL,
                            tag.map_or("", |t| t.color.as_str()),
                        ),
                        glib::markup_escape_text(name)
                    )
                })
                .collect::<Vec<_>>()
                .join("   ")
        });

        for row in self.reminder_rows.take() {
            self.reminders_group.remove(&row);
        }
        let mut rows = Vec::new();
        for alarm in &alarms {
            let row = adw::ActionRow::builder()
                .title(dialogs::alarm_label(alarm))
                .build();
            let remove = gtk::Button::builder()
                .icon_name("edit-delete-symbolic")
                .tooltip_text(gettext("Remove Reminder"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let weak = self.window.clone();
            let alarm = *alarm;
            remove.connect_clicked(move |_| {
                let Some(window) = weak.upgrade() else { return };
                if let Some(editor) = window.editor_page() {
                    editor
                        .alarms
                        .borrow_mut()
                        .retain(|existing| !existing.same(&alarm));
                    editor.save();
                    editor.load();
                }
            });
            row.add_suffix(&remove);
            self.reminders_group.add(&row);
            rows.push(row);
        }
        if alarms.is_empty() {
            let row = adw::ActionRow::builder()
                .title(gettext("No reminders"))
                .css_classes(["dim-label"])
                .build();
            self.reminders_group.add(&row);
            rows.push(row);
        }
        self.update_location_row(task.id);
        self.reminder_rows.replace(rows);

        for row in self.subtask_rows.take() {
            self.subtasks_group.remove(&row);
        }
        let mut rows = Vec::new();
        for child in &children {
            let check = gtk::CheckButton::builder()
                .active(child.is_completed())
                .valign(gtk::Align::Center)
                .css_classes(["task-check", priority_class(child.priority)])
                .build();
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&child.title).as_str())
                .activatable(true)
                .build();
            row.add_prefix(&check);
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let child_id = child.id;
            let weak = self.window.clone();
            check.connect_toggled(move |check| {
                let Some(window) = weak.upgrade() else { return };
                let active = check.is_active();
                glib::idle_add_local_once(move || {
                    window.set_completed(child_id, active);
                    if let Some(editor) = window.editor_page() {
                        editor.load();
                    }
                });
            });
            let weak = self.window.clone();
            row.connect_activated(move |_| {
                if let Some(window) = weak.upgrade() {
                    window.open_subtask(child_id);
                }
            });
            self.subtasks_group.add(&row);
            rows.push(row);
        }
        self.subtask_rows.replace(rows);
        // The entry for a new subtask stays last.
        self.subtasks_group.remove(&self.add_subtask);
        self.subtasks_group.add(&self.add_subtask);

        let info = gettext("Created {created} · Modified {modified}")
            .replace(
                "{created}",
                &dates::format_when(When::Time(task.created), now),
            )
            .replace(
                "{modified}",
                &dates::format_when(When::Time(task.modified), now),
            );
        self.info_label.set_label(&info);
        self.extras.load();

        self.task.replace(task);
        self.show_discreet_title();
        self.alarms.replace(alarms);
        self.tags.replace(tags);
        self.loading.set(false);
    }

    fn update_location_row(&self, task: i64) {
        let (geofence, place) = self
            .window
            .upgrade()
            .map(|window| {
                let store = window.store.borrow();
                let geofence = store.geofence(task).ok().flatten();
                let place = geofence.and_then(|geofence| {
                    store
                        .places()
                        .ok()?
                        .into_iter()
                        .find(|place| place.id == geofence.place_id)
                });
                (geofence, place)
            })
            .unwrap_or_default();
        let subtitle = match (geofence, &place) {
            (Some(geofence), Some(place)) => {
                let when = match (geofence.arrival, geofence.departure) {
                    (true, true) => gettext("When arriving and leaving"),
                    (false, true) => gettext("When leaving"),
                    (true, false) => gettext("When arriving"),
                    (false, false) => gettext("No reminder"),
                };
                format!("{} · {when}", place.display_name())
            }
            _ => gettext("None"),
        };
        self.location_row
            .set_subtitle(&glib::markup_escape_text(&subtitle));
    }

    fn title_text(&self) -> String {
        let buffer = self.title_view.buffer();
        buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), false)
            .to_string()
    }

    fn multiline_title(&self) -> bool {
        self.window()
            .is_some_and(|window| window.settings.boolean("multiline-title"))
    }

    fn discreet_hint(&self) -> String {
        if self.lock_screen.get() {
            gettext("Used on lockscreen and when read aloud")
        } else {
            gettext("Used when read aloud")
        }
    }

    fn show_discreet_title(&self) {
        let title = self.task.borrow().discreet_title.trim().to_owned();
        self.discreet_row.set_subtitle(&if title.is_empty() {
            self.discreet_hint()
        } else {
            glib::markup_escape_text(&title).to_string()
        });
    }

    pub fn save(&self) {
        let Some(window) = self.window() else { return };
        let title = if self.multiline_title() {
            self.title_text().trim().to_owned()
        } else {
            self.title_text()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let buffer = self.notes_view.buffer();
        let notes = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), false)
            .to_string();
        let id = self.id();
        let mut store = window.store.borrow_mut();
        let Ok(Some(stored)) = store.task(id) else {
            return;
        };
        let stored_alarms = store.alarms_of(id).unwrap_or_default();
        let stored_tags = store.tags_of(id).unwrap_or_default();

        let mut task = self.task.borrow().clone();
        if !title.is_empty() {
            task.title = title;
        }
        task.notes = notes;
        // Completion is changed through the window, which handles repeats.
        task.completed = stored.completed;
        let alarms = self.alarms.borrow().clone();
        let tags = self.tags.borrow().clone();

        let fields_changed = task != stored;
        let alarms_changed = alarms.len() != stored_alarms.len()
            || alarms.iter().zip(&stored_alarms).any(|(a, b)| !a.same(b));
        let tags_changed = tags != stored_tags;
        if !(fields_changed || alarms_changed || tags_changed) {
            return;
        }
        let result = store.transaction(|store| {
            store.update_task(&mut task)?;
            if alarms_changed {
                let kept: Vec<Alarm> = alarms
                    .iter()
                    .copied()
                    .filter(
                        |alarm| !matches!(alarm.kind, AlarmKind::Snooze(time) if time < Utc::now()),
                    )
                    .collect();
                store.set_alarms(id, &kept)?;
            }
            if tags_changed {
                store.set_tags(id, &tags)?;
            }
            Ok(())
        });
        drop(store);
        match result {
            Ok(()) => {
                self.task.replace(task);
                window.changed();
            }
            Err(err) => log::warn!("Could not save task {id}: {err}"),
        }
    }
}
