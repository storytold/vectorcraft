//! The object on a white sheet of paper the size of its painted bounds, as Diffuse Glow and Glowing
//! Edges see it: a colored shape meets white at its outline, and a picture that fills its bounds
//! meets nothing at its border.

use super::PixelSpace;
use super::pixelate::Place;
use super::texture::straight;
use craft_geom::Point;

/// A pixel's colors (0..255, not premultiplied) on the paper; `None` where there is neither paper
/// nor any of the object.
pub(super) type Tone = Option<[u8; 3]>;

/// A pixel whose center lies less than this many pixels from the painted bounds may be cut by them.
const CUT: f64 = 0.75;
/// How many pixels inside and outside the bounds the coverage next to such a pixel is read.
const PAST: f64 = 1.25;

/// How many pixels from a pixel the coverage lies that decides its tone. The point read is up to
/// [`CUT`] + [`PAST`] pixels away along each axis of the object, in a pixel whose center is up to
/// half a pixel farther each way.
pub(super) const TONE_PIXELS: f64 = (CUT + PAST + 0.5) * std::f64::consts::SQRT_2;

/// The tones of `px`, `w` pixels a row.
pub(super) fn tones(px: &[[u8; 4]], w: usize, space: &PixelSpace, place: &Place) -> Vec<Tone> {
    let sheet = space.on_paint();
    let (half, middle) = (0.5 * sheet.size, sheet.center - space.center);
    // Where the object ends at its bounds, they may cut through the pixels this close to them. Those
    // cover the paper as much as the pixels just inside do: their own coverage would let white show
    // through and draw a line along the border of a picture.
    let cut = CUT * place.px;
    // The coverage of the pixel at `q` moved to `past` the bounds, on the sides it is close to.
    let coverage = |q: Point, past: f64| {
        let to = |v: f64, half: f64| if v.abs() > half - cut { (half + past).max(0.0).copysign(v) } else { v };
        let i = place.index(Point::new(to(q.x, half.x), to(q.y, half.y)) + middle)?;
        px.get(i).map(|p| f32::from(p[3]) / 255.0)
    };
    let (inside, outside) = (-PAST * place.px, PAST * place.px);
    px.iter()
        .enumerate()
        .map(|(i, p)| {
            let q = place.at(i % w.max(1), i / w.max(1)) - middle;
            // How far past the bounds the pixel's center lies (negative inside).
            let past = (q.x.abs() - half.x).max(q.y.abs() - half.y);
            match p[3] {
                0 => (past <= -cut).then_some([255; 3]),
                _ if past.abs() < cut && coverage(q, outside).unwrap_or(0.0) == 0.0 => {
                    let a = coverage(q, inside).unwrap_or(1.0);
                    Some(straight(*p).map(|v| (255.0 * (1.0 - a * (1.0 - v))).round() as u8))
                }
                a => Some([p[0], p[1], p[2]].map(|v| v.saturating_add(255 - a))),
            }
        })
        .collect()
}
