//! How an area of flattened art is extended under the ones painted after it ([`Areas::extended`]).
//!
//! The areas share no area and meet along their edges. Each edge knows which area lies beyond it, so
//! the edges an area shares with those over it move outward, up to where these end. No path
//! operation is needed: the part that is added lies under other areas, so only how far it goes
//! matters, and not its exact outline. No edge moves further than halfway to another one of the
//! area's own, so those around a small area meet in its middle.

use std::ops::{Range, RangeInclusive};

use craft_geom::kurbo::{ParamCurveDeriv, Shape};
use craft_geom::{BezPath, CubicBez, FillRule, ParamCurve, PathData, Point, Rect, SubPath, Vec2};

mod growth;

pub(super) use growth::{Growth, MITER};

/// How far an area goes under the ones over it, in points: a pixel at 72 ppi.
pub(super) const REACH: f64 = 1.0;

/// Gaps up to twice this wide, in points, between areas that share an edge count as closed: their
/// outlines are fitted one by one to the arrangement's precision.
pub(super) const CLOSE: f64 = 0.02;

/// How far the straight lines that stand for a curve can be from it, in points.
const FLAT: f64 = 0.005;

/// The longest stretch of an edge, in points, that is looked at in one place only. Less than the
/// least margin an area keeps from an outer edge, so none lies between two places.
const STEP: f64 = 0.125;

/// The most steps one straight line is looked at in. Past them the steps are longer.
const MAX_STEPS: usize = 1 << 16;

/// How closely the place where the area beyond an edge changes is found, in points.
const FINE: f64 = 0.004;

/// An area that could go less than this far, in points, under the ones over it keeps its edge.
const LEAST: f64 = 0.02;

/// How far the outline under other areas can be from the places it is made of, in points.
const HIDDEN: f64 = 0.03;

/// How far before the middle of a hole, in points, each of its sides can end and still meet the other:
/// what stays between them is as wide as the outline there can be off.
const SEAM: f64 = HIDDEN / 2.0;

/// The largest radius, in points, of the spot that the sides of a round hole leave in its middle: each
/// goes up to a ninth less far there, as a line near it lies inside the curve. Less than the least
/// margin an area keeps from an outer edge, so nothing in such a spot is free.
const SPOT: f64 = 0.125;

/// The most straight lines the outlines of all areas are made into, which take a few hundred
/// megabytes.
pub(super) const MAX_LINES: usize = 1 << 21;

/// More lines than this are looked up in [`Cells`], and more areas near one in [`Columns`].
const FEW: usize = 64;

/// The most comparisons it takes, for each line of a contour, to look for other contours and walls near
/// it. That is a small part of the work of extending its edges. A contour with few lines gets a [`FEW`]
/// for each of the two, which is enough where they are not looked up in [`Cells`].
const CONTOUR_LOOKS: usize = 16;

/// The most comparisons it takes, for each area whose bounds come near those of another one, to look for
/// those with a line near it.
const OVER_LOOKS: usize = 256;

