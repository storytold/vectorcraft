//! The numbers of a live heart, arrow or gear (#3865): what `shape.heart`, `shape.arrow` and
//! `shape.gear` draw, kept so that they stay editable after drawing ([`LiveShape::Figure`]). The
//! outlines are the Parametric Shape Tool's ([`ParametricShape`]), drawn in the figure's box.

use craft_geom::{Affine, PathData, Point};
use craft_pathops::addons::pathtools::shapes::{MAX_COUNT, MIN_COUNT, ParametricShape, ShapeKind, ValueRange};
use serde::{Deserialize, Serialize};

use super::LiveShape;

/// A figure's own numbers. An arrow's shaft and head and a gear's tooth height are fractions of
/// its box (the commands take percents), in the ranges [`Figure::ranges`] gives. Values read from
/// a file are clamped into them ([`Figure::clamped`]).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "figure", rename_all = "lowercase", from = "FigureWire")]
pub enum Figure {
    Heart,
    Arrow {
        /// The shaft's thickness, of the height.
        shaft: f64,
        /// The head's length, of the width.
        head: f64,
    },
    Gear {
        /// [`MIN_COUNT`] to [`MAX_COUNT`].
        teeth: u32,
        /// How far the teeth stand out, of the radius.
        depth: f64,
    },
}

/// [`Figure`] as a file has it, before clamping.
#[derive(Deserialize)]
#[serde(tag = "figure", rename_all = "lowercase")]
enum FigureWire {
    Heart,
    Arrow { shaft: f64, head: f64 },
    Gear { teeth: u32, depth: f64 },
}

impl From<FigureWire> for Figure {
    fn from(w: FigureWire) -> Self {
        match w {
            FigureWire::Heart => Figure::Heart,
            FigureWire::Arrow { shaft, head } => Figure::Arrow { shaft, head },
            FigureWire::Gear { teeth, depth } => Figure::Gear { teeth, depth },
        }
        .clamped()
    }
}

/// The range and default of value `slot` of `kind` in the generator.
fn range(kind: ShapeKind, slot: usize) -> ValueRange {
    kind.values().get(slot).copied().flatten().unwrap_or(ValueRange { min: 0.0, max: 1.0, default: 0.0 })
}

/// `v` clamped into `r`, or its default when it isn't a number.
fn clamp(v: f64, r: ValueRange) -> f64 {
    if v.is_finite() { v.clamp(r.min, r.max) } else { r.default }
}

impl Figure {
    /// The arrow `shape.arrow` draws without values.
    pub fn arrow() -> Self {
        let [shaft, head] = Self::ranges_of(ShapeKind::Arrow).map(|r| r.default);
        Figure::Arrow { shaft, head }
    }

    /// The gear `shape.gear` draws without values.
    pub fn gear() -> Self {
        Figure::Gear { teeth: ShapeKind::Gear.default_count(), depth: range(ShapeKind::Gear, 0).default }
    }

    /// An arrow's shaft and head, or a gear's depth and (unused) second value, as the generator
    /// bounds them.
    fn ranges_of(kind: ShapeKind) -> [ValueRange; 2] {
        match kind {
            // The generator's `a` is the head and `b` the shaft.
            ShapeKind::Arrow => [range(kind, 1), range(kind, 0)],
            _ => [range(kind, 0), range(kind, 1)],
        }
    }

    /// The ranges of an arrow's shaft and head, and of a gear's depth (the commands, the tool and
    /// the panels take them in percent).
    pub fn ranges(&self) -> Vec<(&'static str, ValueRange)> {
        match self {
            Figure::Heart => vec![],
            Figure::Arrow { .. } => {
                let [shaft, head] = Self::ranges_of(ShapeKind::Arrow);
                vec![("shaft", shaft), ("head", head)]
            }
            Figure::Gear { .. } => vec![("depth", range(ShapeKind::Gear, 0))],
        }
    }

