// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Whole exports through the plugin's own code, with a made-up Discord behind a made-up Sunbird. Time doesn't pass
//! by itself here, only when somebody sleeps. (The real WebAssembly in Sunbird's real runtime: see test-host.)

mod world;

use chat_exporter_core::engine::{at_once, now, Later};
use chat_exporter_core::export::{ExportOptions, Exporter, Format};
use chat_exporter_core::marks::Marks;
use chat_exporter_core::memory::MemorySource;
use chat_exporter_core::request::Request;
use chat_exporter_core::source::Quiet;
use chat_exporter_core::storage::MemoryStorage;
use chat_exporter_sunbird::discord::PIECE;
use chat_exporter_sunbird::host::{Host, HostClock, HostFile, HostFolder, NoAnswer, NoFile, NoPiece, Piece};
use chat_exporter_sunbird::progress::{Panel, PanelButton, Report};
use chat_exporter_sunbird::remembered::{self, Place};
use chat_exporter_sunbird::run::{run, Job, Options};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use world::*;

/// 2026-12-01T12:34:56.789Z
const START: u64 = 1_796_128_496_789;

type Files = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// What a Save window does
#[derive(Clone, Debug)]
enum Window {
    Pick(&'static str),
    Exists,
    Closed,
    Broken,
}

type Event = Box<dyn FnMut(&Fake, usize)>;

struct Fake {
    world: RefCell<World>,
    now: Cell<u64>,
    /// time doesn't even pass while sleeping
    frozen: Cell<bool>,
    user: Cell<Option<u64>>,
    unplugged: Cell<bool>,
    /// the memory is full after this many requests
    full_at: Cell<usize>,
    files: Files,
    folders: Cell<usize>,
    shown: Rc<Cell<usize>>,
    /// writes until the drive is full
    room: Rc<Cell<usize>>,
    windows: RefCell<VecDeque<Window>>,
    suggested: RefCell<Vec<String>>,
    store: RefCell<BTreeMap<String, String>>,
    store_works: Cell<bool>,
    /// called at every request with its number, and at every sleep with 0
    event: RefCell<Option<Event>>,
    cancel: Rc<Cell<bool>>,
    panels: RefCell<Vec<Panel>>,
}

struct FakeFile {
    at: usize,
    files: Files,
    room: Rc<Cell<usize>>,
}

struct FakeFolder {
    files: Files,
    room: Rc<Cell<usize>>,
    shown: Rc<Cell<usize>>,
}

fn create(files: &Files, room: &Rc<Cell<usize>>, name: &str) -> Result<Box<dyn HostFile>, NoFile> {
    // Sunbird's own rules for names
    assert!(name.len() <= 240 && !name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']), "{name}");
    if files.borrow().iter().any(|(n, _)| n == name) {
        return Err(NoFile::Exists);
    }
    files.borrow_mut().push((name.into(), Vec::new()));
    let at = files.borrow().len() - 1;
    Ok(Box::new(FakeFile { at, files: Rc::clone(files), room: Rc::clone(room) }))
}

impl HostFile for FakeFile {
    fn name(&self) -> String {
        self.files.borrow()[self.at].0.clone()
    }
    fn write(&self, data: Vec<u8>) -> Later<'_, Result<(), NoFile>> {
        if self.room.get() == 0 {
            return at_once(Err(NoFile::Disk));
        }
        self.room.set(self.room.get() - 1);
        self.files.borrow_mut()[self.at].1.extend(data);
        at_once(Ok(()))
    }
}

impl HostFolder for FakeFolder {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, NoFile> {
        create(&self.files, &self.room, name)
    }
    fn show(&self) -> Later<'_, Result<(), NoFile>> {
        self.shown.set(self.shown.get() + 1);
        at_once(Ok(()))
    }
}

