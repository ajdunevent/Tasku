use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use chrono::Utc;
use gettextrs::{gettext, ngettext};

use tasku::model::{Combine, Criterion, DateLimit, Filter, Priority, Rule};
use tasku::query::View;

use super::dialogs::{color_choices, dialog_shell};
use super::priority_name;
use super::window::Window;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Title,
    Priority,
    Due,
    Start,
    List,
    Tag,
    TagName,
    Repeating,
    Completed,
    NotStarted,
    HasSubtasks,
    IsSubtask,
    HasReminder,
}

impl Kind {
    const ALL: [Self; 13] = [
        Self::Title,
        Self::Priority,
        Self::Due,
        Self::Start,
        Self::List,
        Self::Tag,
        Self::TagName,
        Self::Repeating,
        Self::Completed,
        Self::NotStarted,
        Self::HasSubtasks,
        Self::IsSubtask,
        Self::HasReminder,
    ];

    fn of(criterion: &Criterion) -> Self {
        match criterion {
            Criterion::TitleContains(_) => Self::Title,
            Criterion::PriorityAtLeast(_) => Self::Priority,
            Criterion::DueBy(_) => Self::Due,
            Criterion::StartBy(_) => Self::Start,
            Criterion::InList(_) => Self::List,
            Criterion::HasTag(_) => Self::Tag,
            Criterion::TagContains(_) => Self::TagName,
            Criterion::Repeating => Self::Repeating,
            Criterion::Completed => Self::Completed,
            Criterion::NotStarted => Self::NotStarted,
            Criterion::HasSubtasks => Self::HasSubtasks,
            Criterion::IsSubtask => Self::IsSubtask,
            Criterion::HasReminder => Self::HasReminder,
        }
    }

    fn label(self) -> String {
        match self {
            Self::Title => gettext("Title Contains"),
            Self::Priority => gettext("Priority at Least"),
            Self::Due => gettext("Due By"),
            Self::Start => gettext("Starts By"),
            Self::List => gettext("In List"),
            Self::Tag => gettext("Has Tag"),
            Self::TagName => gettext("Tag Name Contains"),
            Self::Repeating => gettext("Repeats"),
            Self::Completed => gettext("Completed"),
            Self::NotStarted => gettext("Not Started"),
            Self::HasSubtasks => gettext("Has Subtasks"),
            Self::IsSubtask => gettext("Is a Subtask"),
            Self::HasReminder => gettext("Has a Reminder"),
        }
    }

    fn default_criterion(self, window: &Window) -> Option<Criterion> {
        let data = window.data.borrow();
        Some(match self {
            Self::Title => Criterion::TitleContains(String::new()),
            Self::Priority => Criterion::PriorityAtLeast(Priority::Medium),
            Self::Due => Criterion::DueBy(DateLimit::Today),
            Self::Start => Criterion::StartBy(DateLimit::Today),
            Self::List => Criterion::InList(data.lists.first()?.id),
            Self::Tag => Criterion::HasTag(data.tags.first()?.id),
            Self::TagName => Criterion::TagContains(String::new()),
            Self::Repeating => Criterion::Repeating,
            Self::Completed => Criterion::Completed,
            Self::NotStarted => Criterion::NotStarted,
            Self::HasSubtasks => Criterion::HasSubtasks,
            Self::IsSubtask => Criterion::IsSubtask,
            Self::HasReminder => Criterion::HasReminder,
        })
    }
}

fn combine_label(combine: Combine, first: bool) -> String {
    match (combine, first) {
        (Combine::And, true) => gettext("Include"),
        (Combine::AndNot, true) => gettext("Exclude"),
        (Combine::And, false) => gettext("And"),
        (Combine::Or, false) => gettext("Or"),
        (Combine::AndNot, false) => gettext("But Not"),
        (Combine::Or, true) => gettext("Or"),
    }
}

fn limit_label(limit: DateLimit) -> String {
    match limit {
        DateLimit::NoDate => gettext("No Date"),
        DateLimit::Yesterday => gettext("Yesterday"),
        DateLimit::Today => gettext("Today"),
        DateLimit::Tomorrow => gettext("Tomorrow"),
        DateLimit::DayAfterTomorrow => gettext("Day After Tomorrow"),
        DateLimit::NextWeek => gettext("Next Week"),
        DateLimit::NextMonth => gettext("Next Month"),
        DateLimit::Now => gettext("Now"),
    }
}

fn dropdown(labels: &[String], selected: usize) -> gtk::DropDown {
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let dropdown = gtk::DropDown::from_strings(&refs);
    dropdown.set_selected(selected as u32);
    dropdown.set_valign(gtk::Align::Center);
    dropdown
}

struct Editor {
    window: Rc<Window>,
    rules: RefCell<Vec<Rule>>,
    group: adw::PreferencesGroup,
    rows: RefCell<Vec<gtk::Widget>>,
    count: gtk::Label,
    name: adw::EntryRow,
    done_button: gtk::Button,
}

