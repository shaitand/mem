// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The number representation (SPEC.md section 4, "Numbers").
//!
//! Every weight, average and share is an IEEE 754 double. Thinking amounts
//! are whole numbers. Wall time is read by one rule only (section 22.1,
//! rule 9) and is always handed in by the caller: nothing in the engine reads
//! a clock.

use serde::{Deserialize, Serialize};

/// A learned weight, in turns' worth of thought (section 5.3).
pub type Weight = f64;

/// A share: a fraction of the thinking of one turn, from 0 to 1 (section 4).
pub type Share = f64;

/// A nearness in meaning on the calibrated scale, from 0 to 1 (section 6.3).
pub type Nearness = f64;

/// A whole amount of thinking, in the unit of the attention method
/// (sections 4 and 11).
pub type Thinking = u64;

/// Wall time in milliseconds since the Unix epoch. Used only to close a turn
/// its session abandoned (section 22.1, rule 9).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct WallMs(pub u64);

/// Writes a double as the shortest decimal that reads back to the same value
/// (section 4, "Numbers"). Gives `None` for a value that is not finite: such
/// a value is never a stored number.
pub fn export_decimal(x: f64) -> Option<String> {
    if x.is_finite() {
        // The debug form of a double is the shortest digits that round-trip.
        Some(format!("{x:?}"))
    } else {
        None
    }
}

/// Reads a decimal written by [`export_decimal`]. Gives `None` for text that
/// is not a finite number.
pub fn parse_decimal(s: &str) -> Option<f64> {
    let x: f64 = s.trim().parse().ok()?;
    x.is_finite().then_some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r4_12_export_decimal_reads_back_bit_for_bit() {
        let values = [
            0.0,
            -0.0,
            0.1,
            0.1 + 0.2,
            1.0 / 3.0,
            0.074_418_604_651_162_8,
            -0.105_581_395_348_837_2,
            5e-324,
            f64::MAX,
            f64::MIN_POSITIVE,
            1e21,
            123_456_789.123_456_79,
        ];
        for v in values {
            let text = export_decimal(v).expect("finite");
            let back = parse_decimal(&text).expect("reads back");
            assert_eq!(back.to_bits(), v.to_bits(), "{v:e} written as {text}");
        }
    }

    #[test]
    fn r4_12_export_decimal_is_the_shortest_form() {
        assert_eq!(export_decimal(0.1).as_deref(), Some("0.1"));
        assert_eq!(export_decimal(0.3).as_deref(), Some("0.3"));
        // 0.1 + 0.2 is not 0.3, and needs all its digits to read back.
        assert_eq!(
            export_decimal(0.1 + 0.2).as_deref(),
            Some("0.30000000000000004")
        );
    }

    #[test]
    fn r4_12_a_value_that_is_not_finite_is_never_written_or_read() {
        assert_eq!(export_decimal(f64::NAN), None);
        assert_eq!(export_decimal(f64::INFINITY), None);
        assert_eq!(export_decimal(f64::NEG_INFINITY), None);
        assert_eq!(parse_decimal("NaN"), None);
        assert_eq!(parse_decimal("inf"), None);
        assert_eq!(parse_decimal("1e999"), None);
        assert_eq!(parse_decimal("abc"), None);
    }
}
