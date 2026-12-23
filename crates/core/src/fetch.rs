// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Reading one chat, page by page, from the newest message back.

use crate::date_range::DateRange;
use crate::engine::{breathe, AsyncSource, Later};
use crate::model::{Message, Messages};
use crate::select::Limits;
use crate::source::{Progress, SourceError};
use crate::text::count;
use crate::time::{cmp_id, local, ms_to_snowflake, parse_iso, snowflake_to_ms, Clock};
use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::Duration;

/// the most messages Discord hands out at once
pub const PAGE: usize = 100;
const MAX_ATTEMPTS: u64 = 20;
/// waited on top of what a rate limit asks for
const RATE_LIMIT_EXTRA_MS: u64 = 250;
const RETRY_STEP_MS: u64 = 2000;
const FIRST_SERVER_ERROR: u16 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Forbidden,
    /// it doesn't exist (anymore)
    NotFound,
    /// the client can't do this at all
    Unsupported,
    /// Discord couldn't be reached, for a long time
    NoConnection,
    /// the user cancelled meanwhile
    Cancelled,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchError {
    pub message: String,
    pub kind: Refusal,
}

impl FetchError {
    /// Trying again soon is unlikely to help
    pub fn is_lasting(&self) -> bool {
        matches!(self.kind, Refusal::Forbidden | Refusal::Unsupported)
    }

    /// For the user, when the messages read before this error are saved
    fn broke_off(&self) -> String {
        let why = match self.kind {
            Refusal::NoConnection => "Discord couldn't be reached anymore".to_string(),
            Refusal::Forbidden => "Discord doesn't let you read this chat anymore".to_string(),
            Refusal::NotFound => "Discord says this chat doesn't exist anymore".to_string(),
            _ => format!("Discord didn't give out more messages ({})", self.message.trim_end_matches('.')),
        };
        format!("{why}, so this export only has what was read until then.")
    }
}

/// What reading found out, besides the messages
#[derive(Clone, Debug, Default)]
pub struct Reading {
    /// messages looked at (more than kept, when only some are wanted)
    pub scanned: usize,
    /// stopped because of the "Max messages" limit
    pub hit_cap: bool,
    /// stopped because the user cancelled: older messages were not looked at (a cancel after the last page doesn't count)
    pub cancelled: bool,
    /// the user was asked where to save and changed their mind
    pub refused: bool,
    /// Why it stopped although nobody wanted that, as a sentence for the user: Discord gave no more messages (only with
    /// [`Fetcher::keep_partial`]), or the memory is full. Older messages are missing then.
    pub broken_off: Option<String>,
    /// newest message looked at, for "since last export" (one chat)
    pub newest_id: Option<String>,
    /// the same per channel and thread (whole server)
    pub newest_by_target: HashMap<String, String>,
    /// the oldest message kept (whole server)
    pub oldest_kept: Option<String>,
}

/// Asked once, with the first message that will be saved; false stops the export
pub type FirstFound<'a> = dyn Fn(&Message) -> Later<'a, bool> + 'a;

pub struct Fetcher<'a> {
    pub source: &'a dyn AsyncSource,
    pub progress: &'a dyn Progress,
    pub clock: &'a dyn Clock,
    /// pause between requests, so Discord isn't asked too often
    pub delay: Duration,
    /// Discord gives no more messages (no connection, errors, no permission): keep what was read, instead of failing
    pub keep_partial: bool,
    /// (with `keep_partial`) every try of the last request failed, so the next one gets a single try until one works
    pub lost: Cell<bool>,
    pub first_found: Option<Box<FirstFound<'a>>>,
}

/// How far an export got, by time: from the newest message (0) back to where it stops (1)
pub(crate) fn time_fraction(start: Option<i64>, newest: Option<i64>, current: Option<i64>) -> Option<f64> {
    let (start, newest, current) = (start?, newest?, current?);
    (newest > start).then(|| ((newest - current) as f64 / (newest - start) as f64).clamp(0.0, 1.0))
}

