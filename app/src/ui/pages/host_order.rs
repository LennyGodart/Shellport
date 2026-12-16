//! The order hosts are shown in on the hosts page: the one set by hand
//! (dragging a card or a row), the others after it in their usual order, and
//! where a dragged host would land.
//!
//! The place is one number per host (`Host::position`), synced like the rest.
//! A move takes the middle between the new neighbours, so only the moved host
//! changes; the hosts of a list are numbered once when one of them is moved
//! for the first time (or when two numbers come too close).

use std::collections::HashMap;

use egui::{pos2, vec2, Pos2, Rect, Vec2};

use crate::model::{Host, Id};

/// Hosts in the order they were last connected to on this device (by name
/// among those never used).
pub fn by_last_use(hosts: &mut [(Id, Host)], used: &HashMap<String, i64>) {
    let at = |id: &Id| used.get(id).copied().unwrap_or(0);
    hosts.sort_by(|a, b| at(&b.0).cmp(&at(&a.0)).then_with(|| a.1.display_label().to_lowercase().cmp(&b.1.display_label().to_lowercase())));
}

/// Hosts placed by hand first, by their place; the others after them in the
/// order they came in (the sort is stable).
pub fn by_position(hosts: &mut [(Id, Host)]) {
    use std::cmp::Ordering;
    hosts.sort_by(|a, b| match (a.1.position, b.1.position) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    });
}

/// A group's hosts as its card lists them: the ones placed by hand first,
/// then the others, the most recently used first.
pub fn group_order(mut hosts: Vec<(Id, Host)>, used: &HashMap<String, i64>) -> Vec<(Id, Host)> {
    by_last_use(&mut hosts, used);
    by_position(&mut hosts);
    hosts
}

/// The new places after the host at `from` is moved to just before `before`
/// (0 ..= the list's length) in a list shown in `order`: the hosts whose
/// place changes, with their new place. Nothing when it stays where it is.
pub fn plan_move(order: &[(Id, Option<f64>)], from: usize, before: usize) -> Vec<(Id, f64)> {
    let n = order.len();
    if from >= n || before > n || before == from || before == from + 1 {
        return Vec::new();
    }
    let mut list = order.to_vec();
    let moved = list.remove(from);
    let to = if before > from { before - 1 } else { before };
    list.insert(to, moved.clone());
    // all the others placed: the middle between the new neighbours
    if list.iter().enumerate().all(|(i, (_, p))| i == to || p.is_some()) {
        let prev = to.checked_sub(1).and_then(|i| list[i].1);
        let next = list.get(to + 1).and_then(|e| e.1);
        let place = match (prev, next) {
            (Some(a), Some(b)) => {
                let mid = (a + b) / 2.0;
                (b - a > 1e-9 * a.abs().max(1.0) && mid > a && mid < b).then_some(mid)
            }
            (Some(a), None) => Some(a + 1.0),
            (None, Some(b)) => Some(b - 1.0),
            (None, None) => Some(1.0),
        };
        if let Some(p) = place {
            return vec![(moved.0, p)];
        }
    }
    // the first move in this list, or no room left between two numbers:
    // the whole list is numbered 1, 2, 3 … in its new order
    list.iter()
        .enumerate()
        .filter_map(|(i, (id, p))| {
            let v = (i + 1) as f64;
            (*p != Some(v)).then(|| (id.clone(), v))
        })
        .collect()
}

/// How far around a list the pointer may be and still drop into it.
const DROP_MARGIN: f32 = 12.0;

fn around(slots: &[Rect]) -> Option<Rect> {
    let first = *slots.first()?;
    Some(slots.iter().fold(first, |a, r| a.union(*r)).expand(DROP_MARGIN))
}

/// Where a host dropped at `p` lands among cards laid out in rows (`slots`,
/// in list order): before which one (0 ..= n), and the marker to draw (a
/// vertical bar in the gap). `None` when `p` is not over the cards.
pub fn grid_drop(slots: &[Rect], p: Pos2, gap: f32) -> Option<(usize, Rect)> {
    if !around(slots)?.contains(p) {
        return None;
    }
    // the rows, by the top edge of their cards
    let mut rows: Vec<(f32, f32, Vec<usize>)> = Vec::new();
    for (i, r) in slots.iter().enumerate() {
        match rows.iter_mut().find(|row| (row.0 - r.top()).abs() < 1.0) {
            Some(row) => {
                row.1 = row.1.max(r.bottom());
                row.2.push(i);
            }
            None => rows.push((r.top(), r.bottom(), vec![i])),
        }
    }
    let distance = |row: &(f32, f32, Vec<usize>)| if p.y < row.0 { row.0 - p.y } else if p.y > row.1 { p.y - row.1 } else { 0.0 };
    let row = rows.iter().min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    let (top, bottom) = (row.0, row.1);
    let marker = |x: f32| Rect::from_center_size(pos2(x, (top + bottom) / 2.0), vec2(3.0, bottom - top));
    for &i in &row.2 {
        if p.x < slots[i].center().x {
            return Some((i, marker(slots[i].left() - gap / 2.0)));
        }
    }
    let last = *row.2.last()?;
    Some((last + 1, marker(slots[last].right() + gap / 2.0)))
}

