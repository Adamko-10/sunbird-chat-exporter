// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! A small .zip writer. Files go straight to the storage in chunks, so big chats don't need much memory, and
//! are stored as they are (pictures and videos are already compressed). It only uses the classic zip format every
//! unzip tool understands, so it starts a new part long before that format's limits of 4 GB and 65,535 files.
//!
//! Some storages can only add to a file. There the zip is written strictly front to back: a file whose size isn't known
//! yet gets it written behind its data, and one that broke off stays as a gap that the list at the end doesn't mention.

use crate::engine::{breathe, now, AsyncOutFile, AsyncSource, AsyncStorage, Waiting};
use crate::storage::Storage;
use crate::time::{local, Clock};
use std::fmt;
use std::io;

const LOCAL_HEADER: u64 = 30;
const CENTRAL_HEADER: u64 = 46;
const END_RECORD: u64 = 22;
/// where a local header keeps the checksum and both sizes
const CRC_AT: u64 = 14;
/// keep this much of the 4 GB address space free for the list of files at the end
const RESERVE: u64 = 64 * 1024 * 1024;
const U32_MAX: u64 = u32::MAX as u64;
/// the checksum of a big piece is worked out in steps of this size, so others get their turn
const CRC_STEP: usize = 512 * 1024;

const LOCAL_MAGIC: u32 = 0x0403_4b50;
const CENTRAL_MAGIC: u32 = 0x0201_4b50;
const END_MAGIC: u32 = 0x0605_4b50;
/// stands before the sizes of a file that has them behind its data
const SIZES_MAGIC: u32 = 0x0807_4b50;
/// needed to extract: zip 1.0 (stored files), or 2.0 when the sizes come behind the data
const VERSION_NEEDED: u16 = 10;
const VERSION_SIZES_FOLLOW: u16 = 20;
const FLAG_SIZES_FOLLOW: u16 = 8;
/// made by: zip 2.0, MS-DOS
const VERSION_MADE: u16 = 20;

const CRC_TABLE: [u32; 256] = crc_table();

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

/// Standard zip CRC-32. Start with 0 and feed chunks in order.
pub fn crc32(crc: u32, data: &[u8]) -> u32 {
    !data.iter().fold(!crc, |c, b| CRC_TABLE[((c ^ u32::from(*b)) & 0xFF) as usize] ^ (c >> 8))
}

#[derive(Clone, Copy, Debug)]
pub struct ZipLimits {
    /// start a new part when a zip would grow past this
    pub part_bytes: u64,
    /// start a new part at this many files
    pub part_entries: usize,
}

/// 2 GB per part, far below the format's limit of 4 GB
pub const DEFAULT_LIMITS: ZipLimits = ZipLimits { part_bytes: 2_000_000_000, part_entries: 65_000 };

#[derive(Debug)]
pub enum ZipError {
    TooBig,
    BadName,
    Finished,
    Io(io::Error),
}

