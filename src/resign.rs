use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    mem::size_of,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    thread,
};

use anyhow::{Context, Result, bail, ensure};
use windows_sys::{
    Win32::{
        Devices::DeviceAndDriverInstallation::SetupDecompressOrCopyFileW,
        Foundation::INVALID_HANDLE_VALUE,
        Security::{
            Cryptography::{
                CRYPT_ALGORITHM_IDENTIFIER, CRYPT_ATTRIBUTE_TYPE_VALUE, CRYPT_INTEGER_BLOB,
                Catalog::*, CryptEncodeObject, Sip::*,
            },
            WinTrust::*,
        },
    },
    core::{GUID, PCSTR, PCWSTR, w},
};

use crate::{
    powershell,
    registry::{Root, Value},
    signature::wide,
    tweaks::PROGRAM_KEY,
};

const ENCODING: u32 = 0x10001;
const HASH_BYTES: usize = 32;
const SHORT_HASH_BYTES: usize = 20;
const SHA256_OID: &std::ffi::CStr = c"2.16.840.1.101.3.4.2.1";
const SHA1_OID: &std::ffi::CStr = c"1.3.14.3.2.26";
const FLAT_FILE: GUID = GUID::from_u128(0xde351a42_8e59_11d0_8c47_00c04fc295ee);
const EXECUTABLE: GUID = GUID::from_u128(0xc689aab8_8e78_11d0_8c47_00c04fc295ee);
const HASHING_THREADS: usize = 8;
const COMPRESSED: &[u8] = b"MSCF";
const TRUSTED: &str = "Certificates";

/// The key lives only in the memory of this process, so nobody can sign anything else with it.
const SIGN: &str = r"
$rsa = New-Object Security.Cryptography.RSACng 3072
$name = 'CN=JustTheDriver (local signature)'
$sha = [Security.Cryptography.HashAlgorithmName]::SHA256
$padding = [Security.Cryptography.RSASignaturePadding]::Pkcs1
$request = New-Object Security.Cryptography.X509Certificates.CertificateRequest $name, $rsa, $sha, $padding
$uses = New-Object Security.Cryptography.OidCollection
[void]$uses.Add((New-Object Security.Cryptography.Oid '1.3.6.1.5.5.7.3.3'))
$request.CertificateExtensions.Add((New-Object Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension $uses, $true))
$request.CertificateExtensions.Add((New-Object Security.Cryptography.X509Certificates.X509BasicConstraintsExtension $false, $false, 0, $true))
$now = [DateTimeOffset]::Now
$certificate = $request.CreateSelfSigned($now.AddDays(-1), $now.AddYears(10))
$result = Set-AuthenticodeSignature -LiteralPath $env:JUSTTHEDRIVER_CATALOG -Certificate $certificate -HashAlgorithm SHA256
$rsa.Dispose()
if (-not $result.SignerCertificate) { throw $result.StatusMessage }
[Convert]::ToBase64String($certificate.RawData)
";

const TRUST: &str = r"
$data = [Convert]::FromBase64String($env:JUSTTHEDRIVER_CERTIFICATE)
$signer = New-Object Security.Cryptography.X509Certificates.X509Certificate2 (,$data)
$found = (Get-AuthenticodeSignature -LiteralPath $env:JUSTTHEDRIVER_CATALOG).SignerCertificate
if (-not $found -or $found.Thumbprint -ne $signer.Thumbprint) { throw 'another program changed the signature' }
if ($env:JUSTTHEDRIVER_DRY_RUN) { exit 0 }
foreach ($name in 'Root', 'TrustedPublisher') {
    $store = New-Object Security.Cryptography.X509Certificates.X509Store $name, 'LocalMachine'
    $store.Open('ReadWrite'); $store.Add($signer); $store.Close()
}
$check = Get-AuthenticodeSignature -LiteralPath $env:JUSTTHEDRIVER_CATALOG
if ($check.Status -ne 'Valid') { throw $check.StatusMessage }
";

