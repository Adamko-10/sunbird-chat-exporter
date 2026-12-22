// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! The right-click menus. A row's label is fixed in Sunbird, but rows can hide: for each kind of menu there are
//! three, and one of them shows.

use crate::remembered::{last_export, Place};
use chat_exporter_core::marks::Marks;
use chat_exporter_core::time::{short_when, Clock, Locale};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// "Export chat": never exported before
    Export,
    /// "Export chat >": everything, or what's new since then
    ExportOrNew { since: String },
    /// "Cancel export": it's running right here
    Cancel,
}

pub const EVERYTHING: &str = "Everything";

/// Which row the menu on this place shows
pub fn row_for(place: &Place, running: Option<&Place>, marks: &Marks, clock: &dyn Clock, locale: Locale) -> Row {
    if running == Some(place) {
        return Row::Cancel;
    }
    match last_export(marks, place) {
        Some(last) => Row::ExportOrNew { since: short_when(clock, last.at, locale) },
        None => Row::Export,
    }
}

/// The submenu of `ExportOrNew`
pub fn new_since(since: &str) -> String {
    format!("New since {since}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chat_exporter_core::marks::ExportMark;

    struct Utc;
    impl Clock for Utc {
        fn now_ms(&self) -> i64 {
            0
        }
        fn offset_seconds(&self, _: i64) -> i32 {
            0
        }
    }

    #[test]
    fn one_row_for_each_situation() {
        let mut marks = Marks::default();
        let at = 1_791_047_820_000; // 2026-10-03T17:17Z
        let mark = ExportMark { up_to_id: "9".into(), at, ..ExportMark::default() };
        marks.0.insert("5|everyone".into(), mark.clone());
        marks.0.insert("guild:1|links|everyone".into(), mark);
        let row = |place: &Place, running: Option<&Place>| row_for(place, running, &marks, &Utc, Locale::EnGb);
        let (chat, server) = (Place::Chat("5".into()), Place::Server("1".into()));
        assert_eq!(row(&chat, None), Row::ExportOrNew { since: "3 Oct, 17:17".into() });
        assert_eq!(row(&chat, Some(&server)), Row::ExportOrNew { since: "3 Oct, 17:17".into() });
        assert_eq!(row(&chat, Some(&chat)), Row::Cancel);
        // only its links were exported, so there's no "new since" for its messages
        assert_eq!(row(&server, None), Row::Export);
    }
}
