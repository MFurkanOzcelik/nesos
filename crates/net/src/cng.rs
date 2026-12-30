//! Small one-shot helpers on Windows' own cryptography for the Spotify sign-in: random text,
//! SHA-256, and sealing a secret for this Windows user (DPAPI).

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, BCryptHash, CRYPT_INTEGER_BLOB,
    CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

/// base64url without padding (RFC 7636).
pub(crate) fn b64url(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = c.iter().fold(0u32, |n, b| n << 8 | *b as u32) << (8 * (3 - c.len()));
        for i in 0..=c.len() {
            out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// 32 random bytes as text; `None` when the system has no randomness to give.
pub(crate) fn random_text() -> Option<String> {
    let mut b = [0u8; 32];
    // SAFETY: the buffer is valid for its length; no algorithm handle with this flag.
    let st = unsafe { BCryptGenRandom(0 as _, b.as_mut_ptr(), b.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    (st >= 0).then(|| b64url(&b))
}

pub(crate) fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    // SAFETY: the pseudo algorithm handle needs no provider; the input is only read and the
    // output is 32 bytes, SHA-256's length.
    let st = unsafe {
        BCryptHash(BCRYPT_SHA256_ALG_HANDLE, null_mut(), 0, data.as_ptr() as *mut u8, data.len() as u32, out.as_mut_ptr(), 32)
    };
    (st >= 0).then_some(out)
}

/// Encrypts for this Windows user on this PC.
pub(crate) fn seal(plain: &[u8]) -> Option<Vec<u8>> {
    crypt(plain, true)
}

/// `None` when it was sealed by another user, on another PC, or is damaged.
pub(crate) fn unseal(sealed: &[u8]) -> Option<Vec<u8>> {
    crypt(sealed, false)
}

fn crypt(data: &[u8], seal: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: u32::try_from(data.len()).ok()?, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    // SAFETY: the input blob points to `data` and is only read; Windows allocates the output,
    // which is copied and freed below. No prompt may appear (UI_FORBIDDEN).
    unsafe {
        let ok = if seal {
            CryptProtectData(&input, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_example() {
        // RFC 7636, appendix B.
        let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(b64url(&sha256(v.as_bytes()).unwrap()), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(b64url(b"a"), "YQ");
        assert_eq!(b64url(b"ab"), "YWI");
    }

    #[test]
    fn random_differs() {
        let (a, b) = (random_text().unwrap(), random_text().unwrap());
        assert_eq!(a.len(), 43);
        assert_ne!(a, b);
    }

    #[test]
    fn sealed_and_back() {
        let s = seal(b"secret").unwrap();
        assert!(!s.windows(6).any(|w| w == b"secret"));
        assert_eq!(unseal(&s).as_deref(), Some(&b"secret"[..]));
        assert_eq!(unseal(b"junk"), None);
    }
}
