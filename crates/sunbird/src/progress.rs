// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! What the small panel above the user's name says while an export runs, and when it's over.

use crate::host::Host;
use chat_exporter_core::export::Outcome;
use chat_exporter_core::source::Progress;
use chat_exporter_core::text::{count, fmt_size, plural};
use std::cell::{Cell, RefCell};

/// The panel cuts off what's longer than about this
const LINE: usize = 32;
const MAX_LINES: usize = 3;
/// Redrawing is work for Discord, so not more often than this
const DRAW_EVERY_MS: u64 = 500;
const STOPPING: &str = "Stopping, saving what's there...";

/// What the panel shows. Every line is short enough for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    pub title: String,
    pub text: String,
    /// 0 to 1; None = no bar
    pub bar: Option<f32>,
    pub buttons: Vec<PanelButton>,
}

impl Panel {
    /// The same after a press on Cancel: it takes a moment, as a request that's under way is waited for
    pub fn stopping(self) -> Self {
        Self { text: STOPPING.into(), buttons: Vec::new(), ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelButton {
    Cancel,
    OpenFolder,
    Details,
    Close,
}

impl PanelButton {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cancel => "Cancel",
            Self::OpenFolder => "Open folder",
            Self::Details => "Details",
            Self::Close => "Close",
        }
    }
}

/// Breaks a text into short lines at its spaces. What doesn't fit ends in "...".
pub fn wrap(text: &str, max_lines: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= LINE => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    let cut = lines.len() > max_lines;
    lines.truncate(max_lines);
    let last = lines.len().saturating_sub(1);
    for (i, line) in lines.iter_mut().enumerate() {
        if line.chars().count() > LINE || (cut && i == last) {
            *line = line.chars().take(LINE - 3).collect::<String>().trim_end().to_string() + "...";
        }
    }
    lines.join("\n")
}

/// Follows an export: keeps its notes, draws the panel, and passes on a cancel
pub struct Shown<'a> {
    host: &'a dyn Host,
    draw: &'a dyn Fn(Panel),
    cancel: &'a Cell<bool>,
    /// "#general", "all channels of My Server"
    name: RefCell<String>,
    text: RefCell<String>,
    fraction: Cell<f64>,
    notes: RefCell<Vec<String>>,
    drawn_at: Cell<u64>,
    /// how many files are downloaded, and how big they are together
    files: Cell<(usize, u64)>,
}

impl<'a> Shown<'a> {
    pub fn new(host: &'a dyn Host, cancel: &'a Cell<bool>, draw: &'a dyn Fn(Panel), name: &str) -> Self {
        let shown = Self {
            host,
            draw,
            cancel,
            name: RefCell::new(name.into()),
            text: RefCell::new("Starting...".into()),
            fraction: Cell::new(0.0),
            notes: RefCell::default(),
            drawn_at: Cell::new(0),
            files: Cell::new((0, 0)),
        };
        shown.redraw();
        shown
    }

    pub fn rename(&self, name: &str) {
        *self.name.borrow_mut() = name.into();
        self.redraw();
    }

    pub fn name(&self) -> String {
        self.name.borrow().clone()
    }

    /// Something that matters more than how far it is
    pub fn say(&self, text: &str) {
        *self.text.borrow_mut() = text.into();
        self.redraw();
    }

    pub fn notes(&self) -> Vec<String> {
        self.notes.borrow().clone()
    }

    pub fn files(&self) -> (usize, u64) {
        self.files.get()
    }

    fn redraw(&self) {
        self.drawn_at.set(self.host.now());
        let panel = Panel {
            title: wrap(&format!("Exporting {}", self.name.borrow()), 1),
            text: wrap(&self.text.borrow(), MAX_LINES),
            bar: Some(self.fraction.get() as f32),
            buttons: vec![PanelButton::Cancel],
        };
        (self.draw)(if self.cancel.get() { panel.stopping() } else { panel });
    }
}

impl Progress for Shown<'_> {
    fn update(&self, fraction: Option<f64>, text: &str) {
        self.fraction.set(fraction.unwrap_or(0.0));
        *self.text.borrow_mut() = text.into();
        if self.host.now().saturating_sub(self.drawn_at.get()) >= DRAW_EVERY_MS {
            self.redraw();
        }
    }

    fn note(&self, text: &str) {
        self.notes.borrow_mut().push(text.replace('`', "\""));
    }

    fn trying_again(&self, attempt: u64, of: u64) {
        self.say(&format!("Discord doesn't answer, trying again ({attempt} of {of})..."));
    }

    fn downloading(&self, files: usize, bytes: u64) {
        self.files.set((files, bytes));
        self.fraction.set(0.0);
        self.say(&format!("Downloading {}, about {}...", plural(files, "file"), fmt_size(bytes)));
    }

    fn cancelled(&self) -> bool {
        self.cancel.get()
    }
}

/// How an export ended
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// "#general"
    pub name: String,
    /// one or two sentences
    pub text: String,
    /// everything the export had to say
    pub notes: Vec<String>,
    /// something was saved
    pub saved: bool,
    /// nothing is missing and nothing went wrong, so the panel may go away by itself
    pub fine: bool,
}