const DISTRUST: &str = r"
foreach ($name in 'Root', 'TrustedPublisher') {
    $store = New-Object Security.Cryptography.X509Certificates.X509Store $name, 'LocalMachine'
    $store.Open('ReadWrite')
    foreach ($found in @($store.Certificates | Where-Object { $_.Subject -eq 'CN=JustTheDriver (local signature)' })) { $store.Remove($found) }
    $store.Close()
}
";

/// A catalog signed on this computer, and the certificate that did it. Only this one may be trusted:
/// another program could replace the file.
pub struct Signed {
    pub catalog: PathBuf,
    certificate: String,
}

struct Member {
    name: String,
    hash: [u8; HASH_BYTES],
    short_hash: [u8; SHORT_HASH_BYTES],
    subject: GUID,
}

/// Replaces the catalog of a modified driver with one signed on this computer.
///
/// `keep_original` leaves out the programs that carry their own signature, so Windows and the
/// anti-cheats see the one from NVIDIA.
pub fn rebuild(driver: &Path, catalog: &Path, keep_original: bool) -> Result<Signed> {
    let mut files = Vec::new();
    collect_files(driver, &mut files)?;
    files.retain(|path| {
        path.extension()
            .is_none_or(|kind| !kind.eq_ignore_ascii_case("cat"))
    });
    let expanded = tempfile::tempdir()?;
    for (number, path) in files.iter_mut().enumerate() {
        if is_compressed(path)? {
            let folder = expanded.path().join(number.to_string());
            fs::create_dir(&folder)?;
            *path = expand(path, &folder.join(path.file_name().unwrap_or_default()))?;
        }
    }
    if keep_original {
        files.retain(|path| !has_own_signature(path));
    }
    let members = hash_files(&files)?;
    write_catalog(catalog, &members)?;
    let certificate = powershell::run(SIGN, &[("JUSTTHEDRIVER_CATALOG", catalog.as_os_str())])
        .context("could not sign the modified driver")?;
    Ok(Signed {
        catalog: catalog.to_owned(),
        certificate,
    })
}

pub fn trust(root: &Root, signed: &Signed) -> Result<()> {
    // Recorded first so the certificate can be removed even if a later step fails.
    root.write(PROGRAM_KEY, TRUSTED, &Value::dword(1))?;
    add_certificate(signed, false)
}

fn add_certificate(signed: &Signed, dry_run: bool) -> Result<()> {
    let mut values = vec![
        ("JUSTTHEDRIVER_CATALOG", signed.catalog.as_os_str()),
        ("JUSTTHEDRIVER_CERTIFICATE", OsStr::new(&signed.certificate)),
    ];
    if dry_run {
        values.push(("JUSTTHEDRIVER_DRY_RUN", OsStr::new("1")));
    }
    powershell::run(TRUST, &values)
        .context("Windows did not accept the signature of the modified driver")?;
    Ok(())
}

pub fn has_trusted(root: &Root) -> bool {
    root.read(PROGRAM_KEY, TRUSTED)
        .is_ok_and(|value| value.is_some())
}

pub fn distrust(root: &Root) -> Result<()> {
    powershell::run(DISTRUST, &[]).context("could not remove the certificates")?;
    Ok(root.forget(PROGRAM_KEY, TRUSTED)?)
}

fn collect_files(folder: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            collect_files(&entry.path(), files)?;
        } else {
            files.push(entry.path());
        }
    }
    Ok(())
}

fn is_compressed(path: &Path) -> Result<bool> {
    let mut start = Vec::new();
    File::open(path)?
        .take(COMPRESSED.len() as u64)
        .read_to_end(&mut start)?;
    Ok(start == COMPRESSED)
}

/// Windows expands the compressed files of a driver before it checks them against the catalog.
fn expand(path: &Path, target: &Path) -> Result<PathBuf> {
    let (from, to) = (wide(path), wide(target));
    let error = unsafe { SetupDecompressOrCopyFileW(from.as_ptr(), to.as_ptr(), null()) };
    ensure!(
        error == 0,
        "could not expand {}: {}",
        path.display(),
        std::io::Error::from_raw_os_error(error as i32)
    );
    Ok(target.to_owned())
}