impl Editor {
    fn rebuild(self: &Rc<Self>) {
        for row in self.rows.take() {
            self.group.remove(&row);
        }
        let rules = self.rules.borrow().clone();
        let mut rows = Vec::new();
        for (index, rule) in rules.iter().enumerate() {
            let row = self.row(index, rule);
            self.group.add(&row);
            rows.push(row.upcast());
        }
        self.rows.replace(rows);
        self.update_count();
    }

    fn update_done(&self) {
        self.done_button
            .set_sensitive(!self.name.text().trim().is_empty() && !self.rules.borrow().is_empty());
    }

    fn update_count(&self) {
        self.update_done();
        let rules = self.rules.borrow().clone();
        let filter = Filter {
            id: 0,
            name: String::new(),
            color: String::new(),
            icon: String::new(),
            rules,
            sort_order: 0,
        };
        let data = self.window.data.borrow();
        let now = Utc::now();
        let count = data
            .tasks
            .values()
            .filter(|task| {
                !task.is_completed()
                    || filter
                        .rules
                        .iter()
                        .any(|r| r.criterion == Criterion::Completed)
            })
            .filter(|task| data.matches_filter(&filter, task, now))
            .count();
        self.count.set_label(
            &ngettext("{} task matches", "{} tasks match", count as u32)
                .replace("{}", &count.to_string()),
        );
    }

    fn set(self: &Rc<Self>, index: usize, change: impl FnOnce(&mut Rule)) {
        if let Some(rule) = self.rules.borrow_mut().get_mut(index) {
            change(rule);
        }
        self.update_count();
    }

    fn row(self: &Rc<Self>, index: usize, rule: &Rule) -> adw::ActionRow {
        let kind = Kind::of(&rule.criterion);
        let row = adw::ActionRow::builder().title(kind.label()).build();

        let first = index == 0;
        let combines: Vec<Combine> = if first {
            vec![Combine::And, Combine::AndNot]
        } else {
            Combine::ALL.to_vec()
        };
        let labels: Vec<String> = combines.iter().map(|c| combine_label(*c, first)).collect();
        let selected = combines
            .iter()
            .position(|c| *c == rule.combine)
            .unwrap_or(0);
        let combine = dropdown(&labels, selected);
        let this = self.clone();
        combine.connect_selected_notify(move |dropdown| {
            if let Some(value) = combines.get(dropdown.selected() as usize).copied() {
                this.set(index, |rule| rule.combine = value);
            }
        });
        row.add_prefix(&combine);

        if let Some(value) = self.value_widget(index, &rule.criterion) {
            row.add_suffix(&value);
        }
        let remove = gtk::Button::builder()
            .icon_name("list-remove-symbolic")
            .tooltip_text(gettext("Remove Rule"))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let this = self.clone();
        remove.connect_clicked(move |_| {
            this.rules.borrow_mut().remove(index);
            if let Some(rule) = this.rules.borrow_mut().first_mut()
                && rule.combine == Combine::Or
            {
                rule.combine = Combine::And;
            }
            this.rebuild();
        });
        row.add_suffix(&remove);
        row
    }

    fn value_widget(self: &Rc<Self>, index: usize, criterion: &Criterion) -> Option<gtk::Widget> {
        let data = self.window.data.borrow();
        let this = self.clone();
        Some(match criterion {
            Criterion::TitleContains(text) | Criterion::TagContains(text) => {
                let entry = gtk::Entry::builder()
                    .text(text)
                    .width_chars(8)
                    .valign(gtk::Align::Center)
                    .build();
                let tag = matches!(criterion, Criterion::TagContains(_));
                entry.connect_changed(move |entry| {
                    let text = entry.text().to_string();
                    this.set(index, |rule| {
                        rule.criterion = if tag {
                            Criterion::TagContains(text)
                        } else {
                            Criterion::TitleContains(text)
                        };
                    });
                });
                entry.upcast()
            }
            Criterion::PriorityAtLeast(priority) => {
                let labels: Vec<String> = Priority::ALL.iter().map(|p| priority_name(*p)).collect();
                let selected = Priority::ALL
                    .iter()
                    .position(|p| p == priority)
                    .unwrap_or(0);
                let dropdown = dropdown(&labels, selected);
                dropdown.connect_selected_notify(move |dropdown| {
                    if let Some(priority) = Priority::ALL.get(dropdown.selected() as usize).copied()
                    {
                        this.set(index, |rule| {
                            rule.criterion = Criterion::PriorityAtLeast(priority)
                        });
                    }
                });
                dropdown.upcast()
            }
            Criterion::DueBy(limit) | Criterion::StartBy(limit) => {
                let labels: Vec<String> = DateLimit::ALL.iter().map(|l| limit_label(*l)).collect();
                let selected = DateLimit::ALL.iter().position(|l| l == limit).unwrap_or(0);
                let dropdown = dropdown(&labels, selected);
                let due = matches!(criterion, Criterion::DueBy(_));
                dropdown.connect_selected_notify(move |dropdown| {
                    if let Some(limit) = DateLimit::ALL.get(dropdown.selected() as usize).copied() {
                        this.set(index, |rule| {
                            rule.criterion = if due {
                                Criterion::DueBy(limit)
                            } else {
                                Criterion::StartBy(limit)
                            };
                        });
                    }
                });
                dropdown.upcast()
            }
            Criterion::InList(id) => {
                let ids: Vec<i64> = data.lists.iter().map(|list| list.id).collect();
                let labels: Vec<String> = data.lists.iter().map(|list| list.name.clone()).collect();
                let selected = ids.iter().position(|list| list == id).unwrap_or(0);
                let dropdown = dropdown(&labels, selected);
                dropdown.connect_selected_notify(move |dropdown| {
                    if let Some(id) = ids.get(dropdown.selected() as usize).copied() {
                        this.set(index, |rule| rule.criterion = Criterion::InList(id));
                    }
                });
                dropdown.upcast()
            }
            Criterion::HasTag(id) => {
                let ids: Vec<i64> = data.tags.iter().map(|tag| tag.id).collect();
                let labels: Vec<String> = data.tags.iter().map(|tag| tag.name.clone()).collect();
                let selected = ids.iter().position(|tag| tag == id).unwrap_or(0);
                let dropdown = dropdown(&labels, selected);
                dropdown.connect_selected_notify(move |dropdown| {
                    if let Some(id) = ids.get(dropdown.selected() as usize).copied() {
                        this.set(index, |rule| rule.criterion = Criterion::HasTag(id));
                    }
                });
                dropdown.upcast()
            }
            _ => return None,
        })
    }

