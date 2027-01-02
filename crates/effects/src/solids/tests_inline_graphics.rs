//! The solids of type with inline graphics: each graphic is built beside the letters, where the type shows
//! it and in its own colors, and one that builds no solid is left out with the reason.

use std::collections::HashSet;

use craft_geom::{Affine, Homography, shapes};
use serde_json::json;
use vectorcraft_doc::color::Color;
use vectorcraft_doc::{CharStyle, Document, ImageObject, InlineArt, NodeId, PerspectiveAttachment, Symbol, TextObject, TextRun};

use super::*;

const TYPES: [&str; 5] = [EXTRUDE, CLASSIC_EXTRUDE, INFLATE, ROTATE, crate::REVOLVE];

/// How [`left_out_graphics`] begins for a graphic that builds no solid.
const LEFT_OUT: &str = "An inline graphic is left out of the solid. ";

fn blue() -> Paint {
    Paint::solid(Color::rgb(0.0, 0.0, 1.0))
}

/// Type "H" in blue with an inline graphic of each of `symbols` after it.
fn type_with(symbols: &[&str]) -> Node {
    let style = CharStyle { size: 40.0, fill: blue(), ..Default::default() };
    let mut text = TextObject::point(Point::new(20.0, 60.0), "H", style.clone());
    text.runs.extend(symbols.iter().map(|symbol| TextRun::inline(InlineArt::new(*symbol), style.clone())));
    Node::new(NodeId(1), NodeKind::Text(Box::new(text)))
}

/// A document with the symbols "Mark", a green square, "Photo", an image, "Word", blue type that shows
/// Mark, and "Loop", type that shows itself.
fn document() -> Document {
    let green = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0);
    let photo = ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let mut d = Document::new(400.0, 400.0);
    for (name, art) in [
        ("Mark", Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), green)),
        ("Photo", Node::new(NodeId(0), NodeKind::Image(Box::new(photo)))),
        ("Word", type_with(&["Mark"])),
        ("Loop", type_with(&["Loop"])),
    ] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    d
}

fn with(mut n: Node, id: &str, params: Value) -> Node {
    n.appearance.effects.push(crate::new_effect(id, &params).unwrap());
    n
}

fn in_group(n: Node) -> Node {
    Node::group(NodeId(2), vec![Arc::new(n)])
}

/// Is green the strongest part of `rgb`, also in the shade of a face?
fn is_green([r, g, b]: [f32; 3]) -> bool {
    g > r + 0.1 && g > b + 0.1
}

/// The number of meshes the solids of `n` export, and how many of them are green.
fn meshes(d: &Document, n: &Node, what: &str) -> (usize, usize) {
    let made = three_d_meshes_in(Some(d), n).unwrap_or_else(|e| panic!("{what}: {e}"));
    let green = made.iter().filter(|mesh| is_green([mesh.color[0], mesh.color[1], mesh.color[2]])).count();
    (made.len(), green)
}

/// The bounds of the green paths in `art`, `None` without any.
fn green_bounds<'a>(art: impl IntoIterator<Item = &'a Node>) -> Option<Rect> {
    let mut around: Option<Rect> = None;
    for n in art {
        n.walk(&mut |c| {
            let green = |item: &AppearanceItem| match item.paint() {
                Paint::Gradient(g) => g.gradient.stops.iter().any(|stop| is_green(stop.color.to_rgb())),
                paint => paint.color().is_some_and(|color| is_green(color.to_rgb())),
            };
            if c.path_data().is_some() && c.appearance.items.iter().any(green) {
                let bounds = c.geometric_bounds().unwrap();
                around = Some(around.map_or(bounds, |r| r.union(bounds)));
            }
        });
    }
    around
}

/// Every 3D effect on type, and on a group with the type, builds the graphic in its own color beside the
/// letters, also one in the type of another graphic.
#[test]
fn every_3d_effect_builds_the_graphics_in_type() {
    let d = document();
    for id in TYPES {
        for grouped in [false, true] {
            let solid = |symbols: &[&str]| {
                let n = type_with(symbols);
                with(if grouped { in_group(n) } else { n }, id, json!({}))
            };
            let what = format!("{id}, in a group: {grouped}");
            let (letters, none) = meshes(&d, &solid(&[]), &what);
            assert!(letters > 0, "{what}");
            assert_eq!(none, 0, "{what}");
            for symbols in [&["Mark"][..], &["Word"]] {
                let what = format!("{what}, {symbols:?}");
                let n = solid(symbols);
                assert_eq!(validate_three_d_in(Some(&d), &n, id, &json!({})), Ok(()), "{what}");
                let (all, green) = meshes(&d, &n, &what);
                assert!(all > letters && green > 0, "{what}: {all} meshes, {green} green");
                let art = if id == crate::REVOLVE { crate::revolve_art_in(Some(&d), &n) } else { solid_art_in(Some(&d), &n) };
                assert!(green_bounds(&art).is_some(), "{what}: the canvas draws the graphic");
                assert_eq!(left_out_graphics(&d, &n), None, "{what}");
            }
        }
    }
}

