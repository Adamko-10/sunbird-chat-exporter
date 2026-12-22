// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! A whole export from start to finish: read the messages, write the file, fetch the files, remember where it ended.

use crate::context::{from_who, guild_label, plain_channel_name, ExportInfo, ExportKind, Group, Look, Summary, Who};
use crate::date_range::DateRange;
use crate::download::Downloader;
use crate::fetch::{Fetcher, Reading};
use crate::fetch_server::KeptGroup;
use crate::file_types::FileTypes;
use crate::json::{self, List};
use crate::marks::{guild_scope, mark_key, ExportMark, Marks, Since};
use crate::model::{Channel, Message};
use crate::names::{clean_export_name, safe_file_name};
use crate::select::{files_summary, in_posted_order, link_stats, plan_files, repeats_note, Limits, Plan};
use crate::server_mark::server_mark;
use crate::source::{Progress, Source};
use crate::storage::{Appender, Storage};
use crate::text::{count, count_of, fmt_size, plural};
use crate::time::{file_stamp, next_id, short_when, snowflake_to_ms, Clock, Locale};
use crate::zip_writer::{ZipLimits, DEFAULT_LIMITS};
use crate::{html, txt};
use std::io::{self, BufWriter, Write};
use std::time::Duration;

/// free space to leave on top of the files themselves
const SPACE_MARGIN: u64 = 300 * 1024 * 1024;
const WRITE_BUFFER: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Txt,
    Html,
    Json,
}

impl Format {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "txt" => Some(Self::Txt),
            "html" => Some(Self::Html),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Txt => ".txt",
            Self::Html => ".html",
            Self::Json => ".json",
        }
    }
}

/// What the user set once for all exports
#[derive(Clone, Debug)]
pub struct Settings {
    pub format: Format,
    /// also save the files people sent, in a zip
    pub save_files: bool,
    /// keep only the newest this many messages (in total, also for a whole server); None = all
    pub max_messages: Option<usize>,
    /// pause between two requests
    pub delay: Duration,
    /// HTML: show pictures inline
    pub embed_images: bool,
    /// the same file sent by several people goes into the zip once
    pub skip_duplicate_files: bool,
    /// a link to every message
    pub message_links: bool,
    /// the computer's and Discord's language
    pub system_locale: Locale,
    pub discord_locale: Locale,
    pub zip_limits: ZipLimits,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format: Format::Txt,
            save_files: true,
            max_messages: None,
            delay: Duration::from_millis(300),
            embed_images: true,
            skip_duplicate_files: false,
            message_links: false,
            system_locale: Locale::EnGb,
            discord_locale: Locale::EnGb,
            zip_limits: DEFAULT_LIMITS,
        }
    }
}

/// What one export should do; empty = everything, with the settings
#[derive(Clone, Debug, Default)]
pub struct ExportOptions {
    pub format: Option<Format>,
    pub range: DateRange,
    pub author: Option<Who>,
    /// save the files (None: the setting; for a links export only when true)
    pub files: Option<bool>,
    /// only what's newer than where this earlier export ended (all of it: "Max messages" doesn't apply)
    pub since: Option<Since>,
    /// just the links people posted
    pub links: bool,
    /// just the files people sent
    pub only_files: bool,
    pub file_types: Option<FileTypes>,
    pub message_links: Option<bool>,
}

impl ExportOptions {
    pub fn kind(&self) -> ExportKind {
        match (self.links, self.only_files) {
            (true, _) => ExportKind::Links,
            (_, true) => ExportKind::Files,
            _ => ExportKind::Messages,
        }
    }

    /// "Export New Messages": everything after where that export ended
    pub fn new_since(since: Since) -> Self {
        let range = DateRange { after: snowflake_to_ms(&since.mark.up_to_id), before: None };
        Self { since: Some(since), range, ..Self::default() }
    }

    /// "links", "png files", or "" for messages
    fn things(&self) -> String {
        match (self.kind(), &self.file_types) {
            (ExportKind::Files, Some(types)) => format!("{} files", types.label),
            (kind, _) => kind.name().to_string(),
        }
    }
}

