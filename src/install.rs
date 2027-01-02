use std::{
    fs, io,
    mem::size_of,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use windows_sys::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, ERROR_CANCELLED, FALSE, GetLastError, HANDLE, TRUE,
            WAIT_OBJECT_0,
        },
        System::{
            Console::SetConsoleCtrlHandler,
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ, RegGetValueW},
            Threading::{CreateMutexW, GetExitCodeProcess, INFINITE, WaitForSingleObject},
        },
        UI::{
            Shell::{
                IsUserAnAdmin, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
                ShellExecuteExW,
            },
            WindowsAndMessaging::{GetSystemMetrics, SM_CLEANBOOT, SW_HIDE, SW_SHOWNORMAL},
        },
    },
    core::BOOL,
};

use crate::{
    choices::Choices,
    folders,
    gpu::{self, Gpu},
    inf,
    manifest::InstallerOptions,
    registry::Root,
    resign,
    signature::{self, wide},
    slim::{self, DriverOptions, Prepared},
    tweaks, updates,
};

pub const BUSY: &str = "another JustTheDriver is installing a driver";
pub const EARLY_VERSION: &str = "This is an early version of JustTheDriver and it can be unstable. \
     The installation can fail, or leave you with a black screen or without the NVIDIA driver. Save \
     your work, close your games, create a restore point and keep the installer of your current \
     driver. It comes without any warranty, and you use it at your own risk.";
/// Whether this copy of the program is the one that blocks Windows Update now.
static IS_BLOCKING: AtomicBool = AtomicBool::new(false);
/// Where Windows keeps the catalog of each installed driver.
const DRIVER_CATALOGS: &str = r"CatRoot\{F750E6C3-38EE-11D1-85E5-00C04FC295EE}";
const ISOLATED: &str = "Windows does not let JustTheDriver write in HKLM\\SOFTWARE, so the NVIDIA \
     installer would fail halfway and could leave you without a driver. This happens when another \
     application opens JustTheDriver and Windows isolates it, as with some from the Microsoft \
     Store. Close it and open it from File Explorer or the Start menu";
const NO_RESTART: &str = "-n";
const RESTART_NEEDED: u32 = 1;
pub const SAFE_MODE: &str = "Windows is in Safe Mode, where the classic Control Panel cannot be \
     installed. Restart Windows normally to add it.";
pub const SAFE_MODE_APP: &str = "NVIDIA skips some parts of its app in Safe Mode. Restart Windows \
     normally to install all of it.";

/// How an installation that left the driver active ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    /// The NVIDIA installer reported an error.
    InstallerFailed,
}

impl Outcome {
    /// For scripts. 1 is any other error and 2 is a wrong command line.
    pub fn exit_code(self) -> u8 {
        match self {
            Self::Completed => 0,
            Self::InstallerFailed => 3,
        }
    }

