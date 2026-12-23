// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! The plugin itself: menus, the command, the panel and the settings page, connected with the rest through Sunbird's
//! interface. Only built as WebAssembly.

use crate::answers::{dm_partners, parse};
use crate::command::{self, Given, Kind};
use crate::host::{Host, HostClock, HostFile, HostFolder, NoAnswer, NoFile, NoPiece, Piece};
use crate::progress::{Panel, PanelButton, Report};
use crate::remembered::{self, Place};
use crate::rows::{new_since, row_for, Row, EVERYTHING};
use crate::run::{run, Job, Options};
use crate::saving::WHERE_IT_IS;
use chat_exporter_core::date_range::describe_range;
use chat_exporter_core::engine::Later;
use chat_exporter_core::export::Format;
use chat_exporter_core::marks::Marks;
use chat_exporter_core::model::Channel;
use chat_exporter_core::request::{Known, Request};
use chat_exporter_core::source::Names;
use exports::sunbird::plugin::ui_handler::Event;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use sunbird::plugin::commands::{
    declare_command, Choice as OptionChoice, ChoiceValue, Command, CommandOption, CommandShape, Invocation, OptionKind,
    OptionValue, Outcome, Suggestion,
};
use sunbird::plugin::types::Place as Here;
use sunbird::plugin::ui::{
    add_menu_action, add_user_panel, notify, open_dialog, open_floating_panel, toast, Action, Align, Button,
    ButtonStyle, Choice, Component, Dialog, DialogSize, FloatingPanel, MenuTarget, MessageAction, Mounted, Node,
    PanelHeight, PanelProgress, PanelWidth, Progress, Space, Stack, Text, TextStyle, UiError, UserPanel,
};
use sunbird::plugin::{discord, files, host, http, storage};

/// how long the panel stays when everything went well
const PANEL_STAYS_MS: u32 = 60_000;
/// Discord's window needs a moment after the start before it can show anything
const AFTER_START_MS: u32 = 5_000;
/// the list of DMs isn't asked for again before this long, or this long when it didn't come
const DMS_AGAIN_MS: u64 = 10 * 60_000;
const DMS_FAILED_MS: u64 = 60_000;
/// what "Details" shows at most
const MAX_NOTES: usize = 40;
const LONGEST_NOTE: usize = 800;
/// Where Discord keeps files, and may send a download on to. Never anywhere else.
const FILE_SERVERS: [&str; 3] = ["cdn.discordapp.com", "cdn.discord.com", "media.discordapp.net"];

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
    Export,
    ExportOrNew,
    CancelRow,
    Command,
    Cancel,
    OpenFolder,
    Details,
    Close,
    /// a part of a window that does nothing
    Still,
    Run,
    LoadDms,
    TellCutOff,
}

impl From<PanelButton> for Hook {
    fn from(button: PanelButton) -> Self {
        match button {
            PanelButton::Cancel => Self::Cancel,
            PanelButton::OpenFolder => Self::OpenFolder,
            PanelButton::Details => Self::Details,
            PanelButton::Close => Self::Close,
        }
    }
}

