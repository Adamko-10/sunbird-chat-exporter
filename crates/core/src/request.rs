// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What someone typed into /exportchat (or picked in a menu) -> what the export does. Options that don't go
//! together are explained instead of guessed, and a sentence says how everything was understood.

use crate::context::{from_who, ExportKind, Who};
use crate::date_range::{build_range, describe_range};
use crate::export::{ExportOptions, Exporter, Format, Settings};
use crate::file_types::parse_file_types;
use crate::marks::{guild_scope, Marks, Since};
use crate::model::Channel;
use crate::source::Names;
use crate::text::count_of;
use crate::time::{nice_date, snowflake_to_ms, Clock};

/// The options as typed. Empty text and None mean "left out".
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub from: String,
    pub to: String,
    pub since_last: bool,
    /// ids of the people whose messages are wanted; empty = everyone
    pub users: Vec<String>,
    pub all_channels: bool,
    pub links: bool,
    pub only_files: bool,
    pub files: Option<bool>,
    pub file_types: String,
    pub message_links: Option<bool>,
    pub format: Option<Format>,
}

/// A request that makes sense
#[derive(Clone, Debug)]
pub struct Resolved {
    pub options: ExportOptions,
    /// "Export started: ...", so a misread 3/9 is easy to spot
    pub started: String,
}

/// since_last where nothing was exported yet
fn no_mark(server: bool, kind: ExportKind) -> String {
    let (all, place) = if server { ("all-channels ", "server") } else { ("", "chat") };
    let first = match kind {
        ExportKind::Messages => format!("one normal export{}", if server { " with channels: all" } else { "" }),
        _ => {
            let option = if kind == ExportKind::Links { "links" } else { "only_files" };
            format!("one export with {option}: True{}", if server { " and channels: all" } else { "" })
        }
    };
    format!(
        "There's no remembered {all}{}export of this {place} to carry on from. Do {first} first, or use from: with the date of your last one, e.g. `from: 24.09.2026 22:38`.",
        kind.word()
    )
}

/// What understanding a request needs to know
#[derive(Clone, Copy)]
pub struct Known<'a> {
    pub names: &'a dyn Names,
    pub clock: &'a dyn Clock,
    pub settings: &'a Settings,
}

impl Request {
    /// Works out what to do in this chat, or explains what's wrong
    pub fn resolve(&self, channel: &Channel, marks: &Marks, exporter: &Exporter) -> Result<Resolved, String> {
        let known = Known { names: exporter.source, clock: exporter.clock, settings: exporter.settings };
        self.resolve_with(channel, marks, &known)
    }

    /// The same before there's an exporter. Of the channel only its id and server matter.
    pub fn resolve_with(&self, channel: &Channel, marks: &Marks, known: &Known) -> Result<Resolved, String> {
        let guild_id = match (&channel.guild_id, self.all_channels) {
            (None, true) => return Err("\"All channels\" only works in a server. A DM or group DM is just this one chat, so leave `channels` empty.".into()),
            (guild, true) => guild.as_deref(),
            _ => None,
        };
        if self.since_last && !self.from.trim().is_empty() {
            return Err(
                "Use either `from` or `since_last`, not both: since_last already starts right after your last export."
                    .into(),
            );
        }
        let (clock, locale) = (known.clock, known.settings.discord_locale);
        let mut range = build_range(&self.from, &self.to, clock, clock.now_ms(), locale)?;
        let author = Who::new(self.users.iter().cloned(), known.names);
        let file_types = parse_file_types(&self.file_types)?;

        let (mut only_files, mut files) = (self.only_files, self.files);
        let mut both_note = "";
        if only_files && files == Some(false) {
            return Err("`only_files: True` with `files: False` would leave nothing to export. Leave `files` out (only_files always downloads them).".into());
        }
        if file_types.is_some() && files == Some(false) {
            return Err("`file_types` picks which files go into the .zip, but `files: False` turns the .zip off. Leave `files` out, or use `only_files: True` to get just those files.".into());
        }
        if only_files && self.links {
            // links and files together: the messages with links or files, and the zip
            only_files = false;
            files = Some(true);
            both_note = " With `links` and `only_files` both on, you get the links plus every file people sent.";
        }
        // asking for file types means you want those files
        if file_types.is_some() && !only_files && files.is_none() {
            files = Some(true);
        }

        let mut options = ExportOptions {
            format: self.format,
            author,
            files,
            links: self.links,
            only_files,
            file_types,
            message_links: self.message_links,
            ..ExportOptions::default()
        };
        if self.since_last {
            let scope = guild_id.map_or_else(|| channel.id.clone(), guild_scope);
            let found = marks.find(
                &scope,
                options.author.as_ref(),
                options.kind(),
                options.file_types.as_ref(),
                known.names,
            );
            let since = found.ok_or_else(|| no_mark(self.all_channels, options.kind()))?;
            // shown in the notes and the file's header; the exact cut is the message id
            range.after = snowflake_to_ms(&since.mark.up_to_id);
            options.since = Some(since);
        }
        options.range = range;
        let started = started_note(&options, guild_id, known, both_note);
        Ok(Resolved { options, started })
    }
}

