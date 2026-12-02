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

//! Master volume of the default playback device through Core Audio
//! (`IAudioEndpointVolume`). Used only by the control worker thread.

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

/// Cached audio status.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioState {
    /// A default playback device exists.
    pub available: bool,
    /// Scalar volume 0.0..=1.0.
    pub level: f32,
    pub muted: bool,
}

/// Number of sound waves (0..=3) drawn next to the speaker glyph.
pub fn waves(level: f32, muted: bool) -> u8 {
    if muted || level <= 0.005 {
        0
    } else if level < 0.34 {
        1
    } else if level < 0.67 {
        2
    } else {
        3
    }
}

/// The default render endpoint, re-acquired whenever a call fails (the
/// user switched devices or unplugged a headset).
#[derive(Default)]
pub struct Endpoint {
    volume: Option<IAudioEndpointVolume>,
}

impl Endpoint {
    fn acquire() -> Option<IAudioEndpointVolume> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            device
                .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
                .ok()
        }
    }

    /// Runs `f` with a live endpoint, retrying once with a fresh one.
    fn with<T>(&mut self, f: impl Fn(&IAudioEndpointVolume) -> Option<T>) -> Option<T> {
        if self.volume.is_none() {
            self.volume = Self::acquire();
        }
        if let Some(r) = self.volume.as_ref().and_then(&f) {
            return Some(r);
        }
        self.volume = Self::acquire();
        self.volume.as_ref().and_then(f)
    }

    pub fn read(&mut self) -> AudioState {
        // The default device may have changed since the last poll.
        self.volume = Self::acquire();
        self.with(|v| unsafe {
            let level = v.GetMasterVolumeLevelScalar().ok()?;
            let muted = v.GetMute().ok()?.as_bool();
            Some(AudioState {
                available: true,
                level: level.clamp(0.0, 1.0),
                muted,
            })
        })
        .unwrap_or_default()
    }

    pub fn set_level(&mut self, level: f32) {
        let level = level.clamp(0.0, 1.0);
        self.with(|v| unsafe { v.SetMasterVolumeLevelScalar(level, std::ptr::null()).ok() });
    }

    pub fn set_mute(&mut self, muted: bool) {
        self.with(|v| unsafe { v.SetMute(muted, std::ptr::null()).ok() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_waves() {
        assert_eq!(waves(0.0, false), 0);
        assert_eq!(waves(0.8, true), 0);
        assert_eq!(waves(0.1, false), 1);
        assert_eq!(waves(0.5, false), 2);
        assert_eq!(waves(1.0, false), 3);
    }
}
