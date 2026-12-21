// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Remembering where exports ended, so `since_last` can carry on from there. The JSON is the same as the
//! original plugin's saved data, so existing marks can be taken along. Keeping it safe is the host's job.

use crate::context::{ExportKind, Who};
use crate::source::Names;
use crate::time::cmp_id;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeMap;

const EVERYONE: &str = "everyone";

/// Where an export ended
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportMark {
    /// everything up to and including this message id was covered
    pub up_to_id: String,
    /// whole-server exports: channels and threads that were covered further than that
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<BTreeMap<String, String>>,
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
}

/// The earlier export that "since last export" carries on from
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Since {
    pub mark: ExportMark,
    /// set when that export only had these people's messages and the new one is for everyone or someone else
    pub only_from: Option<String>,
}

/// "(channel id or guild:id)|(everyone, a user id, or id1+id2)" -> where the last export of that ended.
/// Links-only and files-only exports keep their own, with "links|" or "files|" in the middle: they don't save
/// the messages, so a normal since_last must not carry on from them.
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

pub fn mark_key(scope: &str, author: Option<&Who>, kind: ExportKind) -> String {
    prefix(scope, kind) + &author.map_or_else(|| EVERYONE.to_string(), Who::key)
}

impl Marks {
    /// Remembers where an export ended. Only ever moves forward, so exporting an old date range doesn't rewind it.
    pub fn remember(&mut self, key: String, mut mark: ExportMark) {
        if let Some(old) = self.0.get(&key) {
            if cmp_id(&mark.up_to_id, &old.up_to_id) != Ordering::Greater {
                return;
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
        }
        self.0.insert(key, mark);
    }

    /// Where to carry on: the latest export here that had these messages (everyone's; for certain people, theirs or
    /// everyone's, whichever went further). Without one, the latest export of anyone's messages here.
    pub fn find(&self, scope: &str, author: Option<&Who>, kind: ExportKind, names: &dyn Names) -> Option<Since> {
        let everyone = self.0.get(&mark_key(scope, None, kind));
        let own = author.and_then(|a| self.0.get(&mark_key(scope, Some(a), kind)));
        let further = match (everyone, own) {
            (Some(e), Some(o)) if cmp_id(&o.up_to_id, &e.up_to_id) == Ordering::Greater => Some(o),
            (e, o) => e.or(o),
        };
        if let Some(mark) = further {
            return Some(Since { mark: mark.clone(), only_from: None });
        }

        let start = prefix(scope, kind);
        let is_other_kind =
            |who: &str| kind == ExportKind::Messages && (who.starts_with("links|") || who.starts_with("files|"));
        let (who, mark) = self
            .0
            .iter()
            .filter_map(|(key, mark)| Some((key.strip_prefix(&start)?, mark)))
            .filter(|(who, _)| !is_other_kind(who))
            .max_by(|(_, a), (_, b)| cmp_id(&a.up_to_id, &b.up_to_id).then(a.at.cmp(&b.at)))?;
        let name = names.user(who).and_then(|u| u.username).or_else(|| mark.name.clone());
        Some(Since { mark: mark.clone(), only_from: Some(name.unwrap_or_else(|| who.to_string())) })
    }
}
