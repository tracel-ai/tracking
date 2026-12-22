//! Builders and doubles for the tests of this crate.

use crate::end::{End, Ended};
use crate::render::{self, Mode};
use crate::task::{Remote, Task};
use crate::tree::{NodeId, Tree};
use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::UNIX_EPOCH;
use tracking_jsonl::format::Line;

pub fn line(json: &str) -> Line {
    json.parse().unwrap()
}

pub fn process(origin: &str, parent: Option<&str>) -> String {
    let parent = parent.map_or(String::new(), |parent| format!(r#","parent":"{parent}""#));
    format!(r#"{{"type":"process","version":1,"origin":"{origin}","pid":1{parent},"time":0}}"#)
}

pub fn start(task: &str, parent: Option<&str>, name: &str) -> String {
    let parent = parent.map_or(String::new(), |parent| format!(r#","parent":"{parent}""#));
    format!(r#"{{"type":"task_start","task":"{task}"{parent},"name":"{name}","time":0}}"#)
}

pub fn update(task: &str, done: u64, total: u64) -> String {
    format!(r#"{{"type":"task_update","task":"{task}","done":{done},"total":{total},"time":0}}"#)
}

pub fn end(task: &str) -> String {
    format!(
        r#"{{"type":"task_end","task":"{task}","outcome":"succeeded","duration":1.5,"time":1}}"#
    )
}

/// A metric of `task`, or one written outside every task by the process `a`.
pub fn metric(task: Option<&str>, name: &str, value: f64) -> String {
    let owner = match task {
        Some(task) => format!(r#""task":"{task}""#),
        None => r#""origin":"a""#.to_owned(),
    };
    format!(r#"{{"type":"metric",{owner},"name":"{name}","value":{value},"time":0}}"#)
}

/// An output of `task`, or one written outside every task by the process `a`.
pub fn output(task: Option<&str>, name: &str, value: &str) -> String {
    let owner = match task {
        Some(task) => format!(r#""task":"{task}""#),
        None => r#""origin":"a""#.to_owned(),
    };
    format!(r#"{{"type":"output",{owner},"name":"{name}","value":"{value}","time":0}}"#)
}

pub fn event(task: &str) -> String {
    format!(r#"{{"type":"event","task":"{task}","name":"retry","time":0}}"#)
}

pub fn node(number: u64) -> NodeId {
    NodeId::new(number)
}

/// A task read from a report, named `name`.
pub fn remote(name: &str) -> Task {
    task_of(&start("x.0", None, name))
}

/// A task read from the report line `start`.
pub fn task_of(start: &str) -> Task {
    let Line::TaskStart(start) = line(start) else {
        unreachable!()
    };
    Task::Remote(Remote::from_line(start))
}

/// Applies the report line `update` to the task `task` of the tree.
pub fn update_task(tree: &mut Tree, task: u64, update: &str) {
    let Line::TaskUpdate(update) = line(update) else {
        unreachable!()
    };
    if let Some(remote) = tree.remote_mut(node(task)) {
        remote.update(update);
    }
}

/// A tree of tasks, each given as its number, its parent's number and its name.
pub fn tree_of(tasks: &[(u64, Option<u64>, &str)]) -> Tree {
    let mut tree = Tree::default();
    for &(id, parent, name) in tasks {
        tree.start(node(id), parent.map(node), remote(name));
    }
    tree
}

/// An end that succeeded after a second and a half.
pub fn finished() -> End {
    let Line::TaskEnd(end) = line(&end("x.0")) else {
        unreachable!()
    };
    End::from_line(end, UNIX_EPOCH)
}

/// An end that failed after a second and a half.
pub fn failed() -> End {
    End {
        outcome: Ended::Failed("no disk".to_owned()),
        ..finished()
    }
}

/// The lines of the tree under `root`, with durations replaced as [`untimed`] does.
pub fn lines(tree: &Tree, root: NodeId, mode: Mode) -> Vec<String> {
    render::tree(tree, root, mode)
        .iter()
        .map(|line| untimed(line))
        .collect()
}

/// The text of `bytes` without escape sequences and carriage returns.
pub fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                for c in chars.by_ref().skip(1) {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            '\r' => {}
            c => plain.push(c),
        }
    }
    plain
}

/// The lines of `text` with every duration replaced by `T`, so they can be compared whole.
pub fn untimed(text: &str) -> String {
    text.lines()
        .map(|line| {
            let tokens: Vec<&str> = line.split(' ').map(untimed_token).collect();
            tokens.join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn untimed_token(token: &str) -> &str {
    match is_duration(token) {
        true => "T",
        false => token,
    }
}

fn is_duration(token: &str) -> bool {
    let Some(number) = token.strip_suffix('s') else {
        return false;
    };
    match number.split_once('m') {
        Some((minutes, seconds)) => [minutes, seconds]
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())),
        None => number.contains('.') && number.parse::<f64>().is_ok(),
    }
}

/// An output stream that tests read what was written to.
#[derive(Clone, Default)]
pub struct Captured(Arc<Mutex<Vec<u8>>>);

impl Captured {
    /// Takes what was written since the last call.
    pub fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Takes what was written since the last call, as [`plain`] text.
    pub fn take_plain(&self) -> String {
        plain(&self.take())
    }
}

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut buffer = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        buffer.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
