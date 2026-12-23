// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What the fixtures can't show: cancelling, broken downloads, full drives, and never losing messages.

mod common;

use chat_exporter_core::context::{ExportKind, Who};
use chat_exporter_core::export::{ExportOptions, Exporter, Format, Outcome, Settings};
use chat_exporter_core::marks::{ExportMark, Marks};
use chat_exporter_core::memory::MemorySource;
use chat_exporter_core::model::{Channel, Message, User};
use chat_exporter_core::source::{Names, Progress, Quiet, Source, SourceError};
use chat_exporter_core::storage::{Created, MemoryStorage, OutFile, Storage};
use chat_exporter_core::time::Clock;
use chat_exporter_core::zip_writer::{ZipLimits, DEFAULT_LIMITS};
use common::{text, world, Berlin, NOW};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::io::{self, Read};
use std::time::Duration;

/// Cancels once it has seen this many updates
struct CancelAfter(Cell<usize>);

impl Progress for CancelAfter {
    fn update(&self, _: Option<f64>, _: &str) {
        self.0.set(self.0.get().saturating_sub(1));
    }
    fn cancelled(&self) -> bool {
        self.0.get() == 0
    }
}

fn settings(save_files: bool) -> Settings {
    Settings { save_files, ..Settings::default() }
}

fn export(
    source: &dyn Source,
    progress: &dyn Progress,
    storage: &dyn Storage,
    settings: &Settings,
    channel: &Channel,
    opts: &ExportOptions,
    marks: &mut Marks,
) -> Outcome {
    Exporter { source, progress, storage, clock: &Berlin(NOW), settings }.chat(channel, opts, marks)
}

fn channel(source: &MemorySource, name: &str) -> Channel {
    let (world, _) = world();
    let found = world["channels"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap();
    source.channel(text(&found["id"])).unwrap().clone()
}

/// The original marks a cancelled export as finished: a since_last after it skips what was never read.
/// Here nothing is remembered, so the next one gets everything.
#[test]
fn a_cancelled_export_never_makes_since_last_skip_messages() {
    let (_, source) = world();
    let news = channel(&source, "📢・news");
    let storage = MemoryStorage::default();
    let mut marks = Marks::default();
    let settings = settings(false);

    let old = ExportOptions {
        range: chat_exporter_core::date_range::DateRange { after: None, before: Some(1_790_978_400_000) },
        ..Default::default()
    };
    assert!(export(&source, &Quiet, &storage, &settings, &news, &old, &mut marks).ok);
    let first = marks.clone();
    let since = || ExportOptions::new_since(marks.find(&news.id, None, ExportKind::Messages, None, &source).unwrap());

    let opts = since();
    let mut after_cancel = marks.clone();
    let cancelled = export(&source, &CancelAfter(Cell::new(1)), &storage, &settings, &news, &opts, &mut after_cancel);
    assert_eq!(cancelled.text, "Saved 100 new messages", "what was read before the cancel is saved");
    assert_eq!(after_cancel, first, "but not remembered as complete");

    let rest = export(&source, &Quiet, &storage, &settings, &news, &opts, &mut after_cancel);
    assert_eq!(rest.text, "Saved 190 new messages");
    assert_ne!(after_cancel, first);
}

#[test]
fn cancelling_before_anything_was_read_saves_nothing() {
    let (_, source) = world();
    let storage = MemoryStorage::default();
    let general = channel(&source, "general");
    let done = export(
        &source,
        &CancelAfter(Cell::new(0)),
        &storage,
        &settings(true),
        &general,
        &ExportOptions::default(),
        &mut Marks::default(),
    );
    assert!(!done.ok && done.saved.is_none() && storage.files().is_empty());
    assert_eq!(source.requests(), 0);
}

#[test]
fn reading_waits_between_pages() {
    let (_, source) = world();
    let news = channel(&source, "📢・news");
    export(
        &source,
        &Quiet,
        &MemoryStorage::default(),
        &settings(false),
        &news,
        &ExportOptions::default(),
        &mut Marks::default(),
    );
    assert_eq!(source.requests(), 3, "230 messages are three pages");
    assert_eq!(source.waited(), Duration::from_millis(600), "a pause after every page but the last");
}

/// A source whose files behave badly, on top of the made-up server
struct Broken<'a> {
    inner: &'a MemorySource,
    tries: Cell<usize>,
    /// fail this many downloads half-way before one works
    fail_first: usize,
}

