// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Reads what people type into "from" and "to". The original does this with regular expressions;
//! here a small cursor walks the text, trying the same things in the same order.

use crate::text::is_js_space;
use crate::time::{from_local, local, nice_date, snowflake_to_ms, Clock, Local, Locale, DAY_MS};

/// Which messages, by time (milliseconds since 1970)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DateRange {
    /// first moment that is included
    pub after: Option<i64>,
    /// first moment that is NOT included
    pub before: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Ms,
    Exact,
    Minute,
    Day,
    Month,
    Year,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct When {
    pub at: i64,
    pub unit: Unit,
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
pub const DATE_EXAMPLES: &str = "2026-09-15, 15.09.2026, 15 sep, yesterday, 7d (= 7 days ago) or a message link";
/// "7d" with a number above this is no date anyone means (and would leave the calendar)
const MAX_RELATIVE: i64 = 100_000_000;
const ORDINALS: [&str; 4] = ["st", "nd", "rd", "th"];
/// how long Discord's ids are
const ID_DIGITS: std::ops::RangeInclusive<usize> = 17..=20;

fn month_index(word: &str) -> Option<i64> {
    MONTHS.iter().position(|m| m.starts_with(word)).map(|i| i as i64 + 1)
}

/// A time as typed: hour, minute, and am/pm
#[derive(Clone, Copy, Default)]
struct Time {
    typed: Option<(i64, i64)>,
    pm: Option<bool>,
}

impl Time {
    fn unit(self) -> Unit {
        if self.typed.is_none() {
            Unit::Day
        } else {
            Unit::Minute
        }
    }
}

/// A local date; None for things like 31.02. or 25:00
fn make_date(clock: &dyn Clock, year: i64, month: i64, day: i64, time: Time) -> Option<i64> {
    let (mut hour, minute) = time.typed.unwrap_or((0, 0));
    if let Some(pm) = time.pm {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + if pm { 12 } else { 0 };
    }
    // years 0 to 99 mean 19xx to JavaScript, which the original then turns down
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || year < 100 {
        return None;
    }
    let at = from_local(clock, Local { year, month, day, hour, minute, ..Local::default() })?;
    let got = local(clock, at);
    ((got.year, got.month, got.day) == (year, month, day)).then_some(at)
}

/// No year typed: this year, unless that would be in the future, then last year
fn guess_year(clock: &dyn Clock, now: i64, month: i64, day: i64, time: Time) -> Option<i64> {
    let year = local(clock, now).year;
    let this_year = make_date(clock, year, month, day, time)?;
    if this_year > now + DAY_MS {
        make_date(clock, year - 1, month, day, time)
    } else {
        Some(this_year)
    }
}

/// Walks through lowercased text; eat() and number() only move on when they find what they want
#[derive(Clone, Copy)]
struct Cursor<'a> {
    rest: &'a str,
}

impl<'a> Cursor<'a> {
    fn eat(&mut self, what: &str) -> bool {
        match self.rest.strip_prefix(what) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn eat_while(&mut self, f: impl Fn(char) -> bool) -> &'a str {
        let end = self.rest.find(|c| !f(c)).unwrap_or(self.rest.len());
        let (taken, rest) = self.rest.split_at(end);
        self.rest = rest;
        taken
    }

