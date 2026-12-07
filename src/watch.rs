//! Cheap polling file-change detector (mtime + length), std only.

use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

pub struct FileWatcher {
    path: PathBuf,
    last: Option<(SystemTime, u64)>,
}

impl FileWatcher {
    /// Start watching `path`; the current state counts as "seen".
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let last = stamp(&path);
        Self { path, last }
    }

    /// True once per modification. A missing file (e.g. mid atomic-save by an
    /// editor) is not a change; the next appearance is.
    pub fn changed(&mut self) -> bool {
        match stamp(&self.path) {
            Some(now) if Some(now) != self.last => {
                self.last = Some(now);
                true
            }
            _ => false,
        }
    }
}

fn stamp(path: &PathBuf) -> Option<(SystemTime, u64)> {
    let m = fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("midi-type-watch-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn detects_change_once() {
        let p = tmp("change.json");
        fs::write(&p, "{}").unwrap();
        let mut w = FileWatcher::new(&p);
        assert!(!w.changed());
        fs::write(&p, r#"{"port":"x"}"#).unwrap(); // length differs
        assert!(w.changed());
        assert!(!w.changed());
        fs::remove_file(&p).ok();
    }

    #[test]
    fn missing_file_is_not_a_change_but_reappearing_is() {
        let p = tmp("missing.json");
        fs::write(&p, "{}").unwrap();
        let mut w = FileWatcher::new(&p);
        fs::remove_file(&p).unwrap();
        assert!(!w.changed());
        fs::write(&p, r#"{"channel":1}"#).unwrap();
        assert!(w.changed());
        fs::remove_file(&p).ok();
    }

    #[test]
    fn watching_a_nonexistent_file_never_panics() {
        let mut w = FileWatcher::new(tmp("never-created.json"));
        assert!(!w.changed());
    }
}
