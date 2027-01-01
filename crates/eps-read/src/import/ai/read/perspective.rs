//! The perspective grid: the `PerspectiveGrid_…` entries of the `/Document` dictionary, and the plane
//! an object lies on, in the object's own dictionary (`ArtGridPlane`: 0 the left wall, 1 the right
//! wall, 2 the floor; `ArtGridPlaneOffset`: how far that plane was moved, in points).
//!
//! The grid's points are canvas points, y down: `StationPoint` (where the walls meet the ground),
//! `LeftVanishingPoint`, `RightVanishingPoint`, `FloorVanishingPoint` (three-point only). `Type` is 1,
//! 2 or 3 points; `LeftFaceAngle` the viewing angle in degrees. `LeftPlaneBottomPoint`,
//! `LeftPlaneTopPoint` and `LeftPlaneCellExtent` (and the right wall's) give where a wall stands,
//! its height and how far it goes; in a three-point grid the top is on the way to
//! `FloorVanishingPoint`, below the ground where that point is. `ActivePlane` is 3 when no plane is
//! active, and is left out for the left wall. Colors are 0 to 65535.
//!
//! A one-point grid has the left wall, which recedes to the one vanishing point, and the floor. It
//! has no `StationPoint`, and `HorizonHeight` is the viewing distance too. The document's grid calls
//! that wall its right plane; its left plane there is a wall parallel to the page, which no object
//! of the file is on.
//!
//! The grid opens as the document's [`GRID_KEY`], hidden where the file hides it, and an object on a
//! plane with its [`PerspectiveAttachment`]. A group or compound path whose objects all lie on one
//! plane at one depth lies on it as a whole, in place of its objects. Type and symbols on a plane are
//! a plug-in group ([`PLUGIN`]): their outlines on `%_` lines, with the flat original in their
//! dictionary, then the outlines again on plain lines, which are the ones that open.
//!
//! The document's grid has one opacity, which is the left wall's. The unit (`Unit`) isn't read: the
//! file's lengths are in points whatever it is.
//!
//! A file whose layers aren't used has the grid too, and its objects are on no plane ([`perspective_grid`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use memchr::memmem;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, PerspectiveAttachment};

use super::document::own_data;
use super::ops::Dictionaries;
use super::{Affine, Lexer, NameEncoding, NodeId, NodeKind, Obj, Point, Reader, Rect, Tok, V, obj, slot_of};

/// The key of `Document.unknown` that holds the document's perspective grid.
const GRID_KEY: &str = "perspectiveGrid";
/// What the grid's entries start with.
const PREFIX: &str = "PerspectiveGrid_";
/// The plug-in object that draws type and symbols on a plane.
pub(super) const PLUGIN: &str = "Adobe Perspective Plugin Group"; // brand-ok: the plug-in's name in the files
/// An entry of the dictionary of that plug-in object's art.
const PLUGIN_ART: &str = "PerspectivePluginGroup_EditingOriginalArt";
/// The largest coordinate or length a grid takes, and the farthest a plane is moved.
const MAX_LEN: f64 = 4.0e6;
const MAX_DEPTH: f64 = 1.0e6;
/// How many dictionaries deep in a `/Document` its grid is looked for.
const MAX_NESTING: usize = 8;
/// The coordinates and lengths of the document's grid, and how far its planes were moved.
const LENGTHS: [&str; 10] = ["origin", "horizon", "vpLeft", "vpRight", "vpVertical", "distance", "cell", "extent", "extentRight", "height"];
const OFFSETS: [&str; 4] = ["leftOffset", "rightOffset", "groundOffset", "inferred"];

/// The perspective data read so far.
#[derive(Debug, Default)]
pub(super) struct Perspective {
    /// The first grid's entries, without [`PREFIX`].
    entries: HashMap<String, Vec<f64>>,
    /// The document's grid, once the art started ([`Reader::perspective_grid`]); `None` inside when
    /// the file has none that can be read.
    grid: Option<Option<Grid>>,
    /// The art of plug-in objects whose dictionary has [`PLUGIN_ART`].
    plugin_art: HashSet<NodeId>,
    /// Whether an object was put on a plane.
    attached: bool,
}

/// A plane of the document's grid.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Plane {
    Left,
    Right,
    Ground,
}

impl Plane {
    fn id(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Ground => "ground",
        }
    }

    /// The document's plane for the file's plane `n` in a grid of `kind` points.
    fn of(kind: u8, n: f64) -> Option<Self> {
        match (kind, n) {
            (_, 2.0) => Some(Self::Ground),
            (1, 0.0) => Some(Self::Right),
            (1, _) => None,
            (_, 0.0) => Some(Self::Left),
            (_, 1.0) => Some(Self::Right),
            _ => None,
        }
    }
}

/// The grid in the document's space (points, y down).
#[derive(Debug)]
struct Grid {
    kind: u8,
    /// Where the walls meet the ground, before any plane is moved.
    origin: Point,
    /// The left vanishing point (the one of a one-point grid), on the horizon.
    left: Point,
    /// The right vanishing point's x.
    right: f64,
    /// The vanishing point of vertical lines (three-point).
    vertical: Point,
    /// The viewing distance.
    distance: f64,
    /// The viewing angle in degrees (two and three points).
    angle: Option<f64>,
    /// The spacing of the gridlines.
    cell: f64,
    /// How long a point of the file's lengths is.
    scale: f64,
}

/// How far along a line receding from `from` to its vanishing point `to`, `away` from the viewer,
/// the point drawn at `at` is.
fn along(from: f64, to: f64, at: f64, away: f64) -> Option<f64> {
    let k = (at - from) / (to - from);
    (k.is_finite() && k < 1.0).then_some(k / (1.0 - k) * away)
}

