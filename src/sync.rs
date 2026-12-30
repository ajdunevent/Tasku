//! Runs in `tasku-sync`, never in the service.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};

use crate::caldav::{Calendar, Client, Put};
use crate::model::{Account, Alarm, AlarmKind, Geofence, Place, Task, TaskList};
use crate::store::{Remote, Store};
use crate::tls::Trust;
use crate::vtodo::{self, Fields};

pub type Result<T> = std::result::Result<T, String>;

const MULTIGET_CHUNK: usize = 50;

fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

fn under(href: &str, collection: &str) -> bool {
    let collection = collection.trim_end_matches('/');
    href.strip_prefix(collection)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn db<T>(result: rusqlite::Result<T>) -> Result<T> {
    result.map_err(|e| format!("Database: {e}"))
}

fn net<T>(result: crate::caldav::Result<T>) -> Result<T> {
    result.map_err(|e| e.to_string())
}

/// A file name for a new object: the UID when it is plain, else a fresh one.
fn object_name(uid: &str) -> String {
    if !uid.is_empty()
        && uid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        format!("{uid}.ics")
    } else {
        format!("{}.ics", uuid::Uuid::new_v4())
    }
}

/// Checks that an account works. Returns the collection holding its lists.
pub fn verify(
    url: &str,
    user: &str,
    password: &str,
    trust: &Trust,
) -> crate::caldav::Result<String> {
    let client = Client::new(url, user, password, trust);
    let home = client.discover()?;
    client.calendars(&home)?;
    Ok(home)
}

struct Sync<'a> {
    store: &'a mut Store,
    client: &'a Client,
    account: &'a Account,
    changed: bool,
}

/// Syncs every list of `account`. Returns whether anything on the device
/// changed.
pub fn sync_account(store: &mut Store, client: &Client, account: &Account) -> Result<bool> {
    let mut sync = Sync {
        store,
        client,
        account,
        changed: false,
    };
    sync.run()?;
    Ok(sync.changed)
}

