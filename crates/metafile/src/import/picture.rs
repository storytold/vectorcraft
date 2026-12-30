//! EMF (with or without EMF+ records) and WMF files: `craft_metafile` plays the records into a
//! picture, and the picture's items become document objects here.
//!
//! - A filled or stroked path becomes a path with a fill and a stroke (caps, joins, miter limit
//!   and dashes from the pen). Opaque solid strokes with round caps and round joins drawn one after
//!   another, each starting where the last one ended, with the same pen and clip, join into one
//!   path. Other strokes stay apart, each with its own caps and its own dashes. A path that is
//!   only filled comes in with every figure closed.
//! - A path filled with a pattern, hatched, texture or gradient brush is filled with a pattern
//!   whose art is one image, the brush's tile, repeating from where the file starts it. Brushes
//!   with the same tile at the same size share a pattern. A tile of one color is a solid fill, and
//!   a brush fills with its tile's average color past [`MAX_PATTERNS`] patterns per file or
//!   [`MAX_TILE_PIXELS`] tile pixels per chunk.
//! - A bitmap becomes an image (its pixels as PNG) placed where the picture draws it, turned or
//!   skewed with it.
//! - Text becomes point type in the font the file names, underlined or struck through as the font
//!   is, and clipped to its rectangle when the file clips it. Characters the file gives advances
//!   for are spaced by them: tracking on each character, with pair kerning off. On a single left
//!   to right line, the characters after an advance that tracking can't give (further than its
//!   range reaches, or a tab) are point type of their own, and an underline or strikethrough is carried across the space between.
//!   It is also carried on to the end of the last character's advance. Underlined or struck-through
//!   spaces without other characters are a path of their bars. Type on more than one line
//!   is placed a line at a time: each line is aligned by its own advances and split as a single
//!   line is. A character cell runs from the font's OS/2 usWinAscent above the baseline to its
//!   usWinDescent below it, and top or bottom aligned text has the top or the bottom of its cells
//!   at the reference point. Text drawn in the opaque background mode (the mode a playback starts
//!   in) has one rectangle of the background color behind the character cells of each line, as
//!   far as its advances reach.
//! - Clip regions and clip paths become clipping groups around what they clip; a rectangle around
//!   the whole picture clips nothing and is left out. A clip to the outside of a shape, and one
//!   that reaches too far, a rectangle around the picture included, is cut to the box of the
//!   picture and the art it clips.
//!
//! A WMF without a placeable header is read at 1440 units an inch, and one whose placeable box is
//! empty or inverted at the units an inch the header gives. Either one that draws in a metric map
//! mode (MM_LOMETRIC to MM_TWIPS) is read at 96 pixels an inch, as `craft_metafile` plays those
//! modes. An EMF without a usable frame is read at its device's pixels a millimetre (96
//! pixels an inch when the header doesn't say).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use craft_geom::{Affine, BezPath, FillRule, PathData, PathEl, Point, Rect, Shape, shapes};
use craft_metafile::{Cap, ClipPath, EmfPhysicalSize, HAlign, Item, Join, LineStyle, Seg, UnitFacts, VAlign};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::cancel;
use vectorcraft_doc::clipnest::{Clip, Drawn, MAX_NEST, deep_clips, nest};
use vectorcraft_doc::source::{Chunks, Source, SourceError, need_memory};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Dash, Document, FillLayer, ImageBlob, ImageObject, Justify, LayerColor, LineCap, LineJoin, Node, NodeId,
    NodeKind, PatternDef, StrokeLayer, TextObject, TextRun, miter_limit_in_range,
};

use super::cut::{cut_to, wide};
use super::{BAD_IMAGE, FAR_AWAY, HAIRLINE, LIMIT, MAX_NODES, around, chunks, rgb, sane};
use crate::dib::Rgba;
use crate::{Imported, Kind, ReadError};

/// Most patterns made for one file. An object finds its pattern by name among all of them.
const MAX_PATTERNS: usize = 1000;
/// Most pixels of brush tiles read into patterns for each chunk of a file, tiles that share a pattern
/// included.
const MAX_TILE_PIXELS: usize = 1 << 24;
/// Past the objects of one chunk, how many times the import checks the free memory while it makes as
/// many again.
const MEMORY_CHECKS: usize = 8;
/// The memory of an object's own parts, with its clips.
const OBJECT_BYTES: usize = size_of::<(Vec<Arc<Clip>>, Node)>();
/// How many items are made into objects between looks at whether the work is canceled.
const CANCEL_CHECK: usize = 1024;
/// Most positions a fill may give a pattern: `PatternDef::offsets_covering` gives none past them.
const MAX_POSITIONS: f64 = 250_000.0;
/// Most colors of a tile whose pixels keep hard edges: a hatch or a bitmap of a few colors. One of
/// more colors, such as a photo, is smoothed as images are, and so is a gradient or a texture
/// sampled over the shape it fills, whatever its colors.
const HARD_COLORS: usize = 16;

const PATTERNS: &str = "pattern brushes that can't be kept as patterns are filled with their average color";
const ENDS_EARLY: &str = "the file ends early: what it held was imported";
const TOO_MANY: &str = "the file has more than 1,048,576 objects for each 4 MB of it: the rest are left out";
const AT_LIMIT: &str = "the file or a picture inside it reached a limit on what one file may hold: what came after the limit was not read";
pub(crate) const PICT_TRUNCATED: &str = "the picture is cut short or reached a limit on what one file may hold: what came after was not read";

/// Points a unit of a WMF without a placeable header (1440 units an inch).
const WMF_UNIT: f64 = 72.0 / 1440.0;
/// Points a pixel at 96 pixels an inch.
const PT_PER_PX: f64 = 72.0 / 96.0;
/// Points a millimetre.
const PT_PER_MM: f64 = 72.0 / 25.4;

/// Points a picture unit across and down. `craft_metafile` gives a placeable WMF with a box and an
/// EMF with a frame in points, and other files in their logical units (WMF; pixels in a metric map
/// mode) or device units (EMF). The file's frame and unit facts come from
/// [`craft_metafile::PartReader::unit_facts`]; the fallback scales here are VectorCraft's policy.
fn unit(facts: Option<UnitFacts>) -> (f64, f64) {
    match facts {
        Some(UnitFacts::WmfPlaceableFrame) => (1.0, 1.0),
        // `craft_metafile` plays the metric map modes at 96 pixels an inch, whatever the window.
        Some(UnitFacts::WmfMetricMap) => (PT_PER_PX, PT_PER_PX),
        // Without a placeable header, or with no units an inch in it: 1440 units an inch.
        Some(UnitFacts::WmfLogical { units_per_inch }) => {
            let k = units_per_inch.map_or(WMF_UNIT, |inch| 72.0 / f64::from(inch));
            (k, k)
        }
        Some(UnitFacts::Emf { has_frame, device }) => {
            // Device pixels a millimetre on each axis.
            let px_mm = device.map(|d| {
                let (w, h) = (f64::from(d.pixels.0), f64::from(d.pixels.1));
                let (mw, mh) = match d.physical_size {
                    EmfPhysicalSize::Micrometres(w, h) => (f64::from(w) / 1000.0, f64::from(h) / 1000.0),
                    EmfPhysicalSize::Millimetres(w, h) => (f64::from(w), f64::from(h)),
                };
                (w / mw, h / mh)
            });
            let ok = |v: f64| v.is_finite() && v > 0.0;
            match px_mm {
                Some(_) if has_frame => (1.0, 1.0),
                Some((x, y)) if ok(x) && ok(y) => (PT_PER_MM / x, PT_PER_MM / y),
                _ => (PT_PER_PX, PT_PER_PX),
            }
        }
        // Not reached: `crate::sniff` accepted the file through the same shared sniff.
        None => (PT_PER_PX, PT_PER_PX),
    }
}

/// What a stroke is drawn with, to tell whether two strokes join into one path.
#[derive(Clone, PartialEq)]
struct Pen {
    color: [u8; 4],
    width: f32,
    line: LineStyle,
    even_odd: bool,
    chain: Vec<u32>,
}

/// Strokes drawn one after another, not added yet: their pen, clips and path (document space).
struct Pending {
    pen: Pen,
    clips: Vec<Arc<Clip>>,
    path: BezPath,
}

/// What `craft_metafile` counted as not read or not played as the file asks.
struct Lost {
    /// Records of kinds it doesn't read.
    skipped: u32,
    /// Images, and pattern brushes (a pen's included), whose bitmap it couldn't read.
    images: u32,
    /// Clip changes it didn't apply as the file sets them.
    clips: u32,
    /// Raster operations drawn another way or left out.
    rops: u32,
}

impl Lost {
    /// The warnings, one for each kind that was counted. The forms for one and for more are whole
    /// sentences, which a translation can match.
    fn warnings(&self) -> Vec<String> {
        let mut out = vec![];
        match self.skipped {
            0 => {}
            n @ 1 => out.push(format!("{n} record of kinds VectorCraft doesn't read was skipped")),
            n => out.push(format!("{n} records of kinds VectorCraft doesn't read were skipped")),
        }
        match self.images {
            0 => {}
            n @ 1 => out.push(format!("{n} image or pattern brush that couldn't be read was left out")),
            n => out.push(format!("{n} images or pattern brushes that couldn't be read were left out")),
        }
        match self.clips {
            0 => {}
            n @ 1 => {
                out.push(format!("{n} clip couldn't be applied as the file sets it: what is drawn after it may show more or less than the file does"))
            }
            n => out.push(format!(
                "{n} clips couldn't be applied as the file sets them: what is drawn after them may show more or less than the file does"
            )),
        }
        match self.rops {
            0 => {}
            n @ 1 => {
                out.push(format!("{n} raster operation VectorCraft doesn't play (such as inverting what is below) was drawn another way or left out"))
            }
            n => out
                .push(format!("{n} raster operations VectorCraft doesn't play (such as inverting what is below) were drawn another way or left out")),
        }
        out
    }
}