impl Grid {
    /// The grid that `entries` give, `None` when they give none that can be drawn. `place` takes a
    /// canvas point into the document, where lengths are `scale` times as long.
    fn read(entries: &HashMap<String, Vec<f64>>, place: impl Fn(Point) -> Point, scale: f64) -> Option<Self> {
        let point = |key: &str| point(entries, key).map(&place);
        let kind = [1u8, 2, 3].into_iter().find(|k| num(entries, "Type") == Some(f64::from(*k)))?;
        let left = point("LeftVanishingPoint")?;
        let cell = num(entries, "CellSize")? * scale;
        let grid = if kind == 1 {
            let bottom = point("LeftPlaneBottomPoint")?;
            let height = num(entries, "HorizonHeight")? * scale;
            // The wall may have been moved; the point its gridlines end at stays on the ground line
            // of its first place.
            let x = point("LeftPlaneCellExtent").map(|p| left.x + (p.x - left.x) * height / (p.y - left.y)).filter(|x| x.is_finite());
            let origin = Point::new(x.unwrap_or(bottom.x), left.y + height);
            let distance = height.abs();
            let vertical = Point::new(origin.x, left.y - 3.0 * height);
            Self { kind, origin, left, right: left.x + distance, vertical, distance, angle: None, cell, scale }
        } else {
            let origin = point("StationPoint")?;
            let right = point("RightVanishingPoint")?.x;
            let angle = num(entries, "LeftFaceAngle").filter(|a| *a > 0.0 && *a < 90.0)?;
            if right <= left.x {
                return None;
            }
            let (sin, cos) = angle.to_radians().sin_cos();
            let vertical = if kind == 3 { point("FloorVanishingPoint")? } else { Point::new(origin.x, left.y - 3.0 * (origin.y - left.y)) };
            Self { kind, origin, left, right, vertical, distance: (right - left.x) * sin * cos, angle: Some(angle), cell, scale }
        };
        let lengths = [grid.origin.x, grid.origin.y, left.x, left.y, grid.right, grid.vertical.x, grid.vertical.y, grid.distance, cell];
        let drawable = lengths.iter().all(|v| v.is_finite() && v.abs() <= MAX_LEN)
            && grid.distance > 0.0
            && cell > 0.0
            && (grid.origin.y - left.y).abs() >= 1e-6
            && (kind != 3 || (grid.origin.y - grid.vertical.y).abs() >= 1e-6);
        drawable.then_some(grid)
    }

    /// How far the viewer is from a vanishing point.
    fn away(&self, vanishing: Point) -> f64 {
        if self.kind == 1 {
            return self.distance;
        }
        let center = self.left.x + (self.right - self.left.x) * self.angle.unwrap_or(45.0).to_radians().cos().powi(2);
        (self.distance.powi(2) + (vanishing.x - center).powi(2) + (vanishing.y - self.left.y).powi(2)).sqrt()
    }

    fn away_left(&self) -> f64 {
        self.away(self.left)
    }

    fn away_right(&self) -> f64 {
        self.away(Point::new(self.right, self.left.y))
    }

    /// How far along its normal `plane` lies when the file has it moved `moved` points: a wall along
    /// the page's horizontal at the ground line, the floor up the page. `None` when that is behind
    /// the viewer.
    fn depth(&self, plane: Plane, moved: f64) -> Option<f64> {
        let span = self.right - self.left.x;
        // The depth, and how the plane's normal foreshortens (0 parallel to the page).
        let (depth, shrink) = match (self.kind, plane) {
            (1, Plane::Right) | (1 | 2, Plane::Ground) => (moved, 0.0),
            (1, Plane::Left) => return None,
            (_, Plane::Left) => (moved * self.away_right() / span, 1.0 / self.away_right()),
            (_, Plane::Right) => (-moved * self.away_left() / span, 1.0 / self.away_left()),
            (_, Plane::Ground) => {
                let away = self.away(self.vertical);
                (along(self.origin.y, self.vertical.y, self.origin.y - moved, away)?, 1.0 / away)
            }
        };
        // `+ 0.0`: a plane in its first place is at 0, not at -0.
        (depth.is_finite() && depth.abs() <= MAX_DEPTH && 1.0 + depth * shrink > 1e-9).then_some(depth + 0.0)
    }

    /// The grid as the document keeps it. A length, a color or an option that can't be read gets a
    /// default.
    fn stored(&self, entries: &HashMap<String, Vec<f64>>, place: impl Fn(Point) -> Point) -> Value {
        let point = |key: &str| point(entries, key).map(&place);
        let length = |v: f64| (v > 0.0 && v <= MAX_LEN).then_some(v);
        let cells = num(entries, "CellCount").and_then(|n| length(n * self.cell)).unwrap_or((15.0 * self.cell).min(MAX_LEN));
        let extent = |key: &str, to: f64, away: f64| point(key).and_then(|p| along(self.origin.x, to, p.x, away)).and_then(length).unwrap_or(cells);
        let left_extent = extent("LeftPlaneCellExtent", self.left.x, self.away_left());
        let height = point("LeftPlaneTopPoint")
            .and_then(|p| match self.kind {
                3 => along(self.origin.y, self.vertical.y, p.y, self.away(self.vertical)),
                _ => Some(self.origin.y - p.y),
            })
            .and_then(length)
            .unwrap_or((2.0 * (self.origin.y - self.left.y).abs()).min(MAX_LEN));
        // A plane moved behind the viewer is drawn in its first place.
        let moved = |plane: Plane, by: Option<f64>| by.and_then(|by| self.depth(plane, by)).unwrap_or(0.0);
        let wall = |key: &str| point(key).map(|p| p.x - self.origin.x);
        let floor = moved(Plane::Ground, num(entries, "FloorOffset").map(|v| v * self.scale));
        let mut grid = json!({
            "kind": self.kind,
            "origin": [self.origin.x, self.origin.y],
            "horizon": self.left.y,
            "vpLeft": self.left.x,
            "vpRight": self.right,
            "vpVertical": [self.vertical.x, self.vertical.y],
            "distance": self.distance,
            "cell": self.cell,
            "height": height,
            "visible": num(entries, "ShowHide") == Some(1.0),
            "snap": num(entries, "Snap") != Some(0.0),
            "plane": Plane::of(self.kind, num(entries, "ActivePlane").unwrap_or(0.0)).map_or("none", Plane::id),
            "groundOffset": floor,
        });
        let mut set = |key: &str, v: Option<Value>| {
            if let (Some(o), Some(v)) = (grid.as_object_mut(), v) {
                o.insert(key.into(), v);
            }
        };
        let color = |name: &str| {
            let part = |c: &str| num(entries, &format!("{name}{c}")).map(|v| (v.clamp(0.0, 65535.0) / 257.0).round() as u8);
            Some(json!(format!("#{:02x}{:02x}{:02x}", part("Red")?, part("Green")?, part("Blue")?)))
        };
        if self.kind == 1 {
            set("extent", Some(json!(cells)));
            set("extentRight", Some(json!(left_extent)));
            set("rightOffset", Some(json!(moved(Plane::Right, wall("LeftPlaneBottomPoint")))));
            set("rightColor", color("Left"));
        } else {
            set("angle", Some(json!(self.angle)));
            set("extent", Some(json!(left_extent)));
            set("extentRight", Some(json!(extent("RightPlaneCellExtent", self.right, self.away_right()))));
            set("leftOffset", Some(json!(moved(Plane::Left, wall("LeftPlaneBottomPoint")))));
            set("rightOffset", Some(json!(moved(Plane::Right, wall("RightPlaneBottomPoint")))));
            set("leftColor", color("Left"));
            set("rightColor", color("Right"));
        }
        set("groundColor", color("Floor"));
        set("opacity", num(entries, "LeftOpacity").map(|v| json!(v.clamp(0.0, 100.0))));
        let ratio = entries.get("Scale").map(Vec::as_slice).filter(|s| s.len() == 2 && s.iter().all(|v| *v > 0.0 && *v <= 1.0e6));
        set("scale", ratio.map(|s| json!(s)));
        grid
    }
}

