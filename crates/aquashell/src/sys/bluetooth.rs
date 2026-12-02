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

//! Bluetooth status: radio state through WinRT `Windows.Devices.Radios`
//! (falling back to the classic Bluetooth API) and paired / connected
//! devices through `BluetoothFindFirstDevice`. Worker thread only.

use windows_sys::Win32::Devices::Bluetooth::{
    BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindFirstRadio,
    BluetoothFindNextDevice, BluetoothFindRadioClose, BLUETOOTH_DEVICE_INFO,
    BLUETOOTH_DEVICE_SEARCH_PARAMS, BLUETOOTH_FIND_RADIO_PARAMS,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};

use super::radios;

/// What a device is, decoded from its Class of Device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeviceKind {
    Headphones,
    Speaker,
    Keyboard,
    Mouse,
    Gamepad,
    Phone,
    Computer,
    #[default]
    Other,
}

impl DeviceKind {
    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Headphones => "headphones",
            DeviceKind::Speaker => "speaker",
            DeviceKind::Keyboard => "keyboard",
            DeviceKind::Mouse => "mouse",
            DeviceKind::Gamepad => "game controller",
            DeviceKind::Phone => "phone",
            DeviceKind::Computer => "computer",
            DeviceKind::Other => "device",
        }
    }
}

/// Decodes a Bluetooth Class of Device (major / minor class bits).
pub fn kind_from_class(cod: u32) -> DeviceKind {
    let major = (cod >> 8) & 0x1F;
    let minor = (cod >> 2) & 0x3F;
    match major {
        0x01 => DeviceKind::Computer,
        0x02 => DeviceKind::Phone,
        0x04 => match minor {
            0x05 | 0x07 | 0x0A => DeviceKind::Speaker,
            _ => DeviceKind::Headphones,
        },
        0x05 => match (minor >> 4, minor & 0x0F) {
            (_, 0x01) | (_, 0x02) => DeviceKind::Gamepad,
            (0x02, _) => DeviceKind::Mouse,
            (0x01, _) | (0x03, _) => DeviceKind::Keyboard,
            _ => DeviceKind::Other,
        },
        _ => DeviceKind::Other,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub address: u64,
    pub connected: bool,
    pub kind: DeviceKind,
}

/// Cached Bluetooth status.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BtState {
    /// A Bluetooth radio exists.
    pub available: bool,
    pub power: bool,
    /// Paired devices, connected ones first.
    pub devices: Vec<Device>,
}

impl BtState {
    pub fn connected_count(&self) -> usize {
        self.devices.iter().filter(|d| d.connected).count()
    }
}

/// Plain-English status for `aquashellctl bluetooth`.
pub fn describe_state(s: &BtState) -> String {
    if !s.available {
        return "Bluetooth: no Bluetooth radio found".into();
    }
    if !s.power {
        return "Bluetooth: off".into();
    }
    let n = s.connected_count();
    let mut lines = vec![match n {
        0 => "Bluetooth: on, no devices connected".to_string(),
        1 => "Bluetooth: on, 1 device connected".to_string(),
        n => format!("Bluetooth: on, {n} devices connected"),
    }];
    for d in &s.devices {
        lines.push(format!(
            "  {}: {} ({})",
            if d.connected { "Connected" } else { "Paired" },
            d.name,
            d.kind.label()
        ));
    }
    lines.join("\n")
}

/// Status line for the CLI (cached; never blocks the UI for long).
pub fn describe() -> String {
    let snap = super::network_status();
    if !snap.network_ready {
        return "Bluetooth: status not available yet".into();
    }
    describe_state(&snap.bluetooth)
}

/// Classic API: is there at least one (switched on) radio?
fn classic_radio_present() -> bool {
    let params = BLUETOOTH_FIND_RADIO_PARAMS {
        dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
    };
    let mut radio: HANDLE = std::ptr::null_mut();
    let find = unsafe { BluetoothFindFirstRadio(&params, &mut radio) };
    if find.is_null() {
        return false;
    }
    unsafe {
        if !radio.is_null() {
            CloseHandle(radio);
        }
        BluetoothFindRadioClose(find);
    }
    true
}

