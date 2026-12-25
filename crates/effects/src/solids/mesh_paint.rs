//! The gradient or pattern a 3D object's mesh is painted with, laid over the art the solid is built
//! from. The geometry effects before the 3D effect move it with the art ([`super::carried`]).

use std::sync::Arc;

use craft_geom::{Point, Rect};
use vectorcraft_doc::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{AppearanceItem, Node, NodeKind, TextObject};

use super::carried::Adrift;
use super::{is_container, mesh_color};

/// `n`, the resolved object of a 3D effect ([`super::source::resolve`]) or a member of its group,
/// with the gradients of its type as its meshes draw them ([`MeshPaint`]); `None` when nothing
/// changes. A gradient fitted to type fits the type's layout, as it is drawn without the effect, and
/// not the outlines the solid is built from. A freeform gradient on type becomes one color: its
/// points spread by the size of the layout, which the outlines alone do not give.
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
    for item in &mut out.appearance.items {
        if is_freeform(item.paint()) {
            one_color(item.paint_mut());
        }
    }
    Some(out)
}

/// The box of the layout of type `t` in the document, which a gradient fitted to the type fits.
pub(super) fn layout_bounds(t: &TextObject) -> Rect {
    t.xf.transform_rect_bbox(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds)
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
    let frame = t.type_path_paint.iter().flat_map(|a| &a.items).map(AppearanceItem::paint);
    let characters = t.runs.iter().flat_map(|r| [&r.style.fill, &r.style.stroke]);
    if !characters.chain(frame).any(is_freeform) {
        return None;
    }
    let mut out = n.clone();
    if let NodeKind::Text(t) = &mut out.kind {
        let frame = t.type_path_paint.iter_mut().flat_map(|a| &mut a.items).map(AppearanceItem::paint_mut);
        let characters = t.runs.iter_mut().flat_map(|r| [&mut r.style.fill, &mut r.style.stroke]);
        characters.chain(frame).filter(|p| is_freeform(p)).for_each(one_color);
    }
    Some(out)
}

/// Give a gradient or a pattern a paint its mesh shows in the one color of [`mesh_color`]: a contour
/// gradient, which has no place on the mesh ([`MeshPaint::of`]), of the gradient's stops or, for a
/// pattern, of one gray stop. The opacity of its fill or stroke still applies to the graphics on its
/// faces.
fn one_color(paint: &mut Paint) {
    let color = mesh_color(paint, 1.0);
    match paint {
        Paint::Gradient(g) => g.gradient.kind = GradientKind::Contour,
        paint => {
            let gray = vec![GradientStop::new(0.0, Color::rgb(color[0], color[1], color[2]))];
            *paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, gray))));
        }
    }
}

/// The paints `items` of a shape whose outline has bounds `bounds`, before a clipping path cuts it:
/// gradients fitted to the shape are placed on the whole of it. A paint becomes one color when it is
/// `adrift`, when it is a gradient along or across a stroke, since the cut leaves an area to fill in
/// place of the stroke, and when it is a freeform gradient, whose points spread by the size of the
/// area it paints.
pub(super) fn before_cut(items: &mut [AppearanceItem], bounds: Rect, adrift: Adrift) {
    for item in items {
        let along = matches!(item, AppearanceItem::Stroke(s) if s.path_gradient().is_some());
        if along || is_freeform(item.paint()) || adrift.takes(item.paint()) {
            one_color(item.paint_mut());
            continue;
        }
        let fit = match item {
            AppearanceItem::Fill(_) => bounds,
            AppearanceItem::Stroke(s) => s.paint_bounds(bounds),
        };
        if let Paint::Gradient(g) = item.paint_mut() {
            g.pin(fit);
        }
    }
}

/// The gradient or pattern of a solid's mesh ([`super::SolidMesh`]) and the point of the art each
/// corner of the mesh shows (document coordinates of the art before its 3D effect, y down): the
/// solid takes the colors the art has there without the effect.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshPaint {
    /// A gradient placed where it fits the art, or a pattern.
    pub paint: Paint,
    /// The box of the art a gradient fits, by whose size a freeform gradient's points spread; `None`
    /// for a pattern.
    pub fit: Option<Rect>,
    /// One for each position of the mesh.
    pub art: Vec<Point>,
    /// The opacity of the fill or stroke, without the gradient's own or the object's.
    pub opacity: f32,
    /// The opacity of the object.
    pub object: f32,
}

impl MeshPaint {
    /// The paint of `item` on art with bounds `bounds`, at `opacity`, for a mesh whose corners show
    /// `art`. `None` for a solid color, a gradient without stops, a gradient that follows an outline
    /// (a contour gradient, or one along or across a stroke), a paint that is `adrift`, and art
    /// without bounds: those solids take one color ([`super::SolidMesh::color`]).
    pub(crate) fn of(item: &AppearanceItem, bounds: Option<Rect>, adrift: Adrift, opacity: f32, art: impl FnOnce() -> Vec<Point>) -> Option<Self> {
        if adrift.takes(item.paint()) {
            return None;
        }
        let mut paint = match item {
            AppearanceItem::Fill(f) => f.paint.clone(),
            AppearanceItem::Stroke(s) => s.paint.stroke_as_fill(),
        };
        let fit = match &mut paint {
            Paint::Pattern { .. } => None,
            Paint::Gradient(g) if !g.gradient.stops.is_empty() && g.gradient.kind != GradientKind::Contour => {
                let fit = match item {
                    AppearanceItem::Fill(_) => bounds?,
                    AppearanceItem::Stroke(s) if s.path_gradient().is_some() => return None,
                    AppearanceItem::Stroke(s) => s.paint_bounds(bounds?),
                };
                g.pin(fit);
                Some(fit)
            }
            _ => return None,
        };
        Some(Self { paint, fit, art: art(), opacity, object: 1.0 })
    }

    /// The bounds of the art points of the mesh's corners; `None` without corners.
    pub fn art_bounds(&self) -> Option<Rect> {
        super::graphics::points_bounds(&self.art)
    }
}
