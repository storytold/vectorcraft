//! The column and marker designs of a live graph, as its records give them (version 7 specification,
//! appendix A.3): a design is a pattern definition in the setup (§3.4), and the graph's customizations
//! (`%_2 Gt` … `%_GT`) name it for a series with `GD`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, ColumnDesign, ColumnType, Document, FillLayer, Fractions, GraphDesign, GraphKind, GraphSpec, Node, NodeKind, PatternDef, StrokeLayer,
    TileType, ValueAxisSide,
};

use super::{Records, as_drawn, columns_per_series, drawn_items, draws_lines, plain_layers, real};
use crate::{ai_ops, ps};

/// Longest design name, in bytes, that a definition is written under.
const MAX_NAME: usize = 31;

/// Longest string of a pattern layer, in bytes (§3.4).
const MAX_STRING: usize = 65_535;

/// The colors a pattern layer's first string (`@`) takes (§3.4).
const LAYER_COLORS: [&str; 6] = ["g", "G", "k", "K", "x", "X"];

/// Most objects one graph's copies of its designs may come to, and those of a file's graphs together.
const MAX_GRAPH_COPIES: usize = 200_000;
const MAX_FILE_COPIES: usize = 1_000_000;

/// How far past a column's end the last whole copy of a repeating design may reach, and the shortest copy a
/// graph draws, in points.
const COPY_TOLERANCE: f64 = 1e-6;
const MIN_COPY: f64 = 1e-9;

/// The smallest side of a design's frame, in points: a file's coordinates have four decimals.
const MIN_SIDE: f64 = 0.01;

/// How far past its tile a pattern's art may reach, in points: less than the four decimals of a file's coordinates.
const PAST_TILE: f64 = 1e-6;

/// How far two frames of one design may be apart, in points.
const SAME_FRAME: f64 = 0.001;

/// The graph design graph `g` draws the marks of its series `series` with: a column design for a
/// series drawn as columns, a marker design for one drawn as a line or as scattered points.
pub(crate) fn design_of(g: &GraphSpec, series: usize) -> Option<&str> {
    match g.series_kind(series) {
        GraphKind::Column | GraphKind::StackedColumn => g.series_columns.get(series)?.as_ref().map(|c| c.design.as_str()),
        k if draws_lines(k) => g.series_markers.get(series)?.as_deref(),
        _ => None,
    }
}

/// Whether graph `g` draws the marks of its series `series` with a graph design ([`design_of`]).
pub(crate) fn draws_design(g: &GraphSpec, series: usize) -> bool {
    design_of(g, series).is_some()
}

/// A solid paint by the numbers it is written with: its color model and components, its swatch and its tint.
type SolidKey<'a> = (u8, [u32; 4], Option<&'a str>, u32);

/// The [`SolidKey`] of each fill and stroke that paints a path of `n`; `None` for another paint.
fn solid_paints<'a>(n: &'a Node, found: &mut HashSet<Option<SolidKey<'a>>>) {
    n.walk(&mut |p| {
        if !matches!(p.kind, NodeKind::Path { guide: false, clipping: false, .. }) {
            return;
        }
        found.extend(drawn_items(p).map(|item| {
            let Paint::Solid { color, swatch, tint } = item.paint() else { return None };
            let (model, components) = match *color {
                Color::Gray { k } => (0, [k, 0.0, 0.0, 0.0]),
                Color::Rgb { r, g, b } => (1, [r, g, b, 0.0]),
                Color::Cmyk { c, m, y, k } => (2, [c, m, y, k]),
                Color::Lab { l, a, b } => (3, [l, a, b, 0.0]),
            };
            Some((model, components.map(f32::to_bits), swatch.as_deref(), tint.to_bits()))
        }));
    });
}