/// Where a host dropped at `p` lands among rows one under the other
/// (`slots`, in list order): before which one (0 ..= n), and the marker to
/// draw (a line in the gap). `None` when `p` is not over the rows.
pub fn column_drop(slots: &[Rect], p: Pos2) -> Option<(usize, Rect)> {
    let all = around(slots)?;
    if !all.contains(p) {
        return None;
    }
    let n = slots.len();
    let gap = if n >= 2 { (slots[1].top() - slots[0].bottom()).max(0.0) } else { 4.0 };
    let before = slots.iter().position(|r| p.y < r.center().y).unwrap_or(n);
    let y = if before < n { slots[before].top() - gap / 2.0 } else { slots[n - 1].bottom() + gap / 2.0 };
    let (left, right) = (all.left() + DROP_MARGIN, all.right() - DROP_MARGIN);
    Some((before, Rect::from_x_y_ranges(left..=right, y - 1.5..=y + 1.5)))
}

/// What the host editor saves keeps the host's place (it may have been
/// dragged while the editor was open); in another group the host goes to the
/// end of that group's list.
pub fn keep_order(stored: &Host, draft: &mut Host) {
    draft.position = if stored.group_id == draft.group_id { stored.position } else { None };
}

/// Which list a host is dragged in: the hosts of a group (or of the top
/// level), or the few hosts a group's card lists.
#[derive(Clone, Debug, PartialEq)]
pub enum DragList {
    Hosts(Option<Id>),
    Card(Id),
}

/// A host being dragged to another place in its list.
#[derive(Clone, Debug)]
pub struct HostDrag {
    pub id: Id,
    pub list: DragList,
    /// Where the drag began.
    pub origin: Pos2,
    /// The card's size, and what it shows (for the copy under the pointer).
    pub size: Vec2,
    pub os: String,
    pub label: String,
    pub sub: String,
}

/// A host drag going on, once the pointer has left the place where it began.
#[derive(Clone, Debug)]
pub struct HostDragNow {
    pub drag: HostDrag,
    pub pos: Pos2,
    /// The button was let go this frame: the host is dropped.
    pub released: bool,
}

