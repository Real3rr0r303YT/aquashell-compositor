// AquaShell Compositor - a macOS-inspired shell layer for Windows 10 and 11.
// Copyright (C) 2026 Real3rr0r303YT
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! The dock: a floating Liquid Glass shelf with pinned apps, running and
//! recent apps and the Recycle Bin, with macOS-style bell-curve
//! magnification, launch bounce, running dots, a context menu, auto-hide
//! and placement on any screen edge.
//!
//! Two windows make up the dock:
//!
//! * The *content* window is a layered window (`UpdateLayeredWindow` with
//!   per-pixel alpha). It is big enough for the fully magnified icons and
//!   the hover label, but everything outside of what is actually drawn is
//!   fully transparent and click-through, so the headroom is invisible.
//! * The *glass* window sits right below it (it owns the content window, so
//!   the content always stays above it). It carries the DWM blur and is
//!   sized and clipped to exactly the shelf - never more - at every
//!   magnification and slide state.
//!
//! All geometry lives in `dockmath` (unit tested); this module drives it.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, IsIconic, KillTimer,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, ShowWindowAsync, HTTRANSPARENT,
    HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE,
    SW_SHOWNOACTIVATE, WM_DPICHANGED, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::appbar::{self, Edge, WM_APPBAR};
use super::canvas::{Align, Canvas, GlassStyle, Rgba};
use super::dockmath::{self as dm, DRect, Frame, Layout, Metrics, Side, SlotIn, SlotKind};
use super::dockstate::{self, Recent, Recents};
use super::docksys::{self, Surface};
use super::glass::Blur;
use super::popover::{self, Entry as MenuEntry};
use super::{point_from_lparam, Font, HwndSlot};
use crate::config::{self, DockItem};
use crate::os;

const CLASS: &str = "AquaShell.Dock";
const GLASS_CLASS: &str = "AquaShell.DockGlass";
const TIMER_FRAME: usize = 1;
const TIMER_REFRESH: usize = 2;
const TIMER_TRASH: usize = 3;
/// Recycle Bin state from the query thread (`wparam` 1 = full).
const WM_APP_TRASH: u32 = 0x8000 + 40;
const FRAME_MS: u32 = 16;
/// Pointer polling while hovered-but-idle or while auto-hide is on.
const POLL_MS: u32 = 60;
const TRASH_MS: u32 = 4000;
/// Length of the launch bounce (see `dockmath::bounce`).
const BOUNCE_TIME: Duration = Duration::from_millis(1200);

// ---------------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    App,
    Trash,
}

#[derive(Debug, Clone)]
struct Item {
    kind: Kind,
    name: String,
    /// What to launch (path, executable, `shell:` folder or URI).
    launch: String,
    args: Option<String>,
    /// Lower-case executable name used to match windows (may be empty).
    exe_key: String,
    /// AppUserModelID of packaged apps.
    aumid: Option<String>,
    /// Icon source for `ui::icons`.
    icon: String,
    /// The config `path` of a pinned app.
    pinned: Option<String>,
    running: bool,
}

/// One entry of the shelf (an item or a separator) with its animation state.
struct Slot {
    id: String,
    /// `None` for a separator.
    item: Option<Item>,
    presence: f32,
    /// Removed from the model; collapses and is then dropped.
    leaving: bool,
    scale: f32,
    /// Fade from the placeholder to the real icon (0..1).
    fade: f32,
    /// Set while painting: the icon bitmap is available.
    ready: bool,
    bounce: Option<Instant>,
}

impl Slot {
    fn new(id: String, item: Option<Item>, presence: f32) -> Slot {
        Slot {
            id,
            item,
            presence,
            leaving: false,
            scale: 1.0,
            fade: 0.0,
            ready: false,
            bounce: None,
        }
    }

    fn kind(&self) -> SlotKind {
        if self.item.is_some() {
            SlotKind::Icon
        } else {
            SlotKind::Separator
        }
    }

    fn input(&self) -> SlotIn {
        SlotIn {
            kind: self.kind(),
            presence: self.presence,
            scale: self.scale,
        }
    }
}

/// A running application (distinct by AUMID or executable).
#[derive(Debug, Clone)]
struct RunApp {
    exe_key: String,
    exe_path: String,
    aumid: Option<String>,
}

impl RunApp {
    fn key(&self) -> String {
        match &self.aumid {
            Some(a) => format!("aumid:{}", a.to_lowercase()),
            None => format!("exe:{}", self.exe_key),
        }
    }
}

fn app_matches(exe_key: &str, aumid: Option<&str>, app: &RunApp) -> bool {
    match (aumid, app.aumid.as_deref()) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => !exe_key.is_empty() && exe_key == app.exe_key,
    }
}

/// Placement computed by `place`; everything the painter and the pointer
/// logic need.
#[derive(Clone)]
struct Geometry {
    frame: Frame,
    m: Metrics,
    /// Dock center along the axis.
    center: f32,
    /// The shelf is kept inside this range of `u`.
    bounds: (f32, f32),
    /// Content window in screen coordinates.
    win: RECT,
    /// Distance from the shelf to the screen edge (the floating margin).
    edge_room: f32,
    radius: f32,
    /// Slide distance that moves the shelf fully off-screen.
    hide_dist: f32,
    /// Shelf at rest (for the auto-hide trigger strip).
    rest_shelf: DRect,
    ladder: Vec<i32>,
    scale: f32,
}

impl Geometry {
    fn px(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }
}

#[derive(Default)]
struct State {
    enabled: bool,
    fullscreen: bool,
    appbar: bool,
    slots: Vec<Slot>,
    geo: Option<Geometry>,
    /// Pointer in (unslid) dock space while it is over the dock.
    hover: Option<(f32, f32)>,
    /// Magnification anchor; kept while icons shrink back.
    anchor: Option<f32>,
    menu_open: bool,
    /// Auto-hide: 0.0 = shown, 1.0 = hidden.
    hidden: f32,
    hide_target: bool,
    last_inside: Option<Instant>,
    last_frame: Option<Instant>,
    trash_full: bool,
    recents: Option<Recents>,
    known_running: HashSet<String>,
    /// Running apps seen by the last rebuild (for activation / quitting).
    running: Vec<RunApp>,
    aumids: HashMap<u32, Option<String>>,
    lnk_targets: HashMap<String, Option<String>>,
    surface: Option<Surface>,
    /// Last glass window placement `(x, y, w, h, rx, ry, rw, rh)`.
    glass_shape: Option<[i32; 8]>,
    glass_on: bool,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static GLASS: HwndSlot = const { HwndSlot::new() };
    static TIMER_INTERVAL: Cell<u32> = const { Cell::new(0) };
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

fn glass_hwnd() -> HWND {
    GLASS.with(|h| h.get())
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().map(|mut st| f(&mut st)))
}

fn animations() -> bool {
    config::current().animations.enabled
}

// ---------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------

/// Maps launch targets to the executable that actually owns their windows.
fn exe_key_for(path: &str) -> String {
    let lower = path.trim().to_ascii_lowercase();
    if lower.starts_with("ms-settings:") {
        return "systemsettings.exe".into();
    }
    if lower.contains(':') && !lower.contains('\\') {
        return String::new(); // other URIs
    }
    if lower.starts_with("shell:") {
        return String::new();
    }
    let name = os::file_name(&lower).to_string();
    match name.as_str() {
        "wt.exe" | "wt" => "windowsterminal.exe".into(),
        n if n.ends_with(".lnk") || n.ends_with(".url") => String::new(),
        n if !n.contains('.') => format!("{n}.exe"),
        n => n.to_string(),
    }
}

/// `shell:AppsFolder\<AUMID>` -> AUMID.
fn aumid_from_launch(path: &str) -> Option<String> {
    let p = path.trim();
    let prefix = r"shell:appsfolder\";
    (p.len() > prefix.len() && p[..prefix.len()].eq_ignore_ascii_case(prefix))
        .then(|| p[prefix.len()..].to_string())
}

fn catalog_app(name: &str) -> Option<crate::apps::App> {
    crate::apps::snapshot()
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(name))
        .cloned()
}

