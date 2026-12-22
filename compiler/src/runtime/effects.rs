//! The only external adapter. Route binding is a trusted host action.
//! A durable reservation is terminal on recovery, including after a crash.
use super::{frame, invalid, Mail, Operation, Reader, Result, State};
use crate::{parser_mode, policy::Policy, Release};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::Path,
};

#[derive(Clone, PartialEq)]
pub(super) struct Endpoint {
    path: String,
    device: u64,
    inode: u64,
    limit: u32,
}

pub(super) type Routes = BTreeMap<String, Endpoint>;

#[cfg(unix)]
fn identity(path: &Path) -> io::Result<(u64, u64)> {
    use std::{
        fs,
        os::unix::fs::{FileTypeExt, MetadataExt},
    };
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let dir = fs::symlink_metadata(parent)?;
    let socket = fs::symlink_metadata(path)?;
    // SAFETY: geteuid has no arguments or pointer requirements.
    let uid = unsafe { libc::geteuid() };
    if !path.is_absolute()
        || !dir.is_dir()
        || dir.mode() & 0o077 != 0
        || dir.uid() != uid
        || !socket.file_type().is_socket()
        || socket.uid() != uid
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok((socket.dev(), socket.ino()))
}

#[cfg(not(unix))]
fn identity(_: &Path) -> io::Result<(u64, u64)> {
    Err(io::ErrorKind::Unsupported.into())
}

fn limits(policy: &Policy) -> BTreeMap<&str, u32> {
    policy
        .scopes
        .iter()
        .filter_map(|s| s.datagram_limit.map(|n| (s.name.as_str(), n)))
        .collect()
}

pub(super) fn bind(policy: &Policy, sockets: Vec<(String, String)>) -> Result<Routes> {
    let mut required = limits(policy);
    let mut seen = BTreeSet::new();
    let mut routes = Routes::new();
    for (name, path) in sockets {
        let limit = required
            .remove(name.as_str())
            .ok_or("unknown or duplicate datagram grant")?;
        let (device, inode) = identity(Path::new(&path)).map_err(|_| {
            "expected an absolute socket path in a private owner-controlled directory"
        })?;
        if !seen.insert((device, inode)) {
            return Err("each datagram grant requires a distinct socket".into());
        }
        routes.insert(
            name,
            Endpoint {
                path,
                device,
                inode,
                limit,
            },
        );
    }
    if !required.is_empty() {
        return Err("missing --socket NAME PATH for a datagram capability".into());
    }
    Ok(routes)
}

pub(super) fn write(routes: &Routes, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "{}", routes.len())?;
    for (name, endpoint) in routes {
        frame(out, name)?;
        frame(out, &endpoint.path)?;
        writeln!(out, "{}\n{}", endpoint.device, endpoint.inode)?;
    }
    Ok(())
}

// Load without accessing a possibly offline peer. Recovery, reads and
// revocation must work even after the listener has disappeared.
pub(super) fn decode(r: &mut Reader<'_>, policy: &Policy) -> Result<Routes> {
    let mut required = limits(policy);
    let mut routes = Routes::new();
    let mut seen = BTreeSet::new();
    let n = r.number()?;
    if n == 0 || n != required.len() {
        return Err(invalid());
    }
    for _ in 0..n {
        let name = r.text()?;
        let limit = required.remove(name.as_str()).ok_or_else(invalid)?;
        let path = r.text()?;
        let device = r.line()?.parse().map_err(|_| invalid())?;
        let inode = r.line()?.parse().map_err(|_| invalid())?;
        if !Path::new(&path).is_absolute() || !seen.insert((device, inode)) {
            return Err(invalid());
        }
        routes.insert(
            name,
            Endpoint {
                path,
                device,
                inode,
                limit,
            },
        );
    }
    Ok(routes)
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Reserved,
    Submitted,
    Failed,
}

pub(super) struct Receipt {
    name: String,
    outcome: Outcome,
}

