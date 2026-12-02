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

//! AquaShell's own squircle icon set for Windows' built-in apps (`[icons]
//! builtin_set`): Files, Browser, Terminal, Settings, Music, Photos, Mail,
//! Notes, Calculator, Store, the Recycle Bin (empty and full) and AquaShell.
//!
//! All artwork is original and drawn as vectors at the requested size, so
//! it stays sharp at every scale from 100 % to 200 % and beyond: a squircle
//! with a vertical depth gradient, a light edge on top, a soft shadow and a
//! simple white symbol. Files uses a two-tone plate (light and deep blue,
//! split by a soft wave) and Terminal a dark plate with a `>_` prompt.

use super::canvas::{Bitmap, Canvas, Rgba};
use super::glyphs::{polyline, raster};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Art {
    AquaShell,
    Files,
    Browser,
    Terminal,
    Settings,
    Music,
    Photos,
    Mail,
    Notes,
    Calculator,
    Store,
    TrashEmpty,
    TrashFull,
}

/// Icon sources for the Recycle Bin when the built-in set is on.
pub const TRASH_EMPTY: &str = "aqua:trash-empty";
pub const TRASH_FULL: &str = "aqua:trash-full";

/// Picks the artwork for an icon source ("path:...", "app:<AUMID>",
/// "aqua:<name>"), or `None` to use the app's own icon.
pub fn for_source(source: &str) -> Option<Art> {
    let s = source.to_ascii_lowercase();
    if let Some(name) = s.strip_prefix("aqua:") {
        return Some(match name {
            "trash-empty" => Art::TrashEmpty,
            "trash-full" => Art::TrashFull,
            "files" => Art::Files,
            "browser" => Art::Browser,
            "terminal" => Art::Terminal,
            "settings" => Art::Settings,
            "music" => Art::Music,
            "photos" => Art::Photos,
            "mail" => Art::Mail,
            "notes" => Art::Notes,
            "calculator" => Art::Calculator,
            "store" => Art::Store,
            _ => Art::AquaShell,
        });
    }
    let file = s.rsplit(['\\', '/']).next().unwrap_or(&s);
    let has = |needle: &str| s.contains(needle);
    let stem = file.trim_end_matches(".lnk").trim_end_matches(".exe");
    if stem.starts_with("aquashell") {
        return Some(Art::AquaShell);
    }
    let named = |names: &[&str]| names.contains(&stem);
    Some(
        if file == "explorer.exe"
            || named(FILES)
            || has("shell:mycomputerfolder")
            || has("shell:::{20d04fe0")
        {
            Art::Files
        } else if has("msedge")
            || has("microsoftedge")
            || named(BROWSER_EXES)
            || named(BROWSERS)
            || stem.starts_with("firefox")
        {
            Art::Browser
        } else if has("windowsterminal")
            || named(TERMINAL_EXES)
            || named(TERMINALS)
            || ((stem.starts_with("windows powershell")
                || stem.starts_with("powershell")
                || stem.starts_with("developer powershell")
                || stem.starts_with("developer command prompt"))
                && !stem.contains("ise"))
        {
            Art::Terminal
        } else if has("immersivecontrolpanel")
            || file == "systemsettings.exe"
            || s.starts_with("path:ms-settings:")
            || named(&["settings", "einstellungen"])
        {
            Art::Settings
        } else if has("zunemusic")
            || has("windowsmediaplayer")
            || file == "wmplayer.exe"
            || stem.starts_with("windows media player")
            || named(&[
                "media player",
                "medienwiedergabe",
                "medien-wiedergabe",
                "music",
                "musik",
            ])
        {
            Art::Music
        } else if has("windows.photos") || named(&["photos", "fotos"]) {
            Art::Photos
        } else if has("windowscommunicationsapps")
            || has("outlookforwindows")
            || named(&["olk", "outlook", "mail", "thunderbird"])
        {
            Art::Mail
        } else if has("windowsnotepad")
            || has("microsoftstickynotes")
            || named(&[
                "notepad",
                "editor",
                "notes",
                "notizen",
                "sticky notes",
                "kurznotizen",
            ])
        {
            Art::Notes
        } else if has("windowscalculator")
            || named(&["calc", "calculatorapp", "calculator", "rechner"])
        {
            Art::Calculator
        } else if has("windowsstore") || named(&["microsoft store", "store"]) {
            Art::Store
        } else {
            return None;
        },
    )
}