// ---------- the settings page ----------
#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum FileFormat {
    #[choice(value = "txt", label = "Plain text (.txt)")]
    Txt,
    #[choice(value = "html", label = "HTML (looks like Discord)")]
    Html,
    #[choice(value = "json", label = "JSON (raw data)")]
    Json,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum SaveTo {
    #[choice(value = "folder", label = "Sunbird's exports folder")]
    Folder,
    #[choice(value = "ask", label = "Ask every time")]
    Ask,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Dates {
    #[choice(value = "day-first", label = "22 Dec, 17:30")]
    DayFirst,
    #[choice(value = "month-first", label = "Dec 22, 5:30 PM")]
    MonthFirst,
}

#[derive(sunbird_sdk::Settings)]
struct Page {
    #[setting(key = "format", title = "Format", default = FileFormat::Txt)]
    format: FileFormat,
    #[setting(
        key = "save-files",
        title = "Save files",
        description = "Also download the files people sent (pictures, videos, documents, voice messages) into a .zip next to the export",
        default = true
    )]
    save_files: bool,
    #[setting(
        key = "save-to",
        title = "Where to save",
        description = "The exports folder gets a new folder for every export",
        default = SaveTo::Folder
    )]
    save_to: SaveTo,
    #[setting(
        key = "open-folder",
        title = "Open folder",
        description = "Show the export's folder when it's done (not with \"Ask every time\")",
        default = true
    )]
    open_folder: bool,
    #[setting(
        key = "max-messages",
        title = "Max messages",
        description = "0 = the whole chat, otherwise only the newest this many (in total, also for all channels of a server)",
        default = 0.0
    )]
    max_messages: f64,
    #[setting(
        key = "delay",
        title = "Delay",
        description = "Pause between two requests to Discord, in milliseconds. 100 messages come per request. Higher is safer.",
        default = 300.0
    )]
    delay: f64,
    #[setting(
        key = "embed-images",
        title = "Pictures in HTML",
        description = "Show pictures and videos in the page. They load from Discord when you open it, and its links stop working after about a day.",
        default = true
    )]
    embed_images: bool,
    #[setting(
        key = "skip-duplicates",
        title = "Skip duplicate files",
        description = "When several people sent the same file (same name and size), save it once",
        default = false
    )]
    skip_duplicates: bool,
    #[setting(
        key = "message-links",
        title = "Message links",
        description = "Add a link to every message, to jump to it in Discord",
        default = false
    )]
    message_links: bool,
    #[setting(
        key = "dates",
        title = "Dates",
        description = "How dates are written, and whether 3/9 is the 3rd of September or the 9th of March",
        default = Dates::DayFirst
    )]
    dates: Dates,
}

fn options() -> Options {
    let page = Page::load();
    Options {
        format: match page.format {
            FileFormat::Txt => Format::Txt,
            FileFormat::Html => Format::Html,
            FileFormat::Json => Format::Json,
        },
        save_files: page.save_files,
        ask_where: page.save_to == SaveTo::Ask,
        open_folder: page.open_folder,
        max_messages: page.max_messages,
        delay_ms: page.delay,
        embed_images: page.embed_images,
        skip_duplicate_files: page.skip_duplicates,
        message_links: page.message_links,
        month_first: page.dates == Dates::MonthFirst,
    }
}

// ---------- memory ----------
/// WebAssembly has 4 GB, in pages of 64 KB, and what it took once it keeps. Below half of that there's always enough.
const PAGES_TO_LOOK_FROM: usize = 32_768;
/// Kept for everything after reading: planning and fetching files, writing, and lists of all messages
const NEEDED_LATER: usize = 1536 * 1024 * 1024;

/// The memory's size doesn't tell how much of it is in use: after a big export most of it is free again. So this
/// tries to get what will be needed, and gives it back.
fn memory_is_full() -> bool {
    if core::arch::wasm32::memory_size::<0>() < PAGES_TO_LOOK_FROM {
        return false;
    }
    let mut room: Vec<u8> = Vec::new();
    let full = room.try_reserve_exact(NEEDED_LATER).is_err();
    // (or the compiler may leave out memory that nobody uses, and then this always works)
    std::hint::black_box(&mut room);
    full
}

// ---------- Sunbird, as the rest of the plugin sees it ----------
struct Sunbird;

struct SavedFile(files::File);
struct SavedFolder(files::Folder);

fn no_file(e: files::FileError) -> NoFile {
    match e {
        files::FileError::AlreadyExists => NoFile::Exists,
        files::FileError::InvalidName => NoFile::BadName,
        files::FileError::Disk => NoFile::Disk,
        files::FileError::Dialog => NoFile::Dialog,
        files::FileError::NotOnThisPlatform => NoFile::NotHere,
    }
}

impl HostFile for SavedFile {
    fn name(&self) -> String {
        self.0.name()
    }
    fn write(&self, data: Vec<u8>) -> Later<'_, Result<(), NoFile>> {
        Box::pin(async move { self.0.write(data).await.map_err(no_file) })
    }
}

impl HostFolder for SavedFolder {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, NoFile> {
        self.0.create(name).map(|file| Box::new(SavedFile(file)) as Box<dyn HostFile>).map_err(no_file)
    }
    fn show(&self) -> Later<'_, Result<(), NoFile>> {
        Box::pin(async move { self.0.show().await.map_err(no_file) })
    }
}

