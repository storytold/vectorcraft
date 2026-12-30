//! Art in a perspective envelope. The drawing stores the art as it was before, and the four points
//! that the corners of its box go to. Paths are drawn through that projection. A gradient, a tile
//! fill, a text or an image has no perspective of its own here, so it takes the slant and size the
//! projection has at one point.

use std::collections::BTreeSet;
use std::slice::from_ref;

use kurbo::{Affine, CubicBez, ParamCurve, Point, Rect, Shape, Vec2};

use crate::model::{Fill, Image, ImageFile, Item, Path, Stop, Subpath, Text, TextRun, gradient_angle, outline_bounds, step_size, unslanted};
use crate::records::Matrix;
use crate::room::Room;

/// How far a drawn curve may be from the projected one, in points.
const TOLERANCE: f64 = 0.01;
/// How often one segment may be halved to stay inside [`TOLERANCE`].
const HALVINGS: u8 = 6;
/// The warning for a curve that is still outside [`TOLERANCE`] after [`HALVINGS`].
const TOO_ROUGH: &str = "curves in perspective that need more than 64 pieces were approximated";
/// How far the circles of a radial gradient may be from their projected shape without a warning, as a
/// share of the largest one.
const ROUND: f64 = 1e-3;
/// The warning for a gradient that does not follow the projection.
const ROUGH_GRADIENT: &str = "gradients in perspective were approximated";
/// The warning for text in an envelope.
pub(crate) const SLANTED_TEXT: &str = "text in perspective was slanted and scaled, without its perspective";

/// A projection of the plane, with y down on both sides.
pub(crate) struct Projection {
    /// Three rows. A point divides the first two by the third.
    rows: [[f64; 3]; 3],
    /// The third row of a drawn point is never below this. It is 0 at the horizon.
    least: f64,
    /// The box the projection was made for.
    from: Option<Rect>,
}

impl Projection {
    /// The projection that takes the corners of `from` to `to`, in the order lower left, lower
    /// right, upper right and upper left. `None` when `from` has no area or the four points do not
    /// go around a convex shape.
    pub(crate) fn new(from: Rect, to: [[f64; 2]; 4]) -> Option<Self> {
        let [p0, p1, p2, p3] = to.map(point);
        let sides = [p1 - p0, p2 - p1, p3 - p2, p0 - p3];
        let turns = [(0, 1), (1, 2), (2, 3), (3, 0)].map(|(a, b): (usize, usize)| {
            let (a, b) = (sides[a], sides[b]);
            a.cross(b) / (a.hypot() * b.hypot())
        });
        let convex = turns.iter().all(|t| *t > 1e-9) || turns.iter().all(|t| *t < -1e-9);
        let (width, height) = (from.width(), from.height());
        if !convex || !(width > 0.0 && height > 0.0) {
            return None;
        }
        // From the unit square, with u to the right and v up from the lower left corner.
        let (right, up, rest) = (p1 - p2, p3 - p2, (p0 - p1) + (p2 - p3));
        let area = right.cross(up);
        let (g, h) = (rest.cross(up) / area, right.cross(rest) / area);
        let row = |p0: f64, p1: f64, p3: f64| [p1 - p0 + g * p1, p3 - p0 + h * p3, p0];
        let square = [row(p0.x, p1.x, p3.x), row(p0.y, p1.y, p3.y), [g, h, 1.0]];
        let rows = square.map(|[u, v, one]| [u / width, -v / height, one - u * from.x0 / width + v * from.y1 / height]);
        let nearest = [1.0, 1.0 + g, 1.0 + h, 1.0 + g + h].into_iter().fold(f64::INFINITY, f64::min);
        let usable = rows.iter().flatten().all(|v| v.is_finite()) && nearest > 0.0;
        // Art past the box, as in a clipping path, can come close to the horizon. Points that
        // would grow far beyond the box are not drawn.
        usable.then_some(Self { rows, least: nearest * 0.01, from: Some(from) })
    }

    /// A plain transform, for art whose projection is not known.
    pub(crate) fn flat(m: Matrix) -> Self {
        let [a, b, c, d, e, f] = m;
        Self { rows: [[a, b, c], [d, e, f], [0.0, 0.0, 1.0]], least: 1.0, from: None }
    }

    /// Whether parallel lines stay parallel, so that nothing needs to be approximated. The corners
    /// are stored in steps of 1/65536 point, so the third row of a parallelogram is not quite 1.
    fn is_flat(&self) -> bool {
        let [_, _, [g, h, _]] = self.rows;
        let size = self.from.map_or(1.0, |r| r.width().max(r.height()));
        g.abs().max(h.abs()) * size < 1e-5
    }

    /// The three rows for `p`, before the division.
    fn rows_at(&self, p: Point) -> [f64; 3] {
        self.rows.map(|[x, y, one]| x * p.x + y * p.y + one)
    }

    /// Where `p` goes, with its third row. `None` near the horizon and behind it.
    fn at(&self, p: Point) -> Option<(Point, f64)> {
        let [x, y, w] = self.rows_at(p);
        let to = Point::new(x / w, y / w);
        (w >= self.least && to.is_finite()).then_some((to, w))
    }

    /// Whether no part of `curve` is near the horizon or behind it. The third row along a curve is a
    /// curve of the third rows of its four points.
    fn holds(&self, curve: CubicBez) -> bool {
        let third = |p: Point| Point::new(0.0, self.rows_at(p)[2]);
        let row = CubicBez::new(third(curve.p0), third(curve.p1), third(curve.p2), third(curve.p3));
        [row.p0, row.p1, row.p2, row.p3].iter().all(|p| p.y >= self.least) || row.bounding_box().y0 >= self.least
    }

    /// The transform that agrees with the projection at `p`, in place, slant and size.
    fn near(&self, p: Point) -> Option<Affine> {
        let (to, w) = self.at(p)?;
        let [[a, b, _], [d, e, _], [g, h, _]] = self.rows;
        let right = Vec2::new(a - to.x * g, d - to.y * g) / w;
        let down = Vec2::new(b - to.x * h, e - to.y * h) / w;
        let place = to.to_vec2() - right * p.x - down * p.y;
        let near = Affine::new([right.x, right.y, down.x, down.y, place.x, place.y]);
        near.is_finite().then_some(near)
    }

    /// `p`, or the nearest point to it in the box the projection was made for.
    fn inside(&self, p: Point) -> Point {
        self.from.map_or(p, |r| Point::new(p.x.clamp(r.x0, r.x1), p.y.clamp(r.y0, r.y1)))
    }
}

/// The box around the outlines of `items`, painted or not, without their stroke widths. Text without
/// a box of its own does not count. A clip group counts as its clipping path. One that lost its art is
/// a path here and counts too, because without it the rest would be drawn too large.
pub(crate) fn art_box(items: &[Item]) -> Option<Rect> {
    let boxes = items.iter().filter_map(|item| match item {
        Item::Group(kids) => art_box(kids),
        Item::Blend { ends, .. } => art_box(&ends[..]),
        Item::ClipGroup { clip: path, .. } | Item::Path(path) | Item::Compound(path) => outline_bounds(&path.subpaths, Affine::IDENTITY),
        Item::Text(text) => text_box(text),
        Item::Image(image) => Some(image_frame(image).transform_rect_bbox(UNIT)),
    });
    boxes.filter(|b| b.is_finite()).reduce(|a, b| a.union(b))
}

