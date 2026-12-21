// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Discord's text formatting -> HTML. The original is a chain of regular expressions, each working on what the
//! one before left behind. This follows the same steps in the same order, because their side effects
//! (what happens to `*` inside a link, say) are part of how an export looks. See PORT-MAP.md for its known faults.

use crate::context::Look;
use crate::model::{display_name, User};
use crate::text::{esc, is_js_space, is_line_end, is_word};
use crate::time::full_date;

/// JavaScript dates end this many seconds after 1970
const MAX_TIMESTAMP: i64 = 8_640_000_000_000;

/// Goes through the text; where `find` recognises something at a position, it says how many bytes to replace with what
fn replace(s: &str, mut find: impl FnMut(usize, &str) -> Option<(usize, String)>) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 4);
    let mut at = 0;
    while let Some(c) = s[at..].chars().next() {
        if let Some((len, new)) = find(at, &s[at..]) {
            out.push_str(&new);
            at += len;
        } else {
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}

fn run(s: &str, f: impl Fn(char) -> bool) -> usize {
    s.find(|c| !f(c)).unwrap_or(s.len())
}

fn digits(s: &str) -> usize {
    run(s, |c| c.is_ascii_digit())
}

/// `before` + digits + `&gt;`, as in mentions: the length of it all, and the digits
fn numbered<'a>(rest: &'a str, before: &str) -> Option<(usize, &'a str)> {
    let tail = rest.strip_prefix(before)?;
    let n = digits(tail);
    (n > 0 && tail[n..].starts_with("&gt;")).then(|| (before.len() + n + "&gt;".len(), &tail[..n]))
}

/// The end of the shortest `text` + `mark` without a line break, at least one character long: `.+?` in the original.
/// `ok` can turn an end down by what follows the mark.
fn lazy_end(s: &str, mark: &str, ok: impl Fn(&str) -> bool) -> Option<usize> {
    for (at, c) in s.char_indices() {
        if at > 0 && s[at..].starts_with(mark) && ok(&s[at + mark.len()..]) {
            return Some(at);
        }
        if is_line_end(c) {
            return None;
        }
    }
    None
}

/// **text** and its relatives
fn pairs(s: &str, mark: &str, open: &str, close: &str) -> String {
    replace(s, |_, rest| {
        let inner = rest.strip_prefix(mark)?;
        let end = lazy_end(inner, mark, |_| true)?;
        Some((2 * mark.len() + end, format!("{open}{}{close}", &inner[..end])))
    })
}

/// *text* or _text_: not in the middle of a word, no space right after the first mark
fn italics(s: &str, mark: &str) -> String {
    let at_mark = |rest: &str, before: &str| {
        let inner = rest.strip_prefix(mark)?;
        if inner.starts_with(is_js_space) {
            return None;
        }
        let end = lazy_end(inner, mark, |after| !after.starts_with(is_word))?;
        Some((2 * mark.len() + end, format!("{before}<i>{}</i>", &inner[..end])))
    };
    replace(s, |at, rest| {
        if at == 0 {
            if let Some(found) = at_mark(rest, "") {
                return Some(found);
            }
        }
        let c = rest.chars().next().filter(|c| !is_word(*c) && !(mark == "*" && *c == '*'))?;
        let (before, after) = rest.split_at(c.len_utf8());
        at_mark(after, before).map(|(len, new)| (len + before.len(), new))
    })
}

/// "https://" plus at least one character that may be in the link
fn url_len(s: &str, allowed: impl Fn(char) -> bool) -> Option<usize> {
    let scheme = ["https://", "http://"].into_iter().find(|p| s.starts_with(p))?.len();
    let rest = run(&s[scheme..], allowed);
    (rest > 0).then_some(scheme + rest)
}

