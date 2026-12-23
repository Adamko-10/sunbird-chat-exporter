// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Whole messages as HTML: name, text, files, embeds, polls and reactions.

use crate::context::{message_url, ExportInfo, Look};
use crate::engine::Sink;
use crate::html::avatar_url;
use crate::markdown::render;
use crate::model::{display_name, Attachment, Embed, Media, Message, Poll, Reaction, Referenced, REPLY};
use crate::text::{cut_utf16, esc, filled, fmt_size};
use crate::time::{full_date_of, hour_minute, parse_iso};
use std::io::{self, Write};

/// messages of one person this close together share one name and picture, like in Discord
const GROUP_MS: i64 = 7 * 60 * 1000;
/// how much of the answered message a reply shows
const SNIPPET: usize = 120;
const NO_COLOR: &str = "#1e1f22";

type Out<'a> = &'a mut dyn Write;

/// What Discord's own messages say; None for normal ones
fn system_text(kind: i64) -> Option<&'static str> {
    Some(match kind {
        1 => "added someone to the group",
        2 => "removed someone from the group",
        3 => "started a call",
        4 => "changed the channel name",
        5 => "changed the channel icon",
        6 => "pinned a message",
        7 => "joined the server",
        8 => "boosted the server",
        18 => "started a thread",
        46 => "poll result",
        _ => return None,
    })
}

/// Does this message continue the one before it?
fn continues(prev: Option<&Message>, m: &Message) -> bool {
    let Some(prev) = prev else { return false };
    let close = match (parse_iso(&prev.timestamp), parse_iso(&m.timestamp)) {
        (Some(before), Some(now)) => now - before < GROUP_MS,
        _ => false,
    };
    close && prev.author_id() == m.author_id() && m.referenced_message.is_none() && m.kind != REPLY
}

fn reply(out: Out, r: &Referenced) -> io::Result<()> {
    let fallback = if r.attachments.is_empty() { "" } else { "[attachment]" };
    let snippet = esc(&cut_utf16(filled(&r.content).unwrap_or(fallback), SNIPPET));
    let name = esc(display_name(r.author.as_ref()));
    write!(out, "<div class=\"reply\"><a href=\"#m{}\"><b>@{name}</b></a> {snippet}</div>", r.id)
}

fn attachment(out: Out, a: &Attachment, info: &ExportInfo, look: &Look) -> io::Result<()> {
    let kind = a.content_type.as_deref().unwrap_or("");
    let url = esc(a.url.as_deref().unwrap_or(""));
    let name = esc(a.filename.as_deref().unwrap_or(""));
    if look.embed_images && kind.starts_with("image/") {
        let shown = esc(a.proxy_url.as_deref().or(a.url.as_deref()).unwrap_or(""));
        write!(out, "<div class=\"att\"><a href=\"{url}\" target=\"_blank\"><img loading=\"lazy\" src=\"{shown}\" alt=\"{name}\"></a></div>")?;
    } else if look.embed_images && kind.starts_with("video/") {
        write!(out, "<div class=\"att\"><video controls preload=\"none\" src=\"{url}\"></video></div>")?;
    } else {
        let size = fmt_size(a.size);
        write!(out, "<div class=\"file\">📎 <a href=\"{url}\" target=\"_blank\">{name}</a> <span class=\"time\">{size}</span></div>")?;
    }
    match info.saved_name(&a.id) {
        Some(saved) => write!(out, "<div class=\"saved\">saved as {}</div>", esc(saved)),
        None => Ok(()),
    }
}

/// Where to load an embed's picture or video from. None when pictures aren't wanted, and when only the original address
/// is known: that's somebody else's server, and it would learn who opens the page and when.
fn discords_copy<'m>(media: &'m Media, look: &Look) -> Option<&'m str> {
    filled(&media.proxy_url).filter(|_| look.embed_images)
}

