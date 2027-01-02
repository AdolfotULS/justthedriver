use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};

use justthedriver::{
    archive::Package,
    bundle,
    catalog::{Catalog, Driver, Product},
    choices::Choices,
    components::{Policy, Profile, Rules, Selection},
    console::{self, Ask},
    gpu::{self, Gpu},
    inf::{self, DEFAULT_NAME, Hardware},
    install::{self, Outcome},
    manifest::InstallerOptions,
    progress::Progress,
    registry::Root,
    resign, signature,
    slim::{self, Prepared},
    storage,
    tweaks::{self, InterruptPolicy, InterruptPriority, Tweak},
};

const MAX_DRIVERS: u8 = 100;

/// Prepares and installs the official NVIDIA driver with only the components that you choose
#[derive(Parser)]
#[command(name = "justthedriver-cli", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Shows the NVIDIA card and the installed driver
    Detect,
    /// Shows the latest available drivers
    List {
        #[command(flatten)]
        target: Target,
        /// Number of versions
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u8).range(1..=i64::from(MAX_DRIVERS)))]
        limit: u8,
    },
    /// Shows the cards that NVIDIA lists, with the ID for --product-id
    Cards {
        /// Words of the name, for example 4070 laptop
        words: Vec<String>,
    },
    /// Shows the cards that a prepared driver supports, for --like and --inf
    SimilarCards {
        folder: PathBuf,
        /// Words of the name, the ID or the file
        words: Vec<String>,
    },
    /// Shows the components and whether they are kept
    Components {
        #[command(flatten)]
        choice: Choice,
        /// Also shows what each one does and needs
        #[arg(long)]
        explain: bool,
    },
    /// Downloads the official driver and checks its signature
    Download {
        #[command(flatten)]
        target: Target,
        /// Destination folder
        #[arg(long, default_value = ".")]
        out: PathBuf,
    },
    /// Creates a folder with the trimmed driver, without installing it
    Build(Box<BuildArgs>),
    /// Installs a folder created with "build"; asks for administrator rights
    Install(InstallArgs),
    /// Copies a prepared folder with its choices to another place
    Copy {
        folder: PathBuf,
        /// Folder to create. It must not exist, or be empty
        target: PathBuf,
    },
    /// Joins a prepared folder and its choices in one .exe, for your own computers
    Bundle {
        folder: PathBuf,
        /// File to create; JustTheDriver_NVIDIA_<version>_Setup.exe by default
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Undoes the applied tweaks; needs an administrator terminal
    UndoTweaks,
    /// Removes the certificates of modified drivers; needs an administrator terminal
    RemoveCertificates,
}

#[derive(Args)]
struct InstallArgs {
    /// Folder with the trimmed driver
    folder: PathBuf,
    #[command(flatten)]
    system: SystemArgs,
    /// Restarts Windows at the end if it is needed; only for folders built with --unattended
    #[arg(long)]
    restart: bool,
    /// Does not use the choices saved in the folder
    #[arg(long)]
    ignore_saved: bool,
}

