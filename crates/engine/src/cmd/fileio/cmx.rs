//! `.cmx` exchange files for every path that writes them (`craft_cdr::write_cmx`):
//! `document.export {format: cmx}` and Export As. The chosen artboard (default the first) is the
//! file's page; with Use Artboards each chosen artboard (default all) is a page of one file. Each
//! top-level layer with art over a page is a layer of that page, holding that art as
//! [`vectorcraft_metafile::painted_layers`] gives it: fills and strokes in their colors (CMYK, RGB,
//! gray, spot colors with their tints and Registration), type as glyph outlines, and gradients and
//! patterns as one color. What the file can't hold comes back in the warnings.

use craft_cdr::Limits;
use craft_cdr::model as cd;
use craft_geom::{BezPath, FillRule, Point, Rect};
use kurbo::PathEl;
use serde_json::Value;
use std::sync::Arc;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::{Document, LineCap, LineJoin, Node, NodeKind, StrokeLayer, SymbolBoxes};
use vectorcraft_metafile::Painted;

use super::super::{Result, bad};
use super::{ArtboardPick, Encoded, FormatOption};

const C: &str = "document.export";

/// The options `document.formats` lists for CMX.
pub(super) const OPTIONS: &[FormatOption] = &[super::ARTBOARD, super::ARTBOARDS, super::RANGE, super::USE_ARTBOARDS];

const IMAGES: &str = "placed images are left out of CMX files";
const NONZERO: &str = "fills that use the nonzero fill rule are written even-odd: where a shape crosses itself, or parts of it that turn the same way overlap, they may leave holes";
const SPLIT: &str = "paths with more than 7,281 points were written as several curves: their fills where their parts overlap, and their strokes where the curves meet, may draw differently";
const PAST_PAGE: &str = "art that crosses the edge of a page is written whole, including the part past the edge";
const DASHES: &str = "dash and gap lengths were rounded to whole stroke widths, the unit CMX files store them in";
const CUT: &str = "filled shapes with a part of more than 7,281 points were written as open pieces of that part, so their fills draw differently";
const ZERO_TINTS: &str = "spot colors at a low tint were written in the color they print at that tint, so their ink's color may open changed";
const LONG_NAMES: &str = "layer and spot color names longer than 256 characters open again shortened";
const UNNAMED_SPOTS: &str = "spot colors without a name were written as process colors";
const UNKNOWN_LOOKS: &str = "spot colors whose color is not known were written as black at their tints";
const MERGED_LOOKS: &str = "spot colors that share a name but not a color were all written in one of those colors";
const LEFT_OUT: &str = "art the file can't hold was left out";
const DASH_OFFSETS: &str = "dash offsets are left out: dashes start at the start of each path";
const ALIGNED_DASHES: &str = "dashes aligned to corners and path ends are written as plain dashes";
const MITER_LIMITS: &str = "miter limits are left out: mitered corners open again with a miter limit of 10";
const OPENS_IN_PART: &str = "the file has more pages, layers, objects or points than VectorCraft can open here, or art too far from its first page, so parts of it are left out when it is opened again";
const GROUPS: &str = "groups are not kept in CMX files: their objects were written one by one";
const PAGES_RESIZED: &str = "the file has a page with a side shorter than 1 pt or longer than 163,830 pt, which VectorCraft opens again with that side 1 pt or 163,830 pt long";

/// Encode `doc` as CMX: one file with a page for the chosen artboard (default the first), or with
/// `use_artboards` a page for each chosen artboard (default all), in the order they are chosen.
pub(super) fn encode(doc: &Document, f: &super::Format, p: &Value, use_artboards: Option<bool>) -> Result<Encoded> {
    encode_checked(doc, f, p, use_artboards, super::cdr::cmx_opens_whole)
}

