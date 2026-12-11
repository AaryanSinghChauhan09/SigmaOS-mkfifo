use sigmaos_mkfifo::{is_fifo, mkfifo};
use std::fs;

#[test]
fn creates_fifo() {
    let p = std::env::temp_dir().join(format!("sigfifo-{}", std::process::id()));
    let _ = fs::remove_file(&p);
    mkfifo(p.to_str().unwrap(), None).unwrap();
    assert!(is_fifo(&p));
    let _ = fs::remove_file(&p);
}

#[test]
fn fails_if_exists() {
    let p = std::env::temp_dir().join(format!("sigfifo2-{}", std::process::id()));
    fs::write(&p, b"x").unwrap();
    assert!(mkfifo(p.to_str().unwrap(), None).is_err());
    let _ = fs::remove_file(&p);
}
