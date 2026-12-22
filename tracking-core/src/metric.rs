use std::time::Duration;

/// A value a metric can record: a number, or a [`Duration`].
///
/// Metrics are stored as an `f64`, so an integer above 2^53 is rounded.
///
/// Implement it for a type of your own to record it directly:
///
/// ```
/// use tracking_core::MetricValue;
///
/// struct Bytes(u64);
///
/// impl MetricValue for Bytes {
///     fn to_f64(&self, _unit: Option<&str>) -> f64 {
///         self.0 as f64
///     }
///
///     fn default_unit(&self) -> Option<&'static str> {
///         Some("B")
///     }
/// }
///
/// # let task = tracking_core::Task::none();
/// task.metric("downloaded").record(Bytes(4096));
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be recorded as a metric",
    label = "expected a number or a `Duration`"
)]
pub trait MetricValue {
    /// Returns the value as a number.
    ///
    /// `unit` is the unit the metric is recorded in: the one it was given, or else
    /// [`default_unit`](MetricValue::default_unit). A type that knows its unit, like
    /// [`Duration`], converts to it. A plain number ignores it.
    fn to_f64(&self, unit: Option<&str>) -> f64;

    /// Returns the unit of a metric that wasn't given one. The default is none.
    fn default_unit(&self) -> Option<&'static str> {
        None
    }
}

impl<T: MetricValue + ?Sized> MetricValue for &T {
    #[inline]
    fn to_f64(&self, unit: Option<&str>) -> f64 {
        (**self).to_f64(unit)
    }

    #[inline]
    fn default_unit(&self) -> Option<&'static str> {
        (**self).default_unit()
    }
}

/// Recorded in the metric's unit if it is `"ns"`, `"us"`, `"µs"`, `"ms"`, `"s"`, `"min"` or
/// `"h"`, and in seconds otherwise. The default unit is `"s"`.
impl MetricValue for Duration {
    fn to_f64(&self, unit: Option<&str>) -> f64 {
        let seconds = self.as_secs_f64();
        match unit {
            Some("ns") => seconds * 1e9,
            // The micro sign and the Greek letter mu look the same.
            Some("us" | "\u{b5}s" | "\u{3bc}s") => seconds * 1e6,
            Some("ms") => seconds * 1e3,
            Some("min") => seconds / 60.0,
            Some("h") => seconds / 3600.0,
            _ => seconds,
        }
    }

    fn default_unit(&self) -> Option<&'static str> {
        Some("s")
    }
}

macro_rules! numbers {
    ($($ty:ty),*) => {
        $(
            impl MetricValue for $ty {
                #[inline]
                fn to_f64(&self, _unit: Option<&str>) -> f64 {
                    *self as f64
                }
            }
        )*
    };
}

numbers!(
    i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize, f32, f64
);

#[cfg(test)]
mod tests {
    use super::MetricValue;
    use std::time::Duration;

    #[test]
    fn a_duration_converts_to_the_unit_of_its_metric() {
        let duration = Duration::from_millis(90_000);

        let values = ["us", "ms", "s", "min"].map(|unit| duration.to_f64(Some(unit)));

        assert_eq!(values, [90e6, 90e3, 90.0, 1.5]);
    }

    #[test]
    fn a_duration_is_in_seconds_for_a_unit_that_is_not_a_time() {
        assert_eq!(Duration::from_millis(1500).to_f64(Some("laps")), 1.5);
    }
}
