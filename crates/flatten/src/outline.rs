//! Strokes as outlines, and the shapes of paths and type.

use std::sync::Arc;

use craft_geom::{FillRule, PathData};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::appearance::{AppearanceItem, StrokeLayer};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, NodeKind, ShapeMode, TextObject};
use vectorcraft_engine_art::plain_shape;
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects::is_id_seeded as seeded;

use crate::expand::{fill_shape, reshaped};
use crate::wraps::note_dropped;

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

/// All subpaths of a path or compound path node, in document coordinates, with its fill rule.
pub fn node_path(n: &Node) -> Option<(PathData, FillRule)> {
    match &n.kind {
        NodeKind::Path { path, rule, .. } => Some((path.clone(), *rule)),
        NodeKind::Compound { children, rule } => {
            let mut subs = vec![];
            for c in children {
                if let Some((p, _)) = node_path(c) {
                    subs.extend(p.subpaths);
                }
            }
            Some((PathData::new(subs), *rule))
        }
        NodeKind::Text(t) => Some((text_outline(t), FillRule::NonZero)),
        _ => None,
    }
}

/// Glyph outlines of a text object in document coordinates.
pub fn text_outline(t: &TextObject) -> PathData {
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    PathData::from_bezpath(&lay.to_bezpath()).transformed(t.xf)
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

/// The brush of stroke `st` of art in `d`: the brush of that name in `brushes`, or in the library of
/// the placed file whose art holds the stroke ([`StrokeLayer::brush_placement`]). `None` when the
/// stroke has no brush or its library has none of that name.
pub fn stroke_brush<'a>(
    d: &Document,
    brushes: &'a [vectorcraft_brush::Brush],
    st: &StrokeLayer,
) -> Option<std::borrow::Cow<'a, vectorcraft_brush::Brush>> {
    use std::borrow::Cow;
    let name = st.brush.as_deref()?;
    match &st.brush_placement {
        Some(key) => vectorcraft_brush::mounted_brush(d, key, name).map(Cow::Owned),
        None => brushes.iter().find(|b| b.name == name).map(Cow::Borrowed),
    }
}

