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

//! Status menus of the bar: Wi-Fi, Bluetooth, Sound, Battery and Clock.
//! They are built from the cached `sys` snapshot and rebuilt in place
//! (`popover::update`) whenever a worker reports new data.

use std::cell::RefCell;

use super::super::glyphs::Glyph;
use super::super::popover::{self, Entry, Live};
use super::Slot;
use crate::sys::bluetooth::{BtState, DeviceKind};
use crate::sys::wifi::{self, WifiState};
use crate::sys::{self, NetJob};

const CMD_POWER: u32 = 1;
const CMD_SETTINGS: u32 = 2;
const CMD_MUTE: u32 = 3;
const CMD_VOLUME: u32 = 4;
const CMD_LOCATION: u32 = 5;
const CMD_ITEM_BASE: u32 = 100;

thread_local! {
    /// SSID (and whether it is known) behind each network row id.
    static NETWORKS: RefCell<Vec<(String, bool)>> = const { RefCell::new(Vec::new()) };
}

/// Wi-Fi menu rows and the network behind each `CMD_ITEM_BASE + i` id.
pub(crate) fn wifi_entries(s: &WifiState, ready: bool) -> (Vec<Entry>, Vec<(String, bool)>) {
    let mut entries = vec![Entry::toggle(CMD_POWER, "Wi-Fi", s.power)];
    let mut ids = Vec::new();
    if !ready {
        entries.push(Entry::enabled(0, "Looking for networks\u{2026}", false));
    } else if !s.available {
        entries.push(Entry::enabled(0, "No Wi-Fi adapter", false));
    } else if s.power && s.location_blocked {
        // Windows hides network details while Location Services are off.
        entries.push(Entry::Separator);
        if let Some((ssid, signal)) = &s.connected {
            // The name comes from the network list manager (if known).
            let name = if ssid.is_empty() { "Connected" } else { ssid };
            entries.push(Entry::header("Current Network"));
            entries.push(
                Entry::checked(0, name.to_string(), true)
                    .glyph(Glyph::Wifi(wifi::bars(*signal).max(1), true)),
            );
            entries.push(Entry::Separator);
        }
        entries.push(Entry::header("Other networks are hidden by Windows"));
        entries.push(Entry::item(
            CMD_LOCATION,
            "Turn On Location Services\u{2026}",
        ));
    } else if s.power {
        let mut push = |entries: &mut Vec<Entry>, n: &wifi::Network| {
            let id = CMD_ITEM_BASE + ids.len() as u32;
            ids.push((n.ssid.clone(), n.known));
            let mut e = Entry::checked(id, n.ssid.clone(), n.connected)
                .glyph(Glyph::Wifi(wifi::bars(n.signal).max(1), true));
            if n.secured {
                e = e.trailing(Glyph::Lock);
            }
            entries.push(e);
        };
        let known: Vec<_> = s.networks.iter().filter(|n| n.known).collect();
        let other: Vec<_> = s.networks.iter().filter(|n| !n.known).collect();
        if !known.is_empty() {
            entries.push(Entry::Separator);
            entries.push(Entry::header(if known.len() == 1 {
                "Known Network"
            } else {
                "Known Networks"
            }));
            for n in known {
                push(&mut entries, n);
            }
        }
        entries.push(Entry::Separator);
        entries.push(Entry::header("Other Networks"));
        if other.is_empty() {
            entries.push(Entry::enabled(0, "No other networks", false));
        }
        for n in other.into_iter().take(12) {
            push(&mut entries, n);
        }
    }
    entries.push(Entry::Separator);
    entries.push(Entry::item(CMD_SETTINGS, "Wi-Fi Settings\u{2026}"));
    (entries, ids)
}

fn device_glyph(kind: DeviceKind) -> Glyph {
    match kind {
        DeviceKind::Headphones | DeviceKind::Speaker => Glyph::Headphones,
        DeviceKind::Keyboard => Glyph::Keyboard,
        DeviceKind::Mouse => Glyph::Mouse,
        _ => Glyph::Bluetooth,
    }
}

