// ChatExporter for Sunbird, test host. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What a user could do with the plugin, and what has to come out.

use crate::host::*;
use crate::world::*;
use chat_exporter_core::export::{Exporter, Format, Settings};
use chat_exporter_core::marks::Marks;
use chat_exporter_core::memory::MemorySource;
use chat_exporter_core::request::Request;
use chat_exporter_core::source::Quiet;
use chat_exporter_core::storage::MemoryStorage;
use chat_exporter_desktop::SystemClock;
use phoenix_runtime::arguments::Value;
use phoenix_runtime::{Chosen, MenuTarget, PluginState, wasm};
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum When {
    Always,
    /// takes minutes: only with "all", or by its name
    Long,
    /// needs so much memory that only its name starts it
    ByName,
}

pub struct Scenario {
    pub name: &'static str,
    pub when: When,
    pub setup: Setup,
    pub run: fn(),
}

const fn usual(name: &'static str, run: fn()) -> Scenario {
    Scenario { name, when: When::Always, setup: Setup { panels: Panels::AboveName, before: |_| {} }, run }
}

pub const ALL: [Scenario; 19] = [
    usual("page", page),
    usual("menus", menus),
    usual("every-kind", every_kind),
    usual("typing", typing),
    usual("bad-day", bad_day),
    usual("cancel", cancel),
    usual("cancel-files", cancel_files),
    usual("other-account", other_account),
    usual("turned-off", turned_off),
    usual("save-windows", save_windows),
    usual("big-file", big_file),
    usual("details", details),
    usual("settings", settings),
    Scenario {
        setup: Setup { panels: Panels::AboveName, before: spoil_storage },
        ..usual("broken-storage", broken_storage)
    },
    Scenario { setup: Setup { panels: Panels::Floating, before: |_| {} }, ..usual("floating-panel", other_panels) },
    Scenario { setup: Setup { panels: Panels::None, before: |_| {} }, ..usual("no-panel", no_panel) },
    Scenario { when: When::Long, ..usual("endless-html", || endless(300_000, "html")) },
    Scenario { when: When::Long, ..usual("endless-json", || endless(100_000, "json")) },
    Scenario { when: When::ByName, ..usual("full-memory", full_memory) },
];

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

const YES: Value = Value::Boolean(true);

// ---------- compared with the core ----------
/// The core's own files of the same server
fn by_the_core(channel: &str, request: &Request) -> Vec<Vec<u8>> {
    let scope = Some(channel).filter(|_| !request.all_channels);
    let source = MemorySource::from_json(&desk().world.as_the_plugin_knows_it(scope)).unwrap();
    let (storage, settings, mut marks) = (MemoryStorage::default(), Settings::default(), Marks::default());
    let exporter =
        Exporter { source: &source, progress: &Quiet, storage: &storage, clock: &SystemClock, settings: &settings };
    let channel = source.channel(channel).unwrap();
    let options = request.resolve(channel, &marks, &exporter).unwrap().options;
    match channel.guild_id.as_deref().filter(|_| request.all_channels) {
        Some(guild) => exporter.server(guild, &options, &mut marks),
        None => exporter.chat(channel, &options, &mut marks),
    };
    storage.files().into_iter().map(|(_, data)| data).collect()
}

/// (the export's own time isn't the same)
fn without_the_time(data: &[u8]) -> String {
    let text = String::from_utf8_lossy(data);
    let cut = |line: &str| {
        for (start, len) in [(" exported ", 20), ("\"exportedAt\": ", 26)] {
            if let Some(at) = line.find(start) {
                return format!("{}{}", &line[..at], &line[at + start.len() + len..]);
            }
        }
        line.to_string()
    };
    text.lines().map(cut).collect::<Vec<_>>().join("\n")
}

