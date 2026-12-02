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

//! Starting apps without Explorer.
//!
//! The dock, the Applications Finder, the launcher, the desktop menu, the
//! hotkeys and `aquashellctl open` all start apps through [`open`]. It
//! picks the most direct way for each kind of target, so nothing depends
//! on a running `explorer.exe`:
//!
//! 1. Packaged apps (MSIX, Microsoft Store, UWP; `Family_hash!App`) are
//!    activated with `IApplicationActivationManager::ActivateApplication`
//!    on a worker thread.
//! 2. Shortcuts (`.lnk`) are resolved with `IShellLinkW` to the target
//!    program, its arguments and working directory, which are then started
//!    directly.
//! 3. Programs (`.exe`) are started with `CreateProcessW`.
//! 4. Everything else (documents, folders, URLs, `ms-settings:`) and every
//!    failed step goes to `ShellExecuteExW`.
//!
//! Pure UWP apps (Calculator, Microsoft Store, Windows Settings) are the
//! exception: Windows hosts their windows in Explorer's app host. When
//! AquaShell is the shell, the first such launch starts `explorer.exe` as
//! that host (its taskbar stays hidden) and opens the app once it is up.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, CREATE_DEFAULT_ERROR_MODE, CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT,
    PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::os::{self, wide};

/// What a launch target is, decided from its text alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A packaged app's AppUserModelID (`Microsoft.WindowsCalculator_8wekyb3d8bbwe!App`).
    Packaged(String),
    /// A desktop program behind a Start-menu AppID (`{KNOWNFOLDERID}\cmd.exe`).
    Program(String),
    /// Any other `shell:AppsFolder` item (a registered desktop AppID).
    AppsFolder(String),
    /// A `.lnk` shortcut.
    Shortcut(String),
    /// A file, folder, URL or protocol.
    Other(String),
}

const APPS_FOLDER: &str = "shell:appsfolder\\";

/// `true` for an AppUserModelID of a packaged app: `<family>!<app id>`.
pub fn is_packaged_aumid(id: &str) -> bool {
    match id.split_once('!') {
        Some((family, app)) => {
            !family.is_empty()
                && !app.is_empty()
                && family.contains('_')
                && !id.contains(['\\', '/', '{', ' '])
        }
        None => false,
    }
}

/// Classifies `target`; `env` looks up environment variables.
pub fn classify_with(target: &str, env: impl Fn(&str) -> Option<String>) -> Target {
    let t = target.trim().trim_matches('"');
    let lower = t.to_ascii_lowercase();
    if lower.starts_with(APPS_FOLDER) {
        let id = &t[APPS_FOLDER.len()..];
        if is_packaged_aumid(id) {
            return Target::Packaged(id.to_string());
        }
        if let Some(path) = crate::apps::start_app_path(id, &env) {
            return Target::Program(path);
        }
        return Target::AppsFolder(id.to_string());
    }
    if is_packaged_aumid(t) {
        return Target::Packaged(t.to_string());
    }
    if lower.ends_with(".lnk") {
        return Target::Shortcut(t.to_string());
    }
    if lower.ends_with(".exe") && !lower.contains("://") {
        return Target::Program(t.to_string());
    }
    Target::Other(t.to_string())
}

pub fn classify(target: &str) -> Target {
    classify_with(target, |v| std::env::var(v).ok())
}

/// Starts `target` with optional extra arguments. Returns how it was
/// started, or why it could not be.
pub fn open(target: &str, args: Option<&str>) -> Result<String, String> {
    let args = args.map(str::trim).filter(|a| !a.is_empty());
    let _com = ComScope::enter();
    match classify(target) {
        Target::Packaged(aumid) if host_missing() && needs_app_host(&aumid) => {
            request_host(Pending::Activate(aumid.clone(), args.map(String::from)));
            Ok(format!("starting the app host for {aumid}"))
        }
        Target::Packaged(aumid) => {
            activate_async(aumid.clone(), args.map(String::from));
            Ok(format!("activating packaged app {aumid}"))
        }
        Target::Other(t) if host_missing() && needs_host_uri(&t) => {
            request_host(Pending::Shell(t.clone(), args.map(String::from)));
            Ok(format!("starting the app host for {t}"))
        }
        Target::Program(exe) => start_program(&exe, args, None, SW_SHOWNORMAL as u16),
        Target::Shortcut(lnk) => open_shortcut(&lnk, args),
        Target::AppsFolder(id) => shell(&format!("shell:AppsFolder\\{id}"), args),
        Target::Other(t) => shell(&t, args),
    }
}

