use raspel::api::{certify, Certificate};
use raspel_continuity::*;
use std::{
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};

const POLICY: &str = include_str!("../../examples/fees/fees.rpl");
const A: &str = include_str!("../../examples/fees/first.ras");
const B: &str = include_str!("../../examples/fees/second.ras");
const INIT: &str = "input balance: Int; reveal true to shop;";
const ID: &str = "synthetic-payroll-quorum";
const TIME: Duration = Duration::from_secs(10);

fn candidate<'a>(src: &str, cert: &'a Certificate) -> Candidate<'a> {
    Candidate::verify(POLICY, src, &cert.wasm, &cert.proof).unwrap()
}
fn keys(n: usize) -> Vec<Credentials> {
    (0..n)
        .map(|i| Credentials::generate([i as u8; 32]).unwrap())
        .collect()
}

#[derive(Default, Clone, Copy)]
enum Fault {
    #[default]
    None,
    Offline,
    Lie, // Acknowledge without persisting. Replay the last stored record.
    Forge,
    LoseAck(u64),
    DropWrite(u64),
}
#[derive(Default)]
struct State {
    fault: Fault,
    loads: usize,
    record: Option<Record>,
    writes: Vec<(Head, usize)>,
}
#[derive(Clone, Default)]
struct Node(Arc<Mutex<State>>);
impl Node {
    fn set(&self, f: Fault) {
        self.0.lock().unwrap().fault = f;
    }
    fn record(&self) -> Record {
        self.0.lock().unwrap().record.clone().unwrap()
    }
}
impl Witness for Node {
    fn load(&mut self, _: WitnessId, _: Handle) -> Result<Record, Error> {
        let mut s = self.0.lock().unwrap();
        s.loads += 1;
        if matches!(s.fault, Fault::Offline) {
            return Err(Error::Unavailable);
        }
        let mut r = s.record.clone().ok_or(Error::Missing)?;
        if matches!(s.fault, Fault::Forge) {
            r.head.revision = i64::MAX as u64;
            r.sealed[0] ^= 1;
        }
        Ok(r)
    }
    fn commit(
        &mut self,
        _: WitnessId,
        _: Handle,
        old: Option<Head>,
        next: &Record,
    ) -> Result<(), Error> {
        let mut s = self.0.lock().unwrap();
        let rev = next.head.revision;
        match s.fault {
            Fault::Offline => return Err(Error::Unavailable),
            Fault::Lie => return Ok(()),
            Fault::DropWrite(r) if r == rev => return Err(Error::Unavailable),
            _ => {}
        }
        if s.record.as_ref().map(|r| r.head) != old {
            return Err(Error::Conflict);
        }
        assert_eq!(rev, old.map_or(1, |h| h.revision + 1));
        s.record = Some(next.clone());
        s.writes.push((next.head, next.sealed.len()));
        if matches!(s.fault,Fault::LoseAck(r) if r==rev) {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
}
type Endpoint = Box<dyn Witness + Send>;
fn endpoints(nodes: &[Node]) -> Vec<Endpoint> {
    nodes
        .iter()
        .map(|n| Box::new(n.clone()) as Endpoint)
        .collect()
}
fn session<'a>(keys: &'a [Credentials], nodes: &[Node]) -> QuorumHistory<'a> {
    QuorumHistory::new(keys, ID, endpoints(nodes), TIME).unwrap()
}
fn enroll(h: &mut QuorumHistory<'_>) {
    let init = certify(POLICY, INIT).unwrap();
    assert_eq!(h.start(&candidate(INIT, &init)).unwrap().revision(), 1);
}

#[test]
fn one_honest_intersection_survives_lying_ack_replay_and_changing_outages() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes);
    enroll(&mut h);
    nodes[0].set(Fault::Lie);
    nodes[3].set(Fault::Offline);
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    assert_eq!(h.admit(&candidate(A, &a)).unwrap().revision(), 2);
    // First vote set 0,1,2. Second vote set 0,2,3. Only node 2 is
    // both honest and current. A majority of the returned copies is stale.
    nodes[1].set(Fault::Offline);
    nodes[3].set(Fault::None);
    let mut restored = session(&keys, &nodes);
    assert_eq!(
        restored.start(&candidate(B, &b)).err(),
        Some(Error::Conflict)
    );
    assert_eq!(restored.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    nodes[0].set(Fault::Offline);
    nodes[1].set(Fault::None);
    assert_eq!(restored.admit(&candidate(A, &a)).unwrap().revision(), 4);
    assert_eq!(restored.admit(&candidate(B, &b)).err(), Some(Error::Denied));
}

