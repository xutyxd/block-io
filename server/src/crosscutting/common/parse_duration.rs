use std::time::Duration;

/// Time of a text like `30s`, `15m`, `24h` or `7d`. Also `0`, which does not need a unit
pub fn parse_duration(text: &str) -> Option<Duration> {
    let text = text.trim();

    if text == "0" {
        return Some(Duration::ZERO);
    }

    let end = text.find(|letter: char| !letter.is_ascii_digit())?;
    let (number, unit) = text.split_at(end);

    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        "d" => 24 * 60 * 60,
        _ => return None,
    };

    number
        .parse::<u64>()
        .ok()?
        .checked_mul(seconds)
        .map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_understand_times() {
        assert_eq!(parse_duration("0"), Some(Duration::ZERO));
        assert_eq!(parse_duration("90s"), Some(Duration::from_secs(90)));
        assert_eq!(parse_duration("2h"), Some(Duration::from_secs(7200)));
        assert_eq!(parse_duration("7d"), Some(Duration::from_secs(604_800)));

        for wrong in ["", "10", "h", "1.5h", "-1s", "3 weeks"] {
            assert_eq!(parse_duration(wrong), None, "{wrong}");
        }
    }
}
