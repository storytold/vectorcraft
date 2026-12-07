//! Cutter output: `cut.preview` and `cut.export` lay the selected paths out on a cutter's media
//! ([`vectorcraft_cut`]), and give the toolpaths with their length and time, or the program in a
//! cutter language. Neither changes the document.
//!
//! `cut.marks` adds registration marks for print and cut on a locked top-level layer named
//! [`MARKS_LAYER`] that carries [`MARKS_KEY`]. While that layer is visible and holds marks, the cut
//! commands read the marks from where they lie: the cut follows the printed page and the program
//! searches for the marks. The layer's objects are never cut.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_cut::marks::{self, Mark};
use vectorcraft_cut::{Generation, Language, Layout, Limits, MM_PER_PT, MarkSystem, Marks, Options, Origin, Plan, PrintAndCut};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, LineCap, Node, NodeId, NodeKind, StrokeAlign};
use vectorcraft_geom::{Anchor, AnchorKind, PathData, Point, Rect, SubPath, shapes};

use super::panelcmds::artboard_at;
use super::{CommandSpec, Result, Session, bad, checked_ids_or_selection, cmd, finite_numbers, has_doc, index_opt, number_or, switch_or, text_param};

/// The name of the top-level layer `cut.marks` makes for the registration marks.
pub(crate) const MARKS_LAYER: &str = "Registration Marks";

/// The time estimate's speed by default, mm per second.
const DEFAULT_SPEED: f64 = 100.0;
/// The speeds the time estimate takes, mm per second.
const SPEED: std::ops::RangeInclusive<f64> = 1.0..=10_000.0;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "cut.preview",
            "Preview Cut",
            [],
            None,
            "{ids?: [object ids] (default: the selection), tolerance?: mm (0.05; from 0.005 to 1; how far a flattened curve may lie from the curve on the media), origin?: \"corner\"|\"center\" (corner; the point of the laid-out design's box that position places), position?: [x, y] mm from the media's top-left corner (x right and y down; default [0, 0]), scale?: 1 (from 0.01 to 100), rotation?: degrees clockwise (0; from -360 to 360), mirrorHorizontal?: false, mirrorVertical?: false, copies?: 1 (from 1 to 1000), columns?: copies in a row (default: every copy in one row; from 1 to 1000), spacing?: mm between copies (5; from 0 to 10000), passes?: 1 (from 1 to 10), overcut?: mm past sharp corners (0; from 0 to 2), mediaWidth?: mm (from 1 to 100000; unchecked when left out), mediaLength?: mm (as mediaWidth), maxPasses?: the most passes the machine takes (from 1 to 10; unchecked when left out), maxOvercut?: the largest overcut the machine takes in mm (from 0 to 2; unchecked when left out), language?: \"hpgl\"|\"gpgl\"|\"silhouette\" (hpgl; with registration marks: silhouette, and the others are refused; travel starts at the language's origin, the bottom-left corner for hpgl, the top-left for gpgl and silhouette, and the first registration mark for silhouette with marks, and gpgl and silhouette end with a head-up move below the cut, counted in travel), speed?: mm per second for the time estimate (100; from 1 to 10000)} how the visible paths among the objects would be cut, laid out on the media; changes nothing → {paths: [[[x, y]…]…] the toolpaths in cut order (document points; each pass and the overcut included), travel: [[[x, y], [x, y]]…] the head-up moves (document points), pathCount, cutLength: mm, travelLength: mm, seconds, bounds: [x0, y0, x1, y1] mm from the media's top-left corner, or with registration marks from the first mark's top-left corner, registration: {system, origin: [x, y] mm of the first mark from the artboard's top-left corner, width: mm, length: mm}, or null without registration marks, warnings}",
            has_doc,
            preview
        ),
        cmd!(
            "cut.export",
            "Export Cut File",
            [],
            None,
            "{path?: the file to write (without it the bytes come back as dataBase64), acknowledgeLoss?: false (true to write over the file the document was read from when reading it left things out; refused otherwise), language?: \"hpgl\"|\"gpgl\"|\"silhouette\" (hpgl; with registration marks: silhouette, the only one with a mark search, and the others are refused), generation?: \"legacy\"|\"cameo3\"|\"cameo4\" (cameo4; the Silhouette machine generation, silhouette only), …the layout and cutting keys of cut.preview} writes the cut of the visible paths among the objects as a cutter program, refusing a job whose coordinates, rounded to the language's units, fall outside mediaWidth or mediaLength; changes nothing in the document. With registration marks the program searches for them before it cuts → {path?, dataBase64?, language, bytes, waitAtByte?: with registration marks, how many bytes go to the machine before it searches for them (a sender waits for the marks to be found before sending the rest), pathCount, cutLength: mm, seconds, warnings}",
            has_doc,
            export
        ),
        cmd!(
            "cut.marks",
            "Add Registration Marks",
            ["Object", "Cutting"],
            None,
            "{system?: \"silhouette\"|\"silhouette-4\" (silhouette: a 5 mm filled square at the top-left corner and 20 mm corner marks at the top-right and bottom-left; silhouette-4: 20 mm corner marks at all four corners, for machines with a four-mark search), margin?: mm from each artboard edge to the marks (10; from 0.25 to 100), artboard?: index (default the active artboard)} adds registration marks for print and cut around the artboard, in [Registration], on the locked top-level marks layer this command made, or on a new layer named Registration Marks above the others when there is none (another layer of that name is left alone and cut as art); everything on the marks layer, not only the marks, is replaced, and the layer is locked, shown, printed and not a template, as one undo step; no step is made only when the layer is already locked, shown, printed, not a template, not clipping, at full opacity in the Normal blending mode without an enabled opacity mask or effects, kept for the same artboard, and holds the same marks. While that layer is visible and holds marks, cut.preview and cut.export cut the art where it lies on the marks' artboard (the one they were put around while it still holds them), measured from the first mark, never cut the marks, and refuse layout keys set to anything but their defaults and art outside the marks; moving the marks moves the registration, and deleting them or hiding the layer clears it; a marks layer moved inside another layer, or a second one such as a duplicate, is an error in this command and the cut commands → {layer: id, ids, system, origin: [x, y] mm from the artboard's top-left corner, width: mm between the marks across, length: mm between the marks down, changed}",
            has_doc,
            add_marks
        ),
    ]
}