/// [`encode`] with `opens_whole`, which says whether a document has room for the objects and anchors of a
/// written file.
fn encode_checked(
    doc: &Document,
    f: &super::Format,
    p: &Value,
    use_artboards: Option<bool>,
    opens_whole: impl FnOnce(&[u8]) -> bool,
) -> Result<Encoded> {
    let pick: ArtboardPick = super::encode::options(f, p)?;
    let n = doc.artboards.len();
    let boards = match use_artboards {
        Some(true) => pick.resolve(n).map_err(|e| bad(C, e))?.unwrap_or_else(|| (0..n).collect()),
        _ => vec![pick.one(n).map_err(|e| bad(C, e))?],
    };
    if boards.is_empty() {
        return Err(bad(C, "the document has no artboard"));
    }
    let rects = boards
        .iter()
        .map(|&b| doc.artboards.get(b).map(|a| a.rect).ok_or_else(|| bad(C, format!("no artboard {}", b + 1))))
        .collect::<Result<Vec<_>>>()?;
    vectorcraft_metafile::check_regions(&rects).map_err(|e| bad(C, e))?;
    let mut warnings = Vec::new();
    let mut note = |w: &str| {
        if !warnings.iter().any(|x: &String| x == w) {
            warnings.push(w.to_string());
        }
    };
    let symbols = doc.symbol_boxes();
    let mut pages = Vec::with_capacity(rects.len());
    for r in &rects {
        let art = vectorcraft_metafile::painted_layers(doc, *r).map_err(|e| bad(C, e))?;
        art.warnings.iter().for_each(|w| note(w));
        if art.images {
            note(IMAGES);
        }
        if has_group_over(&doc.layers, &symbols, r.abs()) {
            note(GROUPS);
        }
        // The file has no clipping the reader reads, so art is not cut at the page's edge.
        let edge = r.abs().inflate(PAGE_EDGE_TOLERANCE, PAGE_EDGE_TOLERANCE);
        // A stroke reaches half its width past its path.
        let past = |bp: &BezPath, reach: f64| {
            let b = kurbo::Shape::bounding_box(bp).inflate(reach, reach);
            !bp.elements().is_empty() && (b.x0 < edge.x0 || b.y0 < edge.y0 || b.x1 > edge.x1 || b.y1 > edge.y1)
        };
        if art.layers.iter().flat_map(|(_, p)| p).any(|op| match op {
            Painted::Fill { path, .. } | Painted::Nothing { path } => past(path, 0.0),
            Painted::Stroke { path, width, .. } => past(path, width.max(0.0) / 2.0),
        }) {
            note(PAST_PAGE);
        }
        let page = Page { center: r.abs().center() };
        // The model lists layers and objects front to back; the document paints them back to front.
        // A layer with nothing drawn on the page is left out, as the reader leaves out a layer that
        // holds nothing.
        let layers = art
            .layers
            .iter()
            .rev()
            .map(|(name, painted)| (name, page.objects(&art.swatches, painted, &mut note)))
            .filter(|(_, objects)| !objects.is_empty())
            .map(|(name, objects)| cd::Layer {
                name: name.clone(),
                kind: cd::LayerKind::Drawing,
                flags: cd::Flags::default(),
                objects: objects.into_iter().rev().collect(),
                guides: Vec::new(),
            })
            .collect();
        pages.push(cd::Page { size: Some((r.width().abs(), r.height().abs())), layers });
    }
    let drawing = cd::Drawing {
        version: 0,
        page_size: None,
        pages,
        master: Vec::new(),
        guides: Vec::new(),
        warnings: Vec::new(),
        left_out: Default::default(),
        open_curves_filled: None,
    };
    // The limits `document.open` reads the parts of `.cmx` files with. The document it makes of them may
    // hold less, which `opens_whole` checks.
    let written = craft_cdr::write_cmx(&drawing, Limits::default()).map_err(|e| bad(C, e.to_string()))?;
    // This frees the drawing's art before `opens_whole`, which may read the file.
    let opened = super::cdr::cmx_pages_opened(drawing);
    for (set, w) in [
        (!(opened.whole && opens_whole(&written.bytes)), OPENS_IN_PART),
        (opened.resized, PAGES_RESIZED),
        (written.nonzero_fills, NONZERO),
        (written.split_paths, SPLIT),
        (written.cut_subpaths, CUT),
        (written.long_names, LONG_NAMES),
        (written.zero_tints, ZERO_TINTS),
        (written.rounded_dashes, DASHES),
        (written.unnamed_spots, UNNAMED_SPOTS),
        (written.unknown_looks, UNKNOWN_LOOKS),
        (written.merged_looks, MERGED_LOOKS),
        (written.left_out, LEFT_OUT),
    ] {
        if set {
            note(w);
        }
    }
    let mut enc = Encoded::one(written.bytes);
    enc.warnings = warnings;
    enc.warnings.extend(crate::cmd::fonts::whole_art_warnings(doc, &doc.layers, Some(&rects)));
    enc.areas = Some(rects);
    enc.held = super::HeldArt { hidden: super::HiddenArtwork::Omitted, masks: false, tiles: false, non_printing: true };
    Ok(enc)
}