impl Host for Sunbird {
    fn now(&self) -> u64 {
        host::now()
    }
    fn local_offset(&self, at: u64) -> Option<i32> {
        host::local_offset(at)
    }
    fn current_user(&self) -> Option<u64> {
        host::current_user()
    }
    fn sleep(&self, ms: u32) -> Later<'_, ()> {
        Box::pin(host::sleep(ms))
    }
    fn memory_full(&self) -> bool {
        memory_is_full()
    }
    fn get(&self, path: String) -> Later<'_, Result<(u16, String), NoAnswer>> {
        Box::pin(async move {
            match discord::get(path).await {
                Ok(answer) => Ok((answer.status, answer.body)),
                Err(discord::RequestError::BadPath) => Err(NoAnswer::BadPath),
                Err(discord::RequestError::NoSessionYet | discord::RequestError::Network) => Err(NoAnswer::Unreachable),
            }
        })
    }
    fn fetch(&self, url: String, from: u64, to: u64) -> Later<'_, Result<Piece, NoPiece>> {
        let range = ("Range".to_string(), format!("bytes={from}-{}", to - 1));
        let request = http::Request { method: http::Method::Get, url, headers: vec![range], body: None };
        Box::pin(async move {
            match http::fetch_with_redirects(request, FILE_SERVERS.map(str::to_string).to_vec()).await {
                Ok(http::Response { status, headers, body }) => Ok(Piece { status, headers, body }),
                Err(http::FetchError::TooLarge) => Err(NoPiece::TooLarge),
                Err(http::FetchError::Timeout) => Err(NoPiece::Timeout),
                Err(http::FetchError::BadUrl) => Err(NoPiece::Refused),
                Err(e) => Err(NoPiece::Other(e.into())),
            }
        })
    }
    fn new_folder(&self) -> Result<Box<dyn HostFolder>, NoFile> {
        files::new_folder().map(|folder| Box::new(SavedFolder(folder)) as Box<dyn HostFolder>).map_err(no_file)
    }
    fn save_as(&self, name: String) -> Later<'_, Result<Option<Box<dyn HostFile>>, NoFile>> {
        Box::pin(async move {
            let picked = files::save_as(name).await.map_err(no_file)?;
            Ok(picked.map(|file| Box::new(SavedFile(file)) as Box<dyn HostFile>))
        })
    }
    fn stored(&self, key: &str) -> Option<String> {
        storage::get(key)
    }
    fn store(&self, key: &str, json: &str) -> bool {
        storage::set(key, json).is_ok()
    }
    fn forget(&self, key: &str) {
        storage::delete(key);
    }
}

// ---------- what the plugin knows while it's on ----------
/// The export that's running
struct Live {
    place: Place,
    /// the server it's in
    guild: Option<String>,
    cancel: Cell<bool>,
}

/// Who the user has a DM with: a menu on a person only tells who it is
#[derive(Default)]
struct Dms {
    user: u64,
    channels: HashMap<u64, u64>,
    /// not asked for before then
    again_at: u64,
}

#[derive(Default)]
struct State {
    /// the menu rows and the command: dropping them takes them out of Discord
    _held: (Vec<Action>, Option<Command>),
    waiting: Option<Job>,
    live: Option<Rc<Live>>,
    view: View,
    /// what it shows
    panel: Panel,
    /// counts the exports, so an old one doesn't take down a new one's panel
    serial: u64,
    report: Option<Report>,
    folder: Option<Rc<dyn HostFolder>>,
    details: Option<Mounted>,
    dms: Dms,
    /// whose marks these are, and the marks, for the menus
    marks: Option<(u64, Marks)>,
    cut_off: Option<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with_borrow_mut(f)
}

fn defer(hook: Hook) {
    host::defer(hook.into(), 0);
}

// ---------- the panel ----------
/// Where the progress is shown. The place above the user's name is the usual one, the others stand in for it when
/// this Discord has no such place.
#[derive(Default)]
enum View {
    #[default]
    None,
    AboveName(UserPanel),
    Floating(Floating),
    /// only pop-ups: at the start and at the end
    Toasts,
}

struct Floating {
    panel: Panel,
    text: Node,
    bar: Option<Node>,
    _mounted: Mounted,
}

fn text_node(value: &str, style: TextStyle) -> Result<Node, UiError> {
    let text = Text { value: value.into(), style, color: None };
    Node::create(Hook::Still.into(), &Component::Text(text))
}