/// Whether the copies `copies` of the graph design whose art is `design` are drawn in the design's own solid paints
/// alone, so that a paint given to their series hasn't changed them. Which object of the design has which of the paints
/// isn't compared: the graph draws the copies again from the design, and an edit made to one is lost then.
pub(crate) fn copies_in_own_paint<'a>(copies: impl Iterator<Item = &'a Node>, design: &'a Node) -> bool {
    let (mut own, mut drawn) = (HashSet::new(), HashSet::new());
    solid_paints(design, &mut own);
    copies.for_each(|copy| solid_paints(copy, &mut drawn));
    drawn.iter().all(|paint| paint.is_some() && own.contains(paint))
}

/// Whether series `s` of graph `g`, drawn as `children` in `doc`, shows no copy of a graph design in another paint than the
/// design's own ([`copies_in_own_paint`]).
pub(super) fn copies_show_design(doc: &Document, children: &[Arc<Node>], g: &GraphSpec, s: usize) -> bool {
    let Some(name) = design_of(g, s) else { return true };
    let Some(design) = doc.graph_designs.iter().find(|d| d.name == name) else { return false };
    let index = u32::try_from(s).ok();
    let marks = children.iter().find(|c| c.extras().series_index == index).and_then(|c| c.children());
    let copies = marks.into_iter().flatten().filter(|m| matches!(m.kind, NodeKind::Group { .. })).map(|m| &**m);
    copies_in_own_paint(copies, &design.art)
}

/// Whether two frames are one design's.
pub(crate) fn same_frame(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= SAME_FRAME)
}

/// Whether design art `art`, drawn with its guides (a marker) and without them (a column), is drawn
/// around the frame `tile`.
pub(crate) fn framed_by(art: &Node, tile: Rect) -> bool {
    let on = |n: &Node| GraphDesign::frame(n).is_some_and(|f| same_frame(f, tile));
    on(art) && art.without_guides().is_none_or(|shown| on(&shown))
}

/// The scale a graph's columns are measured against, as far as the copies of a repeating design need it.
#[derive(Clone, Copy)]
struct Scale {
    /// The value a column starts at: 0, or the end of the axis' set values nearest to it.
    zero: f64,
    /// The least and the most the axis' highest value is above its lowest one.
    range: (f64, f64),
}

/// A graph's table and scales, for counting the copies of its repeating designs.
struct Scales {
    cells: Vec<Vec<Option<f64>>>,
    /// Whether each series is on the right one of two scales.
    right: Vec<bool>,
    /// The left scale, or the graph's one scale, and the right one.
    scales: [Scale; 2],
}

impl Scales {
    fn new(g: &GraphSpec) -> Self {
        let cells = g.cells();
        let two = g.separate_scales && g.value_axis == ValueAxisSide::Both;
        let mut right = vec![false; cells.first().map_or(0, Vec::len)];
        for s in g.right_series.iter().filter(|_| two) {
            if let Some(r) = right.get_mut(*s) {
                *r = true;
            }
        }
        let scale = |on_right: bool, set: Option<(f64, f64)>| {
            if let Some((lo, hi)) = set.filter(|(lo, hi)| hi > lo && (hi - lo).is_finite()) {
                return Scale { zero: 0.0f64.clamp(lo, hi), range: (hi - lo, hi - lo) };
            }
            // An axis with values from the data holds 0 and the largest value, and goes past the lowest and the
            // highest one, stacked or not, by less than their distance. Values less than 1e-12 apart, 0 among them,
            // have an axis of 1, whose highest value may round up by a step, and so may values too large to add up.
            let (mut largest, mut stacked) = (0.0f64, 0.0f64);
            for row in &cells {
                let values = row.iter().zip(&right).filter(|(_, r)| **r == on_right).filter_map(|(v, _)| v.map(f64::abs));
                let (most, sum) = values.fold((0.0f64, 0.0), |(most, sum), v| (most.max(v), sum + v));
                (largest, stacked) = (largest.max(most), stacked.max(sum));
            }
            let most = stacked * 4.0;
            let range = if !most.is_finite() {
                (0.0, 2.0)
            } else if stacked < 5e-13 {
                // Those above 0 and those below it, stacked, are within 1e-12 of each other.
                (1.0, 2.0)
            } else if largest < 1e-12 {
                // Close enough for an axis of 1, or not, as they are stacked and on which side of 0.
                (largest, 2.0)
            } else {
                (largest, most)
            };
            Scale { zero: 0.0, range }
        };
        let scales = [scale(false, g.axis_min.zip(g.axis_max)), scale(true, g.right_axis_min.zip(g.right_axis_max))];
        Self { cells, right, scales }
    }

