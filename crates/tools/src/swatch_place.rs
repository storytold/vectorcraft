//! How a swatch chosen as new art's fill or stroke lies on the art it paints.
//!
//! The fill and stroke of [`PaintDefaults`] have no place of their own: a gradient there keeps its
//! angle and fits each object it paints. A swatch also says what shape its gradient has, an aspect
//! and a focal point, and a pattern swatch takes the placement of the pattern it replaces.
//! [`SwatchPlaces`] holds that beside the paints, so each object takes the paint as it takes the
//! swatch itself.

use vectorcraft_color::{GradientGeom, GradientKind};
use vectorcraft_doc::GraphicStyle;

use super::{Paint, PaintDefaults};

/// How a swatch chosen as new art's fill or stroke lies on the art it paints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SwatchPlace {
    /// A pattern, which takes the placement of the pattern it replaces.
    Pattern,
    /// A gradient of kind `kind` with the aspect and the focal point of `geom`, which lies on the
    /// unit box.
    Gradient { kind: GradientKind, geom: GradientGeom },
}

impl SwatchPlace {
    /// How `paint` lies, a swatch placed on the unit box: `None` for one that every object takes as
    /// it takes a paint that is not a swatch.
    pub fn of(paint: &Paint) -> Option<Self> {
        match paint {
            Paint::Pattern { .. } => Some(Self::Pattern),
            Paint::Gradient(g) if !matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour) => {
                g.geom.map(|geom| Self::Gradient { kind: g.gradient.kind, geom })
            }
            _ => None,
        }
    }
}

/// [`SwatchPlace`] for the fill and the stroke of new art; `None` for one that is not a swatch or
/// that has no shape to keep.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SwatchPlaces {
    pub fill: Option<SwatchPlace>,
    pub stroke: Option<SwatchPlace>,
}

impl SwatchPlaces {
    /// The place of the fill (`fill`) or the stroke.
    pub fn slot_mut(&mut self, fill: bool) -> &mut Option<SwatchPlace> {
        if fill { &mut self.fill } else { &mut self.stroke }
    }

    /// Take what `from` holds for each paint taken from its [`PaintDefaults`], or changed since
    /// `left`.
    pub fn take(&mut self, from: &Self, left: &Self, fill: bool, stroke: bool) {
        if fill || from.fill != left.fill {
            self.fill = from.fill;
        }
        if stroke || from.stroke != left.stroke {
            self.stroke = from.stroke;
        }
    }
}

impl PaintDefaults {
    /// How the fill (`fill`) or stroke lies on the art it paints, while it is the paint that was
    /// chosen with that place: another kind of paint has none.
    pub fn swatch_place(&self, fill: bool) -> Option<SwatchPlace> {
        let (paint, place) = if fill { (&self.fill, self.places.fill) } else { (&self.stroke, self.places.stroke) };
        place.filter(|place| match (place, paint) {
            (SwatchPlace::Pattern, Paint::Pattern { .. }) => true,
            (SwatchPlace::Gradient { kind, .. }, Paint::Gradient(g)) => g.gradient.kind == *kind && g.geom.is_none(),
            _ => false,
        })
    }

    /// The fill (`fill`) or stroke with the shape its swatch gives it: such a gradient is placed on
    /// the unit box at the paint's angle, and any other paint is returned as it is.
    pub fn shown(&self, fill: bool) -> Paint {
        let paint = if fill { &self.fill } else { &self.stroke };
        let (Some(SwatchPlace::Gradient { kind, geom }), Paint::Gradient(g)) = (self.swatch_place(fill), paint) else { return paint.clone() };
        let mut placed = GradientGeom { aspect: geom.aspect, ..GradientGeom::fit(kind, GraphicStyle::UNIT_BOX, g.angle) };
        placed.keep_focal_from(&geom);
        let mut shown = g.clone();
        shown.geom = Some(placed);
        Paint::Gradient(shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::{Gradient, GradientPaint};
    use vectorcraft_doc::ColorMode;

    fn radial(angle: f64) -> GradientPaint {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Radial, ..Gradient::default() });
        g.angle = angle;
        g
    }

    /// The radial `g` on the unit box, half as tall as it is wide.
    fn half(g: &GradientPaint) -> SwatchPlace {
        let geom = GradientGeom { aspect: 0.5, ..GradientGeom::fit(GradientKind::Radial, GraphicStyle::UNIT_BOX, g.angle) };
        SwatchPlace::Gradient { kind: GradientKind::Radial, geom }
    }

    fn aspect(paint: &Paint) -> Option<f64> {
        let Paint::Gradient(g) = paint else { return None };
        g.geom.map(|geom| geom.aspect)
    }

    #[test]
    fn a_swatch_shape_follows_the_angle_and_goes_with_another_choice() {
        let g = radial(0.0);
        let mut p = PaintDefaults::for_mode(ColorMode::Rgb);
        p.choose_placed(true, Paint::Gradient(Box::new(g.clone())), Some(half(&g)));
        assert_eq!(aspect(&p.shown(true)), Some(0.5));
        assert_eq!(aspect(&p.fill), None, "the current fill itself has no place");
        assert_eq!(p.shown(false), p.stroke, "the stroke has no swatch");

        let Paint::Gradient(fill) = &mut p.fill else { panic!("a gradient fill") };
        fill.angle = 90.0;
        let Paint::Gradient(shown) = p.shown(true) else { panic!("a gradient fill") };
        let turned = shown.geom.map(|geom| geom.angle_deg());
        assert!(turned.is_some_and(|a| (a - 90.0).abs() < 1e-9), "{turned:?}");

        p.choose(true, Paint::Gradient(Box::new(g)));
        assert_eq!(p.swatch_place(true), None, "a gradient chosen without a swatch has no shape to keep");
    }

    #[test]
    fn a_swatch_place_is_for_the_kind_of_paint_it_was_chosen_with() {
        let g = radial(0.0);
        let mut p = PaintDefaults::for_mode(ColorMode::Rgb);
        p.choose_placed(false, Paint::Gradient(Box::new(g.clone())), Some(half(&g)));
        p.stroke = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        assert_eq!(p.swatch_place(false), None, "a linear gradient");
        p.stroke = vectorcraft_doc::pattern::pattern_paint("Dots");
        assert_eq!(p.swatch_place(false), None, "a pattern");
        *p.places.slot_mut(false) = Some(SwatchPlace::Pattern);
        assert_eq!(p.swatch_place(false), Some(SwatchPlace::Pattern));
        p.reset(ColorMode::Rgb);
        assert_eq!(p.places, SwatchPlaces::default());
    }
}
