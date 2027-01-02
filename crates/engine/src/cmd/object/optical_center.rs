use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft_geom::kurbo::{ParamCurve, ParamCurveDeriv};
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Vec2};
use vectorcraft_brush::{Brush, BrushKind, BrushLookup};
use vectorcraft_color::{GradientKind, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeKind, StrokeLayer, TextObject};
use vectorcraft_render::effects;

/// The enclosed area and its center for painted vector artwork and outlined text. Unsupported
/// silhouettes fall back to the alignment bounds in the caller. Reuse `brushes` across the
/// objects measured in one command.
pub(super) fn of(doc: &Document, node: &Node, preview: bool, brushes: &BrushCoverage) -> Option<(Point, f64)> {
    if preview && effects::preview::draws_geometry(&doc.symbol_boxes(), node) {
        return None;
    }
    let mut outlines = Outlines::new(brushes);
    let (inherited, contents_visible) = ancestor_paint(doc, node, brushes)?;
    collect(doc, node, inherited, contents_visible, &mut outlines)?;
    let mut shapes = outlines.shapes;
    let bounds = shapes.iter().filter_map(|(path, _)| path.bounds()).reduce(|a, b| a.union(b))?;
    let origin = bounds.center();
    for (path, _) in &mut shapes {
        path.transform(Affine::translate(-origin.to_vec2()));
    }
    let outline = match shapes.as_slice() {
        [(path, rule)] => craft_pathops::try_normalize(path, *rule).ok()?,
        _ => {
            let fills: Vec<_> = shapes.iter().map(|(path, rule)| (path, *rule)).collect();
            craft_pathops::try_unite_all(&fills).ok()?
        }
    };
    let (area, moment) = moments(&outline);
    let minimum = 64.0 * f64::EPSILON * bounds.area();
    if !area.is_finite() || area.abs() <= minimum {
        return None;
    }
    let center = origin + moment / area;
    center.is_finite().then_some((center, area.abs()))
}

/// Coincident members with the same fill rule enter the union once. Keep first-seen order
/// and check equality on hash collisions.
struct Outlines<'a> {
    shapes: Vec<(PathData, FillRule)>,
    indices: HashMap<(FillRule, u64), Vec<usize>>,
    brushes: &'a BrushCoverage,
}

impl<'a> Outlines<'a> {
    fn new(brushes: &'a BrushCoverage) -> Self {
        Self { shapes: Vec::new(), indices: HashMap::new(), brushes }
    }

    fn insert(&mut self, path: PathData, rule: FillRule) {
        if path.is_empty() {
            return;
        }
        let indices = self.indices.entry((rule, outline_hash(&path))).or_default();
        if indices.iter().any(|&index| self.shapes[index].0 == path) {
            return;
        }
        indices.push(self.shapes.len());
        self.shapes.push((path, rule));
    }
}

fn outline_hash(path: &PathData) -> u64 {
    let mut hash = DefaultHasher::new();
    for subpath in &path.subpaths {
        subpath.closed.hash(&mut hash);
        subpath.anchors.len().hash(&mut hash);
        for anchor in &subpath.anchors {
            anchor.kind.hash(&mut hash);
            for point in [anchor.p, anchor.h_in, anchor.h_out] {
                // Path equality treats signed zeros as equal.
                for coord in [point.x, point.y] {
                    (if coord == 0.0 { 0 } else { coord.to_bits() }).hash(&mut hash);
                }
            }
        }
    }
    hash.finish()
}

/// Fill covers open subpaths too, so it takes precedence over stroke for enclosed area.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Coverage {
    None,
    Stroke,
    Fill,
}

/// The pattern tiles around the art that is looked at.
#[derive(Clone, Copy)]
struct Tiles<'a> {
    depth: u32,
    /// Whether each pattern looked at so far draws, by its name, the tiles around it and `tiles_bend`.
    draws: &'a RefCell<HashMap<(String, u32, u32), bool>>,
    brushes: &'a BrushLookup,
    /// Whether an effect, a brush or an envelope around the art can give it another shape.
    reshaped: bool,
    /// How many patterns deep in one another the envelopes around the art bend the tiles that fill
    /// it: one for each with Distort Pattern Fills on. Other tiles keep their shape.
    tiles_bend: u32,
}

fn paint_can_draw(doc: &Document, paint: &Paint, tiles: Tiles) -> bool {
    match paint {
        Paint::None => false,
        Paint::Solid { .. } => true,
        Paint::Pattern { pattern, xf } => doc.pattern(pattern).is_none_or(|tile| {
            if !xf.inverse().is_finite() {
                return false;
            }
            let key = (pattern.clone(), tiles.depth, tiles.tiles_bend);
            if let Some(&draws) = tiles.draws.borrow().get(&key) {
                return draws;
            }
            let inner = Tiles { depth: tiles.depth + 1, reshaped: tiles.tiles_bend > 0, tiles_bend: tiles.tiles_bend.saturating_sub(1), ..tiles };
            let draws = if tiles.depth >= vectorcraft_doc::pattern::MAX_TILE_DEPTH {
                tile.stand_in_draws(&|st| tiles.brushes.stroke(doc, st).is_some())
            } else {
                tile.art.iter().filter(|node| node.visible).any(|node| brush_art_can_draw(doc, node, BrushPlacement::Stamped, 0, inner))
            };
            tiles.draws.borrow_mut().insert(key, draws);
            draws
        }),
        Paint::Gradient(g) => {
            if g.gradient.kind == GradientKind::Freeform {
                if let Some(f) = g.freeform.as_ref().filter(|f| !f.points.is_empty()) {
                    return f.points.iter().any(|p| p.opacity > 0.0);
                }
                // Automatic points sample opaque black when the gradient has no stops.
                if g.gradient.stops.is_empty() {
                    return true;
                }
            }
            g.gradient.stops.iter().any(|s| s.opacity > 0.0)
        }
    }
}

