// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! A whole export from start to finish: read the messages, write the file, fetch the files, remember where it ended.

use crate::context::{from_who, guild_label, plain_channel_name, ExportInfo, ExportKind, Group, Look, Summary, Who};
use crate::date_range::DateRange;
use crate::download::Downloader;
use crate::engine::{breathe, now, AsyncSource, AsyncStorage, Later, Sink, Waiting};
use crate::fetch::{Fetcher, FirstFound, Reading, Refusal};
use crate::file_types::FileTypes;
use crate::json::{self, List};
use crate::marks::{guild_scope, mark_key, ExportMark, Marks, Since};
use crate::model::{each, Channel, Message, Messages};
use crate::names::{clean_export_name, safe_file_name};
use crate::select::{files_summary, in_posted_order, plan_files, Limits, Links, Plan};
use crate::server_mark::server_mark;
use crate::source::{Progress, Source};
use crate::storage::Storage;
use crate::text::{count, count_of, fmt_size, plural};
use crate::time::{file_stamp, next_id, short_when, snowflake_to_ms, Clock, Locale};
use crate::zip_writer::{ZipLimits, DEFAULT_LIMITS};
use crate::{html, txt};
use std::cell::Cell;
use std::io;
use std::time::Duration;

/// free space to leave on top of the files themselves
const SPACE_MARGIN: u64 = 300 * 1024 * 1024;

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
    /// Discord gives no more messages while a chat is read (no connection, only errors, no permission anymore): save
    /// what's there (it isn't remembered as finished) instead of throwing it away, as the original does
    pub keep_partial: bool,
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
            keep_partial: false,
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
    /// what was saved: "12,400 messages"
    pub what: String,
    /// files people sent that are in the zip now, and how many should be
    pub files_saved: usize,
    pub files_wanted: usize,
    /// channels and threads that failed while reading (not the ones that can't be opened)
    pub unread: usize,
    /// channels with threads that couldn't all be listed (a list for the whole server counts as one)
    pub unlisted: usize,
    /// the user stopped it, Discord gave no more messages, or the memory was full: the messages aren't complete
    pub cut_short: bool,
    /// files aren't in the zip that could be another time (not the ones that are gone from Discord)
    pub files_missing: bool,
}

impl Outcome {
    fn not_ok(self) -> Self {
        Self { ok: false, ..self }
    }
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

impl Exporter<'_> {
    /// Exports one chat
    pub fn chat(&self, channel: &Channel, opts: &ExportOptions, marks: &mut Marks) -> Outcome {
        let (source, storage) = (Waiting(self.source), Waiting(self.storage));
        now(self.waiting(&source, &storage).chat(channel, opts, marks))
    }

    /// Exports every channel and thread of a server that can be read, into one file (and one zip)
    pub fn server(&self, guild_id: &str, opts: &ExportOptions, marks: &mut Marks) -> Outcome {
        let (source, storage) = (Waiting(self.source), Waiting(self.storage));
        now(self.waiting(&source, &storage).server(guild_id, opts, marks))
    }

    fn waiting<'w>(&'w self, source: &'w dyn AsyncSource, storage: &'w dyn AsyncStorage) -> AsyncExporter<'w> {
        AsyncExporter { source, progress: self.progress, storage, clock: self.clock, settings: self.settings }
    }
}

/// The same for clients that must not block
#[derive(Clone, Copy)]
pub struct AsyncExporter<'a> {
    pub source: &'a dyn AsyncSource,
    pub progress: &'a dyn Progress,
    pub storage: &'a dyn AsyncStorage,
    pub clock: &'a dyn Clock,
    pub settings: &'a Settings,
}

