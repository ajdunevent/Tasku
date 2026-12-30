use chrono::{DateTime, Duration, Timelike, Utc};

use crate::model::{Alarm, AlarmKind, Task, When};
use crate::recurrence;
use crate::store::{Result, Store};

#[derive(Clone, Debug, Default)]
pub struct Undo {
    pub tasks: Vec<Task>,
    pub alarms: Vec<(i64, Vec<Alarm>)>,
    pub tags: Vec<(i64, Vec<String>)>,
    pub restore_deleted: Vec<i64>,
    /// Tasks made by the action, deleted on undo.
    pub created: Vec<i64>,
}

impl Undo {
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
            && self.tags.is_empty()
            && self.restore_deleted.is_empty()
            && self.created.is_empty()
    }

    pub fn merge(&mut self, other: Undo) {
        self.tasks.extend(other.tasks);
        self.alarms.extend(other.alarms);
        self.tags.extend(other.tags);
        self.restore_deleted.extend(other.restore_deleted);
        self.created.extend(other.created);
    }

    pub fn apply(&self, store: &mut Store) -> Result<()> {
        store.transaction(|store| {
            for task in &self.tasks {
                store.write_task(task)?;
                store.touch(task.id)?;
            }
            for (task, alarms) in &self.alarms {
                store.set_alarms(*task, alarms)?;
            }
            for (task, tags) in &self.tags {
                store.set_tags(*task, tags)?;
            }
            for id in &self.created {
                store.delete_task(*id, Utc::now())?;
            }
            store.restore(&self.restore_deleted)
        })
    }
}

#[derive(Debug, Default)]
pub struct Completion {
    pub undo: Undo,
    /// Set when a repeating task moved to its next date.
    pub repeated: Option<When>,
}

/// Completes or reopens a task. Completing takes its subtasks along; reopening
/// reopens the tasks above it. A repeating task moves to its next date.
pub fn set_completed(
    store: &mut Store,
    id: i64,
    completed: bool,
    now: DateTime<Utc>,
) -> Result<Completion> {
    store.transaction(|store| {
        let ids = if completed {
            store.with_descendants(id)?
        } else {
            let mut ids = vec![id];
            ids.extend(store.ancestors(id)?);
            ids
        };
        let mut result = Completion::default();
        for task_id in ids {
            let Some(mut task) = store.task(task_id)? else {
                continue;
            };
            if task.is_completed() == completed || task.deleted.is_some() {
                continue;
            }
            if completed {
                store.remove_notification(task.id)?;
                stop_timer_in(store, task.id, now)?;
            }
            result.undo.tasks.push(task.clone());
            result
                .undo
                .alarms
                .push((task.id, store.alarms_of(task.id)?));
            if completed
                && task.is_recurring()
                && let Some(next) = repeat(store, &mut task, now)?
            {
                if task_id == id {
                    result.repeated = Some(next);
                }
                continue;
            }
            task.completed = completed.then_some(now);
            if completed {
                store.clear_snoozes(task.id)?;
            }
            store.update_task(&mut task)?;
        }
        Ok(result)
    })
}

/// Moves a repeating task to its next date. `None` when the series is over.
fn repeat(store: &Store, task: &mut Task, now: DateTime<Utc>) -> Result<Option<When>> {
    let Some(next) = recurrence::next_due(task, now) else {
        return Ok(None);
    };
    let old_due = task.due;
    if let Some(rule) = task.recurrence.as_deref() {
        task.recurrence = Some(recurrence::count_down(rule));
    }
    task.set_due_keeping_start(Some(next));
    task.completed = None;
    task.reminder_last = None;
    store.update_task(task)?;

    let shift = match (old_due, next) {
        (Some(old), new) => {
            new.instant_at(chrono::NaiveTime::MIN) - old.instant_at(chrono::NaiveTime::MIN)
        }
        (None, _) => Duration::zero(),
    };
    let alarms: Vec<Alarm> = store
        .alarms_of(task.id)?
        .into_iter()
        .filter(|alarm| !matches!(alarm.kind, AlarmKind::Snooze(_)))
        .map(|mut alarm| {
            if let AlarmKind::At(time) = alarm.kind {
                alarm.kind = AlarmKind::At(time + shift);
            }
            alarm
        })
        .collect();
    store.set_alarms(task.id, &alarms)?;
    Ok(Some(next))
}

