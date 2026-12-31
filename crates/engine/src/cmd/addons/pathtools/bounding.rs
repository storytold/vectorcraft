//! Add Bounding Rectangle and Add Bounding Circle: a live rectangle on the selection's geometric
//! bounding box, or the smallest live circle around its outlines. The circle is the geometry crate's
//! ([`enclosing_circle`](craft_geom::shapes::enclosing_circle)).

use craft_geom::FillRule;
use serde_json::{Value, json};
use vectorcraft_addons::pathtools::bounding::{Around, Kind, shape_around, split_share};
use vectorcraft_doc::{LiveShape, Node, NodeId, NodeKind};

use super::super::super::edit::{no_symbol_part, selected_roots_to_transform};
use super::super::super::{CommandSpec, bad, cmd, has_selection, number_or, switch_or};
use crate::{Result, Session};

#[cfg(test)]
mod tests;

/// Add Bounding Rectangle's command.
pub(crate) const RECTANGLE: &str = "addon.pathtools.boundingRectangle";
/// Add Bounding Circle's command.
pub(crate) const CIRCLE: &str = "addon.pathtools.boundingCircle";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "addon.pathtools.boundingRectangle",
            "Add Bounding Rectangle",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{each?: bool (default false: one rectangle around the whole selection; true: one around each selected object), offset?: pt (0 or more; default 0: added on every side)} draw a live rectangle on the geometric bounding box of the selected objects (strokes and effects left out; a path of a compound path selected on its own counts as an object), with the current paint, on top of the current layer or of the isolated group, as other new art; the rectangles are selected; one undo step. An object whose box has no width or no height (a straight horizontal or vertical line) gets no rectangle unless `offset` is more than 0, nor does an object with no bounds (an empty group); with `each` the result's `skipped` counts them. It is an error when no rectangle is left (\"the shape would have no size\" when a rectangle with no size was left out, else \"nothing to enclose\") and when an edge of a rectangle would exceed the document's coordinate limit (4,000,000 pt on a standard canvas, 1,000,000,000 pt on an infinite canvas) along either axis (\"the shape would reach past the edge of the canvas\"). The menu item Add Bounding Rectangle… opens a dialog with Offset and One per Object (`each`) and a Preview → {id: the first rectangle, ids, skipped?}",
            whole_objects,
            bounding_rectangle
        ),
        cmd!(
            "addon.pathtools.boundingCircle",
            "Add Bounding Circle",
            ["Object", "Plug-ins", "Path Precision Tools"],
            None,
            "{each?: bool (default false: one circle around the whole selection; true: one around each selected object), offset?: pt (0 or more; default 0: added to the radius)} draw the smallest live circle that holds the outlines of the selected objects (paths and compound paths by their curves, clip groups and sublayers that clip their contents by the objects in their clipping paths that clip, or by the corners of the bounding box of the overlap when a clipping path clips to where its members overlap, other sublayers by their shown objects, images by their corners, type and other objects by the corners of their bounding box; strokes and effects left out; a path of a compound path selected on its own counts as an object), with the radius 0.01 pt larger so it holds the curves themselves, with the current paint, on top of the current layer or of the isolated group, as other new art; the circles are selected; one undo step. An object at a single point gets no circle unless `offset` is more than 0, nor does an object with no outline (an empty group); with `each` the result's `skipped` counts them. It is an error when no circle is left (\"the shape would have no size\" when a circle with no size was left out, else \"nothing to enclose\") and when an edge of a circle's bounding box would exceed the document's coordinate limit (4,000,000 pt on a standard canvas, 1,000,000,000 pt on an infinite canvas) along either axis (\"the shape would reach past the edge of the canvas\"). The menu item Add Bounding Circle… opens a dialog with Offset and One per Object (`each`) and a Preview → {id: the first circle, ids, skipped?}",
            whole_objects,
            bounding_circle
        ),
    ]
}

/// Enabled with a selection that is not an object of a symbol instance's art, which
/// [`selected_roots_to_transform`] refuses.
pub(super) fn whole_objects(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    no_symbol_part(s)
}

fn bounding_rectangle(s: &mut Session, p: &Value) -> Result<Value> {
    add(s, p, Kind::Rectangle)
}

fn bounding_circle(s: &mut Session, p: &Value) -> Result<Value> {
    add(s, p, Kind::Circle)
}

fn add(s: &mut Session, p: &Value, kind: Kind) -> Result<Value> {
    let (c, label) = match kind {
        Kind::Rectangle => (RECTANGLE, "Add Bounding Rectangle"),
        Kind::Circle => (CIRCLE, "Add Bounding Circle"),
    };
    let each = switch_or(p, "each", false, c)?;
    let offset = number_or(p, "offset", 0.0, c)?;
    if !(offset.is_finite() && offset >= 0.0) {
        return Err(bad(c, "`offset` must be 0 or more"));
    }
    // The objects `object.transform` moves: a path of a compound path selected on its own is one.
    let roots = selected_roots_to_transform(s)?;
    let d = &s.doc()?.doc;
    let symbols = d.symbol_boxes();
    let groups: Vec<Vec<NodeId>> = if each { roots.iter().map(|id| vec![*id]).collect() } else { vec![roots] };
    let mut made: Vec<LiveShape> = vec![];
    // Objects that get no shape: no outline, or a shape with no size.
    let mut skipped = 0;
    let mut no_size = false;
    // The shapes share the halvings, so the work stays bounded however many objects are selected.
    let splits = split_share(groups.len());
    for ids in &groups {
        match shape_around(d, &symbols, ids, kind, offset, splits) {
            Around::Shape(live) => made.push(live),
            Around::NoOutline => skipped += 1,
            Around::NoSize => {
                skipped += 1;
                no_size = true;
            }
            Around::PastCanvas => return Err(bad(c, "the shape would reach past the edge of the canvas")),
        }
    }
    if made.is_empty() {
        return Err(bad(c, if no_size { "the shape would have no size" } else { "nothing to enclose" }));
    }
    let parent = s.doc()?.target_parent()?;
    let look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);
    let ids = s.edit(label, |d, sel| {
        let mut ids = vec![];
        for live in made {
            let kind = NodeKind::Path { path: live.to_path(), rule: FillRule::NonZero, live: Some(Box::new(live)), clipping: false, guide: false };
            let mut n = Node::new(d.alloc_id(), kind);
            look.apply(d, &mut n);
            ids.push(n.id);
            d.insert(parent, usize::MAX, n)?;
        }
        sel.set(ids.iter().copied());
        Ok(ids)
    })?;
    let first = ids.first().map_or(0, |id| id.0);
    let mut out = json!({ "id": first, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() });
    if skipped > 0 {
        out["skipped"] = json!(skipped);
    }
    Ok(out)
}
