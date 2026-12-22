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

// ---------- links in HTML: here the original is wrong, and the port isn't (PORT-MAP.md, 3 and 4) ----------
const LINK_START: &str = "<a href=\"";
const LINK_MIDDLE: &str = "\" target=\"_blank\">";
const LINK_END: &str = "</a>";

struct HtmlLink<'a> {
    url: &'a str,
    shown: &'a str,
    /// where the whole tag starts and ends
    start: usize,
    end: usize,
}

fn html_links(html: &str) -> Vec<HtmlLink<'_>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = html[at..].find(LINK_START).map(|i| at + i) {
        let url_at = start + LINK_START.len();
        let url_end = url_at + html[url_at..].find(LINK_MIDDLE).expect("a whole tag");
        let shown_at = url_end + LINK_MIDDLE.len();
        let shown_end = shown_at + html[shown_at..].find(LINK_END).expect("a closed link");
        at = shown_end + LINK_END.len();
        found.push(HtmlLink { url: &html[url_at..url_end], shown: &html[shown_at..shown_end], start, end: at });
    }
    found
}

/// Is there an address that can't be clicked? (Not counting ones in code or in pictures.)
fn has_dead_link(html: &str) -> bool {
    let mut left = String::new();
    let mut at = 0;
    for link in html_links(html) {
        left += &html[at..link.start];
        left.push('\0');
        at = link.end;
    }
    left += &html[at..];
    for (open, close) in [("<code>", "</code>"), ("<pre class=\"cb\">", "</pre>")] {
        while let Some(start) = left.find(open) {
            let end = left[start..].find(close).map_or(left.len(), |i| start + i + close.len());
            left.replace_range(start..end, "\0");
        }
    }
    let is_host = |c: char| c.is_ascii_alphanumeric();
    let dead = |scheme: &str| {
        let mut places = left.match_indices(scheme);
        places.any(|(at, _)| left[at + scheme.len()..].starts_with(is_host) && !left[..at].ends_with("src=\""))
    };
    dead("http://") || dead("https://")
}

/// What a reader sees, without the marks that formatting may or may not have used up
fn plain(html: &str) -> String {
    // the tags of links go first: the original's can have other tags in their address
    let (mut without_links, mut at) = (String::new(), 0);
    for link in html_links(html) {
        without_links += &html[at..link.start];
        without_links += link.shown;
        at = link.end;
    }
    without_links += &html[at..];

    let mut out = String::new();
    let mut rest = without_links.as_str();
    while let Some(start) = rest.find('<') {
        out += &rest[..start];
        rest = &rest[start + rest[start..].find('>').expect("a whole tag") + 1..];
    }
    (out + rest).replace(['*', '_', '~', '|'], "")
}

fn has_more_than_the_address(url: &str) -> bool {
    let closes =
        |open: char, close: char| url.ends_with(close) && url.matches(open).count() < url.matches(close).count();
    ["&gt;", "&lt;", "&quot;", "||", "<", "\0"].iter().any(|s| url.contains(s))
        || url.ends_with(['.', ',', ';', ':', '!', '?', '*', '~', '\'', '_'])
        || closes('(', ')')
        || closes('[', ']')
}