impl Host for Fake {
    fn now(&self) -> u64 {
        self.now.get()
    }
    fn local_offset(&self, _: u64) -> Option<i32> {
        Some(3600)
    }
    fn current_user(&self) -> Option<u64> {
        self.user.get()
    }
    fn sleep(&self, ms: u32) -> Later<'_, ()> {
        if !self.frozen.get() {
            self.now.set(self.now.get() + u64::from(ms));
        }
        self.tell(0);
        at_once(())
    }
    fn memory_full(&self) -> bool {
        self.world.borrow().asked.len() >= self.full_at.get()
    }
    fn get(&self, path: String) -> Later<'_, Result<(u16, String), NoAnswer>> {
        assert!(path.starts_with('/') && !path.starts_with("/api"), "{path}");
        let n = self.world.borrow().asked.len() + 1;
        let answer =
            if self.unplugged.get() { Err(NoAnswer::Unreachable) } else { Ok(self.world.borrow_mut().answer(&path)) };
        self.tell(n);
        at_once(answer)
    }
    fn fetch(&self, url: String, from: u64, to: u64) -> Later<'_, Result<Piece, NoPiece>> {
        let FilePiece { status, headers, body } = self.world.borrow_mut().file(&url, from, to);
        self.tell(0);
        if body.len() > 64 << 20 {
            return at_once(Err(NoPiece::TooLarge));
        }
        at_once(Ok(Piece { status, headers, body }))
    }
    fn new_folder(&self) -> Result<Box<dyn HostFolder>, NoFile> {
        self.folders.set(self.folders.get() + 1);
        let (files, room, shown) = (Rc::clone(&self.files), Rc::clone(&self.room), Rc::clone(&self.shown));
        Ok(Box::new(FakeFolder { files, room, shown }))
    }
    fn save_as(&self, name: String) -> Later<'_, Result<Option<Box<dyn HostFile>>, NoFile>> {
        self.suggested.borrow_mut().push(name);
        at_once(match self.windows.borrow_mut().pop_front().expect("no window expected") {
            Window::Pick(name) => create(&self.files, &self.room, name).map(Some),
            Window::Exists => Err(NoFile::Exists),
            Window::Closed => Ok(None),
            Window::Broken => Err(NoFile::Dialog),
        })
    }
    fn stored(&self, key: &str) -> Option<String> {
        self.store.borrow().get(key).cloned()
    }
    fn store(&self, key: &str, json: &str) -> bool {
        if self.store_works.get() {
            self.store.borrow_mut().insert(key.into(), json.into());
        }
        self.store_works.get()
    }
    fn forget(&self, key: &str) {
        self.store.borrow_mut().remove(key);
    }
}

impl Fake {
    fn new() -> Self {
        Self {
            world: RefCell::new(World::fixture()),
            now: Cell::new(START),
            frozen: Cell::new(false),
            user: Cell::new(Some(ME)),
            unplugged: Cell::new(false),
            full_at: Cell::new(usize::MAX),
            files: Files::default(),
            folders: Cell::new(0),
            shown: Rc::default(),
            room: Rc::new(Cell::new(usize::MAX)),
            windows: RefCell::default(),
            suggested: RefCell::default(),
            store: RefCell::default(),
            store_works: Cell::new(true),
            event: RefCell::new(None),
            cancel: Rc::default(),
            panels: RefCell::default(),
        }
    }

    fn tell(&self, n: usize) {
        let taken = self.event.borrow_mut().take();
        if let Some(mut event) = taken {
            event(self, n);
            *self.event.borrow_mut() = Some(event);
        }
    }

    fn on(&self, event: impl FnMut(&Fake, usize) + 'static) {
        *self.event.borrow_mut() = Some(Box::new(event));
    }

    fn run(&self, place: Place, request: Request, options: &Options) -> Report {
        self.cancel.set(false);
        let folders = self.folders.get();
        let draw = |panel| self.panels.borrow_mut().push(panel);
        let ended = now(run(self, &Job { place, request }, options, &self.cancel, &draw));
        assert_eq!(self.stored("running"), None, "nothing is running anymore");
        assert_eq!(ended.folder.is_some(), self.folders.get() > folders);
        ended.report
    }

    fn chat(&self, id: &str, request: Request) -> Report {
        self.run(Place::Chat(id.into()), request, &Options::default())
    }

    fn made(&self) -> Vec<(String, Vec<u8>)> {
        self.files.take()
    }

    fn texts(&self) -> Vec<String> {
        self.panels.borrow().iter().map(|p| p.text.replace('\n', " ")).collect()
    }
}

fn all() -> Request {
    Request { all_channels: true, ..Request::default() }
}

fn new_only(request: Request) -> Request {
    Request { since_last: true, ..request }
}

fn as_text(data: &[u8]) -> String {
    String::from_utf8(data.to_vec()).unwrap()
}