    fn digits(&mut self) -> &'a str {
        self.eat_while(|c| c.is_ascii_digit())
    }

    /// a number whose whole run of digits has an allowed length; also gives that length
    fn number(&mut self, lengths: &[usize]) -> Option<(i64, usize)> {
        let mut c = *self;
        let run = c.digits();
        if !lengths.contains(&run.len()) {
            return None;
        }
        *self = c;
        run.parse().ok().map(|n| (n, run.len()))
    }

    fn small(&mut self) -> Option<i64> {
        self.number(&[1, 2]).map(|(n, _)| n)
    }

    /// an optional time, then the end of the text: "", " 14:30", ", 2:30 pm", "t14:30:59"
    fn time_to_end(mut self) -> Option<Time> {
        if self.rest.is_empty() {
            return Some(Time::default());
        }
        if self.eat_while(|c| matches!(c, ' ' | 't' | ',')).is_empty() {
            return None;
        }
        let hour = self.small()?;
        if !self.eat(":") {
            return None;
        }
        let (minute, _) = self.number(&[2])?;
        if self.eat(":") {
            self.number(&[2])?;
        }
        self.eat(" ");
        let pm = match self.rest {
            "" => None,
            "am" | "a.m." => Some(false),
            "pm" | "p.m." => Some(true),
            _ => return None,
        };
        Some(Time { typed: Some((hour, minute)), pm })
    }

    /// what may follow "15 sep" or "sep 15": a comma, a year, a time
    fn year_and_time(self) -> Option<(Option<i64>, Time)> {
        for with_comma in [true, false] {
            let mut c = self;
            if with_comma && !c.eat(",") {
                continue;
            }
            let mut y = c;
            let year = if y.eat(" ") { y.number(&[4]) } else { None };
            if let (Some((year, _)), Some(time)) = (year, y.time_to_end()) {
                return Some((Some(year), time));
            }
            if let Some(time) = c.time_to_end() {
                return Some((None, time));
            }
        }
        None
    }

    /// "th" and so on, taken when it's wanted. false = wanted but not there.
    fn ordinal(&mut self, wanted: bool) -> bool {
        !wanted || ORDINALS.iter().any(|o| self.eat(o))
    }
}

/// day, month (None = no such month), year if typed, and time
type Worded = (i64, Option<i64>, Option<i64>, Time);

/// "15 sep", "15th september 2025, 14:30"
fn day_month(s: &str) -> Option<Worded> {
    let mut start = Cursor { rest: s };
    let day = start.small()?;
    for with_ordinal in [true, false] {
        let mut c = start;
        if !c.ordinal(with_ordinal) {
            continue;
        }
        c.eat(".");
        c.eat(" ");
        let letters = c.rest.bytes().take_while(u8::is_ascii_lowercase).count();
        // shorter words are tried too: in "15 sept14:30" the t belongs to the time
        for len in (3..=letters.min(9)).rev() {
            let (word, rest) = c.rest.split_at(len);
            for with_dot in [true, false] {
                let mut after = Cursor { rest };
                if with_dot && !after.eat(".") {
                    continue;
                }
                if let Some((year, time)) = after.year_and_time() {
                    return Some((day, month_index(word), year, time));
                }
            }
        }
    }
    None
}

/// A word of 3 to 9 letters, as month names are, with or without a dot after it
fn month_word<'a>(c: &mut Cursor<'a>) -> Option<&'a str> {
    let word = c.eat_while(|c| c.is_ascii_lowercase());
    c.eat(".");
    (3..=9).contains(&word.len()).then_some(word)
}

/// "sep 15", "september 15th, 2025 9:05 a.m."
fn month_day(s: &str) -> Option<Worded> {
    let mut start = Cursor { rest: s };
    let word = month_word(&mut start)?;
    start.eat(" ");
    let day = start.small()?;
    [true, false].into_iter().find_map(|with_ordinal| {
        let mut c = start;
        if !c.ordinal(with_ordinal) {
            return None;
        }
        c.year_and_time().map(|(year, time)| (day, month_index(word), year, time))
    })
}

/// "may 2025": the word and the year
fn month_year(s: &str) -> Option<(&str, i64)> {
    let mut c = Cursor { rest: s };
    let word = month_word(&mut c)?;
    if !c.eat(" ") {
        return None;
    }
    let (year, _) = c.number(&[4])?;
    c.rest.is_empty().then_some((word, year))
}

