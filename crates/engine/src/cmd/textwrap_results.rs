//! The text wrap options of art that takes the place of several objects.

use std::sync::Arc;

use vectorcraft_doc::text::{MAX_TAKEN_WRAP, wrap_members, wrap_outline_units};
use vectorcraft_doc::{Node, NodeKind, TextWrap};

/// Whether type looks for wrap objects inside `n`: only groups and layers hold any.
pub(super) fn holds_objects(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
}

/// The options type runs around `n` itself with. A layer has none.
fn own_wrap(n: &Node) -> Option<TextWrap> {
    n.extras().wrap.filter(|_| !n.is_layer())
}

/// Whether `n` is a wrap object that type runs around.
pub(super) fn is_wrap_object(n: &Node) -> bool {
    own_wrap(n).is_some()
}

/// Calls `f` with the visible wrap objects in `n` that type runs around: `n` itself, or the
/// outermost ones in its groups and layers.
fn each_wrap_object<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node)) {
    if !n.visible {
        return;
    }
    if is_wrap_object(n) {
        f(n);
    } else if holds_objects(n) {
        n.children().into_iter().flatten().for_each(|c| each_wrap_object(c, f));
    }
}

/// Whether type runs around `n` or something in it.
pub(super) fn shows_wrap_object(n: &Node) -> bool {
    n.visible && (is_wrap_object(n) || (holds_objects(n) && n.children().into_iter().flatten().any(|c| shows_wrap_object(c))))
}

/// The options that every wrap object in `art` has. `None` when they differ or there is no wrap
/// object.
pub(super) fn shared_by_wrap_objects<'a>(art: impl IntoIterator<Item = &'a Node>) -> Option<TextWrap> {
    let (mut first, mut same) = (None, true);
    for n in art {
        each_wrap_object(n, &mut |w| same &= *first.get_or_insert(w.extras().wrap) == w.extras().wrap);
    }
    first.flatten().filter(|_| same)
}

/// The options type runs around all the art of `objects` with. `None` when they differ or some of
/// the art has none.
pub(super) fn shared_by_all<'a>(objects: impl IntoIterator<Item = &'a Node, IntoIter: Clone>) -> Option<TextWrap> {
    let objects = objects.into_iter();
    if !objects.clone().all(wraps_whole) {
        return None;
    }
    shared_by_wrap_objects(objects)
}

/// Whether type runs around everything `n` shows: around the path a clip group clips by, or around
/// all of its art.
fn wraps_whole(n: &Node) -> bool {
    if is_wrap_object(n) {
        return true;
    }
    if !holds_objects(n) {
        return false;
    }
    let children = n.children().map(Vec::as_slice).unwrap_or_default();
    let (clip, art) = children.split_at(usize::from(n.clips()).min(children.len()));
    clip.iter().any(|c| shows_wrap_object(c)) || art.iter().filter(|c| c.visible && !c.is_guide()).all(|c| wraps_whole(c))
}

/// How much the outlines that type takes from the wrap objects in `art` hold, in anchors and
/// subpaths.
pub(super) fn wrapped_units<'a>(art: impl IntoIterator<Item = &'a Node>) -> usize {
    let mut units = 0usize;
    for n in art {
        each_wrap_object(n, &mut |w| units = units.saturating_add(wrap_outline_units(w)));
    }
    units
}

/// The most anchors and subpaths that the pieces of a group have for type to run around their joined
/// area. Past it, layout takes the box of the group without a negative offset, or one piece of it
/// with Invert Wrap.
const MAX_JOINED_UNITS: usize = 800;

/// Whether a group of `pieces` keeps the options `wrap` of sources whose outlines hold
/// `source_units` anchors and subpaths. Pieces with more than the sources and [`MAX_TAKEN_WRAP`] do
/// not, nor do pieces that type would not run into, or inside, as it does with the sources.
pub(super) fn pieces_keep(wrap: TextWrap, pieces: &[Arc<Node>], source_units: usize) -> bool {
    let units = pieces.iter().fold(0usize, |sum, n| sum.saturating_add(wrap_outline_units(n)));
    let joins = || units <= MAX_JOINED_UNITS || pieces.iter().map(|n| wrap_members(n).len()).sum::<usize>() < 2;
    units <= source_units.max(MAX_TAKEN_WRAP) && (!(wrap.invert || wrap.offset < 0.0) || joins())
}

