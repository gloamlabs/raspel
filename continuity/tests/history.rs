use raspel::api::{certify, Certificate};
use raspel_continuity::*;
use std::{
    path::Path,
    process::{Command, Stdio},
    sync::Barrier,
    thread,
};

const POLICY: &str = include_str!("../../examples/fees/fees.rpl");
const A: &str = include_str!("../../examples/fees/first.ras");
const B: &str = include_str!("../../examples/fees/second.ras");
const NEUTRAL: &str = "input balance: Int; reveal true to shop;";
const ID: &str = "synthetic-wallet-session";

fn candidate<'a>(src: &str, cert: &'a Certificate) -> Candidate<'a> {
    Candidate::verify(POLICY, src, &cert.wasm, &cert.proof).unwrap()
}

fn fixture() -> (tempfile::TempDir, Sqlite, Credentials) {
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let db = Sqlite::create(&dir.path().join("w.db")).unwrap();
    let key = Credentials::generate(db.id()).unwrap();
    (dir, db, key)
}

fn handle(key: &Credentials) -> Handle {
    key.as_secret_bytes()[32..64].try_into().unwrap()
}

// Keep the actual durable transaction in every fault-injection test.
struct Intercept<'a> {
    db: Sqlite,
    gate: Option<&'a Barrier>,
    replay: Option<Record>,
    lose_ack: bool,
}
impl<'a> Intercept<'a> {
    fn new(db: Sqlite) -> Self {
        Self {
            db,
            gate: None,
            replay: None,
            lose_ack: false,
        }
    }
}
impl Witness for Intercept<'_> {
    fn load(&mut self, id: WitnessId, h: Handle) -> Result<Record, Error> {
        if let Some(record) = self.replay.take() {
            return Ok(record);
        }
        let r = self.db.load(id, h)?;
        if let Some(gate) = self.gate {
            gate.wait();
        }
        Ok(r)
    }
    fn commit(
        &mut self,
        id: WitnessId,
        h: Handle,
        old: Option<Head>,
        next: &Record,
    ) -> Result<(), Error> {
        self.db.commit(id, h, old, next)?;
        if self.lose_ack {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
}

#[test]
fn concurrent_incompatible_answers_have_one_winner() {
    let (dir, mut db, key) = fixture();
    let history = History::new(&key, ID).unwrap();
    let start = certify(POLICY, NEUTRAL).unwrap();
    assert_eq!(
        history
            .start(&mut db, &candidate(NEUTRAL, &start))
            .unwrap()
            .revision(),
        1
    );
    let gate = Barrier::new(2);
    let ca = certify(POLICY, A).unwrap();
    let cb = certify(POLICY, B).unwrap();
    let a = candidate(A, &ca);
    let b = candidate(B, &cb);
    let path = dir.path().join("w.db");
    let race = |c: &Candidate<'_>| {
        let mut w = Intercept::new(Sqlite::open(&path).unwrap());
        w.gate = Some(&gate);
        history.admit(&mut w, c).map(|r| r.revision())
    };
    let (x, y) = thread::scope(|s| {
        let t = s.spawn(|| race(&a));
        let u = s.spawn(|| race(&b));
        (t.join().unwrap(), u.join().unwrap())
    });
    let (winner, loser) = match (x, y) {
        (Ok(2), Err(Error::Conflict)) => (&a, &b),
        (Err(Error::Conflict), Ok(2)) => (&b, &a),
        other => panic!("unexpected outcomes {other:?}"),
    };
    assert_eq!(history.admit(&mut db, loser).err(), Some(Error::Denied));
    assert_eq!(history.admit(&mut db, winner).unwrap().revision(), 4);
}