/// Clip paths already made, by address (the `Arc` keeps the address from being reused); None for
/// one that clips nothing in the picture.
type MadeClips = HashMap<*const ClipPath, (Arc<ClipPath>, Option<Arc<Clip>>)>;
/// The last clip region and the clip made for it.
type MadeRegion = (Vec<[f32; 4]>, Option<Arc<Clip>>);
/// The fills made of brush tiles, by address: items filled with the same brush share its tile. None
/// for a clear tile. The `Weak` keeps the address from being reused, and the tile's pixels are freed
/// once the last item that uses it has been read.
type TileFills = HashMap<*const craft_metafile::Tile, (Weak<craft_metafile::Tile>, Option<FillLayer>)>;

struct Mapper {
    /// Picture units → points.
    xf: Affine,
    /// How much lengths (stroke widths, dashes) grow from the picture to points.
    k: f64,
    frame: Rect,
    doc: Document,
    out: Drawn,
    warnings: Vec<String>,
    next_clip: u32,
    /// The ids of the clips to cut once everything they clip is known.
    wide: HashSet<u32>,
    paths: MadeClips,
    region: Option<MadeRegion>,
    pending: Option<Pending>,
    /// How the objects being added, the strokes waiting included, mix with those below.
    blend: BlendMode,
    fills: TileFills,
    /// The names of the patterns made, by the key of their image, the size of its pixels (the bits
    /// of the width and height in points) and whether the pixels keep hard edges.
    patterns: HashMap<(String, [u64; 2], bool), String>,
    /// Pixels of brush tiles that may still be read into patterns.
    tile_pixels: usize,
    /// The pixels past those of one chunk, which are read only while memory is free for them.
    more_tile_pixels: usize,
    /// Most objects that one chunk of the file may make: [`MAX_NODES`], or fewer in a test.
    chunk_nodes: usize,
    /// Most objects that all the chunks of the file may make.
    most_nodes: usize,
    /// The free memory ran out: nothing more is made, and [`Mapper::finish`] fails.
    no_memory: bool,
}

fn color(c: [u8; 4]) -> Paint {
    rgb([c[0], c[1], c[2]])
}

/// A fill of one color; None for a clear one.
fn solid(c: [u8; 4]) -> Option<FillLayer> {
    let mut f = FillLayer::new(color(c));
    f.opacity = f32::from(c[3]) / 255.0;
    (c[3] > 0).then_some(f)
}

/// Whether a tile has at most [`HARD_COLORS`] colors.
fn few_colors(rgba: &[u8]) -> bool {
    let mut seen: Vec<[u8; 4]> = Vec::with_capacity(HARD_COLORS);
    rgba.as_chunks::<4>().0.iter().all(|p| {
        let known = seen.contains(p);
        if !known && seen.len() < HARD_COLORS {
            seen.push(*p);
            return true;
        }
        known
    })
}

/// The average color of a tile's pixels, weighted by their alpha, and their average alpha; None
/// for a clear tile.
fn average(rgba: &[u8]) -> Option<[u8; 4]> {
    let pixels = rgba.as_chunks::<4>().0;
    let mut sum = [0u64; 4];
    for p in pixels {
        let a = u64::from(p[3]);
        sum[0] += u64::from(p[0]) * a;
        sum[1] += u64::from(p[1]) * a;
        sum[2] += u64::from(p[2]) * a;
        sum[3] += a;
    }
    let a = sum[3];
    let alpha = (a / pixels.len().max(1) as u64) as u8;
    (a > 0).then(|| [((sum[0] + a / 2) / a) as u8, ((sum[1] + a / 2) / a) as u8, ((sum[2] + a / 2) / a) as u8, alpha.max(1)])
}

impl Mapper {
    fn new(width: f64, height: f64, (kx, ky): (f64, f64)) -> Self {
        let side = |v: f64| if v.is_finite() { v.clamp(1.0, LIMIT) } else { 1.0 };
        let (w, h) = (side(width * kx), side(height * ky));
        let mut doc = Document::new(w, h);
        doc.layers.clear();
        Self {
            xf: Affine::scale_non_uniform(kx, ky),
            // The mean of the two, as the reader scales stroke lengths.
            k: (kx + ky) / 2.0,
            frame: Rect::new(0.0, 0.0, w, h),
            doc,
            out: vec![],
            warnings: vec![],
            next_clip: 0,
            wide: HashSet::new(),
            paths: HashMap::new(),
            region: None,
            pending: None,
            blend: BlendMode::Normal,
            fills: HashMap::new(),
            patterns: HashMap::new(),
            tile_pixels: MAX_TILE_PIXELS,
            more_tile_pixels: 0,
            chunk_nodes: MAX_NODES,
            most_nodes: MAX_NODES,
            no_memory: false,
        }
    }

    /// Allows the file the limits of one chunk for each of its `chunks`.
    fn in_chunks(mut self, chunks: Chunks) -> Self {
        self.tile_pixels = chunks.count(MAX_TILE_PIXELS);
        self.more_tile_pixels = self.tile_pixels - MAX_TILE_PIXELS;
        self.most_nodes = chunks.count(self.chunk_nodes);
        self
    }

    fn warn(&mut self, w: &str) {
        if !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }

    fn path(&self, segs: &[Seg]) -> BezPath {
        let mut bp = craft_metafile::bez_path(segs);
        bp.apply_affine(self.xf);
        bp
    }

    /// A clip of `path` (document space), or None when it clips nothing in the picture. A rectangle
    /// that reaches too far on some sides only is cut later ([`Mapper::cut_wide`]), as art past the
    /// picture may be outside it.
    fn clip(&mut self, mut path: BezPath, rule: FillRule) -> Option<Arc<Clip>> {
        if around(&path, self.frame) {
            let b = path.bounding_box();
            // One that reaches too far on every side holds all the art an import keeps.
            if sane(b) || b.contains_rect(Rect::new(-LIMIT, -LIMIT, LIMIT, LIMIT)) {
                return None;
            }
            // Its sides can be off upright by a rounding step of its far corners.
            path = shapes::rectangle(b).to_bezpath();
        }
        self.next_clip += 1;
        if wide(&path, self.frame) {
            self.wide.insert(self.next_clip);
        }
        Some(Arc::new(Clip { id: self.next_clip, region: Some((path, rule)) }))
    }

    /// The clips an item is drawn under, outermost first; None when it shows nowhere.
    fn chain(&mut self, region: Option<Vec<[f32; 4]>>, clips: &[Arc<ClipPath>]) -> Option<Vec<Arc<Clip>>> {
        let mut chain = vec![];
        if let Some(rects) = region {
            if rects.is_empty() {
                return None;
            }
            let made = match &self.region {
                Some((last, made)) if *last == rects => made.clone(),
                _ => {
                    let mut bp = BezPath::new();
                    for [x0, y0, x1, y1] in &rects {
                        bp.extend(shapes::rectangle(Rect::new(f64::from(*x0), f64::from(*y0), f64::from(*x1), f64::from(*y1))).to_bezpath());
                    }
                    bp.apply_affine(self.xf);
                    let made = self.clip(bp, FillRule::NonZero);
                    self.region = Some((rects, made.clone()));
                    made
                }
            };
            chain.extend(made);
        }
        for c in clips {
            let key = Arc::as_ptr(c);
            let made = match self.paths.get(&key) {
                Some((_, made)) => made.clone(),
                None => {
                    let bp = self.path(&c.segs);
                    let made = self.clip(bp, if c.even_odd { FillRule::EvenOdd } else { FillRule::NonZero });
                    self.paths.insert(key, (c.clone(), made.clone()));
                    made
                }
            };
            chain.extend(made);
        }
        if chain.len() > MAX_NEST {
            chain.truncate(MAX_NEST);
            self.warn(&deep_clips());
        }
        Some(chain)
    }

    fn push(&mut self, clips: Vec<Arc<Clip>>, mut node: Node) {
        if self.no_memory {
            return;
        }
        if self.out.len() >= self.most_nodes {
            return self.warn(TOO_MANY);
        }
        if !node.visual_bounds().is_none_or(sane) {
            return self.warn(FAR_AWAY);
        }
        node.id = self.doc.alloc_id();
        node.blend = self.blend;
        // Past the objects of one chunk, the free memory is checked now and then, and when the objects move
        // to a buffer for twice as many.
        let made = self.out.len();
        let grown = if made == self.out.capacity() { 2 * made } else { 0 };
        if made >= self.chunk_nodes && (grown > 0 || made.is_multiple_of(self.chunk_nodes / MEMORY_CHECKS)) {
            self.no_memory = need_memory(grown.saturating_mul(OBJECT_BYTES) as u64).is_err();
        }
        if !self.no_memory {
            self.out.push((clips, node));
        }
    }

    /// Add the strokes waiting to be joined.
    fn flush(&mut self) {
        if let Some(p) = self.pending.take() {
            let node = self.path_node(p.path, None, Some((p.pen.color, p.pen.width, &p.pen.line)), p.pen.even_odd);
            if let Some(n) = node {
                self.push(p.clips, n);
            }
        }
    }

    /// The stroke of a pen `width` wide in color `c` with `line`'s style. Its weight and dashes are
    /// the picture's, also past the ranges a document takes: the crate's import functions keep them
    /// in range, or the caller that scales the art does ([`crate::import_to_scale`]).
    fn stroke_layer(&self, c: [u8; 4], width: f32, line: &LineStyle) -> StrokeLayer {
        let w = f64::from(width) * self.k;
        let mut st = StrokeLayer::new(color(c), if w > 0.0 && w.is_finite() { w } else { HAIRLINE });
        st.opacity = f32::from(c[3]) / 255.0;
        st.cap = match line.cap {
            Cap::Round => LineCap::Round,
            Cap::Square => LineCap::Square,
            Cap::Flat => LineCap::Butt,
        };
        st.join = match line.join {
            Join::Round => LineJoin::Round,
            Join::Bevel => LineJoin::Bevel,
            Join::Miter => LineJoin::Miter,
        };
        let miter = f64::from(line.miter_limit);
        if miter.is_finite() && miter >= 1.0 {
            st.miter_limit = miter_limit_in_range(miter);
        }
        let dash = Dash { pattern: line.dash.iter().map(|d| f64::from(*d) * self.k).collect(), offset: 0.0, align_corners: false };
        st.dash = dash.is_dashed().then_some(dash);
        st
    }

