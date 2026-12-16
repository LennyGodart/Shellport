//! The lock screen: asks for the app password at start and after the idle
//! time, and covers everything until it is right.

use egui::{pos2, vec2, Align2, Color32, FontId, RichText};

use crate::app::ShellportApp;
use crate::store::Vault;
use crate::ui::icons::{self, Icon};
use crate::ui::theme;

pub struct LockUi {
    pub password: String,
    pub error: Option<String>,
    pub failures: u32,
    /// Wrong passwords make the next try wait: 2, 4, 8 … at most 30 seconds.
    pub retry_at: f64,
    /// Locked at start: the vault is still closed and opens with the password.
    pub startup: bool,
    pub focus: bool,
    /// Windows Hello is asking (the answer arrives here).
    pub hello_rx: Option<std::sync::mpsc::Receiver<bool>>,
    pub hello_tried: bool,
}

impl LockUi {
    pub fn new(startup: bool) -> LockUi {
        LockUi { password: String::new(), error: None, failures: 0, retry_at: 0.0, startup, focus: true, hello_rx: None, hello_tried: false }
    }
}

/// Whether Windows Hello can unlock here (set up by the person, and the PC offers it).
fn hello_ready() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::lock::hello_enabled() && *AVAILABLE.get_or_init(crate::hello::available)
}

impl ShellportApp {
    /// Locks the app now (when an app password is set).
    pub fn lock_now(&mut self) {
        self.lock_with(false);
    }

    /// The lock after the idle time. The next start asks again, like with "Lock now", but an agent
    /// that the person allowed to go on after Shellport closes keeps its access: they unlocked once
    /// and can still end it by locking Shellport themselves or by restarting the PC.
    fn lock_idle(&mut self) {
        let keep = self.settings.agent_access && self.settings.agent_after_close && self.agent_shared;
        self.lock_with(keep);
    }

    fn lock_with(&mut self, keep_agent: bool) {
        if crate::lock::is_set() && self.lock.is_none() {
            if keep_agent {
                crate::lock::forget_session_only();
            } else {
                // locked on purpose: the next start asks again, too
                crate::lock::forget_session();
            }
            self.agent_keep_locked = keep_agent;
            self.lock = Some(LockUi::new(false));
        }
    }

