// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! The TXT exports: whole messages (same layout as DiscordKit / DiscordChatExporter), only links, only files.

use crate::context::{guild_label, hierarchical_name, message_url, ExportInfo, Group, Look, Summary};
use crate::engine::{AsyncSource, Sink};
use crate::model::{full_name, Channel, Embed, Message, Sticker, User};
use crate::select::{files_summary, in_posted_order, wanted_files, Links};
use crate::text::{count, filled, fmt_size, plural};
use crate::time::{dk_date, dk_date_of};
use std::io::{self, Write};

const RULE: &str = "==============================================================";
const BIG_RULE: &str = "##############################################################";
const STICKER_LOTTIE: i64 = 3;
const STICKER_GIF: i64 = 4;

type Out<'a> = &'a mut dyn Write;

// ---------- parts all TXT exports share ----------
/// What the export covers: chat, dates, people, then the lines special to its kind
fn header(out: Out, first: &[String], info: &ExportInfo, look: &Look, last: &[String]) -> io::Result<()> {
    writeln!(out, "{RULE}")?;
    for line in first {
        writeln!(out, "{line}")?;
    }
    if let Some(after) = info.range.after {
        writeln!(out, "After: {}", dk_date(look.clock, after))?;
    }
    if let Some(before) = info.range.before {
        writeln!(out, "Before: {}", dk_date(look.clock, before))?;
    }
    if let Some(author) = &info.author {
        writeln!(out, "Only messages from: {}", author.name)?;
    }
    for line in last {
        writeln!(out, "{line}")?;
    }
    write!(out, "{RULE}\n\n")
}

fn chat_lines(channel: &Channel, look: &Look) -> Vec<String> {
    vec![
        format!("Guild: {}", guild_label(channel, look.names)),
        format!("Channel: {}", hierarchical_name(channel, look.names)),
    ]
}

/// `found`: "in this export", "with links", "with files"
fn server_lines(summary: &Summary, groups: &[Group], found: &str) -> Vec<String> {
    let (searched, with) = (summary.searched.len(), groups.len());
    vec![
        format!("Guild: {}", summary.guild_name),
        format!("Channels: all channels and threads you can read ({searched} searched, {with} {found})"),
    ]
}

/// The channels at the top of a whole-server TXT, so you know what to search for
fn channel_list(out: Out, groups: &[Group], counts: &[String]) -> io::Result<()> {
    writeln!(out, "Channels in this file (search for \"### #name\" to jump to one):")?;
    let lines: Vec<String> = groups.iter().zip(counts).map(|(g, n)| format!("  #{} ({n})", g.target.name)).collect();
    write!(out, "{}\n\n", lines.join("\n"))
}

/// A heading that's easy to spot while scrolling (search for "### #general")
fn channel_heading(out: Out, g: &Group, counts: &str) -> io::Result<()> {
    write!(
        out,
        "\n{BIG_RULE}\n{BIG_RULE}\n###\n### #{}\n### {counts}\n###\n{BIG_RULE}\n{BIG_RULE}\n\n",
        g.target.name
    )
}

/// The channels that had nothing, then what was skipped and why
fn left_out(summary: &Summary, groups: &[Group], nothing: &str, capped: &str) -> Vec<String> {
    let why = if summary.capped.is_some() { capped } else { nothing };
    let empty = summary.empty_names(groups).map(|names| format!("Also searched, {why}: {names}"));
    empty.into_iter().chain(summary.skipped_lines()).collect()
}

/// "[9/15/26, 10:28 AM] username", and the message's link when wanted
fn who_and_when(m: &Message, guild_id: Option<&str>, info: &ExportInfo, look: &Look, mark: &str) -> String {
    let link =
        if info.message_links { format!(" | {}", message_url(guild_id, &m.channel_id, &m.id)) } else { String::new() };
    format!("[{}] {}{mark}{link}", dk_date_of(look.clock, &m.timestamp), full_name(m.author.as_ref()))
}

// ---------- whole messages ----------
/// The text Discord shows for messages it wrote itself ("Joined the server."); None for normal ones
fn system_text(m: &Message) -> Option<String> {
    let content = m.content.as_deref().unwrap_or("");
    let people = || {
        let names: Vec<String> = m.mentions.iter().map(|u: &User| full_name(Some(u))).collect();
        if names.is_empty() {
            "someone".to_string()
        } else {
            names.join(", ")
        }
    };
    Some(match m.kind {
        1 => format!("Added {} to the group.", people()),
        2 if m.mentions.first().map(|u| u.id.as_str()) == m.author_id() => "Left the group.".to_string(),
        2 => format!("Removed {} from the group.", people()),
        3 => "Started a call.".to_string(),
        4 => format!("Changed the channel name: {content}"),
        5 => "Changed the channel icon.".to_string(),
        6 => "Pinned a message.".to_string(),
        7 => "Joined the server.".to_string(),
        8 => "Boosted the server.".to_string(),
        18 => format!("Started a thread: {content}"),
        _ => return None,
    })
}

