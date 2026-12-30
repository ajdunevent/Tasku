use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Timelike, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::model::{
    Account, AccountKind, Alarm, Attachment, Comment, Filter, Geofence, Place, Priority,
    RepeatFrom, Tag, Task, TaskList, Timer, When,
};

pub type Result<T> = rusqlite::Result<T>;

const SCHEMA_VERSION: i64 = 11;

const MIGRATION_3: &str = "
CREATE TABLE notifications (
    task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    fired INTEGER NOT NULL
);
";

const MIGRATION_4: &str = "
CREATE TABLE filters (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    color TEXT NOT NULL DEFAULT '',
    rules TEXT NOT NULL DEFAULT '',
    sort_order INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE places (
    id INTEGER PRIMARY KEY,
    uid TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL DEFAULT '',
    address TEXT NOT NULL DEFAULT '',
    latitude REAL NOT NULL,
    longitude REAL NOT NULL,
    radius INTEGER NOT NULL DEFAULT 250
);
CREATE TABLE geofences (
    task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    place_id INTEGER NOT NULL REFERENCES places(id) ON DELETE CASCADE,
    arrival INTEGER NOT NULL DEFAULT 1,
    departure INTEGER NOT NULL DEFAULT 0
);
";

const MIGRATION_5: &str = "
CREATE TABLE timers (
    task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    estimated INTEGER NOT NULL DEFAULT 0,
    elapsed INTEGER NOT NULL DEFAULT 0,
    started INTEGER
);
CREATE TABLE comments (
    id INTEGER PRIMARY KEY,
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    message TEXT NOT NULL DEFAULT '',
    picture TEXT,
    created INTEGER NOT NULL
);
CREATE TABLE attachments (
    id INTEGER PRIMARY KEY,
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    file TEXT NOT NULL,
    size INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL
);
";

const MIGRATION_6: &str = "
ALTER TABLE notifications ADD COLUMN location INTEGER NOT NULL DEFAULT 0;
";

const MIGRATION_11: &str = "
ALTER TABLE tasks ADD COLUMN reminder_dismissed INTEGER;
";

const MIGRATION_10: &str = "
ALTER TABLE tasks ADD COLUMN discreet_title TEXT NOT NULL DEFAULT '';
";

const MIGRATION_9: &str = "
ALTER TABLE accounts ADD COLUMN certificate BLOB;
";

const MIGRATION_8: &str = "
ALTER TABLE tags ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;
ALTER TABLE places ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;
ALTER TABLE places ADD COLUMN color TEXT NOT NULL DEFAULT '';
";

const MIGRATION_7: &str = "
ALTER TABLE lists ADD COLUMN icon TEXT NOT NULL DEFAULT '';
ALTER TABLE tags ADD COLUMN icon TEXT NOT NULL DEFAULT '';
ALTER TABLE filters ADD COLUMN icon TEXT NOT NULL DEFAULT '';
ALTER TABLE places ADD COLUMN icon TEXT NOT NULL DEFAULT '';
";

const MIGRATION_1: &str = "
CREATE TABLE lists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    color TEXT NOT NULL DEFAULT '',
    sort_order INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE tasks (
    id INTEGER PRIMARY KEY,
    uid TEXT NOT NULL UNIQUE,
    list_id INTEGER NOT NULL REFERENCES lists(id) ON DELETE CASCADE,
    parent_id INTEGER REFERENCES tasks(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    priority INTEGER NOT NULL DEFAULT 2,
    due TEXT,
    start TEXT,
    recurrence TEXT,
    repeat_from INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    completed INTEGER,
    deleted INTEGER,
    collapsed INTEGER NOT NULL DEFAULT 0,
    sort_order INTEGER NOT NULL DEFAULT 0,
    reminder_last INTEGER
);
CREATE INDEX tasks_list ON tasks(list_id);
CREATE INDEX tasks_parent ON tasks(parent_id);
CREATE TABLE tags (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    color TEXT NOT NULL DEFAULT ''
);
CREATE TABLE task_tags (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, tag_id)
);
CREATE TABLE alarms (
    id INTEGER PRIMARY KEY,
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    kind INTEGER NOT NULL,
    time INTEGER NOT NULL,
    repeat INTEGER NOT NULL DEFAULT 0,
    interval INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX alarms_task ON alarms(task_id);
";

const MIGRATION_2: &str = "
CREATE TABLE accounts (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    url TEXT NOT NULL DEFAULT '',
    username TEXT NOT NULL DEFAULT '',
    goa_id TEXT NOT NULL DEFAULT '',
    home_url TEXT NOT NULL DEFAULT '',
    last_sync INTEGER,
    last_error TEXT NOT NULL DEFAULT ''
);
ALTER TABLE lists ADD COLUMN account_id INTEGER REFERENCES accounts(id) ON DELETE CASCADE;
ALTER TABLE lists ADD COLUMN remote_url TEXT;
ALTER TABLE lists ADD COLUMN remote_ctag TEXT;
ALTER TABLE lists ADD COLUMN read_only INTEGER NOT NULL DEFAULT 0;
ALTER TABLE lists ADD COLUMN rev INTEGER NOT NULL DEFAULT 1;
ALTER TABLE lists ADD COLUMN synced_rev INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN remote_href TEXT;
ALTER TABLE tasks ADD COLUMN remote_etag TEXT;
ALTER TABLE tasks ADD COLUMN remote_vtodo TEXT;
ALTER TABLE tasks ADD COLUMN rev INTEGER NOT NULL DEFAULT 1;
ALTER TABLE tasks ADD COLUMN synced_rev INTEGER NOT NULL DEFAULT 0;
CREATE INDEX tasks_href ON tasks(remote_href);
CREATE TABLE pending_deletes (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    href TEXT NOT NULL,
    etag TEXT
);
";

const TASK_COLUMNS: &str = "id, uid, list_id, parent_id, title, notes, priority, due, start, \
    recurrence, repeat_from, created, modified, completed, deleted, collapsed, sort_order, \
    reminder_last, discreet_title";

pub struct Store {
    conn: Connection,
}

/// Copies of attached files and comment pictures.
pub fn attachments_dir() -> PathBuf {
    glib::user_data_dir().join("tasku").join("attachments")
}

pub fn default_path() -> PathBuf {
    glib::user_data_dir().join("tasku").join("tasks.db")
}

fn time(value: Option<i64>) -> Option<DateTime<Utc>> {
    value.and_then(|secs| DateTime::from_timestamp(secs, 0))
}

fn task_from_row(row: &Row) -> Result<Task> {
    let when = |index: usize| -> Result<Option<When>> {
        Ok(row
            .get::<_, Option<String>>(index)?
            .as_deref()
            .and_then(When::from_storage))
    };
    Ok(Task {
        id: row.get(0)?,
        uid: row.get(1)?,
        list_id: row.get(2)?,
        parent_id: row.get(3)?,
        title: row.get(4)?,
        notes: row.get(5)?,
        priority: Priority::from_rank(row.get(6)?),
        due: when(7)?,
        start: when(8)?,
        recurrence: row.get(9)?,
        repeat_from: if row.get::<_, i64>(10)? == 1 {
            RepeatFrom::Completion
        } else {
            RepeatFrom::DueDate
        },
        created: time(row.get(11)?).unwrap_or_default(),
        modified: time(row.get(12)?).unwrap_or_default(),
        completed: time(row.get(13)?),
        deleted: time(row.get(14)?),
        collapsed: row.get(15)?,
        sort_order: row.get(16)?,
        reminder_last: time(row.get(17)?),
        discreet_title: row.get(18)?,
    })
}

impl Store {
    pub fn open_default() -> Result<Self> {
        Self::open(&default_path())
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Self::setup(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::setup(Connection::open_in_memory()?)
    }

    fn setup(conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < 1 {
            self.conn.execute_batch(MIGRATION_1)?;
        }
        if version < 2 {
            self.conn.execute_batch(MIGRATION_2)?;
        }
        if version < 3 {
            self.conn.execute_batch(MIGRATION_3)?;
        }
        if version < 4 {
            self.conn.execute_batch(MIGRATION_4)?;
        }
        if version < 5 {
            self.conn.execute_batch(MIGRATION_5)?;
        }
        if version < 6 {
            self.conn.execute_batch(MIGRATION_6)?;
        }
        if version < 7 {
            self.conn.execute_batch(MIGRATION_7)?;
        }
        if version < 8 {
            self.conn.execute_batch(MIGRATION_8)?;
        }
        if version < 9 {
            self.conn.execute_batch(MIGRATION_9)?;
        }
        if version < 10 {
            self.conn.execute_batch(MIGRATION_10)?;
        }
        if version < 11 {
            self.conn.execute_batch(MIGRATION_11)?;
        }
        if version < SCHEMA_VERSION {
            self.conn
                .pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        Ok(())
    }

    /// Keeps SQLite's page cache small, for a process that stays running.
    pub fn use_small_cache(&self) -> Result<()> {
        self.conn.pragma_update(None, "cache_size", -128)
    }

    pub fn transaction<T>(&mut self, f: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match f(self) {
            Ok(value) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    pub fn lists(&self) -> Result<Vec<TaskList>> {
        let mut statement = self.conn.prepare(
                        "SELECT id, name, color, sort_order, account_id, remote_url, read_only, icon FROM lists \
                 ORDER BY account_id IS NOT NULL, account_id, sort_order, name COLLATE NOCASE",
        )?;
        statement
            .query_map([], |row| {
                Ok(TaskList {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    sort_order: row.get(3)?,
                    account_id: row.get(4)?,
                    remote_url: row.get(5)?,
                    read_only: row.get(6)?,
                    icon: row.get(7)?,
                })
            })?
            .collect()
    }

    pub fn add_list(&self, name: &str, color: &str) -> Result<i64> {
        self.add_list_in(None, name, color)
    }

    /// A list in `account`, made on the server at the next sync.
    pub fn add_list_in(&self, account: Option<i64>, name: &str, color: &str) -> Result<i64> {
        let order: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM lists",
            [],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO lists (name, color, sort_order, account_id) VALUES (?1, ?2, ?3, ?4)",
            params![name, color, order, account],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_list(&self, list: &TaskList) -> Result<()> {
        self.conn.execute(
            "UPDATE lists SET name = ?2, color = ?3, sort_order = ?4, icon = ?5, rev = rev + 1 \
             WHERE id = ?1",
            params![list.id, list.name, list.color, list.sort_order, list.icon],
        )?;
        Ok(())
    }

    /// Deletes the list and its tasks; a synced list is deleted from the
    /// server at the next sync.
    pub fn delete_list(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO pending_deletes (account_id, href) \
             SELECT account_id, remote_url FROM lists \
             WHERE id = ?1 AND account_id IS NOT NULL AND remote_url IS NOT NULL",
            params![id],
        )?;
        self.conn
            .execute("DELETE FROM lists WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Empties every table.
    pub fn delete_all(&mut self) -> Result<Vec<i64>> {
        let accounts: Vec<i64> = self.accounts()?.iter().map(|account| account.id).collect();
        self.transaction(|store| {
            store.conn.execute_batch(
                "DELETE FROM notifications; DELETE FROM timers; DELETE FROM comments; \
                 DELETE FROM attachments; DELETE FROM geofences; DELETE FROM places; \
                 DELETE FROM filters; DELETE FROM alarms; DELETE FROM task_tags; \
                 DELETE FROM tags; DELETE FROM tasks; DELETE FROM lists; \
                 DELETE FROM pending_deletes; DELETE FROM accounts;",
            )
        })?;
        Ok(accounts)
    }

    pub fn ensure_list(&self, default_name: &str) -> Result<i64> {
        let existing: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM lists WHERE account_id IS NULL ORDER BY sort_order, id LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match existing {
            Some(id) => Ok(id),
            None => self.add_list(default_name, ""),
        }
    }

    pub fn tasks(&self) -> Result<Vec<Task>> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM tasks WHERE deleted IS NULL"
        ))?;
        statement.query_map([], task_from_row)?.collect()
    }

    pub fn task(&self, id: i64) -> Result<Option<Task>> {
        self.conn
            .query_row(
                &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"),
                params![id],
                task_from_row,
            )
            .optional()
    }

    pub fn insert_task(&self, task: &mut Task) -> Result<i64> {
        self.conn.execute(
            &format!(
                "INSERT INTO tasks ({TASK_COLUMNS}) VALUES \
                 (NULL, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)"
            ),
            params![
                task.uid,
                task.list_id,
                task.parent_id,
                task.title,
                task.notes,
                task.priority.rank(),
                task.due.map(|w| w.to_storage()),
                task.start.map(|w| w.to_storage()),
                task.recurrence,
                (task.repeat_from == RepeatFrom::Completion) as i64,
                task.created.timestamp(),
                task.modified.timestamp(),
                task.completed.map(|t| t.timestamp()),
                task.deleted.map(|t| t.timestamp()),
                task.collapsed,
                task.sort_order,
                task.reminder_last.map(|t| t.timestamp()),
                task.discreet_title,
            ],
        )?;
        task.id = self.conn.last_insert_rowid();
        Ok(task.id)
    }

    /// Saves a change made on the device, for the next sync to send.
    pub fn update_task(&self, task: &mut Task) -> Result<()> {
        task.modified = Utc::now().with_nanosecond(0).unwrap_or_default();
        self.write_task(task)?;
        self.touch(task.id)
    }

    /// Marks the task changed for sync.
    pub fn touch(&self, id: i64) -> Result<()> {
        self.conn
            .execute("UPDATE tasks SET rev = rev + 1 WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Saves without touching `modified`, for bookkeeping such as reminders.
    pub fn write_task(&self, task: &Task) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET uid = ?2, list_id = ?3, parent_id = ?4, title = ?5, notes = ?6, \
             priority = ?7, due = ?8, start = ?9, recurrence = ?10, repeat_from = ?11, \
             created = ?12, modified = ?13, completed = ?14, deleted = ?15, collapsed = ?16, \
             sort_order = ?17, reminder_last = ?18, discreet_title = ?19 WHERE id = ?1",
            params![
                task.id,
                task.uid,
                task.list_id,
                task.parent_id,
                task.title,
                task.notes,
                task.priority.rank(),
                task.due.map(|w| w.to_storage()),
                task.start.map(|w| w.to_storage()),
                task.recurrence,
                (task.repeat_from == RepeatFrom::Completion) as i64,
                task.created.timestamp(),
                task.modified.timestamp(),
                task.completed.map(|t| t.timestamp()),
                task.deleted.map(|t| t.timestamp()),
                task.collapsed,
                task.sort_order,
                task.reminder_last.map(|t| t.timestamp()),
                task.discreet_title,
            ],
        )?;
        Ok(())
    }

    /// The task and all its subtasks, deepest last.
    pub fn with_descendants(&self, id: i64) -> Result<Vec<i64>> {
        let mut statement = self.conn.prepare(
            "WITH RECURSIVE tree(id) AS (SELECT ?1 UNION ALL \
             SELECT tasks.id FROM tasks JOIN tree ON tasks.parent_id = tree.id) \
             SELECT id FROM tree",
        )?;
        statement
            .query_map(params![id], |row| row.get(0))?
            .collect()
    }

    pub fn ancestors(&self, id: i64) -> Result<Vec<i64>> {
        let mut statement = self.conn.prepare(
            "WITH RECURSIVE up(id) AS (SELECT parent_id FROM tasks WHERE id = ?1 UNION ALL \
             SELECT tasks.parent_id FROM tasks JOIN up ON tasks.id = up.id) \
             SELECT id FROM up WHERE id IS NOT NULL",
        )?;
        statement
            .query_map(params![id], |row| row.get(0))?
            .collect()
    }

    /// Marks deleted, with subtasks. Undone with `restore`.
    pub fn delete_task(&self, id: i64, when: DateTime<Utc>) -> Result<Vec<i64>> {
        let ids = self.with_descendants(id)?;
        for id in &ids {
            self.conn.execute(
                "UPDATE tasks SET deleted = ?2, modified = ?2, rev = rev + 1 \
                 WHERE id = ?1 AND deleted IS NULL",
                params![id, when.timestamp()],
            )?;
        }
        Ok(ids)
    }

    pub fn restore(&self, ids: &[i64]) -> Result<()> {
        for id in ids {
            self.conn.execute(
                "UPDATE tasks SET deleted = NULL, rev = rev + 1 WHERE id = ?1",
                params![id],
            )?;
        }
        Ok(())
    }

    pub fn purge_deleted(&self, before: DateTime<Utc>) -> Result<usize> {
        self.conn.execute(
            "DELETE FROM tasks WHERE deleted IS NOT NULL AND deleted < ?1 AND remote_href IS NULL",
            params![before.timestamp()],
        )
    }

    pub fn edge_order(&self, list_id: i64, parent_id: Option<i64>, top: bool) -> Result<i64> {
        let sql = if top {
            "SELECT COALESCE(MIN(sort_order), 1) - 1 FROM tasks \
             WHERE list_id = ?1 AND parent_id IS ?2 AND deleted IS NULL"
        } else {
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM tasks \
             WHERE list_id = ?1 AND parent_id IS ?2 AND deleted IS NULL"
        };
        self.conn
            .query_row(sql, params![list_id, parent_id], |row| row.get(0))
    }

    pub fn tags(&self) -> Result<Vec<Tag>> {
        let mut statement = self.conn.prepare(
            "SELECT id, name, color, icon FROM tags ORDER BY sort_order, name COLLATE NOCASE",
        )?;
        statement
            .query_map([], |row| {
                Ok(Tag {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    icon: row.get(3)?,
                })
            })?
            .collect()
    }

    pub fn update_tag(&self, tag: &Tag) -> Result<()> {
        self.conn.execute(
            "UPDATE tags SET name = ?2, color = ?3, icon = ?4 WHERE id = ?1",
            params![tag.id, tag.name, tag.color, tag.icon],
        )?;
        Ok(())
    }

    pub fn delete_tag(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM tags WHERE id = ?1", params![id])?;
        Ok(())
    }

    fn tag_id(&self, name: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT OR IGNORE INTO tags (name) VALUES (?1)",
            params![name],
        )?;
        self.conn.query_row(
            "SELECT id FROM tags WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )
    }

    pub fn task_tags(&self) -> Result<HashMap<i64, Vec<i64>>> {
        let mut statement = self.conn.prepare("SELECT task_id, tag_id FROM task_tags")?;
        let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
        for pair in statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))? {
            let (task, tag) = pair?;
            map.entry(task).or_default().push(tag);
        }
        Ok(map)
    }

    pub fn tags_of(&self, task_id: i64) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare(
            "SELECT tags.name FROM tags JOIN task_tags ON task_tags.tag_id = tags.id \
             WHERE task_tags.task_id = ?1 ORDER BY tags.name COLLATE NOCASE",
        )?;
        statement
            .query_map(params![task_id], |row| row.get(0))?
            .collect()
    }

    pub fn set_tags(&self, task_id: i64, names: &[String]) -> Result<()> {
        self.touch(task_id)?;
        self.conn
            .execute("DELETE FROM task_tags WHERE task_id = ?1", params![task_id])?;
        for name in names {
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let tag = self.tag_id(name)?;
            self.conn.execute(
                "INSERT OR IGNORE INTO task_tags (task_id, tag_id) VALUES (?1, ?2)",
                params![task_id, tag],
            )?;
        }
        Ok(())
    }

    pub fn alarms_of(&self, task_id: i64) -> Result<Vec<Alarm>> {
        let mut statement = self
            .conn
            .prepare("SELECT id, kind, time, repeat, interval FROM alarms WHERE task_id = ?1")?;
        let mut alarms: Vec<Alarm> = statement
            .query_map(params![task_id], alarm_from_row)?
            .filter_map(|alarm| alarm.transpose())
            .collect::<Result<_>>()?;
        alarms.sort_by_key(Alarm::sort_key);
        Ok(alarms)
    }

    pub fn alarms(&self) -> Result<HashMap<i64, Vec<Alarm>>> {
        let mut statement = self
            .conn
            .prepare("SELECT id, kind, time, repeat, interval, task_id FROM alarms")?;
        let mut map: HashMap<i64, Vec<Alarm>> = HashMap::new();
        let rows = statement.query_map([], |row| Ok((alarm_from_row(row)?, row.get(5)?)))?;
        for row in rows {
            let (alarm, task): (Option<Alarm>, i64) = row?;
            if let Some(alarm) = alarm {
                map.entry(task).or_default().push(alarm);
            }
        }
        Ok(map)
    }

    pub fn set_alarms(&self, task_id: i64, alarms: &[Alarm]) -> Result<()> {
        self.touch(task_id)?;
        self.conn
            .execute("DELETE FROM alarms WHERE task_id = ?1", params![task_id])?;
        for alarm in alarms {
            self.add_alarm(task_id, alarm)?;
        }
        Ok(())
    }

    pub fn add_alarm(&self, task_id: i64, alarm: &Alarm) -> Result<i64> {
        let (kind, time) = alarm.to_columns();
        self.conn.execute(
            "INSERT INTO alarms (task_id, kind, time, repeat, interval) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![task_id, kind, time, alarm.repeat, alarm.interval],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn delete_alarm(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM alarms WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn clear_snoozes(&self, task_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM alarms WHERE task_id = ?1 AND kind = 4",
            params![task_id],
        )?;
        Ok(())
    }

    pub fn notifications(&self) -> Result<Vec<Notification>> {
        let mut statement = self.conn.prepare(
            "SELECT task_id, fired, location FROM notifications ORDER BY fired, task_id",
        )?;
        statement
            .query_map([], |row| {
                Ok(Notification {
                    task_id: row.get(0)?,
                    fired: time(Some(row.get(1)?)).unwrap_or_default(),
                    location: row.get(2)?,
                })
            })?
            .collect()
    }

    pub fn add_notification(
        &self,
        task_id: i64,
        fired: DateTime<Utc>,
        location: bool,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO notifications (task_id, fired, location) VALUES (?1, ?2, ?3)",
            params![task_id, fired.timestamp(), location],
        )?;
        Ok(())
    }

    pub fn remove_notification(&self, task_id: i64) -> Result<bool> {
        let removed = self.conn.execute(
            "DELETE FROM notifications WHERE task_id = ?1",
            params![task_id],
        )?;
        Ok(removed > 0)
    }

    /// When a reminder was last dismissed or snoozed, on any device. Kept out
    /// of `Task` so that saving an older copy can't undo it.
    pub fn dismissed(&self, task_id: i64) -> Result<Option<DateTime<Utc>>> {
        self.conn
            .query_row(
                "SELECT reminder_dismissed FROM tasks WHERE id = ?1",
                params![task_id],
                |row| row.get(0),
            )
            .map(time)
    }

    /// Only ever moves forward.
    pub fn set_dismissed(&self, task_id: i64, at: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET reminder_dismissed = ?2 \
             WHERE id = ?1 AND (reminder_dismissed IS NULL OR reminder_dismissed < ?2)",
            params![task_id, at.timestamp()],
        )?;
        Ok(())
    }

    pub fn prune_notifications(&self) -> Result<usize> {
        self.conn.execute(
            "DELETE FROM notifications WHERE task_id IN \
             (SELECT id FROM tasks WHERE completed IS NOT NULL OR deleted IS NOT NULL)",
            [],
        )
    }
}

