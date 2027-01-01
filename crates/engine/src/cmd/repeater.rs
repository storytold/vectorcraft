//! Object › Repeat › Repeater and the Repeater panel: copies of one or more shapes on a grid that
//! fills a boundary shape, clipped to it.
//!
//! A Repeater is a Repeat (`NodeKind::Repeat`) of kind `RepeatKind::Repeater`: its source holds the
//! shapes, then the boundary (a path, compound path, type or image) last. `vectorcraft_doc::repeater`
//! lays the copies out, and [`boundary`] chooses the boundary and finds the region of type. `object.repeater.make` builds one from the selection, `object.repeater.options`
//! changes its Grid layout as one undo step, and `object.repeater.info` reads the options for the
//! panel. Release and Expand are the Repeat commands (`object.repeat.release`,
//! `object.repeat.expand`): Release gives the shapes and the boundary back, Expand turns the
//! Repeater into a clip group when clipped, otherwise a group of whole copies.
//! `object.repeater.toSymbolSet` turns it into a symbol set, which the symbolism tools change.
//! [`last`] keeps the Repeater made, changed or released last, whose settings a new Repeater can
//! start from.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect, Vec2};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::repeater::{
    BACKDROP_SIDE, BackdropMode, BackdropSample, BoundaryDistortion, HexGrid, HexLayout, MIN_FIXED_SEGMENT_GAP, RepeaterBackdrop, RepeaterGeometry,
    RepeaterGrid, RepeaterPath, RepeaterRadial, RepeaterScatter,
};
use vectorcraft_doc::repeater_recursion::RepeaterRecursion;
use vectorcraft_doc::repeater_shapes::RepeaterShapes;
use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea, template_name_in};
use vectorcraft_doc::swatches::{node_paints, override_paints, walk_with_masks};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind, PatternDef, RepeatKind, RepeatSpec, Shared};
use vectorcraft_render::effects::{
    appearance_graphic_symbols, graphic_symbols, has_plugin_effect, is_geometry, pin_transforms, reshaped_clip_outline,
};

use super::textwrap::WrapRefreshBudget;

use super::patterncmds::{is_repeater, readable_roots, selected_repeats};
use super::{
    CommandSpec, Result, Session, bad, check_numbers, check_switches, cmd, given, has_doc, has_selection, id_param, number_in, number_or, switch_or,
};

pub(super) use boundary::boundary_letters;
use boundary::{CreateMode, Fill, create_mode, saved_region};
pub use boundary::{REPEATER_BOUNDARY_KINDS, repeater_create_mode};

mod boundary;
pub(crate) mod last;
mod sources;
mod stores;
mod symbol_set;

/// The number options, in the order the panel shows them.
const NUMBERS: [&str; 12] =
    ["extentW", "extentH", "spaceX", "spaceY", "shiftX", "shiftY", "content", "angle", "copyRotation", "scaleMin", "scaleMax", "toneRotation"];

/// The true-or-false options.
const SWITCHES: [&str; 10] = [
    "fixedTileCount",
    "resizeChangesCount",
    "verticalFirst",
    "flipRowsHorizontal",
    "flipRowsVertical",
    "flipColumnsHorizontal",
    "flipColumnsVertical",
    "clipped",
    "distorted",
    "rotateByTone",
];

pub fn specs() -> Vec<CommandSpec> {
    let mut specs = vec![
        cmd!(
            "object.repeater.make",
            "Repeater",
            ["Object", "Repeat"],
            None,
            "{ids?: two or more outermost objects (one is enough with createMode all; default: the selection),boundary?: id (the path, compound path, text object or image the copies fill: type by its letters, which follow edits of the text, and an image by its frame), createMode?: largest|first|all (what the copies fill without boundary; largest: the outermost path, compound path, text object or image with the largest geometric bounds area, guides and text without a visible character excluded, backmost in a tie; first: the first of ids, or the object selected first; all: every object is repeated, on a new rectangle without paint, three steps of the grid wide and high around them; an error with boundary; default: prefs repeaterCreateMode; a saved step or a call from a running filter plug-in without it fills the largest path or compound path), data?: {format, geometry} (start from copied geometry even with repeaterLastSettings off; without data use the preference, or defaults in saved steps and calls from a running filter plug-in; listed defaults assume no starting settings; a hex grid in them is fitted to the shapes; call options apply over any start), geometry?: grid|alongPath|offsetPath|zigZag|waves|concentric|spiral|offsetSpiral|polygonalSpiral|swirlingLines|sunflower|random|dispersed|halton|hammersley|scattered|shapes|template|recursion (grid), pathOptions?: {mode?: distance|nodes|nodesAndSegments, shape?: default|line|ellipse|rectangle, shift?, spacing?, gap?, amplitude?: pt, scaling?: %, frequency?: cycles, rotateByPath?, scaledPath?, proportionalScaling?, fixedSegmentGap?: bool (ZigZag and Waves with fixedSegments 0 then need a gap of at least 0.001 pt; Concentric, Spiral, Offset Spiral and Polygonal Spiral read radialOptions.gap), fixedCount?, fixedStripes?, fixedSegments?: integer (0 means automatic)}, radialOptions?: object (radii, gap, ring or spiral settings), scatterOptions?: {count?, seed?, baseX?, baseY?: integers (count is a target: a crowded boundary or the work limit can leave fewer copies), minimumSeparation?: pt}, randomize?: bool, shapeOptions?: {guide?: circle|rectangle|boundary (a boundary with several contours makes at most one ring), radius?, ringSpacing?: pt, rings?: integer}, recursionOptions?: {minSize?, maxSize?: pt, tolerance?: 0..1, sampleColors?: bool}, templateId?: id of a group whose named areas match source objects, sourceSelection?: together|cycle|random|backdrop (together), sourceSeed?: nonnegative 32-bit integer, extentW?, extentH?: pt (the cell; default: the shapes' size, scaled up with its proportions kept until the larger side is at least 1 pt, then a side under 0.01 pt raised to 0.01 pt; a side with no length gets 1 pt), spaceX?, spaceY?: pt (the gap between cells; default: a quarter of the default cell, even when extentW or extentH is given; extentW + spaceX and extentH + spaceY must each be above 0), shiftX?, shiftY?: % (every other row moves across, every other column down, by this much of a step; -1000..1000 inclusive; 0), hexGrid?: none|auto|hexByRow|hexByColumn|matchShape (none; the others fit the cell to the shapes, with symbol instances measured by their artwork, keeping their proportions inside extentW and extentH, and set the spaces and shifts for an even gap around each hexagon; auto is by row for a cell at least as tall as it is wide, otherwise by column; matchShape sets angle from the edges of the one closed regular hexagon among ids, an error for other shapes or with a different angle; an error with a different spaceX, spaceY, shiftX or shiftY, or with fixedTileCount), hexGap?: pt between the tiles of a hex grid (above minus the cell's width by row or height by column; 0; needs hexGrid), content?: % of the cell a copy fills (0..1000; 100), angle?: deg clockwise (0), copyRotation?: deg clockwise (turns every copy about its own center; -360..360 inclusive; 0), fixedTileCount?: bool (a whole number of cells across and down the boundary), resizeChangesCount?: bool (a stretch changes the number of copies instead of scaling them, as object.transform's repeaterExtent, with Grid geometry and no template; default: the starting settings', else prefs repeaterResizeChangesCount; a saved step or a call from a running filter plug-in with neither leaves the Repeater without one), verticalFirst?: bool (draw column by column), flipRowsHorizontal?, flipRowsVertical?, flipColumnsHorizontal?, flipColumnsVertical?: bool (flip every other row or column), clipped?: bool (true, or false with createMode all; true: clip the copies to the boundary; false: draw whole copies whose centers are inside it), distorted?: bool (false, apply the boundary's shape effects to the repeated content), scaling?, colorizer?: none|backdropContent (default none), scaleMin?, scaleMax?: % 0..1000 (20, 100; outside it: an error), rotateByTone?: bool (false), toneRotation?: deg clockwise -360..360 (45; outside it: an error)} make a Repeater that arranges copies of the shapes in the boundary. If the default Grid without a hex grid reaches the 100,000-copy limit or runs out of layout work, VectorCraft tries a minimum of 1 pt per cell side with gaps of a quarter of that side → {id}",
            has_selection,
            make
        ),
        cmd!(
            "object.repeater.options",
            "Repeater Options",
            [],
            None,
            "{ids?: Repeaters (default: the selected ones), geometry?, pathOptions?, radialOptions?, scatterOptions?, randomize?: bool, shapeOptions?, recursionOptions?, templateId? (null clears the template), sourceSelection?, sourceSeed?, extentW?, extentH?, spaceX?, spaceY?, shiftX?, shiftY?, hexGrid?, hexGap?: pt (needs a hex grid that is on or turned on here; without hexGrid, a different space or shift, or fixedTileCount, turns the hex grid off), content?, angle?: deg clockwise, copyRotation?: deg clockwise, fixedTileCount?, resizeChangesCount?, resizeChangesCountDefault?: bool (the resizeChangesCount that a Repeater saved before that option existed gets with its first change here; default: prefs repeaterResizeChangesCount; a saved step without it leaves the Repeater without one), verticalFirst?, flipRowsHorizontal?, flipRowsVertical?, flipColumnsHorizontal?, flipColumnsVertical?, clipped?, distorted?, scaling?, colorizer?, scaleMin?, scaleMax?, rotateByTone?, toneRotation?: deg clockwise (as object.repeater.make)} set the Repeater options as one undo step; layout option objects accept partial updates; no undo step when nothing changes → {changed: count}",
            has_doc,
            options
        ),
        cmd!(
            query "object.repeater.info",
            "Repeater Info",
            [],
            None,
            "{ids?: Repeaters (default: the selected ones)} → {repeaters: [{id, boundary: id, shapes: count, copies: count, geometry, pathOptions, radialOptions, scatterOptions, shapeOptions, recursionOptions, templateAreas, sourceSelection, sourceSeed, extentW, extentH, spaceX, spaceY, shiftX, shiftY, hexGrid, hexGap (only with a hex grid), content, angle, copyRotation, fixedTileCount, resizeChangesCount (prefs repeaterResizeChangesCount for a Repeater without its own), verticalFirst, flipRowsHorizontal, flipRowsVertical, flipColumnsHorizontal, flipColumnsVertical, clipped, distorted, scaling, colorizer, scaleMin, scaleMax, rotateByTone, toneRotation}]}",
            has_doc,
            info
        ),
        cmd!(
            "object.repeater.tool",
            "Repeater Tool",
            [],
            None,
            "{} choose the Repeater tool: with the shapes to repeat selected, a click on a path, compound path, text object or image makes it the boundary of a new Repeater (Esc or Enter goes back to the tool before)",
            has_doc,
            tool
        ),
    ];
    specs.extend(sources::specs());
    specs.extend(stores::specs());
    specs.extend(symbol_set::specs());
    specs
}

fn backdrop_mode(p: &Value, key: &str, current: BackdropMode, cmd: &str) -> Result<BackdropMode> {
    match super::given(p, key) {
        None => Ok(current),
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| bad(cmd, format!("{key} must be none or backdropContent"))),
    }
}

