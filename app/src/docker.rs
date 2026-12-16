//! A look at the Docker containers of a host, over SSH: which ones run, start, stop and
//! restart them, read their last log lines. Nothing is installed on the host: Shellport
//! runs `docker` commands there, as the signed-in user (or with sudo when ticked).

use std::sync::mpsc::Receiver;

use egui::{vec2, Color32, RichText};

use crate::app::ShellportApp;
use crate::model::*;
use crate::ssh::{self, ConnectPlan, UiBridge};
use crate::ui::{theme, widgets};

#[derive(Clone, Debug, PartialEq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    /// running, exited, paused, restarting, created, dead
    pub state: String,
    /// "Up 3 hours (healthy)", "Exited (0) 2 days ago"
    pub status: String,
}

/// What is asked of the host.
#[derive(Clone, Debug, PartialEq)]
pub enum DockerOp {
    List,
    Act { verb: String, name: String },
    Logs { name: String },
}

pub enum DockerMsg {
    Containers(Result<Vec<Container>, String>),
    Acted { verb: String, name: String, result: Result<(), String> },
    Logs { name: String, result: Result<String, String> },
}

/// The open Docker window.
pub struct DockerPanel {
    pub host_id: Id,
    pub label: String,
    pub containers: Vec<Container>,
    pub busy: bool,
    pub message: Option<(String, bool)>,
    pub use_sudo: bool,
    /// The log being read: container and text.
    pub log: Option<(String, String)>,
    /// A stop or restart waiting for the second click: (container, verb).
    pub confirm: Option<(String, String)>,
    pub loaded: bool,
    rx: Option<Receiver<DockerMsg>>,
}

/// A container id or name as Docker allows them (so it can go into a command safely).
pub fn valid_container_ref(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) && !s.starts_with('-')
}

/// The command line for an operation. `sudo`: none, with a password on stdin (`-S`), or passwordless (`-n`).
pub fn docker_command(op: &DockerOp, sudo: Option<bool>) -> Option<String> {
    let pre = match sudo {
        None => "",
        Some(true) => "sudo -S -p '' ",
        Some(false) => "sudo -n ",
    };
    Some(match op {
        DockerOp::List => {
            let fmt = "{{.ID}}|{{.Names}}|{{.Image}}|{{.State}}|{{.Status}}";
            format!("{pre}docker ps -a --format '{fmt}' 2>&1")
        }
        DockerOp::Act { verb, name } => {
            if !matches!(verb.as_str(), "start" | "stop" | "restart") || !valid_container_ref(name) {
                return None;
            }
            format!("{pre}docker {verb} '{name}' 2>&1")
        }
        DockerOp::Logs { name } => return logs_command(name, 200, sudo),
    })
}

/// The command line for reading the last `lines` log lines of a container.
pub fn logs_command(name: &str, lines: u32, sudo: Option<bool>) -> Option<String> {
    if !valid_container_ref(name) {
        return None;
    }
    let pre = match sudo {
        None => "",
        Some(true) => "sudo -S -p '' ",
        Some(false) => "sudo -n ",
    };
    Some(format!("{pre}docker logs --tail {lines} '{name}' 2>&1"))
}

/// Reads the output of `docker ps`; anything else is the error Docker printed.
pub fn parse_ps(output: &str) -> Result<Vec<Container>, String> {
    let mut out = Vec::new();
    let mut other = Vec::new();
    for line in output.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.splitn(5, '|').collect();
        if f.len() == 5 && valid_container_ref(f[0]) {
            out.push(Container { id: f[0].to_string(), name: f[1].to_string(), image: f[2].to_string(), state: f[3].to_string(), status: f[4].to_string() });
        } else {
            other.push(line);
        }
    }
    if out.is_empty() && !other.is_empty() {
        return Err(friendly_error(&other.join("\n")));
    }
    out.sort_by(|a, b| (a.state != "running", a.name.to_lowercase()).cmp(&(b.state != "running", b.name.to_lowercase())));
    Ok(out)
}

/// What Docker said, in plainer words where that helps.
pub fn friendly_error(text: &str) -> String {
    let t = text.to_lowercase();
    if t.contains("permission denied") && t.contains("docker.sock") {
        "The signed-in user may not use Docker. Tick \"Use sudo\", or add the user to the docker group on the host.".into()
    } else if t.contains("command not found") || t.contains("not found") && t.contains("docker") {
        "Docker is not installed on this host (or not in the path).".into()
    } else if t.contains("password is required") || t.contains("a terminal is required") {
        "sudo needs a password and none is saved for this host. Save it in the host's settings, or use the docker group.".into()
    } else if t.contains("cannot connect to the docker daemon") {
        "The Docker service is not running on this host.".into()
    } else {
        text.trim().chars().take(400).collect()
    }
}