struct HalfFile(bool);

impl Read for HalfFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if std::mem::replace(&mut self.0, true) {
            return Err(io::Error::other("connection lost"));
        }
        buf[..4].copy_from_slice(b"HALF");
        Ok(4)
    }
}

impl Names for Broken<'_> {
    fn user(&self, id: &str) -> Option<User> {
        self.inner.user(id)
    }
}

impl Source for Broken<'_> {
    fn messages(&self, channel_id: &str, before: Option<&str>, limit: usize) -> Result<Vec<Message>, SourceError> {
        self.inner.messages(channel_id, before, limit)
    }
    fn open_file(&self, url: &str) -> Result<Box<dyn Read + '_>, SourceError> {
        self.tries.set(self.tries.get() + 1);
        if self.tries.get() <= self.fail_first {
            return Ok(Box::new(HalfFile(false)));
        }
        self.inner.open_file(url)
    }
    fn wait(&self, _: Duration) {}
}

fn contains(data: &[u8], what: &[u8]) -> bool {
    data.windows(what.len()).any(|w| w == what)
}

#[test]
fn a_download_that_breaks_off_is_tried_again_and_leaves_no_half_file() {
    let (_, inner) = world();
    let build = channel(&inner, "build-log");
    let source = Broken { inner: &inner, tries: Cell::new(0), fail_first: 2 };
    let storage = MemoryStorage::default();
    let done =
        export(&source, &Quiet, &storage, &settings(true), &build, &ExportOptions::default(), &mut Marks::default());
    assert!(done.ok, "{}", done.text);
    assert_eq!(source.tries.get(), 4, "two failed tries, then both files");
    let zip = &storage.files()[1].1;
    assert!(!contains(zip, b"HALF") && contains(zip, b"reserved name") && contains(zip, b"no extension"));
}

#[test]
fn a_download_that_never_works_is_given_up_and_listed() {
    let (_, inner) = world();
    let build = channel(&inner, "build-log");
    let source = Broken { inner: &inner, tries: Cell::new(0), fail_first: 4 };
    let storage = MemoryStorage::default();
    let done =
        export(&source, &Quiet, &storage, &settings(true), &build, &ExportOptions::default(), &mut Marks::default());
    assert!(done.text.contains("1 of 2 files") && done.text.contains("the list is inside the zip"), "{}", done.text);
    assert!(contains(&storage.files()[1].1, b"network problem: connection lost (tried 4 times)"));
}

/// A DM with this many small files
fn dm_with_files(n: usize) -> (MemorySource, Channel) {
    let url = |i: usize| format!("https://cdn.discordapp.com/{i}");
    let file = |i: usize| json!({ "id": i.to_string(), "filename": format!("{i}.txt"), "size": 4, "url": url(i) });
    let stored: serde_json::Map<_, _> = (1..=n).map(|i| (url(i), json!({ "status": 200, "body": "text" }))).collect();
    let mut source = MemorySource::from_json(&json!({ "dms": [{ "id": "5", "type": 1 }], "files": stored })).unwrap();
    source.post(json!({
        "id": "9", "channel_id": "5", "type": 0, "content": "x", "timestamp": "2026-01-01T00:00:00+00:00",
        "attachments": (1..=n).map(file).collect::<Vec<_>>()
    }));
    let dm = source.channel("5").unwrap().clone();
    (source, dm)
}

#[test]
fn without_a_connection_the_downloads_wait_once_and_then_stop() {
    let (inner, dm) = dm_with_files(50);
    let run = |fail_first: usize| {
        let source = Broken { inner: &inner, tries: Cell::new(0), fail_first };
        let storage = MemoryStorage::default();
        let done =
            export(&source, &Quiet, &storage, &settings(true), &dm, &ExportOptions::default(), &mut Marks::default());
        (done, source.tries.get())
    };
    // three files with 4 tries, one with 20, and the other 46 aren't tried
    let (done, tries) = run(usize::MAX);
    assert_eq!(tries, 3 * 4 + 20);
    assert!(done.text.contains("None of the 50 files") && done.files_missing, "{}", done.text);
    // it comes back while the fourth file is tried
    let (done, tries) = run(3 * 4 + 15);
    assert_eq!((done.files_saved, tries), (47, 3 * 4 + 15 + 47), "{}", done.text);
}

