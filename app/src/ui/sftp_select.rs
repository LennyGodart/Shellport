//! Several files and folders picked at once in the SFTP tab (a click, Ctrl+click, Shift+click or
//! the box in front of a row), and dragging them to the other side or into a folder.

use egui::{Pos2, Rect};

use crate::ui::sftp_view::ClipFrom;

/// The files and folders picked on one side, by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    names: Vec<String>,
    /// Where a Shift+click range starts: the row clicked last without Shift.
    anchor: Option<String>,
}

impl Selection {
    pub fn clear(&mut self) {
        self.names.clear();
        self.anchor = None;
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }

    /// The name, when exactly one is picked.
    pub fn single(&self) -> Option<&str> {
        match self.names.as_slice() {
            [one] => Some(one),
            _ => None,
        }
    }

    /// Only this one.
    pub fn only(&mut self, name: &str) {
        self.names = vec![name.to_string()];
        self.anchor = Some(name.to_string());
    }

    /// A click on a row (`order`: the rows as listed). Alone it picks only that row; with Ctrl it
    /// is added or taken away; with Shift the rows from the last click to this one are picked
    /// (with Ctrl as well: added to what is picked already).
    pub fn click(&mut self, name: &str, ctrl: bool, shift: bool, order: &[&str]) {
        let range = self
            .anchor
            .as_deref()
            .filter(|_| shift)
            .and_then(|a| order.iter().position(|n| *n == a))
            .zip(order.iter().position(|n| *n == name));
        match range {
            Some((a, b)) => {
                let rows = order[a.min(b)..=a.max(b)].iter().map(|n| n.to_string());
                if ctrl {
                    for n in rows {
                        if !self.contains(&n) {
                            self.names.push(n);
                        }
                    }
                } else {
                    self.names = rows.collect();
                }
            }
            None if ctrl => self.toggle(name),
            None => self.only(name),
        }
    }

    /// The box in front of a row: picks it or takes it away, the others stay.
    pub fn toggle(&mut self, name: &str) {
        if self.contains(name) {
            self.names.retain(|n| n != name);
        } else {
            self.names.push(name.to_string());
        }
        self.anchor = Some(name.to_string());
    }

    pub fn select_all(&mut self, order: &[&str]) {
        self.names = order.iter().map(|n| n.to_string()).collect();
    }

    /// The picked names in the order of the list.
    pub fn in_order(&self, order: &[&str]) -> Vec<String> {
        order.iter().filter(|n| self.contains(n)).map(|n| n.to_string()).collect()
    }

    /// After the folder was listed again: what is gone is no longer picked.
    pub fn keep_existing(&mut self, order: &[&str]) {
        self.names.retain(|n| order.contains(&n.as_str()));
        if self.anchor.as_deref().is_some_and(|a| !order.contains(&a)) {
            self.anchor = None;
        }
    }

    /// A right-click: on a picked row the menu is for all of them, on another row only for that
    /// one (which is then the only one picked).
    pub fn secondary_click(&mut self, name: &str) {
        if !self.contains(name) {
            self.only(name);
        }
    }
}

/// A file or folder by name, in a folder named elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipItem {
    pub name: String,
    pub is_dir: bool,
}

/// Files and folders being dragged.
#[derive(Clone, Debug)]
pub struct SftpDrag {
    /// The folder they are in (on this computer or on the host).
    pub from: ClipFrom,
    pub items: Vec<ClipItem>,
    /// Where the drag began.
    pub origin: Pos2,
}

impl SftpDrag {
    /// They come from the host's side.
    pub fn remote(&self) -> bool {
        matches!(self.from, ClipFrom::Remote(..))
    }
}

/// A drag going on, once the pointer has left the place where it began.
#[derive(Clone, Debug)]
pub struct SftpDragNow {
    pub drag: SftpDrag,
    pub pos: Pos2,
    /// The button was let go this frame: they are dropped.
    pub released: bool,
}

/// The drag going on (a long press that does not move drops nothing).
pub fn sftp_drag(ctx: &egui::Context) -> Option<SftpDragNow> {
    let d = egui::DragAndDrop::payload::<SftpDrag>(ctx)?;
    ctx.input(|i| {
        let pos = i.pointer.latest_pos()?;
        (d.origin.distance(pos) > 10.0).then(|| SftpDragNow { drag: (*d).clone(), pos, released: i.pointer.any_released() })
    })
}

/// Where dragged files can land on one side, as drawn this frame.
#[derive(Clone, Debug)]
pub struct PaneSpots {
    pub remote: bool,
    pub pane: Rect,
    /// The folder rows in sight, by name.
    pub folders: Vec<(Rect, String)>,
    /// Files can go here (connected, or a folder is open on this computer).
    pub open: bool,
}

/// Where dragged files would land.
#[derive(Clone, Debug, PartialEq)]
pub enum DropAt {
    /// Into a folder of the open folder on a side.
    Folder { remote: bool, name: String },
    /// Into the open folder of a side.
    Open { remote: bool },
}