/// The data key ([`vectorcraft_doc::ObjectAttributes::data`]) that marks the layer `cut.marks`
/// made, its value the id of the artboard the marks were put around. A layer the user named
/// [`MARKS_LAYER`] without it is ordinary art.
pub(crate) const MARKS_KEY: &str = "vectorcraft-registration-marks";

/// The value of [`MARKS_KEY`] on `node`, when it is a layer that carries the key.
fn marks_value(node: &Node) -> Option<&str> {
    if !matches!(node.kind, NodeKind::Layer { .. }) {
        return None;
    }
    let attrs = node.extras().attrs.as_deref()?;
    attrs.data.iter().find(|(k, _)| k == MARKS_KEY).map(|(_, v)| v.as_str())
}

/// The id of the artboard `layer` holds registration marks for, when `layer` is the marks layer
/// and the key's value is an artboard id.
fn marks_artboard(layer: &Node) -> Option<u32> {
    marks_value(layer)?.parse().ok()
}

/// The layer that `cut.marks` made: the layer that carries [`MARKS_KEY`], whatever its value. An
/// error when such a layer lies inside another layer, or when more than one carries the key (a
/// duplicated marks layer), since the cut could not tell which marks to follow and to leave uncut.
fn marks_layer(d: &Document, cmd: &str) -> Result<Option<NodeId>> {
    let (mut found, mut count, mut nested) = (None, 0usize, false);
    d.walk(|n| {
        if marks_value(n).is_some() {
            count += 1;
            nested |= !d.layers.iter().any(|l| l.id == n.id);
            found = Some(n.id);
        }
    });
    if nested {
        return Err(bad(cmd, "the Registration Marks layer is inside another layer: move it back to the top level"));
    }
    if count > 1 {
        return Err(bad(cmd, "the document has more than one Registration Marks layer made by Add Registration Marks: delete the extra ones"));
    }
    Ok(found)
}

/// The index of the view's active artboard: when the document no longer has it, the artboard the
/// document opened on, else the first.
fn active_artboard(st: &crate::DocState) -> usize {
    let d = &st.doc;
    let at = |id: Option<u32>| id.and_then(|id| d.artboards.iter().position(|a| a.id == id));
    at(st.active_artboard).or_else(|| at(d.opened_artboard)).unwrap_or(0)
}

/// Page millimeters on the page at `origin` (points) to document points.
fn page_point(origin: Point, (x, y): (f64, f64)) -> Point {
    Point::new(origin.x + x / MM_PER_PT, origin.y + y / MM_PER_PT)
}

