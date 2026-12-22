//! Local reference monitor. The caller is a trusted host. Untrusted Raspel
//! source has no filesystem or transport operations. Only read emits stdout payloads.
//! A host-bound datagram is attempted only after a durable reservation.
pub(crate) mod bounded;
mod effects;
mod transition;
use super::{
    capability::{self, BoundProgram, Grants},
    eval::{self, Backend, Mail},
    policy, read, session, storage,
    symbolic::{HistoryPlan, SharedGuard},
    Result, USAGE,
};
use effects::{Receipt, Routes};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    io::{self, Write},
    path::Path,
};

use transition::Timeline;

const BOUNDED: &str = "raspel-runtime-v5-bounded1";
const EVOLVING: &str = "raspel-runtime-v4-transition1";
const EFFECTS: &str = "raspel-runtime-v3-effects1";
const STATE: &str = "state.rruntime";
// Bump on incompatible semantics as well as incompatible encodings. Old
// approvals cannot be used with a different interpretation of a program.
const MAGIC: &str = "raspel-runtime-v2";
const WASM: &str = "raspel-runtime-v2-wasm1";
const PROCESS: &str = "raspel-runtime-v2-wasm-process1";
const LEGACY: &str = "raspel-runtime-v1";

struct Operation {
    epoch: usize,
    id: String,
    source: String,
    // Number of prior commits when this exact source was approved.
    at: usize,
    keep: bool,
    mail: Option<Mail>,
    receipt: Option<Receipt>,
}

struct State {
    timeline: Option<Timeline>,
    backend: Backend,
    routes: Routes,
    rules: String,
    inputs: String,
    revoked: BTreeSet<String>,
    // Committed entries stay in commit order. Prepared entries carry no mail.
    ops: Vec<Operation>,
}

fn invalid() -> String {
    "invalid or incomplete runtime snapshot".into()
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

struct Reader<'a>(&'a str);
impl<'a> Reader<'a> {
    fn line(&mut self) -> Result<&'a str> {
        let (line, rest) = self.0.split_once('\n').ok_or_else(invalid)?;
        self.0 = rest;
        Ok(line)
    }
    fn number(&mut self) -> Result<usize> {
        self.line()?.parse().map_err(|_| invalid())
    }
    fn text(&mut self) -> Result<String> {
        let n = self.number()?;
        let (value, rest) = self.0.split_at_checked(n).ok_or_else(invalid)?;
        self.0 = rest;
        Ok(value.to_owned())
    }
}

fn frame(out: &mut impl Write, s: &str) -> io::Result<()> {
    writeln!(out, "{}", s.len())?;
    out.write_all(s.as_bytes())
}

