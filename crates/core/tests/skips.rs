// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Does "since last export" ever skip a message? The same idea as tools/skip-tests.js, which runs the plugin's own
//! code: a made-up server that breaks at random. Exports get cancelled, channels fail or can't be opened, thread
//! lists don't load, threads get archived or deleted, people keep posting (also while an export runs), the
//! computer's clock is wrong. Whatever happens, after one more undisturbed export every message has to be in at
//! least one of the saved files, and the one after that must have nothing new.

use chat_exporter_core::export::{Exporter, Format, Settings};
use chat_exporter_core::marks::{ExportMark, Marks};
use chat_exporter_core::model::{Channel, LastMessage, Message, ThreadMetadata};
use chat_exporter_core::request::Request;
use chat_exporter_core::source::{Names, Progress, Source, SourceError, ThreadPage};
use chat_exporter_core::storage::MemoryStorage;
use chat_exporter_core::time::{cmp_id, parse_iso, to_iso, Clock};
use serde_json::{json, Value};
use std::cell::{RefCell, RefMut};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::time::Duration;

const EPOCH: i64 = 1_420_070_400_000;
/// 2026-03-01
const START: i64 = 1_772_323_200_000;
const DAY: i64 = 86_400_000;
const FOX: &str = "7";
const TIN: &str = "8";
const THREAD: i64 = 11;
/// one you're in: only listed while it's active
const PRIVATE: i64 = 12;
/// old threads on one page of their list; small, so going back through them is tested
const THREAD_PAGE: usize = 3;
const RUNS: u64 = 300;

#[derive(Clone, Default)]
struct Chat {
    id: String,
    kind: i64,
    name: String,
    parent: Option<usize>,
    messages: Vec<Value>,
    archived: Option<i64>,
    deleted: bool,
    /// can't be opened right now
    locked: bool,
    /// reading it fails with this status
    broken: u16,
    /// listing its old threads fails with this status
    unlisted: u16,
    /// listing its active threads fails with this status (only `by_channel`)
    unsearched: u16,
}

/// Something that happens while an export runs, at each request (counted from 1)
type During = Box<dyn FnMut(&mut State, usize)>;

/// What a download does
#[derive(Clone, Copy, Default, PartialEq)]
enum Files {
    #[default]
    Work,
    Fail(u16),
    Cancel,
}

/// The same small random numbers as in tools/skip-tests.js
#[derive(Default)]
struct Rnd(u64);

impl Rnd {
    fn new(seed: u64) -> Self {
        Self(seed * 7919 + 13)
    }
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0 * 48271 % 2_147_483_647;
        (self.0 % n as u64) as usize
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

#[derive(Default)]
struct State {
    now: i64,
    serial: u64,
    chats: Vec<Chat>,
    /// how far the computer's clock is ahead
    skew: i64,
    /// listing the server's active threads fails with this status
    active_fails: u16,
    /// the client asks for active threads channel by channel, and knows none by itself
    by_channel: bool,
    files: Files,
    calls: usize,
    cancelled: bool,
    during: Option<During>,
    notes: Vec<String>,
    rnd: Rnd,
    /// private threads an export knows
    known_private: HashSet<String>,
}

impl State {
    fn new_id(&mut self) -> String {
        self.now += 1000;
        self.serial += 1;
        ((((self.now - EPOCH) as u64) << 22) + self.serial % 4_000_000).to_string()
    }

    fn add(&mut self, kind: i64, parent: Option<usize>) -> usize {
        let id = self.new_id();
        let name = format!("c{}", self.chats.len());
        self.chats.push(Chat { id, kind, name, parent, ..Chat::default() });
        self.chats.len() - 1
    }

    fn say_with(&mut self, chat: usize, author: &str, extra: Value) {
        let id = self.new_id();
        let username = if author == FOX { "fox" } else { "tin" };
        let mut m = json!({
            "id": id, "channel_id": self.chats[chat].id, "type": 0, "content": format!("m{id}"),
            "timestamp": to_iso(self.now), "author": { "id": author, "username": username }
        });
        m.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        self.chats[chat].messages.push(m);
        self.chats[chat].archived = None;
    }

    fn say(&mut self, chat: usize, author: &str) {
        self.say_with(chat, author, json!({}));
    }

    fn archive(&mut self, chat: usize) {
        self.now += 1000;
        self.chats[chat].archived = Some(self.now);
    }

    /// A private thread that was archived before any export saw it is left out, that's how it's described
    fn can_archive(&self, chat: usize) -> bool {
        let c = &self.chats[chat];
        c.kind == THREAD || (c.kind == PRIVATE && self.known_private.contains(&c.id))
    }

