// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Reading a whole server: first which channels and threads there are, then their messages, newest first
//! across all of them.

use crate::context::{Failed, Summary, Target};
use crate::date_range::DateRange;
use crate::engine::breathe;
use crate::fetch::{time_fraction, FetchError, Fetcher, Reading, Refusal, PAGE};
use crate::marks::{ExportMark, ALL_THREADS};
use crate::model::{Channel, LastMessage, Message, Messages};
use crate::select::Limits;
use crate::text::{count, plural};
use crate::time::{cmp_id, ms_to_snowflake, next_id, parse_iso, snowflake_to_ms};
use std::cmp::Ordering;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet, VecDeque};

/// channels with their own messages: text, announcement, and the chat inside voice / stage channels
pub(crate) const MESSAGE_KINDS: [i64; 4] = [0, 5, 2, 13];
/// channels that can have threads: text, announcement, forum, media (the last two only have posts, which are threads)
pub(crate) const THREAD_PARENT_KINDS: [i64; 4] = [0, 5, 15, 16];
const VOICE_KINDS: [i64; 2] = [2, 13];
const THREAD_KINDS: [i64; 3] = [10, 11, 12];
const PRIVATE_THREAD: i64 = 12;
/// pages of old threads read per channel, 100 threads each
const MAX_THREAD_PAGES: usize = 200;
/// share of the progress bar for finding the threads
const FINDING_SHARE: f64 = 0.1;
/// higher than any real id: "could have a message as new as can be"
const TOP: &str = "99999999999999999999";

/// One channel's messages, oldest first
pub struct KeptGroup {
    pub target: Target,
    pub messages: Messages,
}

fn is_older(id: &str, than: &str) -> bool {
    cmp_id(id, than) == Ordering::Less
}

/// Threads by the channel they're in, and which private ones can be read
#[derive(Default)]
struct Threads {
    by_parent: HashMap<String, BTreeMap<String, Channel>>,
    joined: HashSet<String>,
}

impl Threads {
    fn add(&mut self, t: Channel, readable: &HashSet<&str>) {
        let Some(parent) = t.parent_id.clone() else { return };
        if THREAD_KINDS.contains(&t.kind) && readable.contains(parent.as_str()) {
            self.by_parent.entry(parent).or_default().insert(t.id.clone(), t);
        }
    }

    fn has(&self, id: &str) -> bool {
        self.by_parent.values().any(|list| list.contains_key(id))
    }

    /// oldest first
    fn of(&mut self, channel_id: &str) -> Vec<Channel> {
        let mut list: Vec<Channel> = self.by_parent.remove(channel_id).unwrap_or_default().into_values().collect();
        list.sort_by(|a, b| cmp_id(&a.id, &b.id));
        list
    }
}

/// A channel while it's being read
struct Cursor {
    /// place in the list of targets
    index: usize,
    /// the oldest message id it may give (None = from the very start)
    min_id: Option<String>,
    /// fetched but not yet looked at, newest first
    buf: VecDeque<Message>,
    /// the next page starts below this message id
    before: Option<String>,
    fetched: bool,
    /// no more pages
    done: bool,
}

/// A cursor with the newest message it can still give (a guess that's never too low until its first page is in)
struct Ranked {
    bound: String,
    cursor: Cursor,
}

impl Ranked {
    fn new(cursor: Cursor, first_guess: &str) -> Self {
        let bound = match cursor.buf.front() {
            Some(m) => m.id.clone(),
            None if cursor.fetched => cursor.before.clone().unwrap_or_else(|| "0".into()),
            None => first_guess.to_string(),
        };
        Self { bound, cursor }
    }
}

impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> Ordering {
        // on a tie, the one higher up in the channel list goes first
        cmp_id(&self.bound, &other.bound).then_with(|| other.cursor.index.cmp(&self.cursor.index))
    }
}

impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Ranked {}

