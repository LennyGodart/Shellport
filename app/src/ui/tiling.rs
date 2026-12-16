//! Several terminals in one window: side by side and stacked, with draggable edges.
//!
//! The layout is a small tree. A leaf is one tab; a split holds two or more parts that sit in a
//! row (side by side) or in a column (stacked), each with a weight that says how much room it
//! gets. Everything here is plain geometry, so it can be tested without a window: where each
//! tab goes, where the grab strips between them are, what dropping a tab on an edge does and
//! what dragging a strip changes.

use egui::{pos2, vec2, Rect};

/// The gap between two parts. It is also the strip the mouse grabs to change the sizes.
pub const GAP: f32 = 6.0;
/// No part gets less than this share of its split (so none can be dragged shut).
const MIN_SHARE: f32 = 0.12;

/// The side of a terminal a tab is dropped on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

/// How the parts of a split sit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Axis {
    /// Side by side.
    Row,
    /// One above the other.
    Col,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(u64),
    Split { axis: Axis, kids: Vec<Node>, weights: Vec<f32> },
}

/// The strip between two neighbours of a split, which the mouse can drag.
#[derive(Clone, Debug)]
pub struct Divider {
    /// Which child to take at each step, from the root, to reach the split it belongs to.
    pub path: Vec<usize>,
    /// It sits between child `index` and child `index + 1`.
    pub index: usize,
    pub axis: Axis,
    pub rect: Rect,
    /// The room the split's parts share (its length without the gaps).
    pub usable: f32,
}

impl Node {
    /// The two tabs next to each other.
    #[cfg(test)]
    pub fn pair(left: u64, right: u64) -> Node {
        Node::Split { axis: Axis::Row, kids: vec![Node::Leaf(left), Node::Leaf(right)], weights: vec![1.0, 1.0] }
    }

    /// Every tab in the layout, in reading order.
    pub fn leaves(&self) -> Vec<u64> {
        match self {
            Node::Leaf(id) => vec![*id],
            Node::Split { kids, .. } => kids.iter().flat_map(|k| k.leaves()).collect(),
        }
    }

    pub fn contains(&self, id: u64) -> bool {
        match self {
            Node::Leaf(x) => *x == id,
            Node::Split { kids, .. } => kids.iter().any(|k| k.contains(id)),
        }
    }

    /// Keeps only the tabs `keep` accepts. A split with one part left becomes that part, and
    /// nothing left is `None`.
    pub fn retain(self, keep: &dyn Fn(u64) -> bool) -> Option<Node> {
        match self {
            Node::Leaf(id) => keep(id).then_some(Node::Leaf(id)),
            Node::Split { axis, kids, weights } => {
                let mut k2 = Vec::new();
                let mut w2 = Vec::new();
                for (kid, w) in kids.into_iter().zip(weights) {
                    if let Some(kid) = kid.retain(keep) {
                        k2.push(kid);
                        w2.push(w);
                    }
                }
                match k2.len() {
                    0 => None,
                    1 => k2.pop(),
                    _ => Some(Node::Split { axis, kids: k2, weights: w2 }),
                }
            }
        }
    }

    /// A tab that was replaced (reconnecting opens a new one) keeps its place.
    pub fn replace(&mut self, old: u64, new: u64) {
        match self {
            Node::Leaf(id) => {
                if *id == old {
                    *id = new;
                }
            }
            Node::Split { kids, .. } => kids.iter_mut().for_each(|k| k.replace(old, new)),
        }
    }

    pub fn remove(self, id: u64) -> Option<Node> {
        self.retain(&|x| x != id)
    }

    /// Puts `new` next to `target`, on the given side. The room of `target` is shared by the two.
    /// Returns whether `target` was found.
    pub fn insert(&mut self, target: u64, new: u64, edge: Edge) -> bool {
        let axis = if matches!(edge, Edge::Left | Edge::Right) { Axis::Row } else { Axis::Col };
        let after = matches!(edge, Edge::Right | Edge::Bottom);
        if matches!(self, Node::Leaf(id) if *id == target) {
            let (a, b) = (Node::Leaf(target), Node::Leaf(new));
            let kids = if after { vec![a, b] } else { vec![b, a] };
            *self = Node::Split { axis, kids, weights: vec![1.0, 1.0] };
            return true;
        }
        if let Node::Split { axis: own, kids, weights } = self {
            if *own == axis {
                if let Some(i) = kids.iter().position(|k| matches!(k, Node::Leaf(id) if *id == target)) {
                    let half = weights[i] / 2.0;
                    weights[i] = half;
                    let at = if after { i + 1 } else { i };
                    kids.insert(at, Node::Leaf(new));
                    weights.insert(at, half);
                    return true;
                }
            }
            return kids.iter_mut().any(|k| k.insert(target, new, edge));
        }
        false
    }