/// `mark` as a path on the page at `origin`: a square filled in Registration, a corner stroked in
/// it, so that the marks print on every plate.
fn mark_node(id: NodeId, origin: Point, mark: &Mark) -> Node {
    let mut n = match mark {
        Mark::Square([x0, y0, x1, y1]) => Node::path(
            id,
            shapes::rectangle(Rect::from_points(page_point(origin, (*x0, *y0)), page_point(origin, (*x1, *y1)))),
            Appearance::basic(Paint::registration(), Paint::None, 0.0),
        ),
        Mark::Corner(pts) => {
            let anchors = pts.iter().map(|&p| Anchor::corner(page_point(origin, p))).collect();
            Node::path(
                id,
                PathData::single(SubPath::new(anchors, false)),
                Appearance::basic(Paint::None, Paint::registration(), marks::STROKE_MM / MM_PER_PT),
            )
        }
    };
    n.name = Some("Registration Mark".into());
    n
}

fn add_marks(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.marks";
    let system = match text_param(p, "system", C)? {
        None => MarkSystem::default(),
        Some(id) => MarkSystem::from_id(id).ok_or_else(|| bad(C, format!("`system` must be \"silhouette\" or \"silhouette-4\", not {id:?}")))?,
    };
    let margin = number_or(p, "margin", marks::DEFAULT_MARGIN_MM, C)?;
    let st = s.doc()?;
    if st.doc.artboards.is_empty() {
        return Err(bad(C, "the document has no artboards"));
    }
    let given = artboard_at(&st.doc, p, "artboard", C)?;
    let index = given.unwrap_or_else(|| active_artboard(st));
    let Some((board, board_id)) = st.doc.artboards.get(index).map(|a| (a.rect, a.id)) else { return Err(bad(C, "no such artboard")) };
    let wanted = Marks::on_page(system, board.width() * MM_PER_PT, board.height() * MM_PER_PT, margin).map_err(|e| bad(C, e.to_string()))?;
    if given.is_none() {
        s.note_journal("artboard", json!(index));
    }
    let reply = |layer: NodeId, ids: &[NodeId], changed: bool| {
        json!({
            "layer": layer.0,
            "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(),
            "system": system.id(),
            "origin": [wanted.origin_mm.0, wanted.origin_mm.1],
            "width": wanted.width_mm,
            "length": wanted.length_mm,
            "changed": changed,
        })
    };
    let origin = board.origin();
    let d = &s.doc()?.doc;
    let existing = marks_layer(d, C)?;
    // The same marks for the same artboard already on a locked, shown and printed layer without
    // clipping or altered appearance: nothing to do.
    if let Some(layer) = existing.and_then(|id| d.node(id)).filter(|l| {
        l.locked
            && l.visible
            && marks_artboard(l) == Some(board_id)
            && matches!(l.kind, NodeKind::Layer { clip: false, printable: true, template: false, .. })
            && l.opacity == 1.0
            && l.blend == BlendMode::Normal
            && l.extras().mask.as_ref().is_none_or(|m| m.disabled)
            && !has_effects(&l.appearance)
    }) {
        // Every part of each mark but its id: a mark altered in any way is put back.
        let current = layer.children().map(|c| c.iter().map(|n| Node { id: NodeId(0), ..(**n).clone() }).collect::<Vec<_>>());
        let new: Vec<_> = wanted.marks().iter().map(|m| mark_node(NodeId(0), origin, m)).collect();
        if current.as_ref() == Some(&new) {
            let ids: Vec<NodeId> = layer.children().into_iter().flatten().map(|n| n.id).collect();
            return Ok(reply(layer.id, &ids, false));
        }
    }
    let (layer, ids) = s.edit("Add Registration Marks", |d, _| {
        let layer = existing.unwrap_or_else(|| d.add_layer(Some(MARKS_LAYER)));
        let nodes: Vec<Arc<Node>> = wanted.marks().iter().map(|m| Arc::new(mark_node(d.alloc_id(), origin, m))).collect();
        let ids: Vec<NodeId> = nodes.iter().map(|n| n.id).collect();
        let Some(n) = d.node_mut(layer) else { return Err(bad(C, "the registration marks layer is gone")) };
        n.locked = true;
        n.visible = true;
        if let NodeKind::Layer { printable, template, .. } = &mut n.kind {
            *printable = true;
            *template = false;
        }
        n.edit_attrs(|a| match a.data.iter_mut().find(|(k, _)| k == MARKS_KEY) {
            Some((_, v)) => *v = board_id.to_string(),
            None => a.data.push((MARKS_KEY.to_string(), board_id.to_string())),
        });
        n.set_clips(false);
        n.opacity = 1.0;
        n.blend = BlendMode::Normal;
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            m.disabled = true;
        }
        n.appearance.effects.clear();
        for item in &mut n.appearance.items {
            match item {
                AppearanceItem::Fill(f) => f.effects.clear(),
                AppearanceItem::Stroke(s) => s.effects.clear(),
            }
        }
        if let Some(children) = n.children_mut() {
            *children = nodes;
        }
        Ok((layer, ids))
    })?;
    Ok(reply(layer, &ids, true))
}

