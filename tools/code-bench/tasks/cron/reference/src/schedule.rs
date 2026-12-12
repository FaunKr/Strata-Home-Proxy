//! Civil dates and the next runs of an expression in a zone.

use crate::expression::Expression;
use crate::tzif::Zone;

/// How far ahead a run is looked for before the search gives up.
const HORIZON: i64 = 10 * 366 * 24 * 60 * 60;

pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (i64::from(month) + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    if month <= 2 {
        year += 1;
    }
    (year, month as u32, day as u32)
}

/// An RFC 3339 instant with `Z` or a numeric offset, in seconds since the
/// epoch.
pub fn parse_instant(text: &str) -> Result<i64, String> {
    let bytes = text.as_bytes();
    if bytes.len() < 20
        || bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T') | Some(b't'))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return Err(format!("{text:?} is not an RFC 3339 time"));
    }
    let year: i64 = text[0..4]
        .parse()
        .map_err(|_| format!("{text:?} has no year"))?;
    let month: u32 = text[5..7]
        .parse()
        .map_err(|_| format!("{text:?} has no month"))?;
    let day: u32 = text[8..10]
        .parse()
        .map_err(|_| format!("{text:?} has no day"))?;
    let hour: u32 = text[11..13]
        .parse()
        .map_err(|_| format!("{text:?} has no hour"))?;
    let minute: u32 = text[14..16]
        .parse()
        .map_err(|_| format!("{text:?} has no minute"))?;
    let second: u32 = text[17..19]
        .parse()
        .map_err(|_| format!("{text:?} has no second"))?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return Err(format!("{text:?} names no time"));
    }
    let zone = &text[19..];
    let offset = if zone.eq_ignore_ascii_case("Z") {
        0
    } else {
        let sign = match zone.as_bytes().first() {
            Some(b'+') => 1,
            Some(b'-') => -1,
            _ => return Err(format!("{text:?} carries no offset")),
        };
        if zone.len() != 6 || zone.as_bytes().get(3) != Some(&b':') {
            return Err(format!("{text:?} carries no offset"));
        }
        let hours: i64 = zone[1..3]
            .parse()
            .map_err(|_| format!("{text:?} has no offset"))?;
        let minutes: i64 = zone[4..6]
            .parse()
            .map_err(|_| format!("{text:?} has no offset"))?;
        if hours > 23 || minutes > 59 {
            return Err(format!("{text:?} has no offset"));
        }
        sign * (hours * 3_600 + minutes * 60)
    };
    if civil_from_days(days_from_civil(year, month, day)) != (year, month, day) {
        return Err(format!("{text:?} names no day"));
    }
    let days = days_from_civil(year, month, day);
    Ok(
        days * 86_400 + i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second)
            - offset,
    )
}

fn weekday(days: i64) -> u32 {
    (days + 4).rem_euclid(7) as u32
}

fn offset_text(offset: i32) -> String {
    let offset = i64::from(offset);
    let minutes = offset / 60;
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.abs();
    format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

pub fn next_runs(
    expression: &Expression,
    zone: &Zone,
    from: i64,
    count: usize,
) -> Result<Vec<String>, String> {
    let mut runs = Vec::with_capacity(count);
    let mut instant = from - from.rem_euclid(60) + 60;
    let limit = from + HORIZON;
    let mut high_water: Option<i64> = None;
    while runs.len() < count && instant <= limit {
        let offset = zone.offset_at(instant);
        let local = instant + i64::from(offset);
        let days = local.div_euclid(86_400);
        let seconds = local.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        let hour = (seconds / 3_600) as u32;
        let minute = (seconds % 3_600 / 60) as u32;
        if high_water.is_some_and(|high| local <= high) {
            // This wall clock already happened: the clocks went back, and
            // the earlier instant was the run. The hour is skipped whole.
            instant += 60;
            continue;
        }
        high_water = Some(local);
        if expression.minute.contains(minute)
            && expression.hour.contains(hour)
            && expression.month.contains(month)
            && expression.day_matches(day, weekday(days))
        {
            runs.push(format!(
                "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:00{}",
                offset_text(offset)
            ));
        }
        instant += 60;
    }
    if runs.len() < count {
        return Err("no run within 10 years".into());
    }
    Ok(runs)
}
