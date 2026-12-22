//! Admission against one witness, a pair, or a fixed Byzantine quorum.
//! Each correct witness supplies a durable, linearizable compare-and-set.
//! The Rust host pins the verifier, scope, inputs, credentials and witness.
//! See README.md for limitations, particularly whole-witness rollback.
#![forbid(unsafe_code)]

mod predicate;
pub use predicate::PredicateHistory;
mod quorum;
mod sqlite;
pub mod tls;
mod wire;
pub use quorum::{QuorumHistory, QuorumReport, MAX_QUORUM_SNAPSHOT};
pub use sqlite::Sqlite;
pub use wire::{serve, Channel};

use chacha20poly1305::{aead::AeadInPlace, KeyInit, XChaCha20Poly1305, XNonce};
use raspel_proof::Summary;
use std::fmt;
use zeroize::Zeroizing;

pub type WitnessId = [u8; 32];
pub type Handle = [u8; 32];
const NONCE: usize = 24;
const TAG: usize = 16;
// Separate build for disposable, bandwidth-constrained CI. Neither a
// feature alone nor a runtime setting can change the production format.
const SMALL_FIXTURE: bool = cfg!(feature = "fault-lab")
    && matches!(
        option_env!("RASPEL_LAB_4K"),
        Some(value) if matches!(value.as_bytes(), b"1")
    );
const MAX_SNAPSHOT: usize = if SMALL_FIXTURE {
    4096
} else {
    raspel_proof::MAX_SNAPSHOT
};
const PLAIN: usize = 4 + MAX_SNAPSHOT;
/// Fixed ciphertext length including the authentication tag.
pub const SEALED_BYTES: usize = PLAIN + TAG;
const DOMAIN: &[u8] = if SMALL_FIXTURE {
    b"raspel/continuity/lab-4k/v1"
} else {
    b"raspel/continuity/v1"
};
type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The artifact or initial scope was invalid. No admission.
    Invalid,
    /// The joint disclosure was refused or could not be proved.
    Denied,
    /// A head already exists, or another writer committed first.
    Conflict,
    /// Missing head. Admission never falls back to enrollment.
    Missing,
    /// Insufficient distinct valid responses. No execution is authorized.
    NoQuorum,
    /// Independent witnesses do not agree. Never select one copy.
    Diverged,
    /// Unauthenticated, malformed, or mismatched state.
    Integrity,
    /// Includes unknown commit outcomes. Do not deliver anything.
    Unavailable,
    Exhausted,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::getrandom(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(bytes)
}

/// The witness's only session metadata. A revision never wraps. The random
/// nonce distinguishes competing proposals for the same successor revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub revision: u64,
    pub nonce: [u8; NONCE],
}
#[derive(Clone)]
pub struct Record {
    pub head: Head,
    pub sealed: Vec<u8>,
}
impl Record {
    fn validate(&self) -> Result<()> {
        if self.sealed.len() != SEALED_BYTES || !(1..=i64::MAX as u64).contains(&self.head.revision)
        {
            return Err(Error::Integrity);
        }
        Ok(())
    }
}

/// Trusted interface. Reads must be current. A successful write durably
/// replaces exactly the expected head, or inserts once for None. A backend
/// that lies, rolls back or accepts two successors violates this contract.
pub trait Witness {
    fn load(&mut self, db: WitnessId, handle: Handle) -> Result<Record>;
    fn commit(
        &mut self,
        db: WitnessId,
        handle: Handle,
        expected: Option<Head>,
        next: &Record,
    ) -> Result<()>;
}

fn successor(previous: Option<Head>) -> Result<u64> {
    let n = previous.map_or(0, |h| h.revision);
    if n >= i64::MAX as u64 {
        return Err(Error::Exhausted);
    }
    Ok(n + 1)
}

