//! One `.exe` with this program, a prepared folder and its choices.
//!
//! The file is the program, a 7z archive and a trailer: its description in JSON, the length of that
//! text and a mark. The header of the program has the same mark, to notice a file without its end.

use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use sevenz_rust2::{
    ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, SourceReader,
    encoder_options::{EncoderOptions, Lzma2Options},
};
use windows_sys::Win32::{
    Foundation::TRUE,
    System::Console::{
        ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, GetConsoleProcessList,
        SetConsoleCtrlHandler,
    },
    UI::WindowsAndMessaging::SW_SHOWNORMAL,
};

use crate::{
    archive::{self, Embedded, Package},
    choices::Choices,
    console::{self, Ask},
    install::{self, BUSY, Turn},
    progress::Progress,
    slim::Prepared,
    storage,
};

pub const PERSONAL_USE: &str =
    "For your own computers: the NVIDIA license does not allow sharing this file.";
const DAMAGED: &str = "this installer is damaged; copy it again";
const MARK: &[u8; 8] = b"JTDRIV01";
/// Bytes that Windows reserves and does not use in the header of a program.
const HEADER_MARK: u64 = 0x28;
const MAX_DESCRIPTION: u32 = 4096;
/// Windows does not open larger programs.
const MAX_BYTES: u64 = u32::MAX as u64;
const LEVEL: u32 = 3;
const CHUNK_BYTES: u64 = 32 << 20;
const MAX_THREADS: usize = 8;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Description {
    /// Where the archive starts.
    start: u64,
    /// Size of the files once extracted.
    bytes: u64,
    version: String,
}

pub fn file_name(prepared: &Prepared) -> Result<String> {
    let version = install::package_version(&prepared.directory)?;
    Ok(format!("JustTheDriver_NVIDIA_{version}_Setup.exe"))
}

/// Joins the running program with a folder that already has its choices saved.
pub fn build(prepared: &Prepared, target: &Path, progress: &Progress) -> Result<()> {
    let program = std::env::current_exe()?;
    build_with(&program, &prepared.directory, target, progress)
}

fn build_with(program: &Path, folder: &Path, target: &Path, progress: &Progress) -> Result<()> {
    let target = std::path::absolute(target)?;
    ensure!(
        !storage::is_inside(&target, folder)?,
        "choose a place outside the folder of the driver"
    );
    let parent = target.parent().context("the output folder is not valid")?;
    let files = storage::list_files(folder)?;
    let bytes: u64 = files.iter().map(|(_, size)| size).sum();
    // The compressed size is not known yet, but it is never larger than this.
    storage::ensure_space(parent, bytes.min(MAX_BYTES))?;

    let mut output = tempfile::Builder::new()
        .prefix(".justthedriver-")
        .tempfile_in(parent)?;
    let start = io::copy(&mut File::open(program)?, output.as_file_mut())?;
    output.seek(SeekFrom::Start(HEADER_MARK))?;
    output.write_all(MARK)?;
    progress.start("Building the installer", bytes);
    let mut writer = ArchiveWriter::new(Embedded {
        inner: output.as_file_mut(),
        base: start,
    })?;
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let options = Lzma2Options::from_level_mt(LEVEL, threads.min(MAX_THREADS) as u32, CHUNK_BYTES);
    writer.set_content_methods(vec![
        EncoderConfiguration::new(EncoderMethod::LZMA2)
            .with_options(EncoderOptions::Lzma2(options)),
    ]);
    let (full, empty): (Vec<_>, Vec<_>) = files.iter().partition(|(_, size)| *size > 0);
    let entry = |file: &Path| ArchiveEntry::new_file(&file.to_string_lossy().replace('\\', "/"));
    let entries = full.iter().map(|(file, _)| entry(file)).collect();
    let sources = full
        .iter()
        .map(|(file, _)| SourceReader::new(Source::new(folder.join(file), progress)))
        .collect();
    writer
        .push_archive_entries(entries, sources)
        .map_err(|error| match error {
            // Its own text is only a list of files, not the one that failed.
            sevenz_rust2::Error::Io(error, _) => error.into(),
            other => anyhow::Error::from(other),
        })
        .context("could not write the installer")?;
    for (file, _) in empty {
        writer.push_archive_entry::<File>(entry(file), None)?;
    }
    writer.finish()?;

    let description = serde_json::to_vec(&Description {
        start,
        bytes,
        version: install::package_version(folder)?,
    })?;
    let file = output.as_file_mut();
    file.seek(SeekFrom::End(0))?;
    file.write_all(&description)?;
    file.write_all(&(description.len() as u32).to_le_bytes())?;
    file.write_all(MARK)?;
    ensure!(
        file.stream_position()? < MAX_BYTES,
        "the installer would be larger than 4 GB, which Windows does not open; keep fewer components"
    );
    output
        .persist(&target)
        .with_context(|| format!("could not save {}", target.display()))?;
    Ok(())
}

