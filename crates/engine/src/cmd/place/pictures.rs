//! The pictures in the text of a placed Word document ([`super::docx`], [`super::doc`]), as inline
//! graphics.
//!
//! Each picture is one character of the text ([`TextRun::inline`]) that shows a symbol of the
//! document, named "Picture", "Picture 2" and so on. The symbol holds the picture at the size the
//! file gives it, cropped, flipped and turned as the file says, and has the file's opacity as its
//! object opacity. The same picture shown several times is one symbol, and pictures of the same
//! file share its art.
//!
//! These placement rules are VectorCraft's own:
//!
//! - A picture stands on the baseline of its line, and the line's leading makes room for it.
//! - A picture larger than the frame leaves room for (its width less the paragraph's indents, which
//!   a line's height must stay under as well, and its height) is scaled down to fit, and so is one
//!   taller than the largest leading makes room for.
//! - One that is the marker of a list is scaled down to the marker's type size when it is taller.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::Size;
use vectorcraft_doc::text::{INLINE_MAX_SCALE, LEADING};
use vectorcraft_doc::{CharPosition, CharStyle, DocSetup, InlineArt, ParaStyle, Symbol, TextRun};

use super::{Affine, Document, Loaded, Node, NodeKind, Rect, Result, build, clip_path, placed};
use crate::cmd::docsetup::position_in;
use crate::cmd::unique_name_from;

/// The base name of the symbols pictures are kept in.
const NAME: &str = "Picture";
/// The part of the room for a picture that it takes at most: a line must have more room than it is
/// tall.
const FILL: f64 = 0.999;
/// How far from a symbol's origin a picture's art may reach, what its crop hides included, in
/// points: within the coordinates of a standard canvas, however the picture is turned.
const MAX_REACH: f64 = crate::MAX_COORD / 4.0;

/// How a picture shows its art.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Picture {
    /// The art's number in [`Pictures::art`].
    pub(super) art: usize,
    /// The width and height before it is turned, in points. None: the art's natural size.
    pub(super) size: Option<(f64, f64)>,
    /// The parts of the art's width and height left out at the left, top, right and bottom. A
    /// negative one adds space.
    pub(super) crop: [f64; 4],
    /// The clockwise turn about the center, in degrees.
    pub(super) turn: f64,
    /// Mirrored left to right, and top to bottom.
    pub(super) flip: (bool, bool),
    /// From 0, which shows nothing, to 1.
    pub(super) opacity: f32,
}

/// A file that pictures show.
pub(super) struct Source {
    pub(super) loaded: Loaded,
    /// Turns the art, as it is loaded, the way the file stores it: a photo is loaded as its camera
    /// was held, and a document's sizes, crops and turns are of the pixels as they are stored.
    pub(super) stored: Affine,
    /// About how many bytes a copy of the art takes. The copies of an image share its pixels.
    pub(super) copy: u64,
}

/// The pictures of a text.
#[derive(Default)]
pub(super) struct Pictures {
    /// The files the pictures show, each read once.
    pub(super) art: Vec<Source>,
    /// The different pictures.
    pub(super) pictures: Vec<Picture>,
    /// The number in `pictures` of the picture each inline graphic of the text shows, in order.
    pub(super) shown: Vec<usize>,
    /// The places in `shown` of the ones that are the marker of a list.
    pub(super) markers: HashSet<usize>,
}