/// Provision once for a fixed privacy domain and save *before* enrollment.
/// All devices for this domain must use the same externally pinned bytes.
/// Never send these bytes to the witness.
pub struct Credentials(Zeroizing<[u8; 96]>);
impl Credentials {
    pub fn generate(witness: WitnessId) -> Result<Self> {
        let mut data = Zeroizing::new([0; 96]);
        data[..32].copy_from_slice(&witness);
        getrandom::getrandom(&mut data[32..]).map_err(|_| Error::Unavailable)?;
        Ok(Self(data))
    }
    pub fn from_trusted_store(bytes: &[u8; 96]) -> Self {
        Self(Zeroizing::new(*bytes))
    }
    pub fn as_secret_bytes(&self) -> &[u8; 96] {
        &self.0
    }
    fn db(&self) -> WitnessId {
        self.0[..32].try_into().expect("fixed length")
    }
    fn handle(&self) -> Handle {
        self.0[32..64].try_into().expect("fixed length")
    }
    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new_from_slice(&self.0[64..]).expect("32-byte key")
    }
    fn aad(&self, revision: u64, peer: Option<&Credentials>) -> Vec<u8> {
        // Peer binding is computed locally, never put on the wire.
        let mut data = [DOMAIN, &self.0[..64], &revision.to_be_bytes()].concat();
        if let Some(peer) = peer {
            data.extend_from_slice(b"/pair/");
            data.extend_from_slice(&peer.0[..64]);
        }
        data
    }
    fn seal(&self, revision: u64, frame: &[u8], peer: Option<&Credentials>) -> Result<Record> {
        self.seal_bound(revision, frame, &self.aad(revision, peer))
    }
    fn seal_bound(&self, revision: u64, frame: &[u8], binding: &[u8]) -> Result<Record> {
        if frame.len() > MAX_SNAPSHOT {
            return Err(Error::Invalid);
        }
        let head = Head {
            revision,
            nonce: random()?,
        };
        let mut data = Zeroizing::new(Vec::with_capacity(SEALED_BYTES));
        data.resize(PLAIN, 0);
        data[..4].copy_from_slice(&(frame.len() as u32).to_le_bytes());
        data[4..4 + frame.len()].copy_from_slice(frame);
        let tag = self
            .cipher()
            .encrypt_in_place_detached(XNonce::from_slice(&head.nonce), binding, &mut data)
            .map_err(|_| Error::Unavailable)?;
        let mut sealed = std::mem::take(&mut *data);
        sealed.extend_from_slice(&tag);
        Ok(Record { head, sealed })
    }
    fn open(&self, record: Record, peer: Option<&Credentials>) -> Result<Zeroizing<Vec<u8>>> {
        let binding = self.aad(record.head.revision, peer);
        self.open_bound(record, &binding)
    }
    fn open_bound(&self, record: Record, binding: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        record.validate()?;
        let mut data = Zeroizing::new(record.sealed);
        let (ciphertext, tag) = data.split_at_mut(PLAIN);
        self.cipher()
            .decrypt_in_place_detached(
                XNonce::from_slice(&record.head.nonce),
                binding,
                ciphertext,
                chacha20poly1305::Tag::from_slice(tag),
            )
            .map_err(|_| Error::Integrity)?;
        let n = u32::from_le_bytes(data[..4].try_into().expect("fixed length")) as usize;
        if n == 0 || n > MAX_SNAPSHOT || data[4 + n..PLAIN].iter().any(|&b| b != 0) {
            return Err(Error::Integrity);
        }
        Ok(Zeroizing::new(data[4..4 + n].to_vec()))
    }
}

/// A verified proposal. It cannot be constructed from a checkpoint supplied
/// by a producer. The module stays immutably borrowed through admission.
pub struct Candidate<'a> {
    summary: Summary,
    module: &'a [u8],
}
impl<'a> Candidate<'a> {
    pub fn verify(policy: &str, program: &str, module: &'a [u8], proof: &[u8]) -> Result<Self> {
        let summary =
            Summary::verify(policy, program, module, proof).map_err(|_| Error::Invalid)?;
        Ok(Self { summary, module })
    }

    fn join(&self, id: &str, old: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        self.summary
            .after_trusted_snapshot(id, old)
            .and_then(|joined| joined.snapshot(id))
            .map(Zeroizing::new)
            .map_err(|_| Error::Denied)
    }
}

/// The host may now execute only this module on the pinned inputs and route
/// its approved slots. This is a local return value, never a reusable ticket.
#[must_use]
pub struct Committed<'a> {
    module: &'a [u8],
    revision: u64,
}
impl<'a> Committed<'a> {
    pub fn module(&self) -> &'a [u8] {
        self.module
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

pub struct History<'a> {
    key: &'a Credentials,
    id: &'a str,
}
impl<'a> History<'a> {
    pub fn new(key: &'a Credentials, id: &'a str) -> Result<Self> {
        if id.is_empty() || id.len() > 512 {
            return Err(Error::Invalid);
        }
        Ok(Self { key, id })
    }

