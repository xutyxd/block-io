use std::fmt::Display;

use super::Histogram;

/// Writes metrics in the text format of Prometheus, that VictoriaMetrics also reads
#[derive(Default)]
pub struct MetricsText {
    text: String,
}

impl MetricsText {
    /// Something that goes up and down
    pub fn gauge(&mut self, name: &str, help: &str, value: impl Display) {
        self.family(name, "gauge", help);
        self.sample(name, &[], value);
    }

    /// Something that only goes up, until the service starts again
    pub fn counter(&mut self, name: &str, help: &str, value: impl Display) {
        self.family(name, "counter", help);
        self.sample(name, &[], value);
    }

    /// Explains the samples that go after it
    pub fn family(&mut self, name: &str, kind: &str, help: &str) {
        self.text += &format!("# HELP {name} {help}\n# TYPE {name} {kind}\n");
    }

    pub fn sample(&mut self, name: &str, labels: &[(&str, &str)], value: impl Display) {
        let labels: Vec<_> = labels
            .iter()
            .map(|(label, value)| format!("{label}=\"{}\"", escape(value)))
            .collect();

        if labels.is_empty() {
            self.text += &format!("{name} {value}\n");
        } else {
            self.text += &format!("{name}{{{}}} {value}\n", labels.join(","));
        }
    }

    pub fn histogram(&mut self, name: &str, labels: &[(&str, &str)], histogram: &Histogram) {
        let bucket = format!("{name}_bucket");

        for (limit, count) in histogram.accumulated() {
            let limit = limit.to_string();
            self.sample(&bucket, &[labels, &[("le", &limit)]].concat(), count);
        }

        self.sample(&bucket, &[labels, &[("le", "+Inf")]].concat(), histogram.total);
        self.sample(&format!("{name}_sum"), labels, histogram.seconds);
        self.sample(&format!("{name}_count"), labels, histogram.total);
    }

    pub fn finish(self) -> String {
        self.text
    }
}

fn escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn should_write_the_format_of_prometheus() {
        let mut text = MetricsText::default();
        text.gauge("files", "How many", 3);
        text.family("requests_total", "counter", "Answered");
        text.sample("requests_total", &[("route", "/a\"b\\c\n"), ("status", "200")], 7);

        assert_eq!(
            text.finish(),
            "# HELP files How many\n# TYPE files gauge\nfiles 3\n\
             # HELP requests_total Answered\n# TYPE requests_total counter\n\
             requests_total{route=\"/a\\\"b\\\\c\\n\",status=\"200\"} 7\n"
        );
    }

    #[test]
    fn should_write_a_histogram() {
        let mut histogram = Histogram::default();
        histogram.add(Duration::from_millis(500));
        histogram.add(Duration::from_secs(1000));
        let mut text = MetricsText::default();
        text.histogram("time", &[("route", "/a")], &histogram);
        let text = text.finish();

        assert!(text.contains("time_bucket{route=\"/a\",le=\"0.25\"} 0\n"));
        assert!(text.contains("time_bucket{route=\"/a\",le=\"0.5\"} 1\n"));
        assert!(text.ends_with(
            "time_bucket{route=\"/a\",le=\"+Inf\"} 2\ntime_sum{route=\"/a\"} 1000.5\ntime_count{route=\"/a\"} 2\n"
        ));
    }
}