// ---------- the same files as the core makes from the same server ----------
/// The core's own export of the made-up server, which its tests compare with the original plugin's
fn by_the_core(place: &Place, request: &Request, options: &Options) -> Vec<(String, Vec<u8>)> {
    let scope = match place {
        Place::Chat(id) if !request.all_channels => Some(id.as_str()),
        _ => None,
    };
    let source = MemorySource::from_json(&World::fixture().as_the_plugin_knows_it(scope)).unwrap();
    let (storage, settings) = (MemoryStorage::default(), options.for_core());
    let fake = Fake::new();
    let clock = HostClock(&fake);
    let exporter =
        Exporter { source: &source, progress: &Quiet, storage: &storage, clock: &clock, settings: &settings };
    let mut marks = Marks::default();
    match place {
        Place::Chat(id) => {
            let channel = source.channel(id).unwrap();
            let options = request.resolve(channel, &marks, &exporter).unwrap().options;
            match channel.guild_id.as_deref().filter(|_| request.all_channels) {
                Some(guild) => exporter.server(guild, &options, &mut marks),
                None => exporter.chat(channel, &options, &mut marks),
            };
        }
        Place::Server(id) => {
            let options = ExportOptions { format: request.format, ..ExportOptions::default() };
            exporter.server(id, &options, &mut marks);
        }
    }
    storage.files()
}

#[test]
fn every_kind_of_export_gives_the_same_files_as_the_core() {
    let places = [GENERAL, NEWS, THREAD, DM, GROUP].map(|id| Place::Chat(id.into()));
    let places = places.into_iter().chain([Place::Server(GUILD.into())]);
    let users = || vec![FOX.to_string()];
    let requests: [(&str, Request); 7] = [
        ("messages", Request::default()),
        ("links", Request { links: true, ..Request::default() }),
        ("only files", Request { only_files: true, ..Request::default() }),
        ("one person", Request { users: users(), message_links: Some(true), ..Request::default() }),
        ("pictures", Request { only_files: true, file_types: "images".into(), ..Request::default() }),
        ("since October", Request { from: "01.10.2026".into(), files: Some(false), ..Request::default() }),
        ("links and files of one", Request { links: true, only_files: true, users: users(), ..Request::default() }),
    ];
    let mut compared = 0;
    for place in places {
        for (what, request) in &requests {
            for format in [Format::Txt, Format::Html, Format::Json] {
                let mut request = Request { format: Some(format), ..request.clone() };
                let place = match &place {
                    Place::Server(_) => {
                        // like typing /exportchat channels: all in a chat of the server
                        request.all_channels = true;
                        Place::Chat(GENERAL.into())
                    }
                    chat => chat.clone(),
                };
                let what = format!("{place:?} {what} {format:?} all={}", request.all_channels);
                let fake = Fake::new();
                fake.frozen.set(true); // the export's own date is in it
                let options = Options { skip_duplicate_files: true, ..Options::default() };
                let report = fake.run(place.clone(), request.clone(), &options);
                let (made, want) = (fake.made(), by_the_core(&place, &request, &options));
                assert_eq!(made.len(), want.len(), "{what}: {report:?}");
                assert_eq!(report.saved, !want.is_empty(), "{what}");
                for ((name, data), (want_name, want)) in made.iter().zip(&want) {
                    assert_eq!(name, want_name, "{what}");
                    if data != want {
                        let at = data.iter().zip(want).position(|(a, b)| a != b).unwrap_or(0);
                        let around = |d: &[u8]| {
                            String::from_utf8_lossy(&d[at.saturating_sub(150)..(at + 100).min(d.len())]).into_owned()
                        };
                        panic!("{what}: {name} differs\n  plugin: {}\n  core:   {}", around(data), around(want));
                    }
                    compared += 1;
                }
            }
        }
    }
    assert!(compared > 100, "only {compared} files were compared");
}

// ---------- since_last ----------
#[test]
fn since_last_carries_on_also_after_a_restart_and_for_each_account_apart() {
    let fake = Fake::new();
    assert!(fake.chat(NEWS, Request::default()).fine);
    assert!(fake.chat(GENERAL, all()).saved);
    fake.made();
    let report = fake.chat(NEWS, new_only(Request::default()));
    assert!(report.text.starts_with("Nothing new since your last export") && report.fine, "{}", report.text);
    assert!(fake.made().is_empty() && !report.saved);

    fake.world.borrow_mut().post_later();
    let report = fake.chat(GENERAL, new_only(all()));
    assert!(report.saved && report.text.starts_with("2 new messages"), "{}", report.text);
    assert!(!fake.chat(GENERAL, new_only(all())).saved);

    // another account has exported nothing yet
    fake.user.set(Some(ME + 1));
    let report = fake.chat(NEWS, new_only(Request::default()));
    assert!(!report.fine && report.text.contains("no remembered export of this chat"), "{}", report.text);
    fake.user.set(Some(ME));
    assert!(remembered::load(&fake, ME).unwrap().0.len() == 2);
}

