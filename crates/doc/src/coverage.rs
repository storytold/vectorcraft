//! Opacity and blend normalization for rendering geometric coverage.

use vectorcraft_color::{BlendMode, GradientKind, GradientPaint, Paint};

use crate::AppearanceItem;
use crate::live::GradientMesh;

/// Give positive opacity full strength and the Normal blend mode.
pub fn composite(opacity: f32, blend: BlendMode) -> (f32, BlendMode) {
    if opacity > 0.0 { (1.0, BlendMode::Normal) } else { (opacity, blend) }
}

/// Does any opacity stored in `g` pass `test`: those of its own freeform points, or else of its stops?
fn any_opacity(g: &GradientPaint, test: impl Fn(f32) -> bool) -> bool {
    let points = g.freeform.as_ref().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty());
    points.map_or_else(|| g.gradient.stops.iter().any(|s| test(s.opacity)), |f| f.points.iter().any(|p| test(p.opacity)))
}

/// Whether the stored sources include any opacity, using explicit freeform points when present.
pub fn gradient_has_positive_opacity(g: &GradientPaint) -> bool {
    any_opacity(g, |opacity| opacity > 0.0)
}

/// Is `paint` a gradient with a stop or a freeform point below 100% opacity, which shows what lies
/// below it in some part of what it paints, or a freeform one that clears where it is paper white
/// ([`GradientPaint::clears_paper`])?
pub fn paint_shows_below(paint: &Paint) -> bool {
    matches!(paint, Paint::Gradient(g) if g.clears_paper() || any_opacity(g, |opacity| opacity < 1.0))
}

/// Does `mesh` have a point below 100% opacity, which shows what lies below it around that point?
pub fn mesh_shows_below(mesh: &GradientMesh) -> bool {
    mesh.points.iter().any(|p| p.opacity < 1.0)
}

/// Whether `p` draws a color. A gradient draws if any stop has positive opacity, or if it has no
/// stops. For a freeform gradient with explicit points, only their opacity determines whether it draws.
pub fn draws_color(p: &Paint) -> bool {
    match p {
        Paint::None => false,
        Paint::Gradient(g) => {
            gradient_has_positive_opacity(g)
                || (g.gradient.stops.is_empty() && (g.gradient.kind != GradientKind::Freeform || !g.has_freeform_points()))
        }
        Paint::Solid { .. } | Paint::Pattern { .. } => true,
    }
}

/// Give every stop and point full opacity when a gradient has any visible color.
pub fn normalize_paint(paint: &mut Paint) {
    if let Paint::Gradient(g) = paint
        && gradient_has_positive_opacity(g)
    {
        for stop in &mut g.gradient.stops {
            stop.opacity = 1.0;
        }
        if let Some(freeform) = &mut g.freeform {
            freeform.clears_paper = false;
            for point in &mut freeform.points {
                point.opacity = 1.0;
            }
        }
    }
}

/// Give a positive-opacity fill or stroke full coverage and the Normal blend mode.
pub fn normalize_item(item: &mut AppearanceItem) {
    if item.opacity() <= 0.0 {
        return;
    }
    match item {
        AppearanceItem::Fill(fill) => (fill.opacity, fill.blend) = composite(fill.opacity, fill.blend),
        AppearanceItem::Stroke(stroke) => (stroke.opacity, stroke.blend) = composite(stroke.opacity, stroke.blend),
    }
    normalize_paint(item.paint_mut());
}

/// Give every mesh point full opacity when any point has positive opacity.
pub fn normalize_mesh(mesh: &mut GradientMesh) {
    if mesh.points.iter().any(|p| p.opacity > 0.0) {
        for point in &mut mesh.points {
            point.opacity = 1.0;
        }
    }
}
