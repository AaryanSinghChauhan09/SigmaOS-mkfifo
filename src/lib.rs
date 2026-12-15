// SPDX-License-Identifier: GPL-3.0-or-later
//! Faithful port of the GNU coreutils mkfifo(1) support core:
//! quotearg locale/shell quoting for diagnostics, lib/modechange.c
//! (mode_compile/mode_adjust — octal + [ugoa][+-=][rwxXstugo]
//! symbolic modes), and the mkfifo.c engine: MODE_RW_UGO base,
//! umask-read via umask(0)/umask(old), post-create lchmod with
//! fchmodat(AT_SYMLINK_NOFOLLOW) → plain-chmod fallback (EOPNOTSUPP/
//! ENOSYS/ENOSYS-class errno), quoteaf "cannot create fifo" /
//! "cannot set permissions of" diagnostics.
#![allow(missing_docs)]

use std::sync::OnceLock;

// ------------------------------------------------------------------
// Locale detection (gnulib gettext_quote / MB_CUR_MAX)
// ------------------------------------------------------------------

/// Whether the locale codeset is UTF-8 (single-byte locales get ''
/// quotes and per-byte isprint checks, like MB_CUR_MAX == 1).
pub fn is_utf8_locale() -> bool {
    static UTF8: OnceLock<bool> = OnceLock::new();
    *UTF8.get_or_init(|| {
        // SAFETY: one-time locale probe at first use.
        unsafe {
            libc::setlocale(libc::LC_ALL, c"".as_ptr());
            let cs = libc::nl_langinfo(libc::CODESET);
            if cs.is_null() {
                return false;
            }
            let v = std::ffi::CStr::from_ptr(cs).to_string_lossy();
            let u = v.to_ascii_uppercase();
            u.contains("UTF-8") || u.contains("UTF8")
        }
    })
}

fn unibyte_locale() -> bool {
    !is_utf8_locale()
}

// ------------------------------------------------------------------
// quotearg: faithful port of quotearg_buffer_restyled for the styles
// pathchk needs (shell_escape+colon, shell_escape_always, locale).
// ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum QStyle {
    /// Resolved shell_always_quoting_style (all shell styles resolve
    /// to this inside quotearg_buffer_restyled).
    ShellAlways,
    /// c_quoting_style (single-quote restyle).
    CQuote,
    /// locale_quoting_style.
    Locale,
}

struct QState {
    out: Vec<u8>,
    elide: bool,
    style: QStyle,
    escaping: bool,
    pending_shell_escape_end: bool,
    encountered_single_quote: bool,
    all_compat: bool,
    unibyte: bool,
    qtt_colon: bool,
}

impl QState {
    #[inline]
    fn store(&mut self, c: u8) {
        self.out.push(c);
    }

    /// START_ESC — Err means C `goto force_outer_quoting_style`.
    fn start_esc(&mut self) -> Result<(), ()> {
        if self.elide {
            return Err(());
        }
        self.escaping = true;
        if self.style == QStyle::ShellAlways && !self.pending_shell_escape_end {
            self.store(b'\'');
            self.store(b'$');
            self.store(b'\'');
            self.pending_shell_escape_end = true;
        }
        self.store(b'\\');
        Ok(())
    }

    /// END_ESC — runs before every store_c.
    fn end_esc(&mut self) {
        if self.pending_shell_escape_end && !self.escaping {
            self.store(b'\'');
            self.store(b'\'');
            self.pending_shell_escape_end = false;
        }
    }
}

/// UTF-8 quote marks for locale_quoting_style (gettext_quote fallback).
fn locale_quotes() -> (&'static [u8], &'static [u8]) {
    if is_utf8_locale() {
        ("\u{2018}".as_bytes(), "\u{2019}".as_bytes())
    } else {
        (b"'", b"'")
    }
}

