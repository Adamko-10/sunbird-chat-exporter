// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What only a client that must not block has: big files in pieces, zips written front to back, asking where to save
//! while reading, and keeping what was read when the connection stays away.

mod common;

use chat_exporter_core::context::Who;
use chat_exporter_core::engine::{
    at_once, ActiveThreads, AsyncCreated, AsyncOutFile, AsyncSource, AsyncStorage, Body, Later,
};
use chat_exporter_core::export::{AsyncExporter, ExportOptions, Exporter, Format, Outcome, Settings};
use chat_exporter_core::marks::Marks;
use chat_exporter_core::memory::MemorySource;
use chat_exporter_core::model::{Channel, Message};
use chat_exporter_core::names::fit_bytes;
use chat_exporter_core::source::{Names, Progress, Quiet, Source, SourceError, ThreadPage};
use chat_exporter_core::storage::MemoryStorage;
use chat_exporter_core::zip_writer::{crc32, AsyncZipWriter, DEFAULT_LIMITS};
use common::late::{wait_for, AddOnly, Late};
use common::{world, Berlin, NOW};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::io::{self, Read};
use std::rc::Rc;
use std::time::Duration;

/// Reads a zip the way unzip tools do, from the list at its end: name, content and whether the sizes stood behind the
/// data. Checks what they check.
fn unzip(zip: &[u8]) -> Vec<(String, Vec<u8>, bool)> {
    let u16_at = |at: usize| u16::from_le_bytes(zip[at..at + 2].try_into().unwrap()) as usize;
    let u32_at = |at: usize| u32::from_le_bytes(zip[at..at + 4].try_into().unwrap()) as usize;
    let end = zip.len() - 22;
    assert_eq!(u32_at(end), 0x0605_4b50, "the end record");
    let mut at = u32_at(end + 16);
    assert_eq!(at + u32_at(end + 12), end, "the list reaches up to the end record");
    let mut files = Vec::new();
    for _ in 0..u16_at(end + 10) {
        assert_eq!(u32_at(at), 0x0201_4b50);
        let (flags, crc, size) = (u16_at(at + 8), u32_at(at + 16), u32_at(at + 24));
        let (name_len, local) = (u16_at(at + 28), u32_at(at + 42));
        let name = &zip[at + 46..at + 46 + name_len];
        at += 46 + name_len;

        assert_eq!(u32_at(local), 0x0403_4b50, "the file starts where the list says");
        assert_eq!(&zip[local + 30..local + 30 + name_len], name);
        assert_eq!(u16_at(local + 6), flags);
        let data = local + 30 + name_len;
        let content = zip[data..data + size].to_vec();
        assert_eq!(crc32(0, &content) as usize, crc);
        let sizes = if flags == 8 { data + size + 4 } else { local + 14 };
        assert_eq!((u32_at(sizes), u32_at(sizes + 4), u32_at(sizes + 8)), (crc, size, size));
        if flags == 8 {
            assert_eq!(u32_at(sizes - 4), 0x0807_4b50);
        }
        files.push((String::from_utf8(name.to_vec()).unwrap(), content, flags == 8));
    }
    files
}

/// One DM with files that arrive in pieces
struct Pieces {
    source: MemorySource,
    piece: usize,
    /// fail this often at this piece
    fails: Cell<usize>,
    fails_at: usize,
    resumes: bool,
    asked: Cell<usize>,
}

struct Piecewise<'a> {
    from: &'a Pieces,
    body: Vec<u8>,
    at: usize,
}

impl Body for Piecewise<'_> {
    fn next(&mut self) -> Later<'_, Result<Option<Vec<u8>>, SourceError>> {
        let from = self.from;
        from.asked.set(from.asked.get() + 1);
        if self.at == from.fails_at && self.body.len() > 2 * from.piece && from.fails.get() > 0 {
            from.fails.set(from.fails.get() - 1);
            return at_once(Err(SourceError::Network("gone".into())));
        }
        let piece = self.body.iter().copied().skip(self.at * from.piece).take(from.piece).collect::<Vec<_>>();
        self.at += 1;
        at_once(Ok(Some(piece).filter(|p| !p.is_empty())))
    }
    fn resumes(&self) -> bool {
        self.from.resumes
    }
}

