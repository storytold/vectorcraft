use std::collections::{BTreeSet, HashMap, HashSet};

use vectorcraft_doc::swatches::{node_paints, override_paints};

use super::{Affine, AppearanceItem, Arc, Document, Node, NodeKind, Rect, StrokeLayer, brush_fx, effects};

/// Most pixels from the origin that a shape handed to the rasterizer may reach, or a stroke be
/// wide. A document's art stays within 4 million points, 2.6 billion pixels at the closest zoom.
/// Geometry far beyond that (from a malformed file) makes vello_cpu panic on a worker thread or ask
/// for more memory than there is, either of which ends the app: it is left undrawn.
const MAX_DEVICE: f64 = 1e10;

/// Can a shape of `n` whose control points have the box `control` (`BezPath::control_box`) be
/// drawn through `view`: its control points (finite) within [`MAX_DEVICE`] pixels, and its visible
/// strokes no wider?
pub(crate) fn drawable(control: Rect, view: Affine, n: &Node) -> bool {
    let b = view.transform_rect_bbox(control);
    let scale = view.determinant().abs().sqrt();
    let widest = n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(st) = i { Some(st.width) } else { None }).fold(0.0, f64::max);
    device_bounds(b) && (widest * scale).is_finite() && widest * scale <= MAX_DEVICE
}

/// Whether a box can be handed to the rasterizer in device coordinates.
pub(crate) fn device_bounds(b: Rect) -> bool {
    [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite() && v.abs() <= MAX_DEVICE)
}

/// Exactly one visible painted item, a fill with its own Normal blend and full opacity (one
/// paint operation, so an object blend mode can be applied per draw).
pub(crate) fn single_plain_fill(n: &Node) -> bool {
    let mut painted = n.appearance.items.iter().filter(|i| match i {
        AppearanceItem::Fill(f) => f.visible && !f.paint.is_none(),
        AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0,
    });
    matches!((painted.next(), painted.next()), (Some(AppearanceItem::Fill(f)), None) if f.blend == vectorcraft_color::BlendMode::Normal && f.opacity >= 1.0 && !matches!(f.paint, vectorcraft_color::Paint::Pattern { .. }))
}

/// A knockout element whose opaque paint covers exactly its knockout shape. The caller limits
/// source-over substitution to binary coverage, retaining analytical AA's intermediate rounding.
pub(crate) fn opaque_knockout_fill(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
        && n.opacity >= 1.0
        && n.blend == vectorcraft_color::BlendMode::Normal
        && !n.isolate
        && n.extras().mask.is_none()
        && !crate::fx::has_fx(n)
        && !crate::fx::has_object_fx(n)
        && single_plain_fill(n)
        && n.appearance
            .items
            .iter()
            .any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && matches!(f.paint, vectorcraft_color::Paint::Solid { .. })))
}

/// Whether `n` draws no art of the document besides its own and that of its children: it has no
/// opacity mask, pattern or brush, no 3D effect with a symbol on its surfaces, and no plug-in
/// effect that paints its pieces (they can name patterns).
fn draws_own_art(n: &Node) -> bool {
    n.extras().mask.is_none()
        && n.appearance
            .items
            .iter()
            .all(|i| !matches!(i.paint(), vectorcraft_color::Paint::Pattern { .. }) && !matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()))
        && effects::graphic_symbols(n).is_empty()
        && !effects::has_painted_plugin_effect(n)
}

/// A path, compound path, image, mesh or type that draws no other art of the document
/// ([`draws_own_art`], for type also of its characters and its type path, without inline graphics),
/// so no knockout group is drawn in it.
pub(crate) fn plain_leaf(n: &Node) -> bool {
    let pattern = |p: &vectorcraft_color::Paint| matches!(p, vectorcraft_color::Paint::Pattern { .. });
    let leaf = match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_) => true,
        NodeKind::Text(t) => {
            t.runs.iter().all(|r| r.inline.is_none() && !pattern(&r.style.fill) && !pattern(&r.style.stroke))
                && n.type_path_shape().is_none_or(|p| draws_own_art(&p))
        }
        _ => false,
    };
    leaf && draws_own_art(n)
}

/// A plain leaf or a group that draws only plain leaves, checking just its immediate children.
pub(crate) fn draws_only_leaves(n: &Node) -> bool {
    plain_leaf(n) || matches!(&n.kind, NodeKind::Group { children, .. } if draws_own_art(n) && children.iter().all(|c| plain_leaf(c)))
}

/// Number of visible painted fill/stroke items (opacity folding is exact only for one). A dashed
/// stroke is one paint: its dashes are outlined into one path and filled once, so overlapping
/// dashes don't darken where they overlap. A dashed brush stroke draws its pieces one by one, so
/// it takes the layered path, with or without other paints.
pub(crate) fn painted_items(n: &Node) -> usize {
    n.appearance
        .items
        .iter()
        .filter(|i| match i {
            AppearanceItem::Fill(f) => f.visible && !f.paint.is_none() && matches!(f.paint, vectorcraft_color::Paint::Solid { .. }),
            AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0 && matches!(s.paint, vectorcraft_color::Paint::Solid { .. }),
        })
        .count()
        .max(if n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !matches!(f.paint, vectorcraft_color::Paint::Solid { .. } | vectorcraft_color::Paint::None)) || matches!(i, AppearanceItem::Stroke(s) if s.visible && (!matches!(s.paint, vectorcraft_color::Paint::Solid { .. } | vectorcraft_color::Paint::None) || (s.dash.is_some() && s.brush.is_some() && !s.paint.is_none())))) { 2 } else { 0 })
}

