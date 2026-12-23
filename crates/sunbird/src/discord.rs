// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Reads chats through Discord's own session: Sunbird sends the requests, no token is ever seen here.

use crate::answers::{
    active_threads_path, archived_threads_path, content_range, header, messages_path, parse, read_answer,
    retry_after_ms, split_messages, ListedChannel, Named, ThreadList, MAX_OFFSET, SEARCH_PAGE,
};
use crate::host::{Host, NoAnswer, NoPiece, Piece};
use crate::progress::Shown;
use chat_exporter_core::engine::{at_once, ActiveThreads, AsyncSource, Body, Later};
use chat_exporter_core::model::{Channel, Message, User};
use chat_exporter_core::source::{Names, Progress, SourceError, ThreadPage};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

/// Work this long at most, then let others have a turn. Sunbird has one thread for all plugins, and stops a plugin
/// that computes for 5 seconds without a pause.
const SLICE_MS: u64 = 8;
/// (0 isn't enough: menus then often stay without our rows)
const PAUSE_MS: u32 = 1;
/// the clock is only looked at every so many messages
const LOOK_EVERY: u32 = 4;
/// long waits are cut into pieces, so a cancel doesn't take a minute
const WAIT_STEP_MS: u64 = 250;
/// how often to look whether the right account is back
const ACCOUNT_STEP_MS: u32 = 1000;
/// after Discord asked to slow down, the pause between requests grows up to this
const MAX_PAUSE_MS: u32 = 2000;
/// files come in pieces of this size: Sunbird hands over 64 MB at once at most
pub const PIECE: u64 = 16 * 1024 * 1024;
const NAME_TRIES: u32 = 3;
const SWITCH_BACK: &str = "Switch back to your other account to go on, this export is reading as that one.";

/// Knows when it's time for a pause
struct Pace {
    since: Cell<u64>,
    asked: Cell<u32>,
}

/// A search for a channel's active threads, as far as it got
#[derive(Default)]
struct Search {
    channel: String,
    /// where the next page starts
    offset: usize,
    threads: Vec<Channel>,
    joined: Vec<String>,
}

#[derive(Default)]
struct Known {
    users: HashMap<String, User>,
    channels: HashMap<String, String>,
    roles: HashMap<String, String>,
    guilds: HashMap<String, String>,
    /// channel -> can the user read it, as Discord says
    readable: HashMap<String, bool>,
}

pub struct Discord<'a> {
    host: &'a dyn Host,
    shown: &'a Shown<'a>,
    pace: Pace,
    /// the account that started the export
    user: u64,
    /// the usual pause between requests, and what comes on top since Discord asked to slow down
    delay_ms: u32,
    extra_ms: Cell<u32>,
    known: RefCell<Known>,
    /// left behind by a try that failed: the next one asks for the same page, not for all of them again
    search: RefCell<Option<Search>>,
    /// are names of mentioned roles and channels wanted (only HTML shows them), and were any mentioned?
    wants_names: bool,
    saw_role: Cell<bool>,
    saw_channel: Cell<bool>,
}

impl<'a> Discord<'a> {
    pub fn new(host: &'a dyn Host, shown: &'a Shown<'a>, user: u64, delay_ms: u32, wants_names: bool) -> Self {
        Self {
            host,
            shown,
            pace: Pace { since: Cell::new(host.now()), asked: Cell::new(0) },
            user,
            delay_ms,
            extra_ms: Cell::new(0),
            known: RefCell::default(),
            search: RefCell::default(),
            wants_names,
            saw_role: Cell::new(false),
            saw_channel: Cell::new(false),
        }
    }

    /// Something was waited for, so others just had their turn
    fn rested(&self) {
        self.pace.since.set(self.host.now());
    }

    fn other_account(&self) -> bool {
        self.host.current_user().is_some_and(|user| user != self.user)
    }

    /// Requests go out as the account in front, so the export pauses while that's another one. False = cancelled.
    async fn right_account(&self) -> bool {
        let mut told = false;
        while self.other_account() {
            if !std::mem::replace(&mut told, true) {
                self.shown.say(SWITCH_BACK);
            }
            if self.shown.cancelled() {
                return false;
            }
            self.host.sleep(ACCOUNT_STEP_MS).await;
        }
        true
    }

