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

//! Wi-Fi status through the Native Wifi API (`wlanapi.dll`).
//!
//! The DLL is loaded at runtime, so systems without the WLAN AutoConfig
//! component simply report "no adapter". Every function here blocks and is
//! only called from the network worker thread (see `sys::mod`).

use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::WiFi::{
    dot11_BSS_type_any, dot11_radio_state_off, dot11_radio_state_on, wlan_connection_mode_profile,
    wlan_interface_state_connected, wlan_intf_opcode_current_connection,
    wlan_intf_opcode_radio_state, DOT11_SSID, WLAN_AVAILABLE_NETWORK_CONNECTED,
    WLAN_AVAILABLE_NETWORK_HAS_PROFILE, WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_ATTRIBUTES,
    WLAN_INTERFACE_INFO_LIST, WLAN_PHY_RADIO_STATE, WLAN_RADIO_STATE,
};

use super::Library;

/// `WLAN_CONNECTION_PARAMETERS` (declared here because windows-sys gates it
/// behind the NDIS bindings, which are not needed otherwise).
#[repr(C)]
#[allow(non_snake_case, non_camel_case_types)]
struct WLAN_CONNECTION_PARAMETERS {
    wlanConnectionMode: i32,
    strProfile: *const u16,
    pDot11Ssid: *mut DOT11_SSID,
    pDesiredBssidList: *mut c_void,
    dot11BssType: i32,
    dwFlags: u32,
}

/// One network in range (merged across BSSIDs and profiles).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Network {
    pub ssid: String,
    /// Signal quality 0..=100.
    pub signal: u8,
    pub secured: bool,
    /// A saved profile exists ("Known Network").
    pub known: bool,
    pub connected: bool,
    /// Saved profile name (used by `connect`).
    pub profile: String,
}

/// Cached Wi-Fi status.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WifiState {
    /// A wireless adapter exists.
    pub available: bool,
    /// The radio is switched on.
    pub power: bool,
    /// SSID and signal quality of the current connection.
    pub connected: Option<(String, u8)>,
    pub networks: Vec<Network>,
    /// Adapter description, e.g. "Intel(R) Wi-Fi 6 AX201 160MHz".
    pub adapter: String,
    /// Windows hides SSIDs and networks because Location Services are off
    /// for desktop apps (Windows 11 24H2 and later).
    pub location_blocked: bool,
}

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_DATA: u32 = 13;

/// Settings page that grants desktop apps access to Wi-Fi details.
pub const LOCATION_SETTINGS: &str = "ms-settings:privacy-location";

fn access_error(rc: u32) -> String {
    if rc == ERROR_ACCESS_DENIED {
        "Windows denies access to Wi-Fi networks while Location Services are off".into()
    } else {
        format!("WlanGetAvailableNetworkList error {rc}")
    }
}

/// Number of signal arcs (0..=3) shown for a signal quality (0..=100).
/// Like macOS, a connected network always shows at least one arc.
pub fn bars(signal: u8) -> u8 {
    match signal {
        0 => 0,
        1..=33 => 1,
        34..=66 => 2,
        _ => 3,
    }
}

/// Raw entry from `WlanGetAvailableNetworkList` (pure data, testable).
#[derive(Debug, Clone, Default)]
pub struct RawNetwork {
    pub ssid: String,
    pub signal: u8,
    pub secured: bool,
    pub profile: String,
    pub connected: bool,
}

/// Merges duplicate SSIDs (one entry per profile and one without) and sorts
/// the list like macOS: connected first, then known, then by signal.
pub fn merge_networks(raw: Vec<RawNetwork>) -> Vec<Network> {
    let mut out: Vec<Network> = Vec::new();
    for r in raw {
        if r.ssid.trim().is_empty() {
            continue; // hidden network
        }
        match out.iter_mut().find(|n| n.ssid == r.ssid) {
            Some(n) => {
                n.signal = n.signal.max(r.signal);
                n.secured |= r.secured;
                n.connected |= r.connected;
                if n.profile.is_empty() && !r.profile.is_empty() {
                    n.profile = r.profile;
                    n.known = true;
                }
            }
            None => out.push(Network {
                known: !r.profile.is_empty(),
                ssid: r.ssid,
                signal: r.signal.min(100),
                secured: r.secured,
                connected: r.connected,
                profile: r.profile,
            }),
        }
    }
    out.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.known.cmp(&a.known))
            .then(b.signal.cmp(&a.signal))
            .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
    out
}

