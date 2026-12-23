//! The gradient or pattern a 3D object's mesh is painted with, laid over the art the solid is built
//! from.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect};
use vectorcraft_doc::color::{Color, GradientKind, Paint};
use vectorcraft_doc::{AppearanceItem, Effect, Node, NodeKind};

use super::{is_container, is_three_d, mesh_color, solid_paints};

/// `n`, the resolved object of a 3D effect ([`super::source::resolve`]), with its gradients as its
/// meshes draw them ([`MeshPaint`]); `None` when nothing changes. A gradient fitted to type fits the
/// type's layout, as it is drawn without the effect, and not the outlines the solid is built from.
/// An effect before the 3D effect that moves gradients along with the art ([`crate::Carry`]), or
/// patterns (Transform Patterns), leaves each of them as one color, since the solid's outline alone
/// does not say where the paint went.
pub(super) fn settled(n: &Node) -> Option<Node> {
    let effects = &n.appearance.effects;
    let solid = effects.iter().position(|e| e.visible && is_three_d(&e.id));
    settle(n, Moved::default().by(effects.get(..solid.unwrap_or(effects.len())).unwrap_or_default()), solid.is_none())
}

/// [`settled`] for member `n` of a group, whose own effects all come before the group's 3D effect.
pub(super) fn settled_member(n: &Node) -> Option<Node> {
    settle(n, Moved::default().by(&n.appearance.effects), false)
}

/// Which paints the effects before a 3D effect move.
#[derive(Clone, Copy, Default)]
struct Moved {
    gradients: bool,
    patterns: bool,
}

impl Moved {
    /// These paints and the ones a visible effect of `effects` moves. Whether an effect moves
    /// anything does not depend on the bounds it is given.
    fn by(self, effects: &[Effect]) -> Self {
        let b = Rect::new(0.0, 0.0, 100.0, 100.0);
        effects.iter().filter(|e| e.visible).fold(self, |m, e| {
            let p = crate::merged_params(&e.id, &e.params);
            if e.id != "distort.transform" {
                return Self { gradients: m.gradients || crate::Carry::follows(&e.id, &p, b, 0), ..m };
            }
            let moves = crate::distort::transform_affine(b, &p, 0) != Affine::IDENTITY;
            let options = crate::distort::TransformOptions::of(&p);
            Self { gradients: m.gradients || moves && options.objects, patterns: m.patterns || moves && options.patterns }
        })
    }

    /// Is the paint of `item` one of them?
    fn takes(self, item: &AppearanceItem) -> bool {
        match item.paint() {
            Paint::Gradient(_) => self.gradients,
            Paint::Pattern { .. } => self.patterns,
            _ => false,
        }
    }
}

/// `n` with the paints in `moved` as one color and its other gradients placed. `by_item`: the 3D
/// effects are on its fills and strokes, each after effects of the item's own.
fn settle(n: &Node, moved: Moved, by_item: bool) -> Option<Node> {
    if is_container(n) {
        let mut out = None;
        for (k, c) in n.children()?.iter().enumerate() {
            if let Some(member) = settle(c, moved.by(&c.appearance.effects), false)
                && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|kids| kids.get_mut(k))
            {
                *slot = Arc::new(member);
            }
        }
        return out;
    }
    if matches!(n.kind, NodeKind::Text(_)) && !n.appearance.items.iter().any(crate::paints) {
        // The characters' own gradients are placed on the layout already.
        let mut paints = if moved.gradients || moved.patterns { solid_paints(n) } else { vec![] };
        if !paints.iter().any(|i| moved.takes(i)) {
            return None;
        }
        paints.iter_mut().filter(|i| moved.takes(i)).for_each(one_color);
        let mut out = n.clone();
        out.appearance.items = paints;
        return Some(out);
    }
    if !n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_) | Paint::Pattern { .. })) {
        return None;
    }
    let mut out = n.clone();
    if let NodeKind::Text(t) = &n.kind {
        let bounds = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds;
        out.appearance.pin_gradients(t.xf.transform_rect_bbox(bounds));
    }
    for item in &mut out.appearance.items {
        let solid = item.effects().iter().position(|e| e.visible && is_three_d(&e.id));
        let before = if by_item { item.effects().get(..solid.unwrap_or(0)).unwrap_or_default() } else { &[] };
        if moved.by(before).takes(item) {
            one_color(item);
        }
    }
    Some(out)
}

/// Give `item`, painted with a gradient or a pattern, a paint its mesh shows in the one color of
/// [`mesh_color`]: a gradient keeps its stops as a contour gradient, which has no place on the mesh
/// ([`MeshPaint::of`]), so the item's own opacity still applies to the graphics on its faces.
fn one_color(item: &mut AppearanceItem) {
    let color = mesh_color(item.paint(), 1.0);
    match item.paint_mut() {
        Paint::Gradient(g) => g.gradient.kind = GradientKind::Contour,
        paint => *paint = Paint::solid(Color::rgb(color[0], color[1], color[2])),
    }
}

/// The paints `items` of a shape whose outline has bounds `bounds`, before a clipping path cuts it:
/// gradients fitted to the shape are placed on the whole of it. A gradient along or across a stroke
/// becomes one color, since the cut leaves an area to fill in place of the stroke, and so does a
/// freeform gradient, whose points spread by the size of the area it paints.
pub(super) fn before_cut(items: &mut [AppearanceItem], bounds: Rect) {
    for item in items {
        let freeform = matches!(item.paint(), Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform);
        if freeform || matches!(item, AppearanceItem::Stroke(s) if s.path_gradient().is_some()) {
            one_color(item);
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
    /// (a contour gradient, or one along or across a stroke), and art without bounds: those solids
    /// take one color ([`super::SolidMesh::color`]).
    pub(crate) fn of(item: &AppearanceItem, bounds: Option<Rect>, opacity: f32, art: impl FnOnce() -> Vec<Point>) -> Option<Self> {
        let mut paint = match item {
            AppearanceItem::Fill(f) => f.paint.clone(),
            AppearanceItem::Stroke(s) => s.paint.stroke_as_fill(),
        };
        match &mut paint {
            Paint::Pattern { .. } => {}
            Paint::Gradient(g) if !g.gradient.stops.is_empty() && g.gradient.kind != GradientKind::Contour => g.pin(match item {
                AppearanceItem::Fill(_) => bounds?,
                AppearanceItem::Stroke(s) if s.path_gradient().is_some() => return None,
                AppearanceItem::Stroke(s) => s.paint_bounds(bounds?),
            }),
            _ => return None,
        }
        Some(Self { paint, art: art(), opacity, object: 1.0 })
    }

    /// The bounds of the art points of the mesh's corners; `None` without corners.
    pub fn art_bounds(&self) -> Option<Rect> {
        super::graphics::points_bounds(&self.art)
    }
}