/// scan one char / multibyte sequence: (length, printable)
fn scan_mb(arg: &[u8], i: usize, unibyte: bool) -> (usize, bool) {
    if unibyte {
        let c = arg[i];
        return (1, (0x20..=0x7e).contains(&c));
    }
    let rest = &arg[i..];
    match std::str::from_utf8(rest) {
        Ok(s) => {
            let ch = s.chars().next().unwrap();
            (ch.len_utf8(), is_c32print(ch))
        }
        Err(e) => {
            let v = e.valid_up_to();
            if v > 0 {
                let ch = std::str::from_utf8(&rest[..v])
                    .unwrap()
                    .chars()
                    .next()
                    .unwrap();
                (ch.len_utf8(), is_c32print(ch))
            } else {
                (1, false)
            }
        }
    }
}

extern "C" {
    /// POSIX iswprint(3); wint_t is u32 on Linux.
    fn iswprint(wc: u32) -> i32;
}

/// gnulib c32isprint on glibc/Linux resolves to the system iswprint(3)
/// under the (already set) locale.
fn is_c32print(ch: char) -> bool {
    // SAFETY: iswprint is always safe to call; the locale was set by
    // is_utf8_locale() before any multibyte scan.
    unsafe { iswprint(ch as u32) != 0 }
}

/// Result of one quotearg_buffer_restyled pass: output bytes plus the
/// state variables that persist across C's `goto process_input`
/// re-run (pending_shell_escape_end, encountered_single_quote,
/// all_c_and_shell_quote_compat are declared before the label in
/// coreutils 9.4's quotearg.c and therefore carry over).
#[derive(Default)]
pub struct QResult {
    out: Vec<u8>,
    pending_end: bool,
    all_compat: bool,
    encountered_sq: bool,
}

