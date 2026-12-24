//! Turns Windows' own Night light on or off. Windows has no public API for it,
//! so this edits the saved state that Quick Settings uses. Any layout other than
//! the known one is refused and left unchanged.
use super::platform::wide;
use std::{
    ptr::{null, null_mut},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{Foundation::*, System::Registry::*};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.bluelightreductionstate\windows.data.bluelightreduction.bluelightreductionstate";
const HEADER: &[u8] = b"CB\x01\0\x0a\x02\x01\0\x2a\x06";
const BEFORE_SIZE: &[u8] = b"\x2a\x2b\x0e";
const BODY: &[u8] = b"CB\x01\0";
/// Present only while Night light is on.
const ON: &[u8] = b"\x10\0";
const TRAILER: &[u8] = b"\0\0\0\0";

/// Returns the opposite state, stamped with `now`, and whether it is on.
fn toggled(data: &[u8], now: u64) -> Option<(Vec<u8>, bool)> {
    let rest = data.strip_prefix(HEADER)?;
    let stamp = rest.iter().take(10).position(|byte| byte & 0x80 == 0)? + 1;
    let (&size, body) = rest[stamp..].strip_prefix(BEFORE_SIZE)?.split_first()?;
    if size >= 0x7e || body.strip_suffix(TRAILER)?.len() + 1 != usize::from(size) {
        return None;
    }
    let fields = body.strip_prefix(BODY)?;
    let (fields, on) = match fields.strip_prefix(ON) {
        Some(fields) => (fields, false),
        None => (fields, true),
    };

    let mut next = HEADER.to_vec();
    let mut left = now;
    while left > 0x7f {
        next.push(left as u8 | 0x80);
        left >>= 7;
    }
    next.push(left as u8);
    next.extend_from_slice(BEFORE_SIZE);
    next.push(if on { size + 2 } else { size - 2 });
    next.extend_from_slice(BODY);
    if on {
        next.extend_from_slice(ON);
    }
    next.extend_from_slice(fields);
    Some((next, on))
}

/// Switches Night light and returns whether it is now on.
pub unsafe fn toggle() -> Result<bool, String> {
    let mut key = null_mut();
    if RegOpenKeyExW(
        HKEY_CURRENT_USER,
        wide(KEY).as_ptr(),
        0,
        KEY_QUERY_VALUE | KEY_SET_VALUE,
        &mut key,
    ) != ERROR_SUCCESS
    {
        return Err("Night light has not been used on this PC yet. Turn it on once in Windows Settings, Display, then try again.".into());
    }
    let result = toggle_key(key);
    RegCloseKey(key);
    result
}

unsafe fn toggle_key(key: HKEY) -> Result<bool, String> {
    let name = wide("Data");
    let mut data = [0u8; 256];
    let mut size = data.len() as u32;
    let mut kind = 0;
    let status = RegQueryValueExW(
        key,
        name.as_ptr(),
        null(),
        &mut kind,
        data.as_mut_ptr(),
        &mut size,
    );
    if status != ERROR_SUCCESS || kind != REG_BINARY {
        return Err(format!("Cannot read the Night light state ({status})."));
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    let (next, on) = toggled(&data[..size as usize], now)
        .ok_or("This version of Windows stores Night light differently. Nothing was changed.")?;
    let status = RegSetValueExW(
        key,
        name.as_ptr(),
        0,
        REG_BINARY,
        next.as_ptr(),
        next.len() as u32,
    );
    if status == ERROR_SUCCESS {
        Ok(on)
    } else {
        Err(format!("Cannot change Night light ({status})."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Written by Windows 10 22H2 while Night light was on.
    const SAVED_ON: &[u8] = b"CB\x01\0\x0a\x02\x01\0\x2a\x06\xd7\x80\xb4\xd9\x06\x2a\x2b\x0e\x15CB\x01\0\x10\0\xd0\x0a\x02\xc6\x14\xfa\xca\xa5\xf1\x8f\xf3\xe4\xee\x01\0\0\0\0";
    const STAMP: u64 = 0x57 | 0x34 << 14 | 0x59 << 21 | 0x06 << 28;

    #[test]
    fn switches_off_and_back_to_the_original_bytes() {
        let (off, on) = toggled(SAVED_ON, STAMP).unwrap();
        assert!(!on);
        assert_eq!(off.len(), SAVED_ON.len() - 2);
        assert_eq!(off[18], 0x13);
        let (back, on) = toggled(&off, STAMP).unwrap();
        assert!(on);
        assert_eq!(back, SAVED_ON);
    }

    #[test]
    fn unknown_layouts_are_refused() {
        assert!(toggled(&[], STAMP).is_none());
        for end in 0..SAVED_ON.len() {
            assert!(toggled(&SAVED_ON[..end], STAMP).is_none());
        }
        for index in [0, 9, 15, 18, 19, 22] {
            let mut data = SAVED_ON.to_vec();
            data[index] ^= 0x01;
            assert!(toggled(&data, STAMP).is_none(), "byte {index}");
        }
    }

    #[test]
    #[ignore = "changes this PC's screen colors for a moment"]
    fn real_night_light_switches_and_returns() {
        unsafe {
            let first = toggle().unwrap();
            std::thread::sleep(std::time::Duration::from_secs(3));
            assert_eq!(toggle().unwrap(), !first);
        }
    }
}