    pub fn from_exit_code(code: u32) -> Option<Self> {
        [Self::Completed, Self::InstallerFailed]
            .into_iter()
            .find(|outcome| u32::from(outcome.exit_code()) == code)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Installed {
    restart_needed: bool,
    outcome: Outcome,
}

/// Everything after the preparation: runs the programs of the user, changes the driver, installs
/// it and applies the tweaks.
pub fn install(prepared: &Prepared, choices: &Choices, report: &dyn Fn(String)) -> Result<Outcome> {
    choices.check()?;
    ensure!(!(choices.control_panel && is_safe_mode()), SAFE_MODE);
    // The programs of the user may remove the driver that works, so this goes before them.
    signature::verify_nvidia(&prepared.directory.join("setup.exe"))?;
    check_support(prepared, choices, &gpu::detect())?;
    check_isolation()?;
    let _turn = Turn::take().context(BUSY)?;
    prepared.configure(choices.options)?;
    let install = || without_windows_update(report, || install_driver(prepared, choices, report));
    let installed = match &choices.programs {
        Some(programs) => programs.around(report, install)?,
        None => install()?,
    };
    if installed.restart_needed && choices.options.restarts() {
        let shutdown = system_program("shutdown.exe")?;
        let code = run_elevated(&shutdown, "/r /t 60", &prepared.directory, SW_HIDE)?;
        ensure!(code == 0, "could not restart Windows (code {code})");
        report(
            "Save your work: Windows closes every program and restarts in one minute. \
             To stop it, run: shutdown /a"
                .into(),
        );
    }
    Ok(installed.outcome)
}

/// Applications with their own copy of the registry pass it on to the programs that they open, also
/// as administrator. The NVIDIA installer fails there after removing the previous driver.
pub fn check_isolation() -> Result<()> {
    judge_isolation(
        is_administrator(),
        Root::machine().check_writable("SOFTWARE"),
    )
}

fn judge_isolation(administrator: bool, writable: io::Result<()>) -> Result<()> {
    let denied = writable.is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied);
    ensure!(!(administrator && denied), ISOLATED);
    Ok(())
}

/// Whether the package can be installed on a computer with these cards.
fn check_support(prepared: &Prepared, choices: &Choices, gpus: &[Gpu]) -> Result<()> {
    let directory = &prepared.directory;
    if let Some(hardware) = &choices.driver.hardware {
        inf::template(&prepared.models, hardware)?;
    }
    let mut supported = false;
    for gpu in gpus {
        supported |= slim::supports_device(directory, &choices.driver, &gpu.device_id)?;
    }
    ensure!(supported, "this package does not support your NVIDIA card");
    if choices.control_panel {
        control_panel_package(directory)?;
    }
    Ok(())
}

/// Held during an installation, so another copy of the program does not interfere with it.
pub struct Turn(HANDLE);

impl Turn {
    pub fn take() -> Option<Self> {
        // Each test runs in its own thread and must not wait for the others.
        if cfg!(test) {
            let thread = std::thread::current().id();
            return Self::named(&format!(
                "JustTheDriver-test-{}-{thread:?}",
                std::process::id()
            ));
        }
        Self::named(r"Global\JustTheDriver-installation")
    }