/// One pass of quotearg_buffer_restyled.
/// `pending0` seeds pending_shell_escape_end (nonzero only on the
/// C-faithful re-run after the single-quote scan pass).
/// Err(()) == C `goto force_outer_quoting_style`.
fn quotearg_pass(
    arg: &[u8],
    elide: bool,
    style: QStyle,
    qtt_colon: bool,
    pending0: bool,
) -> Result<QResult, ()> {
    let n = arg.len();
    let (left_quote, right_quote) = if style == QStyle::Locale {
        locale_quotes()
    } else {
        (&b"'"[..], &b"'"[..])
    };
    // quote_string: c/shell styles use "'" (shell) or "\"" (c);
    // locale uses right_quote.
    let quote_string: &[u8] = match style {
        QStyle::CQuote => b"\"",
        QStyle::Locale => right_quote,
        _ => b"'",
    };
    // is_shell: C `quoting_style == shell_always_quoting_style` after
    // style resolution — true for both ShellAlways and CQuote? No:
    // CQuote is the literal c_quoting_style, not shell_always.
    let is_shell = style == QStyle::ShellAlways;

    let mut q = QState {
        out: Vec::new(),
        elide,
        style,
        escaping: false,
        pending_shell_escape_end: pending0,
        encountered_single_quote: false,
        all_compat: true,
        unibyte: unibyte_locale(),
        qtt_colon,
    };

    // ---- style-resolution switch ----
    match style {
        QStyle::CQuote => {
            if !elide {
                q.store(b'"');
            }
        }
        QStyle::Locale => {
            if !elide {
                for &b in left_quote {
                    q.store(b);
                }
            }
        }
        QStyle::ShellAlways => {
            if !elide {
                q.store(b'\'');
            }
        }
    }

    let mut i = 0usize;
    while i < n {
        q.escaping = false;
        let mut is_right_quote = false;
        // backslash_escapes && style != shell_always && quote_string_len
        // && memeq(arg+i, quote_string)
        if style != QStyle::ShellAlways
            && !quote_string.is_empty()
            && arg[i..].starts_with(quote_string)
        {
            if elide {
                return Err(());
            }
            is_right_quote = true;
        }

        let c = arg[i];
        let mut compat = false;
        let mut esc: Option<u8> = None;
        let mut mb: Option<(usize, bool)> = None;
        let mut pre: Option<&'static [u8]> = None;

        match c {
            0 => {
                q.start_esc()?;
                if style != QStyle::ShellAlways && i + 1 < n && arg[i + 1].is_ascii_digit() {
                    q.store(b'0');
                    q.store(b'0');
                }
                // c = '0' → store_c stores '0' after the escape prefix
                q.end_esc();
                q.store(b'0');
                if !compat {
                    q.all_compat = false;
                }
                i += 1;
                continue;
            }
            b'?' => {
                // trigraph split only for c_quoting_style with
                // QA_SPLIT_TRIGRAPHS — never set for our callers.
                if is_shell && elide {
                    return Err(());
                }
            }
            0x07 => esc = Some(b'a'),
            0x08 => esc = Some(b'b'),
            0x0c => esc = Some(b'f'),
            b'\n' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b'n');
            }
            b'\r' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b'r');
            }
            b'\t' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b't');
            }
            0x0b => esc = Some(b'v'),
            b'\\' => {
                if is_shell {
                    if elide {
                        return Err(());
                    }
                    // goto store_c: raw backslash
                } else {
                    esc = Some(b'\\');
                }
            }
            b'{' | b'}' => {
                if n == 1 {
                    // isolated → falls into #/~ group → i==0 →
                    // space/special group
                    compat = true;
                    if is_shell && elide {
                        return Err(());
                    }
                }
            }
            b'#' | b'~' => {
                if i == 0 {
                    compat = true;
                    if is_shell && elide {
                        return Err(());
                    }
                }
            }
            b' ' => {
                compat = true;
                if is_shell && elide {
                    return Err(());
                }
            }
            b'!' | b'"' | b'$' | b'&' | b'(' | b')' | b'*' | b';' | b'<' | b'=' | b'>' | b'['
            | b'^' | b'`' | b'|' => {
                if is_shell && elide {
                    return Err(());
                }
            }
            b'\'' => {
                q.encountered_single_quote = true;
                compat = true;
                if is_shell {
                    if elide {
                        return Err(());
                    }
                    pre = Some(b"'\\'");
                    q.pending_shell_escape_end = false;
                }
            }
            b'%'
            | b'+'
            | b','
            | b'-'
            | b'.'
            | b'/'
            | b'0'..=b'9'
            | b'A'..=b'Z'
            | b']'
            | b'_'
            | b'a'..=b'z'
            | b':' => {
                compat = true;
            }
            _ => {
                mb = Some(scan_mb(arg, i, q.unibyte));
            }
        }

        if let Some((m, printable)) = mb {
            compat = printable;
            if 1 < m || (!printable) {
                // multibyte sequence or unprintable unibyte char
                let ilim = i + m;
                let mut j = i;
                let mut cc = arg[j];
                loop {
                    if !printable {
                        q.start_esc()?;
                        q.store(b'0' + (cc >> 6));
                        q.store(b'0' + ((cc >> 3) & 7));
                        cc = b'0' + (cc & 7);
                    } else if is_right_quote {
                        q.store(b'\\');
                        is_right_quote = false;
                    }
                    if ilim <= j + 1 {
                        break;
                    }
                    q.end_esc();
                    q.store(cc);
                    j += 1;
                    cc = arg[j];
                }
                q.end_esc();
                q.store(cc);
                if !compat {
                    q.all_compat = false;
                }
                i = j + 1;
                continue;
            }
        }

        // quote_these_too escape: consulted when
        // ((backslash_escapes && style != shell_always) || elide)
        // && quote_these_too && bit(c).  backslash_escapes and
        // quote_string_len are always true for our styles; only ':'
        // is ever flagged.
        if !is_right_quote && (!is_shell || elide) && q.qtt_colon && c == b':' {
            q.start_esc()?;
            q.end_esc();
            q.store(b':');
            if !compat {
                q.all_compat = false;
            }
            i += 1;
            continue;
        }

        if let Some(p) = pre {
            for &b in p {
                q.store(b);
            }
        }
        if esc.is_some() {
            q.start_esc()?;
        }
        q.end_esc();
        q.store(esc.unwrap_or(c));
        if !compat {
            q.all_compat = false;
        }
        i += 1;
    }

    if q.out.is_empty() && is_shell && elide {
        return Err(());
    }

    // closing quote_string
    if !elide {
        for &b in quote_string {
            q.store(b);
        }
    }
    Ok(QResult {
        out: q.out,
        pending_end: q.pending_shell_escape_end,
        all_compat: q.all_compat,
        encountered_sq: q.encountered_single_quote,
    })
}

