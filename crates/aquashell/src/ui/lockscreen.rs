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

//! The AquaShell lock screen (`aquashell --lock`, `aquashellctl lock`, and
//! optionally when AquaShell starts as the shell).
//!
//! A full-screen window over every monitor: the blurred wallpaper, a large
//! clock and date, the account's avatar and name, and a password field
//! checked on a worker thread (see [`crate::auth`]). Sleep, Restart and Shut
//! Down sit at the bottom.
//!
//! How it unlocks is set by `[lockscreen] unlock_mode` (see
//! [`unlock_method`]): the Windows password, the AquaShell PIN (a salted
//! hash, see [`crate::passcode`]) or a single click after Windows has
//! signed the user in.
//!
//! Two buttons are always offered under the field:
//! - "Sign in with Windows Hello" opens the native Windows security dialog
//!   (PIN, fingerprint, face) and checks the result (see [`crate::hello`]).
//! - "Use Windows Lock Screen" locks Windows (`LockWorkStation`); when
//!   Windows reports the session unlocked again (`WTS_SESSION_UNLOCK`), this
//!   screen unlocks too.
//!
//! This is a privacy screen in front of the desktop, not a replacement for
//! the Windows lock: Ctrl+Alt+Del still reaches Windows, and Win+L keeps
//! using the real Windows lock.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetForegroundWindow, GetSystemMetrics, IsWindowVisible,
    KillTimer, PostMessageW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, HWND_TOPMOST,
    SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SWP_SHOWWINDOW, SW_HIDE, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::canvas::{Align, Bitmap, Canvas, Rgba};
use super::{dpi, kit, point_from_lparam, Font, HwndSlot};
use crate::i18n::{is_german, pick};
use crate::os;
use crate::sys::power::{self, PowerAction};

const CLASS: &str = "AquaShell.Lock";
const TIMER_TICK: usize = 1;
/// Posted by the worker thread: wparam 1 = password accepted.
const WM_APP_LOGON: u32 = 0x8000 + 41;
/// Posted by the Windows Hello thread: wparam = [`crate::hello::Outcome`].
const WM_APP_HELLO: u32 = 0x8000 + 44;
const TIMER_HELLO: usize = 2;
/// Wrong AquaShell PINs before a pause.
const PIN_TRIES: u32 = 5;
const PIN_PAUSE_S: u64 = 30;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_UNLOCK: usize = 0x8;
/// Size of the blurred wallpaper copy (scaled up when drawn).
const BG_W: u32 = 320;
const BG_H: u32 = 180;

/// What the field asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    /// No secret: a click or Enter unlocks.
    Click,
    /// The Windows password.
    Password,
    /// The AquaShell PIN.
    Pin,
    /// Choosing a new AquaShell PIN, first entry.
    NewPin,
    /// Choosing a new AquaShell PIN, confirmation.
    ConfirmPin,
}

/// How the screen unlocks for `[lockscreen] unlock_mode`. `boot` is the
/// login screen at sign-in, where Windows has already checked the user.
pub fn unlock_method(
    mode: &str,
    boot: bool,
    pin_set: bool,
    require_on_boot: bool,
    require_on_lock: bool,
) -> Method {
    match mode {
        "pin_or_click" if pin_set => Method::Pin,
        "pin_or_click" => Method::Click,
        "auto_or_pin" if boot => Method::Click,
        "auto_or_pin" if pin_set => Method::Pin,
        "auto_or_pin" => Method::Password,
        _ if boot && !require_on_boot => Method::Click,
        _ if !boot && !require_on_lock => Method::Click,
        _ => Method::Password,
    }
}

