//! Where type has the gradients of its art style.
//!
//! A style names each gradient and holds its place in a space of the object's bounds that isn't
//! documented, so type takes the place from its drawn look, where the look paints with the gradient of
//! that name. Several fills and strokes of a style can paint with one gradient, each at a place of its
//! own: the look has those places in the order of the fills and strokes. A Transform effect takes the
//! gradients along with the type, so the look has them where the effect left them. The writer works
//! the places out in the same way before it writes type with such a style ([`crate::ai_editing`]).

use std::collections::HashMap;

use craft_geom::{Affine, Rect};
use vectorcraft_color::Paint;
use vectorcraft_color::gradient::GradientPaint;
use vectorcraft_doc::depth::MAX_DEPTH;
use vectorcraft_doc::{AppearanceItem, Effect, Node, NodeKind, StrokeGradientMode, random_transform};
use vectorcraft_effects::{is_geometry, is_raster, transform_from_result};

/// The most fills and strokes of a style whose gradients are looked for in a drawn look
/// ([`gradient_rows_to_place`]).
const MAX_ROWS: usize = 64;

/// The most Transforms on a gradient that are undone.
const MAX_UNDONE: usize = 8;

/// How much undoing Transforms may enlarge a gradient, as the root of the sum of the squares of its
/// map's coefficients: that enlarges the rounding of the numbers in the file as well.
const MAX_ENLARGED: f64 = 10.0;

/// How many fills and strokes share a gradient or have one that a Transform moves, which are looked for
/// in a drawn look: `None` when they are more than it is searched for. `object`: the object's own
/// effects. `gradients`: for each gradient, how many fills and strokes have it, and their effects.
pub fn gradient_rows_to_place<'a, E: Iterator<Item = &'a Effect>>(object: &[Effect], gradients: impl Iterator<Item = (usize, E)>) -> Option<usize> {
    let moved = object.iter().any(transforms);
    let looked_for = |(rows, mut effects): (usize, E)| if rows > 1 || moved || effects.any(transforms) { rows } else { 0 };
    Some(gradients.map(looked_for).sum::<usize>()).filter(|rows| *rows <= MAX_ROWS)
}

/// A fill or stroke of type that paints with a gradient.
pub struct GradientRow<'a> {
    pub fill: bool,
    /// It draws: it is visible, its opacity is above 0 and, for a stroke, so is its weight.
    pub shown: bool,
    /// Its own effects.
    pub effects: &'a [Effect],
}

impl<'a> GradientRow<'a> {
    pub fn of(item: &'a AppearanceItem) -> Self {
        let drawn = match item {
            AppearanceItem::Fill(_) => true,
            AppearanceItem::Stroke(s) => s.width > 0.0,
        };
        Self { fill: item.is_fill(), shown: drawn && item.visible() && item.opacity() > 0.0, effects: item.effects() }
    }
}

/// What [`type_gradient_places`] finds.
#[derive(Debug, PartialEq)]
pub enum GradientPlaces {
    /// Each fill and stroke has the gradient at the one place where the look has it.
    AsDrawn,
    /// The look doesn't tell the places apart.
    Unknown,
    /// The gradient as each fill and stroke has it, before the effects that move it.
    At(Vec<GradientPaint>),
}

/// A place where the drawn look has the gradient.
struct Place<'n> {
    paint: &'n GradientPaint,
    /// The objects painted with it there, one for each fill and stroke of theirs that is.
    painted: Vec<&'n Node>,
    /// The drawing order of each entry in `painted`.
    order: Vec<usize>,
    /// How many of those are fills.
    fills: usize,
}

/// Is `e` a visible Transform that moves the objects it is on?
fn transforms(e: &Effect) -> bool {
    e.visible && e.id == "distort.transform" && random_transform::flag(&e.params, "objects", true)
}

/// The drawn look of type, and one gradient in it.
#[derive(Clone, Copy)]
pub struct GradientLook<'a> {
    pub look: &'a Node,
    /// Does an object of the look draw?
    pub drawn: &'a dyn Fn(&Node) -> bool,
    /// Does it paint with the gradient? A gradient of its name is one.
    pub is: &'a dyn Fn(&GradientPaint) -> bool,
    /// Are two gradients of that name the same? A file may define a name again.
    pub alike: &'a dyn Fn(&GradientPaint, &GradientPaint) -> bool,
    /// Does the type have a painted frame? A Transform of the object measures it with the letters.
    pub framed: bool,
}

