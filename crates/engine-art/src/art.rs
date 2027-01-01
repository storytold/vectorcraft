//! Helpers that make, place and paint art, for the engine's commands and the feature crates.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point};
use vectorcraft_color::cms;
use vectorcraft_color::{Color, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{
    Appearance, ChangedMasks, CharPosition, ColorMode, DocSetup, Document, Effect, Node, NodeId, NodeKind, Scaling, StrokeLayer, TextObject,
};

/// A superscript or subscript in `setup`'s proportions.
pub fn position_in(setup: &DocSetup, p: CharPosition) -> CharPosition {
    match p {
        CharPosition::Normal => CharPosition::Normal,
        CharPosition::Superscript(_) => CharPosition::Superscript(setup.superscript),
        CharPosition::Subscript(_) => CharPosition::Subscript(setup.subscript),
    }
}

/// The shipped black for this color mode: process black in a print document.
pub fn default_black(mode: ColorMode) -> Color {
    match mode {
        ColorMode::Rgb => Color::BLACK,
        ColorMode::Cmyk => Color::cmyk(0.0, 0.0, 0.0, 1.0),
    }
}

/// The shipped white for this color mode: no ink in a print document.
pub fn default_white(mode: ColorMode) -> Color {
    match mode {
        ColorMode::Rgb => Color::WHITE,
        ColorMode::Cmyk => Color::cmyk(0.0, 0.0, 0.0, 0.0),
    }
}

/// `paint` without the placement it had on the art it came from (a swatch, or the default paint
/// for new art): a placed gradient keeps its angle and fits each object it lands on (freeform
/// points are placed afresh, coloured along the stops, which are given the points' colours).
pub fn unplaced(paint: &Paint) -> Paint {
    match paint {
        Paint::Gradient(g) if g.geom.is_some() || g.freeform.is_some() || g.shape.is_some() => {
            let mut out = GradientPaint { geom: None, freeform: None, shape: None, ..(**g).clone() };
            if let Some(f) = g.freeform.as_ref().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) {
                // A stop with its point's color and opacity keeps its swatch, tint and plates.
                let mut stops = f.stops();
                for (new, old) in stops.iter_mut().zip(&g.gradient.stops) {
                    if (new.color, new.opacity) == (old.color, old.opacity) {
                        *new = GradientStop { offset: new.offset, ..old.clone() };
                    }
                }
                out.gradient.stops = stops;
            }
            Paint::Gradient(Box::new(out))
        }
        _ => paint.clone(),
    }
}

/// [`unplaced`] for a paint that many objects share: a radial, conic or diamond gradient also keeps
/// the aspect ratio and focal point it had, which it has on each object it fits
/// ([`GradientPaint::shape`]).
pub fn unplaced_in_shape(paint: &Paint) -> Paint {
    let mut out = unplaced(paint);
    if let (Paint::Gradient(out), Paint::Gradient(given)) = (&mut out, paint) {
        out.shape = given.own_shape();
    }
    out
}

/// `paint` as a graph keeps it for the characters of its labels: [`unplaced_in_shape`], where a round gradient that was
/// placed says that it is round. Without a shape, a kept gradient can also be an oval of an older file, which kept none.
pub fn fitted_to_labels(paint: &Paint) -> Paint {
    const ROUND: GradientGeom = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: 1.0, focal: None };

    let mut out = unplaced_in_shape(paint);
    if let (Paint::Gradient(out), Paint::Gradient(given)) = (&mut out, paint)
        && given.geom.is_some()
        && given.gradient.kind.is_centered()
    {
        out.shape.get_or_insert(ROUND);
    }
    out
}

/// Document points per text-space point of `t`'s character strokes, for the commands that read and
/// set their lengths in document points: the scale `text.getRange {effective: true}` reports them
/// at. 1 for type with a collapsed transform.
pub fn char_stroke_scale(t: &TextObject) -> f64 {
    let mean = || vectorcraft_doc::Scaling::factor(t.xf).filter(|k| k.is_finite() && *k > 1e-12);
    t.stroke_scale().filter(|k| k.is_finite() && *k > 0.0).or_else(mean).unwrap_or(1.0)
}

/// Scale a stroke's weight and dash lengths by `s`.
pub fn scale_layer(st: &mut StrokeLayer, s: f64) {
    st.width *= s;
    if let Some(d) = &mut st.dash {
        d.scale(s);
    }
}

/// The document's assigned profiles (`None` = working space).
pub fn doc_profiles(d: &vectorcraft_doc::Document) -> (Option<String>, Option<String>) {
    let get = |n: &Option<String>| n.as_deref().map(|n| cms::canonical_name(n).to_string());
    (get(&d.color_profiles.rgb), get(&d.color_profiles.cmyk))
}

/// The color-management context the document draws through: the working settings with its
/// assigned profiles in place of the working spaces, whether or not it is in front
/// ([`cms::for_document`]).
pub fn doc_cms(d: &vectorcraft_doc::Document) -> Arc<cms::Cms> {
    let (rgb, cmyk) = doc_profiles(d);
    cms::for_document(rgb.as_deref(), cmyk.as_deref())
}

