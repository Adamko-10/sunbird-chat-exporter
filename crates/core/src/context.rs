// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What the writers share: what an export covers, and the names and titles in its header.

use crate::date_range::DateRange;
use crate::engine::{breathe, AsyncSource};
use crate::file_types::FileTypes;
use crate::model::{Channel, LastMessage, Message, Recipient};
use crate::source::Names;
use crate::text::{count_of, filled};
use crate::time::{cmp_id, ms_to_snowflake, snowflake_to_ms, Clock, Locale};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Clocks don't always run evenly, so this much is left between "it was there" and "it wasn't yet"
const CLOCK_SLACK_MS: i64 = 1000;

/// How things are written down: time zone, language, names, pictures
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub clock: &'a dyn Clock,
    pub names: &'a dyn Names,
    /// the computer's language: message dates in HTML
    pub system_locale: Locale,
    /// Discord's language: typed dates, date ranges and notes
    pub discord_locale: Locale,
    /// HTML: show pictures and videos inline
    pub embed_images: bool,
}

/// Whose messages: one person, or several together
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub ids: Vec<String>,
    /// "name1, name2"
    pub name: String,
}

impl Who {
    /// None without any ids. Someone given twice counts once.
    pub fn new(ids: impl IntoIterator<Item = String>, names: &dyn Names) -> Option<Self> {
        let mut seen = HashSet::new();
        let ids: Vec<String> = ids.into_iter().filter(|id| !id.is_empty() && seen.insert(id.clone())).collect();
        if ids.is_empty() {
            return None;
        }
        let name = |id: &String| names.user(id).and_then(|u| u.username).unwrap_or_else(|| id.clone());
        let name = ids.iter().map(name).collect::<Vec<_>>().join(", ");
        Some(Self { ids, name })
    }

    /// "id1+id2", the same whatever order the people were given in
    pub fn key(&self) -> String {
        let mut ids = self.ids.clone();
        ids.sort();
        ids.join("+")
    }

    pub fn has(&self, id: Option<&str>) -> bool {
        id.is_some_and(|id| self.ids.iter().any(|i| i == id))
    }

    /// Someone the client hadn't loaded (left the server...) only had their id as a name so far;
    /// their messages know it
    pub async fn learn_names<'m>(
        &mut self,
        source: &dyn AsyncSource,
        messages: impl Iterator<Item = &'m Message> + Clone,
    ) {
        if !self.name.split(", ").any(|n| self.ids.iter().any(|id| id == n)) {
            return;
        }
        let mut found = Vec::new();
        for id in &self.ids {
            let mut name = source.user(id).and_then(|u| u.username);
            let mut messages = messages.clone();
            while name.is_none() {
                let Some(m) = messages.next() else { break };
                if m.author_id() == Some(id) {
                    name = m.username().map(str::to_string);
                    if name.is_none() {
                        break;
                    }
                }
                breathe(source).await;
            }
            found.push(name.unwrap_or_else(|| id.clone()));
        }
        self.name = found.join(", ");
    }
}

/// " from bob", or nothing for everyone
pub fn from_who(author: Option<&Who>) -> String {
    author.map(|a| format!(" from {}", a.name)).unwrap_or_default()
}

/// What an export is made of; each kind remembers its own "last export"
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExportKind {
    #[default]
    Messages,
    Links,
    Files,
}

impl ExportKind {
    /// "links", "files", or "" for a normal export
    pub fn name(self) -> &'static str {
        match self {
            Self::Messages => "",
            Self::Links => "links",
            Self::Files => "files",
        }
    }

    /// the same with a space after it, for the middle of a sentence
    pub fn word(self) -> &'static str {
        match self {
            Self::Messages => "",
            Self::Links => "links ",
            Self::Files => "files ",
        }
    }
}

/// One channel or thread of a whole-server export
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub id: String,
    /// "general", or "general / thread name" for threads and forum posts
    pub name: String,
    pub kind: i64,
    pub parent_id: Option<String>,
    /// lets old or empty channels be skipped
    pub last_message: LastMessage,
}

/// A channel that couldn't be read
#[derive(Clone, Debug, PartialEq)]
pub struct Failed {
    pub target: Target,
    pub why: String,
    /// no permission: trying again soon is unlikely to help
    pub lasting: bool,
}

/// What a whole-server export went through, for the notes and the file's header
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub guild_id: String,
    pub guild_name: String,
    pub searched: Vec<Target>,
    /// channels that can't be opened, skipped
    pub closed: Vec<Channel>,
    /// channels that failed while reading
    pub failed: Vec<Failed>,
    /// channels whose old threads were all listed (back to where that was needed); ALL_THREADS for the active ones
    pub listed: HashSet<String>,
    /// the same for lists that didn't load, and whether trying again soon is unlikely to help
    pub unlisted: BTreeMap<String, bool>,
    /// threads there was nothing to read in (nothing new, or deleted), so they aren't in `searched`
    pub settled: HashSet<String>,
    /// active private threads: once archived they're in no list, so the next export has to ask for them by id
    pub private_threads: Vec<String>,
    /// cancelled before all threads were found
    pub unfinished: bool,
    /// problems listing threads
    pub thread_notes: Vec<String>,
    /// set when "Max messages" cut the export short: how many were kept
    pub capped: Option<usize>,
    /// what was kept: "messages", or "messages with links" for a links export
    pub kept: &'static str,
    /// this computer's time right before the channels were listed, which comes before everything else
    pub started_at: i64,
    /// The newest message id that certainly belongs to a moment before that list was made. All messages up to here
    /// were already there, so no channel got one of them after it was dealt with.
    pub there_at_start: Option<String>,
}

/// One channel's messages, oldest first
pub struct Group<'a> {
    pub target: &'a Target,
    pub messages: Vec<&'a Message>,
}

