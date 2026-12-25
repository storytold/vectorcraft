//! The column and marker designs of a live graph, as its records give them (version 7 specification,
//! appendix A.3): a design is a pattern definition in the setup (§3.4), and the graph's customizations
//! (`%_2 Gt` … `%_GT`) name it for a series with `GD`.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect};
use vectorcraft_color::Paint;
use vectorcraft_doc::{
    Appearance, ColumnDesign, ColumnType, Document, FillLayer, Fractions, GraphDesign, GraphKind, GraphSpec, Node, NodeKind, StrokeLayer,
};

use super::{Records, as_drawn, columns_per_series, draws_lines, plain_layers, real};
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

/// The smallest side of a design's frame, in points: a file's coordinates have four decimals.
const MIN_SIDE: f64 = 0.01;

/// How far two frames of one design may be apart, in points.
const SAME_FRAME: f64 = 0.001;

/// Whether graph `g` draws the marks of its series `series` with a graph design: a column design for a
/// series drawn as columns, a marker design for one drawn as a line or as scattered points.
pub(crate) fn draws_design(g: &GraphSpec, series: usize) -> bool {
    match g.series_kind(series) {
        GraphKind::Column | GraphKind::StackedColumn => g.series_columns.get(series).is_some_and(Option::is_some),
        k => draws_lines(k) && g.series_markers.get(series).is_some_and(Option::is_some),
    }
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

/// The objects the graphs of one file may still draw as copies of their designs.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Copies {
    used: usize,
}

impl Copies {
    /// Take the copies graph `g` draws of its designs, `objects` giving the number of objects in the
    /// art of each with the art of its opacity masks ([`Node::count_with_masks`]): one for each value and
    /// legend swatch, two for a sliding design, and for a repeating one as many as the value holds. A
    /// design of a type `g` doesn't draw counts too, since changing the graph's type draws it;
    /// one kept for a column past the table doesn't. False, taking none, past a graph's limit or the file's.
    pub(crate) fn take(&mut self, g: &GraphSpec, objects: impl Fn(&str) -> usize) -> bool {
        let points = g.rows.len() + 1;
        let width = g.series_count();
        let markers = g.series_markers.iter().take(width).flatten().map(|name| (name, points));
        let columns = g.series_columns.iter().take(width).enumerate().filter_map(|(s, c)| {
            let c = c.as_ref()?;
            let copies = match c.column_type {
                ColumnType::Vertical | ColumnType::Uniform => points,
                ColumnType::Sliding => points.saturating_mul(2),
                ColumnType::Repeating => {
                    g.rows.iter().filter_map(|row| row.get(s)).map(|v| (v.abs() / c.each).ceil() as usize).fold(points, usize::saturating_add)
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

/// A graph design's art as a pattern definition holds it: its frame, the pattern's tile, and its
/// objects, back to front.
#[derive(Debug)]
pub(crate) struct DesignArt<'a> {
    tile: Rect,
    layers: Vec<Layer<'a>>,
    objects: usize,
}

impl<'a> DesignArt<'a> {
    /// `art`, when a definition holds all of it: groups that only group, guides and paths, something
    /// of it painted, drawn around a frame the same with and without its guides.
    fn of(art: &'a Node) -> Option<Self> {
        let mut layers = vec![];
        flatten(art, &mut layers)?;
        layers.iter().any(|l: &Layer| !l.guide && (l.fill.is_some() || l.stroke.is_some())).then_some(())?;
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
        (objects <= GraphDesign::MAX_NODES).then_some(Self { tile, layers, objects })
    }

    /// How many objects the design the reader makes of a definition of it has.
    pub(crate) fn objects(&self) -> usize {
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
pub(crate) struct Designs<'a> {
    doc: &'a Document,
    read: HashMap<String, Option<Arc<DesignArt<'a>>>>,
    copies: Copies,
}

impl<'a> Designs<'a> {
    pub(crate) fn new(doc: &'a Document) -> Self {
        Self { doc, read: HashMap::new(), copies: Copies::default() }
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
    pub(crate) fn give_back(&mut self, records: &Records) {
        self.copies = records.copies_before;
    }

    /// The art of design `name`; `None` when the document has no such design, or a definition can't
    /// hold its art or be named after it.
    pub(crate) fn art(&mut self, name: &str) -> Option<Arc<DesignArt<'a>>> {
        if let Some(art) = self.read.get(name) {
            return art.clone();
        }
        let named = name.len() <= MAX_NAME && GraphDesign::clean_name(name).as_deref() == Some(name);
        let design = self.doc.graph_designs.iter().find(|d| named && d.name == name);
        let art = design.and_then(|d| DesignArt::of(&d.art)).map(Arc::new);
        self.read.insert(name.to_string(), art.clone());
        art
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

/// The definition of design `name`, whose art is `art`: `%AI3_BeginPattern: (name)`, `(name) llx lly urx
/// ury [` (the frame, y up), for each object `(colors) @` and `(path) &`, back to front, then `] E` and
/// `%AI3_EndPattern`. `color` gives the operators that set the fill (`false`) or stroke (`true`) to a
/// paint; those a layer's colors don't take go with its path. `editing`: guides are written as in the
/// editing data ([`ai_ops::guide`]). `None` when an object is longer than a string may be.
pub(crate) fn definition(name: &str, art: &DesignArt, editing: bool, mut color: impl FnMut(&Paint, bool) -> String) -> Option<String> {
    let name = ps::bytes(name.as_bytes());
    let mut s = format!("%AI3_BeginPattern: {name}\n{name} ");
    let tile = Affine::FLIP_Y.transform_rect_bbox(art.tile);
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
            ai_ops::guide(&mut path, Affine::FLIP_Y, l.path, editing);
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
                ai_ops::subpath(&mut path, Affine::FLIP_Y, sp);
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
