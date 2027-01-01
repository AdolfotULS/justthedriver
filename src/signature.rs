use std::{
    ffi::OsStr,
    mem::size_of,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::{null, null_mut},
};

use anyhow::{Context, Result, ensure};
use windows_sys::Win32::Foundation::{
    CERT_E_REVOCATION_FAILURE, CRYPT_E_REVOCATION_OFFLINE, TRUST_E_BAD_DIGEST, TRUST_E_NOSIGNATURE,
};
use windows_sys::Win32::Security::{
    Cryptography::{CERT_CONTEXT, CERT_NAME_ATTR_TYPE, CertGetNameStringW},
    WinTrust::*,
};

const ORGANIZATION_OID: &std::ffi::CStr = c"2.5.4.10";
const TRUSTED_ORGANIZATION: &str = "NVIDIA Corporation";

pub fn verify_nvidia(path: &Path) -> Result<()> {
    let file_path = wide(path);
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: file_path.as_ptr(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let (status, organization) = unsafe {
        let status = WinVerifyTrust(null_mut(), &mut action, (&raw mut data).cast());
        let organization = signer_organization(&data);
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(null_mut(), &mut action, (&raw mut data).cast());
        (status, organization)
    };
    ensure!(
        status == 0,
        "Windows rejected the signature of {} (code 0x{:08X}). {}",
        path.display(),
        status as u32,
        advice(status)
    );
    let organization = organization.context("could not read the signer")?;
    ensure!(
        organization == TRUSTED_ORGANIZATION,
        "the file is signed by {organization:?}, not by {TRUSTED_ORGANIZATION}"
    );
    Ok(())
}

fn advice(status: i32) -> &'static str {
    match status {
        TRUST_E_NOSIGNATURE => {
            "The file is not signed or is incomplete. Choose an installer downloaded from NVIDIA"
        }
        CERT_E_REVOCATION_FAILURE | CRYPT_E_REVOCATION_OFFLINE => {
            "Windows could not check the certificate. Connect to the internet and try again"
        }
        TRUST_E_BAD_DIGEST => "The file is damaged. Download the driver and prepare it again",
        _ => {
            "Check the date and time of Windows, connect to the internet and try again. If it \
             still fails, download the driver and prepare it again"
        }
    }
}

pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

unsafe fn signer_organization(data: &WINTRUST_DATA) -> Option<String> {
    unsafe {
        let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
        if provider.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() {
            return None;
        }
        let certificate = WTHelperGetProvCertFromChain(signer, 0);
        if certificate.is_null() {
            return None;
        }
        organization_name((*certificate).pCert)
    }
}

unsafe fn organization_name(certificate: *const CERT_CONTEXT) -> Option<String> {
    unsafe {
        let read = |buffer: *mut u16, length: u32| {
            CertGetNameStringW(
                certificate,
                CERT_NAME_ATTR_TYPE,
                0,
                ORGANIZATION_OID.as_ptr().cast(),
                buffer,
                length,
            )
        };
        let length = read(null::<u16>().cast_mut(), 0);
        let mut buffer = vec![0u16; length as usize];
        read(buffer.as_mut_ptr(), length);
        buffer.pop();
        (!buffer.is_empty()).then(|| String::from_utf16_lossy(&buffer))
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::Foundation::CERT_E_UNTRUSTEDROOT;

    use super::*;

    #[test]
    fn only_a_changed_file_is_called_damaged() {
        assert!(advice(TRUST_E_NOSIGNATURE).contains("not signed"));
        assert!(advice(CRYPT_E_REVOCATION_OFFLINE).contains("internet"));
        assert!(advice(TRUST_E_BAD_DIGEST).contains("damaged"));
        assert!(!advice(CERT_E_UNTRUSTEDROOT).contains("damaged"));
    }

    #[test]
    fn rejects_unsigned_files() {
        assert!(verify_nvidia(&std::env::current_exe().unwrap()).is_err());
    }

    #[test]
    fn rejects_valid_signatures_from_other_publishers() {
        let edge = Path::new(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe");
        if edge.exists() {
            let error = verify_nvidia(edge).unwrap_err().to_string();
            assert!(error.contains("Microsoft Corporation"), "{error}");
        }
    }
}
