use tracking_core::record::{Better, Metric};
use tracking_jsonl::format::{self, MetricLine};

/// A metric as the tree shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub name: String,
    pub value: f64,
    pub unit: Option<String>,
    pub better: Option<Better>,
}

impl From<&Metric> for Reading {
    fn from(metric: &Metric) -> Reading {
        Reading {
            name: metric.name().to_owned(),
            value: metric.value(),
            unit: metric.unit().map(str::to_owned),
            better: metric.better(),
        }
    }
}

impl From<MetricLine> for Reading {
    fn from(metric: MetricLine) -> Reading {
        let better = match metric.better {
            Some(format::Better::Higher) => Some(Better::Higher),
            Some(format::Better::Lower) => Some(Better::Lower),
            _ => None,
        };
        Reading {
            name: metric.name,
            value: metric.value,
            unit: metric.unit,
            better,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Reading;
    use crate::testing::line;
    use tracking_core::record::Better;
    use tracking_jsonl::format::Line;

    fn reading(better: &str) -> Reading {
        let json = format!(
            r#"{{"type":"metric","origin":"a","name":"m","value":1,"better":"{better}","time":0}}"#
        );
        let Line::Metric(metric) = line(&json) else {
            unreachable!()
        };
        Reading::from(metric)
    }

    #[test]
    fn higher_is_better() {
        assert_eq!(reading("higher").better, Some(Better::Higher));
    }

    #[test]
    fn lower_is_better() {
        assert_eq!(reading("lower").better, Some(Better::Lower));
    }

    #[test]
    fn a_direction_that_is_not_known_is_none() {
        assert_eq!(reading("sideways").better, None);
    }
}