fn visible_paints(appearance: &Appearance) -> impl Iterator<Item = &AppearanceItem> {
    appearance.items.iter().filter(|item| item.opacity() > 0.0 && effects::paints(item))
}

fn coverage(doc: &Document, node: &Node, brushes: &BrushCoverage, inherited: Coverage) -> Coverage {
    if inherited == Coverage::Fill {
        return inherited;
    }
    let mut coverage = inherited;
    for item in visible_paints(&node.appearance).filter(|item| paint_can_draw(doc, item.paint(), brushes.page())) {
        match item {
            AppearanceItem::Fill(_) => return Coverage::Fill,
            AppearanceItem::Stroke(stroke) if stroke.brush.is_none() => coverage = Coverage::Stroke,
            AppearanceItem::Stroke(_) => {}
        }
    }
    // Defer loading the brush library until the outline needs coverage from a brushed stroke.
    if coverage == Coverage::None
        && visible_paints(&node.appearance)
            .any(|item| matches!(item, AppearanceItem::Stroke(stroke) if stroke.brush.is_some() && brush_draws(doc, node, stroke, brushes)))
    {
        return Coverage::Stroke;
    }
    coverage
}

/// One command's resolved brushes, the coverage of each custom brush's artwork and the patterns
/// that draw.
#[derive(Default)]
pub(super) struct BrushCoverage {
    lookup: BrushLookup,
    // The lookup retains each resolved allocation for the life of the cache, including mounted brushes.
    art: RefCell<HashMap<*const Brush, BrushArtCoverage>>,
    patterns: RefCell<HashMap<(String, u32, u32), bool>>,
}

impl BrushCoverage {
    /// Art outside any pattern's tile.
    fn page(&self) -> Tiles<'_> {
        Tiles { depth: 0, draws: &self.patterns, brushes: &self.lookup, reshaped: false, tiles_bend: 0 }
    }
}

#[derive(Clone, Copy, Default)]
struct BrushArtCoverage {
    body: bool,
    outer_corner: bool,
    inner_corner: bool,
    // The width a scatter brush spaces its copies by.
    scatter_width: f64,
}

fn brush_draws(doc: &Document, node: &Node, stroke: &StrokeLayer, brushes: &BrushCoverage) -> bool {
    let brush = brushes.lookup.stroke(doc, stroke);
    #[cfg(test)]
    tests::record_brush(brush.as_ref());
    match brush.as_ref() {
        // An unresolved name renders as a plain stroke. These two brush kinds copy its paint.
        None => paint_can_draw(doc, &stroke.paint, brushes.page()),
        Some(brush) if matches!(brush.kind, BrushKind::Calligraphic(_) | BrushKind::Bristle(_)) => paint_can_draw(doc, &stroke.paint, brushes.page()),
        Some(brush) => {
            let art =
                *brushes.art.borrow_mut().entry(Arc::as_ptr(brush)).or_insert_with(|| brush_definition_coverage(doc, &brush.kind, brushes.page()));
            if matches!(brush.kind, BrushKind::Scatter(_)) {
                return art.body && scatter_places_copy(doc, node, brush, art.scatter_width, stroke);
            }
            art.body || ((art.outer_corner || art.inner_corner) && pattern_corners_draw(doc, node, art))
        }
    }
}

/// Can `stroke` of `node` draw the art of `brush`? Only a scatter brush without room for its first copy on a path in
/// the layers of `doc` cannot. The brush counts as having room where the path can become longer: with a visible effect
/// on the object, the stroke or a group or layer around them, in an object of another kind such as an envelope, and
/// outside the layers, where an instance or an effect can enlarge the art of a symbol or of an opacity mask. It also does
/// on a stroke that follows the path that it has in a placed document (`mounted_stroke_path`).
pub(in crate::cmd) fn can_draw_brush_art(doc: &Document, node: &Node, brush: &Brush, stroke: &StrokeLayer) -> bool {
    let BrushKind::Scatter(scatter) = &brush.kind else { return true };
    if node.extras().mounted_stroke_path.is_some() {
        return true;
    }
    let Some(mut ids) = doc.ancestry(node.id) else { return true };
    ids.pop();
    let in_groups = ids.iter().all(|id| doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })));
    let width = || vectorcraft_brush::scatter_art_width_in(doc, scatter);
    !in_groups || width().is_some_and(|width| scatter_places_copy(doc, node, brush, width, stroke))
}

/// Checks the path length only if the object, the brushed stroke, and all enclosing groups and
/// layers are free of visible effects. A compound path of plain paths counts each contour, hidden
/// members included, as its strokes follow them all ([`Node::stroke_path`]). All other cases count as
/// placing a copy.
fn scatter_places_copy(doc: &Document, node: &Node, brush: &Brush, art_width: f64, stroke: &StrokeLayer) -> bool {
    let contours: Vec<&PathData> = match &node.kind {
        NodeKind::Path { path, .. } => vec![path],
        NodeKind::Compound { children, .. } => {
            let paths: Option<Vec<_>> = children.iter().map(|member| plain_contour(member)).collect();
            let Some(paths) = paths else { return true };
            paths
        }
        _ => return true,
    };
    let mut effects = node.appearance.effects.iter().chain(&stroke.effects);
    effects.any(|effect| effect.visible)
        || ancestor_has_visible_effects(doc, node).unwrap_or_default()
        || contours.iter().any(|path| vectorcraft_brush::scatter_places_copy(brush, art_width, &path.to_bezpath(), stroke))
}

