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

//! "AquaShell Settings": a System Settings style window with a sidebar
//! (General, Appearance, Dock & Top Bar). Every change is written to
//! `aquashell.toml` at once and applied live through the normal reload.

use std::cell::{Cell, RefCell};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, IsWindowVisible, SetForegroundWindow, SetWindowPos,
    ShowWindow, HTCAPTION, HTCLIENT, HWND_TOP, SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::canvas::{Align, Canvas, Rgba};
use super::{dpi, glass, kit, point_from_lparam, Font, HwndSlot, Theme};
use crate::config::{self, Config};
use crate::i18n::pick;
use crate::os;

const CLASS: &str = "AquaShell.Settings";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Section {
    General,
    Appearance,
    DockTopBar,
    LockScreen,
    Gaming,
}

const SECTIONS: [Section; 5] = [
    Section::General,
    Section::Appearance,
    Section::DockTopBar,
    Section::LockScreen,
    Section::Gaming,
];

impl Section {
    fn title(self) -> &'static str {
        match self {
            Section::General => pick("General", "Allgemein"),
            Section::Appearance => pick("Appearance & Wallpaper", "Darstellung & Hintergrund"),
            Section::DockTopBar => pick("Dock & Top Bar", "Dock & Menüleiste"),
            Section::LockScreen => pick("Lock Screen", "Sperrbildschirm"),
            Section::Gaming => pick("Gaming", "Gaming"),
        }
    }
}

/// Buttons inside rows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    SetupWizard,
    TikTok,
    Coffee,
    WallpaperImage,
    WallpaperEngine,
    ResetDefaults,
    OpenToml,
    GameModeOn,
    GameModeOff,
    SetPin,
    RemovePin,
    IconFolder,
}

/// Where a control stores its value.
#[derive(Clone, Copy, Debug)]
struct Key(&'static str, &'static str);