impl Summary {
    /// This message was already there when the channels were listed
    pub(crate) fn was_there(&mut self, id: &str) {
        if self.there_at_start.as_ref().is_none_or(|newest| cmp_id(id, newest) == Ordering::Greater) {
            self.there_at_start = Some(id.to_string());
        }
    }

    /// This message is there now. It may have been posted after the channels were listed, but its id tells Discord's
    /// time, and only so much time has passed since then: that gives a moment before the list. This computer's clock
    /// may be wrong for that, as long as it runs.
    pub(crate) fn is_there(&mut self, id: &str, now: i64) {
        match now - self.started_at {
            0 => self.was_there(id),
            passed @ 1.. => {
                if let Some(at) = snowflake_to_ms(id) {
                    self.was_there(&ms_to_snowflake(at - passed - CLOCK_SLACK_MS));
                }
            }
            _ => {} // the clock was set back meanwhile, so nothing can be told
        }
    }

    /// What was left out and why, one line each
    pub fn skipped_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(n) = self.capped {
            let what = count_of(n, self.kept);
            lines.push(format!(
                "Stopped at {what} (your \"Max messages\" setting), so only the newest ones are in here."
            ));
        }
        if !self.closed.is_empty() {
            let s = if self.closed.len() == 1 { "" } else { "s" };
            lines.push(format!("Skipped {} channel{s} you can't open.", self.closed.len()));
        }
        lines.extend(self.failed.iter().map(|f| format!("Couldn't read #{}: {}.", f.target.name, f.why)));
        lines.extend(self.thread_notes.iter().map(|n| format!("Threads: {n}.")));
        lines
    }

    /// Channels and threads that were searched but gave nothing
    pub fn empty_targets(&self, groups: &[Group]) -> Vec<&Target> {
        let mut skip: HashSet<&str> = groups.iter().map(|g| g.target.id.as_str()).collect();
        skip.extend(self.failed.iter().map(|f| f.target.id.as_str()));
        self.searched.iter().filter(|t| !skip.contains(t.id.as_str())).collect()
    }

    /// "#general, #news", or None when nothing was empty
    pub fn empty_names(&self, groups: &[Group]) -> Option<String> {
        let names: Vec<String> = self.empty_targets(groups).iter().map(|t| format!("#{}", t.name)).collect();
        (!names.is_empty()).then(|| names.join(", "))
    }
}

/// What an export covers, shown in its header
#[derive(Clone, Debug, Default)]
pub struct ExportInfo {
    pub range: DateRange,
    pub author: Option<Who>,
    /// attachment id -> its name inside the files zip; None when there's no zip
    pub saved_as: Option<HashMap<String, String>>,
    /// a link to every message, to jump to it in Discord
    pub message_links: bool,
    pub file_types: Option<FileTypes>,
    /// when the export ran
    pub exported_at: i64,
}

impl ExportInfo {
    pub fn saved_name(&self, attachment_id: &str) -> Option<&str> {
        self.saved_as.as_ref()?.get(attachment_id).map(String::as_str)
    }
}

/// Opens the message in Discord (guild_id None for DMs)
pub fn message_url(guild_id: Option<&str>, channel_id: &str, message_id: &str) -> String {
    format!("https://discord.com/channels/{}/{channel_id}/{message_id}", guild_id.unwrap_or("@me"))
}

// ---------- names of chats ----------
/// The people in a DM: display name, else username, else id
fn recipient_names(channel: &Channel, names: &dyn Names) -> Vec<String> {
    let one = |r: &Recipient| {
        let (id, user) = match r {
            Recipient::Id(id) => (id, names.user(id)),
            Recipient::User(u) => (&u.id, Some((**u).clone())),
        };
        let name = user.and_then(|u| filled(&u.global_name).or(filled(&u.username)).map(str::to_string));
        name.unwrap_or_else(|| id.clone())
    };
    channel.recipients.iter().map(one).collect()
}

/// "My Server - general", a group's name, or "DM - SomeFriend"
pub fn channel_title(channel: &Channel, names: &dyn Names) -> String {
    let name = channel.name.as_deref().unwrap_or("");
    if let Some(guild) = &channel.guild_id {
        return format!("{} - {name}", names.guild_name(guild).as_deref().unwrap_or("Server"));
    }
    if !name.is_empty() {
        return name.to_string();
    }
    let people = recipient_names(channel, names);
    if people.is_empty() {
        "DM".to_string()
    } else {
        format!("DM - {}", people.join(", "))
    }
}

/// "My Server", or "Direct Messages" for DMs and group DMs
pub fn guild_label(channel: &Channel, names: &dyn Names) -> String {
    match &channel.guild_id {
        Some(guild) => names.guild_name(guild).unwrap_or_else(|| "Unknown server".to_string()),
        None => "Direct Messages".to_string(),
    }
}

/// Just the channel's own name: "general", "SomeFriend", a thread's name
pub fn plain_channel_name(channel: &Channel, names: &dyn Names) -> String {
    match filled(&channel.name) {
        Some(name) => name.to_string(),
        None if channel.guild_id.is_some() => String::new(),
        None => {
            Some(recipient_names(channel, names).join(", ")).filter(|n| !n.is_empty()).unwrap_or_else(|| "DM".into())
        }
    }
}

/// "announcements / some thread": the category or parent channel, then the name
pub fn hierarchical_name(channel: &Channel, names: &dyn Names) -> String {
    let own = plain_channel_name(channel, names);
    let parent = channel.parent_id.as_ref().and_then(|p| names.channel_name(p)).filter(|p| !p.is_empty());
    match parent {
        Some(parent) => format!("{parent} / {own}"),
        None => own,
    }
}
