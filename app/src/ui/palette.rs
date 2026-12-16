//! The quick switcher: Ctrl+K (on the pages) or Ctrl+Shift+P (everywhere,
//! also in a terminal, where Ctrl+K belongs to the shell and Ctrl+Shift+K
//! clears the screen; P as in the command palettes of VS Code and Windows
//! Terminal) opens one search
//! field over hosts, open tabs, snippets, pages and a few actions. Type, move
//! with the arrow keys, Enter to go, Esc to close.
//!
//! It only ever opens what the person already has: hosts are connected the
//! same way as from the Hosts page, and nothing is changed. It is not drawn
//! while the app is locked.

use egui::{pos2, vec2, Align2, FontId, Key, Modifiers, RichText, Sense};

use crate::app::{Screen, Section, ShellportApp};
use crate::ui::icons::{self, Icon};
use crate::ui::theme;

/// What the switcher remembers while it is open.
#[derive(Default)]
pub struct PaletteState {
    pub query: String,
    pub sel: usize,
    /// The first frame: the field takes the keyboard.
    pub fresh: bool,
}

/// What choosing an entry does.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Host(String),
    Tab(u64),
    Page(Screen, Option<Section>),
    Snippet(u64, String),
    NewTerminal,
    NewHost,
    Lock,
    Broadcast,
    /// Show this tab next to the one that is open.
    Split(u64),
    EndSplit,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    pub hint: String,
    pub icon: Icon,
    pub star: bool,
    pub act: Act,
    /// Higher comes first when the matches are equal.
    pub rank: i32,
}

/// How well `text` matches what was typed: a prefix is best, then the start of
/// a word, then anywhere, then the letters in order. `None` = no match.
pub fn fuzzy(query: &str, text: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let t = text.to_lowercase();
    if t.starts_with(&q) {
        return Some(100);
    }
    if t.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)) {
        return Some(80);
    }
    if t.contains(&q) {
        return Some(60);
    }
    let mut chars = t.chars();
    if q.chars().filter(|c| !c.is_whitespace()).all(|c| chars.any(|x| x == c)) {
        return Some(30);
    }
    None
}

/// Filters and orders `items` for `query`, at most `max` of them.
pub fn rank(items: Vec<Item>, query: &str, max: usize) -> Vec<Item> {
    let mut scored: Vec<(i32, Item)> = items
        .into_iter()
        .filter_map(|it| {
            let s = fuzzy(query, &it.label).or_else(|| fuzzy(query, &it.hint).map(|s| s / 3))?;
            Some((s, it))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.rank.cmp(&a.1.rank)).then_with(|| a.1.label.to_lowercase().cmp(&b.1.label.to_lowercase())));
    scored.into_iter().take(max).map(|(_, it)| it).collect()
}

/// Takes the keys that open or close the switcher: Ctrl+Shift+P anywhere,
/// Ctrl+K except in a terminal (there it belongs to the shell). Ctrl+Shift+K
/// is never taken: it clears the terminal (egui would count it as Ctrl+K,
/// so Shift is checked here).
fn take_palette_keys(i: &mut egui::InputState, on_terminal: bool) -> bool {
    let anywhere = i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::P);
    let plain = !on_terminal && !i.modifiers.shift && i.consume_key(Modifiers::CTRL, Key::K);
    anywhere || plain
}

impl ShellportApp {
    /// Ctrl+K opens it on the pages (in a terminal it goes to the shell);
    /// Ctrl+Shift+P opens it anywhere. Ctrl+Shift+K never does: in a
    /// terminal it clears the screen and the history.
    pub(crate) fn palette_shortcut(&mut self, ctx: &egui::Context) {
        if !self.settings.feature_palette {
            self.palette = None;
            return;
        }
        if self.dialog.is_some() {
            return;
        }
        let on_terminal = matches!(self.screen, Screen::Tab(_));
        let hit = ctx.input_mut(|i| take_palette_keys(i, on_terminal));
        if hit {
            self.palette = if self.palette.is_some() { None } else { Some(PaletteState { fresh: true, ..Default::default() }) };
        }
    }