/// [text](https://...)
fn masked_link(rest: &str) -> Option<(usize, String)> {
    let inner = rest.strip_prefix('[')?;
    let text = &inner[..run(inner, |c| c != ']')];
    let link = inner[text.len()..].strip_prefix("](")?;
    let len = url_len(link, |c| !is_js_space(c) && c != ')')?;
    if text.is_empty() || !link[len..].starts_with(')') {
        return None;
    }
    let total = "[](".len() + text.len() + len + ")".len();
    Some((total, format!("<a href=\"{}\" target=\"_blank\">{text}</a>", &link[..len])))
}

/// a link written out, unless it's already part of a tag
fn bare_link(at: usize, rest: &str) -> Option<(usize, String)> {
    let link = |s: &str, before: &str| {
        let len = url_len(s, |c| !is_js_space(c) && c != '<')?;
        let url = &s[..len];
        Some((before.len() + len, format!("{before}<a href=\"{url}\" target=\"_blank\">{url}</a>")))
    };
    if at == 0 {
        if let Some(found) = link(rest, "") {
            return Some(found);
        }
    }
    let c = rest.chars().next().filter(|c| !matches!(c, '"' | '\'' | '>' | '='))?;
    let (before, after) = rest.split_at(c.len_utf8());
    link(after, before)
}

/// ```code```, with or without a language on the first line. Gives the length and the code.
fn code_block(rest: &str) -> Option<(usize, &str)> {
    const FENCE: &str = "```";
    let inner = rest.strip_prefix(FENCE)?;
    let language = run(inner, |c| is_word(c) || c == '+' || c == '-');
    let start = if language > 0 && inner[language..].starts_with('\n') { language + 1 } else { 0 };
    let len = inner[start..].find(FENCE)?;
    Some((2 * FENCE.len() + start + len, &inner[start..start + len]))
}

/// `code`
fn inline_code(rest: &str) -> Option<(usize, &str)> {
    let inner = rest.strip_prefix('`')?;
    let len = run(inner, |c| c != '`' && c != '\n');
    (len > 0 && inner[len..].starts_with('`')).then(|| (len + 2, &inner[..len]))
}

/// a server's own emoji, already escaped: &lt;a:name:123&gt;
fn custom_emoji(rest: &str) -> Option<(usize, String)> {
    let tail = rest.strip_prefix("&lt;")?;
    let (animated, tail) = match tail.strip_prefix('a') {
        Some(t) => (true, t),
        None => (false, tail),
    };
    let named = tail.strip_prefix(':')?;
    let name = &named[..run(named, is_word)];
    let (len, id) = numbered(&named[name.len()..], ":")?;
    if name.is_empty() {
        return None;
    }
    let ext = if animated { "gif" } else { "png" };
    let total = "&lt;:".len() + usize::from(animated) + name.len() + len;
    Some((total, format!("<img class=\"emoji\" title=\":{name}:\" alt=\":{name}:\" src=\"https://cdn.discordapp.com/emojis/{id}.{ext}?size=48\">")))
}

/// &lt;t:123&gt; or &lt;t:123:R&gt;
fn timestamp(rest: &str, look: &Look) -> Option<(usize, String)> {
    const START: &str = "&lt;t:";
    let tail = rest.strip_prefix(START)?;
    let n = digits(tail);
    let mut style = 0;
    if let Some(s) = tail[n..].strip_prefix(':') {
        if s.starts_with(is_word) {
            style = 2;
        }
    }
    if n == 0 || !tail[n + style..].starts_with("&gt;") {
        return None;
    }
    let seconds = tail[..n].parse::<i64>().ok().filter(|s| *s <= MAX_TIMESTAMP);
    let text = seconds.map_or("Invalid Date".into(), |s| full_date(look.clock, s * 1000, look.system_locale));
    Some((START.len() + n + style + "&gt;".len(), format!("<span class=\"ts\">{text}</span>")))
}