fn catalog_name_for_aumid(aumid: &str) -> Option<String> {
    crate::apps::snapshot()
        .iter()
        .find_map(|a| match &a.launch {
            crate::apps::Launch::AppsFolder(id) if id.eq_ignore_ascii_case(aumid) => {
                Some(a.name.clone())
            }
            _ => None,
        })
}

/// Builds the dock item of a pinned app.
fn pinned_item(st: &mut State, d: &DockItem) -> Item {
    let lower = d.path.trim().to_ascii_lowercase();
    let mut exe_key = exe_key_for(&d.path);
    let mut aumid = aumid_from_launch(&d.path);
    let mut icon = None;
    if lower.ends_with(".lnk") {
        let target = st
            .lnk_targets
            .entry(d.path.clone())
            .or_insert_with(|| docksys::lnk_target(&d.path))
            .clone();
        if let Some(t) = target {
            exe_key = os::file_name(&t).to_ascii_lowercase();
        }
        icon = Some(format!("path:{}", d.path));
    } else if let Some(a) = &aumid {
        icon = Some(format!("app:{a}"));
    } else if lower.starts_with("ms-settings:") {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        icon = Some(format!(
            r"path:{windir}\ImmersiveControlPanel\SystemSettings.exe"
        ));
    } else if !lower.contains(':') || lower.contains('\\') {
        // App execution aliases (e.g. wt.exe) have no icon of their own:
        // use the Start app with the same name.
        let resolved = os::resolve_exe(&d.path);
        let is_alias = resolved
            .as_deref()
            .map_or(true, |s| s.to_ascii_lowercase().contains(r"\windowsapps\"));
        if is_alias {
            if let Some(app) = catalog_app(&d.name) {
                if let crate::apps::Launch::AppsFolder(id) = &app.launch {
                    aumid = Some(id.clone());
                }
                icon = Some(app.icon_source());
            }
        }
        if icon.is_none() {
            icon = Some(format!(
                "path:{}",
                resolved.unwrap_or_else(|| d.path.clone())
            ));
        }
    }
    let icon = match &d.icon {
        Some(i) => format!("path:{i}"),
        None => icon.unwrap_or_else(|| format!("path:{}", d.path)),
    };
    Item {
        kind: Kind::App,
        name: d.name.clone(),
        launch: d.path.clone(),
        args: d.args.clone(),
        exe_key,
        aumid,
        icon,
        pinned: Some(d.path.clone()),
        running: false,
    }
}

fn running_item(app: &RunApp) -> Item {
    let (launch, icon, name) = match &app.aumid {
        Some(a) => (
            format!(r"shell:AppsFolder\{a}"),
            format!("app:{a}"),
            catalog_name_for_aumid(a).unwrap_or_else(|| os::app_display_name(&app.exe_path)),
        ),
        None => (
            app.exe_path.clone(),
            format!("path:{}", app.exe_path),
            os::app_display_name(&app.exe_path),
        ),
    };
    Item {
        kind: Kind::App,
        name,
        launch,
        args: None,
        exe_key: app.exe_key.clone(),
        aumid: app.aumid.clone(),
        icon,
        pinned: None,
        running: true,
    }
}

fn recent_of(item: &Item) -> Recent {
    Recent {
        name: item.name.clone(),
        launch: item.launch.clone(),
        icon: item.icon.clone(),
        exe_key: item.exe_key.clone(),
        aumid: item.aumid.clone(),
        last_used: 0,
    }
}

fn item_of_recent(r: &Recent) -> Item {
    Item {
        kind: Kind::App,
        name: r.name.clone(),
        launch: r.launch.clone(),
        args: None,
        exe_key: r.exe_key.clone(),
        aumid: r.aumid.clone(),
        icon: r.icon.clone(),
        pinned: None,
        running: false,
    }
}

fn aumid_of(st: &mut State, pid: u32) -> Option<String> {
    st.aumids
        .entry(pid)
        .or_insert_with(|| docksys::process_aumid(pid))
        .clone()
}

/// Distinct running applications, most recently used first.
fn running_apps(st: &mut State) -> Vec<RunApp> {
    let windows = crate::wm::windows();
    let live: HashSet<u32> = windows.iter().map(|w| w.pid).collect();
    st.aumids.retain(|pid, _| live.contains(pid));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for w in windows {
        let Some(path) = w.exe_path.clone() else {
            continue;
        };
        if w.exe_name == UWP_FRAME_HOST {
            // A UWP frame whose app is not attached yet: no name, no icon.
            continue;
        }
        let app = RunApp {
            exe_key: w.exe_name.clone(),
            exe_path: path,
            aumid: aumid_of(st, w.pid),
        };
        if seen.insert(app.key()) {
            out.push(app);
        }
    }
    out
}

/// Host process of UWP app frames.
const UWP_FRAME_HOST: &str = "applicationframehost.exe";

/// Executables that host windows of many different apps.
const SHARED_HOSTS: &[&str] = &[
    UWP_FRAME_HOST,
    "explorer.exe",
    "wwahost.exe",
    "mmc.exe",
    "dllhost.exe",
    "rundll32.exe",
    "msedge.exe",
    "chrome.exe",
    "msedgewebview2.exe",
    "javaw.exe",
    "java.exe",
    "python.exe",
    "pythonw.exe",
];

/// The wanted shelf content: `(slot id, item)` with `None` for separators.
fn model(st: &mut State) -> Vec<(String, Option<Item>)> {
    let cfg = config::current();
    let dock = &cfg.dock;
    let running = running_apps(st);

    // Recents: an app counts as used when its first window appears.
    let recents = st.recents.get_or_insert_with(Recents::load);
    let now = dockstate::now();
    let keys: HashSet<String> = running.iter().map(|r| r.key()).collect();
    for app in &running {
        if !st.known_running.contains(&app.key()) {
            recents.touch(recent_of(&running_item(app)), now);
        }
    }
    st.known_running = keys;

    // Executable behind each known AppUserModelID (running apps first, then
    // recents), so an app pinned by AUMID also matches entries that only
    // know its executable - e.g. "notepad.exe" vs. the Store Notepad.
    let mut aumid_exe: HashMap<String, String> = HashMap::new();
    let recent_ids = st.recents.as_ref().map(|r| {
        r.list
            .iter()
            .filter_map(|r| Some((r.aumid.clone()?, r.exe_key.clone())))
            .collect::<Vec<_>>()
    });
    let known = running
        .iter()
        .filter_map(|r| Some((r.aumid.clone()?, r.exe_key.clone())))
        .chain(recent_ids.unwrap_or_default());
    // Hosts shared by many apps (UWP frames, MMC snap-ins, browsers with
    // web apps...) must never stand for one of them.
    let mut ids_per_exe: HashMap<String, HashSet<String>> = HashMap::new();
    for (aumid, exe) in known {
        if exe.is_empty() || SHARED_HOSTS.contains(&exe.as_str()) {
            continue;
        }
        ids_per_exe
            .entry(exe.clone())
            .or_default()
            .insert(aumid.to_lowercase());
        aumid_exe.entry(aumid.to_lowercase()).or_insert(exe);
    }
    aumid_exe.retain(|_, exe| ids_per_exe.get(exe).is_some_and(|ids| ids.len() == 1));

    let mut pinned = Vec::new();
    for d in &dock.items {
        let mut item = pinned_item(st, d);
        if item.exe_key.is_empty() {
            if let Some(exe) = item
                .aumid
                .as_ref()
                .and_then(|a| aumid_exe.get(&a.to_lowercase()))
            {
                item.exe_key = exe.clone();
            }
        }
        item.running = running
            .iter()
            .any(|r| app_matches(&item.exe_key, item.aumid.as_deref(), r));
        pinned.push(item);
    }
    let is_pinned = |exe: &str, aumid: Option<&str>| {
        pinned.iter().any(|p| match (aumid, p.aumid.as_deref()) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => !exe.is_empty() && exe == p.exe_key,
        })
    };
    let mut middle = Vec::new();
    if dock.show_running {
        for app in &running {
            if !is_pinned(&app.exe_key, app.aumid.as_deref()) {
                middle.push(running_item(app));
            }
        }
    }
    if dock.show_recents && dock.recents_count > 0 {
        let shown: Vec<(String, Option<String>)> = middle
            .iter()
            .map(|i| (i.exe_key.clone(), i.aumid.clone()))
            .collect();
        let recents = st.recents.get_or_insert_with(Recents::load);
        let visible = recents.visible(dock.recents_count, |r| {
            let run = RunApp {
                exe_key: r.exe_key.clone(),
                exe_path: String::new(),
                aumid: r.aumid.clone(),
            };
            // Recents saved by older versions may name system UI hosts.
            crate::wm::filter::is_system_window("", &r.exe_key)
                || (r.aumid.is_none() && r.exe_key == UWP_FRAME_HOST)
                || is_pinned(&r.exe_key, r.aumid.as_deref())
                || shown
                    .iter()
                    .any(|(e, a)| app_matches(e, a.as_deref(), &run))
        });
        for r in &visible {
            let mut item = item_of_recent(r);
            item.running = running
                .iter()
                .any(|a| app_matches(&item.exe_key, item.aumid.as_deref(), a));
            middle.push(item);
        }
    }
    st.running = running;

    let mut out: Vec<(String, Option<Item>)> = Vec::new();
    let mut used = HashSet::new();
    let mut add = |out: &mut Vec<(String, Option<Item>)>, prefix: &str, item: Item| {
        let base = format!("{prefix}:{}", item.launch.trim().to_lowercase());
        let mut id = base.clone();
        let mut n = 1;
        while !used.insert(id.clone()) {
            n += 1;
            id = format!("{base}#{n}");
        }
        out.push((id, Some(item)));
    };
    let has_pinned = !pinned.is_empty();
    for item in pinned {
        add(&mut out, "p", item);
    }
    if has_pinned && !middle.is_empty() {
        out.push(("sep:apps".into(), None));
    }
    for item in middle {
        add(&mut out, "r", item);
    }
    if dock.show_trash {
        if !out.is_empty() {
            out.push(("sep:trash".into(), None));
        }
        let full = st.trash_full;
        out.push((
            "trash".into(),
            Some(Item {
                kind: Kind::Trash,
                name: "Recycle Bin".into(),
                launch: "shell:RecycleBinFolder".into(),
                args: None,
                exe_key: String::new(),
                aumid: None,
                icon: docksys::trash_icon(full),
                pinned: None,
                running: false,
            }),
        ));
    }
    if let Some(r) = st.recents.as_mut() {
        r.save_if_dirty();
    }
    out
}

/// Merges a new model into the current slots: kept slots keep their
/// animation state, new ones grow in, removed ones collapse in place.
fn merge(old: Vec<Slot>, new: Vec<(String, Option<Item>)>, animate: bool) -> Vec<Slot> {
    let order: Vec<String> = old.iter().map(|s| s.id.clone()).collect();
    let mut map: HashMap<String, Slot> = old.into_iter().map(|s| (s.id.clone(), s)).collect();
    let mut out: Vec<Slot> = Vec::with_capacity(new.len());
    for (id, item) in new {
        match map.remove(&id) {
            Some(mut s) => {
                s.item = item;
                s.leaving = false;
                out.push(s);
            }
            None => out.push(Slot::new(id, item, if animate { 0.0 } else { 1.0 })),
        }
    }
    let mut prev: Option<String> = None;
    for id in order {
        if let Some(mut ghost) = map.remove(&id) {
            if animate && ghost.presence > 0.01 {
                ghost.leaving = true;
                let at = prev
                    .as_ref()
                    .and_then(|p| out.iter().position(|s| &s.id == p))
                    .map_or(0, |i| i + 1);
                out.insert(at, ghost);
            }
        }
        prev = Some(id);
    }
    out
}

/// Rebuilds the slots; returns `true` if the number of slots changed
/// (the window then has to be resized).
fn rebuild(st: &mut State) -> bool {
    let before = st.slots.len();
    let new = model(st);
    let animate = animations() && st.geo.is_some();
    let old = std::mem::take(&mut st.slots);
    st.slots = merge(old, new, animate);
    st.slots.len() != before
}

// ---------------------------------------------------------------------------
// Placement
// ---------------------------------------------------------------------------

fn window_scale(h: HWND) -> f32 {
    let dpi = if h.is_null() {
        0
    } else {
        unsafe { GetDpiForWindow(h) }
    };
    let dpi = if dpi == 0 { super::dpi(96) as u32 } else { dpi };
    dpi as f32 / 96.0
}

fn metrics(scale: f32) -> Metrics {
    let cfg = config::current();
    let d = &cfg.dock;
    let px = |v: f32| (v * scale).round();
    let base = px(d.icon_size as f32);
    let gap = px(d.spacing as f32);
    Metrics {
        base,
        gap,
        pad: px(d.padding as f32),
        dot_zone: px(5.0),
        sep_w: px(9.0).max(1.0),
        mag: d.magnification.max(1.0),
        range: (base + gap) * 2.6,
    }
}

/// Resizes and places both dock windows on their screen edge.
fn place(st: &mut State) {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    let cfg = config::current();
    let scale = window_scale(h);
    let m = metrics(scale);
    let side = Side::from_config(&cfg.dock.position);
    let px = |v: f32| (v * scale).round();
    let thick = m.thickness();
    let radius = if cfg.dock.radius >= 0 {
        px(cfg.dock.radius as f32).min(thick / 2.0)
    } else {
        (thick * 0.42).round()
    };
    let margin = px(cfg.dock.margin as f32);
    let shadow = px(26.0);
    let work = os::work_area();
    let screen = super::primary_screen();

    // App bar reservation (never while auto-hiding: the dock is not there).
    let edge = match side {
        Side::Bottom => Edge::Bottom,
        Side::Top => Edge::Top,
        Side::Left => Edge::Left,
        Side::Right => Edge::Right,
    };
    let reserved = if cfg.dock.reserve_space && !cfg.dock.auto_hide {
        if !st.appbar {
            appbar::register(h);
            st.appbar = true;
        }
        Some(appbar::reserve(h, edge, (thick + margin) as i32))
    } else {
        if st.appbar {
            appbar::remove(h);
            st.appbar = false;
        }
        None
    };
    let screen_edge = match side {
        Side::Bottom => reserved.map_or(work.bottom, |r| r.bottom),
        Side::Top => reserved.map_or(work.top, |r| r.top),
        Side::Left => reserved.map_or(work.left, |r| r.left),
        Side::Right => reserved.map_or(work.right, |r| r.right),
    } as f32;
    let frame = Frame {
        side,
        edge: match side {
            Side::Bottom | Side::Right => screen_edge - margin,
            Side::Top | Side::Left => screen_edge + margin,
        },
    };
    let (main_lo, main_hi, mon_lo, mon_hi) = if side.horizontal() {
        (work.left, work.right, screen.left, screen.right)
    } else {
        (work.top, work.bottom, screen.top, screen.bottom)
    };
    let center = (main_lo + main_hi) as f32 / 2.0;

    let all: Vec<SlotIn> = st
        .slots
        .iter()
        .map(|s| SlotIn {
            presence: 1.0,
            scale: 1.0,
            ..s.input()
        })
        .collect();
    let rest_len = dm::rest_length(&all, &m);
    let half = rest_len / 2.0 + m.pad + m.max_extra() + shadow;
    let lo = (center - half).max(mon_lo as f32).floor();
    let hi = (center + half).min(mon_hi as f32).ceil();
    let bounds = (
        lo + shadow.min((hi - lo) / 8.0),
        hi - shadow.min((hi - lo) / 8.0),
    );

    let label = if side.horizontal() {
        px(28.0)
    } else {
        px(260.0)
    };
    let headroom = (m.base * (m.mag - 1.0)).max(m.base * 0.45);
    let cross = thick + headroom + px(12.0) + label + shadow;
    let (x, y, w, hgt) = frame.to_screen(DRect {
        u: lo,
        v: -margin,
        lu: hi - lo,
        lv: cross + margin,
    });
    let win = RECT {
        left: x.floor() as i32,
        top: y.floor() as i32,
        right: (x + w).ceil() as i32,
        bottom: (y + hgt).ceil() as i32,
    };
    let rest_shelf = dm::layout(&all, &m, center, None, bounds).shelf;
    st.geo = Some(Geometry {
        frame,
        m,
        center,
        bounds,
        win,
        edge_room: margin,
        radius,
        hide_dist: thick + margin + shadow,
        rest_shelf,
        ladder: dm::icon_ladder(m.base as i32, m.mag),
        scale,
    });
    st.glass_shape = None;
    unsafe {
        SetWindowPos(
            h,
            HWND_TOPMOST,
            win.left,
            win.top,
            win.right - win.left,
            win.bottom - win.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    render(st);
}

/// Applies the blur to the glass window (theme or config changes).
fn apply_backdrop(st: &mut State) {
    let g = glass_hwnd();
    if g.is_null() {
        return;
    }
    let theme = super::theme();
    let blur = super::glass::apply(g, theme.blur, theme.backdrop_tint);
    st.glass_on = blur != Blur::Off;
    if !st.glass_on {
        unsafe { ShowWindow(g, SW_HIDE) };
    }
    st.glass_shape = None;
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

#[inline]
fn sd_rrect(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (hw, hh) = (w / 2.0, h / 2.0);
    let r = r.min(hw).min(hh).max(0.0);
    let qx = (px - x - hw).abs() - (hw - r);
    let qy = (py - y - hh).abs() - (hh - r);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// Removes whatever was drawn inside a rounded rect (anti-aliased), so a
/// shadow never darkens the translucent glass above it.
fn knockout(c: &mut Canvas, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let x0 = (x.floor() as i32 - 1).clamp(0, c.w);
    let y0 = (y.floor() as i32 - 1).clamp(0, c.h);
    let x1 = ((x + w).ceil() as i32 + 1).clamp(0, c.w);
    let y1 = ((y + h).ceil() as i32 + 1).clamp(0, c.h);
    for py in y0..y1 {
        for px in x0..x1 {
            let d = sd_rrect(px as f32 + 0.5, py as f32 + 0.5, x, y, w, h, r);
            let keep = (d + 0.5).clamp(0.0, 1.0);
            if keep >= 1.0 {
                continue;
            }
            let i = (py * c.w + px) as usize;
            let p = c.px[i];
            let mut out = 0u32;
            for shift in [0u32, 8, 16, 24] {
                let v = (((p >> shift) & 0xFF) as f32 * keep + 0.5) as u32;
                out |= v.min(255) << shift;
            }
            c.px[i] = out;
        }
    }
}

/// Neutral glass tile shown while an icon loads (or when an app has none).
fn placeholder(c: &mut Canvas, x: f32, y: f32, s: f32, alpha: f32, dark: bool) {
    if alpha <= 0.0 {
        return;
    }
    let inset = s * 0.06;
    let (x, y, s) = (x + inset, y + inset, s - 2.0 * inset);
    let r = s * 0.225;
    let (top, bottom) = if dark {
        (Rgba::WHITE.alpha(0.24), Rgba::WHITE.alpha(0.10))
    } else {
        (Rgba::WHITE.alpha(0.62), Rgba::WHITE.alpha(0.34))
    };
    c.fill_rrect_vgrad(x, y, s, s, r, top.fade(alpha), bottom.fade(alpha));
    c.stroke_rrect(
        x,
        y,
        s,
        s,
        r,
        1.0,
        Rgba::WHITE.alpha(0.5 * alpha),
        Rgba::WHITE.alpha(0.08 * alpha),
    );
}

fn current_layout(st: &State, g: &Geometry) -> Layout {
    let slots: Vec<SlotIn> = st.slots.iter().map(Slot::input).collect();
    dm::layout(&slots, &g.m, g.center, st.anchor, g.bounds)
}

/// Current slide offset (auto-hide) in pixels.
fn slide(st: &State, g: &Geometry) -> f32 {
    super::ease(st.hidden) * g.hide_dist
}

/// Window-relative `(x, y, w, h)` of a dock-space rectangle.
fn to_win(g: &Geometry, r: DRect) -> (f32, f32, f32, f32) {
    let (x, y, w, h) = g.frame.to_screen(r);
    (x - g.win.left as f32, y - g.win.top as f32, w, h)
}

fn label_style(theme: &super::Theme) -> GlassStyle {
    // No blur behind the label: keep it dense enough to stay legible.
    let mut s = theme.panel;
    s.tint_top = s.tint_top.alpha(s.tint_top.a.max(0.86));
    s.tint_bottom = s.tint_bottom.alpha(s.tint_bottom.a.max(0.86));
    if !theme.dark {
        s.tint_top = s.tint_top.mix(Rgba::WHITE.alpha(s.tint_top.a), 0.5);
        s.tint_bottom = s.tint_bottom.mix(Rgba::WHITE.alpha(s.tint_bottom.a), 0.5);
    }
    s
}

/// Renders the content window and moves the glass window under the shelf.
fn render(st: &mut State) {
    let h = hwnd();
    let Some(g) = st.geo.clone() else {
        return;
    };
    if h.is_null() || !st.enabled || st.fullscreen || super::lockscreen::is_visible() {
        return;
    }
    let theme = super::theme();
    let (ww, wh) = (g.win.right - g.win.left, g.win.bottom - g.win.top);
    let mut c = Canvas::new(ww, wh);
    let off = slide(st, &g);
    let layout = current_layout(st, &g);
    let shelf = layout.shelf.offset_v(-off);
    let visible = st.hidden < 0.999;

    if visible {
        // Shadow outside the shelf only.
        let (sx, sy, sw, sh) = to_win(&g, shelf);
        let blur = g.px(18.0);
        let drop = g.frame.to_screen(DRect {
            v: shelf.v - g.px(3.0),
            ..shelf
        });
        let (dx, dy) = (
            drop.0 - g.win.left as f32 - sx,
            drop.1 - g.win.top as f32 - sy,
        );
        c.shadow_rrect(
            sx + dx,
            sy + dy,
            sw,
            sh,
            g.radius,
            blur,
            theme.shadow.fade(0.75),
        );
        knockout(&mut c, sx, sy, sw, sh, g.radius);
        // A faint floor keeps every shelf pixel hit-testable.
        c.fill_rrect(sx, sy, sw, sh, g.radius, Rgba::WHITE.alpha(0.012));
        c.glass_panel(sx, sy, sw, sh, g.radius, &theme.dock_glass());
        if theme.glass.specular {
            // Liquid Glass: a soft specular lens along the outer rim.
            c.stroke_rrect(
                sx + 0.5,
                sy + 0.5,
                sw - 1.0,
                sh - 1.0,
                g.radius - 0.5,
                g.px(1.5),
                Rgba::WHITE.alpha(if theme.dark { 0.10 } else { 0.30 }),
                Rgba::WHITE.alpha(0.0),
            );
        }

        let now = Instant::now();
        let bounce_on = animations();
        let dot = g.px(4.0).max(3.0);
        for (slot, r) in st.slots.iter_mut().zip(layout.slots.iter()) {
            let r = r.offset_v(-off);
            let Some(item) = &slot.item else {
                if r.lu >= 1.0 {
                    // Separator: a thin line across the shelf.
                    let line = DRect {
                        u: r.u + r.lu / 2.0 - 0.5,
                        lu: 1.0,
                        v: r.v + r.lv * 0.12,
                        lv: r.lv * 0.76,
                    };
                    let (lx, ly, lw, lh) = to_win(&g, line);
                    c.fill_rrect(
                        lx,
                        ly,
                        lw.max(1.0),
                        lh.max(1.0),
                        0.0,
                        theme.separator.fade(slot.presence),
                    );
                }
                continue;
            };
            if r.lu < 1.0 {
                continue;
            }
            let lift = match slot.bounce {
                Some(t) if bounce_on => {
                    dm::bounce(now.duration_since(t).as_secs_f32(), g.m.base * 0.45)
                }
                _ => 0.0,
            };
            let ir = DRect {
                u: r.u.round(),
                v: (r.v + lift).round(),
                lu: r.lu.round(),
                lv: r.lv.round(),
            };
            let (x, y, w, hh) = to_win(&g, ir);
            let alpha = slot.presence.clamp(0.0, 1.0);
            let want = r.lu;
            let pick = dm::pick_size(&g.ladder, want);
            let bmp = super::icons::get(&item.icon, pick).or_else(|| {
                g.ladder
                    .iter()
                    .rev()
                    .find_map(|s| super::icons::get(&item.icon, *s))
            });
            let fallback = super::icons::is_fallback(&item.icon);
            slot.ready = bmp.is_some() && !fallback;
            let fade = if slot.ready { slot.fade } else { 0.0 };
            placeholder(&mut c, x, y, w, alpha * (1.0 - fade), theme.dark);
            if fallback && fade <= 0.0 {
                let font = Font::new((w * 0.46).round() as i32, 600);
                let initial: String = item.name.chars().take(1).collect();
                c.opacity = alpha;
                c.text(
                    &initial.to_uppercase(),
                    x as i32,
                    y as i32,
                    w as i32,
                    hh as i32,
                    &font,
                    theme.text.fade(0.75),
                    Align::Center,
                );
                c.opacity = 1.0;
            }
            if let (Some(b), true) = (&bmp, slot.ready) {
                c.blit_scaled(b, x, y, w, hh, alpha * fade);
            }
            let launching = slot.bounce.is_some();
            if config::current().dock.show_running && (item.running || launching) {
                let d = DRect {
                    u: r.u + r.lu / 2.0 - dot / 2.0,
                    v: (g.m.icon_v() - dot) * 0.45 - off,
                    lu: dot,
                    lv: dot,
                };
                let (dx, dy, dw, _) = to_win(&g, d);
                c.fill_circle(
                    dx + dw / 2.0,
                    dy + dw / 2.0,
                    dw / 2.0,
                    theme.text.fade(0.78 * alpha),
                );
            }
        }

        // Hover label.
        if let Some((hu, hv)) = st.hover.filter(|_| !st.menu_open) {
            let kinds: Vec<SlotKind> = st.slots.iter().map(Slot::kind).collect();
            if let Some(i) = dm::hit(&layout, &kinds, &g.m, hu, hv) {
                if let Some(item) = st.slots[i].item.as_ref().filter(|_| !st.slots[i].leaving) {
                    let font = Font::new(g.px(13.0) as i32, 500);
                    let (tw, _) = Canvas::measure(&item.name, &font);
                    let max_w = g.px(240.0);
                    let lw = (tw as f32 + g.px(24.0)).min(max_w);
                    let lh = g.px(26.0);
                    let r = layout.slots[i];
                    let v = r.end_v() + g.px(10.0) - off;
                    let l = if g.frame.side.horizontal() {
                        let u = (r.u + r.lu / 2.0 - lw / 2.0)
                            .round()
                            .clamp(g.bounds.0, (g.bounds.1 - lw).max(g.bounds.0));
                        DRect {
                            u,
                            v,
                            lu: lw,
                            lv: lh,
                        }
                    } else {
                        DRect {
                            u: (r.u + r.lu / 2.0 - lh / 2.0).round(),
                            v,
                            lu: lh,
                            lv: lw,
                        }
                    };
                    let (lx, ly, lww, lhh) = to_win(&g, l);
                    let (lx, ly) = (lx.round(), ly.round());
                    c.shadow_rrect(
                        lx,
                        ly + 1.0,
                        lww,
                        lhh,
                        lhh.min(lww) / 2.0,
                        g.px(8.0),
                        theme.shadow.fade(0.5),
                    );
                    knockout(&mut c, lx, ly, lww, lhh, lhh.min(lww) / 2.0);
                    c.glass_panel(lx, ly, lww, lhh, lhh.min(lww) / 2.0, &label_style(&theme));
                    c.text(
                        &item.name,
                        lx as i32 + g.px(12.0) as i32,
                        ly as i32,
                        lww as i32 - 2 * g.px(12.0) as i32,
                        lhh as i32,
                        &font,
                        theme.text,
                        Align::Center,
                    );
                }
            }
        }
    }

    if !Surface::present(&mut st.surface, h, g.win.left, g.win.top, &c) {
        log::debug!("UpdateLayeredWindow failed");
    }
    update_glass(st, &g, visible.then_some(shelf));
}

/// Moves the blur window exactly under the drawn shelf (clipped to the
/// content window so a sliding dock never blurs a neighboring monitor).
fn update_glass(st: &mut State, g: &Geometry, shelf: Option<DRect>) {
    let gh = glass_hwnd();
    if gh.is_null() {
        return;
    }
    let Some(shelf) = shelf.filter(|_| st.glass_on) else {
        if st.glass_shape.take().is_some() || !st.glass_on {
            unsafe { ShowWindow(gh, SW_HIDE) };
        }
        return;
    };
    let (x, y, w, h) = g.frame.to_screen(shelf);
    // Windows 11 ignores the window region for the blur and only clips it
    // to DWM's own (small) rounded corners: shrink the carrier until those
    // fit inside the shelf's big corners, or its blur and tint would show
    // as a dark rectangle around the shelf. The shelf's own tint and rim
    // cover the thin unblurred band along the edge.
    let inset = if os::is_windows_11() {
        super::glass::carrier_inset(g.radius, crate::dwm::ROUND_CORNER_RADIUS * g.scale)
    } else {
        0.0
    };
    let full = [
        (x + inset).round() as i32,
        (y + inset).round() as i32,
        (x + w - inset).round() as i32,
        (y + h - inset).round() as i32,
    ];
    let clip = [
        full[0].max(g.win.left),
        full[1].max(g.win.top),
        full[2].min(g.win.right),
        full[3].min(g.win.bottom),
    ];
    if clip[2] - clip[0] < 2 || clip[3] - clip[1] < 2 {
        if st.glass_shape.take().is_some() {
            unsafe { ShowWindow(gh, SW_HIDE) };
        }
        return;
    }
    // Region in glass-window coordinates, 1 px inside the drawn rim so the
    // aliased region edge hides under the anti-aliased rim.
    let region = [
        full[0] - clip[0] + 1,
        full[1] - clip[1] + 1,
        full[2] - full[0] - 2,
        full[3] - full[1] - 2,
    ];
    let shape = [
        clip[0],
        clip[1],
        clip[2] - clip[0],
        clip[3] - clip[1],
        region[0],
        region[1],
        region[2],
        region[3],
    ];
    let prev = st.glass_shape.replace(shape);
    if prev == Some(shape) {
        return;
    }
    let region_changed = prev.map_or(true, |p| p[2..] != shape[2..]);
    if region_changed {
        docksys::set_round_region(
            gh,
            region[0],
            region[1],
            region[2],
            region[3],
            (g.radius - inset - 1.0).max(0.0).round() as i32,
        );
    }
    let flags = SWP_NOACTIVATE
        | if prev.is_some() {
            SWP_NOZORDER | SWP_SHOWWINDOW
        } else {
            SWP_SHOWWINDOW
        };
    unsafe {
        SetWindowPos(
            gh,
            HWND_TOPMOST,
            shape[0],
            shape[1],
            shape[2],
            shape[3],
            flags,
        );
    }
}

// ---------------------------------------------------------------------------
// Animation and pointer tracking
// ---------------------------------------------------------------------------

fn set_timer(ms: u32) {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    let cur = TIMER_INTERVAL.with(|t| t.get());
    if cur == ms {
        return;
    }
    TIMER_INTERVAL.with(|t| t.set(ms));
    unsafe {
        if ms == 0 {
            KillTimer(h, TIMER_FRAME);
        } else {
            SetTimer(h, TIMER_FRAME, ms, None);
        }
    }
}

fn cursor() -> Option<(f32, f32)> {
    let mut pt = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut pt) } != 0).then_some((pt.x as f32, pt.y as f32))
}

/// One animation / polling step. Returns the timer interval it needs next.
fn step(st: &mut State) -> u32 {
    let Some(g) = st.geo.clone() else {
        return 0;
    };
    if !st.enabled || st.fullscreen {
        return 0;
    }
    let cfg = config::current();
    let now = Instant::now();
    let dt = st
        .last_frame
        .map_or(0.016, |t| now.duration_since(t).as_secs_f32())
        .clamp(0.0, 0.05);
    st.last_frame = Some(now);
    let anim = cfg.animations.enabled;
    let tau = |t: f32| if anim { t } else { 0.0 };

    // Pointer.
    let layout = current_layout(st, &g);
    let off = slide(st, &g);
    let old_hover = st.hover;
    let mut inside = false;
    let mut trigger = false;
    if let Some((cx, cy)) = cursor() {
        let (u, v) = g.frame.to_dock(cx, cy);
        let in_win = cx >= g.win.left as f32
            && cx < g.win.right as f32
            && cy >= g.win.top as f32
            && cy < g.win.bottom as f32;
        let zone = dm::hot_zone(&layout, g.edge_room, g.px(2.0));
        inside = in_win && !st.menu_open && st.hidden < 0.5 && zone.contains(u, v + off);
        st.hover = inside.then_some((u, v + off));
        let r = g.rest_shelf;
        trigger = (v + g.edge_room).abs() <= g.px(2.0)
            && u >= r.u - g.m.base
            && u <= r.end_u() + g.m.base;
    } else {
        st.hover = None;
    }
    if inside || st.menu_open {
        st.last_inside = Some(now);
    }

    let mut busy = false;
    // Auto-hide.
    let was_target = st.hide_target;
    st.hide_target = if cfg.dock.auto_hide && !popover::is_open() {
        let idle = st
            .last_inside
            .map_or(u64::MAX, |t| now.duration_since(t).as_millis() as u64);
        dm::auto_hide(
            st.hide_target,
            inside || st.menu_open,
            idle,
            cfg.dock.auto_hide_delay_ms as u64,
            trigger,
        )
    } else {
        false
    };
    if st.hide_target && !was_target {
        st.hover = None;
    }
    let goal = if st.hide_target { 1.0 } else { 0.0 };
    let before = st.hidden;
    st.hidden = if anim {
        let speed = dt / 0.22;
        if goal > st.hidden {
            (st.hidden + speed).min(goal)
        } else {
            (st.hidden - speed).max(goal)
        }
    } else {
        goal
    };
    busy |= st.hidden != goal;
    let mut changed = before != st.hidden;

    // Magnification.
    if let Some((u, _)) = st.hover {
        st.anchor = Some(u);
    }
    let inputs: Vec<SlotIn> = st.slots.iter().map(Slot::input).collect();
    let targets = dm::target_scales(&inputs, &g.m, g.center, st.hover.map(|h| h.0));
    for (s, t) in st.slots.iter_mut().zip(targets) {
        let next = dm::approach(s.scale, t, dt, tau(0.07));
        changed |= next != s.scale;
        busy |= next != t;
        s.scale = next;
    }
    if st.hover.is_none() && st.slots.iter().all(|s| s.scale == 1.0) {
        st.anchor = None;
    }

    // Add / remove, icon fade-in and launch bounce.
    let mut removed = false;
    for s in st.slots.iter_mut() {
        let goal = if s.leaving { 0.0 } else { 1.0 };
        let next = dm::approach(s.presence, goal, dt, tau(0.09));
        changed |= next != s.presence;
        busy |= next != goal;
        s.presence = next;
        if s.ready && s.fade < 1.0 {
            s.fade = if anim {
                (s.fade + dt / 0.2).min(1.0)
            } else {
                1.0
            };
            changed = true;
            busy |= s.fade < 1.0;
        }
        if let Some(t) = s.bounce {
            // Two bounces; each ends on the shelf, so stopping is seamless.
            if !anim || now.duration_since(t) >= BOUNCE_TIME {
                s.bounce = None;
            } else {
                busy = true;
            }
            changed = true;
        }
    }
    let count = st.slots.len();
    st.slots.retain(|s| !(s.leaving && s.presence <= 0.0));
    removed |= st.slots.len() != count;

    if removed {
        place(st);
    } else if changed || st.hover != old_hover {
        render(st);
    }
    if busy {
        FRAME_MS
    } else if st.hover.is_some() {
        // Hovered but settled: poll for the pointer leaving through a
        // transparent gap; mouse moves switch back to full frame rate.
        POLL_MS
    } else if cfg.dock.auto_hide {
        POLL_MS * 2
    } else {
        0
    }
}

fn tick() {
    if let Some(ms) = with_state(step) {
        set_timer(ms);
    }
}

/// Repaints now and starts animating (icons arrived, items changed...).
fn kick() {
    with_state(|st| {
        st.last_frame = Some(Instant::now());
        render(st);
    });
    set_timer(FRAME_MS);
    tick();
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

pub fn create() {
    let glass_class = super::register_class(GLASS_CLASS, Some(glass_wndproc));
    let g = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            glass_class.as_ptr(),
            os::wide("AquaShell Dock Glass").as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            super::hinstance(),
            std::ptr::null(),
        )
    };
    if g.is_null() {
        log::warn!("could not create the dock glass window - the dock will not be blurred");
    } else {
        super::glass::round_corners(g, true);
    }
    GLASS.with(|s| s.set(g));
    let class = super::register_class(CLASS, Some(wndproc));
    // Owned by the glass window, so it always stays above it.
    let h = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class.as_ptr(),
            os::wide("AquaShell Dock").as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            g,
            std::ptr::null_mut(),
            super::hinstance(),
            std::ptr::null(),
        )
    };
    if h.is_null() {
        log::error!("could not create the dock window");
        return;
    }
    HWND_.with(|s| s.set(h));
    apply_config();
}