/// File names (without `.lnk` / `.exe`) of File Explorer, in English and German.
const FILES: &[&str] = &[
    "file explorer",
    "explorer",
    "datei-explorer",
    "windows explorer",
    "this pc",
    "dieser pc",
];
const BROWSER_EXES: &[&str] = &[
    "chrome",
    "firefox",
    "brave",
    "vivaldi",
    "opera",
    "librewolf",
];
const BROWSERS: &[&str] = &[
    "microsoft edge",
    "google chrome",
    "brave",
    "opera browser",
    "vivaldi",
];
const TERMINAL_EXES: &[&str] = &["wt", "cmd", "powershell", "pwsh", "windowsterminal"];
const TERMINALS: &[&str] = &[
    "terminal",
    "windows terminal",
    "command prompt",
    "eingabeaufforderung",
];

/// The file names AquaShell looks for in the custom icon folder
/// (`[icons] custom_dir`), first match wins: the artwork's own name, then
/// the name of the matching macOS app.
pub fn file_names(art: Art) -> &'static [&'static str] {
    match art {
        Art::AquaShell => &["aquashell"],
        Art::Files => &["files", "finder"],
        Art::Browser => &["browser", "safari"],
        Art::Terminal => &["terminal"],
        Art::Settings => &["settings", "system-settings"],
        Art::Music => &["music"],
        Art::Photos => &["photos"],
        Art::Mail => &["mail"],
        Art::Notes => &["notes"],
        Art::Calculator => &["calculator"],
        Art::Store => &["store", "app-store"],
        Art::TrashEmpty => &["trash-empty", "trash"],
        Art::TrashFull => &["trash-full"],
    }
}

/// Renders `art` as a premultiplied `size` x `size` bitmap.
pub fn render(art: Art, size: i32, accent: Rgba) -> Bitmap {
    let mut c = Canvas::new(size, size);
    let s = size as f32;
    match art {
        Art::TrashEmpty | Art::TrashFull => trash(&mut c, s, art == Art::TrashFull),
        _ => {
            let (top, bottom) = colors(art, accent);
            let m = s * 0.08;
            let w = s - 2.0 * m;
            plate(&mut c, m, w, top, bottom);
            if art == Art::Files {
                two_tone(&mut c, m, w);
            }
            symbol(&mut c, art, m, w, accent);
        }
    }
    Bitmap {
        w: c.w,
        h: c.h,
        px: c.px,
    }
}

fn colors(art: Art, accent: Rgba) -> (Rgba, Rgba) {
    let hex = |s: &str| Rgba::parse(s).unwrap_or(Rgba::WHITE);
    match art {
        Art::AquaShell => (accent.mix(Rgba::WHITE, 0.45), accent.mix(Rgba::BLACK, 0.2)),
        Art::Files => (hex("#9ddcff"), hex("#4aa6f2")),
        Art::Browser => (hex("#ffffff"), hex("#dfe6ef")),
        Art::Terminal => (hex("#4a4c52"), hex("#1b1c20")),
        Art::Settings => (hex("#b9bec7"), hex("#6d737e")),
        Art::Music => (hex("#ff6b81"), hex("#d6224a")),
        Art::Photos => (hex("#ffffff"), hex("#e9edf2")),
        Art::Mail => (hex("#5fb4ff"), hex("#1a63db")),
        Art::Notes => (hex("#fff6c9"), hex("#ffd84a")),
        Art::Calculator => (hex("#3c3d42"), hex("#18191c")),
        Art::Store => (hex("#3fc2ff"), hex("#1559e6")),
        Art::TrashEmpty | Art::TrashFull => (hex("#e8ebef"), hex("#b8bec8")),
    }
}

