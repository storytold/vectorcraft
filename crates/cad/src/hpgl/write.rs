//! HP-GL export: the visible art over a region as pen moves, for pen plotters and cutters.
//!
//! Every visible path is drawn once along its own line: its fills and strokes are not painted, so
//! a filled shape is its closed outline (what a cutter cuts) and a stroke is its center line. The
//! fills and strokes of a group or layer draw the outlines of its members once too. Each color is a
//! pen: by default pen 1 is the first color the plot draws in, pen 2 the next new one, and so on;
//! with a pen table each path takes the pen whose color is nearest its own. The plots of one export
//! ([`export_regions`]) share the numbering. A path's color is its topmost visible
//! stroke's, else its topmost visible fill's (one at 0% opacity does not count, nor does a gradient
//! whose every color is at 0% opacity, unless brush art draws along it); a gradient is the
//! average of its stops and a pattern its first visible solid fill (gray without one). An open path
//! that Document Setup leaves without its fill is a black line when that fill showed a color and no
//! stroke draws. Curves are
//! flattened to straight moves within a tolerance. Type is drawn as its glyph outlines, a gradient
//! mesh as its outline in the average of its shown points' colors, clipping masks cut what they clip,
//! and the art is cut at the region's edges. Hidden and non-printing layers, hidden objects,
//! objects at 0% opacity, template layers, guides and placed images are left out.
//!
//! Coordinates are plotter units (1016 to the inch, y up) from the region's bottom-left corner or
//! its center, rounded to whole units. Art past ±8,388,607 units (2²³ − 1, the smallest range
//! the HP-GL/2 reference asks a device to take for encoded polylines) from the origin is cut off.
//! An HP-GL plot with a coordinate outside −32,768 to 32,767 (16-bit numbers, the range older
//! devices read) gets a warning; HP-GL/2's encoded polylines take the wider range.
//! The pens are drawn in turn (pen 1's paths, then pen 2's), each in paint order or, with
//! `sort`, each next path the one that starts nearest where the pen stopped. With `inside_first`,
//! a pen draws a path only after every path of its own that lies inside it (a letter's counter
//! before the letter, a hole before the part).
//!
//! HP-GL writes `IN;`, then for each pen `PU;SP<n>;` and per path `PUx,y;PDx,y,…;`, then `PU;SP0;`.
//! The moves of a long path take several `PD` instructions of at most 255 bytes, with the pen down
//! throughout.
//! HP-GL/2 also writes the palette (`NP` and a `PC` color for each pen) and draws each pen's paths
//! as one encoded polyline (`PE`, base 64).

mod clip;
mod left_out;
mod nest;
mod own_rows;
mod placed_box;

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, Point, Rect};
use kurbo::{PathEl, Shape as _};
use vectorcraft_color::Paint;
use vectorcraft_doc::coverage::draws_color;
use vectorcraft_doc::inks::shown_rgb8;
use vectorcraft_doc::node::ClipPaint;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind, StrokeLayer, SymbolBoxes, TextObject};
use vectorcraft_effects::ArtAllowance;

use crate::MAX_NEST;
use clip::Region;
pub use left_out::LeftOut;
use placed_box::PlacedBoxes;

/// Plotter units per point.
const PLU_PER_PT: f64 = 1016.0 / 72.0;
/// The largest coordinate written, plotter units.
pub const MAX_COORD: i64 = (1 << 23) - 1;
/// The coordinates an HP-GL plot keeps to without a warning: 16-bit numbers, plotter units.
const CLASSIC_RANGE: std::ops::RangeInclusive<i64> = -32_768..=32_767;
/// The curve tolerance a path is flattened to by default, points.
pub const DEFAULT_TOLERANCE: f64 = 0.1;
/// The smallest and largest curve tolerance, points.
pub const TOLERANCE_RANGE: std::ops::RangeInclusive<f64> = 0.01..=10.0;
/// The most pens: a pen table's length, and the colors that get a pen of their own.
pub const MAX_PENS: usize = 255;
/// The most points the plots of one export hold.
const MAX_POINTS: usize = if cfg!(test) { 100_000 } else { 10_000_000 };
/// The most work sorting paths and finding which lie inside others may take, over the whole plot:
/// one for each point or box compared.
const MAX_SORT_WORK: u64 = if cfg!(test) { 100_000 } else { 500_000_000 };
/// The budget for board comparisons and outline points when finding art off every artboard.
const MAX_BOARD_POINTS: usize = 1_000_000;
/// The most edge tests clipping masks may take, over the whole plot.
const MAX_CLIP_TESTS: u64 = if cfg!(test) { 1_000_000 } else { 200_000_000 };
/// The most points the clipping masks around an object may hold, together.
const MAX_MASK_POINTS: usize = if cfg!(test) { 10_000 } else { 10_000_000 };
/// The most objects live art (blends, envelopes, repeats) may make for a plot, together, as one
/// evaluation of live art may make ([`vectorcraft_doc::live::MAX_GENERATED`]).
const MAX_GENERATED: u64 = if cfg!(test) { 1_000 } else { vectorcraft_doc::live::MAX_GENERATED as u64 };

/// [`MAX_GENERATED`], or less when a test runs with a lower limit on one evaluation
/// ([`vectorcraft_doc::live::max_generated`]).
fn max_generated() -> u64 {
    MAX_GENERATED.min(vectorcraft_doc::live::max_generated() as u64)
}

/// What the effects in the art of all the symbol instances and placed files of a plot may make:
/// [`max_generated`] objects, and as many of distorted Repeaters.
fn symbol_effects_allowance() -> ArtAllowance {
    let most = usize::try_from(max_generated()).unwrap_or(usize::MAX);
    ArtAllowance::new(most).with_added_objects(most)
}

/// How many steps [`Walk::inner_effects_reach`] takes to double the size of the art it measures.
const SIZE_STEPS: f64 = 4.0;
/// The most steps it takes up or down from the art's own size: a million times larger or smaller.
const MAX_SIZE_STEPS: i32 = 80;

const TEXT_OUTLINES: &str = "type is plotted as its glyph outlines";
const INLINE_GRAPHICS: &str = "inline graphics in type are left out";
const IMAGES: &str = "placed images are left out: a pen draws only lines";
const MASKS: &str = "opacity masks are left out";
const RASTER_FX: &str = "raster effects (shadows, glows, blurs, feathering) are left out";
const STROKE_LOOK: &str = "stroke widths, dashes, brushes and arrowheads are left out: each path is drawn once along its own line";
const TOO_MANY_POINTS: &str = "the export is too large: the art past its first 10 million points was left out";
const CLIP_WORK: &str = "clipping masks are too complex to apply in full: the art past that point is drawn whole";
const OUTLINE_WORK: &str = "a group or layer has too many fills and strokes with different outlines to compare: some outlines may be drawn twice";
const MASK_POINTS: &str = "clipping masks past 10 million points together are left out: the art they clip is drawn unclipped by them";
const OUT_OF_RANGE: &str = "art past 8,388,607 plotter units (about 210 m) from the origin is cut off";
const PAST_CLASSIC_RANGE: &str = "the plot has coordinates past 32,767 plotter units (about 82 cm) from the origin, which older HP-GL devices may not read: HP-GL/2 takes a wider range";
/// The warning on art with more colors than [`MAX_PENS`].
pub const MANY_COLORS: &str = "the art has more than 255 colors: the colors past those draw with the pen of the nearest color";
const UNSORTED: &str = "the plot has too many paths to sort in full: the rest are drawn in paint order";
const UNSORTED_INSIDE: &str = "the plot has too many paths to sort in full: the rest are drawn in paint order, each after the paths inside it";
const UNNESTED: &str = "the plot has too many paths to find in full which lie inside others: from the pen where that stopped, a path may be drawn before the paths inside it";
const TOO_DEEP: &str = "symbols, blends, envelopes and repeats nested more than 8 deep were left out";
const LIVE_LEFT_OUT: &str = "blends, envelopes and repeats make too many objects: the art past 4 million objects was left out";
const FILES_LEFT_OUT: &str = "linked files with more than 4 million objects are not plotted";
const SYMBOLS_LEFT_OUT: &str = "symbols placed inside symbols hold too many objects: the instances past that were left out";

/// The language written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Version {
    /// `IN`, `SP`, `PU` and `PD` only.
    #[default]
    Hpgl,
    /// HP-GL/2: pen colors (`NP`, `PC`) and encoded polylines (`PE`).
    Hpgl2,
}

impl Version {
    pub const ALL: [Self; 2] = [Self::Hpgl, Self::Hpgl2];

    /// The `hpglVersion` param value.
    pub fn id(self) -> &'static str {
        match self {
            Self::Hpgl => "hpgl",
            Self::Hpgl2 => "hpgl2",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hpgl => "HP-GL",
            Self::Hpgl2 => "HP-GL/2",
        }
    }

    /// A version by id (`hpgl`, `hpgl2`; `hp-gl` and `hp-gl/2` also read), any case.
    pub fn from_id(s: &str) -> Option<Self> {
        let s = s.trim();
        Self::ALL.into_iter().find(|v| s.eq_ignore_ascii_case(v.id()) || s.eq_ignore_ascii_case(v.label()))
    }
}

/// Where the plot's origin (0, 0) lies on the region.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    #[default]
    BottomLeft,
    Center,
}

impl Origin {
    pub const ALL: [Self; 2] = [Self::BottomLeft, Self::Center];

    /// The `origin` param value.
    pub fn id(self) -> &'static str {
        match self {
            Self::BottomLeft => "bottomLeft",
            Self::Center => "center",
        }
    }

    /// An origin by id, any case.
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| s.trim().eq_ignore_ascii_case(o.id()))
    }
}

/// The HP-GL export settings.
#[derive(Clone, Debug)]
pub struct HpglOptions {
    pub version: Version,
    /// How far a flattened curve may lie from the curve, points ([`TOLERANCE_RANGE`]; a value
    /// outside it is an error).
    pub tolerance: f64,
    /// The pen table: pen 1's color first, up to [`MAX_PENS`] (more is an error). Empty: a pen for
    /// each color the art draws in.
    pub pens: Vec<[u8; 3]>,
    pub origin: Origin,
    /// Draw each pen's paths nearest first, instead of in paint order.
    pub sort: bool,
    /// Draw a path only after the pen's paths that lie inside it.
    pub inside_first: bool,
    /// The area plotted (document space): its bottom-left corner or center is the origin, and the
    /// art is cut at its edges.
    pub region: Rect,
}

impl Default for HpglOptions {
    fn default() -> Self {
        Self {
            version: Version::default(),
            tolerance: DEFAULT_TOLERANCE,
            pens: vec![],
            origin: Origin::default(),
            sort: false,
            inside_first: false,
            region: Rect::ZERO,
        }
    }
}

/// A written plot.
#[derive(Clone, Debug, Default)]
pub struct HpglOutput {
    pub bytes: Vec<u8>,
    /// The pens' colors, pen 1's first.
    pub pens: Vec<[u8; 3]>,
    /// What was approximated or left out.
    pub warnings: Vec<String>,
    /// Notes on the options: sorting the paths or drawing the inner paths first was applied only
    /// in part.
    pub setting_notes: Vec<String>,
    /// The plot draws no lines.
    pub empty: bool,
    /// Why art of the document is not in the plot.
    pub left_out: LeftOut,
}

/// Write the visible art of `doc` over `opts.region` as an HP-GL plot. Live geometry effects are
/// applied first.
pub fn export(doc: &Document, opts: &HpglOptions) -> Result<HpglOutput, String> {
    Ok(export_regions(doc, opts, &[opts.region])?.pop().unwrap_or_default())
}

/// An error unless a plot can cover `region`: its corners are finite and it has a width and a
/// height (either corner may come first).
pub fn check_region(region: Rect) -> Result<(), String> {
    let r = region.abs();
    if ![r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()) || r.width() <= 0.0 || r.height() <= 0.0 {
        return Err("the export region is empty".into());
    }
    Ok(())
}

