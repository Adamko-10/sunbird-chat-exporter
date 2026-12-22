// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Finding the links in a message.

use crate::model::{Embed, Snapshot};
use crate::text::is_js_space;
use serde_json::Value;
use std::collections::HashSet;

/// How long "http://" or "https://" at the start is, in any mix of capitals; None when it isn't there
fn scheme_len(s: &str) -> Option<usize> {
    let starts = |p: &str| s.get(..p.len()).is_some_and(|head| head.eq_ignore_ascii_case(p));
    ["https://", "http://"].into_iter().find(|p| starts(p)).map(str::len)
}

/// Links end at spaces, <>, quotes, ` and | (spoiler marks)
fn ends_link(c: char) -> bool {
    is_js_space(c) || matches!(c, '<' | '>' | '"' | '\'' | '`' | '|' | '\\')
}

/// Drops what ends a sentence or a bit of formatting, not the link: "see https://x.com/a." -> "https://x.com/a".
/// A closing bracket stays only when the link opened it: wiki/Foo_(bar) yes, (see https://x.com) no.
pub(crate) fn tidy(mut url: &str) -> &str {
    let count = |s: &str, c: char| s.matches(c).count();
    while let Some(last) = url.chars().next_back() {
        let extra = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '*' | '~' => true,
            ')' => count(url, '(') < count(url, ')'),
            ']' => count(url, '[') < count(url, ']'),
            _ => false,
        };
        if !extra {
            break;
        }
        url = &url[..url.len() - 1]; // all of these are one byte long
    }
    url
}

/// The links in a piece of text, in order
pub fn links_in_text(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['h', 'H']) {
        rest = &rest[at..];
        let Some(scheme) = scheme_len(rest) else {
            rest = &rest[1..];
            continue;
        };
        let len = scheme + rest[scheme..].find(ends_link).unwrap_or(rest.len() - scheme);
        if len == scheme {
            rest = &rest[1..];
            continue;
        }
        let url = tidy(&rest[..len]);
        // just "https://" with nothing after it isn't a link
        if url.get(scheme..).is_some_and(|host| !host.is_empty() && !host.starts_with('/')) {
            found.push(url.to_string());
        }
        rest = &rest[len..];
    }
    found
}

/// Links in a bot's embed. The previews Discord makes itself are skipped: they repeat the message's own link.
fn embed_links(e: &Embed, out: &mut Vec<String>) {
    if e.kind.as_deref() != Some("rich") {
        return;
    }
    let author_url = e.author.as_ref().and_then(|a| a.url.as_ref());
    out.extend([e.url.as_ref(), author_url].into_iter().flatten().filter(|u| scheme_len(u).is_some()).cloned());
    let footer = e.footer.as_ref().and_then(|f| f.text.as_deref());
    let fields = e.fields.iter().flat_map(|f| [f.name.as_deref(), f.value.as_deref()]);
    for text in [e.title.as_deref(), e.description.as_deref(), footer].into_iter().chain(fields).flatten() {
        out.extend(links_in_text(text));
    }
}

/// Link buttons under a bot's message
fn button_links(components: Option<&Value>, out: &mut Vec<String>) {
    for c in components.and_then(Value::as_array).into_iter().flatten() {
        if let Some(url) = c.get("url").and_then(Value::as_str).filter(|u| scheme_len(u).is_some()) {
            out.push(url.to_string());
        }
        button_links(c.get("components"), out);
    }
}

/// Every link of a message, once each, in order: what was written, a bot's embeds, its link buttons, and
/// what was forwarded. Uploaded files aren't included: their links stop working after about a day.
pub fn links_in_message(
    content: Option<&str>,
    embeds: &[Embed],
    components: Option<&Value>,
    forwarded: &[Snapshot],
) -> Vec<String> {
    let mut all = links_in_text(content.unwrap_or(""));
    embeds.iter().for_each(|e| embed_links(e, &mut all));
    button_links(components, &mut all);
    for fwd in forwarded.iter().filter_map(|s| s.message.as_ref()) {
        all.extend(links_in_text(fwd.content.as_deref().unwrap_or("")));
        fwd.embeds.iter().for_each(|e| embed_links(e, &mut all));
    }
    let mut seen = HashSet::new();
    all.retain(|url| seen.insert(url.clone()));
    all
}
