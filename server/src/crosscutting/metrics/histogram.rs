use std::time::Duration;

/// Seconds. Small answers take milliseconds, and a film can take minutes
pub const LIMITS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 300.0,
];

/// How many times something took each time
#[derive(Debug, Clone, Default)]
pub struct Histogram {
    /// How many took this limit or less, but more than the previous one
    counts: [u64; LIMITS.len()],
    pub total: u64,
    pub seconds: f64,
}

impl Histogram {
    pub fn add(&mut self, time: Duration) {
        let seconds = time.as_secs_f64();
        let position = LIMITS.iter().position(|limit| seconds <= *limit);

        if let Some(position) = position {
            self.counts[position] += 1;
        }

        self.total += 1;
        self.seconds += seconds;
    }

    /// Each limit, with how many took that or less. It is how Prometheus wants them
    pub fn accumulated(&self) -> Vec<(f64, u64)> {
        let mut sum = 0;

        LIMITS
            .iter()
            .zip(self.counts)
            .map(|(limit, count)| {
                sum += count;

                (*limit, sum)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_accumulate() {
        let mut histogram = Histogram::default();

        for milliseconds in [1, 5, 6, 1000, 999_999] {
            histogram.add(Duration::from_millis(milliseconds));
        }

        let accumulated = histogram.accumulated();

        assert_eq!((accumulated[0], accumulated[1]), ((0.005, 2), (0.01, 3)));
        assert_eq!((accumulated[7], accumulated[13]), ((1.0, 4), (300.0, 4)));
        assert_eq!(histogram.total, 5);
    }
}
