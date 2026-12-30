//! Tasks as VTODOs, mapped the way the Android app maps them.

use std::str::FromStr;

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};

use crate::ical::{self, Component, Property};
use crate::model::{Alarm, AlarmKind, Priority, Task, When, local_instant};

const PRODID: &str = "-//Tasku//Tasku//EN";
const SORT_ORDER: &str = "X-APPLE-SORT-ORDER";
const DISCREET_TITLE: &str = "X-TASKU-DISCREET-TITLE";
const HIDE_SUBTASKS: &str = "X-OC-HIDESUBTASKS";
const LAST_ACK: &str = "X-MOZ-LASTACK";
const SNOOZE_TIME: &str = "X-MOZ-SNOOZE-TIME";

/// The synced fields of a task.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Fields {
    pub uid: String,
    pub title: String,
    pub discreet_title: String,
    pub notes: String,
    pub priority: Priority,
    pub due: Option<When>,
    pub start: Option<When>,
    pub recurrence: Option<String>,
    pub completed: Option<DateTime<Utc>>,
    pub created: Option<DateTime<Utc>>,
    pub modified: Option<DateTime<Utc>>,
    pub tags: Vec<String>,
    pub parent_uid: Option<String>,
    pub order: Option<i64>,
    pub collapsed: bool,
    pub alarms: Vec<Alarm>,
    /// Latitude and longitude.
    pub geo: Option<(f64, f64)>,
    pub dismissed: Option<DateTime<Utc>>,
    pub snooze: Option<DateTime<Utc>>,
}

impl Fields {
    pub fn from_task(
        task: &Task,
        tags: &[String],
        alarms: &[Alarm],
        parent_uid: Option<String>,
    ) -> Self {
        Self {
            uid: task.uid.clone(),
            title: task.title.clone(),
            discreet_title: task.discreet_title.clone(),
            notes: task.notes.clone(),
            priority: task.priority,
            due: task.due,
            start: task.start,
            recurrence: task.recurrence.clone().filter(|r| !r.trim().is_empty()),
            completed: task.completed,
            created: Some(task.created),
            modified: Some(task.modified),
            tags: tags.to_vec(),
            parent_uid,
            order: Some(task.sort_order),
            collapsed: task.collapsed,
            alarms: alarms.iter().copied().filter(syncs).collect(),
            geo: None,
            dismissed: None,
            snooze: snooze_of(alarms),
        }
    }
}

fn parse_geo(value: &str) -> Option<(f64, f64)> {
    let (latitude, longitude) = value.split_once(';').or_else(|| value.split_once(','))?;
    let latitude: f64 = latitude.trim().parse().ok()?;
    let longitude: f64 = longitude.trim().parse().ok()?;
    ((-90.0..=90.0).contains(&latitude) && (-180.0..=180.0).contains(&longitude))
        .then_some((latitude, longitude))
}

fn format_geo((latitude, longitude): (f64, f64)) -> String {
    format!("{latitude:.6};{longitude:.6}")
}

pub fn snooze_of(alarms: &[Alarm]) -> Option<DateTime<Utc>> {
    alarms
        .iter()
        .filter_map(|alarm| match alarm.kind {
            AlarmKind::Snooze(time) => Some(time),
            _ => None,
        })
        .max()
}

/// Whether it is sent as a `VALARM`. A snooze has its own property, and random
/// reminders stay on the device.
pub fn syncs(alarm: &Alarm) -> bool {
    !matches!(alarm.kind, AlarmKind::Random(_) | AlarmKind::Snooze(_))
}

fn parse_utc(value: &str) -> Option<DateTime<Utc>> {
    let naive = NaiveDateTime::parse_from_str(value.trim_end_matches('Z'), "%Y%m%dT%H%M%S").ok()?;
    Some(naive.and_utc())
}

fn format_utc(time: DateTime<Utc>) -> String {
    time.format("%Y%m%dT%H%M%SZ").to_string()
}