fn merge_settings<T: DeserializeOwned>(current: Value, updates: &Value, name: &str, cmd: &str) -> Result<T> {
    let changes = updates.as_object().ok_or_else(|| bad(cmd, format!("{name} must be an object")))?;
    let Value::Object(mut current) = current else {
        return Err(bad(cmd, format!("invalid stored {name}")));
    };
    for (key, value) in changes {
        let saved = current.get_mut(key).ok_or_else(|| bad(cmd, format!("unknown {name} field {key}")))?;
        *saved = value.clone();
    }
    serde_json::from_value(Value::Object(current)).map_err(|err| bad(cmd, format!("{name}: {err}")))
}

fn apply_layout_options(p: &Value, grid: &mut RepeaterGrid, cmd: &str) -> Result<()> {
    if let Some(v) = super::given(p, "geometry") {
        grid.geometry = serde_json::from_value(v.clone()).map_err(|err| bad(cmd, format!("geometry: {err}")))?;
    }
    if let Some(v) = super::given(p, "sourceSelection") {
        grid.source_selection =
            serde_json::from_value(v.clone()).map_err(|_| bad(cmd, "sourceSelection must be together, cycle, random or backdrop"))?;
    }
    if let Some(v) = super::given(p, "sourceSeed") {
        grid.source_seed =
            v.as_u64().and_then(|seed| u32::try_from(seed).ok()).ok_or_else(|| bad(cmd, "sourceSeed must be a nonnegative 32-bit integer"))?;
    }
    if let Some(v) = super::given(p, "pathOptions") {
        let path: RepeaterPath = merge_settings(json!(grid.path_options), v, "pathOptions", cmd)?;
        if !path.valid() {
            return Err(bad(cmd, "path options are out of range"));
        }
        *grid.path_options = path;
    }
    if let Some(v) = super::given(p, "radialOptions") {
        let radial: RepeaterRadial = merge_settings(json!(grid.radial_options), v, "radialOptions", cmd)?;
        if !radial.valid() {
            return Err(bad(cmd, "radial options are out of range"));
        }
        *grid.radial_options = radial;
    }
    if let Some(v) = super::given(p, "scatterOptions") {
        let scatter: RepeaterScatter = merge_settings(json!(grid.scatter_options), v, "scatterOptions", cmd)?;
        if !scatter.valid() {
            return Err(bad(cmd, "scatter options are out of range or Halton bases share a factor"));
        }
        *grid.scatter_options = scatter;
    }
    if let Some(v) = super::given(p, "shapeOptions") {
        let options: RepeaterShapes = merge_settings(json!(grid.shape_options), v, "shapeOptions", cmd)?;
        if !options.valid() {
            return Err(bad(cmd, "shape options require a nonzero ring spacing and a valid radius and ring count"));
        }
        *grid.shape_options = options;
    }
    if let Some(v) = super::given(p, "recursionOptions") {
        let options: RepeaterRecursion = merge_settings(json!(grid.recursion_options), v, "recursionOptions", cmd)?;
        if !options.valid() {
            return Err(bad(cmd, "recursion options require positive tile sizes, maxSize at least minSize, and tolerance from 0 to 1"));
        }
        *grid.recursion_options = options;
    }
    if switch_or(p, "randomize", false, cmd)? {
        if !grid.geometry.is_scatter() {
            return Err(bad(cmd, "randomize requires a scatter geometry"));
        }
        grid.scatter_options.seed = grid.scatter_options.seed.wrapping_add(1);
    }
    if grid.fixes_path_gap() && grid.path_options.gap < MIN_FIXED_SEGMENT_GAP {
        let need = format!("ZigZag and Waves with fixedSegmentGap and fixedSegments 0 need a pathOptions.gap of at least {MIN_FIXED_SEGMENT_GAP} pt");
        return Err(bad(cmd, need));
    }
    Ok(())
}

/// A source group is read once. The layout keeps the named areas, so it has no external node reference.
fn template_id(p: &Value, cmd: &str) -> Result<Option<NodeId>> {
    p.get("templateId")
        .filter(|value| !value.is_null())
        .map(|value| value.as_u64().map(NodeId).ok_or_else(|| bad(cmd, "templateId must be a group id")))
        .transpose()
}

fn template_from_group(doc: &Document, id: NodeId, cmd: &str) -> Result<RepeaterTemplate> {
    let Some(NodeKind::Group { children, .. }) = doc.node(id).map(|node| &node.kind) else {
        return Err(bad(cmd, "the template must be a group of named areas"));
    };
    let symbols = doc.symbol_boxes();
    let areas = children
        .iter()
        .filter(|node| node.visible && !node.is_clipping_path())
        .filter_map(|node| {
            let (name, bounds) = (template_name_in(node, |symbol| symbols.base_symbol(symbol))?, node.geometric_bounds_with(&symbols)?);
            (bounds.width() > 0.0 && bounds.height() > 0.0).then(|| TemplateArea { name: name.to_owned(), bounds })
        })
        .collect();
    RepeaterTemplate::new(areas).ok_or_else(|| bad(cmd, "the template group needs named areas with positive width and height"))
}

/// Whether `spec` is a Template Repeater with a template but no source to place in its areas
/// ([`RepeatSpec::has_template_source`]).
fn lacks_template_source(spec: &RepeatSpec, doc: &Document) -> bool {
    matches!(&spec.kind, RepeatKind::Repeater(grid) if grid.geometry == RepeaterGeometry::Template && grid.template.is_some())
        && !spec.has_template_source(&doc.symbol_boxes())
}

fn validate_template_sources(spec: &RepeatSpec, doc: &Document, cmd: &str) -> Result<()> {
    if lacks_template_source(spec, doc) {
        return Err(bad(cmd, "name at least one source object with positive width and height to match a template area"));
    }
    Ok(())
}

/// Check the Template Repeaters that hold the `edited` ones in `staged`, the document `doc` after
/// the edit: each one that had a source to place in `doc` still has one. [`layouts_valid`] checks
/// that every Repeater around the edited ones lays out.
pub(crate) fn validate_containing(doc: &Document, staged: &Document, edited: &[NodeId], cmd: &str) -> Result<()> {
    let mut seen = HashSet::new();
    for id in edited.iter().flat_map(|id| staged.ancestry(*id).unwrap_or_default()) {
        if !seen.insert(id) {
            continue;
        }
        let Some(NodeKind::Repeat(spec)) = staged.node(id).map(|n| &n.kind) else { continue };
        if validate_template_sources(spec, staged, cmd).is_err()
            && let Some(NodeKind::Repeat(was)) = doc.node(id).map(|n| &n.kind)
            && validate_template_sources(was, doc, cmd).is_ok()
        {
            return Err(bad(cmd, "the Template Repeater around this one needs a named source with positive width and height"));
        }
    }
    Ok(())
}

/// What art draws with that is kept outside the document. A change of it can change how unedited
/// art paints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RenderInputs {
    /// The fonts type is set in.
    Fonts,
    /// The installed plug-ins, whose live effects reshape and paint art.
    Plugins,
}

struct BackdropSampler<'a> {
    source: &'a Document,
    // Build the rendering document only when a boundary actually needs a sample.
    isolated: Option<Document>,
    brushes: Option<Vec<vectorcraft_brush::Brush>>,
    /// The inputs that changed, and the document before the refresh that follows them.
    inputs: Option<(RenderInputs, &'a Document)>,
    /// The document before the edit.
    before: Option<&'a Document>,
    /// The art of the opacity masks refreshed so far ([`refreshed_mask`]), by the art now and before the edit.
    masks: HashMap<(*const Node, Option<*const Node>), RefreshedMask>,
}

/// The art of an opacity mask now and before the edit, kept so that no other art gets their addresses, and
/// what refreshing it made: `None` when nothing in it changed.
struct RefreshedMask {
    _art: Arc<Node>,
    _old: Option<Arc<Node>>,
    refreshed: Option<Arc<Node>>,
}

impl<'a> BackdropSampler<'a> {
    fn new(source: &'a Document) -> Self {
        Self { source, isolated: None, brushes: None, inputs: None, before: None, masks: HashMap::new() }
    }

    /// Whether Repeater `id` had `boundary` before the edit, wherever in the document it was.
    fn had_boundary(&self, id: NodeId, boundary: &Arc<Node>) -> bool {
        let was = self.before.and_then(|before| before.stored_node(id)).map(|(node, _)| &node.kind);
        matches!(was, Some(NodeKind::Repeat(was)) if was.boundary() == Some(boundary))
    }

    fn inputs_affect(&mut self, boundary: &Node) -> bool {
        let Some((inputs, before)) = self.inputs else { return false };
        let brushes = self.brushes.get_or_insert_with(|| vectorcraft_brush::library(self.source));
        inputs_affect_backdrop(inputs, before, self.source, brushes, boundary)
    }

    /// The colors `boundary` shows, or `None` when it has no area. An error when there isn't enough
    /// memory for the inks of a CMYK image in it.
    fn sample(&mut self, boundary: &Node) -> Result<Option<BackdropSample>> {
        let Some(region) = boundary.geometric_bounds() else { return Ok(None) };
        let side = region.width().max(region.height());
        if !(side.is_finite() && region.area().is_finite() && region.area() > 0.0) {
            return Ok(None);
        }
        let scale = (BACKDROP_SIDE as f64 / side).min(16.0);
        let w = (region.width() * scale).ceil().clamp(1.0, BACKDROP_SIDE as f64) as u16;
        let h = (region.height() * scale).ceil().clamp(1.0, BACKDROP_SIDE as f64) as u16;
        // Map the entire boundary to the rounded raster, including its fractional last row.
        let view =
            Affine::scale_non_uniform(f64::from(w) / region.width(), f64::from(h) / region.height()) * Affine::translate(-region.origin().to_vec2());
        let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), skip_templates: true, ..Default::default() };
        let mut layer = Node::layer(NodeId(u64::MAX), "Backdrop", vectorcraft_doc::LayerColor::Preset(0));
        let Some(children) = layer.children_mut() else { return Ok(None) };
        children.push(Arc::new(boundary.clone()));
        let layers = vec![Arc::new(layer)];
        // The opacity mask of the boundary holds art of its own, whose appearances can read symbol art
        // that nothing else reads.
        let mut masked;
        let sampled_doc = if boundary.extras().mask.is_some() {
            masked = without_read_templates(self.source, layers);
            &mut masked
        } else {
            let art = self.isolated.get_or_insert_with(|| without_read_templates(self.source, vec![]));
            art.layers = layers;
            art
        };
        let failed = vectorcraft_render::decode_failures();
        let sampled = vectorcraft_color::cms::with_active(super::colormgmt::doc_cms(self.source), || {
            vectorcraft_render::Renderer::for_pictures().render(sampled_doc, u32::from(w), u32::from(h), view, &opts)
        });
        super::rasterfx::refuse_without_inks(failed)?;
        let pixels = sampled.pixels.as_chunks::<4>().0.iter().map(|&[r, g, b, _]| [r, g, b]).collect();
        Ok(BackdropSample::new(w as usize, h as usize, view.inverse(), pixels))
    }
}

/// `source` with only `layers`, without the template sublayers that an appearance in them, or in the
/// art of its symbols and patterns, would read.
fn without_read_templates(source: &Document, layers: Vec<Arc<Node>>) -> Document {
    let mut art = source.clone();
    art.layers = layers;
    let filtered = match art.without_template_sublayers() {
        Cow::Owned(filtered) => Some(filtered),
        Cow::Borrowed(_) => None,
    };
    filtered.unwrap_or(art)
}

/// [`BackdropSampler::sample`] of `boundary` in `doc`.
pub(crate) fn sample_backdrop(doc: &Document, boundary: &Node) -> Result<Option<BackdropSample>> {
    BackdropSampler::new(doc).sample(boundary)
}

