use raspel_continuity::tls::Server;
use raspel_continuity::{serve, Sqlite};
use std::{
    env, io,
    net::{SocketAddr, TcpListener},
    path::Path,
    process::ExitCode,
    thread,
    time::Duration,
};

fn listen(path: &Path, addr: SocketAddr, dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let server = &Server::new(dir)?;
    let mut stores = Vec::new();
    for _ in 0..4 {
        stores.push(Sqlite::open(path)?);
    }
    let listener = &TcpListener::bind(addr)?;
    println!("{}", listener.local_addr()?);
    thread::scope(|scope| {
        for mut db in stores {
            scope.spawn(move || loop {
                match listener.accept() {
                    Ok((socket, _)) => {
                        // Drop this connection on any failure. No disclosure
                        // metadata or peer-supplied payload goes to the log.
                        let _ = server.serve_one(&mut db, socket, Duration::from_secs(10));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(100)),
                }
            });
        }
    });
    Ok(())
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let [cmd, file, addr, dir] = args.as_slice() {
        if cmd == "serve-tls" {
            return listen(
                Path::new(file),
                addr.to_str().ok_or("invalid socket address")?.parse()?,
                Path::new(dir),
            );
        }
    }
    let [cmd, file] = args.as_slice() else {
        return Err("usage: raspel-witness init|serve /absolute/path.db or serve-tls /absolute/path.db IP:PORT IDENTITY_DIR".into());
    };
    if cmd == "init" {
        let witness = Sqlite::create(Path::new(file))?;
        for b in witness.id() {
            print!("{b:02x}");
        }
        println!();
    } else if cmd == "serve" {
        let mut witness = Sqlite::open(Path::new(file))?;
        serve(&mut witness, io::stdin().lock(), io::stdout().lock())?;
    } else {
        return Err("expected init or serve".into());
    }
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("witness unavailable ({e})");
            ExitCode::FAILURE
        }
    }
}
