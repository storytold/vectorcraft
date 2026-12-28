//! HP-GL import: a plotter file (HP-GL/2, `.plt`, `.hpgl`, `.hgl`, `.hpg`) as a document. Older
//! HP-GL files are read by the HP-GL/2 rules for the instructions the two share.
//!
//! The pen's moves become paths: each run drawn with the pen down is one stroked path in the
//! selected pen's color and width (0.35 mm unless PW sets another), with the line type as a dash
//! pattern and the line attributes as caps and joins. Circles, arcs, wedges, rectangles and Bézier
//! curves are drawn as curves (the chord angle isn't used). Filled rectangles, wedges and polygons
//! (polygon mode, FP) become filled paths, edged ones stroked paths. Plotter units (1016 to the
//! inch, y up) become points, through user units (SC, IP, IR) and the rotation (RO). Each page
//! (PG and FR end one) has an artboard: the bounds of what its art paints, its strokes included.
//! The artboards stand in a row from left to right.
//!
//! VectorCraft's own rules where the device decides: before the first SP the pen is pen 1 (a
//! device draws nothing until SP), and the hard-clip limits are 11 × 8.5 in from the origin, so
//! P2 lies there when the file sets no scaling points. SP0 draws nothing. A page advance with no
//! art since the last one starts no page, and pages past the 1,000th go on the last artboard.
//! Labels, symbol mode's symbols and raster images (HP RTL) aren't drawn, the input window doesn't
//! clip, declared plot sizes don't change the default limits, and hatched fills are filled solid;
//! each comes back as a warning. Printer escape
//! sequences and PJL lines around the instructions are skipped.
//!
//! [`export`] writes the visible art over a region as an HP-GL or HP-GL/2 plot, and
//! [`export_regions`] one plot per region with one pen numbering: see [`write`].
//!
//! - `lex`: the bytes as instructions, numbers, labels and PE data, a file on disk part by part.
//! - `plot`: the instructions played on the pen, as shapes.
//! - `write`: the writer, paths to pen moves.

mod lex;
mod plot;
pub mod write;

pub use write::{HpglOptions, HpglOutput, Origin, Version, export, export_regions};

use std::sync::Arc;

use craft_geom::{Affine, PathData, Rect};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::cancel;
use vectorcraft_doc::source::{Chunks, Source, SourceError, need_memory};
use vectorcraft_doc::{
    ARTBOARD_GAP, Appearance, AppearanceItem, Artboard, Dash, Document, FillLayer, LayerColor, MAX_COORD, Node, NodeId, NodeKind, StrokeLayer,
};

use crate::Imported;
use lex::Lexer;
use plot::Plot;

/// Points per plotter unit.
const PT_PER_PLU: f64 = 72.0 / 1016.0;
/// The weight of a zero-width pen (one device dot), in points.
const THINNEST: f64 = 0.25;
/// The most artboards a plot's pages make (VectorCraft's own limit): the art of later pages goes
/// on the last one.
const MAX_PAGES: usize = 1000;

/// Instructions the reader knows and draws nothing for (their parameters are read and dropped).
const IGNORED: &[[u8; 2]] = &[
    *b"AC", *b"AD", *b"AF", *b"AH", *b"AP", *b"AS", *b"CA", *b"CF", *b"CM", *b"CP", *b"CS", *b"CT", *b"CV", *b"DC", *b"DI", *b"DL", *b"DP", *b"DR",
    *b"DS", *b"DV", *b"EC", *b"ES", *b"FI", *b"FN", *b"FS", *b"GM", *b"IM", *b"IV", *b"KY", *b"LM", *b"LO", *b"MC", *b"MG", *b"MT", *b"NR", *b"OA",
    *b"OC", *b"OD", *b"OE", *b"OF", *b"OG", *b"OH", *b"OI", *b"OL", *b"OP", *b"OS", *b"OT", *b"OW", *b"PB", *b"PP", *b"PT", *b"QL", *b"RF", *b"RP",
    *b"SA", *b"SB", *b"SD", *b"SG", *b"SI", *b"SL", *b"SR", *b"SS", *b"ST", *b"SV", *b"TD", *b"TL", *b"TR", *b"UC", *b"VA", *b"VN", *b"VS",
];