pub fn snooze(store: &mut Store, id: i64, minutes: i64, now: DateTime<Utc>) -> Result<()> {
    snooze_until(store, &[id], now + Duration::minutes(minutes), now)
}

pub fn snooze_until(
    store: &mut Store,
    ids: &[i64],
    at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<()> {
    let at = at.with_nanosecond(0).unwrap_or(at);
    store.transaction(|store| {
        for &id in ids {
            store.clear_snoozes(id)?;
            store.add_alarm(id, &Alarm::new(AlarmKind::Snooze(at)))?;
            store.remove_notification(id)?;
            store.set_dismissed(id, now)?;
            store.touch(id)?;
            if let Some(mut task) = store.task(id)? {
                task.reminder_last = Some(now);
                store.write_task(&task)?;
            }
        }
        Ok(())
    })
}

pub fn start_timer(store: &Store, id: i64, now: DateTime<Utc>) -> Result<()> {
    let mut timer = store.timer(id)?;
    if timer.started.is_none() {
        timer.started = Some(now);
        store.set_timer(&timer)?;
    }
    Ok(())
}

fn stop_timer_in(store: &Store, id: i64, now: DateTime<Utc>) -> Result<()> {
    let mut timer = store.timer(id)?;
    if timer.started.is_some() {
        timer.elapsed_seconds = timer.spent(now);
        timer.started = None;
        store.set_timer(&timer)?;
    }
    Ok(())
}

pub fn stop_timer(store: &mut Store, id: i64, now: DateTime<Utc>) -> Result<()> {
    store.transaction(|store| stop_timer_in(store, id, now))
}

pub fn stop_all_timers(store: &mut Store, now: DateTime<Utc>) -> Result<()> {
    store.transaction(|store| {
        for id in store.timers()?.into_keys() {
            stop_timer_in(store, id, now)?;
        }
        Ok(())
    })
}

pub fn delete_many(store: &mut Store, ids: &[i64], now: DateTime<Utc>) -> Result<Undo> {
    store.transaction(|store| {
        let mut undo = Undo::default();
        for &id in ids {
            undo.restore_deleted.extend(store.delete_task(id, now)?);
        }
        Ok(undo)
    })
}

/// Tags every task had and `chosen` lacks are removed; tags only some had are
/// left alone.
pub fn set_tags_of_many(store: &mut Store, ids: &[i64], chosen: &[String]) -> Result<Undo> {
    store.transaction(|store| {
        let current: Vec<(i64, Vec<String>)> = ids
            .iter()
            .map(|id| Ok((*id, store.tags_of(*id)?)))
            .collect::<Result<_>>()?;
        let lower =
            |tags: &[String]| -> Vec<String> { tags.iter().map(|t| t.to_lowercase()).collect() };
        let common: Vec<String> = current
            .first()
            .map(|(_, tags)| lower(tags))
            .unwrap_or_default()
            .into_iter()
            .filter(|tag| current.iter().all(|(_, tags)| lower(tags).contains(tag)))
            .collect();
        let chosen_lower = lower(chosen);
        let mut undo = Undo::default();
        for (id, tags) in current {
            let mut next: Vec<String> = tags
                .iter()
                .filter(|tag| {
                    let key = tag.to_lowercase();
                    !common.contains(&key) || chosen_lower.contains(&key)
                })
                .cloned()
                .collect();
            for tag in chosen {
                if !next.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                    next.push(tag.clone());
                }
            }
            if next != tags {
                store.set_tags(id, &next)?;
                undo.tags.push((id, tags));
            }
        }
        Ok(undo)
    })
}

/// Copies tasks with their subtasks, tags, reminders, place, and attachments,
/// as Tasks.org does. Selected subtasks of selected tasks are copied once.
pub fn duplicate(store: &mut Store, ids: &[i64], top: bool, now: DateTime<Utc>) -> Result<Undo> {
    store.transaction(|store| {
        let mut nested = Vec::new();
        for &id in ids {
            nested.extend(store.with_descendants(id)?.into_iter().filter(|d| *d != id));
        }
        let mut undo = Undo::default();
        for &id in ids.iter().filter(|id| !nested.contains(id)) {
            if let Some(task) = store.task(id)? {
                let parent = task.parent_id;
                undo.created
                    .push(clone_task(store, &task, parent, top, now)?);
            }
        }
        Ok(undo)
    })
}