/// "7d", "2 weeks ago", "12h" ("m" means months). The outer None: not that kind of text; the inner: no such date.
fn relative(clock: &dyn Clock, s: &str, now: i64) -> Option<Option<When>> {
    let mut c = Cursor { rest: s };
    let digits = c.digits();
    if digits.is_empty() {
        return None;
    }
    c.eat(" ");
    let unit = c.rest.strip_suffix(" ago").unwrap_or(c.rest);
    let mut l = local(clock, now);
    let part = match unit {
        "h" | "hr" | "hrs" | "hour" | "hours" => &mut l.hour,
        "d" | "day" | "days" | "w" | "wk" | "wks" | "week" | "weeks" => &mut l.day,
        "m" | "mo" | "mos" | "month" | "months" => &mut l.month,
        "y" | "yr" | "yrs" | "year" | "years" => &mut l.year,
        _ => return None,
    };
    // the original lets nonsense like 9999999999999d through and then fails; here it can't be read
    let Some(n) = digits.parse::<i64>().ok().filter(|n| *n <= MAX_RELATIVE) else {
        return Some(None);
    };
    *part -= if unit.starts_with('w') { 7 * n } else { n };
    Some(from_local(clock, l).map(|at| When { at, unit: Unit::Exact }))
}

fn digits_at(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_digit).count()
}

/// The id at the end of ".com/channels/(server)/(channel)/(message)", which is what follows "discord" in a link
fn id_in_link(after_discord: &str) -> Option<&str> {
    let mut c = Cursor { rest: after_discord };
    c.eat("app");
    let server = c.eat(".com/channels/") && (c.eat("@me") || !c.digits().is_empty()) && c.eat("/");
    if !server || c.digits().is_empty() || !c.eat("/") {
        return None;
    }
    let len = digits_at(c.rest).min(*ID_DIGITS.end());
    ID_DIGITS.contains(&len).then(|| &c.rest[..len])
}

/// The message id in a link to a message, or a bare message id
fn message_id(raw: &str) -> Option<&str> {
    raw.match_indices("discord")
        .find_map(|(at, name)| id_in_link(&raw[at + name.len()..]))
        .or_else(|| (ID_DIGITS.contains(&raw.len()) && digits_at(raw) == raw.len()).then_some(raw))
}

/// "15.09.2026" or "9/15": two numbers, the year if typed, and the time
fn numeric(s: &str, sep: &str) -> Option<(i64, i64, Option<i64>, Time)> {
    let mut c = Cursor { rest: s };
    let a = c.small()?;
    if !c.eat(sep) {
        return None;
    }
    let b = c.small()?;
    let mut year = None;
    if c.eat(sep) {
        // "26" means 2026
        year = c.number(&[2, 4]).map(|(y, digits)| if digits == 2 { 2000 + y } else { y });
        // "15.09." may end in a dot, "15/09/" may not end in a slash
        if year.is_none() && sep == "/" {
            return None;
        }
    }
    c.time_to_end().map(|time| (a, b, year, time))
}

/// "2026-09-15"
fn iso(s: &str) -> Option<(i64, i64, i64, Time)> {
    let mut c = Cursor { rest: s };
    let (year, _) = c.number(&[4])?;
    let month = if c.eat("-") { c.small()? } else { return None };
    let day = if c.eat("-") { c.small()? } else { return None };
    c.time_to_end().map(|time| (year, month, day, time))
}