/// Write the visible art of `doc` over each of `regions` as an HP-GL plot, one per region, as
/// [`export`] does with `opts.region`. The plots share one pen numbering, so a color is the same
/// pen in each, and one point budget.
pub fn export_regions(doc: &Document, opts: &HpglOptions, regions: &[Rect]) -> Result<Vec<HpglOutput>, String> {
    for r in regions {
        check_region(*r)?;
    }
    let regions: Vec<Rect> = regions.iter().map(|r| r.abs()).collect();
    if !TOLERANCE_RANGE.contains(&opts.tolerance) {
        return Err("the curve tolerance must be from 0.01 to 10 points".into());
    }
    if opts.pens.len() > MAX_PENS {
        return Err("the pen table holds more than 255 pens".into());
    }
    let tolerance = opts.tolerance;
    // The pen draws along each path once, for its fill and its stroke together.
    let _shapes = vectorcraft_effects::TypeOnOnePath::enter();
    let _rows = vectorcraft_effects::PaintRows::mark();
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let mut left_out = LeftOut::in_layers(doc);
    let mut boards: Vec<Rect> = doc.artboards.iter().map(|a| a.rect.abs()).chain(regions.iter().copied()).collect();
    // Layers the plot leaves out go first: baking can wrap one in art that would be drawn (its
    // crop marks).
    let shown = plotted(&doc.layers, false).map(|layers| {
        let mut d = doc.clone();
        d.layers = layers;
        d
    });
    let doc = shown.as_ref().unwrap_or(doc);
    let along_lines = left_out::document_with_center_lines(doc);
    let doc = along_lines.as_ref().unwrap_or(doc);
    // The strokes in placed files find their brushes in those files, as a brush with art of its own
    // draws under a clear gradient ([`top_stroke`]). A plot draws no brush art, so the files placed in
    // that art are not read.
    let scoped = doc.has_placed().then(|| {
        let mut d = doc.clone();
        d.scope_placed_brushes(|_, _| vec![]);
        d
    });
    let doc = scoped.as_ref().unwrap_or(doc);
    let outlined = with_outlines(doc, &Default::default(), &doc.layers).map(|layers| {
        let mut d = doc.clone();
        d.layers = layers;
        d
    });
    let doc = outlined.as_ref().unwrap_or(doc);
    let unmasked = left_out::document_without_made_masks(doc);
    let doc = unmasked.as_ref().unwrap_or(doc);
    let effects_kept = vectorcraft_effects::group_effects_kept();
    let baked = vectorcraft_effects::bake_document_without_masks(doc);
    // A plot draws the objects that keep their effects without them, with a warning ([`keeps_effects`]).
    let effects_kept = vectorcraft_effects::group_effects_kept() != effects_kept;
    let doc = baked.as_ref().unwrap_or(doc);
    // An effect that moves art could have put it in a region that shows none of the object without it.
    let moved = effects_kept && holds_moving_effect(&doc.layers, false);
    // Baking adds the symbols of placed files.
    let along_lines = left_out::document_with_center_lines(doc);
    let doc = along_lines.as_ref().unwrap_or(doc);
    let placed = Rc::new(PlacedBoxes::new(doc));
    // Each plot's lines in plotter units, with the points a move doesn't change dropped, its warnings,
    // and whether art lies off its region.
    let mut plots: Vec<(Lines, Vec<String>, bool)> = Vec::with_capacity(regions.len());
    let mut points = 0;
    for r in regions {
        // Document space to plotter units, y up.
        let o = match opts.origin {
            Origin::BottomLeft => Point::new(r.x0, r.y1),
            Origin::Center => r.center(),
        };
        let span = MAX_COORD as f64 / PLU_PER_PT;
        let range = Rect::new(o.x - span, o.y - span, o.x + span, o.y + span);
        let mut walk = Walk::sharing(doc, r.intersect(range), tolerance, Rc::clone(&placed));
        walk.points = points;
        walk.origin = Some(o);
        walk.page = r;
        walk.effects_kept = effects_kept;
        // One walk passes all art off its page, so the first looks for the art off every artboard.
        walk.boards = std::mem::take(&mut boards);
        // Only a region past the range can have art the range cuts off.
        if r.intersect(range) != r {
            walk.range = Some((range, r));
            walk.asked = Region::new(vec![corners(r)], FillRule::NonZero);
        }
        for l in &doc.layers {
            walk.node(l, false);
        }
        points = walk.points;
        let Walk { runs, warnings, off_page, off_boards, .. } = walk;
        left_out.off |= off_boards;
        let lines = runs
            .into_iter()
            .filter_map(|run| {
                let mut pts: Vec<(i64, i64)> = Vec::with_capacity(run.points.len());
                for p in run.points {
                    let q = to_plu(p, o);
                    if pts.last() != Some(&q) {
                        pts.push(q);
                    }
                }
                // A line shorter than a plotter unit draws nothing and takes no pen.
                (pts.len() >= 2).then_some((run.rgb, pts))
            })
            .collect();
        plots.push((lines, warnings, off_page));
    }
    // A file with too many objects is not measured, so its art may lie on any plot.
    if placed.shows_oversized(&doc.symbol_boxes().quick()) {
        for (_, warnings, _) in &mut plots {
            warn(warnings, FILES_LEFT_OUT);
        }
    }
    let mut pen_warnings = vec![];
    let colors: Vec<[u8; 3]> = plots.iter().flat_map(|(lines, ..)| lines.iter().map(|(c, _)| *c)).collect();
    let (pens, of_line) = assign_pens(&colors, &opts.pens, &mut pen_warnings);
    let mut of_line = of_line.into_iter();
    let mut out = Vec::with_capacity(plots.len());
    for (lines, mut warnings, off_page) in plots {
        let empty = lines.is_empty();
        if moved && !empty {
            warn(&mut warnings, vectorcraft_effects::GROUP_EFFECTS_LEFT_OUT);
        }
        let left_out = LeftOut { off: if empty { off_page } else { left_out.off }, ..left_out };
        let mut by_pen: Vec<Vec<Vec<(i64, i64)>>> = vec![vec![]; pens.len()];
        for ((_, pts), pen) in lines.into_iter().zip(of_line.by_ref()) {
            if let Some(paths) = by_pen.get_mut(pen) {
                paths.push(pts);
            }
        }
        if !by_pen.iter().all(Vec::is_empty) {
            pen_warnings.iter().for_each(|w| warn(&mut warnings, w));
        }
        let mut setting_notes = vec![];
        if opts.sort || opts.inside_first {
            let (mut at, mut work) = ((0, 0), MAX_SORT_WORK);
            for paths in &mut by_pen {
                at = reorder(paths, at, &mut work, opts.sort, opts.inside_first, &mut setting_notes);
            }
        }
        if opts.version == Version::Hpgl && by_pen.iter().flatten().flatten().any(|(x, y)| !CLASSIC_RANGE.contains(x) || !CLASSIC_RANGE.contains(y)) {
            warn(&mut warnings, PAST_CLASSIC_RANGE);
        }
        let bytes = match opts.version {
            Version::Hpgl => craft_plotter::hpgl::write::write_hpgl(&by_pen),
            Version::Hpgl2 => encoded(&by_pen, &pens),
        };
        out.push(HpglOutput { bytes, pens: pens.clone(), warnings, setting_notes, empty, left_out });
    }
    Ok(out)
}

/// A plot's lines in plotter units, each with its color.
type Lines = Vec<([u8; 3], Vec<(i64, i64)>)>;

fn warn(warnings: &mut Vec<String>, w: &str) {
    if !warnings.iter().any(|x| x == w) {
        warnings.push(w.to_string());
    }
}

/// `p` in plotter units from the origin `o`, y up.
fn to_plu(p: Point, o: Point) -> (i64, i64) {
    let unit = |v: f64| (v * PLU_PER_PT).round().clamp(-(MAX_COORD as f64), MAX_COORD as f64) as i64;
    (unit(p.x - o.x), unit(o.y - p.y))
}

/// The corners of `r`, as a clipping ring.
fn corners(r: Rect) -> Vec<Point> {
    vec![Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]
}

/// Does `r` hold `p`, its edges included?
fn holds(r: Rect, p: Point) -> bool {
    p.x >= r.x0 && p.x <= r.x1 && p.y >= r.y0 && p.y <= r.y1
}

/// The pens and each line's pen (0-based), from the lines' `colors`: with a table, the table and
/// the nearest of its colors; else each new color a pen of its own, up to [`MAX_PENS`], and the
/// nearest after that.
fn assign_pens(colors: &[[u8; 3]], table: &[[u8; 3]], warnings: &mut Vec<String>) -> (Vec<[u8; 3]>, Vec<usize>) {
    let mut pens: Vec<[u8; 3]> = table.iter().take(MAX_PENS).copied().collect();
    let fixed = !pens.is_empty();
    let mut of_line = Vec::with_capacity(colors.len());
    for &rgb in colors {
        let pen = match pens.iter().position(|c| *c == rgb) {
            Some(i) => i,
            None if !fixed && pens.len() < MAX_PENS => {
                pens.push(rgb);
                pens.len() - 1
            }
            None => {
                if !fixed {
                    warn(warnings, MANY_COLORS);
                }
                nearest(&pens, rgb)
            }
        };
        of_line.push(pen);
    }
    (pens, of_line)
}

/// The index of the color in `pens` nearest `c` (the first of equally near ones).
fn nearest(pens: &[[u8; 3]], c: [u8; 3]) -> usize {
    let d = |p: &[u8; 3]| (0..3).map(|i| (i32::from(p[i]) - i32::from(c[i])).pow(2)).sum::<i32>();
    pens.iter().enumerate().min_by_key(|(_, p)| d(p)).map_or(0, |(i, _)| i)
}

fn dist2(a: (i64, i64), b: (i64, i64)) -> i128 {
    let (dx, dy) = (i128::from(a.0) - i128::from(b.0), i128::from(a.1) - i128::from(b.1));
    dx * dx + dy * dy
}

/// The squared distance from `p` to box `b` (`[x0, y0, x1, y1]`), 0 inside it.
fn box_dist2(p: (i64, i64), b: [i64; 4]) -> i128 {
    let d = |v: i64, lo: i64, hi: i64| i128::from(lo.saturating_sub(v).max(v.saturating_sub(hi)).max(0));
    let (dx, dy) = (d(p.0, b[0], b[2]), d(p.1, b[1], b[3]));
    dx * dx + dy * dy
}

/// `paths` (one pen's) reordered from `at`. With `nearest`, each next path is the one nearest
/// where the pen stopped, by its start or, for an open path (then drawn backwards), its end, or
/// for a closed path any of its points (where it then starts); without, the first in paint order.
/// With `inside_first`, a path is drawn only once every path lying inside it ([`nest::outer`]) is.
/// Once `work` is spent, the paths left keep paint order, each after the paths inside it with
/// `inside_first`, with a note in `notes`. Returns where the pen stops.
fn reorder(
    paths: &mut Vec<Vec<(i64, i64)>>,
    mut at: (i64, i64),
    work: &mut u64,
    nearest: bool,
    inside_first: bool,
    notes: &mut Vec<String>,
) -> (i64, i64) {
    let boxes: Vec<[i64; 4]> = paths.iter().map(|p| nest::bounds(p)).collect();
    // The paths each path lies inside, and how many paths inside each are still to draw.
    let outer = inside_first.then(|| nest::outer(paths, &boxes, work)).flatten();
    if inside_first && outer.is_none() {
        warn(notes, UNNESTED);
    }
    let mut waiting = vec![0usize; paths.len()];
    for o in outer.iter().flatten().flatten() {
        if let Some(w) = waiting.get_mut(*o) {
            *w += 1;
        }
    }
    if !nearest {
        if let Some(outer) = &outer {
            let all = std::mem::take(paths).into_iter().enumerate().collect();
            inner_first(all, outer, &mut waiting, paths);
        }
        return at;
    }
    // Each path with its index and box.
    let mut left: Vec<_> = std::mem::take(paths).into_iter().zip(boxes).enumerate().map(|(i, (p, b))| (i, p, b)).collect();
    while !left.is_empty() {
        // (index, reversed, the closed path's point to start at, distance)
        let mut best: (usize, bool, Option<usize>, i128) = (usize::MAX, false, None, i128::MAX);
        for (i, (j, p, b)) in left.iter().enumerate() {
            let (Some(&s), Some(&e)) = (p.first(), p.last()) else { continue };
            *work = work.saturating_sub(1);
            if waiting.get(*j).is_some_and(|w| *w > 0) {
                continue;
            }
            if s == e && p.len() > 2 {
                if box_dist2(at, *b) >= best.3 {
                    continue;
                }
                *work = work.saturating_sub(p.len() as u64);
                if let Some((k, d)) = p.iter().enumerate().map(|(k, q)| (k, dist2(at, *q))).min_by_key(|(_, d)| *d)
                    && d < best.3
                {
                    best = (i, false, Some(k), d);
                }
                continue;
            }
            let (ds, de) = (dist2(at, s), dist2(at, e));
            if ds < best.3 {
                best = (i, false, None, ds);
            }
            if de < best.3 {
                best = (i, true, None, de);
            }
        }
        // Spent, or no path free to draw (which only a fault could cause): the rest in paint
        // order, each after the paths inside it.
        if *work == 0 || best.0 >= left.len() {
            match &outer {
                Some(outer) => {
                    warn(notes, UNSORTED_INSIDE);
                    inner_first(left.into_iter().map(|(j, p, _)| (j, p)).collect(), outer, &mut waiting, paths);
                }
                None => {
                    warn(notes, UNSORTED);
                    paths.extend(left.into_iter().map(|(_, p, _)| p));
                }
            }
            return at;
        }
        let (j, mut p, _) = left.remove(best.0);
        for o in outer.as_ref().and_then(|outer| outer.get(j)).into_iter().flatten() {
            if let Some(w) = waiting.get_mut(*o) {
                *w = w.saturating_sub(1);
            }
        }
        if best.1 {
            p.reverse();
        } else if let Some(k) = best.2 {
            // A closed path starts at its point nearest the pen.
            p.pop();
            let k = k.min(p.len().saturating_sub(1));
            p.rotate_left(k);
            if let Some(&s) = p.first() {
                p.push(s);
            }
        }
        if let Some(&e) = p.last() {
            at = e;
        }
        paths.push(p);
    }
    at
}

