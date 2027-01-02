//! Strokes as outlines, and the shapes of paths and type.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{FillRule, PathData};
use vectorcraft_color::{BlendMode, Gradient};
use vectorcraft_doc::appearance::{AppearanceItem, StrokeLayer};
use vectorcraft_doc::pattern::{MAX_TILE_WORK, art_size};
use vectorcraft_doc::placed_document::{BrushOwners, PlacedBrushIdentity};
use vectorcraft_doc::{Appearance, Document, Effect, Knockout, Node, NodeId, NodeKind, ObjectAttributes, ShapeMode};
pub use vectorcraft_engine_art::outlines::{node_path, text_outline};
use vectorcraft_engine_art::plain_shape;
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects::{BrushArtBaker, drawn_brush_pieces, is_id_seeded as seeded};

use crate::analysis::outlined_text_as_drawn;
use crate::expand::{
    ItemImage, drawn_pieces, fill_shape, image_at, item_images, placed_image_items, placing_images, reshaped, unexpanded_copy, with_own_ids,
};
use crate::gradient_inks::{
    InkLayers, InkNotes, InkParts, ink_layers, is_in_one_set, note_inks, note_mesh_inks, note_unlinked, noting_inks, settle_links, shown_colors,
    stacked,
};
use crate::wraps::{note_dropped, take_joinable_wrap};

/// Paint identity carried through a Pathfinder operation.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub appearance: Appearance,
    pub opacity: f32,
    pub blend: BlendMode,
}

impl Style {
    pub fn of(n: &Node) -> Self {
        Style { appearance: (*n.appearance).clone(), opacity: n.opacity, blend: n.blend }
    }
    pub fn apply(&self, n: &mut Node) {
        n.appearance = self.appearance.clone().into();
        n.opacity = self.opacity;
        n.blend = self.blend;
    }
    /// The style of a shape drawn inside `n`: its opacity multiplied by `n`'s, and `n`'s blend
    /// mode when it is not Normal.
    pub fn within(self, n: &Node) -> Self {
        let blend = if n.blend == BlendMode::Normal { self.blend } else { n.blend };
        Style { opacity: self.opacity * n.opacity, blend, ..self }
    }
}

/// Leaf shapes (paths, compound paths, text) of a subtree in paint order; guides and clipping
/// paths are skipped.
pub fn leaves(n: &Node, out: &mut Vec<Node>) {
    each_leaf(n, &mut |l| out.push(l.clone()));
}

/// Calls `f` with each leaf shape of [`leaves`], in its order.
pub fn each_leaf(n: &Node, f: &mut impl FnMut(&Node)) {
    any_leaf(n, &mut |leaf| {
        f(leaf);
        false
    });
}

/// Visits the same leaves as [`each_leaf`], stopping when a visitor finds a match.
fn any_leaf(n: &Node, visit: &mut impl FnMut(&Node) -> bool) -> bool {
    match &n.kind {
        NodeKind::Path { guide: true, .. } | NodeKind::Path { clipping: true, .. } => false,
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) => visit(n),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().any(|c| any_leaf(c, visit)),
        _ => false,
    }
}

/// A node for `path` ([`plain_shape`]) with the style of `style_src`, or the default one.
pub fn shape_node(d: &mut Document, path: PathData, style_src: Option<&Node>) -> Node {
    let mut n = plain_shape(d, path);
    if let Some(src) = style_src {
        Style::of(src).apply(&mut n);
    }
    n
}

/// Whether `ids` are separate objects, as [`Document::remove_many`] and [`Document::insert_beside`]
/// take them: each one is in the tree and listed once, and none lies inside another listed one.
pub fn separate(d: &Document, ids: &[NodeId]) -> bool {
    let paths = d.index_paths(ids.iter().copied());
    let mut found: Vec<_> = ids.iter().filter_map(|id| paths.get(id)).collect();
    found.sort_unstable();
    found.len() == ids.len() && found.windows(2).all(|w| !w[1].starts_with(w[0]))
}

// ---------- Outline Stroke ----------

/// Can Outline Stroke turn `st` into filled art?
pub fn outlinable(st: &StrokeLayer) -> bool {
    st.visible && !st.paint.is_none() && st.width > 0.0
}

/// `n` with `opacity` and `blend` applied: set on it when it has none of its own, else on a
/// group around it.
pub fn with_transparency(d: &mut Document, mut n: Node, opacity: f32, blend: BlendMode) -> Node {
    if opacity >= 1.0 && blend == BlendMode::Normal {
        return n;
    }
    if n.opacity < 1.0 || n.blend != BlendMode::Normal {
        n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
    }
    n.opacity = opacity;
    n.blend = blend;
    n
}

/// `effects`, those of one fill or stroke, in the lists that are drawn one around another, the innermost
/// first. A list with an effect that changes pixels ends before the next shadow or glow. The flag says
/// whether the list has such an effect: what it draws is an image, which has the blend mode of the fill or
/// stroke.
fn effect_lists(effects: Vec<Effect>) -> Vec<(Vec<Effect>, bool)> {
    use vectorcraft_render::effects::{changes_pixels, raster_effects};
    let mut lists: Vec<(Vec<Effect>, bool)> = vec![];
    for effect in effects {
        let raster = raster_effects(std::slice::from_ref(&effect));
        let pixels = raster.iter().any(changes_pixels);
        match lists.last_mut() {
            Some((list, image)) if pixels || raster.is_empty() || !*image => {
                list.push(effect);
                *image |= pixels;
            }
            _ => lists.push((vec![effect], pixels)),
        }
    }
    lists
}

/// `n` with `effects` around all that it draws: set on it when it has no transparency, isolation, opacity
/// mask or effects of its own, else on a group around it.
fn with_effects(d: &mut Document, mut n: Node, effects: Vec<Effect>) -> Node {
    if effects.is_empty() {
        return n;
    }
    let composited = n.opacity < 1.0 || n.blend != BlendMode::Normal || n.isolate || n.extras().mask.is_some() || !n.appearance.effects.is_empty();
    if composited {
        n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
    }
    n.appearance.effects = effects;
    n
}

/// The art `art` of one fill or stroke with its `opacity`, `blend` mode and raster `effects`, as the canvas
/// draws them: the effects are around the art that has the opacity and the blend mode, and an image that they
/// make of it has the blend mode too ([`effect_lists`]). `isolates` says whether the art with its opacity
/// and blend mode isolates its blending.
pub fn with_item_look(
    d: &mut Document,
    art: Node,
    opacity: f32,
    blend: BlendMode,
    effects: Vec<Effect>,
    isolates: impl FnOnce(&Document, &Node) -> bool,
) -> Node {
    let mut art = with_transparency(d, art, opacity, blend);
    art.isolate |= isolates(d, &art);
    if blend == BlendMode::Normal {
        return with_effects(d, art, effects);
    }
    for (list, image) in effect_lists(effects) {
        art = with_effects(d, art, list);
        if image {
            art = with_transparency(d, art, 1.0, blend);
        }
    }
    art
}

/// The error reported when a stroke's outline cannot be completed.
pub const OUTLINE_TOO_COMPLEX: &str = "Outline Stroke: the stroke is too complex to outline";

/// Leave out stroke rows at 0% opacity with no visible effects when retrying a failed outline.
/// Keep the node unchanged when a visible effect can read the stroke rows or use their extent: an
/// effect of the node's own, a plug-in effect on a visible row, or an Outline Stroke effect on a
/// visible fill when leaving the rows out changes the stroke that effect outlines with.
pub fn without_transparent_strokes(n: &Node) -> std::borrow::Cow<'_, Node> {
    if n.appearance.effects.iter().any(|e| e.visible)
        || n.appearance
            .items
            .iter()
            .filter(|item| item.visible())
            .any(|item| item.effects().iter().any(|e| e.visible && vectorcraft_plugins::effect::plugin_id(&e.id).is_some()))
    {
        return std::borrow::Cow::Borrowed(n);
    }
    let transparent =
        |item: &AppearanceItem| matches!(item, AppearanceItem::Stroke(st) if st.opacity <= 0.0 && !st.effects.iter().any(|e| e.visible));
    if !n.appearance.items.iter().any(transparent) {
        return std::borrow::Cow::Borrowed(n);
    }
    let mut filtered = n.clone();
    filtered.appearance.items.retain(|item| !transparent(item));
    let fill_outline = n.appearance.items.iter().any(|item| item.visible() && item.is_fill() && item.effects().iter().any(is_live_outline));
    let outlined_with = |n: &Node| vectorcraft_render::effects::GeomContext::of(n).stroke.cloned();
    if fill_outline && outlined_with(n) != outlined_with(&filtered) {
        return std::borrow::Cow::Borrowed(n);
    }
    std::borrow::Cow::Owned(filtered)
}