/// Rebuilds items and placement from the current configuration.
pub fn apply_config() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    let cfg = config::current();
    let enabled = cfg.dock.enabled;
    with_state(|st| {
        st.enabled = enabled;
        // The edge may have changed: start from a clean app bar state.
        if st.appbar {
            appbar::remove(h);
            st.appbar = false;
        }
        st.lnk_targets.clear();
        if !cfg.dock.auto_hide {
            st.hide_target = false;
            st.hidden = 0.0;
        }
        rebuild(st);
        apply_backdrop(st);
        if enabled && !st.fullscreen {
            show(st);
        } else {
            hide(st);
        }
    });
    unsafe {
        if cfg.dock.show_trash {
            SetTimer(h, TIMER_TRASH, TRASH_MS, None);
            docksys::query_trash_async(h, WM_APP_TRASH);
        } else {
            KillTimer(h, TIMER_TRASH);
        }
    }
    kick();
}

fn show(st: &mut State) {
    if super::lockscreen::is_visible() {
        return;
    }
    unsafe { ShowWindow(hwnd(), SW_SHOWNOACTIVATE) };
    place(st);
}

fn hide(st: &mut State) {
    if st.appbar {
        appbar::remove(hwnd());
        st.appbar = false;
    }
    st.hover = None;
    st.glass_shape = None;
    unsafe {
        ShowWindow(hwnd(), SW_HIDE);
        if !glass_hwnd().is_null() {
            ShowWindow(glass_hwnd(), SW_HIDE);
        }
    }
}