/// Whether `st` is one of `n`'s own strokes (the strokes of the brush art drawn for `n` are not).
pub(crate) fn owns_stroke(n: &Node, st: &StrokeLayer) -> bool {
    n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if std::ptr::eq(s, st)))
}

/// Symbol art `art` stained by instance `inst` ([`instance_art`]) and placed by `xf`, with
/// its strokes scaled by `stroke_scale`; `None` keeps their weights.
pub(crate) fn place(art: &Node, xf: Affine, stroke_scale: Option<f64>, inst: Option<&Node>) -> Arc<Node> {
    let mut placed = match inst {
        Some(i) => brush_fx::instance_art(art, i),
        None => art.clone(),
    };
    placed.transform(xf, vectorcraft_doc::Scaling { strokes: stroke_scale.is_some(), stroke_scale, ..Default::default() });
    Arc::new(placed)
}

/// Does `n` hold, in it or in the opacity masks of the objects in it, a symbol instance, type
/// with an inline graphic, an image, a placed document, or an object or a fill or stroke with a
/// visible raster effect?
pub(crate) fn depends_on_document(n: &Node) -> bool {
    let raster = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible && effects::is_raster(&e.id));
    let mut depends = false;
    n.walk(&mut |c| {
        depends |= match &c.kind {
            NodeKind::SymbolInstance { .. } | NodeKind::Image(_) | NodeKind::PlacedDocument(_) => true,
            NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()),
            _ => false,
        } || raster(&c.appearance.effects)
            || c.appearance.items.iter().any(|i| raster(i.effects()))
            || c.extras().mask.as_ref().is_some_and(|m| depends_on_document(&m.art));
    });
    depends
}

/// Does `n` hold type, in it or in the opacity masks of the objects in it?
pub(crate) fn holds_type(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= matches!(c.kind, NodeKind::Text(_)) || c.extras().mask.as_ref().is_some_and(|m| holds_type(&m.art)));
    holds
}

/// Does `n` hold a placed document, in it or in the opacity masks of the objects in it?
pub(crate) fn holds_placed_document(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| {
        holds |= matches!(c.kind, NodeKind::PlacedDocument(_)) || c.extras().mask.as_ref().is_some_and(|m| holds_placed_document(&m.art))
    });
    holds
}

/// Does `n` hold a visible Pathfinder operation or a compound shape? Its viewport bounds can include
/// unpainted result geometry that effect and export measurements omit.
pub(crate) fn holds_pathfinder(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= effects::has_pathfinder(c));
    holds
}

/// Is `n` a symbol instance, or does it hold one? Its cull bounds measure the instance by its
/// symbol's art.
pub(crate) fn holds_instance(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
    holds
}

/// Does `n` hold what a clipping path leaves out of its region and a drawing paints: a symbol instance,
/// or type with more than its letters ([`effects::paints_beside_letters`])?
pub(crate) fn holds_painted_parts(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds = holds || matches!(c.kind, NodeKind::SymbolInstance { .. }) || effects::paints_beside_letters(c));
    holds
}

/// Does `n` hold type that its effects or perspective draw as outlines ([`effects::outlines_type`])?
pub(crate) fn holds_outlined_type(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds = holds || matches!(c.kind, NodeKind::Text(_)) && effects::outlines_type(c));
    holds
}

/// Has `n` a visible Rasterize effect of its own on white? Guides draw without their effects.
pub(crate) fn rasterizes_on_white(n: &Node) -> bool {
    if n.is_guide() {
        return false;
    }
    makes_white_image(&n.appearance.effects)
}

/// Is there a visible Rasterize effect on white in `list`?
pub(crate) fn makes_white_image(list: &[vectorcraft_doc::Effect]) -> bool {
    let on_white = |e: &vectorcraft_doc::Effect| e.params.get("background").and_then(|b| b.as_str()).is_some_and(|b| b.eq_ignore_ascii_case("white"));
    list.iter().any(|e| e.visible && e.id == effects::RASTERIZE && on_white(e))
}

/// Does a fill or stroke of `n` draw with a visible Rasterize effect on white of its own? Guides draw
/// without their effects.
pub(crate) fn rasterizes_row_on_white(n: &Node) -> bool {
    !n.is_guide() && n.appearance.items.iter().any(|i| makes_white_image(i.effects()) && effects::draws(i))
}

/// Is an object in `n`, at any depth, drawn as an image on white ([`rasterizes_on_white`]), or a fill or
/// stroke of `n` or of such an object ([`rasterizes_row_on_white`])?
pub(crate) fn holds_white_image(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds = holds || (!std::ptr::eq(c, n) && rasterizes_on_white(c)) || rasterizes_row_on_white(c));
    holds
}

