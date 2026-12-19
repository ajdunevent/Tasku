use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveTime, Weekday};
use gettextrs::{gettext, ngettext};

use tasku::dates;
use tasku::model::{Alarm, AlarmKind, COLORS, DAY, HOUR, MINUTE, RepeatFrom, When, local_instant};
use tasku::recurrence::{self, Freq, Rule, Until};

use super::time_picker::TimePicker;

pub(crate) fn dialog_shell(title: &str, width: i32) -> (adw::Dialog, gtk::Button, gtk::Box) {
    let done = gtk::Button::builder()
        .label(gettext("_Done"))
        .use_underline(true)
        .css_classes(["suggested-action"])
        .build();
    let cancel = gtk::Button::builder()
        .label(gettext("_Cancel"))
        .use_underline(true)
        .build();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&done);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(12)
        .margin_end(12)
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&adw::Clamp::builder().child(&content).build())
        .build();
    let toolbar = adw::ToolbarView::builder().content(&scrolled).build();
    toolbar.add_top_bar(&header);
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(width)
        .child(&toolbar)
        .build();
    let weak = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    dialog.set_default_widget(Some(&done));
    (dialog, done, content)
}

fn glib_date(date: NaiveDate) -> glib::DateTime {
    glib::DateTime::from_local(
        date.year(),
        date.month() as i32,
        date.day() as i32,
        12,
        0,
        0.0,
    )
    .expect("a valid date")
}

fn calendar_date(calendar: &gtk::Calendar) -> NaiveDate {
    let date = calendar.date();
    NaiveDate::from_ymd_opt(date.year(), date.month() as u32, date.day_of_month() as u32)
        .unwrap_or_else(|| Local::now().date_naive())
}