/// Rotate facing the viewer draws the graphic where the flat type shows it, also after a Transform effect
/// of the type and on the type's perspective plane in a group.
#[test]
fn a_graphic_in_a_solid_stays_at_its_place_in_the_type() {
    let d = document();
    let plain = type_with(&["Mark"]);
    let wider = |by: f64| with(plain.clone(), "distort.transform", json!({"scaleH": by}));
    let receding = |mut n: Node| {
        let projection = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.01, 0.0, 1.0]]).to_array();
        n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection: Some(projection), ..Default::default() }));
        n
    };
    for (what, flat, grouped) in [
        ("plain", plain.clone(), false),
        ("plain, in a group", plain.clone(), true),
        ("wider", wider(150.0), false),
        ("twice as wide, in a group", wider(200.0), true),
        ("in perspective, in a group", receding(plain.clone()), true),
        ("wider in perspective, in a group", receding(wider(150.0)), true),
    ] {
        let shown = crate::reshape::drawn_inline_graphics_art(&d, &flat).unwrap();
        let want = green_bounds(&shown).unwrap_or_else(|| panic!("{what}: the flat type shows no graphic"));
        let front = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
        let solid = with(if grouped { in_group(flat) } else { flat }, ROTATE, front);
        let drawn = green_bounds(&solid_art_in(Some(&d), &solid)).unwrap_or_else(|| panic!("{what}: no graphic"));
        let edges = [drawn.x0 - want.x0, drawn.y0 - want.y0, drawn.x1 - want.x1, drawn.y1 - want.y1];
        assert!(edges.iter().all(|edge| edge.abs() < 0.05), "{what}: {drawn:?}, not {want:?}");
    }
}

/// A graphic with an image is left out with the reason, and the letters and the other graphics are built.
#[test]
fn a_graphic_with_an_image_is_left_out_alone() {
    let d = document();
    for id in TYPES {
        for grouped in [false, true] {
            let what = format!("{id}, in a group: {grouped}");
            let n = type_with(&["Photo", "Mark"]);
            let n = with(if grouped { in_group(n) } else { n }, id, json!({}));
            assert_eq!(validate_three_d_in(Some(&d), &n, id, &json!({})), Ok(()), "{what}");
            let (all, green) = meshes(&d, &n, &what);
            assert!(green > 0 && all > green, "{what}: {all} meshes, {green} green");
            let why = left_out_graphics(&d, &n).unwrap_or_else(|| panic!("{what}: no reason"));
            assert!(why.starts_with(LEFT_OUT) && why.contains("Image Trace"), "{what}: {why}");
        }
    }
    for (symbol, left_out) in [("Photo", true), ("Mark", false), ("Word", false), ("Missing", false)] {
        assert_eq!(solids_leave_out(&d, symbol), left_out, "{symbol}");
    }
}

/// An effect on a fill of type builds from the letters alone and says how to build the graphics too.
#[test]
fn an_effect_on_a_fill_of_type_builds_the_letters_alone() {
    let d = document();
    let on_fill = |symbols: &[&str]| {
        let mut n = type_with(symbols);
        n.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
        n.appearance.fill_mut().unwrap().effects.push(crate::new_effect(EXTRUDE, &json!({})).unwrap());
        n
    };
    assert_eq!(left_out_graphics(&d, &on_fill(&["Mark"])).as_deref(), Some(source::LETTERS_ALONE));
    assert_eq!(left_out_graphics(&d, &on_fill(&[])), None, "type without graphics");
    assert!(!solids_take_graphics(&on_fill(&["Mark"])));
    assert!(solids_take_graphics(&with(type_with(&["Mark"]), EXTRUDE, json!({}))));
}

/// The surfaces of an effect on a fill are those of the letters, whatever 3D effect the type itself has.
#[test]
fn the_surfaces_of_an_effect_on_a_fill_are_those_of_the_letters() {
    let d = document();
    let surfaces = |symbols: &[&str]| {
        let mut n = with(type_with(symbols), EXTRUDE, json!({}));
        let own = std::mem::take(&mut n.appearance.effects);
        n.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
        n.appearance.effects = own;
        n.appearance.fill_mut().unwrap().effects.push(crate::new_effect(CLASSIC_EXTRUDE, &json!({})).unwrap());
        let item = n.appearance.items.iter().position(|item| matches!(item, AppearanceItem::Fill(_)));
        map_surfaces_at(Some(&d), &n, item, 0)
    };
    let letters = surfaces(&[]).expect("the letters have surfaces");
    assert!(!letters.is_empty());
    assert_eq!(surfaces(&["Mark"]), Some(letters));
}

