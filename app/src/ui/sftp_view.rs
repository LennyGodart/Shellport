//! SFTP tab: local files on the left, the host's files on the right, with
//! uploads/downloads (folders included) and a transfer list.

use std::path::{Path, PathBuf};
use crate::i18n::tr;

use egui::{vec2, Color32, RichText, Ui};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::app::ShellportApp;
use crate::model::Id;
use crate::ssh::sftp::{self, RemoteEntry, SftpCmd, SftpEvent};
use crate::ui::icons::{self, Icon};
use crate::ui::sftp_select::{self, ClipItem, DropAt, PaneSpots, Selection, SftpDrag, SftpDragNow};
use crate::ui::{anim, theme, widgets};

#[derive(Clone, Debug)]
pub struct LocalEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: u64,
    pub name: String,
    pub upload: bool,
    pub done: u64,
    pub total: u64,
    pub finished: bool,
    pub error: Option<String>,
    /// A file double-clicked on the host: downloaded here, then opened.
    pub open_after: Option<PathBuf>,
    /// Where it goes (a local folder or a folder on the host), as shown.
    pub target: String,
    /// Cut and pasted on the other side: the original is deleted once the
    /// copy is complete (on the host, its path, a folder; or here).
    pub then_delete: Option<Deletion>,
    /// Stops it (the button on its row).
    pub cancel: Option<CancellationToken>,
}

impl Transfer {
    /// It was stopped with its button (not failed).
    pub fn cancelled(&self) -> bool {
        self.error.as_deref() == Some(sftp::CANCELLED)
    }
}

/// What goes once a moved file or folder arrived on the other side.
#[derive(Clone, Debug)]
pub enum Deletion {
    Local(PathBuf),
    Remote { path: String, is_dir: bool },
}

/// Files and folders cut or copied (right-click, Ctrl+X / Ctrl+C), waiting
/// to be pasted.
#[derive(Clone, Debug)]
pub struct Clip {
    pub from: ClipFrom,
    pub items: Vec<ClipItem>,
    /// Cut: they move when pasted.
    pub cut: bool,
}

impl Clip {
    /// Its name, or how many there are (for the menus).
    fn label(&self) -> String {
        match self.items.as_slice() {
            [one] => one.name.clone(),
            many => crate::trf!("{va} items", va = many.len()),
        }
    }
}

/// Where a cut or copied item is.
#[derive(Clone, Debug, PartialEq)]
pub enum ClipFrom {
    /// In this folder on this computer.
    Local(PathBuf),
    /// In this folder on the host of this SFTP session (another host's
    /// files are not pasted by mistake).
    Remote(String, u64),
}

/// What the right-click menu of a file, a folder or the empty space below
/// them asked for. Several names: the picked rows (or only the one clicked,
/// when it was not picked).
enum RowAction {
    Open(String),
    /// Opens the file in the person's own editor and sends every save back (host side only).
    Edit(String),
    Transfer(Vec<String>),
    Rename(String),
    Delete(Vec<String>),
    CopyPath(Vec<String>),
    Reveal,
    Cut(Vec<String>),
    Copy(Vec<String>),
    /// Into the folder of that name, or (`None`) into the open folder.
    Paste(Option<String>),
    NewFolder,
    Refresh,
}

#[derive(Default)]
pub struct SftpUi {
    pub host_id: Option<Id>,
    pub session: u64,
    pub tx: Option<UnboundedSender<SftpCmd>>,
    pub connected: bool,
    pub status: String,
    pub remote_path: String,
    pub remote_entries: Vec<RemoteEntry>,
    pub remote_sel: Selection,
    pub local_path: Option<PathBuf>,
    pub local_entries: Vec<LocalEntry>,
    pub local_sel: Selection,
    pub transfers: Vec<Transfer>,
    /// When each transfer was first seen and (once it is over) when it ended, by id: how long it
    /// took and how long it still needs.
    pub clocks: std::collections::HashMap<u64, (std::time::Instant, Option<std::time::Instant>)>,
    pub next_transfer: u64,
    pub rename: Option<(bool, String, String)>,
    pub new_folder: Option<(bool, String)>,
    pub error: Option<String>,
    /// A folder listing was asked for and has not arrived yet.
    pub listing: bool,
    /// The path field while it is being edited.
    pub path_edit: Option<String>,
    /// Files being edited in the person's own editor (saved back on every save).
    pub edits: Vec<crate::sftp_edit::EditJob>,
    /// Asking before deleting: on the host or here, what.
    pub confirm_delete: Option<(bool, Vec<ClipItem>)>,
    /// What was cut or copied last.
    pub clip: Option<Clip>,
    /// The side clicked last (true: the host): Ctrl+C / X / V / A act there.
    pub active_remote: bool,
    /// Screenshot mode: files shown being dragged over the host's side.
    pub demo_drag: Option<SftpDrag>,
}

impl SftpUi {
    /// How far the running transfers got together, in percent (`None`
    /// while none runs), for the SFTP tab.
    pub fn progress(&self) -> Option<u32> {
        let running: Vec<&Transfer> = self.transfers.iter().filter(|t| !t.finished).collect();
        if running.is_empty() {
            return None;
        }
        let (done, total) = running.iter().fold((0u64, 0u64), |(d, t), x| (d + x.done.min(x.total), t + x.total));
        Some((done * 100).checked_div(total).unwrap_or(0) as u32)
    }

    pub fn busy(&self) -> bool {
        self.transfers.iter().any(|t| !t.finished) || (self.tx.is_some() && !self.connected)
    }

    fn send(&self, cmd: SftpCmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }

    /// Asks for a folder and shows "Loading…" until it arrives.
    fn list(&mut self, path: String) {
        self.listing = true;
        self.error = None;
        self.send(SftpCmd::List(path));
    }
}

