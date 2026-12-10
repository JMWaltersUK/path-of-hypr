use crate::config::RangeMode;
use crate::parser::ParsedAffix;

/// Computes the min/max values pre-filled into an affix row according to the user's
/// configured default roll range behavior.
pub fn prefill_bounds(
    affix: &ParsedAffix,
    mode: RangeMode,
    percent: u8,
) -> (Option<f64>, Option<f64>) {
    let Some(rolled) = affix.rolled_value else {
        return (affix.default_min, affix.default_max);
    };

    match mode {
        RangeMode::Tier => (affix.default_min, affix.default_max),
        RangeMode::MinOnly => (affix.default_min.or(Some(rolled)), None),
        RangeMode::Exact => (Some(rolled), Some(rolled)),
        RangeMode::Percent => {
            if rolled <= 0.0 {
                return (affix.default_min, affix.default_max);
            }
            let scaled = rolled * f64::from(percent) / 100.0;
            (Some(floor_to_roll_precision(rolled, scaled)), None)
        }
    }
}

fn floor_to_roll_precision(rolled: f64, scaled: f64) -> f64 {
    if rolled.fract().abs() < 1e-9 {
        scaled.floor()
    } else {
        (scaled * 100.0).floor() / 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{AffixKind, AffixSlot};

    fn affix(rolled: Option<f64>, min: Option<f64>, max: Option<f64>) -> ParsedAffix {
        ParsedAffix {
            kind: AffixKind::Explicit,
            slot: AffixSlot::Prefix,
            display_text: String::new(),
            stat_template: String::new(),
            tier: Some(1),
            rolled_value: rolled,
            default_min: min,
            default_max: max,
        }
    }

    #[test]
    fn applies_each_range_mode_to_rolled_values() {
        let roll = affix(Some(100.0), Some(90.0), Some(110.0));
        assert_eq!(prefill_bounds(&roll, RangeMode::Tier, 90), (Some(90.0), Some(110.0)));
        assert_eq!(prefill_bounds(&roll, RangeMode::MinOnly, 90), (Some(90.0), None));
        assert_eq!(prefill_bounds(&roll, RangeMode::Exact, 90), (Some(100.0), Some(100.0)));
        assert_eq!(prefill_bounds(&roll, RangeMode::Percent, 90), (Some(90.0), None));
        assert_eq!(prefill_bounds(&roll, RangeMode::Percent, 85), (Some(85.0), None));
    }

    #[test]
    fn leaves_unrolled_affixes_untouched() {
        let flat = affix(None, None, None);
        assert_eq!(prefill_bounds(&flat, RangeMode::Percent, 90), (None, None));
        assert_eq!(prefill_bounds(&flat, RangeMode::Exact, 90), (None, None));

        let negative = affix(Some(-10.0), Some(-12.0), None);
        assert_eq!(
            prefill_bounds(&negative, RangeMode::Percent, 90),
            (Some(-12.0), None)
        );
    }

    #[test]
    fn floors_fractional_rolls_to_two_decimals() {
        let roll = affix(Some(22.6), Some(18.1), Some(27.9));
        assert_eq!(prefill_bounds(&roll, RangeMode::Percent, 90), (Some(20.34), None));
    }
}
