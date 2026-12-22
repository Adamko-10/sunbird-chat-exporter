// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Puts the files people sent into a zip next to the export.

use crate::context::Look;
use crate::names::{unique_zip_name, zip_part_name};
use crate::select::{Plan, PlannedFile};
use crate::source::{Progress, Source, SourceError};
use crate::storage::Storage;
use crate::text::{count, fmt_size, plural};
use crate::time::full_date;
use crate::zip_writer::{ZipError, ZipLimits, ZipWriter};
use std::collections::HashSet;
use std::io::{self, Read};
use std::time::Duration;

/// stop when the drive would have less than this left after the next file
const SPACE_MARGIN: u64 = 200 * 1024 * 1024;
const MAX_ATTEMPTS: usize = 4;
/// how long to wait before trying a failed download again
const RETRY_WAITS_MS: [u64; MAX_ATTEMPTS - 1] = [1000, 3000, 7000];
const MAX_WAIT_MS: u64 = 60_000;
/// waits are cut into pieces this long, so a cancel doesn't take a minute
const WAIT_STEP_MS: u64 = 250;
const CHUNK: usize = 64 * 1024;
const PHOTO_EXTENSIONS: [&str; 7] = [".jpg", ".jpeg", ".png", ".webp", ".heic", ".heif", ".avif"];
const MISSING_LIST: &str = "_files that could not be downloaded.txt";
const CANCELLED: &str = "not downloaded: you cancelled the export";
const DISCORD_HOSTS: [&str; 2] = ["cdn.discordapp.com", "cdn.discord.com"];
const DISCORD_MEDIA: &str = ".discordapp.net";

/// Only Discord's own file servers, only https. An address with a login in it (user@host) is never Discord's.
pub fn allowed_url(url: &str) -> bool {
    let Some(rest) = url.get(..8).filter(|s| s.eq_ignore_ascii_case("https://")).map(|s| &url[s.len()..]) else {
        return false;
    };
    let authority = &rest[..rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len())];
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    let host = host.to_ascii_lowercase();
    let plain = host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    plain
        && port.bytes().all(|b| b.is_ascii_digit())
        && (DISCORD_HOSTS.contains(&host.as_str()) || host.ends_with(DISCORD_MEDIA))
}

/// Why one file didn't make it
enum Failure {
    Cancelled,
    /// just this file, although it could work another time
    File(String),
    /// just this file, and another try won't help (deleted, too big...)
    Gone(String),
    /// nothing else can work either (drive full...)
    Fatal(String),
}

enum Problem {
    Source(SourceError),
    Zip(ZipError),
    Cancelled,
}

impl From<ZipError> for Problem {
    fn from(e: ZipError) -> Self {
        Self::Zip(e)
    }
}

/// Could the same download work at another time?
fn can_retry(e: &SourceError) -> bool {
    matches!(
        e,
        SourceError::RateLimited { .. }
            | SourceError::Network(_)
            | SourceError::Http { status: 408 | 425 | 429 | 500.., .. }
    )
}

/// How long to wait before the next try; None when that was the last one
fn retry_wait(e: &SourceError, attempt: usize) -> Option<u64> {
    let usual = RETRY_WAITS_MS.get(attempt - 1).copied().filter(|_| can_retry(e))?;
    match e {
        SourceError::RateLimited { retry_after_ms } if *retry_after_ms > 0 => Some((*retry_after_ms).min(MAX_WAIT_MS)),
        _ => Some(usual),
    }
}

fn describe(e: &SourceError, attempts: usize) -> String {
    let tries = if attempts > 1 { format!(" (tried {attempts} times)") } else { String::new() };
    match e {
        SourceError::Http { status: status @ (404 | 410), .. } => {
            format!("Discord says the file doesn't exist anymore (HTTP {status})")
        }
        SourceError::Forbidden | SourceError::Http { status: 403, .. } => {
            "Discord refused the download (HTTP 403)".into()
        }
        SourceError::Http { status, .. } => format!("Discord's file server answered HTTP {status}{tries}"),
        SourceError::RateLimited { .. } => format!("Discord's file server answered HTTP 429{tries}"),
        SourceError::Network(why) => format!("network problem: {why}{tries}"),
        SourceError::Unsupported(why) => why.clone(),
    }
}