/// Appends `left` (each path with its index among the pen's paths) to `paths` in paint order,
/// each after the paths lying inside it: `outer` lists the paths each lies inside, and `waiting`
/// counts, for each, the paths inside it still to draw. [`nest::outer`] puts a path only inside
/// larger ones, so every path comes free; a path left waiting by a fault is drawn last.
fn inner_first(left: Vec<(usize, Vec<(i64, i64)>)>, outer: &[Vec<usize>], waiting: &mut [usize], paths: &mut Vec<Vec<(i64, i64)>>) {
    let mut held: Vec<Option<Vec<(i64, i64)>>> = (0..outer.len()).map(|_| None).collect();
    let mut free = BinaryHeap::new();
    for (j, p) in left {
        if let Some(h) = held.get_mut(j) {
            if waiting.get(j).is_none_or(|w| *w == 0) {
                free.push(Reverse(j));
            }
            *h = Some(p);
        } else {
            paths.push(p);
        }
    }
    while let Some(Reverse(j)) = free.pop() {
        let Some(p) = held.get_mut(j).and_then(Option::take) else { continue };
        paths.push(p);
        for &o in outer.get(j).into_iter().flatten() {
            if let Some(w) = waiting.get_mut(o) {
                *w = w.saturating_sub(1);
                if *w == 0 {
                    free.push(Reverse(o));
                }
            }
        }
    }
    paths.extend(held.into_iter().flatten());
}

/// HP-GL/2: `IN;`, the palette, each pen's paths as one `PE`, `PU;SP0;`.
fn encoded(by_pen: &[Vec<Vec<(i64, i64)>>], pens: &[[u8; 3]]) -> Vec<u8> {
    let pens: Vec<_> = pens.iter().enumerate().map(|(index, &rgb)| craft_plotter::hpgl::write::Pen { number: index + 1, rgb }).collect();
    craft_plotter::hpgl::write::write_hpgl2(&pens, by_pen)
}

/// `v` as a base-64 PE number: the sign in the low bit, the low digits from 63 up and the last
/// digit from 191 up.
#[cfg(test)]
fn pe_number(out: &mut Vec<u8>, v: i64) {
    let mut n = (v.unsigned_abs() << 1) | u64::from(v < 0);
    while n >= 64 {
        out.push(63 + (n % 64) as u8);
        n /= 64;
    }
    out.push(191 + n as u8);
}

/// One line the pen draws, in document space, and its color.
struct Run {
    rgb: [u8; 3],
    points: Vec<Point>,
}

/// The document walk: each visible path becomes runs, clipped, in paint order.
struct Walk<'a> {
    doc: &'a Document,
    symbols: SymbolBoxes<'a>,
    brushes: vectorcraft_brush::BrushLookup,
    /// The region the art is cut at.
    region: Rect,
    edge: Option<Region>,
    /// The plotter's range and the region asked for, when that reaches past the range.
    range: Option<(Rect, Rect)>,
    /// The region asked for, to cut a line at before testing it against the range.
    asked: Option<Region>,
    /// The region asked for, also past the plotter's range.
    page: Rect,
    /// Baking left objects with effects that the plot draws them without
    /// ([`vectorcraft_effects::group_effects_kept`]). Those with lines in the plot give a warning.
    effects_kept: bool,
    /// The document's artboards and the regions of all plots of the export, in the walk that looks for
    /// art off all of them. Empty in the others.
    boards: Vec<Rect>,
    /// Art that would plot lies off `page`.
    off_page: bool,
    /// Art that would plot lies off all of `boards`.
    off_boards: bool,
    /// Where the art lies that a symbol instance or live object without a measured box makes, while
    /// that art is drawn ([`Walk::noted_art`]).
    made: Option<Made>,
    /// Work spent comparing boxes and converting, flattening and testing outlines against `boards`.
    board_points: usize,
    /// The symbol art looked at, and what can still be copied, to see whether art that is left out would
    /// plot ([`left_out::draws`]).
    seen_symbols: left_out::SeenSymbols,
    /// While the outlines of type are drawn.
    in_type: bool,
    /// The point plotter units count from, to leave out lines shorter than one.
    origin: Option<Point>,
    tolerance: f64,
    /// The clipping masks around the current object, outermost first.
    clips: Vec<Region>,
    /// The points those masks hold ([`MAX_MASK_POINTS`]).
    mask_points: usize,
    /// Set while the stroke pieces of a clipping path whose fill paints are drawn: they close, as
    /// its fill closes its outline.
    closing: bool,
    runs: Vec<Run>,
    points: usize,
    clip_tests: u64,
    /// The points and clipping work spent on outlines that another fill or stroke of their group draws
    /// ([`Walk::members`]), which do not come off the plot's.
    covered: (usize, u64),
    /// The paths that share their outlines in the group or layer around the current object.
    rows: own_rows::Rows,
    warnings: Vec<String>,
    nest: u32,
    /// Objects the symbol instances written held, together ([`vectorcraft_doc::MAX_SYMBOL_NODES`]).
    symbol_nodes: u64,
    /// What the effects in the art of the symbol instances and placed files may still make, together
    /// ([`symbol_effects_allowance`]). Those off the region take from it too, as what holds such art is
    /// not skipped by its bounds ([`Walk::effect_symbols`], [`PlacedBoxes::hides_art`]).
    symbol_effects: ArtAllowance,
    /// Objects the live art written made, together ([`MAX_GENERATED`]).
    generated: u64,
    /// Objects left to look at for the raster effects warning.
    look_left: usize,
    /// For each object around the current one that has raster effects and whose box does not show on
    /// the region ([`Walk::shows`]), outermost first: how far those effects paint past its art, and
    /// how many of `clips` lie around it.
    spreads: Vec<(f64, usize)>,
    /// While the fill of a clipping path is drawn: how many of `spreads` lie around it, and the box of
    /// that path, which clips what the fill and its effects paint.
    fill_clip: Option<(usize, Rect)>,
    /// While a clipping path with a fill and a stroke is drawn whole: [`Walk::spread_warning`] has
    /// measured the two apart already.
    spread_asked: bool,
    /// How many more objects may be copied to measure how far changed symbol art and placed documents
    /// paint. The plot spends none of it.
    copies_left: std::cell::Cell<usize>,
    /// How far the raster effects in the art of each symbol paint past it, by how many symbols deep it
    /// lies and how much larger it is placed ([`Walk::inner_effects_reach`]).
    symbol_reaches: std::cell::RefCell<HashMap<(String, u32, i32), f64>>,
    /// What the walks of [`Walk::art_past_range`] have spent of limits of their own; the plot's while
    /// one runs. [`Walk::measured_effects_draw`] spends `look_left` of it too.
    range_walks: Spent,
    range_walking: bool,
    /// A copy of the document without its layers, to bake symbol art in ([`Walk::baked`]).
    scratch: Option<Document>,
    /// The boxes of the art of placed files, shared by the walks of an export.
    placed: Rc<PlacedBoxes>,
    /// The symbols whose bounds do not measure all they draw: those whose art holds geometry effects
    /// ([`Walk::baked`]) or placed files that draw past their boxes, or instances of such symbols.
    effect_symbols: HashSet<String>,
}

/// Where art that would plot lies.
#[derive(Clone, Copy, Default)]
struct Made {
    /// Some of it lies on one of [`Walk::boards`].
    on: bool,
    /// Some of it lies off all of them.
    off: bool,
}

/// What a walk has spent of its limits, under the names [`Walk`] has for them.
struct Spent {
    points: usize,
    clip_tests: u64,
    symbol_nodes: u64,
    symbol_effects: ArtAllowance,
    generated: u64,
    look_left: usize,
}

impl<'a> Walk<'a> {
    #[cfg(test)]
    fn new(doc: &'a Document, region: Rect, tolerance: f64) -> Self {
        Self::sharing(doc, region, tolerance, Rc::new(PlacedBoxes::new(doc)))
    }

    /// A walk of `doc` that measures its placed files with `placed`, the boxes of the same document.
    fn sharing(doc: &'a Document, region: Rect, tolerance: f64, placed: Rc<PlacedBoxes>) -> Self {
        let symbols = doc.symbol_boxes().quick();
        let effect_symbols = effect_symbols(doc, &symbols, &placed);
        Self {
            doc,
            symbols,
            brushes: Default::default(),
            region,
            edge: Region::new(vec![corners(region)], FillRule::NonZero),
            range: None,
            asked: None,
            page: region,
            effects_kept: false,
            boards: vec![],
            off_page: false,
            off_boards: false,
            made: None,
            board_points: 0,
            seen_symbols: left_out::SeenSymbols::new(left_out::MAX_INSTANCE_COPIES).with_files(Rc::clone(&placed)),
            in_type: false,
            origin: None,
            tolerance,
            clips: vec![],
            mask_points: 0,
            closing: false,
            runs: vec![],
            points: 0,
            clip_tests: 0,
            covered: (0, 0),
            rows: HashMap::new(),
            warnings: vec![],
            nest: 0,
            look_left: vectorcraft_effects::MAX_LOOKED_AT,
            #[cfg(test)]
            symbol_nodes: crate::expansion_test::initial_used(),
            #[cfg(not(test))]
            symbol_nodes: 0,
            symbol_effects: symbol_effects_allowance(),
            generated: 0,
            spreads: vec![],
            fill_clip: None,
            spread_asked: false,
            copies_left: std::cell::Cell::new(vectorcraft_effects::MAX_LOOKED_AT),
            symbol_reaches: Default::default(),
            range_walks: Spent {
                points: 0,
                clip_tests: 0,
                symbol_nodes: 0,
                symbol_effects: symbol_effects_allowance(),
                generated: 0,
                look_left: vectorcraft_effects::MAX_LOOKED_AT,
            },
            range_walking: false,
            scratch: None,
            placed,
            effect_symbols,
        }
    }

    fn warn(&mut self, w: &str) {
        warn(&mut self.warnings, w);
    }

    fn warned(&self, w: &str) -> bool {
        self.warnings.iter().any(|x| x == w)
    }

    fn full(&self) -> bool {
        self.points >= MAX_POINTS
    }

    /// Can the type in `n`, whose box `b` is off `area`, draw past that box onto it? Area type's box
    /// is its frame, which its glyphs can hang past, and type on a path's is its path, each grown by
    /// the type's own strokes. Type itself is measured by its glyphs without their strokes, as the
    /// plot draws center lines. An object that holds type is measured by how far that type can paint
    /// past the object's box ([`vectorcraft_effects::type_reach_within`]), and the type in it again
    /// when it is drawn.
    fn type_reaches(&self, n: &Node, b: Rect, area: Rect) -> bool {
        if let NodeKind::Text(t) = &n.kind
            && n.projection().is_none()
        {
            return glyphs_box(t).is_some_and(|glyphs| overlaps(glyphs, area));
        }
        let reach = vectorcraft_effects::type_reach_within(&self.symbols, n);
        reach > 0.0 && overlaps(b.inflate(reach, reach), area)
    }

    /// The box round all `n` can paint ([`PlacedBoxes::reach`]).
    fn reach(&self, n: &Node) -> Option<Rect> {
        self.placed.reach(&self.symbols, n)
    }

    /// Can `n` draw past [`Walk::reach`], so that it is not skipped by that box? Bounds don't measure the
    /// effects in the art of symbols and placed files, which apply only once that art is placed, nor a
    /// placed file that draws past its box in a live object or clipped group.
    fn unmeasured(&self, n: &Node) -> bool {
        let effects = !self.effect_symbols.is_empty() && holds_instance_of(n, &self.effect_symbols, &self.symbols, &self.placed);
        effects || self.placed.hides_art(&self.symbols, n)
    }

    /// Can art in the box `b` show on the region through the clipping masks around it?
    fn shows(&self, b: Rect) -> bool {
        cut_box(b, &self.clips).is_some_and(|b| overlaps(b, self.region))
    }