/// Whether `paint` puts ink on the page: a solid color with some ink in it, at a tint above 0%.
fn deposits_ink(paint: &Paint) -> bool {
    matches!(paint, Paint::Solid { color, tint, .. } if *tint > 0.0 && color.to_cmyk().iter().any(|&ink| ink > 0.0))
}

/// Whether `appearance` or any of its fills and strokes has an effect.
fn has_effects(appearance: &Appearance) -> bool {
    !appearance.effects.is_empty()
        || appearance.items.iter().any(|i| match i {
            AppearanceItem::Fill(f) => !f.effects.is_empty(),
            AppearanceItem::Stroke(s) => !s.effects.is_empty(),
        })
}

/// The registration marks the document's marks layer `marks` ([`marks_layer`]) holds, with the
/// page they lie on, when the layer is visible and holds any. An error when it holds anything but
/// 3 or 4 marks on one artboard.
fn print_and_cut(d: &Document, marks: Option<NodeId>, cmd: &str) -> Result<Option<PrintAndCut>> {
    let Some(layer) = marks.filter(|&id| d.is_visible(id)).and_then(|id| d.node(id)) else { return Ok(None) };
    let children = layer.children().map(Vec::as_slice).unwrap_or_default();
    if children.is_empty() {
        return Ok(None);
    }
    // Print leaves out a non-printing or template layer: the sheet would have no marks to find.
    if matches!(layer.kind, NodeKind::Layer { printable: false, .. } | NodeKind::Layer { template: true, .. }) {
        return Err(bad(cmd, "the Registration Marks layer does not print: make it printable and not a template, or hide it to cut without marks"));
    }
    if matches!(layer.kind, NodeKind::Layer { clip: true, .. }) {
        return Err(bad(cmd, "the Registration Marks layer has a clipping mask, which changes the printed marks"));
    }
    if layer.opacity == 0.0 {
        return Err(bad(cmd, "the Registration Marks layer has zero opacity"));
    }
    if layer.opacity != 1.0 {
        return Err(bad(cmd, "the Registration Marks layer must be at full opacity"));
    }
    if layer.blend != BlendMode::Normal {
        return Err(bad(cmd, "the Registration Marks layer must use the Normal blending mode"));
    }
    if layer.extras().mask.as_ref().is_some_and(|m| !m.disabled) {
        return Err(bad(cmd, "the Registration Marks layer has an opacity mask, which changes the printed marks"));
    }
    if has_effects(&layer.appearance) {
        return Err(bad(cmd, "the Registration Marks layer has an effect, which changes the printed marks"));
    }
    let mut found = Vec::with_capacity(children.len());
    // The width of each mark's widest printed stroke, mm: a square's is 0.
    let mut strokes_mm = Vec::with_capacity(children.len());
    for child in children {
        match &child.kind {
            NodeKind::Path { path, guide: false, .. } if child.visible => {
                if child.opacity == 0.0 {
                    return Err(bad(cmd, "a registration mark has zero opacity"));
                }
                if child.opacity != 1.0 {
                    return Err(bad(cmd, "a registration mark must be painted with a solid color at full opacity"));
                }
                if child.blend != BlendMode::Normal {
                    return Err(bad(cmd, "a registration mark must use the Normal blending mode"));
                }
                if child.extras().mask.as_ref().is_some_and(|m| !m.disabled) {
                    return Err(bad(cmd, "a registration mark has an opacity mask, which changes the printed mark"));
                }
                let [sp] = path.subpaths.as_slice() else {
                    return Err(bad(cmd, "a registration mark must have a single subpath"));
                };
                if sp
                    .anchors
                    .iter()
                    .any(|a| a.kind != AnchorKind::Corner || a.h_in != a.p || a.h_out != a.p || !a.p.x.is_finite() || !a.p.y.is_finite())
                {
                    return Err(bad(cmd, "a registration mark must have finite corner anchors without handles"));
                }
                if has_effects(&child.appearance) {
                    return Err(bad(cmd, "a registration mark has an effect, which changes the printed mark"));
                }
                let contiguous = sp.anchors.contiguous();
                let mut anchors = contiguous.as_ref();
                if sp.closed && anchors.len() == 5 && anchors[4].p == anchors[0].p {
                    anchors = &anchors[..4];
                }
                let mark = if sp.closed && anchors.len() == 4 {
                    if !child.appearance.has_drawn_fill() {
                        return Err(bad(cmd, "a registration square has no visible fill"));
                    }
                    if child.appearance.items.iter().any(|i| {
                        matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() && (!matches!(f.paint, Paint::Solid { .. }) || f.opacity != 1.0))
                    }) {
                        return Err(bad(cmd, "a registration mark must be painted with a solid color at full opacity"));
                    }
                    if child
                        .appearance
                        .items
                        .iter()
                        .any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() && !deposits_ink(&f.paint)))
                    {
                        return Err(bad(cmd, "a registration mark must be painted with a color that prints ink, at a tint above 0%"));
                    }
                    if child
                        .appearance
                        .items
                        .iter()
                        .any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() && f.blend != BlendMode::Normal))
                    {
                        return Err(bad(cmd, "a registration mark's fill must use the Normal blending mode"));
                    }
                    if child.appearance.has_drawn_stroke() {
                        return Err(bad(cmd, "a registration square has a visible stroke, which changes its printed size"));
                    }
                    let Some(b) = path.bounds() else { return Err(bad(cmd, "a registration mark has no outline")) };
                    let corners = [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)];
                    let near = |a: Point, b: Point| (a.x - b.x).abs() * MM_PER_PT <= 0.01 && (a.y - b.y).abs() * MM_PER_PT <= 0.01;
                    if !corners.iter().all(|&p| anchors.iter().filter(|a| near(a.p, p)).count() == 1)
                        || !(0..4).all(|i| {
                            let (a, b) = (anchors[i].p, anchors[(i + 1) % 4].p);
                            (a.x - b.x).abs() * MM_PER_PT <= 0.01 || (a.y - b.y).abs() * MM_PER_PT <= 0.01
                        })
                    {
                        return Err(bad(cmd, "a registration square must have four axis-aligned sides"));
                    }
                    strokes_mm.push(0.0);
                    Mark::Square([b.x0, b.y0, b.x1, b.y1])
                } else if !sp.closed && anchors.len() == 3 {
                    if child.appearance.has_drawn_fill() {
                        return Err(bad(cmd, "a registration corner has a visible fill, which changes its printed shape"));
                    }
                    if !child.appearance.has_drawn_stroke() {
                        return Err(bad(cmd, "a registration corner has no visible stroke with positive width"));
                    }
                    if child.appearance.painted_strokes().any(|s| !matches!(s.paint, Paint::Solid { .. }) || s.opacity != 1.0) {
                        return Err(bad(cmd, "a registration mark must be painted with a solid color at full opacity"));
                    }
                    if child.appearance.painted_strokes().any(|s| !deposits_ink(&s.paint)) {
                        return Err(bad(cmd, "a registration mark must be painted with a color that prints ink, at a tint above 0%"));
                    }
                    if child.appearance.painted_strokes().any(|s| s.blend != BlendMode::Normal) {
                        return Err(bad(cmd, "a registration mark's stroke must use the Normal blending mode"));
                    }
                    if child.appearance.painted_strokes().any(|s| s.start_arrow.is_some() || s.end_arrow.is_some()) {
                        return Err(bad(cmd, "a registration corner has a stroke with arrowheads, which change its printed shape"));
                    }
                    if child.appearance.painted_strokes().any(|s| s.cap != LineCap::Butt) {
                        return Err(bad(cmd, "a registration corner must have a stroke with butt caps"));
                    }
                    if child.appearance.painted_strokes().any(|s| s.align != StrokeAlign::Center) {
                        return Err(bad(cmd, "a registration corner must have a centered stroke"));
                    }
                    if child
                        .appearance
                        .painted_strokes()
                        .filter(|s| s.width > 0.0 && s.opacity > 0.0)
                        .any(|s| !s.width.is_finite() || (s.width - marks::STROKE_MM / MM_PER_PT).abs() * MM_PER_PT > 0.01)
                    {
                        return Err(bad(cmd, "a registration corner must have a 0.5 mm stroke width"));
                    }
                    if child
                        .appearance
                        .painted_strokes()
                        .any(|s| s.dash.as_ref().is_some_and(|d| d.is_dashed()) || s.profile.is_some() || s.brush.is_some())
                    {
                        return Err(bad(cmd, "a registration corner must have a solid stroke: no dashes, width profile or brush"));
                    }
                    strokes_mm.push(child.appearance.painted_strokes().map(|s| s.width.max(0.0) * MM_PER_PT).fold(0.0, f64::max));
                    Mark::Corner([(anchors[0].p.x, anchors[0].p.y), (anchors[1].p.x, anchors[1].p.y), (anchors[2].p.x, anchors[2].p.y)])
                } else {
                    return Err(bad(cmd, "a registration mark must be a closed four-anchor square or an open three-anchor corner"));
                };
                found.push(mark);
            }
            NodeKind::Path { guide: true, .. } => return Err(bad(cmd, "a registration mark is a guide, which does not print")),
            _ => return Err(bad(cmd, "the registration marks layer may hold only visible paths: the marks")),
        }
    }
    let all = found
        .iter()
        .zip(&strokes_mm)
        .map(|(mark, stroke_mm)| {
            let b = mark.bounds();
            let r = Rect::new(b[0], b[1], b[2], b[3]);
            match mark {
                Mark::Square(_) => r,
                Mark::Corner(_) => {
                    let half_stroke = stroke_mm / MM_PER_PT / 2.0;
                    r.inflate(half_stroke, half_stroke)
                }
            }
        })
        .reduce(|a, b| a.union(b))
        .unwrap_or_default();
    // A mark on an artboard's edge is on it: `Rect::contains` leaves out the right and bottom edges.
    let on = |r: &Rect| {
        let r = r.inflate(1e-6, 1e-6);
        r.contains(Point::new(all.x0, all.y0)) && r.contains(Point::new(all.x1, all.y1))
    };
    // The page is the artboard the marks were put around while it still holds them; else, of
    // nested artboards that hold the marks, the smallest.
    let chosen = marks_artboard(layer).and_then(|id| d.artboards.iter().find(|a| a.id == id)).map(|a| a.rect).filter(on);
    let Some(page) = chosen.or_else(|| d.artboards.iter().map(|a| a.rect).filter(on).min_by(|a, b| a.area().total_cmp(&b.area()))) else {
        return Err(bad(cmd, "the registration marks do not lie on one artboard: move them onto the artboard that is printed"));
    };
    let mm = |(x, y): (f64, f64)| ((x - page.x0) * MM_PER_PT, (y - page.y0) * MM_PER_PT);
    let found: Vec<Mark> = found
        .iter()
        .map(|mark| match mark {
            Mark::Square([x0, y0, x1, y1]) => {
                let (x0, y0) = mm((*x0, *y0));
                let (x1, y1) = mm((*x1, *y1));
                Mark::Square([x0, y0, x1, y1])
            }
            Mark::Corner(pts) => Mark::Corner(pts.map(mm)),
        })
        .collect();
    let marks = Marks::from_stroked_marks(&found, &strokes_mm).map_err(|e| bad(cmd, e.to_string()))?;
    Ok(Some(PrintAndCut { page_origin_pt: (page.x0, page.y0), marks }))
}