impl Store {
    pub fn filters(&self) -> Result<Vec<Filter>> {
        let mut statement = self.conn.prepare(
            "SELECT id, name, color, rules, sort_order, icon FROM filters \
             ORDER BY sort_order, name COLLATE NOCASE",
        )?;
        statement
            .query_map([], |row| {
                Ok(Filter {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    rules: Filter::decode_rules(&row.get::<_, String>(3)?),
                    sort_order: row.get(4)?,
                    icon: row.get(5)?,
                })
            })?
            .collect()
    }

    pub fn add_filter(&self, filter: &Filter) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO filters (name, color, rules, icon, sort_order) VALUES (?1, ?2, ?3, ?4, \
             (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM filters))",
            params![
                filter.name,
                filter.color,
                Filter::encode_rules(&filter.rules),
                filter.icon
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_filter(&self, filter: &Filter) -> Result<()> {
        self.conn.execute(
            "UPDATE filters SET name = ?2, color = ?3, rules = ?4, icon = ?5 WHERE id = ?1",
            params![
                filter.id,
                filter.name,
                filter.color,
                Filter::encode_rules(&filter.rules),
                filter.icon
            ],
        )?;
        Ok(())
    }

    pub fn delete_filter(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM filters WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn places(&self) -> Result<Vec<Place>> {
        let mut statement = self.conn.prepare(
            "SELECT id, uid, name, address, latitude, longitude, radius, icon, color FROM places \
             ORDER BY sort_order, name COLLATE NOCASE",
        )?;
        statement
            .query_map([], |row| {
                Ok(Place {
                    id: row.get(0)?,
                    uid: row.get(1)?,
                    name: row.get(2)?,
                    address: row.get(3)?,
                    latitude: row.get(4)?,
                    longitude: row.get(5)?,
                    radius: row.get(6)?,
                    icon: row.get(7)?,
                    color: row.get(8)?,
                })
            })?
            .collect()
    }

    /// Reuses a place at the same spot.
    pub fn save_place(&self, place: &Place) -> Result<i64> {
        if place.id > 0 {
            self.conn.execute(
                "UPDATE places SET name = ?2, address = ?3, latitude = ?4, longitude = ?5, radius = ?6, \
                 icon = ?7, color = ?8 WHERE id = ?1",
                params![
                    place.id,
                    place.name,
                    place.address,
                    place.latitude,
                    place.longitude,
                    place.radius,
                    place.icon,
                    place.color
                ],
            )?;
            return Ok(place.id);
        }
        if let Some(existing) = self
            .places()?
            .into_iter()
            .find(|existing| existing.is_at(place.latitude, place.longitude))
        {
            return Ok(existing.id);
        }
        self.conn.execute(
            "INSERT INTO places (uid, name, address, latitude, longitude, radius, icon, color) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                place.uid,
                place.name,
                place.address,
                place.latitude,
                place.longitude,
                place.radius,
                place.icon,
                place.color
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn delete_place(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM places WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn geofences(&self) -> Result<HashMap<i64, Geofence>> {
        let mut statement = self
            .conn
            .prepare("SELECT task_id, place_id, arrival, departure FROM geofences")?;
        statement
            .query_map([], |row| {
                let geofence = Geofence {
                    task_id: row.get(0)?,
                    place_id: row.get(1)?,
                    arrival: row.get(2)?,
                    departure: row.get(3)?,
                };
                Ok((geofence.task_id, geofence))
            })?
            .collect()
    }

    pub fn geofence(&self, task_id: i64) -> Result<Option<Geofence>> {
        self.conn
            .query_row(
                "SELECT task_id, place_id, arrival, departure FROM geofences WHERE task_id = ?1",
                params![task_id],
                |row| {
                    Ok(Geofence {
                        task_id: row.get(0)?,
                        place_id: row.get(1)?,
                        arrival: row.get(2)?,
                        departure: row.get(3)?,
                    })
                },
            )
            .optional()
    }

    /// Writes without touching the task, for sync.
    pub fn write_geofence(&self, task_id: i64, geofence: Option<&Geofence>) -> Result<()> {
        match geofence {
            Some(geofence) => self.conn.execute(
                "INSERT OR REPLACE INTO geofences (task_id, place_id, arrival, departure) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    task_id,
                    geofence.place_id,
                    geofence.arrival,
                    geofence.departure
                ],
            )?,
            None => self
                .conn
                .execute("DELETE FROM geofences WHERE task_id = ?1", params![task_id])?,
        };
        Ok(())
    }

    pub fn set_geofence(&self, task_id: i64, geofence: Option<&Geofence>) -> Result<()> {
        self.write_geofence(task_id, geofence)?;
        self.touch(task_id)
    }
}

impl Store {
    pub fn timers(&self) -> Result<HashMap<i64, Timer>> {
        let mut statement = self
            .conn
            .prepare("SELECT task_id, estimated, elapsed, started FROM timers")?;
        statement
            .query_map([], |row| {
                let timer = timer_from_row(row)?;
                Ok((timer.task_id, timer))
            })?
            .collect()
    }

    pub fn timer(&self, task_id: i64) -> Result<Timer> {
        Ok(self
            .conn
            .query_row(
                "SELECT task_id, estimated, elapsed, started FROM timers WHERE task_id = ?1",
                params![task_id],
                timer_from_row,
            )
            .optional()?
            .unwrap_or(Timer {
                task_id,
                ..Timer::default()
            }))
    }

    pub fn set_timer(&self, timer: &Timer) -> Result<()> {
        if timer.is_empty() {
            self.conn.execute(
                "DELETE FROM timers WHERE task_id = ?1",
                params![timer.task_id],
            )?;
        } else {
            self.conn.execute(
                "INSERT OR REPLACE INTO timers (task_id, estimated, elapsed, started) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    timer.task_id,
                    timer.estimated_seconds,
                    timer.elapsed_seconds,
                    timer.started.map(|t| t.timestamp())
                ],
            )?;
        }
        Ok(())
    }

    pub fn comments_of(&self, task_id: i64) -> Result<Vec<Comment>> {
        let mut statement = self.conn.prepare(
            "SELECT id, task_id, message, picture, created FROM comments \
             WHERE task_id = ?1 ORDER BY created, id",
        )?;
        statement
            .query_map(params![task_id], |row| {
                Ok(Comment {
                    id: row.get(0)?,
                    task_id: row.get(1)?,
                    message: row.get(2)?,
                    picture: row.get(3)?,
                    created: time(Some(row.get(4)?)).unwrap_or_default(),
                })
            })?
            .collect()
    }

    pub fn add_comment(&self, comment: &Comment) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO comments (task_id, message, picture, created) VALUES (?1, ?2, ?3, ?4)",
            params![
                comment.task_id,
                comment.message,
                comment.picture,
                comment.created.timestamp()
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn delete_comment(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM comments WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn attachments_of(&self, task_id: i64) -> Result<Vec<Attachment>> {
        let mut statement = self.conn.prepare(
            "SELECT id, task_id, name, file, size, created FROM attachments \
             WHERE task_id = ?1 ORDER BY created, id",
        )?;
        statement
            .query_map(params![task_id], |row| {
                Ok(Attachment {
                    id: row.get(0)?,
                    task_id: row.get(1)?,
                    name: row.get(2)?,
                    file: row.get(3)?,
                    size: row.get(4)?,
                    created: time(Some(row.get(5)?)).unwrap_or_default(),
                })
            })?
            .collect()
    }

    pub fn add_attachment(&self, attachment: &Attachment) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO attachments (task_id, name, file, size, created) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                attachment.task_id,
                attachment.name,
                attachment.file,
                attachment.size,
                attachment.created.timestamp()
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn delete_attachment(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM attachments WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Files in the attachments folder that a row still names.
    pub fn attachment_files(&self) -> Result<std::collections::HashSet<String>> {
        let mut statement = self.conn.prepare(
            "SELECT file FROM attachments UNION SELECT picture FROM comments WHERE picture IS NOT NULL",
        )?;
        statement.query_map([], |row| row.get(0))?.collect()
    }
}

fn timer_from_row(row: &Row) -> Result<Timer> {
    Ok(Timer {
        task_id: row.get(0)?,
        estimated_seconds: row.get(1)?,
        elapsed_seconds: row.get(2)?,
        started: time(row.get(3)?),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Notification {
    pub task_id: i64,
    pub fired: DateTime<Utc>,
    /// Fired by a place rather than a time.
    pub location: bool,
}

/// What the last sync knows about a task's copy on the server.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Remote {
    pub href: Option<String>,
    pub etag: Option<String>,
    /// The object as last read from or written to the server.
    pub vtodo: Option<String>,
    pub rev: i64,
    pub synced_rev: i64,
}

impl Remote {
    pub fn is_dirty(&self) -> bool {
        self.rev != self.synced_rev
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PendingDelete {
    pub id: i64,
    pub href: String,
    pub etag: Option<String>,
}

fn account_from_row(row: &Row) -> Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        kind: AccountKind::parse(&row.get::<_, String>(1)?),
        name: row.get(2)?,
        url: row.get(3)?,
        username: row.get(4)?,
        goa_id: row.get(5)?,
        home_url: row.get(6)?,
        last_sync: time(row.get(7)?),
        last_error: row.get(8)?,
        certificate: row.get(9)?,
    })
}

const ACCOUNT_COLUMNS: &str =
    "id, kind, name, url, username, goa_id, home_url, last_sync, last_error, certificate";

impl Store {
    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {ACCOUNT_COLUMNS} FROM accounts ORDER BY id"
        ))?;
        statement.query_map([], account_from_row)?.collect()
    }

    pub fn account(&self, id: i64) -> Result<Option<Account>> {
        self.conn
            .query_row(
                &format!("SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE id = ?1"),
                params![id],
                account_from_row,
            )
            .optional()
    }

    pub fn add_account(&self, account: &Account) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO accounts (kind, name, url, username, goa_id, home_url, certificate) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                account.kind.as_str(),
                account.name,
                account.url,
                account.username,
                account.goa_id,
                account.home_url,
                account.certificate
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Removes the account and, with it, its lists and tasks on the device.
    /// Deletes every list that belongs to no account, with its tasks.
    pub fn delete_local_lists(&self) -> Result<()> {
        self.conn
            .execute("DELETE FROM lists WHERE account_id IS NULL", [])?;
        Ok(())
    }

    pub fn delete_account(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM accounts WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Stores the sidebar order of `ids` without marking lists for sync.
    pub fn set_sidebar_order(&self, kind: SidebarKind, ids: &[i64]) -> Result<()> {
        let table = match kind {
            SidebarKind::List => "lists",
            SidebarKind::Filter => "filters",
            SidebarKind::Tag => "tags",
            SidebarKind::Place => "places",
        };
        let tx = self.conn.unchecked_transaction()?;
        for (order, id) in ids.iter().enumerate() {
            tx.execute(
                &format!("UPDATE {table} SET sort_order = ?2 WHERE id = ?1"),
                params![id, order as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_account_name(&self, id: i64, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET name = ?2 WHERE id = ?1",
            params![id, name],
        )?;
        Ok(())
    }

    pub fn set_account_home(&self, id: i64, home: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET home_url = ?2 WHERE id = ?1",
            params![id, home],
        )?;
        Ok(())
    }

    /// Trusts `certificate` for the account and clears its last error.
    pub fn set_account_certificate(&self, id: i64, certificate: &[u8]) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET certificate = ?2, last_error = '' WHERE id = ?1",
            params![id, certificate],
        )?;
        Ok(())
    }

    pub fn set_account_result(&self, id: i64, when: DateTime<Utc>, error: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET last_sync = ?2, last_error = ?3 WHERE id = ?1",
            params![id, when.timestamp(), error],
        )?;
        Ok(())
    }

    /// The ctag the list had when it was last read, and whether its name or
    /// color changed since.
    pub fn list_sync_state(&self, id: i64) -> Result<(Option<String>, bool)> {
        self.conn.query_row(
            "SELECT remote_ctag, rev != synced_rev FROM lists WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    pub fn set_list_remote(&self, id: i64, url: &str, read_only: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE lists SET remote_url = ?2, read_only = ?3 WHERE id = ?1",
            params![id, url, read_only],
        )?;
        Ok(())
    }

    /// The list as the server has it, not to be sent back.
    pub fn set_list_from_remote(&self, id: i64, name: &str, color: &str, icon: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE lists SET name = ?2, color = ?3, icon = ?4, synced_rev = rev WHERE id = ?1",
            params![id, name, color, icon],
        )?;
        Ok(())
    }

    pub fn set_list_synced(&self, id: i64, ctag: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE lists SET remote_ctag = ?2, synced_rev = rev WHERE id = ?1",
            params![id, ctag],
        )?;
        Ok(())
    }

    pub fn add_remote_list(
        &self,
        account: i64,
        url: &str,
        name: &str,
        color: &str,
        icon: &str,
        read_only: bool,
    ) -> Result<i64> {
        let id = self.add_list_in(Some(account), name, color)?;
        self.conn.execute(
            "UPDATE lists SET remote_url = ?2, read_only = ?3, icon = ?4, synced_rev = rev \
             WHERE id = ?1",
            params![id, url, read_only, icon],
        )?;
        Ok(id)
    }

    /// Deletes a list the server no longer has, without deleting it there.
    pub fn forget_list(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM lists WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Every task in the list, deleted ones included.
    pub fn tasks_in_list(&self, list_id: i64) -> Result<Vec<(Task, Remote)>> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {TASK_COLUMNS}, remote_href, remote_etag, remote_vtodo, rev, synced_rev \
             FROM tasks WHERE list_id = ?1"
        ))?;
        statement
            .query_map(params![list_id], |row| {
                Ok((
                    task_from_row(row)?,
                    Remote {
                        href: row.get(19)?,
                        etag: row.get(20)?,
                        vtodo: row.get(21)?,
                        rev: row.get(22)?,
                        synced_rev: row.get(23)?,
                    },
                ))
            })?
            .collect()
    }

