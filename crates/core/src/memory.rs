// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! A made-up Discord in memory, for tests: servers, chats and files come from one JSON value.
//! It can also act up now and then (rate limits, server errors), which must never change an export.

use crate::model::{Channel, LastMessage, Message, User};
use crate::source::{Names, Source, SourceError, ThreadPage};
use crate::time::cmp_id;
use serde::Deserialize;
use serde_json::Value;
use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::io::Read;
use std::time::Duration;

const RATE_LIMIT_EVERY: usize = 5;
const SERVER_ERROR_EVERY: usize = 7;

#[derive(Clone, Debug, Default, Deserialize)]
struct Named {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct StoredFile {
    status: u16,
    body: String,
}

/// See tools/world.js for what the fields hold
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MemorySource {
    guild: Named,
    /// people the client knows (others only show up in messages)
    users: Vec<User>,
    roles: Vec<Named>,
    channels: Vec<Channel>,
    threads: Vec<Channel>,
    dms: Vec<Channel>,
    /// parent channel -> threads the client has loaded
    loaded: HashMap<String, Vec<String>>,
    active: Vec<String>,
    archived: HashMap<String, Vec<String>>,
    /// channels the client says you can't open
    unreadable: Vec<String>,
    /// channels that only turn out to be closed when read
    forbidden: Vec<String>,
    /// channel -> messages, oldest first
    messages: HashMap<String, Vec<Value>>,
    files: HashMap<String, StoredFile>,
    #[serde(skip)]
    acts_up: bool,
    #[serde(skip)]
    requests: Cell<usize>,
    #[serde(skip)]
    waited: Cell<Duration>,
}

impl MemorySource {
    pub fn from_json(world: &Value) -> Result<Self, serde_json::Error> {
        Self::deserialize(world)
    }

    /// From now on some requests fail at first
    pub fn act_up(&mut self) {
        self.acts_up = true;
    }

    /// How many pages of messages were asked for, failed tries included
    pub fn requests(&self) -> usize {
        self.requests.get()
    }

    /// How long the exporter would have waited
    pub fn waited(&self) -> Duration {
        self.waited.get()
    }

    /// Someone posts a message
    pub fn post(&mut self, raw: Value) {
        let text = |key: &str| raw.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let (id, channel_id) = (text("id"), text("channel_id"));
        let lists = [&mut self.channels, &mut self.threads, &mut self.dms];
        if let Some(c) = lists.into_iter().flatten().find(|c| c.id == channel_id) {
            c.last_message_id = LastMessage::Id(id);
        }
        self.messages.entry(channel_id).or_default().push(raw);
    }

    pub fn channel(&self, id: &str) -> Option<&Channel> {
        [&self.channels, &self.threads, &self.dms].into_iter().flatten().find(|c| c.id == id)
    }

    fn list(&self, ids: Option<&Vec<String>>) -> Vec<Channel> {
        ids.into_iter().flatten().filter_map(|id| self.channel(id)).cloned().collect()
    }
}

impl Names for MemorySource {
    fn user(&self, id: &str) -> Option<User> {
        self.users.iter().find(|u| u.id == id).cloned()
    }
    fn channel_name(&self, id: &str) -> Option<String> {
        self.channel(id)?.name.clone()
    }
    fn role_name(&self, _guild_id: &str, role_id: &str) -> Option<String> {
        self.roles.iter().find(|r| r.id == role_id).map(|r| r.name.clone())
    }
    fn guild_name(&self, id: &str) -> Option<String> {
        (self.guild.id == id).then(|| self.guild.name.clone())
    }
}

impl Source for MemorySource {
    fn messages(&self, channel_id: &str, before: Option<&str>, limit: usize) -> Result<Vec<Message>, SourceError> {
        if self.forbidden.iter().any(|id| id == channel_id) {
            return Err(SourceError::Forbidden);
        }
        let n = self.requests.get() + 1;
        self.requests.set(n);
        if self.acts_up && n.is_multiple_of(RATE_LIMIT_EVERY) {
            return Err(SourceError::RateLimited { retry_after_ms: 100 });
        }
        if self.acts_up && n.is_multiple_of(SERVER_ERROR_EVERY) {
            return Err(SourceError::Http { status: 502, message: "Bad Gateway".into() });
        }
        let is_wanted = |m: &&Value| {
            let id = m.get("id").and_then(Value::as_str).unwrap_or("");
            before.is_none_or(|b| cmp_id(id, b) == Ordering::Less)
        };
        let all = self.messages.get(channel_id).into_iter().flatten().rev();
        let page = all.filter(is_wanted).take(limit).cloned().map(Message::from_json);
        page.collect::<Result<_, _>>().map_err(|e| SourceError::Unsupported(e.to_string()))
    }

    fn open_file(&self, url: &str) -> Result<Box<dyn Read + '_>, SourceError> {
        match self.files.get(url) {
            Some(f) if f.status == 200 => Ok(Box::new(f.body.as_bytes())),
            other => {
                let status = other.map_or(404, |f| f.status);
                Err(SourceError::Http { status, message: String::new() })
            }
        }
    }

    fn wait(&self, how_long: Duration) {
        self.waited.set(self.waited.get() + how_long);
    }

    fn server_channels(&self, _guild_id: &str) -> Result<Vec<Channel>, SourceError> {
        Ok(self.channels.clone())
    }

    fn can_read(&self, channel: &Channel) -> Option<bool> {
        Some(!self.unreadable.contains(&channel.id))
    }

    fn known_threads(&self, channel_id: &str) -> Vec<Channel> {
        self.list(self.loaded.get(channel_id))
    }

    fn active_threads(&self, _guild_id: &str) -> Result<(Vec<Channel>, Vec<String>), SourceError> {
        Ok((self.list(Some(&self.active)), Vec::new()))
    }

    fn archived_threads(&self, channel_id: &str, _before: Option<&str>) -> Result<ThreadPage, SourceError> {
        Ok(ThreadPage { threads: self.list(self.archived.get(channel_id)), has_more: false })
    }

    fn thread(&self, id: &str) -> Result<Channel, SourceError> {
        let found = self.threads.iter().find(|t| t.id == id).cloned();
        found.ok_or(SourceError::Http { status: 404, message: "Unknown Channel".into() })
    }
}