/// Non-elide shell_always pass with the C-faithful single-quote
/// handling: a scan pass detects whether every character is compatible
/// with both C and shell quoting; if so the result is restyled to
/// c_quoting_style, otherwise the pass re-runs with
/// pending_shell_escape_end carried over from the scan.
fn quotearg_shell_full(arg: &[u8], qtt_colon: bool) -> Vec<u8> {
    let r = quotearg_pass(arg, false, QStyle::ShellAlways, qtt_colon, false).unwrap_or_default();
    if !r.encountered_sq {
        return r.out;
    }
    if r.all_compat {
        return quotearg_pass(arg, false, QStyle::CQuote, qtt_colon, false)
            .map(|x| x.out)
            .unwrap_or_default();
    }
    quotearg_pass(arg, false, QStyle::ShellAlways, qtt_colon, r.pending_end)
        .map(|x| x.out)
        .unwrap_or_default()
}

/// quotef(): shell-escape quoting with ':' in quote_these_too.
/// Used for file-name diagnostics (coreutils quotef).
pub fn quotef(name: &[u8]) -> Vec<u8> {
    match quotearg_pass(name, true, QStyle::ShellAlways, true, false) {
        Ok(v) => v.out,
        Err(()) => quotearg_shell_full(name, false),
    }
}

/// quoteaf(): shell_escape_always_quoting_style — always '…' quoted,
/// restyled to "…" when a single quote is the only problem.
pub fn quoteaf(name: &[u8]) -> Vec<u8> {
    quotearg_shell_full(name, false)
}

/// quote(): locale_quoting_style — always quoted, C-style escapes.
pub fn quote_locale(name: &[u8]) -> Vec<u8> {
    quotearg_pass(name, false, QStyle::Locale, false, false)
        .map(|x| x.out)
        .unwrap_or_default()
}
/// Mirrors gnulib `emit_ancillary_info`: returns true when the
/// effective LC_MESSAGES locale name starts with "en_" (English
/// locales suppress the --help translation-bugs line). Applies
/// `setlocale(LC_ALL, "")` first, like `initialize_main`.
pub fn lc_messages_is_en() -> bool {
    // SAFETY: setlocale with valid category and ""/NULL pointers is
    // always safe; the returned pointer is a static C string.
    unsafe {
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
        let p = libc::setlocale(libc::LC_MESSAGES, std::ptr::null());
        if p.is_null() {
            return false;
        }
        std::ffi::CStr::from_ptr(p).to_bytes().starts_with(b"en_")
    }
}

use std::ffi::CStr;

#[allow(dead_code)]
fn errno() -> i32 {
    // SAFETY: __errno_location is always available on Linux/glibc.
    unsafe { *libc::__errno_location() }
}

/// strerror(3) text for `errno`, matching error(3) output.
pub fn errno_str(e: i32) -> Vec<u8> {
    // SAFETY: strerror returns a pointer to a static C string.
    unsafe {
        let p = libc::strerror(e);
        if p.is_null() {
            Vec::new()
        } else {
            CStr::from_ptr(p).to_bytes().to_vec()
        }
    }
}

#[allow(dead_code)]
fn c_str(bytes: &[u8]) -> std::ffi::CString {
    std::ffi::CString::new(bytes).expect("argv strings cannot contain NUL")
}

/// Copy a possibly-null C string into owned bytes.
#[allow(dead_code)]
unsafe fn cstr_bytes(p: *const libc::c_char) -> Option<Vec<u8>> {
    if p.is_null() {
        None
    } else {
        Some(CStr::from_ptr(p).to_bytes().to_vec())
    }
}

// ==================================================================
// modechange.c — symbolic/octal mode parser (shared with chmod)
// ==================================================================

