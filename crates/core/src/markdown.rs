// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Discord's text formatting -> HTML. The original is a chain of regular expressions, each working on what the
//! one before left behind. This follows the same steps in the same order, because their side effects are part of how
//! an export looks. Links are the exception: the original looks for them last, when the formatting already went
//! through them, and so breaks some. Here they are taken out first (PORT-MAP.md, 3 and 4).

use crate::context::Look;
use crate::links::tidy;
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

/// [text](https://...): the length of it all, the text and the address
fn masked_link(rest: &str) -> Option<(usize, &str, &str)> {
    let inner = rest.strip_prefix('[')?;
    let text = &inner[..run(inner, |c| c != ']')];
    let link = inner[text.len()..].strip_prefix("](")?;
    let len = url_len(link, |c| !is_js_space(c) && !matches!(c, ')' | '\0'))?;
    if text.is_empty() || !link[len..].starts_with(')') {
        return None;
    }
    Some(("[](".len() + text.len() + len + ")".len(), text, &link[..len]))
}

/// Is there a _ or __ in this line that still waits for its end? One in the middle of a word doesn't count.
fn underscore_open(line: &str) -> bool {
    let (mut open, mut before, mut rest) = (false, None, line);
    while let Some(c) = rest.chars().next() {
        let len = run(rest, |c| c == '_').max(c.len_utf8());
        let after = &rest[len..];
        if c == '_' {
            let starts = !before.is_some_and(is_word) && !after.starts_with(is_js_space);
            open = if open { after.starts_with(is_word) } else { starts };
        }
        (before, rest) = (Some(c), after);
    }
    open
}

/// How long the link at the start of `rest` is. `line` is what comes before it in the same line. What only stands
/// around a link doesn't belong to it: <...>, quotes, the full stop of a sentence, the end of **bold** text.
fn bare_link(rest: &str, line: &str) -> Option<usize> {
    let whole = url_len(rest, |c| !is_js_space(c) && !matches!(c, '<' | '>' | '"' | '\0'))?;
    let scheme = rest.find("//")? + 2;
    let tail = &rest[scheme..whole];
    let open_marks = ["**", "~~"].into_iter().filter(|mark| line.matches(mark).count() % 2 == 1);
    let mark_end = open_marks.chain(["||"]).filter_map(|mark| tail.find(mark)).min();
    // a masked link right behind it is one of its own
    let masked = tail.match_indices('[').map(|(at, _)| at).find(|at| masked_link(&rest[scheme + at..]).is_some());
    let end = mark_end.into_iter().chain(masked).min().unwrap_or(tail.len());

    let ends: &[char] = if underscore_open(line) { &['\'', '_'] } else { &['\''] };
    let mut url = &rest[..scheme + end];
    loop {
        let shorter = tidy(url).trim_end_matches(ends);
        if shorter.len() == url.len() {
            break;
        }
        url = shorter;
    }
    // just "https://" with nothing after it isn't a link
    (url.len() > scheme).then_some(url.len())
}

/// Takes the links out before anything else is formatted, so no formatting gets into them, and leaves placeholders.
/// The text of a masked link stays, as it can be formatted.
fn take_links(s: &str) -> (String, Vec<String>) {
    let mut links = Vec::new();
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    while let Some(c) = s[at..].chars().next() {
        let rest = &s[at..];
        let line = &out[out.rfind(is_line_end).unwrap_or(0)..];
        if let Some((len, text, url)) = masked_link(rest) {
            out += &put_away(&mut links, LINK_TAG, format!("<a href=\"{}\" target=\"_blank\">", esc(url)));
            out += text;
            out += &put_away(&mut links, LINK_TAG, "</a>".into());
            at += len;
        } else if let Some(len) = (c == 'h').then_some(rest).and_then(|rest| bare_link(rest, line)) {
            let url = esc(&rest[..len]);
            out += &put_away(&mut links, LINK, format!("<a href=\"{url}\" target=\"_blank\">{url}</a>"));
            at += len;
        } else {
            out.push(c);
            at += c.len_utf8();
        }
    }
    (out, links)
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

/// What stands in the text for something that's already finished: how the placeholder starts and ends, around a number
type Holder = (&'static str, &'static str);
const CODE_BLOCK: Holder = ("\0CB", "\0");
const INLINE_CODE: Holder = ("\0IC", "\0");
/// a written-out link is a word for the formatting next to it, so this starts and ends like one
const LINK: Holder = ("k\0LK", "\0k");
/// the start and the end of a masked link's tag
const LINK_TAG: Holder = ("\0LT", "\0");

/// Keeps the finished HTML and gives its placeholder
fn put_away(saved: &mut Vec<String>, (start, end): Holder, html: String) -> String {
    saved.push(html);
    format!("{start}{}{end}", saved.len() - 1)
}

/// Puts the finished HTML back where its placeholder is
fn put_back(s: &str, (start, end): Holder, saved: &[String]) -> String {
    if saved.is_empty() {
        return s.to_string();
    }
    replace(s, |_, rest| {
        let tail = rest.strip_prefix(start)?;
        let n = digits(tail);
        let html = saved.get(tail[..n].parse::<usize>().ok()?)?;
        tail[n..].starts_with(end).then(|| (start.len() + n + end.len(), html.clone()))
    })
}

/// A message's text as HTML. `mentions` are the people Discord sent along with it.
pub fn render(text: &str, mentions: &[User], guild_id: Option<&str>, look: &Look) -> String {
    // code first, so nothing inside it is formatted
    let mut blocks = Vec::new();
    let s = replace(text, |_, rest| {
        let (len, code) = code_block(rest)?;
        let html = format!("<pre class=\"cb\">{}</pre>", esc(code.strip_prefix('\n').unwrap_or(code)));
        Some((len, put_away(&mut blocks, CODE_BLOCK, html)))
    });
    let mut inline = Vec::new();
    let s = replace(&s, |_, rest| {
        let (len, code) = inline_code(rest)?;
        Some((len, put_away(&mut inline, INLINE_CODE, format!("<code>{}</code>", esc(code)))))
    });
    let (s, links) = take_links(&s);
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

    let s = s.split('\n').map(line_html).collect::<Vec<_>>().join("<br>");
    let s = put_back(&put_back(&s, LINK, &links), LINK_TAG, &links);
    put_back(&put_back(&s, INLINE_CODE, &inline), CODE_BLOCK, &blocks)
}
