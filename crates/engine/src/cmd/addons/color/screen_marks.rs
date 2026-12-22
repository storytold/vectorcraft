//! Create Screen Print Marks (`addon.color.screenMarks`; Object › Plug-ins › Color Effects ›
//! Create Screen Print Marks…): registration targets at chosen corners and side centers of an
//! artboard, in [Registration] or a spot ink, with optional lines that list the document's spot
//! inks (each name in its own ink) and give the file name with the date and time. The marks are
//! document art, one group per artboard on a locked "Screen Print Marks" layer at the bottom of the
//! stack, so they print and export with the rest. Running it again replaces that artboard's marks,
//! in one undo step, and makes none when the marks would come out the same.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_doc::{Appearance, CharStyle, Document, LAYER_COLORS, LayerColor, Node, NodeId, NodeKind, TextObject, TextRun};

use super::super::super::{CommandSpec, bad, clock_date, cmd, date_param, has_doc, index_opt, switch_or, text_param};
use crate::{DocState, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.color.screenMarks",
        "Create Screen Print Marks",
        ["Object", "Plug-ins", "Color Effects"],
        None,
        "{positions?: [topLeft|top|topRight|left|right|bottomLeft|bottom|bottomRight…] (each at most once; default: [top, bottom, left, right]; [] draws no targets), size?: target width in pt 4..1000 (36), weight?: stroke weight in pt 0.1..20 (1), inset?: pt from the artboard's edge to the target's outer edge -1000..1000 (18; below 0 the targets sit outside the artboard), ink?: \"[Registration]\" (default) or a spot swatch's name (the targets and the file line), inks?: false (a line naming the document's spot inks, each name in its own ink; tints and [Registration] left out), info?: false (a line with the file name, or the title of a document never saved, and the date and time in UTC), time?: Unix seconds (default: now; null, or no clock as on the web: no date), textSize?: pt 4..72 (9), textPlace?: \"top\"|\"bottom\" (default), textAlign?: \"left\" (default)|\"right\" (the lines start past a target ticked in that corner, and move in past the top or bottom target they would cross; they stay where they are when moving would cross another target or leave the artboard), artboard?: index (default: the active artboard), activeArtboard?: index (the active artboard the journal records for a replay; used when artboard is left out; omitted from recorded actions), allArtboards?: false; null is refused except for time} draw registration targets (a circle half the target's width with a cross through it, stroked) inside each artboard, and the lines asked for, as one group per artboard on the layer \"Screen Print Marks\", which is made locked at the bottom of the stack when there is none; running it again replaces that artboard's group. Another artboard's group lying on a copied artboard goes with its own artboard. One undo step, none when the marks come out the same; the selection is kept. Marks that reach past the document's coordinate limit (4,000,000 pt on a standard canvas, 1,000,000,000 pt on an infinite canvas) are refused → {changed, layer, ids: [group id…], inks: [spot ink name…]}",
        has_doc,
        screen_marks
    )]
}

/// The command.
pub const COMMAND: &str = "addon.color.screenMarks";

/// Where a target can go, in the order the command draws them.
pub const POSITIONS: [&str; 8] = ["topLeft", "top", "topRight", "left", "right", "bottomLeft", "bottom", "bottomRight"];
/// The targets drawn when `positions` is left out.
pub const DEFAULT_POSITIONS: [&str; 4] = ["top", "bottom", "left", "right"];
/// The name of the layer the marks go on, and of each artboard's group.
pub const LAYER_NAME: &str = "Screen Print Marks";
/// The object data key that marks the layer (`layer`) and each artboard's group (the artboard's id).
pub const KEY: &str = "vc-screen-print-marks";
/// Most spot inks one line names.
const MAX_INKS: usize = 256;

fn number(p: &Value, key: &str, default: f64, range: std::ops::RangeInclusive<f64>) -> Result<f64> {
    match p.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite() && range.contains(n))
            .ok_or_else(|| bad(COMMAND, format!("`{key}` must be a number {}..{}", range.start(), range.end()))),
    }
}

/// One of `options` for `key`, else `default`.
fn choice(p: &Value, key: &str, options: [&'static str; 2], default: &'static str) -> Result<&'static str> {
    match text_param(p, key, COMMAND)? {
        None => Ok(default),
        Some(v) => options.into_iter().find(|o| *o == v).ok_or_else(|| bad(COMMAND, format!("`{key}` must be {} or {}", options[0], options[1]))),
    }
}