fn list_local(path: &Path) -> Vec<LocalEntry> {
    let mut out: Vec<LocalEntry> = std::fs::read_dir(path)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let meta = e.metadata().ok()?;
                    Some(LocalEntry {
                        name: e.file_name().to_string_lossy().to_string(),
                        is_dir: meta.is_dir(),
                        size: meta.len(),
                        modified: meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as i64),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

fn drives() -> Vec<LocalEntry> {
    (b'A'..=b'Z')
        .map(|c| format!("{}:\\", c as char))
        .filter(|d| Path::new(d).exists())
        .map(|d| LocalEntry { name: d, is_dir: true, size: 0, modified: None })
        .collect()
}

impl ShellportApp {
    pub fn sftp_connect(&mut self, host_id: &str) {
        let Some(plan) = self.plan_for_host(host_id) else { return };
        self.sftp.send(SftpCmd::Close);
        self.sftp.session += 1;
        self.sftp.host_id = Some(host_id.to_string());
        self.sftp.connected = false;
        self.sftp.remote_entries.clear();
        self.sftp.remote_path.clear();
        self.sftp.error = None;
        self.sftp.status = tr("Connecting…").into();
        let tx = sftp::start(self.rt.handle(), self.sftp.session, plan, self.bridge.clone());
        self.sftp.tx = Some(tx);
        self.screen = crate::app::Screen::Sftp;
    }

    fn sftp_disconnect(&mut self) {
        self.sftp.send(SftpCmd::Close);
        self.sftp.tx = None;
        self.sftp.connected = false;
        self.sftp.host_id = None;
        self.sftp.remote_entries.clear();
        self.sftp.status.clear();
    }

    pub fn sftp_event(&mut self, e: SftpEvent) {
        if e.session() != self.sftp.session {
            return;
        }
        match e {
            SftpEvent::Status { message, .. } => self.sftp.status = message,
            SftpEvent::Connected { home, .. } => {
                self.sftp.connected = true;
                self.sftp.status = tr("Connected").into();
                self.sftp.remote_path = home;
                // the first listing follows on its own
                self.sftp.listing = true;
            }
            SftpEvent::Listing { path, entries, .. } => {
                // the same folder again: what is still there stays picked
                if path == self.sftp.remote_path {
                    let order: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
                    self.sftp.remote_sel.keep_existing(&order);
                } else {
                    self.sftp.remote_sel.clear();
                }
                self.sftp.remote_path = path;
                self.sftp.remote_entries = entries;
                self.sftp.listing = false;
                self.sftp.error = None;
            }
            SftpEvent::Error { message, .. } => {
                self.sftp.listing = false;
                self.sftp.error = Some(message.clone());
                self.toast_err(&message);
            }
            SftpEvent::Progress { id, done, total, name, .. } => {
                if let Some(t) = self.sftp.transfers.iter_mut().find(|t| t.id == id) {
                    t.done = done;
                    t.total = total;
                    if !name.is_empty() {
                        t.name = name;
                    }
                }
            }
            SftpEvent::TransferDone { id, error, .. } => {
                // the file of an edit has arrived (open it), or a save has gone back
                let now = self.now();
                let mut opened: Option<(String, std::path::PathBuf)> = None;
                let mut saved: Option<String> = None;
                if let Some(job) = self.sftp.edits.iter_mut().find(|j| j.download == Some(id)) {
                    job.download = None;
                    if error.is_none() {
                        job.last_check = now;
                        job.watch = crate::sftp_edit::stamp(&job.local).map(crate::sftp_edit::Watch::new);
                        opened = Some((job.name.clone(), job.local.clone()));
                    }
                } else if let Some(job) = self.sftp.edits.iter_mut().find(|j| j.upload == Some(id)) {
                    job.upload = None;
                    if error.is_none() {
                        job.saves += 1;
                        saved = Some(job.name.clone());
                    }
                }
                if error.is_some() {
                    self.sftp.edits.retain(|j| j.download != Some(id));
                }
                if let Some((name, path)) = opened {
                    crate::sftp_edit::open_in_editor(&path);
                    self.toast(&format!("{name} is open in your editor. Every time you save it, it goes back to the host."));
                }
                if let Some(name) = saved {
                    self.toast(&format!("{name} was saved on the host."));
                }
                let upload = self.sftp.transfers.iter().find(|t| t.id == id).map(|t| t.upload).unwrap_or(true);
                if let Some(t) = self.sftp.transfers.iter_mut().find(|t| t.id == id) {
                    t.finished = true;
                    t.error = error.clone();
                    if error.is_none() {
                        t.done = t.total.max(t.done);
                    }
                }
                let t = self.sftp.transfers.iter().find(|t| t.id == id).map(|t| (t.open_after.clone(), t.name.clone(), t.target.clone(), t.then_delete.clone()));
                let (open_after, name, target, then_delete) = t.unwrap_or_default();
                // moved to the other side: the original goes now it is there
                if let (None, Some(d)) = (&error, then_delete) {
                    match d {
                        Deletion::Remote { path, is_dir } => self.sftp.send(SftpCmd::Remove { path, is_dir }),
                        Deletion::Local(path) => {
                            let r = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
                            if let Err(e) = r {
                                self.toast_err(&crate::trf!("Cannot delete {va}: {e}", va = path.display(), e = e));
                            }
                            self.refresh_local();
                        }
                    }
                }
                if error.as_deref() == Some(sftp::CANCELLED) {
                    // stopped with its button: the row says so
                } else if let Some(e) = error {
                    self.toast_err(&crate::trf!("Transfer failed: {e}", e = e));
                } else if let Some(path) = open_after {
                    self.open_file(&path);
                } else if upload {
                    self.toast(&crate::trf!("{va} uploaded to {vb}", va = name, vb = target));
                } else {
                    self.toast(&crate::trf!("{va} downloaded to {vb}", va = name, vb = target));
                    self.refresh_local();
                }
            }
            SftpEvent::Closed { reason, .. } => {
                self.sftp.edits.clear();
                self.sftp.connected = false;
                self.sftp.tx = None;
                self.sftp.status = reason.clone();
                if reason != "Disconnected" {
                    self.sftp.error = Some(reason);
                }
            }
        }
    }

    fn refresh_local(&mut self) {
        self.sftp.local_entries = match &self.sftp.local_path {
            Some(p) => list_local(p),
            None => drives(),
        };
        let order: Vec<&str> = self.sftp.local_entries.iter().map(|e| e.name.as_str()).collect();
        self.sftp.local_sel.keep_existing(&order);
    }

    pub fn sftp_screen(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        if self.sftp.local_path.is_none() && self.sftp.local_entries.is_empty() {
            self.sftp.local_path = dirs::home_dir();
            self.refresh_local();
        }
        self.sftp_shortcuts(ctx);
        // the transfers keep their own strip at the bottom (the file lists
        // above fill the rest and would push them out of the window)
        if !self.sftp.transfers.is_empty() {
            egui::Panel::bottom("sftp-transfers")
                .exact_size(TRANSFERS_HEIGHT)
                .resizable(false)
                .frame(
                    egui::Frame::new()
                        .fill(theme::MAIN_BG)
                        .inner_margin(egui::Margin { left: 14, right: 14, top: 4, bottom: 8 })
                        .stroke(egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER)),
                )
                .show(ui, |ui| self.transfer_list(ui));
        }
        let mut spots: Vec<PaneSpots> = Vec::new();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::MAIN_BG))
            .show(ui, |ui| {
                let t = anim::appear(ctx, egui::Id::unique("page"), egui::Id::unique("sftp").value(), anim::ENTER);
                anim::enter_ui(ui, t, vec2(0.0, 6.0), |ui| {
                    let pane_h = ui.available_height();
                    // two panes edge to edge, split by a line
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.columns(2, |cols| {
                        cols[0].set_min_height(pane_h);
                        spots.push(self.local_pane(&mut cols[0], pane_h));
                        let r = cols[1].max_rect();
                        cols[1].painter().vline(r.left(), r.y_range(), egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER));
                        spots.push(self.remote_pane(&mut cols[1], pane_h));
                    });
                });
                self.sftp_drop(ui, &spots);
            });
        self.sftp_dialogs(ctx);
    }

    /// Files dragged from a list: where they would land is outlined, the
    /// label at the pointer says what happens, and they go there when let go
    /// (onto the other side they are uploaded or downloaded, into a folder of
    /// their own side they are moved).
    fn sftp_drop(&mut self, ui: &Ui, spots: &[PaneSpots]) {
        let ctx = ui.ctx().clone();
        let Some(d) = sftp_select::sftp_drag(&ctx).or_else(|| self.sftp_demo_drag(spots)) else { return };
        let from_remote = d.drag.remote();
        let target = sftp_select::drop_at(from_remote, &d.drag.items, d.pos, spots);
        let p = ui.painter();
        let local_dir = |name: Option<&str>| {
            let here = self.sftp.local_path.clone().unwrap_or_default();
            name.map(|n| here.join(n)).unwrap_or(here).display().to_string()
        };
        let hint = match &target {
            Some(DropAt::Folder { remote, name }) => {
                let row = spots.iter().find(|s| s.remote == *remote).and_then(|s| s.folders.iter().find(|(_, n)| n == name));
                if let Some((r, _)) = row {
                    p.rect_filled(*r, 5.0, theme::ACCENT.gamma_multiply(0.18));
                    p.rect_stroke(*r, 5.0, egui::Stroke::new(1.5_f32, theme::ACCENT), egui::StrokeKind::Inside);
                }
                if *remote == from_remote {
                    crate::trf!("Move into {va}", va = name)
                } else if *remote {
                    crate::trf!("Upload to {va}", va = sftp::join_remote(&self.sftp.remote_path, name))
                } else {
                    crate::trf!("Download to {va}", va = local_dir(Some(name)))
                }
            }
            Some(DropAt::Open { remote }) => {
                if let Some(s) = spots.iter().find(|s| s.remote == *remote) {
                    let r = s.pane.shrink(4.0);
                    p.rect_filled(r, 10.0, theme::ACCENT.gamma_multiply(0.08));
                    p.rect_stroke(r, 10.0, egui::Stroke::new(2.0_f32, theme::ACCENT), egui::StrokeKind::Inside);
                }
                if *remote {
                    crate::trf!("Upload to {va}", va = self.sftp.remote_path)
                } else {
                    crate::trf!("Download to {va}", va = local_dir(None))
                }
            }
            None => String::new(),
        };
        paint_drag_label(&ctx, &d, &hint);
        if d.released {
            egui::DragAndDrop::clear_payload(&ctx);
            if let Some(t) = target {
                let (to_remote, into) = match t {
                    DropAt::Folder { remote, name } => (remote, Some(name)),
                    DropAt::Open { remote } => (remote, None),
                };
                // on their own side they move, onto the other one they are copied
                self.paste_items(d.drag.from, d.drag.items, to_remote == from_remote, to_remote, into);
            }
        }
    }

    /// The screenshot mode's drag: the pointer over the other side.
    fn sftp_demo_drag(&self, spots: &[PaneSpots]) -> Option<SftpDragNow> {
        let drag = self.sftp.demo_drag.clone()?;
        let pane = spots.iter().find(|s| s.remote != drag.remote())?;
        let pos = egui::pos2(pane.pane.center().x - 60.0, pane.pane.bottom() - 110.0);
        Some(SftpDragNow { drag, pos, released: false })
    }

    /// Starts dragging the picked rows of a side (only the row under the
    /// pointer, when it was not picked).
    fn start_sftp_drag(&mut self, ctx: &egui::Context, origin: egui::Pos2, remote: bool, name: &str, order: &[&str]) {
        let from = if remote {
            ClipFrom::Remote(self.sftp.remote_path.clone(), self.sftp.session)
        } else {
            let Some(dir) = self.sftp.local_path.clone() else { return };
            ClipFrom::Local(dir)
        };
        let sel = if remote { &mut self.sftp.remote_sel } else { &mut self.sftp.local_sel };
        if !sel.contains(name) {
            sel.only(name);
        }
        let names = sel.in_order(order);
        let items = self.items(remote, &names);
        self.sftp.active_remote = remote;
        egui::DragAndDrop::set_payload(ctx, SftpDrag { from, items, origin });
    }

    /// The names of a side with whether each is a folder.
    fn items(&self, remote: bool, names: &[String]) -> Vec<ClipItem> {
        names
            .iter()
            .map(|n| {
                let is_dir = if remote {
                    self.sftp.remote_entries.iter().any(|e| e.name == *n && e.is_dir)
                } else {
                    self.sftp.local_entries.iter().any(|e| e.name == *n && e.is_dir)
                };
                ClipItem { name: n.clone(), is_dir }
            })
            .collect()
    }

    /// The names being dragged from a side right now (faded in its list).
    fn dragged_from(&self, ctx: &egui::Context, remote: bool) -> Vec<String> {
        let drag = sftp_select::sftp_drag(ctx).map(|d| d.drag).or_else(|| self.sftp.demo_drag.clone());
        drag.filter(|d| d.remote() == remote).map(|d| d.items.into_iter().map(|i| i.name).collect()).unwrap_or_default()
    }

    fn pane_frame() -> egui::Frame {
        egui::Frame::new().fill(theme::MAIN_BG).inner_margin(egui::Margin { left: 14, right: 14, top: 12, bottom: 8 })
    }

    fn local_pane(&mut self, ui: &mut Ui, height: f32) -> PaneSpots {
        let pane = ui.max_rect();
        let entries = self.sftp.local_entries.clone();
        let order: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        let mut folders: Vec<(egui::Rect, String)> = Vec::new();
        Self::pane_frame().show(ui, |ui| {
            ui.set_min_height(height - 30.0);
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 6.0, theme::ACCENT);
                icons::paint(ui.painter(), r.shrink(6.0), Icon::Folder, Color32::WHITE);
                ui.label(RichText::new(tr("Local")).family(theme::bold()).size(15.0));
                picked_label(ui, self.sftp.local_sel.len());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let picked = self.sftp.local_sel.in_order(&order);
                    let can_upload = self.sftp.connected && self.sftp.local_path.is_some() && !picked.is_empty();
                    let label = format!("{}  →", tr("Upload"));
                    if ui.add_enabled(can_upload, egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(theme::ACCENT)).clicked() {
                        self.upload_names(&picked);
                    }
                    if icons::button(ui, Icon::Refresh, 30.0, tr("Refresh")).clicked() {
                        self.refresh_local();
                    }
                    if icons::button(ui, Icon::Plus, 30.0, tr("New folder")).clicked() && self.sftp.local_path.is_some() {
                        self.sftp.new_folder = Some((false, String::new()));
                    }
                    if !picked.is_empty() && self.sftp.local_path.is_some() {
                        if icons::button(ui, Icon::Trash, 30.0, tr("Delete")).clicked() {
                            self.ask_delete(false, picked.clone());
                        }
                        if let Some(n) = self.sftp.local_sel.single().map(str::to_string) {
                            if icons::button(ui, Icon::Pencil, 30.0, tr("Rename")).clicked() {
                                self.sftp.rename = Some((false, n.clone(), n));
                            }
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                if icons::button(ui, Icon::Up, 28.0, tr("Up")).clicked() {
                    self.sftp.local_path = self.sftp.local_path.as_ref().and_then(|p| p.parent().map(|x| x.to_path_buf()));
                    self.sftp.local_sel.clear();
                    self.refresh_local();
                }
                // the path as folder steps; each one opens that folder
                let mut jump: Option<Option<PathBuf>> = None;
                if let Some(path) = self.sftp.local_path.clone() {
                    let mut acc = PathBuf::new();
                    let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
                    for (i, part) in parts.iter().enumerate() {
                        acc.push(part);
                        if part == "\\" || part == "/" {
                            continue;
                        }
                        if i > 0 {
                            ui.label(RichText::new("›").color(theme::TEXT_FAINT));
                        }
                        let (r, resp) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                        let _ = resp;
                        icons::paint(ui.painter(), r, Icon::Folder, Color32::from_rgb(0x4f, 0x9c, 0xf9));
                        let label = part.trim_end_matches(['\\', '/']).to_string();
                        if ui.add(egui::Label::new(RichText::new(label).size(13.0).color(theme::TEXT)).sense(egui::Sense::click())).clicked() {
                            jump = Some(Some(acc.clone()));
                        }
                    }
                } else {
                    ui.label(RichText::new(tr("Drives")).size(13.0).color(theme::TEXT_DIM));
                }
                if let Some(target) = jump {
                    self.sftp.local_path = target;
                    self.sftp.local_sel.clear();
                    self.refresh_local();
                }
            });
            ui.add_space(4.0);
            let in_folder = self.sftp.local_path.is_some();
            if table_header(ui, in_folder, &self.sftp.local_sel, &order) {
                toggle_all(&mut self.sftp.local_sel, &order);
                self.sftp.active_remote = false;
            }
            let mut open: Option<PathBuf> = None;
            let mut open_file: Option<PathBuf> = None;
            let mut action: Option<RowAction> = None;
            let menu = RowMenu { remote: false, can_transfer: self.sftp.connected, clip: self.sftp.clip.as_ref().map(Clip::label) };
            let cut_here: Vec<String> = self
                .sftp
                .clip
                .as_ref()
                .filter(|c| c.cut && self.sftp.local_path.as_ref().is_some_and(|p| c.from == ClipFrom::Local(p.clone())))
                .map(|c| c.items.iter().map(|i| i.name.clone()).collect())
                .unwrap_or_default();
            let dragged = self.dragged_from(ui.ctx(), false);
            egui::ScrollArea::vertical().id_salt("local-list").auto_shrink([false, false]).show(ui, |ui| {
                drag_autoscroll(ui);
                let mods = ui.input(|i| i.modifiers);
                for e in &entries {
                    let look = RowLook { selected: self.sftp.local_sel.contains(&e.name), faded: cut_here.contains(&e.name) || dragged.contains(&e.name), with_box: in_folder };
                    let (r, in_box) = file_row(ui, &e.name, e.is_dir, e.size, e.modified, look);
                    if e.is_dir {
                        let seen = r.rect.intersect(ui.clip_rect());
                        if seen.is_positive() {
                            folders.push((seen, e.name.clone()));
                        }
                    }
                    if r.clicked() {
                        if in_box {
                            self.sftp.local_sel.toggle(&e.name);
                        } else {
                            self.sftp.local_sel.click(&e.name, mods.command, mods.shift, &order);
                        }
                        self.sftp.active_remote = false;
                    }
                    if r.secondary_clicked() {
                        self.sftp.local_sel.secondary_click(&e.name);
                        self.sftp.active_remote = false;
                    }
                    // a drive (Windows, at the top) can only be opened
                    if in_folder {
                        if r.drag_started_by(egui::PointerButton::Primary) {
                            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(r.rect.center());
                            self.start_sftp_drag(ui.ctx(), origin, false, &e.name, &order);
                        }
                        let targets = targets(&self.sftp.local_sel, &order, &e.name);
                        row_menu(&r, &e.name, e.is_dir, &menu, &targets, &mut action);
                    }
                    if r.double_clicked() && !in_box {
                        let path = match &self.sftp.local_path {
                            Some(p) => p.join(&e.name),
                            None => PathBuf::from(&e.name),
                        };
                        // a folder opens here, a file in its program
                        if e.is_dir {
                            open = Some(path);
                        } else {
                            open_file = Some(path);
                        }
                    }
                }
                // the empty space below: a click picks nothing; paste, new folder, refresh
                if in_folder {
                    let rest = ui.allocate_response(vec2(ui.available_width(), ui.available_height().max(48.0)), egui::Sense::click());
                    if rest.clicked() {
                        self.sftp.local_sel.clear();
                    }
                    if rest.clicked() || rest.secondary_clicked() {
                        self.sftp.active_remote = false;
                    }
                    space_menu(&rest, menu.clip.as_deref(), &mut action);
                }
            });
            if let Some(p) = open {
                self.sftp.local_path = Some(p);
                self.sftp.local_sel.clear();
                self.refresh_local();
            }
            if let Some(p) = open_file {
                self.open_file(&p);
            }
            if let Some(a) = action {
                self.local_row_action(a);
            }
        });
        PaneSpots { remote: false, pane, folders, open: self.sftp.local_path.is_some() }
    }

    fn remote_pane(&mut self, ui: &mut Ui, height: f32) -> PaneSpots {
        let pane = ui.max_rect();
        let entries = self.sftp.remote_entries.clone();
        let order: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        let mut folders: Vec<(egui::Rect, String)> = Vec::new();
        Self::pane_frame().show(ui, |ui| {
            ui.set_min_height(height - 30.0);
            ui.set_width(ui.available_width());
            if self.sftp.tx.is_none() {
                // nothing open yet: one invitation in the middle, the hosts
                // in a list under the button
                let mut pick = false;
                let text = match &self.sftp.error {
                    Some(e) => widgets::friendly_reason(e),
                    None => tr("Connect to one of your saved hosts to work with its files.").to_string(),
                };
                widgets::centered_empty(ui, Icon::Folder, tr("Connect to host"), &text, Some(tr("Select host")), &mut pick);
                let popup = ui.make_persistent_id("sftp-host-picker");
                // the picker stays open until a host is picked or a click
                // lands elsewhere
                let mut open = ui.data(|d| d.get_temp::<bool>(popup).unwrap_or(false));
                if pick {
                    open = !open;
                }
                if open {
                    let hosts = self.vault.hosts();
                    let area = egui::Area::new(popup).order(egui::Order::Foreground).fixed_pos(ui.max_rect().center() + vec2(-170.0, 70.0));
                    let mut chosen: Option<String> = None;
                    let resp = area.show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_width(340.0);
                            if hosts.is_empty() {
                                widgets::subtle(ui, tr("Add a host first."));
                            }
                            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                                for (id, h) in &hosts {
                                    let sub = self.host_subtitle(h);
                                    if widgets::host_card(ui, 330.0, &h.os, h.display_label(), &sub, None).clicked() {
                                        chosen = Some(id.clone());
                                    }
                                    ui.add_space(4.0);
                                }
                            });
                        });
                    });
                    if resp.response.clicked_elsewhere() && !pick {
                        open = false;
                    }
                    if let Some(id) = chosen {
                        open = false;
                        self.sftp_connect(&id);
                    }
                }
                ui.data_mut(|d| d.insert_temp(popup, open));
                return;
            }
            let host = self.sftp.host_id.as_deref().and_then(|h| self.vault.host(h)).cloned();
            let host_label = host.as_ref().map(|h| h.display_label().to_string());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), egui::Sense::hover());
                widgets::os_tile(ui.painter(), r, host.as_ref().map(|h| h.os.as_str()).unwrap_or(""));
                ui.label(RichText::new(host_label.clone().unwrap_or_else(|| tr("Host").into())).family(theme::bold()).size(15.0));
                if self.sftp.tx.is_some() {
                    widgets::status_dot(ui, if self.sftp.connected { theme::OK } else { theme::WARN });
                }
                picked_label(ui, self.sftp.remote_sel.len());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.sftp.tx.is_some() {
                        if ui.button(tr("Disconnect")).clicked() {
                            self.sftp_disconnect();
                        }
                        // Download and Disconnect are two different things: keep them apart
                        ui.add_space(18.0);
                        let picked = self.sftp.remote_sel.in_order(&order);
                        let can_down = self.sftp.connected && !picked.is_empty();
                        let label = format!("←  {}", tr("Download"));
                        if ui.add_enabled(can_down, egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(theme::ACCENT)).clicked() {
                            self.download_names(&picked);
                        }
                        if icons::button(ui, Icon::Refresh, 30.0, tr("Refresh")).clicked() {
                            let p = self.sftp.remote_path.clone();
                            self.sftp.list(p);
                        }
                        if icons::button(ui, Icon::Plus, 30.0, tr("New folder")).clicked() {
                            self.sftp.new_folder = Some((true, String::new()));
                        }
                        if !picked.is_empty() {
                            if icons::button(ui, Icon::Trash, 30.0, tr("Delete")).clicked() {
                                self.ask_delete(true, picked.clone());
                            }
                            if let Some(n) = self.sftp.remote_sel.single().map(str::to_string) {
                                if icons::button(ui, Icon::Pencil, 30.0, tr("Rename")).clicked() {
                                    self.sftp.rename = Some((true, n.clone(), n));
                                }
                            }
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                if icons::button(ui, Icon::Up, 28.0, tr("Up")).clicked() && self.sftp.connected {
                    let parent = sftp::parent_remote(&self.sftp.remote_path);
                    self.sftp.list(parent);
                }
                if self.sftp.connected {
                    // the path can be typed: Enter opens it
                    let mut text = self.sftp.path_edit.clone().unwrap_or_else(|| self.sftp.remote_path.clone());
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut text)
                            .font(egui::FontId::monospace(13.0))
                            .text_color(theme::TEXT_DIM)
                            .frame(egui::Frame::NONE)
                            .desired_width(ui.available_width() - 40.0),
                    );
                    if r.changed() {
                        self.sftp.path_edit = Some(text.clone());
                    }
                    if r.lost_focus() {
                        let typed = self.sftp.path_edit.take();
                        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            if let Some(p) = typed.filter(|p| !p.trim().is_empty()) {
                                self.sftp.list(p.trim().to_string());
                            }
                        }
                    }
                    if self.sftp.listing {
                        ui.spinner();
                    }
                } else {
                    ui.label(RichText::new(self.sftp.status.clone()).monospace().size(13.0).color(theme::TEXT_DIM));
                    ui.spinner();
                }
            });
            ui.add_space(4.0);
            if table_header(ui, true, &self.sftp.remote_sel, &order) {
                toggle_all(&mut self.sftp.remote_sel, &order);
                self.sftp.active_remote = true;
            }
            if self.sftp.connected && !self.sftp.listing {
                if let Some(err) = self.sftp.error.clone() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(widgets::friendly_reason(&err)).color(theme::ERROR));
                    if widgets::secondary(ui, tr("Try again")).clicked() {
                        let p = self.sftp.remote_path.clone();
                        self.sftp.list(p);
                    }
                    ui.add_space(6.0);
                }
            }
            if self.sftp.connected && self.sftp.listing && self.sftp.remote_entries.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(tr("Loading…")).color(theme::TEXT_DIM));
            }
            let mut open: Option<String> = None;
            let open_file: Option<String> = None;
            let mut action: Option<RowAction> = None;
            let menu = RowMenu { remote: true, can_transfer: true, clip: self.sftp.clip.as_ref().map(Clip::label) };
            let here = ClipFrom::Remote(self.sftp.remote_path.clone(), self.sftp.session);
            let cut_here: Vec<String> = self.sftp.clip.as_ref().filter(|c| c.cut && c.from == here).map(|c| c.items.iter().map(|i| i.name.clone()).collect()).unwrap_or_default();
            let dragged = self.dragged_from(ui.ctx(), true);
            let connected = self.sftp.connected;
            let mut edit: Option<(String, u64)> = None;
            egui::ScrollArea::vertical().id_salt("remote-list").auto_shrink([false, false]).show(ui, |ui| {
                drag_autoscroll(ui);
                let mods = ui.input(|i| i.modifiers);
                for e in &entries {
                    let look = RowLook { selected: self.sftp.remote_sel.contains(&e.name), faded: cut_here.contains(&e.name) || dragged.contains(&e.name), with_box: true };
                    let (r, in_box) = file_row(ui, &e.name, e.is_dir, e.size, e.modified, look);
                    if e.is_dir {
                        let seen = r.rect.intersect(ui.clip_rect());
                        if seen.is_positive() {
                            folders.push((seen, e.name.clone()));
                        }
                    }
                    if r.clicked() {
                        if in_box {
                            self.sftp.remote_sel.toggle(&e.name);
                        } else {
                            self.sftp.remote_sel.click(&e.name, mods.command, mods.shift, &order);
                        }
                        self.sftp.active_remote = true;
                    }
                    if r.secondary_clicked() {
                        self.sftp.remote_sel.secondary_click(&e.name);
                        self.sftp.active_remote = true;
                    }
                    if connected && r.drag_started_by(egui::PointerButton::Primary) {
                        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(r.rect.center());
                        self.start_sftp_drag(ui.ctx(), origin, true, &e.name, &order);
                    }
                    let targets = targets(&self.sftp.remote_sel, &order, &e.name);
                    row_menu(&r, &e.name, e.is_dir, &menu, &targets, &mut action);
                    if r.double_clicked() && !in_box {
                        // a folder opens here, a file opens in the person's editor and is saved back
                        // on every save (Open in the menu hands it to the program for its type)
                        if e.is_dir {
                            open = Some(sftp::join_remote(&self.sftp.remote_path, &e.name));
                        } else {
                            edit = Some((e.name.clone(), e.size));
                        }
                    }
                }
                if connected {
                    let rest = ui.allocate_response(vec2(ui.available_width(), ui.available_height().max(48.0)), egui::Sense::click());
                    if rest.clicked() {
                        self.sftp.remote_sel.clear();
                    }
                    if rest.clicked() || rest.secondary_clicked() {
                        self.sftp.active_remote = true;
                    }
                    space_menu(&rest, menu.clip.as_deref(), &mut action);
                }
            });
            if let Some(p) = open {
                self.sftp.list(p);
            }
            if let Some(name) = open_file {
                self.open_remote(&name);
            }
            if let Some((name, size)) = edit {
                self.start_edit(&name, size);
            }
            if let Some(a) = action {
                self.remote_row_action(a);
            }
        });
        PaneSpots { remote: true, pane, folders, open: self.sftp.connected }
    }

    /// Uploads files and folders of the local folder into the host's folder
    /// (one transfer each).
    fn upload_names(&mut self, names: &[String]) {
        let Some(dir) = self.sftp.local_path.clone() else { return };
        let target = self.sftp.remote_path.clone();
        for name in names {
            self.start_upload(dir.join(name), target.clone(), None);
        }
    }

    /// Downloads files and folders of the host's folder into the download
    /// folder (Settings > General), one transfer each.
    fn download_names(&mut self, names: &[String]) {
        let dir = self.settings.download_folder();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.toast_err(&crate::trf!("Cannot create {va}: {e}", va = dir.display(), e = e));
            return;
        }
        for item in self.items(true, names) {
            self.start_download(sftp::join_remote(&self.sftp.remote_path, &item.name), item.is_dir, dir.clone(), None);
        }
    }

    fn start_upload(&mut self, local: PathBuf, remote_dir: String, then_delete: Option<Deletion>) {
        if !self.sftp.connected {
            return;
        }
        let id = self.sftp.next_transfer;
        self.sftp.next_transfer += 1;
        let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let cancel = CancellationToken::new();
        self.sftp.transfers.push(Transfer { id, name, upload: true, done: 0, total: 0, finished: false, error: None, open_after: None, target: remote_dir.clone(), then_delete, cancel: Some(cancel.clone()) });
        self.sftp.send(SftpCmd::Upload { id, local, remote_dir, cancel });
    }

    fn start_download(&mut self, remote: String, is_dir: bool, local_dir: PathBuf, then_delete: Option<Deletion>) {
        let id = self.sftp.next_transfer;
        self.sftp.next_transfer += 1;
        let name = remote.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_string();
        let cancel = CancellationToken::new();
        self.sftp.transfers.push(Transfer { id, name, upload: false, done: 0, total: 0, finished: false, error: None, open_after: None, target: local_dir.display().to_string(), then_delete, cancel: Some(cancel.clone()) });
        self.sftp.send(SftpCmd::Download { id, remote, is_dir, local_dir, cancel });
    }

    /// Remembers files and folders of this side as cut or copied.
    fn clip(&mut self, remote: bool, names: Vec<String>, cut: bool) {
        if names.is_empty() {
            return;
        }
        let from = if remote {
            ClipFrom::Remote(self.sftp.remote_path.clone(), self.sftp.session)
        } else {
            let Some(dir) = self.sftp.local_path.clone() else { return };
            ClipFrom::Local(dir)
        };
        let items = self.items(remote, &names);
        let text = match (items.as_slice(), cut) {
            ([one], true) => crate::trf!("Cut: {va}. Paste it with Ctrl+V or a right-click.", va = one.name),
            ([one], false) => crate::trf!("Copied: {va}. Paste it with Ctrl+V or a right-click.", va = one.name),
            (many, true) => crate::trf!("Cut: {va} items. Paste them with Ctrl+V or a right-click.", va = many.len()),
            (many, false) => crate::trf!("Copied: {va} items. Paste them with Ctrl+V or a right-click.", va = many.len()),
        };
        self.toast(&text);
        self.sftp.clip = Some(Clip { from, items, cut });
    }

    /// Pastes what was cut or copied into the open folder of a side (or a
    /// folder in it).
    fn paste(&mut self, to_remote: bool, into: Option<String>) {
        let Some(clip) = self.sftp.clip.clone() else { return };
        if let ClipFrom::Remote(_, session) = &clip.from {
            if *session != self.sftp.session {
                self.toast_err(tr("That was cut or copied on another host. Connect to it again to paste it."));
                return;
            }
        }
        if self.paste_items(clip.from, clip.items, clip.cut, to_remote, into) && clip.cut {
            self.sftp.clip = None;
        }
    }

    /// Puts files and folders of a folder into the open folder of a side (or
    /// a folder in it): on the same side they are copied or moved (`cut`)
    /// there, onto the other side they are uploaded or downloaded (and each
    /// original deleted once it arrived, when they were cut). False when
    /// nothing could go, or some could not.
    fn paste_items(&mut self, from: ClipFrom, items: Vec<ClipItem>, cut: bool, to_remote: bool, into: Option<String>) -> bool {
        let copy_word = tr("copy").to_string();
        let remote_dest = match &into {
            Some(f) => sftp::join_remote(&self.sftp.remote_path, f),
            None => self.sftp.remote_path.clone(),
        };
        let local_dest = self.sftp.local_path.clone().map(|here| match &into {
            Some(f) => here.join(f),
            None => here,
        });
        let mut all = true;
        match (from, to_remote) {
            (ClipFrom::Local(src_dir), false) => {
                let Some(dest_dir) = local_dest else { return false };
                for item in &items {
                    let src = src_dir.join(&item.name);
                    if item.is_dir && dest_dir.starts_with(&src) {
                        self.toast_err(tr("A folder cannot be put into itself."));
                        all = false;
                        continue;
                    }
                    let result = if cut {
                        if dest_dir == src_dir {
                            Ok(())
                        } else {
                            move_local(&src, &dest_dir.join(&item.name))
                        }
                    } else {
                        copy_local(&src, &free_local_name(&dest_dir, &item.name, &copy_word))
                    };
                    if let Err(e) = result {
                        self.toast_err(&crate::trf!("Cannot paste {va}: {e}", va = item.name, e = e));
                        all = false;
                    }
                }
                self.refresh_local();
            }
            (ClipFrom::Remote(src_dir, _), true) => {
                let mut moved = false;
                for item in &items {
                    let src = sftp::join_remote(&src_dir, &item.name);
                    if item.is_dir && (remote_dest == src || remote_dest.starts_with(&format!("{src}/"))) {
                        self.toast_err(tr("A folder cannot be put into itself."));
                        all = false;
                        continue;
                    }
                    if !cut {
                        let refresh = self.sftp.remote_path.clone();
                        self.sftp.send(SftpCmd::Copy { from: src, to_dir: remote_dest.clone(), copy_word: copy_word.clone(), refresh });
                    } else if remote_dest != src_dir {
                        self.sftp.send(SftpCmd::Rename { from: src, to: sftp::join_remote(&remote_dest, &item.name) });
                        moved = true;
                    }
                }
                if moved {
                    // back to the folder on screen afterwards
                    let here = self.sftp.remote_path.clone();
                    self.sftp.list(here);
                }
            }
            (ClipFrom::Remote(src_dir, _), false) => {
                let Some(dest_dir) = local_dest else { return false };
                for item in items {
                    let src = sftp::join_remote(&src_dir, &item.name);
                    let then = cut.then(|| Deletion::Remote { path: src.clone(), is_dir: item.is_dir });
                    self.start_download(src, item.is_dir, dest_dir.clone(), then);
                }
            }
            (ClipFrom::Local(src_dir), true) => {
                if !self.sftp.connected {
                    return false;
                }
                for item in items {
                    let src = src_dir.join(&item.name);
                    let then = cut.then(|| Deletion::Local(src.clone()));
                    self.start_upload(src, remote_dest.clone(), then);
                }
            }
        }
        all
    }

    /// Ctrl+X, Ctrl+C, Ctrl+V and Ctrl+A on the side clicked last, Delete for
    /// what is picked there, Esc picks nothing (not while a text field has the
    /// keyboard).
    fn sftp_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() || self.dialog.is_some() || self.sftp.rename.is_some() || self.sftp.new_folder.is_some() || self.sftp.confirm_delete.is_some() {
            return;
        }
        let (cut, copy, paste) = ctx.input(|i| {
            let has = |f: fn(&egui::Event) -> bool| i.events.iter().any(f);
            (
                has(|e| matches!(e, egui::Event::Cut)),
                has(|e| matches!(e, egui::Event::Copy)),
                has(|e| matches!(e, egui::Event::Paste(_))) || (i.modifiers.command && i.key_pressed(egui::Key::V)),
            )
        });
        let (all, escape, delete) = ctx.input_mut(|i| {
            (i.consume_key(egui::Modifiers::COMMAND, egui::Key::A), i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::Delete))
        });
        let remote = self.sftp.active_remote;
        let order: Vec<String> = if remote {
            self.sftp.remote_entries.iter().map(|e| e.name.clone()).collect()
        } else {
            self.sftp.local_entries.iter().map(|e| e.name.clone()).collect()
        };
        let order: Vec<&str> = order.iter().map(String::as_str).collect();
        // a drive list (Windows, at the top) has nothing to pick
        let can_pick = remote || self.sftp.local_path.is_some();
        let picked = if remote { self.sftp.remote_sel.in_order(&order) } else { self.sftp.local_sel.in_order(&order) };
        let sel = if remote { &mut self.sftp.remote_sel } else { &mut self.sftp.local_sel };
        if all && can_pick {
            sel.select_all(&order);
        }
        // Esc while dragging only stops the drag
        if escape && !egui::DragAndDrop::has_any_payload(ctx) {
            sel.clear();
        }
        if (cut || copy) && can_pick {
            self.clip(remote, picked.clone(), cut);
        }
        if paste {
            self.paste(remote, None);
        }
        if delete && can_pick && !picked.is_empty() {
            self.ask_delete(remote, picked);
        }
    }

    /// Asks before deleting files and folders (here or on the host).
    fn ask_delete(&mut self, remote: bool, names: Vec<String>) {
        if names.is_empty() {
            return;
        }
        let items = self.items(remote, &names);
        self.sftp.confirm_delete = Some((remote, items));
    }

    fn local_row_action(&mut self, a: RowAction) {
        let Some(dir) = self.sftp.local_path.clone() else { return };
        match a {
            RowAction::Edit(_) => {}
            RowAction::Open(name) => {
                let path = dir.join(&name);
                if path.is_dir() {
                    self.sftp.local_path = Some(path);
                    self.sftp.local_sel.clear();
                    self.refresh_local();
                } else {
                    self.open_file(&path);
                }
            }
            RowAction::Transfer(names) => self.upload_names(&names),
            RowAction::Rename(name) => self.sftp.rename = Some((false, name.clone(), name)),
            RowAction::Delete(names) => self.ask_delete(false, names),
            RowAction::CopyPath(names) => {
                let paths: Vec<String> = names.iter().map(|n| dir.join(n).display().to_string()).collect();
                self.ctx.copy_text(paths.join("\n"));
            }
            RowAction::Reveal => {
                if let Err(e) = crate::paths::open_with_system(&dir) {
                    self.toast_err(&crate::trf!("Cannot open {va}: {e}", va = dir.display(), e = e));
                }
            }
            RowAction::Cut(names) => self.clip(false, names, true),
            RowAction::Copy(names) => self.clip(false, names, false),
            RowAction::Paste(into) => self.paste(false, into),
            RowAction::NewFolder => self.sftp.new_folder = Some((false, String::new())),
            RowAction::Refresh => self.refresh_local(),
        }
    }

    fn remote_row_action(&mut self, a: RowAction) {
        match a {
            RowAction::Open(name) => {
                if self.sftp.remote_entries.iter().any(|e| e.name == name && e.is_dir) {
                    let p = sftp::join_remote(&self.sftp.remote_path, &name);
                    self.sftp.list(p);
                } else {
                    self.open_remote(&name);
                }
            }
            RowAction::Edit(name) => {
                let size = self.sftp.remote_entries.iter().find(|e| e.name == name).map(|e| e.size).unwrap_or(0);
                self.start_edit(&name, size);
            }
            RowAction::Transfer(names) => self.download_names(&names),
            RowAction::Rename(name) => self.sftp.rename = Some((true, name.clone(), name)),
            RowAction::Delete(names) => self.ask_delete(true, names),
            RowAction::CopyPath(names) => {
                let paths: Vec<String> = names.iter().map(|n| sftp::join_remote(&self.sftp.remote_path, n)).collect();
                self.ctx.copy_text(paths.join("\n"));
            }
            RowAction::Reveal => {}
            RowAction::Cut(names) => self.clip(true, names, true),
            RowAction::Copy(names) => self.clip(true, names, false),
            RowAction::Paste(into) => self.paste(true, into),
            RowAction::NewFolder => self.sftp.new_folder = Some((true, String::new())),
            RowAction::Refresh => {
                let p = self.sftp.remote_path.clone();
                self.sftp.list(p);
            }
        }
    }

    /// A file double-clicked on the host: fetched into a folder of its own
    /// among the temporary files, then opened in its program (changes there
    /// stay on this computer).
    fn open_remote(&mut self, name: &str) {
        let id = self.sftp.next_transfer;
        self.sftp.next_transfer += 1;
        let dir = std::env::temp_dir().join("shellport-open").join(format!("{}-{}-{id}", std::process::id(), self.sftp.session));
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.toast_err(&crate::trf!("Cannot open {va}: {e}", va = name, e = e));
            return;
        }
        let path = dir.join(sftp::sanitize_local_name(name));
        let cancel = CancellationToken::new();
        self.sftp.transfers.push(Transfer {
            id,
            name: name.to_string(),
            upload: false,
            done: 0,
            total: 0,
            finished: false,
            error: None,
            open_after: Some(path),
            target: tr("opens when it is here").to_string(),
            then_delete: None,
            cancel: Some(cancel.clone()),
        });
        self.sftp.send(SftpCmd::Download { id, remote: sftp::join_remote(&self.sftp.remote_path, name), is_dir: false, local_dir: dir, cancel });
    }

    /// Opens a file in the program the system uses for it; a program itself
    /// is not started, its folder opens instead.
    fn open_file(&mut self, path: &Path) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let result = if crate::paths::starts_as_program(path) {
            self.toast(&crate::trf!("{va} is a program: its folder opens instead", va = name));
            crate::paths::open_with_system(path.parent().unwrap_or(path))
        } else {
            crate::paths::open_with_system(path)
        };
        if let Err(e) = result {
            self.toast_err(&crate::trf!("Cannot open {va}: {e}", va = name, e = e));
        }
    }

    fn delete_local(&mut self, names: &[String]) {
        let Some(dir) = self.sftp.local_path.clone() else { return };
        for name in names {
            let p = dir.join(name);
            let r = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            if let Err(e) = r {
                self.toast_err(&crate::trf!("Cannot delete {va}: {e}", va = p.display(), e = e));
            }
        }
        self.sftp.local_sel.clear();
        self.refresh_local();
    }

    /// Fetches a file of the host into a temporary folder; once it is there it is opened in the
    /// person's editor (see `sftp_event`) and watched (see `poll_edits`).
    fn start_edit(&mut self, name: &str, size: u64) {
        if size > crate::sftp_edit::MAX_EDIT_BYTES {
            self.toast_err("That file is too big to edit this way (over 5 MB). Download it instead.");
            return;
        }
        if !crate::sftp_edit::name_is_plain(name) {
            self.toast_err("The name of this file cannot be edited here (Windows cannot hold it). Download it instead.");
            return;
        }
        if self.sftp.edits.iter().any(|j| j.name == name && j.remote_dir == self.sftp.remote_path) {
            self.toast("That file is being edited already.");
            return;
        }
        let id = self.sftp.next_transfer;
        self.sftp.next_transfer += 1;
        let dir = crate::sftp_edit::edit_dir(self.sftp.session, id);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.toast_err(&format!("A temporary folder could not be made: {e}"));
            return;
        }
        let cancel = CancellationToken::new();
        self.sftp.transfers.push(Transfer {
            id,
            name: name.to_string(),
            upload: false,
            done: 0,
            total: 0,
            finished: false,
            error: None,
            open_after: None,
            target: tr("opens in your editor").to_string(),
            then_delete: None,
            cancel: Some(cancel.clone()),
        });
        self.sftp.edits.push(crate::sftp_edit::EditJob { name: name.to_string(), remote_dir: self.sftp.remote_path.clone(), local: dir.join(name), download: Some(id), upload: None, watch: None, last_check: 0.0, saves: 0 });
        self.sftp.send(SftpCmd::Download { id, remote: sftp::join_remote(&self.sftp.remote_path, name), is_dir: false, local_dir: dir, cancel });
    }

    /// Looks every second whether an edited file was saved, and sends it back when it was.
    pub fn poll_edits(&mut self) {
        if self.sftp.edits.is_empty() {
            return;
        }
        let now = self.now();
        let mut sends: Vec<(usize, u64)> = Vec::new();
        let mut next = self.sftp.next_transfer;
        for (i, job) in self.sftp.edits.iter_mut().enumerate() {
            if job.upload.is_some() || now - job.last_check < 1.0 {
                continue;
            }
            job.last_check = now;
            let (Some(w), Some(st)) = (job.watch.as_mut(), crate::sftp_edit::stamp(&job.local)) else { continue };
            if w.observe(st) {
                sends.push((i, next));
                job.upload = Some(next);
                next += 1;
            }
        }
        self.sftp.next_transfer = next;
        for (i, id) in sends {
            let (name, local, remote_dir) = {
                let j = &self.sftp.edits[i];
                (j.name.clone(), j.local.clone(), j.remote_dir.clone())
            };
            let cancel = CancellationToken::new();
            self.sftp.transfers.push(Transfer {
                id,
                name,
                upload: true,
                done: 0,
                total: 0,
                finished: false,
                error: None,
                open_after: None,
                target: remote_dir.clone(),
                then_delete: None,
                cancel: Some(cancel.clone()),
            });
            self.sftp.send(SftpCmd::Upload { id, local, remote_dir, cancel });
        }
        self.ctx.request_repaint_after(std::time::Duration::from_millis(1000));
    }

    /// The transfers at the bottom: each with its direction, where it goes,
    /// how far it got, and whether it is done or failed.
    fn transfer_list(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        // files being edited in the person's own editor
        let mut stop: Option<usize> = None;
        for (i, j) in self.sftp.edits.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new("✎").color(theme::ACCENT_HOVER));
                ui.label(RichText::new(format!("{}  ·  {}", j.name, crate::lang::tr("saved back to the host when you save"))).size(13.0));
                if j.saves > 0 {
                    ui.label(RichText::new(format!("{}×", j.saves)).color(theme::OK).size(12.5));
                }
                if ui.small_button(crate::lang::tr("Stop")).clicked() {
                    stop = Some(i);
                }
            });
        }
        if let Some(i) = stop {
            let j = self.sftp.edits.remove(i);
            if let Some(dir) = j.local.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        ui.add_space(10.0);
        let running = self.sftp.transfers.iter().filter(|t| !t.finished).count();
        let finished = self.sftp.transfers.len() - running;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Transfers")).family(theme::bold()));
            if running > 0 {
                ui.label(RichText::new(crate::trf!("{va} running", va = running)).size(13.0).color(theme::ACCENT_HOVER));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if finished > 0 && ui.small_button(tr("Clear finished")).clicked() {
                    self.sftp.transfers.retain(|t| !t.finished);
                }
                if running > 1 && ui.small_button(tr("Cancel all")).clicked() {
                    for t in self.sftp.transfers.iter().filter(|t| !t.finished) {
                        if let Some(c) = &t.cancel {
                            c.cancel();
                        }
                    }
                }
            });
        });
        ui.add_space(2.0);
        // the clocks of the transfers
        let now = std::time::Instant::now();
        for t in &self.sftp.transfers {
            let c = self.sftp.clocks.entry(t.id).or_insert((now, None));
            if t.finished && c.1.is_none() {
                c.1 = Some(now);
            }
        }
        let alive: std::collections::HashSet<u64> = self.sftp.transfers.iter().map(|t| t.id).collect();
        self.sftp.clocks.retain(|id, _| alive.contains(id));
        if running > 0 {
            // the time keeps counting between two messages of the transfer
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
        let mut stop: Option<u64> = None;
        egui::ScrollArea::vertical().id_salt("transfers").max_height(TRANSFERS_HEIGHT - 44.0).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for t in self.sftp.transfers.iter().rev() {
                let elapsed = self.sftp.clocks.get(&t.id).map(|(start, end)| end.unwrap_or(now).duration_since(*start).as_secs_f64()).unwrap_or(0.0);
                if transfer_row(ui, t, elapsed) {
                    stop = Some(t.id);
                }
            }
        });
        if let Some(c) = stop.and_then(|id| self.sftp.transfers.iter().find(|t| t.id == id)).and_then(|t| t.cancel.as_ref()) {
            c.cancel();
        }
    }

    fn sftp_dialogs(&mut self, ctx: &egui::Context) {
        if let Some((remote, old, mut new)) = self.sftp.rename.take() {
            let mut keep = true;
            anim::modal(ctx, egui::Id::unique("sftp-rename")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new(tr("Rename")).family(theme::bold()).size(18.0));
                let r = ui.add(egui::TextEdit::singleline(&mut new).desired_width(f32::INFINITY));
                r.request_focus();
                ui.horizontal(|ui| {
                    if widgets::primary(ui, tr("Rename")).clicked() && !new.trim().is_empty() && new != old {
                        if remote {
                            self.sftp.send(SftpCmd::Rename {
                                from: sftp::join_remote(&self.sftp.remote_path, &old),
                                to: sftp::join_remote(&self.sftp.remote_path, new.trim()),
                            });
                        } else if let Some(dir) = self.sftp.local_path.clone() {
                            if let Err(e) = std::fs::rename(dir.join(&old), dir.join(new.trim())) {
                                self.toast_err(&crate::trf!("Cannot rename {va}: {e}", va = old, e = e));
                            }
                        }
                        keep = false;
                    }
                    if widgets::secondary(ui, tr("Cancel")).clicked() {
                        keep = false;
                    }
                });
            });
            if keep {
                self.sftp.rename = Some((remote, old, new));
            } else if !remote {
                self.refresh_local();
            }
        }
        if let Some((remote, items)) = self.sftp.confirm_delete.take() {
            let mut keep = true;
            anim::modal(ctx, egui::Id::unique("sftp-delete")).show(ctx, |ui| {
                ui.set_width(400.0);
                let (title, text) = match items.as_slice() {
                    [one] => (
                        crate::trf!("Delete {va}?", va = one.name),
                        match (remote, one.is_dir) {
                            (true, true) => tr("The folder and everything in it are deleted on the host. This cannot be undone."),
                            (true, false) => tr("The file is deleted on the host. This cannot be undone."),
                            (false, true) => tr("The folder and everything in it are deleted on this computer, not moved to the trash."),
                            (false, false) => tr("The file is deleted on this computer, not moved to the trash."),
                        },
                    ),
                    many => (
                        crate::trf!("Delete {va} items?", va = many.len()),
                        if remote {
                            tr("Everything selected is deleted on the host, folders with everything in them. This cannot be undone.")
                        } else {
                            tr("Everything selected is deleted on this computer, folders with everything in them, not moved to the trash.")
                        },
                    ),
                };
                ui.label(RichText::new(title).family(theme::bold()).size(18.0));
                ui.label(RichText::new(text).color(theme::TEXT_DIM));
                if items.len() > 1 {
                    // what goes, the first few by name
                    ui.add_space(4.0);
                    const SHOWN: usize = 5;
                    for item in items.iter().take(SHOWN) {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                            icons::paint(ui.painter(), r, if item.is_dir { Icon::Folder } else { Icon::File }, if item.is_dir { FOLDER_BLUE } else { theme::TEXT_DIM });
                            ui.label(RichText::new(&item.name).size(13.0));
                        });
                    }
                    if items.len() > SHOWN {
                        ui.label(RichText::new(crate::trf!("and {va} more", va = items.len() - SHOWN)).size(13.0).color(theme::TEXT_DIM));
                    }
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if widgets::danger(ui, tr("Delete")).clicked() {
                        if remote {
                            for item in &items {
                                let path = sftp::join_remote(&self.sftp.remote_path, &item.name);
                                self.sftp.send(SftpCmd::Remove { path, is_dir: item.is_dir });
                            }
                            self.sftp.remote_sel.clear();
                        } else {
                            let names: Vec<String> = items.iter().map(|i| i.name.clone()).collect();
                            self.delete_local(&names);
                        }
                        keep = false;
                    }
                    if widgets::secondary(ui, tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        keep = false;
                    }
                });
            });
            if keep {
                self.sftp.confirm_delete = Some((remote, items));
            }
        }
        if let Some((remote, mut name)) = self.sftp.new_folder.take() {
            let mut keep = true;
            anim::modal(ctx, egui::Id::unique("sftp-mkdir")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new(tr("New folder")).family(theme::bold()).size(18.0));
                let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
                r.request_focus();
                ui.horizontal(|ui| {
                    if widgets::primary(ui, tr("Create")).clicked() && !name.trim().is_empty() {
                        if remote {
                            self.sftp.send(SftpCmd::Mkdir(sftp::join_remote(&self.sftp.remote_path, name.trim())));
                        } else if let Some(dir) = self.sftp.local_path.clone() {
                            if let Err(e) = std::fs::create_dir_all(dir.join(name.trim())) {
                                self.toast_err(&crate::trf!("Cannot create {va}: {e}", va = name.trim(), e = e));
                            }
                        }
                        keep = false;
                    }
                    if widgets::secondary(ui, tr("Cancel")).clicked() {
                        keep = false;
                    }
                });
            });
            if keep {
                self.sftp.new_folder = Some((remote, name));
            } else if !remote {
                self.refresh_local();
            }
        }
    }
}