/// The path of `member` of a compound path, unless a visible effect of its own can change it.
fn plain_contour(member: &Node) -> Option<&PathData> {
    let NodeKind::Path { path, .. } = &member.kind else { return None };
    let appearance = &member.appearance;
    let mut effects = appearance.effects.iter().chain(appearance.items.iter().flat_map(AppearanceItem::effects));
    (!effects.any(|effect| effect.visible)).then_some(path)
}

fn ancestor_has_visible_effects(doc: &Document, node: &Node) -> Option<bool> {
    let path = doc.index_path(node.id)?;
    let (_, ancestors) = path.split_last()?;
    let mut children = doc.children(None)?;
    for &index in ancestors {
        let parent = children.get(index)?;
        let appearance = &parent.appearance;
        let mut effects = appearance.effects.iter().chain(appearance.items.iter().flat_map(AppearanceItem::effects));
        if matches!(parent.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && effects.any(|effect| effect.visible) {
            return Some(true);
        }
        children = parent.children()?;
    }
    Some(false)
}

fn pattern_corners_draw(doc: &Document, node: &Node, art: BrushArtCoverage) -> bool {
    let draws = |path: &PathData| {
        let (outer, inner) = vectorcraft_brush::closed_pattern_corners(&path.to_bezpath());
        (outer && art.outer_corner) || (inner && art.inner_corner)
    };
    match &node.kind {
        NodeKind::Path { path, .. } => draws(path),
        NodeKind::Group { .. } | NodeKind::Layer { .. } => effects::member_shapes(Some(doc), node).iter().any(|(path, _)| draws(path)),
        _ => crate::cmd::pathops::node_path(node).is_some_and(|(path, _)| draws(&path)),
    }
}

fn brush_definition_coverage(doc: &Document, kind: &BrushKind, page: Tiles) -> BrushArtCoverage {
    // Bending gives a straight line an area, and so can an effect of the object the brush draws.
    let page = Tiles { reshaped: true, ..page };
    let bent = |art: &Node| brush_art_can_draw(doc, art, BrushPlacement::Bent, 0, page);
    let stamped = |art: &Node| brush_art_can_draw(doc, art, BrushPlacement::Stamped, 0, page);
    match kind {
        BrushKind::Art(brush) => BrushArtCoverage { body: vectorcraft_brush::art_brush_placeable(brush) && bent(&brush.art), ..Default::default() },
        BrushKind::Scatter(brush) => {
            let width = vectorcraft_brush::scatter_art_width_in(doc, brush);
            BrushArtCoverage { body: width.is_some() && stamped(&brush.art), scatter_width: width.unwrap_or_default(), ..Default::default() }
        }
        BrushKind::Pattern(brush) => {
            if !vectorcraft_brush::pattern_side_placeable(brush) {
                return BrushArtCoverage::default();
            }
            let placeable = |outer| vectorcraft_brush::pattern_corner_placeable(brush, outer);
            let outer = brush.outer_corner.as_ref().filter(|_| placeable(true)).map(stamped);
            let inner = brush.inner_corner.as_ref().filter(|_| placeable(false)).map(stamped);
            BrushArtCoverage {
                body: bent(&brush.side),
                outer_corner: outer.unwrap_or(brush.outer_source.is_none() && inner == Some(true)),
                inner_corner: inner.unwrap_or(brush.inner_source.is_none() && outer == Some(true)),
                ..Default::default()
            }
        }
        BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => BrushArtCoverage::default(),
    }
}

#[derive(Clone, Copy)]
enum BrushPlacement {
    Bent,
    Stamped,
    // A failed effect can leave its source rows on the returned art. Inspect the result
    // for paint without trying to generate its art again.
    Evaluated,
}

/// Can any of `pieces`, the brush art of a path ([`vectorcraft_brush::node_pieces`]), draw? The pieces
/// of a stroke with an opacity or a blend mode of its own are in one group, which draws nothing at an
/// opacity of 0. They are looked at one by one: the renderer draws a hidden one too.
pub(in crate::cmd) fn brush_pieces_can_draw(doc: &Document, pieces: &[Node]) -> bool {
    let brushes = BrushCoverage::default();
    // An effect of the object the brush draws can give a line in the art an area.
    let page = Tiles { reshaped: true, ..brushes.page() };
    let draws = |piece: &Node| brush_art_can_draw(doc, piece, BrushPlacement::Stamped, 0, page);
    let grouped = |piece: &Node| piece.opacity < 1.0 || piece.blend != vectorcraft_color::BlendMode::Normal;
    pieces.iter().any(|piece| draws(piece) || (piece.opacity > 0.0 && grouped(piece) && piece.children().into_iter().flatten().any(|c| draws(c))))
}

/// Check for visible artwork without placing copies or bending paths. The renderer forces each
/// brush piece's root to draw and respects visibility when it draws the piece's children.
fn brush_art_can_draw(doc: &Document, node: &Node, placement: BrushPlacement, inline_depth: u32, tiles: Tiles) -> bool {
    #[cfg(test)]
    tests::record_art_visit();
    if node.opacity <= 0.0 || node.is_guide() {
        return false;
    }
    // Art brushes and pattern sides only retain paths and their containers when bent.
    if matches!(placement, BrushPlacement::Bent)
        && !matches!(node.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. })
    {
        return false;
    }
    let tiles = Tiles { reshaped: tiles.reshaped || node.appearance.effects.iter().any(|effect| effect.visible), ..tiles };
    let brushed = |stroke: &StrokeLayer| tiles.brushes.stroke(doc, stroke).is_some();
    let draws = |item: &AppearanceItem| {
        paint_can_draw(doc, item.paint(), tiles) && vectorcraft_doc::pattern::row_has_shape(node, item, tiles.reshaped, &brushed)
    };
    if visible_paints(&node.appearance).any(draws) {
        return true;
    }
    // These effects can paint the bounds of otherwise blank art.
    if (effects_paint_alone(node) || effects::has_crop_marks(node)) && node.visual_bounds().is_some() {
        return true;
    }
    if !matches!(placement, BrushPlacement::Evaluated)
        && generated_brush_art(doc, node).is_some_and(|art| brush_art_can_draw(doc, &art, BrushPlacement::Evaluated, inline_depth, tiles))
    {
        return true;
    }
    match &node.kind {
        NodeKind::Text(text) => {
            node.type_path_shape().is_some_and(|frame| brush_art_can_draw(doc, &frame, placement, inline_depth, tiles))
                || text.runs.iter().any(|run| character_can_draw(doc, &run.style, tiles))
                || brush_text_has_graphics(doc, text, inline_depth, tiles)
        }
        NodeKind::Image(_) | NodeKind::PlacedDocument(_) | NodeKind::SymbolInstance { .. } | NodeKind::Mesh(_) => true,
        NodeKind::Compound { .. } => false,
        kind => {
            // Envelopes and blends bend the art they hold.
            let bends = !matches!(kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
            let bends_tiles = matches!(kind, NodeKind::Envelope { options, .. } if options.patterns());
            // Tiles are drawn no deeper than the limit, so counting past it changes nothing.
            let tiles_bend = (tiles.tiles_bend + u32::from(bends_tiles)).min(vectorcraft_doc::pattern::MAX_TILE_DEPTH);
            let tiles = Tiles { reshaped: tiles.reshaped || bends, tiles_bend, ..tiles };
            node.children()
                .into_iter()
                .flatten()
                .filter(|child| child.visible)
                .any(|child| brush_art_can_draw(doc, child, placement, inline_depth, tiles))
        }
    }
}

/// Do the effects of `node`, or of a fill or stroke of it, leave pixels where the art they apply to
/// draws nothing: a white Rasterize background or an SVG filter that creates pixels
/// ([`effects::paints_without_input`], [`effects::item_paints_without_input`])?
fn effects_paint_alone(node: &Node) -> bool {
    let row = |item: &AppearanceItem| effects::draws_effects(node, item) && effects::item_paints_without_input(item);
    effects::paints_without_input(&node.appearance.effects) || node.appearance.items.iter().any(row)
}

/// These effects can supply their own paint even when the input has no paint rows. Only an
/// inverted halftone needs checking here, since ordinary halftone dots sample the input paint.
fn generated_brush_art(doc: &Document, node: &Node) -> Option<Node> {
    if effects::addons::halftone::Halftone::of(node).is_some_and(|ht| ht.invert)
        && let Some(dots) = vectorcraft_render::addons::halftone::art(doc, node)
    {
        return Some(dots);
    }
    if effects::has_painted_effects(node) {
        return effects::reshape(Some(doc), node, None);
    }
    None
}

/// A stamp's text may draw art independently of the character runs' fill and stroke.
fn brush_text_has_graphics(doc: &Document, text: &TextObject, inline_depth: u32, tiles: Tiles) -> bool {
    // Match the renderer's inline nesting limit. Resolving layout also drops missing, cyclic
    // and overflowed inline graphics before the symbol artwork is visited.
    const MAX_INLINE_DEPTH: u32 = 4;
    let text = doc.inline_resolved(text);
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
    let stamped = |art: &Node| brush_art_can_draw(doc, art, BrushPlacement::Stamped, inline_depth + 1, tiles);
    let color =
        layout.glyphs.iter().filter(|glyph| !glyph.off_path).any(|glyph| glyph.image.is_some() || glyph.colour.as_deref().is_some_and(stamped));
    if color || inline_depth >= MAX_INLINE_DEPTH || layout.inlines.is_empty() {
        return color;
    }
    let symbols = doc.symbol_boxes();
    layout.inlines.iter().any(|glyph| {
        text.runs
            .get(glyph.run)
            .and_then(|run| run.inline.as_ref())
            .and_then(|inline| symbols.symbol(&inline.symbol))
            .is_some_and(|symbol| stamped(&symbol.art))
    })
}

fn character_can_draw(doc: &Document, style: &vectorcraft_doc::CharStyle, tiles: Tiles) -> bool {
    paint_can_draw(doc, &style.fill, tiles) || (style.has_stroke() && paint_can_draw(doc, &style.stroke, tiles))
}

fn has_unsupported_silhouette(node: &Node) -> bool {
    node.extras().mask.as_ref().is_some_and(|mask| !mask.disabled) || node.extras().perspective.is_some()
}

/// Group and layer appearance covers member geometry independently of the member's own
/// appearance. A zero-opacity container suppresses its contents, while paint higher in the tree
/// can still cover their geometry. A clip, Pathfinder effect, active opacity mask or perspective
/// stops inherited paint at that ancestor. Paint deeper in the tree can still contribute.
fn ancestor_paint(doc: &Document, node: &Node, brushes: &BrushCoverage) -> Option<(Coverage, bool)> {
    let path = doc.index_path(node.id)?;
    let (_, ancestors) = path.split_last()?;
    let mut children = doc.children(None)?;
    let mut inherited = Coverage::None;
    let mut contents_visible = true;
    for &index in ancestors {
        let parent = children.get(index)?;
        if !parent.visible {
            return None;
        }
        contents_visible &= parent.opacity > 0.0;
        if !matches!(parent.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. })
            || effects::has_pathfinder(parent)
            || has_unsupported_silhouette(parent)
        {
            inherited = Coverage::None;
        } else if contents_visible {
            inherited = coverage(doc, parent, brushes, inherited);
        }
        children = parent.children()?;
    }
    Some((inherited, contents_visible))
}