/// what's wrong, and whether it is in this HTML
type LinkFault = (&'static str, fn(&str) -> bool);

/// Every way in which the original's links are wrong. An answer may only differ from the original's where it has one
/// of these.
const LINK_FAULTS: [LinkFault; 3] = [
    ("what stands around a link is part of its address: <...>, quotes, punctuation, formatting", |ts| {
        html_links(ts).iter().any(|l| has_more_than_the_address(l.url))
    }),
    ("a link can't be clicked", has_dead_link),
    ("formatting cut a link in two", |ts| {
        let tags = ["<i>", "<b>", "<u>", "<s>", "<span class=\"spoiler", "</i>", "</b>", "</u>", "</s>"];
        html_links(ts).iter().any(|l| l.url == l.shown && tags.iter().any(|t| ts[l.end..].starts_with(t)))
    }),
];

#[test]
fn links_in_html_are_whole_and_clickable() {
    let link = |url: &str| format!("<a href=\"{url}\" target=\"_blank\">{url}</a>");
    let named = |url: &str, html: &str| format!("<a href=\"{url}\" target=\"_blank\">{html}</a>");
    let x = link("https://x.example.com/a");
    let cases = [
        ("<https://x.example.com/a>", format!("&lt;{x}&gt;")),
        ("<https://x.example.com/?a=1&b=2>", format!("&lt;{}&gt;", link("https://x.example.com/?a=1&amp;b=2"))),
        ("https://x.example.com/__init__/a", link("https://x.example.com/__init__/a")),
        ("https://x.example.com/*a*/~~b~~/_c_", link("https://x.example.com/*a*/~~b~~/_c_")),
        ("**https://x.example.com/a**", format!("<b>{x}</b>")),
        ("**see https://x.example.com/a** ok", format!("<b>see {x}</b> ok")),
        ("**https://x.example.com/a**b", format!("<b>{x}</b>b")),
        ("***https://x.example.com/a***", format!("<b><i>{x}</i></b>")),
        ("*https://x.example.com/a*, _https://x.example.com/a_.", format!("<i>{x}</i>, <i>{x}</i>.")),
        ("__https://x.example.com/a__ ~~https://x.example.com/a~~", format!("<u>{x}</u> <s>{x}</s>")),
        ("_see https://x.example.com/__a__/b_c_", format!("<i>see {}</i>", link("https://x.example.com/__a__/b_c"))),
        ("***https://x.example.com/a", format!("***{x}")),
        ("a_b https://x.example.com/a_", format!("a_b {}", link("https://x.example.com/a_"))),
        (
            "||https://x.example.com/a||",
            format!("<span class=\"spoiler\" onclick=\"this.classList.add('shown')\">{x}</span>"),
        ),
        ("\"https://x.example.com/a\" 'https://x.example.com/a'", format!("&quot;{x}&quot; '{x}'")),
        ("u=https://x.example.com/a.", format!("u={x}.")),
        ("https://x.example.com/it's", link("https://x.example.com/it's")),
        ("(https://x.example.com/a_(b))", format!("({})", link("https://x.example.com/a_(b)"))),
        ("[**b** _c_](https://x.example.com/_d_)", named("https://x.example.com/_d_", "<b>b</b> <i>c</i>")),
        ("[https://y.example.com](https://x.example.com)", named("https://x.example.com", "https://y.example.com")),
        (
            "`https://x.example.com/a` https:// http://.",
            "<code>https://x.example.com/a</code> https:// http://.".into(),
        ),
    ];
    let (_, source) = world();
    let clock = Berlin(NOW);
    let locale = Locale::EnGb;
    let look =
        Look { clock: &clock, names: &source, system_locale: locale, discord_locale: locale, embed_images: true };
    let mut diffs = Diffs::default();
    for (typed, want) in &cases {
        diffs.check(typed, &render(typed, &[], None, &look), want);
    }
    diffs.done(cases.len());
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
    let (mut corrected, mut by_fault) = (0, [0; LINK_FAULTS.len()]);
    for case in list(&fixture["cases"]) {
        let (typed, ts) = (text(&case["text"]), text(&case["html"]));
        let got = render(typed, &mentions, fixture["guildId"].as_str(), &look);
        let faults = LINK_FAULTS.map(|(_, is_in)| is_in(ts));
        if got == ts || !faults.contains(&true) {
            diffs.check(typed, got.as_str(), ts);
            continue;
        }
        // corrected: still the same words, and every link is whole and can be clicked
        corrected += 1;
        by_fault.iter_mut().zip(faults).for_each(|(n, fault)| *n += usize::from(fault));
        diffs.check(typed, plain(&got).as_str(), plain(ts).as_str());
        for link in html_links(&got) {
            let whole = !link.url.contains("&gt;") && !link.url.contains("&quot;") && !link.url.contains(['<', '\0']);
            diffs.check((typed, link.url), whole && typed.contains(&link.url.replace("&amp;", "&")), true);
        }
        diffs.check((typed, got.as_str(), "has a link that can't be clicked"), has_dead_link(&got), false);
    }
    println!("{corrected} answers with corrected links; what was wrong in the original's:");
    for ((fault, _), n) in LINK_FAULTS.iter().zip(by_fault) {
        println!("  {n} times: {fault}");
        assert!(n > 0, "never seen: {fault}");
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
