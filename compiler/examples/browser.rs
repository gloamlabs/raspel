//! Single-worker ABI for sessions and independent proofs. The host writes four UTF-8
//! fields into Rust-owned memory. An empty result can never mean approval.
fn main() {}

#[cfg(target_arch = "wasm32")]
mod browser {
    use raspel::api::{BoundedSession, Checker, Integers, Verdict};
    use std::cell::RefCell;

    const MAX_SOURCE: usize = 64 * 1024;
    const MAX_FRAME: usize = (1 << 20) + 2 * MAX_SOURCE + 128;
    thread_local! {
        static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    #[no_mangle]
    pub extern "C" fn prepare(len: usize) -> *mut u8 {
        if len == 0 || len > MAX_FRAME + 3 * MAX_SOURCE {
            return std::ptr::null_mut();
        }
        BUFFER.with_borrow_mut(|buf| {
            buf.clear();
            buf.resize(len, 0);
            buf.as_mut_ptr()
        })
    }

    fn run(buf: &[u8], mode: u32, lengths: [usize; 3]) -> Result<Option<String>, String> {
        let mut input = std::str::from_utf8(buf).map_err(|_| "bad UTF-8")?;
        let mut fields = [""; 3];
        for (field, n) in fields.iter_mut().zip(lengths) {
            if n > MAX_SOURCE {
                return Err("source too large".into());
            }
            (*field, input) = input.split_at_checked(n).ok_or("bad frame")?;
        }
        let [policy, edge, source] = fields;
        if input.len() > MAX_FRAME {
            return Err("snapshot too large".into());
        }
        if (4..=6).contains(&mode) {
            if !edge.is_empty() {
                return Err("expected fixed inputs".into());
            }
            return match mode {
                4 if input.is_empty() => {
                    let checker = Checker::new(policy, Integers::Machine)?;
                    Ok((checker.check_machine(source)? == Verdict::Verified)
                        .then(|| "machine".into()))
                }
                5 if input.is_empty() && source.is_empty() => {
                    raspel::api::machine_snapshot(policy, None)
                }
                6 if !input.is_empty() && !source.is_empty() => {
                    raspel::api::machine_snapshot(policy, Some((input, source)))
                }
                _ => Err("invalid machine operation".into()),
            };
        }
        if matches!(mode, 3 | 7 | 8) {
            if !edge.is_empty() || !input.is_empty() {
                return Err("independent proofs require the full trace in one program".into());
            }
            let checker = Checker::new(policy, Integers::Mathematical)?;
            let (verdict, tag) = if mode == 8 {
                (checker.check_sums(source)?, "sums")
            } else if mode == 7 {
                (checker.check_nested(source)?, "nested")
            } else {
                (checker.check_affine(source)?, "affine")
            };
            return Ok((verdict == Verdict::Verified).then(|| tag.into()));
        }
        let mut state = if input.is_empty() {
            let Some(state) = BoundedSession::new(policy, edge)? else {
                return Ok(None);
            };
            state
        } else {
            BoundedSession::restore(policy, edge, input)?
        };
        let verdict = match mode {
            0 if input.is_empty() && source.is_empty() => Verdict::Verified,
            1 if !source.trim().is_empty() => state.admit(source)?,
            2 if !input.is_empty() && source.is_empty() => state.advance()?,
            _ => return Err("invalid operation".into()),
        };
        Ok((verdict == Verdict::Verified).then(|| state.snapshot()))
    }

    // Positive byte count = verified, zero = denied, negative = error.
    #[no_mangle]
    pub extern "C" fn step(mode: u32, rules: usize, edge: usize, source: usize) -> i32 {
        BUFFER.with_borrow_mut(|buf| {
            let result = run(buf, mode, [rules, edge, source]);
            buf.clear();
            match result {
                Ok(Some(snapshot)) => {
                    *buf = snapshot.into_bytes();
                    buf.len() as i32
                }
                Ok(None) => 0,
                Err(_) => -1,
            }
        })
    }

    #[no_mangle]
    pub extern "C" fn result() -> *const u8 {
        BUFFER.with_borrow(|buf| buf.as_ptr())
    }
}