    /// A path node painted with `fill` and `stroke`; None when neither shows. A path that is only
    /// filled has every figure closed, as a fill closes it: a figure a file fills without closing
    /// it (FILLPATH without CLOSEFIGURE) comes in as a closed path.
    fn path_node(&self, bp: BezPath, fill: Option<FillLayer>, stroke: Option<([u8; 4], f32, &LineStyle)>, even_odd: bool) -> Option<Node> {
        if bp.elements().is_empty() {
            return None;
        }
        let bp = if stroke.is_none() { closed_figures(&bp) } else { bp };
        let mut items: Vec<_> = fill.map(AppearanceItem::Fill).into_iter().collect();
        if let Some((c, w, line)) = stroke.filter(|s| s.0[3] > 0) {
            items.push(AppearanceItem::Stroke(self.stroke_layer(c, w, line)));
        }
        if items.is_empty() {
            return None;
        }
        let mut n = Node::path(NodeId(0), PathData::from_bezpath(&bp), Appearance { items, ..Appearance::default() });
        if let NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = if even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
        }
        Some(n)
    }

    /// Add an item that mixes with those below it by `blend`.
    fn blended(&mut self, item: Item, blend: BlendMode) {
        if blend != self.blend {
            self.flush();
            self.blend = blend;
        }
        self.item(item);
    }

    fn item(&mut self, item: Item) {
        match item {
            Item::Path { segs, fill, stroke, line, even_odd, region, clips } => {
                let Some(chain) = self.chain(region, &clips) else { return self.flush() };
                let bp = self.path(&segs);
                // An open stroke with nothing filled waits, to join the next one.
                if let (None, Some((c, w))) = (fill, stroke)
                    && !segs.iter().any(|s| matches!(s, Seg::Close))
                {
                    // A stroke that reaches too far is left out here, before it joins the strokes
                    // waiting, so they are still added.
                    let half = f64::from(w) * self.k;
                    let half = if half > 0.0 && half.is_finite() { half / 2.0 } else { HAIRLINE / 2.0 };
                    if !sane(bp.bounding_box().inflate(half, half)) {
                        self.flush();
                        return self.warn(FAR_AWAY);
                    }
                    let pen = Pen { color: c, width: w, line, even_odd, chain: chain.iter().map(|c| c.id).collect() };
                    let start = bp.elements().first().and_then(|e| match e {
                        PathEl::MoveTo(p) => Some(*p),
                        _ => None,
                    });
                    // A translucent stroke stays apart, so where strokes overlap each one shows. So
                    // does a dashed one, whose dashes start at its own start, and one whose caps
                    // or joins aren't round: a join where two strokes meet is not their two caps.
                    if let Some(p) = &mut self.pending
                        && p.pen == pen
                        && pen.color[3] == u8::MAX
                        && pen.line.dash.is_empty()
                        && matches!((&pen.line.cap, &pen.line.join), (Cap::Round, Join::Round))
                        && start.is_some()
                        && p.path.elements().last().and_then(|e| e.end_point()) == start
                    {
                        p.path.extend(bp.elements().iter().skip(1).copied());
                        return;
                    }
                    self.flush();
                    self.pending = Some(Pending { pen, clips: chain, path: bp });
                    return;
                }
                self.flush();
                let stroke = stroke.map(|(c, w)| (c, w, &line));
                if let Some(n) = self.path_node(bp, fill.and_then(solid), stroke, even_odd) {
                    self.push(chain, n);
                }
            }
            Item::Pattern { segs, even_odd, tile, region, clips } => {
                self.flush();
                let Some(chain) = self.chain(region, &clips) else { return };
                let Some(mut fill) = self.tile_fill(&tile) else { return };
                let bp = self.path(&segs);
                if self.too_dense(&fill, bp.bounding_box())
                    && let Some(flat) = average(&tile.rgba).and_then(solid)
                {
                    fill = flat;
                    self.warn(PATTERNS);
                }
                if let Some(n) = self.path_node(bp, Some(fill), None, even_odd) {
                    self.push(chain, n);
                }
            }
            Item::Bitmap { transform, width, height, rgba, region, clips, .. } => {
                self.flush();
                let Some(chain) = self.chain(region, &clips) else { return };
                self.image(Rgba { width, height, pixels: rgba }, Affine::new(transform), chain);
            }
            Item::Text(t) => {
                self.flush();
                let Some(mut chain) = self.chain(t.region.clone(), &t.clips) else { return };
                // The text's own clip rectangle, inside the others.
                if let Some([x0, y0, x1, y1]) = t.clip {
                    let mut bp = shapes::rectangle(Rect::new(f64::from(x0), f64::from(y0), f64::from(x1), f64::from(y1)).abs()).to_bezpath();
                    bp.apply_affine(self.xf);
                    if let Some(own) = self.clip(bp, FillRule::NonZero) {
                        // Past the stack, the text's own clip takes the innermost place kept.
                        if chain.len() >= MAX_NEST {
                            chain.truncate(MAX_NEST.saturating_sub(1));
                            self.warn(&deep_clips());
                        }
                        chain.push(own);
                    }
                }
                self.text(&t, chain);
            }
        }
    }

    /// The fill of a brush tile: a solid color, a pattern, or the tile's average color when no more
    /// patterns fit. None for a clear tile.
    fn tile_fill(&mut self, tile: &Arc<craft_metafile::Tile>) -> Option<FillLayer> {
        if let Some((_, fill)) = self.fills.get(&Arc::as_ptr(tile)) {
            return fill.clone();
        }
        let average = average(&tile.rgba);
        let one = tile.rgba.as_chunks::<4>().0.windows(2).all(|w| w[0] == w[1]);
        let fill = average.and_then(|c| {
            if one {
                return solid(c);
            }
            let pattern = self.pattern(tile).map(FillLayer::new);
            if pattern.is_none() {
                self.warn(PATTERNS);
            }
            pattern.or_else(|| solid(c))
        });
        self.fills.insert(Arc::as_ptr(tile), (Arc::downgrade(tile), fill.clone()));
        fill
    }

    /// Does filling `area` with `fill` take more than [`MAX_POSITIONS`] of its pattern's tile, as an
    /// 8 × 8 hatch of a 600 dpi device does on a page?
    fn too_dense(&self, fill: &FillLayer, area: Rect) -> bool {
        let Paint::Pattern { pattern, .. } = &fill.paint else { return false };
        // The positions around the area count too.
        self.doc.pattern(pattern).is_some_and(|def| (area.width() / def.width() + 8.0) * (area.height() / def.height() + 8.0) > MAX_POSITIONS)
    }

    /// A pattern paint that repeats `tile` as the file places it. None past the limits, and for a
    /// tile whose size or place no pattern can have.
    fn pattern(&mut self, tile: &craft_metafile::Tile) -> Option<Paint> {
        let (width, height) = (tile.width, tile.height);
        // The size of one pixel and the tile's first corner, in points.
        let [kx, _, _, ky, ..] = self.xf.as_coeffs();
        let (x, y) = (f64::from(tile.cell[0]) * kx, f64::from(tile.cell[1]) * ky);
        let size = Rect::new(0.0, 0.0, x * f64::from(width), y * f64::from(height));
        let at = self.xf * Point::new(f64::from(tile.origin[0]), f64::from(tile.origin[1]));
        // A pattern's sides are at least a thousandth of a point.
        if !sane(size) || size.width() < 1e-3 || size.height() < 1e-3 || !sane(size + at.to_vec2()) {
            return None;
        }
        let pixels = (width as usize).checked_mul(height as usize).filter(|n| *n <= self.tile_pixels)?;
        self.tile_pixels -= pixels;
        // The tile's pixels and the image file made of them, each up to 4 bytes a pixel.
        if self.tile_pixels < self.more_tile_pixels && need_memory(8 * pixels as u64).is_err() {
            self.no_memory = true;
            return None;
        }
        let blob = ImageBlob::new("image/png", Rgba { width, height, pixels: tile.rgba.clone() }.to_png().ok()?);
        let key = blob.content_key();
        let hard = !tile.sampled && few_colors(&tile.rgba);
        let shared = (key.clone(), [x.to_bits(), y.to_bits()], hard);
        let xf = Affine::translate(at.to_vec2());
        if let Some(name) = self.patterns.get(&shared) {
            return Some(Paint::Pattern { pattern: name.clone(), xf });
        }
        if self.patterns.len() >= MAX_PATTERNS {
            return None;
        }
        self.doc.images.entry(key.clone()).or_insert(blob);
        let scale = Affine::scale_non_uniform(x, y);
        let im = ImageObject { key, width, height, xf: scale, link: None, placement: Default::default(), pixels: None };
        let mut art = Node::new(self.doc.alloc_id(), NodeKind::Image(Box::new(im)));
        if hard {
            art.extras_mut().pixelated = true;
        }
        let name = format!("Pattern {}", self.patterns.len() + 1);
        let mut def = PatternDef::new(&name, vec![Arc::new(art)]);
        def.tile = size;
        self.doc.patterns.push(def);
        self.patterns.insert(shared, name.clone());
        Some(Paint::Pattern { pattern: name, xf })
    }

    /// An image whose unit square `unit` places in the picture.
    fn image(&mut self, img: Rgba, unit: Affine, chain: Vec<Arc<Clip>>) {
        if img.width == 0 || img.height == 0 {
            return;
        }
        let xf = self.xf * unit * Affine::scale_non_uniform(1.0 / f64::from(img.width), 1.0 / f64::from(img.height));
        if !xf.as_coeffs().iter().all(|v| v.is_finite()) || xf.determinant().abs() < 1e-12 {
            return;
        }
        let Ok(png) = img.to_png() else { return self.warn(BAD_IMAGE) };
        let blob = ImageBlob::new("image/png", png);
        let key = blob.content_key();
        self.doc.images.entry(key.clone()).or_insert(blob);
        let im = ImageObject { key, width: img.width, height: img.height, xf, link: None, placement: Default::default(), pixels: None };
        self.push(chain, Node::new(NodeId(0), NodeKind::Image(Box::new(im))));
    }

    fn text(&mut self, t: &craft_metafile::Text, chain: Vec<Arc<Clip>>) {
        // The characters without NULs, and each one's advance (text units) when the file gives
        // one for every character: a NUL's advance goes to the character before it, or moves the
        // start when the string begins with one.
        let advances = t.dx.len() == t.text.chars().count() && t.dx.iter().all(|d| d.is_finite());
        let (mut s, mut dx) = (String::new(), Vec::new());
        // How far before and after its start each character's advances (its own and the NULs'
        // after it) reach (text units): an advance may be negative. And the advance of the NULs
        // that move the start, with how far they reach.
        let mut reach = Vec::new();
        let mut lead = Lead::default();
        for (c, d) in t.text.chars().zip(t.dx.iter().map(|d| f64::from(*d)).chain(std::iter::repeat(0.0))) {
            if c != '\0' {
                s.push(c);
                dx.push(d);
                reach.push((d.min(0.0), d.max(0.0)));
            } else if let (Some(last), Some(r)) = (dx.last_mut(), reach.last_mut()) {
                *last += d;
                *r = (r.0.min(*last), r.1.max(*last));
            } else {
                lead.by += d;
                lead.reach = (lead.reach.0.min(lead.by), lead.reach.1.max(lead.by));
            }
        }
        if !advances {
            dx.clear();
            reach.clear();
            lead = Lead::default();
        }
        // The leading NULs, of the text or of a string of NULs alone.
        let first = lead;
        // Type that draws nothing still fills its character cells on an opaque background.
        let background = t.background.filter(|c| c[3] > 0);
        let blank = s.trim().is_empty();
        let shows = !blank && t.color[3] > 0;
        // Blanks draw their underline and strikethrough alone.
        let bars = blank && !s.is_empty() && t.color[3] > 0 && (t.font.underline || t.font.strike);
        // A string of NULs only fills the cells across its advances.
        let nuls = s.is_empty() && first.reach.0 < first.reach.1 && background.is_some();
        if (s.is_empty() && !nuls) || !(shows || bars || background.is_some()) {
            return;
        }
        // Text space → document without the move: its vertical scale gives the type size, and what
        // is left of it (a turn, a stretch across) goes on the text object.
        let [a, b, c, d, ..] = t.transform;
        let linear = self.xf * Affine::new([a, b, c, d, 0.0, 0.0]);
        let [_, _, c, d, ..] = linear.as_coeffs();
        let k = c.hypot(d);
        let shape = if k > 1e-12 && k.is_finite() && linear.determinant().abs() > 1e-24 { Affine::scale(1.0 / k) * linear } else { Affine::IDENTITY };
        let (style, cell) = text_style(t, k, !dx.is_empty());
        // Where the baseline is below the reference point: the top or the bottom of the cell is at
        // the reference point.
        let drop = match t.v_align {
            VAlign::Baseline => 0.0,
            VAlign::Bottom => -cell.1,
            VAlign::Top => cell.0,
        };
        let origin = self.xf * Point::new(t.transform[4], t.transform[5]);
        let base = Affine::translate(origin.to_vec2()) * shape;
        let justify = match t.h_align {
            HAlign::Center => Justify::Center,
            HAlign::Right => Justify::Right,
            HAlign::Left => Justify::Left,
        };
        let point = |s: &str| {
            let mut text = TextObject::point(Point::ZERO, s, style.clone());
            text.para.justify = justify;
            text
        };
        let whole = point(&s);
        let opacity = f32::from(t.color[3]) / 255.0;
        let line = Line {
            base,
            drop,
            align: &t.h_align,
            decorated: t.font.underline || t.font.strike,
            shows: shows || bars,
            color: t.color,
            opacity,
            background,
            cell,
            point: &point,
        };
        // The backgrounds of every line and piece are added before the type, so that none of them
        // covers it.
        if dx.is_empty() {
            let out = self.text_without_advances(&line, &s, whole, shows, nuls.then_some(first.scaled(k)));
            return self.add_text(&chain, out);
        }
        // Text units grow by `k` along the baseline in the text object's own space.
        let dx: Vec<f64> = dx.iter().map(|d| d * k).collect();
        let reach: Vec<(f64, f64)> = reach.iter().map(|(lo, hi)| (lo * k, hi * k)).collect();
        let adv = Advances { dx: &dx, reach: &reach, lead: first.scaled(k) };
        let out = self.text_with_advances(&line, &s, &whole, adv);
        self.add_text(&chain, out);
    }

    /// The character cells, text, and bars for a record with explicit advances.
    fn text_with_advances(&mut self, line: &Line, s: &str, whole: &TextObject, adv: Advances) -> TextOut {
        let mut out = TextOut::default();
        let chars: Vec<char> = s.chars().collect();
        // Type on more than one line is placed a line at a time, each line aligned by its own
        // advances (layout leaves the tracking after a line's last character out of the width it
        // aligns, and each line ends with its own) and its underline carried on to its own end.
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), whole);
        if laid.lines.len() > 1 {
            let Advances { dx, reach, lead } = adv;
            // Where each character starts (bytes): the character a byte offset starts is found by
            // a search.
            let starts: Vec<usize> = s.char_indices().map(|(at, _)| at).collect();
            let count = |to: usize| starts.partition_point(|at| *at < to);
            let top = laid.lines.first().map_or(0.0, |l| l.baseline);
            for (n, l) in laid.lines.iter().enumerate() {
                let (from, to) = (count(l.start), count(l.end));
                let (Some(cs), Some(dx), Some(reach)) = (chars.get(from..to), dx.get(from..to), reach.get(from..to)) else { continue };
                // A leading NUL's advance comes before the first line only.
                let lead = if n == 0 { lead } else { Lead::default() };
                let down = l.baseline - top;
                self.line(line, cs, Advances { dx, reach, lead }, if down.is_finite() { down } else { 0.0 }, &mut out);
            }
        } else {
            self.line(line, &chars, adv, 0.0, &mut out);
        }
        out
    }

    /// The character cells, text, and bars for a record that uses the font's own advances.
    fn text_without_advances(&self, line: &Line, s: &str, mut text: TextObject, shows: bool, nuls: Option<Lead>) -> TextOut {
        let db = vectorcraft_text::FontDb::global();
        let (laid, ink) = if shows {
            vectorcraft_text::layout_and_ink(db, &text)
        } else {
            // The bars of an all-blank line use its left-aligned widths and are aligned as paths.
            if line.shows {
                text.para.justify = Justify::Left;
            }
            (vectorcraft_text::layout(db, &text), None)
        };
        text.xf = line.base * Affine::translate((0.0, line.drop));
        let mut out = TextOut::default();
        if line.background.is_some() {
            // How far one line's glyphs reach each way, and the sum of their advances, its
            // trailing blanks included.
            let along = laid.glyphs.iter().fold((f64::INFINITY, f64::NEG_INFINITY, 0.0), |(from, to, width), g| {
                let (a, b) = (g.origin.x, g.origin.x + g.advance);
                (from.min(a.min(b)), to.max(a.max(b)), width + g.advance)
            });
            let one = laid.lines.len() == 1 && along.0.is_finite() && along.1.is_finite() && along.2.is_finite();
            // The cells of one line run as far as its glyphs' advances reach, or for blanks
            // alone, which draw no type, where the alignment puts a line that long.
            // Those of more than one line run across each line's glyphs. NULs alone span
            // their advances, where the alignment puts them.
            let cells = if let Some(lead) = nuls {
                let start = aligned(lead.by, 0.0, line.align) - lead.by;
                cell_rect(start + lead.reach.0, start + lead.reach.1, 0.0, line.cell)
            } else if one {
                let (x0, x1) = if shows {
                    (along.0, along.1)
                } else {
                    let x0 = aligned(0.0, along.2, line.align);
                    (x0, x0 + along.2)
                };
                cell_rect(x0, x1, laid.glyphs.first().map_or(0.0, |g| g.origin.y), line.cell)
            } else {
                cells(&laid, s, line.cell, line.align, shows && line.decorated)
            };
            out.backs.extend(self.background(line, cells, text.xf));
        }
        if shows {
            text.cached_bounds = Some(laid.bounds);
            text.cached_ink = Some((laid.bounds, ink));
            let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
            n.opacity = line.opacity;
            out.texts.push(n);
        } else if line.shows {
            out.texts.extend(self.laid_blank_bars(line, &text, &laid, None, text.xf));
        }
        out
    }

    /// Adds a text record's backgrounds and then its type, leaving out backgrounds when there is
    /// no room for both.
    fn add_text(&mut self, chain: &[Arc<Clip>], out: TextOut) {
        let TextOut { mut backs, texts } = out;
        let keep = self.most_nodes.saturating_sub(self.out.len()).saturating_sub(texts.len());
        if backs.len() > keep {
            backs.truncate(keep);
            self.warn(TOO_MANY);
        }
        for n in backs.into_iter().chain(texts) {
            self.push(chain.to_vec(), n);
        }
    }

    /// Character cells `cells`, placed by `xf`, filled with the line's background when it has one.
    fn background(&self, line: &Line, mut cells: BezPath, xf: Affine) -> Option<Node> {
        let bg = line.background?;
        if cells.elements().is_empty() {
            return None;
        }
        cells.apply_affine(xf);
        self.path_node(cells, solid(bg), None, false)
    }

    /// One line of text with advances `adv` (points along the baseline) for its characters
    /// `chars`, `down` below the first line's baseline: in pieces, each a text object of its own,
    /// a new piece after each cluster that tracking can't space by its advance.
    fn line(&mut self, line: &Line, chars: &[char], adv: Advances, down: f64, out: &mut TextOut) {
        let Advances { dx, reach, lead } = adv;
        // The line's cells, one rectangle behind every piece, run as far each way as its
        // advances reach (an advance may be negative), from where the leading NULs' advances
        // start, which the alignment puts where it puts a line as long as its advances. A line
        // of leading NULs alone fills the cells across their advances.
        let start = aligned(lead.by, dx.iter().sum(), line.align);
        let xf = line.base * Affine::translate((0.0, line.drop + down));
        if line.background.is_some() {
            let (lo, hi) = passed(start, dx, reach);
            let (lo, hi) = (lo.min(start + lead.reach.0 - lead.by), hi.max(start + lead.reach.1 - lead.by));
            out.backs.extend(self.background(line, cell_rect(lo, hi, 0.0, line.cell), xf));
        }
        let blank = |cs: &[char]| cs.iter().all(|c| c.is_whitespace());
        if chars.is_empty() || !line.shows {
            return;
        }
        let s: String = chars.iter().collect();
        if blank(chars) {
            out.texts.extend(self.blank_bars(line, &s, passed(start, dx, reach), xf));
            return;
        }
        let db = vectorcraft_text::FontDb::global();
        let (pieces, text, laid) = pieces((line.point)(&s), db, dx);
        let split = pieces.len() > 1;
        let mut tracked = Some((text, laid));
        // Along the baseline (the text object's own space), where the next piece starts from the
        // reference point: the line as long as its advances (a leading NUL's included), where the
        // alignment puts it.
        let mut at = start;
        let last = pieces.len().saturating_sub(1);
        for (i, (from, to)) in pieces.into_iter().enumerate() {
            let cs = chars.get(from..to).unwrap_or_default();
            let piece: String = cs.iter().collect();
            let dx = dx.get(from..to).unwrap_or_default();
            if blank(cs) {
                let span = passed(at, dx, reach.get(from..to).unwrap_or_default());
                out.texts.extend(self.blank_bars(line, &piece, span, xf));
                at += dx.iter().sum::<f64>();
                continue;
            }
            // The line in one piece was already tracked to its advances.
            let (mut text, laid) = match tracked.take().filter(|_| !split) {
                Some(done) => done,
                None => {
                    let mut text = (line.point)(&piece);
                    let laid = advanced(&mut text, db, dx);
                    (text, laid)
                }
            };
            let x0 = laid.lines.first().map_or(0.0, |l| l.x0);
            let start = if (at - x0).is_finite() { at - x0 } else { 0.0 };
            let span: f64 = dx.iter().sum();
            at += span;
            text.xf = line.base * Affine::translate((start, line.drop + down));
            text.cached_bounds = Some(laid.bounds);
            text.cached_ink = Some((laid.bounds, vectorcraft_effects::preview::laid_out_ink(&laid, &text)));
            // An underline or strikethrough runs on across the space an advance leaves before
            // the next piece, or after the line's last character, as one bar per piece from where
            // its own bars end.
            let gap = if (split && i < last) || (i == last && line.decorated) { gaps(&laid, db, &text, x0 + span) } else { BezPath::new() };
            let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(text.clone())));
            n.opacity = line.opacity;
            out.texts.push(n);
            if !gap.elements().is_empty() {
                let mut gap = gap;
                gap.apply_affine(text.xf);
                if let Some(n) = self.path_node(gap, solid(line.color), None, false) {
                    out.texts.push(n);
                }
            }
        }
    }

    /// The underline and strikethrough of an all-blank piece with explicit advances.
    fn blank_bars(&self, line: &Line, s: &str, span: (f64, f64), xf: Affine) -> Option<Node> {
        if !line.decorated || !line.shows {
            return None;
        }
        let db = vectorcraft_text::FontDb::global();
        let mut text = (line.point)(s);
        text.para.justify = Justify::Left;
        let laid = vectorcraft_text::layout(db, &text);
        self.laid_blank_bars(line, &text, &laid, Some(span), xf)
    }

    /// The bars of left-aligned blanks, as one path placed by `xf`. Each bar covers `span`, or its
    /// own width where the line's alignment places it.
    fn laid_blank_bars(
        &self,
        line: &Line,
        text: &TextObject,
        laid: &vectorcraft_text::TextLayout,
        span: Option<(f64, f64)>,
        xf: Affine,
    ) -> Option<Node> {
        let db = vectorcraft_text::FontDb::global();
        let mut bp = BezPath::new();
        for (_, bar) in vectorcraft_text::decorations(laid, db, text) {
            let bar = bar.bounding_box();
            let (from, to) = span.unwrap_or_else(|| {
                let from = aligned(0.0, bar.width(), line.align);
                (from, from + bar.width())
            });
            let r = Rect::new(from, bar.y0, to, bar.y1).abs();
            if r.width() > 0.0 && r.is_finite() {
                bp.extend(shapes::rectangle(r).to_bezpath());
            }
        }
        bp.apply_affine(xf);
        self.path_node(bp, solid(line.color), None, false)
    }

    /// `out` with each clip in [`Mapper::wide`] cut to the box of the picture and everything it
    /// clips. One that then clips nothing is taken away. Art under one that covers none of that box
    /// shows nowhere and is left out.
    fn cut_wide(&mut self, out: Drawn) -> Drawn {
        if self.wide.is_empty() {
            return out;
        }
        let mut boxes: HashMap<u32, Rect> = HashMap::new();
        for (chain, node) in &out {
            if !chain.iter().any(|c| self.wide.contains(&c.id)) {
                continue;
            }
            // Type that runs past the picture gets room around it: a glyph can draw past its box.
            let b = node.visual_bounds().map_or(self.frame, |b| {
                let type_past = matches!(node.kind, NodeKind::Text(_)) && !self.frame.contains_rect(b);
                let room = if type_past { b.width().min(b.height()) } else { 0.0 };
                b.inflate(room, room).union(self.frame)
            });
            for c in chain.iter().filter(|c| self.wide.contains(&c.id)) {
                boxes.entry(c.id).and_modify(|all| *all = all.union(b)).or_insert(b);
            }
        }
        // The cut clips by id: None for one that clips nothing now.
        let mut cut: HashMap<u32, Option<Arc<Clip>>> = HashMap::new();
        // Whether a clip that reaches too far hides everything under it.
        let mut far = false;
        let mut kept = Drawn::with_capacity(out.len());
        for (mut chain, node) in out {
            let mut hidden = false;
            chain.retain_mut(|c| {
                let (Some(b), Some((path, rule))) = (boxes.get(&c.id), &c.region) else { return true };
                let made = cut.entry(c.id).or_insert_with(|| {
                    let made = cut_to(path, *rule, *b);
                    far |= made.as_ref().is_some_and(|p| p.elements().is_empty()) && !sane(path.bounding_box());
                    made.map(|path| Arc::new(Clip { id: c.id, region: Some((path, *rule)) }))
                });
                let Some(made) = made else { return false };
                hidden |= made.region.as_ref().is_some_and(|(path, _)| path.elements().is_empty());
                *c = made.clone();
                true
            });
            if !hidden {
                kept.push((chain, node));
            }
        }
        if far {
            self.warn(FAR_AWAY);
        }
        kept
    }

    /// Makes the objects of `items`, each with how it mixes with those below. It stops when the memory runs
    /// out, and fails when the work is canceled.
    fn items(&mut self, items: impl Iterator<Item = (Item, BlendMode)>) -> Result<(), SourceError> {
        for (i, (item, blend)) in items.enumerate() {
            if i.is_multiple_of(CANCEL_CHECK) {
                cancel::check()?;
            }
            if self.no_memory {
                break;
            }
            self.blended(item, blend);
        }
        Ok(cancel::check()?)
    }

    /// Whether the art has room to move into the document: past the objects of one chunk, there is free
    /// memory for a second copy of the objects' own parts.
    fn has_room_to_finish(&self) -> bool {
        let size = OBJECT_BYTES.saturating_mul(self.out.len());
        !self.no_memory && (self.out.len() <= self.chunk_nodes || need_memory(size as u64).is_ok())
    }

    /// The document: what was drawn on one layer, clipped art in clipping groups. An error when there is
    /// not enough memory for it.
    fn finish(mut self, kind: Kind, lost: Lost) -> Result<Imported, SourceError> {
        self.flush();
        if !self.has_room_to_finish() {
            return Err(SourceError::Memory);
        }
        let out = std::mem::take(&mut self.out);
        let out = self.cut_wide(out);
        self.warnings.extend(lost.warnings());
        let children = nest(&mut self.doc, out);
        let mut layer = Node::layer(self.doc.alloc_id(), "Layer 1", LayerColor::Preset(0));
        if let Some(c) = layer.children_mut() {
            *c = children;
        }
        self.doc.layers = vec![Arc::new(layer)];
        Ok(Imported { document: self.doc, kind, warnings: self.warnings })
    }
}

