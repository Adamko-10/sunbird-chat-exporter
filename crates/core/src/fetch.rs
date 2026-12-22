// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Reading one chat, page by page, from the newest message back.

use crate::date_range::DateRange;
use crate::model::Message;
use crate::select::Limits;
use crate::source::{Progress, Source, SourceError};
use crate::text::count;
use crate::time::{cmp_id, ms_to_snowflake, parse_iso, snowflake_to_ms, Clock};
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
    /// newest message looked at, for "since last export" (one chat)
    pub newest_id: Option<String>,
    /// the same per channel and thread (whole server)
    pub newest_by_target: HashMap<String, String>,
    /// the oldest message kept (whole server)
    pub oldest_kept: Option<String>,
}

pub struct Fetcher<'a> {
    pub source: &'a dyn Source,
    pub progress: &'a dyn Progress,
    pub clock: &'a dyn Clock,
    /// pause between requests, so Discord isn't asked too often
    pub delay: Duration,
}

/// How far an export got, by time: from the newest message (0) back to where it stops (1)
pub(crate) fn time_fraction(start: Option<i64>, newest: Option<i64>, current: Option<i64>) -> Option<f64> {
    let (start, newest, current) = (start?, newest?, current?);
    (newest > start).then(|| ((newest - current) as f64 / (newest - start) as f64).clamp(0.0, 1.0))
}

impl Fetcher<'_> {
    pub(crate) fn pause(&self) {
        self.source.wait(self.delay);
    }

    /// Asks, waiting out rate limits and trying again after hiccups
    pub(crate) fn ask<T>(&self, get: impl Fn() -> Result<T, SourceError>) -> Result<T, FetchError> {
        let failed = |message: String, kind| Err(FetchError { message, kind });
        for attempt in 1..=MAX_ATTEMPTS {
            let wait_ms = match get() {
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
            self.source.wait(Duration::from_millis(wait_ms));
        }
        failed("Too many failed attempts, giving up.".into(), Refusal::Other)
    }

    pub(crate) fn page(&self, channel_id: &str, before: Option<&str>) -> Result<Vec<Message>, FetchError> {
        self.ask(|| self.source.messages(channel_id, before, PAGE)).map_err(|e| {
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
    pub fn chat(
        &self,
        channel_id: &str,
        range: &DateRange,
        limits: &Limits,
    ) -> Result<(Vec<Message>, Reading), FetchError> {
        let mut kept: Vec<Message> = Vec::new();
        let mut reading = Reading::default();
        let mut before = self.start_before(range);
        let min_id = limits.min_id.clone().or_else(|| range.after.map(ms_to_snowflake));
        let max = limits.max.unwrap_or(usize::MAX);
        let start_ms = min_id.as_deref().map_or(limits.start_ms, snowflake_to_ms);
        let mut newest_ms = None;
        // false once the start of the chat (or the "from" date) was reached
        let mut more = true;

        while more && kept.len() < max {
            if self.progress.cancelled() {
                reading.cancelled = true;
                break;
            }
            let page = self.page(channel_id, before.as_deref())?;
            let (Some(first), Some(last)) = (page.first(), page.last()) else {
                more = false;
                break;
            };
            newest_ms = newest_ms.or_else(|| parse_iso(&first.timestamp));
            let current_ms = parse_iso(&last.timestamp);
            before = Some(last.id.clone());
            more = page.len() >= PAGE;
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
                    kept.push(m);
                }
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
            if more {
                self.pause();
            }
        }
        // the limit cut it short (not just "the chat happens to be exactly that long")
        reading.hit_cap = kept.len() > max || (kept.len() == max && more);
        kept.truncate(max);
        kept.reverse();
        Ok((kept, reading))
    }
}