/// The target positions `p` asks for, in [`POSITIONS`] order.
fn positions(p: &Value) -> Result<Vec<&'static str>> {
    let asked: Vec<&str> = match p.get("positions") {
        None => return Ok(POSITIONS.into_iter().filter(|w| DEFAULT_POSITIONS.contains(w)).collect()),
        Some(Value::Array(a)) => {
            a.iter().map(|v| v.as_str().ok_or_else(|| bad(COMMAND, "`positions` must be a list of position names"))).collect::<Result<_>>()?
        }
        Some(_) => return Err(bad(COMMAND, "`positions` must be a list of position names")),
    };
    for (i, w) in asked.iter().enumerate() {
        if !POSITIONS.contains(w) {
            return Err(bad(COMMAND, format!("`{w}` is not a position: give {}", POSITIONS.join(", "))));
        }
        if asked[..i].contains(w) {
            return Err(bad(COMMAND, format!("`positions` names `{w}` twice")));
        }
    }
    Ok(POSITIONS.into_iter().filter(|w| asked.contains(w)).collect())
}

/// The paint of ink `name`: [Registration], or a spot swatch linked to it.
fn ink_paint(doc: &Document, name: &str) -> Result<Paint> {
    if name == REGISTRATION {
        return Ok(Paint::registration());
    }
    let w = doc.swatch(name).ok_or_else(|| bad(COMMAND, format!("no swatch named `{name}`")))?;
    if !w.spot || w.tint_of().is_some() || w.paint.color().is_none() {
        return Err(bad(COMMAND, format!("`{name}` is not a spot color swatch: give [Registration] or a spot swatch")));
    }
    super::super::super::paint::swatch_solid(doc, name, None).map_err(|e| bad(COMMAND, e))
}

/// The document's spot inks in panel order, each with the paint that links to it: spot color
/// swatches that are not tints, [Registration] left out.
fn spot_inks(doc: &Document) -> Vec<(String, Paint)> {
    doc.swatches_iter()
        .filter(|w| w.spot && w.name != REGISTRATION && w.tint_of().is_none() && w.paint.color().is_some())
        .map(|w| (w.name.clone(), super::super::super::paint::swatch_solid(doc, &w.name, None).unwrap_or_else(|_| w.paint.clone())))
        .collect()
}

/// The index of the view's active artboard: when the document no longer has it, the one the
/// document opened on, else the first.
fn active_artboard(st: &DocState) -> Option<usize> {
    let d = &st.doc;
    let at = |id: Option<u32>| id.and_then(|id| d.artboards.iter().position(|a| a.id == id));
    at(st.active_artboard).or_else(|| at(d.opened_artboard)).or((!d.artboards.is_empty()).then_some(0))
}

/// The settings every artboard's marks are drawn with.
struct Marks {
    positions: Vec<&'static str>,
    size: f64,
    weight: f64,
    inset: f64,
    ink: Paint,
    /// The lines of type, top to bottom: each a list of (text, fill) runs.
    lines: Vec<Vec<(String, Paint)>>,
    style: CharStyle,
    system_layout: bool,
    top: bool,
    left: bool,
}

impl Marks {
    /// The center of the target at `position` on artboard `r`.
    fn center(&self, r: Rect, position: &str) -> Point {
        let near = self.inset + self.size / 2.0;
        let x = if position.ends_with("Left") || position == "left" {
            r.x0 + near
        } else if position.ends_with("Right") || position == "right" {
            r.x1 - near
        } else {
            r.center().x
        };
        let y = if position.starts_with("top") {
            r.y0 + near
        } else if position.starts_with("bottom") {
            r.y1 - near
        } else {
            r.center().y
        };
        Point::new(x, y)
    }

    /// The target at `c`: a circle half the target's width and a cross the target's width, stroked.
    fn target(&self, c: Point, alloc: &mut dyn FnMut() -> NodeId) -> Node {
        let ap = Appearance::basic(Paint::None, self.ink.clone(), self.weight);
        let (half, ring) = (self.size / 2.0, self.size / 4.0);
        let paths = [
            shapes::ellipse(Rect::new(c.x - ring, c.y - ring, c.x + ring, c.y + ring)),
            shapes::line(Point::new(c.x - half, c.y), Point::new(c.x + half, c.y)),
            shapes::line(Point::new(c.x, c.y - half), Point::new(c.x, c.y + half)),
        ];
        let children = paths.into_iter().map(|path| Arc::new(Node::path(alloc(), path, ap.clone()))).collect();
        let mut g = Node::group(alloc(), children);
        g.name = Some("Registration Target".into());
        g
    }

