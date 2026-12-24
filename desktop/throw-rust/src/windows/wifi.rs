//! Lists nearby Wi-Fi networks and connects to saved ones through Windows' WLAN
//! service. The library is loaded only while it is needed, because some Windows
//! editions do not include it. Throw never reads or asks for a Wi-Fi password.
use super::platform::wide;
use std::{
    ffi::c_void,
    mem::transmute,
    ptr::{addr_of, null, null_mut},
    time::{Duration, Instant},
};
use throw_launcher::wifi::{tidy, Network};
use windows_sys::{
    core::GUID,
    Win32::{Foundation::*, NetworkManagement::WiFi::*, System::LibraryLoader::*},
};

const POWER_STATE_INVALID: u32 = 0x8034_2002;

type Open = unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut HANDLE) -> u32;
type Close = unsafe extern "system" fn(HANDLE, *const c_void) -> u32;
type Interfaces =
    unsafe extern "system" fn(HANDLE, *const c_void, *mut *mut WLAN_INTERFACE_INFO_LIST) -> u32;
type Networks = unsafe extern "system" fn(
    HANDLE,
    *const GUID,
    u32,
    *const c_void,
    *mut *mut WLAN_AVAILABLE_NETWORK_LIST,
) -> u32;
type Scan = unsafe extern "system" fn(
    HANDLE,
    *const GUID,
    *const DOT11_SSID,
    *const WLAN_RAW_DATA,
    *const c_void,
) -> u32;
type Connect = unsafe extern "system" fn(
    HANDLE,
    *const GUID,
    *const WLAN_CONNECTION_PARAMETERS,
    *const c_void,
) -> u32;
type Free = unsafe extern "system" fn(*const c_void);

pub struct Wifi {
    module: HMODULE,
    client: HANDLE,
    close: Close,
    networks: Networks,
    scan: Scan,
    connect: Connect,
    free: Free,
    adapters: Vec<GUID>,
}

impl Drop for Wifi {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.client, null());
            FreeLibrary(self.module);
        }
    }
}

fn explain(code: u32) -> String {
    match code {
        POWER_STATE_INVALID => "Wi-Fi is turned off. Turn it on in Windows first.".into(),
        ERROR_ACCESS_DENIED => {
            "Windows blocked the Wi-Fi list. Allow Location for desktop apps in Privacy settings."
                .into()
        }
        ERROR_SERVICE_NOT_ACTIVE => "The Windows Wi-Fi service is not running.".into(),
        _ => format!("Windows could not use Wi-Fi ({code})."),
    }
}

