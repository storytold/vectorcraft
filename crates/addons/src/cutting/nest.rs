//! Nesting: the parts packed on a sheet.

#[cfg(test)]
mod tests;

use std::collections::VecDeque;

use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

/// How far a box may reach past the sheet's edge and still fit (rounding).
pub const EPS: f64 = 1e-9;

/// One stretch of a skyline: from `x`, `w` wide, filled down to `y`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    x: f64,
    w: f64,
    y: f64,
}

/// Bottom-left packing of boxes on a skyline: a strip `width` wide and `height` deep
/// (`f64::INFINITY` for a roll), whose filled part is the spans' outline along its top.
struct Skyline {
    spans: Vec<Span>,
    width: f64,
    height: f64,
}

impl Skyline {
    fn new(width: f64, height: f64) -> Self {
        Skyline { spans: vec![Span { x: 0.0, w: width, y: 0.0 }], width, height }
    }

    /// Where a box `w` × `h` goes: at the left edge of a span, as high as the spans under it
    /// allow, choosing the place where its bottom edge is highest and then furthest left. `None`
    /// when it fits nowhere. The spans under the box at each span are a window whose two ends only
    /// move right, and `window` holds the indices in it whose depth no later span in it reaches, so
    /// its front is the deepest: one call takes time in proportion to the number of spans.
    fn find(&self, w: f64, h: f64) -> Option<(f64, f64)> {
        let mut best: Option<(f64, f64)> = None;
        let mut window: VecDeque<usize> = VecDeque::new();
        let mut end = 0;
        for (i, s) in self.spans.iter().enumerate() {
            if s.x + w > self.width + EPS {
                break;
            }
            while window.front().is_some_and(|&j| j < i) {
                window.pop_front();
            }
            end = end.max(i);
            while let Some(t) = self.spans.get(end)
                && (end == i || t.x < s.x + w - EPS)
            {
                while window.back().and_then(|&j| self.spans.get(j)).is_some_and(|b| b.y <= t.y) {
                    window.pop_back();
                }
                window.push_back(end);
                end += 1;
            }
            let y = window.front().and_then(|&j| self.spans.get(j)).map_or(0.0, |t| t.y.max(0.0));
            if y + h > self.height + EPS {
                continue;
            }
            // The box is `h` tall at every place, so the place with the highest bottom edge is the
            // place with the highest top edge.
            if best.is_none_or(|(bx, by)| y < by - EPS || ((y - by).abs() <= EPS && s.x < bx)) {
                best = Some((s.x, y));
            }
        }
        best
    }

    /// Fills the skyline down to `y + h` from `x` across `w`.
    fn place(&mut self, x: f64, y: f64, w: f64, h: f64) {
        if w <= 0.0 {
            return;
        }
        let end = x + w;
        let mut out = Vec::with_capacity(self.spans.len() + 2);
        let mut added = false;
        for s in &self.spans {
            let s_end = s.x + s.w;
            if s_end <= x || s.x >= end {
                out.push(*s);
                continue;
            }
            if s.x < x {
                out.push(Span { x: s.x, w: x - s.x, y: s.y });
            }
            if !added {
                out.push(Span { x, w, y: y + h });
                added = true;
            }
            if s_end > end {
                out.push(Span { x: end, w: s_end - end, y: s.y });
            }
        }
        // Neighbors filled to the same depth are one span.
        let mut merged: Vec<Span> = Vec::with_capacity(out.len());
        for s in out {
            match merged.last_mut() {
                Some(l) if l.y == s.y => l.w = s.x + s.w - l.x,
                _ => merged.push(s),
            }
        }
        self.spans = merged;
    }
}

/// One box to pack: its width and height as it stands, and when it may turn, as it is turned.
pub type Sizes = ((f64, f64), Option<(f64, f64)>);

/// The side a box is ordered by: its height, or its longest side when it may turn.
fn lead(b: &Sizes) -> (f64, f64) {
    let ((w, h), turned) = *b;
    if turned.is_some() { (w.max(h), w.min(h)) } else { (h, w) }
}

/// Packs `boxes` onto a strip `width` wide and `height` deep, the tallest first (a box that may
/// turn by its longest side; then the widest, then in their order), each where [`Skyline::find`]
/// puts it, turned when that puts its bottom edge higher (then further left), or when only the
/// turned box fits. Gives each box's top-left corner and whether it is turned, or `None` for a box
/// that does not fit.
pub fn pack(boxes: &[Sizes], width: f64, height: f64) -> Vec<Option<(f64, f64, bool)>> {
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|&a, &b| {
        let (la, lb) = (lead(&boxes[a]), lead(&boxes[b]));
        lb.0.total_cmp(&la.0).then(lb.1.total_cmp(&la.1))
    });
    let mut sky = Skyline::new(width, height);
    let mut at = vec![None; boxes.len()];
    for i in order {
        let Some(&((w, h), turned)) = boxes.get(i) else { continue };
        let mut best = sky.find(w, h).map(|(x, y)| (x, y, false, w, h));
        if let Some((tw, th)) = turned
            && let Some((x, y)) = sky.find(tw, th)
        {
            let better = best.is_none_or(|(bx, by, _, _, bh)| {
                let (was, now) = (by + bh, y + th);
                now < was - EPS || ((now - was).abs() <= EPS && x < bx - EPS)
            });
            if better {
                best = Some((x, y, true, tw, th));
            }
        }
        if let Some((x, y, t, bw, bh)) = best {
            sky.place(x, y, bw, bh);
            if let Some(slot) = at.get_mut(i) {
                *slot = Some((x, y, t));
            }
        }
    }
    at
}

/// Whether `id` is a path of a pixel-aligned compound path.
pub fn in_aligned_compound(d: &Document, id: NodeId) -> bool {
    d.parent_of(id).and_then(|p| d.node(p)).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }) && n.extras().pixel_aligned)
}

/// Whether moving `id` snaps it, or an object in it, to the pixel grid: it, an object it holds or
/// the art of a linked opacity mask in it is pixel-aligned, or it is a path of a pixel-aligned
/// compound path.
pub fn snaps(d: &Document, id: NodeId) -> bool {
    if in_aligned_compound(d, id) {
        return true;
    }
    let mut stack: Vec<&Node> = d.node(id).into_iter().collect();
    while let Some(n) = stack.pop() {
        if n.extras().pixel_aligned {
            return true;
        }
        stack.extend(n.children().map_or(&[][..], Vec::as_slice).iter().map(|c| &**c));
        if let Some(m) = n.extras().mask.as_ref()
            && m.linked
        {
            stack.push(&*m.art);
        }
    }
    false
}