fn clone_task(
    store: &Store,
    task: &Task,
    parent: Option<i64>,
    top: bool,
    now: DateTime<Utc>,
) -> Result<i64> {
    let mut copy = Task::new(task.list_id, &task.title);
    copy.discreet_title = task.discreet_title.clone();
    copy.notes = task.notes.clone();
    copy.priority = task.priority;
    copy.due = task.due;
    copy.start = task.start;
    copy.recurrence = task.recurrence.clone();
    copy.repeat_from = task.repeat_from;
    copy.collapsed = task.collapsed;
    copy.parent_id = parent;
    copy.created = now;
    copy.modified = now;
    copy.sort_order = store.edge_order(task.list_id, parent, top)?;
    let id = store.insert_task(&mut copy)?;
    store.set_tags(id, &store.tags_of(task.id)?)?;
    let alarms: Vec<Alarm> = store
        .alarms_of(task.id)?
        .into_iter()
        .filter(|alarm| !matches!(alarm.kind, AlarmKind::Snooze(_)))
        .collect();
    store.set_alarms(id, &alarms)?;
    if let Some(mut geofence) = store.geofence(task.id)? {
        geofence.task_id = id;
        store.write_geofence(id, Some(&geofence))?;
    }
    for mut attachment in store.attachments_of(task.id)? {
        if let Ok((file, size)) = crate::files::copy_in(&crate::files::path_of(&attachment.file)) {
            attachment.task_id = id;
            attachment.file = file;
            attachment.size = size;
            store.add_attachment(&attachment)?;
        }
    }
    let children: Vec<Task> = store
        .with_descendants(task.id)?
        .into_iter()
        .filter_map(|child| store.task(child).ok().flatten())
        .filter(|child| child.parent_id == Some(task.id) && child.deleted.is_none())
        .collect();
    for child in children {
        clone_task(store, &child, Some(id), false, now)?;
    }
    Ok(id)
}

pub fn dismiss(store: &mut Store, ids: &[i64], now: DateTime<Utc>) -> Result<()> {
    store.transaction(|store| {
        for &id in ids {
            if store.remove_notification(id)? {
                store.set_dismissed(id, now)?;
                store.touch(id)?;
            }
        }
        Ok(())
    })
}

