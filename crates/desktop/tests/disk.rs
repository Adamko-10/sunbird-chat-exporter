// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! The same export onto a real disk and into memory must give the same bytes.

use chat_exporter_core::export::{ExportOptions, Exporter, Settings};
use chat_exporter_core::marks::Marks;
use chat_exporter_core::memory::MemorySource;
use chat_exporter_core::source::Quiet;
use chat_exporter_core::storage::{MemoryStorage, Storage};
use chat_exporter_core::time::{from_local, local, Clock};
use chat_exporter_desktop::{Folder, SystemClock};
use std::path::PathBuf;

/// The real time zone, with a "now" that stands still so both exports get the same name
struct Still(i64);

impl Clock for Still {
    fn now_ms(&self) -> i64 {
        self.0
    }
    fn offset_seconds(&self, utc_ms: i64) -> i32 {
        SystemClock.offset_seconds(utc_ms)
    }
}

/// An empty folder inside target/, removed again when the test is over
struct TempFolder(PathBuf);

impl TempFolder {
    fn new(name: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn disk_and_memory_get_the_same_files() {
    let world = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/world.json")).unwrap();
    let world: serde_json::Value = serde_json::from_slice(&world).unwrap();
    let source = MemorySource::from_json(&world).unwrap();
    let guild = world["guild"]["id"].as_str().unwrap();
    let settings = Settings::default();
    let clock = Still(SystemClock.now_ms());
    let run = |storage: &dyn Storage| {
        let exporter = Exporter { source: &source, progress: &Quiet, storage, clock: &clock, settings: &settings };
        exporter.server(guild, &ExportOptions::default(), &mut Marks::default())
    };

    let temp = TempFolder::new("same-files");
    let folder = Folder::new(&temp.0, "Downloads");
    let memory = MemoryStorage::default();
    let on_disk = run(&folder);
    run(&memory);
    assert!(on_disk.ok, "{}", on_disk.text);
    assert_eq!(memory.files().len(), 2);
    for (name, data) in memory.files() {
        assert_eq!(std::fs::read(folder.path_of(&name)).unwrap(), data, "{name}");
    }

    // once more: nothing is overwritten
    let again = run(&folder);
    assert_ne!(again.saved, on_disk.saved);
    assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 4);
}

#[test]
fn nothing_is_written_outside_the_folder() {
    let temp = TempFolder::new("outside");
    let folder = Folder::new(&temp.0, "x");
    for name in ["../a.txt", "a/b.txt", "..", ""] {
        assert!(folder.create(name).is_err(), "{name:?}");
    }
}

#[test]
fn the_system_clock_knows_its_time_zone() {
    let now = SystemClock.now_ms();
    assert!(now > 1_790_000_000_000, "this was written in 2026");
    assert!(SystemClock.offset_seconds(now).abs() <= 14 * 3600);
    // there and back again, twice a year included (whole hours, so none falls into the hour that happens twice)
    for day in 0..365 {
        let noon = local(&SystemClock, now + day * 86_400_000);
        let noon = chat_exporter_core::time::Local { hour: 12, ..noon };
        let at = from_local(&SystemClock, noon).unwrap();
        assert_eq!(local(&SystemClock, at), noon);
    }
}
