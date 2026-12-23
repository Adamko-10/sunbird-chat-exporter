// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! The export itself waits without blocking, so a client that runs everything on one thread stays usable meanwhile.
//! Such a client implements [`AsyncSource`] and [`AsyncStorage`] and uses [`crate::export::AsyncExporter`].
//! The simpler [`Source`] and [`Storage`], whose calls wait on the spot, work through [`Waiting`]: every answer is
//! there at once, so [`now`] gets the result in one go.

use crate::model::{Channel, Message, User};
use crate::source::{Names, Progress, Source, SourceError, ThreadPage};
use crate::storage::{OutFile, Storage};
use std::future::{ready, Future};
use std::io::{self, Read, Write};
use std::pin::{pin, Pin};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

/// An answer that may come later
pub type Later<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// The active threads somewhere, and the ids of the ones you joined
pub type ActiveThreads = (Vec<Channel>, Vec<String>);

/// An answer that's already there
pub fn at_once<'a, T: 'a>(answer: T) -> Later<'a, T> {
    Box::pin(ready(answer))
}

/// The result of something that never really waits
pub fn now<T>(work: impl Future<Output = T>) -> T {
    match pin!(work).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => unreachable!("a source whose calls wait on the spot has no answer yet"),
    }
}

/// A file on its way in, piece by piece
pub trait Body {
    /// The next piece, or None at the end. A download that breaks off must end in an error, not just stop.
    fn next(&mut self) -> Later<'_, Result<Option<Vec<u8>>, SourceError>>;
    /// Can `next` be asked for the same piece again after an error? If not, the whole file is fetched again.
    fn resumes(&self) -> bool {
        false
    }
}

/// [`Source`], for clients that must not block. See there for what each call gives.
pub trait AsyncSource: Names {
    fn messages<'a>(
        &'a self,
        channel_id: &'a str,
        before: Option<&'a str>,
        limit: usize,
    ) -> Later<'a, Result<Vec<Message>, SourceError>>;
    fn open_file<'a>(&'a self, url: &'a str) -> Later<'a, Result<Box<dyn Body + 'a>, SourceError>>;
    /// Waits; may come back early once the user cancelled
    fn wait(&self, how_long: Duration) -> Later<'_, ()>;
    /// Asked after every message while the export computes: a pause, if others should have a turn now
    fn breathe(&self) -> Option<Later<'_, ()>> {
        None
    }
    /// Is there hardly any memory left? Asked after every page: reading stops then, and what's there is saved.
    fn memory_full(&self) -> bool {
        false
    }
    /// The messages are in, writing starts: the last chance to load names they mention
    fn load_names<'a>(&'a self, _guild_id: Option<&'a str>) -> Later<'a, ()> {
        at_once(())
    }

    fn server_channels<'a>(&'a self, guild_id: &'a str) -> Later<'a, Result<Vec<Channel>, SourceError>>;
    fn can_read(&self, _channel: &Channel) -> Option<bool> {
        None
    }
    fn known_threads(&self, _channel_id: &str) -> Vec<Channel> {
        Vec::new()
    }
    /// Are active threads listed for one channel at a time (`active_threads_in`) instead of the whole server?
    fn lists_active_by_channel(&self) -> bool {
        false
    }
    fn active_threads<'a>(&'a self, guild_id: &'a str) -> Later<'a, Result<ActiveThreads, SourceError>>;
    fn active_threads_in<'a>(&'a self, channel_id: &'a str) -> Later<'a, Result<ActiveThreads, SourceError>>;
    fn archived_threads<'a>(
        &'a self,
        channel_id: &'a str,
        before: Option<&'a str>,
    ) -> Later<'a, Result<ThreadPage, SourceError>>;
    fn thread<'a>(&'a self, id: &'a str) -> Later<'a, Result<Channel, SourceError>>;
}

/// Lets others have a turn if it's time for that
pub(crate) async fn breathe(source: &dyn AsyncSource) {
    if let Some(pause) = source.breathe() {
        pause.await;
    }
}

/// [`OutFile`], for clients that must not block
pub trait AsyncOutFile {
    fn append(&mut self, data: Vec<u8>) -> Later<'_, io::Result<()>>;
    /// Never asked of a storage that is `append_only`
    fn patch<'a>(&'a mut self, at: u64, data: &'a [u8]) -> Later<'a, io::Result<()>>;
    /// Never asked of a storage that is `append_only`
    fn truncate(&mut self, len: u64) -> Later<'_, io::Result<()>>;
    fn finish(&mut self) -> Later<'_, io::Result<()>>;
}

