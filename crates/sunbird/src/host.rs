// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What the plugin needs from Sunbird. The real one is in plugin.rs; tests put a made-up Discord behind it.

use chat_exporter_core::engine::Later;
use chat_exporter_core::time::Clock;

/// Why a request to Discord got no answer
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoAnswer {
    /// Discord isn't signed in (yet), or the connection failed
    Unreachable,
    /// Sunbird refuses this address
    BadPath,
}

/// An answer from Discord's file servers
#[derive(Clone, Debug, Default)]
pub struct Piece {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Why a piece of a file didn't come
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoPiece {
    /// more than Sunbird hands over at once (64 MB)
    TooLarge,
    Timeout,
    /// Sunbird refuses the address, or the server sent the request on to one that isn't allowed
    Refused,
    Other(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoFile {
    Exists,
    BadName,
    /// couldn't be written; Sunbird doesn't say why
    Disk,
    /// the window for it couldn't be shown
    Dialog,
    NotHere,
}

pub trait HostFile {
    /// the name it really got
    fn name(&self) -> String;
    fn write(&self, data: Vec<u8>) -> Later<'_, Result<(), NoFile>>;
}

pub trait HostFolder {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, NoFile>;
    /// opens it in Explorer (Finder...)
    fn show(&self) -> Later<'_, Result<(), NoFile>>;
}

pub trait Host {
    fn now(&self) -> u64;
    fn local_offset(&self, at: u64) -> Option<i32>;
    /// the account in front, which requests go out as
    fn current_user(&self) -> Option<u64>;
    fn sleep(&self, ms: u32) -> Later<'_, ()>;
    /// Is there hardly any memory left for this plugin?
    fn memory_full(&self) -> bool;
    /// Asks Discord's API: status and text
    fn get(&self, path: String) -> Later<'_, Result<(u16, String), NoAnswer>>;
    /// Asks a file server for the bytes from..to (to not included)
    fn fetch(&self, url: String, from: u64, to: u64) -> Later<'_, Result<Piece, NoPiece>>;
    /// a new folder for one export
    fn new_folder(&self) -> Result<Box<dyn HostFolder>, NoFile>;
    /// shows a Save window; None when the user closed it
    fn save_as(&self, name: String) -> Later<'_, Result<Option<Box<dyn HostFile>>, NoFile>>;
    // ---- a small store that survives restarts ----
    fn stored(&self, key: &str) -> Option<String>;
    /// False when it couldn't be saved. Sunbird only finds that out later and tells it at the next call.
    fn store(&self, key: &str, json: &str) -> bool;
    fn forget(&self, key: &str);
}

/// The user's clock
pub struct HostClock<'a>(pub &'a dyn Host);

impl Clock for HostClock<'_> {
    fn now_ms(&self) -> i64 {
        self.0.now() as i64
    }
    fn offset_seconds(&self, utc_ms: i64) -> i32 {
        // moments before 1970 only come from odd dates somebody typed
        self.0.local_offset(utc_ms.max(0) as u64).unwrap_or(0)
    }
}
