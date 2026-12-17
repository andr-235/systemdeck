/// Parity with Electron's `roundToTenth`: percentage values are rounded to one decimal.
pub fn round_to_tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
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
}