impl Pictures {
    /// Adds the pictures to `d` as symbols, and shows them in the inline graphics of `runs`, whose
    /// paragraphs have the attributes `paras` and which fill `frame`.
    pub(super) fn place(self, d: &mut Document, runs: &mut [TextRun], paras: &[ParaStyle], frame: Rect) -> Result<()> {
        if self.shown.is_empty() {
            return Ok(());
        }
        let mut art = vec![];
        for Source { loaded, stored, .. } in self.art {
            let natural = stored.transform_rect_bbox(loaded.natural);
            let node = placed(build(d, loaded, None)?, stored);
            let (boxes, mut extent) = (d.symbol_boxes(), natural);
            node.walk(&mut |n| {
                if let Some(bounds) = n.geometric_bounds_with(&boxes) {
                    extent = extent.union(bounds);
                }
            });
            art.push((node, natural, extent));
        }
        let mut taken: HashSet<String> = d.symbols.iter().map(|s| s.name.clone()).collect();
        let (mut next, mut names, mut scales) = (HashMap::new(), vec![], vec![]);
        for picture in &self.pictures {
            let Some((node, natural, extent)) = art.get(picture.art) else { continue };
            // A name the document keeps a natural size for would draw this symbol at that size.
            let name = unique_name_from(NAME, &mut next, |n| taken.contains(n) || d.symbol_natural_xf(n) != Affine::IDENTITY);
            let (drawn, reduced) = picture.drawn(d, node, *natural, *extent);
            d.symbols.push(Symbol { name: name.clone(), art: Arc::new(drawn), dynamic: false });
            taken.insert(name.clone());
            names.push(name);
            scales.push(reduced);
        }
        let bounds = d.inline_art_bounds_for(names.iter().map(String::as_str));
        let descents = descents(runs, &d.setup);
        let (mut shown, mut para) = (self.shown.into_iter().enumerate(), 0);
        for run in runs {
            let Some(inline) = &mut run.inline else {
                para += run.text.matches('\n').count();
                continue;
            };
            let Some((nth, i)) = shown.next() else { break };
            if let (Some(name), Some(&bounds), Some(&reduced)) = (names.get(i), bounds.get(i), scales.get(i)) {
                inline.symbol.clone_from(name);
                inline.bounds = bounds;
                let indents = paras.get(para).map_or(0.0, indents);
                let descent = |para: Option<usize>| para.and_then(|p| descents.get(p)).copied().unwrap_or_default();
                let (own, before) = (descent(Some(para)), descent(para.checked_sub(1)));
                let Some(mut size) = bounds.map(|b| b.size() / reduced) else { continue };
                if self.markers.contains(&nth) && size.height > run.style.size {
                    size = size * (run.style.size / size.height);
                }
                stand_on_baseline(inline, size, &mut run.style, (frame.width() - indents, frame.height()), (own, own.max(before)));
            }
        }
        Ok(())
    }
}

/// The inline graphic of a picture among text of the formatting `style`, which raises or lowers it
/// and draws no line through or under it. Its size and symbol are known when it is placed.
pub(super) fn run(style: CharStyle) -> TextRun {
    let art = InlineArt { baseline_shift: style.baseline_shift, ..InlineArt::new("") };
    let plain = CharPosition::Normal;
    TextRun::inline(art, CharStyle { baseline_shift: 0.0, underline: false, strikethrough: false, small_caps: None, position: plain, ..style })
}

/// How far the characters and pictures of each paragraph of `runs` reach below the baseline at most,
/// subscripts in the proportions of `setup`.
fn descents(runs: &[TextRun], setup: &DocSetup) -> Vec<f64> {
    let mut faces: HashMap<(&str, &str), f64> = HashMap::new();
    let (mut descents, mut para) = (vec![0.0_f64], 0);
    for run in runs {
        let style = &run.style;
        let per_em = *faces.entry((&style.font_family, &style.font_style)).or_insert_with(|| descent_per_em(style));
        let lowered = run.inline.as_ref().map_or(0.0, |art| -art.baseline_shift);
        let (scale, shift) = position_in(setup, style.position).scale_shift(style.size);
        let descent = (per_em * style.size).max(per_em * style.size * scale - style.baseline_shift - shift).max(lowered);
        for (i, text) in run.text.split('\n').enumerate() {
            if i > 0 {
                para += 1;
                descents.push(0.0);
            }
            if let Some(d) = descents.get_mut(para).filter(|_| !text.is_empty()) {
                *d = d.max(descent);
            }
        }
    }
    descents
}

/// How far the characters of type in `style` reach below the baseline, in ems.
fn descent_per_em(style: &CharStyle) -> f64 {
    vectorcraft_text::FontDb::global().style_face(style).map_or(0.2, |f| f.vertical_metrics().1 / f.units_per_em())
}

