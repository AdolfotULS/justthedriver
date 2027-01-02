//! What the console shows and asks before installing.

use std::{fmt::Debug, io, path::Path};

use anyhow::{Result, ensure};
use clap::ValueEnum;

use crate::{
    choices::Choices,
    install::{self, Outcome},
    manifest::InstallerOptions,
    programs::Programs,
    slim::Prepared,
    tweaks::InterruptPolicy,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Nothing,
    Install,
    /// The choices run programs or change the driver, and someone else may have made them.
    Trust,
}

/// Shows the choices, asks and installs.
pub fn install(prepared: &Prepared, choices: &Choices, ask: Ask) -> Result<Outcome> {
    let runs_programs = !choices.programs.as_ref().is_none_or(Programs::is_empty);
    ensure!(
        install::is_administrator()
            || !(choices.driver.modifies() || choices.changes_system() || runs_programs),
        "this needs a terminal opened as administrator"
    );
    println!("Warning: {}", install::EARLY_VERSION);
    for line in describe(choices) {
        println!("  {line}");
    }
    if install::skips_the_app(&prepared.directory, install::is_safe_mode()) {
        println!("Warning: {}", install::SAFE_MODE_APP);
    }
    if ask == Ask::Install {
        ensure!(confirm("Install it?"), "nothing was installed");
    } else if ask == Ask::Trust {
        println!("Whoever prepared this driver chose to run programs or to change the driver.");
        println!("Programs run as administrator, and Windows will trust a changed driver.");
        ensure!(
            confirm("Do you trust who prepared it, and install it?"),
            "nothing was installed"
        );
    }
    install::restore_updates_on_close();
    if install::restart_pending() {
        println!("Warning: {}", install::PENDING_RESTART);
    }
    install::install(prepared, choices, &|line| println!("{line}"))
}

/// Without someone to answer, the answer is no.
fn confirm(question: &str) -> bool {
    println!("{question} [y/N]");
    let mut answer = String::new();
    let read = io::stdin().read_line(&mut answer);
    read.is_ok() && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// What an installation with these choices does, apart from installing the driver.
pub fn describe(choices: &Choices) -> Vec<String> {
    let mut lines = Vec::new();
    let mut add = |active: bool, text: &str| {
        if active {
            lines.push(text.to_owned());
        }
    };
    let driver = &choices.driver;
    add(
        !choices.options.quiet,
        "Keeps the telemetry and the advertising of the NVIDIA installer",
    );
    add(
        choices.options.clean,
        "Deletes the previous NVIDIA settings",
    );
    add(
        choices.options.unattended,
        "Installs without asking, which accepts the NVIDIA license",
    );
    add(
        choices.options.restarts(),
        "Restarts Windows if it is needed",
    );
    if let Some(programs) = &choices.programs {
        for (when, command) in [("before", &programs.before), ("after", &programs.after)] {
            let text = format!("Runs {when} installing: {command}");
            add(!command.trim().is_empty(), &text);
        }
    }
    add(choices.control_panel, "Adds the classic Control Panel");
    add(driver.without_telemetry, "Changes the driver: no telemetry");
    if let Some(hardware) = &driver.hardware {
        let text = format!(
            "Changes the driver: adds the card {} as \"{}\", like {}",
            hardware.device_id, hardware.name, hardware.like
        );
        add(true, &text);
    }
    add(
        driver.modifies() && driver.keep_signatures,
        "Signs the driver with the method compatible with Easy Anti-Cheat. Windows warns that it \
         cannot verify the publisher and waits for your answer",
    );
    for tweak in &choices.tweaks {
        add(true, &format!("Tweak: {}", name(tweak)));
    }
    if let Some(priority) = &choices.interrupts.priority {
        add(true, &format!("Interrupt priority: {}", name(priority)));
    }
    if let Some(policy) = &choices.interrupts.policy {
        add(true, &format!("Interrupt policy: {}", name(policy)));
        let processors = choices.interrupts.processors;
        let text = format!("Processors for the interrupts: 0x{processors:X}");
        add(*policy == InterruptPolicy::SpecifiedProcessors, &text);
    }
    lines
}

fn name<T: ValueEnum + Debug>(value: &T) -> String {
    value
        .to_possible_value()
        .map_or_else(|| format!("{value:?}"), |value| value.get_name().to_owned())
}

/// Without saved choices, only the telemetry of the installer is off.
pub fn unsaved() -> Choices {
    Choices {
        options: InstallerOptions {
            quiet: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The choices saved in a folder, or the default ones if it has none.
pub fn saved(folder: &Path) -> Result<Choices> {
    let choices = Choices::load(folder)?;
    if choices.is_some() {
        println!("Using the choices saved in the folder");
    }
    Ok(choices.unwrap_or_else(unsaved))
}