fn holds_wrap(n: &Node) -> bool {
    n.extras().wrap.is_some() || n.children().into_iter().flatten().any(|c| holds_wrap(c))
}

/// Gives `n` the options `wrap`, or none, and takes those of everything in it.
pub(super) fn set_wrap_alone(n: &mut Node, wrap: Option<TextWrap>) {
    if holds_wrap(n) {
        clear_wraps(n);
    }
    if wrap.is_some() {
        n.extras_mut().wrap = wrap;
    }
}

fn clear_wraps(n: &mut Node) {
    if n.extras().wrap.is_some() {
        n.extras_mut().wrap = None;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| holds_wrap(c)) {
        clear_wraps(Arc::make_mut(c));
    }
}

/// Gives `plain`, the art that `source` is drawn as, the options type runs around `source` with.
/// Nothing in it has any: type does not run around the objects in the symbol of an instance.
pub(super) fn carry_wrap(source: &Node, plain: &mut Node) {
    set_wrap_alone(plain, own_wrap(source));
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use vectorcraft_doc::text::MAX_TAKEN_WRAP;
    use vectorcraft_doc::{Node, NodeKind, TextWrap};

    use super::{pieces_keep, shared_by_all, shared_by_wrap_objects, wraps_whole};
    use crate::{NodeId, Session};

    const NEAR: TextWrap = TextWrap { offset: 6.0, invert: false };
    const FAR: TextWrap = TextWrap { offset: 20.0, invert: false };

    /// A document with area type 400 pt wide and high, and its id.
    fn page() -> (Session, u64) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let text = json!({"x": 0, "y": 0, "text": "word ".repeat(300), "size": 12, "area": {"width": 400, "height": 400}});
        let t = run(&mut s, "text.create", text)["id"].as_u64().unwrap();
        (s, t)
    }

    fn run(s: &mut Session, command: &str, params: Value) -> Value {
        s.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"))
    }

    /// A filled rectangle `[x, y, width, height]` with the options `wrap`, see-through or not.
    fn rectangle(s: &mut Session, [x, y, width, height]: [i32; 4], fill: &str, see_through: bool, wrap: Option<TextWrap>) -> u64 {
        let id = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": width, "height": height}))["id"].as_u64().unwrap();
        run(s, "select.set", json!({"ids": [id]}));
        run(s, "paint.setFill", json!({"color": fill}));
        run(s, "paint.setStroke", json!({"none": true}));
        if see_through {
            run(s, "transparency.set", json!({"opacity": 50}));
        }
        if let Some(w) = wrap {
            run(s, "object.textWrap.make", json!({"ids": [id], "offset": w.offset, "invert": w.invert}));
        }
        id
    }

    fn node(s: &Session, id: u64) -> Node {
        s.doc().unwrap().doc.node(NodeId(id)).cloned().unwrap()
    }

    /// Where each line of type `t` can start and end, to a hundredth of a point.
    fn lines(s: &Session, t: u64) -> Vec<(f64, f64)> {
        let NodeKind::Text(text) = node(s, t).kind else { panic!("expected area type") };
        let round = |v: f64| (v * 100.0).round() / 100.0;
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text).lines.iter().map(|l| (round(l.avail.0), round(l.avail.1))).collect()
    }

    /// The options in `n` with the bounds of each object that has some, outermost first.
    fn wraps(n: &Node) -> Vec<(TextWrap, [i64; 4])> {
        let mut out = vec![];
        n.walk(&mut |c| {
            if let (Some(w), Some(b)) = (c.extras().wrap, c.geometric_bounds()) {
                out.push((w, [b.x0, b.y0, b.x1, b.y1].map(|v| v.round() as i64)));
            }
        });
        out
    }

    /// The places, to a point, that lines of type `t` start from beside a wrap object.
    fn starts(s: &Session, t: u64) -> Vec<i64> {
        let mut out: Vec<i64> = lines(s, t).iter().filter(|l| l.0 > 1.0).map(|l| l.0.round() as i64).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// An image 100 pt wide and high at the left edge of the type, one pixel to the point.
    fn image(s: &mut Session, wrap: Option<TextWrap>) -> u64 {
        let source = rectangle(s, [0, 100, 100, 100], "#336699", false, wrap);
        let id = run(s, "object.rasterize", json!({"ids": [source], "ppi": 72}))["id"].as_u64().unwrap();
        run(s, "select.set", json!({"ids": [id]}));
        id
    }

    /// Object Mosaic has the text wrap of its image, whether the image stays or not, and undo puts
    /// back the image and the lines of type.
    #[test]
    fn an_object_mosaic_keeps_the_text_wrap_of_its_image() {
        for (wrap, delete) in [(Some(NEAR), true), (Some(NEAR), false), (None, true)] {
            let (mut s, t) = page();
            let im = image(&mut s, wrap);
            let (before, original) = (lines(&s, t), node(&s, im));
            let mosaic = run(&mut s, "object.createObjectMosaic", json!({"columns": 2, "rows": 1, "deleteRaster": delete}));
            let id = mosaic["id"].as_u64().unwrap();
            assert_eq!(wraps(&node(&s, id)), wrap.map(|w| (w, [0, 100, 100, 200])).into_iter().collect::<Vec<_>>(), "{wrap:?} {delete}");
            assert_eq!(s.doc().unwrap().doc.node(NodeId(im)).is_none(), delete, "{wrap:?} {delete}");
            assert_eq!(starts(&s, t), if wrap.is_some() { vec![106] } else { vec![] }, "{wrap:?} {delete}");
            assert_eq!(lines(&s, t), before, "{wrap:?} {delete}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(node(&s, im), original, "{wrap:?} {delete}");
            assert_eq!(lines(&s, t), before, "{wrap:?} {delete}");
        }
    }

    /// A mosaic of 4,000 tiles has 20,000 anchors and subpaths and keeps the text wrap. With more
    /// tiles it is still made, without the options.
    #[test]
    fn an_object_mosaic_past_the_outline_limit_has_no_text_wrap() {
        for (rows, wrap) in [(40, Some(NEAR)), (41, None)] {
            let (mut s, _) = page();
            image(&mut s, Some(NEAR));
            let mosaic = run(&mut s, "object.createObjectMosaic", json!({"columns": 100, "rows": rows, "deleteRaster": true}));
            assert_eq!(mosaic["tiles"], json!(100 * rows));
            assert_eq!(node(&s, mosaic["id"].as_u64().unwrap()).extras().wrap, wrap, "{rows} rows");
        }
        // Sources with as large an outline raise the limit.
        let tile = std::sync::Arc::new(square(1, None));
        let tiles = vec![tile; MAX_TAKEN_WRAP / 5 + 1];
        assert!(!pieces_keep(NEAR, &tiles, 5));
        assert!(pieces_keep(NEAR, &tiles, MAX_TAKEN_WRAP + 5));
    }

    /// A mosaic keeps Invert Wrap when type can stay inside its tiles as it does inside the image:
    /// there are few enough of them to join, and no spacing between them.
    #[test]
    fn an_object_mosaic_keeps_invert_wrap_when_its_tiles_join() {
        let inside = TextWrap { offset: 0.0, invert: true };
        for (count, spacing, wrap) in [(4, 0, Some(inside)), (20, 0, None), (4, 3, None)] {
            let (mut s, t) = page();
            image(&mut s, Some(inside));
            let before = lines(&s, t);
            assert!(!before.is_empty() && before.iter().all(|l| l.1 < 101.0), "{before:?}");
            let params = json!({"columns": count, "rows": count, "spacingX": spacing, "spacingY": spacing, "deleteRaster": true});
            let mosaic = run(&mut s, "object.createObjectMosaic", params);
            assert_eq!(node(&s, mosaic["id"].as_u64().unwrap()).extras().wrap, wrap, "{count} {spacing}");
            assert_eq!(lines(&s, t) == before, wrap.is_some(), "{count} {spacing}");
        }
        // A negative offset needs pieces that join too. One piece can be of any size.
        let tile = std::sync::Arc::new(square(1, None));
        for (wrap, count, kept) in [
            (TextWrap { offset: -2.0, invert: false }, 160, true),
            (TextWrap { offset: -2.0, invert: false }, 161, false),
            (inside, 161, false),
            (NEAR, 161, true),
        ] {
            assert_eq!(pieces_keep(wrap, &vec![tile.clone(); count], 5), kept, "{wrap:?} {count}");
        }
        let anchors = (0..900_i32).map(|i| f64::from(i) * std::f64::consts::TAU / 900.0);
        let points: Vec<craft_geom::Point> = anchors.map(|a| craft_geom::Point::new(a.cos() * 50.0, a.sin() * 50.0)).collect();
        let whole = Node::path(NodeId(1), craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(&points, true)]), Default::default());
        assert!(pieces_keep(inside, &[std::sync::Arc::new(whole)], 5));
    }

    /// Vector Halftone has the options its objects share, once, on the group, whether they stay or
    /// not. With different options, or with an object without any, it has none.
    #[test]
    fn a_vector_halftone_keeps_the_text_wrap_its_objects_share() {
        let near = Some(NEAR);
        for (objects, expected) in [
            (vec![near], near),
            (vec![None], None),
            (vec![near, near], near),
            (vec![near, Some(FAR)], None),
            (vec![near, None], None),
            (vec![None, near], None),
        ] {
            for keep in [false, true] {
                let (mut s, t) = page();
                let ids: Vec<u64> =
                    objects.iter().zip([100, 160]).map(|(w, y)| rectangle(&mut s, [0, y, 100, 60], "#336699", false, *w)).collect();
                run(&mut s, "select.set", json!({"ids": ids}));
                let (before, originals) = (lines(&s, t), ids.iter().map(|id| node(&s, *id)).collect::<Vec<_>>());
                let made = run(&mut s, "object.vectorHalftone", json!({"frequency": 18, "keepOriginal": keep}));
                let group = node(&s, made["id"].as_u64().unwrap());
                let found: Vec<TextWrap> = wraps(&group).into_iter().map(|(w, _)| w).collect();
                assert_eq!((group.extras().wrap, found), (expected, expected.into_iter().collect()), "{objects:?} {keep}");
                let beside = !starts(&s, t).is_empty();
                assert_eq!(beside, expected.is_some() || (keep && objects.iter().any(Option::is_some)), "{objects:?} {keep}");
                run(&mut s, "edit.undo", json!({}));
                assert_eq!(ids.iter().map(|id| node(&s, *id)).collect::<Vec<_>>(), originals, "{objects:?} {keep}");
                assert_eq!(lines(&s, t), before, "{objects:?} {keep}");
            }
        }
    }

    /// Vector Halftone of a group has the options of the wrap objects in it when they are all of its
    /// art. Its dots are too small for type to stay inside, so it does not keep Invert Wrap.
    #[test]
    fn a_vector_halftone_of_a_group_keeps_the_text_wrap_of_its_objects() {
        let inside = TextWrap { offset: 0.0, invert: true };
        for (upper, lower, expected) in [(NEAR, Some(NEAR), Some(NEAR)), (NEAR, None, None), (inside, Some(inside), None)] {
            let (mut s, _) = page();
            let ids = [(100, Some(upper)), (160, lower)].map(|(y, w)| rectangle(&mut s, [0, y, 100, 60], "#336699", false, w));
            run(&mut s, "select.set", json!({"ids": ids}));
            let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
            run(&mut s, "select.set", json!({"ids": [group]}));
            let made = run(&mut s, "object.vectorHalftone", json!({"frequency": 18}));
            let found: Vec<TextWrap> = wraps(&node(&s, made["id"].as_u64().unwrap())).into_iter().map(|(w, _)| w).collect();
            assert_eq!(found, expected.into_iter().collect::<Vec<_>>(), "{upper:?} {lower:?}");
        }
    }

    /// One object of a flatten case: its rectangle, fill, whether it is see-through, and its options.
    type Art = ([i32; 4], &'static str, bool, Option<TextWrap>);
    /// A flatten case: its name, its objects, the options in the result with the bounds of what has
    /// them, and where lines of type start beside them.
    type Flattened = (&'static str, Vec<Art>, Vec<(TextWrap, [i64; 4])>, Vec<i64>);

    /// Flatten Transparency keeps the options that every wrap object it flattens together has, on
    /// one object: the whole result, or a group of the regions the wrap objects cover. The regions of
    /// art without options stay out of that group. Undo puts back the objects and the lines of type.
    #[test]
    fn flattened_regions_keep_the_text_wrap_of_their_wrap_objects() {
        let (left, over) = ([0, 100, 100, 100], [50, 100, 100, 100]);
        let inside = TextWrap { offset: 0.0, invert: true };
        let cases: Vec<Flattened> = vec![
            ("one wrap object", vec![(left, "#336699", true, Some(NEAR))], vec![(NEAR, [0, 100, 100, 200])], vec![106]),
            ("no wrap object", vec![(left, "#336699", true, None)], vec![], vec![]),
            (
                "the same options",
                vec![(left, "#336699", false, Some(NEAR)), (over, "#cc3300", true, Some(NEAR))],
                vec![(NEAR, [0, 100, 150, 200])],
                vec![156],
            ),
            ("different options", vec![(left, "#336699", false, Some(NEAR)), (over, "#cc3300", true, Some(FAR))], vec![], vec![]),
            (
                "options on the lower one",
                vec![(left, "#336699", false, Some(NEAR)), (over, "#cc3300", true, None)],
                vec![(NEAR, [0, 100, 100, 200])],
                vec![106],
            ),
            (
                "options on the upper one",
                vec![(over, "#336699", false, None), (left, "#cc3300", true, Some(NEAR))],
                vec![(NEAR, [0, 100, 100, 200])],
                vec![106],
            ),
        ];
        assert_eq!(cases.len(), 6);
        for (name, art, expected, beside) in cases {
            let (mut s, t) = page();
            let ids: Vec<u64> = art.iter().map(|&(at, fill, see_through, wrap)| rectangle(&mut s, at, fill, see_through, wrap)).collect();
            let (before, originals) = (lines(&s, t), ids.iter().map(|id| node(&s, *id)).collect::<Vec<_>>());
            let made = run(&mut s, "object.flattenTransparency", json!({"ids": ids}));
            let group = node(&s, made["ids"][0].as_u64().unwrap());
            assert_eq!(wraps(&group), expected, "{name}");
            assert_eq!(starts(&s, t), beside, "{name}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(ids.iter().map(|id| node(&s, *id)).collect::<Vec<_>>(), originals, "{name}");
            assert_eq!(lines(&s, t), before, "{name}");
        }
        // Invert Wrap keeps the type inside the flattened object.
        let (mut s, t) = page();
        let id = rectangle(&mut s, [0, 0, 300, 300], "#336699", true, Some(inside));
        let before = lines(&s, t);
        assert!(before.len() > 5 && before.iter().all(|l| l.1 < 301.0), "{before:?}");
        run(&mut s, "object.flattenTransparency", json!({"ids": [id]}));
        assert_eq!(lines(&s, t), before);
    }

    /// The image of a flattened wrap object has its options, also beside a region of other art, and
    /// the options in a flattened group stay with the part that has them.
    #[test]
    fn flattened_images_and_groups_keep_the_text_wrap() {
        // The whole of the art as one image.
        let (mut s, t) = page();
        let id = rectangle(&mut s, [0, 100, 100, 100], "#336699", true, Some(NEAR));
        assert_eq!(starts(&s, t), [106]);
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [id], "balance": 0}));
        assert_eq!(made["rasterized"], json!(1));
        let group = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!((wraps(&group).len(), group.extras().wrap), (1, Some(NEAR)));
        // The image is a little larger than the art.
        let beside = starts(&s, t);
        assert!(beside.len() == 1 && (106..=109).contains(&beside[0]), "{beside:?}");

        // The image of a feathered wrap object, beside a region of the object under it.
        let (mut s, t) = page();
        let plain = rectangle(&mut s, [50, 100, 100, 100], "#cc3300", false, None);
        let wrapped = rectangle(&mut s, [0, 100, 100, 100], "#336699", true, Some(NEAR));
        run(&mut s, "effect.apply", json!({"effect": "stylize.feather", "params": {"radius": 2}}));
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [plain, wrapped], "clipComplexRegions": true}));
        assert_eq!(made["rasterized"], json!(1));
        let group = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!((wraps(&group).len(), group.extras().wrap), (1, None));
        let beside = starts(&s, t);
        assert!(!beside.is_empty() && beside.iter().all(|x| (100..=110).contains(x)), "{beside:?}");

        // A group of a wrap object and another object.
        let (mut s, t) = page();
        let wrapped = rectangle(&mut s, [0, 100, 100, 100], "#336699", true, Some(NEAR));
        let other = rectangle(&mut s, [50, 100, 100, 100], "#cc3300", true, None);
        run(&mut s, "select.set", json!({"ids": [wrapped, other]}));
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [group]}));
        let group = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!(wraps(&group), [(NEAR, [0, 100, 100, 200])]);
        assert_eq!(starts(&s, t), [106]);

        // A wrap object in a group with an effect, which becomes one image.
        let (mut s, t) = page();
        let wrapped = rectangle(&mut s, [0, 100, 100, 100], "#336699", false, Some(NEAR));
        let other = rectangle(&mut s, [50, 100, 50, 100], "#cc3300", false, None);
        run(&mut s, "select.set", json!({"ids": [wrapped, other]}));
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "select.set", json!({"ids": [group]}));
        run(&mut s, "effect.apply", json!({"effect": "stylize.feather", "params": {"radius": 2}}));
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [group]}));
        assert_eq!(made["rasterized"], json!(1));
        let group = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!((wraps(&group).len(), group.extras().wrap), (1, Some(NEAR)));
        assert!(!starts(&s, t).is_empty());
    }

    /// A rectangle of 5 anchors and subpaths with the options `wrap`.
    fn square(id: u64, wrap: Option<TextWrap>) -> Node {
        let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
        n.extras_mut().wrap = wrap;
        n
    }

    fn group(wrap: Option<TextWrap>, children: Vec<Node>) -> Node {
        let mut n = Node::group(NodeId(9), children.into_iter().map(std::sync::Arc::new).collect());
        n.extras_mut().wrap = wrap;
        n
    }

    /// In a flattened group, the options stay with the object that has them when its stroke is
    /// outlined, and type runs around the stroke too.
    #[test]
    fn a_stroked_wrap_object_in_a_flattened_group_keeps_its_text_wrap() {
        let (mut s, t) = page();
        let wrapped = rectangle(&mut s, [0, 100, 100, 100], "#336699", true, Some(NEAR));
        run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
        run(&mut s, "stroke.set", json!({"weight": 4}));
        let other = rectangle(&mut s, [200, 100, 50, 100], "#cc3300", true, None);
        run(&mut s, "select.set", json!({"ids": [wrapped, other]}));
        let id = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        assert_eq!(starts(&s, t), [106]);
        let made = run(&mut s, "object.flattenTransparency", json!({"ids": [id]}));
        let flat = node(&s, made["ids"][0].as_u64().unwrap());
        assert_eq!(wraps(&flat), [(NEAR, [-2, 98, 102, 202])]);
        assert_eq!(starts(&s, t), [108]);
    }

    /// Hidden wrap objects and those inside one that has options itself do not count.
    #[test]
    fn shared_options_are_those_of_the_outermost_visible_wrap_objects() {
        let art = square;
        let mut hidden = art(3, Some(FAR));
        hidden.visible = false;
        let mixed = [art(1, Some(NEAR)), art(2, None), hidden];
        assert_eq!((shared_by_wrap_objects(&mixed), shared_by_all(&mixed)), (Some(NEAR), None));
        let nested = [group(Some(NEAR), vec![art(1, Some(FAR))]), art(2, Some(NEAR))];
        assert_eq!((shared_by_wrap_objects(&nested), shared_by_all(&nested)), (Some(NEAR), Some(NEAR)));
        let differing = [group(None, vec![art(1, Some(FAR))]), art(2, Some(NEAR))];
        assert_eq!((shared_by_wrap_objects(&differing), shared_by_all(&differing)), (None, None));
        assert!(wraps_whole(&differing[0]));
        let mut partly = group(None, vec![art(1, Some(NEAR)), art(2, None)]);
        assert!(!wraps_whole(&partly));
        // Type runs around a clipping path as around what it clips.
        partly.set_clips(true);
        assert!(wraps_whole(&partly));
    }
}