#[test]
fn two_dishonest_witnesses_cannot_outvote_the_only_current_copy() {
    let keys = keys(7);
    let nodes: [Node; 7] = Default::default();
    let mut h = session(&keys, &nodes);
    enroll(&mut h);
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    // 0 and 1 acknowledge without storing either write. The first charge
    // reaches honest positions 2, 3 and 4. Positions 5 and 6 remain stale.
    for n in &nodes[..2] {
        n.set(Fault::Lie);
    }
    for n in &nodes[5..] {
        n.set(Fault::Offline);
    }
    assert_eq!(h.admit(&candidate(A, &a)).unwrap().revision(), 2);

    // Four stale responses cannot authorize anything. The fifth member
    // carries the only current state across the two successful quorums.
    for n in &nodes[2..5] {
        n.set(Fault::Offline);
    }
    for n in &nodes[5..] {
        n.set(Fault::None);
    }
    let mut restored = session(&keys, &nodes);
    assert_eq!(
        restored.admit(&candidate(B, &b)).err(),
        Some(Error::NoQuorum)
    );
    nodes[4].set(Fault::None);
    assert_eq!(restored.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    for n in &nodes[..2] {
        n.set(Fault::Offline);
    }
    for n in &nodes[2..4] {
        n.set(Fault::None);
    }
    assert_eq!(restored.admit(&candidate(A, &a)).unwrap().revision(), 4);
}

#[test]
fn invalid_high_revision_does_not_poison_quorum_or_count_as_a_vote() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes);
    enroll(&mut h);
    nodes[1].set(Fault::Forge);
    let a = certify(POLICY, A).unwrap();
    let c = candidate(A, &a);
    assert_eq!(h.admit(&c).unwrap().revision(), 2);
    nodes[2].set(Fault::Offline);
    assert_eq!(h.admit(&c).err(), Some(Error::NoQuorum));
    nodes[2].set(Fault::None);
    nodes[1].0.lock().unwrap().record = Some(nodes[0].record());
    nodes[1].set(Fault::None);
    assert_eq!(h.admit(&c).unwrap().revision(), 3);
    assert_eq!(nodes[1].0.lock().unwrap().writes.len(), 2);
}

#[test]
fn failed_prepare_cannot_mint_accepts_and_retry_preserves_prefix() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes);
    enroll(&mut h);
    nodes[0].set(Fault::DropWrite(3));
    nodes[1].set(Fault::DropWrite(3));
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::NoQuorum));
    assert!(nodes.iter().all(|n| n.record().head.revision <= 3));
    for n in &nodes {
        n.set(Fault::None);
    }
    assert_eq!(h.admit(&candidate(A, &a)).unwrap().revision(), 2);
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
}

#[test]
fn lost_accept_replies_do_not_authorize_and_recovery_is_conservative() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes);
    enroll(&mut h);
    nodes[0].set(Fault::LoseAck(4));
    nodes[1].set(Fault::DropWrite(4));
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    assert_eq!(h.admit(&candidate(A, &a)).err(), Some(Error::NoQuorum));
    nodes[0].set(Fault::Offline);
    nodes[1].set(Fault::None);
    let mut retry = session(&keys, &nodes);
    assert_eq!(retry.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    assert_eq!(retry.admit(&candidate(A, &a)).unwrap().revision(), 4);
}

#[test]
fn seven_members_tolerate_two_outages_and_never_reduce_threshold() {
    let keys = keys(7);
    let nodes: [Node; 7] = Default::default();
    nodes[2].set(Fault::Offline);
    nodes[3].set(Fault::Offline);
    let mut h = session(&keys, &nodes);
    assert_eq!(h.threshold(), 5);
    let a = certify(POLICY, A).unwrap();
    assert_eq!(h.admit(&candidate(A, &a)).err(), Some(Error::Missing));
    enroll(&mut h);
    nodes[4].set(Fault::Offline);
    assert_eq!(h.admit(&candidate(A, &a)).err(), Some(Error::NoQuorum));
    nodes[2].set(Fault::None);
    nodes[3].set(Fault::None);
    nodes[5].set(Fault::Offline);
    assert_eq!(h.admit(&candidate(A, &a)).unwrap().revision(), 2);
}

#[test]
fn reject_duplicate_domains_changed_roster_and_changed_scope() {
    let mut keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    assert!(QuorumHistory::new(&keys[..3], ID, endpoints(&nodes[..3]), TIME).is_err());
    assert!(QuorumHistory::new(&keys, ID, endpoints(&nodes[..3]), TIME).is_err());
    assert!(QuorumHistory::new(&keys, ID, endpoints(&nodes), Duration::ZERO).is_err());
    enroll(&mut session(&keys, &nodes));
    let c = certify(POLICY, A).unwrap();
    let a = candidate(A, &c);
    let mut other = QuorumHistory::new(&keys, "other", endpoints(&nodes), TIME).unwrap();
    assert_eq!(other.admit(&a).err(), Some(Error::NoQuorum));
    drop(other);
    keys.swap(0, 1);
    assert_eq!(
        session(&keys, &nodes).admit(&a).err(),
        Some(Error::NoQuorum)
    );
    keys[1] = Credentials::generate([1; 32]).unwrap();
    assert!(QuorumHistory::new(&keys, ID, endpoints(&nodes), TIME).is_err());
}

