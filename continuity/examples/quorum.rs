//! Four local SQLite files simulate separate operators. All data is synthetic.
use raspel::api::certify;
use raspel_continuity::{Candidate, Channel, Credentials, Error, QuorumHistory, Sqlite, Witness};
use std::{fs, io, path::Path, time::Duration};

const POLICY: &str = include_str!("../../examples/fees/fees.rpl");
const FIRST: &str = include_str!("../../examples/fees/first.ras");
const SECOND: &str = include_str!("../../examples/fees/second.ras");

fn connect<'a>(
    dir: &Path,
    keys: &'a [Credentials],
    offline: &[usize],
) -> Result<QuorumHistory<'a>, Error> {
    let mut nodes: Vec<Box<dyn Witness + Send>> = Vec::new();
    for i in 0..keys.len() {
        if offline.contains(&i) {
            nodes.push(Box::new(Channel::new(io::empty(), io::sink())));
        } else {
            nodes.push(Box::new(Sqlite::open(&dir.join(format!("{i}.db")))?));
        }
    }
    QuorumHistory::new(keys, "wallet", nodes, Duration::from_secs(10))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)?;
    let root = dir.path();
    let mut keys = Vec::new();
    for i in 0..4 {
        let db = Sqlite::create(&root.join(format!("{i}.db")))?;
        keys.push(Credentials::generate(db.id())?);
    }
    let a = certify(POLICY, FIRST)?;
    let b = certify(POLICY, SECOND)?;
    let first = Candidate::verify(POLICY, FIRST, &a.wasm, &a.proof)?;
    let second = Candidate::verify(POLICY, SECOND, &b.wasm, &b.proof)?;
    let backup = root.join("empty.db");
    fs::copy(root.join("0.db"), &backup)?;
    {
        let mut h = connect(root, &keys, &[3])?;
        let r = h.start(&first)?;
        println!(
            "ALLOW fee 100 at revision {} with witness 3 offline ({} of 4 required)",
            r.revision(),
            h.threshold()
        );
    }
    // Roll back one authority while another still has never seen the charge.
    // The next quorum intersects the first at witnesses 0 and 2. Only 2
    // retains the disclosure among the three reachable nodes.
    fs::copy(&backup, root.join("0.db"))?;
    {
        let mut h = connect(root, &keys, &[1])?;
        assert_eq!(h.admit(&second).err(), Some(Error::Denied));
        println!("DENY fee 101 with two stale copies and one current copy");
    }
    {
        let mut h = connect(root, &keys, &[0, 2])?;
        assert_eq!(h.admit(&second).err(), Some(Error::NoQuorum));
        println!("BLOCK with only two witnesses online");
    }
    let mut h = connect(root, &keys, &[])?;
    let repeated = h.admit(&first)?;
    println!(
        "ALLOW repeat at revision {} after reconnection",
        repeated.revision()
    );
    Ok(())
}
