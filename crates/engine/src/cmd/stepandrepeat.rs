//! Object › Step and Repeat: lays out copies of the selection on a grid or fills a sheet, for
//! print-and-cut work (stickers, labels).

use std::sync::Arc;

use craft_geom::{PathData, Rect, Vec2, rotate_deg};
use serde_json::{Value, json};

use super::edit::selected_roots;
use super::object::{group_nodes, has_whole_clip, take_clips_whole};
use super::{Affine, CommandSpec, NodeId, Result, Session, bad, check_numbers, check_switches, cmd, has_selection, switch_or};
use crate::EngineError;
use vectorcraft_addons::cutting::{bridges, contour};
use vectorcraft_color::Paint;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, ObjectAttributes, Scaling, StrokeLayer, TransformedMasks};
use vectorcraft_render::effects;
use vectorcraft_tools::builder::is_live_paint;

const CMD: &str = "object.stepAndRepeat";
const MAX_CELLS: usize = 10_000;
/// The most objects the copies may hold in all, counting every object inside each copy.
const MAX_COPIED_OBJECTS: usize = 250_000;
/// A bridged contour is rebuilt in the first cell and transformed separately in each copy.
const MAX_BRIDGED_ANCHORS: usize = 1_000_000;
const EPS: f64 = 1e-9;
/// How far past a whole point a place may be and still count as on it, in points.
const GRID_EPS: f64 = 1e-6;

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "object.stepAndRepeat",
        "Step and Repeat…",
        ["Object", "Transform"],
        None,
        "{rows?: n (default 1), columns?: n (default 1), fill?: bool (rows and columns are as many as fit the sheet, ignoring `rows` and `columns`; the first copy goes to the sheet's top-left corner plus `margin`), sheet?: {x, y, width, height} (pt; default the artboard that holds the selection's center, else the first), margin?: pt (fill only, default 0, not negative), gap?: pt (between neighbors, both axes), gapX?: pt, gapY?: pt (default `gap`, default 0; measured between the bounds of `cutId`, else of the selection, not between centers; a negative gap overlaps neighbors and must be smaller than the width or height it is between), cutId?: id (a selected object whose geometric bounds measure the spacing and the 180° turn; default the selection), cutLayer?: string (with cutId: move the original editable path or compound path and its copies to a unique, visible, unlocked top-level layer, creating it if needed; clipped or masked containers, live artwork containers and active container effects that change geometry are refused; extraction also refuses to remove an emptied group with an export asset, variable binding, saved selection membership, object slice, or custom metadata), cutStroke?: {color: hex or color object, or swatch: name, tint?: percent} (with cutLayer: recolor the top visible stroke that paints, or add a 1 pt stroke), spacing?: bounds|contour (bounds by default; contour measures nonnegative gaps between the actual sides of one closed cutId or one selected path, to 0.001 pt on curves; a contour that needs more than 2,000 edges is refused; artwork and bleed do not affect pitch, and a cut contour inside an envelope must be expanded first), bridges?: {width: pt, count: 1–512 or spacing: maximum pt, placement?: even|extremes (default even; extremes starts at the top, bottom and sides and subdivides the intervals)} (leave real uncut spans in one closed cutId, or in the sole selected path; the cut must start outside clipped, masked or live containers and containers with active geometry-changing effects; each gap must separate its endpoints, and each cut between bridges must span, more than one HP-GL step (0.025 mm) on at least one axis at document size; the cut span counts turn-back points for curves within about 0.00125 mm of the reference line and uses points flattened at 1 mm for other curves. The check counts each turn-back point 0.0025 mm short of where it lies on each axis. The opened cuts may hold at most 1,000,000 anchors across all cells; the opened cuts lose their fills; without cutStroke, a fallback stroke is added if no local or inherited stroke supplies paint for export; with cutStroke, a 1 pt stroke is added when SVG writes the opacity or width of the stroke it would recolor as zero; drawn strokes must be centered, undashed and of constant width, with gradients that keep their placement; caps must stay clear of each other and the neighboring stroke, and retained strokes must leave each gap center clear; painted patterns, freeform gradients and rasterized gradients whose alpha may round to zero alone trigger a fallback stroke; vector gradients with transparent stops must be checked on each cut when they supply the only candidate paint; strokes and gradient stops that SVG writes at zero opacity supply no cut paint, and a gap center counts as clear only when it is also clear with the numbers SVG writes; the cut and its final containers must be visible and not fully transparent; Global Edit must be off), rotate?: \"none\"|\"columns\"|\"rows\" (turn every other column or row by 180° about its cell's center, the same clockwise or counter-clockwise; default none), patterns?: bool} copy the selection into a grid of cells, left to right and top to bottom, the first cell being the selection itself (moved to the sheet's corner with fill); when the selection holds a pixel-aligned object or an instance of a pixel-aligned symbol, every cell moves by whole points (the pitch is rounded up, with fill the first cell's place is rounded toward the sheet's inside and only cells that still fit are counted, and a turned cell turns about a center up to half a point right of and below its own, with extra pitch only between alternating columns or rows and fill reserving the turn offset on both axes only where turned cells fit), so the copies stay on the pixel grid and the objects in each copy keep their places against each other; otherwise gaps are exact; when a cell has several artwork roots they are grouped before copying; a cut contour stays with its artwork in each copy unless cutLayer is given; a grid of more than 10,000 cells, or one whose new copies (every cell but the first) would hold more than 250,000 objects in all (including any separate cut, the art of opacity masks, and a group wrapping multiple remaining artwork roots), is refused; one undo step; a single cell that neither moves, groups nor bridges the artwork and has no cut layer output adds no undo step; the artwork and cut copies are selected → {ids: [id…] (one per cell, the artwork when there is any, otherwise the cuts), cutIds?: [id…] (on cutLayer), rows, columns, count}",
        has_selection,
        step_and_repeat
    )]
}