fn parse_when(prop: &Property) -> Option<When> {
    let value = prop.value.trim();
    if prop
        .param("VALUE")
        .is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
        || value.len() == 8
    {
        return NaiveDate::parse_from_str(&value[..8.min(value.len())], "%Y%m%d")
            .ok()
            .map(When::Date);
    }
    if value.ends_with('Z') {
        return parse_utc(value).map(When::Time);
    }
    let naive = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S").ok()?;
    if let Some(time) = prop
        .param("TZID")
        .and_then(|tz| chrono_tz::Tz::from_str(tz.trim_start_matches('/')).ok())
        .and_then(|tz| tz.from_local_datetime(&naive).earliest())
    {
        return Some(When::Time(time.with_timezone(&Utc)));
    }
    Some(When::Time(local_instant(naive)))
}

fn when_prop(name: &str, when: When, all_day: bool) -> Property {
    match when {
        When::Date(date) if all_day => {
            Property::new(name, date.format("%Y%m%d").to_string()).with_param("VALUE", "DATE")
        }
        When::Date(date) => Property::new(
            name,
            format_utc(local_instant(date.and_time(NaiveTime::MIN))),
        ),
        When::Time(time) => Property::new(name, format_utc(time)),
    }
}

/// `-PT15M`, `P1D` and the like, in seconds.
pub fn parse_duration(value: &str) -> Option<i64> {
    let value = value.trim();
    let (sign, rest) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value.trim_start_matches('+')),
    };
    let rest = rest.strip_prefix('P')?;
    let mut total = 0i64;
    let mut number = String::new();
    let mut in_time = false;
    for ch in rest.chars() {
        match ch {
            '0'..='9' => number.push(ch),
            'T' => in_time = true,
            unit => {
                let n: i64 = number.parse().ok()?;
                number.clear();
                total += n * match (unit, in_time) {
                    ('W', false) => 7 * 86_400,
                    ('D', false) => 86_400,
                    ('H', true) => 3_600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
            }
        }
    }
    number.is_empty().then_some(sign * total)
}

pub fn format_duration(seconds: i64) -> String {
    let sign = if seconds < 0 { "-" } else { "" };
    let mut rest = seconds.abs();
    let days = rest / 86_400;
    rest %= 86_400;
    let mut text = format!("{sign}P");
    if days > 0 {
        text.push_str(&format!("{days}D"));
    }
    if rest > 0 || days == 0 {
        text.push('T');
        let (h, m, s) = (rest / 3_600, rest % 3_600 / 60, rest % 60);
        if h > 0 {
            text.push_str(&format!("{h}H"));
        }
        if m > 0 {
            text.push_str(&format!("{m}M"));
        }
        if s > 0 || (h == 0 && m == 0) {
            text.push_str(&format!("{s}S"));
        }
    }
    text
}

fn read_alarm(component: &Component) -> Option<Alarm> {
    let action = component.prop("ACTION")?.value.to_ascii_uppercase();
    if action != "DISPLAY" && action != "AUDIO" {
        return None;
    }
    let trigger = component.prop("TRIGGER")?;
    let absolute = trigger
        .param("VALUE")
        .is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME"))
        || !trigger
            .value
            .trim_start_matches(['-', '+'])
            .starts_with('P');
    let kind = if absolute {
        AlarmKind::At(parse_utc(&trigger.value)?)
    } else {
        let offset = parse_duration(&trigger.value)?;
        if trigger
            .param("RELATED")
            .is_some_and(|r| r.eq_ignore_ascii_case("END"))
        {
            AlarmKind::Due(offset)
        } else {
            AlarmKind::Start(offset)
        }
    };
    let repeat = component
        .prop("REPEAT")
        .and_then(|p| p.value.trim().parse().ok())
        .unwrap_or(0);
    let interval = component
        .prop("DURATION")
        .and_then(|p| parse_duration(&p.value))
        .unwrap_or(0);
    Some(Alarm {
        id: 0,
        kind,
        repeat: if interval > 0 { repeat } else { 0 },
        interval: if repeat > 0 { interval } else { 0 },
    })
}