fn text(units: &[u16]) -> String {
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

impl Wifi {
    pub unsafe fn open() -> Result<Self, String> {
        let missing = || "This PC has no Wi-Fi support.".to_string();
        let module = LoadLibraryExW(
            wide("wlanapi.dll").as_ptr(),
            null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if module.is_null() {
            return Err(missing());
        }
        let opened = Self::connect_service(module, missing);
        if opened.is_err() {
            FreeLibrary(module);
        }
        opened
    }

    unsafe fn connect_service(
        module: HMODULE,
        missing: impl Fn() -> String,
    ) -> Result<Self, String> {
        let find = |name: &std::ffi::CStr| {
            GetProcAddress(module, name.as_ptr().cast()).ok_or_else(&missing)
        };
        type Raw = unsafe extern "system" fn() -> isize;
        let open = transmute::<Raw, Open>(find(c"WlanOpenHandle")?);
        let close = transmute::<Raw, Close>(find(c"WlanCloseHandle")?);
        let interfaces = transmute::<Raw, Interfaces>(find(c"WlanEnumInterfaces")?);
        let networks = transmute::<Raw, Networks>(find(c"WlanGetAvailableNetworkList")?);
        let scan = transmute::<Raw, Scan>(find(c"WlanScan")?);
        let connect = transmute::<Raw, Connect>(find(c"WlanConnect")?);
        let free = transmute::<Raw, Free>(find(c"WlanFreeMemory")?);

        let (mut version, mut client) = (0, null_mut());
        let status = open(2, null(), &mut version, &mut client);
        if status != ERROR_SUCCESS {
            return Err(explain(status));
        }
        let mut list = null_mut();
        let status = interfaces(client, null(), &mut list);
        let mut adapters = Vec::new();
        if status == ERROR_SUCCESS && !list.is_null() {
            let first = addr_of!((*list).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>();
            for i in 0..(*list).dwNumberOfItems as usize {
                adapters.push((*first.add(i)).InterfaceGuid);
            }
            free(list.cast());
        }
        if adapters.is_empty() {
            close(client, null());
            return Err(if status == ERROR_SUCCESS {
                "No Wi-Fi adapter was found on this PC.".into()
            } else {
                explain(status)
            });
        }
        Ok(Self {
            module,
            client,
            close,
            networks,
            scan,
            connect,
            free,
            adapters,
        })
    }

    unsafe fn list_adapter(&self, adapter: &GUID) -> Result<Vec<Network>, String> {
        let mut list = null_mut();
        let status = (self.networks)(self.client, adapter, 0, null(), &mut list);
        if status != ERROR_SUCCESS || list.is_null() {
            return Err(explain(status));
        }
        let first = addr_of!((*list).Network).cast::<WLAN_AVAILABLE_NETWORK>();
        let found = (0..(*list).dwNumberOfItems as usize)
            .map(|i| {
                let item = &*first.add(i);
                let length = (item.dot11Ssid.uSSIDLength as usize).min(item.dot11Ssid.ucSSID.len());
                Network {
                    name: String::from_utf8_lossy(&item.dot11Ssid.ucSSID[..length]).into_owned(),
                    profile: (item.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0)
                        .then(|| text(&item.strProfileName)),
                    signal: item.wlanSignalQuality,
                    secured: item.bSecurityEnabled != 0,
                    connected: item.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                }
            })
            .collect();
        (self.free)(list.cast());
        Ok(found)
    }

    /// Networks from every adapter; fails only when no adapter could answer.
    pub unsafe fn list(&self) -> Result<Vec<Network>, String> {
        let mut found = Vec::new();
        let mut answered = false;
        let mut failure = String::new();
        for adapter in &self.adapters {
            match self.list_adapter(adapter) {
                Ok(networks) => {
                    answered = true;
                    found.extend(networks);
                }
                Err(error) => failure = error,
            }
        }
        if answered {
            Ok(tidy(found))
        } else {
            Err(failure)
        }
    }

    /// Asks Windows to look for networks again. Windows allows four seconds.
    pub unsafe fn rescan(&self) {
        for adapter in &self.adapters {
            (self.scan)(self.client, adapter, null(), null(), null());
        }
        std::thread::sleep(Duration::from_secs(4));
    }

    /// Connects with a saved profile and waits until Windows reports the result.
    pub unsafe fn connect(&self, name: &str) -> Result<(), String> {
        let (adapter, profile) = self
            .adapters
            .iter()
            .find_map(|adapter| {
                let networks = self.list_adapter(adapter).ok()?;
                let network = networks
                    .into_iter()
                    .find(|network| network.name == name && network.profile.is_some())?;
                Some((adapter, network.profile?))
            })
            .ok_or_else(|| format!("{name} is no longer in range."))?;
        let profile_name = wide(profile);
        let request = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: profile_name.as_ptr(),
            pDot11Ssid: null_mut(),
            pDesiredBssidList: null_mut(),
            dot11BssType: dot11_BSS_type_any,
            dwFlags: 0,
        };
        let status = (self.connect)(self.client, adapter, &request, null());
        if status != ERROR_SUCCESS {
            return Err(explain(status));
        }
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(500));
            let connected = self.list_adapter(adapter).is_ok_and(|networks| {
                networks
                    .iter()
                    .any(|network| network.connected && network.name == name)
            });
            if connected {
                return Ok(());
            }
        }
        Err(format!(
            "Could not connect to {name}. Its password may have changed."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "needs a Wi-Fi adapter; lists networks without connecting"]
    fn real_adapter_lists_networks() {
        unsafe {
            let wifi = Wifi::open().unwrap();
            let before = wifi.list().unwrap();
            wifi.rescan();
            let after = wifi.list().unwrap();
            println!(
                "networks {} then {}, saved {}, connected {}",
                before.len(),
                after.len(),
                after.iter().filter(|n| n.profile.is_some()).count(),
                after.iter().filter(|n| n.connected).count()
            );
            assert!(!after.is_empty());
            assert!(wifi
                .connect("throw-missing-network")
                .unwrap_err()
                .contains("no longer in range"));
        }
    }
}