    /// The most copies of a repeating design standing for `each` that the columns of series `s` of graph `g` are
    /// filled with. A copy may end up to [`COPY_TOLERANCE`] past its column, and a design whose copies would be
    /// [`MIN_COPY`] or less isn't repeated.
    fn copies(&self, g: &GraphSpec, s: usize, each: f64) -> usize {
        let Scale { zero, range: (least, most) } = self.scales[usize::from(self.right.get(s).copied().unwrap_or(false))];
        if each / least * g.rect.width().max(g.rect.height()) <= MIN_COPY {
            return 0;
        }
        let shortest = each / most * g.rect.width().min(g.rect.height());
        let slack = (COPY_TOLERANCE / shortest.max(MIN_COPY)) as usize;
        let length = |v: f64| match g.series_kind(s) {
            // As long as its value, wherever the axis starts.
            GraphKind::StackedColumn => v.abs(),
            GraphKind::Column => (v - zero).abs(),
            // The series may get either type.
            _ => (v - zero).abs().max(v.abs()),
        };
        let lengths = self.cells.iter().filter_map(|row| row.get(s).copied().flatten()).map(length);
        lengths.filter(|l| *l > 0.0).map(|l| ((l / each).ceil() as usize).saturating_add(slack)).fold(0, usize::saturating_add)
    }
}

/// The objects the graphs of one file may still draw as copies of their designs.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Copies {
    used: usize,
}

impl Copies {
    /// Take the copies graph `g` draws of its designs, `objects` giving the number of objects in the
    /// art of each with the art of its opacity masks ([`Node::count_with_masks`]): one for each value and
    /// legend swatch, two for a sliding design, and for a repeating one also as many as the column holds,
    /// from where it starts on the axis to its value ([`Scales::copies`]). A
    /// design of a type `g` doesn't draw counts too, since changing the graph's type draws it;
    /// one kept for a column past the table doesn't. False, taking none, past a graph's limit or the file's.
    pub(crate) fn take(&mut self, g: &GraphSpec, objects: impl Fn(&str) -> usize) -> bool {
        let points = g.rows.len() + 1;
        let width = g.series_count();
        let mut scales = None;
        let markers = g.series_markers.iter().take(width).flatten().map(|name| (name, points));
        let columns = g.series_columns.iter().take(width).enumerate().filter_map(|(s, c)| {
            let c = c.as_ref()?;
            let copies = match c.column_type {
                ColumnType::Vertical | ColumnType::Uniform => points,
                ColumnType::Sliding => points.saturating_mul(2),
                ColumnType::Repeating => {
                    let scales = scales.get_or_insert_with(|| Scales::new(g));
                    points.saturating_add(scales.copies(g, s, c.each))
                }
            };
            Some((&c.design, copies))
        });
        // A copy is a group of its own, and one cut off holds its clipping path.
        let cost = markers.chain(columns).map(|(name, copies)| objects(name).saturating_add(2).saturating_mul(copies)).fold(0, usize::saturating_add);
        let total = self.used.saturating_add(cost);
        let room = cost <= MAX_GRAPH_COPIES && total <= MAX_FILE_COPIES;
        if room {
            self.used = total;
        }
        room
    }
}

/// An object of a design's art: a guide, or one path of one subpath with a solid fill and a plain
/// line at most.
#[derive(Debug)]
struct Layer<'a> {
    path: &'a PathData,
    rule: FillRule,
    fill: Option<&'a FillLayer>,
    stroke: Option<&'a StrokeLayer>,
    guide: bool,
}

