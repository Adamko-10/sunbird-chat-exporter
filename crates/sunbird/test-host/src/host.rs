// ChatExporter for Sunbird, test host. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! A desktop with a made-up Discord for Sunbird's runtime: it draws nothing and writes down what it would show.

use crate::world::{GUILD, ME, World};
use phoenix_hook::image::Image;
use phoenix_runtime::account::FrontAccount;
use phoenix_runtime::arguments::{Argument, Input, Value};
use phoenix_runtime::discord::{Authorization, DiscordError};
use phoenix_runtime::fetch::{FetchError, LIMIT, Request, Response};
use phoenix_runtime::permissions::Permissions;
use phoenix_runtime::store::{Cell, Rows, StoreError};
use phoenix_runtime::{
    BannerPicture, CommandRefusal, FloatingPanelLook, MenuTarget, Notice, PageControl, PageEvent, PageKind, PageNode,
    PageSpec, PanelSpec, Platform, PluginState, UiRefusal, WasmAction, WasmCommand, wasm,
};
use phoenix_sigs::registry::{GatewayEntry, GatewayRegistry};
use rquickjs::{Ctx, Object};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

pub const PLUGIN: &str = "chat-exporter";

#[derive(Clone, Copy, PartialEq)]
pub enum Panels {
    /// above the user's name, as usual
    AboveName,
    /// this Discord only has floating windows
    Floating,
    /// neither
    None,
}

pub struct Shown {
    pub title: String,
    pub text: String,
    pub value: Option<f32>,
    /// the label and how to press it
    pub buttons: Vec<(String, Press)>,
}

#[derive(Clone, Copy)]
pub enum Press {
    Panel(u64),
    Page(u64, u32),
}

pub struct Desk {
    pub world: World,
    /// the account in front
    pub front: u64,
    /// how long Discord takes to answer
    pub answer_ms: u64,
    /// Discord's cache knows which server a channel is in
    pub knows_guilds: bool,
    pub panels: Panels,
    pub rows: Vec<WasmAction>,
    pub commands: Vec<String>,
    /// what's on screen now, and everything that was
    pub panel: Option<(u64, usize)>,
    pub shown: Vec<Shown>,
    pub toasts: Vec<String>,
    pub banners: Vec<String>,
    pub dialogs: Vec<PageSpec>,
    pub folders: Vec<PathBuf>,
    /// what the next Save windows give
    pub windows: VecDeque<Option<PathBuf>>,
    pub suggested: Vec<String>,
}

pub struct Desktop(Mutex<Option<Desk>>);
pub static DESKTOP: Desktop = Desktop(Mutex::new(None));