impl Sync<'_> {
    fn run(&mut self) -> Result<()> {
        let home = if self.account.home_url.is_empty() {
            let home = net(self.client.discover())?;
            db(self.store.set_account_home(self.account.id, &home))?;
            home
        } else {
            self.account.home_url.clone()
        };

        for pending in db(self.store.pending_deletes(self.account.id))? {
            net(self.client.delete(&pending.href, None))?;
            db(self.store.remove_pending_delete(pending.id))?;
        }

        let mut remote = net(self.client.calendars(&home))?;
        let lists: Vec<TaskList> = db(self.store.lists())?
            .into_iter()
            .filter(|list| list.account_id == Some(self.account.id))
            .collect();

        let mut created = false;
        for list in lists.iter().filter(|list| list.remote_url.is_none()) {
            let url = format!("{}/{}/", home.trim_end_matches('/'), uuid::Uuid::new_v4());
            net(self
                .client
                .mkcalendar(&url, &list.name, &list.color, &list.icon))?;
            db(self.store.set_list_remote(list.id, &url, false))?;
            created = true;
        }
        if created {
            remote = net(self.client.calendars(&home))?;
        }

        let lists: Vec<TaskList> = db(self.store.lists())?
            .into_iter()
            .filter(|list| list.account_id == Some(self.account.id))
            .collect();
        let mut pairs: Vec<(TaskList, Calendar)> = Vec::new();
        for list in &lists {
            let url = list.remote_url.as_deref().unwrap_or_default();
            match remote.iter().find(|cal| same_url(&cal.url, url)) {
                Some(cal) => pairs.push((list.clone(), cal.clone())),
                None => {
                    log::info!("List {:?} is gone from the server", list.name);
                    db(self.store.forget_list(list.id))?;
                    self.changed = true;
                }
            }
        }
        for cal in &remote {
            if !lists.iter().any(|list| {
                list.remote_url
                    .as_deref()
                    .is_some_and(|url| same_url(url, &cal.url))
            }) {
                let id = db(self.store.add_remote_list(
                    self.account.id,
                    &cal.url,
                    &cal.name,
                    &cal.color,
                    &cal.icon,
                    cal.read_only,
                ))?;
                self.changed = true;
                let list = db(self.store.lists())?
                    .into_iter()
                    .find(|list| list.id == id)
                    .ok_or("A new list vanished")?;
                pairs.push((list, cal.clone()));
            }
        }

        self.release_moved(&remote)?;

        for (list, cal) in &pairs {
            self.sync_properties(list, cal)?;
            self.sync_list(list, cal)?;
        }
        Ok(())
    }

    /// Tasks moved out of one of this account's lists are deleted there,
    /// and sent as new to wherever they went.
    fn release_moved(&mut self, remote: &[Calendar]) -> Result<()> {
        let lists = db(self.store.lists())?;
        for list in &lists {
            for (task, state) in db(self.store.tasks_in_list(list.id))? {
                let Some(href) = &state.href else { continue };
                let Some(origin) = remote.iter().find(|cal| under(href, &cal.url)) else {
                    continue;
                };
                let stays = list
                    .remote_url
                    .as_deref()
                    .is_some_and(|url| same_url(url, &origin.url));
                if !stays {
                    db(self.store.transaction(|store| {
                        store.add_pending_delete(self.account.id, href, state.etag.as_deref())?;
                        store.set_remote(task.id, None, None, None, 0)
                    }))?;
                }
            }
        }
        for pending in db(self.store.pending_deletes(self.account.id))? {
            net(self.client.delete(&pending.href, None))?;
            db(self.store.remove_pending_delete(pending.id))?;
        }
        Ok(())
    }

    fn sync_properties(&mut self, list: &TaskList, cal: &Calendar) -> Result<()> {
        let (_, dirty) = db(self.store.list_sync_state(list.id))?;
        if dirty && !cal.read_only {
            net(self
                .client
                .proppatch(&cal.url, &list.name, &list.color, &list.icon))?;
            db(self
                .store
                .set_list_from_remote(list.id, &list.name, &list.color, &list.icon))?;
        } else if list.name != cal.name
            || (!cal.color.is_empty() && list.color != cal.color)
            || (!cal.icon.is_empty() && list.icon != cal.icon)
        {
            let color = if cal.color.is_empty() {
                &list.color
            } else {
                &cal.color
            };
            let icon = if cal.icon.is_empty() {
                &list.icon
            } else {
                &cal.icon
            };
            db(self
                .store
                .set_list_from_remote(list.id, &cal.name, color, icon))?;
            self.changed = true;
        }
        if list.read_only != cal.read_only {
            db(self.store.set_list_remote(list.id, &cal.url, cal.read_only))?;
        }
        Ok(())
    }

    fn fields_of(&self, task: &Task) -> Result<Fields> {
        let tags = db(self.store.tags_of(task.id))?;
        let alarms = db(self.store.alarms_of(task.id))?;
        let parent_uid = match task.parent_id {
            Some(parent) => db(self.store.task(parent))?.map(|parent| parent.uid),
            None => None,
        };
        let mut fields = Fields::from_task(task, &tags, &alarms, parent_uid);
        fields.geo = db(geo_of(self.store, task.id))?;
        fields.dismissed = db(self.store.dismissed(task.id))?;
        Ok(fields)
    }

    /// Sends local changes. Returns whether the server refused any as stale.
    fn push(&mut self, list: &TaskList, cal: &Calendar) -> Result<bool> {
        if cal.read_only {
            return Ok(false);
        }
        let mut conflict = false;
        for (task, state) in db(self.store.tasks_in_list(list.id))? {
            let unsent = state.href.is_none() && task.deleted.is_none();
            if !state.is_dirty() && !unsent {
                continue;
            }
            if task.deleted.is_some() {
                if let Some(href) = &state.href
                    && !net(self.client.delete(href, state.etag.as_deref()))?
                {
                    conflict = true;
                    continue;
                }
                db(self.store.purge_task(task.id))?;
                continue;
            }
            let fields = self.fields_of(&task)?;
            let data = vtodo::write(state.vtodo.as_deref(), &fields, Utc::now());
            let href = state.href.clone().unwrap_or_else(|| {
                format!(
                    "{}/{}",
                    cal.url.trim_end_matches('/'),
                    object_name(&task.uid)
                )
            });
            match net(self.client.put(&href, &data, state.etag.as_deref()))? {
                Put::Stored { etag } => {
                    db(self.store.set_remote(
                        task.id,
                        Some(&href),
                        etag.as_deref(),
                        Some(&data),
                        state.rev,
                    ))?;
                }
                Put::Conflict => conflict = true,
            }
        }
        Ok(conflict)
    }

    fn sync_list(&mut self, list: &TaskList, cal: &Calendar) -> Result<()> {
        let conflict = self.push(list, cal)?;
        let (ctag, _) = db(self.store.list_sync_state(list.id))?;
        let unchanged = !conflict && cal.ctag.is_some() && ctag == cal.ctag;
        if unchanged {
            return Ok(());
        }
        self.pull(list, cal)?;
        if conflict {
            self.push(list, cal)?;
        }
        db(self.store.set_list_synced(list.id, cal.ctag.as_deref()))?;
        Ok(())
    }

    fn pull(&mut self, list: &TaskList, cal: &Calendar) -> Result<()> {
        let etags: HashMap<String, String> =
            net(self.client.etags(&cal.url))?.into_iter().collect();
        let local = db(self.store.tasks_in_list(list.id))?;
        let mut known: HashMap<String, String> = HashMap::new();
        for (task, state) in &local {
            let Some(href) = &state.href else { continue };
            if etags.contains_key(href) {
                known.insert(href.clone(), state.etag.clone().unwrap_or_default());
                continue;
            }
            let edited = state.is_dirty()
                && task.deleted.is_none()
                && !match &state.vtodo {
                    Some(base) => vtodo::only_reminders_handled(base, &self.fields_of(task)?),
                    None => false,
                };
            if edited {
                // Changed here, deleted there: sent again as new.
                db(self.store.set_remote(task.id, None, None, None, 0))?;
            } else {
                db(self.store.purge_task(task.id))?;
                self.changed = true;
            }
        }
        let wanted: Vec<String> = etags
            .iter()
            .filter(|(href, etag)| known.get(*href) != Some(*etag))
            .map(|(href, _)| href.clone())
            .collect();
        let mut parents: Vec<(i64, Option<String>)> = Vec::new();
        for chunk in wanted.chunks(MULTIGET_CHUNK) {
            for (href, etag, data) in net(self.client.multiget(&cal.url, chunk))? {
                if let Some(parent) = self.apply(list, &href, &etag, &data)? {
                    parents.push(parent);
                }
            }
        }
        self.resolve_parents(list, &parents)
    }

    /// Takes in the server's copy of one task. Returns the task and its
    /// parent's UID, to link once every task is in.
    fn apply(
        &mut self,
        list: &TaskList,
        href: &str,
        etag: &str,
        data: &str,
    ) -> Result<Option<(i64, Option<String>)>> {
        let Some(remote) = vtodo::read(data) else {
            log::warn!("Skipping {href}: not a task");
            return Ok(None);
        };
        let existing = db(self.store.tasks_in_list(list.id))?
            .into_iter()
            .find(|(task, state)| {
                state.href.as_deref() == Some(href)
                    || (state.href.is_none() && task.uid == remote.uid)
            });
        self.changed = true;
        let list_id = list.id;
        let result = db(self.store.transaction(|store| {
            let (mut task, state) = match existing {
                Some((task, _)) => {
                    let state = store.remote_of(task.id)?;
                    (task, Some(state))
                }
                None => {
                    let mut task = Task::new(list_id, &remote.title);
                    task.uid = remote.uid.clone();
                    (task, None)
                }
            };
            let dirty = state.as_ref().is_some_and(Remote::is_dirty);
            let base = state
                .as_ref()
                .and_then(|state| state.vtodo.as_deref())
                .and_then(vtodo::read);
            let fields = match (&state, dirty) {
                (Some(state), true) => {
                    let local =
                        vtodo::normalize(state.vtodo.as_deref(), &fields_from_store(store, &task)?);
                    let base = base.clone().unwrap_or_else(|| remote.clone());
                    vtodo::merge(&base, &local, &remote)
                }
                _ => remote.clone(),
            };
            let kept = store.alarms_of(task.id)?;
            let snooze = vtodo::merge_snooze(
                base.and_then(|base| base.snooze),
                vtodo::snooze_of(&kept),
                remote.snooze,
            )
            .filter(|snooze| {
                fields.completed.is_none() && fields.dismissed.is_none_or(|at| at < *snooze)
            });
            apply_fields(&mut task, &fields);
            if let Some(dismissed) = fields.dismissed {
                task.reminder_last = task.reminder_last.max(Some(dismissed.min(Utc::now())));
            }
            if task.id == 0 {
                store.insert_task(&mut task)?;
            } else {
                store.write_task(&task)?;
            }
            store.set_tags(task.id, &fields.tags)?;
            let mut alarms: Vec<Alarm> = kept
                .into_iter()
                .filter(|alarm| matches!(alarm.kind, AlarmKind::Random(_)))
                .collect();
            alarms.extend(fields.alarms.iter().copied());
            alarms.extend(snooze.map(|time| Alarm::new(AlarmKind::Snooze(time))));
            store.set_alarms(task.id, &alarms)?;
            apply_geo(store, task.id, fields.geo, data)?;
            apply_dismissal(store, task.id, fields.dismissed)?;
            let rev = store.remote_of(task.id)?.rev;
            let synced = if dirty {
                state.as_ref().map_or(0, |state| state.synced_rev)
            } else {
                rev
            };
            store.set_remote(task.id, Some(href), Some(etag), Some(data), synced)?;
            Ok((task.id, fields.parent_uid.clone()))
        }))?;
        Ok(Some(result))
    }

    fn resolve_parents(
        &mut self,
        list: &TaskList,
        parents: &[(i64, Option<String>)],
    ) -> Result<()> {
        if parents.is_empty() {
            return Ok(());
        }
        let tasks: Vec<Task> = db(self.store.tasks_in_list(list.id))?
            .into_iter()
            .map(|(task, _)| task)
            .collect();
        let by_uid: HashMap<&str, i64> = tasks.iter().map(|t| (t.uid.as_str(), t.id)).collect();
        let ids: HashSet<i64> = parents.iter().map(|(id, _)| *id).collect();
        for task in tasks.iter().filter(|task| ids.contains(&task.id)) {
            let uid = parents
                .iter()
                .find(|(id, _)| *id == task.id)
                .and_then(|(_, uid)| uid.as_deref());
            let parent = uid
                .and_then(|uid| by_uid.get(uid).copied())
                .filter(|p| *p != task.id);
            if parent != task.parent_id {
                let mut moved = task.clone();
                moved.parent_id = parent;
                db(self.store.write_task(&moved))?;
            }
        }
        Ok(())
    }
}