fn backdrop_uses_resources(node: &Node) -> bool {
    let appearance = &node.appearance;
    node.extras().mask.is_some()
        || !matches!(node.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        || !appearance.effects.is_empty()
        || appearance.items.iter().any(|item| {
            !item.effects().is_empty()
                || !matches!(item.paint(), Paint::None | Paint::Solid { swatch: None, .. })
                || matches!(item, AppearanceItem::Stroke(stroke) if stroke.brush.is_some())
        })
        || node.children().is_some_and(|children| children.iter().any(|child| backdrop_uses_resources(child)))
}

/// Follow artwork references that can bring art painted with `inputs` (text, plug-in effects) or
/// changed stored artwork into a boundary.
fn inputs_affect_backdrop(inputs: RenderInputs, before: &Document, doc: &Document, brushes: &[vectorcraft_brush::Brush], root: &Node) -> bool {
    let mut pending = vec![root];
    let mut symbols = HashSet::new();
    let mut patterns = HashSet::new();
    let mut brush_names = HashSet::new();
    while let Some(node) = pending.pop() {
        let painted_with_inputs = match inputs {
            // Placed documents paint through a separate loader and may contain live type,
            // even when their art has not been read or the renderer only has a preview.
            RenderInputs::Fonts => matches!(node.kind, NodeKind::Text(_) | NodeKind::PlacedDocument(_)) || effect_can_paint_text(node),
            RenderInputs::Plugins => draws_plugin_effect(doc, node),
        };
        if painted_with_inputs {
            return true;
        }
        let (instance, runs, type_path) = match &node.kind {
            NodeKind::SymbolInstance { symbol, .. } => (Some(symbol.clone()), &[][..], None),
            NodeKind::Text(text) => (None, text.runs.as_slice(), text.type_path_appearance()),
            _ => (None, &[][..], None),
        };
        let inline = runs.iter().filter_map(|run| run.inline.as_ref()).map(|art| art.symbol.clone());
        let on_type_path = type_path.into_iter().flat_map(appearance_graphic_symbols);
        for name in instance.into_iter().chain(inline).chain(graphic_symbols(node)).chain(on_type_path) {
            if symbols.insert(name.clone()) {
                let old = before.symbols.iter().find(|def| def.name == name);
                let current = doc.symbols.iter().find(|def| def.name == name);
                match (old, current) {
                    (Some(old), Some(def)) if Arc::ptr_eq(&old.art, &def.art) => pending.push(def.art.as_ref()),
                    (None, None) => {}
                    _ => return true,
                }
            }
        }
        let extras = node.extras();
        for paint in node_paints(node).chain(override_paints(node)) {
            if let Paint::Pattern { pattern, .. } = paint
                && patterns.insert(pattern.as_str())
            {
                let old = before.patterns.iter().find(|tile| tile.name == *pattern);
                let current = doc.patterns.iter().find(|tile| tile.name == *pattern);
                match (old, current) {
                    (Some(old), Some(tile)) if same_backdrop_pattern(old, tile) => pending.extend(tile.art.iter().map(Arc::as_ref)),
                    (None, None) => {}
                    _ => return true,
                }
            }
        }
        for item in node.appearance.items.iter().chain(type_path.iter().flat_map(|path| &path.items)) {
            if let AppearanceItem::Stroke(stroke) = item
                && let Some(name) = stroke.brush.as_deref()
                && brush_names.insert(name)
                && let Some(brush) = brushes.iter().find(|brush| brush.name == name)
            {
                pending.extend(brush.art());
            }
        }
        if let Some(mask) = &extras.mask {
            pending.push(mask.art.as_ref());
        }
        pending.extend(node.children().into_iter().flatten().map(Arc::as_ref));
    }
    false
}

/// A painted plug-in can introduce a pattern from its result without naming that
/// pattern in the input appearance.
fn effect_can_paint_text(node: &Node) -> bool {
    let appearance = &node.appearance;
    appearance
        .effects
        .iter()
        .chain(appearance.items.iter().flat_map(AppearanceItem::effects))
        .any(|effect| effect.visible && vectorcraft_plugins::effect::plugin_id(&effect.id).is_some_and(vectorcraft_plugins::effect::paints_output))
}

/// Does `node` itself draw what an installed plug-in gives: a visible plug-in effect of its own, of
/// its fills and strokes or of its type path, or a placed document whose file in `doc` is at hand,
/// since its art can have plug-in effects? Without its file a placed document draws its preview.
fn draws_plugin_effect(doc: &Document, node: &Node) -> bool {
    use vectorcraft_doc::placed_document::{full_bytes_cached, read_cached};
    has_plugin_effect(node)
        || match &node.kind {
            NodeKind::PlacedDocument(placed) => {
                read_cached(placed).is_some() || doc.images.get(&placed.key).is_some_and(|blob| full_bytes_cached(placed, blob).is_some())
            }
            NodeKind::Text(text) => text.type_path_appearance().is_some_and(|path| {
                let effects = path.effects.iter().chain(path.items.iter().flat_map(AppearanceItem::effects));
                effects.into_iter().any(|effect| effect.visible && vectorcraft_plugins::effect::plugin_id(&effect.id).is_some())
            }),
            _ => false,
        }
}

/// Does boundary `node`, or a path in it, have a visible plug-in effect? The stored outline is then
/// what the installed plug-in gave.
fn outlined_by_plugin(node: &Node) -> bool {
    has_plugin_effect(node) || node.children().is_some_and(|children| children.iter().any(|child| outlined_by_plugin(child)))
}

/// Does `doc` hold a Repeater, in its layers, its stored art or its brushes (opacity masks
/// included)?
pub(crate) fn holds_repeater(doc: &Document) -> bool {
    fn holds(node: &Node) -> bool {
        matches!(&node.kind, NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(_), .. }))
            || node.extras().mask.as_ref().is_some_and(|mask| holds(&mask.art))
            || node.children().is_some_and(|children| children.iter().any(|child| holds(child)))
    }
    doc.layers.iter().chain(definition_roots(doc)).chain(stored_patterns(doc).flat_map(|tile| &tile.art)).any(|art| holds(art))
        || vectorcraft_brush::library(doc).iter().any(|brush| brush.art().into_iter().any(holds))
}

#[cfg(test)]
thread_local! {
    /// How many times [`refreshed_backdrop`] ran on this thread.
    static BACKDROP_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many id maps [`matching_art`] built on this thread.
    static MATCHING_ID_MAPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times [`refreshed_backdrop`] has run on this thread.
#[cfg(test)]
pub(crate) fn backdrop_visits() -> usize {
    BACKDROP_VISITS.get()
}

/// How many id maps [`matching_art`] has built on this thread.
#[cfg(test)]
pub(crate) fn matching_id_maps() -> usize {
    MATCHING_ID_MAPS.get()
}

#[derive(Clone, Copy)]
struct BackdropChanges {
    resources: bool,
    rendering: bool,
    inputs: Option<RenderInputs>,
}

impl BackdropChanges {
    fn any(self) -> bool {
        self.resources || self.rendering || self.inputs.is_some()
    }

    /// Whether [`refreshed_backdrop`] would return `child` unchanged without reading it. Art the
    /// edit kept at the same place keeps its samples unless the whole document changed. Art
    /// without children or a mask holds no Repeater, since a Repeater keeps its source as
    /// children, so it is passed over without the id map that a shifted sibling index needs.
    fn keeps(self, child: &Arc<Node>, old_at_index: Option<&Arc<Node>>) -> bool {
        (!self.any() && old_at_index.is_some_and(|old| Arc::ptr_eq(old, child))) || (child.children().is_none() && child.extras().mask.is_none())
    }
}

fn same_backdrop_pattern(old: &PatternDef, current: &PatternDef) -> bool {
    old.name == current.name
        && old.tile == current.tile
        && old.tile_type == current.tile_type
        && old.overlap == current.overlap
        && old.art.len() == current.art.len()
        && old.art.iter().zip(&current.art).all(|(a, b)| Arc::ptr_eq(a, b))
}

fn boundary_distortion(boundary: &Node) -> Option<Box<BoundaryDistortion>> {
    let outline = reshaped_clip_outline(boundary)?.map(|(path, rule)| (PathData::from_bezpath(&path), rule));
    let mut pinned = boundary.clone();
    pin_transforms(&mut pinned);
    let effects = pinned.appearance.effects.iter().filter(|effect| effect.visible && is_geometry(&effect.id)).cloned().collect();
    Some(Box::new(BoundaryDistortion { outline, effects }))
}

/// Whether the boundary may paint differently through a definition it references, even when the
/// boundary node itself is unchanged. Compare shared art roots by identity and rendering metadata by value.
fn backdrop_resources_changed(old: &Document, doc: &Document) -> bool {
    !Shared::ptr_eq(&old.swatches, &doc.swatches)
        || old.patterns.len() != doc.patterns.len()
        || old.patterns.iter().zip(&doc.patterns).any(|(a, b)| !same_backdrop_pattern(a, b))
        || old.symbols.len() != doc.symbols.len()
        || old.symbols.iter().zip(&doc.symbols).any(|(a, b)| a.name != b.name || !Arc::ptr_eq(&a.art, &b.art))
        || old.images != doc.images
        || old.unknown.get(vectorcraft_doc::SYMBOL_NINE_SLICE) != doc.unknown.get(vectorcraft_doc::SYMBOL_NINE_SLICE)
        || old.unknown.get(vectorcraft_doc::SYMBOL_SIZES) != doc.unknown.get(vectorcraft_doc::SYMBOL_SIZES)
        || old.unknown.get(vectorcraft_brush::DOC_KEY) != doc.unknown.get(vectorcraft_brush::DOC_KEY)
}

/// Refresh after an edit to a live Repeater boundary or a resource change, or after `inputs`
/// changed outside the document. A font scan can change the painting of existing resource art
/// without changing its measurements, and a plug-in installed or removed can change what a
/// boundary's effects draw and the outline they give it.
/// Return the laid-out document before the first sample changes.
pub(crate) fn refresh_backdrops(
    before: &Document,
    doc: &mut Arc<Document>,
    placed: &HashSet<NodeId>,
    wrap: &mut WrapRefreshBudget,
    inputs: Option<RenderInputs>,
) -> Result<Option<Arc<Document>>> {
    let mut laid_out = None;
    let mut changes = BackdropChanges {
        resources: inputs.is_none() && backdrop_resources_changed(before, doc),
        rendering: before.color_mode != doc.color_mode
            || before.color_profiles != doc.color_profiles
            || before.raster_effects_ppi != doc.raster_effects_ppi,
        inputs,
    };
    // Stored art must settle before layers sample it. A pass can change a definition used by
    // another definition (or a nested boundary), so propagate until samples stop changing.
    // Use the drawing nesting limit to bound work even for cyclic definitions.
    for stored in [true, false] {
        for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
            let refreshed = if stored {
                refresh_stored_backdrops(before, doc, changes, placed, wrap, &mut laid_out)?
            } else {
                refresh_layer_backdrops(before, doc, changes, placed, wrap, &mut laid_out)?
            };
            if !refreshed {
                break;
            }
            // During edits, changed stored art can invalidate other boundaries.
            // Changed inputs follow text or plug-in effects, and changed definitions, against the
            // same baseline on every pass.
            changes.resources |= stored && changes.inputs.is_none();
        }
    }
    Ok(laid_out)
}