/// Which cells of the grid are turned by 180°.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Alternate {
    None,
    Columns,
    Rows,
}

/// One cell of a layout: its place in the grid, the offset of its top-left corner from the first
/// cell's, and whether its copy is turned by 180° about the cell's center.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cell {
    pub row: usize,
    pub col: usize,
    pub dx: f64,
    pub dy: f64,
    pub turned: bool,
}

/// How many items of `size` with `gap` between them fit in `room` (all at least 0).
pub fn fit_count(room: f64, size: f64, gap: f64) -> usize {
    if !(room.is_finite() && size.is_finite() && gap.is_finite()) || size <= 0.0 || room < size - EPS {
        return 0;
    }
    (((room + gap) / (size + gap)) + EPS).floor().max(0.0) as usize
}

/// The `(rows, columns)` of items `w` × `h` with gaps `gx`, `gy` that fit a sheet `sw` × `sh`
/// inside `margin` on every side.
pub fn fill_counts(sw: f64, sh: f64, margin: f64, w: f64, h: f64, gx: f64, gy: f64) -> (usize, usize) {
    let m = margin.max(0.0);
    (fit_count(sh - 2.0 * m, h, gy), fit_count(sw - 2.0 * m, w, gx))
}

/// The cells of a `rows` × `cols` grid of items `w` × `h` with gaps `gx` between columns and `gy`
/// between rows, in reading order.
pub fn layout(w: f64, h: f64, gx: f64, gy: f64, rows: usize, cols: usize, alt: Alternate) -> Vec<Cell> {
    (0..rows)
        .flat_map(|row| (0..cols).map(move |col| (row, col)))
        .map(|(row, col)| Cell {
            row,
            col,
            dx: col as f64 * (w + gx),
            dy: row as f64 * (h + gy),
            turned: match alt {
                Alternate::None => false,
                Alternate::Columns => col % 2 == 1,
                Alternate::Rows => row % 2 == 1,
            },
        })
        .collect()
}

fn count_param(p: &Value, key: &str) -> Result<usize> {
    match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(1),
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=MAX_CELLS as u64).contains(n))
            .map(|n| n as usize)
            .ok_or_else(|| bad(CMD, format!("`{key}` must be a whole number from 1 to {MAX_CELLS}"))),
    }
}

fn sheet_param(p: &Value) -> Result<Option<Rect>> {
    let Some(v) = p.get("sheet").filter(|v| !v.is_null()) else { return Ok(None) };
    let n = |k: &str| v.get(k).and_then(Value::as_f64).filter(|x| x.is_finite()).ok_or_else(|| bad(CMD, format!("`sheet.{k}` must be a number")));
    let (x, y, w, h) = (n("x")?, n("y")?, n("width")?, n("height")?);
    if w <= 0.0 || h <= 0.0 {
        return Err(bad(CMD, "`sheet` needs a positive width and height"));
    }
    Ok(Some(Rect::new(x, y, x + w, y + h)))
}

fn bridge_params(p: &Value) -> Result<Option<bridges::Bridges>> {
    let Some(bridge) = super::given(p, "bridges") else { return Ok(None) };
    let known = |key: &str| matches!(key, "width" | "count" | "spacing" | "placement");
    // A step saved when other keys were left out plays as it did then.
    if !super::is_reading_saved_step()
        && let Some(key) = bridge.as_object().and_then(|bridge| bridge.keys().find(|key| !known(key)))
    {
        return Err(bad(CMD, format!("unknown key `{key}` in `bridges`; it takes: width, count, spacing, placement")));
    }
    let width = bridge
        .get("width")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n > 0.0)
        .ok_or_else(|| bad(CMD, "`bridges.width` must be a positive length"))?;
    let frequency = match (super::given(bridge, "count"), super::given(bridge, "spacing")) {
        (Some(count), None) => count
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .map(bridges::Frequency::Count)
            .ok_or_else(|| bad(CMD, "`bridges.count` must be a whole number"))?,
        (None, Some(spacing)) => spacing
            .as_f64()
            .filter(|n| n.is_finite() && *n > 0.0)
            .map(bridges::Frequency::Spacing)
            .ok_or_else(|| bad(CMD, "`bridges.spacing` must be a positive length"))?,
        _ => return Err(bad(CMD, "give either `bridges.count` or `bridges.spacing`")),
    };
    let at_extremes = match super::given(bridge, "placement") {
        None => false,
        Some(mode) if mode == "even" => false,
        Some(mode) if mode == "extremes" => true,
        _ => return Err(bad(CMD, "`bridges.placement` must be `even` or `extremes`")),
    };
    Ok(Some(bridges::Bridges { width, frequency, at_extremes }))
}

struct PreparedCut {
    open: PathData,
    fallback_stroke: Option<StrokeLayer>,
}

