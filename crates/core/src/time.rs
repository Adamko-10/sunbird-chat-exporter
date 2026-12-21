// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Dates without a clock of our own: WebAssembly has none, so "now" and the time zone come in through [`Clock`].
//! The calendar rules copy JavaScript's Date, also around the summer/winter time changes.

const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;
const SNOWFLAKE_TIME_SHIFT: u32 = 22;
pub const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
/// JavaScript dates end this many milliseconds before and after 1970
const MAX_DATE_MS: i64 = 8_640_000_000_000_000;

const MONTHS_US: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const MONTHS_GB: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sept", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Where the time comes from. All moments are milliseconds since 1970 in UTC.
pub trait Clock {
    fn now_ms(&self) -> i64;
    /// how far the user's local time is ahead of UTC at that moment
    fn offset_seconds(&self, utc_ms: i64) -> i32;
}

/// The date styles the exporter can write. Any other language falls back to British English.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    EnUs,
    EnGb,
}

impl Locale {
    /// from a language tag such as "en-US"
    pub fn from_tag(tag: &str) -> Self {
        if tag.eq_ignore_ascii_case("en-us") {
            Self::EnUs
        } else {
            Self::EnGb
        }
    }

    /// is 3/9 the 3rd of September? Only US English writes the month first.
    pub fn day_first(self) -> bool {
        self != Self::EnUs
    }
}

/// A moment on the user's calendar
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Local {
    pub year: i64,
    /// 1 to 12
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub ms: i64,
    /// 0 = Sunday
    pub weekday: usize,
}

/// Days since 1970-01-01 (Howard Hinnant's well-known calendar formula)
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let year_of_era = y.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468
}

/// The same the other way round: year, month, day
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let from_march = (5 * day_of_year + 2) / 153;
    let month = if from_march < 10 { from_march + 3 } else { from_march - 9 };
    let day = day_of_year - (153 * from_march + 2) / 5 + 1;
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

fn split(ms_on_calendar: i64) -> Local {
    let days = ms_on_calendar.div_euclid(DAY_MS);
    let rest = ms_on_calendar.rem_euclid(DAY_MS);
    let (year, month, day) = civil_from_days(days);
    Local {
        year,
        month,
        day,
        hour: rest / HOUR_MS,
        minute: rest / 60_000 % 60,
        second: rest / 1000 % 60,
        ms: rest % 1000,
        weekday: (days + 4).rem_euclid(7) as usize, // 1970-01-01 was a Thursday
    }
}

/// What the user's calendar and clock show at that moment
pub fn local(clock: &dyn Clock, utc_ms: i64) -> Local {
    split(utc_ms + i64::from(clock.offset_seconds(utc_ms)) * 1000)
}

/// The moment a local date and time stands for. Parts may be too big or negative (day 0, month 13): they
/// carry over like in JavaScript. A time that happens twice is the first one; a skipped one moves on by an hour.
pub fn from_local(clock: &dyn Clock, l: Local) -> Option<i64> {
    let months = l.month - 1;
    let days = days_from_civil(l.year + months.div_euclid(12), months.rem_euclid(12) + 1, 1) + l.day - 1;
    let wall = days.checked_mul(DAY_MS)? + l.hour * HOUR_MS + l.minute * 60_000 + l.second * 1000 + l.ms;
    if wall.abs() > MAX_DATE_MS {
        return None;
    }
    let offset = |utc: i64| i64::from(clock.offset_seconds(utc)) * 1000;
    let before = offset(wall - DAY_MS);
    let after = offset(wall + DAY_MS);
    let fits = |o: i64| offset(wall - o) == o;
    let used = if !fits(before) && fits(after) { after } else { before };
    Some(wall - used)
}