/// Plain-English status for `aquashellctl wifi`.
pub fn describe_state(s: &WifiState) -> String {
    if !s.available {
        return "Wi-Fi: no wireless adapter found".into();
    }
    let mut lines = Vec::new();
    if !s.power {
        lines.push("Wi-Fi: off".to_string());
    } else {
        match &s.connected {
            Some((ssid, _)) if ssid.is_empty() => lines.push("Wi-Fi: on, connected".to_string()),
            Some((ssid, signal)) => lines.push(format!(
                "Wi-Fi: on, connected to \"{ssid}\" (signal {signal}%, {} of 3 bars)",
                bars(*signal).max(1)
            )),
            None => lines.push("Wi-Fi: on, not connected".to_string()),
        }
        if s.location_blocked {
            lines.push(format!(
                "Nearby networks are hidden by Windows while Location Services are off ({LOCATION_SETTINGS})"
            ));
        } else {
            let known = s.networks.iter().filter(|n| n.known).count();
            lines.push(format!(
                "Networks in range: {} ({known} known)",
                s.networks.len()
            ));
        }
    }
    if !s.adapter.is_empty() {
        lines.push(format!("Adapter: {}", s.adapter));
    }
    lines.join("\n")
}

/// Status line for the CLI (cached; never blocks the UI for long).
pub fn describe() -> String {
    let snap = super::network_status();
    if !snap.network_ready {
        return "Wi-Fi: status not available yet".into();
    }
    describe_state(&snap.wifi)
}

// ---------------------------------------------------------------------------
// wlanapi.dll
// ---------------------------------------------------------------------------

type OpenHandle = unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut HANDLE) -> u32;
type CloseHandle = unsafe extern "system" fn(HANDLE, *const c_void) -> u32;
type EnumInterfaces =
    unsafe extern "system" fn(HANDLE, *const c_void, *mut *mut WLAN_INTERFACE_INFO_LIST) -> u32;
type QueryInterface = unsafe extern "system" fn(
    HANDLE,
    *const GUID,
    i32,
    *const c_void,
    *mut u32,
    *mut *mut c_void,
    *mut i32,
) -> u32;
type SetInterface =
    unsafe extern "system" fn(HANDLE, *const GUID, i32, u32, *const c_void, *const c_void) -> u32;
type GetNetworkList = unsafe extern "system" fn(
    HANDLE,
    *const GUID,
    u32,
    *const c_void,
    *mut *mut WLAN_AVAILABLE_NETWORK_LIST,
) -> u32;
type Scan = unsafe extern "system" fn(
    HANDLE,
    *const GUID,
    *const DOT11_SSID,
    *const c_void,
    *const c_void,
) -> u32;
type Connect = unsafe extern "system" fn(
    HANDLE,
    *const GUID,
    *const WLAN_CONNECTION_PARAMETERS,
    *const c_void,
) -> u32;
type FreeMemory = unsafe extern "system" fn(*mut c_void);
type RawProc = unsafe extern "system" fn() -> isize;

struct Api {
    _lib: Library,
    open: OpenHandle,
    close: CloseHandle,
    enum_interfaces: EnumInterfaces,
    query: QueryInterface,
    set: SetInterface,
    networks: GetNetworkList,
    scan: Scan,
    connect: Connect,
    free: FreeMemory,
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let lib = Library::system("wlanapi.dll")?;
        // SAFETY: the signatures match the documented wlanapi exports.
        unsafe {
            use std::mem::transmute as t;
            Some(Api {
                open: t::<RawProc, OpenHandle>(lib.proc(b"WlanOpenHandle\0")?),
                close: t::<RawProc, CloseHandle>(lib.proc(b"WlanCloseHandle\0")?),
                enum_interfaces: t::<RawProc, EnumInterfaces>(lib.proc(b"WlanEnumInterfaces\0")?),
                query: t::<RawProc, QueryInterface>(lib.proc(b"WlanQueryInterface\0")?),
                set: t::<RawProc, SetInterface>(lib.proc(b"WlanSetInterface\0")?),
                networks: t::<RawProc, GetNetworkList>(lib.proc(b"WlanGetAvailableNetworkList\0")?),
                scan: t::<RawProc, Scan>(lib.proc(b"WlanScan\0")?),
                connect: t::<RawProc, Connect>(lib.proc(b"WlanConnect\0")?),
                free: t::<RawProc, FreeMemory>(lib.proc(b"WlanFreeMemory\0")?),
                _lib: lib,
            })
        }
    })
    .as_ref()
}

/// An open WLAN client handle, closed on drop.
struct Client {
    api: &'static Api,
    h: HANDLE,
}

