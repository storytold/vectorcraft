//! Create Screen Print Marks (`addon.color.screenMarks`; Object › Plug-ins › Color Effects ›
//! Create Screen Print Marks…): registration targets at chosen corners and side centers of an
//! artboard, in [Registration] or a spot ink, with optional lines that list the document's spot
//! inks (each name in its own ink) and give the file name with the date and time. The marks are
//! document art, one group per artboard on a locked "Screen Print Marks" layer at the bottom of the
//! stack, so they print and export with the rest. Running it again replaces that artboard's marks,
//! in one undo step, and makes none when the marks would come out the same.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_doc::{Appearance, CharStyle, Document, LAYER_COLORS, LayerColor, MAX_COORD, Node, NodeId, NodeKind, TextObject, TextRun};
use vectorcraft_geom::{Affine, Point, Rect, shapes};

use super::super::super::{CommandSpec, bad, clock_date, cmd, date_param, has_doc, index_opt, switch_or, text_param};
use crate::{DocState, Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.color.screenMarks",
        "Create Screen Print Marks",
        ["Object", "Plug-ins", "Color Effects"],
        None,
        "{positions?: [topLeft|top|topRight|left|right|bottomLeft|bottom|bottomRight…] (each at most once; default: [top, bottom, left, right]; [] draws no targets), size?: target width in pt 4..1000 (36), weight?: stroke weight in pt 0.1..20 (1), inset?: pt from the artboard's edge to the target's outer edge -1000..1000 (18; below 0 the targets sit outside the artboard), ink?: \"[Registration]\" (default) or a spot swatch's name (the targets and the file line), inks?: false (a line naming the document's spot inks, each name in its own ink; tints and [Registration] left out), info?: false (a line with the file name, or the title of a document never saved, and the date and time in UTC), time?: Unix seconds (default: now; null, or no clock as on the web: no date), textSize?: pt 4..72 (9), textPlace?: \"top\"|\"bottom\" (default), textAlign?: \"left\" (default)|\"right\" (the lines start past a target ticked in that corner), artboard?: index (default: the active artboard), allArtboards?: false} draw registration targets (a circle half the target's width with a cross through it, stroked) inside each artboard, and the lines asked for, as one group per artboard on the layer \"Screen Print Marks\", which is made locked at the bottom of the stack when there is none; running it again replaces that artboard's group. One undo step, none when the marks come out the same; the selection is kept → {changed, layer, ids: [group id…], inks: [spot ink name…]}",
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
        None | Some(Value::Null) => Ok(default),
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
        None | Some(Value::Null) => return Ok(POSITIONS.into_iter().filter(|w| DEFAULT_POSITIONS.contains(w)).collect()),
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
    /// its bottom corner there when `from_bottom`.
    fn line(&self, runs: &[(String, Paint)], at: Point, from_bottom: bool) -> (TextObject, f64) {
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
        (t, b.height())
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
            let gap = self.style.size * 0.25;
            let mut placed = Vec::with_capacity(self.lines.len());
            if self.top {
                let mut y = r.y0 + self.inset;
                for runs in &self.lines {
                    let (t, h) = self.line(runs, Point::new(x, y), false);
                    y += h + gap;
                    placed.push(t);
                }
            } else {
                let mut y = r.y1 - self.inset;
                for runs in self.lines.iter().rev() {
                    let (t, h) = self.line(runs, Point::new(x, y), true);
                    y -= h + gap;
                    placed.insert(0, t);
                }
            }
            children.extend(placed.into_iter().map(|t| Arc::new(Node::new(alloc(), NodeKind::Text(Box::new(t))))));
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
    let artboard = index_opt(p, "artboard", C)?;
    if all && artboard.is_some() {
        return Err(bad(C, "give `artboard` or `allArtboards`, not both"));
    }
    let st = s.doc()?;
    let doc = &st.doc;
    if doc.artboards.is_empty() {
        return Err(bad(C, "the document has no artboards"));
    }
    let boards: Vec<(Rect, u32)> = if all {
        doc.artboards.iter().map(|a| (a.rect, a.id)).collect()
    } else {
        let i = match artboard {
            Some(i) => i,
            None => active_artboard(st).unwrap_or(0),
        };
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
    // Only the stroked targets reach past their paths by the target weight. The lines of type have
    // no stroke; their glyphs' ink, underline and strikethrough bars included, is checked as well.
    let past = |b: Rect, reach: f64| [b.x0 - reach, b.y0 - reach, b.x1 + reach, b.y1 + reach].iter().any(|v| !v.is_finite() || v.abs() > MAX_COORD);
    let beyond = |n: &Node| match &n.kind {
        NodeKind::Text(t) => {
            n.geometric_bounds().is_some_and(|b| past(b, 0.0)) || t.ink().flatten().is_some_and(|ink| past(t.xf.transform_rect_bbox(ink), 0.0))
        }
        _ => n.geometric_bounds().is_some_and(|b| past(b, marks.weight)),
    };
    if drawn.iter().any(|g| g.children().is_some_and(|kids| kids.iter().any(|k| beyond(k)))) {
        return Err(bad(C, format!("the marks would reach past the edge of the canvas (±{MAX_COORD} pt)")));
    }
    if let Some((layer, kids)) = &layer {
        let old = |board: u32| kids.iter().filter(|k| tag(k) == Some(board.to_string().as_str())).collect::<Vec<_>>();
        let same = boards.iter().zip(&drawn).all(|((_, board), new)| matches!(old(*board).as_slice(), [one] if without_ids(one) == *new));
        if same {
            let ids: Vec<u64> = boards.iter().filter_map(|(_, board)| old(*board).first().map(|g| g.id.0)).collect();
            return Ok(json!({ "changed": false, "layer": layer.0, "ids": ids, "inks": names }));
        }
    }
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
            let board_tag = board.to_string();
            let kids = d.children(Some(layer)).cloned().unwrap_or_default();
            let old: Vec<NodeId> = kids.iter().filter(|k| tag(k) == Some(board_tag.as_str())).map(|k| k.id).collect();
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
