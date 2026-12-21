//! A small library interface over the symbolic checker, for programs that
//! embed Raspel instead of running `raspelc`. It parses a trusted policy and
//! a program, links them, runs the same proof as `raspelc prove` and returns
//! the proof lines instead of printing them.
use crate::{parser, policy, symbolic, Result};
use std::rc::Rc;

/// The outcome of one proof. `verified` is false for a disclosure denial;
/// solver failures, unknown answers and invalid inputs are errors instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub verified: bool,
    pub lines: Vec<String>,
}

/// Integer semantics for the proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Integers {
    /// Signed 64-bit integers, as the runtime and native backends use.
    Machine,
    /// Mathematical integers (`raspelc prove --math-int`).
    Mathematical,
}

/// Prove `program` against `policy`, as `raspelc prove` does.
pub fn prove(policy: &str, program: &str, integers: Integers) -> Result<Report> {
    let step = parser(program)?.program()?;
    let (mut graph, mut contract) = policy::parse(policy)?;
    contract.link(&mut graph, step)?;
    let math_int = integers == Integers::Mathematical;
    let (verified, lines) =
        symbolic::capture(|| symbolic::verify(&graph, &contract, math_int, true));
    Ok(Report {
        verified: verified?,
        lines,
    })
}

/// Run `f` with `solver` answering every SMT-LIB script on this thread, in
/// place of the `z3` process. The solver receives the complete script and
/// returns standard output. Use it where processes are unavailable, such as
/// WebAssembly. Answers are validated exactly as process answers are.
pub fn with_solver<T>(
    solver: impl Fn(&str) -> Result<String> + 'static,
    f: impl FnOnce() -> T,
) -> T {
    symbolic::with_solver(Rc::new(solver), f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const POLICY: &str =
        "input age: Int; assume age >= 0; observer app budget 1; allow app age >= 18;";

    #[test]
    fn proof_lines_are_returned_instead_of_printed() {
        let report = prove(
            POLICY,
            "input age: Int; reveal age >= 18 to app;",
            Integers::Machine,
        )
        .unwrap();
        assert!(report.verified);
        assert!(report.lines.iter().any(|l| l.starts_with("VERIFIED")));
        let denied = prove(
            POLICY,
            "input age: Int; reveal age >= 21 to app;",
            Integers::Machine,
        )
        .unwrap();
        assert!(!denied.verified);
        assert!(denied.lines.iter().any(|l| l.starts_with("DENY app")));
    }

    #[test]
    fn an_injected_solver_sees_every_script_and_unknown_never_verifies() {
        let seen = Rc::new(RefCell::new(0));
        let count = seen.clone();
        let result = with_solver(
            move |script: &str| {
                *count.borrow_mut() += 1;
                let checks = script.matches("(check-sat)").count();
                Ok(vec!["unknown"; checks].join("\n"))
            },
            || {
                prove(
                    POLICY,
                    "input age: Int; reveal age >= 21 to app;",
                    Integers::Machine,
                )
            },
        );
        assert!(*seen.borrow() >= 1);
        assert!(result.is_err());
        let failed = with_solver(
            |_: &str| Err("solver unavailable".into()),
            || {
                prove(
                    POLICY,
                    "input age: Int; reveal age >= 21 to app;",
                    Integers::Machine,
                )
            },
        );
        assert_eq!(failed, Err("solver unavailable".into()));
    }
}