fn shell(target: &str, args: Option<&str>) -> Result<String, String> {
    if os::shell_open(target, args) {
        Ok(format!("opened {target} (ShellExecuteExW)"))
    } else {
        Err(format!("could not open {target}"))
    }
}

/// Quotes `exe` for a command line and appends `args`.
pub fn command_line(exe: &str, args: Option<&str>) -> String {
    match args {
        Some(a) if !a.trim().is_empty() => format!("\"{exe}\" {}", a.trim()),
        _ => format!("\"{exe}\""),
    }
}

/// `true` for the cached icon of an advertised (MSI) shortcut: starting
/// that file would not start the app.
fn is_installer_cache(path: &str) -> bool {
    path.to_ascii_lowercase().contains("\\windows\\installer\\")
}

fn start_program(
    exe: &str,
    args: Option<&str>,
    dir: Option<&str>,
    show: u16,
) -> Result<String, String> {
    let full = if exe.contains(['\\', '/']) {
        Some(exe.to_string()).filter(|p| Path::new(p).is_file())
    } else {
        os::resolve_exe(exe)
    };
    let Some(full) = full else {
        // Not on disk (or a name only the shell knows): let the shell try.
        return shell(exe, args);
    };
    let dir = dir
        .filter(|d| !d.trim().is_empty() && Path::new(d).is_dir())
        .map(String::from)
        .or_else(|| {
            Path::new(&full)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
        });
    match create_process(&command_line(&full, args), dir.as_deref(), show) {
        Ok(pid) => Ok(format!("started {full} (pid {pid})")),
        Err(code) => {
            // 740: the program asks for administrator rights. The shell
            // shows the UAC prompt; other errors get a second chance too.
            log::info!("CreateProcessW failed for {full} (error {code}), using the shell");
            shell(&full, args)
        }
    }
}

/// Starts a full command line (as found in the `Run` keys) with
/// `CreateProcessW`, which also copes with unquoted paths with spaces.
pub fn create_process(cmdline: &str, dir: Option<&str>, show: u16) -> Result<u32, u32> {
    let mut cmd = wide(cmdline);
    let dir = dir.map(wide);
    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    si.dwFlags = STARTF_USESHOWWINDOW;
    si.wShowWindow = show;
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        CreateProcessW(
            std::ptr::null(),
            cmd.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_UNICODE_ENVIRONMENT | CREATE_DEFAULT_ERROR_MODE | CREATE_NEW_CONSOLE,
            std::ptr::null(),
            dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(unsafe { GetLastError() });
    }
    unsafe {
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
    Ok(pi.dwProcessId)
}

/// What a shortcut points to.
#[derive(Debug, Clone, Default)]
pub struct Link {
    pub path: String,
    pub args: String,
    pub dir: String,
    pub show: i32,
}

/// Reads a `.lnk` file with `IShellLinkW`.
pub fn resolve_shortcut(lnk: &str) -> Option<Link> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(lnk), STGM_READ).ok()?;
        let mut path = vec![0u16; 1024];
        let mut args = vec![0u16; 8192];
        let mut dir = vec![0u16; 1024];
        link.GetPath(&mut path, std::ptr::null_mut(), 0).ok()?;
        let _ = link.GetArguments(&mut args);
        let _ = link.GetWorkingDirectory(&mut dir);
        let show = link.GetShowCmd().map(|s| s.0).unwrap_or(SW_SHOWNORMAL);
        Some(Link {
            path: os::from_wide(&path),
            args: os::from_wide(&args),
            dir: os::from_wide(&dir),
            show,
        })
    }
}

fn open_shortcut(lnk: &str, extra: Option<&str>) -> Result<String, String> {
    if !Path::new(lnk).is_file() {
        return Err(format!("{lnk} does not exist"));
    }
    match resolve_shortcut(lnk) {
        Some(link)
            if link.path.to_ascii_lowercase().ends_with(".exe")
                && !is_installer_cache(&link.path)
                && Path::new(&link.path).is_file() =>
        {
            let args = match (link.args.trim(), extra) {
                ("", e) => e.map(String::from),
                (a, None) => Some(a.to_string()),
                (a, Some(e)) => Some(format!("{a} {e}")),
            };
            let show = u16::try_from(link.show).unwrap_or(SW_SHOWNORMAL as u16);
            start_program(&link.path, args.as_deref(), Some(&link.dir), show)
        }
        // Store-app shortcuts, advertised shortcuts and links to documents
        // or folders have no program path: the shell knows what to do.
        _ => shell(lnk, extra),
    }
}