/// A brush of a placed file, and whether its art uses resources of that file
/// ([`vectorcraft_brush::placed_brush_with_resources`]).
type FileBrush = Option<(Arc<vectorcraft_brush::Brush>, bool)>;

/// The brushes of placed files that [`KeptBrushes`] keeps.
struct FileBrushes {
    /// Documents that do not mount their placed files share the brushes: they are one document and
    /// its copies.
    one_document: bool,
    /// The mounted files that `read` is of.
    mounted: Option<PlacedBrushIdentity>,
    /// The brushes read, by placement key and name.
    read: HashMap<(Arc<str>, String), FileBrush>,
}

impl FileBrushes {
    fn new(one_document: bool) -> Self {
        Self { one_document, mounted: None, read: HashMap::new() }
    }
}

thread_local! {
    /// The limits on what the effects in brush art make, while [`OneBrushLimit`] is held.
    static BRUSH_EFFECTS: RefCell<Option<Rc<BrushArtBaker>>> = const { RefCell::new(None) };
}

/// While it is held, all brushed strokes outlined on this thread share the limits on what the effects in
/// their art make, as those that a file's writer draws do. One run of the flattener holds it. In one that
/// is held already it changes nothing.
pub(crate) struct OneBrushLimit(bool);

impl OneBrushLimit {
    #[must_use]
    pub(crate) fn hold() -> Self {
        Self(BRUSH_EFFECTS.with_borrow_mut(|held| {
            let first = held.is_none();
            if first {
                *held = Some(Rc::default());
            }
            first
        }))
    }
}

impl Drop for OneBrushLimit {
    fn drop(&mut self) {
        if self.0 {
            BRUSH_EFFECTS.set(None);
        }
    }
}

/// Count an effect left incomplete in `art`, what [`outlined_stroke`] made of a brushed stroke, for the
/// warnings of an export when `shows` says that the output shows the stroke. On a print plate the effects
/// were applied and counted as the art was made. An evaluation that requires whole effects fails instead.
pub(crate) fn note_incomplete_brush_art(d: &Document, art: &Node, shows: impl FnOnce() -> bool) {
    if d.brush_plate.is_some() || vectorcraft_render::effects::requires_whole_effects() {
        return;
    }
    let baker = BRUSH_EFFECTS.with_borrow(Clone::clone).unwrap_or_default();
    baker.note_incomplete(d, art, shows);
}

thread_local! {
    /// The brushes of placed files read while [`KeptBrushes`] is alive on this thread.
    static FILE_BRUSHES: RefCell<Option<FileBrushes>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How many brushes of placed files [`file_brush`] read.
    pub(crate) static FILE_BRUSH_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// While alive, [`stroke_brush`] reads each brush of a placed file once on this thread, as long as the
/// documents it is asked about mount the same files with the same brush art and swatch links.
#[must_use]
pub struct KeptBrushes {
    /// What was kept before. `None` when this one joined it.
    outer: Option<Option<FileBrushes>>,
}

impl KeptBrushes {
    /// Keep brushes from here on. Those of documents that do not mount their placed files are kept
    /// only for `one_document`: one document and its copies, whose placed files do not change.
    fn start(one_document: bool) -> Self {
        Self { outer: Some(FILE_BRUSHES.replace(Some(FileBrushes::new(one_document)))) }
    }

    /// [`Self::start`], or what is kept already when this is inside another one.
    pub fn join(one_document: bool) -> Self {
        if FILE_BRUSHES.with_borrow(Option::is_some) { Self { outer: None } } else { Self::start(one_document) }
    }
}

impl Drop for KeptBrushes {
    fn drop(&mut self) {
        if let Some(outer) = self.outer.take() {
            FILE_BRUSHES.set(outer);
        }
    }
}

/// While alive, the strokes in the art made of a document's placed files on this thread name the file
/// that holds their brush ([`BrushOwners`]), and [`stroke_brush`] reads each of those brushes once.
/// It serves one document, whose placed files do not change meanwhile.
#[must_use]
pub struct PlacedBrushes {
    _owners: BrushOwners,
    _kept: KeptBrushes,
}

impl PlacedBrushes {
    pub fn name() -> Self {
        Self { _owners: BrushOwners::name(), _kept: KeptBrushes::start(true) }
    }
}

/// The brush `name` of the file placed in `d` under `key`.
fn file_brush(d: &Document, key: &Arc<str>, name: &str) -> FileBrush {
    let at = (key.clone(), name.to_owned());
    let mounted = d.mounted_brush_identity();
    let keeps = |kept: &FileBrushes| kept.one_document || mounted.is_some();
    let found = FILE_BRUSHES.with_borrow_mut(|kept| {
        let kept = kept.as_mut().filter(|kept| keeps(kept))?;
        if kept.mounted != mounted {
            kept.mounted.clone_from(&mounted);
            kept.read.clear();
        }
        kept.read.get(&at).cloned()
    });
    if let Some(brush) = found {
        return brush;
    }
    #[cfg(test)]
    FILE_BRUSH_READS.with(|count| count.set(count.get() + 1));
    let brush = vectorcraft_brush::placed_brush_with_resources(d, key, name);
    FILE_BRUSHES.with_borrow_mut(|kept| {
        if let Some(kept) = kept.as_mut().filter(|kept| keeps(kept)) {
            kept.read.insert(at, brush.clone());
        }
    });
    brush
}

/// The brush that [`stroke_brush`] finds.
pub enum StrokeBrush<'a> {
    /// One of the document's own.
    Own(&'a vectorcraft_brush::Brush),
    /// One of a placed file.
    File(Arc<vectorcraft_brush::Brush>),
}

impl std::ops::Deref for StrokeBrush<'_> {
    type Target = vectorcraft_brush::Brush;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Own(brush) => brush,
            Self::File(brush) => brush,
        }
    }
}

/// The brush of stroke `st` of art in `d`, and the stroke to draw: the brush of that name in
/// `brushes`, or in the library of the placed file whose art holds the stroke
/// ([`StrokeLayer::brush_placement`]). A brush of a placed file whose art uses resources that `d` does
/// not hold gives way to the one in `brushes`, and the stroke given back then names no placed file, as
/// [`vectorcraft_brush::resolve_stroke`] has it. `None` when the stroke has no brush or its library
/// has none of that name: a stroke of a placed file does not take a brush of `brushes` that its file
/// lacks, as on the canvas.
pub fn stroke_brush<'a>(
    d: &Document,
    brushes: &'a [vectorcraft_brush::Brush],
    st: &'a StrokeLayer,
) -> Option<(StrokeBrush<'a>, std::borrow::Cow<'a, StrokeLayer>)> {
    use std::borrow::Cow;
    let name = st.brush.as_deref()?;
    let own = || brushes.iter().find(|b| b.name == name).map(StrokeBrush::Own);
    let Some(key) = &st.brush_placement else { return Some((own()?, Cow::Borrowed(st))) };
    let (brush, uses_resources) = file_brush(d, key, name)?;
    if uses_resources && !d.holds_placed_resources(key) {
        return Some((own()?, Cow::Owned(StrokeLayer { brush_placement: None, ..st.clone() })));
    }
    Some((StrokeBrush::File(brush), Cow::Borrowed(st)))
}

/// Replaces the type in `n`, art that a brush draws, whose fills and strokes are to darken one by one
/// ([`vectorcraft_doc::CharStyle::outlines_darken`]) with its outlines. They have the blend modes of these
/// paints, which live type has no place for. Type that clips, and type that gives no outlines, stays as it is, and so
/// does all type once `left` is 0. The objects and points of the outlines come off it ([`art_size`]).
fn outline_darkened_type(d: &Document, n: &mut Node, left: &mut usize) {
    if let NodeKind::Text(t) = &n.kind {
        let darkens = *left > 0 && t.runs.iter().any(|run| run.style.outlines_darken) && !n.is_clipping_path();
        if darkens && let Some(outlines) = outlined_text_as_drawn(d, n, false) {
            *left = left.saturating_sub(art_size(&outlines));
            *n = outlines;
        }
    } else if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &mut n.kind {
        for child in children {
            outline_darkened_type(d, Arc::make_mut(child), left);
        }
    }
}