/// The height of the transfer list below the two panes.
const TRANSFERS_HEIGHT: f32 = 190.0;

/// What the right-click menus of one side need to know.
struct RowMenu {
    /// The host's side.
    remote: bool,
    /// There is somewhere to download to, or a connection to upload over.
    can_transfer: bool,
    /// What was cut or copied, as the paste item names it.
    clip: Option<String>,
}

/// The rows a right-click menu or a drag is for: the picked ones when the
/// row is one of them, else only that row.
fn targets(sel: &Selection, order: &[&str], name: &str) -> Vec<String> {
    if sel.contains(name) {
        sel.in_order(order)
    } else {
        vec![name.to_string()]
    }
}

/// The right-click menu of a file or folder: open, download (on the host's
/// side) or upload (here), rename, copy its path, show its folder (here),
/// delete. For several picked rows (`targets`): upload or download, cut,
/// copy, copy their paths and delete them all.
fn row_menu(r: &egui::Response, name: &str, is_dir: bool, menu: &RowMenu, targets: &[String], action: &mut Option<RowAction>) {
    r.context_menu(|ui| {
        widgets::menu_body(ui, 250.0);
        let key = |k: &str| format!("{}+{k}", tr("Ctrl"));
        let mut pick = |ui: &mut Ui, a: RowAction| {
            *action = Some(a);
            ui.close();
        };
        let several = targets.len() > 1;
        let all = || targets.to_vec();
        if !several {
            if widgets::menu_item(ui, if is_dir { Icon::Folder } else { Icon::File }, tr("Open"), tr("Double-click"), false).clicked() {
                pick(ui, RowAction::Open(name.to_string()));
            }
            if menu.remote && !is_dir && widgets::menu_item(ui, Icon::Pencil, tr("Edit in my editor"), "", false).clicked() {
                pick(ui, RowAction::Edit(name.to_string()));
            }
        }
        if menu.can_transfer {
            let n = targets.len();
            let (icon, label) = match (menu.remote, several) {
                (true, false) => (Icon::Download, tr("Download").to_string()),
                (false, false) => (Icon::Upload, tr("Upload").to_string()),
                (true, true) => (Icon::Download, crate::trf!("Download {va} items", va = n)),
                (false, true) => (Icon::Upload, crate::trf!("Upload {va} items", va = n)),
            };
            if widgets::menu_item(ui, icon, &label, "", false).clicked() {
                pick(ui, RowAction::Transfer(all()));
            }
        }
        widgets::menu_separator(ui);
        if widgets::menu_item(ui, Icon::Cut, tr("Cut"), &key("X"), false).clicked() {
            pick(ui, RowAction::Cut(all()));
        }
        if widgets::menu_item(ui, Icon::Copy, tr("Copy"), &key("C"), false).clicked() {
            pick(ui, RowAction::Copy(all()));
        }
        // into this folder
        if let Some(c) = menu.clip.as_deref().filter(|_| is_dir && !several) {
            if widgets::menu_item(ui, Icon::Paste, &crate::trf!("Paste {va} into it", va = c), "", false).clicked() {
                pick(ui, RowAction::Paste(Some(name.to_string())));
            }
        }
        widgets::menu_separator(ui);
        if !several && widgets::menu_item(ui, Icon::Pencil, tr("Rename"), "", false).clicked() {
            pick(ui, RowAction::Rename(name.to_string()));
        }
        if widgets::menu_item(ui, Icon::Link, if several { tr("Copy paths") } else { tr("Copy path") }, "", false).clicked() {
            pick(ui, RowAction::CopyPath(all()));
        }
        if !menu.remote && widgets::menu_item(ui, Icon::Folder, tr("Show in the file manager"), "", false).clicked() {
            pick(ui, RowAction::Reveal);
        }
        widgets::menu_separator(ui);
        let delete = if several { crate::trf!("Delete {va} items…", va = targets.len()) } else { tr("Delete…").to_string() };
        if widgets::menu_item(ui, Icon::Trash, &delete, tr("Del"), false).clicked() {
            pick(ui, RowAction::Delete(all()));
        }
    });
}