/// What goes into the file
#[derive(Clone, Copy)]
enum Content<'b> {
    Chat(&'b Channel, &'b [&'b Message]),
    Server(&'b Summary, &'b [Group<'b>]),
}

const CANCELLED_EMPTY: &str = "Export cancelled before any messages were found, nothing was saved.";
const REFUSED: &str = "Export cancelled, nothing was saved.";

fn in_range_text(range: &DateRange) -> &'static str {
    if range.after.is_some() || range.before.is_some() {
        " in that date range"
    } else {
        ""
    }
}

impl<'a> AsyncExporter<'a> {
    fn look(&self) -> Look<'a> {
        Look {
            clock: self.clock,
            names: self.source,
            system_locale: self.settings.system_locale,
            discord_locale: self.settings.discord_locale,
            embed_images: self.settings.embed_images,
        }
    }

    /// for requests of the client's own, with the same patience
    pub fn fetcher(&self) -> Fetcher<'a> {
        Fetcher {
            source: self.source,
            progress: self.progress,
            clock: self.clock,
            delay: self.settings.delay,
            keep_partial: self.settings.keep_partial,
            lost: Cell::new(false),
            first_found: None,
        }
    }

    /// Asks where to save the export of this place, once its first message is there
    fn ask_first(self, place: String, opts: ExportOptions) -> Option<Box<FirstFound<'a>>> {
        if !self.storage.asks() {
            return None;
        }
        Some(Box::new(move |first: &Message| -> Later<'a, bool> {
            let (first, mut opts, place) = (first.clone(), opts.clone(), place.clone());
            Box::pin(async move {
                if let Some(author) = &mut opts.author {
                    author.learn_names(self.source, std::iter::once(&first)).await;
                }
                let name = self.file_base(&place, &opts) + self.format(&opts).extension();
                // when the window can't be shown, writing the file fails too and says why
                self.storage.ask(&clean_export_name(&name)).await.unwrap_or(true)
            })
        }))
    }

    fn format(&self, opts: &ExportOptions) -> Format {
        opts.format.unwrap_or(self.settings.format)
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
            keep_raw: self.format(opts) == Format::Json,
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

    /// Writes one file; nothing stays behind when that fails (where that's possible)
    async fn write_file(
        &self,
        name: &str,
        content: Content<'_>,
        kind: ExportKind,
        format: Format,
        info: &ExportInfo,
    ) -> io::Result<String> {
        let made = self.storage.create(&clean_export_name(name)).await?;
        let total = match content {
            Content::Chat(_, messages) => messages.len(),
            Content::Server(_, groups) => groups.iter().map(|g| g.messages.len()).sum(),
        };
        let mut out = Sink::new(made.file, self.source, self.progress, total);
        let written = self.write_content(&mut out, content, kind, format, info).await;
        let written = match written {
            Ok(()) => out.finish().await,
            failed => {
                drop(out);
                failed
            }
        };
        if let Err(e) = written {
            self.storage.remove(&made.name).await;
            return Err(e);
        }
        Ok(made.name)
    }

    async fn write_content(
        &self,
        out: &mut Sink<'_>,
        content: Content<'_>,
        kind: ExportKind,
        format: Format,
        info: &ExportInfo,
    ) -> io::Result<()> {
        use {Content::*, ExportKind::*, Format::*};
        let (from, look) = (self.source, &self.look());
        match (content, format, kind) {
            (Chat(c, all), Txt, Messages) => txt::chat(out, c, all, info, look).await,
            (Chat(c, all), Txt, Links) => txt::chat_links(out, from, c, all, info, look).await,
            (Chat(c, all), Txt, Files) => txt::chat_files(out, from, c, all, info, look).await,
            (Chat(c, all), Html, Messages) => html::chat(out, c, all, info, look).await,
            (Chat(c, all), Html, Links) => html::chat_links(out, from, c, all, info, look).await,
            (Chat(c, all), Html, Files) => html::chat_files(out, from, c, all, info, look).await,
            (Chat(c, all), Json, kind) => json::chat(out, from, list_of(kind), c, all, info, look).await,
            (Server(summary, groups), Txt, Messages) => txt::server(out, summary, groups, info, look).await,
            (Server(summary, groups), Txt, Links) => txt::server_links(out, from, summary, groups, info, look).await,
            (Server(summary, groups), Txt, Files) => txt::server_files(out, from, summary, groups, info, look).await,
            (Server(summary, groups), Html, Messages) => html::server(out, summary, groups, info, look).await,
            (Server(summary, groups), Html, Links) => html::server_links(out, from, summary, groups, info, look).await,
            (Server(summary, groups), Html, Files) => html::server_files(out, from, summary, groups, info, look).await,
            (Server(summary, groups), Json, kind) => {
                json::server(out, from, list_of(kind), summary, groups, info).await
            }
        }
    }

    /// The files to download, unless they're not wanted or don't fit. `missing` turns true when some were wanted but
    /// can't be had this time.
    async fn plan(
        &self,
        opts: &ExportOptions,
        limits: &Limits,
        messages: &[&Message],
        missing: &mut bool,
    ) -> Option<Plan> {
        // a links export only gets files when asked; then all of them, not just those in messages with links
        let wanted = match opts.kind() {
            ExportKind::Links => limits.with_files,
            ExportKind::Files => true,
            ExportKind::Messages => opts.files.unwrap_or(self.settings.save_files),
        };
        if !wanted {
            return None;
        }
        let skip_duplicates = self.settings.skip_duplicate_files;
        let plan = plan_files(messages, opts.file_types.as_ref(), skip_duplicates, self.clock, self.source).await;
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
    async fn save(
        &self,
        opts: &ExportOptions,
        limits: &Limits,
        messages: &[&Message],
        base: &str,
        what: &str,
        content: Content<'_>,
    ) -> io::Result<(Outcome, bool)> {
        let format = self.format(opts);
        let mut files_missing = false;
        let mut plan = self.plan(opts, limits, messages, &mut files_missing).await;
        let info = ExportInfo {
            range: opts.range,
            author: opts.author.clone(),
            saved_as: plan.as_mut().map(|p| std::mem::take(&mut p.saved_as)),
            message_links: opts.message_links.unwrap_or(self.settings.message_links),
            file_types: opts.file_types.clone(),
            exported_at: self.clock.now_ms(),
        };
        self.source
            .load_names(match content {
                Content::Chat(channel, _) => channel.guild_id.as_deref(),
                Content::Server(summary, _) => Some(&summary.guild_id),
            })
            .await;
        let name = format!("{base}{}", format.extension());
        let name = self.write_file(&name, content, opts.kind(), format, &info).await?;
        self.progress.note(&format!("Saved {what} to `{}`", self.storage.shown_as(&name)));
        let mut outcome = Outcome {
            text: format!("Saved {what}"),
            ok: true,
            saved: Some(name),
            what: what.to_string(),
            files_wanted: plan.as_ref().map_or(0, |p| p.files.len()),
            ..Outcome::default()
        };

        if let (Some(plan), Some(name)) = (&plan, &outcome.saved) {
            if plan.duplicates > 0 {
                let skipped = plural(plan.duplicates, "duplicate file");
                self.progress.note(&format!("Skipped {skipped} (same name and size as one already in the zip, your \"Skip duplicate files\" setting); the export points to that copy."));
            }
            let (source, progress, storage) = (self.source, self.progress, self.storage);
            let (look, limits) = (self.look(), self.settings.zip_limits);
            let delay = self.settings.delay;
            let done = Downloader { source, progress, storage, look, limits, delay }.run(plan, name).await;
            self.progress.note(&done.text);
            files_missing = done.missing;
            let text = done.text.replace('`', "");
            outcome = Outcome { text, ok: done.ok, zips: done.zips, files_saved: done.saved, ..outcome };
        }
        outcome.files_missing = files_missing;
        Ok((outcome, files_missing))
    }

    fn failed(&self, why: &str) -> Outcome {
        self.progress.note(&format!("Export failed: {why}"));
        Outcome { text: format!("Failed: {why}"), ..Outcome::default() }
    }

    /// Nothing to save: `why` is an answer, not an error, unless the user cancelled
    fn nothing(&self, why: String, notes: &[String], cancelled: bool) -> Outcome {
        let text = if cancelled { CANCELLED_EMPTY.to_string() } else { why };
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
    fn incomplete_note(&self, marks: &Marks, scope: &str, opts: &ExportOptions, broken_off: bool) -> String {
        let why = match self.progress.cancelled() {
            true => "You stopped this one early",
            false if broken_off => "This one isn't complete",
            false => "Some files couldn't be downloaded",
        };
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
        reading: &Reading,
        files_missing: bool,
        mark: Option<ExportMark>,
    ) -> bool {
        let whole = !reading.cancelled && reading.broken_off.is_none();
        if !(whole && (opts.kind() == ExportKind::Messages || !files_missing)) {
            self.progress.note(&self.incomplete_note(marks, scope, opts, reading.broken_off.is_some()));
            return false;
        }
        let key = mark_key(scope, opts.author.as_ref(), opts.kind(), opts.file_types.as_ref());
        mark.is_some_and(|mark| marks.remember(key, mark))
    }

    /// Exports one chat
    pub async fn chat(&self, channel: &Channel, opts: &ExportOptions, marks: &mut Marks) -> Outcome {
        let mut opts = opts.clone();
        let started_at = self.clock.now_ms();
        let limits = self.limits(&opts, &channel.id);
        let guild = match channel.guild_id {
            Some(_) => guild_label(channel, self.source),
            None => "DirectMessages".to_string(),
        };
        let place = format!("{}_{guild}", plain_channel_name(channel, self.source));
        let fetcher = Fetcher { first_found: self.ask_first(place.clone(), opts.clone()), ..self.fetcher() };
        let (all, reading) = match fetcher.chat(&channel.id, &opts.range, &limits).await {
            Ok(read) => read,
            Err(e) => return self.failed(&e.message),
        };
        if reading.refused {
            return self.nothing(REFUSED.into(), &[], false).not_ok();
        }
        if let Some(author) = &mut opts.author {
            author.learn_names(self.source, each(&all)).await;
        }
        let kept: Vec<&Message> = each(&all).collect();
        let mut messages = kept.clone();
        if opts.links {
            messages.retain(|m| !m.links.is_empty());
        }
        if messages.is_empty() {
            let nothing = self.nothing(self.nothing_in_chat(&opts, &reading), &[], reading.cancelled);
            let Some(why) = &reading.broken_off else { return nothing };
            self.progress.note(why); // there could be something in the part that wasn't read
            return Outcome { ok: false, cut_short: true, ..nothing };
        }
        if reading.hit_cap {
            self.progress.note(&self.cap_note(kept.len(), &limits));
        }
        if let Some(why) = &reading.broken_off {
            self.progress.note(why);
        }

        let new = opts.since.is_some();
        let what = match opts.kind() {
            ExportKind::Links => {
                let links = Links::of(&messages, self.source).await;
                let total = plural(links.total, if new { "new link" } else { "link" });
                format!("{total} from {}{}", plural(messages.len(), "message"), links.repeats_note())
            }
            ExportKind::Files => {
                format!("the list of {}", files_summary(&messages, opts.file_types.as_ref(), self.source).await)
            }
            ExportKind::Messages => plural(messages.len(), if new { "new message" } else { "message" }),
        };
        let base = self.file_base(&place, &opts);
        let content = Content::Chat(channel, &messages);
        let (mut outcome, files_missing) = match self.save(&opts, &limits, &kept, &base, &what, content).await {
            Ok(saved) => saved,
            Err(e) => return self.failed(&e.to_string()),
        };
        outcome.cut_short = reading.cancelled || reading.broken_off.is_some();
        // the next "since last export" carries on right after the newest message looked at
        let mark = reading.newest_id.clone().map(|up_to_id| ExportMark {
            up_to_id,
            at: started_at,
            file: outcome.saved.as_ref().map(|n| self.storage.shown_as(n)),
            count: messages.len(),
            name: opts.author.as_ref().map(|a| a.name.clone()),
            ..ExportMark::default()
        });
        self.remember(marks, &channel.id, &opts, &reading, files_missing, mark);
        drop((messages, kept));
        self.let_go(all).await;
        outcome
    }

    /// Giving back the memory of a million messages takes a while too
    async fn let_go(&self, messages: Messages) {
        for m in messages {
            drop(m);
            breathe(self.source).await;
        }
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
    pub async fn server(&self, guild_id: &str, opts: &ExportOptions, marks: &mut Marks) -> Outcome {
        let mut opts = opts.clone();
        let started_at = self.clock.now_ms();
        let mut fetcher = self.fetcher();
        let since = opts.since.as_ref().map(|s| &s.mark);
        let (targets, mut summary) = match fetcher.server_targets(guild_id, &opts.range, since).await {
            Ok(found) => found,
            Err(e) if e.kind == Refusal::Cancelled => return self.nothing(CANCELLED_EMPTY.into(), &[], true),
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
        let place = format!("All channels_{}", summary.guild_name);
        fetcher.first_found = self.ask_first(place.clone(), opts.clone());
        let (kept, reading) = fetcher.server(targets, &mut summary, &opts.range, &limits, since).await;
        if reading.refused {
            return self.nothing(REFUSED.into(), &[], false).not_ok();
        }
        if let Some(author) = &mut opts.author {
            author.learn_names(self.source, kept.iter().flat_map(|g| each(&g.messages))).await;
        }
        let all_kept: Vec<&Message> = kept.iter().flat_map(|g| each(&g.messages)).collect();
        let wanted = |m: &&Message| !opts.links || !m.links.is_empty();
        let groups: Vec<Group> = kept
            .iter()
            .map(|g| Group { target: &g.target, messages: each(&g.messages).filter(wanted).collect() })
            .filter(|g| !g.messages.is_empty())
            .collect();
        summary.kept = limits.kept_kind();
        summary.capped = reading.hit_cap.then_some(all_kept.len());
        let notes = summary.skipped_lines();
        if groups.is_empty() {
            let nothing = self.nothing(self.nothing_in_server(&opts, &reading, &summary), &notes, reading.cancelled);
            if let Some(why) = &reading.broken_off {
                self.progress.note(why);
            }
            if reading.cancelled {
                return nothing;
            }
            // "nothing" is only an answer for what was looked at
            let (unread, unlisted, cut_short) = left_out(&reading, &summary);
            return Outcome {
                ok: nothing.ok && unread + unlisted == 0 && !cut_short,
                unread,
                unlisted,
                cut_short,
                ..nothing
            };
        }

        self.progress.note(&self.searched_note(&opts, &summary, groups.len(), &notes));
        if let Some(why) = &reading.broken_off {
            self.progress.note(why);
        }
        let messages: Vec<&Message> = groups.iter().flat_map(|g| g.messages.iter().copied()).collect();
        let new = opts.since.is_some();
        let channels = format!("from {}", plural(groups.len(), "channel"));
        let what = match opts.kind() {
            ExportKind::Links => {
                let links = Links::of(&in_posted_order(&groups, self.source).await, self.source).await;
                let total = plural(links.total, if new { "new link" } else { "link" });
                format!("{total} {channels}{}", links.repeats_note())
            }
            ExportKind::Files => {
                let files = files_summary(&messages, opts.file_types.as_ref(), self.source).await;
                format!("the list of {files} {channels}")
            }
            ExportKind::Messages => {
                format!("{} {channels}", plural(messages.len(), if new { "new message" } else { "message" }))
            }
        };
        let base = self.file_base(&place, &opts);
        let content = Content::Server(&summary, &groups);
        let (mut outcome, files_missing) = match self.save(&opts, &limits, &all_kept, &base, &what, content).await {
            Ok(saved) => saved,
            Err(e) => return self.failed(&e.to_string()),
        };
        (outcome.unread, outcome.unlisted, outcome.cut_short) = left_out(&reading, &summary);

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
        let remembered = self.remember(marks, &scope, &opts, &reading, files_missing, Some(mark));
        // (places without permission are tried again too, but that rarely changes)
        if remembered
            && (summary.failed.iter().any(|f| !f.lasting) || summary.unlisted.values().any(|lasting| !lasting))
        {
            self.progress.note(
                "What couldn't be read this time isn't forgotten: the next export with since_last goes back for it.",
            );
        }
        drop((messages, groups, all_kept));
        for group in kept {
            self.let_go(group.messages).await;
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

/// What a whole-server export doesn't have: how many channels couldn't be read, how many had threads that couldn't be
/// listed, and whether older messages are missing
fn left_out(reading: &Reading, summary: &Summary) -> (usize, usize, bool) {
    (summary.failed.len(), summary.unlisted.len(), reading.cancelled || reading.broken_off.is_some())
}

fn list_of(kind: ExportKind) -> List {
    match kind {
        ExportKind::Messages => List::Messages,
        ExportKind::Links => List::Links,
        ExportKind::Files => List::Files,
    }
}