/// Can the raster effects around `n` have another outline than a clipping path's: with parts beside its
/// letters and paths ([`holds_painted_parts`]), or with images on white or in other places
/// ([`holds_white_image`], [`holds_outlined_type`])?
pub(crate) fn paints_past_clip(n: &Node) -> bool {
    holds_painted_parts(n) || holds_outlined_type(n) || holds_white_image(n)
}

/// Does `n` hold type, also in the art of the symbols that its instances show?
pub(crate) fn shows_type(symbols: &vectorcraft_doc::SymbolBoxes, n: &Node) -> bool {
    fn look(n: &Node, names: &mut Vec<String>) -> bool {
        let mut type_in = false;
        n.walk(&mut |c| match &c.kind {
            NodeKind::Text(_) => type_in = true,
            NodeKind::SymbolInstance { symbol, .. } => names.push(symbol.clone()),
            _ => {}
        });
        type_in
    }
    let mut names = vec![];
    if look(n, &mut names) {
        return true;
    }
    let mut seen = BTreeSet::new();
    while let Some(name) = names.pop() {
        let art = if seen.contains(&name) { None } else { symbols.symbol(&name).map(|s| &s.art) };
        if art.is_some_and(|art| look(art, &mut names)) {
            return true;
        }
        seen.insert(name);
    }
    false
}

/// Does `n` hold art that effect and export measurements measure otherwise than viewport bounds do: a
/// Pathfinder operation ([`holds_pathfinder`]), a symbol instance, a placed document or a Shaper group,
/// whose original shapes paint nothing?
pub(crate) fn holds_output_art(n: &Node) -> bool {
    holds_pathfinder(n) || holds_instance(n) || holds_placed_document(n) || holds_shaper(n)
}

/// Does `n` hold a Shaper group?
fn holds_shaper(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= c.extras().shaper.is_some());
    holds
}

/// Does `n` hold a brushed stroke, on an object or on the type path of type, or an object whose
/// live-effect plug-ins paint pieces, which can have one? Its viewport bounds leave the room the brush
/// definition asks for, and its hairlines ([`crate::Renderer`]) follow the strokes in the brush.
pub(crate) fn holds_brush(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds = holds || has_own_brush(c));
    holds
}

/// [`holds_brush`] of `n` alone, without the objects in it.
pub(crate) fn has_own_brush(n: &Node) -> bool {
    let brushed = |a: &vectorcraft_doc::Appearance| a.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()));
    brushed(&n.appearance) || matches!(&n.kind, NodeKind::Text(t) if t.type_path_appearance().is_some_and(brushed)) || effects::has_painted_effects(n)
}

/// Do the cull bounds of `n` measure symbol art: does it hold a symbol instance
/// ([`holds_instance`]), type with an inline graphic, whose art can hold type that paints past
/// the graphic, a 3D effect that maps symbols onto its faces ([`crate::live::mapped_symbols`]),
/// whose art can be all that the effect draws, or a Repeat whose number of copies depends on symbol
/// art ([`counts_masked_instance`])?
pub(crate) fn measures_symbol_art(n: &Node) -> bool {
    let mut measures = false;
    n.walk(&mut |c| {
        measures = measures
            || match &c.kind {
                NodeKind::SymbolInstance { .. } => true,
                NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()),
                _ => false,
            }
            || !crate::live::mapped_symbols(c).is_empty();
    });
    measures || counts_masked_instance(n, false, &mut HashSet::new())
}

/// Does a Repeat in `n` copy an object with an enabled opacity mask that holds a symbol instance? A Repeat
/// makes fewer copies when the art of that symbol makes many. `repeated` is whether `n` is in a Repeat, and
/// `seen` holds the mask art that is searched already.
fn counts_masked_instance(n: &Node, repeated: bool, seen: &mut HashSet<*const Node>) -> bool {
    if repeated
        && let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled)
        && seen.insert(Arc::as_ptr(&mask.art))
        && (holds_instance(&mask.art) || counts_masked_instance(&mask.art, true, seen))
    {
        return true;
    }
    let inside = repeated || matches!(n.kind, NodeKind::Repeat(_));
    n.children().into_iter().flatten().any(|c| counts_masked_instance(c, inside, seen))
}

/// Does `n` hold an object that is measured by art the document keeps elsewhere: symbol art
/// ([`measures_symbol_art`]), or a brushed stroke ([`holds_brush`]), whose brush art can show symbols?
pub(crate) fn holds_named_art(n: &Node) -> bool {
    measures_symbol_art(n) || holds_brush(n)
}

/// Is `a` left out of a frame `doc` draws with `opts`, before any culling: hidden, a template or
/// guide the view hides, a ruler guide (the canvas draws those), drawn hidden, or the instance its
/// symbol is being edited from?
pub(crate) fn left_out(opts: &crate::RenderOptions, doc: &vectorcraft_doc::Document, a: &Node) -> bool {
    copy_left_out(opts, a) || opts.hidden.contains(&a.id) || edited_instance(opts, doc, a.id)
}

/// [`left_out`] for `a` in a copy of a Repeat, whose ids are not those of the objects it copies.
pub(crate) fn copy_left_out(opts: &crate::RenderOptions, a: &Node) -> bool {
    !a.visible || a.is_ruler_guide() || crate::view_items::ViewItems::left_out(opts).hold(a)
}

