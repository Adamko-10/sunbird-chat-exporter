// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! The HTML exports: whole messages (looks like Discord), only links, only files. The page's style and its little
//! script (filter box, channel picker) are in ../assets, unchanged from the original.

use crate::context::{channel_title, from_who, message_url, ExportInfo, Group, Look, Summary};
use crate::date_range::describe_range;
use crate::engine::{AsyncSource, Sink};
use crate::html_message;
use crate::model::{display_name, Channel, Message, User};
use crate::select::{files_summary, in_posted_order, wanted_files, Links};
use crate::text::{count, esc, fmt_size, plural};
use crate::time::{full_date, full_date_of};
use std::io::{self, Write};

const STYLE: &str = include_str!("../assets/page.css");
const SCRIPT: &str = include_str!("../assets/page.js");
const DEFAULT_AVATARS: u128 = 6;
/// files that are pictures even when Discord doesn't say so
const PICTURE_EXTENSIONS: [&str; 5] = [".png", ".jpg", ".jpeg", ".gif", ".webp"];

type Out<'a> = &'a mut dyn Write;

pub(crate) fn avatar_url(author: Option<&User>) -> String {
    let id = author.map_or("", |a| a.id.as_str());
    match author.and_then(|a| a.avatar.as_deref()).filter(|a| !a.is_empty()) {
        Some(avatar) => {
            let ext = if avatar.starts_with("a_") { "gif" } else { "png" };
            format!("https://cdn.discordapp.com/avatars/{id}/{avatar}.{ext}?size=64")
        }
        None => {
            let picture = id.parse::<u128>().map_or(0, |n| (n >> 22) % DEFAULT_AVATARS);
            format!("https://cdn.discordapp.com/embed/avatars/{picture}.png")
        }
    }
}

// ---------- the page around the messages ----------
fn start(out: Out, title: &str, subtitle: &str, picker: &str) -> io::Result<()> {
    let (title, subtitle) = (esc(title), esc(subtitle));
    write!(
        out,
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         <style>\n{STYLE}</style></head><body>\n\
         <header><h1>{title}</h1><div>{subtitle}</div>\n\
         <input id=\"search\" placeholder=\"Filter messages...\">{picker}</header><main id=\"log\">"
    )
}

fn end(out: Out) -> io::Result<()> {
    write!(out, "</main><script>\n{SCRIPT}</script></body></html>")
}

/// `what` was exported, for which dates, when, and from where
fn subtitle(what: &str, info: &ExportInfo, look: &Look, place: &str) -> String {
    let range = describe_range(&info.range, look.clock, look.discord_locale);
    let when = full_date(look.clock, info.exported_at, look.system_locale);
    format!("{what}{range} · exported {when} · {place}")
}

fn chat_place(channel: &Channel) -> String {
    format!("channel id {}", channel.id)
}

/// " from bob in 3 of 20 channels and threads"
fn where_found(summary: &Summary, groups: &[Group], info: &ExportInfo) -> String {
    let who = from_who(info.author.as_ref());
    format!("{who} in {} of {} channels and threads", groups.len(), summary.searched.len())
}

fn server_place(summary: &Summary) -> String {
    format!("server id {}", summary.guild_id)
}

/// Shows one channel at a time, or all of them
fn channel_picker(groups: &[Group], counts: &[String]) -> String {
    let mut html = format!(
        "<select id=\"chan-pick\" title=\"Show one channel\"><option value=\"\">All channels ({})</option>",
        groups.len()
    );
    for (g, counts) in groups.iter().zip(counts) {
        html += &format!("<option value=\"{}\">#{} ({})</option>", g.target.id, esc(&g.target.name), esc(counts));
    }
    html + "</select>"
}

/// The list of channels at the top; `more` comes after it
fn channel_list(
    out: Out,
    title: &str,
    groups: &[Group],
    counts: &[String],
    more: &str,
    summary: &Summary,
) -> io::Result<()> {
    let one = |(g, counts): (&Group, &String)| {
        let (id, name) = (&g.target.id, esc(&g.target.name));
        format!("<a href=\"#c{id}\">#{name}</a> <span class=\"time\">({})</span>", esc(counts))
    };
    let links = groups.iter().zip(counts).map(one).collect::<Vec<_>>().join(" · ");
    write!(out, "<section class=\"toc\" id=\"chan-list\"><b>{title}</b><br>{links}{more}")?;
    for line in summary.skipped_lines() {
        write!(out, "<div class=\"time\">{}</div>", esc(&line))?;
    }
    write!(out, "</section>")
}

/// Starts one channel's part of a whole-server page
fn section(out: Out, g: &Group, counts: &str) -> io::Result<()> {
    let (id, name) = (&g.target.id, esc(&g.target.name));
    write!(out, "<section class=\"chan-sec\" data-chan=\"{id}\"><h2 class=\"chan\" id=\"c{id}\">#{name} <span>{counts}</span></h2>")
}

fn end_section(out: Out) -> io::Result<()> {
    write!(out, "</section>")
}