impl Client {
    fn open() -> Option<Client> {
        let api = api()?;
        let mut version = 0u32;
        let mut h: HANDLE = std::ptr::null_mut();
        // Client version 2 = Windows Vista and later.
        let rc = unsafe { (api.open)(2, std::ptr::null(), &mut version, &mut h) };
        (rc == 0 && !h.is_null()).then_some(Client { api, h })
    }

    /// `(guid, description, connected)` for every wireless interface.
    fn interfaces(&self) -> Vec<(GUID, String, bool)> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        let rc = unsafe { (self.api.enum_interfaces)(self.h, std::ptr::null(), &mut list) };
        if rc != 0 || list.is_null() {
            return Vec::new();
        }
        let mut out = Vec::new();
        unsafe {
            let n = (*list).dwNumberOfItems as usize;
            let base = std::ptr::addr_of!((*list).InterfaceInfo) as *const _
                as *const windows_sys::Win32::NetworkManagement::WiFi::WLAN_INTERFACE_INFO;
            for i in 0..n.min(16) {
                let info = &*base.add(i);
                out.push((
                    info.InterfaceGuid,
                    crate::os::from_wide(&info.strInterfaceDescription),
                    info.isState == wlan_interface_state_connected,
                ));
            }
            (self.api.free)(list as *mut c_void);
        }
        out
    }

    /// Calls `WlanQueryInterface` and hands the result to `f`.
    fn query<T, R>(&self, guid: &GUID, opcode: i32, f: impl FnOnce(&T) -> R) -> Result<R, u32> {
        let mut size = 0u32;
        let mut data: *mut c_void = std::ptr::null_mut();
        let mut kind = 0i32;
        let rc = unsafe {
            (self.api.query)(
                self.h,
                guid,
                opcode,
                std::ptr::null(),
                &mut size,
                &mut data,
                &mut kind,
            )
        };
        if rc != 0 || data.is_null() {
            return Err(rc);
        }
        let r = if size as usize >= std::mem::size_of::<T>() {
            Ok(f(unsafe { &*(data as *const T) }))
        } else {
            Err(ERROR_INVALID_DATA)
        };
        unsafe { (self.api.free)(data) };
        r
    }

    /// `true` if every PHY is switched on in software and hardware.
    fn radio_on(&self, guid: &GUID) -> Option<bool> {
        self.query::<WLAN_RADIO_STATE, _>(guid, wlan_intf_opcode_radio_state, |r| {
            let n = (r.dwNumberOfPhys as usize).min(r.PhyRadioState.len());
            n > 0
                && r.PhyRadioState[..n].iter().any(|p| {
                    p.dot11SoftwareRadioState == dot11_radio_state_on
                        && p.dot11HardwareRadioState == dot11_radio_state_on
                })
        })
        .ok()
    }

    fn phy_count(&self, guid: &GUID) -> u32 {
        self.query::<WLAN_RADIO_STATE, _>(guid, wlan_intf_opcode_radio_state, |r| {
            r.dwNumberOfPhys.min(64)
        })
        .unwrap_or(1)
    }

    fn current(&self, guid: &GUID) -> Result<(String, u8), u32> {
        self.query::<WLAN_CONNECTION_ATTRIBUTES, _>(
            guid,
            wlan_intf_opcode_current_connection,
            |c| {
                let a = &c.wlanAssociationAttributes;
                (
                    ssid_string(&a.dot11Ssid),
                    a.wlanSignalQuality.min(100) as u8,
                )
            },
        )
    }

    fn networks(&self, guid: &GUID) -> Result<Vec<RawNetwork>, u32> {
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        let rc = unsafe { (self.api.networks)(self.h, guid, 0, std::ptr::null(), &mut list) };
        if rc != 0 || list.is_null() {
            return Err(rc);
        }
        let mut out = Vec::new();
        unsafe {
            let n = (*list).dwNumberOfItems as usize;
            let base = std::ptr::addr_of!((*list).Network) as *const _
                as *const windows_sys::Win32::NetworkManagement::WiFi::WLAN_AVAILABLE_NETWORK;
            for i in 0..n.min(512) {
                let net = &*base.add(i);
                let has_profile = net.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0;
                out.push(RawNetwork {
                    ssid: ssid_string(&net.dot11Ssid),
                    signal: net.wlanSignalQuality.min(100) as u8,
                    secured: net.bSecurityEnabled != 0,
                    profile: if has_profile {
                        crate::os::from_wide(&net.strProfileName)
                    } else {
                        String::new()
                    },
                    connected: net.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                });
            }
            (self.api.free)(list as *mut c_void);
        }
        Ok(out)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        unsafe { (self.api.close)(self.h, std::ptr::null()) };
    }
}

