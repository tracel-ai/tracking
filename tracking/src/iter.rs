use std::borrow::Cow;
use std::iter::FusedIterator;
use tracking_core::{EnteredTask, Task, TaskBuilder};

/// Runs a loop inside a task.
///
/// ```
/// use tracking::TrackIterator;
///
/// for shard in ["a", "b", "c"].iter().track("shards") {
///     // The task is current here, so tasks started in the loop nest under it.
///     let _write = tracking::task!("write", shard).entered();
/// }
/// ```
pub trait TrackIterator: Iterator + Sized {
    /// Starts a task named `name` and makes it current until the iterator is dropped.
    ///
    /// Each item counts as one step, done when the next item is requested. The total is
    /// the length of the iterator, if [`size_hint`](Iterator::size_hint) knows it.
    fn track(self, name: impl Into<Cow<'static, str>>) -> Tracked<Self> {
        self.track_with(TaskBuilder::new(name))
    }

    /// Like [`track`](TrackIterator::track), but starts the task from a builder.
    ///
    /// The builder's total is kept if it has one.
    ///
    /// ```
    /// use tracking::TrackIterator;
    ///
    /// let even = (0..100).filter(|n| n % 2 == 0);
    /// for n in even.track_with(tracking::task!("even", limit = 100).total(50)) {
    ///     assert_eq!(n % 2, 0);
    /// }
    /// ```
    fn track_with(self, task: TaskBuilder) -> Tracked<Self> {
        let task = task.start();
        if !task.is_disabled() && task.progress().total.is_none() {
            if let (low, Some(high)) = self.size_hint() {
                if low == high {
                    task.set_total(Some(low as u64));
                }
            }
        }
        Tracked {
            iter: self,
            task: task.entered(),
            pending: false,
        }
    }
}

impl<I: Iterator> TrackIterator for I {}

/// An iterator running inside a task. Returned by [`TrackIterator::track`].
///
/// The task is current from the moment the iterator is created, on the thread that created
/// it, so the iterator can't be sent to another thread or held across an `.await` in a
/// future that must be `Send`. Two tracked iterators zipped together nest one task under the
/// other.
#[must_use = "iterators are lazy and do nothing unless consumed"]
#[derive(Debug)]
pub struct Tracked<I> {
    iter: I,
    task: EnteredTask,
    /// An item was returned and isn't counted yet.
    pending: bool,
}

impl<I> Tracked<I> {
    /// Returns the task.
    pub fn task(&self) -> &Task {
        &self.task
    }

    #[inline]
    fn count_pending(&mut self) {
        if self.pending {
            self.task.inc(1);
            self.pending = false;
        }
    }
}

impl<I: Iterator> Iterator for Tracked<I> {
    type Item = I::Item;

    #[inline]
    fn next(&mut self) -> Option<I::Item> {
        self.count_pending();
        let item = self.iter.next();
        self.pending = item.is_some();
        item
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }

    #[inline]
    fn fold<B, F>(mut self, init: B, mut f: F) -> B
    where
        F: FnMut(B, Self::Item) -> B,
    {
        if self.task.is_disabled() {
            return self.iter.fold(init, f);
        }
        self.count_pending();
        let task = &self.task;
        self.iter.fold(init, |acc, item| {
            let acc = f(acc, item);
            task.inc(1);
            acc
        })
    }
}

impl<I: DoubleEndedIterator> DoubleEndedIterator for Tracked<I> {
    fn next_back(&mut self) -> Option<I::Item> {
        self.count_pending();
        let item = self.iter.next_back();
        self.pending = item.is_some();
        item
    }
}

impl<I: ExactSizeIterator> ExactSizeIterator for Tracked<I> {}

impl<I: FusedIterator> FusedIterator for Tracked<I> {}