fn progress(value: f32) -> Progress {
    Progress { value, label: "Export".into() }
}

fn stack(gap: Space) -> Stack {
    Stack { gap, align: Align::Stretch, wrap: true }
}

impl Floating {
    fn open(panel: Panel) -> Result<Self, UiError> {
        let root = Node::create(Hook::Still.into(), &Component::Column(stack(Space::Sm)))?;
        let text = text_node(&panel.text, TextStyle::Body)?;
        root.insert(&text, None);
        // (without Discord's bar the text has to do)
        let bar = panel.bar.and_then(|value| Node::create_progress(Hook::Still.into(), &progress(value)).ok());
        if let Some(bar) = &bar {
            root.insert(bar, None);
        }
        let row = Node::create(Hook::Still.into(), &Component::Row(stack(Space::Sm)))?;
        for button in &panel.buttons {
            let look = Button {
                label: button.label().into(),
                icon: None,
                style: ButtonStyle::Secondary,
                active: false,
                disabled: false,
            };
            row.insert(&Node::create(Hook::from(*button).into(), &Component::Button(look))?, None);
        }
        root.insert(&row, None);
        let look = FloatingPanel {
            at: None,
            minimized: false,
            drag_anywhere: false,
            minimizable: true,
            closable: false,
            max_height: PanelHeight::Standard,
            width: PanelWidth::Standard,
            min_width: None,
            max_width: None,
        };
        let mounted = open_floating_panel(&panel.title, look, &root, None)?;
        Ok(Self { panel, text, bar, _mounted: mounted })
    }

    /// False when it needs a new window: the title and the buttons are fixed
    fn update(&mut self, panel: &Panel) -> bool {
        if (&self.panel.title, &self.panel.buttons) != (&panel.title, &panel.buttons) {
            return false;
        }
        let text = Text { value: panel.text.clone(), style: TextStyle::Body, color: None };
        let shown = self.text.update(&Component::Text(text)).is_ok();
        if let (Some(bar), Some(value)) = (&self.bar, panel.bar) {
            let _ = bar.update_progress(&progress(value)); // the text says the same
        }
        shown
    }
}

/// The panel as Sunbird draws it above the user's name
fn above_name(panel: &Panel) -> sunbird::plugin::ui::Panel {
    let button = |button: &PanelButton| sunbird::plugin::ui::PanelButton {
        tag: Hook::from(*button).into(),
        label: button.label().into(),
        icon: None,
        active: false,
    };
    sunbird::plugin::ui::Panel {
        image: None,
        title: panel.title.clone(),
        subtitle: panel.text.clone(),
        progress: panel.bar.map(|value| PanelProgress {
            value,
            start: format!("{:.0}%", (value * 100.0).floor()),
            end: String::new(),
        }),
        buttons: panel.buttons.iter().map(button).collect(),
    }
}

fn draw(panel: Panel) {
    with(|state| {
        state.panel = panel.clone();
        match &mut state.view {
            View::AboveName(shown) => return shown.update(Some(&above_name(&panel))),
            View::Floating(shown) => {
                if shown.update(&panel) {
                    return;
                }
            }
            // the end is still told, everything in between isn't
            View::Toasts if panel.bar.is_some() => return,
            View::Toasts | View::None => {}
        }
        let was_toasts = matches!(state.view, View::Toasts);
        state.view = View::None; // the old window goes before the new one comes
        state.view = match add_user_panel(Some(&above_name(&panel))) {
            Ok(shown) => View::AboveName(shown),
            Err(_) => match Floating::open(panel.clone()) {
                Ok(shown) => View::Floating(shown),
                Err(_) => {
                    if !was_toasts || panel.bar.is_none() {
                        toast(&format!("{}: {}", panel.title, panel.text.replace('\n', " ")));
                    }
                    View::Toasts
                }
            },
        };
    });
}

/// Takes the panel down, unless another export has started
fn close_panel(serial: u64) {
    with(|state| {
        if state.serial == serial && state.live.is_none() {
            state.view = View::None;
            state.folder = None;
        }
    });
}