/// For a picture or video that isn't shown
fn media_link(out: Out, e: &Embed, media: &Media) -> io::Result<()> {
    let url = esc(filled(&e.url).or(filled(&media.url)).unwrap_or(""));
    write!(out, "<div class=\"att\"><a href=\"{url}\" target=\"_blank\">{url}</a></div>")
}

fn embed(out: Out, e: &Embed, m: &Message, guild_id: Option<&str>, look: &Look) -> io::Result<()> {
    match (e.kind.as_deref(), &e.thumbnail, &e.video) {
        (Some("image"), Some(picture), _) => {
            return match discords_copy(picture, look) {
                Some(src) => write!(out, "<div class=\"att\"><img loading=\"lazy\" src=\"{}\"></div>", esc(src)),
                None => media_link(out, e, picture),
            };
        }
        (Some("gifv"), _, Some(video)) => {
            return match discords_copy(video, look) {
                Some(src) => {
                    write!(out, "<div class=\"att\"><video autoplay loop muted src=\"{}\"></video></div>", esc(src))
                }
                None => media_link(out, e, video),
            };
        }
        _ => {}
    }
    let color = e.color.map_or(NO_COLOR.to_string(), |c| format!("#{c:06x}"));
    write!(out, "<div class=\"embed\" style=\"border-left-color:{color}\">")?;
    if let Some(name) = e.author.as_ref().and_then(|a| filled(&a.name)) {
        write!(out, "<div class=\"ed\"><b>{}</b></div>", esc(name))?;
    }
    if let Some(title) = filled(&e.title) {
        match filled(&e.url) {
            Some(url) => {
                write!(out, "<div class=\"et\"><a href=\"{}\" target=\"_blank\">{}</a></div>", esc(url), esc(title))?
            }
            None => write!(out, "<div class=\"et\">{}</div>", esc(title))?,
        }
    }
    if let Some(text) = filled(&e.description) {
        write!(out, "<div class=\"ed\">{}</div>", render(text, &m.mentions, guild_id, look))?;
    }
    for f in &e.fields {
        let value = render(f.value.as_deref().unwrap_or(""), &m.mentions, guild_id, look);
        write!(out, "<div class=\"ef\"><b>{}</b>{value}</div>", esc(f.name.as_deref().unwrap_or("")))?;
    }
    if let Some(picture) = e.image.as_ref().or(e.thumbnail.as_ref()).filter(|_| look.embed_images) {
        match discords_copy(picture, look) {
            Some(src) => write!(out, "<img loading=\"lazy\" src=\"{}\">", esc(src))?,
            None => {
                let url = esc(picture.url.as_deref().unwrap_or(""));
                write!(out, "<div class=\"ed\"><a href=\"{url}\" target=\"_blank\">{url}</a></div>")?;
            }
        }
    }
    if let Some(text) = e.footer.as_ref().and_then(|f| filled(&f.text)) {
        write!(out, "<div class=\"sub\">{}</div>", esc(text))?;
    }
    write!(out, "</div>")
}

fn poll(out: Out, p: &Poll) -> io::Result<()> {
    write!(out, "<div class=\"embed\"><div class=\"et\">📊 {}</div>", esc(p.question().unwrap_or("Poll")))?;
    for (text, votes) in p.counted() {
        write!(out, "<div class=\"ed\">• {} — {votes}</div>", esc(text))?;
    }
    write!(out, "</div>")
}

fn reactions(out: Out, list: &[Reaction]) -> io::Result<()> {
    write!(out, "<div class=\"reacts\">")?;
    for r in list {
        let name = esc(r.emoji.name.as_deref().unwrap_or(""));
        let emoji = match filled(&r.emoji.id) {
            Some(id) => {
                let ext = if r.emoji.animated { "gif" } else { "png" };
                format!("<img src=\"https://cdn.discordapp.com/emojis/{id}.{ext}?size=32\" title=\":{name}:\">")
            }
            None => name,
        };
        write!(out, "<span class=\"react\">{emoji} {}</span>", r.count)?;
    }
    write!(out, "</div>")
}

