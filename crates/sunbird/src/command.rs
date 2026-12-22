// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! /exportchat: its options with the original's names and words, what was typed as a request, and suggestions while
//! typing.

use chat_exporter_core::date_range::build_range;
use chat_exporter_core::export::Format;
use chat_exporter_core::request::Request;
use chat_exporter_core::time::{nice_date, Clock, Locale};

pub const NAME: &str = "exportchat";
pub const DESCRIPTION: &str =
    "Export this chat, or every channel of this server. Run it again to cancel a running export.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Boolean,
    User,
}

pub struct CommandOption {
    pub name: &'static str,
    pub description: &'static str,
    pub kind: Kind,
    /// what the list shows, and what it stands for
    pub choices: &'static [(&'static str, &'static str)],
    /// has suggestions while it's typed
    pub suggests: bool,
}

const fn text(name: &'static str, description: &'static str, suggests: bool) -> CommandOption {
    CommandOption { name, description, kind: Kind::Text, choices: &[], suggests }
}

const fn yes_no(name: &'static str, description: &'static str) -> CommandOption {
    CommandOption { name, description, kind: Kind::Boolean, choices: &[], suggests: false }
}

const fn user(name: &'static str, description: &'static str) -> CommandOption {
    CommandOption { name, description, kind: Kind::User, choices: &[], suggests: false }
}

const fn pick(
    name: &'static str,
    description: &'static str,
    choices: &'static [(&'static str, &'static str)],
) -> CommandOption {
    CommandOption { name, description, kind: Kind::Text, choices, suggests: false }
}

const MORE_PEOPLE: &str = "Also this person's messages (together with user)";

pub const OPTIONS: [CommandOption; 15] = [
    text("from", "Start, e.g. 2026-09-15, 15.09.2026, 15 sep, yesterday, 7d (7 days ago). Empty = first message", true),
    text("to", "End, that whole day included, e.g. 2026-09-22, 22.09, today. Empty = now", true),
    yes_no(
        "since_last",
        "True = everything new since your last export of this (all of it, Max messages doesn't apply)",
    ),
    user("user", "Only this person's messages (empty = everyone). user2-user5 add more people"),
    user("user2", MORE_PEOPLE),
    user("user3", MORE_PEOPLE),
    user("user4", MORE_PEOPLE),
    user("user5", MORE_PEOPLE),
    pick(
        "channels",
        "This channel (default) or every channel and thread in this server you can read",
        &[("this channel", "this"), ("all channels in this server", "all")],
    ),
    yes_no("links", "True = just a list of the links people posted (who and when), not the messages"),
    yes_no("only_files", "True = just the files people sent: a list of them plus the .zip, no messages"),
    yes_no("files", "Download the files people sent into a .zip (default: your setting, normally yes; with links: no)"),
    text("file_types", "Only these files, e.g. png, mp4, pdf or images, videos, audio, documents, archives", true),
    yes_no("message_links", "True = a link to every message, to jump to it in Discord (default: your setting)"),
    pick(
        "format",
        "txt, html or json (default: your plugin setting, normally txt)",
        &[("html", "html"), ("txt", "txt"), ("json", "json")],
    ),
];

/// What someone gave an option
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Given {
    Text(String),
    Boolean(bool),
    User(u64),
}

pub fn request(given: impl IntoIterator<Item = (String, Given)>) -> Request {
    let mut r = Request::default();
    for (name, value) in given {
        match (name.as_str(), value) {
            ("from", Given::Text(text)) => r.from = text,
            ("to", Given::Text(text)) => r.to = text,
            ("since_last", Given::Boolean(on)) => r.since_last = on,
            ("channels", Given::Text(text)) => r.all_channels = text == "all",
            ("links", Given::Boolean(on)) => r.links = on,
            ("only_files", Given::Boolean(on)) => r.only_files = on,
            ("files", Given::Boolean(on)) => r.files = Some(on),
            ("file_types", Given::Text(text)) => r.file_types = text,
            ("message_links", Given::Boolean(on)) => r.message_links = Some(on),
            ("format", Given::Text(text)) => r.format = Format::from_name(&text),
            (_, Given::User(id)) => r.users.push(id.to_string()),
            _ => {}
        }
    }
    r
}

/// Discord takes no longer ones
const LONGEST_SUGGESTION: usize = 100;
const FILE_KINDS: [&str; 5] = ["images", "videos", "audio", "documents", "archives"];

/// What the list over the chat bar offers while `typed` is in an option: label and value. For dates it shows how
/// they're understood, so a misread 3/9 is easy to spot.
pub fn suggestions(option: &str, typed: &str, clock: &dyn Clock, locale: Locale) -> Vec<(String, String)> {
    let found = match (option, typed.trim()) {
        ("from", "") => dates(&["today", "yesterday", "7d", "30d"], true, clock, locale),
        ("to", "") => dates(&["today", "yesterday", "7d"], false, clock, locale),
        ("from" | "to", typed) => {
            let known = dates(&[typed], option == "from", clock, locale);
            if known.is_empty() {
                let help = "Can't read that date. Try 15.09.2026, 15 sep, yesterday, 7d or a message link";
                vec![(help.to_string(), typed.to_string())]
            } else {
                known
            }
        }
        ("file_types", typed) => file_types(typed),
        _ => Vec::new(),
    };
    found.into_iter().filter(|(_, value)| value.len() <= LONGEST_SUGGESTION).collect()
}

