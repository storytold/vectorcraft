//! The object on a white sheet of paper the size of its bounds, as Diffuse Glow and Glowing Edges
//! see it: a colored shape meets white at its outline, and a picture that fills its bounds meets
//! nothing at its border.

use super::PixelSpace;
use super::pixelate::Place;
use super::texture::straight;
use craft_geom::Point;

/// A pixel's colors (0..255, not premultiplied) on the paper; `None` where there is neither paper
/// nor any of the object.
pub(super) type Tone = Option<[u8; 3]>;

/// The tones of `px`, `w` pixels a row.
pub(super) fn tones(px: &[[u8; 4]], w: usize, space: &PixelSpace, place: &Place) -> Vec<Tone> {
    let half = 0.5 * space.size;
    // Where the object ends at its bounds, they may cut through the pixels this close to them. Those
    // cover the paper as much as the pixels just inside do: their own coverage would let white show
    // through and draw a line along the border of a picture.
    let cut = 0.75 * place.px;
    // The coverage of the pixel at `q` moved to `past` the bounds, on the sides it is close to.
    let coverage = |q: Point, past: f64| {
        let to = |v: f64, half: f64| if v.abs() > half - cut { (half + past).max(0.0).copysign(v) } else { v };
        let i = place.index(Point::new(to(q.x, half.x), to(q.y, half.y)))?;
        px.get(i).map(|p| f32::from(p[3]) / 255.0)
    };
    let (inside, outside) = (-1.25 * place.px, 1.25 * place.px);
    px.iter()
        .enumerate()
        .map(|(i, p)| {
            let q = place.at(i % w.max(1), i / w.max(1));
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