/// Whether the brush art `art` of stroke `st`, which has the opacity of the stroke and the blend mode `blend`,
/// isolates its blending, as the canvas draws the stroke. The marks of a stroke whose overprint is simulated
/// blend with the art below, and so do those of a stroke that overprints on a print plate. Other strokes
/// follow [`vectorcraft_brush::isolates_art`].
fn isolates_brush_art(d: &Document, st: &StrokeLayer, art: &Node, blend: BlendMode) -> bool {
    if st.darkened {
        return false;
    }
    let Some(plate) = &d.brush_plate else { return vectorcraft_brush::isolates_art(d, st, art) };
    let overprints = st.overprint || plate.is_drawn() && vectorcraft_doc::overprint::any_overprints(art);
    !(overprints && blend == BlendMode::Normal) && art.blends_through_in(&d.symbol_boxes())
}

/// The art stroke `st` of a path (`path`, `rule`) paints, as fills: its brush art (with the
/// stroke's opacity, blend mode and raster effects, each paint overprinting when the stroke does), or
/// the outline of the stroke (as on the canvas) filled with the stroke's paint, opacity, blend mode and
/// effects (a gradient along or across the stroke: gradient meshes in a clip group shaped like the
/// outline, with each spot ink in a part of its own unless [`crate::gradient_inks::in_one_set`]).
/// Returns `Ok(None)` when it paints nothing, or an error if outlining fails.
pub fn outlined_stroke(
    d: &mut Document,
    brushes: &[vectorcraft_brush::Brush],
    path: &PathData,
    rule: FillRule,
    st: &StrokeLayer,
) -> Result<Option<Node>> {
    if let Some((b, st)) = stroke_brush(d, brushes, st) {
        // On a print plate the art of the brush takes the plate's ink as it is made. Its effects apply in the
        // colors of its own art, before that.
        let baker = BRUSH_EFFECTS.with_borrow(Clone::clone).unwrap_or_default();
        let effects = |pieces| baker.bake(d, pieces);
        let mut used = 0;
        let mut budget = vectorcraft_brush::BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
        if d.brush_plate.is_some() {
            budget.effects = Some(&effects);
        }
        let (mut pieces, blend) = drawn_brush_pieces(d, &b, &path.to_bezpath(), &st, d.brush_plate.as_ref(), Default::default(), &mut budget);
        if st.darkened {
            let mut left = MAX_TILE_WORK;
            pieces.iter_mut().for_each(|piece| outline_darkened_type(d, piece, &mut left));
        }
        vectorcraft_brush::keep_overprint(d, &mut pieces, &st);
        let art = match pieces.len() {
            0 => return Ok(None),
            1 => pieces.remove(0),
            _ => Node::group(NodeId(0), pieces.into_iter().map(Arc::new).collect()),
        };
        let art = vectorcraft_brush::reid_drawn(d, art);
        let isolates = |d: &Document, art: &Node| (st.opacity < 1.0 || blend != BlendMode::Normal) && isolates_brush_art(d, &st, art, blend);
        return Ok(Some(with_item_look(d, art, st.opacity, blend, st.effects.clone(), isolates)));
    }
    // As close to the stroke as other outlines are where the art is placed.
    let outline = vectorcraft_render::effects::try_live_outline_region(path, rule, st).map_err(|_| EngineError::Other(OUTLINE_TOO_COMPLEX.into()))?;
    if outline.is_empty() {
        return Ok(None);
    }
    if let Some(g) = st.path_gradient() {
        // A gradient along or across the stroke: gradient meshes clipped to its outline.
        let mut clip = shape_node(d, outline, None);
        if crate::clipping::as_clipping_path(&mut clip).is_err() {
            return Ok(None);
        }
        let meshes = |d: &mut Document, g: &Gradient| -> Vec<Node> {
            let meshes = vectorcraft_render::effects::stroke::gradient_meshes(&path.to_bezpath(), rule, st, g);
            // Compare links before settling, which drops zero-tint links on purpose.
            note_mesh_inks(d, g, &meshes);
            let mut made = Vec::with_capacity(meshes.len());
            for mut m in meshes {
                settle_links(d, &mut m);
                made.push(Node::new(d.alloc_id(), NodeKind::Mesh(m)));
            }
            made
        };
        let layers = ink_layers(d, &g.gradient, InkParts::Apart);
        let art = match layers.filter(|l| !is_in_one_set() || (l.layers.len() == 1 && l.opacity.is_none())) {
            Some(InkLayers { layers, opacity: None, shifted }) if layers.len() == 1 => {
                note_inks(InkNotes { lost: false, shifted });
                meshes(d, &layers[0])
            }
            Some(InkLayers { layers, opacity, shifted }) => {
                note_inks(InkNotes { lost: false, shifted });
                let part = |d: &mut Document, g: &Gradient| {
                    let art = meshes(d, g).into_iter().map(Arc::new).collect();
                    Node::group(d.alloc_id(), art)
                };
                let parts = layers.iter().map(|layer| part(d, layer)).collect();
                let opacity = opacity.map(|grays| part(d, &grays));
                stacked(d, &layers, parts, opacity).into_iter().collect()
            }
            None => {
                note_unlinked(d, &g.gradient);
                let colors = if is_in_one_set() { shown_colors(d, &g.gradient) } else { g.gradient.without_links() };
                meshes(d, &colors)
            }
        };
        let children = std::iter::once(clip).chain(art).map(Arc::new).collect();
        let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
        return Ok(Some(with_item_look(d, group, st.opacity, st.blend, st.effects.clone(), |_, _| false)));
    }
    let mut n = shape_node(d, outline, None);
    let fill = vectorcraft_doc::appearance::FillLayer {
        opacity: st.opacity,
        blend: st.blend,
        effects: st.effects.clone(),
        overprint: st.overprint,
        ..vectorcraft_doc::appearance::FillLayer::new(st.paint.stroke_as_fill())
    };
    n.appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }.into();
    Ok(Some(n))
}

/// Is `e` a visible live Outline Stroke effect?
fn is_live_outline(e: &Effect) -> bool {
    e.visible && e.id == "path.outlineStroke"
}

/// Path `source` with its visible strokes that have paint and positive width outlined in
/// appearance order. Runs of fills, and of the strokes of no weight whose effects draw, stay on
/// copies of the path ([`unexpanded_copy`]), and each outlined stroke becomes
/// its outline (or brush art), grouped when there are several.
/// As on the canvas, the path's geometry effects ([`reshaped`]) shape the path first, and each
/// stroke's own geometry effects then shape the path that stroke outlines; [`outlined_stroke`]
/// gets the stroke without them. A fill with a random Transform or live Outline Stroke effect
/// paints the outline its geometry effects make of the path, on a copy of its own, except when a
/// Transform effect places its Rasterize image ([`placed_image_items`]): both effects then stay on the
/// copy. When Transform effects place the Rasterize image of the path or of a stroke, the stroke is
/// outlined in that image, and the outline is placed as the image is ([`outlined_image`]). A path whose
/// Transform effect copies it with a gradient, or has Scale Strokes & Effects or Transform Patterns on, becomes the art the
/// canvas draws for it, each copy with its own gradient, stroke width and pattern, and its strokes
/// outlined before the art gets new ids. Random in a Transform effect takes its seed
/// from the object's id, so these effects give the outline the values the canvas drew. When the
/// geometry effects leave nothing to paint, an empty group takes the path's place.
/// Returns `Ok(None)` when `source` has no stroke to outline or when the strokes paint no area
/// and nothing else is left to replace the path. Returns an error if outlining fails.
pub fn try_outline_strokes(d: &mut Document, brushes: &[vectorcraft_brush::Brush], source: &Node) -> Result<Option<Node>> {
    let (result, inks) = noting_inks(|| vectorcraft_render::effects::try_live_outlines(|| outline_strokes(d, brushes, source)));
    let art = result.map_err(|_| EngineError::Other(OUTLINE_TOO_COMPLEX.into()))??;
    if art.is_some() {
        note_inks(inks);
    }
    Ok(art)
}