/// Where an object is drawn, which decides what a frame leaves out of it ([`draws_symbol`]).
#[derive(Clone, Copy, PartialEq)]
enum DrawnIn {
    /// Its own place.
    Place,
    /// The copies of a Repeat.
    Copies,
    /// The steps of a blend with at least two keys, which can show its hidden keys and what is hidden
    /// in them.
    Steps,
}

/// Does `n`, when a frame `doc` draws with `opts` draws it, show the art of a symbol whose name `is`
/// accepts, as an instance or in type? What the frame leaves out in `n` ([`left_out`]) does not count,
/// with the exceptions of [`DrawnIn`]. Symbols in opacity masks do not count: a mask paints nothing
/// outside the object it masks.
pub(crate) fn draws_symbol(opts: &crate::RenderOptions, doc: &Document, n: &Node, is: &impl Fn(&str) -> bool) -> bool {
    draws_symbol_in(opts, doc, n, DrawnIn::Place, is)
}

/// [`draws_symbol`] for `n` drawn in `drawn`.
fn draws_symbol_in(opts: &crate::RenderOptions, doc: &Document, n: &Node, drawn: DrawnIn, is: &impl Fn(&str) -> bool) -> bool {
    let drawn = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => return is(symbol),
        NodeKind::Text(t) => return t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|g| is(&g.symbol)),
        NodeKind::Blend { children, .. } if children.len() > 1 => DrawnIn::Steps,
        NodeKind::Repeat(_) if drawn != DrawnIn::Steps => DrawnIn::Copies,
        _ => drawn,
    };
    let draws = |c: &Arc<Node>| {
        let out = match drawn {
            DrawnIn::Place => left_out(opts, doc, c),
            DrawnIn::Copies => copy_left_out(opts, c),
            DrawnIn::Steps => false,
        };
        !out && draws_symbol_in(opts, doc, c, drawn, is)
    };
    let mut found = n.children().into_iter().flatten().filter(|c| draws(c)).peekable();
    let NodeKind::Repeat(r) = &n.kind else { return found.peek().is_some() };
    if found.peek().is_none() {
        return false;
    }
    // A Template draws only the sources that share a name with an area. Each source is walked at most
    // once, up to the first match.
    let art: std::collections::HashSet<_> = r.drawn_art(Some(doc)).iter().map(Arc::as_ptr).collect();
    found.any(|c| art.contains(&Arc::as_ptr(c)))
}

/// Whether `n` can draw or knock out art, including paint and effects on a group itself. An Image Trace
/// object always can: its hidden source image shows in some of its views, and so can a guide, which draws in
/// the guide color. A path whose paint is missing or all at 0% opacity ([`effects::is_clear_path`]) counts in
/// a knockout group (`knockout`) only. Art at 0% opacity counts there unless its knockout shape follows its
/// opacity.
pub(crate) fn may_draw(n: &Node, knockout: bool, left_out: &impl Fn(&Node) -> bool) -> bool {
    let paints_nothing = || !n.is_guide() && effects::is_clear_path(n);
    let clear = n.opacity <= 0.0 && (!knockout || n.knockout_shape);
    if !n.visible || left_out(n) || clear || (!knockout && paints_nothing()) {
        return false;
    }
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        || crate::fx::has_object_fx(n)
        || effects::has_pathfinder(n)
        || n.is_compound_shape()
        || n.extras().shaper.is_some()
        || n.extras().trace.is_some()
    {
        return true;
    }
    members_may_draw(n, n.knocks_out(knockout), left_out)
}

/// Whether a group or layer's members or its clipping path's paint can draw.
pub(crate) fn members_may_draw(n: &Node, knockout: bool, left_out: &impl Fn(&Node) -> bool) -> bool {
    let clip = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| {
        if Some(i) == clip {
            let paint = c.clip_paint();
            [paint.background, paint.fill, paint.stroke].iter().flatten().any(|part| may_draw(part, knockout, left_out))
        } else {
            may_draw(c, knockout, left_out)
        }
    })
}

/// Symbol editing mode on screen: is `id` the instance editing was entered from, which is not drawn
/// (with its masks and effects), since the editing layer holds a copy of its art in its place?
fn edited_instance(opts: &crate::RenderOptions, doc: &vectorcraft_doc::Document, id: vectorcraft_doc::NodeId) -> bool {
    opts.isolated.is_some() && doc.symbol_edit.as_ref().is_some_and(|e| e.instance == Some(id))
}

/// Does [`crate::Renderer::bounds_of`] measure `n` by the 3D art the renderer draws and keeps for
/// it: a Revolve, Extrude & Bevel, Inflate or Rotate without Crop Marks or Vector Halftone, which
/// draw other art?
pub(crate) fn measures_three_d(n: &Node) -> bool {
    (effects::has_revolve(n) || effects::has_solid(n)) && !effects::has_crop_marks(n) && !effects::addons::halftone::has_halftone(n)
}

/// Does `n` hold type whose type path, drawn behind the characters, has a 3D effect that
/// [`measures_three_d`] would measure on a path?
pub(crate) fn holds_type_path_three_d(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= type_path_with_effects(c).is_some_and(|p| measures_three_d(&p)));
    holds
}

