// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! A made-up Discord: it answers the addresses the plugin asks, in the way Discord's (unofficially described) API
//! does. Every name, id and message in it is invented. Used by the tests here and by the test host.
#![allow(dead_code)] // each test program uses its own part of this

use serde_json::{Value, json};

/// "me" in the made-up Discord
pub const ME: u64 = 1_000_000_000_000_000_001;
pub const GUILD: &str = "1335187891814400001";
pub const GENERAL: &str = "1335187900203008009";
pub const NEWS: &str = "1335187900203008010";
pub const FORUM: &str = "1335187900203008013";
pub const CATEGORY: &str = "1335187896008704008";
/// a thread in #general
pub const THREAD: &str = "1539921936384000017";
/// a DM with FOX
pub const DM: &str = "1225384368537600022";
pub const GROUP: &str = "1236618392371200023";
pub const FOX: &str = "551312739532800002";
/// a channel with as many messages as wanted, made up while they are asked for
pub const ENDLESS: &str = "1335187900203009999";

const VIEW: u64 = 1 << 10;
const HISTORY: u64 = 1 << 16;
/// old threads that come at once; few, so that paging is tested
const THREADS_PER_PAGE: usize = 1;

pub type Answer = (u16, String);

/// Something that goes wrong: gets the number of the request (from 1) and its address
pub type Fault = Box<dyn FnMut(usize, &str) -> Option<Answer> + Send>;

/// The same for the file servers
pub type FileFault = Box<dyn FnMut(usize, &str) -> Option<FilePiece> + Send>;

#[derive(Clone, Debug, Default)]
pub struct FilePiece {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Default)]
pub struct World {
    pub raw: Value,
    /// how many messages ENDLESS has
    pub endless: usize,
    /// makes each of them this many times longer
    pub endless_words: usize,
    pub asked: Vec<String>,
    pub fault: Option<Fault>,
    /// what the file servers were asked for: address and range
    pub fetched: Vec<(String, u64, u64)>,
    /// the file servers hand out pieces
    pub no_pieces: bool,
    pub file_fault: Option<FileFault>,
    /// how big "huge.bin" is
    pub huge: u64,
}

fn text<'v>(v: &'v Value, key: &str) -> &'v str {
    v[key].as_str().unwrap_or("")
}

fn list<'v>(v: &'v Value, key: &str) -> impl Iterator<Item = &'v Value> {
    v[key].as_array().into_iter().flatten()
}

fn ids(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str)
}

fn older(id: &str, than: &str) -> bool {
    (id.len(), id) < (than.len(), than)
}

fn refusal(status: u16, message: &str) -> Answer {
    (status, json!({ "message": message, "code": 0 }).to_string())
}

pub fn slow_down(seconds: f64) -> Answer {
    (429, json!({ "message": "You are being rate limited.", "retry_after": seconds, "global": false }).to_string())
}

/// "%3A" -> ":"
fn decoded(value: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = value.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex: String = bytes.by_ref().take(2).map(char::from).collect();
            out.push(u8::from_str_radix(&hex, 16).expect("a well encoded address"));
        } else {
            assert!(b != b'+' && b != b' ', "this would arrive as something else: {value}");
            out.push(b);
        }
    }
    String::from_utf8(out).unwrap()
}

/// The byte at this place of "huge.bin"
pub fn huge_byte(at: u64) -> u8 {
    (at * 31 + (at >> 13)) as u8
}

impl World {
    pub fn new(raw: Value) -> Self {
        Self { raw, ..Self::default() }
    }

    /// The server of the core's fixtures
    pub fn fixture() -> Self {
        let raw = include_str!("../../../../fixtures/world.json");
        Self::new(serde_json::from_str(raw).expect("a readable world.json"))
    }

    pub fn post(&mut self, message: Value) {
        let channel = text(&message, "channel_id").to_string();
        for kind in ["channels", "threads", "dms"] {
            for c in self.raw[kind].as_array_mut().into_iter().flatten() {
                if text(c, "id") == channel {
                    c["last_message_id"] = message["id"].clone();
                }
            }
        }
        let messages = self.raw["messages"].as_object_mut().expect("messages by channel");
        messages.entry(channel).or_insert_with(|| json!([])).as_array_mut().unwrap().push(message);
    }

    /// Everything the fixtures keep for later is posted now
    pub fn post_later(&mut self) {
        for m in self.raw["later"].as_array().cloned().unwrap_or_default() {
            self.post(m);
        }
    }

    fn person(&self, id: &str) -> Value {
        let authors = self.raw["messages"].as_object().into_iter().flat_map(|m| m.values());
        let authors = authors.filter_map(Value::as_array).flatten().map(|m| &m["author"]);
        let known = list(&self.raw, "users").chain(authors).find(|u| text(u, "id") == id);
        known.cloned().unwrap_or_else(|| json!({ "id": id, "username": format!("user{id}") }))
    }

