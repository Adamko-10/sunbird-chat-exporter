// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Puts the files people sent into a zip next to the export.

use crate::context::Look;
use crate::engine::{breathe, AsyncSource, AsyncStorage, Body};
use crate::names::{unique_zip_name, zip_part_name};
use crate::select::{Plan, PlannedFile};
use crate::source::{Progress, SourceError};
use crate::text::{count, fmt_size, plural};
use crate::time::{full_date, next_id};
use crate::zip_writer::{AsyncZipWriter, ZipError, ZipLimits};
use std::collections::HashSet;
use std::io;
use std::time::Duration;

/// stop when the drive would have less than this left after the next file
const SPACE_MARGIN: u64 = 200 * 1024 * 1024;
const MAX_ATTEMPTS: usize = 4;
/// how long to wait before trying a failed download again
const RETRY_WAITS_MS: [u64; MAX_ATTEMPTS - 1] = [1000, 3000, 7000];
const MAX_WAIT_MS: u64 = 60_000;
/// After this many files in a row that failed because nothing could be reached, the next one gets as much patience as
/// reading messages does (about 6 minutes). If that doesn't help either, the rest isn't tried anymore.
const LOST_AFTER: usize = 3;
const PATIENT_ATTEMPTS: usize = 20;
const PATIENT_STEP_MS: u64 = 2000;
/// waits are cut into pieces this long, so a cancel doesn't take a minute
const WAIT_STEP_MS: u64 = 250;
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
    /// nothing could be reached
    Lost(String),
    /// just this file, although it could work another time
    File(String),
    /// just this file, and another try won't help (too big...)
    Gone(String),
    /// the same: the server says it's gone or not for us. It says that too when the link has run out.
    Refused(String),
    /// nothing else can work either (drive full...)
    Fatal(String),
}

enum Problem {
    Source(SourceError),
    /// one piece failed this many times. Starting the file over would only ask for the same piece again.
    GaveUp(SourceError, usize),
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
fn retry_wait(e: &SourceError, attempt: usize, patient: bool) -> Option<u64> {
    let usual = match patient {
        true => (attempt < PATIENT_ATTEMPTS).then_some(PATIENT_STEP_MS * attempt as u64),
        false => RETRY_WAITS_MS.get(attempt - 1).copied(),
    };
    let usual = usual.filter(|_| can_retry(e))?;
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

fn failure(e: &SourceError, attempts: usize) -> Failure {
    let why = describe(e, attempts);
    match e {
        SourceError::Network(_) => Failure::Lost(why),
        SourceError::Forbidden | SourceError::Http { status: 403 | 404 | 410, .. } => Failure::Refused(why),
        e if can_retry(e) => Failure::File(why),
        _ => Failure::Gone(why),
    }
}

/// Links to files stop working after about a day. They say when: `ex`, in seconds, as a hexadecimal number.
fn has_run_out(url: &str, now: i64) -> bool {
    let ex = url.split(['?', '&']).find_map(|part| part.strip_prefix("ex="));
    ex.and_then(|ex| i64::from_str_radix(ex, 16).ok()).is_some_and(|ex| ex.saturating_mul(1000) <= now)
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
    /// how many files are in them
    pub saved: usize,
    /// files aren't in the zip that could be another time (cancelled, connection, full drive)
    pub missing: bool,
}

pub struct Downloader<'a> {
    pub source: &'a dyn AsyncSource,
    pub progress: &'a dyn Progress,
    pub storage: &'a dyn AsyncStorage,
    pub look: Look<'a>,
    pub limits: ZipLimits,
    /// pause before Discord is asked for something else than files
    pub delay: Duration,
}

impl Downloader<'_> {
    async fn wait(&self, ms: u64) {
        let mut left = ms;
        while left > 0 && !self.progress.cancelled() {
            let step = left.min(WAIT_STEP_MS);
            self.source.wait(Duration::from_millis(step)).await;
            left -= step;
        }
    }

    async fn wait_to_retry(&self, ms: u64, attempt: usize, patient: bool) {
        if patient {
            self.progress.trying_again(attempt as u64 + 1, PATIENT_ATTEMPTS as u64);
        }
        self.wait(ms).await;
    }

