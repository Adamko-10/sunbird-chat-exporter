// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! Saves exports: into a new folder in Sunbird's exports folder, or where the user says. Sunbird lets a plugin make
//! new files and add to them, nothing else, so nothing on the computer can be changed or lost.

use crate::host::{Host, HostFile, HostFolder, NoFile};
use crate::progress::Shown;
use chat_exporter_core::engine::{at_once, AsyncCreated, AsyncOutFile, AsyncStorage, Later};
use chat_exporter_core::names::{fit_bytes, numbered};
use chat_exporter_core::source::Progress;
use chat_exporter_core::zip_writer::DEFAULT_LIMITS;
use std::cell::{Cell, RefCell};
use std::io;
use std::rc::Rc;

/// Sunbird refuses longer names (counted in bytes)
const MAX_NAME: usize = 240;
/// kept free in the export's own name, for the zip's: " files (part 10)"
const ZIP_WORDS: usize = 20;
/// gives up looking for a free name after this many
const MAX_COPIES: u32 = 50;
/// Sunbird tells no plugin where its exports folder is, and it isn't in Sunbird's own folder
pub const WHERE_IT_IS: &str =
    "It's in Discord's data folder, under \"sunbird\", \"exports\". The plugin's README says where that is.";

fn explain(e: NoFile) -> io::Error {
    io::Error::other(match e {
        NoFile::Exists => "there are too many files with this name already",
        NoFile::BadName => "Sunbird didn't accept the file's name",
        NoFile::Disk => "couldn't write the file, maybe the drive is full",
        NoFile::Dialog => "the Save window couldn't be shown",
        NoFile::NotHere => "files can only be saved on a computer",
    })
}

/// "x.txt", then "x (1).txt", "x (2).txt"...
fn copies(name: &str) -> impl Iterator<Item = String> + '_ {
    (0..MAX_COPIES).map(move |n| if n == 0 { name.to_string() } else { numbered(name, n) })
}

pub struct Saving<'a> {
    host: &'a dyn Host,
    shown: &'a Shown<'a>,
    /// "Ask where to save every time"
    asks: Cell<bool>,
    folder: RefCell<Option<Rc<dyn HostFolder>>>,
    /// what the Save window gave, until the export is written into it
    picked: RefCell<Option<Box<dyn HostFile>>>,
}

impl<'a> Saving<'a> {
    pub fn new(host: &'a dyn Host, shown: &'a Shown<'a>, asks: bool) -> Self {
        Self { host, shown, asks: Cell::new(asks), folder: RefCell::default(), picked: RefCell::default() }
    }

    /// The folder this export made, if it made one
    pub fn folder(&self) -> Option<Rc<dyn HostFolder>> {
        self.folder.borrow().clone()
    }

    fn in_folder(&self, name: &str) -> io::Result<Box<dyn HostFile>> {
        let made = self.folder();
        let folder = match made {
            Some(folder) => folder,
            None => {
                let new: Rc<dyn HostFolder> = self.host.new_folder().map_err(explain)?.into();
                *self.folder.borrow_mut() = Some(Rc::clone(&new));
                new
            }
        };
        let created = copies(name).map(|name| folder.create(&name)).find(|made| !matches!(made, Err(NoFile::Exists)));
        created.unwrap_or(Err(NoFile::Exists)).map_err(explain)
    }

    /// Shows Save windows until there's a new file. None when the user closed one.
    async fn in_window(&self, name: &str) -> Result<Option<Box<dyn HostFile>>, NoFile> {
        for name in copies(name) {
            match self.host.save_as(name).await {
                // the window lets people pick a file that exists, but Sunbird never replaces one
                Err(NoFile::Exists) => self.shown.say("That file exists already. Pick a new name for this export."),
                answer => return answer,
            }
        }
        Err(NoFile::Exists)
    }

    /// From now on into the exports folder, although the user wanted to be asked
    fn use_folder(&self, why: &str) {
        self.shown.note(&format!("{why}, so this went into Sunbird's exports folder."));
        self.asks.set(false);
    }

    async fn create_file(&self, name: &str) -> io::Result<Box<dyn HostFile>> {
        let is_zip = name.ends_with(".zip");
        let name = fit_bytes(name, if is_zip { MAX_NAME } else { MAX_NAME - ZIP_WORDS });
        if let Some(picked) = self.picked.take() {
            return Ok(picked);
        }
        let (files, bytes) = self.shown.files();
        if is_zip && self.asks.get() && (bytes > DEFAULT_LIMITS.part_bytes || files > DEFAULT_LIMITS.part_entries) {
            self.use_folder("The files don't fit into one zip");
        }
        if !self.asks.get() {
            return self.in_folder(&name);
        }
        self.shown.say(if is_zip { "Where should the files go?" } else { "Where should it go?" });
        match self.in_window(&name).await {
            Ok(Some(file)) => Ok(file),
            Ok(None) => Err(io::Error::other("you closed the Save window")),
            Err(NoFile::Dialog) => {
                self.use_folder("The Save window couldn't be shown");
                self.in_folder(&name)
            }
            Err(e) => Err(explain(e)),
        }
    }
}

impl AsyncStorage for Saving<'_> {
    fn create<'a>(&'a self, name: &'a str) -> Later<'a, io::Result<AsyncCreated>> {
        Box::pin(async move {
            let file = self.create_file(name).await?;
            Ok(AsyncCreated { name: file.name(), file: Box::new(OutFile(file)) })
        })
    }

    /// (can't be done, so a file that failed stays, and the user is told)
    fn remove<'a>(&'a self, name: &'a str) -> Later<'a, ()> {
        self.shown.note(&format!("\"{name}\" isn't complete. You can delete it."));
        at_once(())
    }

    fn append_only(&self) -> bool {
        true
    }

    fn asks(&self) -> bool {
        self.asks.get()
    }

    fn ask<'a>(&'a self, name: &'a str) -> Later<'a, io::Result<bool>> {
        Box::pin(async move {
            self.shown.say("Where should it go?");
            match self.in_window(&fit_bytes(name, MAX_NAME - ZIP_WORDS)).await {
                Ok(picked) => {
                    let go_on = picked.is_some();
                    self.picked.replace(picked);
                    Ok(go_on)
                }
                // asked again when it's written; that explains what's wrong
                Err(_) => Ok(true),
            }
        })
    }
}

struct OutFile(Box<dyn HostFile>);

impl AsyncOutFile for OutFile {
    fn append(&mut self, data: Vec<u8>) -> Later<'_, io::Result<()>> {
        Box::pin(async move { self.0.write(data).await.map_err(explain) })
    }
    fn patch<'a>(&'a mut self, _at: u64, _data: &'a [u8]) -> Later<'a, io::Result<()>> {
        at_once(Err(io::ErrorKind::Unsupported.into()))
    }
    fn truncate(&mut self, _len: u64) -> Later<'_, io::Result<()>> {
        at_once(Err(io::ErrorKind::Unsupported.into()))
    }
    /// Every write was waited for, and dropping the file closes it
    fn finish(&mut self) -> Later<'_, io::Result<()>> {
        at_once(Ok(()))
    }
}