/// The host drag going on (a long press that does not move drops nothing).
pub fn host_drag(ctx: &egui::Context) -> Option<HostDragNow> {
    let d = egui::DragAndDrop::payload::<HostDrag>(ctx)?;
    ctx.input(|i| {
        let pos = i.pointer.latest_pos()?;
        (d.origin.distance(pos) > 12.0).then(|| HostDragNow { drag: (*d).clone(), pos, released: i.pointer.any_released() })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(label: &str, position: Option<f64>) -> (Id, Host) {
        (label.to_string(), Host { label: label.into(), position, ..Default::default() })
    }

    fn labels(hosts: &[(Id, Host)]) -> Vec<&str> {
        hosts.iter().map(|(_, h)| h.label.as_str()).collect()
    }

    fn places(hosts: &[(&str, Option<f64>)]) -> Vec<(Id, Option<f64>)> {
        hosts.iter().map(|(id, p)| (id.to_string(), *p)).collect()
    }

    #[test]
    fn placed_hosts_come_first_the_others_keep_their_order() {
        let mut list = vec![host("a", None), host("b", Some(2.0)), host("c", None), host("d", Some(1.0)), host("e", Some(2.0))];
        by_position(&mut list);
        assert_eq!(labels(&list), ["d", "b", "e", "a", "c"], "ties keep their order too");
    }

    #[test]
    fn a_group_without_places_is_ordered_by_last_use() {
        let used: HashMap<String, i64> = [("web".to_string(), 10), ("db".to_string(), 30)].into_iter().collect();
        let list = group_order(vec![host("web", None), host("db", None), host("backup", None)], &used);
        assert_eq!(labels(&list), ["db", "web", "backup"]);
        // placed by hand: those first, the rest still by last use
        let list = group_order(vec![host("web", None), host("db", None), host("backup", Some(1.0))], &used);
        assert_eq!(labels(&list), ["backup", "db", "web"]);
    }

    #[test]
    fn the_first_move_numbers_the_list() {
        // c to the top of an unplaced list: 1, 2, 3 in the new order
        let changes = plan_move(&places(&[("a", None), ("b", None), ("c", None)]), 2, 0);
        assert_eq!(changes, vec![("c".into(), 1.0), ("a".into(), 2.0), ("b".into(), 3.0)]);
    }

    #[test]
    fn later_moves_change_only_the_moved_host() {
        let list = places(&[("a", Some(1.0)), ("b", Some(2.0)), ("c", Some(3.0))]);
        assert_eq!(plan_move(&list, 2, 1), vec![("c".into(), 1.5)], "between a and b");
        assert_eq!(plan_move(&list, 2, 0), vec![("c".into(), 0.0)], "to the top");
        assert_eq!(plan_move(&list, 0, 3), vec![("a".into(), 4.0)], "to the end");
        assert_eq!(plan_move(&list, 0, 2), vec![("a".into(), 2.5)], "down one: before is counted before the move");
        assert!(plan_move(&list, 1, 1).is_empty() && plan_move(&list, 1, 2).is_empty(), "its own place");
    }

    #[test]
    fn no_room_between_two_numbers_numbers_the_list_again() {
        let list = places(&[("a", Some(1.0)), ("b", Some(1.0)), ("c", Some(3.0))]);
        let changes = plan_move(&list, 2, 1);
        assert_eq!(changes, vec![("c".into(), 2.0), ("b".into(), 3.0)], "a keeps 1.0, the others follow");
    }

    fn grid() -> Vec<Rect> {
        // two rows of three cards, 100 x 50, 10 apart
        (0..6).map(|i| Rect::from_min_size(pos2((i % 3) as f32 * 110.0, (i / 3) as f32 * 60.0), vec2(100.0, 50.0))).collect()
    }

    #[test]
    fn a_card_lands_where_it_is_dropped() {
        let slots = grid();
        let (before, marker) = grid_drop(&slots, pos2(115.0, 85.0), 10.0).unwrap();
        assert_eq!(before, 4, "the left half of the second card of the second row");
        assert_eq!(marker.center().x, 105.0);
        let (before, marker) = grid_drop(&slots, pos2(305.0, 20.0), 10.0).unwrap();
        assert_eq!(before, 3, "right of the last card of the first row");
        assert_eq!(marker.center().x, 325.0, "drawn at the end of that row");
        assert_eq!(grid_drop(&slots, pos2(300.0, 112.0), 10.0).unwrap().0, 6, "after the last card");
        assert_eq!(grid_drop(&slots, pos2(20.0, 54.0), 10.0).unwrap().0, 0, "the gap between rows: the nearer one");
        assert!(grid_drop(&slots, pos2(500.0, 20.0), 10.0).is_none(), "beside the cards");
        assert!(grid_drop(&[], pos2(0.0, 0.0), 10.0).is_none());
    }

    #[test]
    fn a_row_lands_where_it_is_dropped() {
        let slots: Vec<Rect> = (0..3).map(|i| Rect::from_min_size(pos2(0.0, i as f32 * 56.0), vec2(400.0, 52.0))).collect();
        assert_eq!(column_drop(&slots, pos2(50.0, 10.0)).unwrap().0, 0);
        assert_eq!(column_drop(&slots, pos2(50.0, 40.0)).unwrap().0, 1, "the lower half: after it");
        let (before, marker) = column_drop(&slots, pos2(50.0, 165.0)).unwrap();
        assert_eq!(before, 3);
        assert_eq!(marker.center().y, 166.0, "under the last row");
        assert!(column_drop(&slots, pos2(50.0, 300.0)).is_none());
    }

    #[test]
    fn the_editor_keeps_the_place() {
        let mut stored = Host { position: Some(4.0), group_id: Some("g".into()), ..Default::default() };
        let mut draft = Host { label: "renamed".into(), group_id: Some("g".into()), ..Default::default() };
        keep_order(&stored, &mut draft);
        assert_eq!(draft.position, Some(4.0));
        draft.group_id = Some("other".into());
        keep_order(&stored, &mut draft);
        assert_eq!(draft.position, None, "in another group: at the end");
        stored.position = None;
        draft.group_id = Some("g".into());
        keep_order(&stored, &mut draft);
        assert_eq!(draft.position, None);
    }
}
