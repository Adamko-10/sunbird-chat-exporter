// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! "png, mp4" or "images, videos": which files an export keeps.

use crate::model::Attachment;
use crate::text::is_js_space;
use std::collections::HashSet;

struct Kind {
    name: &'static str,
    /// other words people use for it
    also: &'static [&'static str],
    exts: &'static [&'static str],
    mime: Option<&'static str>,
}

const KINDS: [Kind; 5] = [
    Kind {
        name: "images",
        also: &["image", "img", "picture", "pictures", "pics", "pic", "photo", "photos"],
        exts: &["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "avif", "svg", "tif", "tiff", "ico"],
        mime: Some("image/"),
    },
    Kind {
        name: "videos",
        also: &["video", "vid", "vids", "clip", "clips"],
        exts: &["mp4", "mov", "webm", "mkv", "avi", "m4v", "wmv", "flv", "3gp"],
        mime: Some("video/"),
    },
    Kind {
        name: "audio",
        also: &["sound", "sounds", "music", "voice", "audios"],
        exts: &["mp3", "ogg", "wav", "m4a", "flac", "opus", "aac", "wma", "mid", "midi"],
        mime: Some("audio/"),
    },
    Kind {
        name: "documents",
        also: &["document", "doc", "docs", "text"],
        exts: &[
            "pdf", "doc", "docx", "txt", "md", "rtf", "odt", "xls", "xlsx", "csv", "ods", "ppt", "pptx", "odp", "json",
            "log",
        ],
        mime: None,
    },
    Kind {
        name: "archives",
        also: &["archive", "zips", "compressed"],
        exts: &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "jar", "mrpack"],
        mime: None,
    },
];
const MAX_EXTENSION: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTypes {
    /// as shown in notes and headers: "png, mp4" or "images"
    pub label: String,
    exts: HashSet<String>,
    /// "image/" and so on: files Discord says are that kind count too
    mimes: Vec<&'static str>,
}

/// "png, .MP4 images" -> file types; None when empty; an explanation when something isn't understood
pub fn parse_file_types(text: &str) -> Result<Option<FileTypes>, String> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c| is_js_space(c) || matches!(c, ',' | ';' | '|' | '/'))
        .map(|w| w.strip_prefix("*.").or_else(|| w.strip_prefix('.')).unwrap_or(w))
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return Ok(None);
    }
    let mut types = FileTypes { label: words.join(", "), exts: HashSet::new(), mimes: Vec::new() };
    let mut bad = Vec::new();
    for w in words {
        if let Some(kind) = KINDS.iter().find(|k| k.name == w || k.also.contains(&w)) {
            types.exts.extend(kind.exts.iter().map(|e| e.to_string()));
            types.mimes.extend(kind.mime);
        } else if w.len() <= MAX_EXTENSION && w.bytes().all(|b| b.is_ascii_alphanumeric()) {
            types.exts.insert(w.to_string());
        } else {
            bad.push(format!("`{w}`"));
        }
    }
    if bad.is_empty() {
        return Ok(Some(types));
    }
    Err(format!(
        "Didn't understand file type{} {}. Use extensions like `png, mp4, pdf` or kinds: `images, videos, audio, documents, archives`.",
        if bad.len() == 1 { "" } else { "s" },
        bad.join(", ")
    ))
}

impl FileTypes {
    pub fn matches(&self, a: &Attachment) -> bool {
        let name = a.filename.as_deref().unwrap_or("");
        let ext = name.rsplit_once('.').map(|(_, ext)| ext.to_lowercase()).unwrap_or_default();
        if self.exts.contains(&ext) {
            return true;
        }
        let mime = a.content_type.as_deref().unwrap_or("").to_lowercase();
        self.mimes.iter().any(|m| mime.starts_with(m))
    }
}
