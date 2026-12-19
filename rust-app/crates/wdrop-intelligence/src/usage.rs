use crate::Provider;

/// TypeSafe Jev input token rate ($0.042 per million input tokens).
const NANODOLLARS_PER_TOKEN: u128 = 42;
pub const JEV_COST_PER_MILLION_TOKENS: f64 = NANODOLLARS_PER_TOKEN as f64 / 1_000.0;

pub fn tracks_usage(provider: Provider) -> bool {
    provider == Provider::Jev
}

pub fn estimated_cost_usd(input_tokens: i64) -> f64 {
    (input_tokens.max(0) as f64) * JEV_COST_PER_MILLION_TOKENS / 1_000_000.0
}

/// Formats USD estimated cost with 1..=3 significant digits matching Swift's
/// `Decimal.FormatStyle.Currency(code: "USD").precision(.significantDigits(1...3))`.
pub fn format_estimated_cost(input_tokens: i64) -> String {
    if input_tokens <= 0 {
        return "$0".to_owned();
    }
    let cost = input_tokens as u128 * NANODOLLARS_PER_TOKEN;
    let unit = 10_u128.pow(cost.ilog10().saturating_sub(2));
    let significant = cost / unit;
    let remainder = cost % unit;
    let round_up = remainder * 2 > unit || (remainder * 2 == unit && significant % 2 == 1);
    let rounded = (significant + u128::from(round_up)) * unit;
    let dollars = rounded / 1_000_000_000;
    let fraction = rounded % 1_000_000_000;
    let formatted = format!("${dollars}.{fraction:09}");
    formatted.trim_end_matches('0').trim_end_matches('.').into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_token_costs_with_significant_digits() {
        assert_eq!(format_estimated_cost(0), "$0");
        assert_eq!(format_estimated_cost(1), "$0.000000042");
        assert_eq!(format_estimated_cost(10_000), "$0.00042");
        assert_eq!(format_estimated_cost(2_500_000), "$0.105");
        assert_eq!(format_estimated_cost(100_000_000), "$4.2");
        assert_eq!(format_estimated_cost(285_000_000), "$12");
        assert_eq!(format_estimated_cost(3_210_000_000), "$135");
        assert!(tracks_usage(Provider::Jev));
        assert!(!tracks_usage(Provider::Decisions));
    }
}