fn prepare_bridged_cut(
    doc: &Document,
    roots: &[NodeId],
    cut: NodeId,
    placements: impl ExactSizeIterator<Item = Affine> + Clone,
    bridges: bridges::Bridges,
    output: Option<&CutOutput<'_>>,
) -> Result<PreparedCut> {
    let node = doc
        .node(cut)
        .filter(|n| !n.is_clipping_path() && doc.is_editable(cut))
        .ok_or_else(|| bad(CMD, "choose an editable cut path for the bridges"))?;
    let NodeKind::Path { path, guide: false, .. } = &node.kind else { return Err(bad(CMD, "choose one closed contour for bridges")) };
    if node.extras().perspective.is_some() || node.extras().mask.is_some() {
        return Err(bad(CMD, "bridges need a cut path without perspective or an opacity mask"));
    }
    let mut stroke_ends = Vec::new();
    bridges::collect_stroke_ends(doc, node, true, true, &mut stroke_ends).map_err(|why| bad(CMD, why))?;
    // A cut sent to its own layer inherits that layer's appearance.
    let parents = match output {
        Some(output) => output.layer.into_iter().collect(),
        None => cut_parent_ids(doc, cut),
    };
    // SVG applies each container's opacity to the cut, so one that rounds to zero hides the cut.
    let hidden = |n: &Node| !n.visible || bridges::exported_opacity(n.opacity) <= 0.0;
    if hidden(node) || parents.iter().filter_map(|id| doc.node(*id)).any(hidden) {
        return Err(bad(CMD, "the bridged cut and its final containers must be visible and not fully transparent"));
    }
    let mut paint_follows_cut = placements.len() == 1 && placements.clone().all(|place| place == Affine::IDENTITY);
    for parent in parents.into_iter().filter_map(|id| doc.node(id)) {
        check_bridge_parent(parent)?;
        // The ancestry runs from the layer down. Paint at and below a repeated root
        // shares the cut's transform, except when the cut is extracted to its own layer.
        paint_follows_cut |= output.is_none() && roots.contains(&parent.id);
        bridges::collect_stroke_ends(doc, parent, false, paint_follows_cut, &mut stroke_ends).map_err(|why| bad(CMD, why))?;
    }
    let fallback_stroke = if bridges::has_candidate_paint(&stroke_ends) {
        None
    } else {
        Some(bridges::add_fallback_stroke(doc, node, &mut stroke_ends).map_err(|why| bad(CMD, why))?)
    };
    let open = bridges
        .cut(path, &stroke_ends, |open| {
            bridges::check_hpgl_bridges(open)?;
            if open.subpaths.len().saturating_mul(placements.len()) > MAX_COPIED_OBJECTS {
                return Err("the repeated bridges would create too many cut segments");
            }
            if open.anchor_count().saturating_mul(placements.len()) > MAX_BRIDGED_ANCHORS {
                return Err(bridges::TOO_MANY_CUT_ANCHORS);
            }
            bridges::verify_cut_paint(open, &stroke_ends, placements.clone())
        })
        .map_err(|why| bad(CMD, why))?;
    Ok(PreparedCut { open, fallback_stroke })
}

struct CutOutput<'a> {
    cut: NodeId,
    name: &'a str,
    layer: Option<NodeId>,
    stroke: Option<Paint>,
}

fn simple_cut_container(node: &Node) -> bool {
    let extra = node.extras();
    matches!(node.kind, NodeKind::Layer { template: false, clip: false, .. } | NodeKind::Group { clip: false, .. })
        && extra.shaper.is_none()
        && extra.objects_on_path.is_none()
        && extra.generated.is_none()
        && extra.graph.is_none()
        && extra.dimension.is_none()
        && extra.flare.is_none()
        && extra.mask.is_none()
}

fn cut_parent_ids(doc: &Document, cut: NodeId) -> Vec<NodeId> {
    let mut parents = doc.ancestry(cut).unwrap_or_default();
    parents.pop();
    parents
}

fn check_bridge_parent(parent: &Node) -> Result<()> {
    if is_live_paint(parent) {
        return Err(bad(CMD, "choose an independent cut path outside a Live Paint group for the bridges"));
    }
    let extra = parent.extras();
    if !simple_cut_container(parent) || extra.compound_shape || extra.perspective.is_some() {
        return Err(bad(CMD, "choose an independent cut path outside a clipped or live object for the bridges"));
    }
    Ok(())
}

fn reshapes_cut_members(node: &Node) -> bool {
    // A Rasterize on white draws on a fill or stroke at 0% opacity too.
    let shows = |item: &AppearanceItem| effects::draws(item) && (item.opacity() > 0.0 || effects::item_paints_without_input(item));
    effects::has_pathfinder(node)
        || effects::addons::halftone::has_halftone(node)
        || effects::has_vector_bevel(node)
        || node.appearance.effects.iter().any(|effect| effect.visible && (effects::is_geometry(&effect.id) || effects::is_three_d(&effect.id)))
        || node.appearance.items.iter().any(|item| shows(item) && effects::has_geometry(item.effects()))
}

