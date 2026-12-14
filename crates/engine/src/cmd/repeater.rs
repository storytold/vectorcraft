//! Object › Repeat › Repeater and the Repeater panel: copies of one or more shapes on a grid that
//! fills a boundary shape, clipped to it.
//!
//! A Repeater is a Repeat (`NodeKind::Repeat`) of kind `RepeatKind::Repeater`: its source holds the
//! shapes, then the boundary (a path or compound path) last. `vectorcraft_doc::repeater` lays the
//! copies out. `object.repeater.make` builds one from the selection, `object.repeater.options`
//! changes its Grid layout as one undo step, and `object.repeater.info` reads the options for the
//! panel. Release and Expand are the Repeat commands (`object.repeat.release`,
//! `object.repeat.expand`): Release gives the shapes and the boundary back, Expand turns the
//! Repeater into a clip group when clipped, otherwise a group of whole copies.

use std::sync::Arc;

use craft_geom::{Affine, PathData};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use vectorcraft_doc::repeater::{
    BACKDROP_SIDE, BackdropMode, BackdropSample, BoundaryDistortion, RepeaterGeometry, RepeaterGrid, RepeaterPath, RepeaterRadial, RepeaterScatter,
};
use vectorcraft_doc::repeater_recursion::RepeaterRecursion;
use vectorcraft_doc::repeater_shapes::RepeaterShapes;
use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea, template_name};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, RepeatKind, RepeatSpec, Shared};
use vectorcraft_render::effects::{addons::halftone::MAX_SAMPLE_PIXELS, is_geometry, reshaped_clip_outline};

use super::patterncmds::{is_repeater, roots, selected_repeats};
use super::{CommandSpec, Result, Session, bad, check_numbers, check_switches, cmd, has_doc, has_selection, id_param, number_or, switch_or};

mod sources;
mod stores;

/// The number options, in the order the panel shows them.
const NUMBERS: [&str; 11] =
    ["extentW", "extentH", "spaceX", "spaceY", "shiftX", "shiftY", "content", "angle", "scaleMin", "scaleMax", "toneRotation"];

/// The true-or-false options.
const SWITCHES: [&str; 9] = [
    "fixedTileCount",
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
            "{ids?: the shapes and the boundary (default: the selection; two or more objects), boundary?: id (the path or compound path the copies fill; default: the one among them with the largest bounds), geometry?: grid|alongPath|offsetPath|zigZag|waves|concentric|spiral|offsetSpiral|polygonalSpiral|swirlingLines|sunflower|random|dispersed|halton|hammersley|scattered|shapes|template|recursion (grid), pathOptions?: {mode?: distance|nodes|nodesAndSegments, shape?: default|line|ellipse|rectangle, shift?, spacing?, gap?, amplitude?: pt, scaling?: %, frequency?: cycles, rotateByPath?, scaledPath?, proportionalScaling?, fixedSegmentGap?: bool, fixedCount?, fixedStripes?, fixedSegments?: integer (0 means automatic)}, radialOptions?: object (radii, gap, ring or spiral settings), scatterOptions?: {count?, seed?, baseX?, baseY?: integers, minimumSeparation?: pt}, randomize?: bool, shapeOptions?: {guide?: circle|rectangle|boundary, radius?, ringSpacing?: pt, rings?: integer}, recursionOptions?: {minSize?, maxSize?: pt, tolerance?: 0..1, sampleColors?: bool}, templateId?: id of a group whose named areas match source objects, sourceSelection?: together|cycle|random|backdrop (together), sourceSeed?: nonnegative 32-bit integer, extentW?, extentH?: pt (the cell; default: the shapes' size, at least 1 pt wide and high), spaceX?, spaceY?: pt (the grid gap; default: a quarter of the cell), shiftX?, shiftY?: % (alternate row and column shift; -1000..1000, default 0), content?: % of the cell a copy fills (0..1000; 100), angle?: deg clockwise (0), fixedTileCount?, verticalFirst?, flipRowsHorizontal?, flipRowsVertical?, flipColumnsHorizontal?, flipColumnsVertical?: bool, clipped?: bool (true), distorted?: bool (false, apply the boundary's shape effects to the repeated content), scaling?, colorizer?: none|backdropContent (default none), scaleMin?, scaleMax?: % (clamped to 0..1000; 20, 100), rotateByTone?: bool (false), toneRotation?: deg (clamped to -360..360; 45)} make a Repeater that arranges copies of source artwork → {id}",
            has_selection,
            make
        ),
        cmd!(
            "object.repeater.options",
            "Repeater Options",
            [],
            None,
            "{ids?: Repeaters (default: the selected ones), geometry?, pathOptions?, radialOptions?, scatterOptions?, randomize?: bool, shapeOptions?, recursionOptions?, templateId? (null clears the template), sourceSelection?, sourceSeed?, extentW?, extentH?, spaceX?, spaceY?, shiftX?, shiftY?, content?, angle?: deg clockwise, fixedTileCount?, verticalFirst?, flipRowsHorizontal?, flipRowsVertical?, flipColumnsHorizontal?, flipColumnsVertical?, clipped?, distorted?, scaling?, colorizer?, scaleMin?, scaleMax?, rotateByTone?, toneRotation? (as object.repeater.make)} set the Repeater options as one undo step; layout option objects accept partial updates; no undo step when nothing changes → {changed: count}",
            has_doc,
            options
        ),
        cmd!(
            query "object.repeater.info",
            "Repeater Info",
            [],
            None,
            "{ids?: Repeaters (default: the selected ones)} → {repeaters: [{id, boundary: id, shapes: count, copies: count, geometry, pathOptions, radialOptions, scatterOptions, shapeOptions, recursionOptions, templateAreas, sourceSelection, sourceSeed, extentW, extentH, spaceX, spaceY, shiftX, shiftY, content, angle, fixedTileCount, verticalFirst, flipRowsHorizontal, flipRowsVertical, flipColumnsHorizontal, flipColumnsVertical, clipped, distorted, scaling, colorizer, scaleMin, scaleMax, rotateByTone, toneRotation}]}",
            has_doc,
            info
        ),
        cmd!(
            "object.repeater.tool",
            "Repeater Tool",
            [],
            None,
            "{} choose the Repeater tool: with the shapes to repeat selected, a click on a path or compound path makes it the boundary of a new Repeater (Esc or Enter goes back to the tool before)",
            has_doc,
            tool
        ),
    ];
    specs.extend(sources::specs());
    specs.extend(stores::specs());
    specs
}