    fn existing(&self) -> Vec<usize> {
        (0..self.chats.len()).filter(|i| !self.chats[*i].deleted).collect()
    }

    fn channels(&self) -> Vec<usize> {
        (0..self.chats.len()).filter(|i| self.chats[*i].kind < THREAD).collect()
    }

    /// Nothing goes wrong from here on
    fn calm(&mut self) {
        self.active_fails = 0;
        for c in &mut self.chats {
            (c.broken, c.unlisted, c.unsearched, c.locked) = (0, 0, 0, false);
        }
    }

    fn as_channel(&self, i: usize) -> Channel {
        let c = &self.chats[i];
        let last = c.messages.last().map(|m| m["id"].as_str().unwrap().to_string());
        Channel {
            id: c.id.clone(),
            name: Some(c.name.clone()),
            kind: c.kind,
            guild_id: Some("1".into()),
            parent_id: c.parent.map(|p| self.chats[p].id.clone()),
            position: Some(i as i64),
            last_message_id: last.map_or(LastMessage::Never, LastMessage::Id),
            thread_metadata: (c.kind >= THREAD).then(|| ThreadMetadata {
                archived: c.archived.is_some(),
                archive_timestamp: Some(to_iso(c.archived.unwrap_or(self.now))),
            }),
            ..Channel::default()
        }
    }

    fn listed(&self, wanted: impl Fn(&Chat) -> bool) -> Vec<Channel> {
        self.existing().into_iter().filter(|i| wanted(&self.chats[*i])).map(|i| self.as_channel(i)).collect()
    }
}

fn answer(status: u16) -> Result<(), SourceError> {
    match status {
        0 => Ok(()),
        403 => Err(SourceError::Forbidden),
        _ => Err(SourceError::Http { status, message: "broken".into() }),
    }
}

struct Server(RefCell<State>);

impl Server {
    /// One request to Discord
    fn call(&self) -> RefMut<'_, State> {
        let mut s = self.0.borrow_mut();
        s.calls += 1;
        if let Some(mut during) = s.during.take() {
            let n = s.calls;
            during(&mut s, n);
            s.during = Some(during);
        }
        s
    }
}

impl Names for Server {}

impl Source for Server {
    fn messages(&self, channel_id: &str, before: Option<&str>, limit: usize) -> Result<Vec<Message>, SourceError> {
        let s = self.call();
        let c = s.chats.iter().find(|c| c.id == channel_id && !c.deleted);
        let c = c.ok_or(SourceError::Http { status: 404, message: "Unknown Channel".into() })?;
        answer(c.broken)?;
        let older = |m: &&Value| before.is_none_or(|b| cmp_id(m["id"].as_str().unwrap(), b) == Ordering::Less);
        let page = c.messages.iter().rev().filter(older).take(limit);
        Ok(page.map(|m| Message::from_json(m.clone()).unwrap()).collect())
    }