fn assert_same(made: &[(String, Vec<u8>)], want: &[Vec<u8>], what: &str) {
    assert_eq!(made.len(), want.len(), "{what}: {:?}", made.iter().map(|(n, _)| n).collect::<Vec<_>>());
    for ((name, data), want) in made.iter().zip(want) {
        if name.ends_with(".zip") {
            // the list of missing files in it has a time of its own
            assert_eq!(data.len(), want.len(), "{what}: {name}");
            continue;
        }
        let (got, want) = (without_the_time(data), without_the_time(want));
        let differs = got.lines().zip(want.lines()).find(|(a, b)| a != b);
        assert!(got == want, "{what}: {name} differs: {differs:?}");
    }
}

fn as_text(files: &[(String, Vec<u8>)]) -> String {
    String::from_utf8(files[0].1.clone()).unwrap()
}

// ---------- the scenarios ----------
/// What Sunbird lists about the plugin
fn page() {
    let plugin = phoenix_runtime::plugins().into_iter().find(|p| p.name == PLUGIN).unwrap();
    println!("  version {:?}, by {:?}", plugin.header.version, plugin.header.author);
    println!("  asks for {:?}", plugin.permissions);
    let settings: Vec<String> = plugin.settings.iter().map(|s| s.key.clone()).collect();
    println!("  settings {settings:?}");
    assert_eq!(settings.len(), 10);
    assert_eq!(plugin.permissions.len(), 3, "exactly: read Discord, the web, save files");
    assert_eq!(desk().commands, ["exportchat"]);
    assert_eq!(desk().rows.len(), 9);
    // off and on again takes everything back and brings it again
    turn(false);
    assert!(desk().rows.is_empty() && desk().commands.is_empty());
    turn(true);
    assert!(desk().rows.len() == 9 && matches!(state(), PluginState::On));
    assert!(desk().world.asked.is_empty(), "nothing is asked of Discord until an export starts");
}

fn menus() {
    let label = |target, id: &str| menu(target, id).map(|(_, label, children)| (label, children));
    let plain = |label: &str| Some((label.to_string(), Vec::new()));
    assert_eq!(label(MenuTarget::Channel, NEWS), plain("Export chat"));
    press_menu(MenuTarget::Channel, NEWS, None);
    wait_until("the cancel row", 5, || label(MenuTarget::Channel, NEWS) == plain("Cancel export"));
    assert_eq!(label(MenuTarget::Channel, GENERAL), plain("Export chat"), "the others stay as they are");
    assert_eq!(wait_for_end(30), ("Saved #\u{1f4e2}\u{30fb}news".into(), "230 messages, 6 files".into()));
    let files = newest_folder();
    assert_same(&files, &by_the_core(NEWS, &Request::default()), "news");
    println!("  saved {:?}", files.iter().map(|(name, data)| (name, data.len())).collect::<Vec<_>>());

    // now there's something to carry on from
    let (row, children) = label(MenuTarget::Channel, NEWS).unwrap();
    assert!(
        row == "Export chat" && children[0] == "Everything" && children[1].starts_with("New since "),
        "{children:?}"
    );
    println!("  submenu {children:?}");
    press_menu(MenuTarget::Channel, NEWS, Some(1));
    let nothing = || panel().is_some_and(|(_, text)| text.starts_with("Nothing new since your last"));
    wait_until("nothing new", 20, nothing);
    assert_eq!(desk().folders.len(), 1, "no empty folder");
    desk().world.post_later();
    press_menu(MenuTarget::Channel, GENERAL, None);
    wait_until("#general", 30, || panel().is_some_and(|(title, _)| title == "Saved #general"));

    // a whole server, twice
    assert_eq!(label(MenuTarget::Guild, GUILD), plain("Export all channels"));
    press_menu(MenuTarget::Guild, GUILD, None);
    wait_until("the server", 60, || panel().is_some_and(|(title, _)| title.starts_with("Saved Paper Lantern")));
    let all = Request { all_channels: true, ..Request::default() };
    assert_same(&newest_folder(), &by_the_core(GENERAL, &all), "all channels");
    assert_eq!(label(MenuTarget::Guild, GUILD).unwrap().1.len(), 2);

    // a person: the DMs are asked for when the first menu opens
    let people = desk().world.asked.iter().filter(|p| p.contains("@me")).count();
    assert_eq!(people, 0);
    assert_eq!(label(MenuTarget::User, FOX), None);
    wait_until("the DMs", 5, || label(MenuTarget::User, FOX) == plain("Export chat"));
    assert_eq!(label(MenuTarget::User, "42"), None, "nobody to have a DM with");
    press_menu(MenuTarget::User, FOX, None);
    wait_until("the DM", 20, || panel().is_some_and(|(title, _)| title == "Saved Marigold <3"));
    assert_same(&newest_folder(), &by_the_core(DM, &Request::default()), "DM");
    press_menu(MenuTarget::Channel, GROUP, None);
    wait_until("the group", 20, || panel().is_some_and(|(title, _)| title.starts_with("Saved Marigold <3, ")));
    assert_same(&newest_folder(), &by_the_core(GROUP, &Request::default()), "group");

    // off and on: the marks are still there
    turn(false);
    turn(true);
    assert_eq!(label(MenuTarget::Channel, NEWS).unwrap().1.len(), 2);
}

