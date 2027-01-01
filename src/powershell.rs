use std::{ffi::OsStr, os::windows::process::CommandExt, process::Command};

use anyhow::{Context, Result, bail};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::folders;

/// Runs a fixed script and returns what it writes. Values travel as environment variables, never as
/// part of its text.
///
/// It starts without the variables of the user, because some of them make PowerShell load other
/// code, and it runs as administrator. For the same reason it only finds the modules of Windows.
pub fn run(script: &str, values: &[(&str, &OsStr)]) -> Result<String> {
    let windows = folders::windows()?;
    let system = folders::system()?;
    let program = system.join(r"WindowsPowerShell\v1.0\powershell.exe");
    let temporary = windows.join("Temp");
    let drive = windows
        .components()
        .next()
        .context("invalid Windows folder")?;
    let guarded = format!(
        "$ErrorActionPreference = 'Stop'; [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
         $env:PSModulePath = \"$PSHOME\\Modules\"; try {{ {script} }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}"
    );
    let output = Command::new(program)
        .args(["-NoProfile", "-NonInteractive", "-Command", &guarded])
        .env_clear()
        .env("SystemRoot", &windows)
        .env("windir", &windows)
        .env("SystemDrive", drive)
        .env("ProgramData", folders::program_data()?)
        .env("Path", &system)
        .env("TEMP", &temporary)
        .env("TMP", &temporary)
        .envs(values.iter().copied())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("could not open PowerShell")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn passes_values_and_reports_errors() {
        let value = OsStr::new("é'; exit 3; '");
        let check = "if ($env:JUSTTHEDRIVER_TEXT.Length -ne 13) { throw 'length' }";
        run(check, &[("JUSTTHEDRIVER_TEXT", value)]).unwrap();
        assert_eq!(run("'é'", &[]).unwrap(), "é");
        let error = run("throw 'reason'", &[]).unwrap_err().to_string();
        assert_eq!(error, "reason");
    }

    #[test]
    fn starts_without_the_environment_or_the_modules_of_the_user() {
        // Cargo gives this variable to the tests.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let script = "if ($env:CARGO_MANIFEST_DIR) { throw 'inherited' }; $env:PSModulePath";
        let modules = run(script, &[]).unwrap();
        let expected = folders::system()
            .unwrap()
            .join(r"WindowsPowerShell\v1.0\Modules");
        assert!(
            modules.eq_ignore_ascii_case(&expected.display().to_string()),
            "{modules}"
        );
        // Without the drive, Windows writes in a folder with the name of the variable.
        let data = run("[Environment]::GetFolderPath('CommonApplicationData')", &[]).unwrap();
        assert_eq!(folders::program_data().unwrap(), Path::new(&data));
    }
}
