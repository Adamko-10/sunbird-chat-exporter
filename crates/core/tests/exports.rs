// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Whole exports: the same typed options on the same made-up server must give the same notes, the same files
//! (zips included, byte for byte) and the same remembered "last export" as the original plugin's /exportchat.

mod common;

use chat_exporter_core::export::{AsyncExporter, Exporter, Format, Settings};
use chat_exporter_core::marks::Marks;
use chat_exporter_core::model::Channel;
use chat_exporter_core::request::Request;
use chat_exporter_core::source::Progress;
use chat_exporter_core::storage::MemoryStorage;
use chat_exporter_core::time::Locale;
use common::late::{wait_for, AddOnly, Late};
use common::{fixture, fixture_bytes, list, text, world, Berlin};
use serde_json::Value;
use std::cell::RefCell;

const CANCEL_HINT: &str = " Run /exportchat again to cancel.";

#[derive(Default)]
struct Notes(RefCell<Vec<String>>);

impl Progress for Notes {
    fn update(&self, fraction: Option<f64>, text: &str) {
        assert!(fraction.is_none_or(|f| (0.0..=1.0).contains(&f)), "{fraction:?} at {text}");
    }
    fn note(&self, text: &str) {
        self.0.borrow_mut().push(text.to_string());
    }
}

fn request(args: &Value) -> Request {
    let string = |key: &str| args[key].as_str().unwrap_or("").to_string();
    let yes = |key: &str| args[key] == Value::Bool(true);
    Request {
        from: string("from"),
        to: string("to"),
        since_last: yes("since_last"),
        users: ["user", "user2"].map(string).to_vec(),
        all_channels: args["channels"] == "all",
        links: yes("links"),
        only_files: yes("only_files"),
        files: args["files"].as_bool(),
        file_types: string("file_types"),
        message_links: args["message_links"].as_bool(),
        format: Format::from_name(&string("format")),
    }
}

fn settings(scenario: &Value) -> Settings {
    let given = &scenario["settings"];
    let usual = Settings::default();
    let flag = |key: &str, usual: bool| given[key].as_bool().unwrap_or(usual);
    Settings {
        save_files: flag("saveFiles", usual.save_files),
        embed_images: flag("embedImages", usual.embed_images),
        skip_duplicate_files: flag("skipDuplicateFiles", usual.skip_duplicate_files),
        max_messages: given["maxMessages"].as_u64().map(|n| n as usize),
        system_locale: Locale::from_tag(text(&scenario["sysLocale"])),
        discord_locale: Locale::from_tag(text(&scenario["discordLocale"])),
        ..usual
    }
}

fn run(exporter: &Exporter, late: bool, notes: &Notes, channel: &Channel, request: &Request, marks: &mut Marks) {
    match request.resolve(channel, marks, exporter) {
        Err(why) => notes.note(&why),
        Ok(resolved) => {
            notes.note(&(resolved.started + CANCEL_HINT));
            let (guild, options) = (channel.guild_id.as_deref().filter(|_| request.all_channels), &resolved.options);
            let Exporter { source, progress, storage, clock, settings } = *exporter;
            let (source, storage) = (Late::new(source), AddOnly(storage));
            let slowly = AsyncExporter { source: &source, progress, storage: &storage, clock, settings };
            let done = match guild {
                Some(guild) if late => wait_for(slowly.server(guild, options, marks)),
                None if late => wait_for(slowly.chat(channel, options, marks)),
                Some(guild) => exporter.server(guild, options, marks),
                None => exporter.chat(channel, options, marks),
            };
            assert!(!late || done.saved.is_none() || source.breaths.get() > 0, "others never get a turn");
        }
    }
}

/// The first place where two files differ, with a bit around it
fn first_difference(got: &[u8], want: &[u8]) -> String {
    let at = got.iter().zip(want).position(|(a, b)| a != b).unwrap_or(got.len().min(want.len()));
    let around = |data: &[u8]| {
        String::from_utf8_lossy(&data[at.saturating_sub(80).min(data.len())..(at + 80).min(data.len())]).into_owned()
    };
    format!("at byte {at} of {} / {}\n   rust: {:?}\n   ts:   {:?}", got.len(), want.len(), around(got), around(want))
}

