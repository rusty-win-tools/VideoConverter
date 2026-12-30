mod media;

pub use media::*;

use anyhow::{Context, Result, bail, ensure};
use std::{
    fs, io,
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tempfile::{NamedTempFile, TempPath};
use windows_sys::Win32::{
    Storage::FileSystem::GetDriveTypeW, System::WindowsProgramming::DRIVE_REMOTE,
};

#[derive(Clone, Default)]
pub struct Plan {
    pub settings: Settings,
    pub folder: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct Export {
    pub path: PathBuf,
    pub bytes: u64,
    pub details: String,
}

#[derive(Default)]
pub struct Progress {
    canceled: AtomicBool,
    step: Mutex<(&'static str, u8)>,
}

impl Progress {
    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::Relaxed);
    }

    pub fn canceled(&self) -> bool {
        self.canceled.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> (&'static str, u8) {
        *self.step.lock().unwrap()
    }

    fn check(&self) -> Result<()> {
        ensure!(!self.canceled(), "Canceled");
        Ok(())
    }

    fn at(&self, stage: &'static str, percent: u8) -> Result<()> {
        self.check()?;
        *self.step.lock().unwrap() = (stage, percent);
        Ok(())
    }
}

fn local(path: &Path) -> Result<()> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        bail!("Choose a file or folder on a local drive");
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        bail!("Network and device paths are not supported. Choose a local drive");
    };
    let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    ensure!(
        path.is_absolute()
            && !path.to_string_lossy()[2..].contains(':')
            && unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_REMOTE,
        "Choose a file or folder on a local drive"
    );
    Ok(())
}

fn input_size(path: &Path) -> Result<u64> {
    local(path)?;
    let metadata = fs::metadata(path).context("Cannot read the source file")?;
    ensure!(metadata.is_file(), "Add individual files, not folders");
    ensure!(metadata.len() > 0, "The source file is empty");
    let suffix = path.extension().unwrap_or_default().to_string_lossy();
    ensure!(
        EXTENSIONS
            .iter()
            .any(|ext| ext.eq_ignore_ascii_case(&suffix)),
        "Unsupported input. Choose {}",
        EXTENSIONS.join(", ")
    );
    Ok(metadata.len())
}

impl Plan {
    fn stage(&self, source: &Path) -> Result<NamedTempFile> {
        let folder = self
            .folder
            .as_deref()
            .or_else(|| source.parent())
            .context("Missing destination")?;
        local(folder)?;
        tempfile::Builder::new()
            .prefix(".rusty-")
            .suffix(&format!(".{}", self.settings.extension()))
            .tempfile_in(folder)
            .with_context(|| {
                format!(
                    "Cannot write to {}. Choose another folder",
                    folder.display()
                )
            })
    }
}

fn publish(
    mut staged: TempPath,
    source: &Path,
    details: String,
    progress: &Progress,
) -> Result<Export> {
    progress.at("Saving", 99)?;
    let bytes = fs::metadata(&staged)?.len();
    ensure!(
        bytes > 0,
        "The encoder produced an empty file. Nothing saved"
    );
    let stem = source.file_stem().context("Missing source name")?;
    let extension = staged
        .extension()
        .context("Missing output type")?
        .to_owned();
    for index in 1..=10_000 {
        progress.check()?;
        let mut name = stem.to_owned();
        name.push(" - converted");
        if index > 1 {
            name.push(format!(" ({index})"));
        }
        name.push(".");
        name.push(&extension);
        let path = staged.with_file_name(name);
        // Reserve by moving the complete file, never by checking existence before a write.
        match staged.persist_noclobber(&path) {
            Ok(()) => {
                return Ok(Export {
                    path,
                    bytes,
                    details,
                });
            }
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => staged = e.path,
            Err(e) => {
                return Err(e.error).context("Could not save the copy. Try a different folder");
            }
        }
    }
    bail!("Too many copies with this name. Choose another folder")
}

#[cfg(test)]
fn workspace() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(".fixture-")
        .tempdir_in(std::path::absolute("src").unwrap())
        .unwrap()
}