/// Does `n` have a visible 3D effect of its own, on the object or on one of its fills and strokes?
pub(crate) fn has_three_d(n: &Node) -> bool {
    effects::has_revolve(n) || effects::has_solid(n)
}

/// Is `n` type that draws a type path with a visible 3D effect, on the path or on one of its fills
/// and strokes ([`has_three_d`])? Reads the effects without building the path. Type in perspective
/// draws no type path.
pub(crate) fn type_path_has_three_d(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    let three_d = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible && effects::is_three_d(&e.id));
    n.extras().perspective.is_none()
        && t.type_path_appearance().is_some_and(|a| three_d(&a.effects) || a.items.iter().any(|i| i.visible() && three_d(i.effects())))
}

/// Is `n` drawn through art made from it and from the objects in it: art its effects make, or its
/// evaluation as a live object or by a Pathfinder effect, or a symbol's art that its paints change?
pub(crate) fn drawn_through_art(n: &Node) -> bool {
    crate::fx::has_object_fx(n) || vectorcraft_doc::live::is_drawn_live(n) || effects::has_pathfinder(n) || repaints_symbol(n)
}

/// Is `n` a symbol instance whose own paints, or the color a Repeater samples for it, change its
/// symbol's art?
pub(crate) fn repaints_symbol(n: &Node) -> bool {
    vectorcraft_doc::symbol_overrides::recolors_art(n)
}

/// The 3D effects that the art made from an object can hold ([`HeldThreeD::of`]). A symbol instance
/// that mixes its paints with those of its symbol
/// ([`vectorcraft_doc::symbol_overrides::mixes_paints`]) counts as one, and so does a blend whose
/// steps can stain an instance in part ([`vectorcraft_doc::symbol_overrides::blends_a_stain`]), and an
/// instance that changes the colors of overprinting art: their art too is made in its own colors and
/// separated afterward.
#[derive(Default)]
pub(crate) struct HeldThreeD {
    /// Whether the object, an object in it, or the type path of type in it has a 3D effect, or an
    /// instance, also as a step of a blend, mixes its paints with those of its symbol.
    effect: bool,
    /// The names of the symbols that instances and inline graphics in it show.
    symbols: Vec<String>,
    /// The names of the symbols whose art instances in it change the colors of ([`repaints_symbol`]).
    repainted: Vec<String>,
    /// The names of the patterns that the objects in it paint with.
    patterns: Vec<String>,
    /// Whether an envelope in it makes the tiles of pattern fills part of its art (Distort Pattern
    /// Fills).
    bends_tiles: bool,
}

impl HeldThreeD {
    pub(crate) fn of(n: &Node) -> Self {
        let mut held = Self::default();
        n.walk(&mut |c| {
            use vectorcraft_doc::symbol_overrides::{blends_a_stain, mixes_paints};
            held.effect = held.effect || has_three_d(c) || type_path_has_three_d(c) || mixes_paints(c) || blends_a_stain(c);
            match &c.kind {
                NodeKind::SymbolInstance { symbol, .. } => {
                    held.symbols.push(symbol.clone());
                    held.repainted.extend(repaints_symbol(c).then(|| symbol.clone()));
                }
                NodeKind::Text(t) => held.symbols.extend(t.runs.iter().filter_map(|r| Some(r.inline.as_ref()?.symbol.clone()))),
                NodeKind::Envelope { options, .. } => held.bends_tiles |= options.patterns(),
                _ => {}
            }
            held.patterns.extend(node_paints(c).chain(override_paints(c)).filter_map(|p| match p {
                vectorcraft_color::Paint::Pattern { pattern, .. } => Some(pattern.clone()),
                _ => None,
            }));
        });
        held
    }

    /// About how many bytes this takes.
    pub(crate) fn bytes(&self) -> usize {
        size_of::<Self>() + self.symbols.iter().chain(&self.repainted).chain(&self.patterns).map(|s| size_of::<String>() + s.len()).sum::<usize>()
    }

    /// Whether the document's symbols and patterns tell if an object in the art is drawn through 3D
    /// art.
    pub(crate) fn reads_definitions(&self) -> bool {
        !self.symbols.is_empty() || (self.bends_tiles && !self.patterns.is_empty())
    }

    /// Whether the art holds a 3D effect, when that does not depend on the document's symbols and
    /// patterns; `None` when [`ThreeDDefinitions::held_by`] tells.
    pub(crate) fn alone(&self) -> Option<bool> {
        if self.effect {
            return Some(true);
        }
        (!self.reads_definitions()).then_some(false)
    }
}

/// The symbols and patterns of a document whose art holds a 3D effect, by name.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct ThreeDDefinitions {
    /// The symbols whose art holds one, in it or in the symbols it shows.
    symbols: BTreeSet<String>,
    /// The patterns whose tiles hold one, in them, in the symbols they show or in the patterns they
    /// paint with.
    patterns: BTreeSet<String>,
    /// The symbols that paint with one of `patterns`, in their art or in the symbols it shows.
    painting: BTreeSet<String>,
    /// The symbols whose art overprints, and those that show it in other colors.
    recolored: vectorcraft_doc::overprint::RecoloredOverprints,
}

