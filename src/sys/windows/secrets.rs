//! Sign-ins and other secrets, in Windows' Credential Manager.

use windows_sys::Win32::Security::Credentials::*;

/// Keep (or with None forget) a secret in Windows' Credential Manager as "Sharecrab/<name>".
pub fn keep(name: &str, token: Option<&str>) -> Result<(), String> {
    let name: Vec<u16> = format!("Sharecrab/{name}").encode_utf16().chain(Some(0)).collect();
    unsafe {
        match token {
            None => {
                CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0);
                Ok(())
            }
            Some(t) => {
                let user: Vec<u16> = "Sharecrab".encode_utf16().chain(Some(0)).collect();
                let mut c: CREDENTIALW = std::mem::zeroed();
                c.Type = CRED_TYPE_GENERIC;
                c.TargetName = name.as_ptr() as _;
                c.UserName = user.as_ptr() as _;
                c.CredentialBlobSize = t.len() as u32;
                c.CredentialBlob = t.as_ptr() as _;
                c.Persist = CRED_PERSIST_LOCAL_MACHINE;
                if CredWriteW(&c, 0) == 0 {
                    return Err("Windows' Credential Manager didn't keep the sign-in".into());
                }
                Ok(())
            }
        }
    }
}

/// Forget every secret Sharecrab kept (when it's uninstalled). How many there were.
pub fn forget_all() -> usize {
    let filter: Vec<u16> = "Sharecrab/*".encode_utf16().chain(Some(0)).collect();
    let mut names: Vec<Vec<u16>> = Vec::new();
    unsafe {
        let mut count = 0u32;
        let mut list: *mut *mut CREDENTIALW = std::ptr::null_mut();
        if CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut list) != 0 && !list.is_null() {
            for i in 0..count as usize {
                let c = &**list.add(i);
                let n = (0..).take_while(|k| *c.TargetName.add(*k) != 0).count();
                let mut name = std::slice::from_raw_parts(c.TargetName, n).to_vec();
                name.push(0);
                names.push(name);
            }
            CredFree(list as _);
        }
        for n in &names {
            CredDeleteW(n.as_ptr(), CRED_TYPE_GENERIC, 0);
        }
    }
    names.len()
}

/// A secret kept with `keep`.
pub fn kept(name: &str) -> Option<String> {
    let name: Vec<u16> = format!("Sharecrab/{name}").encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) == 0 || p.is_null() {
            return None;
        }
        let c = &*p;
        let t = if c.CredentialBlobSize == 0 { String::new() } else { String::from_utf8_lossy(std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)).into_owned() };
        CredFree(p as _);
        Some(t).filter(|t| !t.is_empty())
    }
}

/// Whether a secret is kept.
pub fn has(name: &str) -> bool {
    kept(name).is_some()
}
