//! Editing a file of a host in the person's own editor: Shellport downloads it to a
//! temporary folder, opens it, and sends it back to the host each time it is saved.
//! Uploads go through a temporary name on the host, so a save that breaks off never leaves
//! half a file. Saving overwrites what is on the host (a change made there meanwhile is lost).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What a file looks like: when it was last written, and how big it is.
pub type Stamp = (SystemTime, u64);

/// Larger files are not edited this way (download them instead).
pub const MAX_EDIT_BYTES: u64 = 5 * 1024 * 1024;

/// Notices that a file was saved: a change counts when the file held still for one more look
/// (the editor has finished writing), so a half-written file is not sent.
pub struct Watch {
    baseline: Stamp,
    pending: Option<Stamp>,
}

impl Watch {
    pub fn new(baseline: Stamp) -> Self {
        Watch { baseline, pending: None }
    }

    /// Feeds what the file looks like now; true once a new version is complete.
    pub fn observe(&mut self, now: Stamp) -> bool {
        if now == self.baseline {
            self.pending = None;
            return false;
        }
        if self.pending == Some(now) {
            self.baseline = now;
            self.pending = None;
            return true;
        }
        self.pending = Some(now);
        false
    }
}

/// One file being edited.
pub struct EditJob {
    pub name: String,
    pub remote_dir: String,
    pub local: PathBuf,
    /// The transfer that fetches it, until it has arrived.
    pub download: Option<u64>,
    /// The transfer that sends a save back, while it runs.
    pub upload: Option<u64>,
    pub watch: Option<Watch>,
    pub last_check: f64,
    pub saves: u32,
}

pub fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// A fresh temporary folder for one edit.
pub fn edit_dir(session: u64, job: u64) -> PathBuf {
    std::env::temp_dir().join("shellport-edit").join(format!("{}-{}-{}", std::process::id(), session, job))
}

/// Whether a file of this name can be edited under the same name (the download cleans names that
/// Windows cannot hold, and the upload must use the real one).
pub fn name_is_plain(name: &str) -> bool {
    !name.is_empty() && crate::ssh::sftp::sanitize_local_name(name) == name
}

/// Opens the file in the program the system uses for it; a type nobody claimed (a `.conf` or a
/// file without an ending) goes to Notepad instead of a "which program?" question.
pub fn open_in_editor(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let ext = path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
        let has_program = !ext.is_empty()
            && std::process::Command::new("cmd")
                .args(["/C", "assoc"])
                .arg(format!(".{ext}"))
                .creation_flags(0x0800_0000)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
        let _ = if has_program {
            std::process::Command::new("cmd").args(["/C", "start", ""]).arg(path).creation_flags(0x0800_0000).spawn()
        } else {
            std::process::Command::new("notepad.exe").arg(path).spawn()
        };
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(secs: u64, size: u64) -> Stamp {
        (SystemTime::UNIX_EPOCH + Duration::from_secs(secs), size)
    }

    #[test]
    fn a_save_is_noticed_once_the_file_holds_still() {
        let mut w = Watch::new(at(100, 10));
        assert!(!w.observe(at(100, 10)), "nothing changed");
        assert!(!w.observe(at(105, 12)), "changed: wait one more look");
        assert!(w.observe(at(105, 12)), "still the same: it is complete");
        assert!(!w.observe(at(105, 12)), "the new version is the baseline now");
        // an editor that writes in two steps is not sent in the middle
        assert!(!w.observe(at(110, 5)));
        assert!(!w.observe(at(111, 14)), "it changed again before it held still");
        assert!(w.observe(at(111, 14)));
        // a change that is undone before the second look is no save
        let mut w = Watch::new(at(1, 1));
        assert!(!w.observe(at(2, 2)));
        assert!(!w.observe(at(1, 1)));
        assert!(!w.observe(at(1, 1)));
    }

    #[test]
    fn only_plain_names_are_edited_in_place() {
        for ok in ["nginx.conf", "docker-compose.yml", "a b.txt", "x", ".bashrc", ".env"] {
            assert!(name_is_plain(ok), "{ok}");
        }
        for bad in ["", "..", "..x", "end.", "a:b", "a?b", "a|b", "tab\tname", " lead"] {
            assert!(!name_is_plain(bad), "{bad:?}");
        }
    }

    #[test]
    fn each_edit_gets_its_own_folder() {
        assert_ne!(edit_dir(1, 1), edit_dir(1, 2));
        assert!(edit_dir(1, 1).starts_with(std::env::temp_dir()));
    }
}