impl State {
    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let version = match self.backend {
            Backend::Rust => MAGIC,
            Backend::Wasm => WASM,
            Backend::WasmProcess => PROCESS,
        };
        if !self.routes.is_empty() {
            writeln!(out, "{EFFECTS}")?;
        }
        if let Some(t) = &self.timeline {
            let header = if t.summary.is_some() {
                BOUNDED
            } else {
                EVOLVING
            };
            writeln!(out, "{header}\n{}", t.epoch)?;
            frame(out, &t.edge)?;
            if let Some(summary) = &t.summary {
                frame(out, summary)?;
            }
        } else {
            writeln!(out, "{version}")?;
        }
        frame(out, &self.rules)?;
        frame(out, &self.inputs)?;
        if !self.routes.is_empty() {
            effects::write(&self.routes, out)?;
        }
        writeln!(out, "{}", self.revoked.len())?;
        for name in &self.revoked {
            frame(out, name)?;
        }
        writeln!(out, "{}", self.ops.len())?;
        for op in &self.ops {
            if self.timeline.is_some() {
                writeln!(out, "{}", op.epoch)?;
            }
            writeln!(out, "{}\n{}\n{}", op.id, op.at, op.keep)?;
            frame(out, &op.source)?;
            if !self.routes.is_empty() {
                if let Some(receipt) = &op.receipt {
                    receipt.write(out)?;
                } else {
                    writeln!(out, "-")?;
                }
            }
            // Every program has at least one slot, even if absent.
            writeln!(out, "{}", op.mail.as_ref().map_or(0, Mail::len))?;
            if let Some(mail) = &op.mail {
                for (recipient, records) in mail {
                    frame(out, recipient)?;
                    frame(out, records)?;
                }
            }
        }
        Ok(())
    }

    fn decode(data: &str) -> Result<Self> {
        let mut r = Reader(data);
        let header = r.line()?;
        let external = header == EFFECTS;
        let version = if external { r.line()? } else { header };
        if external && matches!(version, LEGACY | EVOLVING | BOUNDED) {
            return Err(invalid());
        }
        let backend = match version {
            MAGIC | LEGACY | EVOLVING | BOUNDED => Backend::Rust,
            WASM => Backend::Wasm,
            PROCESS => Backend::WasmProcess,
            _ => return Err(invalid()),
        };
        let timeline = if matches!(version, EVOLVING | BOUNDED) {
            Some(Timeline {
                epoch: r.number()?,
                edge: r.text()?,
                summary: if version == BOUNDED {
                    Some(r.text()?)
                } else {
                    None
                },
            })
        } else {
            None
        };
        let rules = r.text()?;
        let inputs = r.text()?;
        let routes = if external {
            effects::decode(&mut r, &policy::parse_mode(&rules, true)?.1)?
        } else {
            Routes::new()
        };
        let mut revoked = BTreeSet::new();
        // Version 1 predates capabilities. Only pure legacy policies
        // can use those snapshots, never a grant-bearing policy.
        if version == LEGACY {
            if policy::parse_mode(&rules, true)?.1.requires_grants() {
                return Err(invalid());
            }
        } else {
            let n = r.number()?;
            if n > 0 {
                let (_, contract) = policy::parse_mode(&rules, true)?;
                for _ in 0..n {
                    let name = r.text()?;
                    if !contract.has_capability(&name) || !revoked.insert(name) {
                        return Err(invalid());
                    }
                }
            }
        }
        let mut ops = Vec::new();
        let mut ids = HashSet::new();
        let mut generation = 0;
        let mut last_epoch = 0;
        for _ in 0..r.number()? {
            let epoch = if let Some(t) = &timeline {
                let n = r.number()?;
                if n < last_epoch || n > t.epoch {
                    return Err(invalid());
                }
                n
            } else {
                0
            };
            last_epoch = epoch;
            let id = r.line()?;
            if !valid_id(id) || !ids.insert(id) {
                return Err(invalid());
            }
            let at = r.number()?;
            let keep = r.line()?.parse().map_err(|_| invalid())?;
            let source = r.text()?;
            let receipt = if external {
                Receipt::decode(r.line()?)?
            } else {
                None
            };
            let mut mail = Mail::new();
            for _ in 0..r.number()? {
                let recipient = r.text()?;
                let records = r.text()?;
                if !records.ends_with('\n') || mail.insert(recipient, records).is_some() {
                    return Err(invalid());
                }
            }
            let mail = if mail.is_empty() {
                if at > generation {
                    return Err(invalid());
                }
                None
            } else {
                if at != generation {
                    return Err(invalid());
                }
                generation += 1;
                Some(mail)
            };
            ops.push(Operation {
                epoch,
                id: id.into(),
                at,
                keep,
                source,
                mail,
                receipt,
            });
        }
        if !r.0.is_empty() {
            return Err(invalid());
        }
        if external {
            effects::validate_receipts(&routes, &ops)?;
        }
        Ok(Self {
            timeline,
            routes,
            backend,
            rules,
            inputs,
            revoked,
            ops,
        })
    }

    fn epoch(&self) -> usize {
        self.timeline.as_ref().map_or(0, |t| t.epoch)
    }

    fn generation(&self) -> usize {
        self.ops.iter().filter(|op| op.mail.is_some()).count()
    }

    fn save(&self, dir: &Path) -> Result<()> {
        storage::replace(dir, STATE, |out| self.write(out))
            .map_err(|e| format!("runtime commit: {e}"))
    }

    fn publish(
        &mut self,
        dir: &Path,
        mut op: Operation,
        prepare: bool,
        bound: BoundProgram,
        guard: Option<SharedGuard>,
    ) -> Result<bool> {
        let id = op.id.clone();
        if !prepare {
            // Evaluate the pinned source, never a second read of the caller's
            // path. Evaluation has no visible effects before the atomic save.
            let effect = bound.graph().releases.iter().find(|s| s.emit).cloned();
            let mail = eval::deliver(bound, &self.inputs, self.backend, guard)?;
            op.mail = Some(mail);
            if let Some(slot) = effect {
                return self.dispatch(dir, op, &slot);
            }
        }
        self.ops.push(op);
        self.save(dir)?;
        eprintln!("{} {id}", if prepare { "PREPARED" } else { "COMMITTED" });
        Ok(true)
    }
}