/// The finite number that entry `key` holds.
fn num(entries: &HashMap<String, Vec<f64>>, key: &str) -> Option<f64> {
    match entries.get(key)?.as_slice() {
        [v] if v.is_finite() => Some(*v),
        _ => None,
    }
}

/// The finite point that entry `key` holds.
fn point(entries: &HashMap<String, Vec<f64>>, key: &str) -> Option<Point> {
    match entries.get(key)?.as_slice() {
        [x, y] if x.is_finite() && y.is_finite() => Some(Point::new(*x, *y)),
        _ => None,
    }
}

/// The dictionary with the grid's entries: `o` or one it holds.
fn holder(o: &Obj, depth: usize) -> Option<&Obj> {
    if depth > MAX_NESTING {
        return None;
    }
    if o.get(&format!("{PREFIX}Type")).is_some() {
        return Some(o);
    }
    o.entries.iter().flat_map(|(_, v)| v.iter()).filter_map(V::obj).find_map(|c| holder(c, depth + 1))
}

impl Reader<'_> {
    /// The grid's entries in the `/Document` dictionary `o` (the first with a grid).
    pub(super) fn perspective_data(&mut self, o: &Obj) {
        if !self.perspective.entries.is_empty() {
            return;
        }
        let Some(o) = holder(o, 0) else { return };
        for (key, vals) in &o.entries {
            if let Some(key) = key.as_deref().and_then(|k| k.strip_prefix(PREFIX)) {
                self.perspective.entries.entry(key.to_string()).or_insert_with(|| vals.iter().filter_map(V::num).collect());
            }
        }
    }

    /// The canvas's space → art space. `None` in a file without a template box, which doesn't say where its
    /// art is on the canvas.
    fn canvas_to_art(&self) -> Option<Affine> {
        let origin = self.canvas_origin()?;
        Some(Affine::new([1.0, 0.0, 0.0, -1.0, -origin.x, origin.y]))
    }

    /// The canvas's space → the document, and how long a point of the file is there, when the file says
    /// ([`Self::canvas_to_art`]).
    fn canvas_to_doc(&mut self) -> Option<(Affine, f64)> {
        let to_art = self.canvas_to_art()?;
        let to_doc = self.ensure_space();
        let scale = to_doc.determinant().abs().sqrt();
        Some((to_doc * to_art, scale))
    }

    /// The file's grid in the document, once the art started.
    fn perspective_grid(&mut self) -> Option<&Grid> {
        if self.perspective.grid.is_none() {
            let space = if self.perspective.entries.is_empty() { None } else { self.canvas_to_doc() };
            let grid = space.and_then(|(to_doc, scale)| Grid::read(&self.perspective.entries, |p| to_doc * p, scale));
            self.perspective.grid = Some(grid);
        }
        self.perspective.grid.as_ref()?.as_ref()
    }

    /// Put the last object on the plane its dictionary `o` names. Type and symbols that open live
    /// there have no projection, so they aren't, and neither is art in a symbol or a pattern.
    pub(super) fn perspective_art(&mut self, o: &Obj) {
        if o.get(PLUGIN_ART).is_some()
            && let Some(id) = self.last_object().map(|n| n.id)
        {
            self.perspective.plugin_art.insert(id);
        }
        let Some(plane) = o.nums("ArtGridPlane").first().copied() else { return };
        if self.symbol.is_some() || self.pattern.is_some() {
            return;
        }
        let moved = o.nums("ArtGridPlaneOffset").first().copied().unwrap_or(0.0);
        let at = self.perspective_grid().and_then(|g| {
            let plane = Plane::of(g.kind, plane)?;
            Some((plane, g.depth(plane, moved * g.scale)?))
        });
        let Some((plane, depth)) = at else { return };
        let Some(n) = self.last_object() else { return };
        if matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Text(_) | NodeKind::SymbolInstance { .. }) || slot_of(n.name.as_deref()).is_some() {
            return;
        }
        n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment::new(plane.id(), depth)));
        let id = n.id;
        self.perspective.attached = true;
        // The dictionary of a compound clipping path whose fill was read apart comes after both.
        if self.clip_fills.contains(&id)
            && let Some([.., path, fill]) = self.frames.last_mut().map(|f| f.children.as_mut_slice())
        {
            take_plane(path, fill);
        }
    }

    /// The end of a plug-in object of type or a symbol on a plane: its drawn art stays, and the copy
    /// of it on `%_` lines, the object before, goes. The object's state block and dictionary follow,
    /// as a group's follow its end.
    pub(super) fn end_perspective_group(&mut self) {
        let Some(f) = self.frames.last_mut() else { return };
        if matches!(f.children.last().map(|n| &n.kind), Some(NodeKind::Group { .. })) {
            self.after_object = true;
            self.after_unread_object = false;
        }
        let Some(at) = f.children.len().checked_sub(2) else { return };
        let Some(id) = f.children.get(at).filter(|n| matches!(n.kind, NodeKind::Group { .. })).map(|n| n.id) else { return };
        if !self.hidden_ids.contains(&id) || !self.perspective.plugin_art.remove(&id) || f.clips.contains(&at) {
            return;
        }
        super::containers::remove_group(f, at, &mut self.wrapped_masks, &mut self.type_paints, &self.legacy_left_out);
        self.hidden_ids.remove(&id);
        self.leave_to_drawn_art(id);
    }

    /// Give the document its grid, and the groups whose objects share a plane that plane.
    pub(super) fn finish_perspective(&mut self) {
        if self.perspective_grid().is_none() {
            return;
        }
        if self.perspective.attached {
            for layer in &mut self.doc.layers {
                attach_groups(layer);
            }
        }
        let Some((to_doc, _)) = self.canvas_to_doc() else { return };
        let Some(Some(grid)) = &self.perspective.grid else { return };
        let stored = grid.stored(&self.perspective.entries, |p| to_doc * p);
        self.doc.unknown.insert(GRID_KEY.into(), stored);
    }
}

