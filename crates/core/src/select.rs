// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Which messages and files an export keeps, and how it counts them.

use crate::context::{from_who, Who};
use crate::file_types::FileTypes;
use crate::model::{Attachment, Message};
use crate::names::{unique_zip_name, zip_name_for};
use crate::text::{count, fmt_size, plural};
use crate::time::{cmp_id, parse_iso, Clock};
use std::collections::{HashMap, HashSet};

/// How far back to read and which messages to keep
#[derive(Clone, Debug, Default)]
pub struct Limits {
    /// keep only these people's messages
    pub author: Option<Who>,
    /// the oldest message id allowed (since the last export)
    pub min_id: Option<String>,
    /// at most this many messages, the newest ones; None = all
    pub max: Option<usize>,
    /// keep only messages with links
    pub only_links: bool,
    /// ... and the ones with files too (a links export with a zip)
    pub with_files: bool,
    /// keep only messages with files
    pub only_files: bool,
    /// which files count; all of them when None
    pub file_types: Option<FileTypes>,
    /// the oldest point the export can reach, for the progress: the chat's or server's creation
    pub start_ms: Option<i64>,
    /// keep Discord's original JSON of every message (JSON exports need it, others save the memory)
    pub keep_raw: bool,
}

/// The files in a message that an export wants, or all of them
pub fn wanted_files<'m>(m: &'m Message, types: Option<&'m FileTypes>) -> impl Iterator<Item = &'m Attachment> {
    m.files().iter().filter(move |a| types.is_none_or(|t| t.matches(a)))
}

impl Limits {
    /// Discord can't filter by person or links, so every message is read and this decides
    pub fn keeps(&self, m: &Message) -> bool {
        let has_files = || wanted_files(m, self.file_types.as_ref()).next().is_some();
        self.author.as_ref().is_none_or(|a| a.has(m.author_id()))
            && (!self.only_links || !m.links.is_empty() || (self.with_files && has_files()))
            && (!self.only_files || has_files())
    }

    /// is anything filtered out at all?
    pub fn filters(&self) -> bool {
        self.author.is_some() || self.only_links || self.only_files
    }

    /// "messages", "messages with links", ...
    pub fn kept_kind(&self) -> &'static str {
        match (self.only_links, self.with_files, self.only_files) {
            (true, true, _) => "messages with links or files",
            (true, false, _) => "messages with links",
            (false, _, true) => "messages with files",
            _ => "messages",
        }
    }

    /// "12", "12 with links from bob"
    pub fn kept_text(&self, n: usize) -> String {
        let kind = self.kept_kind().trim_start_matches("messages");
        format!("{}{kind}{}", count(n), from_who(self.author.as_ref()))
    }
}

// ---------- counting ----------
/// How many links, and the different ones in the order they were first posted
pub fn link_stats<'m>(messages: &[&'m Message]) -> (usize, Vec<&'m str>) {
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    let mut total = 0;
    for url in messages.iter().flat_map(|m| &m.links) {
        total += 1;
        if seen.insert(url.as_str()) {
            unique.push(url.as_str());
        }
    }
    (total, unique)
}

/// " (1,653 different, 1,983 repeats)": a link posted again counts every time, so this says how many are different
pub fn repeats_note(messages: &[&Message]) -> String {
    let (total, unique) = link_stats(messages);
    match total - unique.len() {
        0 => String::new(),
        repeats => format!(" ({} different, {})", count(unique.len()), plural(repeats, "repeat")),
    }
}

/// "12 links in 10 messages"
pub fn links_in(messages: &[&Message]) -> String {
    format!("{} in {}", plural(link_stats(messages).0, "link"), plural(messages.len(), "message"))
}

/// "12 links in 10 messages (8 different, 4 repeats)"
pub fn links_summary(messages: &[&Message]) -> String {
    format!("{}{}", links_in(messages), repeats_note(messages))
}

/// "12 files (34.5 MB) in 10 messages"
pub fn files_summary(messages: &[&Message], types: Option<&FileTypes>) -> String {
    let (mut n, mut bytes) = (0, 0u64);
    for a in messages.iter().flat_map(|m| wanted_files(m, types)) {
        n += 1;
        bytes = bytes.saturating_add(a.size);
    }
    format!("{} ({}) in {}", plural(n, "file"), fmt_size(bytes), plural(messages.len(), "message"))
}

/// Messages of several channels in the order they were posted
pub fn in_posted_order<'m>(messages: impl Iterator<Item = &'m Message>) -> Vec<&'m Message> {
    let mut all: Vec<&Message> = messages.collect();
    all.sort_by(|a, b| cmp_id(&a.id, &b.id));
    all
}

// ---------- the files for the zip ----------
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedFile {
    pub url: String,
    /// its name inside the zip
    pub name: String,
    pub original: String,
    pub size: u64,
    /// when it was sent
    pub at: i64,
    pub author: String,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub files: Vec<PlannedFile>,
    /// attachment id -> name in the zip
    pub saved_as: HashMap<String, String>,
    pub duplicates: usize,
}

impl Plan {
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().fold(0, |sum, f| sum.saturating_add(f.size))
    }
}

/// Every wanted file of the messages, in their order, with the name it gets in the zip.
/// skip_duplicates: a file with the same name and size as an earlier one isn't fetched again but points to that one.
pub fn plan_files(messages: &[&Message], types: Option<&FileTypes>, skip_duplicates: bool, clock: &dyn Clock) -> Plan {
    let mut plan = Plan::default();
    let mut taken = HashSet::new();
    let mut seen: HashMap<(String, u64), String> = HashMap::new();
    for m in messages {
        for a in wanted_files(m, types) {
            let Some(url) = a.url.as_ref().filter(|u| !u.is_empty()) else { continue };
            if a.id.is_empty() || plan.saved_as.contains_key(&a.id) {
                continue; // a forwarded file can show up twice
            }
            let original = a.filename.clone().unwrap_or_else(|| "file".to_string());
            let same = (original.to_lowercase(), a.size);
            if let Some(name) = seen.get(&same).filter(|_| skip_duplicates) {
                plan.saved_as.insert(a.id.clone(), name.clone());
                plan.duplicates += 1;
                continue;
            }
            let at = parse_iso(&m.timestamp).unwrap_or_else(|| clock.now_ms());
            let author = m.username().unwrap_or("unknown").to_string();
            let name = unique_zip_name(&zip_name_for(clock, at, &author, &original), &mut taken);
            plan.saved_as.insert(a.id.clone(), name.clone());
            seen.insert(same, name.clone());
            plan.files.push(PlannedFile { url: url.clone(), name, original, size: a.size, at, author });
        }
    }
    plan
}