/// Opens each file only when its turn comes.
struct Source<'a> {
    path: PathBuf,
    file: Option<File>,
    progress: &'a Progress,
}

impl<'a> Source<'a> {
    fn new(path: PathBuf, progress: &'a Progress) -> Self {
        Self {
            path,
            file: None,
            progress,
        }
    }

    fn failure(&self, error: &io::Error) -> io::Error {
        let text = format!("could not read {}: {error}", self.path.display());
        io::Error::new(error.kind(), text)
    }
}

impl Read for Source<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.progress.check()?;
        if self.file.is_none() {
            let name = self.path.file_name().unwrap_or_default();
            self.progress.detail(&name.to_string_lossy());
            self.file = Some(File::open(&self.path).map_err(|error| self.failure(&error))?);
        }
        let count = self
            .file
            .as_mut()
            .map_or(Ok(0), |file| file.read(buffer))
            .map_err(|error| self.failure(&error))?;
        self.progress.advance(count as u64);
        if count == 0 {
            self.file = None;
        }
        Ok(count)
    }
}

/// Reads the description at the end of a file, if it is one of these installers.
fn describe(path: &Path) -> Result<Option<Description>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let tail = MARK.len() as u64 + 4;
    if size < tail {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(size - tail))?;
    let mut length = [0; 4];
    let mut mark = [0; MARK.len()];
    file.read_exact(&mut length)?;
    file.read_exact(&mut mark)?;
    if mark != *MARK {
        file.seek(SeekFrom::Start(HEADER_MARK))?;
        file.read_exact(&mut mark)?;
        ensure!(mark != *MARK, DAMAGED);
        return Ok(None);
    }
    let length = u32::from_le_bytes(length);
    ensure!(
        length <= MAX_DESCRIPTION && u64::from(length) + tail <= size,
        DAMAGED
    );
    file.seek(SeekFrom::Start(size - tail - u64::from(length)))?;
    let mut text = vec![0; length as usize];
    file.read_exact(&mut text)?;
    let description: Description = serde_json::from_slice(&text).context(DAMAGED)?;
    ensure!(description.start < size, DAMAGED);
    Ok(Some(description))
}