    pub fn named(name: &str) -> Option<Self> {
        let name = wide(name);
        let (handle, error) = unsafe { (CreateMutexW(null(), 0, name.as_ptr()), GetLastError()) };
        let turn = (!handle.is_null()).then_some(Self(handle))?;
        (error != ERROR_ALREADY_EXISTS).then_some(turn)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn without_windows_update<T>(
    report: &dyn Fn(String),
    install: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let root = Root::machine();
    let block = if is_administrator() {
        updates::block(&root)
    } else {
        Err(anyhow!("this needs administrator rights"))
    };
    report(match &block {
        Ok(_) => "Windows Update does not install graphics drivers meanwhile.".into(),
        Err(error) => format!("Windows Update is not blocked: {error:#}"),
    });
    IS_BLOCKING.store(block.is_ok(), Ordering::Relaxed);
    let installed = install();
    IS_BLOCKING.store(false, Ordering::Relaxed);
    if let Err(error) = block.map_or(Ok(()), updates::Block::end) {
        report(format!(
            "Windows Update is still blocked: {error:#}. Open JustTheDriver again to retry."
        ));
    }
    installed
}

/// Closing the console ends the program without its last steps, so this does the important one.
pub fn restore_updates_on_close() {
    unsafe extern "system" fn restore(_: u32) -> BOOL {
        if IS_BLOCKING.load(Ordering::Relaxed) {
            let _ = updates::restore(&Root::machine());
        }
        FALSE
    }
    unsafe { SetConsoleCtrlHandler(Some(restore), TRUE) };
}

/// Restores the settings of Windows Update if an installation was cut short.
pub fn recover() -> Result<()> {
    let Some(_turn) = Turn::take() else {
        return Ok(());
    };
    let root = Root::machine();
    ensure!(
        is_administrator() || !updates::is_blocked(&root)?,
        "an installation was cut short and Windows Update still does not install drivers; open \
         JustTheDriver as administrator to restore it"
    );
    updates::restore(&root)?;
    if is_administrator() {
        root.delete_if_empty(tweaks::PROGRAM_KEY)?;
    }
    Ok(())
}

/// What the code of the NVIDIA installer means, or `None` if the driver was not installed.
fn judge(code: u32, active: bool, can_restart: bool) -> Option<Installed> {
    let restart_needed = code == RESTART_NEEDED;
    let outcome = if code == 0 || restart_needed {
        Outcome::Completed
    } else {
        Outcome::InstallerFailed
    };
    (active || (restart_needed && can_restart)).then_some(Installed {
        restart_needed,
        outcome,
    })
}

/// The installer uses small codes of its own and the error codes of Windows, which have a text.
fn describe_code(code: u32) -> String {
    let signed = code as i32;
    if signed < 0 {
        format!(
            "code {code:#X}, {}",
            std::io::Error::from_raw_os_error(signed)
        )
    } else {
        format!("code {code}")
    }
}

fn install_driver(
    prepared: &Prepared,
    choices: &Choices,
    report: &dyn Fn(String),
) -> Result<Installed> {
    let driver = &choices.driver;
    if driver.modifies() {
        report("Modifying and signing the driver…".into());
    }
    let installed = prepared.modify_driver(driver).and_then(|signed| {
        if let Some(signed) = signed {
            resign::trust(&Root::machine(), &signed)?;
        }
        run_installer(prepared, choices, report)
    });
    // Leaves the folder as NVIDIA made it, ready to be installed again with other options.
    let restored = prepared.modify_driver(&DriverOptions::default());
    let mut installed = installed?;
    let mut problems = Vec::new();
    if let Err(error) = restored {
        problems.push(format!("its folder could not be restored: {error:#}"));
    }
    if choices.changes_system() {
        match tweaks::apply(&Root::machine(), &choices.tweaks, &choices.interrupts) {
            Ok(changed) => {
                installed.restart_needed |= changed;
                report("Tweaks applied. Restart the computer to activate them.".into());
            }
            Err(error) => problems.push(format!("a tweak failed: {error:#}")),
        }
    }
    if choices.control_panel
        && let Err(error) = install_panel(&prepared.directory, report)
    {
        problems.push(format!("the Control Panel is missing: {error:#}"));
    }
    ensure!(
        problems.is_empty(),
        "the driver is installed, but {}. Restart the computer yourself. If you chose a program \
         to run at the end, it was not run",
        problems.join("; ")
    );
    Ok(installed)
}

/// Whether NVIDIA would skip a part of this package now.
pub fn skips_the_app(directory: &Path, safe_mode: bool) -> bool {
    safe_mode && directory.join("NvApp/NvApp.nvi").is_file()
}

pub fn is_safe_mode() -> bool {
    unsafe { GetSystemMetrics(SM_CLEANBOOT) != 0 }
}

fn system_program(name: &str) -> Result<PathBuf> {
    Ok(folders::system()?.join(name))
}

pub fn is_administrator() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

/// Whether a clean installation removed the driver and stopped before installing the new one.
fn lost_driver(options: InstallerOptions, code: u32, had_driver: bool, gpus: &[Gpu]) -> bool {
    options.clean && code != RESTART_NEEDED && had_driver && !has_driver(gpus)
}

fn has_driver(gpus: &[Gpu]) -> bool {
    gpus.iter().any(|gpu| gpu.driver_version.is_some())
}

/// Whether a card uses the modified driver. The version does not tell it from the original, which
/// stays in use when Windows rejects the other one.
fn uses_modified(prepared: &Prepared) -> Result<bool> {
    let (information, catalogs) = (
        folders::windows()?.join("INF"),
        folders::system()?.join(DRIVER_CATALOGS),
    );
    for name in gpu::driver_infs() {
        let name = Path::new(&name);
        for path in [
            information.join(name),
            catalogs.join(name.with_extension("cat")),
        ] {
            if let Ok(installed) = fs::read(path)
                && prepared.has_modified(&installed)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn run_installer(
    prepared: &Prepared,
    choices: &Choices,
    report: &dyn Fn(String),
) -> Result<Installed> {
    let directory = std::path::absolute(&prepared.directory)?;
    let setup = directory.join("setup.exe");
    signature::verify_nvidia(&setup)?;
    let expected = package_version(&directory)?;
    let modified = choices.driver.modifies();
    let kind = if modified {
        "the modified driver"
    } else {
        "driver"
    };

    report(format!("Opening the NVIDIA installer {expected}…"));
    // There are steps left, so only this program may restart Windows.
    let had_driver = has_driver(&gpu::detect());
    let open = || run_elevated(&setup, NO_RESTART, &directory, SW_SHOWNORMAL);
    let mut code = open()?;
    if lost_driver(choices.options, code, had_driver, &gpu::detect()) {
        report(format!(
            "The NVIDIA installer removed the previous driver and stopped ({}). Opening it again \
             to install the new one…",
            describe_code(code)
        ));
        prepared.configure(InstallerOptions {
            clean: false,
            ..choices.options
        })?;
        let second = open();
        prepared.configure(choices.options)?;
        code = second?;
    }
    let gpus = gpu::detect();
    let active = gpus
        .iter()
        .any(|gpu| gpu.driver_version.as_ref() == Some(&expected))
        && (!modified || uses_modified(prepared)?);
    let advice = if had_driver && !has_driver(&gpus) {
        ". The card has no driver now: install an original one, without the clean option"
    } else {
        ""
    };
    let installed = judge(code, active, choices.options.restarts()).with_context(|| {
        format!(
            "{kind} {expected} is not active ({}): the installation was cancelled or \
                 failed, or a restart is needed. The remaining steps were not done. If a restart \
                 activates it, install it again to finish them{advice}",
            describe_code(code)
        )
    })?;
    if code == 0 {
        report(format!("Driver {expected} installed"));
    } else if !active {
        report(format!("Driver {expected} needs a restart to be active"));
    } else {
        report(format!(
            "Driver {expected} is active, but the NVIDIA installer ended with {}: \
             a restart may be needed, a step failed, or it was cancelled",
            describe_code(code)
        ));
    }
    Ok(installed)
}

fn install_panel(directory: &Path, report: &dyn Fn(String)) -> Result<()> {
    let directory = std::path::absolute(directory)?;
    let (package, license) = control_panel_package(&directory)?;
    report("Installing the NVIDIA Control Panel…".into());
    let dism = system_program("Dism.exe")?;
    let arguments = format!(
        "/Online /Add-ProvisionedAppxPackage /PackagePath:\"{}\" /LicensePath:\"{}\" /Region:all",
        package.display(),
        license.display()
    );
    let code = run_elevated(&dism, &arguments, &directory, SW_HIDE)?;
    ensure!(code == 0, "DISM returned code {code}");
    report("Panel ready: it appears the next time you sign in to Windows".into());
    Ok(())
}

pub const PENDING_RESTART: &str = "Windows has NVIDIA changes waiting for a restart. \
     Restart before installing, or the installer may close without warning.";

pub fn restart_pending() -> bool {
    pending_renames().is_some_and(|files| mentions_nvidia(&files))
}

fn mentions_nvidia(files: &str) -> bool {
    let files = files.to_ascii_lowercase();
    files.contains("nvidia") || files.contains(r"\nv_disp")
}

fn pending_renames() -> Option<String> {
    let key = wide(r"SYSTEM\CurrentControlSet\Control\Session Manager");
    let value = wide("PendingFileRenameOperations");
    let read = |buffer: *mut u16, bytes: &mut u32| unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_MULTI_SZ,
            null_mut(),
            buffer.cast(),
            bytes,
        ) == 0
    };
    let mut bytes = 0;
    if !read(null_mut(), &mut bytes) {
        return None;
    }
    let mut buffer = vec![0u16; bytes as usize / 2];
    read(buffer.as_mut_ptr(), &mut bytes).then(|| String::from_utf16_lossy(&buffer))
}

pub fn package_version(directory: &Path) -> Result<String> {
    // The .inf names depend on the package (nv_dispi in Game Ready), but all share one version.
    fs::read_dir(directory.join("Display.Driver"))
        .context("the folder does not contain the driver")?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|kind| kind == "inf"))
        .find_map(|path| parse_version(&String::from_utf8_lossy(&fs::read(path).ok()?)))
        .context("could not read the driver version of the package")
}

fn parse_version(inf: &str) -> Option<String> {
    inf.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if !key.trim().eq_ignore_ascii_case("DriverVer") {
            return None;
        }
        gpu::nvidia_version(value.split_once(',')?.1.trim())
    })
}