/// What is under the pointer: a folder row (on the same side only one that is not dragged
/// itself), else the open folder of the other side. On their own side, beside a folder, they
/// stay where they are.
pub fn drop_at(from_remote: bool, dragged: &[ClipItem], pos: Pos2, panes: &[PaneSpots]) -> Option<DropAt> {
    let pane = panes.iter().find(|p| p.open && p.pane.contains(pos))?;
    let same_side = pane.remote == from_remote;
    if let Some((_, name)) = pane.folders.iter().find(|(r, _)| r.contains(pos)) {
        if same_side && dragged.iter().any(|i| &i.name == name) {
            return None;
        }
        return Some(DropAt::Folder { remote: pane.remote, name: name.clone() });
    }
    (!same_side).then_some(DropAt::Open { remote: pane.remote })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    const ROWS: [&str; 5] = ["a", "b", "c", "d", "e"];

    fn picked(s: &Selection) -> Vec<String> {
        s.in_order(&ROWS)
    }

    #[test]
    fn a_click_picks_one_ctrl_adds_and_takes_away() {
        let mut s = Selection::default();
        s.click("b", false, false, &ROWS);
        s.click("d", true, false, &ROWS);
        s.click("a", true, false, &ROWS);
        assert_eq!(picked(&s), ["a", "b", "d"]);
        s.click("b", true, false, &ROWS);
        assert_eq!(picked(&s), ["a", "d"]);
        s.click("c", false, false, &ROWS);
        assert_eq!(picked(&s), ["c"]);
        assert_eq!(s.single(), Some("c"));
    }

    #[test]
    fn shift_picks_the_rows_between_and_ctrl_shift_adds_them() {
        let mut s = Selection::default();
        s.click("b", false, false, &ROWS);
        s.click("d", false, true, &ROWS);
        assert_eq!(picked(&s), ["b", "c", "d"]);
        // the range starts at the same row again, upwards too
        s.click("a", false, true, &ROWS);
        assert_eq!(picked(&s), ["a", "b"]);
        // a new start, then a range added to what is picked
        s.click("e", true, false, &ROWS);
        s.click("d", true, true, &ROWS);
        assert_eq!(picked(&s), ["a", "b", "d", "e"]);
    }

    #[test]
    fn shift_without_a_start_picks_only_that_row() {
        let mut s = Selection::default();
        s.click("c", false, true, &ROWS);
        assert_eq!(picked(&s), ["c"]);
        // the start is gone after a new listing
        s.keep_existing(&["a", "b"]);
        s.click("b", false, true, &["a", "b"]);
        assert_eq!(s.in_order(&["a", "b"]), ["b"]);
    }

    #[test]
    fn the_box_picks_and_takes_away_without_touching_the_others() {
        let mut s = Selection::default();
        s.toggle("a");
        s.toggle("c");
        s.toggle("e");
        s.toggle("c");
        assert_eq!(picked(&s), ["a", "e"]);
        assert_eq!(s.single(), None);
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn all_and_none() {
        let mut s = Selection::default();
        s.select_all(&ROWS);
        assert_eq!(s.len(), 5);
        s.clear();
        assert!(s.is_empty());
    }

    #[test]
    fn what_is_gone_after_a_new_listing_is_no_longer_picked() {
        let mut s = Selection::default();
        s.select_all(&ROWS);
        s.keep_existing(&["b", "d", "x"]);
        assert_eq!(s.in_order(&["b", "d", "x"]), ["b", "d"]);
    }

    #[test]
    fn a_right_click_keeps_the_picked_rows_or_picks_only_that_one() {
        let mut s = Selection::default();
        s.toggle("a");
        s.toggle("b");
        s.secondary_click("b");
        assert_eq!(picked(&s), ["a", "b"]);
        s.secondary_click("d");
        assert_eq!(picked(&s), ["d"]);
    }

    fn panes() -> Vec<PaneSpots> {
        let row = |y: f32| Rect::from_min_size(pos2(0.0, y), vec2(100.0, 20.0));
        vec![
            PaneSpots { remote: false, pane: Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 200.0)), folders: vec![(row(0.0), "docs".into())], open: true },
            PaneSpots {
                remote: true,
                pane: Rect::from_min_size(pos2(100.0, 0.0), vec2(100.0, 200.0)),
                folders: vec![(row(20.0).translate(vec2(100.0, 0.0)), "www".into())],
                open: true,
            },
        ]
    }

    fn item(name: &str, is_dir: bool) -> ClipItem {
        ClipItem { name: name.into(), is_dir }
    }

    #[test]
    fn dropped_on_the_other_side_or_into_a_folder() {
        let p = panes();
        let files = [item("a.txt", false), item("b.txt", false)];
        // onto the host's side: its open folder, or the folder under the pointer
        assert_eq!(drop_at(false, &files, pos2(150.0, 100.0), &p), Some(DropAt::Open { remote: true }));
        assert_eq!(drop_at(false, &files, pos2(150.0, 30.0), &p), Some(DropAt::Folder { remote: true, name: "www".into() }));
        // on their own side only into a folder
        assert_eq!(drop_at(false, &files, pos2(50.0, 100.0), &p), None);
        assert_eq!(drop_at(false, &files, pos2(50.0, 10.0), &p), Some(DropAt::Folder { remote: false, name: "docs".into() }));
        // a folder does not go into itself
        assert_eq!(drop_at(false, &[item("docs", true)], pos2(50.0, 10.0), &p), None);
        // from the host to this computer
        assert_eq!(drop_at(true, &files, pos2(50.0, 100.0), &p), Some(DropAt::Open { remote: false }));
    }

    #[test]
    fn nothing_lands_on_a_side_that_cannot_take_files() {
        let mut p = panes();
        p[1].open = false;
        assert_eq!(drop_at(false, &[item("a.txt", false)], pos2(150.0, 100.0), &p), None);
        assert_eq!(drop_at(false, &[item("a.txt", false)], pos2(500.0, 100.0), &p), None);
    }
}
