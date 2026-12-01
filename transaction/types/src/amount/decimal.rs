// Copyright (c) 2026 The Botho Foundation

use crate::constants::BTH_TO_PICOCREDITS;

/// Parse a decimal BTH value as an exact number of picocredits.
///
/// Accepts decimal exponents and an optional leading plus. Fractional
/// picocredits and values outside the unsigned 64-bit range are rejected.
pub fn parse_bth_amount(input: &str) -> Result<u64, &'static str> {
    let input = input.trim();
    if input.starts_with('-') {
        return Err("Amount cannot be negative");
    }
    let input = input.strip_prefix('+').unwrap_or(input);
    let (mantissa, exponent) = match input.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (
            mantissa,
            exponent
                .parse::<i32>()
                .map_err(|_| "Invalid amount exponent")?,
        ),
        None => (input, 0),
    };
    let (whole, fractional) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.is_empty() && fractional.is_empty() {
        return Err("Invalid amount format");
    }

    // The decimal point in base units lies this many digits to the right of
    // the whole part. Digits beyond that point must all be zero.
    let point =
        whole.len() as i128 + i128::from(BTH_TO_PICOCREDITS.ilog10()) + i128::from(exponent);
    let mut value = 0u64;
    let mut digits = 0i128;
    for byte in whole.bytes().chain(fractional.bytes()) {
        if !byte.is_ascii_digit() {
            return Err("Invalid amount format");
        }
        let digit = byte - b'0';
        if digits < point {
            value = value
                .checked_mul(10)
                .and_then(|v| v.checked_add(u64::from(digit)))
                .ok_or("Amount exceeds the picocredit range")?;
        } else if digit != 0 {
            return Err("Amount must be a whole number of picocredits");
        }
        digits += 1;
    }
    if value != 0 && point > digits {
        let padding =
            u32::try_from(point - digits).map_err(|_| "Amount exceeds the picocredit range")?;
        value = 10u64
            .checked_pow(padding)
            .and_then(|scale| value.checked_mul(scale))
            .ok_or("Amount exceeds the picocredit range")?;
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_and_exponents_preserve_exact_base_units() {
        for (input, expected) in [
            (".000000000001", 1),
            (" +1E-12 ", 1),
            ("1.", BTH_TO_PICOCREDITS),
            ("0.00000000000100000", 1),
            ("9007.199254740993", 9_007_199_254_740_993),
            ("1844674407370955161500e-14", u64::MAX),
            ("18446744.073709551615", u64::MAX),
            ("0e2147483647", 0),
        ] {
            assert_eq!(parse_bth_amount(input), Ok(expected), "{input}");
        }
    }

    #[test]
    fn rejects_unrepresentable_values_and_invalid_syntax() {
        for input in [
            "",
            ".",
            "+",
            "-1",
            "1.1.0",
            "NaN",
            "inf",
            "1E",
            "1e2e3",
            ".0000000000001",
            "1e-2147483648",
            "1e2147483647",
            "18446744.073709551616",
        ] {
            assert!(parse_bth_amount(input).is_err(), "{input}");
        }
    }
}