    pub fn remote_of(&self, task_id: i64) -> Result<Remote> {
        self.conn.query_row(
            "SELECT remote_href, remote_etag, remote_vtodo, rev, synced_rev FROM tasks WHERE id = ?1",
            params![task_id],
            |row| {
                Ok(Remote {
                    href: row.get(0)?,
                    etag: row.get(1)?,
                    vtodo: row.get(2)?,
                    rev: row.get(3)?,
                    synced_rev: row.get(4)?,
                })
            },
        )
    }

    /// Records the server copy. `synced_rev` is the change it reflects.
    pub fn set_remote(
        &self,
        task_id: i64,
        href: Option<&str>,
        etag: Option<&str>,
        vtodo: Option<&str>,
        synced_rev: i64,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET remote_href = ?2, remote_etag = ?3, remote_vtodo = ?4, synced_rev = ?5 WHERE id = ?1",
            params![task_id, href, etag, vtodo, synced_rev],
        )?;
        Ok(())
    }

    /// Marks the task's current state as what the server has.
    pub fn mark_synced(&self, task_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET synced_rev = rev WHERE id = ?1",
            params![task_id],
        )?;
        Ok(())
    }

    pub fn task_by_uid(&self, uid: &str) -> Result<Option<Task>> {
        self.conn
            .query_row(
                &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE uid = ?1"),
                params![uid],
                task_from_row,
            )
            .optional()
    }

    /// Removes a task for good, its subtasks moving up a level.
    pub fn purge_task(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET parent_id = (SELECT parent_id FROM tasks WHERE id = ?1) WHERE parent_id = ?1",
            params![id],
        )?;
        self.conn
            .execute("DELETE FROM tasks WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn pending_deletes(&self, account: i64) -> Result<Vec<PendingDelete>> {
        let mut statement = self
            .conn
            .prepare("SELECT id, href, etag FROM pending_deletes WHERE account_id = ?1")?;
        statement
            .query_map(params![account], |row| {
                Ok(PendingDelete {
                    id: row.get(0)?,
                    href: row.get(1)?,
                    etag: row.get(2)?,
                })
            })?
            .collect()
    }

    pub fn add_pending_delete(&self, account: i64, href: &str, etag: Option<&str>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO pending_deletes (account_id, href, etag) VALUES (?1, ?2, ?3)",
            params![account, href, etag],
        )?;
        Ok(())
    }

    pub fn remove_pending_delete(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM pending_deletes WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// A task made from the server's copy, already in sync.
    pub fn insert_synced_task(&self, task: &mut Task) -> Result<i64> {
        let id = self.insert_task(task)?;
        self.mark_synced(id)?;
        Ok(id)
    }
}