fn preview(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.preview";
    let asked = language(p, C)?;
    let (plan, speed) = planned(s, p, C)?;
    let language = job_language(asked, &plan, C)?;
    let to_doc = |&(x, y): &(f64, f64)| {
        let q = plan.to_document * vectorcraft_geom::Point::new(x, y);
        json!([round(q.x), round(q.y)])
    };
    let paths: Vec<Value> = plan.toolpaths.iter().map(|path| Value::Array(path.iter().map(to_doc).collect())).collect();
    let travel: Vec<Value> = plan.travel_in(language).iter().map(|m| json!([to_doc(&m[0]), to_doc(&m[1])])).collect();
    Ok(json!({
        "paths": paths,
        "travel": travel,
        "pathCount": plan.path_count,
        "cutLength": round(plan.cut_length_mm),
        "travelLength": round(plan.travel_length_in(language)),
        "seconds": round(plan.estimated_seconds(speed, language)),
        "bounds": plan.bounds_mm.map(round),
        "registration": plan.marks.map(|m| json!({
            "system": m.system.id(),
            "origin": [round(m.origin_mm.0), round(m.origin_mm.1)],
            "width": round(m.width_mm),
            "length": round(m.length_mm),
        })),
        "warnings": plan.warnings,
    }))
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.export";
    let asked = language(p, C)?;
    const NOT_SILHOUETTE: &str = "`generation` applies only to the \"silhouette\" language";
    let generation = match text_param(p, "generation", C)? {
        None => None,
        Some(_) if asked.is_some_and(|l| l != Language::Silhouette) => return Err(bad(C, NOT_SILHOUETTE)),
        Some("legacy") => Some(Generation::Legacy),
        Some("cameo3") => Some(Generation::Cameo3),
        Some("cameo4") => Some(Generation::Cameo4),
        Some(id) => return Err(bad(C, format!("`generation` must be \"legacy\", \"cameo3\" or \"cameo4\", not {id:?}"))),
    };
    let path = text_param(p, "path", C)?;
    if path.is_some_and(str::is_empty) {
        return Err(bad(C, "`path` is empty"));
    }
    if let Some(path) = path {
        // Writing over the file the document was read from would lose what reading it left out.
        super::fileio::check_not_lossy_overwrite(s.doc()?, path, p, C)?;
    }
    let (mut plan, speed) = planned(s, p, C)?;
    let language = job_language(asked, &plan, C)?;
    if generation.is_some() && language != Language::Silhouette {
        return Err(bad(C, NOT_SILHOUETTE));
    }
    let encoded = match language {
        Language::Silhouette => vectorcraft_cut::encode_silhouette(&plan, generation.unwrap_or(Generation::Cameo4)),
        _ => vectorcraft_cut::encode(&plan, language),
    }
    .map_err(|e| bad(C, e.to_string()))?;
    let vectorcraft_cut::Encoded { bytes, warnings, wait_at_byte } = encoded;
    for warning in warnings {
        if !plan.warnings.contains(&warning) {
            plan.warnings.push(warning);
        }
    }
    let mut out = json!({
        "language": language.id(),
        "bytes": bytes.len(),
        "pathCount": plan.path_count,
        "cutLength": round(plan.cut_length_mm),
        "seconds": round(plan.estimated_seconds(speed, language)),
        "warnings": plan.warnings,
    });
    if let Some(at) = wait_at_byte {
        out["waitAtByte"] = json!(at);
    }
    match path {
        Some(path) => {
            super::fileio::write_file_with(path, &mut |w| w.write_all(&bytes))?;
            out["path"] = json!(path);
        }
        None => out["dataBase64"] = json!(vectorcraft_format::base64_encode(&bytes)),
    }
    Ok(out)
}