    /// A channel as the API sends it: people whole, not just their ids
    fn as_sent(&self, channel: &Value) -> Value {
        let mut c = channel.clone();
        if let Some(people) = c["recipients"].as_array_mut() {
            for person in people {
                if let Some(id) = person.as_str() {
                    *person = self.person(id);
                }
            }
        }
        c
    }

    /// For the core's own source: people have names if they wrote something in this chat (None = anywhere), and the
    /// ones in DMs come with theirs
    pub fn as_the_plugin_knows_it(&self, chat: Option<&str>) -> Value {
        let mut raw = self.raw.clone();
        raw["dms"] = list(&self.raw, "dms").map(|c| self.as_sent(c)).collect();
        let closed: Vec<&str> = ids(&self.raw["forbidden"]).collect();
        let read = |id: &str| chat.map_or(!closed.contains(&id), |chat| chat == id);
        let messages = self.raw["messages"].as_object().unwrap();
        let mut people: Vec<&Value> = Vec::new();
        for author in messages.iter().filter(|(id, _)| read(id)).flat_map(|(_, m)| m.as_array().unwrap()) {
            if author["author"].is_object() && !people.iter().any(|p| p["id"] == author["author"]["id"]) {
                people.push(&author["author"]);
            }
        }
        raw["users"] = people.into_iter().cloned().collect();
        raw
    }

    fn channel(&self, id: &str) -> Option<Value> {
        if id == ENDLESS {
            return Some(json!({ "id": id, "type": 0, "name": "endless", "guild_id": GUILD, "parent_id": null }));
        }
        let all = ["channels", "threads", "dms"].into_iter().flat_map(|kind| list(&self.raw, kind));
        all.into_iter().find(|c| text(c, "id") == id).map(|c| self.as_sent(c))
    }

    fn threads(&self, wanted: impl Fn(&Value) -> bool) -> Vec<Value> {
        list(&self.raw, "threads").filter(|t| wanted(t)).cloned().collect()
    }

    fn messages(&self, channel: &str, before: Option<&str>, limit: usize) -> Vec<Value> {
        if channel == ENDLESS {
            let end = before.map_or(self.endless, |b| b.parse::<usize>().unwrap() - 1_335_187_900_203_010_000);
            return (end.saturating_sub(limit)..end)
                .rev()
                .map(|n| endless_message(n, self.endless_words.max(1)))
                .collect();
        }
        let all = list(&self.raw["messages"], channel).collect::<Vec<_>>().into_iter().rev();
        all.filter(|m| before.is_none_or(|b| older(text(m, "id"), b))).take(limit).cloned().collect()
    }

    pub fn answer(&mut self, path: &str) -> Answer {
        self.asked.push(path.to_string());
        let n = self.asked.len();
        if let Some(wrong) = self.fault.as_mut().and_then(|fault| fault(n, path)) {
            return wrong;
        }
        let (place, query) = path.split_once('?').unwrap_or((path, ""));
        let query = |key: &str| {
            let found = query.split('&').filter_map(|pair| pair.split_once('=')).find(|(k, _)| *k == key);
            found.map(|(_, value)| decoded(value))
        };
        let parts: Vec<&str> = place.trim_start_matches('/').split('/').collect();
        let good = |v: Value| (200, v.to_string());
        let unknown = || refusal(404, "Unknown Channel");
        match parts[..] {
            ["users", "@me", "channels"] => good(list(&self.raw, "dms").map(|c| self.as_sent(c)).collect()),
            ["guilds", id] if id == text(&self.raw["guild"], "id") => good(self.raw["guild"].clone()),
            ["guilds", _, "roles"] => good(self.raw["roles"].clone()),
            ["guilds", _, "channels"] => {
                let with = query("permissions").as_deref() == Some("true");
                let one = |c: &Value| {
                    let mut c = c.clone();
                    let closed = ids(&self.raw["unreadable"]).any(|id| id == text(&c, "id"));
                    if with {
                        c["permissions"] = if closed { VIEW } else { VIEW | HISTORY | 1 }.to_string().into();
                    }
                    c
                };
                good(list(&self.raw, "channels").map(one).collect())
            }
            ["channels", id] => self.channel(id).map_or_else(unknown, good),
            ["channels", id, "messages"] => {
                if ids(&self.raw["forbidden"]).chain(ids(&self.raw["unreadable"])).any(|closed| closed == id) {
                    return refusal(403, "Missing Access");
                }
                if self.channel(id).is_none() {
                    return unknown();
                }
                let limit = query("limit").map_or(50, |n| n.parse().unwrap());
                assert!(limit <= 100, "Discord refuses more than 100");
                good(self.messages(id, query("before").as_deref(), limit).into())
            }
            ["channels", id, "threads", "search"] => {
                assert_eq!(query("archived").as_deref(), Some("false"));
                let offset: usize = query("offset").unwrap().parse().unwrap();
                let active: Vec<&str> = ids(&self.raw["active"]).chain(ids(&self.raw["loaded"][id])).collect();
                let all = self.threads(|t| text(t, "parent_id") == id && active.contains(&text(t, "id")));
                let joined = |t: &&Value| ids(&self.raw["loaded"][id]).any(|j| j == text(t, "id"));
                let members: Vec<Value> =
                    all.iter().filter(joined).map(|t| json!({ "id": t["id"], "user_id": ME.to_string() })).collect();
                let page: Vec<&Value> = all.iter().skip(offset).take(25).collect();
                let has_more = offset + 25 < all.len();
                good(json!({ "threads": page, "members": members, "has_more": has_more, "total_results": all.len() }))
            }
            ["channels", id, "threads", "archived", "public"] => {
                let before = query("before");
                let archived = |t: &Value| text(&t["thread_metadata"], "archive_timestamp").to_string();
                let mut all = self.threads(|t| ids(&self.raw["archived"][id]).any(|a| a == text(t, "id")));
                all.retain(|t| before.as_ref().is_none_or(|b| archived(t) < *b));
                all.sort_by_key(|t| std::cmp::Reverse(archived(t)));
                let has_more = all.len() > THREADS_PER_PAGE;
                all.truncate(THREADS_PER_PAGE);
                good(json!({ "threads": all, "members": [], "has_more": has_more }))
            }
            _ => refusal(404, "404: Not Found"),
        }
    }

