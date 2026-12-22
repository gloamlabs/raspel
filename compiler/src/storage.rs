//! Common local transaction primitives. Writers lock a stable inode, never
//! the snapshot itself, because a successful transaction replaces it.
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

const LOCK: &str = "session.lock";

// Before the first lock exists, only an empty, private directory can be
// the result of an interrupted mkdir. Never add a lock to unrelated data.
fn can_resume(dir: &Path) -> io::Result<bool> {
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no arguments or pointer requirements.
        if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
            return Ok(false);
        }
    }
    if fs::read_dir(dir)?.next().is_none() {
        return Ok(true);
    }
    match dir.join(LOCK).symlink_metadata() {
        Ok(file) => Ok(file.is_file()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn acquire(dir: &Path, init: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(init);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let lock = options.open(dir.join(LOCK))?;
    if !lock.metadata()?.is_file() {
        return Err(io::Error::other("invalid session lock"));
    }
    lock.lock()?;
    Ok(lock)
}

fn cleanup(dir: &Path, init: bool) -> io::Result<()> {
    // An initializer may have committed while we were waiting. Validate
    // the whole directory before removing anything during recovery.
    let mut stale = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == LOCK {
            continue;
        }
        let pending = name
            .to_str()
            .and_then(|s| s.strip_prefix(".pending-"))
            .is_some_and(|pid| {
                pid.parse::<u32>()
                    .is_ok_and(|n| n > 0 && n.to_string() == pid)
            });
        if pending && entry.file_type()?.is_file() {
            stale.push(entry.path());
        } else if init {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "directory already in use",
            ));
        }
    }
    for path in stale {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub fn create(dir: &Path) -> io::Result<File> {
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(dir)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(dir);
    if let Err(e) = created {
        if e.kind() != io::ErrorKind::AlreadyExists || !can_resume(dir)? {
            return Err(e);
        }
    }
    let lock = acquire(dir, true)?;
    cleanup(dir, true)?;
    Ok(lock)
}

pub fn lock(dir: &Path, snapshot: &str) -> io::Result<File> {
    let lock = acquire(dir, false)?;
    // A command pointed at the wrong directory must not remove files
    // merely because that directory also contains a session.lock.
    if dir
        .join(snapshot)
        .symlink_metadata()
        .is_ok_and(|m| m.is_file())
    {
        cleanup(dir, false)?;
    }
    Ok(lock)
}

pub fn replace(
    dir: &Path,
    name: &str,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let tmp = dir.join(format!(".pending-{}", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    let result = (|| {
        write(&mut file)?;
        file.sync_all()?;
        #[cfg_attr(target_os = "unknown", allow(clippy::drop_non_drop))]
        // No file handles on bare Wasm.
        drop(file);
        fs::rename(&tmp, dir.join(name))?;
        #[cfg(unix)]
        File::open(dir)?.sync_all().map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("snapshot replaced but directory sync failed, check status: {e}"),
            )
        })?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn retry_init_only_before_first_publication() {
        let dir = std::env::temp_dir().join(format!("raspel-retry-{}", std::process::id()));
        drop(create(&dir).unwrap());
        fs::remove_file(dir.join(LOCK)).unwrap();
        drop(create(&dir).unwrap());
        let pending = dir.join(format!(".pending-{}", std::process::id()));
        fs::write(&pending, b"unfinished").unwrap();
        let guard = create(&dir).unwrap();
        assert!(!pending.exists());
        replace(&dir, "state", |out| out.write_all(b"committed")).unwrap();
        drop(guard);
        fs::write(&pending, b"partial").unwrap();
        assert_eq!(
            create(&dir).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(pending.exists());
        fs::write(dir.join(".pending-notes"), b"unrelated").unwrap();
        drop(lock(&dir, "other-state").unwrap());
        assert!(pending.exists());
        let guard = lock(&dir, "state").unwrap();
        assert_eq!(fs::read(dir.join("state")).unwrap(), b"committed");
        assert!(!pending.exists());
        assert!(dir.join(".pending-notes").exists());
        replace(&dir, "state", |out| out.write_all(b"updated")).unwrap();
        drop(guard);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn recovery_refuses_shared_directories_links_and_unrelated_files() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = std::env::temp_dir().join(format!("raspel-private-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(create(&dir).is_err());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let other = dir.join("notes");
        fs::write(&other, b"keep").unwrap();
        assert!(create(&dir).is_err());
        assert!(!dir.join(LOCK).exists());
        symlink(&other, dir.join(LOCK)).unwrap();
        assert!(create(&dir).is_err());
        assert!(lock(&dir, "state").is_err());
        fs::remove_file(dir.join(LOCK)).unwrap();
        File::create_new(dir.join(LOCK)).unwrap();
        symlink(&other, dir.join(".pending-1")).unwrap();
        assert!(create(&dir).is_err());
        drop(lock(&dir, "notes").unwrap());
        assert!(dir.join(".pending-1").is_symlink());
        assert_eq!(fs::read(other).unwrap(), b"keep");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn failed_write_preserves_old_snapshot() {
        let dir = std::env::temp_dir().join(format!("raspel-write-{}", std::process::id()));
        let _lock = create(&dir).unwrap();
        replace(&dir, "state", |file| file.write_all(b"prior")).unwrap();
        assert!(replace(&dir, "state", |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("injected write failure"))
        })
        .is_err());
        assert_eq!(fs::read(dir.join("state")).unwrap(), b"prior");
        fs::remove_dir_all(dir).unwrap();
    }
    // Terminate a real child process without running destructors on either
    // side of the replacement. This simulates process death, not power loss.
    #[cfg(unix)]
    #[test]
    fn interrupted_publication_recovers_whole_snapshots() {
        use std::{env, process};
        const CHILD: &str = "RASPEL_STORAGE_TEST_CHILD";
        if let Ok(point) = env::var(CHILD) {
            let dir = env::current_dir().unwrap();
            let _lock = lock(&dir, "state").unwrap();
            replace(&dir, "state", |file| {
                file.write_all(b"charged + message")?;
                if point == "before" {
                    file.sync_all()?;
                    process::exit(71);
                }
                Ok(())
            })
            .unwrap();
            process::exit(72);
        }
        let dir = env::temp_dir().join(format!("raspel-death-{}", process::id()));
        drop(create(&dir).unwrap());
        replace(&dir, "state", |file| file.write_all(b"prior")).unwrap();
        for (stage, code, expected) in [("before", 71, "prior"), ("after", 72, "charged + message")]
        {
            let result = process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "storage::tests::interrupted_publication_recovers_whole_snapshots",
                ])
                .env(CHILD, stage)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(code));
            let _lock = lock(&dir, "state").unwrap();
            assert_eq!(fs::read_to_string(dir.join("state")).unwrap(), expected);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
