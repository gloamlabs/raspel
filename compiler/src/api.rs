//! In-memory proofs over a trusted policy and one or more programs.
//!
//! Use [Checker] for independent proofs and [Session] for cumulative admission.
//! Both check possible disclosures. Use a runtime to enforce actual releases.
//! The host must trust its solver and keep queries and diagnostics private.
//!
//! ```no_run
//! use raspel::api::{Checker, Integers, Verdict, z3};
//! # fn main() -> Result<(), String> {
//! let checker = Checker::new(
//!     "input age: Int; observer shop budget 1; allow shop age >= 18;",
//!     Integers::Machine,
//! )?;
//! let verdict = checker.check("input age: Int; reveal age >= 18 to shop;", &z3)?;
//! assert_eq!(verdict, Verdict::Verified);
//! # Ok(())
//! # }
//! ```
pub use crate::certificate::{certify, certify_analysis, certify_lift, Certificate};
pub use crate::certificate_temporal::{certify_temporal, TemporalCertificate};
pub use crate::symbolic::local::lift::SymbolicLiftSession;
pub use crate::weighted::WeightedSession;
use crate::{parser_mode, policy, symbolic, Program, Result};
pub use raspel_proof::{TemporalStep, TransitionRow, WeightedShift};
use std::cell::RefCell;

/// Trusted, synchronous SMT-LIB adapter. Each call receives a complete script
/// for a fresh solver context and returns its stdout, or an error on failure.
/// The host owns cancellation, resource limits and solver correctness.
pub type Solver<'a> = dyn Fn(&str) -> Result<String> + 'a;

/// The same integer domains as the CLI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Integers {
    /// Signed 64-bit inputs, as used by Raspel execution backends.
    Machine,
    /// Unbounded integer inputs, for analysis only.
    Mathematical,
}

/// An error or an inconclusive proof never produces a verified verdict.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub enum Verdict {
    Verified,
    Denied,
}

/// Detailed diagnostics can contain policy facts and counterexample inputs.
#[derive(Debug, Eq, PartialEq)]
#[must_use]
pub struct Report {
    pub verdict: Verdict,
    /// CLI-style records. A single record can contain a multiline witness.
    pub lines: Vec<String>,
}

/// A parsed policy. Each call starts from the same immutable baseline.
/// This can be shared by concurrent callers. No solver is stored here.
#[derive(Clone)]
pub struct Checker {
    graph: Program,
    contract: policy::Policy,
    integers: Integers,
}

impl Checker {
    /// Parse and type-check the policy. Domain satisfiability is checked
    /// during each proof, after linking the candidate.
    pub fn new(rules: &str, integers: Integers) -> Result<Self> {
        let (graph, contract) = policy::parse_mode(rules, true)?;
        Ok(Self {
            graph,
            contract,
            integers,
        })
    }

    /// Begin an independent, in-memory history over the same fixed inputs.
    pub fn session(&self) -> Session {
        Session {
            accepted: self.clone(),
        }
    }

    /// Return only the verdict, without requesting diagnostic witnesses.
    /// Treat any error, including an unknown solver answer, as a refusal.
    pub fn check(&self, source: &str, solver: &Solver<'_>) -> Result<Verdict> {
        self.link(source)?.verify(solver, None)
    }

    /// Strict local proof of signed arithmetic and all disclosure rules.
    /// The program is independent of any session. No host solver is called.
    /// Unsupported fragments and incomplete proofs return an error.
    pub fn check_machine(&self, source: &str) -> Result<Verdict> {
        self.link(source)?.verify_machine()
    }

    pub(crate) fn check_local_size(&self) -> Result<()> {
        symbolic::local::check_size(&self.graph, &self.contract)
    }

    pub(crate) fn verify_machine(&self) -> Result<Verdict> {
        if self.integers != Integers::Machine {
            return Err("local machine proofs require signed integers".into());
        }
        Ok(if symbolic::local::verify(&self.graph, &self.contract)? {
            Verdict::Verified
        } else {
            Verdict::Denied
        })
    }

    /// Decide only unrestricted affine disclosure over mathematical integers.
    /// This never calls a solver. Unsupported rules and exhausted proof limits
    /// return an error. The supplied program must include the complete trace.
    pub fn check_affine(&self, source: &str) -> Result<Verdict> {
        if self.integers != Integers::Mathematical {
            return Err("affine proofs require mathematical integers".into());
        }
        let joint = self.link(source)?;
        match symbolic::affine::verify(&joint.graph, &joint.contract, None) {
            Some(true) => Ok(Verdict::Verified),
            Some(false) => Ok(Verdict::Denied),
            None => Err("outside affine proof fragment or resource limits".into()),
        }
    }

    /// Check a complete transcript of predicates over nested, bounded sums.
    /// Never calls a solver. Unsupported cases and exhausted limits are errors.
    pub fn check_nested(&self, source: &str) -> Result<Verdict> {
        self.check_sum_mode(source, false)
    }

    /// Verify a complete bounded sum transcript, including supported overlaps.
    /// This never calls a solver. An unsupported proof returns an error.
    pub fn check_sums(&self, source: &str) -> Result<Verdict> {
        self.check_sum_mode(source, true)
    }

