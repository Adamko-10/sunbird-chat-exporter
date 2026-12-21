// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! A small .zip writer. Files go straight to the storage in chunks, so big chats don't need much memory, and
//! are stored as they are (pictures and videos are already compressed). It only uses the classic zip format every
//! unzip tool understands, so it starts a new part long before that format's limits of 4 GB and 65,535 files.

use crate::storage::{OutFile, Storage};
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

const LOCAL_MAGIC: u32 = 0x0403_4b50;
const CENTRAL_MAGIC: u32 = 0x0201_4b50;
const END_MAGIC: u32 = 0x0605_4b50;
/// needed to extract: zip 1.0 (stored files)
const VERSION_NEEDED: u16 = 10;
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
}

struct Part {
    name: String,
    file: Box<dyn OutFile>,
    offset: u64,
    entries: Vec<Entry>,
    /// how long the list at the end will be
    central_size: u64,
}

pub struct ZipWriter<'a> {
    storage: &'a dyn Storage,
    clock: &'a dyn Clock,
    /// 1 -> the name of the first zip, 2 -> of the next part, ...
    name_for_part: Box<dyn Fn(usize) -> String + 'a>,
    limits: ZipLimits,
    part: Option<Part>,
    done: Vec<String>,
    finished: bool,
}

impl<'a> ZipWriter<'a> {
    pub fn new(
        storage: &'a dyn Storage,
        clock: &'a dyn Clock,
        limits: ZipLimits,
        name_for_part: impl Fn(usize) -> String + 'a,
    ) -> Self {
        let name_for_part = Box::new(name_for_part);
        Self { storage, clock, name_for_part, limits, part: None, done: Vec::new(), finished: false }
    }

    /// Is there room for one more file of about this size in the part that's open?
    fn fits(&self, part: &Part, name_len: u64, expected_size: u64) -> bool {
        let would_be =
            part.offset + LOCAL_HEADER + name_len + expected_size + part.central_size + CENTRAL_HEADER + name_len;
        part.entries.is_empty() // a part takes at least one file, however big
            || (would_be <= self.limits.part_bytes && part.entries.len() < self.limits.part_entries)
    }

    /// Starts a file in the zip. expected_size only decides when a new part begins.
    pub fn begin_entry(&mut self, name: &str, at: i64, expected_size: u64) -> Result<EntryWriter<'_>, ZipError> {
        if self.finished {
            return Err(ZipError::Finished);
        }
        let name_len = u16::try_from(name.len()).ok().filter(|n| *n > 0).ok_or(ZipError::BadName)?;
        if self.part.as_ref().is_some_and(|p| !self.fits(p, name_len.into(), expected_size)) {
            self.close_part()?;
        }
        let part = match &mut self.part {
            Some(part) => part,
            none => {
                let made = self.storage.create(&(self.name_for_part)(self.done.len() + 1))?;
                none.insert(Part {
                    name: made.name,
                    file: made.file,
                    offset: 0,
                    entries: Vec::new(),
                    central_size: END_RECORD,
                })
            }
        };

        let (time, date) = dos_date_time(self.clock, at);
        let header_at = part.offset;
        let mut head = Vec::with_capacity(LOCAL_HEADER as usize + name.len());
        head.extend(LOCAL_MAGIC.to_le_bytes());
        for field in [VERSION_NEEDED, 0, 0, time, date] {
            head.extend(field.to_le_bytes()); // the zeros: no flags, no compression
        }
        head.extend([0; 12]); // checksum and sizes, filled in by commit()
        head.extend(name_len.to_le_bytes());
        head.extend(0u16.to_le_bytes());
        head.extend(name.as_bytes());

        // from here on, dropping the entry takes everything back out
        let mut entry = EntryWriter { part, header_at, name: name.into(), crc: 0, size: 0, time, date, open: true };
        entry.append(&head)?;
        Ok(entry)
    }

    /// Adds a small file from memory (the list of files that failed, for example)
    pub fn add_bytes(&mut self, name: &str, at: i64, data: &[u8]) -> Result<(), ZipError> {
        let mut entry = self.begin_entry(name, at, data.len() as u64)?;
        entry.write(data)?;
        entry.commit()
    }

    /// Writes the list of files at the end of the open part
    fn close_part(&mut self) -> Result<(), ZipError> {
        let Some(mut part) = self.part.take() else { return Ok(()) };
        if part.entries.is_empty() {
            drop(part.file);
            self.storage.remove(&part.name);
            return Ok(());
        }
        let mut list = Vec::with_capacity(part.central_size as usize);
        for e in &part.entries {
            list.extend(CENTRAL_MAGIC.to_le_bytes());
            for field in [VERSION_MADE, VERSION_NEEDED, 0, 0, e.time, e.date] {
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
        part.file.append(&list)?;
        part.file.finish()?;
        self.done.push(part.name);
        Ok(())
    }

    /// Closes the zip. Gives the names of the parts that have files in them; an empty zip is removed.
    pub fn finish(&mut self) -> Result<Vec<String>, ZipError> {
        self.finished = true;
        self.close_part()?;
        Ok(self.done.clone())
    }
}

/// One file on its way into the zip. Dropped without commit(), it's as if it was never started.
pub struct EntryWriter<'z> {
    part: &'z mut Part,
    header_at: u64,
    name: Vec<u8>,
    crc: u32,
    size: u64,
    time: u16,
    date: u16,
    open: bool,
}

impl EntryWriter<'_> {
    fn append(&mut self, data: &[u8]) -> Result<(), ZipError> {
        self.part.file.append(data)?;
        self.part.offset += data.len() as u64;
        Ok(())
    }

    pub fn write(&mut self, chunk: &[u8]) -> Result<(), ZipError> {
        let len = chunk.len() as u64;
        if self.size + len > U32_MAX || self.part.offset + len > U32_MAX - RESERVE {
            return Err(ZipError::TooBig);
        }
        self.append(chunk)?;
        self.crc = crc32(self.crc, chunk);
        self.size += len;
        Ok(())
    }

    /// Finishes this file: fills in its size and checksum
    pub fn commit(mut self) -> Result<(), ZipError> {
        let size = u32::try_from(self.size).map_err(|_| ZipError::TooBig)?;
        let offset = u32::try_from(self.header_at).map_err(|_| ZipError::TooBig)?;
        let mut sizes = Vec::with_capacity(12);
        for field in [self.crc, size, size] {
            sizes.extend(field.to_le_bytes());
        }
        self.part.file.patch(self.header_at + CRC_AT, &sizes)?;
        let name = std::mem::take(&mut self.name);
        self.part.central_size += CENTRAL_HEADER + name.len() as u64;
        let (crc, time, date) = (self.crc, self.time, self.date);
        self.part.entries.push(Entry { name, crc, size, offset, time, date });
        self.open = false;
        Ok(())
    }

    /// Throws this file away (a failed download)
    pub fn discard(self) {}
}

impl Drop for EntryWriter<'_> {
    fn drop(&mut self) {
        // a truncate that fails leaves unused bytes in the zip, which no unzip tool minds,
        // as long as the next file knows where it really starts
        if self.open && self.part.file.truncate(self.header_at).is_ok() {
            self.part.offset = self.header_at;
        }
    }
}