pub fn toggle() {
    with_state(|st| {
        st.enabled = !st.enabled;
        if st.enabled {
            rebuild(st);
            if !st.fullscreen {
                show(st);
            }
        } else {
            hide(st);
        }
    });
    kick();
}

pub fn is_enabled() -> bool {
    STATE.with(|s| s.try_borrow().map(|s| s.enabled).unwrap_or(false))
}

/// Debounced refresh after window changes (cheap to call very often).
pub fn schedule_refresh() {
    let h = hwnd();
    if !h.is_null() {
        unsafe { SetTimer(h, TIMER_REFRESH, 150, None) };
    }
}

/// Repaint (e.g. icons finished loading: fades them in).
pub fn invalidate() {
    if !hwnd().is_null() {
        kick();
    }
}

/// Hides the dock while the lock screen is shown; `reposition` brings it
/// back after unlocking.
pub fn hide_for_lock() {
    unsafe {
        ShowWindow(hwnd(), SW_HIDE);
        if !glass_hwnd().is_null() {
            ShowWindow(glass_hwnd(), SW_HIDE);
        }
    }
}

/// Re-runs placement (display, theme or work-area changes).
pub fn reposition() {
    with_state(|st| {
        apply_backdrop(st);
        if st.enabled && !st.fullscreen {
            show(st);
        }
    });
    kick();
}