fn outline_strokes(d: &mut Document, brushes: &[vectorcraft_brush::Brush], source: &Node) -> Result<Option<Node>> {
    use vectorcraft_render::effects::{PlacedImage, draws, has_geometry, has_transform_art, without_geometry};
    if !source.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st))) {
        return Ok(None);
    }
    if let Some(image) = PlacedImage::of(source)
        && let Some(placed) = outlined_image(d, brushes, &image)?
    {
        return Ok(Some(stand_in(d, source, placed)));
    }
    let images = placed_image_items(source);
    let strokes = item_images(source, |i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st)));
    if has_transform_art(source) {
        if images.is_empty() && strokes.is_empty() {
            return outline_reshaped(d, brushes, source);
        }
        return outline_beside_images(d, brushes, source, &images, &strokes);
    }
    let reshaped = reshaped(d, source);
    let placing = reshaped.as_ref().and_then(|_| placing_images(d, source));
    let l = reshaped.as_ref().unwrap_or(source);
    let Some((path, rule)) = node_path(l) else { return Ok(None) };
    // A fill belongs to the source path, whether open or closed. Converting its stroke
    // preserves that fill on a separate copy (including compound member geometry).
    let mut parts: Vec<Node> = vec![];
    let mut kept: Vec<usize> = vec![];
    for (at, item) in l.appearance.items.iter().enumerate() {
        match item {
            AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() => {
                // Outline Stroke on a fill reads the object's stroke settings. Evaluate it before
                // moving the fill to a copy without those strokes, together with its other geometry effects.
                let live_outline = f.effects.iter().any(is_live_outline);
                let random = !images.contains(&at) && f.effects.iter().any(seeded);
                let shaped = (live_outline || random).then(|| path.bounds().and_then(|b| fill_shape(d, l, item, &path, b))).flatten();
                let Some((shape, _, _, moved)) = shaped else {
                    if !live_outline {
                        kept.push(at);
                    }
                    continue;
                };
                if !kept.is_empty() {
                    parts.push(unexpanded_copy(d, l, placing.as_ref(), &std::mem::take(&mut kept)));
                }
                let mut plain = moved;
                *plain.effects_mut() = without_geometry(plain.effects(), l.id.0);
                parts.push(styled_copy(d, &shape, vec![plain]));
            }
            AppearanceItem::Stroke(st) if outlinable(st) => {
                if !kept.is_empty() {
                    parts.push(unexpanded_copy(d, l, placing.as_ref(), &std::mem::take(&mut kept)));
                }
                let placed = image_at(&strokes, at).map(|image| outlined_image(d, brushes, image)).transpose()?.flatten();
                let art = if placed.is_some() { placed } else { outlined_row(d, brushes, l, (&path, rule), (item, st))? };
                parts.extend(art);
            }
            // A stroke of no weight whose effects draw, such as a Rasterize with a white background.
            AppearanceItem::Stroke(_) if draws(item) => kept.push(at),
            _ => {}
        }
    }
    if !kept.is_empty() {
        parts.push(unexpanded_copy(d, l, placing.as_ref(), &kept));
    }
    let reshapes = reshaped.is_some()
        || l.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st) && has_geometry(&st.effects)));
    if parts.is_empty() && reshapes {
        // The geometry effects leave nothing to paint, as on the canvas: an empty group takes the path's place.
        parts.push(Node::group(d.alloc_id(), vec![]));
    }
    Ok(assemble(d, l, parts))
}

/// Stroke `st` of path `l` (`path` and its fill rule), the item `item` of its appearance, outlined
/// ([`outlined_stroke`]) along the path that its own geometry effects make of `path`.
fn outlined_row(
    d: &mut Document,
    brushes: &[vectorcraft_brush::Brush],
    l: &Node,
    (path, rule): (&PathData, FillRule),
    (item, st): (&AppearanceItem, &StrokeLayer),
) -> Result<Option<Node>> {
    use vectorcraft_render::effects::{GeomContext, apply_geometry_carrying, has_geometry, without_geometry};
    let mut plain = st.clone();
    let stroked = match path.bounds() {
        Some(b) if has_geometry(&st.effects) => {
            let (stroked, carry) = apply_geometry_carrying(&st.effects, path, b, &GeomContext::of(l).item(item));
            // Its raster effects follow only the Transform effects that moved it.
            carry.hide_skipped(&mut plain.effects);
            stroked
        }
        _ => path.clone(),
    };
    plain.effects = without_geometry(&plain.effects, l.id.0);
    outlined_stroke(d, brushes, &stroked, rule, &plain)
}

/// The art of Rasterize image `image` with its strokes outlined, where the Transform effects place the
/// image ([`PlacedImage::placed`](vectorcraft_render::effects::PlacedImage::placed)). `None` when it has no
/// stroke to outline or cannot be placed.
fn outlined_image(d: &mut Document, brushes: &[vectorcraft_brush::Brush], image: &vectorcraft_render::effects::PlacedImage) -> Result<Option<Node>> {
    let first = d.peek_next_id();
    let art = outline_strokes(d, brushes, &image.art)?;
    Ok(art.and_then(|art| image.placed(d, art, first, usize::MAX)))
}

/// The art the canvas draws for path `source`, which its effects make into separate objects
/// ([`reshape`](vectorcraft_render::effects::reshape)), with new ids, its strokes outlined, and the
/// attributes, slice options and compound shape mode of `source` once ([`stand_in_once`]).
fn outline_reshaped(d: &mut Document, brushes: &[vectorcraft_brush::Brush], source: &Node) -> Result<Option<Node>> {
    let Some(mut art) = vectorcraft_render::effects::reshape(Some(&*d), source, None) else { return Ok(None) };
    stand_in_once(&mut art, source);
    let first = d.peek_next_id();
    outline_member_strokes(d, brushes, &mut art)?;
    Ok(Some(with_own_ids(d, art, first)))
}

/// [`outline_strokes`] of path `source`, which its Transform effects make into art of separate objects
/// ([`has_transform_art`](vectorcraft_render::effects::has_transform_art)), when Transform effects place
/// Rasterize images of its fills and strokes. Those at the indices `images` ([`placed_image_items`])
/// stay on copies of the path ([`unexpanded_copy`]), and the strokes with the images `strokes`
/// ([`item_images`]) are outlined in their images ([`outlined_image`]). Each run of the others becomes
/// the art that a path with only them makes.
fn outline_beside_images(
    d: &mut Document,
    brushes: &[vectorcraft_brush::Brush],
    source: &Node,
    images: &[usize],
    strokes: &[ItemImage],
) -> Result<Option<Node>> {
    use vectorcraft_render::effects::{draws, has_transform_art};
    let reshaped = reshaped(d, source);
    let placing = reshaped.as_ref().and_then(|_| placing_images(d, source));
    let l = reshaped.as_ref().unwrap_or(source);
    let (mut others, items) = without_paint(source);
    let drawn: Vec<usize> = items.iter().enumerate().filter(|(_, i)| draws(i)).map(|(at, _)| at).collect();
    let mut parts = vec![];
    let kind = |at: usize| (images.contains(&at), image_at(strokes, at).is_some());
    for run in drawn.chunk_by(|a, b| kind(*a) == kind(*b)) {
        if run.iter().any(|at| images.contains(at)) {
            parts.push(unexpanded_copy(d, l, placing.as_ref(), run));
            continue;
        }
        let in_images: Vec<_> = run.iter().filter_map(|at| Some((items.get(*at)?, image_at(strokes, *at)?))).collect();
        for (item, image) in &in_images {
            if let Some(placed) = outlined_image(d, brushes, image)? {
                parts.push(placed);
            } else {
                others.appearance.items = vec![(*item).clone()];
                parts.extend(outline_reshaped(d, brushes, &others)?);
            }
        }
        if !in_images.is_empty() {
            continue;
        }
        others.appearance.items = run.iter().filter_map(|at| items.get(*at)).cloned().collect();
        if others.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st))) {
            parts.extend(outline_strokes(d, brushes, &others)?);
        } else if !has_transform_art(&others) {
            parts.push(unexpanded_copy(d, l, None, run));
        } else {
            parts.extend(drawn_pieces(d, &others));
        }
    }
    Ok(assemble(d, l, parts).map(|mut root| {
        root.isolate = source.isolate;
        if root.is_container() {
            root.knockout = Knockout::Off;
        }
        root
    }))
}