impl Names for Pieces {}

impl AsyncSource for Pieces {
    fn messages<'a>(
        &'a self,
        channel_id: &'a str,
        before: Option<&'a str>,
        limit: usize,
    ) -> Later<'a, Result<Vec<Message>, SourceError>> {
        at_once(self.source.messages(channel_id, before, limit))
    }
    fn open_file<'a>(&'a self, url: &'a str) -> Later<'a, Result<Box<dyn Body + 'a>, SourceError>> {
        at_once(self.source.open_file(url).map(|mut from| {
            let mut body = Vec::new();
            from.read_to_end(&mut body).unwrap();
            Box::new(Piecewise { from: self, body, at: 0 }) as Box<dyn Body>
        }))
    }
    fn wait(&self, _: Duration) -> Later<'_, ()> {
        at_once(())
    }
    fn server_channels<'a>(&'a self, _: &'a str) -> Later<'a, Result<Vec<Channel>, SourceError>> {
        unreachable!()
    }
    fn active_threads<'a>(&'a self, _: &'a str) -> Later<'a, Result<ActiveThreads, SourceError>> {
        unreachable!()
    }
    fn active_threads_in<'a>(&'a self, _: &'a str) -> Later<'a, Result<ActiveThreads, SourceError>> {
        unreachable!()
    }
    fn archived_threads<'a>(&'a self, _: &'a str, _: Option<&'a str>) -> Later<'a, Result<ThreadPage, SourceError>> {
        unreachable!()
    }
    fn thread<'a>(&'a self, _: &'a str) -> Later<'a, Result<Channel, SourceError>> {
        unreachable!()
    }
}

const BIG: &str = "0123456789abcdefghijklmnopqrstuvwxyz";

fn pieces(fails: usize, resumes: bool) -> Pieces {
    let url = |name: &str| format!("https://cdn.discordapp.com/{name}");
    let file = |id: &str, name: &str, n: usize| json!({ "id": id, "filename": name, "size": n, "url": url(name) });
    let mut files = serde_json::Map::new();
    for (name, body) in [("small.txt", "small"), ("big.bin", BIG), ("exact.bin", "12345678"), ("empty.txt", "")] {
        files.insert(url(name), json!({ "status": 200, "body": body }));
    }
    let world: Value = json!({
        "dms": [{ "id": "5", "type": 1 }], "files": files,
        "messages": { "5": [{
            "id": "9", "channel_id": "5", "type": 0, "content": "x", "timestamp": "2026-01-01T00:00:00+00:00",
            "author": { "id": "7", "username": "abc" },
            "attachments": [
                file("1", "small.txt", 5), file("2", "big.bin", 36), file("3", "exact.bin", 8), file("4", "empty.txt", 0)
            ]
        }] }
    });
    let source = MemorySource::from_json(&world).unwrap();
    Pieces { source, piece: 8, fails: Cell::new(fails), fails_at: 2, resumes, asked: Cell::new(0) }
}

fn export_files(source: &Pieces) -> (Outcome, Vec<(String, Vec<u8>)>) {
    let storage = MemoryStorage::default();
    let dm = source.source.channel("5").unwrap().clone();
    let (settings, clock, add_only) = (Settings::default(), Berlin(NOW), AddOnly(&storage));
    let exporter = AsyncExporter { source, progress: &Quiet, storage: &add_only, clock: &clock, settings: &settings };
    let done = wait_for(exporter.chat(&dm, &ExportOptions::default(), &mut Marks::default()));
    (done, storage.files())
}

fn contents(zip: &[u8]) -> Vec<(String, bool)> {
    unzip(zip).into_iter().map(|(_, data, behind)| (String::from_utf8(data).unwrap(), behind)).collect()
}

#[test]
fn big_files_come_in_pieces_and_small_ones_whole() {
    let (done, files) = export_files(&pieces(0, true));
    assert!(done.ok, "{}", done.text);
    let want = [("small", false), (BIG, true), ("12345678", false), ("", false)];
    assert_eq!(contents(&files[1].1), want.map(|(s, b)| (s.to_string(), b)));
}

