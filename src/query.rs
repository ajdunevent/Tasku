use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Local, NaiveDate, Utc};

use crate::model::{Filter, FilterContext, Place, Priority, Tag, Task, TaskList, When};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum View {
    MyTasks,
    Today,
    Recent,
    List(i64),
    Tag(i64),
    Filter(i64),
    Place(i64),
    Snoozed,
    Timers,
    Notifications,
}

impl View {
    pub fn to_key(self) -> String {
        match self {
            Self::MyTasks => "my-tasks".into(),
            Self::Today => "today".into(),
            Self::Recent => "recent".into(),
            Self::List(id) => format!("list:{id}"),
            Self::Tag(id) => format!("tag:{id}"),
            Self::Filter(id) => format!("filter:{id}"),
            Self::Place(id) => format!("place:{id}"),
            Self::Snoozed => "snoozed".into(),
            Self::Timers => "timers".into(),
            Self::Notifications => "notifications".into(),
        }
    }

    pub fn from_key(key: &str) -> Self {
        let id = |prefix: &str| key.strip_prefix(prefix)?.parse::<i64>().ok();
        match key {
            "today" => Self::Today,
            "recent" => Self::Recent,
            "snoozed" => Self::Snoozed,
            "timers" => Self::Timers,
            "notifications" => Self::Notifications,
            _ => {
                if let Some(id) = id("list:") {
                    Self::List(id)
                } else if let Some(id) = id("tag:") {
                    Self::Tag(id)
                } else if let Some(id) = id("filter:") {
                    Self::Filter(id)
                } else if let Some(id) = id("place:") {
                    Self::Place(id)
                } else {
                    Self::MyTasks
                }
            }
        }
    }

