use chrono::{DateTime, Timelike, Utc};

use super::When;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    High,
    Medium,
    #[default]
    Low,
    None,
}

impl Priority {
    pub const ALL: [Priority; 4] = [Self::High, Self::Medium, Self::Low, Self::None];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::None => "none",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "high" => Self::High,
            "medium" => Self::Medium,
            "none" => Self::None,
            _ => Self::Low,
        }
    }

    pub fn rank(self) -> i64 {
        self as i64
    }

    pub fn from_rank(rank: i64) -> Self {
        match rank {
            0 => Self::High,
            1 => Self::Medium,
            3 => Self::None,
            _ => Self::Low,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeatFrom {
    #[default]
    DueDate,
    Completion,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: i64,
    /// iCalendar UID.
    pub uid: String,
    pub list_id: i64,
    pub parent_id: Option<i64>,
    pub title: String,
    /// Said aloud and shown on the lock screen in place of the title.
    pub discreet_title: String,
    pub notes: String,
    pub priority: Priority,
    pub due: Option<When>,
    pub start: Option<When>,
    /// An RRULE value without the `RRULE:` prefix.
    pub recurrence: Option<String>,
    pub repeat_from: RepeatFrom,
    pub created: DateTime<Utc>,
    pub modified: DateTime<Utc>,
    pub completed: Option<DateTime<Utc>>,
    pub deleted: Option<DateTime<Utc>>,
    pub collapsed: bool,
    pub sort_order: i64,
    /// When a reminder last fired.
    pub reminder_last: Option<DateTime<Utc>>,
}

impl Task {
    /// The title to use where others may see or hear it.
    pub fn public_title(&self) -> &str {
        if self.discreet_title.trim().is_empty() {
            &self.title
        } else {
            &self.discreet_title
        }
    }

    pub fn new(list_id: i64, title: &str) -> Self {
        let now = Utc::now().with_nanosecond(0).unwrap_or_default();
        Self {
            id: 0,
            uid: uuid::Uuid::new_v4().to_string(),
            list_id,
            parent_id: None,
            title: title.to_owned(),
            discreet_title: String::new(),
            notes: String::new(),
            priority: Priority::default(),
            due: None,
            start: None,
            recurrence: None,
            repeat_from: RepeatFrom::DueDate,
            created: now,
            modified: now,
            completed: None,
            deleted: None,
            collapsed: false,
            sort_order: 0,
            reminder_last: None,
        }
    }

    pub fn is_completed(&self) -> bool {
        self.completed.is_some()
    }

    pub fn is_recurring(&self) -> bool {
        self.recurrence
            .as_deref()
            .is_some_and(|r| !r.trim().is_empty())
    }

    pub fn is_overdue(&self, now: DateTime<Utc>) -> bool {
        !self.is_completed() && self.due.is_some_and(|due| due.is_past(now))
    }

    /// Not started yet: the start is in the future.
    pub fn is_hidden(&self, now: DateTime<Utc>) -> bool {
        self.start.is_some_and(|start| match start {
            When::Date(date) => date > now.with_timezone(&chrono::Local).date_naive(),
            When::Time(time) => time > now,
        })
    }

    /// Moves the due date and the start with it, as the Android app does.
    /// Clearing the due date clears a start that went with it.
    pub fn set_due_keeping_start(&mut self, due: Option<When>) {
        if let (Some(old), Some(start)) = (self.due, self.start) {
            self.start =
                due.map(|new| start.shift_days((new.local_date() - old.local_date()).num_days()));
        }
        self.due = due;
    }
}