/// `bp` with every figure that has a segment and no close closed.
fn closed_figures(bp: &BezPath) -> BezPath {
    let mut out = BezPath::new();
    let mut open = false;
    for el in bp.elements() {
        match el {
            PathEl::MoveTo(_) => {
                if open {
                    out.close_path();
                }
                open = false;
            }
            PathEl::ClosePath => open = false,
            PathEl::LineTo(_) | PathEl::QuadTo(..) | PathEl::CurveTo(..) => open = true,
        }
        out.push(*el);
    }
    if open {
        out.close_path();
    }
    out
}

/// The text style and the character cell above and below the baseline in points.
fn text_style(t: &craft_metafile::Text, k: f64, explicit_advances: bool) -> (CharStyle, (f64, f64)) {
    let f = &t.font;
    let h = f64::from(f.height);
    let mut style = CharStyle { fill: color(t.color), stroke: Paint::None, ..CharStyle::default() };
    if !f.family.trim().is_empty() {
        style.font_family = f.family.trim().to_string();
    }
    style.font_style = match (f.weight >= 600, f.italic) {
        (true, true) => "Bold Italic",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (false, false) => "Regular",
    }
    .into();
    // The face the font maps to (the fallback face for a font that isn't installed). Characters
    // it has no glyph for are drawn from other faces at the same size and Horizontal Scale.
    let face = vectorcraft_text::FontDb::global().style_face(&style);
    // A negative height is the em. A positive height is the character cell, and the em is
    // the cell times unitsPerEm divided by the face's OS/2 usWinAscent plus usWinDescent at
    // its instance of a variable font (its own ascent plus descent when it has no OS/2 table).
    let cell_em = face.as_ref().and_then(|face| {
        let (a, d) = face.vertical_metrics();
        Some(face.units_per_em() / face.win_cell_height().unwrap_or(a + d)).filter(|r| r.is_finite() && *r > 0.0)
    });
    let em = if h < 0.0 { -h } else { h * cell_em.unwrap_or(0.85) };
    let sized = em > 0.0 && (em * k).is_finite();
    let size = if sized { (em * k).clamp(0.5, 5000.0) } else { 12.0 };
    style.size = size;
    // An average character width, negative or positive, becomes Horizontal Scale: the face's
    // own average width (OS/2 xAvgCharWidth) at the type size is stretched or narrowed to it,
    // also when the size was held to its range. A width is ignored when the height is 0.
    let width = f64::from(f.width).abs();
    if width > 0.0
        && sized
        && let Some(avg) = face.as_ref().and_then(|face| Some(face.average_char_width()? / face.units_per_em()))
    {
        let h_scale = width * k / (avg * size) * 100.0;
        if h_scale.is_finite() {
            style.h_scale = h_scale.clamp(1.0, 10000.0);
        }
    }
    style.underline = f.underline;
    style.strikethrough = f.strike;
    // Characters placed by their advances take no pair kerning: the advances place them.
    if explicit_advances {
        style.kerning = Some(0.0);
    }
    // The character cell above and below the baseline (points): the face's OS/2 usWinAscent
    // and usWinDescent at the type size (its own ascent and descent when it has no OS/2
    // table), as tall as a positive height asks.
    let cell = face
        .as_ref()
        .map(|face| {
            let (a, d) = face.win_ascent_descent().unwrap_or_else(|| face.vertical_metrics());
            (a / face.units_per_em() * size, d / face.units_per_em() * size)
        })
        .filter(|(a, d)| a.is_finite() && d.is_finite() && *a >= 0.0 && *d >= 0.0 && a + d > 0.0)
        .unwrap_or_else(|| {
            let c = if h > 0.0 { size / 0.85 } else { size };
            (0.8 * c, 0.2 * c)
        });
    (style, cell)
}