    fn node(&mut self, n: &Node, force: bool) {
        if n.is_ruler_guide() || n.is_template() {
            return;
        }
        if self.full() {
            self.warn(TOO_MANY_POINTS);
            return;
        }
        if skips_plot_paint(n, force) {
            return;
        }
        let skips = !n.is_layer() && !self.unmeasured(n);
        self.note_clipped_layer(n);
        // An object whose box is off the region, or that the clipping masks around it hide there, may
        // still draw on it. It gives the warnings about its own look only once something in it is
        // plotted, or for raster effects such as shadows, when they can paint on the region from art
        // in it that is not ([`Walk::spread_warning`]).
        let mut unsure = false;
        let spreads = self.spreads.len();
        // The box round all the object can paint, a blend's steps on its spine included, and past it
        // the type whose glyphs lie outside its own box. A layer's box is only for its warnings.
        if !n.is_layer() || has_mask(n) || vectorcraft_effects::has_raster_effects(n) {
            match self.reach(n) {
                Some(b) => {
                    let skipped = skips && !overlaps(b, self.region) && !self.type_reaches(n, b, self.region);
                    // The effects of a clipping path whose fill and stroke were measured apart have been
                    // looked at, so they count here only when the path itself can show.
                    unsure = !self.shows(b) || (self.spread_asked && self.paints_off(n));
                    if unsure && !skipped && !self.warned(RASTER_FX) {
                        // The outlines of type have the effects of its own fills and strokes.
                        let own = self.effects_reach(n, b, !matches!(n.kind, NodeKind::Text(_)));
                        if own > 0.0 {
                            self.spreads.push((own, self.clips.len()));
                        }
                    }
                    if skipped || matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_)) {
                        self.spread_warning(n, skipped);
                    }
                    if skipped {
                        self.note_off(n, b);
                        // Art over the asked-for region but past the plotter's range is cut off.
                        if let Some((_, whole)) = self.range
                            && !self.warned(OUT_OF_RANGE)
                            && (overlaps(b, whole) || self.type_reaches(n, b, whole))
                            && self.art_past_range(n)
                        {
                            self.warn(OUT_OF_RANGE);
                        }
                        return;
                    }
                }
                None if skips && !n.is_container() => return,
                None => unsure = true,
            }
        }
        // A clipping mask can cut away all of the art in a box that shows through the mask's box.
        let cut = unsure || !self.clips.is_empty();
        if !unsure {
            self.note_raster_effects(n, true);
        }
        let before = self.runs.len();
        self.noted_art(n, cut, skips);
        self.spreads.truncate(spreads);
        let plotted = self.runs.len() > before;
        if has_mask(n) && (!cut || plotted) {
            self.warn(MASKS);
        }
        if unsure && plotted {
            self.note_raster_effects(n, true);
        }
        // Symbol art and live objects are looked at whole, by the object of the document that shows them.
        if self.effects_kept && plotted && self.nest == 0 && keeps_effects(n) {
            self.warn(vectorcraft_effects::GROUP_EFFECTS_LEFT_OUT);
        }
    }

    /// Draw the art of `n` ([`Walk::art`]). `measured`: its box measures all of that art
    /// ([`Walk::unmeasured`]). A symbol instance or live object that is not measured is noted here, as one
    /// object, when its art would plot and lies off every artboard.
    fn noted_art(&mut self, n: &Node, unsure: bool, measured: bool) {
        let makes_art = matches!(
            n.kind,
            NodeKind::SymbolInstance { .. }
                | NodeKind::Blend { .. }
                | NodeKind::Envelope { .. }
                | NodeKind::Repeat(_)
                | NodeKind::PlacedDocument(_)
                | NodeKind::Intertwine { .. }
        );
        if measured || !makes_art || self.off_boards || !self.notes_off() || !self.looks_past_page() {
            self.art(n, unsure);
            return;
        }
        let before = self.runs.len();
        self.made = Some(Made::default());
        self.art(n, unsure);
        let made = self.made.take().unwrap_or_default();
        self.off_boards |= made.off && !made.on && self.runs.len() == before;
    }

    /// Note in [`Walk::made`] where `n`, whose box `b` is off the page, lies, if it would plot. The members
    /// of a group that reaches an artboard are noted each. An object on an artboard counts also when a look
    /// that ran out of copies did not find that it would plot.
    fn note_made(&mut self, n: &Node, b: Rect) {
        let Some(mut made) = self.made.filter(|made| !made.on) else { return };
        self.board_points = self.board_points.saturating_add(self.boards.len());
        if self.board_points >= MAX_BOARD_POINTS {
            made.on = true;
        } else if self.boards.iter().any(|board| self.lies_on(n, b, *board)) {
            if let NodeKind::Group { children, clip: false } = &n.kind {
                for c in children.iter().filter(|c| !skips_plot_paint(c, false)) {
                    if let Some(b) = self.reach(c) {
                        self.note_made(c, b);
                    }
                }
                return;
            }
            let (plots, cut) = self.seen_symbols.watched(|| self.would_plot(n));
            made.on = plots || cut;
        } else if !made.off {
            made.off = self.would_plot(n);
        }
        self.made = Some(made);
    }

    /// Note that `n`, whose box `b` is off the plotted region, lies off the page or off every artboard. The
    /// art of a placed file with too many objects to be drawn is not measured, so it does not count
    /// ([`left_out::draws`]).
    fn note_off(&mut self, n: &Node, b: Rect) {
        if self.notes_off() {
            let copies = self.seen_symbols.left.get();
            self.off_page = self.off_page || (!self.lies_on(n, b, self.page) && self.would_plot(n));
            // The looks at `n` have the same copies left, so that they agree on what it draws.
            let left = self.seen_symbols.left.replace(copies);
            if !self.off_boards && self.looks_past_page() {
                self.off_boards = self.holds_art_off_boards(n, b);
            } else {
                self.note_made(n, b);
            }
            self.seen_symbols.left.set(left.min(self.seen_symbols.left.get()));
        }
    }

    /// Note layer `n` as a clip group is noted when it has a clipping mask and its box is off the plotted
    /// region: the art under the mask counts as one with the layer. The layer is still walked, as its
    /// clipping path can plot.
    fn note_clipped_layer(&mut self, n: &Node) {
        if !n.is_layer() || !n.clips() || !self.notes_off() || self.unmeasured(n) {
            return;
        }
        if let Some(b) = self.reach(n)
            && !self.lies_on(n, b, self.region)
        {
            self.note_off(n, b);
        }
    }

    /// Would some of `n` plot if it lay on the plotted region ([`left_out::draws`])?
    fn would_plot(&self, n: &Node) -> bool {
        left_out::draws(self.doc, &self.brushes, n, self.nest, &self.seen_symbols)
    }

    /// Is the art here noted when it lies off the page? Art that a clipping mask clips counts as one
    /// with its group.
    fn notes_off(&self) -> bool {
        self.clips.is_empty() && !self.range_walking
    }

    /// Does this walk look for the art here on [`Walk::boards`]? The art of live objects and symbols
    /// counts as one with the object that makes it, and so do the characters of type.
    fn looks_past_page(&self) -> bool {
        self.nest == 0 && !self.in_type && !self.boards.is_empty()
    }

    /// Can `n`, whose box is `b`, draw on `area`?
    fn lies_on(&self, n: &Node, b: Rect, area: Rect) -> bool {
        overlaps(b, area) || self.type_reaches(n, b, area)
    }

    /// Would `n`, whose box is `b`, or an object in it plot if it did not lie off all of
    /// [`Walk::boards`]?
    fn holds_art_off_boards(&mut self, n: &Node, b: Rect) -> bool {
        if self.board_points >= MAX_BOARD_POINTS || skips_plot_paint(n, false) {
            return false;
        }
        let mut on_board = false;
        for board in &self.boards {
            self.board_points += 1;
            if self.board_points >= MAX_BOARD_POINTS {
                return false;
            }
            if self.lies_on(n, b, *board) {
                on_board = true;
                break;
            }
        }
        if !on_board {
            return self.would_plot(n);
        }
        match &n.kind {
            NodeKind::Group { children, clip: false } => children.iter().any(|c| self.reach(c).is_some_and(|b| self.holds_art_off_boards(c, b))),
            // The box of an outline can reach an artboard where its line does not.
            NodeKind::Path { .. } | NodeKind::Compound { .. } if n.appearance.effects.is_empty() => self.would_plot(n) && !self.outline_on_a_board(n),
            _ => false,
        }
    }

    /// An outline whose check runs out of points counts as lying on a board.
    fn outline_on_a_board(&mut self, n: &Node) -> bool {
        let mut left = MAX_BOARD_POINTS.saturating_sub(self.board_points);
        let Some(bp) = plot_outline(n, &mut left) else {
            self.board_points = MAX_BOARD_POINTS;
            return true;
        };
        self.board_points = MAX_BOARD_POINTS - left;
        if left == 0 {
            return true;
        }
        let (lines, whole, made) = self.flatten_within(&bp, self.closes_shape(n, top_fill(n)), left);
        self.board_points = self.board_points.saturating_add(made);
        !whole || self.on_a_board(&lines)
    }

    /// Does some of `lines` lie on one of [`Walk::boards`]? An unfinished check returns `true`.
    fn on_a_board(&mut self, lines: &[Vec<Point>]) -> bool {
        if self.board_points >= MAX_BOARD_POINTS {
            return true;
        }
        let mut points = lines.iter().flatten();
        let Some(&first) = points.next() else { return false };
        let around = points.fold(Rect::from_points(first, first), |b, p| b.union_pt(*p));
        let count = lines.iter().map(Vec::len).sum::<usize>();
        for board in &self.boards {
            self.board_points += 1;
            if self.board_points >= MAX_BOARD_POINTS {
                return true;
            }
            if overlaps(around, *board) {
                self.board_points = self.board_points.saturating_add(count);
                if self.board_points >= MAX_BOARD_POINTS || cross(lines, *board) {
                    return true;
                }
            }
        }
        false
    }

    /// The warning about the raster effects in [`Walk::spreads`], when they can paint on the region
    /// from the art of `n`, taken with its own effects when they are not in it (`own`). The clipping
    /// masks inside an object cut the art its effects paint around, and those outside it cut what the
    /// effects paint. With no such effects around it, `n` warns for its own and those of the objects in it.
    fn spread_warning(&mut self, n: &Node, own: bool) {
        if self.spread_asked || self.range_walking || self.warned(RASTER_FX) {
            return;
        }
        if self.spreads.is_empty() {
            if !own || !self.has_spread(n) {
                return;
            }
            // Each member by itself: one box round them all can reach where none of them paints.
            if let NodeKind::Group { clip: false, .. } = n.kind
                && !vectorcraft_effects::has_raster_effects(n)
            {
                shown(n.editing_children()).for_each(|c| self.spread_warning(c, true));
                return;
            }
        }
        let mut art = self.painted_box(n, own);
        let mut inside = self.clips.as_slice();
        let mut fill_clip = self.fill_clip;
        for (i, &(by, around)) in self.spreads.iter().enumerate().rev() {
            if let Some((_, clip)) = fill_clip.take_if(|(outside, _)| i < *outside) {
                art = art.and_then(|a| common(a, clip));
            }
            let (outer, inner) = inside.split_at(around.min(inside.len()));
            art = art.and_then(|a| cut_box(a, inner)).map(|a| a.inflate(by, by));
            inside = outer;
        }
        if let Some((_, clip)) = fill_clip {
            art = art.and_then(|a| common(a, clip));
        }
        if art.and_then(|a| cut_box(a, inside)).is_some_and(|a| overlaps(a, self.region)) {
            self.warn(RASTER_FX);
        }
    }

    /// Has `n`, or a shown object in it, a raster effect that can paint past its art?
    fn has_spread(&self, n: &Node) -> bool {
        vectorcraft_effects::has_raster_effects(n)
            || match &n.kind {
                NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => shown(children).any(|c| self.has_spread(c)),
                NodeKind::Text(_) => n.type_path_shape().is_some_and(|frame| vectorcraft_effects::has_raster_effects(&frame)),
                NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_) | NodeKind::RulerGuide { .. } => false,
                _ => self.inner_effects_reach(n, 0, 0) > 0.0,
            }
    }

    /// Is the clipping path `n` off the region, with raster effects that can paint past it?
    fn spreads_from_off(&mut self, n: &Node) -> bool {
        self.has_spread(n) && self.paints_off(n)
    }

    /// Is what `n` paints, without its raster effects, off the region? [`Walk::reach`] can touch the region
    /// where it does not: that box allows for the longest corners a stroke's miter limit gives.
    fn paints_off(&mut self, n: &Node) -> bool {
        let region = self.region;
        let off = |b: Rect| !overlaps(b, region);
        self.reach(n).is_some_and(off) || self.painted_box(n, false).is_some_and(off)
    }

    /// The box of what the canvas paints of `n`, which raster effects around it are measured from: type
    /// by its characters and its painted frame or type path, strokes with their brush art, clipped art
    /// inside its clipping path with what that path paints, and with `own` what the raster effects of
    /// `n` paint past it. `None` when it paints nothing.
    fn painted_box(&mut self, n: &Node, own: bool) -> Option<Rect> {
        if n.is_guide() || n.is_template() {
            return None;
        }
        let b = match &n.kind {
            NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. } => {
                let o = n.appearance.outset();
                shown(n.editing_children()).filter_map(|c| self.painted_box(c, true)).reduce(|a, b| a.union(b))?.inflate(o, o)
            }
            NodeKind::Layer { children, clip: true, .. } | NodeKind::Group { children, clip: true } => {
                let (first, rest) = vectorcraft_doc::split_clipping_path(children)?;
                let first = std::slice::from_ref(first);
                let rest = rest.filter(|c| c.visible && c.opacity > 0.0);
                let past = vectorcraft_effects::type_reach_within(&self.symbols, n);
                let region = self.reach(n).map(|b| b.inflate(past, past));
                // The fill of the clipping path is clipped too, and the rest of what it paints is not.
                let ClipPaint { background, fill, stroke } =
                    shown(first).next().map(|c| vectorcraft_effects::shown_clip_paint(c)).unwrap_or_default();
                let inside = rest.map(|c| &**c).chain(&fill).filter_map(|c| self.painted_box(c, true)).reduce(|a, b| a.union(b));
                let inside = region.zip(inside).and_then(|(r, a)| common(r, a));
                let outside = [background, stroke].into_iter().flatten().filter_map(|c| self.painted_box(&c, true));
                inside.into_iter().chain(outside).reduce(|a, b| a.union(b))?
            }
            // Without paint, only an effect that draws by itself, such as Rasterize's white
            // background, shows.
            NodeKind::Path { .. } | NodeKind::Compound { .. }
                if !paints(self.doc, &self.brushes, n) && !vectorcraft_effects::has_painted_effects(n) && !self.measured_effects_draw(n, false) =>
            {
                return None;
            }
            // Along its shape: a stroke's miter limit says how far its corners could reach, not how
            // far these do.
            NodeKind::Path { .. } | NodeKind::Compound { .. } => n.visual_bounds()?,
            NodeKind::Text(_) if plots_nothing(self.doc, &self.brushes, n) => return None,
            NodeKind::Text(t) if n.projection().is_none() => {
                let characters = vectorcraft_effects::glyphs_box(&self.symbols, t, n.appearance.outset());
                let frame = n.type_path_shape().and_then(|frame| self.painted_box(&frame, true));
                characters.into_iter().chain(frame).reduce(|a, b| a.union(b))?
            }
            // Measured by its art, whose brush art and hanging type can reach past the box.
            NodeKind::PlacedDocument(p) if self.copies_left.get() > 0 => {
                let art = self.placed_art(n, p);
                if art.is_empty() { self.reach(n)? } else { art.iter().filter_map(|c| self.painted_box(c, true)).reduce(|a, b| a.union(b))? }
            }
            _ => {
                // Effects paint around the type that hangs past the box too, so the two add up.
                let past = vectorcraft_effects::type_reach_within(&self.symbols, n) + self.inner_effects_reach(n, 0, 0);
                self.reach(n)?.inflate(past, past)
            }
        };
        let brush = match &n.kind {
            // test-lint: allow brush-reach a plot draws no brush art, and this box only decides a warning
            NodeKind::Layer { .. } | NodeKind::Group { .. } => vectorcraft_brush::reach(&self.symbols, n),
            // The room the renderer leaves for the brush art in a symbol.
            NodeKind::SymbolInstance { symbol, xf } => {
                // test-lint: allow brush-reach a plot draws no brush art, and this box only decides a warning
                vectorcraft_brush::instance_reach(&self.symbols, n, symbol, *xf, Default::default()).max(vectorcraft_brush::reach(&self.symbols, n))
            }
            // test-lint: allow brush-reach a plot draws no brush art, and this box only decides a warning
            _ => vectorcraft_brush::reach_within(&self.symbols, n),
        };
        let b = b.inflate(brush, brush);
        let past = if own { self.effects_reach(n, b, true) } else { 0.0 };
        Some(b.inflate(past, past))
    }

    /// How far the raster effects of `n` paint past its art in the box `b`: those of its fills and
    /// strokes (with `rows`), and past them the object's own. 0 when they draw nothing.
    fn effects_reach(&mut self, n: &Node, b: Rect, rows: bool) -> f64 {
        let mut first = 0.0_f64;
        for item in n.appearance.items.iter().filter(|_| rows) {
            let reach = chained_reach(item.effects(), b);
            if reach > first {
                // The fill or stroke by itself: another one that draws does not count for it.
                let mut alone = n.clone();
                alone.appearance = vectorcraft_doc::Appearance { items: vec![item.clone()], ..Default::default() }.into();
                if self.measured_effects_draw(&alone, true) {
                    first = reach;
                }
            }
        }
        first + chained_reach(&n.appearance.effects, b.inflate(first, first))
    }

    /// The art that placed document `n` shows, to measure it: none past the limit on copied art, where
    /// the document counts by its box.
    fn placed_art(&self, n: &Node, placed: &vectorcraft_doc::PlacedDocument) -> Vec<Node> {
        if self.copies_left.get() == 0 {
            return vec![];
        }
        let baked = self.doc.baked_placed_art(&placed.key);
        if placed.art_read(Some(self.doc)).0.is_some_and(|read| !self.charge_copy(baked.unwrap_or_else(|| read.shown_art()))) {
            return vec![];
        }
        placed.art_in(n, Some(self.doc))
    }

    /// The warning for live object or placed file `n` when it is left out before it is evaluated: once
    /// the budget is spent, nothing more is evaluated, and a placed file that exceeds the entire budget
    /// spends none of it, nor does an object that shows only such files.
    fn over_budget(&self, n: &Node) -> Option<&'static str> {
        if self.placed.only_oversized(&self.symbols, n) {
            return Some(FILES_LEFT_OUT);
        }
        (self.generated >= max_generated()).then_some(LIVE_LEFT_OUT)
    }

    /// Take the objects of `art`, which is about to be copied to measure it, off
    /// [`Walk::copies_left`]. `false` when it holds more than are left: neither it nor any later art
    /// is copied then.
    fn charge_copy(&self, art: &Node) -> bool {
        let (left, count) = (self.copies_left.get(), art.count_with_masks().max(1));
        self.copies_left.set(left.saturating_sub(count));
        count <= left
    }

    /// How far the raster effects of the objects in symbol instance or live object `n` can paint past
    /// their art, `nest` symbols deep. An instance places its art without scaling its effects, but an
    /// effect such as a zoom blur reaches further from larger art. `steps` says how much larger the
    /// symbols around `n` place it ([`SIZE_STEPS`]), rounded up; art they make smaller is measured at
    /// its own size. Of a group or layer with a clipping path only the stroke and type frame of that
    /// path count, as the clip cuts what the effects of its fill and of the members paint. The paths of
    /// a compound path have no look of their own.
    fn inner_effects_reach(&self, n: &Node, nest: u32, steps: i32) -> f64 {
        let with_own = |c: &Node, nest: u32, steps: i32| {
            let inner = self.inner_effects_reach(c, nest, steps);
            let art = self.reach(c).unwrap_or_default();
            // An SVG filter whose region has a size of its own reaches less far past larger art, so the
            // art's own size counts too.
            let placed = Rect::from_center_size(art.center(), art.size() * (f64::from(steps.max(0)) / SIZE_STEPS).exp2());
            let reach = |effects: &[vectorcraft_doc::Effect], past: f64| {
                chained_reach(effects, art.inflate(past, past)).max(chained_reach(effects, placed.inflate(past, past)))
            };
            let rows = c.appearance.items.iter().filter(|i| vectorcraft_effects::draws_effects(c, i));
            let first = rows.map(|i| reach(i.effects(), inner)).fold(0.0, f64::max);
            inner + first + reach(&c.appearance.effects, inner + first)
        };
        match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } if nest < MAX_NEST => {
                let Some(source) = self.doc.symbols.iter().find(|s| s.name == *symbol) else { return 0.0 };
                // Rounded up, so that a symbol placed at many sizes is measured at a few of them.
                let stretch = match self.symbols.slice_map(symbol, *xf) {
                    Some(cells) => cells.max_stretch(),
                    None => vectorcraft_doc::image_quad::max_stretch(*xf),
                };
                let more = (stretch.log2() * SIZE_STEPS - 1e-9).ceil() as i32;
                let steps = steps.saturating_add(more).clamp(-MAX_SIZE_STEPS, MAX_SIZE_STEPS);
                // The instance's changes can show an object and the effects of its fill. Past the limit
                // on copied art, the symbol's art stands for the changed art.
                if !n.extras().symbol_overrides.is_empty() && self.copies_left.get() > 0 && self.charge_copy(&source.art) {
                    return with_own(&vectorcraft_brush::instance_art(&source.art, n), nest + 1, steps);
                }
                // Kept for each depth: art that nests too deep from here counts nothing.
                let key = (symbol.clone(), nest, steps);
                if let Some(reach) = self.symbol_reaches.borrow().get(&key) {
                    return *reach;
                }
                let reach = with_own(&source.art, nest + 1, steps);
                self.symbol_reaches.borrow_mut().insert(key, reach);
                reach
            }
            // A clipped Repeater cuts what the effects of its copies paint.
            NodeKind::Repeat(r) if matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(grid) if grid.clipped) => 0.0,
            NodeKind::Repeat(r) => shown(r.repeated()).map(|c| with_own(c, nest, steps)).fold(0.0, f64::max),
            // The steps between hidden keys show, with the effects of the keys.
            NodeKind::Blend { children, .. } => children.iter().map(|c| with_own(c, nest, steps)).fold(0.0, f64::max),
            NodeKind::PlacedDocument(p) if nest < MAX_NEST => self.placed_art(n, p).iter().map(|c| with_own(c, nest + 1, steps)).fold(0.0, f64::max),
            NodeKind::SymbolInstance { .. } | NodeKind::Compound { .. } => 0.0,
            NodeKind::Text(_) => n.type_path_shape().map_or(0.0, |frame| with_own(&frame, nest, steps)),
            NodeKind::Layer { clip: true, .. } | NodeKind::Group { clip: true, .. } => {
                let clip = n.clipping_path().map_or(&[][..], std::slice::from_ref);
                let ClipPaint { background, stroke, .. } = shown(clip).next().map(|c| vectorcraft_effects::shown_clip_paint(c)).unwrap_or_default();
                [background, stroke].iter().flatten().map(|c| with_own(c, nest, steps)).fold(0.0, f64::max)
            }
            _ => shown(n.editing_children()).map(|c| with_own(c, nest, steps)).fold(0.0, f64::max),
        }
    }

    /// [`Walk::raster_effects_draw`] of art that is only measured: what it looks at does not come off
    /// what the plot may look at. `drawn` says whether the art of `n` draws.
    fn measured_effects_draw(&mut self, n: &Node, drawn: bool) -> bool {
        let left = if self.range_walking { &mut self.look_left } else { &mut self.range_walks.look_left };
        vectorcraft_effects::raster_effects_draw(self.doc, n, drawn, left, &mut |path, st, left| self.brushes.art_along(self.doc, path, st, left))
    }

    /// Warn when raster effects of `n` that draw are left out, `drawn` saying whether its art draws
    /// ([`vectorcraft_effects::raster_effects_draw`]). Asked until the first warning: it can take the
    /// art of brushes.
    fn note_raster_effects(&mut self, n: &Node, drawn: bool) {
        if !self.warned(RASTER_FX)
            && vectorcraft_effects::raster_effects_draw(self.doc, n, drawn, &mut self.look_left, &mut |path, st, left| {
                self.brushes.art_along(self.doc, path, st, left)
            })
        {
            self.warn(RASTER_FX);
        }
    }

    /// Does the art of `n`, which lies off the plotted region, draw a line on the region asked for past
    /// the plotter's range? The box of `n` can touch that region where nothing is drawn: fills and
    /// strokes can paint nothing, and [`Walk::type_reaches`] measures an object that holds type by a
    /// box that can be larger than its glyphs. So the art itself is walked, and [`Walk::add`] warns of
    /// a line that crosses. The plot draws none of this art, so the walk keeps no lines. When no line
    /// crosses, the plot takes the walk's warnings of what shows without one: images, inline graphics
    /// and the raster effects that draw where the art does not. The walk spends limits of its own. Art
    /// that a limit keeps it from walking counts as crossing, except for placed files with too many
    /// objects to be drawn, which every plot leaves out.
    fn art_past_range(&mut self, n: &Node) -> bool {
        if self.range_walking {
            // Inside such a walk, the art gives its warnings to that walk.
            self.note_raster_effects(n, false);
            self.art(n, true);
            return false;
        }
        self.range_walking = true;
        self.swap_spent();
        let kept = std::mem::take(&mut self.warnings);
        let drawn = self.runs.len();
        self.note_raster_effects(n, false);
        self.art(n, true);
        self.runs.truncate(drawn);
        let walked = std::mem::replace(&mut self.warnings, kept);
        self.swap_spent();
        self.range_walking = false;
        let warned = |w: &str| walked.iter().any(|walked| walked == w);
        let limits = [TOO_MANY_POINTS, TOO_DEEP, LIVE_LEFT_OUT, SYMBOLS_LEFT_OUT, vectorcraft_effects::ART_LEFT_OUT];
        let crosses = warned(OUT_OF_RANGE) || limits.into_iter().any(warned);
        if !crosses {
            for w in [IMAGES, INLINE_GRAPHICS, RASTER_FX].into_iter().filter(|w| warned(w)) {
                self.warn(w);
            }
        }
        crosses
    }

    /// Exchange what the plot has spent of its limits with [`Walk::range_walks`].
    fn swap_spent(&mut self) {
        let other = &mut self.range_walks;
        std::mem::swap(&mut self.points, &mut other.points);
        std::mem::swap(&mut self.clip_tests, &mut other.clip_tests);
        std::mem::swap(&mut self.symbol_nodes, &mut other.symbol_nodes);
        std::mem::swap(&mut self.symbol_effects, &mut other.symbol_effects);
        std::mem::swap(&mut self.generated, &mut other.generated);
        std::mem::swap(&mut self.look_left, &mut other.look_left);
    }

    /// The runs of `n`'s own art and of the objects in it. With `unsure`, `n` may draw nothing on the
    /// region, and what changes the look of its art gives a warning only when some of it is plotted.
    fn art(&mut self, n: &Node, unsure: bool) {
        let before = self.runs.len();
        match &n.kind {
            // Non-printing layers aren't plotted.
            NodeKind::Layer { children, printable, clip, .. } => {
                if *printable {
                    self.children(children, *clip);
                }
            }
            NodeKind::Group { children, clip } => self.children(children, *clip),
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
                let mut left = usize::MAX;
                if let Some(bp) = plot_outline(n, &mut left) {
                    self.shape(n, &bp);
                }
            }
            NodeKind::Path { guide: true, .. } => {}
            NodeKind::Text(t) => {
                // The box of the laid-out type, which reaches the region, holds the graphics in it, so
                // one can be left out there where no glyph is plotted.
                if t.runs.iter().any(|r| r.inline.is_some()) {
                    self.warn(INLINE_GRAPHICS);
                }
                if let Some(o) = vectorcraft_effects::outline_text(n) {
                    if !unsure {
                        self.warn(TEXT_OUTLINES);
                    }
                    let outer = std::mem::replace(&mut self.in_type, true);
                    self.node(&o, true);
                    self.in_type = outer;
                    if unsure && self.runs.len() > before {
                        self.warn(TEXT_OUTLINES);
                    }
                }
            }
            NodeKind::Image(_) => self.warn(IMAGES),
            NodeKind::SymbolInstance { symbol, xf } => self.symbol(n, symbol, *xf),
            // A gradient mesh is its outline, in the average of its shown points' colors: its
            // patches are shading, not lines. A mesh whose every point is at 0% opacity shows
            // nothing.
            NodeKind::Mesh(m) => {
                let shown: Vec<[u8; 3]> = m.points.iter().filter(|p| p.opacity > 0.0).map(|p| shown_rgb8(self.doc, &p.color)).collect();
                if !shown.is_empty() {
                    self.draw(average(shown.into_iter()), &m.outline().to_bezpath(), true);
                }
            }
            // Live blends, envelopes and repeats are drawn as their evaluated art, a level at a
            // time, so a gradient mesh a blend makes is its outline too.
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::PlacedDocument(_) | NodeKind::Intertwine { .. } => {
                if self.nest >= MAX_NEST {
                    self.warn(TOO_DEEP);
                    return;
                }
                if let Some(why) = self.over_budget(n) {
                    self.warn(why);
                    return;
                }
                let left = max_generated() - self.generated;
                let written = vectorcraft_effects::WrittenArt { hidden: false, clear: false, masks: false, nested: false };
                let expand = || vectorcraft_effects::expand_live_counted(self.doc, n, left);
                let ((art, count), undistorted) = vectorcraft_effects::expand_finding_undistorted(self.doc, n, written, expand);
                if count > left {
                    self.generated = max_generated();
                    self.warn(LIVE_LEFT_OUT);
                    return;
                }
                self.generated += count;
                let art = if matches!(n.kind, NodeKind::PlacedDocument(_)) { self.placed_file(art) } else { self.live_art(art) };
                self.nest += 1;
                art.iter().for_each(|c| self.node(c, false));
                self.nest -= 1;
                if undistorted && (!unsure || self.runs.len() > before) {
                    self.warn(vectorcraft_effects::REPEATER_UNDISTORTED);
                }
            }
            NodeKind::RulerGuide { .. } => {}
        }
    }

    /// `art`, one level of evaluated live art, as the plot draws it: with the paint of its groups as paths,
    /// envelopes that keep center lines, and the open paths to draw as lines marked.
    fn live_art(&mut self, mut art: Vec<Node>) -> Vec<Arc<Node>> {
        self.paint_groups(&mut art);
        let art: Vec<Arc<Node>> = art.into_iter().map(Arc::new).collect();
        let art = left_out::with_center_lines(&art).unwrap_or(art);
        with_outlines(self.doc, &self.brushes, &art).unwrap_or(art)
    }

    /// `art`, the art of a placed file, as the plot draws it. The document's bake reaches its layers, not
    /// the art of the files placed in it, so the geometry effects of that art apply here
    /// ([`Walk::baked`]).
    fn placed_file(&mut self, art: Vec<Node>) -> Vec<Arc<Node>> {
        if !art.iter().any(vectorcraft_effects::needs_bake) {
            return self.live_art(art);
        }
        let art: Vec<Arc<Node>> = art.into_iter().map(Arc::new).collect();
        let art = left_out::with_center_lines(&art).unwrap_or(art);
        art.into_iter().map(|a| Arc::new(self.baked(Arc::unwrap_or_clone(a)))).collect()
    }

    /// Convert group fills and strokes in evaluated live art to paths within the export budget.
    fn paint_groups(&mut self, art: &mut [Node]) {
        let mut left = usize::try_from(max_generated().saturating_sub(self.generated)).unwrap_or(usize::MAX);
        for c in art {
            if !vectorcraft_effects::paint_groups_charged_where(self.doc, c, &mut left, |n| !skips_plot_paint(n, false)) {
                self.warn(LIVE_LEFT_OUT);
            }
        }
        self.generated = max_generated() - left as u64;
    }

    /// A symbol instance's art, placed (clip groups included), within the budget for the export.
    fn symbol(&mut self, n: &Node, symbol: &str, xf: Affine) {
        let doc = self.doc;
        if self.symbol_nodes >= vectorcraft_doc::MAX_SYMBOL_NODES {
            self.warn(SYMBOLS_LEFT_OUT);
            return;
        }
        let Some(sym) = doc.symbols.iter().find(|s| s.name == symbol) else { return };
        if self.nest >= MAX_NEST {
            self.warn(TOO_DEEP);
            return;
        }
        // The instance's own changes and its stain, as the canvas draws it.
        let art = vectorcraft_brush::instance_art(&sym.art, n);
        let count = art.count_with_masks() as u64;
        let most = doc.symbol_slice_map(symbol, xf).map_or(count, |m| m.most_placed(&art, doc));
        let placed = vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, most, || {
            let placed = doc.place_symbol_art(symbol, &art, xf);
            let n = placed.as_ref().map_or(0, |a| a.count_with_masks() as u64);
            (placed, n)
        });
        match placed {
            Some(Some(art)) => {
                let art = self.baked(art);
                self.nest += 1;
                self.node(&art, true);
                self.nest -= 1;
            }
            Some(None) => {}
            None => {
                self.warn(SYMBOLS_LEFT_OUT);
            }
        }
    }

    /// Placed art of a symbol or file with its geometry effects applied: the document's bake reaches the
    /// layers, not that art. Nor does the marking of the open paths to draw as lines
    /// ([`with_outlines`]), which goes first. An object whose effects make more objects than the plot has
    /// left for them ([`Walk::symbol_effects`]) keeps its geometry without them, with a warning, and so do
    /// the later ones whose effects make any. Hidden objects take nothing from the shown ones.
    fn baked(&mut self, art: Node) -> Node {
        let art = Arc::new(art);
        let art = with_outlines(self.doc, &self.brushes, std::slice::from_ref(&art)).and_then(|mut a| a.pop()).unwrap_or(art);
        if !vectorcraft_effects::needs_bake(&art) {
            return Arc::unwrap_or_clone(art);
        }
        // Guides and layers left out go first, as for the document's layers.
        let art = match plotted(std::slice::from_ref(&art), false) {
            Some(mut kept) => match kept.pop() {
                Some(a) => a,
                None => return Node::group(vectorcraft_doc::NodeId(0), vec![]),
            },
            None => art,
        };
        let doc = self.doc;
        let scratch = self.scratch.get_or_insert_with(|| {
            let mut d = doc.clone();
            d.layers.clear();
            d
        });
        scratch.layers = vec![art];
        let left_out =
            || (vectorcraft_effects::art_left_out(), vectorcraft_effects::group_effects_left_out(), vectorcraft_effects::group_effects_kept());
        let before = left_out();
        // The files placed in the art get their effects when they are drawn ([`Walk::placed_file`]).
        let baked = vectorcraft_effects::bake_document_leaving_files_within(scratch, &mut self.symbol_effects);
        let art = std::mem::take(&mut scratch.layers).into_iter().next();
        if left_out() != before {
            self.warn(vectorcraft_effects::ART_LEFT_OUT);
        }
        let baked = baked.and_then(|b| b.layers.into_iter().next());
        baked.or(art).map(Arc::unwrap_or_clone).unwrap_or_else(|| Node::group(vectorcraft_doc::NodeId(0), vec![]))
    }

    /// Swap the points and clipping work spent on the plot and on outlines that others draw.
    fn swap_covered(&mut self) {
        std::mem::swap(&mut self.points, &mut self.covered.0);
        std::mem::swap(&mut self.clip_tests, &mut self.covered.1);
    }

    /// `members`, objects of one container, in order. The outlines that several fills and strokes of a
    /// group or layer share ([`own_rows`]) are drawn once.
    fn members<'n>(&mut self, members: impl Iterator<Item = &'n Arc<Node>>) {
        let members: Vec<&Node> = members.map(Arc::as_ref).collect();
        let (rows, limited) = own_rows::shared_outlines(self.doc, &self.brushes, &members);
        if limited {
            self.warn(OUTLINE_WORK);
        }
        // The paths of a piece can be in groups in it. No fills or strokes are shared in those groups, so
        // the walk of their members finds the paths here.
        let outer = (!rows.is_empty()).then(|| std::mem::replace(&mut self.rows, rows));
        for n in members {
            match self.rows.get(&std::ptr::from_ref(n)).copied() {
                None => self.node(n, false),
                Some(own_rows::Row::Closed) => {
                    let closing = std::mem::replace(&mut self.closing, true);
                    self.node(n, false);
                    self.closing = closing;
                }
                // Walked for the warnings about its look alone, within limits of its own.
                Some(own_rows::Row::Covered) => {
                    let drawn = self.runs.len();
                    let new_limits: Vec<&str> = [CLIP_WORK, TOO_MANY_POINTS].into_iter().filter(|w| !self.warned(w)).collect();
                    self.swap_covered();
                    self.node(n, false);
                    self.swap_covered();
                    self.runs.truncate(drawn);
                    self.warnings.retain(|w| !new_limits.contains(&w.as_str()));
                }
            }
        }
        if let Some(outer) = outer {
            self.rows = outer;
        }
    }

    /// A container's children. A clipping container's clipping path cuts the rest; it is drawn
    /// itself, once and whole, when it paints: where its stroke paints (over the clipped art) when
    /// it has one, else where its fill paints (below it). Nothing to clip by hides the clipped art,
    /// as on the canvas.
    fn children(&mut self, children: &[Arc<Node>], clip: bool) {
        let Some((clip_path, rest)) = clip.then(|| vectorcraft_doc::split_clipping_path(children)).flatten() else {
            self.members(children.iter());
            return;
        };
        let mut paint = clip_path.clip_paint();
        if let Some(background) = &paint.background {
            self.node(background, false);
        }
        // Its fill paints inside the clip, so nothing to clip by hides that too.
        let outline = vectorcraft_effects::clip_outline(clip_path);
        paint.fill = paint.fill.filter(|_| outline.is_some());
        paint.stroke = clip_path.strokes_over_clip(paint.stroke, || outline.is_some());
        // A stroke at 0% opacity isn't drawn, so the clipping path is drawn in its fill.
        // The strokes of a clipping path whose stroke effects were applied are a group of pieces,
        // which effects around it may have put in groups of their own.
        let (doc, brushes) = (self.doc, &self.brushes);
        paint.stroke = paint.stroke.filter(|s| top_stroke(doc, brushes, s).is_some() || type_stroke(s) || strokes_in_pieces(doc, brushes, s));
        let clips_as_type = clip_path.clips_as_type();
        let grouped_type = clips_as_type && matches!(clip_path.kind, NodeKind::Group { .. });
        let stroked_members = if clips_as_type && paint.stroke.is_some() { stroked_clip_members(doc, brushes, clip_path) } else { HashSet::new() };
        let mut spread_asked = false;
        if let Some(fill) = &mut paint.fill {
            // The canvas clips the fill, with its effects, to the clipping path as well.
            let clip = outline.as_ref().map(|(bp, _)| (self.spreads.len(), bp.bounding_box()));
            let outer = std::mem::replace(&mut self.fill_clip, clip);
            if paint.stroke.is_none() || (grouped_type && retain_type_pass(fill, &stroked_members, false)) {
                self.node(fill, false);
            } else if !clips_as_type && clip_path.visible && clip_path.opacity > 0.0 && (!self.spreads.is_empty() || self.spreads_from_off(clip_path))
            {
                // The stroke alone, or the path whole, is drawn below.
                self.spread_warning(fill, true);
                spread_asked = true;
            }
            self.fill_clip = outer;
        }
        match outline.map(|(bp, rule)| (self.rings(&bp), rule)) {
            Some((Some(rings), rule)) => {
                let held: usize = rings.iter().map(Vec::len).sum();
                if let Some(region) = Region::new(rings, rule) {
                    self.mask_points += held;
                    self.clips.push(region);
                    self.members(rest);
                    self.clips.pop();
                    self.mask_points -= held;
                }
            }
            // A mask past the budget isn't built: the art it would clip is drawn unclipped by it.
            Some((None, _)) => {
                self.warn(MASK_POINTS);
                self.members(rest);
            }
            None => {}
        }
        // Drawn whole where its stroke paints: a fill closes its outline, and type's characters
        // without a stroke are drawn too. Pieces of a clipping path whose fill and stroke effects
        // were applied are drawn in its stroke pieces alone, closed where its fill paints.
        if let Some(stroke) = &paint.stroke {
            if clips_as_type {
                let mut above = (**clip_path).clone();
                if retain_type_pass(&mut above, &stroked_members, true) {
                    self.node(&above, false);
                }
            } else if clip_path.extras().clip_pieces {
                let closing = std::mem::replace(&mut self.closing, paint.fill.as_ref().is_some_and(fills_in_pieces));
                self.node(stroke, false);
                self.closing = closing;
            } else {
                if spread_asked {
                    self.spread_warning(stroke, true);
                }
                let asked = std::mem::replace(&mut self.spread_asked, spread_asked);
                self.node(clip_path, false);
                self.spread_asked = asked;
            }
        }
    }

    /// `bp` flattened into closed rings for a clipping mask; `None` when they would take the
    /// masks around it past [`MAX_MASK_POINTS`].
    fn rings(&self, bp: &BezPath) -> Option<Vec<Vec<Point>>> {
        let left = MAX_MASK_POINTS.saturating_sub(self.mask_points);
        let (mut rings, whole, _) = self.flatten_within(bp, true, left);
        if !whole || rings.iter().map(Vec::len).sum::<usize>() > left {
            return None;
        }
        for r in &mut rings {
            r.pop();
        }
        Some(rings)
    }

    /// A path drawn in its color: the topmost stroke's that paints, else the topmost fill's that
    /// paints (visible, with a paint and some opacity). A filled path's every subpath is closed,
    /// as its fill closes it, also when its stroke gives the color, and so is each stroke piece
    /// of a clipping path whose fill paints ([`Walk::closing`]).
    fn shape(&mut self, n: &Node, bp: &BezPath) {
        if bp.elements().is_empty() {
            return;
        }
        let fill = top_fill(n);
        let paint = match (top_stroke(self.doc, &self.brushes, n), fill) {
            (Some(s), _) => {
                if s.dash.as_ref().is_some_and(|d| d.is_dashed())
                    || s.brush.is_some()
                    || s.profile.is_some()
                    || s.start_arrow.is_some()
                    || s.end_arrow.is_some()
                {
                    self.warn(STROKE_LOOK);
                }
                &s.paint
            }
            (None, Some(f)) => f,
            (None, None) => {
                // An open path that Document Setup leaves unfilled: a plot draws a fill that shows a
                // color as its outline, so this one is drawn as the path itself, which stays open.
                // The row of a path that a stroke draws can come here as a piece without that stroke,
                // so [`with_outlines`] marks the ones to draw beforehand.
                if n.appearance.keeps_outline() && n.appearance.lost_colored_fill() {
                    self.draw([0; 3], bp, false);
                }
                return;
            }
        };
        let rgb = self.flat(paint);
        self.draw(rgb, bp, self.closes_shape(n, fill));
    }

    fn closes_shape(&self, n: &Node, fill: Option<&Paint>) -> bool {
        fill.is_some() || (self.closing && top_stroke(self.doc, &self.brushes, n).is_some())
    }

    /// `bp` drawn in `rgb`: flattened (with `close` every subpath closed), then cut and added.
    fn draw(&mut self, rgb: [u8; 3], bp: &BezPath, close: bool) {
        // Bounded by the plot's point budget; each curve by its own segment cap.
        let budget = MAX_POINTS.saturating_sub(self.points).saturating_mul(4).max(4);
        let (lines, whole, _) = self.flatten_within(bp, close, budget);
        if !whole {
            self.warn(TOO_MANY_POINTS);
        }
        let mut on_page = false;
        for line in &lines {
            on_page |= self.add(rgb, line);
        }
        // The box of the path can reach the page where its lines do not. Past the plotter's range, they
        // can be on the page.
        if !on_page && whole && !lines.is_empty() && self.range.is_none() && self.notes_off() {
            self.off_page = true;
            self.off_boards = self.off_boards || (self.looks_past_page() && !self.on_a_board(&lines));
            if let Some(made) = self.made {
                let on = self.on_a_board(&lines);
                self.made = Some(Made { on: made.on || on, off: made.off || !on });
            }
        }
    }

    /// One color for a paint: a solid color, the average of a gradient's stops, or a pattern's
    /// first solid fill (gray without one).
    fn flat(&self, p: &Paint) -> [u8; 3] {
        match p {
            Paint::None => [0; 3],
            Paint::Solid { color, .. } => shown_rgb8(self.doc, color),
            Paint::Gradient(g) => average(g.gradient.stops.iter().map(|s| shown_rgb8(self.doc, &s.color))),
            Paint::Pattern { pattern, .. } => {
                self.doc.pattern(pattern).and_then(|def| def.first_solid()).map_or([128; 3], |c| shown_rgb8(self.doc, &c))
            }
        }
    }

    /// `bp` as polylines (each subpath one), within the tolerance, stopping once about `budget`
    /// moves are made; with `close` every subpath ends at its start, else those that close. Also
    /// whether every element of `bp` was flattened and how many moves were made.
    fn flatten_within(&self, bp: &BezPath, close: bool, budget: usize) -> (Vec<Vec<Point>>, bool, usize) {
        let mut out: Vec<Vec<Point>> = vec![];
        let mut cur: Vec<Point> = vec![];
        let end = |cur: &mut Vec<Point>, out: &mut Vec<Vec<Point>>, closing: bool| {
            if (closing || close)
                && let Some(&s) = cur.first()
                && cur.last() != Some(&s)
            {
                cur.push(s);
            }
            out.push(std::mem::take(cur));
        };
        let (made, taken) = (std::cell::Cell::new(0usize), std::cell::Cell::new(0usize));
        let elements = bp.iter().take_while(|_| made.get() < budget).inspect(|_| taken.set(taken.get() + 1));
        craft_geom::flatten(elements, self.tolerance, |el| {
            made.set(made.get() + 1);
            match el {
                PathEl::MoveTo(p) => {
                    end(&mut cur, &mut out, false);
                    cur.push(p);
                }
                PathEl::LineTo(p) if cur.last() != Some(&p) => {
                    cur.push(p);
                }
                PathEl::ClosePath => {
                    let s = cur.first().copied();
                    end(&mut cur, &mut out, true);
                    // A subpath that goes on after its close starts where it closed.
                    if let Some(s) = s {
                        cur.push(s);
                    }
                }
                _ => {}
            }
        });
        let whole = taken.get() == bp.elements().len();
        // A subpath the budget cut short stays open: a move back to its start isn't on its outline.
        if whole {
            end(&mut cur, &mut out, false);
        } else {
            out.push(cur);
        }
        out.retain(|l| l.len() >= 2);
        (out, whole, made.get())
    }

    /// A polyline drawn in `rgb`, cut by the region and the clipping masks around it. Whether some of it
    /// lies on the region.
    fn add(&mut self, rgb: [u8; 3], line: &[Point]) -> bool {
        // Only the part over the region asked for counts: the rest is cut off anyway.
        if let (Some((range, _)), Some(asked)) = (self.range, &self.asked)
            && !self.warned(OUT_OF_RANGE)
        {
            let mut unlimited = u64::MAX;
            if asked.cut(line, &mut unlimited).unwrap_or_default().iter().flatten().any(|p| !holds(range, *p)) {
                self.warn(OUT_OF_RANGE);
            }
        }
        // The region has four edges, so its cut costs a few tests a point and needs no limit.
        let mut unlimited = u64::MAX;
        let mut pieces = self.edge.as_ref().and_then(|edge| edge.cut(line, &mut unlimited)).unwrap_or_default();
        let on_region = !pieces.is_empty();
        for clip in &self.clips {
            let mut left = MAX_CLIP_TESTS.saturating_sub(self.clip_tests);
            let cut: Option<Vec<Vec<Vec<Point>>>> = pieces.iter().map(|p| clip.cut(p, &mut left)).collect();
            self.clip_tests = MAX_CLIP_TESTS.saturating_sub(left);
            match cut {
                Some(cut) => pieces = cut.into_iter().flatten().collect(),
                None => {
                    // Spent: this art keeps the parts this mask and the ones inside it would cut,
                    // and later art that reaches a mask isn't clipped either.
                    self.clip_tests = MAX_CLIP_TESTS;
                    warn(&mut self.warnings, CLIP_WORK);
                    break;
                }
            }
        }
        for mut points in pieces {
            let left = MAX_POINTS.saturating_sub(self.points);
            if points.len() > left {
                self.warn(TOO_MANY_POINTS);
                points.truncate(left);
            }
            if points.len() < 2 {
                break;
            }
            self.points += points.len();
            // A piece that lies in one plotter unit isn't written, so it doesn't count as plotted. Its
            // points still come off the budget, which bounds the work.
            if let (Some(o), Some((&first, rest))) = (self.origin, points.split_first())
                && rest.iter().all(|p| to_plu(*p, o) == to_plu(first, o))
            {
                continue;
            }
            self.runs.push(Run { rgb, points });
        }
        on_region
    }
}