    /// One request to Discord, as the right account
    async fn get(&self, path: &str) -> Result<String, SourceError> {
        loop {
            if self.extra_ms.get() > 0 {
                self.host.sleep(self.extra_ms.get()).await;
            }
            if !self.right_account().await {
                return Err(SourceError::Network("cancelled".into()));
            }
            let answer = self.host.get(path.to_string()).await;
            self.rested();
            if self.other_account() {
                continue; // switched meanwhile: nobody knows whose answer this is
            }
            let answer = match answer {
                Ok((status, body)) => read_answer(status, body),
                Err(NoAnswer::Unreachable) => Err(SourceError::Network("Discord can't be reached".into())),
                Err(NoAnswer::BadPath) => Err(SourceError::Unsupported("Sunbird refused the request".into())),
            };
            if matches!(answer, Err(SourceError::RateLimited { .. })) {
                self.slow_down();
            }
            return answer;
        }
    }

    /// Doubles the pause between requests for the rest of the export
    fn slow_down(&self) {
        let pause = (self.delay_ms + self.extra_ms.get()).max(1) * 2;
        self.extra_ms.set(pause.min(MAX_PAUSE_MS).saturating_sub(self.delay_ms));
    }

    /// Something that's nice to have: a few tries, then without it
    async fn try_get(&self, path: &str) -> Option<String> {
        for _ in 0..NAME_TRIES {
            match self.get(path).await {
                Ok(text) => return Some(text),
                Err(SourceError::RateLimited { retry_after_ms }) => self.wait_ms(retry_after_ms).await,
                Err(SourceError::Network(_)) => self.wait_ms(1000).await,
                Err(_) => return None,
            }
            if self.shown.cancelled() {
                return None;
            }
        }
        None
    }

    async fn wait_ms(&self, ms: u64) {
        let mut left = ms;
        while left > 0 && !self.shown.cancelled() {
            let step = left.min(WAIT_STEP_MS);
            self.host.sleep(step as u32).await;
            left -= step;
        }
        self.rested();
    }

    async fn name_at(&self, path: String) -> Result<Option<(String, String)>, SourceError> {
        let text = self.get(&path).await?;
        let named: Named = parse(&text)?;
        Ok(named.name.map(|name| (named.id, name)))
    }

    /// Learns a server's name
    pub fn load_guild_name<'b>(&'b self, id: &'b str) -> Later<'b, Result<(), SourceError>> {
        Box::pin(async move {
            let named = self.name_at(format!("/guilds/{id}")).await?;
            self.known.borrow_mut().guilds.extend(named);
            Ok(())
        })
    }

    /// Learns a channel's name
    pub fn load_channel_name<'b>(&'b self, id: &'b str) -> Later<'b, Result<(), SourceError>> {
        Box::pin(async move {
            let named = self.name_at(format!("/channels/{id}")).await?;
            self.known.borrow_mut().channels.extend(named);
            Ok(())
        })
    }

    async fn read_messages(&self, path: String) -> Result<Vec<Message>, SourceError> {
        let page = self.get(&path).await?;
        if self.wants_names {
            self.saw_role.set(self.saw_role.get() || page.contains("<@&"));
            self.saw_channel.set(self.saw_channel.get() || page.contains("<#"));
        }
        let mut messages = Vec::new();
        for raw in split_messages(&page)? {
            let message = Message::from_text(raw.get())
                .map_err(|e| SourceError::Unsupported(format!("Discord's messages don't look like expected ({e})")))?;
            messages.push(message);
            if let Some(pause) = self.breathe() {
                pause.await;
            }
        }
        let mut known = self.known.borrow_mut();
        for author in messages.iter().filter_map(|m| m.author.as_ref()) {
            if !known.users.contains_key(&author.id) {
                known.users.insert(author.id.clone(), author.clone());
            }
        }
        Ok(messages)
    }

    async fn list_channels(&self, guild_id: &str) -> Result<Vec<Channel>, SourceError> {
        let path = format!("/guilds/{guild_id}/channels");
        let text = match self.get(&format!("{path}?permissions=true")).await {
            // a Discord that doesn't know this wish: then every channel is just tried
            Err(SourceError::Http { status: 400, .. }) => self.get(&path).await?,
            answer => answer?,
        };
        let listed: Vec<ListedChannel> = parse(&text)?;
        let mut known = self.known.borrow_mut();
        for c in &listed {
            if let Some(name) = &c.channel.name {
                known.channels.insert(c.channel.id.clone(), name.clone());
            }
            if let Some(can) = c.can_read() {
                known.readable.insert(c.channel.id.clone(), can);
            }
        }
        Ok(listed.into_iter().map(|c| c.channel).collect())
    }