    /// The bytes from..to of a file
    pub fn file(&mut self, url: &str, from: u64, to: u64) -> FilePiece {
        self.fetched.push((url.to_string(), from, to));
        let n = self.fetched.len();
        if let Some(wrong) = self.file_fault.as_mut().and_then(|fault| fault(n, url)) {
            return wrong;
        }
        let huge = url.contains("huge.bin").then_some(self.huge);
        let known = &self.raw["files"][url];
        let status = if huge.is_some() { 200 } else { known["status"].as_u64().unwrap_or(404) as u16 };
        let small = text(known, "body").as_bytes();
        let len = huge.unwrap_or(small.len() as u64);
        let bytes = |from: u64, to: u64| -> Vec<u8> {
            if huge.is_some() {
                (from..to).map(huge_byte).collect()
            } else {
                small[from as usize..to as usize].to_vec()
            }
        };
        let header = |name: &str, value: String| (name.to_string(), value);
        if status != 200 {
            return FilePiece { status, ..FilePiece::default() };
        }
        if self.no_pieces {
            let headers = vec![header("Content-Length", len.to_string())];
            return FilePiece { status: 200, headers, body: bytes(0, len) };
        }
        if from >= len {
            return FilePiece {
                status: 416,
                headers: vec![header("Content-Range", format!("bytes */{len}"))],
                body: vec![],
            };
        }
        let to = to.min(len);
        let headers = vec![header("content-range", format!("bytes {from}-{}/{len}", to - 1))];
        FilePiece { status: 206, headers, body: bytes(from, to) }
    }

    /// This many active posts in the forum, without messages
    pub fn many_posts(&mut self, n: usize) {
        for i in 0..n {
            let id = (1_540_000_000_000_000_000 + i as u64).to_string();
            self.raw["active"].as_array_mut().unwrap().push(id.clone().into());
            self.raw["threads"].as_array_mut().unwrap().push(json!({
                "id": id, "type": 11, "name": format!("post {i}"), "guild_id": GUILD, "parent_id": FORUM,
                "last_message_id": null,
                "thread_metadata": { "archived": false, "archive_timestamp": "2026-09-01T00:00:00.000000+00:00" }
            }));
        }
    }

    /// One more message in #general, with a file of this many bytes
    pub fn post_huge(&mut self, bytes: u64) {
        self.huge = bytes;
        let url = "https://cdn.discordapp.com/attachments/1/2/huge.bin?ex=1";
        self.post(json!({
            "id": "1599999999999999999", "channel_id": GENERAL, "type": 0, "content": "a big one",
            "timestamp": "2026-11-30T10:00:00.000000+00:00", "author": self.person(FOX),
            "attachments": [{ "id": "77", "filename": "huge.bin", "size": bytes, "url": url }]
        }));
    }
}

/// Number n of ENDLESS, about as big as a real one when longer is 1
fn endless_message(n: usize, longer: usize) -> Value {
    let words = "paper lanterns hold their shape better when the glue is thin and the frame is dry ";
    json!({
        "id": (1_335_187_900_203_010_000 + n).to_string(), "channel_id": ENDLESS, "type": 0,
        "content": format!("message {n}: {} https://example.com/{}", words.repeat((1 + n % 3) * longer), n % 500),
        "timestamp": "2026-05-01T10:00:00.000000+00:00", "edited_timestamp": null, "tts": false, "pinned": false,
        "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [], "embeds": [], "components": [],
        "flags": 0,
        "author": {
            "id": (1000 + n % 7).to_string(), "username": format!("person{}", n % 7), "global_name": "Somebody",
            "avatar": "99887766554433221100ffeeddccbbaa", "discriminator": "0", "public_flags": 0, "flags": 0,
            "banner": null, "accent_color": null, "avatar_decoration_data": null, "collectibles": null, "clan": null
        }
    })
}
