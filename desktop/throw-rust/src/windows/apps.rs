//! Lists apps that have open windows and closes the chosen one. Working apps are
//! asked to close, so they can offer to save; only frozen ones, or ones that
//! stayed open after being asked, are ended.
use super::platform::wide;
use std::{
    ffi::OsString,
    mem::zeroed,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    ptr::null_mut,
    time::{Duration, Instant},
};
use throw_launcher::live::Item;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
    Storage::FileSystem::*,
    System::Threading::*,
    UI::WindowsAndMessaging::*,
};

/// Closing these breaks the desktop, and Windows only starts them again.
const PROTECTED: [&str; 12] = [
    "explorer.exe",
    "dwm.exe",
    "csrss.exe",
    "winlogon.exe",
    "sihost.exe",
    "applicationframehost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchapp.exe",
    "searchhost.exe",
    "textinputhost.exe",
    "lockapp.exe",
];

struct App {
    pid: u32,
    title: String,
    frozen: bool,
    windows: Vec<HWND>,
}

struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

impl Process {
    unsafe fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Self> {
        let handle = OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        (!handle.is_null()).then_some(Self(handle))
    }

    /// Windows reuses process numbers, so the start time is part of the key.
    unsafe fn key(&self, pid: u32) -> Option<String> {
        let mut times: [FILETIME; 4] = zeroed();
        let [created, exited, kernel, user] = &mut times;
        (GetProcessTimes(self.0, created, exited, kernel, user) != 0).then(|| {
            format!(
                "{pid}:{:08x}{:08x}",
                created.dwHighDateTime, created.dwLowDateTime
            )
        })
    }

    unsafe fn path(&self) -> Option<PathBuf> {
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        (QueryFullProcessImageNameW(self.0, 0, path.as_mut_ptr(), &mut length) != 0)
            .then(|| OsString::from_wide(&path[..length as usize]).into())
    }

    unsafe fn ended(&self, milliseconds: u32) -> bool {
        WaitForSingleObject(self.0, milliseconds) == WAIT_OBJECT_0
    }
}

unsafe fn class_is(hwnd: HWND, class: &str) -> bool {
    let mut name = [0u16; 64];
    let length = GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32).max(0);
    String::from_utf16_lossy(&name[..length as usize]) == class
}

unsafe extern "system" fn other_process(hwnd: HWND, data: LPARAM) -> i32 {
    let found = &mut *(data as *mut (u32, u32));
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid != 0 && pid != found.0 {
        found.1 = pid;
        return 0;
    }
    1
}

unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
    let apps = &mut *(data as *mut Vec<App>);
    if IsWindowVisible(hwnd) == 0
        || !GetWindow(hwnd, GW_OWNER).is_null()
        || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
    {
        return 1;
    }
    // Reads the stored caption; it does not wait for a frozen window to answer.
    let mut text = [0u16; 256];
    let length = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32).max(0);
    let title = String::from_utf16_lossy(&text[..length as usize]);
    if title.trim().is_empty() {
        return 1;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if class_is(hwnd, "ApplicationFrameWindow") {
        // Store apps are shown inside a shared Windows process. Suspended ones
        // stay hidden ("cloaked") and have no window of their own in the frame.
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            4,
        );
        let mut found = (pid, 0);
        EnumChildWindows(hwnd, Some(other_process), &mut found as *mut _ as LPARAM);
        if cloaked != 0 || found.1 == 0 {
            return 1;
        }
        pid = found.1;
    }
    if pid == 0 || pid == GetCurrentProcessId() {
        return 1;
    }
    let frozen = IsHungAppWindow(hwnd) != 0;
    match apps.iter_mut().find(|app| app.pid == pid) {
        Some(app) => {
            app.frozen |= frozen;
            app.windows.push(hwnd);
        }
        None => apps.push(App {
            pid,
            title,
            frozen,
            windows: vec![hwnd],
        }),
    }
    1
}

unsafe fn open_apps() -> Vec<App> {
    let mut apps = Vec::new();
    EnumWindows(Some(collect), &mut apps as *mut Vec<App> as LPARAM);
    apps
}

/// The product description stored in the program, such as "Google Chrome".
unsafe fn description(path: &std::path::Path) -> Option<String> {
    let file = wide(path);
    let size = GetFileVersionInfoSizeW(file.as_ptr(), null_mut());
    if size == 0 || size > 1 << 20 {
        return None;
    }
    // Windows expects this block to be aligned.
    let mut data = vec![0u32; (size as usize).div_ceil(4)];
    if GetFileVersionInfoW(file.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
        return None;
    }
    let query = |name: &str| {
        let (mut value, mut length) = (null_mut(), 0u32);
        let found = VerQueryValueW(
            data.as_ptr().cast(),
            wide(name).as_ptr(),
            &mut value,
            &mut length,
        );
        (found != 0 && length > 0 && !value.is_null())
            .then_some((value.cast::<u16>().cast_const(), length as usize))
    };
    let (language, bytes) = query(r"\VarFileInfo\Translation")?;
    if bytes < 4 {
        return None;
    }
    let (text, length) = query(&format!(
        r"\StringFileInfo\{:04x}{:04x}\FileDescription",
        *language,
        *language.add(1)
    ))?;
    let text = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
    let text = text.trim_end_matches('\0').trim();
    (!text.is_empty() && !text.chars().any(char::is_control)).then(|| text.to_string())
}