pub const S_ISUID: u32 = 0o4000;
pub const S_ISGID: u32 = 0o2000;
pub const S_ISVTX: u32 = 0o1000;
pub const S_IRWXU: u32 = 0o700;
pub const S_IRWXG: u32 = 0o070;
pub const S_IRWXO: u32 = 0o007;
pub const S_IRWXUGO: u32 = 0o777;
pub const CHMOD_MODE_BITS: u32 = S_ISUID | S_ISGID | S_ISVTX | S_IRWXUGO;
const ALLM: u32 = 0o7777;

const MODE_ORDINARY_CHANGE: u8 = 0;
const MODE_X_IF_ANY_X: u8 = 1;
const MODE_COPY_EXISTING: u8 = 2;
const MODE_DONE: u8 = 3;

/// One mode-change directive (struct mode_change).
#[derive(Clone, Copy)]
pub struct ModeChange {
    op: u8,
    flag: u8,
    affected: u32,
    value: u32,
    mentioned: u32,
}

/// Parse a MODE string like mode_compile(3): octal absolute mode or
/// `[ugoa...][[+-=][rwxXstugo...]...][,...]`. Returns None on invalid.
pub fn mode_compile(mode_string: &[u8]) -> Option<Vec<ModeChange>> {
    if mode_string
        .first()
        .is_some_and(|c| (b'0'..b'8').contains(c))
    {
        let mut octal_mode: u32 = 0;
        let mut i = 0;
        loop {
            octal_mode = 8 * octal_mode + (mode_string[i] - b'0') as u32;
            i += 1;
            if octal_mode > ALLM {
                return None;
            }
            if i >= mode_string.len() || !(b'0'..b'8').contains(&mode_string[i]) {
                break;
            }
        }
        if i < mode_string.len() {
            return None;
        }
        // On Linux the S_* constants equal the traditional octal bits.
        let mode = octal_mode;
        let mentioned = if i < 5 {
            (mode & (S_ISUID | S_ISGID)) | S_ISVTX | S_IRWXUGO
        } else {
            CHMOD_MODE_BITS
        };
        return Some(vec![
            ModeChange {
                op: b'=',
                flag: MODE_ORDINARY_CHANGE,
                affected: CHMOD_MODE_BITS,
                value: mode,
                mentioned,
            },
            ModeChange {
                op: 0,
                flag: MODE_DONE,
                affected: 0,
                value: 0,
                mentioned: 0,
            },
        ]);
    }

    let mut mc: Vec<ModeChange> = Vec::new();
    let n = mode_string.len();
    let mut p = 0usize;
    loop {
        // Who bits.
        let mut affected: u32 = 0;
        loop {
            match mode_string.get(p).copied() {
                Some(b'u') => {
                    affected |= S_ISUID | S_IRWXU;
                    p += 1;
                }
                Some(b'g') => {
                    affected |= S_ISGID | S_IRWXG;
                    p += 1;
                }
                Some(b'o') => {
                    affected |= S_ISVTX | S_IRWXO;
                    p += 1;
                }
                Some(b'a') => {
                    affected |= CHMOD_MODE_BITS;
                    p += 1;
                }
                Some(b'=') | Some(b'+') | Some(b'-') => break,
                _ => return None,
            }
        }

        // One or more op clauses.
        loop {
            let op = mode_string[p];
            p += 1;
            let (value, mentioned, flag);
            match mode_string.get(p).copied() {
                Some(c) if (b'0'..b'8').contains(&c) => {
                    let mut octal_mode: u32 = 0;
                    while let Some(&d) = mode_string.get(p) {
                        if !(b'0'..b'8').contains(&d) {
                            break;
                        }
                        octal_mode = 8 * octal_mode + (d - b'0') as u32;
                        if octal_mode > ALLM {
                            return None;
                        }
                        p += 1;
                    }
                    if affected != 0 || (p < n && mode_string[p] != b',') {
                        return None;
                    }
                    affected = CHMOD_MODE_BITS;
                    mentioned = CHMOD_MODE_BITS;
                    value = octal_mode;
                    flag = MODE_ORDINARY_CHANGE;
                }
                Some(b'u') => {
                    value = S_IRWXU;
                    mentioned = 0;
                    flag = MODE_COPY_EXISTING;
                    p += 1;
                }
                Some(b'g') => {
                    value = S_IRWXG;
                    mentioned = 0;
                    flag = MODE_COPY_EXISTING;
                    p += 1;
                }
                Some(b'o') => {
                    value = S_IRWXO;
                    mentioned = 0;
                    flag = MODE_COPY_EXISTING;
                    p += 1;
                }
                _ => {
                    let mut v: u32 = 0;
                    let mut fl = MODE_ORDINARY_CHANGE;
                    loop {
                        match mode_string.get(p).copied() {
                            Some(b'r') => v |= 0o444,
                            Some(b'w') => v |= 0o222,
                            Some(b'x') => v |= 0o111,
                            Some(b'X') => fl = MODE_X_IF_ANY_X,
                            Some(b's') => v |= S_ISUID | S_ISGID,
                            Some(b't') => v |= S_ISVTX,
                            _ => break,
                        }
                        p += 1;
                    }
                    value = v;
                    mentioned = 0;
                    flag = fl;
                }
            }
            let mentioned_final = if mentioned != 0 {
                mentioned
            } else if affected != 0 {
                affected & value
            } else {
                value
            };
            mc.push(ModeChange {
                op,
                flag,
                affected,
                value,
                mentioned: mentioned_final,
            });
            match mode_string.get(p) {
                Some(b'=') | Some(b'+') | Some(b'-') => continue,
                _ => break,
            }
        }
        match mode_string.get(p) {
            None => {
                mc.push(ModeChange {
                    op: 0,
                    flag: MODE_DONE,
                    affected: 0,
                    value: 0,
                    mentioned: 0,
                });
                return Some(mc);
            }
            Some(b',') => p += 1,
            _ => return None,
        }
    }
}