    /// While the app is open and unlocked, and "Allow AI agents" is on, the
    /// AI agent program (`--mcp`, a separate process) may use the vault: the
    /// key is handed over and renewed every few seconds. Locking, switching
    /// agents off or closing the app takes it away at once; after a crash it
    /// expires by itself. When the person allowed agents to go on after the
    /// app is closed, the key instead holds until the PC is restarted or the
    /// app is locked on purpose.
    pub fn serve_agent_access(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        let want = self.app_password_set && self.lock.is_none() && self.settings.agent_access;
        let beyond = self.settings.agent_after_close;
        let now = self.now();
        if want {
            self.agent_keep_locked = false;
            if !self.agent_shared || now - self.agent_shared_at > 20.0 || self.agent_shared_beyond != beyond {
                if let Some(key) = self.vault.local_key() {
                    if crate::lock::share_with_agent(&key, beyond).is_ok() {
                        self.agent_shared = true;
                        self.agent_shared_at = now;
                        self.agent_shared_beyond = beyond;
                    }
                }
            }
        } else if self.agent_shared && self.agent_keep_locked {
            // locked by the idle time while agents may go on: the key stays until the PC restarts
        } else if self.agent_shared {
            crate::lock::stop_sharing_with_agent();
            self.agent_shared = false;
        } else if !(beyond && self.settings.agent_access) {
            // once per start: a key left behind by a crash goes away (one that was allowed to go on
            // after the app closed stays, it belongs to the person's earlier unlock)
            static CLEANED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !CLEANED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                crate::lock::stop_sharing_with_agent();
            }
        }
    }

    /// The app closes: the agent loses the key at once, unless the person allowed agents to go on
    /// after closing and unlocked Shellport since the PC started (then it stays until the restart).
    pub fn hand_over_on_exit(&mut self) {
        let beyond = self.app_password_set && self.settings.agent_access && self.settings.agent_after_close && self.screenshot.is_none();
        if beyond && self.lock.is_none() {
            if let Some(key) = self.vault.local_key() {
                if crate::lock::share_with_agent(&key, true).is_ok() {
                    return;
                }
            }
        } else if beyond && self.lock.as_ref().is_some_and(|l| l.startup) {
            // opened and closed again without unlocking: what an earlier unlock handed over stays
            return;
        }
        crate::lock::stop_sharing_with_agent();
    }

    /// Notes that the person is using the app, and locks after the idle time.
    pub fn track_activity(&mut self, ctx: &egui::Context) {
        let now = self.now();
        let active = ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down() || i.smooth_scroll_delta != egui::Vec2::ZERO || i.events.iter().any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::PointerButton { .. })));
        if active || self.lock.is_some() {
            self.last_activity = now;
        }
        let minutes = self.settings.auto_lock_minutes;
        if minutes > 0 && self.lock.is_none() && now - self.last_activity > minutes as f64 * 60.0 {
            self.lock_idle();
        }
    }

    /// The key is right (typed password or Windows Hello): opens the vault when
    /// it was still closed, and lifts the lock.
    fn complete_unlock(&mut self, key: [u8; crate::crypto::KEY_LEN]) {
        let now = self.now();
        let startup = self.lock.as_ref().is_some_and(|l| l.startup);
        if startup {
            match Vault::open_with_key(key) {
                Ok(v) => {
                    self.vault = v;
                    crate::secure::set_master(Some(key));
                    // the saved sign-in could not be read before
                    if self.sync.account.is_none() {
                        if let Some(acc) = crate::sync::Account::load() {
                            self.sync.form_email = acc.email.clone();
                            self.sync.worker.send(crate::sync::Job::SetAccount(Some(acc.clone())));
                            self.sync.account = Some(acc);
                        }
                    }
                    self.sync.want_sync = self.sync.account.is_some();
                }
                Err(e) => {
                    if let Some(l) = self.lock.as_mut() {
                        l.error = Some(format!("The vault could not be opened: {e}"));
                    }
                    return;
                }
            }
        }
        // asked only after a PC restart: remember it until then
        if self.settings.unlock_mode == "restart" {
            crate::lock::remember_session(&key);
        }
        self.lock = None;
        self.last_activity = now;
    }

    /// Asks Windows Hello (once, and again on the button).
    fn start_hello(&mut self) {
        let Some(lock) = self.lock.as_mut() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::hello::verify("Unlock Shellport"));
            ctx.request_repaint();
        });
        lock.hello_rx = Some(rx);
        lock.hello_tried = true;
    }

    fn try_unlock(&mut self) {
        let now = self.now();
        let Some(lock) = self.lock.as_mut() else { return };
        if now < lock.retry_at || lock.password.is_empty() {
            return;
        }
        let password = std::mem::take(&mut lock.password);
        match crate::lock::unlock(&password) {
            Ok(key) => self.complete_unlock(key),
            Err(crate::lock::Failure::Wrong) => {
                lock.failures += 1;
                let wait = (1u64 << lock.failures.min(5)).min(30) as f64;
                lock.retry_at = now + wait;
                lock.error = Some(crate::lang::tr("That is not the app password.").into());
            }
            Err(crate::lock::Failure::Other(e)) => lock.error = Some(format!("Could not check the password: {e}")),
        }
    }

    pub fn lock_screen(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        self.lock_bar(ui);
        let now = self.now();
        let mut submit = false;
        let (mut start_hello, mut hello_ok) = (false, false);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::MAIN_BG)).show(ui, |ui| {
            let rect = ui.max_rect();
            let center = pos2(rect.center().x, rect.center().y - 40.0);
            // the badge
            let badge = egui::Rect::from_center_size(pos2(center.x, center.y - 120.0), vec2(72.0, 72.0));
            ui.painter().rect_filled(badge, 20.0, theme::ACCENT.linear_multiply(0.22));
            icons::paint(ui.painter(), egui::Rect::from_center_size(badge.center(), vec2(34.0, 34.0)), Icon::Lock, theme::ACCENT_HOVER);
            ui.painter().text(pos2(center.x, center.y - 54.0), Align2::CENTER_CENTER, crate::lang::tr("Shellport is locked"), FontId::new(24.0, theme::bold()), theme::TEXT);
            ui.painter().text(pos2(center.x, center.y - 24.0), Align2::CENTER_CENTER, crate::lang::tr("Enter your app password to continue."), FontId::proportional(14.5), theme::TEXT_DIM);

            let field_rect = egui::Rect::from_center_size(pos2(center.x, center.y + 20.0), vec2(320.0, 40.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field_rect).layout(egui::Layout::top_down(egui::Align::Min)));
            if let Some(lock) = self.lock.as_mut() {
                let r = child.add_sized(
                    vec2(320.0, 40.0),
                    egui::TextEdit::singleline(&mut lock.password).password(true).hint_text(crate::lang::tr("App password")).margin(vec2(12.0, 10.0)),
                );
                if lock.focus {
                    r.request_focus();
                    lock.focus = false;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                    lock.focus = true;
                }
                let wait = (lock.retry_at - now).max(0.0);
                let btn_rect = egui::Rect::from_center_size(pos2(center.x, center.y + 78.0), vec2(320.0, 38.0));
                let mut b = ui.new_child(egui::UiBuilder::new().max_rect(btn_rect));
                let label = if wait > 0.0 { format!("Try again in {} s", wait.ceil() as u32) } else { crate::lang::tr("Unlock").to_string() };
                let button = egui::Button::new(RichText::new(label).color(Color32::WHITE).family(theme::bold())).fill(theme::ACCENT).corner_radius(8).min_size(vec2(320.0, 38.0));
                if b.add_enabled(wait <= 0.0, button).clicked() {
                    submit = true;
                    lock.focus = true;
                }
                if let Some(e) = &lock.error {
                    ui.painter().text(pos2(center.x, center.y + 118.0), Align2::CENTER_CENTER, e, FontId::proportional(13.5), theme::ERROR);
                }
                if wait > 0.0 {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                }
                // Windows Hello: a button below, and it asks by itself once
                if hello_ready() {
                    let hello_rect = egui::Rect::from_center_size(pos2(center.x, center.y + 160.0), vec2(320.0, 34.0));
                    let mut h = ui.new_child(egui::UiBuilder::new().max_rect(hello_rect));
                    let asking = lock.hello_rx.is_some();
                    let label = if asking { "Waiting for Windows Hello…" } else { "Unlock with Windows Hello" };
                    let b = egui::Button::new(RichText::new(label).color(theme::TEXT)).fill(theme::BUTTON).corner_radius(8).min_size(vec2(320.0, 34.0));
                    if h.add_enabled(!asking, b).clicked() {
                        start_hello = true;
                    }
                    if !lock.hello_tried && !asking {
                        start_hello = true;
                    }
                }
                if let Some(rx) = &lock.hello_rx {
                    if let Ok(ok) = rx.try_recv() {
                        lock.hello_rx = None;
                        if ok {
                            hello_ok = true;
                        } else {
                            lock.error = Some("Windows Hello did not confirm. Type the app password instead.".into());
                        }
                    }
                }
            }
        });
        if start_hello {
            self.start_hello();
        }
        if hello_ok {
            if let Some(key) = crate::lock::hello_key() {
                self.complete_unlock(key);
                return;
            } else if let Some(l) = self.lock.as_mut() {
                l.error = Some("Windows Hello could not open the vault. Type the app password instead.".into());
            }
        }
        if submit {
            self.try_unlock();
        }
    }
}