#[test]
fn fixed_size_encrypted_writes_on_both_acceptance_and_denial() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes);
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    let _ = h.start(&candidate(A, &a)).unwrap();
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    let _ = h.admit(&candidate(A, &a)).unwrap();
    for (i, n) in nodes.iter().enumerate() {
        let r = n.record();
        let s = n.0.lock().unwrap();
        assert_eq!(s.writes.len(), 6);
        for (j, (head, len)) in s.writes.iter().enumerate() {
            assert_eq!(*len, SEALED_BYTES);
            assert_eq!(head.revision, j as u64 + 1);
            assert!(s.writes[..j].iter().all(|(x, _)| x.nonce != head.nonce));
        }
        assert!(!r.sealed.windows(ID.len()).any(|w| w == ID.as_bytes()));
        if i > 0 {
            assert_ne!(r.sealed, nodes[0].record().sealed);
        }
    }
}

struct Stall(mpsc::Receiver<()>);
impl Witness for Stall {
    fn load(&mut self, _: WitnessId, _: Handle) -> Result<Record, Error> {
        let _ = self.0.recv();
        Err(Error::Unavailable)
    }
    fn commit(
        &mut self,
        _: WitnessId,
        _: Handle,
        _: Option<Head>,
        _: &Record,
    ) -> Result<(), Error> {
        unreachable!()
    }
}

#[test]
fn hung_endpoint_does_not_own_the_round_deadline() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut peers = endpoints(&nodes);
    let (tx, rx) = mpsc::channel();
    peers[0] = Box::new(Stall(rx));
    let mut h = QuorumHistory::new(&keys, ID, peers, Duration::from_secs(1)).unwrap();
    let (done, wait) = mpsc::channel();
    let guard = thread::spawn(move || {
        let ok = wait.recv_timeout(Duration::from_secs(10)).is_ok();
        let _ = tx.send(());
        ok
    });
    enroll(&mut h);
    done.send(()).unwrap();
    assert!(guard.join().unwrap());
}

// Pause the first proposer in its accept round, with either no writes
// durable, an unconfirmed minority, or a full but unacknowledged quorum.
struct Pause {
    node: Node,
    durable: bool,
    ready: mpsc::Sender<()>,
    resume: mpsc::Receiver<()>,
}
impl Witness for Pause {
    fn load(&mut self, id: WitnessId, h: Handle) -> Result<Record, Error> {
        self.node.load(id, h)
    }
    fn commit(
        &mut self,
        id: WitnessId,
        h: Handle,
        old: Option<Head>,
        next: &Record,
    ) -> Result<(), Error> {
        if next.head.revision != 4 {
            return self.node.commit(id, h, old, next);
        }
        if self.durable {
            self.node.commit(id, h, old, next)?;
        }
        self.ready.send(()).unwrap();
        self.resume
            .recv_timeout(TIME)
            .map_err(|_| Error::Unavailable)?;
        if self.durable {
            Ok(())
        } else {
            self.node.commit(id, h, old, next)
        }
    }
}

#[test]
fn timed_out_accept_never_votes_on_retry_but_its_charge_survives() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    let (ready, wait) = mpsc::channel();
    let (go, resume) = mpsc::channel();
    let mut peers = endpoints(&nodes);
    peers[0] = Box::new(Pause {
        node: nodes[0].clone(),
        durable: true,
        ready,
        resume,
    });
    let mut h = QuorumHistory::new(&keys, ID, peers, Duration::from_secs(1))
        .unwrap()
        .with_encrypted_cache();
    enroll(&mut h);
    nodes[3].set(Fault::Offline);
    // Three accept writes are durable, but only two acknowledgments arrive.
    assert_eq!(h.admit(&candidate(A, &a)).err(), Some(Error::NoQuorum));
    wait.try_recv().unwrap();
    assert_eq!(nodes[0].record().head.revision, 4);
    // A second transport may not overlap the timed-out RPC.
    assert_eq!(
        h.reconnect([0; 32], Box::new(nodes[0].clone())),
        Err(Error::Unavailable)
    );
    // The old RPC is still blocked. Two live members cannot authorize B.
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::NoQuorum));
    nodes[3].set(Fault::None);
    // The three responsive members can proceed without the old ack.
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    go.send(()).unwrap();
    assert_eq!(h.admit(&candidate(A, &a)).unwrap().revision(), 4);
}