/// Whether `n` can be a Repeater's boundary: a path that is not a guide, or a compound path.
fn boundary_kind(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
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
        .filter(|node| node.visible && !matches!(node.kind, NodeKind::Path { clipping: true, .. }))
        .filter_map(|node| {
            let (name, bounds) = (template_name(node)?, node.geometric_bounds_with(&symbols)?);
            (bounds.width() > 0.0 && bounds.height() > 0.0).then(|| TemplateArea { name: name.to_owned(), bounds })
        })
        .collect();
    RepeaterTemplate::new(areas).ok_or_else(|| bad(cmd, "the template group needs named areas with positive width and height"))
}

fn validate_template_sources(spec: &RepeatSpec, grid: &RepeaterGrid, doc: &Document, cmd: &str) -> Result<()> {
    if grid.geometry == RepeaterGeometry::Template
        && let Some(template) = &grid.template
    {
        let names: std::collections::HashSet<_> = template.areas().iter().map(|area| area.name.as_str()).collect();
        let symbols = doc.symbol_boxes();
        let fits = spec.repeated().iter().any(|node| {
            template_name(node).is_some_and(|name| names.contains(name))
                && node.geometric_bounds_with(&symbols).is_some_and(|bounds| bounds.width() > 0.0 && bounds.height() > 0.0)
        });
        if !fits {
            return Err(bad(cmd, "name at least one source object with positive width and height to match a template area"));
        }
    }
    Ok(())
}

fn sample_backdrop(doc: &Document, boundary: &Node) -> Option<BackdropSample> {
    let region = boundary.geometric_bounds()?;
    let side = region.width().max(region.height());
    if !(side.is_finite() && region.area().is_finite() && region.area() > 0.0) {
        return None;
    }
    let scale = (BACKDROP_SIDE as f64 / side).min((MAX_SAMPLE_PIXELS / region.area()).sqrt()).min(16.0);
    let sampled = vectorcraft_render::addons::halftone::sample(doc, vec![boundary.clone()], region, scale, true, false)?;
    let rgb = sampled.into_rgb()?;
    let placement = Affine::translate(region.origin().to_vec2()) * Affine::scale(1.0 / scale);
    BackdropSample::new(rgb.width, rgb.height, placement, rgb.pixels)
}

