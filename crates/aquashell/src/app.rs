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

//! Application core: the hidden core window, the message loop, command
//! dispatch (hotkeys, IPC, menus), live config reload and safe shutdown.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use aquashell_ipc::{err_reply, ok_reply, Command};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    PostMessageW, PostQuitMessage, RegisterWindowMessageW, SetTimer, TranslateMessage, MSG,
    SPI_SETDESKWALLPAPER, SPI_SETWORKAREA, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_ENDSESSION, WM_HOTKEY, WM_QUERYENDSESSION, WM_SETTINGCHANGE, WM_TIMER, WS_EX_TOOLWINDOW,
    WS_POPUP,
};

use crate::apps::WM_APP_CATALOG;
use crate::config::{self, Config, Reload};
use crate::hotkeys::{self, HotkeyAction};
use crate::ipc::{self, WM_APP_IPC};
use crate::os::{self, wide};
use crate::startmenu::{self, WM_APP_START};
use crate::ui::icons::WM_APP_ICONS;
use crate::ui::{self, about, dock, finder, launcher, topbar, HwndSlot};
use crate::wm::{self, actions, rules};

const CLASS: &str = "AquaShell.Core";
const TIMER_CONFIG: usize = 10;
const TIMER_SHELL_RESTART: usize = 11;
const TIMER_LAYOUT: usize = 12;

thread_local! {
    static CORE: HwndSlot = const { HwndSlot::new() };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    static SHUT_DOWN: Cell<bool> = const { Cell::new(false) };
}

pub fn core_hwnd() -> HWND {
    CORE.with(|c| c.get())
}

/// Set by `aquashell --setup`: open the setup wizard after start.
pub static FORCE_SETUP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set by `aquashell --settings` when no instance is running yet.
pub static FORCE_SETTINGS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// Set by `aquashell --lock` when no instance is running yet.
pub static FORCE_LOCK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Creates everything, runs the message loop, cleans up. Returns the exit code.
pub fn run(config_path: PathBuf) -> i32 {
    // Shell APIs (AppsFolder, icons, ShellExecute) expect an STA thread.
    unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as _) };
    let cfg = config::init(config_path);
    crate::logger::set_level(cfg.log_level());
    log::info!(
        "AquaShell {} on {}",
        env!("CARGO_PKG_VERSION"),
        os::os_label()
    );
    log::info!("config: {}", config::path().display());

    let class = ui::register_class(CLASS, Some(core_wndproc));
    let core = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            wide("AquaShell Core").as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            ui::hinstance(),
            std::ptr::null(),
        )
    };
    if core.is_null() {
        log::error!("could not create the core window");
        return 1;
    }
    CORE.with(|c| c.set(core));
    crate::safety::CORE_HWND.store(core as isize, Ordering::SeqCst);
    TASKBAR_CREATED
        .with(|t| t.set(unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) }));

    ui::refresh_theme();
    log::info!("glass: {}", ui::glass::backend(ui::theme().blur));
    // Started by Windows as this user's shell (no Explorer)?
    let as_shell =
        cfg.general.mode == "replace_shell" && !aquashell_ipc::shell::explorer_shell_running();
    let first_in_session = as_shell && crate::session::first_start_in_session();
    // At sign-in the login screen comes first, before anything else is
    // created, so the desktop is never shown unlocked.
    let boot_lock = first_in_session && cfg.general.show_login_screen_on_boot;
    if boot_lock {
        log::info!("showing the login screen");
        ui::lockscreen::show_boot();
    } else if FORCE_LOCK.load(Ordering::SeqCst) {
        log::info!("showing the lock screen");
        ui::lockscreen::show();
    }
    crate::apps::refresh();
    wm::scan();
    wm::install_hooks();
    apply_taskbar(&cfg);
    topbar::create();
    dock::create();
    launcher::create();
    finder::create();
    register_hotkeys(&cfg);
    startmenu::apply_config(&cfg);
    crate::wallpaper::apply_config(&cfg, true);
    crate::shellmode::startup_check(&cfg);
    ipc::start();
    // AQUASHELL_FORCE_DESKTOP=1 shows the shell-mode desktop next to
    // Explorer (for testing the desktop menu without replacing the shell).
    if !aquashell_ipc::shell::explorer_shell_running()
        || std::env::var_os("AQUASHELL_FORCE_DESKTOP").is_some()
    {
        // Running as the shell (or Explorer is gone): own the desktop and
        // let the watchdog hand the session back to Explorer on a crash.
        crate::safety::spawn_watchdog();
        ui::desktop::create();
    }
    if first_in_session {
        crate::session::signal_shell_ready();
        crate::session::run_startup_apps();
    }
    if boot_lock || FORCE_LOCK.load(Ordering::SeqCst) {
        // Already shown above.
    } else if !cfg.general.setup_done || FORCE_SETUP.load(Ordering::SeqCst) {
        ui::setup::show();
    } else if FORCE_SETTINGS.load(Ordering::SeqCst) {
        ui::settings::show();
    }
    unsafe {
        SetTimer(core, TIMER_CONFIG, 1000, None);
        SetTimer(
            core,
            crate::gaming::TIMER_GAMING,
            crate::gaming::INTERVAL_MS,
            None,
        );
        // The work area settles shortly after the taskbar/app bars change.
        SetTimer(core, TIMER_LAYOUT, 800, None);
    }
    log::info!(
        "AquaShell is running - press your safe-exit hotkey or use 'aquashellctl quit' to exit"
    );

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r == 0 || r == -1 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    shutdown();
    0
}

