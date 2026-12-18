use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::gio;

use chrono::Timelike;
use tasku::dates::{format_time, minutes_to_time};
use tasku::model::{Priority, RepeatFrom};
use tasku::query::View;

use super::window::Window;
use super::{dialogs, object, priority_name, service_link, sidebar_order};
use tasku::store::SidebarKind;

fn time_row(row: &adw::ActionRow, settings: &gio::Settings, key: &'static str, title: String) {
    let update = {
        let row = row.clone();
        move |settings: &gio::Settings| {
            row.set_subtitle(&format_time(minutes_to_time(settings.int(key))));
        }
    };
    update(settings);
    settings.connect_changed(Some(key), move |settings, _| update(settings));
    row.set_activatable(true);
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let settings = settings.clone();
    row.connect_activated(move |row| {
        let settings = settings.clone();
        let current = minutes_to_time(settings.int(key));
        dialogs::pick_time(row, &title, current, move |time| {
            let minutes = (time.hour() * 60 + time.minute()) as i32;
            let _ = settings.set_int(key, minutes);
        });
    });
}

/// A combo row for a string setting with fixed choices.
fn choice_row(
    row: &adw::ComboRow,
    settings: &gio::Settings,
    key: &'static str,
    choices: Vec<(&'static str, String)>,
) {
    let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
    row.set_model(Some(&gtk::StringList::new(&labels)));
    let current = settings.string(key);
    row.set_selected(
        choices
            .iter()
            .position(|(value, _)| *value == current.as_str())
            .unwrap_or(0) as u32,
    );
    let settings = settings.clone();
    row.connect_selected_notify(move |row| {
        if let Some((value, _)) = choices.get(row.selected() as usize) {
            let _ = settings.set_string(key, value);
        }
    });
}

pub fn show(window: &Rc<Window>) {
    open(window);
}

pub fn show_accounts(window: &Rc<Window>) {
    let dialog = open(window);
    dialog.set_visible_page_name("accounts");
}

fn open(window: &Rc<Window>) -> adw::PreferencesDialog {
    let builder = gtk::Builder::from_resource("/net/dunevent/Tasku/ui/preferences-dialog.ui");
    let dialog: adw::PreferencesDialog = object(&builder, "dialog");
    let settings = window.settings.clone();

    let bind = |id: &str, key: &str, property: &str| {
        let widget: glib::Object = object(&builder, id);
        settings.bind(key, &widget, property).build();
    };
    bind("background_row", "run-in-background", "active");
    bind("show_today_row", "show-today", "active");
    bind("show_recent_row", "show-recent", "active");
    bind("hide_tags_row", "hide-unused-tags", "active");
    bind("show_filters_row", "show-filters", "active");
    bind("show_tags_row", "show-tags", "active");
    bind("show_places_row", "show-places", "active");
    for (parent, child) in [
        ("show_tags_row", "hide_tags_row"),
        ("show_places_row", "hide_places_row"),
    ] {
        let parent: adw::SwitchRow = object(&builder, parent);
        parent
            .bind_property("active", &object::<gtk::Widget>(&builder, child), "visible")
            .sync_create()
            .build();
    }
    rearrange_rows(window, &builder, &dialog);
    {
        let row: adw::ActionRow = object(&builder, "editor_layout_row");
        let settings = settings.clone();
        let dialog = dialog.downgrade();
        row.connect_activated(move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.push_subpage(&super::editor_layout::page(&settings));
            }
        });
    }
    bind("hide_places_row", "hide-unused-places", "active");
    bind("remind_start_row", "remind-at-start", "active");
    bind("remind_due_row", "remind-when-due", "active");
    bind("remind_overdue_row", "remind-when-overdue", "active");
    bind("new_at_top_row", "new-tasks-at-top", "active");
    bind("wake_row", "wake-for-reminders", "active");
    bind("quiet_row", "quiet-hours", "active");
    bind("silence_eds_row", "silence-eds-reminders", "active");
    bind("persistent_row", "persistent-reminders", "active");
    object::<gtk::Widget>(&builder, "persistent_row").set_visible(!tasku::background::is_phosh());
    bind("speak_row", "speak-reminders", "active");
    bind("completion_sound_row", "completion-sound", "active");
    bind("group_row", "group-reminders-at", "value");

    let background: adw::SwitchRow = object(&builder, "background_row");
    background.connect_active_notify(|row| service_link::request_background(row.is_active()));

    let lists = window.data.borrow().lists.clone();
    let list_row: adw::ComboRow = object(&builder, "default_list_row");
    let names: Vec<&str> = lists.iter().map(|list| list.name.as_str()).collect();
    list_row.set_model(Some(&gtk::StringList::new(&names)));
    let current = settings.int64("default-list");
    list_row.set_selected(
        lists
            .iter()
            .position(|list| list.id == current)
            .unwrap_or(0) as u32,
    );
    {
        let settings = settings.clone();
        list_row.connect_selected_notify(move |row| {
            if let Some(list) = lists.get(row.selected() as usize) {
                let _ = settings.set_int64("default-list", list.id);
            }
        });
    }

    new_task_extras(window, &builder, &settings);
    launch_row(window, &object(&builder, "launch_row"), &settings);

    let priority_row: adw::ComboRow = object(&builder, "default_priority_row");
    let names: Vec<String> = Priority::ALL.iter().map(|p| priority_name(*p)).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    priority_row.set_model(Some(&gtk::StringList::new(&refs)));
    let current = Priority::parse(&settings.string("default-priority"));
    priority_row.set_selected(
        Priority::ALL
            .iter()
            .position(|p| *p == current)
            .unwrap_or(2) as u32,
    );
    {
        let settings = settings.clone();
        priority_row.connect_selected_notify(move |row| {
            if let Some(priority) = Priority::ALL.get(row.selected() as usize) {
                let _ = settings.set_string("default-priority", priority.as_str());
            }
        });
    }

    choice_row(
        &object(&builder, "default_due_row"),
        &settings,
        "default-due",
        vec![
            ("none", gettext("None")),
            ("today", gettext("Today")),
            ("tomorrow", gettext("Tomorrow")),
            ("day-after", gettext("Day After Tomorrow")),
            ("next-week", gettext("Next Week")),
            ("two-weeks", gettext("In Two Weeks")),
        ],
    );
    choice_row(
        &object(&builder, "default_start_row"),
        &settings,
        "default-start",
        vec![
            ("none", gettext("None")),
            ("due-date", gettext("Due Date")),
            ("due-time", gettext("Due Time")),
            ("day-before", gettext("Day Before Due")),
            ("week-before", gettext("Week Before Due")),
        ],
    );
    choice_row(
        &object(&builder, "default_repeat_row"),
        &settings,
        "default-repeat-from",
        vec![
            ("due", gettext("Due Date")),
            ("completion", gettext("Completion Date")),
        ],
    );
    choice_row(
        &object(&builder, "location_default_row"),
        &settings,
        "default-location-reminder",
        vec![
            ("arrival", gettext("On Arrival")),
            ("departure", gettext("On Departure")),
            ("both", gettext("On Arrival and Departure")),
        ],
    );
    choice_row(
        &object(&builder, "style_row"),
        &settings,
        "color-scheme",
        vec![
            ("system", gettext("Follow System")),
            ("light", gettext("Light")),
            ("dark", gettext("Dark")),
        ],
    );
    let mut accents = vec![("system", gettext("Follow System"))];
    for (name, label) in [
        ("blue", gettext("Blue")),
        ("teal", gettext("Teal")),
        ("green", gettext("Green")),
        ("yellow", gettext("Yellow")),
        ("orange", gettext("Orange")),
        ("red", gettext("Red")),
        ("pink", gettext("Pink")),
        ("purple", gettext("Purple")),
        ("slate", gettext("Slate")),
    ] {
        accents.push((name, label));
    }
    choice_row(
        &object(&builder, "accent_row"),
        &settings,
        "accent",
        accents,
    );
    bind("full_dates_row", "full-dates", "active");
    bind("markdown_row", "markdown", "active");
    bind("full_titles_row", "full-titles", "active");
    for (row, key) in [
        ("show_subtask_chips_row", "show-subtask-chips"),
        ("show_start_chips_row", "show-start-chips"),
        ("show_list_chips_row", "show-list-chips"),
        ("show_tag_chips_row", "show-tag-chips"),
        ("show_place_chips_row", "show-place-chips"),
    ] {
        bind(row, key, "active");
    }
    bind("list_links_row", "list-links", "active");
    choice_row(
        &object(&builder, "text_size_row"),
        &settings,
        "text-size",
        vec![
            ("small", gettext("Small")),
            ("default", gettext("Default")),
            ("large", gettext("Large")),
            ("larger", gettext("Larger")),
        ],
    );
    choice_row(
        &object(&builder, "row_spacing_row"),
        &settings,
        "row-spacing",
        vec![
            ("compact", gettext("Compact")),
            ("default", gettext("Default")),
            ("comfortable", gettext("Comfortable")),
        ],
    );
    bind("multiline_title_row", "multiline-title", "active");
    bind("editor_links_row", "editor-links", "active");
    bind("show_notes_row", "show-notes", "active");
    bind("full_notes_row", "full-notes", "active");
    settings
        .bind(
            "show-notes",
            &object::<gtk::Widget>(&builder, "full_notes_row"),
            "sensitive",
        )
        .get_only()
        .build();
    choice_row(
        &object(&builder, "chip_row"),
        &settings,
        "chip-appearance",
        vec![
            ("text-and-icon", gettext("Icon and Name")),
            ("text", gettext("Name Only")),
            ("icon", gettext("Icon Only")),
        ],
    );
    for (id, key, title) in [
        ("morning_row", "date-morning", gettext("Morning")),
        ("afternoon_row", "date-afternoon", gettext("Afternoon")),
        ("evening_row", "date-evening", gettext("Evening")),
        ("night_row", "date-night", gettext("Night")),
    ] {
        time_row(&object(&builder, id), &settings, key, title);
    }
    {
        let row: adw::ButtonRow = object(&builder, "reset_row");
        let settings = settings.clone();
        row.connect_activated(move |row| {
            let settings = settings.clone();
            dialogs::confirm(
                row,
                &gettext("Reset Settings?"),
                &gettext("Every preference returns to its default. Tasks and accounts are kept."),
                &gettext("_Reset"),
                move || {
                    if let Some(schema) = settings.settings_schema() {
                        for key in schema.list_keys() {
                            settings.reset(&key);
                        }
                    }
                },
            );
        });
    }
    {
        let row: adw::ButtonRow = object(&builder, "delete_all_row");
        let window = window.clone();
        let dialog_weak = dialog.downgrade();
        row.connect_activated(move |row| {
            let window = window.clone();
            let dialog_weak = dialog_weak.clone();
            dialogs::confirm(
                row,
                &gettext("Delete All Data?"),
                &gettext(
                    "All tasks, lists, tags, filters, places, comments, attachments, and accounts \
                     on this device are deleted. Tasks already synced stay on their servers.",
                ),
                &gettext("_Delete All"),
                move || {
                    window.delete_all_data();
                    if let Some(dialog) = dialog_weak.upgrade() {
                        dialog.close();
                    }
                },
            );
        });
    }
    time_row(
        &object(&builder, "default_time_row"),
        &settings,
        "default-reminder-time",
        gettext("Reminder Time"),
    );
    time_row(
        &object(&builder, "quiet_start_row"),
        &settings,
        "quiet-hours-start",
        gettext("Quiet Hours Start"),
    );
    time_row(
        &object(&builder, "quiet_end_row"),
        &settings,
        "quiet-hours-end",
        gettext("Quiet Hours End"),
    );

    let accounts = super::accounts::page(window);
    dialog.add(&accounts);
    dialog.present(Some(&window.window));
    dialog
}