    fn check_sum_mode(&self, source: &str, overlap: bool) -> Result<Verdict> {
        if self.integers != Integers::Mathematical {
            return Err("sum proofs require mathematical integers".into());
        }
        let joint = self.link(source)?;
        match symbolic::nested::verify(&joint.graph, &joint.contract, None, overlap)? {
            Some(true) => Ok(Verdict::Verified),
            Some(false) => Ok(Verdict::Denied),
            None if overlap => Err("outside sum proof fragment or resource limits".into()),
            None => Err("outside nested sum fragment or resource limits".into()),
        }
    }

    /// Run the verbose proof and return its records privately to the caller.
    /// Witness queries may require additional solver calls.
    pub fn explain(&self, source: &str, solver: &Solver<'_>) -> Result<Report> {
        let lines = RefCell::new(Vec::new());
        let verdict = self
            .link(source)?
            .verify(solver, Some(&|line| lines.borrow_mut().push(line)))?;
        Ok(Report {
            verdict,
            lines: lines.into_inner(),
        })
    }

    fn link(&self, source: &str) -> Result<Self> {
        let mut candidate = self.clone();
        candidate.append(source)?;
        Ok(candidate)
    }

    pub(crate) fn append(&mut self, source: &str) -> Result<()> {
        let step = parser_mode(source, true)?.program()?;
        self.contract.link(&mut self.graph, step)
    }

    fn verify(&self, solver: &Solver<'_>, emit: Option<&dyn Fn(String)>) -> Result<Verdict> {
        let passed = symbolic::verify_using(
            &self.graph,
            &self.contract,
            self.integers == Integers::Mathematical,
            solver,
            emit,
        )?;
        Ok(if passed {
            Verdict::Verified
        } else {
            Verdict::Denied
        })
    }
}

/// An ordered history of verified programs over fixed symbolic inputs.
/// Each admission rechecks the entire candidate history. Memory grows with
/// accepted programs. Dropping the session discards its history. Hosts that
/// need durable enforcement or changing inputs should use the runtime.
pub struct Session {
    accepted: Checker,
}

impl Session {
    /// Check the entire fixed-input history locally. Errors and denials
    /// leave the accepted prefix untouched.
    pub fn admit_machine(&mut self, source: &str) -> Result<Verdict> {
        let candidate = self.accepted.link(source)?;
        let verdict = candidate.verify_machine()?;
        if verdict == Verdict::Verified {
            self.accepted = candidate;
        }
        Ok(verdict)
    }

    /// Append only if the joint proof succeeds. Denials, errors and unwinding
    /// callbacks leave the previous history intact. No actual releases occur.
    pub fn admit(&mut self, source: &str, solver: &Solver<'_>) -> Result<Verdict> {
        let candidate = self.accepted.link(source)?;
        let verdict = candidate.verify(solver, None)?;
        if verdict == Verdict::Verified {
            self.accepted = candidate;
        }
        Ok(verdict)
    }
}

/// Create a fixed-input machine ledger, or append to an existing ledger.
/// Only a trusted store may supply snapshots. Publish only after the returned
/// frame has been durably committed. None means denial. Any error also blocks.
pub fn machine_snapshot(policy: &str, previous: Option<(&str, &str)>) -> Result<Option<String>> {
    crate::session::machine_snapshot(policy, previous)
}

/// Local process adapter used by the CLI. Uses RASPEL_Z3 or z3 on PATH.
/// On WebAssembly, supply a host solver to [Checker::check] instead.
pub fn z3(script: &str) -> Result<String> {
    #[cfg(target_family = "wasm")]
    {
        let _ = script;
        Err("Z3 subprocesses are unavailable on WebAssembly, supply a solver".into())
    }
    #[cfg(not(target_family = "wasm"))]
    symbolic::solve(script)
}

/// One-shot equivalent of the verbose CLI proof using local Z3.
pub fn prove(rules: &str, source: &str, integers: Integers) -> Result<Report> {
    Checker::new(rules, integers)?.explain(source, &z3)
}

/// Solver-free proof over a fixed partition of Boolean or integer inputs.
/// Only a trusted host may supply snapshots. Store them atomically and
/// protect them against replacement, deletion and rollback.
pub struct BoundedSession(crate::runtime::bounded::Session);

impl BoundedSession {
    /// Validate the input domain, policy and total transition relation.
    /// Returns None when the policy already fails at the initial state.
    pub fn new(policy: &str, transition: &str) -> Result<Option<Self>> {
        Ok(crate::runtime::bounded::Session::new(policy.into(), transition.into())?.map(Self))
    }

    /// Bind a saved CLI-compatible frame to the exact expected policy.
    /// The summary is checked against the domain on each subsequent step.
    pub fn restore(policy: &str, transition: &str, saved: &str) -> Result<Self> {
        let session = crate::runtime::bounded::Session::decode(saved)?;
        if !session.matches(policy, transition) {
            return Err("bounded policy or transition changed".into());
        }
        Ok(Self(session))
    }

    /// Snapshot the policy, transition and current proof summary.
    pub fn snapshot(&self) -> String {
        self.0.snapshot()
    }

    /// Account for every possible release in this program.
    pub fn admit(&mut self, source: &str) -> Result<Verdict> {
        self.step(Some(source))
    }

    /// Move to the next epoch, retaining obligations from every prior epoch.
    pub fn advance(&mut self) -> Result<Verdict> {
        self.step(None)
    }

    fn step(&mut self, source: Option<&str>) -> Result<Verdict> {
        Ok(if self.0.step(source)? {
            Verdict::Verified
        } else {
            Verdict::Denied
        })
    }
}
