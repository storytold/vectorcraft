//! HP-GL import: a plotter file (HP-GL/2, `.plt`, `.hpgl`, `.hgl`, `.hpg`) as a document. Older
//! HP-GL files are read by the HP-GL/2 rules for the instructions the two share.
//!
//! The pen's moves become paths: each run drawn with the pen down is one stroked path in the
//! selected pen's color and width (0.35 mm unless PW sets another), with the line type as a dash
//! pattern and the line attributes as caps and joins. Circles, arcs, wedges, rectangles and Bézier
//! curves are drawn as curves (the chord angle isn't used). Filled rectangles, wedges and polygons
//! (polygon mode, FP) become filled paths, edged ones stroked paths. Plotter units (1016 to the
//! inch, y up) become points, through user units (SC, IP, IR) and the rotation (RO). The artboard
//! is the bounds of what the art paints, its strokes included. Each line of a label (LB, or BL
//! printed by PB) is point type in the selected pen's color, placed as the character size,
//! direction, slant, label origin and spacing in force set it (see `plot::label`); a label of
//! several lines is a group.
//!
//! VectorCraft's own rules where the device decides: before the first SP the pen is pen 1 (a
//! device draws nothing until SP), and the hard-clip limits are 11 × 8.5 in from the origin, so
//! P2 lies there when the file sets no scaling points. SP0 draws nothing. Symbol mode's symbols and raster
//! images (HP RTL) aren't drawn, the input window doesn't clip, hatched fills are filled solid,
//! and the art of every page goes on one artboard; each comes back as a warning. Printer escape
//! sequences and PJL lines around the instructions are skipped.
//!
//! [`export`] writes the visible art over a region as an HP-GL or HP-GL/2 plot, and
//! [`export_regions`] one plot per region with one pen numbering: see [`write`].
//!
//! - `lex`: the bytes as instructions, numbers, labels and PE data.
//! - `plot`: the instructions played on the pen, as shapes.
//! - `write`: the writer, paths to pen moves.

mod lex;
mod plot;
pub mod write;

pub use write::{HpglOptions, HpglOutput, Origin, Version, export, export_regions};

use std::sync::Arc;

use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{CHAR_SCALE, FONT_SIZE};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Dash, Document, FillLayer, LayerColor, Node, NodeId, NodeKind, StrokeLayer, TextObject,
};
use vectorcraft_geom::{Affine, PathData, Point, Rect};

use crate::{CAP_HEIGHT, Imported};
use lex::Lexer;
use plot::{LabelLine, Plot};

/// Points per plotter unit.
const PT_PER_PLU: f64 = 72.0 / 1016.0;
/// The weight of a zero-width pen (one device dot), in points.
const THINNEST: f64 = 0.25;

/// Instructions the reader knows and draws nothing for (their parameters are read and dropped).
const IGNORED: &[[u8; 2]] = &[
    *b"AC", *b"AD", *b"AF", *b"AH", *b"AP", *b"AS", *b"CA", *b"CF", *b"CM", *b"CP", *b"CS", *b"CT", *b"CV", *b"DC", *b"DL", *b"DP", *b"DS", *b"DV",
    *b"EC", *b"FI", *b"FN", *b"FS", *b"GM", *b"IM", *b"IV", *b"KY", *b"LM", *b"MC", *b"MG", *b"MT", *b"NR", *b"OA", *b"OC", *b"OD", *b"OE", *b"OF",
    *b"OG", *b"OH", *b"OI", *b"OL", *b"OP", *b"OS", *b"OT", *b"OW", *b"PP", *b"PS", *b"PT", *b"QL", *b"RF", *b"RP", *b"SA", *b"SB", *b"SD", *b"SG",
    *b"SS", *b"ST", *b"SV", *b"TD", *b"TL", *b"TR", *b"UC", *b"VA", *b"VN", *b"VS", *b"XT", *b"YT",
];

/// Instructions the reader plays.
const PLAYED: &[[u8; 2]] = &[
    *b"AA", *b"AR", *b"AT", *b"BL", *b"BP", *b"BR", *b"BZ", *b"CI", *b"CO", *b"CR", *b"DF", *b"DI", *b"DR", *b"DT", *b"EA", *b"EP", *b"ER", *b"ES",
    *b"EW", *b"FP", *b"FR", *b"FT", *b"IN", *b"IP", *b"IR", *b"IW", *b"LA", *b"LB", *b"LO", *b"LT", *b"NP", *b"PA", *b"PB", *b"PC", *b"PD", *b"PE",
    *b"PG", *b"PM", *b"PR", *b"PU", *b"PW", *b"RA", *b"RO", *b"RR", *b"RT", *b"SC", *b"SI", *b"SL", *b"SM", *b"SP", *b"SR", *b"UL", *b"WD", *b"WG",
    *b"WU",
];

