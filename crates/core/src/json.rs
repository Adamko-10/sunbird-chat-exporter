// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! The JSON exports. Messages are written one after another as Discord sent them, looking exactly like
//! JavaScript's JSON.stringify(value, null, 2), numbers included.

use crate::context::{channel_title, message_url, ExportInfo, Group, Look, Summary};
use crate::model::{Channel, Message};
use crate::select::{in_posted_order, link_stats, wanted_files};
use crate::time::to_iso;
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::ser::{Formatter, PrettyFormatter};
use serde_json::{json, Value};
use std::io::{self, Write};

type Out<'a> = &'a mut dyn Write;

/// JavaScript keeps whole numbers exact only up to here
const MAX_SAFE_INTEGER: u64 = 1 << 53;

/// A number the way JavaScript writes it: 3.0 is "3", 1e21 is "1e+21"
pub fn js_number(n: f64) -> String {
    let size = n.abs();
    if n == 0.0 {
        "0".to_string()
    } else if size >= 1e21 {
        format!("{n:e}").replace('e', "e+")
    } else if size < 1e-6 {
        format!("{n:e}")
    } else {
        n.to_string()
    }
}

/// serde_json's pretty printer with JavaScript's numbers
struct JsFormatter(PrettyFormatter<'static>);

impl Formatter for JsFormatter {
    fn write_f64<W: ?Sized + Write>(&mut self, w: &mut W, n: f64) -> io::Result<()> {
        w.write_all(js_number(n).as_bytes())
    }
    fn write_u64<W: ?Sized + Write>(&mut self, w: &mut W, n: u64) -> io::Result<()> {
        if n > MAX_SAFE_INTEGER {
            return self.write_f64(w, n as f64);
        }
        write!(w, "{n}")
    }
    fn write_i64<W: ?Sized + Write>(&mut self, w: &mut W, n: i64) -> io::Result<()> {
        if n.unsigned_abs() > MAX_SAFE_INTEGER {
            return self.write_f64(w, n as f64);
        }
        write!(w, "{n}")
    }
    // the rest is the pretty printer's own work
    fn begin_array<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.begin_array(w)
    }
    fn end_array<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_array(w)
    }
    fn begin_array_value<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        self.0.begin_array_value(w, first)
    }
    fn end_array_value<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_array_value(w)
    }
    fn begin_object<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.begin_object(w)
    }
    fn end_object<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_object(w)
    }
    fn begin_object_key<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        self.0.begin_object_key(w, first)
    }
    fn begin_object_value<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.begin_object_value(w)
    }
    fn end_object_value<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_object_value(w)
    }
}

/// Any value as JavaScript's JSON.stringify(value, null, 2) writes it
pub fn write_pretty(out: Out, value: &impl Serialize) -> io::Result<()> {
    let mut ser = serde_json::Serializer::with_formatter(out, JsFormatter(PrettyFormatter::new()));
    value.serialize(&mut ser).map_err(io::Error::from)
}

/// A list that's made one entry at a time while it's written, so it never sits in memory as a whole
struct Each<F>(F);

impl<F, I> Serialize for Each<F>
where
    F: Fn() -> I,
    I: Iterator<Item = Value>,
{
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq((self.0)())
    }
}

/// Discord's own JSON of a message, plus where its files were saved and a link to it, when wanted
fn raw_message(m: &Message, guild_id: Option<&str>, info: &ExportInfo) -> Value {
    let mut raw = m.raw.clone().unwrap_or(Value::Null);
    if info.saved_as.is_some() {
        let own = if m.attachments.is_empty() { "/message_snapshots/0/message/attachments" } else { "/attachments" };
        for a in raw.pointer_mut(own).and_then(Value::as_array_mut).into_iter().flatten() {
            let saved = a.get("id").and_then(Value::as_str).and_then(|id| info.saved_name(id)).map(str::to_string);
            if let Some(a) = a.as_object_mut() {
                a.insert("saved_as".into(), json!(saved));
            }
        }
    }
    if let Some(raw) = raw.as_object_mut().filter(|_| info.message_links) {
        raw.insert("message_url".into(), message_url(guild_id, &m.channel_id, &m.id).into());
    }
    raw
}