#[cfg(test)]
thread_local! {
    /// How many times [`Outline::roomy`] has looked for room around a contour on this thread.
    static ROOM_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The bounds of areas in columns or rows of the area they take up, each listed in every column it
/// reaches, to find those near a place without comparing all of them.
struct Columns {
    rows: bool,
    start: f64,
    width: f64,
    /// The bounds in each column, by where they start along it.
    lists: Vec<Vec<Along>>,
    /// Those that reach more than [`Self::LONG`] columns, which are in none of the `lists`.
    long: Vec<usize>,
}

/// One of the bounds listed in a column.
#[derive(Clone)]
struct Along {
    index: usize,
    /// Where it starts along the column.
    start: f64,
    /// How far along the column it and those listed before it reach.
    reach: f64,
}

impl Columns {
    /// The most columns that list the same bounds.
    const LONG: usize = 8;

    /// The most bounds in a column that are all compared. Two searches among them take about as many
    /// comparisons.
    const SHORT: usize = 10;

    /// The columns of `bounds`: across the shorter side when long ones along the longer side make
    /// that the cheaper way.
    fn new(bounds: &[Option<Rect>]) -> Self {
        let all = union(bounds);
        let rows = all.height() > all.width();
        let columns = Self::along(rows, all, bounds);
        if columns.long.is_empty() {
            return columns;
        }
        let other = Self::along(!rows, all, bounds);
        if other.cost() < columns.cost() { other } else { columns }
    }

    /// About how many comparisons it takes at most to find what is near each of the bounds in turn.
    fn cost(&self) -> u64 {
        let long = self.long.len() as u64;
        let lists = self.lists.iter().map(|list| list.len() as u64);
        let (all, each) = lists.fold((long, 0), |(all, each), n| (all + n, each + n * (n + long)));
        each + long * all
    }

    /// The columns (or `rows`) of `bounds`, which lie in `all`.
    fn along(rows: bool, all: Rect, bounds: &[Option<Rect>]) -> Self {
        let listed = || bounds.iter().enumerate().filter_map(|(i, b)| b.map(|b| (i, b)));
        let count = listed().count().isqrt().max(1);
        let (start, length) = if rows { (all.y0, all.height()) } else { (all.x0, all.width()) };
        let mut columns = Self { rows, start, width: length / count as f64, lists: vec![vec![]; count], long: vec![] };
        for (i, b) in listed() {
            let reached = columns.reached(b);
            if reached.end() - reached.start() >= Self::LONG {
                columns.long.push(i);
                continue;
            }
            let (start, reach) = columns.along_column(b);
            for list in columns.lists.get_mut(reached).into_iter().flatten() {
                list.push(Along { index: i, start, reach });
            }
        }
        for list in &mut columns.lists {
            list.sort_by(|a, b| a.start.total_cmp(&b.start));
            let mut furthest = f64::NEG_INFINITY;
            for b in list {
                furthest = furthest.max(b.reach);
                b.reach = furthest;
            }
        }
        columns
    }

    /// Where `r` starts and ends along the columns.
    fn along_column(&self, r: Rect) -> (f64, f64) {
        if self.rows { (r.x0, r.x1) } else { (r.y0, r.y1) }
    }

    /// The columns that `r` reaches: the first or the last one for what lies outside of them.
    fn reached(&self, r: Rect) -> RangeInclusive<usize> {
        let (lo, hi) = if self.rows { (r.y0, r.y1) } else { (r.x0, r.x1) };
        let last = self.lists.len().saturating_sub(1);
        let column = |v: f64| if self.width > 0.0 { (((v - self.start) / self.width).max(0.0) as usize).min(last) } else { 0 };
        column(lo)..=column(hi).max(column(lo))
    }

    /// The indices whose bounds in `bounds` meet `reach`, in ascending order. Each comparison takes one
    /// of `work`, those of the searches included. When that is too little, it is used up and none are
    /// found.
    fn near(&self, reach: Rect, bounds: &[Option<Rect>], work: &mut usize) -> Vec<usize> {
        let meets = |i: &usize| bounds.get(*i).copied().flatten().is_some_and(|b| meet(reach, b));
        let (from, to) = self.along_column(reach);
        let mut found = vec![];
        for list in self.lists.get(self.reached(reach)).into_iter().flatten() {
            let (mut there, mut searches) = (list.as_slice(), 0);
            if list.len() > Self::SHORT {
                let mut compared = |before: bool| {
                    searches += 1;
                    before
                };
                // Those before the first one end before `reach`, and those after the last one start after it.
                let first = list.partition_point(|b| compared(b.reach < from));
                there = list.get(first..list.partition_point(|b| compared(b.start <= to))).unwrap_or_default();
            }
            if !spend(work, searches + there.len()) {
                return vec![];
            }
            found.extend(there.iter().map(|b| b.index).filter(meets));
        }
        if !spend(work, self.long.len()) {
            return vec![];
        }
        found.extend(self.long.iter().copied().filter(meets));
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// The bounds of all of `bounds`.
fn union(bounds: &[Option<Rect>]) -> Rect {
    bounds.iter().flatten().copied().reduce(|a, b| a.union(b)).unwrap_or_default()
}

/// Whether `a` and `b` overlap or touch. Either can be a line or a point.
pub(super) fn meet(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// `items`, `most` at most, in a list that is made only once and never moved to a larger one.
fn with_room<T>(most: usize, items: impl Iterator<Item = T>) -> Vec<T> {
    let mut list = Vec::with_capacity(most);
    list.extend(items);
    list
}

/// Takes `n` of `work`. When there is less, all of it is used up.
pub(super) fn spend(work: &mut usize, n: usize) -> bool {
    let left = work.checked_sub(n);
    *work = left.unwrap_or(0);
    left.is_some()
}

/// What `find` gives with `most` of `work`. It gets one more than that when there is as much, so that
/// nothing is left only when it needs more.
fn with_most<T>(most: usize, work: &mut usize, find: impl FnOnce(&mut usize) -> T) -> T {
    let mut left = most.saturating_add(1).min(*work);
    *work -= left;
    let found = find(&mut left);
    *work += left;
    found
}

/// Straight lines in the square cells of a grid, each listed in every cell it crosses, to find those
/// near a place, or around it, without comparing all of them.
struct Cells {
    start: Point,
    size: f64,
    columns: usize,
    lists: Vec<Vec<usize>>,
    /// How often the lines wind around the middle of each cell ([`Self::wind`]).
    winding: Vec<i32>,
}

impl Cells {
    /// The cells of `lines`, about as many as there are lines, and none smaller than the mean
    /// length of these, so that a line is in few of them.
    fn new(lines: &[(Point, Point)]) -> Self {
        Self::listing(lines.iter().enumerate().map(|(i, l)| (i, *l)), 0.0)
    }

    /// The cells of the lines of all `outlines`, no smaller than `least`. Each lists the outlines that have
    /// a line in it instead of the lines.
    fn of_areas(outlines: &[Outline], least: f64) -> Self {
        Self::listing(outlines.iter().enumerate().flat_map(|(i, outline)| outline.lines.iter().map(move |l| (i, (l.a, l.b)))), least)
    }

    /// The cells of `lines`, no smaller than `least`. Each line is listed by the number given with it: these
    /// are in ascending order, and a cell lists each of them once.
    fn listing(lines: impl Iterator<Item = (usize, (Point, Point))> + Clone, least: f64) -> Self {
        let all = lines.clone().map(|(_, (a, b))| Rect::from_points(a, b)).reduce(|a, b| a.union(b)).unwrap_or_default();
        let (count, length) = lines.clone().fold((0_usize, 0.0), |(n, length), (_, (a, b))| (n + 1, length + a.distance(b)));
        let n = count.max(1) as f64;
        let size = (all.area() / n).sqrt().max(length / n).max(all.width().max(all.height()) / n).max(least);
        let size = if size.is_finite() && size > 0.0 { size } else { 1.0 };
        // Off the edges of the art, so that no line that runs along them lies in the middle of cells.
        let start = Point::new(all.x0 - 0.137 * size, all.y0 - 0.137 * size);
        let count = |length: f64| (length / size).ceil() as usize + 1;
        let (columns, rows) = (count(all.width()), count(all.height()));
        let mut cells = Self { start, size, columns, lists: vec![vec![]; columns * rows], winding: vec![] };
        for (i, (a, b)) in lines {
            let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
            // A little more than each cell, so that rounding puts no line beside its cell.
            let more = 1e-6 * size;
            for row in cells.place(a.y - more, start.y, rows)..=cells.place(b.y + more, start.y, rows) {
                let top = start.y + size * row as f64;
                let at = |y: f64| if b.y > a.y { a.x + ((y - a.y) / (b.y - a.y)).clamp(0.0, 1.0) * (b.x - a.x) } else { a.x };
                let (from, to) = if b.y > a.y { (at(top - more), at(top + size + more)) } else { (a.x, b.x) };
                let across = cells.place(from.min(to) - more, start.x, columns)..=cells.place(from.max(to) + more, start.x, columns);
                for list in cells.lists.get_mut(row * columns + across.start()..=row * columns + across.end()).into_iter().flatten() {
                    if list.last() != Some(&i) {
                        list.push(i);
                    }
                }
            }
        }
        cells
    }

    /// Which of `count` columns or rows from `start` on `v` is in: the first or the last one for what
    /// lies outside of them.
    fn place(&self, v: f64, start: f64, count: usize) -> usize {
        (((v - start) / self.size).max(0.0) as usize).min(count.saturating_sub(1))
    }

    fn rows(&self) -> usize {
        self.lists.len() / self.columns.max(1)
    }

    /// The lists of the cells that `reach` meets.
    fn lists_in(&self, reach: Rect) -> impl Iterator<Item = &Vec<usize>> {
        let across = self.place(reach.x0, self.start.x, self.columns)..=self.place(reach.x1, self.start.x, self.columns);
        let down = self.place(reach.y0, self.start.y, self.rows())..=self.place(reach.y1, self.start.y, self.rows());
        down.flat_map(move |row| self.lists.get(row * self.columns + across.start()..=row * self.columns + across.end()).into_iter().flatten())
    }

    /// Whether `test` is true for a line listed in the cells that `reach` meets. Each cell and each line in
    /// one takes one of `work`, up to the cell where one is found. `false` when that is too little.
    fn any(&self, reach: Rect, work: &mut usize, test: impl Fn(usize) -> bool) -> bool {
        self.lists_in(reach).map_while(|list| spend(work, 1 + list.len()).then_some(list)).any(|list| list.iter().any(|i| test(*i)))
    }

    /// The lines listed in the cells that `reach` meets, in ascending order. Each cell and each line
    /// in one takes one of `work`: when that is too little, it is used up and none are found.
    fn near(&self, reach: Rect, work: &mut usize) -> Vec<usize> {
        let mut found = vec![];
        for list in self.lists_in(reach) {
            if !spend(work, 1 + list.len()) {
                return vec![];
            }
            found.extend_from_slice(list);
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The middle of the cell in `column` and `row`.
    fn middle(&self, column: usize, row: usize) -> Point {
        self.start + Vec2::new(column as f64 + 0.5, row as f64 + 0.5) * self.size
    }

    /// Works out how often `lines`, which make closed contours, wind around the middle of each cell.
    fn wind(&mut self, lines: &[(Point, Point)]) {
        let mut winding = Vec::with_capacity(self.lists.len());
        for (row, lists) in self.lists.chunks(self.columns.max(1)).enumerate() {
            let y = self.middle(0, row).y;
            let mut listed: Vec<usize> = lists.iter().flatten().copied().collect();
            listed.sort_unstable();
            listed.dedup();
            // The turns of the lines that pass to the right of the middle of a column and to the left of
            // the next one's.
            let mut turns = vec![0; lists.len()];
            for l in listed.iter().filter_map(|i| lines.get(*i)) {
                let (a, b) = *l;
                if (a.y <= y) == (b.y <= y) {
                    continue;
                }
                let right = |column: usize| to_the_right(*l, self.middle(column, row)) != 0;
                let x = a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x);
                // Rounding can put the place where it crosses in the column beside.
                let mut after = self.place(x, self.start.x, self.columns);
                while after > 0 && !right(after) {
                    after -= 1;
                }
                while after + 1 < self.columns && right(after + 1) {
                    after += 1;
                }
                if let Some(t) = turns.get_mut(after) {
                    *t += to_the_right(*l, self.middle(after, row));
                }
            }
            let mut around = 0;
            for t in turns.iter_mut().rev() {
                around += *t;
                *t = around;
            }
            winding.extend(turns);
        }
        self.winding = winding;
    }

    /// How often `lines` wind around `p`: as often as around the middle of its cell, but for those
    /// between the two. Each line looked at takes one of `work`.
    fn winding(&self, p: Point, lines: &[Line], work: &mut usize) -> i32 {
        let (column, row) = (self.place(p.x, self.start.x, self.columns), self.place(p.y, self.start.y, self.rows()));
        let cell = row * self.columns + column;
        let (Some(list), Some(around)) = (self.lists.get(cell), self.winding.get(cell)) else { return 0 };
        if !spend(work, 1 + list.len()) {
            return 0;
        }
        let c = self.middle(column, row);
        // First along the row to below or above the middle, and then up or down to it.
        let turn = Point::new(c.x, p.y);
        let between = list.iter().filter_map(|i| lines.get(*i)).map(|l| (l.a, l.b));
        around + between.map(|l| to_the_right(l, p) - to_the_right(l, turn) + above(l, turn) - above(l, c)).sum::<i32>()
    }
}

/// Whether `p` lies on the left of the line from `a` to `b` with the y axis pointing up. A point on
/// it counts as a little further along the x axis, and along the y axis by far less than that.
fn on_the_left((a, b): (Point, Point), p: Point) -> bool {
    let d = b - a;
    match d.cross(p - a) {
        0.0 if d.y != 0.0 => d.y < 0.0,
        0.0 => d.x > 0.0,
        side => side > 0.0,
    }
}

/// How often the line `l` goes around `p` on its right: 1 when it goes up there in terms of the y
/// axis, -1 when it goes down, and 0 when it doesn't pass there.
fn to_the_right(l: (Point, Point), p: Point) -> i32 {
    let (a, b) = l;
    let up = a.y <= p.y;
    if up == (b.y <= p.y) || a.x.max(b.x) <= p.x {
        return 0;
    }
    if a.x.min(b.x) > p.x || on_the_left(l, p) == up {
        return if up { 1 } else { -1 };
    }
    0
}

/// The same for a line that passes above `p` in terms of the y axis. Together the two tell how a
/// winding changes along a path with a corner, since both see a point on the same side of a line.
fn above(l: (Point, Point), p: Point) -> i32 {
    let (a, b) = l;
    let right = a.x <= p.x;
    if right == (b.x <= p.x) || a.y.max(b.y) <= p.y {
        return 0;
    }
    if a.y.min(b.y) > p.y || on_the_left(l, p) != right {
        return if right { -1 } else { 1 };
    }
    0
}

/// One segment of an outline.
struct Curve {
    cubic: CubicBez,
    /// Whether it is a straight line, which its handles then divide in three.
    straight: bool,
}

impl Curve {
    /// The part of it between two places, added to `path`, which ends where it starts.
    fn draw(&self, (from, to): (f64, f64), path: &mut BezPath) {
        let part = if (from, to) == (0.0, 1.0) { self.cubic } else { self.cubic.subsegment(from..to) };
        if self.straight { path.line_to(part.p3) } else { path.curve_to(part.p1, part.p2, part.p3) }
    }

    /// The direction it runs in at `t`, zero when it has none.
    fn direction(&self, t: f64) -> Vec2 {
        let along = |v: Vec2| Some(v / v.hypot()).filter(|v| v.is_finite());
        // A handle on its anchor leaves the end of a curve without a tangent of its own.
        let beside = || self.cubic.eval((t + 1e-3).min(1.0)) - self.cubic.eval((t - 1e-3).max(0.0));
        let tangent = self.cubic.deriv().eval(t).to_vec2();
        along(tangent).filter(|_| tangent.hypot() > 1e-9).or_else(|| along(beside())).unwrap_or_default()
    }

    /// How far behind the edge at both ends of its part `t` something has to lie to be ahead of no place on that
    /// part, also when it is up to `margin` beside the way out from there. Infinite for a part that can turn by
    /// 60 degrees or more.
    fn behind(&self, t: (f64, f64), margin: f64) -> f64 {
        let part = self.cubic.subsegment(t.0..t.1);
        // The curve runs in directions between these three, and it is no longer than they are together.
        let ways = [part.p1 - part.p0, part.p2 - part.p1, part.p3 - part.p2];
        let length: f64 = ways.iter().map(|way| way.hypot()).sum();
        let [a, b, c] = ways.map(|way| way / way.hypot());
        // A handle on its anchor gives no direction: `max` leaves out what is not a number.
        let turn = [a - b, b - c, a - c].iter().map(|v| v.hypot()).fold(0.0, f64::max);
        // No place is further than half the length from the nearer end.
        if turn < 1.0 { (length / 2.0 + margin) * turn } else { f64::INFINITY }
    }
}

/// A straight line that stands for a part of a curve.
struct Line {
    curve: usize,
    t: (f64, f64),
    a: Point,
    b: Point,
}

impl Line {
    /// The direction out of an area whose outline runs clockwise.
    fn outward(&self) -> Vec2 {
        let along = (self.b - self.a).normalize();
        Vec2::new(along.y, -along.x)
    }
}

/// The outline of an area in straight lines.
#[derive(Default)]
struct Outline {
    curves: Vec<Curve>,
    lines: Vec<Line>,
    /// The lines of each contour.
    contours: Vec<Range<usize>>,
    /// Whether each contour goes around a hole. Those run the other way than the outline as a whole.
    holes: Vec<bool>,
    /// The cells the lines lie in when there are more than a [`FEW`].
    cells: Option<Cells>,
    bounds: Option<Rect>,
    /// Turns the direction of the outline into the side that points out of the area.
    outward: f64,
}

/// How many straight lines `cubic` is made into, to keep them within [`FLAT`] of it.
fn steps(cubic: CubicBez) -> usize {
    let bend = |a: Point, b: Point, c: Point| ((a - b) + (c - b)).hypot();
    let most = bend(cubic.p0, cubic.p1, cubic.p2).max(bend(cubic.p1, cubic.p2, cubic.p3));
    ((0.75 * most / FLAT).sqrt().ceil() as usize).max(1)
}

impl Outline {
    /// The outline of `path`. One with a coordinate that isn't finite has no lines. `None` when it
    /// takes more than `most_lines`, which are counted before any of them is made, and when the
    /// operation is cancelled.
    fn new(path: &PathData, most_lines: usize) -> Option<Self> {
        let segments = |sp: &SubPath| 0..if sp.anchors.len() > 1 { sp.anchors.len() } else { 0 };
        let mut needed = 0_usize;
        for sp in &path.subpaths {
            for i in segments(sp) {
                let cubic = sp.segment(i);
                if !cubic.is_finite() {
                    return Some(Self::default());
                }
                needed = needed.saturating_add(if sp.segment_is_line(i) { 1 } else { steps(cubic) });
            }
        }
        if needed > most_lines {
            return None;
        }
        let (mut curves, mut lines, mut contours) = (vec![], vec![], vec![]);
        for sp in &path.subpaths {
            let first = lines.len();
            for i in segments(sp) {
                if vectorcraft_doc::cancel::is_cancelled() {
                    return None;
                }
                let mut cubic = sp.segment(i);
                let straight = sp.segment_is_line(i);
                let steps = if straight { 1 } else { steps(cubic) };
                if straight {
                    (cubic.p1, cubic.p2) = (cubic.p0.lerp(cubic.p3, 1.0 / 3.0), cubic.p0.lerp(cubic.p3, 2.0 / 3.0));
                }
                let mut from = (0.0, cubic.p0);
                for k in 1..=steps {
                    let t = k as f64 / steps as f64;
                    let to = (t, if k == steps { cubic.p3 } else { cubic.eval(t) });
                    if from.1 != to.1 {
                        lines.push(Line { curve: curves.len(), t: (from.0, to.0), a: from.1, b: to.1 });
                        from = to;
                    }
                }
                curves.push(Curve { cubic, straight });
            }
            contours.push(first..lines.len());
        }
        if !lines.iter().all(|l| l.a.is_finite() && l.b.is_finite()) {
            lines.clear();
            contours.clear();
        }
        let bounds = lines.iter().map(|l| Rect::from_points(l.a, l.b)).reduce(|a, b| a.union(b));
        let cells = (lines.len() > FEW).then(|| {
            let ends: Vec<_> = lines.iter().map(|l| (l.a, l.b)).collect();
            let mut cells = Cells::new(&ends);
            cells.wind(&ends);
            cells
        });
        let areas: Vec<f64> = path.subpaths.iter().map(|sp| sp.signed_area()).collect();
        let outward = if areas.iter().sum::<f64>() < 0.0 { -1.0 } else { 1.0 };
        let holes = areas.iter().map(|area| area * outward < 0.0).collect();
        Some(Self { curves, lines, contours, holes, cells, bounds, outward })
    }

    /// Whether `p` lies in the area. Each line looked at takes one of `work`.
    fn holds(&self, p: Point, work: &mut usize) -> bool {
        self.winding(p, work) != 0
    }

    /// How often the outline goes around `p`. Each line looked at takes one of `work`.
    fn winding(&self, p: Point, work: &mut usize) -> i32 {
        if !self.bounds.is_some_and(|b| meet(b, Rect::from_points(p, p))) {
            return 0;
        }
        match &self.cells {
            Some(cells) => cells.winding(p, &self.lines, work),
            None if spend(work, self.lines.len()) => self.lines.iter().map(|l| to_the_right((l.a, l.b), p)).sum(),
            None => 0,
        }
    }

    /// Whether a line of the outline comes near `window`. Each line looked at takes one of `work`, up to the
    /// first ones found.
    fn meets(&self, window: Rect, work: &mut usize) -> bool {
        let near = |l: &Line| meet(window, Rect::from_points(l.a, l.b));
        match &self.cells {
            Some(cells) => cells.any(window, work, |i| self.lines.get(i).is_some_and(near)),
            None => spend(work, self.lines.len()) && self.lines.iter().any(near),
        }
    }

    /// Whether `test` is true for a line of the outline that comes near `window`, given with its place in
    /// the list. Each line looked at takes one of `work`.
    fn any_near(&self, window: Rect, work: &mut usize, test: impl Fn(usize, &Line) -> bool) -> bool {
        let found = |(i, l): (usize, &Line)| meet(window, Rect::from_points(l.a, l.b)) && test(i, l);
        match &self.cells {
            Some(cells) => cells.near(window, work).into_iter().filter_map(|i| Some((i, self.lines.get(i)?))).any(found),
            None => spend(work, self.lines.len()) && self.lines.iter().enumerate().any(found),
        }
    }

    /// The lines of `contour`.
    fn lines_of(&self, contour: usize) -> &[Line] {
        self.contours.get(contour).and_then(|lines| self.lines.get(lines.clone())).unwrap_or_default()
    }

    /// The bounds of `contour`, `None` when it has no lines.
    fn bounds_of(&self, contour: usize) -> Option<Rect> {
        self.lines_of(contour).iter().map(|l| Rect::from_points(l.a, l.b)).reduce(|a, b| a.union(b))
    }

    /// The contour that `line` is a part of, given with its place in the list.
    fn contour_of(&self, line: usize) -> usize {
        self.contours.partition_point(|lines| lines.end <= line)
    }

    /// Whether `contour` goes around a hole.
    fn is_hole(&self, contour: usize) -> bool {
        self.holes.get(contour).is_some_and(|hole| *hole)
    }

    /// The point of `curve` at `t` and the direction out of the area there.
    fn side(&self, curve: usize, t: f64) -> (Point, Vec2) {
        let Some(c) = self.curves.get(curve) else { return Default::default() };
        let d = c.direction(t);
        (c.cubic.eval(t), Vec2::new(d.y, -d.x) * self.outward)
    }

    /// How much of the straight way from `a` to `b`, between 0 and 1, comes before the first line of the
    /// outline that meets it or all but meets it. The outline goes around all of the places on that part
    /// equally often. Less when it takes more than `most` of `work` to find the line, and 0 for an outline
    /// that takes less work to look at step by step: one without cells, or with cells no longer than two
    /// [`STEP`]s.
    fn clear(&self, a: Point, b: Point, most: usize, work: &mut usize) -> f64 {
        /// How near a line can come to the way, in points: more than rounding can move either.
        const TOUCH: f64 = 1e-6;
        self.clear_by(a, b, TOUCH, most, work)
    }

    /// How many of the `steps` from `a` to `b` come before the first line of the outline ([`Self::clear`]).
    /// Unless the steps are `straight`, they go along a line of a curve: the places between are then within
    /// twice [`FLAT`] of the straight way, and less than a step from where they are on it.
    fn clear_steps(&self, a: Point, b: Point, steps: usize, straight: bool, most: usize, work: &mut usize) -> usize {
        let clear = if straight { self.clear(a, b, most, work) } else { self.clear_by(a, b, 2.0 * FLAT, most, work) };
        let count = (clear * steps as f64) as usize;
        if straight || clear >= 1.0 { count } else { count.saturating_sub(1) }
    }

    /// [`Self::clear`] up to the first line that comes as near as `touch` to the way.
    fn clear_by(&self, a: Point, b: Point, touch: f64, most: usize, work: &mut usize) -> f64 {
        let Some(cells) = self.cells.as_ref().filter(|cells| cells.size > 2.0 * STEP) else { return 0.0 };
        // The way is followed in parts no longer than a cell, so only the cells along it are looked at.
        let parts = (a.distance(b) / cells.size).ceil().max(1.0) as usize;
        let place = |i: usize| a.lerp(b, i as f64 / parts as f64);
        let free = |i: usize, left: &mut usize| {
            let (from, to) = (place(i), place(i + 1));
            let window = Rect::from_points(from, to).inflate(touch, touch);
            !self.any_near(window, left, |_, l| apart((l.a, l.b), (from, to)) <= touch) && *left > 0
        };
        with_most(most, work, |left| (0..parts).take_while(|i| free(*i, left)).count()) as f64 / parts as f64
    }

    /// Whether `contour` goes around a hole that is less than twice [`REACH`] wide across its longest
    /// line, so that no place in it is as far as the reach from its edges. `false` when one of `walls`
    /// or an island of the area comes near the hole: an island can lie in it and have a hole of its own.
    fn narrow_hole(&self, contour: usize, walls: &Walls, work: &mut usize) -> bool {
        let lines = self.lines_of(contour);
        if lines.is_empty() || !self.is_hole(contour) || !spend(work, lines.len()) {
            return false;
        }
        let longest = lines.iter().map(|l| l.b - l.a).max_by(|a, b| a.hypot2().total_cmp(&b.hypot2())).unwrap_or_default();
        let across = lines.iter().map(|l| longest.normalize().cross(l.a.to_vec2()));
        let (lo, hi) = across.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
        if hi - lo >= 2.0 * REACH {
            return false;
        }
        let bounds = self.bounds_of(contour).unwrap_or_default();
        let island = |line: usize| !self.is_hole(self.contour_of(line));
        let most = (lines.len() * CONTOUR_LOOKS).max(2 * FEW);
        with_most(most, work, |left| !self.any_near(bounds, left, |i, _| island(i)) && walls.leave(bounds, left) && *left > 0)
    }

    /// Whether each edge of `contour` can go as far as [`REACH`] with nothing in its way: the contour turns
    /// one way, a circle of more than that radius fits into a hole at the ends of each of its lines, and no
    /// wall and no other contour of the area is near. `false` when it takes more than [`CONTOUR_LOOKS`]
    /// comparisons for each line to find out.
    fn roomy(&self, contour: usize, walls: &Walls, work: &mut usize) -> bool {
        /// The radius of the circles, in points. One of [`REACH`] then also fits between the ends of a line.
        const ROOM: f64 = 1.125 * REACH;
        /// A little more than how far from an edge a line can be and still meet it ([`goes`]), in points.
        const FAR: f64 = REACH + 2.0 * SEAM;
        /// The longest line of a hole, in points. The new outline goes through places between the ends of a
        /// longer one.
        const LONGEST: f64 = 0.75 * REACH;
        /// The least cosine of the angle between a line and the curve it stands for. The new outline goes
        /// through places between the ends of a line that bends more.
        const BEND: f64 = 0.99;
        /// How far rounding can move a place, in points.
        const TOUCH: f64 = 1e-6;
        #[cfg(test)]
        ROOM_CHECKS.set(ROOM_CHECKS.get() + 1);
        let lines = self.lines_of(contour);
        if lines.len() < 3 || !spend(work, lines.len()) {
            return false;
        }
        let hole = self.is_hole(contour);
        // Whether the circle of radius `room` that touches a hole at the place `p` lies beyond the line that
        // touches it at `q`. Each place has the direction out of the area. The places of an outline that
        // turns outward all lie behind such a line.
        let clear = |(p, out): (Point, Vec2), (q, beyond): (Point, Vec2), room: f64| {
            let ahead = (p - q).dot(beyond);
            if hole { ahead + TOUCH >= room * (1.0 - out.dot(beyond)) } else { ahead <= TOUCH }
        };
        let ends: Vec<_> = lines.iter().map(|l| (self.side(l.curve, l.t.0), self.side(l.curve, l.t.1))).collect();
        let neighbors = ends.iter().cycle().skip(ends.len() - 1).zip(ends.iter().cycle().skip(1));
        // How often the direction out of the area changes between left and right: twice for each time around.
        let mut changes = 0;
        for ((l, (from, to)), (before, after)) in lines.iter().zip(&ends).zip(neighbors) {
            let side = (l.a, l.outward() * self.outward);
            let straight = from.1.dot(side.1) >= BEND && to.1.dot(side.1) >= BEND;
            let long = hole && l.a.distance(l.b) > LONGEST;
            let fits = [(from, to), (to, from), (&before.1, from)].iter().all(|(p, q)| clear(**p, **q, ROOM));
            if long || !straight || !fits || !clear(before.0, side, FAR) || !clear(after.1, side, FAR) {
                return false;
            }
            let left = |place: &(Point, Vec2)| place.1.x < 0.0;
            changes += usize::from(left(from) != left(to)) + usize::from(left(&before.1) != left(from));
        }
        if changes != 2 {
            return false;
        }
        let bounds = self.bounds_of(contour).unwrap_or_default();
        // A hole gains only what lies in it. An outline goes no further than halfway to another contour.
        let gain = if hole { 0.0 } else { 2.0 * FAR };
        let middle = bounds.center();
        let far = lines.iter().map(|l| l.a.distance(middle)).fold(0.0, f64::max) + gain;
        let near = |i: usize, l: &Line| self.contour_of(i) != contour && beside(middle, l.a, l.b) < far;
        let most = (lines.len() * CONTOUR_LOOKS).max(2 * FEW);
        with_most(most, work, |left| walls.near(bounds, left).is_empty() && !self.any_near(bounds.inflate(gain, gain), left, near) && *left > 0)
    }
}

/// The outline of a clipping path, to find the art that lies wholly outside or inside it.
pub(super) struct ClipReach(Outline);

impl ClipReach {
    /// The outline of `path`, whose lines are taken from `most_lines`. `None` when it takes more or has
    /// none.
    pub(super) fn new(path: &PathData, most_lines: &mut usize) -> Option<Self> {
        let outline = Outline::new(path, *most_lines).filter(|outline| !outline.lines.is_empty())?;
        *most_lines = most_lines.saturating_sub(outline.lines.len());
        Some(Self(outline))
    }

    /// Whether all of `r` lies outside the clipping path, whatever its fill rule, and further from it
    /// than the outlines can be off. Each line looked at takes one of `work`: `false` when that runs out.
    pub(super) fn misses(&self, r: Rect, work: &mut usize) -> bool {
        if !self.0.bounds.is_some_and(|b| meet(b, r.inflate(CLOSE, CLOSE))) {
            return true;
        }
        let outside = !self.crosses(r, work) && !self.0.holds(r.center(), work);
        outside && *work > 0
    }

    /// Whether all of `r` lies inside the clipping path by its fill rule `rule`, and further from its
    /// outline than that can be off.
    pub(super) fn surrounds(&self, r: Rect, rule: FillRule) -> bool {
        let mut work = usize::MAX;
        let inside = |winding: i32| if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
        !self.crosses(r, &mut work) && inside(self.0.winding(r.center(), &mut work))
    }

    /// Whether a line of the outline comes as near `r` as the outlines can be off, or lies in it.
    fn crosses(&self, r: Rect, work: &mut usize) -> bool {
        let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(Point::from);
        self.0.any_near(r.inflate(CLOSE, CLOSE), work, |_, l| within((l.a, l.b), &corners, CLOSE))
    }
}

/// A part of an outline with the same area beyond all of it.
struct Edge {
    contour: usize,
    line: usize,
    curve: usize,
    t: (f64, f64),
    /// Its ends: a straight line between them stands for it.
    a: Point,
    b: Point,
    /// The area beyond it, the edge's own one across a gap in it, or `None` when there is none.
    beyond: Option<usize>,
}

/// The areas of flattened art, in paint order.
pub(super) struct Areas {
    outlines: Vec<Outline>,
    /// The line of type each is a part of: those of different lines have nothing to do with each
    /// other, and can overlap.
    line: Vec<usize>,
    /// The areas from this one on hide what is under them.
    first_opaque: usize,
    /// How far an area stays from the outer edge of those over it, in points.
    margin: f64,
    bounds: Vec<Option<Rect>>,
    index: Columns,
    edges: Vec<Found>,
    /// Which areas have a line in which place ([`Cells::of_areas`]), made when it is first needed.
    together: Option<Cells>,
}

/// The edges of an area.
enum Found {
    /// Not worked out yet.
    Open,
    Edges {
        edges: Vec<Edge>,
        /// The cells they lie in when there are more than a [`FEW`].
        cells: Option<Cells>,
    },
    /// It takes more work to find them than there was, which was this much.
    TooMany(usize),
}

/// A part of the new outline of an area.
enum Piece {
    /// The part of a curve between two places, as it is.
    Kept { curve: usize, t: (f64, f64) },
    /// An edge that goes under other areas.
    Under(Strip),
}

/// A place that the outline under other areas goes through, or by.
#[derive(Clone, Copy)]
struct Spot {
    p: Point,
    /// How far from it the outline can pass.
    off: f64,
    /// Whether another side of the same contour comes as far as this place and meets it there.
    met: bool,
}

impl Spot {
    /// The place `p`, which is `depth` away from the part of the outline that shows. The outline
    /// passes near enough to stay under the other areas: less than halfway to that part.
    fn new(p: Point, depth: f64) -> Self {
        Self { p, off: (depth / 2.0).clamp(1e-3, HIDDEN), met: false }
    }
}

/// What an edge gains under the areas over it.
struct Strip {
    line: usize,
    curve: usize,
    t: (f64, f64),
    /// Places along the edge, and how far out from each of them it goes.
    base: Vec<Point>,
    top: Vec<Spot>,
    /// The gap between the edge and what lies beyond it, which stays open.
    gap: f64,
}

/// What lies between two strips that meet at a corner of the outline.
enum Corner {
    /// The outline goes on in the same direction there.
    None,
    /// The points around the corner, none when the strips meet each other in front of it.
    Around(Vec<Spot>),
    /// The point where the outer sides of the two meet, and how far from the corner along the edges
    /// that is.
    At(Point, f64),
}

impl Areas {
    /// The areas `paths`, in paint order, each with its line of type. Those from `first_opaque` on
    /// hide what is under them. An area stays `margin` inside the outer edge of those over it. The
    /// outlines are made from the last one on, in [`MAX_LINES`] lines at most. One that needs more
    /// than are left is empty and takes none: it isn't extended, and the others keep the margin from
    /// it.
    pub(super) fn new<'a>(paths: impl Iterator<Item = (&'a PathData, usize)>, first_opaque: usize, margin: f64) -> Self {
        Self::within(paths, first_opaque, margin, MAX_LINES)
    }

    /// [`Self::new`] with at most `left` lines.
    fn within<'a>(paths: impl Iterator<Item = (&'a PathData, usize)>, first_opaque: usize, margin: f64, mut left: usize) -> Self {
        let (paths, line): (Vec<_>, Vec<_>) = paths.unzip();
        let mut outlines: Vec<_> = paths
            .into_iter()
            .rev()
            .map(|path| {
                let outline = Outline::new(path, left).unwrap_or_default();
                left -= outline.lines.len();
                outline
            })
            .collect();
        outlines.reverse();
        let bounds: Vec<_> = outlines.iter().map(|o| o.bounds).collect();
        let index = Columns::new(&bounds);
        let edges = outlines.iter().map(|_| Found::Open).collect();
        Self { outlines, line, first_opaque, margin, bounds, index, edges, together: None }
    }

    /// `path`, the outline of area `k`, extended under the opaque areas painted after it: up to
    /// [`REACH`], and up to the margin before the outer edge they make with it. `None` when that
    /// adds nothing, when it takes more than there is of `work`, in comparisons, which is then used
    /// up, and when finding the edges of an area near it took too much before, with more than half
    /// as much work.
    pub(super) fn extended(&mut self, k: usize, path: &PathData, work: &mut usize) -> Option<PathData> {
        let first_opaque = self.first_opaque;
        let hides = |i: usize| i > k && i >= first_opaque;
        let near = self.near(k, work);
        let over: Vec<usize> = near.iter().copied().filter(|i| hides(*i)).collect();
        if over.is_empty() {
            return None;
        }
        let shared = |e: &Edge| e.beyond.is_some_and(hides);
        // Finding the edges of an area that takes most of what there is waits for twice as much.
        let most = *work / 2;
        if !self.find_edges(k, most, work) || !self.edges_of(k).iter().any(shared) {
            return None;
        }
        let window = self.window(k)?;
        // Those with nothing but their bounds near it don't matter.
        let over = self.beside(k, over, work);
        let over: Vec<usize> = over.into_iter().filter(|i| self.outlines.get(*i).is_some_and(|o| o.meets(window, work))).collect();
        for &i in &over {
            if !self.find_edges(i, most, work) {
                return None;
            }
        }
        // The outer edges the areas make together, which the extended one stays away from.
        let mut walls = vec![];
        for i in over.iter().copied().chain([k]) {
            let edges = self.edges_near(i, window, work);
            walls.extend(edges.into_iter().filter(|e| e.beyond != Some(k) && !shared(e)).map(|e| (e.a, e.b)));
        }
        let walls = Walls::new(walls, self.margin);
        let outline = self.outlines.get(k)?;
        let mut wide = PathData::default();
        let mut extended = false;
        let mut rest = self.edges_of(k);
        for (c, sp) in path.subpaths.iter().enumerate() {
            let (edges, later) = rest.split_at(rest.partition_point(|e| e.contour <= c));
            rest = later;
            if !edges.iter().any(shared) {
                wide.subpaths.push(sp.clone());
                continue;
            }
            let gaps: Vec<f64> = edges.iter().map(|e| if shared(e) { self.gap(k, e, &near, work) } else { 0.0 }).collect();
            let covered = edges.iter().all(shared);
            // A narrow hole that the areas over it fill closes: its sides meet all along its middle.
            if covered && gaps.iter().all(|gap| *gap == 0.0) && outline.narrow_hole(c, &walls, work) {
                extended = true;
                continue;
            }
            // An edge that no area covers is a wall, so there is no room beside the others. Room is of no use
            // to edges that are only parts of their lines.
            let roomy = covered && edges.iter().any(|e| outline.is_whole_line(e)) && outline.roomy(c, &walls, work);
            let mut pieces = vec![];
            for (e, gap) in edges.iter().zip(gaps) {
                if shared(e) {
                    outline.strips(e, gap, &walls, roomy, work, &mut pieces);
                } else {
                    keep(&mut pieces, e.curve, e.t);
                }
            }
            extended |= pieces.iter().any(|p| matches!(p, Piece::Under(_)));
            wide.subpaths.extend(outline.drawn(c, pieces, &walls, work).subpaths);
        }
        // What was found after the work ran out isn't reliable.
        (extended && *work > 0).then_some(wide)
    }

    /// The edges of area `i`, none before they have been found.
    fn edges_of(&self, i: usize) -> &[Edge] {
        if let Some(Found::Edges { edges, .. }) = self.edges.get(i) { edges } else { &[] }
    }

    /// The edges of area `i` that meet `window`.
    fn edges_near(&self, i: usize, window: Rect, work: &mut usize) -> Vec<&Edge> {
        let edges = self.edges_of(i);
        let near = |e: &&Edge| meet(window, Rect::from_points(e.a, e.b));
        match self.edges.get(i) {
            Some(Found::Edges { cells: Some(cells), .. }) => cells.near(window, work).into_iter().filter_map(|j| edges.get(j)).filter(near).collect(),
            _ => {
                spend(work, edges.len());
                edges.iter().filter(near).collect()
            }
        }
    }

    /// The bounds of what can matter for how far area `i` goes.
    fn window(&self, i: usize) -> Option<Rect> {
        let far = REACH + self.margin + STEP;
        self.bounds.get(i).copied().flatten().map(|b| b.inflate(far, far))
    }

    /// The areas of the line of area `i` near it, itself included.
    fn near(&self, i: usize, work: &mut usize) -> Vec<usize> {
        let Some(window) = self.window(i) else { return vec![] };
        let mut found = self.index.near(window, &self.bounds, work);
        found.retain(|j| self.line.get(*j) == self.line.get(i));
        found
    }

    /// Those of `over`, in ascending order, with a line near one of area `k`: only these can matter for how far
    /// it goes. All of them when there are a [`FEW`] at most, and when it takes more than [`OVER_LOOKS`]
    /// comparisons for each to find out.
    fn beside(&mut self, k: usize, over: Vec<usize>, work: &mut usize) -> Vec<usize> {
        if over.len() <= FEW {
            return over;
        }
        let Some(outline) = self.outlines.get(k) else { return over };
        let far = REACH + self.margin + STEP;
        let cells = self.together.get_or_insert_with(|| Cells::of_areas(&self.outlines, far));
        let mut found = vec![false; over.len()];
        let looked = with_most(over.len() * OVER_LOOKS, work, |left| {
            for l in &outline.lines {
                for list in cells.lists_in(Rect::from_points(l.a, l.b).inflate(far, far)) {
                    if !spend(left, 1 + list.len()) {
                        return false;
                    }
                    for i in list {
                        if let Some(there) = over.binary_search(i).ok().and_then(|at| found.get_mut(at)) {
                            *there = true;
                        }
                    }
                }
            }
            true
        });
        if looked { over.into_iter().zip(found).filter_map(|(i, there)| there.then_some(i)).collect() } else { over }
    }

    /// The area of `near`, all those near one area, at `p`: `likely` if that is one of those there.
    fn at(&self, p: Point, near: &[usize], likely: Option<usize>, work: &mut usize) -> Option<usize> {
        let place = Rect::from_points(p, p);
        let holds = |i: usize, work: &mut usize| {
            self.bounds.get(i).copied().flatten().is_some_and(|b| meet(b, place)) && self.outlines.get(i).is_some_and(|o| o.holds(p, work))
        };
        if let Some(i) = likely
            && holds(i, work)
        {
            return likely;
        }
        let mut find = |near: &[usize]| near.iter().copied().filter(|i| Some(*i) != likely).find(|i| holds(*i, work));
        if near.len() <= FEW {
            let found = find(near);
            spend(work, near.len());
            return found;
        }
        // Only those at `p`: a large area has many near it.
        let line = near.first().and_then(|i| self.line.get(*i));
        let mut there = self.index.near(place, &self.bounds, work);
        there.retain(|i| self.line.get(*i) == line);
        there.into_iter().filter(|i| Some(*i) != likely).find(|i| holds(*i, work))
    }

    /// Works out the edges of area `i`, if they aren't yet: what lies beyond its outline just past
    /// the gaps that count as closed. False when that takes more than there is of `work`, which is
    /// then used up, and when the operation is cancelled. When it took `most` or more, it is tried
    /// again only with twice as much work. The last areas get larger parts of what is left.
    fn find_edges(&mut self, i: usize, most: usize, work: &mut usize) -> bool {
        let before = *work;
        match self.edges.get(i) {
            Some(Found::Open) => {}
            Some(Found::TooMany(tried)) if before / 2 >= *tried => {}
            found => return matches!(found, Some(Found::Edges { .. })),
        }
        let near = &self.near(i, work);
        let Some(outline) = self.outlines.get(i) else { return false };
        let mut edges = vec![];
        let mut likely = None;
        for (contour, lines) in outline.contours.iter().enumerate() {
            for (line, l) in outline.lines.iter().enumerate().take(lines.end).skip(lines.start) {
                if *work == 0 || vectorcraft_doc::cancel::is_cancelled() {
                    break;
                }
                let outside = |t: f64| {
                    let (p, out) = outline.side(l.curve, t);
                    p + out * (2.0 * CLOSE)
                };
                let steps = ((l.a.distance(l.b) / STEP).ceil() as usize).clamp(1, MAX_STEPS);
                let step = (l.t.1 - l.t.0) / steps as f64;
                let middle_of = |k: usize| l.t.0 + step * (k as f64 + 0.5);
                let point = |t: f64| outline.side(l.curve, t).0;
                // The middle of each step is looked at. Where two of them differ, the place in
                // between is found by halving the distance.
                let given = *work;
                let mut now = self.at(outside(middle_of(0)), near, likely, work);
                let look = given - *work;
                likely = now.or(likely);
                let (mut start, mut a) = (l.t.0, l.a);
                // The area beyond the first step of a line also lies beyond the next ones, up to where its
                // outline comes in the way. Looking for that place takes at most half of what looking at
                // those steps takes when each takes as much as the first.
                let straight = outline.curves.get(l.curve).is_some_and(|c| c.straight);
                let there = now.filter(|_| steps > 2).and_then(|i| self.outlines.get(i));
                let most = look.saturating_mul(steps - 1) / 2;
                let same = there.map_or(0, |o| o.clear_steps(outside(middle_of(0)), outside(middle_of(steps - 1)), steps - 1, straight, most, work));
                let mut at = middle_of(same);
                let mut beyond = |t: f64| {
                    let found = self.at(outside(t), near, likely, work);
                    likely = found.or(likely);
                    found
                };
                for k in 1 + same..steps {
                    let next = middle_of(k);
                    let then = beyond(next);
                    while then != now {
                        let (mut lo, mut hi, mut past) = (at, next, then);
                        #[allow(clippy::while_float, reason = "each pass halves the stretch, until no number is left inside it")]
                        while point(lo).distance(point(hi)) > FINE {
                            let middle = f64::midpoint(lo, hi);
                            if middle <= lo || middle >= hi {
                                break;
                            }
                            let there = beyond(middle);
                            if there == now {
                                lo = middle;
                            } else {
                                (hi, past) = (middle, there);
                            }
                        }
                        let b = point(hi);
                        edges.push(Edge { contour, line, curve: l.curve, t: (start, hi), a, b, beyond: now });
                        (start, a, at, now) = (hi, b, hi, past);
                    }
                    at = next;
                }
                edges.push(Edge { contour, line, curve: l.curve, t: (start, l.t.1), a, b: l.b, beyond: now });
            }
        }
        for contour in edges.chunk_by_mut(|a, b| a.contour == b.contour) {
            // The end of a gap or a hole has areas on both sides of the way out of it, unlike the end
            // of a narrow area at the outer edge.
            close_short(contour, |e, (a, b)| {
                let (_, out) = outline.side(e.curve, f64::midpoint(e.t.0, e.t.1));
                let past = (b - a) * (CLOSE / 2.0 / a.distance(b));
                past.is_finite() && [a - past, b + past].into_iter().all(|p| self.at(p + out * (2.0 * CLOSE), near, likely, work).is_some())
            });
        }
        let all = *work > 0 && !vectorcraft_doc::cancel::is_cancelled();
        if let Some(found) = self.edges.get_mut(i) {
            *found = if all {
                let cells = (edges.len() > FEW).then(|| Cells::new(&edges.iter().map(|e| (e.a, e.b)).collect::<Vec<_>>()));
                Found::Edges { edges, cells }
            } else if before - *work >= most {
                Found::TooMany(before)
            } else {
                Found::Open
            };
        }
        all
    }

    /// How wide the gap is between area `k` and the one over it beyond its edge `e`, or an area in
    /// between that isn't over it. Zero when that is no more than the outlines can be off, and when
    /// `e` is the end of a gap that [`close_short`] closed.
    fn gap(&self, k: usize, e: &Edge, near: &[usize], work: &mut usize) -> f64 {
        let Some(outline) = self.outlines.get(k) else { return 0.0 };
        let (p, out) = outline.side(e.curve, f64::midpoint(e.t.0, e.t.1));
        let mut open = |far: f64| self.at(p + out * far, near, e.beyond, work).is_none_or(|i| i < k || i < self.first_opaque && i != k);
        let (mut lo, mut hi) = (CLOSE + FLAT, 2.0 * CLOSE);
        if !open(lo) || open(hi) {
            return 0.0;
        }
        #[allow(clippy::while_float, reason = "`lo` and `hi` start 0.015 pt apart, and each pass halves that")]
        while hi - lo > 1e-3 {
            let middle = f64::midpoint(lo, hi);
            if open(middle) { lo = middle } else { hi = middle }
        }
        hi
    }
}

/// Gives the stretches of a contour with nothing beyond them that are no longer than a gap that
/// counts as closed the area beyond the edge before them, when they are `narrow`: a gap or a hole in
/// the art that ends there. That is told from the edge in the middle and the ends of the stretch.
fn close_short(contour: &mut [Edge], mut narrow: impl FnMut(&Edge, (Point, Point)) -> bool) {
    let Some(first) = contour.iter().position(|e| e.beyond.is_some()) else { return };
    let (mut last, mut open, mut length) = (None, vec![], 0.0);
    // Once around, from an edge with an area beyond it back to that one.
    for i in (first..contour.len()).chain(0..=first) {
        let Some(e) = contour.get(i) else { continue };
        if e.beyond.is_none() {
            length += e.a.distance(e.b);
            open.push(i);
            continue;
        }
        let next = e.beyond;
        let edge = |i: Option<&usize>| i.and_then(|i| contour.get(*i));
        let closed = match (edge(open.first()), edge(open.get(open.len() / 2)), edge(open.last())) {
            (Some(from), Some(middle), Some(to)) if length <= 2.0 * CLOSE => narrow(middle, (from.a, to.b)),
            _ => false,
        };
        for i in open.drain(..).filter(|_| closed) {
            if let Some(e) = contour.get_mut(i) {
                e.beyond = last;
            }
        }
        (last, length) = (next, 0.0);
    }
}

/// The outer edges an area stays away from.
struct Walls {
    walls: Vec<(Point, Point)>,
    /// The cells they lie in when there are more than a [`FEW`].
    cells: Option<Cells>,
    margin: f64,
}

impl Walls {
    fn new(walls: Vec<(Point, Point)>, margin: f64) -> Self {
        let cells = (walls.len() > FEW).then(|| Cells::new(&walls));
        Self { walls, cells, margin }
    }

    /// Those that can matter within `r` and [`REACH`] of it.
    fn near(&self, r: Rect, work: &mut usize) -> Vec<(Point, Point)> {
        let far = REACH + self.margin + STEP;
        let window = r.inflate(far, far);
        match &self.cells {
            Some(cells) => {
                let listed: Vec<_> = cells.near(window, work).into_iter().filter_map(|i| self.walls.get(i).copied()).collect();
                meeting(&listed, window, work)
            }
            None => meeting(&self.walls, window, work),
        }
    }

    /// Whether none of them comes as near as the margin to `r`, as far as their own boxes show.
    fn leave(&self, r: Rect, work: &mut usize) -> bool {
        let window = r.inflate(self.margin, self.margin);
        let meets = |wall: &(Point, Point)| meet(window, Rect::from_points(wall.0, wall.1));
        match &self.cells {
            Some(cells) => !cells.near(window, work).into_iter().filter_map(|i| self.walls.get(i)).any(meets),
            None => spend(work, self.walls.len()) && !self.walls.iter().any(meets),
        }
    }

    /// How far it is from `p` in direction `out` to the margin before the first of `walls` ahead,
    /// `reach` at most.
    fn clear(&self, p: Point, out: Vec2, reach: f64, walls: &[(Point, Point)]) -> f64 {
        walls.iter().filter_map(|(a, b)| ahead(*a - p, *b - p, out, self.margin)).fold(reach, f64::min)
    }
}

/// A line of an area's own outline near one of its edges.
#[derive(Clone, Copy)]
struct Own {
    a: Point,
    b: Point,
    /// Whether all of it counts, or only its ends: where the outline goes on from the edge in a
    /// curve, the straight lines of that lie a little beside it.
    whole: bool,
    /// Whether it is on the same contour as the edge.
    same: bool,
}

impl Own {
    /// How far the way from `p` in direction `out` is nearer to `p` than to this line, and whether a
    /// place between the ends of this line sets that: along a straight edge it then grows or shrinks
    /// evenly. What lies further is reached from there, so strips from two sides meet and don't cross.
    fn way(&self, p: Point, out: Vec2) -> (f64, bool) {
        /// The sine of the least angle between a line and an edge that it leaves.
        const ASIDE: f64 = 0.02;
        let (a, b) = (self.a - p, self.b - p);
        // No circle around a place on the way comes to a line that lies behind `p`.
        if a.dot(out) <= 0.0 && b.dot(out) <= 0.0 {
            return (f64::INFINITY, false);
        }
        // The radius of the circle through `p` and the place `v` away from it, around a place on the way.
        let to = |v: Vec2| {
            let (along, square) = (v.dot(out), v.hypot2());
            if along > 0.0 && along * along > ASIDE * ASIDE * square { square / (2.0 * along) } else { f64::INFINITY }
        };
        let ends = to(a).min(to(b));
        let length = self.a.distance(self.b);
        if !self.whole || length == 0.0 {
            return (ends, false);
        }
        // The one that touches the line between its ends.
        let d = (self.b - self.a) / length;
        let side = Vec2::new(-d.y, d.x);
        let far = a.dot(side);
        let (side, far) = if far < 0.0 { (-side, -far) } else { (side, far) };
        let facing = 1.0 + side.dot(out);
        let radius = far / facing;
        let place = (out + side) * radius;
        let between = (place - a).dot(d);
        // One behind the edge that runs along it is never touched.
        if facing < 1e-9 || between < -1e-9 || between > length + 1e-9 {
            return (ends, false);
        }
        let ahead = if place.hypot2() > 1e-18 { to(place) } else { ends };
        if ahead.is_finite() { (ends.min(radius), true) } else { (ends, false) }
    }
}

/// Whether the line between `a.0` and `a.1` goes across that between `b.0` and `b.1`.
fn across(a: (Point, Point), b: (Point, Point)) -> bool {
    let side = |l: (Point, Point), p: Point| (l.1 - l.0).cross(p - l.0);
    side(a, b.0) * side(a, b.1) < 0.0 && side(b, a.0) * side(b, a.1) < 0.0
}

/// How far it is from the line between `a.0` and `a.1` to that between `b.0` and `b.1`.
fn apart(a: (Point, Point), b: (Point, Point)) -> f64 {
    if across(a, b) {
        return 0.0;
    }
    let from = |p: Point, l: (Point, Point)| beside(p, l.0, l.1);
    from(a.0, b).min(from(a.1, b)).min(from(b.0, a)).min(from(b.1, a))
}

/// Whether the line `l` comes nearer than `margin` to the area that `corners`, which bulge out all
/// around, enclose.
fn within(l: (Point, Point), corners: &[Point], margin: f64) -> bool {
    let sides = || corners.iter().zip(corners.iter().cycle().skip(1));
    let turns = || sides().map(|(a, b)| (*b - *a).cross(l.0 - *a));
    turns().all(|t| t >= 0.0) || turns().all(|t| t <= 0.0) || sides().any(|(a, b)| apart(l, (*a, *b)) < margin)
}

/// How far `p` is from the line between `a` and `b`.
pub fn beside(p: Point, a: Point, b: Point) -> f64 {
    let along = ((p - a).dot(b - a) / (b - a).hypot2()).clamp(0.0, 1.0);
    if along.is_nan() { p.distance(a) } else { p.distance(a.lerp(b, along)) }
}

/// How far an edge goes from `p` in direction `out`, up to `clear`. Also gives the line that sets
/// the depth or meets the edge, with the other part of [`Own::way`], and whether the sides meet.
fn goes(own: &[Own], p: Point, out: Vec2, clear: f64) -> (f64, Option<(&Own, bool)>, bool) {
    let nearest = own.iter().map(|o| (o.way(p, out), o)).min_by(|a, b| a.0.0.total_cmp(&b.0.0));
    let Some(((way, even), o)) = nearest else { return (clear, None, false) };
    let met = o.same && way <= clear + SEAM;
    let sets = way < clear;
    (if sets { way } else { clear }, (sets || met).then_some((o, even)), met)
}

/// A place on an edge.
#[derive(Clone, Copy)]
struct Place {
    t: f64,
    p: Point,
    /// The direction out of the area.
    out: Vec2,
    /// How far the way out is clear of walls.
    clear: f64,
    /// How far the edge goes out there.
    depth: f64,
    /// The line that sets `depth` or meets the edge, where the way to it changes evenly along a
    /// straight edge ([`Own::way`]).
    by: Option<Own>,
    /// Whether the edge meets a side of its own contour there.
    met: bool,
}

/// What can be in the way of an edge.
struct Ahead {
    walls: Vec<(Point, Point)>,
    own: Vec<Own>,
    /// Whether a stretch that goes out evenly needs no places between its ends ([`Self::evenly`]). Past
    /// a gap, the place where the edge gets further than the gap is needed as well.
    sparse: bool,
}

impl Ahead {
    /// Whether an edge goes out evenly from `a` to `b`. One line sets the depth at both, or the edge goes
    /// as far as [`REACH`] at both and that line is no nearer. No other line is nearer between them.
    fn evenly(&self, a: &Place, b: &Place, work: &mut usize) -> bool {
        /// The part of how far the edge goes that the end of another line can take from it.
        const OFF: f64 = 0.01;
        let limits = |o: &Own| {
            let (first, even_a) = o.way(a.p, a.out);
            let (last, even_b) = o.way(b.p, b.out);
            let sets_depth = (first - a.depth).abs() <= 1e-9 && (last - b.depth).abs() <= 1e-9;
            let full_reach = a.depth == REACH && b.depth == REACH && first >= REACH - 1e-9 && last >= REACH - 1e-9;
            even_a && even_b && (sets_depth || full_reach)
        };
        let same_side = |o: &Own| {
            let along = o.b - o.a;
            let length = along.hypot();
            let side = |p: Point| along.cross(p - o.a) / length;
            // The depth drops to zero where the line crosses the edge.
            side(a.p) * side(b.p) > -1e-9
        };
        let Some(by) = [a.by, b.by].into_iter().flatten().find(|o| limits(o) && same_side(o)) else { return false };
        // The circles along the edge have their middles on one line and grow evenly along it.
        let (from, to) = (a.p + a.out * a.depth, b.p + b.out * b.depth);
        let (along, more, length) = (to - from, b.depth - a.depth, a.p.distance(b.p));
        // One that is in a circle by a part of how far it is from the edge takes about that part from
        // the radius there.
        let inside = |q: Point| {
            let v = q - from;
            // The place of the circle that `q` is furthest in.
            let s = ((v.dot(along) + more * v.cross(along).abs() / length) / along.hypot2()).clamp(0.0, 1.0);
            (v - along * s).hypot() < a.depth + more * s - OFF * (q - a.p).dot(a.out).max(0.0) - 1e-9
        };
        let free = |o: &Own| !(inside(o.a) || inside(o.b)) && ((o.a, o.b) == (by.a, by.b) || !across((o.a, o.b), (from, to)));
        let taken = self.own.iter().position(|o| !free(o));
        spend(work, taken.map_or(self.own.len(), |i| i + 1));
        taken.is_none()
    }
}

/// Where a line of an area can be nearer than the reach to what the area gains from `r`, in any
/// direction, or no more than [`SEAM`] further.
fn around(r: Rect) -> Rect {
    let far = 2.0 * (REACH + SEAM);
    r.inflate(far, far)
}

/// The `walls` that meet `window`.
fn meeting(walls: &[(Point, Point)], window: Rect, work: &mut usize) -> Vec<(Point, Point)> {
    spend(work, walls.len());
    walls.iter().copied().filter(|(a, b)| meet(window, Rect::from_points(*a, *b))).collect()
}

/// How far it is from the origin in direction `out` to within `margin` of the line from `a` to `b`,
/// zero when the origin is, and `None` when that is nowhere ahead. Only the part of the line on that
/// side of the origin counts: what lies behind an edge isn't in the way of what it gains.
fn ahead(a: Vec2, b: Vec2, out: Vec2, margin: f64) -> Option<f64> {
    /// A line along an edge isn't ahead of it.
    const LEVEL: f64 = 1e-3;
    // Turned so that `out` is up the y axis: the way ahead is where x is 0.
    let turned = |v: Vec2| Vec2::new(v.cross(out), v.dot(out));
    let (a, b) = (turned(a), turned(b));
    let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
    if b.y <= LEVEL {
        return None;
    }
    let a = if a.y < LEVEL { a + (b - a) * ((LEVEL - a.y) / (b.y - a.y)) } else { a };
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut add = |from: f64, to: f64| {
        if from <= to {
            (lo, hi) = (lo.min(from), hi.max(to));
        }
    };
    for end in [a, b] {
        if end.x.abs() < margin {
            let half = (margin * margin - end.x * end.x).sqrt();
            add(end.y - half, end.y + half);
        }
    }
    // Beside the line: where y * slope + offset is between the two limits, for the distance from
    // it and for the place along it.
    let within = |slope: f64, offset: f64, (from, to): (f64, f64)| {
        if slope.abs() > 1e-12 {
            let (s, t) = ((from - offset) / slope, (to - offset) / slope);
            (s.min(t), s.max(t))
        } else if from < offset && offset < to {
            (f64::NEG_INFINITY, f64::INFINITY)
        } else {
            (f64::INFINITY, f64::NEG_INFINITY)
        }
    };
    let length = (b - a).hypot();
    if length > 0.0 {
        let along = (b - a) / length;
        let beside = within(along.x, along.y * a.x - along.x * a.y, (-margin, margin));
        let between = within(along.y, -along.dot(a), (0.0, length));
        add(beside.0.max(between.0), beside.1.min(between.1));
    }
    (hi > 0.0).then_some(lo.max(0.0))
}

/// Adds the part `t` of `curve` as it is to `pieces`, joined to the one before it if that ends there.
fn keep(pieces: &mut Vec<Piece>, curve: usize, t: (f64, f64)) {
    match pieces.last_mut() {
        Some(Piece::Kept { curve: last, t: before }) if *last == curve && before.1 == t.0 => before.1 = t.1,
        _ => pieces.push(Piece::Kept { curve, t }),
    }
}

impl Outline {
    /// Whether edge `e` takes up all of its line.
    fn is_whole_line(&self, e: &Edge) -> bool {
        self.lines.get(e.line).is_some_and(|l| l.t == e.t)
    }

    /// Adds edge `e` to `pieces`: a strip where it can go under the areas beyond it, which are `gap`
    /// away from it, and as it is where it can't. When its contour is [`Self::roomy`] and it takes up all of
    /// its line, nothing is ahead of it and nothing is looked up.
    fn strips(&self, e: &Edge, gap: f64, walls: &Walls, roomy: bool, work: &mut usize, pieces: &mut Vec<Piece>) {
        let (outer, own) = if roomy && self.is_whole_line(e) {
            (vec![], vec![])
        } else {
            (walls.near(Rect::from_points(e.a, e.b), work), self.own(e.contour, e.line, self.ahead_of(e), work))
        };
        let near = Ahead { walls: outer, own, sparse: gap == 0.0 };
        let (from, to) = (self.place(e.curve, e.t.0, walls, &near, work), self.place(e.curve, e.t.1, walls, &near, work));
        let mut places = vec![from];
        self.measure(e.curve, from, to, walls, &near, &mut places, work);
        let under = |place: Place| (place.p, Spot { met: place.met, ..Spot::new(place.p + place.out * place.depth, place.depth) });
        let blocked = |place: Place| place.clear <= LEAST.max(gap) || (gap > 0.0 && place.depth <= LEAST.max(gap));
        let mut strip: Option<Strip> = None;
        for pair in places.windows(2) {
            let [from, to] = *pair else { continue };
            if blocked(from) || blocked(to) {
                pieces.extend(strip.take().map(Piece::Under));
                keep(pieces, e.curve, (from.t, to.t));
                continue;
            }
            let s = strip.get_or_insert_with(|| {
                let (p, q) = under(from);
                Strip { line: e.line, curve: e.curve, t: (from.t, from.t), base: vec![p], top: vec![q], gap }
            });
            let (p, q) = under(to);
            s.t.1 = to.t;
            s.base.push(p);
            s.top.push(q);
        }
        pieces.extend(strip.map(Piece::Under));
    }

    /// Where a line can be nearer than the reach to what edge `e` gains, or no more than [`SEAM`]
    /// further: [`Own::way`] is less than that only for lines that meet the circle of that radius that
    /// touches the edge from outside.
    fn ahead_of(&self, e: &Edge) -> Rect {
        /// How far the middles of the circles can be from the line between those at the ends.
        const BESIDE: f64 = 0.2 * REACH;
        let ((p, p_out), (q, q_out)) = (self.side(e.curve, e.t.0), self.side(e.curve, e.t.1));
        if p_out.dot(q_out) < 0.8 {
            return around(Rect::from_points(e.a, e.b));
        }
        let far = REACH + 2.0 * SEAM + BESIDE;
        Rect::from_points(p + p_out * REACH, q + q_out * REACH).inflate(far, far)
    }

    /// The lines of the outline in `window` that can matter for an edge on line `line` of `contour`.
    fn own(&self, contour: usize, line: usize, window: Rect, work: &mut usize) -> Vec<Own> {
        let lines = self.contours.get(contour).cloned().unwrap_or_default();
        let next = if line + 1 == lines.end { lines.start } else { line + 1 };
        let before = if line == lines.start { lines.end.saturating_sub(1) } else { line - 1 };
        let own = |i: usize| {
            let l = self.lines.get(i).filter(|l| meet(window, Rect::from_points(l.a, l.b)))?;
            let straight = self.curves.get(l.curve).is_some_and(|c| c.straight);
            Some(Own { a: l.a, b: l.b, whole: straight || ![before, line, next].contains(&i), same: lines.contains(&i) })
        };
        match &self.cells {
            Some(cells) => {
                let near = cells.near(window, work);
                with_room(near.len(), near.into_iter().filter_map(own))
            }
            None => {
                spend(work, self.lines.len());
                (0..self.lines.len()).filter_map(own).collect()
            }
        }
    }

    /// The place `t` on `curve`, with what is in the way in `near`.
    fn place(&self, curve: usize, t: f64, walls: &Walls, near: &Ahead, work: &mut usize) -> Place {
        spend(work, near.walls.len() + near.own.len());
        let (p, out) = self.side(curve, t);
        let clear = walls.clear(p, out, REACH, &near.walls);
        let straight = self.curves.get(curve).is_some_and(|c| c.straight);
        let (depth, set, met) = goes(&near.own, p, out, clear);
        let by = set.filter(|(_, even)| *even && straight).map(|(o, _)| *o);
        Place { t, p, out, clear, depth, by, met }
    }

    /// Adds places on `curve` after `from` up to `to`: close enough together that nothing in the way
    /// lies between two of them, and closer where they differ. A stretch that goes out evenly gets none
    /// between its ends.
    #[allow(clippy::too_many_arguments)]
    fn measure(&self, curve: usize, from: Place, to: Place, walls: &Walls, near: &Ahead, places: &mut Vec<Place>, work: &mut usize) {
        /// The part of the reach that is kept free of the outline, less how far that can be off.
        const FREE: f64 = 0.99 * REACH;
        /// How far the side opposite in the same contour can be from what the edge reaches when the two meet.
        const SIDE: f64 = REACH + 2.0 * SEAM;
        let (p, q) = (from.p, to.p);
        let base = p.distance(q);
        let length = base.max((p + from.out * from.depth).distance(q + to.out * to.depth));
        let even = length <= STEP && (from.depth - to.depth).abs() <= STEP / 4.0;
        // What is in the way is looked at only where the stretch can be divided.
        if (near.walls.is_empty() && near.own.is_empty()) || base <= FINE || *work == 0 || even {
            places.push(to);
            return;
        }
        let far = REACH + walls.margin + STEP;
        let mut outer = if near.walls.is_empty() { vec![] } else { meeting(&near.walls, Rect::from_points(p, q).inflate(far, far), work) };
        if !outer.is_empty() {
            // A wall that far behind both ends is ahead of no place between them.
            let behind = self.curves.get(curve).map_or(f64::INFINITY, |c| c.behind((from.t, to.t), walls.margin));
            outer.retain(|(a, b)| [&from, &to].iter().any(|at| [a, b].into_iter().any(|end| (*end - at.p).dot(at.out) > -behind)));
        }
        if near.sparse && outer.is_empty() && near.evenly(&from, &to, work) {
            places.push(to);
            return;
        }
        // A line that is further than the reach from the places that far out is nearer to none of
        // what the edge reaches. The side opposite in the same contour can still meet the edge there.
        let out = (p + from.out * REACH, q + to.out * REACH);
        spend(work, near.own.len());
        let window = Rect::from_points(out.0, out.1).inflate(SIDE, SIDE);
        let nearer = |o: &Own| {
            let opposite = || o.same && [from, to].iter().any(|at| [o.a, o.b].into_iter().any(|end| (end - at.p).dot(at.out) > REACH));
            let near_enough = |away: f64| away < FREE || (away < SIDE && opposite());
            // A line that sets the depth or meets the edge at an end can still limit the places between.
            (near.sparse && [from.by, to.by].into_iter().flatten().any(|by| (by.a, by.b) == (o.a, o.b)))
                || (meet(window, Rect::from_points(o.a, o.b)) && near_enough(apart((o.a, o.b), out)))
        };
        let near = Ahead { walls: outer, own: with_room(near.own.len(), near.own.iter().copied().filter(nearer)), sparse: near.sparse };
        if (near.walls.is_empty() && near.own.is_empty()) || *work == 0 {
            places.push(to);
            return;
        }
        let middle = self.place(curve, f64::midpoint(from.t, to.t), walls, &near, work);
        self.measure(curve, from, middle, walls, &near, places, work);
        self.measure(curve, middle, to, walls, &near, places, work);
    }

    /// What lies between the strips `a` and `b`, which meet at a corner of `contour`.
    fn corner(&self, contour: usize, a: &Strip, b: &Strip, walls: &Walls, work: &mut usize) -> Corner {
        let ((p, from), (_, to)) = (self.side(a.curve, a.t.1), self.side(b.curve, b.t.0));
        let turn = from.cross(to).atan2(from.dot(to));
        if turn.abs() < 0.02 {
            return Corner::None;
        }
        let r = Rect::from_points(p, p);
        let (near, own) = (walls.near(r, work), self.own(contour, a.line, around(r), work));
        spend(work, near.len() + own.len());
        // Either way round is the same where the outline turns right back.
        if turn * self.outward > 0.0 || turn.abs() > std::f64::consts::PI - 1e-6 {
            // Halved evenly, so that one of them points straight out of the corner.
            let steps = 2 * (turn.abs() / 0.8).ceil() as usize;
            let turned = |i: usize| {
                let (sin, cos) = (turn.abs() * self.outward * i as f64 / steps as f64).sin_cos();
                Vec2::new(from.x * cos - from.y * sin, from.x * sin + from.y * cos)
            };
            let spot = |out: Vec2| {
                let (depth, _, met) = goes(&own, p, out, walls.clear(p, out, REACH, &near));
                Spot { met, ..Spot::new(p + out * depth, depth) }
            };
            return Corner::Around((1..steps).map(turned).map(spot).collect());
        }
        // The two meet where they are as far from the corner as this. A strip can end that way at
        // both of its ends.
        let along = REACH * (turn.abs() / 2.0).tan();
        let room = |s: &Strip| s.base.first().zip(s.base.last()).is_some_and(|(p, q)| p.distance(*q) > 2.0 * along);
        if !room(a) || !room(b) {
            return Corner::Around(vec![]);
        }
        let end = p + (from + to) * (REACH / (1.0 + from.dot(to)));
        // What the two gain up to there, which can be further from the corner than the reach.
        let gained = [p, end - from * REACH, end, end - to * REACH];
        let r = gained.iter().skip(1).fold(r, |r, q| r.union_pt(*q));
        let (near, own) = (walls.near(r, work), self.own(contour, a.line, around(r), work));
        spend(work, near.len() + own.len());
        if near.iter().all(|w| !within(*w, &gained, walls.margin)) && own.iter().all(|o| beside(end, o.a, o.b) > REACH - 2.0 * FLAT) {
            return Corner::At(end, along);
        }
        Corner::Around(vec![])
    }

    /// The contour that the `pieces` of `contour` make, none when it is a hole that they close, and
    /// the strips with a gap before them as contours of their own.
    fn drawn(&self, contour: usize, mut pieces: Vec<Piece>, walls: &Walls, work: &mut usize) -> PathData {
        let n = pieces.len();
        let joined = |p: Option<&Piece>| matches!(p, Some(Piece::Under(s)) if s.gap == 0.0);
        // What comes after each piece when that is a strip and so is the next one.
        let mut corners = vec![];
        for i in 0..n {
            let corner = match (pieces.get(i), pieces.get((i + 1) % n)) {
                (Some(Piece::Under(a)), Some(Piece::Under(b))) if a.gap == 0.0 && b.gap == 0.0 => Some(self.corner(contour, a, b, walls, work)),
                _ => None,
            };
            if let Some(Corner::At(p, along)) = corner {
                // The places up to there, which reach only as far as the other strip lets them. The two
                // sides meet there.
                let end = Spot { met: true, ..Spot::new(p, REACH) };
                let beside = |from: Option<Point>| move |q: &&Point| from.is_some_and(|p| p.distance(**q) <= along + 1e-9);
                if let Some(Piece::Under(a)) = pieces.get_mut(i) {
                    let short = a.base.iter().rev().take_while(beside(a.base.last().copied())).count();
                    a.top.truncate(a.top.len().saturating_sub(short));
                    a.top.push(end);
                }
                if let Some(Piece::Under(b)) = pieces.get_mut((i + 1) % n) {
                    let short = b.base.iter().take_while(beside(b.base.first().copied())).count();
                    b.top.splice(..short.min(b.top.len()), [end]);
                }
            }
            corners.push(corner);
        }
        // Whether this is a hole whose sides meet everywhere, also around its corners. Around an island in
        // it they meet the sides of that, which has to stay in a hole.
        let met = |spots: &[Spot]| spots.iter().all(|s| s.met);
        let closed = pieces.iter().all(|p| matches!(p, Piece::Under(s) if s.gap == 0.0 && met(&s.top)))
            && corners.iter().all(|c| !matches!(c, Some(Corner::Around(points)) if !met(points)))
            && self.is_hole(contour);
        let start = pieces.iter().position(|p| !joined(Some(p))).unwrap_or(0);
        let (mut path, mut apart) = (BezPath::new(), BezPath::new());
        let mut top: Vec<Spot> = vec![];
        for i in (start..n).chain(0..start) {
            let (curve, t) = match pieces.get(i) {
                Some(Piece::Kept { curve, t }) => (*curve, *t),
                Some(Piece::Under(s)) if s.gap > 0.0 => {
                    let base = s.base.iter().zip(&s.top).map(|(p, q)| Spot::new(*p + (q.p - *p) * (s.gap / p.distance(q.p)), s.gap));
                    let mut around = simplified(&s.top, work);
                    around.extend(simplified(&base.rev().collect::<Vec<_>>(), work));
                    lines(&around, &mut apart);
                    apart.close_path();
                    (s.curve, s.t)
                }
                Some(Piece::Under(s)) => {
                    top.extend(&s.top);
                    match corners.get(i) {
                        Some(Some(Corner::None)) => {}
                        Some(Some(Corner::Around(points))) => {
                            continue_with(&std::mem::take(&mut top), &mut path, work);
                            continue_with(points, &mut path, work);
                        }
                        _ => {
                            continue_with(&std::mem::take(&mut top), &mut path, work);
                            // Back to the edge, unless the next strip goes on from here.
                            if !joined(pieces.get((i + 1) % n)) {
                                let end = self.curves.get(s.curve).map(|c| Spot::new(c.cubic.eval(s.t.1), 0.0));
                                continue_with(end.as_slice(), &mut path, work);
                            }
                        }
                    }
                    continue;
                }
                None => continue,
            };
            let Some(c) = self.curves.get(curve) else { continue };
            if path.is_empty() {
                path.move_to(c.cubic.eval(t.0));
            }
            c.draw(t, &mut path);
        }
        continue_with(&top, &mut path, work);
        path.close_path();
        // What the lines leave between sides that meet is a seam, or a spot in the middle of a round hole.
        // Nothing in it is free: each side would have ended at a margin from that.
        if closed && 2.0 * path.area().abs() <= SPOT * path.perimeter(HIDDEN) {
            path = BezPath::new();
        }
        path.extend(apart);
        PathData::from_bezpath(&path)
    }
}

/// Continues the last contour of `path` with straight lines through `points`, or starts one.
fn continue_with(points: &[Spot], path: &mut BezPath, work: &mut usize) {
    for p in simplified(points, work) {
        match path.elements().last().and_then(|e| e.end_point()) {
            None => path.move_to(p),
            Some(end) if end.distance(p) < 1e-9 => {}
            Some(_) => path.line_to(p),
        }
    }
}

/// Starts a contour of `path` with straight lines through `points`.
fn lines(points: &[Point], path: &mut BezPath) {
    for (i, p) in points.iter().enumerate() {
        if i == 0 { path.move_to(*p) } else { path.line_to(*p) }
    }
}

/// Those of `points` that straight lines need to go through to pass all of them near enough. Each
/// one looked at takes one of `work`. Fewer are found when that runs out, and when the operation is
/// cancelled.
fn simplified(points: &[Spot], work: &mut usize) -> Vec<Point> {
    let Some(last) = points.len().checked_sub(1).filter(|n| *n > 1) else { return points.iter().map(|s| s.p).collect() };
    let mut kept = vec![false; points.len()];
    let mut open = vec![(0, last)];
    for i in [0, last] {
        if let Some(k) = kept.get_mut(i) {
            *k = true;
        }
    }
    while let Some((from, to)) = open.pop() {
        let (Some(a), Some(b)) = (points.get(from), points.get(to)) else { continue };
        if !spend(work, to.saturating_sub(from + 1)) || vectorcraft_doc::cancel::is_cancelled() {
            break;
        }
        let inner = points.iter().enumerate().take(to).skip(from + 1).map(|(i, s)| (i, beside(s.p, a.p, b.p) / s.off));
        if let Some((i, _)) = inner.max_by(|a, b| a.1.total_cmp(&b.1)).filter(|(_, off)| *off > 1.0) {
            if let Some(k) = kept.get_mut(i) {
                *k = true;
            }
            open.extend([(from, i), (i, to)]);
        }
    }
    points.iter().zip(kept).filter_map(|(s, kept)| kept.then_some(s.p)).collect()
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Anchor, rotate_deg, shapes};

    use super::*;

    /// The bounds near a place are those that meet it, each once and in order, whether they lie side
    /// by side or one below the other. Looking them up takes fewer comparisons than there are.
    #[test]
    fn bounds_near_a_place_are_found_without_comparing_all() {
        for down in [false, true] {
            let turned = |r: Rect| if down { Rect::new(r.y0, r.x0, r.y1, r.x1) } else { r };
            // A hundred squares in a row, an area with no bounds, and a strip along all of them.
            let squares = (0..100).map(|i| f64::from(i) * 10.0).map(|x| Some(turned(Rect::new(x, 0.0, x + 10.0, 10.0))));
            let bounds: Vec<Option<Rect>> = squares.chain([None, Some(turned(Rect::new(0.0, 10.0, 1000.0, 20.0)))]).collect();
            let columns = Columns::new(&bounds);
            let near = |reach: Rect| {
                let mut work = 1000;
                let found = columns.near(turned(reach), &bounds, &mut work);
                assert!(1000 - work < 50, "{} comparisons", 1000 - work);
                found
            };
            assert_eq!(near(Rect::new(495.0, 5.0, 515.0, 15.0)), [49, 50, 51, 101], "down {down}");
            assert_eq!(near(Rect::new(495.0, 5.0, 515.0, 8.0)), [49, 50, 51], "down {down}");
            assert!(near(Rect::new(2000.0, 5.0, 2010.0, 8.0)).is_empty(), "down {down}");
        }
    }

    /// An edge goes as far with the lines ahead of it as with those all around it, and looks at less
    /// than three quarters of them: dots close together, dots smaller than the reach and a narrow bent shape.
    #[test]
    fn an_edge_looks_at_the_lines_ahead_of_it() {
        let dots = |r: f64, step: f64, hole: bool| {
            let dot = |i: i32| {
                let (x, y) = (step * f64::from(i % 6), step * f64::from(i / 6));
                let mut dot = shapes::ellipse(Rect::new(x - r, y - r, x + r, y + r));
                if hole {
                    dot.reverse();
                }
                dot.subpaths
            };
            (0..36).flat_map(dot).collect::<Vec<_>>()
        };
        let back = shapes::rectangle(Rect::new(-3.0, -3.0, 18.0, 18.0)).subpaths;
        let bent = [(0.0, 0.0), (30.0, 0.0), (30.0, 0.8), (1.0, 1.0), (28.0, 2.2), (27.0, 3.0), (0.0, 1.5)].map(Point::from);
        for (what, subpaths) in [
            ("holes", back.into_iter().chain(dots(0.9, 3.0, true)).collect()),
            ("dots", dots(0.4, 1.1, false)),
            ("a bent shape", vec![SubPath::polyline(&bent, true)]),
        ] {
            let outline = Outline::new(&PathData::new(subpaths), MAX_LINES).unwrap();
            let (mut ahead, mut all, mut near) = (0, 0, 0);
            for (contour, lines) in outline.contours.iter().enumerate() {
                for line in lines.clone() {
                    let l = &outline.lines[line];
                    let edge = Edge { contour, line, curve: l.curve, t: l.t, a: l.a, b: l.b, beyond: None };
                    let work = &mut 1_000_000;
                    let few = outline.own(contour, line, outline.ahead_of(&edge), work);
                    let many = outline.own(contour, line, around(Rect::from_points(l.a, l.b)), work);
                    (ahead, all) = (ahead + few.len(), all + many.len());
                    for i in 0..=8 {
                        let (p, out) = outline.side(l.curve, l.t.0 + (l.t.1 - l.t.0) * f64::from(i) / 8.0);
                        let depth = |own: &[Own]| own.iter().map(|o| o.way(p, out).0).fold(REACH + SEAM, f64::min);
                        assert_eq!(depth(&few), depth(&many), "{what}, line {line} at {p:?}");
                        near += usize::from(depth(&many) < REACH);
                    }
                }
            }
            assert!(near > 0, "{what}: some edges come near others");
            assert!(4 * ahead < 3 * all, "{what}: {ahead} lines of {all}");
        }
    }

    /// The places on an edge with no walls, and the work spent finding them after looking up its lines.
    fn measured_edge(outline: &Outline, contour: usize, line: usize, sparse: bool) -> (Vec<Place>, usize) {
        let l = &outline.lines[line];
        let edge = Edge { contour, line, curve: l.curve, t: l.t, a: l.a, b: l.b, beyond: None };
        let walls = Walls::new(vec![], 0.25);
        let most = 1_000_000;
        let near = Ahead { walls: vec![], own: outline.own(contour, line, outline.ahead_of(&edge), &mut { most }), sparse };
        let mut work = most;
        let [from, to] = [l.t.0, l.t.1].map(|t| outline.place(l.curve, t, &walls, &near, &mut work));
        let mut places = vec![from];
        outline.measure(l.curve, from, to, &walls, &near, &mut places, &mut work);
        (places, most - work)
    }

    #[test]
    fn a_long_edge_with_nothing_ahead_adds_only_its_end() {
        let outline = Outline::new(&shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 10.0)), MAX_LINES).unwrap();
        let line = outline.contours[0].clone().find(|&i| outline.lines[i].a.y == outline.lines[i].b.y).unwrap();
        let (places, _) = measured_edge(&outline, 0, line, true);
        assert_eq!(places.len(), 2);
        assert_eq!(places[1].t, outline.lines[line].t.1);
    }

    #[test]
    fn the_long_sides_of_a_narrow_hole_are_looked_at_in_few_places() {
        for (width, meet) in [(2.0, true), (2.02, true), (2.035, false), (2.1, false)] {
            let mut path = shapes::rectangle(Rect::new(-10.0, -10.0, 410.0, 10.0));
            let mut hole = shapes::rectangle(Rect::new(0.0, 0.0, 400.0, width));
            hole.reverse();
            path.subpaths.extend(hole.subpaths);
            let outline = Outline::new(&path, MAX_LINES).unwrap();
            let sides = outline.contours[1].clone().filter(|&i| outline.lines[i].a.y == outline.lines[i].b.y);
            assert_eq!(sides.clone().count(), 2);
            for line in sides {
                let (places, _) = measured_edge(&outline, 1, line, true);
                let added = places.len() - 1;
                assert!(added < 100, "width {width}, line {line}: {added} places");
                // Near its ends a side meets the short ones.
                let middle: Vec<_> = places.iter().filter(|p| (2.0..398.0).contains(&p.p.x)).collect();
                assert!(!middle.is_empty(), "width {width}, line {line}");
                assert!(middle.iter().all(|p| p.met == meet && (p.depth - REACH).abs() < 1e-9), "width {width}, line {line}");
            }
        }
    }

    /// An edge that one line ahead of it limits evenly is looked at where that starts and ends, and goes
    /// as far in between as when it is looked at closely: squares in rows, a comb, and two bars with two
    /// islands between them, which are near a part of an edge only. The tip of one almost touches it.
    #[test]
    fn an_edge_that_goes_out_evenly_is_looked_at_in_few_places() {
        let block = |x: f64, y: f64, width: f64, height: f64| vec![(x, y), (x + width, y), (x + width, y + height), (x, y + height)];
        let rows = (0..25).map(|i| block(3.3 * f64::from(i % 5), 3.3 * f64::from(i / 5), 2.4, 2.4)).collect();
        let tooth = |i: i32| [(0.0, 5.0), (1.2, 5.0), (1.2, 1.0), (2.0, 1.0)].map(|(x, y)| (2.0 * f64::from(i) + x, y));
        let comb = vec![(0..6).flat_map(tooth).chain([(12.0, 0.0), (0.0, 0.0)]).collect()];
        let tip = vec![(2.0, 3.05), (2.9, 3.7), (2.5, 3.8)];
        let islands = vec![block(0.0, 0.0, 10.0, 3.0), block(0.0, 4.2, 10.0, 3.0), block(4.9, 3.5, 0.2, 0.2), tip];
        // How many times fewer places and comparisons it takes at least.
        for (what, polygons, fewer) in [("squares in rows", rows, 2), ("a comb", comb, 2), ("islands", islands, 1)] {
            for angle in [0.0_f64, 0.3] {
                let (sin, cos) = angle.sin_cos();
                let turned = |(x, y): &(f64, f64)| Point::new(x * cos - y * sin, x * sin + y * cos);
                let subpath = |points: &Vec<(f64, f64)>| SubPath::polyline(&points.iter().map(turned).collect::<Vec<_>>(), true);
                let outline = Outline::new(&PathData::new(polygons.iter().map(subpath).collect()), MAX_LINES).unwrap();
                let (mut few, mut many, mut worked) = (0, 0, (0, 0));
                for (contour, lines) in outline.contours.iter().enumerate() {
                    for line in lines.clone() {
                        let measured = |sparse| measured_edge(&outline, contour, line, sparse);
                        let ((sparse, less), (close, more)) = (measured(true), measured(false));
                        (few, many, worked) = (few + sparse.len(), many + close.len(), (worked.0 + less, worked.1 + more));
                        for place in &close {
                            let next = sparse.partition_point(|p| p.t < place.t).max(1);
                            let (a, b) = (&sparse[next - 1], &sparse[next]);
                            let depth = a.depth + (b.depth - a.depth) * ((place.t - a.t) / (b.t - a.t));
                            assert!((depth - place.depth).abs() < 0.011, "{what}, line {line} at {:?}: {depth} for {}", place.p, place.depth);
                        }
                    }
                }
                assert!(fewer * few < many, "{what}: {few} places of {many}");
                assert!(fewer * worked.0 < worked.1, "{what}: {worked:?} comparisons");
            }
        }
    }

    /// An edge with nothing but walls behind it, such as the other side of a thin area, goes as far as
    /// [`REACH`] and gets no places between its ends: a straight edge and one that is a part of a curve. One
    /// wall ahead is enough to divide it.
    #[test]
    fn walls_behind_an_edge_add_no_places() {
        let [a, b, c, d] = [(0.0, 0.0), (40.0, 0.0), (40.0, -3.0), (0.0, -3.0)].map(Point::from);
        for (what, rise) in [("straight", 0.0), ("curved", 1.0)] {
            let [left, right] = [(13.0, rise), (27.0, rise)].map(Point::from);
            let handles = if rise > 0.0 { (left, right) } else { (a, b) };
            let corners = vec![Anchor::with_handles(a, a, handles.0), Anchor::with_handles(b, handles.1, b), Anchor::corner(c), Anchor::corner(d)];
            let outline = Outline::new(&PathData::single(SubPath::new(corners, true)), MAX_LINES).unwrap();
            let line = outline.contours[0].clone().find(|&i| outline.lines[i].a.y >= 0.0 && outline.lines[i].b.y >= 0.0).unwrap();
            let l = &outline.lines[line];
            let places = |away: f64| {
                let out = outline.side(l.curve, f64::midpoint(l.t.0, l.t.1)).1;
                let walls = Walls::new(vec![(l.a + out * away, l.b + out * away)], 0.25);
                let near = Ahead { walls: walls.walls.clone(), own: vec![], sparse: true };
                let work = &mut 1_000_000;
                let [from, to] = [l.t.0, l.t.1].map(|t| outline.place(l.curve, t, &walls, &near, work));
                let mut places = vec![from];
                outline.measure(l.curve, from, to, &walls, &near, &mut places, work);
                places
            };
            let behind = places(-0.3);
            assert_eq!(behind.iter().map(|p| p.depth).collect::<Vec<_>>(), [REACH; 2], "{what}");
            let ahead = places(0.8);
            assert!(ahead.len() > 8 && ahead.iter().all(|p| (p.depth - 0.55).abs() < 0.02), "{what}: {} places", ahead.len());
        }
    }

    /// A curve that turns aside and back between its first end and its middle stops before a wall that is ahead
    /// of it only there. The wall lies behind the edge at both ends and in the middle.
    #[test]
    fn a_wall_ahead_of_one_place_on_a_curve_is_found() {
        let [a, b, c, d] = [(0.0, 0.0), (3.5, 0.1), (3.5, -3.0), (0.0, -3.0)].map(Point::from);
        let handles = (Point::new(0.5, 1.0 / 30.0), Point::new(-1.0, 1.0 / 15.0));
        let corners = vec![Anchor::with_handles(a, a, handles.0), Anchor::with_handles(b, handles.1, b), Anchor::corner(c), Anchor::corner(d)];
        let outline = Outline::new(&PathData::single(SubPath::new(corners, true)), MAX_LINES).unwrap();
        let walls = Walls::new(vec![(Point::new(-0.5, -0.2), Point::new(-0.5, -3.0))], 0.25);
        let near = Ahead { walls: walls.walls.clone(), own: vec![], sparse: true };
        let work = &mut 1_000_000;
        let [from, middle, to] = [0.0, 0.5, 1.0].map(|t| outline.place(0, t, &walls, &near, work));
        assert_eq!([from.depth, middle.depth, to.depth], [REACH; 3]);
        let mut places = vec![from];
        outline.measure(0, from, to, &walls, &near, &mut places, work);
        // At a quarter of the curve the way out runs straight to the left, 0.225 points above the end of the wall.
        let least = places.iter().map(|p| p.depth).fold(REACH, f64::min);
        assert!((least - 0.516).abs() < 1e-3, "{least}");
    }

    /// A line that crosses an edge limits its ends from two sides. The edge doesn't go out where they
    /// cross, so it is looked at closely.
    #[test]
    fn a_line_that_crosses_an_edge_changes_how_far_it_goes_out() {
        let outline = Outline::new(&shapes::rectangle(Rect::new(0.0, -1.0, 0.35, 0.0)), MAX_LINES).unwrap();
        let l = outline.lines.iter().find(|l| l.a.y == 0.0 && l.b.y == 0.0).unwrap();
        let walls = Walls::new(vec![], 0.25);
        let near =
            Ahead { walls: vec![], own: vec![Own { a: Point::new(-1.0, -0.103), b: Point::new(1.0, 0.097), whole: true, same: true }], sparse: true };
        let mut work = 1000;
        let [from, to] = [l.t.0, l.t.1].map(|t| outline.place(l.curve, t, &walls, &near, &mut work));
        let mut places = vec![from];
        outline.measure(l.curve, from, to, &walls, &near, &mut places, &mut work);
        for i in 1..=20 {
            let t = from.t + (to.t - from.t) * f64::from(i) / 21.0;
            let place = outline.place(l.curve, t, &walls, &near, &mut work);
            let next = places.partition_point(|p| p.t < t);
            let (a, b) = (&places[next - 1], &places[next]);
            let depth = a.depth + (b.depth - a.depth) * ((t - a.t) / (b.t - a.t));
            assert!((depth - place.depth).abs() < 0.02, "at {:?}: {depth} for {}", place.p, place.depth);
        }
    }

    /// A stretch short enough to stay whole is kept without a look at what is ahead of it, and a longer
    /// one is divided until its parts are that short, or until the work runs out.
    #[test]
    fn a_short_stretch_is_not_compared_with_what_is_ahead() {
        let outline = Outline::new(&shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), MAX_LINES).unwrap();
        let l = &outline.lines[0];
        let (p, out) = outline.side(l.curve, 0.5);
        let across = Vec2::new(-out.y, out.x) * 0.5;
        let (a, b) = (p + out - across, p + out + across);
        for (what, lines, outer) in [("its own lines", 50, 0), ("walls", 0, 50), ("both", 50, 50)] {
            let walls = Walls::new(vec![(a, b); outer], 0.25);
            let near = Ahead { walls: walls.walls.clone(), own: vec![Own { a, b, whole: true, same: true }; lines], sparse: false };
            // How many places are added, and the work that is left.
            let measured = |to: f64, mut work: usize| {
                let ends = [0.0, to].map(|t| outline.place(l.curve, t, &walls, &near, &mut { usize::MAX }));
                let mut places = vec![];
                outline.measure(l.curve, ends[0], ends[1], &walls, &near, &mut places, &mut work);
                (places.len(), work)
            };
            assert_eq!(measured(STEP / 2.0, 10), (1, 10), "{what}, a short stretch");
            let (places, left) = measured(1.5 * STEP, 1000);
            assert!(places == 2 && left < 1000, "{what}, a longer one: {places} places, {left} left");
            assert_eq!(measured(1.5 * STEP, 10), (1, 0), "{what}, a longer one with too little work");
        }
    }

    /// The part of a line that an edge is, and the area beyond it.
    type Beyond = ((f64, f64), Option<usize>);

    /// What lies beyond the edges of a bar `length` points long, and the work that takes. The bar lies in
    /// a hole whose outline goes through `notch` above the bar, and there are `dots` cut out further up.
    fn beyond_a_bar(length: f64, notch: &[(f64, f64)], dots: u32) -> (Vec<Beyond>, usize) {
        let hole = [(0.0, 0.0), (0.0, 10.0)].into_iter().chain(notch.iter().copied()).chain([(length, 10.0), (length, 0.0)]);
        let hole = SubPath::polyline(&hole.map(Point::from).collect::<Vec<_>>(), true);
        let dot = |x: f64| SubPath::polyline(&[(x, 15.0), (x, 16.0), (x + 1.0, 16.0), (x + 1.0, 15.0)].map(Point::from), true);
        let around = shapes::rectangle(Rect::new(-10.0, -10.0, 1010.0, 20.0));
        let holes = [hole].into_iter().chain((0..dots).map(|i| dot(30.0 * f64::from(i))));
        let around = PathData::new(around.subpaths.into_iter().chain(holes).collect());
        let bar = shapes::rectangle(Rect::new(0.0, 0.0, length, 10.0));
        let mut areas = Areas::new([(&around, 0), (&bar, 0)].into_iter(), 1, 0.25);
        let mut work = usize::MAX;
        assert!(areas.find_edges(1, usize::MAX, &mut work));
        (areas.edges_of(1).iter().map(|e| (e.t, e.beyond)).collect(), usize::MAX - work)
    }

    /// Where one area lies beyond all of a long straight line, following it from cell to cell takes
    /// fewer comparisons than looking at each step.
    #[test]
    fn a_long_line_with_one_area_beyond_it_is_followed_from_cell_to_cell() {
        let (edges, comparisons) = beyond_a_bar(1000.0, &[], 30);
        assert_eq!(edges, [((0.0, 1.0), Some(0)); 4]);
        assert!((comparisons as f64) < 1000.0 / STEP, "{comparisons} comparisons for a long bar");
    }

    /// A notch in the area beyond a line gets an edge of its own, which is the same whether the way up
    /// to the notch is looked at step by step or from cell to cell.
    #[test]
    fn a_notch_beside_a_long_line_has_an_edge_of_its_own() {
        let notch = [(299.0, 10.0), (299.0, 12.0), (301.0, 12.0), (301.0, 10.0)];
        let ((steps, more), (cells, less)) = (beyond_a_bar(1000.0, &notch, 0), beyond_a_bar(1000.0, &notch, 30));
        let free: Vec<_> = cells.iter().filter(|(_, beyond)| beyond.is_none()).collect();
        let [((from, to), _)] = free[..] else { panic!("one edge with nothing beyond it, not {cells:?}") };
        assert!((1000.0 * (to - from) - 2.0).abs() < 2.0 * FINE, "{from} to {to}");
        assert_eq!((cells.len(), cells), (6, steps));
        assert!(2 * less < more, "{more} comparisons step by step and {less} from cell to cell");
    }

    /// The places beside a curved line lie further out in the middle than the straight way from the first one
    /// to the last, and only they lie in a slot that ends between the two. The slot is found all the same.
    #[test]
    fn a_slot_beside_a_curved_line_has_an_edge_of_its_own() {
        // The upper side of the bar is a little less than `FLAT` from its chord, so one line stands for it.
        let [left, right] = [(2.0 / 3.0, -0.0066), (4.0 / 3.0, -0.0066)].map(Point::from);
        let [a, b, c, d] = [(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (0.0, 1.0)].map(Point::from);
        let corners = vec![Anchor::with_handles(a, a, left), Anchor::with_handles(b, right, b), Anchor::corner(c), Anchor::corner(d)];
        let bar = PathData::single(SubPath::new(corners, true));
        let dots = (0..16).map(|i| -9.0 + 1.25 * f64::from(i)).map(|x| Rect::new(x, 4.0, x + 1.0, 5.0));
        let slot = Rect::new(0.7, -1.0, 1.3, -0.0428);
        let holes = [bar.clone()].into_iter().chain(dots.chain([slot]).map(shapes::rectangle)).map(|mut hole| {
            hole.reverse();
            hole
        });
        let around = [shapes::rectangle(Rect::new(-10.0, -10.0, 12.0, 11.0))].into_iter().chain(holes);
        let around = PathData::new(around.flat_map(|path| path.subpaths).collect());
        let mut areas = Areas::new([(&around, 0), (&bar, 0)].into_iter(), 1, 0.25);
        assert!(areas.outlines[0].cells.is_some() && areas.outlines[1].lines.len() == 4);
        assert!(areas.find_edges(1, usize::MAX, &mut { usize::MAX }));
        let free: Vec<_> = areas.edges_of(1).iter().filter(|e| e.beyond.is_none()).map(|e| (e.a.x, e.b.x)).collect();
        let [(from, to)] = free[..] else { panic!("one edge with nothing beyond it, not {free:?}") };
        assert!((from - 0.7).abs() < 2.0 * FINE && (to - 1.3).abs() < 2.0 * FINE, "{from} to {to}");
    }

    /// A long slanted line takes about half as much work again as a look at each place on it at most, also
    /// where the way along it passes a cell with more than a thousand lines that holds none of the places.
    #[test]
    fn a_slanted_line_among_many_others_takes_about_the_work_of_its_places() {
        let quad = |corners: [(f64, f64); 4]| SubPath::polyline(&corners.map(Point::from), true);
        // A bar from one corner of a square to the other, and a cluster of tiny dots cut out beside it.
        let bar = PathData::new(vec![quad([(0.0, 0.0), (20.0, 20.0), (20.0, 21.0), (0.0, 1.0)])]);
        let mut hole = bar.clone();
        hole.reverse();
        let places = (0..20 * 20).map(|i| (9.2 + 0.01 * f64::from(i % 20), 8.3 + 0.01 * f64::from(i / 20)));
        let dots = places.map(|(x, y)| quad([(x, y), (x, y + 0.005), (x + 0.005, y + 0.005), (x + 0.005, y)]));
        let around = shapes::rectangle(Rect::new(-10.0, -10.0, 30.0, 30.0));
        let around = PathData::new(around.subpaths.into_iter().chain(hole.subpaths).chain(dots).collect());
        let mut areas = Areas::new([(&around, 0), (&bar, 0)].into_iter(), 1, 0.25);
        let given = 100_000_000;
        let mut work = given;
        let near = areas.near(1, &mut work);
        let steps = (20.0 * std::f64::consts::SQRT_2 / STEP).ceil() as usize;
        work = given;
        for k in 0..steps {
            let (p, out) = areas.outlines[1].side(0, (k as f64 + 0.5) / steps as f64);
            assert_eq!(areas.at(p + out * (2.0 * CLOSE), &near, Some(0), &mut work), Some(0));
        }
        let looks = given - work;
        work = given;
        assert!(areas.find_edges(1, given, &mut work));
        // The bar has two such lines and two short ones.
        assert!(given - work < 3 * looks, "{} comparisons, {looks} for a look at each place on one line", given - work);
    }

    /// A slanted narrow hole closes on its own. Looking for islands and walls in its box takes bounded
    /// work per line even when the box holds thousands of other holes.
    #[test]
    fn a_slanted_narrow_hole_limits_the_work_of_looking_near_it() {
        let across = || (0..=24).map(|i| 3.0 * f64::from(i));
        let points: Vec<_> = across().map(|d| Point::new(d, d + 1.0)).chain(across().rev().map(|d| Point::new(d, d))).collect();
        let hole = SubPath::polyline(&points, true);
        let mut around = shapes::rectangle(Rect::new(-10.0, -10.0, 82.0, 82.0));
        around.subpaths.push(hole);
        let walls = Walls::new(vec![], 0.25);
        let given = 1_000_000;
        let mut work = given;
        assert!(Outline::new(&around, MAX_LINES).unwrap().narrow_hole(1, &walls, &mut work));

        let places = (0..72 * 72).map(|i| (f64::from(i % 72), f64::from(i / 72)));
        around.subpaths.extend(places.filter(|(x, y)| (x - y).abs() > 2.0).map(|(x, y)| {
            let corners = [(x, y), (x, y + 0.1), (x + 0.1, y + 0.1), (x + 0.1, y)];
            SubPath::polyline(&corners.map(Point::from), true)
        }));
        let outline = Outline::new(&around, MAX_LINES).unwrap();
        let lines = outline.contours[1].len();
        work = given;
        assert!(!outline.narrow_hole(1, &walls, &mut work));
        // One more than the looks are given shows that they need more.
        assert!(given - work <= lines * (1 + CONTOUR_LOOKS) + 1, "{} comparisons for {lines} lines", given - work);
    }

    /// A hole with three lines gets enough work for a look at each line of an outline and each wall where
    /// those are not looked up in cells.
    #[test]
    fn a_narrow_hole_with_few_lines_is_compared_with_all_that_have_no_cells() {
        let triangle = |i: u32| {
            let x = 3.0 * f64::from(i);
            SubPath::polyline(&[(x, 0.0), (x, 1.0), (x + 1.0, 0.0)].map(Point::from), true)
        };
        let mut around = shapes::rectangle(Rect::new(-2.0, -2.0, 62.0, 3.0));
        around.subpaths.extend((0..20).map(triangle));
        let outline = Outline::new(&around, MAX_LINES).unwrap();
        let walls = Walls::new(vec![(Point::new(-2.0, 9.0), Point::new(62.0, 9.0)); FEW], 0.25);
        assert_eq!((outline.lines.len(), outline.cells.is_none(), walls.cells.is_none()), (FEW, true, true));
        let given = 1_000_000;
        let mut work = given;
        assert!(outline.narrow_hole(1, &walls, &mut work));
        assert_eq!(given - work, 3 + 2 * FEW);
    }

    /// The outer edge of a narrow part of an area is no hole, which is told without a comparison. A hole of
    /// the same size in another area is a narrow one.
    #[test]
    fn the_edge_of_a_narrow_part_is_no_narrow_hole() {
        let part = shapes::rectangle(Rect::new(4.5, 0.0, 5.5, 20.0));
        let mut hole = part.clone();
        hole.reverse();
        let mut around = shapes::rectangle(Rect::new(0.0, -5.0, 10.0, 25.0));
        around.subpaths.extend(hole.subpaths);
        let walls = Walls::new(vec![], 0.25);
        let given = 1_000;
        let mut work = given;
        assert!(Outline::new(&around, MAX_LINES).unwrap().narrow_hole(1, &walls, &mut work));
        work = given;
        assert!(!Outline::new(&part, MAX_LINES).unwrap().narrow_hole(0, &walls, &mut work));
        assert_eq!(work, given);
    }

    /// A closed outline with straight sides between `corners`.
    fn polygon(corners: &[(f64, f64)]) -> PathData {
        let corners: Vec<_> = corners.iter().copied().map(Point::from).collect();
        PathData::single(SubPath::polyline(&corners, true))
    }

    /// A contour with room around it has nothing near that limits how far its edges go: they gain the same
    /// with a look at what is near and without one. Each shape is also turned, and runs the other way.
    #[test]
    fn edges_of_a_contour_with_room_gain_the_same_without_a_look_at_what_is_near() {
        let dot = |x: f64, rx: f64, ry: f64| shapes::ellipse(Rect::new(x - rx, -ry, x + rx, ry));
        let square = |half: f64| shapes::rectangle(Rect::new(-half, -half, half, half));
        let hole = |mut path: PathData| {
            path.reverse();
            path
        };
        let wide_hole = || vec![square(20.0), hole(dot(0.0, 6.0, 6.0))];
        let with = |island: PathData| [wide_hole(), vec![island]].concat();
        // Twelve corners on a circle for each time around it.
        let round = |times: i32| {
            let corners = (0..12 * times).map(|i| (f64::from(i) * std::f64::consts::FRAC_PI_6).sin_cos());
            polygon(&corners.map(|(y, x)| (3.0 * x, 3.0 * y)).collect::<Vec<_>>())
        };
        // Each side of this hexagon is four lines, which are short enough for a hole with room.
        let hexagon = {
            let corner = |i: u32| (Vec2::from_angle(f64::from(i) * std::f64::consts::FRAC_PI_3) * 2.8).to_point();
            let places = (0..24).map(|i| corner(i / 4).lerp(corner(i / 4 + 1), f64::from(i % 4) / 4.0));
            PathData::single(SubPath::polyline(&places.collect::<Vec<_>>(), true))
        };
        // A hole whose bounds overlap those of one around the origin with a radius of 3.
        let other = shapes::ellipse(Rect::new(2.0, 2.0, 8.0, 8.0));
        for (what, parts, contour, wall, roomy) in [
            ("a round hole", vec![square(20.0), hole(dot(0.0, 1.25, 1.25))], 1, None, true),
            ("a hole that is too narrow", vec![square(20.0), hole(dot(0.0, 1.1, 1.1))], 1, None, false),
            ("a hole that is a little too narrow", vec![square(20.0), hole(dot(0.0, 1.15, 1.15))], 1, None, false),
            ("a wide hole", vec![square(40.0), hole(dot(0.0, 12.0, 12.0))], 1, None, true),
            ("a hole with long lines", vec![square(40.0), hole(dot(0.0, 17.0, 17.0))], 1, None, false),
            ("an oval hole", vec![square(20.0), hole(dot(0.0, 4.0, 3.0))], 1, None, true),
            ("an oval hole with narrow ends", vec![square(20.0), hole(dot(0.0, 4.0, 1.2))], 1, None, false),
            ("a square hole", vec![square(20.0), hole(square(1.5))], 1, None, false),
            ("a hole with six corners", vec![square(20.0), hole(hexagon)], 1, None, false),
            ("a hole beside another", vec![square(20.0), hole(dot(0.0, 3.0, 3.0)), hole(other)], 1, None, true),
            ("a hole with an island", with(dot(0.0, 1.0, 1.0)), 1, None, false),
            ("the island", with(dot(0.0, 1.0, 1.0)), 2, None, true),
            ("an island near the side of its hole", with(dot(0.0, 5.0, 5.0)), 2, None, false),
            ("a hole with a wall in it", wide_hole(), 1, Some([(0.0, 0.0), (1.0, 0.0)]), false),
            ("a hole beside a wall", wide_hole(), 1, Some([(6.2, -10.0), (6.2, 10.0)]), false),
            ("a hole far from a wall", wide_hole(), 1, Some([(16.0, -10.0), (16.0, 10.0)]), true),
            ("a round part", vec![dot(0.0, 3.0, 3.0)], 0, None, true),
            ("a small round part", vec![dot(0.0, 0.1, 0.1)], 0, None, false),
            ("a square part", vec![square(5.0)], 0, None, true),
            ("a part near another", vec![dot(0.0, 3.0, 3.0), dot(7.0, 3.0, 3.0)], 0, None, false),
            ("a part far from another", vec![dot(0.0, 3.0, 3.0), dot(12.0, 3.0, 3.0)], 0, None, true),
            ("a part with a dent", vec![polygon(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (5.0, 9.0), (0.0, 10.0)])], 0, None, false),
            ("a part that goes around once", vec![round(1)], 0, None, true),
            ("a part that goes around twice", vec![round(2)], 0, None, false),
            ("a line there and back", vec![polygon(&[(0.0, 0.0), (10.0, 0.0)])], 0, None, false),
        ] {
            let path = PathData::new(parts.into_iter().flat_map(|part: PathData| part.subpaths).collect());
            for (how, angle, back) in [("as it is", 0.0, false), ("turned", 30.0, false), ("the other way", 0.0, true)] {
                let turn = rotate_deg(angle);
                let mut path = path.transformed(turn);
                if back {
                    path.reverse();
                }
                let wall = wall.map(|ends: [(f64, f64); 2]| ends.map(|p| turn * Point::from(p)));
                let walls = Walls::new(wall.into_iter().map(|[a, b]| (a, b)).collect(), 0.25);
                let outline = Outline::new(&path, MAX_LINES).unwrap();
                assert_eq!(outline.roomy(contour, &walls, &mut { usize::MAX }), roomy, "{what}, {how}");
                // The new outline, and how many comparisons its edges take.
                let gained = |roomy: bool| {
                    let (mut pieces, mut work) = (vec![], usize::MAX);
                    for (line, l) in outline.contours[contour].clone().zip(outline.lines_of(contour)) {
                        let edge = Edge { contour, line, curve: l.curve, t: l.t, a: l.a, b: l.b, beyond: None };
                        outline.strips(&edge, 0.0, &walls, roomy, &mut work, &mut pieces);
                    }
                    let looks = usize::MAX - work;
                    (outline.drawn(contour, pieces, &walls, &mut work), looks)
                };
                if roomy {
                    let ((free, none), (looked, some)) = (gained(true), gained(false));
                    assert_eq!(free, looked, "{what}, {how}");
                    assert!(none == 0 && some > 0, "{what}, {how}: {none} and {some} comparisons");
                }
            }
        }
    }

    /// A hole has no room when the work runs out before all that is near it has been looked at. That takes
    /// bounded work for each of its lines, also with thousands of other lines in the hole.
    #[test]
    fn looking_for_room_around_a_hole_takes_bounded_work() {
        let mut around = shapes::rectangle(Rect::new(-20.0, -20.0, 30.0, 30.0));
        let mut hole = shapes::ellipse(Rect::new(-2.0, -2.0, 10.0, 10.0));
        hole.reverse();
        around.subpaths.extend(hole.subpaths);
        let walls = Walls::new(vec![], 0.25);
        let outline = Outline::new(&around, MAX_LINES).unwrap();
        let lines = outline.contours[1].len();
        assert_eq!([lines, 4 * lines].map(|mut work| outline.roomy(1, &walls, &mut work)), [false, true]);

        let places = (0..30 * 30).map(|i| (0.25 * f64::from(i % 30), 0.25 * f64::from(i / 30)));
        around.subpaths.extend(places.flat_map(|(x, y)| shapes::rectangle(Rect::new(x, y, x + 0.1, y + 0.1)).subpaths));
        let given = 1_000_000;
        let mut work = given;
        assert!(!Outline::new(&around, MAX_LINES).unwrap().roomy(1, &walls, &mut work));
        // One more than the looks are given shows that they need more.
        assert!(given - work <= lines * (1 + CONTOUR_LOOKS) + 1, "{} comparisons for {lines} lines", given - work);
    }

    /// Room around a contour is of use when areas cover all of its edges and one of them takes up its whole
    /// line. Other contours are extended without a check for room, which takes comparisons from the limit.
    #[test]
    fn room_is_looked_for_only_where_an_edge_can_use_it() {
        let square = shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0));
        let mut hole = square.clone();
        hole.reverse();
        let mut frame = shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0));
        frame.subpaths.extend(hole.subpaths);
        // The frame with one side left out, a half of the frame, and a quarter of it.
        let open = [(-10.0, 5.0), (-10.0, -10.0), (10.0, -10.0), (10.0, 5.0), (5.0, 5.0), (5.0, -5.0), (-5.0, -5.0), (-5.0, 5.0)];
        let half = |x: f64| {
            let inner = [(0.0, 5.0), (5.0 * x, 5.0), (5.0 * x, -5.0), (0.0, -5.0)];
            polygon(&[[(0.0, -10.0), (10.0 * x, -10.0), (10.0 * x, 10.0), (0.0, 10.0)], inner].concat())
        };
        let quarter = |x: f64, y: f64| {
            let inner = [(5.0 * x, 0.0), (5.0 * x, 5.0 * y), (0.0, 5.0 * y)];
            polygon(&[[(0.0, 10.0 * y), (10.0 * x, 10.0 * y), (10.0 * x, 0.0)], inner].concat())
        };
        let quarters = [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)].map(|(x, y)| quarter(x, y));
        for (what, over, checks) in [
            ("one area around it", vec![frame], 1),
            ("a side that no area covers", vec![polygon(&open)], 0),
            ("two sides with one area on each", vec![half(1.0), half(-1.0)], 1),
            ("two areas on each side", quarters.to_vec(), 0),
        ] {
            let mut areas = Areas::new([&square].into_iter().chain(&over).map(|path| (path, 0)), 1, 0.25);
            ROOM_CHECKS.set(0);
            let wide = areas.extended(0, &square, &mut { usize::MAX }).unwrap();
            assert_eq!(ROOM_CHECKS.take(), checks, "{what}");
            assert!(wide.to_bezpath().contains(Point::new(5.5, 2.0)), "{what}");
        }
    }

    /// The ground under small dots is extended with less than a quarter of the comparisons where the dots
    /// are wide enough to leave room for its edges.
    #[test]
    fn holes_with_room_take_few_comparisons_to_extend() {
        let looks = |radius: f64| {
            let places = (0..25).map(|i| Point::new(8.0 * f64::from(i % 5), 8.0 * f64::from(i / 5)));
            let dots = places.map(|p| shapes::ellipse(Rect::from_center_size(p, (2.0 * radius, 2.0 * radius))));
            let dots = PathData::new(dots.flat_map(|dot| dot.subpaths).collect());
            let mut holes = dots.clone();
            holes.reverse();
            let mut around = shapes::rectangle(Rect::new(-20.0, -20.0, 60.0, 60.0));
            around.subpaths.extend(holes.subpaths);
            let mut areas = Areas::new([(&around, 0), (&dots, 0)].into_iter(), 1, 0.25);
            let mut work = usize::MAX;
            assert_eq!([0, 1].map(|i| areas.find_edges(i, usize::MAX, &mut work)), [true, true]);
            let given = 1_000_000;
            work = given;
            let wide = areas.extended(0, &around, &mut work).unwrap();
            assert!(wide.to_bezpath().contains(Point::new(radius - 0.5, 0.0)), "the ground goes under a dot of radius {radius}");
            given - work
        };
        let (roomy, tight) = (looks(1.25), looks(1.1));
        assert!(4 * roomy < tight, "{roomy} comparisons with room, {tight} without");
    }

    /// Strips along the longer side of the area they take up are found by their place across it. Ones
    /// as large as the whole area are each looked at once, not once for every column they cross.
    #[test]
    fn long_bounds_are_compared_at_most_once() {
        let near = |bounds: &[Option<Rect>], limit: usize| {
            let mut work = limit;
            let found = Columns::new(bounds).near(Rect::new(0.0, 49.5, 1000.0, 50.5), bounds, &mut work);
            (found, limit - work)
        };
        let strips: Vec<Option<Rect>> = (0..100).map(f64::from).map(|y| Some(Rect::new(0.0, y, 1000.0, y + 1.0))).collect();
        let (found, compared) = near(&strips, 1000);
        assert_eq!(found, [49, 50]);
        assert!(compared < strips.len() / 2, "{compared} comparisons");
        let large = [Some(Rect::new(0.0, 0.0, 1000.0, 100.0)); 100];
        let (found, compared) = near(&large, 1000);
        assert_eq!((found.len(), compared), (100, 100));
        // One comparison too few: none are found, and what there was is used up.
        assert_eq!(near(&large, 99), (vec![], 99));
    }

    /// The squares of a grid around a place are found with fewer comparisons than there are squares in a
    /// column, whether they start, end or only touch there.
    #[test]
    fn bounds_along_a_column_are_found_by_their_place() {
        let side = 60;
        let square = |i: i32| Rect::from_origin_size((f64::from(i % side), f64::from(i / side)), (1.0, 1.0));
        let squares: Vec<Option<Rect>> = (0..side * side).map(|i| Some(square(i))).collect();
        let columns = Columns::new(&squares);
        let near = |reach: Rect| {
            let mut work = squares.len();
            let found = columns.near(reach, &squares, &mut work);
            (found, squares.len() - work)
        };
        let index = |x: i32, y: i32| usize::try_from(y * side + x).unwrap();
        for (reach, there) in [
            (Rect::new(20.5, 40.5, 20.5, 40.5), vec![index(20, 40)]),
            (Rect::new(20.5, 40.2, 21.5, 41.4), vec![index(20, 40), index(21, 40), index(20, 41), index(21, 41)]),
            (Rect::new(20.5, 41.0, 20.5, 41.0), vec![index(20, 40), index(20, 41)]),
            (Rect::new(-1.0, -1.0, 0.0, 0.0), vec![index(0, 0)]),
        ] {
            let (found, compared) = near(reach);
            assert_eq!(found, there, "{reach:?}");
            assert!(compared < side as usize, "{compared} comparisons at {reach:?}");
        }
    }

    /// A short column takes one comparison for each of its bounds. A longer one takes those of two
    /// searches and one for each of the bounds between the two places they find. With one comparison
    /// fewer, none are found.
    #[test]
    fn a_lookup_in_a_column_takes_all_of_its_comparisons() {
        // How many comparisons it takes to find `there`, the bounds that meet `reach`.
        let compared = |bounds: &[Option<Rect>], reach: Rect, there: &[usize]| {
            let columns = Columns::new(bounds);
            let near = |mut work: usize| (columns.near(reach, bounds, &mut work), work);
            let (found, left) = near(1000);
            assert_eq!(found, there, "{reach:?}");
            let count = 1000 - left;
            assert_eq!(near(count), (found, 0), "{count} comparisons available at {reach:?}");
            assert_eq!(near(count - 1), (vec![], 0), "one fewer than {count} available at {reach:?}");
            count
        };
        let bounds = [(0.0, 1.0), (10.0, 11.0), (12.0, 13.0), (19.0, 20.0)].map(|(lo, hi)| Some(Rect::new(lo, 0.0, hi, 1.0)));
        assert_eq!(compared(&bounds, Rect::new(0.5, 0.5, 0.5, 0.5), &[0]), 1);
        assert_eq!(compared(&bounds, Rect::new(12.5, 0.5, 12.5, 0.5), &[2]), 3);

        // The first column lists 17 bounds, one above the other.
        let bounds: Vec<_> =
            (0..17).map(|y| Some(Rect::new(0.0, f64::from(y), 1.0, f64::from(y + 1)))).chain([Some(Rect::new(64.0, 0.0, 65.0, 1.0))]).collect();
        assert!(compared(&bounds, Rect::new(0.5, 0.0, 0.5, 17.0), &(0..17).collect::<Vec<_>>()) > 17);
        assert!(compared(&bounds, Rect::new(0.5, 3.5, 0.5, 3.5), &[3]) < 17);
    }

    /// A way that no line meets is clear as a whole with just as many comparisons as it takes, and not
    /// with one fewer. In an outline without cells, or with cells no longer than two steps, none of it
    /// counts as clear, and that takes no work.
    #[test]
    fn a_clear_way_needs_all_of_its_comparisons() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut path = square.clone();
        for i in 0..16 {
            let x = 12.0 + 2.0 * f64::from(i);
            path.subpaths.extend(shapes::rectangle(Rect::new(x, 0.0, x + 1.0, 1.0)).subpaths);
        }
        let outline = Outline::new(&path, MAX_LINES).unwrap();
        assert!(outline.cells.as_ref().is_some_and(|cells| cells.size > 2.0 * STEP));
        let (a, b) = (Point::new(2.0, 5.0), Point::new(8.0, 5.0));
        let given = 10_000;
        let mut work = given;
        assert_eq!(outline.clear(a, b, given, &mut work), 1.0);
        let comparisons = given - work;
        work = given;
        assert_eq!(outline.clear(a, b, comparisons, &mut work), 1.0);
        work = given;
        assert!(outline.clear(a, b, comparisons - 1, &mut work) < 1.0);

        let plain = Outline::new(&square, MAX_LINES).unwrap();
        assert!(plain.cells.is_none());
        work = given;
        assert_eq!((plain.clear(a, b, given, &mut work), work), (0.0, given));

        let small = Affine::scale(0.05);
        let fine = Outline::new(&path.transformed(small), MAX_LINES).unwrap();
        assert!(fine.cells.as_ref().is_some_and(|cells| cells.size <= 2.0 * STEP));
        work = given;
        assert_eq!((fine.clear(small * a, small * b, given, &mut work), work), (0.0, given));
    }

    /// A way ends where a line all but touches it, so that rounding doesn't decide which side of the way
    /// the line is on. A line a thousandth of a point away leaves it clear.
    #[test]
    fn a_way_ends_at_a_line_that_all_but_touches_it() {
        for (gap, clear) in [(0.0, false), (1e-9, false), (1e-3, true)] {
            let mut path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0));
            for i in 0..16 {
                let x = 4.0 + 2.0 * f64::from(i);
                let mut slot = shapes::rectangle(Rect::new(x, 5.0 + gap, x + 1.0, 8.0));
                slot.reverse();
                path.subpaths.extend(slot.subpaths);
            }
            let outline = Outline::new(&path, MAX_LINES).unwrap();
            assert!(outline.cells.as_ref().is_some_and(|cells| cells.size > 2.0 * STEP));
            let part = outline.clear(Point::new(1.0, 5.0), Point::new(39.0, 5.0), 10_000, &mut 10_000);
            assert_eq!(part == 1.0, clear, "{part} of the way is clear with slots {gap} pt from it");
        }
    }

    /// Whether a point lies in an area doesn't depend on whether its lines are looked up in cells,
    /// for one with a hole and for one with steps, also level with these. In cells it takes a small
    /// part of the comparisons.
    #[test]
    fn an_outline_holds_the_same_points_with_and_without_cells() {
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut hole = shapes::ellipse(Rect::new(30.0, 40.0, 60.0, 70.0));
        hole.reverse();
        let ring = PathData::new(circle.subpaths.into_iter().chain(hole.subpaths).collect());
        let steps = (0..50).map(f64::from).flat_map(|i| [Point::new(2.0 * i, 2.0 * i), Point::new(2.0 * i + 2.0, 2.0 * i)]);
        let steps = PathData::single(SubPath::polyline(&steps.chain([Point::new(0.0, 100.0)]).collect::<Vec<_>>(), true));
        for path in [ring, steps] {
            let outline = Outline::new(&path, MAX_LINES).unwrap();
            let plain = Outline { cells: None, ..Outline::new(&path, MAX_LINES).unwrap() };
            assert!(outline.cells.is_some());
            let (mut work, mut inside) = (100_000, 0);
            for i in 0..400 {
                let p = Point::new(5.3 * f64::from(i % 20) + 0.1, 5.0 * f64::from(i / 20));
                let held = outline.holds(p, &mut work);
                assert_eq!(held, plain.holds(p, &mut 1000), "{p:?}");
                inside += usize::from(held);
            }
            assert!((100..350).contains(&inside), "{inside} inside");
            assert!(100_000 - work < 400 * outline.lines.len() / 5, "{} comparisons", 100_000 - work);
            assert!(!outline.holds(Point::new(10.0, 50.0), &mut 0), "without the work to tell");
        }
    }

    /// Points beside a line that runs through the middles of cells are told apart, whichever way it
    /// runs and leans.
    #[test]
    fn a_line_through_the_middle_of_cells_has_two_sides() {
        // Half of a square, cut along a diagonal, with teeth on a side to make it need cells.
        let teeth = (0..=100).rev().map(|i| Point::new(if i % 2 == 0 { 0.0 } else { 0.5 }, f64::from(i)));
        let half: Vec<_> = [Point::new(100.0, 100.0)].into_iter().chain(teeth).collect();
        for (mirrored, reversed) in [(false, false), (false, true), (true, false), (true, true)] {
            let placed = |p: Point| if mirrored { Point::new(p.x, 100.0 - p.y) } else { p };
            let mut path = PathData::single(SubPath::polyline(&half.iter().map(|p| placed(*p)).collect::<Vec<_>>(), true));
            if reversed {
                path.reverse();
            }
            let outline = Outline::new(&path, MAX_LINES).unwrap();
            assert!(outline.cells.is_some());
            for i in 1..990 {
                let at = 1.0 + 0.1 * f64::from(i) - 0.05;
                let holds = |off: f64| outline.holds(placed(Point::new(at, at + off)), &mut 100_000);
                assert!(holds(0.01) && !holds(-0.01), "at {at}, mirrored {mirrored}, reversed {reversed}");
            }
        }
    }

    /// What lies beyond a curve is found with a small part of the comparisons that looking at each of its
    /// steps takes.
    #[test]
    fn the_steps_of_a_gentle_curve_are_not_all_looked_at() {
        let disc = shapes::ellipse(Rect::new(0.0, 0.0, 400.0, 400.0));
        let mut hole = disc.clone();
        hole.reverse();
        let mut around = shapes::rectangle(Rect::new(-50.0, -50.0, 450.0, 450.0));
        around.subpaths.extend(hole.subpaths);
        let mut areas = Areas::new([(&disc, 0), (&around, 0)].into_iter(), 1, 0.25);
        let given = 10_000_000;
        let mut work = given;
        assert!(areas.find_edges(0, given, &mut work));
        let edges = areas.edges_of(0);
        assert!(edges.len() > FEW && edges.iter().all(|e| e.beyond == Some(1)), "{} edges", edges.len());
        let steps = (edges.iter().map(|e| e.a.distance(e.b)).sum::<f64>() / STEP) as usize;
        assert!(given - work < 4 * steps, "{} comparisons for {steps} steps", given - work);
    }

    /// Of 149 slanted strips over one that all have their bounds near it, only those with a line near it are
    /// looked at, and it goes as far as [`REACH`] under the next one.
    #[test]
    fn areas_with_only_their_bounds_near_are_left_out() {
        let side = |x: f64| (0..=100).map(move |i| 2.0 * f64::from(i)).map(move |y| Point::new(x + y, y));
        let strip = |i: i32| {
            let x = f64::from(i);
            PathData::single(SubPath::polyline(&side(x).chain(side(x + 1.0).rev()).collect::<Vec<_>>(), true))
        };
        let strips: Vec<_> = (0..200).map(strip).collect();
        let mut areas = Areas::new(strips.iter().map(|path| (path, 0)), 0, 0.25);
        let (k, mut work) = (50, 10_000_000);
        let over: Vec<usize> = areas.near(k, &mut work).into_iter().filter(|i| *i > k).collect();
        assert_eq!(over.len(), 149);
        let beside = areas.beside(k, over, &mut work);
        assert!(beside.starts_with(&[51, 52]) && beside.len() < 20, "{beside:?}");

        let wide = areas.extended(k, &strips[k], &mut work).unwrap();
        let wide = Outline::new(&wide, MAX_LINES).unwrap();
        let holds = |away: f64| wide.holds(Point::new(151.0, 100.0) + Vec2::new(1.0, -1.0) * (away / 2.0_f64.sqrt()), &mut 100_000);
        assert!(holds(0.96) && !holds(1.04));
    }

    /// An area whose outline takes more lines than there may be is left out, and those painted after
    /// it still reach under each other.
    #[test]
    fn an_outline_with_too_many_lines_is_left_out() {
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
        let square = |x: f64| shapes::rectangle(Rect::new(x, 200.0, x + 10.0, 210.0));
        let paths = [circle, square(0.0), square(10.0)];
        let extended = |most: usize| {
            let mut areas = Areas::within(paths.iter().map(|path| (path, 0)), 0, 0.25, most);
            let lines: Vec<_> = areas.outlines.iter().map(|o| o.lines.len()).collect();
            (lines, areas.extended(1, &paths[1], &mut 1_000_000).is_some())
        };
        let (lines, _) = extended(MAX_LINES);
        let all: usize = lines.iter().sum();
        assert_eq!(lines[1..], [4, 4]);
        assert_eq!(extended(all), (lines, true));
        assert_eq!(extended(all - 1), (vec![0, 4, 4], true));
        assert_eq!(extended(7), (vec![0, 0, 4], false));
    }

    /// An outline that takes more lines than are left uses none of them up, so the ones painted
    /// before it still get theirs.
    #[test]
    fn an_outline_that_is_left_out_leaves_its_lines_to_the_others() {
        let square = |x: f64| shapes::rectangle(Rect::new(x, 200.0, x + 10.0, 210.0));
        let paths = [square(0.0), square(10.0), shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0))];
        let mut areas = Areas::within(paths.iter().map(|path| (path, 0)), 0, 0.25, 8);
        assert_eq!(areas.outlines.iter().map(|o| o.lines.len()).collect::<Vec<_>>(), [4, 4, 0]);
        assert!(areas.extended(0, &paths[0], &mut 1_000_000).is_some());
    }

    /// An area whose edges took too much work to find is looked at again with twice as much, and
    /// not with less.
    #[test]
    fn edges_are_looked_for_again_with_twice_the_work() {
        let paths = [shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), shapes::rectangle(Rect::new(10.0, 0.0, 2010.0, 10.0))];
        let mut areas = Areas::new(paths.iter().map(|path| (path, 0)), 1, 0.25);
        let mut find = |given: usize| {
            let mut work = given;
            (areas.find_edges(1, given / 2, &mut work), given - work)
        };
        assert_eq!(find(1000), (false, 1000));
        assert_eq!(find(1999), (false, 0));
        assert_eq!(find(2000), (false, 2000));
        assert!(find(10_000_000).0);
    }

    /// The lines near a place are found among many short ones, a line across all of them included,
    /// without looking at the rest.
    #[test]
    fn lines_near_a_place_are_found_in_its_cells() {
        let marks = (0..2500).map(|i| Point::new(f64::from(i % 50) * 4.0, f64::from(i / 50) * 4.0)).map(|p| (p, p + Vec2::new(1.0, 1.0)));
        let lines: Vec<_> = marks.chain([(Point::new(0.0, 200.0), Point::new(200.0, 0.0))]).collect();
        let cells = Cells::new(&lines);
        let mut work = 1000;
        let found = cells.near(Rect::new(99.0, 99.0, 102.0, 102.0), &mut work);
        let marked = 25 * 50 + 25;
        assert!(found.contains(&marked) && found.contains(&2500), "{found:?}");
        assert!(1000 - work < 100, "{} comparisons", 1000 - work);
        assert!(found.is_sorted_by(|a, b| a < b), "{found:?}");
        assert!(cells.near(Rect::new(99.0, 99.0, 102.0, 102.0), &mut 2).is_empty(), "without the work to look");
    }

    /// Only the ends of gaps that count as closed get the area beside them, also where the contour
    /// starts in one.
    #[test]
    fn only_short_stretches_with_nothing_beyond_are_closed() {
        let contour = |parts: &[(f64, Option<usize>)]| {
            let mut x = 0.0;
            let edge = |&(length, beyond): &(f64, Option<usize>)| {
                let a = Point::new(x, 0.0);
                x += length;
                Edge { contour: 0, line: 0, curve: 0, t: (0.0, 1.0), a, b: Point::new(x, 0.0), beyond }
            };
            let mut edges: Vec<Edge> = parts.iter().map(edge).collect();
            close_short(&mut edges, |_, _| true);
            edges.into_iter().map(|e| e.beyond).collect::<Vec<_>>()
        };
        assert_eq!(contour(&[(1.0, Some(3)), (0.02, None), (0.01, None), (1.0, Some(4))]), [Some(3), Some(3), Some(3), Some(4)]);
        assert_eq!(contour(&[(1.0, Some(3)), (0.03, None), (0.03, None), (1.0, Some(4))]), [Some(3), None, None, Some(4)]);
        assert_eq!(contour(&[(0.01, None), (1.0, Some(3)), (1.0, Some(4)), (0.01, None)]), [Some(4), Some(3), Some(4), Some(4)]);
        assert_eq!(contour(&[(0.01, None), (0.01, None)]), [None, None]);
    }

    /// The way out is clear up to the margin before a line across it, and right past the end of a
    /// line beside it. Lines behind or along the edge aren't in the way, and one that starts at the
    /// edge is, all the way.
    #[test]
    fn the_way_out_ends_at_the_margin_before_a_line() {
        let ahead = |a: (f64, f64), b: (f64, f64)| super::ahead(a.into(), b.into(), Vec2::new(0.0, 1.0), 0.25);
        let near = |found: Option<f64>, at: f64| found.is_some_and(|d| (d - at).abs() < 1e-9);
        assert!(near(ahead((-5.0, 0.8), (5.0, 0.8)), 0.55), "across");
        // At 45 degrees the margin reaches the way out 0.25 * sqrt(2) before the line does.
        assert!(near(ahead((-5.0, -4.2), (5.0, 5.8)), 0.8 - 0.25 * 2f64.sqrt()), "at an angle");
        assert!(near(ahead((0.15, 0.8), (5.0, 0.8)), 0.6), "past its end");
        assert_eq!(ahead((0.3, 0.8), (5.0, 0.8)), None, "beside its end");
        assert_eq!(ahead((0.26, 0.0), (0.26, 5.0)), None, "beside it");
        assert!(near(ahead((0.24, 0.0), (0.24, 5.0)), 0.0), "along the way");
        assert_eq!(ahead((-5.0, -0.1), (5.0, -0.1)), None, "behind");
        assert_eq!(ahead((-5.0, 0.0), (5.0, 0.0)), None, "along the edge");
    }

    /// Of two edges that face each other, each goes halfway; of two at a corner, each goes up to the
    /// line between them. One behind isn't in the way, at whatever angle they lie.
    #[test]
    fn an_edge_goes_halfway_to_another_one_of_the_outline() {
        for i in 0..360 {
            let turned = |x: f64, y: f64| {
                let (sin, cos) = (0.1 + f64::from(i)).to_radians().sin_cos();
                Point::new(3.0 + x * cos - y * sin, 7.0 + x * sin + y * cos)
            };
            let halfway = |a: (f64, f64), b: (f64, f64), whole: bool| {
                let own = Own { a: turned(a.0, a.1), b: turned(b.0, b.1), whole, same: true };
                own.way(turned(0.0, 0.0), turned(0.0, 1.0) - turned(0.0, 0.0)).0
            };
            let near = |found: f64, at: f64| assert!((found - at).abs() < 1e-6, "{found} for {at} at {i}");
            near(halfway((-5.0, 0.6), (5.0, 0.6), true), 0.3);
            near(halfway((0.2, 0.0), (0.2, 5.0), true), 0.2);
            near(halfway((0.0, 0.0), (0.0, 5.0), true), 0.0);
            // The ends alone: the circle through both places is larger.
            near(halfway((-0.8, 0.4), (0.8, 0.4), false), 1.0);
            for behind in [(-5.0, -0.6), (-5.0, 0.0)] {
                assert!(halfway(behind, (5.0, behind.1), true) > 1000.0, "{behind:?} at {i}");
            }
        }
    }

    /// Points along a line need only its ends, those of a curve stay near what is left of them, and
    /// a sharp turn stays. Those near the part of the outline that shows need more points. Without
    /// the work to look at them, only the ends are left.
    #[test]
    fn points_are_left_out_where_the_line_stays_near_them() {
        let within = |points: &[Point], depth: f64, work: &mut usize| {
            super::simplified(&points.iter().map(|p| Spot::new(*p, depth)).collect::<Vec<_>>(), work)
        };
        let simplified = |points: &[Point], depth: f64| within(points, depth, &mut 100_000);
        let line: Vec<_> = (0..50).map(|i| Point::new(f64::from(i), 0.0)).collect();
        assert_eq!(simplified(&line, 0.0), [line[0], line[49]]);
        let arc: Vec<_> = (0..=200).map(|i| (Vec2::from_angle(f64::from(i) * 0.01) * 20.0).to_point()).collect();
        let kept = simplified(&arc, REACH);
        assert!(kept.len() < 50, "{} points", kept.len());
        assert!(simplified(&arc, 0.01).len() > kept.len());
        let mut work = arc.len() - 3;
        assert_eq!((within(&arc, REACH, &mut work), work), (vec![arc[0], arc[200]], 0));
        let off = |p: &Point| {
            kept.windows(2)
                .map(|w| SubPath::polyline(w, false))
                .filter_map(|sp| PathData::single(sp).nearest(*p))
                .map(|n| n.4)
                .fold(f64::INFINITY, f64::min)
        };
        assert!(arc.iter().map(off).all(|d| d <= HIDDEN + 1e-6));
        let turn = [Point::new(0.0, 0.0), Point::new(5.0, 0.0), Point::new(0.0, 0.0)];
        assert_eq!(simplified(&turn, REACH), turn);
    }

    /// The straight lines that stand for a curve stay near it however large it is, and a large curve
    /// that needs more of them than there may be is left out.
    #[test]
    fn a_large_curve_gets_as_many_lines_as_it_needs() {
        for radius in [100.0, 50_000.0] {
            let circle = shapes::ellipse(Rect::new(-radius, -radius, radius, radius));
            let outline = Outline::new(&circle, MAX_LINES).unwrap();
            let off = |l: &Line| outline.curves[l.curve].cubic.eval(f64::midpoint(l.t.0, l.t.1)).distance(l.a.midpoint(l.b));
            let most = outline.lines.iter().map(off).fold(0.0, f64::max);
            assert!(most <= FLAT + 1e-6, "{most} off a circle of radius {radius} in {} lines", outline.lines.len());
            assert!(Outline::new(&circle, outline.lines.len() - 1).is_none(), "radius {radius}");
        }
    }

    /// An outline with a handle that isn't finite has no lines, and takes none from the other areas.
    #[test]
    fn a_handle_that_is_not_finite_leaves_only_its_own_outline_out() {
        let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        let (left, right) = (square(0.0), square(10.0));
        for far in [f64::INFINITY, f64::NAN] {
            let mut path = shapes::ellipse(Rect::new(0.0, 50.0, 10.0, 60.0));
            path.subpaths[0].anchors[0].h_out.x = far;
            assert!(Outline::new(&path, MAX_LINES).unwrap().lines.is_empty(), "{far}");
            let mut areas = Areas::new([(&left, 0), (&right, 0), (&path, 0)].into_iter(), 0, 0.25);
            assert!(areas.extended(0, &left, &mut 1_000_000).is_some(), "{far}");
        }
    }

    /// An outline with a coordinate that isn't finite has no lines, and nothing lies in it.
    #[test]
    fn an_outline_that_is_not_finite_is_empty() {
        let path = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(f64::NAN, 0.0), Point::new(5.0, 5.0)], true));
        let outline = Outline::new(&path, MAX_LINES).unwrap();
        assert!(outline.lines.is_empty() && outline.bounds.is_none());
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut areas = Areas::new([(&path, 0), (&square, 0)].into_iter(), 0, 0.25);
        assert!(areas.extended(0, &path, &mut 1_000_000).is_none());
    }

    /// A path that goes twice around an area has a hole there by the even-odd rule. Its lines are taken
    /// from the most there can be.
    #[test]
    fn a_clipping_path_surrounds_an_area_by_its_fill_rule() {
        let twice = |around: usize| {
            let mut path = BezPath::new();
            path.move_to((0.0, 0.0));
            for size in [30.0, 20.0].into_iter().take(around) {
                [(size, 0.0), (size, size), (0.0, size), (0.0, 0.0)].into_iter().for_each(|p| path.line_to(p));
            }
            path.close_path();
            PathData::from_bezpath(&path)
        };
        let inside = Rect::new(5.0, 5.0, 15.0, 15.0);
        for (around, even_odd) in [(1, true), (2, false)] {
            let clip = ClipReach::new(&twice(around), &mut 100).unwrap();
            assert!(clip.surrounds(inside, FillRule::NonZero), "{around}");
            assert_eq!(clip.surrounds(inside, FillRule::EvenOdd), even_odd, "{around}");
            assert!(!clip.surrounds(Rect::new(25.0, 25.0, 35.0, 28.0), FillRule::NonZero), "{around}");
        }

        let mut lines = 6;
        assert!(ClipReach::new(&twice(1), &mut lines).is_some());
        assert!(lines < 4, "{lines}");
        assert!(ClipReach::new(&twice(1), &mut lines).is_none(), "too few lines are left");
    }
}