impl Receipt {
    fn label(&self) -> &'static str {
        match self.outcome {
            Outcome::Reserved => "reserved",
            Outcome::Submitted => "submitted",
            Outcome::Failed => "failed",
        }
    }
    pub(super) fn write(&self, out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "{} {}", self.name, self.label())
    }
    pub(super) fn decode(line: &str) -> Result<Option<Self>> {
        if line == "-" {
            return Ok(None);
        }
        let (name, label) = line.split_once(' ').ok_or_else(invalid)?;
        let outcome = match label {
            "reserved" => Outcome::Reserved,
            "submitted" => Outcome::Submitted,
            "failed" => Outcome::Failed,
            _ => return Err(invalid()),
        };
        Ok(Some(Self {
            name: name.to_owned(),
            outcome,
        }))
    }
    pub(super) fn report(&self, id: &str) {
        eprintln!(
            "EFFECT {id} grant={} transport=datagram status={} charged=1",
            self.name,
            self.label()
        );
    }
    pub(super) fn result(&self, id: &str) -> Result<bool> {
        self.report(id);
        if self.outcome == Outcome::Submitted {
            Ok(true)
        } else {
            Err("effect charged, delivery unconfirmed, no automatic retry".into())
        }
    }
}

// The wire format is a fixed, injective encoding of the optional Bool
// already checked by the solver. No operation ID or other metadata.
fn encode(slot: &Release, mail: &Mail) -> Result<u8> {
    if mail.len() != 1 {
        return Err(invalid());
    }
    match mail.get(&slot.receiver).map(String::as_str) {
        Some("absent\n") if slot.enabled.is_some() => Ok(0),
        Some("false\n") => Ok(1),
        Some("true\n") => Ok(2),
        _ => Err(invalid()),
    }
}

pub(super) fn validate_receipts(routes: &Routes, ops: &[Operation]) -> Result<()> {
    let mut remaining: BTreeMap<_, _> = routes.iter().map(|(n, e)| (n, e.limit)).collect();
    for op in ops {
        let program = parser_mode(&op.source, true)?.program()?;
        let slot = program.releases.iter().find(|s| s.emit);
        match (&op.receipt, &op.mail, slot) {
            (Some(receipt), Some(mail), Some(slot)) if slot.via.as_ref() == Some(&receipt.name) => {
                let n = remaining.get_mut(&receipt.name).ok_or_else(invalid)?;
                *n = n.checked_sub(1).ok_or_else(invalid)?;
                encode(slot, mail)?;
            }
            (None, None, _) | (None, Some(_), None) => {}
            _ => return Err(invalid()),
        }
    }
    Ok(())
}

// This value exists only in the process which durably reserved the effect.
// No Clone, no serialized form, and sending consumes it.
#[cfg_attr(not(unix), allow(dead_code))] // Only Unix implements the send.
struct Permit<'a> {
    endpoint: &'a Endpoint,
    byte: u8,
}

impl State {
    fn attempts(&self, name: &str) -> usize {
        self.ops
            .iter()
            .filter_map(|o| o.receipt.as_ref())
            .filter(|r| r.name == name)
            .count()
    }

    pub(super) fn effect_status(&self) {
        for (name, endpoint) in &self.routes {
            eprintln!(
                "DATAGRAM grant={name} charged={} limit={}",
                self.attempts(name),
                endpoint.limit
            );
        }
    }

    pub(super) fn has_capacity(&self, slot: &Release) -> Result<bool> {
        let name = slot.via.as_ref().ok_or_else(invalid)?;
        let endpoint = self.routes.get(name).ok_or_else(invalid)?;
        Ok(self.attempts(name) < endpoint.limit as usize)
    }