/// They are saved in the folder with "build". With "install" they replace the saved ones.
#[derive(Args)]
struct SystemArgs {
    /// Also installs the classic Control Panel included in the driver
    #[arg(long)]
    control_panel: bool,
    /// System tweaks to apply, separated by commas; installing them needs an administrator terminal
    #[arg(long, value_enum, value_delimiter = ',')]
    tweaks: Vec<Tweak>,
    /// Priority of the card interrupts; "default" removes the value that Windows has
    #[arg(long, value_enum, value_name = "PRIORITY")]
    interrupt_priority: Option<InterruptPriority>,
    /// Processors that handle the card interrupts
    #[arg(long, value_enum, value_name = "POLICY")]
    interrupt_policy: Option<InterruptPolicy>,
    /// Processor numbers for "specified-processors", from 0 and separated by commas
    #[arg(long, value_delimiter = ',', value_name = "NUMBERS", requires = "interrupt_policy",
          value_parser = clap::value_parser!(u8).range(0..64))]
    processors: Vec<u8>,
    /// Program with its arguments to run first; if it fails, nothing is installed
    #[arg(long, value_name = "COMMAND")]
    run_before: Option<String>,
    /// Program with its arguments to run after the installation
    #[arg(long, value_name = "COMMAND")]
    run_after: Option<String>,
    /// Disables the driver telemetry; signs the driver again and needs an administrator terminal
    #[arg(long)]
    disable_driver_telemetry: bool,
    /// Adds a card by its device ID; signs the driver again and needs an administrator terminal
    #[arg(long, value_name = "ID", requires = "like")]
    add_hardware: Option<String>,
    /// Similar card that the driver supports: its device ID, or device.subsystem.vendor
    #[arg(long, value_name = "ID", requires = "add_hardware")]
    like: Option<String>,
    /// File of that card, if several have it, for example nv_dispi.inf
    #[arg(long, value_name = "FILE", requires = "like")]
    inf: Option<String>,
    /// Name that Windows shows for the added card
    #[arg(long, default_value = DEFAULT_NAME, requires = "add_hardware")]
    name: String,
    /// Signs a modified driver with the method compatible with Easy Anti-Cheat. Windows shows a
    /// warning and the installation waits until you answer it
    #[arg(long)]
    easy_anti_cheat: bool,
}

#[derive(Args)]
struct Target {
    /// Card name, if it is not the one in this computer
    #[arg(long, conflicts_with = "product_id")]
    gpu: Option<String>,
    /// NVIDIA product ID
    #[arg(long)]
    product_id: Option<String>,
    /// Looks for Studio drivers instead of Game Ready
    #[arg(long)]
    studio: bool,
    /// Driver version, for example 621.40, instead of the latest one
    #[arg(long, value_name = "VERSION")]
    driver: Option<String>,
}

#[derive(Args)]
struct Choice {
    /// Starting selection
    #[arg(long, value_enum, default_value = "recommended")]
    profile: Profile,
    /// Components to keep, separated by commas
    #[arg(long, value_delimiter = ',')]
    keep: Vec<String>,
    /// Components to remove, separated by commas
    #[arg(long, value_delimiter = ',')]
    remove: Vec<String>,
    /// TOML file with your own rules
    #[arg(long)]
    rules: Option<PathBuf>,
}

#[derive(Args)]
struct BuildArgs {
    #[command(flatten)]
    target: Target,
    #[command(flatten)]
    choice: Choice,
    #[command(flatten)]
    system: SystemArgs,
    /// Folders to remove that the rules do not know, separated by commas
    #[arg(long, value_delimiter = ',', value_name = "FOLDERS")]
    remove_unknown: Vec<String>,
    /// Uses a downloaded package
    #[arg(long, conflicts_with_all = ["gpu", "product_id", "studio", "driver"])]
    file: Option<PathBuf>,
    /// Output folder
    #[arg(long)]
    out: Option<PathBuf>,
    /// The installer deletes your previous NVIDIA settings
    #[arg(long)]
    clean: bool,
    /// The installer asks nothing
    #[arg(long)]
    unattended: bool,
    /// Lets an unattended installation restart the computer if it needs to
    #[arg(long, requires = "unattended")]
    restart: bool,
    /// Leaves the telemetry and the advertising of the NVIDIA installer on
    #[arg(long)]
    installer_telemetry: bool,
    /// Shows the result without creating the folder
    #[arg(long)]
    dry_run: bool,
}