/// A DM with two files whose links only work for a day. The PC sleeps for 25 hours after the first download.
struct Signed {
    now: Cell<i64>,
    /// what Discord says when the message is asked for again
    again: Result<bool, SourceError>,
    asked: Cell<usize>,
    opened: RefCell<Vec<String>>,
}

const HOUR: i64 = 3_600_000;

impl Names for Signed {}

impl Clock for Signed {
    fn now_ms(&self) -> i64 {
        self.now.get()
    }
    fn offset_seconds(&self, _: i64) -> i32 {
        0
    }
}

impl Source for Signed {
    fn messages(&self, _: &str, _: Option<&str>, _: usize) -> Result<Vec<Message>, SourceError> {
        self.asked.set(self.asked.get() + 1);
        if self.asked.get() > 1 && !self.again.clone()? {
            return Ok(Vec::new()); // deleted meanwhile
        }
        let ends = self.now.get() / 1000 + 24 * 3600;
        let url = |i: usize| format!("https://cdn.discordapp.com/{i}.txt?ex={ends:x}&is=1&hm=2");
        let file = |i: usize| json!({ "id": i.to_string(), "filename": format!("{i}.txt"), "size": 4, "url": url(i) });
        let raw = json!({
            "id": "9", "channel_id": "5", "type": 0, "content": "x", "timestamp": "2026-01-01T00:00:00+00:00",
            "attachments": [file(1), file(2)]
        });
        Ok(vec![Message::from_json(raw).unwrap()])
    }
    fn open_file(&self, url: &str) -> Result<Box<dyn Read + '_>, SourceError> {
        self.opened.borrow_mut().push(url.into());
        let ends = url.split("ex=").nth(1).unwrap().split('&').next().unwrap();
        if i64::from_str_radix(ends, 16).unwrap() * 1000 <= self.now.get() {
            return Err(SourceError::Http { status: 404, message: String::new() });
        }
        if self.opened.borrow().len() == 1 {
            self.now.set(self.now.get() + 25 * HOUR);
        }
        Ok(Box::new(&b"text"[..]))
    }
    fn wait(&self, _: Duration) {}
}

#[test]
fn a_link_that_has_run_out_is_not_taken_for_a_deleted_file() {
    let run = |again: Result<bool, SourceError>| {
        let source = Signed { now: Cell::new(NOW), again, asked: Cell::new(0), opened: RefCell::default() };
        let (storage, settings, mut marks) = (MemoryStorage::default(), settings(true), Marks::default());
        let exporter =
            Exporter { source: &source, progress: &Quiet, storage: &storage, clock: &source, settings: &settings };
        let dm = Channel { id: "5".into(), kind: 1, ..Channel::default() };
        let only_files = ExportOptions { only_files: true, ..ExportOptions::default() };
        let done = exporter.chat(&dm, &only_files, &mut marks);
        let opened = source.opened.borrow().len();
        (done, source.asked.get(), opened, marks.0.len())
    };
    // a new link, and the file is there
    let (done, asked, opened, remembered) = run(Ok(true));
    assert_eq!((done.files_saved, asked, opened, remembered), (2, 2, 3, 1), "{}", done.text);
    // the message is gone: so is the file, and nothing waits for it
    let (done, asked, opened, remembered) = run(Ok(false));
    assert_eq!((done.files_saved, asked, opened, remembered), (1, 2, 2, 1), "{}", done.text);
    assert!(!done.files_missing);
    // nobody knows, so the export doesn't count and the next one tries again
    let (done, _, _, remembered) = run(Err(SourceError::Forbidden));
    assert_eq!((done.files_saved, done.files_missing, remembered), (1, true, 0), "{}", done.text);
}

