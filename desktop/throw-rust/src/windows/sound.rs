//! Volume, mute and the default sound output through Windows' audio service.
use super::platform::ShellApartment;
use throw_launcher::{commands::Volume, live::Item};
use windows::{
    core::{Interface, BSTR, GUID, HRESULT, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Media::Audio::{Endpoints::IAudioEndpointVolume, *},
        System::Com::*,
        UI::Shell::PropertiesSystem::PROPERTYKEY,
    },
};

const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};
// Windows has no public API for changing the default output. This is the
// interface its own Sound panel uses; it has been the same since Windows 7.
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const POLICY_CONFIG_INTERFACE: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
/// Three IUnknown methods and ten others come before it.
const SET_DEFAULT_ENDPOINT: usize = 13;

fn failed(error: windows::core::Error) -> String {
    format!("Windows could not change the sound ({}).", error.code())
}

pub unsafe fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
}

/// Copies and frees a string that Windows allocated.
pub unsafe fn take(text: PWSTR) -> String {
    let value = text.to_string().unwrap_or_default();
    CoTaskMemFree(Some(text.0 as *const _));
    value
}

pub unsafe fn items() -> Result<Vec<Item>, String> {
    let _apartment = ShellApartment::initialize()?;
    outputs().map_err(failed)
}

unsafe fn outputs() -> windows::core::Result<Vec<Item>> {
    let devices = enumerator()?;
    let current = match devices.GetDefaultAudioEndpoint(eRender, eConsole) {
        Ok(device) => take(device.GetId()?),
        Err(_) => String::new(), // No output is connected.
    };
    let found = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
    let mut items = Vec::new();
    for i in 0..found.GetCount()? {
        let device = found.Item(i)?;
        let key = take(device.GetId()?);
        let name = device
            .OpenPropertyStore(STGM_READ)?
            .GetValue(&FRIENDLY_NAME)?;
        let active = key == current;
        items.push(Item {
            key,
            name: BSTR::try_from(&name)?.to_string(),
            detail: if active {
                "Sound · In use now".into()
            } else {
                "Sound · Enter to use this output".into()
            },
            active,
            direct: true,
        });
    }
    items.sort_by_key(|item| !item.active);
    Ok(items)
}

pub unsafe fn switch(item: &Item) -> Result<String, String> {
    if item.active {
        return Ok(format!("{} is already in use.", item.name));
    }
    let _apartment = ShellApartment::initialize()?;
    set_default(&item.key).map_err(failed)?;
    Ok(format!("Sound now plays on {}.", item.name))
}

unsafe fn set_default(id: &str) -> windows::core::Result<()> {
    let config: windows::core::IUnknown = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
    let mut raw = std::ptr::null_mut();
    config.query(&POLICY_CONFIG_INTERFACE, &mut raw).ok()?;
    // Owns the reference that query added, so it is always released.
    let config = windows::core::IUnknown::from_raw(raw);
    type SetDefault = unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR, ERole) -> HRESULT;
    let methods = *config.as_raw().cast::<*const SetDefault>();
    let set = *methods.add(SET_DEFAULT_ENDPOINT);
    let id = HSTRING::from(id);
    for role in [eConsole, eMultimedia, eCommunications] {
        set(config.as_raw(), PCWSTR(id.as_ptr()), role).ok()?;
    }
    Ok(())
}

/// Changes the volume of the output in use and describes the result.
pub unsafe fn volume(change: Volume) -> Result<String, String> {
    let _apartment = ShellApartment::initialize()?;
    set_volume(change).map_err(|error| {
        if enumerator().is_ok_and(|d| d.GetDefaultAudioEndpoint(eRender, eConsole).is_err()) {
            "No sound output is connected.".into()
        } else {
            failed(error)
        }
    })
}

unsafe fn set_volume(change: Volume) -> windows::core::Result<String> {
    let output: IAudioEndpointVolume = enumerator()?
        .GetDefaultAudioEndpoint(eRender, eMultimedia)?
        .Activate(CLSCTX_ALL, None)?;
    let current = (output.GetMasterVolumeLevelScalar()? * 100.0).round() as i32;
    let level = match change {
        Volume::Mute => {
            let muted = !output.GetMute()?.as_bool();
            output.SetMute(muted, std::ptr::null())?;
            return Ok(if muted {
                "Sound is muted.".into()
            } else {
                format!("Sound is on. Volume {current}%.")
            });
        }
        Volume::Set(level) => i32::from(level),
        Volume::Up => current + 10,
        Volume::Down => current - 10,
    }
    .clamp(0, 100);
    output.SetMasterVolumeLevelScalar(level as f32 / 100.0, std::ptr::null())?;
    if level > 0 {
        output.SetMute(false, std::ptr::null())?;
    }
    Ok(format!("Volume {level}%."))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "changes this PC's sound for a moment, then restores it"]
    fn real_volume_and_output_change_and_return() {
        unsafe {
            let _apartment = ShellApartment::initialize().unwrap();
            let output: IAudioEndpointVolume = enumerator()
                .unwrap()
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .unwrap()
                .Activate(CLSCTX_ALL, None)
                .unwrap();
            let level = output.GetMasterVolumeLevelScalar().unwrap();
            let muted = output.GetMute().unwrap();
            let results = [
                volume(Volume::Set(7)),
                volume(Volume::Up),
                volume(Volume::Down),
                volume(Volume::Mute),
                volume(Volume::Mute),
            ];
            output
                .SetMasterVolumeLevelScalar(level, std::ptr::null())
                .unwrap();
            output.SetMute(muted, std::ptr::null()).unwrap();
            assert_eq!(
                results.map(Result::unwrap),
                [
                    "Volume 7%.",
                    "Volume 17%.",
                    "Volume 7%.",
                    "Sound is muted.",
                    "Sound is on. Volume 7%."
                ]
            );

            let before = items().unwrap();
            println!("{} outputs", before.len());
            assert!(before[0].active && !before[0].name.is_empty());
            if let Some(other) = before.get(1) {
                switch(other).unwrap();
                let changed = items().unwrap();
                set_default(&before[0].key).unwrap();
                assert_eq!(changed[0].key, other.key);
            }
            assert_eq!(items().unwrap()[0].key, before[0].key);
        }
    }
}