    fn open_file(&self, _url: &str) -> Result<Box<dyn Read + '_>, SourceError> {
        let mut s = self.0.borrow_mut();
        match s.files {
            Files::Work => {}
            Files::Fail(status) => answer(status)?,
            Files::Cancel => s.cancelled = true,
        }
        Ok(Box::new(&b"file"[..]))
    }

    fn wait(&self, _: Duration) {}

    fn server_channels(&self, _: &str) -> Result<Vec<Channel>, SourceError> {
        Ok(self.0.borrow().listed(|c| c.kind < THREAD))
    }

    fn can_read(&self, channel: &Channel) -> Option<bool> {
        Some(!self.0.borrow().chats.iter().any(|c| c.id == channel.id && c.locked))
    }

    fn known_threads(&self, channel_id: &str) -> Vec<Channel> {
        if self.0.borrow().by_channel {
            return Vec::new();
        }
        let mut found = self.0.borrow().listed(|c| c.kind == PRIVATE && c.archived.is_none());
        found.retain(|t| t.parent_id.as_deref() == Some(channel_id));
        found
    }

    fn active_threads(&self, _: &str) -> Result<(Vec<Channel>, Vec<String>), SourceError> {
        let s = self.call();
        assert!(!s.by_channel);
        answer(s.active_fails)?;
        Ok((s.listed(|c| c.kind == THREAD && c.archived.is_none()), Vec::new()))
    }

    fn lists_active_by_channel(&self) -> bool {
        self.0.borrow().by_channel
    }

    fn active_threads_in(&self, channel_id: &str) -> Result<(Vec<Channel>, Vec<String>), SourceError> {
        let s = self.call();
        let parent = s.chats.iter().position(|c| c.id == channel_id).unwrap();
        answer(s.active_fails.max(s.chats[parent].unsearched))?;
        let found = s.listed(|c| c.kind >= THREAD && c.parent == Some(parent) && c.archived.is_none());
        let joined = found.iter().filter(|t| t.kind == PRIVATE).map(|t| t.id.clone()).collect();
        Ok((found, joined))
    }

    fn archived_threads(&self, channel_id: &str, before: Option<&str>) -> Result<ThreadPage, SourceError> {
        let s = self.call();
        let parent = s.chats.iter().position(|c| c.id == channel_id).unwrap();
        answer(s.chats[parent].unlisted)?;
        let before = before.and_then(parse_iso).unwrap_or(i64::MAX);
        let is_wanted =
            |c: &Chat| c.kind == THREAD && c.parent == Some(parent) && c.archived.is_some_and(|a| a < before);
        let mut threads = s.listed(is_wanted);
        // ISO dates sort like the moments they stand for
        threads
            .sort_by_key(|t| std::cmp::Reverse(t.thread_metadata.as_ref().and_then(|m| m.archive_timestamp.clone())));
        let has_more = threads.len() > THREAD_PAGE;
        threads.truncate(THREAD_PAGE);
        Ok(ThreadPage { threads, has_more })
    }

    fn thread(&self, id: &str) -> Result<Channel, SourceError> {
        let s = self.call();
        let found = s.chats.iter().position(|c| c.id == id && !c.deleted);
        let i = found.ok_or(SourceError::Http { status: 404, message: "Unknown Channel".into() })?;
        answer(s.chats[i].broken)?;
        Ok(s.as_channel(i))
    }
}

impl Progress for Server {
    fn note(&self, text: &str) {
        self.0.borrow_mut().notes.push(text.into());
    }
    fn cancelled(&self) -> bool {
        self.0.borrow().cancelled
    }
}

/// The computer's clock: wrong maybe, but it runs like time does
struct Now<'a>(&'a Server);

impl Clock for Now<'_> {
    fn now_ms(&self) -> i64 {
        let s = self.0 .0.borrow();
        s.now + s.skew
    }
    fn offset_seconds(&self, _: i64) -> i32 {
        0
    }
}

/// The server, and someone who exports it again and again
struct Trial {
    server: Server,
    marks: Marks,
    settings: Settings,
    /// message id -> how often it was in a saved file
    seen: HashMap<String, usize>,
}

struct Run {
    ids: Vec<String>,
    notes: String,
    calls: usize,
}

fn all() -> Request {
    Request { all_channels: true, ..Request::default() }
}

fn new_in_all() -> Request {
    Request { since_last: true, ..all() }
}

fn new_in_chat() -> Request {
    Request { since_last: true, ..Request::default() }
}

fn only_files() -> Request {
    Request { only_files: true, ..Request::default() }
}

fn cancel_at(at: usize) -> Option<During> {
    Some(Box::new(move |s, n| s.cancelled |= n == at))
}

impl Trial {
    fn new() -> Self {
        let state = State { now: START, ..State::default() };
        let settings = Settings { save_files: false, format: Format::Json, ..Settings::default() };
        Self { server: Server(RefCell::new(state)), marks: Marks::default(), settings, seen: HashMap::new() }
    }

    fn s(&mut self) -> &mut State {
        self.server.0.get_mut()
    }

    fn channel(&mut self) -> usize {
        self.s().add(0, None)
    }

    fn thread(&mut self, parent: usize, kind: i64) -> usize {
        self.s().add(kind, Some(parent))
    }

    /// n messages in each of these
    fn say(&mut self, chats: &[usize], n: usize) {
        for chat in chats {
            (0..n).for_each(|_| self.s().say(*chat, FOX));
        }
    }

    fn say_file(&mut self, chat: usize, name: &str) {
        let url = "https://cdn.discordapp.com/attachments/1/2/f";
        let file = json!({ "id": "5", "filename": name, "size": 4, "url": url });
        self.s().say_with(chat, FOX, json!({ "attachments": [file] }));
    }

    fn run(&mut self, request: Request) -> Run {
        self.run_while(request, None)
    }