/// The outline drawn for a path or compound, charged to the caller's conversion budget.
fn plot_outline(n: &Node, left: &mut usize) -> Option<BezPath> {
    let (path, children): (Option<&Node>, &[Arc<Node>]) = match &n.kind {
        NodeKind::Path { guide: false, .. } => (Some(n), &[]),
        NodeKind::Compound { children, .. } => (None, children.as_slice()),
        _ => return None,
    };
    let mut bp = BezPath::new();
    for member in path.into_iter().chain(children.iter().map(Arc::as_ref)) {
        *left = left.checked_sub(1)?;
        if let Some(path) = member.path_data() {
            for subpath in &path.subpaths {
                *left = left.checked_sub(subpath.anchors.len().saturating_add(1))?;
                subpath.to_bezpath_into(&mut bp);
            }
        }
    }
    Some(bp)
}

/// Does some of `lines` lie on `area`?
fn cross(lines: &[Vec<Point>], area: Rect) -> bool {
    let Some(area) = Region::new(vec![corners(area)], FillRule::NonZero) else { return false };
    lines.iter().any(|line| {
        let mut unlimited = u64::MAX;
        area.cut(line, &mut unlimited).is_some_and(|pieces| !pieces.is_empty())
    })
}

/// The box in the document of the laid-out glyphs of `t`, without their strokes; `None` for empty type.
fn glyphs_box(t: &TextObject) -> Option<Rect> {
    let glyphs = t.cached_bounds.unwrap_or_else(|| vectorcraft_text::laid_out(t).bounds);
    (glyphs.width() > 0.0 || glyphs.height() > 0.0).then(|| t.xf.transform_rect_bbox(glyphs))
}