pub struct DeskGuard(MutexGuard<'static, Option<Desk>>);

impl std::ops::Deref for DeskGuard {
    type Target = Desk;
    fn deref(&self) -> &Desk {
        self.0.as_ref().expect("the desktop is set up")
    }
}

impl std::ops::DerefMut for DeskGuard {
    fn deref_mut(&mut self) -> &mut Desk {
        self.0.as_mut().expect("the desktop is set up")
    }
}

/// (never held while the plugin is called, as that calls back here)
pub fn desk() -> DeskGuard {
    DeskGuard(DESKTOP.0.lock().unwrap_or_else(PoisonError::into_inner))
}

fn texts(
    node: &PageNode,
    id: u64,
    text: &mut Vec<String>,
    value: &mut Option<f32>,
    buttons: &mut Vec<(String, Press)>,
) {
    match &node.kind {
        PageKind::Text { text: t, .. } => text.push(t.clone()),
        PageKind::Progress { value: v, .. } => *value = Some(*v),
        PageKind::Button { label, .. } => buttons.push((label.clone(), Press::Page(id, node.key))),
        _ => {}
    }
    node.children.iter().for_each(|child| texts(child, id, text, value, buttons));
}

pub fn dialog_texts(page: &PageSpec) -> Vec<String> {
    let mut text = Vec::new();
    texts(&page.root, 0, &mut text, &mut None, &mut Vec::new());
    text
}

fn draw_floating(id: u64, page: &PageSpec) {
    let (mut text, mut value, mut buttons) = (Vec::new(), None, Vec::new());
    texts(&page.root, id, &mut text, &mut value, &mut buttons);
    let shown = Shown { title: page.title.clone(), text: text.join("\n"), value, buttons };
    let mut desk = desk();
    desk.shown.push(shown);
    desk.panel = Some((id, desk.shown.len() - 1));
}

impl Platform for Desktop {
    fn send(&self, r: &Request) -> Result<Response, FetchError> {
        assert_eq!((r.method.as_str(), r.follow_redirects), ("GET", false));
        assert!(r.url.starts_with("https://cdn.discordapp.com/"), "{}", r.url);
        let range = r.headers.iter().find(|h| h.0.eq_ignore_ascii_case("range")).expect("asks for a piece");
        let (from, to) = range.1.strip_prefix("bytes=").unwrap().split_once('-').unwrap();
        let ms = desk().answer_ms;
        sleep(Duration::from_millis(ms));
        let piece = desk().world.file(&r.url, from.parse().unwrap(), to.parse::<u64>().unwrap() + 1);
        if piece.body.len() > LIMIT {
            return Err(FetchError::TooLarge { url: r.url.clone() });
        }
        Ok(Response { status: piece.status.into(), headers: piece.headers, body: piece.body })
    }

    /// Only which server a channel is in is ever looked up
    fn query(&self, _: &Path, sql: &str, args: &[String]) -> Result<Rows, StoreError> {
        let columns = vec!["k".to_string(), "v".to_string()];
        let id = args.first().map_or("", |id| id.trim_start_matches('0')).to_string();
        let desk = desk();
        assert!(sql.contains("FROM channels"), "the plugin may not read Discord's cache: {sql}");
        let all = ["channels", "threads"].into_iter().flat_map(|k| desk.world.raw[k].as_array().unwrap());
        let known = desk.knows_guilds && all.into_iter().any(|c| c["id"] == id.as_str());
        let row = vec![Cell::Text(format!("{GUILD}:{id:0>20}")), Cell::Text("{\"type\":0}".into())];
        Ok(Rows { columns, rows: if known { vec![row] } else { Vec::new() } })
    }

    fn discord(
        &self,
        method: &str,
        path: &str,
        _: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Result<Response, DiscordError> {
        assert!(method == "GET" && body.is_empty(), "the plugin only reads: {method} {path}");
        let ms = desk().answer_ms;
        sleep(Duration::from_millis(ms));
        let (status, body) = desk().world.answer(path);
        if status == 0 {
            return Err(DiscordError::Network { path: path.into(), message: "unplugged".into() });
        }
        Ok(Response { status: status.into(), headers: Vec::new(), body: body.into_bytes() })
    }

    fn authorize(&self, _: &Authorization) -> Result<String, DiscordError> {
        Err(DiscordError::Unsupported)
    }
    fn front_account(&self) -> FrontAccount {
        FrontAccount::User(desk().front)
    }
    fn init(&self, _: &Ctx<'_>) -> rquickjs::Result<()> {
        Ok(())
    }
    fn api<'js>(
        &self,
        _: &Ctx<'js>,
        _: &str,
        _: &Permissions,
        _: &Object<'js>,
        _: &Object<'js>,
    ) -> rquickjs::Result<()> {
        Ok(())
    }
    fn unload(&self, _: &Ctx<'_>, _: &str) {}
    fn staff(&self, _: &'static Image<'static>) {}
    fn gateway(&self, _: *mut c_void) {}
    fn started(&self, _: bool, _: &[String]) {}
    fn refresh(&self) {}
    fn notify(&self, _: Notice<'_>) {}
    fn page_control(&self, _: PageControl) -> Result<(), UiRefusal> {
        Ok(())
    }

    fn toast(&self, message: &str) {
        desk().toasts.push(message.into());
    }
    fn banner(&self, _: &str, title: &str, body: Option<&str>, _: bool, _: Option<BannerPicture<'_>>) {
        desk().banners.push(format!("{title}: {}", body.unwrap_or("")));
    }

    fn action_added(&self, action: &WasmAction) -> Result<(), UiRefusal> {
        desk().rows.push(action.clone());
        Ok(())
    }
    fn action_removed(&self, action: &WasmAction) {
        desk().rows.retain(|row| row.id != action.id);
    }
    fn command_added(&self, command: &WasmCommand) -> Result<(), CommandRefusal> {
        desk().commands.push(command.name.clone());
        Ok(())
    }
    fn command_removed(&self, _: u64) {
        desk().commands.clear();
    }

    fn user_panels(&self) -> Result<(), UiRefusal> {
        if desk().panels == Panels::AboveName { Ok(()) } else { Err(UiRefusal::NotFoundInThisBuild) }
    }
    fn show_user_panel(&self, id: u64, panel: Option<&PanelSpec>) {
        let Some(panel) = panel else { return };
        let shown = Shown {
            title: panel.title.clone(),
            text: panel.subtitle.clone(),
            value: panel.progress.as_ref().map(|p| p.value),
            buttons: panel.buttons.iter().map(|b| (b.label.clone(), Press::Panel(b.id))).collect(),
        };
        let mut desk = desk();
        desk.shown.push(shown);
        desk.panel = Some((id, desk.shown.len() - 1));
    }
    fn remove_user_panel(&self, id: u64) {
        self.close_page(id);
    }
    fn open_floating_panel(&self, id: u64, page: &PageSpec, _: &FloatingPanelLook) -> Result<(), UiRefusal> {
        if desk().panels == Panels::None {
            return Err(UiRefusal::NotFoundInThisBuild);
        }
        draw_floating(id, page);
        Ok(())
    }
    fn open_page(&self, _: u64, page: &PageSpec) -> Result<(), UiRefusal> {
        desk().dialogs.push(page.clone());
        Ok(())
    }
    fn update_page(&self, id: u64, page: &PageSpec) {
        draw_floating(id, page);
    }
    fn close_page(&self, id: u64) {
        let mut desk = desk();
        if desk.panel.is_some_and(|(open, _)| open == id) {
            desk.panel = None;
        }
    }

    fn show_folder(&self, dir: &Path) -> Result<(), UiRefusal> {
        desk().folders.push(dir.to_path_buf());
        Ok(())
    }
    fn save_path(&self, suggested: &str) -> Result<Option<PathBuf>, UiRefusal> {
        let mut desk = desk();
        desk.suggested.push(suggested.into());
        Ok(desk.windows.pop_front().expect("no Save window expected"))
    }
}

// ---------- starting it ----------
type Events = unsafe extern "C" fn(*const u8, usize) -> *const usize;

/// Windows' PROCESS_MEMORY_COUNTERS
#[repr(C)]
#[derive(Default)]
struct Memory {
    size: u32,
    faults: u32,
    peak: usize,
    rest: [usize; 7],
}

/// The most memory this process ever used, in MB
pub fn peak_memory() -> usize {
    let mut memory = Memory { size: size_of::<Memory>() as u32, ..Memory::default() };
    // SAFETY: -1 is this process, and `memory` is as long as it says
    let known = unsafe { K32GetProcessMemoryInfo(usize::MAX as *mut c_void, &mut memory, memory.size) };
    assert_ne!(known, 0);
    memory.peak >> 20
}

unsafe extern "system" {
    fn K32GetProcessMemoryInfo(process: *mut c_void, memory: *mut Memory, size: u32) -> i32;
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

/// Sunbird's stand-in plays the little of Discord's gateway the runtime wants to see at the start
fn gateway(stand_in: &Path) -> GatewayRegistry {
    let names = "MESSAGE_CREATE\nREADY\n";
    let wide: Vec<u16> = stand_in.to_str().unwrap().encode_utf16().chain([0]).collect();
    // SAFETY: the library is Sunbird's own, stays loaded, and exports this function with this type; it gives three
    // words for each name, the last one is the handler
    unsafe {
        let library = LoadLibraryW(wide.as_ptr());
        assert!(!library.is_null(), "{} doesn't load", stand_in.display());
        let events = GetProcAddress(library, c"stand_in_gateway_events".as_ptr().cast());
        assert!(!events.is_null());
        let table = std::mem::transmute::<*mut c_void, Events>(events)(names.as_ptr(), names.len());
        let entry = |(i, name): (usize, &str)| {
            let record = table.add(i * 3);
            GatewayEntry { name: name.into(), slots: vec![record as usize], handler: *record.add(2) }
        };
        GatewayRegistry::from_entries(names.lines().enumerate().map(entry).collect())
    }
}

pub fn settle() {
    assert!(wasm::session::settle(Duration::from_secs(60)), "the plugin never comes to rest");
}

pub struct Setup {
    pub panels: Panels,
    pub before: fn(&Path),
}

/// Starts Sunbird's runtime and installs the plugin from its file, as a user would
pub fn start(plugin: &Path, stand_in: &Path, home: &Path, setup: &Setup) {
    let world = World::fixture();
    *DESKTOP.0.lock().unwrap() = Some(Desk {
        world,
        front: ME,
        answer_ms: 5,
        knows_guilds: true,
        panels: setup.panels,
        rows: Vec::new(),
        commands: Vec::new(),
        panel: None,
        shown: Vec::new(),
        toasts: Vec::new(),
        banners: Vec::new(),
        dialogs: Vec::new(),
        folders: Vec::new(),
        windows: VecDeque::new(),
        suggested: Vec::new(),
    });
    let cache = home.join("store").join(ME.to_string());
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("cache.sqlite"), []).unwrap();
    let sunbird = home.join("sunbird");
    std::fs::create_dir_all(&sunbird).unwrap();
    (setup.before)(&sunbird);

    // (the runtime takes the stand-in for Discord, so it has to be loaded first)
    let gateway = gateway(stand_in);
    let image = phoenix_runtime::target().unwrap();
    let registry = phoenix_runtime::hook_walked(&image, gateway).unwrap();
    phoenix_runtime::start_hooked(&DESKTOP, image, registry, sunbird, Vec::new()).unwrap();
    settle();
    let bytes = std::fs::read(plugin).unwrap();
    phoenix_runtime::install_file(&format!("{PLUGIN}.wasm"), bytes).unwrap();
    settle();
    turn(true);
    assert!(matches!(state(), PluginState::On), "{:?}", state());
    phoenix_runtime::set_setting(PLUGIN, "delay", phoenix_runtime::Chosen::Number(100.0));
    settle();
}

pub fn turn(on: bool) {
    phoenix_runtime::set_enabled(PLUGIN, on);
    std::thread::sleep(Duration::from_millis(300));
}

pub fn state() -> PluginState {
    phoenix_runtime::plugins().into_iter().find(|p| p.name == PLUGIN).expect("the plugin is listed").state
}

// ---------- what a user does ----------
/// The row the plugin shows in the menu on this, with its submenu
pub fn menu(target: MenuTarget, id: &str) -> Option<(u64, String, Vec<String>)> {
    let id: u64 = id.parse().unwrap();
    let rows: Vec<WasmAction> = desk().rows.iter().filter(|r| r.target == target).cloned().collect();
    let mut shown: Vec<WasmAction> = rows
        .into_iter()
        .filter(|row| phoenix_runtime::wasm_menu_asked(row.id, target, id).expect("the plugin answers in time"))
        .collect();
    assert!(shown.len() <= 1, "more than one row: {shown:?}");
    let row = shown.pop()?;
    let children = if row.children.is_empty() {
        Vec::new()
    } else {
        phoenix_runtime::wasm_menu_children(row.id, target, id).expect("the plugin answers in time")
    };
    Some((row.id, row.row.label, children.into_iter().map(|c| c.label).collect()))
}

/// Presses the row that shows, or one of its submenu
pub fn press_menu(target: MenuTarget, id: &str, child: Option<u32>) {
    let (row, ..) = menu(target, id).expect("a row to press");
    phoenix_runtime::wasm_menu_press(row, child, target, id.parse().unwrap());
}

/// Types /exportchat with these options. Gives what pops up.
pub fn command(channel: &str, options: &[(&str, Value)]) -> String {
    let had = desk().toasts.len();
    let options = options.iter().map(|(name, value)| Argument { name: (*name).into(), value: value.clone() }).collect();
    let at = Instant::now();
    let _ = wasm::commands::run("exportchat", Input::Picked(options), channel.parse().ok());
    assert!(at.elapsed() < Duration::from_millis(500), "Discord waited {:?} for the command", at.elapsed());
    desk().toasts.get(had).cloned().unwrap_or_default()
}

pub fn press(label: &str) {
    let press = {
        let desk = desk();
        let (_, at) = desk.panel.expect("a panel is shown");
        desk.shown[at].buttons.iter().find(|(l, _)| l == label).unwrap_or_else(|| panic!("no button {label}")).1
    };
    match press {
        Press::Panel(id) => phoenix_runtime::wasm_button_pressed(id),
        Press::Page(page, key) => phoenix_runtime::wasm_page_event(page, PageEvent::Pressed(key)),
    }
}

/// title and text of the panel
pub fn panel() -> Option<(String, String)> {
    let desk = desk();
    let (_, at) = desk.panel?;
    Some((desk.shown[at].title.clone(), desk.shown[at].text.replace('\n', " ")))
}

pub fn wait_until(what: &str, seconds: u64, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(seconds),
            "waited {seconds} s for: {what}; panel {:?}, toasts {:?}, plugin {:?}",
            panel(),
            desk().toasts,
            state()
        );
        sleep(Duration::from_millis(10));
    }
}

/// Waits for the export's end and gives what the panel says then
pub fn wait_for_end(seconds: u64) -> (String, String) {
    wait_until("the export's end", seconds, || panel().is_some_and(|(title, _)| !title.starts_with("Exporting ")));
    panel().unwrap()
}

/// The files in the newest folder, by name
pub fn newest_folder() -> Vec<(String, Vec<u8>)> {
    let dir = desk().folders.last().expect("a folder was opened").clone();
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            (path.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&path).unwrap())
        })
        .collect();
    // the text first, then the zips
    files.sort_by_key(|(name, _)| (name.ends_with(".zip"), name.clone()));
    files
}
