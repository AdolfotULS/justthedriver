use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
    thread,
};

use anyhow::{Context, Result, bail, ensure};
use sevenz_rust2::{Archive, ArchiveEntry, BlockDecoder, Password};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use crate::{progress::Progress, signature};

const SEVEN_ZIP_MAGIC: &[u8] = b"7z\xBC\xAF\x27\x1C\x00";
const MAX_STUB_BYTES: u64 = 16 << 20;
const DECODER_THREADS: u32 = 4;

/// A 7z archive that starts at some point of a file.
pub struct Embedded<R> {
    pub inner: R,
    pub base: u64,
}

impl<R: Read> Read for Embedded<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buffer)
    }
}

impl<W: Write> Write for Embedded<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.inner.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<R: Seek> Seek for Embedded<R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let position = match position {
            SeekFrom::Start(offset) => SeekFrom::Start(offset + self.base),
            other => other,
        };
        self.inner
            .seek(position)?
            .checked_sub(self.base)
            .ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }
}

#[derive(Default)]
pub struct FolderSize {
    pub files: u64,
    pub bytes: u64,
}

pub struct PackageManifest {
    pub folder: String,
    pub text: String,
}

#[derive(Default)]
pub struct Extracted {
    pub files: u64,
    pub bytes: u64,
    pub manifests: Vec<PackageManifest>,
}

pub struct Package {
    path: PathBuf,
    base: u64,
    archive: Archive,
    /// Stops other programs from replacing the file once its signature is checked.
    _lock: File,
}

impl Package {
    pub fn open_signed(path: &Path) -> Result<Self> {
        let lock = lock(path)?;
        signature::verify_nvidia(path)?;
        Self::read(path, lock)
    }

    fn read(path: &Path, lock: File) -> Result<Self> {
        let file = File::open(path)?;
        let mut stub = Vec::new();
        (&file).take(MAX_STUB_BYTES).read_to_end(&mut stub)?;
        let base = stub
            .windows(SEVEN_ZIP_MAGIC.len())
            .position(|window| window == SEVEN_ZIP_MAGIC)
            .context("the file does not look like an NVIDIA driver package")?
            as u64;
        Self::read_at(path, lock, base)
    }

    /// Opens an archive of a known place, without checking who signed the file.
    pub fn open_at(path: &Path, base: u64) -> Result<Self> {
        Self::read_at(path, lock(path)?, base)
    }

    fn read_at(path: &Path, lock: File, base: u64) -> Result<Self> {
        let mut source = Embedded {
            inner: BufReader::new(File::open(path)?),
            base,
        };
        source.seek(SeekFrom::Start(0))?;
        let archive = Archive::read(&mut source, &Password::empty())
            .context("could not read the package index")?;
        Ok(Self {
            path: path.to_owned(),
            base,
            archive,
            _lock: lock,
        })
    }

    pub fn folders(&self) -> BTreeMap<String, FolderSize> {
        let mut folders = BTreeMap::<String, FolderSize>::new();
        for entry in self
            .archive
            .files
            .iter()
            .filter(|entry| !entry.is_directory)
        {
            if let Some(folder) = top_folder(&entry.name) {
                let size = folders.entry(folder.to_owned()).or_default();
                size.files += 1;
                size.bytes += entry.size;
            }
        }
        folders
    }

    /// Bytes of the files that are kept.
    pub fn size(&self, is_removed: impl Fn(&str) -> bool) -> u64 {
        let kept = |entry: &&ArchiveEntry| !is_removed(&entry.name);
        let files = self.archive.files.iter().filter(kept);
        files.map(|entry| entry.size).sum()
    }

    pub fn extract(
        &self,
        target: &Path,
        is_removed: impl Fn(&str) -> bool + Sync,
        progress: &Progress,
    ) -> Result<Extracted> {
        for entry in &self.archive.files {
            safe_relative_path(&entry.name)?;
        }
        let total = self.archive.files.iter().map(|entry| entry.size).sum();
        progress.start("Copying installer files", total);
        let is_removed = &is_removed;
        let blocks = thread::scope(|scope| {
            let workers: Vec<_> = (0..self.archive.blocks.len())
                .map(|block| {
                    scope.spawn(move || self.extract_block(block, target, is_removed, progress))
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .unwrap_or_else(|_| bail!("an extraction thread failed"))
                })
                .collect::<Result<Vec<_>>>()
        })?;
        let mut total = Extracted::default();
        for block in blocks {
            total.files += block.files;
            total.bytes += block.bytes;
            total.manifests.extend(block.manifests);
        }
        for entry in self
            .archive
            .files
            .iter()
            .filter(|e| !e.has_stream && !e.is_directory)
        {
            if !is_removed(&entry.name) {
                create_file(target, &entry.name)?;
                total.files += 1;
            }
        }
        Ok(total)
    }

