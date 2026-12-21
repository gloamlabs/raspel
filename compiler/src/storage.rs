//! Common local transaction primitives. Writers lock a stable inode, never
//! the snapshot itself, because a successful transaction replaces it.
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

// A crashed writer can leave its unpublished snapshot behind. The lock
// serializes writers, so once it is held every `.pending-*` entry is stale:
// removing it also keeps an uncommitted snapshot from lingering on disk.
fn remove_stale_pending(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(".pending-")
            && !entry.file_type()?.is_dir()
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

pub fn create(dir: &Path) -> io::Result<File> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => {}
        // A crash between creating the directory and saving the first
        // snapshot used to brick it: re-init failed with `File exists`
        // while every other command failed for want of a snapshot.
        // Recover only a private directory holding nothing but the lock
        // (and stale pending files); anything else is a real runtime.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o077 != 0 {
                    return Err(e);
                }
            }
            if !metadata.is_dir() {
                return Err(e);
            }
        }
        Err(e) => return Err(e),
    }
    // The lock file may not exist yet if the crash came before it.
    let lock = match File::create_new(dir.join("session.lock")) {
        Ok(lock) => lock,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join("session.lock"))?,
        Err(e) => return Err(e),
    };
    lock.lock()?;
    // Re-check under the lock: a concurrent init that won the race will
    // have saved its snapshot by the time we get here.
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        if name != "session.lock" && !name.to_string_lossy().starts_with(".pending-") {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "runtime directory is already initialized",
            ));
        }
    }
    remove_stale_pending(dir)?;
    Ok(lock)
}

pub fn lock(dir: &Path) -> io::Result<File> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("session.lock"))?;
    lock.lock()?;
    remove_stale_pending(dir)?;
    Ok(lock)
}

pub fn replace(
    dir: &Path,
    name: &str,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    // Unique per call, not just per process: a stale file from a crashed
    // writer whose pid was reused must not fail this save.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".pending-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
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
            let _lock = lock(&dir).unwrap();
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
            let _lock = lock(&dir).unwrap();
            assert_eq!(fs::read_to_string(dir.join("state")).unwrap(), expected);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stale_pending_is_cleaned_and_pid_reuse_saves() {
        let dir = std::env::temp_dir().join(format!("raspel-pending-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        drop(create(&dir).unwrap());
        replace(&dir, "state", |file| file.write_all(b"prior")).unwrap();
        // Leftovers from a crashed writer, including one named for this
        // very pid (the pid-reuse case that used to fail the save).
        fs::write(dir.join(format!(".pending-{}", std::process::id())), b"stale").unwrap();
        fs::write(dir.join(".pending-999999-0"), b"stale").unwrap();
        let _lock = lock(&dir).unwrap();
        assert!(!dir.join(format!(".pending-{}", std::process::id())).exists());
        assert!(!dir.join(".pending-999999-0").exists());
        replace(&dir, "state", |file| file.write_all(b"next")).unwrap();
        assert_eq!(fs::read(dir.join("state")).unwrap(), b"next");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn interrupted_init_recovers_but_initialized_dir_refuses() {
        let dir = std::env::temp_dir().join(format!("raspel-init-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // Crash after the directory (and lock) appeared, before any save.
        drop(create(&dir).unwrap());
        drop(create(&dir).unwrap());
        // Crash before even the lock file appeared.
        fs::remove_file(dir.join("session.lock")).unwrap();
        fs::write(dir.join(".pending-1-0"), b"stale").unwrap();
        let lock = create(&dir).unwrap();
        assert!(!dir.join(".pending-1-0").exists());
        replace(&dir, "state", |file| file.write_all(b"saved")).unwrap();
        drop(lock);
        // Once a snapshot exists, init must refuse as before.
        assert_eq!(
            create(&dir).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(dir.join("state")).unwrap(), b"saved");
        fs::remove_dir_all(dir).unwrap();
    }
}