/// The cut plan `p` asks for, of the objects it names or the selection, and the speed of its time
/// estimate. Every value `p` gives is checked: a malformed or out-of-range one is an error.
fn planned(s: &Session, p: &Value, cmd: &str) -> Result<(Plan, f64)> {
    let mut options = options(p, cmd)?;
    let speed = number_or(p, "speed", DEFAULT_SPEED, cmd)?;
    if !SPEED.contains(&speed) {
        return Err(bad(cmd, "`speed` must be from 1 to 10000 mm per second"));
    }
    let mut ids = checked_ids_or_selection(s, p, cmd)?;
    let doc = &s.doc()?.doc;
    // The registration marks are printed, never cut: nothing on the marks layer is. Another layer
    // with the same name is ordinary art.
    let marks = marks_layer(doc, cmd)?;
    let on_marks_layer = |id: NodeId| marks.is_some() && doc.layer_of(id) == marks;
    let mut seen = HashSet::new();
    ids.retain(|&id| seen.insert(id) && !on_marks_layer(id));
    if ids.is_empty() {
        return Err(bad(cmd, "nothing to cut: select paths or give `ids`"));
    }
    options.print_and_cut = print_and_cut(doc, marks, cmd)?;
    // An object inside a hidden group or layer is hidden too.
    let nodes: Vec<&Node> = ids.iter().filter(|&&id| doc.is_visible(id)).filter_map(|&id| doc.node(id)).collect();
    let mut plan = vectorcraft_cut::plan(&nodes, &options).map_err(|e| bad(cmd, e.to_string()))?;
    for node in &nodes {
        // Ancestry includes the layers and the object itself, which collect already checks.
        for id in doc.ancestry(node.id).into_iter().flatten().filter(|&id| id != node.id) {
            if let Some(container) = doc.node(id) {
                for warning in vectorcraft_cut::ignored_appearance(container) {
                    if !plan.warnings.iter().any(|w| w == warning) {
                        plan.warnings.push(warning.to_string());
                    }
                }
            }
        }
    }
    Ok((plan, speed))
}