#[test]
fn pictures_only_load_from_discord_and_only_when_wanted() {
    let mut source = MemorySource::from_json(&json!({ "dms": [{ "id": "5", "type": 1 }] })).unwrap();
    let media = |name: &str, copy: bool| {
        let proxy = copy.then(|| format!("https://images-ext-1.discordapp.net/{name}"));
        json!({ "url": format!("https://other.example.com/{name}"), "proxy_url": proxy })
    };
    source.post(json!({
        "id": "9", "channel_id": "5", "type": 0, "content": "x", "timestamp": "2026-01-01T00:00:00+00:00",
        "embeds": [
            { "type": "image", "url": "https://other.example.com/1", "thumbnail": media("a.png", true) },
            { "type": "image", "url": "https://other.example.com/2", "thumbnail": media("b.png", false) },
            { "type": "gifv", "url": "https://other.example.com/3", "video": media("c.mp4", true) },
            { "type": "gifv", "url": "https://other.example.com/4", "video": media("d.mp4", false) },
            { "type": "rich", "title": "t", "image": media("e.png", true) },
            { "type": "rich", "title": "t", "image": media("f.png", false) }
        ]
    }));
    let dm = source.channel("5").unwrap().clone();
    let html = |embed_images: bool| {
        let storage = MemoryStorage::default();
        let settings = Settings { format: Format::Html, embed_images, ..settings(false) };
        export(&source, &Quiet, &storage, &settings, &dm, &ExportOptions::default(), &mut Marks::default());
        String::from_utf8(storage.files()[0].1.clone()).unwrap()
    };
    let (on, off) = (html(true), html(false));
    for page in [&on, &off] {
        assert!(!page.contains("src=\"https://other.example.com"), "loads from somebody else's server");
        assert!(
            page.contains("<a href=\"https://other.example.com/2\"")
                && page.contains("<a href=\"https://other.example.com/4\"")
        );
    }
    assert_eq!(on.matches("src=\"https://images-ext-1.discordapp.net/").count(), 3);
    assert_eq!(off.matches("src=\"https://images-ext-1.discordapp.net/").count(), 0);
    assert!(
        off.contains("<a href=\"https://other.example.com/1\"")
            && on.contains("<a href=\"https://other.example.com/f.png\"")
    );
}

#[test]
fn files_from_other_places_are_never_fetched() {
    let mut source = MemorySource::from_json(&json!({ "dms": [{ "id": "5", "type": 1 }] })).unwrap();
    source.post(json!({
        "id": "9", "channel_id": "5", "type": 0, "content": "x", "timestamp": "2026-01-01T00:00:00+00:00",
        "attachments": [{ "id": "1", "filename": "a.txt", "size": 1, "url": "https://files.example.com/a.txt" }]
    }));
    let storage = MemoryStorage::default();
    let dm = source.channel("5").unwrap().clone();
    let done =
        export(&source, &Quiet, &storage, &settings(true), &dm, &ExportOptions::default(), &mut Marks::default());
    assert!(done.text.contains("skipped for safety"), "{}", done.text);
    assert_eq!(storage.files().len(), 1, "only the messages, no empty zip");
}

/// A drive with a limit
struct SmallDrive {
    inner: MemoryStorage,
    free: Option<u64>,
    /// files after the first can't be written
    zip_fails: bool,
    made: RefCell<Vec<String>>,
}

struct FullFile(Box<dyn OutFile>);

impl OutFile for FullFile {
    fn append(&mut self, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::StorageFull.into())
    }
    fn patch(&mut self, at: u64, data: &[u8]) -> io::Result<()> {
        self.0.patch(at, data)
    }
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.truncate(len)
    }
    fn finish(&mut self) -> io::Result<()> {
        self.0.finish()
    }
}

impl Storage for SmallDrive {
    fn create(&self, name: &str) -> io::Result<Created> {
        let made = self.inner.create(name)?;
        self.made.borrow_mut().push(made.name.clone());
        if self.zip_fails && self.made.borrow().len() > 1 {
            return Ok(Created { name: made.name, file: Box::new(FullFile(made.file)) });
        }
        Ok(made)
    }
    fn remove(&self, name: &str) {
        self.inner.remove(name);
    }
    fn free_space(&self) -> Option<u64> {
        self.free
    }
}

#[test]
fn a_drive_that_is_nearly_full_still_gets_the_messages() {
    let (_, source) = world();
    let general = channel(&source, "general");
    let drive =
        SmallDrive { inner: MemoryStorage::default(), free: Some(1000), zip_fails: false, made: RefCell::default() };
    let done =
        export(&source, &Quiet, &drive, &settings(true), &general, &ExportOptions::default(), &mut Marks::default());
    assert!(done.ok && done.zips.is_empty());
    assert!(!String::from_utf8_lossy(&drive.inner.files()[0].1).contains("saved as:"));
}

#[test]
fn a_drive_that_fills_up_stops_the_downloads_but_keeps_the_messages() {
    let (_, source) = world();
    let general = channel(&source, "general");
    let drive = SmallDrive { inner: MemoryStorage::default(), free: None, zip_fails: true, made: RefCell::default() };
    let done =
        export(&source, &Quiet, &drive, &settings(true), &general, &ExportOptions::default(), &mut Marks::default());
    assert_eq!(done.text, "None of the 6 files could be downloaded (the drive is full). The messages are saved.");
    assert_eq!(drive.inner.files().len(), 1, "the empty zip is removed");
}

