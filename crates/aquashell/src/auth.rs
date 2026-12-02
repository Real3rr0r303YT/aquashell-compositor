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

//! Password check for the AquaShell lock screen.
//!
//! The signed-in account is checked with `LogonUserW` in up to two forms,
//! so a wrong password costs at most two failed attempts against the
//! account lockout policy:
//!
//! 1. The local account name (`GetUserNameW`) on this computer (`.`), or on
//!    its domain for domain accounts.
//! 2. Only after "wrong user name or password" (1326): the account's
//!    sign-in name, which for a Microsoft account is its e-mail address
//!    (`MicrosoftAccount\name@example.com`) and for a work or school account
//!    its user principal name (`GetUserNameExW`).
//!
//! When Windows accepts the password but refuses the interactive logon type
//! (1385) or the account has a sign-in restriction (1327), the same form is
//! checked once more as an unlock and as a network logon; these errors are
//! only reported after a correct password, so they do not count as failed
//! attempts. Error codes are logged, the password never is.
//!
//! A Windows Hello PIN, face or fingerprint cannot be checked this way; the
//! lock screen hands those over to the Windows lock (`LockWorkStation`).

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
use windows_sys::Win32::Security::{
    LogonUserW, LOGON32_LOGON_INTERACTIVE, LOGON32_LOGON_NETWORK, LOGON32_LOGON_UNLOCK,
    LOGON32_PROVIDER_DEFAULT,
};

use crate::os::wide;

const ERROR_LOGON_FAILURE: u32 = 1326;
const ERROR_ACCOUNT_RESTRICTION: u32 = 1327;
const ERROR_LOGON_TYPE_NOT_GRANTED: u32 = 1385;

/// One way to name the account for `LogonUserW`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    pub user: String,
    /// `None` passes no domain (the user name is a UPN).
    pub domain: Option<String>,
    /// For the log, never the password.
    pub label: &'static str,
}

/// The local (SAM) account name of the signed-in user.
pub fn sam_name() -> String {
    use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;
    let mut buf = [0u16; 257];
    let mut len = buf.len() as u32;
    if unsafe { GetUserNameW(buf.as_mut_ptr(), &mut len) } != 0 && len > 1 {
        return String::from_utf16_lossy(&buf[..len as usize - 1]);
    }
    std::env::var("USERNAME").unwrap_or_else(|_| "User".into())
}

/// The user principal name (work, school or domain accounts), if any.
fn user_principal_name() -> Option<String> {
    use windows_sys::Win32::Security::Authentication::Identity::{
        GetUserNameExW, NameUserPrincipal,
    };
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe { GetUserNameExW(NameUserPrincipal, buf.as_mut_ptr(), &mut len) } != 0;
    let name = String::from_utf16_lossy(&buf[..len.min(buf.len() as u32) as usize]);
    (ok && name.contains('@')).then_some(name)
}

/// The e-mail address of the Microsoft account this Windows account is
/// linked to, as recorded by Windows under `IdentityCRL`.
fn microsoft_account() -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };
    let path = wide(r"Software\Microsoft\IdentityCRL\UserExtendedProperties");
    let mut key: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut key) } != 0 {
        return None;
    }
    let mut found = None;
    for i in 0..8 {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                key,
                i,
                buf.as_mut_ptr(),
                &mut len,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if rc != 0 {
            break;
        }
        let name = String::from_utf16_lossy(&buf[..len as usize]);
        if name.contains('@') {
            found = Some(name);
            break;
        }
    }
    unsafe { RegCloseKey(key) };
    found
}

/// The domain to pass with the local account name: the domain for domain
/// accounts, `.` (this computer) otherwise.
fn local_domain() -> String {
    match (std::env::var("USERDOMAIN"), std::env::var("COMPUTERNAME")) {
        (Ok(d), Ok(c)) if !d.is_empty() && !d.eq_ignore_ascii_case(&c) => d,
        _ => ".".to_string(),
    }
}

/// The forms tried for this account, in order (at most two).
pub fn forms() -> Vec<Form> {
    forms_for(
        sam_name(),
        local_domain(),
        user_principal_name(),
        microsoft_account(),
    )
}

fn forms_for(sam: String, domain: String, upn: Option<String>, msa: Option<String>) -> Vec<Form> {
    let mut out = vec![Form {
        user: sam,
        domain: Some(domain),
        label: "local account",
    }];
    if let Some(upn) = upn {
        out.push(Form {
            user: upn,
            domain: None,
            label: "user principal name",
        });
    } else if let Some(email) = msa {
        out.push(Form {
            user: email,
            domain: Some("MicrosoftAccount".into()),
            label: "Microsoft account",
        });
    }
    out
}

