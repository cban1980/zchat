//! Saved SSH passwords in the Windows Credential Manager (the Unix client
//! uses the Secret Service, see `sshauth`).

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
    CRED_TYPE_GENERIC,
};

use crate::platform::wide;

fn name(target: &str) -> Vec<u16> {
    wide(&format!("zchat-core:{target}"))
}

pub fn available() -> bool {
    true
}

pub fn lookup(target: &str) -> Option<String> {
    let name = name(target);
    let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `name` is NUL-terminated and `cred` a valid out pointer. On
    // success it points to a credential whose blob has the given size, freed
    // once with CredFree.
    unsafe {
        if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) == 0 {
            return None;
        }
        let c = &*cred;
        let pw = if c.CredentialBlob.is_null() {
            None
        } else {
            let b = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            String::from_utf8(b.to_vec()).ok()
        };
        CredFree(cred.cast());
        pw.filter(|p| !p.is_empty())
    }
}

pub fn store(target: &str, password: &str) -> Result<(), String> {
    let mut name = name(target);
    let mut comment = wide("zchat: SSH password for the bouncer");
    let mut user = wide(target);
    let mut blob = password.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: name.as_mut_ptr(),
        Comment: comment.as_mut_ptr(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: user.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: every pointer in `cred` refers to a buffer that outlives the call.
    if unsafe { CredWriteW(&cred, 0) } != 0 {
        Ok(())
    } else {
        // SAFETY: no preconditions.
        let code = unsafe { GetLastError() };
        Err(format!("Credential Manager error {code}"))
    }
}

pub fn clear(target: &str) -> bool {
    let name = name(target);
    // SAFETY: `name` is NUL-terminated.
    unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) != 0 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn round_trip() {
        let t = format!("test@host:{}", std::process::id());
        assert_eq!(super::lookup(&t), None);
        super::store(&t, "pässword").unwrap();
        assert_eq!(super::lookup(&t).as_deref(), Some("pässword"));
        assert!(super::clear(&t));
        assert_eq!(super::lookup(&t), None);
    }
}
