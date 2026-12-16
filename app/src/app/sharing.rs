//! Console sharing: starting a share, joining one, and the bar above a
//! shared terminal.

use super::*;
use crate::i18n::tr;

impl ShellportApp {
    /// The server sharing goes through: the signed-in account's, else the
    /// one typed under Account & Sync.
    pub fn share_server(&self) -> Option<String> {
        let s = match &self.sync.account {
            Some(a) if !a.server.trim().is_empty() => a.server.clone(),
            _ => self.settings.sync_server.clone(),
        };
        (!s.trim().is_empty()).then(|| s.trim().to_string())
    }

    /// Starts sharing a terminal tab: the server makes a session and the tab
    /// shows the code to hand to the helper.
    pub fn start_sharing(&mut self, tab_id: u64) {
        // signed in to a Shellport server: it passes the messages on (only an account can start a
        // session there, so strangers cannot use it as a relay; helpers joining need none).
        // Without one, this PC passes them on itself and the link names this PC.
        let via_server = self.share_server().zip(self.sync.account.as_ref().map(|a| a.token.clone()));
        let invalid = self.settings.allow_invalid_certs;
        let ctx = self.ctx.clone();
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        if tab.share.is_some() || tab.joined.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = tab.handle.clone();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let how = if via_server.is_some() { "through the server" } else { "from this PC" };
            // through the server when it answers, otherwise this PC passes the session on itself
            let r = crate::share::start_host_auto(via_server, invalid, &handle, ctx.clone());
            // what happened is kept in the log, so a failed start can be looked at afterwards
            match &r {
                Ok(_) => crate::paths::log(&format!("share: started {how} after {:?}", started.elapsed())),
                Err(e) => crate::paths::log(&format!("share: could not start {how} after {:?}: {e}", started.elapsed())),
            }
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        tab.share = Some(ShareUi::Starting(rx));
    }

    /// The window for joining someone's shared terminal with their code.
    pub fn open_join_dialog(&mut self, code: Option<String>) {
        let server = self.share_server().unwrap_or_default();
        self.dialog = Some(Dialog::JoinShare { code: code.unwrap_or_default(), server, error: None });
    }

    /// Opens a tab with someone else's shared terminal.
    pub fn join_shared(&mut self, code: &str, server: &str) -> Result<(), String> {
        if server.trim().is_empty() {
            return Err(tr("Type the address of the Shellport server the session was shared on.").into());
        }
        let (handle, info) = crate::share::join(server, self.settings.allow_invalid_certs, code, self.settings.scrollback_lines, self.ctx.clone())?;
        let scheme = self.settings.color_scheme.clone();
        let id = self.push_tab(
            tr("Shared session").into(),
            TabSource::Shared { code: info.code.clone(), server: server.trim().to_string() },
            handle,
            None,
            scheme,
            BackspaceMode::Del,
            None,
        );
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            t.joined = Some(info);
        }
        Ok(())
    }

    /// Picks up a session the server has made, and notices when one ended.
    pub(super) fn poll_shares(&mut self) {
        let mut errors = Vec::new();
        for tab in &mut self.tabs {
            match tab.share.take() {
                Some(ShareUi::Starting(rx)) => match rx.try_recv() {
                    Ok(Ok(share)) => tab.share = Some(ShareUi::Active(share)),
                    Ok(Err(e)) => errors.push(e),
                    Err(std::sync::mpsc::TryRecvError::Empty) => tab.share = Some(ShareUi::Starting(rx)),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => errors.push(tr("Sharing could not start.").into()),
                },
                Some(ShareUi::Active(share)) => {
                    let ended = share.ended.locked().clone();
                    match ended {
                        Some(e) => errors.push(e),
                        None => tab.share = Some(ShareUi::Active(share)),
                    }
                }
                None => {}
            }
        }
        for e in errors {
            crate::paths::log(&format!("share: {e}"));
            if e == crate::share::SERVER_TOO_OLD {
                self.dialog = Some(Dialog::ServerUpdate {
                    text: tr("Your Shellport server is an older version that cannot pass shared sessions on yet. Shellport can update it for you on the host it runs on; your accounts, data, invite code and port stay as they are.").into(),
                });
            } else {
                self.toast_err(&e);
            }
        }
    }
}

/// What the person did in the sharing bar above a terminal.
pub(super) enum BarAction {
    None,
    StopSharing,
    Copied,
    CopiedLink,
    Leave,
}

