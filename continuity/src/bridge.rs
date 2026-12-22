//! One Chrome native-messaging request per process. The browser cannot
//! choose a roster, scope, file, endpoint, credential or enrollment mode.
#![forbid(unsafe_code)]
mod roster;
use raspel_continuity::{Error, PredicateHistory};
use serde::Deserialize;
use std::{
    env,
    io::{self, Read, Write},
    path::PathBuf,
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    nonce: String,
    subjects: Vec<String>,
    predicate: String,
}

fn digest(value: &str) -> Result<[u8; 32], Error> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::Invalid);
    }
    let mut bytes = [0; 32];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|_| Error::Invalid)?;
    }
    Ok(bytes)
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(env::var_os("RASPEL_ROSTER").ok_or(Error::Invalid)?);
    roster::with_history(&dir, process)
}

fn process(history: &mut PredicateHistory<'_>) -> Result<(), Box<dyn std::error::Error>> {
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--enroll")) {
        history.enroll()?;
        return Ok(());
    }
    let mut input = io::stdin().lock();
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let size = u32::from_ne_bytes(header) as usize;
    if !(1..=4096).contains(&size) {
        return Err(Error::Invalid.into());
    }
    let mut body = Zeroizing::new(vec![0; size]);
    input.read_exact(&mut body)?;
    let req: Request = serde_json::from_slice(&body)?;
    if req.version != 1 || !(1..=32).contains(&req.subjects.len()) {
        return Err(Error::Invalid.into());
    }
    digest(&req.nonce)?;
    let subjects = req
        .subjects
        .iter()
        .map(|s| digest(s))
        .collect::<Result<Vec<_>, _>>()?;
    let allowed = match history.admit(&subjects, digest(&req.predicate)?) {
        Ok(_) => true,
        Err(Error::Denied) => false,
        Err(e) => return Err(e.into()),
    };
    let output =
        serde_json::to_vec(&serde_json::json!({"version":1,"nonce":req.nonce,"allowed":allowed}))?;
    let mut stdout = io::stdout().lock();
    stdout.write_all(&(output.len() as u32).to_ne_bytes())?;
    stdout.write_all(&output)?;
    stdout.flush()?;
    Ok(())
}

fn main() -> std::process::ExitCode {
    if run().is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        eprintln!("Raspel disclosure unavailable");
        std::process::ExitCode::FAILURE
    }
}
