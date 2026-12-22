// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! The JSON exports. Messages are written one after another as Discord sent them, looking exactly like
//! JavaScript's JSON.stringify(value, null, 2), numbers included.

use crate::context::{channel_title, message_url, ExportInfo, Group, Look, Summary};
use crate::engine::{AsyncSource, Sink};
use crate::model::{Channel, Message};
use crate::select::{in_posted_order, wanted_files, Links};
use crate::time::to_iso;
use serde::ser::Serialize;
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

const INDENT: &[u8] = b"  ";

fn new_line(out: Out, depth: usize) -> io::Result<()> {
    out.write_all(b"\n")?;
    (0..depth).try_for_each(|_| out.write_all(INDENT))
}

/// A big value on its way out, one entry at a time, so it never sits in memory as a whole and others get their turn
/// in between. Looks the same as [`write_pretty`] in one go.
struct Doc<'s, 'a> {
    out: &'s mut Sink<'a>,
    /// the lists and objects that are open: how each one ends, and whether it has something in it
    open: Vec<(&'static str, bool)>,
    /// one entry before it's moved to its depth
    entry: Vec<u8>,
}

impl<'s, 'a> Doc<'s, 'a> {
    fn new(out: &'s mut Sink<'a>) -> Self {
        Self { out, open: Vec::new(), entry: Vec::new() }
    }

    /// The place for one more entry of a list
    fn next(&mut self) -> io::Result<()> {
        if let Some((_, filled)) = self.open.last_mut() {
            if std::mem::replace(filled, true) {
                self.out.write_all(b",")?;
            }
            new_line(self.out, self.open.len())?;
        }
        Ok(())
    }

    fn key(&mut self, key: &str) -> io::Result<()> {
        self.next()?;
        write!(self.out, "\"{key}\": ")
    }

    fn begin_list(&mut self) -> io::Result<()> {
        self.open.push(("]", false));
        self.out.write_all(b"[")
    }

    fn begin_object(&mut self) -> io::Result<()> {
        self.open.push(("}", false));
        self.out.write_all(b"{")
    }

    fn end(&mut self) -> io::Result<()> {
        if let Some((close, filled)) = self.open.pop() {
            if filled {
                new_line(self.out, self.open.len())?;
            }
            self.out.write_all(close.as_bytes())?;
        }
        Ok(())
    }

    /// A small value. Line breaks inside texts are written as \n, so a real one only ever starts a new line.
    fn value(&mut self, value: &impl Serialize) -> io::Result<()> {
        self.entry.clear();
        write_pretty(&mut self.entry, value)?;
        for (i, line) in self.entry.split(|b| *b == b'\n').enumerate() {
            if i > 0 {
                new_line(self.out, self.open.len())?;
            }
            self.out.write_all(line)?;
        }
        Ok(())
    }

    fn field(&mut self, key: &str, value: &impl Serialize) -> io::Result<()> {
        self.key(key)?;
        self.value(value)
    }