fn dates(typed: &[&str], start: bool, clock: &dyn Clock, locale: Locale) -> Vec<(String, String)> {
    let one = |typed: &&str| {
        let (from, to) = if start { (*typed, "") } else { ("", *typed) };
        let range = build_range(from, to, clock, clock.now_ms(), locale).ok()?;
        // ("to" is the first moment that's not in it anymore)
        let at = if start { range.after? } else { range.before? - 1 };
        let words = nice_date(clock, at, locale);
        // a message link or a full date says nothing the answer doesn't
        let named = typed.chars().all(|c| c.is_ascii_alphanumeric()) && typed.len() < 12;
        let label = if named { format!("{typed} = {words}") } else { words };
        Some((label, typed.to_string()))
    };
    typed.iter().filter_map(one).collect()
}

fn file_types(typed: &str) -> Vec<(String, String)> {
    let (before, last) = typed.rsplit_once(',').map_or(("", typed), |(before, last)| (before, last.trim()));
    let chosen: Vec<&str> = before.split(',').map(str::trim).filter(|w| !w.is_empty()).collect();
    let with = |word: &str| chosen.iter().copied().chain([word]).collect::<Vec<_>>().join(", ");
    let fits = |kind: &&&str| kind.starts_with(&last.to_lowercase()) && !chosen.contains(*kind);
    let mut found: Vec<String> = FILE_KINDS.iter().filter(fits).map(|kind| with(kind)).collect();
    // what was typed stays possible, e.g. "png"
    let own = with(last);
    if !last.is_empty() && !found.contains(&own) {
        found.push(own);
    }
    found.into_iter().map(|words| (words.clone(), words)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Noon;
    impl Clock for Noon {
        fn now_ms(&self) -> i64 {
            1_796_128_496_789 // 2026-12-01T12:34:56Z
        }
        fn offset_seconds(&self, _: i64) -> i32 {
            3600
        }
    }

    #[test]
    fn discord_takes_all_options() {
        assert!(DESCRIPTION.len() <= 100);
        for o in &OPTIONS {
            assert!(!o.description.is_empty() && o.description.chars().count() <= 100, "{}", o.name);
            assert!(o.name.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit()), "{}", o.name);
            assert!(!o.suggests || (o.kind == Kind::Text && o.choices.is_empty()));
        }
    }

    #[test]
    fn every_option_does_something() {
        let nothing = format!("{:?}", Request::default());
        for o in &OPTIONS {
            let given = match o.kind {
                Kind::Text => Given::Text(o.choices.last().map_or("x", |(_, value)| *value).into()),
                Kind::Boolean => Given::Boolean(true),
                Kind::User => Given::User(5),
            };
            let request = request([(o.name.to_string(), given)]);
            assert_ne!(format!("{request:?}"), nothing, "{}", o.name);
        }
        let two = request([("user".into(), Given::User(7)), ("user3".into(), Given::User(8))]);
        assert_eq!(two.users, ["7", "8"]);
    }

    #[test]
    fn dates_say_how_they_are_understood() {
        let of = |option: &str, typed: &str, locale| suggestions(option, typed, &Noon, locale);
        let first = |option: &str, typed: &str, locale| of(option, typed, locale).remove(0);
        assert_eq!(first("from", "3/9", Locale::EnGb), ("Thu, 3 Sept 2026, 00:00".into(), "3/9".into()));
        assert_eq!(first("from", "3/9", Locale::EnUs).0, "Mon, Mar 9, 2026, 12:00 AM");
        assert_eq!(first("to", "15.09.2026", Locale::EnGb).0, "Tue, 15 Sept 2026, 23:59");
        assert_eq!(first("from", "7d", Locale::EnGb).1, "7d");
        assert_eq!(of("from", "", Locale::EnGb).len(), 4);
        let odd = first("from", "someday", Locale::EnGb);
        assert!(odd.0.starts_with("Can't read") && odd.0.len() <= 100 && odd.1 == "someday");
        assert!(of("from", &"9".repeat(101), Locale::EnGb).is_empty());
    }

    #[test]
    fn file_kinds_complete_the_last_word() {
        let of = |typed: &str| suggestions("file_types", typed, &Noon, Locale::EnGb).into_iter().map(|(_, v)| v);
        assert_eq!(of("").collect::<Vec<_>>(), FILE_KINDS);
        assert_eq!(of("vi").collect::<Vec<_>>(), ["videos", "vi"]);
        assert_eq!(of("images, a").collect::<Vec<_>>(), ["images, audio", "images, archives", "images, a"]);
        assert_eq!(of("png").collect::<Vec<_>>(), ["png"]);
    }
}
