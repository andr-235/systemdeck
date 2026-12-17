/// Parity with Electron's `roundToTenth`: percentage values are rounded to one decimal.
pub fn round_to_tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Parity with Electron's `percentFrom`: zero total yields 0 instead of NaN.
pub fn percent_from(total: u64, part: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    round_to_tenth((part as f64 / total as f64) * 100.0)
}

/// Non-blank string keeps its original value; empty/missing becomes `None`.
pub fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_to_one_decimal() {
        assert_eq!(round_to_tenth(33.33), 33.3);
        assert_eq!(round_to_tenth(33.35), 33.4);
        assert_eq!(round_to_tenth(12.5), 12.5);
        assert_eq!(round_to_tenth(0.0), 0.0);
        assert_eq!(round_to_tenth(100.0), 100.0);
    }

    #[test]
    fn computes_percent_and_blank_strings_like_electron() {
        assert_eq!(percent_from(0, 5), 0.0);
        assert_eq!(percent_from(2000, 100), 5.0);
        assert_eq!(percent_from(239_934_107_648, 89_867_923_456), 37.5);
        assert_eq!(non_empty(Some("  ")), None);
        assert_eq!(non_empty(None), None);
        assert_eq!(non_empty(Some(" NTFS ")), Some(" NTFS ".to_owned()));
    }
}