    fn run_while(&mut self, request: Request, during: Option<During>) -> Run {
        let s = self.s();
        s.now += 5000;
        (s.calls, s.cancelled, s.during) = (0, false, during);
        s.notes.clear();
        let channel = s.as_channel(0);
        let storage = MemoryStorage::default();
        let server = &self.server;
        let clock = Now(server);
        let exporter =
            Exporter { source: server, progress: server, storage: &storage, clock: &clock, settings: &self.settings };
        match request.resolve(&channel, &self.marks, &exporter) {
            Err(why) => server.note(&why),
            Ok(resolved) => {
                server.note(&resolved.started);
                if request.all_channels {
                    exporter.server("1", &resolved.options, &mut self.marks);
                } else {
                    exporter.chat(&channel, &resolved.options, &mut self.marks);
                }
            }
        }
        // saved and loaded in between, like a client does
        self.marks = serde_json::from_str(&serde_json::to_string(&self.marks).unwrap()).unwrap();

        let mut ids = Vec::new();
        for (_, data) in storage.files().iter().filter(|(name, _)| name.ends_with(".json")) {
            let export: Value = serde_json::from_slice(data).unwrap();
            let channels = export["channels"].as_array().into_iter().flatten().map(|c| &c["messages"]);
            for m in channels.chain([&export["messages"]]).filter_map(Value::as_array).flatten() {
                ids.push(m["id"].as_str().unwrap().to_string());
            }
        }
        for id in &ids {
            *self.seen.entry(id.clone()).or_default() += 1;
        }
        let s = self.s();
        s.during = None;
        Run { ids, notes: s.notes.join("\n"), calls: s.calls }
    }

    /// The only mark there is
    fn mark(&self) -> &ExportMark {
        assert_eq!(self.marks.0.len(), 1, "{:?}", self.marks);
        self.marks.0.values().next().unwrap()
    }

    fn missing(&self) -> usize {
        let s = self.server.0.borrow();
        let existing = s.chats.iter().filter(|c| !c.deleted).flat_map(|c| &c.messages);
        existing.filter(|m| !self.seen.contains_key(m["id"].as_str().unwrap())).count()
    }

    fn assert_all_once(&self) {
        assert_eq!(self.missing(), 0, "missing");
        assert_eq!(self.seen.values().filter(|n| **n > 1).count(), 0, "given twice");
    }
}

const DOES_NOT_COUNT: &str = "doesn't count as your last export";
const GOES_BACK: &str = "goes back for it";
const NOTHING_SKIPPED: &str = "so nothing gets skipped";

#[test]
fn a_cancelled_chat_does_not_count_and_the_next_one_has_the_rest() {
    let mut t = Trial::new();
    let c = t.channel();
    t.say(&[c], 330);
    let first = t.run_while(Request::default(), cancel_at(1));
    assert!(t.marks.0.is_empty() && first.notes.contains("needs a finished one to carry on from"), "{}", first.notes);

    t.run(Request::default());
    t.say(&[c], 330);
    let half = t.run_while(new_in_chat(), cancel_at(2));
    assert_eq!(half.ids.len(), 200, "what was read is saved");
    assert!(half.notes.contains(DOES_NOT_COUNT) && half.notes.contains(NOTHING_SKIPPED), "{}", half.notes);
    t.run(new_in_chat());
    assert_eq!(t.missing(), 0);
    assert!(t.run(new_in_chat()).ids.is_empty(), "then there's nothing new");
}

#[test]
fn a_cancel_after_the_last_page_still_counts() {
    let mut t = Trial::new();
    let c = t.channel();
    t.say(&[c], 250);
    assert_eq!(t.run_while(Request::default(), cancel_at(3)).ids.len(), 250);
    t.mark();
}

#[test]
fn the_note_after_a_cancelled_export_promises_only_what_is_true() {
    let mut t = Trial::new();
    let c = t.channel();
    t.say(&[c], 5);
    (0..250).for_each(|_| t.s().say(c, TIN));
    t.run(Request { users: vec![FOX.into()], ..Request::default() });
    let one = t.run_while(Request::default(), cancel_at(1)).notes;
    assert!(one.contains("which only had fox's messages") && !one.contains(NOTHING_SKIPPED), "{one}");
    t.run(Request { from: "today".into(), ..Request::default() });
    t.say(&[c], 250);
    let full = t.run_while(Request::default(), cancel_at(1)).notes;
    assert!(full.contains("run this export again") && !full.contains(NOTHING_SKIPPED), "{full}");
}

#[test]
fn a_channel_that_fails_is_caught_up_on_and_only_that_one() {
    let mut t = Trial::new();
    let (a, b) = (t.channel(), t.channel());
    t.say(&[a], 30);
    t.say(&[b], 230);
    t.run(all());
    t.say(&[a], 20);
    t.say(&[b], 150);
    t.s().chats[b].broken = 400;
    let r = t.run(new_in_all());
    let id = t.s().chats[b].id.clone();
    assert!(t.mark().behind.contains_key(&id) && r.notes.contains(GOES_BACK), "{}", r.notes);
    t.s().calm();
    t.say(&[a], 5);
    assert_eq!(t.run(new_in_all()).ids.len(), 155);
    t.assert_all_once();
    assert!(t.mark().behind.is_empty(), "then it's settled");
}

