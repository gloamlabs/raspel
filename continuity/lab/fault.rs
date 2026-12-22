//! Synthetic CI witness. The mode is fixed at startup by the local test
//! harness. No production listener or wire protocol accepts these controls.
#![forbid(unsafe_code)]
#[path = "../src/roster.rs"]
mod roster;
use raspel_continuity::{tls::Server, Error, Handle, Head, Record, Sqlite, Witness, WitnessId};
use std::{env, net::TcpListener, path::Path, thread, time::Duration};

#[derive(Clone, Copy)]
enum Fault {
    Stale,
    Corrupt,
    Hide,
    SilenceRead,
    SilencePrepare,
    SilenceAccept,
}

struct Fixture {
    db: Sqlite,
    mode: Fault,
    writes: usize,
}

impl Witness for Fixture {
    fn load(&mut self, id: WitnessId, handle: Handle) -> Result<Record, Error> {
        let mut current = self.db.load(id, handle)?;
        self.writes = 0;
        match self.mode {
            Fault::SilenceRead => {
                eprintln!("injected withheld read");
                thread::sleep(Duration::from_secs(7));
                return Err(Error::Unavailable);
            }
            Fault::Stale => {
                // The two enrollment writes must still be the entire history
                // at this position, even after acknowledging later writes.
                if current.head.revision != 2 {
                    return Err(Error::Integrity);
                }
                eprintln!("injected enrollment replay");
            }
            Fault::Corrupt => {
                current.sealed[0] ^= 1;
                eprintln!("injected invalid record");
            }
            Fault::Hide => {
                eprintln!("injected false absence");
                return Err(Error::Missing);
            }
            _ => {}
        }
        Ok(current)
    }

    fn commit(
        &mut self,
        id: WitnessId,
        handle: Handle,
        expected: Option<Head>,
        next: &Record,
    ) -> Result<(), Error> {
        self.writes += 1;
        if matches!(self.mode, Fault::Stale | Fault::Hide) {
            eprintln!("injected false acknowledgment");
            return Ok(());
        }
        self.db.commit(id, handle, expected, next)?;
        // One isolated client and no concurrent writer in this fixture.
        // Hold the selected response past the bridge's five-second deadline.
        match (self.mode, self.writes) {
            (Fault::SilencePrepare, 1) | (Fault::SilenceAccept, 2) => {
                eprintln!(
                    "injected withheld {} after storage",
                    if self.writes == 1 {
                        "prepare"
                    } else {
                        "accept"
                    }
                );
                thread::sleep(Duration::from_secs(7));
                Err(Error::Unavailable)
            }
            _ => Ok(()),
        }
    }
}

// Use the same roster loader as the native bridge, but retain the client
// for two requests. Synthetic fixed digests are confined to this lab.
fn probe(root: &Path, liar: usize) -> Result<(), Box<dyn std::error::Error>> {
    if liar >= 4 {
        return Err("invalid position".into());
    }
    roster::with_history(root, |history| {
        let absent = (liar + 3) % 4;
        let live = 0b1111u16 ^ (1 << absent);
        history.admit(&[[11; 32]], [22; 32])?;
        let first = history.last_report();
        if first.prepared != live || first.accepted != live {
            return Err("acknowledgment precondition failed".into());
        }
        let result = history.admit(&[[11; 32]], [33; 32]);
        let second = history.last_report();
        if result != Err(Error::NoQuorum)
            || second.regressed != 1 << liar
            || second.predecessors != (live ^ (1 << liar))
            || second.invalid != 0
            || second.prepared != 0
            || second.accepted != 0
        {
            return Err("expected exclusion before prepare".into());
        }
        println!("confirmed regression at slot {liar} with zero writes");
        Ok(())
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    eprintln!("Lab ciphertext bytes {}", raspel_continuity::SEALED_BYTES);
    let args = env::args().skip(1).collect::<Vec<_>>();
    let [mode, db, identity] = args.as_slice() else {
        return Err("expected mode, fixture store and TLS directory".into());
    };
    if mode == "probe" {
        return probe(Path::new(db), identity.parse()?);
    }
    let mode = match mode.as_str() {
        "stale" => Fault::Stale,
        "corrupt" => Fault::Corrupt,
        "hide" => Fault::Hide,
        "silence-read" => Fault::SilenceRead,
        "silence-prepare" => Fault::SilencePrepare,
        "silence-accept" => Fault::SilenceAccept,
        _ => return Err("unknown fixture mode".into()),
    };
    let mut node = Fixture {
        db: Sqlite::open(Path::new(db))?,
        mode,
        writes: 0,
    };
    let server = Server::new(Path::new(identity))?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    println!("{}", listener.local_addr()?);
    for socket in listener.incoming() {
        let _ = server.serve_one(&mut node, socket?, Duration::from_secs(10));
    }
    Ok(())
}
