use std::{ffi::OsStr, os::windows::process::CommandExt, path::Path, process::Command};

use anyhow::{Context, Result, bail};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// Runs a fixed script. Values travel as environment variables, never as part of its text.
pub fn run(script: &str, values: &[(&str, &OsStr)]) -> Result<()> {
    let system = std::env::var_os("SystemRoot").context("missing variable SystemRoot")?;
    let program = Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let guarded = format!(
        "$ErrorActionPreference = 'Stop'; [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
         try {{ {script} }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}"
    );
    let output = Command::new(program)
        .args(["-NoProfile", "-NonInteractive", "-Command", &guarded])
        .envs(values.iter().copied())
        .env_remove("PSModulePath")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("could not open PowerShell")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_values_and_reports_errors() {
        let value = OsStr::new("é'; exit 3; '");
        let check = "if ($env:JUSTTHEDRIVER_TEXT.Length -ne 13) { throw 'length' }";
        run(check, &[("JUSTTHEDRIVER_TEXT", value)]).unwrap();
        let error = run("throw 'reason'", &[]).unwrap_err().to_string();
        assert_eq!(error, "reason");
    }
}
