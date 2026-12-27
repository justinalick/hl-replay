//! Stage all outputs before publishing any. Each rename is atomic, but a
//! later rename can fail after earlier destinations have already changed.
//! Callers must keep the output directories stable throughout the export.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn validate(paths: &[PathBuf]) -> io::Result<Vec<Option<fs::Permissions>>> {
    let mut seen = HashSet::new();
    let mut modes = Vec::with_capacity(paths.len());
    for path in paths {
        let invalid = |reason: &str| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{}: {reason}", path.display()),
            )
        };
        let name = path
            .file_name()
            .ok_or_else(|| invalid("expected a file name"))?;
        // Path components silently drop a trailing separator or "/.".
        if !path
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(name.as_encoded_bytes())
        {
            return Err(invalid("expected a file name"));
        }
        let key = parent(path).canonicalize()?.join(name);
        // The CLI sanitizes symbols to ASCII. Reject case aliases on every
        // platform so a multi-market set can move between filesystems.
        if !seen.insert(key.to_string_lossy().to_lowercase()) {
            return Err(invalid("duplicate export destination"));
        }
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                if !meta.is_file() {
                    return Err(invalid("expected a regular file, not a link or directory"));
                }
                if meta.permissions().readonly() {
                    return Err(invalid("read-only export destination"));
                }
                // Rename needs only directory permissions. Require the same
                // file access as an in-place writer without truncating it.
                fs::OpenOptions::new().write(true).open(path)?;
                modes.push(Some(meta.permissions()));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => modes.push(None),
            Err(e) => return Err(e),
        }
    }
    Ok(modes)
}

pub(super) fn stage(paths: &[PathBuf]) -> io::Result<Vec<NamedTempFile>> {
    let modes = validate(paths)?;
    paths
        .iter()
        .zip(modes)
        .map(|(p, prior)| {
            let mut builder = tempfile::Builder::new();
            builder.prefix(".hyperghost-").suffix(".npy.partial");
            // For new outputs, ask for the same umask-filtered mode as
            // File::create. Keep replacements private until publication.
            if prior.is_none() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    builder.permissions(fs::Permissions::from_mode(0o666));
                }
            }
            builder.tempfile_in(parent(p))
        })
        .collect()
}

/// Writers must be finished and flushed before handing the files back.
pub(super) fn publish(files: Vec<NamedTempFile>, paths: &[PathBuf]) -> io::Result<()> {
    if files.len() != paths.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "one file per destination",
        ));
    }
    // Recheck after a potentially long export and prepare all modes before
    // the first replacement. New files retain the mode set at creation.
    let modes = validate(paths)?;
    #[cfg(unix)]
    for (file, mode) in files.iter().zip(modes) {
        use std::os::unix::fs::PermissionsExt;
        if let Some(mode) = mode {
            file.as_file()
                .set_permissions(fs::Permissions::from_mode(mode.mode() & 0o777))?;
        }
    }
    #[cfg(not(unix))]
    drop(modes);
    // Contents reach the disk before any name points at them: after a
    // crash a destination holds the old file or the whole new one, never
    // an empty or partial one.
    for (file, path) in files.iter().zip(paths) {
        file.as_file().sync_all()?;
        trace(|| format!("sync {}", path.display()));
    }
    for (file, path) in files.into_iter().zip(paths) {
        file.persist(path).map_err(|e| e.error)?;
        trace(|| format!("rename {}", path.display()));
    }
    // Then the renames themselves.
    let mut dirs: Vec<&Path> = Vec::new();
    for p in paths {
        let dir = parent(p);
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    for dir in dirs {
        sync_dir(dir)?;
        trace(|| format!("sync dir {}", dir.display()));
    }
    Ok(())
}

/// Make the entries of `dir` durable (no-op where a directory can't be
/// opened as a file).
// Off Unix the body never fails, but callers still need the `Result`.
#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        match fs::File::open(dir)?.sync_all() {
            // Some filesystems can't sync a directory: nothing more to do.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) =>
            {
                Ok(())
            }
            r => r,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    static TRACE: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Record a publication step for the tests.