/// Looks for the certificate table in the header of a Windows program.
fn has_own_signature(path: &Path) -> bool {
    let read = || {
        let mut header = Vec::new();
        File::open(path)
            .ok()?
            .take(4096)
            .read_to_end(&mut header)
            .ok()?;
        let number = |offset: usize| -> Option<u32> {
            Some(u32::from_le_bytes(
                header.get(offset..offset + 4)?.try_into().ok()?,
            ))
        };
        if !header.starts_with(b"MZ") {
            return None;
        }
        let start = number(0x3c)? as usize;
        let table = match number(start + 24)? & 0xffff {
            0x20b => start + 168,
            0x10b => start + 152,
            _ => return None,
        };
        Some(number(table + 4)? > 0)
    };
    read().unwrap_or(false)
}

fn hash_files(files: &[PathBuf]) -> Result<Vec<Member>> {
    thread::scope(|scope| {
        let workers: Vec<_> = (0..HASHING_THREADS)
            .map(|worker| {
                scope.spawn(move || {
                    files
                        .iter()
                        .skip(worker)
                        .step_by(HASHING_THREADS)
                        .map(|path| hash_file(path))
                        .collect::<Result<Vec<_>>>()
                })
            })
            .collect();
        let mut members = Vec::new();
        for worker in workers {
            match worker.join() {
                Ok(hashed) => members.extend(hashed?),
                Err(_) => bail!("a hashing thread failed"),
            }
        }
        Ok(members)
    })
}

fn hash_file(path: &Path) -> Result<Member> {
    let file = File::open(path)?;
    let mut subject = FLAT_FILE;
    unsafe {
        let path = wide(path);
        if CryptSIPRetrieveSubjectGuidForCatalogFile(
            path.as_ptr(),
            file.as_raw_handle(),
            &mut subject,
        ) == 0
        {
            subject = FLAT_FILE;
        }
    }
    Ok(Member {
        name: path
            .file_name()
            .and_then(OsStr::to_str)
            .context("invalid file name")?
            .to_lowercase(),
        hash: catalog_hash(&file, w!("SHA256")).with_context(|| could_not_hash(path))?,
        short_hash: catalog_hash(&file, w!("SHA1")).with_context(|| could_not_hash(path))?,
        subject,
    })
}

fn could_not_hash(path: &Path) -> String {
    format!("could not hash {}", path.display())
}

fn catalog_hash<const BYTES: usize>(file: &File, algorithm: PCWSTR) -> Result<[u8; BYTES]> {
    let mut hash = [0; BYTES];
    let mut size = BYTES as u32;
    let hashed = unsafe {
        let mut admin = 0;
        ensure!(
            CryptCATAdminAcquireContext2(&mut admin, null(), algorithm, null(), 0) != 0,
            "Windows could not start hashing"
        );
        let hashed = CryptCATAdminCalcHashFromFileHandle2(
            admin,
            file.as_raw_handle(),
            &mut size,
            hash.as_mut_ptr(),
            0,
        );
        CryptCATAdminReleaseContext(admin, 0);
        hashed
    };
    ensure!(
        hashed != 0 && size as usize == BYTES,
        "Windows gave no hash"
    );
    Ok(hash)
}

fn write_catalog(path: &Path, members: &[Member]) -> Result<()> {
    let path = wide(path);
    unsafe {
        let catalog = CryptCATOpen(
            path.as_ptr(),
            CRYPTCAT_OPEN_CREATENEW,
            0,
            CRYPTCAT_VERSION_2,
            ENCODING,
        );
        ensure!(
            !catalog.is_null() && catalog != INVALID_HANDLE_VALUE,
            "could not create the signature catalog"
        );
        let written = fill_catalog(catalog, members);
        let saved = written.is_ok() && CryptCATPersistStore(catalog) != 0;
        CryptCATClose(catalog);
        written?;
        ensure!(saved, "could not save the signature catalog");
    }
    Ok(())
}

