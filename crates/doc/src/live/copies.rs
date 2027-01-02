//! Room for the anchors of the copies that Transform effects, repeats and blends make, for a writer
//! that holds a limited number of them ([`with_copy_room`]). Outside one, copies have no limit here.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashSet;

use craft_geom::{BezPath, Rect, Shape};
use vectorcraft_color::{GradientKind, Paint};

use crate::{AppearanceItem, Node, NodeId, NodeKind, TextKind, TextObject};

/// The live objects that one evaluation expands hold at most this many times the room together, as an
/// evaluation can expand an object more than once: to measure it, and to draw it.
const EXPANSIONS: usize = 4;

/// The copies of all Transform effects in one evaluation hold at most this many times the room
/// together. It is more than for live objects ([`EXPANSIONS`]): an effect runs again for each group
/// around it that is measured or evaluated, and effects one after another copy each other's copies.
const EFFECT_RUNS: usize = 16;

#[derive(Clone, Copy)]
struct Room {
    /// The most anchors that the copies of one effect hold.
    each: usize,
    /// The anchors that the copies of all live objects may still hold.
    left: usize,
    /// The anchors that the copies of all effects may still hold.
    effects_left: usize,
    /// No copies are made at all, those without anchors included ([`without_copies`]).
    none: bool,
    made: CopiesMade,
}

/// What an evaluation in [`with_copy_room`] did with copies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CopiesMade {
    /// It made some. They can hold no anchors yet: a symbol instance, for one, holds them once its art
    /// is placed.
    pub copied: bool,
    /// It left some out, as they didn't fit.
    pub cut: bool,
}

// Not carried: one call sets it and reads it, on one thread.
std::thread_local! {
    static ROOM: Cell<Option<Room>> = const { Cell::new(None) };
}

/// Puts the room of the enclosing evaluation back.
struct Outer(Option<Room>);

impl Drop for Outer {
    fn drop(&mut self) {
        ROOM.set(self.0);
    }
}

/// `make` run with room for `room` anchors in the copies that each Transform effect, repeat or blend
/// it evaluates makes. The original of an effect, the first instance of a repeat (of each source it
/// places on its own) and the keys of a blend are no copies. Copies that hold no anchors take no room.
/// Once some copies don't fit, no more are made. What `make` returns can hold more than `room` anchors
/// of copies: those of several objects or of nested ones, and those of art that is outlined after it
/// was copied. All the copies it makes, but for those in [`without_copy_room`], hold at most
/// [`EXPANSIONS`] times the room for live objects and [`EFFECT_RUNS`] times the room for effects.
pub fn with_copy_room<T>(room: usize, make: impl FnOnce() -> T) -> (T, CopiesMade) {
    with_copy_room_of(room, room, make)
}

/// [`with_copy_room`] where `room` is what is left of a limit of `limit` anchors for more than `make`.
/// The copies of effects are held to [`EFFECT_RUNS`] times the whole limit: those that are united
/// later, as in a Pathfinder group, can fit in what is left.
pub fn with_copy_room_of<T>(room: usize, limit: usize, make: impl FnOnce() -> T) -> (T, CopiesMade) {
    let (left, effects_left) = (room.saturating_mul(EXPANSIONS), limit.saturating_mul(EFFECT_RUNS));
    within(Room { each: room, left, effects_left, none: false, made: CopiesMade::default() }, make)
}

/// `make` run without making any copies: the art in the form that [`with_copy_room`]'s is compared
/// with to count what its copies hold.
pub fn without_copies<T>(make: impl FnOnce() -> T) -> T {
    within(Room { each: 0, left: 0, effects_left: 0, none: true, made: CopiesMade::default() }, make).0
}

fn within<T>(room: Room, make: impl FnOnce() -> T) -> (T, CopiesMade) {
    let _outer = Outer(ROOM.replace(Some(room)));
    let out = make();
    (out, ROOM.get().map(|room| room.made).unwrap_or_default())
}