fn author(m: &Message) -> Value {
    json!({ "id": m.author_id(), "username": m.username() })
}

/// One entry per link: what it is, who posted it, when and where. `channel` is its id and name, for whole servers.
fn links<'a>(
    m: &'a Message,
    guild_id: Option<&'a str>,
    channel_id: &'a str,
    channel: Option<&'a str>,
) -> impl Iterator<Item = Value> + 'a {
    m.links.iter().map(move |url| {
        let mut entry = json!({ "url": url });
        if let Some(name) = channel {
            entry["channelId"] = channel_id.into();
            entry["channel"] = name.into();
        }
        entry["author"] = author(m);
        entry["timestamp"] = m.timestamp.as_str().into();
        entry["messageId"] = m.id.as_str().into();
        entry["jumpUrl"] = message_url(guild_id, channel_id, &m.id).into();
        entry
    })
}

/// One entry per file: what it is, its name in the zip, who sent it, when and where
fn files<'a>(
    m: &'a Message,
    info: &'a ExportInfo,
    guild_id: Option<&'a str>,
    channel: Option<&'a str>,
) -> impl Iterator<Item = Value> + 'a {
    wanted_files(m, info.file_types.as_ref()).map(move |a| {
        let mut entry = json!({
            "filename": a.filename,
            "size": a.size,
            "contentType": a.content_type,
            "savedAs": info.saved_name(&a.id),
            "url": a.url,
        });
        if let Some(name) = channel {
            entry["channelId"] = m.channel_id.as_str().into();
            entry["channel"] = name.into();
        }
        entry["author"] = author(m);
        entry["timestamp"] = m.timestamp.as_str().into();
        entry["messageId"] = m.id.as_str().into();
        entry["jumpUrl"] = message_url(guild_id, &m.channel_id, &m.id).into();
        entry
    })
}

fn when_and_who<M: SerializeMap>(map: &mut M, info: &ExportInfo) -> Result<(), M::Error> {
    map.serialize_entry("exportedAt", &to_iso(info.exported_at))?;
    let range = json!({ "after": info.range.after.map(to_iso), "before": info.range.before.map(to_iso) });
    map.serialize_entry("range", &range)?;
    let who = info.author.as_ref().map(|a| json!({ "id": a.key(), "username": a.name }));
    map.serialize_entry("onlyFrom", &who)
}

/// What a JSON export lists
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum List {
    Messages,
    Links,
    Files,
}

struct Chat<'a> {
    list: List,
    channel: &'a Channel,
    messages: &'a [&'a Message],
    info: &'a ExportInfo,
    look: &'a Look<'a>,
}

impl Serialize for Chat<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let Self { channel, messages, info, .. } = *self;
        let guild_id = channel.guild_id.as_deref();
        let mut map = s.serialize_map(None)?;
        let title = channel_title(channel, self.look.names);
        let about = json!({ "id": channel.id, "name": title, "guild_id": guild_id, "type": channel.kind });
        map.serialize_entry("channel", &about)?;
        when_and_who(&mut map, info)?;
        match self.list {
            List::Messages => {
                map.serialize_entry("messageCount", &messages.len())?;
                map.serialize_entry("messages", &Each(|| messages.iter().map(|m| raw_message(m, guild_id, info))))?;
            }
            List::Links => {
                let (total, unique) = link_stats(messages);
                map.serialize_entry("onlyLinks", &true)?;
                map.serialize_entry("messagesWithLinks", &messages.len())?;
                map.serialize_entry("linkCount", &total)?;
                map.serialize_entry("differentLinks", &unique)?;
                map.serialize_entry(
                    "links",
                    &Each(|| messages.iter().flat_map(|m| links(m, guild_id, &channel.id, None))),
                )?;
            }
            List::Files => {
                map.serialize_entry("onlyFiles", &true)?;
                map.serialize_entry("fileTypes", &info.file_types.as_ref().map(|t| &t.label))?;
                map.serialize_entry("messagesWithFiles", &messages.len())?;
                map.serialize_entry("files", &Each(|| messages.iter().flat_map(|m| files(m, info, guild_id, None))))?;
            }
        }
        map.end()
    }
}