/// Where a line `lead + span` long (along the baseline) starts from the reference point, as
/// `align` puts it, and `lead` on from there: where its first character starts.
fn aligned(lead: f64, span: f64, align: &HAlign) -> f64 {
    let total = lead + span;
    lead + match align {
        HAlign::Left => 0.0,
        HAlign::Center => -total / 2.0,
        HAlign::Right => -total,
    }
}

/// What every piece of a text record's lines shares: the text space (`base`, with the baseline
/// `drop` below the reference point), the alignment, whether the type is underlined or struck
/// through, whether the type shows, its color and opacity, its background and the character cell
/// above and below the baseline (points), and a point type object of a string in its style.
struct Line<'a> {
    base: Affine,
    drop: f64,
    align: &'a HAlign,
    decorated: bool,
    shows: bool,
    color: [u8; 4],
    opacity: f32,
    background: Option<[u8; 4]>,
    cell: (f64, f64),
    point: &'a dyn Fn(&str) -> TextObject,
}

/// What a text record draws: the backgrounds behind its character cells, and its type (with the
/// bars that carry an underline or strikethrough on), added after them.
#[derive(Default)]
struct TextOut {
    backs: Vec<Node>,
    texts: Vec<Node>,
}

/// One line's advances (points along the baseline): each character's own, how far before and
/// after its start the advances from it to the next character reach, and the leading NULs'.
struct Advances<'a> {
    dx: &'a [f64],
    reach: &'a [(f64, f64)],
    lead: Lead,
}