/// Path `l` without its fills and strokes, and those: a path with its visible geometry effects as its only
/// effects, for parts that [`assemble`] gives the attributes, transparency, opacity mask, states and other
/// effects of `l` together.
pub(crate) fn without_paint(l: &Node) -> (Node, Vec<AppearanceItem>) {
    use vectorcraft_render::effects::{is_geometry, pin_transforms};
    let mut bare = l.clone();
    let items = std::mem::take(&mut bare.appearance.items);
    // Its own Transform effects keep the reference points that its raster effects give them.
    pin_transforms(&mut bare);
    bare.appearance.effects.retain(|e| e.visible && is_geometry(&e.id));
    (bare.name, bare.visible, bare.locked) = (None, true, false);
    (bare.opacity, bare.blend, bare.isolate) = (1.0, BlendMode::Normal, false);
    (bare.knockout, bare.knockout_shape) = (Knockout::default(), false);
    bare.extras_mut().mask = None;
    drop_copied_attributes(&mut bare, l);
    if bare.extras().shape_mode != ShapeMode::Add {
        bare.extras_mut().shape_mode = ShapeMode::Add;
    }
    (bare, items)
}

/// Retry a failed outline without eligible transparent stroke rows. The second result holds the
/// filtered source when the retry produces no replacement.
pub fn try_outline_strokes_with_retry(d: &mut Document, brushes: &[vectorcraft_brush::Brush], source: &Node) -> Result<(Option<Node>, Option<Node>)> {
    match try_outline_strokes(d, brushes, source) {
        Ok(outlined) => Ok((outlined, None)),
        Err(error) => {
            let std::borrow::Cow::Owned(filtered) = without_transparent_strokes(source) else { return Err(error) };
            match try_outline_strokes(d, brushes, &filtered)? {
                Some(outlined) => Ok((Some(outlined), None)),
                None => Ok((None, Some(filtered))),
            }
        }
    }
}

/// Give `art`, evaluated from path `l`, the attributes and slice options of `l` and its mode in a
/// compound shape once ([`Node::stand_in_for`]). The parts of `art` are copies of `l`: they lose what
/// they have from it ([`drop_copies`]).
pub fn stand_in_once(art: &mut Node, l: &Node) {
    // An HTML Text slice stays on art that is still type.
    let slice = if art.extras().slice.is_some() { art.extras_mut().slice.take() } else { None };
    drop_copies(art, l);
    if slice.is_some() {
        art.extras_mut().slice = slice;
    }
    take_place(art, l);
}

/// Take the attributes, slice options and mode in a compound shape that `art` and the objects in it
/// have from `l` off them ([`drop_copied_attributes`]). A compound shape in `art` keeps the modes of
/// its members.
fn drop_copies(art: &mut Node, l: &Node) {
    fn clear_mode(n: &mut Node, l: &Node) {
        if n.extras().shape_mode == l.extras().shape_mode {
            n.extras_mut().shape_mode = ShapeMode::Add;
        }
        if n.is_compound_shape() {
            return;
        }
        for c in n.children_mut().into_iter().flatten() {
            clear_mode(Arc::make_mut(c), l);
        }
    }
    drop_copied_attributes(art, l);
    if l.extras().shape_mode != ShapeMode::Add {
        clear_mode(art, l);
    }
}

/// Take the attributes and slice options that `art` and the objects in it have from `l` off them. The
/// data that tools read from a path itself stays ([`ObjectAttributes::tool_data`]), and so do other
/// attributes and slice options. The strokes that a clipping path paints can have only the link of its
/// attributes ([`Node::clip_paint`]), which goes too.
pub fn drop_copied_attributes(art: &mut Node, l: &Node) {
    fn drop_from(art: &mut Node, l: &Node, link: Option<&ObjectAttributes>) {
        let from = l.extras();
        if from.attrs.is_some() && art.extras().attrs == from.attrs {
            art.extras_mut().attrs = tool_data(l);
        } else if link.is_some() && art.extras().attrs.as_deref() == link {
            art.extras_mut().attrs = None;
        }
        if from.slice.is_some() && art.extras().slice == from.slice {
            art.extras_mut().slice = None;
        }
        for c in art.children_mut().into_iter().flatten() {
            drop_from(Arc::make_mut(c), l, link);
        }
    }
    let from = l.extras();
    if from.attrs.is_none() && from.slice.is_none() {
        return;
    }
    let link = from.attrs.as_deref().filter(|a| !a.url.is_empty());
    let link = link.map(|a| ObjectAttributes { url: a.url.clone(), image_map: a.image_map, ..Default::default() });
    drop_from(art, l, link.as_ref());
}

/// The data that tools read from path `l` itself, which copies of it keep.
fn tool_data(l: &Node) -> Option<Box<ObjectAttributes>> {
    l.extras().attrs.as_deref().and_then(ObjectAttributes::tool_data)
}

/// [`Node::stand_in_for`] of `art`, which holds no copies of what `l` has ([`drop_copies`]) but the
/// tool data: that comes with all the attributes of `l`.
fn take_place(art: &mut Node, l: &Node) {
    if l.extras().attrs.is_some() && art.extras().attrs.is_some() && art.extras().attrs == tool_data(l) {
        art.extras_mut().attrs = None;
    }
    art.stand_in_for(l);
}

/// The objects under `n` that Outline Stroke takes one by one, in paint order: its [`leaves`], but a
/// compound shape as a whole, since its own appearance paints the area its members make and theirs
/// paints nothing. One that clips is skipped, as a clipping path is.
pub fn stroked_objects(n: &Node, out: &mut Vec<Node>) {
    match &n.kind {
        NodeKind::Group { .. } if n.is_compound_shape() => {
            if !n.is_clipping_path() {
                out.push(n.clone());
            }
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().for_each(|c| stroked_objects(c, out)),
        _ => leaves(n, out),
    }
}

/// Compound shape `n` as the path of the area it draws, with its appearance, transparency and
/// attributes. An error when its members can't be combined.
pub fn compound_shape_path(d: &Document, n: &Node) -> Result<Node> {
    let hook = |c: &Node| vectorcraft_render::effects::outline_object(Some(d), c);
    let area = vectorcraft_render::effects::compound_shape_area(Some(d), n, Some(&hook))
        .ok_or_else(|| EngineError::Other("Outline Stroke: the compound shape is too complex to outline".into()))?;
    let mut path = n.clone();
    path.kind = NodeKind::Path { path: area, rule: FillRule::NonZero, live: None, clipping: false, guide: false };
    path.extras_mut().compound_shape = false;
    path.appearance.contents_index = None;
    Ok(path)
}

/// Compound shape `n`, whose area is `path` ([`compound_shape_path`]), as plain art with its strokes
/// outlined ([`try_outline_strokes`]). `None` when it has no stroke to outline. With geometry or
/// Pathfinder effects of its own, the strokes in the art that the canvas draws are outlined: the fills of
/// all the copies a Transform effect makes lie below their strokes.
pub fn try_outline_compound_shape(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &Node, path: &Node) -> Result<Option<Node>> {
    let reshapes = |e: &Effect| e.visible && (vectorcraft_render::effects::is_geometry(&e.id) || vectorcraft_render::effects::is_pathfinder(&e.id));
    if !n.appearance.effects.iter().any(reshapes) {
        // An area of nothing draws nothing.
        return if path.path_data().is_none_or(PathData::is_empty) { Ok(None) } else { try_outline_strokes(d, brushes, path) };
    }
    if !n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st))) {
        return Ok(None);
    }
    let Some(mut art) = vectorcraft_render::effects::evaluate_container(Some(&*d), n) else { return Ok(None) };
    art.extras_mut().compound_shape = false;
    stand_in_once(&mut art, n);
    let first = d.peek_next_id();
    let (outlined, inks) = noting_inks(|| outline_member_strokes(d, brushes, &mut art));
    outlined?;
    note_inks(inks);
    Ok(Some(with_own_ids(d, art, first)))
}

/// Outline the strokes of every member of group `n`, however deep ([`try_outline_strokes`]). The
/// crop marks that a copy in it carries stay lines.
fn outline_member_strokes(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &mut Node) -> Result<()> {
    let marked = vectorcraft_render::effects::is_marked_copy(n);
    let Some(children) = n.children_mut() else { return Ok(()) };
    let drawn = if marked { 1 } else { children.len() };
    for c in children.iter_mut().take(drawn) {
        if let Some(o) = try_outline_strokes(d, brushes, c)? {
            *c = Arc::new(o);
        } else if c.children().is_some() {
            outline_member_strokes(d, brushes, Arc::make_mut(c))?;
        }
    }
    Ok(())
}

