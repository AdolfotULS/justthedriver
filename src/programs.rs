use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

const KINDS: [&str; 4] = ["exe", "com", "cmd", "bat"];

/// Commands with optional arguments that run around the installation. Empty ones are skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Programs {
    pub before: String,
    pub after: String,
}

impl Programs {
    pub fn is_empty(&self) -> bool {
        self.before.trim().is_empty() && self.after.trim().is_empty()
    }

    /// The commands are shown before asking, so they cannot have characters that hide a part.
    pub fn check_text(&self) -> Result<()> {
        ensure!(
            !is_misleading(&self.before) && !is_misleading(&self.after),
            "A command has characters that cannot be shown."
        );
        Ok(())
    }

    pub fn check(&self) -> Result<()> {
        self.check_text()?;
        for command in [&self.before, &self.after] {
            if !command.trim().is_empty() {
                split(command)?;
            }
        }
        Ok(())
    }

    /// Runs the installation between both programs. If the first one fails, nothing is installed.
    pub fn around<T>(
        &self,
        report: &dyn Fn(String),
        install: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        self.check()?;
        run(&self.before, report).context("nothing was installed")?;
        let installed = install()?;
        run(&self.after, report).context("the driver is installed, but the last step failed")?;
        Ok(installed)
    }
}

/// Whether the text has control characters, or the ones that change the direction of the text.
pub fn is_misleading(text: &str) -> bool {
    text.chars().any(|character| {
        character.is_control()
            || matches!(character, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    })
}

fn run(command: &str, report: &dyn Fn(String)) -> Result<()> {
    if command.trim().is_empty() {
        return Ok(());
    }
    let (program, arguments) = split(command)?;
    report(format!("Waiting for {} to end…", program.display()));
    let status = Command::new(&program)
        .raw_arg(arguments)
        .status()
        .with_context(|| format!("could not open {}", program.display()))?;
    ensure!(status.success(), "{} failed ({status})", program.display());
    Ok(())
}

/// Separates the program from its arguments. Without quotes, the longest text that is a file wins,
/// so `C:\Program.exe` never runs in place of a program inside `C:\Program Files`.
fn split(command: &str) -> Result<(PathBuf, &str)> {
    let command = command.trim();
    let missing = || {
        format!(
            "Type the full path of an existing .exe, .com, .cmd or .bat, in quotes if it has spaces: \
             {command}"
        )
    };
    let is_program = |text: &str| {
        let path = Path::new(text);
        let runs = path
            .extension()
            .is_some_and(|kind| KINDS.iter().any(|known| kind.eq_ignore_ascii_case(known)));
        runs && path.is_absolute() && path.is_file()
    };
    let (program, arguments) = if let Some(quoted) = command.strip_prefix('"') {
        quoted.split_once('"').with_context(missing)?
    } else {
        command
            .match_indices(char::is_whitespace)
            .map(|(index, _)| command.split_at(index))
            .chain([(command, "")])
            .rfind(|(program, _)| is_program(program))
            .with_context(missing)?
    };
    ensure!(is_program(program), missing());
    Ok((program.into(), arguments.trim_start()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, fs};

    #[test]
    fn separates_the_program_from_its_arguments() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("my tool.exe");
        let shorter = folder.path().join("my.exe tool.exe");
        let script = folder.path().join("note.ps1");
        fs::write(folder.path().join("my.exe"), "").unwrap();
        for file in [&path, &shorter, &script] {
            fs::write(file, "").unwrap();
        }
        assert_eq!(
            split(&format!("{} /x", shorter.display())).unwrap(),
            (shorter, "/x")
        );
        assert!(split(&script.display().to_string()).is_err());
        let text = path.display();
        for (command, arguments) in [
            (format!("{text}"), ""),
            (format!("  \"{text}\"  /a \"b c\" "), "/a \"b c\""),
            (format!("{text} /a \"b c\""), "/a \"b c\""),
        ] {
            assert_eq!(split(&command).unwrap(), (path.clone(), arguments));
        }
        for command in ["", "tool.exe", "\"C:\\unclosed", r"C:\missing\a.exe /x"] {
            assert!(split(command).is_err(), "{command}");
        }
    }

    #[test]
    fn runs_in_order_and_stops_at_the_first_failure() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("with spaces");
        fs::create_dir(&folder).unwrap();
        let log = folder.join("log.txt");
        let script = folder.join("write it.cmd");
        fs::write(&script, "@echo %~1>>\"%~dp0log.txt\"\r\n@exit /b %2\r\n").unwrap();
        let command = |name: &str, code: u8| format!("\"{}\" \"{name}\" {code}", script.display());
        let run = |before, after| {
            let _ = fs::remove_file(&log);
            let programs = Programs { before, after };
            let result = programs.around(&|_| (), || {
                let mut text = fs::read_to_string(&log).unwrap_or_default();
                text.push_str("install\r\n");
                Ok(fs::write(&log, text)?)
            });
            let lines = fs::read_to_string(&log).unwrap();
            (result.is_ok(), lines.replace("\r\n", " "))
        };
        let (ok, lines) = run(command("one two", 0), command("last", 0));
        assert!(ok);
        assert_eq!(lines, "one two install last ");
        assert_eq!(
            run(command("first", 3), command("last", 0)),
            (false, "first ".into())
        );
        let (ok, lines) = run(String::new(), command("last", 1));
        assert!(!ok);
        assert_eq!(lines, "install last ");
    }

    #[test]
    fn a_wrong_last_program_is_found_before_installing() {
        let installed = Cell::new(false);
        let programs = Programs {
            after: r"C:\missing\a.exe".into(),
            ..Default::default()
        };
        let result = programs.around(&|_| (), || {
            installed.set(true);
            Ok(())
        });
        assert!(result.is_err() && !installed.get());
    }
}