/// Instructions a plot file starts with.
const FIRST: &[[u8; 2]] = &[
    *b"IN", *b"DF", *b"BP", *b"CO", *b"PS", *b"SP", *b"PU", *b"PD", *b"PA", *b"PR", *b"IP", *b"IR", *b"SC", *b"NP", *b"PC", *b"PW", *b"WU", *b"RO",
    *b"QL", *b"MC", *b"PP", *b"TR", *b"CR", *b"LT", *b"LA", *b"FT", *b"VS", *b"FS", *b"AC", *b"PG", *b"PE", *b"DT",
];

/// Does `bytes` start like an HP-GL file? After any printer escapes and PJL lines (however long),
/// it must hold nothing but instructions the reader knows, the first one of those a plot file
/// starts with, up to the eighth instruction or 4 KB past the first. Their parameters must be
/// numbers, but for a comment's quoted string and the text, characters and encoded data of LB, BL,
/// WD, DT, SM and PE. An instruction the reader doesn't know counts when its numbers end with a
/// semicolon.
pub fn is_hpgl(bytes: &[u8]) -> bool {
    holds_instructions(bytes, true)
}

/// Does `bytes` start like a file named as an HP-GL plot file ([`import`] reads it)? As
/// [`is_hpgl`] checks, but any instruction may come first.
pub fn is_named_hpgl(bytes: &[u8]) -> bool {
    holds_instructions(bytes, false)
}

/// Does `bytes` hold HP-GL instructions as [`is_hpgl`] checks? When `strict` is false, any of them
/// may come first: a file picked by its extension may start with one a plot file seldom starts
/// with (`SI`, `DI`). Either way, at least one of the instructions checked must be one the reader
/// knows.
fn holds_instructions(bytes: &[u8], strict: bool) -> bool {
    let mut lex = Lexer::new(bytes);
    let mut terminator = lex::ETX;
    let mut first = 0;
    let mut any_known = false;
    for n in 0..8 {
        if n > 0 && lex.pos() > first + 4096 {
            return any_known;
        }
        let Some(op) = lex.op(true) else { return n > 0 && any_known && lex.done() };
        if n == 0 {
            first = lex.pos();
        }
        if strict && n == 0 && !FIRST.contains(&op) {
            return false;
        }
        let known = PLAYED.contains(&op) || IGNORED.contains(&op);
        any_known |= known;
        match &op {
            b"CO" => {
                if !lex.comment() {
                    return false;
                }
            }
            b"LB" | b"BL" | b"WD" => lex.label(terminator),
            b"DT" => {
                terminator = lex.char().unwrap_or(lex::ETX);
                lex.params();
            }
            b"SM" => {
                // The symbol character is read so it isn't taken for an instruction.
                let _ = lex.char();
            }
            b"PE" => lex.skip_pe(),
            _ if known => lex.params(),
            // An instruction the reader doesn't know (of an older or a device's own set) counts
            // when numbers and a semicolon follow it.
            _ => {
                if !lex.closed_params() {
                    return false;
                }
            }
        }
    }
    any_known
}

/// Read an HP-GL file. It may start with any instruction the reader knows, or one of another set
/// that a semicolon ends; the rest of [`is_hpgl`]'s check applies, and at least one instruction the
/// reader knows must be among those it checks.
pub fn import(bytes: &[u8]) -> Result<Imported, String> {
    if !holds_instructions(bytes, false) {
        return Err("not an HP-GL file".into());
    }
    let mut lex = Lexer::new(bytes);
    let mut plot = Plot::new(bytes);
    while !plot.full
        && let Some(op) = lex.op(false)
    {
        plot.op(op, &mut lex);
    }
    Ok(build(plot.finish(lex.raster)))
}

fn rgb(c: [u8; 3]) -> Paint {
    Paint::solid(Color::rgb8(c[0], c[1], c[2]))
}