/// Does `n` contribute art to the CMX page?
fn draws_over(n: &Node, symbols: &SymbolBoxes<'_>, page: Rect) -> bool {
    if !is_written(n) {
        return false;
    }
    match &n.kind {
        NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } => {
            (!clip || reaches(n, symbols, page)) && children.iter().any(|c| draws_over(c, symbols, page))
        }
        NodeKind::Image(_) => false,
        _ => reaches(n, symbols, page),
    }
}

/// Does the box of what `n` draws, a clip group's as its clipping path cuts it, touch `page`?
fn reaches(n: &Node, symbols: &SymbolBoxes<'_>, page: Rect) -> bool {
    n.visual_bounds_with(symbols).is_some_and(|b| b.x0 <= page.x1 && page.x0 <= b.x1 && b.y0 <= page.y1 && page.y0 <= b.y1)
}

/// Is `n` art that a page can hold: visible, not at 0% opacity, and neither a guide nor a template?
fn is_written(n: &Node) -> bool {
    n.visible && n.opacity > 0.0 && !n.is_guide() && !n.is_template()
}

/// Do `nodes` hold a group with art over `page`? A clip group is counted only for the groups in it: the
/// warning about clipping masks names it.
fn has_group_over(nodes: &[Arc<Node>], symbols: &SymbolBoxes<'_>, page: Rect) -> bool {
    nodes.iter().filter(|n| is_written(n)).any(|n| match &n.kind {
        NodeKind::Group { clip: false, .. } => draws_over(n, symbols, page),
        NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } => {
            (!clip || reaches(n, symbols, page)) && has_group_over(children, symbols, page)
        }
        _ => false,
    })
}

/// A page's placement: document space (y down) to the page's coordinates (from its center, y up).
struct Page {
    center: Point,
}

impl Page {
    fn pt(&self, p: Point) -> cd::Pt {
        cd::Pt { x: p.x - self.center.x, y: self.center.y - p.y }
    }

    /// `bp` in the page's coordinates. A quadratic segment becomes the cubic that draws it.
    fn path(&self, bp: &BezPath) -> cd::Path {
        let mut subpaths: Vec<cd::SubPath> = Vec::new();
        // The current point and the start of the current subpath, in document space.
        let (mut last, mut start) = (Point::ZERO, Point::ZERO);
        for el in bp.elements() {
            match *el {
                PathEl::MoveTo(p) => {
                    subpaths.push(cd::SubPath { start: self.pt(p), segments: Vec::new(), closed: false });
                    (last, start) = (p, p);
                }
                PathEl::LineTo(p) => {
                    self.segment(&mut subpaths, last, cd::Segment::Line(self.pt(p)));
                    last = p;
                }
                PathEl::QuadTo(c, p) => {
                    let (c1, c2) = (last + (c - last) * (2.0 / 3.0), p + (c - p) * (2.0 / 3.0));
                    self.segment(&mut subpaths, last, cd::Segment::Cubic(self.pt(c1), self.pt(c2), self.pt(p)));
                    last = p;
                }
                PathEl::CurveTo(c1, c2, p) => {
                    self.segment(&mut subpaths, last, cd::Segment::Cubic(self.pt(c1), self.pt(c2), self.pt(p)));
                    last = p;
                }
                PathEl::ClosePath => {
                    if let Some(s) = subpaths.last_mut() {
                        s.closed = true;
                    }
                    last = start;
                }
            }
        }
        // A subpath of a lone point draws nothing.
        subpaths.retain(|s| !s.segments.is_empty());
        cd::Path { subpaths }
    }