fn write_alarm(alarm: &Alarm) -> Option<Component> {
    let trigger = match alarm.kind {
        AlarmKind::At(time) => {
            Property::new("TRIGGER", format_utc(time)).with_param("VALUE", "DATE-TIME")
        }
        AlarmKind::Start(offset) => {
            Property::new("TRIGGER", format_duration(offset)).with_param("RELATED", "START")
        }
        AlarmKind::Due(offset) => {
            Property::new("TRIGGER", format_duration(offset)).with_param("RELATED", "END")
        }
        AlarmKind::Random(_) | AlarmKind::Snooze(_) => return None,
    };
    let mut component = Component::new("VALARM");
    component.props.push(Property::new("ACTION", "DISPLAY"));
    component
        .props
        .push(Property::new("DESCRIPTION", "Reminder"));
    component.props.push(trigger);
    if alarm.repeat > 0 && alarm.interval > 0 {
        component
            .props
            .push(Property::new("REPEAT", alarm.repeat.to_string()));
        component
            .props
            .push(Property::new("DURATION", format_duration(alarm.interval)));
    }
    Some(component)
}

fn is_parent_relation(prop: &Property) -> bool {
    prop.param("RELTYPE")
        .is_none_or(|t| t.eq_ignore_ascii_case("PARENT"))
}

/// The main VTODO: the one that is not an override of a recurrence.
fn main_todo(calendar: &Component) -> Option<&Component> {
    let mut todos = calendar.children.iter().filter(|c| c.name == "VTODO");
    let first = todos.clone().next();
    todos.find(|c| c.prop("RECURRENCE-ID").is_none()).or(first)
}

fn main_todo_mut(calendar: &mut Component) -> Option<&mut Component> {
    let index = calendar
        .children
        .iter()
        .position(|c| c.name == "VTODO" && c.prop("RECURRENCE-ID").is_none())
        .or_else(|| calendar.children.iter().position(|c| c.name == "VTODO"))?;
    calendar.children.get_mut(index)
}

pub fn priority_from_ical(value: i64) -> Priority {
    match value {
        1..=4 => Priority::High,
        5 => Priority::Medium,
        6..=9 => Priority::Low,
        _ => Priority::None,
    }
}

fn priority_to_ical(priority: Priority, previous: i64) -> i64 {
    match priority {
        Priority::None => 0,
        Priority::Medium => 5,
        Priority::High if (1..=4).contains(&previous) => previous,
        Priority::High => 1,
        Priority::Low if (6..=9).contains(&previous) => previous,
        Priority::Low => 9,
    }
}

