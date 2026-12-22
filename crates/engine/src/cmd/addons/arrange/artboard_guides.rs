//! Add Artboard Guides (`addon.arrange.artboardGuides`): a rectangular guide around each chosen
//! artboard, `offset` outside its edges (inside when negative), on a top-level layer named
//! Artboard Guides. Its dialog is the UI's.

#[cfg(test)]
mod tests;

use std::collections::HashSet;

use craft_geom::{Anchor, PathData, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::super::super::panelcmds::{artboard_at, listed_artboards};
use super::super::super::{CommandSpec, bad, cmd, has_doc, switch_or};
use super::{LIMIT, number_in};
use crate::sanity::rect_in_range;
use crate::{DocState, Result, Session};

/// The command.
pub(crate) const COMMAND: &str = "addon.arrange.artboardGuides";
/// The top-level layer the guides go on, made when the document has none of that name.
pub(crate) const LAYER: &str = "Artboard Guides";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.arrange.artboardGuides",
        "Add Artboard Guides",
        ["Object", "Plug-ins", "Arrange Tools"],
        None,
        "{offset?: pt −1000000..1000000 (0: on the artboard's edges; more than 0 outside them, less than 0 inside), artboards?: [index…] (0-based; default: the active artboard, `artboard`), artboard?: index (the active artboard, which the app passes; default the view's, which the journal then records as `artboard` for a replay), all?: false (true: every artboard; not with `artboards`)} add a rectangular guide path around each of those artboards, `offset` from its edges, as one undo step. The guides go on the topmost top-level layer named Artboard Guides, which keeps its lock and visibility; a new one is made above the others when there is none. The guide paths have the current paint (Release Guides makes them paths with it). A guide anywhere in that layer with the same rectangle is not added again, and a run that adds none makes no step. It is an error when an inset leaves an artboard no width or no height, and when an edge of a guide would lie past the document's coordinate limit (4,000,000 pt from the origin along either axis on a standard canvas, 1,000,000,000 pt on an infinite canvas). Off without artboards → {ids, layer: id (null when nothing was added and there is no such layer), skipped (guides already there)}",
        has_artboards,
        artboard_guides
    )]
}

/// A document with at least one artboard is open.
fn has_artboards(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if s.doc().map_err(|e| e.to_string())?.doc.artboards.is_empty() { Err("the document has no artboards".into()) } else { Ok(()) }
}

/// The index of the view's active artboard ([`DocState::active_artboard`]): when the document no
/// longer has it, the artboard the document opened on, else the first.
fn active_artboard(st: &DocState) -> usize {
    let d = &st.doc;
    let at = |id: Option<u32>| id.and_then(|id| d.artboards.iter().position(|a| a.id == id));
    at(st.active_artboard).or_else(|| at(d.opened_artboard)).unwrap_or(0)
}

/// The topmost top-level layer named [`LAYER`].
fn guide_layer(d: &Document) -> Option<NodeId> {
    d.layers.iter().rev().find(|l| matches!(l.kind, NodeKind::Layer { .. }) && l.name.as_deref() == Some(LAYER)).map(|l| l.id)
}

/// `r`'s corners as an exact hash key, whichever way round `r` runs.
fn rect_key(r: Rect) -> [u64; 4] {
    let r = r.abs();
    [r.x0, r.y0, r.x1, r.y1].map(|v| if v == 0.0 { 0 } else { v.to_bits() })
}