/// `make` run without the limit of an enclosing [`with_copy_room`], for copies that are only
/// measured and never written as paths.
pub fn without_copy_room<T>(make: impl FnOnce() -> T) -> T {
    let _outer = Outer(ROOM.replace(None));
    make()
}

/// Whether there is a limit on the anchors of copies.
pub fn copy_room_limited() -> bool {
    ROOM.get().is_some()
}

/// Whether this evaluation has left copies out, as they didn't fit ([`with_copy_room`]) or as it makes
/// none ([`without_copies`]). Fewer copies than an effect asks for are then no fault of the effect.
pub fn copies_left_out() -> bool {
    ROOM.get().is_some_and(|room| room.made.cut)
}

/// `make`, where an evaluation that is dropped for another (`None`) gives back the room its copies took,
/// and the copies it left out don't count. The copies that its effects made still count toward what all
/// effects make ([`with_copy_room`]).
pub fn dropping_unused_copies<T>(make: impl FnOnce() -> Option<T>) -> Option<T> {
    let room = CopyRoom::now();
    let out = make();
    if out.is_none() {
        room.put_back();
    }
    out
}

/// The room for copies at one time, to put back when what was made since is dropped.
pub struct CopyRoom(Option<Room>);

impl CopyRoom {
    /// Saves the current copy allowance and whether copies were made or left out.
    pub fn now() -> Self {
        Self(ROOM.get())
    }

    /// Restores the saved room and copy flags in the same evaluation. What the copies of effects took
    /// stays taken: their room is for the work of making them.
    pub fn put_back(self) {
        let effects_left = ROOM.get().map(|room| room.effects_left);
        ROOM.set(self.0.map(|room| Room { effects_left: effects_left.unwrap_or(room.effects_left), ..room }));
    }
}

/// Whether an effect may make copies of `anchors` anchors in all ([`EffectCopies::take`]). Asking takes no
/// room, and an answer of no does not count as copies left out ([`copies_left_out`]).
pub fn effect_copies_fit(anchors: usize) -> bool {
    ROOM.get().is_none_or(|room| !room.none && !room.made.cut && (anchors == 0 || (anchors <= room.each && anchors <= room.effects_left)))
}

/// The copies that one run of an effect has made.
#[derive(Default)]
pub struct EffectCopies {
    /// The anchors they hold.
    anchors: usize,
}

impl EffectCopies {
    /// Whether the effect may make one more copy (or more at once), of `anchors` anchors, which are
    /// then taken from the room that all effects share ([`with_copy_room`]).
    pub fn take(&mut self, anchors: usize) -> bool {
        let held = self.anchors.saturating_add(anchors);
        let fits = allow(
            || anchors,
            |room| {
                let left = room.effects_left.checked_sub(anchors).filter(|_| held <= room.each);
                room.effects_left = left.unwrap_or(room.effects_left);
                left.is_some()
            },
        );
        if fits {
            self.anchors = held;
        }
        fits
    }
}

/// Whether a live object may make one more copy, of the anchors that `anchors` counts, which are then
/// taken. They are counted only when copies may still be made.
pub(crate) fn take_copy(anchors: impl FnOnce() -> usize) -> bool {
    let held = Cell::new(0);
    allow(
        || {
            held.set(anchors());
            held.get()
        },
        |room| {
            let left = room.left.checked_sub(held.get());
            room.left = left.unwrap_or(room.left);
            left.is_some()
        },
    )
}

fn allow(anchors: impl FnOnce() -> usize, fits: impl FnOnce(&mut Room) -> bool) -> bool {
    let Some(room) = ROOM.get() else { return true };
    // Counting can evaluate art, which is over before the room is read again.
    let anchors = if room.none || room.made.cut { None } else { Some(anchors()) };
    let Some(mut room) = ROOM.get() else { return true };
    let fits = anchors.is_some_and(|anchors| anchors == 0 || fits(&mut room));
    room.made.copied |= fits;
    room.made.cut |= !fits;
    ROOM.set(Some(room));
    fits
}

