use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    archive::Package,
    choices::Choices,
    components::Selection,
    inf::{self, Hardware, Model},
    install::{BUSY, Turn},
    manifest::{self, InstallerOptions},
    progress::Progress,
    resign::{self, Signed},
    storage,
};

const SETUP: &str = "setup.cfg";
const PRESENTATIONS: &str = "NVI2/presentations.cfg";
const DRIVER: &str = "Display.Driver";
const CATALOG: &str = "Display.Driver/NV_DISP.CAT";
const DEVICES: &str = "ListDevices.txt";
/// The driver files before changing them, only during an installation.
const BACKUP: &str = "JustTheDriver-original";
/// A backup that is being deleted, which may already be incomplete.
const OLD_BACKUP: &str = "JustTheDriver-original-old";
const REQUIRED_FILES: [&str; 3] = ["setup.exe", SETUP, "Display.Driver/DisplayDriver.nvi"];

/// Changes to the driver itself. They need a new signature.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DriverOptions {
    pub without_telemetry: bool,
    pub hardware: Option<Hardware>,
    /// Leaves out of the new signature the programs that already have one.
    pub keep_signatures: bool,
}

impl DriverOptions {
    pub fn modifies(&self) -> bool {
        self.without_telemetry || self.hardware.is_some()
    }
}

/// A package ready to install, with its installer files as they were before the options.
pub struct Prepared {
    pub directory: PathBuf,
    pub files: u64,
    pub bytes: u64,
    pub models: Vec<Model>,
    setup: String,
    presentations: String,
    /// Original driver files that the options may change.
    originals: Vec<(PathBuf, Vec<u8>)>,
}

pub fn prepare(
    package: &Package,
    selection: &Selection,
    output: &Path,
    progress: &Progress,
) -> Result<Prepared> {
    ensure!(
        !output.exists(),
        "{} already exists; choose another folder with --out",
        output.display()
    );
    let output = std::path::absolute(output)?;
    let parent = output.parent().context("the output folder is not valid")?;
    fs::create_dir_all(parent)?;
    let is_removed = |path: &str| selection.removes(path);
    storage::remove_stale(parent, SystemTime::now());
    storage::ensure_space(parent, package.size(is_removed))?;
    let staging = tempfile::Builder::new()
        .prefix(crate::storage::UNFINISHED)
        .tempdir_in(parent)?;

    let extracted = package.extract(staging.path(), is_removed, progress)?;
    for file in REQUIRED_FILES {
        ensure!(
            staging.path().join(file).is_file(),
            "the package is missing {file}"
        );
    }
    let broken = manifest::broken_dependencies(&extracted.manifests, is_removed)?;
    ensure!(
        broken.is_empty(),
        "some components need others that you removed: {}. Keep what they need, or remove them too",
        broken.join("; ")
    );
    let read = |file: &str| {
        fs::read_to_string(staging.path().join(file))
            .with_context(|| format!("could not read {file}"))
    };
    let setup = manifest::drop_removed_files(&read(SETUP)?, is_removed)?;
    let presentations = read(PRESENTATIONS)?;

    fs::rename(staging.path(), &output)
        .with_context(|| format!("could not create {}", output.display()))?;
    let prepared = Prepared::new(
        output,
        extracted.files,
        extracted.bytes,
        setup,
        presentations,
    )?;
    prepared.configure(InstallerOptions::default())?;
    Ok(prepared)
}

impl Prepared {
    /// Opens a folder prepared before, keeping the installer options it has.
    pub fn open(directory: &Path) -> Result<Self> {
        let directory = std::path::absolute(directory)?;
        if [BACKUP, OLD_BACKUP]
            .iter()
            .any(|name| directory.join(name).exists())
        {
            // Another copy of the program may be installing those files now.
            let _turn = Turn::take().context(BUSY)?;
            restore_originals(&directory)?;
        }
        let read = |file: &str| {
            fs::read_to_string(directory.join(file))
                .with_context(|| format!("could not read {file}"))
        };
        let (setup, presentations) = (read(SETUP)?, read(PRESENTATIONS)?);
        Self::new(directory, 0, 0, setup, presentations)
    }