fn show_details() -> Result<(), UiError> {
    let Some(report) = with(|state| state.report.clone()) else { return Ok(()) };
    let root = Node::create(Hook::Still.into(), &Component::Column(stack(Space::Md)))?;
    let more = report.notes.len().saturating_sub(MAX_NOTES);
    for note in report.notes.iter().take(MAX_NOTES) {
        let short: String = note.chars().take(LONGEST_NOTE).collect();
        let dots = if short.len() < note.len() { "..." } else { "" };
        root.insert(&text_node(&format!("{short}{dots}"), TextStyle::Body)?, None);
    }
    if more > 0 {
        root.insert(&text_node(&format!("... and {more} more"), TextStyle::Muted)?, None);
    }
    let title = if report.saved { format!("Export of {}", report.name) } else { "Export".into() };
    let dialog = Dialog { title, subtitle: Some(report.text), size: DialogSize::Medium };
    let mounted = open_dialog(&dialog, &root, None)?;
    with(|state| state.details = Some(mounted));
    Ok(())
}

// ---------- exports ----------
/// Starts an export, or says why not
fn start(job: Job, guild: Option<String>) -> Result<(), String> {
    with(|state| {
        if state.live.is_some() {
            return Err("An export is already running. Cancel it first, or wait until it's done.".to_string());
        }
        let place = match (&job.place, &guild) {
            (Place::Chat(_), Some(guild)) if job.request.all_channels => Place::Server(guild.clone()),
            (place, _) => place.clone(),
        };
        state.live = Some(Rc::new(Live { place, guild, cancel: Cell::new(false) }));
        state.waiting = Some(job);
        state.serial += 1;
        defer(Hook::Run);
        Ok(())
    })
}

fn cancel() {
    let (live, panel) = with(|state| (state.live.clone(), state.panel.clone()));
    if live.is_some_and(|live| !live.cancel.replace(true)) {
        // (before the first panel there's nothing to change)
        if panel.buttons == [PanelButton::Cancel] {
            draw(panel.stopping());
        }
    }
}

async fn run_waiting() {
    let (Some(job), Some(live), serial) = with(|state| (state.waiting.take(), state.live.clone(), state.serial)) else {
        return;
    };
    let ended = run(&Sunbird, &job, &options(), &live.cancel, &draw).await;
    let fine = ended.report.fine;
    draw(ended.report.panel(ended.folder.is_some()));
    with(|state| {
        state.live = None;
        state.marks = None; // the menus read them again
        state.folder = ended.folder;
        state.report = Some(ended.report);
    });
    if fine {
        host::sleep(PANEL_STAYS_MS).await;
        close_panel(serial);
    }
}

// ---------- menus ----------
/// The chat or server a menu is on. None for people without a DM.
fn place_of(target: MenuTarget, id: u64) -> Option<Place> {
    match target {
        MenuTarget::Channel => Some(Place::Chat(id.to_string())),
        MenuTarget::Guild => Some(Place::Server(id.to_string())),
        MenuTarget::User => {
            let user = host::current_user()?;
            let (channel, ask) = with(|state| {
                let dms = &mut state.dms;
                let now = host::now();
                let ask = dms.user != user || now >= dms.again_at;
                if dms.user != user {
                    *dms = Dms { user, ..Dms::default() };
                }
                if ask {
                    dms.again_at = now + DMS_AGAIN_MS;
                }
                (dms.channels.get(&id).copied(), ask)
            });
            if ask {
                defer(Hook::LoadDms);
            }
            channel.map(|channel| Place::Chat(channel.to_string()))
        }
    }
}

async fn load_dms() {
    let user = host::current_user();
    let answer = Sunbird.get("/users/@me/channels".into()).await;
    if host::current_user() != user {
        return; // switched meanwhile
    }
    let channels = match &answer {
        Ok((200, text)) => parse::<Vec<Channel>>(text).ok(),
        _ => None,
    };
    with(|state| match channels {
        Some(channels) if Some(state.dms.user) == user => state.dms.channels = dm_partners(&channels).collect(),
        _ => state.dms.again_at = host::now() + DMS_FAILED_MS,
    });
}

fn row_on(place: &Place) -> Row {
    let user = host::current_user().unwrap_or(0);
    let locale = options().locale();
    with(|state| {
        if state.marks.as_ref().is_none_or(|(whose, _)| *whose != user) {
            state.marks = Some((user, remembered::load(&Sunbird, user).unwrap_or_default()));
        }
        let marks = state.marks.as_ref().map(|(_, marks)| marks).cloned().unwrap_or_default();
        let running = state.live.as_ref().map(|live| &live.place);
        row_for(place, running, &marks, &HostClock(&Sunbird), locale)
    })
}