/// The letters after a graphic stand where the current size of its symbol puts them, also when the type holds
/// no size for it.
#[test]
fn the_letters_go_around_the_current_size_of_a_graphic() {
    let mut d = document();
    let wide = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), Appearance::basic(blue(), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Wide".into(), art: Arc::new(wide) });
    let mut n = type_with(&["Wide"]);
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    let last = t.runs[0].clone();
    t.runs.push(last);
    let mut current = n.clone();
    let NodeKind::Text(t) = &mut current.kind else { panic!("type") };
    **t = d.inline_bounds().resolve(t).into_owned();
    let right = |n: Node| {
        let front = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
        solid_art_in(Some(&d), &with(n, ROTATE, front)).unwrap().geometric_bounds().unwrap().x1
    };
    let (got, want) = (right(n), right(current));
    assert!((got - want).abs() < 0.05, "the last letter ends at {got}, not {want}");
}

/// The symbol of the graphics in several texts is measured once for all of them.
#[test]
fn a_symbol_is_measured_once_for_all_the_type_in_a_solid() {
    let mut d = document();
    let mark = |x: f64| Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((x, 0.0)) }));
    let many = Node::group(NodeId(0), (0..100).map(|k| mark(f64::from(k))).collect());
    d.symbols.push(Symbol { dynamic: false, name: "Many".into(), art: Arc::new(many) });
    let work = |texts: usize| {
        let group = Node::group(NodeId(2), (0..texts).map(|_| Arc::new(type_with(&["Many"]))).collect());
        resolve(Some(&d), &group, "Extrude").unwrap();
        source::WORK.with(std::cell::Cell::get)
    };
    let (one, two) = (work(1), work(2));
    assert!(two - one + 50 < one, "{one} objects for one text, {two} for two");
}

/// A group whose own effect can't build, because of an image beside the type, draws its members, so the effect
/// of the type tells what is left out.
#[test]
fn the_effect_that_draws_the_type_tells_what_is_left_out() {
    let d = document();
    for (symbol, image, left_out) in [("Photo", true, true), ("Photo", false, true), ("Mark", true, false), ("Mark", false, false)] {
        let inner = with(type_with(&[symbol]), EXTRUDE, json!({}));
        let photo = image.then(|| Arc::new(Node::clone(&d.symbols[1].art)));
        let members = std::iter::once(Arc::new(inner.clone())).chain(photo).collect();
        let outer = with(Node::group(NodeId(2), members), EXTRUDE, json!({}));
        let what = format!("{symbol}, an image beside it: {image}");
        let why = left_out_where_drawn(&d, &[&outer, &inner], None);
        assert_eq!(why.is_some_and(|why| why.starts_with(LEFT_OUT)), left_out, "{what}");
        assert_eq!(left_out_graphics(&d, &outer).is_some(), left_out && !image, "{what}: the group alone");
    }
    // A group past the faces of one object draws its members too.
    let mut inner = type_with(&["Mark"]);
    inner.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
    inner.appearance.fill_mut().unwrap().effects.push(crate::new_effect(EXTRUDE, &json!({})).unwrap());
    let outer = with(in_group(inner.clone()), EXTRUDE, json!({}));
    assert_eq!(left_out_where_drawn(&d, &[&outer, &inner], None), None, "the group builds the graphic");
    {
        let _limit = super::tests::FaceLimit::set(1);
        assert!(solid_art_in(Some(&d), &outer).is_none());
        assert!(solid_art_in(Some(&d), &inner).is_none());
        assert_eq!(left_out_where_drawn(&d, &[&outer, &inner], None), None, "both effects fall back to flat type");
    }
    let first_drawing = (2..=128)
        .find(|&limit| {
            let _limit = super::tests::FaceLimit::set(limit);
            solid_art_in(Some(&d), &inner).is_some()
        })
        .expect("the fill's Extrude fits before 128 faces");
    let _limit = super::tests::FaceLimit::set(first_drawing);
    assert!(solid_art_in(Some(&d), &outer).is_none(), "only the fill's Extrude fits");
    assert_eq!(left_out_where_drawn(&d, &[&outer, &inner], None).as_deref(), Some(source::LETTERS_ALONE));
}

