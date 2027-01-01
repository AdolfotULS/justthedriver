//! Folders of Windows, asked to Windows. Any program of the user can change the environment
//! variables that this one receives, and it runs as administrator.

use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr::null_mut};

use anyhow::{Result, ensure};
use windows_sys::{
    Win32::{
        System::{
            Com::CoTaskMemFree,
            SystemInformation::{GetSystemDirectoryW, GetSystemWindowsDirectoryW},
        },
        UI::Shell::{FOLDERID_ProgramData, FOLDERID_ProgramFiles, SHGetKnownFolderPath},
    },
    core::GUID,
};

const MAX_PATH: usize = 260;

pub fn windows() -> Result<PathBuf> {
    directory(GetSystemWindowsDirectoryW)
}

pub fn system() -> Result<PathBuf> {
    directory(GetSystemDirectoryW)
}

pub fn program_files() -> Result<PathBuf> {
    known(&FOLDERID_ProgramFiles)
}

pub fn program_data() -> Result<PathBuf> {
    known(&FOLDERID_ProgramData)
}

fn directory(read: unsafe extern "system" fn(*mut u16, u32) -> u32) -> Result<PathBuf> {
    let mut buffer = [0; MAX_PATH];
    let length = unsafe { read(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    ensure!(
        length > 0 && length < buffer.len(),
        "could not find the Windows folder"
    );
    Ok(OsString::from_wide(&buffer[..length]).into())
}

fn known(folder: &GUID) -> Result<PathBuf> {
    unsafe {
        let mut text = null_mut();
        let code = SHGetKnownFolderPath(folder, 0, null_mut(), &mut text);
        let path = (code == 0).then(|| {
            let length = (0..).take_while(|&index| *text.add(index) != 0).count();
            OsString::from_wide(std::slice::from_raw_parts(text, length)).into()
        });
        CoTaskMemFree(text.cast());
        path.ok_or_else(|| anyhow::anyhow!("could not find a Windows folder (code {code:#X})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    const PLANTED: &str = "JUSTTHEDRIVER_PLANTED";

    /// Runs itself again with a changed environment.
    #[test]
    fn the_environment_cannot_move_the_folders() {
        if let Some(planted) = std::env::var_os(PLANTED) {
            for folder in [windows(), system(), program_files(), program_data()] {
                let folder = folder.unwrap();
                assert!(folder.is_dir() && !folder.starts_with(&planted));
            }
            return;
        }
        let planted = tempfile::tempdir().unwrap();
        let mut again = Command::new(std::env::current_exe().unwrap());
        again.args([
            "--exact",
            "folders::tests::the_environment_cannot_move_the_folders",
        ]);
        for name in [
            PLANTED,
            "SystemRoot",
            "windir",
            "ProgramFiles",
            "ProgramW6432",
            "ProgramData",
        ] {
            again.env(name, planted.path());
        }
        let output = again.output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("1 passed"), "{text}");
    }
}