#[test]
fn stale_authenticated_read_cannot_replace_a_newer_head() {
    let (_dir, mut db, key) = fixture();
    let history = History::new(&key, ID).unwrap();
    let init = certify(POLICY, NEUTRAL).unwrap();
    let first = certify(POLICY, A).unwrap();
    let second = certify(POLICY, B).unwrap();
    let _ = history.start(&mut db, &candidate(NEUTRAL, &init)).unwrap();
    let old = db.load(db.id(), handle(&key)).unwrap();
    let _ = history.admit(&mut db, &candidate(A, &first)).unwrap();
    let mut w = Intercept::new(db);
    w.replay = Some(old);
    let b = candidate(B, &second);
    assert_eq!(history.admit(&mut w, &b).err(), Some(Error::Conflict));
    assert_eq!(history.admit(&mut w, &b).err(), Some(Error::Denied));
}

#[test]
fn ambiguous_commit_charges_even_after_client_restore() {
    let (dir, db, key) = fixture();
    let saved = Credentials::from_trusted_store(key.as_secret_bytes());
    let first = certify(POLICY, A).unwrap();
    let second = certify(POLICY, B).unwrap();
    let mut w = Intercept::new(db);
    w.lose_ack = true;
    assert_eq!(
        History::new(&key, ID)
            .unwrap()
            .start(&mut w, &candidate(A, &first))
            .err(),
        Some(Error::Unavailable)
    );
    drop(w);
    let mut db = Sqlite::open(&dir.path().join("w.db")).unwrap();
    let restored = History::new(&saved, ID).unwrap();
    let b = candidate(B, &second);
    assert_eq!(restored.start(&mut db, &b).err(), Some(Error::Conflict));
    assert_eq!(restored.admit(&mut db, &b).err(), Some(Error::Denied));
    let ticket = restored.admit(&mut db, &candidate(A, &first)).unwrap();
    assert_eq!(ticket.revision(), 3);
    assert!(std::ptr::eq(ticket.module(), first.wasm.as_slice()));
}

#[test]
fn tampered_or_cross_session_state_never_authorizes_or_advances() {
    let (_dir, mut db, key) = fixture();
    let cert = certify(POLICY, A).unwrap();
    let a = candidate(A, &cert);
    let history = History::new(&key, ID).unwrap();
    let _ = history.start(&mut db, &a).unwrap();
    let id = db.id();
    let old = db.load(id, handle(&key)).unwrap();
    let mut w = Intercept::new(db);
    for f in 0..5 {
        let mut corrupt = old.clone();
        match f {
            0 => corrupt.sealed[9] ^= 1,
            1 => corrupt.sealed[SEALED_BYTES - 1] ^= 1,
            2 => corrupt.head.nonce[0] ^= 1,
            3 => corrupt.head.revision += 1,
            _ => corrupt.sealed.truncate(40),
        }
        w.replay = Some(corrupt);
        assert_eq!(history.admit(&mut w, &a).err(), Some(Error::Integrity));
    }
    for offset in [0, 32, 64] {
        let mut altered = *key.as_secret_bytes();
        altered[offset] ^= 1;
        let swapped = Credentials::from_trusted_store(&altered);
        w.replay = Some(old.clone());
        assert_eq!(
            History::new(&swapped, ID).unwrap().admit(&mut w, &a).err(),
            Some(Error::Integrity)
        );
    }
    assert_eq!(w.db.load(id, handle(&key)).unwrap().head, old.head);
}

#[test]
fn denial_reseals_the_previous_summary_at_full_size() {
    let (dir, mut db, key) = fixture();
    let history = History::new(&key, ID).unwrap();
    let first = certify(POLICY, A).unwrap();
    let second = certify(POLICY, B).unwrap();
    let _ = history.start(&mut db, &candidate(A, &first)).unwrap();
    let old = db.load(db.id(), handle(&key)).unwrap();
    let b = candidate(B, &second);
    for rev in 2..=3 {
        assert_eq!(history.admit(&mut db, &b).err(), Some(Error::Denied));
        let current = db.load(db.id(), handle(&key)).unwrap();
        assert_eq!(current.head.revision, rev);
        assert_ne!(current.head.nonce, old.head.nonce);
        assert_ne!(current.sealed, old.sealed);
        assert_eq!(current.sealed.len(), SEALED_BYTES);
    }
    assert_eq!(old.sealed.len(), SEALED_BYTES);
    let file = std::fs::read(dir.path().join("w.db")).unwrap();
    for s in [
        ID.as_bytes(),
        POLICY.as_bytes(),
        A.as_bytes(),
        &key.as_secret_bytes()[64..],
    ] {
        assert!(!file.windows(s.len()).any(|chunk| chunk == s));
    }
}

