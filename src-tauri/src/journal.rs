//! The backtesting journal: one JSON text the page saves and loads (`journal/journal.json` in the
//! app's data folder, with the previous version kept as `journal.bak.json`). Port of the
//! `journal:load` / `journal:save` handlers of `desktop/main.mjs`.

use std::fs;
use std::path::{Path, PathBuf};

/// The most text one save may hold (50 MiB, counted in UTF-16 units like the Electron app).
pub const MAX_JOURNAL: usize = 50 * 1024 * 1024;

pub struct JournalStore {
    dir: PathBuf,
}

impl JournalStore {
    /// `root` is the app's data folder; the journal lives in its `journal/` subfolder.
    pub fn new(root: &Path) -> Self {
        Self { dir: root.join("journal") }
    }

    /// The saved journal text: `journal.json`, or the backup when that one is missing or damaged.
    pub fn load(&self) -> Option<String> {
        ["journal.json", "journal.bak.json"].iter().find_map(|f| {
            let text = fs::read_to_string(self.dir.join(f)).ok()?;
            serde_json::from_str::<serde::de::IgnoredAny>(&text).ok()?;
            Some(text)
        })
    }

    /// Saves valid JSON of a sane size. The old file becomes the backup, and the new one is written
    /// to a temporary file and renamed, so a crash never leaves a half-written journal.
    pub fn save(&self, text: &str) -> bool {
        if text.encode_utf16().count() > MAX_JOURNAL || serde_json::from_str::<serde::de::IgnoredAny>(text).is_err() {
            return false;
        }
        if fs::create_dir_all(&self.dir).is_err() {
            return false;
        }
        let file = self.dir.join("journal.json");
        if file.exists() {
            let _ = fs::copy(&file, self.dir.join("journal.bak.json")); // no copy is not a reason to lose the save
        }
        let tmp = self.dir.join("journal.json.tmp");
        fs::write(&tmp, text).is_ok() && fs::rename(&tmp, &file).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("albertoscharts-journal-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn first_save_makes_journal_second_makes_the_backup() {
        let root = temp("save");
        let j = JournalStore::new(&root);
        assert_eq!(j.load(), None);
        assert!(j.save(r#"{"v":1}"#));
        assert!(root.join("journal/journal.json").exists());
        assert!(!root.join("journal/journal.bak.json").exists());
        assert!(j.save(r#"{"v":2}"#));
        assert_eq!(fs::read_to_string(root.join("journal/journal.bak.json")).unwrap(), r#"{"v":1}"#);
        assert_eq!(j.load().as_deref(), Some(r#"{"v":2}"#));
        assert!(!root.join("journal/journal.json.tmp").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn bad_saves_are_refused_and_change_nothing() {
        let root = temp("bad");
        let j = JournalStore::new(&root);
        assert!(j.save(r#"{"v":1}"#));
        assert!(!j.save("{not json"));
        assert!(!j.save(""));
        assert!(!j.save(&format!("\"{}\"", "a".repeat(MAX_JOURNAL))));
        assert_eq!(j.load().as_deref(), Some(r#"{"v":1}"#));
        assert!(!root.join("journal/journal.bak.json").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_damaged_journal_falls_back_to_the_backup() {
        let root = temp("recover");
        let j = JournalStore::new(&root);
        j.save(r#"{"v":1}"#);
        j.save(r#"{"v":2}"#);
        fs::write(root.join("journal/journal.json"), "{ half written").unwrap();
        assert_eq!(j.load().as_deref(), Some(r#"{"v":1}"#));
        fs::write(root.join("journal/journal.bak.json"), "also broken").unwrap();
        assert_eq!(j.load(), None);
        let _ = fs::remove_dir_all(root);
    }
}