fn alarm_from_row(row: &Row) -> Result<Option<Alarm>> {
    let kind = Alarm::kind_from_columns(row.get(1)?, row.get(2)?);
    Ok(kind.map(|kind| Alarm {
        id: row.get(0).unwrap_or_default(),
        kind,
        repeat: row.get(3).unwrap_or_default(),
        interval: row.get(4).unwrap_or_default(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AlarmKind;

    #[test]
    fn sidebar_order_sticks_without_marking_lists() {
        let store = Store::open_in_memory().unwrap();
        let a = store.add_list("Alpha", "").unwrap();
        let b = store.add_list("Bravo", "").unwrap();
        let revs = |store: &Store| -> Vec<i64> {
            store
                .conn
                .prepare("SELECT rev FROM lists ORDER BY id")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        let before = revs(&store);
        store.set_sidebar_order(SidebarKind::List, &[b, a]).unwrap();
        let names: Vec<i64> = store.lists().unwrap().iter().map(|l| l.id).collect();
        assert_eq!(names, vec![b, a]);
        assert_eq!(revs(&store), before);

        let mut first = Place::new("First", 1.0, 2.0);
        first.color = "#e01b24".into();
        let first = store.save_place(&first).unwrap();
        let second = store.save_place(&Place::new("Second", 3.0, 4.0)).unwrap();
        store
            .set_sidebar_order(SidebarKind::Place, &[second, first])
            .unwrap();
        let places = store.places().unwrap();
        assert_eq!(
            places.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec![second, first]
        );
        assert_eq!(places[1].color, "#e01b24");
    }

    #[test]
    fn tasks_round_trip() {
        let store = Store::open_in_memory().unwrap();
        let list = store.ensure_list("Default list").unwrap();
        assert_eq!(store.ensure_list("Other").unwrap(), list);
        let mut task = Task::new(list, "Buy milk");
        task.due = When::from_storage("2026-12-20");
        task.recurrence = Some("FREQ=WEEKLY".into());
        store.insert_task(&mut task).unwrap();
        let loaded = store.task(task.id).unwrap().unwrap();
        assert_eq!(loaded, task);
    }

    #[test]
    fn delete_takes_subtasks_and_restores() {
        let store = Store::open_in_memory().unwrap();
        let list = store.ensure_list("Default list").unwrap();
        let mut parent = Task::new(list, "Parent");
        store.insert_task(&mut parent).unwrap();
        let mut child = Task::new(list, "Child");
        child.parent_id = Some(parent.id);
        store.insert_task(&mut child).unwrap();
        let mut grandchild = Task::new(list, "Grandchild");
        grandchild.parent_id = Some(child.id);
        store.insert_task(&mut grandchild).unwrap();

        assert_eq!(
            store.ancestors(grandchild.id).unwrap(),
            vec![child.id, parent.id]
        );
        let deleted = store.delete_task(parent.id, Utc::now()).unwrap();
        assert_eq!(deleted.len(), 3);
        assert!(store.tasks().unwrap().is_empty());
        store.restore(&deleted).unwrap();
        assert_eq!(store.tasks().unwrap().len(), 3);
    }

    #[test]
    fn tags_and_alarms() {
        let store = Store::open_in_memory().unwrap();
        let list = store.ensure_list("Default list").unwrap();
        let mut task = Task::new(list, "Call");
        store.insert_task(&mut task).unwrap();
        store
            .set_tags(task.id, &["Home".into(), "phone".into(), " ".into()])
            .unwrap();
        assert_eq!(store.tags_of(task.id).unwrap(), vec!["Home", "phone"]);
        store.set_tags(task.id, &["home".into()]).unwrap();
        assert_eq!(store.tags_of(task.id).unwrap(), vec!["Home"]);

        store
            .set_alarms(task.id, &[Alarm::when_overdue(), Alarm::when_due()])
            .unwrap();
        let alarms = store.alarms_of(task.id).unwrap();
        assert_eq!(alarms.len(), 2);
        assert_eq!(alarms[0].kind, AlarmKind::Due(0));
        assert!(alarms[1].same(&Alarm::when_overdue()));
    }

    #[test]
    fn delete_all_empties_everything() {
        let mut store = Store::open_in_memory().unwrap();
        let list = store.ensure_list("Default list").unwrap();
        let mut task = Task::new(list, "Gone");
        store.insert_task(&mut task).unwrap();
        store.set_tags(task.id, &["x".into()]).unwrap();
        store.delete_all().unwrap();
        assert!(store.tasks().unwrap().is_empty());
        assert!(store.lists().unwrap().is_empty());
        assert!(store.tags().unwrap().is_empty());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarKind {
    List,
    Filter,
    Tag,
    Place,
}
