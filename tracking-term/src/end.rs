use crate::clock;
use std::time::{Duration, SystemTime};
use tracking_core::record::{Outcome, TaskEnd};
use tracking_jsonl::format::{self, TaskEndLine};

#[derive(Debug, PartialEq)]
pub struct End {
    pub outcome: Ended,
    pub took: Duration,
}

/// How a task ended.
#[derive(Debug, PartialEq)]
pub enum Ended {
    Succeeded,
    Failed(String),
    Panicked,
    Cancelled,
    /// The process that ran the task is gone, and the task never ended.
    Unfinished,
    Unknown,
}

impl Ended {
    pub fn is_failure(&self) -> bool {
        matches!(self, Ended::Failed(_) | Ended::Panicked)
    }
}

impl From<&TaskEnd> for End {
    fn from(end: &TaskEnd) -> End {
        let outcome = match end.outcome() {
            Outcome::Succeeded => Ended::Succeeded,
            Outcome::Failed { reason, .. } => Ended::Failed(reason.clone()),
            Outcome::Panicked => Ended::Panicked,
            Outcome::Cancelled => Ended::Cancelled,
            _ => Ended::Unknown,
        };
        End {
            outcome,
            took: end.duration(),
        }
    }
}

impl End {
    /// The end of a task that never ended, `took` after it started.
    pub fn unfinished(took: Duration) -> End {
        End {
            outcome: Ended::Unfinished,
            took,
        }
    }

    /// The end of a task that started at `started_at`. A line without a duration gets the
    /// time between the two lines.
    pub fn from_line(end: TaskEndLine, started_at: SystemTime) -> End {
        let outcome = match end.outcome {
            format::Outcome::Succeeded => Ended::Succeeded,
            format::Outcome::Failed => Ended::Failed(end.reason.unwrap_or_default()),
            format::Outcome::Panicked => Ended::Panicked,
            format::Outcome::Cancelled => Ended::Cancelled,
            _ => Ended::Unknown,
        };
        let took = match end.duration {
            Some(seconds) => clock::duration(seconds),
            None => clock::time(end.time)
                .duration_since(started_at)
                .unwrap_or_default(),
        };
        End { outcome, took }
    }
}

#[cfg(test)]
mod tests {
    use super::{End, Ended};
    use crate::testing::line;
    use std::time::{Duration, UNIX_EPOCH};
    use tracking_jsonl::format::Line;

    fn end(json: &str, started_at_seconds: u64) -> End {
        let Line::TaskEnd(end) = line(json) else {
            unreachable!()
        };
        End::from_line(end, UNIX_EPOCH + Duration::from_secs(started_at_seconds))
    }

    #[test]
    fn the_duration_of_the_line_is_how_long_it_took() {
        let json =
            r#"{"type":"task_end","task":"a.1","outcome":"succeeded","duration":1.5,"time":9}"#;

        assert_eq!(end(json, 1).took, Duration::from_millis(1500));
    }

    #[test]
    fn without_a_duration_the_time_since_the_start_is_how_long_it_took() {
        let json = r#"{"type":"task_end","task":"a.1","outcome":"succeeded","time":4}"#;

        assert_eq!(end(json, 1).took, Duration::from_secs(3));
    }

    #[test]
    fn a_failure_keeps_its_reason() {
        let json =
            r#"{"type":"task_end","task":"a.1","outcome":"failed","reason":"no disk","time":4}"#;

        assert_eq!(end(json, 1).outcome, Ended::Failed("no disk".to_owned()));
    }

    #[test]
    fn an_outcome_that_is_not_known_is_unknown() {
        let json = r#"{"type":"task_end","task":"a.1","outcome":"vanished","time":4}"#;

        assert_eq!(end(json, 1).outcome, Ended::Unknown);
    }
}
