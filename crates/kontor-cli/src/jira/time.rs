//! Jira timestamp parsing for the picker search: Jira returns ISO-8601 text
//! with an offset; an instant without a timezone is rejected as naive.

/// Parse Jira's timestamp into microseconds since the epoch. `None` is an
/// invalid value, `Some(None)` a valid timestamp without a timezone.
pub(crate) fn parse_jira_datetime(raw: &str) -> Option<Option<i64>> {
    if !raw.is_ascii() {
        return None;
    }
    let mut text = raw.trim().to_owned();
    if text.ends_with('Z') || text.ends_with('z') {
        text.pop();
        text.push_str("+00:00");
    } else if let Some(position) = text.rfind(['+', '-'])
        && position > 9
    {
        let suffix = &text[position..];
        if suffix.len() == 5 && suffix.as_bytes()[1..].iter().all(u8::is_ascii_digit) {
            text = format!("{}{}:{}", &text[..position], &suffix[..3], &suffix[3..]);
        }
    }
    let bytes = text.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let year = parse_digits(&text[0..4])?;
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let month = parse_digits(&text[5..7])?;
    let day = parse_digits(&text[8..10])?;
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    if bytes.len() == 10 {
        return Some(None);
    }
    if bytes[10] != b'T' && bytes[10] != b't' && bytes[10] != b' ' {
        return None;
    }
    let time_and_zone = &text[11..];
    let zone_start = time_and_zone.find(['+', '-']);
    let (time_text, zone_text) = match zone_start {
        Some(position) => (&time_and_zone[..position], Some(&time_and_zone[position..])),
        None => (time_and_zone, None),
    };
    let (hour, minute, second, micros) = parse_time(time_text)?;
    let offset_seconds = match zone_text {
        Some(zone) => parse_zone(zone)?,
        None => return Some(None),
    };
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second - offset_seconds;
    Some(Some(seconds * 1_000_000 + micros))
}

fn parse_digits(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn parse_time(text: &str) -> Option<(i64, i64, i64, i64)> {
    let (clock, fraction) = match text.split_once('.') {
        Some((clock, fraction)) => (clock, Some(fraction)),
        None => (text, None),
    };
    let mut parts = clock.split(':');
    let hour = parse_digits(parts.next()?)?;
    let minute = parse_digits(parts.next()?)?;
    let second = match parts.next() {
        Some(value) => parse_digits(value)?,
        None => 0,
    };
    if parts.next().is_some()
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }
    let micros = match fraction {
        Some(digits) => {
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let mut value: i64 = 0;
            for index in 0..6 {
                value *= 10;
                if let Some(byte) = digits.as_bytes().get(index) {
                    value += i64::from(byte - b'0');
                }
            }
            value
        }
        None => 0,
    };
    Some((hour, minute, second, micros))
}

fn parse_zone(zone: &str) -> Option<i64> {
    let bytes = zone.as_bytes();
    let sign = match bytes.first()? {
        b'+' => 1i64,
        b'-' => -1i64,
        _ => return None,
    };
    let body = &zone[1..];
    let (hours, minutes, seconds) = if let Some((hours, minutes)) = body.split_once(':') {
        let minutes = match minutes.split_once(':') {
            Some((minutes, seconds)) => (minutes, seconds),
            None => (minutes, ""),
        };
        let secs = if minutes.1.is_empty() {
            0
        } else {
            parse_digits(minutes.1)?
        };
        (parse_digits(hours)?, parse_digits(minutes.0)?, secs)
    } else if body.len() == 4 {
        (parse_digits(&body[0..2])?, parse_digits(&body[2..4])?, 0)
    } else if body.len() == 2 {
        (parse_digits(body)?, 0, 0)
    } else {
        return None;
    };
    if !(0..=23).contains(&hours) || !(0..=59).contains(&minutes) || !(0..=59).contains(&seconds) {
        return None;
    }
    Some(sign * (hours * 3_600 + minutes * 60 + seconds))
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = (if year >= 0 { year } else { year - 399 }) / 400;
    let year_of_era = year - era * 400;
    let month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_order_by_utc_instant_and_reject_naive_values() {
        let utc = parse_jira_datetime("2026-10-25T10:30:00.000+0000")
            .unwrap()
            .unwrap();
        let plus = parse_jira_datetime("2026-10-25T11:00:00.000+0200")
            .unwrap()
            .unwrap();
        assert!(utc > plus);
        assert_eq!(
            parse_jira_datetime("2026-10-25"),
            Some(None),
            "a date without a timezone is parsed but naive"
        );
        assert_eq!(parse_jira_datetime("ZZZ"), None);
        assert_eq!(parse_jira_datetime("２０26-10-25T10:30:00Z"), None);
        assert_eq!(parse_jira_datetime("2026-10-25 garbage"), None);
        assert!(
            parse_jira_datetime("2026-10-25T10:30:00Z")
                .unwrap()
                .is_some()
        );
    }
}
