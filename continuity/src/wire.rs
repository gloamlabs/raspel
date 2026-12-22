//! Fixed-format RPC over an already authenticated, confidential, ordered
//! connection (e.g. a pinned SSH forced command). No listener or plaintext
//! network fallback. Request IDs correlate replies, they do not authenticate.
use super::{random, Error, Handle, Head, Record, Result, Witness, WitnessId, SEALED_BYTES};
use std::io::{Read, Write};

const MAGIC: &[u8; 5] = if super::SMALL_FIXTURE {
    b"RSPL\x01"
} else {
    b"RSPW\x01"
};
const LOAD: u8 = 1;
const INSERT: u8 = 2;
const UPDATE: u8 = 3;

fn send(w: &mut impl Write, bytes: &[u8]) -> Result<()> {
    w.write_all(bytes).map_err(|_| Error::Unavailable)
}
fn recv<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    r.read_exact(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(bytes)
}
fn head(r: &mut impl Read) -> Result<Head> {
    Ok(Head {
        revision: u64::from_be_bytes(recv(r)?),
        nonce: recv(r)?,
    })
}
fn write_head(w: &mut impl Write, h: Head) -> Result<()> {
    send(w, &h.revision.to_be_bytes())?;
    send(w, &h.nonce)
}
fn record(r: &mut impl Read) -> Result<Record> {
    let head = head(r)?;
    let mut sealed = vec![0; SEALED_BYTES];
    r.read_exact(&mut sealed).map_err(|_| Error::Unavailable)?;
    let result = Record { head, sealed };
    result.validate()?;
    Ok(result)
}
fn write_record(w: &mut impl Write, x: &Record) -> Result<()> {
    x.validate()?;
    write_head(w, x.head)?;
    send(w, &x.sealed)
}

/// A single trusted request stream. Discard on connection/protocol failure.
/// The caller owns connection deadlines and peer authentication.
pub struct Channel<R, W> {
    rx: R,
    tx: W,
    poisoned: bool,
}
impl<R: Read, W: Write> Channel<R, W> {
    pub fn new(rx: R, tx: W) -> Self {
        Self {
            rx,
            tx,
            poisoned: false,
        }
    }
    fn exchange<T>(
        &mut self,
        op: u8,
        db: WitnessId,
        handle: Handle,
        write: impl FnOnce(&mut W) -> Result<()>,
        read: impl FnOnce(&mut R) -> Result<T>,
    ) -> Result<T> {
        if self.poisoned {
            return Err(Error::Unavailable);
        }
        self.poisoned = true;
        let request = random::<32>()?;
        send(&mut self.tx, MAGIC)?;
        send(&mut self.tx, &[op])?;
        send(&mut self.tx, &request)?;
        send(&mut self.tx, &db)?;
        send(&mut self.tx, &handle)?;
        write(&mut self.tx)?;
        self.tx.flush().map_err(|_| Error::Unavailable)?;
        if &recv::<5>(&mut self.rx)? != MAGIC || recv::<32>(&mut self.rx)? != request {
            return Err(Error::Integrity);
        }
        let result = match recv(&mut self.rx)? {
            [0] => Ok(read(&mut self.rx)?),
            [1] => Err(Error::Conflict),
            [2] => Err(Error::Missing),
            [3] => Err(Error::Integrity),
            [4] => Err(Error::Unavailable),
            _ => return Err(Error::Integrity),
        };
        self.poisoned = false;
        result
    }
}
impl<R: Read, W: Write> Witness for Channel<R, W> {
    fn load(&mut self, db: WitnessId, handle: Handle) -> Result<Record> {
        self.exchange(LOAD, db, handle, |_| Ok(()), record)
    }
    fn commit(
        &mut self,
        db: WitnessId,
        handle: Handle,
        expected: Option<Head>,
        next: &Record,
    ) -> Result<()> {
        self.exchange(
            if expected.is_some() { UPDATE } else { INSERT },
            db,
            handle,
            |w| {
                if let Some(old) = expected {
                    write_head(w, old)?;
                }
                write_record(w, next)
            },
            |r| {
                if head(r)? == next.head {
                    Ok(())
                } else {
                    Err(Error::Integrity)
                }
            },
        )
    }
}

/// Process one authenticated connection. Never return a success to the
/// client before the backend reports durable commit.
pub fn serve(witness: &mut impl Witness, rx: impl Read, tx: impl Write) -> Result<()> {
    serve_requests(witness, rx, tx, false)
}

pub(super) fn serve_requests(
    witness: &mut impl Witness,
    mut rx: impl Read,
    mut tx: impl Write,
    single: bool,
) -> Result<()> {
    loop {
        let mut prefix = [0];
        if rx.read(&mut prefix).map_err(|_| Error::Unavailable)? == 0 {
            return Ok(());
        }
        if prefix[0] != MAGIC[0] || recv::<4>(&mut rx)? != MAGIC[1..] {
            return Err(Error::Integrity);
        }
        let [op] = recv(&mut rx)?;
        let request = recv::<32>(&mut rx)?;
        let db = recv(&mut rx)?;
        let handle = recv(&mut rx)?;
        let outcome = match op {
            LOAD => witness.load(db, handle),
            INSERT | UPDATE => {
                let previous = if op == UPDATE {
                    Some(head(&mut rx)?)
                } else {
                    None
                };
                let next = record(&mut rx)?;
                witness.commit(db, handle, previous, &next).map(|_| next)
            }
            _ => return Err(Error::Integrity),
        };
        send(&mut tx, MAGIC)?;
        send(&mut tx, &request)?;
        match outcome {
            Ok(x) => {
                send(&mut tx, &[0])?;
                if op == LOAD {
                    write_record(&mut tx, &x)?;
                } else {
                    write_head(&mut tx, x.head)?;
                }
            }
            Err(e) => send(
                &mut tx,
                &[match e {
                    Error::Conflict => 1,
                    Error::Missing => 2,
                    Error::Integrity => 3,
                    _ => 4,
                }],
            )?,
        }
        tx.flush().map_err(|_| Error::Unavailable)?;
        if single {
            return Ok(());
        }
    }
}
