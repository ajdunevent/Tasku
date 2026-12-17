use chrono::{DateTime, Duration, Local, Months, NaiveDate, Utc};

use super::{Priority, Task, When, local_instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combine {
    And,
    Or,
    AndNot,
}

impl Combine {
    pub const ALL: [Self; 3] = [Self::And, Self::Or, Self::AndNot];

    fn as_str(self) -> &'static str {
        match self {
            Self::And => "and",
            Self::Or => "or",
            Self::AndNot => "not",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "and" => Self::And,
            "or" => Self::Or,
            "not" => Self::AndNot,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateLimit {
    NoDate,
    Yesterday,
    Today,
    Tomorrow,
    DayAfterTomorrow,
    NextWeek,
    NextMonth,
    Now,
}

impl DateLimit {
    pub const ALL: [Self; 8] = [
        Self::NoDate,
        Self::Yesterday,
        Self::Today,
        Self::Tomorrow,
        Self::DayAfterTomorrow,
        Self::NextWeek,
        Self::NextMonth,
        Self::Now,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::NoDate => "none",
            Self::Yesterday => "yesterday",
            Self::Today => "today",
            Self::Tomorrow => "tomorrow",
            Self::DayAfterTomorrow => "day-after",
            Self::NextWeek => "next-week",
            Self::NextMonth => "next-month",
            Self::Now => "now",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|limit| limit.as_str() == value)
    }

    fn last_day(self, today: NaiveDate) -> NaiveDate {
        match self {
            Self::NoDate | Self::Today | Self::Now => today,
            Self::Yesterday => today - Duration::days(1),
            Self::Tomorrow => today + Duration::days(1),
            Self::DayAfterTomorrow => today + Duration::days(2),
            Self::NextWeek => today + Duration::days(7),
            Self::NextMonth => today
                .checked_add_months(Months::new(1))
                .unwrap_or(today + Duration::days(30)),
        }
    }

    /// Tasks.org counts a date-only task due today as due by now.
    fn includes(self, when: Option<When>, now: DateTime<Utc>) -> bool {
        let today = now.with_timezone(&Local).date_naive();
        match (self, when) {
            (Self::NoDate, when) => when.is_none(),
            (_, None) => false,
            (Self::Now, Some(When::Time(time))) => time <= now,
            (limit, Some(When::Date(date))) => date <= limit.last_day(today),
            (limit, Some(When::Time(time))) => {
                let end = limit
                    .last_day(today)
                    .succ_opt()
                    .map(|day| local_instant(day.and_time(chrono::NaiveTime::MIN)));
                end.is_none_or(|end| time < end)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Criterion {
    TitleContains(String),
    PriorityAtLeast(Priority),
    DueBy(DateLimit),
    StartBy(DateLimit),
    InList(i64),
    HasTag(i64),
    TagContains(String),
    Repeating,
    Completed,
    NotStarted,
    HasSubtasks,
    IsSubtask,
    HasReminder,
}

pub struct Context<'a> {
    pub tag_ids: &'a [i64],
    pub tag_names: &'a [&'a str],
    pub has_subtasks: bool,
    pub has_reminder: bool,
    pub now: DateTime<Utc>,
}

impl Criterion {
    pub fn matches(&self, task: &Task, context: &Context) -> bool {
        match self {
            Self::TitleContains(text) => task.title.to_lowercase().contains(&text.to_lowercase()),
            Self::PriorityAtLeast(priority) => task.priority.rank() <= priority.rank(),
            Self::DueBy(limit) => limit.includes(task.due, context.now),
            Self::StartBy(limit) => limit.includes(task.start, context.now),
            Self::InList(id) => task.list_id == *id,
            Self::HasTag(id) => context.tag_ids.contains(id),
            Self::TagContains(text) => {
                let text = text.to_lowercase();
                context
                    .tag_names
                    .iter()
                    .any(|name| name.to_lowercase().contains(&text))
            }
            Self::Repeating => task.is_recurring(),
            Self::Completed => task.is_completed(),
            Self::NotStarted => task.is_hidden(context.now),
            Self::HasSubtasks => context.has_subtasks,
            Self::IsSubtask => task.parent_id.is_some(),
            Self::HasReminder => context.has_reminder,
        }
    }

    fn encode(&self) -> String {
        match self {
            Self::TitleContains(text) => format!("title|{}", escape(text)),
            Self::PriorityAtLeast(priority) => format!("priority|{}", priority.as_str()),
            Self::DueBy(limit) => format!("due|{}", limit.as_str()),
            Self::StartBy(limit) => format!("start|{}", limit.as_str()),
            Self::InList(id) => format!("list|{id}"),
            Self::HasTag(id) => format!("tag|{id}"),
            Self::TagContains(text) => format!("tag-name|{}", escape(text)),
            Self::Repeating => "repeating|".into(),
            Self::Completed => "completed|".into(),
            Self::NotStarted => "not-started|".into(),
            Self::HasSubtasks => "has-subtasks|".into(),
            Self::IsSubtask => "subtask|".into(),
            Self::HasReminder => "reminder|".into(),
        }
    }

    fn decode(kind: &str, value: &str) -> Option<Self> {
        Some(match kind {
            "title" => Self::TitleContains(unescape(value)),
            "priority" => Self::PriorityAtLeast(Priority::parse(value)),
            "due" => Self::DueBy(DateLimit::parse(value)?),
            "start" => Self::StartBy(DateLimit::parse(value)?),
            "list" => Self::InList(value.parse().ok()?),
            "tag" => Self::HasTag(value.parse().ok()?),
            "tag-name" => Self::TagContains(unescape(value)),
            "repeating" => Self::Repeating,
            "completed" => Self::Completed,
            "not-started" => Self::NotStarted,
            "has-subtasks" => Self::HasSubtasks,
            "subtask" => Self::IsSubtask,
            "reminder" => Self::HasReminder,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub combine: Combine,
    pub criterion: Criterion,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub id: i64,
    pub name: String,
    pub color: String,
    pub icon: String,
    pub rules: Vec<Rule>,
    pub sort_order: i64,
}

impl Filter {
    pub fn matches(&self, task: &Task, context: &Context) -> bool {
        self.rules.iter().fold(true, |result, rule| {
            let matched = rule.criterion.matches(task, context);
            match rule.combine {
                Combine::And => result && matched,
                Combine::Or => result || matched,
                Combine::AndNot => result && !matched,
            }
        })
    }

    pub fn shows_unstarted(&self) -> bool {
        self.rules
            .iter()
            .any(|rule| rule.criterion == Criterion::NotStarted && rule.combine != Combine::AndNot)
    }

    pub fn encode_rules(rules: &[Rule]) -> String {
        rules
            .iter()
            .map(|rule| format!("{}|{}", rule.combine.as_str(), rule.criterion.encode()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Unknown rules are dropped.
    pub fn decode_rules(text: &str) -> Vec<Rule> {
        text.lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, '|');
                let combine = Combine::parse(parts.next()?)?;
                let criterion = Criterion::decode(parts.next()?, parts.next().unwrap_or(""))?;
                Some(Rule { combine, criterion })
            })
            .collect()
    }
}

fn escape(text: &str) -> String {
    text.replace('%', "%25")
        .replace('|', "%7C")
        .replace('\n', "%0A")
}

fn unescape(text: &str) -> String {
    text.replace("%0A", "\n")
        .replace("%7C", "|")
        .replace("%25", "%")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn context(now: DateTime<Utc>) -> Context<'static> {
        Context {
            tag_ids: &[],
            tag_names: &[],
            has_subtasks: false,
            has_reminder: false,
            now,
        }
    }

    #[test]
    fn rules_round_trip() {
        let rules = vec![
            Rule {
                combine: Combine::And,
                criterion: Criterion::TitleContains("a|b%c\nd".into()),
            },
            Rule {
                combine: Combine::Or,
                criterion: Criterion::DueBy(DateLimit::NextWeek),
            },
            Rule {
                combine: Combine::AndNot,
                criterion: Criterion::HasTag(4),
            },
            Rule {
                combine: Combine::And,
                criterion: Criterion::PriorityAtLeast(Priority::Medium),
            },
        ];
        let text = Filter::encode_rules(&rules);
        assert_eq!(Filter::decode_rules(&text), rules);
        assert!(Filter::decode_rules("and|unknown|x\nor|completed|").len() == 1);
    }

    #[test]
    fn combines_in_order() {
        let now = Utc.with_ymd_and_hms(2026, 12, 16, 18, 0, 0).unwrap();
        let filter = Filter {
            id: 1,
            name: "Errands".into(),
            color: String::new(),
            icon: String::new(),
            sort_order: 0,
            rules: vec![
                Rule {
                    combine: Combine::And,
                    criterion: Criterion::PriorityAtLeast(Priority::Medium),
                },
                Rule {
                    combine: Combine::Or,
                    criterion: Criterion::TitleContains("milk".into()),
                },
                Rule {
                    combine: Combine::AndNot,
                    criterion: Criterion::Completed,
                },
            ],
        };
        let mut task = Task::new(1, "Buy MILK");
        assert!(filter.matches(&task, &context(now)));
        task.completed = Some(now);
        assert!(!filter.matches(&task, &context(now)));
        let mut task = Task::new(1, "Call");
        task.priority = Priority::High;
        assert!(filter.matches(&task, &context(now)));
        task.priority = Priority::Low;
        assert!(!filter.matches(&task, &context(now)));
    }

    #[test]
    fn due_limits() {
        let now = Local
            .with_ymd_and_hms(2026, 12, 16, 12, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        let today = now.with_timezone(&Local).date_naive();
        let date = |days: i64| Some(When::Date(today + Duration::days(days)));
        let at = |hours: i64| Some(When::Time(now + Duration::hours(hours)));
        assert!(DateLimit::NoDate.includes(None, now));
        assert!(!DateLimit::NoDate.includes(date(0), now));
        assert!(DateLimit::Today.includes(date(0), now));
        assert!(!DateLimit::Today.includes(date(1), now));
        assert!(DateLimit::Today.includes(at(11), now));
        assert!(!DateLimit::Today.includes(at(13), now));
        assert!(DateLimit::Yesterday.includes(date(-1), now));
        assert!(!DateLimit::Yesterday.includes(date(0), now));
        assert!(DateLimit::Now.includes(date(0), now));
        assert!(DateLimit::Now.includes(at(-1), now));
        assert!(!DateLimit::Now.includes(at(1), now));
        assert!(DateLimit::NextWeek.includes(date(7), now));
        assert!(!DateLimit::NextWeek.includes(date(8), now));
        assert!(!DateLimit::Tomorrow.includes(None, now));
    }
}
