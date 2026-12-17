use crate::clock;
use std::time::{Duration, SystemTime};
use tracking_core::record::TaskView;
use tracking_core::{Attributes, Progress};
use tracking_jsonl::format::{TaskStartLine, TaskUpdateLine};

/// A task of this process, which is read as it runs, or one read from a report.
#[derive(Debug)]
pub enum Task {
    Local(TaskView),
    Remote(Remote),
}

impl Task {
    pub fn name(&self) -> &str {
        match self {
            Task::Local(view) => view.name(),
            Task::Remote(remote) => &remote.name,
        }
    }

    pub fn attributes(&self) -> Attributes {
        match self {
            Task::Local(view) => view.attributes(),
            Task::Remote(remote) => remote.attributes.clone(),
        }
    }

    pub fn unit(&self) -> Option<&str> {
        match self {
            Task::Local(view) => view.unit(),
            Task::Remote(remote) => remote.unit.as_deref(),
        }
    }

    pub fn progress(&self) -> Progress {
        match self {
            Task::Local(view) => view.progress(),
            Task::Remote(remote) => remote.progress(),
        }
    }

    pub fn message(&self) -> Option<String> {
        match self {
            Task::Local(view) => view.message(),
            Task::Remote(remote) => remote.message.clone(),
        }
    }

    pub fn started_at(&self) -> SystemTime {
        match self {
            Task::Local(view) => view.started_at(),
            Task::Remote(remote) => remote.started_at,
        }
    }

    pub fn elapsed(&self) -> Duration {
        match self {
            Task::Local(view) => view.elapsed(),
            Task::Remote(remote) => remote.started_at.elapsed().unwrap_or_default(),
        }
    }
}

/// A task read from a report, as its lines last described it.
#[derive(Debug)]
pub struct Remote {
    name: String,
    attributes: Attributes,
    unit: Option<String>,
    started_at: SystemTime,
    done: u64,
    total: Option<u64>,
    message: Option<String>,
}

impl Remote {
    pub fn from_line(start: TaskStartLine) -> Remote {
        Remote {
            started_at: clock::time(start.time),
            name: start.name,
            attributes: start.attributes,
            unit: start.unit,
            done: 0,
            total: None,
            message: None,
        }
    }

    /// Applies an update the way a report does: `done`, `total` and `message` come together.
    pub fn update(&mut self, update: TaskUpdateLine) {
        if let Some(done) = update.done {
            self.done = done;
            self.total = update.total;
            self.message = update.message;
        }
        self.attributes.extend(update.attributes);
    }

    fn progress(&self) -> Progress {
        let mut progress = Progress::default();
        progress.done = self.done;
        progress.total = self.total;
        progress
    }
}

#[cfg(test)]
mod tests {
    use super::Remote;
    use crate::testing::{start, update};
    use tracking_jsonl::format::Line;

    fn remote() -> Remote {
        let Line::TaskStart(start) = start("a.1", None, "load") else {
            unreachable!()
        };
        Remote::from_line(start)
    }

    fn updated(remote: &mut Remote, line: Line) {
        let Line::TaskUpdate(update) = line else {
            unreachable!()
        };
        remote.update(update);
    }

    fn progress(remote: &Remote) -> (u64, Option<u64>) {
        let progress = remote.progress();
        (progress.done, progress.total)
    }

    #[test]
    fn an_update_with_steps_sets_the_progress() {
        let mut remote = remote();

        updated(&mut remote, update("a.1", 3, 12));

        assert_eq!(progress(&remote), (3, Some(12)));
    }

    #[test]
    fn an_update_without_steps_keeps_the_progress() {
        let mut remote = remote();
        updated(&mut remote, update("a.1", 3, 12));
        let attributes = r#"{"type":"task_update","task":"a.1","attributes":{"k":1},"time":0}"#;

        updated(&mut remote, crate::testing::line(attributes));

        assert_eq!(progress(&remote), (3, Some(12)));
    }

    #[test]
    fn an_update_adds_attributes() {
        let mut remote = remote();
        let attributes = r#"{"type":"task_update","task":"a.1","attributes":{"k":1},"time":0}"#;

        updated(&mut remote, crate::testing::line(attributes));

        let names: Vec<String> = remote
            .attributes
            .iter()
            .map(|(name, _)| name.to_string())
            .collect();
        assert_eq!(names, ["k"]);
    }

    #[test]
    fn an_update_with_steps_replaces_the_message() {
        let mut remote = remote();
        let with_message =
            r#"{"type":"task_update","task":"a.1","done":1,"message":"reading","time":0}"#;
        updated(&mut remote, crate::testing::line(with_message));

        updated(&mut remote, update("a.1", 2, 12));

        assert_eq!(remote.message, None);
    }
}