pub(crate) fn bluetooth_entries(s: &BtState) -> Vec<Entry> {
    let mut entries = vec![Entry::toggle(CMD_POWER, "Bluetooth", s.power)];
    if s.power {
        entries.push(Entry::Separator);
        entries.push(Entry::header("Devices"));
        if s.devices.is_empty() {
            entries.push(Entry::enabled(0, "No paired devices", false));
        }
        for (i, d) in s.devices.iter().take(12).enumerate() {
            entries.push(
                Entry::checked(CMD_ITEM_BASE + i as u32, d.name.clone(), d.connected)
                    .glyph(device_glyph(d.kind))
                    .detail(if d.connected { "Connected" } else { "" }),
            );
        }
    }
    entries.push(Entry::Separator);
    entries.push(Entry::item(CMD_SETTINGS, "Bluetooth Settings\u{2026}"));
    entries
}

fn volume_entries(s: &sys::Snapshot) -> Vec<Entry> {
    let a = s.audio;
    let mut entries = vec![Entry::header("Sound")];
    if a.available || !s.control_ready {
        entries.push(Entry::slider(
            CMD_VOLUME,
            a.level,
            Glyph::Speaker(a.level, a.muted),
        ));
        entries.push(Entry::toggle(CMD_MUTE, "Mute", a.muted));
    } else {
        entries.push(Entry::enabled(0, "No output device", false));
    }
    entries.push(Entry::Separator);
    entries.push(Entry::item(CMD_SETTINGS, "Sound Settings\u{2026}"));
    entries
}

fn battery_entries() -> Vec<Entry> {
    let mut entries = Vec::new();
    match super::battery() {
        Some((pct, charging)) => {
            entries.push(Entry::header(format!("Battery {pct}%")));
            entries.push(Entry::enabled(
                0,
                if charging {
                    "Power Source: Power Adapter"
                } else {
                    "Power Source: Battery"
                },
                false,
            ));
        }
        None => entries.push(Entry::enabled(0, "No battery", false)),
    }
    entries.push(Entry::Separator);
    entries.push(Entry::item(CMD_SETTINGS, "Battery Settings\u{2026}"));
    entries
}

fn clock_entries() -> Vec<Entry> {
    let now = crate::clock::now();
    vec![
        Entry::header(crate::clock::format(&now, "%A, %B %-d, %Y")),
        Entry::enabled(0, crate::clock::format(&now, "%-I:%M:%S %p"), false),
        Entry::Separator,
        Entry::item(CMD_SETTINGS, "Date & Time Settings\u{2026}"),
    ]
}

fn build(slot: Slot) -> Option<Vec<Entry>> {
    let snap = sys::snapshot();
    Some(match slot {
        Slot::Wifi => {
            let (entries, ids) = wifi_entries(&snap.wifi, snap.network_ready);
            NETWORKS.with(|n| *n.borrow_mut() = ids);
            entries
        }
        Slot::Bluetooth => bluetooth_entries(&snap.bluetooth),
        Slot::Volume => volume_entries(&snap),
        Slot::Battery => battery_entries(),
        Slot::Clock => clock_entries(),
        _ => return None,
    })
}

/// Rebuilds the open status menu after new data arrived.
pub fn refresh(slot: Slot) {
    if let Some(entries) = build(slot) {
        popover::update(&entries);
    }
}

pub fn show_wifi(x: i32, y: i32, up: bool) {
    sys::request(NetJob::Scan);
    let Some(entries) = build(Slot::Wifi) else {
        return;
    };
    let pick = popover::popup_live(&entries, x, y, up, &mut |e| {
        if let Live::Toggle(CMD_POWER, on) = e {
            sys::request(NetJob::WifiPower(on));
        }
    });
    match pick {
        Some(CMD_LOCATION) => {
            crate::os::shell_open(wifi::LOCATION_SETTINGS, None);
        }
        Some(CMD_SETTINGS) => {
            crate::os::shell_open("ms-settings:network-wifi", None);
        }
        Some(id) if id >= CMD_ITEM_BASE => {
            let net = NETWORKS.with(|n| n.borrow().get((id - CMD_ITEM_BASE) as usize).cloned());
            let connected = sys::snapshot()
                .wifi
                .connected
                .is_some_and(|(ssid, _)| Some(&ssid) == net.as_ref().map(|n| &n.0));
            match net {
                Some(_) if connected => {}
                Some((ssid, true)) => {
                    super::show_status(format!("Joining \u{201c}{ssid}\u{201d}\u{2026}"));
                    sys::request(NetJob::WifiConnect(ssid));
                }
                // Unknown networks need a password: let Windows ask for it.
                Some((_, false)) => {
                    crate::os::shell_open("ms-settings:network-wifi", None);
                }
                None => {}
            }
        }
        _ => {}
    }
}