fn ssid_string(s: &DOT11_SSID) -> String {
    let n = (s.uSSIDLength as usize).min(s.ucSSID.len());
    String::from_utf8_lossy(&s.ucSSID[..n]).into_owned()
}

/// Picks the interface to report: a connected one if any, else the first.
fn primary(ifaces: &[(GUID, String, bool)]) -> Option<&(GUID, String, bool)> {
    ifaces.iter().find(|i| i.2).or_else(|| ifaces.first())
}

/// Reads the full Wi-Fi state (blocking, worker thread only).
pub fn query() -> WifiState {
    let Some(client) = Client::open() else {
        return WifiState::default();
    };
    let ifaces = client.interfaces();
    let Some((guid, adapter, connected)) = primary(&ifaces) else {
        return WifiState::default();
    };
    let power = client.radio_on(guid).unwrap_or(true);
    let mut state = WifiState {
        available: true,
        power,
        adapter: adapter.clone(),
        ..WifiState::default()
    };
    if !power {
        return state;
    }
    if crate::os::location_denied() {
        // Asking for SSIDs now would only make Windows pop up its modal
        // "Location is turned off" dialog over the whole desktop. The
        // network list manager still knows the profile name (= SSID) and
        // the signal bars of the current connection without location.
        state.location_blocked = true;
        if *connected {
            state.connected = Some(connection_profile().unwrap_or((String::new(), 100)));
        }
        return state;
    }
    if *connected {
        state.connected = match client.current(guid) {
            Ok(c) => Some(c),
            Err(rc) => {
                state.location_blocked |= rc == ERROR_ACCESS_DENIED;
                // Connected, but the details are hidden: ask the network
                // list manager, else show a full fan rather than inventing
                // a weak signal.
                Some(connection_profile().unwrap_or((String::new(), 100)))
            }
        };
    }
    match client.networks(guid) {
        Ok(list) => state.networks = merge_networks(list),
        Err(rc) => state.location_blocked |= rc == ERROR_ACCESS_DENIED,
    }
    // The list's signal is fresher than the association attributes.
    if let Some((ssid, signal)) = &mut state.connected {
        if let Some(n) = state.networks.iter().find(|n| &n.ssid == ssid) {
            *signal = (*signal).max(n.signal);
        }
    }
    state
}

/// Signal quality (0..=100) from the 0..=5 signal bars Windows reports.
pub fn signal_from_bars(bars: u8) -> u8 {
    (bars.min(5) * 20).max(1)
}

/// Name and signal of the current Wi-Fi connection from the network list
/// manager (WinRT `NetworkInformation`). It needs no location access: the
/// profile name is what Windows shows in its own network flyout, which is
/// the SSID unless the user renamed the profile.
fn connection_profile() -> Option<(String, u8)> {
    use windows::Networking::Connectivity::NetworkInformation;
    let profiles = NetworkInformation::GetConnectionProfiles().ok()?;
    let internet = NetworkInformation::GetInternetConnectionProfile()
        .ok()
        .and_then(|p| p.ProfileName().ok());
    let mut best: Option<(String, u8)> = None;
    for i in 0..profiles.Size().ok()? {
        let Ok(p) = profiles.GetAt(i) else { continue };
        if !p.IsWlanConnectionProfile().unwrap_or(false) {
            continue;
        }
        let Ok(name) = p.ProfileName() else { continue };
        let bars = p
            .GetSignalBars()
            .ok()
            .and_then(|b| b.Value().ok())
            .unwrap_or(5);
        let entry = (name.to_string(), signal_from_bars(bars));
        // Prefer the profile that carries the internet connection.
        if internet.as_ref() == Some(&name) {
            return Some(entry);
        }
        best.get_or_insert(entry);
    }
    best
}