#[test]
fn marks_that_cannot_be_read_or_saved_are_said_and_never_overwritten() {
    let fake = Fake::new();
    let key = format!("marks:{ME}");
    fake.store.borrow_mut().insert(key.clone(), "{\"half".into());
    let report = fake.chat(NEWS, Request::default());
    assert!(report.saved && !report.fine && report.text.contains("couldn't be remembered"), "{}", report.text);
    assert_eq!(fake.stored(&key).unwrap(), "{\"half");

    let fake = Fake::new();
    fake.store_works.set(false);
    let report = fake.chat(NEWS, Request::default());
    assert!(report.saved && !report.fine && report.text.contains("couldn't be remembered"), "{}", report.text);
}

#[test]
fn an_export_that_was_cut_off_is_told_once() {
    let fake = Fake::new();
    let seen = Rc::new(RefCell::new(None));
    let there = Rc::clone(&seen);
    fake.on(move |fake, n| {
        if n == 8 {
            *there.borrow_mut() = fake.stored("running");
        }
    });
    fake.chat(GENERAL, all());
    let running = seen.borrow_mut().take().expect("it was saved while the export ran");
    fake.store.borrow_mut().insert("running".into(), running);
    assert_eq!(remembered::cut_off(&fake).as_deref(), Some("Paper Lantern Club"));
    assert_eq!(remembered::cut_off(&fake), None);
}

// ---------- when Discord has a bad day ----------
#[test]
fn slowing_down_and_errors_change_nothing_in_the_files() {
    let clean = Fake::new();
    clean.chat(GENERAL, all());
    let fake = Fake::new();
    fake.world.borrow_mut().fault = Some(Box::new(|n, path| match n % 6 {
        2 => Some(slow_down(0.3)),
        4 => Some((502, "<html>Bad Gateway</html>".into())),
        5 if path.contains("/threads/search") => Some((202, json!({ "retry_after": 1.5 }).to_string())),
        _ => None,
    }));
    let before = fake.now.get();
    let report = fake.chat(GENERAL, all());
    assert!(report.saved);
    let same = |files: Vec<(String, Vec<u8>)>| files.into_iter().map(|(_, data)| data).collect::<Vec<_>>();
    let (files, want) = (same(fake.made()), same(clean.made()));
    assert_eq!(as_text(&files[0]), as_text(&want[0]));
    // (the list of missing files in the zip has the time it was made)
    assert_eq!(files.iter().map(Vec::len).collect::<Vec<_>>(), want.iter().map(Vec::len).collect::<Vec<_>>());
    let (requests, waited) = (fake.world.borrow().asked.len() as u64, fake.now.get() - before);
    assert!(waited > requests * 1000, "after a 429 the pauses get longer: {waited} ms for {requests} requests");
}

#[test]
fn the_other_account_never_answers_for_this_one() {
    let clean = Fake::new();
    clean.chat(NEWS, Request::default());
    let fake = Fake::new();
    let mut asked_as_other = 0;
    fake.on(move |fake, n| {
        // switched while a request is under way, back after a while
        if n == 4 {
            fake.user.set(Some(ME + 1));
            fake.world.borrow_mut().fault = Some(Box::new(|_, _| Some((200, "[]".into()))));
        } else if n > 0 && fake.user.get() != Some(ME) {
            asked_as_other += 1;
        } else if n == 0 && fake.user.get() != Some(ME) && fake.now.get() > START + 30_000 {
            fake.user.set(Some(ME));
            fake.world.borrow_mut().fault = None;
        }
        assert_eq!(asked_as_other, 0);
    });
    assert!(fake.chat(NEWS, Request::default()).fine);
    assert_eq!(fake.made()[0].1, clean.made()[0].1);
    assert!(fake.texts().iter().any(|t| t.starts_with("Switch back to your other account")), "{:?}", fake.texts());

    // or the user gives up on it
    let fake = Fake::new();
    fake.on(|fake, n| match n {
        4 => fake.user.set(Some(ME + 1)),
        0 if fake.now.get() > START + 30_000 => fake.cancel.set(true),
        _ => {}
    });
    let report = fake.chat(NEWS, Request::default());
    assert!(report.saved && !report.fine && report.text.contains("older messages are missing"), "{}", report.text);
}