/// headings, quotes and small text, which go by line
fn line_html(line: &str) -> String {
    if line.contains(is_line_end) {
        return line.to_string(); // odd line ends (\r and friends) stop the original from seeing these
    }
    let hashes = run(line, |c| c == '#');
    if (1..=3).contains(&hashes) {
        if let Some(text) = line[hashes..].strip_prefix(' ') {
            return format!("<span class=\"h{hashes}\">{text}</span>");
        }
    }
    if let Some(text) = line.strip_prefix("&gt;") {
        return format!("<span class=\"quote\">{}</span>", text.strip_prefix(' ').unwrap_or(text));
    }
    if let Some(text) = line.strip_prefix("-# ") {
        return format!("<span class=\"sub\">{text}</span>");
    }
    line.to_string()
}

/// Puts the code back where its placeholder is: NUL, two letters, a number, NUL
fn put_back(s: &str, letters: &str, saved: &[String]) -> String {
    if saved.is_empty() {
        return s.to_string();
    }
    let start = format!("\0{letters}");
    replace(s, |_, rest| {
        let tail = rest.strip_prefix(start.as_str())?;
        let n = digits(tail);
        let html = saved.get(tail[..n].parse::<usize>().ok()?)?;
        tail[n..].starts_with('\0').then(|| (start.len() + n + 1, html.clone()))
    })
}

/// A message's text as HTML. `mentions` are the people Discord sent along with it.
pub fn render(text: &str, mentions: &[User], guild_id: Option<&str>, look: &Look) -> String {
    // code first, so nothing inside it is formatted
    let mut blocks = Vec::new();
    let s = replace(text, |_, rest| {
        let (len, code) = code_block(rest)?;
        blocks.push(format!("<pre class=\"cb\">{}</pre>", esc(code.strip_prefix('\n').unwrap_or(code))));
        Some((len, format!("\0CB{}\0", blocks.len() - 1)))
    });
    let mut inline = Vec::new();
    let s = replace(&s, |_, rest| {
        let (len, code) = inline_code(rest)?;
        inline.push(format!("<code>{}</code>", esc(code)));
        Some((len, format!("\0IC{}\0", inline.len() - 1)))
    });
    let s = esc(&s);

    let mention = |sign: char, name: &str| format!("<span class=\"mention\">{sign}{}</span>", esc(name));
    let s = replace(&s, |_, rest| custom_emoji(rest));
    let s = replace(&s, |_, rest| {
        let (len, id) = numbered(rest, "&lt;@!").or_else(|| numbered(rest, "&lt;@"))?;
        if let Some(u) = mentions.iter().find(|u| u.id == id) {
            return Some((len, mention('@', display_name(Some(u)))));
        }
        // like the original: people it has to look up are shown by username, not by display name
        let known = look.names.user(id);
        let name = known.as_ref().map_or(id, |u| u.username.as_deref().filter(|n| !n.is_empty()).unwrap_or("Unknown"));
        Some((len, mention('@', name)))
    });
    let s = replace(&s, |_, rest| {
        let (len, id) = numbered(rest, "&lt;@&amp;")?;
        let name = guild_id.and_then(|g| look.names.role_name(g, id));
        Some((len, mention('@', name.as_deref().unwrap_or("role"))))
    });
    let s = replace(&s, |_, rest| {
        let (len, id) = numbered(rest, "&lt;#")?;
        Some((len, mention('#', look.names.channel_name(id).as_deref().unwrap_or(id))))
    });
    let s = replace(&s, |_, rest| timestamp(rest, look));

    let s = pairs(&s, "***", "<b><i>", "</i></b>");
    let s = pairs(&s, "**", "<b>", "</b>");
    let s = pairs(&s, "__", "<u>", "</u>");
    let s = italics(&s, "*");
    let s = italics(&s, "_");
    let s = pairs(&s, "~~", "<s>", "</s>");
    let s = pairs(&s, "||", "<span class=\"spoiler\" onclick=\"this.classList.add('shown')\">", "</span>");

    let s = replace(&s, |_, rest| masked_link(rest));
    let s = replace(&s, bare_link);
    let s = s.split('\n').map(line_html).collect::<Vec<_>>().join("<br>");
    put_back(&put_back(&s, "IC", &inline), "CB", &blocks)
}