/// How far the visible raster effects of `effects` paint past art in the box `b`, each one past what
/// the ones before it paint.
fn chained_reach(effects: &[vectorcraft_doc::Effect], b: Rect) -> f64 {
    vectorcraft_effects::raster_effects(effects).iter().fold(0.0, |past, fx| past + fx.outset(b.inflate(past, past)))
}

/// The part of the box `b` that the boxes of all `clips` hold; `None` when there is none.
fn cut_box(b: Rect, clips: &[Region]) -> Option<Rect> {
    clips.iter().try_fold(b, |b, c| c.cut_box(b))
}

/// The objects of `nodes` that are not hidden or at 0% opacity.
fn shown(nodes: &[Arc<Node>]) -> impl Iterator<Item = &Arc<Node>> {
    nodes.iter().filter(|n| n.visible && n.opacity > 0.0)
}

/// The box that `a` and `b` share, if any.
fn common(a: Rect, b: Rect) -> Option<Rect> {
    overlaps(a, b).then(|| a.intersect(b))
}

/// Is `n` left out of a plot with all that is in it: hidden, unless `force`, or at no opacity?
fn skips_plot_paint(n: &Node, force: bool) -> bool {
    (!force && !n.visible) || n.opacity <= 0.0
}

/// Does `n`, an object of a baked document, still have geometry or Pathfinder effects of its own, which a
/// plot draws it without? Those of the members of a live object and of a clipping path count too, as the
/// walk does not draw these as objects of their own. The members of other groups and layers do not count.
/// The art of a symbol is baked when it is placed ([`Walk::baked`]).
fn keeps_effects(n: &Node) -> bool {
    fn own(n: &Node) -> bool {
        keeps_moving_effect(n) || vectorcraft_effects::has_pathfinder(n)
    }
    fn within(n: &Node) -> bool {
        own(n) || n.children().into_iter().flatten().any(|c| within(c))
    }
    match n.kind {
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => within(n),
        _ => own(n) || n.clipping_path().is_some_and(|clip| within(clip)),
    }
}