fn cut_destination(doc: &Document, name: &str) -> Result<Option<NodeId>> {
    let mut matches = doc.layers.iter().filter(|layer| layer.name.as_deref() == Some(name));
    let layer = matches.next();
    if matches.next().is_some() {
        return Err(bad(CMD, "more than one layer has the cut layer name"));
    }
    if let Some(layer) = layer {
        if layer.locked || !layer.visible || !matches!(layer.kind, NodeKind::Layer { template: false, clip: false, .. }) {
            return Err(bad(CMD, "the cut layer must be visible, unlocked and unclipped"));
        }
        if !simple_cut_container(layer) || reshapes_cut_members(layer) {
            return Err(bad(CMD, "the destination layer must have no opacity mask, geometry-changing effects or live artwork"));
        }
    }
    Ok(layer.map(|layer| layer.id))
}

impl<'a> CutOutput<'a> {
    fn from_params(s: &Session, p: &'a Value, cut: Option<NodeId>) -> Result<Option<Self>> {
        let layer = super::given(p, "cutLayer");
        let stroke = super::given(p, "cutStroke");
        let Some(layer) = layer else {
            return if stroke.is_some() { Err(bad(CMD, "`cutStroke` needs a cut layer")) } else { Ok(None) };
        };
        let name = layer.as_str().map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(CMD, "`cutLayer` needs a layer name"))?;
        let doc = &s.doc()?.doc;
        let cut = cut.ok_or_else(|| bad(CMD, "choose a cut path to put on the cut layer"))?;
        let node = doc.node(cut).ok_or_else(|| bad(CMD, "the cut path no longer exists"))?;
        if !matches!(node.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) || node.is_clipping_path() || !doc.is_editable(cut) {
            return Err(bad(CMD, "the cut path must be an editable path or compound path with no clipping mask"));
        }
        if cut_parent_ids(doc, cut)
            .into_iter()
            .filter_map(|id| doc.node(id))
            .any(|parent| !simple_cut_container(parent) || reshapes_cut_members(parent))
        {
            return Err(bad(CMD, "a cut path's source container must be unclipped and have no mask, geometry-changing effects or live artwork"));
        }
        let layer = cut_destination(doc, name)?;
        let stroke = stroke
            .map(|param| {
                super::paint::check_tint(param, CMD)?;
                super::paint::paint_from(s, param)?
                    .filter(|p| matches!(p, Paint::Solid { .. }))
                    .ok_or_else(|| bad(CMD, "`cutStroke` needs a solid color or swatch"))
            })
            .transpose()?;
        Ok(Some(Self { cut, name, layer, stroke }))
    }

    fn extract(&self, doc: &mut Document, roots: &mut Vec<NodeId>) -> Result<Arc<Node>> {
        let mut ancestry = doc.ancestry(self.cut).ok_or(EngineError::NoNode(self.cut))?;
        ancestry.pop();
        let cut = doc.remove(self.cut)?;
        // Prune the empty branch up to the selected artwork's root, keeping its enclosing containers.
        if let Some(root) = ancestry.iter().position(|id| roots.contains(id)) {
            for &id in ancestry[root..].iter().rev() {
                let Some(group) = doc.node(id) else { break };
                if group.children().is_none_or(|children| !children.is_empty()) {
                    break;
                }
                // These references and settings belong to the group itself.
                if doc.assets.iter().any(|asset| asset.nodes.contains(&id)) {
                    return Err(bad(CMD, format!("moving the cut path would remove group {} from an export asset", id.0)));
                }
                if doc.variables.bindings.contains_key(&id) {
                    return Err(bad(CMD, format!("moving the cut path would remove a variable binding from group {}", id.0)));
                }
                if doc.saved_selections.iter().any(|selection| selection.objects.contains(&id)) {
                    return Err(bad(CMD, format!("moving the cut path would remove group {} from a saved selection", id.0)));
                }
                if group.extras().slice.is_some() {
                    return Err(bad(CMD, format!("moving the cut path would remove the object slice on group {}", id.0)));
                }
                if group.name.is_some() || group.extras().attrs.as_deref().is_some_and(|attrs| *attrs != ObjectAttributes::default()) {
                    return Err(bad(CMD, format!("moving the cut path would discard metadata on group {}", id.0)));
                }
                doc.remove(id)?;
                roots.retain(|root| *root != id);
            }
        }
        roots.retain(|id| *id != self.cut);
        Ok(cut)
    }

    fn stroke_to_recolor(doc: &Document, cut: &Node) -> Option<usize> {
        #[cfg(test)]
        tests::STROKE_ROW_LOOKUPS.with(|count| count.set(count.get() + 1));
        cut.appearance
            .items
            .iter()
            .rposition(|item| matches!(item, AppearanceItem::Stroke(stroke) if bridges::stroke_can_draw(doc, Some(cut), stroke)))
    }

    fn apply_stroke(cut: &mut Node, stroke: &Paint, row: Option<usize>) {
        if let Some(existing) = row.and_then(|i| cut.appearance.stroke_at_mut(Some(i))) {
            existing.paint = stroke.clone();
        } else {
            cut.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(stroke.clone(), bridges::DEFAULT_CUT_STROKE_WIDTH)));
            // An added centered stroke would snap an unstroked path onto half points and move it off the art.
            if cut.extras().pixel_aligned {
                cut.extras_mut().pixel_aligned = false;
            }
        }
    }

    fn place(&self, doc: &mut Document, cuts: Vec<Node>, cells: &[Cell], place: impl Fn(&Cell) -> Affine, scaling: Scaling) -> Result<Vec<NodeId>> {
        // Resolve paint against the source bounds before repeating the cut.
        // Recolor each copy after its pixel alignment.
        let stroke = self.stroke.as_ref().map(|paint| (paint, cuts.first().and_then(|cut| Self::stroke_to_recolor(doc, cut))));
        let cuts: Vec<_> = cuts
            .into_iter()
            .zip(cells)
            .map(|(mut cut, cell)| {
                let position = place(cell);
                if position != Affine::IDENTITY {
                    cut.transform(position, scaling);
                    super::object::keep_pixel_aligned(&mut cut, scaling);
                }
                if let Some((stroke, row)) = stroke {
                    Self::apply_stroke(&mut cut, stroke, row);
                }
                Arc::new(cut)
            })
            .collect();
        let ids = cuts.iter().map(|cut| cut.id).collect();
        let layer = self.layer.unwrap_or_else(|| doc.add_layer(Some(self.name)));
        let children = doc.children_mut(Some(layer))?;
        let at = Node::guide_run_start(children);
        children.splice(at..at, cuts);
        Ok(ids)
    }
}