#[test]
fn without_a_connection_what_was_read_is_saved() {
    let fake = Fake::new();
    fake.on(|fake, n| fake.unplugged.set(fake.unplugged.get() || n == 4));
    let report = fake.chat(NEWS, Request::default());
    // (the files can still be fetched in this test)
    assert!(report.saved && report.text.starts_with("200 messages") && !report.fine, "{}", report.text);
    assert!(fake.texts().iter().any(|t| t.contains("trying again (2 of 20)")), "{:?}", fake.texts());
    assert!(remembered::load(&fake, ME).unwrap().0.is_empty(), "not remembered as finished");

    let fake = Fake::new();
    fake.unplugged.set(true);
    let report = fake.chat(NEWS, Request::default());
    assert_eq!((report.text.as_str(), report.saved), ("Discord can't be reached. Nothing was saved.", false));

    let fake = Fake::new();
    fake.user.set(None);
    assert!(fake.chat(NEWS, Request::default()).text.contains("isn't signed in yet"));
}

#[test]
fn what_was_read_is_saved_also_when_discord_only_has_errors_or_the_memory_is_full() {
    let fake = Fake::new();
    fake.world.borrow_mut().fault = Some(Box::new(|n, _| (n > 4).then(|| (503, "<html>".into()))));
    let report = fake.chat(NEWS, Request { files: Some(false), ..Request::default() });
    assert!(report.saved && report.text.starts_with("200 messages. But older messages are missing"), "{}", report.text);
    assert!(!report.fine && report.notes.iter().any(|n| n.contains("HTTP 503")), "{:?}", report.notes);
    assert!(remembered::load(&fake, ME).unwrap().0.is_empty(), "not remembered as finished");

    let fake = Fake::new();
    fake.full_at.set(4);
    let report = fake.chat(NEWS, Request { files: Some(false), ..Request::default() });
    assert!(report.saved && report.text.starts_with("200 messages. But older messages are missing"), "{}", report.text);
    assert!(!report.fine && report.notes.iter().any(|n| n.contains("fits into the memory")), "{:?}", report.notes);
    assert!(remembered::load(&fake, ME).unwrap().0.is_empty());
}

#[test]
fn a_server_that_was_not_really_read_is_not_called_nothing_new() {
    let fake = Fake::new();
    assert!(fake.chat(GENERAL, all()).saved);
    fake.world.borrow_mut().post_later();
    fake.world.borrow_mut().fault =
        Some(Box::new(|_, path| path.contains("/messages?").then(|| (503, "<html>".into()))));
    let report = fake.chat(GENERAL, new_only(all()));
    assert!(!report.saved && !report.fine, "{}", report.text);
    assert!(report.text.starts_with("Careful: ") && report.text.contains("couldn't be read"), "{}", report.text);
    fake.world.borrow_mut().fault = None;
    let report = fake.chat(GENERAL, new_only(all()));
    assert!(report.saved && report.text.starts_with("2 new messages"), "and nothing is skipped: {}", report.text);
}

#[test]
fn threads_that_discord_does_not_list_are_said_in_the_panel() {
    let fake = Fake::new();
    let refused = || (403, json!({ "message": "Missing Access" }).to_string());
    fake.world.borrow_mut().fault = Some(Box::new(move |_, path| path.contains("/threads/search").then(refused)));
    let report = fake.chat(GENERAL, all());
    assert!(report.saved && !report.fine, "{}", report.text);
    assert!(report.text.contains("threads of ") && report.text.contains("may be missing"), "{}", report.text);
}

/// Everything asked in an export of the server with 60 posts in its forum, which come 25 at a time
fn asked_with_many_posts(prepare: impl FnOnce(&Fake)) -> Vec<String> {
    let fake = Fake::new();
    fake.world.borrow_mut().many_posts(60);
    prepare(&fake);
    fake.chat(GENERAL, Request { files: Some(false), ..all() });
    let asked = fake.world.borrow().asked.clone();
    asked
}

#[test]
fn a_failed_page_of_threads_is_asked_for_again_and_not_the_ones_before_it() {
    let clean = asked_with_many_posts(|_| {});
    let last_pages = clean.iter().filter(|p| p.contains(FORUM) && p.contains("offset=50")).count();
    assert_eq!(last_pages, 2, "the list comes twice, three pages each time");
    let mut failed = false;
    let bumpy = asked_with_many_posts(|fake| {
        fake.world.borrow_mut().fault = Some(Box::new(move |_, path| {
            let now = path.contains("offset=50") && !std::mem::replace(&mut failed, true);
            now.then(|| slow_down(0.5))
        }));
    });
    // (the first try at offset 50 fails, and nothing else is different)
    assert_eq!(bumpy.len(), clean.len() + 1);
}

#[test]
fn a_cancel_stops_between_two_pages_of_threads() {
    let asked = asked_with_many_posts(|fake| {
        fake.on(|fake, n| {
            let second = n > 0 && fake.world.borrow().asked.last().is_some_and(|p| p.contains("offset=25"));
            fake.cancel.set(fake.cancel.get() || second);
        });
    });
    assert!(asked.last().unwrap().contains("offset=25"), "{:?}", asked.last());
}