/// What the objects in `n` hold toward a limit on the anchors of copies ([`own_anchors`]), the art of
/// opacity masks included. The art that takes the place of a symbol instance whose id is in
/// `instances` isn't counted.
pub fn drawn_anchors(n: &Node, instances: &HashSet<NodeId>) -> usize {
    let mask = n.extras().mask.as_deref().map_or(0, |m| drawn_anchors(&m.art, instances));
    if replaces_instance(n, instances) {
        return mask;
    }
    let members = n.children().into_iter().flatten().map(|c| {
        // The art in place of an instance counts its mask alone.
        let unpainted = if replaces_instance(c, instances) { 0 } else { unpainted_lines(n, c) };
        drawn_anchors(c, instances).saturating_sub(unpainted)
    });
    members.fold(own_anchors(n).saturating_add(mask), usize::saturating_add)
}

/// Whether `n` is the art that takes the place of a symbol instance whose id is in `instances`.
pub fn replaces_instance(n: &Node, instances: &HashSet<NodeId>) -> bool {
    !matches!(n.kind, NodeKind::SymbolInstance { .. }) && instances.contains(&n.id)
}

/// What `n` itself holds toward a limit on the anchors of copies: the anchors of a path, those of the
/// frame or path that type is in or on with the size of the type ([`type_size`]), and the lines of the
/// gradients that any of these is painted with ([`paint_lines`]).
pub fn own_anchors(n: &Node) -> usize {
    let anchors = match &n.kind {
        NodeKind::Path { path, .. } => path.anchor_count(),
        NodeKind::Text(t) => {
            let frame = match &t.kind {
                TextKind::Point => 0,
                TextKind::Area { frame } => frame.anchor_count(),
                TextKind::OnPath { path, .. } => path.anchor_count(),
            };
            frame.saturating_add(type_size(t))
        }
        _ => 0,
    };
    anchors.saturating_add(paint_lines(n))
}

/// The size of type `t` beside the anchors of paths, for a limit on copies: a byte of its text and of
/// its ruby readings counts as an anchor, and a run without text as one byte.
pub fn type_size(t: &TextObject) -> usize {
    let runs = t.runs.iter().fold(0usize, |n, r| n.saturating_add(r.text.len().max(1)));
    t.ruby.iter().fold(runs, |n, r| n.saturating_add(r.text.len()))
}

/// The most stops that a writer writes a gradient with.
const MOST_STOPS: usize = 256;

/// The lines beside its anchors that a writer places a gradient `paint` with, for a limit on copies: a
/// line for each stop past the second of one that runs along a line or around its center, with the
/// stops that its method and its repeats add. None for the other gradients, whose place takes one line
/// whatever their stops, nor for one written as a color because its stops or placement do not fit.
///
/// `place` gives the box an unpinned gradient fits. A linear gradient that repeats or reflects also
/// uses the second box to count the runs that cross the painted area. Without `place`, such a
/// gradient counts [`MOST_STOPS`] stops if its placement is valid or unknown.
pub fn gradient_lines(paint: &Paint, place: Option<(Rect, Rect)>) -> usize {
    let Paint::Gradient(paint) = paint else { return 0 };
    let g = &paint.gradient;
    if !matches!(g.kind, GradientKind::Linear | GradientKind::Conic) || g.stops.is_empty() {
        return 0;
    }
    let mut geom = paint.geom.or_else(|| place.map(|(bounds, _)| paint.resolve(bounds)));
    let too_many_stops = g.stops.len() > MOST_STOPS;
    let stops = if g.is_spread() {
        if g.kind == GradientKind::Linear && place.is_none() {
            MOST_STOPS
        } else {
            let curve = if g.method.is_classic() || too_many_stops { Cow::Borrowed(g) } else { Cow::Owned(g.as_classic_curve()) };
            match geom.zip(place).and_then(|(geom, (_, area))| curve.padded_within(&geom, area, MOST_STOPS)) {
                Some(padded) => {
                    geom = Some(padded.geom);
                    padded.gradient.stops.len()
                }
                None => curve.unrolled_within(MOST_STOPS).stops.len(),
            }
        }
    } else if too_many_stops {
        return 0;
    } else if g.method.is_classic() {
        g.stops.len()
    } else {
        g.expanded().take(MOST_STOPS).count()
    };
    if geom.is_some_and(|g| g.length() < 1e-9 || [g.start.x, g.start.y, g.end.x, g.end.y, g.aspect].iter().any(|v| !v.is_finite())) {
        return 0;
    }
    stops.min(MOST_STOPS).saturating_sub(2)
}