fn refresh_layer_backdrops(
    before: &Document,
    doc: &mut Arc<Document>,
    changes: BackdropChanges,
    placed: &HashSet<NodeId>,
    wrap: &mut WrapRefreshBudget,
    laid_out: &mut Option<Arc<Document>>,
) -> Result<bool> {
    let mut sampler = BackdropSampler::new(doc);
    sampler.inputs = changes.inputs.map(|inputs| (inputs, before));
    sampler.before = Some(before);
    let mut old_layers_by_id = None;
    let mut updates = Vec::new();
    for (i, root) in doc.layers.iter().enumerate() {
        if changes.keeps(root, before.layers.get(i)) {
            continue;
        }
        let old = matching_art(&before.layers, i, root.id, &mut old_layers_by_id);
        if let Some(new) = refreshed_backdrop(&mut sampler, root, old, changes, placed, wrap)? {
            updates.push((i, new));
        }
    }
    if updates.is_empty() {
        return Ok(false);
    }
    laid_out.get_or_insert_with(|| doc.clone());
    let doc = Arc::make_mut(doc);
    for (i, new) in updates {
        doc.layers[i] = new;
    }
    Ok(true)
}

fn definition_roots(doc: &Document) -> impl Iterator<Item = &Arc<Node>> {
    doc.symbols.iter().map(|s| &s.art).chain(doc.graph_designs.iter().map(|g| &g.art)).chain(doc.mounted_art.iter().map(|(n, _)| n))
}

fn stored_patterns(doc: &Document) -> impl Iterator<Item = &PatternDef> {
    doc.patterns.iter().chain(doc.pattern_edit.iter().filter_map(|edit| edit.original.as_ref()))
}

/// Whether any object in the art that [`refresh_stored_inline_wrap`] resolves has text wrap options.
pub(crate) fn stored_art_has_wrap(doc: &Document) -> bool {
    let mut found = false;
    let mut look = |n: &Node| found |= n.extras().wrap.is_some();
    for root in definition_roots(doc).chain(stored_patterns(doc).flat_map(|tile| tile.art.iter())) {
        walk_with_masks(root, &mut look);
    }
    for layer in &doc.layers {
        layer.walk(&mut |n| {
            if let Some(mask) = n.extras().mask.as_deref() {
                walk_with_masks(&mask.art, &mut look);
            }
        });
    }
    found
}

/// Inline measurement updates placed text children without resolving the text that wraps
/// around them. Return whether stored art changed and whether resolving its wrap changed any
/// more art, so another inline measurement is needed only after a layout actually changes.
/// An opacity mask that objects share is resolved once, and its work is counted once.
pub(crate) fn refresh_stored_inline_wrap(before: &Document, doc: &mut Document, wrap: &mut WrapRefreshBudget) -> Result<(bool, bool)> {
    let mut masks = WrappedMasks::default();
    let mut stored_changed = false;
    let mut layout_changed = false;
    let roots = doc
        .symbols
        .iter_mut()
        .map(|symbol| &mut symbol.art)
        .chain(doc.graph_designs.iter_mut().map(|graph| &mut graph.art))
        .chain(doc.mounted_art.iter_mut().map(|(art, _)| art));
    for (old, art) in definition_roots(before).zip(roots) {
        if !Arc::ptr_eq(old, art) {
            let resolved = masks.resolved(old, art, wrap)?;
            layout_changed |= !Arc::ptr_eq(art, &resolved);
            *art = resolved;
            stored_changed = true;
        }
    }
    let patterns = doc.patterns.iter_mut().chain(doc.pattern_edit.iter_mut().filter_map(|edit| edit.original.as_mut()));
    for (old, tile) in stored_patterns(before).zip(patterns) {
        if old.art.iter().zip(&tile.art).any(|(a, b)| !Arc::ptr_eq(a, b)) {
            let resolved = masks.resolved_tile(&old.art, &tile.art, wrap)?;
            layout_changed |= tile.art.iter().zip(&resolved).any(|(a, b)| !Arc::ptr_eq(a, b));
            tile.art = resolved;
            stored_changed = true;
        }
    }
    for (old, layer) in before.layers.iter().zip(&mut doc.layers) {
        if let Some(updated) = masks.refresh(old, layer, wrap)? {
            *layer = updated;
            stored_changed = true;
            layout_changed = true;
        }
    }
    Ok((stored_changed, layout_changed))
}

/// The art of the opacity masks whose Text Wrap one pass has resolved, by the art before the change and
/// after it. Both are kept here, so that no other art gets their addresses.
#[derive(Default)]
pub(crate) struct WrappedMasks(HashMap<(*const Node, *const Node), WrappedMask>);

/// The art of a mask before the change, after it, and with its wrap resolved.
struct WrappedMask {
    _old: Arc<Node>,
    _art: Arc<Node>,
    resolved: Arc<Node>,
}

impl WrappedMasks {
    /// `art`, the art of a symbol or graph design or of a mask, which is `old` with the inline graphics in it
    /// sized again, with Text Wrap resolved in it and in its opacity masks where that changed a wrap object
    /// or area type.
    pub(crate) fn resolved(&mut self, old: &Arc<Node>, art: &Arc<Node>, wrap: &mut WrapRefreshBudget) -> Result<Arc<Node>> {
        let masks = self.refresh(old, art, wrap)?.unwrap_or_else(|| art.clone());
        refresh_changed_stored_wrap(old, masks, wrap)
    }

    /// [`Self::resolved`] for the art of a pattern tile, whose objects wrap one another.
    pub(crate) fn resolved_tile(&mut self, old: &[Arc<Node>], art: &[Arc<Node>], wrap: &mut WrapRefreshBudget) -> Result<Vec<Arc<Node>>> {
        let mut now = art.to_vec();
        for (old, art) in old.iter().zip(&mut now) {
            if let Some(updated) = self.refresh(old, art, wrap)? {
                *art = updated;
            }
        }
        if vectorcraft_doc::text::same_wrap_inputs(old, &now) { Ok(now) } else { resolve_tile_wrap(now, wrap) }
    }

    /// [`Self::resolved`] of the art of an opacity mask, resolved once for all the objects that share it.
    fn mask(&mut self, old: &Arc<Node>, art: &Arc<Node>, wrap: &mut WrapRefreshBudget) -> Result<Arc<Node>> {
        let key = (Arc::as_ptr(old), Arc::as_ptr(art));
        if let Some(known) = self.0.get(&key) {
            return Ok(known.resolved.clone());
        }
        let resolved = self.resolved(old, art, wrap)?;
        self.0.insert(key, WrappedMask { _old: old.clone(), _art: art.clone(), resolved: resolved.clone() });
        Ok(resolved)
    }

    /// `art`, which was `old`, with the wrap in its opacity masks resolved; `None` when that changes nothing.
    /// The inline pass only updates and clones art, so the positions and ids of the stack members stay fixed.
    fn refresh(&mut self, old: &Arc<Node>, art: &Arc<Node>, wrap: &mut WrapRefreshBudget) -> Result<Option<Arc<Node>>> {
        if Arc::ptr_eq(old, art) {
            return Ok(None);
        }
        let mut updated = None;
        if let Some(old) = old.extras().mask.as_ref()
            && let Some(mask) = art.extras().mask.as_ref()
            && !Arc::ptr_eq(&old.art, &mask.art)
        {
            let resolved = self.mask(&old.art, &mask.art, wrap)?;
            if !Arc::ptr_eq(&resolved, &mask.art) {
                let mut root = (**art).clone();
                if let Some(mask) = root.extras_mut().mask.as_mut() {
                    mask.art = resolved;
                }
                updated = Some(root);
            }
        }
        if let (Some(old), Some(children)) = (old.children(), art.children()) {
            for (i, (old, child)) in old.iter().zip(children).enumerate() {
                if let Some(child) = self.refresh(old, child, wrap)?
                    && let Some(children) = updated.get_or_insert_with(|| (**art).clone()).children_mut()
                {
                    children[i] = child;
                }
            }
        }
        Ok(updated.map(Arc::new))
    }
}

/// Resolve Text Wrap in stored art `art`, `before` with some of its objects changed. The art stays as
/// it is when none of those is a wrap object or area type.
pub(crate) fn refresh_changed_stored_wrap(before: &Arc<Node>, art: Arc<Node>, wrap: &mut WrapRefreshBudget) -> Result<Arc<Node>> {
    if same_stored_wrap_inputs(before, &art) { Ok(art) } else { refresh_stored_wrap(art, wrap) }
}

/// Does stored art `art` have the very wrap objects and area type that `before` has?
pub(crate) fn same_stored_wrap_inputs(before: &Arc<Node>, art: &Arc<Node>) -> bool {
    vectorcraft_doc::text::same_wrap_inputs(stored_wrap_stack(before), stored_wrap_stack(art))
}

/// The objects of stored art `root` that wrap one another as those of a layer do: the members of a plain
/// group, or the art itself.
pub(crate) fn stored_wrap_stack(root: &Arc<Node>) -> &[Arc<Node>] {
    if matches!(root.kind, NodeKind::Group { clip: false, .. }) { root.children().map_or(&[][..], Vec::as_slice) } else { std::slice::from_ref(root) }
}

fn refresh_stored_backdrops(
    before: &Document,
    doc: &mut Arc<Document>,
    changes: BackdropChanges,
    placed: &HashSet<NodeId>,
    wrap: &mut WrapRefreshBudget,
    laid_out: &mut Option<Arc<Document>>,
) -> Result<bool> {
    // All samples in this pass read the same document. Apply the staged results together.
    let mut sampler = BackdropSampler::new(doc);
    sampler.inputs = changes.inputs.map(|inputs| (inputs, before));
    sampler.before = Some(before);
    let mut roots = Vec::new();
    let previous = definition_roots(before).map(Some).chain(std::iter::repeat(None));
    for (i, (root, old)) in definition_roots(doc).zip(previous).enumerate() {
        if let Some(art) = refreshed_backdrop(&mut sampler, root, old, changes, placed, wrap)? {
            roots.push((i, refresh_stored_wrap(art, wrap)?));
        }
    }
    let mut tiles = Vec::new();
    let previous = stored_patterns(before).map(Some).chain(std::iter::repeat(None));
    for (i, (tile, old)) in stored_patterns(doc).zip(previous).enumerate() {
        let old = old.filter(|old| old.name == tile.name).map_or(&[][..], |old| old.art.as_slice());
        if let Some(art) = refresh_tile_backdrops(&mut sampler, &tile.art, old, changes, placed, wrap)? {
            tiles.push((i, art));
        }
    }
    let brushes = refresh_brush_backdrops(&mut sampler, before, doc, changes, placed, wrap)?;
    if roots.is_empty() && tiles.is_empty() && brushes.is_empty() {
        return Ok(false);
    }
    laid_out.get_or_insert_with(|| doc.clone());
    let doc = Arc::make_mut(doc);
    let definitions = doc
        .symbols
        .iter_mut()
        .map(|s| &mut s.art)
        .chain(doc.graph_designs.iter_mut().map(|g| &mut g.art))
        .chain(doc.mounted_art.iter_mut().map(|(n, _)| n));
    apply_backdrop_updates(definitions, roots);
    let patterns = doc.patterns.iter_mut().chain(doc.pattern_edit.iter_mut().filter_map(|edit| edit.original.as_mut()));
    apply_backdrop_updates(patterns.map(|tile| &mut tile.art), tiles);
    if let Some(library) = doc.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut) {
        apply_backdrop_updates(library.iter_mut(), brushes);
    }
    Ok(true)
}