/// How many objects, subpaths and segments are in `items`.
pub(crate) fn art_size(items: &[Item]) -> usize {
    let path = |path: &Path| path.subpaths.iter().map(|sub| sub.cubics.len() + 1).sum::<usize>();
    let size = |item: &Item| match item {
        Item::Group(kids) => art_size(kids),
        Item::ClipGroup { clip, children } => path(clip) + art_size(children),
        Item::Blend { ends, .. } => art_size(&ends[..]),
        Item::Path(own) | Item::Compound(own) => path(own),
        Item::Text(text) => text.path.as_ref().map_or(0, |line| line.cubics.len()),
        Item::Image(_) => 0,
    };
    items.iter().map(|item| size(item) + 1).sum()
}

/// Whether `items` hold text without a box of its own, so that [`art_box`] can be too small. Only
/// the line of text on a path is measured, not its letters.
pub(crate) fn has_unsized_text(items: &[Item]) -> bool {
    items.iter().any(|item| match item {
        Item::Group(kids) => has_unsized_text(kids),
        Item::Blend { ends, .. } => has_unsized_text(&ends[..]),
        Item::Text(text) => text.path.is_some() || text_box(text).is_none(),
        Item::ClipGroup { .. } | Item::Path(_) | Item::Compound(_) | Item::Image(_) => false,
    })
}

const UNIT: Rect = Rect::new(0.0, 0.0, 1.0, 1.0);

/// The bytes a copy of `items` takes. What copies share, such as a stored picture, is not counted.
fn art_bytes(items: &[Item]) -> u64 {
    fn all<T>(count: usize) -> u64 {
        (count as u64).saturating_mul(size_of::<T>() as u64)
    }
    let sub = |sub: &Subpath| all::<[[f64; 2]; 3]>(sub.cubics.len());
    let path = |path: &Path| {
        let stops = match &path.fill {
            Fill::Linear { stops, .. } | Fill::Radial { stops, .. } => all::<Stop>(stops.len()),
            _ => 0,
        };
        let dash = path.stroke.as_ref().map_or(0, |stroke| all::<f64>(stroke.dash.len()));
        all::<Subpath>(path.subpaths.len()) + path.subpaths.iter().map(sub).sum::<u64>() + stops + dash
    };
    let held = |item: &Item| match item {
        Item::Group(children) => art_bytes(children),
        Item::ClipGroup { clip, children } => path(clip) + art_bytes(children),
        Item::Blend { ends, .. } => art_bytes(&ends[..]),
        Item::Path(shape) | Item::Compound(shape) => path(shape),
        Item::Text(text) => {
            let letters: u64 = text.runs.iter().map(|run| (run.text.len() + run.font.len()) as u64).sum();
            all::<TextRun>(text.runs.len()) + letters + text.path.as_ref().map_or(0, sub)
        }
        Item::Image(Image { file: ImageFile::Linked(file), .. }) => (file.name.len() + file.path.as_ref().map_or(0, String::len)) as u64,
        Item::Image(_) => 0,
    };
    all::<Item>(items.len()) + items.iter().map(held).sum::<u64>()
}

fn image_frame(image: &Image) -> Affine {
    let ([a, b], [c, d], [x, y]) = (image.right, image.down, image.origin);
    Affine::new([a, b, c, d, x, y])
}

fn text_box(text: &Text) -> Option<Rect> {
    let [a, b, c, d] = text.axes;
    let frame = Affine::new([a, b, c, d, text.x, text.y]);
    match &text.path {
        Some(line) => outline_bounds(from_ref(line), frame),
        None => (text.width > 0.0 && text.height > 0.0).then(|| frame.transform_rect_bbox(Rect::new(0.0, 0.0, text.width, text.height))),
    }
}

fn point([x, y]: [f64; 2]) -> Point {
    Point::new(x, y)
}

fn pair(p: Point) -> [f64; 2] {
    [p.x, p.y]
}

/// `x`, `y` through the linear part of `a`.
fn turned(a: Affine, [x, y]: [f64; 2]) -> [f64; 2] {
    let [xx, yx, xy, yy, ..] = a.as_coeffs();
    [xx * x + xy * y, yx * x + yy * y]
}

/// Draws items through a [`Projection`].
pub(crate) struct Bend<'a> {
    map: &'a Projection,
    /// Halvings still allowed. Each one adds a segment.
    halvings: &'a mut usize,
    /// Memory for the added segments.
    room: &'a mut Room,
    /// How often every segment is halved, so that the ends of a blend still match. `None` when each
    /// curve is halved as often as it needs.
    even: Option<u8>,
    /// Whether a curve is not near enough to the projected one and was not halved again.
    rough: bool,
    /// Whether the halvings ran out.
    spent: bool,
    /// Art still allowed in the steps of live blends.
    step_art: &'a mut usize,
    pub notes: BTreeSet<&'static str>,
    /// Items left out because they cannot be drawn.
    pub lost: usize,
}

impl<'a> Bend<'a> {
    /// Starts projecting art within the segment and memory budgets.
    pub(crate) fn new(map: &'a Projection, halvings: &'a mut usize, step_art: &'a mut usize, room: &'a mut Room) -> Self {
        Self { map, halvings, room, even: None, rough: false, spent: false, step_art, notes: BTreeSet::new(), lost: 0 }
    }

    pub(crate) fn items(&mut self, items: Vec<Item>) -> Vec<Item> {
        items.into_iter().filter_map(|item| self.item(item)).collect()
    }