/// Instructions the reader plays.
const PLAYED: &[[u8; 2]] = &[
    *b"AA", *b"AR", *b"AT", *b"BL", *b"BP", *b"BR", *b"BZ", *b"CI", *b"CO", *b"CR", *b"DF", *b"DT", *b"EA", *b"EP", *b"ER", *b"EW", *b"FP", *b"FR",
    *b"FT", *b"IN", *b"IP", *b"IR", *b"IW", *b"LA", *b"LB", *b"LT", *b"NP", *b"PA", *b"PC", *b"PD", *b"PE", *b"PG", *b"PM", *b"PR", *b"PS", *b"PU",
    *b"PW", *b"RA", *b"RO", *b"RR", *b"RT", *b"SC", *b"SM", *b"SP", *b"UL", *b"WD", *b"WG", *b"WU", *b"XT", *b"YT",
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
    start(&mut Lexer::new(bytes), true) != Start::Other
}

/// Does `head`, the first bytes of a longer file, tell that [`is_named_hpgl`] holds for the whole
/// file? Not when the bytes end before the check does: the prolog before the instructions may be
/// long, and what comes next may be something else.
pub fn head_tells_hpgl(head: &[u8]) -> bool {
    start(&mut Lexer::new(head), false) == Start::Plot
}

/// Do the escape sequences and printer job lines that may come before a plot take up all of `head`, the
/// first bytes of a longer file? The bytes after it then tell whether the file is a plot.
pub fn ends_in_prolog(head: &[u8]) -> bool {
    let mut lex = Lexer::new(head);
    // The bytes that the lexer passes over before an instruction may come before the first sequence.
    let passed = |c: u8| (c < 0x20 && c != 0x1b) || matches!(c, b' ' | b',' | b';');
    let escaped = head.iter().find(|&&c| !passed(c)) == Some(&0x1b);
    if !escaped || lex.op(true).is_some() {
        return false;
    }
    // The first letter of an instruction may be the last byte.
    lex.pos() + 1 >= head.len() as u64 || ends_in_device_control(head, lex.pos())
}

/// Does `head`, read up to `at`, end in the parameters of a device control sequence (`ESC.`, a letter and
/// up to 80 bytes that a colon ends)? The lexer doesn't pass over them without the colon.
fn ends_in_device_control(head: &[u8], at: u64) -> bool {
    let Some(start) = head.iter().rposition(|&c| c == 0x1b).filter(|&start| (start as u64) < at) else { return false };
    let Some((&[_, b'.', _], params)) = head.get(start..).and_then(|sequence| sequence.split_first_chunk()) else { return false };
    params.len() < 80 && params.iter().all(|c| c.is_ascii_digit() || matches!(c, b';' | b' ' | b','))
}

/// Does `bytes` start like a file named as an HP-GL plot file ([`import`] reads it)? As
/// [`is_hpgl`] checks, but any instruction may come first.
pub fn is_named_hpgl(bytes: &[u8]) -> bool {
    start(&mut Lexer::new(bytes), false) != Start::Other
}

/// Does `file` start like an HP-GL file, as [`is_named_hpgl`] checks when `named` is set and as
/// [`is_hpgl`] does otherwise? A file on disk is read in steps that may go past the instructions
/// checked. The prolog and each comment are held in memory as single parts. Read errors and
/// cancellation are reported. The caller ends with [`Source::finish`].
pub fn file_is_hpgl(file: Source<'_>, named: bool) -> Result<bool, SourceError> {
    starts_plot(Lexer::of(file), !named)
}

/// [`start`] of what `lex` gives, for a whole file. An error when the file can't be read that far.
fn starts_plot(mut lex: Lexer<'_>, strict: bool) -> Result<bool, SourceError> {
    let holds = start(&mut lex, strict);
    cancel::check()?;
    lex.take_error().map_or(Ok(holds != Start::Other), Err)
}

/// How many bytes after a file's first instruction are checked for more of them ([`start`]).
const CHECKED: u64 = 4096;

/// What the start of a file holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    /// HP-GL instructions, as many as are checked.
    Plot,
    /// HP-GL instructions up to the end of the bytes, which comes before the check ends.
    Short,
    /// Something else.
    Other,
}