/// Reads the task from a calendar object.
pub fn read(text: &str) -> Option<Fields> {
    let calendar = ical::parse(text)?;
    let todo = main_todo(&calendar)?;
    let completed_status = todo
        .prop("STATUS")
        .is_some_and(|p| p.value.eq_ignore_ascii_case("COMPLETED"));
    let modified = todo.prop("LAST-MODIFIED").and_then(|p| parse_utc(&p.value));
    let completed = todo
        .prop("COMPLETED")
        .and_then(|p| parse_utc(&p.value))
        .or_else(|| completed_status.then(|| modified.unwrap_or_else(Utc::now)));
    let mut tags = Vec::new();
    for prop in todo.props_named("CATEGORIES") {
        for tag in ical::split_list(&prop.value) {
            if !tags.iter().any(|t: &String| t.eq_ignore_ascii_case(&tag)) {
                tags.push(tag);
            }
        }
    }
    Some(Fields {
        uid: todo
            .prop("UID")
            .map(|p| p.value.trim().to_owned())
            .unwrap_or_default(),
        title: todo.prop("SUMMARY").map(Property::text).unwrap_or_default(),
        discreet_title: todo
            .prop(DISCREET_TITLE)
            .map(Property::text)
            .unwrap_or_default(),
        notes: todo
            .prop("DESCRIPTION")
            .map(Property::text)
            .unwrap_or_default(),
        priority: priority_from_ical(
            todo.prop("PRIORITY")
                .and_then(|p| p.value.trim().parse().ok())
                .unwrap_or(0),
        ),
        due: todo.prop("DUE").and_then(parse_when),
        start: todo.prop("DTSTART").and_then(parse_when),
        recurrence: todo
            .prop("RRULE")
            .map(|p| p.value.trim().to_owned())
            .filter(|r| !r.is_empty()),
        completed,
        created: todo.prop("CREATED").and_then(|p| parse_utc(&p.value)),
        modified,
        tags,
        parent_uid: todo
            .props_named("RELATED-TO")
            .find(|p| is_parent_relation(p))
            .map(|p| p.value.trim().to_owned())
            .filter(|uid| !uid.is_empty()),
        order: todo
            .prop(SORT_ORDER)
            .and_then(|p| p.value.trim().parse().ok()),
        collapsed: todo
            .prop(HIDE_SUBTASKS)
            .is_some_and(|p| p.value.trim() == "1"),
        alarms: todo.children.iter().filter_map(read_alarm).collect(),
        geo: todo.prop("GEO").and_then(|p| parse_geo(&p.value)),
        dismissed: todo.prop(LAST_ACK).and_then(|p| parse_utc(p.value.trim())),
        snooze: todo
            .prop(SNOOZE_TIME)
            .and_then(|p| parse_utc(p.value.trim())),
    })
}

/// The `LOCATION` text, which names a place made from `GEO`.
pub fn location(text: &str) -> Option<String> {
    let calendar = ical::parse(text)?;
    main_todo(&calendar)?
        .prop("LOCATION")
        .map(Property::text)
        .filter(|location| !location.trim().is_empty())
}