fn trace(step: impl FnOnce() -> String) {
    #[cfg(test)]
    TRACE.with(|t| t.borrow_mut().push(step()));
    #[cfg(not(test))]
    let _ = step;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn bare_names_and_duplicate_destinations() {
        assert_eq!(parent(Path::new("out.npy")), Path::new("."));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.npy");
        for other in ["out.npy", "./out.npy", "OUT.npy"] {
            let err = stage(&[path.clone(), dir.path().join(other)]).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn late_invalid_destination_preserves_all_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("first.npy"), dir.path().join("second.npy")];
        fs::write(&paths[0], b"original").unwrap();
        let mut files = stage(&paths).unwrap();
        files[0].write_all(b"replacement").unwrap();
        fs::create_dir(&paths[1]).unwrap();
        assert!(publish(files, &paths).is_err());
        assert_eq!(fs::read(&paths[0]).unwrap(), b"original");
        assert!(paths[1].is_dir());
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn reject_directory_aliases_and_links_including_dangling_ones() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let alias = dir.path().join("alias");
        symlink(dir.path(), &alias).unwrap();
        let path = dir.path().join("out.npy");
        assert!(stage(&[path.clone(), alias.join("out.npy")]).is_err());
        let link = dir.path().join("link.npy");
        symlink(&path, &link).unwrap();
        assert!(stage(std::slice::from_ref(&link)).is_err());
        fs::write(&path, b"original").unwrap();
        assert!(stage(&[link]).is_err());
        assert_eq!(fs::read(path).unwrap(), b"original");
    }

    #[cfg(unix)]
    #[test]
    fn replacement_requires_effective_write_access() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prior.npy");
        fs::write(&path, b"keep").unwrap();
        // The group write bit makes readonly() false even when the owner
        // lacks permission. A privileged test runner may bypass this.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o460)).unwrap();
        if fs::OpenOptions::new().write(true).open(&path).is_err() {
            assert!(stage(std::slice::from_ref(&path)).is_err());
        }
        assert_eq!(fs::read(path).unwrap(), b"keep");
    }

    /// Every file is synced before the first rename, and each directory
    /// after the last one.
    #[test]
    fn publish_syncs_files_before_renaming_and_directories_after() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let paths = [
            dir.path().join("a.npy"),
            sub.join("b.npy"),
            dir.path().join("c.npy"),
        ];
        let mut files = stage(&paths).unwrap();
        for file in &mut files {
            file.write_all(b"complete").unwrap();
        }
        TRACE.with(|t| t.borrow_mut().clear());
        publish(files, &paths).unwrap();
        let steps = TRACE.take();
        let show = |p: &Path| p.display().to_string();
        let mut want: Vec<String> = paths.iter().map(|p| format!("sync {}", show(p))).collect();
        want.extend(paths.iter().map(|p| format!("rename {}", show(p))));
        want.push(format!("sync dir {}", show(dir.path())));
        want.push(format!("sync dir {}", show(&sub)));
        assert_eq!(steps, want);
        for path in &paths {
            assert_eq!(fs::read(path).unwrap(), b"complete");
        }
    }

    #[test]
    fn unicode_case_aliases_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        assert!(stage(&[dir.path().join("Ä.npy"), dir.path().join("ä.npy")]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn replacement_keeps_ordinary_permissions_and_new_outputs_follow_umask() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("old.npy"), dir.path().join("new.npy")];
        fs::write(&paths[0], b"original").unwrap();
        fs::set_permissions(&paths[0], fs::Permissions::from_mode(0o444)).unwrap();
        assert!(stage(&paths).is_err());
        fs::set_permissions(&paths[0], fs::Permissions::from_mode(0o640)).unwrap();
        let mut files = stage(&paths).unwrap();
        for file in &mut files {
            file.write_all(b"complete").unwrap();
        }
        assert_eq!(fs::read(&paths[0]).unwrap(), b"original");
        assert!(!paths[1].exists());
        publish(files, &paths).unwrap();
        for path in &paths {
            assert_eq!(fs::read(path).unwrap(), b"complete");
        }
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&paths[0]), 0o640);
        let reference = dir.path().join("reference");
        fs::File::create(&reference).unwrap();
        assert_eq!(mode(&paths[1]), mode(&reference));
    }
}
