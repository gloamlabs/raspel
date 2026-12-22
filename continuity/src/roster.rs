//! Load the fixed roster for a trusted host. No endpoint is chosen by a request.
use raspel_continuity::{tls::Remote, Credentials, Error, PredicateHistory, Witness};
use std::{fs, path::Path, time::Duration};
use zeroize::Zeroizing;

pub fn with_history<T>(
    dir: &Path,
    run: impl FnOnce(&mut PredicateHistory<'_>) -> Result<T, Box<dyn std::error::Error>>,
) -> Result<T, Box<dyn std::error::Error>> {
    if !dir.is_absolute() {
        return Err(Error::Invalid.into());
    }
    let roster = fs::read_to_string(dir.join("members"))?;
    let mut keys = Vec::new();
    let mut nodes: Vec<Box<dyn Witness + Send>> = Vec::new();
    let mut pins = Vec::new();
    for (i, line) in roster.lines().enumerate() {
        if i >= 16 {
            return Err(Error::Invalid.into());
        }
        let (addr, name) = line.split_once(' ').ok_or(Error::Invalid)?;
        let path = dir.join(i.to_string());
        let pin = fs::read(path.join("peer.der"))?;
        if pins.contains(&pin) {
            return Err(Error::Invalid.into());
        }
        pins.push(pin);
        let secret = Zeroizing::new(fs::read(path.join("session.bin"))?);
        keys.push(Credentials::from_trusted_store(
            secret.as_slice().try_into()?,
        ));
        nodes.push(Box::new(Remote::new(
            addr.parse()?,
            name,
            &path,
            Duration::from_secs(5),
        )?));
    }
    let mut history = PredicateHistory::new(&keys, nodes, Duration::from_secs(6))?;
    // Only the trusted host selects the scheduler. A request cannot set it.
    if std::env::var_os("RASPEL_FAST_QUORUM").as_deref() == Some(std::ffi::OsStr::new("1")) {
        history = history.with_fast_quorums();
    }
    run(&mut history)
}