/// Does `n`, an object of a baked document, still have a geometry effect or a perspective, which can put its
/// art where a plot does not draw it? An object that never holds others is left out: only the ones around a
/// Repeater keep effects because of it.
fn keeps_moving_effect(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_) | NodeKind::SymbolInstance { .. })
        && (vectorcraft_effects::has_geometry(&n.appearance.effects) || n.projection().is_some())
}

/// Is there a [`keeps_moving_effect`] object that shows among `nodes` and what is in them? Hidden ones show
/// in the steps of a blend, which `in_blend` tells of `nodes`.
fn holds_moving_effect(nodes: &[Arc<Node>], in_blend: bool) -> bool {
    nodes.iter().filter(|n| in_blend || !skips_plot_paint(n, false)).any(|n| {
        let in_blend = vectorcraft_doc::live::shows_hidden_members(n, in_blend);
        keeps_moving_effect(n) || n.children().is_some_and(|members| holds_moving_effect(members, in_blend))
    })
}

/// Has `n` an opacity mask that applies?
fn has_mask(n: &Node) -> bool {
    n.extras().mask.as_ref().is_some_and(|m| !m.disabled)
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// Whether a fill or stroke of `n` itself paints in a plot.
pub fn paints(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> bool {
    top_fill(n).is_some() || top_stroke(doc, brushes, n).is_some()
}

/// Whether the fills and strokes of `n`, a layer or group, that paint in a plot take nothing from the
/// open subpaths of its members: they are all fills that Document Setup keeps to the closed ones
/// ([`vectorcraft_doc::open_fills::fills_only_closed`]). A fill with another visible effect can place
/// it by the box of all the members, so it does not count as one.
pub fn paints_only_closed(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> bool {
    use vectorcraft_doc::open_fills::{fills_only_closed, is_part_effect};
    top_stroke(doc, brushes, n).is_none()
        && n.appearance
            .items
            .iter()
            .filter(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && f.opacity > 0.0 && draws_color(&f.paint)))
            .all(|i| fills_only_closed(i) && i.effects().iter().all(|e| !e.visible || is_part_effect(&e.id)))
}

/// Whether a plot draws the open subpaths of `n`, a path with closed ones too, as lines because
/// Document Setup leaves them without a fill that showed a color and no stroke of `n` draws.
pub fn plots_open_parts(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> bool {
    n.appearance.lost_open_parts() && !stroke_draws(doc, brushes, n)
}

/// Whether a stroke of `n` draws in a plot: it paints ([`top_stroke`]), or a live-effect plug-in on
/// it paints the pieces that it returns, also under a clear gradient.
fn stroke_draws(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> bool {
    top_stroke(doc, brushes, n).is_some() || vectorcraft_effects::has_painted_stroke_effect(n)
}

/// Whether the appearance of an image or mesh adds lines to the plot.
fn adds_plot_art(doc: &Document, n: &Node) -> bool {
    vectorcraft_effects::has_crop_marks(n)
        || vectorcraft_effects::addons::halftone::halftone_art(doc, n).is_some_and(|g| g.children().is_some_and(|c| !c.is_empty()))
}

/// Whether a plot draws nothing of `n` wherever it is, apart from what every export leaves out
/// (hidden objects, guides and template layers): an object at 0% opacity, a non-printing layer, a
/// placed image, a gradient mesh whose every point is at 0% opacity, or a path, compound path or
/// type without visible effects whose fills and strokes paint nothing. A path or compound path with a
/// live-effect plug-in that paints its returned pieces counts as drawn, including on a clear
/// gradient, and so does an open path whose fill showed a color before Document Setup left it
/// unfilled in a document as it is drawn ([`Document::with_open_fills_hidden`]). An image or a mesh
/// in `doc` with a visible Crop Marks effect, or with a Vector Halftone effect that makes dots, also
/// counts as drawn.
/// A clipping path still clips when the plot draws nothing of it. `brushes` finds the brushes of
/// strokes in `doc`: calls for the nodes of one document share it.
pub fn plots_nothing(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> bool {
    let shown = |effects: &[vectorcraft_doc::Effect]| effects.iter().any(|e| e.visible);
    let painted = || paints(doc, brushes, n) || vectorcraft_effects::has_painted_effects(n) || n.appearance.lost_colored_fill();
    let unpainted = || !shown(&n.appearance.effects) && !painted();
    n.opacity <= 0.0
        || match &n.kind {
            NodeKind::Layer { printable, .. } => !printable,
            NodeKind::Image(_) => !adds_plot_art(doc, n),
            NodeKind::Mesh(m) => !adds_plot_art(doc, n) && m.points.iter().all(|p| p.opacity <= 0.0),
            NodeKind::Path { .. } | NodeKind::Compound { .. } => unpainted(),
            // Type whose characters paint nothing is laid out: its own fills and strokes, its type
            // path or its paragraph shading can still draw. Type with visible effects counts as drawn.
            NodeKind::Text(t) => {
                if shown(&n.appearance.effects)
                    || t.runs.iter().any(|r| draws_color(&r.style.fill) || (r.style.has_stroke() && draws_color(&r.style.stroke)))
                    || n.appearance.items.iter().any(|i| shown(i.effects()))
                    || t.type_path_appearance().is_some_and(|a| shown(&a.effects) || a.items.iter().any(|i| shown(i.effects())))
                    || vectorcraft_effects::needs_bake(n)
                {
                    return false;
                }
                vectorcraft_effects::outline_text(n)
                    .is_none_or(|o| !paints(doc, brushes, &o) && !fills_in_pieces(&o) && !strokes_in_pieces(doc, brushes, &o))
            }
            _ => false,
        }
}

/// `nodes` (the children of a clipping container when `clipping`) without the layers and
/// sublayers a plot leaves out (hidden, non-printing, template or at 0% opacity) and without
/// guides, in layers and groups at any depth, so that baking can't wrap one in art that is drawn
/// (its Crop Marks); `None` when nothing changes. A guide that is a clipping path keeps its place
/// without its effects.
fn plotted(nodes: &[Arc<Node>], clipping: bool) -> Option<Vec<Arc<Node>>> {
    let mut changed = false;
    let mut out = Vec::with_capacity(nodes.len());
    let clip = clipping.then(|| vectorcraft_doc::clipping_path_in(nodes)).flatten();
    for (i, n) in nodes.iter().enumerate() {
        match &n.kind {
            NodeKind::Layer { printable, template, .. } if !(n.visible && n.opacity > 0.0 && *printable && !*template) => {
                changed = true;
                continue;
            }
            NodeKind::Path { guide: true, .. } => {
                changed = true;
                if Some(i) == clip {
                    let mut g = (**n).clone();
                    g.appearance.effects.clear();
                    out.push(Arc::new(g));
                }
                continue;
            }
            _ => {}
        }
        let inner = match &n.kind {
            NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } => plotted(children, *clip),
            _ => None,
        };
        match inner {
            Some(children) => {
                changed = true;
                let mut c = (**n).clone();
                if let Some(ch) = c.children_mut() {
                    *ch = children;
                }
                out.push(Arc::new(c));
            }
            None => out.push(n.clone()),
        }
    }
    changed.then_some(out)
}

/// `nodes` with the open paths in them that lost a fill showing a color, and that have only strokes
/// a plot does not draw ([`stroke_draws`]), marked to be drawn as lines ([`Walk::shape`]) once effects
/// are applied: baking keeps no row for an open path that a stroke paints. `None` when there is none.
fn with_outlines(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, nodes: &[Arc<Node>]) -> Option<Vec<Arc<Node>>> {
    let mut out: Option<Vec<Arc<Node>>> = None;
    for (i, n) in nodes.iter().enumerate() {
        let new = if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            let ap = &n.appearance;
            (ap.lost_colored_fill() && !ap.keeps_outline() && !stroke_draws(doc, brushes, n)).then(|| {
                let mut c = (**n).clone();
                c.appearance.hold_outline();
                c
            })
        } else {
            n.children().and_then(|c| with_outlines(doc, brushes, c)).map(|children| {
                let mut c = (**n).clone();
                if let Some(ch) = c.children_mut() {
                    *ch = children;
                }
                c
            })
        };
        if let Some(new) = new
            && let Some(slot) = out.get_or_insert_with(|| nodes.to_vec()).get_mut(i)
        {
            *slot = Arc::new(new);
        }
    }
    out
}

/// The symbols of `doc` whose art holds geometry effects or placed files that draw past their boxes, and
/// those whose art holds instances of them, as deep as symbols are drawn ([`MAX_NEST`]). `symbols` and
/// `placed` measure the art of `doc`.
fn effect_symbols(doc: &Document, symbols: &SymbolBoxes, placed: &PlacedBoxes) -> HashSet<String> {
    let unmeasured = |art: &Node| vectorcraft_effects::needs_bake(art) || placed.draws_past_box(symbols, art);
    let mut set: HashSet<String> = doc.symbols.iter().filter(|s| unmeasured(&s.art)).map(|s| s.name.clone()).collect();
    for _ in 0..MAX_NEST {
        if set.is_empty() {
            break;
        }
        let holds = |art: &Node| holds_instance_of(art, &set, symbols, placed);
        let more: Vec<String> = doc.symbols.iter().filter(|s| !set.contains(&s.name) && holds(&s.art)).map(|s| s.name.clone()).collect();
        if more.is_empty() {
            break;
        }
        set.extend(more);
    }
    set
}

/// Is `n`, or anything in it, an instance of one of `names`? The art of placed files is looked through
/// with `placed`.
fn holds_instance_of(n: &Node, names: &HashSet<String>, symbols: &SymbolBoxes, placed: &PlacedBoxes) -> bool {
    match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => names.contains(symbol),
        NodeKind::PlacedDocument(p) => placed.shows_instance_of(symbols, p, names),
        _ => n.children().into_iter().flatten().any(|c| holds_instance_of(c, names, symbols, placed)),
    }
}

/// The average of `colors` (black without any).
fn average(colors: impl Iterator<Item = [u8; 3]>) -> [u8; 3] {
    let (sum, n) = colors.fold(([0.0; 3], 0.0), |(a, n), c| ([0, 1, 2].map(|i| a[i] + f64::from(c[i])), n + 1.0));
    sum.map(|v| (v / f64::max(n, 1.0)).round().clamp(0.0, 255.0) as u8)
}

/// The topmost stroke of `n` that paints: visible, with a paint that draws ([`draws_color`]), a
/// weight and some opacity. The art of a scatter, art or pattern brush keeps its own colors under
/// a gradient, so a stroke with one paints under a clear gradient too; `brushes` finds it in `doc`.
fn top_stroke<'n>(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &'n Node) -> Option<&'n StrokeLayer> {
    let has_art = |s: &StrokeLayer| brushes.stroke(doc, s).is_some_and(|b| !b.art().is_empty());
    n.appearance.items.iter().rev().find_map(|i| match i {
        AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() && s.width > 0.0 && s.opacity > 0.0 && (draws_color(&s.paint) || has_art(s)) => {
            Some(s)
        }
        _ => None,
    })
}