/// Reads the timestamps Discord sends: "2026-09-15T14:11:23.123000+00:00" (or ending in Z)
pub fn parse_iso(s: &str) -> Option<i64> {
    let num = |from: usize, to: usize| -> Option<i64> {
        let part = s.get(from..to)?;
        part.bytes().all(|b| b.is_ascii_digit()).then(|| part.parse().ok()).flatten()
    };
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let days = days_from_civil(num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let mut ms = days * DAY_MS + num(11, 13)? * HOUR_MS + num(14, 16)? * 60_000 + num(17, 19)? * 1000;
    let mut at = 19;
    if b[at] == b'.' {
        let digits = b[at + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        // only whole milliseconds count, further digits are dropped
        for (digit, worth) in b[at + 1..at + 1 + digits].iter().zip([100, 10, 1]) {
            ms += i64::from(digit - b'0') * worth;
        }
        at += 1 + digits;
    }
    match b.get(at)? {
        b'Z' if at + 1 == b.len() => Some(ms),
        sign @ (b'+' | b'-') if at + 6 == b.len() && b[at + 3] == b':' => {
            let shift = num(at + 1, at + 3)? * HOUR_MS + num(at + 4, at + 6)? * 60_000;
            Some(if *sign == b'+' { ms - shift } else { ms + shift })
        }
        _ => None,
    }
}

/// "2026-09-15T14:11:23.123Z"
pub fn to_iso(utc_ms: i64) -> String {
    let l = split(utc_ms);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", l.year, l.month, l.day, l.hour, l.minute, l.second, l.ms)
}

// ---------- the ways dates are written ----------
const INVALID: &str = "Invalid Date";

fn am_pm(hour: i64) -> (i64, &'static str) {
    let h = if hour % 12 == 0 { 12 } else { hour % 12 };
    (h, if hour < 12 { "AM" } else { "PM" })
}

/// "09:08 AM" or "09:08"
pub fn hour_minute(clock: &dyn Clock, at: i64, locale: Locale) -> String {
    let l = local(clock, at);
    match locale {
        Locale::EnUs => {
            let (h, half) = am_pm(l.hour);
            format!("{h:02}:{:02} {half}", l.minute)
        }
        Locale::EnGb => format!("{:02}:{:02}", l.hour, l.minute),
    }
}

/// "9/5/2026, 9:08:03 AM" or "05/09/2026, 09:08:03"
pub fn full_date(clock: &dyn Clock, at: i64, locale: Locale) -> String {
    let l = local(clock, at);
    match locale {
        Locale::EnUs => {
            let (h, half) = am_pm(l.hour);
            format!("{}/{}/{}, {h}:{:02}:{:02} {half}", l.month, l.day, l.year, l.minute, l.second)
        }
        Locale::EnGb => {
            format!("{:02}/{:02}/{}, {:02}:{:02}:{:02}", l.day, l.month, l.year, l.hour, l.minute, l.second)
        }
    }
}

/// the same for one of Discord's timestamps
pub fn full_date_of(clock: &dyn Clock, iso: &str, locale: Locale) -> String {
    parse_iso(iso).map_or_else(|| INVALID.to_string(), |at| full_date(clock, at, locale))
}

/// "9/15/26, 10:28 AM", the style DiscordKit's text exports use in every language
pub fn dk_date(clock: &dyn Clock, at: i64) -> String {
    let l = local(clock, at);
    let (h, half) = am_pm(l.hour);
    format!("{}/{}/{:02}, {h}:{:02} {half}", l.month, l.day, l.year.rem_euclid(100), l.minute)
}

pub fn dk_date_of(clock: &dyn Clock, iso: &str) -> String {
    parse_iso(iso).map_or_else(|| INVALID.to_string(), |at| dk_date(clock, at))
}

/// "Tue, 15 Sept 2026, 00:00": the month is written out so it can't be misread
pub fn nice_date(clock: &dyn Clock, at: i64, locale: Locale) -> String {
    let l = local(clock, at);
    let time = hour_minute(clock, at, locale);
    let (weekday, month) = (WEEKDAYS[l.weekday], (l.month - 1) as usize);
    match locale {
        Locale::EnUs => format!("{weekday}, {} {}, {}, {time}", MONTHS_US[month], l.day, l.year),
        Locale::EnGb => format!("{weekday}, {} {} {}, {time}", l.day, MONTHS_GB[month], l.year),
    }
}

/// "24 Sept, 22:38"
pub fn short_when(clock: &dyn Clock, at: i64, locale: Locale) -> String {
    let l = local(clock, at);
    let time = hour_minute(clock, at, locale);
    let month = (l.month - 1) as usize;
    match locale {
        Locale::EnUs => format!("{} {}, {time}", MONTHS_US[month], l.day),
        Locale::EnGb => format!("{} {}, {time}", l.day, MONTHS_GB[month]),
    }
}

/// "20260923_155500", the end of every export's file name
pub fn file_stamp(clock: &dyn Clock, at: i64) -> String {
    let l = local(clock, at);
    format!("{}{:02}{:02}_{:02}{:02}{:02}", l.year, l.month, l.day, l.hour, l.minute, l.second)
}

// ---------- Discord's ids ----------
/// Discord ids start with the time they were made
pub fn snowflake_to_ms(id: &str) -> Option<i64> {
    let n: u128 = id.parse().ok()?;
    i64::try_from(n >> SNOWFLAKE_TIME_SHIFT).ok()?.checked_add(DISCORD_EPOCH_MS)
}

/// The smallest message id that could have been sent at this time
pub fn ms_to_snowflake(at: i64) -> String {
    let ms = (at - DISCORD_EPOCH_MS).max(0) as u128;
    (ms << SNOWFLAKE_TIME_SHIFT).to_string()
}

/// Ids compared as numbers (longer = bigger)
pub fn cmp_id(a: &str, b: &str) -> std::cmp::Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

fn shifted(id: &str, by: i128) -> String {
    id.parse::<i128>().map_or_else(|_| id.to_string(), |n| (n + by).max(0).to_string())
}

pub fn next_id(id: &str) -> String {
    shifted(id, 1)
}

pub fn prev_id(id: &str) -> String {
    shifted(id, -1)
}