#[test]
fn later_prepare_fences_late_accepts_and_preserves_in_flight_quorums() {
    check_in_flight(false);
}

#[test]
fn fast_accepts_are_fenced_by_a_later_proposer() {
    check_in_flight(true);
}

fn check_in_flight(fast: bool) {
    let keys = keys(4);
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    for count in [0, 2, 3] {
        let nodes: [Node; 4] = Default::default();
        let mut later = session(&keys, &nodes);
        enroll(&mut later);
        let (ready, wait) = mpsc::channel();
        let mut guards = Vec::new();
        let peers = nodes
            .iter()
            .enumerate()
            .map(|(i, node)| {
                let (go, resume) = mpsc::channel();
                guards.push(go);
                Box::new(Pause {
                    node: node.clone(),
                    durable: i < count,
                    ready: ready.clone(),
                    resume,
                }) as Endpoint
            })
            .collect();
        let mut early = QuorumHistory::new(&keys, ID, peers, TIME).unwrap();
        if fast {
            early = early.with_fast_quorums();
        }
        thread::scope(|scope| {
            let t = scope.spawn(|| early.admit(&candidate(A, &a)).map(|x| x.revision()));
            for _ in 0..4 {
                wait.recv_timeout(TIME).unwrap();
            }
            let result = later.admit(&candidate(B, &b)).map(|x| x.revision());
            for go in guards {
                go.send(()).unwrap();
            }
            assert_eq!(
                result,
                if count == 0 {
                    Ok(2)
                } else {
                    Err(Error::Denied)
                }
            );
            assert_eq!(
                t.join().unwrap(),
                if count >= 3 {
                    Ok(2)
                } else {
                    Err(Error::NoQuorum)
                }
            );
        });
        let incompatible = if count == 0 {
            candidate(A, &a)
        } else {
            candidate(B, &b)
        };
        assert_eq!(later.admit(&incompatible).err(), Some(Error::Denied));
    }
}

#[test]
fn a_single_equivocator_cannot_connect_two_disjoint_honest_minorities() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes);
    enroll(&mut h);
    nodes[0].set(Fault::Lie);
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    for (i, c) in [(1, candidate(A, &a)), (2, candidate(B, &b))] {
        for (j, node) in nodes.iter().enumerate().skip(1) {
            node.set(if j == i { Fault::None } else { Fault::Offline });
        }
        assert_eq!(h.admit(&c).err(), Some(Error::NoQuorum));
    }
    for node in &nodes[1..] {
        node.set(Fault::None);
    }
    let _ = h.admit(&candidate(A, &a)).unwrap();
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
}

#[test]
fn stdio_cluster_handles_process_loss_and_catches_up_after_restart() {
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let paths: Vec<_> = (0..4)
        .map(|i| root.path().join(format!("{i}.db")))
        .collect();
    let keys: Vec<_> = paths
        .iter()
        .map(|path| Credentials::generate(Sqlite::create(path).unwrap().id()).unwrap())
        .collect();
    let spawn = |path: &Path| -> (Child, Endpoint) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_raspel-witness"))
            .arg("serve")
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let endpoint = Box::new(Channel::new(
            child.stdout.take().unwrap(),
            child.stdin.take().unwrap(),
        ));
        (child, endpoint)
    };
    let connect = || {
        let (children, peers): (Vec<_>, Vec<_>) = paths.iter().map(|p| spawn(p)).unzip();
        (
            QuorumHistory::new(&keys, ID, peers, TIME).unwrap(),
            children,
        )
    };
    let (mut h, mut children) = connect();
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    enroll(&mut h);
    children[0].kill().unwrap();
    children[0].wait().unwrap();
    assert_eq!(h.admit(&candidate(A, &a)).unwrap().revision(), 2);
    children[1].kill().unwrap();
    children[1].wait().unwrap();
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::NoQuorum));
    // Bring back one stopped process, keeping the two live transports
    // and the entire history in place. Its own checkpoint predates A.
    let id = Sqlite::open(&paths[0]).unwrap().id();
    let (mut child, endpoint) = spawn(&paths[0]);
    h.reconnect(id, endpoint).unwrap();
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    assert_eq!(h.threshold(), 3);
    drop(h);
    assert!(child.wait().unwrap().success());
    for child in &mut children[2..] {
        assert!(child.wait().unwrap().success());
    }
    let (mut h, mut children) = connect();
    children[2].kill().unwrap();
    children[2].wait().unwrap();
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    assert_eq!(h.admit(&candidate(A, &a)).unwrap().revision(), 5);
    drop(h);
    for (i, child) in children.iter_mut().enumerate() {
        if i != 2 {
            assert!(child.wait().unwrap().success());
        }
    }
}