/// Activates a packaged app on a worker thread; activation can take a few
/// seconds and must not block the UI. Falls back to the shell on failure.
fn activate_async(aumid: String, args: Option<String>) {
    let spawned = std::thread::Builder::new()
        .name("activate".into())
        .spawn(move || {
            let _com = ComScope::enter();
            match activate(&aumid, args.as_deref()) {
                Ok(pid) => log::info!("activated {aumid} (pid {pid})"),
                Err(e) if host_missing() => {
                    log::warn!("activating {aumid} failed ({e}), starting the app host");
                    request_host(Pending::Activate(aumid, args));
                }
                Err(e) => {
                    log::warn!("activating {aumid} failed ({e}), using the shell");
                    let _ = shell(&format!("shell:AppsFolder\\{aumid}"), args.as_deref());
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("cannot start the activation thread: {e}");
    }
}

/// `IApplicationActivationManager::ActivateApplication`. Returns the pid.
pub fn activate(aumid: &str, args: Option<&str>) -> Result<u32, String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_LOCAL_SERVER};
    use windows::Win32::UI::Shell::{
        ApplicationActivationManager, IApplicationActivationManager, AO_NOERRORUI,
    };
    unsafe {
        let mgr: IApplicationActivationManager =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)
                .map_err(|e| e.message())?;
        mgr.ActivateApplication(
            &HSTRING::from(aumid),
            &HSTRING::from(args.unwrap_or("")),
            AO_NOERRORUI,
        )
        .map_err(|e| format!("{} (0x{:08X})", e.message(), e.code().0))
    }
}

// ---------------------------------------------------------------------------
// Explorer as the app host
// ---------------------------------------------------------------------------

/// Posted to the core window: start the app host, then run the boxed
/// [`Pending`] launch from `lParam`.
pub const WM_APP_HOST: u32 = 0x8000 + 24;

static APP_HOST: AtomicBool = AtomicBool::new(false);

/// A launch waiting for the app host.
pub enum Pending {
    Activate(String, Option<String>),
    Shell(String, Option<String>),
}

/// `true` once AquaShell started Explorer as the app host this session.
pub fn app_host_started() -> bool {
    APP_HOST.load(Ordering::SeqCst)
}

/// No Explorer shell in this session (AquaShell is the shell).
fn host_missing() -> bool {
    !aquashell_ipc::shell::explorer_shell_running()
}

/// Protocols served by UWP apps that need the app host.
pub fn needs_host_uri(target: &str) -> bool {
    let t = target.trim().to_ascii_lowercase();
    ["ms-settings:", "ms-windows-store:", "ms-availablenetworks:"]
        .iter()
        .any(|p| t.starts_with(p))
}