#[test]
fn a_piece_that_did_not_come_is_asked_for_again_without_starting_over() {
    let source = pieces(3, true);
    let (done, files) = export_files(&source);
    assert!(done.ok, "{}", done.text);
    assert_eq!(contents(&files[1].1)[1], (BIG.into(), true));
    // each file's pieces and its end, and the three failures
    assert_eq!(source.asked.get(), 2 + (6 + 3) + 2 + 1);
}

#[test]
fn a_piece_that_never_comes_is_asked_for_four_times_and_the_file_not_again_from_the_start() {
    let source = pieces(99, true);
    let (done, files) = export_files(&source);
    assert!(done.text.contains("Saved 3 of 4 files") && done.files_missing, "{}", done.text);
    // two pieces of big.bin came, the third one failed four times
    assert_eq!(source.asked.get(), 2 + (2 + 4) + 2 + 1);
    let zip = &files[1].1;
    let started = zip.windows(16).filter(|w| *w == &BIG.as_bytes()[..16]).count();
    assert_eq!(started, 1, "what came is in the zip once");
    let list = &contents(zip)[3].0;
    assert!(list.contains("big.bin") && list.contains("network problem: gone (tried 4 times)"), "{list}");
}

#[test]
fn a_broken_download_leaves_only_a_gap() {
    // the same file from the start, as this client can't go on in the middle
    let (done, files) = export_files(&pieces(2, false));
    assert!(done.ok, "{}", done.text);
    let zip = &files[1].1;
    // KEEP_ZIP=<file> to look at it with real unzip tools
    if let Some(path) = std::env::var_os("KEEP_ZIP") {
        std::fs::write(path, zip).unwrap();
    }
    assert_eq!(contents(zip).len(), 4);
    assert_eq!(contents(zip)[1], (BIG.into(), true));
    let started = zip.windows(16).filter(|w| *w == &BIG.as_bytes()[..16]).count();
    assert_eq!(started, 3, "the two tries that broke off are still in it");

    // and one that never comes
    let (done, files) = export_files(&pieces(99, false));
    assert!(done.text.contains("Saved 3 of 4 files"), "{}", done.text);
    let left = contents(&files[1].1);
    assert_eq!(left.len(), 4);
    assert!(left[3].0.contains("big.bin") && left[3].0.contains("network problem: gone (tried 4 times)"), "{left:?}");
}

/// A drive that fills up after this many writes
struct Filling<'a>(AddOnly<'a>, Rc<Cell<usize>>);
struct FillingFile(Box<dyn AsyncOutFile>, Rc<Cell<usize>>);

impl AsyncStorage for Filling<'_> {
    fn create<'a>(&'a self, name: &'a str) -> Later<'a, io::Result<AsyncCreated>> {
        Box::pin(async move {
            let made = self.0.create(name).await?;
            Ok(AsyncCreated { name: made.name, file: Box::new(FillingFile(made.file, Rc::clone(&self.1))) })
        })
    }
    fn remove<'a>(&'a self, name: &'a str) -> Later<'a, ()> {
        self.0.remove(name)
    }
    fn append_only(&self) -> bool {
        true
    }
}

impl AsyncOutFile for FillingFile {
    fn append(&mut self, data: Vec<u8>) -> Later<'_, io::Result<()>> {
        if self.1.get() == 0 {
            return at_once(Err(io::ErrorKind::StorageFull.into()));
        }
        self.1.set(self.1.get() - 1);
        self.0.append(data)
    }
    fn patch<'a>(&'a mut self, at: u64, data: &'a [u8]) -> Later<'a, io::Result<()>> {
        self.0.patch(at, data)
    }
    fn truncate(&mut self, len: u64) -> Later<'_, io::Result<()>> {
        self.0.truncate(len)
    }
    fn finish(&mut self) -> Later<'_, io::Result<()>> {
        self.0.finish()
    }
}