/// Installs the driver that this program carries. Returns `None` if it carries nothing.
pub fn run() -> Option<ExitCode> {
    let program = std::env::current_exe().ok()?;
    let _ = describe(&program).transpose()?;
    // Another program could replace the file while this one asks, so it is read again.
    let lock = archive::lock(&program).context("another program is using this file");
    let description = match &lock {
        Ok(_) => describe(&program).and_then(|found| found.context(DAMAGED)),
        Err(error) => Err(anyhow!("{error:#}")),
    };
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let yes = arguments == ["-y"];
    // The window version starts without a console. Both fail if there is one already. The terminal
    // does not wait for that version and reads what is typed, so it is only used without questions.
    if yes && unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0 {
        // Ctrl+C there is for the next command, not to stop the installation halfway.
        unsafe { SetConsoleCtrlHandler(None, TRUE) };
    } else {
        unsafe { AllocConsole() };
    }
    // Alone in it, the console closes with this program and nobody could read the result.
    let alone = unsafe { GetConsoleProcessList([0; 2].as_mut_ptr(), 2) == 1 };
    let result = description.and_then(|description| {
        if !yes && !arguments.is_empty() {
            bail!("the only option is -y, which installs without questions");
        }
        if !install::is_administrator() {
            let folder = program.parent().context("invalid folder")?;
            let arguments = if yes { "-y" } else { "" };
            let code = install::run_elevated(&program, arguments, folder, SW_SHOWNORMAL)?;
            ensure!(code == 0, "the installation was not completed");
            return Ok(());
        }
        install_bundle(&program, &description, yes)
    });
    if let Err(error) = &result {
        eprintln!("Error: {error:#}");
    }
    if alone && !yes {
        println!("Press Enter to close this window.");
        let _ = io::stdin().read_line(&mut String::new());
    }
    Some(if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn install_bundle(program: &Path, description: &Description, yes: bool) -> Result<()> {
    println!(
        "NVIDIA driver {}, prepared with JustTheDriver",
        description.version
    );
    println!("{PERSONAL_USE}");
    let _turn = Turn::named(r"Global\JustTheDriver-setup").context(BUSY)?;
    if let Err(error) = install::recover() {
        println!("Warning: {error:#}");
    }
    // Only administrators can change this place, unlike the temporary folders. With a fixed name,
    // the next run deletes what was left if someone closed the console.
    let programs = std::env::var_os("ProgramFiles").context("missing variable ProgramFiles")?;
    let place = Path::new(&programs).join("JustTheDriver-setup");
    let old = place.with_extension("old");
    if old.exists() {
        fs::remove_dir_all(&old)?;
    }
    if place.exists() {
        // Windows refuses this while something uses a file inside, before any is deleted.
        fs::rename(&place, &old).context("the NVIDIA installer is still open; close it")?;
        fs::remove_dir_all(&old)?;
    }
    let place = tempfile::Builder::new()
        .prefix(&place)
        .rand_bytes(0)
        .tempdir()?;
    let prepared = extract(program, description, place.path(), &Progress::console())?;
    let mut choices = console::saved(&prepared.directory)?;
    let ask = if yes {
        without_questions(&mut choices);
        Ask::Nothing
    } else if choices.need_trust(&Choices::default()) {
        Ask::Trust
    } else {
        Ask::Install
    };
    console::install(&prepared, &choices, ask)
}

/// The restart only counts if it was chosen for an unattended installation.
fn without_questions(choices: &mut Choices) {
    choices.options.restart = choices.options.restarts();
    choices.options.unattended = true;
}

fn extract(
    file: &Path,
    description: &Description,
    folder: &Path,
    progress: &Progress,
) -> Result<Prepared> {
    storage::ensure_space(folder, description.bytes)?;
    let package = Package::open_at(file, description.start)?;
    package.extract(folder, |_| false, progress)?;
    Prepared::open(folder)
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

    fn folder(place: &Path) -> PathBuf {
        let folder = place.join("driver-slim");
        for (file, text) in [
            ("setup.cfg", "<setup><properties></properties></setup>"),
            ("NVI2/presentations.cfg", "<p/>"),
            (
                "Display.Driver/nv_dispi.inf",
                "DriverVer = 11/28/2026, 32.0.16.2147",
            ),
            ("Display.Driver/NV_DISP.CAT", "catalog"),
            ("Display.Driver/empty.bin", ""),
            ("ListDevices.txt", "DEV_2783"),
        ] {
            let path = folder.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        folder
    }

    #[test]
    fn carries_the_folder_and_its_choices() {
        let place = tempfile::tempdir().unwrap();
        let source = folder(place.path());
        let choices = Choices {
            control_panel: true,
            ..Default::default()
        };
        choices.save(&source).unwrap();
        // The program has inside the mark of a 7z file, because it looks for it in the packages.
        let program = place.path().join("program.exe");
        fs::write(
            &program,
            b"MZ 7z\xBC\xAF\x27\x1C\x00 and the rest of a program that is long enough",
        )
        .unwrap();
        let target = place.path().join("Setup.exe");
        assert!(describe(&program).unwrap().is_none());

        build_with(&program, &source, &target, &Progress::default()).unwrap();
        let description = describe(&target).unwrap().unwrap();
        assert_eq!(description.version, "621.47");
        let cut = place.path().join("cut.exe");
        let data = fs::read(&target).unwrap();
        fs::write(&cut, &data[..data.len() - 1]).unwrap();
        assert!(describe(&cut).is_err());
        let output = place.path().join("output");
        fs::create_dir(&output).unwrap();
        let prepared = extract(&target, &description, &output, &Progress::default()).unwrap();
        assert_eq!(
            file_name(&prepared).unwrap(),
            "JustTheDriver_NVIDIA_621.47_Setup.exe"
        );
        let files = storage::list_files(&source).unwrap();
        assert_eq!(storage::list_files(&output).unwrap(), files);
        for (file, _) in files {
            let read = |folder: &Path| fs::read(folder.join(&file)).unwrap();
            assert_eq!(read(&source), read(&output), "{}", file.display());
        }
        assert_eq!(Choices::load(&output).unwrap(), Some(choices));
    }

    #[test]
    fn restarts_without_questions_only_if_it_was_chosen() {
        for (unattended, expected) in [(true, true), (false, false)] {
            let mut choices = Choices::default();
            choices.options.unattended = unattended;
            choices.options.restart = true;
            without_questions(&mut choices);
            assert!(choices.options.unattended);
            assert_eq!(choices.options.restarts(), expected);
        }
    }

    #[test]
    #[ignore = "extracts the installer in JUSTTHEDRIVER_BUNDLE and compares it with JUSTTHEDRIVER_PACKAGE"]
    fn reads_a_real_installer() {
        let path = |name| PathBuf::from(std::env::var_os(name).unwrap());
        let (installer, package) = (path("JUSTTHEDRIVER_BUNDLE"), path("JUSTTHEDRIVER_PACKAGE"));
        let description = describe(&installer).unwrap().unwrap();
        let output = tempfile::tempdir().unwrap();
        extract(
            &installer,
            &description,
            output.path(),
            &Progress::default(),
        )
        .unwrap();
        let files = storage::list_files(&package).unwrap();
        assert_eq!(storage::list_files(output.path()).unwrap(), files);
        for (file, _) in files {
            let read = |folder: &Path| fs::read(folder.join(&file)).unwrap();
            assert!(read(&package) == read(output.path()), "{}", file.display());
        }
    }

    #[test]
    fn a_damaged_installer_is_an_error() {
        let place = tempfile::tempdir().unwrap();
        let file = place.path().join("Setup.exe");
        for (text, length) in [("{}", 2), ("{}", 500), ("not json", 8), ("", u32::MAX)] {
            let mut data = b"program".to_vec();
            data.extend(text.bytes());
            data.extend(length.to_le_bytes());
            data.extend(MARK);
            fs::write(&file, data).unwrap();
            assert!(describe(&file).is_err(), "{text} {length}");
        }
    }

    #[test]
    fn does_not_pack_itself() {
        let place = tempfile::tempdir().unwrap();
        let source = folder(place.path());
        let target = place.path().join("DRIVER-SLIM/Setup.exe");
        let program = source.join("setup.cfg");
        assert!(build_with(&program, &source, &target, &Progress::default()).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn says_which_file_could_not_be_read() {
        let place = tempfile::tempdir().unwrap();
        let source = folder(place.path());
        let locked = source.join("ListDevices.txt");
        let _lock = File::options()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();
        let program = source.join("setup.cfg");
        let target = place.path().join("Setup.exe");
        let error = build_with(&program, &source, &target, &Progress::default()).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("ListDevices.txt"), "{text}");
        assert!(!text.contains("nv_dispi.inf"), "{text}");
    }

    #[test]
    fn leaves_nothing_when_it_is_cancelled() {
        let place = tempfile::tempdir().unwrap();
        let source = folder(place.path());
        let output = place.path().join("output");
        fs::create_dir(&output).unwrap();
        let progress = Progress::default();
        progress.cancel();
        let program = source.join("setup.cfg");
        assert!(build_with(&program, &source, &output.join("a.exe"), &progress).is_err());
        assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
    }
}
