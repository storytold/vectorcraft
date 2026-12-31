//! The Inner Glow filter. The canvas's glow follows the object's outline, whatever the opacity of its
//! paint, and a filter only has the object's alpha.

use super::drawn::{DrawnPlace, DrawnSearch};
use super::nodes::{drawn_members, item_paints, node_appearances, paints_nothing, shapeless};
use super::paint::{blurs, filters_paint_silhouette, has_halo, pixel_gradient, sd};
use super::{AppearanceItem, Arc, BlendMode, CharStyle, GradientKind, Node, NodeKind, Paint, Writer, blend_css, fmt_num};
use vectorcraft_effects::RasterFx;

/// The primitives of an Inner Glow whose color `flood` paints, blurred by `blur` points. `gain`
/// multiplies the object's alpha into the silhouette that the glow follows ([`Writer::glow_gain`]). The
/// glow blends with the object with `mode`, as on the canvas.
pub(super) fn inner_glow_filter(blur: f64, center: bool, flood: &str, gain: Option<&str>, mode: BlendMode) -> String {
    let paint = glow_paint(blur, center, flood, gain);
    match mode {
        BlendMode::Normal => format!("{paint}{GLOW_OVER_ART}"),
        _ => format!("{paint}<feBlend in=\"paint\" in2=\"SourceGraphic\" mode=\"{}\"/>", blend_css(mode)),
    }
}

/// The last primitive of an Inner Glow with the Normal blend mode, which puts what [`glow_paint`] made
/// over the art.
pub(crate) const GLOW_OVER_ART: &str = r#"<feMerge><feMergeNode in="SourceGraphic"/><feMergeNode in="paint"/></feMerge>"#;

/// The primitives of [`inner_glow_filter`] that make the glow alone.
pub(super) fn glow_paint(blur: f64, center: bool, flood: &str, gain: Option<&str>) -> String {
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
    format!("{silhouette}{source}{flood}<feComposite in2=\"glow\" operator=\"in\"/><feComposite in2=\"{alpha}\" operator=\"in\" result=\"paint\"/>")
}

/// `opacity` as the file has it.
pub(super) fn written_opacity(opacity: f32) -> f64 {
    fmt_num(f64::from(opacity), 3).parse().unwrap_or(0.0)
}

/// Does `paint` have a color that isn't written as opaque? The art of a pattern is left out.
fn see_through(paint: &Paint) -> bool {
    gradient_opacity_matches(paint, |opacity| opacity < 1.0)
}

/// Whether `matches` takes the written opacity of a stop or point of the gradient `paint`.
fn gradient_opacity_matches(paint: &Paint, matches: impl Fn(f64) -> bool) -> bool {
    let Paint::Gradient(g) = paint else { return false };
    match g.freeform.as_ref().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) {
        Some(freeform) => freeform.points.iter().any(|p| matches(written_opacity(p.opacity))),
        None => g.gradient.stops.iter().any(|s| matches(written_opacity(s.opacity))),
    }
}

fn clear_gradient(paint: &Paint) -> bool {
    see_through(paint) && !gradient_opacity_matches(paint, |opacity| opacity > 0.0)
}

