// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Discord's messages, people and channels as plain data, read from the JSON its API sends.
//! Only what an export shows has a field; a JSON export writes the untouched original ([`Message::raw`]).

use crate::links::links_in_message;
use crate::text::filled;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// Message type of a normal reply
pub const REPLY: i64 = 19;

/// Discord sends null for some empty things; that counts as "nothing" instead of an error
fn or_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// A size that may be missing, null, or a number in quotes
fn loose_size<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().map(|f| f as u64)).unwrap_or(0),
        Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct User {
    pub id: String,
    pub username: Option<String>,
    pub global_name: Option<String>,
    pub discriminator: Option<String>,
    pub avatar: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub bot: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Attachment {
    #[serde(default, deserialize_with = "or_default")]
    pub id: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    #[serde(default, deserialize_with = "loose_size")]
    pub size: u64,
    pub url: Option<String>,
    pub proxy_url: Option<String>,
}

/// A picture or video in an embed
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Media {
    pub url: Option<String>,
    pub proxy_url: Option<String>,
}

impl Media {
    /// Discord's copy when there is one, else the original address
    pub fn best_url(&self) -> &str {
        self.proxy_url.as_deref().or(self.url.as_deref()).unwrap_or("")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct EmbedAuthor {
    pub name: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct EmbedFooter {
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct EmbedField {
    pub name: Option<String>,
    pub value: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Embed {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub url: Option<String>,
    pub color: Option<u32>,
    pub author: Option<EmbedAuthor>,
    pub footer: Option<EmbedFooter>,
    #[serde(default, deserialize_with = "or_default")]
    pub fields: Vec<EmbedField>,
    pub image: Option<Media>,
    pub thumbnail: Option<Media>,
    pub video: Option<Media>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Sticker {
    #[serde(default, deserialize_with = "or_default")]
    pub id: String,
    pub name: Option<String>,
    pub format_type: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Emoji {
    /// None for a normal emoji, whose name is the emoji itself
    pub id: Option<String>,
    /// None when a server's emoji was deleted
    pub name: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub animated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Reaction {
    #[serde(default, deserialize_with = "or_default")]
    pub emoji: Emoji,
    #[serde(default, deserialize_with = "or_default")]
    pub count: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct PollMedia {
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct PollAnswer {
    pub answer_id: Option<i64>,
    pub poll_media: Option<PollMedia>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct PollCount {
    pub id: Option<i64>,
    #[serde(default, deserialize_with = "or_default")]
    pub count: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct PollResults {
    #[serde(default, deserialize_with = "or_default")]
    pub answer_counts: Vec<PollCount>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Poll {
    pub question: Option<PollMedia>,
    #[serde(default, deserialize_with = "or_default")]
    pub answers: Vec<PollAnswer>,
    pub results: Option<PollResults>,
}

impl Poll {
    /// The answers with how many people picked each (Discord leaves out answers nobody picked)
    pub fn counted(&self) -> impl Iterator<Item = (&str, u64)> {
        self.answers.iter().map(|a| {
            let text = a.poll_media.as_ref().and_then(|m| m.text.as_deref()).unwrap_or("");
            let counts = self.results.iter().flat_map(|r| &r.answer_counts);
            (text, counts.into_iter().find(|c| c.id == a.answer_id).map_or(0, |c| c.count))
        })
    }

    pub fn question(&self) -> Option<&str> {
        self.question.as_ref()?.text.as_deref()
    }
}

/// The message a reply answers, as far as an export shows it
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Referenced {
    #[serde(default, deserialize_with = "or_default")]
    pub id: String,
    pub content: Option<String>,
    pub author: Option<User>,
    #[serde(default, deserialize_with = "or_default")]
    pub attachments: Vec<Attachment>,
}

/// What was forwarded
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Forwarded {
    pub content: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub mentions: Vec<User>,
    #[serde(default, deserialize_with = "or_default")]
    pub attachments: Vec<Attachment>,
    #[serde(default, deserialize_with = "or_default")]
    pub embeds: Vec<Embed>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Snapshot {
    pub message: Option<Forwarded>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Message {
    pub id: String,
    #[serde(default, deserialize_with = "or_default")]
    pub channel_id: String,
    #[serde(rename = "type", default, deserialize_with = "or_default")]
    pub kind: i64,
    pub content: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub timestamp: String,
    pub edited_timestamp: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub pinned: bool,
    pub author: Option<User>,
    #[serde(default, deserialize_with = "or_default")]
    pub mentions: Vec<User>,
    #[serde(default, deserialize_with = "or_default")]
    pub attachments: Vec<Attachment>,
    #[serde(default, deserialize_with = "or_default")]
    pub embeds: Vec<Embed>,
    #[serde(default, deserialize_with = "or_default")]
    pub sticker_items: Vec<Sticker>,
    #[serde(default, deserialize_with = "or_default")]
    pub reactions: Vec<Reaction>,
    pub poll: Option<Poll>,
    pub referenced_message: Option<Referenced>,
    #[serde(default, deserialize_with = "or_default")]
    pub message_snapshots: Vec<Snapshot>,
    /// every link in it, worked out once when the message is read
    #[serde(skip)]
    pub links: Vec<String>,
    /// the message's JSON as Discord sent it; only JSON exports keep it, it is most of the memory
    #[serde(skip)]
    pub raw: Option<Box<str>>,
}

/// The messages an export keeps. Each has a place of its own in memory: a growing list of whole messages needs room
/// for itself twice whenever it moves, and WebAssembly has 4 GB in all.
#[allow(clippy::vec_box)]
pub type Messages = Vec<Box<Message>>;

pub fn each(list: &[Box<Message>]) -> impl Iterator<Item = &Message> + Clone {
    list.iter().map(|m| &**m)
}

impl Message {
    fn read(raw: &Value) -> Result<Self, serde_json::Error> {
        let mut m = Self::deserialize(raw)?;
        m.links = links_in_message(m.content.as_deref(), &m.embeds, raw.get("components"), &m.message_snapshots);
        Ok(m)
    }

    pub fn from_json(raw: Value) -> Result<Self, serde_json::Error> {
        let mut m = Self::read(&raw)?;
        m.raw = Some(raw.to_string().into());
        Ok(m)
    }

    /// The same from Discord's text, without turning it into text once more
    pub fn from_text(raw: &str) -> Result<Self, serde_json::Error> {
        let mut m = Self::read(&serde_json::from_str(raw)?)?;
        m.raw = Some(raw.into());
        Ok(m)
    }

    /// The first thing that was forwarded, if anything was
    pub fn forwarded(&self) -> Option<&Forwarded> {
        self.message_snapshots.first()?.message.as_ref()
    }

    /// The files in a message (or, for a forwarded message, the files in what was forwarded)
    pub fn files(&self) -> &[Attachment] {
        if self.attachments.is_empty() {
            self.forwarded().map_or(&[], |f| &f.attachments)
        } else {
            &self.attachments
        }
    }

    pub fn author_id(&self) -> Option<&str> {
        self.author.as_ref().map(|a| a.id.as_str())
    }

    pub fn username(&self) -> Option<&str> {
        self.author.as_ref()?.username.as_deref()
    }
}

/// "Marigold", or the username when there's no display name
pub fn display_name(u: Option<&User>) -> &str {
    u.and_then(|u| filled(&u.global_name).or(filled(&u.username))).unwrap_or("Unknown")
}

/// username, or username#1234 for old-style and bot accounts
pub fn full_name(u: Option<&User>) -> String {
    let Some(u) = u else { return "Unknown".to_string() };
    let name = u.username.as_deref().unwrap_or("Unknown");
    match filled(&u.discriminator) {
        Some(d) if d != "0" => format!("{name}#{d}"),
        _ => name.to_string(),
    }
}

/// What is known about the newest message of a channel
#[derive(Clone, Debug, Default, PartialEq)]
pub enum LastMessage {
    #[default]
    Unknown,
    /// the channel never had a message
    Never,
    Id(String),
}

fn last_message<'de, D: Deserializer<'de>>(d: D) -> Result<LastMessage, D::Error> {
    Ok(Option::<String>::deserialize(d)?.map_or(LastMessage::Never, LastMessage::Id))
}

/// Someone in a DM: Discord's API sends the whole person, its app keeps just the id
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Recipient {
    Id(String),
    User(Box<User>),
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct ThreadMetadata {
    #[serde(default, deserialize_with = "or_default")]
    pub archived: bool,
    pub archive_timestamp: Option<String>,
}

/// A channel, thread, DM or group DM
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Channel {
    pub id: String,
    pub name: Option<String>,
    #[serde(rename = "type")]
    pub kind: i64,
    pub guild_id: Option<String>,
    pub parent_id: Option<String>,
    pub topic: Option<String>,
    pub position: Option<i64>,
    #[serde(default, deserialize_with = "last_message")]
    pub last_message_id: LastMessage,
    #[serde(default, deserialize_with = "or_default")]
    pub recipients: Vec<Recipient>,
    pub thread_metadata: Option<ThreadMetadata>,
}

impl Channel {
    pub fn from_json(raw: &Value) -> Result<Self, serde_json::Error> {
        Self::deserialize(raw)
    }
}
