// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Remembering where exports ended, so `since_last` can carry on from there. The JSON is the same as the
//! original plugin's saved data, so existing marks can be taken along. Keeping it safe is the host's job.

use crate::context::{ExportKind, Who};
use crate::file_types::FileTypes;
use crate::source::Names;
use crate::time::cmp_id;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::BTreeMap;

const EVERYONE: &str = "everyone";
/// in [`ExportMark::threads_behind`]: threads of any channel
pub const ALL_THREADS: &str = "*";

/// channel or thread id -> message id
pub type Points = BTreeMap<String, String>;

/// Where an export ended
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportMark {
    /// everything up to and including this message id was covered
    pub up_to_id: String,
    /// whole-server exports: channels and threads with their own point (mostly ones covered further than that)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<Points>,
    /// whole-server exports: channels and threads that couldn't be read, and where they were covered before
    /// ("0" = never). The next export goes back there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub behind: Points,
    /// The same for threads that couldn't even be listed: by the channel they're in, or [`ALL_THREADS`] when the
    /// server's list of active threads was missing. Threads that were read anyway have their own point in `channels`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub threads_behind: Points,
    /// whole-server exports: active private threads that were looked at. Once archived they're in no list, so the
    /// next export asks for them by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub private_threads: Vec<String>,
    /// when that export ran (ms since 1970)
    pub at: i64,
    /// where it was saved, for messages
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// how many messages it saved
    pub count: usize,
    /// exports of certain people's messages: their names
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// whatever another version saved in here that this one doesn't know: written back as it was
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

fn lowest<'a>(ids: impl IntoIterator<Item = &'a String>) -> Option<&'a String> {
    ids.into_iter().min_by(|a, b| cmp_id(a, b))
}

impl ExportMark {
    /// Up to where this export covered the threads of a channel that it didn't read one by one
    pub fn threads_covered_to(&self, parent_id: &str) -> &str {
        let missed = [parent_id, ALL_THREADS].into_iter().filter_map(|id| self.threads_behind.get(id));
        lowest(missed.chain([&self.up_to_id])).unwrap_or(&self.up_to_id)
    }

    /// Up to where this export covered a channel, or a thread of the channel `thread_of`
    pub fn covered_to(&self, id: &str, thread_of: Option<&str>) -> &str {
        let own = self.behind.get(id).or_else(|| self.channels.as_ref()?.get(id));
        match (own, thread_of) {
            (Some(point), _) => point,
            (None, Some(parent)) => self.threads_covered_to(parent),
            (None, None) => &self.up_to_id,
        }
    }
}

/// The earlier export that "since last export" carries on from
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Since {
    pub mark: ExportMark,
    /// set when that export only had a part of what the new one wants: "fox's messages" or "images files"
    pub only_had: Option<String>,
}

/// "(channel id or guild:id)|(everyone, a user id, or id1+id2)" -> where the last export of that ended.
/// Links-only and files-only exports keep their own, with "links|" or "files|" in the middle: they don't save
/// the messages, so a normal since_last must not carry on from them. Files-only exports with file types have those
/// at the end: "...|files|(who)|images".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Marks(pub BTreeMap<String, ExportMark>);

/// What a whole-server export is remembered under, instead of a channel id
pub fn guild_scope(guild_id: &str) -> String {
    format!("guild:{guild_id}")
}

fn prefix(scope: &str, kind: ExportKind) -> String {
    match kind {
        ExportKind::Messages => format!("{scope}|"),
        _ => format!("{scope}|{}|", kind.name()),
    }
}

pub fn mark_key(scope: &str, author: Option<&Who>, kind: ExportKind, types: Option<&FileTypes>) -> String {
    let who = author.map_or_else(|| EVERYONE.to_string(), Who::key);
    let types = types.filter(|_| kind == ExportKind::Files).map(|t| {
        let mut words: Vec<&str> = t.label.split(", ").collect();
        words.sort_unstable();
        format!("|{}", words.join(", "))
    });
    prefix(scope, kind) + &who + &types.unwrap_or_default()
}

impl Marks {
    /// Remembers where an export ended. Only ever moves forward, so exporting an old date range doesn't rewind it
    /// (then false).
    pub fn remember(&mut self, key: String, mut mark: ExportMark) -> bool {
        if let Some(old) = self.0.get(&key) {
            match cmp_id(&mark.up_to_id, &old.up_to_id) {
                Ordering::Less => return false,
                // (a whole-server export can end at the same message and still have caught up on something)
                Ordering::Equal if mark.channels.is_none() => return false,
                _ => {}
            }
            if let (Some(old), Some(new)) = (&old.channels, &mut mark.channels) {
                for (id, up_to) in old {
                    let further = new.get(id).unwrap_or(&mark.up_to_id);
                    if cmp_id(up_to, further) == Ordering::Greater && cmp_id(up_to, &mark.up_to_id) == Ordering::Greater
                    {
                        new.insert(id.clone(), up_to.clone());
                    }
                }
            }
            // something another version keeps in here could be about messages that are still missing: don't drop it
            for (field, value) in &old.other {
                mark.other.entry(field.clone()).or_insert_with(|| value.clone());
            }
        }
        self.0.insert(key, mark);
        true
    }

    /// Where to carry on: the latest export here that had these messages (everyone's; for certain people, theirs or
    /// everyone's; for some file types, one of those or of all files; whichever went furthest). Without one, the
    /// latest export of a part of it.
    pub fn find(
        &self,
        scope: &str,
        author: Option<&Who>,
        kind: ExportKind,
        types: Option<&FileTypes>,
        names: &dyn Names,
    ) -> Option<Since> {
        let further = |a: &ExportMark, b: &ExportMark| cmp_id(&a.up_to_id, &b.up_to_id).then(a.at.cmp(&b.at));
        let keys = [(None, None), (None, types), (author, None), (author, types)];
        let covering = keys.into_iter().filter_map(|(who, types)| self.0.get(&mark_key(scope, who, kind, types)));
        if let Some(mark) = covering.max_by(|a, b| further(a, b)) {
            return Some(Since { mark: mark.clone(), only_had: None });
        }

        let start = prefix(scope, kind);
        let is_other_kind =
            |rest: &str| kind == ExportKind::Messages && (rest.starts_with("links|") || rest.starts_with("files|"));
        let (rest, mark) = self
            .0
            .iter()
            .filter_map(|(key, mark)| Some((key.strip_prefix(&start)?, mark)))
            .filter(|(rest, _)| !is_other_kind(rest))
            .max_by(|(_, a), (_, b)| further(a, b))?;
        let (who, types) = rest.split_once('|').map_or((rest, None), |(who, types)| (who, Some(types)));
        let whose = if who == EVERYONE {
            String::new()
        } else {
            let name = names.user(who).and_then(|u| u.username).or_else(|| mark.name.clone());
            format!("{}'s ", name.as_deref().unwrap_or(who))
        };
        let what = types.map_or_else(|| "messages".to_string(), |types| format!("{types} files"));
        Some(Since { mark: mark.clone(), only_had: Some(whose + &what) })
    }
}