/// Whether `n` is type with a character stroke that paints, or a group that holds some, with it and the
/// groups around it shown and not fully transparent.
fn type_stroke(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Text(t) => t.runs.iter().any(|r| r.style.has_stroke() && draws_color(&r.style.stroke)),
        NodeKind::Group { children, clip: false } => children.iter().any(|c| c.visible && c.opacity > 0.0 && type_stroke(c)),
        _ => false,
    }
}

/// The clipping members whose strokes determine their plotting pass.
fn stroked_clip_members(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> HashSet<NodeId> {
    let mut stroked = HashSet::new();
    n.walk(&mut |member| {
        if top_stroke(doc, brushes, member).is_some() || (matches!(member.kind, NodeKind::Text(_)) && type_stroke(member)) {
            stroked.insert(member.id);
        }
    });
    stroked
}

/// Keep fill-only members below the clipped art and stroked members above it, with type frames drawn separately.
fn retain_type_pass(n: &mut Node, stroked_members: &HashSet<NodeId>, above: bool) -> bool {
    match &mut n.kind {
        NodeKind::Text(t) => {
            t.type_path_paint = None;
            stroked_members.contains(&n.id) == above
        }
        NodeKind::Group { children, clip: false } => {
            children.retain_mut(|c| retain_type_pass(Arc::make_mut(c), stroked_members, above));
            !children.is_empty()
        }
        _ => stroked_members.contains(&n.id) == above,
    }
}

/// Whether a member of `n`, at any depth of its groups, has a stroke that paints ([`top_stroke`]),
/// with it and the groups around it shown and not fully transparent.
fn strokes_in_pieces(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> bool {
    n.children().is_some_and(|ch| {
        ch.iter().filter(|c| c.visible && c.opacity > 0.0).any(|c| top_stroke(doc, brushes, c).is_some() || strokes_in_pieces(doc, brushes, c))
    })
}

/// Whether a member of `n`, at any depth of its groups, has a fill that paints ([`top_fill`]),
/// with it and the groups around it shown and not fully transparent.
fn fills_in_pieces(n: &Node) -> bool {
    n.children().is_some_and(|ch| ch.iter().filter(|c| c.visible && c.opacity > 0.0).any(|c| top_fill(c).is_some() || fills_in_pieces(c)))
}

/// The paint of the topmost fill of `n` that paints: visible, with a paint that draws
/// ([`draws_color`]) and some opacity.
fn top_fill(n: &Node) -> Option<&Paint> {
    n.appearance.items.iter().rev().find_map(|i| match i {
        AppearanceItem::Fill(f) if f.visible && f.opacity > 0.0 && draws_color(&f.paint) => Some(&f.paint),
        _ => None,
    })
}

#[cfg(test)]
mod tests;