    pub fn is_fixed_order(self) -> bool {
        self == Self::Recent
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortMode {
    Smart,
    Due,
    Start,
    Priority,
    Title,
    Modified,
    Created,
    Manual,
    /// Completion time, for completed tasks only.
    Completed,
}

impl SortMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Smart => "smart",
            Self::Due => "due",
            Self::Start => "start",
            Self::Priority => "priority",
            Self::Title => "title",
            Self::Modified => "modified",
            Self::Created => "created",
            Self::Manual => "manual",
            Self::Completed => "completed",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "smart" => Self::Smart,
            "start" => Self::Start,
            "priority" => Self::Priority,
            "title" => Self::Title,
            "modified" => Self::Modified,
            "created" => Self::Created,
            "manual" => Self::Manual,
            "completed" => Self::Completed,
            _ => Self::Due,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupMode {
    None,
    Due,
    Start,
    Priority,
    List,
    Modified,
    Created,
}

impl GroupMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Due => "due",
            Self::Start => "start",
            Self::Priority => "priority",
            Self::List => "list",
            Self::Modified => "modified",
            Self::Created => "created",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "none" => Self::None,
            "start" => Self::Start,
            "priority" => Self::Priority,
            "list" => Self::List,
            "modified" => Self::Modified,
            "created" => Self::Created,
            _ => Self::Due,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub sort: SortMode,
    pub ascending: bool,
    pub group: GroupMode,
    pub show_completed: bool,
    pub show_hidden: bool,
    pub completed_expanded: bool,
    pub subtask_sort: SortMode,
    pub subtask_ascending: bool,
    pub completed_sort: SortMode,
    pub completed_ascending: bool,
    pub show_completed_subtasks: bool,
    pub completed_at_bottom: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            sort: SortMode::Due,
            ascending: true,
            group: GroupMode::Due,
            show_completed: true,
            show_hidden: true,
            completed_expanded: false,
            subtask_sort: SortMode::Manual,
            subtask_ascending: true,
            completed_sort: SortMode::Completed,
            completed_ascending: true,
            show_completed_subtasks: true,
            completed_at_bottom: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum GroupKey {
    Overdue,
    Day(NaiveDate),
    NoDate,
    Priority(Priority),
    List(i64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Header { key: GroupKey, count: usize },
    Task { id: i64, depth: u32 },
    Completed { count: usize, expanded: bool },
}

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub tasks: HashMap<i64, Task>,
    pub lists: Vec<TaskList>,
    pub tags: Vec<Tag>,
    pub task_tags: HashMap<i64, Vec<i64>>,
    pub children: HashMap<i64, Vec<i64>>,
    pub filters: Vec<Filter>,
    /// Tasks with at least one reminder.
    pub alarmed: HashSet<i64>,
    /// Tasks with a running timer.
    pub running: HashSet<i64>,
    /// Tasks with a snooze still to come.
    pub snoozed: HashSet<i64>,
    /// Tasks with a reminder waiting to be handled.
    pub notified: HashSet<i64>,
    pub places: Vec<Place>,
    /// The place of each task that has one.
    pub task_places: HashMap<i64, i64>,
}

impl Data {
    pub fn new(
        tasks: Vec<Task>,
        lists: Vec<TaskList>,
        tags: Vec<Tag>,
        task_tags: HashMap<i64, Vec<i64>>,
    ) -> Self {
        let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
        for task in &tasks {
            if let Some(parent) = task.parent_id {
                children.entry(parent).or_default().push(task.id);
            }
        }
        let tasks: HashMap<i64, Task> = tasks.into_iter().map(|task| (task.id, task)).collect();
        for ids in children.values_mut() {
            ids.retain(|id| tasks.contains_key(id));
            ids.sort_by(|a, b| manual_order(&tasks[a], &tasks[b]));
        }
        Self {
            tasks,
            lists,
            tags,
            task_tags,
            children,
            filters: Vec::new(),
            alarmed: HashSet::new(),
            running: HashSet::new(),
            snoozed: HashSet::new(),
            notified: HashSet::new(),
            places: Vec::new(),
            task_places: HashMap::new(),
        }
    }

    pub fn place(&self, id: i64) -> Option<&Place> {
        self.places.iter().find(|place| place.id == id)
    }

    pub fn filter(&self, id: i64) -> Option<&Filter> {
        self.filters.iter().find(|filter| filter.id == id)
    }

    pub fn matches_filter(&self, filter: &Filter, task: &Task, now: DateTime<Utc>) -> bool {
        let tag_ids = self.task_tags.get(&task.id).map_or(&[][..], Vec::as_slice);
        let tag_names: Vec<&str> = tag_ids
            .iter()
            .filter_map(|id| self.tag(*id))
            .map(|tag| tag.name.as_str())
            .collect();
        let context = FilterContext {
            tag_ids,
            tag_names: &tag_names,
            has_subtasks: !self.children_of(task.id).is_empty(),
            has_reminder: self.alarmed.contains(&task.id),
            now,
        };
        filter.matches(task, &context)
    }

    pub fn list(&self, id: i64) -> Option<&TaskList> {
        self.lists.iter().find(|list| list.id == id)
    }

    pub fn tag(&self, id: i64) -> Option<&Tag> {
        self.tags.iter().find(|tag| tag.id == id)
    }

    pub fn tags_of(&self, task_id: i64) -> Vec<&Tag> {
        let mut tags: Vec<&Tag> = self
            .task_tags
            .get(&task_id)
            .into_iter()
            .flatten()
            .filter_map(|id| self.tag(*id))
            .collect();
        tags.sort_by_key(|tag| tag.name.to_lowercase());
        tags
    }

    /// Subtasks that are not deleted.
    pub fn children_of(&self, id: i64) -> &[i64] {
        self.children.get(&id).map_or(&[], Vec::as_slice)
    }

    fn has_ancestor_in(&self, task: &Task, set: &HashSet<i64>) -> bool {
        let mut parent = task.parent_id;
        let mut steps = 0;
        while let Some(id) = parent {
            if set.contains(&id) {
                return true;
            }
            steps += 1;
            if steps > 64 {
                return false;
            }
            parent = self.tasks.get(&id).and_then(|task| task.parent_id);
        }
        false
    }
}

fn manual_order(a: &Task, b: &Task) -> Ordering {
    a.sort_order
        .cmp(&b.sort_order)
        .then_with(|| a.created.cmp(&b.created))
}

fn title_order(a: &Task, b: &Task) -> Ordering {
    a.title.to_lowercase().cmp(&b.title.to_lowercase())
}

const NO_DATE: i64 = 3_538_339_200;

fn date_key(when: Option<When>) -> i64 {
    when.map_or(NO_DATE, |when| when.sort_instant().timestamp())
}

fn compare(a: &Task, b: &Task, sort: SortMode, now: DateTime<Utc>) -> Ordering {
    let priority = |task: &Task| task.priority.rank();
    match sort {
        SortMode::Smart => {
            let key = |task: &Task| {
                let due = task
                    .due
                    .map_or(now.timestamp() * 2, |due| due.sort_instant().timestamp());
                due + 172_799 * priority(task)
            };
            key(a).cmp(&key(b))
        }
        SortMode::Due => (date_key(a.due), priority(a)).cmp(&(date_key(b.due), priority(b))),
        SortMode::Start => (date_key(a.start), priority(a)).cmp(&(date_key(b.start), priority(b))),
        SortMode::Priority => priority(a).cmp(&priority(b)),
        SortMode::Title => title_order(a, b),
        SortMode::Modified => b.modified.cmp(&a.modified),
        SortMode::Created => b.created.cmp(&a.created),
        SortMode::Manual => manual_order(a, b),
        SortMode::Completed => b.completed.cmp(&a.completed),
    }
}

fn directed(order: Ordering, ascending: bool) -> Ordering {
    if ascending { order } else { order.reverse() }
}

fn day_group(when: Option<When>, today: NaiveDate) -> GroupKey {
    match when {
        None => GroupKey::NoDate,
        Some(when) if when.local_date() < today => GroupKey::Overdue,
        Some(when) => GroupKey::Day(when.local_date()),
    }
}

fn group_of(task: &Task, group: GroupMode, today: NaiveDate) -> Option<GroupKey> {
    match group {
        GroupMode::None => None,
        GroupMode::Due => Some(day_group(task.due, today)),
        GroupMode::Start => Some(match day_group(task.start, today) {
            GroupKey::Overdue => GroupKey::Day(today),
            key => key,
        }),
        GroupMode::Priority => Some(GroupKey::Priority(task.priority)),
        GroupMode::List => Some(GroupKey::List(task.list_id)),
        GroupMode::Modified => Some(GroupKey::Day(
            task.modified.with_timezone(&Local).date_naive(),
        )),
        GroupMode::Created => Some(GroupKey::Day(
            task.created.with_timezone(&Local).date_naive(),
        )),
    }
}

fn group_rank(key: &GroupKey, data: &Data) -> (i64, i64, String) {
    match key {
        GroupKey::Overdue => (0, 0, String::new()),
        GroupKey::Day(date) => (1, date.num_days_from_ce_i64(), String::new()),
        GroupKey::NoDate => (2, 0, String::new()),
        GroupKey::Priority(priority) => (0, priority.rank(), String::new()),
        GroupKey::List(id) => {
            let list = data.list(*id);
            (
                0,
                list.map_or(i64::MAX, |list| list.sort_order),
                list.map(|list| list.name.to_lowercase())
                    .unwrap_or_default(),
            )
        }
    }
}

trait DaysFromCe {
    fn num_days_from_ce_i64(&self) -> i64;
}

impl DaysFromCe for NaiveDate {
    fn num_days_from_ce_i64(&self) -> i64 {
        i64::from(chrono::Datelike::num_days_from_ce(self))
    }
}

pub fn in_view(task: &Task, view: View, data: &Data, now: DateTime<Utc>) -> bool {
    let today = now.with_timezone(&Local).date_naive();
    matches_view(task, view, data, today, now)
}

fn matches_view(
    task: &Task,
    view: View,
    data: &Data,
    today: NaiveDate,
    now: DateTime<Utc>,
) -> bool {
    match view {
        View::MyTasks => true,
        View::Today => task.due.is_some_and(|due| due.local_date() <= today),
        View::Recent => task.modified > now - Duration::days(1),
        View::List(id) => task.list_id == id,
        View::Tag(id) => data
            .task_tags
            .get(&task.id)
            .is_some_and(|tags| tags.contains(&id)),
        View::Filter(id) => data
            .filter(id)
            .is_some_and(|filter| data.matches_filter(filter, task, now)),
        View::Place(id) => data.task_places.get(&task.id) == Some(&id),
        View::Snoozed => data.snoozed.contains(&task.id),
        View::Timers => data.running.contains(&task.id),
        View::Notifications => data.notified.contains(&task.id),
    }
}

fn matches_search(task: &Task, search: &str) -> bool {
    search.is_empty()
        || task.title.to_lowercase().contains(search)
        || task.notes.to_lowercase().contains(search)
}

struct Builder<'a> {
    data: &'a Data,
    options: Options,
    now: DateTime<Utc>,
    items: Vec<Item>,
}

impl Builder<'_> {
    fn push_tree(&mut self, id: i64, depth: u32, completed_section: bool) {
        self.items.push(Item::Task { id, depth });
        let task = &self.data.tasks[&id];
        if task.collapsed {
            return;
        }
        let mut children: Vec<&Task> = self
            .data
            .children_of(id)
            .iter()
            .map(|child| &self.data.tasks[child])
            .filter(|child| self.child_visible(child, completed_section))
            .collect();
        let options = self.options;
        let now = self.now;
        children.sort_by(|a, b| {
            let done = if options.completed_at_bottom {
                a.is_completed().cmp(&b.is_completed())
            } else {
                Ordering::Equal
            };
            done.then_with(|| {
                if options.completed_at_bottom && a.is_completed() && b.is_completed() {
                    directed(
                        compare(a, b, options.completed_sort, now),
                        options.completed_ascending,
                    )
                } else {
                    directed(
                        compare(a, b, options.subtask_sort, now),
                        options.subtask_ascending || options.subtask_sort == SortMode::Manual,
                    )
                }
            })
            .then_with(|| manual_order(a, b))
        });
        let children: Vec<i64> = children.into_iter().map(|task| task.id).collect();
        for child in children {
            self.push_tree(child, depth + 1, completed_section);
        }
    }