fn tags_subtitle(tags: &[String]) -> String {
    if tags.is_empty() {
        gettext("None")
    } else {
        tags.join(", ")
    }
}

fn recurrence_subtitle(settings: &gio::Settings) -> String {
    let rule = settings.string("default-repeat");
    if rule.is_empty() {
        gettext("Does not repeat")
    } else {
        tasku::recurrence::summary(&rule, tasku::settings::default_repeat_from(settings))
    }
}

fn new_task_extras(window: &Rc<Window>, builder: &gtk::Builder, settings: &gio::Settings) {
    let tags_row: adw::ActionRow = object(builder, "default_tags_row");
    tags_row.set_subtitle(&tags_subtitle(
        &settings
            .strv("default-tags")
            .iter()
            .map(|t| t.to_string())
            .collect::<Vec<_>>(),
    ));
    {
        let settings = settings.clone();
        let weak = Rc::downgrade(window);
        tags_row.connect_activated(move |row| {
            let Some(window) = weak.upgrade() else { return };
            let all: Vec<String> = window
                .data
                .borrow()
                .tags
                .iter()
                .map(|tag| tag.name.clone())
                .collect();
            let selected: Vec<String> = settings
                .strv("default-tags")
                .iter()
                .map(|t| t.to_string())
                .collect();
            let settings = settings.clone();
            let row_weak = row.downgrade();
            dialogs::edit_tags(row, all, selected, move |tags| {
                let refs: Vec<&str> = tags.iter().map(String::as_str).collect();
                let _ = settings.set_strv("default-tags", refs);
                if let Some(row) = row_weak.upgrade() {
                    row.set_subtitle(&tags_subtitle(&tags));
                }
            });
        });
    }

    let places = window.data.borrow().places.clone();
    let place_row: adw::ComboRow = object(builder, "default_place_row");
    let mut names = vec![gettext("None")];
    names.extend(places.iter().map(|place| place.display_name()));
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    place_row.set_model(Some(&gtk::StringList::new(&refs)));
    let current = settings.int64("default-place");
    place_row.set_selected(
        places
            .iter()
            .position(|place| place.id == current)
            .map_or(0, |index| index as u32 + 1),
    );
    {
        let settings = settings.clone();
        place_row.connect_selected_notify(move |row| {
            let id = match row.selected() {
                0 => 0,
                index => places.get(index as usize - 1).map_or(0, |place| place.id),
            };
            let _ = settings.set_int64("default-place", id);
        });
    }

    let repeat_row: adw::ActionRow = object(builder, "default_recurrence_row");
    repeat_row.set_subtitle(&recurrence_subtitle(settings));
    {
        let settings = settings.clone();
        repeat_row.connect_activated(move |row| {
            let current = settings.string("default-repeat");
            let current = (!current.is_empty()).then(|| current.to_string());
            let settings = settings.clone();
            let row_weak = row.downgrade();
            dialogs::edit_repeat(
                row,
                current.as_deref(),
                tasku::settings::default_repeat_from(&settings),
                chrono::Local::now().date_naive(),
                move |choice| {
                    match choice {
                        Some((rule, from)) => {
                            let _ = settings.set_string("default-repeat", &rule);
                            let _ = settings.set_string(
                                "default-repeat-from",
                                if from == RepeatFrom::Completion {
                                    "completion"
                                } else {
                                    "due"
                                },
                            );
                        }
                        None => {
                            let _ = settings.set_string("default-repeat", "");
                        }
                    }
                    if let Some(row) = row_weak.upgrade() {
                        row.set_subtitle(&recurrence_subtitle(&settings));
                    }
                },
            );
        });
    }
}