fn collect(doc: &Document, node: &Node, inherited: Coverage, contents_visible: bool, outlines: &mut Outlines) -> Option<()> {
    if !node.visible || node.is_guide() {
        return Some(());
    }
    let draws_contents = contents_visible && node.opacity > 0.0;
    if !draws_contents && inherited == Coverage::None {
        return Some(());
    }
    if draws_contents && has_unsupported_silhouette(node) {
        return None;
    }
    let paint = if draws_contents { coverage(doc, node, outlines.brushes, inherited) } else { inherited };
    let (path, rule) = match &node.kind {
        NodeKind::Group { .. } if node.is_compound_shape() => {
            if paint == Coverage::None {
                return Some(());
            }
            let hook = |member: &Node| effects::outline_object(Some(doc), member);
            let area = effects::compound_shape_area(Some(doc), node, Some(&hook))?;
            (area, FillRule::NonZero)
        }
        NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => {
            return children.iter().try_for_each(|child| collect(doc, child, paint, draws_contents, outlines));
        }
        NodeKind::Text(text) => (painted_glyphs(doc, text, paint, outlines.brushes)?, FillRule::NonZero),
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            if paint == Coverage::None {
                return Some(());
            }
            let (mut path, rule) = crate::cmd::pathops::node_path(node)?;
            keep_enclosed(&mut path, paint);
            (path, rule)
        }
        _ if draws_contents => return None,
        _ => {
            // An ancestor can still paint this outline through a container at zero opacity.
            let container = Node::group(node.id, vec![Arc::new(node.clone())]);
            for (mut path, rule) in effects::member_shapes(Some(doc), &container) {
                keep_enclosed(&mut path, inherited);
                outlines.insert(path, rule);
            }
            return Some(());
        }
    };
    outlines.insert(path, rule);
    Some(())
}