    fn child_visible(&self, task: &Task, completed_section: bool) -> bool {
        if task.is_completed() {
            return (self.options.show_completed || completed_section)
                && self.options.show_completed_subtasks;
        }
        self.options.show_hidden || !task.is_hidden(self.now)
    }
}

/// The rows of `view`. `search`, when not empty, searches every task instead.
pub fn build(
    view: View,
    options: Options,
    data: &Data,
    search: &str,
    now: DateTime<Utc>,
) -> Vec<Item> {
    let today = now.with_timezone(&Local).date_naive();
    let search = search.trim().to_lowercase();
    let searching = !search.is_empty();
    let show_hidden = options.show_hidden
        || matches!(view, View::Snoozed | View::Timers | View::Notifications)
        || matches!(view, View::Filter(id) if data.filter(id).is_some_and(Filter::shows_unstarted));
    let matched: Vec<&Task> = data
        .tasks
        .values()
        .filter(|task| {
            if searching {
                matches_search(task, &search)
            } else {
                matches_view(task, view, data, today, now)
            }
        })
        .filter(|task| task.is_completed() || show_hidden || searching || !task.is_hidden(now))
        .collect();

    let mut builder = Builder {
        data,
        options,
        now,
        items: Vec::new(),
    };

    if view.is_fixed_order() && !searching {
        let mut tasks = matched;
        tasks.sort_by_key(|task| std::cmp::Reverse(task.modified));
        builder.items = tasks
            .into_iter()
            .map(|task| Item::Task {
                id: task.id,
                depth: 0,
            })
            .collect();
        return builder.items;
    }

    let mixed = !options.completed_at_bottom && options.show_completed && !searching;
    let (open, done): (Vec<&Task>, Vec<&Task>) = matched
        .into_iter()
        .partition(|task| mixed || !task.is_completed());
    let open_ids: HashSet<i64> = open.iter().map(|task| task.id).collect();
    let mut roots: Vec<&Task> = open
        .into_iter()
        .filter(|task| searching || !data.has_ancestor_in(task, &open_ids))
        .collect();

    let sort = match (options.sort, view) {
        (SortMode::Manual, View::List(_)) => SortMode::Manual,
        (SortMode::Manual, _) => SortMode::Smart,
        (sort, _) => sort,
    };
    roots.sort_by(|a, b| {
        let order = compare(a, b, sort, now);
        let order = if options.ascending {
            order
        } else {
            order.reverse()
        };
        order
            .then_with(|| title_order(a, b))
            .then_with(|| a.id.cmp(&b.id))
    });

    let group = if searching || sort == SortMode::Manual {
        GroupMode::None
    } else {
        options.group
    };
    let push_root = |builder: &mut Builder, id: i64| {
        if searching {
            builder.items.push(Item::Task { id, depth: 0 });
        } else {
            builder.push_tree(id, 0, false);
        }
    };
    if group == GroupMode::None || roots.is_empty() {
        for task in &roots {
            push_root(&mut builder, task.id);
        }
    } else {
        let mut groups: Vec<(GroupKey, Vec<i64>)> = Vec::new();
        for task in &roots {
            let key = group_of(task, group, today).unwrap_or(GroupKey::NoDate);
            match groups.iter_mut().find(|(existing, _)| *existing == key) {
                Some((_, ids)) => ids.push(task.id),
                None => groups.push((key, vec![task.id])),
            }
        }
        groups.sort_by_key(|(key, _)| group_rank(key, data));
        for (key, ids) in groups {
            builder.items.push(Item::Header {
                key,
                count: ids.len(),
            });
            for id in ids {
                push_root(&mut builder, id);
            }
        }
    }

    if options.show_completed || searching {
        let shown: HashSet<i64> = builder
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Task { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        let done_ids: HashSet<i64> = done.iter().map(|task| task.id).collect();
        let mut done_roots: Vec<&Task> = done
            .into_iter()
            .filter(|task| !shown.contains(&task.id))
            .filter(|task| {
                searching
                    || !(data.has_ancestor_in(task, &done_ids)
                        || data.has_ancestor_in(task, &shown))
            })
            .collect();
        if !done_roots.is_empty() {
            done_roots.sort_by(|a, b| {
                directed(
                    compare(a, b, options.completed_sort, now),
                    options.completed_ascending,
                )
                .then_with(|| title_order(a, b))
            });
            builder.items.push(Item::Completed {
                count: done_roots.len(),
                expanded: options.completed_expanded,
            });
            if options.completed_expanded {
                for task in done_roots {
                    if searching {
                        builder.items.push(Item::Task {
                            id: task.id,
                            depth: 0,
                        });
                    } else {
                        builder.push_tree(task.id, 0, true);
                    }
                }
            }
        }
    }
    builder.items
}

pub fn new_task_defaults(view: View, task: &mut Task, today: NaiveDate) {
    match view {
        View::List(id) => task.list_id = id,
        View::Today => task.due = Some(When::Date(today)),
        _ => {}
    }
}

/// Where a dragged task lands among the visible `items`.
#[derive(Clone, Debug, PartialEq)]
pub struct DropSpot {
    pub parent: Option<i64>,
    /// The sibling it goes after, or none to go first among its siblings.
    pub after: Option<i64>,
    /// The heading it was dropped under.
    pub group: Option<GroupKey>,
    pub depth: u32,
}

/// `items` without `dragged` and the subtasks shown under it.
fn without_dragged(items: &[Item], dragged: i64) -> Vec<Item> {
    let mut out = Vec::with_capacity(items.len());
    let mut skipping: Option<u32> = None;
    for item in items {
        if let Item::Task { id, depth } = item {
            if let Some(level) = skipping {
                if *depth > level {
                    continue;
                }
                skipping = None;
            }
            if *id == dragged {
                skipping = Some(*depth);
                continue;
            }
        } else {
            skipping = None;
        }
        out.push(item.clone());
    }
    out
}

fn task_at(items: &[Item], index: usize) -> Option<(i64, u32)> {
    match items.get(index) {
        Some(Item::Task { id, depth }) => Some((*id, *depth)),
        _ => None,
    }
}

/// The task above `index` that a task at `depth` would be a subtask of.
fn parent_above(items: &[Item], index: usize, depth: u32) -> Option<i64> {
    if depth == 0 {
        return None;
    }
    for item in items[..index].iter().rev() {
        match item {
            Item::Task { id, depth: d } if *d < depth => return (*d == depth - 1).then_some(*id),
            Item::Task { .. } => {}
            _ => return None,
        }
    }
    None
}

/// Drops `dragged` next to `target`, after it or before it, `shift`
/// indent steps from where it started, kept within what the rows around
/// it allow, as the Android app does.
pub fn drop_position(
    items: &[Item],
    data: &Data,
    dragged: i64,
    target: i64,
    after: bool,
    shift: i32,
) -> Option<DropSpot> {
    let start = items.iter().find_map(|item| match item {
        Item::Task { id, depth } if *id == dragged => Some(*depth),
        _ => None,
    })?;
    let items = without_dragged(items, dragged);
    let at = items
        .iter()
        .position(|item| matches!(item, Item::Task { id, .. } if *id == target))?;
    let index = at + usize::from(after);
    let completed = data.tasks.get(&dragged).is_some_and(Task::is_completed);
    let (max, min) = limits(&items, data, index, completed);
    let depth = (i64::from(start) + i64::from(shift)).clamp(i64::from(min), i64::from(max)) as u32;
    let parent = parent_above(&items, index, depth);
    let after_sibling = items[..index].iter().rev().find_map(|item| match item {
        Item::Task { id, depth: d } if *d <= depth => Some((*d == depth).then_some(*id)),
        Item::Task { .. } => None,
        _ => Some(None),
    });
    let group = items[..index].iter().rev().find_map(|item| match item {
        Item::Header { key, .. } => Some(key.clone()),
        _ => None,
    });
    Some(DropSpot {
        parent,
        after: after_sibling.flatten(),
        group,
        depth,
    })
}

/// The deepest and shallowest depth a task can take at `index`.
fn limits(items: &[Item], data: &Data, index: usize, completed: bool) -> (u32, u32) {
    let Some((_, above)) = index.checked_sub(1).and_then(|i| task_at(items, i)) else {
        return (0, 0);
    };
    let mut max = above + 1;
    while max > 0
        && !completed
        && parent_above(items, index, max)
            .and_then(|id| data.tasks.get(&id))
            .is_some_and(Task::is_completed)
    {
        max -= 1;
    }
    let min = task_at(items, index).map_or(0, |(_, below)| below);
    (max, min.min(max))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::local_instant;

    fn drop_data(completed: &[i64]) -> Data {
        let mut data = Data::default();
        for id in 1..=6 {
            let mut t = task(id, "t");
            if completed.contains(&id) {
                t.completed = Some(Utc::now());
            }
            data.tasks.insert(id, t);
        }
        data
    }

    fn rows(rows: &[(i64, u32)]) -> Vec<Item> {
        rows.iter()
            .map(|(id, depth)| Item::Task {
                id: *id,
                depth: *depth,
            })
            .collect()
    }

    #[test]
    fn drop_indents_under_the_row_above() {
        let items = rows(&[(1, 0), (2, 0), (3, 0)]);
        let data = drop_data(&[]);
        let drop = drop_position(&items, &data, 3, 2, true, 1).unwrap();
        assert_eq!((drop.parent, drop.after, drop.depth), (Some(2), None, 1));
        let drop = drop_position(&items, &data, 3, 2, true, 5).unwrap();
        assert_eq!(drop.depth, 1);
        let drop = drop_position(&items, &data, 3, 1, false, 1).unwrap();
        assert_eq!((drop.parent, drop.depth), (None, 0));
    }

    #[test]
    fn drop_keeps_rows_below_attached() {
        let items = rows(&[(1, 0), (2, 1), (3, 1), (4, 0)]);
        let data = drop_data(&[]);
        let drop = drop_position(&items, &data, 4, 2, true, -3).unwrap();
        assert_eq!((drop.parent, drop.after, drop.depth), (Some(1), Some(2), 1));
    }

    #[test]
    fn drop_after_a_parent_skips_its_subtasks_when_outdented() {
        let items = rows(&[(1, 0), (2, 1), (3, 0), (4, 0)]);
        let data = drop_data(&[]);
        let drop = drop_position(&items, &data, 4, 1, true, 0).unwrap();
        assert_eq!((drop.parent, drop.after, drop.depth), (Some(1), None, 1));
        let drop = drop_position(&items, &data, 3, 1, true, 0).unwrap();
        assert_eq!(drop.depth, 1);
    }

    #[test]
    fn drop_moves_subtasks_along() {
        let items = rows(&[(1, 0), (2, 0), (3, 1), (4, 0)]);
        let data = drop_data(&[]);
        let drop = drop_position(&items, &data, 2, 4, true, 0).unwrap();
        assert_eq!((drop.parent, drop.after, drop.depth), (None, Some(4), 0));
        assert!(drop_position(&items, &data, 2, 3, true, 0).is_none());
    }

    #[test]
    fn drop_never_goes_under_a_completed_task() {
        let items = rows(&[(1, 0), (2, 0)]);
        let data = drop_data(&[1]);
        let drop = drop_position(&items, &data, 2, 1, true, 1).unwrap();
        assert_eq!(drop.depth, 0);
        let data = drop_data(&[1, 2]);
        assert_eq!(
            drop_position(&items, &data, 2, 1, true, 1).unwrap().depth,
            1
        );
    }

    #[test]
    fn drop_reports_the_heading() {
        let items = vec![
            Item::Header {
                key: GroupKey::NoDate,
                count: 1,
            },
            Item::Task { id: 1, depth: 0 },
            Item::Header {
                key: GroupKey::Overdue,
                count: 1,
            },
            Item::Task { id: 2, depth: 0 },
        ];
        let data = drop_data(&[]);
        let drop = drop_position(&items, &data, 2, 1, true, 1).unwrap();
        assert_eq!((drop.group, drop.parent), (Some(GroupKey::NoDate), Some(1)));
        let drop = drop_position(&items, &data, 1, 2, false, 1).unwrap();
        assert_eq!((drop.group, drop.depth), (Some(GroupKey::Overdue), 0));
    }

    fn task(id: i64, title: &str) -> Task {
        let mut task = Task::new(1, title);
        task.id = id;
        task
    }

    fn ids(items: &[Item]) -> Vec<(i64, u32)> {
        items
            .iter()
            .filter_map(|item| match item {
                Item::Task { id, depth } => Some((*id, *depth)),
                _ => None,
            })
            .collect()
    }

    fn today() -> NaiveDate {
        Local::now().date_naive()
    }

    #[test]
    fn subtasks_nest_and_collapse() {
        let parent = task(1, "Parent");
        let mut child = task(2, "Child");
        child.parent_id = Some(1);
        let mut grandchild = task(3, "Grandchild");
        grandchild.parent_id = Some(2);
        let other = task(4, "Other");
        let mut data = Data::new(
            vec![parent, child, grandchild, other],
            vec![],
            vec![],
            HashMap::new(),
        );
        let options = Options {
            group: GroupMode::None,
            sort: SortMode::Title,
            ..Default::default()
        };
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        assert_eq!(ids(&items), vec![(4, 0), (1, 0), (2, 1), (3, 2)]);

        data.tasks.get_mut(&2).unwrap().collapsed = true;
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        assert_eq!(ids(&items), vec![(4, 0), (1, 0), (2, 1)]);
    }

    #[test]
    fn subtasks_sort_on_their_own() {
        let parent = task(1, "Parent");
        let mut b = task(2, "Bravo");
        b.parent_id = Some(1);
        b.sort_order = 1;
        let mut a = task(3, "Alpha");
        a.parent_id = Some(1);
        a.sort_order = 2;
        let mut done = task(4, "Aardvark");
        done.parent_id = Some(1);
        done.completed = Some(Utc::now());
        let data = Data::new(vec![parent, b, a, done], vec![], vec![], HashMap::new());
        let mut options = Options {
            group: GroupMode::None,
            ..Default::default()
        };
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        assert_eq!(ids(&items), vec![(1, 0), (2, 1), (3, 1), (4, 1)]);

        options.subtask_sort = SortMode::Title;
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        assert_eq!(ids(&items), vec![(1, 0), (3, 1), (2, 1), (4, 1)]);

        options.completed_at_bottom = false;
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        assert_eq!(ids(&items), vec![(1, 0), (4, 1), (3, 1), (2, 1)]);

        options.show_completed_subtasks = false;
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        assert_eq!(ids(&items), vec![(1, 0), (3, 1), (2, 1)]);
    }

    #[test]
    fn completed_mix_in_unless_at_bottom() {
        let mut first = task(1, "Alpha");
        first.completed = Some(Utc::now());
        let second = task(2, "Bravo");
        let data = Data::new(vec![first, second], vec![], vec![], HashMap::new());
        let options = Options {
            group: GroupMode::None,
            sort: SortMode::Title,
            completed_at_bottom: false,
            ..Default::default()
        };
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        assert_eq!(
            items,
            vec![
                Item::Task { id: 1, depth: 0 },
                Item::Task { id: 2, depth: 0 }
            ]
        );
    }

    #[test]
    fn groups_by_creation_day() {
        let mut old = task(1, "Old");
        old.created = Utc::now() - Duration::days(3);
        let new = task(2, "New");
        let data = Data::new(vec![old, new], vec![], vec![], HashMap::new());
        let options = Options {
            group: GroupMode::Created,
            ..Default::default()
        };
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        let headers: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                Item::Header { key, .. } => Some(key.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            headers,
            vec![
                GroupKey::Day(
                    (Utc::now() - Duration::days(3))
                        .with_timezone(&Local)
                        .date_naive()
                ),
                GroupKey::Day(today()),
            ]
        );
    }

    #[test]
    fn today_view_takes_overdue_and_groups_them() {
        let mut overdue = task(1, "Late");
        overdue.due = Some(When::Date(today() - Duration::days(2)));
        let mut due_today = task(2, "Now");
        due_today.due = Some(When::Date(today()));
        let mut later = task(3, "Later");
        later.due = Some(When::Date(today() + Duration::days(3)));
        let data = Data::new(
            vec![overdue, due_today, later],
            vec![],
            vec![],
            HashMap::new(),
        );
        let items = build(View::Today, Options::default(), &data, "", Utc::now());
        assert_eq!(
            items,
            vec![
                Item::Header {
                    key: GroupKey::Overdue,
                    count: 1
                },
                Item::Task { id: 1, depth: 0 },
                Item::Header {
                    key: GroupKey::Day(today()),
                    count: 1
                },
                Item::Task { id: 2, depth: 0 },
            ]
        );
    }

    #[test]
    fn completed_go_to_a_collapsible_section() {
        let open = task(1, "Open");
        let mut done = task(2, "Done");
        done.completed = Some(Utc::now());
        let mut data = Data::new(vec![open, done], vec![], vec![], HashMap::new());
        let mut options = Options {
            group: GroupMode::None,
            ..Default::default()
        };
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        assert_eq!(
            items,
            vec![
                Item::Task { id: 1, depth: 0 },
                Item::Completed {
                    count: 1,
                    expanded: false
                },
            ]
        );
        options.completed_expanded = true;
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        assert_eq!(ids(&items), vec![(1, 0), (2, 0)]);

        options.show_completed = false;
        data.tasks.get_mut(&1).unwrap().title = "Open".into();
        let items = build(View::MyTasks, options, &data, "", Utc::now());
        assert_eq!(ids(&items), vec![(1, 0)]);
    }

    #[test]
    fn hidden_tasks_follow_the_option() {
        let mut later = task(1, "Later");
        later.start = Some(When::Date(today() + Duration::days(5)));
        let data = Data::new(vec![later], vec![], vec![], HashMap::new());
        let mut options = Options::default();
        assert_eq!(
            ids(&build(View::MyTasks, options, &data, "", Utc::now())).len(),
            1
        );
        options.show_hidden = false;
        assert!(ids(&build(View::MyTasks, options, &data, "", Utc::now())).is_empty());
    }

    #[test]
    fn smart_sort_weighs_priority_against_due() {
        let now = local_instant(today().and_hms_opt(8, 0, 0).unwrap());
        let mut high_tomorrow = task(1, "A");
        high_tomorrow.priority = Priority::High;
        high_tomorrow.due = Some(When::Date(today() + Duration::days(1)));
        let mut none_today = task(2, "B");
        none_today.priority = Priority::None;
        none_today.due = Some(When::Date(today()));
        let mut no_due = task(3, "C");
        no_due.priority = Priority::High;
        let data = Data::new(
            vec![high_tomorrow, none_today, no_due],
            vec![],
            vec![],
            HashMap::new(),
        );
        let options = Options {
            sort: SortMode::Smart,
            group: GroupMode::None,
            ..Default::default()
        };
        assert_eq!(
            ids(&build(View::MyTasks, options, &data, "", now)),
            vec![(1, 0), (2, 0), (3, 0)]
        );
    }

    #[test]
    fn search_is_flat_and_global() {
        let parent = task(1, "Groceries");
        let mut child = task(2, "Buy milk");
        child.parent_id = Some(1);
        child.list_id = 9;
        let data = Data::new(vec![parent, child], vec![], vec![], HashMap::new());
        let items = build(View::List(1), Options::default(), &data, "MILK", Utc::now());
        assert_eq!(ids(&items), vec![(2, 0)]);
    }

    #[test]
    fn manual_order_ignores_grouping() {
        let mut first = task(1, "B");
        first.sort_order = 0;
        first.due = Some(When::Date(today() + Duration::days(3)));
        let mut second = task(2, "A");
        second.sort_order = 1;
        second.due = Some(When::Date(today()));
        let data = Data::new(vec![first, second], vec![], vec![], HashMap::new());
        let options = Options {
            sort: SortMode::Manual,
            ..Default::default()
        };
        let items = build(View::List(1), options, &data, "", Utc::now());
        assert_eq!(
            items,
            vec![
                Item::Task { id: 1, depth: 0 },
                Item::Task { id: 2, depth: 0 }
            ]
        );
    }

    #[test]
    fn view_keys_round_trip() {
        for view in [
            View::MyTasks,
            View::Today,
            View::Recent,
            View::List(3),
            View::Tag(4),
        ] {
            assert_eq!(View::from_key(&view.to_key()), view);
        }
        assert_eq!(View::from_key("list:x"), View::MyTasks);
    }

    #[test]
    fn filter_view_uses_its_rules() {
        use crate::model::{Combine, Criterion, DateLimit, Filter, Rule};
        let now = Utc::now();
        let mut due = task(1, "Due");
        due.due = Some(When::Date(today()));
        let other = task(2, "Other");
        let mut data = Data::new(vec![due, other], Vec::new(), Vec::new(), HashMap::new());
        data.filters = vec![Filter {
            id: 7,
            name: "Soon".into(),
            color: String::new(),
            icon: String::new(),
            sort_order: 0,
            rules: vec![
                Rule {
                    combine: Combine::And,
                    criterion: Criterion::DueBy(DateLimit::NextWeek),
                },
                Rule {
                    combine: Combine::AndNot,
                    criterion: Criterion::Completed,
                },
            ],
        }];
        let options = Options {
            group: GroupMode::None,
            show_completed: false,
            show_hidden: false,
            ..Default::default()
        };
        assert_eq!(
            ids(&build(View::Filter(7), options, &data, "", now)),
            [(1, 0)]
        );
    }
}
