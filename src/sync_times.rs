//! When to sync around reminders, so one handled on another device is known
//! here.

use std::collections::BTreeSet;

use chrono::{DateTime, Duration, Utc};

const LEAD: Duration = Duration::seconds(30);
const WHILE_SHOWING: [Duration; 3] = [
    Duration::minutes(2),
    Duration::minutes(5),
    Duration::minutes(15),
];

#[derive(Debug, Default, PartialEq)]
pub struct SyncTimes {
    /// Accounts to sync now.
    pub due: BTreeSet<i64>,
    pub next_before_reminder: Option<DateTime<Utc>>,
    pub next_while_showing: Option<DateTime<Utc>>,
}

/// Takes the account and time of each coming reminder and each one showing.
/// `last` is when an account last began to sync.
pub fn sync_times(
    coming: &[(i64, DateTime<Utc>)],
    showing: &[(i64, DateTime<Utc>)],
    last: impl Fn(i64) -> DateTime<Utc>,
    now: DateTime<Utc>,
) -> SyncTimes {
    let mut due = BTreeSet::new();
    let mut next_of = |times: &mut dyn Iterator<Item = (i64, DateTime<Utc>)>| {
        let mut next = None;
        for (account, time) in times {
            if time > now {
                next = Some(next.map_or(time, |next: DateTime<Utc>| next.min(time)));
            } else if last(account) < time {
                due.insert(account);
            }
        }
        next
    };
    let next_before_reminder = next_of(
        &mut coming
            .iter()
            .map(|(account, time)| (*account, *time - LEAD)),
    );
    let next_while_showing = next_of(&mut showing.iter().flat_map(|(account, shown)| {
        WHILE_SHOWING
            .iter()
            .map(|after| (*account, *shown + *after))
    }));
    SyncTimes {
        due,
        next_before_reminder,
        next_while_showing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(minute: u32, second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 30, 9, minute, second)
            .unwrap()
    }

    #[test]
    fn syncs_once_shortly_before_a_reminder() {
        let coming = [(1, at(10, 0)), (2, at(20, 0))];
        let early = sync_times(&coming, &[], |_| at(0, 0), at(5, 0));
        assert!(early.due.is_empty());
        assert_eq!(early.next_before_reminder, Some(at(9, 30)));

        let due = sync_times(&coming, &[], |_| at(0, 0), at(9, 30));
        assert_eq!(due.due, BTreeSet::from([1]));
        assert_eq!(due.next_before_reminder, Some(at(19, 30)));

        let begun = sync_times(&coming, &[], |_| at(9, 30), at(9, 31));
        assert!(begun.due.is_empty());
    }

    #[test]
    fn a_sync_just_before_does_not_count() {
        let coming = [(1, at(10, 0))];
        let due = sync_times(&coming, &[], |_| at(9, 20), at(9, 30));
        assert_eq!(due.due, BTreeSet::from([1]));
    }

    #[test]
    fn follows_up_while_a_reminder_shows() {
        let showing = [(1, at(0, 0))];
        let mut last = at(0, 0);
        for (minute, next) in [(2, Some(5)), (5, Some(15)), (15, None)] {
            let times = sync_times(&[], &showing, |_| last, at(minute, 0));
            assert_eq!(times.due, BTreeSet::from([1]), "{minute}");
            assert_eq!(times.next_while_showing, next.map(|next| at(next, 0)));
            last = at(minute, 0);
        }
        let done = sync_times(&[], &showing, |_| last, at(40, 0));
        assert_eq!(done, SyncTimes::default());
    }

    #[test]
    fn missed_times_make_one_sync() {
        let showing = [(1, at(0, 0)), (1, at(1, 0)), (2, at(0, 0))];
        let times = sync_times(&[], &showing, |_| at(1, 0), at(30, 0));
        assert_eq!(times.due, BTreeSet::from([1, 2]));
        let after = sync_times(&[], &showing, |_| at(30, 0), at(30, 1));
        assert!(after.due.is_empty());
    }
}