pub struct AsyncCreated {
    /// the name it really got
    pub name: String,
    pub file: Box<dyn AsyncOutFile>,
}

/// [`Storage`], for clients that must not block
pub trait AsyncStorage {
    fn create<'a>(&'a self, name: &'a str) -> Later<'a, io::Result<AsyncCreated>>;
    fn remove<'a>(&'a self, name: &'a str) -> Later<'a, ()>;
    /// Files can only be added to: nothing already written can be changed or cut off
    fn append_only(&self) -> bool {
        false
    }
    /// Does the user pick a place for every export? Then `ask` comes as soon as there's something to save, while
    /// they are still there.
    fn asks(&self) -> bool {
        false
    }
    /// Asks where to save; false when the user changed their mind. The next `create` uses that place.
    fn ask<'a>(&'a self, _name: &'a str) -> Later<'a, io::Result<bool>> {
        at_once(Ok(true))
    }
    fn free_space(&self) -> Option<u64> {
        None
    }
    fn shown_as(&self, name: &str) -> String {
        name.to_string()
    }
}

impl<T: AsyncStorage + ?Sized> AsyncStorage for &T {
    fn create<'a>(&'a self, name: &'a str) -> Later<'a, io::Result<AsyncCreated>> {
        (**self).create(name)
    }
    fn remove<'a>(&'a self, name: &'a str) -> Later<'a, ()> {
        (**self).remove(name)
    }
    fn append_only(&self) -> bool {
        (**self).append_only()
    }
    fn asks(&self) -> bool {
        (**self).asks()
    }
    fn ask<'a>(&'a self, name: &'a str) -> Later<'a, io::Result<bool>> {
        (**self).ask(name)
    }
    fn free_space(&self) -> Option<u64> {
        (**self).free_space()
    }
    fn shown_as(&self, name: &str) -> String {
        (**self).shown_as(name)
    }
}

// ---------- the text of an export on its way out ----------
/// how much text is collected before it's written
const WRITE_BUFFER: usize = 256 * 1024;
/// writing tells how far it is every so many messages (small exports are done before anyone could read it)
const TELL_EVERY: usize = 2000;

/// Where the writers put their text. They write as if it was memory and call `breathe` after every message; that
/// saves what has piled up and gives others a turn.
pub struct Sink<'a> {
    buffer: Vec<u8>,
    file: Box<dyn AsyncOutFile>,
    source: &'a dyn AsyncSource,
    progress: &'a dyn Progress,
    /// messages written, and how many there will be
    written: usize,
    total: usize,
}

impl<'a> Sink<'a> {
    pub fn new(
        file: Box<dyn AsyncOutFile>,
        source: &'a dyn AsyncSource,
        progress: &'a dyn Progress,
        total: usize,
    ) -> Self {
        let buffer = Vec::with_capacity(WRITE_BUFFER + WRITE_BUFFER / 8);
        Self { buffer, file, source, progress, written: 0, total }
    }

    pub async fn breathe(&mut self) -> io::Result<()> {
        self.written += 1;
        if self.written.is_multiple_of(TELL_EVERY) {
            let done = self.written as f64 / self.total.max(self.written) as f64;
            self.progress.update(Some(done), "Writing the file...");
        }
        if self.buffer.len() >= WRITE_BUFFER {
            self.save().await?;
        }
        breathe(self.source).await;
        Ok(())
    }

    async fn save(&mut self) -> io::Result<()> {
        let next = Vec::with_capacity(self.buffer.capacity());
        self.file.append(std::mem::replace(&mut self.buffer, next)).await
    }

    /// Saves the rest. The file is only whole when this went well.
    pub async fn finish(mut self) -> io::Result<()> {
        self.save().await?;
        self.file.finish().await
    }
}

impl Write for Sink<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// ---------- the simple traits, seen as async ones ----------
const CHUNK: usize = 64 * 1024;

/// A [`Source`] or [`Storage`] whose calls wait on the spot
#[derive(Clone, Copy)]
pub struct Waiting<T>(pub T);