const LAST_VIEW: &str = "last";

fn launch_row(window: &Rc<Window>, row: &adw::ComboRow, settings: &gio::Settings) {
    let mut choices: Vec<(String, String)> = vec![(LAST_VIEW.to_owned(), gettext("The Last List"))];
    let views: Vec<View> = {
        let data = window.data.borrow();
        [View::MyTasks, View::Today, View::Recent]
            .into_iter()
            .chain(data.lists.iter().map(|list| View::List(list.id)))
            .chain(data.filters.iter().map(|filter| View::Filter(filter.id)))
            .chain(data.tags.iter().map(|tag| View::Tag(tag.id)))
            .chain(data.places.iter().map(|place| View::Place(place.id)))
            .collect()
    };
    choices.extend(
        views
            .into_iter()
            .map(|view| (view.to_key(), window.view_title(view))),
    );
    let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
    row.set_model(Some(&gtk::StringList::new(&labels)));
    let current = if settings.boolean("open-last-view") {
        LAST_VIEW.to_owned()
    } else {
        settings.string("launch-view").to_string()
    };
    row.set_selected(
        choices
            .iter()
            .position(|(key, _)| *key == current)
            .unwrap_or(1) as u32,
    );
    let settings = settings.clone();
    row.connect_selected_notify(move |row| {
        let Some((key, _)) = choices.get(row.selected() as usize) else {
            return;
        };
        if key == LAST_VIEW {
            let _ = settings.set_boolean("open-last-view", true);
        } else {
            let _ = settings.set_boolean("open-last-view", false);
            let _ = settings.set_string("launch-view", key);
        }
    });
}