    /// A point type line of `runs` placed with its box's top-left (or top-right) corner at `at`, or
    /// its bottom corner there when `from_bottom`, with its box.
    fn line(&self, runs: &[(String, Paint)], at: Point, from_bottom: bool) -> (TextObject, Rect) {
        let runs: Vec<TextRun> = runs
            .iter()
            .map(|(text, fill)| {
                let mut style = self.style.clone();
                style.fill = fill.clone();
                style.stroke = Paint::None;
                TextRun::new(text.clone(), style)
            })
            .collect();
        let mut t = TextObject::point(Point::ZERO, "", self.style.clone());
        t.runs = runs;
        t.para = super::super::super::create::new_type_para();
        t.system_layout = self.system_layout;
        super::super::super::typecmd::refresh_bounds(&mut t);
        let b = t.cached_bounds.unwrap_or(Rect::new(0.0, -self.style.size * 0.8, 0.0, self.style.size * 0.2));
        let dx = if self.left { at.x - b.x0 } else { at.x - b.x1 };
        let dy = if from_bottom { at.y - b.y1 } else { at.y - b.y0 };
        t.xf = Affine::translate((dx, dy));
        (t, Rect::new(b.x0 + dx, b.y0 + dy, b.x1 + dx, b.y1 + dy))
    }

    /// The lines placed in a column from `y`, at `x`: down from `y` at the top, up
    /// from it at the bottom. Each with its box.
    fn column(&self, x: f64, mut y: f64) -> Vec<(TextObject, Rect)> {
        let gap = self.style.size * 0.25;
        let mut placed = Vec::with_capacity(self.lines.len());
        if self.top {
            for runs in &self.lines {
                let (t, b) = self.line(runs, Point::new(x, y), false);
                y += b.height() + gap;
                placed.push((t, b));
            }
        } else {
            for runs in self.lines.iter().rev() {
                let (t, b) = self.line(runs, Point::new(x, y), true);
                y -= b.height() + gap;
                placed.insert(0, (t, b));
            }
        }
        placed
    }

    /// The marks of artboard `r` (id `board`) as one group, with ids from `alloc` (the group's last).
    fn group(&self, r: Rect, board: u32, alloc: &mut dyn FnMut() -> NodeId) -> Node {
        let mut children: Vec<Arc<Node>> = self.positions.iter().map(|w| Arc::new(self.target(self.center(r, w), alloc))).collect();
        if !self.lines.is_empty() {
            // The lines start past a target in the corner they start from.
            let corner = match (self.top, self.left) {
                (true, true) => "topLeft",
                (true, false) => "topRight",
                (false, true) => "bottomLeft",
                (false, false) => "bottomRight",
            };
            let skip = if self.positions.contains(&corner) { self.size + self.style.size } else { 0.0 };
            let x = if self.left { r.x0 + self.inset + skip } else { r.x1 - self.inset - skip };
            let (edge, sign) = if self.top { (r.y0, 1.0) } else { (r.y1, -1.0) };
            let mut placed = self.column(x, edge + sign * self.inset);
            // Lines that would cross the center target on their side move in past it, unless they
            // would then cross another target or leave the artboard.
            let side = if self.top { "top" } else { "bottom" };
            // A target's paint: its two bars and the box of its ring, each with half the stroke weight.
            let (half, ring, w2) = (self.size / 2.0, self.size / 4.0 + self.weight / 2.0, self.weight / 2.0);
            let crosses = |placed: &[(TextObject, Rect)], w: &str| {
                let c = self.center(r, w);
                let paint = [
                    Rect::new(c.x - half - w2, c.y - w2, c.x + half + w2, c.y + w2),
                    Rect::new(c.x - w2, c.y - half - w2, c.x + w2, c.y + half + w2),
                    Rect::new(c.x - ring, c.y - ring, c.x + ring, c.y + ring),
                ];
                placed.iter().any(|(_, b)| paint.iter().any(|p| b.x0 < p.x1 && b.x1 > p.x0 && b.y0 < p.y1 && b.y1 > p.y0))
            };
            if self.positions.contains(&side) && crosses(&placed, side) {
                let moved = self.column(x, edge + sign * (self.inset + self.size + self.weight / 2.0 + self.style.size * 0.25));
                if moved.iter().all(|(_, b)| b.y0 >= r.y0 && b.y1 <= r.y1) && !self.positions.iter().any(|w| crosses(&moved, w)) {
                    placed = moved;
                }
            }
            children.extend(placed.into_iter().map(|(t, _)| Arc::new(Node::new(alloc(), NodeKind::Text(Box::new(t))))));
        }
        let mut g = Node::group(alloc(), children);
        g.name = Some(LAYER_NAME.into());
        g.edit_attrs(|a| a.data.push((KEY.into(), board.to_string())));
        g
    }
}