    async fn search_active(&self, channel_id: &str) -> Result<ActiveThreads, SourceError> {
        let begun = self.search.take().filter(|s| s.channel == channel_id);
        let mut search = begun.unwrap_or_else(|| Search { channel: channel_id.into(), ..Search::default() });
        let done = self.search_on(&mut search).await;
        if let Err(e) = done {
            self.search.replace(Some(search));
            return Err(e);
        }
        Ok((search.threads, search.joined))
    }

    /// The pages from where the search is up to the last one
    async fn search_on(&self, search: &mut Search) -> Result<(), SourceError> {
        while search.offset <= MAX_OFFSET {
            if search.offset > 0 {
                self.wait_ms(self.delay_ms.into()).await;
                if self.shown.cancelled() {
                    return Err(SourceError::Network("cancelled".into()));
                }
            }
            let text = self.get(&active_threads_path(&search.channel, search.offset)).await?;
            let page: ThreadList = parse(&text)?;
            search.joined.extend(page.joined());
            let more = page.has_more && !page.threads.is_empty();
            search.threads.extend(page.threads);
            if !more {
                break;
            }
            search.offset += SEARCH_PAGE;
        }
        Ok(())
    }

    async fn list_archived(&self, channel_id: &str, before: Option<&str>) -> Result<ThreadPage, SourceError> {
        let text = self.get(&archived_threads_path(channel_id, before)).await?;
        let page: ThreadList = parse(&text)?;
        Ok(ThreadPage { threads: page.threads, has_more: page.has_more })
    }

    async fn load_mentioned(&self, guild_id: Option<&str>) {
        let Some(guild_id) = guild_id else { return };
        if self.saw_role.get() {
            let text = self.try_get(&format!("/guilds/{guild_id}/roles")).await;
            let roles: Vec<Named> = text.as_deref().and_then(|t| parse(t).ok()).unwrap_or_default();
            let named = roles.into_iter().filter_map(|r| Some((r.id, r.name?)));
            self.known.borrow_mut().roles.extend(named);
        }
        // (a whole-server export has the list already)
        let has_list = !self.known.borrow().readable.is_empty();
        if self.saw_channel.get() && !has_list {
            let _ = self.list_channels(guild_id).await; // without it the ids are shown
        }
    }
}

impl Names for Discord<'_> {
    fn user(&self, id: &str) -> Option<User> {
        self.known.borrow().users.get(id).cloned()
    }
    fn channel_name(&self, id: &str) -> Option<String> {
        self.known.borrow().channels.get(id).cloned()
    }
    fn role_name(&self, _guild_id: &str, role_id: &str) -> Option<String> {
        self.known.borrow().roles.get(role_id).cloned()
    }
    fn guild_name(&self, id: &str) -> Option<String> {
        self.known.borrow().guilds.get(id).cloned()
    }
}

