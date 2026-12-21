// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Every small piece against the answers of the original TypeScript functions (see tools/make-fixtures.js).

mod common;

use chat_exporter_core::context::Look;
use chat_exporter_core::date_range::{build_range, describe_range, parse_when, Unit};
use chat_exporter_core::download::allowed_url;
use chat_exporter_core::file_types::parse_file_types;
use chat_exporter_core::json::write_pretty;
use chat_exporter_core::links::links_in_text;
use chat_exporter_core::markdown::render;
use chat_exporter_core::model::{Attachment, User};
use chat_exporter_core::names::{clean_export_name, safe_file_name, safe_zip_name, unique_zip_name, zip_name_for};
use chat_exporter_core::storage::MemoryStorage;
use chat_exporter_core::text::{fmt_size, grouped};
use chat_exporter_core::time::{
    dk_date, full_date, hour_minute, ms_to_snowflake, nice_date, parse_iso, short_when, snowflake_to_ms, to_iso, Locale,
};
use chat_exporter_core::zip_writer::{crc32, ZipLimits, ZipWriter};
use common::{fixture, list, text, world, Berlin, Diffs, NOW};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

fn unit_name(u: Unit) -> &'static str {
    match u {
        Unit::Ms => "ms",
        Unit::Exact => "exact",
        Unit::Minute => "minute",
        Unit::Day => "day",
        Unit::Month => "month",
        Unit::Year => "year",
    }
}

#[test]
fn typed_dates() {
    let mut diffs = Diffs::default();
    for case in list(&fixture("dates.json")["parse"]) {
        let now = case["now"].as_i64().unwrap();
        let day_first = case["dayFirst"].as_bool().unwrap();
        let got = parse_when(text(&case["input"]), &Berlin(now), now, day_first);
        let want = case["at"].as_i64().map(|at| (at, text(&case["unit"])));
        diffs.check((text(&case["input"]), now, day_first), got.map(|w| (w.at, unit_name(w.unit))), want);
    }
    diffs.done(1500);
}

#[test]
fn date_ranges() {
    let mut diffs = Diffs::default();
    for case in list(&fixture("dates.json")["ranges"]) {
        let now = case["now"].as_i64().unwrap();
        let locale = Locale::from_tag(text(&case["locale"]));
        let what = (text(&case["from"]), text(&case["to"]), locale);
        match build_range(what.0, what.1, &Berlin(now), now, locale) {
            Ok(range) => {
                diffs.check(what, None, case["error"].as_str());
                diffs.check(what, range.after, case["after"].as_i64());
                diffs.check(what, range.before, case["before"].as_i64());
                diffs.check(what, Some(describe_range(&range, &Berlin(now), locale).as_str()), case["text"].as_str());
            }
            Err(e) => diffs.check(what, Some(e.as_str()), case["error"].as_str()),
        }
    }
    diffs.done(50);
}

#[test]
fn written_dates_and_ids() {
    let fixture = fixture("dates.json");
    let mut diffs = Diffs::default();
    let clock = Berlin(NOW);
    for case in list(&fixture["looks"]) {
        let at = case["ms"].as_i64().unwrap();
        let locale = Locale::from_tag(text(&case["locale"]));
        diffs.check(at, full_date(&clock, at, locale).as_str(), text(&case["full"]));
        diffs.check(at, dk_date(&clock, at).as_str(), text(&case["dk"]));
        diffs.check(at, nice_date(&clock, at, locale).as_str(), text(&case["nice"]));
        diffs.check(at, short_when(&clock, at, locale).as_str(), text(&case["short"]));
        diffs.check(at, hour_minute(&clock, at, locale).as_str(), text(&case["hm"]));
        diffs.check(at, to_iso(at).as_str(), text(&case["iso"]));
        diffs.check(at, parse_iso(text(&case["iso"])), Some(at));
        diffs.check(at, ms_to_snowflake(at).as_str(), text(&case["snowflake"]));
    }
    for case in list(&fixture["ids"]) {
        diffs.check(text(&case["id"]), snowflake_to_ms(text(&case["id"])), case["ms"].as_i64());
    }
    diffs.done(200);
}

#[test]
fn file_types() {
    let fixture = fixture("file_types.json");
    let files: Vec<Attachment> = Deserialize::deserialize(&fixture["attachments"]).unwrap();
    let mut diffs = Diffs::default();
    for case in list(&fixture["types"]) {
        let input = text(&case["input"]);
        match parse_file_types(input) {
            Ok(types) => {
                diffs.check(input, None, case["error"].as_str());
                diffs.check(input, types.as_ref().map(|t| t.label.as_str()), case["label"].as_str());
                let got = types.map(|t| files.iter().map(|a| Value::Bool(t.matches(a))).collect::<Vec<_>>());
                diffs.check(input, got.as_ref(), case["matches"].as_array());
            }
            Err(e) => diffs.check(input, Some(e.as_str()), case["error"].as_str()),
        }
    }
    diffs.done(30);
}