/// A copy of the document with the artwork grouped as the edit groups it, and the group, for measuring it. `None`
/// when `roots` hold no whole clip: the objects then measure the same ungrouped.
fn trial_artwork(doc: &Document, roots: &[NodeId], output: Option<&CutOutput<'_>>) -> Result<Option<(Document, NodeId)>> {
    // A separate cut is outside clipping containers, so extraction cannot make a clip whole.
    if !has_whole_clip(doc, roots) {
        return Ok(None);
    }
    let mut trial = doc.clone();
    let mut roots = roots.to_vec();
    if let Some(output) = output {
        output.extract(&mut trial, &mut roots)?;
    }
    let roots = take_clips_whole(&mut trial, &roots)?;
    let group = if roots.len() == 1 { roots[0] } else { group_nodes(&mut trial, &roots)? };
    Ok(Some((trial, group)))
}

/// The artboard that holds the center of the artwork `art`, else the first. `cell`: the bounds that set the pitch,
/// which count too for a separate cut that a trial took out of `art`.
fn fill_sheet(doc: &Document, art: Option<Rect>, cell: Rect, separate_trial_cut: bool) -> Option<Rect> {
    let bounds = if separate_trial_cut { craft_geom::union_opt(art, Some(cell)) } else { art };
    let center = bounds.unwrap_or(cell).center();
    doc.artboards.iter().find(|a| a.rect.contains(center)).or_else(|| doc.artboards.first()).map(|a| a.rect)
}

/// The Transform Patterns setting for the objects that are repeated.
fn repeat_patterns(s: &mut Session, p: &Value, roots: &[NodeId], trial: Option<&(Document, NodeId)>, output: Option<&CutOutput<'_>>) -> Result<bool> {
    match trial {
        Some((doc, art)) => {
            let cut = output.map(|output| output.cut);
            super::object::transform_patterns_with_trial(s, p, doc, *art, cut.as_slice())
        }
        None => super::object::transform_patterns(s, p, roots),
    }
}

fn apply_bridged_cut(
    doc: &mut Document,
    roots: &mut Vec<NodeId>,
    cut: Option<NodeId>,
    placements: impl ExactSizeIterator<Item = Affine> + Clone,
    bridges: bridges::Bridges,
    output: &mut Option<CutOutput<'_>>,
) -> Result<()> {
    let cut = cut.or_else(|| (roots.len() == 1).then(|| roots[0])).ok_or_else(|| bad(CMD, "choose a cut path for the bridges"))?;
    // Regrouping or extraction can remove a source container from the cut's ancestry.
    for parent in cut_parent_ids(doc, cut).into_iter().filter_map(|id| doc.node(id)) {
        check_bridge_parent(parent)?;
        if reshapes_cut_members(parent) {
            return Err(bad(CMD, "a cut path's source container must have no geometry-changing effects"));
        }
    }
    // Check inherited paint where the cut will be repeated, inside the rollbackable edit.
    if output.is_none() && roots.len() > 1 {
        *roots = take_clips_whole(doc, roots)?;
        super::intertwine::check_joining(doc, roots, CMD)?;
        *roots = vec![group_nodes(doc, roots)?];
    }
    // Measure bridges against the stroke the cut will actually use.
    if let Some(output) = output
        && let Some(stroke) = output.stroke.take()
    {
        let node = doc.node(output.cut).ok_or(EngineError::NoNode(output.cut))?;
        // Recoloring a row that SVG writes as invisible would lose the requested color, so add a stroke instead.
        let row = CutOutput::stroke_to_recolor(doc, node).filter(|&row| {
            let Some(AppearanceItem::Stroke(existing)) = node.appearance.items.get(row) else { return false };
            bridges::stroke_exports(&StrokeLayer { paint: stroke.clone(), ..existing.clone() })
        });
        let node = doc.node_mut(output.cut).ok_or(EngineError::NoNode(output.cut))?;
        CutOutput::apply_stroke(node, &stroke, row);
    }
    let PreparedCut { open, fallback_stroke } = prepare_bridged_cut(doc, roots, cut, placements, bridges, output.as_ref())?;
    let node = doc.node_mut(cut).ok_or(EngineError::NoNode(cut))?;
    if let NodeKind::Path { path, live, .. } = &mut node.kind {
        *path = open;
        *live = None;
        node.appearance.items.retain(|item| !item.is_fill());
        if let Some(stroke) = fallback_stroke {
            node.appearance.items.push(AppearanceItem::Stroke(stroke));
        }
        // Cell placement still uses whole-point offsets for aligned artwork. Snapping the new
        // bridge endpoints themselves could change their physical widths.
        node.extras_mut().pixel_aligned = false;
    }
    Ok(())
}