/// Signed distance to a rounded rectangle centred at `(cx, cy)`.
fn sd_rrect(px: f32, py: f32, cx: f32, cy: f32, half: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (half - r);
    let qy = (py - cy).abs() - (half - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// The deep blue right half of the two-tone Files plate, separated from the
/// light half by a gentle wave.
fn two_tone(c: &mut Canvas, m: f32, w: f32) {
    let r = w * 0.225;
    let (cx, cy, half) = (m + w / 2.0, m + w / 2.0, w / 2.0);
    let deep = Rgba::parse("#1d63dc").unwrap_or(Rgba::WHITE);
    let amp = w * 0.035;
    let edge = move |py: f32| cx + w * 0.04 + amp * ((py - m) / w * std::f32::consts::TAU).sin();
    raster(c, m, m, w, w, deep.alpha(0.92), |px, py| {
        sd_rrect(px, py, cx, cy, half, r).max(edge(py) - px)
    });
    // Keep the sheen on top of both halves.
    c.fill_rrect_vgrad(
        m,
        m,
        w,
        w * 0.45,
        r,
        Rgba::WHITE.alpha(0.14),
        Rgba::WHITE.alpha(0.0),
    );
}

/// Squircle with depth gradient, top light edge and soft shadow.
fn plate(c: &mut Canvas, m: f32, w: f32, top: Rgba, bottom: Rgba) {
    let r = w * 0.225;
    c.shadow_rrect(m, m + w * 0.03, w, w, r, w * 0.05, Rgba::BLACK.alpha(0.28));
    c.fill_rrect_vgrad(m, m, w, w, r, top, bottom);
    // Glass sheen on the upper half.
    c.fill_rrect_vgrad(
        m,
        m,
        w,
        w * 0.5,
        r,
        Rgba::WHITE.alpha(0.18),
        Rgba::WHITE.alpha(0.0),
    );
    c.stroke_rrect(
        m,
        m,
        w,
        w,
        r,
        (w / 96.0).max(1.0),
        Rgba::WHITE.alpha(0.55),
        Rgba::WHITE.alpha(0.06),
    );
}

fn symbol(c: &mut Canvas, art: Art, m: f32, w: f32, accent: Rgba) {
    let cx = m + w / 2.0;
    let cy = m + w / 2.0;
    let u = w / 100.0; // design unit: the plate is 100 x 100
    let white = Rgba::WHITE;
    let hex = |s: &str| Rgba::parse(s).unwrap_or(white);
    match art {
        Art::AquaShell => super::topbar::draw_logo(c, cx, cy, 26.0 * u, white.alpha(0.9)),
        Art::Files => {
            // A white folder across both halves of the plate.
            let (x, y) = (cx - 30.0 * u, cy - 21.0 * u);
            c.shadow_rrect(
                x,
                y + 10.0 * u,
                60.0 * u,
                40.0 * u,
                6.0 * u,
                3.0 * u,
                Rgba::BLACK.alpha(0.18),
            );
            c.fill_rrect(x, y, 26.0 * u, 14.0 * u, 4.0 * u, white.alpha(0.8));
            c.fill_rrect_vgrad(
                x,
                y + 8.0 * u,
                60.0 * u,
                40.0 * u,
                6.0 * u,
                white,
                hex("#e4f1ff"),
            );
            c.fill_rrect(
                x + 9.0 * u,
                y + 21.0 * u,
                42.0 * u,
                3.5 * u,
                1.75 * u,
                hex("#1d63dc").alpha(0.4),
            );
        }
        Art::Browser => {
            // Globe: blue disc with meridians and parallels.
            let r = 34.0 * u;
            c.fill_rrect_vgrad(
                cx - r,
                cy - r,
                2.0 * r,
                2.0 * r,
                r,
                hex("#3fb6ff"),
                hex("#1a5fe0"),
            );
            let lw = (2.6 * u).max(1.0);
            let line = white.alpha(0.85);
            ring(c, cx, cy, r * 0.98, lw, line);
            ellipse_ring(c, cx, cy, r * 0.45, r, lw, line);
            polyline(c, &[(cx, cy - r), (cx, cy + r)], lw, line);
            polyline(c, &[(cx - r, cy), (cx + r, cy)], lw, line);
            for k in [-0.55f32, 0.55] {
                let yy = cy + r * k;
                let half = r * (1.0 - k * k).sqrt();
                polyline(c, &[(cx - half, yy), (cx + half, yy)], lw, line);
            }
        }
        Art::Terminal => {
            // A lighter title strip with three small dots, then the prompt.
            let strip = m + 20.0 * u;
            raster(c, m, m, w, 20.0 * u, white.alpha(0.08), |px, py| {
                sd_rrect(px, py, cx, cy, w / 2.0, w * 0.225).max(py - strip)
            });
            for (i, k) in [-30.0f32, -21.0, -12.0].iter().enumerate() {
                c.fill_circle(
                    cx + k * u,
                    cy - 38.0 * u,
                    3.0 * u,
                    white.alpha(0.35 + 0.1 * i as f32),
                );
            }
            let green = hex("#5df28a");
            let lw = 6.0 * u;
            polyline(
                c,
                &[
                    (cx - 26.0 * u, cy - 14.0 * u),
                    (cx - 10.0 * u, cy),
                    (cx - 26.0 * u, cy + 14.0 * u),
                ],
                lw,
                green,
            );
            polyline(
                c,
                &[(cx, cy + 16.0 * u), (cx + 24.0 * u, cy + 16.0 * u)],
                lw,
                green,
            );
        }
        Art::Settings => gear(c, cx, cy, 34.0 * u, hex("#f4f5f7"), hex("#7b818c")),
        Art::Music => {
            let lw = 6.0 * u;
            // Two notes joined by a beam.
            c.fill_circle(cx - 16.0 * u, cy + 18.0 * u, 9.0 * u, white);
            c.fill_circle(cx + 16.0 * u, cy + 12.0 * u, 9.0 * u, white);
            polyline(
                c,
                &[(cx - 8.0 * u, cy + 18.0 * u), (cx - 8.0 * u, cy - 22.0 * u)],
                lw,
                white,
            );
            polyline(
                c,
                &[
                    (cx + 24.0 * u, cy + 12.0 * u),
                    (cx + 24.0 * u, cy - 28.0 * u),
                ],
                lw,
                white,
            );
            polyline(
                c,
                &[
                    (cx - 8.0 * u, cy - 22.0 * u),
                    (cx + 24.0 * u, cy - 28.0 * u),
                ],
                8.0 * u,
                white,
            );
        }
        Art::Photos => {
            // Landscape: sky, sun and two mountains in a rounded frame.
            let (x, y, fw, fh) = (cx - 34.0 * u, cy - 26.0 * u, 68.0 * u, 52.0 * u);
            c.fill_rrect_vgrad(x, y, fw, fh, 8.0 * u, hex("#7fd0ff"), hex("#cdeeff"));
            c.fill_circle(cx + 16.0 * u, cy - 10.0 * u, 7.0 * u, hex("#ffcf3d"));
            let ridge = |px: f32| -> f32 {
                let a = cy + 26.0 * u - (34.0 * u - (px - (cx - 12.0 * u)).abs() * 1.1);
                let b = cy + 26.0 * u - (24.0 * u - (px - (cx + 18.0 * u)).abs() * 1.0);
                a.min(b)
            };
            let (bottom, left, right) = (y + fh, x, x + fw);
            let corner = 8.0 * u;
            raster(c, x, y, fw, fh, hex("#2fae6a"), |px, py| {
                if px < left || px > right || py > bottom {
                    return 1.0;
                }
                // Keep inside the rounded bottom corners.
                let inside_corner = |cx0: f32| {
                    let (dx, dy) = (px - cx0, py - (bottom - corner));
                    dy > 0.0 && dx.abs() < corner && (dx * dx + dy * dy).sqrt() > corner
                };
                if (px < left + corner && inside_corner(left + corner))
                    || (px > right - corner && inside_corner(right - corner))
                {
                    return 1.0;
                }
                ridge(px) - py
            });
            c.stroke_rrect(
                x,
                y,
                fw,
                fh,
                8.0 * u,
                1.0,
                white.alpha(0.6),
                white.alpha(0.2),
            );
        }
        Art::Mail => {
            let (x, y, ew, eh) = (cx - 32.0 * u, cy - 22.0 * u, 64.0 * u, 44.0 * u);
            c.fill_rrect(x, y, ew, eh, 6.0 * u, white);
            let blue = hex("#1a63db").alpha(0.8);
            polyline(
                c,
                &[
                    (x + 4.0 * u, y + 5.0 * u),
                    (cx, cy + 4.0 * u),
                    (x + ew - 4.0 * u, y + 5.0 * u),
                ],
                4.0 * u,
                blue,
            );
        }
        Art::Notes => {
            let (x, y, nw, nh) = (cx - 30.0 * u, cy - 34.0 * u, 60.0 * u, 68.0 * u);
            c.shadow_rrect(
                x,
                y + 2.0 * u,
                nw,
                nh,
                6.0 * u,
                4.0 * u,
                Rgba::BLACK.alpha(0.15),
            );
            c.fill_rrect(x, y, nw, nh, 6.0 * u, white);
            c.fill_rrect(x, y, nw, 14.0 * u, 6.0 * u, hex("#ffcc33"));
            c.fill_rrect(x, y + 8.0 * u, nw, 6.0 * u, 0.0, hex("#ffcc33"));
            for i in 0..4 {
                let ly = y + 26.0 * u + i as f32 * 10.0 * u;
                c.fill_rrect(
                    x + 8.0 * u,
                    ly,
                    nw - 16.0 * u,
                    2.4 * u,
                    1.2 * u,
                    hex("#c9ccd2"),
                );
            }
        }
        Art::Calculator => {
            let k = 26.0 * u;
            let gap = 6.0 * u;
            let x0 = cx - k - gap / 2.0;
            let y0 = cy - k - gap / 2.0;
            let orange = hex("#ff9f0a");
            let grey = hex("#5b5d63");
            let lw = 4.2 * u;
            for (i, color) in [grey, orange, grey, orange].iter().enumerate() {
                let kx = x0 + (i % 2) as f32 * (k + gap);
                let ky = y0 + (i / 2) as f32 * (k + gap);
                c.fill_rrect(kx, ky, k, k, k / 2.0, *color);
                let (mx, my) = (kx + k / 2.0, ky + k / 2.0);
                let a = k * 0.22;
                match i {
                    0 => polyline(c, &[(mx - a, my), (mx + a, my)], lw, white),
                    1 => {
                        polyline(c, &[(mx - a, my), (mx + a, my)], lw, white);
                        polyline(c, &[(mx, my - a), (mx, my + a)], lw, white);
                    }
                    2 => {
                        polyline(c, &[(mx - a, my - a), (mx + a, my + a)], lw, white);
                        polyline(c, &[(mx - a, my + a), (mx + a, my - a)], lw, white);
                    }
                    _ => {
                        polyline(
                            c,
                            &[(mx - a, my - a * 0.45), (mx + a, my - a * 0.45)],
                            lw,
                            white,
                        );
                        polyline(
                            c,
                            &[(mx - a, my + a * 0.45), (mx + a, my + a * 0.45)],
                            lw,
                            white,
                        );
                    }
                }
            }
        }
        Art::Store => {
            // Shopping bag with handle.
            let (x, y, bw, bh) = (cx - 26.0 * u, cy - 14.0 * u, 52.0 * u, 44.0 * u);
            c.fill_rrect_vgrad(x, y, bw, bh, 7.0 * u, white, hex("#dbe9ff"));
            let lw = 5.0 * u;
            let pts: Vec<(f32, f32)> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::PI * i as f32 / 12.0;
                    (cx - 13.0 * u * a.cos(), y - 14.0 * u * a.sin() + 2.0 * u)
                })
                .collect();
            polyline(c, &pts, lw, white);
            c.fill_circle(
                cx - 13.0 * u,
                y + 10.0 * u,
                3.0 * u,
                accent.mix(hex("#1559e6"), 0.7),
            );
            c.fill_circle(
                cx + 13.0 * u,
                y + 10.0 * u,
                3.0 * u,
                accent.mix(hex("#1559e6"), 0.7),
            );
        }
        Art::TrashEmpty | Art::TrashFull => {}
    }
}