fn boundary_distortion(boundary: &Node) -> Option<Box<BoundaryDistortion>> {
    let outline = reshaped_clip_outline(boundary)?.map(|(path, rule)| (PathData::from_bezpath(&path), rule));
    let effects = boundary.appearance.effects.iter().filter(|effect| effect.visible && is_geometry(&effect.id)).cloned().collect();
    Some(Box::new(BoundaryDistortion { outline, effects }))
}

/// Whether the boundary may paint differently through a definition it references, even when the
/// boundary node itself is unchanged. Compare shared art roots by identity.
fn backdrop_resources_changed(old: &Document, doc: &Document) -> bool {
    old.color_mode != doc.color_mode
        || old.color_profiles != doc.color_profiles
        || old.raster_effects_ppi != doc.raster_effects_ppi
        || !Shared::ptr_eq(&old.swatches, &doc.swatches)
        || old.patterns.len() != doc.patterns.len()
        || old.patterns.iter().zip(&doc.patterns).any(|(a, b)| {
            a.name != b.name
                || a.tile != b.tile
                || a.tile_type != b.tile_type
                || a.overlap != b.overlap
                || a.art.len() != b.art.len()
                || a.art.iter().zip(&b.art).any(|(a, b)| !Arc::ptr_eq(a, b))
        })
        || old.symbols.len() != doc.symbols.len()
        || old.symbols.iter().zip(&doc.symbols).any(|(a, b)| a.name != b.name || !Arc::ptr_eq(&a.art, &b.art))
        || old.images != doc.images
        || old.unknown.get(vectorcraft_brush::DOC_KEY) != doc.unknown.get(vectorcraft_brush::DOC_KEY)
}

/// Refresh after an edit to a live Repeater boundary or an artwork definition it may use, in the
/// same undo step as that edit.
pub(crate) fn refresh_backdrops(before: &Document, doc: &mut Document) {
    let mut resources = backdrop_resources_changed(before, doc);
    // Stored art must settle before layers sample it. A pass can change a definition used by
    // another definition (or a nested boundary), so propagate until samples stop changing.
    // Use the drawing nesting limit to bound work even for cyclic definitions.
    for stored in [true, false] {
        for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
            if !refresh_backdrop_roots(before, doc, resources, stored) {
                break;
            }
            resources = true;
        }
    }
}

fn refresh_backdrop_roots(before: &Document, doc: &mut Document, resources: bool, stored: bool) -> bool {
    let roots: Vec<_> = before.art_roots().collect();
    let layers = doc.layers.len();
    let mut patched = doc
        .art_roots()
        .enumerate()
        .filter(|(i, _)| (*i >= layers) == stored)
        .filter_map(|(i, root)| refreshed_backdrop(doc, root, roots.get(i).copied(), resources).map(|new| (i, new)))
        .collect::<Vec<_>>()
        .into_iter()
        .peekable();
    if patched.peek().is_none() {
        return false;
    }
    for (i, root) in doc.art_roots_mut().enumerate() {
        if patched.peek().is_some_and(|(pos, _)| *pos == i)
            && let Some((_, new)) = patched.next()
        {
            *root = new;
        }
    }
    true
}

/// Rebuild only branches that need a new sample, including artwork stored in opacity masks.
fn refreshed_backdrop(doc: &Document, root: &Arc<Node>, old: Option<&Arc<Node>>, resources: bool) -> Option<Arc<Node>> {
    let old = old.filter(|n| n.id == root.id);
    if !resources && old.is_some_and(|n| Arc::ptr_eq(n, root)) {
        return None;
    }
    let mut result = None;
    if let NodeKind::Repeat(spec) = &root.kind
        && let RepeatKind::Repeater(grid) = &spec.kind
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
        if grid.needs_backdrop() && (resources || boundary_changed || grid.backdrop.sample.is_none()) {
            let sample = sample_backdrop(doc, boundary).map(Arc::new);
            if sample != grid.backdrop.sample {
                let mut new = (**root).clone();
                if let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(grid), .. }) = &mut new.kind {
                    grid.backdrop.sample = sample;
                }
                result = Some(new);
            }
        }
        if boundary_changed || grid.boundary_distortion.is_none() {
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
        && let Some(art) = refreshed_backdrop(doc, &mask.art, old.and_then(|n| n.extras().mask.as_ref()).map(|m| &m.art), resources)
        && let Some(mask) = result.get_or_insert_with(|| (**root).clone()).extras_mut().mask.as_mut()
    {
        mask.art = art;
    }
    if let Some(children) = root.children() {
        let before = old.and_then(|n| n.children()).map_or(&[][..], Vec::as_slice);
        for (i, child) in children.iter().enumerate() {
            if let Some(new) = refreshed_backdrop(doc, child, before.get(i), resources)
                && let Some(children) = result.get_or_insert_with(|| (**root).clone()).children_mut()
            {
                children[i] = new;
            }
        }
    }
    result.map(Arc::new)
}