impl AsyncSource for Discord<'_> {
    fn messages<'a>(
        &'a self,
        channel_id: &'a str,
        before: Option<&'a str>,
        limit: usize,
    ) -> Later<'a, Result<Vec<Message>, SourceError>> {
        Box::pin(self.read_messages(messages_path(channel_id, before, limit)))
    }

    fn open_file<'a>(&'a self, url: &'a str) -> Later<'a, Result<Box<dyn Body + 'a>, SourceError>> {
        at_once(Ok(Box::new(Download { from: self, url, at: 0, total: None, done: false }) as Box<dyn Body>))
    }

    fn wait(&self, how_long: Duration) -> Later<'_, ()> {
        Box::pin(self.wait_ms(how_long.as_millis() as u64))
    }

    fn breathe(&self) -> Option<Later<'_, ()>> {
        self.pace.asked.set(self.pace.asked.get().wrapping_add(1));
        let look = self.pace.asked.get().is_multiple_of(LOOK_EVERY);
        if !look || self.host.now().saturating_sub(self.pace.since.get()) < SLICE_MS {
            return None;
        }
        Some(Box::pin(async {
            self.host.sleep(PAUSE_MS).await;
            self.rested();
        }))
    }

    fn memory_full(&self) -> bool {
        self.host.memory_full()
    }

    fn load_names<'a>(&'a self, guild_id: Option<&'a str>) -> Later<'a, ()> {
        Box::pin(self.load_mentioned(guild_id))
    }

    fn server_channels<'a>(&'a self, guild_id: &'a str) -> Later<'a, Result<Vec<Channel>, SourceError>> {
        Box::pin(self.list_channels(guild_id))
    }

    fn can_read(&self, channel: &Channel) -> Option<bool> {
        self.known.borrow().readable.get(&channel.id).copied()
    }

    /// The list for a whole server is refused to normal accounts
    fn lists_active_by_channel(&self) -> bool {
        true
    }

    fn active_threads<'a>(&'a self, _guild_id: &'a str) -> Later<'a, Result<ActiveThreads, SourceError>> {
        at_once(Err(SourceError::Unsupported("they are listed by channel here".into())))
    }

    fn active_threads_in<'a>(&'a self, channel_id: &'a str) -> Later<'a, Result<ActiveThreads, SourceError>> {
        Box::pin(self.search_active(channel_id))
    }

    fn archived_threads<'a>(
        &'a self,
        channel_id: &'a str,
        before: Option<&'a str>,
    ) -> Later<'a, Result<ThreadPage, SourceError>> {
        Box::pin(self.list_archived(channel_id, before))
    }

    fn thread<'a>(&'a self, id: &'a str) -> Later<'a, Result<Channel, SourceError>> {
        Box::pin(async move { parse(&self.get(&format!("/channels/{id}")).await?) })
    }
}

/// One file from Discord's file servers, in pieces
struct Download<'a> {
    from: &'a Discord<'a>,
    url: &'a str,
    at: u64,
    /// how long the whole file is, once the server said so
    total: Option<u64>,
    done: bool,
}

impl Download<'_> {
    /// Takes a piece in, if it's the one that was asked for
    fn check(&mut self, piece: Piece) -> Result<Option<Vec<u8>>, SourceError> {
        let len = piece.body.len() as u64;
        let broken = |what: &str| Err(SourceError::Network(what.to_string()));
        match piece.status {
            206 => {
                let Some((start, total)) = content_range(&piece.headers) else {
                    return broken("the server sent a piece without saying which one");
                };
                if start != self.at || (self.total.is_some() && total != self.total) {
                    return broken("the server sent another piece than asked");
                }
                let end = self.at + len;
                // every piece but the last one is full
                if len < PIECE && total.is_some_and(|total| end < total) {
                    return broken("the connection broke off");
                }
                self.done = total.map_or(len < PIECE, |total| end >= total);
                (self.total, self.at) = (total, end);
                Ok(Some(piece.body))
            }
            // no pieces here: that's the whole file
            200 if self.at == 0 => {
                let says = header(&piece.headers, "content-length").and_then(|n| n.parse::<u64>().ok());
                let packed = header(&piece.headers, "content-encoding").is_some();
                if says.is_some_and(|says| says != len) && !packed {
                    return broken("the connection broke off");
                }
                self.done = true;
                Ok(Some(piece.body))
            }
            // an empty file has no first byte
            416 if self.at == 0 => {
                self.done = true;
                Ok(None)
            }
            200 | 416 => broken("the server stopped handing out pieces"),
            429 => Err(SourceError::RateLimited { retry_after_ms: retry_after_ms(&piece.headers) }),
            403 => Err(SourceError::Forbidden),
            status => Err(SourceError::Http { status, message: String::new() }),
        }
    }
}

impl Body for Download<'_> {
    fn next(&mut self) -> Later<'_, Result<Option<Vec<u8>>, SourceError>> {
        Box::pin(async move {
            if self.done {
                return Ok(None);
            }
            let answer = self.from.host.fetch(self.url.to_string(), self.at, self.at + PIECE).await;
            self.from.rested();
            match answer {
                Ok(piece) => self.check(piece),
                Err(NoPiece::TooLarge) => Err(SourceError::Unsupported(
                    "too big: over 64 MB, and Discord's file server didn't hand it out in pieces".into(),
                )),
                Err(NoPiece::Refused) => Err(SourceError::Unsupported(
                    "Discord sent the download on to another server, and this plugin only asks Discord's own".into(),
                )),
                Err(NoPiece::Timeout) => Err(SourceError::Network("no answer for a while".into())),
                Err(NoPiece::Other(why)) => Err(SourceError::Network(why)),
            }
        })
    }

    fn resumes(&self) -> bool {
        true
    }
}