#[test]
fn a_big_zip_is_split_into_named_parts() {
    let (_, source) = world();
    let general = channel(&source, "general");
    let storage = MemoryStorage::default();
    let settings = Settings { zip_limits: ZipLimits { part_entries: 2, ..DEFAULT_LIMITS }, ..settings(true) };
    let done = export(&source, &Quiet, &storage, &settings, &general, &ExportOptions::default(), &mut Marks::default());
    assert_eq!(done.zips.len(), 3);
    assert!(done.zips[0].ends_with(" files.zip") && done.zips[2].ends_with(" files (part 3).zip"), "{:?}", done.zips);
}

/// In the original, a long name that needs a "(2)" is cut once more on its way into the zip, so the export
/// names a file the zip doesn't have.
#[test]
fn the_export_and_the_zip_agree_on_long_names() {
    let mut source = MemorySource::from_json(&json!({ "dms": [{ "id": "5", "type": 1 }] })).unwrap();
    let long = format!("{}.txt", "n".repeat(120));
    let url = |i: usize| format!("https://cdn.discordapp.com/{i}");
    let file = |i: usize| json!({ "id": i.to_string(), "filename": long, "size": i, "url": url(i) });
    let world = json!({ "dms": [{ "id": "5", "type": 1 }], "files": { url(1): { "status": 200, "body": "one" }, url(2): { "status": 200, "body": "two" } } });
    source.clone_from(&MemorySource::from_json(&world).unwrap());
    source.post(json!({
        "id": "9", "channel_id": "5", "type": 0, "content": "x", "timestamp": "2026-01-01T00:00:00+00:00",
        "author": { "id": "7", "username": "abc" }, "attachments": [file(1), file(2)]
    }));
    let storage = MemoryStorage::default();
    let dm = source.channel("5").unwrap().clone();
    export(&source, &Quiet, &storage, &settings(true), &dm, &ExportOptions::default(), &mut Marks::default());
    let files = storage.files();
    let txt = String::from_utf8(files[0].1.clone()).unwrap();
    let names: Vec<&str> = txt.lines().filter_map(|l| l.strip_prefix("  saved as: ")).collect();
    assert_eq!(names.len(), 2);
    assert_ne!(names[0], names[1]);
    for name in names {
        assert!(contains(&files[1].1, name.as_bytes()), "{name} is not in the zip");
    }
}

#[test]
fn marks_only_move_forward_and_know_whose_messages_they_had() {
    let mark = |up_to: &str, name: Option<&str>| ExportMark {
        up_to_id: up_to.into(),
        at: 1,
        count: 1,
        name: name.map(str::to_string),
        ..ExportMark::default()
    };
    let (_, names) = world();
    let bob = Who { ids: vec!["22".into(), "11".into()], name: "bob, al".into() };
    assert_eq!(bob.key(), "11+22");
    let mut marks = Marks::default();
    assert!(marks.remember("5|everyone".into(), mark("900", None)));
    assert!(!marks.remember("5|everyone".into(), mark("100", None)));
    marks.remember("6|11+22".into(), mark("50", Some("bob, al")));
    marks.remember("6|links|everyone".into(), mark("999", None));

    let find = |scope: &str, who: Option<&Who>, kind| marks.find(scope, who, kind, None, &names);
    assert_eq!(find("5", Some(&bob), ExportKind::Messages).unwrap().mark.up_to_id, "900");
    let other = find("6", None, ExportKind::Messages).unwrap();
    assert_eq!((other.mark.up_to_id.as_str(), other.only_had.as_deref()), ("50", Some("bob, al's messages")));
    assert_eq!(find("6", None, ExportKind::Links).unwrap().mark.up_to_id, "999");
    assert_eq!(find("6", None, ExportKind::Files), None);
}

#[test]
fn odd_messages_do_not_stop_an_export() {
    let m = Message::from_json(json!({
        "id": "1", "type": null, "content": null, "embeds": null, "reactions": null, "author": null, "mentions": null,
        "attachments": [{ "id": "2", "size": "77" }, { "size": null }], "message_snapshots": null, "new_field": { "x": [1.0] }
    }))
    .unwrap();
    assert_eq!((m.kind, m.attachments[0].size, m.attachments[1].size), (0, 77, 0));
}
