//! What a file on disk looked like, to notice when another program has changed it.

use std::path::Path;
use std::time::UNIX_EPOCH;

/// Modification time (nanoseconds since 1970) and size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stamp {
    modified: u128,
    len: u64,
}

impl Stamp {
    pub fn of(path: &Path) -> Option<Stamp> {
        let m = std::fs::metadata(path).ok()?;
        let modified = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
        Some(Stamp { modified, len: m.len() })
    }

    pub fn to_text(self) -> String {
        format!("{} {}", self.modified, self.len)
    }

    pub fn from_text(s: &str) -> Option<Stamp> {
        let (a, b) = s.split_once(' ')?;
        Some(Stamp { modified: a.parse().ok()?, len: b.trim().parse().ok()? })
    }
}