    /// Everything the switcher can go to right now.
    pub(crate) fn palette_items(&self) -> Vec<Item> {
        use crate::lang::tr;
        let mut items = Vec::new();
        // open tabs first: switching is what is wanted most often
        for t in &self.tabs {
            items.push(Item { label: t.title.clone(), hint: tr("Open tab").to_string(), icon: Icon::Terminal, star: false, act: Act::Tab(t.id), rank: 50 });
        }
        // hosts: favourites and the most recent ones a little ahead of the rest
        let mut recent: Vec<&str> = Vec::new();
        for e in self.history.entries.iter().rev() {
            if let Some(id) = e.host_id.as_deref() {
                if !recent.contains(&id) {
                    recent.push(id);
                }
            }
            if recent.len() >= 8 {
                break;
            }
        }
        for (id, h) in self.vault.hosts() {
            let fav = self.settings.favorite_hosts.iter().any(|f| *f == id);
            let rank = if fav {
                40
            } else if let Some(pos) = recent.iter().position(|r| *r == id) {
                30 - pos as i32
            } else {
                10
            };
            items.push(Item { label: h.display_label().to_string(), hint: h.address.clone(), icon: Icon::Hosts, star: fav, act: Act::Host(id), rank });
        }
        // snippets can be run in the terminal that is open
        if let Screen::Tab(tab) = self.screen {
            for (_, s) in self.vault.snippets() {
                items.push(Item { label: s.display_label().to_string(), hint: tr("Run in this tab").to_string(), icon: Icon::Snippet, star: false, act: Act::Snippet(tab, s.script.clone()), rank: 5 });
            }
        }
        for (label, icon, screen, section) in [
            ("Hosts", Icon::Hosts, Screen::Vault, Some(Section::Hosts)),
            ("Keychain", Icon::Key, Screen::Vault, Some(Section::Keychain)),
            ("Port Forwarding", Icon::Forward, Screen::Vault, Some(Section::PortForwarding)),
            ("Snippets", Icon::Snippet, Screen::Vault, Some(Section::Snippets)),
            ("Known Hosts", Icon::Shield, Screen::Vault, Some(Section::KnownHosts)),
            ("Logs", Icon::Clock, Screen::Vault, Some(Section::Logs)),
            ("Settings", Icon::Gear, Screen::Vault, Some(Section::Settings)),
            ("SFTP", Icon::Folder, Screen::Sftp, None),
        ] {
            items.push(Item { label: tr(label).to_string(), hint: tr("Page").to_string(), icon, star: false, act: Act::Page(screen, section), rank: 0 });
        }
        items.push(Item { label: tr("New local terminal").to_string(), hint: tr("Action").to_string(), icon: Icon::Plus, star: false, act: Act::NewTerminal, rank: 1 });
        items.push(Item { label: tr("New host").to_string(), hint: tr("Action").to_string(), icon: Icon::Plus, star: false, act: Act::NewHost, rank: 1 });
        // two terminals side by side
        if let (Screen::Tab(cur), true) = (self.screen, self.settings.feature_split) {
            for t in &self.tabs {
                if t.id != cur {
                    items.push(Item { label: format!("{} {}", tr("Split view with"), t.title), hint: tr("Action").to_string(), icon: Icon::Terminal, star: false, act: Act::Split(t.id), rank: 1 });
                }
            }
            if self.tiles.is_some() {
                items.push(Item { label: tr("End split view").to_string(), hint: tr("Action").to_string(), icon: Icon::Close, star: false, act: Act::EndSplit, rank: 2 });
            }
        }
        if self.settings.feature_broadcast {
            items.push(Item { label: tr("Type in all tabs at once").to_string(), hint: tr("Action").to_string(), icon: Icon::Terminal, star: false, act: Act::Broadcast, rank: 1 });
        }
        if self.app_password_set {
            items.push(Item { label: tr("Lock Shellport now").to_string(), hint: tr("Action").to_string(), icon: Icon::Lock, star: false, act: Act::Lock, rank: 1 });
        }
        items
    }