// Everything a proof can depend on except the immutable requested source.
// Drop the snapshot (including inputs) before starting the solver.
#[derive(PartialEq)]
struct Basis {
    routes: Routes,
    backend: Backend,
    at: usize,
    rules: String,
    timeline: Option<Timeline>,
    history: Vec<(usize, String)>,
}

impl Basis {
    fn from_state(state: &State) -> Self {
        Self {
            timeline: state.timeline.clone(),
            backend: state.backend,
            routes: state.routes.clone(),
            at: state.generation(),
            rules: state.rules.clone(),
            history: state
                .ops
                .iter()
                .filter(|op| op.mail.is_some() && op.keep)
                .map(|op| (op.epoch, op.source.clone()))
                .collect(),
        }
    }

    fn authorize(&self, source: &str, specialize: bool) -> Result<(bool, bool, HistoryPlan)> {
        if let Some(t) = &self.timeline {
            let (allowed, keep) = t.release(self, source)?;
            return Ok((allowed, keep, HistoryPlan::default()));
        }
        let extension = session::Extension::link(
            &self.rules,
            self.history.iter().map(|(_, s)| s.as_str()),
            Some(source),
        )?;
        let plan = if specialize {
            extension.specialize()
        } else {
            HistoryPlan::default()
        };
        // The live prefix has already passed admission. No new distinctions
        // in any scope implies every old invariant and every new request
        // decision follow from the same prefix. Nothing is refunded.
        if plan.redundant {
            return Ok((true, false, plan));
        }
        let (allowed, keep) = extension.check(false, false, false)?;
        Ok((allowed, keep, plan))
    }
}

fn load(dir: &Path) -> Result<(fs::File, State)> {
    #[cfg(unix)]
    private(dir, true)?;
    let lock = storage::lock(dir, STATE).map_err(|e| format!("cannot lock runtime: {e}"))?;
    let path = dir.join(STATE);
    #[cfg(unix)]
    private(&path, false)?;
    let data = fs::read_to_string(path).map_err(|e| format!("runtime snapshot: {e}"))?;
    Ok((lock, State::decode(&data)?))
}

