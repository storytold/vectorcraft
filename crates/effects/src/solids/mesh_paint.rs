//! The gradient or pattern a 3D object's mesh is painted with, laid over the art the solid is built
//! from. The geometry effects before the 3D effect move it with the art ([`super::carried`]).

use std::sync::Arc;

use craft_geom::{PathData, Point, Rect};
use vectorcraft_doc::color::{BlendMode, ContourGradient, GradientKind, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Node, NodeId, NodeKind, TextObject};
use vectorcraft_three_d::Mesh;

use super::{Profile, is_container};
use crate::reshape::is_similarity;

/// `n`, the resolved object of a 3D effect ([`super::source::resolve`]) or a member of its group,
/// with the gradients of its type as its meshes draw them ([`MeshPaint`]); `None` when nothing
/// changes. A gradient fitted to type fits the type's layout, as it is drawn without the effect, and
/// not the outlines the solid is built from. A freeform gradient, whose points spread by the size of
/// the layout ([`type_box`]), becomes one color on type in perspective whose solid is that of its flat
/// art, and on the characters of type that is stretched or sheared: no box gives how far its points
/// spread there. Type in perspective that is a `member` of the group with the effect is drawn on its
/// plane ([`super::carried::onto_plane`]), whose outline gives that box. The distance of a contour
/// gradient is a length of the type's own space: it scales with the characters, and on stretched or
/// sheared ones the gradient becomes one color.
pub(super) fn settled(n: &Node, member: bool) -> Option<Node> {
    if is_container(n) {
        let mut out = None;
        for (k, c) in n.children()?.iter().enumerate() {
            if let Some(member) = settled(c, true)
                && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|kids| kids.get_mut(k))
            {
                *slot = Arc::new(member);
            }
        }
        return out;
    }
    let NodeKind::Text(t) = &n.kind else { return None };
    let on_plane = member && !crate::live::makes_solid(n);
    if !n.appearance.items.iter().any(crate::paints) {
        return settle_characters(n, t, on_plane);
    }
    if !n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_))) {
        return None;
    }
    let mut out = n.clone();
    out.appearance.pin_gradients(layout_bounds(t));
    if !on_plane && n.projection().is_some() {
        out.appearance.items.iter_mut().map(AppearanceItem::paint_mut).filter(|p| is_freeform(p)).for_each(one_color);
    }
    Some(out)
}

/// The box of the layout of type `t` in the document, which a gradient fitted to the type fits.
fn layout_bounds(t: &TextObject) -> Rect {
    t.xf.transform_rect_bbox(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds)
}

/// The box in the document that the gradients of the solids of type `n` (`t`) fit
/// ([`super::solid_paints`]): of its own fills and strokes the box of its layout; of its type path,
/// when that is painted, the box of the path; and of its characters a box of the size of the layout,
/// whichever way the type is turned.
pub(super) fn type_box(n: &Node, t: &TextObject) -> Rect {
    if let Some(b) = type_frame(n).and_then(|frame| frame.bounds()) {
        return b;
    }
    if n.appearance.items.iter().any(crate::paints) || !is_similarity(t.xf) {
        return layout_bounds(t);
    }
    let b = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds;
    let scale = t.xf.determinant().abs().sqrt();
    Rect::from_center_size(t.xf * b.center(), (b.width() * scale, b.height() * scale))
}

/// The type path of type `n` when it gives the solids their paint ([`super::solid_paints`]): it is
/// painted ([`painted_type_path`]), and the object has no paint of its own.
pub(super) fn type_frame(n: &Node) -> Option<PathData> {
    if n.appearance.items.iter().any(crate::paints) { None } else { painted_type_path(n) }
}

/// The outline of the painted frame or path of type `n`, which a 3D effect on the type takes into the
/// solid, after the geometry effects that the frame or path has of its own. `None` when it paints nothing.
pub fn painted_type_path(n: &Node) -> Option<PathData> {
    let frame = n.type_path_shape().filter(|frame| frame.appearance.items.iter().any(crate::paints))?;
    let mut subpaths = vec![];
    crate::geometry::measuring_effects(|| super::walk_type_shapes(&frame, &mut |_, path| subpaths.extend(path.subpaths.iter().cloned())));
    Some(PathData::new(subpaths)).filter(|path| path.bounds().is_some())
}

/// Is `paint` a freeform gradient, whose points spread by the size of the box it paints?
fn is_freeform(paint: &Paint) -> bool {
    matches!(paint, Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform)
}