#[test]
fn cached_approval_and_denial_keep_both_live_writes_and_skip_only_reads() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes).with_encrypted_cache();
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    let _ = h.start(&candidate(A, &a)).unwrap();
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    assert_eq!(h.admit(&candidate(A, &a)).unwrap().revision(), 3);
    for n in &nodes {
        let s = n.0.lock().unwrap();
        assert_eq!(s.loads, 1);
        assert_eq!(s.writes.len(), 6);
        assert!(s.writes.iter().all(|(_, size)| *size == SEALED_BYTES));
    }
    // Explicit enrollment never trusts a cached response.
    assert_eq!(h.start(&candidate(B, &b)).err(), Some(Error::Conflict));
    assert!(nodes.iter().all(|n| n.0.lock().unwrap().loads == 2));
}

#[test]
fn stale_cache_cannot_override_a_different_clients_charge() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut stale = session(&keys, &nodes).with_encrypted_cache();
    enroll(&mut stale);
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    nodes[0].set(Fault::Lie);
    nodes[1].set(Fault::Offline);
    let mut other = session(&keys, &nodes);
    assert_eq!(other.admit(&candidate(A, &a)).unwrap().revision(), 2);
    nodes[1].set(Fault::None);
    // Stale client has four encrypted records, one live liar, and only one
    // matching honest predecessor. Neither stale cache nor liar can vote twice.
    assert_eq!(stale.admit(&candidate(B, &b)).err(), Some(Error::NoQuorum));
    assert!(nodes.iter().all(|n| n.0.lock().unwrap().loads == 2));
    assert_eq!(stale.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    assert!(nodes.iter().all(|n| n.0.lock().unwrap().loads == 3));
}

#[test]
fn partial_cache_reads_only_missing_members_and_catches_up_returning_nodes() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    nodes[0].set(Fault::Offline);
    let mut h = session(&keys, &nodes).with_encrypted_cache();
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    let _ = h.start(&candidate(A, &a)).unwrap();
    nodes[0].set(Fault::None);
    nodes[1].set(Fault::Offline);
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    nodes[1].set(Fault::None);
    assert_eq!(h.admit(&candidate(A, &a)).unwrap().revision(), 3);
    assert_eq!(
        nodes.each_ref().map(|n| n.0.lock().unwrap().loads),
        [2, 2, 1, 1]
    );
}

#[test]
fn lost_cached_accept_acknowledgments_force_a_full_read_on_retry() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes).with_encrypted_cache();
    enroll(&mut h);
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    nodes[0].set(Fault::LoseAck(4));
    nodes[1].set(Fault::LoseAck(4));
    assert_eq!(h.admit(&candidate(A, &a)).err(), Some(Error::NoQuorum));
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    assert!(nodes.iter().all(|n| n.0.lock().unwrap().loads == 2));
}

#[test]
fn reconnect_keeps_membership_and_forces_a_fresh_read_for_one_member() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes).with_encrypted_cache();
    enroll(&mut h);
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    assert_eq!(
        h.reconnect([99; 32], Box::new(Node::default())),
        Err(Error::Invalid)
    );
    h.reconnect([1; 32], Box::new(nodes[1].clone())).unwrap();
    assert_eq!(h.admit(&candidate(A, &a)).unwrap().revision(), 2);
    assert_eq!(
        nodes.each_ref().map(|n| n.0.lock().unwrap().loads),
        [1, 2, 1, 1]
    );

    // The host accidentally supplies another database. Its identity
    // check fails on the next operation, so it cannot furnish a vote.
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let wrong = Sqlite::create(&dir.path().join("other.db")).unwrap();
    h.reconnect([1; 32], Box::new(wrong)).unwrap();
    nodes[2].set(Fault::Offline);
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::NoQuorum));
    h.reconnect([1; 32], Box::new(nodes[1].clone())).unwrap();
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    assert_eq!(h.threshold(), 3);
}

// Feed real RSPW requests into the server. After the accept is durable,
// substitute one field from the previous successful prepare acknowledgment.
mod wire_replay {
    use super::*;
    use std::io::{self, Cursor, Read, Write};

    #[derive(Clone, Default)]
    struct Response(Arc<Mutex<Cursor<Vec<u8>>>>);