fn keep_enclosed(path: &mut PathData, paint: Coverage) {
    if paint == Coverage::Stroke {
        path.subpaths.retain(|subpath| subpath.closed);
    }
}

/// Object or ancestor paint covers the entire outline. Character paint is local to its run. `None` when
/// the text shows an inline graphic, an image glyph or a color glyph, which draw without a painted run too.
fn painted_glyphs(doc: &Document, text: &TextObject, paint: Coverage, brushes: &BrushCoverage) -> Option<PathData> {
    let text = doc.inline_resolved(text);
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
    let runs: Vec<_> =
        if paint == Coverage::None { text.runs.iter().map(|run| character_can_draw(doc, &run.style, brushes.page())).collect() } else { Vec::new() };
    let painted = |run| paint != Coverage::None || runs.get(run) == Some(&true);
    if layout.inlines.iter().any(|inline| layout.glyphs.get(inline.glyph).is_some_and(|glyph| !glyph.off_path)) {
        return None;
    }
    let mut outline = BezPath::new();
    for glyph in layout.glyphs.iter().chain(&layout.ruby).filter(|glyph| !glyph.off_path) {
        if glyph.image.is_some() || glyph.colour.is_some() {
            return None;
        }
        if painted(glyph.run) {
            outline.extend(glyph.outline.iter());
        }
    }
    Some(PathData::from_bezpath(&outline).transformed(text.xf))
}

