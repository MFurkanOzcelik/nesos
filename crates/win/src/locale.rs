//! What Windows says about the user's language and country.

use windows_sys::Win32::Globalization::{GetLocaleInfoEx, GetUserDefaultUILanguage, LOCALE_SINTLSYMBOL};

const LANG_TURKISH: u16 = 0x1f;

/// Windows itself is shown in Turkish.
pub fn windows_turkish() -> bool {
    // SAFETY: no arguments; the low ten bits are the primary language.
    unsafe { GetUserDefaultUILanguage() & 0x3ff == LANG_TURKISH }
}

/// The currency of the Windows region ("USD").
pub fn region_currency() -> Option<String> {
    let mut buf = [0u16; 9];
    // SAFETY: a null name means the user's own region; `buf` is live and its length is passed.
    let n = unsafe { GetLocaleInfoEx(std::ptr::null(), LOCALE_SINTLSYMBOL, buf.as_mut_ptr(), buf.len() as i32) };
    let s = String::from_utf16_lossy(buf.get(..3).filter(|_| n >= 4)?);
    s.bytes().all(|b| b.is_ascii_uppercase()).then_some(s)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_region_has_a_currency() {
        assert_eq!(super::region_currency().map(|c| c.len()), Some(3));
    }
}