/// Every option of the command, on a channel, a thread and the whole server
fn every_kind() {
    let fox = || Value::User(FOX.parse().unwrap());
    let users = vec![FOX.to_string()];
    let usual = Request::default;
    let cases: Vec<(&str, Vec<(&str, Value)>, Request)> = vec![
        (GENERAL, vec![("format", text("html"))], Request { format: Some(Format::Html), ..usual() }),
        (GENERAL, vec![("format", text("json"))], Request { format: Some(Format::Json), ..usual() }),
        (THREAD, vec![], usual()),
        (NEWS, vec![("from", text("01.10.2026")), ("to", text("20.10.2026"))], {
            Request { from: "01.10.2026".into(), to: "20.10.2026".into(), ..usual() }
        }),
        (GENERAL, vec![("user", fox()), ("message_links", YES)], {
            Request { users: users.clone(), message_links: Some(true), ..usual() }
        }),
        (GENERAL, vec![("links", YES), ("format", text("html"))], {
            Request { links: true, format: Some(Format::Html), ..usual() }
        }),
        (GENERAL, vec![("only_files", YES), ("file_types", text("images, pdf"))], {
            Request { only_files: true, file_types: "images, pdf".into(), ..usual() }
        }),
        (GENERAL, vec![("files", Value::Boolean(false))], Request { files: Some(false), ..usual() }),
        (GENERAL, vec![("channels", text("all")), ("format", text("html"))], {
            Request { all_channels: true, format: Some(Format::Html), ..usual() }
        }),
        (GENERAL, vec![("channels", text("all")), ("links", YES), ("only_files", YES), ("format", text("json"))], {
            Request { all_channels: true, links: true, only_files: true, format: Some(Format::Json), ..usual() }
        }),
    ];
    for (channel, options, request) in cases {
        let names: Vec<&str> = options.iter().map(|(name, _)| *name).collect();
        let had = desk().folders.len();
        let said = command(channel, &options);
        assert!(said.starts_with("Exporting "), "{names:?}: {said}");
        wait_until("a folder", 60, || desk().folders.len() > had);
        wait_for_end(10);
        assert_same(&newest_folder(), &by_the_core(channel, &request), &format!("{names:?}"));
        println!("  {names:?}: {said} {:?}", panel().unwrap().1);
    }
    command(NEWS, &[("since_last", YES), ("user", fox())]);
    wait_until("the last one", 10, || panel().unwrap().1.starts_with("Nothing new from marigold_fox since"));
}

