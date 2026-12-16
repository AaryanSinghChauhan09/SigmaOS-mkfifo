// SPDX-License-Identifier: GPL-3.0-or-later
//! CLI for the SigmaOS `mkfifo` port — faithful to GNU coreutils
//! mkfifo: getopt_long "m:Z" (permuting), unique-prefix long options,
//! --context optional argument, -m compiled only after the operand
//! check, verbatim argv[0] diagnostics, GNU-exact --help/--version.
#![forbid(unsafe_code)]

use sigmaos_mkfifo::{compute_newmode, create_fifo, lc_messages_is_en};
use std::env;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;

fn prog() -> Vec<u8> {
    env::args_os()
        .next()
        .map(|s| s.as_bytes().to_vec())
        .unwrap_or_else(|| b"mkfifo".to_vec())
}

fn stderr_write(b: &[u8]) {
    let _ = std::io::stderr().write_all(b);
}

const HELP: &str = r#"Usage: %s [OPTION]... NAME...
Create named pipes (FIFOs) with the given NAMEs.

Mandatory arguments to long options are mandatory for short options too.
  -m, --mode=MODE    set file permission bits to MODE, not a=rw - umask
  -Z                   set the SELinux security context to default type
      --context[=CTX]  like -Z, or if CTX is specified then set the SELinux
                         or SMACK security context to CTX
      --help        display this help and exit
      --version     output version information and exit

GNU coreutils online help: <https://www.gnu.org/software/coreutils/>
Full documentation <https://www.gnu.org/software/coreutils/mkfifo>
or available locally via: info '(coreutils) mkfifo invocation'
"#;

const TRANSLATION_BUGS: &str =
    "Report any translation bugs to <https://translationproject.org/team/>\n";

const VERSION: &str = "mkfifo (GNU coreutils) 9.4\n\
Copyright (C) 2023 Free Software Foundation, Inc.\n\
License GPLv3+: GNU GPL version 3 or later <https://gnu.org/licenses/gpl.html>.\n\
This is free software: you are free to change and redistribute it.\n\
There is NO WARRANTY, to the extent permitted by law.\n\
\n\
Written by David MacKenzie.\n";

fn usage_success() -> ! {
    let p = prog();
    let mut out = Vec::new();
    let mut rest = HELP.as_bytes();
    if let Some(i) = rest.windows(2).position(|w| w == b"%s") {
        out.extend_from_slice(&rest[..i]);
        out.extend_from_slice(&p);
        rest = &rest[i + 2..];
    }
    out.extend_from_slice(rest);
    if !lc_messages_is_en() {
        // emit_ancillary_info prints the note between the online-help
        // line and the "Full documentation" line.
        let marker = b"\nFull documentation";
        if let Some(i) = out.windows(marker.len()).position(|w| w == marker) {
            let tail: Vec<u8> = out.split_off(i + 1); // keep '\n' with head
            out.extend_from_slice(TRANSLATION_BUGS.as_bytes());
            out.extend_from_slice(&tail);
        } else {
            out.extend_from_slice(TRANSLATION_BUGS.as_bytes());
        }
    }
    let _ = std::io::stdout().write_all(&out);
    std::process::exit(0);
}

fn try_help() -> ! {
    let mut m = b"Try '".to_vec();
    m.extend_from_slice(&prog());
    m.extend_from_slice(b" --help' for more information.\n");
    stderr_write(&m);
    std::process::exit(1);
}

fn getopt_error(msg: &[u8]) -> ! {
    let mut m = prog();
    m.extend_from_slice(b": ");
    m.extend_from_slice(msg);
    m.push(b'\n');
    stderr_write(&m);
    try_help();
}

/// is_smack_enabled(3)-equivalent probe used by mkfifo.c's -Z handling.
fn smack_enabled() -> bool {
    Path::new("/sys/fs/smackfs").exists()
}

/// is_selinux_enabled(3)-equivalent probe.
fn selinux_enabled() -> bool {
    Path::new("/sys/fs/selinux").exists()
}

#[derive(Clone, Copy, PartialEq)]
enum HasArg {
    None,
    Required,
    Optional,
}

struct LongOpt {
    name: &'static [u8],
    code: i32,
    has_arg: HasArg,
}

// Order matches mkfifo.c longopts[] (SELinux context option first).
const LONGOPTS: &[LongOpt] = &[
    LongOpt {
        name: b"context",
        code: b'Z' as i32,
        has_arg: HasArg::Optional,
    },
    LongOpt {
        name: b"mode",
        code: b'm' as i32,
        has_arg: HasArg::Required,
    },
    LongOpt {
        name: b"help",
        code: -2,
        has_arg: HasArg::None,
    },
    LongOpt {
        name: b"version",
        code: -3,
        has_arg: HasArg::None,
    },
];

struct Parsed {
    mode_spec: Option<Vec<u8>>,
    operands: Vec<Vec<u8>>,
}