unsafe fn fill_catalog(
    catalog: windows_sys::Win32::Foundation::HANDLE,
    members: &[Member],
) -> Result<()> {
    let kind = CRYPTCAT_ATTR_AUTHENTICATED | CRYPTCAT_ATTR_NAMEASCII | CRYPTCAT_ATTR_DATAASCII;
    let mut known = BTreeSet::new();
    unsafe {
        let mut system = wide("_v100_X64");
        ensure!(
            !CryptCATPutCatAttrInfo(
                catalog,
                w!("OS"),
                kind,
                (system.len() * 2) as u32,
                system.as_mut_ptr().cast(),
            )
            .is_null(),
            "could not describe the signature catalog"
        );
        for member in members {
            if !known.insert(member.hash) {
                continue;
            }
            let mut placeholder = wide("<<<Obsolete>>>");
            let mut link = SPC_LINK {
                dwLinkChoice: SPC_FILE_LINK_CHOICE,
                Anonymous: SPC_LINK_0 {
                    pwszFile: placeholder.as_mut_ptr(),
                },
            };
            let is_program = member.subject.data1 == EXECUTABLE.data1;
            let (oid, mut encoded) = if is_program {
                let image = SPC_PE_IMAGE_DATA {
                    pFile: &mut link,
                    ..Default::default()
                };
                (
                    SPC_PE_IMAGE_DATA_OBJID,
                    encode(SPC_PE_IMAGE_DATA_OBJID, &image)?,
                )
            } else {
                (SPC_CAB_DATA_OBJID, encode(SPC_CAB_DATA_OBJID, &link)?)
            };
            // Windows looks for the files of a driver by the shorter hash, and rejects the driver
            // without it.
            let (mut hash, mut short_hash) = (member.hash, member.short_hash);
            for (hash, algorithm) in [
                (hash.as_mut_slice(), SHA256_OID),
                (short_hash.as_mut_slice(), SHA1_OID),
            ] {
                let tag = wide(hexadecimal(hash));
                let mut data = SIP_INDIRECT_DATA {
                    Data: CRYPT_ATTRIBUTE_TYPE_VALUE {
                        pszObjId: oid.cast_mut(),
                        Value: blob(&mut encoded),
                    },
                    DigestAlgorithm: CRYPT_ALGORITHM_IDENTIFIER {
                        pszObjId: algorithm.as_ptr().cast_mut().cast(),
                        ..Default::default()
                    },
                    Digest: blob(hash),
                };
                let mut subject = member.subject;
                let added = CryptCATPutMemberInfo(
                    catalog,
                    null(),
                    tag.as_ptr(),
                    &mut subject,
                    0x200,
                    size_of::<SIP_INDIRECT_DATA>() as u32,
                    (&raw mut data).cast(),
                );
                ensure!(!added.is_null(), "could not sign {}", member.name);
                // The same attributes that Microsoft's own catalog has for each file.
                for (name, text) in [(w!("File"), member.name.as_str()), (w!("OSAttr"), "2:10.0")] {
                    let mut text = wide(text);
                    let put = CryptCATPutAttrInfo(
                        catalog,
                        added,
                        name,
                        kind,
                        (text.len() * 2) as u32,
                        text.as_mut_ptr().cast(),
                    );
                    ensure!(!put.is_null(), "could not describe {}", member.name);
                }
            }
        }
    }
    Ok(())
}