    /// Create and charge the first disclosure atomically. Never upserts.
    pub fn start<'m>(
        &self,
        witness: &mut impl Witness,
        candidate: &Candidate<'m>,
    ) -> Result<Committed<'m>> {
        let frame = Zeroizing::new(
            candidate
                .summary
                .snapshot(self.id)
                .map_err(|_| Error::Invalid)?,
        );
        let next = self.key.seal(1, &frame, None)?;
        witness.commit(self.key.db(), self.key.handle(), None, &next)?;
        Ok(Committed {
            module: candidate.module,
            revision: 1,
        })
    }

    /// Read exclusively from the pinned witness. The host's local copy of
    /// any historical checkpoint is intentionally absent from this API.
    pub fn admit<'m>(
        &self,
        witness: &mut impl Witness,
        candidate: &Candidate<'m>,
    ) -> Result<Committed<'m>> {
        let db = self.key.db();
        let handle = self.key.handle();
        let record = witness.load(db, handle)?;
        let previous = record.head;
        let old = self.key.open(record, None)?;
        let revision = successor(Some(previous))?;
        let proposed = candidate.join(self.id, &old);
        // A valid candidate refused at composition still makes one padded
        // write. Preserve all distinctions and never return its module.
        let next = self
            .key
            .seal(revision, proposed.as_deref().unwrap_or(&old), None)?;
        witness.commit(db, handle, Some(previous), &next)?;
        proposed?;
        Ok(Committed {
            module: candidate.module,
            revision,
        })
    }
}

/// Two independent authorities, both required. One must preserve its
/// complete committed history. Partial writes can block progress indefinitely.
/// Never fall back to a single authority or auto-repair a disagreement.
pub struct PairedHistory<'a> {
    left: &'a Credentials,
    right: &'a Credentials,
    id: &'a str,
}
impl<'a> PairedHistory<'a> {
    pub fn new(left: &'a Credentials, right: &'a Credentials, id: &'a str) -> Result<Self> {
        History::new(left, id)?;
        if left.db() == right.db() || left.handle() == right.handle() {
            return Err(Error::Invalid);
        }
        Ok(Self { left, right, id })
    }

    fn commit(
        &self,
        a: &mut impl Witness,
        b: &mut impl Witness,
        heads: Option<(Head, Head)>,
        frame: &[u8],
    ) -> Result<u64> {
        let rev = successor(heads.map(|h| h.0))?;
        let x = self.left.seal(rev, frame, Some(self.right))?;
        let y = self.right.seal(rev, frame, Some(self.left))?;
        a.commit(self.left.db(), self.left.handle(), heads.map(|h| h.0), &x)?;
        // Never compensate by deleting the first charge, even on failure.
        b.commit(self.right.db(), self.right.handle(), heads.map(|h| h.1), &y)?;
        Ok(rev)
    }

    pub fn start<'m>(
        &self,
        a: &mut impl Witness,
        b: &mut impl Witness,
        candidate: &Candidate<'m>,
    ) -> Result<Committed<'m>> {
        let frame = Zeroizing::new(
            candidate
                .summary
                .snapshot(self.id)
                .map_err(|_| Error::Invalid)?,
        );
        let revision = self.commit(a, b, None, &frame)?;
        Ok(Committed {
            module: candidate.module,
            revision,
        })
    }

    /// Finish a single interrupted left-then-right update. The caller
    /// resubmits a verified candidate. Only a byte-exact reconstruction
    /// from the right head permits a conditional write to that witness.
    /// Never authorizes execution. Subsequent admission checks both again.
    pub fn finish_interrupted(
        &self,
        a: &mut impl Witness,
        b: &mut impl Witness,
        candidate: &Candidate<'_>,
    ) -> Result<()> {
        let x = a.load(self.left.db(), self.left.handle())?;
        let y = b.load(self.right.db(), self.right.handle())?;
        let (current, previous) = (x.head, y.head);
        let expected = self.left.open(x, Some(self.right))?;
        let old = self.right.open(y, Some(self.left))?;
        if current.revision != successor(Some(previous))? {
            return Err(Error::Diverged);
        }
        // Recompute even if the left witness claims a newer revision.
        // Like admission, an unproved join preserves the entire old frame.
        let proposed = candidate.join(self.id, &old);
        let reconstructed = proposed.as_deref().unwrap_or(&old);
        if reconstructed != &*expected {
            return Err(Error::Diverged);
        }
        let next = self
            .right
            .seal(current.revision, reconstructed, Some(self.left))?;
        b.commit(self.right.db(), self.right.handle(), Some(previous), &next)
    }

    pub fn admit<'m>(
        &self,
        a: &mut impl Witness,
        b: &mut impl Witness,
        candidate: &Candidate<'m>,
    ) -> Result<Committed<'m>> {
        let x = a.load(self.left.db(), self.left.handle())?;
        let y = b.load(self.right.db(), self.right.handle())?;
        let heads = (x.head, y.head);
        let old = self.left.open(x, Some(self.right))?;
        let other = self.right.open(y, Some(self.left))?;
        // Revisions alone cannot establish equality of the two histories.
        if heads.0.revision != heads.1.revision || old != other {
            return Err(Error::Diverged);
        }
        let proposed = candidate.join(self.id, &old);
        let revision = self.commit(a, b, Some(heads), proposed.as_deref().unwrap_or(&old))?;
        proposed?;
        Ok(Committed {
            module: candidate.module,
            revision,
        })
    }
}
