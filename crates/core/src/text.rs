// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Small text helpers that copy JavaScript's behaviour, because exports must look like the TypeScript plugin's.

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;
const GB: u64 = 1024 * MB;

/// Text made safe to put into HTML.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// "1,234,567"
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// grouped(), for the lengths of lists
pub fn count(n: usize) -> String {
    grouped(n as u64)
}

/// "1 link", "1,234 links"
pub fn plural(n: usize, word: &str) -> String {
    format!("{} {word}{}", count(n), if n == 1 { "" } else { "s" })
}

/// "600 messages with links", "1 message with links" (kind starts with "messages")
pub fn count_of(n: usize, kind: &str) -> String {
    let kind = match kind.strip_prefix("messages") {
        Some(rest) if n == 1 => format!("message{rest}"),
        _ => kind.to_string(),
    };
    format!("{} {kind}", count(n))
}

/// n / unit with a fixed number of decimals, halves rounded up like JavaScript's toFixed
/// (Rust's own formatting rounds halves to even, which would give other sizes now and then).
fn fixed(n: u64, unit: u64, decimals: u32) -> String {
    let scale = 10u128.pow(decimals);
    let unit = u128::from(unit);
    let scaled = (u128::from(n) * scale + unit / 2) / unit;
    format!("{}.{:0width$}", scaled / scale, scaled % scale, width = decimals as usize)
}

/// "812 B", "1.5 KB", "3.2 MB", "1.25 GB"
pub fn fmt_size(n: u64) -> String {
    match n {
        _ if n < KB => format!("{n} B"),
        _ if n < MB => format!("{} KB", fixed(n, KB, 1)),
        _ if n < GB => format!("{} MB", fixed(n, MB, 1)),
        _ => format!("{} GB", fixed(n, GB, 2)),
    }
}

/// The first `max` UTF-16 units, which is how JavaScript counts. An emoji cut in half becomes U+FFFD,
/// the same thing JavaScript writes to a file.
pub fn cut_utf16(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string(); // never more UTF-16 units than bytes
    }
    let units: Vec<u16> = s.encode_utf16().take(max).collect();
    String::from_utf16_lossy(&units)
}

/// JavaScript's \s
pub fn is_js_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

/// JavaScript's \w (English letters only)
pub fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The characters JavaScript's "." doesn't match
pub fn is_line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// The text, unless it's missing or empty (JavaScript's `if (text)`)
pub fn filled(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}
