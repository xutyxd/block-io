/// Bytes of a text like `500GiB`, `500Gi` (Kubernetes) or `1024`
pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let end = text.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(text.len());
    let (number, unit) = text.split_at(end);

    let power = match unit.trim().trim_end_matches('B') {
        "" => 0,
        "Ki" => 1,
        "Mi" => 2,
        "Gi" => 3,
        "Ti" => 4,
        _ => return None,
    };

    number.parse::<u64>().ok()?.checked_mul(1024_u64.pow(power))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_understand_sizes() {
        assert_eq!(parse_size("1024"), Some(1024));
        assert_eq!(parse_size("2KiB"), Some(2048));
        assert_eq!(parse_size("500Gi"), Some(500 << 30));
        assert_eq!(parse_size(" 2 TiB "), Some(2 << 40));

        for wrong in ["", "GiB", "-1", "1.5GiB", "5GB", "5 bananas", "99999999999TiB"] {
            assert_eq!(parse_size(wrong), None, "{wrong}");
        }
    }
}
