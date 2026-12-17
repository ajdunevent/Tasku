use chrono::{DateTime, Utc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timer {
    pub task_id: i64,
    pub estimated_seconds: i64,
    /// Time spent before the running stretch, if any.
    pub elapsed_seconds: i64,
    pub started: Option<DateTime<Utc>>,
}

impl Timer {
    pub fn is_running(&self) -> bool {
        self.started.is_some()
    }

    pub fn spent(&self, now: DateTime<Utc>) -> i64 {
        self.elapsed_seconds
            + self
                .started
                .map_or(0, |started| (now - started).num_seconds().max(0))
    }

    pub fn is_empty(&self) -> bool {
        self.estimated_seconds == 0 && self.elapsed_seconds == 0 && self.started.is_none()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub id: i64,
    pub task_id: i64,
    pub message: String,
    /// A file name in the attachments folder.
    pub picture: Option<String>,
    pub created: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub id: i64,
    pub task_id: i64,
    pub name: String,
    /// A file name in the attachments folder.
    pub file: String,
    pub size: i64,
    pub created: DateTime<Utc>,
}

/// "1 h 5 min", or minutes alone under an hour.
pub fn format_duration(seconds: i64) -> String {
    let minutes = (seconds.max(0) + 59) / 60;
    let (hours, minutes) = (minutes / 60, minutes % 60);
    match (hours, minutes) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn spent_adds_the_running_stretch() {
        let now = Utc::now();
        let timer = Timer {
            task_id: 1,
            estimated_seconds: 0,
            elapsed_seconds: 600,
            started: Some(now - Duration::seconds(90)),
        };
        assert_eq!(timer.spent(now), 690);
        assert_eq!(format_duration(690), "12 min");
        assert_eq!(format_duration(3600), "1 h");
        assert_eq!(format_duration(3660), "1 h 1 min");
        assert_eq!(format_duration(0), "0 min");
    }
}
