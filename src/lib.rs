//! mkfifo — make named pipes (FIFOs).
#![forbid(unsafe_code)]

use rustix::fs::{mkfifoat, Mode, CWD};
use std::ffi::CString;
use std::io;
use std::path::Path;

/// Create a FIFO at `path` with the given mode (default 0o644 & ~umask via mkfifo).
pub fn mkfifo(path: &str, mode: Option<u32>) -> io::Result<()> {
    let c = CString::new(path).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let m = Mode::from_raw_mode(mode.unwrap_or(0o644));
    mkfifoat(CWD, &c, m).map_err(io::Error::from)
}

/// Verify path is a fifo (for tests).
pub fn is_fifo(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs_metadata(path)
        .map(|m| m.file_type().is_fifo())
        .unwrap_or(false)
}

#[cfg(unix)]
fn fs_metadata(p: &Path) -> io::Result<std::fs::Metadata> {
    std::fs::metadata(p)
}
