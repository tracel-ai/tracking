use crate::Task;
use crate::event::{Artifact, Direction, Event, Metric, Point};
use crate::subscriber;
use std::borrow::Cow;
use std::fmt;
use std::path::PathBuf;
use std::time::SystemTime;

pub(crate) fn artifact(task: &Task, path: PathBuf) {
    if let Some(subscriber) = task.dispatch().or_else(subscriber::current) {
        subscriber.on_event(&Event::Artifact(Artifact {
            task: task.id(),
            path,
            time: SystemTime::now(),
        }));
    }
}

/// Builds a metric. Returned by [`Task::metric`].
///
/// ```
/// # let task = tracking_core::Task::none();
/// task.metric("latency").unit("ms").lower_is_better().record(3.2);
/// ```
#[must_use = "the metric is not reported until `record` is called"]
pub struct MetricBuilder {
    task: Task,
    name: Cow<'static, str>,
    unit: Option<Cow<'static, str>>,
    direction: Option<Direction>,
}

impl MetricBuilder {
    pub(crate) fn new(task: Task, name: Cow<'static, str>) -> MetricBuilder {
        MetricBuilder {
            task,
            name,
            unit: None,
            direction: None,
        }
    }

    /// Sets the unit, such as `"ms"` or `"TFLOP/s"`.
    pub fn unit(mut self, unit: impl Into<Cow<'static, str>>) -> MetricBuilder {
        self.unit = Some(unit.into());
        self
    }

    /// Marks higher values as better.
    pub fn higher_is_better(mut self) -> MetricBuilder {
        self.direction = Some(Direction::HigherIsBetter);
        self
    }

    /// Marks lower values as better.
    pub fn lower_is_better(mut self) -> MetricBuilder {
        self.direction = Some(Direction::LowerIsBetter);
        self
    }

    /// Reports the metric.
    pub fn record(self, value: f64) {
        if let Some(subscriber) = self.task.dispatch().or_else(subscriber::current) {
            subscriber.on_event(&Event::Metric(Metric {
                task: self.task.id(),
                name: self.name,
                value,
                unit: self.unit,
                direction: self.direction,
                time: SystemTime::now(),
            }));
        }
    }
}

impl fmt::Debug for MetricBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetricBuilder")
            .field("task", &self.task)
            .field("name", &self.name)
            .field("unit", &self.unit)
            .field("direction", &self.direction)
            .finish()
    }
}

/// Builds a point of a series. Returned by [`Task::point`].
///
/// ```
/// # let task = tracking_core::Task::none();
/// task.point("loss").step(10).record(0.4);
/// ```
#[must_use = "the point is not reported until `record` is called"]
pub struct PointBuilder {
    task: Task,
    series: Cow<'static, str>,
    step: Option<u64>,
}

impl PointBuilder {
    pub(crate) fn new(task: Task, series: Cow<'static, str>) -> PointBuilder {
        PointBuilder {
            task,
            series,
            step: None,
        }
    }

    /// Sets the step, such as an epoch or an iteration. Without one, points are ordered as
    /// they are reported.
    pub fn step(mut self, step: u64) -> PointBuilder {
        self.step = Some(step);
        self
    }

    /// Reports the point.
    pub fn record(self, value: f64) {
        if let Some(subscriber) = self.task.dispatch().or_else(subscriber::current) {
            subscriber.on_event(&Event::Point(Point {
                task: self.task.id(),
                series: self.series,
                step: self.step,
                value,
                time: SystemTime::now(),
            }));
        }
    }
}

impl fmt::Debug for PointBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PointBuilder")
            .field("task", &self.task)
            .field("series", &self.series)
            .field("step", &self.step)
            .finish()
    }
}