impl fmt::Display for ZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooBig => f.write_str("too big to fit in a zip file (over 4 GB)"),
            Self::BadName => f.write_str("bad file name"),
            Self::Finished => f.write_str("zip already finished"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ZipError {}

impl From<io::Error> for ZipError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The time in the zip, which Explorer shows as "Date modified": local time in 2-second steps, 1980 to 2107
fn dos_date_time(clock: &dyn Clock, at: i64) -> (u16, u16) {
    let l = local(clock, at);
    let (year, month, day, hour, minute, second) = match l.year {
        ..1980 => (1980, 1, 1, 0, 0, 0),
        2108.. => (2107, 12, 31, 23, 59, 58),
        _ => (l.year, l.month, l.day, l.hour, l.minute, l.second),
    };
    let time = hour << 11 | minute << 5 | second >> 1;
    let date = (year - 1980) << 9 | month << 5 | day;
    (time as u16, date as u16)
}

struct Entry {
    name: Vec<u8>,
    crc: u32,
    size: u32,
    offset: u32,
    time: u16,
    date: u16,
    sizes_follow: bool,
}

/// The file being written right now
struct Open {
    header_at: u64,
    name: String,
    crc: u32,
    size: u64,
    time: u16,
    date: u16,
    sizes_follow: bool,
}

impl Open {
    fn header(&self) -> Vec<u8> {
        let (version, flags) =
            if self.sizes_follow { (VERSION_SIZES_FOLLOW, FLAG_SIZES_FOLLOW) } else { (VERSION_NEEDED, 0) };
        let mut head = Vec::with_capacity(LOCAL_HEADER as usize + self.name.len());
        head.extend(LOCAL_MAGIC.to_le_bytes());
        for field in [version, flags, 0, self.time, self.date] {
            head.extend(field.to_le_bytes()); // the zero: no compression
        }
        head.extend(self.sizes());
        head.extend((self.name.len() as u16).to_le_bytes());
        head.extend([0; 2]); // no extra field
        head.extend(self.name.as_bytes());
        head
    }

    /// checksum, size in the zip, real size (never more than 4 GB, `write` sees to that)
    fn sizes(&self) -> [u8; 12] {
        let mut sizes = [0; 12];
        for (place, field) in sizes.chunks_mut(4).zip([self.crc, self.size as u32, self.size as u32]) {
            place.copy_from_slice(&field.to_le_bytes());
        }
        sizes
    }
}

struct Part {
    name: String,
    file: Box<dyn AsyncOutFile>,
    offset: u64,
    entries: Vec<Entry>,
    /// how long the list at the end will be
    central_size: u64,
    /// a write failed half-way in a storage that can't take it back: nobody knows where the next file would start
    broken: bool,
}

/// Writes a zip, or several when it gets too big. One file at a time: `begin`, `write`, then `commit` or `discard`.
pub struct AsyncZipWriter<'a> {
    storage: Box<dyn AsyncStorage + 'a>,
    clock: &'a dyn Clock,
    /// whose turn-taking to follow during long sums
    source: Option<&'a dyn AsyncSource>,
    /// 1 -> the name of the first zip, 2 -> of the next part, ...
    name_for_part: Box<dyn Fn(usize) -> String + 'a>,
    limits: ZipLimits,
    part: Option<Part>,
    open: Option<Open>,
    done: Vec<String>,
    finished: bool,
}

impl<'a> AsyncZipWriter<'a> {
    pub fn new(
        storage: impl AsyncStorage + 'a,
        clock: &'a dyn Clock,
        source: Option<&'a dyn AsyncSource>,
        limits: ZipLimits,
        name_for_part: impl Fn(usize) -> String + 'a,
    ) -> Self {
        Self {
            storage: Box::new(storage),
            clock,
            source,
            name_for_part: Box::new(name_for_part),
            limits,
            part: None,
            open: None,
            done: Vec::new(),
            finished: false,
        }
    }

    /// Is there room for one more file of about this size in the part that's open?
    fn fits(&self, part: &Part, name_len: u64, expected_size: u64) -> bool {
        let would_be =
            part.offset + LOCAL_HEADER + name_len + expected_size + part.central_size + CENTRAL_HEADER + name_len;
        part.entries.is_empty() // a part takes at least one file, however big
            || (would_be <= self.limits.part_bytes && part.entries.len() < self.limits.part_entries)
    }

    /// The part that's open, or the next one
    async fn room_for(&mut self, name: &str, at: i64, expected_size: u64) -> Result<Open, ZipError> {
        if self.finished {
            return Err(ZipError::Finished);
        }
        let name_len = u16::try_from(name.len()).ok().filter(|n| *n > 0).ok_or(ZipError::BadName)?;
        if self.part.as_ref().is_some_and(|p| !self.fits(p, name_len.into(), expected_size)) {
            self.close_part().await?;
        }
        let header_at = match &self.part {
            Some(part) if part.broken => return Err(broken()),
            Some(part) => part.offset,
            None => {
                let made = self.storage.create(&(self.name_for_part)(self.done.len() + 1)).await?;
                self.part = Some(Part {
                    name: made.name,
                    file: made.file,
                    offset: 0,
                    entries: Vec::new(),
                    central_size: END_RECORD,
                    broken: false,
                });
                0
            }
        };
        let (time, date) = dos_date_time(self.clock, at);
        Ok(Open { header_at, name: name.into(), crc: 0, size: 0, time, date, sizes_follow: false })
    }

