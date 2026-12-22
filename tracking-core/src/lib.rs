//! Core types for [tracking](https://github.com/tracel-ai/tracking): the [`Task`] handle, the
//! [records](record) subscribers receive, attribute [values](value) and the [`Subscriber`]
//! trait.
//!
//! Programs and libraries should use the `tracking` crate, which re-exports everything here and
//! adds the functions and macros used to report. Subscribers only need this crate.
//!
//! The global subscriber, the task ids and the current task of each thread all live here.
//! Two versions of `tracking` in the same build therefore report to the same subscriber and
//! build the same tree, as long as they depend on the same version of `tracking-core`.

#![cfg_attr(docsrs, feature(doc_cfg))]

mod builder;
mod metric;
mod task;
#[cfg(test)]
mod testing;

pub mod process;
pub mod record;
pub mod subscriber;
pub mod value;

#[doc(hidden)]
#[path = "private.rs"]
pub mod __private;

pub use builder::{EventBuilder, MetricBuilder, OutputBuilder, TaskBuilder};
pub use metric::MetricValue;
pub use subscriber::{
    DefaultGuard, SetGlobalSubscriberError, Subscriber, set_default, set_global_subscriber,
    with_subscriber,
};
pub use task::{Entered, EnteredTask, Progress, Task, TaskId};
pub use value::{Attributes, Str, ToValue, Value};
