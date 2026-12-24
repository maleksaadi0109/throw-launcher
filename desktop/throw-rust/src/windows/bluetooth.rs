//! Lists paired Bluetooth devices and connects or disconnects audio ones.
//! Windows offers that switch only for audio; keyboards, mice and controllers
//! reconnect by themselves, so those open Bluetooth settings instead.
use super::{
    platform::{wide, ShellApartment},
    sound::{enumerator, take},
};
use std::{
    mem::{size_of, transmute, zeroed},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use throw_launcher::live::Item;
use windows::{
    core::HSTRING,
    Win32::{
        Media::{Audio::*, KernelStreaming::*},
        System::Com::CLSCTX_ALL,
    },
};
use windows_sys::Win32::{Devices::Bluetooth::*, Foundation::*, System::LibraryLoader::*};

type FirstRadio = unsafe extern "system" fn(
    *const BLUETOOTH_FIND_RADIO_PARAMS,
    *mut HANDLE,
) -> HBLUETOOTH_RADIO_FIND;
type CloseRadio = unsafe extern "system" fn(HBLUETOOTH_RADIO_FIND) -> i32;
type FirstDevice = unsafe extern "system" fn(
    *const BLUETOOTH_DEVICE_SEARCH_PARAMS,
    *mut BLUETOOTH_DEVICE_INFO,
) -> HBLUETOOTH_DEVICE_FIND;
type NextDevice =
    unsafe extern "system" fn(HBLUETOOTH_DEVICE_FIND, *mut BLUETOOTH_DEVICE_INFO) -> i32;
type CloseDevice = unsafe extern "system" fn(HBLUETOOTH_DEVICE_FIND) -> i32;

struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

struct Paired {
    /// Twelve hexadecimal digits, as they appear in Windows device paths.
    address: String,
    name: String,
    connected: bool,
}

/// Remembered devices only; this never searches the air for new ones.
unsafe fn paired() -> Result<Vec<Paired>, String> {
    let missing = || "This PC has no Bluetooth support.".to_string();
    // Loaded only when needed: some Windows editions do not include it.
    let module = LoadLibraryExW(
        wide("bluetoothapis.dll").as_ptr(),
        null_mut(),
        LOAD_LIBRARY_SEARCH_SYSTEM32,
    );
    if module.is_null() {
        return Err(missing());
    }
    let library = Library(module);
    type Raw = unsafe extern "system" fn() -> isize;
    let find =
        |name: &std::ffi::CStr| GetProcAddress(library.0, name.as_ptr().cast()).ok_or_else(missing);
    let first_radio = transmute::<Raw, FirstRadio>(find(c"BluetoothFindFirstRadio")?);
    let close_radio = transmute::<Raw, CloseRadio>(find(c"BluetoothFindRadioClose")?);
    let first_device = transmute::<Raw, FirstDevice>(find(c"BluetoothFindFirstDevice")?);
    let next_device = transmute::<Raw, NextDevice>(find(c"BluetoothFindNextDevice")?);
    let close_device = transmute::<Raw, CloseDevice>(find(c"BluetoothFindDeviceClose")?);

    let mut radio = null_mut();
    let radios = first_radio(
        &BLUETOOTH_FIND_RADIO_PARAMS {
            dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
        },
        &mut radio,
    );
    if radios.is_null() {
        return Err("Bluetooth is turned off or not available.".into());
    }
    close_radio(radios);
    CloseHandle(radio);

    let search = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: 1,
        fReturnRemembered: 1,
        fReturnUnknown: 0,
        fReturnConnected: 1,
        fIssueInquiry: 0,
        cTimeoutMultiplier: 0,
        hRadio: null_mut(),
    };
    let mut info: BLUETOOTH_DEVICE_INFO = zeroed();
    info.dwSize = size_of::<BLUETOOTH_DEVICE_INFO>() as u32;
    let mut devices: Vec<Paired> = Vec::new();
    let search = first_device(&search, &mut info);
    if search.is_null() {
        return Ok(devices);
    }
    loop {
        let end = info.szName.iter().position(|&c| c == 0).unwrap_or(248);
        let name = String::from_utf16_lossy(&info.szName[..end]);
        let address = format!("{:012x}", info.Address.Anonymous.ullLong);
        if !name.trim().is_empty() && devices.iter().all(|known| known.address != address) {
            devices.push(Paired {
                address,
                name,
                connected: info.fConnected != 0,
            });
        }
        if next_device(search, &mut info) == 0 {
            break;
        }
    }
    close_device(search);
    Ok(devices)
}