impl Layer<'_> {
    /// Whether it draws something: a fill or a stroke of a path that isn't a guide.
    fn paints(&self) -> bool {
        !self.guide && (self.fill.is_some() || self.stroke.is_some())
    }
}

/// The placement of pattern `def` painted with `xf`, from the space of the pattern its definition gives ([`DesignArt`]):
/// y up from the lower left corner of a tile as high as the definition's four decimals make it.
pub fn pattern_placement(def: &PatternDef, xf: Affine) -> Affine {
    xf * ai_ops::tile_flip((def.tile.height() * 1e4).round() / 1e4)
}

/// The art of a graph design or of a pattern swatch as a pattern definition holds it: the pattern's tile (a design's
/// frame) and the objects, back to front.
#[derive(Debug)]
pub struct DesignArt<'a> {
    tile: Rect,
    layers: Vec<Layer<'a>>,
    objects: usize,
    /// From the art's space to the definition's.
    to_file: Affine,
}

impl<'a> DesignArt<'a> {
    /// `art`, when a definition holds all of it: groups that only group, guides and paths, something
    /// of it painted, drawn around a frame the same with and without its guides.
    fn of(art: &'a Node) -> Option<Self> {
        let mut layers = vec![];
        flatten(art, &mut layers)?;
        layers.iter().any(Layer::paints).then_some(())?;
        let tile = GraphDesign::frame(art).filter(|t| t.width() >= MIN_SIDE && t.height() >= MIN_SIDE)?;
        framed_by(art, tile).then_some(())?;
        let mut members = vec![];
        art.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                members.push(Arc::new(n.clone()));
            }
        });
        // The reader puts more than one object in one group, with the tile as a rectangle behind them
        // when the backmost isn't the frame, as when a group of objects is.
        let objects = match members.len() {
            1 => 1,
            n => n + 1 + usize::from(!framed_by(&Node::group(art.id, members), tile)),
        };
        (objects <= GraphDesign::MAX_NODES).then_some(Self { tile, layers, objects, to_file: Affine::FLIP_Y })
    }

    /// The art of pattern swatch `def`, when a definition holds all of it: groups that only group, guides and paths,
    /// something of it painted and all of that within the tile, whose copies are in plain rows and columns. The lower
    /// left corner of the tile is the origin of the definition's space.
    fn of_pattern(def: &'a PatternDef) -> Option<Self> {
        let tile = def.tile;
        let sides = MIN_SIDE..=crate::import::MAX_AI_ART_COORD;
        (def.tile_type == TileType::Grid && tile.is_finite() && sides.contains(&tile.width()) && sides.contains(&tile.height())).then_some(())?;
        let mut layers = vec![];
        def.art.iter().try_for_each(|n| flatten(n, &mut layers))?;
        layers.iter().any(Layer::paints).then_some(())?;
        let room = tile.inflate(PAST_TILE, PAST_TILE);
        let mut within = true;
        for n in &def.art {
            n.walk(&mut |p| {
                if matches!(p.kind, NodeKind::Path { guide: false, .. }) {
                    within &= p.visual_bounds().is_none_or(|b| b.x0 >= room.x0 && b.y0 >= room.y0 && b.x1 <= room.x1 && b.y1 <= room.y1);
                }
            });
        }
        let objects = layers.len();
        let to_file = Affine::translate((-tile.x0, tile.y1)) * Affine::FLIP_Y;
        within.then_some(Self { tile, layers, objects, to_file })
    }

    /// How many objects the design the reader makes of a definition of it has.
    pub fn objects(&self) -> usize {
        self.objects
    }
}