/// A stored brush's artwork and the fields in its original library entry that carry it.
pub(crate) fn brush_roots(brush: &vectorcraft_brush::Brush) -> Vec<(&'static str, &Node)> {
    use vectorcraft_brush::BrushKind;
    match &brush.kind {
        BrushKind::Scatter(scatter) => vec![("art", &scatter.art)],
        BrushKind::Art(art) => vec![("art", &art.art)],
        BrushKind::Pattern(pattern) => std::iter::once(("side", &pattern.side))
            .chain(
                [("outer_corner", &pattern.outer_corner), ("inner_corner", &pattern.inner_corner), ("start", &pattern.start), ("end", &pattern.end)]
                    .into_iter()
                    .filter_map(|(key, art)| art.as_ref().map(|art| (key, art))),
            )
            .collect(),
        BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => Vec::new(),
    }
}

/// Refresh library artwork that is not already mounted for an edit or a linked file. Write only
/// changed art fields back to their original slots, preserving duplicate names, other brush
/// settings, unknown fields and any entries that cannot be parsed.
fn refresh_brush_backdrops(
    sampler: &mut BackdropSampler<'_>,
    before: &Document,
    doc: &Document,
    changes: BackdropChanges,
    placed: &HashSet<NodeId>,
    wrap: &mut WrapRefreshBudget,
) -> Result<Vec<(usize, Value)>> {
    let Some(library) = doc.unknown.get(vectorcraft_brush::DOC_KEY) else { return Ok(Vec::new()) };
    let Some(entries) = library.as_array() else { return Ok(Vec::new()) };
    let old_library = before.unknown.get(vectorcraft_brush::DOC_KEY);
    if !changes.any() && old_library == Some(library) {
        return Ok(Vec::new());
    }
    let (brushes, slots) = vectorcraft_brush::parse_library_with_slots(library);
    let old = old_library.map(vectorcraft_brush::parse_library).unwrap_or_default();
    let old_by_name: HashMap<_, _> = old.iter().map(|brush| (brush.name.as_str(), brush)).collect();
    let mut updates = Vec::new();
    for (index, (brush, slot)) in brushes.iter().zip(slots).enumerate() {
        if doc.mounted_art.iter().any(|(_, owner)| {
            owner["kind"] == "brush" && (owner["name"].as_str() == Some(brush.name.as_str()) || owner["index"].as_u64() == Some(index as u64))
        }) {
            continue;
        }
        let previous = old_by_name.get(brush.name.as_str()).map(|brush| brush_roots(brush)).unwrap_or_default();
        let mut updated = None;
        for (key, node) in brush_roots(brush) {
            if node.children().is_none() && node.extras().mask.is_none() {
                continue;
            }
            let root = Arc::new(node.clone());
            let old = previous.iter().find(|(old_key, _)| *old_key == key).map(
                |(_, old)| {
                    if *old == node { root.clone() } else { Arc::new(Node::clone(old)) }
                },
            );
            if let Some(art) = refreshed_backdrop(sampler, &root, old.as_ref(), changes, placed, wrap)? {
                let art = refresh_stored_wrap(art, wrap)?;
                updated.get_or_insert_with(|| entries[slot].clone())[key] =
                    serde_json::to_value(art).map_err(|e| crate::EngineError::Other(format!("could not save refreshed Repeater brush art: {e}")))?;
            }
        }
        if let Some(entry) = updated {
            updates.push((slot, entry));
        }
    }
    Ok(updates)
}

fn apply_backdrop_updates<'a, T: 'a>(roots: impl Iterator<Item = &'a mut T>, updates: Vec<(usize, T)>) {
    let mut roots = roots.enumerate();
    for (i, new) in updates {
        if let Some((_, root)) = roots.find(|(pos, _)| *pos == i) {
            *root = new;
        }
    }
}

fn refresh_tile_backdrops(
    sampler: &mut BackdropSampler<'_>,
    tile: &[Arc<Node>],
    before: &[Arc<Node>],
    changes: BackdropChanges,
    placed: &HashSet<NodeId>,
    wrap: &mut WrapRefreshBudget,
) -> Result<Option<Vec<Arc<Node>>>> {
    let mut changed = None;
    let mut by_id = None;
    for (i, root) in tile.iter().enumerate() {
        if changes.keeps(root, before.get(i)) {
            continue;
        }
        let old = matching_art(before, i, root.id, &mut by_id);
        if let Some(art) = refreshed_backdrop(sampler, root, old, changes, placed, wrap)? {
            changed.get_or_insert_with(|| tile.to_vec())[i] = art;
        }
    }
    changed.map(|children| resolve_tile_wrap(children, wrap)).transpose()
}

fn resolve_tile_wrap(children: Vec<Arc<Node>>, wrap: &mut WrapRefreshBudget) -> Result<Vec<Arc<Node>>> {
    // Resolve against the whole tile in paint order, like the temporary pattern editing layer.
    let stack = Arc::new(Node::group(NodeId(0), children));
    let stack = wrap.resolve(&stack, true)?.unwrap_or(stack);
    Ok(Arc::unwrap_or_clone(stack).children_mut().map(std::mem::take).unwrap_or_default())
}

pub(crate) fn refresh_stored_wrap(art: Arc<Node>, wrap: &mut WrapRefreshBudget) -> Result<Arc<Node>> {
    let group = matches!(art.kind, NodeKind::Group { clip: false, .. });
    Ok(wrap.resolve(&art, group)?.unwrap_or(art))
}

/// Reuse the same-position root when possible. A sibling insertion, removal, or reorder
/// can shift untouched placed artwork without changing where its boundary samples.
fn matching_art<'a>(before: &'a [Arc<Node>], index: usize, id: NodeId, by_id: &mut Option<HashMap<NodeId, &'a Arc<Node>>>) -> Option<&'a Arc<Node>> {
    before.get(index).filter(|node| node.id == id).or_else(|| {
        by_id
            .get_or_insert_with(|| {
                #[cfg(test)]
                MATCHING_ID_MAPS.set(MATCHING_ID_MAPS.get() + 1);
                before.iter().map(|node| (node.id, node)).collect()
            })
            .get(&id)
            .copied()
    })
}

/// The region to save for `boundary`, in `doc`, of the Repeater laid out by `grid`, or `None` when the saved one stands.
/// `was`: the Repeater's boundary before the edit. Type is laid out again when it, the fonts or the symbols of its
/// inline graphics change.
fn refreshed_region(
    doc: &Document,
    boundary: &Arc<Node>,
    was: Option<&Arc<Node>>,
    grid: &RepeaterGrid,
    changes: BackdropChanges,
) -> Option<Option<Box<(PathData, FillRule)>>> {
    let changed = was.is_none_or(|was| !Arc::ptr_eq(was, boundary));
    let stale = changed
        || grid.boundary_region.is_none()
        || matches!(changes.inputs, Some(RenderInputs::Fonts))
        || (changes.resources && boundary::holds_inline_art(boundary));
    if !stale {
        return None;
    }
    let kept = boundary::keeps_region(boundary, was.map(Arc::as_ref), grid.boundary_region.is_some());
    let region = kept.then(|| boundary::region(doc, boundary));
    (region != grid.boundary_region).then_some(region)
}

/// Repeater `n` with `region` saved for its boundary ([`RepeaterGrid::boundary_region`]).
fn with_boundary_region(mut n: Node, region: Option<Box<(PathData, FillRule)>>) -> Node {
    if let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(grid), .. }) = &mut n.kind {
        grid.boundary_region = region;
    }
    n
}

/// [`refreshed_backdrop`] of `art`, the art of an opacity mask, with its Text Wrap resolved. The objects of one pass
/// that share a mask go on sharing it, and its work is done and counted once.
fn refreshed_mask(
    sampler: &mut BackdropSampler<'_>,
    art: &Arc<Node>,
    old: Option<&Arc<Node>>,
    changes: BackdropChanges,
    placed: &HashSet<NodeId>,
    wrap: &mut WrapRefreshBudget,
) -> Result<Option<Arc<Node>>> {
    let key = (Arc::as_ptr(art), old.map(Arc::as_ptr));
    if let Some(known) = sampler.masks.get(&key) {
        return Ok(known.refreshed.clone());
    }
    let refreshed = match refreshed_backdrop(sampler, art, old, changes, placed, wrap)? {
        Some(new) => Some(refresh_stored_wrap(new, wrap)?),
        None => None,
    };
    sampler.masks.insert(key, RefreshedMask { _art: art.clone(), _old: old.cloned(), refreshed: refreshed.clone() });
    Ok(refreshed)
}

/// Rebuild only branches that need a new sample, outline or region, including artwork stored in opacity masks. An edit
/// of a boundary is refused when there isn't enough memory for the inks of a CMYK image to sample, so
/// that the copies don't keep the colors of the earlier boundary. A Repeater whose boundary the edit
/// left as it was keeps its sample then, also when the edit put it elsewhere, as grouping it does.
fn refreshed_backdrop(
    sampler: &mut BackdropSampler<'_>,
    root: &Arc<Node>,
    old: Option<&Arc<Node>>,
    changes: BackdropChanges,
    placed: &HashSet<NodeId>,
    wrap: &mut WrapRefreshBudget,
) -> Result<Option<Arc<Node>>> {
    #[cfg(test)]
    BACKDROP_VISITS.set(BACKDROP_VISITS.get() + 1);
    let old = old.filter(|n| n.id == root.id);
    if !changes.any() && old.is_some_and(|n| Arc::ptr_eq(n, root)) {
        return Ok(None);
    }
    let mut result = None;
    if let NodeKind::Repeat(spec) = &root.kind
        && let RepeatKind::Repeater(grid) = &spec.kind
        && !placed.contains(&root.id)
        && let Some(boundary) = spec.boundary()
    {
        // A live boundary replacement needs its current painting, even if a transform moved
        // the cached sample too: preserved strokes and stationary patterns need not follow it.
        // A live copy has new ids, so an unmatched Repeater needs the same resampling.
        // Generated copies only transform their samples; they do not pass through this refresh.
        let boundary_changed = match old.map(|n| &n.kind) {
            Some(NodeKind::Repeat(was)) => was.boundary().is_none_or(|node| !Arc::ptr_eq(node, boundary)),
            _ => true,
        };
        if grid.needs_backdrop()
            && (changes.rendering
                || (changes.resources && backdrop_uses_resources(boundary))
                || boundary_changed
                || grid.backdrop.sample.is_none()
                || sampler.inputs_affect(boundary))
        {
            let edited =
                changes.inputs.is_none() && (boundary_changed || (grid.backdrop.sample.is_none() && old.is_none_or(|node| !Arc::ptr_eq(node, root))));
            let sample = match sampler.sample(boundary) {
                Ok(sample) => sample.map(Arc::new),
                Err(e) if edited && !(old.is_none() && grid.backdrop.sample.is_some() && sampler.had_boundary(root.id, boundary)) => return Err(e),
                Err(e) => {
                    log::warn!("a Repeater keeps the colors it sampled before: {e}");
                    grid.backdrop.sample.clone()
                }
            };
            if sample != grid.backdrop.sample {
                let mut new = (**root).clone();
                if let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(grid), .. }) = &mut new.kind {
                    grid.backdrop.sample = sample;
                }
                result = Some(new);
            }
        }
        // A plug-in change leaves the outlines that no plug-in effect gave as they are, and a font
        // change those of boundaries without type.
        let outline_stale = match changes.inputs {
            Some(RenderInputs::Plugins) => outlined_by_plugin(boundary),
            Some(RenderInputs::Fonts) => grid.boundary_distortion.is_none() || matches!(boundary.kind, NodeKind::Text(_)),
            None => grid.boundary_distortion.is_none(),
        };
        let was = old.and_then(|n| match &n.kind {
            NodeKind::Repeat(was) => was.boundary(),
            _ => None,
        });
        if let Some(region) = refreshed_region(sampler.source, boundary, was, grid, changes) {
            result = Some(with_boundary_region(result.unwrap_or_else(|| (**root).clone()), region));
        }
        if boundary_changed || outline_stale {
            let distortion = boundary_distortion(boundary);
            if distortion != grid.boundary_distortion
                && let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(grid), .. }) =
                    &mut result.get_or_insert_with(|| (**root).clone()).kind
            {
                grid.boundary_distortion = distortion;
            }
        }
    }
    if let Some(mask) = &root.extras().mask
        && let Some(art) = refreshed_mask(sampler, &mask.art, old.and_then(|n| n.extras().mask.as_ref()).map(|m| &m.art), changes, placed, wrap)?
        && let Some(mask) = result.get_or_insert_with(|| (**root).clone()).extras_mut().mask.as_mut()
    {
        mask.art = art;
    }
    if let Some(children) = root.children() {
        let before = old.and_then(|n| n.children()).map_or(&[][..], Vec::as_slice);
        let mut old_children_by_id = None;
        for (i, child) in children.iter().enumerate() {
            if changes.keeps(child, before.get(i)) {
                continue;
            }
            let old = matching_art(before, i, child.id, &mut old_children_by_id);
            if let Some(new) = refreshed_backdrop(sampler, child, old, changes, placed, wrap)?
                && let Some(children) = result.get_or_insert_with(|| (**root).clone()).children_mut()
            {
                children[i] = new;
            }
        }
    }
    Ok(result.map(Arc::new))
}

