//! Keep resolved roots open. Canonical paths select a root and relative name,
//! but no symlink may redirect a subsequent descriptor-relative open on Unix.
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use rustix::fs::{Mode, OFlags, openat};

#[derive(Clone, Debug)]
pub struct Directory {
    pub canonical: PathBuf,
    #[cfg(unix)]
    handle: std::sync::Arc<File>,
}

#[cfg(unix)]
fn walk(start: &File, relative: &Path) -> io::Result<File> {
    let mut dir = start.try_clone()?;
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(io::Error::other("invalid directory component"));
        };
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let access = OFlags::PATH;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let access = OFlags::RDONLY;
        dir = openat(
            &dir,
            name,
            access | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into();
    }
    Ok(dir)
}

#[cfg(unix)]
pub fn open_dir(canonical: &Path) -> io::Result<File> {
    let relative = canonical
        .strip_prefix("/")
        .map_err(|_| io::Error::other("expected absolute path"))?;
    walk(&File::open("/")?, relative)
}

/// Check that the opened object is the one selected by the caller.
#[cfg(unix)]
pub fn verify_identity(file: &File, expected: &std::fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let opened = file.metadata()?;
    if (opened.dev(), opened.ino()) != (expected.dev(), expected.ino()) {
        return Err(io::Error::other("input changed while opening"));
    }
    Ok(())
}

impl Directory {
    pub fn open(canonical: &Path) -> io::Result<Self> {
        Ok(Self {
            canonical: canonical.to_owned(),
            #[cfg(unix)]
            handle: open_dir(canonical)?.into(),
        })
    }

    #[cfg(unix)]
    pub fn verify(&self, expected: &std::fs::Metadata) -> io::Result<()> {
        verify_identity(&self.handle, expected)
    }

    pub fn open_file(&self, canonical: &Path) -> io::Result<File> {
        let relative = canonical
            .strip_prefix(&self.canonical)
            .map_err(|_| io::Error::other("path outside directory"))?;
        #[cfg(unix)]
        {
            use rustix::fs::{AtFlags, FileType, statat};
            let parent = relative
                .parent()
                .ok_or_else(|| io::Error::other("target is not a regular file"))?;
            let name = relative
                .file_name()
                .ok_or_else(|| io::Error::other("invalid file name"))?;
            let dir = walk(&self.handle, parent)?;
            // Avoid opening device nodes. NONBLOCK and the fstat check at the
            // call site still apply if a FIFO is substituted after statat.
            let entry = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if FileType::from_raw_mode(entry.st_mode) != FileType::RegularFile {
                return Err(io::Error::other("target is not a regular file"));
            }
            let file: File = openat(
                &dir,
                name,
                OFlags::RDONLY
                    | OFlags::NOFOLLOW
                    | OFlags::NONBLOCK
                    | OFlags::NOCTTY
                    | OFlags::CLOEXEC,
                Mode::empty(),
            )?
            .into();
            verify_identity(&file, &canonical.symlink_metadata()?)?;
            Ok(file)
        }
        #[cfg(not(unix))]
        {
            let file = File::open(self.canonical.join(relative))?;
            if canonical.canonicalize()? != canonical {
                return Err(io::Error::other("input changed while opening"));
            }
            Ok(file)
        }
    }
}