    fn add_menu(self: &Rc<Self>) -> gtk::MenuButton {
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        let popover = gtk::Popover::builder()
            .child(&column)
            .css_classes(["menu"])
            .build();
        for kind in Kind::ALL {
            if kind.default_criterion(&self.window).is_none() {
                continue;
            }
            let button = gtk::Button::builder()
                .child(
                    &gtk::Label::builder()
                        .label(kind.label())
                        .xalign(0.0)
                        .build(),
                )
                .css_classes(["flat", "snooze-choice"])
                .build();
            let this = self.clone();
            let weak = popover.downgrade();
            button.connect_clicked(move |_| {
                if let Some(popover) = weak.upgrade() {
                    popover.popdown();
                }
                let Some(criterion) = kind.default_criterion(&this.window) else {
                    return;
                };
                this.rules.borrow_mut().push(Rule {
                    combine: Combine::And,
                    criterion,
                });
                this.rebuild();
            });
            column.append(&button);
        }
        gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(gettext("Add Rule"))
            .popover(&popover)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build()
    }
}

pub fn edit(window: &Rc<Window>, existing: Option<Filter>) {
    let title = if existing.is_some() {
        gettext("Edit Filter")
    } else {
        gettext("New Filter")
    };
    let (dialog, done_button, content) = dialog_shell(&title, 460);

    let name = adw::EntryRow::builder()
        .title(gettext("Name"))
        .text(existing.as_ref().map_or("", |f| f.name.as_str()))
        .build();
    let name_group = adw::PreferencesGroup::new();
    name_group.add(&name);
    content.append(&name_group);
    let (colors, color) = color_choices(existing.as_ref().map_or("", |f| f.color.as_str()));
    content.append(&colors);
    let (icon_button, icon) =
        super::symbols::chooser(existing.as_ref().map_or("", |f| f.icon.as_str()));
    content.append(&icon_button);

    let group = adw::PreferencesGroup::builder()
        .title(gettext("Rules"))
        .description(gettext("Rules apply in order, from the top"))
        .build();
    let count = gtk::Label::builder()
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();
    let editor = Rc::new(Editor {
        window: window.clone(),
        rules: RefCell::new(
            existing
                .as_ref()
                .map(|f| f.rules.clone())
                .unwrap_or_default(),
        ),
        group: group.clone(),
        rows: RefCell::default(),
        count: count.clone(),
        name: name.clone(),
        done_button: done_button.clone(),
    });
    group.set_header_suffix(Some(&editor.add_menu()));
    content.append(&group);
    content.append(&count);
    editor.rebuild();

    let weak_editor = Rc::downgrade(&editor);
    name.connect_changed(move |_| {
        if let Some(editor) = weak_editor.upgrade() {
            editor.update_done();
        }
    });

    let parent = window.window.clone();
    let window = window.clone();
    let weak = dialog.downgrade();
    done_button.connect_clicked(move |_| {
        let mut filter = existing.clone().unwrap_or(Filter {
            id: 0,
            name: String::new(),
            color: String::new(),
            icon: String::new(),
            rules: Vec::new(),
            sort_order: 0,
        });
        filter.name = name.text().trim().to_owned();
        filter.color = color.borrow().clone();
        filter.icon = icon.borrow().clone();
        filter.rules = editor.rules.borrow().clone();
        let result = {
            let store = window.store.borrow();
            if filter.id > 0 {
                store.update_filter(&filter).map(|()| filter.id)
            } else {
                store.add_filter(&filter)
            }
        };
        match result {
            Ok(id) => {
                window.changed();
                window.set_view(View::Filter(id));
            }
            Err(err) => log::warn!("Could not save the filter: {err}"),
        }
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    dialog.present(Some(&parent));
}