    fn new(
        directory: PathBuf,
        files: u64,
        bytes: u64,
        setup: String,
        presentations: String,
    ) -> Result<Self> {
        let originals = driver_originals(&directory)?;
        let models = all_models(&originals);
        Ok(Self {
            directory,
            files,
            bytes,
            models,
            setup,
            presentations,
            originals,
        })
    }

    #[cfg(test)]
    pub fn sample(device_id: &str) -> Self {
        Self {
            directory: r"C:\JustTheDriver-drivers\driver-slim".into(),
            files: 495,
            bytes: 3_163_000_000,
            models: vec![Model {
                device_id: device_id.into(),
                name: "NVIDIA GeForce RTX 4070 SUPER".into(),
                subsystem: String::new(),
                inf: "nv_dispi.inf".into(),
            }],
            setup: "<setup><properties></properties></setup>".into(),
            presentations: String::new(),
            originals: Vec::new(),
        }
    }

    /// Leaves the folder ready to be installed somewhere else with the same result.
    pub fn save(&self, choices: &Choices) -> Result<()> {
        self.configure(choices.options)?;
        choices.save(&self.directory)
    }

    /// Can be repeated with other options.
    pub fn configure(&self, options: InstallerOptions) -> Result<()> {
        let setup = manifest::set_options(&self.setup, options)?;
        let presentations = if options.quiet {
            &manifest::patch_presentations(&self.presentations)?
        } else {
            &self.presentations
        };
        for (file, text) in [(SETUP, &setup), (PRESENTATIONS, presentations)] {
            fs::write(self.directory.join(file), text)
                .with_context(|| format!("could not modify {file}"))?;
        }
        Ok(())
    }

    /// Its files have different names, so they fit in one folder.
    fn back_up(&self, backup: &Path) -> Result<()> {
        if backup.exists() {
            return Ok(());
        }
        storage::remove_stale(&self.directory, SystemTime::now());
        // With the final name only when it is complete.
        let staging = tempfile::Builder::new()
            .prefix(crate::storage::UNFINISHED)
            .tempdir_in(&self.directory)?;
        for (path, data) in &self.originals {
            fs::write(staging.path().join(file_name(path)), data)?;
        }
        Ok(fs::rename(staging.path(), backup)?)
    }