/// The objects of `n`, back to front, added to `layers`; `None` when it holds one a definition doesn't
/// keep as it is, or more than a design may have.
fn flatten<'a>(n: &'a Node, layers: &mut Vec<Layer<'a>>) -> Option<()> {
    as_drawn(n).then_some(())?;
    match &n.kind {
        NodeKind::Group { children, clip: false } if *n.appearance == Appearance::default() => children.iter().try_for_each(|c| flatten(c, layers)),
        NodeKind::Path { path, rule, guide, clipping: false, .. } => {
            (path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count() == 1).then_some(())?;
            let (fill, stroke) = if *guide { (None, None) } else { plain_layers(n)? };
            stroke.is_none_or(ai_ops::plain_stroke).then_some(())?;
            layers.push(Layer { path, rule: *rule, fill, stroke, guide: *guide });
            (layers.len() <= GraphDesign::MAX_NODES).then_some(())
        }
        _ => None,
    }
}

/// The graph designs of a document being written, and the copies its graphs may still draw of them.
pub struct Designs<'a> {
    doc: &'a Document,
    read: HashMap<String, Option<Arc<DesignArt<'a>>>>,
    /// The pattern swatches read, as [`Self::read`] holds the designs.
    patterns: HashMap<String, Option<Arc<DesignArt<'a>>>>,
    copies: Copies,
}

impl<'a> Designs<'a> {
    /// The designs of `doc`, none of them read yet.
    pub fn new(doc: &'a Document) -> Self {
        Self { doc, read: HashMap::new(), patterns: HashMap::new(), copies: Copies::default() }
    }

    /// The document being written.
    pub(super) fn document(&self) -> &'a Document {
        self.doc
    }

    /// The copies the graphs written so far have taken.
    pub(super) fn copies(&self) -> Copies {
        self.copies
    }

    /// The graph whose records are `records`, the last made, is written as its art: the copies it took
    /// are free again.
    pub fn give_back(&mut self, records: &Records) {
        self.copies = records.copies_before;
    }

    /// The art of design `name`; `None` when the document has no such design, or a definition can't
    /// hold its art or be named after it.
    pub fn art(&mut self, name: &str) -> Option<Arc<DesignArt<'a>>> {
        if let Some(art) = self.read.get(name) {
            return art.clone();
        }
        let named = name.len() <= MAX_NAME && GraphDesign::clean_name(name).as_deref() == Some(name);
        let design = self.doc.graph_designs.iter().find(|d| named && d.name == name);
        let art = design.and_then(|d| DesignArt::of(&d.art)).map(Arc::new);
        self.read.insert(name.to_string(), art.clone());
        art
    }

    /// The art of pattern swatch `name`; `None` when the document has no such pattern, a definition can't hold its art
    /// or be named after it, or a graph design has its name, which its own definition takes.
    pub fn pattern(&mut self, name: &str) -> Option<Arc<DesignArt<'a>>> {
        if let Some(art) = self.patterns.get(name) {
            return art.clone();
        }
        let doc = self.doc;
        let named = name.len() <= MAX_NAME && GraphDesign::clean_name(name).as_deref() == Some(name);
        let free = named && doc.graph_designs.iter().all(|d| d.name != name);
        let art = doc.pattern(name).filter(|_| free).and_then(DesignArt::of_pattern).map(Arc::new);
        self.patterns.insert(name.to_string(), art.clone());
        art
    }

    /// Whether definitions in the version 7 form hold all the pattern paints `patterns` ([`Self::pattern`]), and the
    /// numbers written place them in a file drawn through `to_art`. A flat placement isn't held: the file's own drawing
    /// of the graph would paint the plain color that stands in for the pattern.
    pub(super) fn hold_patterns(&mut self, patterns: &[Paint], to_art: Affine) -> bool {
        patterns.iter().all(|paint| {
            let Paint::Pattern { pattern, xf } = paint else { return false };
            let placed = self.doc.pattern(pattern).is_some_and(|def| ai_ops::written_inverts(to_art * pattern_placement(def, *xf)));
            placed && self.pattern(pattern).is_some()
        })
    }
}

/// Whether the first `width` entries of `list` are one design, set for every column of a table.
fn alike<T: PartialEq>(list: &[Option<T>], width: usize) -> bool {
    list.get(..width).and_then(<[_]>::split_first).is_some_and(|(first, rest)| first.is_some() && rest.iter().all(|other| other == first))
}

