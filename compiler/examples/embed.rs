//! An application compiling the same proof requests for Rust and Wasm.
//! The inputs are symbolic. The host never supplies a person's age.
use raspel::api::{Checker, Integers, Solver, Verdict};

const POLICY: &str = include_str!("../../examples/symbolic/eligibility.rpl");
const APP_A: &str = include_str!("../../examples/session/adult.ras");
const APP_B: &str = include_str!("../../examples/session/over21.ras");

fn run(solver: &Solver<'_>) -> Result<[Verdict; 3], String> {
    let checker = Checker::new(POLICY, Integers::Machine)?;
    let b_alone = checker.check(APP_B, solver)?;
    let mut session = checker.session();
    let a = session.admit(APP_A, solver)?;
    let b_after_a = session.admit(APP_B, solver)?;
    Ok([a, b_alone, b_after_a])
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), String> {
    let answers = run(&raspel::api::z3)?;
    println!(
        "App A {:?} | App B {:?} | Together {:?}",
        answers[0], answers[1], answers[2]
    );
    assert_eq!(
        answers,
        [Verdict::Verified, Verdict::Verified, Verdict::Denied]
    );
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::*;

    #[link(wasm_import_module = "host")]
    unsafe extern "C" {
        fn solve(input: *const u8, len: usize, output: *mut u8, capacity: usize) -> usize;
    }

    fn ask(script: &str) -> Result<String, String> {
        // This verdict-only demo expects a few short answers. Zero means
        // the host failed, including when a response exceeds the buffer.
        let mut reply = [0u8; 1024];
        // SAFETY: the trusted synchronous host reads only the script and
        // writes at most capacity bytes. Neither slice outlives this call.
        let n = unsafe {
            solve(
                script.as_ptr(),
                script.len(),
                reply.as_mut_ptr(),
                reply.len(),
            )
        };
        if n == 0 || n > reply.len() {
            return Err("solver unavailable or response too large".into());
        }
        String::from_utf8(reply[..n].to_vec()).map_err(|e| e.to_string())
    }

    // Bits 0, 1 and 2 correspond to the three verdicts. An
    // unavailable or inconclusive solver invalidates the entire run.
    #[no_mangle]
    pub extern "C" fn check_demo() -> i32 {
        let Ok(answers) = run(&ask) else { return -1 };
        answers
            .into_iter()
            .enumerate()
            .fold(0, |mask, (i, answer)| {
                mask | (i32::from(answer == Verdict::Verified) << i)
            })
    }
}