/// Sets the supplied backdrop numbers. A live call rejects values outside the range.
/// A saved step uses the nearest limit.
fn apply_backdrop_numbers(p: &Value, backdrop: &mut RepeaterBackdrop, cmd: &str) -> Result<()> {
    for (key, value, range) in [
        ("scaleMin", &mut backdrop.scale_min, (0.0, 1000.0)),
        ("scaleMax", &mut backdrop.scale_max, (0.0, 1000.0)),
        ("toneRotation", &mut backdrop.tone_rotation, (-360.0, 360.0)),
    ] {
        *value = number_in(p, key, *value, range, cmd)?;
    }
    Ok(())
}

/// Why a hex grid is refused when the cell that fits the shapes has a side that is 0 or not finite.
const HEX_CELL_SIZE: &str = "the cell that fits the shapes is too large or too small for a hex grid";

/// The bounds of `spec`'s shapes that a layout with the options `grid` fits into its cell, and that a hex grid fits its
/// cell to. Shapes without any, or that take too much work to measure, are an error.
fn hex_source(spec: &RepeatSpec, grid: &RepeaterGrid, doc: &Document, cmd: &str) -> Result<Rect> {
    spec.repeater_source_bounds(grid, doc).ok_or_else(|| bad(cmd, "the shapes have no size to fit a hex grid to, or are too complex to measure"))
}

/// Fits a hex grid to the source artwork inside its current cell and updates the spacing. One that matches the angle of
/// its hexagon reads that angle again, and becomes automatic when the artwork is not one regular hexagon. A grid without
/// a hex grid stays as it is.
fn fit_hex_cell(spec: &RepeatSpec, geometry: &mut RepeaterGrid, doc: &Document, cmd: &str) -> Result<()> {
    if geometry.hex.is_some() {
        geometry.match_hexagon(spec.hexagon_angle());
        let source = hex_source(spec, geometry, doc, cmd)?;
        let scale = geometry.cell_scale(source);
        if !geometry.fit_cell(source, true, true, scale) {
            return Err(bad(cmd, HEX_CELL_SIZE));
        }
        geometry.follow_hex();
    }
    Ok(())
}

/// The hex grid `p` asks for in `hexGrid`: `Some(None)` turns it off, and None when `p` leaves it out.
fn hex_choice(p: &Value, cmd: &str) -> Result<Option<Option<HexLayout>>> {
    match given(p, "hexGrid") {
        None => Ok(None),
        Some(v) if v == "none" => Ok(Some(None)),
        Some(v) => serde_json::from_value(v.clone())
            .map(|layout| Some(Some(layout)))
            .map_err(|_| bad(cmd, "hexGrid must be none, auto, hexByRow, hexByColumn or matchShape")),
    }
}

/// Turn `n` to the hexagon that `spec` repeats when its hex grid matches the shape's angle. `chosen` says that the call
/// `p` picks that layout: shapes that are not one regular hexagon, and an `angle` other than the hexagon's, are then
/// errors. Without it, such shapes or an angle that differs from the one of `old` make the hex grid automatic.
/// Another geometry than Grid keeps its angle, and the match then waits for the Grid geometry.
fn match_hex_angle(p: &Value, old: &RepeaterGrid, n: &mut RepeaterGrid, spec: &RepeatSpec, chosen: bool, cmd: &str) -> Result<()> {
    if n.hex.is_none_or(|hex| hex.layout != HexLayout::MatchShape) {
        return Ok(());
    }
    let mut angle = spec.hexagon_angle();
    if chosen && angle.is_none() {
        return Err(bad(cmd, "hexGrid matchShape needs one shape to repeat, a closed regular hexagon with straight edges"));
    }
    if n.geometry != RepeaterGeometry::Grid {
        return Ok(());
    }
    let turned = if chosen { given(p, "angle").is_some() } else { n.angle != old.angle };
    if turned && angle.is_some_and(|angle| !n.has_hexagon_angle(angle)) {
        if chosen {
            return Err(bad(cmd, "hexGrid matchShape sets angle: leave it out, or set hexGrid to auto"));
        }
        angle = None;
    }
    n.match_hexagon(angle);
    Ok(())
}

/// Set the hex grid of `n`, which holds the other options `p` gives on `old`, a layout of `spec`.
/// Turning it on, or changing its gap, the cell or the frame the art is measured in, fits the cell to
/// the art and works out Space and Shift, after reading the angle of a hexagon it matches
/// ([`match_hex_angle`]). A different Space or Shift, or Fixed Tile Count, turns it off.
fn apply_hex(p: &Value, old: &RepeaterGrid, n: &mut RepeaterGrid, spec: &RepeatSpec, doc: &Document, cmd: &str) -> Result<()> {
    let chosen = hex_choice(p, cmd)?;
    let gap = given(p, "hexGap").map(|_| number_or(p, "hexGap", 0.0, cmd)).transpose()?;
    let (space, shift) = (Vec2::new(n.space_x, n.space_y), Vec2::new(n.shift_x, n.shift_y));
    let layout = match chosen {
        Some(layout) => layout,
        None => old.hex.filter(|_| old.has_spacing(space, shift) && !n.fixed_tile_count).map(|hex| hex.layout),
    };
    let Some(layout) = layout else {
        if gap.is_some() {
            return Err(bad(
                cmd,
                "hexGap needs a hex grid: set hexGrid to auto, hexByRow, hexByColumn or matchShape, and leave out spaces, shifts and fixedTileCount",
            ));
        }
        n.turn_hex_off();
        return Ok(());
    };
    let sets = |key: &str| given(p, key).is_some();
    if sets("fixedTileCount") && n.fixed_tile_count {
        return Err(bad(cmd, "fixedTileCount cannot be on with hexGrid"));
    }
    // The options of a geometry can turn the frame the art is measured in.
    let fits = ["extentW", "extentH", "angle", "geometry"];
    if chosen.is_none() && gap.is_none() && n.source_frame() == old.source_frame() && !fits.into_iter().any(sets) {
        return Ok(());
    }
    let gap = gap.unwrap_or_else(|| old.hex.map_or(0.0, |hex| hex.gap));
    n.hex = Some(HexGrid { layout, gap });
    match_hex_angle(p, old, n, spec, chosen.is_some(), cmd)?;
    // The copies keep the size they have in the old cell, measured as the old layout measures the shapes.
    let scale = old.cell_scale(hex_source(spec, old, doc, cmd)?);
    if !n.fit_cell(hex_source(spec, n, doc, cmd)?, sets("extentW"), sets("extentH"), scale) {
        return Err(bad(cmd, HEX_CELL_SIZE));
    }
    if n.hex_side().is_some_and(|side| gap <= -side) {
        return Err(bad(cmd, "hexGap must be above minus the cell's width by row, or minus its height by column"));
    }
    n.follow_hex();
    let asked = |key: &str, asked: f64, hex: f64| if sets(key) { asked } else { hex };
    let space = Vec2::new(asked("spaceX", space.x, n.space_x), asked("spaceY", space.y, n.space_y));
    let shift = Vec2::new(asked("shiftX", shift.x, n.shift_x), asked("shiftY", shift.y, n.shift_y));
    if chosen.is_some() && !n.has_spacing(space, shift) {
        return Err(bad(cmd, "hexGrid sets spaceX, spaceY, shiftX and shiftY: leave them out, or set hexGrid to none"));
    }
    Ok(())
}

