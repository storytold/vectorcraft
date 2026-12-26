//! The gradient or pattern a 3D object's mesh is painted with, laid over the art the solid is built
//! from. The geometry effects before the 3D effect move it with the art ([`super::carried`]).

use std::sync::Arc;

use craft_geom::{Point, Rect, Vec2};
use vectorcraft_doc::color::{BlendMode, ContourGradient, GradientKind, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Node, NodeId, NodeKind, TextObject};
use vectorcraft_three_d::Mesh;

use super::{Profile, is_container};
use crate::reshape::is_similarity;

/// `n`, the resolved object of a 3D effect ([`super::source::resolve`]) or a member of its group,
/// with the gradients of its type as its meshes draw them ([`MeshPaint`]); `None` when nothing
/// changes. A gradient fitted to type fits the type's layout, as it is drawn without the effect, and
/// not the outlines the solid is built from. A freeform gradient, whose points spread by the size of
/// the layout ([`type_box`]), becomes one color on type in perspective, and on the characters of type
/// that is stretched or sheared: no box gives how far its points spread there. The distance of a
/// contour gradient is a length of the type's own space: it scales with the characters, and on
/// stretched or sheared ones the gradient becomes one color.
pub(super) fn settled(n: &Node) -> Option<Node> {
    if is_container(n) {
        let mut out = None;
        for (k, c) in n.children()?.iter().enumerate() {
            if let Some(member) = settled(c)
                && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|kids| kids.get_mut(k))
            {
                *slot = Arc::new(member);
            }
        }
        return out;
    }
    let NodeKind::Text(t) = &n.kind else { return None };
    if !n.appearance.items.iter().any(crate::paints) {
        return settle_characters(n, t);
    }
    if !n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_))) {
        return None;
    }
    let mut out = n.clone();
    out.appearance.pin_gradients(layout_bounds(t));
    if n.projection().is_some() {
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
    if n.appearance.items.iter().any(crate::paints) {
        return layout_bounds(t);
    }
    let frame = n.type_path_shape().filter(|frame| frame.appearance.items.iter().any(crate::paints));
    if let Some(b) = frame.and_then(|frame| frame.path_data()?.bounds()) {
        return b;
    }
    if !is_similarity(t.xf) {
        return layout_bounds(t);
    }
    let b = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds;
    let scale = t.xf.determinant().abs().sqrt();
    Rect::from_center_size(t.xf * b.center(), (b.width() * scale, b.height() * scale))
}

/// Is `paint` a freeform gradient, whose points spread by the size of the box it paints?
fn is_freeform(paint: &Paint) -> bool {
    matches!(paint, Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform)
}

/// [`settled`] for type `n` (`t`) whose object has no paint of its own: the paints of its characters
/// and of its type path. Their other gradients are placed on the layout by [`crate::outline_text`].
/// The object keeps no fill or stroke, so an Outline Stroke before the 3D effect outlines the type
/// as it does on the canvas.
fn settle_characters(n: &Node, t: &TextObject) -> Option<Node> {
    let (projected, similar) = (n.projection().is_some(), is_similarity(t.xf));
    // Type in perspective is drawn as outlines in the document, where distances keep their length.
    let scale = if projected { 1.0 } else { t.xf.determinant().abs().sqrt() };
    let placeless = |p: &Paint| (is_freeform(p) && (projected || !similar)) || (is_contour(p) && !projected && !similar);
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
            (f.opacity, f.blend, f.visible, f.overprint) = (1.0, BlendMode::Normal, true, false);
            f.effects.clear();
        }
        AppearanceItem::Stroke(s) => {
            (s.opacity, s.blend, s.visible, s.overprint) = (1.0, BlendMode::Normal, true, false);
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
    /// The box of the art a gradient fits, by whose size a freeform gradient's points spread; `None`
    /// for a pattern, and for a gradient with [`Self::traced`] art.
    pub fit: Option<Rect>,
    /// The art whose outline the gradient follows, for a contour gradient and for one along or
    /// across a stroke: a path with one opaque fill or stroke. The solid takes the colors that this
    /// art draws.
    pub traced: Option<Arc<Node>>,
    /// One for each position of the mesh.
    pub art: Vec<Point>,
    /// The opacity of the fill or stroke, without the gradient's own or the object's.
    pub opacity: f32,
    /// The opacity of the object.
    pub object: f32,
    /// Is the mesh a wall made of a vertical line of the art, with the solid's art to the left of it,
    /// and is it one made of a horizontal line, with the art above it?
    pub far_edges: (bool, bool),
}

impl MeshPaint {
    /// The paint of `item`, a fill or stroke of `shape`, at `opacity`, for `mesh`. `art` gives the point
    /// of the art that each corner of a mesh of the solid shows. `traced` is the art whose outline its
    /// gradient follows ([`Self::outline_art`]). `None` for a solid color, a gradient without stops, a
    /// gradient that follows an outline without such art, a paint without a place after the effects
    /// before the 3D effect ([`Profile::in_one_color`]), and art without bounds: those solids take one
    /// color ([`super::SolidMesh::color`]).
    pub(crate) fn of(
        item: &AppearanceItem,
        shape: &Profile,
        traced: Option<&Arc<Node>>,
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
                let bounds = shape.gradient_box()?;
                let fit = match item {
                    AppearanceItem::Fill(_) => bounds,
                    AppearanceItem::Stroke(s) => s.paint_bounds(bounds),
                };
                g.pin(fit);
                Some(fit)
            }
            _ => return None,
        };
        let shown = art(mesh);
        let far_edges = far_edges(mesh, &shown, art);
        Some(Self { paint, fit, traced: traced.cloned(), art: shown, opacity, object: 1.0, far_edges })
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

/// The [`MeshPaint::far_edges`] of `mesh`, whose corners show the points `shown` of the art. Both are
/// false for a mesh that shows more of the art than such a line. The normals point out of the solid, so
/// the points that `art` gives for the mesh moved a little against them lie on the art's side of it.
fn far_edges(mesh: &Mesh, shown: &[Point], art: impl Fn(&Mesh) -> Vec<Point>) -> (bool, bool) {
    /// How far apart two points of one line may lie, in points.
    const NEAR: f64 = 1e-6;
    /// How far the mesh is moved, in points.
    const STEP: f64 = 1e-3;
    let own = super::graphics::points_bounds(shown).unwrap_or_default();
    let (upright, level) = (own.width() < NEAR, own.height() < NEAR);
    if !upright && !level {
        return (false, false);
    }
    let back = |(p, n): (&[f64; 3], &[f64; 3])| std::array::from_fn::<f64, 3, _>(|k| p[k] - n[k] * STEP);
    let moved = art(&Mesh { positions: mesh.positions.iter().zip(&mesh.normals).map(back).collect(), ..mesh.clone() });
    let toward = moved.iter().zip(shown).fold(Vec2::ZERO, |sum, (to, from)| sum + (*to - *from));
    (upright && toward.x < -NEAR, level && toward.y < -NEAR)
}