#[test]
fn a_zip_that_could_not_be_written_to_the_end_is_not_called_fine() {
    let (storage, clock) = (MemoryStorage::default(), Berlin(NOW));
    let filling = Filling(AddOnly(&storage), Rc::new(Cell::new(1)));
    wait_for(async {
        let mut zip = AsyncZipWriter::new(filling, &clock, None, DEFAULT_LIMITS, |n| format!("{n}.zip"));
        zip.add("a.txt", NOW, b"one".to_vec()).await.unwrap();
        assert!(zip.must_stay());
        assert!(zip.add("b.txt", NOW, b"two".to_vec()).await.is_err());
        // nobody knows how much of b.txt was written, so nothing may follow it
        assert!(!zip.must_stay());
        assert!(zip.add("c.txt", NOW, b"three".to_vec()).await.is_err());
        assert!(zip.finish().await.unwrap_err().to_string().contains("couldn't be written to the end"));
    });
}

#[test]
fn a_drive_that_fills_up_during_the_downloads_says_so() {
    let source = pieces(0, true);
    let (storage, settings, clock) = (MemoryStorage::default(), Settings::default(), Berlin(NOW));
    // the text, small.txt and the start of big.bin still fit
    let filling = Filling(AddOnly(&storage), Rc::new(Cell::new(4)));
    let exporter =
        AsyncExporter { source: &source, progress: &Quiet, storage: &filling, clock: &clock, settings: &settings };
    let dm = source.source.channel("5").unwrap().clone();
    let done = wait_for(exporter.chat(&dm, &ExportOptions::default(), &mut Marks::default()));
    assert!(!done.ok && done.zips.is_empty() && done.saved.is_some());
    assert!(done.text.contains("maybe the drive is full") && done.text.contains("messages are saved"), "{}", done.text);
}

// ---------- the user picks a place ----------
/// Asks once per export, like a Save window
struct Asking<'a> {
    inner: AddOnly<'a>,
    says: bool,
    asked: RefCell<Vec<String>>,
}

impl AsyncStorage for Asking<'_> {
    fn create<'a>(&'a self, name: &'a str) -> Later<'a, io::Result<AsyncCreated>> {
        self.inner.create(name)
    }
    fn remove<'a>(&'a self, name: &'a str) -> Later<'a, ()> {
        self.inner.remove(name)
    }
    fn append_only(&self) -> bool {
        true
    }
    fn asks(&self) -> bool {
        true
    }
    fn ask<'a>(&'a self, name: &'a str) -> Later<'a, io::Result<bool>> {
        self.asked.borrow_mut().push(name.into());
        at_once(Ok(self.says))
    }
}

/// n messages by "abc" in a DM, the oldest ones by "old"
fn long_dm(n: usize, by_old: usize) -> MemorySource {
    let mut source = MemorySource::from_json(&json!({ "dms": [{ "id": "5", "type": 1 }] })).unwrap();
    for i in 0..n {
        let (id, name) = if i < by_old { ("8", "old") } else { ("7", "abc") };
        source.post(json!({
            "id": (1000 + i).to_string(), "channel_id": "5", "type": 0, "content": format!("m{i}"),
            "timestamp": "2026-01-01T00:00:00+00:00", "author": { "id": id, "username": name }
        }));
    }
    source
}

/// what was asked, how many requests were made, how it ended, how many files there are
fn ask_and_export(says: bool, user: Option<&str>) -> (Vec<String>, usize, Outcome, usize) {
    let (source, storage) = (long_dm(450, 20), MemoryStorage::default());
    let asking = Asking { inner: AddOnly(&storage), says, asked: RefCell::default() };
    let (late, clock) = (Late::new(&source), Berlin(NOW));
    let settings = Settings { format: Format::Html, ..Settings::default() };
    let exporter =
        AsyncExporter { source: &late, progress: &Quiet, storage: &asking, clock: &clock, settings: &settings };
    let author = Who::new(user.map(str::to_string), &late);
    let mut marks = Marks::default();
    let dm = source.channel("5").unwrap().clone();
    let done = wait_for(exporter.chat(&dm, &ExportOptions { author, ..ExportOptions::default() }, &mut marks));
    assert_eq!(marks.0.is_empty(), done.saved.is_none());
    (asking.asked.take(), source.requests(), done, storage.files().len())
}

