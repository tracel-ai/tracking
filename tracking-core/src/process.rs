//! Linking tasks across processes.
//!
//! [`TaskId`]s are only unique within a process. When a process starts another one,
//! [`Task::propagate`](crate::Task::propagate) passes the parent task's global id,
//! `<origin>.<id>`, in the [`PARENT_ENV`] environment variable. The child reads it with
//! [`Origin::parent`], and subscribers that write reports record it so that the child's
//! top-level tasks can be placed under the parent task.

use crate::TaskId;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::OnceLock;
use std::time::SystemTime;

/// The environment variable that holds the parent task's global id.
pub const PARENT_ENV: &str = "TRACKING_PARENT";

/// Identifies this process in reports.
#[derive(Debug)]
pub struct Origin {
    id: String,
    parent: Option<String>,
}

impl Origin {
    /// Returns the origin of this process.
    pub fn current() -> &'static Origin {
        static CURRENT: OnceLock<Origin> = OnceLock::new();
        CURRENT.get_or_init(|| {
            let parent = std::env::var(PARENT_ENV).ok();
            let parent = parent.map(|parent| parent.trim().to_owned());
            Origin {
                id: random_id(),
                parent: parent.filter(|parent| !parent.is_empty()),
            }
        })
    }

    /// Returns this process's id: sixteen random hex digits, which never contain a `.`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the global id of the parent task, if one was passed in [`PARENT_ENV`].
    pub fn parent(&self) -> Option<&str> {
        self.parent.as_deref()
    }

    /// Returns the global id of `task`, like `3e56eb84a1c0d27f.14`.
    pub fn global_id(&self, task: TaskId) -> String {
        format!("{}.{}", self.id, task)
    }
}

fn random_id() -> String {
    // RandomState has random keys per process.
    let mut hasher = RandomState::new().build_hasher();
    std::process::id().hash(&mut hasher);
    SystemTime::now().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}