/// The marks layer: the top-level layer whose data says so.
fn marks_layer(doc: &Document) -> Option<&Arc<Node>> {
    doc.layers.iter().find(|l| tag(l) == Some("layer"))
}

/// What `n`'s data holds under [`KEY`].
fn tag(n: &Node) -> Option<&str> {
    n.extras().attrs.as_deref()?.data.iter().find(|(k, _)| k == KEY).map(|(_, v)| v.as_str())
}

/// The id of the artboard marks group `n` belongs to, from its data.
fn owner(n: &Node) -> Option<u32> {
    tag(n)?.parse().ok()
}

/// Each marks group on the marks layer of `d`, with the id of the artboard it belongs to.
pub(crate) fn managed_owners(d: &Document) -> std::collections::HashMap<NodeId, u32> {
    d.screen_print_marks_owners()
}

/// The id of the marks layer of `d`, when it has one.
pub(crate) fn layer_id(d: &Document) -> Option<NodeId> {
    marks_layer(d).map(|l| l.id)
}

/// Is `n` the marks group of one of the artboards with ids `boards`?
pub(crate) fn owned_by(n: &Node, boards: &[u32]) -> bool {
    owner(n).is_some_and(|o| boards.contains(&o))
}

/// Each marks group on the marks layer of `d` that goes with an artboard copy, in paint order,
/// with the id of the artboard it belongs to. Locked and hidden ones, and all of them while the
/// marks layer is locked or hidden, only with `locked_and_hidden`.
pub(crate) fn copied_owners(d: &Document, locked_and_hidden: bool) -> Vec<(NodeId, u32)> {
    let layer = marks_layer(d).filter(|l| l.rides_with_artboard(locked_and_hidden));
    let kids = layer.and_then(|l| l.children()).into_iter().flatten();
    kids.filter(|k| k.rides_with_artboard(locked_and_hidden)).filter_map(|k| Some((k.id, owner(k)?))).collect()
}

/// Make copy `n` of an artboard's marks group belong to the artboard copied with it: its data
/// names artboard `from`, and from now on names `to`. Duplicate Artboards, Alt-drag and paste call
/// it on each copy they make. → whether `n` was such a group.
pub(crate) fn retag(n: &mut Node, from: u32, to: u32) -> bool {
    if owner(n) != Some(from) {
        return false;
    }
    let (from, to) = (from.to_string(), to.to_string());
    n.edit_attrs(|a| {
        for (k, v) in a.data.iter_mut() {
            if k == KEY && *v == from {
                v.clone_from(&to);
            }
        }
    });
    true
}

/// Make the marks groups of the deleted artboards with ids `gone` ordinary art: a file opened
/// again can give a new artboard one of those ids, and its marks are drawn afresh.
pub(crate) fn release(d: &mut Document, gone: &std::collections::HashSet<u32>) {
    // Groups moved off the marks layer keep their tag and count too.
    let mut groups: Vec<NodeId> = vec![];
    for l in &d.layers {
        l.walk(&mut |n: &Node| {
            if owner(n).is_some_and(|o| gone.contains(&o)) {
                groups.push(n.id);
            }
        });
    }
    for id in groups {
        if let Some(n) = d.node_mut(id) {
            n.edit_attrs(|a| a.data.retain(|(k, _)| k != KEY));
        }
    }
}

/// Make top-level layer `layer`, which a paste made for a marks group it copied with an artboard,
/// the marks layer, when the document has none.
pub(crate) fn adopt_layer(d: &mut Document, layer: NodeId) {
    if marks_layer(d).is_some() || !d.layers.iter().any(|l| l.id == layer) {
        return;
    }
    if let Some(l) = d.node_mut(layer) {
        l.edit_attrs(|a| a.data.push((KEY.into(), "layer".into())));
    }
}

