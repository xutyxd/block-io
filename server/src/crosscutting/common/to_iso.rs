use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970, with decimals
pub fn now() -> f64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);

    elapsed.map(|elapsed| elapsed.as_secs_f64()).unwrap_or(0.0)
}

/// Like `new Date(seconds * 1000).toISOString()`
pub fn to_iso(seconds: f64) -> String {
    let milliseconds = (seconds * 1000.0) as u64;
    let (days, rest) = (milliseconds / 86_400_000, milliseconds % 86_400_000);
    let (year, month, day) = to_date(days);
    let (hour, minute, second) = (rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60);

    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        rest % 1000
    )
}

/// Year, month and day, from the days since 1970
fn to_date(days: u64) -> (u64, u64, u64) {
    let mut rest = days;
    let mut year = 1970;

    while rest >= days_of_year(year) {
        rest -= days_of_year(year);
        year += 1;
    }

    let february = days_of_year(year) - 337;
    let mut month = 1;

    for days_of_month in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if rest < days_of_month {
            break;
        }

        rest -= days_of_month;
        month += 1;
    }

    (year, month, rest + 1)
}

fn days_of_year(year: u64) -> u64 {
    let is_leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));

    if is_leap { 366 } else { 365 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_write_dates() {
        assert_eq!(to_iso(0.0), "1970-01-01T00:00:00.000Z");
        assert_eq!(to_iso(951_782_400.0), "2000-02-29T00:00:00.000Z");
        assert_eq!(to_iso(1_735_689_599.999), "2024-12-31T23:59:59.999Z");
        assert_eq!(to_iso(1_798_156_800.5), "2026-12-25T00:00:00.500Z");
        assert_eq!(to_iso(4_107_542_400.0), "2100-03-01T00:00:00.000Z");
    }
}