/// The bar above a shared terminal, in the terminal's own colours: on the
/// sharing side the code to hand out and whether the helper may type, on the
/// helper's side what they can do.
pub(super) fn share_bar(ui: &mut egui::Ui, tab: &TermTab, scheme: &crate::settings::ColorScheme) -> BarAction {
    use std::sync::atomic::Ordering;
    let mut action = BarAction::None;
    let rgb = |v: [u8; 3]| Color32::from_rgb(v[0], v[1], v[2]);
    let (bg, ui_col, fg) = (rgb(scheme.background), rgb(scheme.ui), rgb(scheme.foreground));
    let time = ui.input(|i| i.time);
    let dot = |ui: &mut egui::Ui, color: Color32, pulse: bool| {
        let (r, _) = ui.allocate_exact_size(vec2(10.0, 22.0), Sense::hover());
        let a = if pulse { 0.45 + 0.55 * ((time * 3.0).sin() as f32).abs() } else { 1.0 };
        ui.painter().circle_filled(r.center(), 4.5, color.linear_multiply(a));
        if pulse {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
        }
    };
    egui::Frame::new()
        .fill(mix(bg, ui_col, 0.10))
        .inner_margin(egui::Margin::symmetric(14, 7))
        .show(ui, |ui| {
            let full = ui.available_width();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let left = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true);
                ui.allocate_ui_with_layout(vec2((full - 150.0).max(220.0), 26.0), left, |ui| {
                    ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                    match (&tab.share, &tab.joined) {
                        (Some(ShareUi::Starting(_)), _) => {
                            dot(ui, theme::WARN, true);
                            ui.label(RichText::new(tr("Starting to share this session…")).color(fg));
                        }
                        (Some(ShareUi::Active(s)), _) => {
                            let joined = s.helper_joined.load(Ordering::SeqCst);
                            dot(ui, if joined { theme::OK } else { theme::WARN }, !joined);
                            ui.label(RichText::new("Sharing this session").family(theme::bold()).color(fg));
                            let note = if joined {
                                "Your helper is connected."
                            } else if s.standalone {
                                "Give your helper this link (this PC passes the session on):"
                            } else if s.web {
                                "Give your helper this code, or a link that opens in any browser:"
                            } else {
                                "Give your helper this code:"
                            };
                            ui.label(RichText::new(note).color(ui_col));
                            if !s.standalone {
                                let code = egui::Button::new(RichText::new(&s.code).font(FontId::monospace(15.0)).color(fg))
                                    .fill(mix(bg, ui_col, 0.22))
                                    .corner_radius(6)
                                    .min_size(vec2(0.0, 26.0));
                                let copy = ui.add(code).on_hover_text("Copy the code").clicked();
                                let copy_button = egui::Button::new(RichText::new("Copy").color(fg)).fill(mix(bg, ui_col, 0.16)).corner_radius(6).min_size(vec2(0.0, 26.0));
                                if copy || ui.add(copy_button).clicked() {
                                    ui.ctx().copy_text(s.code.clone());
                                    action = BarAction::Copied;
                                }
                            }
                            // the link also names the server, so a helper who is signed in to another
                            // server (or none) can join, for instance over a VPN into this network
                            let link_button = egui::Button::new(RichText::new("Copy link").color(fg)).fill(mix(bg, ui_col, if s.standalone { 0.28 } else { 0.16 })).corner_radius(6).min_size(vec2(0.0, 26.0));
                            if ui
                                .add(link_button)
                                .on_hover_text("A link with the code and the server address. It opens in any browser (no Shellport needed), or your helper pastes it into Shellport. No account on your server is needed")
                                .clicked()
                            {
                                ui.ctx().copy_text(s.link.clone());
                                action = BarAction::CopiedLink;
                            }
                            let mut allow = s.allow_typing.load(Ordering::SeqCst);
                            if ui
                                .checkbox(&mut allow, RichText::new(tr("Helper may type")).color(fg))
                                .on_hover_text(tr("Off: your helper only watches"))
                                .changed()
                            {
                                s.set_allow_typing(allow);
                            }
                        }
                        (None, Some(j)) => {
                            let typing = j.typing.load(Ordering::SeqCst);
                            let (color, pulse, note) = match tab.handle.status() {
                                TermStatus::Connecting(_) => (theme::WARN, true, tr("Joining…")),
                                TermStatus::Connected => match typing {
                                    crate::share::TYPING_ALLOWED => (theme::OK, false, tr("You can type in this terminal.")),
                                    crate::share::TYPING_DENIED => (theme::WARN, false, tr("Watching only: typing has not been allowed.")),
                                    _ => (theme::OK, false, tr("Connected.")),
                                },
                                _ => (theme::TEXT_DIM, false, tr("Not connected.")),
                            };
                            dot(ui, color, pulse);
                            ui.label(RichText::new(tr("Shared session")).family(theme::bold()).color(fg));
                            ui.label(RichText::new(note).color(ui_col));
                        }
                        _ => {}
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let clicked = match (&tab.share, &tab.joined) {
                        (Some(_), _) => widgets::danger(ui, tr("Stop sharing")).clicked().then_some(BarAction::StopSharing),
                        (None, Some(_)) => widgets::secondary(ui, tr("Leave")).clicked().then_some(BarAction::Leave),
                        _ => None,
                    };
                    if let Some(a) = clicked {
                        action = a;
                    }
                });
            });
        });
    action
}