/// The NULs that move a line's start: their advance, and how far before and after the line's
/// start they reach.
#[derive(Clone, Copy, Default)]
struct Lead {
    by: f64,
    reach: (f64, f64),
}

impl Lead {
    /// The same NULs with their advances grown by `k`.
    fn scaled(self, k: f64) -> Lead {
        Lead { by: self.by * k, reach: (self.reach.0 * k, self.reach.1 * k) }
    }
}

/// The leftmost and rightmost positions passed from `start` along the advances `dx`, each of which
/// reaches as far as its entry of `reach`: an advance may be negative.
fn passed(start: f64, dx: &[f64], reach: &[(f64, f64)]) -> (f64, f64) {
    let (mut lo, mut hi, mut pos) = (start, start, start);
    for (d, r) in dx.iter().zip(reach) {
        (lo, hi) = (lo.min(pos + r.0), hi.max(pos + r.1));
        pos += d;
    }
    (lo, hi)
}

/// The character cell from `x0` to `x1` along a baseline at `y`, `cell.0` above and `cell.1`
/// below it (points); empty when it has no area.
fn cell_rect(x0: f64, x1: f64, y: f64, cell: (f64, f64)) -> BezPath {
    let r = Rect::new(x0, y - cell.0, x1, y + cell.1).abs();
    if r.width() > 0.0 && r.height() > 0.0 && r.is_finite() { shapes::rectangle(r).to_bezpath() } else { BezPath::new() }
}

/// The character cells of `laid` (the type `s` laid out on more than one line), `cell.0` above
/// and `cell.1` below each baseline (points), as one rectangle a line: across the line as layout
/// places it and across its glyphs' advances, its trailing blanks included (layout leaves them
/// out of the width it aligns). A line of blanks alone runs across its glyphs' advances when
/// the type draws its underline or strikethrough (`decorated`), and otherwise as wide as their
/// advances, where `align` puts a line that long.
fn cells(laid: &vectorcraft_text::TextLayout, s: &str, cell: (f64, f64), align: &HAlign, decorated: bool) -> BezPath {
    // Each line's baseline, the sum of its glyphs' advances, how far before and after the
    // reference point they reach, and whether they are all blanks. Glyphs come line by line.
    type Row = (usize, f64, f64, (f64, f64), bool);
    let mut lines: Vec<Row> = Vec::new();
    for g in &laid.glyphs {
        let blank = s.get(g.byte..).and_then(|r| r.chars().next()).is_none_or(char::is_whitespace);
        let (from, to) = (g.origin.x.min(g.origin.x + g.advance), g.origin.x.max(g.origin.x + g.advance));
        match lines.last_mut() {
            Some((line, _, width, reach, all)) if *line == g.line => {
                *width += g.advance;
                *reach = (reach.0.min(from), reach.1.max(to));
                *all &= blank;
            }
            _ => lines.push((g.line, g.origin.y, g.advance, (from, to), blank)),
        }
    }
    let mut bp = BezPath::new();
    for (line, y, width, reach, blank) in lines {
        let (x0, x1) = match laid.lines.get(line) {
            Some(l) if !blank => (l.x0.min(reach.0), l.x1.max(reach.1)),
            _ if decorated => reach,
            _ => {
                let x0 = aligned(0.0, width, align);
                (x0, x0 + width)
            }
        };
        bp.extend(cell_rect(x0, x1, y, cell));
    }
    bp
}

/// The most times [`advanced`] lays the type out again to correct its tracking.
const ADVANCE_PASSES: usize = 3;

/// Sets `t`'s tracking so that each cluster (a ligature, a letter with its marks) advances by the
/// sum of its characters' entries of `dx` (points along the baseline), and gives its layout.
/// Tracking can change how the type is shaped (it drops standard ligatures past a limit), so the
/// tracking is measured against the type laid out with the last tracking and corrected, a few
/// times at most. A tracking that would pass the attribute's range is held at its end. When the
/// corrections still miss (a ligature that forms at one tracking and breaks at the next), standard
/// ligatures are turned off and the tracking is corrected again.
fn advanced(t: &mut TextObject, db: &vectorcraft_text::FontDb, dx: &[f64]) -> vectorcraft_text::TextLayout {
    let laid = tracked(t, db, dx);
    let (_, clusters) = clusters(t, &laid, dx);
    let settled = clusters.iter().all(|c| (c.want - c.has).abs() <= c.em * 1e-4 || !(TRACKING.0..=TRACKING.1).contains(&c.wanted()));
    if settled {
        return laid;
    }
    for r in &mut t.runs {
        if !r.style.features.iter().any(|f| f == "-liga") {
            r.style.features.push("-liga".to_string());
        }
    }
    tracked(t, db, dx)
}

/// `t` laid out with its tracking corrected towards `dx` at most [`ADVANCE_PASSES`] times.
fn tracked(t: &mut TextObject, db: &vectorcraft_text::FontDb, dx: &[f64]) -> vectorcraft_text::TextLayout {
    let mut laid = vectorcraft_text::layout(db, t);
    for _ in 0..ADVANCE_PASSES {
        match retracked(t, &laid, dx) {
            Some(runs) => t.runs = runs,
            None => break,
        }
        laid = vectorcraft_text::layout(db, t);
    }
    laid
}

/// The tracking range of a character (thousandths of an em), as the Character panel holds it.
const TRACKING: (f64, f64) = (-1000.0, 10000.0);

/// One cluster of characters (a ligature, a letter with its marks): the advance the file wants
/// for it and its advance laid out (points, tracking included), its em as its first character's
/// Horizontal Scale draws it (which tracking is measured in) and its tracking.
struct Cluster {
    want: f64,
    has: f64,
    em: f64,
    tracking: f64,
}

impl Cluster {
    /// The tracking that gives the cluster the advance the file wants, not held to the range.
    fn wanted(&self) -> f64 {
        self.tracking + (self.want - self.has) / self.em * 1000.0
    }
}

/// `t`'s clusters as `laid` sets them, with the sum of their characters' entries of `dx`, and the
/// cluster of each character.
fn clusters(t: &TextObject, laid: &vectorcraft_text::TextLayout, dx: &[f64]) -> (Vec<usize>, Vec<Cluster>) {
    // The advance of the cluster that starts at each byte offset.
    let mut own: HashMap<usize, f64> = HashMap::new();
    for g in &laid.glyphs {
        *own.entry(g.byte).or_insert(0.0) += g.advance;
    }
    let mut cluster = Vec::new();
    let mut clusters: Vec<Cluster> = Vec::new();
    let mut byte = 0;
    for r in &t.runs {
        let em = (r.style.size * vectorcraft_text::spacing_scale(&r.style, false)).max(1e-3);
        for c in r.text.chars() {
            let want = dx.get(cluster.len()).copied().unwrap_or(0.0);
            match (own.get(&byte), clusters.last_mut()) {
                (None, Some(last)) => last.want += want,
                (has, _) => clusters.push(Cluster { want, has: has.copied().unwrap_or(0.0), em, tracking: r.style.tracking }),
            }
            cluster.push(clusters.len().saturating_sub(1));
            byte += c.len_utf8();
        }
    }
    (cluster, clusters)
}

