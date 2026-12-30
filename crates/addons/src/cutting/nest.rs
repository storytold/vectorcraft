//! Nesting: the parts packed on a sheet.

#[cfg(test)]
mod tests;

use craft_nest::Skyline;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

/// How far a box may reach past the sheet's edge and still fit (rounding).
pub const EPS: f64 = 1e-9;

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
