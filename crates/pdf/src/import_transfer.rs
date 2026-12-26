//! The transfer function (`/TR`) of a soft mask, which changes the mask's values. Opacity masks have
//! no such curve, so it goes into the colors of the mask's art: solid colors, gradient stops, mesh
//! points and pixels become the gray it gives for their luminance. When the function is a straight
//! line that is exact, as mixing the changed colors is then the same as changing the mix. A curve is
//! exact for opaque art except meshes, whose colors between the points don't follow it.

use std::collections::HashMap;

use vectorcraft_color::{BlendMode, Color, GradientStop, Paint};
use vectorcraft_doc::recolor::{ColorVisitor, Reach, recolor_node};
use vectorcraft_doc::{AppearanceItem, ImageBlob, Node, NodeKind, OpacityMask};

use crate::import_mask::luminance;

/// Warning: a transfer function couldn't be applied, or not exactly.
pub(crate) const TRANSFER_NOTE: &str = "the transfer function of a soft mask couldn't be applied exactly (blended, translucent or patterned art in the mask, or more functions or image pixels than an import reads), so its opacity can differ";

/// The most masks of an import whose function is read in full.
pub(crate) const MAX_READS: usize = 1024;

/// The most image pixels read for transfer functions in one import.
const MAX_MAPPED_PIXELS: u64 = 1 << 29;

/// Values closer than this, of 0 to 255, are the same: the table is rounded.
const LEVEL: f32 = 1.01;

/// The images made for the transfer functions of an import.
pub(crate) struct MappedImages {
    /// By the key of the image and the function's table, the key of the new one (`None`: the
    /// function leaves it as it is).
    made: HashMap<(String, [u8; 256]), Option<String>>,
    /// Whether each image looked at, by its key, is opaque.
    opaque: HashMap<String, bool>,
    /// How many more pixels to read: files can draw one large image through many functions.
    pixels_left: u64,
}

impl MappedImages {
    /// Whether repeating the pixel reads fits within the import's budget.
    pub(crate) fn can_read_again(&self) -> bool {
        self.pixels_left >= MAX_MAPPED_PIXELS.div_ceil(2)
    }

    /// Takes the pixels of `image` from those left to read. `false` when there are too few.
    fn take(&mut self, image: &ImageBlob) -> bool {
        let pixels = vectorcraft_doc::header_size(&image.bytes).map(|(w, h)| u64::from(w) * u64::from(h));
        let left = pixels.and_then(|pixels| self.pixels_left.checked_sub(pixels));
        self.pixels_left = left.unwrap_or(self.pixels_left);
        left.is_some()
    }

    /// Is `image`, of key `key`, opaque? It is read once, and counts as translucent when there are
    /// too few pixels left to read it.
    fn is_opaque(&mut self, key: &str, image: &ImageBlob) -> bool {
        if let Some(opaque) = self.opaque.get(key) {
            return *opaque;
        }
        if !self.take(image) {
            return false;
        }
        let opaque = image.is_opaque();
        self.opaque.insert(key.to_string(), opaque);
        opaque
    }
}

impl Default for MappedImages {
    fn default() -> Self {
        Self { made: HashMap::new(), opaque: HashMap::new(), pixels_left: MAX_MAPPED_PIXELS }
    }
}

/// A transfer function, sampled at the 256 values an 8-bit mask has.
#[derive(Clone)]
pub(crate) struct Transfer {
    table: [u8; 256],
    /// Only the values at its ends were read.
    rough: bool,
}

impl Transfer {
    /// Reads it with `apply`, which puts the function's values in place of the ones it gets; `left`
    /// is what is left of [`MAX_READS`]. Without any, it is the line between its ends.
    pub fn read(left: &mut usize, apply: impl Fn(&mut [u8])) -> Self {
        let mut table: [u8; 256] = std::array::from_fn(|i| u8::try_from(i).unwrap_or(u8::MAX));
        let rough = *left == 0;
        *left = left.saturating_sub(1);
        if rough {
            let mut ends = [0, u8::MAX];
            apply(&mut ends);
            let [low, high] = ends.map(f32::from);
            table = table.map(|v| (low + (high - low) * f32::from(v) / 255.0).round() as u8);
        } else {
            apply(&mut table);
        }
        Self { table, rough }
    }

    /// Were only the values at its ends read?
    pub fn is_rough(&self) -> bool {
        self.rough
    }

    /// Is it `line`, of values from 0 to 255?
    fn is(&self, line: impl Fn(f32) -> f32) -> bool {
        self.table.iter().zip(0u8..=u8::MAX).all(|(v, i)| (f32::from(*v) - line(f32::from(i))).abs() < LEVEL)
    }

    /// Does it leave every value as it is?
    pub fn is_identity(&self) -> bool {
        self.is(|v| v)
    }