/// The design customizations of graph `g`, whose table has `width` columns of values (they go between
/// `%_2 Gt` and `%_GT`): one for each design a series has, and the names of the designs they use, each once; nothing for a graph
/// without designs. A series of a scatter graph takes two columns, and the graph has a design for each
/// column, as it draws one series for each as another type: a design all columns have is set for all
/// series, and one of a column past the series is left out, as is any past the table. `None` when a
/// design can't be written, or the graph's copies of them are past the limits ([`Copies`]).
pub(super) fn customizations(g: &GraphSpec, width: usize, designs: &mut Designs) -> Option<(String, Vec<String>)> {
    let step = columns_per_series(g.kind);
    let series = width.div_ceil(step);
    let every_column = step > 1 && alike(&g.series_columns, width);
    let every_marker = step > 1 && alike(&g.series_markers, width);
    let columns = || g.series_columns.iter().take(series).enumerate().filter_map(|(s, c)| Some((s, c.as_ref()?)));
    let markers = || g.series_markers.iter().take(series).enumerate().filter_map(|(s, m)| Some((s, m.as_ref()?)));
    let mut names: Vec<String> = columns().map(|(_, c)| &c.design).chain(markers().map(|(_, m)| m)).cloned().collect();
    if names.is_empty() {
        return Some((String::new(), names));
    }
    names.sort_unstable();
    names.dedup();
    let mut objects = HashMap::new();
    for name in &names {
        objects.insert(name.as_str(), designs.art(name)?.objects());
    }
    columns().all(|(_, c)| c.each.is_finite() && c.each > 0.0).then_some(())?;
    designs.copies.take(g, |name| objects.get(name).copied().unwrap_or(0)).then_some(())?;
    let mut s = String::new();
    // `Gx`'s target: all series (1) or one (2).
    let sets = |every: bool| if every { (1, 1) } else { (series, 2) };
    let (count, target) = sets(every_column);
    for (i, ColumnDesign { design, column_type, each, fractions }) in columns().take(count) {
        let ty = match column_type {
            ColumnType::Vertical => 6,
            ColumnType::Uniform => 7,
            ColumnType::Repeating => 8,
            ColumnType::Sliding => 9,
        };
        let partial = match fractions {
            Fractions::Chop => 16,
            Fractions::Scale => 17,
        };
        let name = ps::bytes(design.as_bytes());
        let _ = writeln!(s, "%_{} Gl\n%_{name} {ty} {partial} 0 GD\n%_{} Ge\n%_{target} 2 Gx\n%_GX", i * step, real(*each));
    }
    let (count, target) = sets(every_marker);
    for (i, name) in markers().take(count) {
        let _ = writeln!(s, "%_{} Gl\n%_{} 6 16 0 GD\n%_{target} 3 Gx\n%_GX", i * step, ps::bytes(name.as_bytes()));
    }
    Some((s, names))
}

