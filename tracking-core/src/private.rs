//! Used by the macros of `tracking`. Not part of the API.

use crate::Attributes;

pub use crate::builder::{child_task, reserve_attrs};
pub use crate::task::{
    drop_unfinished, event_current, inc_current, metric_current, output_current,
    set_message_current,
};

/// Returns empty attributes with space for `capacity` of them, for `attrs!`.
#[inline]
pub fn attributes_with_capacity(capacity: usize) -> Attributes {
    Attributes::with_capacity(capacity)
}