fn submit(
    dir: &Path,
    id: &str,
    source: Option<String>,
    prepare: bool,
    grants: Grants,
    specialize: bool,
) -> Result<bool> {
    if !valid_id(id) {
        return Err("invalid operation ID".into());
    }
    let mut approval: Option<(Basis, bool, HistoryPlan)> = None;
    let mut tries = 0;
    loop {
        let (lock, mut state) = load(dir)?;
        if specialize && state.timeline.is_some() {
            return Err("--specialize-known requires fixed inputs".into());
        }
        if specialize && (state.backend != Backend::Rust || !state.routes.is_empty()) {
            return Err(
                "--specialize-known requires a Rust runtime without external effects".into(),
            );
        }
        let prior = state.ops.iter().position(|op| op.id == id);
        if let Some(i) = prior {
            let old = &state.ops[i];
            if source.as_ref().is_some_and(|s| s != &old.source) {
                return Err("operation ID already bound to another program".into());
            }
            if old.mail.is_some() {
                if let Some(receipt) = &old.receipt {
                    return receipt.result(id);
                }
                eprintln!("ALREADY COMMITTED {id}");
                return Ok(true);
            }
            if specialize {
                return Err(
                    "--specialize-known requires a fresh run, use commit for a prepared ID".into(),
                );
            }
            if old.at != state.generation() || old.epoch != state.epoch() {
                return Err("stale approval: history advanced, submit under a new ID".into());
            }
        }
        // Rebind on every lock acquisition, including after the solver
        // returns. Revocation need not advance the disclosure generation.
        let src = prior
            .map(|i| state.ops[i].source.as_str())
            .or(source.as_deref())
            .ok_or("unknown operation ID")?;
        let Some(bound) =
            grants.bind(&state.rules, src, &state.revoked, state.timeline.is_none())?
        else {
            eprintln!("DENIED | missing, extra or revoked capability");
            return Ok(false);
        };
        if let Some(slot) = bound.graph().releases.iter().find(|s| s.emit) {
            if !state.has_capacity(slot)? {
                eprintln!("DENIED | datagram attempt limit exhausted");
                return Ok(false);
            }
        }
        // Bounded admission is local and runs under the publication lock.
        // Recompute a prepared change at commit after validating its epoch,
        // generation and grants. No draft summary is visible before commit.
        if let Some((saved, edge)) = state
            .timeline
            .as_ref()
            .and_then(|t| t.summary.as_ref().map(|s| (s, &t.edge)))
        {
            if prepare && prior.is_some() {
                eprintln!("ALREADY PREPARED {id}");
                return Ok(true);
            }
            let Some(next) =
                bounded::release(saved, bound.graph(), bound.policy(), &state.rules, edge)?
            else {
                eprintln!("DENIED | no release committed");
                return Ok(false);
            };
            let op = Operation {
                epoch: state.epoch(),
                id: id.into(),
                source: src.to_owned(),
                at: state.generation(),
                keep: next != *saved,
                mail: None,
                receipt: None,
            };
            if let Some(i) = prior {
                state.ops.remove(i);
            }
            if !prepare {
                state.timeline.as_mut().unwrap().summary = Some(next);
            }
            return state.publish(dir, op, prepare, bound, None);
        }
        if let Some(i) = prior {
            if prepare {
                eprintln!("ALREADY PREPARED {id}");
                return Ok(true);
            }
            let op = state.ops.remove(i);
            return state.publish(dir, op, false, bound, None);
        }
        let src = source.as_deref().ok_or("unknown operation ID")?;
        // A previously charged, identical deterministic emit adds no new
        // distinction to any scope. The concrete attempt still needs a fresh
        // grant binding, capacity, evaluation and durable reservation.
        if !prepare
            && state
                .ops
                .iter()
                .any(|o| o.receipt.is_some() && o.source == src)
        {
            let op = Operation {
                epoch: state.epoch(),
                id: id.into(),
                source: src.to_owned(),
                at: state.generation(),
                keep: false,
                mail: None,
                receipt: None,
            };
            return state.publish(dir, op, false, bound, None);
        }
        let basis = Basis::from_state(&state);
        if let Some((proved, keep, plan)) = approval.take() {
            if proved == basis {
                let op = Operation {
                    epoch: state.epoch(),
                    id: id.into(),
                    source: src.to_owned(),
                    at: basis.at,
                    keep,
                    mail: None,
                    receipt: None,
                };
                if specialize {
                    // Report proof choices only, never the guard result.
                    eprintln!(
                        "PERSISTENT | reused={} guard={}",
                        usize::from(plan.redundant),
                        usize::from(plan.guard.is_some())
                    );
                }
                return state.publish(dir, op, prepare, bound, plan.guard);
            }
        }
        // Check the guest shape before spending work on SMT. This does
        // not execute guest code or consume any private input values.
        let backend = state.backend;
        // A slow solver must not block a prepared commit or a mailbox read.
        // On return we must compare the exact proof context under the lock.
        drop(state);
        #[cfg_attr(target_os = "unknown", allow(clippy::drop_non_drop))]
        // No file handles on bare Wasm.
        drop(lock);
        backend.preflight(bound.graph())?;
        drop(bound);
        if tries == 3 {
            return Err("history changed repeatedly, retry submission".into());
        }
        tries += 1;
        let (allowed, keep, plan) = basis.authorize(src, specialize)?;
        if !allowed {
            eprintln!("DENIED | no release committed");
            return Ok(false);
        }
        approval = Some((basis, keep, plan));
    }
}

