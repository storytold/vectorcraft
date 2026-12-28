//! The Inner Glow filter. The canvas's glow follows the object's outline, whatever the opacity of its
//! paint, and a filter only has the object's alpha.

use super::nodes::{item_paints, node_appearances, paints_nothing, shapeless};
use super::paint::{filters_paint_silhouette, has_halo, pixel_gradient, sd};
use super::{AppearanceItem, GradientKind, Node, NodeKind, Paint, Writer, fmt_num};
use vectorcraft_effects::RasterFx;

/// The primitives of an Inner Glow whose color `flood` paints, blurred by `blur` points. `gain`
/// multiplies the object's alpha into the silhouette that the glow follows ([`Writer::glow_gain`]).
pub(super) fn inner_glow_filter(blur: f64, center: bool, flood: &str, gain: Option<&str>) -> String {
    let (silhouette, alpha) = match gain {
        Some(gain) => (
            format!(
                "<feComponentTransfer in=\"SourceAlpha\" result=\"silhouette\"><feFuncA type=\"linear\" slope=\"{gain}\"/></feComponentTransfer>"
            ),
            "silhouette",
        ),
        None => (String::new(), "SourceAlpha"),
    };
    // Edge: the blurred inverse silhouette; Center: the blurred silhouette; both clipped to the shape.
    let source = if center {
        format!("<feGaussianBlur in=\"{alpha}\" stdDeviation=\"{}\" result=\"glow\"/>", sd(blur))
    } else {
        format!(
            "<feComponentTransfer in=\"{alpha}\"><feFuncA type=\"table\" tableValues=\"1 0\"/></feComponentTransfer><feGaussianBlur stdDeviation=\"{}\" result=\"glow\"/>",
            sd(blur)
        )
    };
    format!(
        "{silhouette}{source}{flood}<feComposite in2=\"glow\" operator=\"in\"/><feComposite in2=\"{alpha}\" operator=\"in\" result=\"paint\"/><feMerge><feMergeNode in=\"SourceGraphic\"/><feMergeNode in=\"paint\"/></feMerge>"
    )
}

/// `opacity` as the file has it.
pub(super) fn written_opacity(opacity: f32) -> f64 {
    fmt_num(f64::from(opacity), 3).parse().unwrap_or(0.0)
}

/// Does `paint` have a color that isn't opaque? A pattern counts as opaque.
fn see_through(paint: &Paint) -> bool {
    gradient_opacity_matches(paint, |opacity| opacity < 1.0)
}

fn gradient_opacity_matches(paint: &Paint, matches: impl Fn(f32) -> bool) -> bool {
    let Paint::Gradient(g) = paint else { return false };
    match g.freeform.as_ref().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) {
        Some(freeform) => freeform.points.iter().any(|p| matches(p.opacity)),
        None => g.gradient.stops.iter().any(|s| matches(s.opacity)),
    }
}

fn clear_gradient(paint: &Paint) -> bool {
    see_through(paint) && !gradient_opacity_matches(paint, |opacity| opacity > 0.0)
}

/// Is `n` itself, a mask on it, or one of its fills, strokes or characters that paint, not opaque?
/// What is in `n` and the pixels of an image are left out.
fn translucent(n: &Node) -> bool {
    let characters = match &n.kind {
        NodeKind::Text(t) => t.runs.iter().any(|r| {
            let st = &r.style;
            see_through(&st.fill) || (st.has_stroke() && (see_through(&st.stroke) || st.stroke_layer().opacity < 1.0))
        }),
        _ => false,
    };
    characters || n.opacity < 1.0 || masked(n) || node_appearances(n).any(|ap| ap.items.iter().any(|i| item_paints(i) && faint(i)))
}

/// Is the fill or stroke `i` not opaque?
fn faint(i: &AppearanceItem) -> bool {
    !clear_gradient(i.paint()) && (i.opacity() < 1.0 || see_through(i.paint()))
}

/// The least opacity of the gradient stops that `i` is written with: 1 without a gradient, 0 for one
/// that isn't opaque and is drawn as an image or along or across a stroke.
fn least_stop(i: &AppearanceItem) -> f64 {
    let Paint::Gradient(g) = i.paint() else { return 1.0 };
    if !see_through(i.paint()) {
        return 1.0;
    }
    let along = matches!(i, AppearanceItem::Stroke(s) if s.path_gradient().is_some());
    if along || pixel_gradient(i.paint(), i.is_fill()).is_some() {
        return 0.0;
    }
    g.gradient.stops.iter().map(|s| written_opacity(s.opacity)).fold(1.0, f64::min)
}