    /// Does what the entry says.
    pub(crate) fn palette_go(&mut self, act: Act) {
        match act {
            Act::Host(id) => self.connect_host(&id, None),
            Act::Tab(id) => {
                self.screen = Screen::Tab(id);
                if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                    t.view.want_focus = true;
                }
            }
            Act::Page(screen, section) => {
                self.screen = screen;
                if let Some(s) = section {
                    self.section = s;
                }
            }
            Act::Snippet(tab, script) => self.send_snippet(tab, script, true),
            Act::NewTerminal => self.open_local(),
            Act::NewHost => {
                self.screen = Screen::Vault;
                self.section = Section::Hosts;
                self.new_host_editor();
            }
            Act::Lock => self.lock_now(),
            Act::Broadcast => self.toggle_broadcast(),
            Act::Split(other) => {
                if let Screen::Tab(cur) = self.screen {
                    self.tile_drop(cur, other, crate::ui::tiling::Edge::Right);
                }
            }
            Act::EndSplit => self.tiles = None,
        }
    }

    /// Draws the switcher while it is open.
    pub(crate) fn show_palette(&mut self, ctx: &egui::Context) {
        let Some(mut st) = self.palette.take() else { return };
        let items = rank(self.palette_items(), &st.query, 9);
        st.sel = st.sel.min(items.len().saturating_sub(1));
        let (down, up, enter) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::ArrowUp), i.consume_key(Modifiers::NONE, Key::Enter)));
        if !items.is_empty() {
            if down {
                st.sel = (st.sel + 1) % items.len();
            }
            if up {
                st.sel = (st.sel + items.len() - 1) % items.len();
            }
        }
        let mut chosen: Option<Act> = if enter { items.get(st.sel).map(|i| i.act.clone()) } else { None };
        let frame = egui::Frame::new().fill(theme::PANEL).stroke(egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER)).corner_radius(14).inner_margin(egui::Margin::same(14));
        let out = egui::Modal::new(egui::Id::unique("palette-modal")).frame(frame).show(ctx, |ui| {
            ui.set_width(540.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            let field = egui::TextEdit::singleline(&mut st.query)
                .hint_text(RichText::new(crate::lang::tr("Search hosts, tabs and pages…")).color(theme::TEXT_FAINT))
                .font(FontId::proportional(17.0))
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(10, 8));
            let r = ui.add(field);
            if st.fresh {
                r.request_focus();
                st.fresh = false;
            }
            if r.changed() {
                st.sel = 0;
            }
            ui.add_space(6.0);
            if items.is_empty() {
                ui.label(RichText::new(crate::lang::tr("Nothing found.")).color(theme::TEXT_DIM));
            }
            for (i, it) in items.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
                let on = i == st.sel;
                let p = ui.painter();
                if on || resp.hovered() {
                    p.rect_filled(rect, 8.0, if on { theme::ACCENT.gamma_multiply(0.30) } else { theme::CARD_HOVER });
                }
                icons::paint(p, egui::Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(15.0, 15.0)), it.icon, if on { theme::TEXT } else { theme::TEXT_DIM });
                p.text(pos2(rect.left() + 40.0, rect.center().y), Align2::LEFT_CENTER, &it.label, FontId::new(14.5, theme::bold()), theme::TEXT);
                let mut right = rect.right() - 12.0;
                if it.star {
                    icons::paint(p, egui::Rect::from_center_size(pos2(right - 6.0, rect.center().y), vec2(12.0, 12.0)), Icon::Star, theme::WARN);
                    right -= 22.0;
                }
                p.text(pos2(right, rect.center().y), Align2::RIGHT_CENTER, &it.hint, FontId::proportional(12.5), theme::TEXT_FAINT);
                if resp.clicked() {
                    chosen = Some(it.act.clone());
                }
            }
        });
        if let Some(act) = chosen {
            self.palette_go(act);
        } else if out.should_close() {
            // Esc, or a click outside
        } else {
            self.palette = Some(st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, hint: &str, rank: i32) -> Item {
        Item { label: label.into(), hint: hint.into(), icon: Icon::Hosts, star: false, act: Act::Host(label.into()), rank }
    }

    #[test]
    fn matching_prefers_the_start() {
        assert_eq!(fuzzy("", "anything"), Some(0));
        assert_eq!(fuzzy("web", "Web server"), Some(100));
        assert_eq!(fuzzy("srv", "Web server"), Some(30), "letters in order");
        assert_eq!(fuzzy("ser", "Web server"), Some(80), "start of a word");
        assert_eq!(fuzzy("erv", "Web server"), Some(60), "anywhere");
        assert_eq!(fuzzy("xyz", "Web server"), None);
        assert_eq!(fuzzy("WEB", "web server"), Some(100), "case does not matter");
    }

    #[test]
    fn the_list_is_filtered_and_ordered() {
        let items = vec![item("Mail relay", "10.0.0.5", 10), item("Web server", "10.0.0.7", 10), item("Build box", "ci.local", 40), item("Database", "db.local", 10)];
        // empty: by rank, then by name
        let all = rank(items.clone(), "", 9);
        assert_eq!(all[0].label, "Build box");
        assert_eq!(all.len(), 4);
        // a query keeps the matches only; a prefix beats a favourite
        let m = rank(items.clone(), "web", 9);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].label, "Web server");
        // the address counts too, but less than the name
        let a = rank(items.clone(), "10.0.0.7", 9);
        assert_eq!(a.len(), 1);
        // at most `max`
        assert_eq!(rank(items, "", 2).len(), 2);
    }
}

#[cfg(test)]
mod key_tests {
    use super::*;

    /// Whether one key press opens the switcher, and whether the press is
    /// still there for what comes after (the terminal).
    fn press(key: Key, shift: bool, on_terminal: bool) -> (bool, bool) {
        let modifiers = egui::Modifiers { ctrl: true, command: true, shift, ..Default::default() };
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            events: vec![egui::Event::ModifiersChanged(modifiers), egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }],
            ..Default::default()
        };
        let mut got = (false, false);
        let mut out = ctx.run_pass(input, |ctx| {
            let hit = ctx.input_mut(|i| take_palette_keys(i, on_terminal));
            let left = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { .. })));
            got = (hit, left);
        });
        out.textures_delta.clear();
        got
    }

    #[test]
    fn ctrl_shift_k_clears_and_ctrl_shift_p_searches() {
        // Ctrl+Shift+K never opens the switcher (in a terminal it clears)
        assert_eq!(press(Key::K, true, true), (false, true));
        assert_eq!(press(Key::K, true, false), (false, true));
        // Ctrl+Shift+P opens it everywhere
        assert_eq!(press(Key::P, true, true), (true, false));
        assert_eq!(press(Key::P, true, false), (true, false));
        // Ctrl+K on the pages; in a terminal it goes to the shell
        assert_eq!(press(Key::K, false, false), (true, false));
        assert_eq!(press(Key::K, false, true), (false, true));
    }
}

