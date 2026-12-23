// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! One export from the press to "Saved": reading, writing, remembering.

use crate::discord::Discord;
use crate::host::{Host, HostClock, HostFolder};
use crate::progress::{Panel, Report, Shown};
use crate::remembered::{self, Place};
use crate::saving::{Saving, WHERE_IT_IS};
use chat_exporter_core::context::plain_channel_name;
use chat_exporter_core::engine::AsyncSource;
use chat_exporter_core::export::{AsyncExporter, Format, Settings};
use chat_exporter_core::fetch::{FetchError, Refusal};
use chat_exporter_core::marks::Marks;
use chat_exporter_core::model::Channel;
use chat_exporter_core::request::{Known, Request};
use chat_exporter_core::source::Progress;
use chat_exporter_core::time::Locale;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

const MIN_DELAY_MS: u32 = 100;
const MAX_DELAY_MS: u32 = 60_000;
const CATEGORY: i64 = 4;
/// forums and media channels only have posts, which are threads
const ONLY_POSTS: [i64; 2] = [15, 16];

/// A normal export counts as soon as all its messages are saved
const FILES_STAY_MISSING: &str = "All messages are saved, so this counts as your last export, although files are missing. since_last won't bring those: export everything again to get them.";

/// The settings page
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub format: Format,
    pub save_files: bool,
    pub ask_where: bool,
    pub open_folder: bool,
    /// 0 = all
    pub max_messages: f64,
    pub delay_ms: f64,
    pub embed_images: bool,
    pub skip_duplicate_files: bool,
    pub message_links: bool,
    /// "Dec 22" instead of "22 Dec"
    pub month_first: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            format: Format::Txt,
            save_files: true,
            ask_where: false,
            open_folder: true,
            max_messages: 0.0,
            delay_ms: 300.0,
            embed_images: true,
            skip_duplicate_files: false,
            message_links: false,
            month_first: false,
        }
    }
}

impl Options {
    pub fn locale(&self) -> Locale {
        if self.month_first {
            Locale::EnUs
        } else {
            Locale::EnGb
        }
    }

    fn delay(&self) -> u32 {
        // (a cast of a number that's no number gives 0)
        (self.delay_ms as u32).clamp(MIN_DELAY_MS, MAX_DELAY_MS)
    }

    pub fn for_core(&self) -> Settings {
        Settings {
            format: self.format,
            save_files: self.save_files,
            max_messages: Some(self.max_messages as usize).filter(|max| *max > 0),
            delay: Duration::from_millis(self.delay().into()),
            embed_images: self.embed_images,
            skip_duplicate_files: self.skip_duplicate_files,
            message_links: self.message_links,
            system_locale: self.locale(),
            discord_locale: self.locale(),
            keep_partial: true,
            ..Settings::default()
        }
    }
}

/// What to export
#[derive(Clone, Debug)]
pub struct Job {
    /// where it was asked for: the chat, or a server from its own menu
    pub place: Place,
    pub request: Request,
}

pub struct Ended {
    pub report: Report,
    /// can be opened
    pub folder: Option<Rc<dyn HostFolder>>,
}

impl Ended {
    fn failed(name: String, why: &str) -> Self {
        Self { report: Report::failed(name, why), folder: None }
    }
}

/// "#general", "SomeFriend", a thread's name
fn name_of(channel: &Channel, source: &Discord) -> String {
    let name = plain_channel_name(channel, source);
    if channel.guild_id.is_some() {
        format!("#{name}")
    } else {
        name
    }
}

fn why_not(e: FetchError) -> String {
    match e.kind {
        Refusal::Forbidden => "You can't open this channel, so there's nothing to export.".into(),
        Refusal::NotFound => "Discord says this channel doesn't exist (anymore).".into(),
        Refusal::NoConnection => "Discord can't be reached. Nothing was saved.".into(),
        Refusal::Cancelled => "Export cancelled, nothing was saved.".into(),
        Refusal::Unsupported | Refusal::Other => e.message,
    }
}

