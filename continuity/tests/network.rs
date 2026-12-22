//! Real processes, TCP and mutual TLS. Ephemeral identities only.
use raspel::api::certify;
use raspel_continuity::{
    tls::Remote, Candidate, Credentials, Error, QuorumHistory, Sqlite, Witness,
};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use std::{
    fs,
    io::{BufRead, BufReader},
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(10);
const HOST: &str = "witness.test";
const POLICY: &str = include_str!("../../examples/fees/fees.rpl");
const FIRST: &str = include_str!("../../examples/fees/first.ras");
const SECOND: &str = include_str!("../../examples/fees/second.ras");

fn provision(dir: &Path) {
    let mut ca = CertificateParams::new(vec![]).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate().unwrap();
    let root = ca.self_signed(&key).unwrap();
    let issuer = Issuer::new(ca, key);
    for name in ["client", "server", "other"] {
        let folder = dir.join(name);
        fs::create_dir_all(&folder).unwrap();
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec![HOST.into()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();
        fs::write(folder.join("ca.der"), root.der()).unwrap();
        fs::write(folder.join("cert.der"), cert.der()).unwrap();
        fs::write(folder.join("key.der"), key.serialize_der()).unwrap();
    }
    for (local, peer) in [
        ("client", "server"),
        ("server", "client"),
        ("other", "server"),
    ] {
        fs::copy(
            dir.join(peer).join("cert.der"),
            dir.join(local).join("peer.der"),
        )
        .unwrap();
    }
}

struct Node {
    dir: PathBuf,
    child: Child,
    addr: SocketAddr,
}
impl Node {
    fn launch(dir: PathBuf) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_raspel-witness"))
            .arg("serve-tls")
            .arg(dir.join("store.db"))
            .arg("127.0.0.1:0")
            .arg(dir.join("server"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        Self {
            dir,
            child,
            addr: line.trim().parse().unwrap(),
        }
    }
    fn connect(&self) -> Remote {
        Remote::new(self.addr, HOST, &self.dir.join("client"), LIMIT).unwrap()
    }
    fn stop(&mut self) {
        let _ = self.child.kill();
        self.child.wait().unwrap();
    }
}
impl Drop for Node {
    fn drop(&mut self) {
        self.stop();
    }
}

#[test]
fn network_quorum_changing_outages_preserve_history() {
    let tmp = tempfile::tempdir().unwrap();
    let mut keys = vec![];
    let mut nodes = vec![];
    let mut ids = vec![];
    for i in 0..4 {
        let dir = tmp.path().canonicalize().unwrap().join(i.to_string());
        provision(&dir);
        let id = Sqlite::create(&dir.join("store.db")).unwrap().id();
        ids.push(id);
        keys.push(Credentials::generate(id).unwrap());
        nodes.push(Node::launch(dir));
    }
    let clients = nodes
        .iter()
        .map(|n| Box::new(n.connect()) as Box<dyn Witness + Send>)
        .collect();
    let mut history = QuorumHistory::new(&keys, "wallet", clients, Duration::from_secs(15))
        .unwrap()
        .with_encrypted_cache();
    let a = certify(POLICY, FIRST).unwrap();
    let b = certify(POLICY, SECOND).unwrap();
    let first = Candidate::verify(POLICY, FIRST, &a.wasm, &a.proof).unwrap();
    let second = Candidate::verify(POLICY, SECOND, &b.wasm, &b.proof).unwrap();
    nodes[3].stop();
    assert_eq!(history.start(&first).unwrap().revision(), 1);
    nodes[0].stop();
    assert_eq!(history.admit(&second).err(), Some(Error::NoQuorum));
    nodes[3] = Node::launch(nodes[3].dir.clone());
    history
        .reconnect(ids[3], Box::new(nodes[3].connect()))
        .unwrap();
    assert_eq!(history.admit(&second).err(), Some(Error::Denied));
    nodes[1].stop();
    nodes[0] = Node::launch(nodes[0].dir.clone());
    history
        .reconnect(ids[0], Box::new(nodes[0].connect()))
        .unwrap();
    assert!(history.admit(&first).unwrap().revision() >= 3);
}

#[test]
fn same_issuer_wrong_pins_and_wrong_name_get_no_vote() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    provision(&dir);
    let db = Sqlite::create(&dir.join("store.db")).unwrap().id();
    let node = Node::launch(dir.clone());
    let mut wrong_client = Remote::new(node.addr, HOST, &dir.join("other"), LIMIT).unwrap();
    assert!(matches!(
        wrong_client.load(db, [0; 32]),
        Err(Error::Unavailable)
    ));
    let mut wrong_name =
        Remote::new(node.addr, "different.test", &dir.join("client"), LIMIT).unwrap();
    assert!(matches!(
        wrong_name.load(db, [0; 32]),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        node.connect().load(db, [0; 32]),
        Err(Error::Missing)
    ));
    fs::copy(dir.join("other/cert.der"), dir.join("client/peer.der")).unwrap();
    assert!(matches!(
        node.connect().load(db, [0; 32]),
        Err(Error::Integrity)
    ));
}

#[test]
fn handshake_has_a_deadline() {
    let tmp = tempfile::tempdir().unwrap();
    provision(tmp.path());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut remote = Remote::new(
        listener.local_addr().unwrap(),
        HOST,
        &tmp.path().join("client"),
        Duration::from_millis(150),
    )
    .unwrap();
    let start = Instant::now();
    assert!(matches!(
        remote.load([1; 32], [2; 32]),
        Err(Error::Unavailable)
    ));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn native_predicate_bridge_restarts_and_blocks_after_two_outages() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let mut nodes = Vec::new();
    let mut roster = String::new();
    for i in 0..4 {
        let dir = root.join(format!("host{i}"));
        provision(&dir);
        let id = Sqlite::create(&dir.join("store.db")).unwrap().id();
        let client = root.join(i.to_string());
        fs::rename(dir.join("client"), &client).unwrap();
        fs::write(
            client.join("session.bin"),
            Credentials::generate(id).unwrap().as_secret_bytes(),
        )
        .unwrap();
        let node = Node::launch(dir);
        roster.push_str(&format!("{} {HOST}\n", node.addr));
        nodes.push(node);
    }
    fs::write(root.join("members"), roster).unwrap();
    let bridge = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_raspel-bridge"));
        cmd.env("RASPEL_ROSTER", &root);
        cmd
    };
    let admit = |group: &[u8], predicate: u8| {
        let subjects = group
            .iter()
            .map(|s| format!("{s:02x}").repeat(32))
            .collect::<Vec<_>>();
        let nonce = "a0".repeat(32);
        let req=serde_json::to_vec(&serde_json::json!({"version":1, "nonce":nonce,"subjects":subjects,"predicate":format!("{predicate:02x}").repeat(32)})).unwrap();
        let mut child = bridge()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(&(req.len() as u32).to_ne_bytes()).unwrap();
        input.write_all(&req).unwrap();
        drop(input);
        let output = child.wait_with_output().unwrap();
        if !output.status.success() {
            assert!(output.stdout.is_empty());
            return None;
        }
        let (header, payload) = output.stdout.split_at(4);
        assert_eq!(header, (payload.len() as u32).to_ne_bytes());
        let answer: serde_json::Value = serde_json::from_slice(payload).unwrap();
        assert_eq!(answer["version"], 1);
        assert_eq!(answer["nonce"], nonce);
        Some(answer["allowed"].as_bool().unwrap())
    };
    assert_eq!(admit(&[1, 2], 7), None);
    assert!(bridge().arg("--enroll").status().unwrap().success());
    assert_eq!(admit(&[1, 2], 7), Some(true));
    assert!(!bridge().arg("--enroll").output().unwrap().status.success());
    nodes[0].stop();
    assert_eq!(admit(&[1, 2], 8), Some(false));
    assert_eq!(admit(&[2, 3], 7), Some(false));
    assert_eq!(admit(&[3], 8), Some(true));
    assert_eq!(admit(&[2, 1], 7), Some(true));
    assert_eq!(admit(&[1, 1], 7), None);
    nodes[1].stop();
    assert_eq!(admit(&[2, 1], 7), None);
}