impl GradientLook<'_> {
    /// Are `a` and `b` the same gradient at one place?
    fn same(&self, a: &GradientPaint, b: &GradientPaint) -> bool {
        super::read::same_place(a, b) && (self.alike)(a, b)
    }
}

/// Where `rows`, the fills and strokes of a style that paint with one gradient, bottom first, have it,
/// from the drawn `look`. `effects` are the object's own. When an effect moves the gradient in a way that
/// can't be undone, fills have it at the look's one place, and a stroke's or one at more places isn't
/// known. One that the object's Transform turns or scales isn't known beside a painted frame.
pub fn type_gradient_places(look: GradientLook, effects: &[Effect], rows: &[GradientRow]) -> GradientPlaces {
    let strokes = rows.iter().any(|r| !r.fill);
    let several = rows.len() > 1;
    let all_effects = || effects.iter().chain(rows.iter().flat_map(|r| r.effects));
    let moved = all_effects().any(transforms);
    let undecided = || if strokes && (several || moved) { GradientPlaces::Unknown } else { GradientPlaces::AsDrawn };
    // Copies have gradients at places of their own.
    let repeats = |e: &Effect| transforms(e) && random_transform::copies(&e.params) > 0;
    if all_effects().any(repeats) || !(several || moved) {
        return undecided();
    }
    let shown: Vec<&GradientRow> = rows.iter().filter(|r| r.shown).collect();
    if shown.is_empty() || (strokes && shown.len() < rows.len()) {
        return undecided();
    }
    let mut places = vec![];
    if !collect(look.look, look, shown.len(), &mut places, &mut 0, 0) {
        return GradientPlaces::Unknown;
    }
    let of_row: Vec<&Place> = match places.as_slice() {
        [] => return undecided(),
        [one] if one_for_all(one, &shown) => vec![one; shown.len()],
        apart @ [first, _, ..]
            if apart.len() == shown.len() && apart[1..].iter().all(|p| (look.alike)(first.paint, p.paint)) && in_order(apart, &shown) =>
        {
            apart.iter().collect()
        }
        _ => return GradientPlaces::Unknown,
    };
    let mut at = Vec::with_capacity(rows.len());
    let mut boxes = vec![];
    for (row, place) in shown.iter().zip(of_row) {
        // A Transform doesn't measure the outline of a stroke, which some strokes are drawn as, or, on one
        // fill or stroke, what the others at the place draw. Fills beside strokes at the place of several
        // rows are those of its fills, on the paths of the strokes ([`one_for_all`]).
        let shared = places.len() < shown.len() && row.effects.iter().any(transforms);
        let outlined = if shown.len() == 1 { place.fills > 0 } else { place.fills == place.painted.len() };
        let unmeasured = shared || (!row.fill && outlined);
        let before = match before_effects(place, effects, row.effects) {
            Some(before) if look.framed && before.object_turned => return GradientPlaces::Unknown,
            None if look.framed && effects.iter().any(transforms) => return GradientPlaces::Unknown,
            Some(before) if !(unmeasured && before.turned) => {
                if places.len() > 1 {
                    boxes.push(bounds(&place.painted, before.back));
                }
                before.paint
            }
            _ if !strokes && places.len() == 1 => place.paint.clone(),
            _ => return GradientPlaces::Unknown,
        };
        at.push(before);
    }
    if !over_each_other(&boxes) {
        return GradientPlaces::Unknown;
    }
    if shown.len() < rows.len() {
        // The look has nothing of a hidden fill: it is where the shown ones are when those are at one
        // place.
        let Some(first) = at.first().cloned() else { return GradientPlaces::Unknown };
        if at.iter().any(|p| !look.same(p, &first)) {
            return GradientPlaces::Unknown;
        }
        at = vec![first; rows.len()];
    }
    GradientPlaces::At(at)
}