impl ThreeDDefinitions {
    pub(crate) fn of(doc: &Document) -> Self {
        // Drawing uses the first symbol or pattern of each name.
        let (mut seen_symbols, mut seen_patterns) = (BTreeSet::new(), BTreeSet::new());
        let symbols = doc.symbols.iter().filter(|s| seen_symbols.insert(s.name.as_str())).map(|s| (true, s.name.as_str(), HeldThreeD::of(&s.art)));
        let patterns = doc
            .patterns
            .iter()
            .filter(|p| seen_patterns.insert(p.name.as_str()))
            .flat_map(|p| p.art.iter().map(move |a| (false, p.name.as_str(), HeldThreeD::of(a))));
        let arts: Vec<(bool, &str, HeldThreeD)> = symbols.chain(patterns).collect();
        // The places in `arts` of the art that shows each symbol, and of the art that paints with each pattern.
        let (mut shown_in, mut painted_in) = (HashMap::<&str, Vec<usize>>::new(), HashMap::<&str, Vec<usize>>::new());
        for (i, (_, _, held)) in arts.iter().enumerate() {
            for (names, places) in [(&held.symbols, &mut shown_in), (&held.patterns, &mut painted_in)] {
                for name in names {
                    let places = places.entry(name).or_default();
                    if places.last() != Some(&i) {
                        places.push(i);
                    }
                }
            }
        }
        let recolored = vectorcraft_doc::overprint::RecoloredOverprints::of(doc.symbols.iter().map(|s| (s.name.as_str(), &*s.art)));
        let mut found = Self { recolored, ..Self::default() };
        // Art found to hold a 3D effect or, when the flag is set, to paint with a pattern that holds
        // one. What shows or paints with it is found next.
        let holds = |held: &HeldThreeD| held.effect || found.recolors_overprints(held);
        let mut next: Vec<(usize, bool)> = arts.iter().enumerate().filter(|(_, (_, _, held))| holds(held)).map(|(i, _)| (i, false)).collect();
        while let Some((i, paints)) = next.pop() {
            let (is_symbol, name, held) = &arts[i];
            if paints && (!is_symbol || held.bends_tiles) {
                next.push((i, false));
            }
            let (names, users) = match (is_symbol, paints) {
                (true, false) => (&mut found.symbols, &shown_in),
                (true, true) => (&mut found.painting, &shown_in),
                (false, false) => (&mut found.patterns, &painted_in),
                // Pushed above as a pattern that holds one.
                (false, true) => continue,
            };
            if names.insert((*name).to_string()) {
                next.extend(users.get(name).into_iter().flatten().map(|user| (*user, paints || !is_symbol)));
            }
        }
        found
    }

    /// Whether the art of the symbol named `name` holds a 3D effect.
    pub(crate) fn symbol(&self, name: &str) -> bool {
        self.symbols.contains(name)
    }

    /// Whether the art of the symbol named `name` overprints, in it or in the symbols it shows.
    pub(crate) fn overprints(&self, name: &str) -> bool {
        self.recolored.overprints(name)
    }

    /// Whether an object that holds `held` shows overprinting art that an instance recolors, in it or in the
    /// symbols it shows.
    pub(crate) fn shows_recolored_overprints(&self, held: &HeldThreeD) -> bool {
        self.recolors_overprints(held) || held.symbols.iter().any(|s| self.recolored.held_by(s))
    }

    /// Whether an instance in the art that `held` is of changes the colors of overprinting art.
    fn recolors_overprints(&self, held: &HeldThreeD) -> bool {
        held.repainted.iter().any(|s| self.overprints(s))
    }

    /// Whether the art made from an object that holds `held` holds a 3D effect: one of its own, of a
    /// symbol it shows, or of a pattern tile when an envelope in it makes tiles part of its art. An
    /// instance that changes the colors of overprinting art counts as one ([`HeldThreeD`]).
    pub(crate) fn held_by(&self, held: &HeldThreeD) -> bool {
        held.effect
            || self.recolors_overprints(held)
            || held.symbols.iter().any(|s| self.symbols.contains(s))
            || (held.bends_tiles && self.painted_in(held))
    }

    /// Whether `held` paints with a pattern whose tiles hold a 3D effect, in it or in the symbols it
    /// shows.
    fn painted_in(&self, held: &HeldThreeD) -> bool {
        held.patterns.iter().any(|p| self.patterns.contains(p)) || held.symbols.iter().any(|s| self.painting.contains(s))
    }
}

/// The type path `n` draws behind its characters, as a path ([`Node::type_path_shape`]), when
/// `n` is type whose type path has effects; `None` otherwise, without building its geometry.
fn type_path_with_effects(n: &Node) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let a = t.type_path_appearance()?;
    (!a.effects.is_empty() || a.items.iter().any(|i| !i.effects().is_empty())).then(|| n.type_path_shape()).flatten()
}

/// Does `n` hold an object that [`crate::Renderer::bounds_of`] measures by its 3D effect's art
/// ([`measures_three_d`])?
pub(crate) fn holds_measured_three_d(n: &Node) -> bool {
    measures_three_d(n) || n.children().is_some_and(|c| c.iter().any(|c| holds_measured_three_d(c)))
}

