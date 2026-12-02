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

//! "Sign in with Windows Hello" on the lock screen.
//!
//! `CredUIPromptForWindowsCredentialsW` with `CREDUIWIN_ENUMERATE_CURRENT_USER`
//! opens the native Windows security dialog for the signed-in account, with
//! the sign-in options Windows offers for it: PIN, fingerprint, face or
//! password. The credential it returns is checked by the Local Security
//! Authority with `LsaLogonUser`, and the resulting logon must belong to the
//! signed-in user. When the LSA check fails for a password credential, the
//! password is unpacked and checked with [`crate::auth::check_password`].
//!
//! The dialog is modal and runs on a worker thread; the lock screen stays
//! responsive behind it.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LUID};
use windows_sys::Win32::Security::Authentication::Identity::{
    LsaConnectUntrusted, LsaDeregisterLogonProcess, LsaFreeReturnBuffer, LsaLogonUser,
    LsaNtStatusToWinError, LSA_STRING, SECURITY_LOGON_TYPE,
};
use windows_sys::Win32::Security::Credentials::{
    CredUIPromptForWindowsCredentialsW, CredUnPackAuthenticationBufferW,
    CREDUIWIN_ENUMERATE_CURRENT_USER, CREDUI_INFOW, CRED_PACK_PROTECTED_CREDENTIALS,
};
use windows_sys::Win32::Security::{
    AllocateLocallyUniqueId, EqualSid, GetTokenInformation, TokenUser, QUOTA_LIMITS, TOKEN_QUERY,
    TOKEN_SOURCE, TOKEN_USER,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::i18n::pick;
use crate::os::wide;

const ERROR_CANCELLED: u32 = 1223;

/// The result of one Windows Hello prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Windows accepted the credential of the signed-in user.
    Verified,
    /// The dialog was closed.
    Cancelled,
    /// The credential was refused; the Win32 error code.
    Rejected(u32),
}

impl Outcome {
    /// Packs the outcome into a window message parameter.
    pub fn to_wparam(self) -> usize {
        match self {
            Outcome::Verified => 0,
            Outcome::Cancelled => 1,
            Outcome::Rejected(code) => 2 | ((code as usize) << 8),
        }
    }

    pub fn from_wparam(w: usize) -> Self {
        match w & 0xFF {
            0 => Outcome::Verified,
            1 => Outcome::Cancelled,
            _ => Outcome::Rejected((w >> 8) as u32),
        }
    }
}

/// Shows the native Windows Hello / sign-in dialog for the current user and
/// verifies what was entered. Blocks until the dialog closes.
pub fn prompt(parent: HWND) -> Outcome {
    let caption = wide("AquaShell");
    let message = wide(pick(
        "Sign in with Windows Hello to unlock AquaShell.",
        "Mit Windows Hello anmelden, um AquaShell zu entsperren.",
    ));
    let info = CREDUI_INFOW {
        cbSize: std::mem::size_of::<CREDUI_INFOW>() as u32,
        hwndParent: parent,
        pszMessageText: message.as_ptr(),
        pszCaptionText: caption.as_ptr(),
        hbmBanner: std::ptr::null_mut(),
    };
    let mut package = 0u32;
    let mut out: *mut c_void = std::ptr::null_mut();
    let mut out_len = 0u32;
    let mut save = 0;
    let rc = unsafe {
        CredUIPromptForWindowsCredentialsW(
            &info,
            0,
            &mut package,
            std::ptr::null(),
            0,
            &mut out,
            &mut out_len,
            &mut save,
            CREDUIWIN_ENUMERATE_CURRENT_USER,
        )
    };
    if rc == ERROR_CANCELLED {
        log::info!("windows hello: dialog closed");
        return Outcome::Cancelled;
    }
    if rc != 0 || out.is_null() {
        log::info!("windows hello: dialog failed (Win32 error {rc})");
        return Outcome::Rejected(rc);
    }
    let outcome = match lsa_logon(package, out, out_len) {
        Ok(()) => Outcome::Verified,
        Err(code) => {
            log::info!("windows hello: LSA logon failed (Win32 error {code})");
            match unpacked_password(out, out_len) {
                Some(mut password) => {
                    let r = crate::auth::check_password(&password);
                    password.iter_mut().for_each(|c| *c = 0);
                    match r {
                        Ok(()) => Outcome::Verified,
                        Err(code) => Outcome::Rejected(code),
                    }
                }
                None => Outcome::Rejected(code),
            }
        }
    };
    unsafe {
        std::ptr::write_bytes(out as *mut u8, 0, out_len as usize);
        CoTaskMemFree(out);
    }
    log::info!("windows hello: {outcome:?}");
    outcome
}

