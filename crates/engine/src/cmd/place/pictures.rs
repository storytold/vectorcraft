//! The pictures in the text of a placed Word document ([`vectorcraft_text_import`]), as inline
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
use vectorcraft_doc::{CharStyle, DocSetup, InlineArt, ParaStyle, Symbol, TextRun};
use vectorcraft_engine_art::position_in;
use vectorcraft_text_import::pictures::{self, LeftOut, Metafile, Picture, Pictures, Readers, Source};

use super::symbols::copied_bytes;
use super::{Affine, Art, Document, EngineError, Loaded, Node, NodeKind, Rect, Result, build, clip_path, fileio, on_artboard, placed};
use crate::cmd::unique_name_from;

/// The base name of the symbols pictures are kept in.
const NAME: &str = "Picture";
/// The part of the room for a picture that it takes at most: a line must have more room than it is
/// tall.
const FILL: f64 = 0.999;
/// How far from a symbol's origin a picture's art may reach, what its crop hides included, in
/// points: within the coordinates of a standard canvas, however the picture is turned.
const MAX_REACH: f64 = crate::MAX_COORD / 4.0;

/// The readers of the files that the pictures in a Word document show.
pub(super) const READERS: Readers = Readers { detect: |bytes| fileio::detect("", bytes).and_then(fileio::described), metafile };

/// The EMF, WMF or PICT picture `bytes` as vector art, with its frame.
fn metafile(format: &'static vectorcraft_engine_base::Format, bytes: &[u8]) -> std::result::Result<Metafile, LeftOut> {
    // Only this format's reader is used. Others, such as that of SVG, can read files outside the
    // package.
    let file = format!("picture.{}", format.id);
    if fileio::detect(&file, bytes).is_none_or(|f| f.id != format.id) {
        return Err(LeftOut::Format);
    }
    let read = fileio::load_with(&file, bytes, &fileio::LoadOptions::default()).map_err(|_| LeftOut::Unreadable)?;
    let mut doc = read.doc;
    let frame = doc.artboards.first().map(|a| a.rect).ok_or(LeftOut::Unreadable)?;
    let layers = std::mem::take(&mut doc.layers);
    let (nodes, _, _) = on_artboard(&doc.symbol_boxes(), &layers, frame, true);
    let copy = nodes.iter().map(copied_bytes).fold(0, u64::saturating_add);
    Ok(Metafile { src: Box::new(doc), nodes, frame, copy, warnings: read.warnings })
}

/// The art of a picture's file as that of a placed file.
fn placeable(file: pictures::Loaded) -> Result<Loaded> {
    let format = fileio::format(file.format.id).ok_or_else(|| EngineError::Other(format!("{}: unknown format `{}`", file.name, file.format.id)))?;
    let art = match file.art {
        pictures::Art::Image(img, clip) => Art::Image(img, clip),
        pictures::Art::Vector { src, nodes, clip } => Art::Vector { src, nodes, clip: Some(clip) },
    };
    Ok(Loaded { name: file.name, format, art, natural: file.natural, warnings: vec![], link: None, board: None })
}

/// Adds `pictures` to `d` as symbols, and shows them in the inline graphics of `runs`, whose
/// paragraphs have the attributes `paras` and which fill `frame`. Returns whether a blend's random keys
/// stayed live in a picture.
pub(super) fn place(pictures: Pictures, d: &mut Document, runs: &mut [TextRun], paras: &[ParaStyle], frame: Rect) -> Result<bool> {
    if pictures.shown.is_empty() {
        return Ok(false);
    }
    let mut random_blend_refused = false;
    let mut art = vec![];
    for Source { loaded, stored, .. } in pictures.art {
        let natural = stored.transform_rect_bbox(loaded.natural);
        let mut loaded = placeable(loaded)?;
        random_blend_refused |= loaded.art.settle_random();
        let (node, definition_blend_refused) = build(d, loaded, None, None)?;
        random_blend_refused |= definition_blend_refused;
        let node = placed(node, stored);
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
    for picture in &pictures.pictures {
        let Some((node, natural, extent)) = art.get(picture.art) else { continue };
        // A name the document keeps a natural size for would draw this symbol at that size.
        let name = unique_name_from(NAME, &mut next, str::to_string, |n| taken.contains(n) || d.symbol_natural_xf(n) != Affine::IDENTITY);
        let (drawn, reduced) = drawn(picture, d, node, *natural, *extent);
        d.symbols.push(Symbol { name: name.clone(), art: Arc::new(drawn), dynamic: false });
        taken.insert(name.clone());
        names.push(name);
        scales.push(reduced);
    }
    let bounds = d.inline_art_bounds_for(names.iter().map(String::as_str));
    let descents = descents(runs, &d.setup);
    let (mut shown, mut para) = (pictures.shown.into_iter().enumerate(), 0);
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
            if pictures.markers.contains(&nth) && size.height > run.style.size {
                size = size * (run.style.size / size.height);
            }
            stand_on_baseline(inline, size, &mut run.style, (frame.width() - indents, frame.height()), (own, own.max(before)));
        }
    }
    Ok(random_blend_refused)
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

