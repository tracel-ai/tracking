//! Core types for [tracking](https://github.com/jwric/tracking): the [`Subscriber`] trait, the
//! [events](event) subscribers receive, and the [`Task`] handle.
//!
//! Programs and libraries should use the `tracking` crate, which re-exports everything here and
//! adds the functions and macros used to report. Subscribers only need this crate.
//!
//! The global subscriber, the task ids and the current task of each thread all live here.
//! Two versions of `tracking` in the same build therefore report to the same subscriber and
//! build the same tree, as long as they depend on the same version of `tracking-core`.

mod builder;
mod record;
mod task;
mod value;

pub mod event;
pub mod process;
pub mod subscriber;

pub use builder::TaskBuilder;
pub use record::{MetricBuilder, PointBuilder};
pub use subscriber::{
    SetGlobalSubscriberError, Subscriber, set_global_subscriber, with_subscriber,
};
pub use task::{Entered, EnteredTask, Progress, Task, TaskId};
pub use value::{Field, Value};
