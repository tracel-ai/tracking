//! Used by the code `#[instrument]` generates. Not part of the API.

use std::borrow::Cow;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracking_core::{Task, Value};

/// Calls `f`. Passing a closure here makes it `FnOnce`, so it can return references to
/// what it captured.
pub fn call_once<T>(f: impl FnOnce() -> T) -> T {
    f()
}

pub fn value<T: FieldValue + ?Sized>(value: &T) -> Value {
    value.to_value()
}

pub fn total<T: TryInto<u64>>(total: T) -> u64 {
    total.try_into().unwrap_or(0)
}

pub fn metric<T: MetricValue + ?Sized>(value: &T) -> f64 {
    value.to_f64()
}

pub fn fail<E: Display + ?Sized>(task: &Task, error: &E) {
    task.fail(error.to_string());
}

/// Cancels the task of an `async fn` if its future is dropped before it finishes.
pub struct CancelOnDrop(Option<Task>);

impl CancelOnDrop {
    pub fn new(task: &Task) -> CancelOnDrop {
        CancelOnDrop(Some(task.clone()))
    }

    pub fn finish(mut self) {
        self.0 = None;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.cancel();
        }
    }
}

#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be the value of a field",
    label = "expected a number, boolean, string or path",
    note = "convert it in the attribute, like `fields(device = device.to_string())`"
)]
pub trait FieldValue {
    fn to_value(&self) -> Value;
}

impl<T: FieldValue + ?Sized> FieldValue for &T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl<T: FieldValue + ?Sized> FieldValue for &mut T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl FieldValue for str {
    fn to_value(&self) -> Value {
        Value::String(self.to_owned())
    }
}

impl FieldValue for String {
    fn to_value(&self) -> Value {
        Value::String(self.clone())
    }
}

impl FieldValue for Cow<'_, str> {
    fn to_value(&self) -> Value {
        Value::String(self.to_string())
    }
}

impl FieldValue for Path {
    fn to_value(&self) -> Value {
        Value::String(self.to_string_lossy().into_owned())
    }
}

impl FieldValue for PathBuf {
    fn to_value(&self) -> Value {
        self.as_path().to_value()
    }
}

macro_rules! copy_values {
    ($($ty:ty),*) => {
        $(
            impl FieldValue for $ty {
                fn to_value(&self) -> Value {
                    Value::from(*self)
                }
            }
        )*
    };
}

copy_values!(
    bool, i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64
);

#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be recorded as a metric",
    label = "expected a number or a `Duration`"
)]
pub trait MetricValue {
    fn to_f64(&self) -> f64;
}

impl<T: MetricValue + ?Sized> MetricValue for &T {
    fn to_f64(&self) -> f64 {
        (**self).to_f64()
    }
}

impl MetricValue for Duration {
    fn to_f64(&self) -> f64 {
        self.as_secs_f64()
    }
}

macro_rules! numbers {
    ($($ty:ty),*) => {
        $(
            impl MetricValue for $ty {
                fn to_f64(&self) -> f64 {
                    *self as f64
                }
            }
        )*
    };
}

numbers!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64);
