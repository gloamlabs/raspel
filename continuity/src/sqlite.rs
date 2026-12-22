//! Reference single-authority backend. Its database MUST live outside the
//! client's rollback domain. Never restore or clone it behind a live ID.
use super::{
    random, successor, Error, Handle, Head, Record, Result, Witness, WitnessId, SEALED_BYTES,
};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::{fs, path::Path, time::Duration};

pub struct Sqlite {
    conn: Connection,
    id: WitnessId,
}
fn unavailable(_: rusqlite::Error) -> Error {
    Error::Unavailable
}

fn connect(path: &Path) -> Result<Connection> {
    if !path.is_absolute() || !path.is_file() {
        return Err(Error::Unavailable);
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(unavailable)?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(unavailable)?;
    conn.execute_batch(
        "PRAGMA trusted_schema=OFF;
        PRAGMA synchronous=EXTRA;
        PRAGMA fullfsync=ON;",
    )
    .map_err(unavailable)?;
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .map_err(unavailable)?;
    if mode != "delete" {
        return Err(Error::Unavailable);
    }
    Ok(conn)
}

impl Sqlite {
    /// Explicit provisioning on a trusted machine. Fails on any existing
    /// file. A failed initialization is never silently resumed.
    pub fn create(path: &Path) -> Result<Self> {
        // Reject aliases before creating a file. SQLite NOFOLLOW also
        // rejects symlinked parents (including /tmp and /var on macOS).
        let parent = path.parent().ok_or(Error::Invalid)?;
        if !path.is_absolute() || parent.canonicalize().map_err(|_| Error::Unavailable)? != parent {
            return Err(Error::Invalid);
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path).map_err(|_| Error::Unavailable)?;
        let id = random()?;
        let mut conn = connect(path)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(unavailable)?;
        tx.execute_batch(&format!(
            "CREATE TABLE authority (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            id BLOB NOT NULL CHECK(length(id)=32)
        ) STRICT;
        CREATE TABLE heads (
            handle BLOB PRIMARY KEY CHECK(length(handle)=32),
            revision INTEGER NOT NULL CHECK(revision>0),
            nonce BLOB NOT NULL CHECK(length(nonce)=24),
            sealed BLOB NOT NULL CHECK(length(sealed)={SEALED_BYTES})
        ) STRICT, WITHOUT ROWID;"
        ))
        .map_err(unavailable)?;
        tx.execute("INSERT INTO authority VALUES(1,?1)", [id])
            .map_err(unavailable)?;
        tx.commit().map_err(unavailable)?;
        Ok(Self { conn, id })
    }

    /// Open strictly without CREATE. Missing state is a hard failure.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = connect(path)?;
        let id = conn
            .query_row("SELECT id FROM authority WHERE singleton=1", [], |r| {
                r.get(0)
            })
            .map_err(unavailable)?;
        Ok(Self { conn, id })
    }
    pub fn id(&self) -> WitnessId {
        self.id
    }
}

impl Witness for Sqlite {
    fn load(&mut self, db: WitnessId, handle: Handle) -> Result<Record> {
        if db != self.id {
            return Err(Error::Integrity);
        }
        let r = self
            .conn
            .query_row(
                "SELECT revision,nonce,sealed FROM heads WHERE handle=?1",
                [handle],
                |row| {
                    Ok(Record {
                        head: Head {
                            revision: row.get(0)?,
                            nonce: row.get(1)?,
                        },
                        sealed: row.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(unavailable)?
            .ok_or(Error::Missing)?;
        r.validate()?;
        Ok(r)
    }

    fn commit(
        &mut self,
        db: WitnessId,
        handle: Handle,
        expected: Option<Head>,
        next: &Record,
    ) -> Result<()> {
        if db != self.id {
            return Err(Error::Integrity);
        }
        next.validate()?;
        if next.head.revision != successor(expected)? {
            return Err(Error::Integrity);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(unavailable)?;
        let n = match expected {
            None => tx.execute(
                "INSERT INTO heads(handle,revision,nonce,sealed) VALUES(?1,1,?2,?3)
                ON CONFLICT(handle) DO NOTHING",
                params![handle, next.head.nonce, &next.sealed],
            ),
            Some(old) => tx.execute(
                "UPDATE heads SET revision=?1,nonce=?2,sealed=?3
                WHERE handle=?4 AND revision=?5 AND nonce=?6",
                params![
                    next.head.revision,
                    next.head.nonce,
                    &next.sealed,
                    handle,
                    old.revision,
                    old.nonce
                ],
            ),
        }
        .map_err(unavailable)?;
        if n != 1 {
            return Err(Error::Conflict);
        }
        tx.commit().map_err(unavailable)
    }
}
