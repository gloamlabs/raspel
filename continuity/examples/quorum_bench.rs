//! Synthetic admission benchmark. Uses the actual RPC codec over local Unix
//! sockets with one independent temporary SQLite file per witness.
#[cfg(not(unix))]
fn main() {
    eprintln!("quorum_bench requires Unix sockets");
    std::process::exit(1);
}

#[cfg(unix)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    local::run()
}

#[cfg(unix)]
mod local {
    use raspel::api::certify;
    use raspel_continuity::{
        serve, Candidate, Channel, Credentials, Error, QuorumHistory, Sqlite, Witness, SEALED_BYTES,
    };
    use std::{
        io::{self, Read, Write},
        os::unix::net::UnixStream,
        sync::{
            atomic::{AtomicU64, Ordering::Relaxed},
            Arc,
        },
        thread,
        time::{Duration, Instant},
    };

    const POLICY: &str = include_str!("../../examples/fees/fees.rpl");
    const A: &str = include_str!("../../examples/fees/first.ras");
    const B: &str = include_str!("../../examples/fees/second.ras");

    struct Meter(UnixStream, Arc<AtomicU64>);

    impl Read for Meter {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.fetch_add(n as u64, Relaxed);
            Ok(n)
        }
    }
    impl Write for Meter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let n = self.0.write(buf)?;
            self.1.fetch_add(n as u64, Relaxed);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    fn percentile_ms(sorted: &[Duration], p: usize) -> f64 {
        sorted[(p * sorted.len()).div_ceil(100) - 1].as_secs_f64() * 1000.0
    }

    pub(super) fn run() -> Result<(), Box<dyn std::error::Error>> {
        let mut args = std::env::args().skip(1);
        let pairs: usize = args.next().as_deref().unwrap_or("20").parse()?;
        let n: usize = args.next().as_deref().unwrap_or("4").parse()?;
        let option = args.next();
        let cached = option.as_deref() == Some("--cached");
        if !(1..=1000).contains(&pairs)
            || (option.is_some() && !cached)
            || !matches!(n, 4 | 7 | 10 | 13 | 16)
            || args.next().is_some()
        {
            return Err(
                "usage: quorum_bench [pairs 1..1000] [members 4|7|10|13|16] [--cached]".into(),
            );
        }
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)?;
        let mut keys = Vec::new();
        let mut nodes: Vec<Box<dyn Witness + Send>> = Vec::new();
        let mut servers = Vec::new();
        let mut meters = Vec::new();
        let deadline = Duration::from_secs(30);
        for i in 0..n {
            let mut db = Sqlite::create(&dir.path().join(format!("{i}.db")))?;
            keys.push(Credentials::generate(db.id())?);
            let (client, server) = UnixStream::pair()?;
            for stream in [&client, &server] {
                stream.set_read_timeout(Some(deadline))?;
                stream.set_write_timeout(Some(deadline))?;
            }
            let rx = server.try_clone()?;
            servers.push(thread::spawn(move || serve(&mut db, rx, server)));
            let sent = Arc::new(AtomicU64::new(0));
            let received = Arc::new(AtomicU64::new(0));
            nodes.push(Box::new(Channel::new(
                Meter(client.try_clone()?, received.clone()),
                Meter(client, sent.clone()),
            )));
            meters.push((sent, received));
        }
        let mut h = QuorumHistory::new(&keys, "synthetic", nodes, deadline)?;
        if cached {
            h = h.with_encrypted_cache();
        }
        let a = certify(POLICY, A)?;
        let b = certify(POLICY, B)?;
        let allow = Candidate::verify(POLICY, A, &a.wasm, &a.proof)?;
        let deny = Candidate::verify(POLICY, B, &b.wasm, &b.proof)?;
        assert_eq!(h.start(&allow)?.revision(), 1);
        let mut revision = 1;
        let mut times = [Vec::with_capacity(pairs), Vec::with_capacity(pairs)];
        // RSPW v1 has a 102-byte request prefix and 38-byte response
        // prefix. An update sends two heads and receives one (32 B each).
        let body = SEALED_BYTES as u64;
        let mut expected = (2 * (102 + 64 + body), 2 * (38 + 32));
        if !cached {
            expected.0 += 102;
            expected.1 += 38 + 32 + body;
        }
        let mut bytes = None;
        // Warm up both paths. Reverse order every pair to balance position.
        for pair in 0..=pairs {
            for position in 0..2 {
                let kind = (position + pair) % 2;
                for (tx, rx) in &meters {
                    tx.store(0, Relaxed);
                    rx.store(0, Relaxed);
                }
                let candidate = if kind == 0 { &allow } else { &deny };
                let start = Instant::now();
                let result = h.admit(candidate);
                let elapsed = start.elapsed();
                revision += 1;
                if kind == 0 {
                    assert_eq!(result?.revision(), revision);
                } else {
                    assert_eq!(result.err(), Some(Error::Denied));
                }
                // Check every connection and direction, including warm-up.
                // No silently skipped member or variable-size denial.
                for (tx, rx) in &meters {
                    let count = (tx.load(Relaxed), rx.load(Relaxed));
                    assert_eq!(count, expected);
                    assert_eq!(*bytes.get_or_insert(count), count);
                }
                if pair > 0 {
                    times[kind].push(elapsed);
                }
            }
        }
        let threshold = h.threshold();
        drop(h);
        for server in servers {
            server.join().map_err(|_| "witness panicked")??;
        }
        let (tx, rx) = bytes.unwrap();
        println!(
            "members,threshold,decision,samples,sent_bytes,received_bytes,p50_ms,p95_ms,cached"
        );
        for (decision, mut samples) in ["allow", "deny"].into_iter().zip(times) {
            samples.sort_unstable();
            println!(
                "{n},{threshold},{decision},{pairs},{},{},{:.3},{:.3},{cached}",
                tx * n as u64,
                rx * n as u64,
                percentile_ms(&samples, 50),
                percentile_ms(&samples, 95)
            );
        }
        Ok(())
    }
}