fn hexadecimal(hash: &[u8]) -> String {
    hash.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn blob(data: &mut [u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_mut_ptr(),
    }
}

unsafe fn encode<T>(oid: PCSTR, value: &T) -> Result<Vec<u8>> {
    let value = std::ptr::from_ref(value).cast();
    let mut size = 0;
    unsafe {
        ensure!(
            CryptEncodeObject(ENCODING, oid, value, null_mut(), &mut size) != 0,
            "could not encode the signature catalog"
        );
        let mut buffer = vec![0; size as usize];
        ensure!(
            CryptEncodeObject(ENCODING, oid, value, buffer.as_mut_ptr(), &mut size) != 0,
            "could not encode the signature catalog"
        );
        buffer.truncate(size as usize);
        Ok(buffer)
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;

    const UNTRUSTED_ROOT: i32 = 0x800B0109_u32 as i32;

    /// Checks a file against a catalog. Everything but the trust in its certificate must be right.
    pub fn is_covered(catalog: &Path, file: &Path) -> bool {
        let Ok(mut member) = hash_file(file) else {
            return false;
        };
        let found = [
            is_listed(catalog, file, w!("SHA256"), &mut member.hash),
            is_listed(catalog, file, w!("SHA1"), &mut member.short_hash),
        ];
        assert_eq!(found[0], found[1], "only one of the hashes is right");
        found[0]
    }

    fn is_listed(catalog: &Path, file: &Path, algorithm: PCWSTR, hash: &mut [u8]) -> bool {
        let (catalog, tag, path) = (wide(catalog), wide(hexadecimal(hash)), wide(file));
        let mut admin = 0;
        unsafe { CryptCATAdminAcquireContext2(&mut admin, null(), algorithm, null(), 0) };
        let mut info = WINTRUST_CATALOG_INFO {
            cbStruct: size_of::<WINTRUST_CATALOG_INFO>() as u32,
            pcwszCatalogFilePath: catalog.as_ptr(),
            pcwszMemberTag: tag.as_ptr(),
            pcwszMemberFilePath: path.as_ptr(),
            pbCalculatedFileHash: hash.as_mut_ptr(),
            cbCalculatedFileHash: hash.len() as u32,
            hCatAdmin: admin,
            ..Default::default()
        };
        let mut data = WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_CATALOG,
            Anonymous: WINTRUST_DATA_0 {
                pCatalog: &mut info,
            },
            dwStateAction: WTD_STATEACTION_IGNORE,
            ..Default::default()
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let status = unsafe { WinVerifyTrust(null_mut(), &mut action, (&raw mut data).cast()) };
        status == UNTRUSTED_ROOT
    }

    #[test]
    fn signs_programs_and_plain_files_without_trusting_the_key() {
        let folder = tempfile::tempdir().unwrap();
        let inf = folder.path().join("a.inf");
        let program = folder.path().join("sub").join("b.exe");
        fs::create_dir(folder.path().join("sub")).unwrap();
        fs::write(&inf, "[Version]\r\n").unwrap();
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let catalog = folder.path().join("c.cat");
        rebuild(folder.path(), &catalog, false).unwrap();
        assert!(is_covered(&catalog, &inf) && is_covered(&catalog, &program));

        fs::write(&inf, "[Version]\r\nchanged").unwrap();
        assert!(!is_covered(&catalog, &inf));
    }

    #[test]
    fn signs_the_content_of_compressed_files() {
        let folder = tempfile::tempdir().unwrap();
        let (driver, plain) = (folder.path().join("driver"), folder.path().join("b.dll"));
        fs::create_dir(&driver).unwrap();
        fs::write(&plain, "content ".repeat(100)).unwrap();
        let packed = driver.join("b.dl_");
        let made = std::process::Command::new("makecab")
            .args([&plain, &packed])
            .output()
            .unwrap();
        assert!(made.status.success() && is_compressed(&packed).unwrap());
        let catalog = folder.path().join("c.cat");
        rebuild(&driver, &catalog, false).unwrap();
        assert!(is_covered(&catalog, &plain));
    }

    #[test]
    fn a_replaced_catalog_is_not_trusted() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("a.inf"), "[Version]\r\n").unwrap();
        let sign = |name| rebuild(folder.path(), &folder.path().join(name), false).unwrap();
        let (signed, other) = (sign("a.cat"), sign("b.cat"));
        add_certificate(&signed, true).unwrap();
        fs::copy(&other.catalog, &signed.catalog).unwrap();
        let error = add_certificate(&signed, true).unwrap_err();
        assert!(format!("{error:#}").contains("changed"), "{error:#}");
    }

    #[test]
    fn finds_embedded_signatures() {
        let edge = Path::new(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe");
        assert!(!edge.exists() || has_own_signature(edge));
        assert!(!has_own_signature(&std::env::current_exe().unwrap()));
    }
}