/// Writes `fields` over `base`, the last copy from the server, so properties
/// Tasku doesn't know survive.
pub fn write(base: Option<&str>, fields: &Fields, now: DateTime<Utc>) -> String {
    let mut calendar = base
        .and_then(ical::parse)
        .filter(|c| c.name == "VCALENDAR" && main_todo(c).is_some())
        .unwrap_or_else(|| {
            let mut calendar = Component::new("VCALENDAR");
            calendar.props.push(Property::new("VERSION", "2.0"));
            calendar.props.push(Property::new("PRODID", PRODID));
            calendar.children.push(Component::new("VTODO"));
            calendar
        });
    calendar.set("PRODID", Some(Property::new("PRODID", PRODID)));
    let todo = main_todo_mut(&mut calendar).expect("a VTODO");

    let previous_priority = todo
        .prop("PRIORITY")
        .and_then(|p| p.value.trim().parse().ok())
        .unwrap_or(0);
    let previous_status = todo.prop("STATUS").map(|p| p.value.to_ascii_uppercase());

    todo.set("UID", Some(Property::new("UID", fields.uid.clone())));
    todo.set("DTSTAMP", Some(Property::new("DTSTAMP", format_utc(now))));
    if let Some(created) = fields.created {
        todo.set(
            "CREATED",
            Some(Property::new("CREATED", format_utc(created))),
        );
    }
    if let Some(modified) = fields.modified {
        todo.set(
            "LAST-MODIFIED",
            Some(Property::new("LAST-MODIFIED", format_utc(modified))),
        );
    }
    todo.set_text("SUMMARY", Some(&fields.title));
    todo.set_text(
        DISCREET_TITLE,
        Some(fields.discreet_title.as_str()).filter(|title| !title.is_empty()),
    );
    todo.set_text(
        "DESCRIPTION",
        Some(&fields.notes)
            .filter(|n| !n.is_empty())
            .map(|n| n.as_str()),
    );
    let priority = priority_to_ical(fields.priority, previous_priority);
    todo.set(
        "PRIORITY",
        (priority > 0).then(|| Property::new("PRIORITY", priority.to_string())),
    );

    let all_day =
        !fields.due.is_some_and(|d| d.has_time()) && !fields.start.is_some_and(|s| s.has_time());
    let start = match (fields.start, fields.due) {
        (Some(start), Some(due))
            if start.sort_instant() > due.sort_instant()
                && start.local_date() >= due.local_date() =>
        {
            Some(due)
        }
        (start, _) => start,
    };
    todo.set("DUE", fields.due.map(|due| when_prop("DUE", due, all_day)));
    todo.set(
        "DTSTART",
        start.map(|start| when_prop("DTSTART", start, all_day)),
    );
    todo.set(
        "RRULE",
        fields
            .recurrence
            .as_ref()
            .map(|rule| Property::new("RRULE", rule.clone())),
    );

    match fields.completed {
        Some(completed) => {
            todo.set("STATUS", Some(Property::new("STATUS", "COMPLETED")));
            todo.set(
                "COMPLETED",
                Some(Property::new("COMPLETED", format_utc(completed))),
            );
            todo.set(
                "PERCENT-COMPLETE",
                Some(Property::new("PERCENT-COMPLETE", "100")),
            );
        }
        None => {
            todo.remove("COMPLETED");
            if previous_status.as_deref() == Some("COMPLETED") {
                todo.remove("PERCENT-COMPLETE");
                todo.set("STATUS", Some(Property::new("STATUS", "NEEDS-ACTION")));
            }
        }
    }

    todo.remove("CATEGORIES");
    if !fields.tags.is_empty() {
        let value: Vec<String> = fields.tags.iter().map(|tag| ical::escape(tag)).collect();
        todo.props
            .push(Property::new("CATEGORIES", value.join(",")));
    }

    todo.props
        .retain(|p| !(p.name == "RELATED-TO" && is_parent_relation(p)));
    if let Some(parent) = &fields.parent_uid {
        todo.props
            .push(Property::new("RELATED-TO", parent.clone()).with_param("RELTYPE", "PARENT"));
    }
    todo.set(
        SORT_ORDER,
        fields
            .order
            .map(|order| Property::new(SORT_ORDER, order.to_string())),
    );
    todo.set(
        HIDE_SUBTASKS,
        fields.collapsed.then(|| Property::new(HIDE_SUBTASKS, "1")),
    );

    todo.set(
        "GEO",
        fields.geo.map(|geo| Property::new("GEO", format_geo(geo))),
    );

    let previous_ack = todo.prop(LAST_ACK).and_then(|p| parse_utc(p.value.trim()));
    if let Some(dismissed) = fields.dismissed.max(previous_ack) {
        todo.set(
            LAST_ACK,
            Some(Property::new(LAST_ACK, format_utc(dismissed))),
        );
    }
    todo.set(
        SNOOZE_TIME,
        fields
            .snooze
            .filter(|snooze| *snooze > now)
            .map(|snooze| Property::new(SNOOZE_TIME, format_utc(snooze))),
    );

    todo.children
        .retain(|c| c.name != "VALARM" || read_alarm(c).is_none());
    todo.children
        .extend(fields.alarms.iter().filter_map(write_alarm));

    calendar.to_ics()
}