/// From a package's `AppxManifest.xml`: `Some(true)` when the app `app_id`
/// is a UWP app (needs the app host), `Some(false)` for a packaged desktop
/// app (`Windows.FullTrustApplication`, `packagedClassicApp`, `win32App`).
pub fn manifest_needs_app_host(xml: &str, app_id: &str) -> Option<bool> {
    let mut rest = xml;
    while let Some(start) = rest.find("<Application ") {
        let tag_rest = &rest[start..];
        let end = tag_rest.find('>')?;
        let tag = &tag_rest[..end];
        let id = attribute(tag, "Id");
        if id.is_some_and(|id| id.eq_ignore_ascii_case(app_id)) {
            let entry = attribute(tag, "EntryPoint").unwrap_or_default();
            let behavior = tag
                .split_whitespace()
                .find_map(|a| {
                    let (name, value) = a.split_once('=')?;
                    name.ends_with(":RuntimeBehavior")
                        .then(|| value.trim_matches(['"', '/']).to_string())
                })
                .unwrap_or_default();
            let desktop = entry.eq_ignore_ascii_case("Windows.FullTrustApplication")
                || behavior.eq_ignore_ascii_case("packagedClassicApp")
                || behavior.eq_ignore_ascii_case("win32App");
            return Some(!desktop);
        }
        rest = &tag_rest[end..];
    }
    None
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

/// Reads the manifest of the installed package of `family`.
fn package_manifest(family: &str) -> Option<String> {
    use windows_sys::Win32::Storage::Packaging::Appx::{
        GetPackagePathByFullName, GetPackagesByPackageFamily,
    };
    let fam = wide(family);
    let mut count = 0u32;
    let mut len = 0u32;
    unsafe {
        GetPackagesByPackageFamily(
            fam.as_ptr(),
            &mut count,
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if count == 0 || len == 0 {
        return None;
    }
    let mut names = vec![std::ptr::null_mut::<u16>(); count as usize];
    let mut buf = vec![0u16; len as usize];
    let rc = unsafe {
        GetPackagesByPackageFamily(
            fam.as_ptr(),
            &mut count,
            names.as_mut_ptr(),
            &mut len,
            buf.as_mut_ptr(),
        )
    };
    let full = match names.first() {
        Some(p) if rc == 0 && !p.is_null() => *p,
        _ => return None,
    };
    let mut plen = 0u32;
    unsafe { GetPackagePathByFullName(full, &mut plen, std::ptr::null_mut()) };
    if plen == 0 {
        return None;
    }
    let mut path = vec![0u16; plen as usize];
    if unsafe { GetPackagePathByFullName(full, &mut plen, path.as_mut_ptr()) } != 0 {
        return None;
    }
    let dir = os::from_wide(&path);
    std::fs::read_to_string(Path::new(&dir).join("AppxManifest.xml")).ok()
}

/// `true` when the packaged app `aumid` is a UWP app.
pub fn needs_app_host(aumid: &str) -> bool {
    let Some((family, app)) = aumid.split_once('!') else {
        return false;
    };
    package_manifest(family)
        .and_then(|xml| manifest_needs_app_host(&xml, app))
        .unwrap_or(false)
}

/// Hands `pending` to the UI thread, which starts the app host first.
fn request_host(pending: Pending) {
    let core = crate::safety::CORE_HWND.load(Ordering::SeqCst);
    let ptr = Box::into_raw(Box::new(pending));
    let posted = core != 0
        && unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                core as _,
                WM_APP_HOST,
                0,
                ptr as isize,
            )
        } != 0;
    if !posted {
        // SAFETY: the message was not posted, so the box is still ours.
        drop(unsafe { Box::from_raw(ptr) });
        log::warn!("cannot reach the UI thread to start the app host");
    }
}

/// UI thread, `WM_APP_HOST`: starts Explorer as the app host (once), then
/// runs the pending launch when it is ready.
pub fn on_host_request(lparam: isize) {
    if lparam == 0 {
        return;
    }
    // SAFETY: posted by `request_host` with a leaked `Box<Pending>`.
    let pending = unsafe { Box::from_raw(lparam as *mut Pending) };
    if host_missing() && !APP_HOST.swap(true, Ordering::SeqCst) {
        log::info!("starting explorer.exe as the app host (UWP apps, Windows Settings)");
        // Without AquaShell's desktop and tray stand-in, Explorer starts
        // as the shell host; its taskbar is hidden when it appears.
        crate::ui::desktop::destroy();
        if let Err(e) = aquashell_ipc::shell::start_explorer_if_needed() {
            log::warn!("{e}");
        }
    }
    let spawned = std::thread::Builder::new()
        .name("app-host".into())
        .spawn(move || {
            let started = std::time::Instant::now();
            while host_missing() && started.elapsed().as_secs() < 30 {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            // The app host comes up a moment after the taskbar.
            std::thread::sleep(std::time::Duration::from_millis(2500));
            let _com = ComScope::enter();
            match *pending {
                Pending::Activate(aumid, args) => match activate(&aumid, args.as_deref()) {
                    Ok(pid) => log::info!("activated {aumid} (pid {pid}) via the app host"),
                    Err(e) => {
                        log::warn!("activating {aumid} failed ({e}), using the shell");
                        let _ = shell(&format!("shell:AppsFolder\\{aumid}"), args.as_deref());
                    }
                },
                Pending::Shell(target, args) => match shell(&target, args.as_deref()) {
                    Ok(how) => log::info!("{how} via the app host"),
                    Err(e) => log::warn!("{e}"),
                },
            }
        });
    if let Err(e) = spawned {
        log::warn!("cannot start the app host thread: {e}");
    }
}

/// Initializes COM (STA) for the current thread if it is not yet, and
/// undoes exactly that on drop.
struct ComScope(bool);

impl ComScope {
    fn enter() -> Self {
        use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as _) };
        // S_OK or S_FALSE need a matching CoUninitialize; RPC_E_CHANGED_MODE
        // (an MTA thread) does not, and COM is usable there anyway.
        ComScope(hr >= 0)
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.0 {
            unsafe { windows_sys::Win32::System::Com::CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(v: &str) -> Option<String> {
        match v {
            "SystemRoot" => Some(r"C:\Windows".into()),
            "ProgramFiles" => Some(r"C:\Program Files".into()),
            _ => None,
        }
    }

    #[test]
    fn packaged_ids() {
        assert!(is_packaged_aumid("Claude_pzs8sxrjxfjjc!Claude"));
        assert!(is_packaged_aumid(
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        ));
        assert!(!is_packaged_aumid("Microsoft.Windows.Explorer"));
        assert!(!is_packaged_aumid(
            r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\cmd.exe"
        ));
        assert!(!is_packaged_aumid("Chrome"));
        assert!(!is_packaged_aumid("hello!"));
    }

    #[test]
    fn targets_are_classified() {
        let c = |t| classify_with(t, env);
        assert_eq!(
            c(r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude"),
            Target::Packaged("Claude_pzs8sxrjxfjjc!Claude".into())
        );
        assert_eq!(
            c("Claude_pzs8sxrjxfjjc!Claude"),
            Target::Packaged("Claude_pzs8sxrjxfjjc!Claude".into())
        );
        assert_eq!(
            c(r"shell:appsfolder\{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\cmd.exe"),
            Target::Program(r"C:\Windows\System32\cmd.exe".into())
        );
        assert_eq!(
            c(r"shell:AppsFolder\Microsoft.Windows.Explorer"),
            Target::AppsFolder("Microsoft.Windows.Explorer".into())
        );
        assert_eq!(
            c(r#""C:\Users\me\Desktop\Code.lnk""#),
            Target::Shortcut(r"C:\Users\me\Desktop\Code.lnk".into())
        );
        assert_eq!(c("wt.exe"), Target::Program("wt.exe".into()));
        assert_eq!(
            c("https://example.com/setup.exe"),
            Target::Other("https://example.com/setup.exe".into())
        );
        assert_eq!(
            c("ms-settings:bluetooth"),
            Target::Other("ms-settings:bluetooth".into())
        );
    }

    #[test]
    fn manifests() {
        let uwp = r#"<Applications><Application Id="App" Executable="CalculatorApp.exe" EntryPoint="CalculatorApp.App"><uap:VisualElements/></Application></Applications>"#;
        let desktop = r#"<Application Id="Claude" Executable="app\claude.exe" EntryPoint="Windows.FullTrustApplication">"#;
        let winui = r#"<Application Id="App" Executable="PaintApp\mspaint.exe" uap10:RuntimeBehavior="packagedClassicApp" uap10:TrustLevel="mediumIL">"#;
        let two = r#"<Application Id="Main" EntryPoint="Windows.FullTrustApplication"></Application><Application Id="Widget" EntryPoint="Widget.App">"#;
        assert_eq!(manifest_needs_app_host(uwp, "App"), Some(true));
        assert_eq!(manifest_needs_app_host(desktop, "Claude"), Some(false));
        assert_eq!(manifest_needs_app_host(winui, "app"), Some(false));
        assert_eq!(manifest_needs_app_host(two, "Main"), Some(false));
        assert_eq!(manifest_needs_app_host(two, "Widget"), Some(true));
        assert_eq!(manifest_needs_app_host(two, "Other"), None);
        assert!(needs_host_uri("ms-settings:about"));
        assert!(needs_host_uri("MS-Windows-Store://home"));
        assert!(!needs_host_uri("https://example.com"));
    }

    #[test]
    fn command_lines() {
        assert_eq!(command_line(r"C:\a b\x.exe", None), r#""C:\a b\x.exe""#);
        assert_eq!(
            command_line(r"C:\x.exe", Some(" --flag ")),
            r#""C:\x.exe" --flag"#
        );
        assert!(is_installer_cache(
            r"C:\WINDOWS\Installer\{90160000-0011}\wordicon.exe"
        ));
        assert!(!is_installer_cache(r"C:\Program Files\App\app.exe"));
    }
}