fn ring(c: &mut Canvas, cx: f32, cy: f32, r: f32, w: f32, color: Rgba) {
    let e = r + w;
    raster(c, cx - e, cy - e, 2.0 * e, 2.0 * e, color, |px, py| {
        (((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r).abs() - w / 2.0
    });
}

/// Outline of an axis-aligned ellipse (approximate distance).
fn ellipse_ring(c: &mut Canvas, cx: f32, cy: f32, rx: f32, ry: f32, w: f32, color: Rgba) {
    raster(
        c,
        cx - rx - w,
        cy - ry - w,
        2.0 * (rx + w),
        2.0 * (ry + w),
        color,
        |px, py| {
            let (dx, dy) = ((px - cx) / rx, (py - cy) / ry);
            let k = (dx * dx + dy * dy).sqrt();
            ((k - 1.0) * rx.min(ry)).abs() - w / 2.0
        },
    );
}

/// A gear with eight teeth and a hole.
fn gear(c: &mut Canvas, cx: f32, cy: f32, r: f32, light: Rgba, dark: Rgba) {
    let teeth = 8.0;
    raster(c, cx - r, cy - r, 2.0 * r, 2.0 * r, light, |px, py| {
        let (dx, dy) = (px - cx, py - cy);
        let d = (dx * dx + dy * dy).sqrt();
        let a = dy.atan2(dx);
        // Square-ish teeth: outer radius switches with the angle.
        let phase = ((a * teeth / std::f32::consts::TAU).rem_euclid(1.0) - 0.5).abs();
        let outer = if phase < 0.25 { r } else { r * 0.8 };
        let hole = r * 0.3;
        (d - outer).max(hole - d)
    });
    ring(c, cx, cy, r * 0.55, r * 0.06, dark.alpha(0.35));
}

/// A macOS-style dock bin: translucent can with ribs, papers when full.
fn trash(c: &mut Canvas, s: f32, full: bool) {
    let u = s / 100.0;
    let (top, bottom) = (14.0 * u, 92.0 * u);
    let (tw, bw) = (64.0 * u, 52.0 * u);
    let cx = s / 2.0;
    c.shadow_rrect(
        cx - bw / 2.0,
        bottom - 6.0 * u,
        bw,
        8.0 * u,
        4.0 * u,
        4.0 * u,
        Rgba::BLACK.alpha(0.25),
    );
    // Can body: trapezoid via its distance in x per row.
    let body = Rgba::rgba(236, 240, 246, 215);
    raster(c, cx - tw / 2.0, top, tw, bottom - top, body, |px, py| {
        let t = ((py - top) / (bottom - top)).clamp(0.0, 1.0);
        let half = tw / 2.0 + (bw - tw) / 2.0 * t;
        let side = (px - cx).abs() - half;
        let vert = (top - py).max(py - bottom);
        side.max(vert)
    });
    // Ribs.
    let rib = Rgba::rgba(150, 158, 172, 150);
    for i in -2..=2 {
        let x0 = cx + i as f32 * 10.0 * u;
        let x1 = cx + i as f32 * 8.2 * u;
        polyline(
            c,
            &[(x0, top + 10.0 * u), (x1, bottom - 8.0 * u)],
            2.2 * u,
            rib,
        );
    }
    // Rim.
    c.fill_rrect_vgrad(
        cx - tw / 2.0 - 3.0 * u,
        top - 4.0 * u,
        tw + 6.0 * u,
        9.0 * u,
        4.5 * u,
        Rgba::rgb(250, 251, 253),
        Rgba::rgb(196, 202, 212),
    );
    if full {
        let paper = Rgba::rgb(255, 255, 255);
        let edge = Rgba::rgba(170, 176, 188, 200);
        for (dx, dy, r) in [(-14.0, -8.0, 11.0), (8.0, -12.0, 12.0), (0.0, -2.0, 10.0)] {
            let (px, py, rr) = (cx + dx * u, top + dy * u, r * u);
            c.fill_circle(px, py, rr, paper);
            ring(c, px, py, rr * 0.6, (0.9 * u).max(0.8), edge);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_windows_apps() {
        assert_eq!(
            for_source("path:C:\\Windows\\explorer.exe"),
            Some(Art::Files)
        );
        assert_eq!(
            for_source("app:Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
            Some(Art::Calculator)
        );
        assert_eq!(
            for_source("app:Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
            Some(Art::Terminal)
        );
        assert_eq!(
            for_source("path:C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe"),
            Some(Art::Browser)
        );
        assert_eq!(for_source(TRASH_FULL), Some(Art::TrashFull));
        assert_eq!(
            for_source("path:C:\\Users\\x\\Start Menu\\Programs\\File Explorer.lnk"),
            Some(Art::Files)
        );
        assert_eq!(
            for_source("path:C:\\x\\AquaShell\\AquaShell Setup Wizard.lnk"),
            Some(Art::AquaShell)
        );
        assert_eq!(for_source("path:C:\\x\\Restore Windows Explorer.lnk"), None);
        assert_eq!(for_source("path:C:\\Games\\game.exe"), None);
    }

    #[test]
    fn every_icon_draws_something() {
        let all = [
            Art::AquaShell,
            Art::Files,
            Art::Browser,
            Art::Terminal,
            Art::Settings,
            Art::Music,
            Art::Photos,
            Art::Mail,
            Art::Notes,
            Art::Calculator,
            Art::Store,
            Art::TrashEmpty,
            Art::TrashFull,
        ];
        for art in all {
            let b = render(art, 64, Rgba::rgb(10, 132, 255));
            let opaque = b.px.iter().filter(|p| *p >> 24 > 200).count();
            assert!(opaque > 64 * 64 / 5, "{art:?} is nearly empty");
        }
    }
}

#[cfg(test)]
mod sheet {
    use super::*;

    #[test]
    fn maps_english_and_german_names() {
        let m = for_source;
        let lnk =
            |n: &str| format!(r"path:C:\ProgramData\Microsoft\Windows\Start Menu\Programs\{n}.lnk");
        assert_eq!(m(&lnk("File Explorer")), Some(Art::Files));
        assert_eq!(m(&lnk("Datei-Explorer")), Some(Art::Files));
        assert_eq!(m(r"path:C:\Windows\explorer.exe"), Some(Art::Files));
        assert_eq!(m(&lnk(r"System Tools\Command Prompt")), Some(Art::Terminal));
        assert_eq!(m(&lnk("Eingabeaufforderung")), Some(Art::Terminal));
        assert_eq!(
            m(&lnk(r"Windows PowerShell\Windows PowerShell 5.1")),
            Some(Art::Terminal)
        );
        assert_eq!(
            m(&lnk(r"Windows PowerShell\Windows PowerShell ISE 5.1")),
            None
        );
        assert_eq!(
            m("app:Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
            Some(Art::Terminal)
        );
        assert_eq!(m(&lnk("Firefox")), Some(Art::Browser));
        assert_eq!(m(&lnk("Firefox Privater Modus")), Some(Art::Browser));
        assert_eq!(
            m(r"path:C:\Program Files\Google\Chrome\Application\chrome.exe"),
            Some(Art::Browser)
        );
        assert_eq!(m(&lnk("Microsoft Edge")), Some(Art::Browser));
        assert_eq!(
            m("app:windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"),
            Some(Art::Settings)
        );
        assert_eq!(m("path:ms-settings:"), Some(Art::Settings));
        assert_eq!(m(&lnk("Einstellungen")), Some(Art::Settings));
        assert_eq!(
            m(&lnk(r"Accessories\Windows Media Player Legacy")),
            Some(Art::Music)
        );
        assert_eq!(
            m("app:Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"),
            Some(Art::Music)
        );
        assert_eq!(
            m("app:Microsoft.Windows.Photos_8wekyb3d8bbwe!App"),
            Some(Art::Photos)
        );
        assert_eq!(
            m("app:Microsoft.OutlookForWindows_8wekyb3d8bbwe!Microsoft.OutlookforWindows"),
            Some(Art::Mail)
        );
        assert_eq!(
            m("app:Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
            Some(Art::Notes)
        );
        assert_eq!(
            m("app:Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
            Some(Art::Calculator)
        );
        assert_eq!(m(&lnk("Rechner")), Some(Art::Calculator));
        assert_eq!(
            m("app:Microsoft.WindowsStore_8wekyb3d8bbwe!App"),
            Some(Art::Store)
        );
        assert_eq!(
            m(&lnk(r"AquaShell\AquaShell-Einstellungen")),
            Some(Art::AquaShell)
        );
        assert_eq!(m(r"path:C:\Apps\Code.exe"), None);
        assert_eq!(m("app:SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), None);
    }

    /// Writes every icon at 128 px to the BMP named by `AQUASHELL_ICON_SHEET`
    /// for a visual check: `cargo test -- --ignored icon_sheet`.
    #[test]
    #[ignore]
    fn icon_sheet() {
        let Ok(path) = std::env::var("AQUASHELL_ICON_SHEET") else {
            return;
        };
        let all = [
            Art::Files,
            Art::Browser,
            Art::Terminal,
            Art::Settings,
            Art::Music,
            Art::Photos,
            Art::Mail,
            Art::Notes,
            Art::Calculator,
            Art::Store,
            Art::TrashEmpty,
            Art::TrashFull,
            Art::AquaShell,
        ];
        let (cell, cols) = (144i32, 7i32);
        let rows = (all.len() as i32 + cols - 1) / cols;
        let (w, h) = (cell * cols, cell * rows);
        let mut px = vec![0xFF5A6E8Cu32; (w * h) as usize];
        for (i, art) in all.iter().enumerate() {
            let b = render(*art, 128, Rgba::rgb(10, 132, 255));
            let (ox, oy) = ((i as i32 % cols) * cell + 8, (i as i32 / cols) * cell + 8);
            for y in 0..128 {
                for x in 0..128 {
                    let s = b.px[(y * 128 + x) as usize];
                    let a = (s >> 24) as f32 / 255.0;
                    let d = &mut px[((oy + y) * w + ox + x) as usize];
                    let ch = |sh: u32| -> u32 {
                        let sv = ((s >> sh) & 0xFF) as f32;
                        let dv = ((*d >> sh) & 0xFF) as f32;
                        ((sv + dv * (1.0 - a)).min(255.0) as u32) << sh
                    };
                    *d = 0xFF00_0000 | ch(16) | ch(8) | ch(0);
                }
            }
        }
        let mut out = Vec::new();
        let size = 54 + px.len() as u32 * 4;
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&(-h).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&[0; 24]);
        for p in px {
            out.extend_from_slice(&p.to_le_bytes());
        }
        std::fs::write(path, out).unwrap();
    }
}