    /// The figure's name (the Layers panel's and the undo step's).
    pub fn label(&self) -> &'static str {
        match self {
            Figure::Heart => "Heart",
            Figure::Arrow { .. } => "Arrow",
            Figure::Gear { .. } => "Gear",
        }
    }

    /// The numbers as the outline uses them: each in its range, a value that isn't a number its
    /// default.
    pub fn clamped(self) -> Self {
        match self {
            Figure::Heart => Figure::Heart,
            Figure::Arrow { shaft, head } => {
                let [s, h] = Self::ranges_of(ShapeKind::Arrow);
                Figure::Arrow { shaft: clamp(shaft, s), head: clamp(head, h) }
            }
            Figure::Gear { teeth, depth } => {
                Figure::Gear { teeth: teeth.clamp(MIN_COUNT, MAX_COUNT), depth: clamp(depth, range(ShapeKind::Gear, 0)) }
            }
        }
    }

    /// The generator's shape 2 × 2 about the origin: a heart and a gear upright, an arrow
    /// pointing right.
    fn unit(&self) -> ParametricShape {
        let new = |kind| ParametricShape::new(kind, Point::ZERO, 2.0, 2.0);
        match self.clamped() {
            Figure::Heart => new(ShapeKind::Heart),
            // The generator's arrow points up: a quarter turn clockwise points it right.
            Figure::Arrow { shaft, head } => ParametricShape { rotation: 90.0, a: head, b: shaft, ..new(ShapeKind::Arrow) },
            Figure::Gear { teeth, depth } => ParametricShape { count: teeth, a: depth, ..new(ShapeKind::Gear) },
        }
    }

    /// The outline with its corners sharp in the `w` × `h` box with its top-left corner at the
    /// origin: a heart and a gear upright, an arrow pointing right.
    pub fn outline(&self, w: f64, h: f64) -> PathData {
        let mut path = self.unit().path().unwrap_or_default();
        path.transform(Affine::translate((w / 2.0, h / 2.0)) * Affine::scale_non_uniform(w / 2.0, h / 2.0));
        path
    }

    /// For each anchor of the outline of `self`, the anchor of `old`'s outline whose corner it
    /// takes the radius and kind of, when it changes from `old`: the same anchor while the
    /// outline keeps its anchors, a gear's tooth the same tooth.
    pub(crate) fn corners_from(&self, old: &Figure) -> Vec<Option<usize>> {
        let (was, now) = (old.outline(2.0, 2.0), self.outline(2.0, 2.0));
        let counts = |p: &PathData| p.subpaths.iter().map(|s| s.anchors.len()).collect::<Vec<_>>();
        if counts(&was) == counts(&now) {
            return (0..now.anchor_count()).map(Some).collect();
        }
        // A gear's teeth come in order from the top; a tooth past the old last one has no corners
        // to take.
        let starts = |p: &PathData| p.subpaths.iter().scan(0, |n, s| Some(std::mem::replace(n, *n + s.anchors.len()))).collect::<Vec<_>>();
        let (from, old_counts) = (starts(&was), counts(&was));
        now.subpaths
            .iter()
            .enumerate()
            .flat_map(|(si, s)| {
                let (first, len) = (from.get(si).copied(), old_counts.get(si).copied().unwrap_or(0));
                (0..s.anchors.len()).map(move |ai| first.filter(|_| ai < len).map(|f| f + ai))
            })
            .collect()
    }
}

impl LiveShape {
    /// A figure's numbers (None for other shapes).
    pub fn figure(&self) -> Option<Figure> {
        match self {
            LiveShape::Figure { figure, .. } => Some(*figure),
            _ => None,
        }
    }

