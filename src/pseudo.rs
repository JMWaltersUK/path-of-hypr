use crate::parser::{AffixKind, AffixSlot, ParsedAffix};

#[derive(Default)]
struct Tally {
    total: f64,
    lines: u32,
}

impl Tally {
    fn add(&mut self, value: f64) {
        self.total += value;
        self.lines += 1;
    }
}

#[derive(Default)]
struct Totals {
    fire: Tally,
    cold: Tally,
    lightning: Tally,
    chaos: Tally,
    all_elemental: Tally,
    strength: Tally,
    dexterity: Tally,
    intelligence: Tally,
    all_attributes: Tally,
    life: Tally,
    mana: Tally,
}

impl Totals {
    fn elemental_total(&self) -> f64 {
        self.fire.total
            + self.cold.total
            + self.lightning.total
            + 3.0 * self.all_elemental.total
    }

    fn elemental_lines(&self) -> u32 {
        self.fire.lines + self.cold.lines + self.lightning.lines + self.all_elemental.lines
    }

    fn attribute_total(&self) -> f64 {
        self.strength.total
            + self.dexterity.total
            + self.intelligence.total
            + 3.0 * self.all_attributes.total
    }

    fn attribute_lines(&self) -> u32 {
        self.strength.lines
            + self.dexterity.lines
            + self.intelligence.lines
            + self.all_attributes.lines
    }
}

/// Builds combined "total" rows (mirroring the Trade 2 `pseudo` stat group) from the
/// individual affix lines. A row is only emitted when at least two lines contribute,
/// since a single contributing line would just duplicate that affix.
pub fn compute_pseudo_affixes(affixes: &[ParsedAffix]) -> Vec<ParsedAffix> {
    let mut totals = Totals::default();
    for affix in affixes {
        let Some(value) = affix.rolled_value else {
            continue;
        };
        let template = affix.stat_template.trim().to_ascii_lowercase().replace("+#", "#");
        let tally = match template.as_str() {
            "#% to fire resistance" => &mut totals.fire,
            "#% to cold resistance" => &mut totals.cold,
            "#% to lightning resistance" => &mut totals.lightning,
            "#% to chaos resistance" => &mut totals.chaos,
            "#% to all elemental resistances" => &mut totals.all_elemental,
            "# to strength" => &mut totals.strength,
            "# to dexterity" => &mut totals.dexterity,
            "# to intelligence" => &mut totals.intelligence,
            "# to all attributes" => &mut totals.all_attributes,
            "# to maximum life" => &mut totals.life,
            "# to maximum mana" => &mut totals.mana,
            _ => continue,
        };
        tally.add(value);
    }

    let mut rows = Vec::new();
    let elemental_total = totals.elemental_total();

    if totals.elemental_lines() >= 2 {
        rows.push(pseudo_row("+#% total Elemental Resistance", "%", elemental_total));
    }
    if totals.chaos.lines >= 1 && totals.elemental_lines() >= 1 {
        rows.push(pseudo_row(
            "+#% total Resistance",
            "%",
            elemental_total + totals.chaos.total,
        ));
    }
    if totals.attribute_lines() >= 2 {
        rows.push(pseudo_row("+# total to Attributes", "", totals.attribute_total()));
    }
    if totals.life.lines >= 2 {
        rows.push(pseudo_row("+# total maximum Life", "", totals.life.total));
    }
    if totals.mana.lines >= 2 {
        rows.push(pseudo_row("+# total maximum Mana", "", totals.mana.total));
    }
    rows
}

fn pseudo_row(stat_template: &str, unit_suffix: &str, total: f64) -> ParsedAffix {
    let display_text = stat_template.replacen("#%", &format!("{}%", format_total(total)), 1);
    let display_text = if unit_suffix.is_empty() {
        display_text.replacen('#', &format_total(total), 1)
    } else {
        display_text
    };

    ParsedAffix {
        kind: AffixKind::Pseudo,
        slot: AffixSlot::Pseudo,
        display_text,
        stat_template: stat_template.to_string(),
        tier: None,
        rolled_value: Some(total),
        default_min: Some(total),
        default_max: None,
    }
}

fn format_total(value: f64) -> String {
    if value.fract().abs() < 1e-6 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(template: &str, value: f64) -> ParsedAffix {
        ParsedAffix {
            kind: AffixKind::Explicit,
            slot: AffixSlot::Suffix,
            display_text: template.to_string(),
            stat_template: template.to_string(),
            tier: Some(1),
            rolled_value: Some(value),
            default_min: Some(value),
            default_max: None,
        }
    }

    #[test]
    fn sums_elemental_resistances_including_all_elemental_lines() {
        let rows = compute_pseudo_affixes(&[
            line("+#% to Fire Resistance", 30.0),
            line("+#% to Cold Resistance", 20.0),
            line("+#% to all Elemental Resistances", 10.0),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].stat_template, "+#% total Elemental Resistance");
        assert_eq!(rows[0].display_text, "+80% total Elemental Resistance");
        assert_eq!(rows[0].rolled_value, Some(80.0));
        assert_eq!(rows[0].kind, AffixKind::Pseudo);
        assert_eq!(rows[0].slot, AffixSlot::Pseudo);
    }

    #[test]
    fn adds_total_resistance_when_chaos_and_elemental_lines_exist() {
        let rows = compute_pseudo_affixes(&[
            line("+#% to Fire Resistance", 30.0),
            line("+#% to Chaos Resistance", 15.0),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].display_text, "+45% total Resistance");
    }

    #[test]
    fn sums_attributes_and_life_but_skips_single_line_totals() {
        let rows = compute_pseudo_affixes(&[
            line("+# to Strength", 20.0),
            line("+# to all Attributes", 5.0),
            line("+# to maximum Life", 90.0),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].stat_template, "+# total to Attributes");
        assert_eq!(rows[0].display_text, "+35 total to Attributes");
    }
}