/// The right-click menu of the empty space below the files: paste into the
/// open folder, a new folder, refresh.
fn space_menu(r: &egui::Response, clip: Option<&str>, action: &mut Option<RowAction>) {
    r.context_menu(|ui| {
        widgets::menu_body(ui, 250.0);
        let mut pick = |ui: &mut Ui, a: RowAction| {
            *action = Some(a);
            ui.close();
        };
        if let Some(c) = clip {
            if widgets::menu_item(ui, Icon::Paste, &crate::trf!("Paste {va}", va = c), &format!("{}+V", tr("Ctrl")), false).clicked() {
                pick(ui, RowAction::Paste(None));
            }
            widgets::menu_separator(ui);
        }
        if widgets::menu_item(ui, Icon::Plus, tr("New folder"), "", false).clicked() {
            pick(ui, RowAction::NewFolder);
        }
        if widgets::menu_item(ui, Icon::Refresh, tr("Refresh"), "", false).clicked() {
            pick(ui, RowAction::Refresh);
        }
    });
}

/// Copies a file or folder with everything in it (links stay links).
fn copy_local(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    #[cfg(unix)]
    if meta.file_type().is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(src)?, dst);
    }
    if meta.is_dir() {
        std::fs::create_dir(dst)?;
        for e in std::fs::read_dir(src)? {
            let e = e?;
            copy_local(&e.path(), &dst.join(e.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(src, dst).map(|_| ())
    }
}

/// Moves a file or folder; onto another drive by copying it and deleting
/// the original. Nothing already there is replaced.
fn move_local(src: &Path, dst: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(dst).is_ok() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, tr("something with that name is there already")));
    }
    if std::fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_local(src, dst)?;
    if src.is_dir() {
        std::fs::remove_dir_all(src)
    } else {
        std::fs::remove_file(src)
    }
}