fn fields_from_store(store: &Store, task: &Task) -> rusqlite::Result<Fields> {
    let tags = store.tags_of(task.id)?;
    let alarms = store.alarms_of(task.id)?;
    let parent_uid = match task.parent_id {
        Some(parent) => store.task(parent)?.map(|parent| parent.uid),
        None => None,
    };
    let mut fields = Fields::from_task(task, &tags, &alarms, parent_uid);
    fields.geo = geo_of(store, task.id)?;
    fields.dismissed = store.dismissed(task.id)?;
    Ok(fields)
}

fn geo_of(store: &Store, task: i64) -> rusqlite::Result<Option<(f64, f64)>> {
    let Some(geofence) = store.geofence(task)? else {
        return Ok(None);
    };
    Ok(store
        .places()?
        .into_iter()
        .find(|place| place.id == geofence.place_id)
        .map(|place| (place.latitude, place.longitude)))
}

/// A new spot becomes a place named from `LOCATION`, with an arrival reminder.
fn apply_geo(
    store: &Store,
    task: i64,
    geo: Option<(f64, f64)>,
    data: &str,
) -> rusqlite::Result<()> {
    let Some((latitude, longitude)) = geo else {
        return store.write_geofence(task, None);
    };
    let place_id = store.save_place(&Place::new(
        &vtodo::location(data).unwrap_or_default(),
        latitude,
        longitude,
    ))?;
    let geofence = match store.geofence(task)? {
        Some(existing) if existing.place_id == place_id => return Ok(()),
        Some(existing) => Geofence {
            place_id,
            ..existing
        },
        None => Geofence {
            task_id: task,
            place_id,
            arrival: true,
            departure: false,
        },
    };
    store.write_geofence(task, Some(&geofence))
}

