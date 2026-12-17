use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone, Timelike, Utc};
use gettextrs::gettext;

/// Minutes after midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Times {
    pub morning: u32,
    pub afternoon: u32,
    pub evening: u32,
    pub night: u32,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            morning: 9 * 60,
            afternoon: 13 * 60,
            evening: 17 * 60,
            night: 20 * 60,
        }
    }
}

/// Times closer than this are skipped.
const CUTOFF_MINUTES: i64 = 75;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Hour,
    Morning,
    Afternoon,
    Evening,
    Night,
    TomorrowMorning,
    TomorrowAfternoon,
    TomorrowEvening,
    TomorrowNight,
}

impl Choice {
    pub fn label(self) -> String {
        match self {
            Self::Hour => gettext("For an Hour"),
            Self::Morning => gettext("This Morning"),
            Self::Afternoon => gettext("This Afternoon"),
            Self::Evening => gettext("This Evening"),
            Self::Night => gettext("Tonight"),
            Self::TomorrowMorning => gettext("Tomorrow Morning"),
            Self::TomorrowAfternoon => gettext("Tomorrow Afternoon"),
            Self::TomorrowEvening => gettext("Tomorrow Evening"),
            Self::TomorrowNight => gettext("Tomorrow Night"),
        }
    }
}

fn at_minutes<Tz: TimeZone>(now: &DateTime<Tz>, days: i64, minutes: u32) -> DateTime<Utc> {
    let date = now.date_naive() + Duration::days(days);
    let naive = date
        .and_time(NaiveTime::from_hms_opt(minutes / 60, minutes % 60, 0).unwrap_or(NaiveTime::MIN));
    now.timezone()
        .from_local_datetime(&naive)
        .earliest()
        .map(|time| time.with_timezone(&Utc))
        .unwrap_or_else(|| naive.and_utc())
}

pub fn options_at<Tz: TimeZone>(now: &DateTime<Tz>, times: Times) -> Vec<(Choice, DateTime<Utc>)> {
    let Times {
        morning,
        afternoon,
        evening,
        night,
    } = times;
    use Choice::*;
    let utc = now.with_timezone(&Utc);
    let hour = (utc + Duration::hours(1)).with_second(0).unwrap_or(utc);
    let hour = hour.with_nanosecond(0).unwrap_or(hour);
    let cutoff = utc + Duration::minutes(CUTOFF_MINUTES);
    let today = |m| at_minutes(now, 0, m);
    let tomorrow = |m| at_minutes(now, 1, m);
    let rest: [(Choice, DateTime<Utc>); 4] = if today(morning) > cutoff {
        [
            (Morning, today(morning)),
            (Afternoon, today(afternoon)),
            (Evening, today(evening)),
            (Night, today(night)),
        ]
    } else if today(afternoon) > cutoff {
        [
            (Afternoon, today(afternoon)),
            (Evening, today(evening)),
            (Night, today(night)),
            (TomorrowMorning, tomorrow(morning)),
        ]
    } else if today(evening) > cutoff {
        [
            (Evening, today(evening)),
            (Night, today(night)),
            (TomorrowMorning, tomorrow(morning)),
            (TomorrowAfternoon, tomorrow(afternoon)),
        ]
    } else if today(night) > cutoff {
        [
            (Night, today(night)),
            (TomorrowMorning, tomorrow(morning)),
            (TomorrowAfternoon, tomorrow(afternoon)),
            (TomorrowEvening, tomorrow(evening)),
        ]
    } else {
        [
            (TomorrowMorning, tomorrow(morning)),
            (TomorrowAfternoon, tomorrow(afternoon)),
            (TomorrowEvening, tomorrow(evening)),
            (TomorrowNight, tomorrow(night)),
        ]
    };
    let mut options = vec![(Hour, hour)];
    options.extend(rest);
    options
}

pub fn options(now: DateTime<Utc>, times: Times) -> Vec<(Choice, DateTime<Utc>)> {
    options_at(&now.with_timezone(&Local), times)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn at(h: u32, m: u32) -> DateTime<FixedOffset> {
        FixedOffset::west_opt(6 * 3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 16, h, m, 0)
            .unwrap()
    }

    fn choices(now: DateTime<FixedOffset>) -> Vec<Choice> {
        options_at(&now, Times::default())
            .into_iter()
            .map(|(c, _)| c)
            .collect()
    }

    #[test]
    fn follows_the_time_of_day() {
        use Choice::*;
        assert_eq!(
            choices(at(7, 0)),
            [Hour, Morning, Afternoon, Evening, Night]
        );
        assert_eq!(
            choices(at(7, 50)),
            [Hour, Afternoon, Evening, Night, TomorrowMorning]
        );
        assert_eq!(
            choices(at(17, 5)),
            [
                Hour,
                Night,
                TomorrowMorning,
                TomorrowAfternoon,
                TomorrowEvening
            ]
        );
        assert_eq!(
            choices(at(19, 0)),
            [
                Hour,
                TomorrowMorning,
                TomorrowAfternoon,
                TomorrowEvening,
                TomorrowNight
            ]
        );
    }

    #[test]
    fn times_are_local() {
        let options = options_at(&at(19, 0), Times::default());
        assert_eq!(
            options[1].1,
            Utc.with_ymd_and_hms(2026, 12, 17, 15, 0, 0).unwrap()
        );
        assert_eq!(
            options[0].1,
            Utc.with_ymd_and_hms(2026, 12, 17, 2, 0, 0).unwrap()
        );
    }
}
