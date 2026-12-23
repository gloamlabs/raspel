//! Standalone browser verifier. The worker supplies four contiguous fields.
//! No compiler code, private input or host imports.
fn main() {}

#[cfg(target_arch = "wasm32")]
#[path = "check/temporal.rs"]
mod temporal;

#[cfg(target_arch = "wasm32")]
mod browser {
    use raspel_proof::{verify, Summary, MAX_SNAPSHOT};
    use std::cell::RefCell;
    thread_local! {
        static CANDIDATE: RefCell<Option<Summary>> = const { RefCell::new(None) };
        static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    #[no_mangle]
    pub extern "C" fn prepare(n: usize) -> *mut u8 {
        if n == 0 || n > MAX_SNAPSHOT + 512 {
            return std::ptr::null_mut();
        }
        BUFFER.with_borrow_mut(|buf| {
            buf.resize(n, 0);
            buf.as_mut_ptr()
        })
    }

    fn check(
        data: &[u8],
        policy: usize,
        program: usize,
        module: usize,
        session: bool,
    ) -> Option<()> {
        let (rules, rest) = data.split_at_checked(policy)?;
        let (source, rest) = rest.split_at_checked(program)?;
        let (bytes, proof) = rest.split_at_checked(module)?;
        let policy = std::str::from_utf8(rules).ok()?;
        let program = std::str::from_utf8(source).ok()?;
        if session {
            let summary = if proof.starts_with(raspel_proof::LIFT_MAGIC) {
                Summary::verify_lift(policy, program, bytes, proof)
            } else {
                Summary::verify(policy, program, bytes, proof)
            }
            .ok()?;
            CANDIDATE.set(Some(summary));
            Some(())
        } else {
            verify(policy, program, bytes, proof).ok()
        }
    }

    #[no_mangle]
    pub extern "C" fn accept(policy: usize, program: usize, module: usize) -> u32 {
        CANDIDATE.set(None);
        BUFFER.with_borrow(|buf| u32::from(check(buf, policy, program, module, false).is_some()))
    }

    // Separate analysis path. Its success never yields an executable or summary.
    #[no_mangle]
    pub extern "C" fn analysis(policy: usize, program: usize) -> u32 {
        CANDIDATE.set(None);
        BUFFER.with_borrow(|buf| {
            let parse = || {
                let (rules, rest) = buf.split_at_checked(policy)?;
                let (source, proof) = rest.split_at_checked(program)?;
                raspel_proof::verify_analysis(
                    std::str::from_utf8(rules).ok()?,
                    std::str::from_utf8(source).ok()?,
                    proof,
                )
                .ok()
            };
            u32::from(parse().is_some())
        })
    }

    // Stateless preflight only. Never export an executable or create a session.
    #[no_mangle]
    pub extern "C" fn temporal(policy: usize, request: usize) -> u32 {
        CANDIDATE.set(None);
        BUFFER.with_borrow(|buf| u32::from(super::temporal::check(buf, policy, request).is_some()))
    }

    // Phase one runs before the storage transaction, with no history.
    #[no_mangle]
    pub extern "C" fn candidate(policy: usize, program: usize, module: usize) -> u32 {
        CANDIDATE.set(None);
        BUFFER.with_borrow(|buf| u32::from(check(buf, policy, program, module, true).is_some()))
    }

    fn advance(buf: &[u8], name: usize, mode: u32) -> Option<Vec<u8>> {
        let next = CANDIDATE.take()?;
        let (id, old) = buf.split_at_checked(name)?;
        let id = std::str::from_utf8(id).ok()?;
        let result = match mode {
            0 if old.is_empty() => next,
            1 if !old.is_empty() => next.after_trusted_snapshot(id, old).ok()?,
            _ => return None,
        };
        result.snapshot(id).ok()
    }

    // Phase two is synchronous inside the transaction. Each verified
    // candidate is consumed once, even on a denial or malformed checkpoint.
    #[no_mangle]
    pub extern "C" fn compose(name: usize, mode: u32) -> usize {
        BUFFER.with_borrow_mut(|buf| {
            let Some(frame) = advance(buf, name, mode) else {
                return 0;
            };
            *buf = frame;
            buf.len()
        })
    }

    #[no_mangle]
    pub extern "C" fn result() -> *const u8 {
        BUFFER.with_borrow(|buf| buf.as_ptr())
    }
}