/// [`settled`] for type `n` (`t`) whose object has no paint of its own: the paints of its characters
/// and of its type path. Their other gradients are placed on the layout by [`crate::outline_text`].
/// The object keeps no fill or stroke, so an Outline Stroke before the 3D effect outlines the type
/// as it does on the canvas. Are its solids those of its outlines on its plane (`on_plane`)?
fn settle_characters(n: &Node, t: &TextObject, on_plane: bool) -> Option<Node> {
    let (projected, similar) = (n.projection().is_some(), is_similarity(t.xf));
    // Type in perspective is drawn as outlines in the document, where distances keep their length.
    let scale = if projected { 1.0 } else { t.xf.determinant().abs().sqrt() };
    let placeless = |p: &Paint| (is_freeform(p) && (projected && !on_plane || !similar)) || (is_contour(p) && !projected && !similar);
    let scaled = |p: &Paint| is_contour(p) && (scale - 1.0).abs() > 1e-9;
    // The type path is drawn in the document as it is, not stretched with the characters.
    let mut frame = t.type_path_paint.iter().filter(|_| projected).flat_map(|a| &a.items).map(AppearanceItem::paint);
    let mut characters = t.runs.iter().flat_map(|r| [&r.style.fill, &r.style.stroke]);
    if !characters.any(|p| placeless(p) || scaled(p)) && !frame.any(is_freeform) {
        return None;
    }
    let mut out = n.clone();
    if let NodeKind::Text(t) = &mut out.kind {
        let frame = t.type_path_paint.iter_mut().filter(|_| projected).flat_map(|a| &mut a.items).map(AppearanceItem::paint_mut);
        frame.filter(|p| is_freeform(p)).for_each(one_color);
        for paint in t.runs.iter_mut().flat_map(|r| [&mut r.style.fill, &mut r.style.stroke]) {
            if placeless(paint) {
                one_color(paint);
            } else if let Paint::Gradient(g) = paint
                && let Some(contour) = g.contour()
            {
                g.contour = Some(ContourGradient { distance: contour.distance * scale, ..contour });
            }
        }
    }
    Some(out)
}

/// Is `paint` a contour gradient?
fn is_contour(paint: &Paint) -> bool {
    matches!(paint, Paint::Gradient(g) if g.gradient.kind == GradientKind::Contour)
}

/// Give a gradient a paint its mesh shows in the one color of [`super::mesh_color`]: a contour
/// gradient of its stops over no distance, or over a negative one when it was a contour gradient
/// already, which no outline places ([`traced`]). The opacity of its fill or stroke still applies to
/// the graphics on its faces.
fn one_color(paint: &mut Paint) {
    if let Paint::Gradient(g) = paint {
        let distance = g.contour().map_or(0.0, |c| -c.distance.abs());
        g.gradient.kind = GradientKind::Contour;
        g.contour = Some(ContourGradient { distance, ..Default::default() });
    }
}

/// Does the paint of `item` follow an outline: a contour gradient, or a gradient along or across a
/// stroke?
fn follows_outline(item: &AppearanceItem) -> bool {
    is_contour(item.paint()) || matches!(item, AppearanceItem::Stroke(s) if s.path_gradient().is_some())
}

/// The art whose outline the gradient of `item`, a fill or stroke of `shape`, follows: a path with
/// that fill or stroke alone, opaque and without a brush, or for a piece that a clipping path cut the
/// whole art it was cut from ([`Profile::whole`]). `None` for other paints, and for a gradient
/// without stops, over a distance that nothing draws, or without a place after the effects before
/// the 3D effect ([`Profile::in_one_color`]).
pub(super) fn traced(item: &AppearanceItem, shape: &Profile) -> Option<Arc<Node>> {
    let Paint::Gradient(g) = item.paint() else { return None };
    if g.gradient.stops.is_empty() || shape.in_one_color().takes(item.paint()) {
        return None;
    }
    if let Some(whole) = &shape.whole {
        // A piece with several fills has the whole art of the one its solid is built from.
        let own = whole.appearance.items.first().map(AppearanceItem::paint);
        let same = matches!(own, Some(Paint::Gradient(w)) if w.gradient.kind == g.gradient.kind && w.gradient.stops == g.gradient.stops);
        return same.then(|| whole.clone());
    }
    if !follows_outline(item) || g.contour().is_some_and(|c| !c.valid()) {
        return None;
    }
    let mut item = item.clone();
    match &mut item {
        AppearanceItem::Fill(f) => {
            (f.opacity, f.blend, f.visible) = (1.0, BlendMode::Normal, true);
            (f.overprint, f.darkened) = (false, false);
            f.effects.clear();
        }
        AppearanceItem::Stroke(s) => {
            (s.opacity, s.blend, s.visible) = (1.0, BlendMode::Normal, true);
            (s.overprint, s.darkened) = (false, false);
            s.effects.clear();
            s.brush = None;
        }
    }
    let mut art = Node::path(NodeId(0), shape.path.clone(), Appearance { items: vec![item], ..Default::default() });
    if let NodeKind::Path { rule, .. } = &mut art.kind {
        *rule = shape.rule;
    }
    Some(Arc::new(art))
}