impl Report {
    pub fn failed(name: String, why: &str) -> Self {
        let text = why.replace('`', "\"");
        Self { name, notes: vec![text.clone()], text, saved: false, fine: false }
    }

    pub fn of(name: String, outcome: &Outcome, notes: Vec<String>, remembered: bool) -> Self {
        let mut problems = Vec::new();
        match outcome.files_wanted - outcome.files_saved {
            0 => {}
            1 => problems.push("1 file is missing".to_string()),
            n => problems.push(format!("{} files are missing", count(n))),
        }
        if outcome.unread > 0 {
            problems.push(format!("{} couldn't be read", plural(outcome.unread, "channel")));
        }
        if outcome.unlisted > 0 {
            problems.push(format!("threads of {} may be missing", plural(outcome.unlisted, "channel")));
        }
        if outcome.cut_short {
            problems.push("older messages are missing".to_string());
        }
        if outcome.saved.is_none() {
            // what's missing goes first: the panel cuts off long texts, and "nothing new" may not be true then
            let text = match problems.is_empty() {
                true => outcome.text.clone(),
                false => format!("Careful: {}. Apart from that: {}", problems.join(", "), outcome.text),
            };
            return Self { name, text, notes, saved: false, fine: problems.is_empty() && outcome.ok };
        }
        if !remembered {
            problems.push("it couldn't be remembered".to_string());
        }
        let files = match outcome.files_saved {
            0 => String::new(),
            n => format!(", {}", plural(n, "file")),
        };
        let mut text = format!("{}{files}", outcome.what);
        if !problems.is_empty() {
            text += &format!(". But {}.", problems.join(", "));
        }
        Self { name, text, notes, saved: true, fine: problems.is_empty() && outcome.ok }
    }

    /// folder: there's one that can be opened
    pub fn panel(&self, folder: bool) -> Panel {
        let title = if self.saved { format!("Saved {}", self.name) } else { self.name.clone() };
        let mut buttons = vec![PanelButton::Details, PanelButton::Close];
        if folder && self.saved {
            buttons.insert(0, PanelButton::OpenFolder);
        }
        Panel { title: wrap(&title, 1), text: wrap(&self.text, MAX_LINES + 1), bar: None, buttons }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_fit_the_panel() {
        assert_eq!(wrap("Read 12,400 messages", 3), "Read 12,400 messages");
        let long = wrap("Read 12,400 messages, kept 300 with links from bob (3 of 20 channels done)", 3);
        assert_eq!(long, "Read 12,400 messages, kept 300\nwith links from bob (3 of 20\nchannels done)");
        assert_eq!(wrap("one two three four five six seven eight nine", 1), "one two three four five six...");
        let name = wrap(&format!("Exporting #{}", "\u{8a9e}".repeat(90)), 2);
        assert!(name.lines().all(|l| l.chars().count() <= LINE), "{name}");
        assert_eq!(wrap("", 3), "");
    }

    #[test]
    fn what_went_wrong_is_said_and_keeps_the_panel_open() {
        let mut o = Outcome { saved: Some("x.txt".into()), ok: true, what: "2 messages".into(), ..Outcome::default() };
        let report = Report::of("#a".into(), &o, Vec::new(), true);
        assert_eq!((report.text.as_str(), report.fine), ("2 messages", true));
        assert_eq!(report.panel(true).title, "Saved #a");
        (o.files_wanted, o.files_saved, o.unread) = (3, 2, 2);
        let report = Report::of("#a".into(), &o, Vec::new(), false);
        assert_eq!(
            report.text,
            "2 messages, 2 files. But 1 file is missing, 2 channels couldn't be read, it couldn't be remembered."
        );
        assert!(!report.fine);
        let mut nothing = Outcome { text: "Nothing new since x.".into(), ok: true, ..Outcome::default() };
        let report = Report::of("#a".into(), &nothing, Vec::new(), true);
        assert!(report.fine && !report.saved && !report.panel(true).buttons.contains(&PanelButton::OpenFolder));
        (nothing.unread, nothing.unlisted) = (30, 1);
        let report = Report::of("S".into(), &nothing, Vec::new(), true);
        let want = "Careful: 30 channels couldn't be read, threads of 1 channel may be missing. Apart from that: Nothing new since x.";
        assert_eq!((report.text.as_str(), report.fine), (want, false));
    }

    #[test]
    fn threads_that_were_not_listed_are_said_too() {
        let what = "12,400 messages from 20 channels".to_string();
        let o = Outcome { saved: Some("x.txt".into()), ok: true, what, unlisted: 12, ..Outcome::default() };
        let report = Report::of("S".into(), &o, Vec::new(), true);
        assert_eq!(report.text, "12,400 messages from 20 channels. But threads of 12 channels may be missing.");
        assert!(!report.fine, "so the panel stays");
        assert!(!report.panel(true).text.ends_with("..."), "and all of it fits: {}", report.panel(true).text);
    }
}
