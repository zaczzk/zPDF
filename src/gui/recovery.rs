//! Crash and shutdown safety: while a document has unsaved changes, a copy is kept in
//! `%LOCALAPPDATA%\zPDF\Recovery` and offered at the next start if zPDF never got to save it.
//!
//! Each session owns three files named after a unique id:
//!   `<id>.lock`  held open for the life of the process and deleted by Windows when it ends
//!   `<id>.pdf`   the document as it was a moment ago (still encrypted if the original is)
//!   `<id>.txt`   where the original lives and what it looked like when it was opened
//! A `.pdf` whose `.lock` is gone (or no longer held, after a power cut) was left by a crash.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::disk::Stamp;

const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
/// Shortest time between two copies; large documents wait longer (see `due`).
const MIN_INTERVAL: Duration = Duration::from_secs(20);

/// Unsaved work older than this is copied even if the user never pauses.
const MAX_WAIT: Duration = Duration::from_secs(120);

/// `%LOCALAPPDATA%\zPDF`, for recovery copies and the crash log.
pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(|v| PathBuf::from(v).join("zPDF"))
}

fn default_dir() -> Option<PathBuf> {
    data_dir().map(|d| d.join("Recovery"))
}

/// What the sidecar file remembers about the original document.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Origin {
    pub path: Option<PathBuf>,
    pub stamp: Option<Stamp>,
}

impl Origin {
    fn to_text(&self) -> String {
        let stamp = self.stamp.map(|s| s.to_text()).unwrap_or_default();
        // The path goes last and as hex UTF-16, so any name Windows allows survives.
        let path = self.path.as_deref().map(path_to_hex).unwrap_or_default();
        format!("zpdf-recovery 1\n{stamp}\n{path}\n")
    }

    fn from_text(text: &str) -> Self {
        let mut lines = text.lines().skip(1);
        let stamp = lines.next().and_then(Stamp::from_text);
        let path = lines.next().and_then(hex_to_path);
        Origin { path, stamp }
    }
}

fn path_to_hex(p: &Path) -> String {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().map(|u| format!("{u:04x}")).collect()
}

fn hex_to_path(s: &str) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    if s.is_empty() || s.len() % 4 != 0 || !s.is_ascii() {
        return None;
    }
    let units: Option<Vec<u16>> = (0..s.len() / 4).map(|i| u16::from_str_radix(&s[i * 4..i * 4 + 4], 16).ok()).collect();
    Some(PathBuf::from(std::ffi::OsString::from_wide(&units?)))
}

/// Unsaved work left behind by a session that ended without saving.
#[derive(Clone)]
pub struct Orphan {
    pub id: String,
    pub origin: Origin,
}

impl Orphan {
    pub fn name(&self) -> String {
        self.origin.path.as_ref().and_then(|p| p.file_name()).map_or_else(|| "Untitled.pdf".into(), |n| n.to_string_lossy().into_owned())
    }
}

/// This process's recovery slot. Without a usable folder everything here quietly does nothing:
/// recovery must never be the reason a document can't be edited.
pub struct Recovery {
    dir: Option<PathBuf>,
    id: String,
    lock: Option<File>,
    /// A copy may be on disk.
    has_copy: bool,
    writer: Option<JoinHandle<io::Result<()>>>,
    /// State of the document in the newest copy, as given to `store`.
    stored: Option<(u64, u64)>,
    last: Instant,
    cost: Duration,
}

impl Recovery {
    pub fn new() -> Self {
        Self::in_dir(default_dir())
    }

    fn in_dir(dir: Option<PathBuf>) -> Self {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Recovery { dir, id: format!("{t:x}-{}-{n}", std::process::id()), lock: None, has_copy: false, writer: None, stored: None, last: Instant::now(), cost: Duration::ZERO }
    }