/// The perspective grid of editing data whose layers aren't used ([`perspective_grid`]).
#[derive(Debug)]
pub(crate) struct GridRead {
    /// Its entries, without [`PREFIX`].
    entries: HashMap<String, Vec<f64>>,
    /// The canvas's space → art space.
    to_art: Affine,
    /// The artboard that its header gives, in art space: that of a file without a list of artboards.
    pub(crate) board: Option<Rect>,
}

/// The perspective grid in the editing data `data`, for a file whose layers aren't used: its entries
/// ([`entries_alone`]), wherever in the data a [`Reader`] stops, and where the header has the canvas. `None`
/// without a grid, and in a file that doesn't say where its art is on the canvas.
pub(crate) fn perspective_grid(data: &[u8]) -> Option<GridRead> {
    let entries = entries_alone(data)?;
    let header = Reader::header_of(data, NameEncoding::default());
    Some(GridRead { entries, to_art: header.canvas_to_art()?, board: header.first_board() })
}

impl GridRead {
    /// Give `doc` the grid. `to_doc` takes art space to `doc`. A grid that can't be drawn is left out, as
    /// one of a document read from the layers is, and so is one that would be turned or mirrored.
    pub(crate) fn give(&self, doc: &mut Document, to_doc: Affine) {
        let place = to_doc * self.to_art;
        let [a, b, c, d, ..] = place.as_coeffs();
        let upright = a > 0.0 && [a - d, b, c].iter().all(|off| off.abs() <= 1e-6 * a);
        if upright && let Some(grid) = Grid::read(&self.entries, |p| place * p, a) {
            doc.unknown.insert(GRID_KEY.into(), grid.stored(&self.entries, |p| place * p));
        }
    }
}

/// The entries, without [`PREFIX`], of the first grid in a `/Document` of the editing data `data`
/// ([`own_data`]). As [`holder`] finds it, that is the object with a `Type` of a grid that opens first in the
/// `/Document`, as deep in it as [`MAX_NESTING`]. In data that ends before the `/Document` does, it is the one
/// that opens first of those that close. `None` without a grid.
fn entries_alone(data: &[u8]) -> Option<HashMap<String, Vec<f64>>> {
    // Names have no escapes. The keys can have some, so only the tokens tell whether there is a grid.
    memmem::find(data, b"/Document")?;
    let data = own_data(data);
    let mut lex = Lexer::new(&data);
    let mut dictionaries = Dictionaries::default();
    // The objects open in the `/Document`, itself included, each with where it opens and its grid entries (`None`
    // for an array, whose values have no keys), and how many are open with those that are too deep.
    let mut open = Vec::<(usize, Option<HashMap<String, Vec<f64>>>)>::new();
    let mut depth = 0usize;
    // The closed object with a grid that opened first.
    let mut first = None;
    // The token before, comments aside, the numbers of the entry being read and how many there were at each
    // `[` open in it: those of an array in brackets are not its own.
    let (mut previous, mut values, mut brackets) = (None, Vec::new(), Vec::new());
    while let Some(t) = lex.next_token() {
        dictionaries.pass(&t.tok, &mut lex, None);
        match t.tok {
            Tok::Comment(_) => continue,
            Tok::Word(b":") => {
                values.clear();
                brackets.clear();
                if depth > 0 || matches!(previous, Some(Tok::Name(b"Document"))) {
                    if depth <= MAX_NESTING {
                        let array = matches!(previous, Some(Tok::Name(b"Array")));
                        open.push((lex.offset(), (!array).then(HashMap::new)));
                    }
                    depth += 1;
                }
            }
            Tok::Word(end @ (b"," | b";")) => {
                let closes = end == b";";
                // The last entry of an object needs no `,` when its key is a name, as in [`obj::close`].
                if (!closes || matches!(previous, Some(Tok::Name(_))))
                    && let Some((_, Some(entries))) = depth.checked_sub(1).and_then(|at| open.get_mut(at))
                    && let Some(key) = grid_key(previous.as_ref())
                {
                    entries.entry(key).or_insert_with(|| std::mem::take(&mut values));
                }
                values.clear();
                brackets.clear();
                if closes {
                    if depth == open.len()
                        && let Some((start, Some(entries))) = open.pop()
                        && entries.contains_key("Type")
                        && first.as_ref().is_none_or(|(earlier, _)| start < *earlier)
                    {
                        first = Some((start, entries));
                    }
                    depth = depth.saturating_sub(1);
                    if depth == 0 && first.is_some() {
                        break;
                    }
                }
            }
            Tok::Num(n) if depth > 0 && depth == open.len() => values.push(n),
            Tok::Word(b"[") if depth > 0 && depth == open.len() => brackets.push(values.len()),
            Tok::Word(b"]") => values.truncate(brackets.pop().unwrap_or(values.len())),
            _ => {}
        }
        previous = Some(t.tok);
    }
    first.map(|(_, entries)| entries)
}

/// The key of a grid's entry, without [`PREFIX`], in `token`, the last one of the entry.
fn grid_key(token: Option<&Tok<'_>>) -> Option<String> {
    let key = match token? {
        Tok::Str(key) | Tok::Hex(key) => key.as_slice(),
        Tok::Name(key) => *key,
        _ => return None,
    };
    key.strip_prefix(PREFIX.as_bytes()).map(obj::text)
}

/// The plane `n` lies on: its own, or, for a group or compound path, the one all its objects lie on
/// at one depth.
fn plane_of(n: &Node) -> Option<PerspectiveAttachment> {
    if let Some(own) = n.extras().perspective.as_deref() {
        return Some(own.clone());
    }
    let (NodeKind::Group { children, .. } | NodeKind::Compound { children, .. }) = &n.kind else { return None };
    let (first, others) = children.split_first()?;
    let at = plane_of(first)?;
    others.iter().all(|c| plane_of(c).as_ref() == Some(&at)).then_some(at)
}

