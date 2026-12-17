use crate::format::{Line, ProcessLine, TaskStartLine, VERSION};
use std::collections::{HashMap, HashSet};

/// What the process lines of a report say, for reading the lines that follow them.
///
/// A [`Report`](crate::Report) uses one to read its lines. A program that shows the tasks of a
/// report some other way, while the report is written, can read each line through one too, and
/// skip and link tasks the way a report does.
///
/// ```
/// use tracking_jsonl::{Processes, Read};
/// use tracking_jsonl::format::Line;
///
/// let mut processes = Processes::new();
/// processes.read(r#"{"type":"process","version":1,"origin":"b","pid":7,"parent":"a.1","time":0}"#);
/// let Read::Line(Line::TaskStart(start)) =
///     processes.read(r#"{"type":"task_start","task":"b.1","name":"upload","time":1}"#)
/// else {
///     unreachable!()
/// };
/// assert_eq!(processes.parent_of(&start).as_deref(), Some("a.1"));
/// ```
#[derive(Clone, Debug, Default)]
pub struct Processes {
    /// Maps each process's origin to its parent task.
    parents: HashMap<String, Option<String>>,
    /// Origins of processes that write a newer version of the format.
    newer: HashSet<String>,
}

/// What reading a line of a report gave.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Read {
    /// The line is blank.
    Blank,
    /// The line can't be parsed, or belongs to a process writing a newer version of the
    /// format.
    Skipped,
    /// The line, which is a process line already taken in.
    Line(Line),
}

impl Processes {
    /// Returns a table that knows no process.
    pub fn new() -> Processes {
        Processes::default()
    }

    /// Reads one line of a report, without its newline.
    ///
    /// A process line is taken in, and returned. A line of a process that writes a newer
    /// version of the format is skipped, even if the newer version changed its process line so
    /// it no longer parses.
    pub fn read(&mut self, text: &str) -> Read {
        if text.trim().is_empty() {
            return Read::Blank;
        }
        let Ok(line) = text.parse::<Line>() else {
            if let Some(origin) = newer_process(text) {
                self.newer.insert(origin);
            }
            return Read::Skipped;
        };
        if written_by(&line).is_some_and(|written_by| self.newer.contains(written_by)) {
            return Read::Skipped;
        }
        if let Line::Process(process) = &line {
            self.take_in(process);
        }
        Read::Line(line)
    }

    fn take_in(&mut self, process: &ProcessLine) {
        let origin = process.origin.clone();
        match process.version > VERSION {
            true => {
                self.newer.insert(origin);
            }
            false => {
                self.parents.insert(origin, process.parent.clone());
            }
        }
    }

    /// Returns the global id of the task that `start` nests under: its own parent, or else the
    /// parent of the process that wrote it.
    pub fn parent_of(&self, start: &TaskStartLine) -> Option<String> {
        match &start.parent {
            Some(parent) => Some(parent.clone()),
            None => self.parents.get(origin(&start.task)).cloned().flatten(),
        }
    }
}

/// The origin of the process that wrote the line, if the line says.
fn written_by(line: &Line) -> Option<&str> {
    match line {
        Line::TaskStart(start) => Some(origin(&start.task)),
        Line::TaskUpdate(update) => Some(origin(&update.task)),
        Line::TaskEnd(end) => Some(origin(&end.task)),
        Line::Metric(metric) => loose_origin(&metric.task, &metric.origin),
        Line::Event(event) => loose_origin(&event.task, &event.origin),
        Line::Output(output) => loose_origin(&output.task, &output.origin),
        _ => None,
    }
}

/// The origin of a metric, event or output line: from its task, or its own when it has
/// none.
fn loose_origin<'a>(task: &'a Option<String>, own: &'a Option<String>) -> Option<&'a str> {
    match task {
        Some(task) => Some(origin(task)),
        None => own.as_deref(),
    }
}

/// The origin of a process line that is newer than this reader, read leniently.
fn newer_process(text: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Header {
        r#type: String,
        version: u32,
        origin: String,
    }
    let header: Header = serde_json::from_str(text).ok()?;
    (header.r#type == "process" && header.version > VERSION).then_some(header.origin)
}

/// The origin of a global task id: everything before the first `.`.
fn origin(task: &str) -> &str {
    task.split_once('.').map_or(task, |(origin, _)| origin)
}

#[cfg(test)]
mod tests {
    use super::{Processes, Read};
    use crate::format::Line;

    const NEWER: &str = r#"{"type":"process","version":2,"origin":"z","pid":1,"time":0}"#;
    const NEWER_UNREADABLE: &str = r#"{"type":"process","version":2,"origin":"z"}"#;
    const CHILD: &str =
        r#"{"type":"process","version":1,"origin":"b","pid":2,"parent":"a.1","time":0}"#;

    fn start(task: &str, parent: Option<&str>) -> String {
        let parent = parent.map_or(String::new(), |parent| format!(r#","parent":"{parent}""#));
        format!(r#"{{"type":"task_start","task":"{task}"{parent},"name":"t","time":0}}"#)
    }

    fn parent_of(processes: &mut Processes, text: &str) -> Option<String> {
        let Read::Line(Line::TaskStart(start)) = processes.read(text) else {
            unreachable!()
        };
        processes.parent_of(&start)
    }

    #[test]
    fn a_blank_line_is_blank() {
        assert_eq!(Processes::new().read("  "), Read::Blank);
    }

    #[test]
    fn a_line_that_cannot_be_parsed_is_skipped() {
        assert_eq!(Processes::new().read("not json"), Read::Skipped);
    }

    #[test]
    fn a_process_line_is_returned() {
        let read = Processes::new().read(CHILD);

        assert_eq!(read, Read::Line(CHILD.parse().unwrap()));
    }

    #[test]
    fn a_task_line_of_a_process_with_a_newer_format_is_skipped() {
        let mut processes = Processes::new();
        processes.read(NEWER);

        assert_eq!(processes.read(&start("z.1", None)), Read::Skipped);
    }

    #[test]
    fn a_task_line_of_a_process_whose_newer_line_cannot_be_parsed_is_skipped() {
        let mut processes = Processes::new();
        processes.read(NEWER_UNREADABLE);

        assert_eq!(processes.read(&start("z.1", None)), Read::Skipped);
    }

    #[test]
    fn a_task_line_of_another_process_is_not_skipped() {
        let mut processes = Processes::new();
        processes.read(NEWER);

        let read = processes.read(&start("a.1", None));

        assert!(matches!(read, Read::Line(_)));
    }

    #[test]
    fn a_task_nests_under_the_parent_its_line_gives() {
        let mut processes = Processes::new();
        processes.read(CHILD);

        let parent = parent_of(&mut processes, &start("b.1", Some("a.7")));

        assert_eq!(parent.as_deref(), Some("a.7"));
    }

    #[test]
    fn a_task_without_a_parent_nests_under_the_parent_of_its_process() {
        let mut processes = Processes::new();
        processes.read(CHILD);

        let parent = parent_of(&mut processes, &start("b.1", None));

        assert_eq!(parent.as_deref(), Some("a.1"));
    }

    #[test]
    fn a_task_of_a_process_without_a_parent_has_none() {
        let mut processes = Processes::new();

        let parent = parent_of(&mut processes, &start("a.1", None));

        assert_eq!(parent, None);
    }
}