/// Does the file start with HP-GL instructions as [`is_hpgl`] checks? When `strict` is false, any of
/// them may come first: a file picked by its extension may start with one a plot file seldom starts
/// with (`SI`, `DI`). Either way, at least one of the instructions checked must be one the reader
/// knows.
fn start(lex: &mut Lexer, strict: bool) -> Start {
    let mut terminator = lex::ETX;
    let mut first = 0;
    let mut any_known = false;
    let known_or_other = |known: bool, start: Start| if known { start } else { Start::Other };
    for n in 0..8 {
        if n > 0 && lex.pos() > first + CHECKED {
            return known_or_other(any_known, Start::Plot);
        }
        let Some(op) = lex.op(true) else {
            if lex.is_cut() {
                return known_or_other(any_known, Start::Plot);
            }
            return known_or_other(n > 0 && any_known && lex.done(), Start::Short);
        };
        if n == 0 {
            first = lex.pos();
            // What the check needs of an instruction that goes on past its end is known there.
            lex.skip_until(first + CHECKED);
        }
        if strict && n == 0 && !FIRST.contains(&op) {
            return Start::Other;
        }
        let known = PLAYED.contains(&op) || IGNORED.contains(&op);
        any_known |= known;
        match &op {
            b"CO" => {
                if !lex.comment() {
                    return Start::Other;
                }
                // What comes after the bytes tells whether it is a comment.
                if lex.done() {
                    return known_or_other(any_known, Start::Short);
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
                    return Start::Other;
                }
            }
        }
    }
    known_or_other(any_known, Start::Plot)
}

/// Read an HP-GL file. It may start with any instruction the reader knows, or one of another set
/// that a semicolon ends; the rest of [`is_hpgl`]'s check applies, and at least one instruction the
/// reader knows must be among those it checks.
pub fn import(bytes: &[u8]) -> Result<Imported, String> {
    import_file(Source::Borrowed(bytes)).map_err(|e| e.to_string())
}

/// Read an HP-GL file as [`import`] does, reading a file on disk in parts.
/// The import limits for objects and points hold for each 4 MiB of the plot, and reading stops early
/// when the plot reaches one. A plot that passes the limits of its first 4 MiB is an error when the
/// memory for it runs out.
/// The caller ends with [`Source::finish`].
pub fn import_file(file: Source<'_>) -> Result<Imported, ReadError> {
    read(file.head(), || Lexer::of(file), chunks(file), Keep::Canvas, true)
}

/// The chunks of the plot `file` that each get the import limits.
fn chunks(file: Source<'_>) -> Chunks {
    Chunks::of(file.len(), plot::CHUNK_BYTES)
}