/// The width a paragraph's indents take from its lines at most.
fn indents(p: &ParaStyle) -> f64 {
    p.laid_out_left_indent().max(0.0) + p.right_indent.max(0.0) + p.first_line_indent.max(0.0)
}

/// Gives the inline graphic `art` the size `size`, scaled down to a line `room` wide in a frame
/// `height` tall, its bottom on the baseline raised by `art.baseline_shift`, and `style` the size
/// and leading that takes. `below` is how far the characters on its line reach below the baseline,
/// and `before` that of its line and the line before it.
fn stand_on_baseline(art: &mut InlineArt, size: Size, style: &mut CharStyle, (room, height): (f64, f64), (below, before): (f64, f64)) {
    let raise = art.baseline_shift;
    let above = |v: f64| (v - raise.max(0.0)).max(1.0);
    // A tall picture's own type size can be larger than it was.
    let below = below.max(-raise).max(height / INLINE_MAX_SCALE * descent_per_em(style));
    let tall = above(room).min(above(height - below));
    // No leading makes room for a picture taller than this.
    let tall = tall.min((*LEADING.end() - raise - before).max(1.0));
    let k = 1f64.min(FILL * room.max(1.0) / size.width.max(f64::MIN_POSITIVE)).min(FILL * tall / size.height);
    let h = size.height * k;
    style.size = style.size.max(h / INLINE_MAX_SCALE);
    art.scale = h / style.size;
    let face = vectorcraft_text::FontDb::global().style_face(style);
    let cap = face.map_or(0.7, |f| f.cap_height() / f.units_per_em()) * style.size;
    // The art is centered on the middle of the capitals.
    art.baseline_shift = (h - cap) / 2.0 + raise;
    let leading = style.effective_leading().max(h + raise + before);
    style.leading = Some(leading.clamp(*LEADING.start(), *LEADING.end()));
}

impl Picture {
    /// The picture as one object of `d` centered on the origin: `art`, whose natural box is
    /// `natural` and whose objects, cropped ones included, reach over `extent`, at the picture's
    /// size, and 1. Art that would reach past [`MAX_REACH`] is reduced to it, and the scale it is
    /// at is returned: the inline graphic makes up for it.
    fn drawn(&self, d: &mut Document, art: &Node, natural: Rect, extent: Rect) -> (Node, f64) {
        let [l, t, r, b] = self.crop;
        let (across, down) = (1.0 - l - r, 1.0 - t - b);
        let (w, h) = self.size.unwrap_or((natural.width() * across, natural.height() * down));
        // The whole art's size when the part that shows is `w` by `h`.
        let (full_w, full_h) = (w / across, h / down);
        let scale = |to: f64, from: f64| if from > 0.0 { to / from } else { 1.0 };
        let fit = Affine::translate((-w / 2.0 - l * full_w, -h / 2.0 - t * full_h))
            * Affine::scale_non_uniform(scale(full_w, natural.width()), scale(full_h, natural.height()))
            * Affine::translate((-natural.x0, -natural.y0));
        let all = fit.transform_rect_bbox(extent);
        let reach = [all.x0, all.y0, all.x1, all.y1].into_iter().fold(0.0, |far: f64, v| far.max(v.abs()));
        let k = if reach > MAX_REACH { MAX_REACH / reach } else { 1.0 };
        let (w, h, fit) = (w * k, h * k, Affine::scale(k) * fit);
        let mut node = placed(d.reid(art), fit);
        let name = node.name.clone();
        if self.crop != [0.0; 4] {
            let shape = clip_path(d.alloc_id(), Rect::new(-w / 2.0, -h / 2.0, w / 2.0, h / 2.0));
            node = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(shape), Arc::new(node)], clip: true });
        }
        let side = |mirrored: bool| if mirrored { -1.0 } else { 1.0 };
        let turn = Affine::rotate(self.turn.to_radians()) * Affine::scale_non_uniform(side(self.flip.0), side(self.flip.1));
        if turn != Affine::IDENTITY {
            node = placed(node, turn);
        }
        node.name = name;
        node.opacity *= self.opacity;
        (node, k)
    }
}