/// Does `paint` at `opacity` paint something that isn't opaque?
fn faint(paint: &Paint, opacity: f32) -> bool {
    let opacity = written_opacity(opacity);
    opacity > 0.0 && !clear_gradient(paint) && (opacity < 1.0 || see_through(paint))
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
    /// soft edges. The glow of an object whose art holds such effects starts at the object's outline
    /// instead where it has one ([`Writer::silhouette`]).
    pub(super) fn glow_gain(&self, n: &Node, item: Option<&AppearanceItem>, before: &[RasterFx]) -> Option<f64> {
        if matches!(n.kind, NodeKind::Image(_)) || filters_paint_silhouette(before) {
            return None;
        }
        let least = match item {
            Some(i) => {
                let translucent = |n: &Node, at: DrawnPlace| self.translucent(n, at);
                self.least_item_opacity(n, i, &DrawnSearch::new(&translucent))?
            }
            None => {
                // The object's own opacity and mask apply after the filter.
                let mut art = n.clone();
                art.opacity = 1.0;
                art.extras_mut().mask = None;
                art.appearance.effects.clear();
                self.least_opacity(art)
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
        let soft = self.filter_input_holds(n, item, |f| blurs(f) || matches!(f, RasterFx::Feather { .. }));
        (!soft).then_some(255.0)
    }

    /// The least written opacity of the fills and strokes in `art`, including group and member
    /// opacity. Hidden or shapeless art is skipped. Returns zero if opacity depends on an authored
    /// mask or on translucent content such as a raster gradient, type, pattern or brush art, a symbol,
    /// or a live object.
    fn least_opacity(&self, art: Node) -> f64 {
        let translucent = |n: &Node, at: DrawnPlace| self.translucent(n, at);
        let search = DrawnSearch::new(&translucent);
        let mut least = 1.0_f64;
        let mut nodes = vec![(Arc::new(art), 1.0)];
        while let Some((n, around)) = nodes.pop() {
            let around = around * written_opacity(n.opacity);
            if paints_nothing(&n) || shapeless(&n) || around <= 0.0 {
                continue;
            }
            if masked(&n) {
                return 0.0;
            }
            match &n.kind {
                NodeKind::Group { .. } | NodeKind::Layer { .. } => nodes.extend(drawn_members(&n).into_iter().rev().map(|c| (c, around))),
                NodeKind::Path { .. } | NodeKind::Compound { .. } => {}
                _ if self.draws(&n, &translucent) => return 0.0,
                _ => {
                    least = least.min(around);
                    continue;
                }
            }
            for opacity in n.appearance.items.iter().filter(|i| item_paints(i)).filter_map(|i| self.least_item_opacity(&n, i, &search)) {
                least = least.min(around * opacity);
            }
            // `search` finds shared art only once.
            if least <= 0.0 {
                return 0.0;
            }
        }
        least
    }

    /// The least written opacity of the fill or stroke `i` of `n`, including its gradient stops, unless
    /// its brush has art of its own, which leaves them out. Returns `None` for transparent paint and zero
    /// for unknown opacity, as when `search`, for translucent art, finds some in its pattern or brush. A
    /// pattern written as one paint counts with the opacity of that paint.
    fn least_item_opacity(&self, n: &Node, i: &AppearanceItem, search: &DrawnSearch) -> Option<f64> {
        let row_opacity = written_opacity(i.opacity());
        if row_opacity <= 0.0 {
            return None;
        }
        let plain = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. });
        let brush = match i {
            AppearanceItem::Stroke(s) => self.brushes.stroke(self.doc, s),
            AppearanceItem::Fill(_) => None,
        };
        let own_art = brush.as_ref().is_some_and(|b| b.has_art());
        if !own_art && clear_gradient(i.paint()) {
            return vectorcraft_effects::item_paints_without_input(i).then_some(0.0);
        }
        let stand_in = if own_art { None } else { self.pattern_stand_in(i.paint(), DrawnPlace::default()) };
        let (opacity, faint_art) = match stand_in {
            Some(found) => {
                let opacity = written_opacity(i.opacity() * found.opacity);
                if found.paint.is_none() || opacity <= 0.0 {
                    return vectorcraft_effects::item_paints_without_input(i).then_some(0.0);
                }
                (opacity, false)
            }
            None => {
                let opacity = if own_art { row_opacity } else { row_opacity * least_stop(i) };
                (opacity, self.paint_draws(n, i, DrawnPlace::default(), search))
            }
        };
        let unknown = opacity < 1.0 && (brush.is_some() || !plain) || faint_art;
        Some(if unknown { 0.0 } else { opacity })
    }

    /// Whether `i`, at `at`, is a stroke that draws the art of its brush. That art leaves out the paint of
    /// the stroke, but not its opacity.
    fn draws_brush_art(&self, i: &AppearanceItem, at: DrawnPlace) -> bool {
        let AppearanceItem::Stroke(s) = i else { return false };
        !at.in_brush && self.brushes.stroke(self.doc, s).is_some_and(|b| b.has_art())
    }

    /// Whether the fill or stroke `i`, at `at`, draws anything: not at an opacity written as 0, nor with
    /// a gradient that is clear all over, unless it draws brush art or its effects paint without it.
    pub(super) fn item_draws(&self, i: &AppearanceItem, at: DrawnPlace) -> bool {
        item_paints(i)
            && written_opacity(i.opacity()) > 0.0
            && (!clear_gradient(i.paint()) || self.draws_brush_art(i, at) || vectorcraft_effects::item_paints_without_input(i))
    }

    /// Is `n` itself, a mask on it, or one of its fills, strokes or characters that paint, not opaque?
    /// The art in `n` and in its patterns and brushes, and the pixels of an image, are left out.
    fn translucent(&self, n: &Node, at: DrawnPlace) -> bool {
        // Characters without a fill keep an opacity for it, which paints nothing.
        let faint_style =
            |st: &CharStyle| (!st.fill.is_none() && faint(&st.fill, st.fill_opacity)) || (st.has_stroke() && faint(&st.stroke, st.stroke_opacity));
        let faint_item = |i: &AppearanceItem| {
            let paint = if self.draws_brush_art(i, at) { &Paint::None } else { i.paint() };
            item_paints(i) && faint(paint, i.opacity())
        };
        written_opacity(n.opacity) < 1.0
            || masked(n)
            || node_appearances(n).any(|ap| ap.items.iter().any(faint_item))
            || !self.drawn_styles(n, faint_style).is_empty()
    }
}