#[test]
fn a_server_without_connection_is_done_in_minutes_and_nothing_is_forgotten() {
    let fake = Fake::new();
    // everything is listed, then the connection goes while messages are read
    fake.on(|fake, _| {
        let reading = fake.world.borrow().asked.last().is_some_and(|p| p.contains("/messages?"));
        fake.unplugged.set(fake.unplugged.get() || reading);
    });
    let report = fake.chat(GENERAL, all());
    assert!(report.saved && report.text.contains("channels couldn't be read"), "{}", report.text);
    let minutes = (fake.now.get() - START) / 60_000;
    assert!(minutes < 10, "it took {minutes} minutes");
    let first = as_text(&fake.made()[0].1);

    *fake.event.borrow_mut() = None;
    fake.unplugged.set(false);
    assert!(fake.chat(GENERAL, new_only(all())).saved);
    let second = as_text(&fake.made()[0].1);
    let clean = Fake::new();
    clean.chat(GENERAL, all());
    let whole = as_text(&clean.made()[0].1);
    let count = |text: &str| text.matches("] marigold_fox").count() + text.matches("] tin_whistle").count();
    assert!(count(&first) > 0 && count(&second) > 0);
    assert_eq!(count(&first) + count(&second), count(&whole));
}

#[test]
fn channels_that_cannot_be_exported_say_why() {
    let fake = Fake::new();
    for (id, why) in [(CATEGORY, "category"), (FORUM, "only has posts"), ("5", "doesn't exist")] {
        let report = fake.chat(id, Request::default());
        assert!(!report.saved && report.text.contains(why), "{}", report.text);
    }
    let report = fake.chat(DM, all());
    assert!(report.text.contains("only works in a server"), "{}", report.text);
    let report = fake.chat(NEWS, Request { from: "someday".into(), ..Request::default() });
    assert!(!report.saved && !report.text.is_empty());
    assert_eq!(fake.folders.get(), 0, "and leave no empty folder");
}

// ---------- files ----------
fn huge(bytes: u64) -> Fake {
    let fake = Fake::new();
    fake.world.borrow_mut().raw["messages"][GENERAL] = json!([]);
    fake.world.borrow_mut().post_huge(bytes);
    fake
}

/// The one file in a zip whose sizes stand behind the data (its name is about 50 bytes long)
fn has_whole_huge(zip: &[u8], bytes: u64) -> bool {
    let start = zip.len() - bytes as usize;
    let head = (0..start).find(|at| (0..64).all(|i| zip[at + i as usize] == huge_byte(i)));
    head.is_some_and(|head| (0..bytes).all(|i| zip[head + i as usize] == huge_byte(i)))
}

#[test]
fn big_files_come_in_pieces() {
    for bytes in [PIECE - 1, PIECE, PIECE * 2 + 12_345] {
        let fake = huge(bytes);
        // one piece breaks off, one is refused for a moment
        fake.world.borrow_mut().file_fault = Some(Box::new(move |n, _| match n {
            1 => Some(FilePiece { status: 429, headers: vec![("Retry-After".into(), "2".into())], body: vec![] }),
            2 if bytes > PIECE => {
                let headers = vec![("Content-Range".into(), format!("bytes 0-99/{bytes}"))];
                Some(FilePiece { status: 206, headers, body: vec![0; 100] })
            }
            _ => None,
        }));
        let report = fake.chat(GENERAL, Request::default());
        assert!(report.fine && report.text == "1 message, 1 file", "{} {:?}", report.text, report.notes);
        assert!(has_whole_huge(&fake.made()[1].1, bytes), "{bytes}");
        let fetched = fake.world.borrow().fetched.clone();
        assert!(fetched.iter().all(|(_, from, to)| to - from == PIECE), "{fetched:?}");
        let starts: Vec<u64> = fetched.iter().map(|(_, from, _)| from / PIECE).collect();
        assert_eq!(starts, if bytes > PIECE { vec![0, 0, 0, 1, 2] } else { vec![0, 0] });
    }
}

#[test]
fn without_pieces_files_up_to_64_mb_still_work() {
    let fake = huge(PIECE * 2);
    fake.world.borrow_mut().no_pieces = true;
    assert!(fake.chat(GENERAL, Request::default()).fine);
    assert!(has_whole_huge(&fake.made()[1].1, PIECE * 2));

    let fake = huge(PIECE * 5);
    fake.world.borrow_mut().no_pieces = true;
    let report = fake.chat(GENERAL, Request::default());
    assert!(report.saved && report.text.contains("1 file is missing"), "{}", report.text);
    assert!(report.notes.iter().any(|n| n.contains("too big: over 64 MB")), "{:?}", report.notes);
    assert_eq!(fake.world.borrow().fetched.len(), 1, "trying again wouldn't help");
}

