// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What the tests share: the fixtures the original TypeScript wrote, and a clock that stands still in Berlin.
#![allow(dead_code)] // each test file uses its own part of this

pub mod late;

use chat_exporter_core::memory::MemorySource;
use chat_exporter_core::time::Clock;
use serde_json::Value;
use std::path::PathBuf;

/// "now" in the fixtures: 2026-12-01T12:34:56.789Z
pub const NOW: i64 = 1_796_128_496_789;
const DAY_MS: i64 = 86_400_000;
/// before April 1893 Berlin had its own time, 53 minutes and 28 seconds ahead
const ZONES_BEGIN: i64 = -2_422_054_408_000;
const OLD_BERLIN_SECONDS: i32 = 3208;

/// Berlin's time: one hour ahead, two in summer, which lasts from the last Sunday in March to the last one in
/// October, each time at 01:00 UTC. The fixtures were made with TZ=Europe/Berlin.
pub struct Berlin(pub i64);

impl Clock for Berlin {
    fn now_ms(&self) -> i64 {
        self.0
    }

    fn offset_seconds(&self, utc_ms: i64) -> i32 {
        if utc_ms < ZONES_BEGIN {
            return OLD_BERLIN_SECONDS;
        }
        // the year only has to be right away from New Year, when it's winter on both sides
        let year = 1970 + (utc_ms as f64 / (365.2425 * DAY_MS as f64)).floor() as i64;
        let summer = last_sunday(year, 3) <= utc_ms && utc_ms < last_sunday(year, 10);
        if summer && year >= 1996 {
            7200
        } else {
            3600
        }
    }
}

/// 01:00 UTC on the last Sunday of March or October (both have 31 days)
fn last_sunday(year: i64, month: i64) -> i64 {
    // days since 1970; the leap day of the year itself is already over on the 1st of March
    let leap_days = (year - 1968).div_euclid(4) - (year - 1900).div_euclid(100) + (year - 1600).div_euclid(400);
    let march_first = (year - 1970) * 365 + leap_days + 59;
    let last_day = march_first + if month == 3 { 30 } else { 244 };
    let weekday = (last_day + 4).rem_euclid(7);
    (last_day - weekday) * DAY_MS + 3_600_000
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name)
}

pub fn fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture_path(name)).unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

pub fn fixture(name: &str) -> Value {
    serde_json::from_slice(&fixture_bytes(name)).unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

pub fn list(v: &Value) -> &Vec<Value> {
    v.as_array().expect("a list in the fixture")
}

pub fn text(v: &Value) -> &str {
    v.as_str().expect("a text in the fixture")
}

pub fn world() -> (Value, MemorySource) {
    let world = fixture("world.json");
    let source = MemorySource::from_json(&world).expect("a readable world.json");
    (world, source)
}

/// Collects differences, so one run shows all of them instead of the first
#[derive(Default)]
pub struct Diffs {
    checked: usize,
    found: Vec<String>,
}

impl Diffs {
    pub fn check<T: PartialEq + std::fmt::Debug>(&mut self, what: impl std::fmt::Debug, got: T, want: T) {
        self.checked += 1;
        if got != want {
            self.found.push(format!("{what:?}\n   rust: {got:?}\n   ts:   {want:?}"));
        }
    }

    pub fn done(self, at_least: usize) {
        assert!(self.checked >= at_least, "only {} cases were compared", self.checked);
        let shown = self.found.iter().take(15).cloned().collect::<Vec<_>>().join("\n");
        assert!(self.found.is_empty(), "{} of {} cases differ:\n{shown}", self.found.len(), self.checked);
    }
}