fn method_for(boot: bool) -> Method {
    let cfg = crate::config::current();
    unlock_method(
        &cfg.lockscreen.unlock_mode,
        boot,
        crate::passcode::is_set(&cfg.lockscreen.pin_hash),
        cfg.general.require_password_on_boot,
        cfg.general.require_password_on_lock,
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Field,
    Submit,
    Hello,
    Cancel,
    WindowsSignIn,
    Sleep,
    Restart,
    ShutDown,
    Credit,
    Coffee,
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static HITS: RefCell<Vec<(Hit, RECT)>> = const { RefCell::new(Vec::new()) };
    static HOVER: Cell<Option<Hit>> = const { Cell::new(None) };
    /// Typed password (UTF-16), wiped after every attempt.
    static PASSWORD: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
    static CHECKING: Cell<bool> = const { Cell::new(false) };
    /// Time of the last rejected password (shake + message).
    static REJECTED: Cell<Option<Instant>> = const { Cell::new(None) };
    static BACKGROUND: RefCell<Option<Bitmap>> = const { RefCell::new(None) };
    static LAST_MINUTE: Cell<u16> = const { Cell::new(u16::MAX) };
    static LAST_CAPS: Cell<bool> = const { Cell::new(false) };
    static METHOD: Cell<Method> = const { Cell::new(Method::Password) };
    /// The first entry while choosing a new PIN.
    static NEW_PIN: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
    /// Wrong PINs in a row, and the end of the pause after too many.
    static PIN_FAILS: Cell<u32> = const { Cell::new(0) };
    static PIN_PAUSE: Cell<Option<Instant>> = const { Cell::new(None) };
    /// The Windows Hello dialog is open.
    static HELLO_OPEN: Cell<bool> = const { Cell::new(false) };
    /// The message under the field and when it appeared.
    static NOTE: Cell<Option<(&'static str, Instant)>> = const { Cell::new(None) };
    /// This PC signs Microsoft accounts in with Windows Hello only.
    static PASSWORDLESS: Cell<bool> = const { Cell::new(false) };
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

pub fn is_visible() -> bool {
    let h = hwnd();
    !h.is_null() && unsafe { IsWindowVisible(h) } != 0
}

/// The signed-in account's name.
fn user_name() -> String {
    crate::auth::sam_name()
}

/// Two-letter initials for the avatar.
pub fn initials(name: &str) -> String {
    let parts: Vec<&str> = name
        .split(|c: char| c.is_whitespace() || c == '.' || c == '_' || c == '-')
        .filter(|p| !p.is_empty())
        .collect();
    let mut out = String::new();
    for p in parts.iter().take(2) {
        if let Some(c) = p.chars().next() {
            out.extend(c.to_uppercase());
        }
    }
    if out.is_empty() {
        out.push('?');
    }
    out
}

/// "Wednesday, 2 December" / "Mittwoch, 2. Dezember".
pub fn date_line(t: &crate::clock::LocalTime, german: bool) -> String {
    const DAYS_EN: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const DAYS_DE: [&str; 7] = [
        "Sonntag",
        "Montag",
        "Dienstag",
        "Mittwoch",
        "Donnerstag",
        "Freitag",
        "Samstag",
    ];
    const MONTHS_EN: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const MONTHS_DE: [&str; 12] = [
        "Januar",
        "Februar",
        "März",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
    ];
    let wd = (t.weekday % 7) as usize;
    let m = (t.month.clamp(1, 12) - 1) as usize;
    if german {
        format!("{}, {}. {}", DAYS_DE[wd], t.day, MONTHS_DE[m])
    } else {
        format!("{}, {} {}", DAYS_EN[wd], t.day, MONTHS_EN[m])
    }
}

/// Three box-blur passes over an opaque ARGB image.
fn blur(px: &mut [u32], w: usize, h: usize, radius: usize) {
    let mut tmp = vec![0u32; px.len()];
    for _ in 0..3 {
        for horizontal in [true, false] {
            let (outer, inner) = if horizontal { (h, w) } else { (w, h) };
            for o in 0..outer {
                let idx = |i: usize| {
                    if horizontal {
                        o * w + i
                    } else {
                        i * w + o
                    }
                };
                let mut sum = [0u32; 3];
                let get = |p: u32, k: usize| (p >> (16 - 8 * k)) & 0xFF;
                let n = (2 * radius + 1) as u32;
                for i in 0..=(2 * radius) {
                    let p = px[idx(i.saturating_sub(radius).min(inner - 1))];
                    for (k, s) in sum.iter_mut().enumerate() {
                        *s += get(p, k);
                    }
                }
                for i in 0..inner {
                    tmp[idx(i)] =
                        0xFF00_0000 | (sum[0] / n) << 16 | (sum[1] / n) << 8 | (sum[2] / n);
                    let add = px[idx((i + radius + 1).min(inner - 1))];
                    let sub = px[idx(i.saturating_sub(radius))];
                    for (k, s) in sum.iter_mut().enumerate() {
                        *s = *s + get(add, k) - get(sub, k);
                    }
                }
            }
            px.copy_from_slice(&tmp);
        }
    }
}

fn load_background() -> Option<Bitmap> {
    let path = crate::wallpaper::current_windows_wallpaper()?;
    let mut px = crate::wallpaper::thumbnail(&path, BG_W, BG_H)?;
    blur(&mut px, BG_W as usize, BG_H as usize, 5);
    Some(Bitmap {
        w: BG_W as i32,
        h: BG_H as i32,
        px,
    })
}

/// The lock screen opened on request (`aquashellctl lock`, the menu,
/// `aquashell --lock`).
pub fn show() {
    open(method_for(false));
}

/// The login screen at sign-in in shell mode.
pub fn show_boot() {
    open(method_for(true));
}

/// Choosing a new AquaShell PIN (Settings > Lock Screen): the same screen
/// asks for the PIN twice. Esc cancels.
pub fn choose_pin() {
    open(Method::NewPin);
}

/// `aquashellctl lock-pin status | clear`.
pub fn pin_command(arg: &str) -> Result<String, String> {
    let cfg = crate::config::current();
    let set = crate::passcode::is_set(&cfg.lockscreen.pin_hash);
    match arg.trim() {
        "" | "status" => Ok(format!(
            "AquaShell PIN: {}; unlock_mode = {}",
            if set { "set" } else { "not set" },
            cfg.lockscreen.unlock_mode
        )),
        "clear" => {
            crate::config::persist("lockscreen", &[("pin_hash", String::new())])?;
            Ok("AquaShell PIN removed".into())
        }
        other => Err(format!(
            "unknown lock-pin option '{other}' (use status or clear; set the PIN in AquaShell Settings)"
        )),
    }
}

fn open(method: Method) {
    if hwnd().is_null() {
        let class = super::register_class(CLASS, Some(wndproc));
        let h = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.as_ptr(),
                os::wide("AquaShell Lock Screen").as_ptr(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                super::hinstance(),
                std::ptr::null(),
            )
        };
        if h.is_null() {
            return;
        }
        HWND_.with(|s| s.set(h));
        // Unlocking Windows (PIN, Windows Hello, password) unlocks this
        // screen too.
        unsafe {
            windows_sys::Win32::System::RemoteDesktop::WTSRegisterSessionNotification(
                h,
                windows_sys::Win32::System::RemoteDesktop::NOTIFY_FOR_THIS_SESSION,
            )
        };
    }
    BACKGROUND.with(|b| *b.borrow_mut() = load_background());
    wipe_password();
    REJECTED.with(|r| r.set(None));
    NOTE.with(|n| n.set(None));
    METHOD.with(|m| m.set(method));
    wipe_new_pin();
    PASSWORDLESS.with(|p| p.set(crate::auth::passwordless()));
    // Close every other AquaShell surface that could sit on top.
    super::confirm::hide();
    super::settings::hide();
    super::setup::hide();
    // Nothing of the desktop shows while locked: the dock and the top bar
    // are topmost windows too, so they step aside until unlocked.
    super::topbar::hide_for_lock();
    super::dock::hide_for_lock();
    let h = hwnd();
    let (x, y, w, hh) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    unsafe {
        SetWindowPos(h, HWND_TOPMOST, x, y, w, hh, SWP_SHOWWINDOW);
        SetForegroundWindow(h);
        SetFocus(h);
        SetTimer(h, TIMER_TICK, 500, None);
        InvalidateRect(h, std::ptr::null(), 0);
    }
    if crate::config::current().lockscreen.hello_auto_prompt
        && matches!(method, Method::Password | Method::Pin)
    {
        unsafe { SetTimer(h, TIMER_HELLO, 600, None) };
    }
    log::info!("lock screen shown ({method:?})");
}

fn wipe_new_pin() {
    NEW_PIN.with(|p| {
        let mut p = p.borrow_mut();
        p.iter_mut().for_each(|c| *c = 0);
        p.clear();
    });
}

fn note(text: &'static str, shake: bool) {
    NOTE.with(|n| n.set(Some((text, Instant::now()))));
    if shake {
        REJECTED.with(|r| r.set(Some(Instant::now())));
    }
    let h = hwnd();
    unsafe {
        SetTimer(h, TIMER_TICK, 16, None);
        InvalidateRect(h, std::ptr::null(), 0);
    }
}

fn unlock() {
    let h = hwnd();
    wipe_password();
    if !h.is_null() {
        unsafe {
            KillTimer(h, TIMER_TICK);
            ShowWindow(h, SW_HIDE);
        }
    }
    BACKGROUND.with(|b| *b.borrow_mut() = None);
    wipe_new_pin();
    super::topbar::reposition();
    super::dock::reposition();
    log::info!("lock screen unlocked");
}

fn wipe_password() {
    PASSWORD.with(|p| {
        let mut p = p.borrow_mut();
        p.iter_mut().for_each(|c| *c = 0);
        p.clear();
    });
}

fn submit() {
    match METHOD.with(|m| m.get()) {
        Method::Click => unlock(),
        Method::Password => submit_password(),
        Method::Pin => submit_pin(),
        Method::NewPin | Method::ConfirmPin => submit_new_pin(),
    }
}

/// The typed text without line breaks; the field is wiped.
fn take_typed() -> Vec<u16> {
    let mut typed = PASSWORD.with(|p| p.borrow().clone());
    wipe_password();
    crate::auth::sanitize(&mut typed);
    typed
}

fn submit_pin() {
    if let Some(until) = PIN_PAUSE.with(|p| p.get()) {
        if Instant::now() < until {
            wipe_password();
            note(
                pick(
                    "Too many wrong PINs. Wait 30 seconds or use Windows Hello.",
                    "Zu viele falsche PINs. Warte 30 Sekunden oder nutze Windows Hello.",
                ),
                true,
            );
            return;
        }
        PIN_PAUSE.with(|p| p.set(None));
    }
    let mut pin = take_typed();
    if pin.is_empty() {
        return;
    }
    let stored = crate::config::current().lockscreen.pin_hash.clone();
    let ok = crate::passcode::verify(&pin, &stored);
    pin.iter_mut().for_each(|c| *c = 0);
    if ok {
        PIN_FAILS.with(|f| f.set(0));
        log::info!("lock screen: AquaShell PIN accepted");
        unlock();
        return;
    }
    let fails = PIN_FAILS.with(|f| {
        f.set(f.get() + 1);
        f.get()
    });
    log::info!("lock screen: wrong AquaShell PIN ({fails})");
    if fails >= PIN_TRIES {
        PIN_FAILS.with(|f| f.set(0));
        PIN_PAUSE.with(|p| {
            p.set(Some(
                Instant::now() + std::time::Duration::from_secs(PIN_PAUSE_S),
            ))
        });
    }
    note(pick("Incorrect PIN", "Falsche PIN"), true);
}

fn submit_new_pin() {
    let pin = take_typed();
    if pin.is_empty() {
        return;
    }
    if METHOD.with(|m| m.get()) == Method::NewPin {
        if !crate::passcode::valid(&pin) {
            note(
                pick(
                    "Use 4 to 32 characters without spaces.",
                    "Verwende 4 bis 32 Zeichen ohne Leerzeichen.",
                ),
                true,
            );
            return;
        }
        NEW_PIN.with(|p| *p.borrow_mut() = pin);
        METHOD.with(|m| m.set(Method::ConfirmPin));
        NOTE.with(|n| n.set(None));
        unsafe { InvalidateRect(hwnd(), std::ptr::null(), 0) };
        return;
    }
    let same = NEW_PIN.with(|p| *p.borrow() == pin);
    if !same {
        wipe_new_pin();
        METHOD.with(|m| m.set(Method::NewPin));
        note(
            pick(
                "The PINs did not match. Choose a PIN again.",
                "Die PINs stimmen nicht überein. Wähle erneut eine PIN.",
            ),
            true,
        );
        return;
    }
    let result = crate::passcode::hash(&pin)
        .ok_or_else(|| "cannot hash the PIN".to_string())
        .and_then(|h| crate::config::persist("lockscreen", &[("pin_hash", h)]));
    wipe_new_pin();
    match result {
        Ok(()) => {
            log::info!("lock screen: AquaShell PIN set");
            unlock();
            super::topbar::show_status("AquaShell PIN set");
        }
        Err(e) => {
            log::warn!("cannot save the AquaShell PIN: {e}");
            METHOD.with(|m| m.set(Method::NewPin));
            note(
                pick(
                    "The PIN could not be saved.",
                    "Die PIN konnte nicht gespeichert werden.",
                ),
                true,
            );
        }
    }
}

/// Opens the native Windows Hello dialog on a worker thread.
fn hello() {
    if HELLO_OPEN.with(|o| o.replace(true)) {
        return;
    }
    wipe_password();
    let h = hwnd() as isize;
    let spawned = std::thread::Builder::new()
        .name("aquashell-hello".into())
        .spawn(move || {
            let outcome = crate::hello::prompt(h as HWND);
            unsafe { PostMessageW(h as HWND, WM_APP_HELLO, outcome.to_wparam(), 0) };
        });
    if spawned.is_err() {
        HELLO_OPEN.with(|o| o.set(false));
    }
    unsafe { InvalidateRect(hwnd(), std::ptr::null(), 0) };
}

fn submit_password() {
    if CHECKING.with(|c| c.get()) {
        return;
    }
    let mut password = take_typed();
    if password.is_empty() {
        return;
    }
    CHECKING.with(|c| c.set(true));
    let h = hwnd() as isize;
    let spawned = std::thread::Builder::new()
        .name("aquashell-logon".into())
        .spawn(move || {
            password.push(0);
            let ok = crate::auth::check_password(&password).is_ok();
            password.iter_mut().for_each(|c| *c = 0);
            unsafe { PostMessageW(h as HWND, WM_APP_LOGON, ok as usize, 0) };
        });
    if spawned.is_err() {
        CHECKING.with(|c| c.set(false));
    }
}

/// Hands over to the Windows lock for PIN, Windows Hello and smart card
/// sign-in. This screen stays up until Windows reports the unlock.
fn windows_sign_in() {
    log::info!("lock screen: handing over to the Windows lock screen");
    wipe_password();
    power::lock_screen();
}

fn primary_rect() -> RECT {
    // Client coordinates: the window starts at the virtual screen origin.
    let (vx, vy, w, h) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
        )
    };
    kit::rect(-vx, -vy, w, h)
}