fn sticker_url(s: &Sticker) -> String {
    let ext = match s.format_type {
        Some(STICKER_GIF) => "gif",
        Some(STICKER_LOTTIE) => "json",
        _ => "png",
    };
    format!("https://media.discordapp.net/stickers/{}.{ext}", s.id)
}

fn embed(out: Out, e: &Embed) -> io::Result<()> {
    writeln!(out, "{{Embed}}")?;
    let author = e.author.as_ref().and_then(|a| filled(&a.name));
    let fields = e.fields.iter().flat_map(|f| [filled(&f.name), filled(&f.value)]);
    let pictures = [&e.thumbnail, &e.image].map(|p| p.as_ref().map(|p| p.best_url()));
    let footer = e.footer.as_ref().and_then(|f| filled(&f.text));
    let top = [author, filled(&e.url), filled(&e.title), filled(&e.description)];
    for line in top.into_iter().chain(fields).chain(pictures).chain([footer]).flatten() {
        writeln!(out, "{line}")?;
    }
    writeln!(out)
}

fn message(out: Out, m: &Message, guild_id: Option<&str>, info: &ExportInfo, look: &Look) -> io::Result<()> {
    writeln!(out, "{}", who_and_when(m, guild_id, info, look, if m.pinned { " (pinned)" } else { "" }))?;
    let forwarded = m.forwarded().and_then(|f| filled(&f.content));
    let content = system_text(m).unwrap_or_else(|| filled(&m.content).or(forwarded).unwrap_or("").to_string());
    write!(out, "{content}\n\n")?;

    if !m.files().is_empty() {
        writeln!(out, "{{Attachments}}")?;
        for a in m.files() {
            writeln!(out, "{}", a.url.as_deref().unwrap_or(""))?;
            // the link above stops working after about a day; this is the copy in the files zip
            if let Some(saved) = info.saved_name(&a.id) {
                writeln!(out, "  saved as: {saved}")?;
            }
        }
        writeln!(out)?;
    }
    for e in &m.embeds {
        embed(out, e)?;
    }
    if !m.sticker_items.is_empty() {
        writeln!(out, "{{Stickers}}")?;
        for s in &m.sticker_items {
            writeln!(out, "{}", sticker_url(s))?;
        }
        writeln!(out)?;
    }
    if let Some(poll) = &m.poll {
        writeln!(out, "{{Poll}}\n{}", poll.question().unwrap_or(""))?;
        for (text, votes) in poll.counted() {
            writeln!(out, "- {text} ({votes})")?;
        }
        writeln!(out)?;
    }
    if !m.reactions.is_empty() {
        let one = |r: &crate::model::Reaction| {
            // a deleted server emoji has no name; the original then writes the word "null", and so does this
            let name = r.emoji.name.as_deref().unwrap_or("null");
            if r.count > 1 {
                format!("{name} ({})", r.count)
            } else {
                name.to_string()
            }
        };
        writeln!(out, "{{Reactions}}\n{}", m.reactions.iter().map(one).collect::<Vec<_>>().join(" "))?;
    }
    writeln!(out)
}

pub(crate) async fn chat(
    out: &mut Sink<'_>,
    channel: &Channel,
    messages: &[&Message],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    let mut lines = chat_lines(channel, look);
    lines.extend(filled(&channel.topic).map(|t| format!("Topic: {t}")));
    header(out, &lines, info, look, &[])?;
    for m in messages {
        message(out, m, channel.guild_id.as_deref(), info, look)?;
        out.breathe().await?;
    }
    write!(out, "{RULE}\nExported {} message(s)\n{RULE}\n", messages.len())
}