impl Names for Waiting<&dyn Source> {
    fn user(&self, id: &str) -> Option<User> {
        self.0.user(id)
    }
    fn channel_name(&self, id: &str) -> Option<String> {
        self.0.channel_name(id)
    }
    fn role_name(&self, guild_id: &str, role_id: &str) -> Option<String> {
        self.0.role_name(guild_id, role_id)
    }
    fn guild_name(&self, id: &str) -> Option<String> {
        self.0.guild_name(id)
    }
}

impl AsyncSource for Waiting<&dyn Source> {
    fn messages<'a>(
        &'a self,
        channel_id: &'a str,
        before: Option<&'a str>,
        limit: usize,
    ) -> Later<'a, Result<Vec<Message>, SourceError>> {
        at_once(self.0.messages(channel_id, before, limit))
    }
    fn open_file<'a>(&'a self, url: &'a str) -> Later<'a, Result<Box<dyn Body + 'a>, SourceError>> {
        at_once(self.0.open_file(url).map(|body| Box::new(Waiting(body)) as Box<dyn Body>))
    }
    fn wait(&self, how_long: Duration) -> Later<'_, ()> {
        self.0.wait(how_long);
        at_once(())
    }
    fn server_channels<'a>(&'a self, guild_id: &'a str) -> Later<'a, Result<Vec<Channel>, SourceError>> {
        at_once(self.0.server_channels(guild_id))
    }
    fn can_read(&self, channel: &Channel) -> Option<bool> {
        self.0.can_read(channel)
    }
    fn known_threads(&self, channel_id: &str) -> Vec<Channel> {
        self.0.known_threads(channel_id)
    }
    fn lists_active_by_channel(&self) -> bool {
        self.0.lists_active_by_channel()
    }
    fn active_threads<'a>(&'a self, guild_id: &'a str) -> Later<'a, Result<ActiveThreads, SourceError>> {
        at_once(self.0.active_threads(guild_id))
    }
    fn active_threads_in<'a>(&'a self, channel_id: &'a str) -> Later<'a, Result<ActiveThreads, SourceError>> {
        at_once(self.0.active_threads_in(channel_id))
    }
    fn archived_threads<'a>(
        &'a self,
        channel_id: &'a str,
        before: Option<&'a str>,
    ) -> Later<'a, Result<ThreadPage, SourceError>> {
        at_once(self.0.archived_threads(channel_id, before))
    }
    fn thread<'a>(&'a self, id: &'a str) -> Later<'a, Result<Channel, SourceError>> {
        at_once(self.0.thread(id))
    }
}

impl Body for Waiting<Box<dyn Read + '_>> {
    fn next(&mut self) -> Later<'_, Result<Option<Vec<u8>>, SourceError>> {
        let mut chunk = vec![0; CHUNK];
        at_once(loop {
            match self.0.read(&mut chunk) {
                Ok(0) => break Ok(None),
                Ok(n) => {
                    chunk.truncate(n);
                    break Ok(Some(chunk));
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break Err(SourceError::Network(e.to_string())),
            }
        })
    }
}

impl AsyncStorage for Waiting<&dyn Storage> {
    fn create<'a>(&'a self, name: &'a str) -> Later<'a, io::Result<AsyncCreated>> {
        at_once(self.0.create(name).map(|made| AsyncCreated { name: made.name, file: Box::new(Waiting(made.file)) }))
    }
    fn remove<'a>(&'a self, name: &'a str) -> Later<'a, ()> {
        self.0.remove(name);
        at_once(())
    }
    fn free_space(&self) -> Option<u64> {
        self.0.free_space()
    }
    fn shown_as(&self, name: &str) -> String {
        self.0.shown_as(name)
    }
}

impl AsyncOutFile for Waiting<Box<dyn OutFile>> {
    fn append(&mut self, data: Vec<u8>) -> Later<'_, io::Result<()>> {
        at_once(self.0.append(&data))
    }
    fn patch<'a>(&'a mut self, at: u64, data: &'a [u8]) -> Later<'a, io::Result<()>> {
        at_once(self.0.patch(at, data))
    }
    fn truncate(&mut self, len: u64) -> Later<'_, io::Result<()>> {
        at_once(self.0.truncate(len))
    }
    fn finish(&mut self) -> Later<'_, io::Result<()>> {
        at_once(self.0.finish())
    }
}