fn rearrange_rows(window: &Rc<Window>, builder: &gtk::Builder, dialog: &adw::PreferencesDialog) {
    let open = |row: &adw::ActionRow, title: String, kind: SidebarKind, account: Option<i64>| {
        let weak = Rc::downgrade(window);
        let dialog = dialog.downgrade();
        row.connect_activated(move |_| {
            if let (Some(window), Some(dialog)) = (weak.upgrade(), dialog.upgrade()) {
                dialog.push_subpage(&sidebar_order::page(&window, &title, kind, account));
            }
        });
    };
    for (parent, id, kind) in [
        (
            "show_filters_row",
            "rearrange_filters_row",
            SidebarKind::Filter,
        ),
        ("show_tags_row", "rearrange_tags_row", SidebarKind::Tag),
        (
            "show_places_row",
            "rearrange_places_row",
            SidebarKind::Place,
        ),
    ] {
        let parent: adw::SwitchRow = object(builder, parent);
        let row: adw::ActionRow = object(builder, id);
        let enough = sidebar_order::count(window, kind, None) >= 2;
        parent
            .bind_property("active", &row, "visible")
            .transform_to(move |_, active: bool| Some(active && enough))
            .sync_create()
            .build();
        open(&row, row.title().to_string(), kind, None);
    }

    let anchor: adw::ActionRow = object(builder, "rearrange_places_row");
    let Some(list) = anchor.parent().and_downcast::<gtk::ListBox>() else {
        return;
    };
    let mut position = anchor.index() + 1;
    let mut owners: Vec<(Option<i64>, String)> = window
        .accounts
        .borrow()
        .iter()
        .map(|account| (Some(account.id), account.name.clone()))
        .collect();
    if window.settings.boolean("local-account") {
        owners.push((None, gettext("On This Device")));
    }
    for (account, name) in owners {
        if sidebar_order::count(window, SidebarKind::List, account) < 2 {
            continue;
        }
        let heading = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&name))
            .build();
        let rearrange = adw::ActionRow::builder()
            .title(gettext("Rearrange Lists"))
            .activatable(true)
            .css_classes(["nested-setting"])
            .build();
        rearrange.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        open(
            &rearrange,
            gettext("Rearrange Lists"),
            SidebarKind::List,
            account,
        );
        list.insert(&heading, position);
        list.insert(&rearrange, position + 1);
        position += 2;
    }
}