fn main() -> ExitCode {
    justthedriver::only_system_libraries();
    if let Some(code) = bundle::run() {
        return code;
    }
    // Who needs the lock asks for it again and gets the error.
    let _ = justthedriver::program();
    match run(Cli::parse().command) {
        Ok(outcome) => outcome.exit_code().into(),
        Err(error) => {
            eprintln!("Error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<Outcome> {
    if let Err(error) = install::recover() {
        eprintln!("Warning: {error:#}");
    }
    let done: Result<()> = match command {
        Command::Detect => detect(),
        Command::List { target, limit } => {
            for driver in find_drivers(&Catalog::new(), &target, limit)? {
                println!(
                    "{}  {}  {}",
                    driver.version, driver.release_date_time, driver.details_url
                );
            }
            Ok(())
        }
        Command::Cards { words } => {
            let products = Catalog::new().products()?;
            show_matches(
                products
                    .iter()
                    .map(|card| format!("{:<6}{:<45}{}", card.id, card.name, card.series)),
                &words,
                io::stdout(),
            )
        }
        Command::SimilarCards { folder, words } => show_matches(
            Prepared::open(&folder)?
                .models
                .iter()
                .map(|model| format!("{:<16}{:<16}{}", model.id(), model.inf, model.name)),
            &words,
            io::stdout(),
        ),
        Command::Components { choice, explain } => {
            let rules = load_rules(&choice, has_laptop_card())?;
            let selection = rules.select(choice.profile, &choice.keep, &choice.remove)?;
            for component in &rules.components {
                let state = match (component.default, selection.keeps(component)) {
                    (Policy::Required, _) => "required",
                    (_, true) => "kept",
                    (_, false) => "removed",
                };
                println!("{:<25}{state:<13}{}", component.id, component.name);
                if explain {
                    println!("  {}\n", rules.explain(component).replace("\n\n", "\n  "));
                }
            }
            Ok(())
        }
        Command::Download { target, out } => {
            println!("Done: {}", download_driver(&target, &out)?.display());
            Ok(())
        }
        Command::Build(args) => build(&args),
        Command::Install(args) => return install(&args),
        Command::Copy { folder, target } => {
            let prepared = Prepared::open(&folder)?;
            storage::copy_folder(&prepared.directory, &target, &Progress::console())?;
            println!("Copied to {}", std::path::absolute(target)?.display());
            Ok(())
        }
        Command::Bundle { folder, out } => {
            let prepared = Prepared::open(&folder)?;
            let target = match out {
                Some(out) => out,
                None => bundle::file_name(&prepared)?.into(),
            };
            ensure!(!target.exists(), "{} already exists", target.display());
            bundle::build(&prepared, &target, &Progress::console())?;
            println!("Created {}", std::path::absolute(target)?.display());
            println!("{}", bundle::PERSONAL_USE);
            Ok(())
        }
        Command::UndoTweaks => {
            require_administrator()?;
            tweaks::undo(&Root::machine())?;
            println!("Tweaks undone. Restart the computer.");
            Ok(())
        }
        Command::RemoveCertificates => {
            require_administrator()?;
            resign::distrust(&Root::machine())?;
            println!("Certificates removed");
            Ok(())
        }
    };
    done.map(|()| Outcome::Completed)
}

impl SystemArgs {
    /// What was typed wins over the given choices.
    fn over(&self, mut choices: Choices) -> Result<Choices> {
        ensure!(
            self.processors.is_empty()
                || self.interrupt_policy == Some(InterruptPolicy::SpecifiedProcessors),
            "--processors only works with --interrupt-policy specified-processors"
        );
        choices.control_panel |= self.control_panel;
        if !self.tweaks.is_empty() {
            choices.tweaks = self.tweaks.iter().copied().collect();
        }
        let interrupts = &mut choices.interrupts;
        interrupts.priority = self.interrupt_priority.or(interrupts.priority);
        if self.interrupt_policy.is_some() {
            interrupts.policy = self.interrupt_policy;
            interrupts.processors = self.processors.iter().fold(0, |mask, n| mask | 1 << n);
        }
        if self.run_before.is_some() || self.run_after.is_some() {
            let programs = choices.programs.get_or_insert_default();
            for (typed, saved) in [
                (&self.run_before, &mut programs.before),
                (&self.run_after, &mut programs.after),
            ] {
                if let Some(typed) = typed {
                    saved.clone_from(typed);
                }
            }
        }
        let driver = &mut choices.driver;
        driver.without_telemetry |= self.disable_driver_telemetry;
        driver.keep_signatures |= self.easy_anti_cheat;
        if let (Some(device_id), Some(like)) = (&self.add_hardware, &self.like) {
            driver.hardware = Some(Hardware {
                device_id: device_id.clone(),
                like: like.to_ascii_uppercase(),
                inf: self.inf.clone().unwrap_or_default(),
                name: self.name.clone(),
            });
        }
        choices.check_text()?;
        Ok(choices)
    }
}

fn install(args: &InstallArgs) -> Result<Outcome> {
    let prepared = Prepared::open(&args.folder)?;
    let saved = if args.ignore_saved {
        console::unsaved()
    } else {
        console::saved(&prepared.directory)?
    };
    let typed = args.system.over(Choices::default())?;
    let mut choices = args.system.over(saved)?;
    if args.restart {
        ensure!(
            choices.options.unattended,
            "--restart needs the saved choices of a folder created with \"build --unattended\""
        );
        choices.options.restart = true;
    }
    let ask = if choices.need_trust(&typed) {
        Ask::Trust
    } else {
        Ask::Nothing
    };
    console::install(&prepared, &choices, ask)
}

fn require_administrator() -> Result<()> {
    ensure!(
        install::is_administrator(),
        "this needs a terminal opened as administrator"
    );
    Ok(())
}

fn detect() -> Result<()> {
    let gpus = gpu::detect();
    if gpus.is_empty() {
        bail!("no NVIDIA card was found");
    }
    let laptop = gpus.iter().any(Gpu::is_laptop);
    for gpu in gpus {
        let version = gpu.driver_version.as_deref().unwrap_or("none");
        println!("{} (DEV_{}), driver {version}", gpu.name, gpu.device_id);
    }
    println!("Laptop: {}", yes_or_no(laptop));
    if let Some(studio) = gpu::has_studio_driver() {
        println!("Studio driver: {}", yes_or_no(studio));
    }
    Ok(())
}

fn yes_or_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn show_matches(
    rows: impl Iterator<Item = String>,
    words: &[String],
    mut output: impl Write,
) -> Result<()> {
    let found = matches(rows, words);
    ensure!(
        !found.is_empty(),
        if words.is_empty() {
            "the list is empty"
        } else {
            "no card has those words"
        }
    );
    match writeln!(output, "{}", found.join("\n")) {
        // The next command has read enough, for example `Select-Object -First 5`.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        written => Ok(written?),
    }
}

/// The rows that have every word.
fn matches(rows: impl Iterator<Item = String>, words: &[String]) -> Vec<String> {
    let words: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
    rows.filter(|row| {
        let row = row.to_lowercase();
        words.iter().all(|word| row.contains(word))
    })
    .collect()
}

fn build(args: &BuildArgs) -> Result<()> {
    let rules = load_rules(&args.choice, is_laptop(&args.target)?)?;
    let selection = rules.select(args.choice.profile, &args.choice.keep, &args.choice.remove)?;
    let choices = args.system.over(Choices {
        options: InstallerOptions {
            quiet: !args.installer_telemetry,
            clean: args.clean,
            unattended: args.unattended,
            restart: args.restart,
        },
        ..Default::default()
    })?;
    let source = match &args.file {
        Some(file) => file.clone(),
        None => download_driver(&args.target, Path::new("."))?,
    };
    let package = Package::open_signed(&source)?;
    println!("Valid NVIDIA signature");
    let unknown = rules.unknown(package.folders().into_keys());
    for folder in &args.remove_unknown {
        ensure!(
            unknown.iter().any(|name| name.eq_ignore_ascii_case(folder)),
            "{folder:?} is not an unknown folder of this package; use --remove for the components"
        );
    }
    let selection = selection.without_unknown(args.remove_unknown.clone());
    print_plan(&package, &rules, &selection);
    if args.dry_run {
        return Ok(());
    }

    let output = match &args.out {
        Some(out) => out.clone(),
        None => default_output(&source)?,
    };
    let prepared = slim::prepare(&package, &selection, &output, &Progress::console())?;
    let saved = match &choices.driver.hardware {
        Some(hardware) => inf::template(&prepared.models, hardware).map(|_| ()),
        None => Ok(()),
    }
    .and_then(|()| prepared.save(&choices));
    if saved.is_err() {
        // Without its choices, this folder would install something else.
        fs::remove_dir_all(&prepared.directory)?;
    }
    saved?;
    println!(
        "Created {} files ({} MB)",
        prepared.files,
        megabytes(prepared.bytes)
    );
    if args.target.gpu.is_none() && args.target.product_id.is_none() {
        for gpu in gpu::detect() {
            if !slim::supports_device(&output, &choices.driver, &gpu.device_id)? {
                eprintln!(
                    "Warning: this package does not support your card {}",
                    gpu.name
                );
            }
        }
    }
    println!("Nothing was installed. To install, run:");
    println!(
        "justthedriver-cli install \"{}\"",
        std::path::absolute(output)?.display()
    );
    Ok(())
}

fn default_output(source: &Path) -> Result<PathBuf> {
    let stem = source.file_stem().context("invalid package name")?;
    Ok(PathBuf::from(format!("{}-slim", stem.to_string_lossy())))
}

fn print_plan(package: &Package, rules: &Rules, selection: &Selection) {
    for (folder, size) in package.folders() {
        let state = match rules.component_of(&folder) {
            None if selection.removes(&folder) => "removed (unknown)",
            None => "kept (unknown)",
            Some(component) if selection.keeps(component) => "kept",
            Some(_) => "removed",
        };
        println!("{folder:<20}{:>6} MB  {state}", megabytes(size.bytes));
    }
}

fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1_000_000)
}

fn load_rules(choice: &Choice, laptop: bool) -> Result<Rules> {
    let mut rules = match &choice.rules {
        Some(path) => Rules::parse(
            &fs::read_to_string(path)
                .with_context(|| format!("could not read {}", path.display()))?,
        ),
        None => Rules::embedded(),
    }?;
    rules.laptop = laptop;
    Ok(rules)
}

/// The driver may be for a card of another computer.
fn is_laptop(target: &Target) -> Result<bool> {
    if let Some(name) = &target.gpu {
        return Ok(gpu::is_laptop(name));
    }
    let Some(id) = &target.product_id else {
        return Ok(has_laptop_card());
    };
    let products = Catalog::new().products()?;
    let product = products.iter().find(|product| product.id == *id);
    Ok(product.is_some_and(Product::is_laptop))
}

fn has_laptop_card() -> bool {
    gpu::detect().iter().any(Gpu::is_laptop)
}

fn download_driver(target: &Target, directory: &Path) -> Result<PathBuf> {
    let catalog = Catalog::new();
    let drivers = find_drivers(&catalog, target, 1)?;
    let driver = drivers.first().context("NVIDIA returned no drivers")?;
    println!("Driver {} ({})", driver.version, driver.release_date_time);
    let path = catalog.download(driver, directory, &Progress::console())?;
    signature::verify_nvidia(&path)?;
    println!("Valid NVIDIA signature");
    Ok(path)
}

fn find_drivers(catalog: &Catalog, target: &Target, limit: u8) -> Result<Vec<Driver>> {
    let product_id = match (&target.product_id, &target.gpu) {
        (Some(id), _) => id.clone(),
        (None, Some(name)) => catalog.product_id(name, None)?,
        (None, None) => catalog.product_id(&local_gpu()?.name, Some(gpu::is_portable()))?,
    };
    let windows_11 = gpu::is_windows_11();
    let Some(version) = &target.driver else {
        return catalog.drivers(&product_id, windows_11, target.studio, limit);
    };
    let mut drivers = catalog.drivers(&product_id, windows_11, target.studio, MAX_DRIVERS)?;
    drivers.retain(|driver| driver.version == *version);
    ensure!(
        !drivers.is_empty(),
        "NVIDIA does not offer the driver {version} for this card"
    );
    Ok(drivers)
}

fn local_gpu() -> Result<Gpu> {
    gpu::detect()
        .into_iter()
        .next()
        .context("no NVIDIA card was found; name one with --gpu")
}

#[cfg(test)]
mod tests {
    use super::*;
    use justthedriver::{programs::Programs, tweaks::Interrupts};

    #[test]
    fn a_closed_pipe_is_not_an_error() {
        struct Failing(io::ErrorKind);
        impl Write for Failing {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(self.0.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let show = |words: &[String], kind| {
            show_matches(["a card".into()].into_iter(), words, Failing(kind))
        };
        assert!(show(&[], io::ErrorKind::BrokenPipe).is_ok());
        assert!(show(&[], io::ErrorKind::StorageFull).is_err());
        assert!(show(&["other".into()], io::ErrorKind::BrokenPipe).is_err());
    }

    fn typed(arguments: &[&str]) -> SystemArgs {
        let command = ["justthedriver-cli", "install", "folder"]
            .iter()
            .chain(arguments);
        match Cli::try_parse_from(command).unwrap().command {
            Command::Install(args) => args.system,
            _ => unreachable!(),
        }
    }

    #[test]
    fn typed_options_win_over_the_saved_ones() {
        let saved = Choices {
            tweaks: [Tweak::DisableMpo].into(),
            interrupts: Interrupts {
                priority: Some(InterruptPriority::High),
                policy: Some(InterruptPolicy::SpecifiedProcessors),
                processors: 1,
            },
            control_panel: true,
            ..Default::default()
        };
        assert_eq!(typed(&[]).over(saved.clone()).unwrap(), saved);

        let program = std::env::current_exe().unwrap().display().to_string();
        let choices = typed(&[
            "--tweaks",
            "disable-hdcp",
            "--interrupt-policy",
            "all-processors",
            "--run-after",
            &program,
        ])
        .over(saved)
        .unwrap();
        assert_eq!(choices.tweaks, [Tweak::DisableHdcp].into());
        assert_eq!(
            choices.interrupts,
            Interrupts {
                priority: Some(InterruptPriority::High),
                policy: Some(InterruptPolicy::AllProcessors),
                processors: 0,
            }
        );
        let programs = Programs {
            after: program,
            ..Default::default()
        };
        assert_eq!(choices.programs, Some(programs));
        assert!(choices.control_panel);
    }

    #[test]
    fn the_installer_telemetry_is_off_unless_it_is_asked_for() {
        for (arguments, expected) in [(vec![], false), (vec!["--installer-telemetry"], true)] {
            let command = ["justthedriver-cli", "build"].into_iter().chain(arguments);
            let Command::Build(args) = Cli::try_parse_from(command).unwrap().command else {
                unreachable!()
            };
            assert_eq!(args.installer_telemetry, expected);
        }
    }

    #[test]
    fn finds_the_cards_that_have_every_word() {
        let rows = || {
            ["GeForce RTX 4070", "GeForce RTX 4070 Laptop GPU"]
                .map(String::from)
                .into_iter()
        };
        let found = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
            matches(rows(), &words).len()
        };
        assert_eq!(found(&[]), 2);
        assert_eq!(found(&["laptop", "4070"]), 1);
        assert_eq!(found(&["3080"]), 0);
    }

    #[test]
    fn an_added_card_can_say_its_file() {
        let choices = typed(&[
            "--add-hardware",
            "ABCD",
            "--like",
            "2783",
            "--inf",
            "nv_dispi.inf",
        ])
        .over(Choices::default())
        .unwrap();
        assert_eq!(choices.driver.hardware.unwrap().inf, "nv_dispi.inf");
    }

    #[test]
    fn processors_need_their_policy() {
        let choose = |policy: &str| {
            typed(&["--interrupt-policy", policy, "--processors", "0"]).over(Choices::default())
        };
        assert!(choose("all-processors").is_err());
        assert_eq!(
            choose("specified-processors")
                .unwrap()
                .interrupts
                .processors,
            1
        );
    }
}