/// The links in HTML that differ from the original on purpose (PORT-MAP.md, 3 and 4): what the original writes, and
/// what's right. The last two are pictures and videos on other people's servers, which are never loaded (16). Everything
/// else in the HTML files has to be the same.
const CORRECTED_LINKS: [(&str, &str); 6] = [
    // <https://...>: the > isn't part of it
    (
        r#"&lt;<a href="https://example.net/x?y=1&amp;z=2&gt;" target="_blank">https://example.net/x?y=1&amp;z=2&gt;</a>"#,
        r#"&lt;<a href="https://example.net/x?y=1&amp;z=2" target="_blank">https://example.net/x?y=1&amp;z=2</a>&gt;"#,
    ),
    // a link in **bold** can be clicked
    (
        r#"<b>https://bold.example.com</b>"#,
        r#"<b><a href="https://bold.example.com" target="_blank">https://bold.example.com</a></b>"#,
    ),
    // neither the full stop after a link nor the bracket around it is part of it
    (
        r#"<a href="https://example.com/a." target="_blank">https://example.com/a.</a>"#,
        r#"<a href="https://example.com/a" target="_blank">https://example.com/a</a>."#,
    ),
    (
        r#"<a href="https://example.org/wiki/Foo_(bar))" target="_blank">https://example.org/wiki/Foo_(bar))</a>"#,
        r#"<a href="https://example.org/wiki/Foo_(bar)" target="_blank">https://example.org/wiki/Foo_(bar)</a>)"#,
    ),
    (
        r#"<div class="att"><img loading="lazy" src="https://img.example.com/i.png"></div>"#,
        r#"<div class="att"><a href="https://img.example.com/i.png" target="_blank">https://img.example.com/i.png</a></div>"#,
    ),
    (
        r#"<div class="att"><video autoplay loop muted src="https://gif.example.com/v.mp4"></video></div>"#,
        r#"<div class="att"><a href="https://gif.example.com/v" target="_blank">https://gif.example.com/v</a></div>"#,
    ),
];

#[test]
fn whole_exports_match_the_original() {
    compare_all(false);
}

/// Through the async traits: every answer comes late, and the storage can only add to files
#[test]
fn so_do_exports_of_a_client_that_must_not_block() {
    compare_all(true);
}

fn compare_all(late: bool) {
    let mut problems = Vec::new();
    let mut corrected = [0; CORRECTED_LINKS.len()];
    let (mut scenarios, mut files) = (0, 0);
    for scenario in list(&fixture("exports.json")) {
        let name = text(&scenario["name"]);
        let settings = settings(scenario);
        let storage = MemoryStorage::labelled("Downloads");
        let mut marks = Marks::default();
        let mut had = 0;
        scenarios += 1;
        for (i, step) in list(&scenario["steps"]).iter().enumerate() {
            let (world, mut source) = world();
            source.act_up();
            if i > 0 {
                list(&world["later"]).iter().for_each(|m| source.post(m.clone()));
            }
            let clock = Berlin(step["now"].as_i64().unwrap());
            let notes = Notes::default();
            let exporter =
                Exporter { source: &source, progress: &notes, storage: &storage, clock: &clock, settings: &settings };
            let channel = source.channel(text(&step["channel"])).unwrap().clone();
            run(&exporter, late, &notes, &channel, &request(&step["args"]), &mut marks);

            let want_notes: Vec<&str> = list(&step["notes"]).iter().map(text).collect();
            if *notes.0.borrow() != want_notes {
                problems.push(format!("{name} {i}: notes\n   rust: {:#?}\n   ts:   {want_notes:#?}", notes.0.borrow()));
            }
            let mut made = storage.files().split_off(had);
            had += made.len();
            made.sort();
            let want: Vec<&str> = list(&step["files"]).iter().map(|f| text(&f["name"])).collect();
            if made.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>() != want {
                problems.push(format!(
                    "{name} {i}: files {:?}, not {want:?}",
                    made.iter().map(|(n, _)| n).collect::<Vec<_>>()
                ));
                continue;
            }
            for ((file, got), want) in made.iter().zip(list(&step["files"])) {
                files += 1;
                let mut want = fixture_bytes(text(&want["as"]));
                if file.ends_with(".html") {
                    let mut html = String::from_utf8(want).unwrap();
                    for ((wrong, right), n) in CORRECTED_LINKS.iter().zip(&mut corrected) {
                        *n += html.matches(wrong).count();
                        html = html.replace(wrong, right);
                    }
                    want = html.into_bytes();
                }
                if *got != want {
                    problems.push(format!("{name} {i}: {file} differs {}", first_difference(got, &want)));
                }
            }
        }
        let got = serde_json::to_value(&marks).unwrap();
        if got != scenario["marks"] {
            problems.push(format!("{name}: remembers {got}\n   not {}", scenario["marks"]));
        }
    }
    println!("corrected links in the HTML files: {corrected:?}");
    assert!(corrected.iter().all(|n| *n > 0), "a corrected link that isn't in any file: {corrected:?}");
    assert!(scenarios >= 50 && files >= 60, "only {scenarios} exports with {files} files were compared");
    let shown = problems.iter().take(12).cloned().collect::<Vec<_>>().join("\n\n");
    assert!(problems.is_empty(), "{} differences in {scenarios} exports with {files} files:\n{shown}", problems.len());
}
