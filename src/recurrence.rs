//! Occurrences are computed on local wall-clock times treated as UTC, so a
//! task due at 9:00 stays at 9:00 across daylight saving changes.

use chrono::{
    DateTime, Datelike, Duration, Local, Months, NaiveDate, NaiveDateTime, NaiveTime, Utc, Weekday,
};
use gettextrs::{gettext, ngettext};

use crate::model::{RepeatFrom, Task, When, local_instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freq {
    Minutely,
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Freq {
    fn as_str(self) -> &'static str {
        match self {
            Self::Minutely => "MINUTELY",
            Self::Hourly => "HOURLY",
            Self::Daily => "DAILY",
            Self::Weekly => "WEEKLY",
            Self::Monthly => "MONTHLY",
            Self::Yearly => "YEARLY",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "SECONDLY" | "MINUTELY" => Self::Minutely,
            "HOURLY" => Self::Hourly,
            "DAILY" => Self::Daily,
            "WEEKLY" => Self::Weekly,
            "MONTHLY" => Self::Monthly,
            "YEARLY" => Self::Yearly,
            _ => return None,
        })
    }

    fn is_subday(self) -> bool {
        matches!(self, Self::Minutely | Self::Hourly)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    Date(NaiveDate),
    Time(DateTime<Utc>),
}

impl Until {
    fn last_moment(self) -> NaiveDateTime {
        match self {
            Self::Date(date) => date.and_hms_opt(23, 59, 59).unwrap(),
            Self::Time(time) => time.with_timezone(&Local).naive_local(),
        }
    }

    pub fn local_date(self) -> NaiveDate {
        self.last_moment().date()
    }
}

pub type ByDay = (Option<i8>, Weekday);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub freq: Freq,
    pub interval: u32,
    pub by_day: Vec<ByDay>,
    pub by_month_day: Vec<i8>,
    pub by_month: Vec<u8>,
    pub count: Option<u32>,
    pub until: Option<Until>,
    /// Unrecognized parts, written back unchanged.
    pub other: Vec<(String, String)>,
}

fn weekday_code(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "MO",
        Weekday::Tue => "TU",
        Weekday::Wed => "WE",
        Weekday::Thu => "TH",
        Weekday::Fri => "FR",
        Weekday::Sat => "SA",
        Weekday::Sun => "SU",
    }
}

