use windows::core::{Result, HSTRING, PWSTR};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Security::Credentials::*;

fn target(key: &str) -> Result<HSTRING> {
    if key.is_empty() || key.len() > 128 || key.contains('\0') {
        return Err(E_INVALIDARG.into());
    }
    Ok(HSTRING::from(format!("Vela/{key}")))
}

pub fn write_credential(key: &str, secret: &[u8]) -> Result<()> {
    let name = target(key)?;
    if secret.is_empty() || secret.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(E_INVALIDARG.into());
    }
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_ptr().cast_mut()),
        CredentialBlob: secret.as_ptr().cast_mut(),
        CredentialBlobSize: secret.len() as u32,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    unsafe { CredWriteW(&credential, 0) }
}

pub fn read_credential(key: &str) -> Result<Vec<u8>> {
    let mut record = std::ptr::null_mut();
    unsafe {
        CredReadW(&target(key)?, CRED_TYPE_GENERIC, None, &mut record)?;
        let size = (*record).CredentialBlobSize as usize;
        let mut bytes = vec![0; size];
        if size != 0 {
            std::ptr::copy_nonoverlapping((*record).CredentialBlob, bytes.as_mut_ptr(), size);
        }
        CredFree(record.cast());
        Ok(bytes)
    }
}

pub fn delete_credential(key: &str) -> Result<()> {
    unsafe { CredDeleteW(&target(key)?, CRED_TYPE_GENERIC, None) }
}

#[test]
fn rejects_invalid_credentials() {
    assert!(write_credential("", b"test").is_err());
    assert!(write_credential("name\0suffix", b"test").is_err());
    assert!(write_credential("key", &[]).is_err());
    assert!(write_credential("key", &[1; 4096]).is_err());
}