/// Does `n` hold an object with a visible plug-in effect ([`effects::has_plugin_effect`]), in it,
/// on the type path of type in it, or in the opacity masks of the objects in it?
pub(crate) fn holds_plugin_effect(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| {
        holds |= effects::has_plugin_effect(c)
            || type_path_with_effects(c).is_some_and(|p| effects::has_plugin_effect(&p))
            || c.extras().mask.as_ref().is_some_and(|m| holds_plugin_effect(&m.art));
    });
    holds
}

/// Does `doc` draw a plug-in effect, so that installing or removing a plug-in
/// ([`effects::plugin_revision`]) can change how it draws? It does when an object in its layers, in
/// the art of its symbols or patterns, or in the art of its brushes holds one ([`holds_plugin_effect`])
/// or holds a placed document ([`holds_placed_document`]), whose file's art can have one.
pub fn draws_plugin_effects(doc: &Document) -> bool {
    any_art(doc, |a| holds_plugin_effect(a) || holds_placed_document(a))
}

/// Does `doc` draw type, so that a change of the fonts or the hyphenation exceptions
/// ([`vectorcraft_text::layout_inputs`]) can change how it draws? It does when an object in its
/// layers, in the art of its symbols or patterns, or in the art of its brushes holds type
/// ([`holds_type`]) or holds a placed document, whose file's art can hold type.
pub fn draws_type(doc: &Document) -> bool {
    any_art(doc, |a| holds_type(a) || holds_placed_document(a))
}

/// Does `doc` show a placed document ([`holds_placed_document`]), in its layers, in the art of its
/// symbols or patterns, or in the art of its brushes? Such a document draws its file's art, which
/// can have plug-in effects and type.
pub fn draws_placed_documents(doc: &Document) -> bool {
    any_art(doc, holds_placed_document)
}

/// Is `holds` true of an object in `doc`'s layers, in the art of its symbols or patterns, or in the
/// art of its brushes?
fn any_art(doc: &Document, holds: impl Fn(&Node) -> bool) -> bool {
    let symbols = doc.symbols.iter().map(|s| &s.art);
    let patterns = doc.patterns.iter().flat_map(|p| &p.art);
    doc.layers.iter().chain(symbols).chain(patterns).any(|a| holds(a))
        || vectorcraft_brush::library(doc).iter().any(|b| b.art().into_iter().any(&holds))
}