/// Full, idempotent cleanup. Everything AquaShell changed is put back.
pub fn shutdown() {
    if SHUT_DOWN.with(|s| s.replace(true)) {
        return;
    }
    log::info!("shutting down");
    crate::gaming::shutdown();
    startmenu::shutdown();
    let core = core_hwnd();
    hotkeys::unregister_all(core);
    wm::uninstall_hooks();
    wm::reset_styles();
    launcher::hide();
    finder::hide();
    about::hide();
    ui::setup::hide();
    dock::destroy();
    topbar::destroy();
    crate::taskbar::restore();
    // Give up the shell window first, so a restarted Explorer becomes the
    // shell again instead of opening a folder window.
    ui::desktop::destroy();
    crate::shellmode::on_exit();
    log::info!("goodbye");
    log::logger().flush();
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

fn apply_taskbar(cfg: &Config) {
    crate::taskbar::apply(wants_hidden_taskbar(cfg));
}

/// Explorer started as the app host in shell mode never shows its taskbar.
fn wants_hidden_taskbar(cfg: &Config) -> bool {
    cfg.general.hide_taskbar || crate::launch::app_host_started()
}

fn register_hotkeys(cfg: &Config) {
    let warnings = hotkeys::register_all(core_hwnd(), cfg);
    if let Some(first) = warnings.first() {
        topbar::show_status(first.clone());
    }
}

fn apply_runtime(cfg: &Config) {
    crate::logger::set_level(cfg.log_level());
    ui::refresh_theme();
    ui::icons::clear_cache();
    apply_taskbar(cfg);
    register_hotkeys(cfg);
    startmenu::apply_config(cfg);
    crate::wallpaper::apply_config(cfg, false);
    crate::shellmode::sync(cfg);
    wm::rescan();
    topbar::apply_config();
    dock::apply_config();
    finder::refresh_theme();
    ui::settings::on_config_changed();
    launcher::refresh_theme();
    unsafe { SetTimer(core_hwnd(), TIMER_LAYOUT, 800, None) };
}

/// Reloads `aquashell.toml`. With `force` it reloads even if unchanged.
pub fn reload_config(force: bool) {
    match config::reload(force) {
        Reload::Unchanged => {}
        Reload::Applied(cfg) => {
            log::info!("configuration reloaded");
            apply_runtime(&cfg);
            topbar::show_status("Configuration reloaded");
        }
        Reload::Failed(e) => {
            log::error!("config error (keeping previous configuration): {e}");
            let first = e.lines().next().unwrap_or("invalid file").to_string();
            topbar::show_status(format!("Config error: {first}"));
        }
    }
}

pub fn open_config() {
    let path = config::path();
    let p = path.to_string_lossy().to_string();
    if !os::shell_open(&p, None) {
        // No program associated with .toml: fall back to Notepad.
        os::shell_open("notepad.exe", Some(&format!("\"{p}\"")));
    }
}

pub fn request_exit() {
    unsafe { PostMessageW(core_hwnd(), WM_CLOSE, 0, 0) };
}

/// Splits `program args...` (the program may be quoted).
pub fn split_command(cmdline: &str) -> (String, Option<String>) {
    let s = cmdline.trim();
    let (prog, rest) = if let Some(stripped) = s.strip_prefix('"') {
        match stripped.find('"') {
            Some(end) => (&stripped[..end], &stripped[end + 1..]),
            None => (stripped, ""),
        }
    } else {
        match s.find(char::is_whitespace) {
            Some(i) => (&s[..i], &s[i..]),
            None => (s, ""),
        }
    };
    let rest = rest.trim();
    (
        prog.to_string(),
        (!rest.is_empty()).then(|| rest.to_string()),
    )
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

fn window_action(action: actions::WmAction) -> Result<(), String> {
    let target = wm::foreground().ok_or("no managed window is focused")?;
    actions::perform(action, target.handle())
}

pub fn run_hotkey(action: HotkeyAction) {
    log::debug!("hotkey: {action:?}");
    // While the lock screen is up only the anti-brick hotkeys work.
    if ui::lockscreen::is_visible()
        && !matches!(
            action,
            HotkeyAction::RestoreExplorer
                | HotkeyAction::SafeExit
                | HotkeyAction::Command(Command::EmergencyRestore)
        )
    {
        return;
    }
    match action {
        HotkeyAction::Launcher => launcher::toggle(),
        HotkeyAction::Finder => finder::toggle(),
        HotkeyAction::Window(a) => {
            if let Err(e) = window_action(a) {
                topbar::show_status(format!("{}: {e}", a.label()));
            }
        }
        HotkeyAction::ToggleDock => dock::toggle(),
        HotkeyAction::ToggleTopbar => topbar::toggle(),
        HotkeyAction::ToggleStartMenu => startmenu::set_active(!startmenu::is_active()),
        HotkeyAction::ReloadConfig => reload_config(true),
        HotkeyAction::SafeExit => request_exit(),
        HotkeyAction::RestoreExplorer => {
            log::warn!("emergency hotkey: restoring Explorer as the shell");
            match crate::shellmode::command("restore-explorer") {
                Ok(msg) => log::info!("{}", msg.replace('\n', "; ")),
                Err(e) => log::warn!("restore explorer: {e}"),
            }
            request_exit();
        }
        HotkeyAction::Command(c) => {
            let reply = handle_command(c, "");
            if let Some(err) = reply.strip_prefix("error: ") {
                topbar::show_status(format!("{c}: {}", err.trim()));
            }
        }
        HotkeyAction::Exec(cmdline) => {
            let (prog, args) = split_command(&cmdline);
            if crate::launch::open(&prog, args.as_deref()).is_err() {
                topbar::show_status(format!("Could not start {prog}"));
            }
        }
        HotkeyAction::Open(target) => {
            if crate::launch::open(&target, None).is_err() {
                topbar::show_status(format!("Could not open {target}"));
            }
        }
    }
}

fn describe(w: &wm::WinInfo) -> String {
    format!(
        "{:#x}\t{}\t{}",
        w.hwnd,
        if w.exe_name.is_empty() {
            "?"
        } else {
            &w.exe_name
        },
        w.title
    )
}

fn start_menu_state() -> &'static str {
    if startmenu::is_active() {
        "intercepted (the Windows key opens the Applications Finder)"
    } else {
        "native"
    }
}

/// Executes a command (IPC or `[[bind]]`) on the UI thread and builds the reply.
fn handle_command(cmd: Command, arg: &str) -> String {
    use actions::WmAction as A;
    let window = |a: A| match window_action(a) {
        Ok(()) => ok_reply(""),
        Err(e) => err_reply(&e),
    };
    match cmd {
        Command::Ping => ok_reply("pong"),
        Command::Version => ok_reply(&format!(
            "aquashell {} ({}, {})",
            env!("CARGO_PKG_VERSION"),
            os::os_label(),
            ui::glass::backend(ui::theme().blur)
        )),
        Command::List => {
            let lines: Vec<String> = wm::windows().iter().map(describe).collect();
            ok_reply(&lines.join("\n"))
        }
        Command::Focused => match wm::foreground() {
            Some(w) => ok_reply(&format!(
                "hwnd:  {:#x}\npid:   {}\napp:   {}\nexe:   {}\nclass: {}\ntitle: {}",
                w.hwnd,
                w.pid,
                w.app_name(),
                w.exe_path
                    .as_deref()
                    .unwrap_or("(access denied - elevated?)"),
                w.class,
                w.title
            )),
            None => err_reply("no managed window is focused"),
        },
        Command::Center => window(A::Center),
        Command::SnapLeft => window(A::SnapLeft),
        Command::SnapRight => window(A::SnapRight),
        Command::Fill => window(A::Fill),
        Command::Restore => window(A::Restore),
        Command::Minimize => window(A::Minimize),
        Command::Close => window(A::Close),
        Command::Launcher => {
            launcher::toggle();
            ok_reply("")
        }
        Command::Finder => {
            finder::toggle();
            ok_reply("")
        }
        Command::About => {
            about::show();
            ok_reply("")
        }
        Command::ToggleDock => {
            dock::toggle();
            ok_reply(if dock::is_enabled() {
                "dock shown"
            } else {
                "dock hidden"
            })
        }
        Command::ToggleTopbar => {
            topbar::toggle();
            ok_reply(if topbar::is_enabled() {
                "top bar shown"
            } else {
                "top bar hidden"
            })
        }
        Command::Reload => match config::reload(true) {
            Reload::Applied(cfg) => {
                apply_runtime(&cfg);
                topbar::show_status("Configuration reloaded");
                ok_reply("configuration reloaded")
            }
            Reload::Failed(e) => {
                err_reply(&format!("config error (previous configuration kept): {e}"))
            }
            Reload::Unchanged => ok_reply("configuration unchanged"),
        },
        Command::RestoreTaskbar => {
            crate::taskbar::emergency_restore();
            ok_reply("taskbar restored")
        }
        Command::StartMenu => ok_reply(&format!("start menu: {}", start_menu_state())),
        Command::StartMenuNative => {
            startmenu::set_active(false);
            ok_reply("native Windows Start menu restored")
        }
        Command::StartMenuIntercept => {
            startmenu::set_active(true);
            ok_reply("the Windows key now opens the Applications Finder")
        }
        Command::ControlCenter => {
            crate::ui::controlcenter::toggle();
            ok_reply("")
        }
        Command::Wifi => ok_reply(&crate::sys::wifi::describe()),
        Command::Bluetooth => ok_reply(&crate::sys::bluetooth::describe()),
        Command::EmergencyRestore => {
            startmenu::set_active(false);
            crate::taskbar::emergency_restore();
            topbar::show_status("Taskbar and Start menu restored");
            ok_reply("taskbar, work area and native Start menu restored")
        }
        Command::Wallpaper => wallpaper_command(arg),
        Command::Setup => {
            ui::setup::show();
            ok_reply("")
        }
        Command::Settings => {
            ui::settings::show();
            ok_reply("")
        }
        Command::Gaming => match crate::gaming::command(arg) {
            Ok(msg) => ok_reply(&msg),
            Err(e) => err_reply(&e),
        },
        Command::LockPin => match ui::lockscreen::pin_command(arg) {
            Ok(msg) => ok_reply(&msg),
            Err(e) => err_reply(&e),
        },
        Command::Lock => {
            ui::lockscreen::show();
            ok_reply("")
        }
        Command::Power => match crate::sys::power::PowerAction::parse(arg) {
            Some(action) => {
                ui::confirm::show(action);
                ok_reply("")
            }
            None => err_reply("use: power restart | shutdown | logout"),
        },
        Command::Open => {
            if arg.trim().is_empty() {
                return err_reply("use: open <program, shortcut, AppUserModelID, file or URL>");
            }
            // A path with spaces may arrive unquoted: take it whole.
            let whole = arg.trim().trim_matches('"');
            let (target, args) = if std::path::Path::new(whole).exists() {
                (whole.to_string(), None)
            } else {
                split_command(arg.trim())
            };
            match crate::launch::open(&target, args.as_deref()) {
                Ok(how) => ok_reply(&how),
                Err(e) => err_reply(&e),
            }
        }
        Command::Shell => match crate::shellmode::command(arg) {
            Ok(msg) => ok_reply(&msg),
            Err(e) => err_reply(&e),
        },
        Command::Quit => {
            request_exit();
            ok_reply("bye")
        }
    }
}

fn wallpaper_command(arg: &str) -> String {
    let (sub, rest) = arg.split_once(char::is_whitespace).unwrap_or((arg, ""));
    let result = match sub.to_ascii_lowercase().as_str() {
        "" | "status" => return ok_reply(&crate::wallpaper::status()),
        "set" | "image" if !rest.trim().is_empty() => {
            crate::wallpaper::choose_image_path(rest).map(|_| "wallpaper image set")
        }
        "engine" if !rest.trim().is_empty() => {
            crate::wallpaper::choose_engine_project(rest).map(|_| "Wallpaper Engine scene loaded")
        }
        "clear" => crate::wallpaper::clear().map(|_| "keeping the current Windows wallpaper"),
        _ => Err(
            "usage: wallpaper set <image> | engine <project.json or workshop id> | clear | status"
                .to_string(),
        ),
    };
    match result {
        Ok(msg) => ok_reply(msg),
        Err(e) => err_reply(&e),
    }
}

fn on_shell_restart() {
    log::warn!("Explorer restarted - re-applying taskbar and app bar state");
    unsafe { KillTimer(core_hwnd(), TIMER_SHELL_RESTART) };
    if wants_hidden_taskbar(&config::current()) {
        crate::taskbar::hide();
    }
    topbar::on_shell_restart();
    dock::on_shell_restart();
}

fn setting_name(lparam: LPARAM) -> String {
    if lparam == 0 {
        return String::new();
    }
    let ptr = lparam as *const u16;
    let mut buf = Vec::new();
    for i in 0..64 {
        let c = unsafe { *ptr.add(i) };
        if c == 0 {
            break;
        }
        buf.push(c);
    }
    String::from_utf16_lossy(&buf)
}

unsafe extern "system" fn core_wndproc(
    h: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = TASKBAR_CREATED.with(|t| t.get());
    crate::safety::guard("core window", None, || match msg {
        WM_HOTKEY => {
            if let Some(action) = hotkeys::action_for(wparam as i32) {
                run_hotkey(action);
            }
            Some(0)
        }
        WM_TIMER => {
            match wparam {
                actions::TIMER_ANIM => actions::tick(),
                rules::TIMER_RULES => rules::tick(),
                TIMER_CONFIG => reload_config(false),
                crate::gaming::TIMER_GAMING => crate::gaming::tick(),
                TIMER_SHELL_RESTART => on_shell_restart(),
                TIMER_LAYOUT => {
                    KillTimer(h, TIMER_LAYOUT);
                    crate::taskbar::hide_windows();
                    topbar::reposition();
                    dock::reposition();
                    crate::workarea::enforce();
                }
                _ => {}
            }
            Some(0)
        }
        WM_APP_IPC => {
            for req in ipc::drain() {
                let reply =
                    crate::safety::guard("ipc command", err_reply("internal error"), || {
                        handle_command(req.command, &req.arg)
                    });
                let _ = req.reply.send(reply);
            }
            Some(0)
        }
        WM_APP_START => {
            finder::toggle();
            Some(0)
        }
        WM_APP_ICONS => {
            dock::invalidate();
            finder::on_icons_ready();
            launcher::refresh_theme();
            Some(0)
        }
        crate::wallpaper::WM_APP_WALLPAPER => {
            // New wallpaper colors: re-tint every glass surface.
            ui::refresh_theme();
            ui::invalidate_all();
            Some(0)
        }
        crate::launch::WM_APP_HOST => {
            crate::launch::on_host_request(lparam);
            Some(0)
        }
        WM_APP_CATALOG => {
            finder::on_catalog_changed();
            launcher::on_catalog_changed();
            dock::schedule_refresh();
            Some(0)
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            // Resolution or scale changed: lay everything out again.
            SetTimer(h, TIMER_LAYOUT, 500, None);
            Some(0)
        }
        WM_SETTINGCHANGE => {
            if wparam == SPI_SETWORKAREA as usize {
                // Explorer may re-show the taskbar when the work area changes.
                SetTimer(h, TIMER_LAYOUT, 300, None);
            }
            if wparam == SPI_SETDESKWALLPAPER as usize {
                crate::gaming::wallpaper_changed();
            }
            if setting_name(lparam) == "ImmersiveColorSet" {
                ui::refresh_theme();
                ui::icons::clear_cache();
                ui::invalidate_all();
            }
            Some(0)
        }
        WM_QUERYENDSESSION => Some(1),
        WM_ENDSESSION => {
            if wparam != 0 {
                // Windows is logging off / shutting down: clean up right now.
                shutdown();
            }
            Some(0)
        }
        WM_CLOSE => {
            DestroyWindow(h);
            Some(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            Some(0)
        }
        m if m != 0 && m == taskbar_created => {
            // Explorer (re)started: wait for it to settle, then re-apply.
            SetTimer(h, TIMER_SHELL_RESTART, 1500, None);
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_split() {
        assert_eq!(split_command("wt.exe"), ("wt.exe".into(), None));
        assert_eq!(
            split_command("wt.exe -d C:\\"),
            ("wt.exe".into(), Some("-d C:\\".into()))
        );
        assert_eq!(
            split_command("\"C:\\Program Files\\App\\app.exe\" --flag"),
            (
                "C:\\Program Files\\App\\app.exe".into(),
                Some("--flag".into())
            )
        );
    }
}
