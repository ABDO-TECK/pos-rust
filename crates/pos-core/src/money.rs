use rust_decimal::{Decimal, RoundingStrategy};

/// Rounds a monetary amount to 2 decimal places using midpoint away-from-zero,
/// matching standard retail POS accounting rules.
pub fn round_currency(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn rounds_currency_midpoint_away_from_zero() {
        let a = Decimal::from_str("10.005").expect("valid decimal");
        let b = Decimal::from_str("10.004").expect("valid decimal");
        let c = Decimal::from_str("-1.235").expect("valid decimal");

        assert_eq!(
            round_currency(a),
            Decimal::from_str("10.01").expect("valid decimal")
        );
        assert_eq!(
            round_currency(b),
            Decimal::from_str("10.00").expect("valid decimal")
        );
        assert_eq!(
            round_currency(c),
            Decimal::from_str("-1.24").expect("valid decimal")
        );
    }
}