/// The box a gradient fits and the box it paints on `path`. If given, `fit` is the geometric
/// bounds of the group the gradient fits across.
pub fn path_gradient_boxes(row: &AppearanceItem, path: &BezPath, fit: Option<Rect>) -> (Rect, Rect) {
    let bounds = path.bounding_box();
    let fit = fit.unwrap_or(bounds);
    match row {
        AppearanceItem::Fill(_) => (fit, bounds),
        AppearanceItem::Stroke(s) => (s.paint_bounds(fit), s.bounds_on(path, bounds)),
    }
}

/// [`gradient_lines`] of each fill and stroke that paints `n`, a path, a compound path or type. A brushed
/// stroke and one whose gradient runs along or across it count none: they are written as art of their own.
/// A stroke counts only when its width is positive and finite.
/// Guides are written as geometry alone and count no paint lines.
pub fn paint_lines(n: &Node) -> usize {
    if n.is_guide() || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_)) {
        return 0;
    }
    let lines = |i: &AppearanceItem| {
        if matches!(i, AppearanceItem::Stroke(s) if !s.width.is_finite() || s.width <= 0.0 || s.brush.is_some() || s.path_gradient().is_some()) {
            return 0;
        }
        let paint = i.paint();
        let Paint::Gradient(g) = paint else { return 0 };
        if !matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Conic) {
            return 0;
        }
        let linear_spread = g.gradient.kind == GradientKind::Linear && g.gradient.is_spread();
        let place = n.geometric_bounds().map(|bounds| match i {
            AppearanceItem::Fill(_) => (bounds, bounds),
            AppearanceItem::Stroke(s) if linear_spread => {
                if let Some(path) = n.stroke_path() {
                    path_gradient_boxes(i, &path, None)
                } else {
                    (s.paint_bounds(bounds), bounds.inflate(s.reach(), s.reach()))
                }
            }
            AppearanceItem::Stroke(s) => (s.paint_bounds(bounds), bounds),
        });
        gradient_lines(paint, place)
    };
    n.appearance.items.iter().filter(|i| i.visible()).fold(0, |sum, i| sum.saturating_add(lines(i)))
}