#[test]
fn where_to_save_is_asked_as_soon_as_there_is_something_to_save() {
    let (asked, requests, done, files) = ask_and_export(false, None);
    assert_eq!((asked.len(), requests, files, done.ok), (1, 1, 0, false), "{}", done.text);
    assert!(asked[0].starts_with("[ChatExporter] DM_DirectMessages_2026") && asked[0].ends_with(".html"), "{asked:?}");

    // only this person's messages: they're on the last page, which also knows the name
    let (asked, requests, _, _) = ask_and_export(false, Some("8"));
    assert_eq!((asked.len(), requests), (1, 5));
    assert!(asked[0].contains("_from old_"), "{asked:?}");

    let (asked, _, done, files) = ask_and_export(true, None);
    assert_eq!((asked.len(), files, done.ok), (1, 1, true));

    // nothing to save: no question
    let (asked, _, done, files) = ask_and_export(true, Some("99"));
    assert_eq!((asked.len(), files), (0, 0), "{}", done.text);
}

// ---------- the messages stop coming ----------
struct Unplugged<'a> {
    inner: &'a MemorySource,
    after: usize,
    /// what the first, second... failing try says
    says: fn(usize) -> SourceError,
    tries: Cell<usize>,
}

impl Names for Unplugged<'_> {}

impl Source for Unplugged<'_> {
    fn messages(&self, channel_id: &str, before: Option<&str>, limit: usize) -> Result<Vec<Message>, SourceError> {
        self.tries.set(self.tries.get() + 1);
        if self.tries.get() > self.after {
            return Err((self.says)(self.tries.get() - self.after));
        }
        self.inner.messages(channel_id, before, limit)
    }
    fn open_file(&self, _: &str) -> Result<Box<dyn Read + '_>, SourceError> {
        unreachable!()
    }
    fn wait(&self, _: Duration) {}
}

#[derive(Default)]
struct Notes(RefCell<String>);

impl Progress for Notes {
    fn note(&self, text: &str) {
        *self.0.borrow_mut() += &format!("{text}\n");
    }
}

fn no_network(_: usize) -> SourceError {
    SourceError::Network("no network".into())
}

fn status(status: u16) -> SourceError {
    SourceError::Http { status, message: "no reason given".into() }
}

#[test]
fn what_was_read_is_kept_whatever_ends_it() {
    let inner = long_dm(450, 0);
    let dm = inner.channel("5").unwrap().clone();
    let run_with = |keep_partial: bool, after: usize, says: fn(usize) -> SourceError| {
        let source = Unplugged { inner: &inner, after, says, tries: Cell::new(0) };
        let (storage, notes, mut marks) = (MemoryStorage::default(), Notes::default(), Marks::default());
        let settings = Settings { keep_partial, ..Settings::default() };
        let clock = Berlin(NOW);
        let exporter =
            Exporter { source: &source, progress: &notes, storage: &storage, clock: &clock, settings: &settings };
        let done = exporter.chat(&dm, &ExportOptions::default(), &mut marks);
        assert!(marks.0.is_empty(), "never remembered as finished");
        (done, notes.0.take(), source.tries.get())
    };
    let run = |keep_partial, after| run_with(keep_partial, after, no_network);
    let (done, _, _) = run(false, 2);
    assert!(!done.ok && done.saved.is_none(), "as the original does");
    let (done, notes, tries) = run(true, 2);
    assert_eq!((done.text.as_str(), tries), ("Saved 200 messages", 22));
    assert!(notes.contains("only has what was read until then"), "{notes}");
    assert!(notes.contains("doesn't count as your last export"), "{notes}");
    let (done, _, _) = run(true, 0);
    assert!(!done.ok && done.saved.is_none(), "nothing was read, so nothing is saved");

    type Says = fn(usize) -> SourceError;
    let cases: [(Says, usize, &str); 4] = [
        (|_| status(503), 20, "didn't give out more messages (Too many failed attempts, giving up (HTTP 503))"),
        // one answer, then the connection is gone too
        (|n| if n == 1 { status(502) } else { no_network(n) }, 20, "(HTTP 502)"),
        (|_| SourceError::Forbidden, 1, "doesn't let you read this chat anymore"),
        (|_| status(404), 1, "this chat doesn't exist anymore"),
    ];
    for (says, tries, why) in cases {
        let (done, notes, asked) = run_with(true, 2, says);
        assert_eq!((done.text.as_str(), done.cut_short, asked), ("Saved 200 messages", true, 2 + tries), "{why}");
        assert!(notes.contains(why) && notes.contains("only has what was read until then"), "{why}: {notes}");
        assert!(notes.contains("doesn't count as your last export"), "{notes}");
        let (done, _, _) = run_with(false, 2, says);
        assert!(!done.ok && done.saved.is_none(), "{why}: as the original does");
    }
}

