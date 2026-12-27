//! POINT entities as the marks the drawing shows its points with (`$PDMODE` and `$PDSIZE`).

use craft_geom::{Affine, Point};
use kurbo::BezPath;

use super::curve;
use super::entity::{Converter, Geom, Item, Props, Shade, line, transformed};

const UNSIZED_POINTS: &str = "point marks sized relative to a view come in as dots in blocks, in layouts and where the drawing stores no view";

impl Converter {
    /// A point at `at`, its mark turned `angle` degrees clockwise. The marks are drawn at the
    /// lineweight without a linetype.
    pub(super) fn mark(&mut self, at: Point, angle: f64, own: &Props) -> Vec<Item> {
        let mode = self.points.mode;
        let (figure, frame) = (mode & 7, mode & (32 | 64));
        let size = if self.in_block { self.points.fixed() } else { self.points.size };
        // A mode that names no figure shows the dot.
        let sized = matches!(figure, 2..=4) || frame != 0;
        if sized && size.is_none() {
            self.warn(UNSIZED_POINTS);
        }
        let mut out = vec![];
        if !matches!(figure, 1..=4) || (sized && size.is_none()) {
            let mut dot = BezPath::new();
            line(&mut dot, &[at, at], false);
            out.push(Item::new(own, Geom::Shaded { bp: dot, shade: Shade::Pattern { dots: true } }));
        }
        let Some(size) = size.filter(|_| sized) else { return out };
        // In units of the size, around the point: the plus and the cross reach past the frame.
        let mut bp = BezPath::new();
        let mut stroke = |a: (f64, f64), b: (f64, f64)| line(&mut bp, &[Point::from(a), Point::from(b)], false);
        match figure {
            2 => {
                stroke((-1.0, 0.0), (1.0, 0.0));
                stroke((0.0, -1.0), (0.0, 1.0));
            }
            3 => {
                stroke((-1.0, -1.0), (1.0, 1.0));
                stroke((-1.0, 1.0), (1.0, -1.0));
            }
            4 => stroke((0.0, 0.0), (0.0, 0.5)),
            _ => {}
        }
        if frame & 64 != 0 {
            line(&mut bp, &[(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].map(Point::from), true);
        }
        if frame & 32 != 0
            && let Some(circle) = curve::arc(Point::ZERO, 0.5, 0.0, std::f64::consts::TAU)
        {
            bp.extend(circle);
        }
        let place = Affine::translate(at.to_vec2()) * Affine::rotate(-angle.to_radians()) * Affine::scale(size);
        out.push(Item::new(own, Geom::Shaded { bp: transformed(bp, place), shade: Shade::Pattern { dots: false } }));
        out
    }
}
