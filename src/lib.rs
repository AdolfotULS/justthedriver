#[cfg(not(windows))]
compile_error!("JustTheDriver only works on Windows");

pub mod app;
use windows_sys::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};

pub mod archive;
pub mod bundle;
pub mod catalog;
pub mod choices;
pub mod components;
pub mod console;
pub mod drop;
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
