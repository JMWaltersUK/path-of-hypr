#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemRarity {
    Normal,
    Magic,
    Rare,
    Unique,
    Currency,
    Gem,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AffixKind {
    Implicit,
    Explicit,
    Enchant,
    Rune,
    Fractured,
    Crafted,
    Desecrated,
    Sanctum,
    Pseudo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AffixSlot {
    Implicit,
    Prefix,
    Suffix,
    Enchant,
    Rune,
    Pseudo,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedAffix {
    pub kind: AffixKind,
    pub slot: AffixSlot,
    pub display_text: String,
    pub stat_template: String,
    pub tier: Option<u32>,
    pub rolled_value: Option<f64>,
    pub default_min: Option<f64>,
    pub default_max: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemProperties {
    pub quality: Option<u32>,
    pub armour: Option<u32>,
    pub evasion: Option<u32>,
    pub energy_shield: Option<u32>,
    pub block_chance: Option<u32>,
    pub spirit: Option<u32>,
    pub physical_dps: Option<f64>,
    pub elemental_dps: Option<f64>,
    pub total_dps: Option<f64>,
    pub attacks_per_second: Option<f64>,
    pub crit_chance: Option<f64>,
    pub sockets: Option<u32>,
    pub gem_level: Option<u32>,
    pub waystone_tier: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedItem {
    pub item_class: String,
    pub rarity: ItemRarity,
    pub name: Option<String>,
    pub base_type: String,
    pub item_level: Option<u32>,
    pub required_level: Option<u32>,
    pub stack_size: Option<u32>,
    pub properties: ItemProperties,
    pub corrupted: bool,
    pub mirrored: bool,
    pub unidentified: bool,
    pub affixes: Vec<ParsedAffix>,
}

impl ParsedItem {
    pub fn display_title(&self) -> String {
        match &self.name {
            Some(name) if !name.is_empty() && name != &self.base_type => {
                format!("{name} {}", self.base_type)
            }
            _ => self.base_type.clone(),
        }
    }

    pub fn icon_cache_key(&self) -> String {
        if self.rarity == ItemRarity::Unique
            && let Some(name) = &self.name
            && !name.is_empty()
        {
            return format!("unique:{}", name.to_ascii_lowercase());
        }
        format!("base:{}", self.base_type.to_ascii_lowercase())
    }
}

pub fn parse_poe2_item(raw: &str) -> ParsedItem {
    let cleaned = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let sections: Vec<Vec<&str>> = cleaned
        .split("--------")
        .map(|section| {
            section
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|lines| !lines.is_empty())
        .collect();

    let mut item_class = String::new();
    let mut rarity = ItemRarity::Other;
    let mut name: Option<String> = None;
    let mut base_type = String::new();
    let mut item_level: Option<u32> = None;
    let mut required_level: Option<u32> = None;
    let mut stack_size: Option<u32> = None;
    let mut properties = ItemProperties::default();
    let mut phys_avg_dmg: Option<f64> = None;
    let mut ele_avg_dmg: Option<f64> = None;
    let mut chaos_avg_dmg: Option<f64> = None;
    let mut corrupted = false;
    let mut mirrored = false;
    let mut unidentified = false;
    let mut affixes = Vec::new();

    // Find the section containing Item Class / Rarity (skipping any leading unusable-item banner).
    let header_idx = sections
        .iter()
        .position(|sec| {
            sec.iter()
                .any(|l| l.starts_with("Item Class:") || l.starts_with("Rarity:"))
        })
        .unwrap_or(0);

    let mut body_start = header_idx + 1;
    if let Some(header) = sections.get(header_idx) {
        let mut header_names = Vec::new();
        for &line in header {
            if is_unusable_warning(line) {
                continue;
            } else if let Some(rest) = line.strip_prefix("Item Class:") {
                item_class = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("Rarity:") {
                rarity = parse_rarity(rest.trim());
            } else {
                header_names.push(line);
            }
        }

        // PoE 2 sometimes separates the unusable-item banner from the item name/base with `--------`.
        if header_names.is_empty()
            && let Some(next_sec) = sections.get(body_start)
            && !section_has_affix_markers(next_sec)
            && !next_sec
                .first()
                .is_some_and(|first| first.contains(':') && !first.ends_with(':'))
        {
            for &line in next_sec {
                if !is_unusable_warning(line) {
                    header_names.push(line);
                }
            }
            body_start += 1;
        }

        match header_names.as_slice() {
            [first, second, ..] => {
                name = Some((*first).to_string());
                base_type = (*second).to_string();
            }
            [only] => {
                base_type = (*only).to_string();
            }
            [] => {}
        }
    }

    let has_advanced_headers = sections
        .iter()
        .skip(body_start)
        .any(|section| section.iter().any(|line| is_brace_header(line)));

    for section in sections.iter().skip(body_start) {
        if section.len() == 1 && is_unusable_warning(section[0]) {
            continue;
        }
        if section.len() == 1 {
            let single = section[0];
            if single.eq_ignore_ascii_case("Corrupted") {
                corrupted = true;
                continue;
            }
            if single.eq_ignore_ascii_case("Mirrored") {
                mirrored = true;
                continue;
            }
            if single.eq_ignore_ascii_case("Unidentified") {
                unidentified = true;
                continue;
            }
            if single.eq_ignore_ascii_case("Split")
                || single.eq_ignore_ascii_case("Sanctified")
                || single.eq_ignore_ascii_case("Foil")
            {
                continue;
            }
        }
        if let Some(ilvl) = section
            .iter()
            .find_map(|line| line.strip_prefix("Item Level:").and_then(|v| v.trim().parse::<u32>().ok()))
        {
            item_level = Some(ilvl);
            continue;
        }
        if let Some(req_lvl) = parse_required_level(section) {
            required_level = Some(req_lvl);
            continue;
        }
        if let Some(stack) = section
            .iter()
            .find_map(|line| line.strip_prefix("Stack Size:").and_then(parse_leading_u32))
        {
            stack_size = Some(stack);
            continue;
        }
        // Gems and currency (including uncut gems) have no rollable affixes; only their
        // level, quality, and socket lines are meaningful for pricing.
        if matches!(rarity, ItemRarity::Gem | ItemRarity::Currency) {
            parse_gem_properties(section, &mut properties);
            continue;
        }
        if is_non_affix_section(section) {
            parse_item_properties(
                section,
                &mut properties,
                &mut phys_avg_dmg,
                &mut ele_avg_dmg,
                &mut chaos_avg_dmg,
            );
            continue;
        }
        if has_advanced_headers && !section_has_affix_markers(section) {
            continue;
        }

        parse_affix_section(section, &mut affixes);
    }

    if let Some(aps) = properties.attacks_per_second
        && aps > 0.0
    {
        if let Some(p) = phys_avg_dmg {
            properties.physical_dps = Some(round_1(p * aps));
        }
        if let Some(e) = ele_avg_dmg {
            properties.elemental_dps = Some(round_1(e * aps));
        }
        let total_avg =
            phys_avg_dmg.unwrap_or(0.0) + ele_avg_dmg.unwrap_or(0.0) + chaos_avg_dmg.unwrap_or(0.0);
        if total_avg > 0.0 {
            properties.total_dps = Some(round_1(total_avg * aps));
        }
    }

    let pseudo_affixes = crate::pseudo::compute_pseudo_affixes(&affixes);
    affixes.extend(pseudo_affixes);

    ParsedItem {
        item_class,
        rarity,
        name,
        base_type,
        item_level,
        required_level,
        stack_size,
        properties,
        corrupted,
        mirrored,
        unidentified,
        affixes,
    }
}

fn parse_rarity(raw: &str) -> ItemRarity {
    match raw.to_ascii_lowercase().as_str() {
        "normal" => ItemRarity::Normal,
        "magic" => ItemRarity::Magic,
        "rare" => ItemRarity::Rare,
        "unique" => ItemRarity::Unique,
        "currency" => ItemRarity::Currency,
        "gem" => ItemRarity::Gem,
        _ => ItemRarity::Other,
    }
}

fn is_non_affix_section(lines: &[&str]) -> bool {
    let Some(&first) = lines.first() else {
        return true;
    };

    if first.starts_with("Requirements:")
        || first.starts_with("Requires:")
        || first.starts_with("Sockets:")
        || first.starts_with("Quality:")
        || first.starts_with("Armour:")
        || first.starts_with("Evasion Rating:")
        || first.starts_with("Energy Shield:")
        || first.starts_with("Block chance:")
        || first.starts_with("Chance to Block:")
        || first.starts_with("Spirit:")
        || first.starts_with("Physical Damage:")
        || first.starts_with("Elemental Damage:")
        || first.starts_with("Chaos Damage:")
        || first.starts_with("Critical Hit Chance:")
        || first.starts_with("Attacks per Second:")
        || first.starts_with("Weapon Range:")
        || first.starts_with("Waystone Tier:")
        || first.starts_with("Level:")
        || first.starts_with("Stack Size:")
        || first.starts_with("Note:")
        || first.starts_with("Place into ")
        || first.starts_with("Right click ")
    {
        return true;
    }

    // Flavor text on uniques has no digits, no advanced mod braces, and no mod tag.
    if lines.iter().all(|line| {
        !line.starts_with('{')
            && !line.chars().any(|c| c.is_ascii_digit())
            && !has_known_affix_suffix(line)
    }) && lines.len() >= 2
    {
        return true;
    }

    false
}

fn is_unusable_warning(line: &str) -> bool {
    line.trim()
        .to_ascii_lowercase()
        .starts_with("you cannot use this item")
}

fn is_brace_header(line: &str) -> bool {
    line.starts_with('{') && line.ends_with('}')
}

fn section_has_affix_markers(lines: &[&str]) -> bool {
    lines
        .iter()
        .any(|line| is_brace_header(line) || has_known_affix_suffix(line))
}

fn parse_required_level(lines: &[&str]) -> Option<u32> {
    let first = *lines.first()?;
    if first.starts_with("Requirements:") {
        for &line in lines.iter().skip(1) {
            if let Some(rest) = line.strip_prefix("Level:") {
                return parse_leading_u32(rest);
            }
        }
        return None;
    }
    if let Some(rest) = first.strip_prefix("Requires:") {
        let lower = rest.to_ascii_lowercase();
        if let Some(idx) = lower.find("level") {
            return parse_leading_u32(&rest[idx + "level".len()..]);
        }
    }
    None
}

fn parse_leading_u32(raw: &str) -> Option<u32> {
    let trimmed = raw.trim_start_matches(|c: char| !c.is_ascii_digit());
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u32>().ok()
    }
}

fn parse_item_properties(
    lines: &[&str],
    props: &mut ItemProperties,
    phys_avg: &mut Option<f64>,
    ele_avg: &mut Option<f64>,
    chaos_avg: &mut Option<f64>,
) {
    if lines.first().is_some_and(|l| l.starts_with("Requirements:") || l.starts_with("Requires:")) {
        return;
    }

    for &line in lines {
        if let Some(rest) = line.strip_prefix("Quality:") {
            props.quality = parse_leading_u32(rest);
        } else if let Some(rest) = line.strip_prefix("Armour:") {
            props.armour = parse_leading_u32(rest);
        } else if let Some(rest) = line.strip_prefix("Evasion Rating:") {
            props.evasion = parse_leading_u32(rest);
        } else if let Some(rest) = line.strip_prefix("Energy Shield:") {
            props.energy_shield = parse_leading_u32(rest);
        } else if let Some(rest) = line
            .strip_prefix("Block chance:")
            .or_else(|| line.strip_prefix("Chance to Block:"))
        {
            props.block_chance = parse_leading_u32(rest);
        } else if let Some(rest) = line.strip_prefix("Spirit:") {
            props.spirit = parse_leading_u32(rest);
        } else if let Some(rest) = line.strip_prefix("Attacks per Second:") {
            props.attacks_per_second = parse_leading_f64(rest);
        } else if let Some(rest) = line.strip_prefix("Critical Hit Chance:") {
            props.crit_chance = parse_leading_f64(rest);
        } else if let Some(rest) = line.strip_prefix("Physical Damage:") {
            *phys_avg = parse_damage_ranges_average(rest);
        } else if let Some(rest) = line.strip_prefix("Elemental Damage:") {
            *ele_avg = parse_damage_ranges_average(rest);
        } else if let Some(rest) = line.strip_prefix("Chaos Damage:") {
            *chaos_avg = parse_damage_ranges_average(rest);
        } else if let Some(rest) = line.strip_prefix("Sockets:") {
            let count = count_sockets(rest);
            if count > 0 {
                props.sockets = Some(count);
            }
        } else if let Some(rest) = line.strip_prefix("Waystone Tier:") {
            props.waystone_tier = parse_leading_u32(rest);
        }
    }
}

fn parse_gem_properties(lines: &[&str], props: &mut ItemProperties) {
    for &line in lines {
        if let Some(rest) = line.strip_prefix("Level:") {
            props.gem_level = parse_leading_u32(rest);
        } else if let Some(rest) = line.strip_prefix("Quality:") {
            props.quality = parse_leading_u32(rest);
        } else if let Some(rest) = line.strip_prefix("Sockets:") {
            let count = count_sockets(rest);
            if count > 0 {
                props.sockets = Some(count);
            }
        }
    }
}

fn parse_leading_f64(raw: &str) -> Option<f64> {
    let trimmed = raw.trim_start_matches(|c: char| !c.is_ascii_digit());
    let num: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    if num.is_empty() {
        None
    } else {
        num.parse::<f64>().ok()
    }
}

fn parse_damage_ranges_average(raw: &str) -> Option<f64> {
    let mut sum = 0.0;
    let mut found = false;
    for part in raw.split(',') {
        let cleaned = part.split('(').next().unwrap_or(part).trim();
        let Some((lo_s, hi_s)) = cleaned.split_once('-') else {
            continue;
        };
        if let (Some(lo), Some(hi)) = (parse_leading_f64(lo_s), parse_leading_f64(hi_s)) {
            sum += (lo + hi) * 0.5;
            found = true;
        }
    }
    found.then_some(sum)
}

fn count_sockets(raw: &str) -> u32 {
    raw.split(|c: char| c.is_whitespace() || c == '-')
        .filter(|tok| !tok.is_empty() && tok.chars().all(|c| c.is_ascii_alphabetic()))
        .count() as u32
}

fn round_1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn is_attached_enum_range(inside: &str) -> bool {
    if inside.is_empty() || inside.contains('(') {
        return false;
    }
    let Some((left, right)) = inside.split_once('-') else {
        return false;
    };
    !left.trim().is_empty() && !right.trim().is_empty()
}

fn parse_affix_section(lines: &[&str], out: &mut Vec<ParsedAffix>) {
    let mut pending_kind: Option<AffixKind> = None;
    let mut pending_slot: Option<AffixSlot> = None;
    let mut pending_tier: Option<u32> = None;
    let mut in_reminder_block = false;

    for &line in lines {
        if is_brace_header(line) {
            let kind = parse_header_kind(line);
            pending_kind = Some(kind);
            pending_slot = Some(parse_header_slot(line, kind));
            pending_tier = parse_header_tier(line);
            in_reminder_block = false;
            continue;
        }

        // Skip single-line and multi-line descriptive reminder blocks in parentheses.
        if in_reminder_block {
            if line.ends_with(')') {
                in_reminder_block = false;
            }
            continue;
        }
        if line.starts_with('(') {
            if !line.ends_with(')') {
                in_reminder_block = true;
            }
            continue;
        }

        let (clean_line, tag_kind) = strip_affix_tags(line);
        if clean_line.is_empty() {
            continue;
        }
        let kind = tag_kind.or(pending_kind).unwrap_or(AffixKind::Explicit);
        let slot = match tag_kind {
            Some(AffixKind::Implicit) => AffixSlot::Implicit,
            Some(AffixKind::Enchant) => AffixSlot::Enchant,
            Some(AffixKind::Rune) => AffixSlot::Rune,
            _ => pending_slot.unwrap_or_else(|| default_slot_for_kind(kind)),
        };
        let tier = pending_tier;

        let normalized_markup = strip_bracket_markup(clean_line);
        let affix = build_parsed_affix(&normalized_markup, kind, slot, tier);
        out.push(affix);

        // Keep pending_kind/tier cleared only when a new brace header arrives or section ends;
        // hybrid mods in PoE 2 share one brace header across two lines.
    }
}

fn default_slot_for_kind(kind: AffixKind) -> AffixSlot {
    match kind {
        AffixKind::Implicit => AffixSlot::Implicit,
        AffixKind::Enchant => AffixSlot::Enchant,
        AffixKind::Rune => AffixSlot::Rune,
        _ => AffixSlot::Other,
    }
}

fn header_descriptor(header: &str) -> &str {
    let trimmed = header.trim().trim_start_matches('{').trim_end_matches('}');
    let end = trimmed
        .find(['"', '(', '\u{2014}'])
        .unwrap_or(trimmed.len());
    trimmed[..end].trim()
}

fn parse_header_slot(header: &str, kind: AffixKind) -> AffixSlot {
    let lower = header_descriptor(header).to_ascii_lowercase();
    if lower.contains("implicit") {
        AffixSlot::Implicit
    } else if lower.contains("prefix") {
        AffixSlot::Prefix
    } else if lower.contains("suffix") {
        AffixSlot::Suffix
    } else if lower.contains("enchant") {
        AffixSlot::Enchant
    } else if lower.contains("rune") {
        AffixSlot::Rune
    } else {
        default_slot_for_kind(kind)
    }
}

fn parse_header_kind(header: &str) -> AffixKind {
    let lower = header_descriptor(header).to_ascii_lowercase();
    if lower.contains("implicit") {
        AffixKind::Implicit
    } else if lower.contains("enchant") {
        AffixKind::Enchant
    } else if lower.contains("rune") {
        AffixKind::Rune
    } else if lower.contains("fractured") {
        AffixKind::Fractured
    } else if lower.contains("desecrated") {
        AffixKind::Desecrated
    } else if lower.contains("crafted") {
        AffixKind::Crafted
    } else if lower.contains("sanctum") {
        AffixKind::Sanctum
    } else {
        AffixKind::Explicit
    }
}

fn parse_header_tier(header: &str) -> Option<u32> {
    let idx = header.find("Tier:")?;
    let after = header[idx + "Tier:".len()..].trim_start();
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok()
}

fn has_known_affix_suffix(line: &str) -> bool {
    let (stripped, _) = strip_affix_tags(line);
    stripped.len() < line.trim().len()
}

fn strip_affix_tags(line: &str) -> (&str, Option<AffixKind>) {
    let mut current = line.trim();
    let mut detected_kind: Option<AffixKind> = None;

    loop {
        if let Some(rest) = strip_unscalable_suffix(current) {
            current = rest;
            continue;
        }

        let kind_tags: [(&str, Option<AffixKind>); 10] = [
            ("(implicit)", Some(AffixKind::Implicit)),
            ("(enchant)", Some(AffixKind::Enchant)),
            ("(rune)", Some(AffixKind::Rune)),
            ("(fractured)", Some(AffixKind::Fractured)),
            ("(desecrated)", Some(AffixKind::Desecrated)),
            ("(crafted)", Some(AffixKind::Crafted)),
            ("(sanctum)", Some(AffixKind::Sanctum)),
            ("(augmented)", None),
            ("(mutated)", None),
            ("(unscalable)", None),
        ];

        let mut matched = false;
        for (tag, kind) in kind_tags {
            if let Some(rest) = strip_suffix_ignore_ascii_case(current, tag) {
                current = rest.trim_end();
                if detected_kind.is_none() {
                    detected_kind = kind;
                }
                matched = true;
                break;
            }
        }

        if !matched {
            break;
        }
    }

    (current, detected_kind)
}

fn strip_unscalable_suffix(input: &str) -> Option<&str> {
    let rest = strip_suffix_ignore_ascii_case(input, "unscalable value")?;
    let trimmed = rest.trim_end();
    if let Some(without_dash) = trimmed.strip_suffix('\u{2014}') {
        return Some(without_dash.trim_end());
    }
    if let Some(without_dash) = trimmed.strip_suffix('-') {
        return Some(without_dash.trim_end());
    }
    None
}

fn strip_suffix_ignore_ascii_case<'a>(input: &'a str, suffix: &str) -> Option<&'a str> {
    if input.len() < suffix.len() {
        return None;
    }
    let split_at = input.len() - suffix.len();
    if !input.is_char_boundary(split_at) {
        return None;
    }
    if input[split_at..].eq_ignore_ascii_case(suffix) {
        Some(&input[..split_at])
    } else {
        None
    }
}

pub fn strip_bracket_markup(input: &str) -> String {
    if !input.contains('[') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(']') else {
            out.push('[');
            rest = after_open;
            break;
        };
        let inner = &after_open[..close];
        if let Some((_, display)) = inner.split_once('|') {
            out.push_str(display);
        } else {
            out.push_str(inner);
        }
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);
    out
}

fn build_parsed_affix(
    line: &str,
    kind: AffixKind,
    slot: AffixSlot,
    tier: Option<u32>,
) -> ParsedAffix {
    let mut display_text = String::with_capacity(line.len());
    let mut stat_template = String::with_capacity(line.len());
    let mut rolled_values: Vec<f64> = Vec::new();
    let mut tier_mins: Vec<f64> = Vec::new();
    let mut next_tier_maxes: Vec<f64> = Vec::new();

    let bytes = line.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let ch = line[i..].chars().next();
        let Some(c) = ch else {
            break;
        };

        let is_number_start = c.is_ascii_digit()
            || (c == '-'
                && line[i + 1..]
                    .chars()
                    .next()
                    .is_some_and(|next| next.is_ascii_digit()));

        if is_number_start {
            let num_start = i;
            if c == '-' {
                i += 1;
            }
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let num_str = &line[num_start..i];
            if let Ok(val) = num_str.parse::<f64>() {
                rolled_values.push(val);
            }
            display_text.push_str(num_str);
            stat_template.push('#');

            // Parse optional PoE 2 advanced tier range immediately following the roll, e.g. "(90-99)",
            // or a single unscaled/fixed parenthetical roll like "+4(2)" on level/gem mods.
            if i < bytes.len() && bytes[i] == b'(' {
                if let Some(close_rel) = line[i..].find(')') {
                    let inside = &line[i + 1..i + close_rel];
                    if let Some((t_min, t_max)) = parse_tier_range(inside) {
                        tier_mins.push(t_min);
                        let span = (t_max - t_min).abs().max(1.0);
                        next_tier_maxes.push(t_max + span);
                        i += close_rel + 1;
                        continue;
                    } else if inside.trim().parse::<f64>().is_ok() {
                        i += close_rel + 1;
                        continue;
                    }
                }
            }
            continue;
        }

        // Strip PoE 2 Ctrl+Alt+C discrete/enum roll ranges attached directly to a word,
        // e.g. "Legacy of Silver(Amethyst-Topaz)" or "Large(Very Small-Massive)".
        if c == '('
            && display_text.chars().last().is_some_and(char::is_alphanumeric)
            && let Some(close_rel) = line[i..].find(')')
        {
            let inside = &line[i + 1..i + close_rel];
            if is_attached_enum_range(inside) {
                i += close_rel + 1;
                continue;
            }
        }

        display_text.push(c);
        stat_template.push(c);
        i += c.len_utf8();
    }

    let rolled_value = average_opt(&rolled_values);
    let default_min = average_opt(&tier_mins).or(rolled_value);
    let default_max = average_opt(&next_tier_maxes);

    ParsedAffix {
        kind,
        slot,
        display_text: display_text.trim().to_string(),
        stat_template: stat_template.trim().to_string(),
        tier,
        rolled_value,
        default_min,
        default_max,
    }
}

fn parse_tier_range(inside: &str) -> Option<(f64, f64)> {
    // Handle both "90-99" and negative ranges like "-10--5" or "1.5-2.5".
    let trimmed = inside.trim();
    let mut split_idx = None;
    for (idx, ch) in trimmed.char_indices().skip(1) {
        if ch == '-' {
            split_idx = Some(idx);
            break;
        }
    }
    let idx = split_idx?;
    let left = trimmed[..idx].trim().parse::<f64>().ok()?;
    let right = trimmed[idx + 1..].trim().parse::<f64>().ok()?;
    Some((left.min(right), left.max(right)))
}

fn average_opt(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let sum: f64 = values.iter().sum();
    Some((sum / values.len() as f64 * 100.0).round() / 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_poe2_rare_item_with_advanced_tier_ranges() {
        let sample = "\
Item Class: Body Armours
Rarity: Rare
Bramble Shroud
Expert Hexer's Robe
--------
Energy Shield: 312
--------
Requirements:
Level: 65
Int: 120
--------
Item Level: 79
--------
{ Prefix Modifier \"Vigorous\" (Tier: 3) - Life }
+94(90-99) to maximum Life
{ Suffix Modifier \"of the Tempest\" (Tier: 4) - Elemental, Lightning, Resistance }
+32(30-35)% to Lightning Resistance
";

        let parsed = parse_poe2_item(sample);
        assert_eq!(parsed.item_class, "Body Armours");
        assert_eq!(parsed.rarity, ItemRarity::Rare);
        assert_eq!(parsed.name.as_deref(), Some("Bramble Shroud"));
        assert_eq!(parsed.base_type, "Expert Hexer's Robe");
        assert_eq!(parsed.item_level, Some(79));
        assert_eq!(parsed.required_level, Some(65));
        assert_eq!(parsed.affixes.len(), 2);

        let life = &parsed.affixes[0];
        assert_eq!(life.kind, AffixKind::Explicit);
        assert_eq!(life.slot, AffixSlot::Prefix);
        assert_eq!(life.tier, Some(3));
        assert_eq!(life.display_text, "+94 to maximum Life");
        assert_eq!(life.stat_template, "+# to maximum Life");
        assert_eq!(life.default_min, Some(90.0));
        assert_eq!(life.default_max, Some(108.0));

        let res = &parsed.affixes[1];
        assert_eq!(res.slot, AffixSlot::Suffix);
        assert_eq!(res.tier, Some(4));
        assert_eq!(res.display_text, "+32% to Lightning Resistance");
        assert_eq!(res.stat_template, "+#% to Lightning Resistance");
        assert_eq!(res.default_min, Some(30.0));
        assert_eq!(res.default_max, Some(40.0));
    }

    #[test]
    fn parses_two_number_damage_roll_and_implicit() {
        let sample = "\
Item Class: Rings
Rarity: Rare
Viper Loop
Ruby Ring
--------
Item Level: 75
--------
{ Implicit Modifier }
+25(20-30)% to Fire Resistance (implicit)
--------
{ Prefix Modifier \"Flaming\" (Tier: 2) }
Adds 14(10-18) to 28(22-34) Fire Damage to Attacks
";

        let parsed = parse_poe2_item(sample);
        assert_eq!(parsed.affixes.len(), 2);
        assert_eq!(parsed.affixes[0].kind, AffixKind::Implicit);
        assert_eq!(parsed.affixes[0].default_min, Some(20.0));
        assert_eq!(parsed.affixes[0].default_max, Some(40.0));

        let dmg = &parsed.affixes[1];
        assert_eq!(dmg.stat_template, "Adds # to # Fire Damage to Attacks");
        assert_eq!(dmg.rolled_value, Some(21.0));
        assert_eq!(dmg.default_min, Some(16.0));
        assert_eq!(dmg.default_max, Some(36.0));
    }

    #[test]
    fn strips_poe2_clipboard_tags_unscalable_suffix_and_multiline_reminders() {
        let sample = format!(
            "Item Class: Belts\n\
             Rarity: Unique\n\
             Example Belt\n\
             Utility Belt\n\
             --------\n\
             Item Level: 82\n\
             --------\n\
             {{ Unique Modifier }}\n\
             Has 2(1-3) Charm Slots\n\
             {{ Unique Modifier }}\n\
             Legacy of Sulphur \u{2014} Unscalable Value\n\
             (Grants increased Damage and\n\
             creates Consecrated Ground while stationary)\n\
             {{ Fractured Modifier }}\n\
             +35(30-40)% to Fire Resistance (fractured)\n\
             {{ Desecrated Modifier }}\n\
             +18(15-20) to [Strength|Strength] (desecrated) (augmented)\n"
        );

        let parsed = parse_poe2_item(&sample);
        assert_eq!(parsed.affixes.len(), 4);

        assert_eq!(parsed.affixes[0].stat_template, "Has # Charm Slots");
        assert_eq!(parsed.affixes[0].kind, AffixKind::Explicit);

        assert_eq!(parsed.affixes[1].display_text, "Legacy of Sulphur");
        assert_eq!(parsed.affixes[1].stat_template, "Legacy of Sulphur");
        assert_eq!(parsed.affixes[1].kind, AffixKind::Explicit);

        assert_eq!(
            parsed.affixes[2].stat_template,
            "+#% to Fire Resistance"
        );
        assert_eq!(parsed.affixes[2].kind, AffixKind::Fractured);

        assert_eq!(parsed.affixes[3].stat_template, "+# to Strength");
        assert_eq!(parsed.affixes[3].kind, AffixKind::Desecrated);
    }

    #[test]
    fn skips_single_line_flavor_text_and_mirrored_flag_and_parses_inline_requires() {
        let sample = "\
Item Class: Rings
Rarity: Unique
Kalandra's Touch
Ring
--------
Requires: Level 60
--------
Item Level: 82
--------
{ Unique Modifier }
Reflects opposite Ring
--------
Power is a matter of perspective.
--------
Mirrored
";

        let parsed = parse_poe2_item(sample);
        assert_eq!(parsed.required_level, Some(60));
        assert_eq!(parsed.item_level, Some(82));
        assert!(parsed.mirrored);
        assert_eq!(parsed.affixes.len(), 1);
        assert_eq!(parsed.affixes[0].display_text, "Reflects opposite Ring");
        assert_eq!(parsed.affixes[0].slot, AffixSlot::Other);
    }

    #[test]
    fn strips_enum_roll_ranges_and_parses_weapon_and_armour_properties() {
        let belt = "\
Item Class: Belts
Rarity: Unique
Mageblood
Utility Belt
--------
Item Level: 82
--------
{ Unique Modifier }
Legacy of Silver(Amethyst-Topaz)
{ Unique Modifier }
Legacy of Sulphur(Amethyst-Topaz)
";
        let parsed_belt = parse_poe2_item(belt);
        assert_eq!(parsed_belt.affixes.len(), 2);
        assert_eq!(parsed_belt.affixes[0].display_text, "Legacy of Silver");
        assert_eq!(parsed_belt.affixes[0].stat_template, "Legacy of Silver");
        assert_eq!(parsed_belt.affixes[1].display_text, "Legacy of Sulphur");
        assert_eq!(parsed_belt.affixes[1].stat_template, "Legacy of Sulphur");

        let bow = "\
Item Class: Bows
Rarity: Rare
Storm String
Expert Dualstring Bow
--------
Quality: +20% (augmented)
Physical Damage: 80-120 (augmented)
Elemental Damage: 20-40 (augmented), 10-30 (augmented)
Critical Hit Chance: 6.50%
Attacks per Second: 1.50 (augmented)
--------
Sockets: S S
--------
Item Level: 81
";
        let parsed_bow = parse_poe2_item(bow);
        assert_eq!(parsed_bow.properties.quality, Some(20));
        assert_eq!(parsed_bow.properties.sockets, Some(2));
        assert_eq!(parsed_bow.properties.attacks_per_second, Some(1.5));
        assert_eq!(parsed_bow.properties.crit_chance, Some(6.5));
        assert_eq!(parsed_bow.properties.physical_dps, Some(150.0));
        assert_eq!(parsed_bow.properties.elemental_dps, Some(75.0));
        assert_eq!(parsed_bow.properties.total_dps, Some(225.0));
    }

    #[test]
    fn ignores_unusable_item_warning_banner_in_header() {
        let separated = "\
Item Class: Staves
Rarity: Unique
You cannot use this item. Its stats will be ignored
--------
Sire of Shards
Chiming Staff
--------
Item Level: 79
--------
{ Unique Modifier }
20% increased Cast Speed
";
        let parsed = parse_poe2_item(separated);
        assert_eq!(parsed.rarity, ItemRarity::Unique);
        assert_eq!(parsed.name.as_deref(), Some("Sire of Shards"));
        assert_eq!(parsed.base_type, "Chiming Staff");
        assert_eq!(parsed.affixes.len(), 1);

        let inline = "\
Item Class: Staves
Rarity: Unique
You cannot use this item. Its stats will be ignored
Sire of Shards
Chiming Staff
--------
Item Level: 79
";
        let parsed_inline = parse_poe2_item(inline);
        assert_eq!(parsed_inline.name.as_deref(), Some("Sire of Shards"));
        assert_eq!(parsed_inline.base_type, "Chiming Staff");
    }

    #[test]
    fn header_kind_ignores_keywords_inside_quoted_mod_names() {
        let jewel = "\
Item Class: Jewels
Rarity: Rare
Pandemonium Hope
Sapphire
--------
Item Level: 67
--------
{ Suffix Modifier \"of Enchanting\" (Tier: 1) - Caster, Speed }
4(4-5)% increased Cast Speed
{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) - Damage }
85(74-89)% increased Elemental Damage
";
        let parsed = parse_poe2_item(jewel);
        assert_eq!(parsed.affixes.len(), 2);
        assert_eq!(parsed.affixes[0].kind, AffixKind::Explicit);
        assert_eq!(parsed.affixes[0].slot, AffixSlot::Suffix);
        assert_eq!(parsed.affixes[1].kind, AffixKind::Desecrated);
        assert_eq!(parsed.affixes[1].slot, AffixSlot::Prefix);
    }

    #[test]
    fn parses_currency_stack_size_without_description_as_affix() {
        let sample = "\
Item Class: Stackable Currency
Rarity: Currency
Divine Orb
--------
Stack Size: 10/20
--------
Randomises the numeric values of modifiers on an item
--------
Right click this item then left click a magic, rare or unique item to apply it.
";
        let parsed = parse_poe2_item(sample);
        assert_eq!(parsed.rarity, ItemRarity::Currency);
        assert_eq!(parsed.base_type, "Divine Orb");
        assert_eq!(parsed.stack_size, Some(10));
        assert!(parsed.affixes.is_empty());
    }

    #[test]
    fn parses_skill_gem_properties_without_treating_gem_text_as_affixes() {
        let sample = "\
Item Class: Skill Gems
Rarity: Gem
Blood Hunt
--------
Attack, AoE, Melee, Strike, Physical, Payoff
Level: 21
Cost: 39 Mana
Attack Damage: 268%
Quality: +23%
--------
Requires: Level 90, 6 Str
--------
Lunge at a target and skewers them. Hitting an enemy that has suffered Blood Loss will cause a blood explosion.
--------
+1 Level from Corruption
Sockets: S S S S S
--------
Corrupted
";
        let parsed = parse_poe2_item(sample);
        assert_eq!(parsed.rarity, ItemRarity::Gem);
        assert_eq!(parsed.base_type, "Blood Hunt");
        assert_eq!(parsed.properties.gem_level, Some(21));
        assert_eq!(parsed.properties.quality, Some(23));
        assert_eq!(parsed.properties.sockets, Some(5));
        assert_eq!(parsed.required_level, Some(90));
        assert!(parsed.corrupted);
        assert!(parsed.affixes.is_empty());
    }

    #[test]
    fn parses_uncut_gem_level_and_unidentified_flag() {
        let uncut = "\
Item Class: Uncut Gems
Rarity: Currency
Uncut Skill Gem
--------
Level: 19
--------
Right click to reveal a Skill Gem.
";
        let parsed = parse_poe2_item(uncut);
        assert_eq!(parsed.base_type, "Uncut Skill Gem");
        assert_eq!(parsed.properties.gem_level, Some(19));
        assert!(parsed.affixes.is_empty());

        let unid = "\
Item Class: Belts
Rarity: Unique
Utility Belt
--------
Item Level: 82
--------
Unidentified
";
        let parsed_unid = parse_poe2_item(unid);
        assert!(parsed_unid.unidentified);
        assert!(parsed_unid.affixes.is_empty());
    }

    #[test]
    fn appends_pseudo_total_rows_for_rare_gear() {
        let ring = "\
Item Class: Rings
Rarity: Rare
Doom Band
Ruby Ring
--------
Item Level: 80
--------
{ Suffix Modifier \"of Flames\" (Tier: 2) }
+30(25-35)% to Fire Resistance
{ Suffix Modifier \"of Frost\" (Tier: 3) }
+20(15-25)% to Cold Resistance
";
        let parsed = parse_poe2_item(ring);
        let pseudo: Vec<&ParsedAffix> = parsed
            .affixes
            .iter()
            .filter(|a| a.slot == AffixSlot::Pseudo)
            .collect();
        assert_eq!(pseudo.len(), 1);
        assert_eq!(pseudo[0].display_text, "+50% total Elemental Resistance");
        assert_eq!(pseudo[0].kind, AffixKind::Pseudo);
    }

    #[test]
    fn strips_single_number_parenthetical_roll_annotations() {
        let raw = "\
Item Class: Spears
Rarity: Rare
Spirit Edge
Helix Spear
--------
{ Suffix Modifier \"of the Grandmaster\" (Tier: 1) \u{2014} Attack, Gem }
+4(2) to Level of all Attack Skills
";
        let parsed = parse_poe2_item(raw);
        assert_eq!(parsed.affixes.len(), 1);
        assert_eq!(parsed.affixes[0].display_text, "+4 to Level of all Attack Skills");
        assert_eq!(parsed.affixes[0].stat_template, "+# to Level of all Attack Skills");
        assert_eq!(parsed.affixes[0].rolled_value, Some(4.0));
        assert_eq!(parsed.affixes[0].default_min, Some(4.0));
        assert_eq!(parsed.affixes[0].default_max, None);
    }
}
