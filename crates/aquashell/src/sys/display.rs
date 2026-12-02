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

//! Display brightness.
//!
//! Built-in panels (laptops) are driven through WMI
//! (`root\WMI: WmiMonitorBrightness / WmiMonitorBrightnessMethods`),
//! external monitors through DDC/CI (`dxva2.dll`). Both are slow, so this
//! module is only used by the control worker thread.

use windows::core::{w, BSTR, PCWSTR, VARIANT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoSetProxyBlanket, CLSCTX_INPROC_SERVER, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemContext, IWbemLocator, IWbemServices, WbemLocator,
    WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE,
};
use windows_sys::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
};
use windows_sys::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;
const WBEM_TIMEOUT_MS: i32 = 3000;

/// Cached display status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisplayState {
    /// Brightness can be read and changed on at least one display.
    pub supported: bool,
    /// Percent 0..=100.
    pub brightness: u8,
}

/// Maps a raw DDC/CI value into percent.
pub fn to_percent(value: u32, min: u32, max: u32) -> u8 {
    if max <= min {
        return 100;
    }
    let v = value.clamp(min, max) - min;
    ((v as u64 * 100 + (max - min) as u64 / 2) / (max - min) as u64) as u8
}

/// Maps percent into a raw DDC/CI value.
pub fn from_percent(percent: u8, min: u32, max: u32) -> u32 {
    if max <= min {
        return min;
    }
    min + ((percent.min(100) as u64 * (max - min) as u64 + 50) / 100) as u32
}

/// External monitors with DDC/CI brightness support.
struct Ddc {
    monitors: Vec<PHYSICAL_MONITOR>,
    /// `(index, min, max)` of the monitors that answered.
    ranges: Vec<(usize, u32, u32)>,
}

impl Ddc {
    fn open() -> Option<Ddc> {
        unsafe extern "system" fn collect(h: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
            let list = &mut *(lp as *mut Vec<HMONITOR>);
            list.push(h);
            1
        }
        let mut handles: Vec<HMONITOR> = Vec::new();
        unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(collect),
                &mut handles as *mut Vec<HMONITOR> as LPARAM,
            )
        };
        let mut monitors = Vec::new();
        for h in handles {
            let mut n = 0u32;
            if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(h, &mut n) } == 0 || n == 0 {
                continue;
            }
            let mut buf: Vec<PHYSICAL_MONITOR> = vec![unsafe { std::mem::zeroed() }; n as usize];
            if unsafe { GetPhysicalMonitorsFromHMONITOR(h, n, buf.as_mut_ptr()) } != 0 {
                monitors.extend(buf);
            }
        }
        let mut ranges = Vec::new();
        for (i, m) in monitors.iter().enumerate() {
            let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
            if unsafe { GetMonitorBrightness(m.hPhysicalMonitor, &mut min, &mut cur, &mut max) }
                != 0
                && max > min
            {
                ranges.push((i, min, max));
            }
        }
        let ddc = Ddc { monitors, ranges };
        (!ddc.ranges.is_empty()).then_some(ddc)
    }

    fn get(&self) -> Option<u8> {
        let &(i, _, _) = self.ranges.first()?;
        let m = self.monitors.get(i)?;
        let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
        (unsafe { GetMonitorBrightness(m.hPhysicalMonitor, &mut min, &mut cur, &mut max) } != 0)
            .then(|| to_percent(cur, min, max))
    }

    fn set(&self, percent: u8) -> bool {
        let mut ok = false;
        for &(i, min, max) in &self.ranges {
            if let Some(m) = self.monitors.get(i) {
                ok |= unsafe {
                    SetMonitorBrightness(m.hPhysicalMonitor, from_percent(percent, min, max))
                } != 0;
            }
        }
        ok
    }
}

impl Drop for Ddc {
    fn drop(&mut self) {
        if !self.monitors.is_empty() {
            unsafe { DestroyPhysicalMonitors(self.monitors.len() as u32, self.monitors.as_ptr()) };
        }
    }
}

/// Built-in panel through WMI.
struct Wmi {
    svc: IWbemServices,
}

impl Wmi {
    fn open() -> Option<Wmi> {
        unsafe {
            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
            let svc = locator
                .ConnectServer(
                    &BSTR::from("ROOT\\WMI"),
                    &BSTR::new(),
                    &BSTR::new(),
                    &BSTR::new(),
                    0,
                    &BSTR::new(),
                    None::<&IWbemContext>,
                )
                .ok()?;
            let _ = CoSetProxyBlanket(
                &svc,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            );
            let wmi = Wmi { svc };
            // Only usable if a panel actually reports its brightness.
            wmi.get().map(|_| wmi)
        }
    }

