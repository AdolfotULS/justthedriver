#[cfg(not(windows))]
compile_error!("JustTheDriver only works on Windows");

use std::{fs::File, path::PathBuf, sync::OnceLock};

use anyhow::{Result, ensure};
use windows_sys::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};

pub mod app;
pub mod archive;
pub mod bundle;
pub mod catalog;
pub mod choices;
pub mod components;
pub mod console;
pub mod drop;
pub mod folders;
pub mod gpu;
pub mod inf;
pub mod install;
pub mod machine;
pub mod manifest;
pub mod powershell;
pub mod programs;
pub mod progress;
pub mod registry;
pub mod resign;
pub mod signature;
pub mod slim;
pub mod storage;
pub mod tweaks;
pub mod updates;

/// Call it first. The program runs as administrator, often from the downloads folder, where any
/// other program could leave a library with the name of one of Windows.
pub fn only_system_libraries() {
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// The file of the running program. The first call keeps it from being renamed or replaced until
/// the program ends. Otherwise another program could leave its own file in that place, and this one
/// would copy it to Program Files or inside an installer.
pub fn program() -> Result<PathBuf> {
    static LOCK: OnceLock<Option<File>> = OnceLock::new();
    let path = std::env::current_exe()?;
    let lock = LOCK.get_or_init(|| archive::lock(&path).ok());
    ensure!(
        lock.is_some(),
        "another program is using {}; close it and open JustTheDriver again",
        path.display()
    );
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_replaces_the_running_program() {
        let path = program().unwrap();
        let moved = path.with_extension("moved");
        let renamed = std::fs::rename(&path, &moved);
        if renamed.is_ok() {
            std::fs::rename(&moved, &path).unwrap();
        }
        assert!(renamed.is_err());
    }
}