fn step_and_repeat(s: &mut Session, p: &Value) -> Result<Value> {
    check_numbers(p, &["gap", "gapX", "gapY", "margin"], CMD)?;
    check_switches(p, &["patterns"], CMD)?;
    let fill = switch_or(p, "fill", false, CMD)?;
    let alt = match p.get("rotate").filter(|v| !v.is_null()) {
        None => Alternate::None,
        Some(v) => match v.as_str() {
            Some("none") => Alternate::None,
            Some("columns") => Alternate::Columns,
            Some("rows") => Alternate::Rows,
            _ => return Err(bad(CMD, "`rotate` must be \"none\", \"columns\" or \"rows\"")),
        },
    };
    let gap = super::f64_or(p, "gap", 0.0);
    let (gx, gy) = (super::f64_or(p, "gapX", gap), super::f64_or(p, "gapY", gap));
    let margin = super::f64_or(p, "margin", 0.0);
    if !(gx.is_finite() && gy.is_finite() && margin.is_finite()) {
        return Err(bad(CMD, "gaps and margin must be finite"));
    }
    if margin < 0.0 {
        return Err(bad(CMD, "`margin` must be 0 or more"));
    }
    let (rows, cols) = if fill { (1, 1) } else { (count_param(p, "rows")?, count_param(p, "columns")?) };
    let sheet = sheet_param(p)?;
    let roots = selected_roots(s)?;
    if roots.is_empty() {
        return Err(EngineError::Other("nothing selected".into()));
    }
    let state = s.doc()?;
    let bridges = bridge_params(p)?;
    if bridges.is_some() && state.global_edit.is_some() {
        return Err(bad(CMD, "exit Global Edit before adding cut bridges"));
    }
    let d = &state.doc;
    let cut = match p.get("cutId").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => {
            let id = NodeId(v.as_u64().ok_or_else(|| bad(CMD, "`cutId` must be an object id"))?);
            let held = roots.iter().filter_map(|r| d.node(*r)).any(|n| {
                let mut found = false;
                n.walk(&mut |c| found |= c.id == id);
                found
            });
            if !held {
                return Err(bad(CMD, "`cutId` must be part of the selection"));
            }
            Some(id)
        }
    };
    let mut cut_output = CutOutput::from_params(s, p, cut)?;
    let grouped = trial_artwork(d, &roots, cut_output.as_ref())?;
    let (art_doc, art_roots) = grouped.as_ref().map_or((d.as_ref(), roots.as_slice()), |(doc, group)| (doc, std::slice::from_ref(group)));
    let art_bounds = if cut.is_none() || (fill && sheet.is_none()) { art_doc.bounds_of(art_roots, false) } else { None };
    let b = cut.map_or(art_bounds, |id| d.bounds_of(&[id], false));
    let b = b.ok_or_else(|| EngineError::Other("the selection has no bounds".into()))?;
    let (w, h) = (b.width(), b.height());
    if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
        return Err(EngineError::Other("the selection has no area to repeat".into()));
    }
    if w + gx <= EPS || h + gy <= EPS {
        return Err(bad(CMD, "a negative gap must be smaller than the width or height it is between"));
    }
    let anchor = if fill {
        let sheet = sheet.or_else(|| fill_sheet(d, art_bounds, b, grouped.is_some() && cut_output.is_some()));
        let sheet = sheet.ok_or_else(|| EngineError::Other("no sheet to fill".into()))?;
        Some((sheet, margin.max(0.0)))
    } else {
        None
    };
    // With a pixel-aligned object or an instance of a pixel-aligned symbol in the selection, every
    // cell moves by whole points, so the snap leaves each copy as it moved it and the objects in a
    // copy keep their places against each other.
    // The pitch and the first cell's place are rounded up, so neighbors never come closer than asked
    // and the first cell stays inside the sheet.
    let symbols = super::object::aligned_symbols(art_doc);
    // A trial has taken a separate cut out of the artwork.
    let separate_cut = cut_output.as_ref().and_then(|output| d.node(output.cut));
    let aligned = art_roots.iter().filter_map(|r| art_doc.node(*r)).chain(separate_cut).any(|n| super::object::snaps_after_edit(n, &symbols));
    let whole = |v: f64| if aligned { (v - GRID_EPS).ceil() } else { v };
    // A half turn about the center maps x to 2 × center − x. On the pixel grid, twice the center is
    // rounded up to whole points, so a turned copy also moves its objects by whole points; it then
    // sits up to a point right of and below its cell, and the pitch and the fill make room for that.
    let c2 = b.center().to_vec2() * 2.0;
    let turn = if aligned && alt != Alternate::None {
        let mut rounded = Vec2::new(whole(c2.x), whole(c2.y));
        if rounded.x < c2.x - EPS {
            rounded.x += 1.0;
        }
        if rounded.y < c2.y - EPS {
            rounded.y += 1.0;
        }
        rounded - c2
    } else {
        Vec2::ZERO
    };
    let center = (c2 + turn) / 2.0;
    let clearance = match alt {
        Alternate::Columns => Vec2::new(turn.x, 0.0),
        Alternate::Rows => Vec2::new(0.0, turn.y),
        Alternate::None => Vec2::ZERO,
    };
    let pitch = |v: f64| {
        if !aligned {
            return v;
        }
        let rounded = whole(v).max(1.0);
        if rounded < v - EPS { rounded + 1.0 } else { rounded }
    };
    let (gx, gy) = match super::given(p, "spacing") {
        None => (gx, gy),
        Some(mode) if mode == "bounds" => (gx, gy),
        Some(mode) if mode == "contour" => {
            if gx < 0.0 || gy < 0.0 {
                return Err(bad(CMD, "contour gaps must be 0 or more"));
            }
            let no_contour = || bad(CMD, "choose one closed cut contour to measure");
            let cut = cut.or_else(|| (roots.len() == 1).then(|| roots[0])).ok_or_else(no_contour)?;
            if vectorcraft_doc::live::envelope_of(d, cut).is_some() {
                return Err(bad(CMD, "expand the envelope before measuring contour spacing"));
            }
            let path = d.node(cut).and_then(Node::path_data).ok_or_else(no_contour)?;
            let outline = contour::Contour::new(path, b.center()).map_err(|why| bad(CMD, why))?;
            let same = [(false, false), (true, true)];
            let turned = [(false, true), (true, false)];
            let x = if alt == Alternate::Columns { turned } else { same };
            let y = if alt == Alternate::Rows { turned } else { same };
            // A whole-point turn can move the turned copy by `turn`. Reserve that distance before computing the gap.
            let (dx, dy) = (gx + turn.hypot(), gy + turn.hypot());
            // Two or more cells apart, the separating axis' bounding boxes already guarantee the gap.
            let raw_y = y.into_iter().map(|pair| outline.pitch(true, pair, 0.0, dy)).fold((h + dy) / 2.0, f64::max);
            let py = pitch(raw_y + clearance.y);
            let mut px = x.into_iter().map(|pair| outline.pitch(false, pair, 0.0, dx)).fold((w + dx) / 2.0, f64::max);
            if fill || (rows > 1 && cols > 1) {
                let diagonal = if alt == Alternate::None { same } else { turned };
                let diagonal_gap = dx.min(dy);
                for pair in diagonal {
                    px = px.max(outline.pitch(false, pair, py, diagonal_gap)).max(outline.pitch(false, pair, -py, diagonal_gap));
                }
            }
            (px - w, raw_y - h)
        }
        _ => return Err(bad(CMD, "`spacing` must be `bounds` or `contour`")),
    };
    let (gx, gy) = if aligned { (pitch(w + gx + clearance.x) - w, pitch(h + gy + clearance.y) - h) } else { (gx, gy) };
    let origin = anchor.map_or(Vec2::ZERO, |(sh, m)| {
        let raw = Vec2::new(sh.x0 + m - b.x0, sh.y0 + m - b.y0);
        let mut origin = Vec2::new(whole(raw.x), whole(raw.y));
        if b.x0 + origin.x < sh.x0 + m - EPS {
            origin.x += 1.0;
        }
        if b.y0 + origin.y < sh.y0 + m - EPS {
            origin.y += 1.0;
        }
        origin
    });
    let (rows, cols) = match anchor {
        Some((sh, m)) => {
            let lead = origin - Vec2::new(sh.x0 + m - b.x0, sh.y0 + m - b.y0);
            let (sw, sh) = (sh.width() - lead.x - 2.0 * m, sh.height() - lead.y - 2.0 * m);
            let (rows, cols) = fill_counts(sw, sh, 0.0, w, h, gx, gy);
            // Turned cells have odd indices; an unturned cell may follow the last one that fits.
            let alternating_count = |room, size, gap, shift, count: usize| count.min((fit_count(room - shift, size, gap) / 2 * 2).saturating_add(1));
            match alt {
                Alternate::Columns => {
                    let cols = alternating_count(sw, w, gx, turn.x, cols);
                    let turned_rows = fit_count(sh - turn.y, h, gy);
                    if cols > 1 && turned_rows > 0 { (rows.min(turned_rows), cols) } else { (rows, cols.min(1)) }
                }
                Alternate::Rows => {
                    let rows = alternating_count(sh, h, gy, turn.y, rows);
                    let turned_cols = fit_count(sw - turn.x, w, gx);
                    if rows > 1 && turned_cols > 0 { (rows, cols.min(turned_cols)) } else { (rows.min(1), cols) }
                }
                Alternate::None => (rows, cols),
            }
        }
        None => (rows, cols),
    };
    if rows == 0 || cols == 0 {
        return Err(EngineError::Other("the selection does not fit the sheet".into()));
    }
    if rows.saturating_mul(cols) > MAX_CELLS {
        return Err(bad(CMD, format!("more than {MAX_CELLS} copies")));
    }
    let sc = Scaling { patterns: repeat_patterns(s, p, &roots, grouped.as_ref(), cut_output.as_ref())?, ..Scaling::default() }.for_edit();
    if bridges.is_none() && cut_output.is_none() && rows == 1 && cols == 1 && origin == Vec2::ZERO && roots.len() == 1 {
        let selection = &s.doc()?.selection;
        let mut next_selection = selection.clone();
        next_selection.set([roots[0]]);
        if next_selection == *selection {
            return Ok(json!({ "ids": [roots[0].0], "rows": 1, "columns": 1, "count": 1 }));
        }
    }
    let cells = layout(w, h, gx, gy, rows, cols, alt);
    let place = |c: &Cell| -> Affine {
        let t = Affine::translate(origin + Vec2::new(c.dx, c.dy));
        if c.turned { t * Affine::translate(center) * rotate_deg(180.0) * Affine::translate(-center) } else { t }
    };
    let first = Affine::translate(origin);
    let transform_mesh = |doc: &Document, id| {
        let ancestors = doc.ancestry(id)?;
        (first != Affine::IDENTITY && roots.iter().any(|id| ancestors.contains(id))).then_some((first, sc))
    };
    let (ids, cut_ids) = s.edit_with_mesh_effect("Step and Repeat", super::globaledit::MeshEffect::Transform(&transform_mesh), |d, sel| {
        let mut roots = roots.clone();
        if let Some(bridges) = bridges {
            apply_bridged_cut(d, &mut roots, cut, cells.iter().map(place), bridges, &mut cut_output)?;
        }
        let cut = cut_output.as_ref().map(|output| output.extract(d, &mut roots).map(|cut| (output, cut))).transpose()?;
        if roots.len() > 1 {
            roots = take_clips_whole(d, &roots)?;
        }
        // Count the artwork left after extraction, the cut placed separately, and any wrapper
        // the remaining artwork needs. A limit error rolls back extraction with the rest of the edit.
        let objects = roots
            .iter()
            .filter_map(|id| d.node(*id))
            .chain(cut.iter().map(|(_, node)| node.as_ref()))
            .fold(usize::from(roots.len() > 1), |sum, node| sum.saturating_add(node.count_with_masks()));
        if objects.saturating_mul(cells.len() - 1) > MAX_COPIED_OBJECTS {
            return Err(bad(CMD, format!("the copies would hold more than {MAX_COPIED_OBJECTS} objects")));
        }
        if roots.len() > 1 {
            super::intertwine::check_joining(d, &roots, CMD)?;
            roots = vec![group_nodes(d, &roots)?];
        }
        // Collect the artwork copies for insertion beside their originals.
        let on_area_before = super::object::on_drawing_area(d, &roots);
        let placements = d.corner_placements(roots.iter().copied());
        let mut originals: Vec<Arc<Node>> = roots.iter().filter_map(|id| d.node(*id).cloned().map(Arc::new)).collect();
        let mut lists: Vec<(NodeId, Vec<Node>)> = originals.iter().map(|n| (n.id, Vec::with_capacity(cells.len()))).collect();
        let mut cuts = Vec::new();
        if let Some((_, node)) = &cut {
            cuts.reserve_exact(cells.len());
            cuts.push((**node).clone());
            originals.push(Arc::clone(node));
        }
        let mut gradients = super::object::DrawnGradients::default();
        let mut copied: Vec<NodeId> = vec![];
        let mut copied_on_area: Vec<NodeId> = vec![];
        for c in &cells {
            if c.row == 0 && c.col == 0 {
                continue;
            }
            let m = place(c);
            let sources: Vec<Arc<Node>> = originals.iter().map(|n| gradients.source(d, n, m, sc)).collect();
            // The artwork and cut share one ID map even when they go on separate layers.
            let mut parts = d.reid_connector_parts(&sources);
            if cut.is_some() {
                cuts.extend(parts.pop());
            }
            for (mut n, (orig_id, list)) in parts.into_iter().zip(&mut lists) {
                if let Some(placement) = placements.get(orig_id) {
                    n.start_corner_axes(*placement, Some((m, sc.repeater_extent)));
                }
                n.transform(m, sc);
                super::object::keep_pixel_aligned(&mut n, sc);
                if on_area_before.contains(orig_id) {
                    copied_on_area.push(n.id);
                }
                copied.push(n.id);
                list.push(n);
            }
        }
        if !copied.is_empty() {
            // The copy of the last cell goes directly above its original and the first cell's on top.
            for (_, list) in &mut lists {
                list.reverse();
            }
            d.insert_beside(lists, false)?;
            super::typecmd::refresh_bounds_of(d, &copied);
            super::object::ensure_stayed_on_drawing_area(d, &copied_on_area)?;
        }
        if first != Affine::IDENTITY {
            let mut masks = TransformedMasks::default();
            for id in &roots {
                if let Some(n) = d.node_mut(*id) {
                    n.transform_with(first, sc, &mut masks);
                    super::object::keep_pixel_aligned_with(n, sc, &mut masks);
                }
            }
            super::object::ensure_stayed_on_drawing_area(d, &on_area_before)?;
        }
        let mut out: Vec<NodeId> = roots.clone();
        out.extend(copied);
        let cut_ids = cut.map(|(output, _)| output.place(d, cuts, &cells, place, sc)).transpose()?;
        sel.set(out.iter().copied().chain(cut_ids.iter().flatten().copied()));
        if out.is_empty() {
            out.extend(cut_ids.iter().flatten().copied());
        }
        Ok((out, cut_ids))
    })?;
    let mut report = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "rows": rows, "columns": cols, "count": cells.len() });
    if let Some(cut_ids) = cut_ids {
        report["cutIds"] = json!(cut_ids.iter().map(|id| id.0).collect::<Vec<_>>());
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