/// A symbol instance's stain ([`vectorcraft_brush::stain`]) as bits for a cache key: its color
/// model, the color's components and the amount (all 0 without a stain).
pub(crate) fn stain_bits(stain: Option<(vectorcraft_color::Color, f32)>) -> [u32; 6] {
    use vectorcraft_color::Color;
    let Some((color, amount)) = stain else { return [0; 6] };
    let (model, [p, q, r, s]) = match color {
        Color::Rgb { r, g, b } => (1, [r, g, b, 0.0]),
        Color::Cmyk { c, m, y, k } => (2, [c, m, y, k]),
        Color::Gray { k } => (3, [k, 0.0, 0.0, 0.0]),
        Color::Lab { l, a, b } => (4, [l, a, b, 0.0]),
    };
    [model, p.to_bits(), q.to_bits(), r.to_bits(), s.to_bits(), amount.to_bits()]
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::{Color, Paint};

    use super::*;

    /// Area type whose type path has a 3D effect holds 3D art for culling, directly and in a group,
    /// and not when it has no 3D effect or is in perspective, where the type path doesn't draw.
    #[test]
    fn a_type_paths_3d_effect_counts_as_3d_art() {
        let area = |three_d: bool, perspective: bool| {
            let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Hi", Default::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)) };
            let mut ap = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let id = if three_d { "threeD.revolve" } else { "stylize.dropShadow" };
            ap.effects.push(vectorcraft_doc::Effect { id: id.into(), params: serde_json::json!({}), visible: true });
            t.type_path_paint = Some(Box::new(ap));
            let mut n = Node::new(vectorcraft_doc::NodeId(1), NodeKind::Text(Box::new(t)));
            if perspective {
                n.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)));
            }
            n
        };
        assert!(holds_type_path_three_d(&area(true, false)));
        let group = Node::group(vectorcraft_doc::NodeId(2), vec![Arc::new(area(true, false))]);
        assert!(holds_type_path_three_d(&group));
        assert!(!holds_type_path_three_d(&area(false, false)));
        assert!(!holds_type_path_three_d(&area(true, true)));
        assert!(!measures_three_d(&area(true, false)), "the type object itself has no 3D effect");
    }

    /// A 3D effect counts through the symbols that show it and the patterns that paint with it, in
    /// whatever order the document holds them. A symbol that paints with such a pattern holds none
    /// unless an envelope in it bends the tiles.
    #[test]
    fn a_3d_effect_is_found_through_symbols_and_patterns() {
        use vectorcraft_doc::live::EnvelopeOptions;
        use vectorcraft_doc::{Appearance, Effect, EnvelopeKind, NodeId, Symbol};

        let square = |paint: Paint| {
            let path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            Node::path(NodeId(1), path, Appearance::basic(paint, Paint::None, 0.0))
        };
        let shows = |name: &str| Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let mut solid = square(Paint::solid(Color::BLACK));
        solid.appearance.effects.push(Effect { id: effects::REVOLVE.into(), params: serde_json::json!({}), visible: true });
        let tiled = square(Paint::Pattern { pattern: "Tiles".into(), xf: Affine::IDENTITY });
        let bent = NodeKind::Envelope {
            content: vec![Arc::new(shows("Tiled"))],
            kind: Box::new(EnvelopeKind::Mesh { rows: 1, cols: 1, points: vec![], handles: vec![] }),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() },
            frame: Box::new(Affine::IDENTITY),
        };
        let mut doc = Document::new(100.0, 100.0);
        let arts = [
            ("Bent", Node::new(NodeId(4), bent)),
            ("First", shows("Second")),
            ("Second", shows("Solid")),
            ("Solid", solid.clone()),
            ("Painted", shows("Tiled")),
            ("Tiled", tiled),
            ("Plain", square(Paint::solid(Color::BLACK))),
            ("Plain", solid),
            ("Around", Node::group(NodeId(3), vec![Arc::new(shows("Around")), Arc::new(shows("Plain"))])),
        ];
        for (name, art) in arts {
            doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        doc.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Tiles", vec![Arc::new(shows("First"))]));
        let found = ThreeDDefinitions::of(&doc);
        let names = |names: &[&str]| names.iter().map(|n| (*n).to_string()).collect::<BTreeSet<_>>();
        assert_eq!(found.symbols, names(&["Bent", "First", "Second", "Solid"]));
        assert_eq!(found.patterns, names(&["Tiles"]));
        assert_eq!(found.painting, names(&["Bent", "Painted", "Tiled"]));
    }

    /// Type, effects and blend modes keep an object a plain leaf. An inline graphic, a pattern, a
    /// mask or a symbol on a 3D surface doesn't: each draws art that can hold a knockout group.
    #[test]
    fn a_plain_leaf_draws_no_other_art_of_the_document() {
        use vectorcraft_doc::text::{InlineArt, TextRun};
        type Change = fn(&mut Node);

        let text = || {
            let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Hi", Default::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)) };
            Node::new(vectorcraft_doc::NodeId(1), NodeKind::Text(Box::new(t)))
        };
        let path = || {
            let paint = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(vectorcraft_doc::NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)), paint)
        };
        fn pattern() -> Paint {
            Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY }
        }
        fn of_type(n: &mut Node) -> &mut vectorcraft_doc::TextObject {
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t
        }
        fn effect(n: &mut Node, id: &str, params: serde_json::Value) {
            n.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
        }

        let shadow: Change = |n| effect(n, "stylize.dropShadow", serde_json::json!({}));
        let revolve: Change = |n| effect(n, effects::REVOLVE, serde_json::json!({}));
        let blend: Change = |n| {
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::WHITE));
            fill.blend = vectorcraft_color::BlendMode::Multiply;
            n.appearance.items.push(AppearanceItem::Fill(fill));
        };
        for plain in [blend, shadow, revolve] {
            for mut n in [text(), path()] {
                plain(&mut n);
                assert!(plain_leaf(&n), "{n:?}");
                assert!(draws_only_leaves(&Node::group(vectorcraft_doc::NodeId(2), vec![Arc::new(n)])));
            }
        }
        let label: Change = |n| effect(n, effects::REVOLVE, serde_json::json!({ "graphics": [{ "symbol": "Label" }] }));
        let masked: Change = |n| n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(n.clone(), true)));
        for other in [label, masked] {
            for mut n in [text(), path()] {
                other(&mut n);
                assert!(!plain_leaf(&n), "{n:?}");
            }
        }
        let inline: Change = |n| {
            let art = InlineArt { symbol: "Label".into(), scale: 1.0, baseline_shift: 0.0, bounds: None };
            of_type(n).runs.push(TextRun::inline(art, Default::default()));
        };
        let characters: Change = |n| of_type(n).runs[0].style.fill = pattern();
        let type_path: Change = |n| of_type(n).type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(pattern(), Paint::None, 0.0)));
        for other in [inline, characters, type_path] {
            let mut n = text();
            other(&mut n);
            assert!(!plain_leaf(&n), "{n:?}");
        }
        let mut patterned = path();
        patterned.appearance = vectorcraft_doc::Appearance::basic(pattern(), Paint::None, 0.0).into();
        assert!(!plain_leaf(&patterned));
        let instance = Node::new(vectorcraft_doc::NodeId(1), NodeKind::SymbolInstance { symbol: "Label".into(), xf: Affine::IDENTITY });
        assert!(!plain_leaf(&instance));
    }

    /// A plug-in effect on a type path makes the type hold a plug-in effect, so a plug-in change
    /// measures it again; the same type without it does not.
    #[test]
    fn a_type_paths_plugin_effect_counts_as_a_plugin_effect() {
        for plugin in [true, false] {
            let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Hi", Default::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)) };
            let mut ap = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let id = if plugin { vectorcraft_plugins::effect::effect_id("example") } else { "stylize.dropShadow".into() };
            ap.effects.push(vectorcraft_doc::Effect { id, params: serde_json::json!({}), visible: true });
            t.type_path_paint = Some(Box::new(ap));
            let n = Node::new(vectorcraft_doc::NodeId(1), NodeKind::Text(Box::new(t)));
            assert!(!effects::has_plugin_effect(&n), "the type object itself has no plug-in effect");
            assert_eq!(holds_plugin_effect(&n), plugin);
        }
    }
}