pub fn delete(store: &mut Store, id: i64, now: DateTime<Utc>) -> Result<Undo> {
    store.transaction(|store| {
        let ids = store.delete_task(id, now)?;
        Ok(Undo {
            restore_deleted: ids,
            ..Default::default()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RepeatFrom;
    use chrono::{Local, NaiveDate};

    fn store_with_list() -> (Store, i64) {
        let store = Store::open_in_memory().unwrap();
        let list = store.ensure_list("Default list").unwrap();
        (store, list)
    }

    #[test]
    fn completing_takes_subtasks_and_reopening_takes_parents() {
        let (mut store, list) = store_with_list();
        let mut parent = Task::new(list, "Parent");
        store.insert_task(&mut parent).unwrap();
        let mut child = Task::new(list, "Child");
        child.parent_id = Some(parent.id);
        store.insert_task(&mut child).unwrap();

        let done = set_completed(&mut store, parent.id, true, Utc::now()).unwrap();
        assert_eq!(done.undo.tasks.len(), 2);
        assert!(store.task(child.id).unwrap().unwrap().is_completed());

        set_completed(&mut store, child.id, false, Utc::now()).unwrap();
        assert!(!store.task(parent.id).unwrap().unwrap().is_completed());

        let done = set_completed(&mut store, parent.id, true, Utc::now()).unwrap();
        done.undo.apply(&mut store).unwrap();
        assert!(!store.task(parent.id).unwrap().unwrap().is_completed());
        assert!(!store.task(child.id).unwrap().unwrap().is_completed());
    }

    #[test]
    fn repeating_task_moves_on_with_its_start_and_alarms() {
        let (mut store, list) = store_with_list();
        let due = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let mut task = Task::new(list, "Water plants");
        task.due = Some(When::Date(due));
        task.start = Some(When::Date(due - Duration::days(1)));
        task.recurrence = Some("FREQ=WEEKLY;COUNT=3".into());
        task.repeat_from = RepeatFrom::DueDate;
        store.insert_task(&mut task).unwrap();
        let at = crate::model::local_instant(due.and_hms_opt(9, 0, 0).unwrap());
        store
            .set_alarms(
                task.id,
                &[
                    Alarm::new(AlarmKind::At(at)),
                    Alarm::new(AlarmKind::Snooze(at)),
                ],
            )
            .unwrap();

        let result = set_completed(&mut store, task.id, true, Utc::now()).unwrap();
        let next = due + Duration::days(7);
        assert_eq!(result.repeated, Some(When::Date(next)));
        let moved = store.task(task.id).unwrap().unwrap();
        assert!(!moved.is_completed());
        assert_eq!(moved.start, Some(When::Date(next - Duration::days(1))));
        assert_eq!(moved.recurrence.as_deref(), Some("FREQ=WEEKLY;COUNT=2"));
        let alarms = store.alarms_of(task.id).unwrap();
        assert_eq!(alarms.len(), 1);
        let AlarmKind::At(moved_at) = alarms[0].kind else {
            panic!("{alarms:?}");
        };
        assert_eq!(moved_at.with_timezone(&Local).date_naive(), next);

        result.undo.apply(&mut store).unwrap();
        assert_eq!(
            store.task(task.id).unwrap().unwrap().due,
            Some(When::Date(due))
        );
        assert_eq!(store.alarms_of(task.id).unwrap().len(), 2);
    }

    #[test]
    fn last_occurrence_completes() {
        let (mut store, list) = store_with_list();
        let mut task = Task::new(list, "Once more");
        task.due = Some(When::Date(NaiveDate::from_ymd_opt(2026, 12, 16).unwrap()));
        task.recurrence = Some("FREQ=DAILY;COUNT=1".into());
        store.insert_task(&mut task).unwrap();
        let result = set_completed(&mut store, task.id, true, Utc::now()).unwrap();
        assert_eq!(result.repeated, None);
        assert!(store.task(task.id).unwrap().unwrap().is_completed());
    }

    #[test]
    fn snooze_replaces_earlier_snooze() {
        let (mut store, list) = store_with_list();
        let mut task = Task::new(list, "Call");
        store.insert_task(&mut task).unwrap();
        let now = Utc::now();
        snooze(&mut store, task.id, 15, now).unwrap();
        snooze(&mut store, task.id, 30, now).unwrap();
        let alarms = store.alarms_of(task.id).unwrap();
        assert_eq!(alarms.len(), 1);
        let at = (now + Duration::minutes(30)).with_nanosecond(0).unwrap();
        assert_eq!(alarms[0].kind, AlarmKind::Snooze(at));
    }

    #[test]
    fn handling_a_reminder_clears_it() {
        let (mut store, list) = store_with_list();
        let ids: Vec<i64> = ["A", "B", "C", "D"]
            .iter()
            .map(|title| {
                let mut task = Task::new(list, title);
                if *title == "B" {
                    task.due = Some(When::Date(NaiveDate::from_ymd_opt(2026, 12, 16).unwrap()));
                    task.recurrence = Some("FREQ=DAILY".into());
                }
                store.insert_task(&mut task).unwrap();
                task.id
            })
            .collect();
        let now = Utc::now();
        for id in &ids {
            store.add_notification(*id, now, false).unwrap();
        }
        let left = |store: &Store| -> Vec<i64> {
            store
                .notifications()
                .unwrap()
                .iter()
                .map(|n| n.task_id)
                .collect()
        };
        set_completed(&mut store, ids[0], true, now).unwrap();
        set_completed(&mut store, ids[1], true, now).unwrap();
        snooze(&mut store, ids[2], 10, now).unwrap();
        assert_eq!(left(&store), [ids[3]]);
        delete(&mut store, ids[3], now).unwrap();
        assert_eq!(store.prune_notifications().unwrap(), 1);
        assert!(left(&store).is_empty());

        store.add_notification(ids[2], now, false).unwrap();
        dismiss(&mut store, &[ids[2]], now).unwrap();
        assert!(left(&store).is_empty());
    }

    #[test]
    fn handling_a_reminder_is_sent_without_changing_the_task() {
        let (mut store, list) = store_with_list();
        let mut task = Task::new(list, "Call");
        store.insert_task(&mut task).unwrap();
        let modified = store.task(task.id).unwrap().unwrap().modified;
        let rev = |store: &Store| store.remote_of(task.id).unwrap().rev;
        let now = Utc::now().with_nanosecond(0).unwrap();

        let before = rev(&store);
        dismiss(&mut store, &[task.id], now).unwrap();
        assert_eq!(rev(&store), before);
        assert_eq!(store.dismissed(task.id).unwrap(), None);

        store.add_notification(task.id, now, false).unwrap();
        dismiss(&mut store, &[task.id], now).unwrap();
        assert!(rev(&store) > before);
        assert_eq!(store.dismissed(task.id).unwrap(), Some(now));

        let later = now + Duration::minutes(5);
        snooze(&mut store, task.id, 10, later).unwrap();
        assert_eq!(store.dismissed(task.id).unwrap(), Some(later));
        store.set_dismissed(task.id, now).unwrap();
        assert_eq!(store.dismissed(task.id).unwrap(), Some(later));
        assert_eq!(store.task(task.id).unwrap().unwrap().modified, modified);
    }

    #[test]
    fn a_duplicate_keeps_the_discreet_title() {
        let (mut store, list) = store_with_list();
        let mut task = Task::new(list, "Consult divorce attorney");
        task.discreet_title = "Schedule a meeting".into();
        store.insert_task(&mut task).unwrap();
        let undo = duplicate(&mut store, &[task.id], false, Utc::now()).unwrap();
        let copy = store.task(undo.created[0]).unwrap().unwrap();
        assert_eq!(copy.discreet_title, "Schedule a meeting");
    }

    #[test]
    fn timers_add_up_and_stop_on_completion() {
        let (mut store, list) = store_with_list();
        let mut task = Task::new(list, "Write report");
        store.insert_task(&mut task).unwrap();
        let start = Utc::now() - Duration::minutes(30);
        start_timer(&store, task.id, start).unwrap();
        stop_timer(&mut store, task.id, start + Duration::minutes(10)).unwrap();
        start_timer(&store, task.id, start + Duration::minutes(20)).unwrap();
        assert!(store.timer(task.id).unwrap().is_running());
        set_completed(&mut store, task.id, true, start + Duration::minutes(25)).unwrap();
        let timer = store.timer(task.id).unwrap();
        assert!(!timer.is_running());
        assert_eq!(timer.elapsed_seconds, 15 * 60);
    }

    #[test]
    fn duplicate_copies_subtasks_and_tags_once() {
        let (mut store, list) = store_with_list();
        let mut parent = Task::new(list, "Trip");
        store.insert_task(&mut parent).unwrap();
        let mut child = Task::new(list, "Pack");
        child.parent_id = Some(parent.id);
        store.insert_task(&mut child).unwrap();
        store.set_tags(parent.id, &["travel".into()]).unwrap();
        let undo = duplicate(&mut store, &[parent.id, child.id], false, Utc::now()).unwrap();
        assert_eq!(undo.created.len(), 1);
        let copy = undo.created[0];
        assert_eq!(store.task(copy).unwrap().unwrap().title, "Trip");
        assert_eq!(store.tags_of(copy).unwrap(), ["travel"]);
        assert_eq!(store.with_descendants(copy).unwrap().len(), 2);
        undo.apply(&mut store).unwrap();
        assert!(store.task(copy).unwrap().unwrap().deleted.is_some());
    }

    #[test]
    fn tags_for_many_keep_partial_tags() {
        let (mut store, list) = store_with_list();
        let mut a = Task::new(list, "A");
        let mut b = Task::new(list, "B");
        store.insert_task(&mut a).unwrap();
        store.insert_task(&mut b).unwrap();
        store
            .set_tags(a.id, &["home".into(), "urgent".into()])
            .unwrap();
        store.set_tags(b.id, &["home".into()]).unwrap();
        set_tags_of_many(&mut store, &[a.id, b.id], &["work".into()]).unwrap();
        let mut a_tags = store.tags_of(a.id).unwrap();
        a_tags.sort();
        assert_eq!(a_tags, ["urgent", "work"]);
        assert_eq!(store.tags_of(b.id).unwrap(), ["work"]);
    }
}