fn devices() -> Vec<Device> {
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: 1,
        fReturnRemembered: 1,
        fReturnUnknown: 0,
        fReturnConnected: 1,
        fIssueInquiry: 0,
        cTimeoutMultiplier: 0,
        hRadio: std::ptr::null_mut(),
    };
    let mut info: BLUETOOTH_DEVICE_INFO = unsafe { std::mem::zeroed() };
    info.dwSize = std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32;
    let find = unsafe { BluetoothFindFirstDevice(&params, &mut info) };
    if find.is_null() {
        return Vec::new();
    }
    let mut out: Vec<Device> = Vec::new();
    loop {
        let address = unsafe { info.Address.Anonymous.ullLong };
        let name = crate::os::from_wide(&info.szName);
        if !out.iter().any(|d| d.address == address) && !name.is_empty() {
            out.push(Device {
                name,
                address,
                connected: info.fConnected != 0,
                kind: kind_from_class(info.ulClassofDevice),
            });
        }
        if out.len() >= 64 {
            break;
        }
        info = unsafe { std::mem::zeroed() };
        info.dwSize = std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32;
        if unsafe { BluetoothFindNextDevice(find, &mut info) } == 0 {
            break;
        }
    }
    unsafe { BluetoothFindDeviceClose(find) };
    out.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// Reads the Bluetooth state (blocking, worker thread only).
pub fn query() -> BtState {
    let (available, power) = match radios::state(radios::Kind::Bluetooth) {
        Some(on) => (true, on),
        // WinRT unavailable: the classic API only sees radios that are on.
        None => {
            let present = classic_radio_present();
            (present, present)
        }
    };
    BtState {
        available,
        power,
        devices: if available && power {
            devices()
        } else {
            Vec::new()
        },
    }
}

/// Switches the Bluetooth radio on or off.
pub fn set_power(on: bool) -> Result<(), String> {
    radios::set(radios::Kind::Bluetooth, on)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_of_device() {
        // Headphones (audio/video, minor 6), e.g. 0x240418.
        assert_eq!(kind_from_class(0x24_0418), DeviceKind::Headphones);
        // Loudspeaker (audio/video, minor 5).
        assert_eq!(kind_from_class(0x24_0414), DeviceKind::Speaker);
        // Keyboard (peripheral 0x540).
        assert_eq!(kind_from_class(0x00_0540), DeviceKind::Keyboard);
        // Mouse (peripheral 0x580).
        assert_eq!(kind_from_class(0x00_0580), DeviceKind::Mouse);
        // Gamepad (peripheral 0x508).
        assert_eq!(kind_from_class(0x00_0508), DeviceKind::Gamepad);
        assert_eq!(kind_from_class(0x5A_020C), DeviceKind::Phone);
        assert_eq!(kind_from_class(0x10_010C), DeviceKind::Computer);
        assert_eq!(kind_from_class(0), DeviceKind::Other);
    }

    #[test]
    fn status_text() {
        assert_eq!(
            describe_state(&BtState::default()),
            "Bluetooth: no Bluetooth radio found"
        );
        let s = BtState {
            available: true,
            power: true,
            devices: vec![
                Device {
                    name: "Buds".into(),
                    address: 1,
                    connected: true,
                    kind: DeviceKind::Headphones,
                },
                Device {
                    name: "Keys".into(),
                    address: 2,
                    connected: false,
                    kind: DeviceKind::Keyboard,
                },
            ],
        };
        assert_eq!(
            describe_state(&s),
            "Bluetooth: on, 1 device connected\n  Connected: Buds (headphones)\n  Paired: Keys (keyboard)"
        );
    }
}
