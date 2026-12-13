//! Anchor every mutation to the same directory, even if an ancestor is renamed.
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::Ordering;

use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, Stat, fchmod, fstat, openat, renameat, statat, unlinkat,
};

use super::{FileWriteError, MAX_TEMP_CREATE_ATTEMPTS, NEXT_TEMP_FILE_SEQ, check_not_input_file};

fn same_file(a: &Stat, b: &Stat) -> bool {
    a.st_dev == b.st_dev && a.st_ino == b.st_ino
}

fn inspect(dir: &File, name: &OsStr) -> io::Result<Stat> {
    Ok(statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?)
}

fn create(dir: &File, name: &OsStr, mode: Mode) -> io::Result<File> {
    Ok(openat(
        dir,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        mode,
    )?
    .into())
}

fn temporary(dir: &File) -> io::Result<(String, File)> {
    for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
        let seq = NEXT_TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let name = format!(".qasmkit-tmp-{}-{seq}", std::process::id());
        match create(dir, name.as_ref(), Mode::RUSR | Mode::WUSR) {
            Ok(file) => return Ok((name, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique temporary filename",
    ))
}

fn still_owned(dir: &File, name: &OsStr, file: &File) -> bool {
    matches!((inspect(dir, name), fstat(file)), (Ok(entry), Ok(open)) if same_file(&entry, &open))
}

pub(super) fn write_output_file_with(
    dest: &Path,
    force: bool,
    input_canonical: Option<&Path>,
    write_fn: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<(), FileWriteError> {
    let display = dest.to_string_lossy().into_owned();
    let error = |action, source| FileWriteError::Io {
        display: display.clone(),
        action,
        source,
    };
    let changed = || {
        error(
            "commit",
            io::Error::other("output path changed during write"),
        )
    };
    check_not_input_file(dest, input_canonical, &display)?;
    // Path::file_name strips trailing '/.' and '/', which must never turn a
    // directory request into a successful write to a regular file.
    let Some(name) = dest
        .file_name()
        .filter(|name| dest.as_os_str().as_bytes().ends_with(name.as_bytes()))
    else {
        return Err(FileWriteError::NotRegularFile { display });
    };
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let canonical = fs::canonicalize(parent).map_err(|e| error("resolve parent of", e))?;
    if input_canonical == Some(canonical.join(name).as_path()) {
        return Err(FileWriteError::OverwriteInput { display });
    }
    let dir = crate::fs::open_dir(&canonical).map_err(|e| error("open parent of", e))?;

    let (replacement, mut file) = match create(&dir, name, Mode::from_raw_mode(0o666)) {
        Ok(file) => (None, file),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            let old = inspect(&dir, name).map_err(|e| error("inspect", e))?;
            if FileType::from_raw_mode(old.st_mode) != FileType::RegularFile {
                return Err(FileWriteError::NotRegularFile { display });
            }
            if let Some(input) = input_canonical
                && let Ok(source) = statat(rustix::fs::CWD, input, AtFlags::empty())
                && same_file(&old, &source)
            {
                return Err(FileWriteError::OverwriteInput { display });
            }
            if !force {
                return Err(FileWriteError::AlreadyExists { display });
            }
            let (tmp, file) = temporary(&dir).map_err(|e| error("create temporary file for", e))?;
            (Some((tmp, old)), file)
        }
        Err(e) => return Err(error("create", e)),
    };

    let created = replacement.as_ref().map_or(name, |(tmp, _)| tmp.as_ref());
    let result = (|| {
        write_fn(&mut file).map_err(|e| error("write", e))?;
        check_not_input_file(dest, input_canonical, &display)?;
        let current = statat(rustix::fs::CWD, parent, AtFlags::empty())
            .map_err(|e| error("inspect parent of", e.into()))?;
        if !same_file(
            &current,
            &fstat(&dir).map_err(|e| error("inspect parent of", e.into()))?,
        ) {
            return Err(changed());
        }
        if let Some((_, old)) = &replacement {
            let now = inspect(&dir, name).map_err(|e| error("inspect", e))?;
            if !same_file(old, &now) || old.st_mode != now.st_mode || old.st_nlink != now.st_nlink {
                return Err(changed());
            }
            // Preserve ordinary access and execute bits, never setuid/setgid.
            if !still_owned(&dir, created, &file) {
                return Err(changed());
            }
            fchmod(&file, Mode::from_raw_mode(old.st_mode & 0o777))
                .map_err(|e| error("set permissions on", e.into()))?;
        }
        // POSIX has no conditional rename/unlink by inode. Check immediately
        // before the operation, and never follow either leaf during mutation.
        if !still_owned(&dir, created, &file) {
            return Err(changed());
        }
        if replacement.is_some() {
            renameat(&dir, created, &dir, name).map_err(|e| error("replace", e.into()))?;
        }
        Ok(())
    })();
    if result.is_err() && still_owned(&dir, created, &file) {
        let _ = unlinkat(&dir, created, AtFlags::empty());
    }
    result
}