/// Clears a reminder that was already showing when it was dismissed elsewhere.
/// The minute's leeway is for clocks that differ and for the Android app,
/// which reminds up to a minute early.
fn apply_dismissal(
    store: &Store,
    task: i64,
    dismissed: Option<DateTime<Utc>>,
) -> rusqlite::Result<()> {
    let Some(dismissed) = dismissed else {
        return Ok(());
    };
    store.set_dismissed(task, dismissed)?;
    let shown = store
        .notifications()?
        .into_iter()
        .find(|row| row.task_id == task);
    if shown.is_some_and(|row| dismissed.timestamp() >= row.fired.timestamp().div_euclid(60) * 60) {
        store.remove_notification(task)?;
    }
    Ok(())
}

fn apply_fields(task: &mut Task, fields: &Fields) {
    let reminders_moved = task.due != fields.due || task.start != fields.start;
    task.title = fields.title.clone();
    task.notes = fields.notes.clone();
    task.discreet_title = fields.discreet_title.clone();
    task.priority = fields.priority;
    task.due = fields.due;
    task.start = fields.start;
    task.recurrence = fields.recurrence.clone();
    task.completed = fields.completed;
    if let Some(created) = fields.created {
        task.created = created;
    }
    if let Some(modified) = fields.modified {
        task.modified = modified;
    }
    task.collapsed = fields.collapsed;
    if let Some(order) = fields.order {
        task.sort_order = order;
    }
    if reminders_moved {
        task.reminder_last = None;
    }
}