/// `n` with every object's id 0: marks drawn again compare equal to marks drawn the same way.
fn without_ids(n: &Node) -> Node {
    let mut n = n.clone();
    n.id = NodeId(0);
    if let Some(children) = n.children_mut() {
        for c in children.iter_mut() {
            *c = Arc::new(without_ids(c));
        }
    }
    n
}

fn screen_marks(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = COMMAND;
    let positions = positions(p)?;
    let size = number(p, "size", 36.0, 4.0..=1000.0)?;
    let weight = number(p, "weight", 1.0, 0.1..=20.0)?;
    let inset = number(p, "inset", 18.0, -1000.0..=1000.0)?;
    let text_size = number(p, "textSize", 9.0, 4.0..=72.0)?;
    let top = choice(p, "textPlace", ["top", "bottom"], "bottom")? == "top";
    let left = choice(p, "textAlign", ["left", "right"], "left")? == "left";
    let want_inks = switch_or(p, "inks", false, C)?;
    let want_info = switch_or(p, "info", false, C)?;
    let all = switch_or(p, "allArtboards", false, C)?;
    let given_time = date_param(p, "time", C)?;
    let ink_name = text_param(p, "ink", C)?.unwrap_or(REGISTRATION).to_string();
    // Defaults are for values left out; only `time` takes null (no date).
    if let Some((key, _)) = p.as_object().and_then(|o| o.iter().find(|(k, v)| v.is_null() && *k != "time")) {
        return Err(bad(C, format!("`{key}` must not be null: leave it out for the default")));
    }
    let artboard = index_opt(p, "artboard", C)?;
    if all && artboard.is_some() {
        return Err(bad(C, "give `artboard` or `allArtboards`, not both"));
    }
    // The active artboard, noted in the journal (`activeArtboard`) so a replay marks the same one;
    // recorded actions leave it out and use the active artboard when played.
    let recorded = index_opt(p, "activeArtboard", C)?;
    let artboard = match artboard {
        None if !all => {
            let i = match recorded {
                Some(i) => Some(i),
                None => active_artboard(s.doc()?),
            };
            if let Some(i) = i {
                s.note_journal("activeArtboard", json!(i));
            }
            i
        }
        given => given,
    };
    let st = s.doc()?;
    let doc = &st.doc;
    if doc.artboards.is_empty() {
        return Err(bad(C, "the document has no artboards"));
    }
    let boards: Vec<(Rect, u32)> = if all {
        doc.artboards.iter().map(|a| (a.rect, a.id)).collect()
    } else {
        let i = artboard.unwrap_or(0);
        let a = doc.artboards.get(i).ok_or_else(|| bad(C, format!("there is no artboard {i}")))?;
        vec![(a.rect, a.id)]
    };
    let ink = ink_paint(doc, &ink_name)?;
    let inks = if want_inks { spot_inks(doc) } else { vec![] };
    if inks.len() > MAX_INKS {
        return Err(bad(C, format!("a line names at most {MAX_INKS} spot inks")));
    }
    let file = st
        .path
        .as_deref()
        .and_then(|path| std::path::Path::new(path).file_name())
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| doc.title.clone());
    let system_layout = doc.setup.system_layout;
    if positions.is_empty() && inks.is_empty() && !want_info {
        let why = if want_inks { "the document has no spot inks" } else { "give `positions`, `inks` or `info`" };
        return Err(bad(C, format!("nothing to draw: {why}")));
    }
    let mut lines: Vec<Vec<(String, Paint)>> = vec![];
    if !inks.is_empty() {
        let last = inks.len() - 1;
        lines.push(
            inks.iter().enumerate().map(|(i, (name, paint))| (if i < last { format!("{name}   ") } else { name.clone() }, paint.clone())).collect(),
        );
    }
    if want_info {
        let date = clock_date(s, "time", given_time).map(|t| {
            let [y, mo, d, h, mi, _] = vectorcraft_doc::metadata::civil(t);
            format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02} UTC")
        });
        let text = match date {
            Some(date) => format!("{file}   {date}"),
            None => file,
        };
        lines.push(vec![(text, ink.clone())]);
    }
    let style = super::super::super::create::new_type_style(s, &json!({ "size": text_size }), C)?;
    let marks = Marks { positions, size, weight, inset, ink, lines, style, system_layout, top, left };
    let names: Vec<String> = inks.into_iter().map(|(name, _)| name).collect();

    // The marks as they would come out, to tell whether anything changes.
    let st = s.doc()?;
    let layer = marks_layer(&st.doc).map(|l| (l.id, l.children().cloned().unwrap_or_default()));
    let drawn: Vec<Node> = boards.iter().map(|(r, board)| marks.group(*r, *board, &mut || NodeId(0))).collect();
    // Only the stroked targets reach past their paths, by half the target weight. The lines of type
    // have no stroke; their glyphs' ink, underline and strikethrough bars included, is checked as well.
    let limit = crate::coord_limit();
    let past = |b: Rect, reach: f64| [b.x0 - reach, b.y0 - reach, b.x1 + reach, b.y1 + reach].iter().any(|v| !v.is_finite() || v.abs() > limit);
    let beyond = |n: &Node| match &n.kind {
        NodeKind::Text(t) => {
            n.geometric_bounds().is_some_and(|b| past(b, 0.0)) || t.ink().flatten().is_some_and(|ink| past(t.xf.transform_rect_bbox(ink), 0.0))
        }
        _ => n.geometric_bounds().is_some_and(|b| past(b, marks.weight / 2.0)),
    };
    if drawn.iter().any(|g| g.children().is_some_and(|kids| kids.iter().any(|k| beyond(k)))) {
        return Err(bad(C, format!("the marks would reach past the edge of the canvas (±{limit} pt)")));
    }
    // Each existing group under the artboard it belongs to, worked out once.
    let mut owned: std::collections::HashMap<u32, Vec<&Arc<Node>>> = std::collections::HashMap::new();
    for k in layer.iter().flat_map(|(_, kids)| kids) {
        if let Some(board) = owner(k) {
            owned.entry(board).or_default().push(k);
        }
    }
    if let Some((layer, _)) = &layer {
        let same = boards
            .iter()
            .zip(&drawn)
            .all(|((_, board), new)| matches!(owned.get(board).map(Vec::as_slice), Some([one]) if without_ids(one) == without_ids(new)));
        if same {
            let ids: Vec<u64> = boards.iter().filter_map(|(_, board)| owned.get(board).and_then(|g| g.first()).map(|g| g.id.0)).collect();
            return Ok(json!({ "changed": false, "layer": layer.0, "ids": ids, "inks": names }));
        }
    }
    let owned: std::collections::HashMap<u32, Vec<NodeId>> = owned.into_iter().map(|(b, g)| (b, g.into_iter().map(|k| k.id).collect())).collect();
    let (layer, ids) = s.edit("Create Screen Print Marks", |d, sel| {
        let layer = match marks_layer(d).map(|l| l.id) {
            Some(id) => id,
            None => {
                let id = d.alloc_id();
                let color = LayerColor::Preset((d.layers.len() % LAYER_COLORS.len()) as u8);
                let mut l = Node::layer(id, LAYER_NAME, color);
                l.locked = true;
                l.edit_attrs(|a| a.data.push((KEY.into(), "layer".into())));
                d.insert(None, 0, l)?;
                id
            }
        };
        let mut ids = Vec::with_capacity(boards.len());
        for (r, board) in &boards {
            let kids = d.children(Some(layer)).cloned().unwrap_or_default();
            let old: Vec<NodeId> = owned.get(board).cloned().unwrap_or_default();
            let at = kids.iter().position(|k| old.first() == Some(&k.id)).unwrap_or(usize::MAX);
            // Only what the selection holds of the marks leaves it; the rest of the selection stays as it is.
            let mut held = vec![];
            for k in kids.iter().filter(|k| old.contains(&k.id)) {
                k.walk(&mut |n: &Node| {
                    if sel.objects.contains(&n.id) || sel.anchors.contains_key(&n.id) || sel.segments.contains_key(&n.id) {
                        held.push(n.id);
                    }
                });
            }
            if !held.is_empty() {
                sel.remove_all(held);
            }
            d.remove_many(&old)?;
            let g = marks.group(*r, *board, &mut || d.alloc_id());
            ids.push(g.id.0);
            d.insert(Some(layer), at, g)?;
        }
        Ok((layer, ids))
    })?;
    Ok(json!({ "changed": true, "layer": layer.0, "ids": ids, "inks": names }))
}

#[cfg(test)]
mod tests;
