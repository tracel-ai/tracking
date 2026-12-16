use pin_project_lite::pin_project;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use tracking_core::Task;

/// Runs a future inside a task.
///
/// Don't hold an [`Entered`](crate::Entered) guard across an `.await`: the future can
/// resume on another thread. Instrument the future instead, which enters the task each
/// time the future is polled.
///
/// ```
/// use tracking::Instrument;
///
/// async fn download() {}
///
/// # async fn run() {
/// download().instrument(tracking::task("download").start()).await;
/// # }
/// ```
pub trait Instrument: Future + Sized {
    /// Makes `task` the current task while this future is polled.
    ///
    /// The future holds a handle to the task, so the task doesn't end before the future is
    /// dropped.
    fn instrument(self, task: Task) -> Instrumented<Self> {
        Instrumented { future: self, task }
    }

    /// Instruments the future with the current task.
    fn in_current_task(self) -> Instrumented<Self> {
        self.instrument(Task::current())
    }
}

impl<F: Future> Instrument for F {}

pin_project! {
    /// A future running inside a task. Returned by [`Instrument::instrument`].
    #[must_use = "futures do nothing unless polled"]
    #[derive(Debug)]
    pub struct Instrumented<F> {
        #[pin]
        future: F,
        task: Task,
    }
}

impl<F> Instrumented<F> {
    /// Returns the task.
    pub fn task(&self) -> &Task {
        &self.task
    }
}

impl<F: Future> Future for Instrumented<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = self.project();
        let _entered = this.task.enter();
        this.future.poll(cx)
    }
}