/// The plot's shapes as paths and its labels as type on one layer, in the order they were drawn,
/// the artboard round what they paint.
fn build(plot: Plot) -> Imported {
    // Plotter units, y up, to points, y down.
    let flip = Affine::scale_non_uniform(PT_PER_PLU, -PT_PER_PLU);
    let shapes: Vec<Node> = plot.shapes.iter().map(|s| node(s, flip)).collect();
    // The strokes' caps and miter joins included; a label line by its characters' cells.
    let finite = |r: &Rect| [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite());
    let label_boxes =
        plot.labels.iter().flat_map(|(_, lines)| lines).map(|l| (flip * l.xf).transform_rect_bbox(Rect::new(0.0, -l.height, l.width, 0.0)));
    let frame = shapes
        .iter()
        .filter_map(Node::visual_bounds)
        .chain(label_boxes)
        .filter(finite)
        .reduce(|a, b| a.union(b))
        .unwrap_or(Rect::new(0.0, 0.0, 612.0, 792.0));
    let mut doc = Document::new(frame.width().max(1.0), frame.height().max(1.0));
    doc.layers.clear();
    let to_doc = Affine::translate(-frame.origin().to_vec2()) * flip;
    let mut labels = plot.labels.into_iter().peekable();
    let mut nodes = vec![];
    let mut take_labels = |doc: &mut Document, nodes: &mut Vec<Node>, before: usize| {
        while let Some((_, lines)) = labels.next_if(|(at, _)| *at <= before) {
            let mut texts: Vec<Node> = lines.iter().map(|l| label_line(doc, l, to_doc)).collect();
            nodes.extend(match texts.len() {
                1 => texts.pop(),
                _ => Some(Node::group(doc.alloc_id(), texts.into_iter().map(Arc::new).collect())),
            });
        }
    };
    let shift = Affine::translate(-frame.origin().to_vec2());
    for (i, mut n) in shapes.into_iter().enumerate() {
        take_labels(&mut doc, &mut nodes, i);
        n.id = doc.alloc_id();
        if let NodeKind::Path { path, .. } = &mut n.kind {
            path.transform(shift);
        }
        nodes.push(n);
    }
    take_labels(&mut doc, &mut nodes, usize::MAX);
    let mut layer = Node::layer(doc.alloc_id(), "Layer 1", LayerColor::Preset(0));
    if let Some(c) = layer.children_mut() {
        *c = nodes.into_iter().map(Arc::new).collect();
    }
    doc.layers = vec![Arc::new(layer)];
    Imported { document: doc, warnings: plot.warnings, missing_xrefs: vec![], read_xrefs: vec![] }
}

/// A line of a label as point type, its plotter units through `to_doc`: capitals as tall as the
/// character height, stretched across to run the line's width.
fn label_line(doc: &mut Document, l: &LabelLine, to_doc: Affine) -> Node {
    let wanted = l.height / CAP_HEIGHT;
    let size = wanted.clamp(*FONT_SIZE.start(), *FONT_SIZE.end());
    let k = wanted / size;
    let [r, g, b] = l.color;
    let style = CharStyle { size, fill: Paint::solid(Color::rgb8(r, g, b)), ..CharStyle::default() };
    let mut obj = TextObject::point(Point::ZERO, &l.text, style);
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj);
    let natural = layout.lines.iter().map(|line| line.x1 - line.x0).fold(0.0, f64::max) * k;
    if natural > 0.0 {
        let h_scale = (l.width / natural * 100.0).clamp(*CHAR_SCALE.start(), *CHAR_SCALE.end());
        obj.runs.iter_mut().for_each(|run| run.style.h_scale = h_scale);
    }
    obj.xf = to_doc * l.xf * Affine::scale(k);
    Node::new(doc.alloc_id(), NodeKind::Text(Box::new(obj)))
}

/// A shape as a path, its plotter units through `to_points`.
fn node(s: &plot::Shape, to_points: Affine) -> Node {
    let mut path = s.path.clone();
    path.apply_affine(to_points);
    let mut items = vec![];
    if let Some((c, _)) = s.fill {
        items.push(AppearanceItem::Fill(FillLayer::new(rgb(c))));
    }
    if let Some(st) = &s.stroke {
        let mut layer = StrokeLayer::new(rgb(st.color), (st.width * PT_PER_PLU).max(THINNEST));
        (layer.cap, layer.join, layer.miter_limit) = (st.cap, st.join, st.miter);
        layer.dash = st.dash.as_ref().map(|d| Dash {
            pattern: d.pattern.iter().map(|v| v * PT_PER_PLU).collect(),
            offset: d.offset * PT_PER_PLU,
            align_corners: d.adaptive,
        });
        items.push(AppearanceItem::Stroke(layer));
    }
    let mut n = Node::path(NodeId(0), PathData::from_bezpath(&path), Appearance { items, ..Appearance::default() });
    if let (NodeKind::Path { rule, .. }, Some((_, r))) = (&mut n.kind, s.fill) {
        *rule = r;
    }
    n
}

#[cfg(test)]
mod tests;
