//! Files from this computer into a terminal: dropped onto it or picked from
//! its menu. An SSH session uploads them to the host over a connection of
//! their own (SFTP), into the folder the shell is in when it says so; other
//! terminals get the files' paths typed in.

use super::*;
use crate::i18n::tr;
use crate::ssh::sftp::{self, SftpCmd, SftpEvent};
use tokio::sync::mpsc::UnboundedSender;

/// Upload connections count from here, apart from the SFTP page's.
const FIRST_SESSION: u64 = 1 << 40;

/// Files on their way to a host.
pub struct Upload {
    pub session: u64,
    /// The terminal the files were dropped on (it shows the progress).
    pub tab: u64,
    pub tx: UnboundedSender<SftpCmd>,
    pub files: Vec<PathBuf>,
    /// Where they go; `~` is resolved once the connection names the home.
    pub dir: String,
    /// Files finished (done or failed).
    pub done: usize,
    pub errors: Vec<String>,
}

/// The folder typed in the upload dialog, with `~` (and a relative path)
/// taken from the home folder.
pub fn resolve_dir(dir: &str, home: &str) -> String {
    let d = dir.trim();
    if d.is_empty() || d == "~" {
        home.to_string()
    } else if let Some(rest) = d.strip_prefix("~/") {
        sftp::join_remote(home, rest)
    } else if d.starts_with('/') {
        d.to_string()
    } else {
        sftp::join_remote(home, d)
    }
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
}

impl ShellportApp {
    /// Files dropped onto a terminal (or picked from its menu): an SSH
    /// session asks where on the host they go, others get the paths typed.
    pub(super) fn files_for_tab(&mut self, tab_id: u64, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        let screen_dir = {
            let state = tab.handle.state.locked();
            terminal_view::shell_dir(state.parser.screen())
        };
        if tab.view.can_upload {
            self.dialog = Some(Dialog::Upload { tab: tab_id, files, dir: screen_dir.unwrap_or_else(|| "~".into()) });
            return;
        }
        let text = terminal_view::quote_paths(&files, tab.view.windows_shell);
        let bracketed = tab.handle.state.locked().parser.screen().bracketed_paste();
        if tab.handle.status() == TermStatus::Connected {
            tab.handle.send(terminal_view::paste_bytes(&text, bracketed));
        }
        tab.view.want_focus = true;
    }

    /// The name the upload dialog gives the host (the tab's title when the
    /// vault does not know it).
    pub(super) fn upload_host_label(&self, tab_id: u64) -> String {
        let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) else { return String::new() };
        let name = match &tab.source {
            TabSource::Host { host_id, .. } => self.vault.host(host_id).map(|h| h.display_label().to_string()),
            TabSource::Quick(t) => Some(t.address.clone()),
            _ => None,
        };
        name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| tab.title.clone())
    }

    pub(super) fn upload_files(&mut self, tab_id: u64, files: Vec<PathBuf>, dir: String) {
        let plan = match self.tabs.iter().find(|t| t.id == tab_id).map(|t| &t.source) {
            Some(TabSource::Host { host_id, .. }) => self.plan_for_host(host_id),
            Some(TabSource::Quick(t)) => Some(self.base_plan(t.clone(), None)),
            _ => None,
        };
        let Some(plan) = plan else {
            self.toast_err(tr("Files can only be uploaded to an SSH host."));
            return;
        };
        let session = FIRST_SESSION + self.uploads_started;
        self.uploads_started += 1;
        let tx = sftp::start(self.rt.handle(), session, plan, self.bridge.clone());
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
            t.view.upload_status = Some(tr("Upload: connecting…").into());
        }
        self.uploads.push(Upload { session, tab: tab_id, tx, files, dir, done: 0, errors: Vec::new() });
    }

    pub(super) fn is_upload(&self, e: &SftpEvent) -> bool {
        let session = e.session();
        self.uploads.iter().any(|u| u.session == session)
    }

    pub(super) fn upload_event(&mut self, e: SftpEvent) {
        let session = e.session();
        let Some(at) = self.uploads.iter().position(|u| u.session == session) else { return };
        let mut status: Option<String> = None;
        // Some(reason the connection closed) once it is over
        let mut over: Option<Option<String>> = None;
        match e {
            SftpEvent::Status { message, .. } => status = Some(crate::trf!("Upload: {va}", va = message)),
            SftpEvent::Connected { home, .. } => {
                let u = &mut self.uploads[at];
                u.dir = resolve_dir(&u.dir, &home);
                for (i, f) in u.files.iter().enumerate() {
                    let _ = u.tx.send(SftpCmd::Upload { id: i as u64, local: f.clone(), remote_dir: u.dir.clone(), cancel: Default::default() });
                }
                status = Some(tr("Upload: starting…").into());
            }
            SftpEvent::Progress { done, total, name, .. } => {
                let u = &self.uploads[at];
                let pct = (done.min(total) * 100).checked_div(total).unwrap_or(0);
                status = Some(if u.files.len() > 1 {
                    crate::trf!("Uploading {name} · {pct}% ({va} of {vb})", name = name, pct = pct, va = u.done + 1, vb = u.files.len())
                } else {
                    crate::trf!("Uploading {name} · {pct}%", name = name, pct = pct)
                });
            }
            SftpEvent::TransferDone { error, .. } => {
                let u = &mut self.uploads[at];
                u.done += 1;
                if let Some(e) = error {
                    u.errors.push(e);
                }
                if u.done >= u.files.len() {
                    let _ = u.tx.send(SftpCmd::Close);
                    over = Some(None);
                }
            }
            SftpEvent::Closed { reason, .. } => over = Some(Some(reason)),
            // the folder is listed after each file; nobody looks at it here
            SftpEvent::Listing { .. } | SftpEvent::Error { .. } => {}
        }
        let tab = self.uploads[at].tab;
        if let Some(s) = status {
            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab) {
                t.view.upload_status = Some(s);
            }
        }
        let Some(closed) = over else { return };
        let u = self.uploads.remove(at);
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab) {
            t.view.upload_status = None;
        }
        if let Some(e) = u.errors.first() {
            self.toast_err(&crate::trf!("Upload failed: {e}", e = e));
        } else if u.done < u.files.len() {
            self.toast_err(&crate::trf!("Upload failed: {e}", e = closed.unwrap_or_default()));
        } else if let [one] = u.files.as_slice() {
            self.toast(&crate::trf!("{name} uploaded to {dir}", name = file_name(one), dir = u.dir));
        } else {
            self.toast(&crate::trf!("{va} files uploaded to {dir}", va = u.files.len(), dir = u.dir));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_dir;

    #[test]
    fn the_home_folder_fills_in_the_tilde() {
        assert_eq!(resolve_dir("~", "/home/ana"), "/home/ana");
        assert_eq!(resolve_dir("  ", "/home/ana"), "/home/ana");
        assert_eq!(resolve_dir("~/www", "/home/ana"), "/home/ana/www");
        assert_eq!(resolve_dir("www", "/home/ana"), "/home/ana/www");
        assert_eq!(resolve_dir("/srv/data ", "/home/ana"), "/srv/data");
    }
}
