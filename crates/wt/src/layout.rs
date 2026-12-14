//! Binary split tree for panes.

use crate::render::Rect;
use wt_config::Direction;

pub type PaneId = u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Axis {
    /// Children side by side (a on the left, b on the right).
    Horizontal,
    /// Children stacked (a on top, b below).
    Vertical,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Node {
    Leaf(PaneId),
    Split { axis: Axis, ratio: f32, a: Box<Node>, b: Box<Node> },
}

#[derive(Clone, Debug)]
pub struct Divider {
    /// Mouse hit area.
    pub hit: Rect,
    pub axis: Axis,
    /// Path from the root: false = child a, true = child b.
    pub path: Vec<bool>,
    /// The rect of the split node this divider belongs to.
    pub parent: Rect,
}

impl Node {
    pub fn leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { a, b, .. } => {
                a.leaves(out);
                b.leaves(out);
            }
        }
    }

    pub fn contains(&self, id: PaneId) -> bool {
        match self {
            Node::Leaf(i) => *i == id,
            Node::Split { a, b, .. } => a.contains(id) || b.contains(id),
        }
    }

    pub fn layout(&self, r: Rect, gap: f32, out: &mut Vec<(PaneId, Rect)>, dividers: &mut Vec<Divider>) {
        self.layout_inner(r, gap, out, dividers, &mut Vec::new());
    }

    fn layout_inner(&self, r: Rect, gap: f32, out: &mut Vec<(PaneId, Rect)>, dividers: &mut Vec<Divider>, path: &mut Vec<bool>) {
        match self {
            Node::Leaf(id) => out.push((*id, r)),
            Node::Split { axis, ratio, a, b } => {
                let (ra, rb, hit) = match axis {
                    Axis::Horizontal => {
                        let wa = ((r.w - gap) * ratio).round().max(1.0);
                        let wb = (r.w - gap - wa).max(1.0);
                        (
                            Rect::new(r.x, r.y, wa, r.h),
                            Rect::new(r.x + wa + gap, r.y, wb, r.h),
                            Rect::new(r.x + wa - 3.0, r.y, gap + 6.0, r.h),
                        )
                    }
                    Axis::Vertical => {
                        let ha = ((r.h - gap) * ratio).round().max(1.0);
                        let hb = (r.h - gap - ha).max(1.0);
                        (
                            Rect::new(r.x, r.y, r.w, ha),
                            Rect::new(r.x, r.y + ha + gap, r.w, hb),
                            Rect::new(r.x, r.y + ha - 3.0, r.w, gap + 6.0),
                        )
                    }
                };
                dividers.push(Divider { hit, axis: *axis, path: path.clone(), parent: r });
                path.push(false);
                a.layout_inner(ra, gap, out, dividers, path);
                path.pop();
                path.push(true);
                b.layout_inner(rb, gap, out, dividers, path);
                path.pop();
            }
        }
    }

    /// Replace leaf `target` with a split containing it and `new_id`.
    pub fn split_leaf(&mut self, target: PaneId, new_id: PaneId, axis: Axis, new_second: bool) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                let (a, b) = if new_second { (target, new_id) } else { (new_id, target) };
                *self = Node::Split { axis, ratio: 0.5, a: Box::new(Node::Leaf(a)), b: Box::new(Node::Leaf(b)) };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split_leaf(target, new_id, axis, new_second) || b.split_leaf(target, new_id, axis, new_second),
        }
    }

    /// Remove a leaf; returns the remaining tree (None if it was the only leaf).
    pub fn remove(self, id: PaneId) -> Option<Node> {
        match self {
            Node::Leaf(i) => {
                if i == id {
                    None
                } else {
                    Some(Node::Leaf(i))
                }
            }
            Node::Split { axis, ratio, a, b } => {
                if !a.contains(id) && !b.contains(id) {
                    return Some(Node::Split { axis, ratio, a, b });
                }
                let (na, nb) = (a.remove(id), b.remove(id));
                match (na, nb) {
                    (None, None) => None,
                    (Some(x), None) | (None, Some(x)) => Some(x),
                    (Some(x), Some(y)) => Some(Node::Split { axis, ratio, a: Box::new(x), b: Box::new(y) }),
                }
            }
        }
    }

    pub fn set_ratio_at(&mut self, path: &[bool], ratio: f32) {
        match self {
            Node::Split { ratio: r, a, b, .. } => match path.split_first() {
                None => *r = ratio.clamp(0.08, 0.92),
                Some((false, rest)) => a.set_ratio_at(rest, ratio),
                Some((true, rest)) => b.set_ratio_at(rest, ratio),
            },
            Node::Leaf(_) => {}
        }
    }

    /// Nudge the divider nearest to `target` in direction `dir` by `delta` (fraction).
    pub fn resize(&mut self, target: PaneId, dir: Direction, delta: f32) -> bool {
        let want = match dir {
            Direction::Left | Direction::Right => Axis::Horizontal,
            _ => Axis::Vertical,
        };
        let sign = match dir {
            Direction::Right | Direction::Down => 1.0,
            _ => -1.0,
        };
        self.resize_inner(target, want, sign * delta)
    }

    fn resize_inner(&mut self, target: PaneId, want: Axis, delta: f32) -> bool {
        match self {
            Node::Leaf(_) => false,
            Node::Split { axis, ratio, a, b } => {
                // Prefer the deepest matching ancestor.
                let in_a = a.contains(target);
                let in_b = b.contains(target);
                if !in_a && !in_b {
                    return false;
                }
                let child_done = if in_a { a.resize_inner(target, want, delta) } else { b.resize_inner(target, want, delta) };
                if child_done {
                    return true;
                }
                if *axis == want {
                    *ratio = (*ratio + delta).clamp(0.08, 0.92);
                    return true;
                }
                false
            }
        }
    }

    pub fn swap(&mut self, x: PaneId, y: PaneId) {
        match self {
            Node::Leaf(i) => {
                if *i == x {
                    *i = y
                } else if *i == y {
                    *i = x
                }
            }
            Node::Split { a, b, .. } => {
                a.swap(x, y);
                b.swap(x, y);
            }
        }
    }
}