/// Does `n` have an opacity mask that is on?
fn masked(n: &Node) -> bool {
    n.extras().mask.as_deref().is_some_and(|m| !m.disabled)
}

impl Writer<'_> {
    /// The alpha gain for an Inner Glow on `n` or its fill or stroke `item` after the effects in
    /// `before`. Dividing by the least written opacity preserves fractional coverage for the
    /// faintest paint, including the edges of a member softened by Gaussian Blur or Feather. An
    /// earlier Inner Glow can only raise alpha. The fallback gain of 255 makes any nonzero 8-bit alpha full.
    ///
    /// Opaque paint and images use raw alpha. So does a glow after an effect that changes the
    /// silhouette ([`filters_paint_silhouette`]), as on the canvas, and art that holds a Drop Shadow
    /// or Outer Glow of its own, which keeps the halo. When the least opacity is unknown or too low
    /// for an exact gain, art that holds a Gaussian Blur or Feather uses raw alpha to preserve its
    /// soft edges.
    pub(super) fn glow_gain(&self, n: &Node, item: Option<&AppearanceItem>, before: &[RasterFx]) -> Option<f64> {
        if matches!(n.kind, NodeKind::Image(_)) || filters_paint_silhouette(before) {
            return None;
        }
        let least = match item {
            Some(i) => self.least_item_opacity(n, i)?,
            None => {
                // The object's own opacity and mask apply after the filter.
                let mut art = n.clone();
                art.opacity = 1.0;
                art.extras_mut().mask = None;
                art.appearance.effects.clear();
                self.least_opacity(&art)
            }
        };
        if least >= 1.0 {
            return None;
        }

        if self.filter_input_holds(n, item, has_halo) {
            return None;
        }
        if least * 255.0 > 1.0 {
            return Some(1.0 / least);
        }
        let soft = self.filter_input_holds(n, item, |f| match f {
            RasterFx::GaussianBlur { radius, .. } => *radius > 0.0,
            RasterFx::Feather { .. } => true,
            _ => false,
        });
        (!soft).then_some(255.0)
    }

    /// The least written opacity of the fills and strokes in `art`, including group and member
    /// opacity. Hidden or shapeless art is skipped. Returns zero if opacity depends on an authored
    /// mask or on translucent content such as a raster gradient, type, brush art, a symbol, or a live object.
    fn least_opacity(&self, art: &Node) -> f64 {
        let mut least = 1.0_f64;
        let mut nodes = vec![(art, 1.0)];
        while let Some((n, around)) = nodes.pop() {
            let around = around * written_opacity(n.opacity);
            if paints_nothing(n) || shapeless(n) || around <= 0.0 {
                continue;
            }
            if masked(n) {
                return 0.0;
            }
            match &n.kind {
                NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => nodes.extend(children.iter().map(|c| (&**c, around))),
                NodeKind::Path { .. } | NodeKind::Compound { .. } => {}
                _ if self.holds(&[n], false, true, translucent) => return 0.0,
                _ => {
                    least = least.min(around);
                    continue;
                }
            }
            for opacity in n.appearance.items.iter().filter(|i| item_paints(i)).filter_map(|i| self.least_item_opacity(n, i)) {
                least = least.min(around * opacity);
            }
        }
        least
    }

    /// The least written opacity of the fill or stroke `i` of `n`, including its gradient stops.
    /// Returns `None` for transparent paint and zero for unknown opacity.
    fn least_item_opacity(&self, n: &Node, i: &AppearanceItem) -> Option<f64> {
        let row_opacity = written_opacity(i.opacity());
        if row_opacity <= 0.0 {
            return None;
        }
        let plain = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. });
        let brush = match i {
            AppearanceItem::Stroke(s) => self.brushes.stroke(self.doc, s).map(|b| (s, b)),
            AppearanceItem::Fill(_) => None,
        };
        if clear_gradient(i.paint()) && brush.as_ref().is_none_or(|(_, b)| !b.has_art()) {
            return vectorcraft_effects::item_paints_without_input(i).then_some(0.0);
        }
        let opacity = row_opacity * least_stop(i);
        let faint_brush = brush
            .as_ref()
            .is_some_and(|(s, b)| opacity < 1.0 || self.brush_art_matches(n, s, b, |tile| self.holds(&[tile], false, true, translucent)));
        Some(if faint_brush || (opacity < 1.0 && !plain) { 0.0 } else { opacity })
    }
}