fn typing() {
    let suggest = |option: &str, typed: &str| -> Vec<(String, String)> {
        let found = wasm::commands::suggest("exportchat", option, typed.into(), Vec::new(), NEWS.parse().ok());
        found.expect("suggestions in time").into_iter().map(|s| (s.label, s.value)).collect()
    };
    assert_eq!(suggest("from", "15.09.2026"), [("Tue, 15 Sept 2026, 00:00".into(), "15.09.2026".into())]);
    assert_eq!(suggest("from", "").len(), 4);
    assert_eq!(suggest("file_types", "vid")[0].1, "videos");

    // mistakes start nothing
    for (channel, options, why) in [
        (NEWS, vec![("from", text("someday"))], "someday"),
        (NEWS, vec![("from", text("7d")), ("since_last", YES)], "not both"),
        (NEWS, vec![("since_last", YES)], "no remembered export"),
        (NEWS, vec![("only_files", YES), ("files", Value::Boolean(false))], "nothing to export"),
        (NEWS, vec![("file_types", text("constructor"))], "constructor"),
    ] {
        let said = command(channel, &options);
        assert!(said.contains(why), "{options:?}: {said}");
        println!("  {said}");
    }
    assert!(panel().is_none() && desk().world.asked.is_empty());

    // Sunbird can't always say which server a channel is in: then the export finds out
    desk().knows_guilds = false;
    assert_eq!(command(DM, &[("channels", text("all"))]), "Exporting all channels...");
    assert!(wait_for_end(10).1.contains("\"All channels\" only works"), "{:?}", panel());
    assert_eq!(command(GENERAL, &[("channels", text("all"))]), "Exporting all channels...");
    wait_until("the server", 60, || panel().is_some_and(|(title, _)| title.starts_with("Saved Paper Lantern")));

    // typing it again cancels, elsewhere it says why not
    command(NEWS, &[]);
    assert!(command(DM, &[]).contains("Another export is running"));
    assert!(command(NEWS, &[]).starts_with("Stopping"));
    wait_for_end(10);
}

fn bad_day() {
    desk().world.fault = Some(Box::new(|n, path| match n % 5 {
        1 => Some(slow_down(0.2)),
        3 => Some((502, "<html>Bad Gateway</html>".into())),
        4 if path.contains("/threads/search") => Some((202, "{\"retry_after\": 0.3}".into())),
        0 if n < 20 => Some((0, String::new())),
        _ => None,
    }));
    command(GENERAL, &[("channels", text("all"))]);
    wait_until("the server", 400, || panel().is_some_and(|(title, _)| title.starts_with("Saved ")));
    let all = Request { all_channels: true, ..Request::default() };
    assert_same(&newest_folder(), &by_the_core(GENERAL, &all), "all channels");
    let seen = desk().shown.iter().any(|s| s.text.replace('\n', " ").contains("trying again"));
    assert!(seen, "the user sees that it's trying again");
}

fn cancel() {
    desk().world.endless = 1_000_000;
    command(ENDLESS, &[]);
    wait_until("some pages", 20, || desk().world.asked.len() > 12);
    let at = Instant::now();
    press("Cancel");
    let (title, said) = wait_for_end(10);
    println!("  stopped {:?} after the press: {title}, {said}", at.elapsed());
    assert!(desk().shown.iter().any(|s| s.text.starts_with("Stopping") && s.buttons.is_empty()));
    assert!(at.elapsed() < Duration::from_secs(2));
    assert!(title == "Saved #endless" && said.contains("older messages are missing"), "{said}");
    assert!(as_text(&newest_folder()).contains("message 999999:"));
    // it doesn't count, so there's still nothing to carry on from
    assert!(menu(MenuTarget::Channel, ENDLESS).unwrap().2.is_empty());
}

