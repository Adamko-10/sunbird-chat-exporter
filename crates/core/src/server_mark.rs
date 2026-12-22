// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What a whole-server export has to remember, so the next `since_last` skips nothing: also the channels and
//! threads that couldn't be opened, read or listed, and where they were covered before.

use crate::context::Summary;
use crate::date_range::DateRange;
use crate::fetch::Reading;
use crate::fetch_server::{MESSAGE_KINDS, THREAD_PARENT_KINDS};
use crate::marks::{ExportMark, Points, ALL_THREADS};
use crate::model::LastMessage;
use crate::time::{cmp_id, ms_to_snowflake, prev_id};
use std::cmp::Ordering;
use std::collections::HashSet;

const FROM_THE_START: &str = "0";

fn is_newer(id: &str, than: &str) -> bool {
    cmp_id(id, than) == Ordering::Greater
}

/// The place an export covered up to. Everything that existed when it started was looked at (channels are read one
/// after another, so a single "newest message" could skip a quiet channel's later ones).
fn covered_up_to(
    reading: &Reading,
    summary: &Summary,
    range: &DateRange,
    prior: Option<&ExportMark>,
    started_at: i64,
) -> String {
    let until = range.before.map_or(started_at, |b| b.min(started_at));
    let by_clock = prev_id(&ms_to_snowflake(until));
    // not past the newest message there is, or a computer clock that runs ahead would skip the ones posted right after this
    let last_ids = summary.searched.iter().filter_map(|t| match &t.last_message {
        LastMessage::Id(id) => Some(id.as_str()),
        _ => None,
    });
    let seen = reading.newest_by_target.values().map(String::as_str).chain(last_ids);
    let newest_seen =
        seen.chain(prior.map(|p| p.up_to_id.as_str())).max_by(|a, b| cmp_id(a, b)).unwrap_or(FROM_THE_START);
    if is_newer(&by_clock, newest_seen) {
        newest_seen.to_string()
    } else {
        by_clock
    }
}

/// `prior` is the export this one carried on from (then `is_since`), or else the last one of the same kind.
/// The caller fills in when, where and how many.
pub fn server_mark(
    reading: &Reading,
    summary: &Summary,
    range: &DateRange,
    prior: Option<&ExportMark>,
    is_since: bool,
    started_at: i64,
) -> ExportMark {
    let up_to_id = covered_up_to(reading, summary, range, prior, started_at);
    // read later than that, with newer messages already in this export
    let mut channels: Points = reading
        .newest_by_target
        .iter()
        .filter(|(_, newest)| is_newer(newest, &up_to_id))
        .map(|(id, newest)| (id.clone(), newest.clone()))
        .collect();
    let (mut behind, mut threads_behind) = (Points::new(), Points::new());

    // where something no earlier export had starts to be missing: where "Max messages" stopped, at "from", or at the
    // very beginning
    let start = match (&reading.oldest_kept, range.after) {
        (Some(oldest), _) if reading.hit_cap => prev_id(oldest),
        (_, Some(after)) => prev_id(&ms_to_snowflake(after)),
        _ => FROM_THE_START.to_string(),
    };
    let covered =
        |id: &str, thread_of: Option<&str>| prior.map_or(start.as_str(), |p| p.covered_to(id, thread_of)).to_string();
    let threads_covered = |id: &str| prior.map_or(start.as_str(), |p| p.threads_covered_to(id)).to_string();
    for c in &summary.closed {
        if MESSAGE_KINDS.contains(&c.kind) {
            behind.insert(c.id.clone(), covered(&c.id, None));
        }
        if THREAD_PARENT_KINDS.contains(&c.kind) {
            threads_behind.insert(c.id.clone(), threads_covered(&c.id));
        }
    }
    for t in summary.failed.iter().map(|f| &f.target) {
        behind.insert(t.id.clone(), covered(&t.id, t.parent_id.as_deref()));
        channels.remove(&t.id);
    }
    for id in summary.unlisted.keys() {
        threads_behind.insert(id.clone(), threads_covered(id));
    }

    let searched: HashSet<&str> = summary.searched.iter().map(|t| t.id.as_str()).collect();
    if let Some(prior) = prior {
        // what the earlier export missed stays missed, unless this one went back far enough and read it
        let went_back_to = |point: &str| {
            !reading.hit_cap && (is_since || range.after.is_none() || cmp_id(&start, point) != Ordering::Greater)
        };
        let was_read = |id: &str| searched.contains(id) || summary.settled.contains(id);
        for (id, point) in &prior.behind {
            if !(was_read(id) && went_back_to(point)) {
                behind.entry(id.clone()).or_insert_with(|| point.clone());
            }
        }
        for id in prior.private_threads.iter().filter(|id| !was_read(id)) {
            behind.entry(id.clone()).or_insert_with(|| prior.covered_to(id, None).to_string());
        }
        // (a missed thread can be active again: then it's in the list of active ones, or the missing list's own point covers it)
        let all_behind = threads_behind.get(ALL_THREADS).cloned();
        let active_from = |point: &str| {
            summary.listed.contains(ALL_THREADS)
                || all_behind.as_ref().is_some_and(|all| cmp_id(all, point) != Ordering::Greater)
        };
        for (id, point) in &prior.threads_behind {
            if !(summary.listed.contains(id) && active_from(point) && went_back_to(point)) {
                threads_behind.entry(id.clone()).or_insert_with(|| point.clone());
            }
        }
    }

    // threads that were read although others next to them are missing: don't give them again
    let mut own_point = |id: &str, point: &str| {
        channels.entry(id.to_string()).or_insert_with(|| point.to_string());
    };
    if !threads_behind.is_empty() {
        for t in &summary.searched {
            let missing = |parent: &String| [parent, ALL_THREADS].iter().any(|id| threads_behind.contains_key(*id));
            if t.parent_id.as_ref().is_some_and(missing) && !behind.contains_key(&t.id) {
                own_point(&t.id, &up_to_id);
            }
        }
        for (id, point) in prior.iter().flat_map(|p| &p.behind) {
            if !behind.contains_key(id) && summary.settled.contains(id) {
                own_point(id, point);
            }
        }
    }
    // the same for ones that weren't looked at now, and places the earlier export covered further than this one
    for (id, point) in prior.iter().flat_map(|p| &p.channels).flatten() {
        if is_newer(point, &up_to_id) || (!threads_behind.is_empty() && !searched.contains(id.as_str())) {
            own_point(id, point);
        }
    }

    ExportMark {
        up_to_id,
        channels: Some(channels),
        behind,
        threads_behind,
        private_threads: summary.private_threads.clone(),
        ..ExportMark::default()
    }
}
