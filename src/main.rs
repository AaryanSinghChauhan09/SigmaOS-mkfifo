#![forbid(unsafe_code)]
use sigmaos_mkfifo::mkfifo;
use std::env;
use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "--version") {
        println!("Usage: mkfifo [OPTION]... NAME...\n\nCreate named pipes (FIFOs) with the given NAMEs.\n\n  -m, --mode=MODE   set file mode (as in chmod), not a+rw - umask\n      --help        display this help and exit\n      --version     output version information and exit");
        return ExitCode::SUCCESS;
    }
    let mut names = Vec::new();
    let mut mode = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-m" | "--mode" => {
                i += 1;
                if i < args.len() {
                    mode = u32::from_str_radix(args[i].trim_start_matches('0'), 8).ok();
                }
            }
            s if s.starts_with("--mode=") => {
                mode = u32::from_str_radix(s[7..].trim_start_matches('0'), 8).ok()
            }
            s if s.starts_with("-m") && s.len() > 2 => {
                mode = u32::from_str_radix(s[2..].trim_start_matches('0'), 8).ok()
            }
            s if s.starts_with('-') && s.len() > 1 => {
                eprintln!("mkfifo: invalid option -- '{}'", &s[1..2]);
                return ExitCode::from(1);
            }
            _ => names.push(a.clone()),
        }
        i += 1;
    }
    if names.is_empty() {
        eprintln!("mkfifo: missing operand");
        eprintln!("Try 'mkfifo --help' for more information.");
        return ExitCode::from(1);
    }
    let mut status = ExitCode::SUCCESS;
    for n in &names {
        if let Err(e) = mkfifo(n, mode) {
            let _ = writeln!(io::stderr(), "mkfifo: cannot create fifo '{n}': {e}");
            status = ExitCode::from(1);
        }
    }
    status
}
