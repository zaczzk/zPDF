//! If zPDF itself fails: write down why, tell the user where their work is, and stop.

use super::recovery::data_dir;
use super::win32::*;
use std::io::Write;

/// Crash log lines are kept until the file reaches this size, then it starts over.
const MAX_LOG: u64 = 256 * 1024;

pub fn install() {
    std::panic::set_hook(Box::new(|info| {
        // First, so that nothing touches the possibly half-changed state while the message below
        // keeps the window's messages running.
        let hwnd = super::detach();
        let log = write_log(&info.to_string());
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        let mut msg = String::from(
            "Sorry, zPDF ran into a problem and has to close.\n\nThe last saved version of your document is safe. If you had made changes since, zPDF offers to restore them the next time you start it (the last few seconds may be missing).",
        );
        if let Some(p) = log {
            msg.push_str(&format!("\n\nWhat went wrong is recorded in:\n{}", p.display()));
        }
        message_box(std::ptr::null_mut(), "zPDF", &msg, MB_ICONERROR);
        // The process aborts when this returns (panic = "abort").
    }));
}

/// The log holds the program error and version only, no document names or content.
fn write_log(what: &str) -> Option<std::path::PathBuf> {
    let dir = data_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("crash.log");
    let fresh = std::fs::metadata(&path).map_or(true, |m| m.len() > MAX_LOG);
    let mut f = std::fs::OpenOptions::new().create(true).write(true).append(!fresh).truncate(fresh).open(&path).ok()?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    writeln!(f, "[{secs}] zPDF {} {}: {what}", env!("CARGO_PKG_VERSION"), std::env::consts::ARCH).ok()?;
    Some(path)
}
