// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Where finished exports go. The core never touches a disk itself: a desktop writes files, a WebAssembly
//! host can hand the bytes over in its own way, and [`MemoryStorage`] keeps everything in memory.

use crate::names::numbered;
use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;

/// A file being written
pub trait OutFile {
    /// adds to the end
    fn append(&mut self, data: &[u8]) -> io::Result<()>;
    /// overwrites a few bytes that were already written (a zip fills in sizes afterwards)
    fn patch(&mut self, at: u64, data: &[u8]) -> io::Result<()>;
    /// cuts the file off (a failed download is taken out of the zip again)
    fn truncate(&mut self, len: u64) -> io::Result<()>;
    /// everything is written; errors show up here at the latest
    fn finish(&mut self) -> io::Result<()>;
}

pub struct Created {
    /// the name it really got
    pub name: String,
    pub file: Box<dyn OutFile>,
}

pub trait Storage {
    /// Starts a new file. Never overwrites: a name that's taken becomes "name (1).txt" and so on.
    fn create(&self, name: &str) -> io::Result<Created>;
    /// Throws away a file that turned out empty
    fn remove(&self, name: &str);
    /// Bytes left on the drive, when that can be told
    fn free_space(&self) -> Option<u64> {
        None
    }
    /// How messages call the file, e.g. "Downloads\x.txt"
    fn shown_as(&self, name: &str) -> String {
        name.to_string()
    }
}

/// Lets anything that writes to a [`Write`] fill an [`OutFile`]
pub struct Appender<'a>(pub &'a mut dyn OutFile);

impl Write for Appender<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.append(data)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Bytes = Rc<RefCell<Vec<u8>>>;

/// Keeps the files in memory, for tests and for hosts without a disk
#[derive(Default)]
pub struct MemoryStorage {
    label: String,
    files: RefCell<Vec<(String, Bytes)>>,
}

struct MemoryFile(Bytes);

impl MemoryStorage {
    /// label: what messages call the place, e.g. "Downloads" (without one they just show the file's name)
    pub fn labelled(label: &str) -> Self {
        Self { label: label.to_string(), ..Self::default() }
    }

    /// name and content of every file so far, in the order they were made
    pub fn files(&self) -> Vec<(String, Vec<u8>)> {
        self.files.borrow().iter().map(|(name, data)| (name.clone(), data.borrow().clone())).collect()
    }

    fn has(&self, name: &str) -> bool {
        self.files.borrow().iter().any(|(n, _)| n == name)
    }
}

impl Storage for MemoryStorage {
    fn create(&self, name: &str) -> io::Result<Created> {
        let free = (1..).map(|n| numbered(name, n));
        let name = std::iter::once(name.to_string()).chain(free).find(|n| !self.has(n)).unwrap_or_default();
        let data = Bytes::default();
        self.files.borrow_mut().push((name.clone(), Rc::clone(&data)));
        Ok(Created { name, file: Box::new(MemoryFile(data)) })
    }

    fn remove(&self, name: &str) {
        self.files.borrow_mut().retain(|(n, _)| n != name);
    }

    fn shown_as(&self, name: &str) -> String {
        if self.label.is_empty() {
            name.to_string()
        } else {
            format!("{}\\{name}", self.label)
        }
    }
}

impl OutFile for MemoryFile {
    fn append(&mut self, data: &[u8]) -> io::Result<()> {
        self.0.borrow_mut().extend_from_slice(data);
        Ok(())
    }

    fn patch(&mut self, at: u64, data: &[u8]) -> io::Result<()> {
        let at = usize::try_from(at).map_err(io::Error::other)?;
        match self.0.borrow_mut().get_mut(at..at + data.len()) {
            Some(place) => {
                place.copy_from_slice(data);
                Ok(())
            }
            None => Err(io::Error::other("nothing was written there yet")),
        }
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.borrow_mut().truncate(usize::try_from(len).map_err(io::Error::other)?);
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        Ok(())
    }
}