/// Set the options `p` gives on `g`, the grid of `spec`. An option of the wrong type, or values the
/// layout does not take, is an error, and `g` is then left as it was.
fn apply(p: &Value, g: &mut RepeaterGrid, spec: &RepeatSpec, doc: &Document, cmd: &str) -> Result<()> {
    check_numbers(p, &NUMBERS, cmd)?;
    check_switches(p, &SWITCHES, cmd)?;
    let mut n = g.clone();
    apply_layout_options(p, &mut n, cmd)?;
    if p.get("templateId").is_some() {
        n.template = template_id(p, cmd)?.map(|id| template_from_group(doc, id, cmd).map(Box::new)).transpose()?;
    }
    if n.geometry == RepeaterGeometry::Template && n.template.is_none() {
        return Err(bad(cmd, "choose a named template group"));
    }
    let num = |key: &str, v: f64| number_or(p, key, v, cmd);
    n.extent_w = num("extentW", n.extent_w)?;
    n.extent_h = num("extentH", n.extent_h)?;
    n.space_x = num("spaceX", n.space_x)?;
    n.space_y = num("spaceY", n.space_y)?;
    n.shift_x = num("shiftX", n.shift_x)?;
    n.shift_y = num("shiftY", n.shift_y)?;
    n.content = num("content", n.content)?;
    n.angle = num("angle", n.angle)?;
    n.copy_rotation = num("copyRotation", n.copy_rotation)?;
    let flag = |key: &str, v: bool| switch_or(p, key, v, cmd);
    n.fixed_tile_count = flag("fixedTileCount", n.fixed_tile_count)?;
    if given(p, "resizeChangesCount").is_some() {
        n.resize_changes_count = Some(flag("resizeChangesCount", false)?);
    }
    n.vertical_first = flag("verticalFirst", n.vertical_first)?;
    n.flips.rows_horizontal = flag("flipRowsHorizontal", n.flips.rows_horizontal)?;
    n.flips.rows_vertical = flag("flipRowsVertical", n.flips.rows_vertical)?;
    n.flips.columns_horizontal = flag("flipColumnsHorizontal", n.flips.columns_horizontal)?;
    n.flips.columns_vertical = flag("flipColumnsVertical", n.flips.columns_vertical)?;
    n.clipped = flag("clipped", n.clipped)?;
    n.distorted = flag("distorted", n.distorted)?;
    n.backdrop.scaling = backdrop_mode(p, "scaling", n.backdrop.scaling, cmd)?;
    n.backdrop.colorizer = backdrop_mode(p, "colorizer", n.backdrop.colorizer, cmd)?;
    n.backdrop.scale_min = n.backdrop.scale_min.clamp(0.0, 1000.0);
    n.backdrop.scale_max = n.backdrop.scale_max.clamp(0.0, 1000.0);
    n.backdrop.rotate_by_tone = flag("rotateByTone", n.backdrop.rotate_by_tone)?;
    n.backdrop.tone_rotation = n.backdrop.tone_rotation.clamp(-360.0, 360.0);
    apply_backdrop_numbers(p, &mut n.backdrop, cmd)?;
    if n.backdrop.scale_min > n.backdrop.scale_max {
        return Err(bad(cmd, "scaleMin must be at most scaleMax"));
    }
    if !n.needs_backdrop() {
        n.backdrop.sample = None;
    }
    if !(n.extent_w > 0.0 && n.extent_h > 0.0) {
        return Err(bad(cmd, "extentW and extentH must be above 0"));
    }
    apply_hex(p, g, &mut n, spec, doc, cmd)?;
    if n.extent_w + n.space_x <= 0.0 || n.extent_h + n.space_y <= 0.0 {
        return Err(bad(cmd, "spaceX and spaceY must be above minus the cell's width and height"));
    }
    if !(0.0..=1000.0).contains(&n.content) {
        return Err(bad(cmd, "content must be 0..1000"));
    }
    for (key, value) in [("shiftX", n.shift_x), ("shiftY", n.shift_y)] {
        if !(-1000.0..=1000.0).contains(&value) {
            return Err(bad(cmd, format!("{key} must be -1000..1000")));
        }
    }
    if !(-360.0..=360.0).contains(&n.copy_rotation) {
        return Err(bad(cmd, "copyRotation must be -360..360"));
    }
    if !n.valid() {
        return Err(bad(cmd, "the options must be finite numbers"));
    }
    *g = n;
    Ok(())
}

/// The param that gives a Repeater without a Resize Changes Copy Count option the one it gets with its first change.
const FIRST_CHOICE: &str = "resizeChangesCountDefault";

/// The Resize Changes Copy Count option that a Repeater without one gets with its first change: `p`'s
/// [`FIRST_CHOICE`], else the `repeaterResizeChangesCount` preference. None without the param in a command that
/// cannot note the preference ([`Session::notes_preferences`]).
fn first_choice(s: &Session, p: &Value, cmd: &str) -> Result<Option<bool>> {
    let preferred = s.prefs.repeater_resize_changes_count;
    let on = switch_or(p, FIRST_CHOICE, preferred, cmd)?;
    Ok((given(p, FIRST_CHOICE).is_some() || s.notes_preferences()).then_some(on))
}

/// What Make Repeater makes, found before it edits the document ([`make_plan`]).
struct MakePlan {
    /// The outermost objects it wraps.
    roots: Vec<NodeId>,
    /// What their copies fill: one of `roots`, or an area of its own.
    fill: Fill,
    grid: RepeaterGrid,
    /// The starting settings the preference supplied, for the journal; `None` when it supplied none.
    supplied: Option<RepeaterGrid>,
    /// The mode that chose `fill`, for the journal; `None` when no mode did.
    mode: Option<CreateMode>,
}

/// What Make Repeater (`object.repeater.make`) makes from `p`: it wraps `p`'s `ids`, else the selected objects, less
/// the template group `templateId` names. They fill `p`'s `boundary`, else what the Create Mode chooses
/// ([`boundary::create_mode`]). An error gives the reason it cannot make a Repeater.
fn make_plan(s: &Session, p: &Value) -> Result<MakePlan> {
    const C: &str = "object.repeater.make";
    let mode = create_mode(s, p, C)?;
    let mut roots = readable_roots(s, p, C)?;
    if let Some(template) = template_id(p, C)? {
        roots.retain(|id| *id != template);
    }
    if roots.is_empty() {
        return Err(bad(C, "select the shapes to repeat"));
    }
    if roots.len() < 2 && mode != Some(CreateMode::All) {
        return Err(bad(C, "select the shapes to repeat and the boundary they fill (two or more objects)"));
    }
    let start = last::start(s, p, C)?;
    let st = s.doc()?;
    let doc = &st.doc;
    let root_ids: HashSet<_> = roots.iter().copied().collect();
    let ids: HashSet<_> = super::ids_param(p, "ids", C)?.unwrap_or_default().into_iter().collect();
    let boundary_id = id_param(p, "boundary");
    // Check a member when it supplies a compound root or names that root as the boundary.
    let checked = ids.iter().copied().chain(boundary_id).filter(|id| {
        let compound = super::path::compound_or_self(doc, *id);
        compound != *id && root_ids.contains(&compound) && (Some(*id) == boundary_id || !ids.contains(&compound))
    });
    let all_editable = {
        let editable = doc.editable();
        checked.chain(roots.iter().copied()).all(editable)
    };
    if !all_editable {
        return Err(bad(C, "each object must be editable"));
    }
    let boundary = boundary::chosen(s, p, &roots, mode, C)?;
    super::patterncmds::check_repeat_parent(doc, &roots, C)?;
    let shapes: Vec<Arc<Node>> = roots.iter().filter(|id| Some(**id) != boundary).filter_map(|id| doc.node(*id).cloned().map(Arc::new)).collect();
    let source_bounds = vectorcraft_doc::live::nodes_bounds(&shapes).unwrap_or(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    let from_defaults = start.is_none();
    let preferred = start.is_some() && given(p, "data").is_none();
    let mut grid = start.unwrap_or_else(|| RepeaterGrid::for_source(source_bounds));
    if boundary.is_none() && from_defaults {
        // Without a shape to fill, each copy is drawn whole.
        grid.clipped = false;
    }
    let area = |grid: &RepeaterGrid| boundary::area_node(NodeId(0), boundary::repeat_area(grid, source_bounds));
    let mut boundary_node = Arc::new(match boundary {
        Some(id) => doc.node(id).cloned().ok_or_else(|| bad(C, "missing boundary"))?,
        None => area(&grid),
    });
    let source: Vec<Arc<Node>> = shapes.iter().cloned().chain(std::iter::once(boundary_node.clone())).collect();
    // When the settings come from the preference and none of the shapes matches an area of their
    // template, measured at the angle the call gives, the make uses the Grid geometry with the
    // other settings.
    if preferred && given(p, "geometry").is_none() && p.get("templateId").is_none() && grid.geometry == RepeaterGeometry::Template {
        let turned = RepeaterGrid { angle: number_or(p, "angle", grid.angle, C)?, ..grid.clone() };
        if lacks_template_source(&RepeatSpec { kind: RepeatKind::Repeater(Box::new(turned)), source: source.clone() }, doc) {
            grid.geometry = RepeaterGeometry::Grid;
            grid.template = None;
        }
    }
    let supplied = preferred.then(|| grid.clone());
    let mut proposed = RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid.clone())), source };
    // The starting settings can hold a hex grid that was fitted to other shapes.
    if hex_choice(p, C)? != Some(None) {
        fit_hex_cell(&proposed, &mut grid, doc, C)?;
    }
    apply(p, &mut grid, &proposed, doc, C)?;
    if boundary.is_none() {
        // The area has room for the cells that the call's options give.
        boundary_node = Arc::new(area(&grid));
        proposed.source = shapes.iter().cloned().chain(std::iter::once(boundary_node.clone())).collect();
    }
    grid.boundary_distortion = boundary_distortion(&boundary_node);
    grid.boundary_region = saved_region(doc, Some(&boundary_node), &grid);
    if grid.needs_backdrop() {
        grid.backdrop.sample = sample_backdrop(doc, &boundary_node)?.map(Arc::new);
    }
    proposed.kind = RepeatKind::Repeater(Box::new(grid.clone()));
    validate_template_sources(&proposed, doc, C)?;
    if proposed.repeater_frame().is_none() {
        return Err(bad(C, "the boundary must enclose a filled area in a finite grid frame"));
    }
    let copy_limit = vectorcraft_doc::repeater::MAX_REPEATER_CELLS;
    let mut copies = proposed.repeater_fit_count_with_doc(doc);
    let default_spacing = from_defaults && ["extentW", "extentH", "spaceX", "spaceY"].iter().all(|&key| given(p, key).is_none());
    if grid.geometry == RepeaterGeometry::Grid
        && default_spacing
        && grid.hex.is_none()
        && (grid.extent_w < 1.0 || grid.extent_h < 1.0)
        && copies.is_none_or(|count| count >= copy_limit)
    {
        vectorcraft_doc::cancel::check()?;
        let (width, height) = (source_bounds.width().max(1.0), source_bounds.height().max(1.0));
        let coarser = RepeaterGrid { extent_w: width, extent_h: height, space_x: width / 4.0, space_y: height / 4.0, ..grid.clone() };
        proposed.kind = RepeatKind::Repeater(Box::new(coarser.clone()));
        if let Some(count) = proposed.repeater_fit_count_with_doc(doc).filter(|count| *count > 0) {
            grid = coarser;
            copies = Some(count);
        }
    }
    vectorcraft_doc::cancel::check()?;
    if copies.is_none() {
        return Err(bad(C, "the options must produce finite copy transforms within the layout work limit"));
    }
    let fill = match boundary {
        Some(id) => Fill::Object(id),
        None => Fill::Area(Box::new(boundary::repeat_area(&grid, source_bounds))),
    };
    Ok(MakePlan { roots, fill, grid, supplied, mode })
}

/// Whether Make Repeater (`object.repeater.make`) can make a Repeater from the selection when the call gives no options,
/// else the reason it refuses. The settings are the defaults, or the ones [`crate::Prefs::repeater_last_settings`]
/// supplies ([`crate::cmd::repeater_start_key`]). It runs the command's checks (`make_plan`), then wraps the selection
/// and writes back any symbol or opacity mask being edited before checking the nesting limit ([`crate::TOO_DEEP`]).
/// These edits run on a copy of the document. Only the command itself checks that the result stays within the canvas range,
/// and that a Template Repeater around the objects keeps a source once live art has been made again
/// ([`Document::recheck_template_sources`]).
pub fn can_make_repeater(s: &Session) -> std::result::Result<(), String> {
    let plan = make_plan(s, &json!({})).map_err(|err| match err {
        crate::EngineError::BadParams { msg, .. } => msg,
        err => err.to_string(),
    })?;
    let st = s.doc().map_err(|err| err.to_string())?;
    let mut staged = (*st.doc).clone();
    let id = staged.alloc_id();
    wrap_repeater(&mut staged, id, &plan.roots, plan.fill, plan.grid).map_err(|err| err.to_string())?;
    if staged.symbol_edit.is_some() {
        super::symboledit::sync(&st.doc, &mut staged, &mut super::textwrap::WrapRefreshBudget::new()).map_err(|err| err.to_string())?;
    }
    if staged.mask_edit.is_some() {
        super::maskedit::sync(&mut staged);
    }
    if staged.too_deep(Some(&st.doc)) {
        return Err(crate::TOO_DEEP.into());
    }
    Ok(())
}