fn detail(title: &str, windows: usize, frozen: bool) -> String {
    if frozen {
        return format!("Not responding · Enter to force it to close · {title}");
    }
    let more = match windows {
        1 => String::new(),
        count => format!("{count} windows · "),
    };
    format!("App · Enter to close · {more}{title}")
}

pub unsafe fn items() -> Result<Vec<Item>, String> {
    let mut items: Vec<Item> = open_apps()
        .into_iter()
        .filter_map(|app| {
            let process = Process::open(app.pid, 0)?;
            let path = process.path()?;
            let file = path.file_name()?.to_string_lossy().to_lowercase();
            if PROTECTED.contains(&file.as_str()) {
                return None;
            }
            Some(Item {
                key: process.key(app.pid)?,
                name: description(&path)
                    .or_else(|| Some(path.file_stem()?.to_string_lossy().into_owned()))?,
                detail: detail(&app.title, app.windows.len(), app.frozen),
                active: app.frozen,
                direct: true,
            })
        })
        .collect();
    items.sort_by_key(|item| !item.active);
    Ok(items)
}

/// Asks before closing. `item.active` means the app will be ended by force.
pub unsafe fn confirm(hwnd: HWND, item: &Item) -> bool {
    let text = if item.active {
        format!(
            "Force {} to close?\n\nWork that is not saved in it will be lost.",
            item.name
        )
    } else {
        format!(
            "Close {}?\n\nIt can still ask you to save your work.",
            item.name
        )
    };
    MessageBoxW(
        hwnd,
        wide(text).as_ptr(),
        wide("Close app — Throw").as_ptr(),
        MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
    ) == IDYES
}

pub unsafe fn switch(item: &Item) -> Result<String, String> {
    let name = &item.name;
    let closed = || Ok(format!("{name} was closed."));
    let pid: u32 = item
        .key
        .split(':')
        .next()
        .and_then(|pid| pid.parse().ok())
        .ok_or("This app cannot be closed.")?;
    let refused = || format!("Windows does not let Throw close {name}. Use Task Manager.");
    let access = PROCESS_SYNCHRONIZE | if item.active { PROCESS_TERMINATE } else { 0 };
    let Some(process) = Process::open(pid, access) else {
        return if GetLastError() == ERROR_ACCESS_DENIED {
            Err(refused())
        } else {
            closed() // It ended by itself meanwhile.
        };
    };
    if process.key(pid).as_deref() != Some(&item.key) || process.ended(0) {
        return closed();
    }
    if item.active {
        if TerminateProcess(process.0, 1) == 0 {
            return Err(refused());
        }
        return if process.ended(5000) {
            closed()
        } else {
            Err(format!("Windows is still closing {name}."))
        };
    }

    let windows = open_apps()
        .into_iter()
        .find(|app| app.pid == pid)
        .map(|app| app.windows)
        .unwrap_or_default();
    let mut asked = windows.is_empty();
    for window in windows {
        asked |= PostMessageW(window, WM_CLOSE, 0, 0) != 0;
    }
    if !asked {
        return Err(refused());
    }
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end {
        // Some apps keep running near the clock after their windows close.
        if process.ended(250) || open_apps().iter().all(|app| app.pid != pid) {
            return closed();
        }
    }
    Ok(format!(
        "{name} is still open and may be asking to save. Enter again forces it."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_show_the_state_first() {
        assert_eq!(detail("Notes", 1, false), "App · Enter to close · Notes");
        assert!(detail("Notes", 3, false).contains("3 windows"));
        assert!(detail("Notes", 3, true).starts_with("Not responding"));
    }

    #[test]
    fn an_old_key_never_closes_a_process_with_the_same_number() {
        unsafe {
            let pid = GetCurrentProcessId();
            let own = Process::open(pid, 0).unwrap();
            assert!(own.path().is_some() && own.key(pid).is_some());
            // This test would end itself if the start time were ignored.
            let item = Item {
                key: format!("{pid}:0000000000000000"),
                name: "Old app".into(),
                detail: String::new(),
                active: true,
                direct: true,
            };
            assert_eq!(switch(&item).unwrap(), "Old app was closed.");
        }
    }
}
