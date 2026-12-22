//! Standalone browser verifier. The worker supplies four contiguous fields.
//! No compiler code, private input or host imports.
fn main() {}

#[cfg(target_arch = "wasm32")]
mod browser {
    use raspel_proof::{verify, MAX_ARTIFACT, MAX_SOURCE};
    use std::cell::RefCell;
    thread_local! {
        static BUFFER:RefCell<Vec<u8>>=const {RefCell::new(Vec::new())};
    }

    #[no_mangle]
    pub extern "C" fn prepare(n: usize) -> *mut u8 {
        if n == 0 || n > 2 * (MAX_SOURCE + MAX_ARTIFACT) {
            return std::ptr::null_mut();
        }
        BUFFER.with_borrow_mut(|buf| {
            buf.resize(n, 0);
            buf.as_mut_ptr()
        })
    }

    fn check(data: &[u8], policy: usize, program: usize, module: usize) -> Option<()> {
        let (rules, rest) = data.split_at_checked(policy)?;
        let (source, rest) = rest.split_at_checked(program)?;
        let (bytes, proof) = rest.split_at_checked(module)?;
        verify(
            std::str::from_utf8(rules).ok()?,
            std::str::from_utf8(source).ok()?,
            bytes,
            proof,
        )
        .ok()
    }

    #[no_mangle]
    pub extern "C" fn accept(policy: usize, program: usize, module: usize) -> u32 {
        BUFFER.with_borrow(|buf| u32::from(check(buf, policy, program, module).is_some()))
    }
}