/// [`paint_lines`] of `member` when it is a path of compound path `n`, which paints it instead.
pub fn unpainted_lines(n: &Node, member: &Node) -> usize {
    if matches!(n.kind, NodeKind::Compound { .. }) { paint_lines(member) } else { 0 }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{FillRule, Point, shapes};
    use vectorcraft_color::{Color, Gradient, GradientGeom, GradientMethod, GradientPaint, GradientSpread, GradientStop};

    use super::*;
    use crate::Appearance;

    /// Whether an effect may make copies of `anchors` anchors.
    fn copies_fit(anchors: usize) -> bool {
        EffectCopies::default().take(anchors)
    }

    #[test]
    fn planning_effect_copies_leaves_the_room_unchanged() {
        assert!(without_copy_room(|| effect_copies_fit(usize::MAX)));
        assert!(!without_copies(|| effect_copies_fit(0)));
        assert_eq!(with_copy_room(10, || effect_copies_fit(10)), (true, CopiesMade::default()));
        let (_, made) = with_copy_room(10, || {
            assert!(!effect_copies_fit(11));
            for _ in 0..EFFECT_RUNS {
                assert!(effect_copies_fit(10) && copies_fit(10));
            }
            assert!(!effect_copies_fit(1) && effect_copies_fit(0));
        });
        assert_eq!(made, CopiesMade { copied: true, cut: false });
        let (_, made) = with_copy_room(10, || {
            assert!(!copies_fit(11) && !effect_copies_fit(0));
        });
        assert!(made.cut);
    }

    /// Copies fit while they stay within the room. Once some don't, no others do, and the enclosing
    /// room comes back afterwards. Copies without anchors take no room, but they are copies.
    #[test]
    fn copies_past_the_room_are_refused() {
        assert!(copies_fit(usize::MAX) && !copy_room_limited());
        let (inner, outer) = with_copy_room(10, || {
            assert!(copies_fit(10) && copies_fit(10));
            let (_, inner) = with_copy_room(0, || assert!(!copies_fit(1)));
            assert!(without_copy_room(|| copies_fit(11)));
            inner
        });
        assert_eq!((inner, outer), (CopiesMade { copied: false, cut: true }, CopiesMade { copied: true, cut: false }));
        let (_, made) = with_copy_room(10, || assert!(!copies_fit(11) && !copies_fit(1) && !copies_fit(0)));
        assert_eq!(made, CopiesMade { copied: false, cut: true });
        // Live objects share the room of their expansions.
        let (taken, made) = with_copy_room(10, || (0..10).filter(|_| take_copy(|| 10)).count());
        assert_eq!((taken, made), (EXPANSIONS, CopiesMade { copied: true, cut: true }));
        // GUARDS: copies of art without anchors, such as symbol instances drawn later, went unnoticed.
        for fits in [|| copies_fit(0), || take_copy(|| 0)] {
            assert_eq!(with_copy_room(0, fits), (true, CopiesMade { copied: true, cut: false }));
            assert!(!without_copies(fits));
        }
        assert!(!copy_room_limited());
    }

    /// A linear gradient counts a line for each stop past the second, up to the 256 stops written. A
    /// radial one, whose place takes one line whatever its stops, counts none, and neither does one of
    /// more stops.
    #[test]
    fn a_gradient_counts_the_lines_that_place_its_stops() {
        let lines = |kind: GradientKind, stops: u16| {
            let last = f32::from(stops.saturating_sub(1).max(1));
            let stops = (0..stops).map(|i| GradientStop::new(f32::from(i) / last, Color::BLACK)).collect();
            gradient_lines(&Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops)))), None)
        };
        assert_eq!([2, 3, 256, 257].map(|stops| lines(GradientKind::Linear, stops)), [0, 1, 254, 0]);
        assert_eq!(lines(GradientKind::Radial, 256), 0);
        assert_eq!(gradient_lines(&Paint::solid(Color::BLACK), None), 0);
    }

    #[test]
    fn a_gradient_written_as_a_color_counts_no_lines() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let point = Rect::new(0.0, 0.0, 0.0, 0.0);
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(0.5, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
        for kind in [GradientKind::Linear, GradientKind::Conic] {
            let mut paint = GradientPaint::new(Gradient::new(kind, stops.clone()));
            let lines = |p: &GradientPaint, place| gradient_lines(&Paint::Gradient(Box::new(p.clone())), place);
            assert_eq!(lines(&paint, None), 1);
            assert_eq!(lines(&paint, Some((point, bounds))), 0);

            let geom = paint.resolve(bounds);
            for geom in [GradientGeom { end: geom.start, ..geom }, GradientGeom { aspect: f64::NAN, ..geom }] {
                paint.geom = Some(geom);
                assert_eq!(lines(&paint, None), 0);
                assert_eq!(lines(&paint, Some((bounds, bounds))), 0);
            }
        }

        let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.clone()))));
        let path = shapes::line(Point::ZERO, Point::new(0.0, 10.0));
        let n = Node::path(NodeId(1), path, Appearance::basic(fill, Paint::None, 1.0));
        assert_eq!(paint_lines(&n), 0);

        let mut paint = GradientPaint::new(Gradient { spread: GradientSpread::Repeat, repeats: 2, ..Gradient::new(GradientKind::Linear, stops) });
        paint.pin(Rect::new(0.0, 0.0, 1.5e-9, 0.0));
        let paint = Paint::Gradient(Box::new(paint));
        assert_eq!(gradient_lines(&paint, None), 254);
        // The fitted run is shorter than the minimum length for a placed gradient.
        assert_eq!(gradient_lines(&paint, Some((bounds, bounds))), 0);
    }

    /// A linear gradient that repeats counts the stops of every run that crosses the path it fills: 10
    /// runs of 2 stops for a vector a tenth as long as the path, though it repeats once along the vector.
    /// Without the path's box it counts the most stops there are.
    #[test]
    fn a_gradient_that_repeats_counts_the_runs_that_cross_its_path() {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let mut paint = GradientPaint::new(Gradient { spread: GradientSpread::Repeat, ..Gradient::new(GradientKind::Linear, stops) });
        paint.pin(Rect::new(0.0, 0.0, 10.0, 10.0));
        let paint = Paint::Gradient(Box::new(paint));
        assert_eq!(gradient_lines(&paint, None), MOST_STOPS - 2);
        let look = Appearance::basic(paint, Paint::None, 1.0);
        let mut n = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), look);
        assert_eq!(paint_lines(&n), 10 * 2 - 2);
        let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("expected a path") };
        *guide = true;
        assert_eq!(paint_lines(&n), 0);
        // A conic one repeats around its center. Each run has the end stops that the gradient leaves out.
        let stops = vec![GradientStop::new(0.25, Color::BLACK), GradientStop::new(0.75, Color::WHITE)];
        let conic = Gradient { spread: GradientSpread::Repeat, repeats: 2, ..Gradient::new(GradientKind::Conic, stops) };
        assert_eq!(gradient_lines(&Paint::Gradient(Box::new(GradientPaint::new(conic))), None), 2 * 4 - 2);
    }

    #[test]
    fn a_gradient_with_many_stops_fits_three_runs_to_the_stop_limit() {
        let stops: Vec<_> = (0..=256_u16).map(|i| GradientStop::new(f32::from(i) / 256.0, Color::BLACK)).collect();
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let area = Rect::new(0.0, 0.0, 30.0, 10.0);
        for method in GradientMethod::ALL {
            for spread in [GradientSpread::Repeat, GradientSpread::Reflect] {
                let mut g = Gradient { method, spread, ..Gradient::new(GradientKind::Linear, stops.clone()) };
                let linear = Paint::Gradient(Box::new(GradientPaint::new(g.clone())));
                assert_eq!(gradient_lines(&linear, Some((bounds, area))), 253);
                assert_eq!(gradient_lines(&linear, None), 254);

                g.kind = GradientKind::Conic;
                g.repeats = 3;
                let conic = Paint::Gradient(Box::new(GradientPaint::new(g)));
                assert_eq!(gradient_lines(&conic, None), 253);
            }
        }
    }

    #[test]
    fn a_repeating_stroke_gradient_counts_runs_between_the_butt_caps() {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let mut paint = GradientPaint::new(Gradient { spread: GradientSpread::Repeat, ..Gradient::new(GradientKind::Linear, stops) });
        paint.pin(Rect::new(0.0, 0.0, 10.0, 10.0));
        let appearance = Appearance::basic(Paint::None, Paint::Gradient(Box::new(paint)), 2.0);
        let first = shapes::line(Point::ZERO, Point::new(20.0, 0.0));
        let first = Node::path(NodeId(1), first, appearance.clone());
        assert_eq!(paint_lines(&first), 2);

        let second = shapes::line(Point::new(20.0, 10.0), Point::new(30.0, 10.0));
        let second = Node::path(NodeId(2), second, Appearance::default());
        let children = vec![Arc::new(first), Arc::new(second)];
        let mut compound = Node::new(NodeId(3), NodeKind::Compound { children, rule: FillRule::NonZero });
        compound.appearance = appearance.into();
        assert_eq!(paint_lines(&compound), 4);
    }

    #[test]
    fn only_positive_finite_stroke_widths_count_gradient_lines() {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(0.5, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let path = shapes::line(Point::ZERO, Point::new(20.0, 0.0));
        let lines = |width| paint_lines(&Node::path(NodeId(1), path.clone(), Appearance::basic(Paint::None, paint.clone(), width)));
        assert_eq!([1.0, 0.0, -1.0, f64::INFINITY, f64::NAN].map(lines), [1, 0, 0, 0, 0]);
    }

    /// The copies of one effect stay within the room, and those of all effects within the room they
    /// share. The room of live objects is another.
    #[test]
    fn the_copies_of_all_effects_share_their_room() {
        let (taken, made) = with_copy_room(10, || {
            let mut copies = EffectCopies::default();
            (0..5).filter(|_| copies.take(4)).count()
        });
        assert_eq!((taken, made), (2, CopiesMade { copied: true, cut: true }), "one effect, copies of 4 anchors in 10");
        // GUARDS: each effect was held to the room alone, however many effects there were.
        let (taken, made) = with_copy_room(10, || (0..EFFECT_RUNS + 5).filter(|_| copies_fit(10)).count());
        assert_eq!((taken, made), (EFFECT_RUNS, CopiesMade { copied: true, cut: true }));
        // The copies of an evaluation that is dropped were made all the same.
        let (_, made) = with_copy_room(10, || {
            let dropped = dropping_unused_copies(|| (0..EFFECT_RUNS).all(|_| copies_fit(10)).then_some(()).filter(|()| false));
            assert!(dropped.is_none() && !copies_left_out());
            assert!(take_copy(|| 10) && !copies_fit(1));
        });
        assert_eq!(made, CopiesMade { copied: true, cut: true });
        // What is left of a limit holds each effect, and the whole limit all of them.
        let (taken, _) = with_copy_room_of(1, 10, || (0..1000).filter(|_| copies_fit(1)).count());
        assert_eq!(taken, 10 * EFFECT_RUNS);
        // GUARDS: more room than the limit, as in a copy of art, gave all effects that much more.
        let (taken, _) = with_copy_room_of(40, 10, || (0..1000).filter(|_| copies_fit(1)).count());
        assert_eq!(taken, 10 * EFFECT_RUNS);
    }

    /// The anchors of a copy are counted by evaluating it, which has room of its own.
    #[test]
    fn counting_a_copy_leaves_the_room_as_it_was() {
        let counted = || without_copies(|| usize::from(copies_fit(0)) + 6);
        let (taken, made) = with_copy_room(3, || (0..5).filter(|_| take_copy(counted)).count());
        assert_eq!((taken, made), (2, CopiesMade { copied: true, cut: true }), "two copies of 6 anchors in 4 times 3");
    }

    /// An evaluation that is dropped gives back the room its copies took, and the copies it left out
    /// don't count. One that is kept does not.
    #[test]
    fn dropped_work_gives_back_the_room_for_copies() {
        let room = 10 * EXPANSIONS;
        let (_, made) = with_copy_room(10, || {
            let dropped = super::super::undoing_failed_work(|| {
                assert!(take_copy(|| room) && !take_copy(|| 1) && copies_left_out());
                Err::<(), ()>(())
            });
            assert!(dropped.is_err() && !copies_left_out());
            let dropped = dropping_unused_copies(|| (take_copy(|| room) && take_copy(|| 1)).then_some(()));
            assert!(dropped.is_none() && !copies_left_out());
            assert_eq!(super::super::undoing_failed_work(|| take_copy(|| room).then_some(()).ok_or(())), Ok(()), "all of it was given back");
            assert!(!take_copy(|| 1) && copies_left_out());
        });
        assert_eq!(made, CopiesMade { copied: true, cut: true });
        assert!(!copies_left_out());
    }
}
