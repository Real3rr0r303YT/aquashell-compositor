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

//! The AquaShell PIN: an optional passcode for the AquaShell lock screen,
//! separate from the Windows password and the Windows Hello PIN.
//!
//! Only a salted hash is stored, in `[lockscreen] pin_hash`:
//! `pbkdf2-sha256$<iterations>$<salt hex>$<hash hex>`, computed with
//! Windows' `BCryptDeriveKeyPBKDF2` (HMAC-SHA256) and a 16-byte random salt
//! from `BCryptGenRandom`.

use windows_sys::Win32::Security::Cryptography::{
    BCryptDeriveKeyPBKDF2, BCryptGenRandom, BCRYPT_HMAC_SHA256_ALG_HANDLE,
    BCRYPT_USE_SYSTEM_PREFERRED_RNG,
};

const SCHEME: &str = "pbkdf2-sha256";
const ITERATIONS: u64 = 200_000;
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;
pub const MIN_LEN: usize = 4;
pub const MAX_LEN: usize = 32;

/// A PIN may hold digits, letters and symbols, 4 to 32 of them, no spaces.
pub fn valid(pin: &[u16]) -> bool {
    let s = String::from_utf16_lossy(pin);
    let n = s.chars().count();
    (MIN_LEN..=MAX_LEN).contains(&n) && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn derive(pin: &[u16], salt: &[u8], iterations: u64) -> Option<[u8; HASH_LEN]> {
    let mut secret = String::from_utf16_lossy(pin).into_bytes();
    let mut out = [0u8; HASH_LEN];
    let status = unsafe {
        BCryptDeriveKeyPBKDF2(
            BCRYPT_HMAC_SHA256_ALG_HANDLE,
            secret.as_ptr(),
            secret.len() as u32,
            salt.as_ptr(),
            salt.len() as u32,
            iterations,
            out.as_mut_ptr(),
            HASH_LEN as u32,
            0,
        )
    };
    secret.iter_mut().for_each(|b| *b = 0);
    (status == 0).then_some(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The stored form of a new PIN.
pub fn hash(pin: &[u16]) -> Option<String> {
    let mut salt = [0u8; SALT_LEN];
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            salt.as_mut_ptr(),
            SALT_LEN as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return None;
    }
    let key = derive(pin, &salt, ITERATIONS)?;
    Some(format!(
        "{SCHEME}${ITERATIONS}${}${}",
        hex(&salt),
        hex(&key)
    ))
}

/// True when `pin` matches the stored hash.
pub fn verify(pin: &[u16], stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    let [scheme, iterations, salt, expected] = parts.as_slice() else {
        return false;
    };
    let (Ok(iterations), Some(salt), Some(expected)) =
        (iterations.parse::<u64>(), unhex(salt), unhex(expected))
    else {
        return false;
    };
    if *scheme != SCHEME || !(1_000..=10_000_000).contains(&iterations) {
        return false;
    }
    let Some(key) = derive(pin, &salt, iterations) else {
        return false;
    };
    // Constant time: compare every byte.
    expected.len() == key.len() && expected.iter().zip(key).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
}

/// True when a PIN is set and has a readable hash.
pub fn is_set(stored: &str) -> bool {
    stored.starts_with(SCHEME) && stored.split('$').count() == 4
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn hash_and_verify() {
        let stored = hash(&w("4711")).unwrap();
        assert!(is_set(&stored));
        assert!(verify(&w("4711"), &stored));
        assert!(!verify(&w("4712"), &stored));
        assert!(!verify(&w("4711"), "pbkdf2-sha256$x$00$00"));
        assert!(!verify(&w("4711"), ""));
        // A fresh salt every time.
        assert_ne!(stored, hash(&w("4711")).unwrap());
    }

    #[test]
    fn pin_rules() {
        assert!(valid(&w("1234")));
        assert!(valid(&w("Tahoe!26")));
        assert!(!valid(&w("123")));
        assert!(!valid(&w("12 34")));
        assert!(!valid(&w(&"9".repeat(33))));
    }
}