    impl Read for Response {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.0.lock().unwrap().read(bytes)
        }
    }

    struct Replay {
        node: Node,
        input: Vec<u8>,
        output: Response,
        previous: Option<Vec<u8>>,
        field: std::ops::Range<usize>,
    }

    impl Write for Replay {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.input.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            let mut reply = Vec::new();
            serve(&mut self.node, &self.input[..], &mut reply).unwrap();
            self.input.clear();
            // Successful commit reply: magic, request ID, status, revision, nonce.
            if reply.len() == 70 && reply[37] == 0 {
                if let Some(prior) = &self.previous {
                    let field = self.field.clone();
                    assert_ne!(reply[field.clone()], prior[field.clone()]);
                    reply[field.clone()].copy_from_slice(&prior[field]);
                } else {
                    self.previous = Some(reply.clone());
                }
            }
            *self.output.0.lock().unwrap() = Cursor::new(reply);
            Ok(())
        }
    }

    #[test]
    fn prepare_receipt_fields_cannot_complete_a_later_accept() {
        let a = certify(POLICY, A).unwrap();
        let b = certify(POLICY, B).unwrap();
        // Keep the other two fields current so the test independently
        // exercises request correlation, exact revision and exact nonce.
        for field in [5..37, 38..46, 46..70] {
            let keys = keys(4);
            let nodes: [Node; 4] = Default::default();
            let mut peers = endpoints(&nodes);
            nodes[3].set(Fault::Offline);
            let output = Response::default();
            peers[0] = Box::new(Channel::new(
                output.clone(),
                Replay {
                    node: nodes[0].clone(),
                    input: Vec::new(),
                    output,
                    previous: None,
                    field,
                },
            ));
            let mut h = QuorumHistory::new(&keys, ID, peers, TIME).unwrap();
            assert_eq!(h.start(&candidate(A, &a)).err(), Some(Error::NoQuorum));
            assert_eq!(nodes[0].record().head.revision, 2);
            // The malformed stream must stay poisoned, even after the
            // other two voters have stored the pending disclosure.
            assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::NoQuorum));
            assert_eq!(nodes[0].0.lock().unwrap().loads, 1);
            h.reconnect([0; 32], Box::new(nodes[0].clone())).unwrap();
            assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
        }
    }
}

#[test]
fn long_lived_client_rejects_missing_and_replayed_heads_even_after_reconnect() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes).with_encrypted_cache();
    enroll(&mut h);
    let old = nodes[0].record();
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    let _ = h.admit(&candidate(A, &a)).unwrap();
    let current = nodes[0].record();
    nodes[1].set(Fault::Offline);
    for record in [None, Some(old)] {
        nodes[0].0.lock().unwrap().record = record;
        h.reconnect([0; 32], Box::new(nodes[0].clone())).unwrap();
        // Force a fresh read of the offline peer as well.
        h.reconnect([1; 32], Box::new(nodes[1].clone())).unwrap();
        assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::NoQuorum));
        assert_eq!(
            h.last_report(),
            QuorumReport {
                regressed: 1,
                predecessors: 0b1100,
                ..Default::default()
            }
        );
    }
    // A legitimate return at the remembered head is usable again.
    nodes[0].0.lock().unwrap().record = Some(current);
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    assert_eq!(h.last_report().regressed, 0);
    assert_eq!(h.last_report().accepted, 0b1101);
}

#[test]
fn same_revision_other_authenticated_nonce_does_not_count() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes);
    enroll(&mut h);
    let initial = nodes[0].record();
    let a = certify(POLICY, A).unwrap();
    let _ = h.admit(&candidate(A, &a)).unwrap();
    let head = nodes[0].record().head;
    // A faulty slot replays enrollment to a new proposer. The other three
    // keep the accepted prefix, but the faulty slot gets a second valid
    // ciphertext at the original physical revision with a different nonce.
    nodes[0].0.lock().unwrap().record = Some(initial);
    let _ = session(&keys, &nodes).admit(&candidate(A, &a)).unwrap();
    let other = nodes[0].record().head;
    assert_eq!(head.revision, other.revision);
    assert_ne!(head.nonce, other.nonce);
    let _ = h.admit(&candidate(A, &a)).unwrap();
    assert_eq!(
        h.last_report(),
        QuorumReport {
            regressed: 1,
            predecessors: 14,
            prepared: 14,
            accepted: 14,
            invalid: 0
        }
    );
}

#[test]
fn incomplete_attempt_keeps_acknowledged_heads_without_granting_authority() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes);
    enroll(&mut h);
    let old = nodes[0].record();
    let a = certify(POLICY, A).unwrap();
    nodes[2].set(Fault::LoseAck(4));
    nodes[3].set(Fault::Offline);
    assert_eq!(h.admit(&candidate(A, &a)).err(), Some(Error::NoQuorum));
    assert_eq!(
        h.last_report(),
        QuorumReport {
            predecessors: 7,
            prepared: 7,
            accepted: 3,
            ..Default::default()
        }
    );
    nodes[0].0.lock().unwrap().record = Some(old);
    nodes[2].set(Fault::None);
    nodes[3].set(Fault::None);
    let b = certify(POLICY, B).unwrap();
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    assert_eq!(h.last_report().regressed, 1);
    assert_eq!(h.last_report().accepted, 14);
}