struct Server<'a> {
    list: List,
    summary: &'a Summary,
    groups: &'a [Group<'a>],
    info: &'a ExportInfo,
}

/// One channel of a whole-server export, with its messages
struct ServerChannel<'a> {
    group: &'a Group<'a>,
    guild_id: &'a str,
    info: &'a ExportInfo,
}

impl Serialize for ServerChannel<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let Self { group, guild_id, info } = *self;
        let mut map = s.serialize_map(None)?;
        map.serialize_entry("id", &group.target.id)?;
        map.serialize_entry("name", &group.target.name)?;
        map.serialize_entry("type", &group.target.kind)?;
        map.serialize_entry("parent_id", &group.target.parent_id)?;
        map.serialize_entry("messageCount", &group.messages.len())?;
        let messages = Each(|| group.messages.iter().map(|m| raw_message(m, Some(guild_id), info)));
        map.serialize_entry("messages", &messages)?;
        map.end()
    }
}

impl Serialize for Server<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let Self { summary, groups, info, .. } = *self;
        let guild_id = summary.guild_id.as_str();
        let count: usize = groups.iter().map(|g| g.messages.len()).sum();
        let searched = summary.searched.len();
        let notes = summary.skipped_lines();
        let mut map = s.serialize_map(None)?;
        map.serialize_entry("guild", &json!({ "id": guild_id, "name": summary.guild_name }))?;
        map.serialize_entry("scope", "all channels and threads you can read")?;
        when_and_who(&mut map, info)?;
        match self.list {
            List::Messages => {
                map.serialize_entry("channelsSearched", &searched)?;
                map.serialize_entry("messageCount", &count)?;
                map.serialize_entry("notes", &notes)?;
                let channels: Vec<_> = groups.iter().map(|group| ServerChannel { group, guild_id, info }).collect();
                map.serialize_entry("channels", &channels)?;
            }
            List::Links => {
                let all = in_posted_order(groups.iter().flat_map(|g| g.messages.iter().copied()));
                let (total, unique) = link_stats(&all);
                map.serialize_entry("onlyLinks", &true)?;
                map.serialize_entry("channelsSearched", &searched)?;
                map.serialize_entry("messagesWithLinks", &count)?;
                map.serialize_entry("linkCount", &total)?;
                map.serialize_entry("differentLinks", &unique)?;
                map.serialize_entry("notes", &notes)?;
                let of = |g: &'_ Group<'_>| -> Vec<Value> {
                    let (id, name) = (g.target.id.as_str(), Some(g.target.name.as_str()));
                    g.messages.iter().flat_map(|m| links(m, Some(guild_id), id, name)).collect()
                };
                map.serialize_entry("links", &Each(|| groups.iter().flat_map(of)))?;
            }
            List::Files => {
                map.serialize_entry("onlyFiles", &true)?;
                map.serialize_entry("fileTypes", &info.file_types.as_ref().map(|t| &t.label))?;
                map.serialize_entry("channelsSearched", &searched)?;
                map.serialize_entry("messagesWithFiles", &count)?;
                map.serialize_entry("notes", &notes)?;
                let of = |g: &'_ Group<'_>| -> Vec<Value> {
                    let name = Some(g.target.name.as_str());
                    g.messages.iter().flat_map(|m| files(m, info, Some(guild_id), name)).collect()
                };
                map.serialize_entry("files", &Each(|| groups.iter().flat_map(of)))?;
            }
        }
        map.end()
    }
}

pub fn chat(
    out: Out,
    list: List,
    channel: &Channel,
    messages: &[&Message],
    info: &ExportInfo,
    look: &Look,
) -> io::Result<()> {
    write_pretty(out, &Chat { list, channel, messages, info, look })
}

pub fn server(out: Out, list: List, summary: &Summary, groups: &[Group], info: &ExportInfo) -> io::Result<()> {
    write_pretty(out, &Server { list, summary, groups, info })
}