    /// Does it invert the mask, which an opacity mask can too?
    pub fn inverts(&self) -> bool {
        self.is(|v| 255.0 - v)
    }

    /// The one value it gives for all.
    pub fn constant(&self) -> Option<f32> {
        let first = f32::from(self.table[0]);
        self.is(|_| first).then_some(first / 255.0)
    }

    fn is_straight(&self) -> bool {
        let [low, high] = [self.table[0], self.table[255]].map(f32::from);
        self.is(|v| low + (high - low) * v / 255.0)
    }

    /// This function of an inverted mask.
    pub fn of_inverted(mut self) -> Self {
        self.table.reverse();
        self
    }

    /// Its value for `v`, both 0 to 1.
    pub fn at(&self, v: f32) -> f32 {
        let v = v.clamp(0.0, 1.0) * 255.0;
        let i = v as usize;
        let [a, b] = [i, i + 1].map(|i| f32::from(self.table[i.min(255)]));
        (a + (b - a) * v.fract()) / 255.0
    }

    /// `c` as the gray it gives for its luminance, `c` itself when that is the same.
    fn color(&self, c: Color) -> Color {
        let v = luminance(&c);
        let new = self.at(v);
        if (new - v).abs() < 1e-3 { c } else { Color::gray(1.0 - new) }
    }

    /// Applies it to the art of `mask`, its images in `images` ([`MappedImages`]: `made`). `false`
    /// when that isn't exact.
    pub fn apply(&self, mask: &mut OpacityMask, images: &mut HashMap<String, ImageBlob>, made: &mut MappedImages) -> bool {
        let art = std::sync::Arc::make_mut(&mut mask.art);
        let straight = self.is_straight();
        let exact = follows(art, images, made, straight);
        let mut map = Mapping { transfer: self, straight, images, made, exact };
        recolor_node(art, Reach::ALL, &mut map);
        map.exact
    }
}

/// Does something in `n` blend, in an isolated group too?
pub(crate) fn blends(n: &Node) -> bool {
    n.blend != BlendMode::Normal
        || n.appearance.items.iter().any(|i| i.blend() != BlendMode::Normal)
        || n.children().is_some_and(|c| c.iter().any(|c| blends(c)))
}

/// Does changing the colors of `n` change what it paints by the function, when that is a straight
/// line (`straight`) or else a curve, which only opaque art follows?
fn follows(n: &Node, images: &HashMap<String, ImageBlob>, made: &mut MappedImages, straight: bool) -> bool {
    let paint = |p: &Paint| match p {
        Paint::Gradient(g) => straight || g.gradient.stops.iter().all(|s| s.opacity >= 0.999),
        _ => true,
    };
    let layer = |i: &AppearanceItem| (straight || i.opacity() >= 0.999) && paint(i.paint());
    (straight || (n.opacity >= 0.999 && n.extras().mask.is_none()))
        && n.appearance.items.iter().all(layer)
        && match &n.kind {
            // A curve isn't followed between the points.
            NodeKind::Mesh(_) => straight,
            // Pixels of tint 0 of an image in one ink are white, which no color of its holds.
            NodeKind::Image(_) if n.extras().colorize_opaque => false,
            NodeKind::Image(im) => straight || n.extras().colorize.is_some() || images.get(&im.key).is_some_and(|b| made.is_opaque(&im.key, b)),
            NodeKind::Text(t) => t.runs.iter().all(|r| paint(&r.style.fill) && paint(&r.style.stroke)),
            _ => n.children().is_none_or(|c| c.iter().all(|c| follows(c, images, made, straight))),
        }
}

/// Puts the values of a transfer function in the colors of a mask's art.
struct Mapping<'a> {
    transfer: &'a Transfer,
    /// [`Transfer::is_straight`].
    straight: bool,
    images: &'a mut HashMap<String, ImageBlob>,
    made: &'a mut MappedImages,
    exact: bool,
}

impl Mapping<'_> {
    /// The stops of a gradient between `a` and `b` that follow the function, at some of `steps`
    /// places: as few as keep within a level of it.
    fn stops_between(&self, a: &GradientStop, b: &GradientStop, steps: usize) -> Vec<GradientStop> {
        let at = |i: usize| i as f32 / steps as f32;
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let (from, to) = (luminance(&a.color), luminance(&b.color));
        let values: Vec<f32> = (0..=steps).map(|i| self.transfer.at(mix(from, to, at(i)))).collect();
        let mut kept = vec![];
        let mut spans = vec![(0, steps)];
        while let Some((i, j)) = spans.pop() {
            let off = |k: usize| (values[k] - mix(values[i], values[j], (k - i) as f32 / (j - i) as f32)).abs();
            let far = (i + 1..j).map(|k| (k, off(k))).max_by(|a, b| a.1.total_cmp(&b.1)).filter(|(_, off)| *off * 255.0 >= LEVEL);
            if let Some((k, _)) = far {
                kept.push(k);
                spans.extend([(i, k), (k, j)]);
            }
        }
        kept.sort_unstable();
        let stop = |i: usize| GradientStop {
            opacity: mix(a.opacity, b.opacity, at(i)),
            ..GradientStop::new(mix(a.offset, b.offset, at(i)), Color::gray(1.0 - values[i]))
        };
        kept.into_iter().map(stop).collect()
    }
}

