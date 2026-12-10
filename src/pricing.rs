use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct PriceSummary {
    pub priced_count: usize,
    pub min_div: f64,
    pub median_div: f64,
    pub exalted_div: Option<f64>,
}

/// Normalizes mixed-currency listing prices into divines using `divine_values`
/// (currency id -> value of one unit in divines).
pub fn summarize_prices(
    prices: &[(f64, String)],
    divine_values: &HashMap<String, f64>,
) -> Option<PriceSummary> {
    let mut values: Vec<f64> = prices
        .iter()
        .filter_map(|(amount, currency)| {
            divine_values
                .get(&currency.to_ascii_lowercase())
                .map(|unit| amount * unit)
        })
        .filter(|value| value.is_finite() && *value > 0.0)
        .collect();
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);

    let mid = values.len() / 2;
    let median_div = if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) * 0.5
    };

    Some(PriceSummary {
        priced_count: values.len(),
        min_div: values[0],
        median_div,
        exalted_div: divine_values
            .get("exalted")
            .copied()
            .filter(|value| *value > 0.0),
    })
}

pub fn format_price_summary(summary: &PriceSummary) -> String {
    format!(
        "Min ~{} | Median ~{}",
        format_value(summary.min_div, summary.exalted_div),
        format_value(summary.median_div, summary.exalted_div)
    )
}

fn format_value(div: f64, exalted_div: Option<f64>) -> String {
    let exalted = exalted_div.map(|unit| div / unit);
    match (div >= 1.0, exalted) {
        (true, Some(ex)) => format!("{} div ({} ex)", trim_decimals(div, 1), format_exalted(ex)),
        (true, None) => format!("{} div", trim_decimals(div, 1)),
        (false, Some(ex)) => format!("{} ex ({} div)", format_exalted(ex), trim_decimals(div, 2)),
        (false, None) => format!("{} div", trim_decimals(div, 3)),
    }
}

fn format_exalted(value: f64) -> String {
    if value >= 100.0 {
        group_thousands(value.round() as i64)
    } else {
        trim_decimals(value, 1)
    }
}

fn trim_decimals(value: f64, places: usize) -> String {
    let fixed = format!("{value:.places$}");
    if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        fixed
    }
}

fn group_thousands(value: i64) -> String {
    let digits = value.abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if value < 0 {
        out.insert(0, '-');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_values() -> HashMap<String, f64> {
        HashMap::from([
            ("divine".to_string(), 1.0),
            ("exalted".to_string(), 1.0 / 1000.0),
            ("chaos".to_string(), 0.2),
        ])
    }

    #[test]
    fn normalizes_mixed_currencies_into_min_and_median() {
        let prices = vec![
            (2.0, "divine".to_string()),
            (1_000.0, "exalted".to_string()),
            (10.0, "chaos".to_string()),
            (5.0, "unknown-currency".to_string()),
        ];
        let summary = summarize_prices(&prices, &sample_values()).expect("summary");
        assert_eq!(summary.priced_count, 3);
        assert!((summary.min_div - 1.0).abs() < 1e-9);
        assert!((summary.median_div - 2.0).abs() < 1e-9);
        assert_eq!(
            format_price_summary(&summary),
            "Min ~1 div (1,000 ex) | Median ~2 div (2,000 ex)"
        );
    }

    #[test]
    fn formats_sub_divine_prices_in_exalted_first() {
        let prices = vec![(50.0, "exalted".to_string())];
        let summary = summarize_prices(&prices, &sample_values()).expect("summary");
        assert_eq!(
            format_price_summary(&summary),
            "Min ~50 ex (0.05 div) | Median ~50 ex (0.05 div)"
        );
        assert_eq!(summarize_prices(&[], &sample_values()), None);
    }

    #[test]
    fn groups_thousands_with_commas() {
        assert_eq!(group_thousands(1_240), "1,240");
        assert_eq!(group_thousands(12), "12");
        assert_eq!(group_thousands(1_234_567), "1,234,567");
    }
}
