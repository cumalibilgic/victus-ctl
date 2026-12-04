//! Tiny append-only log at `%LOCALAPPDATA%\victus-ctl\tray.log`.
//! Records every BIOS write, errors and startup time. At 256 KB it is moved
//! to `tray.log.1` (replacing the previous one), so the entries just before
//! a problem survive the rotation.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_LEN: u64 = 256 * 1024;

pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("victus-ctl").join("tray.log"))
}

pub fn line(msg: &str) {
    // Unit tests drive the app against a mock; keep them out of the real log.
    if cfg!(test) {
        return;
    }
    let Some(p) = path() else { return };
    if let Some(dir) = p.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if fs::metadata(&p).map(|m| m.len() > MAX_LEN).unwrap_or(false) {
        let old = p.with_extension("log.1");
        let _ = fs::remove_file(&old);
        if fs::rename(&p, &old).is_err() {
            let _ = fs::remove_file(&p);
        }
    }
    let t = unsafe { GetLocalTime() };
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {msg}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        );
    }
}