/// The object that stands for `from` lies on the plane `from` lies on, unless it is on one itself.
pub(crate) fn take_plane(to: &mut Node, from: &Node) {
    if to.extras().perspective.is_none()
        && let Some(at) = plane_of(from)
    {
        to.extras_mut().perspective = Some(Box::new(at));
    }
}

/// Draw `doc`'s perspective grid `k` times as large, from the origin, with the depths of the objects
/// on its planes. A grid that would be too large goes, and the objects are then on no plane.
pub(crate) fn scale_perspective(doc: &mut Document, k: f64) {
    let fits = |v: &Value, most: f64| v.as_f64().is_none_or(|v| (v * k).abs() <= most);
    let grown = |v: &mut Value| {
        if let Some(n) = v.as_f64() {
            *v = json!(n * k);
        }
    };
    let mut kept = true;
    if let Some(grid) = doc.unknown.get_mut(GRID_KEY).and_then(Value::as_object_mut) {
        let each = |v: &Value, most: f64| v.as_array().map_or_else(|| fits(v, most), |a| a.iter().all(|v| fits(v, most)));
        kept = LENGTHS.iter().all(|key| grid.get(*key).is_none_or(|v| each(v, MAX_LEN)))
            && OFFSETS.iter().all(|key| grid.get(*key).is_none_or(|v| each(v, MAX_DEPTH)));
        for key in LENGTHS.iter().chain(&OFFSETS) {
            match grid.get_mut(*key) {
                Some(Value::Array(a)) => a.iter_mut().for_each(grown),
                Some(v) => grown(v),
                None => {}
            }
        }
    }
    if !kept {
        doc.unknown.remove(GRID_KEY);
    }
    for layer in &mut doc.layers {
        scale_depths(layer, kept.then_some(k));
    }
}

/// The depths of `n` and what it holds (opacity masks included) times `k`, or, with `None`, no
/// planes. An object that would be farther than [`MAX_DEPTH`] from its plane's first place is on no
/// plane, as one read at that size ([`Grid::depth`]). Only the objects on the way to one on a plane
/// are copied.
fn scale_depths(n: &mut Arc<Node>, k: Option<f64>) {
    let mut holds = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| holds |= c.extras().perspective.is_some());
    if !holds {
        return;
    }
    fn scale(n: &mut Node, k: Option<f64>) {
        if let Some(extras) = n.extras_if_any() {
            match (&mut extras.perspective, k) {
                (Some(at), Some(k)) if (at.depth * k).abs() <= MAX_DEPTH => at.depth *= k,
                (at, _) => *at = None,
            }
            if let Some(mask) = &mut extras.mask {
                scale(Arc::make_mut(&mut mask.art), k);
            }
        }
        for c in n.children_mut().into_iter().flatten() {
            scale(Arc::make_mut(c), k);
        }
    }
    scale(Arc::make_mut(n), k);
}