/// A name in `dir` that is not taken: `name`, else "name (copy)" …
fn free_local_name(dir: &Path, name: &str, copy_word: &str) -> PathBuf {
    (0..1000)
        .map(|n| dir.join(sftp::copy_name(name, copy_word, n)))
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .unwrap_or_else(|| dir.join(sftp::copy_name(name, copy_word, 1000)))
}

/// One transfer: an arrow in a circle (blue while it runs, green when done,
/// red when it failed), its name, where it goes and how far it got.
/// Returns whether its stop button was clicked (while it runs).
/// A length of time for people: "0:42", "12:05", "1:02:03".
fn clock_text(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// How long a transfer has been going, how fast, and how long it still needs; once it is over,
/// how long it took.
fn timing_text(t: &Transfer, elapsed: f64) -> Option<String> {
    let rate = if elapsed >= 1.0 && t.done > 0 { Some(t.done as f64 / elapsed) } else { None };
    let speed = rate.map(|r| format!("{}/s", widgets::bytes(r as u64)));
    if t.finished {
        if t.error.is_some() || elapsed < 0.5 {
            return None;
        }
        let took = crate::trf!("took {va}", va = clock_text(elapsed));
        return Some(match speed {
            Some(s) => format!("{took} · {s}"),
            None => took,
        });
    }
    let mut parts = vec![clock_text(elapsed)];
    if let Some(s) = speed {
        parts.push(s);
    }
    if let (Some(r), true) = (rate, t.total > t.done) {
        parts.push(crate::trf!("{va} left", va = clock_text((t.total - t.done) as f64 / r)));
    }
    Some(parts.join(" · "))
}

fn transfer_row(ui: &mut Ui, t: &Transfer, elapsed: f64) -> bool {
    use egui::{pos2, Align2, FontId, Rect};
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), egui::Sense::hover());
    // stopping: asked for, until the transfer has stopped
    let stopping = !t.finished && t.cancel.as_ref().is_some_and(|c| c.is_cancelled());
    let stop = (!t.finished && !stopping).then(|| {
        let r = Rect::from_center_size(pos2(rect.right() - 20.0, rect.center().y), vec2(26.0, 26.0));
        ui.interact(r, ui.scope_id().with(("stop-transfer", t.id)), egui::Sense::click())
    });
    let p = ui.painter();
    p.rect_filled(rect, 8.0, theme::CARD);
    let color = match (&t.error, t.finished) {
        _ if t.cancelled() || stopping => theme::TEXT_DIM,
        (Some(_), _) => theme::ERROR,
        (None, true) => theme::OK,
        (None, false) => theme::ACCENT,
    };
    let c = pos2(rect.left() + 22.0, rect.center().y);
    p.circle_filled(c, 13.0, color.gamma_multiply(0.22));
    icons::paint(p, Rect::from_center_size(c, vec2(13.0, 13.0)), if t.upload { Icon::Upload } else { Icon::Download }, color);
    let x = rect.left() + 44.0;
    let bar_w = 170.0_f32.min(rect.width() * 0.3);
    let text_right = rect.right() - bar_w - 70.0;
    let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(text_right, rect.bottom()));
    p.with_clip_rect(clip).text(pos2(x, rect.center().y - 1.0), Align2::LEFT_BOTTOM, &t.name, FontId::new(13.5, theme::bold()), theme::TEXT);
    let detail = match (&t.error, t.finished) {
        _ if stopping => tr("Stopping…").to_string(),
        _ if t.cancelled() => tr("Cancelled").to_string(),
        (Some(e), _) => crate::trf!("Failed: {e}", e = e),
        (None, true) => crate::trf!("Done · {va} → {vb}", va = widgets::bytes(t.done), vb = t.target),
        (None, false) if t.total > 0 => crate::trf!("{va} of {vb} → {vc}", va = widgets::bytes(t.done), vb = widgets::bytes(t.total), vc = t.target),
        (None, false) => crate::trf!("Starting… → {va}", va = t.target),
    };
    let detail_color = if t.error.is_some() && !t.cancelled() { theme::ERROR } else { theme::TEXT_DIM };
    p.with_clip_rect(clip).text(pos2(x, rect.center().y + 2.0), Align2::LEFT_TOP, detail, FontId::proportional(12.0), detail_color);
    // the bar and the share done, on the right
    let frac = if t.finished && t.error.is_none() {
        1.0
    } else if t.total > 0 {
        (t.done as f32 / t.total as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bar = Rect::from_min_size(pos2(rect.right() - bar_w - 92.0, rect.center().y - 8.0), vec2(bar_w, 6.0));
    p.rect_filled(bar, 3.0, theme::FIELD_BG);
    if frac > 0.0 {
        p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac, bar.height())), 3.0, color);
    }
    let end = pos2(rect.right() - 14.0, rect.center().y);
    if t.finished {
        let icon = if t.cancelled() {
            Icon::Close
        } else if t.error.is_some() {
            Icon::Warning
        } else {
            Icon::Check
        };
        icons::paint(p, Rect::from_center_size(end - vec2(6.0, 0.0), vec2(16.0, 16.0)), icon, color);
    } else {
        p.text(pos2(rect.right() - 44.0, rect.center().y - 5.0), Align2::RIGHT_CENTER, format!("{} %", (frac * 100.0).round() as u32), FontId::proportional(12.5), theme::TEXT);
    }
    // below the bar: how long it takes
    if let Some(text) = timing_text(t, elapsed) {
        p.text(pos2(bar.left(), bar.bottom() + 5.0), Align2::LEFT_TOP, text, FontId::proportional(11.5), theme::TEXT_DIM);
    }
    // the stop button: a cross that lights up red under the pointer
    let Some(stop) = stop else { return false };
    let h = anim::hover(ui.ctx(), stop.id, stop.hovered());
    if h > 0.0 {
        p.circle_filled(stop.rect.center(), 12.0, theme::ERROR.gamma_multiply(0.2 * h));
    }
    icons::paint(p, stop.rect.shrink(8.0), Icon::Close, anim::mix(theme::TEXT_DIM, theme::ERROR, h));
    stop.on_hover_text(tr("Cancel")).clicked()
}

