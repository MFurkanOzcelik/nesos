//! Streaming SHA-512 through Windows' CNG (BCrypt), so no hash crate is compiled in. Used to
//! verify a downloaded update against the `sha512` of `latest.yml`.

use std::ptr::null_mut;

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_HASH_HANDLE, BCRYPT_SHA512_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
    BCryptHashData,
};

pub(crate) struct Sha512(BCRYPT_HASH_HANDLE);

impl Sha512 {
    pub(crate) fn new() -> Option<Sha512> {
        let mut h: BCRYPT_HASH_HANDLE = null_mut();
        // SAFETY: the pseudo algorithm handle (Windows 10+) needs no provider; CNG allocates the
        // hash object itself when none is passed.
        let st = unsafe { BCryptCreateHash(BCRYPT_SHA512_ALG_HANDLE, &mut h, null_mut(), 0, null_mut(), 0, 0) };
        (st >= 0 && !h.is_null()).then_some(Sha512(h))
    }

    pub(crate) fn update(&mut self, data: &[u8]) {
        // Large chunks are fed in u32-sized pieces (BCryptHashData takes a u32 length).
        for c in data.chunks(u32::MAX as usize) {
            // SAFETY: valid hash handle; the input is only read.
            unsafe { BCryptHashData(self.0, c.as_ptr() as *mut u8, c.len() as u32, 0) };
        }
    }

    pub(crate) fn finish(self) -> Option<[u8; 64]> {
        let mut out = [0u8; 64];
        // SAFETY: valid hash handle and a 64-byte output (SHA-512).
        let st = unsafe { BCryptFinishHash(self.0, out.as_mut_ptr(), 64, 0) };
        (st >= 0).then_some(out)
    }
}

impl Drop for Sha512 {
    fn drop(&mut self) {
        // SAFETY: the handle came from BCryptCreateHash and is destroyed once.
        unsafe { BCryptDestroyHash(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_digest() {
        // SHA-512("abc"), FIPS 180-2 example, checked through the base64 the feed uses.
        let mut h = Sha512::new().unwrap();
        h.update(b"a");
        h.update(b"bc");
        let d = h.finish().unwrap();
        assert_eq!(&d[..4], &[0xdd, 0xaf, 0x35, 0xa1]);
        assert_eq!(&d[60..], &[0xa5, 0x4c, 0xa4, 0x9f]);
        let b64 = "3a81oZNherrMQXNJriBBMRLm+k6JqX6iCp7u5ktV05ohkpkqJ0/BqDa6PCOj/uu9RU1EI2Q86A4qmslPpUyknw==";
        assert!(adacik_core::update::sha512_matches(b64, &d));
    }
}