/// `picture` as one object of `d` centered on the origin: `art`, whose natural box is
/// `natural` and whose objects, cropped ones included, reach over `extent`, at the picture's
/// size, and 1. Art that would reach past [`MAX_REACH`] is reduced to it, and the scale it is
/// at is returned: the inline graphic makes up for it.
fn drawn(picture: &Picture, d: &mut Document, art: &Node, natural: Rect, extent: Rect) -> (Node, f64) {
    let [l, t, r, b] = picture.crop;
    let (across, down) = (1.0 - l - r, 1.0 - t - b);
    let (w, h) = picture.size.unwrap_or((natural.width() * across, natural.height() * down));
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
    if picture.crop != [0.0; 4] {
        let shape = clip_path(d.alloc_id(), Rect::new(-w / 2.0, -h / 2.0, w / 2.0, h / 2.0));
        node = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(shape), Arc::new(node)], clip: true });
    }
    let side = |mirrored: bool| if mirrored { -1.0 } else { 1.0 };
    let turn = Affine::rotate(picture.turn.to_radians()) * Affine::scale_non_uniform(side(picture.flip.0), side(picture.flip.1));
    if turn != Affine::IDENTITY {
        node = placed(node, turn);
    }
    node.name = name;
    node.opacity *= picture.opacity;
    (node, k)
}

#[cfg(test)]
mod tests {
    use craft_geom::Anchor;
    use vectorcraft_metafile::Kind;

    use super::*;

    /// A metafile 100 by 100 points of `count` rectangles.
    fn rectangles(count: usize, kind: Kind) -> Vec<u8> {
        let mut s = crate::Session::new();
        s.execute("file.new", &serde_json::json!({"width": 100, "height": 100})).unwrap();
        for i in 0..count {
            s.execute("shape.rectangle", &serde_json::json!({"x": 10 * i, "y": 10, "width": 5, "height": 30})).unwrap();
        }
        vectorcraft_metafile::export(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 100.0, 100.0), kind).unwrap().bytes
    }

    #[test]
    fn a_metafile_costs_what_a_copy_of_its_art_takes() {
        for kind in [Kind::Emf, Kind::Wmf, Kind::Pict] {
            let read = |count: usize| {
                let bytes = rectangles(count, kind);
                let format = (READERS.detect)(&bytes).unwrap();
                assert_eq!(format.id, kind.id());
                (READERS.metafile)(format, &bytes).unwrap_or_else(|why| panic!("{kind:?} is left out: {why:?}"))
            };
            let (one, three) = (read(1), read(3));
            assert!(one.nodes.len() < three.nodes.len(), "{kind:?}");
            // Each rectangle is an object with four anchors or more.
            let least = |objects: usize| (objects * (size_of::<Node>() + 4 * size_of::<Anchor>())) as u64;
            assert!(one.copy >= least(1), "{kind:?}: {} bytes", one.copy);
            assert!(three.copy >= least(3) && three.copy > one.copy, "{kind:?}: {} bytes", three.copy);
        }
    }

    #[test]
    fn a_metafile_of_another_format_or_a_damaged_one_is_left_out() {
        let format = |id: &str| fileio::format(id).and_then(fileio::described).unwrap();
        let emf = rectangles(1, Kind::Emf);
        for (id, bytes, why) in [("wmf", &emf[..], LeftOut::Format), ("emf", b"<svg/>", LeftOut::Format), ("emf", &emf[..90], LeftOut::Unreadable)] {
            assert_eq!((READERS.metafile)(format(id), bytes).err(), Some(why), "{id}, {} bytes", bytes.len());
        }
    }
}