/// Where the file table's columns start, as shares of its width:
/// Name, Date Modified, Size, Kind.
const COLUMNS: [f32; 4] = [0.0, 0.5, 0.76, 0.88];

fn column_x(rect: egui::Rect, i: usize) -> f32 {
    rect.left() + 8.0 + (rect.width() - 16.0) * COLUMNS[i]
}

/// The file table's header row; `with_box`: a box in front that picks all
/// rows or none (a dash in it while only some are picked). Returns whether
/// that box was clicked.
fn table_header(ui: &mut Ui, with_box: bool, sel: &Selection, order: &[&str]) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), egui::Sense::hover());
    for (i, t) in [tr("Name"), tr("Date Modified"), tr("Size"), tr("Kind")].iter().enumerate() {
        let x = if i == 0 { rect.left() + NAME_X } else { column_x(rect, i) };
        ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, *t, egui::FontId::new(12.5, theme::bold()), theme::TEXT_DIM);
    }
    ui.painter().hline(rect.x_range(), rect.bottom(), egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER));
    if !with_box || order.is_empty() {
        return false;
    }
    let all = order.iter().all(|n| sel.contains(n));
    let some = !all && order.iter().any(|n| sel.contains(n));
    let b = box_rect(rect);
    // `unique_id`: the two columns share their `scope_id`, so with that one
    // both boxes would be the same widget and a click would count for both
    let r = ui.interact(b.expand(5.0), ui.unique_id().with("sftp-pick-all"), egui::Sense::click());
    paint_box(ui.painter(), b, all, some, r.hovered());
    r.on_hover_text(tr("Select all")).clicked()
}

