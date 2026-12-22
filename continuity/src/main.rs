use raspel_continuity::{serve, Sqlite};
use std::{env, io, path::Path, process::ExitCode};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [cmd, file] = args.as_slice() else {
        return Err("usage: raspel-witness init|serve /absolute/path.db".into());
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