/// Explorer restarted and forgot our app bar: register again.
pub fn on_shell_restart() {
    with_state(|st| {
        st.appbar = false;
        st.fullscreen = false;
        if st.enabled {
            show(st);
        }
    });
}

/// Steps out of the way while a fullscreen app (game, video) is in front.
pub fn set_fullscreen(fullscreen: bool) {
    let changed = with_state(|st| std::mem::replace(&mut st.fullscreen, fullscreen) != fullscreen)
        .unwrap_or(false);
    if !changed {
        return;
    }
    if fullscreen {
        with_state(|st| {
            st.hover = None;
            st.glass_shape = None;
        });
        unsafe {
            ShowWindow(hwnd(), SW_HIDE);
            if !glass_hwnd().is_null() {
                ShowWindow(glass_hwnd(), SW_HIDE);
            }
        }
    } else {
        reposition();
    }
}

pub fn destroy() {
    let h = hwnd();
    if h.is_null() {
        return;
    }
    with_state(|st| {
        hide(st);
        st.slots.clear();
        st.surface = None;
        if let Some(r) = st.recents.as_mut() {
            r.save_if_dirty();
        }
    });
    unsafe {
        KillTimer(h, TIMER_FRAME);
        KillTimer(h, TIMER_REFRESH);
        KillTimer(h, TIMER_TRASH);
        DestroyWindow(h);
        let g = glass_hwnd();
        if !g.is_null() {
            DestroyWindow(g);
        }
    }
    TIMER_INTERVAL.with(|t| t.set(0));
    HWND_.with(|s| s.set(std::ptr::null_mut()));
    GLASS.with(|s| s.set(std::ptr::null_mut()));
}