/// The paints `items` of a shape whose gradients fit `bounds` ([`super::Profile::gradient_box`]),
/// before a clipping path cuts it: gradients fitted to the shape are placed on the whole of it, but
/// for those along or across a stroke.
pub(super) fn before_cut(items: &mut [AppearanceItem], bounds: Rect) {
    for item in items {
        let fit = match item {
            AppearanceItem::Fill(_) => bounds,
            AppearanceItem::Stroke(s) if s.path_gradient().is_some() => continue,
            AppearanceItem::Stroke(s) => s.paint_bounds(bounds),
        };
        if let Paint::Gradient(g) = item.paint_mut() {
            g.pin(fit);
        }
    }
}

/// `piece`, a part of the area that its fills painted before a clipping path cut it, with the box
/// `fit` those fills fitted ([`before_cut`]) for a freeform gradient among them, whose points spread
/// by the size of that box, and with the art `whole` whose outline its gradient follows ([`traced`]).
/// The other paints are placed already and need neither.
pub(super) fn cut_from(mut piece: Node, fit: Option<Rect>, whole: Option<Arc<Node>>) -> Node {
    if piece.appearance.items.iter().any(|i| is_freeform(i.paint())) {
        piece.extras_mut().gradient_box = fit;
    }
    if whole.is_some() {
        piece.extras_mut().gradient_art = whole;
    }
    piece
}

/// The gradient or pattern of a solid's mesh ([`super::SolidMesh`]) and the point of the art each
/// corner of the mesh shows (document coordinates of the art before its 3D effect, y down): the
/// solid takes the colors the art has there without the effect.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshPaint {
    /// A gradient placed where it fits the art, or a pattern.
    pub paint: Paint,
    /// The box of the art a gradient fits; for a freeform gradient the box by whose size its points
    /// spread ([`Profile::spread_box`]). `None` for a pattern, and for a gradient with [`Self::traced`] art.
    pub fit: Option<Rect>,
    /// The art whose outline the gradient follows, for a contour gradient and for one along or
    /// across a stroke: a path with one opaque fill or stroke. The solid takes the colors that this
    /// art draws.
    pub traced: Option<Arc<Node>>,
    /// The area of the art that the paint covers, as an opaque path, on a side that shows its graphics
    /// laid out flat ([`super::MeshGraphics::unrolled`]). `None` for other meshes, and with
    /// [`Self::traced`] art, which has the outline itself.
    pub area: Option<Arc<Node>>,
    /// One for each position of the mesh.
    pub art: Vec<Point>,
    /// The opacity of the fill or stroke, without the gradient's own or the object's.
    pub opacity: f32,
    /// The opacity of the object.
    pub object: f32,
}

impl MeshPaint {
    /// The paint of `item`, a fill or stroke of `shape`, at `opacity`, for `mesh`. `art` gives the point
    /// of the art that each corner of a mesh of the solid shows. `traced` is the art whose outline its
    /// gradient follows ([`Self::outline_art`]). `None` for a solid color, a gradient without stops, a
    /// gradient that follows an outline without such art, a paint without a place after the effects
    /// before the 3D effect ([`Profile::in_one_color`]), and art without bounds: those solids take one
    /// color ([`super::SolidMesh::color`]). `area` caches the paint's outline across the unrolled meshes
    /// of this item.
    pub(crate) fn of(
        item: &AppearanceItem,
        shape: &Profile,
        traced: Option<&Arc<Node>>,
        area: Option<&mut Option<Arc<Node>>>,
        opacity: f32,
        mesh: &Mesh,
        art: impl Fn(&Mesh) -> Vec<Point>,
    ) -> Option<Self> {
        if shape.in_one_color().takes(item.paint()) {
            return None;
        }
        let mut paint = match item {
            AppearanceItem::Fill(f) => f.paint.clone(),
            AppearanceItem::Stroke(s) => s.paint.stroke_as_fill(),
        };
        let fit = match &mut paint {
            Paint::Pattern { .. } => None,
            Paint::Gradient(_) if traced.is_some() => None,
            Paint::Gradient(g) if !g.gradient.stops.is_empty() && !follows_outline(item) => {
                let painted = |bounds: Rect| match item {
                    AppearanceItem::Fill(_) => bounds,
                    AppearanceItem::Stroke(s) => s.paint_bounds(bounds),
                };
                let fit = painted(shape.gradient_box()?);
                g.pin(fit);
                Some(if g.gradient.kind == GradientKind::Freeform { painted(shape.spread_box()?) } else { fit })
            }
            _ => return None,
        };
        let area = area.filter(|_| traced.is_none()).map(|area| area.get_or_insert_with(|| super::paint_area(shape, item)).clone());
        Some(Self { paint, fit, traced: traced.cloned(), area, art: art(mesh), opacity, object: 1.0 })
    }

    /// The art whose outline the gradient of `item`, a fill or stroke of `shape`, follows
    /// ([`Self::traced`]). One call serves every mesh of the solid.
    pub(crate) fn outline_art(item: &AppearanceItem, shape: &Profile) -> Option<Arc<Node>> {
        traced(item, shape)
    }

    /// The bounds of the art points of the mesh's corners; `None` without corners.
    pub fn art_bounds(&self) -> Option<Rect> {
        super::graphics::points_bounds(&self.art)
    }
}