    /// Where every tab goes inside `rect`, and the strips between them.
    pub fn layout(&self, rect: Rect) -> (Vec<(u64, Rect)>, Vec<Divider>) {
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        self.walk(rect, &mut Vec::new(), &mut panes, &mut dividers);
        (panes, dividers)
    }

    fn walk(&self, rect: Rect, path: &mut Vec<usize>, panes: &mut Vec<(u64, Rect)>, dividers: &mut Vec<Divider>) {
        match self {
            Node::Leaf(id) => panes.push((*id, rect)),
            Node::Split { axis, kids, weights } => {
                let n = kids.len();
                let row = *axis == Axis::Row;
                let total = if row { rect.width() } else { rect.height() };
                let usable = (total - GAP * (n as f32 - 1.0)).max(1.0);
                let sum: f32 = weights.iter().sum::<f32>().max(1e-3);
                let mut pos = if row { rect.left() } else { rect.top() };
                for (i, (kid, w)) in kids.iter().zip(weights).enumerate() {
                    let len = usable * w / sum;
                    let r = if row {
                        Rect::from_min_size(pos2(pos, rect.top()), vec2(len, rect.height()))
                    } else {
                        Rect::from_min_size(pos2(rect.left(), pos), vec2(rect.width(), len))
                    };
                    path.push(i);
                    kid.walk(r, path, panes, dividers);
                    path.pop();
                    pos += len;
                    if i + 1 < n {
                        let strip = if row {
                            Rect::from_min_size(pos2(pos, rect.top()), vec2(GAP, rect.height()))
                        } else {
                            Rect::from_min_size(pos2(rect.left(), pos), vec2(rect.width(), GAP))
                        };
                        dividers.push(Divider { path: path.clone(), index: i, axis: *axis, rect: strip, usable });
                        pos += GAP;
                    }
                }
            }
        }
    }

    /// Moves the strip between child `index` and `index + 1` of the split at `path` by `delta`
    /// pixels (`usable` is the room the split's parts share). Neither side gets too small.
    pub fn resize(&mut self, path: &[usize], index: usize, delta: f32, usable: f32) {
        let mut node = self;
        for &step in path {
            match node {
                Node::Split { kids, .. } if step < kids.len() => node = &mut kids[step],
                _ => return,
            }
        }
        let Node::Split { weights, .. } = node else { return };
        if index + 1 >= weights.len() || usable <= 0.0 {
            return;
        }
        let sum: f32 = weights.iter().sum();
        let min = MIN_SHARE * sum;
        let pair = weights[index] + weights[index + 1];
        if pair < 2.0 * min {
            return;
        }
        let a = (weights[index] + delta / usable * sum).clamp(min, pair - min);
        weights[index] = a;
        weights[index + 1] = pair - a;
    }
}