#[test]
fn fails_closed_on_missing_wrong_or_reinitialized_authority() {
    let (dir, mut db, key) = fixture();
    let cert = certify(POLICY, A).unwrap();
    let a = candidate(A, &cert);
    let history = History::new(&key, ID).unwrap();
    assert_eq!(history.admit(&mut db, &a).err(), Some(Error::Missing));
    assert!(Sqlite::create(&dir.path().join("w.db")).is_err());
    let path = dir.path().join("other.db");
    assert!(Sqlite::open(&path).is_err());
    assert!(!path.exists());
    let mut other = Sqlite::create(&path).unwrap();
    assert_eq!(history.start(&mut other, &a).err(), Some(Error::Integrity));
    assert_eq!(history.admit(&mut other, &a).err(), Some(Error::Integrity));
    assert_eq!(
        Candidate::verify(POLICY, A, &[], &cert.proof).err(),
        Some(Error::Invalid)
    );
}

#[test]
fn storage_checks_nonce_revision_and_overflow() {
    let (_dir, mut db, key) = fixture();
    let cert = certify(POLICY, A).unwrap();
    let _ = History::new(&key, ID)
        .unwrap()
        .start(&mut db, &candidate(A, &cert))
        .unwrap();
    let id = db.id();
    let h = handle(&key);
    let mut next = db.load(id, h).unwrap();
    let old = next.head;
    next.head.revision = 3;
    assert_eq!(db.commit(id, h, Some(old), &next), Err(Error::Integrity));
    let mut wrong = old;
    wrong.nonce[1] ^= 1;
    next.head.revision = 2;
    assert_eq!(db.commit(id, h, Some(wrong), &next), Err(Error::Conflict));
    wrong.revision = i64::MAX as u64;
    assert_eq!(db.commit(id, h, Some(wrong), &next), Err(Error::Exhausted));
    assert_eq!(db.load(id, h).unwrap().head, old);
}

fn process(
    path: &Path,
) -> (
    std::process::Child,
    Channel<std::process::ChildStdout, std::process::ChildStdin>,
) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_raspel-witness"))
        .arg("serve")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let w = Channel::new(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    (child, w)
}

#[test]
fn real_stdio_authority_survives_process_kill_after_ack() {
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = dir.path().join("service.db");
    let output = Command::new(env!("CARGO_BIN_EXE_raspel-witness"))
        .arg("init")
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    let id = Sqlite::open(&path).unwrap().id();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        id.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let key = Credentials::generate(id).unwrap();
    let history = History::new(&key, ID).unwrap();
    let first = certify(POLICY, A).unwrap();
    let second = certify(POLICY, B).unwrap();
    let (mut child, mut w) = process(&path);
    let _ = history.start(&mut w, &candidate(A, &first)).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    drop(w);
    let (mut child, mut w) = process(&path);
    assert_eq!(
        history.start(&mut w, &candidate(B, &second)).err(),
        Some(Error::Conflict)
    );
    assert_eq!(
        history.admit(&mut w, &candidate(B, &second)).err(),
        Some(Error::Denied)
    );
    assert_eq!(
        history
            .admit(&mut w, &candidate(A, &first))
            .unwrap()
            .revision(),
        3
    );
    drop(w);
    assert!(child.wait().unwrap().success());
}