/// Audio drivers behind Bluetooth sound devices, including disconnected ones.
unsafe fn audio_paths() -> windows::core::Result<Vec<String>> {
    let found = enumerator()?.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATEMASK_ALL))?;
    let mut paths = Vec::new();
    for i in 0..found.GetCount()? {
        let path = found
            .Item(i)
            .and_then(|device| device.Activate::<IDeviceTopology>(CLSCTX_ALL, None))
            .and_then(|topology| topology.GetConnector(0))
            .and_then(|connector| connector.GetDeviceIdConnectedTo());
        if let Ok(path) = path {
            let path = take(path);
            if path.to_lowercase().contains("bth") && !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    Ok(paths)
}

fn belongs(path: &str, address: &str) -> bool {
    path.to_lowercase().contains(address)
}

pub unsafe fn items() -> Result<Vec<Item>, String> {
    let _apartment = ShellApartment::initialize()?;
    let paths = audio_paths().unwrap_or_default();
    let mut items: Vec<_> = paired()?
        .into_iter()
        .map(|device| {
            let direct = paths.iter().any(|path| belongs(path, &device.address));
            Item {
                detail: format!(
                    "Bluetooth · {}",
                    match (device.connected, direct) {
                        (true, true) => "Connected · Enter to disconnect",
                        (false, true) => "Paired · Enter to connect",
                        (true, false) => "Connected",
                        (false, false) => "Paired · Turn it on to connect",
                    }
                ),
                key: device.address,
                name: device.name,
                active: device.connected,
                direct,
            }
        })
        .collect();
    items.sort_by_key(|item| (!item.active, !item.direct));
    Ok(items)
}

pub unsafe fn switch(item: &Item) -> Result<String, String> {
    let _apartment = ShellApartment::initialize()?;
    let connect = !item.active;
    let failure = || {
        format!(
            "Could not {} {}.{}",
            if connect { "connect" } else { "disconnect" },
            item.name,
            if connect { " Is it on and nearby?" } else { "" }
        )
    };
    let devices = enumerator().map_err(|_| failure())?;
    let property = KSIDENTIFIER {
        Anonymous: KSIDENTIFIER_0 {
            Anonymous: KSIDENTIFIER_0_0 {
                Set: KSPROPSETID_BtAudio,
                Id: if connect {
                    KSPROPERTY_ONESHOT_RECONNECT.0
                } else {
                    KSPROPERTY_ONESHOT_DISCONNECT.0
                } as u32,
                Flags: KSPROPERTY_TYPE_GET,
            },
        },
    };
    let mut asked = false;
    for path in audio_paths().map_err(|_| failure())? {
        if !belongs(&path, &item.key) {
            continue;
        }
        let mut returned = 0;
        asked |= devices
            .GetDevice(&HSTRING::from(path))
            .and_then(|device| device.Activate::<IKsControl>(CLSCTX_ALL, None))
            .and_then(|control| {
                control.KsProperty(
                    &property,
                    size_of::<KSIDENTIFIER>() as u32,
                    null::<u8>() as *mut _,
                    0,
                    &mut returned,
                )
            })
            .is_ok();
    }
    if !asked {
        return Err(failure());
    }
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(500));
        if paired()?
            .iter()
            .any(|device| device.address == item.key && device.connected == connect)
        {
            return Ok(format!(
                "{} {}.",
                if connect {
                    "Connected to"
                } else {
                    "Disconnected"
                },
                item.name
            ));
        }
    }
    Err(failure())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_drivers_match_their_own_device_only() {
        let path = r"{2}.\\?\bthenum#{0000110b-0000-1000-8000-00805f9b34fb}_vid&0001004c_pid&200e#7&1a2b3c4d&0&A1B2C3D4E5F6_C00000000#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\src";
        assert!(belongs(path, "a1b2c3d4e5f6"));
        assert!(!belongs(path, "a1b2c3d4e5f7"));
    }

    #[test]
    #[ignore = "reads this PC's paired Bluetooth devices without changing them"]
    fn real_paired_devices_are_listed() {
        let items = unsafe { items() };
        println!(
            "paired: {:?}",
            items.map(|items| items
                .iter()
                .map(|i| (i.active, i.direct))
                .collect::<Vec<_>>())
        );
    }
}