/// For each field, the remote value unless only the device changed it since
/// `base`, as the Android app merges.
pub fn merge(base: &Fields, local: &Fields, remote: &Fields) -> Fields {
    fn pick<T: Clone + PartialEq>(base: &T, local: &T, remote: &T) -> T {
        if local == base {
            remote.clone()
        } else {
            local.clone()
        }
    }
    let tags = {
        let lower =
            |tags: &[String]| -> Vec<String> { tags.iter().map(|t| t.to_lowercase()).collect() };
        let (base_set, local_set) = (lower(&base.tags), lower(&local.tags));
        let mut merged: Vec<String> = remote
            .tags
            .iter()
            .filter(|tag| {
                let key = tag.to_lowercase();
                !(base_set.contains(&key) && !local_set.contains(&key))
            })
            .cloned()
            .collect();
        for tag in &local.tags {
            let key = tag.to_lowercase();
            if !base_set.contains(&key) && !merged.iter().any(|t| t.to_lowercase() == key) {
                merged.push(tag.clone());
            }
        }
        merged
    };
    Fields {
        uid: remote.uid.clone(),
        title: pick(&base.title, &local.title, &remote.title),
        discreet_title: pick(
            &base.discreet_title,
            &local.discreet_title,
            &remote.discreet_title,
        ),
        notes: pick(&base.notes, &local.notes, &remote.notes),
        priority: pick(&base.priority, &local.priority, &remote.priority),
        due: pick(&base.due, &local.due, &remote.due),
        start: pick(&base.start, &local.start, &remote.start),
        recurrence: pick(&base.recurrence, &local.recurrence, &remote.recurrence),
        completed: pick(&base.completed, &local.completed, &remote.completed),
        created: remote.created.or(local.created),
        modified: local.modified.max(remote.modified),
        tags,
        parent_uid: pick(&base.parent_uid, &local.parent_uid, &remote.parent_uid),
        order: pick(&base.order, &local.order, &remote.order),
        collapsed: pick(&base.collapsed, &local.collapsed, &remote.collapsed),
        alarms: pick(&base.alarms, &local.alarms, &remote.alarms),
        geo: pick(&base.geo, &local.geo, &remote.geo),
        dismissed: local.dismissed.max(remote.dismissed),
        snooze: merge_snooze(base.snooze, local.snooze, remote.snooze),
    }
}

/// The later of the snoozes that neither side has cleared since `base`. One
/// that already fired here is missing locally, so it doesn't come back.
pub fn merge_snooze(
    base: Option<DateTime<Utc>>,
    local: Option<DateTime<Utc>>,
    remote: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    let cleared = |time: &DateTime<Utc>| base == Some(*time) && local != remote;
    [local, remote]
        .into_iter()
        .flatten()
        .filter(|time| !cleared(time))
        .max()
}

/// Whether `local` differs from the server copy `base` in nothing but
/// dismissing or snoozing.
pub fn only_reminders_handled(base: &str, local: &Fields) -> bool {
    let plain = |mut fields: Fields| {
        fields.dismissed = None;
        fields.snooze = None;
        fields.created = None;
        fields.modified = None;
        fields
    };
    read(base).is_some_and(|server| plain(server) == plain(normalize(Some(base), local)))
}

/// Local fields as they would read back from the server, so comparing with a
/// server copy is not thrown off by how values are written.
pub fn normalize(base: Option<&str>, fields: &Fields) -> Fields {
    let mut read_back = read(&write(base, fields, Utc::now())).unwrap_or_else(|| fields.clone());
    read_back.modified = fields.modified;
    read_back
}

