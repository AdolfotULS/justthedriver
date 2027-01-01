use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    ptr::null_mut,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, ensure};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

use crate::{progress::Progress, signature::wide};

/// Copies a prepared folder. The target must not exist, or be empty. If the copy does not finish,
/// nothing is left.
pub fn copy_folder(source: &Path, target: &Path, progress: &Progress) -> Result<()> {
    let source = std::path::absolute(source)?;
    let target = std::path::absolute(target)?;
    ensure!(
        !is_inside(&target, &source)?,
        "choose a place outside the folder that is copied"
    );
    let is_free =
        !target.exists() || fs::read_dir(&target).is_ok_and(|mut entries| entries.next().is_none());
    ensure!(
        is_free,
        "{} already exists and is not empty; choose another place",
        target.display()
    );
    let parent = target.parent().context("the output folder is not valid")?;
    fs::create_dir_all(parent)?;
    let files = list_files(&source)?;
    let bytes = files.iter().map(|(_, size)| size).sum();
    remove_stale(parent, SystemTime::now());
    ensure_space(parent, bytes)?;

    let staging = tempfile::Builder::new()
        .prefix(".justthedriver-")
        .tempdir_in(parent)?;
    progress.start("Copying the folder", bytes);
    for (file, _) in &files {
        progress.detail(&file.to_string_lossy());
        let output = staging.path().join(file);
        if let Some(folder) = output.parent() {
            fs::create_dir_all(folder)?;
        }
        File::open(source.join(file))
            .and_then(|mut input| progress.copy(&mut input, &mut File::create(&output)?))
            .with_context(|| format!("could not copy {}", file.display()))?;
    }
    if target.exists() {
        fs::remove_dir(&target)?;
    }
    fs::rename(staging.path(), &target)
        .with_context(|| format!("could not create {}", target.display()))
}

/// Compares the real places, whatever the letter case or the links in the paths. The path may not
/// exist yet.
pub fn is_inside(path: &Path, folder: &Path) -> Result<bool> {
    let folder =
        fs::canonicalize(folder).with_context(|| format!("could not read {}", folder.display()))?;
    let existing = path
        .ancestors()
        .find_map(|place| fs::canonicalize(place).ok());
    Ok(existing.is_some_and(|place| place.starts_with(folder)))
}

/// Every finished file with its size, by its path inside the folder and in a fixed order.
pub fn list_files(folder: &Path) -> Result<Vec<(PathBuf, u64)>> {
    let mut files = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(inside) = pending.pop() {
        let entries = fs::read_dir(folder.join(&inside))
            .with_context(|| format!("could not read {}", folder.display()))?;
        for entry in entries {
            let entry = entry?;
            if is_unfinished(&entry) {
                continue;
            }
            let path = inside.join(entry.file_name());
            let kind = entry.file_type()?;
            ensure!(!kind.is_symlink(), "{} is a link", path.display());
            if kind.is_dir() {
                pending.push(path);
            } else {
                files.push((path, entry.metadata()?.len()));
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Start of the names of the files and folders that are not finished yet.
pub const UNFINISHED: &str = ".justthedriver-";

fn is_unfinished(entry: &fs::DirEntry) -> bool {
    entry.file_name().to_string_lossy().starts_with(UNFINISHED)
}

/// Another copy of the program may still be working on a newer one.
const STALE: Duration = Duration::from_secs(24 * 60 * 60);

/// Deletes what was left by a program that was closed or a computer that turned off. Each one can
/// take gigabytes, and nobody else would delete it.
pub fn remove_stale(folder: &Path, now: SystemTime) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let is_old = entry
            .metadata()
            .and_then(|data| data.modified())
            .is_ok_and(|changed| now.duration_since(changed).is_ok_and(|age| age > STALE));
        if is_unfinished(&entry) && is_old {
            let path = entry.path();
            let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
        }
    }
}

/// Fails before writing if the files would not fit. The folder must exist.
pub fn ensure_space(folder: &Path, bytes: u64) -> Result<()> {
    let path = wide(folder);
    let mut free = 0;
    let known =
        unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, null_mut(), null_mut()) != 0 };
    let megabytes = |bytes: u64| bytes.div_ceil(1_000_000);
    ensure!(
        !known || free >= bytes,
        "not enough space in {}: {} MB are needed and {} MB are free. \
         Free some space or choose another place",
        folder.display(),
        megabytes(bytes),
        megabytes(free)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_everything_only_to_a_free_place() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("source");
        fs::create_dir_all(source.join("a/b")).unwrap();
        fs::write(source.join("setup.cfg"), "one").unwrap();
        fs::write(source.join("a/b/c.txt"), "three").unwrap();
        fs::create_dir(source.join(".justthedriver-cut")).unwrap();
        fs::write(source.join(".justthedriver-cut/old"), "").unwrap();
        let copy = |target: &Path| copy_folder(&source, target, &Progress::default());

        let target = folder.path().join("new/copy");
        copy(&target).unwrap();
        assert_eq!(list_files(&target).unwrap(), list_files(&source).unwrap());
        assert_eq!(
            fs::read_to_string(target.join("a/b/c.txt")).unwrap(),
            "three"
        );

        assert!(!target.join(".justthedriver-cut").exists());

        assert!(copy(&target).is_err());
        assert!(copy(&source.join("inside")).is_err());
        assert!(copy(&folder.path().join("SOURCE/new/inside")).is_err());
        assert!(!source.join("new").exists());
        let empty = folder.path().join("empty");
        fs::create_dir(&empty).unwrap();
        copy(&empty).unwrap();
        assert!(empty.join("setup.cfg").is_file());
    }

    #[test]
    fn leaves_nothing_when_it_is_cancelled() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("source");
        let output = folder.path().join("output");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a"), "a").unwrap();
        let progress = Progress::default();
        progress.cancel();
        assert!(copy_folder(&source, &output.join("copy"), &progress).is_err());
        assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
    }

    #[test]
    fn deletes_only_its_old_unfinished_files() {
        let folder = tempfile::tempdir().unwrap();
        let place = folder.path();
        fs::create_dir_all(place.join(".justthedriver-a/b")).unwrap();
        for name in [
            ".justthedriver-a/b/c",
            ".justthedriver-download-d",
            ".download-other",
        ] {
            fs::write(place.join(name), "").unwrap();
        }
        let left = || fs::read_dir(place).unwrap().count();
        remove_stale(place, SystemTime::now());
        assert_eq!(left(), 3);
        remove_stale(place, SystemTime::now() + STALE * 2);
        assert!(left() == 1 && place.join(".download-other").is_file());
    }

    #[test]
    fn notices_a_full_disk() {
        let folder = tempfile::tempdir().unwrap();
        assert!(ensure_space(folder.path(), 1).is_ok());
        let error = ensure_space(folder.path(), u64::MAX).unwrap_err();
        assert!(error.to_string().contains("not enough space"));
    }
}
