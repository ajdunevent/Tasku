use chrono::{DateTime, Utc};

mod alarm;
mod extras;
mod filter;
mod place;
mod task;
mod when;

pub use alarm::{Alarm, AlarmKind, DAY, HOUR, MINUTE};
pub use extras::{Attachment, Comment, Timer, format_duration};
pub use filter::{Combine, Context as FilterContext, Criterion, DateLimit, Filter, Rule};
pub use place::{DEFAULT_RADIUS, Geofence, Place, distance};
pub use task::{Priority, RepeatFrom, Task};
pub use when::{When, local_instant};

#[derive(Clone, Debug, PartialEq)]
pub struct TaskList {
    pub id: i64,
    pub name: String,
    /// A `#rrggbb` color, or empty for none.
    pub color: String,
    /// A Material Symbols name, or empty for none.
    pub icon: String,
    pub sort_order: i64,
    /// `None` for a list kept on the device.
    pub account_id: Option<i64>,
    pub remote_url: Option<String>,
    pub read_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountKind {
    TasksOrg,
    CalDav,
    /// Server and credentials come from GNOME Online Accounts each sync.
    Goa,
}

impl AccountKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TasksOrg => "tasks-org",
            Self::CalDav => "caldav",
            Self::Goa => "goa",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "tasks-org" => Self::TasksOrg,
            "goa" => Self::Goa,
            _ => Self::CalDav,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub id: i64,
    pub kind: AccountKind,
    pub name: String,
    pub url: String,
    pub username: String,
    /// The GOA account ID, such as `account_1700000000_0`.
    pub goa_id: String,
    pub home_url: String,
    pub last_sync: Option<DateTime<Utc>>,
    pub last_error: String,
    /// A server certificate the user chose to trust, in DER.
    pub certificate: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub id: i64,
    pub name: String,
    pub color: String,
    pub icon: String,
}

pub const COLORS: &[&str] = &[
    "#e01b24", "#ff7800", "#f6d32d", "#33d17a", "#2ec27e", "#26a269", "#62a0ea", "#1c71d8",
    "#9141ac", "#c061cb", "#986a44", "#77767b",
];