#[test]
fn links() {
    let mut diffs = Diffs::default();
    for case in list(&fixture("links.json")) {
        let want: Vec<&str> = list(&case["links"]).iter().map(text).collect();
        diffs.check(
            text(&case["text"]),
            links_in_text(text(&case["text"])),
            want.iter().map(|s| s.to_string()).collect(),
        );
    }
    diffs.done(700);
}

#[test]
fn names() {
    let fixture = fixture("names.json");
    let mut diffs = Diffs::default();
    let mut compare = |key: &str, f: &mut dyn FnMut(&str) -> String| {
        for case in list(&fixture[key]) {
            let raw = text(case.get("raw").unwrap_or(&case["name"]));
            diffs.check((key, raw), f(raw).as_str(), text(&case["got"]));
        }
    };
    let mut taken = HashSet::new();
    compare("safe", &mut |raw| safe_zip_name(raw));
    compare("unique", &mut |name| unique_zip_name(name, &mut taken));
    compare("exportNames", &mut |raw| clean_export_name(raw));
    compare("fileNames", &mut |raw| safe_file_name(raw));
    let clock = Berlin(NOW);
    diffs.check(
        "stamp",
        zip_name_for(&clock, NOW, "marigold_fox", "image0.jpg").as_str(),
        text(&fixture["stamp"]["got"]),
    );
    diffs.check("empty", zip_name_for(&clock, NOW, "", "").as_str(), text(&fixture["stamp"]["empty"]));
    for case in list(&fixture["urls"]) {
        diffs.check(text(&case["url"]), allowed_url(text(&case["url"])), case["ok"].as_bool().unwrap());
    }
    diffs.done(700);
}

#[test]
fn markdown() {
    let fixture = fixture("markdown.json");
    let (_, source) = world();
    let mentions: Vec<User> = Deserialize::deserialize(&fixture["mentions"]).unwrap();
    let clock = Berlin(NOW);
    let look = Look {
        clock: &clock,
        names: &source,
        system_locale: Locale::EnUs,
        discord_locale: Locale::EnGb,
        embed_images: true,
    };
    let mut diffs = Diffs::default();
    for case in list(&fixture["cases"]) {
        let got = render(text(&case["text"]), &mentions, fixture["guildId"].as_str(), &look);
        diffs.check(text(&case["text"]), got.as_str(), text(&case["html"]));
    }
    diffs.done(2500);
}

#[test]
fn sizes_and_numbers() {
    let fixture = fixture("numbers.json");
    let mut diffs = Diffs::default();
    for case in list(&fixture["sizes"]) {
        let n = case["n"].as_u64().unwrap();
        diffs.check(n, fmt_size(n).as_str(), text(&case["got"]));
        diffs.check(n, grouped(n).as_str(), text(&case["grouped"]));
    }
    let pretty = |v: &Value| {
        let mut out = Vec::new();
        write_pretty(&mut out, v).unwrap();
        String::from_utf8(out).unwrap()
    };
    for case in list(&fixture["json"]) {
        let raw = text(&case["raw"]);
        diffs.check(raw, pretty(&serde_json::from_str(raw).unwrap()).as_str(), text(&case["got"]));
    }
    for case in list(&fixture["strings"]) {
        diffs.check(text(&case["s"]), pretty(&case["s"]).as_str(), text(&case["got"]));
    }
    diffs.done(400);
}

#[test]
fn zips_byte_for_byte() {
    let fixture = fixture("zips.json");
    assert_eq!(Some(u64::from(crc32(0, b"123456789"))), fixture["crc"].as_u64());
    let clock = Berlin(NOW);
    let mut diffs = Diffs::default();
    for case in list(&fixture["cases"]) {
        let storage = MemoryStorage::default();
        let limits = ZipLimits {
            part_bytes: case["partBytes"].as_u64().unwrap(),
            part_entries: case["partEntries"].as_u64().unwrap() as usize,
        };
        let mut zip = ZipWriter::new(&storage, &clock, limits, |n| format!("part{n}.zip"));
        let discarded = |i: usize| case["discard"].as_array().is_some_and(|d| d.contains(&i.into()));
        for (i, entry) in list(&case["entries"]).iter().enumerate() {
            let body = text(&entry[1]).as_bytes();
            let mut writer =
                zip.begin_entry(text(&entry[0]), case["when"][i].as_i64().unwrap(), body.len() as u64).unwrap();
            // two writes, so the running checksum is tested too
            let (a, b) = body.split_at(body.len() / 2);
            writer.write(a).unwrap();
            writer.write(b).unwrap();
            if discarded(i) {
                writer.discard();
            } else {
                writer.commit().unwrap();
            }
        }
        let parts = zip.finish().unwrap();
        let files = storage.files();
        let name = text(&case["name"]);
        diffs.check(name, parts, files.iter().map(|(n, _)| n.clone()).collect());
        let hex = |data: &[u8]| data.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let got: Vec<String> = files.iter().map(|(_, data)| hex(data)).collect();
        diffs.check(
            name,
            got.iter().map(String::as_str).collect::<Vec<_>>(),
            list(&case["parts"]).iter().map(text).collect(),
        );
    }
    diffs.done(14);
}