/// Green's theorem gives the signed area and its first moments from the boundary. Five-point
/// Gauss–Legendre quadrature integrates the resulting polynomials exactly for cubic Béziers.
fn moments(path: &PathData) -> (f64, Vec2) {
    const SAMPLES: [(f64, f64); 5] = [
        (-0.906_179_845_938_664, 0.236_926_885_056_189),
        (-0.538_469_310_105_683, 0.478_628_670_499_366),
        (0.0, 0.568_888_888_888_889),
        (0.538_469_310_105_683, 0.478_628_670_499_366),
        (0.906_179_845_938_664, 0.236_926_885_056_189),
    ];
    let (mut area, mut moment) = (0.0, Vec2::ZERO);
    for segment in path.to_bezpath().segments() {
        let curve = segment.to_cubic();
        let derivative = curve.deriv();
        for (sample, weight) in SAMPLES {
            let t = (1.0 + sample) * 0.5;
            let p = curve.eval(t);
            let v = derivative.eval(t);
            area += weight * p.x * v.y * 0.5;
            moment += Vec2::new(p.x * p.x * v.y, -p.y * p.y * v.x) * (weight * 0.25);
        }
    }
    (area, moment)
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;
    use vectorcraft_color::{Color, Gradient, GradientPaint};
    use vectorcraft_doc::{Appearance, CharStyle, Effect, NodeId};

    type BrushLog = Vec<Option<Arc<Brush>>>;

    thread_local! {
        // Retain the brush allocations during the test so pointer equality detects reuse even
        // when consecutive lookups would otherwise allocate at the same address.
        static RESOLVED_BRUSHES: std::cell::RefCell<Option<BrushLog>> = const { std::cell::RefCell::new(None) };
    }

    thread_local! {
        static ART_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn record_art_visit() {
        ART_VISITS.set(ART_VISITS.get() + 1);
    }

    pub(super) fn record_brush(brush: Option<&Arc<Brush>>) {
        RESOLVED_BRUSHES.with_borrow_mut(|log| {
            if let Some(log) = log {
                log.push(brush.cloned());
            }
        });
    }

    fn transparent_paint() -> Paint {
        let mut gradient = Gradient::default();
        for stop in &mut gradient.stops {
            stop.opacity = 0.0;
        }
        Paint::Gradient(Box::new(GradientPaint::new(gradient)))
    }

    #[test]
    fn optical_center_skips_brush_lookup_when_paint_covers_the_outline() {
        let doc = Document::new(100.0, 100.0);
        let mut node = Node::group(NodeId(1), Vec::new());
        let black = Paint::solid(Color::BLACK);
        node.appearance = Appearance::basic(black.clone(), transparent_paint(), 1.0).into();
        node.appearance.stroke_mut().unwrap().brush = Some("Tapered Stroke".into());
        let brushes = BrushCoverage::default();
        for _ in 0..2 {
            RESOLVED_BRUSHES.set(Some(Vec::new()));
            let result = coverage(&doc, &node, &brushes, Coverage::None);
            let looked_up = RESOLVED_BRUSHES.take().unwrap();
            assert!(result == Coverage::Fill);
            assert!(looked_up.is_empty(), "a visible fill determines coverage in either paint order");
            node.appearance.items.reverse();
        }

        node.appearance.fill_mut().unwrap().opacity = 0.0;
        node.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(black, 1.0)));
        RESOLVED_BRUSHES.set(Some(Vec::new()));
        let result = coverage(&doc, &node, &brushes, Coverage::None);
        let looked_up = RESOLVED_BRUSHES.take().unwrap();
        assert!(result == Coverage::Stroke);
        assert!(looked_up.is_empty(), "a painted stroke determines coverage when the fill has zero opacity");

        node.appearance.items.pop();
        RESOLVED_BRUSHES.set(Some(Vec::new()));
        let result = coverage(&doc, &node, &brushes, Coverage::Stroke);
        let looked_up = RESOLVED_BRUSHES.take().unwrap();
        assert!(result == Coverage::Stroke);
        assert!(looked_up.is_empty(), "an inherited stroke provides the same coverage as a local brush");

        RESOLVED_BRUSHES.set(Some(Vec::new()));
        let result = coverage(&doc, &node, &brushes, Coverage::None);
        let looked_up = RESOLVED_BRUSHES.take().unwrap();
        assert!(result == Coverage::Stroke);
        assert!(matches!(looked_up.as_slice(), [Some(_)]), "the brush supplies coverage when paint alone cannot");
    }

    #[test]
    fn optical_center_reuses_brushes_within_each_command() {
        let mut s = crate::Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        s.prefs.align_optical_centers = true;
        let mut brushes = vectorcraft_brush::library(&s.doc().unwrap().doc);
        let mut empty = vectorcraft_brush::ArtBrush::default();
        empty.art.appearance = Appearance::default().into();
        brushes.push(Brush { name: "Unpainted art".into(), kind: BrushKind::Art(empty) });
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let tile = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let pattern =
            vectorcraft_brush::PatternBrush { side: tile.clone(), outer_corner: Some(tile.clone()), inner_corner: Some(tile), ..Default::default() };
        brushes.push(Brush { name: "Pattern tiles".into(), kind: BrushKind::Pattern(pattern) });
        vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &brushes);
        let transparent = transparent_paint();
        let mut ids = Vec::new();
        for (i, (brush, paint)) in [
            ("Tapered Stroke", transparent.clone()),
            ("Tapered Stroke", transparent.clone()),
            ("Tapered Stroke", transparent.clone()),
            ("Missing brush", transparent.clone()),
            ("Unpainted art", Paint::solid(Color::BLACK)),
            ("Pattern tiles", transparent.clone()),
            ("Pattern tiles", transparent.clone()),
            ("Unpainted art", transparent),
            ("Tapered Stroke", Paint::solid(Color::BLACK)),
        ]
        .into_iter()
        .enumerate()
        {
            let x = i * 100;
            let art = s.execute("path.create", &json!({"d": format!("M{x} 0 h60 l-60 90 Z")})).unwrap();
            let id = NodeId(art["id"].as_u64().unwrap());
            let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
            node.appearance.set_fill(Paint::None);
            node.appearance.set_stroke(paint);
            let stroke = node.appearance.stroke_mut().unwrap();
            stroke.width = 1.0;
            stroke.brush = Some(brush.into());
            ids.push(id.0);
        }
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("select.key", &json!({"id": ids[2]})).unwrap();
        for (command, params) in
            [("object.align", json!({"horizontal": "center", "to": "key"})), ("object.distribute", json!({"horizontal": "center", "spacing": 100}))]
        {
            RESOLVED_BRUSHES.set(Some(Vec::new()));
            ART_VISITS.set(0);
            let result = s.execute(command, &params);
            let looked_up = RESOLVED_BRUSHES.take().unwrap();
            result.unwrap();
            assert_eq!(looked_up.iter().filter(|brush| brush.is_none()).count(), 1, "{command}: the unresolved brush falls back");
            let resolved: Vec<_> = looked_up.into_iter().flatten().collect();
            for (name, count) in [("Tapered Stroke", 4), ("Unpainted art", 2), ("Pattern tiles", 2)] {
                let mut matching = resolved.iter().filter(|brush| brush.name == name);
                let first = matching.next().unwrap();
                assert_eq!(matching.filter(|brush| Arc::ptr_eq(brush, first)).count() + 1, count, "{command}: reuses {name}");
            }
            // The pattern brush visits its side, outer corner, and inner corner roots once each.
            assert_eq!(ART_VISITS.get(), 5, "{command}: visits each brush's art once, including unpainted art");
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }

    /// Brush art that paints nothing itself draws when its effects leave pixels: those of a path or a
    /// group, and those of a stroke of no weight on it. Create Clipping Mask empties the white image
    /// of the stroke, whose outline has no area, and an SVG filter that only moves what it is given
    /// has nothing to move.
    #[test]
    fn brush_art_without_paint_draws_when_its_effects_leave_pixels() {
        let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        let image = |background: &str, mask: bool| effect(effects::RASTERIZE, json!({"background": background, "clippingMask": mask}));
        let filter = |primitive: &str| effect(effects::SVG_FILTER, json!({"xml": format!(r#"<filter id="f">{primitive}</filter>"#)}));
        let white_under = |count: usize| -> Vec<Effect> {
            std::iter::once(image("white", false)).chain(std::iter::repeat_n(image("transparent", false), count)).collect()
        };
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let doc = Document::new(100.0, 100.0);
        for (case, stack, on_stroke, on_object) in [
            ("a white image", vec![image("white", false)], true, true),
            ("a clear image", vec![image("transparent", false)], false, false),
            ("a masked white image", vec![image("white", true)], false, true),
            ("a flood", vec![filter("<feFlood/>")], true, true),
            ("an offset", vec![filter(r#"<feOffset dx="4"/>"#)], false, false),
            ("a white image under 15 clear ones", white_under(15), true, true),
            ("a white image under 16 clear ones", white_under(16), false, false),
        ] {
            for grouped in [false, true] {
                let art = |look: Appearance| {
                    if !grouped {
                        return Node::path(NodeId(0), path.clone(), look);
                    }
                    let unpainted = Appearance::basic(Paint::None, Paint::None, 0.0);
                    let mut group = Node::group(NodeId(0), vec![Arc::new(Node::path(NodeId(0), path.clone(), unpainted))]);
                    group.appearance = look.into();
                    group
                };
                let mut row = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
                row.stroke_mut().unwrap().effects = stack.clone();
                assert_eq!(brush_pieces_can_draw(&doc, &[art(row)]), on_stroke, "{case} on the stroke, grouped: {grouped}");
                let own = Appearance { effects: stack.clone(), ..Appearance::basic(Paint::None, Paint::None, 0.0) };
                assert_eq!(brush_pieces_can_draw(&doc, &[art(own)]), on_object, "{case} on the object, grouped: {grouped}");
            }
        }
    }

    /// Three objects in the tile of each of five patterns are filled with the next one, and nothing
    /// is painted in the last.
    #[test]
    fn optical_center_looks_at_the_art_of_a_nested_pattern_once() {
        let mut doc = Document::new(100.0, 100.0);
        let pattern = |level: u32| Paint::Pattern { pattern: level.to_string(), xf: Affine::IDENTITY };
        for level in 1..=5 {
            let fill = if level < 5 { pattern(level + 1) } else { Paint::None };
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let art = Arc::new(Node::path(NodeId(0), path, Appearance::basic(fill, Paint::None, 0.0)));
            doc.patterns.push(vectorcraft_doc::PatternDef::new(&level.to_string(), vec![art; 3]));
        }
        ART_VISITS.set(0);
        let brushes = BrushCoverage::default();
        assert!(!paint_can_draw(&doc, &pattern(1), brushes.page()));
        assert_eq!(ART_VISITS.get(), 12, "the three objects of the four patterns whose tiles are placed");
    }

    /// A tile painted with its own pattern draws gray where the tiles stop. Every edit refuses such a
    /// document ([`Document::too_deep`]), so the check is asked here directly.
    #[test]
    fn optical_center_counts_a_tile_painted_with_its_own_pattern() {
        let mut doc = Document::new(100.0, 100.0);
        let itself = Paint::Pattern { pattern: "Test tile".into(), xf: Affine::IDENTITY };
        for (fill, draws) in [(Paint::None, false), (itself.clone(), true)] {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
            let art = Arc::new(Node::path(NodeId(0), path, Appearance::basic(fill, Paint::None, 0.0)));
            doc.patterns = vec![vectorcraft_doc::PatternDef::new("Test tile", vec![art])];
            assert_eq!(doc.too_deep(None), draws);
            assert_eq!(paint_can_draw(&doc, &itself, BrushCoverage::default().page()), draws);
        }
    }

    /// A pattern nested too deep whose only art is a clear stroke draws gray when the stroke has a
    /// brush, and nothing when the document lacks that brush.
    #[test]
    fn optical_center_skips_a_missing_brush_in_a_pattern_nested_too_deep() {
        let mut doc = Document::new(100.0, 100.0);
        vectorcraft_brush::store(&mut doc, &[Brush { name: "Nib".into(), kind: BrushKind::Calligraphic(Default::default()) }]);
        let pattern = |level: u32| Paint::Pattern { pattern: level.to_string(), xf: Affine::IDENTITY };
        for (brush, draws) in [("Nib", true), ("Missing", false)] {
            doc.patterns.clear();
            for level in 1..=5 {
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
                let mut look = Appearance::basic(pattern(level + 1), Paint::None, 0.0);
                if level == 5 {
                    look = Appearance::basic(Paint::None, transparent_paint(), 1.0);
                    look.stroke_mut().unwrap().brush = Some(brush.into());
                }
                doc.patterns.push(vectorcraft_doc::PatternDef::new(&level.to_string(), vec![Arc::new(Node::path(NodeId(0), path, look))]));
            }
            assert_eq!(paint_can_draw(&doc, &pattern(1), BrushCoverage::default().page()), draws, "{brush}");
        }
    }

    /// In the tile of the fourth of four nested patterns, a solid fill counts only on a shape with an
    /// area, or on one that an effect can give an area. A stroke with a butt cap needs a line.
    #[test]
    fn optical_center_skips_art_without_a_shape_in_a_nested_pattern() {
        let black = || Paint::solid(Color::BLACK);
        let filled = Appearance::basic(black(), Paint::None, 0.0);
        let stroked = Appearance::basic(Paint::None, black(), 1.0);
        let mut reshaped = filled.clone();
        reshaped.effects.push(Effect { id: "distort.roughen".into(), params: Default::default(), visible: true });
        let mut unbrushed = stroked.clone();
        unbrushed.stroke_mut().unwrap().brush = Some("Missing".into());
        let shape = |svg: &str| PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
        let (line, point) = (shape("M0 0L10 0"), shape("M5 5L5 5"));
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let pattern = |level: u32| Paint::Pattern { pattern: level.to_string(), xf: Affine::IDENTITY };
        for (case, path, look, draws) in [
            ("an empty path with a fill", PathData::default(), &filled, false),
            ("an empty path with an effect", PathData::default(), &reshaped, false),
            ("a line with a fill", line.clone(), &filled, false),
            ("a line with a fill and an effect", line.clone(), &reshaped, true),
            ("a line with a stroke", line, &stroked, true),
            ("a point with a stroke", point.clone(), &stroked, false),
            ("a point with a stroke whose brush is missing", point, &unbrushed, false),
            ("a square with a fill", square.clone(), &filled, true),
        ] {
            for grouped in [false, true] {
                let mut doc = Document::new(100.0, 100.0);
                for level in 1..=4 {
                    let art = if level < 4 {
                        Node::path(NodeId(0), square.clone(), Appearance::basic(pattern(level + 1), Paint::None, 0.0))
                    } else if grouped {
                        Node::group(NodeId(0), vec![Arc::new(Node::path(NodeId(0), path.clone(), look.clone()))])
                    } else {
                        Node::path(NodeId(0), path.clone(), look.clone())
                    };
                    doc.patterns.push(vectorcraft_doc::PatternDef::new(&level.to_string(), vec![Arc::new(art)]));
                }
                assert_eq!(paint_can_draw(&doc, &pattern(1), BrushCoverage::default().page()), draws, "{case}, in a group: {grouped}");
            }
        }
    }

    /// An envelope bends a straight line into a shape with an area, so its fill counts. In the tiles
    /// of patterns inside envelopes it counts as many patterns deep as there are envelopes that
    /// distort pattern fills. An empty path stays empty.
    #[test]
    fn optical_center_counts_the_fill_of_a_line_an_envelope_bends() {
        let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        let line = "M0 0L10 0";
        // How many patterns the path is in, and whether each envelope around them distorts pattern fills.
        for (svg, levels, envelopes, draws) in [
            (line, 0, &[false][..], true),
            (line, 1, &[false], false),
            (line, 1, &[true], true),
            (line, 2, &[true], false),
            (line, 2, &[true, false], false),
            (line, 2, &[true, true], true),
            ("", 0, &[true], false),
            ("", 1, &[true], false),
        ] {
            let path = PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
            let mut filled = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let mut doc = Document::new(100.0, 100.0);
            for level in 1..=levels {
                let name = format!("Flat {level}");
                doc.patterns.push(vectorcraft_doc::PatternDef::new(&name, vec![Arc::new(filled)]));
                let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
                filled = Node::path(NodeId(0), square, Appearance::basic(pattern(&name), Paint::None, 0.0));
            }
            for &distorted in envelopes {
                let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 60.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
                let options =
                    vectorcraft_doc::live::EnvelopeOptions { distort_appearance: distorted, distort_pattern_fills: distorted, ..Default::default() };
                let envelope = NodeKind::Envelope {
                    content: vec![Arc::new(filled)],
                    kind: Box::new(kind),
                    fidelity: 50.0,
                    editing: false,
                    options,
                    frame: Box::default(),
                };
                filled = Node::new(NodeId(0), envelope);
            }
            doc.patterns.push(vectorcraft_doc::PatternDef::new("Bent", vec![Arc::new(filled)]));
            let bent = paint_can_draw(&doc, &pattern("Bent"), BrushCoverage::default().page());
            assert_eq!(bent, draws, "{svg:?} in {levels} patterns, in envelopes that distort pattern fills: {envelopes:?}");
        }
    }

    #[test]
    fn optical_center_outlines_nested_painted_text_once() {
        let text = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "Bent", CharStyle::default())))));
        let mut inner = Node::group(NodeId(2), vec![text]);
        inner.appearance = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 1.0).into();
        let mut outer = Node::group(NodeId(3), vec![Arc::new(inner)]);
        outer.appearance = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 1.0).into();

        let doc = Document::new(100.0, 100.0);
        let brushes = BrushCoverage::default();
        let mut outlines = Outlines::new(&brushes);
        let before = vectorcraft_text::test_fonts::layouts_on_this_thread();
        collect(&doc, &outer, Coverage::None, true, &mut outlines).unwrap();
        let layouts = vectorcraft_text::test_fonts::layouts_on_this_thread() - before;
        assert_eq!(outlines.shapes.len(), 1, "the union receives the text once");
        assert_eq!(layouts, 1, "each text member needs one layout regardless of ancestor paint");
    }
}
