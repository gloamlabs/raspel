//! Synthetic local demonstration only. Real authorities belong on different
//! machines under separate administration. The compiler is a dev dependency.
use raspel::api::certify;
use raspel_continuity::{Candidate, Credentials, Error, PairedHistory, Sqlite, SEALED_BYTES};
use std::fs;

const POLICY: &str = include_str!("../../examples/fees/fees.rpl");
const FIRST: &str = include_str!("../../examples/fees/first.ras");
const SECOND: &str = include_str!("../../examples/fees/second.ras");
const NEUTRAL: &str = "input balance: Int; reveal true to shop;";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)?;
    let path = dir.path().join("a.db");
    let mut a = Sqlite::create(&path)?;
    let mut b = Sqlite::create(&dir.path().join("b.db"))?;
    let x = Credentials::generate(a.id())?;
    let y = Credentials::generate(b.id())?;
    let history = PairedHistory::new(&x, &y, "wallet")?;

    let c = certify(POLICY, NEUTRAL)?;
    let first = certify(POLICY, FIRST)?;
    let second = certify(POLICY, SECOND)?;
    let init = Candidate::verify(POLICY, NEUTRAL, &c.wasm, &c.proof)?;
    let fee100 = Candidate::verify(POLICY, FIRST, &first.wasm, &first.proof)?;
    let fee101 = Candidate::verify(POLICY, SECOND, &second.wasm, &second.proof)?;
    println!(
        "Both fee queries verify independently. Each encrypted checkpoint is {SEALED_BYTES} bytes."
    );
    let _ = history.start(&mut a, &mut b, &init)?;
    // Simulate a snapshot of just one stopped authority.
    drop(a);
    let backup = dir.path().join("backup.db");
    fs::copy(&path, &backup)?;
    let mut a = Sqlite::open(&path)?;
    let admitted = history.admit(&mut a, &mut b, &fee100)?;
    println!("ALLOW fee 100 at revision {}", admitted.revision());

    // A restored client has no local checkpoint to trust.
    let client = PairedHistory::new(&x, &y, "wallet")?;
    assert_eq!(
        client.start(&mut a, &mut b, &fee101).err(),
        Some(Error::Conflict)
    );
    assert_eq!(
        client.admit(&mut a, &mut b, &fee101).err(),
        Some(Error::Denied)
    );
    println!("DENY fee 101 after client restore. Together the answers could isolate 5100.");
    let repeated = client.admit(&mut a, &mut b, &fee100)?;
    println!("ALLOW fee 100 again at revision {}", repeated.revision());

    drop(a);
    fs::copy(&backup, &path)?;
    let mut stale = Sqlite::open(&path)?;
    assert_eq!(
        client.admit(&mut stale, &mut b, &fee101).err(),
        Some(Error::Diverged)
    );
    println!("BLOCK after restoring witness A to revision 1 while B is at revision 4.");
    Ok(())
}