/// Windows uses PIN or biometric sign-in only for Microsoft accounts on this
/// PC ("For improved security, only allow Windows Hello sign-in").
pub fn passwordless() -> bool {
    crate::os::reg_dword(
        windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\PasswordLess\Device",
        "DevicePasswordLessBuildVersion",
    ) == Some(2)
}

/// True while Caps Lock is on.
///
/// `GetKeyState` reports the calling thread's view of the keyboard, which
/// is only current for the thread that receives keyboard input. The lock
/// screen may not have received a key yet, so the state is read through
/// the foreground window's thread.
pub fn caps_lock() -> bool {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    let me = unsafe { GetCurrentThreadId() };
    let fg = unsafe { GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut()) };
    let attach = fg != 0 && fg != me && unsafe { AttachThreadInput(me, fg, 1) } != 0;
    let state = unsafe { GetKeyState(VK_CAPITAL as i32) };
    if attach {
        unsafe { AttachThreadInput(me, fg, 0) };
    }
    state & 1 != 0
}

/// Removes characters that can never be part of a typed password: CR and LF
/// from Enter (and Ctrl+Enter), and NUL.
pub fn sanitize(password: &mut Vec<u16>) {
    password.retain(|&c| c != 0x0D && c != 0x0A && c != 0);
}

/// One `LogonUserW` call. `password` is NUL-terminated UTF-16.
fn logon(form: &Form, password: &[u16], kind: u32) -> Result<(), u32> {
    let user = wide(&form.user);
    let domain = form.domain.as_deref().map(wide);
    let mut token: HANDLE = std::ptr::null_mut();
    let ok = unsafe {
        LogonUserW(
            user.as_ptr(),
            domain.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            password.as_ptr(),
            kind,
            LOGON32_PROVIDER_DEFAULT,
            &mut token,
        )
    } != 0;
    let code = if ok { 0 } else { unsafe { GetLastError() } };
    if !token.is_null() {
        unsafe { CloseHandle(token) };
    }
    if ok {
        Ok(())
    } else {
        Err(code)
    }
}

/// Checks one form: interactive first, then unlock and network when the
/// password was accepted but the logon type or a restriction was not.
fn check_form(form: &Form, password: &[u16]) -> Result<(), u32> {
    let mut last = match logon(form, password, LOGON32_LOGON_INTERACTIVE) {
        Ok(()) => return Ok(()),
        Err(code) => code,
    };
    log::info!(
        "lock screen: interactive logon as {} failed (Win32 error {last})",
        form.label
    );
    if last != ERROR_LOGON_TYPE_NOT_GRANTED && last != ERROR_ACCOUNT_RESTRICTION {
        return Err(last);
    }
    for (kind, name) in [
        (LOGON32_LOGON_UNLOCK, "unlock"),
        (LOGON32_LOGON_NETWORK, "network"),
    ] {
        match logon(form, password, kind) {
            Ok(()) => return Ok(()),
            Err(code) => {
                log::info!(
                    "lock screen: {name} logon as {} failed (Win32 error {code})",
                    form.label
                );
                last = code;
            }
        }
    }
    // Windows only reports a refused logon type after the password matched.
    if last == ERROR_LOGON_TYPE_NOT_GRANTED {
        return Ok(());
    }
    Err(last)
}

/// Validates the password of the signed-in account. `password` is
/// NUL-terminated UTF-16. Returns the last Win32 error on failure.
pub fn check_password(password: &[u16]) -> Result<(), u32> {
    let mut last = ERROR_LOGON_FAILURE;
    for form in forms() {
        match check_form(&form, password) {
            Ok(()) => {
                log::info!("lock screen: password accepted ({})", form.label);
                return Ok(());
            }
            // Only a wrong name or password is worth a second form.
            Err(code) => {
                last = code;
                if code != ERROR_LOGON_FAILURE {
                    break;
                }
            }
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_most_two_forms() {
        let f = forms_for(
            "jane".into(),
            ".".into(),
            None,
            Some("jane@example.com".into()),
        );
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].domain.as_deref(), Some("."));
        assert_eq!(f[1].domain.as_deref(), Some("MicrosoftAccount"));
        let f = forms_for(
            "jane".into(),
            "CORP".into(),
            Some("jane@corp.example".into()),
            Some("jane@example.com".into()),
        );
        assert_eq!(f.len(), 2);
        assert_eq!(f[1].domain, None);
        assert_eq!(forms_for("jane".into(), ".".into(), None, None).len(), 1);
    }

    #[test]
    fn sanitize_drops_line_breaks() {
        let mut p: Vec<u16> = "pa\r\nss\0".encode_utf16().collect();
        sanitize(&mut p);
        assert_eq!(String::from_utf16_lossy(&p), "pass");
    }
}