    /// Give a figure the numbers `f` ([`Figure::clamped`]); a heart stays a heart, an arrow an
    /// arrow and a gear a gear. Where the outline gains or loses anchors (a gear's teeth), each
    /// corner keeps the radius and kind of the corner it stands for ([`Figure::corners_from`]), and
    /// a new corner takes the one all the corners shared, else none. False when nothing changed.
    pub fn set_figure(&mut self, f: Figure) -> bool {
        let f = f.clamped();
        let LiveShape::Figure { figure, radii, kinds, .. } = self else { return false };
        if std::mem::discriminant(figure) != std::mem::discriminant(&f) || *figure == f {
            return false;
        }
        let from = f.corners_from(figure);
        let old = figure.outline(2.0, 2.0).anchor_count();
        super::live_shape::remap(radii, old, &from);
        super::live_shape::remap(kinds, old, &from);
        *figure = f;
        true
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes::CornerKind;

    use super::*;

    fn live(figure: Figure) -> LiveShape {
        LiveShape::Figure { figure, w: 120.0, h: 80.0, xf: Affine::translate((20.0, 30.0)), radii: vec![], kinds: vec![], radii_relative: false }
    }

    fn inside(p: &PathData, w: f64, h: f64) -> bool {
        p.bounds().is_some_and(|b| b.x0 >= -1e-9 && b.y0 >= -1e-9 && b.x1 <= w + 1e-9 && b.y1 <= h + 1e-9)
    }

    #[test]
    fn each_figure_is_drawn_in_its_box() {
        for f in [Figure::Heart, Figure::arrow(), Figure::gear()] {
            let p = f.outline(120.0, 80.0);
            assert!(p.anchor_count() > 0 && inside(&p, 120.0, 80.0), "{f:?}: {:?}", p.bounds());
            assert!(p.subpaths.iter().all(|s| s.closed && s.signed_area() > 0.0), "{f:?}: closed and clockwise on the page");
        }
        // A heart and an arrow fill the box; the arrow's tip is half way down its right side.
        let b = Figure::Heart.outline(120.0, 80.0).bounds().unwrap();
        assert!(b.width() > 120.0 - 1e-6 && b.height() > 80.0 - 1e-6, "{b:?}");
        let arrow = Figure::arrow().outline(120.0, 80.0);
        assert!(arrow.anchors().any(|(_, _, a)| a.p.distance(Point::new(120.0, 40.0)) < 1e-9));
        // A box of no width draws nothing wider.
        assert!(inside(&Figure::gear().outline(0.0, 80.0), 0.0, 80.0));
    }

    #[test]
    fn the_numbers_change_the_outline() {
        let base = Figure::arrow().outline(120.0, 80.0);
        let thin = Figure::Arrow { shaft: 0.1, head: 0.4 }.outline(120.0, 80.0);
        let long = Figure::Arrow { shaft: 0.4, head: 0.8 }.outline(120.0, 80.0);
        assert!(thin.subpaths[0].area() < base.subpaths[0].area(), "a thinner shaft");
        assert_ne!(long, base);
        let teeth = |n| Figure::Gear { teeth: n, depth: 0.2 }.outline(100.0, 100.0).anchor_count();
        assert!(teeth(20) > teeth(12));
    }

    #[test]
    fn numbers_out_of_range_are_clamped_and_kept_from_a_file() {
        let wild = Figure::Arrow { shaft: 3.0, head: f64::NAN }.clamped();
        let Figure::Arrow { shaft, head } = wild else { panic!("an arrow") };
        let [s, h] = Figure::ranges_of(ShapeKind::Arrow);
        assert_eq!((shaft, head), (s.max, h.default));
        assert!(matches!(Figure::Gear { teeth: 1, depth: -5.0 }.clamped(), Figure::Gear { teeth: MIN_COUNT, .. }));
        let text = serde_json::to_string(&Figure::gear()).unwrap();
        assert_eq!(serde_json::from_str::<Figure>(&text).unwrap(), Figure::gear());
        let huge: Figure = serde_json::from_str(r#"{"figure":"gear","teeth":4000000000,"depth":0.2}"#).unwrap();
        assert!(matches!(huge, Figure::Gear { teeth: MAX_COUNT, .. }));
        assert!(serde_json::from_str::<Figure>(r#"{"figure":"cog"}"#).is_err());
    }

    #[test]
    fn a_live_figure_is_saved_flat_and_read_back() {
        let l = live(Figure::gear());
        assert_eq!(l.label(), "Gear");
        let v = serde_json::to_value(&l).unwrap();
        assert_eq!((&v["shape"], &v["figure"]), (&serde_json::json!("figure"), &serde_json::json!("gear")));
        assert!(v.get("radii").is_none() && v.get("kinds").is_none(), "{v}");
        assert_eq!(serde_json::from_value::<LiveShape>(v).unwrap(), l);
    }

    #[test]
    fn a_live_figure_transforms_with_its_box_and_keeps_its_numbers() {
        let mut l = live(Figure::arrow());
        let a = Affine::rotate(0.5) * Affine::scale_non_uniform(2.0, 0.5);
        let mut want = l.to_path();
        want.transform(a);
        assert!(!l.transform(a), "no corners to cut again");
        assert!(want.anchors().count() > 0);
        assert_eq!(l.to_path().anchors().count(), want.anchors().count());
        assert!(l.to_path().anchors().zip(want.anchors()).all(|((_, _, x), (_, _, y))| x.p.distance(y.p) < 1e-9));
        assert_eq!(l.figure(), Some(Figure::arrow()));
    }

    #[test]
    fn new_numbers_keep_the_kind_and_each_tooths_corners() {
        let mut l = live(Figure::gear());
        assert!(!l.set_figure(Figure::gear()), "the same numbers change nothing");
        assert!(!l.set_figure(Figure::arrow()), "a gear stays a gear");
        // The first tooth's tip rounded: with more teeth, the first tooth keeps it and no other
        // corner is rounded.
        let LiveShape::Figure { radii, kinds, .. } = &mut l else { panic!("a live gear") };
        *radii = vec![0.0, 3.0, 3.0];
        *kinds = vec![CornerKind::Round, CornerKind::Chamfer, CornerKind::Chamfer];
        assert!(l.set_figure(Figure::Gear { teeth: 20, depth: 0.2 }));
        let LiveShape::Figure { radii, kinds, .. } = &l else { panic!("a live gear") };
        assert_eq!(radii.len(), 80);
        assert_eq!(&radii[..3], &[0.0, 3.0, 3.0]);
        assert!(radii[3..].iter().all(|r| *r == 0.0));
        assert_eq!(kinds[1], CornerKind::Chamfer);
        // Every corner rounded: the new teeth are as round.
        let mut all = live(Figure::gear());
        if let LiveShape::Figure { radii, .. } = &mut all {
            *radii = vec![2.0; 48];
        }
        assert!(all.set_figure(Figure::Gear { teeth: 15, depth: 0.2 }));
        let LiveShape::Figure { radii, .. } = &all else { panic!("a live gear") };
        assert_eq!(radii.len(), 60);
        assert!(radii.iter().all(|r| *r == 2.0));
        // Other live shapes have no figure.
        let mut line = LiveShape::Line { a: Point::ZERO, b: Point::new(1.0, 1.0) };
        assert!(line.figure().is_none() && !line.set_figure(Figure::Heart));
    }
}