/// "since your last export (Thu, 24 Sept 2026, 22:38, `Downloads\...html`)", and up to when
fn since_text(since: &Since, opts: &ExportOptions, all_channels: bool, known: &Known) -> String {
    let nice = |at| nice_date(known.clock, at, known.settings.discord_locale);
    let all = if all_channels { "all-channels " } else { "" };
    let file = since.mark.file.as_ref().map(|f| format!(", `{f}`")).unwrap_or_default();
    let only = since.only_had.as_ref().map(|had| format!(", which only had {had}")).unwrap_or_default();
    let up_to = opts.range.before.map(|b| format!(" up to {}", nice(b - 1))).unwrap_or_default();
    format!("since your last {all}{}export ({}{file}{only}){up_to}", opts.kind().word(), nice(since.mark.at))
}

fn started_note(opts: &ExportOptions, guild_id: Option<&str>, known: &Known, both_note: &str) -> String {
    let settings = known.settings;
    let kind = opts.kind();
    let who = match (&opts.author, kind) {
        (None, _) => String::new(),
        (Some(a), ExportKind::Messages) => format!(" (only messages from {})", a.name),
        (Some(a), ExportKind::Links) => format!(" posted by {}", a.name),
        (Some(a), ExportKind::Files) => format!(" sent by {}", a.name),
    };
    let range = describe_range(&opts.range, known.clock, settings.discord_locale);
    let since = opts.since.as_ref().map(|s| since_text(s, opts, guild_id.is_some(), known));
    let things = kind.name();

    let mut extra = String::new();
    if opts.links && opts.files == Some(true) {
        extra += " The files people sent go into a .zip next to it.";
    }
    if let Some(types) = &opts.file_types {
        extra += &format!(" Only {} files.", types.label);
    }
    if opts.message_links.unwrap_or(settings.message_links) {
        extra += " Every message gets a link to jump to it.";
    }
    extra += both_note;
    let kept = match kind {
        ExportKind::Links if opts.files == Some(true) => "messages with links or files",
        ExportKind::Links => "messages with links",
        ExportKind::Files => "messages with files",
        ExportKind::Messages => "messages",
    };
    let limit = match settings.max_messages {
        Some(max) if opts.since.is_none() => {
            format!(" Stops at {} (your \"Max messages\" setting), keeping the newest.", count_of(max, kept))
        }
        _ => String::new(),
    };

    if let Some(guild_id) = guild_id {
        let server = known.names.guild_name(guild_id).unwrap_or_else(|| "this server".into());
        let place = format!("every channel and thread you can read in {server}{who}");
        let scope = match (&since, things) {
            (Some(since), "") => format!("everything new in {place} {since}"),
            (Some(since), things) => format!("the new {things} in {place} {since}"),
            (None, "") => format!("{place}{range}"),
            (None, things) => format!("the {things} in {place}{range}"),
        };
        return format!(
            "Export started: {scope}.{extra} Big servers take a while, it has to read each channel.{limit}"
        );
    }
    let whole_chat = |text: &str| if range.is_empty() { text.to_string() } else { range.clone() };
    let scope = match (&since, things) {
        (Some(since), "") => format!("{who}: everything new {since}"),
        (Some(since), things) => format!(": the new {things}{who} {since}"),
        (None, "") => format!(
            "{who}{}",
            whole_chat(if from_who(opts.author.as_ref()).is_empty() { " (the whole chat)" } else { "" })
        ),
        (None, things) => format!(": the {things}{who}{}", whole_chat(" in the whole chat")),
    };
    format!("Export started{scope}.{extra}{limit}")
}