impl Fetcher<'_> {
    pub(crate) async fn pause(&self) {
        self.source.wait(self.delay).await;
    }

    /// Asks where to save, as soon as there's something to save in these new messages. False = don't export.
    pub(crate) async fn found(&self, new: &[Box<Message>], limits: &Limits, asked: &mut bool) -> bool {
        let Some(ask) = self.first_found.as_ref().filter(|_| !*asked) else { return true };
        let Some(first) = new.iter().find(|m| limits.saves(m)) else { return true };
        *asked = true;
        ask(first).await
    }

    /// Asks, waiting out rate limits and trying again after hiccups
    pub async fn ask<'f, T>(&self, get: impl Fn() -> Later<'f, Result<T, SourceError>>) -> Result<T, FetchError> {
        let failed = |message: String, kind| Err(FetchError { message, kind });
        let mut reached = false;
        // what Discord answered last, if it was an error
        let mut status = None;
        let give_up_early = self.keep_partial && self.lost.get();
        for attempt in 1..=MAX_ATTEMPTS {
            let answer = get().await;
            reached |= !matches!(answer, Err(SourceError::Network(_)));
            let slowed_down = matches!(answer, Err(SourceError::RateLimited { .. }));
            if reached {
                self.lost.set(false);
            } else if give_up_early {
                break;
            }
            status = match &answer {
                Err(SourceError::Http { status, .. }) => Some(*status),
                _ => status,
            };
            let wait_ms = match answer {
                Ok(answer) => return Ok(answer),
                Err(SourceError::Forbidden | SourceError::Http { status: 403, .. }) => {
                    return failed("no permission".into(), Refusal::Forbidden);
                }
                Err(SourceError::Unsupported(why)) => return failed(why, Refusal::Unsupported),
                Err(SourceError::Http { status, message }) if status < FIRST_SERVER_ERROR => {
                    let kind = if status == 404 { Refusal::NotFound } else { Refusal::Other };
                    return failed(format!("Request failed ({status}): {message}"), kind);
                }
                Err(SourceError::RateLimited { retry_after_ms }) => retry_after_ms.saturating_add(RATE_LIMIT_EXTRA_MS),
                Err(SourceError::Http { .. } | SourceError::Network(_)) => RETRY_STEP_MS * attempt,
            };
            if attempt < MAX_ATTEMPTS && !slowed_down && !self.progress.cancelled() {
                self.progress.trying_again(attempt + 1, MAX_ATTEMPTS);
            }
            self.source.wait(Duration::from_millis(wait_ms)).await;
            if self.progress.cancelled() {
                return failed("cancelled".into(), Refusal::Cancelled);
            }
        }
        self.lost.set(!reached);
        let kind = if reached { Refusal::Other } else { Refusal::NoConnection };
        let last = status.map(|status| format!(" (HTTP {status})")).unwrap_or_default();
        failed(format!("Too many failed attempts, giving up{last}."), kind)
    }

    /// For the user, when the memory is full: everything newer than this message id was read
    pub(crate) fn memory_full(&self, back_to: Option<&str>) -> String {
        let day = back_to.and_then(snowflake_to_ms).map(|at| local(self.clock, at));
        let rest = day.map(|d| format!(" with `to: {}-{:02}-{:02}`", d.year, d.month, d.day)).unwrap_or_default();
        format!(
            "This is as much as fits into the memory at once, so older messages are missing. For those, run another export{rest}."
        )
    }

    pub(crate) async fn page(&self, channel_id: &str, before: Option<&str>) -> Result<Vec<Message>, FetchError> {
        self.ask(|| self.source.messages(channel_id, before, PAGE)).await.map_err(|e| {
            if e.kind == Refusal::Forbidden {
                let message = "No permission to read message history in this channel.".into();
                return FetchError { message, ..e };
            }
            e
        })
    }

    /// Where reading starts: right at the "to" date (one in the future just means "at the newest message")
    pub(crate) fn start_before(&self, range: &DateRange) -> Option<String> {
        range.before.filter(|b| *b < self.clock.now_ms()).map(ms_to_snowflake)
    }

    /// The messages of one chat that `limits` wants, oldest first
    pub async fn chat(
        &self,
        channel_id: &str,
        range: &DateRange,
        limits: &Limits,
    ) -> Result<(Messages, Reading), FetchError> {
        let mut kept = Messages::new();
        let mut reading = Reading::default();
        let mut before = self.start_before(range);
        let min_id = limits.min_id.clone().or_else(|| range.after.map(ms_to_snowflake));
        let max = limits.max.unwrap_or(usize::MAX);
        let start_ms = min_id.as_deref().map_or(limits.start_ms, snowflake_to_ms);
        let (mut newest_ms, mut asked) = (None, false);
        // false once the start of the chat (or the "from" date) was reached
        let mut more = true;

        while more && kept.len() < max {
            if self.progress.cancelled() {
                reading.cancelled = true;
                break;
            }
            let page = match self.page(channel_id, before.as_deref()).await {
                Ok(page) => page,
                Err(e) if e.kind == Refusal::Cancelled => {
                    reading.cancelled = true;
                    break;
                }
                Err(e) if self.keep_partial && !kept.is_empty() => {
                    reading.broken_off = Some(e.broke_off());
                    break;
                }
                Err(e) => return Err(e),
            };
            let (Some(first), Some(last)) = (page.first(), page.last()) else {
                more = false;
                break;
            };
            newest_ms = newest_ms.or_else(|| parse_iso(&first.timestamp));
            let current_ms = parse_iso(&last.timestamp);
            before = Some(last.id.clone());
            more = page.len() >= PAGE;
            let had = kept.len();
            for mut m in page {
                if min_id.as_deref().is_some_and(|min| cmp_id(&m.id, min) == Ordering::Less) {
                    more = false; // this one and everything after it is older than "from"
                    break;
                }
                reading.scanned += 1;
                reading.newest_id.get_or_insert_with(|| m.id.clone()); // pages are newest first
                if limits.keeps(&m) {
                    if !limits.keep_raw {
                        m.raw = None;
                    }
                    kept.push(Box::new(m));
                }
            }
            if !self.found(&kept[had..], limits, &mut asked).await {
                reading.refused = true;
                break;
            }

            let by_time = time_fraction(start_ms, newest_ms, current_ms);
            let by_count = limits.max.map(|max| kept.len() as f64 / max as f64).filter(|f| *f > 0.0);
            let fraction = by_time.into_iter().chain(by_count).reduce(f64::max).map(|f| f.min(1.0));
            let text = if limits.filters() {
                format!("Read {} messages, kept {}", count(reading.scanned), limits.kept_text(kept.len()))
            } else {
                format!("Read {} messages", count(kept.len()))
            };
            self.progress.update(fraction, &text);
            if more && kept.len() < max && self.source.memory_full() {
                reading.broken_off = Some(self.memory_full(before.as_deref()));
                break;
            }
            if more {
                self.pause().await;
            }
            breathe(self.source).await;
        }
        // the limit cut it short (not just "the chat happens to be exactly that long")
        reading.hit_cap = kept.len() > max || (kept.len() == max && more);
        kept.truncate(max);
        kept.reverse();
        Ok((kept, reading))
    }
}