// ---------------------------------------------------------------------------
// Behaviour
// ---------------------------------------------------------------------------

/// Slot index under a client point of the content window.
fn hit_test(x: i32, y: i32) -> Option<usize> {
    STATE.with(|s| {
        let st = s.try_borrow().ok()?;
        let g = st.geo.as_ref()?;
        let (u, v) = g
            .frame
            .to_dock((x + g.win.left) as f32, (y + g.win.top) as f32);
        let layout = current_layout(&st, g);
        let kinds: Vec<SlotKind> = st.slots.iter().map(Slot::kind).collect();
        let i = dm::hit(&layout, &kinds, &g.m, u, v + slide(&st, g))?;
        (!st.slots[i].leaving).then_some(i)
    })
}

fn item_at(index: usize) -> Option<(String, Item)> {
    STATE.with(|s| {
        let st = s.try_borrow().ok()?;
        let slot = st.slots.get(index)?;
        Some((slot.id.clone(), slot.item.clone()?))
    })
}

/// Top-level windows of an app, most recently used first.
fn windows_of(item: &Item) -> Vec<isize> {
    if item.aumid.is_none() {
        if item.exe_key.is_empty() {
            return Vec::new();
        }
        return crate::wm::windows_of(&item.exe_key)
            .iter()
            .map(|w| w.hwnd)
            .collect();
    }
    let windows = crate::wm::windows();
    with_state(|st| {
        windows
            .iter()
            .filter(|w| {
                let app = RunApp {
                    exe_key: w.exe_name.clone(),
                    exe_path: String::new(),
                    aumid: aumid_of(st, w.pid),
                };
                app_matches(&item.exe_key, item.aumid.as_deref(), &app)
            })
            .map(|w| w.hwnd)
            .collect()
    })
    .unwrap_or_default()
}