// ---------- whole messages ----------
pub(crate) async fn chat(
    out: &mut Sink<'_>,
    channel: &Channel,
    messages: &[&Message],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    let what = format!("{} messages{}", count(messages.len()), from_who(info.author.as_ref()));
    start(out, &channel_title(channel, look.names), &subtitle(&what, info, look, &chat_place(channel)), "")?;
    html_message::all(out, messages, channel.guild_id.as_deref(), info, look).await?;
    end(out)
}

pub(crate) async fn server(
    out: &mut Sink<'_>,
    summary: &Summary,
    groups: &[Group<'_>],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    let total: usize = groups.iter().map(|g| g.messages.len()).sum();
    let what = format!("{} messages{}", count(total), where_found(summary, groups, info));
    let counts: Vec<String> = groups.iter().map(|g| count(g.messages.len())).collect();
    let title = format!("{} - all channels", summary.guild_name);
    start(out, &title, &subtitle(&what, info, look, &server_place(summary)), &channel_picker(groups, &counts))?;

    let empty = summary.empty_targets(groups);
    let nothing = match summary.capped {
        Some(_) => "nothing among the newest messages".to_string(),
        None => format!("nothing{} found", esc(&from_who(info.author.as_ref()))),
    };
    let names = empty.iter().map(|t| format!("#{}", esc(&t.name))).collect::<Vec<_>>().join(", ");
    let more = if empty.is_empty() {
        String::new()
    } else {
        format!(
            "<details><summary>Also searched, {nothing}: {} channels and threads</summary>{names}</details>",
            empty.len()
        )
    };
    channel_list(out, "Channels in this export", groups, &counts, &more, summary)?;
    for g in groups {
        section(out, g, &plural(g.messages.len(), "message"))?;
        html_message::all(out, &g.messages, Some(&summary.guild_id), info, look).await?;
        end_section(out)?;
    }
    end(out)
}

// ---------- only links ----------
fn outside_link(url: &str) -> String {
    let url = esc(url);
    format!("<a href=\"{url}\" target=\"_blank\" rel=\"noopener noreferrer\">{url}</a>")
}

/// the start of a message in the links and files lists
fn list_message(out: Out, m: &Message) -> io::Result<()> {
    let avatar = esc(&avatar_url(m.author.as_ref()));
    write!(
        out,
        "<div class=\"msg first\" id=\"m{}\"><img class=\"av\" src=\"{avatar}\" loading=\"lazy\" alt=\"\"><div class=\"body\">",
        m.id
    )
}

fn name_span(m: &Message) -> String {
    format!("<span class=\"name\">{}</span>", esc(display_name(m.author.as_ref())))
}

/// Who, when, a link to jump there, then the links
async fn message_links(
    out: &mut Sink<'_>,
    messages: &[&Message],
    guild_id: Option<&str>,
    channel_id: &str,
    look: &Look<'_>,
) -> io::Result<()> {
    for m in messages {
        list_message(out, m)?;
        let when = esc(&full_date_of(look.clock, &m.timestamp, look.system_locale));
        let jump = esc(&message_url(guild_id, channel_id, &m.id));
        let links = m.links.iter().map(|u| outside_link(u)).collect::<Vec<_>>().join("<br>");
        write!(
            out,
            "{}<span class=\"time\">{when} · <a href=\"{jump}\">jump to message</a></span><div class=\"content\">{links}</div></div></div>",
            name_span(m)
        )?;
        out.breathe().await?;
    }
    Ok(())
}

/// Every different link once, folded away at the top
async fn unique_links(out: &mut Sink<'_>, links: &Links<'_>) -> io::Result<()> {
    let n = count(links.unique.len());
    write!(out, "<section class=\"toc\"><details><summary>Each different link once ({n}), in the order they were first posted</summary>")?;
    for (i, url) in links.unique.iter().enumerate() {
        write!(out, "{}{}", if i > 0 { "<br>" } else { "" }, outside_link(url))?;
        out.breathe().await?;
    }
    write!(out, "</details></section>")
}

pub(crate) async fn chat_links(
    out: &mut Sink<'_>,
    source: &dyn AsyncSource,
    channel: &Channel,
    messages: &[&Message],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    let links = Links::of(messages, source).await;
    let what = format!("{}{}", links.summary(), from_who(info.author.as_ref()));
    let title = format!("{} - links", channel_title(channel, look.names));
    start(out, &title, &subtitle(&what, info, look, &chat_place(channel)), "")?;
    unique_links(out, &links).await?;
    message_links(out, messages, channel.guild_id.as_deref(), &channel.id, look).await?;
    end(out)
}

pub(crate) async fn server_links(
    out: &mut Sink<'_>,
    source: &dyn AsyncSource,
    summary: &Summary,
    groups: &[Group<'_>],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    let all = in_posted_order(groups, source).await;
    let links = Links::of(&all, source).await;
    // in the picker and the headings, and in the list at the top
    let (mut counts, mut totals) = (Vec::new(), Vec::new());
    for g in groups {
        let here = Links::of(&g.messages, source).await;
        counts.push(here.in_messages());
        totals.push(count(here.total));
    }
    let what = format!("{}{}", links.summary(), where_found(summary, groups, info));
    let title = format!("{} - links, all channels", summary.guild_name);
    let picker = channel_picker(groups, &counts);
    start(out, &title, &subtitle(&what, info, look, &server_place(summary)), &picker)?;
    unique_links(out, &links).await?;
    channel_list(out, "Channels with links", groups, &totals, "", summary)?;
    for (g, counts) in groups.iter().zip(&counts) {
        section(out, g, counts)?;
        message_links(out, &g.messages, Some(&summary.guild_id), &g.target.id, look).await?;
        end_section(out)?;
    }
    end(out)
}

// ---------- only files ----------
fn is_picture(content_type: Option<&str>, filename: Option<&str>) -> bool {
    let name = filename.unwrap_or("").to_ascii_lowercase();
    content_type.is_some_and(|t| t.starts_with("image/")) || PICTURE_EXTENSIONS.iter().any(|e| name.ends_with(e))
}

/// Who, when, then the files (pictures shown, if wanted)
async fn message_files(
    out: &mut Sink<'_>,
    messages: &[&Message],
    guild_id: Option<&str>,
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    for m in messages {
        list_message(out, m)?;
        let when = esc(&full_date_of(look.clock, &m.timestamp, look.system_locale));
        write!(out, "<div>{}<span class=\"time\">{when}</span>", name_span(m))?;
        if info.message_links {
            let jump = esc(&message_url(guild_id, &m.channel_id, &m.id));
            write!(out, "<a class=\"jump\" href=\"{jump}\">jump to message</a>")?;
        }
        write!(out, "</div><div class=\"content\">")?;
        for a in wanted_files(m, info.file_types.as_ref()) {
            let url = esc(a.url.as_deref().unwrap_or(""));
            write!(out, "<div class=\"att\">")?;
            if look.embed_images && is_picture(a.content_type.as_deref(), a.filename.as_deref()) {
                let shown = esc(a.proxy_url.as_deref().or(a.url.as_deref()).unwrap_or(""));
                let alt = esc(a.filename.as_deref().unwrap_or(""));
                write!(
                    out,
                    "<a href=\"{url}\" target=\"_blank\"><img loading=\"lazy\" src=\"{shown}\" alt=\"{alt}\"></a>"
                )?;
            }
            let name = esc(a.filename.as_deref().unwrap_or("file"));
            let size = fmt_size(a.size);
            write!(out, "<a href=\"{url}\" target=\"_blank\">{name}</a> <span class=\"time\">{size}</span>")?;
            if let Some(saved) = info.saved_name(&a.id) {
                write!(out, "<div class=\"saved\">saved as {}</div>", esc(saved))?;
            }
            write!(out, "</div>")?;
        }
        write!(out, "</div></div></div>")?;
        out.breathe().await?;
    }
    Ok(())
}

fn types_note(info: &ExportInfo) -> String {
    info.file_types.as_ref().map(|t| format!(" · types: {}", t.label)).unwrap_or_default()
}

/// like subtitle(), with the file types after the dates
fn files_subtitle(what: &str, info: &ExportInfo, look: &Look, place: &str) -> String {
    let range = describe_range(&info.range, look.clock, look.discord_locale);
    let when = full_date(look.clock, info.exported_at, look.system_locale);
    format!("{what}{range}{} · exported {when} · {place}", types_note(info))
}

pub(crate) async fn chat_files(
    out: &mut Sink<'_>,
    source: &dyn AsyncSource,
    channel: &Channel,
    messages: &[&Message],
    info: &ExportInfo,
    look: &Look<'_>,
) -> io::Result<()> {
    let summary = files_summary(messages, info.file_types.as_ref(), source).await;
    let what = format!("{summary}{}", from_who(info.author.as_ref()));
    let title = format!("{} - files", channel_title(channel, look.names));
    start(out, &title, &files_subtitle(&what, info, look, &chat_place(channel)), "")?;
    message_files(out, messages, channel.guild_id.as_deref(), info, look).await?;
    end(out)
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
    let all: Vec<&Message> = groups.iter().flat_map(|g| g.messages.iter().copied()).collect();
    let mut counts = Vec::new();
    for g in groups {
        counts.push(files_summary(&g.messages, types, source).await);
    }
    let what = format!("{}{}", files_summary(&all, types, source).await, where_found(summary, groups, info));
    let title = format!("{} - files, all channels", summary.guild_name);
    let picker = channel_picker(groups, &counts);
    start(out, &title, &files_subtitle(&what, info, look, &server_place(summary)), &picker)?;
    channel_list(out, "Channels with files", groups, &counts, "", summary)?;
    for (g, counts) in groups.iter().zip(&counts) {
        section(out, g, &esc(counts))?;
        message_files(out, &g.messages, Some(&summary.guild_id), info, look).await?;
        end_section(out)?;
    }
    end(out)
}