/// Runs an export. Nothing in here blocks: Sunbird and other plugins go on meanwhile.
pub async fn run(host: &dyn Host, job: &Job, options: &Options, cancel: &Cell<bool>, draw: &dyn Fn(Panel)) -> Ended {
    let settings = options.for_core();
    let shown = Shown::new(host, cancel, draw, "this chat");
    let Some(user) = host.current_user() else {
        return Ended::failed("Export".into(), "Discord isn't signed in yet. Try again in a moment.");
    };
    let wants_names = job.request.format.unwrap_or(options.format) == Format::Html;
    let source = Discord::new(host, &shown, user, options.delay(), wants_names);
    let storage = Saving::new(host, &shown, options.ask_where);
    let clock = HostClock(host);
    let exporter =
        AsyncExporter { source: &source, progress: &shown, storage: &storage, clock: &clock, settings: &settings };

    // what is it?
    let fetcher = exporter.fetcher();
    let channel = match &job.place {
        Place::Server(id) => Channel { guild_id: Some(id.clone()), ..Channel::default() },
        Place::Chat(id) => match fetcher.ask(|| source.thread(id)).await {
            Ok(channel) => channel,
            Err(e) => return Ended::failed(shown.name(), &why_not(e)),
        },
    };
    let whole_server = channel.guild_id.clone().filter(|_| job.request.all_channels);
    if whole_server.is_none() && channel.kind == CATEGORY {
        return Ended::failed(shown.name(), "That's a category. Pick one of the channels in it.");
    }
    if whole_server.is_none() && ONLY_POSTS.contains(&channel.kind) {
        let why = "This channel only has posts. Open a post and type /exportchat there, or export all channels.";
        return Ended::failed(shown.name(), why);
    }
    for named in [
        match &channel.guild_id {
            Some(guild) => fetcher.ask(|| source.load_guild_name(guild)).await,
            None => Ok(()),
        },
        match &channel.parent_id {
            Some(parent) => fetcher.ask(|| source.load_channel_name(parent)).await,
            None => Ok(()),
        },
    ] {
        match named {
            // without a name the export has the id, or a general word
            Err(e) if matches!(e.kind, Refusal::NoConnection | Refusal::Cancelled) => {
                return Ended::failed(shown.name(), &why_not(e));
            }
            _ => {}
        }
    }
    let name = match &whole_server {
        Some(guild) => {
            use chat_exporter_core::source::Names;
            source.guild_name(guild).unwrap_or_else(|| "this server".into())
        }
        None => name_of(&channel, &source),
    };
    shown.rename(&name);

    // what does the user want of it?
    let loaded = remembered::load(host, user);
    let can_remember = loaded.is_some();
    let mut marks: Marks = loaded.unwrap_or_default();
    let known = Known { names: &source, clock: &clock, settings: &settings };
    let resolved = match job.request.resolve_with(&channel, &marks, &known) {
        Ok(resolved) => resolved,
        Err(why) => return Ended::failed(name, &why),
    };
    shown.note(&resolved.started);

    remembered::started(host, &name);
    let before = marks.clone();
    let outcome = match &whole_server {
        Some(guild) => exporter.server(guild, &resolved.options, &mut marks).await,
        None => exporter.chat(&channel, &resolved.options, &mut marks).await,
    };
    let mut remembered_it = true;
    if marks != before {
        if outcome.files_missing {
            shown.note(FILES_STAY_MISSING);
        }
        shown.say("Almost done...");
        remembered_it = can_remember && remembered::save(host, user, &marks).await;
        if !remembered_it {
            shown.note(
                "This export couldn't be remembered, so the next one with since_last starts where the one before it ended, or doesn't work.",
            );
        }
    }
    remembered::ended(host);

    let folder = storage.folder();
    if let Some(folder) = folder.as_ref().filter(|_| options.open_folder && outcome.saved.is_some()) {
        if folder.show().await.is_err() {
            shown.note(&format!("The folder couldn't be opened. {WHERE_IT_IS}"));
        }
    }
    Ended { report: Report::of(name, &outcome, shown.notes(), remembered_it), folder }
}