impl Fetcher<'_> {
    /// The channels that can be read, ordered like the channel list: no category first, then by category;
    /// text above voice; then by position
    async fn readable_channels(&self, guild_id: &str, summary: &mut Summary) -> Result<Vec<Channel>, FetchError> {
        let all = self.ask(|| self.source.server_channels(guild_id)).await?;
        let positions: HashMap<&str, i64> = all.iter().map(|c| (c.id.as_str(), c.position.unwrap_or(0))).collect();
        let category = |c: &Channel| c.parent_id.as_deref().map_or(0, |p| positions.get(p).copied().unwrap_or(0) + 1);
        let mut readable = Vec::new();
        for c in &all {
            if !MESSAGE_KINDS.contains(&c.kind) && !THREAD_PARENT_KINDS.contains(&c.kind) {
                continue; // categories, directories...
            }
            // can't tell: try it, a "no permission" answer is reported per channel
            if self.source.can_read(c).unwrap_or(true) {
                readable.push(c.clone());
            } else {
                summary.closed.push(c.clone());
            }
        }
        readable.sort_by(|a, b| {
            let key = |c: &Channel| (category(c), VOICE_KINDS.contains(&c.kind), c.position.unwrap_or(0));
            key(a).cmp(&key(b)).then_with(|| cmp_id(&a.id, &b.id))
        });
        Ok(readable)
    }

    /// Adds the server's active threads
    async fn list_active(
        &self,
        guild_id: &str,
        readable: &HashSet<&str>,
        threads: &mut Threads,
        summary: &mut Summary,
    ) {
        match self.ask(|| self.source.active_threads(guild_id)).await {
            Ok((active, joined)) => {
                threads.joined.extend(joined);
                active.into_iter().for_each(|t| threads.add(t, readable));
                summary.listed.insert(ALL_THREADS.into());
            }
            Err(e) if e.kind == Refusal::Cancelled => {}
            Err(e) => {
                summary.listed.remove(ALL_THREADS);
                summary.unlisted.insert(ALL_THREADS.into(), e.is_lasting());
                summary.thread_notes.push(format!(
                    "couldn't get the list of active threads ({}), only the ones Discord had loaded were read",
                    e.message
                ));
            }
        }
        self.pause().await;
    }

    /// Adds one channel's active threads. False when they couldn't be listed.
    async fn list_active_in(
        &self,
        c: &Channel,
        readable: &HashSet<&str>,
        threads: &mut Threads,
        summary: &mut Summary,
        refusals: &mut BTreeMap<String, usize>,
    ) -> bool {
        let answer = self.ask(|| self.source.active_threads_in(&c.id)).await;
        self.pause().await;
        match answer {
            Ok((active, joined)) => {
                threads.joined.extend(joined);
                active.into_iter().for_each(|t| threads.add(t, readable));
                true
            }
            Err(e) => {
                if e.kind != Refusal::Cancelled {
                    summary.unlisted.insert(c.id.clone(), e.is_lasting());
                    *refusals.entry(e.message).or_default() += 1;
                }
                false
            }
        }
    }

    /// All of a channel's threads, for clients that list active ones by channel. The active ones come once more at
    /// the end: a thread that was archived, or woken up by a new message, in between was in neither list.
    async fn list_channel(
        &self,
        c: &Channel,
        after: Option<i64>,
        readable: &HashSet<&str>,
        threads: &mut Threads,
        summary: &mut Summary,
        refusals: &mut BTreeMap<String, usize>,
    ) {
        let active = self.list_active_in(c, readable, threads, summary, refusals).await;
        self.list_archived(c, after, readable, threads, summary).await;
        let again = active && summary.listed.contains(&c.id) && !self.progress.cancelled();
        if !(again && self.list_active_in(c, readable, threads, summary, refusals).await) {
            summary.listed.remove(&c.id);
        }
    }

    /// Adds a channel's older (archived) public threads, back to the ones archived before `after`
    async fn list_archived(
        &self,
        c: &Channel,
        after: Option<i64>,
        readable: &HashSet<&str>,
        threads: &mut Threads,
        summary: &mut Summary,
    ) {
        let mut before: Option<String> = None;
        for _ in 0..MAX_THREAD_PAGES {
            if self.progress.cancelled() {
                return;
            }
            let page = self.ask(|| self.source.archived_threads(&c.id, before.as_deref())).await;
            self.pause().await;
            let page = match page {
                Ok(page) => page,
                Err(e) if e.kind == Refusal::Cancelled => return,
                Err(e) => {
                    let name = c.name.as_deref().unwrap_or(&c.id);
                    summary.thread_notes.push(format!("#{name}: couldn't list old threads ({})", e.message));
                    summary.unlisted.insert(c.id.clone(), e.is_lasting());
                    return;
                }
            };
            let archived_at = page.threads.last().and_then(|t| t.thread_metadata.as_ref()?.archive_timestamp.clone());
            page.threads.into_iter().for_each(|t| threads.add(t, readable));
            // threads archived before "from" can't have anything newer than that
            let too_old = |at: &String| after.is_some_and(|after| parse_iso(at).is_some_and(|at| at < after));
            before = archived_at.filter(|at| page.has_more && !too_old(at));
            if before.is_none() {
                break;
            }
        }
        summary.listed.insert(c.id.clone());
    }

    /// Threads and forum posts: the ones the client knows, the active ones, and older archived public ones.
    /// Private threads only while they're active and joined, unless the last export still saw them active.
    async fn find_threads(
        &self,
        guild_id: &str,
        channels: &[Channel],
        range: &DateRange,
        since: Option<&ExportMark>,
        summary: &mut Summary,
    ) -> Threads {
        let readable: HashSet<&str> = channels.iter().map(|c| c.id.as_str()).collect();
        let mut threads = Threads::default();
        for t in channels.iter().flat_map(|c| self.source.known_threads(&c.id)) {
            threads.joined.insert(t.id.clone());
            threads.add(t, &readable);
        }
        let parents: Vec<&Channel> = channels.iter().filter(|c| THREAD_PARENT_KINDS.contains(&c.kind)).collect();
        let by_channel = self.source.lists_active_by_channel();
        if !parents.is_empty() && !by_channel {
            self.list_active(guild_id, &readable, &mut threads, summary).await;
        }
        // why active threads couldn't be listed -> in how many channels
        let mut refusals = BTreeMap::new();
        for (i, c) in parents.iter().enumerate() {
            if self.progress.cancelled() {
                break;
            }
            // how far back this channel's threads can matter (one that was active when the last export ran was archived
            // after it, so a missing list of active threads doesn't need older ones)
            let after = since.map_or(range.after, |mark| {
                let missed = mark.threads_behind.get(&c.id).filter(|id| is_older(id, &mark.up_to_id));
                snowflake_to_ms(missed.unwrap_or(&mark.up_to_id))
            });
            if by_channel {
                self.list_channel(c, after, &readable, &mut threads, summary, &mut refusals).await;
            } else {
                self.list_archived(c, after, &readable, &mut threads, summary).await;
            }
            let done = (i + 1) as f64 / parents.len() as f64;
            let text = format!("Finding threads... {} of {} channels", i + 1, parents.len());
            self.progress.update(Some(done * FINDING_SHARE), &text);
        }
        for (why, n) in refusals {
            summary.thread_notes.push(format!(
                "couldn't list the active threads of {} ({why}), so they are missing unless they're archived",
                plural(n, "channel")
            ));
        }
        if by_channel && !self.progress.cancelled() {
            // every channel was asked, and the ones that failed are remembered one by one
            summary.listed.insert(ALL_THREADS.into());
        }
        // once more: an archived thread somebody just posted in was in neither list
        if !by_channel && summary.listed.contains(ALL_THREADS) && !self.progress.cancelled() {
            self.list_active(guild_id, &readable, &mut threads, summary).await;
        }

        // threads the last export couldn't read, and its private ones: they may have been archived since
        let missed: BTreeSet<&String> =
            since.into_iter().flat_map(|mark| mark.behind.keys().chain(&mark.private_threads)).collect();
        for id in missed {
            if self.progress.cancelled() {
                break;
            }
            let is_closed = summary.closed.iter().any(|c| c.id == *id);
            if is_closed || readable.contains(id.as_str()) || threads.has(id) {
                continue;
            }
            match self.ask(|| self.source.thread(id)).await {
                Ok(t) => {
                    threads.joined.insert(id.clone()); // it was read before, or tried
                    threads.add(t, &readable);
                }
                Err(e) if e.kind == Refusal::NotFound => {
                    summary.settled.insert(id.clone()); // deleted
                }
                Err(_) => {}
            }
            self.pause().await;
        }
        summary.unfinished = self.progress.cancelled();
        threads
    }

    /// Every channel and thread of a server that can be read, in the order of the channel list.
    /// since = the export to carry on from: threads it missed are looked for further back.
    pub async fn server_targets(
        &self,
        guild_id: &str,
        range: &DateRange,
        since: Option<&ExportMark>,
    ) -> Result<(Vec<Target>, Summary), FetchError> {
        let guild_name = self.source.guild_name(guild_id).unwrap_or_else(|| "Unknown server".into());
        let started_at = self.clock.now_ms();
        let mut summary =
            Summary { guild_id: guild_id.into(), guild_name, kept: "messages", started_at, ..Summary::default() };
        let channels = self.readable_channels(guild_id, &mut summary).await?;
        let mut threads = self.find_threads(guild_id, &channels, range, since, &mut summary).await;

        let range_start = range.after.map(ms_to_snowflake);
        let before_id = range.before.map(ms_to_snowflake);
        let mut targets = Vec::new();
        for c in channels {
            let name = c.name.clone().unwrap_or_else(|| c.id.clone());
            if MESSAGE_KINDS.contains(&c.kind) {
                targets.push(Target {
                    id: c.id.clone(),
                    name: name.clone(),
                    kind: c.kind,
                    parent_id: None,
                    last_message: c.last_message_id,
                });
            }
            for t in threads.of(&c.id) {
                if t.kind == PRIVATE_THREAD {
                    // old private threads you're not in can't be read
                    if !threads.joined.contains(&t.id) {
                        continue;
                    }
                    let archived = t.thread_metadata.as_ref().is_some_and(|m| m.archived);
                    if !archived || before_id.is_some() {
                        summary.private_threads.push(t.id.clone());
                    }
                }
                // started after "to": nothing in range
                if before_id.as_deref().is_some_and(|b| !is_older(&t.id, b)) {
                    continue;
                }
                let after_id = since.map(|m| next_id(m.covered_to(&t.id, Some(&c.id)))).or_else(|| range_start.clone());
                if let (Some(after), LastMessage::Id(last)) = (&after_id, &t.last_message_id) {
                    if is_older(last, after) {
                        summary.settled.insert(t.id);
                        continue;
                    }
                }
                let name = format!("{name} / {}", t.name.as_deref().unwrap_or(&t.id));
                let parent_id = Some(c.id.clone());
                targets.push(Target { id: t.id, name, kind: t.kind, parent_id, last_message: t.last_message_id });
            }
        }
        let now = self.clock.now_ms();
        for t in &targets {
            match (&t.last_message, &t.parent_id) {
                (LastMessage::Id(id), None) => summary.was_there(id),
                // (the lists of threads came later)
                (LastMessage::Id(id), Some(_)) => summary.is_there(id, now),
                _ => {}
            }
        }
        Ok((targets, summary))
    }

    /// Fetches a channel's next page into its cursor
    async fn fill(&self, c: &mut Cursor, target: &Target, summary: &mut Summary) {
        let page = self.page(&target.id, c.before.as_deref()).await;
        if matches!(&page, Err(e) if e.kind == Refusal::Cancelled) {
            return; // nothing was read, so nothing changes; the caller sees the cancel
        }
        c.fetched = true;
        match page {
            Ok(page) => {
                c.done = page.len() < PAGE;
                if let Some(last) = page.last() {
                    c.before = Some(last.id.clone());
                }
                for m in page {
                    if c.min_id.as_deref().is_some_and(|min| is_older(&m.id, min)) {
                        c.done = true; // older than "from" / the last export
                        break;
                    }
                    c.buf.push_back(m);
                }
            }
            Err(e) => {
                let lasting = e.is_lasting();
                let why = if e.kind == Refusal::Forbidden { "no permission".to_string() } else { e.message };
                summary.failed.push(Failed { target: target.clone(), why, lasting });
                c.done = true;
            }
        }
        self.pause().await;
    }

    /// Reads many channels at once, newest messages first across all of them, so "Max messages" keeps the newest
    /// ones of the whole server. A channel is only read once its newest message could still make the cut, so quiet
    /// or old channels cost nothing when the limit is reached early.
    /// since = the export to carry on from: every channel is read back to where that one covered it.
    pub async fn server(
        &self,
        targets: Vec<Target>,
        summary: &mut Summary,
        range: &DateRange,
        limits: &Limits,
        since: Option<&ExportMark>,
    ) -> (Vec<KeptGroup>, Reading) {
        let mut reading = Reading { cancelled: summary.unfinished, ..Reading::default() };
        let mut kept: Vec<Messages> = targets.iter().map(|_| Messages::new()).collect();
        let max = limits.max.unwrap_or(usize::MAX);
        let start_before = self.start_before(range);
        let base_min = limits.min_id.clone().or_else(|| range.after.map(ms_to_snowflake));
        let start_ms = base_min.as_deref().map_or(limits.start_ms, snowflake_to_ms);
        let mut newest_ms = None;
        let (mut total, mut channels_done, mut asked) = (0, 0, false);

        let mut heap = BinaryHeap::new();
        for (index, t) in targets.iter().enumerate() {
            // "from", or right after where the last export ended there
            let min_id =
                since.map(|m| next_id(m.covered_to(&t.id, t.parent_id.as_deref()))).or_else(|| base_min.clone());
            let guess = match &t.last_message {
                LastMessage::Never => None,
                LastMessage::Unknown => Some(TOP),
                LastMessage::Id(last) if min_id.as_deref().is_some_and(|min| is_older(last, min)) => None,
                LastMessage::Id(last) => Some(last.as_str()),
            };
            let Some(guess) = guess else {
                channels_done += 1; // nothing to read
                continue;
            };
            let guess = start_before.as_deref().filter(|b| is_older(b, guess)).unwrap_or(guess);
            let before = start_before.clone();
            heap.push(Ranked::new(
                Cursor { index, min_id, buf: VecDeque::new(), before, fetched: false, done: false },
                guess,
            ));
        }

        while total < max {
            if self.progress.cancelled() {
                reading.cancelled |= !heap.is_empty();
                break;
            }
            let Some(Ranked { cursor: mut c, .. }) = heap.pop() else { break };
            let target = &targets[c.index];
            if c.buf.is_empty() {
                if !c.done {
                    self.fill(&mut c, target, summary).await;
                }
                let all_read = c.buf.is_empty() && c.done && heap.is_empty();
                if !all_read && self.source.memory_full() {
                    // (what's kept is newer than everything that isn't)
                    reading.broken_off = Some(self.memory_full(reading.oldest_kept.as_deref()));
                    break;
                }
                if c.buf.is_empty() && c.done {
                    channels_done += 1;
                } else {
                    heap.push(Ranked::new(c, TOP));
                }
                continue;
            }

            // this channel's newest message is the newest one left anywhere: take it, and the ones
            // after it that are still newer than anything the other channels can give
            let next = heap.peek().map(|r| r.bound.clone());
            let had = total;
            let had_here = kept[c.index].len();
            while total < max {
                let Some(first) = c.buf.front() else { break };
                if next.as_deref().is_some_and(|next| is_older(&first.id, next)) {
                    break;
                }
                let Some(mut m) = c.buf.pop_front() else { break };
                reading.scanned += 1;
                newest_ms = newest_ms.or_else(|| snowflake_to_ms(&m.id));
                // the first one taken from a channel is its newest
                if let Entry::Vacant(newest) = reading.newest_by_target.entry(target.id.clone()) {
                    newest.insert(m.id.clone());
                    summary.is_there(&m.id, self.clock.now_ms());
                }
                if limits.keeps(&m) {
                    if !limits.keep_raw {
                        m.raw = None;
                    }
                    kept[c.index].push(Box::new(m));
                    total += 1;
                }
            }
            if total > had {
                // (messages come newest first across all channels)
                reading.oldest_kept = kept[c.index].last().map(|m| m.id.clone());
            }
            if !self.found(&kept[c.index][had_here..], limits, &mut asked).await {
                reading.refused = true;
                break;
            }
            if c.buf.is_empty() && c.done {
                channels_done += 1;
            } else {
                heap.push(Ranked::new(c, TOP));
            }

            let now_at = heap.peek().filter(|r| r.bound != TOP).and_then(|r| snowflake_to_ms(&r.bound));
            let by_time = time_fraction(start_ms, newest_ms, now_at).unwrap_or(0.0);
            let by_channels = channels_done as f64 / targets.len() as f64;
            let by_count = limits.max.map_or(0.0, |max| total as f64 / max as f64);
            let kept_text = if limits.filters() { limits.kept_text(total) } else { count(total) };
            let text = format!(
                "Read {} messages, kept {kept_text} ({channels_done} of {} channels done)",
                count(reading.scanned),
                targets.len()
            );
            self.progress.update(Some(by_time.max(by_channels).max(by_count).min(1.0)), &text);
            breathe(self.source).await;
        }
        // the limit cut it short while channels still had older messages
        reading.hit_cap = total >= max && !heap.is_empty();

        let mut groups = Vec::new();
        for (target, mut messages) in targets.iter().cloned().zip(kept) {
            if !messages.is_empty() {
                messages.reverse();
                groups.push(KeptGroup { target, messages });
            }
        }
        summary.searched = targets;
        (groups, reading)
    }
}
