// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! A client that must not block: every answer needs a few tries until it's there, and files can only be added to.

use chat_exporter_core::engine::{
    ActiveThreads, AsyncCreated, AsyncOutFile, AsyncSource, AsyncStorage, Body, Later, Waiting,
};
use chat_exporter_core::model::{Channel, Message, User};
use chat_exporter_core::source::{Names, Source, SourceError, ThreadPage};
use chat_exporter_core::storage::Storage;
use std::cell::Cell;
use std::future::{poll_fn, Future};
use std::io;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

/// comes back this many times empty-handed
async fn come_back(mut times: u32) {
    poll_fn(|_| match times {
        0 => Poll::Ready(()),
        _ => {
            times -= 1;
            Poll::Pending
        }
    })
    .await;
}

pub fn wait_for<T>(work: impl Future<Output = T>) -> T {
    let mut work = pin!(work);
    let mut context = Context::from_waker(Waker::noop());
    for _ in 0..10_000_000 {
        if let Poll::Ready(result) = work.as_mut().poll(&mut context) {
            return result;
        }
    }
    panic!("this export never ends");
}

pub struct Late<'a> {
    inner: Waiting<&'a dyn Source>,
    serial: Cell<u32>,
    /// how often an export asked whether others should have a turn
    pub breaths: Cell<usize>,
    /// the memory is full after this many pages of messages
    pub room_for: Cell<usize>,
    pages: Cell<usize>,
}

impl<'a> Late<'a> {
    pub fn new(source: &'a dyn Source) -> Self {
        Self {
            inner: Waiting(source),
            serial: Cell::new(0),
            breaths: Cell::new(0),
            room_for: Cell::new(usize::MAX),
            pages: Cell::new(0),
        }
    }

    fn times(&self) -> u32 {
        self.serial.set(self.serial.get() + 1);
        self.serial.get() * 7 % 4
    }
}

impl Names for Late<'_> {
    fn user(&self, id: &str) -> Option<User> {
        self.inner.user(id)
    }
    fn channel_name(&self, id: &str) -> Option<String> {
        self.inner.channel_name(id)
    }
    fn role_name(&self, guild_id: &str, role_id: &str) -> Option<String> {
        self.inner.role_name(guild_id, role_id)
    }
    fn guild_name(&self, id: &str) -> Option<String> {
        self.inner.guild_name(id)
    }
}

macro_rules! late {
    ($self:ident, $answer:expr) => {
        Box::pin(async move {
            come_back($self.times()).await;
            let answer = $answer.await;
            come_back($self.times()).await;
            answer
        })
    };
}

impl AsyncSource for Late<'_> {
    fn messages<'a>(
        &'a self,
        channel_id: &'a str,
        before: Option<&'a str>,
        limit: usize,
    ) -> Later<'a, Result<Vec<Message>, SourceError>> {
        self.pages.set(self.pages.get() + 1);
        late!(self, self.inner.messages(channel_id, before, limit))
    }
    fn open_file<'a>(&'a self, url: &'a str) -> Later<'a, Result<Box<dyn Body + 'a>, SourceError>> {
        late!(self, self.inner.open_file(url))
    }
    fn wait(&self, how_long: Duration) -> Later<'_, ()> {
        late!(self, self.inner.wait(how_long))
    }
    fn breathe(&self) -> Option<Later<'_, ()>> {
        self.breaths.set(self.breaths.get() + 1);
        self.breaths.get().is_multiple_of(3).then(|| Box::pin(come_back(1)) as Later<()>)
    }
    fn memory_full(&self) -> bool {
        self.pages.get() >= self.room_for.get()
    }
    fn server_channels<'a>(&'a self, guild_id: &'a str) -> Later<'a, Result<Vec<Channel>, SourceError>> {
        late!(self, self.inner.server_channels(guild_id))
    }
    fn can_read(&self, channel: &Channel) -> Option<bool> {
        self.inner.can_read(channel)
    }
    fn known_threads(&self, channel_id: &str) -> Vec<Channel> {
        self.inner.known_threads(channel_id)
    }
    fn active_threads<'a>(&'a self, guild_id: &'a str) -> Later<'a, Result<ActiveThreads, SourceError>> {
        late!(self, self.inner.active_threads(guild_id))
    }
    fn active_threads_in<'a>(&'a self, channel_id: &'a str) -> Later<'a, Result<ActiveThreads, SourceError>> {
        late!(self, self.inner.active_threads_in(channel_id))
    }
    fn archived_threads<'a>(
        &'a self,
        channel_id: &'a str,
        before: Option<&'a str>,
    ) -> Later<'a, Result<ThreadPage, SourceError>> {
        late!(self, self.inner.archived_threads(channel_id, before))
    }
    fn thread<'a>(&'a self, id: &'a str) -> Later<'a, Result<Channel, SourceError>> {
        late!(self, self.inner.thread(id))
    }
}

/// Files that can only be added to. (Not even a file that failed can be removed.)
pub struct AddOnly<'a>(pub &'a dyn Storage);

struct AddOnlyFile(Box<dyn AsyncOutFile>);

impl AsyncStorage for AddOnly<'_> {
    fn create<'a>(&'a self, name: &'a str) -> Later<'a, io::Result<AsyncCreated>> {
        Box::pin(async move {
            come_back(1).await;
            let made = Waiting(self.0).create(name).await?;
            Ok(AsyncCreated { name: made.name, file: Box::new(AddOnlyFile(made.file)) })
        })
    }
    fn remove<'a>(&'a self, _name: &'a str) -> Later<'a, ()> {
        Box::pin(come_back(1))
    }
    fn append_only(&self) -> bool {
        true
    }
    fn free_space(&self) -> Option<u64> {
        self.0.free_space()
    }
    fn shown_as(&self, name: &str) -> String {
        self.0.shown_as(name)
    }
}

impl AsyncOutFile for AddOnlyFile {
    fn append(&mut self, data: Vec<u8>) -> Later<'_, io::Result<()>> {
        Box::pin(async move {
            come_back(2).await;
            self.0.append(data).await
        })
    }
    fn patch<'a>(&'a mut self, _: u64, _: &'a [u8]) -> Later<'a, io::Result<()>> {
        panic!("this storage can only add");
    }
    fn truncate(&mut self, _: u64) -> Later<'_, io::Result<()>> {
        panic!("this storage can only add");
    }
    fn finish(&mut self) -> Later<'_, io::Result<()>> {
        self.0.finish()
    }
}