fn menu_row(label: &str, danger: bool, children: &[&str]) -> MessageAction {
    let choice = |label: &str, danger| Choice { label: label.into(), icon: None, danger };
    MessageAction {
        row: choice(label, danger),
        priority: 0,
        conditional: true,
        children: children.iter().map(|label| choice(label, false)).collect(),
    }
}

fn add_rows() -> Vec<Action> {
    let mut rows = Vec::new();
    for (target, label) in [
        (MenuTarget::Channel, "Export chat"),
        (MenuTarget::User, "Export chat"),
        (MenuTarget::Guild, "Export all channels"),
    ] {
        let again = [EVERYTHING, "New since the last export"];
        for (hook, row) in [
            (Hook::Export, menu_row(label, false, &[])),
            (Hook::ExportOrNew, menu_row(label, false, &again)),
            (Hook::CancelRow, menu_row("Cancel export", true, &[])),
        ] {
            // a Discord without this menu: /exportchat does the same
            rows.extend(add_menu_action(hook.into(), target, &row));
        }
    }
    rows
}

// ---------- the command ----------
fn add_command() -> Option<Command> {
    let option = |o: &command::CommandOption| CommandOption {
        name: o.name.into(),
        description: o.description.into(),
        kind: match o.kind {
            Kind::Text => OptionKind::Text,
            Kind::Boolean => OptionKind::Boolean,
            Kind::User => OptionKind::User,
        },
        choices: o
            .choices
            .iter()
            .map(|(name, value)| OptionChoice { name: (*name).into(), value: ChoiceValue::Text((*value).into()) })
            .collect(),
        autocomplete: o.suggests,
        ..CommandOption::default()
    };
    let shape = CommandShape::Options(command::OPTIONS.iter().map(option).collect());
    declare_command(Hook::Command.into(), command::NAME, command::DESCRIPTION, None, &shape).ok()
}

struct NoNames;
impl Names for NoNames {}

/// Runs what was typed. The answer is shown as a pop-up.
fn typed(request: Request, here: &Here) -> Result<String, String> {
    let channel = here.channel.ok_or("Open a chat first, then type /exportchat there.")?.to_string();
    let guild = here.guild.map(|id| id.to_string());
    if let Some(live) = with(|state| state.live.clone()) {
        let is_here = match &live.place {
            Place::Chat(id) => *id == channel,
            Place::Server(id) => Some(id) == guild.as_ref() || (guild.is_none() && live.guild.is_none()),
        };
        if !is_here {
            return Err("Another export is running. Cancel it first, or wait until it's done.".into());
        }
        cancel();
        return Ok("Stopping the export, saving what's there...".into());
    }
    let mut range = String::new();
    // (when Discord didn't say which server this is, the export finds out and explains what's wrong itself)
    if guild.is_some() || !request.all_channels {
        let (settings, clock) = (options().for_core(), HostClock(&Sunbird));
        let known = Known { names: &NoNames, clock: &clock, settings: &settings };
        let user = host::current_user().unwrap_or(0);
        let marks = remembered::load(&Sunbird, user).unwrap_or_default();
        let place = Channel { id: channel.clone(), guild_id: guild.clone(), ..Channel::default() };
        let resolved = request.resolve_with(&place, &marks, &known).map_err(|why| why.replace('`', "\""))?;
        if !request.from.is_empty() || !request.to.is_empty() {
            range = describe_range(&resolved.options.range, &clock, settings.discord_locale);
        }
    }
    let what = if request.all_channels { "all channels" } else { "this chat" };
    start(Job { place: Place::Chat(channel), request }, guild)?;
    Ok(format!("Exporting {what}{range}..."))
}

// ---------- what Sunbird calls ----------
struct ChatExporter;