fn init(
    policy_path: &str,
    dir: &Path,
    strict: bool,
    backend: Backend,
    sockets: Vec<(String, String)>,
    edge: Option<String>,
    bounded: bool,
) -> Result<bool> {
    let rules = read(policy_path)?;
    let (graph, contract) = policy::parse_mode(&rules, edge.is_none())?;
    if strict && !contract.requires_grants() {
        return Err("expected at least one capability in the runtime policy".into());
    }
    if bounded && edge.is_none() {
        return Err("--bounded requires --transition".into());
    }
    // An absolute floor must already hold before the first operation.
    // Check every possible baseline without reading a concrete input.
    if !bounded
        && (graph.has_arithmetic()
            || edge.is_some()
            || contract.scopes.iter().any(|s| !s.minimums.is_empty()))
        && !super::symbolic::verify(&graph, &contract, false, false)?
    {
        if graph.has_arithmetic() {
            eprintln!("DENIED | baseline arithmetic or disclosure check failed");
        } else {
            eprintln!("DENIED | minimum not met at baseline");
        }
        return Ok(false);
    }
    let timeline = if let Some(edge) = edge {
        if backend != Backend::Rust
            || !sockets.is_empty()
            || contract.scopes.iter().any(|s| s.datagram_limit.is_some())
        {
            return Err("transitions require the Rust mailbox runtime".into());
        }
        if bounded {
            let Some(summary) = bounded::init(&rules, &edge)? else {
                eprintln!("DENIED | minimum not met at baseline");
                return Ok(false);
            };
            Some(Timeline {
                edge,
                epoch: 0,
                summary: Some(summary),
            })
        } else {
            Some(Timeline::new(&rules, edge, (&graph, &contract))?)
        }
    } else {
        None
    };
    let routes = effects::bind(&contract, sockets)?;
    backend.probe()?;
    let inputs = io::read_to_string(io::stdin()).map_err(|_| "expected UTF-8 input")?;
    eval::validate(&graph, &contract, &inputs)?;
    let state = State {
        timeline,
        routes,
        backend,
        rules,
        inputs,
        revoked: BTreeSet::new(),
        ops: vec![],
    };
    let _lock = storage::create(dir)
        .map_err(|e| format!("runtime requires a new private directory: {e}"))?;
    state.save(dir)?;
    if state.timeline.is_some() {
        eprintln!("INITIALIZED | epoch=0, local plaintext storage");
    } else {
        eprintln!("INITIALIZED | fixed inputs, local plaintext storage");
    }
    Ok(true)
}

#[cfg(unix)]
fn private(path: &Path, directory: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let m = fs::symlink_metadata(path).map_err(|e| format!("runtime metadata: {e}"))?;
    if !(if directory { m.is_dir() } else { m.is_file() }) || m.permissions().mode() & 0o077 != 0 {
        return Err("runtime requires private local files and directory".into());
    }
    Ok(())
}