/// The password inside a password credential, NUL-terminated UTF-16.
fn unpacked_password(buf: *const c_void, len: u32) -> Option<Vec<u16>> {
    let mut user = [0u16; 514];
    let mut domain = [0u16; 256];
    let mut password = vec![0u16; 512];
    let (mut ul, mut dl, mut pl) = (user.len() as u32, domain.len() as u32, 512u32);
    let ok = unsafe {
        CredUnPackAuthenticationBufferW(
            CRED_PACK_PROTECTED_CREDENTIALS,
            buf,
            len,
            user.as_mut_ptr(),
            &mut ul,
            domain.as_mut_ptr(),
            &mut dl,
            password.as_mut_ptr(),
            &mut pl,
        )
    } != 0;
    let n = password.iter().position(|&c| c == 0).unwrap_or(0);
    if !ok || n == 0 {
        password.iter_mut().for_each(|c| *c = 0);
        return None;
    }
    password.truncate(n + 1);
    Some(password)
}

/// The SID bytes of the user a token belongs to.
fn token_user(token: HANDLE) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 256];
    let mut len = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr() as *mut c_void,
            buf.len() as u32,
            &mut len,
        )
    } != 0;
    ok.then_some(buf)
}

fn same_user(token: HANDLE) -> bool {
    let mut own: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut own) } == 0 {
        return false;
    }
    let mine = token_user(own);
    unsafe { CloseHandle(own) };
    let (Some(a), Some(b)) = (mine, token_user(token)) else {
        return false;
    };
    let sa = unsafe { (*(a.as_ptr() as *const TOKEN_USER)).User.Sid };
    let sb = unsafe { (*(b.as_ptr() as *const TOKEN_USER)).User.Sid };
    unsafe { EqualSid(sa, sb) != 0 }
}

/// Checks a credential from the Windows security dialog with the LSA.
fn lsa_logon(package: u32, buf: *const c_void, len: u32) -> Result<(), u32> {
    let mut lsa: HANDLE = std::ptr::null_mut();
    let status = unsafe { LsaConnectUntrusted(&mut lsa) };
    if status != 0 {
        return Err(unsafe { LsaNtStatusToWinError(status) });
    }
    let mut origin_name = *b"AquaShell\0";
    let origin = LSA_STRING {
        Length: 9,
        MaximumLength: 10,
        Buffer: origin_name.as_mut_ptr(),
    };
    let mut source: TOKEN_SOURCE = unsafe { std::mem::zeroed() };
    for (d, s) in source.SourceName.iter_mut().zip(b"AquaShel") {
        *d = *s as i8;
    }
    unsafe { AllocateLocallyUniqueId(&mut source.SourceIdentifier) };
    let mut profile: *mut c_void = std::ptr::null_mut();
    let mut profile_len = 0u32;
    let mut luid: LUID = unsafe { std::mem::zeroed() };
    let mut token: HANDLE = std::ptr::null_mut();
    let mut quotas: QUOTA_LIMITS = unsafe { std::mem::zeroed() };
    let mut sub = 0i32;
    let status = unsafe {
        LsaLogonUser(
            lsa,
            &origin,
            SECURITY_LOGON_TYPE::Interactive,
            package,
            buf,
            len,
            std::ptr::null(),
            &source,
            &mut profile,
            &mut profile_len,
            &mut luid,
            &mut token,
            &mut quotas,
            &mut sub,
        )
    };
    let result = if status == 0 {
        if same_user(token) {
            Ok(())
        } else {
            log::warn!("windows hello: the credential belongs to another account");
            // ERROR_ACCESS_DENIED
            Err(5)
        }
    } else {
        Err(unsafe { LsaNtStatusToWinError(status) })
    };
    unsafe {
        if !profile.is_null() {
            LsaFreeReturnBuffer(profile);
        }
        if !token.is_null() {
            CloseHandle(token);
        }
        LsaDeregisterLogonProcess(lsa);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_round_trip() {
        for o in [
            Outcome::Verified,
            Outcome::Cancelled,
            Outcome::Rejected(1326),
            Outcome::Rejected(5),
        ] {
            assert_eq!(Outcome::from_wparam(o.to_wparam()), o);
        }
    }
}