/// Set the options `p` gives on `g`. An option of the wrong type, or values the layout does not
/// take, is an error, and `g` is then left as it was.
fn apply(p: &Value, g: &mut RepeaterGrid, doc: &Document, cmd: &str) -> Result<()> {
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
    let flag = |key: &str, v: bool| switch_or(p, key, v, cmd);
    n.fixed_tile_count = flag("fixedTileCount", n.fixed_tile_count)?;
    n.vertical_first = flag("verticalFirst", n.vertical_first)?;
    n.flips.rows_horizontal = flag("flipRowsHorizontal", n.flips.rows_horizontal)?;
    n.flips.rows_vertical = flag("flipRowsVertical", n.flips.rows_vertical)?;
    n.flips.columns_horizontal = flag("flipColumnsHorizontal", n.flips.columns_horizontal)?;
    n.flips.columns_vertical = flag("flipColumnsVertical", n.flips.columns_vertical)?;
    n.clipped = flag("clipped", n.clipped)?;
    n.distorted = flag("distorted", n.distorted)?;
    n.backdrop.scaling = backdrop_mode(p, "scaling", n.backdrop.scaling, cmd)?;
    n.backdrop.colorizer = backdrop_mode(p, "colorizer", n.backdrop.colorizer, cmd)?;
    n.backdrop.scale_min = num("scaleMin", n.backdrop.scale_min)?.clamp(0.0, 1000.0);
    n.backdrop.scale_max = num("scaleMax", n.backdrop.scale_max)?.clamp(0.0, 1000.0);
    n.backdrop.rotate_by_tone = flag("rotateByTone", n.backdrop.rotate_by_tone)?;
    n.backdrop.tone_rotation = num("toneRotation", n.backdrop.tone_rotation)?.clamp(-360.0, 360.0);
    if n.backdrop.scale_min > n.backdrop.scale_max {
        return Err(bad(cmd, "scaleMin must be at most scaleMax"));
    }
    if !n.needs_backdrop() {
        n.backdrop.sample = None;
    }
    if !(n.extent_w > 0.0 && n.extent_h > 0.0) {
        return Err(bad(cmd, "extentW and extentH must be above 0"));
    }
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
    if !n.valid() {
        return Err(bad(cmd, "the options must be finite numbers"));
    }
    *g = n;
    Ok(())
}