    async fn append(&mut self, data: Vec<u8>) -> Result<(), ZipError> {
        let part = self.part.as_mut().ok_or(ZipError::Finished)?;
        let len = data.len() as u64;
        match part.file.append(data).await {
            Ok(()) => part.offset += len,
            Err(e) => {
                part.broken = self.storage.append_only();
                return Err(e.into());
            }
        }
        Ok(())
    }

    async fn sum(&self, mut crc: u32, data: &[u8]) -> u32 {
        for step in data.chunks(CRC_STEP) {
            crc = crc32(crc, step);
            if let Some(source) = self.source {
                breathe(source).await;
            }
        }
        crc
    }

    /// Starts a file in the zip. expected_size only decides when a new part begins.
    pub async fn begin(&mut self, name: &str, at: i64, expected_size: u64) -> Result<(), ZipError> {
        let mut open = self.room_for(name, at, expected_size).await?;
        open.sizes_follow = self.storage.append_only();
        let head = open.header();
        // from here on, discard() takes everything back out
        self.open = Some(open);
        self.append(head).await
    }

    pub async fn write(&mut self, chunk: Vec<u8>) -> Result<(), ZipError> {
        let len = chunk.len() as u64;
        let (Some(open), Some(part)) = (&self.open, &self.part) else { return Err(ZipError::Finished) };
        if open.size + len > U32_MAX || part.offset + len > U32_MAX - RESERVE {
            return Err(ZipError::TooBig);
        }
        let crc = self.sum(open.crc, &chunk).await;
        self.append(chunk).await?;
        if let Some(open) = &mut self.open {
            open.crc = crc;
            open.size += len;
        }
        Ok(())
    }

    /// Finishes this file: fills in its size and checksum
    pub async fn commit(&mut self) -> Result<(), ZipError> {
        let Some(open) = &self.open else { return Err(ZipError::Finished) };
        let sizes = open.sizes();
        if open.sizes_follow {
            self.append([&SIZES_MAGIC.to_le_bytes()[..], &sizes].concat()).await?;
        } else if let Some(part) = &mut self.part {
            part.file.patch(open.header_at + CRC_AT, &sizes).await?;
        }
        self.list_open()
    }

    /// Adds a file that's complete in memory
    pub async fn add(&mut self, name: &str, at: i64, data: Vec<u8>) -> Result<(), ZipError> {
        if !self.storage.append_only() {
            self.begin(name, at, data.len() as u64).await?;
            let written = match self.write(data).await {
                Ok(()) => self.commit().await,
                failed => failed,
            };
            if written.is_err() {
                self.discard().await;
            }
            return written;
        }
        let mut open = self.room_for(name, at, data.len() as u64).await?;
        if data.len() as u64 + open.header_at > U32_MAX - RESERVE {
            return Err(ZipError::TooBig);
        }
        open.crc = self.sum(0, &data).await;
        open.size = data.len() as u64;
        let mut whole = open.header();
        whole.extend(data);
        self.append(whole).await?;
        self.open = Some(open);
        self.list_open()
    }

    /// Puts the open file, now complete, on the list for the end
    fn list_open(&mut self) -> Result<(), ZipError> {
        let (Some(open), Some(part)) = (self.open.take(), &mut self.part) else { return Err(ZipError::Finished) };
        let offset = u32::try_from(open.header_at).map_err(|_| ZipError::TooBig)?;
        part.central_size += CENTRAL_HEADER + open.name.len() as u64;
        part.entries.push(Entry {
            name: open.name.into_bytes(),
            crc: open.crc,
            size: open.size as u32,
            offset,
            time: open.time,
            date: open.date,
            sizes_follow: open.sizes_follow,
        });
        Ok(())
    }

    /// Throws the open file away (a failed download)
    pub async fn discard(&mut self) {
        let (Some(open), Some(part)) = (self.open.take(), &mut self.part) else { return };
        if self.storage.append_only() {
            return; // its bytes stay as a gap
        }
        // a truncate that fails leaves unused bytes in the zip, which no unzip tool minds,
        // as long as the next file knows where it really starts
        if part.file.truncate(open.header_at).await.is_ok() {
            part.offset = open.header_at;
        }
    }

    /// Was a zip started that can't be removed again? Then it should at least say what's missing.
    pub fn must_stay(&self) -> bool {
        self.storage.append_only() && self.part.as_ref().is_some_and(|p| !p.broken)
    }

