// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! File names: for the files inside the zip, and for the export itself.

use crate::text::{cut_utf16, is_js_space};
use crate::time::{local, Clock};
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

/// longest name, for files in the zip and for exports
const MAX_NAME: usize = 150;
/// longest part after the dot (dot included) that still counts as an extension
const MAX_EXT: usize = 12;
const MAX_EXPORT_BASE: usize = 120;
const EXPORT_EXTENSIONS: [&str; 3] = [".txt", ".html", ".json"];

/// Letters that don't split into "letter + accent", mapped by hand (Polish ł, German ß, ...)
fn special(c: char) -> Option<&'static str> {
    Some(match c {
        'ł' => "l",
        'Ł' => "L",
        'ß' => "ss",
        'æ' => "ae",
        'Æ' => "AE",
        'ø' => "o",
        'Ø' => "O",
        'đ' | 'ð' => "d",
        'Đ' | 'Ð' => "D",
        'þ' => "th",
        'Þ' => "Th",
        'œ' => "oe",
        'Œ' => "OE",
        'ı' => "i",
        _ => return None,
    })
}

/// never two of the same in a row
fn push_once(out: &mut String, c: char) {
    if !out.ends_with(c) {
        out.push(c);
    }
}

fn push_plain(out: &mut String, c: char) {
    match c {
        '\u{300}'..='\u{36f}' => {} // accents split off by the normalization
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => push_once(out, '_'),
        ' ' => push_once(out, ' '),
        '!'..='~' if c != '_' => out.push(c),
        _ => push_once(out, '_'),
    }
}

/// Names Windows keeps for devices: con, prn, aux, nul, com1, lpt1 (also with an extension)
fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul") || numbered("com") || numbered("lpt")
}

fn dot_or_space(c: char) -> bool {
    c == '.' || c == ' '
}

/// A file name every unzip tool shows the same way: plain English letters only (ą -> a, emoji dropped),
/// no characters Windows refuses, no folders, not too long, never empty.
pub fn safe_zip_name(raw: &str) -> String {
    let mut plain = String::with_capacity(raw.len());
    for c in raw.chars() {
        match special(c) {
            Some(s) => plain.push_str(s),
            None => plain.push(c),
        }
    }
    let mut merged = String::with_capacity(plain.len());
    for c in plain.nfkd() {
        push_plain(&mut merged, c);
    }
    let mut s = merged.trim_matches(dot_or_space).to_string();
    if s.chars().all(|c| matches!(c, '_' | '.' | '-' | ' ')) {
        s = "file".to_string();
    }
    if is_reserved(&s) {
        s.insert(0, '_');
    }
    if s.len() > MAX_NAME {
        // only plain ASCII is left here, so bytes are characters
        let ext = extension_at(&s).map_or("", |dot| &s[dot..]);
        s = format!("{}{ext}", s[..MAX_NAME - ext.len()].trim_end_matches(dot_or_space));
    }
    s
}

/// where a short extension starts ("name.jpg" -> 4), if there is one
fn extension_at(name: &str) -> Option<usize> {
    name.rfind('.').filter(|dot| *dot > 0 && name.len() - dot <= MAX_EXT)
}

/// "2026-09-15 16.11.23 someuser - image0.jpg", in local time so the zip sorts by date
pub fn zip_name_for(clock: &dyn Clock, at: i64, username: &str, original: &str) -> String {
    let l = local(clock, at);
    let user = if username.is_empty() { "unknown" } else { username };
    let original = if original.is_empty() { "file" } else { original };
    safe_zip_name(&format!(
        "{}-{:02}-{:02} {:02}.{:02}.{:02} {user} - {original}",
        l.year, l.month, l.day, l.hour, l.minute, l.second
    ))
}

/// "name.jpg", then "name (2).jpg", "name (3).jpg"... Capitals don't make a name different, like on Windows.
pub fn unique_zip_name(name: &str, taken: &mut HashSet<String>) -> String {
    let (stem, ext) = name.split_at(extension_at(name).unwrap_or(name.len()));
    let mut candidate = name.to_string();
    let mut n = 2;
    while !taken.insert(candidate.to_lowercase()) {
        candidate = format!("{stem} ({n}){ext}");
        n += 1;
    }
    candidate
}

// ---------- the export's own name ----------
/// What a chat's or server's name may be in a file name: no characters Windows refuses, at most 120 long
pub fn safe_file_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.chars() {
        let refused = matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\n' | '\r');
        if !refused {
            out.push(c);
        } else if !in_run {
            out.push('_');
        }
        in_run = refused;
    }
    cut_utf16(&out, MAX_EXPORT_BASE)
}

fn split_ext(name: &str) -> (&str, &str) {
    name.split_at(name.rfind('.').filter(|dot| *dot > 0).unwrap_or(name.len()))
}

/// Turns any text into a plain, safe name for an export (never a path)
pub fn clean_export_name(raw: &str) -> String {
    let refused = |c: char| c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
    let replaced: String = raw.chars().map(|c| if refused(c) { '_' } else { c }).collect();
    let mut name = replaced.trim_end_matches(dot_or_space).trim_matches(is_js_space).to_string();
    if name.is_empty() {
        name = "chat-export".to_string();
    }
    if is_reserved(&name) {
        name.insert(0, '_');
    }
    if !EXPORT_EXTENSIONS.contains(&split_ext(&name).1.to_lowercase().as_str()) {
        name.push_str(".txt");
    }
    if name.encode_utf16().count() > MAX_NAME {
        let (_, ext) = split_ext(&name);
        name = format!("{}{ext}", cut_utf16(&name, MAX_NAME - ext.len()).trim_end());
    }
    name
}

/// At most this many bytes long, for hosts that count them (a Japanese letter has three). The extension stays.
pub fn fit_bytes(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_string();
    }
    let (stem, ext) = split_ext(name);
    let mut end = max.saturating_sub(ext.len()).min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", stem[..end].trim_end())
}

/// "x.txt" -> "x (1).txt", for a name that's already there
pub fn numbered(name: &str, n: u32) -> String {
    let (stem, ext) = split_ext(name);
    format!("{stem} ({n}){ext}")
}

/// "[ChatExporter] x.txt" -> "[ChatExporter] x files.zip", then "... files (part 2).zip"
pub fn zip_part_name(export_name: &str, part: usize) -> String {
    let (stem, _) = split_ext(export_name);
    if part == 1 {
        format!("{stem} files.zip")
    } else {
        format!("{stem} files (part {part}).zip")
    }
}