pub fn driver(args: &[String]) -> Result<bool> {
    if !cfg!(unix) {
        return Err("local runtime requires Unix private file modes".into());
    }
    if let [cmd, flags @ .., p, d] = args {
        if cmd == "init" {
            let mut strict = false;
            let mut backend = None;
            let mut sockets = vec![];
            let mut edge = None;
            let mut bounded = false;
            let mut rest = flags;
            while !rest.is_empty() {
                match rest {
                    [flag, tail @ ..] if flag == "--require-capabilities" && !strict => {
                        strict = true;
                        rest = tail;
                    }
                    [flag, tail @ ..] if flag == "--bounded" && !bounded => {
                        bounded = true;
                        rest = tail;
                    }
                    [flag, path, tail @ ..] if flag == "--transition" && edge.is_none() => {
                        edge = Some(read(path)?);
                        rest = tail;
                    }
                    [flag, name, path, tail @ ..] if flag == "--socket" => {
                        sockets.push((name.clone(), path.clone()));
                        rest = tail;
                    }
                    [flag, name, tail @ ..] if flag == "--backend" && backend.is_none() => {
                        backend = Some(match name.as_str() {
                            "rust" => Backend::Rust,
                            "wasm" => Backend::Wasm,
                            "wasm-process" => Backend::WasmProcess,
                            _ => return Err("expected --backend rust, wasm or wasm-process".into()),
                        });
                        rest = tail;
                    }
                    _ => return Err(USAGE.into()),
                }
            }
            return init(
                p,
                Path::new(d),
                strict,
                backend.unwrap_or(Backend::Rust),
                sockets,
                edge,
                bounded,
            );
        }
    }
    let [cmd, dir, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    let dir = Path::new(dir);
    match (cmd.as_str(), rest) {
        ("advance", [expected]) => {
            return transition::advance(
                dir,
                expected.parse().map_err(|_| "expected an epoch number")?,
            );
        }
        ("prepare" | "run", [id, path, args @ ..]) => {
            let specialize =
                cmd == "run" && args.first().is_some_and(|arg| arg == "--specialize-known");
            return submit(
                dir,
                id,
                Some(read(path)?),
                cmd == "prepare",
                Grants::from_args(&args[usize::from(specialize)..])?,
                specialize,
            );
        }
        ("commit", [id, args @ ..]) => {
            return submit(dir, id, None, false, Grants::from_args(args)?, false)
        }
        _ => {}
    }
    let (lock, mut state) = load(dir)?;
    match (cmd.as_str(), rest) {
        ("revoke", [name]) => {
            let (_, contract) = policy::parse_mode(&state.rules, true)?;
            if !contract.has_capability(name) {
                return Err("expected a declared capability".into());
            }
            if state.revoked.insert(name.clone()) {
                state.save(dir)?;
            }
            eprintln!("REVOKED {name}");
            Ok(true)
        }
        ("status", []) => {
            let generation = state.generation();
            let (mut prepared, mut blocked) = (0, 0);
            for op in state
                .ops
                .iter()
                .filter(|o| o.mail.is_none() && o.at == generation && o.epoch == state.epoch())
            {
                let (mut graph, mut contract) = policy::parse_mode(&state.rules, true)?;
                contract.link(&mut graph, super::parser_mode(&op.source, true)?.program()?)?;
                if capability::uses_revoked(&contract, &state.revoked) {
                    blocked += 1;
                } else {
                    prepared += 1;
                }
            }
            let stale = state.ops.len() - generation - prepared - blocked;
            eprintln!("RUNTIME | committed={generation} prepared={prepared} stale={stale} blocked={blocked} revoked={} backend={}",state.revoked.len(), state.backend.name());
            if let Some(t) = &state.timeline {
                if let Some(summary) = &t.summary {
                    eprintln!(
                        "TIMELINE | epoch={} bounded proof_bytes={}",
                        t.epoch,
                        summary.len()
                    );
                    return Ok(true);
                }
                let retained = state
                    .ops
                    .iter()
                    .filter(|o| o.mail.is_some() && o.keep)
                    .count();
                eprintln!(
                    "TIMELINE | epoch={} retained={} reused={}",
                    t.epoch,
                    retained,
                    generation - retained
                );
            }
            state.effect_status();
            Ok(true)
        }
        ("receipt", [id]) => {
            let receipt = state
                .ops
                .iter()
                .find(|o| o.id == *id)
                .and_then(|o| o.receipt.as_ref())
                .ok_or("no effect receipt for this ID")?;
            receipt.report(id);
            Ok(true)
        }
        ("read", [id, recipient]) => {
            let records = state
                .ops
                .iter()
                .find(|o| o.id == *id)
                .and_then(|op| op.mail.as_ref())
                .and_then(|m| m.get(recipient))
                .ok_or("no committed records for this operation and recipient")?;
            // Finish a possible post-rename recovery before making data visible.
            fs::File::open(dir)
                .and_then(|f| f.sync_all())
                .map_err(|e| e.to_string())?;
            #[cfg_attr(target_os = "unknown", allow(clippy::drop_non_drop))]
            // No file handles on bare Wasm.
            drop(lock);
            io::stdout()
                .lock()
                .write_all(records.as_bytes())
                .map_err(|e| e.to_string())?;
            Ok(true)
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_is_framed_and_fails_on_truncation() {
        let state = State {
            timeline: None,
            backend: Backend::Wasm,
            routes: Routes::new(),
            inputs: "αβ\n".into(),
            rules: "rules\n".into(),
            revoked: BTreeSet::new(),
            ops: vec![
                Operation {
                    epoch: 0,
                    id: "accepted".into(),
                    source: "program\n".into(),
                    at: 0,
                    keep: true,
                    receipt: None,
                    mail: Some(Mail::from([("a".into(), "false\nabsent\n".into())])),
                },
                Operation {
                    epoch: 0,
                    id: "candidate".into(),
                    source: "second".into(),
                    at: 1,
                    keep: false,
                    mail: None,
                    receipt: None,
                },
            ],
        };
        let mut bytes = Vec::new();
        state.write(&mut bytes).unwrap();
        let data = String::from_utf8(bytes).unwrap();
        let recovered = State::decode(&data).unwrap();
        assert!(recovered.backend == Backend::Wasm);
        assert_eq!(recovered.inputs, state.inputs);
        assert_eq!(recovered.generation(), 1);
        assert_eq!(recovered.ops[0].mail, state.ops[0].mail);
        assert!(recovered.ops[1].mail.is_none());
        for (i, _) in data.char_indices() {
            assert!(State::decode(&data[..i]).is_err());
        }
        assert!(State::decode(&data.replace("candidate", "accepted")).is_err());
        assert!(State::decode(&(data + "trailing")).is_err());
    }
}
