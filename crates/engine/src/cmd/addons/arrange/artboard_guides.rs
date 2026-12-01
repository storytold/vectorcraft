//! Add Artboard Guides (`addon.arrange.artboardGuides`): a rectangular guide around each chosen
//! artboard, `offset` outside its edges (inside when negative), on a top-level layer named
//! Artboard Guides. Its dialog is the UI's.

#[cfg(test)]
mod tests;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_geom::{PathData, Point, Rect, shapes};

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
        "{offset?: pt −1000000..1000000 (0: on the artboard's edges; more than 0 outside them, less than 0 inside), artboards?: [index…] (0-based; default: the active artboard, `artboard`), artboard?: index (the active artboard, which the app passes; default the view's, which the journal then records as `artboard` for a replay), all?: false (true: every artboard; not with `artboards`)} add a rectangular guide path around each of those artboards, `offset` from its edges, as one undo step. The guides go on the topmost top-level layer named Artboard Guides, which keeps its lock and visibility; a new one is made above the others when there is none. The guide paths have the current paint (Release Guides makes them paths with it). A guide anywhere in that layer with the same rectangle is not added again, and a run that adds none makes no step. It is an error when an inset leaves an artboard no width or no height, and when an edge of a guide would lie more than 4,000,000 pt from the origin along either axis. Off without artboards → {ids, layer: id (null when nothing was added and there is no such layer), skipped (guides already there)}",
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

/// Does `layer` already hold a guide path with `rect`'s four corners, starting at any corner and
/// running either way round?
fn holds_guide(d: &Document, layer: Option<NodeId>, rect: Rect) -> bool {
    let r = rect.abs();
    let corners = [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
    layer.and_then(|id| d.node(id)).is_some_and(|n| {
        n.try_walk(&mut |c| {
            if matches!(&c.kind, NodeKind::Path { path: p, guide: true, .. } if traces(p, &corners)) {
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        })
        .is_break()
    })
}

/// Is `path` one closed run of straight segments through `corners`, from any corner, either way round?
fn traces(path: &PathData, corners: &[Point; 4]) -> bool {
    let [sp] = &path.subpaths[..] else { return false };
    if !sp.closed || sp.anchors.len() != 4 {
        return false;
    }
    let mut anchors = sp.anchors.iter();
    let (Some(first), Some(second)) = (anchors.next(), anchors.next()) else { return false };
    if sp.anchors.iter().any(|a| a.h_in != a.p || a.h_out != a.p) {
        return false;
    }
    let (Some(start), Some(next)) = (corners.iter().position(|&c| c == first.p), corners.iter().position(|&c| c == second.p)) else {
        return false;
    };
    // 1 runs the way `corners` does, 3 the other way.
    let step = (next + 4 - start) % 4;
    (step == 1 || step == 3) && sp.anchors.iter().enumerate().all(|(k, a)| a.p == corners[(start + k * step) % 4])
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
        if holds_guide(d, layer, r) || rects.contains(&r) {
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