/// The definition of design or pattern swatch `name`, whose art is `art`: `%AI3_BeginPattern: (name)`, `(name) llx lly urx
/// ury [` (the frame, y up), for each object `(colors) @` and `(path) &`, back to front, then `] E` and
/// `%AI3_EndPattern`. `color` gives the operators that set the fill (`false`) or stroke (`true`) to a
/// paint; those a layer's colors don't take go with its path. `editing`: guides are written as in the
/// editing data ([`ai_ops::guide`]). `None` when an object is longer than a string may be.
pub fn definition(name: &str, art: &DesignArt, editing: bool, mut color: impl FnMut(&Paint, bool) -> String) -> Option<String> {
    let name = ps::bytes(name.as_bytes());
    let mut s = format!("%AI3_BeginPattern: {name}\n{name} ");
    let tile = art.to_file.transform_rect_bbox(art.tile);
    ps::push_nums(&mut s, &[tile.x0, tile.y0, tile.x1, tile.y1]);
    s.push_str("[\n");
    for l in &art.layers {
        let (mut colors, mut path) = (String::new(), String::new());
        let _ = writeln!(colors, "{} O\n{} R", u8::from(l.fill.is_some_and(|f| f.overprint)), u8::from(l.stroke.is_some_and(|s| s.overprint)));
        for (paint, stroke) in [(l.fill.map(|f| &f.paint), false), (l.stroke.map(|s| &s.paint), true)] {
            let Some(paint) = paint else { continue };
            let set = color(paint, stroke);
            if set.lines().count() == 1 && set.split_whitespace().next_back().is_some_and(|op| LAYER_COLORS.contains(&op)) {
                colors.push_str(&set);
            } else {
                colors.push_str(if stroke { "0 G\n" } else { "0 g\n" });
                path.push_str(&set);
            }
        }
        if l.guide {
            ai_ops::guide(&mut path, art.to_file, l.path, editing);
        } else {
            path.push_str(if l.rule == FillRule::EvenOdd { "1 XR\n" } else { "0 XR\n" });
            if let Some(st) = l.stroke {
                ai_ops::line_style(&mut path, st);
            }
            let op = match (l.fill.is_some(), l.stroke.is_some()) {
                (true, true) => ("b", "B"),
                (true, false) => ("f", "F"),
                (false, true) => ("s", "S"),
                (false, false) => ("n", "N"),
            };
            for sp in l.path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()) {
                ai_ops::subpath(&mut path, art.to_file, sp);
                let _ = writeln!(path, "{}", if sp.closed { op.0 } else { op.1 });
            }
        }
        (colors.len() <= MAX_STRING && path.len() <= MAX_STRING).then_some(())?;
        let _ = writeln!(s, "{} @\n{} &", ps::bytes(colors.as_bytes()), ps::bytes(path.as_bytes()));
    }
    s.push_str("] E\n%AI3_EndPattern\n");
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A column graph of one series of `values`, drawn with a design of type `column_type` whose copies
    /// each stand for 1.
    fn graph(column_type: ColumnType, values: &[f64]) -> GraphSpec {
        GraphSpec {
            rows: values.iter().map(|v| vec![*v]).collect(),
            series_columns: vec![Some(ColumnDesign { design: "Star".into(), column_type, each: 1.0, fractions: Fractions::Chop })],
            ..GraphSpec::default()
        }
    }

    /// A graph's copies are counted by their objects: one copy for each value and the legend swatch, two
    /// when sliding, and for a repeating design also as many as each value holds, whatever its sign. Designs kept
    /// for series past the table draw none.
    #[test]
    fn copies_are_counted_by_design_type() {
        let star = || Some("Star".to_string());
        let marked = GraphSpec { series_markers: vec![star()], ..graph(ColumnType::Vertical, &[1.0, 2.0]) };
        let mut past = GraphSpec { series_markers: vec![star(), star()], ..marked.clone() };
        past.series_columns.push(past.series_columns[0].clone());
        for (g, want) in [
            (graph(ColumnType::Vertical, &[1.0, 2.0]), 3),
            (graph(ColumnType::Uniform, &[1.0, 2.0]), 3),
            (graph(ColumnType::Sliding, &[1.0, 2.0]), 6),
            (graph(ColumnType::Repeating, &[2.5, -4.0]), 3 + 3 + 4),
            (marked, 6),
            (past, 6),
        ] {
            let mut copies = Copies::default();
            assert!(copies.take(&g, |_| 8), "{:?}", g.series_columns);
            assert_eq!(copies.used, want * 10, "{:?}", g.series_columns);
        }
    }

    /// A column starts at the end of its axis' set values nearest to 0, so copies of a repeating design fill
    /// it from there; blank cells draw none, and a stacked column is as long as its value. On an axis of values
    /// far apart, the copies within the end's tolerance count too, and copies too short to draw don't. Only the
    /// values on a series' own scale count for that.
    #[test]
    fn copies_of_a_repeating_design_fill_the_drawn_column() {
        let set = |g: GraphSpec| GraphSpec { axis_min: Some(10_000.0), axis_max: Some(20_000.0), ticks: 1, ..g };
        let past = |kind| GraphSpec { kind, ..set(graph(ColumnType::Repeating, &[10_005.0])) };
        let one = graph(ColumnType::Repeating, &[1.0]);
        let mut blank = set(graph(ColumnType::Repeating, &[1.0, 0.0]));
        blank.set_cells(vec![vec![Some(1.0)], vec![None]]);
        let right = GraphSpec {
            value_axis: ValueAxisSide::Both,
            separate_scales: true,
            right_series: vec![0],
            right_axis_min: Some(-300.0),
            right_axis_max: Some(-100.0),
            ..set(one.clone())
        };
        let beside = |v: f64| GraphSpec { rows: vec![vec![1.0, v]], ..one.clone() };
        let own_scale = GraphSpec { value_axis: ValueAxisSide::Both, separate_scales: true, right_series: vec![1], ..beside(1e10) };
        // Eight copies, of values far below 1.
        let mut small = graph(ColumnType::Repeating, &[f64::powi(2.0, -30)]);
        small.series_columns[0].as_mut().unwrap().each = f64::powi(2.0, -33);
        // Copies that stand for an eighth of each value.
        let eighths = |values: &[f64]| {
            let mut g = graph(ColumnType::Repeating, values);
            g.series_columns[0].as_mut().unwrap().each = values[0] / 8.0;
            g
        };
        let tiny = f64::powi(2.0, -40);
        for (what, g, want) in [
            ("values from the data", one.clone(), 2 + 1),
            ("set values above 0", set(one.clone()), 2 + 9_999),
            ("a value past the lowest set one", past(GraphKind::Column), 2 + 5),
            ("a stacked column", past(GraphKind::StackedColumn), 2 + 10_005),
            ("a line, which may become a stacked column", past(GraphKind::Line), 2 + 10_005),
            ("a blank cell", blank, 3 + 9_999),
            ("the right scale's set values", right, 2 + 101),
            ("beside a value of 1e10", beside(1e10), 2 + 1 + 266),
            ("beside a value of 1e10 on the other scale", own_scale, 2 + 1),
            ("beside a value of 1e13, too short to repeat", beside(1e13), 2),
            ("values far below 1", small, 2 + 8),
            ("values about 0 on an axis of 1, too short to repeat", eighths(&[1e-15, 1e-15]), 3),
            // 1.8e-12 apart, too far for an axis of 1: each column has its eight copies, and the most a column may
            // have within its end's tolerance.
            ("values about 0 on both sides of it", eighths(&[tiny, -tiny]), 3 + 2 * (8 + 999)),
        ] {
            let mut copies = Copies::default();
            assert!(copies.take(&g, |_| 8), "{what}");
            assert_eq!(copies.used, want * 10, "{what}");
        }
        assert!(!Copies::default().take(&set(graph(ColumnType::Repeating, &[1.0])), |_| 100), "9,999 copies of 102 objects");
    }

    /// A graph past its own limit takes nothing, and neither does one past what the file has left.
    #[test]
    fn copies_past_a_limit_take_nothing() {
        let mut copies = Copies::default();
        let at = |objects: usize| graph(ColumnType::Repeating, &[(objects / 10 - 2) as f64]);
        assert!(!copies.take(&at(MAX_GRAPH_COPIES + 10), |_| 8));
        assert!(!copies.take(&graph(ColumnType::Repeating, &[f64::INFINITY]), |_| 8));
        assert!(!copies.take(&graph(ColumnType::Vertical, &[1.0]), |_| usize::MAX));
        assert_eq!(copies.used, 0);
        for taken in 1..=5 {
            assert!(copies.take(&at(MAX_GRAPH_COPIES), |_| 8));
            assert_eq!(copies.used, taken * MAX_GRAPH_COPIES);
        }
        assert!(!copies.take(&graph(ColumnType::Vertical, &[1.0]), |_| 8), "the file's limit is reached");
        assert_eq!(copies.used, MAX_FILE_COPIES);
    }
}