    fn item(&mut self, value: &Value) -> io::Result<()> {
        self.next()?;
        self.value(value)
    }
}

/// Discord's own JSON of a message, plus where its files were saved and a link to it, when wanted
fn raw_message(m: &Message, guild_id: Option<&str>, info: &ExportInfo) -> Value {
    let mut raw: Value = m.raw.as_deref().and_then(|raw| serde_json::from_str(raw).ok()).unwrap_or(Value::Null);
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

fn when_and_who(doc: &mut Doc, info: &ExportInfo) -> io::Result<()> {
    doc.field("exportedAt", &to_iso(info.exported_at))?;
    let range = json!({ "after": info.range.after.map(to_iso), "before": info.range.before.map(to_iso) });
    doc.field("range", &range)?;
    let who = info.author.as_ref().map(|a| json!({ "id": a.key(), "username": a.name }));
    doc.field("onlyFrom", &who)
}

/// What a JSON export lists
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum List {
    Messages,
    Links,
    Files,
}

/// "messages": all of them as Discord sent them
async fn messages(
    doc: &mut Doc<'_, '_>,
    messages: &[&Message],
    guild_id: Option<&str>,
    info: &ExportInfo,
) -> io::Result<()> {
    doc.key("messages")?;
    doc.begin_list()?;
    for m in messages {
        doc.item(&raw_message(m, guild_id, info))?;
        doc.out.breathe().await?;
    }
    doc.end()
}

/// How many links there are, and the different ones
async fn different_links(doc: &mut Doc<'_, '_>, links: &Links<'_>) -> io::Result<()> {
    doc.field("linkCount", &links.total)?;
    doc.key("differentLinks")?;
    doc.begin_list()?;
    for url in &links.unique {
        doc.item(&Value::from(*url))?;
        doc.out.breathe().await?;
    }
    doc.end()
}

pub(crate) async fn chat(
    out: &mut Sink<'_>,
    source: &dyn AsyncSource,
    list: List,
    channel: &Channel,
    all: &[&Message],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    let guild_id = channel.guild_id.as_deref();
    let doc = &mut Doc::new(out);
    doc.begin_object()?;
    let title = channel_title(channel, look.names);
    doc.field("channel", &json!({ "id": channel.id, "name": title, "guild_id": guild_id, "type": channel.kind }))?;
    when_and_who(doc, info)?;
    match list {
        List::Messages => {
            doc.field("messageCount", &all.len())?;
            messages(doc, all, guild_id, info).await?;
        }
        List::Links => {
            doc.field("onlyLinks", &true)?;
            doc.field("messagesWithLinks", &all.len())?;
            different_links(doc, &Links::of(all, source).await).await?;
            doc.key("links")?;
            doc.begin_list()?;
            for m in all {
                links(m, guild_id, &channel.id, None).try_for_each(|entry| doc.item(&entry))?;
                doc.out.breathe().await?;
            }
            doc.end()?;
        }
        List::Files => {
            doc.field("onlyFiles", &true)?;
            doc.field("fileTypes", &info.file_types.as_ref().map(|t| &t.label))?;
            doc.field("messagesWithFiles", &all.len())?;
            doc.key("files")?;
            doc.begin_list()?;
            for m in all {
                files(m, info, guild_id, None).try_for_each(|entry| doc.item(&entry))?;
                doc.out.breathe().await?;
            }
            doc.end()?;
        }
    }
    doc.end()
}

pub(crate) async fn server(
    out: &mut Sink<'_>,
    source: &dyn AsyncSource,
    list: List,
    summary: &Summary,
    groups: &[Group<'_>],
    info: &ExportInfo,
) -> io::Result<()> {
    let guild_id = Some(summary.guild_id.as_str());
    let count: usize = groups.iter().map(|g| g.messages.len()).sum();
    let searched = summary.searched.len();
    let notes = summary.skipped_lines();
    let doc = &mut Doc::new(out);
    doc.begin_object()?;
    doc.field("guild", &json!({ "id": guild_id, "name": summary.guild_name }))?;
    doc.field("scope", &"all channels and threads you can read")?;
    when_and_who(doc, info)?;
    match list {
        List::Messages => {
            doc.field("channelsSearched", &searched)?;
            doc.field("messageCount", &count)?;
            doc.field("notes", &notes)?;
            doc.key("channels")?;
            doc.begin_list()?;
            for g in groups {
                doc.next()?;
                doc.begin_object()?;
                doc.field("id", &g.target.id)?;
                doc.field("name", &g.target.name)?;
                doc.field("type", &g.target.kind)?;
                doc.field("parent_id", &g.target.parent_id)?;
                doc.field("messageCount", &g.messages.len())?;
                messages(doc, &g.messages, guild_id, info).await?;
                doc.end()?;
            }
            doc.end()?;
        }
        List::Links => {
            let all = in_posted_order(groups, source).await;
            doc.field("onlyLinks", &true)?;
            doc.field("channelsSearched", &searched)?;
            doc.field("messagesWithLinks", &count)?;
            different_links(doc, &Links::of(&all, source).await).await?;
            doc.field("notes", &notes)?;
            doc.key("links")?;
            doc.begin_list()?;
            for g in groups {
                let (id, name) = (g.target.id.as_str(), Some(g.target.name.as_str()));
                for m in &g.messages {
                    links(m, guild_id, id, name).try_for_each(|entry| doc.item(&entry))?;
                    doc.out.breathe().await?;
                }
            }
            doc.end()?;
        }
        List::Files => {
            doc.field("onlyFiles", &true)?;
            doc.field("fileTypes", &info.file_types.as_ref().map(|t| &t.label))?;
            doc.field("channelsSearched", &searched)?;
            doc.field("messagesWithFiles", &count)?;
            doc.field("notes", &notes)?;
            doc.key("files")?;
            doc.begin_list()?;
            for g in groups {
                let name = Some(g.target.name.as_str());
                for m in &g.messages {
                    files(m, info, guild_id, name).try_for_each(|entry| doc.item(&entry))?;
                    doc.out.breathe().await?;
                }
            }
            doc.end()?;
        }
    }
    doc.end()
}
