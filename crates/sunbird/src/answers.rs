// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Discord's answers as plain data, and the addresses to ask. Nothing in here talks to anyone.

use chat_exporter_core::model::{Channel, Recipient};
use chat_exporter_core::source::SourceError;
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use serde_json::Value;

/// Discord's permission bits, part of its public API
const VIEW_CHANNEL: u64 = 1 << 10;
const READ_MESSAGE_HISTORY: u64 = 1 << 16;
/// when Discord says "slow down" without saying for how long
const USUAL_WAIT_MS: u64 = 5000;
const LONGEST_MESSAGE: usize = 200;
/// threads that come at once when active ones are searched
pub const SEARCH_PAGE: usize = 25;
/// Discord refuses to look further than this
pub const MAX_OFFSET: usize = 9975;

// ---------- addresses ----------
pub fn messages_path(channel_id: &str, before: Option<&str>, limit: usize) -> String {
    let before = before.map(|b| format!("&before={}", encoded(b))).unwrap_or_default();
    format!("/channels/{channel_id}/messages?limit={limit}{before}")
}

pub fn active_threads_path(channel_id: &str, offset: usize) -> String {
    format!("/channels/{channel_id}/threads/search?archived=false&sort_by=last_message_time&sort_order=desc&limit={SEARCH_PAGE}&offset={offset}")
}

pub fn archived_threads_path(channel_id: &str, before: Option<&str>) -> String {
    let before = before.map(|b| format!("&before={}", encoded(b))).unwrap_or_default();
    format!("/channels/{channel_id}/threads/archived/public?limit=100{before}")
}

/// A date's "+00:00" would arrive as a space
fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

// ---------- answers ----------
/// "Slow down" (429), and "I'm still preparing that" (202): how long to wait, in the text, as seconds with decimals
fn wait_from(body: &str) -> u64 {
    #[derive(Deserialize)]
    struct Slow {
        retry_after: Option<f64>,
    }
    let seconds = serde_json::from_str::<Slow>(body).ok().and_then(|s| s.retry_after);
    seconds.filter(|s| (0.0..86_400.0).contains(s)).map_or(USUAL_WAIT_MS, |s| (s * 1000.0).ceil() as u64)
}

/// The text of a good answer, or why there is none
pub fn read_answer(status: u16, body: String) -> Result<String, SourceError> {
    match status {
        202 | 429 => Err(SourceError::RateLimited { retry_after_ms: wait_from(&body) }),
        200..=299 => Ok(body),
        403 => Err(SourceError::Forbidden),
        _ => {
            let said = serde_json::from_str::<Value>(&body).ok();
            let said =
                said.as_ref().and_then(|v| v.get("message")).and_then(Value::as_str).unwrap_or("no reason given");
            Err(SourceError::Http { status, message: said.chars().take(LONGEST_MESSAGE).collect() })
        }
    }
}

/// Reads an answer. Discord changing how it looks is nothing another try could help with.
pub fn parse<'t, T: Deserialize<'t>>(text: &'t str) -> Result<T, SourceError> {
    serde_json::from_str(text)
        .map_err(|e| SourceError::Unsupported(format!("Discord's answer doesn't look like expected ({e})")))
}

/// A page of messages, each still as text
pub fn split_messages(page: &str) -> Result<Vec<&RawValue>, SourceError> {
    parse(page)
}

fn or_empty<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// A server's channel, with what the user may do there as Discord worked it out
#[derive(Deserialize)]
pub struct ListedChannel {
    #[serde(flatten)]
    pub channel: Channel,
    permissions: Option<String>,
}

impl ListedChannel {
    /// None when Discord didn't say
    pub fn can_read(&self) -> Option<bool> {
        let bits: u64 = self.permissions.as_deref()?.parse().ok()?;
        let needed = VIEW_CHANNEL | READ_MESSAGE_HISTORY;
        Some(bits & needed == needed)
    }
}

/// Threads of one channel, active or archived
#[derive(Default, Deserialize)]
pub struct ThreadList {
    #[serde(default, deserialize_with = "or_empty")]
    pub threads: Vec<Channel>,
    #[serde(default, deserialize_with = "or_empty")]
    members: Vec<Member>,
    #[serde(default, deserialize_with = "or_empty")]
    pub has_more: bool,
}

#[derive(Deserialize)]
struct Member {
    /// the thread
    id: Option<String>,
}

impl ThreadList {
    /// the ones the user joined
    pub fn joined(&self) -> impl Iterator<Item = String> + '_ {
        self.members.iter().filter_map(|m| m.id.clone())
    }
}

#[derive(Deserialize)]
pub struct Named {
    pub id: String,
    pub name: Option<String>,
}