/// mode_adjust(3): apply CHANGES to OLDMODE (a directory iff DIR) under
/// UMASK_VALUE. Returns (new_mode, mode_bits).
pub fn mode_adjust(
    oldmode: u32,
    dir: bool,
    umask_value: u32,
    changes: &[ModeChange],
) -> (u32, u32) {
    let mut newmode = oldmode & CHMOD_MODE_BITS;
    let mut mode_bits: u32 = 0;
    for change in changes {
        if change.flag == MODE_DONE {
            break;
        }
        let affected = change.affected;
        let omit_change = (if dir { S_ISUID | S_ISGID } else { 0 }) & !change.mentioned;
        let mut value = change.value;
        match change.flag {
            MODE_ORDINARY_CHANGE => {}
            MODE_COPY_EXISTING => {
                value &= newmode;
                value |= (if value & 0o444 != 0 { 0o444 } else { 0 })
                    | (if value & 0o222 != 0 { 0o222 } else { 0 })
                    | (if value & 0o111 != 0 { 0o111 } else { 0 });
            }
            MODE_X_IF_ANY_X if (newmode & 0o111) != 0 || dir => {
                value |= 0o111;
            }
            _ => {}
        }
        value &= (if affected != 0 {
            affected
        } else {
            !umask_value
        }) & !omit_change;
        match change.op {
            b'=' => {
                let preserved = (if affected != 0 { !affected } else { 0 }) | omit_change;
                mode_bits |= CHMOD_MODE_BITS & !preserved;
                newmode = (newmode & preserved) | value;
            }
            b'+' => {
                mode_bits |= value;
                newmode |= value;
            }
            b'-' => {
                mode_bits |= value;
                newmode &= !value;
            }
            _ => {}
        }
    }
    (newmode & CHMOD_MODE_BITS, mode_bits)
}

// ==================================================================
// mkfifo.c — FIFO creation with modechange-computed permissions
// ==================================================================

use rustix::fs::{chmodat, mkfifoat, AtFlags, Mode, CWD};
use rustix::process::umask;
use std::ffi::CString;
use std::ffi::OsStr;
use std::io;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;