#[test]
fn broken_channel_cannot_be_reused() {
    let (_dir, mut db, key) = fixture();
    let magic = if SEALED_BYTES == 4116 {
        b"RSPL\x01"
    } else {
        b"RSPW\x01"
    };
    let mut wrong = magic.to_vec();
    wrong.extend([0; 32]);
    let mut client = Channel::new(&wrong[..], Vec::new());
    assert_eq!(
        client.load(db.id(), handle(&key)).err(),
        Some(Error::Integrity)
    );
    assert_eq!(
        client.load(db.id(), handle(&key)).err(),
        Some(Error::Unavailable)
    );
    assert_eq!(
        serve(&mut db, &[magic.as_slice(), &[2]].concat()[..], Vec::new()),
        Err(Error::Unavailable)
    );
    assert_eq!(
        serve(&mut db, &b"wrong"[..], Vec::new()),
        Err(Error::Integrity)
    );
}

#[test]
fn restoring_one_real_database_blocks_a_fork() {
    let (dir, mut a, x) = fixture();
    let (_dir, mut b, y) = fixture();
    let pair = PairedHistory::new(&x, &y, ID).unwrap();
    let init = certify(POLICY, NEUTRAL).unwrap();
    let first = certify(POLICY, A).unwrap();
    let second = certify(POLICY, B).unwrap();
    let _ = pair
        .start(&mut a, &mut b, &candidate(NEUTRAL, &init))
        .unwrap();
    let path = dir.path().join("w.db");
    let backup = dir.path().join("backup.db");
    drop(a);
    std::fs::copy(&path, &backup).unwrap();
    let mut a = Sqlite::open(&path).unwrap();
    assert_eq!(
        pair.admit(&mut a, &mut b, &candidate(A, &first))
            .unwrap()
            .revision(),
        2
    );
    drop(a);
    std::fs::copy(&backup, &path).unwrap();
    let mut restored = Sqlite::open(&path).unwrap();
    assert_eq!(
        pair.admit(&mut restored, &mut b, &candidate(B, &second))
            .err(),
        Some(Error::Diverged)
    );
    assert_eq!(b.load(b.id(), handle(&y)).unwrap().head.revision, 2);
    assert_eq!(
        restored
            .load(restored.id(), handle(&x))
            .unwrap()
            .head
            .revision,
        1
    );
}

#[test]
fn equal_revision_on_two_distinct_branches_is_insufficient() {
    // Manufacture incompatible authenticated records in isolated test
    // universes by violating the non-cloning rule for *both* databases.
    let (dir_a, a, x) = fixture();
    let (dir_b, b, y) = fixture();
    drop((a, b));
    let clone_db = |dir: &Path| {
        let path = dir.join("w.db");
        let copy = dir.join("clone.db");
        std::fs::copy(&path, &copy).unwrap();
        (Sqlite::open(&path).unwrap(), Sqlite::open(&copy).unwrap())
    };
    let (mut a, mut a2) = clone_db(dir_a.path());
    let (mut b, mut b2) = clone_db(dir_b.path());
    let pair = PairedHistory::new(&x, &y, ID).unwrap();
    let first = certify(POLICY, A).unwrap();
    let second = certify(POLICY, B).unwrap();
    let _ = pair.start(&mut a, &mut b, &candidate(A, &first)).unwrap();
    let _ = pair
        .start(&mut a2, &mut b2, &candidate(B, &second))
        .unwrap();
    assert_eq!(
        pair.admit(&mut a, &mut b2, &candidate(A, &first)).err(),
        Some(Error::Diverged)
    );
}