async fn run_op(plan: ConnectPlan, bridge: UiBridge, op: DockerOp, use_sudo: bool) -> DockerMsg {
    let password = plan.target.password.clone().filter(|p| !p.is_empty());
    let sudo = use_sudo.then(|| password.is_some());
    let fail = |op: &DockerOp, e: String| match op {
        DockerOp::List => DockerMsg::Containers(Err(e)),
        DockerOp::Act { verb, name } => DockerMsg::Acted { verb: verb.clone(), name: name.clone(), result: Err(e) },
        DockerOp::Logs { name } => DockerMsg::Logs { name: name.clone(), result: Err(e) },
    };
    let Some(cmd) = docker_command(&op, sudo) else { return fail(&op, "That is not a container name Docker allows.".into()) };
    let conn = match ssh::connect(&plan, &bridge, std::sync::Arc::new(|_| {})).await {
        Ok(c) => c,
        Err(e) => return fail(&op, e.0),
    };
    let stdin = if sudo == Some(true) { password.map(|p| format!("{p}\n").into_bytes()) } else { None };
    let r = crate::server_setup::run(&conn, &cmd, stdin.as_deref(), std::time::Duration::from_secs(60), |_| {}).await;
    conn.close().await;
    match (r, &op) {
        (Err(e), _) => fail(&op, e),
        (Ok((_, out)), DockerOp::List) => DockerMsg::Containers(parse_ps(&out)),
        (Ok((code, out)), DockerOp::Act { verb, name }) => DockerMsg::Acted { verb: verb.clone(), name: name.clone(), result: if code == 0 { Ok(()) } else { Err(friendly_error(&out)) } },
        (Ok((code, out)), DockerOp::Logs { name }) => DockerMsg::Logs { name: name.clone(), result: if code == 0 { Ok(out) } else { Err(friendly_error(&out)) } },
    }
}