/// How an export ended
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub text: String,
    pub ok: bool,
    /// the export's name in the storage, when there was something to save
    pub saved: Option<String>,
    pub zips: Vec<String>,
}

/// Everything an export needs from outside
#[derive(Clone, Copy)]
pub struct Exporter<'a> {
    pub source: &'a dyn Source,
    pub progress: &'a dyn Progress,
    pub storage: &'a dyn Storage,
    pub clock: &'a dyn Clock,
    pub settings: &'a Settings,
}

type WriteBody<'b> = &'b dyn Fn(&mut dyn Write, Format, &ExportInfo, &Look) -> io::Result<()>;

fn in_range_text(range: &DateRange) -> &'static str {
    if range.after.is_some() || range.before.is_some() {
        " in that date range"
    } else {
        ""
    }
}

impl<'a> Exporter<'a> {
    pub fn look(&self) -> Look<'a> {
        Look {
            clock: self.clock,
            names: self.source,
            system_locale: self.settings.system_locale,
            discord_locale: self.settings.discord_locale,
            embed_images: self.settings.embed_images,
        }
    }

    fn fetcher(&self) -> Fetcher<'a> {
        Fetcher { source: self.source, progress: self.progress, clock: self.clock, delay: self.settings.delay }
    }

    fn limits(&self, opts: &ExportOptions, scope_id: &str) -> Limits {
        Limits {
            author: opts.author.clone(),
            min_id: opts.since.as_ref().map(|s| next_id(&s.mark.up_to_id)),
            max: self.settings.max_messages.filter(|_| opts.since.is_none()),
            only_links: opts.links,
            with_files: opts.links && opts.files == Some(true),
            only_files: opts.only_files && !opts.links,
            file_types: opts.file_types.clone(),
            start_ms: snowflake_to_ms(scope_id),
            keep_raw: opts.format.unwrap_or(self.settings.format) == Format::Json,
        }
    }

    /// "your last links export (3 Oct, 17:17)", saying so when that one only had a part (other people's messages...)
    fn last_export(&self, since: &Since, opts: &ExportOptions, scope: &str) -> String {
        let only = since.only_had.as_ref().map(|had| format!(", which only had {had}")).unwrap_or_default();
        let when = short_when(self.clock, since.mark.at, self.settings.discord_locale);
        format!("your last {scope}{}export ({when}{only})", opts.kind().word())
    }

    fn cap_note(&self, n: usize, limits: &Limits) -> String {
        format!(
            "Stopped at {} (your \"Max messages\" setting), so these are the newest {}. Set it to 0 in the plugin settings for everything.",
            count_of(n, limits.kept_kind()),
            count(n)
        )
    }

    /// Writes one file; nothing stays behind when that fails
    fn write_file(&self, name: &str, body: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<String> {
        let mut made = self.storage.create(&clean_export_name(name))?;
        let mut out = BufWriter::with_capacity(WRITE_BUFFER, Appender(made.file.as_mut()));
        let written = body(&mut out).and_then(|()| out.flush());
        // taken apart, so a failed write isn't tried once more when the buffer is dropped
        let _ = out.into_parts();
        if let Err(e) = written.and_then(|()| made.file.finish()) {
            drop(made.file);
            self.storage.remove(&made.name);
            return Err(e);
        }
        Ok(made.name)
    }

    /// The files to download, unless they're not wanted or don't fit. `missing` turns true when some were wanted but
    /// can't be had this time.
    fn plan(&self, opts: &ExportOptions, limits: &Limits, messages: &[&Message], missing: &mut bool) -> Option<Plan> {
        // a links export only gets files when asked; then all of them, not just those in messages with links
        let wanted = match opts.kind() {
            ExportKind::Links => limits.with_files,
            ExportKind::Files => true,
            ExportKind::Messages => opts.files.unwrap_or(self.settings.save_files),
        };
        if !wanted {
            return None;
        }
        let plan = plan_files(messages, opts.file_types.as_ref(), self.settings.skip_duplicate_files, self.clock);
        if plan.files.is_empty() {
            return None;
        }
        if self.progress.cancelled() {
            *missing = true;
            return None;
        }
        let need = plan.total_bytes();
        if let Some(free) = self.storage.free_space().filter(|f| *f < need.saturating_add(SPACE_MARGIN)) {
            self.progress.note(&format!(
                "Not enough free space for the files: they need about {}, but only {} is free. Saving only the messages.",
                fmt_size(need),
                fmt_size(free)
            ));
            *missing = true;
            return None;
        }
        Some(plan)
    }

    /// Everything after the messages are in. `messages` is everything that was kept, in file order; `what` is
    /// how the notes call it ("12 messages"). Also tells whether files are missing that could come another time.
    fn save(
        &self,
        opts: &ExportOptions,
        limits: &Limits,
        messages: &[&Message],
        base: &str,
        what: &str,
        body: WriteBody,
    ) -> io::Result<(Outcome, bool)> {
        let format = opts.format.unwrap_or(self.settings.format);
        let mut files_missing = false;
        let mut plan = self.plan(opts, limits, messages, &mut files_missing);
        let info = ExportInfo {
            range: opts.range,
            author: opts.author.clone(),
            saved_as: plan.as_mut().map(|p| std::mem::take(&mut p.saved_as)),
            message_links: opts.message_links.unwrap_or(self.settings.message_links),
            file_types: opts.file_types.clone(),
            exported_at: self.clock.now_ms(),
        };
        let look = self.look();
        let name = self.write_file(&format!("{base}{}", format.extension()), |out| body(out, format, &info, &look))?;
        self.progress.note(&format!("Saved {what} to `{}`", self.storage.shown_as(&name)));
        let mut outcome = Outcome { text: format!("Saved {what}"), ok: true, saved: Some(name), zips: Vec::new() };

        if let (Some(plan), Some(name)) = (&plan, &outcome.saved) {
            if plan.duplicates > 0 {
                let skipped = plural(plan.duplicates, "duplicate file");
                self.progress.note(&format!("Skipped {skipped} (same name and size as one already in the zip, your \"Skip duplicate files\" setting); the export points to that copy."));
            }
            let (source, progress, storage) = (self.source, self.progress, self.storage);
            let limits = self.settings.zip_limits;
            let done = Downloader { source, progress, storage, look, limits }.run(plan, name);
            self.progress.note(&done.text);
            files_missing = done.missing;
            outcome = Outcome { text: done.text.replace('`', ""), ok: done.ok, zips: done.zips, ..outcome };
        }
        Ok((outcome, files_missing))
    }

    fn failed(&self, why: &str) -> Outcome {
        self.progress.note(&format!("Export failed: {why}"));
        Outcome { text: format!("Failed: {why}"), ..Outcome::default() }
    }

    /// Nothing to save: `why` is an answer, not an error, unless the user cancelled
    fn nothing(&self, why: String, notes: &[String], cancelled: bool) -> Outcome {
        let text = if cancelled {
            "Export cancelled before any messages were found, nothing was saved.".to_string()
        } else {
            why
        };
        let notes = if cancelled { &[] } else { notes };
        let note = std::iter::once(&text).chain(notes).map(String::as_str).collect::<Vec<_>>().join(" ");
        self.progress.note(&note);
        Outcome { text, ok: !cancelled, ..Outcome::default() }
    }

    /// "[ChatExporter] general_My Server_from bob_links_20260923_155500"
    fn file_base(&self, place: &str, opts: &ExportOptions) -> String {
        let who = opts.author.as_ref().map(|a| format!("_from {}", a.name)).unwrap_or_default();
        let kind = match opts.kind() {
            ExportKind::Messages => String::new(),
            kind => format!("_{}", kind.name()),
        };
        safe_file_name(&format!("[ChatExporter] {place}{who}{kind}_{}", file_stamp(self.clock, self.clock.now_ms())))
    }

    /// Tells what "since last export" does after an export that isn't remembered
    fn incomplete_note(&self, marks: &Marks, scope: &str, opts: &ExportOptions) -> String {
        let why =
            if self.progress.cancelled() { "You stopped this one early" } else { "Some files couldn't be downloaded" };
        let start = format!("{why}, so it doesn't count as your last export: since_last");
        let Some(earlier) = marks.find(scope, opts.author.as_ref(), opts.kind(), opts.file_types.as_ref(), self.source)
        else {
            return format!("{start} needs a finished one to carry on from.");
        };
        let when = short_when(self.clock, earlier.mark.at, self.settings.discord_locale);
        let from = format!("{start} still carries on from the one before ({when}");
        match (&earlier.only_had, &opts.since) {
            (Some(had), _) => format!(
                "{from}, which only had {had}). To get everything else too, finish an export without since_last."
            ),
            (None, Some(_)) => format!("{from}), so nothing gets skipped."),
            (None, None) => format!("{from}). For anything older that one didn't have, run this export again."),
        }
    }

    /// Remembers where an export ended, if it can be carried on from. Not when it was cancelled while reading (the
    /// newest messages come first, so the ones in between are missing), and not when files are missing that a
    /// files-only or links export was asked for: they would never come again. A normal export counts once all messages
    /// are saved. True when it was remembered.
    fn remember(
        &self,
        marks: &mut Marks,
        scope: &str,
        opts: &ExportOptions,
        complete: bool,
        mark: Option<ExportMark>,
    ) -> bool {
        if !complete {
            self.progress.note(&self.incomplete_note(marks, scope, opts));
            return false;
        }
        let key = mark_key(scope, opts.author.as_ref(), opts.kind(), opts.file_types.as_ref());
        mark.is_some_and(|mark| marks.remember(key, mark))
    }

    /// Exports one chat
    pub fn chat(&self, channel: &Channel, opts: &ExportOptions, marks: &mut Marks) -> Outcome {
        let mut opts = opts.clone();
        let started_at = self.clock.now_ms();
        let limits = self.limits(&opts, &channel.id);
        let (kept, reading) = match self.fetcher().chat(&channel.id, &opts.range, &limits) {
            Ok(read) => read,
            Err(e) => return self.failed(&e.message),
        };
        if let Some(author) = &mut opts.author {
            author.learn_names(self.source, kept.iter());
        }
        let kept: Vec<&Message> = kept.iter().collect();
        let mut messages = kept.clone();
        if opts.links {
            messages.retain(|m| !m.links.is_empty());
        }
        if messages.is_empty() {
            return self.nothing(self.nothing_in_chat(&opts, &reading), &[], reading.cancelled);
        }
        if reading.hit_cap {
            self.progress.note(&self.cap_note(kept.len(), &limits));
        }

        let new = opts.since.is_some();
        let what = match opts.kind() {
            ExportKind::Links => {
                let links = plural(link_stats(&messages).0, if new { "new link" } else { "link" });
                format!("{links} from {}{}", plural(messages.len(), "message"), repeats_note(&messages))
            }
            ExportKind::Files => format!("the list of {}", files_summary(&messages, opts.file_types.as_ref())),
            ExportKind::Messages => plural(messages.len(), if new { "new message" } else { "message" }),
        };
        let guild = match channel.guild_id {
            Some(_) => guild_label(channel, self.source),
            None => "DirectMessages".to_string(),
        };
        let base = self.file_base(&format!("{}_{guild}", plain_channel_name(channel, self.source)), &opts);
        let kind = opts.kind();
        let body = |out: &mut dyn Write, format: Format, info: &ExportInfo, look: &Look| match (format, kind) {
            (Format::Txt, ExportKind::Messages) => txt::chat(out, channel, &messages, info, look),
            (Format::Txt, ExportKind::Links) => txt::chat_links(out, channel, &messages, info, look),
            (Format::Txt, ExportKind::Files) => txt::chat_files(out, channel, &messages, info, look),
            (Format::Html, ExportKind::Messages) => html::chat(out, channel, &messages, info, look),
            (Format::Html, ExportKind::Links) => html::chat_links(out, channel, &messages, info, look),
            (Format::Html, ExportKind::Files) => html::chat_files(out, channel, &messages, info, look),
            (Format::Json, kind) => json::chat(out, list_of(kind), channel, &messages, info, look),
        };
        let (outcome, files_missing) = match self.save(&opts, &limits, &kept, &base, &what, &body) {
            Ok(saved) => saved,
            Err(e) => return self.failed(&e.to_string()),
        };
        // the next "since last export" carries on right after the newest message looked at
        let mark = reading.newest_id.clone().map(|up_to_id| ExportMark {
            up_to_id,
            at: started_at,
            file: outcome.saved.as_ref().map(|n| self.storage.shown_as(n)),
            count: messages.len(),
            name: opts.author.as_ref().map(|a| a.name.clone()),
            ..ExportMark::default()
        });
        let complete = !reading.cancelled && (opts.kind() == ExportKind::Messages || !files_missing);
        self.remember(marks, &channel.id, &opts, complete, mark);
        outcome
    }

    fn nothing_in_chat(&self, opts: &ExportOptions, reading: &Reading) -> String {
        let range = in_range_text(&opts.range);
        let from = from_who(opts.author.as_ref());
        let things = opts.things();
        match &opts.since {
            Some(since) => {
                let last = self.last_export(since, opts, "");
                if things.is_empty() {
                    format!("Nothing new{from} since {last}.")
                } else {
                    format!("No new {things}{from} since {last}.")
                }
            }
            None if !things.is_empty() => {
                let place = if range.is_empty() { " in this chat" } else { range };
                format!("No {things}{from}{place} (looked through {}).", plural(reading.scanned, "message"))
            }
            None if opts.author.is_some() => {
                format!("No messages{from}{range} (looked through {}).", count(reading.scanned))
            }
            None if !range.is_empty() => format!("No messages{range}."),
            None => "No messages found to export.".to_string(),
        }
    }

    /// Exports every channel and thread of a server that can be read, into one file (and one zip)
    pub fn server(&self, guild_id: &str, opts: &ExportOptions, marks: &mut Marks) -> Outcome {
        let mut opts = opts.clone();
        let started_at = self.clock.now_ms();
        let fetcher = self.fetcher();
        let since = opts.since.as_ref().map(|s| &s.mark);
        let (targets, mut summary) = match fetcher.server_targets(guild_id, &opts.range, since) {
            Ok(found) => found,
            Err(e) => return self.failed(&e.message),
        };
        if !self.progress.cancelled() {
            let skipping = match summary.closed.len() {
                0 => String::new(),
                n => format!(" (skipping {n} you can't open)"),
            };
            self.progress.note(&format!("Going through {} channels and threads{skipping}...", count(targets.len())));
        }
        let limits = self.limits(&opts, guild_id);
        let (kept, reading) = fetcher.server(targets, &mut summary, &opts.range, &limits, since);
        if let Some(author) = &mut opts.author {
            author.learn_names(self.source, kept.iter().flat_map(|g| &g.messages));
        }
        let all_kept: Vec<&Message> = kept.iter().flat_map(|g| &g.messages).collect();
        let wanted = |m: &&Message| !opts.links || !m.links.is_empty();
        let group =
            |g: &'_ KeptGroup| -> Vec<usize> { (0..g.messages.len()).filter(|i| wanted(&&g.messages[*i])).collect() };
        let groups: Vec<Group> = kept
            .iter()
            .map(|g| Group { target: &g.target, messages: group(g).into_iter().map(|i| &g.messages[i]).collect() })
            .filter(|g| !g.messages.is_empty())
            .collect();
        summary.kept = limits.kept_kind();
        summary.capped = reading.hit_cap.then_some(all_kept.len());
        let notes = summary.skipped_lines();
        if groups.is_empty() {
            return self.nothing(self.nothing_in_server(&opts, &reading, &summary), &notes, reading.cancelled);
        }

        self.progress.note(&self.searched_note(&opts, &summary, groups.len(), &notes));
        let messages: Vec<&Message> = groups.iter().flat_map(|g| g.messages.iter().copied()).collect();
        let new = opts.since.is_some();
        let channels = format!("from {}", plural(groups.len(), "channel"));
        let what = match opts.kind() {
            ExportKind::Links => {
                let all = in_posted_order(messages.iter().copied());
                let links = plural(link_stats(&all).0, if new { "new link" } else { "link" });
                format!("{links} {channels}{}", repeats_note(&all))
            }
            ExportKind::Files => {
                format!("the list of {} {channels}", files_summary(&messages, opts.file_types.as_ref()))
            }
            ExportKind::Messages => {
                format!("{} {channels}", plural(messages.len(), if new { "new message" } else { "message" }))
            }
        };
        let base = self.file_base(&format!("All channels_{}", summary.guild_name), &opts);
        let kind = opts.kind();
        let body = |out: &mut dyn Write, format: Format, info: &ExportInfo, look: &Look| match (format, kind) {
            (Format::Txt, ExportKind::Messages) => txt::server(out, &summary, &groups, info, look),
            (Format::Txt, ExportKind::Links) => txt::server_links(out, &summary, &groups, info, look),
            (Format::Txt, ExportKind::Files) => txt::server_files(out, &summary, &groups, info, look),
            (Format::Html, ExportKind::Messages) => html::server(out, &summary, &groups, info, look),
            (Format::Html, ExportKind::Links) => html::server_links(out, &summary, &groups, info, look),
            (Format::Html, ExportKind::Files) => html::server_files(out, &summary, &groups, info, look),
            (Format::Json, kind) => json::server(out, list_of(kind), &summary, &groups, info),
        };
        let (outcome, files_missing) = match self.save(&opts, &limits, &all_kept, &base, &what, &body) {
            Ok(saved) => saved,
            Err(e) => return self.failed(&e.to_string()),
        };

        let scope = guild_scope(guild_id);
        let own_key = mark_key(&scope, opts.author.as_ref(), opts.kind(), opts.file_types.as_ref());
        let prior = opts.since.as_ref().map(|s| &s.mark).or_else(|| marks.0.get(&own_key));
        let mark = ExportMark {
            at: started_at,
            file: outcome.saved.as_ref().map(|n| self.storage.shown_as(n)),
            count: messages.len(),
            name: opts.author.as_ref().map(|a| a.name.clone()),
            ..server_mark(&reading, &summary, &opts.range, prior, opts.since.is_some(), started_at)
        };
        let complete = !reading.cancelled && (opts.kind() == ExportKind::Messages || !files_missing);
        let remembered = self.remember(marks, &scope, &opts, complete, Some(mark));
        // (places without permission are tried again too, but that rarely changes)
        if remembered
            && (summary.failed.iter().any(|f| !f.lasting) || summary.unlisted.values().any(|lasting| !lasting))
        {
            self.progress.note(
                "What couldn't be read this time isn't forgotten: the next export with since_last goes back for it.",
            );
        }
        outcome
    }

    fn nothing_in_server(&self, opts: &ExportOptions, reading: &Reading, summary: &Summary) -> String {
        let range = in_range_text(&opts.range);
        let from = from_who(opts.author.as_ref());
        let things = opts.things();
        let searched = format!("in any of the {} channels and threads", count(summary.searched.len()));
        match &opts.since {
            Some(since) => {
                let last = self.last_export(since, opts, "all-channels ");
                let what = if things.is_empty() { "Nothing new".to_string() } else { format!("No new {things}") };
                format!("{what}{from} {searched} since {last}.")
            }
            None if !things.is_empty() => {
                format!("No {things}{from} {searched}{range} (looked through {}).", plural(reading.scanned, "message"))
            }
            None if opts.author.is_some() => {
                format!("No messages{from}{range} {searched} (looked through {}).", count(reading.scanned))
            }
            None => format!("No messages{range} {searched}."),
        }
    }

    /// Says what was searched, so it's clear what "all channels" covered
    fn searched_note(&self, opts: &ExportOptions, summary: &Summary, found: usize, notes: &[String]) -> String {
        let kind = opts.kind();
        let things = if kind == ExportKind::Messages { "messages".to_string() } else { opts.things() };
        let (new, when) = match opts.since {
            Some(_) => ("new ", format!(" since your last {}export", kind.word())),
            None => ("", in_range_text(&opts.range).to_string()),
        };
        let from = from_who(opts.author.as_ref());
        let searched = count(summary.searched.len());
        let first = format!("Searched {searched} channels and threads, {found} had {new}{things}{from}{when}.");
        std::iter::once(&first).chain(notes).map(String::as_str).collect::<Vec<_>>().join(" ")
    }
}

fn list_of(kind: ExportKind) -> List {
    match kind {
        ExportKind::Messages => List::Messages,
        ExportKind::Links => List::Links,
        ExportKind::Files => List::Files,
    }
}
