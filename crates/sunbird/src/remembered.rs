// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What the plugin keeps between restarts: where exports ended (for since_last), and whether one was cut off.

use crate::host::Host;
use chat_exporter_core::context::ExportKind;
use chat_exporter_core::marks::{guild_scope, ExportMark, Marks};
use chat_exporter_core::source::Names;
use serde::{Deserialize, Serialize};

const RUNNING: &str = "running";
/// Sunbird tells that something couldn't be saved only when the next thing is, and needs a moment to find out
const LOOK_AGAIN_MS: u32 = 1000;

/// Two accounts see different channels, so each has its own
fn key(user: u64) -> String {
    format!("marks:{user}")
}

/// None when there is something that can't be read. It stays as it is then, nothing is saved over it.
pub fn load(host: &dyn Host, user: u64) -> Option<Marks> {
    match host.stored(&key(user)) {
        None => Some(Marks::default()),
        Some(text) => serde_json::from_str(&text).ok(),
    }
}

/// False when it couldn't be saved
pub async fn save(host: &dyn Host, user: u64, marks: &Marks) -> bool {
    let Ok(text) = serde_json::to_string(marks) else { return false };
    if !host.store(&key(user), &text) {
        return false;
    }
    host.sleep(LOOK_AGAIN_MS).await;
    host.store(&key(user), &text)
}

/// A chat or a whole server
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Chat(String),
    Server(String),
}

impl Place {
    fn scope(&self) -> String {
        match self {
            Self::Chat(id) => id.clone(),
            Self::Server(id) => guild_scope(id),
        }
    }
}

struct NoNames;
impl Names for NoNames {}

/// The last export of everyone's messages here (or of a part of them), if there was one
pub fn last_export(marks: &Marks, place: &Place) -> Option<ExportMark> {
    marks.find(&place.scope(), None, ExportKind::Messages, None, &NoNames).map(|since| since.mark)
}

// ---------- exports that were cut off ----------
#[derive(Serialize, Deserialize)]
struct Running {
    name: String,
}

/// An export starts. If it never comes to `ended` (Discord closed, crashed, plugin updated), the next start tells.
pub fn started(host: &dyn Host, name: &str) {
    if let Ok(json) = serde_json::to_string(&Running { name: name.into() }) {
        // not being able to tell this later is no reason not to export
        let _ = host.store(RUNNING, &json);
    }
}

pub fn ended(host: &dyn Host) {
    host.forget(RUNNING);
}

/// The export that was cut off last time, told once
pub fn cut_off(host: &dyn Host) -> Option<String> {
    let text = host.stored(RUNNING)?;
    host.forget(RUNNING);
    let running: Running = serde_json::from_str(&text).ok()?;
    Some(running.name)
}