/// Requests a background scan on every adapter (results arrive later).
pub fn scan() {
    if crate::os::location_denied() {
        return; // the results would be hidden anyway
    }
    let Some(client) = Client::open() else { return };
    for (guid, _, _) in client.interfaces() {
        unsafe {
            (client.api.scan)(
                client.h,
                &guid,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
    }
}

/// Switches the Wi-Fi radio. Tries Windows.Devices.Radios first (works
/// without elevation), then `WlanSetInterface`.
pub fn set_power(on: bool) -> Result<(), String> {
    let winrt = super::radios::set(super::radios::Kind::WiFi, on);
    if winrt.is_ok() {
        return Ok(());
    }
    let client = Client::open().ok_or("the WLAN service is not available")?;
    let ifaces = client.interfaces();
    if ifaces.is_empty() {
        return Err("no wireless adapter".into());
    }
    let wanted = if on {
        dot11_radio_state_on
    } else {
        dot11_radio_state_off
    };
    let mut last = 0u32;
    for (guid, _, _) in &ifaces {
        for phy in 0..client.phy_count(guid) {
            let state = WLAN_PHY_RADIO_STATE {
                dwPhyIndex: phy,
                dot11SoftwareRadioState: wanted,
                dot11HardwareRadioState: wanted,
            };
            last = unsafe {
                (client.api.set)(
                    client.h,
                    guid,
                    wlan_intf_opcode_radio_state,
                    std::mem::size_of::<WLAN_PHY_RADIO_STATE>() as u32,
                    &state as *const _ as *const c_void,
                    std::ptr::null(),
                )
            };
        }
    }
    if last == 0 {
        Ok(())
    } else {
        Err(format!(
            "{} / WlanSetInterface error {last}",
            winrt.err().unwrap_or_default()
        ))
    }
}

/// Connects to a network that has a saved profile.
pub fn connect(ssid: &str) -> Result<(), String> {
    if crate::os::location_denied() {
        return Err(access_error(ERROR_ACCESS_DENIED));
    }
    let client = Client::open().ok_or("the WLAN service is not available")?;
    for (guid, _, _) in client.interfaces() {
        let nets = merge_networks(client.networks(&guid).map_err(access_error)?);
        let Some(net) = nets.iter().find(|n| n.ssid == ssid && n.known) else {
            continue;
        };
        let profile = crate::os::wide(&net.profile);
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: profile.as_ptr(),
            pDot11Ssid: std::ptr::null_mut(),
            pDesiredBssidList: std::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_any,
            dwFlags: 0,
        };
        let rc = unsafe { (client.api.connect)(client.h, &guid, &params, std::ptr::null()) };
        return if rc == 0 {
            Ok(())
        } else {
            Err(format!("WlanConnect error {rc}"))
        };
    }
    Err("no saved profile for this network".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(ssid: &str, signal: u8, profile: &str, connected: bool) -> RawNetwork {
        RawNetwork {
            ssid: ssid.into(),
            signal,
            secured: true,
            profile: profile.into(),
            connected,
        }
    }

    #[test]
    fn signal_to_bars() {
        assert_eq!(bars(0), 0);
        assert_eq!(bars(1), 1);
        assert_eq!(bars(33), 1);
        assert_eq!(bars(34), 2);
        assert_eq!(bars(66), 2);
        assert_eq!(bars(67), 3);
        assert_eq!(bars(100), 3);
        assert_eq!(bars(255), 3);
    }

    #[test]
    fn networks_are_merged_and_sorted() {
        let list = merge_networks(vec![
            raw("Cafe", 90, "", false),
            raw("Home", 40, "Home", false),
            raw("Home", 60, "", true),
            raw("", 99, "", false),
            raw("Office", 70, "Office", false),
            raw("Attic", 20, "", false),
        ]);
        let names: Vec<&str> = list.iter().map(|n| n.ssid.as_str()).collect();
        assert_eq!(names, ["Home", "Office", "Cafe", "Attic"]);
        let home = &list[0];
        assert!(home.connected && home.known);
        assert_eq!(home.signal, 60);
        assert_eq!(home.profile, "Home");
        assert!(!list[2].known);
    }

    #[test]
    fn status_text() {
        assert_eq!(
            describe_state(&WifiState::default()),
            "Wi-Fi: no wireless adapter found"
        );
        let off = WifiState {
            available: true,
            adapter: "Test Adapter".into(),
            ..Default::default()
        };
        assert_eq!(describe_state(&off), "Wi-Fi: off\nAdapter: Test Adapter");
        let on = WifiState {
            available: true,
            power: true,
            connected: Some(("Home".into(), 80)),
            networks: merge_networks(vec![raw("Home", 80, "Home", true), raw("x", 5, "", false)]),
            adapter: String::new(),
            location_blocked: false,
        };
        assert_eq!(
            describe_state(&on),
            "Wi-Fi: on, connected to \"Home\" (signal 80%, 3 of 3 bars)\nNetworks in range: 2 (1 known)"
        );
        let hidden = WifiState {
            available: true,
            power: true,
            connected: Some((String::new(), 100)),
            location_blocked: true,
            ..Default::default()
        };
        assert_eq!(
            describe_state(&hidden),
            "Wi-Fi: on, connected\nNearby networks are hidden by Windows while Location Services are off (ms-settings:privacy-location)"
        );
    }
}