/// In a solid of several objects, only what is left out of the object asked about counts, and for one graphic of
/// type only that graphic, also when what builds no solid is a graphic in its own type.
#[test]
fn a_graphic_left_out_is_told_of_its_own_object_and_run() {
    let mut d = document();
    d.symbols.push(Symbol { dynamic: false, name: "Album".into(), art: Arc::new(type_with(&["Photo"])) });
    let text = |id: u64, symbols: &[&str]| {
        let mut n = type_with(symbols);
        n.id = NodeId(id);
        Arc::new(n)
    };
    let (good, bad, both) = (text(11, &["Mark"]), text(12, &["Photo"]), text(13, &["Photo", "Mark", "Album"]));
    let instance = |id: u64, symbol: &str| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }));
    let (shows_photo, shows_mark) = (instance(14, "Album"), instance(15, "Mark"));
    let members = vec![good.clone(), bad.clone(), both.clone(), shows_photo.clone(), shows_mark.clone()];
    let outer = with(Node::group(NodeId(2), members), EXTRUDE, json!({}));
    for (what, object, run, left_out) in [
        ("type whose graphic is built", &good, None, false),
        ("type whose graphic has an image", &bad, None, true),
        ("the graphic with an image", &both, Some(1), true),
        ("the graphic after it", &both, Some(2), false),
        ("a graphic that shows type with an image", &both, Some(3), true),
        ("an instance of type with an image", &shows_photo, None, true),
        ("an instance beside it", &shows_mark, None, false),
    ] {
        let why = left_out_where_drawn(&d, &[&outer, object], run);
        assert_eq!(why.as_deref().is_some_and(|why| why.starts_with(LEFT_OUT)), left_out, "{what}: {why:?}");
    }
    let stand: HashSet<_> = [(NodeId(12), Some(1)), (NodeId(13), Some(1))].into();
    assert_eq!(graphics_left_out_at(&d, &outer), stand, "neither the graphic that shows its letters nor the type of the instance");
    let alone = with(Node::group(NodeId(2), vec![good, shows_mark.clone()]), EXTRUDE, json!({}));
    assert_eq!(left_out_where_drawn(&d, &[&alone, &shows_mark], None), None, "nothing in the solid is left out");
    assert_eq!(left_out_where_drawn(&d, &[&bad], None), None, "type without a 3D effect");
}

/// A graphic with more objects than one solid reads is left out alone, and so is one that fits until its art is
/// listed. The letters and the other graphics are built.
#[test]
fn a_graphic_past_the_limit_leaves_the_others_in_the_solid() {
    let mut d = document();
    // The members are shared, so the art takes little memory.
    let many = |rows: usize, across: usize| {
        let empty = Arc::new(Node::group(NodeId(0), vec![]));
        let row = Arc::new(Node::group(NodeId(0), vec![empty; across]));
        let mut members = vec![row; rows];
        members.push(d.symbols[0].art.clone());
        Arc::new(Node::group(NodeId(0), members))
    };
    let (huge, large) = (many(600, 600), many(400, 400));
    assert!(huge.count_with_masks() > source::MAX_WORK);
    assert!(large.count_with_masks() < source::MAX_WORK && 2 * large.count_with_masks() > source::MAX_WORK);
    for (name, art) in [("Huge", huge), ("Large", large)] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art });
    }
    let solid = |symbols: &[&str]| with(type_with(symbols), EXTRUDE, json!({}));
    let rows: [(&[&str], &[&str]); 5] = [
        (&["Mark", "Huge", "Mark"], &["Mark", "Mark"]),
        (&["Huge", "Mark"], &["Mark"]),
        (&["Large", "Huge"], &[]),
        (&["Large"], &[]),
        (&["Large", "Mark"], &["Mark"]),
    ];
    for (symbols, built) in rows {
        let what = format!("{symbols:?}");
        assert_eq!(meshes(&d, &solid(symbols), &what), meshes(&d, &solid(built), &what), "{what}");
    }
    let n = solid(&["Mark", "Huge", "Mark"]);
    for (run, left_out) in [(1, false), (2, true), (3, false)] {
        let why = left_out_where_drawn(&d, &[&n], Some(run));
        assert_eq!(why.as_deref().is_some_and(|why| why.starts_with(LEFT_OUT)), left_out, "graphic {run}: {why:?}");
    }
}

/// A graphic that the document does not have, and one that shows itself, leave the letters built.
#[test]
fn a_missing_graphic_and_one_that_shows_itself_keep_the_letters() {
    let d = document();
    let (letters, _) = meshes(&d, &with(type_with(&[]), EXTRUDE, json!({})), "letters");
    let (missing, _) = meshes(&d, &with(type_with(&["Missing"]), EXTRUDE, json!({})), "missing");
    assert_eq!(missing, letters);
    let (looping, _) = meshes(&d, &with(type_with(&["Loop"]), EXTRUDE, json!({})), "loop");
    assert!(looping >= letters, "{looping} meshes, {letters} of the letters");
}