fn control_panel_package(directory: &Path) -> Result<(PathBuf, PathBuf)> {
    let missing = "this driver does not include the NVIDIA Control Panel";
    let package = fs::read_dir(directory.join("Display.Driver/NVCPL"))
        .context(missing)?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| path.extension().is_some_and(|kind| kind == "appx"))
        .context(missing)?;
    let name = package.file_stem().context(missing)?.to_string_lossy();
    let license = package.with_file_name(format!("{name}_License1.xml"));
    ensure!(license.is_file(), missing);
    Ok((package, license))
}

pub fn run_elevated(program: &Path, arguments: &str, directory: &Path, show: i32) -> Result<u32> {
    let verb = wide("runas");
    let file = wide(program);
    let parameters = wide(arguments);
    let working = wide(directory);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: if arguments.is_empty() {
            null()
        } else {
            parameters.as_ptr()
        },
        lpDirectory: working.as_ptr(),
        nShow: show,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
                bail!("you declined the administrator request. Try again and accept it");
            }
            return Err(error).with_context(|| format!("could not open {}", program.display()));
        }
        ensure!(
            !info.hProcess.is_null(),
            "Windows did not allow tracking the process"
        );
        let mut code = 0;
        let finished = WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &mut code) != 0;
        CloseHandle(info.hProcess);
        ensure!(finished, "could not find out how the installer ended");
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{inf::Hardware, programs::Programs};

    #[test]
    fn notices_a_clean_installation_that_left_no_driver() {
        let card = |driver: Option<&str>| {
            [Gpu {
                name: "Card".into(),
                device_id: "2783".into(),
                driver_version: driver.map(str::to_owned),
                portable: false,
            }]
        };
        let options = |clean| InstallerOptions {
            clean,
            ..Default::default()
        };
        let denied = 0x8007_0005;
        assert!(lost_driver(options(true), denied, true, &card(None)));
        // Cancelled before it removed anything, or without a driver from the start.
        assert!(!lost_driver(
            options(true),
            denied,
            true,
            &card(Some("621.40"))
        ));
        assert!(!lost_driver(options(true), denied, false, &card(None)));
        assert!(!lost_driver(options(false), denied, true, &card(None)));
        assert!(!lost_driver(
            options(true),
            RESTART_NEEDED,
            true,
            &card(None)
        ));
    }

    #[test]
    fn asks_windows_for_the_right_to_write() {
        let writable = Root::machine().check_writable("SOFTWARE").is_ok();
        assert_eq!(writable, is_administrator() && check_isolation().is_ok());
    }

    #[test]
    fn refuses_an_isolated_registry() {
        let denied = || Err(io::Error::from_raw_os_error(5));
        let error = judge_isolation(true, denied()).unwrap_err();
        assert!(error.to_string().contains("File Explorer"), "{error:#}");
        // Without administrator rights it is the normal answer, and the installer asks for them.
        assert!(judge_isolation(false, denied()).is_ok());
        assert!(judge_isolation(true, Ok(())).is_ok());
        assert!(judge_isolation(true, Err(io::Error::from_raw_os_error(2))).is_ok());
    }

    #[test]
    fn needs_a_supported_card_and_the_panel() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("ListDevices.txt"), "DEV_2783").unwrap();
        let mut prepared = Prepared::sample("2783");
        prepared.directory = folder.path().into();
        let check = |card: &str, choices: &Choices| {
            let gpu = Gpu {
                name: "Card".into(),
                device_id: card.into(),
                driver_version: None,
                portable: false,
            };
            check_support(&prepared, choices, &[gpu]).is_ok()
        };
        let mut choices = Choices::default();
        assert!(check("2783", &choices));
        assert!(!check("ABCD", &choices));
        for (like, expected) in [("2783", true), ("FFFF", false)] {
            choices.driver.hardware = Some(Hardware {
                device_id: "ABCD".into(),
                like: like.into(),
                inf: String::new(),
                name: "Card".into(),
            });
            assert_eq!(check("ABCD", &choices), expected, "{like}");
        }
        choices.driver.hardware = None;
        choices.control_panel = true;
        assert!(!check("2783", &choices));
    }

    #[test]
    fn runs_no_program_if_the_package_cannot_be_installed() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("cleaner.cmd");
        fs::write(&program, "echo > \"%~dp0ran\"").unwrap();
        for (file, text) in [
            ("setup.exe", "not signed"),
            ("setup.cfg", "<setup><properties></properties></setup>"),
            ("NVI2/presentations.cfg", "<p/>"),
            ("Display.Driver/NV_DISP.CAT", "catalog"),
            ("ListDevices.txt", "DEV_2783"),
        ] {
            let path = folder.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let prepared = Prepared::open(folder.path()).unwrap();
        let choices = Choices {
            programs: Some(Programs {
                before: program.display().to_string(),
                after: String::new(),
            }),
            ..Default::default()
        };
        let error = install(&prepared, &choices, &|_| {}).unwrap_err();
        assert!(error.to_string().contains("signature"), "{error:#}");
        assert!(!folder.path().join("ran").exists());
    }

    #[test]
    fn reads_the_version_from_the_driver_inf() {
        let inf = "[Version]\r\nClass = Display\r\nDriverVer   = 11/28/2026, 32.0.16.2147\r\n";
        assert_eq!(parse_version(inf).as_deref(), Some("621.47"));
        assert_eq!(parse_version("[Version]\nClass = Display"), None);
    }

    #[test]
    fn finds_the_version_whatever_the_inf_name() {
        let directory = tempfile::tempdir().unwrap();
        assert!(package_version(directory.path()).is_err());
        let driver = directory.path().join("Display.Driver");
        fs::create_dir(&driver).unwrap();
        fs::write(
            driver.join("nv_other.inf"),
            "DriverVer = 11/28/2026, 32.0.16.2147",
        )
        .unwrap();
        assert_eq!(package_version(directory.path()).unwrap(), "621.47");
    }

    #[test]
    fn detects_only_nvidia_pending_changes() {
        assert!(mentions_nvidia(
            r"\??\C:\Program Files\NVIDIA Corporation\a.dll"
        ));
        assert!(!mentions_nvidia(r"\??\C:\Temp\other.dll"));
    }

    #[test]
    fn warns_about_the_app_only_in_safe_mode() {
        let folder = tempfile::tempdir().unwrap();
        // The legal texts stay when the app is removed.
        fs::create_dir(folder.path().join("NvApp")).unwrap();
        assert!(!skips_the_app(folder.path(), true));
        fs::write(folder.path().join("NvApp/NvApp.nvi"), "").unwrap();
        assert!(skips_the_app(folder.path(), true));
        assert!(!skips_the_app(folder.path(), false));
    }

    #[test]
    fn finds_the_panel_only_with_its_license() {
        let directory = tempfile::tempdir().unwrap();
        let panel = directory.path().join("Display.Driver/NVCPL");
        fs::create_dir_all(&panel).unwrap();
        fs::write(panel.join("abc.appx"), "").unwrap();
        assert!(control_panel_package(directory.path()).is_err());
        fs::write(panel.join("abc_License1.xml"), "").unwrap();
        assert!(control_panel_package(directory.path()).is_ok());
    }

    #[test]
    fn only_one_copy_installs_at_a_time() {
        let turn = Turn::take().unwrap();
        assert!(Turn::take().is_none());
        drop(turn);
        assert!(Turn::take().is_some());
    }

    #[test]
    fn an_inactive_driver_only_counts_if_windows_can_restart() {
        use Outcome::{Completed, InstallerFailed};
        for (code, active, can_restart, expected) in [
            (0, true, false, Some((false, Completed))),
            (1, true, false, Some((true, Completed))),
            (1, true, true, Some((true, Completed))),
            (1, false, true, Some((true, Completed))),
            (1, false, false, None),
            (0, false, true, None),
            (5, false, true, None),
            (5, true, true, Some((false, InstallerFailed))),
            (0x8007_0005, true, false, Some((false, InstallerFailed))),
        ] {
            let expected = expected.map(|(restart_needed, outcome)| Installed {
                restart_needed,
                outcome,
            });
            assert_eq!(judge(code, active, can_restart), expected, "{code}");
        }
    }

    #[test]
    fn scripts_can_tell_how_it_ended() {
        for (outcome, code) in [(Outcome::Completed, 0), (Outcome::InstallerFailed, 3)] {
            assert_eq!(outcome.exit_code(), code);
            assert_eq!(Outcome::from_exit_code(code.into()), Some(outcome));
        }
        // Any error, and a wrong command line.
        for code in [1, 2, 0xC000_013A] {
            assert_eq!(Outcome::from_exit_code(code), None);
        }
    }

    #[test]
    fn explains_the_error_codes_of_windows() {
        assert_eq!(describe_code(5), "code 5");
        let denied = describe_code(0x8007_0005);
        let text = std::io::Error::from_raw_os_error(5).to_string();
        let text = text.split(" (os error").next().unwrap();
        assert!(denied.starts_with("code 0x80070005, "), "{denied}");
        assert!(denied.contains(text), "{denied}");
    }

    #[test]
    fn refuses_a_folder_without_a_signed_installer() {
        let directory = tempfile::tempdir().unwrap();
        let mut prepared = Prepared::sample("2783");
        prepared.directory = directory.path().into();
        assert!(run_installer(&prepared, &Choices::default(), &|_| ()).is_err());
        fs::write(directory.path().join("setup.exe"), "MZ").unwrap();
        assert!(run_installer(&prepared, &Choices::default(), &|_| ()).is_err());
    }
}
