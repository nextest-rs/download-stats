// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Number formatting.

/// Format a number with thousands separators.
pub fn format_number(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::new();
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            result.push(',');
        }
        result.push(c);
    }
    result.chars().rev().collect()
}

/// Format a number with up to three significant digits, such as `3.56M`.
pub fn format_compact(n: u64) -> String {
    // These limits are where rounding would otherwise produce `1000` or `1000K`.
    let (value, suffix) = if n < 1_000 {
        return n.to_string();
    } else if n < 999_500 {
        (n as f64 / 1e3, "K")
    } else {
        (n as f64 / 1e6, "M")
    };

    let decimals = if value < 9.995 {
        2
    } else if value < 99.95 {
        1
    } else {
        0
    };
    let number = format!("{value:.decimals$}");
    let number = if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        &number
    };
    format!("{number}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_number() {
        let cases = [
            (0, "0"),
            (999, "999"),
            (1_000, "1,000"),
            (62_050_211, "62,050,211"),
        ];
        for (n, expected) in cases {
            assert_eq!(format_number(n), expected, "formatted {n}");
        }
    }

    #[test]
    fn test_format_compact() {
        let cases = [
            (0, "0"),
            (999, "999"),
            (1_000, "1K"),
            (128_906, "129K"),
            (200_000, "200K"),
            (999_499, "999K"),
            (999_500, "1M"),
            (3_561_548, "3.56M"),
            (9_995_000, "10M"),
            (62_050_211, "62.1M"),
            (100_000_000, "100M"),
        ];
        for (n, expected) in cases {
            assert_eq!(format_compact(n), expected, "formatted {n}");
        }
    }
}
