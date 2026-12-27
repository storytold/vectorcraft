//! The colors of the art, and the swatch nearest to each.

use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, NodeId, NodeKind};

/// The most colours of the selection looked up.
const MAX_COLORS: usize = 100;

/// The solid colours and gradient stops of the fills (`fill`) and strokes (`stroke`) of `ids`, of
/// everything inside them and of their type, once each and at most [`MAX_COLORS`].
pub fn art_colors(d: &Document, ids: &[NodeId], fill: bool, stroke: bool) -> Vec<Color> {
    let mut out: Vec<Color> = vec![];
    let mut add = |p: &Paint| {
        let colors: Vec<Color> = match p {
            Paint::Solid { color, .. } => vec![*color],
            Paint::Gradient(g) => g.gradient.stops.iter().map(|s| s.color).collect(),
            _ => vec![],
        };
        for c in colors {
            if out.len() < MAX_COLORS && !out.contains(&c) {
                out.push(c);
            }
        }
    };
    for n in ids.iter().filter_map(|id| d.node(*id)) {
        n.walk(&mut |m| {
            for it in &m.appearance.items {
                if if it.is_fill() { fill } else { stroke } {
                    add(it.paint());
                }
            }
            if let NodeKind::Text(t) = &m.kind {
                for r in &t.runs {
                    if fill {
                        add(&r.style.fill);
                    }
                    if stroke {
                        add(&r.style.stroke);
                    }
                }
            }
        });
    }
    out
}