    fn file(&self, ext: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(format!("{}.{ext}", self.id)))
    }

    /// Creates the folder and takes this session's lock, once.
    fn ensure_lock(&mut self) -> io::Result<()> {
        if self.lock.is_some() {
            return Ok(());
        }
        let dir = self.dir.as_ref().ok_or(io::ErrorKind::NotFound)?;
        fs::create_dir_all(dir)?;
        let path = self.file("lock").ok_or(io::ErrorKind::NotFound)?;
        self.lock = Some(OpenOptions::new().write(true).create(true).truncate(true).share_mode(0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(path)?);
        Ok(())
    }

    /// Whether a copy of document state `state` should be made now. Copies cost time on the UI
    /// thread, so they are spaced to take at most about 2% of it.
    pub fn due(&self, state: (u64, u64)) -> bool {
        self.dir.is_some() && self.stored != Some(state) && self.last.elapsed() >= MIN_INTERVAL.max(self.cost * 50) && self.writer.as_ref().map_or(true, |w| w.is_finished())
    }

    /// Writes `bytes` in the background. `cost` is how long producing them took.
    pub fn store(&mut self, state: (u64, u64), bytes: Vec<u8>, origin: &Origin, cost: Duration) {
        self.last = Instant::now();
        self.cost = cost;
        self.finish_write();
        if self.ensure_lock().is_err() {
            return;
        }
        let (Some(pdf), Some(txt)) = (self.file("pdf"), self.file("txt")) else { return };
        let origin = origin.to_text();
        self.has_copy = true;
        self.stored = Some(state);
        self.writer = std::thread::Builder::new().spawn(move || write_pair(&pdf, &txt, &bytes, &origin)).ok();
        if self.writer.is_none() {
            self.stored = None;
        }
    }

    /// Writes a copy and waits until it is on disk (Windows is shutting down).
    pub fn store_now(&mut self, state: (u64, u64), bytes: &[u8], origin: &Origin) -> io::Result<()> {
        self.finish_write();
        self.ensure_lock()?;
        let (Some(pdf), Some(txt)) = (self.file("pdf"), self.file("txt")) else { return Err(io::ErrorKind::NotFound.into()) };
        self.has_copy = true;
        write_pair(&pdf, &txt, bytes, &origin.to_text())?;
        self.stored = Some(state);
        Ok(())
    }

    /// True when the newest copy on disk is exactly `state`.
    pub fn holds(&mut self, state: (u64, u64)) -> bool {
        self.finish_write();
        self.stored == Some(state)
    }

    fn finish_write(&mut self) {
        if let Some(w) = self.writer.take() {
            if !matches!(w.join(), Ok(Ok(()))) {
                self.stored = None;
            }
        }
    }

    /// The document was saved, discarded or closed: its copy is no longer needed.
    pub fn clear(&mut self) {
        self.finish_write();
        if self.lock.is_some() {
            for ext in ["pdf", "txt"] {
                if let Some(f) = self.file(ext) {
                    let _ = fs::remove_file(f);
                }
            }
        }
        self.stored = None;
        self.has_copy = false;
    }

    /// `clear`, for calling often.
    pub fn clear_if_any(&mut self) {
        if self.has_copy {
            self.clear();
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// True when the last copy is so old that the next one shouldn't wait for a quiet moment.
    pub fn overdue(&self) -> bool {
        self.last.elapsed() >= MAX_WAIT.max(self.cost * 50)
    }

    /// Claims the right to ask about unsaved work until the returned file is dropped. None while
    /// another window is asking.
    pub fn ask_first(&self) -> Option<File> {
        let path = self.dir.as_ref().filter(|d| d.is_dir())?.join("asking.lock");
        OpenOptions::new().write(true).create(true).truncate(true).share_mode(0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(path).ok()
    }

    /// Unsaved work from sessions that are no longer running, newest first.
    pub fn orphans(&self) -> Vec<Orphan> {
        let Some(entries) = self.dir.as_ref().and_then(|d| fs::read_dir(d).ok()) else { return Vec::new() };
        let mut found: Vec<(SystemTime, Orphan)> = entries
            .flatten()
            .filter_map(|e| {
                let path = e.path();
                let id = path.file_stem()?.to_str()?.to_string();
                let ext = path.extension()?;
                if (ext != "pdf" && ext != "tmp") || id == self.id || in_use(&path.with_extension("lock")) {
                    return None;
                }
                if ext == "tmp" {
                    let _ = fs::remove_file(&path); // half-written when the session ended
                    return None;
                }
                let origin = Origin::from_text(&fs::read_to_string(path.with_extension("txt")).unwrap_or_default());
                Some((e.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH), Orphan { id, origin }))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0));
        found.into_iter().map(|(_, o)| o).collect()
    }

    /// Makes an orphan this session's own copy and returns its file. Renaming is atomic, so when
    /// two windows try to restore the same document only one succeeds.
    pub fn adopt(&mut self, id: &str) -> io::Result<PathBuf> {
        self.clear();
        self.ensure_lock()?;
        let dir = self.dir.clone().ok_or(io::ErrorKind::NotFound)?;
        let (Some(pdf), Some(txt)) = (self.file("pdf"), self.file("txt")) else { return Err(io::ErrorKind::NotFound.into()) };
        fs::rename(dir.join(format!("{id}.pdf")), &pdf)?;
        self.has_copy = true;
        let _ = fs::rename(dir.join(format!("{id}.txt")), txt);
        let _ = fs::remove_file(dir.join(format!("{id}.lock"))); // only there after a power cut
        Ok(pdf)
    }

    /// Hands an adopted copy back so that it is offered again next time.
    pub fn abandon(&mut self) {
        self.finish_write();
        let next = Self::in_dir(self.dir.take());
        *self = next; // dropping the old lock releases the copy
    }

    pub fn origin_of(&self, id: &str) -> Origin {
        let text = self.dir.as_ref().and_then(|d| fs::read_to_string(d.join(format!("{id}.txt"))).ok());
        Origin::from_text(&text.unwrap_or_default())
    }

    /// The user doesn't want this one.
    pub fn discard(&self, id: &str) {
        if let Some(d) = &self.dir {
            for ext in ["pdf", "txt", "lock"] {
                let _ = fs::remove_file(d.join(format!("{id}.{ext}")));
            }
        }
    }
}

/// Ids are used in file names; one given on the command line must look like ours.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() < 80 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

fn in_use(lock: &Path) -> bool {
    match OpenOptions::new().read(true).share_mode(0).open(lock) {
        Ok(_) => false,
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// The sidecar first, then the PDF under a temporary name: a copy is always complete.
fn write_pair(pdf: &Path, txt: &Path, bytes: &[u8], origin: &str) -> io::Result<()> {
    fs::write(txt, origin)?;
    let tmp = pdf.with_extension("tmp");
    let result = (|| {
        let mut f = File::create(&tmp)?;
        io::Write::write_all(&mut f, bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, pdf)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let d = std::env::temp_dir().join(format!("zpdf-recovery-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            TempDir(d)
        }
        fn session(&self) -> Recovery {
            Recovery::in_dir(Some(self.0.clone()))
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn origin() -> Origin {
        Origin { path: Some(PathBuf::from("C:\\Users\\Zoë\\naïve — 日本.pdf")), stamp: Stamp::from_text("12 34") }
    }

    #[test]
    fn a_copy_is_offered_only_after_its_session_ends() {
        let dir = TempDir::new("offer");
        let mut a = dir.session();
        let b = dir.session();
        a.store((1, 0), b"%PDF-one".to_vec(), &origin(), Duration::ZERO);
        assert!(a.holds((1, 0)));
        assert!(b.orphans().is_empty(), "a running session's copy was offered");
        drop(a);
        let left = b.orphans();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].origin, origin());
    }

    #[test]
    fn only_one_window_asks() {
        let dir = TempDir::new("ask");
        let (mut a, b) = (dir.session(), dir.session());
        assert!(a.ask_first().is_none(), "nothing to ask about without a folder");
        a.store_now((1, 0), b"%PDF", &origin()).unwrap();
        let asking = a.ask_first();
        assert!(asking.is_some() && b.ask_first().is_none());
        drop(asking);
        assert!(b.ask_first().is_some());
        assert!(b.orphans().is_empty());
    }

    #[test]
    fn saving_removes_the_copy() {
        let dir = TempDir::new("clear");
        let mut a = dir.session();
        a.store((1, 0), b"%PDF".to_vec(), &origin(), Duration::ZERO);
        a.clear();
        drop(a);
        assert!(dir.session().orphans().is_empty());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0, "files were left behind");
    }

    #[test]
    fn only_one_window_can_restore_a_copy_and_it_stays_protected() {
        let dir = TempDir::new("adopt");
        let mut dead = dir.session();
        dead.store_now((1, 0), b"%PDF-work", &origin()).unwrap();
        drop(dead);
        let (mut a, mut b) = (dir.session(), dir.session());
        let id = a.orphans()[0].id.clone();
        assert!(valid_id(&id));
        assert_eq!(fs::read(a.adopt(&id).unwrap()).unwrap(), b"%PDF-work");
        assert!(b.adopt(&id).is_err());
        // The restoring window crashes too: the work is offered again.
        drop(a);
        assert_eq!(dir.session().orphans()[0].origin, origin());
    }

    #[test]
    fn ids_from_the_command_line_cannot_leave_the_folder() {
        for bad in ["", "..", "..\\x", "a/b", "C:x", "a.b"] {
            assert!(!valid_id(bad), "{bad:?}");
        }
    }
}