/// The start of the second a time falls in, as iCalendar stores it.
pub fn whole_seconds(time: DateTime<Utc>) -> DateTime<Utc> {
    time - Duration::nanoseconds(i64::from(time.timestamp_subsec_nanos()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DAY, HOUR, MINUTE};

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn sample() -> Fields {
        Fields {
            uid: "u1".into(),
            title: "Buy milk, eggs; bread".into(),
            discreet_title: "Errands; shop".into(),
            notes: "Two lines\nhere".into(),
            priority: Priority::High,
            due: Some(When::Date(date(2026, 12, 20))),
            start: Some(When::Date(date(2026, 12, 18))),
            recurrence: Some("FREQ=WEEKLY;BYDAY=MO".into()),
            completed: None,
            created: Some(Utc.with_ymd_and_hms(2026, 12, 1, 8, 0, 0).unwrap()),
            modified: Some(Utc.with_ymd_and_hms(2026, 12, 2, 8, 0, 0).unwrap()),
            tags: vec!["home".into(), "a,b".into()],
            parent_uid: Some("p1".into()),
            order: Some(3),
            collapsed: true,
            alarms: vec![
                Alarm::when_due(),
                Alarm::new(AlarmKind::Start(-15 * MINUTE)),
                Alarm::when_overdue(),
                Alarm::new(AlarmKind::At(
                    Utc.with_ymd_and_hms(2026, 12, 19, 9, 0, 0).unwrap(),
                )),
            ],
            geo: Some((36.372854, -94.208817)),
            dismissed: None,
            snooze: None,
        }
    }

    #[test]
    fn snooze_and_dismissal_round_trip() {
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 9, 0, 0).unwrap();
        let mut fields = sample();
        fields.dismissed = Some(now);
        fields.snooze = Some(now + Duration::hours(1));
        let text = write(None, &fields, now);
        assert!(text.contains("X-MOZ-LASTACK:20261220T090000Z"));
        assert!(text.contains("X-MOZ-SNOOZE-TIME:20261220T100000Z"));
        assert_eq!(read(&text), Some(fields.clone()));

        // An older dismissal doesn't replace a newer one, and a snooze that
        // has passed isn't sent.
        fields.dismissed = Some(now - Duration::hours(1));
        let again = write(Some(&text), &fields, now + Duration::hours(2));
        assert!(again.contains("X-MOZ-LASTACK:20261220T090000Z"));
        assert!(!again.contains("X-MOZ-SNOOZE-TIME"));
    }

    #[test]
    fn snoozes_merge_like_other_reminders() {
        let at = |hour| Some(Utc.with_ymd_and_hms(2026, 12, 20, hour, 0, 0).unwrap());
        assert_eq!(merge_snooze(None, None, at(9)), at(9));
        assert_eq!(merge_snooze(None, at(9), None), at(9));
        assert_eq!(merge_snooze(at(9), at(9), at(9)), at(9));
        assert_eq!(merge_snooze(at(9), None, at(9)), None);
        assert_eq!(merge_snooze(at(9), at(9), None), None);
        assert_eq!(merge_snooze(at(9), at(9), at(11)), at(11));
        assert_eq!(merge_snooze(at(9), at(10), at(11)), at(11));
        assert_eq!(merge_snooze(at(9), None, at(11)), at(11));
    }

    #[test]
    fn handling_a_reminder_is_not_an_edit() {
        let now = Utc::now();
        let base = write(None, &sample(), now);
        let mut local = sample();
        local.dismissed = Some(now);
        local.snooze = Some(now + Duration::hours(1));
        assert!(only_reminders_handled(&base, &local));
        local.title = "Buy oat milk".into();
        assert!(!only_reminders_handled(&base, &local));
    }

    #[test]
    fn geo_reads_both_separators() {
        assert_eq!(parse_geo("36.37;-94.2"), Some((36.37, -94.2)));
        assert_eq!(parse_geo("36.37,-94.2"), Some((36.37, -94.2)));
        assert_eq!(parse_geo("136.37;-94.2"), None);
        let text = write(None, &sample(), Utc::now());
        assert!(text.contains("GEO:36.372854;-94.208817"));
        let mut cleared = sample();
        cleared.geo = None;
        assert!(!write(Some(&text), &cleared, Utc::now()).contains("GEO:"));
    }

    #[test]
    fn round_trip() {
        let fields = sample();
        let text = write(None, &fields, Utc::now());
        assert!(text.contains("DUE;VALUE=DATE:20261220"));
        assert!(text.contains("TRIGGER;RELATED=END:PT0S"));
        assert!(text.contains("TRIGGER;RELATED=END:P1D"));
        assert_eq!(read(&text).unwrap(), fields);
    }

    #[test]
    fn unknown_properties_survive_an_edit() {
        let base = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VTODO\r\nUID:u1\r\nSUMMARY:Old\r\nX-OTHER-APP:keep me\r\nPRIORITY:3\r\nRELATED-TO;RELTYPE=SIBLING:s1\r\nBEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        let mut fields = read(base).unwrap();
        assert_eq!(fields.priority, Priority::High);
        fields.title = "New".into();
        let text = write(Some(base), &fields, Utc::now());
        assert!(text.contains("X-OTHER-APP:keep me"));
        assert!(text.contains("PRIORITY:3"));
        assert!(text.contains("RELATED-TO;RELTYPE=SIBLING:s1"));
        assert!(text.contains("ACTION:EMAIL"));
        assert!(text.contains("SUMMARY:New"));
    }

    #[test]
    fn reads_other_clients() {
        let text = "BEGIN:VCALENDAR\nBEGIN:VTODO\nUID:x\nSUMMARY:Call\nDUE;TZID=America/Chicago:20261216T090000\nSTATUS:COMPLETED\nLAST-MODIFIED:20261216T160000Z\nCATEGORIES:a\nCATEGORIES:b,A\nRELATED-TO:parent\nPRIORITY:7\nEND:VTODO\nEND:VCALENDAR\n";
        let fields = read(text).unwrap();
        assert_eq!(
            fields.due,
            Some(When::Time(
                Utc.with_ymd_and_hms(2026, 12, 16, 15, 0, 0).unwrap()
            ))
        );
        assert_eq!(
            fields.completed,
            Some(Utc.with_ymd_and_hms(2026, 12, 16, 16, 0, 0).unwrap())
        );
        assert_eq!(fields.tags, vec!["a", "b"]);
        assert_eq!(fields.parent_uid.as_deref(), Some("parent"));
        assert_eq!(fields.priority, Priority::Low);
    }

    #[test]
    fn reopening_clears_completion() {
        let mut fields = sample();
        fields.completed = Some(Utc.with_ymd_and_hms(2026, 12, 3, 8, 0, 0).unwrap());
        let done = write(None, &fields, Utc::now());
        assert!(done.contains("STATUS:COMPLETED"));
        fields.completed = None;
        let open = write(Some(&done), &fields, Utc::now());
        assert!(!open.contains("COMPLETED:"));
        assert!(open.contains("STATUS:NEEDS-ACTION"));
        assert!(!open.contains("PERCENT-COMPLETE"));
    }

    #[test]
    fn mixed_date_kinds_become_date_times() {
        let mut fields = sample();
        fields.due = Some(When::Time(
            Utc.with_ymd_and_hms(2026, 12, 20, 15, 0, 0).unwrap(),
        ));
        let text = write(None, &fields, Utc::now());
        assert!(text.contains("DUE:20261220T150000Z"));
        assert!(!text.contains("DTSTART;VALUE=DATE"));
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("-PT15M"), Some(-15 * MINUTE));
        assert_eq!(parse_duration("P1DT2H"), Some(DAY + 2 * HOUR));
        assert_eq!(parse_duration("P1W"), Some(7 * DAY));
        assert_eq!(parse_duration("junk"), None);
        for seconds in [0, -15 * MINUTE, DAY, DAY + 90 * MINUTE + 5] {
            assert_eq!(parse_duration(&format_duration(seconds)), Some(seconds));
        }
    }

    #[test]
    fn merge_keeps_both_sides_changes() {
        let base = sample();
        let mut local = base.clone();
        local.title = "Local title".into();
        local.tags = vec!["home".into(), "new-local".into()];
        let mut remote = base.clone();
        remote.notes = "Remote notes".into();
        remote.tags = vec!["a,b".into(), "new-remote".into()];
        let merged = merge(&base, &local, &remote);
        assert_eq!(merged.title, "Local title");
        assert_eq!(merged.notes, "Remote notes");
        assert_eq!(merged.tags, vec!["new-remote", "new-local"]);
    }
}