/// Add the places where `n`, an object of `look`, and the objects in it have the gradient to `places`,
/// in the order they draw. `next` counts the fills and strokes that paint with it. A compound path
/// draws with its own paint, and a gradient along or across a stroke has no place on the page. Returns
/// `false` past `most` places or when objects nest too deeply.
fn collect<'n>(n: &'n Node, look: GradientLook, most: usize, places: &mut Vec<Place<'n>>, next: &mut usize, depth: usize) -> bool {
    if !(look.drawn)(n) {
        return true;
    }
    if depth > MAX_DEPTH {
        return false;
    }
    for item in n.appearance.items.iter().filter(|i| GradientRow::of(i).shown) {
        let Paint::Gradient(g) = item.paint() else { continue };
        let within = !matches!(item, AppearanceItem::Stroke(s) if s.gradient_mode != StrokeGradientMode::Within);
        if !within || !(look.is)(g) {
            continue;
        }
        let at = places.iter().position(|p| look.same(p.paint, g)).unwrap_or(places.len());
        if at == places.len() {
            if at == most {
                return false;
            }
            places.push(Place { paint: g, painted: vec![], order: vec![], fills: 0 });
        }
        if let Some(place) = places.get_mut(at) {
            place.painted.push(n);
            place.order.push(*next);
            *next += 1;
            place.fills += usize::from(item.is_fill());
        }
    }
    matches!(n.kind, NodeKind::Compound { .. }) || n.children().into_iter().flatten().all(|c| collect(c, look, most, places, next, depth + 1))
}

/// Do all of `rows` have the gradient at `place`, the only one in the look? Fills do. With a stroke
/// among several, the look must paint each outline there once for each of them, and with strokes as well
/// as fills when `rows` has both: a stroke that it draws in another way may lie elsewhere.
fn one_for_all(place: &Place, rows: &[&GradientRow]) -> bool {
    let (fills, painted) = (rows.iter().filter(|r| r.fill).count(), place.painted.len());
    if fills == rows.len() || rows.len() == 1 {
        return true;
    }
    if fills > 0 && (place.fills == 0 || place.fills == painted) {
        return false;
    }
    // Outlines are told apart by their boxes, to a twentieth of a point.
    let mut times: HashMap<[i64; 4], usize> = HashMap::new();
    for n in &place.painted {
        let Some(b) = bounds(&[*n], Affine::IDENTITY) else { return false };
        *times.entry([b.x0, b.y0, b.x1, b.y1].map(|v| (v * 20.0).round() as i64)).or_default() += 1;
    }
    times.values().all(|count| count.is_multiple_of(rows.len()))
}

/// Is each of `places` that of one of `rows`, in their order? Each of them then paints as many
/// objects as the others, all of the type, with fills for a fill, and for each outline the earlier place
/// draws first. The caller compares where the outlines lie ([`over_each_other`]).
fn in_order(places: &[Place], rows: &[&GradientRow]) -> bool {
    let painted = places.first().map_or(0, |p| p.painted.len());
    let kinds = places.iter().zip(rows).all(|(p, r)| p.painted.len() == painted && (p.fills == painted || (p.fills == 0 && !r.fill)));
    kinds && places.windows(2).all(|pair| pair[0].order.iter().zip(&pair[1].order).all(|(a, b)| a < b))
}

/// Do `boxes`, those of what each fill and stroke paints before the effects that move it, lie over each
/// other? One without a box doesn't.
fn over_each_other(boxes: &[Option<Rect>]) -> bool {
    let contains = |b: Rect, other: &Option<Rect>| other.is_some_and(|other| b.contains(other.center()));
    boxes.iter().all(|b| b.is_some_and(|b| boxes.iter().all(|other| contains(b, other))))
}

/// The bounds of the outlines of `painted`, moved by `map`.
fn bounds(painted: &[&Node], map: Affine) -> Option<Rect> {
    fn outline(n: &Node, map: Affine, depth: usize) -> Option<Rect> {
        if let Some(path) = n.path_data() {
            return path.transformed(map).bounds();
        }
        let inside = n.children().into_iter().flatten().filter(|_| depth < MAX_DEPTH);
        inside.filter_map(|c| outline(c, map, depth + 1)).reduce(|a, b| a.union(b))
    }
    painted.iter().filter_map(|n| outline(n, map, 0)).reduce(|a, b| a.union(b))
}