#[test]
fn a_channel_without_permission_is_tried_again_quietly() {
    let mut t = Trial::new();
    let (a, b) = (t.channel(), t.channel());
    t.say(&[a, b], 3);
    t.s().chats[b].broken = 403;
    let r = t.run(all());
    assert!(!r.notes.contains(GOES_BACK), "{}", r.notes);
    let id = t.s().chats[b].id.clone();
    assert_eq!(t.mark().behind[&id], "0");
}

#[test]
fn a_closed_channel_and_its_threads_come_once_it_is_open_again() {
    let mut t = Trial::new();
    let (a, b) = (t.channel(), t.channel());
    let thread = t.thread(b, THREAD);
    t.say(&[a, b, thread], 5);
    t.run(all());
    t.say(&[a, b, thread], 7);
    t.s().chats[b].locked = true;
    let r = t.run(new_in_all());
    assert!(!r.notes.contains(GOES_BACK) && r.calls <= 5, "{} requests, {}", r.calls, r.notes);
    t.s().archive(thread);
    t.say(&[a], 1);
    t.run(new_in_all());
    t.s().calm();
    t.say(&[a], 1);
    t.run(new_in_all());
    t.assert_all_once();
    t.say(&[a], 1);
    assert_eq!(t.run(new_in_all()).ids.len(), 1);
    assert!(t.mark().behind.is_empty() && t.mark().threads_behind.is_empty(), "{:?}", t.mark());
}

#[test]
fn threads_that_could_not_be_listed_come_later_and_the_others_not_twice() {
    // first the list of a channel's old threads, then the one of the server's active threads
    for active in [false, true] {
        let mut t = Trial::new();
        let a = t.channel();
        t.say(&[a], 1);
        t.run(all());
        let (seen, lost) = (t.thread(a, THREAD), t.thread(a, THREAD));
        t.say(&[seen, lost, a], 5);
        if active {
            t.s().active_fails = 400;
        } else {
            t.s().archive(lost);
            t.s().chats[a].unlisted = 400;
        }
        let r = t.run(new_in_all());
        assert!(!t.mark().threads_behind.is_empty() && r.notes.contains(GOES_BACK), "{}", r.notes);
        t.s().calm();
        t.s().archive(lost);
        t.say(&[a], 1);
        t.run(new_in_all());
        t.assert_all_once();
        assert!(t.mark().threads_behind.is_empty(), "{:?}", t.mark());
    }
}

#[test]
fn a_thread_is_not_forgotten_when_first_one_list_fails_and_then_the_other() {
    let mut t = Trial::new();
    let a = t.channel();
    t.say(&[a], 1);
    t.run(all());
    let thread = t.thread(a, THREAD);
    t.say(&[thread], 5);
    t.s().archive(thread);
    t.say(&[a], 1);
    t.s().chats[a].unlisted = 400;
    t.run(new_in_all());
    t.say(&[thread, a], 1);
    t.s().calm();
    t.s().active_fails = 400;
    t.run(new_in_all());
    t.s().calm();
    t.say(&[a], 1);
    t.run(new_in_all());
    t.assert_all_once();
}

#[test]
fn accounts_that_never_get_the_active_list_do_not_list_all_old_threads_each_time() {
    let mut t = Trial::new();
    let a = t.channel();
    t.say(&[a], 2);
    for _ in 0..60 {
        let old = t.thread(a, THREAD);
        t.say(&[old], 1);
        t.s().archive(old);
    }
    let active = t.thread(a, THREAD);
    t.say(&[active], 3);
    t.s().active_fails = 403;
    t.run(all());
    for _ in 0..3 {
        t.say(&[a], 1);
        let calls = t.run(new_in_all()).calls;
        assert!(calls <= 4, "{calls} requests");
    }
    t.s().archive(active);
    t.say(&[a], 1);
    t.run(new_in_all());
    t.assert_all_once();
}

#[test]
fn private_threads_are_caught_up_on_once_after_they_were_archived() {
    let mut t = Trial::new();
    let a = t.channel();
    let (failed, read) = (t.thread(a, PRIVATE), t.thread(a, PRIVATE));
    t.say(&[a, failed, read], 4);
    t.s().chats[failed].broken = 400;
    t.run(all());
    t.s().calm();
    t.say(&[read], 3);
    t.s().archive(failed);
    t.s().archive(read);
    t.say(&[a], 1);
    t.run(new_in_all());
    t.assert_all_once();
    t.say(&[a], 1);
    assert!(t.run(new_in_all()).calls <= 4 && t.mark().behind.is_empty(), "then they're left alone");
}