/// `node` moved and scaled by `m` as placed art: strokes, effects, pattern tiles and unlinked
/// opacity masks go along, and so do the strokes in the art of its symbol instances and the pattern
/// tiles the instances put on that art. The cut corners of live shapes stretch as `m` does. The caller
/// places the rest of the symbols' art.
pub fn placed(mut node: Node, m: Affine) -> Node {
    place(&mut node, m, vectorcraft_effects::scale_effect);
    node
}

/// [`placed`] for `node`, the art of a placed document that becomes objects of `d`: its effects follow a
/// placement that turns the art or scales it unevenly, as the canvas draws them
/// ([`vectorcraft_effects::place_as_objects`]). `within` is the placed document, when effects reshape its
/// art.
pub fn placed_as_objects(d: &mut Document, mut node: Node, m: Affine, within: Option<&Node>) -> Node {
    if vectorcraft_effects::place_as_objects(&mut node, d, m, within, |n, scale| place(n, m, scale)) {
        vectorcraft_effects::fresh_ids(d, &mut node, &mut HashSet::from([NodeId(0)]));
    }
    node
}

/// Move and scale `node` by `m` ([`placed`]), with the distances of its effects scaled by `effects`.
fn place(node: &mut Node, m: Affine, effects: fn(&mut Effect, f64)) {
    let scaling = Scaling { strokes: true, effects: Some(effects), symbol_art_strokes: true, stretch_corners: true, ..Default::default() };
    vectorcraft_doc::pattern::place_art(node, m, scaling);
    each_mut_with(node, &mut ChangedMasks::default(), &mut |n| {
        vectorcraft_doc::pattern::transform_pattern_paints(n, m);
        place_override_tiles(n, m);
    });
}

/// Visit `n` and every descendant (children and opacity-mask art) mutably.
pub fn each_mut(n: &mut Node, f: &mut impl FnMut(&mut Node)) {
    f(n);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        each_mut(Arc::make_mut(&mut m.art), f);
    }
    if let Some(ch) = n.children_mut() {
        for c in ch {
            each_mut(Arc::make_mut(c), f);
        }
    }
}

/// [`each_mut`] for one tree of a pass over several, with `masks` for all of them: `f` runs once for each object
/// in an opacity mask that objects share, and they go on sharing the mask.
pub fn each_mut_with(n: &mut Node, masks: &mut ChangedMasks, f: &mut impl FnMut(&mut Node)) {
    f(n);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        let art = masks.changed(&m.art, |art, masks| {
            let mut art = (**art).clone();
            each_mut_with(&mut art, masks, f);
            Some(Arc::new(art))
        });
        if let Some(art) = art {
            m.art = art;
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        each_mut_with(Arc::make_mut(c), masks, f);
    }
}

/// Move the tiles of the pattern paints that symbol instance `n` puts on its symbol's art by `m`.
pub fn place_override_tiles(n: &mut Node, m: Affine) {
    if !overrides_tiles(n) {
        return;
    }
    let mut extras = n.extras_mut();
    for paint in extras.symbol_overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten() {
        if let Paint::Pattern { xf, .. } = paint {
            *xf = vectorcraft_doc::pattern::moved_placement(m, *xf);
        }
    }
}

/// Whether symbol instance `n` puts a pattern paint on its symbol's art.
pub fn overrides_tiles(n: &Node) -> bool {
    n.extras().symbol_overrides.iter().any(|o| [&o.fill, &o.stroke].into_iter().flatten().any(is_tiled))
}

/// Whether `paint` is a pattern.
pub fn is_tiled(paint: &Paint) -> bool {
    matches!(paint, Paint::Pattern { .. })
}

/// A node for `path`: a plain path for one subpath, else a compound path, with the default style.
pub fn plain_shape(d: &mut Document, path: PathData) -> Node {
    let id = d.alloc_id();
    if path.subpaths.len() <= 1 {
        Node::path(id, path, Appearance::default())
    } else {
        let children = path
            .subpaths
            .into_iter()
            .map(|sp| {
                let cid = d.alloc_id();
                Arc::new(Node::path(cid, PathData::single(sp), Appearance::default()))
            })
            .collect();
        Node::new(id, NodeKind::Compound { children, rule: FillRule::NonZero })
    }
}

/// `art` in a clip group clipped by `path` filled by `rule` (a clipping path that paints nothing).
pub fn clip_group(d: &mut Document, path: PathData, rule: FillRule, art: Node) -> Node {
    let mut clip = plain_shape(d, path);
    clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    match &mut clip.kind {
        NodeKind::Path { clipping, rule: r, .. } => (*clipping, *r) = (true, rule),
        NodeKind::Compound { rule: r, .. } => *r = rule,
        _ => {}
    }
    Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true })
}