/// Find the neighbouring pane in `dir` using laid-out rects.
pub fn neighbor(rects: &[(PaneId, Rect)], from: PaneId, dir: Direction) -> Option<PaneId> {
    let cur = rects.iter().find(|(id, _)| *id == from)?.1;
    let (cx, cy) = (cur.x + cur.w / 2.0, cur.y + cur.h / 2.0);
    let mut best: Option<(f32, PaneId)> = None;
    for (id, r) in rects {
        if *id == from {
            continue;
        }
        let (ok, dist, overlap) = match dir {
            Direction::Left => (r.x + r.w <= cur.x + 2.0, cur.x - (r.x + r.w), overlap(cur.y, cur.y + cur.h, r.y, r.y + r.h)),
            Direction::Right => (r.x >= cur.x + cur.w - 2.0, r.x - (cur.x + cur.w), overlap(cur.y, cur.y + cur.h, r.y, r.y + r.h)),
            Direction::Up => (r.y + r.h <= cur.y + 2.0, cur.y - (r.y + r.h), overlap(cur.x, cur.x + cur.w, r.x, r.x + r.w)),
            Direction::Down => (r.y >= cur.y + cur.h - 2.0, r.y - (cur.y + cur.h), overlap(cur.x, cur.x + cur.w, r.x, r.x + r.w)),
            _ => (false, 0.0, 0.0),
        };
        if !ok || overlap <= 0.0 {
            continue;
        }
        let (rx, ry) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let score = dist.max(0.0) * 1000.0 + ((rx - cx).abs() + (ry - cy).abs());
        if best.is_none_or(|(s, _)| score < s) {
            best = Some((score, *id));
        }
    }
    best.map(|(_, id)| id)
}

fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    a1.min(b1) - a0.max(b0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects(n: &Node) -> Vec<(PaneId, Rect)> {
        let mut out = Vec::new();
        let mut d = Vec::new();
        n.layout(Rect::new(0.0, 0.0, 1000.0, 600.0), 2.0, &mut out, &mut d);
        out
    }

    #[test]
    fn split_and_layout() {
        let mut n = Node::Leaf(1);
        assert!(n.split_leaf(1, 2, Axis::Horizontal, true));
        assert!(n.split_leaf(2, 3, Axis::Vertical, true));
        let r = rects(&n);
        assert_eq!(r.len(), 3);
        let r1 = r.iter().find(|(i, _)| *i == 1).unwrap().1;
        let r2 = r.iter().find(|(i, _)| *i == 2).unwrap().1;
        let r3 = r.iter().find(|(i, _)| *i == 3).unwrap().1;
        assert!(r1.x == 0.0 && r1.h == 600.0);
        assert!(r2.x > r1.x + r1.w && r3.y > r2.y);
        // No overlaps, full coverage on the right half.
        assert!((r2.h + r3.h + 2.0 - 600.0).abs() < 1.0);
    }

    #[test]
    fn remove_collapses_parent() {
        let mut n = Node::Leaf(1);
        n.split_leaf(1, 2, Axis::Horizontal, true);
        n.split_leaf(2, 3, Axis::Vertical, true);
        let n = n.remove(2).unwrap();
        let mut ids = Vec::new();
        n.leaves(&mut ids);
        assert_eq!(ids, vec![1, 3]);
        let n = n.remove(1).unwrap();
        assert!(matches!(n, Node::Leaf(3)));
        assert!(n.remove(3).is_none());
    }

    #[test]
    fn neighbors_by_direction() {
        let mut n = Node::Leaf(1);
        n.split_leaf(1, 2, Axis::Horizontal, true);
        n.split_leaf(2, 3, Axis::Vertical, true);
        let r = rects(&n);
        assert_eq!(neighbor(&r, 1, Direction::Right), Some(2));
        assert_eq!(neighbor(&r, 2, Direction::Down), Some(3));
        assert_eq!(neighbor(&r, 3, Direction::Up), Some(2));
        assert_eq!(neighbor(&r, 3, Direction::Left), Some(1));
        assert_eq!(neighbor(&r, 1, Direction::Left), None);
    }

    #[test]
    fn resize_moves_divider() {
        let mut n = Node::Leaf(1);
        n.split_leaf(1, 2, Axis::Horizontal, true);
        let before = rects(&n)[0].1.w;
        assert!(n.resize(1, Direction::Right, 0.1));
        assert!(rects(&n)[0].1.w > before);
        assert!(!n.resize(1, Direction::Down, 0.1)); // no vertical split to move
    }

    #[test]
    fn divider_path_roundtrip() {
        let mut n = Node::Leaf(1);
        n.split_leaf(1, 2, Axis::Horizontal, true);
        n.split_leaf(2, 3, Axis::Vertical, true);
        let mut out = Vec::new();
        let mut d = Vec::new();
        n.layout(Rect::new(0.0, 0.0, 1000.0, 600.0), 2.0, &mut out, &mut d);
        let inner = d.iter().find(|x| x.axis == Axis::Vertical).unwrap().clone();
        n.set_ratio_at(&inner.path, 0.25);
        let r = rects(&n);
        let r2 = r.iter().find(|(i, _)| *i == 2).unwrap().1;
        assert!((r2.h - 149.0).abs() < 2.0, "h={}", r2.h);
    }
}