/// Runs against a real server: `TASKU_TEST_CALDAV=http://user:password@host/`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AccountKind, Priority, When};

    fn server() -> Option<(String, String, String)> {
        let url = std::env::var("TASKU_TEST_CALDAV").ok()?;
        let (scheme, rest) = url.split_once("://")?;
        let (auth, host) = rest.split_once('@')?;
        let (user, password) = auth.split_once(':')?;
        Some((
            format!("{scheme}://{host}"),
            user.to_owned(),
            password.to_owned(),
        ))
    }

    struct Device {
        store: Store,
        account: Account,
        client: Client,
    }

    impl Device {
        fn new() -> Option<Self> {
            let (url, user, password) = server()?;
            let store = Store::open_in_memory().unwrap();
            let mut account = Account {
                id: 0,
                kind: AccountKind::CalDav,
                name: "Test".into(),
                url: url.clone(),
                username: user.clone(),
                goa_id: String::new(),
                home_url: String::new(),
                last_sync: None,
                last_error: String::new(),
                certificate: None,
            };
            account.id = store.add_account(&account).unwrap();
            Some(Self {
                store,
                account,
                client: Client::new(&url, &user, &password, &Trust::System),
            })
        }

        fn sync(&mut self) {
            sync_account(&mut self.store, &self.client, &self.account).unwrap();
            self.account = self.store.account(self.account.id).unwrap().unwrap();
        }

        fn list(&self, name: &str) -> TaskList {
            self.store
                .lists()
                .unwrap()
                .into_iter()
                .find(|l| l.name == name)
                .unwrap()
        }

        fn task(&self, title: &str) -> Option<Task> {
            self.store
                .tasks()
                .unwrap()
                .into_iter()
                .find(|t| t.title == title)
        }
    }

    #[test]
    #[ignore = "needs TASKU_TEST_CALDAV"]
    fn round_trip_between_two_devices() {
        let Some(mut a) = Device::new() else { return };
        let mut b = Device::new().unwrap();

        let list = a
            .store
            .add_list_in(Some(a.account.id), "Shared", "#33d17a")
            .unwrap();
        let mut with_icon = a.list("Shared");
        with_icon.icon = "flight".into();
        a.store.update_list(&with_icon).unwrap();
        let mut parent = Task::new(list, "Plan trip");
        parent.priority = Priority::High;
        parent.due = Some(When::Date(
            chrono::NaiveDate::from_ymd_opt(2027, 1, 10).unwrap(),
        ));
        parent.recurrence = Some("FREQ=YEARLY".into());
        a.store.insert_task(&mut parent).unwrap();
        a.store.set_tags(parent.id, &["travel".into()]).unwrap();
        a.store
            .set_alarms(
                parent.id,
                &[Alarm::when_due(), Alarm::new(AlarmKind::Random(3600))],
            )
            .unwrap();
        let mut child = Task::new(list, "Book hotel");
        child.parent_id = Some(parent.id);
        a.store.insert_task(&mut child).unwrap();
        a.sync();

        b.sync();
        let shared = b.list("Shared");
        assert_eq!(shared.color, "#33d17a");
        assert_eq!(shared.icon, "flight");
        let got = b.task("Plan trip").unwrap();
        assert_eq!(got.priority, Priority::High);
        assert_eq!(got.recurrence.as_deref(), Some("FREQ=YEARLY"));
        assert_eq!(b.store.tags_of(got.id).unwrap(), vec!["travel"]);
        assert_eq!(
            b.store.alarms_of(got.id).unwrap(),
            vec![Alarm {
                id: b.store.alarms_of(got.id).unwrap()[0].id,
                ..Alarm::when_due()
            }]
        );
        assert_eq!(b.task("Book hotel").unwrap().parent_id, Some(got.id));

        // Both devices change different fields of the same task.
        let mut on_b = got.clone();
        on_b.title = "Plan the trip".into();
        b.store.update_task(&mut on_b).unwrap();
        let mut on_a = a.task("Plan trip").unwrap();
        on_a.notes = "Check passports".into();
        a.store.update_task(&mut on_a).unwrap();
        b.sync();
        a.sync();
        b.sync();
        for device in [&a, &b] {
            let task = device.task("Plan the trip").expect("merged title");
            assert_eq!(task.notes, "Check passports");
        }
        // The random reminder stays on the device that has it.
        let kept = a
            .store
            .alarms_of(a.task("Plan the trip").unwrap().id)
            .unwrap();
        assert!(
            kept.iter()
                .any(|alarm| matches!(alarm.kind, AlarmKind::Random(_)))
        );

        // A deletion on one device reaches the other.
        let hotel = b.task("Book hotel").unwrap();
        b.store.delete_task(hotel.id, Utc::now()).unwrap();
        b.sync();
        a.sync();
        assert!(a.task("Book hotel").is_none());

        // Moving a task to a list on the device removes it from the server.
        let local = a.store.ensure_list("Default list").unwrap();
        let mut moved = a.task("Plan the trip").unwrap();
        moved.list_id = local;
        a.store.update_task(&mut moved).unwrap();
        a.sync();
        b.sync();
        assert!(b.task("Plan the trip").is_none());
        assert!(a.task("Plan the trip").is_some());

        // Renaming a list on one device renames it on the other.
        let mut renamed = a.list("Shared");
        renamed.name = "Family".into();
        renamed.icon = "family_restroom".into();
        a.store.update_list(&renamed).unwrap();
        a.sync();
        b.sync();
        assert_eq!(b.list("Family").id, shared.id);
        assert_eq!(b.list("Family").icon, "family_restroom");
    }

    #[test]
    #[ignore = "needs TASKU_TEST_CALDAV"]
    fn devices_share_snoozes_and_dismissals() {
        use crate::actions;
        use chrono::{Duration, Timelike};

        let Some(mut a) = Device::new() else { return };
        let mut b = Device::new().unwrap();
        let name = format!("Reminders {}", Utc::now().timestamp());
        let list = a
            .store
            .add_list_in(Some(a.account.id), &name, "#33d17a")
            .unwrap();
        let now = Utc::now().with_nanosecond(0).unwrap();
        for title in ["Dismiss", "Snooze", "Newer", "Gone", "Edited"] {
            let mut task = Task::new(list, title);
            task.due = Some(When::Time(now - Duration::minutes(10)));
            a.store.insert_task(&mut task).unwrap();
        }
        a.sync();
        b.sync();
        let show = |device: &Device, at| {
            for task in device.store.tasks().unwrap() {
                device.store.add_notification(task.id, at, false).unwrap();
            }
        };
        let showing = |device: &Device, title: &str| {
            let id = device.task(title).unwrap().id;
            let rows = device.store.notifications().unwrap();
            rows.iter().any(|row| row.task_id == id)
        };
        let snoozed = |device: &Device, title: &str| {
            let id = device.task(title).unwrap().id;
            vtodo::snooze_of(&device.store.alarms_of(id).unwrap())
        };
        let id = |device: &Device, title: &str| device.task(title).unwrap().id;
        show(&a, now - Duration::minutes(10));
        show(&b, now - Duration::minutes(10));

        let modified = b.task("Dismiss").unwrap().modified;
        let (dismiss, snooze) = (id(&a, "Dismiss"), id(&a, "Snooze"));
        actions::dismiss(&mut a.store, &[dismiss], now).unwrap();
        actions::snooze(&mut a.store, snooze, 60, now).unwrap();
        a.sync();
        b.sync();
        assert!(!showing(&b, "Dismiss"));
        assert_eq!(b.task("Dismiss").unwrap().modified, modified);
        assert_eq!(b.task("Dismiss").unwrap().reminder_last, Some(now));
        assert!(!showing(&b, "Snooze"));
        let hour = Some(now + Duration::minutes(60));
        assert_eq!(snoozed(&b, "Snooze"), hour);

        // Both snooze: the later one wins on both.
        let on_b = id(&b, "Snooze");
        actions::snooze(&mut a.store, snooze, 90, now).unwrap();
        actions::snooze(&mut b.store, on_b, 120, now).unwrap();
        a.sync();
        b.sync();
        a.sync();
        let later = Some(now + Duration::minutes(120));
        assert_eq!(snoozed(&a, "Snooze"), later);
        assert_eq!(snoozed(&b, "Snooze"), later);

        // Completing clears the snooze elsewhere.
        actions::set_completed(&mut a.store, snooze, true, now).unwrap();
        a.sync();
        b.sync();
        assert_eq!(snoozed(&b, "Snooze"), None);

        // A reminder that came after the dismissal stays.
        let newer = id(&a, "Newer");
        actions::dismiss(&mut a.store, &[newer], now - Duration::minutes(5)).unwrap();
        let on_b = id(&b, "Newer");
        b.store.add_notification(on_b, now, false).unwrap();
        a.sync();
        b.sync();
        assert!(showing(&b, "Newer"));

        // Dismissing doesn't bring back a task deleted elsewhere. Editing does.
        for title in ["Gone", "Edited"] {
            let on_b = id(&b, title);
            b.store.delete_task(on_b, now).unwrap();
        }
        b.sync();
        let gone = id(&a, "Gone");
        actions::dismiss(&mut a.store, &[gone], now).unwrap();
        let mut edited = a.task("Edited").unwrap();
        edited.notes = "Still needed".into();
        a.store.update_task(&mut edited).unwrap();
        a.sync();
        assert!(a.task("Gone").is_none());
        assert!(a.task("Edited").is_some());
        b.sync();
        assert!(b.task("Gone").is_none());
        assert!(b.task("Edited").is_some());
    }

    #[test]
    fn geo_becomes_a_place_with_an_arrival_reminder() {
        let store = Store::open_in_memory().unwrap();
        let list = store.ensure_list("Default list").unwrap();
        let mut task = Task::new(list, "Buy stamps");
        store.insert_task(&mut task).unwrap();
        let data = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:a\r\nLOCATION:Post Office\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        apply_geo(&store, task.id, Some((36.37, -94.2)), data).unwrap();
        let geofence = store.geofence(task.id).unwrap().unwrap();
        assert!(geofence.arrival && !geofence.departure);
        let places = store.places().unwrap();
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].name, "Post Office");
        assert_eq!(geo_of(&store, task.id).unwrap(), Some((36.37, -94.2)));

        let mut departure = geofence;
        departure.departure = true;
        store.write_geofence(task.id, Some(&departure)).unwrap();
        apply_geo(&store, task.id, Some((36.37001, -94.2)), data).unwrap();
        assert_eq!(store.places().unwrap().len(), 1);
        assert!(store.geofence(task.id).unwrap().unwrap().departure);

        apply_geo(&store, task.id, None, data).unwrap();
        assert_eq!(store.geofence(task.id).unwrap(), None);
    }
}
