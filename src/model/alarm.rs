use chrono::{DateTime, Utc};

pub const MINUTE: i64 = 60;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlarmKind {
    At(DateTime<Utc>),
    /// Seconds after the start; negative is before.
    Start(i64),
    /// Seconds after the due date; negative is before.
    Due(i64),
    /// Roughly every so many seconds.
    Random(i64),
    Snooze(DateTime<Utc>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Alarm {
    pub id: i64,
    pub kind: AlarmKind,
    /// Extra reminders after the first.
    pub repeat: u32,
    /// Seconds between them.
    pub interval: i64,
}

impl Alarm {
    pub fn new(kind: AlarmKind) -> Self {
        Self {
            id: 0,
            kind,
            repeat: 0,
            interval: 0,
        }
    }

    pub fn when_started() -> Self {
        Self::new(AlarmKind::Start(0))
    }

    pub fn when_due() -> Self {
        Self::new(AlarmKind::Due(0))
    }

    /// A day after the due date, then daily six more times.
    pub fn when_overdue() -> Self {
        Self {
            id: 0,
            kind: AlarmKind::Due(DAY),
            repeat: 6,
            interval: DAY,
        }
    }

    pub fn same(&self, other: &Alarm) -> bool {
        self.kind == other.kind && self.repeat == other.repeat && self.interval == other.interval
    }

    pub(crate) fn to_columns(self) -> (i64, i64) {
        match self.kind {
            AlarmKind::At(time) => (0, time.timestamp()),
            AlarmKind::Start(offset) => (1, offset),
            AlarmKind::Due(offset) => (2, offset),
            AlarmKind::Random(period) => (3, period),
            AlarmKind::Snooze(time) => (4, time.timestamp()),
        }
    }

    pub(crate) fn kind_from_columns(kind: i64, time: i64) -> Option<AlarmKind> {
        let instant = || DateTime::from_timestamp(time, 0);
        Some(match kind {
            0 => AlarmKind::At(instant()?),
            1 => AlarmKind::Start(time),
            2 => AlarmKind::Due(time),
            3 => AlarmKind::Random(time),
            4 => AlarmKind::Snooze(instant()?),
            _ => return None,
        })
    }

    pub fn sort_key(&self) -> (i64, i64) {
        self.to_columns()
    }
}
