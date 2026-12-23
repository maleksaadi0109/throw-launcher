//! Windows Search's disk-backed SystemIndex through native ADO COM.
//! No PowerShell, managed runtime, custom crawler or file-catalog copy.
use super::platform::ShellApartment;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use throw_launcher::files::{self, FileEntry, FILE_CANDIDATES};
use windows::{
    core::{BSTR, GUID, PCWSTR, VARIANT},
    Win32::System::Com::*,
};

struct Dispatch(IDispatch);

impl Dispatch {
    unsafe fn invoke(
        &self,
        name: &str,
        flags: DISPATCH_FLAGS,
        mut args: Vec<VARIANT>,
    ) -> windows::core::Result<VARIANT> {
        let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let mut id = 0;
        self.0
            .GetIDsOfNames(&GUID::zeroed(), &PCWSTR(name.as_ptr()), 1, 0, &mut id)?;
        // Automation arguments are passed in reverse order.
        args.reverse();
        let mut put_id = -3; // DISPID_PROPERTYPUT
        let params = DISPPARAMS {
            rgvarg: args.as_mut_ptr(),
            rgdispidNamedArgs: if flags == DISPATCH_PROPERTYPUT {
                &mut put_id
            } else {
                std::ptr::null_mut()
            },
            cArgs: args.len() as u32,
            cNamedArgs: u32::from(flags == DISPATCH_PROPERTYPUT),
        };
        let mut result = VARIANT::default();
        self.0.Invoke(
            id,
            &GUID::zeroed(),
            0,
            flags,
            &params,
            Some(&mut result),
            None,
            None,
        )?;
        Ok(result)
    }

    unsafe fn get(&self, name: &str) -> windows::core::Result<VARIANT> {
        self.invoke(name, DISPATCH_PROPERTYGET, vec![])
    }

    fn from_variant(value: &VARIANT) -> windows::core::Result<Self> {
        Ok(Self(IDispatch::try_from(value)?))
    }
}

pub fn search(terms: &str) -> Result<Vec<FileEntry>, String> {
    let prefix = files::sql(terms, true)?;
    let anywhere = files::sql(terms, false)?;
    unsafe {
        connected(|connection| {
            let mut entries = query(connection, &prefix)?;
            if entries.len() < FILE_CANDIDATES {
                for entry in query(connection, &anywhere)? {
                    if entries.len() < FILE_CANDIDATES
                        && !entries.iter().any(|e| e.path == entry.path)
                    {
                        entries.push(entry);
                    }
                }
            }
            files::sort_by_relevance(&mut entries, terms);
            Ok(entries)
        })
    }
    .map_err(|error| {
        format!("Files unavailable ({error}). Enable Windows Search; check Indexing Options. Apps still work.")
    })
}

/// Names on fixed drives that have nothing in the Windows index. Runs only for
/// `file:` on the single file worker, and stops when the query changes.
pub fn search_drives(terms: &str, cancel: &AtomicBool) -> Vec<FileEntry> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let roots = unsafe { unindexed_drives() }.unwrap_or_default();
    files::walk(roots, terms, || {
        cancel.load(Ordering::Relaxed) || Instant::now() >= deadline
    })
}

unsafe fn unindexed_drives() -> Result<Vec<PathBuf>, String> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    let mask = GetLogicalDrives();
    let drives: Vec<char> = ('A'..='Z')
        .enumerate()
        .filter(|(bit, letter)| {
            mask & (1 << bit) != 0
                && GetDriveTypeW(super::platform::wide(format!("{letter}:\\")).as_ptr()) == 3
        })
        .map(|(_, letter)| letter)
        .collect();
    connected(|connection| {
        let mut roots = Vec::new();
        for letter in drives {
            let sql = format!(
                "SELECT TOP 1 System.ItemPathDisplay FROM SystemIndex WHERE SCOPE = 'file:{letter}:/'"
            );
            if query(connection, &sql)?.is_empty() {
                roots.push(format!("{letter}:\\").into());
            }
        }
        Ok(roots)
    })
}

unsafe fn connected<T>(
    run: impl FnOnce(&Dispatch) -> windows::core::Result<T>,
) -> Result<T, String> {
    // COM objects must be destroyed before uninitializing this worker apartment.
    let _apartment = ShellApartment::initialize()?;
    let open = || -> windows::core::Result<T> {
        let clsid = CLSIDFromProgID(windows::core::w!("ADODB.Connection"))?;
        let connection = Dispatch(CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER)?);
        connection.invoke(
            "ConnectionTimeout",
            DISPATCH_PROPERTYPUT,
            vec![VARIANT::from(2i32)],
        )?;
        connection.invoke(
            "CommandTimeout",
            DISPATCH_PROPERTYPUT,
            vec![VARIANT::from(2i32)],
        )?;
        connection.invoke(
            "Open",
            DISPATCH_METHOD,
            vec![VARIANT::from(
                "Provider=Search.CollatorDSO;Extended Properties='Application=Windows';",
            )],
        )?;
        let result = run(&connection)?;
        connection.invoke("Close", DISPATCH_METHOD, vec![])?;
        Ok(result)
    };
    open().map_err(|error| format!("{:#x}", error.code().0))
}

unsafe fn query(connection: &Dispatch, sql: &str) -> windows::core::Result<Vec<FileEntry>> {
    let recordset = Dispatch::from_variant(&connection.invoke(
        "Execute",
        DISPATCH_METHOD,
        vec![VARIANT::from(sql)],
    )?)?;
    let fields = Dispatch::from_variant(&recordset.get("Fields")?)?;
    let field = Dispatch::from_variant(&fields.invoke(
        "Item",
        DISPATCH_PROPERTYGET,
        vec![VARIANT::from(0i32)],
    )?)?;
    let mut entries = Vec::with_capacity(FILE_CANDIDATES);
    for _ in 0..FILE_CANDIDATES {
        if bool::try_from(&recordset.get("EOF")?)? {
            break;
        }
        let path = BSTR::try_from(&field.get("Value")?)?.to_string();
        let entry = FileEntry { path: path.into() };
        if entry.valid() && !entries.iter().any(|e: &FileEntry| e.path == entry.path) {
            entries.push(entry);
        }
        recordset.invoke("MoveNext", DISPATCH_METHOD, vec![])?;
    }
    recordset.invoke("Close", DISPATCH_METHOD, vec![])?;
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automation_objects_roundtrip_as_dispatch_variants() {
        unsafe {
            let _apartment = ShellApartment::initialize().unwrap();
            let clsid = CLSIDFromProgID(windows::core::w!("ADODB.Connection")).unwrap();
            let connection: IDispatch =
                CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER).unwrap();
            let value = VARIANT::from(connection);
            assert!(Dispatch::from_variant(&value).is_ok());
            assert!(Dispatch::from_variant(&VARIANT::from("not an object")).is_err());
        }
    }
}
