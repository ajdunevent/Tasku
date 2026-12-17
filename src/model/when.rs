use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Date(NaiveDate),
    Time(DateTime<Utc>),
}

impl When {
    pub fn local_date(&self) -> NaiveDate {
        match self {
            Self::Date(date) => *date,
            Self::Time(time) => time.with_timezone(&Local).date_naive(),
        }
    }

    pub fn has_time(&self) -> bool {
        matches!(self, Self::Time(_))
    }

    pub fn local_time(&self) -> Option<NaiveTime> {
        match self {
            Self::Date(_) => None,
            Self::Time(time) => Some(time.with_timezone(&Local).time()),
        }
    }

    /// The moment a date without a time means, taken at `time_of_day`.
    pub fn instant_at(&self, time_of_day: NaiveTime) -> DateTime<Utc> {
        match self {
            Self::Date(date) => local_instant(date.and_time(time_of_day)),
            Self::Time(time) => *time,
        }
    }

    /// Dates without a time sort at the end of their day.
    pub fn sort_instant(&self) -> DateTime<Utc> {
        self.instant_at(NaiveTime::from_hms_opt(23, 59, 59).unwrap())
    }

    /// Due when the day is over, or at the time.
    pub fn is_past(&self, now: DateTime<Utc>) -> bool {
        match self {
            Self::Date(date) => *date < now.with_timezone(&Local).date_naive(),
            Self::Time(time) => *time <= now,
        }
    }

    pub fn with_date(&self, date: NaiveDate) -> Self {
        match self {
            Self::Date(_) => Self::Date(date),
            Self::Time(time) => {
                let local = time.with_timezone(&Local);
                Self::Time(local_instant(date.and_time(local.time())))
            }
        }
    }

    /// Moves by whole days, keeping the local time of day.
    pub fn shift_days(&self, days: i64) -> Self {
        let date = self.local_date() + chrono::Duration::days(days);
        self.with_date(date)
    }

    /// `2026-12-16` or `2026-12-16T18:00:00Z`.
    pub fn to_storage(&self) -> String {
        match self {
            Self::Date(date) => date.format("%Y-%m-%d").to_string(),
            Self::Time(time) => time.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        }
    }

    pub fn from_storage(text: &str) -> Option<Self> {
        if text.len() == 10 {
            NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .ok()
                .map(Self::Date)
        } else {
            DateTime::parse_from_rfc3339(text)
                .ok()
                .map(|time| Self::Time(time.with_timezone(&Utc)))
        }
    }

    pub fn year(&self) -> i32 {
        self.local_date().year()
    }
}

/// A local wall-clock time as an instant. A time skipped by a daylight saving
/// change moves forward an hour; a repeated one takes the earlier instant.
pub fn local_instant(naive: NaiveDateTime) -> DateTime<Utc> {
    match Local.from_local_datetime(&naive) {
        chrono::LocalResult::Single(time) => time.with_timezone(&Utc),
        chrono::LocalResult::Ambiguous(early, _) => early.with_timezone(&Utc),
        chrono::LocalResult::None => {
            let later = naive + chrono::Duration::hours(1);
            Local
                .from_local_datetime(&later)
                .earliest()
                .map(|time| time.with_timezone(&Utc))
                .unwrap_or_else(|| Utc.from_utc_datetime(&naive))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_round_trip() {
        let date = When::Date(NaiveDate::from_ymd_opt(2026, 12, 16).unwrap());
        assert_eq!(date.to_storage(), "2026-12-16");
        assert_eq!(When::from_storage("2026-12-16"), Some(date));
        let time = When::Time(Utc.with_ymd_and_hms(2026, 12, 16, 18, 0, 0).unwrap());
        assert_eq!(time.to_storage(), "2026-12-16T18:00:00Z");
        assert_eq!(When::from_storage(&time.to_storage()), Some(time));
        assert_eq!(When::from_storage("junk"), None);
    }

    #[test]
    fn date_is_past_only_after_the_day() {
        let today = Local::now().date_naive();
        let now = Utc::now();
        assert!(!When::Date(today).is_past(now));
        assert!(When::Date(today.pred_opt().unwrap()).is_past(now));
    }
}
