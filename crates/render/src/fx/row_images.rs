//! The boxes of the images that Rasterize effects on white make of a path's fills and strokes, for the
//! raster effects that paint around all of the path or around a group that holds it.

use std::borrow::Cow;

use craft_geom::PathData;
use vectorcraft_doc::Appearance;

use super::bounds::{apply_carrying, effected_path_carrying, item_effects, node_bezpath};
use super::brush_reach::path_brush_bounds;
use super::pixels::{cuts_to_outline, rasterize_item_bounds, row_silhouette};
use super::raster::doc_raster_ppi;
use super::{AppearanceItem, Arc, BezPath, Effect, FillRule, GeomContext, Node, NodeKind, RasterFx, Rect, Shape, SymbolBoxes, effects};
use crate::node_checks::{makes_white_image, rasterizes_row_on_white};

/// An outline with its fill rule.
type Outline = (BezPath, FillRule);

/// What an outline counts of the fills and strokes in the art it goes around.
#[derive(Clone, Copy)]
pub(crate) struct Rows {
    /// Whether the images on white that Rasterize effects make of fills and strokes are in the outline.
    pub(crate) images: bool,
    /// Whether dashed lines are drawn as solid lines ([`crate::RenderOptions::solid_dashes`]).
    pub(crate) solid_dashes: bool,
}

impl Rows {
    /// The shapes alone, as the selection highlight follows them.
    pub(crate) const SHAPE: Self = Self { images: false, solid_dashes: false };

    /// All that fills and strokes draw, for raster effects that cut to it.
    pub(crate) fn drawn(solid_dashes: bool) -> Self {
        Self { images: true, solid_dashes }
    }
}

/// `outline`, that of path or compound path `n`, with the boxes of the images on white that Rasterize
/// effects make of its fills and strokes ([`row_images`]) when `rows` counts them. It stays as it is for
/// any other object.
pub(super) fn with_row_images(symbols: &SymbolBoxes, n: &Node, outline: Outline, rows: Rows) -> Outline {
    if !rows.images || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || !rasterizes_row_on_white(n) {
        return outline;
    }
    let Some(path) = node_bezpath(n) else { return outline };
    let doc = symbols.document();
    let (g, carry) = effected_path_carrying(doc, n, &path);
    // The raster effects follow only the Transform effects that moved the path.
    let mut ran = Cow::Borrowed(n);
    if carry.skipped() {
        carry.hide_skipped(&mut ran.to_mut().appearance.effects);
    }
    let ctx = GeomContext { doc: Some(doc), ..GeomContext::of(&ran) }.after(&carry);
    let boxes = row_images(symbols, &ran, &g, &ctx, rows.solid_dashes);
    joined(n, outline, boxes)
}

/// The boxes of the images on white that Rasterize effects make of the fills and strokes of path or
/// compound path `n`, whose own geometry effects make `g` of it. `ctx` is the context of its fills and
/// strokes. An image with Create Clipping Mask has no such box. With `solid_dashes`, dashed lines are drawn
/// as solid lines.
pub(super) fn row_images(symbols: &SymbolBoxes, n: &Node, g: &BezPath, ctx: &GeomContext, solid_dashes: bool) -> Vec<Outline> {
    if g.elements().is_empty() {
        return vec![];
    }
    let rows = n.appearance.items.iter().filter(|item| makes_white_image(item_effects(item)) && effects::draws(item));
    rows.filter_map(|item| row_image(symbols, n, item, g, ctx, solid_dashes)).collect()
}

/// `outline` of `n` and `boxes` as one area. An outline that a box covers is left out.
pub(super) fn joined(n: &Node, outline: Outline, boxes: Vec<Outline>) -> Outline {
    if boxes.is_empty() {
        return outline;
    }
    let mut areas = vec![outline];
    areas.extend(boxes);
    let bounds: Vec<Rect> = areas.iter().map(|(path, _)| path.bounding_box()).collect();
    let whole = bounds.iter().skip(1).position(|b| bounds.iter().all(|other| b.contains_rect(*other)));
    if let Some(at) = whole {
        return areas.swap_remove(at + 1);
    }
    united(n, &areas).unwrap_or_else(|| areas.swap_remove(0))
}

/// The area that any of `areas`, outlines of parts of `n`, covers.
pub(crate) fn united(n: &Node, areas: &[Outline]) -> Option<Outline> {
    if let [one] = areas {
        return Some(one.clone());
    }
    let member = |(path, of): &Outline| {
        let mut member = Node::path(n.id, PathData::from_bezpath(path), Appearance::default());
        if let NodeKind::Path { rule, .. } = &mut member.kind {
            *rule = *of;
        }
        Arc::new(member)
    };
    effects::geometric_clip_outline(&Node::group(n.id, areas.iter().map(member).collect()))
}

/// The box of the image on white that the effects of `item`, a fill or stroke of `n`, make ([`row_images`]).
fn row_image(symbols: &SymbolBoxes, n: &Node, item: &AppearanceItem, g: &BezPath, ctx: &GeomContext, solid_dashes: bool) -> Option<Outline> {
    let (path, carry) = apply_carrying(item_effects(item), g, &ctx.item(item));
    if path.elements().is_empty() {
        return None;
    }
    let mut item = Cow::Borrowed(item);
    if carry.skipped() {
        carry.hide_skipped(item.to_mut().effects_mut());
    }
    if solid_dashes
        && matches!(&*item, AppearanceItem::Stroke(st) if st.dash.is_some())
        && let AppearanceItem::Stroke(st) = item.to_mut()
    {
        st.dash = None;
    }
    let list = effects::item_effects_in(&n.appearance.effects, item_effects(&item), n.id.0);
    let bounds = painted_bounds(symbols, n, &item, (&path, ctx.rule), &list)?;
    effects::white_image_outline(&list, Some(bounds), doc_raster_ppi(symbols.document()), n.id.0)
}

/// The box that the first Rasterize effect in `list` makes its image over, for `item` of `n` drawn along
/// `path`: that of the fill or the stroke, and of the brush art of a brushed stroke.
fn painted_bounds(symbols: &SymbolBoxes, n: &Node, item: &AppearanceItem, (path, rule): (&BezPath, FillRule), list: &[Effect]) -> Option<Rect> {
    let fx = effects::raster_effects_of(list, n.id.0);
    let drawn = effects::drawn_rasterize(&fx);
    let rasterize = drawn.iter().find_map(|fx| if let RasterFx::Rasterize(r) = fx { Some(r) } else { None })?;
    let brushed = match item {
        AppearanceItem::Stroke(st) if st.brush.is_some() && st.width > 0.0 => {
            let mut brush = item.clone();
            brush.effects_mut().retain(|e| !effects::is_geometry(&e.id));
            let look = Appearance { items: vec![brush], ..Default::default() };
            path_brush_bounds(symbols, &Node::path(n.id, PathData::from_bezpath(path), look))
        }
        _ => None,
    };
    let outline = match item {
        AppearanceItem::Fill(_) => Cow::Borrowed(path),
        AppearanceItem::Stroke(st) => Cow::Owned(row_silhouette(st, path, rule, cuts_to_outline(&fx), effects::stroke::OUTLINE_TOL)),
    };
    let ppi = doc_raster_ppi(symbols.document());
    let plain = || rasterize_item_bounds(item, path, rule, &outline, ppi, rasterize);
    Some(match brushed {
        Some(art) if outline.elements().is_empty() => art,
        Some(art) => art.union(plain()),
        None => plain(),
    })
}