#[test]
fn a_file_that_never_comes_is_asked_for_four_times() {
    let fake = huge(PIECE * 3);
    // the first piece comes, the second never does
    fake.world.borrow_mut().file_fault =
        Some(Box::new(|n, _| (n > 1).then(|| FilePiece { status: 503, ..FilePiece::default() })));
    let report = fake.chat(GENERAL, Request::default());
    assert!(report.saved && report.text.contains("1 file is missing"), "{}", report.text);
    assert!(report.notes.iter().any(|n| n.contains("HTTP 503 (tried 4 times)")), "{:?}", report.notes);
    let starts: Vec<u64> = fake.world.borrow().fetched.iter().map(|(_, from, _)| from / PIECE).collect();
    assert_eq!(starts, [0, 1, 1, 1, 1]);
}

#[test]
fn files_that_are_missing_after_an_export_that_counts_are_said() {
    let told = |report: &Report| report.notes.iter().any(|n| n.contains("since_last won't bring those"));
    let fake = Fake::new();
    let report = fake.chat(GENERAL, Request::default());
    assert!(report.text.contains("1 file is missing") && !told(&report), "it's gone from Discord: {:?}", report.notes);
    let fake = Fake::new();
    fake.world.borrow_mut().file_fault = Some(Box::new(|_, _| Some(FilePiece { status: 500, ..FilePiece::default() })));
    let report = fake.chat(NEWS, Request::default());
    assert!(told(&report) && remembered::load(&fake, ME).unwrap().0.len() == 1, "{:?}", report.notes);
    // an export of only the files doesn't count then, and says that instead
    let fake = Fake::new();
    fake.world.borrow_mut().file_fault = Some(Box::new(|_, _| Some(FilePiece { status: 500, ..FilePiece::default() })));
    let report = fake.chat(NEWS, Request { only_files: true, ..Request::default() });
    assert!(!told(&report) && remembered::load(&fake, ME).unwrap().0.is_empty(), "{:?}", report.notes);
}

#[test]
fn a_full_drive_is_said() {
    let fake = Fake::new();
    fake.room.set(0);
    let report = fake.chat(GENERAL, Request::default());
    assert!(!report.saved && report.text.contains("maybe the drive is full"), "{}", report.text);
    assert!(report.notes.iter().any(|n| n.contains("isn't complete")), "{:?}", report.notes);
    assert!(remembered::load(&fake, ME).unwrap().0.is_empty());

    // the messages still fit, the files don't
    fake.room.set(2);
    let report = fake.chat(GENERAL, Request::default());
    assert!(report.saved && report.text.contains("files are missing"), "{}", report.text);
}

// ---------- cancelling ----------
#[test]
fn a_cancel_saves_what_is_there_and_does_not_count() {
    let fake = Fake::new();
    fake.on(|fake, n| fake.cancel.set(fake.cancel.get() || n == 4));
    let report = fake.chat(NEWS, Request::default());
    assert!(report.saved && report.text.starts_with("200 messages. But"), "{}", report.text);
    assert!(report.text.contains("older messages are missing"), "{}", report.text);
    assert!(remembered::load(&fake, ME).unwrap().0.is_empty());

    for at in 1..=2 {
        let fake = Fake::new();
        fake.on(move |fake, n| fake.cancel.set(fake.cancel.get() || n == at));
        let report = fake.chat(NEWS, Request::default());
        assert!(!report.saved && fake.made().is_empty() && !report.fine, "{at}: {}", report.text);
    }
}

#[test]
fn a_cancel_while_files_come_keeps_the_messages_and_the_files_so_far() {
    let fake = Fake::new();
    fake.on(|fake, _| fake.cancel.set(fake.world.borrow().fetched.len() >= 3));
    let report = fake.chat(NEWS, Request::default());
    assert!(report.saved && report.text.starts_with("230 messages") && !report.fine, "{}", report.text);
    assert!(report.text.contains("files are missing") && !report.text.contains("older messages"), "{}", report.text);
    assert_eq!(remembered::load(&fake, ME).unwrap().0.len(), 1, "all messages are there, so it counts");
    let last = fake.panels.borrow().last().unwrap().clone();
    assert!(last.text.contains("Stopping") || last.text.contains("Almost done"), "{last:?}");
}