/// A gradient of the look before the Transforms that move it ([`before_effects`]).
struct Before {
    paint: GradientPaint,
    /// The map that takes the look's art back.
    back: Affine,
    /// Does one of the Transforms do more than move it? The outline that is measured then matters.
    turned: bool,
    /// Does one of the object's own do so?
    object_turned: bool,
}

/// The gradient at `place` before the Transforms among the `object`'s effects and those of its fill or
/// stroke (`row`), which come after them. `None` when another geometry effect is among them, which takes
/// the gradients of type along with its outline, when a Transform's map isn't known from what it drew,
/// and past [`MAX_UNDONE`] and [`MAX_ENLARGED`].
fn before_effects(place: &Place, object: &[Effect], row: &[Effect]) -> Option<Before> {
    let mut back = Affine::IDENTITY;
    let (mut turned, mut object_turned) = (false, false);
    let mut undone = 0;
    // The point that a fill's or stroke's own Transform turns about takes in the shadows and blurs before
    // it, which the object's Transforms move too.
    let pivots_apart = |i: usize| object.iter().any(transforms) && row.iter().take(i).any(|e| e.visible && is_raster(&e.id));
    for (own, effects) in [(true, row), (false, object)] {
        for (i, e) in effects.iter().enumerate().rev().filter(|(_, e)| e.visible && is_geometry(&e.id)) {
            if e.id != "distort.transform" {
                return None;
            }
            if transforms(e) {
                undone += 1;
                if undone > MAX_UNDONE {
                    return None;
                }
                let map = transform_from_result(effects, i, |turn| bounds(&place.painted, turn * back))?;
                let turns = map.as_coeffs().iter().zip([1.0, 0.0, 0.0, 1.0]).any(|(a, b)| (a - b).abs() > 1e-9);
                if turns && own && pivots_apart(i) {
                    return None;
                }
                turned |= turns;
                object_turned |= turns && !own;
                back = map.inverse() * back;
                let [a, b, c, d, ..] = back.as_coeffs();
                if a.hypot(b).hypot(c.hypot(d)) > MAX_ENLARGED {
                    return None;
                }
            }
        }
    }
    let mut paint = place.paint.clone();
    if back != Affine::IDENTITY {
        paint.transform(back);
    }
    Some(Before { paint, back, turned, object_turned })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Point, shapes};
    use vectorcraft_color::GradientGeom;
    use vectorcraft_color::gradient::Gradient;
    use vectorcraft_doc::{Appearance, FillLayer, NodeId, StrokeLayer};

    use super::*;

    /// A gradient from `x` to `x + 10`.
    fn at(x: f64) -> GradientPaint {
        let geom = GradientGeom { start: Point::new(x, 0.0), end: Point::new(x + 10.0, 0.0), aspect: 1.0, focal: None };
        GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::default()) }
    }

    fn fill(x: f64) -> AppearanceItem {
        AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(at(x)))))
    }

    fn stroke(x: f64) -> AppearanceItem {
        AppearanceItem::Stroke(StrokeLayer::new(Paint::Gradient(Box::new(at(x))), 2.0))
    }

    /// Two letters side by side, 20 wide in all, the second painted with `second`.
    fn letters(first: Vec<AppearanceItem>, second: Vec<AppearanceItem>) -> Node {
        letters_at(0.0, first, second)
    }

    /// [`letters`] from `left` on.
    fn letters_at(left: f64, first: Vec<AppearanceItem>, second: Vec<AppearanceItem>) -> Node {
        let letter = |x: f64, items: Vec<AppearanceItem>| {
            let path = shapes::rectangle(Rect::new(left + x, 0.0, left + x + 8.0, 10.0));
            Arc::new(Node::path(NodeId(1), path, Appearance { items, ..Appearance::default() }))
        };
        Node::group(NodeId(1), vec![letter(0.0, first), letter(12.0, second)])
    }

    /// All of `look`, which has one gradient.
    fn whole(look: &Node) -> GradientLook<'_> {
        GradientLook { look, drawn: &|_| true, is: &|_| true, alike: &|_, _| true, framed: false }
    }

    /// Where fills (`true`) and strokes have the gradient in `look`, by the start of each: `None`
    /// when it isn't known.
    fn starts(look: &Node, effects: &[Effect], rows: &[bool]) -> Option<Vec<f64>> {
        let rows: Vec<GradientRow> = rows.iter().map(|fill| GradientRow { fill: *fill, shown: true, effects: &[] }).collect();
        match type_gradient_places(whole(look), effects, &rows) {
            GradientPlaces::At(places) => Some(places.iter().map(|g| g.geom.unwrap().start.x).collect()),
            GradientPlaces::Unknown => None,
            GradientPlaces::AsDrawn => panic!("left to the look"),
        }
    }

    fn both(items: &[AppearanceItem]) -> Node {
        letters(items.to_vec(), items.to_vec())
    }

    /// The fills and strokes that share a gradient have it at the look's places in their order, or all
    /// at its one place.
    #[test]
    fn rows_with_one_gradient_take_their_places_in_order() {
        assert_eq!(starts(&both(&[fill(0.0), stroke(5.0)]), &[], &[true, false]), Some(vec![0.0, 5.0]));
        assert_eq!(starts(&both(&[stroke(5.0), fill(0.0)]), &[], &[false, true]), Some(vec![5.0, 0.0]));
        assert_eq!(starts(&both(&[fill(3.0), fill(0.0)]), &[], &[true, true]), Some(vec![3.0, 0.0]));
        assert_eq!(starts(&both(&[fill(4.0), stroke(4.0)]), &[], &[true, false]), Some(vec![4.0, 4.0]));
        let by_row = Node::group(NodeId(1), vec![Arc::new(both(&[fill(0.0)])), Arc::new(both(&[stroke(5.0)]))]);
        assert_eq!(starts(&by_row, &[], &[true, false]), Some(vec![0.0, 5.0]));
        // Strokes drawn as filled outlines.
        assert_eq!(starts(&both(&[fill(0.0), fill(5.0)]), &[], &[true, false]), Some(vec![0.0, 5.0]));
    }

    /// The places aren't known when the look has another number of them, gives a fill a stroke's,
    /// draws only one of a fill and a stroke or of two strokes, paints more objects at one than at
    /// another, has one for each letter or draws the places in another order on one letter.
    #[test]
    fn places_that_the_look_doesnt_tell_apart_arent_known() {
        let cases: [(&str, Node, &[bool]); _] = [
            ("three places", both(&[fill(0.0), stroke(5.0), fill(9.0)]), &[true, false]),
            ("two for three", both(&[fill(0.0), stroke(5.0), fill(0.0)]), &[true, false, true]),
            ("the other order", both(&[stroke(5.0), fill(0.0)]), &[true, false]),
            ("another order on one letter", letters(vec![fill(0.0), stroke(5.0)], vec![stroke(5.0), fill(0.0)]), &[true, false]),
            ("one drawn", both(&[fill(0.0)]), &[true, false]),
            ("one of two strokes", both(&[stroke(0.0)]), &[false, false]),
            ("one letter", letters(vec![fill(0.0), stroke(5.0)], vec![fill(0.0)]), &[true, false]),
            ("a place for each letter", letters(vec![fill(0.0)], vec![fill(12.0)]), &[true, true]),
        ];
        for (what, look, rows) in cases {
            assert_eq!(starts(&look, &[], rows), None, "{what}");
        }
    }

    #[test]
    fn places_with_different_gradient_definitions_are_unknown() {
        let mut different = at(5.0);
        different.gradient.stops[1].opacity = 0.5;
        let look = both(&[fill(0.0), AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(different))))]);
        let rows = [GradientRow { fill: true, shown: true, effects: &[] }, GradientRow { fill: true, shown: true, effects: &[] }];
        let look = GradientLook { alike: &|a, b| a.gradient == b.gradient, ..whole(&look) };
        assert_eq!(type_gradient_places(look, &[], &rows), GradientPlaces::Unknown);
    }

    /// Only gradients that are shared or that a Transform of the object or of their own fill or stroke
    /// moves count toward the limit of what is looked for.
    #[test]
    fn many_shared_or_moved_gradients_dont_fit() {
        /// How many fills and strokes have each gradient, and whether a Transform of theirs moves it.
        type Rows<'a> = &'a [(usize, bool)];
        let moved = [Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30.0}), visible: true }];
        let cases: [(Rows<'_>, bool, Option<usize>); _] = [
            (&[(64, false)], false, Some(64)),
            (&[(64, false), (2, false)], false, None),
            (&[(64, false), (1, false)], false, Some(64)),
            (&[(64, false), (1, true)], false, None),
            (&[(64, false), (1, false)], true, None),
            (&[(1, false); 64], true, Some(64)),
            (&[(1, false); 65], false, Some(0)),
            (&[(40, false), (1, false), (3, true)], false, Some(43)),
        ];
        for (rows, object_moved, expected) in cases {
            let object: &[Effect] = if object_moved { &moved } else { &[] };
            let gradients = rows.iter().map(|(count, own)| (*count, moved.iter().filter(move |_| *own)));
            assert_eq!(gradient_rows_to_place(object, gradients), expected, "{rows:?}");
        }
    }

    /// A fill and a stroke that share a gradient are matched by where they were before their own
    /// Transforms, however far these move them apart. Without the Transform, letters beside the others
    /// are of other type.
    #[test]
    fn rows_that_their_own_transforms_move_apart_are_matched() {
        let moved = [Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30.0}), visible: true }];
        let filled = letters_at(30.0, vec![fill(30.0)], vec![fill(30.0)]);
        let look = Node::group(NodeId(1), vec![Arc::new(filled), Arc::new(both(&[stroke(5.0)]))]);
        let places = |own: &[Effect]| {
            let rows = [GradientRow { fill: true, shown: true, effects: own }, GradientRow { fill: false, shown: true, effects: &[] }];
            type_gradient_places(whole(&look), &[], &rows)
        };
        let GradientPlaces::At(at) = places(&moved) else { panic!("the places are known") };
        let starts: Vec<f64> = at.iter().map(|g| g.geom.unwrap().start.x).collect();
        assert!(matches!(starts.as_slice(), [a, b] if a.abs() < 1e-9 && (b - 5.0).abs() < 1e-9), "{starts:?}");
        assert_eq!(places(&[]), GradientPlaces::Unknown);
    }

    /// A Transform of the object that scales measures a painted frame with the letters, so the place of
    /// a gradient beside one isn't known, of a fill either. One that only moves is taken back.
    #[test]
    fn a_painted_frame_hides_where_a_scaled_gradient_was() {
        let fx = |params: serde_json::Value| [Effect { id: "distort.transform".into(), params, visible: true }];
        let (scaled, moved) = (fx(serde_json::json!({"scaleH": 200.0, "scaleV": 200.0})), fx(serde_json::json!({"moveH": 30.0})));
        for (look, fill) in [(both(&[fill(0.0)]), true), (both(&[stroke(0.0)]), false)] {
            let rows = [GradientRow { fill, shown: true, effects: &[] }];
            let places = |framed: bool, effects: &[Effect]| type_gradient_places(GradientLook { framed, ..whole(&look) }, effects, &rows);
            assert_eq!(places(true, &scaled), GradientPlaces::Unknown, "fill: {fill}");
            assert!(matches!(places(false, &scaled), GradientPlaces::At(_)), "fill: {fill}");
            let GradientPlaces::At(at) = places(true, &moved) else { panic!("moved, fill: {fill}") };
            let starts: Vec<f64> = at.iter().map(|g| g.geom.unwrap().start.x).collect();
            assert!(matches!(starts.as_slice(), [x] if (x + 30.0).abs() < 1e-9), "{starts:?}");
        }
        // A Transform that scales too far down to be taken back leaves a fill's gradient at the look's place.
        let (look, shrunk) = (both(&[fill(0.0)]), fx(serde_json::json!({"scaleH": 5.0, "scaleV": 5.0})));
        let rows = [GradientRow { fill: true, shown: true, effects: &[] }];
        let places = |framed: bool| type_gradient_places(GradientLook { framed, ..whole(&look) }, &shrunk, &rows);
        assert_eq!(places(true), GradientPlaces::Unknown);
        assert!(matches!(places(false), GradientPlaces::At(_)));
    }

    /// A gradient that a Transform moved is taken back to where the type had it, on a fill and on a
    /// stroke. A stroke drawn as an outline, which the Transform didn't measure, and one whose gradient a
    /// Free Distort moved or a Transform copies have no known place, and one that nothing moves is left to
    /// the look.
    #[test]
    fn a_transform_is_taken_back() {
        let fx = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        let doubled = fx("distort.transform", serde_json::json!({"scaleH": 200.0, "scaleV": 200.0, "moveH": 30.0}));
        // The look's letters lie from 0 to 20 about their center 10: before the effect they were half as
        // wide about -20. A point at 0 in the look was at -25.
        let (filled, stroked) = (both(&[fill(0.0)]), both(&[stroke(0.0)]));
        let one = std::slice::from_ref(&doubled);
        for (look, row) in [(&filled, true), (&stroked, false)] {
            let start = starts(look, one, &[row]).unwrap()[0];
            assert!((start + 25.0).abs() < 1e-9, "{start}");
        }
        assert_eq!(starts(&filled, one, &[false]), None);
        assert_eq!(starts(&letters(vec![stroke(0.0)], vec![fill(0.0)]), one, &[false]), None);
        let moved = fx("distort.transform", serde_json::json!({"moveH": 30.0}));
        let start = starts(&filled, &[moved], &[false]).unwrap()[0];
        assert!((start + 30.0).abs() < 1e-9, "{start}");
        let bent = fx("distort.freeDistort", serde_json::json!({}));
        assert_eq!(starts(&stroked, &[doubled.clone(), bent], &[false]), None);
        let rows = [GradientRow { fill: false, shown: true, effects: &[] }];
        assert_eq!(type_gradient_places(whole(&stroked), &[], &rows), GradientPlaces::AsDrawn);
        let copied = fx("distort.transform", serde_json::json!({"moveH": 30.0, "copies": 1}));
        assert_eq!(type_gradient_places(whole(&stroked), std::slice::from_ref(&copied), &rows), GradientPlaces::Unknown);
        let copied_as_text = fx("distort.transform", serde_json::json!({"moveH": 30.0, "copies": "1"}));
        assert_eq!(type_gradient_places(whole(&stroked), &[copied_as_text], &rows), GradientPlaces::Unknown);
        // With Transform Objects off, stored as a number, nothing moves.
        let stays = fx("distort.transform", serde_json::json!({"moveH": 30.0, "objects": 0}));
        assert_eq!(type_gradient_places(whole(&stroked), &[stays], &rows), GradientPlaces::AsDrawn);
        assert_eq!(
            type_gradient_places(whole(&filled), &[copied], &[GradientRow { fill: true, shown: true, effects: &[] }]),
            GradientPlaces::AsDrawn
        );
        // Undoing a strong downscale would enlarge the rounding of the file's numbers.
        let shrunk = [fx("distort.transform", serde_json::json!({"scaleH": 5.0, "scaleV": 5.0}))];
        assert_eq!(starts(&stroked, &shrunk, &[false]), None);
        // The shadow before a stroke's own Transform is moved by the object's.
        let shadow = fx("stylize.dropShadow", serde_json::json!({"x": 30.0, "y": 0.0, "blur": 5.0}));
        let own = [shadow, doubled.clone()];
        let rows = [GradientRow { fill: false, shown: true, effects: &own }];
        assert_eq!(type_gradient_places(whole(&stroked), one, &rows), GradientPlaces::Unknown);
        assert!(matches!(type_gradient_places(whole(&stroked), &[], &rows), GradientPlaces::At(_)));
        // Another effect takes the gradients of type along: two fills can't share the look's places then.
        let grown = [fx("path.offsetPath", serde_json::json!({"offset": 2.0}))];
        assert_eq!(starts(&filled, &grown, &[true, true]), Some(vec![0.0, 0.0]));
        assert_eq!(starts(&both(&[fill(0.0), fill(5.0)]), &grown, &[true, true]), None);
    }
}
