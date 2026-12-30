//! Sealing, the same format as the phone page and 1.3.0 (tweetnacl `secretbox`):
//! `base64url(nonce(24) ‖ tag(16) ‖ ciphertext)`, XSalsa20-Poly1305 with a random nonce per box.
//! RustCrypto's `crypto_secretbox` puts the tag in front like NaCl does; the unit test below
//! checks a box made by tweetnacl 1.0.3 (the library the page and Electron use) byte for byte.

use crypto_secretbox::aead::{Aead, KeyInit};
use crypto_secretbox::{Key, Nonce, XSalsa20Poly1305};

pub const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;
/// Nonce + Poly1305 tag: the shortest box (`openBytes`: `data.length < 40` is refused).
const OVERHEAD: usize = NONCE_LEN + 16;

/// Bytes from the system's CSPRNG (BCryptGenRandom, the system preferred RNG).
pub fn random(buf: &mut [u8]) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
        // SAFETY: the buffer is valid for its length; no algorithm handle with this flag.
        let st = unsafe { BCryptGenRandom(0 as _, buf.as_mut_ptr(), buf.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        // A failing system RNG leaves nothing safe to do: secrets made from zeros would be guessable.
        assert!(st >= 0, "system random number generator failed");
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(buf)).expect("urandom");
    }
}

pub fn random_vec(n: usize) -> Vec<u8> {
    let mut v = vec![0; n];
    random(&mut v);
    v
}

/// `nacl.randomBytes(n)` as lowercase hex (`crypto.randomBytes(n).toString('hex')`).
pub fn random_hex(n: usize) -> String {
    random_vec(n).iter().map(|b| format!("{b:02x}")).collect()
}

/// `newSecret()`: 32 random bytes, base64url.
pub fn new_secret() -> String {
    b64(&random_vec(KEY_LEN))
}

/// `sealBytes(key, bytes)`.
pub fn seal_bytes(key: &[u8; KEY_LEN], plain: &[u8]) -> Vec<u8> {
    let mut n = [0u8; NONCE_LEN];
    random(&mut n);
    seal_with_nonce(key, &n, plain)
}

fn seal_with_nonce(key: &[u8; KEY_LEN], n: &[u8; NONCE_LEN], plain: &[u8]) -> Vec<u8> {
    let c = XSalsa20Poly1305::new(Key::from_slice(key));
    // Err only for plaintexts past the cipher's limit (256 GiB); ours are at most 256 KiB.
    let boxed = c.encrypt(Nonce::from_slice(n), plain).expect("secretbox");
    let mut out = Vec::with_capacity(NONCE_LEN + boxed.len());
    out.extend_from_slice(n);
    out.extend_from_slice(&boxed);
    out
}

/// `openBytes(key, data)`: `None` when it is too short or was not sealed with this key.
pub fn open_bytes(key: &[u8; KEY_LEN], data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < OVERHEAD {
        return None;
    }
    let c = XSalsa20Poly1305::new(Key::from_slice(key));
    c.decrypt(Nonce::from_slice(&data[..NONCE_LEN]), &data[NONCE_LEN..]).ok()
}

/// `seal(key, obj)`: JSON, sealed, base64url.
pub fn seal(key: &[u8; KEY_LEN], v: &serde_json::Value) -> String {
    b64(&seal_bytes(key, v.to_string().as_bytes()))
}

/// `open(key, s)`: `None` unless it opens and is JSON.
pub fn open(key: &[u8; KEY_LEN], s: &str) -> Option<serde_json::Value> {
    let b = open_bytes(key, &unb64(s)?)?;
    serde_json::from_slice(&b).ok()
}

/// A base64url key of exactly 32 bytes.
pub fn key_of(s: &str) -> Option<[u8; KEY_LEN]> {
    unb64(s)?.try_into().ok()
}

const ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64url without padding (`Buffer.toString('base64url')`).
pub fn b64(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        let k = c.len() + 1;
        for i in 0..k {
            s.push(ALPHA[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    s
}

/// Base64url decoding (`Buffer.from(s, 'base64url')`); also takes `+` `/` and `=` padding as
/// Node does. `None` for any other character.
pub fn unb64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for ch in s.bytes() {
        let v = match ch {
            b'A'..=b'Z' => ch - b'A',
            b'a'..=b'z' => ch - b'a' + 26,
            b'0'..=b'9' => ch - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// Made with tweetnacl 1.0.3 (`nacl-fast.js`, the copy the page is served):
    /// key = 0..32, nonce = 100..124, the message below.
    const MSG: &str = "{\"p\":\"/items\",\"t\":1733650000000,\"n\":\"Adacık\"}";
    const TWEETNACL_BOX: &str = "71e94d0b791d7298ac7dfb99282bbf7e799be9eb0094e180c4984ee715a8816c1c900990d7957d2e963c72a43abbf9a48a01d6226d76ff8596d2a609226e";
    const TWEETNACL_SEALED: &str = "ZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXp7celNC3kdcpisffuZKCu_fnmb6esAlOGAxJhO5xWogWwckAmQ15V9LpY8cqQ6u_mkigHWIm12_4WW0qYJIm4";

    fn key() -> [u8; 32] {
        std::array::from_fn(|i| i as u8)
    }

    #[test]
    fn same_bytes_as_tweetnacl() {
        let n: [u8; 24] = std::array::from_fn(|i| 100 + i as u8);
        let sealed = seal_with_nonce(&key(), &n, MSG.as_bytes());
        assert_eq!(&sealed[24..], hex(TWEETNACL_BOX).as_slice());
        assert_eq!(b64(&sealed), TWEETNACL_SEALED);
        // and the other way: what tweetnacl sealed opens here
        let v = open(&key(), TWEETNACL_SEALED).unwrap();
        assert_eq!(v["n"], "Adacık");
    }

    #[test]
    fn tampered_or_wrong_key_fails() {
        let s = seal_bytes(&key(), b"hello");
        assert_eq!(open_bytes(&key(), &s).unwrap(), b"hello");
        let mut bad = s.clone();
        bad[30] ^= 1;
        assert!(open_bytes(&key(), &bad).is_none());
        assert!(open_bytes(&[9; 32], &s).is_none());
        assert!(open_bytes(&key(), &s[..39]).is_none());
        assert!(open(&key(), "not base64!").is_none());
    }

    #[test]
    fn base64url_round_trip() {
        for n in 0..70 {
            let d: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(unb64(&b64(&d)).unwrap(), d);
        }
        assert_eq!(b64(b"\xfb\xff"), "-_8");
        assert_eq!(unb64("-_8=").unwrap(), b"\xfb\xff");
        assert_eq!(new_secret().len(), 43);
        assert_eq!(random_hex(6).len(), 12);
        assert!(key_of(&new_secret()).is_some());
        assert!(key_of("AAAA").is_none());
    }
}