    /// Add `seg` to the open subpath, or to a new one from `from` after a close.
    fn segment(&self, subpaths: &mut Vec<cd::SubPath>, from: Point, seg: cd::Segment) {
        match subpaths.last_mut() {
            Some(s) if !s.closed => s.segments.push(seg),
            _ => subpaths.push(cd::SubPath { start: self.pt(from), segments: vec![seg], closed: false }),
        }
    }

    /// The fills and strokes of one layer as shapes, in paint order. A fill followed by a stroke of
    /// the same path is one shape with both. A path with no segments draws nothing and is left out.
    fn objects(&self, swatches: &[Swatch], painted: &[Painted], note: &mut impl FnMut(&str)) -> Vec<cd::Object> {
        let mut out = Vec::with_capacity(painted.len());
        let mut i = 0;
        while let Some(op) = painted.get(i) {
            i += 1;
            let shape = match op {
                Painted::Fill { path, rule, rgb, paint } => {
                    let outline = match painted.get(i) {
                        Some(s @ Painted::Stroke { path: stroked, .. }) if stroked == path => {
                            i += 1;
                            outline(swatches, s, note)
                        }
                        _ => None,
                    };
                    let fill = color(swatches, *rgb, paint.as_ref());
                    let mut shape = cd::Shape::new(cd::Geometry::Path(self.path(path)), cd::Matrix::IDENTITY, Some(fill), outline);
                    shape.nonzero = *rule == FillRule::NonZero;
                    shape
                }
                Painted::Stroke { path, .. } => {
                    cd::Shape::new(cd::Geometry::Path(self.path(path)), cd::Matrix::IDENTITY, None, outline(swatches, op, note))
                }
                Painted::Nothing { path } => cd::Shape::new(cd::Geometry::Path(self.path(path)), cd::Matrix::IDENTITY, None, None),
            };
            if matches!(&shape.geometry, cd::Geometry::Path(p) if p.subpaths.is_empty()) {
                continue;
            }
            out.push(cd::Object::Shape(Box::new(shape)));
        }
        out
    }
}

/// How far (points) a path may reach past its page before the export says art crosses the edge.
const PAGE_EDGE_TOLERANCE: f64 = 0.01;

/// The outline of a stroke: its width, color, cap, join and dashes in stroke widths. The file holds
/// no miter limit, so a mitered stroke with a limit other than the one a stroke opens with is
/// named in the warnings.
fn outline(swatches: &[Swatch], p: &Painted, note: &mut impl FnMut(&str)) -> Option<cd::Outline> {
    let Painted::Stroke { rgb, paint, width, cap, join, miter, dash, .. } = p else { return None };
    if *join == LineJoin::Miter && *miter != StrokeLayer::new(Paint::None, *width).miter_limit {
        note(MITER_LIMITS);
    }
    let dashes = match dash {
        Some(d) if *width > 0.0 => {
            if d.offset != 0.0 {
                note(DASH_OFFSETS);
            }
            if d.align_corners {
                note(ALIGNED_DASHES);
            }
            d.pattern.iter().map(|x| x / width).collect()
        }
        _ => Vec::new(),
    };
    Some(cd::Outline {
        width: *width,
        color: color(swatches, *rgb, paint.as_ref()),
        cap: match cap {
            LineCap::Butt => cd::Cap::Butt,
            LineCap::Round => cd::Cap::Round,
            LineCap::Square => cd::Cap::Square,
        },
        join: match join {
            LineJoin::Miter => cd::Join::Miter,
            LineJoin::Round => cd::Join::Round,
            LineJoin::Bevel => cd::Join::Bevel,
        },
        dashes,
        behind_fill: false,
        scale_with: false,
    })
}