/// Picks a date and optionally a time. `None` removes the date.
pub fn pick_date(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    initial: Option<When>,
    allow_none: bool,
    force_time: bool,
    default_time: NaiveTime,
    done: impl Fn(Option<When>) + 'static,
) {
    let (dialog, done_button, content) = dialog_shell(title, 360);
    let today = Local::now().date_naive();
    let done = Rc::new(done);

    let calendar = gtk::Calendar::new();
    calendar.select_day(&glib_date(initial.map_or(today, |when| when.local_date())));

    let time_switch = adw::SwitchRow::builder()
        .title(gettext("Time"))
        .active(force_time || initial.is_some_and(|when| when.has_time()))
        .sensitive(!force_time)
        .build();
    let picker = TimePicker::new(
        initial
            .and_then(|when| when.local_time())
            .unwrap_or(default_time),
    );
    let picker_row = gtk::ListBoxRow::builder()
        .activatable(false)
        .child(&picker.widget)
        .build();
    picker.widget.set_margin_top(6);
    picker.widget.set_margin_bottom(6);
    time_switch
        .bind_property("active", &picker_row, "visible")
        .sync_create()
        .build();
    let time_group = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    time_group.append(&time_switch);
    time_group.append(&picker_row);

    let result = {
        let time_switch = time_switch.clone();
        let picker = picker.clone();
        move |date: NaiveDate| {
            if time_switch.is_active() {
                When::Time(local_instant(date.and_time(picker.time())))
            } else {
                When::Date(date)
            }
        }
    };
    let result = Rc::new(result);

    let quick = adw::WrapBox::builder()
        .child_spacing(6)
        .line_spacing(6)
        .halign(gtk::Align::Center)
        .build();
    let mut choices: Vec<(String, Option<NaiveDate>)> = vec![
        (gettext("Today"), Some(today)),
        (gettext("Tomorrow"), Some(today + Duration::days(1))),
        (gettext("Next Week"), Some(today + Duration::days(7))),
    ];
    if allow_none {
        choices.push((gettext("No Date"), None));
    }
    for (label, date) in choices {
        let button = gtk::Button::builder()
            .label(label)
            .css_classes(["pill", "quick-date"])
            .build();
        let dialog = dialog.downgrade();
        let done = done.clone();
        let result = result.clone();
        button.connect_clicked(move |_| {
            done(date.map(|date| result(date)));
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        });
        quick.append(&button);
    }

    content.append(&quick);
    content.append(&calendar);
    content.append(&time_group);

    let weak = dialog.downgrade();
    done_button.connect_clicked(move |_| {
        done(Some(result(calendar_date(&calendar))));
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    dialog.present(Some(parent));
}

pub fn pick_time(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    initial: NaiveTime,
    done: impl Fn(NaiveTime) + 'static,
) {
    let (dialog, done_button, content) = dialog_shell(title, 300);
    let picker = TimePicker::new(initial);
    content.append(&picker.widget);
    let weak = dialog.downgrade();
    done_button.connect_clicked(move |_| {
        done(picker.time());
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    dialog.present(Some(parent));
}

const WEEKDAYS: [Weekday; 7] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
    Weekday::Sat,
    Weekday::Sun,
];

fn string_list(items: &[String]) -> gtk::StringList {
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    gtk::StringList::new(&refs)
}

/// The nth week of the month, and whether it is the last.
fn week_of_month(date: NaiveDate) -> (i8, bool) {
    let nth = ((date.day() - 1) / 7 + 1) as i8;
    let last = (date + Duration::days(7)).month() != date.month();
    (nth, last)
}

/// Edits a repeat rule. `None` stops repeating.
pub fn edit_repeat(
    parent: &impl IsA<gtk::Widget>,
    current: Option<&str>,
    from: RepeatFrom,
    anchor: NaiveDate,
    done: impl Fn(Option<(String, RepeatFrom)>) + 'static,
) {
    let (dialog, done_button, content) = dialog_shell(&gettext("Repeat"), 380);
    let base = current.and_then(Rule::parse);
    let rule = Rc::new(RefCell::new(base.clone().unwrap_or_else(|| {
        let mut rule = Rule::new(Freq::Weekly);
        rule.by_day = vec![(None, anchor.weekday())];
        rule
    })));
    let repeating = Rc::new(Cell::new(base.is_some()));
    let from = Rc::new(Cell::new(from));

    let summary = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["title-4"])
        .build();

    let freqs = [
        Freq::Minutely,
        Freq::Hourly,
        Freq::Daily,
        Freq::Weekly,
        Freq::Monthly,
        Freq::Yearly,
    ];
    let freq_names = vec![
        gettext("Does Not Repeat"),
        gettext("Minutes"),
        gettext("Hours"),
        gettext("Days"),
        gettext("Weeks"),
        gettext("Months"),
        gettext("Years"),
    ];
    let freq_row = adw::ComboRow::builder()
        .title(gettext("Repeat Every"))
        .model(&string_list(&freq_names))
        .build();
    let interval_row = adw::SpinRow::builder()
        .title(gettext("Interval"))
        .adjustment(&gtk::Adjustment::new(1.0, 1.0, 999.0, 1.0, 5.0, 0.0))
        .build();
    let main_group = adw::PreferencesGroup::new();
    main_group.add(&freq_row);
    main_group.add(&interval_row);

    let days_box = adw::WrapBox::builder()
        .child_spacing(6)
        .line_spacing(6)
        .halign(gtk::Align::Center)
        .build();
    let day_buttons: Vec<(Weekday, gtk::ToggleButton)> = WEEKDAYS
        .iter()
        .map(|day| {
            let button = gtk::ToggleButton::builder()
                .label(recurrence::weekday_short(*day))
                .css_classes(["day-toggle"])
                .build();
            days_box.append(&button);
            (*day, button)
        })
        .collect();
    let days_group = adw::PreferencesGroup::builder()
        .title(gettext("On"))
        .build();
    days_group.add(&days_box);

    let (nth, is_last) = week_of_month(anchor);
    let weekday = recurrence::weekday_name(anchor.weekday());
    let mut month_names = vec![gettext("On day {day}").replace("{day}", &anchor.day().to_string())];
    let mut month_choices: Vec<Option<i8>> = vec![None];
    if nth <= 4 {
        let ordinal = match nth {
            1 => gettext("first"),
            2 => gettext("second"),
            3 => gettext("third"),
            _ => gettext("fourth"),
        };
        month_names.push(
            gettext("On the {nth} {day}")
                .replace("{nth}", &ordinal)
                .replace("{day}", &weekday),
        );
        month_choices.push(Some(nth));
    }
    if is_last {
        month_names.push(gettext("On the last {day}").replace("{day}", &weekday));
        month_choices.push(Some(-1));
    }
    let month_row = adw::ComboRow::builder()
        .title(gettext("Monthly"))
        .model(&string_list(&month_names))
        .build();
    let month_group = adw::PreferencesGroup::new();
    month_group.add(&month_row);

    let ends_row = adw::ComboRow::builder()
        .title(gettext("Ends"))
        .model(&string_list(&[
            gettext("Never"),
            gettext("On a Date"),
            gettext("After a Count"),
        ]))
        .build();
    let until_date = Rc::new(Cell::new(anchor + Duration::days(30)));
    let until_row = adw::ActionRow::builder()
        .title(gettext("End Date"))
        .activatable(true)
        .build();
    let count_row = adw::SpinRow::builder()
        .title(gettext("Times"))
        .adjustment(&gtk::Adjustment::new(5.0, 1.0, 999.0, 1.0, 5.0, 0.0))
        .build();
    let from_row = adw::ComboRow::builder()
        .title(gettext("Repeat From"))
        .model(&string_list(&[
            gettext("Due Date"),
            gettext("Completion Date"),
        ]))
        .build();
    let ends_group = adw::PreferencesGroup::new();
    ends_group.add(&ends_row);
    ends_group.add(&until_row);
    ends_group.add(&count_row);
    ends_group.add(&from_row);

    {
        let current = rule.borrow();
        let freq_index = if repeating.get() {
            freqs
                .iter()
                .position(|freq| *freq == current.freq)
                .unwrap_or(2) as u32
                + 1
        } else {
            0
        };
        freq_row.set_selected(freq_index);
        interval_row.set_value(f64::from(current.interval));
        for (day, button) in &day_buttons {
            button.set_active(current.by_day.iter().any(|(_, d)| d == day));
        }
        let month_index = match current.by_day.as_slice() {
            [(Some(n), _)] => month_choices
                .iter()
                .position(|choice| *choice == Some(*n))
                .unwrap_or(0),
            _ => 0,
        };
        month_row.set_selected(month_index as u32);
        match current.until {
            Some(until) => {
                until_date.set(until.local_date());
                ends_row.set_selected(1);
            }
            None if current.count.is_some() => {
                count_row.set_value(f64::from(current.count.unwrap_or(1)));
                ends_row.set_selected(2);
            }
            None => ends_row.set_selected(0),
        }
        from_row.set_selected(u32::from(from.get() == RepeatFrom::Completion));
    }

    let update: Rc<dyn Fn()> = {
        let rule = rule.clone();
        let repeating = repeating.clone();
        let from = from.clone();
        let until_date = until_date.clone();
        let summary = summary.clone();
        let freq_row = freq_row.clone();
        let interval_row = interval_row.clone();
        let month_row = month_row.clone();
        let ends_row = ends_row.clone();
        let count_row = count_row.clone();
        let from_row = from_row.clone();
        let until_row = until_row.clone();
        let day_buttons = day_buttons.clone();
        let groups = [days_group.clone(), month_group.clone(), ends_group.clone()];
        Rc::new(move || {
            let selected = freq_row.selected() as usize;
            repeating.set(selected > 0);
            interval_row.set_visible(selected > 0);
            for group in &groups {
                group.set_visible(false);
            }
            if selected == 0 {
                summary.set_label(&gettext("Does not repeat"));
                return;
            }
            groups[2].set_visible(true);
            let mut rule = rule.borrow_mut();
            rule.freq = freqs[selected - 1];
            rule.interval = interval_row.value() as u32;
            match rule.freq {
                Freq::Weekly => {
                    groups[0].set_visible(true);
                    rule.by_day = day_buttons
                        .iter()
                        .filter(|(_, button)| button.is_active())
                        .map(|(day, _)| (None, *day))
                        .collect();
                    rule.by_month_day.clear();
                }
                Freq::Monthly => {
                    groups[1].set_visible(true);
                    rule.by_month_day.clear();
                    rule.by_day = match month_choices.get(month_row.selected() as usize) {
                        Some(Some(nth)) => vec![(Some(*nth), anchor.weekday())],
                        _ => Vec::new(),
                    };
                }
                _ => {
                    rule.by_day.clear();
                    rule.by_month_day.clear();
                }
            }
            match ends_row.selected() {
                1 => {
                    rule.until = Some(Until::Date(until_date.get()));
                    rule.count = None;
                }
                2 => {
                    rule.count = Some(count_row.value() as u32);
                    rule.until = None;
                }
                _ => {
                    rule.until = None;
                    rule.count = None;
                }
            }
            until_row.set_visible(ends_row.selected() == 1);
            until_row.set_subtitle(&dates::format_date(until_date.get()));
            count_row.set_visible(ends_row.selected() == 2);
            from.set(if from_row.selected() == 1 {
                RepeatFrom::Completion
            } else {
                RepeatFrom::DueDate
            });
            summary.set_label(&recurrence::summary(&rule.to_rrule(), from.get()));
        })
    };

    for row in [&freq_row, &month_row, &ends_row, &from_row] {
        let update = update.clone();
        row.connect_selected_notify(move |_| update());
    }
    for row in [&interval_row, &count_row] {
        let update = update.clone();
        row.connect_value_notify(move |_| update());
    }
    for (_, button) in &day_buttons {
        let update = update.clone();
        button.connect_toggled(move |_| update());
    }
    {
        let update = update.clone();
        let until_date = until_date.clone();
        until_row.connect_activated(move |row| {
            let update = update.clone();
            let until_date = until_date.clone();
            pick_date(
                row,
                &gettext("End Date"),
                Some(When::Date(until_date.get())),
                false,
                false,
                NaiveTime::MIN,
                move |when| {
                    if let Some(when) = when {
                        until_date.set(when.local_date());
                        update();
                    }
                },
            );
        });
    }
    update();

    content.append(&summary);
    content.append(&main_group);
    content.append(&days_group);
    content.append(&month_group);
    content.append(&ends_group);

    let weak = dialog.downgrade();
    done_button.connect_clicked(move |_| {
        if repeating.get() {
            let mut rule = rule.borrow().clone();
            if rule.freq == Freq::Weekly && rule.by_day.is_empty() {
                rule.by_day = vec![(None, anchor.weekday())];
            }
            done(Some((rule.to_rrule(), from.get())));
        } else {
            done(None);
        }
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    dialog.present(Some(parent));
}

fn offset_text(seconds: i64, before: &str, after: &str) -> String {
    let template = if seconds < 0 { before } else { after };
    template.replace("{}", &dates::format_duration(seconds))
}

pub fn alarm_label(alarm: &Alarm) -> String {
    let now = chrono::Utc::now();
    let text = match alarm.kind {
        AlarmKind::Start(0) => gettext("When started"),
        AlarmKind::Due(0) => gettext("When due"),
        AlarmKind::Start(offset) => offset_text(
            offset,
            &gettext("{} before start"),
            &gettext("{} after start"),
        ),
        AlarmKind::Due(offset) => {
            offset_text(offset, &gettext("{} before due"), &gettext("{} after due"))
        }
        AlarmKind::At(time) => {
            gettext("At {when}").replace("{when}", &dates::format_when(When::Time(time), now))
        }
        AlarmKind::Snooze(time) => gettext("Snoozed until {when}")
            .replace("{when}", &dates::format_when(When::Time(time), now)),
        AlarmKind::Random(period) => {
            gettext("Randomly, about every {}").replace("{}", &dates::format_duration(period))
        }
    };
    if alarm.repeat > 0 && alarm.interval > 0 {
        ngettext(
            "{text}, then every {interval} once more",
            "{text}, then every {interval} {count} more times",
            alarm.repeat,
        )
        .replace("{text}", &text)
        .replace("{interval}", &dates::format_duration(alarm.interval))
        .replace("{count}", &alarm.repeat.to_string())
    } else {
        text
    }
}

pub fn add_reminder(
    parent: &impl IsA<gtk::Widget>,
    has_start: bool,
    has_due: bool,
    default_time: NaiveTime,
    done: impl Fn(Alarm) + 'static,
) {
    let (dialog, done_button, content) = dialog_shell(&gettext("Add Reminder"), 380);
    done_button.set_visible(false);
    let done = Rc::new(done);
    let group = adw::PreferencesGroup::new();

    let finish = {
        let dialog = dialog.downgrade();
        let done = done.clone();
        move |alarm: Alarm| {
            done(alarm);
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        }
    };
    let finish = Rc::new(finish);

    let quick = [
        (gettext("When Started"), Alarm::when_started(), has_start),
        (gettext("When Due"), Alarm::when_due(), has_due),
        (gettext("When Overdue"), Alarm::when_overdue(), has_due),
    ];
    for (title, alarm, enabled) in quick {
        let row = adw::ActionRow::builder()
            .title(title)
            .activatable(true)
            .sensitive(enabled)
            .build();
        if !enabled {
            row.set_subtitle(&gettext("Set a date first"));
        }
        let finish = finish.clone();
        row.connect_activated(move |_| finish(alarm));
        group.add(&row);
    }

    let units = [MINUTE, HOUR, DAY, 7 * DAY];
    let unit_names = [
        gettext("Minutes"),
        gettext("Hours"),
        gettext("Days"),
        gettext("Weeks"),
    ];
    let offset_expander = |title: String, enabled: bool, make: Rc<dyn Fn(i64) -> Alarm>| {
        let expander = adw::ExpanderRow::builder()
            .title(title)
            .sensitive(enabled)
            .build();
        let amount = adw::SpinRow::builder()
            .title(gettext("Amount"))
            .adjustment(&gtk::Adjustment::new(1.0, 1.0, 999.0, 1.0, 5.0, 0.0))
            .build();
        let unit = adw::ComboRow::builder()
            .title(gettext("Unit"))
            .model(&string_list(&unit_names))
            .selected(1)
            .build();
        let add = adw::ButtonRow::builder()
            .title(gettext("Add"))
            .css_classes(["suggested-action"])
            .build();
        let finish = finish.clone();
        {
            let amount = amount.clone();
            let unit = unit.clone();
            add.connect_activated(move |_| {
                let seconds = amount.value() as i64 * units[unit.selected() as usize % units.len()];
                finish(make(seconds));
            });
        }
        expander.add_row(&amount);
        expander.add_row(&unit);
        expander.add_row(&add);
        expander
    };
    group.add(&offset_expander(
        gettext("Before Due"),
        has_due,
        Rc::new(|seconds| Alarm::new(AlarmKind::Due(-seconds))),
    ));
    group.add(&offset_expander(
        gettext("After Start"),
        has_start,
        Rc::new(|seconds| Alarm::new(AlarmKind::Start(seconds))),
    ));
    group.add(&offset_expander(
        gettext("Randomly"),
        true,
        Rc::new(|seconds| Alarm::new(AlarmKind::Random(seconds.max(HOUR)))),
    ));

    let at_row = adw::ActionRow::builder()
        .title(gettext("At a Date and Time"))
        .activatable(true)
        .build();
    {
        let finish = finish.clone();
        at_row.connect_activated(move |row| {
            let finish = finish.clone();
            let tomorrow = Local::now().date_naive() + Duration::days(1);
            pick_date(
                row,
                &gettext("Remind At"),
                Some(When::Time(local_instant(tomorrow.and_time(default_time)))),
                false,
                true,
                default_time,
                move |when| {
                    if let Some(when) = when {
                        finish(Alarm::new(AlarmKind::At(when.instant_at(default_time))));
                    }
                },
            );
        });
    }
    group.add(&at_row);

    content.append(&group);
    dialog.present(Some(parent));
}

pub fn edit_tags(
    parent: &impl IsA<gtk::Widget>,
    all: Vec<String>,
    selected: Vec<String>,
    done: impl Fn(Vec<String>) + 'static,
) {
    let (dialog, done_button, content) = dialog_shell(&gettext("Tags"), 360);
    let entry = adw::EntryRow::builder()
        .title(gettext("New tag"))
        .show_apply_button(true)
        .build();
    let new_group = adw::PreferencesGroup::new();
    new_group.add(&entry);
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let checks: Rc<RefCell<Vec<(String, gtk::CheckButton)>>> = Rc::default();

    let add_row = {
        let list = list.clone();
        let checks = checks.clone();
        move |name: &str, active: bool| {
            let check = gtk::CheckButton::builder()
                .active(active)
                .valign(gtk::Align::Center)
                .build();
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(name).as_str())
                .activatable_widget(&check)
                .build();
            row.add_prefix(&check);
            list.append(&row);
            checks.borrow_mut().push((name.to_owned(), check));
        }
    };
    for name in &all {
        let active = selected.iter().any(|tag| tag.eq_ignore_ascii_case(name));
        add_row(name, active);
    }
    {
        let checks = checks.clone();
        entry.connect_apply(move |entry| {
            let name = entry.text().trim().to_owned();
            if name.is_empty() {
                return;
            }
            let existing = checks
                .borrow()
                .iter()
                .find(|(tag, _)| tag.eq_ignore_ascii_case(&name))
                .map(|(_, check)| check.clone());
            match existing {
                Some(check) => check.set_active(true),
                None => add_row(&name, true),
            }
            entry.set_text("");
        });
    }
    content.append(&new_group);
    content.append(&list);

    let weak = dialog.downgrade();
    done_button.connect_clicked(move |_| {
        let chosen = checks
            .borrow()
            .iter()
            .filter(|(_, check)| check.is_active())
            .map(|(name, _)| name.clone())
            .collect();
        done(chosen);
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    dialog.present(Some(parent));
}

pub fn pick_list(
    parent: &impl IsA<gtk::Widget>,
    lists: &[tasku::model::TaskList],
    done: impl Fn(i64) + 'static,
) {
    let (dialog, done_button, content) = dialog_shell(&gettext("Move to List"), 340);
    done_button.set_visible(false);
    let group = adw::PreferencesGroup::new();
    let done = Rc::new(done);
    for list in lists {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&list.name).as_str())
            .activatable(true)
            .build();
        row.add_prefix(&super::color_dot(&list.color));
        let id = list.id;
        let done = done.clone();
        let weak = dialog.downgrade();
        row.connect_activated(move |_| {
            done(id);
            if let Some(dialog) = weak.upgrade() {
                dialog.close();
            }
        });
        group.add(&row);
    }
    content.append(&group);
    dialog.present(Some(parent));
}

/// A name and a color, for a list or a tag. `on_delete` adds a delete button.
pub fn edit_named(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    name: &str,
    color: Option<&str>,
    icon: &str,
    on_delete: Option<Box<dyn Fn()>>,
    done: impl Fn(String, String, String) + 'static,
) {
    let dialog = adw::AlertDialog::builder().heading(heading).build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    if on_delete.is_some() {
        dialog.add_response("delete", &gettext("_Delete"));
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    }
    dialog.add_response("save", &gettext("_Save"));
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");

    let entry = gtk::Entry::builder()
        .text(name)
        .activates_default(true)
        .placeholder_text(gettext("Name"))
        .build();
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .build();
    body.append(&entry);
    let choice = color.map(|color| {
        let (colors, choice) = color_choices(color);
        body.append(&colors);
        choice
    });
    let (icon_button, icon) = super::symbols::chooser(icon);
    body.append(&icon_button);
    dialog.set_extra_child(Some(&body));

    dialog.connect_response(None, move |_, response| match response {
        "save" => {
            let name = entry.text().trim().to_owned();
            if !name.is_empty() {
                let color = choice
                    .as_ref()
                    .map(|choice| choice.borrow().clone())
                    .unwrap_or_default();
                done(name, color, icon.borrow().clone());
            }
        }
        "delete" => {
            if let Some(delete) = &on_delete {
                delete();
            }
        }
        _ => {}
    });
    dialog.present(Some(parent));
}

pub(crate) fn color_choices(color: &str) -> (adw::WrapBox, Rc<RefCell<String>>) {
    let colors = adw::WrapBox::builder()
        .child_spacing(6)
        .line_spacing(6)
        .halign(gtk::Align::Center)
        .build();
    let choice = Rc::new(RefCell::new(color.to_owned()));
    let mut first: Option<gtk::ToggleButton> = None;
    for value in std::iter::once("").chain(COLORS.iter().copied()) {
        let button = gtk::ToggleButton::builder()
            .css_classes(["color-choice", "flat"])
            .tooltip_text(if value.is_empty() {
                gettext("No Color")
            } else {
                value.to_owned()
            })
            .child(&super::color_dot(value))
            .active(value.eq_ignore_ascii_case(color))
            .build();
        if let Some(first) = &first {
            button.set_group(Some(first));
        } else {
            first = Some(button.clone());
        }
        let choice = choice.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                choice.replace(value.to_owned());
            }
        });
        colors.append(&button);
    }
    (colors, choice)
}

pub fn edit_discreet_title(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    hint: &str,
    done: impl Fn(String) + 'static,
) {
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Discreet Title"))
        .body(hint)
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("save", &gettext("_Save"));
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");
    let entry = gtk::Entry::builder()
        .text(title)
        .activates_default(true)
        .build();
    dialog.set_extra_child(Some(&entry));
    dialog.connect_response(Some("save"), move |_, _| {
        done(
            entry
                .text()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        );
    });
    dialog.present(Some(parent));
}

pub fn confirm(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    body: &str,
    action: &str,
    done: impl Fn() + 'static,
) {
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("confirm", action);
    dialog.set_response_appearance("confirm", adw::ResponseAppearance::Destructive);
    dialog.set_close_response("cancel");
    dialog.connect_response(Some("confirm"), move |_, _| done());
    dialog.present(Some(parent));
}