#[test]
fn forged_revision_never_advances_a_floor_and_diagnostics_reset() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = PredicateHistory::new(&keys, endpoints(&nodes), TIME).unwrap();
    h.enroll().unwrap();
    let original = nodes[3].record();
    nodes[3]
        .0
        .lock()
        .unwrap()
        .record
        .as_mut()
        .unwrap()
        .head
        .revision += 100;
    h.admit(&[[1; 32]], [2; 32]).unwrap();
    assert_eq!(h.last_report().invalid, 8);
    assert_eq!(h.last_report().accepted, 7);
    nodes[3].0.lock().unwrap().record = Some(original);
    assert_eq!(h.admit(&[[1; 32]], [3; 32]), Err(Error::Denied));
    assert_eq!(
        h.last_report(),
        QuorumReport {
            predecessors: 15,
            prepared: 15,
            accepted: 15,
            ..Default::default()
        }
    );
}

#[test]
fn largest_roster_excludes_all_five_replays_before_counting_the_eleventh_vote() {
    let keys = keys(16);
    let nodes: [Node; 16] = Default::default();
    let mut h = PredicateHistory::new(&keys, endpoints(&nodes), TIME).unwrap();
    h.enroll().unwrap();
    for node in &nodes[11..] {
        node.set(Fault::Lie);
    }
    h.admit(&[[1; 32]], [2; 32]).unwrap();
    assert_eq!(h.last_report().accepted, u16::MAX);
    nodes[10].set(Fault::Offline);
    assert_eq!(h.admit(&[[1; 32]], [3; 32]), Err(Error::NoQuorum));
    assert_eq!(
        h.last_report(),
        QuorumReport {
            predecessors: 0x03ff,
            regressed: 0xf800,
            ..Default::default()
        }
    );
    nodes[10].set(Fault::None);
    assert_eq!(h.admit(&[[1; 32]], [3; 32]), Err(Error::Denied));
    assert_eq!(h.last_report().regressed, 0xf800);
    assert_eq!(h.last_report().accepted, 0x07ff);
}

// A late fourth reader must still be able to replace a fast reader that
// withholds its prepare or accept. No sleeps are used to order the calls.
struct DelayedRead {
    node: Node,
    wait: mpsc::Receiver<()>,
}
impl Witness for DelayedRead {
    fn load(&mut self, id: WitnessId, h: Handle) -> Result<Record, Error> {
        self.wait
            .recv_timeout(TIME)
            .map_err(|_| Error::Unavailable)?;
        self.node.load(id, h)
    }
    fn commit(
        &mut self,
        id: WitnessId,
        h: Handle,
        old: Option<Head>,
        next: &Record,
    ) -> Result<(), Error> {
        self.node.commit(id, h, old, next)
    }
}
struct Withhold {
    node: Node,
    revision: u64,
    notify: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}
impl Witness for Withhold {
    fn load(&mut self, id: WitnessId, h: Handle) -> Result<Record, Error> {
        self.node.load(id, h)
    }
    fn commit(
        &mut self,
        id: WitnessId,
        h: Handle,
        old: Option<Head>,
        next: &Record,
    ) -> Result<(), Error> {
        self.node.commit(id, h, old, next)?;
        if next.head.revision == self.revision {
            self.notify.send(()).map_err(|_| Error::Unavailable)?;
            self.release
                .recv_timeout(TIME)
                .map_err(|_| Error::Unavailable)?;
        }
        Ok(())
    }
}

#[test]
fn fast_late_reader_replaces_a_withholder_after_either_write() {
    for rev in [3, 4] {
        let keys = keys(4);
        let nodes: [Node; 4] = Default::default();
        PredicateHistory::new(&keys, endpoints(&nodes), TIME)
            .unwrap()
            .enroll()
            .unwrap();
        let (notify, wait) = mpsc::channel();
        let (go, release) = mpsc::channel();
        let mut peers = endpoints(&nodes);
        peers[0] = Box::new(Withhold {
            node: nodes[0].clone(),
            revision: rev,
            notify,
            release,
        });
        peers[3] = Box::new(DelayedRead {
            node: nodes[3].clone(),
            wait,
        });
        let mut h = PredicateHistory::new(&keys, peers, TIME)
            .unwrap()
            .with_fast_quorums();
        let (tx, rx) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(move || {
                let result = h.admit(&[[1; 32]], [2; 32]);
                let _ = tx.send((result, h.last_report()));
            });
            let (result, report) = rx
                .recv_timeout(Duration::from_secs(4))
                .expect("waited for withheld reply");
            assert_eq!(result, Ok(2));
            assert_eq!(report.accepted, 0b1110);
            assert_eq!(report.prepared, if rev == 3 { 0b1110 } else { 0b1111 });
            go.send(()).unwrap();
        });
        let mut fresh = PredicateHistory::new(&keys, endpoints(&nodes), TIME)
            .unwrap()
            .with_fast_quorums();
        assert_eq!(fresh.admit(&[[1; 32]], [3; 32]), Err(Error::Denied));
    }
}