fn parse_args(args: &[Vec<u8>]) -> Parsed {
    let mut p = Parsed {
        mode_spec: None,
        operands: Vec::new(),
    };
    let posix = env::var_os("POSIXLY_CORRECT").is_some();
    let mut options = true;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if options && a.as_slice() == b"--" {
            options = false;
        } else if options && a.len() > 2 && a[0] == b'-' && a[1] == b'-' {
            let body = &a[2..];
            let eq = body.iter().position(|&b| b == b'=');
            let (name, inline_arg) = match eq {
                Some(p) => (&body[..p], Some(&body[p + 1..])),
                None => (body, None),
            };
            if name.is_empty() {
                getopt_error(b"unrecognized option '--'");
            }
            let mut found: Option<&LongOpt> = LONGOPTS.iter().find(|o| o.name == name);
            if found.is_none() {
                let matches: Vec<&LongOpt> = LONGOPTS
                    .iter()
                    .filter(|o| o.name.len() > name.len() && o.name.starts_with(name))
                    .collect();
                if !matches.is_empty() && matches.iter().all(|m| m.code == matches[0].code) {
                    found = Some(matches[0]);
                } else if matches.len() > 1 {
                    let mut msg = b"option '--".to_vec();
                    msg.extend_from_slice(body);
                    msg.extend_from_slice(b"' is ambiguous; possibilities:");
                    for m in &matches {
                        msg.extend_from_slice(b" '--");
                        msg.extend_from_slice(m.name);
                        msg.push(b'\'');
                    }
                    getopt_error(&msg);
                }
            }
            match found {
                None => {
                    let mut msg = b"unrecognized option '--".to_vec();
                    msg.extend_from_slice(body);
                    msg.push(b'\'');
                    getopt_error(&msg);
                }
                Some(lo) => match lo.has_arg {
                    HasArg::None => {
                        if inline_arg.is_some() {
                            let mut msg = b"option '--".to_vec();
                            msg.extend_from_slice(lo.name);
                            msg.extend_from_slice(b"' doesn't allow an argument");
                            getopt_error(&msg);
                        }
                        apply_long(&mut p, lo.code, None);
                    }
                    HasArg::Required => {
                        let arg: Vec<u8> = match inline_arg {
                            Some(v) => v.to_vec(),
                            None => {
                                i += 1;
                                if i >= args.len() {
                                    let mut msg = b"option '--".to_vec();
                                    msg.extend_from_slice(lo.name);
                                    msg.extend_from_slice(b"' requires an argument");
                                    getopt_error(&msg);
                                }
                                args[i].clone()
                            }
                        };
                        apply_long(&mut p, lo.code, Some(&arg));
                    }
                    HasArg::Optional => {
                        apply_long(&mut p, lo.code, inline_arg);
                    }
                },
            }
        } else if options && a.len() > 1 && a[0] == b'-' {
            let mut j = 1;
            while j < a.len() {
                let c = a[j];
                match c {
                    b'Z' => {
                        // -Z: optarg is NULL in C.
                        apply_z(None);
                        j += 1;
                    }
                    b'm' => {
                        let arg: Vec<u8> = if j + 1 < a.len() {
                            a[j + 1..].to_vec()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                getopt_error(b"option requires an argument -- 'm'");
                            }
                            args[i].clone()
                        };
                        p.mode_spec = Some(arg);
                        j = a.len();
                    }
                    _ => {
                        let mut msg = b"invalid option -- '".to_vec();
                        msg.push(c);
                        msg.push(b'\'');
                        getopt_error(&msg);
                    }
                }
            }
        } else {
            p.operands.push(a.clone());
            if posix {
                options = false;
            }
        }
        i += 1;
    }
    p
}

fn apply_long(p: &mut Parsed, code: i32, arg: Option<&[u8]>) {
    match code {
        c if c == b'm' as i32 => p.mode_spec = arg.map(|a| a.to_vec()),
        c if c == b'Z' as i32 => apply_z(arg),
        -2 => usage_success(),
        -3 => {
            let _ = std::io::stdout().write_all(VERSION.as_bytes());
            std::process::exit(0);
        }
        _ => unreachable!(),
    }
}

/// case 'Z' in mkfifo.c: context handling gated on kernel LSM support.
fn apply_z(arg: Option<&[u8]>) {
    if smack_enabled() {
        // scontext = optarg; on non-Smack-capable port we can only
        // record that a context was requested.
        let _ = arg;
    } else if selinux_enabled() {
        // SELinux path needs libselinux (defaultcon/setfscreatecon);
        // unreachable on kernels without /sys/fs/selinux.
        let _ = arg;
    } else if arg.is_some() {
        let mut m = prog();
        m.extend_from_slice(
            b": warning: ignoring --context; it requires an SELinux/SMACK-enabled kernel\n",
        );
        stderr_write(&m);
    }
}

fn main() -> ExitCode {
    let args: Vec<Vec<u8>> = env::args_os()
        .skip(1)
        .map(|s| s.as_bytes().to_vec())
        .collect();
    let p = parse_args(&args);
    let pr = prog();

    if p.operands.is_empty() {
        let mut m = pr.clone();
        m.extend_from_slice(b": missing operand\n");
        stderr_write(&m);
        try_help();
    }

    // -m is compiled only after the operand check (mkfifo.c order).
    let newmode = match compute_newmode(p.mode_spec.as_deref(), &pr) {
        Ok(m) => m,
        Err(()) => return ExitCode::from(1),
    };
    let specified_mode = p.mode_spec.is_some();

    let mut ok = true;
    for name in &p.operands {
        if !create_fifo(name, newmode, specified_mode, &pr) {
            ok = false;
        }
    }
    let _ = io::stdout().flush();
    ExitCode::from(if ok { 0 } else { 1 })
}