    /// Writes the list of files at the end of the open part
    async fn close_part(&mut self) -> Result<(), ZipError> {
        let Some(mut part) = self.part.take() else { return Ok(()) };
        if part.broken {
            return Err(broken());
        }
        if part.entries.is_empty() {
            drop(part.file);
            self.storage.remove(&part.name).await;
            return Ok(());
        }
        let mut list = Vec::with_capacity(part.central_size as usize);
        for e in &part.entries {
            let (version, flags) =
                if e.sizes_follow { (VERSION_SIZES_FOLLOW, FLAG_SIZES_FOLLOW) } else { (VERSION_NEEDED, 0) };
            list.extend(CENTRAL_MAGIC.to_le_bytes());
            for field in [VERSION_MADE, version, flags, 0, e.time, e.date] {
                list.extend(field.to_le_bytes());
            }
            for field in [e.crc, e.size, e.size] {
                list.extend(field.to_le_bytes());
            }
            list.extend((e.name.len() as u16).to_le_bytes());
            list.extend([0; 12]); // no extra field, comment, disk number or attributes
            list.extend(e.offset.to_le_bytes());
            list.extend(&e.name);
        }
        let list_size = list.len() as u32;
        let entries = part.entries.len() as u16;
        list.extend(END_MAGIC.to_le_bytes());
        list.extend([0; 4]); // disk numbers
        list.extend(entries.to_le_bytes());
        list.extend(entries.to_le_bytes());
        list.extend(list_size.to_le_bytes());
        list.extend((part.offset as u32).to_le_bytes());
        list.extend([0; 2]); // no comment
        part.file.append(list).await?;
        part.file.finish().await?;
        self.done.push(part.name);
        Ok(())
    }

    /// Closes the zip. Gives the names of the parts that have files in them; an empty zip is removed.
    pub async fn finish(&mut self) -> Result<Vec<String>, ZipError> {
        self.finished = true;
        self.close_part().await?;
        Ok(self.done.clone())
    }

    /// The parts that are complete so far
    pub fn done(&self) -> &[String] {
        &self.done
    }
}

fn broken() -> ZipError {
    ZipError::Io(io::Error::other("the zip couldn't be written to the end, maybe the drive is full"))
}

// ---------- the same for storages whose calls wait on the spot ----------
/// [`AsyncZipWriter`] over a plain [`Storage`]
pub struct ZipWriter<'a>(AsyncZipWriter<'a>);

impl<'a> ZipWriter<'a> {
    pub fn new(
        storage: &'a dyn Storage,
        clock: &'a dyn Clock,
        limits: ZipLimits,
        name_for_part: impl Fn(usize) -> String + 'a,
    ) -> Self {
        Self(AsyncZipWriter::new(Waiting(storage), clock, None, limits, name_for_part))
    }

    /// Starts a file in the zip. expected_size only decides when a new part begins.
    pub fn begin_entry(
        &mut self,
        name: &str,
        at: i64,
        expected_size: u64,
    ) -> Result<EntryWriter<'_, 'a>, ZipError> {
        let begun = now(self.0.begin(name, at, expected_size));
        let entry = EntryWriter(&mut self.0);
        begun.map(|()| entry)
    }

    /// Closes the zip. Gives the names of the parts that have files in them; an empty zip is removed.
    pub fn finish(&mut self) -> Result<Vec<String>, ZipError> {
        now(self.0.finish())
    }
}

/// One file on its way into the zip. Dropped without commit(), it's as if it was never started.
pub struct EntryWriter<'z, 'a>(&'z mut AsyncZipWriter<'a>);

impl EntryWriter<'_, '_> {
    pub fn write(&mut self, chunk: &[u8]) -> Result<(), ZipError> {
        now(self.0.write(chunk.to_vec()))
    }

    /// Finishes this file: fills in its size and checksum
    pub fn commit(self) -> Result<(), ZipError> {
        now(self.0.commit())
    }

    /// Throws this file away (a failed download)
    pub fn discard(self) {}
}

impl Drop for EntryWriter<'_, '_> {
    fn drop(&mut self) {
        now(self.0.discard()); // nothing is open anymore after commit()
    }
}