/// Wraps `roots` in the new Repeater `id` laid out by `grid`, its shapes first and its boundary, the object or the new
/// path that `fill` gives, last, as Make Repeater does ([`Document::wrap`]). It has the text wrap options its shapes
/// share ([`Node::gather_text_wrap`]).
fn wrap_repeater(
    d: &mut Document,
    id: NodeId,
    roots: &[NodeId],
    fill: Fill,
    grid: RepeaterGrid,
) -> std::result::Result<NodeId, vectorcraft_doc::DocError> {
    let (boundary, area) = match fill {
        Fill::Object(boundary) => (boundary, None),
        Fill::Area(path) => {
            let boundary = d.alloc_id();
            (boundary, Some(Arc::new(boundary::area_node(boundary, *path))))
        }
    };
    super::textwrap::wrap_objects(d, roots, |nodes| {
        let (mut source, last): (Vec<Arc<Node>>, Vec<Arc<Node>>) = nodes.into_iter().partition(|n| n.id != boundary);
        source.extend(last.into_iter().chain(area));
        let mut repeater = Node::new(id, NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid)), source }));
        repeater.gather_text_wrap();
        repeater
    })
}

fn make(s: &mut Session, p: &Value) -> Result<Value> {
    let MakePlan { roots, fill, mut grid, supplied, mode } = make_plan(s, p)?;
    if let Some(settings) = supplied {
        s.note_journal("data", stores::geometry_packet(&settings));
    }
    if let Some(mode) = mode.filter(|_| given(p, "createMode").is_none()) {
        s.note_journal("createMode", json!(mode.name()));
    }
    // Neither the call nor the starting settings say how the Repeater resizes: it starts as the preference says.
    if grid.resize_changes_count.is_none() && s.notes_preferences() {
        let on = s.prefs.repeater_resize_changes_count;
        s.note_journal("resizeChangesCount", json!(on));
        grid.resize_changes_count = Some(on);
    }
    let id = s.edit("Make Repeater", |d, sel| {
        let id = d.alloc_id();
        wrap_repeater(d, id, &roots, fill, grid)?;
        sel.set([id]);
        Ok(id)
    })?;
    last::remember(s, last::of(s, &[id]));
    Ok(json!({ "id": id.0 }))
}

/// The Repeaters `p` names in `ids`, else the selected ones. An id that is not a Repeater is an
/// error.
fn repeaters(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    match super::ids_param(p, "ids", cmd)? {
        Some(mut ids) => {
            let mut seen = std::collections::HashSet::new();
            ids.retain(|id| seen.insert(*id));
            if let Some(id) = ids.iter().find(|id| !is_repeater(s, **id)) {
                return Err(bad(cmd, format!("{} is not a Repeater", id.0)));
            }
            Ok(ids)
        }
        None => Ok(selected_repeats(s).into_iter().filter(|r| is_repeater(s, *r)).collect()),
    }
}

/// The Grid layout of Repeater `id`.
fn grid_of(s: &Session, id: NodeId) -> Option<RepeaterGrid> {
    match &s.active()?.doc.node(id)?.kind {
        NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(g), .. }) => Some(g.as_ref().clone()),
        _ => None,
    }
}

/// Save the outline that the effects of the boundary of `spec` give it now, as
/// [`refresh_backdrops`] does after an edit. A transform moves the saved outline with the boundary.
pub(crate) fn rebuild_boundary_outline(spec: &mut RepeatSpec) {
    let outline = spec.boundary().and_then(|boundary| boundary_distortion(boundary));
    if let RepeatKind::Repeater(grid) = &mut spec.kind {
        grid.boundary_distortion = outline;
    }
}

/// Whether the Repeaters `changed` in `staged`, and each Repeater that holds one of them, produce
/// finite copy transforms within the layout work limit.
fn layouts_valid(staged: &Document, changed: &[NodeId]) -> bool {
    let affected: HashSet<_> = changed.iter().flat_map(|id| std::iter::once(*id).chain(staged.ancestry(*id).unwrap_or_default())).collect();
    let mut valid = true;
    staged.walk(|n| {
        if let NodeKind::Repeat(spec) = &n.kind
            && matches!(spec.kind, RepeatKind::Repeater(_))
            && affected.contains(&n.id)
        {
            valid &= spec.repeater_fit_valid_with_doc(staged);
        }
    });
    valid
}

/// `doc` with `spec` in place of Repeater `id`.
fn replacing(doc: &Document, id: NodeId, spec: &RepeatSpec) -> Document {
    let mut staged = doc.clone();
    if let Some(node) = staged.node_mut(id) {
        node.kind = NodeKind::Repeat(spec.clone());
    }
    staged
}

fn options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.repeater.options";
    let reps = repeaters(s, p, C)?;
    if reps.is_empty() {
        return Err(bad(C, "select a Repeater"));
    }
    let doc = &s.doc()?.doc;
    let all_editable = {
        let editable = doc.editable();
        reps.iter().all(|id| editable(*id))
    };
    if !all_editable {
        return Err(bad(C, "each Repeater must be editable"));
    }
    let first = first_choice(s, p, C)?;
    let mut noted = None;
    let mut staged = (**doc).clone();
    let mut changes = vec![];
    for r in &reps {
        let Some(old) = grid_of(s, *r) else { continue };
        let Some(NodeKind::Repeat(spec)) = doc.node(*r).map(|n| &n.kind) else { continue };
        let mut g = old.clone();
        apply(p, &mut g, spec, doc, C)?;
        if g.needs_backdrop()
            && g.backdrop.sample.is_none()
            && let Some(boundary) = spec.boundary()
        {
            g.backdrop.sample = sample_backdrop(doc, boundary)?.map(Arc::new);
        }
        if g.boundary_distortion.is_none() {
            g.boundary_distortion = spec.boundary().and_then(|n| boundary_distortion(n));
        }
        if g.boundary_region.is_none() {
            g.boundary_region = saved_region(doc, spec.boundary(), &g);
        }
        let mut proposed = spec.clone();
        proposed.kind = RepeatKind::Repeater(Box::new(g.clone()));
        validate_template_sources(&proposed, doc, C)?;
        if g != old {
            if g.resize_changes_count.is_none() {
                g.resize_changes_count = first;
                noted = first;
            }
            if let Some(NodeKind::Repeat(spec)) = staged.node_mut(*r).map(|n| &mut n.kind) {
                spec.kind = RepeatKind::Repeater(Box::new(g.clone()));
            }
            changes.push((*r, g));
        }
    }
    if changes.is_empty() {
        return Ok(json!({ "changed": 0 }));
    }
    validate_containing(doc, &staged, &reps, C)?;
    if !layouts_valid(&staged, &reps) {
        return Err(bad(C, "the options must produce finite copy transforms within the layout work limit"));
    }
    let changed = changes.len();
    let edited: Vec<NodeId> = changes.iter().map(|(r, _)| *r).collect();
    if let Some(on) = noted {
        s.note_journal(FIRST_CHOICE, json!(on));
    }
    s.edit("Repeater Options", |d, _| {
        for (r, g) in changes {
            if let Some(NodeKind::Repeat(spec)) = d.node_mut(r).map(|n| &mut n.kind) {
                spec.kind = RepeatKind::Repeater(Box::new(g));
            }
        }
        Ok(())
    })?;
    last::remember(s, last::of(s, &edited));
    Ok(json!({ "changed": changed }))
}

/// The options of `g` as `object.repeater.options` takes them, with `unset` for a `resizeChangesCount` it has not got.
fn grid_json(g: &RepeaterGrid, unset: bool) -> Value {
    let mut options = json!({
        "geometry": g.geometry,
        "pathOptions": g.path_options,
        "radialOptions": g.radial_options,
        "scatterOptions": g.scatter_options,
        "shapeOptions": g.shape_options,
        "recursionOptions": g.recursion_options,
        "templateAreas": g.template.as_deref().map_or(0, |template| template.areas().len()),
        "sourceSelection": g.source_selection,
        "sourceSeed": g.source_seed,
        "extentW": g.extent_w,
        "extentH": g.extent_h,
        "spaceX": g.space_x,
        "spaceY": g.space_y,
        "shiftX": g.shift_x,
        "shiftY": g.shift_y,
        "content": g.content,
        "angle": g.angle,
        "copyRotation": g.copy_rotation,
        "fixedTileCount": g.fixed_tile_count,
        "resizeChangesCount": g.resize_changes_count.unwrap_or(unset),
        "verticalFirst": g.vertical_first,
        "flipRowsHorizontal": g.flips.rows_horizontal,
        "flipRowsVertical": g.flips.rows_vertical,
        "flipColumnsHorizontal": g.flips.columns_horizontal,
        "flipColumnsVertical": g.flips.columns_vertical,
        "clipped": g.clipped,
        "distorted": g.distorted,
        "scaling": g.backdrop.scaling,
        "scaleMin": g.backdrop.scale_min,
        "scaleMax": g.backdrop.scale_max,
        "rotateByTone": g.backdrop.rotate_by_tone,
        "toneRotation": g.backdrop.tone_rotation,
        "colorizer": g.backdrop.colorizer,
        "hexGrid": "none",
    });
    if let Some(hex) = g.hex {
        options["hexGrid"] = json!(hex.layout);
        options["hexGap"] = json!(hex.gap);
    }
    options
}

fn info(s: &mut Session, params: &Value) -> Result<Value> {
    let selected = repeaters(s, params, "object.repeater.info")?;
    let st = s.doc()?;
    let mut out = vec![];
    for r in selected {
        let Some(n) = st.doc.node(r) else { continue };
        let NodeKind::Repeat(spec) = &n.kind else { continue };
        let RepeatKind::Repeater(g) = &spec.kind else { continue };
        let mut v = grid_json(g, s.prefs.repeater_resize_changes_count);
        v["id"] = json!(r.0);
        v["boundary"] = json!(spec.boundary().map(|b| b.id.0));
        v["shapes"] = json!(spec.repeated().len());
        v["copies"] = json!(spec.instances(Some(&st.doc)));
        out.push(v);
    }
    Ok(json!({ "repeaters": out }))
}

fn tool(s: &mut Session, _: &Value) -> Result<Value> {
    if s.tool_id() == vectorcraft_tools::repeater::ID {
        return Ok(json!({}));
    }
    let prev = s.lender.as_ref().map_or_else(|| s.tool_id(), |t| t.id()).to_owned();
    let view = s.last_view;
    if prev == vectorcraft_tools::repeater::ID {
        s.select_tool(vectorcraft_tools::repeater::ID, view)?;
        return Ok(json!({}));
    }
    s.select_tool(vectorcraft_tools::repeater::ID, view)?;
    s.set_tool_option("prev", &json!(prev));
    Ok(json!({}))
}

#[cfg(test)]
mod review_tests {
    use super::*;
    #[test]
    fn review_nine_slice_changes_invalidate_backdrops() {
        let old = Document::new(100.0, 100.0);
        let mut new = old.clone();
        assert!(!backdrop_resources_changed(&old, &new));
        new.unknown.insert("unrelated".into(), json!(1));
        assert!(!backdrop_resources_changed(&old, &new));
        new.unknown.insert(vectorcraft_doc::SYMBOL_NINE_SLICE.into(), json!({"S":[1,2,3,4]}));
        assert!(backdrop_resources_changed(&old, &new));
        new.unknown.remove(vectorcraft_doc::SYMBOL_NINE_SLICE);
        new.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), json!({"S":[40,20]}));
        assert!(backdrop_resources_changed(&old, &new));
    }
}