// ---------- the memory is full ----------
#[test]
fn a_full_memory_ends_the_reading_and_what_is_there_is_saved() {
    let source = long_dm(450, 0);
    let dm = source.channel("5").unwrap().clone();
    let run = |room_for: usize| {
        let (storage, notes, mut marks) = (MemoryStorage::default(), Notes::default(), Marks::default());
        let (late, clock, settings) = (Late::new(&source), Berlin(NOW), Settings::default());
        late.room_for.set(room_for);
        let add_only = AddOnly(&storage);
        let exporter =
            AsyncExporter { source: &late, progress: &notes, storage: &add_only, clock: &clock, settings: &settings };
        let done = wait_for(exporter.chat(&dm, &ExportOptions::default(), &mut marks));
        (done, notes.0.take(), marks.0.len())
    };
    let (done, notes, remembered) = run(2);
    assert_eq!((done.text.as_str(), done.cut_short, remembered), ("Saved 200 messages", true, 0));
    // (the ids in this test are from Discord's very first day)
    assert!(notes.contains("as much as fits into the memory") && notes.contains("`to: 2015-01-01`"), "{notes}");
    // full with the last page: nothing is missing
    let (done, notes, remembered) = run(5);
    assert_eq!((done.text.as_str(), done.cut_short, remembered), ("Saved 450 messages", false, 1), "{notes}");
}

#[test]
fn a_full_memory_ends_a_whole_server_too_and_keeps_the_newest() {
    let (raw, source) = world();
    let run = |room_for: usize| {
        let (storage, notes, mut marks) = (MemoryStorage::default(), Notes::default(), Marks::default());
        let (late, clock) = (Late::new(&source), Berlin(NOW));
        let settings = Settings { save_files: false, format: Format::Json, ..Settings::default() };
        late.room_for.set(room_for);
        let add_only = AddOnly(&storage);
        let exporter =
            AsyncExporter { source: &late, progress: &notes, storage: &add_only, clock: &clock, settings: &settings };
        let guild = raw["guild"]["id"].as_str().unwrap();
        let done = wait_for(exporter.server(guild, &ExportOptions::default(), &mut marks));
        let export: Value = serde_json::from_slice(&storage.files()[0].1).unwrap();
        let channels = export["channels"].as_array().unwrap().iter();
        let messages = channels.flat_map(|c| c["messages"].as_array().unwrap());
        let mut ids: Vec<u64> = messages.map(|m| m["id"].as_str().unwrap().parse().unwrap()).collect();
        ids.sort_unstable();
        (done, notes.0.take(), marks.0.len(), ids)
    };
    let (_, _, remembered, all) = run(usize::MAX);
    assert_eq!(remembered, 1);
    let (done, notes, remembered, some) = run(2);
    assert!(done.cut_short && remembered == 0 && notes.contains("as much as fits into the memory"), "{notes}");
    assert!(!some.is_empty() && some.len() < all.len());
    assert_eq!(some, all[all.len() - some.len()..], "the newest ones of all channels, without a gap");
}

#[test]
fn names_are_cut_by_bytes_too() {
    assert_eq!(fit_bytes("short.txt", 240), "short.txt");
    let cut = fit_bytes(&format!("[ChatExporter] {}.html", "\u{8a9e}".repeat(100)), 100);
    assert!((97..=100).contains(&cut.len()) && cut.ends_with("\u{8a9e}.html"), "{cut}");
}