fn cancel_files() {
    desk().world.file_fault = Some(Box::new(|n, _| (n > 2).then(|| FilePiece { status: 503, ..FilePiece::default() })));
    command(NEWS, &[]);
    wait_until("two files", 20, || desk().world.fetched.len() > 2);
    press("Cancel");
    let (_, said) = wait_for_end(10);
    assert!(said.starts_with("230 messages, 2 files. But 4 files are missing"), "{said}");
    assert!(desk().folders.len() == 1 && newest_folder().len() == 2);
}

fn other_account() {
    desk().world.fault = Some(Box::new(|n, _| {
        assert!(n != 6, "asked as the other account");
        None
    }));
    command(NEWS, &[]);
    wait_until("the first page", 10, || desk().world.asked.len() >= 3);
    desk().front = ME + 1;
    wait_until("the hint", 10, || panel().unwrap().1.starts_with("Switch back to your other account"));
    println!("  {:?}", panel().unwrap());
    sleep(Duration::from_millis(2500));
    let asked = desk().world.asked.len();
    assert!(asked <= 5, "{asked}");
    desk().world.fault = None;
    desk().front = ME;
    assert_eq!(wait_for_end(20).1, "230 messages, 6 files");
    assert_same(&newest_folder(), &by_the_core(NEWS, &Request::default()), "news");
}

fn turned_off() {
    desk().world.endless = 1_000_000;
    command(ENDLESS, &[]);
    wait_until("some pages", 20, || desk().world.asked.len() > 8);
    turn(false);
    assert!(panel().is_none(), "the panel goes with the plugin");
    let asked = desk().world.asked.len();
    sleep(Duration::from_secs(1));
    assert_eq!(desk().world.asked.len(), asked, "and nothing is asked anymore");
    turn(true);
    wait_until("the hint", 20, || !desk().banners.is_empty());
    println!("  {:?}", desk().banners);
    assert!(desk().banners[0].contains("#endless was cut off"));
    command(NEWS, &[]);
    assert_eq!(wait_for_end(20).0, "Saved #\u{1f4e2}\u{30fb}news");
    turn(false);
    turn(true);
    sleep(Duration::from_secs(6));
    assert_eq!(desk().banners.len(), 1, "told once");
}

