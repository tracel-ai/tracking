//! Used by the code `#[instrument]` generates. Not part of the API.

use pin_project_lite::pin_project;
use std::any;
use std::fmt::{Debug, Display};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tracking_core::{Task, TaskBuilder};

pub use tracking_core::__private::{attributes_with_capacity, child_task, reserve_attrs};

/// Calls `f`. Passing a closure here makes it `FnOnce`, so it can return references to
/// what it captured.
#[inline]
pub fn call_once<T>(f: impl FnOnce() -> T) -> T {
    f()
}

/// Sets the total if it fits a `u64`. A negative total leaves it unknown.
pub fn total<T: TryInto<u64>>(builder: TaskBuilder, total: T) -> TaskBuilder {
    match total.try_into() {
        Ok(total) => builder.total(total),
        Err(_) => builder,
    }
}

pub fn metric<T: MetricValue + ?Sized>(value: &T) -> f64 {
    value.to_f64()
}

pub fn fail(task: &Task, reason: String) {
    task.fail(reason);
}

/// The reason an error gives: its `Display` output, else its `Debug` output, else its type.
///
/// Called as `(&&&Reason(error)).reason()`. Method lookup tries `&&&Reason` first, then
/// `&&Reason`, then `&Reason`, so the first trait the error implements wins.
pub struct Reason<'a, E>(pub &'a E);

pub trait ByDisplay {
    fn reason(&self) -> String;
}

impl<E: Display> ByDisplay for &&Reason<'_, E> {
    fn reason(&self) -> String {
        self.0.to_string()
    }
}

pub trait ByDebug {
    fn reason(&self) -> String;
}

impl<E: Debug> ByDebug for &Reason<'_, E> {
    fn reason(&self) -> String {
        format!("{:?}", self.0)
    }
}

pub trait ByType {
    fn reason(&self) -> String;
}

impl<E> ByType for Reason<'_, E> {
    fn reason(&self) -> String {
        any::type_name::<E>().to_owned()
    }
}

pin_project! {
    /// Runs an instrumented `async fn`'s future inside `task`, cancelling `task` if the
    /// future is dropped before completion and returning `(output, task)` on completion
    /// without cloning the `Task` handle.
    #[project = InstrumentFutureProj]
    pub struct InstrumentFuture<F> {
        #[pin]
        future: F,
        task: Option<Task>,
    }

    impl<F> PinnedDrop for InstrumentFuture<F> {
        fn drop(this: Pin<&mut Self>) {
            if let Some(task) = this.project().task.take() {
                task.cancel();
            }
        }
    }
}

/// Wraps an instrumented `async fn` future with `task`.
#[inline]
pub fn instrument_future<F: Future>(future: F, task: Task) -> InstrumentFuture<F> {
    InstrumentFuture {
        future,
        task: Some(task),
    }
}

impl<F: Future> Future for InstrumentFuture<F> {
    type Output = (F::Output, Task);

    #[inline]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        let task = this.task.as_ref().expect("polled after completion");
        let _entered = task.enter();
        match this.future.poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(output) => {
                drop(_entered);
                Poll::Ready((output, this.task.take().unwrap()))
            }
        }
    }
}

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