/// The color a fill or stroke is written in: Registration, a spot color at its tint with the look
/// of its swatch among `swatches`, or the solid color in its own model. A pattern written as one
/// color arrives as a solid paint in the color the document shows. Use `rgb` for a Lab color and
/// for the one color of a gradient.
fn color(swatches: &[Swatch], rgb: [u8; 3], paint: Option<&Paint>) -> cd::Color {
    let from_rgb = |[r, g, b]: [u8; 3]| cd::Color::Rgb([r, g, b].map(|v| f32::from(v) / 255.0));
    let Some(Paint::Solid { color, swatch, tint }) = paint else { return from_rgb(rgb) };
    if swatch.as_deref() == Some(REGISTRATION) {
        return cd::Color::Registration;
    }
    if let Some(s) = swatch.as_deref().and_then(|name| swatches.iter().find(|s| s.name == name)).filter(|s| s.spot) {
        let look = s.paint.color().map(|c| {
            let [r, g, b, _] = c.to_rgba8(1.0);
            [r, g, b].map(|v| f32::from(v) / 255.0)
        });
        return cd::Color::Spot { name: s.name.clone(), tint: tint.clamp(0.0, 1.0), look };
    }
    match *color {
        Color::Rgb { r, g, b } => cd::Color::Rgb([r, g, b]),
        Color::Cmyk { c, m, y, k } => cd::Color::Cmyk([c, m, y, k]),
        Color::Gray { k } => cd::Color::Gray(k),
        Color::Lab { .. } => from_rgb(rgb),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{Session, cdr, format};
    use super::*;

    /// The export of a document that opens with fewer objects or anchors than the file holds has a
    /// warning, and the file is written whole.
    #[test]
    fn a_file_that_opens_only_in_part_is_named() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        for x in [10, 60] {
            s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 40, "height": 30})).unwrap();
        }
        let doc = &s.doc().unwrap().doc;
        let whole = encode(doc, format("cmx").unwrap(), &json!({}), None).unwrap();
        assert!(!whole.warnings.iter().any(|w| w == OPENS_IN_PART), "{:?}", whole.warnings);
        // Two rectangles of four anchors each.
        for (anchors, objects, named) in [(8, 2, false), (7, 2, true), (8, 1, true)] {
            let enc = encode_checked(doc, format("cmx").unwrap(), &json!({}), None, |b| cdr::cmx_opens_within(b, anchors, objects)).unwrap();
            assert_eq!(enc.warnings.iter().any(|w| w == OPENS_IN_PART), named, "{anchors} anchors, {objects} objects: {:?}", enc.warnings);
            assert!(enc.files == whole.files, "{anchors} anchors, {objects} objects");
        }
    }

    /// The export of more pages than a drawing has room for side by side holds them all and has the
    /// warning.
    #[test]
    fn pages_that_do_not_open_again_are_named() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 40, "height": 30})).unwrap();
        let mut doc = Document::clone(&s.doc().unwrap().doc);
        let mut board = doc.artboards[0].clone();
        board.rect.x1 = board.rect.x0 + 150_000.0;
        for (pages, named) in [(2, false), (30, true)] {
            doc.artboards = vec![board.clone(); pages];
            let enc = encode(&doc, format("cmx").unwrap(), &json!({}), Some(true)).unwrap();
            assert_eq!(enc.warnings.iter().any(|w| w == OPENS_IN_PART), named, "{pages} pages: {:?}", enc.warnings);
            let [(_, bytes)] = enc.files.as_slice() else { panic!("{} files", enc.files.len()) };
            assert_eq!(craft_cdr::read_cmx(bytes, Limits::default()).unwrap().pages.len(), pages);
            assert_eq!(cdr::import_cmx(bytes).unwrap().0.artboards.len() < pages, named, "{pages} pages");
        }
    }

    /// The export of an artboard with a side that opens at another length has a warning, the file keeps the
    /// side, and the import of the file changes it with a warning.
    #[test]
    fn page_sides_that_open_changed_are_named() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 0, "width": 40, "height": 30})).unwrap();
        let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        for (size, opens, short, long) in [
            ((200.0, 300.0), (200.0, 300.0), false, false),
            ((200.0, 0.5), (200.0, 1.0), true, false),
            ((200_000.0, 300.0), (163_830.0, 300.0), false, true),
            ((0.5, 200_000.0), (1.0, 163_830.0), true, true),
        ] {
            let mut doc = Document::clone(&s.doc().unwrap().doc);
            let rect = &mut doc.artboards[0].rect;
            (rect.x1, rect.y1) = (rect.x0 + size.0, rect.y0 + size.1);
            let enc = encode(&doc, format("cmx").unwrap(), &json!({}), None).unwrap();
            assert_eq!(enc.warnings.iter().any(|w| w == PAGES_RESIZED), short || long, "{size:?}: {:?}", enc.warnings);
            let [(_, bytes)] = enc.files.as_slice() else { panic!("{} files", enc.files.len()) };
            let pages = craft_cdr::read_cmx(bytes, Limits::default()).unwrap().pages;
            assert!(pages[0].size.is_some_and(|held| near(held, size)), "{size:?}: {:?}", pages[0].size);
            let (opened, warnings) = cdr::import_cmx(bytes).unwrap();
            let board = opened.artboards[0].rect;
            assert!(near((board.width(), board.height()), opens), "{size:?}: {board:?}");
            let named = |what: &str| warnings.iter().any(|w| w.contains(what));
            assert_eq!((named("shorter than 1 pt"), named("longer than 163,830 pt")), (short, long), "{size:?}: {warnings:?}");
        }
    }

    #[test]
    fn a_page_side_that_rounds_to_zero_is_refused() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let mut doc = Document::clone(&s.doc().unwrap().doc);
        let rect = &mut doc.artboards[0].rect;
        // This width rounds to zero in the file's 0.1 µm units.
        rect.x1 = rect.x0 + 0.0001;
        let err = encode(&doc, format("cmx").unwrap(), &json!({}), None).err().expect("the page side rounds to zero");
        assert!(err.to_string().contains("past the page size limit"), "{err}");
    }

    /// The export of pages that all fit, with art that crosses the right edge of each, has the warning when
    /// the art of the last page reaches past the document's range, and the import leaves only that out.
    #[test]
    fn art_past_the_range_of_the_document_is_named() {
        for (x, named) in [(100, false), (159_960, true)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
            s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 100, "height": 30})).unwrap();
            let mut doc = Document::clone(&s.doc().unwrap().doc);
            let mut board = doc.artboards[0].clone();
            board.rect.x1 = board.rect.x0 + 159_965.0;
            doc.artboards = vec![board; 25];
            let enc = encode(&doc, format("cmx").unwrap(), &json!({}), Some(true)).unwrap();
            assert_eq!(enc.warnings.iter().any(|w| w == OPENS_IN_PART), named, "at {x}: {:?}", enc.warnings);
            let [(_, bytes)] = enc.files.as_slice() else { panic!("{} files", enc.files.len()) };
            let opened = cdr::import_cmx(bytes).unwrap().0;
            let rectangles = if named { 24 } else { 25 };
            assert_eq!((opened.artboards.len(), opened.native_read_size().1), (25, 4 * rectangles), "at {x}");
        }
    }
}