#[test]
fn a_thread_that_becomes_active_while_threads_are_listed_is_found() {
    let mut t = Trial::new();
    let a = t.channel();
    let thread = t.thread(a, THREAD);
    t.say(&[a, thread], 3);
    t.run(all());
    t.say(&[thread], 2);
    t.s().archive(thread);
    t.say(&[a], 1);
    let post = move |s: &mut State, n: usize| {
        if n == 2 {
            s.say(thread, FOX);
        }
    };
    t.run_while(new_in_all(), Some(Box::new(post)));
    t.say(&[a], 1);
    t.run(new_in_all());
    t.assert_all_once();
}

#[test]
fn one_channel_whose_active_threads_do_not_load_does_not_hold_up_the_others() {
    let mut t = Trial::new();
    t.s().by_channel = true;
    let (a, b) = (t.channel(), t.channel());
    let (in_a, in_b) = (t.thread(a, THREAD), t.thread(b, THREAD));
    t.say(&[a, b, in_a, in_b], 3);
    t.s().chats[b].unsearched = 403;
    let r = t.run(all());
    assert!(r.notes.contains("couldn't list the active threads of 1 channel (no permission)"), "{}", r.notes);
    let id = t.s().chats[b].id.clone();
    assert_eq!(t.mark().threads_behind.keys().collect::<Vec<_>>(), [&id]);
    t.say(&[a, b, in_a, in_b], 3);
    t.s().calm();
    t.run(new_in_all());
    t.assert_all_once();
    assert!(t.mark().threads_behind.is_empty(), "then it's settled");
}

#[test]
fn a_clock_that_runs_ahead_skips_nothing() {
    let mut t = Trial::new();
    let a = t.channel();
    t.say(&[a], 5);
    t.s().skew = 120_000;
    t.run(all());
    t.say(&[a], 20);
    t.s().now += DAY;
    t.say(&[a], 1);
    t.run(new_in_all());
    t.assert_all_once();
}

#[test]
fn nor_what_is_posted_while_the_export_runs() {
    for by_channel in [false, true] {
        let mut t = Trial::new();
        t.s().by_channel = by_channel;
        let (quiet, busy) = (t.channel(), t.channel());
        let thread = t.thread(busy, THREAD);
        t.say(&[quiet, busy, thread], 3);
        t.s().skew = 300_000;
        t.run(all());
        t.say(&[busy], 1);
        // the channels are listed, #quiet has nothing new and isn't read; then all get a message, and only that of the
        // other two is seen
        let post = move |s: &mut State, n: usize| {
            if n == 1 {
                [quiet, busy, thread].into_iter().for_each(|chat| s.say(chat, FOX));
            }
        };
        t.run_while(new_in_all(), Some(Box::new(post)));
        assert_eq!(t.missing(), 1, "#quiet's message comes next time");
        t.say(&[busy], 1);
        t.run(new_in_all());
        t.assert_all_once();
        assert!(t.run(new_in_all()).ids.is_empty());
    }
}

#[test]
fn a_files_only_export_counts_once_its_files_are_there() {
    let mut t = Trial::new();
    let c = t.channel();
    (0..4).for_each(|i| t.say_file(c, &format!("f{i}.png")));
    let cancelled = (Files::Cancel, "You stopped this one early");
    let failed = (Files::Fail(500), "Some files couldn't be downloaded");
    for (files, why) in [cancelled, failed] {
        t.s().files = files;
        let notes = t.run(only_files()).notes;
        assert!(t.marks.0.is_empty() && notes.contains(&format!("{why}, so it {DOES_NOT_COUNT}")), "{notes}");
    }
    // files that are gone from Discord don't hold it up
    t.s().files = Files::Fail(404);
    t.run(only_files());
    t.mark();
    // a normal export has all messages, with or without the files
    t.s().files = Files::Cancel;
    t.run(Request { files: Some(true), ..Request::default() });
    assert_eq!(t.marks.0.len(), 2);
    // links: the files only matter when they were asked for too
    t.s().say_with(c, FOX, json!({ "content": "https://example.com/x" }));
    t.run(Request { links: true, files: Some(true), ..Request::default() });
    assert_eq!(t.marks.0.len(), 2);
    t.run(Request { links: true, ..Request::default() });
    assert_eq!(t.marks.0.len(), 3);
}

