// SPDX-License-Identifier: GPL-3.0-or-later
//! Integration tests for the SigmaOS mkfifo port — binary-level
//! differential checks against GNU mkfifo where deterministic, plus
//! unit coverage of compute_newmode/create_fifo.

use pretty_assertions::assert_eq;
use sigmaos_mkfifo::{compute_newmode, create_fifo};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sigmkfifo-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn is_fifo(p: &Path) -> bool {
    fs::symlink_metadata(p)
        .map(|m| m.file_type().is_fifo())
        .unwrap_or(false)
}

fn mode_of(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

// ---------- unit ----------

#[test]
fn default_mode_is_666_minus_umask() {
    // compute_newmode(None) == MODE_RW_UGO (0666); the kernel applies umask.
    assert_eq!(compute_newmode(None, b"mkfifo").unwrap(), 0o666);
}

#[test]
fn invalid_mode_rejected() {
    assert!(compute_newmode(Some(b"badmode"), b"mkfifo").is_err());
}

#[test]
fn mode_outside_permission_bits_rejected() {
    assert!(compute_newmode(Some(b"1777"), b"mkfifo").is_err());
}

#[test]
fn create_fifo_makes_fifo() {
    let d = tmpdir("unit");
    let p = d.join("f");
    assert!(create_fifo(
        p.as_os_str().as_bytes(),
        0o666,
        false,
        b"mkfifo"
    ));
    assert!(is_fifo(&p));
    let _ = fs::remove_dir_all(&d);
}

// ---------- binary differential ----------

fn run_with(dir: &Path, sig: bool, args: &[&str]) -> (Vec<u8>, Vec<u8>, i32) {
    // argv[0] must be literally "mkfifo" for both: invoke via PATH.
    let o = Command::new("mkfifo")
        .args(args)
        .current_dir(dir)
        .env(
            "PATH",
            if sig {
                format!(
                    "{}:{}",
                    Path::new(env!("CARGO_BIN_EXE_mkfifo"))
                        .parent()
                        .unwrap()
                        .display(),
                    std::env::var("PATH").unwrap_or_default()
                )
            } else {
                format!("/usr/bin:{}", std::env::var("PATH").unwrap_or_default())
            },
        )
        .output()
        .unwrap();
    (o.stdout, o.stderr, o.status.code().unwrap_or(-1))
}

fn fifo_modes(dir: &Path) -> Vec<(String, u32, bool)> {
    let mut v = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let n = e.file_name().to_string_lossy().into_owned();
        if n == "o" || n == "e" || n == "r" {
            continue;
        }
        let p = e.path();
        let ft = e.file_type().unwrap();
        if ft.is_fifo() {
            v.push((n, mode_of(&p), true));
        } else {
            v.push((n, 0, false));
        }
    }
    v.sort();
    v
}

fn assert_same(tag: &str, args: &[&str]) {
    let base = tmpdir(tag);
    let g = base.join("g");
    let s = base.join("s");
    fs::create_dir_all(&g).unwrap();
    fs::create_dir_all(&s).unwrap();
    for d in [&g, &s] {
        fs::create_dir_all(d.join("seed/sub")).unwrap();
        fs::write(d.join("seed/file"), b"x").unwrap();
        fs::create_dir(d.join("exist")).unwrap();
    }
    let (go, ge, grc) = run_with(&g, false, args);
    let (so, se, src) = run_with(&s, true, args);
    assert_eq!(
        (
            String::from_utf8_lossy(&go),
            String::from_utf8_lossy(&ge),
            grc
        ),
        (
            String::from_utf8_lossy(&so),
            String::from_utf8_lossy(&se),
            src
        ),
        "args {:?}",
        args
    );
    assert_eq!(fifo_modes(&g), fifo_modes(&s), "tree args {:?}", args);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn differential_matrix() {
    for args in [
        vec!["f1"],
        vec!["-m", "600", "f2"],
        vec!["-m", "u=rw,go=", "f3"],
        vec!["-m", "a+rwx", "f4"],
        vec!["-m", "777", "f5"],
        vec!["-m", "badmode", "f6"],
        vec!["--mode=640", "f7"],
        vec!["--mo=600", "f8"],
        vec!["-Z", "f9"],
        vec!["--context=foo", "f10"],
        vec!["--con", "f11"],
        vec!["nonexistent/deep/f12"],
        vec!["f13", "f14"],
        vec!["-m", "4755", "f15"],
        vec!["exist/x"],
        vec!["seed/file/x"],
        vec!["-m", "1777", "f16"],
        vec!["--", "-weird"],
        vec!["-m600", "f17"],
        vec!["-Zm", "700", "f18"],
    ] {
        assert_same(&format!("case{}", args.join("_")), &args);
    }
}

#[test]
fn missing_operand() {
    let d = tmpdir("miss");
    let (o, e, rc) = run_with(&d, true, &[]);
    assert_eq!(rc, 1);
    assert!(o.is_empty());
    assert!(String::from_utf8_lossy(&e).contains("missing operand"));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn help_version() {
    let d = tmpdir("hv");
    let (go, ge, grc) = run_with(&d, false, &["--help"]);
    let (so, se, src) = run_with(&d, true, &["--help"]);
    assert_eq!(grc, src);
    assert_eq!(String::from_utf8_lossy(&go), String::from_utf8_lossy(&so));
    assert!(ge.is_empty() && se.is_empty());
    let (go, _, _) = run_with(&d, false, &["--version"]);
    let (so, _, _) = run_with(&d, true, &["--version"]);
    assert_eq!(go, so);
    let _ = fs::remove_dir_all(&d);
}