fn launch(id: &str, item: &Item) {
    log::info!("launching {} ({})", item.name, item.launch);
    let started = match crate::launch::open(&item.launch, item.args.as_deref()) {
        Ok(how) => {
            log::info!("{how}");
            true
        }
        Err(e) => {
            log::warn!("{e}");
            false
        }
    };
    if started {
        with_state(|st| {
            if let Some(s) = st.slots.iter_mut().find(|s| s.id == id) {
                s.bounce = Some(Instant::now());
            }
            let recents = st.recents.get_or_insert_with(Recents::load);
            recents.touch(recent_of(item), dockstate::now());
            recents.save_if_dirty();
        });
        kick();
    } else {
        super::topbar::show_status(format!("Could not open {}", item.name));
    }
}

fn activate(index: usize, new_instance: bool) {
    let Some((id, item)) = item_at(index) else {
        return;
    };
    if item.kind == Kind::Trash {
        os::shell_open("shell:RecycleBinFolder", None);
        return;
    }
    let windows = if new_instance {
        Vec::new()
    } else {
        windows_of(&item)
    };
    if windows.is_empty() {
        launch(&id, &item);
        return;
    }
    // Cycle through the app's windows if it is already focused.
    let fg = crate::wm::foreground().map(|w| w.hwnd);
    let target = if windows.len() > 1 && fg == Some(windows[0]) {
        windows[windows.len() - 1]
    } else {
        windows[0]
    };
    let h = target as HWND;
    unsafe {
        if IsIconic(h) != 0 {
            ShowWindowAsync(h, SW_RESTORE);
        }
        SetForegroundWindow(h);
    }
}

fn quit(item: &Item) {
    for w in windows_of(item) {
        let _ = crate::wm::actions::perform(crate::wm::actions::WmAction::Close, w as HWND);
    }
}

/// A file the item can be revealed as in Explorer.
fn explorer_target(item: &Item) -> Option<String> {
    let l = item.launch.trim();
    if l.to_ascii_lowercase().starts_with("shell:") || l.contains("://") {
        return None;
    }
    if l.contains('\\') || l.contains('/') {
        return std::path::Path::new(l).exists().then(|| l.to_string());
    }
    if l.contains(':') {
        return None; // other URIs
    }
    os::resolve_exe(l).filter(|p| !p.to_ascii_lowercase().contains(r"\windowsapps\"))
}

fn pin(item: &Item) {
    let d = DockItem {
        name: item.name.clone(),
        path: item.launch.clone(),
        args: item.args.clone(),
        icon: None,
    };
    if let Err(e) = super::dockpins::persist(|t| super::dockpins::add_pin(t, &d)) {
        log::warn!("keep in dock failed: {e}");
        super::topbar::show_status(format!("Could not keep {} in the Dock", item.name));
    }
}

fn unpin(item: &Item) {
    let Some(path) = &item.pinned else {
        return;
    };
    if let Err(e) = super::dockpins::persist(|t| super::dockpins::remove_pin(t, path)) {
        log::warn!("remove from dock failed: {e}");
        super::topbar::show_status(format!("Could not remove {} from the Dock", item.name));
    }
}

const CMD_OPEN: u32 = 1;
const CMD_NEW_WINDOW: u32 = 2;
const CMD_REVEAL: u32 = 3;
const CMD_KEEP: u32 = 4;
const CMD_REMOVE: u32 = 5;
const CMD_QUIT: u32 = 6;
const CMD_EMPTY_TRASH: u32 = 7;

fn context_menu(index: usize) {
    let Some((_, item)) = item_at(index) else {
        return;
    };
    let mut entries = Vec::new();
    if item.kind == Kind::Trash {
        let full = with_state(|st| st.trash_full).unwrap_or(false);
        entries.push(MenuEntry::item(CMD_OPEN, "Open"));
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::enabled(
            CMD_EMPTY_TRASH,
            "Empty Recycle Bin",
            full,
        ));
    } else {
        let running = item.running;
        if running {
            entries.push(MenuEntry::item(CMD_NEW_WINDOW, "New Window"));
        } else {
            entries.push(MenuEntry::item(CMD_OPEN, "Open"));
        }
        let reveal = explorer_target(&item);
        if reveal.is_some() {
            entries.push(MenuEntry::item(CMD_REVEAL, "Show in Explorer"));
        }
        entries.push(MenuEntry::Separator);
        if item.pinned.is_some() {
            entries.push(MenuEntry::item(CMD_REMOVE, "Remove from Dock"));
        } else {
            entries.push(MenuEntry::item(CMD_KEEP, "Keep in Dock"));
        }
        if running {
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::item(CMD_QUIT, "Quit"));
        }
    }
    // Anchor the menu next to the icon, on the open side of the dock.
    let anchor = with_state(|st| {
        let g = st.geo.clone()?;
        let layout = current_layout(st, &g);
        let r = layout.slots.get(index)?.offset_v(-slide(st, &g));
        let (x, y, w, h) = g.frame.to_screen(DRect {
            v: 0.0,
            lv: r.end_v(),
            ..r
        });
        let gap = g.px(10.0);
        let half_menu = g.px(100.0);
        Some(match g.frame.side {
            Side::Bottom => ((x + w / 2.0 - half_menu) as i32, (y - gap) as i32, true),
            Side::Top => (
                (x + w / 2.0 - half_menu) as i32,
                (y + h + gap) as i32,
                false,
            ),
            Side::Left => ((x + w + gap) as i32, y as i32, false),
            Side::Right => (
                (x - gap - 2.0 * half_menu - g.px(20.0)) as i32,
                y as i32,
                false,
            ),
        })
    })
    .flatten();
    let Some((px, py, up)) = anchor else {
        return;
    };
    with_state(|st| {
        st.menu_open = true;
        st.hover = None;
    });
    kick();
    let choice = popover::popup(&entries, px, py, up);
    with_state(|st| {
        st.menu_open = false;
        st.last_inside = Some(Instant::now());
    });
    match choice {
        Some(CMD_OPEN) => activate(index, false),
        Some(CMD_NEW_WINDOW) => activate(index, true),
        Some(CMD_REVEAL) => {
            if let Some(p) = explorer_target(&item) {
                os::shell_open("explorer.exe", Some(&format!("/select,\"{p}\"")));
            }
        }
        Some(CMD_KEEP) => pin(&item),
        Some(CMD_REMOVE) => unpin(&item),
        Some(CMD_QUIT) => quit(&item),
        Some(CMD_EMPTY_TRASH) => docksys::empty_trash_async(hwnd(), WM_APP_TRASH),
        _ => {}
    }
    kick();
}