/// Put each group and compound path in `n` whose objects all lie on one plane at one depth on that
/// plane, and take the objects in one on a plane off it: they go with it. Returns the plane `n` is
/// then on ([`plane_of`]), with nothing in `n` on one. Each object is looked at once, however deep
/// the groups are nested.
fn attach_groups(n: &mut Arc<Node>) -> Option<PerspectiveAttachment> {
    fn detach(n: &mut Arc<Node>) {
        let n = Arc::make_mut(n);
        if let Some(extras) = n.extras_if_any() {
            extras.perspective = None;
        }
        n.children_mut().into_iter().flatten().for_each(detach);
    }
    let own = n.extras().perspective.as_deref().cloned();
    if n.children().is_none_or(Vec::is_empty) {
        return own;
    }
    let n = Arc::make_mut(n);
    let planes: Vec<_> = n.children_mut().into_iter().flatten().map(attach_groups).collect();
    let shares = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Compound { .. }) && planes.iter().all(|at| *at == planes[0]);
    let at = own.or_else(|| planes.first().filter(|_| shares).cloned().flatten())?;
    for (child, on) in n.children_mut().into_iter().flatten().zip(planes) {
        if on.is_none() {
            detach(child);
        } else if let Some(extras) = Arc::make_mut(child).extras_if_any() {
            // Nothing in it is on a plane any more.
            extras.perspective = None;
        }
    }
    n.extras_mut().perspective = Some(Box::new(at.clone()));
    Some(at)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, Document, FillLayer, Node, NodeId, NodeKind, OpacityMask, PerspectiveAttachment};
    use vectorcraft_testkit::ai;

    /// A red square of 5 pt.
    fn square() -> String {
        format!("0 1 1 0 1 0 0 Xa\n{}f\n", ai::rect(10.0, 50.0, 15.0, 55.0))
    }

    /// The only object of `doc` and the plane it is on.
    fn only(doc: &Document) -> (&Node, Option<(&str, f64)>) {
        let [one] = &doc.layers[0].children().unwrap()[..] else { panic!("one object: {:?}", doc.layers[0]) };
        (one, one.extras().perspective.as_deref().map(|a| (a.plane.as_str(), a.depth)))
    }

    /// A Large Canvas file is written at a tenth of its size: the grid's points and lengths, and how
    /// far a plane was moved, grow with the art, whether the file is read alone or beside its page.
    #[test]
    fn a_large_canvas_scales_the_grid_and_the_depths() {
        let mut entries = ai::two_point_grid();
        for (key, value) in &mut entries {
            if *key == "LeftPlaneBottomPoint" {
                *value = ai::grid_point(110.0, 80.0);
            }
        }
        let art = square() + &ai::on_plane(0, 10.0);
        let data = ai::perspective_file(&entries, &art).replacen("%%EndComments", "%AI24_LargeCanvasScale: 10\n%%EndComments", 1);
        let alone = crate::import::ai::read(data.as_bytes(), true).unwrap().doc;
        let mut page = Document::new(2000.0, 1000.0);
        let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
        let look = Appearance { items: vec![fill], ..Default::default() };
        let drawn = Node::path(page.alloc_id(), shapes::rectangle(Rect::new(100.0, 450.0, 150.0, 500.0)), look);
        page.insert(Some(page.layers[0].id), 0, drawn).unwrap();
        let private = crate::import::tests_native::private(&data);
        let (beside, notes, read) = crate::layered_ai(&private, page, vec![], false, true, 1.0).unwrap();
        assert!(read, "{notes:?}");
        for doc in [alone, beside] {
            assert_eq!(doc.artboards[0].rect.width(), 2000.0);
            let grid = &doc.unknown[super::GRID_KEY];
            let number = |v: &serde_json::Value| v.as_f64().unwrap();
            let lengths = [&grid["origin"][0], &grid["origin"][1], &grid["horizon"], &grid["cell"], &grid["height"]].map(number);
            for (got, want) in lengths.into_iter().zip([1000.0, 800.0, 300.0, 40.0, 600.0]) {
                assert!((got - want).abs() < 1e-6, "{grid}");
            }
            // 10 pt along the ground line, ten times as long, at 30° to the wall.
            assert!((number(&grid["leftOffset"]) - 50.0).abs() < 1e-6, "{grid}");
            let (plane, depth) = only(&doc).1.expect("on a plane");
            assert_eq!(plane, "left");
            assert!((depth - 50.0).abs() < 1e-6, "{depth}");
        }
    }

    /// The grid of a file whose layers aren't used has the entries of the first dictionary of a `/Document`
    /// with a grid, and the first of each key there, whatever lines they are on. There is none in a file that
    /// has no such dictionary, or that doesn't say where its art is on the canvas.
    #[test]
    fn a_grid_read_without_the_layers_has_the_entries_of_one_dictionary() {
        let data = ai::perspective_file(&ai::two_point_grid(), &square());
        let entries = |data: &str| super::perspective_grid(data.as_bytes()).map(|grid| grid.entries);
        let found = entries(&data).unwrap();
        assert_eq!(found.len(), ai::two_point_grid().len());
        assert_eq!(found["Type"], [2.0]);
        assert_eq!(found["StationPoint"], [8191.5, 8221.5]);
        // `data` with `old` once as `new`.
        let with = |old: &str, new: &str| {
            assert_eq!(data.matches(old).count(), 1, "{old}");
            data.replacen(old, new, 1)
        };
        let other = "%_3 /Int (PerspectiveGrid_Type) ,\n%_9 /Real (PerspectiveGrid_Opacity) ,\n";
        let (start, end) = ("%_/Document :\n%_/Dictionary :\n", "%_; /Recorded ,\n%_;\n");
        // The grid in a dictionary `n` deep in the document's.
        let nested = |n: usize| {
            let (open, close) = ("%_/Dictionary :\n".repeat(n), "%_; (Grid) ,\n".repeat(n));
            with(start, &format!("{start}{open}")).replacen(end, &format!("{close}{end}"), 1)
        };
        // A placed file whose document has the other grid.
        let placed = format!("%%BeginDocument: a\n{start}{other}{end}%%EndDocument\n");
        let (mut names, mut digits, mut spaced) = (data.clone(), data.clone(), data.clone());
        for (key, _) in ai::two_point_grid() {
            let (name, text) = (format!("PerspectiveGrid_{key}"), format!("(PerspectiveGrid_{key})"));
            let hex: Vec<String> = name.bytes().map(|b| format!("{b:02x}")).collect();
            names = names.replace(&text, &format!("/{name}"));
            digits = digits.replace(&text, &format!("<{}>", hex.concat()));
            spaced = spaced.replace(&text, &format!("<{}>", hex.join(" ")));
        }
        // The grid with its type as `entry`, after all its other entries.
        let type_last = |entry: &str| with("%_2 /Int\n%_ (PerspectiveGrid_Type) ,\n", "").replacen(end, &format!("{entry}{end}"), 1);
        let same = [
            ("keys as names", names),
            ("keys in hexadecimal digits", digits),
            ("keys in hexadecimal digits with spaces", spaced),
            ("keys with an escape", data.replace("(PerspectiveGrid_", "(Perspectiv\\145Grid_")),
            ("keys that go on in the next line", data.replace("(PerspectiveGrid_", "(Perspective\\\n%_Grid_")),
            ("a last entry without its comma, whose key is a name", type_last("%_2 /Int /PerspectiveGrid_Type\n")),
            ("a line break before the document colon", with(start, "%_/Document\n%_:\n%_/Dictionary :\n")),
            ("two spaces before the document colon", with(start, "%_/Document  :\n%_/Dictionary :\n")),
            ("another grid inside a string before the document", with(start, &format!("%_({start}{other}{end})\n{start}"))),
            ("keys on the lines of their values", data.replace("\n%_ (PerspectiveGrid_", " (PerspectiveGrid_")),
            (
                "a point split across lines",
                with(
                    "%_8191.5 8221.5 /RealPoint\n%_ (PerspectiveGrid_StationPoint) ,",
                    "%_8191.5\n%_8221.5\n%_/RealPoint\n%_ (PerspectiveGrid_StationPoint) ,",
                ),
            ),
            (
                "multiple entries on one line",
                with(
                    "%_2 /Int\n%_ (PerspectiveGrid_Type) ,\n%_50 /Real\n%_ (PerspectiveGrid_HorizonHeight) ,",
                    "%_2 /Int (PerspectiveGrid_Type) , 50 /Real /PerspectiveGrid_HorizonHeight ,",
                ),
            ),
            (
                "an array in brackets before a type",
                with("%_2 /Int\n%_ (PerspectiveGrid_Type) ,", "%_2 [ 99 [ 3 ] 4 ] /Int\n%_ (PerspectiveGrid_Type) ,"),
            ),
            ("carriage returns", data.replace('\n', "\r")),
            ("a placed file before", with(start, &format!("{placed}{start}"))),
            ("a dictionary of no document before", with(start, &format!("%_/Dictionary :\n{other}%_;\n{start}"))),
            ("a document without a grid before", with(start, &format!("{start}%_1 /Int (Other) ,\n{end}{start}"))),
            (
                "a dictionary in the document's",
                with(start, &format!("{start}%_/Dictionary :\n%_9 /Real (PerspectiveGrid_Opacity) ,\n%_; (Other) ,\n")),
            ),
            ("a nested grid before the outer grid's entries", with(start, &format!("{start}%_/Dictionary :\n{other}%_; (Other) ,\n"))),
            ("two sibling grids", with(end, &format!("%_; (FirstGrid) ,\n%_/Dictionary :\n{other}{end}"))),
            ("a closed grid in an unclosed document", format!("{}%_; /Recorded ,\n", data.split_once(end).unwrap().0)),
            ("a grid that is deep in the document", nested(super::MAX_NESTING - 1)),
            ("the type again", with(end, &format!("%_3 /Int (PerspectiveGrid_Type) ,\n{end}"))),
            ("a second document", with(end, &format!("{end}{start}{other}{end}"))),
        ];
        for (what, data) in same {
            assert_eq!(entries(&data).as_ref(), Some(&found), "{what}");
        }
        for (what, data) in [
            ("no document", with(start, "%_/Dictionary :\n%_/Dictionary :\n")),
            ("a dictionary of no document after one", with(start, "%_/Document :\n%_;\n%_/Dictionary :\n")),
            ("a grid that is deeper than one is looked for", nested(super::MAX_NESTING)),
            ("no template box", with("%AI3_TemplateBox: 100 50 100 50\n", "")),
            ("no type", with("(PerspectiveGrid_Type)", "(PerspectiveGrid_Kind)")),
            ("a text without a comma for its type", type_last("%_2 /Int (PerspectiveGrid_Type)\n")),
            ("its type in an array", type_last("%_/Array :\n%_2 /Int /PerspectiveGrid_Type ,\n%_; (List) ,\n")),
            ("no type but a placed file's", with("(PerspectiveGrid_Type)", "(PerspectiveGrid_Kind)") + &placed),
        ] {
            assert_eq!(entries(&data), None, "{what}");
        }
    }

    /// Depths scale in opacity masks too, and a grid that would be larger than one may be goes with
    /// the planes of its objects.
    #[test]
    fn a_grid_scaled_too_large_goes_with_its_planes() {
        let mut doc = Document::new(100.0, 100.0);
        let on = |doc: &mut Document, depth| {
            let mut n = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
            n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment::new("right", depth)));
            n
        };
        let (mut object, art) = (on(&mut doc, 3.0), on(&mut doc, -4.0));
        object.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        doc.insert(Some(doc.layers[0].id), 0, object).unwrap();
        doc.unknown.insert(super::GRID_KEY.into(), json!({"origin": [50.0, 80.0], "extentRight": 7.0, "rightOffset": -2.0, "angle": 45.0}));
        super::scale_perspective(&mut doc, 10.0);
        assert_eq!(doc.unknown[super::GRID_KEY], json!({"origin": [500.0, 800.0], "extentRight": 70.0, "rightOffset": -20.0, "angle": 45.0}));
        let mask_depth = |doc: &Document| only(doc).0.extras().mask.as_ref().unwrap().art.extras().perspective.as_ref().map(|a| a.depth);
        assert_eq!((only(&doc).1, mask_depth(&doc)), (Some(("right", 30.0)), Some(-40.0)));
        super::scale_perspective(&mut doc, 10_000.0);
        assert!(!doc.unknown.contains_key(super::GRID_KEY));
        assert_eq!((only(&doc).1, mask_depth(&doc)), (None, None));
    }

    /// An object whose scaled depth is larger than one may be is on no plane, in an opacity mask too;
    /// the grid and the objects at depths that fit stay.
    #[test]
    fn an_object_scaled_too_deep_is_on_no_plane() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let on = |doc: &mut Document, depth| {
            let mut n = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
            n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment::new("left", depth)));
            n
        };
        for (i, depth) in [200_000.0, -200_000.0, 100_000.0, 3.0].into_iter().enumerate() {
            let object = on(&mut doc, depth);
            doc.insert(Some(layer), i, object).unwrap();
        }
        let (mut masked, art) = (on(&mut doc, 4.0), on(&mut doc, 200_000.0));
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        doc.insert(Some(layer), 4, masked).unwrap();
        doc.unknown.insert(super::GRID_KEY.into(), json!({"origin": [50.0, 80.0]}));
        super::scale_perspective(&mut doc, 10.0);
        assert_eq!(doc.unknown[super::GRID_KEY], json!({"origin": [500.0, 800.0]}));
        let depth = |n: &Node| n.extras().perspective.as_ref().map(|a| a.depth);
        let objects = doc.layers[0].children().unwrap();
        assert_eq!(objects.iter().map(|n| depth(n)).collect::<Vec<_>>(), [None, None, Some(1.0e6), Some(30.0), Some(40.0)]);
        assert_eq!(depth(&objects[4].extras().mask.as_ref().unwrap().art), None);
    }

    /// Nested groups go on the plane their objects share from the inside out, and nothing in a group
    /// on a plane is on one itself, also where the group's own plane isn't that of all its objects.
    #[test]
    fn nothing_in_a_group_on_a_plane_is_on_one() {
        let mut doc = Document::new(100.0, 100.0);
        let on = |mut n: Node, plane: Option<&str>| {
            n.extras_mut().perspective = plane.map(|p| Box::new(PerspectiveAttachment::new(p, 0.0)));
            Arc::new(n)
        };
        let mut path = |plane| on(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default()), plane);
        let shared = Node::group(NodeId(901), vec![path(Some("left")), path(Some("left"))]);
        let shared = Node::group(NodeId(902), vec![path(Some("left")), Arc::new(shared)]);
        let mixed = Node::group(NodeId(903), vec![path(Some("left")), path(Some("ground")), path(None)]);
        let mut own = |plane| on(Node::group(NodeId(904), vec![path(Some("left")), Arc::new(mixed.clone())]), plane);
        let (own, none) = (own(Some("right")), own(None));
        let planes = |mut n: Arc<Node>| {
            let at = super::attach_groups(&mut n).map(|a| a.plane);
            let mut all = vec![];
            n.walk(&mut |c| all.push(c.extras().perspective.as_ref().map(|a| a.plane.clone())));
            assert_eq!(at, all[0]);
            all.into_iter().map(|p| p.unwrap_or_default()).collect::<Vec<_>>()
        };
        assert_eq!(planes(Arc::new(shared)), ["left", "", "", "", ""]);
        assert_eq!(planes(own), ["right", "", "", "", "", ""]);
        assert_eq!(planes(none), ["", "left", "", "left", "ground", ""]);
    }

    /// An inner compound path passes its plane to the outer compound path, even when a subpath has its own plane.
    #[test]
    fn a_nested_compound_path_passes_its_plane_to_the_outer_compound_path() {
        let compound_plane = ai::on_plane(2, 10.0);
        let path_plane = ai::on_plane(1, 0.0);
        for path_plane in ["", path_plane.as_str()] {
            let art = format!("*u\n*u\n{}{path_plane}{}f\n*U\n{compound_plane}*U\n", square(), ai::rect(20.0, 50.0, 25.0, 55.0));
            let doc = crate::import::ai::read(ai::perspective_file(&ai::two_point_grid(), &art).as_bytes(), true).unwrap().doc;
            let (compound, at) = only(&doc);
            let NodeKind::Compound { children, .. } = &compound.kind else { panic!("a compound path: {compound:?}") };
            assert_eq!(children.len(), 2);
            for path in children {
                assert!(matches!(path.kind, NodeKind::Path { .. }), "{path:?}");
                assert!(path.extras().perspective.is_none(), "{path:?}");
            }
            assert_eq!(at, Some(("ground", 10.0)));
        }
    }

    /// A clipping group whose compound clipping path has subpaths that paint differently, so that its
    /// fill is read apart from it, is on the plane of its objects, whether the plane is given for the
    /// compound path or for its subpaths.
    #[test]
    fn a_fill_read_apart_from_a_clipping_path_is_on_its_plane() {
        let on = ai::on_plane(1, 0.0);
        let (outer, inner) = (ai::rect(5.0, 5.0, 25.0, 25.0), ai::rect(10.0, 10.0, 20.0, 20.0));
        for (whole, each) in [(on.as_str(), ""), ("", on.as_str())] {
            let paint = "0 0 1 0 0 0 1 Xa\n0 1 0 0 0 1 0 XA\n3 w\n";
            let clip = format!("{paint}*u\n{outer}h\nW\nf\n{each}{inner}h\nW\nS\n{each}*U\n{whole}");
            let art = format!("0 Ae\nq\n{}{on}{clip}Q\n", square());
            let doc = crate::import::ai::read(ai::perspective_file(&ai::two_point_grid(), &art).as_bytes(), true).unwrap().doc;
            let (group, at) = only(&doc);
            let NodeKind::Group { children, clip: true } = &group.kind else { panic!("a clipping group: {group:?}") };
            assert_eq!(children.len(), 3, "the clipping path, its fill and the square: {children:?}");
            assert_eq!(at, Some(("right", 0.0)), "{clip}");
        }
    }

    /// The page's art that comes in for an object the reader can't read is on the object's plane.
    #[test]
    fn page_art_for_an_unread_object_is_on_its_plane() {
        let unread = format!("u\n(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}f\nU\n{}", ai::rect(60.0, 50.0, 65.0, 55.0), ai::on_plane(1, 0.0));
        let data = ai::perspective_file(&ai::two_point_grid(), &(square() + &unread));
        let mut page = Document::new(200.0, 100.0);
        for x in [60.0, 10.0] {
            let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
            let look = Appearance { items: vec![fill], ..Default::default() };
            let drawn = Node::path(page.alloc_id(), shapes::rectangle(Rect::new(x, 45.0, x + 5.0, 50.0)), look);
            page.insert(Some(page.layers[0].id), 0, drawn).unwrap();
        }
        let private = crate::import::tests_native::private(&data);
        let (doc, notes, read) = crate::layered_ai(&private, page, vec![], false, false, 1.0).unwrap();
        assert!(read && notes.iter().any(|n| n.contains("page's art")), "{notes:?}");
        let objects = doc.layers[0].children().unwrap();
        let at: Vec<_> = objects.iter().map(|n| n.extras().perspective.as_deref().map(|a| (a.plane.as_str(), a.depth))).collect();
        assert_eq!(at, [None, Some(("right", 0.0))]);
    }

    /// The drawn look that stands for an object whose style isn't in the file, and the live blend or
    /// envelope that stands for its drawn art, are on the plane those are on, whether it is given for
    /// the object or group or for the objects in it.
    #[test]
    fn what_stands_for_an_object_on_a_plane_is_on_it() {
        let on = ai::on_plane(1, 0.0);
        let hidden: String = square().lines().map(|l| format!("%_{l}\n")).collect();
        let record = crate::import::ai::tests::blend_record(&['A', 'B']);
        let blend = crate::import::ai::tests::blend_file("%_10 50 m\n%_110 50 L\n", [Some("A"), Some("B")], &record);
        let (shape, _, drawn) = crate::import::ai::tests::flat_mesh();
        let keys = "131073 /Int (AIDeformOptionsKey) ,\n50 /Int (AIDeformFidelityKey) ,\n0 /Bool (AIDeformEditModeKey) ,\n";
        let envelope = crate::import::ai::tests::envelope_of(&shape, keys, &crate::import::ai::tests::envelope_content(), 2, &drawn);
        for (whole, each) in [(on.as_str(), ""), ("", on.as_str())] {
            let members = format!("%_u\n{hidden}{each}{hidden}{each}%_U\n{whole}");
            let styled = format!("0 Ae\nu\n{}U\n0 0 Xd\n6 () XW\n{members}1 (Gone style) XW\n", square());
            // The drawn art is the only art on plain lines.
            let placed = |art: &str| art.replace("\nf\n", &format!("\nf\n{each}")).replacen("\nU\n9 () XW\n", &format!("\nU\n{whole}9 () XW\n"), 1);
            let read = |art: &str| crate::import::ai::read(ai::perspective_file(&ai::two_point_grid(), art).as_bytes(), true).unwrap().doc;
            let (styled, blend, envelope) = (read(&styled), read(&placed(&blend)), read(&placed(&envelope)));
            assert!(matches!(only(&styled).0.kind, NodeKind::Group { .. }), "{styled:?}");
            assert!(matches!(only(&blend).0.kind, NodeKind::Blend { .. }), "{blend:?}");
            assert!(matches!(only(&envelope).0.kind, NodeKind::Envelope { .. }), "{envelope:?}");
            let at = [&styled, &blend, &envelope].map(|doc| only(doc).1);
            assert_eq!(at, [Some(("right", 0.0)); 3], "whole: {}", each.is_empty());
        }
    }

    /// What follows the plug-in's `XP` is for the group it drew.
    #[test]
    fn a_dictionary_after_the_plug_in_is_for_what_it_drew() {
        let art = format!("u\n{}U\n(Adobe Perspective Plugin Group) 1 0 0 XP\n{}", square(), ai::on_plane(1, 0.0));
        let doc = crate::import::ai::read(ai::perspective_file(&ai::two_point_grid(), &art).as_bytes(), true).unwrap().doc;
        assert_eq!(only(&doc).1, Some(("right", 0.0)));
    }
}