/// The header's box: all picked, or none.
fn toggle_all(sel: &mut Selection, order: &[&str]) {
    if !sel.is_empty() && order.iter().all(|n| sel.contains(n)) {
        sel.clear();
    } else {
        sel.select_all(order);
    }
}

/// "4 selected" beside a side's name, once more than one row is picked.
fn picked_label(ui: &mut Ui, n: usize) {
    if n > 1 {
        ui.add_space(4.0);
        ui.label(RichText::new(crate::trf!("{va} selected", va = n)).size(12.5).color(theme::TEXT_DIM));
    }
}

/// Where a row's text starts (the box and the icon come before it), and
/// where the header's "Name" stands (above the icons).
const NAME_X: f32 = 30.0;
const TEXT_X: f32 = 54.0;
const FOLDER_BLUE: Color32 = Color32::from_rgb(0x4f, 0x9c, 0xf9);

/// The box in front of a row (or of the header).
fn box_rect(row: egui::Rect) -> egui::Rect {
    egui::Rect::from_center_size(egui::pos2(row.left() + 15.0, row.center().y), vec2(14.0, 14.0))
}

/// A box: filled with a tick when on, a dash when only some are on.
fn paint_box(p: &egui::Painter, r: egui::Rect, on: bool, some: bool, hovered: bool) {
    if on || some {
        p.rect_filled(r, 3.5, if hovered { theme::ACCENT_HOVER } else { theme::ACCENT });
        if on {
            icons::paint(p, r.shrink(2.0), Icon::Check, Color32::WHITE);
        } else {
            p.hline(r.shrink(3.5).x_range(), r.center().y, egui::Stroke::new(1.8_f32, Color32::WHITE));
        }
    } else {
        let line = if hovered { theme::TEXT_DIM } else { theme::TEXT_FAINT };
        p.rect_stroke(r, 3.5, egui::Stroke::new(1.3_f32, line), egui::StrokeKind::Inside);
    }
}