#[test]
fn fast_ignores_forgery_and_never_lowers_the_threshold() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = PredicateHistory::new(&keys, endpoints(&nodes), TIME)
        .unwrap()
        .with_fast_quorums();
    assert_eq!(h.admit(&[[1; 32]], [2; 32]), Err(Error::Missing));
    assert!(nodes.iter().all(|n| n.0.lock().unwrap().writes.is_empty()));
    h.enroll().unwrap();
    nodes[0].set(Fault::Forge);
    nodes[1].set(Fault::Offline);
    assert_eq!(h.admit(&[[1; 32]], [2; 32]), Err(Error::NoQuorum));
    assert_eq!(h.last_report().invalid, 1);
    assert_eq!(h.last_report().prepared, 0);
    nodes[1].set(Fault::None);
    h.admit(&[[1; 32]], [2; 32]).unwrap();
    assert_eq!(h.last_report().accepted, 14);
}

#[test]
fn fast_cache_and_only_current_honest_witness_preserve_a_charge() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = session(&keys, &nodes)
        .with_fast_quorums()
        .with_encrypted_cache();
    enroll(&mut h);
    nodes[0].set(Fault::Lie);
    nodes[3].set(Fault::Offline);
    let a = certify(POLICY, A).unwrap();
    let b = certify(POLICY, B).unwrap();
    let _ = h.admit(&candidate(A, &a)).unwrap();
    assert_eq!(h.last_report().accepted, 7);
    nodes[1].set(Fault::Offline);
    nodes[3].set(Fault::None);
    let mut fresh = session(&keys, &nodes).with_fast_quorums();
    assert_eq!(fresh.admit(&candidate(B, &b)).err(), Some(Error::Denied));
    assert_eq!(fresh.last_report().accepted, 13);
    // Cached heads cannot replace conditional writes after another writer.
    assert_eq!(h.admit(&candidate(B, &b)).err(), Some(Error::NoQuorum));
    assert_eq!(h.last_report().accepted, 0);
}

#[test]
fn fast_two_acks_cannot_authorize_either_verdict_and_lost_reply_does_not_refund() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    let mut h = PredicateHistory::new(&keys, endpoints(&nodes), TIME)
        .unwrap()
        .with_fast_quorums();
    h.enroll().unwrap();
    nodes[0].set(Fault::LoseAck(4));
    nodes[3].set(Fault::Offline);
    assert_eq!(h.admit(&[[1; 32]], [2; 32]), Err(Error::NoQuorum));
    assert_eq!(h.last_report().accepted, 6);
    nodes[0].set(Fault::LoseAck(6));
    assert_eq!(h.admit(&[[1; 32]], [3; 32]), Err(Error::NoQuorum));
    assert_eq!(h.last_report().accepted, 6);
    nodes[0].set(Fault::None);
    assert_eq!(h.admit(&[[1; 32]], [3; 32]), Err(Error::Denied));
    assert_eq!(h.admit(&[[1; 32]], [2; 32]), Ok(5));
}

#[test]
fn fast_returns_while_read_is_still_blocked_and_keeps_quorum_on_retry() {
    let keys = keys(4);
    let nodes: [Node; 4] = Default::default();
    PredicateHistory::new(&keys, endpoints(&nodes), TIME)
        .unwrap()
        .enroll()
        .unwrap();
    let (release, wait) = mpsc::channel();
    let mut peers = endpoints(&nodes);
    peers[0] = Box::new(DelayedRead {
        node: nodes[0].clone(),
        wait,
    });
    let mut h = PredicateHistory::new(&keys, peers, TIME)
        .unwrap()
        .with_fast_quorums();
    let (tx, rx) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(move || {
            let result = h.admit(&[[1; 32]], [2; 32]);
            let report = h.last_report();
            let second = h.admit(&[[1; 32]], [3; 32]);
            let _ = tx.send((result, report, second, h.last_report()));
        });
        let (first, report, second, retry) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("waited for blocked read");
        assert_eq!(first, Ok(2));
        assert_eq!(second, Err(Error::Denied));
        for r in [report, retry] {
            assert_eq!((r.predecessors, r.prepared, r.accepted), (14, 14, 14));
        }
        release.send(()).unwrap();
    });
}