impl ColorVisitor for Mapping<'_> {
    fn paint(&mut self, p: &mut Paint) -> bool {
        match p {
            Paint::Solid { color, swatch, tint } => {
                (*color, *swatch, *tint) = (self.color(*color), None, 1.0);
                true
            }
            Paint::Gradient(g) => {
                let stops = std::mem::take(&mut g.gradient.stops);
                // At most 256 stops are added to a gradient, however many it has.
                let steps = 256 / stops.len().max(2).saturating_sub(1);
                self.exact &= self.straight || steps > 1;
                for (i, s) in stops.iter().enumerate() {
                    let color = self.color(s.color);
                    g.gradient.stops.push(GradientStop { opacity: s.opacity, midpoint: s.midpoint, ..GradientStop::new(s.offset, color) });
                    if let Some(next) = stops.get(i + 1).filter(|next| !self.straight && steps > 1 && next.offset > s.offset) {
                        let between = self.stops_between(s, next, steps);
                        g.gradient.stops.extend(between);
                    }
                }
                g.swatch = None;
                true
            }
            Paint::Pattern { .. } => {
                // Its swatch can be used outside the mask.
                self.exact = false;
                false
            }
            Paint::None => false,
        }
    }

    fn color(&mut self, c: Color) -> Color {
        self.transfer.color(c)
    }

    fn image(&mut self, key: &str, embedded_profile: bool, _masked: bool) -> Option<String> {
        let at = (key.to_string(), self.transfer.table);
        if let Some(made) = self.made.made.get(&at) {
            return made.clone();
        }
        let source = self.images.get(key)?;
        if !self.made.take(source) {
            self.exact = false;
            return None;
        }
        let blob = source.map_colors(embedded_profile, |c| self.transfer.color(c));
        let new = blob.map(|b| {
            let key = b.content_key();
            self.images.insert(key.clone(), b);
            key
        });
        self.made.made.insert(at, new.clone());
        new
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use vectorcraft_doc::{ImageObject, NodeId};

    use super::*;

    /// An image drawn many times in the art of a mask is read once to tell if it is opaque and once
    /// for its new colors. An image past the pixels left to read keeps its colors and isn't exact.
    #[test]
    fn a_curve_reads_an_image_of_a_mask_once_and_within_the_pixels_left() {
        let mut images = HashMap::new();
        let mut art = |shade: u8, times: u64| {
            let raw = craft_image_codecs::Image::from_raw(
                2,
                2,
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U8,
                vec![shade; 4],
            )
            .unwrap();
            let png = ImageBlob::new("image/png", craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &Default::default()).unwrap());
            let key = png.content_key();
            images.insert(key.clone(), png);
            let image = |i: u64| {
                let im = ImageObject {
                    key: key.clone(),
                    width: 2,
                    height: 2,
                    xf: kurbo::Affine::IDENTITY,
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                Arc::new(Node::new(NodeId(100 + i), NodeKind::Image(Box::new(im))))
            };
            OpacityMask::new(Node::group(NodeId(99), (0..times).map(image).collect()), true)
        };
        let (mut repeated, mut other) = (art(128, 5), art(64, 1));
        let square = Transfer::read(&mut 1, |values| values.iter_mut().for_each(|v| *v = (u16::from(*v) * u16::from(*v) / 255) as u8));
        // Enough to read a 2 x 2 image twice.
        let mut made = MappedImages { pixels_left: 8, ..Default::default() };
        let keys = |m: &OpacityMask| -> Vec<String> {
            let key = |n: &Arc<Node>| if let NodeKind::Image(im) = &n.kind { im.key.clone() } else { String::new() };
            m.art.children().unwrap().iter().map(key).collect()
        };
        let before = (keys(&repeated), keys(&other));
        assert!(square.apply(&mut repeated, &mut images, &mut made), "one image, however often it is drawn");
        let now = keys(&repeated);
        assert!(now[0] != before.0[0] && now.iter().all(|k| *k == now[0]), "{now:?}");
        assert!(!square.apply(&mut other, &mut images, &mut made), "no pixels are left for another image");
        assert_eq!(keys(&other), before.1);
    }
}