/// `t`'s characters in pieces (first and past the last character index) that tracking can space
/// by their advances `dx`: a piece ends after each cluster whose advance, once tracked, still
/// differs from the one the file gives (further than the tracking range reaches, or a tab, which
/// layout advances to its tab stop). The clusters are the ones the type has once tracked
/// towards its advances, so that a ligature the tracking breaks apart can split between its letters.
/// Type laid out right to left, or on more than one line, stays in one piece: pieces are placed
/// one after another left to right along a single line. Also gives `t` tracked to its advances and
/// its layout, for the type that stays in one piece.
fn pieces(mut t: TextObject, db: &vectorcraft_text::FontDb, dx: &[f64]) -> (Vec<(usize, usize)>, TextObject, vectorcraft_text::TextLayout) {
    let laid = advanced(&mut t, db, dx);
    let (cluster, clusters) = clusters(&t, &laid, dx);
    let mut out = vec![];
    let mut from = 0;
    if laid.lines.len() <= 1 && !laid.glyphs.iter().any(|g| g.rtl) {
        for (i, c) in cluster.iter().enumerate() {
            let ends = cluster.get(i + 1) != Some(c);
            if ends && clusters.get(*c).is_some_and(|c| (c.want - c.has).abs() > c.em * 1e-4) {
                out.push((from, i + 1));
                from = i + 1;
            }
        }
    }
    if from < cluster.len() || out.is_empty() {
        out.push((from, cluster.len()));
    }
    (out, t, laid)
}

/// The underline and strikethrough of `t` (laid out as `laid`) carried on to `end` along the
/// baseline, in text space: the runs of a piece each draw bars of their own, and only the bars
/// that end the piece (furthest along) are carried on.
fn gaps(laid: &vectorcraft_text::TextLayout, db: &vectorcraft_text::FontDb, t: &TextObject, end: f64) -> BezPath {
    let bars: Vec<Rect> = vectorcraft_text::decorations(laid, db, t).iter().map(|(_, bar)| bar.bounding_box()).collect();
    let far = bars.iter().map(|b| b.x1).fold(f64::NEG_INFINITY, f64::max);
    let mut bp = BezPath::new();
    for b in bars.into_iter().filter(|b| b.x1 >= far - 1e-6) {
        // A thousandth of a point is short of anything drawn.
        if end > b.x1 + 1e-3 && end.is_finite() {
            bp.extend(shapes::rectangle(Rect::new(b.x1, b.y0, end, b.y1)).to_bezpath());
        }
    }
    bp
}

/// `t`'s runs with each cluster's tracking corrected by how far its advance in `laid` is from the
/// sum of its characters' entries of `dx`; None when every cluster is already within a ten
/// thousandth of an em of it. Layout adds a cluster's tracking once, so every character of a
/// cluster takes the same value and a cluster stays in one run. Characters with the same tracking
/// share a run.
fn retracked(t: &TextObject, laid: &vectorcraft_text::TextLayout, dx: &[f64]) -> Option<Vec<TextRun>> {
    let (cluster, clusters) = clusters(t, laid, dx);
    if clusters.iter().all(|c| (c.want - c.has).abs() <= c.em * 1e-4) {
        return None;
    }
    let tracking: Vec<f64> = clusters
        .iter()
        .map(|c| {
            let v = c.wanted().clamp(TRACKING.0, TRACKING.1);
            // Hundredths of a thousandth of an em, so that characters spaced alike share a run.
            if v.is_finite() { (v * 100.0).round() / 100.0 } else { 0.0 }
        })
        .collect();
    let mut out: Vec<TextRun> = Vec::with_capacity(t.runs.len());
    let mut i = 0;
    for r in &t.runs {
        for c in r.text.chars() {
            let tracking = cluster.get(i).and_then(|k| tracking.get(*k)).copied().unwrap_or(0.0);
            i += 1;
            let style = CharStyle { tracking, ..r.style.clone() };
            match out.last_mut() {
                Some(last) if last.style == style && last.inline.is_none() && r.inline.is_none() => last.text.push(c),
                _ => out.push(TextRun { text: c.to_string(), style, inline: r.inline.clone() }),
            }
        }
    }
    Some(out)
}

/// Read an EMF or WMF file.
pub(crate) fn import(source: Source<'_>) -> Result<Imported, ReadError> {
    let mut file = crate::source::Metafile::new(source, chunks(source))?;
    let wire_kind = file.sniff().ok_or_else(|| "not an EMF or WMF file".to_string())?;
    let kind = match wire_kind {
        craft_metafile::Kind::Emf => Kind::Emf,
        craft_metafile::Kind::Wmf => Kind::Wmf,
    };
    let pic = file.parse()?.map_err(|e| match e {
        craft_metafile::Error::NotMetafile | craft_metafile::Error::NotPict => "not an EMF or WMF file".to_string(),
        craft_metafile::Error::BadHeader => format!("the {} header is damaged", kind.id().to_uppercase()),
        craft_metafile::Error::NoRecords => format!("the {} file holds no records", kind.id().to_uppercase()),
    })?;
    let k = unit(file.unit_facts()?);
    let mut m = Mapper::new(f64::from(pic.width), f64::from(pic.height), k).in_chunks(chunks(source));
    if file.ends_early(wire_kind)? {
        m.warn(ENDS_EARLY);
    }
    if pic.truncated {
        m.warn(AT_LIMIT);
    }
    let lost = Lost { skipped: pic.skipped_records, images: pic.dropped_images, clips: pic.ignored_clips, rops: pic.unplayed_raster_ops };
    m.items(pic.items.into_iter().map(|item| (item, BlendMode::Normal)))?;
    Ok(m.finish(kind, lost)?)
}

fn blend_mode(b: craft_metafile::Blend) -> BlendMode {
    use craft_metafile::Blend;
    match b {
        Blend::Darken => BlendMode::Darken,
        Blend::Lighten => BlendMode::Lighten,
        Blend::Multiply => BlendMode::Multiply,
        Blend::Screen => BlendMode::Screen,
        Blend::Difference => BlendMode::Difference,
        _ => BlendMode::Normal,
    }
}

