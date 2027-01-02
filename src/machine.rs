use std::{
    ffi::OsStr,
    fs, io,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use windows_sys::{
    Win32::{
        Storage::FileSystem::{
            DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW,
        },
        UI::{
            Shell::{
                QUERY_USER_NOTIFICATION_STATE, QUNS_BUSY, QUNS_PRESENTATION_MODE,
                QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, IDYES, MB_ICONINFORMATION, MB_TOPMOST, MB_YESNO,
                MessageBoxW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::w,
};

use crate::{
    app,
    catalog::Catalog,
    choices, folders, gpu, install as installation, powershell,
    registry::{Root, Value},
    signature::wide,
    tweaks::PROGRAM_KEY,
    updates,
};

const BUSY_WAIT: Duration = Duration::from_secs(60);
const NAME: &str = "JustTheDriver";
/// Extension of a copy of the program that is not complete yet.
const UNFINISHED: &str = "new";
const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\JustTheDriver";
const VERSION: &str = "DisplayVersion";
const NOTIFIED: &str = "NotifiedVersion";
const UPDATES: &str = "CheckUpdates";
const GAME_READY: u32 = 1;
const STUDIO: u32 = 2;
pub const CHECK: &str = "--check";
pub const CHECK_STUDIO: &str = "--check-studio";
pub const INSTALL: &str = "--install";
pub const UNINSTALL: &str = "--uninstall";
pub const QUIET: &str = "--quiet";

const CREATE_SHORTCUT: &str = r"
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($env:JUSTTHEDRIVER_LINK)
$link.TargetPath = $env:JUSTTHEDRIVER_PROGRAM
$link.Save()
";

// The program needs administrator rights, so the task runs with them. It is only created for the
// copy in Program Files, which other programs cannot replace.
const CREATE_TASK: &str = r#"
$action = New-ScheduledTaskAction -Execute ('"' + $env:JUSTTHEDRIVER_PROGRAM + '"') -Argument $env:JUSTTHEDRIVER_CHECK
$trigger = New-ScheduledTaskTrigger -Daily -At 12:00
$settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest
$task = New-ScheduledTask -Action $action -Trigger $trigger -Settings $settings -Principal $principal
if (-not $env:JUSTTHEDRIVER_DRY_RUN) { [void](Register-ScheduledTask -TaskName JustTheDriver -InputObject $task -Force) }
"#;

const DELETE_TASK: &str = r"
Get-ScheduledTask -TaskName JustTheDriver -ErrorAction SilentlyContinue | Unregister-ScheduledTask -Confirm:$false
";

pub fn is_installed() -> bool {
    program().is_ok_and(|program| program.is_file())
}

/// Whether the copy in use can replace the installed one.
pub fn can_replace() -> bool {
    let is_another = || Ok::<_, anyhow::Error>(!is_same_file(&crate::program()?, &program()?));
    is_installed() && is_another().unwrap_or(false) && !has_newer(&Root::machine())
}

fn has_newer(root: &Root) -> bool {
    let installed = root.read(UNINSTALL_KEY, VERSION).ok().flatten();
    installed
        .and_then(|version| version.as_text())
        .is_some_and(|version| is_newer(&version, env!("CARGO_PKG_VERSION")))
}

/// Windows gives the path of a program as it was typed, for example in lower case.
fn is_same_file(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Until the whole copy is on the disk, the previous one stays.
fn replace(source: &Path, target: &Path) -> io::Result<()> {
    let unfinished = target.with_extension(UNFINISHED);
    let replaced = fs::copy(source, &unfinished)
        .and_then(|_| {
            fs::File::options()
                .write(true)
                .open(&unfinished)?
                .sync_all()
        })
        .and_then(|()| fs::rename(&unfinished, target));
    if replaced.is_err() {
        let _ = fs::remove_file(&unfinished);
    }
    replaced
}

pub fn install() -> Result<()> {
    let program = program()?;
    let current = crate::program()?;
    if !is_same_file(&current, &program) {
        fs::create_dir_all(program.parent().context("invalid folder")?)?;
        replace(&current, &program)
            .context("could not copy the program; close the installed copy if it is open")?;
    }
    create_shortcut(&shortcut()?, &program)?;
    let root = Root::machine();
    let path = program.display();
    for (name, value) in [
        ("DisplayName", Value::text(NAME)),
        (VERSION, Value::text(env!("CARGO_PKG_VERSION"))),
        ("DisplayIcon", Value::text(&path.to_string())),
        (
            "UninstallString",
            Value::text(&format!("\"{path}\" {UNINSTALL}")),
        ),
        (
            "QuietUninstallString",
            Value::text(&format!("\"{path}\" {UNINSTALL} {QUIET}")),
        ),
        ("NoModify", Value::dword(1)),
        ("NoRepair", Value::dword(1)),
    ] {
        root.write(UNINSTALL_KEY, name, &value)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Updates {
    Off,
    GameReady,
    Studio,
}

impl Updates {
    pub fn read(root: &Root) -> Self {
        match root.read(PROGRAM_KEY, UPDATES) {
            Ok(Some(value)) if value == Value::dword(STUDIO) => Self::Studio,
            Ok(Some(_)) => Self::GameReady,
            _ => Self::Off,
        }
    }

    fn save(root: &Root, studio: bool) -> io::Result<()> {
        let kind = if studio { STUDIO } else { GAME_READY };
        root.write(PROGRAM_KEY, UPDATES, &Value::dword(kind))
    }
}

pub fn enable_updates(studio: bool) -> Result<()> {
    // Another copy, maybe a newer one, is only replaced if the user chooses it.
    if !is_installed() {
        install()?;
    }
    let program = program()?;
    create_task(&program, studio, false)?;
    Ok(Updates::save(&Root::machine(), studio)?)
}

pub fn disable_updates() -> Result<()> {
    powershell::run(DELETE_TASK, &[]).context("could not remove the scheduled task")?;
    Ok(Root::machine().forget(PROGRAM_KEY, UPDATES)?)
}

/// Runs in the background: it stays silent without news and mentions each version only once.
pub fn check_updates(studio: bool) -> Result<()> {
    // This is the only part that runs by itself after an installation that was cut short.
    let _ = installation::recover();
    let Some(gpu) = gpu::detect().into_iter().next() else {
        return Ok(());
    };
    let catalog = Catalog::new();
    let product = catalog.product_id(&gpu.name, Some(gpu::is_portable()))?;
    let drivers = catalog.drivers(&product, gpu::is_windows_11(), studio, 1)?;
    let Some(latest) = drivers.first() else {
        return Ok(());
    };
    let root = Root::machine();
    let notified = root
        .read(PROGRAM_KEY, NOTIFIED)?
        .and_then(|value| value.as_text());
    let installed = gpu.driver_version.as_deref();
    if !is_newer(&latest.version, installed.unwrap_or("0.0"))
        || notified.as_ref() == Some(&latest.version)
    {
        return Ok(());
    }
    while is_busy() {
        thread::sleep(BUSY_WAIT);
    }
    root.write(PROGRAM_KEY, NOTIFIED, &Value::text(&latest.version))?;
    if ask_on_top(NAME, &news(&latest.version, installed)) {
        app::run().map_err(|error| anyhow::anyhow!("{error}"))?;
    }
    Ok(())
}

/// Windows opens the messages of a scheduled task behind the other windows, where nobody sees them.
/// It sometimes ignores `MB_TOPMOST`, but a message always stays above the window that owns it.
fn ask_on_top(title: &str, text: &str) -> bool {
    let (title, text) = (wide(title), wide(text));
    let style = MB_YESNO | MB_ICONINFORMATION | MB_TOPMOST;
    unsafe {
        let owner = CreateWindowExW(
            WS_EX_TOPMOST,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        let answer = MessageBoxW(owner, text.as_ptr(), title.as_ptr(), style);
        DestroyWindow(owner);
        answer == IDYES
    }
}

fn news(latest: &str, installed: Option<&str>) -> String {
    let installed = installed.unwrap_or("none");
    format!("There is a new NVIDIA driver: {latest}. You have {installed}.\n\nOpen JustTheDriver?")
}

/// Whether a game or a presentation uses the whole screen.
fn is_busy() -> bool {
    let mut state = 0;
    let known = unsafe { SHQueryUserNotificationState(&mut state) } >= 0;
    known && takes_the_screen(state)
}

fn takes_the_screen(state: QUERY_USER_NOTIFICATION_STATE) -> bool {
    matches!(
        state,
        QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE
    )
}

pub fn uninstall() -> Result<()> {
    let answer = MessageDialog::new()
        .set_title(NAME)
        .set_level(MessageLevel::Warning)
        .set_description(
            "Uninstall JustTheDriver?\n\nThe packages it downloaded are deleted too. \
             The driver, the applied tweaks and the certificates of modified drivers do not \
             change. To undo them, answer No and use the buttons of the first page.",
        )
        .set_buttons(MessageButtons::YesNo)
        .show();
    if answer != MessageDialogResult::Yes {
        return Ok(());
    }
    remove()?;
    MessageDialog::new()
        .set_title(NAME)
        .set_description("JustTheDriver was uninstalled. Its folder is deleted when you restart.")
        .show();
    Ok(())
}

/// Uninstalls without asking.
pub fn remove() -> Result<()> {
    // An installation in progress needs the values that this deletes.
    let _turn = installation::Turn::take().context(installation::BUSY)?;
    let program = program()?;
    ensure_closed(&program)?;
    let root = Root::machine();
    updates::restore(&root)?;
    disable_updates()?;
    let folder = program.parent().context("invalid folder")?;
    remove_downloads(folder)?;
    ignore_missing(fs::remove_file(shortcut()?))?;
    root.delete_key(UNINSTALL_KEY)?;
    // What is needed to undo the tweaks and the certificates stays.
    root.forget(PROGRAM_KEY, NOTIFIED)?;
    // A running program cannot delete itself. With another name, a copy installed again before the
    // restart is not deleted with it.
    let old = program.with_extension("old");
    ignore_missing(fs::rename(&program, &old))?;
    for path in [old.as_path(), folder] {
        let path = wide(path);
        unsafe { MoveFileExW(path.as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
    }
    Ok(())
}

/// An open copy keeps its file in place, and then the uninstaller would stop halfway.
fn ensure_closed(program: &Path) -> Result<()> {
    let opened = fs::File::options()
        .access_mode(DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(program);
    ignore_missing(opened.map(|_| ())).context(
        "close JustTheDriver and uninstall it again. If it has no window, it waits for a game to \
         end to show a notice: end it in Task Manager",
    )
}

fn remove_downloads(folder: &Path) -> io::Result<()> {
    ignore_missing(fs::remove_dir_all(folder.join(app::DRIVERS_FOLDER)))?;
    // A cut can leave the unfinished ones, and Windows only deletes the folder if it is empty.
    for file in [
        folder.join(choices::FILE),
        choices::unfinished(folder),
        folder.join(NAME).with_extension(UNFINISHED),
    ] {
        ignore_missing(fs::remove_file(file))?;
    }
    Ok(())
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn program() -> Result<PathBuf> {
    Ok(folders::program_files()?
        .join(NAME)
        .join("JustTheDriver.exe"))
}

fn shortcut() -> Result<PathBuf> {
    Ok(folders::program_data()?
        .join(r"Microsoft\Windows\Start Menu\Programs")
        .join("JustTheDriver.lnk"))
}

fn create_shortcut(link: &Path, program: &Path) -> Result<()> {
    let values = [
        ("JUSTTHEDRIVER_LINK", link.as_os_str()),
        ("JUSTTHEDRIVER_PROGRAM", program.as_os_str()),
    ];
    powershell::run(CREATE_SHORTCUT, &values).context("could not create the shortcut")?;
    Ok(())
}

fn create_task(program: &Path, studio: bool, dry_run: bool) -> Result<()> {
    let check = if studio { CHECK_STUDIO } else { CHECK };
    let mut values = vec![
        ("JUSTTHEDRIVER_PROGRAM", program.as_os_str()),
        ("JUSTTHEDRIVER_CHECK", OsStr::new(check)),
    ];
    if dry_run {
        values.push(("JUSTTHEDRIVER_DRY_RUN", OsStr::new("1")));
    }
    powershell::run(CREATE_TASK, &values).context("could not create the scheduled task")?;
    Ok(())
}

pub fn is_newer(candidate: &str, installed: &str) -> bool {
    let parts = |version: &str| -> Vec<u32> {
        version
            .split('.')
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    };
    parts(candidate) > parts(installed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW, IDNO, PostMessageW,
        WM_COMMAND,
    };

    #[test]
    fn the_notice_opens_above_the_other_windows() {
        let title = format!("JustTheDriver test {}", std::process::id());
        let name = wide(&title);
        let notice = thread::spawn(move || ask_on_top(&title, "This closes by itself"));
        let mut window = null_mut();
        // Windows raises the notice after creating it.
        let on_top = (0..500).any(|_| {
            thread::sleep(Duration::from_millis(10));
            window = unsafe { FindWindowW(null(), name.as_ptr()) };
            let style = unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32;
            style & WS_EX_TOPMOST != 0
        });
        assert!(!window.is_null(), "the notice did not open");
        let owner = unsafe { GetWindow(window, GW_OWNER) };
        unsafe { PostMessageW(window, WM_COMMAND, IDNO as usize, 0) };
        assert!(!notice.join().unwrap());
        assert!(on_top);
        assert!(!owner.is_null(), "Windows can ignore the style alone");
    }

    #[test]
    fn remembers_which_drivers_it_looks_for() {
        let hive = crate::registry::testing::Hive::default();
        let root = &hive.root;
        assert_eq!(Updates::read(root), Updates::Off);
        for (studio, expected) in [(true, Updates::Studio), (false, Updates::GameReady)] {
            Updates::save(root, studio).unwrap();
            assert_eq!(Updates::read(root), expected);
        }
    }

    #[test]
    fn an_older_copy_does_not_replace_a_newer_one() {
        let hive = crate::registry::testing::Hive::default();
        let root = &hive.root;
        assert!(!has_newer(root));
        for (version, expected) in [
            ("0.1.0", false),
            (env!("CARGO_PKG_VERSION"), false),
            ("999.0", true),
        ] {
            root.write(UNINSTALL_KEY, VERSION, &Value::text(version))
                .unwrap();
            assert_eq!(has_newer(root), expected, "{version}");
        }
    }

    #[test]
    fn knows_the_same_file_in_other_letter_case() {
        let folder = tempfile::tempdir().unwrap();
        let [program, other] = ["Program.exe", "Other.exe"].map(|name| folder.path().join(name));
        for path in [&program, &other] {
            fs::write(path, "").unwrap();
        }
        let typed = program.to_str().unwrap().to_lowercase();
        assert!(is_same_file(Path::new(&typed), &program));
        assert!(!is_same_file(&other, &program));
        assert!(!is_same_file(&folder.path().join("missing.exe"), &program));
    }

    #[test]
    fn a_failed_copy_leaves_the_installed_program() {
        let folder = tempfile::tempdir().unwrap();
        let [new, program] = ["source.exe", "program.exe"].map(|name| folder.path().join(name));
        fs::write(&program, "old").unwrap();
        assert!(replace(&new, &program).is_err());
        assert_eq!(fs::read_to_string(&program).unwrap(), "old");

        fs::write(&new, "new").unwrap();
        {
            let _open = crate::archive::lock(&program).unwrap();
            assert!(replace(&new, &program).is_err());
            assert_eq!(fs::read_to_string(&program).unwrap(), "old");
        }
        // The copy does not start over the installed program.
        let unfinished = folder.path().join("program.new");
        fs::create_dir(&unfinished).unwrap();
        assert!(replace(&new, &program).is_err());
        assert_eq!(fs::read_to_string(&program).unwrap(), "old");
        fs::remove_dir(&unfinished).unwrap();

        replace(&new, &program).unwrap();
        assert_eq!(fs::read_to_string(&program).unwrap(), "new");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn says_that_there_is_no_driver() {
        assert!(news("621.47", Some("621.40")).contains("You have 621.40."));
        assert!(news("621.47", None).contains("You have none."));
    }

    #[test]
    fn compares_driver_versions() {
        assert!(is_newer("621.47", "621.40") && is_newer("1000.01", "621.47"));
        assert!(!is_newer("621.47", "621.47") && !is_newer("621.40", "621.47"));
    }

    #[test]
    fn a_locked_or_free_screen_does_not_delay_the_notice() {
        use windows_sys::Win32::UI::Shell::{
            QUNS_ACCEPTS_NOTIFICATIONS, QUNS_NOT_PRESENT, QUNS_QUIET_TIME,
        };
        assert!(takes_the_screen(QUNS_RUNNING_D3D_FULL_SCREEN) && takes_the_screen(QUNS_BUSY));
        for state in [
            QUNS_ACCEPTS_NOTIFICATIONS,
            QUNS_NOT_PRESENT,
            QUNS_QUIET_TIME,
        ] {
            assert!(!takes_the_screen(state));
        }
    }

    #[test]
    fn creates_a_shortcut_and_describes_the_task() {
        let folder = tempfile::tempdir().unwrap();
        let link = folder.path().join("a.lnk");
        let program = std::env::current_exe().unwrap();
        create_shortcut(&link, &program).unwrap();
        assert!(link.is_file());
        create_task(&program, true, true).unwrap();
    }

    #[test]
    fn an_open_copy_stops_the_uninstaller_before_it_changes_anything() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("program.exe");
        ensure_closed(&program).unwrap();
        fs::write(&program, "").unwrap();
        ensure_closed(&program).unwrap();
        let _open = crate::archive::lock(&program).unwrap();
        assert!(ensure_closed(&program).is_err());
    }

    #[test]
    fn removes_only_its_own_files() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join(app::DRIVERS_FOLDER)).unwrap();
        for file in ["other.txt", "JustTheDriver.new", ".justthedriver-choices"] {
            fs::write(folder.path().join(file), "").unwrap();
        }
        remove_downloads(folder.path()).unwrap();
        remove_downloads(folder.path()).unwrap();
        let left: Vec<_> = fs::read_dir(folder.path()).unwrap().collect();
        assert_eq!(left.len(), 1);
    }
}