/// The cutter language `p` names, if any.
fn language(p: &Value, cmd: &str) -> Result<Option<Language>> {
    match text_param(p, "language", cmd)? {
        None => Ok(None),
        Some(id) => {
            Language::from_id(id).map(Some).ok_or_else(|| bad(cmd, format!("`language` must be \"hpgl\", \"gpgl\" or \"silhouette\", not {id:?}")))
        }
    }
}

/// The language `plan` is cut in: the one asked for, else Silhouette for a job with registration
/// marks and HP-GL for one without. An error when a job with marks asks for a language that has no
/// command that searches for them.
fn job_language(asked: Option<Language>, plan: &Plan, cmd: &str) -> Result<Language> {
    match asked {
        None if plan.marks.is_some() => Ok(Language::Silhouette),
        None => Ok(Language::default()),
        Some(language) if plan.marks.is_some() && language != Language::Silhouette => Err(bad(
            cmd,
            format!("registration marks need the \"silhouette\" language: {} has no command that searches for the marks", language.id()),
        )),
        Some(language) => Ok(language),
    }
}

/// The cut options `p` gives, its omitted values at their defaults.
fn options(p: &Value, cmd: &str) -> Result<Options> {
    let d = Options::default();
    let l = Layout::default();
    let origin = match text_param(p, "origin", cmd)? {
        None => l.origin,
        Some(id) => Origin::from_id(id).ok_or_else(|| bad(cmd, format!("`origin` must be \"corner\" or \"center\", not {id:?}")))?,
    };
    let position = match p.get("position") {
        None | Some(Value::Null) => l.position_mm,
        Some(v) => finite_numbers::<2>(v).map(|[x, y]| (x, y)).ok_or_else(|| bad(cmd, "`position` must be [x, y] in mm"))?,
    };
    let whole = |key: &str, default: u32| -> Result<u32> { Ok(index_opt(p, key, cmd)?.map_or(default, |n| u32::try_from(n).unwrap_or(u32::MAX))) };
    let small = |key: &str| -> Result<Option<u8>> { Ok(index_opt(p, key, cmd)?.map(|n| u8::try_from(n).unwrap_or(u8::MAX))) };
    let optional = |key: &str| -> Result<Option<f64>> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(_) => number_or(p, key, 0.0, cmd).map(Some),
        }
    };
    let options = Options {
        tolerance_mm: number_or(p, "tolerance", d.tolerance_mm, cmd)?,
        layout: Layout {
            origin,
            position_mm: position,
            scale: number_or(p, "scale", l.scale, cmd)?,
            rotation_deg: number_or(p, "rotation", l.rotation_deg, cmd)?,
            mirror_horizontal: switch_or(p, "mirrorHorizontal", l.mirror_horizontal, cmd)?,
            mirror_vertical: switch_or(p, "mirrorVertical", l.mirror_vertical, cmd)?,
            copies: whole("copies", l.copies)?,
            columns: match index_opt(p, "columns", cmd)? {
                // The layout reads 0 as every copy in one row, so a given 0 is refused here.
                Some(0) => return Err(bad(cmd, "columns must be from 1 to 1,000")),
                _ => whole("columns", l.columns)?,
            },
            spacing_mm: number_or(p, "spacing", l.spacing_mm, cmd)?,
        },
        passes: small("passes")?.unwrap_or(d.passes),
        overcut_mm: number_or(p, "overcut", d.overcut_mm, cmd)?,
        limits: Limits {
            media_width_mm: optional("mediaWidth")?,
            media_length_mm: optional("mediaLength")?,
            max_passes: small("maxPasses")?,
            max_overcut_mm: optional("maxOvercut")?,
        },
        // `planned` reads the document's registration marks.
        print_and_cut: None,
    };
    Ok(options)
}

/// `v` to a ten-thousandth, for replies that stay readable.
fn round(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}