/// A plain copy of path `l` (new ids, no transparency, name, mask or slice options, and the default
/// mode in a compound shape) painted with `items`. The copy is shown and unlocked. Of the attributes
/// it has the data that tools read from a path itself ([`ObjectAttributes::tool_data`]).
pub fn styled_copy(d: &mut Document, l: &Node, items: Vec<AppearanceItem>) -> Node {
    let mut f = d.reid(l);
    f.set_clipping_path(false);
    f.appearance = Appearance { items, ..Default::default() }.into();
    f.opacity = 1.0;
    f.blend = BlendMode::Normal;
    (f.visible, f.locked, f.knockout_shape) = (true, false, false);
    f.name = None;
    // [`assemble`] gives the attributes, slice options and mode to the art that the copy is part of.
    let mut extras = f.extras_mut();
    (extras.mask, extras.attrs, extras.slice, extras.shape_mode) = (None, tool_data(l), None, ShapeMode::Add);
    drop(extras);
    if let NodeKind::Path { live, .. } = &mut f.kind {
        *live = None;
    }
    f
}

/// `root`, which takes the place of object `l`, with `l`'s transparency, name, opacity mask, attributes,
/// slice options, mode in a compound shape, and hidden, locked and knockout-shape states. What `root`
/// and the objects in it have of these as copies of `l` goes ([`drop_copies`]), and a `root` with
/// attributes of its own goes in a group for those of `l`. It keeps its own effects, and isolated
/// blending when it has it. It is a clipping path when `l` is one, and
/// [`Document::clipping_replacements`] records that it replaces `l`.
pub fn stand_in(d: &mut Document, l: &Node, mut root: Node) -> Node {
    drop_copies(&mut root, l);
    if l.extras().attrs.is_some() && root.extras().attrs.is_some() && root.extras().attrs != tool_data(l) {
        root = Node::group(d.alloc_id(), vec![Arc::new(root)]);
    }
    let mut root = with_transparency(d, root, l.opacity, l.blend);
    root.isolate |= l.isolate;
    (root.visible, root.locked, root.knockout_shape) = (l.visible, l.locked, l.knockout_shape);
    root.name = l.name.clone();
    root.extras_mut().mask = l.extras().mask.clone();
    if l.extras().slice.is_some() {
        root.extras_mut().slice = l.extras().slice.clone();
    }
    take_place(&mut root, l);
    root.set_clipping_path(l.is_clipping_path());
    d.clipping_replacements.push((l.id, root.id));
    root
}

/// What stands for object `l` once its appearance became `parts` (paint order): the one part (in a
/// group when it has effects of its own, or transparency that effects of `l` apply to) or a group of
/// them, with `l`'s transparency, name, opacity mask, attributes, slice options, mode in a compound
/// shape, effects, and hidden, locked and knockout-shape states ([`stand_in`]). A group leaves out `l`'s visible
/// Pathfinder effects, which do nothing on `l` and would combine the parts, unless its 3D effect
/// builds faces for them ([`vectorcraft_render::effects::take_group_effects`]). `None` without parts.
pub fn assemble(d: &mut Document, l: &Node, mut parts: Vec<Node>) -> Option<Node> {
    // The effects of `l` apply to what the one part paints with its own opacity and blend mode.
    let blends = |part: &Node| (part.opacity < 1.0 || part.blend != BlendMode::Normal) && l.appearance.effects.iter().any(|e| e.visible);
    let root = match parts.len() {
        0 => return None,
        1 if parts[0].appearance.effects.is_empty() && !blends(&parts[0]) => parts.remove(0),
        _ => {
            let mut group = Node::group(d.alloc_id(), parts.into_iter().map(Arc::new).collect());
            // `l` is one element of a knockout group around it: its parts never knock each other out.
            if crate::envelope::in_knockout_group(d, l.id) {
                group.knockout = Knockout::Off;
            }
            group
        }
    };
    let mut root = stand_in(d, l, root);
    if matches!(root.kind, NodeKind::Group { .. }) {
        let clipping = || l.is_clipping_path() || crate::analysis::in_clipping_path(d, l.id);
        vectorcraft_render::effects::take_group_effects(d, &mut root, l, clipping);
    } else {
        root.appearance.effects = l.appearance.effects.clone();
    }
    Some(root)
}

/// Replace each leaf shape under `root` ([`leaves`]) by what `f` makes of it (`Ok(None)` keeps it),
/// which takes the leaf's text wrap options ([`take_joinable_wrap`]), or notes their loss
/// ([`note_dropped`]).
/// Returns the id now standing for `root` and how many leaves changed, or the first error.
/// On error, earlier replacements stay in place. Call this inside an edit that rolls back.
pub fn replace_leaves(d: &mut Document, root: NodeId, f: impl FnMut(&mut Document, &Node) -> Result<Option<Node>>) -> Result<(NodeId, usize)> {
    let mut lv = vec![];
    if let Some(n) = d.node(root) {
        leaves(n, &mut lv);
    }
    replace_objects(d, root, lv, f)
}