#[cfg(test)]
thread_local! {
    static GUIDE_NODES_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn guide_rectangles(d: &Document, layer: Option<NodeId>) -> HashSet<[u64; 4]> {
    let mut rects = HashSet::new();
    if let Some(n) = layer.and_then(|id| d.node(id)) {
        n.walk(&mut |c| {
            #[cfg(test)]
            GUIDE_NODES_VISITED.with(|count| count.set(count.get() + 1));
            // The anchors' bounds: `traces` only accepts segments that stay between their anchors.
            if let NodeKind::Path { path, guide: true, .. } = &c.kind
                && let [sp] = &path.subpaths[..]
                && let Some(first) = sp.anchors.first()
            {
                let r = sp.anchors.iter().fold(Rect::from_points(first.p, first.p), |r, a| r.union_pt(a.p));
                let corners = [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
                if traces(path, &corners) {
                    rects.insert(rect_key(r));
                }
            }
        });
    }
    rects
}

/// Does the segment from `a` to `b` run straight along a horizontal or vertical line, from `a` to `b`
/// without turning back? Its handles lie on that line, and the curve's position along it never reverses.
fn straight(a: &Anchor, b: &Anchor) -> bool {
    let along = |f: fn(Point) -> f64, g: fn(Point) -> f64| {
        if [a.h_out, b.h_in].iter().any(|h| g(*h) != g(a.p)) || g(a.p) != g(b.p) {
            return false;
        }
        let s = (f(b.p) - f(a.p)).signum();
        let [p0, p1, p2, p3] = [a.p, a.h_out, b.h_in, b.p].map(|p| f(p) * s);
        // The derivative along the line, as a quadratic Bernstein form: never negative on [0, 1].
        let (u, v, w) = (p1 - p0, p2 - p1, p3 - p2);
        let curve = u - 2.0 * v + w;
        let vertex = if curve > 0.0 && (0.0..=1.0).contains(&((u - v) / curve)) { u - (u - v) * (u - v) / curve } else { 0.0 };
        u >= 0.0 && w >= 0.0 && vertex >= 0.0
    };
    if a.p == b.p {
        return a.h_out == a.p && b.h_in == a.p;
    }
    along(|p| p.x, |p| p.y) || along(|p| p.y, |p| p.x)
}

/// Is `path` one closed run of straight segments through `corners`, from any corner, either way round?
fn traces(path: &PathData, corners: &[Point; 4]) -> bool {
    let [sp] = &path.subpaths[..] else { return false };
    if !sp.closed || sp.anchors.len() < 4 {
        return false;
    }
    let n = sp.anchors.len();
    if (0..n).any(|i| !straight(&sp.anchors[i], &sp.anchors[(i + 1) % n])) {
        return false;
    }
    // A last anchor on the first one only closes the path: the check above has kept its handles on that
    // point, so the corners are read without it.
    let m = if sp.anchors[n - 1].p == sp.anchors[0].p { n - 1 } else { n };
    let points: Vec<Point> = sp
        .anchors
        .iter()
        .take(m)
        .enumerate()
        .filter_map(|(i, a)| {
            let prev = sp.anchors[(i + m - 1) % m].p;
            let next = sp.anchors[(i + 1) % m].p;
            let interior = (prev.x == a.p.x && a.p.x == next.x && a.p.y > prev.y.min(next.y) && a.p.y < prev.y.max(next.y))
                || (prev.y == a.p.y && a.p.y == next.y && a.p.x > prev.x.min(next.x) && a.p.x < prev.x.max(next.x));
            (!interior).then_some(a.p)
        })
        .collect();
    let [first, second, _, _] = &points[..] else { return false };
    let (Some(start), Some(next)) = (corners.iter().position(|c| c == first), corners.iter().position(|c| c == second)) else {
        return false;
    };
    // 1 runs the way `corners` does, 3 the other way.
    let step = (next + 4 - start) % 4;
    (step == 1 || step == 3) && points.iter().enumerate().all(|(k, p)| *p == corners[(start + k * step) % 4])
}

fn artboard_guides(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = COMMAND;
    let offset = number_in(p, "offset", 0.0, (-LIMIT, LIMIT), C)?;
    let all = switch_or(p, "all", false, C)?;
    let listed = p.get("artboards").filter(|v| !v.is_null());
    if all && listed.is_some() {
        return Err(bad(C, "give `all` or `artboards`, not both"));
    }
    let st = s.doc()?;
    let d = &st.doc;
    if d.artboards.is_empty() {
        return Err(bad(C, "the document has no artboards"));
    }
    // The active artboard: the one the app passes, else the view's, recorded for a replay.
    let active = artboard_at(d, p, "artboard", C)?;
    let indices: Vec<usize> = match listed {
        Some(v) => listed_artboards(d, v, "artboards", C)?,
        None if all => (0..d.artboards.len()).collect(),
        None => vec![active.unwrap_or_else(|| active_artboard(st))],
    };
    if let (false, None, None, Some(&i)) = (all, listed, active, indices.first()) {
        s.note_journal("artboard", json!(i));
    }
    let st = s.doc()?;
    let d = &st.doc;
    let layer = guide_layer(d);
    let mut existing = guide_rectangles(d, layer);
    let (mut rects, mut skipped) = (Vec::with_capacity(indices.len()), 0);
    for i in indices {
        let Some(board) = d.artboards.get(i) else { continue };
        let r = board.rect.inflate(offset, offset);
        if !(r.width() > 0.0 && r.height() > 0.0) {
            return Err(bad(C, format!("the inset leaves artboard {i} ({}) no width or height", board.name)));
        }
        if !rect_in_range(r) {
            return Err(bad(C, "the guide would reach past the edge of the canvas"));
        }
        if !existing.insert(rect_key(r)) {
            skipped += 1;
        } else {
            rects.push(r);
        }
    }
    if rects.is_empty() {
        return Ok(json!({ "ids": [], "layer": layer.map(|l| l.0), "skipped": skipped }));
    }
    let look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);
    let (layer, ids) = s.edit("Add Artboard Guides", |d, _| {
        let layer = guide_layer(d).unwrap_or_else(|| d.add_layer(Some(LAYER)));
        let mut ids = Vec::with_capacity(rects.len());
        for r in &rects {
            let mut n = Node::path(d.alloc_id(), shapes::rectangle(*r), Default::default());
            look.apply(d, &mut n);
            if let NodeKind::Path { guide, .. } = &mut n.kind {
                *guide = true;
            }
            ids.push(d.insert(Some(layer), usize::MAX, n)?);
        }
        Ok((layer, ids))
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "layer": layer.0, "skipped": skipped }))
}