    fn extract_block(
        &self,
        block: usize,
        target: &Path,
        is_removed: &(impl Fn(&str) -> bool + Sync),
        progress: &Progress,
    ) -> Result<Extracted> {
        let file = BufReader::with_capacity(1 << 20, File::open(&self.path)?);
        let mut source = Embedded {
            inner: file,
            base: self.base,
        };
        source.seek(SeekFrom::Start(0))?;
        let password = Password::empty();
        let mut extracted = Extracted::default();
        let mut write_entry = |entry: &ArchiveEntry, data: &mut dyn Read| -> io::Result<()> {
            let folder = top_folder(&entry.name);
            let removed = is_removed(&entry.name);
            let mut manifest = Vec::new();
            let mut chained;
            let data: &mut dyn Read = match folder {
                Some(_) if is_package_manifest(&entry.name) => {
                    data.read_to_end(&mut manifest)?;
                    chained = manifest.as_slice();
                    &mut chained
                }
                _ => data,
            };
            // Solid blocks must be read in full even when the file is discarded.
            progress.detail(folder.unwrap_or(&entry.name));
            if removed {
                progress.copy(data, &mut io::sink())?;
            } else {
                extracted.bytes += progress.copy(data, &mut create_file(target, &entry.name)?)?;
                extracted.files += 1;
            }
            if let (Some(folder), false) = (folder, manifest.is_empty()) {
                extracted.manifests.push(PackageManifest {
                    folder: folder.to_owned(),
                    text: String::from_utf8(manifest).map_err(io::Error::other)?,
                });
            }
            Ok(())
        };
        BlockDecoder::new(
            DECODER_THREADS,
            block,
            &self.archive,
            &password,
            &mut source,
        )
        .for_each_entries(&mut |entry, data| {
            if entry.has_stream && !entry.is_directory {
                write_entry(entry, data)?;
            }
            Ok(true)
        })
        .context(
            "the package is damaged or the disk could not be written; check the free space, \
             or get the file again",
        )?;
        Ok(extracted)
    }
}

/// Nobody can change, rename or delete the file while this is open.
pub fn lock(path: &Path) -> Result<File> {
    File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .with_context(|| format!("could not open {}", path.display()))
}

fn is_package_manifest(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".nvi") && name.split(['/', '\\']).count() == 2
}

fn top_folder(name: &str) -> Option<&str> {
    name.split_once(['/', '\\']).map(|(folder, _)| folder)
}

fn safe_relative_path(name: &str) -> Result<PathBuf> {
    let path = PathBuf::from(name);
    let safe = !name.contains(':')
        && path.components().next().is_some()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    ensure!(safe, "the package contains an unsafe path: {name}");
    Ok(path)
}

fn create_file(target: &Path, name: &str) -> io::Result<File> {
    let path = target.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    File::create(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_paths_that_escape_the_target() {
        for name in ["../a", r"..\a", r"C:\a", "/a", r"a\..\..\b", "a:stream", ""] {
            assert!(safe_relative_path(name).is_err(), "{name}");
        }
        assert!(safe_relative_path("NVI2/NVI2.dll").is_ok());
    }

    #[test]
    fn identifies_top_folder_and_manifests() {
        assert_eq!(top_folder("NvApp/CEF/a.dll"), Some("NvApp"));
        assert_eq!(top_folder("setup.cfg"), None);
        assert!(is_package_manifest("NvApp/NvApp.nvi"));
        assert!(!is_package_manifest("NvApp/sub/other.nvi"));
    }

    #[test]
    fn rejects_files_without_an_archive() {
        let path = std::env::current_dir().unwrap().join("Cargo.toml");
        assert!(Package::read(&path, lock(&path).unwrap()).is_err());
        assert!(Package::open_signed(&path).is_err());
    }
}