/// [`replace_leaves`] for `objects` under `root` ([`stroked_objects`]), none of which holds another.
pub fn replace_objects(
    d: &mut Document,
    root: NodeId,
    objects: Vec<Node>,
    mut f: impl FnMut(&mut Document, &Node) -> Result<Option<Node>>,
) -> Result<(NodeId, usize)> {
    let (mut replacement, mut changed) = (root, 0);
    for l in objects {
        let Some(mut new) = f(d, &l)? else { continue };
        note_dropped(take_joinable_wrap(&mut new, &l));
        let nid = new.id;
        let around = d.ancestry(l.id).unwrap_or_default();
        *d.node_mut(l.id).ok_or(EngineError::NoNode(l.id))? = new;
        // Separated clipping paint stays out of the effect bounds of each group and layer that lists it.
        for id in around.into_iter().filter(|id| *id != l.id) {
            if d.node(id).and_then(Node::clip_paint_bounds).is_some_and(|bounds| bounds.paint.contains(&l.id))
                && let Some(bounds) = d.node_mut(id).and_then(Node::extras_if_any).and_then(|extras| extras.clip_paint_bounds.as_mut())
            {
                bounds.paint.iter_mut().filter(|paint| **paint == l.id).for_each(|paint| *paint = nid);
            }
        }
        changed += 1;
        if l.id == root {
            replacement = nid;
        }
    }
    Ok((replacement, changed))
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Point, Rect, SubPath, shapes};
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, Scatter};
    use vectorcraft_color::{Color, GradientKind, GradientPaint, GradientSpread, GradientStop, Paint, Swatch};
    use vectorcraft_doc::appearance::StrokeGradientMode;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, BrushPlate, CharStyle, ImageBlob, LinkInfo, PlacedDocument, TextObject, TextRun};
    use vectorcraft_render::effects::with_repeater_allowance;

    use super::*;

    #[test]
    fn outlining_warns_when_fitting_a_repeated_gradient_loses_its_spot_inks() {
        let mut d = Document::new(100.0, 20.0);
        let color = Color::rgb(0.7, 0.2, 0.1);
        let names = ["First Ink", "Second Ink"];
        d.swatches.extend(names.map(|name| Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true }));
        let stop = |offset, ink: usize| GradientStop { swatch: Some(names[ink].into()), ..GradientStop::new(offset, color) };
        let mut stops = vec![stop(0.0, 0)];
        for i in 1..=5 {
            let offset = i as f32 / 6.0;
            stops.extend([stop(offset, (i - 1) % 2), stop(offset, i % 2)]);
        }
        stops.push(stop(1.0, 1));
        let path = PathData::single(SubPath::polyline(&[Point::new(5.0, 10.0), Point::new(95.0, 10.0)], false));
        for (repeats, lost) in [(2, false), (100, true)] {
            let g = Gradient { spread: GradientSpread::Repeat, repeats, ..Gradient::new(GradientKind::Linear, stops.clone()) };
            let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
            let st = StrokeLayer { gradient_mode: StrokeGradientMode::Along, ..StrokeLayer::new(paint, 4.0) };
            let (art, notes) = crate::gradient_inks::noting_inks(|| outlined_stroke(&mut d, &[], &path, FillRule::NonZero, &st));
            assert!(art.unwrap().is_some());
            assert_eq!(notes.lost, lost, "{repeats} repeats");
        }
    }

    /// A kept brush of a placed file serves the documents that mount the file alike. One that mounts
    /// other brush art reads it again, and one that does not mount its files reads it each time, unless
    /// it is the only document.
    #[test]
    fn a_kept_brush_serves_the_documents_that_mount_it_alike() {
        let mut source = Document::new(100.0, 20.0);
        let mut pen = vectorcraft_brush::library(&source).into_iter().find(|b| b.name == "3 pt. Round").unwrap();
        pen.name = "Pen".into();
        vectorcraft_brush::store(&mut source, &[pen]);
        let placed = PlacedDocument {
            link: LinkInfo::new("pen.vectorcraft"),
            key: "kept-brushes".into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", placed.key.as_bytes().to_vec());
        let read = (source, Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 100.0, 20.0));
        vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), read);
        let mut unmounted = Document::new(100.0, 20.0);
        unmounted.images.insert(placed.key.clone(), blob);
        let node = Node::new(unmounted.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
        unmounted.insert(Some(unmounted.layers[0].id), 0, node).unwrap();
        let mut mounted = unmounted.clone();
        vectorcraft_brush::scope_placed_brushes(&mut mounted);
        let mut other = mounted.clone();
        other.set_mounted_brush_art("kept-brushes", "Other".into(), "Pen".into(), vec![]);
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let stroke = StrokeLayer { brush: Some("Pen".into()), brush_placement: Some("kept-brushes".into()), ..StrokeLayer::new(black, 1.0) };
        let reads = |docs: &[&Document]| {
            FILE_BRUSH_READS.with(|count| count.set(0));
            for d in docs {
                let (brush, _) = stroke_brush(d, &[], &stroke).unwrap();
                assert_eq!(brush.name, "Pen");
            }
            FILE_BRUSH_READS.with(std::cell::Cell::get)
        };

        let kept = KeptBrushes::join(false);
        assert_eq!(reads(&[&mounted, &mounted.clone()]), 1);
        assert_eq!(reads(&[&mounted, &other, &other]), 1, "only the other brush art is read");
        assert_eq!(reads(&[&unmounted, &unmounted]), 2);
        drop(kept);
        assert_eq!(reads(&[&mounted, &mounted]), 2, "nothing is kept any more");

        let _kept = KeptBrushes::join(true);
        assert_eq!(reads(&[&unmounted, &unmounted]), 1);
    }

    /// The outlined art of a stroke whose overprint is simulated darkens paint by paint where its brush has art of its
    /// own, so that a white mark covers what is below it. The group of the art has the opacity of the stroke.
    #[test]
    fn the_outlined_marks_of_a_darkened_stroke_darken_one_by_one() {
        let mut d = Document::new(100.0, 100.0);
        let square = |k: f32, side: f64| {
            let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, k)), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look))
        };
        let art = Node::group(NodeId(0), vec![square(1.0, 8.0), square(0.0, 4.0)]);
        let kind = BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() });
        let brushes = [Brush { name: "Marks".into(), kind }];
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        (stroke.brush, stroke.opacity) = (Some("Marks".into()), 0.5);
        (stroke.blend, stroke.darkened) = (BlendMode::Darken, true);
        let path = PathData::single(SubPath::polyline(&[Point::new(10.0, 50.0), Point::new(90.0, 50.0)], false));
        let art = outlined_stroke(&mut d, &brushes, &path, FillRule::NonZero, &stroke).unwrap().unwrap();
        let mut blends = vec![];
        art.walk(&mut |n| blends.extend(n.appearance.fill().map(|f| f.blend)));
        assert_eq!((art.opacity, art.blend, blends), (0.5, BlendMode::Normal, vec![BlendMode::Darken, BlendMode::Normal]));
    }

    /// The outlined art of an overprinting stroke overprints paint by paint. The art of a stroke that knocks out, that
    /// has a blend mode, or whose overprint is simulated or on a print plate already, gets no overprint.
    #[test]
    fn the_outlined_marks_of_an_overprinting_stroke_overprint() {
        let square = |k: f32, side: f64| {
            let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, k)), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look))
        };
        let art = Node::group(NodeId(0), vec![square(1.0, 8.0), square(0.5, 4.0)]);
        let kind = BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() });
        let brushes = [Brush { name: "Marks".into(), kind }];
        let path = PathData::single(SubPath::polyline(&[Point::new(10.0, 50.0), Point::new(90.0, 50.0)], false));
        for (case, overprint, blend, darkened, plate, kept) in [
            ("overprints", true, BlendMode::Normal, false, false, true),
            ("knocks out", false, BlendMode::Normal, false, false, false),
            ("multiplies", true, BlendMode::Multiply, false, false, false),
            ("is darkened", true, BlendMode::Darken, true, false, false),
            ("is on a plate", true, BlendMode::Normal, false, true, false),
        ] {
            let mut d = Document::new(100.0, 100.0);
            d.brush_plate = plate.then(|| BrushPlate::new(|_| {}, None));
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
            stroke.brush = Some("Marks".into());
            (stroke.overprint, stroke.blend, stroke.darkened) = (overprint, blend, darkened);
            let art = outlined_stroke(&mut d, &brushes, &path, FillRule::NonZero, &stroke).unwrap().unwrap();
            let mut marks = vec![];
            art.walk(&mut |n| marks.extend(n.appearance.fill().map(|f| f.overprint)));
            assert_eq!(marks, [kept; 2], "a stroke that {case}");
        }
    }

    #[test]
    fn the_outlined_marks_inside_a_multiply_group_keep_their_overprint_settings() {
        let square = |k: f32, side: f64| {
            let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, k)), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look))
        };
        let mut multiply = Node::group(NodeId(0), vec![square(0.5, 6.0), square(0.25, 4.0)]);
        multiply.blend = BlendMode::Multiply;
        let art = Node::group(NodeId(0), vec![square(1.0, 8.0), Arc::new(multiply)]);
        let kind = BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() });
        let brushes = [Brush { name: "Marks".into(), kind }];
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        (stroke.brush, stroke.overprint) = (Some("Marks".into()), true);
        let path = PathData::single(SubPath::polyline(&[Point::new(10.0, 50.0), Point::new(90.0, 50.0)], false));
        let art = outlined_stroke(&mut Document::new(100.0, 100.0), &brushes, &path, FillRule::NonZero, &stroke).unwrap().unwrap();
        let mut marks = vec![];
        art.walk(&mut |n| marks.extend(n.appearance.fill().map(|f| f.overprint)));
        assert_eq!(marks, [true, false, false]);
    }

    /// The effects of a fill or stroke with a blend mode are split before a shadow or glow that follows an effect
    /// that changes pixels. Transform effects and hidden effects stay with the effects before them.
    #[test]
    fn effects_are_split_before_a_shadow_or_glow_of_an_image() {
        /// How many effects each list has, and whether it makes an image.
        type Lists = &'static [(usize, bool)];
        let effect = |id: &str, visible| Effect { id: id.into(), params: serde_json::json!({}), visible };
        let shadow = || effect("stylize.dropShadow", true);
        let glow = || effect("stylize.outerGlow", true);
        let blur = || effect("blur.gaussian", true);
        let transform = || effect("distort.transform", true);
        let hidden = || effect("stylize.dropShadow", false);
        let cases: [(&str, Vec<Effect>, Lists); _] = [
            ("no effect", vec![], &[]),
            ("two without an image", vec![shadow(), glow()], &[(2, false)]),
            ("a shadow before a blur", vec![shadow(), blur()], &[(2, true)]),
            ("a blur before a shadow", vec![blur(), shadow()], &[(1, true), (1, false)]),
            ("a Transform after a blur", vec![blur(), transform(), glow()], &[(2, true), (1, false)]),
            ("a hidden shadow after a blur", vec![blur(), hidden(), blur()], &[(3, true)]),
            ("two images", vec![shadow(), blur(), shadow(), blur()], &[(2, true), (2, true)]),
        ];
        for (case, effects, want) in cases {
            let lists = effect_lists(effects.clone());
            let got: Vec<(usize, bool)> = lists.iter().map(|(list, image)| (list.len(), *image)).collect();
            assert_eq!(got, want, "{case}");
            let kept: Vec<Effect> = lists.into_iter().flat_map(|(list, _)| list).collect();
            assert_eq!(kept, effects, "{case}: the order stays");
        }
    }

    /// The outlined art of a stroke with an opacity or blend mode isolates its blending where the canvas draws the
    /// stroke apart from the art below: unless its marks overprint and have no blend mode, or a stroke that
    /// overprints is simulated or on a print plate. The blend mode is that of the mark, or that of its fill.
    #[test]
    fn the_outlined_marks_of_a_translucent_stroke_blend_inside_it_only() {
        use BlendMode::{Darken, Multiply, Normal};
        let path = PathData::single(SubPath::polyline(&[Point::new(10.0, 50.0), Point::new(90.0, 50.0)], false));
        for (case, mark, (opacity, blend), overprint, darkened, plate, isolates) in [
            ("has marks with a mode", Multiply, (0.5, Normal), true, false, false, true),
            ("knocks out with such marks", Multiply, (0.5, Normal), false, false, false, true),
            ("has a mode, as its marks do", Multiply, (1.0, Multiply), false, false, false, true),
            ("is opaque", Multiply, (1.0, Normal), true, false, false, false),
            ("overprints", Normal, (0.5, Normal), true, false, false, false),
            ("knocks out", Normal, (0.5, Normal), false, false, false, true),
            ("is darkened", Multiply, (0.5, Darken), true, true, false, false),
            ("knocks out on a plate", Multiply, (0.5, Normal), false, false, true, true),
            ("overprints on a plate", Multiply, (0.5, Normal), true, false, true, false),
        ] {
            for on_fill in [false, true] {
                let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), Paint::None, 0.0);
                let mut art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0)), look);
                if on_fill {
                    art.appearance.fill_mut().unwrap().blend = mark;
                } else {
                    art.blend = mark;
                }
                let kind = BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() });
                let brushes = [Brush { name: "Mark".into(), kind }];
                let mut d = Document::new(100.0, 100.0);
                d.brush_plate = plate.then(|| BrushPlate::new(|_| {}, None));
                let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
                stroke.brush = Some("Mark".into());
                (stroke.opacity, stroke.blend) = (opacity, blend);
                (stroke.overprint, stroke.darkened) = (overprint, darkened);

                let art = outlined_stroke(&mut d, &brushes, &path, FillRule::NonZero, &stroke).unwrap().unwrap();

                assert_eq!((art.opacity, art.isolate), (opacity, isolates), "a stroke that {case}, mode on the fill: {on_fill}");
            }
        }
    }

    /// Type with an ink and a white in the art of a stroke whose overprint is simulated becomes outlines. Each paint of
    /// them has its own blend mode, so the ink darkens what is below it and the white covers it. Type in inks alone
    /// stays live and darkens as one picture.
    #[test]
    fn type_with_a_white_in_the_marks_of_a_darkened_stroke_is_outlined() {
        let [cyan, black, white] = [[1.0, 0.0], [0.0, 1.0], [0.0, 0.0]].map(|[c, k]| Paint::solid(Color::cmyk(c, 0.0, 0.0, k)));
        let darkened = |second: &Paint| {
            let style = |fill: &Paint| CharStyle { fill: fill.clone(), ..Default::default() };
            let mut text = TextObject::point(Point::new(0.0, 10.0), "H", style(&cyan));
            text.runs.push(TextRun::new("H", style(second)));
            let letters = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
            let art = Node::group(NodeId(0), vec![Arc::new(letters)]);
            let kind = BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() });
            let brushes = [Brush { name: "Letters".into(), kind }];
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
            (stroke.brush, stroke.blend, stroke.darkened) = (Some("Letters".into()), BlendMode::Darken, true);
            // The first copy lies half the width of the two letters along the path.
            let path = PathData::single(SubPath::polyline(&[Point::new(10.0, 50.0), Point::new(90.0, 50.0)], false));
            outlined_stroke(&mut Document::new(100.0, 100.0), &brushes, &path, FillRule::NonZero, &stroke).unwrap().unwrap()
        };
        let (mut live, mut fills) = (0, vec![]);
        darkened(&white).walk(&mut |n| match &n.kind {
            NodeKind::Text(_) => live += 1,
            NodeKind::Path { .. } | NodeKind::Compound { .. } => fills.extend(n.appearance.fill().map(|f| (f.paint.clone(), f.blend))),
            _ => {}
        });
        let letters = [(cyan.clone(), BlendMode::Darken), (white.clone(), BlendMode::Normal)];
        assert!(!fills.is_empty() && fills.chunks(2).all(|pair| pair == letters), "{fills:?}");
        assert_eq!(live, 0, "no type stays live");

        let mut blends = vec![];
        darkened(&black).walk(&mut |n| blends.extend(matches!(n.kind, NodeKind::Text(_)).then_some(n.blend)));
        assert!(!blends.is_empty() && blends.iter().all(|blend| *blend == BlendMode::Darken), "{blends:?}");
    }

    /// Type whose paints darken one by one becomes outlines until these hold as many objects and points as the limit
    /// allows. The type after that stays live.
    #[test]
    fn type_past_the_limit_on_outlines_stays_live() {
        let letter = |x: f64| {
            let style = CharStyle { outlines_darken: true, ..Default::default() };
            Arc::new(Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 10.0), "H", style)))))
        };
        for (limit, live) in [(0, [true, true]), (1, [false, true]), (MAX_TILE_WORK, [false, false])] {
            let (mut art, mut left) = (Node::group(NodeId(0), vec![letter(0.0), letter(20.0)]), limit);
            outline_darkened_type(&Document::new(100.0, 100.0), &mut art, &mut left);
            let is_type: Vec<bool> = art.children().unwrap().iter().map(|n| matches!(n.kind, NodeKind::Text(_))).collect();
            assert_eq!(is_type, live, "room for {limit} objects and points");
            assert_eq!(left == 0, limit < 2, "room for {limit} objects and points leaves {left}");
        }
    }

    /// On a print plate, the brushed strokes that one run of the flattener outlines share the limit on what
    /// the live art of their brushes makes. Strokes outlined apart have a limit each.
    #[test]
    fn brushed_strokes_of_one_run_share_a_limit() {
        let mut d = Document::new(100.0, 100.0);
        d.brush_plate = Some(BrushPlate::new(|_| {}, None));
        let square = |x: f64| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 0.0, x + 4.0, 4.0)), look)
        };
        // Its effect makes the baker draw the steps of the blend.
        let mut key = square(0.0);
        key.appearance.effects = vec![Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 1.0}), visible: true }];
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
        let art = Node::new(NodeId(0), NodeKind::Blend { children: vec![Arc::new(key), Arc::new(square(20.0))], spec: Box::new(spec) });
        let kind = BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() });
        let brushes = [Brush { name: "Blends".into(), kind }];
        let mut style = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        style.brush = Some("Blends".into());
        // How many blends stay live in the art of a stroke at each of `heights`, with room for `room` objects.
        let mut live = |room: usize, heights: &[f64]| -> Vec<usize> {
            let mut left = |y: &f64| {
                let path = PathData::new(vec![SubPath::polyline(&[(10.0, *y).into(), (90.0, *y).into()], false)]);
                let art = outlined_stroke(&mut d, &brushes, &path, FillRule::NonZero, &style).unwrap().unwrap();
                let mut blends = 0;
                art.walk(&mut |n| blends += usize::from(matches!(n.kind, NodeKind::Blend { .. })));
                blends
            };
            with_repeater_allowance(room, || heights.iter().map(&mut left).collect())
        };
        // Just enough for one stroke.
        let room = (0..1000).find(|room| live(*room, &[20.0]) == [0]).unwrap();
        assert!(room > 0, "the blends need room");
        assert_eq!(live(room, &[20.0, 60.0]), [0, 0], "apart");
        let run = OneBrushLimit::hold();
        drop(OneBrushLimit::hold());
        let shared = live(room, &[20.0, 60.0, 20.0]);
        drop(run);
        assert!(shared[0] == 0 && shared[1] > 0 && shared[2] == 0, "in one run, the first stroke drawn again: {shared:?}");
        assert_eq!(live(room, &[60.0]), [0], "the next run");
    }
}
