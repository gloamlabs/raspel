//! One child, one request. The host never loads a worker-supplied module.
//! No variable-size allocations are based on an untrusted reply.
mod macos;
mod transport;

use super::{compile, invoke, Result, Val, FUEL, MAX_BYTES, MAX_INPUTS, MAX_SLOTS};
use std::io::{self, Read, Write};
use std::process::{Command, ExitCode};
use std::time::Duration;

const READY: &[u8; 4] = b"RDY1";
const REQUEST: &[u8; 4] = b"RWP1";
const REPLY: &[u8; 4] = b"OK01";
const HEADER: usize = 12;
const TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) fn probe() -> Result<()> {
    exchange(&[], &[], &mut [])
}

pub(super) fn exchange(bytes: &[u8], args: &[Val], out: &mut [Val]) -> Result<()> {
    if bytes.len() > MAX_BYTES || args.len() > MAX_INPUTS || out.len() > 2 * MAX_SLOTS {
        return Err("Wasm worker request exceeds limits".into());
    }
    let mut frame = Vec::with_capacity(HEADER + bytes.len() + args.len() * 8);
    frame.extend_from_slice(REQUEST);
    frame.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    frame.extend_from_slice(&(args.len() as u16).to_le_bytes());
    frame.extend_from_slice(&(out.len() as u16).to_le_bytes());
    frame.extend_from_slice(bytes);
    for arg in args {
        let word = arg.i64().ok_or("expected scalar worker argument")?;
        frame.extend_from_slice(&word.to_le_bytes());
    }

    let exe = std::env::current_exe().map_err(|_| "Wasm worker executable unavailable")?;
    let mut cmd = Command::new(exe);
    cmd.arg("__raspel_worker_v1");
    let mut reply = vec![0; REPLY.len() + out.len() * 8];
    if let Err(error) = transport::run(&mut cmd, &frame, &mut reply, TIMEOUT) {
        // Only synthetic diagnostics may distinguish failures after a
        // request. Never forward a child message, frame or exit code.
        #[cfg(feature = "worker-diagnostics")]
        return Err(format!("Wasm worker failure: {error}"));
        #[cfg(not(feature = "worker-diagnostics"))]
        {
            let _ = error;
            return Err("Wasm worker unavailable, failed or timed out".into());
        }
    }
    if !reply.starts_with(REPLY) {
        return Err("invalid Wasm worker response".into());
    }
    let (words, _) = reply[REPLY.len()..].as_chunks::<8>();
    for (val, &word) in out.iter_mut().zip(words) {
        *val = Val::I64(i64::from_le_bytes(word));
    }
    Ok(())
}

// Entry from the freshly exec'd binary. No parsing or reads before confinement.
pub(crate) fn entry() -> ExitCode {
    if serve().is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

fn serve() -> io::Result<()> {
    macos::restrict()?;
    let mut output = io::stdout().lock();
    output.write_all(READY)?;
    output.flush()?;
    let mut frame = Vec::new();
    io::stdin()
        .lock()
        .take((HEADER + MAX_BYTES + 8 * MAX_INPUTS + 1) as u64)
        .read_to_end(&mut frame)?;
    let result = evaluate(&frame).map_err(|_| io::ErrorKind::InvalidData)?;
    output.write_all(REPLY)?;
    for value in result {
        let n = value.i64().ok_or(io::ErrorKind::InvalidData)?;
        output.write_all(&n.to_le_bytes())?;
    }
    output.flush()
}

fn evaluate(frame: &[u8]) -> Result<Vec<Val>> {
    if frame.len() < HEADER || !frame.starts_with(REQUEST) {
        return Err("invalid worker header".into());
    }
    let size = u32::from_le_bytes(frame[4..8].try_into().unwrap()) as usize;
    let inputs = u16::from_le_bytes(frame[8..10].try_into().unwrap()) as usize;
    let outputs = u16::from_le_bytes(frame[10..12].try_into().unwrap()) as usize;
    if size > MAX_BYTES
        || inputs > MAX_INPUTS
        || outputs > 2 * MAX_SLOTS
        || !outputs.is_multiple_of(2)
        || (outputs == 0 && inputs != 0)
        || frame.len() != HEADER + size + 8 * inputs
    {
        return Err("invalid worker dimensions".into());
    }
    let (bytes, words) = frame[HEADER..].split_at(size);
    if outputs == 0 {
        // A zero-length module probes sandbox startup. Otherwise validate only.
        if !bytes.is_empty() {
            compile(bytes)?;
        }
        return Ok(Vec::new());
    }
    let (words, _) = words.as_chunks::<8>();
    let args: Vec<_> = words
        .iter()
        .map(|&x| Val::I64(i64::from_le_bytes(x)))
        .collect();
    let mut out = vec![Val::I64(0); outputs];
    invoke(bytes, &args, &mut out, FUEL)?;
    Ok(out)
}