/// The side of `rect` nearest to `p`: where a tab dropped there would go.
pub fn nearest_edge(rect: Rect, p: egui::Pos2) -> Edge {
    let fx = ((p.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
    let fy = ((p.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
    let options = [(fx, Edge::Left), (1.0 - fx, Edge::Right), (fy, Edge::Top), (1.0 - fy, Edge::Bottom)];
    options.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, e)| e).unwrap_or(Edge::Right)
}

/// The part of `rect` a tab dropped on `edge` would fill.
pub fn drop_zone(rect: Rect, edge: Edge) -> Rect {
    match edge {
        Edge::Left => Rect::from_min_size(rect.min, vec2(rect.width() / 2.0, rect.height())),
        Edge::Right => Rect::from_min_size(pos2(rect.center().x, rect.top()), vec2(rect.width() / 2.0, rect.height())),
        Edge::Top => Rect::from_min_size(rect.min, vec2(rect.width(), rect.height() / 2.0)),
        Edge::Bottom => Rect::from_min_size(pos2(rect.left(), rect.center().y), vec2(rect.width(), rect.height() / 2.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0))
    }

    #[test]
    fn a_pair_fills_the_area_with_a_strip_between() {
        let (panes, dividers) = Node::pair(1, 2).layout(area());
        assert_eq!(panes.len(), 2);
        assert_eq!(dividers.len(), 1);
        let (a, b) = (panes[0].1, panes[1].1);
        assert!((a.width() + GAP + b.width() - 1000.0).abs() < 0.01);
        assert!((b.left() - a.right() - GAP).abs() < 0.01);
        assert_eq!(a.height(), 600.0);
    }

    #[test]
    fn dropping_on_the_same_side_adds_a_neighbour_and_halves_the_room() {
        let mut n = Node::pair(1, 2);
        assert!(n.insert(2, 3, Edge::Right));
        assert_eq!(n.leaves(), vec![1, 2, 3]);
        let (panes, _) = n.layout(area());
        // 1 keeps its half, 2 and 3 share the other half
        assert!((panes[0].1.width() - panes[1].1.width() * 2.0).abs() < 1.0);
        assert!((panes[1].1.width() - panes[2].1.width()).abs() < 0.01);
    }

    #[test]
    fn dropping_on_another_side_stacks() {
        let mut n = Node::pair(1, 2);
        assert!(n.insert(2, 3, Edge::Bottom));
        assert_eq!(n.leaves(), vec![1, 2, 3]);
        let (panes, dividers) = n.layout(area());
        let (two, three) = (panes[1].1, panes[2].1);
        assert!(three.top() > two.bottom());
        assert_eq!(two.left(), three.left());
        assert_eq!(dividers.len(), 2);
    }

    #[test]
    fn a_single_tab_becomes_a_pair() {
        let mut n = Node::Leaf(7);
        assert!(n.insert(7, 8, Edge::Left));
        assert_eq!(n.leaves(), vec![8, 7]);
        assert!(!n.insert(99, 1, Edge::Left));
    }

    #[test]
    fn removing_collapses_what_is_left() {
        let mut n = Node::pair(1, 2);
        n.insert(2, 3, Edge::Bottom);
        let n = n.remove(3).unwrap();
        assert_eq!(n, Node::pair(1, 2));
        assert_eq!(n.remove(2), Some(Node::Leaf(1)));
        assert_eq!(Node::Leaf(1).remove(1), None);
    }

    #[test]
    fn dragging_a_strip_moves_the_edge_and_stops_before_closing() {
        let mut n = Node::pair(1, 2);
        let (_, d) = n.layout(area());
        let d = d[0].clone();
        n.resize(&d.path, d.index, 100.0, d.usable);
        let (panes, _) = n.layout(area());
        assert!((panes[0].1.width() - (d.usable / 2.0 + 100.0)).abs() < 0.5);
        // far too much: the other side keeps its minimum
        n.resize(&d.path, d.index, 5000.0, d.usable);
        let (panes, _) = n.layout(area());
        assert!(panes[1].1.width() >= d.usable * MIN_SHARE - 0.5);
        n.resize(&d.path, d.index, -9000.0, d.usable);
        let (panes, _) = n.layout(area());
        assert!(panes[0].1.width() >= d.usable * MIN_SHARE - 0.5);
    }

    #[test]
    fn strips_inside_a_nested_split_find_their_split() {
        let mut n = Node::pair(1, 2);
        n.insert(2, 3, Edge::Bottom);
        let (_, dividers) = n.layout(area());
        let inner = dividers.iter().find(|d| d.axis == Axis::Col).unwrap().clone();
        assert_eq!(inner.path, vec![1]);
        n.resize(&inner.path, inner.index, 60.0, inner.usable);
        let (panes, _) = n.layout(area());
        assert!(panes[1].1.height() > panes[2].1.height());
    }

    #[test]
    fn the_nearest_side_decides() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        assert_eq!(nearest_edge(r, pos2(10.0, 150.0)), Edge::Left);
        assert_eq!(nearest_edge(r, pos2(390.0, 150.0)), Edge::Right);
        assert_eq!(nearest_edge(r, pos2(200.0, 5.0)), Edge::Top);
        assert_eq!(nearest_edge(r, pos2(200.0, 295.0)), Edge::Bottom);
        assert_eq!(drop_zone(r, Edge::Left).width(), 200.0);
        assert_eq!(drop_zone(r, Edge::Bottom).top(), 150.0);
    }
}
