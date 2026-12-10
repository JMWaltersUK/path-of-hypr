use std::time::{SystemTime, UNIX_EPOCH};

const SECS_PER_MINUTE: i64 = 60;
const SECS_PER_HOUR: i64 = 3_600;
const SECS_PER_DAY: i64 = 86_400;

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn listing_age_label(indexed: &str, now_unix: i64) -> Option<String> {
    let listed_at = parse_rfc3339_unix(indexed)?;
    Some(format_age(now_unix.saturating_sub(listed_at)))
}

pub fn format_age(age_secs: i64) -> String {
    if age_secs < SECS_PER_MINUTE {
        return "just now".to_string();
    }
    if age_secs < SECS_PER_HOUR {
        return format!("{}m ago", age_secs / SECS_PER_MINUTE);
    }
    if age_secs < SECS_PER_DAY {
        return format!("{}h ago", age_secs / SECS_PER_HOUR);
    }
    let days = age_secs / SECS_PER_DAY;
    if days < 60 {
        return format!("{days}d ago");
    }
    format!("{}mo ago", days / 30)
}

pub fn parse_rfc3339_unix(raw: &str) -> Option<i64> {
    let (date, rest) = raw.trim().split_once(['T', 't', ' '])?;

    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let (time, offset_secs) = split_utc_offset(rest)?;
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts
        .next()?
        .split('.')
        .next()?
        .parse()
        .ok()?;

    Some(
        days_from_civil(year, month, day) * SECS_PER_DAY + hour * SECS_PER_HOUR
            + minute * SECS_PER_MINUTE
            + second
            - offset_secs,
    )
}

fn split_utc_offset(rest: &str) -> Option<(&str, i64)> {
    if let Some(time) = rest.strip_suffix(['Z', 'z']) {
        return Some((time, 0));
    }
    let Some(sign_idx) = rest.rfind(['+', '-']) else {
        return Some((rest, 0));
    };

    let (time, offset) = rest.split_at(sign_idx);
    let sign = if offset.starts_with('-') { -1 } else { 1 };
    let digits = offset[1..].replace(':', "");
    if digits.len() != 4 {
        return None;
    }
    let hours: i64 = digits[..2].parse().ok()?;
    let minutes: i64 = digits[2..].parse().ok()?;
    Some((time, sign * (hours * SECS_PER_HOUR + minutes * SECS_PER_MINUTE)))
}

// Howard Hinnant's days-from-civil algorithm (proleptic Gregorian calendar).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let year_of_era = y - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc3339_timestamps_with_offsets() {
        assert_eq!(parse_rfc3339_unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_unix("1970-01-02T00:00:00+00:00"), Some(86_400));
        assert_eq!(parse_rfc3339_unix("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(
            parse_rfc3339_unix("2026-12-10T20:48:43+00:00"),
            parse_rfc3339_unix("2026-12-10T21:48:43+01:00")
        );
        assert_eq!(
            parse_rfc3339_unix("2026-12-10T20:48:43.250Z"),
            parse_rfc3339_unix("2026-12-10T20:48:43Z")
        );
        assert_eq!(parse_rfc3339_unix("not a date"), None);
    }

    #[test]
    fn formats_compact_relative_ages() {
        assert_eq!(format_age(-5), "just now");
        assert_eq!(format_age(59), "just now");
        assert_eq!(format_age(120), "2m ago");
        assert_eq!(format_age(3 * 3_600 + 10), "3h ago");
        assert_eq!(format_age(5 * 86_400), "5d ago");
        assert_eq!(format_age(90 * 86_400), "3mo ago");

        let listed = parse_rfc3339_unix("2026-12-10T20:48:43+00:00").unwrap_or(0);
        assert_eq!(
            listing_age_label("2026-12-10T20:48:43+00:00", listed + 180).as_deref(),
            Some("3m ago")
        );
    }
}