/// The art stroke `st` of a path (`path`, `rule`) paints, as fills: its brush art (with the
/// stroke's opacity, blend mode and raster effects), or the outline of the stroke (as on the canvas)
/// filled with the stroke's paint, opacity, blend mode and effects (a gradient along or across the stroke: gradient meshes in a clip group shaped
/// like the outline). Returns `Ok(None)` when it paints nothing, or an error if outlining fails.
pub fn outlined_stroke(
    d: &mut Document,
    brushes: &[vectorcraft_brush::Brush],
    path: &PathData,
    rule: FillRule,
    st: &StrokeLayer,
) -> Result<Option<Node>> {
    if let Some(b) = stroke_brush(d, brushes, st) {
        // On a print plate the art of the brush takes the plate's ink as it is made.
        let (mut pieces, blend) = vectorcraft_brush::drawing_pieces(d, &b, &path.to_bezpath(), st, d.brush_plate.as_ref());
        let art = match pieces.len() {
            0 => return Ok(None),
            1 => pieces.remove(0),
            _ => Node::group(NodeId(0), pieces.into_iter().map(Arc::new).collect()),
        };
        let art = d.reid(&art);
        let mut art = with_transparency(d, art, st.opacity, blend);
        if !st.effects.is_empty() {
            if !art.appearance.effects.is_empty() {
                art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
            }
            art.appearance.effects = st.effects.clone();
        }
        return Ok(Some(art));
    }
    let outline =
        vectorcraft_render::effects::stroke::try_outline_region(path, rule, st).map_err(|_| EngineError::Other(OUTLINE_TOO_COMPLEX.into()))?;
    if outline.is_empty() {
        return Ok(None);
    }
    if let Some(g) = st.path_gradient() {
        // A gradient along or across the stroke: gradient meshes clipped to its outline.
        let meshes = vectorcraft_render::effects::stroke::gradient_meshes(&path.to_bezpath(), rule, st, &g.gradient);
        let mut clip = shape_node(d, outline, None);
        if crate::clipping::as_clipping_path(&mut clip).is_err() {
            return Ok(None);
        }
        let meshes: Vec<Node> = meshes.into_iter().map(|m| Node::new(d.alloc_id(), NodeKind::Mesh(m))).collect();
        let children = std::iter::once(clip).chain(meshes).map(Arc::new).collect();
        let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
        let mut art = with_transparency(d, group, st.opacity, st.blend);
        art.appearance.effects = st.effects.clone();
        return Ok(Some(art));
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
/// appearance order. Runs of fills stay on copies of the path, and each outlined stroke becomes
/// its outline (or brush art), grouped when there are several.
/// As on the canvas, the path's geometry effects ([`reshaped`]) shape the path first, and each
/// stroke's own geometry effects then shape the path that stroke outlines; [`outlined_stroke`]
/// gets the stroke without them. A fill with a random Transform or live Outline Stroke effect
/// paints the outline its geometry effects make of the path, on a copy of its own. A path whose
/// Transform effect copies it with a gradient, or has Scale Strokes & Effects or Transform Patterns on, becomes the art the
/// canvas draws for it, each copy with its own gradient, stroke width and pattern, and its strokes
/// outlined before the art gets new ids. Random in a Transform effect takes its seed
/// from the object's id, so these effects give the outline the values the canvas drew. When the
/// geometry effects leave nothing to paint, an empty group takes the path's place.
/// Returns `Ok(None)` when `source` has no stroke to outline or when the strokes paint no area
/// and nothing else is left to replace the path. Returns an error if outlining fails.
pub fn try_outline_strokes(d: &mut Document, brushes: &[vectorcraft_brush::Brush], source: &Node) -> Result<Option<Node>> {
    vectorcraft_render::effects::try_live_outlines(|| outline_strokes(d, brushes, source))
        .map_err(|_| EngineError::Other(OUTLINE_TOO_COMPLEX.into()))?
}

fn outline_strokes(d: &mut Document, brushes: &[vectorcraft_brush::Brush], source: &Node) -> Result<Option<Node>> {
    use vectorcraft_render::effects::{GeomContext, apply_geometry_carrying, has_geometry, has_transform_art, reshape, without_geometry};
    if !source.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st))) {
        return Ok(None);
    }
    if has_transform_art(source) {
        let Some(mut art) = reshape(Some(&*d), source, None) else { return Ok(None) };
        stand_in_once(&mut art, source);
        outline_member_strokes(d, brushes, &mut art)?;
        return Ok(Some(d.reid(&art)));
    }
    let reshaped = reshaped(d, source);
    let l = reshaped.as_ref().unwrap_or(source);
    let Some((path, rule)) = node_path(l) else { return Ok(None) };
    let ctx = GeomContext::of(l);
    // A fill belongs to the source path, whether open or closed. Converting its stroke
    // preserves that fill on a separate copy (including compound member geometry).
    let mut parts: Vec<Node> = vec![];
    let mut fills: Vec<AppearanceItem> = vec![];
    for item in &l.appearance.items {
        match item {
            AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() => {
                // Outline Stroke on a fill reads the object's stroke settings. Evaluate it before
                // moving the fill to a copy without those strokes, together with its other geometry effects.
                let live_outline = f.effects.iter().any(is_live_outline);
                let shaped =
                    (live_outline || f.effects.iter().any(seeded)).then(|| path.bounds().and_then(|b| fill_shape(d, l, item, &path, b))).flatten();
                let Some((shape, _, _, moved)) = shaped else {
                    if !live_outline {
                        fills.push(item.clone());
                    }
                    continue;
                };
                if !fills.is_empty() {
                    parts.push(styled_copy(d, l, std::mem::take(&mut fills)));
                }
                let mut plain = moved;
                *plain.effects_mut() = without_geometry(plain.effects(), l.id.0);
                parts.push(styled_copy(d, &shape, vec![plain]));
            }
            AppearanceItem::Stroke(st) if outlinable(st) => {
                if !fills.is_empty() {
                    parts.push(styled_copy(d, l, std::mem::take(&mut fills)));
                }
                let mut plain = st.clone();
                let stroked = match path.bounds() {
                    Some(b) if has_geometry(&st.effects) => {
                        let ctx = ctx.item(item);
                        let (stroked, carry) = apply_geometry_carrying(&st.effects, &path, b, &ctx);
                        // Its raster effects follow only the Transform effects that moved it.
                        carry.hide_skipped(&mut plain.effects);
                        stroked
                    }
                    _ => path.clone(),
                };
                plain.effects = without_geometry(&plain.effects, l.id.0);
                parts.extend(outlined_stroke(d, brushes, &stroked, rule, &plain)?);
            }
            _ => {}
        }
    }
    if !fills.is_empty() {
        parts.push(styled_copy(d, l, fills));
    }
    let reshapes = reshaped.is_some()
        || l.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st) && has_geometry(&st.effects)));
    if parts.is_empty() && reshapes {
        // The geometry effects leave nothing to paint, as on the canvas: an empty group takes the path's place.
        parts.push(Node::group(d.alloc_id(), vec![]));
    }
    Ok(assemble(d, l, parts))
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

/// Give `art`, evaluated from path `l`, the attributes of `l` and its mode in a compound shape once
/// ([`Node::stand_in_for`]). The parts of `art` are copies of `l`: they lose the attributes and the
/// mode they have from it. A compound shape in `art` keeps the modes of its members.
pub fn stand_in_once(art: &mut Node, l: &Node) {
    fn clear_mode(n: &mut Node, l: &Node) {
        if n.is_compound_shape() {
            return;
        }
        for c in n.children_mut().into_iter().flatten() {
            let c = Arc::make_mut(c);
            if c.extras().shape_mode == l.extras().shape_mode {
                c.extras_mut().shape_mode = ShapeMode::Add;
            }
            clear_mode(c, l);
        }
    }
    drop_copied_attributes(art, l);
    if l.extras().shape_mode != ShapeMode::Add {
        clear_mode(art, l);
    }
    art.stand_in_for(l);
}