pub(crate) async fn server(
    out: &mut Sink<'_>,
    summary: &Summary,
    groups: &[Group<'_>],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    header(out, &server_lines(summary, groups, "in this export"), info, look, &[])?;
    let counts: Vec<String> = groups.iter().map(|g| format!("{} message(s)", g.messages.len())).collect();
    channel_list(out, groups, &counts)?;
    for (g, counts) in groups.iter().zip(&counts) {
        channel_heading(out, g, counts)?;
        for m in &g.messages {
            message(out, m, Some(&summary.guild_id), info, look)?;
            out.breathe().await?;
        }
    }
    writeln!(out, "{RULE}")?;
    for line in left_out(summary, groups, "nothing found", "nothing among the newest messages") {
        writeln!(out, "{line}")?;
    }
    let total: usize = groups.iter().map(|g| g.messages.len()).sum();
    write!(out, "Exported {total} message(s) from {} channel(s)\n{RULE}\n", groups.len())
}

// ---------- only links ----------
fn links_note(info: &ExportInfo) -> [String; 1] {
    let files = if info.saved_as.is_some() {
        "(the files people sent are in the zip next to this)"
    } else {
        "(uploaded files aren't included)"
    };
    [format!("Only links: the links people posted {files}")]
}

fn message_links(out: Out, m: &Message, guild_id: Option<&str>, info: &ExportInfo, look: &Look) -> io::Result<()> {
    write!(out, "{}\n{}\n\n", who_and_when(m, guild_id, info, look, ""), m.links.join("\n"))
}

/// The totals, then every different link once (easy to copy)
fn links_end(out: Out, links: &Links, extra: &[String]) -> io::Result<()> {
    writeln!(out, "{RULE}")?;
    for line in extra {
        writeln!(out, "{line}")?;
    }
    writeln!(out, "{}.", links.summary())?;
    let unique = &links.unique;
    write!(out, "Each different link once ({}):\n{}\n{RULE}\n", count(unique.len()), unique.join("\n"))
}

pub(crate) async fn chat_links(
    out: &mut Sink<'_>,
    source: &dyn AsyncSource,
    channel: &Channel,
    messages: &[&Message],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    header(out, &chat_lines(channel, look), info, look, &links_note(info))?;
    for m in messages {
        message_links(out, m, channel.guild_id.as_deref(), info, look)?;
        out.breathe().await?;
    }
    links_end(out, &Links::of(messages, source).await, &[])
}

pub(crate) async fn server_links(
    out: &mut Sink<'_>,
    source: &dyn AsyncSource,
    summary: &Summary,
    groups: &[Group<'_>],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    header(out, &server_lines(summary, groups, "with links"), info, look, &links_note(info))?;
    let mut counts = Vec::new();
    for g in groups {
        counts.push(Links::of(&g.messages, source).await.in_messages());
    }
    channel_list(out, groups, &counts)?;
    for (g, counts) in groups.iter().zip(&counts) {
        channel_heading(out, g, counts)?;
        for m in &g.messages {
            message_links(out, m, Some(&summary.guild_id), info, look)?;
            out.breathe().await?;
        }
    }
    let all = in_posted_order(groups, source).await;
    let extra = left_out(summary, groups, "no links found", "no links among the newest messages");
    links_end(out, &Links::of(&all, source).await, &extra)
}

// ---------- only files ----------
fn files_note(info: &ExportInfo) -> Vec<String> {
    let where_they_are = if info.saved_as.is_some() {
        "(they're in the zip next to this)"
    } else {
        "(couldn't be downloaded here, these are their Discord links)"
    };
    let types = info.file_types.as_ref().map(|t| format!("File types: {}", t.label));
    types.into_iter().chain([format!("Only files: the files people sent {where_they_are}")]).collect()
}

fn message_files(out: Out, m: &Message, guild_id: Option<&str>, info: &ExportInfo, look: &Look) -> io::Result<()> {
    writeln!(out, "{}", who_and_when(m, guild_id, info, look, ""))?;
    for a in wanted_files(m, info.file_types.as_ref()) {
        writeln!(out, "{} ({})", a.filename.as_deref().unwrap_or("file"), fmt_size(a.size))?;
        match info.saved_name(&a.id) {
            Some(saved) => writeln!(out, "  saved as: {saved}")?,
            None => writeln!(out, "  {}", a.url.as_deref().unwrap_or(""))?,
        }
    }
    writeln!(out)
}

pub(crate) async fn chat_files(
    out: &mut Sink<'_>,
    source: &dyn AsyncSource,
    channel: &Channel,
    messages: &[&Message],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    header(out, &chat_lines(channel, look), info, look, &files_note(info))?;
    for m in messages {
        message_files(out, m, channel.guild_id.as_deref(), info, look)?;
        out.breathe().await?;
    }
    write!(out, "{RULE}\n{}\n{RULE}\n", files_summary(messages, info.file_types.as_ref(), source).await)
}

pub(crate) async fn server_files(
    out: &mut Sink<'_>,
    source: &dyn AsyncSource,
    summary: &Summary,
    groups: &[Group<'_>],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    let types = info.file_types.as_ref();
    header(out, &server_lines(summary, groups, "with files"), info, look, &files_note(info))?;
    let mut counts = Vec::new();
    for g in groups {
        counts.push(files_summary(&g.messages, types, source).await);
    }
    channel_list(out, groups, &counts)?;
    for (g, counts) in groups.iter().zip(&counts) {
        channel_heading(out, g, counts)?;
        for m in &g.messages {
            message_files(out, m, Some(&summary.guild_id), info, look)?;
            out.breathe().await?;
        }
    }
    writeln!(out, "{RULE}")?;
    for line in left_out(summary, groups, "no files found", "no files among the newest messages") {
        writeln!(out, "{line}")?;
    }
    let all: Vec<&Message> = groups.iter().flat_map(|g| g.messages.iter().copied()).collect();
    let files = files_summary(&all, types, source).await;
    write!(out, "{files} from {}\n{RULE}\n", plural(groups.len(), "channel"))
}
