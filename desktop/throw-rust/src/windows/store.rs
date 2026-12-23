//! Packaged (Microsoft Store) apps from the Shell's own Apps folder. They have no
//! shortcut files, so the Start menu/Desktop scan cannot see them.
use super::platform::ShellApartment;
use throw_launcher::index::{Entry, STORE_LIMIT};
use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};

/// One pass on the background index worker; keeps only names and app IDs.
pub fn apps() -> Result<Vec<Entry>, String> {
    unsafe {
        // Declared first so every COM object is released before the apartment.
        let _apartment = ShellApartment::initialize()?;
        enumerate().map_err(|error| format!("Cannot list Windows apps ({error})."))
    }
}

unsafe fn enumerate() -> windows::core::Result<Vec<Entry>> {
    let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
    let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
    let mut entries = Vec::new();
    while entries.len() < STORE_LIMIT {
        let mut next = [None];
        let mut fetched = 0;
        items.Next(&mut next, Some(&mut fetched))?;
        let Some(item) = next[0].take().filter(|_| fetched == 1) else {
            break;
        };
        // Desktop programs are listed here too, without a package ID. Those are
        // already found through their shortcuts, so Entry::store skips them.
        let Some(id) = text(&item, SIGDN_PARENTRELATIVEPARSING) else {
            continue;
        };
        if let Some(entry) =
            text(&item, SIGDN_NORMALDISPLAY).and_then(|name| Entry::store(name, &id))
        {
            entries.push(entry);
        }
    }
    Ok(entries)
}

unsafe fn text(item: &IShellItem, kind: SIGDN) -> Option<String> {
    let value = item.GetDisplayName(kind).ok()?;
    let text = value.to_string().ok();
    CoTaskMemFree(Some(value.0.cast()));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn listed_apps_are_valid_packages() {
        let apps = apps().unwrap();
        assert!(apps.iter().all(|a| a.valid() && a.store_id().is_some()));
    }
}