/// While files are dragged, a list scrolls when the pointer is near its top
/// or bottom edge.
fn drag_autoscroll(ui: &mut Ui) {
    let Some(d) = sftp_select::sftp_drag(ui.ctx()) else { return };
    let view = ui.clip_rect();
    if !view.x_range().contains(d.pos.x) {
        return;
    }
    let edge = 36.0;
    let up = view.top() + edge - d.pos.y;
    let down = d.pos.y - (view.bottom() - edge);
    if up > 0.0 && up < edge * 2.0 {
        ui.scroll_with_delta(vec2(0.0, up.min(edge) * 0.25));
        ui.ctx().request_repaint();
    } else if down > 0.0 && down < edge * 2.0 {
        ui.scroll_with_delta(vec2(0.0, -down.min(edge) * 0.25));
        ui.ctx().request_repaint();
    }
}

/// What is dragged, beside the pointer (a little below and right of it, so
/// the outline where it lands stays in sight), and what happens when it is
/// let go there.
fn paint_drag_label(ctx: &egui::Context, d: &SftpDragNow, hint: &str) {
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("sftp-drag-label")));
    let (icon, color, title) = match d.drag.items.as_slice() {
        [one] if one.is_dir => (Icon::Folder, FOLDER_BLUE, one.name.clone()),
        [one] => (Icon::File, theme::TEXT_DIM, one.name.clone()),
        many => (Icon::File, theme::TEXT_DIM, crate::trf!("{va} items", va = many.len())),
    };
    let title = p.layout_no_wrap(title, egui::FontId::new(13.0, theme::bold()), theme::TEXT);
    let hint = (!hint.is_empty()).then(|| p.layout_no_wrap(hint.to_string(), egui::FontId::proportional(12.0), theme::TEXT_DIM));
    let text_w = title.size().x.max(hint.as_ref().map_or(0.0, |h| h.size().x));
    let size = vec2((44.0 + text_w + 14.0).min(380.0), if hint.is_some() { 48.0 } else { 32.0 });
    let rect = egui::Rect::from_min_size(d.pos + vec2(16.0, 12.0), size);
    // several: the edge of a second card shows behind
    if d.drag.items.len() > 1 {
        p.rect(rect.translate(vec2(4.0, 4.0)), 8.0, theme::CARD_HOVER, egui::Stroke::new(1.0_f32, theme::CARD_BORDER), egui::StrokeKind::Inside);
    }
    p.rect(rect, 8.0, theme::CARD, egui::Stroke::new(1.0_f32, theme::CARD_BORDER), egui::StrokeKind::Inside);
    let top = if hint.is_some() { rect.top() + 16.0 } else { rect.center().y };
    icons::paint(&p, egui::Rect::from_center_size(egui::pos2(rect.left() + 22.0, top), vec2(16.0, 16.0)), icon, color);
    let clip = p.with_clip_rect(rect.shrink(4.0));
    clip.galley(egui::pos2(rect.left() + 38.0, top - title.size().y / 2.0), title, theme::TEXT);
    if let Some(h) = hint {
        clip.galley(egui::pos2(rect.left() + 38.0, rect.top() + 32.0 - h.size().y / 2.0), h, theme::TEXT_DIM);
    }
}

/// What kind of file a name is ("folder", "PDF file", "file").
fn kind_of(name: &str, is_dir: bool) -> String {
    if is_dir {
        return crate::lang::tr("folder").into();
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 6 => crate::trf!("{va} file", va = ext.to_uppercase()),
        _ => crate::lang::tr("file").into(),
    }
}

/// How a row looks.
#[derive(Clone, Copy)]
struct RowLook {
    selected: bool,
    /// Cut (it moves when pasted) or being dragged.
    faded: bool,
    /// The box in front that picks it (not on the list of drives).
    with_box: bool,
}

/// One file or folder in a list. Returns its response and whether the
/// pointer is on its box (a click there picks it without the others).
fn file_row(ui: &mut Ui, name: &str, is_dir: bool, size: u64, modified: Option<i64>, look: RowLook) -> (egui::Response, bool) {
    let w = ui.available_width();
    let (rect, r) = ui.allocate_exact_size(vec2(w, 28.0), egui::Sense::click_and_drag());
    let mut p = ui.painter().clone();
    if look.faded {
        p.multiply_opacity(0.45);
    }
    let p = &p;
    if look.selected {
        p.rect_filled(rect, 5.0, theme::SELECTED);
    } else {
        let fill = anim::hover_fill(ui, &r, Color32::TRANSPARENT, theme::CARD);
        if fill.a() > 0 {
            p.rect_filled(rect, 5.0, fill);
        }
    }
    let b = box_rect(rect);
    let on_box = look.with_box && r.interact_pointer_pos().or(r.hover_pos()).is_some_and(|pos| b.expand(5.0).contains(pos));
    if look.with_box {
        paint_box(p, b, look.selected, false, on_box);
    }
    let ir = egui::Rect::from_center_size(egui::pos2(rect.left() + NAME_X + 8.0, rect.center().y), vec2(16.0, 16.0));
    icons::paint(p, ir, if is_dir { Icon::Folder } else { Icon::File }, if is_dir { FOLDER_BLUE } else { theme::TEXT_DIM });
    let font = egui::FontId::proportional(13.0);
    let name_clip = egui::Rect::from_min_max(rect.min, egui::pos2(column_x(rect, 1) - 10.0, rect.bottom()));
    p.with_clip_rect(name_clip).text(egui::pos2(rect.left() + TEXT_X, rect.center().y), egui::Align2::LEFT_CENTER, name, font.clone(), theme::TEXT);
    if let Some(m) = modified {
        p.text(egui::pos2(column_x(rect, 1), rect.center().y), egui::Align2::LEFT_CENTER, widgets::datetime(m), font.clone(), theme::TEXT_DIM);
    }
    let size_text = if is_dir { "--".to_string() } else { widgets::bytes(size) };
    p.text(egui::pos2(column_x(rect, 2), rect.center().y), egui::Align2::LEFT_CENTER, size_text, font.clone(), theme::TEXT_DIM);
    let kind_clip = egui::Rect::from_min_max(egui::pos2(column_x(rect, 3), rect.top()), rect.max);
    p.with_clip_rect(kind_clip).text(egui::pos2(column_x(rect, 3), rect.center().y), egui::Align2::LEFT_CENTER, kind_of(name, is_dir), font, theme::TEXT_DIM);
    (r, on_box)
}

#[cfg(test)]
mod header_tests {
    use super::*;

    /// The two sides stand beside each other: the box above one list must not
    /// pick everything on the other side as well.
    #[test]
    fn select_all_stays_on_its_own_side() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx, crate::settings::TERMINAL_FONTS[0]);
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(900.0, 600.0));
        let sel = Selection::default();
        let mut boxes = [egui::Pos2::ZERO; 2];
        let mut frame = |events: Vec<egui::Event>| {
            let mut clicked = [false; 2];
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.columns(2, |cols| {
                        for (i, col) in cols.iter_mut().enumerate() {
                            let top = col.cursor().min;
                            boxes[i] = box_rect(egui::Rect::from_min_size(top, vec2(col.available_width(), 28.0))).center();
                            clicked[i] |= table_header(col, true, &sel, &["a", "b"]);
                        }
                    });
                });
            })
            .textures_delta
            .clear();
            (clicked, boxes)
        };
        let (_, boxes) = frame(vec![]);
        for side in 0..2 {
            let pos = boxes[side];
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(vec![egui::Event::PointerMoved(pos)]);
            let (down, _) = frame(vec![button(true)]);
            let (up, _) = frame(vec![button(false)]);
            let clicked = [down[0] || up[0], down[1] || up[1]];
            assert_eq!(clicked, [side == 0, side == 1], "clicked the box of side {side}");
        }
    }
}

#[cfg(test)]
mod clipboard_tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("shellport-clip-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_copy_gets_a_free_name_next_to_the_original() {
        let d = scratch("copy");
        std::fs::write(d.join("notes.txt"), b"hi").unwrap();
        let first = free_local_name(&d, "notes.txt", "copy");
        assert_eq!(first, d.join("notes (copy).txt"));
        copy_local(&d.join("notes.txt"), &first).unwrap();
        assert_eq!(free_local_name(&d, "notes.txt", "copy"), d.join("notes (copy 2).txt"));
        assert_eq!(std::fs::read(&first).unwrap(), b"hi");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn folders_are_copied_and_moved_with_everything_in_them() {
        let d = scratch("tree");
        std::fs::create_dir_all(d.join("src").join("inner")).unwrap();
        std::fs::write(d.join("src").join("inner").join("a.txt"), b"a").unwrap();
        copy_local(&d.join("src"), &d.join("copy")).unwrap();
        assert_eq!(std::fs::read(d.join("copy").join("inner").join("a.txt")).unwrap(), b"a");
        std::fs::create_dir(d.join("target")).unwrap();
        move_local(&d.join("src"), &d.join("target").join("src")).unwrap();
        assert!(!d.join("src").exists());
        assert_eq!(std::fs::read(d.join("target").join("src").join("inner").join("a.txt")).unwrap(), b"a");
        // nothing already there is replaced
        assert!(move_local(&d.join("copy"), &d.join("target").join("src")).is_err());
        assert!(d.join("copy").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}