#[test]
fn pair_requires_both_commits_and_never_compensates_or_downgrades() {
    let (_left, mut a, x) = fixture();
    let (_right, mut b, y) = fixture();
    let pair = PairedHistory::new(&x, &y, ID).unwrap();
    let first = certify(POLICY, A).unwrap();
    let c = candidate(A, &first);
    let mut down = Channel::new(std::io::empty(), std::io::sink());
    assert_eq!(
        pair.start(&mut a, &mut down, &c).err(),
        Some(Error::Unavailable)
    );
    assert_eq!(pair.admit(&mut a, &mut b, &c).err(), Some(Error::Missing));
    assert_eq!(pair.start(&mut a, &mut b, &c).err(), Some(Error::Conflict));
    assert_eq!(
        History::new(&x, ID).unwrap().admit(&mut a, &c).err(),
        Some(Error::Integrity)
    );
    assert!(PairedHistory::new(&x, &x, ID).is_err());
    let alternate = Credentials::generate(b.id()).unwrap();
    let mut shadow = Intercept::new(b);
    shadow.replay = Some(a.load(a.id(), handle(&x)).unwrap());
    let wrong_peer = PairedHistory::new(&x, &alternate, ID).unwrap();
    assert_eq!(
        wrong_peer.admit(&mut a, &mut shadow, &c).err(),
        Some(Error::Integrity)
    );
}

#[test]
fn paired_writes_are_independently_randomized_and_preserve_denials() {
    let (_left, mut a, x) = fixture();
    let (_right, mut b, y) = fixture();
    let pair = PairedHistory::new(&x, &y, ID).unwrap();
    let first = certify(POLICY, A).unwrap();
    let second = certify(POLICY, B).unwrap();
    let _ = pair.start(&mut a, &mut b, &candidate(A, &first)).unwrap();
    assert_eq!(
        pair.admit(&mut a, &mut b, &candidate(B, &second)).err(),
        Some(Error::Denied)
    );
    let left = a.load(a.id(), handle(&x)).unwrap();
    let right = b.load(b.id(), handle(&y)).unwrap();
    assert_eq!((left.head.revision, right.head.revision), (2, 2));
    assert_ne!(left.head.nonce, right.head.nonce);
    assert_ne!(left.sealed, right.sealed);
    assert_eq!(
        pair.admit(&mut a, &mut b, &candidate(A, &first))
            .unwrap()
            .revision(),
        3
    );
}

#[test]
fn interrupted_update_requires_exact_reconstruction_and_fresh_admission() {
    let (_left, a, x) = fixture();
    let (_right, mut b, y) = fixture();
    let mut a = Intercept::new(a);
    let pair = PairedHistory::new(&x, &y, ID).unwrap();
    let init = certify(POLICY, NEUTRAL).unwrap();
    let first = certify(POLICY, A).unwrap();
    let second = certify(POLICY, B).unwrap();
    let fee100 = candidate(A, &first);
    let fee101 = candidate(B, &second);
    let _ = pair
        .start(&mut a, &mut b, &candidate(NEUTRAL, &init))
        .unwrap();
    // Lose the first witness's response before sending the second write.
    a.lose_ack = true;
    assert_eq!(
        pair.admit(&mut a, &mut b, &fee100).err(),
        Some(Error::Unavailable)
    );
    a.lose_ack = false;
    assert_eq!(
        pair.admit(&mut a, &mut b, &fee101).err(),
        Some(Error::Diverged)
    );
    assert_eq!(
        pair.finish_interrupted(&mut a, &mut b, &fee101),
        Err(Error::Diverged)
    );
    assert_eq!(b.load(b.id(), handle(&y)).unwrap().head.revision, 1);
    pair.finish_interrupted(&mut a, &mut b, &fee100).unwrap();
    assert_eq!(
        pair.finish_interrupted(&mut a, &mut b, &fee100),
        Err(Error::Diverged)
    );
    // Even an interrupted denial must leave the charged prefix intact.
    a.lose_ack = true;
    assert_eq!(
        pair.admit(&mut a, &mut b, &fee101).err(),
        Some(Error::Unavailable)
    );
    a.lose_ack = false;
    pair.finish_interrupted(&mut a, &mut b, &fee101).unwrap();
    assert_eq!(
        pair.admit(&mut a, &mut b, &fee101).err(),
        Some(Error::Denied)
    );
    assert_eq!(pair.admit(&mut a, &mut b, &fee100).unwrap().revision(), 5);
}