#[sunbird_sdk::plugin(
    tags: Hook,
    settings: Page,
    grants: [discord_read, http, files],
    platform: "desktop",
    description: "Export any chat, or every channel of a server, to a TXT, HTML or JSON file, with a .zip of the files people sent. Right-click a chat or a server, or type /exportchat.",
    version: "0.1.0",
    author: "Adamko-10",
    warning: "Exports hold other people's messages: keep them private. Client mods and automated reading are against Discord's terms, so use it at your own risk.",
)]
impl Plugin for ChatExporter {
    async fn init() -> Result<(), String> {
        let (rows, command) = (add_rows(), add_command());
        if rows.is_empty() && command.is_none() {
            return Err("this Discord has neither the menus nor the commands ChatExporter needs".into());
        }
        let cut_off = remembered::cut_off(&Sunbird);
        if cut_off.is_some() {
            defer(Hook::TellCutOff);
        }
        with(|state| *state = State { _held: (rows, command), cut_off, ..State::default() });
        Ok(())
    }

    async fn deferred(hook: Hook, _id: u64) {
        match hook {
            Hook::Run => run_waiting().await,
            Hook::LoadDms => load_dms().await,
            Hook::TellCutOff => {
                host::sleep(AFTER_START_MS).await;
                if let Some(name) = with(|state| state.cut_off.take()) {
                    let text = format!("Your last export of {name} was cut off before it was done. Start it again.");
                    notify("ChatExporter", Some(&text), true);
                }
            }
            _ => {}
        }
    }

    fn menu_action_visible(hook: Hook, target: MenuTarget, id: u64) -> bool {
        let Some(place) = place_of(target, id) else { return false };
        match row_on(&place) {
            Row::Export => hook == Hook::Export,
            Row::ExportOrNew { .. } => hook == Hook::ExportOrNew,
            Row::Cancel => hook == Hook::CancelRow,
        }
    }

    fn menu_children(hook: Hook, target: MenuTarget, id: u64) -> Vec<Choice> {
        let row = place_of(target, id).filter(|_| hook == Hook::ExportOrNew).map(|place| row_on(&place));
        let Some(Row::ExportOrNew { since }) = row else { return Vec::new() };
        let choice = |label: String| Choice { label, icon: None, danger: false };
        vec![choice(EVERYTHING.into()), choice(new_since(&since))]
    }

    async fn menu_action(hook: Hook, child: Option<u32>, target: MenuTarget, id: u64) {
        let Some(place) = place_of(target, id) else { return };
        if hook == Hook::CancelRow {
            return cancel();
        }
        let (since_last, all_channels) = (child == Some(1), matches!(place, Place::Server(_)));
        let guild = all_channels.then(|| id.to_string());
        let request = Request { since_last, all_channels, ..Request::default() };
        if let Err(why) = start(Job { place, request }, guild) {
            toast(&why);
        }
    }

    async fn ui_event(hook: Hook, event: Event, _here: Here) {
        if hook == Hook::Still && matches!(event, Event::Dismissed) {
            with(|state| state.details = None);
        }
        if !matches!(event, Event::Press) {
            return;
        }
        match hook {
            Hook::Cancel => cancel(),
            Hook::Close => close_panel(with(|state| state.serial)),
            Hook::OpenFolder => {
                let folder = with(|state| state.folder.clone());
                if let Some(folder) = folder {
                    if folder.show().await.is_err() {
                        toast(&format!("The folder couldn't be opened. {WHERE_IT_IS}"));
                    }
                }
            }
            Hook::Details => {
                let shown = show_details();
                let text = with(|state| state.report.as_ref().map(|r| r.text.clone())).unwrap_or_default();
                if shown.is_err() {
                    toast(&text);
                }
            }
            _ => {}
        }
    }

    async fn invoked(_hook: Hook, invocation: Invocation, here: Here) -> Outcome {
        let given = invocation.arguments.into_iter().filter_map(|argument| {
            let value = match argument.value {
                OptionValue::Text(text) => Given::Text(text),
                OptionValue::Boolean(on) => Given::Boolean(on),
                OptionValue::User(id) => Given::User(id),
                _ => return None,
            };
            Some((argument.name, value))
        });
        Outcome::Reply(typed(command::request(given), &here).unwrap_or_else(|why| why))
    }

    async fn option_suggestions(
        _hook: Hook,
        _invocation: Invocation,
        option: String,
        typed: String,
        _here: Here,
    ) -> Vec<Suggestion> {
        let found = command::suggestions(&option, &typed, &HostClock(&Sunbird), options().locale());
        found.into_iter().map(|(label, value)| Suggestion { label, value }).collect()
    }
}