    fn reserve(&mut self, dir: &Path, mut op: Operation, slot: &Release) -> Result<Permit<'_>> {
        if !self.has_capacity(slot)? || self.ops.iter().any(|old| old.id == op.id) {
            return Err(invalid());
        }
        let name = slot.via.clone().ok_or_else(invalid)?;
        let endpoint = self.routes.get(&name).ok_or_else(invalid)?;
        let byte = encode(slot, op.mail.as_ref().ok_or_else(invalid)?)?;
        op.receipt = Some(Receipt {
            name,
            outcome: Outcome::Reserved,
        });
        self.ops.push(op);
        self.save(dir)?;
        Ok(Permit { endpoint, byte })
    }

    // Caller owns the session lock throughout reservation, send and receipt.
    pub(super) fn dispatch(&mut self, dir: &Path, op: Operation, slot: &Release) -> Result<bool> {
        let id = op.id.clone();
        let permit = self.reserve(dir, op, slot)?;
        let sent = permit.send_once().is_ok();
        let receipt = self
            .ops
            .last_mut()
            .and_then(|o| o.receipt.as_mut())
            .ok_or_else(invalid)?;
        receipt.outcome = if sent {
            Outcome::Submitted
        } else {
            Outcome::Failed
        };
        self.save(dir)
            .map_err(|_| "effect charged, final receipt uncertain, check receipt by ID")?;
        self.ops
            .last()
            .and_then(|o| o.receipt.as_ref())
            .ok_or_else(invalid)?
            .result(&id)
    }
}

impl Permit<'_> {
    #[cfg(unix)]
    fn send_once(self) -> io::Result<()> {
        use std::os::unix::net::UnixDatagram;
        let path = Path::new(&self.endpoint.path);
        let expected = (self.endpoint.device, self.endpoint.inode);
        if identity(path)? != expected {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let socket = UnixDatagram::unbound()?;
        socket.set_nonblocking(true)?;
        socket.connect(path)?;
        if identity(path)? != expected {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if socket.send(&[self.byte])? != 1 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn send_once(self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{capability::Grants, eval::Backend, policy, runtime, storage};
    use std::{env, fs, os::unix::net::UnixDatagram, process};

    // Real child exit, once on each side of send, without saving a final
    // outcome. The two snapshots must have identical replay semantics.
    #[test]
    fn interrupted_attempt_is_never_reissued() {
        const CHILD: &str = "RASPEL_TEST_RESERVED_EFFECT";
        const RULES: &str = "observer o budget 0; capability c to o budget 0 datagram 1;";
        const SOURCE: &str = "emit true to o via c;";
        if let Ok(stage) = env::var(CHILD) {
            let dir = env::current_dir().unwrap();
            let _lock = storage::lock(&dir, runtime::STATE).unwrap();
            let path = dir.join("s").to_str().unwrap().to_owned();
            let routes = bind(&policy::parse(RULES).unwrap().1, vec![("c".into(), path)]).unwrap();
            let mut state = State {
                timeline: None,
                backend: Backend::Rust,
                routes,
                rules: RULES.into(),
                inputs: String::new(),
                revoked: BTreeSet::new(),
                ops: vec![],
            };
            let op = Operation {
                epoch: 0,
                id: "id".into(),
                source: SOURCE.into(),
                at: 0,
                keep: false,
                mail: Some(Mail::from([("o".into(), "true\n".into())])),
                receipt: None,
            };
            let slot = parser_mode(SOURCE, true)
                .unwrap()
                .program()
                .unwrap()
                .releases
                .remove(0);
            let permit = state.reserve(&dir, op, &slot).unwrap();
            if stage == "after" {
                permit.send_once().unwrap();
            }
            process::exit(73);
        }
        let dir = env::temp_dir().join(format!("raspel-effect-{}", process::id()));
        for stage in ["before", "after"] {
            drop(storage::create(&dir).unwrap());
            let listener = UnixDatagram::bind(dir.join("s")).unwrap();
            listener.set_nonblocking(true).unwrap();
            let result = process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "runtime::effects::tests::interrupted_attempt_is_never_reissued",
                ])
                .env(CHILD, stage)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(73), "{result:?}");
            let grants = Grants::from_args(&["--grant".into(), "c".into()]).unwrap();
            let err = runtime::submit(&dir, "id", None, false, grants, false).unwrap_err();
            assert!(err.contains("delivery unconfirmed"));
            let (_lock, state) = runtime::load(&dir).unwrap();
            assert_eq!(state.generation(), 1);
            assert_eq!(state.attempts("c"), 1);
            let mut buf = [0; 2];
            if stage == "after" {
                assert_eq!(listener.recv(&mut buf).unwrap(), 1);
                assert_eq!(buf[0], 2);
            }
            assert_eq!(
                listener.recv(&mut buf).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            fs::remove_dir_all(&dir).unwrap();
        }
    }
}