fn monitor_rects() -> Vec<RECT> {
    let (vx, vy) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        )
    };
    let list: Vec<RECT> = crate::monitors::all()
        .iter()
        .map(|m| {
            let r = m.rect.to_win();
            kit::rect(r.left - vx, r.top - vy, r.right - r.left, r.bottom - r.top)
        })
        .collect();
    if list.is_empty() {
        vec![primary_rect()]
    } else {
        list
    }
}

fn paint(h: HWND) {
    let theme = super::theme();
    let hover = HOVER.with(|c| c.get());
    let german = is_german();
    let now = crate::clock::now();
    let time = crate::clock::format(&now, "%-H:%M");
    let date = date_line(&now, german);
    let name = user_name();
    let typed = PASSWORD.with(|p| p.borrow().len());
    let checking = CHECKING.with(|c| c.get());
    let method = METHOD.with(|m| m.get());
    let click_unlock = method == Method::Click;
    let choosing = matches!(method, Method::NewPin | Method::ConfirmPin);
    let hello_open = HELLO_OPEN.with(|o| o.get());
    let passwordless = PASSWORDLESS.with(|c| c.get());
    let caps = !click_unlock && crate::auth::caps_lock();
    let note_text = NOTE
        .with(|n| n.get())
        .filter(|(_, t)| t.elapsed().as_secs_f32() < 5.0)
        .map(|(s, _)| s);
    let rejected = REJECTED
        .with(|r| r.get())
        .map(|t| t.elapsed().as_secs_f32())
        .filter(|s| *s < 3.0);
    let white = Rgba::WHITE;
    let soft = Rgba::WHITE.alpha(0.78);
    let mut hits: Vec<(Hit, RECT)> = Vec::new();

    super::paint_with(h, |c| {
        // Background: blurred wallpaper on every monitor, or a calm gradient.
        let bg = BACKGROUND.with(|b| b.borrow().clone());
        for m in monitor_rects() {
            let (x, y, w, hh) = (
                m.left as f32,
                m.top as f32,
                (m.right - m.left) as f32,
                (m.bottom - m.top) as f32,
            );
            match &bg {
                Some(b) => c.blit_scaled(b, x, y, w, hh, 1.0),
                None => c.fill_rrect_vgrad(
                    x,
                    y,
                    w,
                    hh,
                    0.0,
                    Rgba::rgb(44, 62, 96),
                    Rgba::rgb(18, 22, 38),
                ),
            }
            c.fill_rrect(x, y, w, hh, 0.0, Rgba::BLACK.alpha(0.22));
        }

        let p = primary_rect();
        let pw = p.right - p.left;
        let ph = p.bottom - p.top;
        // Date and time, top centre.
        let date_font = Font::new(dpi(22), 600);
        let time_font = Font::new(dpi(108), 700);
        let mut y = p.top + ph / 12;
        c.text(
            &date,
            p.left,
            y,
            pw,
            dpi(32),
            &date_font,
            soft,
            Align::Center,
        );
        y += dpi(30);
        c.text(
            &time,
            p.left,
            y,
            pw,
            dpi(130),
            &time_font,
            white,
            Align::Center,
        );

        // Avatar, name and password field, lower centre.
        let shake = rejected.map_or(0.0, |s| {
            if s < 0.5 {
                (s * 40.0).sin() * dpi(10) as f32 * (1.0 - s * 2.0)
            } else {
                0.0
            }
        });
        let ax = (p.left + pw / 2) as f32;
        let ar = dpi(48) as f32;
        let ay = (p.top + ph * 62 / 100) as f32 - ar;
        c.shadow_rrect(
            ax - ar,
            ay - ar + 3.0,
            ar * 2.0,
            ar * 2.0,
            ar,
            10.0,
            Rgba::BLACK.alpha(0.3),
        );
        c.fill_rrect_vgrad(
            ax - ar,
            ay - ar,
            ar * 2.0,
            ar * 2.0,
            ar,
            Rgba::rgb(168, 176, 190),
            Rgba::rgb(110, 118, 134),
        );
        c.text(
            &initials(&name),
            (ax - ar) as i32,
            (ay - ar) as i32,
            (ar * 2.0) as i32,
            (ar * 2.0) as i32,
            &Font::new(dpi(38), 600),
            white,
            Align::Center,
        );
        let mut fy = (ay + ar) as i32 + dpi(14);
        c.text(
            &name,
            p.left,
            fy,
            pw,
            dpi(26),
            &Font::new(dpi(17), 600),
            white,
            Align::Center,
        );
        fy += dpi(36);
        let fw = dpi(240);
        let fh = dpi(34);
        let fx = p.left + (pw - fw) / 2 + shake as i32;
        c.fill_rrect(
            fx as f32,
            fy as f32,
            fw as f32,
            fh as f32,
            fh as f32 / 2.0,
            Rgba::WHITE.alpha(0.22),
        );
        c.stroke_rrect(
            fx as f32,
            fy as f32,
            fw as f32,
            fh as f32,
            fh as f32 / 2.0,
            1.0,
            Rgba::WHITE.alpha(0.5),
            Rgba::WHITE.alpha(0.15),
        );
        let field_font = Font::new(dpi(13), 400);
        if click_unlock {
            c.text(
                pick(
                    "Click or press Enter to unlock",
                    "Klicken oder Enter zum Entsperren",
                ),
                fx + dpi(14),
                fy,
                fw - dpi(46),
                fh,
                &field_font,
                white,
                Align::Center,
            );
            let bx = (fx + fw - fh / 2) as f32;
            let by = (fy + fh / 2) as f32;
            let br = (fh / 2 - dpi(4)) as f32;
            c.fill_circle(bx, by, br, Rgba::WHITE.alpha(0.35));
            c.text(
                "\u{2192}",
                (bx - br) as i32,
                (by - br) as i32,
                (br * 2.0) as i32,
                (br * 2.0) as i32,
                &Font::new(dpi(14), 700),
                white,
                Align::Center,
            );
            hits.push((Hit::Submit, kit::rect(fx, fy, fw, fh)));
            // The avatar unlocks too.
            hits.push((
                Hit::Submit,
                kit::rect(
                    (ax - ar) as i32,
                    (ay - ar) as i32,
                    (ar * 2.0) as i32,
                    (ar * 2.0) as i32,
                ),
            ));
        } else if typed == 0 {
            let placeholder = if checking {
                pick("Checking\u{2026}", "Wird geprüft\u{2026}")
            } else if hello_open {
                pick(
                    "Waiting for Windows Hello\u{2026}",
                    "Warte auf Windows Hello\u{2026}",
                )
            } else {
                match method {
                    Method::Pin => pick("Enter AquaShell PIN", "AquaShell-PIN eingeben"),
                    Method::NewPin => pick("Choose an AquaShell PIN", "AquaShell-PIN wählen"),
                    Method::ConfirmPin => pick("Enter the PIN again", "PIN wiederholen"),
                    _ => pick("Enter Password", "Passwort eingeben"),
                }
            };
            c.text(
                placeholder,
                fx + dpi(16),
                fy,
                fw - dpi(50),
                fh,
                &field_font,
                soft,
                Align::Left,
            );
        } else {
            let r = dpi(4) as f32;
            for i in 0..typed.min(20) {
                c.fill_circle(
                    (fx + dpi(20)) as f32 + i as f32 * r * 3.2,
                    (fy + fh / 2) as f32,
                    r,
                    white,
                );
            }
            // Submit arrow.
            let bx = (fx + fw - fh / 2) as f32;
            let by = (fy + fh / 2) as f32;
            let br = (fh / 2 - dpi(4)) as f32;
            c.fill_circle(
                bx,
                by,
                br,
                if hover == Some(Hit::Submit) {
                    Rgba::WHITE.alpha(0.55)
                } else {
                    Rgba::WHITE.alpha(0.35)
                },
            );
            c.text(
                "\u{2192}",
                (bx - br) as i32,
                (by - br) as i32,
                (br * 2.0) as i32,
                (br * 2.0) as i32,
                &Font::new(dpi(14), 700),
                white,
                Align::Center,
            );
            hits.push((Hit::Submit, kit::rect(fx + fw - fh, fy, fh, fh)));
        }
        hits.push((Hit::Field, kit::rect(fx, fy, fw, fh)));
        fy += fh + dpi(12);
        let small = Font::new(dpi(12), 400);
        let note = if let Some(text) = note_text {
            Some(text)
        } else if rejected.is_some() {
            Some(if passwordless {
                pick(
                    "Incorrect password. This PC signs in with Windows Hello: use the button below.",
                    "Falsches Passwort. Dieser PC meldet mit Windows Hello an: nutze den Button unten.",
                )
            } else {
                pick("Incorrect password", "Falsches Passwort")
            })
        } else if caps {
            Some(pick("Caps Lock is on", "Feststelltaste ist aktiv"))
        } else {
            None
        };
        if let Some(note) = note {
            c.text(note, p.left, fy, pw, dpi(18), &small, white, Align::Center);
        }
        fy += dpi(26);
        // Glass buttons under the field: Windows Hello and the Windows lock
        // screen while unlocking, Cancel while choosing a PIN.
        let pills: Vec<(Hit, &str, bool)> = if choosing {
            vec![(Hit::Cancel, pick("Cancel", "Abbrechen"), false)]
        } else if click_unlock {
            Vec::new()
        } else {
            vec![
                (
                    Hit::Hello,
                    pick("Sign in with Windows Hello", "Mit Windows Hello anmelden"),
                    true,
                ),
                (
                    Hit::WindowsSignIn,
                    pick("Use Windows Lock Screen", "Windows-Sperrbildschirm nutzen"),
                    false,
                ),
            ]
        };
        let lh = dpi(28);
        let pgap = dpi(10);
        let widths: Vec<i32> = pills
            .iter()
            .map(|(_, l, _)| Canvas::measure(l, &small).0 + dpi(32))
            .collect();
        let total = widths.iter().sum::<i32>() + pgap * (widths.len() as i32 - 1).max(0);
        let mut px = p.left + (pw - total) / 2;
        for ((hit, label, primary), lw) in pills.iter().zip(widths) {
            let lr = kit::rect(px, fy, lw, lh);
            let strong = (*primary && passwordless) || hover == Some(*hit);
            c.fill_rrect(
                lr.left as f32,
                lr.top as f32,
                lw as f32,
                lh as f32,
                lh as f32 / 2.0,
                Rgba::WHITE.alpha(if strong { 0.32 } else { 0.16 }),
            );
            c.text(
                label,
                lr.left,
                lr.top,
                lw,
                lh,
                &small,
                if strong || *primary { white } else { soft },
                Align::Center,
            );
            hits.push((*hit, lr));
            px += lw + pgap;
        }

        // Power buttons, bottom centre.
        let buttons = [
            (Hit::Sleep, pick("Sleep", "Ruhezustand")),
            (Hit::Restart, pick("Restart", "Neustarten")),
            (Hit::ShutDown, pick("Shut Down", "Ausschalten")),
        ];
        let br = dpi(24);
        let gap = dpi(96);
        let total = gap * (buttons.len() as i32 - 1);
        let by = p.bottom - dpi(130);
        for (i, (hit, label)) in buttons.iter().enumerate() {
            let cx = p.left + pw / 2 - total / 2 + i as i32 * gap;
            let fill = if hover == Some(*hit) {
                Rgba::WHITE.alpha(0.38)
            } else {
                Rgba::WHITE.alpha(0.2)
            };
            c.fill_circle(cx as f32, by as f32, br as f32, fill);
            let gs = br as f32 * 1.0;
            match hit {
                Hit::Sleep => super::glyphs::moon(c, cx as f32, by as f32, gs, white),
                Hit::Restart => super::glyphs::restart(c, cx as f32, by as f32, gs, white),
                _ => super::glyphs::power(c, cx as f32, by as f32, gs, white),
            }
            c.text(
                label,
                cx - gap / 2,
                by + br + dpi(6),
                gap,
                dpi(18),
                &small,
                white,
                Align::Center,
            );
            hits.push((*hit, kit::rect(cx - br, by - br, br * 2, br * 2 + dpi(26))));
        }

        // Creator credit and support link.
        let links = [
            (Hit::Credit, aquashell_ipc::CREATOR_CREDIT),
            (Hit::Coffee, "Buy Me a Coffee"),
        ];
        let fy = p.bottom - dpi(40);
        let row = kit::link_row(
            c,
            &theme,
            &links,
            p.left + pw / 2,
            fy,
            dpi(18),
            &small,
            hover,
            soft,
        );
        hits.extend(row);
    });
    HITS.with(|b| *b.borrow_mut() = hits);
}