#[test]
fn file_types_have_their_own_last_export() {
    let mut t = Trial::new();
    let c = t.channel();
    let images = |since_last| Request { file_types: "images".into(), since_last, ..only_files() };
    let every = |since_last| Request { since_last, ..only_files() };
    t.say_file(c, "a.pdf");
    t.say_file(c, "a.png");
    t.run(images(false));
    assert!(t.run(every(true)).notes.contains("which only had images files"));
    t.run(every(false));
    t.say_file(c, "b.pdf");
    t.say_file(c, "b.png");
    t.run(images(false));
    let notes = t.run(every(true)).notes;
    assert!(notes.contains("the list of 2 files"), "an export of some doesn't move the one of all: {notes}");
    t.say_file(c, "c.png");
    let notes = t.run(images(true)).notes;
    assert!(notes.contains("the list of 1 file "), "one of all counts for some: {notes}");
}

#[test]
fn with_max_messages_a_failed_channel_is_not_read_from_its_start() {
    let mut t = Trial::new();
    let (a, b) = (t.channel(), t.channel());
    t.settings.max_messages = Some(10);
    t.say(&[b], 500);
    (0..30).for_each(|_| t.say(&[a, b], 1));
    t.s().chats[b].broken = 400;
    t.run(all());
    t.s().calm();
    t.say(&[a], 1);
    assert_eq!(t.run(new_in_all()).ids.len(), 11);
}

#[test]
fn a_range_that_is_not_remembered_does_not_promise_to_go_back() {
    let mut t = Trial::new();
    let (a, b) = (t.channel(), t.channel());
    t.say(&[a, b], 5);
    t.s().now += 5 * DAY;
    t.say(&[a], 5);
    t.run(Request { from: "yesterday".into(), ..all() });
    t.s().chats[b].broken = 400;
    let notes = t.run(Request { to: "3d".into(), ..all() }).notes;
    assert!(notes.contains("Couldn't read") && !notes.contains(GOES_BACK), "{notes}");
}

#[test]
fn saved_marks_look_the_same_again_and_keep_fields_of_other_versions() {
    let saved = json!({
        "guild:1|everyone": {
            "upToId": "900", "channels": { "5": "950" }, "behind": { "6": "0" }, "threadsBehind": { "*": "800" },
            "privateThreads": ["7"], "at": 1, "file": "x.txt", "count": 3, "name": "fox",
            "fromTheFuture": { "a": [1.5, null] }
        },
        "5|everyone": { "upToId": "901", "at": 2, "count": 1 }
    });
    let mut marks: Marks = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(serde_json::to_value(&marks).unwrap(), saved);
    // the next export writes its own mark, but doesn't drop what it can't judge
    let next = ExportMark { up_to_id: "999".into(), channels: Some([].into()), ..ExportMark::default() };
    assert!(marks.remember("guild:1|everyone".into(), next));
    let mark = &marks.0["guild:1|everyone"];
    assert!(mark.behind.is_empty());
    assert_eq!(mark.other["fromTheFuture"], saved["guild:1|everyone"]["fromTheFuture"]);
}

// ---------- random histories ----------
/// What happens on a server in a few days
fn life(s: &mut State) {
    for _ in 0..3 + s.rnd.below(8) {
        s.now += s.rnd.below(DAY as usize) as i64;
        let existing = s.existing();
        let chat = existing[s.rnd.below(existing.len())];
        match s.rnd.below(10) {
            0 => {
                let channels = s.channels();
                let parent = channels[s.rnd.below(channels.len())];
                let kind = if s.rnd.one_in(5) { PRIVATE } else { THREAD };
                let thread = s.add(kind, Some(parent));
                s.say(thread, FOX);
            }
            1 if s.can_archive(chat) => s.archive(chat),
            2 if s.rnd.one_in(3) => {
                let channel = s.add(0, None);
                s.say(channel, FOX);
            }
            3 if s.chats[chat].kind >= THREAD && s.rnd.one_in(4) => s.chats[chat].deleted = true,
            _ => {
                let most = if s.rnd.one_in(6) { 160 } else { 12 };
                for _ in 0..1 + s.rnd.below(most) {
                    let author = if s.rnd.one_in(2) { FOX } else { TIN };
                    s.say(chat, author);
                }
            }
        }
    }
}