    /// The next piece of a file. A piece that didn't come is asked for again when the client can do that, so a
    /// hiccup near the end of a big video doesn't cost everything before it.
    async fn piece(&self, body: &mut (dyn Body + '_), patient: bool) -> Result<Option<Vec<u8>>, Problem> {
        let mut attempt = 1;
        loop {
            if self.progress.cancelled() {
                return Err(Problem::Cancelled);
            }
            let e = match body.next().await {
                Ok(piece) => return Ok(piece),
                Err(e) => e,
            };
            if !body.resumes() {
                return Err(Problem::Source(e));
            }
            match retry_wait(&e, attempt, patient) {
                Some(ms) => self.wait_to_retry(ms, attempt, patient).await,
                None => return Err(Problem::GaveUp(e, attempt)),
            }
            attempt += 1;
        }
    }

    /// Streams the rest of a download into the file that was begun in the zip
    async fn stream(
        &self,
        zip: &mut AsyncZipWriter<'_>,
        body: &mut (dyn Body + '_),
        first: impl IntoIterator<Item = Vec<u8>>,
        patient: bool,
    ) -> Result<u64, Problem> {
        let mut bytes = 0;
        for piece in first {
            bytes += piece.len() as u64;
            zip.write(piece).await?;
        }
        while let Some(piece) = self.piece(body, patient).await? {
            bytes += piece.len() as u64;
            zip.write(piece).await?;
            breathe(self.source).await;
        }
        zip.commit().await?;
        Ok(bytes)
    }

    /// One download into the zip. Whatever goes wrong, the zip then has nothing of this file.
    async fn try_once(
        &self,
        zip: &mut AsyncZipWriter<'_>,
        url: &str,
        file: &PlannedFile,
        name: &str,
        patient: bool,
    ) -> Result<u64, Problem> {
        if !self.storage.append_only() {
            zip.begin(name, file.at, file.size).await?;
            let mut body = self.source.open_file(url).await.map_err(Problem::Source)?;
            return self.stream(zip, body.as_mut(), None, patient).await;
        }
        // nothing can be taken back here, so a file only goes in once it's clear that it comes; and one that's
        // complete already doesn't need its sizes behind the data
        let mut body = self.source.open_file(url).await.map_err(Problem::Source)?;
        let first = self.piece(body.as_mut(), patient).await?;
        let second = if first.is_some() { self.piece(body.as_mut(), patient).await? } else { None };
        let first = first.unwrap_or_default();
        let Some(second) = second else {
            let bytes = first.len() as u64;
            zip.add(name, file.at, first).await?;
            return Ok(bytes);
        };
        zip.begin(name, file.at, file.size).await?;
        self.stream(zip, body.as_mut(), [first, second], patient).await
    }

    async fn fetch(
        &self,
        zip: &mut AsyncZipWriter<'_>,
        url: &str,
        file: &PlannedFile,
        name: &str,
        patient: bool,
    ) -> Result<u64, Failure> {
        if !allowed_url(url) {
            return Err(Failure::Gone("skipped for safety: not a link to Discord's own file servers".into()));
        }
        let mut attempt = 1;
        loop {
            let tried = self.try_once(zip, url, file, name, patient).await;
            if tried.is_err() {
                zip.discard().await;
            }
            match tried {
                Ok(bytes) => return Ok(bytes),
                Err(Problem::Cancelled) => return Err(Failure::Cancelled),
                Err(Problem::Zip(e)) => return Err(describe_zip(e)),
                Err(Problem::GaveUp(e, attempts)) => return Err(failure(&e, attempts)),
                Err(Problem::Source(e)) => match retry_wait(&e, attempt, patient) {
                    Some(ms) => self.wait_to_retry(ms, attempt, patient).await,
                    None => return Err(failure(&e, attempt)),
                },
            }
            if self.progress.cancelled() {
                return Err(Failure::Cancelled);
            }
            attempt += 1;
        }
    }

    /// Asks for the message again: its link to this file is a new one then. None when the message or the file in it
    /// is gone.
    async fn new_link(&self, file: &PlannedFile) -> Result<Option<String>, SourceError> {
        let before = next_id(&file.message_id);
        let mut attempt = 1;
        loop {
            self.source.wait(self.delay).await;
            let e = match self.source.messages(&file.channel_id, Some(&before), 1).await {
                Ok(page) => {
                    let files = page.iter().filter(|m| m.id == file.message_id).flat_map(|m| m.files());
                    let link = files.filter(|a| a.id == file.id).find_map(|a| a.url.clone());
                    return Ok(link.filter(|url| *url != file.url));
                }
                Err(SourceError::Http { status: 404, .. }) => return Ok(None),
                Err(e) => e,
            };
            let Some(ms) = retry_wait(&e, attempt, false).filter(|_| !self.progress.cancelled()) else {
                return Err(e);
            };
            self.wait(ms).await;
            attempt += 1;
        }
    }

    /// One file into the zip, with a new link when its own has run out meanwhile
    async fn get(
        &self,
        zip: &mut AsyncZipWriter<'_>,
        file: &PlannedFile,
        name: &str,
        patient: bool,
    ) -> Result<u64, Failure> {
        let first = self.fetch(zip, &file.url, file, name, patient).await;
        if !matches!(first, Err(Failure::Refused(_))) || !has_run_out(&file.url, self.look.clock.now_ms()) {
            return first;
        }
        match self.new_link(file).await {
            Ok(Some(url)) => self.fetch(zip, &url, file, name, patient).await,
            Ok(None) => first,
            Err(_) if self.progress.cancelled() => Err(Failure::Cancelled),
            Err(_) => Err(Failure::File("its link has run out, and Discord didn't give a new one".into())),
        }
    }

    /// Downloads the planned files into a zip named after the saved export, and says how it went
    pub async fn run(&self, plan: &Plan, export_name: &str) -> Downloaded {
        let list = &plan.files;
        let is_photo = |f: &PlannedFile| {
            let name = f.original.to_ascii_lowercase();
            PHOTO_EXTENSIONS.iter().any(|e| name.ends_with(e))
        };
        // Discord's sizes are only a guide: the photo files it serves can be several times bigger
        let bigger = if list.iter().any(is_photo) { ", photos can end up bigger" } else { "" };
        let (files, about) = (plural(list.len(), "file"), fmt_size(plan.total_bytes()));
        self.progress.downloading(list.len(), plan.total_bytes());
        self.progress.update(Some(0.0), &format!("Downloading {files}..."));
        self.progress.note(&format!("Downloading {files} (about {about}{bigger}) into a zip next to it..."));

        let part_name = |part| zip_part_name(export_name, part);
        let mut zip = AsyncZipWriter::new(self.storage, self.look.clock, Some(self.source), self.limits, part_name);
        let mut names = HashSet::new();
        let mut failed: Vec<(&PlannedFile, String)> = Vec::new();
        let (mut saved, mut saved_bytes) = (0, 0u64);
        // set when something stops all further downloads: for the list of missing files, and for the message
        let mut stopped: Option<(String, String)> = None;
        let mut missing = false;
        // files in a row that failed because nothing could be reached
        let mut lost = 0;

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
            let patient = lost >= LOST_AFTER;
            let fetched = self.get(&mut zip, file, &name, patient).await;
            lost = if matches!(fetched, Err(Failure::Lost(_))) { lost + 1 } else { 0 };
            missing |= !matches!(fetched, Ok(_) | Err(Failure::Gone(_) | Failure::Refused(_)));
            match fetched {
                Ok(bytes) => {
                    saved += 1;
                    saved_bytes += bytes;
                }
                Err(Failure::Cancelled) => failed.push((file, CANCELLED.into())),
                // (when patience didn't help, the rest would only fail one by one)
                Err(Failure::Lost(why)) if !patient => failed.push((file, why)),
                Err(Failure::File(why) | Failure::Gone(why) | Failure::Refused(why)) => failed.push((file, why)),
                Err(Failure::Lost(why) | Failure::Fatal(why)) => {
                    stopped = Some((format!("not downloaded: {why}"), format!(" (downloading stopped: {why})")));
                    failed.push((file, why));
                }
            }
            let text =
                format!("Downloading files: {} of {} ({})", count(i + 1), count(list.len()), fmt_size(saved_bytes));
            self.progress.update(Some((i + 1) as f64 / list.len() as f64), &text);
        }

        // a list of what's missing and why, inside the zip (skipped when nothing was saved at all, unless an empty
        // zip can't be removed)
        let list_wanted = !failed.is_empty() && (saved > 0 || zip.must_stay());
        let list_saved = list_wanted && self.add_missing_list(&mut zip, &failed, &mut names).await;
        let (zips, zip_error) = match zip.finish().await {
            Ok(zips) => (zips, None),
            Err(e) => (zip.done().to_vec(), Some(e.to_string())),
        };
        missing |= saved > 0 && (zips.is_empty() || zip_error.is_some());

        if zips.is_empty() || saved == 0 {
            let first = failed.first().map(|(_, why)| why.trim_start_matches("not downloaded: ").to_string());
            let why = zip_error.or(first).map(|w| format!(" ({w})")).unwrap_or_default();
            let text = if self.progress.cancelled() {
                "File downloads cancelled, no files were saved (the messages are saved).".to_string()
            } else {
                format!("None of the {} files could be downloaded{why}. The messages are saved.", count(list.len()))
            };
            return Downloaded { text, ok: false, zips, saved: 0, missing };
        }
        if let Some(why) = zip_error {
            let text = format!(
                "The last zip couldn't be finished ({why}), so the files in it may not open. The messages are saved."
            );
            return Downloaded { text, ok: false, zips, saved, missing };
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
        Downloaded { text, ok: true, zips, saved, missing }
    }

    async fn add_missing_list(
        &self,
        zip: &mut AsyncZipWriter<'_>,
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
        zip.add(&unique_zip_name(MISSING_LIST, names), self.look.clock.now_ms(), text.into_bytes()).await.is_ok()
    }
}