/// Understands dates, times, "yesterday", "7d", month names and message links. None = no idea.
pub fn parse_when(input: &str, clock: &dyn Clock, now: i64, day_first: bool) -> Option<When> {
    let raw = input.trim_matches(is_js_space);
    if let Some(id) = message_id(raw) {
        return Some(When { at: snowflake_to_ms(id)?, unit: Unit::Ms });
    }
    let lower = raw.to_lowercase();
    let s = lower.split(is_js_space).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    let s = s.as_str();
    let midnight = |year, month, day, unit| {
        from_local(clock, Local { year, month, day, ..Local::default() }).map(|at| When { at, unit })
    };
    let dated = |year: Option<i64>, month, day, time: Time| {
        let at = match year {
            Some(y) => make_date(clock, y, month, day, time),
            None => guess_year(clock, now, month, day, time),
        };
        at.map(|at| When { at, unit: time.unit() })
    };

    if s == "now" {
        return Some(When { at: now, unit: Unit::Exact });
    }
    if s == "today" || s == "yesterday" {
        let l = local(clock, now);
        return midnight(l.year, l.month, l.day - i64::from(s == "yesterday"), Unit::Day);
    }
    if let Some(found) = relative(clock, s, now) {
        return found;
    }
    if let Some((year, month, day, time)) = iso(s) {
        return dated(Some(year), month, day, time);
    }
    if let Some((day, month, year, time)) = numeric(s, ".") {
        return dated(year, month, day, time);
    }
    if let Some((a, b, year, time)) = numeric(s, "/") {
        // the number above 12 is the day, otherwise follow Discord's language
        let day_is_first = a > 12 || (b <= 12 && day_first);
        let (day, month) = if day_is_first { (a, b) } else { (b, a) };
        return dated(year, month, day, time);
    }
    if let Some((day, month, year, time)) = day_month(s).or_else(|| month_day(s)) {
        return dated(year, month?, day, time);
    }
    // a JavaScript habit: new Date(50, ...) is the year 1950
    let js_year = |y: i64| if y < 100 { 1900 + y } else { y };
    if let Some((word, year)) = month_year(s) {
        return midnight(js_year(year), month_index(word)?, 1, Unit::Month);
    }
    if s.len() == 4 && digits_at(s) == 4 {
        return midnight(js_year(s.parse().ok()?), 1, 1, Unit::Year);
    }
    None
}

/// "to" includes the whole day / minute / month you typed, so the cut-off is the start of the next one
fn end_of(clock: &dyn Clock, w: When) -> Option<i64> {
    let mut l = local(clock, w.at);
    match w.unit {
        Unit::Exact => return Some(w.at),
        Unit::Ms => l.ms += 1,
        Unit::Minute => l.minute += 1,
        Unit::Day => l.day += 1,
        Unit::Month => l.month += 1,
        Unit::Year => l.year += 1,
    }
    from_local(clock, l)
}

/// " from ... to ..." for messages, "" when there is no range
pub fn describe_range(range: &DateRange, clock: &dyn Clock, locale: Locale) -> String {
    let nice = |at| nice_date(clock, at, locale);
    match (range.after, range.before.map(|b| b - 1)) {
        (Some(after), Some(last)) => format!(" from {} to {}", nice(after), nice(last)),
        (Some(after), None) => format!(" from {} until now", nice(after)),
        (None, Some(last)) => format!(" from the very first message to {}", nice(last)),
        (None, None) => String::new(),
    }
}

/// Turns the typed "from" and "to" into a range, or explains what's wrong
pub fn build_range(from: &str, to: &str, clock: &dyn Clock, now: i64, locale: Locale) -> Result<DateRange, String> {
    let read = |text: &str, which: &str| {
        parse_when(text, clock, now, locale.day_first()).ok_or_else(|| {
            format!("I couldn't read the \"{which}\" date `{}`. Try something like {DATE_EXAMPLES}.", text.trim())
        })
    };
    let mut range = DateRange::default();
    if !from.trim().is_empty() {
        range.after = Some(read(from, "from")?.at);
    }
    if !to.trim().is_empty() {
        range.before = end_of(clock, read(to, "to")?);
    }
    let nice = |at| nice_date(clock, at, locale);
    if let (Some(after), Some(before)) = (range.after, range.before) {
        if after >= before {
            return Err(format!("\"from\" ({}) has to be before \"to\" ({}).", nice(after), nice(before - 1)));
        }
    }
    match range.after {
        Some(after) if after > now => {
            Err(format!("\"from\" ({}) is in the future, so there's nothing to export yet.", nice(after)))
        }
        _ => Ok(range),
    }
}
