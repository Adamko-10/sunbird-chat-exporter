// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What the exporter needs from a real computer: its clock and time zone, and a folder to save into.
//! Kept apart from the core, which has to work in WebAssembly, where there is neither.

use chat_exporter_core::names::numbered;
use chat_exporter_core::storage::{Created, OutFile, Storage};
use chat_exporter_core::time::Clock;
use chrono::{Local, Offset, TimeZone, Utc};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

/// gives up looking for a free name after this many
const MAX_COPIES: u32 = 1000;

/// The computer's own time and time zone
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        Utc::now().timestamp_millis()
    }

    fn offset_seconds(&self, utc_ms: i64) -> i32 {
        // a moment chrono can't show (far outside any real date) counts as UTC
        Local.timestamp_millis_opt(utc_ms).single().map_or(0, |t| t.offset().fix().local_minus_utc())
    }
}

/// Saves into one folder, such as Downloads
pub struct Folder {
    path: PathBuf,
    label: String,
}

impl Folder {
    /// label: what messages call it, e.g. "Downloads"
    pub fn new(path: impl Into<PathBuf>, label: impl Into<String>) -> Self {
        Self { path: path.into(), label: label.into() }
    }

    pub fn path_of(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    /// Only plain names: nothing may be written outside the folder
    fn checked(&self, name: &str) -> io::Result<PathBuf> {
        let plain = Path::new(name).file_name().is_some_and(|f| f == name);
        if plain {
            Ok(self.path_of(name))
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidInput, "not a plain file name"))
        }
    }
}

struct DiskFile(File);

impl OutFile for DiskFile {
    fn append(&mut self, data: &[u8]) -> io::Result<()> {
        self.0.write_all(data)
    }

    fn patch(&mut self, at: u64, data: &[u8]) -> io::Result<()> {
        self.0.seek(SeekFrom::Start(at))?;
        let written = self.0.write_all(data);
        // always back to the end, or the next append would overwrite something
        self.0.seek(SeekFrom::End(0))?;
        written
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.set_len(len)?;
        self.0.seek(SeekFrom::End(0)).map(|_| ())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Storage for Folder {
    fn create(&self, name: &str) -> io::Result<Created> {
        fs::create_dir_all(&self.path)?;
        for n in 0..MAX_COPIES {
            let name = if n == 0 { name.to_string() } else { numbered(name, n) };
            // create_new: never overwrite, even when another program makes the same file right now
            match OpenOptions::new().write(true).create_new(true).open(self.checked(&name)?) {
                Ok(file) => return Ok(Created { name, file: Box::new(DiskFile(file)) }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(io::ErrorKind::AlreadyExists, "too many files with this name"))
    }

    fn remove(&self, name: &str) {
        if let Ok(path) = self.checked(name) {
            // an empty leftover is harmless, so a failure here is nothing to report
            let _ = fs::remove_file(path);
        }
    }

    fn shown_as(&self, name: &str) -> String {
        format!("{}{MAIN_SEPARATOR}{name}", self.label)
    }
}