fn on_refresh(h: HWND) {
    unsafe { KillTimer(h, TIMER_REFRESH) };
    with_state(|st| {
        if !st.enabled {
            return;
        }
        let resized = rebuild(st);
        if st.fullscreen {
            return;
        }
        if resized {
            place(st);
        }
    });
    kick();
}

fn on_trash(full: bool) {
    let changed =
        with_state(|st| std::mem::replace(&mut st.trash_full, full) != full).unwrap_or(false);
    if changed {
        schedule_refresh();
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("dock", None, || match msg {
        WM_PAINT => {
            // Layered window: drawn with UpdateLayeredWindow only.
            super::paint_with(h, |_| {});
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_MOUSEACTIVATE => Some(MA_NOACTIVATE as LRESULT),
        WM_MOUSEMOVE => {
            // The frame timer samples the pointer; just make sure it runs.
            set_timer(FRAME_MS);
            Some(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            if let Some(i) = hit_test(x, y) {
                activate(i, false);
            }
            Some(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            if let Some(i) = hit_test(x, y) {
                context_menu(i);
            }
            Some(0)
        }
        WM_TIMER if wparam == TIMER_FRAME => {
            tick();
            Some(0)
        }
        WM_TIMER if wparam == TIMER_REFRESH => {
            on_refresh(h);
            Some(0)
        }
        WM_TIMER if wparam == TIMER_TRASH => {
            docksys::query_trash_async(h, WM_APP_TRASH);
            Some(0)
        }
        WM_APP_TRASH => {
            on_trash(wparam != 0);
            Some(0)
        }
        WM_DPICHANGED => {
            // The dock places itself; ignore the suggested rectangle.
            reposition();
            Some(0)
        }
        WM_APPBAR => {
            if wparam == appbar::ABN_FULLSCREENAPP {
                set_fullscreen(lparam != 0);
            }
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}

/// The blur carrier: paints nothing (fully transparent, so only the DWM
/// backdrop shows) and never takes input.
unsafe extern "system" fn glass_wndproc(
    h: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    crate::safety::guard("dock glass", None, || match msg {
        WM_PAINT => {
            super::paint_with(h, |_| {});
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_MOUSEACTIVATE => Some(MA_NOACTIVATE as LRESULT),
        WM_NCHITTEST => Some(HTTRANSPARENT as LRESULT),
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> Option<Item> {
        Some(Item {
            kind: Kind::App,
            name: name.into(),
            launch: format!("{name}.exe"),
            args: None,
            exe_key: format!("{name}.exe"),
            aumid: None,
            icon: String::new(),
            pinned: None,
            running: false,
        })
    }

    fn ids(slots: &[Slot]) -> Vec<&str> {
        slots.iter().map(|s| s.id.as_str()).collect()
    }

    #[test]
    fn exe_keys() {
        assert_eq!(exe_key_for("explorer.exe"), "explorer.exe");
        assert_eq!(exe_key_for(r"C:\Apps\Code.exe"), "code.exe");
        assert_eq!(exe_key_for("wt.exe"), "windowsterminal.exe");
        assert_eq!(exe_key_for("ms-settings:"), "systemsettings.exe");
        assert_eq!(exe_key_for("https://example.com"), "");
        assert_eq!(exe_key_for("notepad"), "notepad.exe");
        assert_eq!(exe_key_for(r"shell:AppsFolder\X!App"), "");
    }

    #[test]
    fn aumid_paths() {
        assert_eq!(
            aumid_from_launch(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
                .as_deref(),
            Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
        );
        assert_eq!(
            aumid_from_launch(r"SHELL:APPSFOLDER\x").as_deref(),
            Some("x")
        );
        assert_eq!(aumid_from_launch("notepad.exe"), None);
        assert_eq!(aumid_from_launch(r"shell:AppsFolder\"), None);
    }

    #[test]
    fn matching() {
        let run = RunApp {
            exe_key: "calc.exe".into(),
            exe_path: String::new(),
            aumid: Some("Calc!App".into()),
        };
        assert!(app_matches("", Some("calc!app"), &run));
        assert!(app_matches("calc.exe", None, &run));
        assert!(!app_matches("calc.exe", Some("Other!App"), &run));
        assert!(!app_matches("", None, &run));
    }

    #[test]
    fn merge_keeps_state_and_ghosts_in_place() {
        let mut old = merge(
            Vec::new(),
            vec![
                ("a".into(), app("a")),
                ("b".into(), app("b")),
                ("c".into(), app("c")),
            ],
            false,
        );
        assert!(old.iter().all(|s| s.presence == 1.0));
        old[0].scale = 1.5;
        let new = merge(
            old,
            vec![
                ("a".into(), app("a")),
                ("c".into(), app("c")),
                ("d".into(), app("d")),
            ],
            true,
        );
        assert_eq!(ids(&new), ["a", "b", "c", "d"]);
        assert_eq!(new[0].scale, 1.5);
        assert!(new[1].leaving);
        assert_eq!(new[3].presence, 0.0);
        assert!(!new[3].leaving);
        // Without animation removed slots disappear at once.
        let new = merge(new, vec![("d".into(), app("d"))], false);
        assert_eq!(ids(&new), ["d"]);
    }

    #[test]
    fn knockout_clears_only_the_shape() {
        let mut c = Canvas::new(40, 40);
        c.fill_rrect(0.0, 0.0, 40.0, 40.0, 0.0, Rgba::BLACK.alpha(0.5));
        knockout(&mut c, 10.0, 10.0, 20.0, 20.0, 6.0);
        assert_eq!(c.px[20 * 40 + 20], 0, "center is cleared");
        assert_eq!(c.px[2 * 40 + 2] >> 24, 128, "outside is kept");
        // Rounded corner: the very corner of the box keeps some shadow.
        assert!(c.px[10 * 40 + 10] >> 24 > 0);
    }

    #[test]
    fn merge_revives_leaving_slot() {
        let old = merge(Vec::new(), vec![("a".into(), app("a"))], false);
        let gone = merge(old, Vec::new(), true);
        assert!(gone[0].leaving);
        let back = merge(gone, vec![("a".into(), app("a"))], true);
        assert!(!back[0].leaving);
        assert_eq!(back.len(), 1);
    }
}
