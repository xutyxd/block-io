use std::ops::Range;

/// What part of a blob somebody wants
#[derive(Debug, PartialEq, Eq)]
pub enum RequestedRange {
    Everything,
    /// The end is not included
    Part(Range<u64>),
    /// It starts after the end
    Impossible,
}

/// Reads a header like `bytes=0-99`, `bytes=100-` or `bytes=-50` (the last 50)
///
/// What can not be understood is ignored and everything is sent, as HTTP says. Also several ranges at once.
pub fn parse_range(header: Option<&str>, size: u64) -> RequestedRange {
    let range = header.and_then(|header| header.strip_prefix("bytes="));

    let Some((first, last)) = range.and_then(|range| range.trim().split_once('-')) else {
        return RequestedRange::Everything;
    };

    let (first, last) = match (to_number(first), to_number(last)) {
        // The last bytes. If there are less, all of them
        (Number::Missing, Number::Value(count)) if count > 0 => (size.saturating_sub(count), size),
        (Number::Missing, Number::Value(_)) => return RequestedRange::Impossible,
        (Number::Value(first), Number::Missing) => (first, size),
        // In HTTP the last one is included
        (Number::Value(first), Number::Value(last)) if first <= last => (first, size.min(last.saturating_add(1))),
        _ => return RequestedRange::Everything,
    };

    if first >= size {
        return RequestedRange::Impossible;
    }

    RequestedRange::Part(first..last)
}

enum Number {
    Missing,
    Value(u64),
    Wrong,
}

fn to_number(text: &str) -> Number {
    if text.is_empty() {
        return Number::Missing;
    }
    // Without this, `+5` would also be a number
    if !text.bytes().all(|letter| letter.is_ascii_digit()) {
        return Number::Wrong;
    }

    // Too large for a number: it is after the end of any blob
    Number::Value(text.parse().unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_understand_ranges() {
        for (header, expected) in [
            ("bytes=0-0", 0..1),
            ("bytes=0-99", 0..100),
            ("bytes=10-", 10..100),
            ("bytes=-30", 70..100),
            ("bytes=-500", 0..100),
            ("bytes=90-500", 90..100),
            ("bytes=99-99999999999999999999999", 99..100),
        ] {
            assert_eq!(
                parse_range(Some(header), 100),
                RequestedRange::Part(expected),
                "{header}"
            );
        }
    }

    #[test]
    fn should_know_what_is_impossible() {
        for header in [
            "bytes=100-",
            "bytes=100-200",
            "bytes=-0",
            "bytes=99999999999999999999999-",
        ] {
            assert_eq!(parse_range(Some(header), 100), RequestedRange::Impossible, "{header}");
        }

        assert_eq!(parse_range(Some("bytes=0-"), 0), RequestedRange::Impossible);
    }

    #[test]
    fn should_send_everything_if_it_is_not_understood() {
        for header in [
            "",
            "bytes=",
            "bytes=-",
            "bytes=5-2",
            "bytes=a-b",
            "bytes=0-1,5-6",
            "lines=1-2",
            "bytes=+1-5",
        ] {
            assert_eq!(parse_range(Some(header), 100), RequestedRange::Everything, "{header}");
        }

        assert_eq!(parse_range(None, 100), RequestedRange::Everything);
    }
}
