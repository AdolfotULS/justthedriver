#![windows_subsystem = "windows"]

use std::process::ExitCode;

use justthedriver::{app, bundle, machine};

fn main() -> ExitCode {
    justthedriver::only_system_libraries();
    if let Some(code) = bundle::run() {
        return code;
    }
    let argument = std::env::args().nth(1);
    // Uninstalling renames this file. Who needs the lock asks for it again and gets the error.
    if argument.as_deref() != Some(machine::UNINSTALL) {
        let _ = justthedriver::program();
    }
    let result = match argument.as_deref() {
        // A failed check, for example without a connection, must not interrupt the user.
        Some(machine::CHECK) => {
            let _ = machine::check_updates(false);
            return ExitCode::SUCCESS;
        }
        Some(machine::CHECK_STUDIO) => {
            let _ = machine::check_updates(true);
            return ExitCode::SUCCESS;
        }
        Some(machine::INSTALL | "/install") => {
            // Usually called from a script, where nobody would close a message.
            return match machine::install() {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            };
        }
        Some(machine::UNINSTALL) if std::env::args().nth(2).as_deref() == Some(machine::QUIET) => {
            return match machine::remove() {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            };
        }
        Some(machine::UNINSTALL) => machine::uninstall().map_err(|error| format!("{error:#}")),
        _ => app::run().map_err(|error| format!("Could not open the window: {error}")),
    };
    if let Err(error) = result {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("JustTheDriver")
            .set_description(error)
            .show();
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