    fn first(&self, query: &str) -> Option<IWbemClassObject> {
        unsafe {
            let flags =
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0);
            let items: IEnumWbemClassObject = self
                .svc
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from(query),
                    flags,
                    None::<&IWbemContext>,
                )
                .ok()?;
            let mut row = [None];
            let mut returned = 0u32;
            items
                .Next(WBEM_TIMEOUT_MS, &mut row, &mut returned)
                .ok()
                .ok()?;
            if returned == 0 {
                return None;
            }
            row[0].take()
        }
    }

    fn get(&self) -> Option<u8> {
        let obj =
            self.first("SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active=TRUE")?;
        let mut v = VARIANT::default();
        unsafe {
            obj.Get(w!("CurrentBrightness"), 0, &mut v, None, None)
                .ok()?
        };
        u32::try_from(&v).ok().map(|b| b.min(100) as u8)
    }

    fn set(&self, percent: u8) -> bool {
        self.try_set(percent).is_some()
    }

    fn try_set(&self, percent: u8) -> Option<()> {
        let instance =
            self.first("SELECT __PATH FROM WmiMonitorBrightnessMethods WHERE Active=TRUE")?;
        unsafe {
            let mut path = VARIANT::default();
            instance.Get(w!("__PATH"), 0, &mut path, None, None).ok()?;
            let path = BSTR::try_from(&path).ok()?;
            let mut class: Option<IWbemClassObject> = None;
            self.svc
                .GetObject(
                    &BSTR::from("WmiMonitorBrightnessMethods"),
                    WBEM_GENERIC_FLAG_TYPE(0),
                    None::<&IWbemContext>,
                    Some(&mut class),
                    None,
                )
                .ok()?;
            let mut in_sig: Option<IWbemClassObject> = None;
            class?
                .GetMethod(w!("WmiSetBrightness"), 0, &mut in_sig, std::ptr::null_mut())
                .ok()?;
            let params = in_sig?.SpawnInstance(0).ok()?;
            // uint32 properties take VT_I4, uint8 takes VT_UI1.
            params.Put(w!("Timeout"), 0, &VARIANT::from(0i32), 0).ok()?;
            params
                .Put(w!("Brightness"), 0, &VARIANT::from(percent.min(100)), 0)
                .ok()?;
            self.svc
                .ExecMethod(
                    &path,
                    &BSTR::from("WmiSetBrightness"),
                    WBEM_GENERIC_FLAG_TYPE(0),
                    None::<&IWbemContext>,
                    &params,
                    None,
                    None,
                )
                .ok()?;
        }
        Some(())
    }
}

/// Whichever brightness backend works on this machine.
#[derive(Default)]
pub struct Backend {
    wmi: Option<Wmi>,
    ddc: Option<Ddc>,
}

impl Backend {
    /// Re-detects the displays and reads the brightness.
    pub fn read(&mut self) -> DisplayState {
        if self.wmi.is_none() {
            self.wmi = Wmi::open();
        }
        if let Some(b) = self.wmi.as_ref().and_then(Wmi::get) {
            return DisplayState {
                supported: true,
                brightness: b,
            };
        }
        self.wmi = None;
        // Monitors may have been plugged in or out.
        self.ddc = Ddc::open();
        match self.ddc.as_ref().and_then(Ddc::get) {
            Some(b) => DisplayState {
                supported: true,
                brightness: b,
            },
            None => DisplayState::default(),
        }
    }

    pub fn set(&mut self, percent: u8) {
        if self.wmi.is_none() && self.ddc.is_none() {
            self.read();
        }
        if let Some(w) = &self.wmi {
            if w.set(percent) {
                return;
            }
        }
        if let Some(d) = &self.ddc {
            d.set(percent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddc_ranges() {
        assert_eq!(to_percent(50, 0, 100), 50);
        assert_eq!(to_percent(0, 0, 100), 0);
        assert_eq!(to_percent(120, 0, 100), 100);
        assert_eq!(to_percent(30, 10, 50), 50);
        assert_eq!(to_percent(5, 7, 7), 100);
        assert_eq!(from_percent(50, 10, 50), 30);
        assert_eq!(from_percent(100, 0, 255), 255);
        assert_eq!(from_percent(0, 3, 80), 3);
        for p in [0u8, 13, 50, 77, 100] {
            assert_eq!(to_percent(from_percent(p, 0, 100), 0, 100), p);
        }
    }
}