pub fn show_bluetooth(x: i32, y: i32, up: bool) {
    sys::request(NetJob::Refresh);
    let Some(entries) = build(Slot::Bluetooth) else {
        return;
    };
    let pick = popover::popup_live(&entries, x, y, up, &mut |e| {
        if let Live::Toggle(CMD_POWER, on) = e {
            sys::request(NetJob::BluetoothPower(on));
        }
    });
    // Connecting arbitrary profiles is not exposed by a public API:
    // device rows and "Settings" open the Bluetooth page.
    if matches!(pick, Some(id) if id == CMD_SETTINGS || id >= CMD_ITEM_BASE) {
        crate::os::shell_open("ms-settings:bluetooth", None);
    }
}

pub fn show_volume(x: i32, y: i32, up: bool) {
    let Some(entries) = build(Slot::Volume) else {
        return;
    };
    let pick = popover::popup_live(&entries, x, y, up, &mut |e| match e {
        Live::Slide(CMD_VOLUME, v) => {
            sys::set_volume(v);
            super::invalidate();
        }
        Live::Toggle(CMD_MUTE, m) => {
            sys::set_mute(m);
            super::invalidate();
        }
        _ => {}
    });
    if pick == Some(CMD_SETTINGS) {
        crate::os::shell_open("ms-settings:sound", None);
    }
}

pub fn show_battery(x: i32, y: i32, up: bool) {
    if popover::popup(&battery_entries(), x, y, up) == Some(CMD_SETTINGS) {
        crate::os::shell_open("ms-settings:batterysaver", None);
    }
}

pub fn show_clock(x: i32, y: i32, up: bool) {
    if popover::popup(&clock_entries(), x, y, up) == Some(CMD_SETTINGS) {
        crate::os::shell_open("ms-settings:dateandtime", None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::wifi::{merge_networks, RawNetwork};

    fn kinds(entries: &[Entry]) -> Vec<&'static str> {
        entries
            .iter()
            .map(|e| match e {
                Entry::Item { .. } => "item",
                Entry::Separator => "sep",
                Entry::Header(_) => "header",
                Entry::Toggle { .. } => "toggle",
                Entry::Slider { .. } => "slider",
            })
            .collect()
    }

    #[test]
    fn wifi_menu_groups_networks() {
        let raw = |ssid: &str, profile: &str, connected| RawNetwork {
            ssid: ssid.into(),
            signal: 70,
            secured: true,
            profile: profile.into(),
            connected,
        };
        let s = WifiState {
            available: true,
            power: true,
            connected: Some(("Home".into(), 70)),
            networks: merge_networks(vec![raw("Home", "Home", true), raw("Cafe", "", false)]),
            adapter: String::new(),
            location_blocked: false,
        };
        let (entries, ids) = wifi_entries(&s, true);
        assert_eq!(
            kinds(&entries),
            ["toggle", "sep", "header", "item", "sep", "header", "item", "sep", "item"]
        );
        assert_eq!(
            ids,
            vec![("Home".to_string(), true), ("Cafe".to_string(), false)]
        );
        if let Entry::Item { checked, id, .. } = &entries[3] {
            assert!(*checked);
            assert_eq!(*id, CMD_ITEM_BASE);
        }
    }

    #[test]
    fn wifi_menu_when_off() {
        let s = WifiState {
            available: true,
            ..Default::default()
        };
        let (entries, ids) = wifi_entries(&s, true);
        assert_eq!(kinds(&entries), ["toggle", "sep", "item"]);
        assert!(ids.is_empty());
    }

    #[test]
    fn bluetooth_menu() {
        let s = BtState {
            available: true,
            power: true,
            devices: vec![],
        };
        assert_eq!(
            kinds(&bluetooth_entries(&s)),
            ["toggle", "sep", "header", "item", "sep", "item"]
        );
    }
}