enum Ctl {
    /// Segmented control: (label, toml value), current value.
    Segments(Key, Vec<(&'static str, &'static str)>, String),
    Toggle(Key, bool),
    /// Start at sign-in (registry, not the config file).
    Autostart(bool),
    /// min, max, step, current value; integers when step >= 1.
    Slider(Key, f32, f32, f32, f32),
    Buttons(Vec<(Action, &'static str)>),
}

enum Row {
    Heading(&'static str),
    Item(&'static str, Ctl),
    Note(&'static str),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Section(usize),
    Close,
    Segment(usize, usize),
    Toggle(usize),
    Slider(usize),
    Button(Action),
}

thread_local! {
    static HWND_: HwndSlot = const { HwndSlot::new() };
    static HITS: RefCell<Vec<(Hit, RECT)>> = const { RefCell::new(Vec::new()) };
    /// Slider tracks: row index -> (left, width) in client pixels.
    static TRACKS: RefCell<Vec<(usize, i32, i32)>> = const { RefCell::new(Vec::new()) };
    static HOVER: Cell<Option<Hit>> = const { Cell::new(None) };
    static SECTION: Cell<usize> = const { Cell::new(0) };
    /// Slider being dragged: (row, value).
    static DRAG: Cell<Option<(usize, f32)>> = const { Cell::new(None) };
}

fn hwnd() -> HWND {
    HWND_.with(|h| h.get())
}

pub fn is_visible() -> bool {
    let h = hwnd();
    !h.is_null() && unsafe { IsWindowVisible(h) } != 0
}

fn rows(section: Section, cfg: &Config) -> Vec<Row> {
    use Ctl::*;
    use Row::*;
    match section {
        Section::General => vec![
            Heading(pick("Language and mode", "Sprache und Modus")),
            Item(
                pick("Language", "Sprache"),
                Segments(
                    Key("general", "language"),
                    vec![("English", "en"), ("Deutsch", "de")],
                    cfg.general.language.clone(),
                ),
            ),
            Item(
                pick("Mode", "Modus"),
                Segments(
                    Key("general", "mode"),
                    vec![
                        (pick("Overlay", "Overlay"), "overlay"),
                        (pick("Replace Explorer", "Explorer ersetzen"), "replace_shell"),
                    ],
                    cfg.general.mode.clone(),
                ),
            ),
            Note(pick(
                "Replace Explorer applies from the next sign-in, for this account only (HKCU). Undo: Ctrl+Alt+Shift+E or aquashell --restore-explorer.",
                "Explorer ersetzen gilt ab der nächsten Anmeldung, nur für dieses Konto (HKCU). Zurück: Strg+Alt+Umschalt+E oder aquashell --restore-explorer.",
            )),
            Heading(pick("Startup", "Start")),
            Item(
                pick("Start AquaShell at sign-in", "AquaShell bei der Anmeldung starten"),
                Autostart(autostart::enabled()),
            ),
            Item(
                pick("Hide the Windows taskbar", "Windows-Taskleiste ausblenden"),
                Toggle(Key("general", "hide_taskbar"), cfg.general.hide_taskbar),
            ),
            Item(
                pick(
                    "Login screen at sign-in (shell mode)",
                    "Login-Bildschirm bei der Anmeldung (Shell-Modus)",
                ),
                Toggle(
                    Key("general", "show_login_screen_on_boot"),
                    cfg.general.show_login_screen_on_boot,
                ),
            ),
            Item(
                pick("Setup", "Einrichtung"),
                Buttons(vec![(
                    Action::SetupWizard,
                    pick("Open Setup Wizard\u{2026}", "Einrichtungsassistent\u{2026}"),
                )]),
            ),
            Heading(pick("About", "Info")),
            Item(
                "AquaShell",
                Buttons(vec![
                    (Action::TikTok, aquashell_ipc::CREATOR_CREDIT),
                    (Action::Coffee, "Buy Me a Coffee"),
                ]),
            ),
        ],
        Section::Appearance => vec![
            Heading(pick("Appearance", "Erscheinungsbild")),
            Item(
                pick("Appearance", "Erscheinungsbild"),
                Segments(
                    Key("appearance", "mode"),
                    vec![
                        ("Auto", "auto"),
                        (pick("Light", "Hell"), "light"),
                        (pick("Dark", "Dunkel"), "dark"),
                        (pick("Clear", "Klar"), "clear"),
                    ],
                    cfg.appearance.mode.clone(),
                ),
            ),
            Item(
                pick("Glass blur", "Glas-Unschärfe"),
                Segments(
                    Key("appearance", "glass_blur"),
                    vec![
                        (pick("Strong", "Stark"), "strong"),
                        (pick("Light", "Leicht"), "light"),
                        (pick("Off", "Aus"), "off"),
                    ],
                    cfg.appearance.glass_blur.clone(),
                ),
            ),
            Item(
                pick("Reduce transparency", "Transparenz reduzieren"),
                Toggle(
                    Key("appearance", "reduced_transparency"),
                    cfg.appearance.reduced_transparency,
                ),
            ),
            Heading(pick("Icons", "Symbole")),
            Item(
                pick("Icon style", "Symbolstil"),
                Segments(
                    Key("appearance", "icon_style"),
                    vec![
                        ("Standard", "standard"),
                        (pick("Clear", "Klar"), "clear"),
                        (pick("Tinted", "Getönt"), "tinted"),
                        (pick("Dark", "Dunkel"), "dark"),
                    ],
                    cfg.icons.style.clone(),
                ),
            ),
            Item(
                pick("AquaShell icons for Windows apps", "AquaShell-Symbole für Windows-Apps"),
                Toggle(Key("icons", "builtin_set"), cfg.icons.builtin_set),
            ),
            Item(
                pick("Squircle plates for all icons", "Squircle-Rahmen für alle Symbole"),
                Toggle(Key("icons", "plates"), cfg.icons.plates),
            ),
            Item(
                pick("Your own icons", "Eigene Symbole"),
                Buttons(vec![(
                    Action::IconFolder,
                    pick("Open Icon Folder\u{2026}", "Symbolordner öffnen\u{2026}"),
                )]),
            ),
            Note(pick(
                "PNG files named finder, safari, terminal, settings, music, photos, mail, notes, calculator, app-store, trash or trash-full replace the AquaShell icon of that app.",
                "PNG-Dateien namens finder, safari, terminal, settings, music, photos, mail, notes, calculator, app-store, trash oder trash-full ersetzen das AquaShell-Symbol dieser App.",
            )),
            Heading(pick("Wallpaper", "Hintergrundbild")),
            Item(
                pick("Wallpaper", "Hintergrund"),
                Buttons(vec![
                    (
                        Action::WallpaperImage,
                        pick("Choose Image\u{2026}", "Bild wählen\u{2026}"),
                    ),
                    (
                        Action::WallpaperEngine,
                        pick("Wallpaper Engine Scene\u{2026}", "Wallpaper-Engine-Szene\u{2026}"),
                    ),
                ]),
            ),
            Item(
                pick("Restore on start", "Beim Start wiederherstellen"),
                Toggle(
                    Key("wallpaper", "apply_on_start"),
                    cfg.wallpaper.apply_on_start,
                ),
            ),
        ],
        Section::DockTopBar => vec![
            Heading("Dock"),
            Item(
                pick("Position", "Position"),
                Segments(
                    Key("dock", "position"),
                    vec![
                        (pick("Bottom", "Unten"), "bottom"),
                        (pick("Left", "Links"), "left"),
                        (pick("Right", "Rechts"), "right"),
                        (pick("Top", "Oben"), "top"),
                    ],
                    cfg.dock.position.clone(),
                ),
            ),
            Item(
                pick("Icon size", "Symbolgröße"),
                Slider(
                    Key("dock", "icon_size"),
                    32.0,
                    96.0,
                    1.0,
                    cfg.dock.icon_size as f32,
                ),
            ),
            Item(
                pick("Magnification", "Vergrößerung"),
                Slider(
                    Key("dock", "magnification"),
                    1.0,
                    2.5,
                    0.05,
                    cfg.dock.magnification,
                ),
            ),
            Item(
                pick("Spacing", "Abstand"),
                Slider(
                    Key("dock", "spacing"),
                    0.0,
                    24.0,
                    1.0,
                    cfg.dock.spacing as f32,
                ),
            ),
            Item(
                pick("Corner radius", "Eckenradius"),
                Slider(Key("dock", "radius"), -1.0, 40.0, 1.0, cfg.dock.radius as f32),
            ),
            Item(
                pick("Automatically hide the Dock", "Dock automatisch ausblenden"),
                Toggle(Key("dock", "auto_hide"), cfg.dock.auto_hide),
            ),
            Item(
                pick(
                    "Keep maximized windows above the Dock",
                    "Maximierte Fenster über dem Dock halten",
                ),
                Toggle(Key("dock", "reserve_space"), cfg.dock.reserve_space),
            ),
            Heading(pick("Top bar", "Menüleiste")),
            Item(
                pick("Show the top bar", "Menüleiste anzeigen"),
                Toggle(Key("topbar", "enabled"), cfg.topbar.enabled),
            ),
            Item(
                pick("Application menus", "Programmmenüs"),
                Toggle(Key("topbar", "show_app_menus"), cfg.topbar.show_app_menus),
            ),
            Item(
                pick("Battery", "Batterie"),
                Toggle(Key("topbar", "show_battery"), cfg.topbar.show_battery),
            ),
            Item(
                pick(
                    "Windows key opens Applications Finder",
                    "Windows-Taste öffnet Programme",
                ),
                Toggle(
                    Key("general", "intercept_start_menu"),
                    cfg.general.intercept_start_menu,
                ),
            ),
            Item(
                pick("Configuration", "Konfiguration"),
                Buttons(vec![
                    (
                        Action::ResetDefaults,
                        pick("Reset to Defaults", "Standard wiederherstellen"),
                    ),
                    (Action::OpenToml, pick("Open TOML", "TOML öffnen")),
                ]),
            ),
        ],
        Section::LockScreen => {
            let pin_set = crate::passcode::is_set(&cfg.lockscreen.pin_hash);
            let mut pin_buttons = vec![(
                Action::SetPin,
                if pin_set {
                    pick("Change PIN\u{2026}", "PIN ändern\u{2026}")
                } else {
                    pick("Set PIN\u{2026}", "PIN festlegen\u{2026}")
                },
            )];
            if pin_set {
                pin_buttons.push((Action::RemovePin, pick("Remove PIN", "PIN entfernen")));
            }
            vec![
                Heading(pick("Unlocking", "Entsperren")),
                Item(
                    pick("Unlock with", "Entsperren mit"),
                    Segments(
                        Key("lockscreen", "unlock_mode"),
                        vec![
                            (
                                pick("Hello & Password", "Hello & Passwort"),
                                "windows_hello_and_password",
                            ),
                            ("Auto / PIN", "auto_or_pin"),
                            (pick("PIN / Click", "PIN / Klick"), "pin_or_click"),
                        ],
                        cfg.lockscreen.unlock_mode.clone(),
                    ),
                ),
                Note(pick(
                    "Hello & Password: the Windows password or Windows Hello. Auto / PIN: one click at sign-in, the AquaShell PIN on later locks. PIN / Click: the AquaShell PIN, or one click while no PIN is set. Use Windows Lock Screen is always available.",
                    "Hello & Passwort: Windows-Passwort oder Windows Hello. Auto / PIN: ein Klick bei der Anmeldung, danach die AquaShell-PIN. PIN / Klick: die AquaShell-PIN oder ein Klick, solange keine PIN gesetzt ist. Der Windows-Sperrbildschirm ist immer verfügbar.",
                )),
                Item(
                    pick(
                        "Open Windows Hello automatically",
                        "Windows Hello automatisch öffnen",
                    ),
                    Toggle(
                        Key("lockscreen", "hello_auto_prompt"),
                        cfg.lockscreen.hello_auto_prompt,
                    ),
                ),
                Item(
                    pick(
                        "Ask for the password at sign-in",
                        "Bei der Anmeldung nach dem Passwort fragen",
                    ),
                    Toggle(
                        Key("general", "require_password_on_boot"),
                        cfg.general.require_password_on_boot,
                    ),
                ),
                Item(
                    pick(
                        "Ask for the password when locked",
                        "Beim Sperren nach dem Passwort fragen",
                    ),
                    Toggle(
                        Key("general", "require_password_on_lock"),
                        cfg.general.require_password_on_lock,
                    ),
                ),
                Heading(pick("AquaShell PIN", "AquaShell-PIN")),
                Item(
                    if pin_set {
                        pick("A PIN is set", "Eine PIN ist festgelegt")
                    } else {
                        pick("No PIN set", "Keine PIN festgelegt")
                    },
                    Buttons(pin_buttons),
                ),
                Note(pick(
                    "The AquaShell PIN only unlocks the AquaShell screen and is separate from your Windows PIN. It is stored as a salted hash; after 5 wrong entries the lock screen waits 30 seconds.",
                    "Die AquaShell-PIN entsperrt nur den AquaShell-Bildschirm und ist unabhängig von deiner Windows-PIN. Sie wird als gesalzener Hash gespeichert; nach 5 Fehleingaben wartet der Sperrbildschirm 30 Sekunden.",
                )),
            ]
        }
        Section::Gaming => vec![
            Heading(pick("Game Mode", "Spielmodus")),
            Item(
                if crate::gaming::is_active() {
                    pick("Game Mode is on", "Spielmodus ist aktiv")
                } else {
                    pick("Game Mode is off", "Spielmodus ist aus")
                },
                Buttons(vec![if crate::gaming::is_active() {
                    (Action::GameModeOff, pick("Turn Off", "Ausschalten"))
                } else {
                    (Action::GameModeOn, pick("Turn On", "Einschalten"))
                }]),
            ),
            Item(
                pick(
                    "Turn on automatically for fullscreen games",
                    "Bei Vollbildspielen automatisch einschalten",
                ),
                Toggle(Key("gaming", "auto_enable"), cfg.gaming.auto_enable),
            ),
            Item(
                pick(
                    "Hide the top bar and the dock in games",
                    "Menüleiste und Dock in Spielen ausblenden",
                ),
                Toggle(Key("gaming", "hide_bars"), cfg.gaming.hide_bars),
            ),
            Item(
                pick(
                    "Run the game at high priority",
                    "Spiel mit hoher Priorität ausführen",
                ),
                Toggle(Key("gaming", "boost_priority"), cfg.gaming.boost_priority),
            ),
            Item(
                pick(
                    "Show the Game Mode pill",
                    "Spielmodus-Hinweis anzeigen",
                ),
                Toggle(Key("gaming", "show_pill"), cfg.gaming.show_pill),
            ),
            Note(pick(
                "While Game Mode is on, Wi-Fi and Bluetooth polling, wallpaper sampling and the Start menu replacement pause. The game's priority is restored on Alt+Tab.",
                "Im Spielmodus pausieren WLAN- und Bluetooth-Abfragen, die Hintergrundbild-Analyse und der Startmenü-Ersatz. Die Priorität des Spiels wird bei Alt+Tab zurückgesetzt.",
            )),
        ],
    }
}

fn current_rows() -> Vec<Row> {
    let section = SECTIONS[SECTION.with(|s| s.get()).min(SECTIONS.len() - 1)];
    rows(section, &config::current())
}

pub fn show() {
    if hwnd().is_null() {
        let class = super::register_class(CLASS, Some(wndproc));
        let h = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                os::wide("AquaShell Settings").as_ptr(),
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
    }
    let h = hwnd();
    let (w, hh) = (dpi(780), dpi(640));
    if !is_visible() {
        let work = os::work_area();
        let x = work.left + (os::rect_w(&work) - w) / 2;
        let y = work.top + ((os::rect_h(&work) - hh) / 2).max(0);
        unsafe { SetWindowPos(h, HWND_TOP, x, y, w, hh, SWP_SHOWWINDOW) };
    }
    super::apply_backdrop(h);
    glass::set_shape(h, 0, 0, w, hh, dpi(24));
    unsafe {
        ShowWindow(h, 5);
        SetForegroundWindow(h);
        SetFocus(h);
        InvalidateRect(h, std::ptr::null(), 0);
    }
}

pub fn hide() {
    if is_visible() {
        unsafe { ShowWindow(hwnd(), SW_HIDE) };
    }
}

/// Repaints after a config reload (values may have changed elsewhere).
pub fn on_config_changed() {
    if is_visible() {
        let h = hwnd();
        super::apply_backdrop(h);
        unsafe { InvalidateRect(h, std::ptr::null(), 0) };
    }
}

fn format_value(step: f32, v: f32) -> String {
    if step >= 1.0 && v < 0.0 {
        // dock.radius = -1: automatic (capsule).
        "Auto".to_string()
    } else if step >= 1.0 {
        format!("{}", v.round() as i32)
    } else {
        format!("{v:.2}\u{d7}")
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_segments(
    c: &mut Canvas,
    theme: &Theme,
    right: i32,
    cy: i32,
    opts: &[(&str, &str)],
    current: &str,
    font: &Font,
    row: usize,
    hover: Option<Hit>,
    hits: &mut Vec<(Hit, RECT)>,
) {
    let pad = dpi(12);
    let widths: Vec<i32> = opts
        .iter()
        .map(|(l, _)| Canvas::measure(l, font).0 + pad * 2)
        .collect();
    let total: i32 = widths.iter().sum::<i32>() + dpi(4);
    let h = dpi(26);
    let x0 = right - total;
    let y = cy - h / 2;
    c.fill_rrect(
        x0 as f32,
        y as f32,
        total as f32,
        h as f32,
        h as f32 / 2.0,
        theme.hover,
    );
    let mut x = x0 + dpi(2);
    for (i, ((label, value), w)) in opts.iter().zip(widths).enumerate() {
        let r = kit::rect(x, y + dpi(2), w, h - dpi(4));
        let selected = *value == current;
        if selected {
            c.shadow_rrect(
                r.left as f32,
                r.top as f32 + 1.0,
                w as f32,
                (h - dpi(4)) as f32,
                (h - dpi(4)) as f32 / 2.0,
                2.0,
                Rgba::BLACK.alpha(0.18),
            );
            c.fill_rrect(
                r.left as f32,
                r.top as f32,
                w as f32,
                (h - dpi(4)) as f32,
                (h - dpi(4)) as f32 / 2.0,
                theme.accent,
            );
        } else if hover == Some(Hit::Segment(row, i)) {
            c.fill_rrect(
                r.left as f32,
                r.top as f32,
                w as f32,
                (h - dpi(4)) as f32,
                (h - dpi(4)) as f32 / 2.0,
                theme.hover,
            );
        }
        let fg = if selected {
            theme.on_accent
        } else {
            theme.text
        };
        c.text(label, r.left, r.top, w, h - dpi(4), font, fg, Align::Center);
        hits.push((Hit::Segment(row, i), r));
        x += w;
    }
}

fn paint(h: HWND) {
    let theme = super::theme();
    let hover = HOVER.with(|c| c.get());
    let section_i = SECTION.with(|s| s.get());
    let drag = DRAG.with(|d| d.get());
    let title_font = Font::new(dpi(20), 700);
    let side_font = Font::new(dpi(13), 500);
    let side_bold = Font::new(dpi(13), 700);
    let label_font = Font::new(dpi(13), 400);
    let heading_font = Font::new(dpi(11), 600);
    let small = Font::new(dpi(11), 400);
    let rows = current_rows();
    let mut hits: Vec<(Hit, RECT)> = Vec::new();
    let mut tracks: Vec<(usize, i32, i32)> = Vec::new();

    super::paint_with(h, |c| {
        let (w, hh) = (c.w as f32, c.h as f32);
        c.glass_panel(0.0, 0.0, w, hh, dpi(24) as f32, &theme.panel);

        // Sidebar.
        let side_w = dpi(210);
        c.fill_rrect(
            dpi(8) as f32,
            dpi(8) as f32,
            (side_w - dpi(8)) as f32,
            hh - dpi(16) as f32,
            dpi(18) as f32,
            theme.hover.fade(0.6),
        );
        // Window controls (close only).
        let close = kit::rect(dpi(22), dpi(20), dpi(14), dpi(14));
        let close_col = Rgba::parse("#ff5f57").unwrap_or(theme.accent);
        c.fill_circle(
            dpi(29) as f32,
            dpi(27) as f32,
            dpi(6) as f32,
            if hover == Some(Hit::Close) {
                close_col.mix(Rgba::BLACK, 0.15)
            } else {
                close_col
            },
        );
        hits.push((Hit::Close, close));
        // Logo + name.
        let s = dpi(30) as f32;
        let (lx, ly) = (dpi(22) as f32, dpi(52) as f32);
        c.fill_rrect_vgrad(
            lx,
            ly,
            s,
            s,
            s * 0.26,
            theme.accent.mix(Rgba::WHITE, 0.45),
            theme.accent.mix(Rgba::BLACK, 0.15),
        );
        super::topbar::draw_logo(c, lx + s / 2.0, ly + s / 2.0, s * 0.27, Rgba::WHITE);
        c.text(
            "AquaShell",
            dpi(62),
            dpi(52),
            side_w - dpi(70),
            dpi(30),
            &side_bold,
            theme.text,
            Align::Left,
        );
        let mut sy = dpi(100);
        for (i, sec) in SECTIONS.iter().enumerate() {
            let r = kit::rect(dpi(16), sy, side_w - dpi(24), dpi(32));
            if i == section_i {
                c.fill_rrect(
                    r.left as f32,
                    r.top as f32,
                    (r.right - r.left) as f32,
                    dpi(32) as f32,
                    dpi(9) as f32,
                    theme.accent,
                );
            } else if hover == Some(Hit::Section(i)) {
                c.fill_rrect(
                    r.left as f32,
                    r.top as f32,
                    (r.right - r.left) as f32,
                    dpi(32) as f32,
                    dpi(9) as f32,
                    theme.hover,
                );
            }
            let fg = if i == section_i {
                theme.on_accent
            } else {
                theme.text
            };
            c.text(
                sec.title(),
                r.left + dpi(12),
                r.top,
                r.right - r.left - dpi(16),
                dpi(32),
                &side_font,
                fg,
                Align::Left,
            );
            hits.push((Hit::Section(i), r));
            sy += dpi(36);
        }
        c.text(
            &format!("v{}", env!("CARGO_PKG_VERSION")),
            dpi(22),
            c.h - dpi(40),
            side_w - dpi(30),
            dpi(18),
            &small,
            theme.text_muted,
            Align::Left,
        );

        // Content.
        let cx = side_w + dpi(24);
        let cw = c.w - cx - dpi(24);
        let section = SECTIONS[section_i.min(SECTIONS.len() - 1)];
        c.text(
            section.title(),
            cx,
            dpi(18),
            cw,
            dpi(32),
            &title_font,
            theme.text,
            Align::Left,
        );
        let mut y = dpi(62);
        let row_h = dpi(36);
        let right = cx + cw - dpi(14);
        for (i, row) in rows.iter().enumerate() {
            match row {
                Row::Heading(t) => {
                    y += dpi(6);
                    c.text(
                        &t.to_uppercase(),
                        cx + dpi(4),
                        y,
                        cw,
                        dpi(18),
                        &heading_font,
                        theme.text_muted,
                        Align::Left,
                    );
                    y += dpi(22);
                }
                Row::Note(t) => {
                    for line in kit::wrap(t, &small, cw - dpi(16)) {
                        c.text(
                            &line,
                            cx + dpi(8),
                            y,
                            cw - dpi(16),
                            dpi(16),
                            &small,
                            theme.text_muted,
                            Align::Left,
                        );
                        y += dpi(16);
                    }
                    y += dpi(6);
                }
                Row::Item(label, ctl) => {
                    c.fill_rrect(
                        cx as f32,
                        y as f32,
                        cw as f32,
                        (row_h - dpi(4)) as f32,
                        dpi(10) as f32,
                        theme.hover.fade(0.55),
                    );
                    let mid = y + (row_h - dpi(4)) / 2;
                    c.text(
                        label,
                        cx + dpi(14),
                        y,
                        cw / 2,
                        row_h - dpi(4),
                        &label_font,
                        theme.text,
                        Align::Left,
                    );
                    match ctl {
                        Ctl::Segments(_, opts, cur) => draw_segments(
                            c, &theme, right, mid, opts, cur, &small, i, hover, &mut hits,
                        ),
                        Ctl::Toggle(_, on) | Ctl::Autostart(on) => {
                            super::popover::draw_switch(c, right as f32, mid as f32, *on);
                            hits.push((
                                Hit::Toggle(i),
                                kit::rect(right - dpi(40), y, dpi(40), row_h - dpi(4)),
                            ));
                        }
                        Ctl::Slider(_, min, max, step, value) => {
                            let v = match drag {
                                Some((r, v)) if r == i => v,
                                _ => *value,
                            };
                            let tw = dpi(200);
                            let vw = dpi(52);
                            let tx = right - tw - vw;
                            let t = ((v - min) / (max - min)).clamp(0.0, 1.0);
                            let th = dpi(4) as f32;
                            c.fill_rrect(
                                tx as f32,
                                mid as f32 - th / 2.0,
                                tw as f32,
                                th,
                                th / 2.0,
                                theme.separator,
                            );
                            c.fill_rrect(
                                tx as f32,
                                mid as f32 - th / 2.0,
                                tw as f32 * t,
                                th,
                                th / 2.0,
                                theme.accent,
                            );
                            let kx = tx as f32 + tw as f32 * t;
                            let kr = dpi(9) as f32;
                            c.shadow_rrect(
                                kx - kr,
                                mid as f32 - kr + 1.0,
                                kr * 2.0,
                                kr * 2.0,
                                kr,
                                3.0,
                                Rgba::BLACK.alpha(0.25),
                            );
                            c.fill_circle(kx, mid as f32, kr, Rgba::WHITE);
                            c.text(
                                &format_value(*step, v),
                                right - vw,
                                y,
                                vw,
                                row_h - dpi(4),
                                &small,
                                theme.text_muted,
                                Align::Right,
                            );
                            hits.push((
                                Hit::Slider(i),
                                kit::rect(tx - dpi(10), y, tw + dpi(20), row_h - dpi(4)),
                            ));
                            tracks.push((i, tx, tw));
                        }
                        Ctl::Buttons(buttons) => {
                            let bh = dpi(26);
                            let mut bx = right;
                            for (action, label) in buttons.iter().rev() {
                                let bw = Canvas::measure(label, &small).0 + dpi(28);
                                bx -= bw;
                                let r = kit::rect(bx, mid - bh / 2, bw, bh);
                                kit::button(
                                    c,
                                    &theme,
                                    &r,
                                    label,
                                    &small,
                                    false,
                                    hover == Some(Hit::Button(*action)),
                                );
                                hits.push((Hit::Button(*action), r));
                                bx -= dpi(8);
                            }
                        }
                    }
                    y += row_h;
                }
            }
        }
    });
    HITS.with(|b| *b.borrow_mut() = hits);
    TRACKS.with(|t| *t.borrow_mut() = tracks);
}

fn report(result: Result<(), String>) {
    if let Err(e) = result {
        log::warn!("settings: {e}");
        super::topbar::show_status(format!("{}: {e}", pick("Settings", "Einstellungen")));
    }
}

fn redraw() {
    let h = hwnd();
    if !h.is_null() {
        unsafe { InvalidateRect(h, std::ptr::null(), 0) };
    }
}

fn slider_value(row: usize, x: i32) -> Option<f32> {
    let rows = current_rows();
    let Some(Row::Item(_, Ctl::Slider(_, min, max, step, _))) = rows.get(row) else {
        return None;
    };
    let (_, tx, tw) = TRACKS.with(|t| t.borrow().iter().find(|(r, _, _)| *r == row).copied())?;
    let t = ((x - tx) as f32 / tw.max(1) as f32).clamp(0.0, 1.0);
    let v = min + (max - min) * t;
    Some(((v / step).round() * step).clamp(*min, *max))
}

fn commit_slider(row: usize, v: f32) {
    let rows = current_rows();
    if let Some(Row::Item(_, Ctl::Slider(Key(section, key), _, _, step, _))) = rows.get(row) {
        let raw = if *step >= 1.0 {
            format!("{}", v.round() as i32)
        } else {
            format!("{v:.2}")
        };
        report(config::persist_raw(section, key, &raw));
    }
}

fn click(hit: Hit) {
    match hit {
        Hit::Close => hide(),
        Hit::Section(i) => {
            SECTION.with(|s| s.set(i));
            redraw();
        }
        Hit::Segment(row, i) => {
            if let Some(Row::Item(_, Ctl::Segments(Key(section, key), opts, cur))) =
                current_rows().get(row)
            {
                if let Some((_, value)) = opts.get(i) {
                    if value != cur {
                        report(config::persist(section, &[(key, value.to_string())]));
                    }
                }
            }
            redraw();
        }
        Hit::Toggle(row) => {
            match current_rows().get(row) {
                Some(Row::Item(_, Ctl::Toggle(Key(section, key), on))) => {
                    report(config::persist_raw(
                        section,
                        key,
                        if *on { "false" } else { "true" },
                    ));
                }
                Some(Row::Item(_, Ctl::Autostart(on))) => report(autostart::set(!on)),
                _ => {}
            }
            redraw();
        }
        Hit::Slider(_) => {}
        Hit::Button(action) => match action {
            Action::SetupWizard => {
                hide();
                super::setup::show();
            }
            Action::TikTok => {
                os::shell_open(aquashell_ipc::TIKTOK_URL, None);
            }
            Action::Coffee => {
                os::shell_open(aquashell_ipc::SUPPORT_URL, None);
            }
            Action::WallpaperImage => crate::wallpaper::pick_image(),
            Action::WallpaperEngine => crate::wallpaper::pick_engine_scene(),
            Action::ResetDefaults => {
                report(config::reset_to_defaults());
                redraw();
            }
            Action::OpenToml => crate::app::open_config(),
            Action::GameModeOn | Action::GameModeOff => {
                crate::gaming::switch(Some(action == Action::GameModeOn));
                redraw();
            }
            Action::SetPin => {
                hide();
                super::lockscreen::choose_pin();
            }
            Action::IconFolder => {
                let dir = super::icons::custom_dir();
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    log::warn!("cannot create {}: {e}", dir.display());
                }
                os::shell_open(&dir.to_string_lossy(), None);
            }
            Action::RemovePin => {
                report(config::persist(
                    "lockscreen",
                    &[("pin_hash", String::new())],
                ));
                redraw();
            }
        },
    }
}

fn hit_at(x: i32, y: i32) -> Option<Hit> {
    HITS.with(|v| kit::hit(&v.borrow(), x, y))
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::safety::guard("settings", None, || match msg {
        WM_PAINT => {
            paint(h);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_NCHITTEST => {
            // Empty areas drag the window, like a title bar.
            let mut p = POINT {
                x: (lparam & 0xFFFF) as i16 as i32,
                y: ((lparam >> 16) & 0xFFFF) as i16 as i32,
            };
            ScreenToClient(h, &mut p);
            Some(if hit_at(p.x, p.y).is_some() {
                HTCLIENT as LRESULT
            } else {
                HTCAPTION as LRESULT
            })
        }
        WM_KEYDOWN => {
            if wparam == 0x1B {
                hide();
            }
            Some(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point_from_lparam(lparam);
            if let Some((row, _)) = DRAG.with(|d| d.get()) {
                if let Some(v) = slider_value(row, x) {
                    DRAG.with(|d| d.set(Some((row, v))));
                    InvalidateRect(h, std::ptr::null(), 0);
                }
                return Some(0);
            }
            let b = hit_at(x, y);
            if HOVER.with(|c| c.replace(b)) != b {
                InvalidateRect(h, std::ptr::null(), 0);
            }
            Some(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point_from_lparam(lparam);
            if let Some(Hit::Slider(row)) = hit_at(x, y) {
                if let Some(v) = slider_value(row, x) {
                    DRAG.with(|d| d.set(Some((row, v))));
                    SetCapture(h);
                    InvalidateRect(h, std::ptr::null(), 0);
                }
            }
            Some(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point_from_lparam(lparam);
            if let Some((row, v)) = DRAG.with(|d| d.take()) {
                ReleaseCapture();
                commit_slider(row, v);
                redraw();
                return Some(0);
            }
            if let Some(hit) = hit_at(x, y) {
                click(hit);
            }
            Some(0)
        }
        _ => None,
    })
    .unwrap_or_else(|| DefWindowProcW(h, msg, wparam, lparam))
}

/// "Start AquaShell at sign-in": a value under the per-user Run key.
mod autostart {
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };

    use crate::os::wide;

    const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const NAME: &str = "AquaShell";

    pub fn enabled() -> bool {
        let (key, name) = (wide(RUN), wide(NAME));
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0
        }
    }

    pub fn set(on: bool) -> Result<(), String> {
        let (key, name) = (wide(RUN), wide(NAME));
        let rc = if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let value = wide(&format!("\"{}\"", exe.display()));
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    value.as_ptr().cast(),
                    (value.len() * 2) as u32,
                )
            }
        } else {
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) }
        };
        if rc == 0 || (!on && rc == 2) {
            Ok(())
        } else {
            Err(format!("registry error {rc}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_section_has_rows_and_valid_keys() {
        let cfg = Config::default();
        for s in SECTIONS {
            let rows = rows(s, &cfg);
            assert!(!rows.is_empty());
            for row in rows {
                if let Row::Item(_, Ctl::Segments(_, opts, cur)) = row {
                    assert!(
                        opts.iter().any(|(_, v)| *v == cur),
                        "{cur} not among the options"
                    );
                }
            }
        }
    }

    #[test]
    fn slider_values_format() {
        assert_eq!(format_value(1.0, 47.6), "48");
        assert_eq!(format_value(0.05, 1.6), "1.60\u{d7}");
        assert_eq!(format_value(1.0, -1.0), "Auto");
    }
}