fn make(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.repeater.make";
    let mut roots = roots(s, p, C)?;
    if let Some(template) = template_id(p, C)? {
        roots.retain(|id| *id != template);
    }
    if roots.len() < 2 {
        return Err(bad(C, "select the shapes to repeat and the boundary they fill (two or more objects)"));
    }
    let st = s.doc()?;
    let doc = &st.doc;
    let boundary = match p.get("boundary") {
        None => {
            let area = |id: &NodeId| doc.node(*id).and_then(|n| n.geometric_bounds()).map_or(0.0, |b| b.area());
            // The largest; of equal ones, the bottom-most.
            roots.iter().copied().rev().max_by(|a, b| area(a).total_cmp(&area(b))).ok_or_else(|| bad(C, "nothing selected"))?
        }
        Some(v) => {
            let id = id_param(p, "boundary").ok_or_else(|| bad(C, format!("`boundary` must be an object id, not {v}")))?;
            if !roots.contains(&id) {
                return Err(bad(C, format!("the boundary {} is not one of the objects", id.0)));
            }
            id
        }
    };
    if !doc.node(boundary).is_some_and(boundary_kind) {
        return Err(bad(C, "the boundary must be a path or compound path"));
    }
    if !doc.node(boundary).and_then(|n| n.geometric_bounds()).is_some_and(|b| b.width() > 0.0 && b.height() > 0.0) {
        return Err(bad(C, "the boundary must have positive width and height"));
    }
    let shapes: Vec<Arc<Node>> = roots.iter().filter(|id| **id != boundary).filter_map(|id| doc.node(*id).cloned().map(Arc::new)).collect();
    let mut grid = RepeaterGrid::for_source(vectorcraft_doc::live::nodes_bounds(&shapes).unwrap_or(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)));
    apply(p, &mut grid, doc, C)?;
    let boundary_node = doc.node(boundary).ok_or_else(|| bad(C, "missing boundary"))?;
    grid.boundary_distortion = boundary_distortion(boundary_node);
    if grid.needs_backdrop() {
        grid.backdrop.sample = sample_backdrop(doc, boundary_node).map(Arc::new);
    }
    let proposed = RepeatSpec {
        kind: RepeatKind::Repeater(Box::new(grid.clone())),
        source: shapes.iter().cloned().chain(std::iter::once(Arc::new(boundary_node.clone()))).collect(),
    };
    validate_template_sources(&proposed, &grid, doc, C)?;
    if proposed.repeater_frame().is_none() {
        return Err(bad(C, "the boundary must enclose a filled area in a finite grid frame"));
    }
    if !proposed.repeater_fit_valid_with_doc(doc) {
        return Err(bad(C, "the options must produce finite copy transforms within the layout work limit"));
    }
    let id = s.edit("Make Repeater", |d, sel| {
        let id = d.alloc_id();
        d.wrap(&roots, |nodes| {
            let (mut source, last): (Vec<Arc<Node>>, Vec<Arc<Node>>) = nodes.into_iter().partition(|n| n.id != boundary);
            source.extend(last);
            Node::new(id, NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid)), source }))
        })?;
        sel.set([id]);
        Ok(id)
    })?;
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

fn options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.repeater.options";
    let reps = repeaters(s, p, C)?;
    if reps.is_empty() {
        return Err(bad(C, "select a Repeater"));
    }
    let doc = &s.doc()?.doc;
    let mut changes = vec![];
    for r in &reps {
        let Some(old) = grid_of(s, *r) else { continue };
        let mut g = old.clone();
        apply(p, &mut g, doc, C)?;
        if let Some(NodeKind::Repeat(spec)) = doc.node(*r).map(|n| &n.kind) {
            if g.needs_backdrop() && g.backdrop.sample.is_none() {
                g.backdrop.sample = spec.boundary().and_then(|n| sample_backdrop(doc, n)).map(Arc::new);
            }
            if g.boundary_distortion.is_none() {
                g.boundary_distortion = spec.boundary().and_then(|n| boundary_distortion(n));
            }
            let mut proposed = spec.clone();
            proposed.kind = RepeatKind::Repeater(Box::new(g.clone()));
            validate_template_sources(&proposed, &g, doc, C)?;
            if !proposed.repeater_fit_valid_with_doc(doc) {
                return Err(bad(C, "the options must produce finite copy transforms within the layout work limit"));
            }
        }
        if g != old {
            changes.push((*r, g));
        }
    }
    if changes.is_empty() {
        return Ok(json!({ "changed": 0 }));
    }
    let changed = changes.len();
    s.edit("Repeater Options", |d, _| {
        for (r, g) in changes {
            if let Some(NodeKind::Repeat(spec)) = d.node_mut(r).map(|n| &mut n.kind) {
                spec.kind = RepeatKind::Repeater(Box::new(g));
            }
        }
        Ok(())
    })?;
    Ok(json!({ "changed": changed }))
}

/// The options of `g` as `object.repeater.options` takes them.
pub(crate) fn grid_json(g: &RepeaterGrid) -> Value {
    json!({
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
        "fixedTileCount": g.fixed_tile_count,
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
    })
}

fn info(s: &mut Session, params: &Value) -> Result<Value> {
    let selected = repeaters(s, params, "object.repeater.info")?;
    let st = s.doc()?;
    let mut out = vec![];
    for r in selected {
        let Some(n) = st.doc.node(r) else { continue };
        let NodeKind::Repeat(spec) = &n.kind else { continue };
        let RepeatKind::Repeater(g) = &spec.kind else { continue };
        let mut v = grid_json(g);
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
    let prev = s.tool_id().to_owned();
    let view = s.last_view;
    s.select_tool(vectorcraft_tools::repeater::ID, view)?;
    s.set_tool_option("prev", &json!(prev));
    Ok(json!({}))
}