impl DockerPanel {
    /// A window with sample containers, for screenshots.
    pub fn demo() -> Self {
        let c = |id: &str, name: &str, image: &str, state: &str, status: &str| Container { id: id.into(), name: name.into(), image: image.into(), state: state.into(), status: status.into() };
        DockerPanel {
            host_id: String::new(),
            label: "App node 1".into(),
            containers: vec![
                c("a1b2c3d4e5f6", "web", "nginx:1.27", "running", "Up 3 days (healthy)"),
                c("b2c3d4e5f6a1", "db", "postgres:16", "running", "Up 3 days"),
                c("c3d4e5f6a1b2", "cache", "redis:7", "running", "Up 9 hours"),
                c("d4e5f6a1b2c3", "backup-job", "alpine:3.20", "exited", "Exited (0) 2 days ago"),
            ],
            busy: false,
            message: Some(("web: restart done.".into(), false)),
            use_sudo: false,
            log: Some(("web".into(), "2026/11/18 08:02:11 [notice] 1#1: start worker processes
10.0.0.7 - - \"GET /health HTTP/1.1\" 200 2
10.0.0.7 - - \"GET /api/items HTTP/1.1\" 200 4182
".into())),
            confirm: None,
            loaded: true,
            rx: None,
        }
    }
}

impl ShellportApp {
    /// Opens the Docker window for a host and asks it for its containers.
    pub fn open_docker(&mut self, host_id: &str) {
        let Some(h) = self.vault.host(host_id) else { return };
        let label = h.display_label().to_string();
        self.docker = Some(DockerPanel { host_id: host_id.to_string(), label, containers: Vec::new(), busy: false, message: None, use_sudo: false, log: None, confirm: None, loaded: false, rx: None });
        self.docker_ask(DockerOp::List);
    }

    fn docker_ask(&mut self, op: DockerOp) {
        let Some(host_id) = self.docker.as_ref().map(|p| p.host_id.clone()) else { return };
        let Some(plan) = self.plan_for_host(&host_id) else { return };
        let (bridge, ctx, handle) = (self.bridge.clone(), self.ctx.clone(), self.rt.handle().clone());
        let Some(p) = self.docker.as_mut() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        p.rx = Some(rx);
        p.busy = true;
        p.message = None;
        let use_sudo = p.use_sudo;
        handle.spawn(async move {
            let m = run_op(plan, bridge, op, use_sudo).await;
            let _ = tx.send(m);
            ctx.request_repaint();
        });
    }

    /// Takes in the answer of the host, if it came.
    pub fn poll_docker(&mut self) {
        let msg = match self.docker.as_ref().and_then(|p| p.rx.as_ref()).map(|rx| rx.try_recv()) {
            Some(Ok(m)) => m,
            _ => return,
        };
        let mut refresh = false;
        if let Some(p) = self.docker.as_mut() {
            p.busy = false;
            p.rx = None;
            match msg {
                DockerMsg::Containers(Ok(list)) => {
                    p.containers = list;
                    p.loaded = true;
                }
                DockerMsg::Containers(Err(e)) => {
                    p.loaded = true;
                    p.message = Some((e, true));
                }
                DockerMsg::Acted { verb, name, result } => match result {
                    Ok(()) => {
                        p.message = Some((format!("{name}: {verb} done."), false));
                        refresh = true;
                    }
                    Err(e) => p.message = Some((format!("{name}: {e}"), true)),
                },
                DockerMsg::Logs { name, result } => match result {
                    Ok(text) => p.log = Some((name, text)),
                    Err(e) => p.message = Some((format!("{name}: {e}"), true)),
                },
            }
        }
        if refresh {
            self.docker_ask(DockerOp::List);
        }
    }

    /// The Docker window.
    pub fn show_docker(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.docker.take() else { return };
        let mut open = true;
        let mut ask: Option<DockerOp> = None;
        egui::Window::new(RichText::new(crate::trf!("Docker on {va}", va = p.label)).family(theme::bold()).size(16.0))
            .open(&mut open)
            .default_size([760.0, 470.0])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .collapsible(false)
            .frame(egui::Frame::new().fill(theme::PANEL).stroke(egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER)).corner_radius(12).inner_margin(egui::Margin::same(14)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if widgets::secondary(ui, "Refresh").clicked() && !p.busy {
                        ask = Some(DockerOp::List);
                    }
                    ui.checkbox(&mut p.use_sudo, crate::lang::tr("Use sudo"));
                    if p.busy {
                        ui.spinner();
                    }
                });
                if let Some((m, bad)) = &p.message {
                    ui.label(RichText::new(m.clone()).color(if *bad { theme::ERROR } else { theme::OK }));
                }
                ui.add_space(6.0);
                if p.loaded && p.containers.is_empty() && p.message.is_none() {
                    widgets::subtle(ui, "There are no containers on this host.");
                }
                let log_height = if p.log.is_some() { 190.0 } else { 0.0 };
                egui::ScrollArea::vertical().max_height((ui.available_height() - log_height - 10.0).max(120.0)).auto_shrink([false, false]).show(ui, |ui| {
                    for c in p.containers.clone() {
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), egui::Sense::hover());
                        let painter = ui.painter();
                        painter.rect_filled(rect, 8.0, theme::CARD);
                        let color = match c.state.as_str() {
                            "running" => theme::OK,
                            "restarting" | "paused" => theme::WARN,
                            "dead" => theme::ERROR,
                            _ => theme::TEXT_FAINT,
                        };
                        painter.circle_filled(egui::pos2(rect.left() + 16.0, rect.center().y), 5.0, color);
                        painter.text(egui::pos2(rect.left() + 32.0, rect.top() + 14.0), egui::Align2::LEFT_CENTER, &c.name, egui::FontId::new(14.0, theme::bold()), theme::TEXT);
                        painter.text(egui::pos2(rect.left() + 32.0, rect.top() + 31.0), egui::Align2::LEFT_CENTER, format!("{}  ·  {}", c.image, c.status), egui::FontId::proportional(12.0), theme::TEXT_DIM);
                        // the buttons, from the right
                        let mut x = rect.right() - 10.0;
                        let mut button = |ui: &mut egui::Ui, text: &str, danger: bool| -> bool {
                            let w = 14.0 + text.chars().count() as f32 * 7.4;
                            let r = egui::Rect::from_min_size(egui::pos2(x - w, rect.center().y - 13.0), vec2(w, 26.0));
                            x -= w + 6.0;
                            let resp = ui.interact(r, ui.scope_id().with(("docker", &c.id, text)), egui::Sense::click());
                            let fill = if danger { theme::ERROR.gamma_multiply(if resp.hovered() { 0.9 } else { 0.65 }) } else if resp.hovered() { theme::BUTTON_HOVER } else { theme::BUTTON };
                            ui.painter().rect_filled(r, 6.0, fill);
                            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(12.5), Color32::WHITE);
                            resp.clicked()
                        };
                        let confirm_restart = p.confirm.as_ref().is_some_and(|(n, v)| *n == c.name && v == "restart");
                        let confirm_stop = p.confirm.as_ref().is_some_and(|(n, v)| *n == c.name && v == "stop");
                        if button(ui, crate::lang::tr("Logs"), false) && !p.busy {
                            ask = Some(DockerOp::Logs { name: c.name.clone() });
                        }
                        if c.state == "running" {
                            let restart_label = if confirm_restart { crate::lang::tr("Sure?") } else { crate::lang::tr("Restart") };
                            if button(ui, restart_label, confirm_restart) && !p.busy {
                                if confirm_restart {
                                    p.confirm = None;
                                    ask = Some(DockerOp::Act { verb: "restart".into(), name: c.name.clone() });
                                } else {
                                    p.confirm = Some((c.name.clone(), "restart".into()));
                                }
                            }
                            let stop_label = if confirm_stop { crate::lang::tr("Sure?") } else { crate::lang::tr("Stop") };
                            if button(ui, stop_label, confirm_stop) && !p.busy {
                                if confirm_stop {
                                    p.confirm = None;
                                    ask = Some(DockerOp::Act { verb: "stop".into(), name: c.name.clone() });
                                } else {
                                    p.confirm = Some((c.name.clone(), "stop".into()));
                                }
                            }
                        } else if button(ui, crate::lang::tr("Start"), false) && !p.busy {
                            ask = Some(DockerOp::Act { verb: "start".into(), name: c.name.clone() });
                        }
                        ui.add_space(4.0);
                    }
                });
                if let Some((name, text)) = p.log.clone() {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{} {name}", crate::lang::tr("Last log lines of"))).family(theme::bold()));
                        if ui.small_button(crate::lang::tr("Close log")).clicked() {
                            p.log = None;
                        }
                    });
                    egui::Frame::new().fill(theme::INSET).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        egui::ScrollArea::both().max_height(150.0).stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0).color(theme::TEXT_DIM)).extend());
                        });
                    });
                }
            });
        if open {
            self.docker = Some(p);
        }
        if let Some(op) = ask {
            self.docker_ask(op);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_ps_output_is_read_running_first() {
        let out = "abc123def456|web|nginx:latest|running|Up 3 hours (healthy)\nfff000aaa111|old-job|alpine|exited|Exited (0) 2 days ago\n0a0b0c0d0e0f|db|postgres:16|running|Up 5 days\n";
        let list = parse_ps(out).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["db", "web", "old-job"], "running first, then by name");
        assert_eq!(list[1].status, "Up 3 hours (healthy)");
        // nothing running at all is a list, not an error
        assert_eq!(parse_ps("").unwrap().len(), 0);
    }

    #[test]
    fn docker_errors_are_put_in_plain_words() {
        let denied = parse_ps("permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock").unwrap_err();
        assert!(denied.contains("Use sudo"), "{denied}");
        assert!(parse_ps("bash: docker: command not found").unwrap_err().contains("not installed"));
        assert!(parse_ps("Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?").unwrap_err().contains("not running"));
        assert!(friendly_error("sudo: a password is required").contains("no") || friendly_error("sudo: a password is required").contains("password"));
    }

    #[test]
    fn only_safe_container_names_reach_a_command() {
        assert!(valid_container_ref("web-1"));
        assert!(valid_container_ref("abc123def456"));
        assert!(valid_container_ref("my_app.v2"));
        for bad in ["", "web 1", "web;rm -rf /", "$(id)", "a'b", "-rf", "a/b", &"x".repeat(200)] {
            assert!(!valid_container_ref(bad), "{bad:?}");
        }
        assert!(docker_command(&DockerOp::Act { verb: "restart".into(), name: "web;id".into() }, None).is_none());
        assert!(docker_command(&DockerOp::Act { verb: "rm".into(), name: "web".into() }, None).is_none(), "only start, stop and restart");
        assert!(docker_command(&DockerOp::Logs { name: "$(id)".into() }, None).is_none());
    }

    #[test]
    fn the_commands_look_right_with_and_without_sudo() {
        assert_eq!(docker_command(&DockerOp::Act { verb: "restart".into(), name: "web".into() }, None).unwrap(), "docker restart 'web' 2>&1");
        assert_eq!(docker_command(&DockerOp::Act { verb: "stop".into(), name: "web".into() }, Some(true)).unwrap(), "sudo -S -p '' docker stop 'web' 2>&1");
        assert_eq!(docker_command(&DockerOp::Logs { name: "web".into() }, Some(false)).unwrap(), "sudo -n docker logs --tail 200 'web' 2>&1");
        let list = docker_command(&DockerOp::List, None).unwrap();
        assert!(list.starts_with("docker ps -a --format '{{.ID}}|"), "{list}");
    }
}