fn message(
    out: Out,
    m: &Message,
    grouped: bool,
    guild_id: Option<&str>,
    info: &ExportInfo,
    look: &Look,
) -> io::Result<()> {
    let full = |iso: &str| esc(&full_date_of(look.clock, iso, look.system_locale));
    let jump = |class: &str, text: &str| {
        if !info.message_links {
            return String::new();
        }
        let url = esc(&message_url(guild_id, &m.channel_id, &m.id));
        format!("<a class=\"{class}\" href=\"{url}\">{text}</a>")
    };

    write!(out, "<div class=\"msg{}\" id=\"m{}\">", if grouped { "" } else { " first" }, m.id)?;
    if grouped {
        let at = parse_iso(&m.timestamp).map(|at| hour_minute(look.clock, at, look.system_locale));
        write!(out, "<div class=\"gut\">{}</div>", at.unwrap_or_default())?;
    } else {
        write!(out, "<img class=\"av\" loading=\"lazy\" src=\"{}\">", avatar_url(m.author.as_ref()))?;
    }
    write!(out, "<div class=\"body\">")?;
    match &m.referenced_message {
        Some(r) => reply(out, r)?,
        None if m.kind == REPLY => write!(out, "<div class=\"reply\">(original message was deleted)</div>")?,
        None => {}
    }
    if !grouped {
        let name = esc(display_name(m.author.as_ref()));
        let bot = if m.author.as_ref().is_some_and(|a| a.bot) { "<span class=\"bot\">BOT</span>" } else { "" };
        let (iso, when) = (esc(&m.timestamp), full(&m.timestamp));
        write!(out, "<div><span class=\"name\">{name}</span>{bot}<span class=\"time\" title=\"{iso}\">{when}</span>")?;
        write!(out, "{}</div>", jump("jump", "jump to message"))?;
    }

    write!(out, "<div class=\"content\">{}", render(m.content.as_deref().unwrap_or(""), &m.mentions, guild_id, look))?;
    if !m.message_snapshots.is_empty() {
        let (text, people) = match m.forwarded() {
            Some(f) => (f.content.as_deref().unwrap_or(""), f.mentions.as_slice()),
            None => ("", &[][..]),
        };
        let html = render(text, people, guild_id, look);
        write!(out, "<div class=\"quote\"><i>Forwarded:</i><br>{html}</div>")?;
    }
    if let Some(edited) = filled(&m.edited_timestamp) {
        write!(out, "<span class=\"edited\" title=\"{}\">(edited)</span>", full(edited))?;
    }
    if grouped {
        write!(out, "{}", jump("jump hov", "jump"))?;
    }
    write!(out, "</div>")?;

    for a in m.files() {
        attachment(out, a, info, look)?;
    }
    for s in &m.sticker_items {
        let title = esc(s.name.as_deref().unwrap_or(""));
        write!(out, "<div><img class=\"sticker\" loading=\"lazy\" title=\"{title}\" src=\"https://media.discordapp.net/stickers/{}.png?size=160\"></div>", s.id)?;
    }
    for e in &m.embeds {
        embed(out, e, m, guild_id, look)?;
    }
    if let Some(p) = &m.poll {
        poll(out, p)?;
    }
    if !m.reactions.is_empty() {
        reactions(out, &m.reactions)?;
    }
    write!(out, "</div></div>")
}

/// One channel's messages, oldest first
pub async fn all(
    out: &mut Sink<'_>,
    messages: &[&Message],
    guild_id: Option<&str>,
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    let mut prev = None;
    for m in messages {
        if let Some(text) = system_text(m.kind) {
            let name = esc(display_name(m.author.as_ref()));
            let when = esc(&full_date_of(look.clock, &m.timestamp, look.system_locale));
            write!(out, "<div class=\"sys\" id=\"m{}\"><b>{name}</b> {text} · {when}</div>", m.id)?;
            prev = None;
        } else {
            message(out, m, continues(prev, m), guild_id, info, look)?;
            prev = Some(*m);
        }
        out.breathe().await?;
    }
    Ok(())
}