/// Breaks things at random for the next export
fn trouble(s: &mut State) {
    for i in s.existing() {
        let is_channel = s.chats[i].kind < THREAD;
        s.chats[i].broken = if s.rnd.one_in(5) { 400 } else { 0 };
        s.chats[i].unlisted = if is_channel && s.rnd.one_in(6) { 400 } else { 0 };
        s.chats[i].locked = is_channel && s.rnd.one_in(6);
        s.chats[i].unsearched = if s.by_channel && is_channel && s.rnd.one_in(6) { 400 } else { 0 };
    }
    s.active_fails = if s.rnd.one_in(6) { 400 } else { 0 };
}

/// People post while an export runs, also in threads that were archived
fn busy(s: &mut State) {
    let mut open = s.existing();
    open.retain(|i| s.chats[*i].kind != PRIVATE || s.chats[*i].archived.is_none());
    let chat = open[s.rnd.below(open.len())];
    if s.can_archive(chat) && s.chats[chat].archived.is_none() && s.rnd.one_in(3) {
        s.archive(chat);
    } else {
        s.say(chat, FOX);
    }
}

/// One random history: how many messages were never exported, how many came again at the end, and what happened
fn history(seed: u64, by_channel: bool) -> (usize, usize, String) {
    let mut t = Trial::new();
    t.s().by_channel = by_channel;
    t.s().rnd = Rnd::new(seed);
    // some computers have a wrong clock, some accounts never get the list of active threads
    let (wrong_clock, never_active) = (seed % 4 == 1, seed % 4 == 2 && !by_channel);
    if wrong_clock {
        let minutes = t.s().rnd.below(240) as i64 - 60;
        t.s().skew = minutes * 60_000;
    }
    for _ in 0..2 + t.s().rnd.below(3) {
        let kind = if t.s().rnd.one_in(4) { 5 } else { 0 };
        t.s().add(kind, None);
    }
    life(t.s());
    let mut log = String::new();
    for _ in 0..4 + t.s().rnd.below(6) {
        let since_last = !t.marks.0.is_empty() && !t.s().rnd.one_in(6);
        let calm = t.s().rnd.one_in(3);
        t.s().calm();
        if !calm {
            trouble(t.s());
        }
        if never_active {
            t.s().active_fails = 403;
        }
        let cancel = if !calm && t.s().rnd.one_in(3) { 1 + t.s().rnd.below(14) } else { 0 };
        let busy_at = if t.s().rnd.one_in(3) { 1 + t.s().rnd.below(12) } else { 0 };
        let during = move |s: &mut State, n: usize| {
            s.cancelled |= n == cancel;
            if busy_at > 0 && (busy_at..=busy_at + 2).contains(&n) {
                busy(s);
            }
        };
        let r = t.run_while(Request { since_last, ..all() }, Some(Box::new(during)));
        log += &format!("since {since_last}, calm {calm}, cancel {cancel}, busy {busy_at}: {}\n", r.ids.len());
        let mark = t.marks.0.values().next().cloned().unwrap_or_default();
        t.s().known_private = mark.private_threads.into_iter().chain(mark.behind.into_keys()).collect();
        life(t.s());
    }

    t.s().calm();
    t.say(&[0], 1);
    if never_active {
        // then a thread only comes once it's archived
        t.s().active_fails = 403;
        for i in t.s().existing() {
            if t.s().chats[i].kind == THREAD && t.s().chats[i].archived.is_none() {
                t.s().archive(i);
            }
        }
    }
    let since_last = !t.marks.0.is_empty();
    t.run(Request { since_last, ..all() });
    let missing = t.missing();
    (missing, t.run(new_in_all()).ids.len(), log)
}

#[test]
fn random_histories_never_skip_a_message() {
    random_histories(false);
}

#[test]
fn nor_when_active_threads_are_listed_channel_by_channel() {
    random_histories(true);
}

/// SKIP_RUNS=2000 for more of them
fn random_histories(by_channel: bool) {
    let runs = std::env::var("SKIP_RUNS").map_or(RUNS, |n| n.parse().expect("SKIP_RUNS is a number"));
    let (mut lost, mut again) = (Vec::new(), Vec::new());
    let mut first = String::new();
    for seed in 1..=runs {
        let (missing, more, log) = history(seed, by_channel);
        if missing > 0 {
            if lost.is_empty() {
                first = format!("history {seed}: {missing} messages missing\n{log}");
            }
            lost.push(seed);
        }
        if more > 0 {
            again.push(seed);
        }
    }
    println!("{runs} histories: {} lost messages, {} gave some again at the end", lost.len(), again.len());
    assert!(lost.is_empty(), "{} of {runs} histories lost messages, the first one:\n{first}", lost.len());
    assert!(again.is_empty(), "an undisturbed export didn't settle everything in {again:?}");
}
