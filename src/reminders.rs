use std::collections::HashMap;

use chrono::{DateTime, Duration, Local, NaiveTime, Timelike, Utc};

use crate::model::{Alarm, AlarmKind, Task, local_instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReminderSettings {
    /// Where a date without a time reminds.
    pub default_time: NaiveTime,
    pub quiet_hours: Option<(NaiveTime, NaiveTime)>,
}

impl Default for ReminderSettings {
    fn default() -> Self {
        Self {
            default_time: NaiveTime::from_hms_opt(18, 0, 0).unwrap(),
            quiet_hours: None,
        }
    }
}

/// Stable per task and baseline so a random reminder keeps its time across
/// restarts.
fn spread(task_id: i64, baseline: i64) -> f64 {
    let mut x = (task_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (baseline as u64);
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

fn base_trigger(task: &Task, alarm: &Alarm, settings: &ReminderSettings) -> Option<DateTime<Utc>> {
    let anchored = |when: Option<crate::model::When>, offset: i64| {
        when.map(|when| when.instant_at(settings.default_time) + Duration::seconds(offset))
    };
    match alarm.kind {
        AlarmKind::At(time) | AlarmKind::Snooze(time) => Some(time),
        AlarmKind::Start(offset) => anchored(task.start, offset),
        AlarmKind::Due(offset) => anchored(task.due, offset),
        AlarmKind::Random(period) if period > 0 => {
            let baseline = task.reminder_last.unwrap_or(if task.is_recurring() {
                task.modified
            } else {
                task.created
            });
            let multiplier = 0.85 + 0.3 * spread(task.id, baseline.timestamp());
            let next = baseline + Duration::seconds((period as f64 * multiplier) as i64);
            let start = task.start.map(|start| start.instant_at(NaiveTime::MIN));
            Some(start.map_or(next, |start| next.max(start)))
        }
        AlarmKind::Random(_) => None,
    }
}

pub fn trigger(task: &Task, alarm: &Alarm, settings: &ReminderSettings) -> Option<DateTime<Utc>> {
    let trigger = base_trigger(task, alarm, settings)?;
    let last = task.reminder_last;
    if last.is_none_or(|last| trigger > last) || matches!(alarm.kind, AlarmKind::Snooze(_)) {
        return Some(trigger);
    }
    let last = last?;
    if alarm.repeat > 0 && alarm.interval > 0 {
        let past = (last - trigger).num_seconds() / alarm.interval;
        let next = trigger + Duration::seconds((past + 1) * alarm.interval);
        if past < i64::from(alarm.repeat) && next > last {
            return Some(next);
        }
    }
    None
}

fn minutes(time: NaiveTime) -> u32 {
    time.hour() * 60 + time.minute()
}

pub fn in_quiet_hours(time: DateTime<Utc>, settings: &ReminderSettings) -> bool {
    adjust_for_quiet_hours(time, settings) != time
}

pub fn adjust_for_quiet_hours(time: DateTime<Utc>, settings: &ReminderSettings) -> DateTime<Utc> {
    let Some((start, end)) = settings.quiet_hours else {
        return time;
    };
    let local = time.with_timezone(&Local);
    let now = minutes(local.time());
    let end_on = |date: chrono::NaiveDate| local_instant(date.and_time(end));
    let date = local.date_naive();
    if minutes(start) > minutes(end) {
        if now < minutes(end) {
            return end_on(date);
        }
        if now >= minutes(start) {
            return end_on(date + Duration::days(1));
        }
    } else if now >= minutes(start) && now < minutes(end) {
        return end_on(date);
    }
    time
}

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub fire: Vec<i64>,
    pub next: Option<DateTime<Utc>>,
    /// Tasks with a reminder still to come, and when.
    pub coming: Vec<(i64, DateTime<Utc>)>,
}

/// Whether a fired time reminder still has a reason: one of the task's
/// reminder times is not in the future. Random reminders do not depend on the
/// task's dates, so they always do.
pub fn still_due(
    task: &Task,
    alarms: &[Alarm],
    settings: &ReminderSettings,
    now: DateTime<Utc>,
) -> bool {
    alarms.iter().any(|alarm| match alarm.kind {
        AlarmKind::Snooze(_) => false,
        AlarmKind::Random(_) => true,
        _ => base_trigger(task, alarm, settings).is_some_and(|time| time <= now),
    })
}

/// A pending snooze holds back the task's other reminders.
pub fn plan(
    tasks: &[Task],
    alarms: &HashMap<i64, Vec<Alarm>>,
    settings: &ReminderSettings,
    now: DateTime<Utc>,
) -> Plan {
    let quiet = in_quiet_hours(now, settings);
    let mut plan = Plan {
        next: quiet.then(|| adjust_for_quiet_hours(now, settings)),
        ..Plan::default()
    };
    let mut consider = |task: &Task, time: DateTime<Utc>| {
        let time = adjust_for_quiet_hours(time, settings);
        plan.coming.push((task.id, time));
        if plan.next.is_none_or(|next| time < next) {
            plan.next = Some(time);
        }
    };
    for task in tasks {
        if task.is_completed() || task.deleted.is_some() {
            continue;
        }
        let Some(task_alarms) = alarms.get(&task.id) else {
            continue;
        };
        let triggers: Vec<(DateTime<Utc>, &Alarm)> = task_alarms
            .iter()
            .filter_map(|alarm| trigger(task, alarm, settings).map(|time| (time, alarm)))
            .collect();
        let snooze = triggers
            .iter()
            .filter(|(time, alarm)| matches!(alarm.kind, AlarmKind::Snooze(_)) && *time > now)
            .map(|(time, _)| *time)
            .max();
        if let Some(snooze) = snooze {
            consider(task, snooze);
            continue;
        }
        if triggers.iter().any(|(time, _)| *time <= now) {
            if quiet {
                consider(task, now);
            } else {
                plan.fire.push(task.id);
            }
        }
        if let Some(later) = triggers
            .iter()
            .filter(|(time, _)| *time > now)
            .map(|(time, _)| *time)
            .min()
        {
            consider(task, later);
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DAY, HOUR, When};
    use chrono::{NaiveDate, TimeZone};

    fn local(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        local_instant(
            NaiveDate::from_ymd_opt(y, m, d)
                .unwrap()
                .and_hms_opt(h, min, 0)
                .unwrap(),
        )
    }

    fn task_due(due: When) -> Task {
        let mut task = Task::new(1, "t");
        task.id = 7;
        task.due = Some(due);
        task
    }

    #[test]
    fn due_date_without_time_uses_default_time() {
        let task = task_due(When::Date(NaiveDate::from_ymd_opt(2026, 12, 20).unwrap()));
        let settings = ReminderSettings::default();
        assert_eq!(
            trigger(&task, &Alarm::when_due(), &settings),
            Some(local(2026, 12, 20, 18, 0))
        );
        let before = Alarm::new(AlarmKind::Due(-HOUR));
        assert_eq!(
            trigger(&task, &before, &settings),
            Some(local(2026, 12, 20, 17, 0))
        );
        assert_eq!(trigger(&task, &Alarm::when_started(), &settings), None);
    }

    #[test]
    fn moving_times_into_the_future_fires_nothing() {
        let now = local(2026, 12, 17, 20, 30);
        let mut task = task_due(When::Time(now + Duration::minutes(10)));
        task.start = Some(When::Time(now + Duration::minutes(3)));
        task.reminder_last = Some(now - Duration::days(2));
        let mut overdue = Alarm::new(AlarmKind::Due(DAY));
        overdue.repeat = 6;
        overdue.interval = DAY;
        let alarms = HashMap::from([(7, vec![Alarm::when_started(), Alarm::when_due(), overdue])]);
        let plan = plan(&[task], &alarms, &ReminderSettings::default(), now);
        assert!(plan.fire.is_empty());
        assert_eq!(plan.next, Some(now + Duration::minutes(3)));
    }

    #[test]
    fn fired_reminders_do_not_fire_again() {
        let mut task = task_due(When::Time(local(2026, 12, 20, 9, 0)));
        let settings = ReminderSettings::default();
        task.reminder_last = Some(local(2026, 12, 20, 9, 0));
        assert_eq!(trigger(&task, &Alarm::when_due(), &settings), None);
    }

    #[test]
    fn overdue_reminder_repeats_daily_six_more_times() {
        let mut task = task_due(When::Time(local(2026, 12, 20, 9, 0)));
        let settings = ReminderSettings::default();
        let overdue = Alarm::when_overdue();
        assert_eq!(
            trigger(&task, &overdue, &settings),
            Some(local(2026, 12, 21, 9, 0))
        );
        task.reminder_last = Some(local(2026, 12, 21, 9, 0));
        assert_eq!(
            trigger(&task, &overdue, &settings),
            Some(local(2026, 12, 22, 9, 0))
        );
        task.reminder_last = Some(local(2026, 12, 27, 9, 0));
        assert_eq!(trigger(&task, &overdue, &settings), None);
        assert_eq!(overdue.interval, DAY);
    }

    #[test]
    fn quiet_hours_across_midnight() {
        let settings = ReminderSettings {
            quiet_hours: Some((
                NaiveTime::from_hms_opt(22, 0, 0).unwrap(),
                NaiveTime::from_hms_opt(10, 0, 0).unwrap(),
            )),
            ..Default::default()
        };
        assert_eq!(
            adjust_for_quiet_hours(local(2026, 12, 20, 23, 0), &settings),
            local(2026, 12, 21, 10, 0)
        );
        assert_eq!(
            adjust_for_quiet_hours(local(2026, 12, 21, 3, 0), &settings),
            local(2026, 12, 21, 10, 0)
        );
        assert_eq!(
            adjust_for_quiet_hours(local(2026, 12, 21, 12, 0), &settings),
            local(2026, 12, 21, 12, 0)
        );
    }

    #[test]
    fn plan_fires_due_and_schedules_next() {
        let now = local(2026, 12, 20, 12, 0);
        let mut due_now = task_due(When::Time(local(2026, 12, 20, 11, 59)));
        due_now.id = 1;
        let mut later = task_due(When::Time(local(2026, 12, 20, 15, 0)));
        later.id = 2;
        let mut snoozed = task_due(When::Time(local(2026, 12, 20, 11, 0)));
        snoozed.id = 3;
        let mut alarms = HashMap::new();
        alarms.insert(1, vec![Alarm::when_due()]);
        alarms.insert(2, vec![Alarm::when_due()]);
        alarms.insert(
            3,
            vec![
                Alarm::when_due(),
                Alarm::new(AlarmKind::Snooze(local(2026, 12, 20, 12, 30))),
            ],
        );
        let plan = plan(
            &[due_now, later, snoozed],
            &alarms,
            &ReminderSettings::default(),
            now,
        );
        assert_eq!(plan.fire, vec![1]);
        assert_eq!(plan.next, Some(local(2026, 12, 20, 12, 30)));
    }

    #[test]
    fn a_time_within_a_minute_fires_once() {
        let settings = ReminderSettings::default();
        let due = local(2026, 12, 20, 10, 0) + Duration::seconds(32);
        let mut task = task_due(When::Time(due));
        let alarms = HashMap::from([(7, vec![Alarm::when_due()])]);
        let early = plan(
            &[task.clone()],
            &alarms,
            &settings,
            due - Duration::seconds(2),
        );
        assert!(early.fire.is_empty());
        assert_eq!(early.next, Some(due));
        assert_eq!(plan(&[task.clone()], &alarms, &settings, due).fire, vec![7]);
        assert_eq!(early.coming, vec![(7, due)]);
        task.reminder_last = Some(due);
        assert_eq!(
            plan(&[task], &alarms, &settings, due + Duration::seconds(1)),
            Plan::default()
        );
    }

    #[test]
    fn quiet_hours_hold_what_is_due_until_they_end() {
        let settings = ReminderSettings {
            quiet_hours: Some((
                NaiveTime::from_hms_opt(22, 0, 0).unwrap(),
                NaiveTime::from_hms_opt(7, 0, 0).unwrap(),
            )),
            ..Default::default()
        };
        let task = task_due(When::Time(local(2026, 12, 20, 23, 0)));
        let alarms = HashMap::from([(7, vec![Alarm::when_due()])]);
        let end = local(2026, 12, 21, 7, 0);
        let held = plan(
            std::slice::from_ref(&task),
            &alarms,
            &settings,
            local(2026, 12, 20, 23, 30),
        );
        assert!(held.fire.is_empty());
        assert_eq!(held.next, Some(end));
        assert_eq!(held.coming, vec![(7, end)]);
        assert_eq!(plan(&[task], &alarms, &settings, end).fire, vec![7]);
    }

    #[test]
    fn random_reminders_are_stable_and_spread() {
        let mut task = Task::new(1, "t");
        task.id = 3;
        task.created = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        let alarm = Alarm::new(AlarmKind::Random(DAY));
        let settings = ReminderSettings::default();
        let first = trigger(&task, &alarm, &settings).unwrap();
        assert_eq!(trigger(&task, &alarm, &settings), Some(first));
        let hours = (first - task.created).num_hours();
        assert!((20..=28).contains(&hours), "{hours}");
    }

    #[test]
    fn moved_due_date_leaves_nothing_due() {
        let settings = ReminderSettings::default();
        let now = Utc::now();
        let mut task = Task::new(1, "Pick up");
        task.due = Some(When::Time(now - Duration::minutes(5)));
        let alarms = vec![Alarm::when_due()];
        assert!(still_due(&task, &alarms, &settings, now));
        task.due = Some(When::Time(now + Duration::minutes(70)));
        assert!(!still_due(&task, &alarms, &settings, now));
        assert!(!still_due(&task, &[], &settings, now));
        let random = vec![Alarm::new(AlarmKind::Random(DAY))];
        assert!(still_due(&task, &random, &settings, now));
    }
}