/// Take the attributes that `art` and the objects in it have from `l` off them. Other attributes stay.
pub fn drop_copied_attributes(art: &mut Node, l: &Node) {
    if l.extras().attrs.is_none() {
        return;
    }
    if art.extras().attrs == l.extras().attrs {
        art.extras_mut().attrs = None;
    }
    for c in art.children_mut().into_iter().flatten() {
        drop_copied_attributes(Arc::make_mut(c), l);
    }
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

/// A plain copy of path `l` (new ids, no transparency, name, mask or attributes, and the default
/// mode in a compound shape) painted with `items`. The copy is shown and unlocked.
pub fn styled_copy(d: &mut Document, l: &Node, items: Vec<AppearanceItem>) -> Node {
    let mut f = d.reid(l);
    f.appearance = Appearance { items, ..Default::default() }.into();
    f.opacity = 1.0;
    f.blend = BlendMode::Normal;
    (f.visible, f.locked, f.knockout_shape) = (true, false, false);
    f.name = None;
    let mut extras = f.extras_mut();
    (extras.mask, extras.attrs, extras.shape_mode) = (None, None, ShapeMode::Add);
    drop(extras);
    if let NodeKind::Path { live, .. } = &mut f.kind {
        *live = None;
    }
    f
}

/// What stands for object `l` once its appearance became `parts` (paint order): the one part (in a
/// group when it has effects of its own) or a group of them, with `l`'s transparency, name, opacity
/// mask, effects, and hidden, locked and knockout-shape states. A group leaves out `l`'s visible
/// Pathfinder effects, which do nothing on `l` and would combine the parts, unless its 3D effect
/// builds faces for them ([`vectorcraft_render::effects::take_group_effects`]). It has `l`'s
/// attributes and mode in a compound shape ([`Node::stand_in_for`]); one part with attributes of its
/// own goes in a group for those of `l`. `None` without parts.
pub fn assemble(d: &mut Document, l: &Node, mut parts: Vec<Node>) -> Option<Node> {
    let both = |part: &Node| part.extras().attrs.is_some() && l.extras().attrs.is_some();
    let root = match parts.len() {
        0 => return None,
        1 if parts[0].appearance.effects.is_empty() && !both(&parts[0]) => parts.remove(0),
        _ => Node::group(d.alloc_id(), parts.into_iter().map(Arc::new).collect()),
    };
    let mut root = with_transparency(d, root, l.opacity, l.blend);
    (root.visible, root.locked, root.knockout_shape) = (l.visible, l.locked, l.knockout_shape);
    root.name = l.name.clone();
    root.extras_mut().mask = l.extras().mask.clone();
    if matches!(root.kind, NodeKind::Group { .. }) {
        let clipping = || l.is_clipping_path() || crate::analysis::in_clipping_path(d, l.id);
        vectorcraft_render::effects::take_group_effects(d, &mut root, l, clipping);
    } else {
        root.appearance.effects = l.appearance.effects.clone();
    }
    root.stand_in_for(l);
    Some(root)
}

/// Replace each leaf shape under `root` ([`leaves`]) by what `f` makes of it (`Ok(None)` keeps it),
/// which takes the leaf's text wrap options ([`Node::take_text_wrap`]), or notes their loss
/// ([`note_dropped`]).
/// Returns the id now standing for `root` and how many leaves changed, or the first error.
/// On error, earlier replacements stay in place. Call this inside an edit that rolls back.
pub fn replace_leaves(d: &mut Document, root: NodeId, mut f: impl FnMut(&mut Document, &Node) -> Result<Option<Node>>) -> Result<(NodeId, usize)> {
    let Some(n) = d.node(root).cloned() else { return Ok((root, 0)) };
    let mut lv = vec![];
    leaves(&n, &mut lv);
    let (mut replacement, mut changed) = (root, 0);
    for l in lv {
        let Some(mut new) = f(d, &l)? else { continue };
        note_dropped(new.take_text_wrap(&l));
        let nid = new.id;
        let parent = d.parent_of(l.id);
        *d.node_mut(l.id).ok_or(EngineError::NoNode(l.id))? = new;
        if let Some(bounds) = parent.and_then(|id| d.node_mut(id)).and_then(Node::extras_if_any).and_then(|extras| extras.clip_paint_bounds.as_mut())
            && let Some(paint) = bounds.paint.iter_mut().find(|id| **id == l.id)
        {
            *paint = nid;
        }
        changed += 1;
        if l.id == root {
            replacement = nid;
        }
    }
    Ok((replacement, changed))
}
