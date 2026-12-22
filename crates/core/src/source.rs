// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! The places where a client plugs in: where messages and files come from ([`Source`], with [`Names`] for
//! looking up people and channels), and who watches the export and may stop it ([`Progress`]).
//! Nothing in this crate knows how to reach Discord. There are no tokens and no requests in here.

use crate::model::{Channel, Message, User};
use std::io::Read;
use std::time::Duration;

/// Names for ids. Everything is optional: without it an export shows the id or a general word instead.
pub trait Names {
    fn user(&self, _id: &str) -> Option<User> {
        None
    }
    fn channel_name(&self, _id: &str) -> Option<String> {
        None
    }
    fn role_name(&self, _guild_id: &str, _role_id: &str) -> Option<String> {
        None
    }
    fn guild_name(&self, _id: &str) -> Option<String> {
        None
    }
}

/// Why a page or file didn't come
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceError {
    /// asked to slow down; tried again after this long
    RateLimited { retry_after_ms: u64 },
    /// not allowed to see it
    Forbidden,
    /// refused with an HTTP status
    Http { status: u16, message: String },
    /// the connection failed or broke off
    Network(String),
    /// the client can't do this at all (a part of it changed or is missing); never tried again
    Unsupported(String),
}

/// One page of a channel's older threads
#[derive(Clone, Debug, Default)]
pub struct ThreadPage {
    pub threads: Vec<Channel>,
    pub has_more: bool,
}

/// Where messages and files come from. A client, or a tool that reads saved data, implements this.
/// All calls wait for their answer; the exporter makes one at a time. A client that must not block implements
/// [`crate::engine::AsyncSource`] instead.
pub trait Source: Names {
    /// Up to `limit` messages of a channel, newest first, all older than `before` when it's given
    fn messages(&self, channel_id: &str, before: Option<&str>, limit: usize) -> Result<Vec<Message>, SourceError>;

    /// The content of an uploaded file. A download that breaks off must end in an error, not just stop.
    fn open_file(&self, url: &str) -> Result<Box<dyn Read + '_>, SourceError>;

    /// Waits. The exporter decides how long (pauses between pages, rate limits); the host knows how to wait.
    fn wait(&self, how_long: Duration);

    // ---- only for exports of a whole server ----

    /// Every channel of a server, categories included
    fn server_channels(&self, _guild_id: &str) -> Result<Vec<Channel>, SourceError> {
        Err(SourceError::Unsupported("this client can't list a server's channels, so \"all channels\" doesn't work. Exporting one channel at a time still does".into()))
    }
    /// Can this channel and its history be read? None = can't tell, so it's just tried.
    fn can_read(&self, _channel: &Channel) -> Option<bool> {
        None
    }
    /// Threads of a channel the client already knows, private ones you're in included
    fn known_threads(&self, _channel_id: &str) -> Vec<Channel> {
        Vec::new()
    }
    /// The server's active threads, and the ids of the ones you joined. An empty list means there are none, and the
    /// export is remembered like that; a client that can't list them has to say so.
    fn active_threads(&self, _guild_id: &str) -> Result<(Vec<Channel>, Vec<String>), SourceError> {
        Err(SourceError::Unsupported("this client can't list them".into()))
    }
    /// Does the client list active threads for one channel at a time instead? Then `active_threads_in` is asked.
    fn lists_active_by_channel(&self) -> bool {
        false
    }
    /// One channel's active threads, and the ids of the ones you joined
    fn active_threads_in(&self, _channel_id: &str) -> Result<(Vec<Channel>, Vec<String>), SourceError> {
        Err(SourceError::Unsupported("this client can't list them".into()))
    }
    /// Older public threads of a channel, newest archived first, all archived before `before` when it's given
    fn archived_threads(&self, _channel_id: &str, _before: Option<&str>) -> Result<ThreadPage, SourceError> {
        Err(SourceError::Unsupported("this client can't list them".into()))
    }
    /// One thread by its id, also when it's archived or private; HTTP 404 when it was deleted
    fn thread(&self, _id: &str) -> Result<Channel, SourceError> {
        Err(SourceError::Unsupported("this client can't look up a single thread".into()))
    }
}

/// Who follows the export: a progress bar, a console, or nobody
pub trait Progress {
    /// how far it is: 0 to 1, or None when that can't be told yet
    fn update(&self, _fraction: Option<f64>, _text: &str) {}
    /// something worth telling the user (`code` is marked with backticks)
    fn note(&self, _text: &str) {}
    /// the last request didn't work, the next try is number `_attempt` of `_of`
    fn trying_again(&self, _attempt: u64, _of: u64) {}
    /// this many files are fetched now, about this big together
    fn downloading(&self, _files: usize, _bytes: u64) {}
    /// asked often; true stops the export, which then saves what it has
    fn cancelled(&self) -> bool {
        false
    }
}

/// Nobody watches
pub struct Quiet;

impl Progress for Quiet {}