/// Why a plot file isn't read.
#[derive(Debug)]
pub enum ReadError {
    /// The file can't be read to its end, or there is not enough memory for its art.
    Source(SourceError),
    /// What the file holds isn't a plot.
    Plot(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Source(e) => e.fmt(f),
            Self::Plot(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<SourceError> for ReadError {
    fn from(e: SourceError) -> Self {
        Self::Source(e)
    }
}

impl From<&str> for ReadError {
    fn from(why: &str) -> Self {
        Self::Plot(why.to_owned())
    }
}

/// Read an HP-GL file to place, as [`import`] reads one to open, except that every page has its
/// own place in the rows, past the 1,000th too. With `placed`, the transform placing applies to the
/// art once its center is moved to the origin (a move to where it is centered, maybe after a scale
/// or rotation), a page is left out, with the pages after it, when its art and the art of the pages
/// before it, placed that way, would pass the canvas's edge. Without it (placing scales the art
/// into a rectangle), no page is left out for passing the canvas's edge.
pub fn import_to_place(bytes: &[u8], placed: Option<Affine>) -> Result<Imported, String> {
    import_to_place_with_limit(Source::Borrowed(bytes), placed, MAX_COORD).map_err(|e| e.to_string())
}

/// Read a plot as [`import_to_place`] does for placement within the destination document's coordinate
/// limit, reading a file on disk in parts, with the limits of [`import_file`].
/// The caller ends with [`Source::finish`].
pub fn import_to_place_with_limit(file: Source<'_>, placed: Option<Affine>, limit: f64) -> Result<Imported, ReadError> {
    let keep = placed.map_or(Keep::All, |m| Keep::Placed(m, limit));
    read(file.head(), || Lexer::of(file), chunks(file), keep, false)
}

/// Which pages of a plot [`build`] keeps for the canvas's edge.
#[derive(Clone, Copy)]
enum Keep {
    /// The pages whose places in the rows lie on the canvas.
    Canvas,
    /// The pages whose art, with the art of the pages before them, stays on the canvas when its
    /// center is moved to the origin and the transform is applied.
    Placed(Affine, f64),
    /// Every page.
    All,
}

/// The plot of the file that starts with `head` and that `open` gives from its start, with the import
/// limits for each of its `chunks`, its pages kept for the canvas's edge by `keep` and its artboards
/// limited to [`MAX_PAGES`] when `cap` is set (see [`build`]).
fn read<'a>(head: &[u8], open: impl Fn() -> Lexer<'a>, chunks: Chunks, keep: Keep, cap: bool) -> Result<Imported, ReadError> {
    // The first bytes nearly always tell, without a read of a long first instruction to its end.
    if !head_tells_hpgl(head) && !starts_plot(open(), false)? {
        return Err("not an HP-GL file".into());
    }
    let mut lex = open();
    let mut plot = Plot::new(chunks);
    while !plot.full
        && let Some(op) = lex.op(false)
    {
        plot.op(op, &mut lex);
    }
    if let Some(e) = lex.take_error() {
        return Err(e.into());
    }
    let raster = lex.raster;
    drop(lex);
    let plot = plot.finish(raster);
    if plot.no_memory {
        return Err(SourceError::Memory.into());
    }
    Ok(build(plot, keep, cap)?)
}

/// Memory for one path element while its shape becomes an object: the element and the anchor made of it.
const ELEMENT_BYTES: usize = 128;
/// The path elements that the rest of an object takes as much memory as.
const OBJECT_ELEMENTS: usize = 8;

/// The shapes of `plot`, taken out of it, as objects, moved by `to_points`. The free memory is checked
/// along the way when the plot has more art than one chunk may make. An error when it runs out or the
/// work is canceled.
fn objects(plot: &mut Plot, to_points: Affine) -> Result<Vec<Node>, SourceError> {
    let checked = plot.is_past_one_chunk();
    let shapes = std::mem::take(&mut plot.shapes);
    if checked {
        need_memory(shapes.len().saturating_mul(size_of::<Node>()) as u64)?;
    }
    let mut nodes = Vec::with_capacity(shapes.len());
    let mut unchecked = 0;
    for shape in shapes {
        unchecked += OBJECT_ELEMENTS + shape.path.elements().len();
        if checked && unchecked >= plot::MAX_ELEMENTS / plot::MEMORY_CHECKS {
            cancel::check()?;
            need_memory(unchecked.saturating_mul(ELEMENT_BYTES) as u64)?;
            unchecked = 0;
        }
        nodes.push(node(shape, to_points));
    }
    cancel::check()?;
    if checked {
        // Each object moves into a shared copy of its own.
        need_memory(nodes.len().saturating_mul(size_of::<Node>()) as u64)?;
    }
    Ok(nodes)
}

fn rgb(c: [u8; 3]) -> Paint {
    Paint::solid(Color::rgb8(c[0], c[1], c[2]))
}

/// The plot's shapes as paths on one layer. Each page (up to a `PG` or `FR` page advance) gets an
/// artboard round what its art paints, the artboards in rows from left to right, [`ARTBOARD_GAP`]
/// apart, their tops aligned. A row ends where the next artboard would pass [`MAX_COORD`], and the
/// next row starts [`ARTBOARD_GAP`] below it. The first page that `keep` doesn't keep is left out,
/// with the pages after it and a warning: with [`Keep::Canvas`] the first page that would still
/// pass [`MAX_COORD`], with [`Keep::Placed`] the first page whose art, with the art before it,
/// placed by the transform from its center, would pass the destination limit on either side.
/// With `cap` set, the pages past the [`MAX_PAGES`]th go on the last artboard, with a warning; when
/// they don't fit there, it holds the [`MAX_PAGES`]th page alone if that fits, and the pages after
/// it are left out. An error when there is not enough memory or the work is canceled ([`objects`]).
fn build(mut plot: Plot, keep: Keep, cap: bool) -> Result<Imported, SourceError> {
    // Plotter units, y up, to points, y down.
    let flip = Affine::scale_non_uniform(PT_PER_PLU, -PT_PER_PLU);
    let mut nodes = objects(&mut plot, flip)?;
    // Where each page's shapes end. A page advance after the last art starts no page.
    let mut ends: Vec<usize> = plot.page_ends.iter().copied().filter(|&e| e < nodes.len()).collect();
    // Where the last artboard's own page ends when later pages are merged onto it.
    let own_end = ends.get(MAX_PAGES - 1).copied().filter(|_| cap);
    if own_end.is_some() {
        ends.truncate(MAX_PAGES - 1);
    }
    ends.push(nodes.len());
    // The strokes' caps and miter joins included.
    let finite = |r: &Rect| [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite());
    let frame_of = |page: &[Node]| {
        page.iter().filter_map(Node::visual_bounds).filter(finite).reduce(|a, b| a.union(b)).unwrap_or(Rect::new(0.0, 0.0, 612.0, 792.0))
    };
    // Where a page of `frame` goes after one ending at `x` in a row from `y` down to `row_bottom`,
    // with `art` the bounds of the art laid out before it: a page that would pass the canvas's
    // right edge starts a new row below the last one, and one that `keep` doesn't keep has no
    // place.
    let place = |frame: Rect, x: f64, y: f64, row_bottom: f64, art: Option<Rect>| {
        let (w, h) = (frame.width().max(1.0), frame.height().max(1.0));
        let (x, y) = if x > 0.0 && x + w > MAX_COORD { (0.0, row_bottom + ARTBOARD_GAP) } else { (x, y) };
        let fits = match keep {
            Keep::Canvas => x + w <= MAX_COORD && y + h <= MAX_COORD,
            Keep::Placed(m, limit) => {
                let own = Rect::new(x, y, x + frame.width(), y + frame.height());
                let all = art.map_or(own, |a| a.union(own));
                let r = m.transform_rect_bbox(all - all.center().to_vec2());
                [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite() && v.abs() <= limit)
            }
            Keep::All => true,
        };
        fits.then_some(Rect::new(x, y, x + w, y + h))
    };
    let mut doc = Document::new(1.0, 1.0);
    doc.layers.clear();
    doc.artboards.clear();
    let (mut start, mut x, mut y, mut row_bottom) = (0, 0.0, 0.0, 0.0);
    let mut art: Option<Rect> = None;
    let mut kept = nodes.len();
    for (i, &whole) in ends.iter().enumerate() {
        cancel::check()?;
        let mut end = whole;
        let mut frame = frame_of(&nodes[start..end]);
        let mut at = place(frame, x, y, row_bottom, art);
        // The last artboard holds the pages merged onto it; when they don't fit, its own page alone.
        if at.is_none()
            && let Some(own) = own_end.filter(|_| i + 1 == ends.len())
        {
            end = own;
            frame = frame_of(&nodes[start..end]);
            at = place(frame, x, y, row_bottom, art);
        }
        // A page with no place is left out, with the pages after it.
        let Some(rect) = at else {
            kept = start;
            break;
        };
        if end < whole {
            kept = end;
        }
        let shift = Affine::translate((rect.x0 - frame.x0, rect.y0 - frame.y0));
        for n in nodes[start..end].iter_mut() {
            n.id = doc.alloc_id();
            if let NodeKind::Path { path, .. } = &mut n.kind {
                path.transform(shift);
            }
        }
        start = end;
        let own = Rect::new(rect.x0, rect.y0, rect.x0 + frame.width(), rect.y0 + frame.height());
        art = Some(art.map_or(own, |a| a.union(own)));
        y = rect.y0;
        row_bottom = f64::max(row_bottom, rect.y1);
        doc.artboards.push(Artboard {
            id: i as u32 + 1,
            name: format!("Artboard {}", i + 1),
            rect,
            locked: false,
            show_center_mark: false,
            show_cross_hairs: false,
            show_video_safe_areas: false,
            video_ruler_pixel_aspect_ratio: 1.0,
            color: None,
            guide_label: None,
        });
        x = rect.x1 + ARTBOARD_GAP;
    }
    if kept < nodes.len() {
        plot.warn(plot::CANVAS);
    } else if own_end.is_some() {
        plot.warn(plot::PAGES);
    }
    if doc.artboards.is_empty() {
        // Not even the first page fits: the document keeps a letter-size artboard.
        doc.artboards.push(Artboard {
            id: 1,
            name: "Artboard 1".into(),
            rect: Rect::new(0.0, 0.0, 612.0, 792.0),
            locked: false,
            show_center_mark: false,
            show_cross_hairs: false,
            show_video_safe_areas: false,
            video_ruler_pixel_aspect_ratio: 1.0,
            color: None,
            guide_label: None,
        });
    }
    let mut layer = Node::layer(doc.alloc_id(), "Layer 1", LayerColor::Preset(0));
    if let Some(c) = layer.children_mut() {
        *c = nodes.into_iter().take(kept).map(Arc::new).collect();
    }
    doc.layers = vec![Arc::new(layer)];
    doc.recenter_canvas();
    cancel::check()?;
    Ok(Imported { document: doc, warnings: plot.warnings, missing_xrefs: vec![], read_xrefs: vec![], checked_xrefs: vec![] })
}

/// A shape as a path, its plotter units through `to_points`.
fn node(s: plot::Shape, to_points: Affine) -> Node {
    let mut path = s.path;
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
        layer.keep_in_range();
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