fn parse_weekday(code: &str) -> Option<Weekday> {
    Some(match code {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

fn parse_by_day(value: &str) -> Option<ByDay> {
    let split = value.len().checked_sub(2)?;
    let (nth, code) = value.split_at(split);
    let day = parse_weekday(code)?;
    let nth = if nth.is_empty() {
        None
    } else {
        Some(nth.trim_start_matches('+').parse().ok()?)
    };
    Some((nth, day))
}

fn parse_until(value: &str) -> Option<Until> {
    if value.len() == 8 {
        return NaiveDate::parse_from_str(value, "%Y%m%d")
            .ok()
            .map(Until::Date);
    }
    let utc = value.ends_with('Z');
    let naive = NaiveDateTime::parse_from_str(value.trim_end_matches('Z'), "%Y%m%dT%H%M%S").ok()?;
    Some(Until::Time(if utc {
        naive.and_utc()
    } else {
        local_instant(naive)
    }))
}

impl Rule {
    pub fn new(freq: Freq) -> Self {
        Self {
            freq,
            interval: 1,
            by_day: Vec::new(),
            by_month_day: Vec::new(),
            by_month: Vec::new(),
            count: None,
            until: None,
            other: Vec::new(),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches("RRULE:");
        let mut freq = None;
        let mut rule = Self::new(Freq::Daily);
        for part in text.split(';').filter(|part| !part.is_empty()) {
            let (key, value) = part.split_once('=')?;
            let key = key.to_ascii_uppercase();
            match key.as_str() {
                "FREQ" => freq = Some(Freq::parse(&value.to_ascii_uppercase())?),
                "INTERVAL" => rule.interval = value.parse::<u32>().ok()?.max(1),
                "BYDAY" => {
                    rule.by_day = value
                        .split(',')
                        .map(|day| parse_by_day(&day.to_ascii_uppercase()))
                        .collect::<Option<_>>()?
                }
                "BYMONTHDAY" => {
                    rule.by_month_day = value
                        .split(',')
                        .map(|day| day.parse().ok())
                        .collect::<Option<_>>()?
                }
                "BYMONTH" => {
                    rule.by_month = value
                        .split(',')
                        .map(|month| month.parse().ok())
                        .collect::<Option<_>>()?
                }
                "COUNT" => rule.count = Some(value.parse().ok()?),
                "UNTIL" => rule.until = Some(parse_until(value)?),
                _ => rule.other.push((key, value.to_owned())),
            }
        }
        rule.freq = freq?;
        Some(rule)
    }

    pub fn to_rrule(&self) -> String {
        let mut parts = vec![format!("FREQ={}", self.freq.as_str())];
        if self.interval > 1 {
            parts.push(format!("INTERVAL={}", self.interval));
        }
        if !self.by_day.is_empty() {
            let days: Vec<String> = self
                .by_day
                .iter()
                .map(|(nth, day)| match nth {
                    Some(nth) => format!("{nth}{}", weekday_code(*day)),
                    None => weekday_code(*day).to_owned(),
                })
                .collect();
            parts.push(format!("BYDAY={}", days.join(",")));
        }
        if !self.by_month_day.is_empty() {
            let days: Vec<String> = self.by_month_day.iter().map(i8::to_string).collect();
            parts.push(format!("BYMONTHDAY={}", days.join(",")));
        }
        if !self.by_month.is_empty() {
            let months: Vec<String> = self.by_month.iter().map(u8::to_string).collect();
            parts.push(format!("BYMONTH={}", months.join(",")));
        }
        if let Some(count) = self.count {
            parts.push(format!("COUNT={count}"));
        }
        match self.until {
            Some(Until::Date(date)) => parts.push(format!("UNTIL={}", date.format("%Y%m%d"))),
            Some(Until::Time(time)) => {
                parts.push(format!("UNTIL={}", time.format("%Y%m%dT%H%M%SZ")))
            }
            None => {}
        }
        for (key, value) in &self.other {
            parts.push(format!("{key}={value}"));
        }
        parts.join(";")
    }

    /// COUNT is dropped since `count_down` tracks it on the task. UNTIL has to
    /// be in the same floating time as DTSTART.
    fn for_iteration(&self) -> String {
        let mut rule = self.clone();
        rule.count = None;
        rule.until = None;
        rule.other
            .retain(|(key, _)| key == "WKST" || key == "BYSETPOS");
        if !matches!(rule.freq, Freq::Weekly | Freq::Monthly) {
            rule.by_day.clear();
        }
        let mut text = rule.to_rrule();
        if let Some(until) = self.until {
            text.push_str(&format!(
                ";UNTIL={}Z",
                until.last_moment().format("%Y%m%dT%H%M%S")
            ));
        }
        text
    }
}

fn floating(naive: NaiveDateTime) -> String {
    naive.format("%Y%m%dT%H%M%SZ").to_string()
}

fn rrule_next(rule: &Rule, after: NaiveDateTime) -> Option<NaiveDateTime> {
    let text = format!(
        "DTSTART:{}\nRRULE:{}",
        floating(after),
        rule.for_iteration()
    );
    let set: rrule::RRuleSet = match text.parse() {
        Ok(set) => set,
        Err(err) => {
            log::warn!("Could not read the repeat rule {text:?}: {err}");
            return None;
        }
    };
    let after = (after + Duration::seconds(1))
        .and_utc()
        .with_timezone(&rrule::Tz::UTC);
    set.after(after)
        .all(1)
        .dates
        .first()
        .map(|date| date.naive_utc())
}

fn days_in_month(date: NaiveDate) -> u32 {
    let first = date.with_day(1).unwrap();
    let next = first + Months::new(1);
    (next - first).num_days() as u32
}

/// A day some months lack falls on their last day, as in the Android app; a
/// plain RRULE skips those months.
fn monthly_next(rule: &Rule, original: NaiveDateTime) -> Option<NaiveDateTime> {
    let anchor = match rule.by_month_day.as_slice() {
        [] => original.day(),
        [day] if *day > 0 => *day as u32,
        _ => return rrule_next(rule, original),
    };
    let moved = original.date().with_day(1)? + Months::new(rule.interval);
    let last = days_in_month(moved);
    if anchor <= last {
        return rrule_next(rule, original);
    }
    Some(moved.with_day(last)?.and_time(original.time()))
}

/// Matches the Android app's weekly-from-completion handling.
fn weekly_after_completion(rule: &Rule, original: NaiveDateTime) -> NaiveDateTime {
    let mut date = original + Duration::weeks(i64::from(rule.interval.max(1)) - 1);
    loop {
        date += Duration::days(1);
        if rule.by_day.iter().any(|(_, day)| *day == date.weekday()) {
            return date;
        }
    }
}

/// The due date after completing `task` at `completed`, or `None` when the
/// series is over.
pub fn next_due(task: &Task, completed: DateTime<Utc>) -> Option<When> {
    let rule = Rule::parse(task.recurrence.as_deref()?)?;
    if rule.count == Some(1) {
        return None;
    }
    let has_time = task.due.is_some_and(|due| due.has_time()) || rule.freq.is_subday();
    let noon = NaiveTime::from_hms_opt(12, 0, 0).unwrap();
    let local = |time: DateTime<Utc>| time.with_timezone(&Local).naive_local();
    let after_completion = task.repeat_from == RepeatFrom::Completion;

    let original = if after_completion {
        let done = local(completed);
        match task.due.and_then(|due| due.local_time()) {
            Some(time) if !rule.freq.is_subday() => done.date().and_time(time),
            _ => done,
        }
    } else {
        match task.due {
            Some(When::Time(time)) => local(time),
            Some(When::Date(date)) => date.and_time(noon),
            None => local(completed),
        }
    };

    let next = match rule.freq {
        Freq::Minutely | Freq::Hourly => {
            let unit = if rule.freq == Freq::Hourly { 60 } else { 1 };
            original + Duration::minutes(i64::from(rule.interval.max(1)) * unit)
        }
        Freq::Weekly if after_completion && !rule.by_day.is_empty() => {
            weekly_after_completion(&rule, original)
        }
        Freq::Monthly if rule.by_day.is_empty() && rule.by_month.is_empty() => {
            monthly_next(&rule, original)?
        }
        _ => rrule_next(&rule, original)?,
    };

    if let Some(until) = rule.until
        && next > until.last_moment()
    {
        return None;
    }
    Some(if has_time {
        When::Time(local_instant(next))
    } else {
        When::Date(next.date())
    })
}

pub fn count_down(recurrence: &str) -> String {
    match Rule::parse(recurrence) {
        Some(mut rule) if rule.count.is_some_and(|count| count > 1) => {
            rule.count = rule.count.map(|count| count - 1);
            rule.to_rrule()
        }
        _ => recurrence.to_owned(),
    }
}

pub fn weekday_name(day: Weekday) -> String {
    match day {
        Weekday::Mon => gettext("Monday"),
        Weekday::Tue => gettext("Tuesday"),
        Weekday::Wed => gettext("Wednesday"),
        Weekday::Thu => gettext("Thursday"),
        Weekday::Fri => gettext("Friday"),
        Weekday::Sat => gettext("Saturday"),
        Weekday::Sun => gettext("Sunday"),
    }
}

pub fn weekday_short(day: Weekday) -> String {
    match day {
        Weekday::Mon => gettext("Mon"),
        Weekday::Tue => gettext("Tue"),
        Weekday::Wed => gettext("Wed"),
        Weekday::Thu => gettext("Thu"),
        Weekday::Fri => gettext("Fri"),
        Weekday::Sat => gettext("Sat"),
        Weekday::Sun => gettext("Sun"),
    }
}

fn nth_name(nth: i8) -> String {
    match nth {
        1 => gettext("first"),
        2 => gettext("second"),
        3 => gettext("third"),
        4 => gettext("fourth"),
        5 => gettext("fifth"),
        -1 => gettext("last"),
        _ => nth.to_string(),
    }
}

pub fn summary(recurrence: &str, repeat_from: RepeatFrom) -> String {
    let Some(rule) = Rule::parse(recurrence) else {
        return gettext("Repeats");
    };
    let n = rule.interval;
    let mut text = match rule.freq {
        Freq::Minutely => ngettext("Every minute", "Every {} minutes", n),
        Freq::Hourly => ngettext("Every hour", "Every {} hours", n),
        Freq::Daily => ngettext("Every day", "Every {} days", n),
        Freq::Weekly => ngettext("Every week", "Every {} weeks", n),
        Freq::Monthly => ngettext("Every month", "Every {} months", n),
        Freq::Yearly => ngettext("Every year", "Every {} years", n),
    }
    .replace("{}", &n.to_string());

    if rule.freq == Freq::Weekly && !rule.by_day.is_empty() {
        let days: Vec<String> = rule
            .by_day
            .iter()
            .map(|(_, day)| weekday_short(*day))
            .collect();
        text = gettext("{repeat} on {days}")
            .replace("{repeat}", &text)
            .replace("{days}", &days.join(", "));
    } else if rule.freq == Freq::Monthly {
        if let [(Some(nth), day)] = rule.by_day.as_slice() {
            text = gettext("{repeat} on the {nth} {day}")
                .replace("{repeat}", &text)
                .replace("{nth}", &nth_name(*nth))
                .replace("{day}", &weekday_name(*day));
        } else if let [day] = rule.by_month_day.as_slice() {
            text = gettext("{repeat} on day {day}")
                .replace("{repeat}", &text)
                .replace("{day}", &day.to_string());
        }
    }

    if let Some(count) = rule.count {
        text = ngettext("{repeat}, once more", "{repeat}, {count} times", count)
            .replace("{repeat}", &text)
            .replace("{count}", &count.to_string());
    } else if let Some(until) = rule.until {
        text = gettext("{repeat}, until {date}")
            .replace("{repeat}", &text)
            .replace("{date}", &crate::dates::format_date(until.local_date()));
    }
    if repeat_from == RepeatFrom::Completion {
        text = gettext("{repeat}, after completion").replace("{repeat}", &text);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn task(rule: &str, due: Option<When>) -> Task {
        let mut task = Task::new(1, "t");
        task.recurrence = Some(rule.into());
        task.due = due;
        task
    }

    fn at(naive: NaiveDateTime) -> DateTime<Utc> {
        local_instant(naive)
    }

    #[test]
    fn parse_and_write_round_trip() {
        let text = "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;COUNT=5;X-FOO=bar";
        let rule = Rule::parse(text).unwrap();
        assert_eq!(rule.interval, 2);
        assert_eq!(
            rule.by_day,
            vec![(None, Weekday::Mon), (None, Weekday::Wed)]
        );
        assert_eq!(rule.to_rrule(), text);
        let monthly = Rule::parse("RRULE:FREQ=MONTHLY;BYDAY=-1FR").unwrap();
        assert_eq!(monthly.by_day, vec![(Some(-1), Weekday::Fri)]);
        assert_eq!(monthly.to_rrule(), "FREQ=MONTHLY;BYDAY=-1FR");
        assert!(Rule::parse("INTERVAL=2").is_none());
    }

    #[test]
    fn daily_from_due_date() {
        let t = task("FREQ=DAILY", Some(When::Date(date(2026, 12, 16))));
        let next = next_due(&t, Utc::now()).unwrap();
        assert_eq!(next, When::Date(date(2026, 12, 17)));
    }

    #[test]
    fn weekly_keeps_time_of_day() {
        let due = at(date(2026, 12, 16).and_hms_opt(9, 30, 0).unwrap());
        let t = task("FREQ=WEEKLY;INTERVAL=2", Some(When::Time(due)));
        let next = next_due(&t, Utc::now()).unwrap();
        assert_eq!(
            next,
            When::Time(at(date(2026, 12, 30).and_hms_opt(9, 30, 0).unwrap()))
        );
    }

    #[test]
    fn weekly_on_days() {
        // 2026-12-16 is a Wednesday.
        let t = task(
            "FREQ=WEEKLY;BYDAY=MO,FR",
            Some(When::Date(date(2026, 12, 16))),
        );
        assert_eq!(
            next_due(&t, Utc::now()),
            Some(When::Date(date(2026, 12, 18)))
        );
    }

    #[test]
    fn monthly_on_the_31st_falls_back_to_the_last_day() {
        let t = task("FREQ=MONTHLY", Some(When::Date(date(2027, 1, 31))));
        assert_eq!(
            next_due(&t, Utc::now()),
            Some(When::Date(date(2027, 2, 28)))
        );
        let t = task("FREQ=MONTHLY", Some(When::Date(date(2027, 3, 31))));
        assert_eq!(
            next_due(&t, Utc::now()),
            Some(When::Date(date(2027, 4, 30)))
        );
        let t = task("FREQ=MONTHLY", Some(When::Date(date(2027, 3, 15))));
        assert_eq!(
            next_due(&t, Utc::now()),
            Some(When::Date(date(2027, 4, 15)))
        );
    }

    #[test]
    fn monthly_nth_weekday() {
        let t = task(
            "FREQ=MONTHLY;BYDAY=-1FR",
            Some(When::Date(date(2026, 12, 25))),
        );
        assert_eq!(
            next_due(&t, Utc::now()),
            Some(When::Date(date(2027, 1, 29)))
        );
    }

    #[test]
    fn after_completion_counts_from_completion() {
        let mut t = task("FREQ=DAILY;INTERVAL=3", Some(When::Date(date(2026, 12, 1))));
        t.repeat_from = RepeatFrom::Completion;
        let done = at(date(2026, 12, 16).and_hms_opt(20, 0, 0).unwrap());
        assert_eq!(next_due(&t, done), Some(When::Date(date(2026, 12, 19))));

        let due = at(date(2026, 12, 1).and_hms_opt(8, 0, 0).unwrap());
        t.due = Some(When::Time(due));
        assert_eq!(
            next_due(&t, done),
            Some(When::Time(at(date(2026, 12, 19)
                .and_hms_opt(8, 0, 0)
                .unwrap())))
        );
    }

    #[test]
    fn weekly_days_after_completion_skip_interval_weeks() {
        let mut t = task("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE", None);
        t.repeat_from = RepeatFrom::Completion;
        // Tuesday 2026-12-15.
        let done = at(date(2026, 12, 15).and_hms_opt(10, 0, 0).unwrap());
        let next = next_due(&t, done).unwrap();
        assert_eq!(next.local_date(), date(2026, 12, 23));
    }

    #[test]
    fn hourly_adds_hours() {
        let due = at(date(2026, 12, 16).and_hms_opt(9, 0, 0).unwrap());
        let t = task("FREQ=HOURLY;INTERVAL=6", Some(When::Time(due)));
        assert_eq!(
            next_due(&t, Utc::now()),
            Some(When::Time(at(date(2026, 12, 16)
                .and_hms_opt(15, 0, 0)
                .unwrap())))
        );
    }

    #[test]
    fn count_and_until_end_the_series() {
        let t = task("FREQ=DAILY;COUNT=1", Some(When::Date(date(2026, 12, 16))));
        assert_eq!(next_due(&t, Utc::now()), None);
        assert_eq!(count_down("FREQ=DAILY;COUNT=3"), "FREQ=DAILY;COUNT=2");
        assert_eq!(count_down("FREQ=DAILY"), "FREQ=DAILY");

        let t = task(
            "FREQ=DAILY;UNTIL=20261217",
            Some(When::Date(date(2026, 12, 16))),
        );
        assert_eq!(
            next_due(&t, Utc::now()),
            Some(When::Date(date(2026, 12, 17)))
        );
        let t = task(
            "FREQ=DAILY;UNTIL=20261217",
            Some(When::Date(date(2026, 12, 17))),
        );
        assert_eq!(next_due(&t, Utc::now()), None);

        let due = at(date(2026, 12, 16).and_hms_opt(9, 0, 0).unwrap());
        let t = task("FREQ=DAILY;UNTIL=20261217", Some(When::Time(due)));
        assert!(next_due(&t, Utc::now()).is_some());
    }

    #[test]
    fn utc_until_is_accepted() {
        let until = Utc.with_ymd_and_hms(2027, 1, 10, 12, 0, 0).unwrap();
        let rule = format!("FREQ=WEEKLY;UNTIL={}", until.format("%Y%m%dT%H%M%SZ"));
        let t = task(&rule, Some(When::Date(date(2026, 12, 16))));
        assert_eq!(
            next_due(&t, Utc::now()),
            Some(When::Date(date(2026, 12, 23)))
        );
    }

    #[test]
    fn summaries() {
        assert_eq!(summary("FREQ=DAILY", RepeatFrom::DueDate), "Every day");
        assert_eq!(
            summary("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE", RepeatFrom::DueDate),
            "Every 2 weeks on Mon, Wed"
        );
        assert_eq!(
            summary("FREQ=MONTHLY;BYDAY=-1FR", RepeatFrom::Completion),
            "Every month on the last Friday, after completion"
        );
        assert_eq!(
            summary("FREQ=YEARLY;COUNT=3", RepeatFrom::DueDate),
            "Every year, 3 times"
        );
    }
}
