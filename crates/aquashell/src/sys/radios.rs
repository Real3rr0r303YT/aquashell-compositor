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

//! Radio on/off switches through WinRT `Windows.Devices.Radios` - the same
//! API the Windows quick settings use. It needs no elevation. All calls
//! block on async operations and must run on a worker (MTA) thread.

use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    WiFi,
    Bluetooth,
}

impl Kind {
    fn winrt(self) -> RadioKind {
        match self {
            Kind::WiFi => RadioKind::WiFi,
            Kind::Bluetooth => RadioKind::Bluetooth,
        }
    }
}

fn find(kind: Kind) -> windows::core::Result<Option<Radio>> {
    let radios = Radio::GetRadiosAsync()?.get()?;
    for i in 0..radios.Size()? {
        let r = radios.GetAt(i)?;
        if r.Kind()? == kind.winrt() {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

/// `Some(on)` if a radio of this kind exists, `None` if there is none or
/// the API is unavailable.
pub fn state(kind: Kind) -> Option<bool> {
    let radio = find(kind).ok()??;
    Some(radio.State().ok()? == RadioState::On)
}

/// Switches a radio on or off.
pub fn set(kind: Kind, on: bool) -> Result<(), String> {
    let access = Radio::RequestAccessAsync()
        .and_then(|op| op.get())
        .map_err(|e| format!("radio access: {e}"))?;
    if access != RadioAccessStatus::Allowed {
        return Err("radio access was denied".into());
    }
    let radio = find(kind)
        .map_err(|e| format!("radio list: {e}"))?
        .ok_or("no radio of this kind")?;
    let wanted = if on { RadioState::On } else { RadioState::Off };
    let result = radio
        .SetStateAsync(wanted)
        .and_then(|op| op.get())
        .map_err(|e| format!("radio switch: {e}"))?;
    if result == RadioAccessStatus::Allowed {
        Ok(())
    } else {
        Err("the radio refused the change".into())
    }
}