    /// `items` with only their clipping paths drawn through the projection. A clipping path that cannot
    /// be drawn is left out with all that it clips.
    pub(crate) fn clips_of(&mut self, items: Vec<Item>) -> Vec<Item> {
        if self.room.check().is_err() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            if self.room.check().is_err() {
                break;
            }
            let Item::ClipGroup { clip, children } = item else {
                out.push(item);
                continue;
            };
            let children = self.clips_of(children);
            if let Some(clip) = self.path(clip) {
                out.push(Item::ClipGroup { clip, children });
            } else {
                self.lose();
            }
        }
        out
    }

    /// Count art that cannot be drawn, with its warning.
    fn lose(&mut self) {
        self.lost += 1;
        self.notes.insert("art too far outside its perspective envelope was left out");
    }

    fn item(&mut self, item: Item) -> Option<Item> {
        self.room.check().ok()?;
        let bent = match item {
            Item::Group(kids) => Some(Item::Group(self.items(kids))),
            Item::ClipGroup { clip, children } => {
                if self.map.from.is_some() {
                    self.notes.insert("clipped art in perspective was fitted by the box of its clipping path");
                }
                self.path(clip).map(|clip| Item::ClipGroup { clip, children: self.items(children) })
            }
            Item::Blend { ends, steps } => Some(self.blend(*ends, steps)),
            Item::Path(path) => self.path(path).map(Item::Path),
            Item::Compound(path) => self.path(path).map(Item::Compound),
            Item::Text(text) => self.text(text).map(Item::Text),
            Item::Image(image) => self.image(image).map(Item::Image),
        };
        if bent.is_none() {
            self.lose();
        }
        bent
    }

    /// The steps lie between the two objects as they are drawn, so only those are projected. Both
    /// objects stay without a live blend when a part of one was left out, when the halvings ran out,
    /// or when the added segments make the steps too large.
    fn blend(&mut self, ends: [Item; 2], steps: u32) -> Item {
        let size = |ends: &[Item]| if let [first, last] = ends { step_size(from_ref(first), from_ref(last)) } else { None };
        let before = size(&ends).unwrap_or(0);
        let (ends, alike) = self.even_ends(&ends);
        let after = if alike { size(&ends) } else { None };
        let steps_art = after.map(|size| size.saturating_sub(before).saturating_mul(usize::try_from(steps).unwrap_or(usize::MAX)));
        let room = steps_art.and_then(|art| self.step_art.checked_sub(art));
        let (room, ends) = match (room, <Box<[Item; 2]>>::try_from(ends)) {
            (Some(room), Ok(ends)) => (room, ends),
            (_, ends) => {
                self.notes.insert("blends in perspective were drawn without their steps");
                return Item::Group(ends.map_or_else(|left| left, |ends| Vec::from(*ends)));
            }
        };
        *self.step_art = room;
        if !self.map.is_flat() {
            self.notes.insert("the steps of blends in perspective were spaced evenly");
        }
        Item::Blend { ends, steps }
    }

    /// The ends of a blend, with every segment cut in as many pieces as the one that needs the most.
    /// Straight sides are cut too, so that the corners of the two ends stay together. False when a
    /// part was left out or the halvings ran out. The ends could still match then, and blend the
    /// wrong parts.
    fn even_ends(&mut self, ends: &[Item; 2]) -> (Vec<Item>, bool) {
        let (halvings, lost) = (*self.halvings, self.lost);
        if self.even.is_some() {
            let bent = self.bend_copy(ends);
            return (bent, self.lost == lost && !self.spent);
        }
        let notes = self.notes.clone();
        let mut halve = 0;
        let bent = loop {
            (self.even, self.rough, self.spent, *self.halvings) = (Some(halve), false, false, halvings);
            let bent = self.bend_copy(ends);
            if self.room.check().is_err() {
                break bent;
            }
            if self.lost != lost {
                // The next copy takes the place of this one.
                drop(bent);
                // These ends do not blend, so each curve is cut only as often as it needs. What this
                // try spent stays spent, so that a file cannot ask for the work again and again.
                (self.even, self.rough, self.spent) = (None, false, false);
                (self.notes, self.lost) = (notes, lost);
                return (self.bend_copy(ends), false);
            }
            if !self.rough || halve == HALVINGS || self.spent {
                break bent;
            }
            halve += 1;
        };
        self.even = None;
        // Halvings that ran out have a warning of their own.
        if std::mem::take(&mut self.rough) && !self.spent {
            self.notes.insert(TOO_ROUGH);
        }
        (bent, !self.spent)
    }

    /// A copy of `ends` drawn through the projection. The copy is charged while it is held. It is
    /// empty when there is no memory for it.
    fn bend_copy(&mut self, ends: &[Item; 2]) -> Vec<Item> {
        let bytes = art_bytes(ends);
        if self.room.take(bytes).is_err() {
            return Vec::new();
        }
        let bent = self.items(ends.to_vec());
        self.room.give(bytes);
        bent
    }

    fn path(&mut self, path: Path) -> Option<Path> {
        self.room.check().ok()?;
        let rough = self.rough;
        let Some(subpaths) = path.subpaths.iter().map(|sub| self.subpath(sub)).collect::<Option<Vec<_>>>() else {
            // The curves of a path that is left out do not count.
            self.rough = rough;
            return None;
        };
        if self.even.is_none() && std::mem::take(&mut self.rough) {
            self.notes.insert(TOO_ROUGH);
        }
        let fill = self.fill(path.fill, &path.subpaths, &subpaths);
        if path.stroke.is_some() {
            self.notes.insert("strokes in perspective kept one width");
        }
        Some(Path { subpaths, even_odd: path.even_odd, fill, stroke: path.stroke })
    }

    fn subpath(&mut self, sub: &Subpath) -> Option<Subpath> {
        let mut from = point(sub.start);
        if sub.cubics.is_empty() {
            // One point draws nothing, so it is no reason to leave out the rest of the path.
            from = self.map.inside(from);
        }
        let (start, _) = self.map.at(from)?;
        self.room.take_all::<[[f64; 2]; 3]>(sub.cubics.len()).ok()?;
        let mut cubics = Vec::with_capacity(sub.cubics.len());
        for cubic in &sub.cubics {
            let [a, b, end] = cubic.map(point);
            let curve = CubicBez::new(from, a, b, end);
            // The halvings can run out before a piece ends near the horizon, so the whole curve is
            // checked first.
            if !self.map.holds(curve) {
                return None;
            }
            self.curve(curve, HALVINGS, &mut cubics)?;
            from = curve.p3;
        }
        Some(Subpath { start: pair(start), cubics, closed: sub.closed })
    }

    /// Add `curve` to `out`, halved until it follows the projection. Returns `None` if it cannot be drawn.
    fn curve(&mut self, curve: CubicBez, halvings: u8, out: &mut Vec<[[f64; 2]; 3]>) -> Option<()> {
        let (from, w0) = self.map.at(curve.p0)?;
        let (to, w3) = self.map.at(curve.p3)?;
        // A straight side stays straight. Its handles lie on its ends and go with them.
        let on_end = |p: Point| if p == curve.p0 { Some(from) } else { (p == curve.p3).then_some(to) };
        if let (Some(a), Some(b)) = (on_end(curve.p1), on_end(curve.p2)) {
            if self.even.is_some_and(|times| halvings > HALVINGS - times) && self.halve()? {
                let half = curve.p0.midpoint(curve.p3);
                let side = |from, to| CubicBez::new(from, from, to, to);
                self.curve(side(curve.p0, half), halvings - 1, out)?;
                return self.curve(side(half, curve.p3), halvings - 1, out);
            }
            out.push([a, b, to].map(pair));
            return Some(());
        }
        // The projected curve leaves its ends in these directions, at these speeds.
        let handle = |p: Point, end: Point, w: f64| {
            let [x, y, own] = self.map.rows_at(p);
            end + (Vec2::new(x, y) - end.to_vec2() * own) / w
        };
        let bent = CubicBez::new(from, handle(curve.p1, from, w0), handle(curve.p2, to, w3), to);
        let mut close = bent.is_finite();
        for t in [0.25, 0.5, 0.75] {
            let (exact, _) = self.map.at(curve.eval(t))?;
            close &= bent.eval(t).distance(exact) <= TOLERANCE;
        }
        let more = match self.even {
            Some(times) => halvings > HALVINGS - times,
            None => !close && halvings > 0,
        };
        self.rough |= !more && !close;
        if more && self.halve()? {
            let (first, second) = curve.subdivide();
            self.curve(first, halvings - 1, out)?;
            return self.curve(second, halvings - 1, out);
        }
        if bent.is_finite() {
            out.push([bent.p1, bent.p2, bent.p3].map(pair));
        }
        bent.is_finite().then_some(())
    }

    /// Spend one halving. False with a warning when none is left. Returns `None` when memory runs out.
    fn halve(&mut self) -> Option<bool> {
        let room = self.halvings.checked_sub(1);
        if let Some(room) = room {
            self.room.take_all::<[[f64; 2]; 3]>(1).ok()?;
            *self.halvings = room;
        } else {
            self.spent = true;
            self.notes.insert("curves in perspective past the safety limit were approximated");
        }
        Some(room.is_some())
    }

    /// `fill` for the outline `to`, which was `from` before the projection.
    fn fill(&mut self, fill: Fill, from: &[Subpath], to: &[Subpath]) -> Fill {
        if matches!(fill, Fill::None | Fill::Solid(_)) {
            return fill;
        }
        if !self.map.is_flat() {
            self.notes.insert(match fill {
                Fill::Tile { .. } => "tile fills in perspective were slanted and scaled, without their perspective",
                _ => ROUGH_GRADIENT,
            });
        }
        let (Some(before), Some(after)) = (outline_bounds(from, Affine::IDENTITY), outline_bounds(to, Affine::IDENTITY)) else { return fill };
        let Some(near) = self.map.near(self.map.inside(before.center())) else { return fill };
        match fill {
            Fill::Linear { start, end, stops, .. } => {
                let [x, y] = [end[0] - start[0], end[1] - start[1]];
                let start = near * point(start);
                let axis = unslanted(point(turned(near, [x, y])).to_vec2(), point(turned(near, [-y, x])).to_vec2());
                Fill::Linear { angle: gradient_angle(axis), start: pair(start), end: pair(start + axis), stops }
            }
            Fill::Radial { cx, cy, stops } => {
                // The document draws circles that fill half of the longer side of the outline.
                let radius = |outline: Rect| outline.width().max(outline.height()) / 2.0;
                let (own, drawn) = (radius(before), radius(after));
                let [right, down] = [[own, 0.0], [0.0, own]].map(|side| point(turned(near, side)).to_vec2());
                let round = [right.hypot(), down.hypot()].iter().all(|r| (r - drawn).abs() <= drawn * ROUND)
                    && right.dot(down).abs() <= drawn * drawn * ROUND;
                if self.map.from.is_some() && !round {
                    self.notes.insert(ROUGH_GRADIENT);
                }
                let center = near * Point::new(before.x0 + cx * before.width(), before.y0 + cy * before.height());
                let share = |offset: f64, span: f64| {
                    let share = offset / span;
                    if share.is_finite() { share } else { 0.5 }
                };
                Fill::Radial { cx: share(center.x - after.x0, after.width()), cy: share(center.y - after.y0, after.height()), stops }
            }
            Fill::Tile { tile, xf } => {
                let xf = (near * Affine::new(xf)).as_coeffs();
                if tile.has_size(xf) {
                    Fill::Tile { tile, xf }
                } else {
                    self.notes.insert("tile fills were left unfilled");
                    Fill::None
                }
            }
            Fill::None | Fill::Solid(_) => fill,
        }
    }

    /// Text stays text. Text with no box of its own starts in the envelope wherever it was before.
    fn text(&mut self, text: Text) -> Option<Text> {
        if !self.map.is_flat() {
            self.notes.insert(SLANTED_TEXT);
        }
        let start = Point::new(text.x, text.y);
        let shown = text_box(&text);
        let center = self.map.inside(shown.map_or(start, |b| b.center()));
        let near = self.map.near(center)?;
        let start = near * if shown.is_some() { start } else { center };
        let [a, b, c, d] = text.axes;
        let ([a, b], [c, d]) = (turned(near, [a, b]), turned(near, [c, d]));
        Some(Text { x: start.x, y: start.y, axes: [a, b, c, d], ..text })
    }

    fn image(&mut self, image: Image) -> Option<Image> {
        if !self.map.is_flat() {
            self.notes.insert("images in perspective were slanted and scaled, without their perspective");
        }
        let near = self.map.near(self.map.inside(image_frame(&image) * UNIT.center()))?;
        let origin = pair(near * point(image.origin));
        Some(Image { origin, right: turned(near, image.right), down: turned(near, image.down), ..image })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::container::Limits;
    use crate::model::{Rgba, Stroke, Tile};
    use crate::records::IDENTITY;

    const BOX: Rect = Rect::new(10.0, 20.0, 50.0, 40.0);
    /// Lower left, lower right, upper right, upper left: the right side is half as high.
    const SLANTED: [[f64; 2]; 4] = [[0.0, 100.0], [100.0, 80.0], [100.0, 30.0], [0.0, 0.0]];

    /// The default memory budget for projection tests.
    fn test_room() -> Room {
        Room::new(&Limits::default())
    }

    /// A split that cannot pay for another segment stops before either half is drawn.
    #[test]
    fn a_curve_stops_subdividing_when_memory_runs_out() {
        let map = slanted();
        let (mut halvings, mut step_art) = (10, 0);
        let mut room = Room::new(&Limits { unasked: size_of::<[[f64; 2]; 3]>() as u64, more_memory: |_| false, ..Limits::default() });
        let mut bend = Bend::new(&map, &mut halvings, &mut step_art, &mut room);
        bend.even = Some(2);
        let (from, to) = (Point::new(10.0, 20.0), Point::new(30.0, 20.0));
        let mut out = Vec::new();
        assert_eq!(bend.curve(CubicBez::new(from, from, to, to), HALVINGS, &mut out), None);
        assert!(out.is_empty());
        assert_eq!(room.check(), Err(crate::no_memory()));
        // The copy of a path that is not split is charged as well.
        let mut room = Room::new(&Limits { unasked: 0, more_memory: |_| false, ..Limits::default() });
        assert!(Bend::new(&map, &mut 0, &mut 0, &mut room).items(vec![Item::Path(square(10.0, 20.0, 5.0))]).is_empty());
        assert_eq!(room.check(), Err(crate::no_memory()));
    }

    /// Each try at the ends of a blend works on a copy of them, which is charged until it is drawn.
    #[test]
    fn the_copy_of_a_blends_ends_is_charged_while_it_is_held() {
        let map = slanted();
        let ends = [Item::Path(square(15.0, 25.0, 5.0)), Item::Group(vec![Item::Path(square(40.0, 25.0, 5.0))])];
        let cubics = (8 * size_of::<[[f64; 2]; 3]>()) as u64;
        let copy = (3 * size_of::<Item>() + 2 * size_of::<Subpath>()) as u64 + cubics;
        assert_eq!(art_bytes(&ends), copy);

        let room = |unasked| Room::new(&Limits { unasked, more_memory: |_| false, ..Limits::default() });
        let mut short = room(copy - 1);
        assert_eq!(Bend::new(&map, &mut 10, &mut 0, &mut short).even_ends(&ends).0, []);
        assert_eq!(short.check(), Err(crate::no_memory()));

        // The drawn curves stay charged, and the bytes of the copy are free again.
        let mut enough = room(copy + cubics);
        let (mut halvings, mut step_art) = (10, 0);
        let mut bend = Bend::new(&map, &mut halvings, &mut step_art, &mut enough);
        bend.even = Some(0);
        assert_eq!(bend.bend_copy(&ends).len(), 2);
        assert_eq!((enough.take(copy), enough.take(1)), (Ok(()), Err(crate::no_memory())));
    }

    fn slanted() -> Projection {
        Projection::new(BOX, SLANTED).expect("a convex shape")
    }

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        point(a).distance(point(b)) < 1e-6
    }

    /// Where `p` goes.
    fn shown(map: &Projection, p: Point) -> [f64; 2] {
        pair(map.at(p).expect("in the box").0)
    }

    fn bend(map: &Projection, items: Vec<Item>) -> (Vec<Item>, Vec<&'static str>) {
        let (mut geometry, mut step_art) = (1000, 1000);
        let mut room = test_room();
        let mut bend = Bend::new(map, &mut geometry, &mut step_art, &mut room);
        let items = bend.items(items);
        (items, bend.notes.into_iter().collect())
    }

    fn outline(points: &[[f64; 2]]) -> Path {
        let mut cubics: Vec<_> = points.iter().skip(1).map(|p| [*p; 3]).collect();
        cubics.push([points[0]; 3]);
        Path { subpaths: vec![Subpath { start: points[0], cubics, closed: true }], even_odd: false, fill: Fill::None, stroke: None }
    }

    fn square(x: f64, y: f64, side: f64) -> Path {
        outline(&[[x, y], [x + side, y], [x + side, y + side], [x, y + side]])
    }

    #[test]
    fn the_corners_and_the_crossing_of_the_diagonals_go_to_their_places() {
        let corners = [[10.0, 40.0], [50.0, 40.0], [50.0, 20.0], [10.0, 20.0]];
        for turn in 0..4 {
            let mut to = SLANTED;
            to.rotate_left(turn);
            for mirrored in [false, true] {
                if mirrored {
                    to.reverse();
                }
                let map = Projection::new(BOX, to).expect("a convex shape");
                for (from, to) in corners.iter().zip(to) {
                    assert!(close(shown(&map, point(*from)), to), "{from:?}");
                }
                // A projection keeps straight lines, so the middle of the box goes to the point
                // where the lines between opposite corners cross.
                let [a, b, c, d] = to.map(point);
                let along = (b - a).cross(d - b) / (c - a).cross(d - b);
                assert!(close(shown(&map, BOX.center()), pair(a + (c - a) * along)), "{turn} {mirrored}");
            }
        }
    }

    #[test]
    fn a_shape_that_is_not_convex_or_a_box_without_area_has_no_projection() {
        let [a, b, c, d] = SLANTED;
        for (what, to) in [
            ("crossed sides", [a, c, b, d]),
            ("a corner pushed in", [a, b, [20.0, 60.0], d]),
            ("a corner on a side", [a, b, c, [50.0, 90.0]]),
            ("two corners in one place", [a, a, c, d]),
            ("a corner that is not a number", [a, b, c, [f64::NAN, 0.0]]),
        ] {
            assert!(Projection::new(BOX, to).is_none(), "{what}");
        }
        for flat in [Rect::new(10.0, 20.0, 50.0, 20.0), Rect::new(10.0, 20.0, 10.0, 40.0)] {
            assert!(Projection::new(flat, SLANTED).is_none(), "{flat:?}");
        }
    }

    #[test]
    fn a_curve_follows_the_projection_and_a_straight_side_stays_one_segment() {
        let map = slanted();
        let curve = CubicBez::new((10.0, 40.0), (10.0, 10.0), (50.0, 10.0), (50.0, 40.0));
        let mut path = outline(&[[10.0, 40.0], [50.0, 40.0]]);
        path.subpaths[0].cubics[0] = [curve.p1, curve.p2, curve.p3].map(pair);
        let (items, notes) = bend(&map, vec![Item::Path(path)]);
        let [Item::Path(path)] = items.as_slice() else { panic!("{items:?}") };
        let [curves @ .., side] = path.subpaths[0].cubics.as_slice() else { panic!("{path:?}") };
        assert!(notes.is_empty(), "{notes:?}");
        assert!(curves.len() > 1, "the curve was halved: {curves:?}");
        assert_eq!(*side, [path.subpaths[0].start; 3], "a straight side back to the start");
        // Every drawn point is on the projected curve.
        let exact: Vec<Point> = (0..=4000).map(|i| point(shown(&map, curve.eval(f64::from(i) / 4000.0)))).collect();
        let mut from = point(path.subpaths[0].start);
        for cubic in curves {
            let [a, b, end] = cubic.map(point);
            let piece = CubicBez::new(from, a, b, end);
            for t in [0.2, 0.5, 0.9] {
                let off = exact.iter().map(|p| p.distance(piece.eval(t))).fold(f64::INFINITY, f64::min);
                assert!(off < 0.05, "{off} from the curve at {t} of {piece:?}");
            }
            from = piece.p3;
        }
        assert!(close(pair(from), [100.0, 80.0]));
    }

    #[test]
    fn curves_past_the_geometry_budget_are_kept_whole_with_a_warning() {
        let map = slanted();
        let mut path = square(10.0, 20.0, 20.0);
        path.subpaths[0].cubics[0] = [[30.0, 40.0], [10.0, 40.0], [30.0, 20.0]];
        let run = |mut geometry: usize| {
            let mut step_art = 0;
            let mut room = test_room();
            let mut bend = Bend::new(&map, &mut geometry, &mut step_art, &mut room);
            let items = bend.items(vec![Item::Path(path.clone())]);
            let notes: Vec<_> = bend.notes.into_iter().collect();
            let [Item::Path(path)] = items.as_slice() else { panic!("{items:?}") };
            (path.subpaths[0].cubics.len(), notes, geometry)
        };
        let (cubics, notes, left) = run(1000);
        assert_eq!((cubics, notes), (4 + 1000 - left, vec![]), "each half spends one more segment");
        assert!(left < 1000);
        assert_eq!(run(1000 - left), (cubics, vec![], 0));
        let warning = "curves in perspective past the safety limit were approximated";
        assert_eq!(run(1000 - left - 1), (cubics - 1, vec![warning], 0));
        assert_eq!(run(0), (4, vec![warning], 0));
    }

    #[test]
    fn a_curve_that_needs_more_than_64_pieces_is_approximated_with_a_warning() {
        let curved = || {
            let cubics = vec![[[10.0, 10.0], [50.0, 10.0], [50.0, 40.0]]];
            Item::Path(Path { subpaths: vec![Subpath { start: [10.0, 40.0], cubics, closed: false }], ..square(0.0, 0.0, 1.0) })
        };
        let blend = || Item::Blend { ends: Box::new([curved(), curved()]), steps: 1 };
        // A million times as large, the last pieces are still about 10 pt off.
        let large = Projection::new(BOX, SLANTED.map(|p| p.map(|v| v * 1e6))).expect("a convex shape");
        let (items, notes) = bend(&large, vec![curved()]);
        let [Item::Path(path)] = items.as_slice() else { panic!("{items:?}") };
        assert_eq!((path.subpaths[0].cubics.len(), notes), (64, vec![TOO_ROUGH]));
        let even = "the steps of blends in perspective were spaced evenly";
        let (items, notes) = bend(&large, vec![blend()]);
        assert!(matches!(items.as_slice(), [Item::Blend { steps: 1, .. }]), "{items:?}");
        assert_eq!(notes, [TOO_ROUGH, even]);
        // The first tries at a blend are too rough. Only the last one counts.
        assert_eq!(bend(&slanted(), vec![blend(), curved()]).1, [even]);
    }

    #[test]
    fn a_blend_that_loses_an_object_shows_the_other_one_as_it_is_drawn_alone() {
        // The left side is ten times as high as the right side, and the square is past the horizon.
        let map = Projection::new(BOX, [[0.0, 100.0], [100.0, 55.0], [100.0, 45.0], [0.0, 0.0]]).expect("a convex shape");
        let cubics = vec![[[20.0, 20.0], [20.0, 30.0], [12.0, 30.0]], [[12.0, 38.0]; 3]];
        let path = Path { subpaths: vec![Subpath { start: [12.0, 20.0], cubics, closed: false }], ..square(0.0, 0.0, 1.0) };
        let run = |item: Item| {
            let (mut halvings, mut step_art) = (1000, 1000);
            let mut room = test_room();
            let mut bend = Bend::new(&map, &mut halvings, &mut step_art, &mut room);
            let items = bend.items(vec![item]);
            let lost = bend.lost;
            (items, lost, halvings)
        };
        let (alone, _, left) = run(Item::Path(path.clone()));
        assert!(left < 1000, "the curve was halved");
        let ends = Box::new([Item::Path(path), Item::Path(square(0.0, 25.0, 5.0))]);
        assert_eq!(run(Item::Blend { ends, steps: 3 }), (vec![Item::Group(alone)], 1, left));
    }

    #[test]
    fn art_past_the_horizon_is_left_out_with_a_warning() {
        // The left side is ten times as high as the right side, so the horizon is 4.4 pt to the
        // left of the box.
        let map = Projection::new(BOX, [[0.0, 100.0], [100.0, 55.0], [100.0, 45.0], [0.0, 0.0]]).expect("a convex shape");
        let inside = Item::Path(square(20.0, 25.0, 5.0));
        let (items, notes) = bend(&map, vec![Item::Path(square(0.0, 25.0, 5.0)), Item::Path(square(4.0, 25.0, 10.0)), inside]);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(notes, ["art too far outside its perspective envelope was left out"]);
    }

    #[test]
    fn a_curve_that_crosses_the_horizon_is_left_out_also_when_no_halvings_are_left() {
        // The horizon is at x = 5.6.
        let map = Projection::new(BOX, [[0.0, 100.0], [100.0, 55.0], [100.0, 45.0], [0.0, 0.0]]).expect("a convex shape");
        let curved = |a: f64, b: f64| {
            let cubics = vec![[[a, 25.0], [b, 25.0], [40.0, 25.0]]];
            Item::Path(Path { subpaths: vec![Subpath { start: [12.0, 25.0], cubics, closed: false }], ..square(0.0, 0.0, 1.0) })
        };
        let run = |item: Item, mut halvings: usize| {
            let mut step_art = 0;
            let mut room = test_room();
            let mut bend = Bend::new(&map, &mut halvings, &mut step_art, &mut room);
            let kept = bend.items(vec![item]).len();
            (kept, bend.notes.into_iter().collect::<Vec<_>>())
        };
        let left_out = "art too far outside its perspective envelope was left out";
        let spent = "curves in perspective past the safety limit were approximated";
        // It is behind the horizon only close to its start: at a tenth, but not at a quarter.
        for halvings in [0, 1000] {
            assert_eq!(run(curved(-70.0, 300.0), halvings), (0, vec![left_out]), "{halvings}");
        }
        // Only a handle of this one is behind the horizon.
        assert_eq!(run(curved(4.0, 20.0), 1000), (1, vec![]));
        assert_eq!(run(curved(4.0, 20.0), 0), (1, vec![spent]));
    }

    #[test]
    fn a_clip_group_is_measured_by_its_clip_and_a_blend_by_both_ends() {
        let small = square(0.0, 0.0, 10.0);
        let large = || Item::Path(square(-50.0, -50.0, 500.0));
        let clipped = Item::ClipGroup { clip: small.clone(), children: vec![large()] };
        assert_eq!(art_box(&[clipped]), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
        let blend = Item::Blend { ends: Box::new([Item::Path(small), Item::Path(square(80.0, 5.0, 10.0))]), steps: 3 };
        assert_eq!(art_box(&[blend]), Some(Rect::new(0.0, 0.0, 90.0, 15.0)));
        assert_eq!(art_box(&[Item::Group(Vec::new())]), None);
    }

    #[test]
    fn a_blend_keeps_its_steps_only_while_both_ends_can_be_drawn() {
        let end = |x: f64| Item::Path(square(x, 25.0, 5.0));
        let blend = |last: f64| Item::Blend { ends: Box::new([end(15.0), end(last)]), steps: 3 };
        let map = Projection::new(BOX, [[0.0, 100.0], [100.0, 55.0], [100.0, 45.0], [0.0, 0.0]]).expect("a convex shape");
        let (items, notes) = bend(&map, vec![blend(40.0)]);
        assert!(matches!(items.as_slice(), [Item::Blend { steps: 3, .. }]), "{items:?}");
        assert_eq!(notes, ["the steps of blends in perspective were spaced evenly"]);
        let without_steps = ["art too far outside its perspective envelope was left out", "blends in perspective were drawn without their steps"];
        let (items, notes) = bend(&map, vec![blend(0.0)]);
        assert!(matches!(items.as_slice(), [Item::Group(ends)] if ends.len() == 1), "{items:?}");
        assert_eq!(notes, without_steps);
        // Each group loses another square, so the two that are left do not belong together.
        let ends = [Item::Group(vec![end(0.0), end(15.0)]), Item::Group(vec![end(40.0), end(0.0)])];
        let (items, notes) = bend(&map, vec![Item::Blend { ends: Box::new(ends), steps: 3 }]);
        assert!(matches!(items.as_slice(), [Item::Group(ends)] if ends.len() == 2), "{items:?}");
        assert_eq!(notes, without_steps);
    }

    #[test]
    fn the_open_ends_of_a_blend_are_cut_in_the_same_pieces() {
        // The left side is ten times as high as the right side. A curve needs more pieces there.
        let map = Projection::new(BOX, [[0.0, 100.0], [100.0, 55.0], [100.0, 45.0], [0.0, 0.0]]).expect("a convex shape");
        let open = |x: f64, bend: f64| {
            let cubics = vec![[[x + bend, 20.0], [x + bend, 30.0], [x, 30.0]], [[x, 38.0]; 3]];
            Path { subpaths: vec![Subpath { start: [x, 20.0], cubics, closed: false }], ..square(0.0, 0.0, 1.0) }
        };
        let lengths = |ends: &[Item]| {
            let length = |end: &Item| if let Item::Path(path) = end { path.subpaths[0].cubics.len() } else { panic!("{end:?}") };
            ends.iter().map(length).collect::<Vec<_>>()
        };
        let (alone, _) = bend(&map, vec![Item::Path(open(12.0, 8.0)), Item::Path(open(45.0, 4.0))]);
        assert_ne!(lengths(&alone)[0], lengths(&alone)[1], "each path by itself takes the pieces it needs");
        let blend = |last: Path| Item::Blend { ends: Box::new([Item::Path(open(12.0, 8.0)), Item::Path(last)]), steps: 3 };
        let (items, _) = bend(&map, vec![blend(open(45.0, 4.0))]);
        let [Item::Blend { ends, steps: 3 }] = items.as_slice() else { panic!("{items:?}") };
        assert_eq!(lengths(&ends[..])[0], lengths(&ends[..])[1]);
        // The pieces of the curve follow the projection as closely as those of a path by itself.
        let Item::Path(first) = &ends[0] else { panic!("{ends:?}") };
        // The straight side after it has as many pieces.
        let (pieces, side) = first.subpaths[0].cubics.split_at(first.subpaths[0].cubics.len() / 2);
        let whole = CubicBez::new((12.0, 20.0), (20.0, 20.0), (20.0, 30.0), (12.0, 30.0));
        let mut from = point(first.subpaths[0].start);
        for (i, piece) in pieces.iter().enumerate() {
            let [a, b, end] = piece.map(point);
            let exact = point(shown(&map, whole.eval((i as f64 + 0.5) / pieces.len() as f64)));
            assert!(CubicBez::new(from, a, b, end).eval(0.5).distance(exact) < 0.011, "piece {i}");
            from = end;
        }
        assert!(close(pair(from), shown(&map, whole.p3)), "the corner is half way along the segments: {from:?}");
        assert!(side.iter().all(|&[a, b, end]| (a[0] - end[0]).abs() < 1e-9 && (b[0] - end[0]).abs() < 1e-9), "{side:?}");
        assert!(close(side[side.len() - 1][2], shown(&map, Point::new(12.0, 38.0))));
        // The other end has the straight side before the curve.
        let mut swapped = open(45.0, 4.0);
        swapped.subpaths[0].cubics = vec![[[45.0, 30.0]; 3], [[49.0, 30.0], [49.0, 38.0], [45.0, 38.0]]];
        let (items, _) = bend(&map, vec![blend(swapped)]);
        let [Item::Blend { ends, .. }] = items.as_slice() else { panic!("{items:?}") };
        let Item::Path(last) = &ends[1] else { panic!("{ends:?}") };
        let cubics = &last.subpaths[0].cubics;
        assert!(close(cubics[cubics.len() / 2 - 1][2], shown(&map, Point::new(45.0, 30.0))), "{cubics:?}");
        // With too few halvings the ends can be cut in different pieces.
        let (mut halvings, mut step_art) = (3, 10_000);
        let mut room = test_room();
        let mut bend = Bend::new(&map, &mut halvings, &mut step_art, &mut room);
        assert!(matches!(bend.items(vec![blend(open(45.0, 4.0))]).as_slice(), [Item::Group(_)]));
        assert!(bend.notes.contains("blends in perspective were drawn without their steps"));
    }

    #[test]
    fn a_blend_whose_ends_gain_segments_pays_for_them_in_every_step() {
        let map = slanted();
        let mut curved = square(10.0, 20.0, 20.0);
        curved.subpaths[0].cubics[0] = [[30.0, 40.0], [10.0, 40.0], [30.0, 20.0]];
        let run = |mut step_art: usize| {
            let mut geometry = 1000;
            let blend = Item::Blend { ends: Box::new([Item::Path(curved.clone()), Item::Path(curved.clone())]), steps: 10 };
            let items = Bend::new(&map, &mut geometry, &mut step_art, &mut test_room()).items(vec![blend]);
            (matches!(items.as_slice(), [Item::Blend { .. }]), step_art)
        };
        let (live, left) = run(10_000);
        assert!(live && left < 10_000, "{left}");
        assert_eq!(run(10_000 - left), (true, 0));
        assert!(!run(10_000 - left - 1).0);
    }

    fn stops() -> Vec<Stop> {
        let color = |r| Rgba { r, g: 0.0, b: 0.0, a: 1.0 };
        vec![Stop { offset: 0.0, color: color(0.0) }, Stop { offset: 1.0, color: color(1.0) }]
    }

    #[test]
    fn gradients_turn_with_the_shape_and_warn_only_in_a_real_perspective() {
        let mut path = square(20.0, 20.0, 20.0);
        path.stroke = Some(Stroke { color: stops()[0].color, width: 2.0, dash: Vec::new(), start_arrow: None, end_arrow: None });
        let with = |fill: Fill| Item::Path(Path { fill, ..path.clone() });
        let linear = Fill::Linear { angle: 0.0, start: [20.0, 30.0], end: [40.0, 30.0], stops: stops() };
        let radial = Fill::Radial { cx: 0.25, cy: 0.75, stops: stops() };
        // A quarter turn to the left, twice as large.
        let turned = Projection::new(BOX, [[40.0, 80.0], [40.0, 0.0], [0.0, 0.0], [0.0, 80.0]]).expect("a rectangle");
        let (items, notes) = bend(&turned, vec![with(linear.clone()), with(radial.clone())]);
        let [Item::Path(a), Item::Path(b)] = items.as_slice() else { panic!("{items:?}") };
        let Fill::Linear { angle, start, end, .. } = &a.fill else { panic!("{:?}", a.fill) };
        assert!((angle - 90.0).abs() < 1e-6 && close(*start, [20.0, 60.0]) && close(*end, [20.0, 20.0]), "{angle} {start:?} {end:?}");
        let Fill::Radial { cx, cy, .. } = &b.fill else { panic!("{:?}", b.fill) };
        assert!(close([*cx, *cy], [0.75, 0.75]), "{cx} {cy}");
        assert_eq!(a.stroke, path.stroke);
        assert_eq!(notes, ["strokes in perspective kept one width"]);

        let (items, notes) = bend(&slanted(), vec![with(linear), with(radial)]);
        assert_eq!(notes, ["gradients in perspective were approximated", "strokes in perspective kept one width"]);
        let [Item::Path(a), _] = items.as_slice() else { panic!("{items:?}") };
        let Fill::Linear { start, end, .. } = &a.fill else { panic!("{:?}", a.fill) };
        assert!(start[0] < end[0], "the first color stays on the left: {start:?} {end:?}");
    }

    #[test]
    fn tile_fills_take_the_slant_at_the_center_of_their_shape() {
        let tile = Arc::new(Tile { items: vec![Item::Path(square(0.0, 0.0, 10.0))], bounds: [0.0, 0.0, 10.0, 10.0] });
        let with = |xf| Item::Path(Path { fill: Fill::Tile { tile: Arc::clone(&tile), xf }, ..square(20.0, 20.0, 20.0) });
        let xf = [0.5, 0.0, 0.0, 0.5, 30.0, 30.0];
        let made = |items: &[Item]| {
            let [Item::Path(Path { fill: Fill::Tile { tile: shared, xf }, .. })] = items else { panic!("{items:?}") };
            assert!(Arc::ptr_eq(shared, &tile), "the art of the tile stays as it is");
            *xf
        };
        // A quarter turn to the left, twice as large.
        let turned = Projection::new(BOX, [[40.0, 80.0], [40.0, 0.0], [0.0, 0.0], [0.0, 80.0]]).expect("a rectangle");
        let (items, notes) = bend(&turned, vec![with(xf)]);
        let found = made(&items);
        let wanted = [0.0, -1.0, 1.0, 0.0, 20.0, 40.0];
        assert_eq!(found.len(), wanted.len());
        assert!(found.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-6), "{found:?}");
        assert!(notes.is_empty(), "{notes:?}");

        // The tile starts at the center of its shape, and goes where the projection takes that.
        let (items, notes) = bend(&slanted(), vec![with(xf)]);
        let [a, b, _, _, x, y] = made(&items);
        let center = Point::new(30.0, 30.0);
        assert!(close([x, y], shown(&slanted(), center)), "{x} {y}");
        let step = shown(&slanted(), center + Vec2::new(1e-4, 0.0));
        let right = [(step[0] - x) / 1e-4, (step[1] - y) / 1e-4].map(|v| v * 0.5);
        assert!((a - right[0]).abs() < 1e-3 && (b - right[1]).abs() < 1e-3 && b.abs() > 0.01, "{a} {b} {right:?}");
        assert_eq!(notes, ["tile fills in perspective were slanted and scaled, without their perspective"]);

        // A ten-thousandth of the size leaves too little of the tile to draw.
        let small = Projection::flat([1e-4, 0.0, 0.0, 0.0, 1e-4, 0.0]);
        let (items, notes) = bend(&small, vec![with(xf)]);
        assert!(matches!(items.as_slice(), [Item::Path(Path { fill: Fill::None, .. })]), "{items:?}");
        assert_eq!(notes, ["tile fills were left unfilled"]);
    }

    /// A radial gradient is drawn in circles that fill the longer side of the shape's box. A stretch or a
    /// slant makes them ellipses, and a turn that enlarges the box makes them too large.
    #[test]
    fn a_radial_gradient_that_is_stretched_or_slanted_warns_and_a_linear_one_does_not() {
        let with = |fill: Fill| vec![Item::Path(Path { fill, ..square(20.0, 20.0, 20.0) })];
        let linear = || with(Fill::Linear { angle: 0.0, start: [20.0, 30.0], end: [40.0, 30.0], stops: stops() });
        let radial = || with(Fill::Radial { cx: 0.5, cy: 0.5, stops: stops() });
        for (what, to, warns) in [
            ("twice as large", [[0.0, 40.0], [80.0, 40.0], [80.0, 0.0], [0.0, 0.0]], false),
            ("stretched", [[0.0, 20.0], [200.0, 20.0], [200.0, 0.0], [0.0, 0.0]], true),
            ("slanted", [[0.0, 20.0], [40.0, 20.0], [60.0, 0.0], [20.0, 0.0]], true),
            ("in a larger box after an eighth turn", [[0.0, 0.0], [40.0, 40.0], [60.0, 20.0], [20.0, -20.0]], true),
        ] {
            let map = Projection::new(BOX, to).expect("a parallelogram");
            assert_eq!(bend(&map, linear()).1, Vec::<&str>::new(), "{what}");
            assert_eq!(bend(&map, radial()).1, if warns { vec![ROUGH_GRADIENT] } else { vec![] }, "{what}");
        }
        // Without an envelope there is no perspective to warn about.
        assert_eq!(bend(&Projection::flat([5.0, 0.0, 0.0, 0.0, 1.0, 0.0]), radial()).1, Vec::<&str>::new());
    }

    #[test]
    fn placed_text_goes_with_a_clipping_path_that_cannot_be_drawn() {
        // The horizon is at x = 5.6.
        let map = Projection::new(BOX, [[0.0, 100.0], [100.0, 55.0], [100.0, 45.0], [0.0, 0.0]]).expect("a convex shape");
        let placed = || Item::Text(text(0.0, 0.0, None));
        let clipped = |clip| Item::ClipGroup { clip, children: vec![placed()] };
        let (mut halvings, mut step_art) = (0, 0);
        let mut room = test_room();
        let mut bend = Bend::new(&map, &mut halvings, &mut step_art, &mut room);
        let kept = bend.clips_of(vec![placed(), clipped(square(0.0, 25.0, 5.0)), clipped(square(20.0, 25.0, 5.0))]);
        let [bare, Item::ClipGroup { clip, children }] = kept.as_slice() else { panic!("{kept:?}") };
        assert!(*bare == placed() && *children == [placed()], "the text stays in its place: {kept:?}");
        assert!(close(clip.subpaths[0].start, shown(&map, Point::new(20.0, 25.0))), "{clip:?}");
        assert_eq!(bend.lost, 1);
        assert_eq!(bend.notes.into_iter().collect::<Vec<_>>(), ["art too far outside its perspective envelope was left out"]);
    }

    fn text(width: f64, height: f64, path: Option<Subpath>) -> Text {
        let runs = vec![TextRun { text: "Ink".into(), font: "Times".into(), size: 12.0, color: stops()[0].color, shape: None }];
        Text { x: 10.0, y: 20.0, width, height, axes: [1.0, 0.0, 0.0, 1.0], runs, path, baseline: None }
    }

    #[test]
    fn text_and_images_take_the_slant_at_their_center() {
        let map = slanted();
        let center = shown(&map, BOX.center());
        let file = crate::ImageFile::Stored(Arc::new(vec![1]));
        let image = Image { origin: [10.0, 20.0], right: [40.0, 0.0], down: [0.0, 20.0], size: [40.0, 20.0], color: None, transparent: false, file };
        let words = text(40.0, 20.0, None);
        assert_eq!(art_box(&[Item::Text(words.clone())]), Some(BOX));
        assert_eq!(art_box(&[Item::Image(image.clone())]), Some(BOX));
        let (items, notes) = bend(&map, vec![Item::Text(words), Item::Image(image)]);
        let [Item::Text(words), Item::Image(image)] = items.as_slice() else { panic!("{items:?}") };
        let [a, b, c, d] = words.axes;
        assert!(close([words.x + a * 20.0 + c * 10.0, words.y + b * 20.0 + d * 10.0], center), "{words:?}");
        // A small step to the right in the art, as the projection draws it.
        let step = shown(&map, BOX.center() + Vec2::new(1e-4, 0.0));
        let right = [(step[0] - center[0]) / 1e-4, (step[1] - center[1]) / 1e-4];
        assert!((a - right[0]).abs() < 1e-3 && (b - right[1]).abs() < 1e-3 && b.abs() > 0.01, "{words:?} {right:?}");
        let half = |i: usize| image.origin[i] + (image.right[i] + image.down[i]) / 2.0;
        assert!(close([half(0), half(1)], center), "{image:?}");
        assert_eq!(
            notes,
            [
                "images in perspective were slanted and scaled, without their perspective",
                "text in perspective was slanted and scaled, without its perspective"
            ]
        );
    }

    #[test]
    fn text_without_a_box_does_not_stretch_the_art_and_starts_in_the_envelope() {
        let lost = Text { x: -5000.0, y: 30.0, ..text(0.0, 0.0, None) };
        assert_eq!(art_box(&[Item::Text(lost.clone())]), None);
        let (items, _) = bend(&slanted(), vec![Item::Text(lost)]);
        let [Item::Text(found)] = items.as_slice() else { panic!("{items:?}") };
        assert!(close([found.x, found.y], [0.0, 50.0]), "{found:?}");
        let line = Subpath { start: [0.0, 0.0], cubics: vec![[[30.0, 10.0]; 3]], closed: false };
        let on_line = [Item::Text(text(0.0, 0.0, Some(line)))];
        assert_eq!(art_box(&on_line), Some(Rect::new(10.0, 20.0, 40.0, 30.0)));
        assert!(has_unsized_text(&on_line), "the letters reach out of the box of their line");
        assert!(!has_unsized_text(&[Item::Text(text(100.0, 100.0, None))]));
    }

    #[test]
    fn a_plain_transform_moves_art_without_approximating_it() {
        let mut path = square(20.0, 20.0, 20.0);
        path.subpaths[0].cubics[0] = [[30.0, 40.0], [10.0, 40.0], [40.0, 20.0]];
        path.fill = Fill::Radial { cx: 0.25, cy: 0.75, stops: stops() };
        let (same, notes) = bend(&Projection::flat(IDENTITY), vec![Item::Path(path.clone())]);
        assert!(notes.is_empty(), "{notes:?}");
        let [Item::Path(same)] = same.as_slice() else { panic!("{same:?}") };
        for (a, b) in same.subpaths[0].cubics.iter().flatten().zip(path.subpaths[0].cubics.iter().flatten()) {
            assert!(close(*a, *b), "{a:?} {b:?}");
        }
        assert_eq!(same.subpaths[0].cubics.len(), path.subpaths[0].cubics.len());
        let (moved, _) = bend(&Projection::flat([1.0, 0.0, 5.0, 0.0, 1.0, 7.0]), vec![Item::Text(text(0.0, 0.0, None))]);
        let [Item::Text(moved)] = moved.as_slice() else { panic!("{moved:?}") };
        assert!(close([moved.x, moved.y], [15.0, 27.0]), "{moved:?}");
    }
}