// ---------- where to save ----------
fn asking() -> Options {
    Options { ask_where: true, ..Options::default() }
}

fn with_windows(windows: &[Window]) -> Fake {
    let fake = Fake::new();
    fake.windows.borrow_mut().extend(windows.iter().cloned());
    fake
}

#[test]
fn a_save_window_for_the_text_and_one_for_the_files() {
    let fake = with_windows(&[Window::Exists, Window::Pick("my chat.txt"), Window::Pick("my files.zip")]);
    let asked_at = Rc::new(Cell::new(0));
    let first = Rc::clone(&asked_at);
    fake.on(move |fake, n| {
        if n > 0 && first.get() == 0 && !fake.suggested.borrow().is_empty() {
            first.set(n);
        }
    });
    let report = fake.run(Place::Chat(NEWS.into()), Request::default(), &asking());
    assert!(report.fine, "{}", report.text);
    assert_eq!(asked_at.get(), 4, "right after the first page (two requests before it are for the names)");
    let names: Vec<String> = fake.made().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["my chat.txt", "my files.zip"]);
    let suggested = fake.suggested.borrow();
    assert!(suggested[0].starts_with("[ChatExporter] ") && suggested[0].ends_with(".txt"), "{suggested:?}");
    assert!(suggested[1].ends_with(" (1).txt"), "{suggested:?}");
    assert_eq!(suggested[2], "my chat files.zip");
    assert_eq!((fake.folders.get(), fake.shown.get()), (0, 0));
}

#[test]
fn closing_the_save_window_ends_it() {
    let fake = with_windows(&[Window::Closed]);
    let report = fake.run(Place::Chat(NEWS.into()), Request::default(), &asking());
    assert_eq!((report.text.as_str(), report.saved), ("Export cancelled, nothing was saved.", false));
    assert_eq!(fake.world.borrow().asked.len(), 3, "one page, then no more reading");

    // only the files' window: the messages stay
    let fake = with_windows(&[Window::Pick("a.txt"), Window::Closed]);
    let report = fake.run(Place::Chat(NEWS.into()), Request::default(), &asking());
    assert!(report.saved && report.text.contains("files are missing"), "{}", report.text);
    assert!(report.notes.iter().any(|n| n.contains("you closed the Save window")), "{:?}", report.notes);
    assert_eq!(fake.made().len(), 1);
}

#[test]
fn a_window_that_cannot_be_shown_falls_back_to_the_folder() {
    let fake = with_windows(&[Window::Broken, Window::Broken]);
    let report = fake.run(Place::Chat(NEWS.into()), Request::default(), &asking());
    assert!(report.saved && fake.made().len() == 2 && fake.folders.get() == 1);
    assert!(report.notes.iter().any(|n| n.contains("exports folder")), "{:?}", report.notes);
}

#[test]
fn the_folder_opens_at_the_end_if_wanted() {
    let fake = Fake::new();
    fake.chat(DM, Request::default());
    assert_eq!((fake.folders.get(), fake.shown.get()), (1, 1));
    fake.run(Place::Chat(DM.into()), Request::default(), &Options { open_folder: false, ..Options::default() });
    assert_eq!((fake.folders.get(), fake.shown.get()), (2, 1));
}

#[test]
fn long_names_in_other_scripts_fit() {
    let fake = Fake::new();
    for c in fake.world.borrow_mut().raw["channels"].as_array_mut().unwrap() {
        c["name"] = "\u{8a9e}".repeat(100).into();
    }
    // (the made-up Sunbird refuses names over 240 bytes)
    assert!(fake.chat(GENERAL, Request::default()).saved);
    assert_eq!(fake.made().len(), 2);
}

// ---------- the panel ----------
#[test]
fn the_panel_tells_how_far_it_is() {
    let fake = Fake::new();
    fake.chat(GENERAL, all());
    let panels = fake.panels.borrow();
    assert!(panels.iter().all(|p| p.bar.is_some_and(|bar| (0.0..=1.0).contains(&bar))));
    assert!(panels.iter().all(|p| p.text.lines().count() <= 3 && p.text.lines().all(|l| l.chars().count() <= 32)));
    assert!(panels.iter().skip(2).all(|p| p.title.starts_with("Exporting Paper Lantern")), "{panels:?}");
    assert!(panels.iter().all(|p| p.buttons == [PanelButton::Cancel]));
    let has = |what: &str| fake.texts().iter().any(|t| t.contains(what));
    assert!(has("Finding threads...") && has("Read ") && has("Downloading "), "{:?}", fake.texts());
}