fn describe_zip(e: ZipError) -> Failure {
    match e {
        ZipError::Io(e) if e.kind() == io::ErrorKind::StorageFull => Failure::Fatal("the drive is full".into()),
        ZipError::Io(e) => Failure::Fatal(format!("couldn't write to the zip ({e})")),
        other => Failure::Gone(other.to_string()),
    }
}

/// How the downloads went
pub struct Downloaded {
    pub text: String,
    pub ok: bool,
    pub zips: Vec<String>,
    /// files aren't in the zip that could be another time (cancelled, connection, full drive)
    pub missing: bool,
}

pub struct Downloader<'a> {
    pub source: &'a dyn Source,
    pub progress: &'a dyn Progress,
    pub storage: &'a dyn Storage,
    pub look: Look<'a>,
    pub limits: ZipLimits,
}

impl Downloader<'_> {
    fn wait(&self, ms: u64) {
        let mut left = ms;
        while left > 0 && !self.progress.cancelled() {
            let step = left.min(WAIT_STEP_MS);
            self.source.wait(Duration::from_millis(step));
            left -= step;
        }
    }

    /// Streams one download into the zip. Whatever goes wrong, the zip then has nothing of this file.
    fn try_once(&self, zip: &mut ZipWriter, file: &PlannedFile, name: &str) -> Result<u64, Problem> {
        let mut entry = zip.begin_entry(name, file.at, file.size)?;
        let mut body = self.source.open_file(&file.url).map_err(Problem::Source)?;
        let mut chunk = vec![0; CHUNK];
        let mut bytes = 0;
        loop {
            if self.progress.cancelled() {
                return Err(Problem::Cancelled);
            }
            match body.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    entry.write(&chunk[..n])?;
                    bytes += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Problem::Source(SourceError::Network(e.to_string()))),
            }
        }
        entry.commit()?;
        Ok(bytes)
    }

    fn fetch(&self, zip: &mut ZipWriter, file: &PlannedFile, name: &str) -> Result<u64, Failure> {
        if !allowed_url(&file.url) {
            return Err(Failure::Gone("skipped for safety: not a link to Discord's own file servers".into()));
        }
        let mut attempt = 1;
        loop {
            match self.try_once(zip, file, name) {
                Ok(bytes) => return Ok(bytes),
                Err(Problem::Cancelled) => return Err(Failure::Cancelled),
                Err(Problem::Zip(e)) => return Err(describe_zip(e)),
                Err(Problem::Source(e)) => match retry_wait(&e, attempt) {
                    Some(ms) => self.wait(ms),
                    None if can_retry(&e) => return Err(Failure::File(describe(&e, attempt))),
                    None => return Err(Failure::Gone(describe(&e, attempt))),
                },
            }
            if self.progress.cancelled() {
                return Err(Failure::Cancelled);
            }
            attempt += 1;
        }
    }

    /// Downloads the planned files into a zip named after the saved export, and says how it went
    pub fn run(&self, plan: &Plan, export_name: &str) -> Downloaded {
        let list = &plan.files;
        let is_photo = |f: &PlannedFile| {
            let name = f.original.to_ascii_lowercase();
            PHOTO_EXTENSIONS.iter().any(|e| name.ends_with(e))
        };
        // Discord's sizes are only a guide: the photo files it serves can be several times bigger
        let bigger = if list.iter().any(is_photo) { ", photos can end up bigger" } else { "" };
        let (files, about) = (plural(list.len(), "file"), fmt_size(plan.total_bytes()));
        self.progress.update(Some(0.0), &format!("Downloading {files}..."));
        self.progress.note(&format!("Downloading {files} (about {about}{bigger}) into a zip next to it..."));

        let part_name = |part| zip_part_name(export_name, part);
        let mut zip = ZipWriter::new(self.storage, self.look.clock, self.limits, part_name);
        let mut names = HashSet::new();
        let mut failed: Vec<(&PlannedFile, String)> = Vec::new();
        let (mut saved, mut saved_bytes) = (0, 0u64);
        // set when something stops all further downloads: for the list of missing files, and for the message
        let mut stopped: Option<(String, String)> = None;
        let mut missing = false;

        for (i, file) in list.iter().enumerate() {
            if let Some((why, _)) = &stopped {
                failed.push((file, why.clone()));
                missing = true;
                continue;
            }
            if self.progress.cancelled() {
                failed.push((file, CANCELLED.into()));
                missing = true;
                continue;
            }
            // stop while there is still room left, instead of filling the drive to the brim
            if let Some(free) = self.storage.free_space().filter(|f| *f < file.size.saturating_add(SPACE_MARGIN)) {
                let why = format!("the drive is almost full, only {} left", fmt_size(free));
                let note = format!(" because the drive is almost full (only {} left)", fmt_size(free));
                failed.push((file, format!("not downloaded: {why}")));
                stopped = Some((format!("not downloaded: {why}"), note));
                missing = true;
                continue;
            }
            // the plan's names are already safe and different; this only guards against surprises
            let name = unique_zip_name(&file.name, &mut names);
            let fetched = self.fetch(&mut zip, file, &name);
            missing |= !matches!(fetched, Ok(_) | Err(Failure::Gone(_)));
            match fetched {
                Ok(bytes) => {
                    saved += 1;
                    saved_bytes += bytes;
                }
                Err(Failure::Cancelled) => failed.push((file, CANCELLED.into())),
                Err(Failure::File(why) | Failure::Gone(why)) => failed.push((file, why)),
                Err(Failure::Fatal(why)) => {
                    stopped = Some((format!("not downloaded: {why}"), format!(" (downloading stopped: {why})")));
                    failed.push((file, why));
                }
            }
            let text =
                format!("Downloading files: {} of {} ({})", count(i + 1), count(list.len()), fmt_size(saved_bytes));
            self.progress.update(Some((i + 1) as f64 / list.len() as f64), &text);
        }

        // a list of what's missing and why, inside the zip (skipped when nothing was saved at all)
        let list_saved = saved > 0 && !failed.is_empty() && self.add_missing_list(&mut zip, &failed, &mut names);
        let (zips, zip_error) = match zip.finish() {
            Ok(zips) => (zips, None),
            Err(e) => (Vec::new(), Some(e.to_string())),
        };
        missing |= saved > 0 && zips.is_empty();

        if zips.is_empty() || saved == 0 {
            let first = failed.first().map(|(_, why)| why.trim_start_matches("not downloaded: ").to_string());
            let why = zip_error.or(first).map(|w| format!(" ({w})")).unwrap_or_default();
            let text = if self.progress.cancelled() {
                "File downloads cancelled, no files were saved (the messages are saved).".to_string()
            } else {
                format!("None of the {} files could be downloaded{why}. The messages are saved.", count(list.len()))
            };
            return Downloaded { text, ok: false, zips, missing };
        }

        let first = self.storage.shown_as(&zips[0]);
        let place = match zips.len() - 1 {
            0 => format!("`{first}`"),
            more => format!("`{first}` and {more} more part{} next to it", if more > 1 { "s" } else { "" }),
        };
        let mut text =
            format!("Saved {} of {} files ({}) to {place}.", count(saved), count(list.len()), fmt_size(saved_bytes));
        if !failed.is_empty() {
            let were = if failed.len() == 1 { "wasn't" } else { "weren't" };
            let because = match &stopped {
                _ if self.progress.cancelled() => " because you cancelled",
                Some((_, note)) => note,
                None => "",
            };
            let list = if list_saved { ", the list is inside the zip." } else { "." };
            text += &format!(" {} {were} saved{because}{list}", count(failed.len()));
        }
        Downloaded { text, ok: true, zips, missing }
    }

    fn add_missing_list(
        &self,
        zip: &mut ZipWriter,
        failed: &[(&PlannedFile, String)],
        names: &mut HashSet<String>,
    ) -> bool {
        let one = |(f, why): &(&PlannedFile, String)| {
            let when = full_date(self.look.clock, f.at, self.look.system_locale);
            format!(
                "{}\n  original name: {}\n  sent by {} on {when}\n  why: {why}\n  link: {}\n",
                f.name, f.original, f.author, f.url
            )
        };
        let entries = failed.iter().map(one).collect::<Vec<_>>().join("\n");
        let text = format!("{} file(s) from this export could not be saved into the zip:\n\n{entries}", failed.len());
        zip.add_bytes(&unique_zip_name(MISSING_LIST, names), self.look.clock.now_ms(), text.as_bytes()).is_ok()
    }
}