fn save_windows() {
    phoenix_runtime::set_setting(PLUGIN, "save-to", Chosen::Text("ask".into()));
    settle();
    let dir = std::env::temp_dir().join(format!("chat-exporter-windows-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let there = dir.join("there already.txt");
    std::fs::write(&there, "mine").unwrap();
    let (text, zip) = (dir.join("my chat.txt"), dir.join("my files.zip"));
    desk().windows.extend([Some(there.clone()), Some(text.clone()), Some(zip.clone())]);
    command(NEWS, &[]);
    assert_eq!(wait_for_end(20).1, "230 messages, 6 files");
    println!("  suggested {:?}", desk().suggested);
    assert_eq!(std::fs::read(&there).unwrap(), b"mine", "a file that exists is never touched");
    let want = by_the_core(NEWS, &Request::default());
    assert_eq!(std::fs::read(&text).unwrap(), want[0]);
    assert_eq!(std::fs::read(&zip).unwrap(), want[1]);
    assert!(desk().folders.is_empty());

    desk().windows.push_back(None);
    let asked = desk().world.asked.len();
    command(GENERAL, &[]);
    wait_until("the cancel", 20, || panel().is_some_and(|(_, text)| text == "Export cancelled, nothing was saved."));
    assert!(desk().world.asked.len() - asked <= 4);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn big_file() {
    const BYTES: u64 = 150 * 1024 * 1024 + 77;
    desk().world.raw["messages"][GENERAL] = Vec::<u8>::new().into();
    desk().world.post_huge(BYTES);
    desk().world.file_fault =
        Some(Box::new(|n, _| (n == 4).then(|| FilePiece { status: 500, ..FilePiece::default() })));
    let at = Instant::now();
    command(GENERAL, &[]);
    assert_eq!(wait_for_end(120).1, "1 message, 1 file");
    println!("  150 MB in {:.1} s", at.elapsed().as_secs_f32());
    let zip = &newest_folder()[1].1;
    let head = (0..200).find(|at| (0..64).all(|i| zip[at + i] == huge_byte(i as u64))).expect("the file is in the zip");
    assert!((0..BYTES).all(|i| zip[head + i as usize] == huge_byte(i)), "byte for byte");
    let largest = desk().world.fetched.iter().map(|(_, from, to)| to - from).max();
    assert_eq!(largest, Some(16 << 20));
}

fn details() {
    command(GENERAL, &[("channels", text("all")), ("from", text("01.01.2026"))]);
    wait_until("the server", 60, || panel().is_some_and(|(title, _)| title.starts_with("Saved ")));
    let (title, said) = panel().unwrap();
    println!("  {title} / {said}");
    assert!(said.contains("1 channel couldn't be read") && said.contains("1 file is missing"), "{said}");
    press("Details");
    wait_until("the window", 5, || !desk().dialogs.is_empty());
    let page = desk().dialogs[0].clone();
    let notes = dialog_texts(&page);
    println!("  {:?}: {:?}", page.title, page.dialog.as_ref().unwrap().subtitle);
    notes.iter().for_each(|note| println!("  - {note}"));
    assert!(notes.iter().any(|n| n.contains("Couldn't read #half-locked: no permission")));
    press("Open folder");
    wait_until("the folder again", 5, || desk().folders.len() == 2);
    let folders = desk().folders.clone();
    assert_eq!(folders[0], folders[1]);
    press("Close");
    wait_until("the panel closes", 5, || panel().is_none());
}

fn settings() {
    let set = |key: &str, value: Chosen| {
        phoenix_runtime::set_setting(PLUGIN, key, value);
        settle();
    };
    set("format", Chosen::Text("html".into()));
    set("save-files", Chosen::Switch(false));
    set("max-messages", Chosen::Number(5.0));
    set("message-links", Chosen::Switch(true));
    set("dates", Chosen::Text("month-first".into()));
    command(NEWS, &[]);
    assert_eq!(wait_for_end(20).1, "5 messages");
    let files = newest_folder();
    assert!(files.len() == 1 && files[0].0.ends_with(".html"));
    let html = as_text(&files);
    assert!(html.contains("jump to message") && (html.contains(" AM</span>") || html.contains(" PM</span>")));
    set("open-folder", Chosen::Switch(false));
    command(GENERAL, &[("format", text("txt")), ("files", YES)]);
    wait_until("the second", 20, || panel().is_some_and(|(title, _)| title == "Saved #general"));
    assert_eq!(desk().folders.len(), 1);
}

/// A folder where Sunbird's storage file should be: nothing can be read or saved
fn spoil_storage(home: &Path) {
    std::fs::create_dir_all(home.join("storage").join(format!("{PLUGIN}.json"))).unwrap();
}

fn broken_storage() {
    command(NEWS, &[]);
    let (title, said) = wait_for_end(20);
    println!("  {title} / {said}");
    assert!(title.starts_with("Saved ") && said.contains("couldn't be remembered"), "{said}");
    assert_eq!(newest_folder().len(), 2);
}

fn other_panels() {
    command(NEWS, &[]);
    let (title, said) = wait_for_end(20);
    assert_eq!((title.as_str(), said.as_str()), ("Saved #\u{1f4e2}\u{30fb}news", "230 messages, 6 files"));
    let bars = desk().shown.iter().filter_map(|s| s.value).collect::<Vec<_>>();
    assert!(bars.len() > 3 && bars.iter().any(|v| *v > 0.0), "{bars:?}");
    press("Open folder");
    wait_until("the folder again", 5, || desk().folders.len() == 2);
    desk().world.endless = 1_000_000;
    command(ENDLESS, &[]);
    wait_until("some pages", 20, || desk().world.asked.len() > 20);
    press("Cancel");
    assert_eq!(wait_for_end(10).0, "Saved #endless");
}

fn no_panel() {
    command(NEWS, &[]);
    wait_until("the end", 20, || desk().toasts.iter().any(|t| t.starts_with("Saved ")));
    println!("  {:?}", desk().toasts);
    assert_eq!(desk().toasts.len(), 3, "the answer, the start and the end");
}

/// A very long chat, while somebody opens menus all the time
fn endless(messages: usize, format: &str) {
    desk().world.endless = messages;
    desk().answer_ms = 0;
    let (start, before) = (Instant::now(), peak_memory());
    command(ENDLESS, &[("format", text(format)), ("files", Value::Boolean(false))]);
    let (mut asked, mut unanswered, mut slowest) = (0, 0, Duration::ZERO);
    let row = desk().rows.iter().find(|r| r.target == MenuTarget::Channel).unwrap().id;
    let mut reading = None;
    wait_until("the end", 3000, || {
        let at = Instant::now();
        let answer = phoenix_runtime::wasm_menu_asked(row, MenuTarget::Channel, NEWS.parse().unwrap());
        (asked, slowest) = (asked + 1, slowest.max(at.elapsed()));
        unanswered += usize::from(answer.is_none());
        assert!(matches!(state(), PluginState::On), "Sunbird stopped the plugin: {:?}", state());
        if reading.is_none() && desk().world.asked.len() > messages / 100 {
            reading = Some(start.elapsed());
        }
        sleep(Duration::from_millis(30));
        panel().is_some_and(|(title, _)| title.starts_with("Saved "))
    });
    let (all, read) = (start.elapsed(), reading.unwrap_or_default());
    println!("  {messages} messages as {format}: read in {read:.0?}, written in {:.1?}", all - read);
    println!("  memory: {before} MB before, {} MB at most", peak_memory());
    assert!(desk().shown.iter().any(|s| s.text == "Writing the file..." && s.value > Some(0.5)));
    println!("  menus asked {asked} times, {unanswered} without an answer, slowest {slowest:.1?}");
    assert!(unanswered * 50 <= asked, "more than 2 % of the menus stay without our rows");
    let file = as_text(&newest_folder());
    println!("  {} MB", file.len() / 1_000_000);
    assert!(file.contains("message 0:") && file.contains(&format!("message {}:", messages - 1)));
}

/// A chat that doesn't fit into 4 GB: 125,000 messages of about 20 KB. Needs 5 GB of free memory.
/// (Only their links are written, so the file stays small.)
fn full_memory() {
    phoenix_runtime::set_setting(PLUGIN, "delay", Chosen::Number(100.0));
    settle();
    desk().world.endless = 1_000_000;
    desk().world.endless_words = 125;
    desk().answer_ms = 0;
    command(ENDLESS, &[("links", YES), ("files", Value::Boolean(false))]);
    wait_until("the end", 2900, || {
        assert!(matches!(state(), PluginState::On), "Sunbird stopped the plugin: {:?}", state());
        sleep(Duration::from_millis(200));
        panel().is_some_and(|(title, _)| title.starts_with("Saved "))
    });
    let (_, said) = panel().unwrap();
    println!("  {said}, {} requests, {} MB at most", desk().world.asked.len(), peak_memory());
    assert!(said.contains("older messages are missing"), "{said}");
    press("Details");
    wait_until("the window", 5, || !desk().dialogs.is_empty());
    let notes = dialog_texts(&desk().dialogs[0]);
    assert!(notes.iter().any(|n| n.contains("as much as fits into the memory")), "{notes:?}");
    // what it took is free again, although the memory doesn't get smaller: the next export is complete
    command(NEWS, &[]);
    wait_until("#news", 60, || panel().is_some_and(|(title, _)| title.contains("news") && title.starts_with("Saved")));
    assert_eq!(panel().unwrap().1, "230 messages, 6 files");
}
