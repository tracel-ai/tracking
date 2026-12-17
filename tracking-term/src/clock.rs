use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The time a line gives, in seconds since the Unix epoch. A time too far from the epoch to
/// be held is the epoch.
pub fn time(seconds: f64) -> SystemTime {
    UNIX_EPOCH
        .checked_add(duration(seconds))
        .unwrap_or(UNIX_EPOCH)
}

/// The length of time a line gives, in seconds. A negative or non-finite number is no time.
pub fn duration(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{duration, time};
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn time_counts_seconds_from_the_epoch() {
        assert_eq!(time(1.5), UNIX_EPOCH + Duration::from_millis(1500));
    }

    #[test]
    fn a_time_too_far_away_to_be_held_is_the_epoch() {
        assert_eq!(time(1e19), UNIX_EPOCH);
    }

    #[test]
    fn a_negative_duration_is_no_time() {
        assert_eq!(duration(-1.0), Duration::ZERO);
    }

    #[test]
    fn a_duration_that_is_not_a_number_is_no_time() {
        assert_eq!(duration(f64::NAN), Duration::ZERO);
    }
}