/// MODE_RW_UGO — the mkfifo(2) default permission request.
const MODE_RW_UGO: u32 = 0o666;

/// Compute `newmode` exactly like mkfifo.c main(): start from
/// MODE_RW_UGO, apply -m through mode_compile/mode_adjust under the
/// current umask, then reject bits outside S_IRWXUGO.
/// Returns Ok((newmode, specified_mode)) or Err(()) after printing the
/// GNU diagnostic.
#[allow(clippy::result_unit_err)]
pub fn compute_newmode(specified_mode: Option<&[u8]>, prog: &[u8]) -> Result<u32, ()> {
    let mut newmode = MODE_RW_UGO;
    if let Some(spec) = specified_mode {
        let change = match mode_compile(spec) {
            Some(c) => c,
            None => {
                let mut e = prog.to_vec();
                e.extend_from_slice(b": invalid mode\n");
                let _ = io::stderr().write_all(&e);
                return Err(());
            }
        };
        // umask_value = umask(0); umask(umask_value); — read without change.
        let umask_value = umask(Mode::from_raw_mode(0)).as_raw_mode();
        umask(Mode::from_raw_mode(umask_value));
        let (m, _) = mode_adjust(newmode, false, umask_value, &change);
        newmode = m;
        if newmode & !S_IRWXUGO != 0 {
            let mut e = prog.to_vec();
            e.extend_from_slice(b": mode must specify only file permission bits\n");
            let _ = io::stderr().write_all(&e);
            return Err(());
        }
    }
    Ok(newmode)
}

/// One mkfifo(2) + optional lchmod(2) pair for a single NAME operand.
/// Prints "cannot create fifo" / "cannot set permissions of" and
/// returns false on failure, like the C loop body.
pub fn create_fifo(path: &[u8], newmode: u32, specified_mode: bool, prog: &[u8]) -> bool {
    let c = match CString::new(path) {
        Ok(c) => c,
        Err(_) => {
            // Embedded NUL cannot arrive via argv; treat as ENOENT.
            return fail_create(path, 2, prog);
        }
    };
    match mkfifoat(CWD, &c, Mode::from_raw_mode(newmode)) {
        Ok(()) => {
            if specified_mode {
                // lchmod: fchmodat(AT_SYMLINK_NOFOLLOW); the kernel
                // rejects that flag (EOPNOTSUPP/ENOSYS), so gnulib
                // lchmod falls back to plain chmod — same inode here.
                let r = chmodat(
                    CWD,
                    &c,
                    Mode::from_raw_mode(newmode),
                    AtFlags::SYMLINK_NOFOLLOW,
                )
                .or_else(|e1| {
                    let e = e1.raw_os_error();
                    if e == 95 || e == 38 || e == 92 {
                        chmodat(CWD, &c, Mode::from_raw_mode(newmode), AtFlags::empty())
                    } else {
                        Err(e1)
                    }
                });
                if let Err(e) = r {
                    let mut msg = prog.to_vec();
                    msg.extend_from_slice(b": cannot set permissions of ");
                    msg.extend_from_slice(&quoteaf(path));
                    msg.push(b':');
                    msg.push(b' ');
                    msg.extend_from_slice(&errno_str(e.raw_os_error()));
                    msg.push(b'\n');
                    let _ = io::stderr().write_all(&msg);
                    return false;
                }
            }
            true
        }
        Err(e) => fail_create(path, e.raw_os_error(), prog),
    }
}

fn fail_create(path: &[u8], err: i32, prog: &[u8]) -> bool {
    let mut msg = prog.to_vec();
    msg.extend_from_slice(b": cannot create fifo ");
    msg.extend_from_slice(&quoteaf(path));
    msg.push(b':');
    msg.push(b' ');
    msg.extend_from_slice(&errno_str(err));
    msg.push(b'\n');
    let _ = io::stderr().write_all(&msg);
    false
}

/// Byte-oriented argv helper for tests.
#[allow(dead_code)]
pub fn bytes_of(s: &OsStr) -> &[u8] {
    s.as_bytes()
}
