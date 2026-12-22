use pin_project_lite::pin_project;
use std::future::Future;
use std::mem;
use std::pin::Pin;
use std::task::{Context, Poll};
use tracking_core::__private::drop_unfinished;
use tracking_core::Task;

/// Runs a future inside a task.
///
/// Don't hold an [`Entered`](crate::Entered) guard across an `.await`: the future can
/// resume on another thread. Run the future in the task instead, which enters the task each
/// time the future is polled.
///
/// ```
/// use tracking::TrackFuture;
///
/// async fn download() {}
///
/// # async fn run() {
/// download().in_task(tracking::task("download").start()).await;
/// # }
/// ```
pub trait TrackFuture: Future + Sized {
    /// Makes `task` the current task while this future is polled.
    ///
    /// The future holds a handle to the task, so the task doesn't end before the future is
    /// dropped. If it is dropped before it finishes, like a future that is aborted or loses a
    /// race, and it held the task's last handle, the task ends as cancelled.
    fn in_task(self, task: Task) -> InTask<Self> {
        InTask {
            future: self,
            held: Held {
                task,
                finished: false,
            },
        }
    }

    /// Runs the future in the task that is current now, wherever it is polled later.
    fn in_current_task(self) -> InTask<Self> {
        self.in_task(Task::current())
    }
}

impl<F: Future> TrackFuture for F {}

pin_project! {
    /// A future running inside a task. Returned by [`TrackFuture::in_task`].
    #[must_use = "futures do nothing unless polled"]
    #[derive(Debug)]
    pub struct InTask<F> {
        #[pin]
        future: F,
        // After the future, so the tasks the future holds end before this one.
        held: Held,
    }
}

/// The handle of a future to its task.
#[derive(Debug)]
struct Held {
    task: Task,
    finished: bool,
}

impl Drop for Held {
    fn drop(&mut self) {
        if !self.finished {
            drop_unfinished(mem::take(&mut self.task));
        }
    }
}

impl<F> InTask<F> {
    /// Returns the task.
    pub fn task(&self) -> &Task {
        &self.held.task
    }
}

impl<F: Future> Future for InTask<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = self.project();
        let _entered = this.held.task.enter();
        let polled = this.future.poll(cx);
        this.held.finished = polled.is_ready();
        polled
    }
}