/// Turn a metafile picture into a document. `blends` holds how each item mixes with those below
/// it; the items after its end draw over them. Each of the file's `chunks` gets the limits of an
/// import. An error when the memory runs out or the work is canceled.
pub(crate) fn convert(
    pic: craft_metafile::Picture,
    blends: Vec<Option<craft_metafile::Blend>>,
    chunks: Chunks,
) -> Result<crate::Picture, SourceError> {
    let mut m = Mapper::new(f64::from(pic.width), f64::from(pic.height), (1.0, 1.0)).in_chunks(chunks);
    if pic.truncated {
        m.warn(PICT_TRUNCATED);
    }
    let lost = Lost { skipped: pic.skipped_records, images: pic.dropped_images, clips: pic.ignored_clips, rops: pic.unplayed_raster_ops };
    let blends = blends.into_iter().chain(std::iter::repeat(None)).map(|blend| blend.map_or(BlendMode::Normal, blend_mode));
    m.items(pic.items.into_iter().zip(blends))?;
    let imported = m.finish(Kind::Wmf, lost)?;
    let mut p = crate::Picture { document: imported.document, warnings: imported.warnings };
    if p.document.layers.iter().all(|l| l.children().is_none_or(|c| c.is_empty())) {
        p.warnings.push("the picture draws nothing VectorCraft reads".to_string());
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::cancel::{CancelToken, scope};
    #[cfg(not(target_family = "wasm"))]
    use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

    #[cfg(not(target_family = "wasm"))]
    use super::super::CHUNK_BYTES;
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn tile(px: &[[u8; 4]], width: u32, origin: [f32; 2]) -> Arc<craft_metafile::Tile> {
        let height = px.len() as u32 / width;
        Arc::new(craft_metafile::Tile { width, height, rgba: px.concat(), cell: [0.5, 0.25], origin, sampled: false })
    }

    fn placed(m: &mut Mapper, tile: &Arc<craft_metafile::Tile>) -> (String, Affine) {
        let Some(Paint::Pattern { pattern, xf }) = m.tile_fill(tile).map(|f| f.paint) else { panic!("a pattern") };
        (pattern, xf)
    }

    /// A clip box of the whole height of the picture round art as large as the picture, as a region
    /// and as a clip path: one from inside the picture to far outside it clips the art and ends at
    /// the picture's edge, and the art of one that lies far away as a whole is left out.
    #[test]
    fn a_clip_that_reaches_far_outside_the_picture_is_kept_and_one_that_lies_there_is_not() {
        for (left, kept) in [(50.0, true), (1.0e8, false)] {
            let right = 1.0e9;
            let segs = vec![Seg::Move(left, 0.0), Seg::Line(right, 0.0), Seg::Line(right, 100.0), Seg::Line(left, 100.0), Seg::Close];
            let path = Arc::new(ClipPath { segs, even_odd: false });
            for (what, region, clips) in [("region", Some(vec![[left, 0.0, right, 100.0]]), vec![]), ("path", None, vec![path])] {
                let mut m = Mapper::new(100.0, 100.0, (1.0, 1.0));
                let chain = m.chain(region, &clips).unwrap();
                let art = m.path_node(shapes::rectangle(m.frame).to_bezpath(), solid(RED), None, false).unwrap();
                m.push(chain, art);
                // The clips are cut once all the art is known.
                let drawn = std::mem::take(&mut m.out);
                let boxes: Vec<Vec<Rect>> = m
                    .cut_wide(drawn)
                    .iter()
                    .map(|(chain, _)| chain.iter().filter_map(|c| c.region.as_ref()).map(|(area, _)| area.bounding_box()).collect())
                    .collect();
                let want = if kept { vec![vec![Rect::new(50.0, 0.0, 100.0, 100.0)]] } else { vec![] };
                assert_eq!(boxes, want, "{what} from {left}");
                assert_eq!(m.warnings.iter().any(|w| w == FAR_AWAY), !kept, "{what} from {left}: {:?}", m.warnings);
            }
        }
    }

    #[test]
    fn a_tile_is_placed_where_the_file_starts_it_and_shared_by_its_look() {
        // Two points a unit across, four down.
        let mut m = Mapper::new(100.0, 100.0, (2.0, 4.0));
        let (first, xf) = placed(&mut m, &tile(&[RED, BLUE], 2, [-3.0, 5.0]));
        assert_eq!(xf, Affine::translate((-6.0, 20.0)));
        assert_eq!(m.doc.pattern(&first).map(|p| p.tile), Some(Rect::new(0.0, 0.0, 2.0, 1.0)));
        // The same tile started elsewhere is the same pattern; another tile, or the same one at
        // another size, is not.
        let (again, xf) = placed(&mut m, &tile(&[RED, BLUE], 2, [0.0, 0.0]));
        assert_eq!((again, xf), (first.clone(), Affine::IDENTITY));
        assert_ne!(placed(&mut m, &tile(&[RED, BLUE], 1, [0.0, 0.0])).0, first);
        let mut large = tile(&[RED, BLUE], 2, [0.0, 0.0]);
        Arc::make_mut(&mut large).cell = [1.0, 1.0];
        assert_ne!(placed(&mut m, &large).0, first);
        assert_eq!(m.doc.patterns.len(), 3);
        assert_eq!(m.doc.images.len(), 2);
        assert!(m.warnings.is_empty(), "{:?}", m.warnings);
        // A clear tile paints nothing.
        assert!(m.tile_fill(&tile(&[[0; 4]; 4], 2, [0.0, 0.0])).is_none());
    }

    /// A pattern gives a fill no tiles past the positions it may have, so a shape that needs more
    /// is filled with the tile's average color. A smaller shape keeps the pattern.
    #[test]
    fn a_shape_that_needs_too_many_tiles_fills_with_their_average_color() {
        // Tiles of 0.96 points: 525,938 of them cover a page of 612 × 792 points.
        let mut small = tile(&[RED, BLUE, BLUE, RED], 2, [0.0, 0.0]);
        Arc::make_mut(&mut small).cell = [0.48, 0.48];
        for (w, h, kept) in [(612.0, 792.0, false), (306.0, 396.0, true)] {
            let mut m = Mapper::new(612.0, 792.0, (1.0, 1.0));
            let segs = vec![Seg::Move(0.0, 0.0), Seg::Line(w, 0.0), Seg::Line(w, h), Seg::Line(0.0, h), Seg::Close];
            m.item(Item::Pattern { segs, even_odd: false, tile: small.clone(), region: None, clips: vec![] });
            let [(_, n)] = &m.out[..] else { panic!("one shape: {}", m.out.len()) };
            let area = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
            match n.appearance.fill_paint() {
                Paint::Pattern { pattern, xf } => {
                    let tiles = m.doc.pattern(&pattern).unwrap().instances_in(xf, area).len();
                    assert!(kept && tiles > 0, "{w}: {tiles} tiles");
                }
                paint => assert!(!kept && paint.color().map(|c| c.to_rgba8(1.0)) == Some([128, 0, 128, 255]), "{w}: {paint:?}"),
            }
            assert_eq!(m.warnings.iter().any(|w| w == PATTERNS), !kept, "{w}: {:?}", m.warnings);
        }
    }

    #[test]
    fn tiles_of_many_colors_are_smoothed_as_images_are() {
        let shade = |n: u8| -> Vec<[u8; 4]> { (0..n).map(|i| [i, i, i, 255]).collect() };
        let mut m = Mapper::new(100.0, 100.0, (1.0, 1.0));
        for (colors, hard) in [(16, true), (17, false)] {
            let (name, _) = placed(&mut m, &tile(&shade(colors), u32::from(colors), [0.0, 0.0]));
            assert_eq!(m.doc.pattern(&name).map(|p| p.art[0].extras().pixelated), Some(hard), "{colors} colors");
        }
    }

    #[test]
    fn a_sampled_tile_of_few_colors_is_smoothed_and_not_shared_with_a_hatch() {
        let mut m = Mapper::new(100.0, 100.0, (1.0, 1.0));
        let hatch = tile(&[RED, BLUE], 2, [0.0, 0.0]);
        let mut shade = hatch.clone();
        Arc::make_mut(&mut shade).sampled = true;
        let names = [hatch, shade].map(|t| placed(&mut m, &t).0);
        assert_ne!(names[0], names[1]);
        assert_eq!(names.map(|name| m.doc.pattern(&name).map(|p| p.art[0].extras().pixelated)), [Some(true), Some(false)]);
    }

    #[test]
    fn tile_pixels_past_the_limit_fill_with_the_average_color() {
        let mut m = Mapper::new(100.0, 100.0, (1.0, 1.0));
        m.tile_pixels = 5;
        let four = tile(&[RED, BLUE, BLUE, RED], 2, [0.0, 0.0]);
        let (name, _) = placed(&mut m, &four);
        // Used again, a tile is not read again.
        assert_eq!(placed(&mut m, &four).0, name);
        assert_eq!((m.tile_pixels, m.warnings.len()), (1, 0));
        let fill = m.tile_fill(&tile(&[RED, RED, BLUE, BLUE], 2, [0.0, 0.0])).unwrap();
        assert_eq!(fill.paint.color().map(|c| c.to_rgba8(1.0)), Some([128, 0, 128, 255]));
        assert_eq!(m.warnings, [PATTERNS]);
        assert_eq!((m.tile_pixels, m.doc.patterns.len()), (1, 1));
    }

    /// The tiles of the first chunk need no look at the free memory, and those past them are an error without
    /// the memory for them.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn tiles_past_the_pixels_of_one_chunk_need_free_memory() {
        let four = tile(&[RED, BLUE, BLUE, RED], 2, [0.0, 0.0]);
        for (free, fits) in [(SPARE_MEMORY, false), (u64::MAX, true)] {
            let mut m = Mapper::new(100.0, 100.0, (1.0, 1.0)).in_chunks(Chunks::of(2 * CHUNK_BYTES, CHUNK_BYTES));
            m.tile_pixels = m.more_tile_pixels + 4;
            with_free(Some(free), None, || {
                placed(&mut m, &four);
                assert!(!m.no_memory);
                assert_eq!(m.pattern(&four).is_some(), fits);
            });
            let finished = m.finish(Kind::Emf, Lost { skipped: 0, images: 0, clips: 0, rops: 0 });
            assert_eq!(
                finished.map(|i| i.document.patterns.len()).map_err(|e| e.to_string()),
                if fits { Ok(1) } else { Err(SourceError::Memory.to_string()) }
            );
        }
    }

    /// A filled square of the picture.
    fn square() -> Item {
        let segs = vec![Seg::Move(0.0, 0.0), Seg::Line(9.0, 0.0), Seg::Line(9.0, 9.0), Seg::Line(0.0, 9.0), Seg::Close];
        Item::Path { segs, fill: Some(RED), stroke: None, line: LineStyle::default(), even_odd: false, region: None, clips: vec![] }
    }

    /// Each chunk of a file gets the objects of one, and the pixels of tiles.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn the_object_limit_holds_for_each_chunk_of_a_file() {
        // The objects of one chunk here: the limit of the app would take gigabytes.
        const NODES: usize = 1 << 14;
        // `free` while the objects are made, and `left` when they move into the document.
        let made = |chunks: u64, free: u64, left: u64| {
            let m = Mapper::new(100.0, 100.0, (1.0, 1.0));
            assert_eq!(m.chunk_nodes, MAX_NODES);
            let mut m = Mapper { chunk_nodes: NODES, ..m }.in_chunks(Chunks::of(chunks * CHUNK_BYTES, CHUNK_BYTES));
            assert_eq!(m.tile_pixels, chunks as usize * MAX_TILE_PIXELS);
            let squares = std::iter::repeat_with(|| (square(), BlendMode::Normal)).take(2 * NODES + 1);
            with_free(Some(free), None, || m.items(squares)).unwrap();
            let made = m.out.len();
            let lost = Lost { skipped: 0, images: 0, clips: 0, rops: 0 };
            let finished = with_free(Some(left), None, || m.finish(Kind::Emf, lost));
            finished.map(|i| (made, i.warnings)).map_err(|e| (made, e.to_string()))
        };
        let all = u64::MAX;
        let too_many = vec![TOO_MANY.to_string()];
        // The first chunk's objects need no look at the free memory.
        assert_eq!(made(1, 0, 0), Ok((NODES, too_many.clone())));
        assert_eq!(made(2, all, all), Ok((2 * NODES, too_many)));
        assert_eq!(made(3, all, all), Ok((2 * NODES + 1, vec![])));
        // Without the memory for more, the import stops after the first chunk's objects.
        let memory = SourceError::Memory.to_string();
        assert_eq!(made(3, 0, all), Err((NODES, memory.clone())));
        // Enough to make the objects, and not enough to move them into the document.
        assert_eq!(made(3, all, SPARE_MEMORY), Err((2 * NODES + 1, memory)));
    }

    #[test]
    fn a_canceled_import_stops_making_objects() {
        let token = CancelToken::new();
        let mut m = Mapper::new(100.0, 100.0, (1.0, 1.0));
        let squares = (0..3 * CANCEL_CHECK).map(|i| {
            if i == 1 {
                token.cancel();
            }
            (square(), BlendMode::Normal)
        });
        let read = scope(&token, None, || m.items(squares));
        assert!(matches!(read, Err(SourceError::Cancelled)), "{read:?}");
        assert_eq!(m.out.len(), CANCEL_CHECK);
        // Canceled among the last items, too.
        let read = scope(&token, None, || m.items(std::iter::empty()));
        assert!(matches!(read, Err(SourceError::Cancelled)), "{read:?}");
    }

    #[test]
    fn a_tile_no_pattern_can_have_fills_with_its_average_color() {
        for (cell, origin) in [([1.0e-6, 1.0], [0.0, 0.0]), ([1.0, 1.0], [1.0e9, 0.0]), ([f32::MAX, 1.0], [0.0, 0.0]), ([-1.0, 1.0], [0.0, 0.0])] {
            let mut m = Mapper::new(100.0, 100.0, (1.0, 1.0));
            let mut t = tile(&[RED, BLUE], 2, origin);
            Arc::make_mut(&mut t).cell = cell;
            let fill = m.tile_fill(&t).unwrap();
            assert!(fill.paint.color().is_some() && m.doc.patterns.is_empty(), "{cell:?} {origin:?}");
        }
    }
}