    /// Whether this is the content of a file that the changes to the driver left different.
    pub fn has_modified(&self, content: &[u8]) -> Result<bool> {
        for (path, original) in &self.originals {
            if original != content && fs::read(path)? == content {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Applies the changes to the original driver and signs it. Returns its signature, if it has a
    /// new one.
    pub fn modify_driver(&self, options: &DriverOptions) -> Result<Option<Signed>> {
        for (path, data) in &self.originals {
            fs::write(path, data)
                .with_context(|| format!("could not restore {}", path.display()))?;
        }
        let backup = self.directory.join(BACKUP);
        if !options.modifies() {
            remove_backup(&self.directory)?;
            return Ok(None);
        }
        self.back_up(&backup)?;
        let hardware = match &options.hardware {
            Some(hardware) => Some((hardware, inf::template(&self.models, hardware)?)),
            None => None,
        };
        for (path, data) in self.originals.iter().filter(|(path, _)| is_inf(path)) {
            let mut text = decode(data);
            if options.without_telemetry {
                text = inf::disable_telemetry(&text);
            }
            if let Some((hardware, template)) = hardware
                && file_name(path) == template.inf
            {
                text = inf::add_hardware(&text, hardware);
            }
            fs::write(path, encode(&text))?;
        }
        if let Some((hardware, _)) = hardware {
            let path = self.directory.join(DEVICES);
            let mut list = fs::read(&path)?;
            let id = hardware.device_id.to_ascii_uppercase();
            list.extend(format!("\r\n\tDEV_{id} \"JustTheDriver\"\r\n").bytes());
            fs::write(&path, list)?;
        }
        let catalog = self.directory.join(CATALOG);
        let driver = self.directory.join(DRIVER);
        resign::rebuild(&driver, &catalog, options.keep_signatures).map(Some)
    }
}

/// Undoes the changes of an installation that was cut short.
fn restore_originals(directory: &Path) -> Result<()> {
    let backup = directory.join(BACKUP);
    if backup.exists() {
        // The backup says what to restore, because the driver may have lost a file.
        for entry in fs::read_dir(&backup)? {
            let original = entry?.path();
            let name = file_name(&original);
            let path = if name.eq_ignore_ascii_case(DEVICES) {
                directory.join(DEVICES)
            } else {
                directory.join(DRIVER).join(name)
            };
            fs::copy(original, &path)
                .with_context(|| format!("could not restore {}", path.display()))?;
        }
    }
    remove_backup(directory)
}

/// It gets another name first, so that an incomplete one is never restored.
fn remove_backup(directory: &Path) -> Result<()> {
    let [backup, old] = [BACKUP, OLD_BACKUP].map(|name| directory.join(name));
    if old.exists() {
        fs::remove_dir_all(&old)?;
    }
    if backup.exists() {
        fs::rename(&backup, &old)?;
        fs::remove_dir_all(&old)?;
    }
    Ok(())
}

fn driver_originals(directory: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut paths = vec![directory.join(CATALOG), directory.join(DEVICES)];
    for entry in fs::read_dir(directory.join(DRIVER))? {
        let path = entry?.path();
        if is_inf(&path) {
            paths.push(path);
        }
    }
    paths
        .into_iter()
        .map(|path| {
            let data =
                fs::read(&path).with_context(|| format!("could not read {}", path.display()))?;
            Ok((path, data))
        })
        .collect()
}

fn all_models(originals: &[(PathBuf, Vec<u8>)]) -> Vec<Model> {
    let mut models: Vec<Model> = originals
        .iter()
        .filter(|(path, _)| is_inf(path))
        .flat_map(|(path, data)| inf::models(&decode(data), &file_name(path)))
        .collect();
    models.sort();
    models
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn is_inf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("inf"))
}

/// One character per byte, so the parts that are not edited stay identical in any encoding.
fn decode(data: &[u8]) -> String {
    data.iter().map(|&byte| char::from(byte)).collect()
}

fn encode(text: &str) -> Vec<u8> {
    text.chars().map(|character| character as u8).collect()
}

/// Whether the folder has a driver for the card, or adds it when it is installed.
pub fn supports_device(directory: &Path, driver: &DriverOptions, device_id: &str) -> Result<bool> {
    let added = driver.hardware.as_ref();
    if added.is_some_and(|hardware| hardware.device_id.eq_ignore_ascii_case(device_id)) {
        return Ok(true);
    }
    let list =
        fs::read(directory.join(DEVICES)).context("could not read the list of supported cards")?;
    Ok(String::from_utf8_lossy(&list).contains(&format!("DEV_{device_id}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{choices, resign::testing::is_covered};

    fn prepared(directory: &Path) -> Prepared {
        let originals = driver_originals(directory).unwrap();
        Prepared {
            directory: directory.to_owned(),
            models: all_models(&originals),
            originals,
            ..Prepared::sample("2783")
        }
    }

    fn options() -> DriverOptions {
        DriverOptions {
            without_telemetry: true,
            hardware: Some(Hardware {
                device_id: "ABCD".into(),
                like: "2783".into(),
                inf: String::new(),
                name: "Test card".into(),
            }),
            keep_signatures: false,
        }
    }

    #[test]
    fn a_copy_of_the_folder_installs_the_same() {
        let place = tempfile::tempdir().unwrap();
        let [source, copy] = ["source", "copy"].map(|name| place.path().join(name));
        let files = [
            (SETUP, "<setup><properties></properties></setup>"),
            (PRESENTATIONS, "<p/>"),
            (CATALOG, "original"),
            (DEVICES, "DEV_2783"),
        ];
        for (file, text) in files {
            let path = source.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let choices = Choices {
            options: InstallerOptions {
                quiet: true,
                unattended: true,
                ..Default::default()
            },
            driver: options(),
            control_panel: true,
            ..Default::default()
        };
        Prepared::open(&source).unwrap().save(&choices).unwrap();

        for file in files.map(|(file, _)| file).iter().chain([&choices::FILE]) {
            fs::create_dir_all(copy.join(file).parent().unwrap()).unwrap();
            fs::copy(source.join(file), copy.join(file)).unwrap();
        }
        let copied = Prepared::open(&copy).unwrap();
        assert_eq!(Choices::load(&copy).unwrap(), Some(choices));
        assert!(copied.setup.contains("ProgressOnly"));
    }

    #[test]
    fn modifies_signs_and_restores_the_driver() {
        let folder = tempfile::tempdir().unwrap();
        let directory = folder.path();
        let inf = "%A% = S1, PCI\\VEN_10DE&DEV_2783\r\nNvSupportTelemetry = 1\r\n\
                   [Strings]\r\nA = \"Card\"\r\n";
        let main = directory.join(DRIVER).join("nv_dispi.inf");
        fs::create_dir(directory.join(DRIVER)).unwrap();
        fs::write(&main, inf).unwrap();
        fs::write(directory.join(DRIVER).join("other.inf"), "untouched").unwrap();
        fs::write(directory.join(CATALOG), "original").unwrap();
        fs::write(directory.join(DEVICES), "DEV_2783").unwrap();
        let prepared = prepared(directory);

        let listed = || supports_device(directory, &DriverOptions::default(), "ABCD").unwrap();
        assert!(!listed());
        assert!(supports_device(directory, &options(), "abcd").unwrap());
        // Left by a cut two days ago, while the original files were copied.
        let cut = directory.join(format!("{}cut", storage::UNFINISHED));
        let two_days = std::time::Duration::from_secs(48 * 60 * 60);
        fs::File::create(&cut)
            .and_then(|file| file.set_modified(SystemTime::now() - two_days))
            .unwrap();
        // Repeating it must start again from the original files.
        for _ in 0..2 {
            let catalog = prepared.modify_driver(&options()).unwrap().unwrap().catalog;
            assert!(is_covered(&catalog, &main));
            assert!(listed());
        }
        assert!(!cut.exists());
        // Windows may keep another file of the original driver in use.
        assert!(prepared.has_modified(&fs::read(&main).unwrap()).unwrap());
        assert!(!prepared.has_modified(inf.as_bytes()).unwrap());
        assert!(!prepared.has_modified(b"untouched").unwrap());
        // As if the computer had turned off while it wrote the catalog, and later while it deleted
        // the backup.
        fs::remove_file(directory.join(CATALOG)).unwrap();
        restore_originals(directory).unwrap();
        assert_eq!(fs::read_to_string(&main).unwrap(), inf);
        assert_eq!(fs::read(directory.join(CATALOG)).unwrap(), b"original");
        assert!(!directory.join(BACKUP).exists());
        fs::create_dir(directory.join(OLD_BACKUP)).unwrap();
        restore_originals(directory).unwrap();
        assert!(!directory.join(OLD_BACKUP).exists());

        prepared.modify_driver(&options()).unwrap();
        let untouched = prepared.modify_driver(&DriverOptions::default()).unwrap();
        assert!(untouched.is_none());
        assert!(!directory.join(BACKUP).exists());
        assert_eq!(fs::read_to_string(&main).unwrap(), inf);
        assert_eq!(fs::read(directory.join(CATALOG)).unwrap(), b"original");
        assert!(!listed());
    }

    #[test]
    #[ignore = "signs the trimmed package in JUSTTHEDRIVER_PACKAGE and then restores it"]
    fn signs_a_real_driver() {
        let directory = PathBuf::from(std::env::var_os("JUSTTHEDRIVER_PACKAGE").unwrap());
        let prepared = prepared(&directory);
        let driver = directory.join(DRIVER);
        for keep_signatures in [false, true] {
            let options = DriverOptions {
                keep_signatures,
                ..options()
            };
            let catalog = prepared.modify_driver(&options).unwrap().unwrap().catalog;
            assert!(is_covered(&catalog, &driver.join("nv_dispi.inf")));
            assert_eq!(
                is_covered(&catalog, &driver.join("nvlddmkm.sys")),
                !keep_signatures
            );
        }
        prepared.modify_driver(&DriverOptions::default()).unwrap();
    }
}