/// Who the user has a DM with: person -> channel
pub fn dm_partners(channels: &[Channel]) -> impl Iterator<Item = (u64, u64)> + '_ {
    const DM: i64 = 1;
    channels.iter().filter(|c| c.kind == DM).filter_map(|c| {
        let person = match c.recipients.first()? {
            Recipient::Id(id) => id,
            Recipient::User(user) => &user.id,
        };
        Some((person.parse().ok()?, c.id.parse().ok()?))
    })
}

// ---------- files ----------
/// "bytes 0-99/1234" -> where it starts and how long the whole file is
pub fn content_range(headers: &[(String, String)]) -> Option<(u64, Option<u64>)> {
    let (range, total) = header(headers, "content-range")?.strip_prefix("bytes ")?.split_once('/')?;
    let start = range.split_once('-')?.0.trim().parse().ok()?;
    Some((start, total.trim().parse().ok()))
}

pub fn header<'h>(headers: &'h [(String, String)], name: &str) -> Option<&'h str> {
    headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, value)| value.trim())
}

/// How long a file server wants us to wait (it says so in a header, in seconds)
pub fn retry_after_ms(headers: &[(String, String)]) -> u64 {
    let seconds = header(headers, "retry-after").and_then(|s| s.parse::<f64>().ok());
    seconds.filter(|s| (0.0..86_400.0).contains(s)).map_or(0, |s| (s * 1000.0).ceil() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(messages_path("5", None, 100), "/channels/5/messages?limit=100");
        assert_eq!(messages_path("5", Some("77"), 100), "/channels/5/messages?limit=100&before=77");
        assert_eq!(
            archived_threads_path("5", Some("2026-09-15T14:11:23.123000+00:00")),
            "/channels/5/threads/archived/public?limit=100&before=2026-09-15T14%3A11%3A23.123000%2B00%3A00"
        );
    }

    #[test]
    fn slowing_down() {
        let wait = |status, body: &str| match read_answer(status, body.into()) {
            Err(SourceError::RateLimited { retry_after_ms }) => retry_after_ms,
            other => panic!("{other:?}"),
        };
        assert_eq!(wait(429, r#"{"message":"You are being rate limited.","retry_after":0.3004,"global":false}"#), 301);
        assert_eq!(wait(202, r#"{"message":"Index not yet available","retry_after":2}"#), 2000);
        for odd in ["", "<html>", "{}", r#"{"retry_after":null}"#, r#"{"retry_after":-4}"#, r#"{"retry_after":1e99}"#] {
            assert_eq!(wait(429, odd), 5000, "{odd}");
        }
    }

    #[test]
    fn refusals() {
        assert_eq!(read_answer(403, r#"{"message":"Missing Access"}"#.into()), Err(SourceError::Forbidden));
        let unknown = SourceError::Http { status: 404, message: "Unknown Channel".into() };
        assert_eq!(read_answer(404, r#"{"message":"Unknown Channel","code":10003}"#.into()), Err(unknown));
        let html = SourceError::Http { status: 502, message: "no reason given".into() };
        assert_eq!(read_answer(502, "<html>".into()), Err(html));
        assert_eq!(read_answer(200, "[]".into()), Ok("[]".into()));
    }

    #[test]
    fn what_can_be_read() {
        let can = |permissions: Value| {
            let raw = serde_json::json!({ "id": "1", "type": 0, "permissions": permissions }).to_string();
            parse::<ListedChannel>(&raw).unwrap().can_read()
        };
        assert_eq!(can((VIEW_CHANNEL | READ_MESSAGE_HISTORY | 1).to_string().into()), Some(true));
        assert_eq!(can(VIEW_CHANNEL.to_string().into()), Some(false));
        assert_eq!(can("0".into()), Some(false));
        assert_eq!(can(Value::Null), None);
        assert_eq!(can("many".into()), None);
    }

    #[test]
    fn ranges() {
        let h = |v: &str| vec![("Content-Range".to_string(), v.to_string())];
        assert_eq!(content_range(&h("bytes 0-99/1234")), Some((0, Some(1234))));
        assert_eq!(content_range(&h("bytes 100-199/*")), Some((100, None)));
        assert_eq!(content_range(&h("bytes */1234")), None);
        assert_eq!(content_range(&[]), None);
    }

    #[test]
    fn dms_by_person() {
        let raw =
            r#"[{"id":"5","type":1,"recipients":[{"id":"7","username":"a"}]},{"id":"6","type":3,"recipients":[]}]"#;
        let channels: Vec<Channel> = parse(raw).unwrap();
        assert_eq!(dm_partners(&channels).collect::<Vec<_>>(), [(7, 5)]);
    }
}