fn click(hit: Hit) {
    match hit {
        Hit::Submit => submit(),
        Hit::Field => {}
        Hit::WindowsSignIn => windows_sign_in(),
        Hit::Hello => hello(),
        Hit::Cancel => unlock(),
        Hit::Sleep => power::sleep(),
        Hit::Restart => power::perform(PowerAction::Restart),
        Hit::ShutDown => power::perform(PowerAction::ShutDown),
        Hit::Credit => {
            os::shell_open(aquashell_ipc::TIKTOK_URL, None);
        }
        Hit::Coffee => {
            os::shell_open(aquashell_ipc::SUPPORT_URL, None);
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("lockscreen", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_CHAR => {
            match wparam as u32 {
                0x08 => {
                    PASSWORD.with(|p| p.borrow_mut().pop());
                }
                0x0D => submit(),
                0x1B if matches!(
                    METHOD.with(|m| m.get()),
                    Method::NewPin | Method::ConfirmPin
                ) =>
                {
                    unlock()
                }
                0x1B => wipe_password(),
                c if c >= 0x20 && !CHECKING.with(|k| k.get()) => {
                    PASSWORD.with(|p| {
                        let mut p = p.borrow_mut();
                        if p.len() < 256 {
                            p.push(c as u16);
                        }
                    });
                }
                _ => {}
            }
            InvalidateRect(h, std::ptr::null(), 0);
            Some(0)
        }
        WM_KEYDOWN => {
            // Caps Lock hint.
            if wparam == 0x14 {
                InvalidateRect(h, std::ptr::null(), 0);
            }
            Some(0)
        }
        WM_WTSSESSION_CHANGE => {
            if wparam == WTS_SESSION_UNLOCK && is_visible() {
                log::info!("lock screen: Windows session unlocked");
                unlock();
            }
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lparam);
            let b = HITS.with(|v| kit::hit(&v.borrow(), x, y));
            if HOVER.with(|c| c.replace(b)) != b {
                InvalidateRect(h, std::ptr::null(), 0);
            }
            Some(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            if let Some(hit) = HITS.with(|v| kit::hit(&v.borrow(), x, y)) {
                click(hit);
            }
            Some(0)
        }
        WM_APP_HELLO => {
            HELLO_OPEN.with(|o| o.set(false));
            match crate::hello::Outcome::from_wparam(wparam) {
                crate::hello::Outcome::Verified => unlock(),
                crate::hello::Outcome::Cancelled => {
                    InvalidateRect(h, std::ptr::null(), 0);
                }
                crate::hello::Outcome::Rejected(_) => note(
                    pick(
                        "Windows Hello could not unlock AquaShell. Try again or use the Windows lock screen.",
                        "Windows Hello konnte AquaShell nicht entsperren. Versuche es erneut oder nutze den Windows-Sperrbildschirm.",
                    ),
                    true,
                ),
            }
            Some(0)
        }
        WM_TIMER if wparam == TIMER_HELLO => {
            KillTimer(h, TIMER_HELLO);
            if is_visible() {
                hello();
            }
            Some(0)
        }
        WM_APP_LOGON => {
            CHECKING.with(|c| c.set(false));
            if wparam == 1 {
                unlock();
            } else {
                log::info!("lock screen: password rejected");
                REJECTED.with(|r| r.set(Some(Instant::now())));
                InvalidateRect(h, std::ptr::null(), 0);
            }
            Some(0)
        }
        WM_TIMER if wparam == TIMER_TICK && HELLO_OPEN.with(|o| o.get()) => {
            // The Windows Hello dialog has the keyboard.
            Some(0)
        }
        WM_TIMER if wparam == TIMER_TICK => {
            // Stay above every other topmost window (the dock and top bar
            // are created after the login screen at sign-in).
            SetWindowPos(
                h,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                    | windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                    | windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
            );
            // Keep the keyboard: nothing else should take focus while locked.
            if GetForegroundWindow() != h {
                SetForegroundWindow(h);
                SetFocus(h);
            }
            let caps = crate::auth::caps_lock();
            if LAST_CAPS.with(|c| c.replace(caps)) != caps {
                InvalidateRect(h, std::ptr::null(), 0);
            }
            let minute = crate::clock::now().minute;
            let animating = REJECTED
                .with(|r| r.get())
                .is_some_and(|t| t.elapsed().as_secs_f32() < 3.2)
                || NOTE
                    .with(|n| n.get())
                    .is_some_and(|(_, t)| t.elapsed().as_secs_f32() < 5.2);
            if LAST_MINUTE.with(|m| m.replace(minute)) != minute || animating {
                if animating {
                    SetTimer(h, TIMER_TICK, 16, None);
                } else {
                    SetTimer(h, TIMER_TICK, 500, None);
                }
                InvalidateRect(h, std::ptr::null(), 0);
            }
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
    fn unlock_methods() {
        use Method::*;
        let m = |mode, boot, pin| unlock_method(mode, boot, pin, false, true);
        assert_eq!(m("windows_hello_and_password", true, false), Click);
        assert_eq!(m("windows_hello_and_password", false, true), Password);
        assert_eq!(
            unlock_method("windows_hello_and_password", true, false, true, true),
            Password
        );
        assert_eq!(
            unlock_method("windows_hello_and_password", false, false, false, false),
            Click
        );
        assert_eq!(m("auto_or_pin", true, true), Click);
        assert_eq!(m("auto_or_pin", false, true), Pin);
        assert_eq!(m("auto_or_pin", false, false), Password);
        assert_eq!(m("pin_or_click", true, true), Pin);
        assert_eq!(m("pin_or_click", false, false), Click);
        assert_eq!(m("something else", false, false), Password);
    }

    #[test]
    fn initials_from_names() {
        assert_eq!(initials("muham"), "M");
        assert_eq!(initials("Jane Doe"), "JD");
        assert_eq!(initials("john.smith"), "JS");
        assert_eq!(initials(""), "?");
    }

    #[test]
    fn date_lines() {
        let t = crate::clock::LocalTime {
            year: 2026,
            month: 12,
            day: 2,
            weekday: 3,
            hour: 9,
            minute: 41,
            second: 0,
            millis: 0,
        };
        assert_eq!(date_line(&t, false), "Wednesday, 2 December");
        assert_eq!(date_line(&t, true), "Mittwoch, 2. Dezember");
    }

    #[test]
    fn blur_keeps_flat_images_flat() {
        let mut px = vec![0xFF33_6699u32; 40 * 20];
        blur(&mut px, 40, 20, 3);
        assert!(px.iter().all(|&p| p == 0xFF33_6699));
    }
}
