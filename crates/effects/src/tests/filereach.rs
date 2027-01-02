//! How far the art of placed files can paint past the boxes that the files are placed by
//! ([`type_reach_within`], [`file_art_box`], [`with_outlying_files_as_art`]).

use std::borrow::Cow;
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, LinkInfo, Node, NodeId, NodeKind, PlacedDocument, RepeatSpec, Symbol};

use crate::*;

/// The page of a file, which the file is placed by.
const PAGE: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);

/// A black square with sides of 20 pt whose left side is at `x`.
fn square(x: f64) -> Node {
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    Node::path(NodeId(1), shapes::rectangle(Rect::new(x, 40.0, x + 20.0, 60.0)), look)
}

/// The placed document `key`, at the size of `frame`, placed by `xf`.
fn placed(key: &str, frame: Rect, xf: Affine) -> PlacedDocument {
    PlacedDocument {
        link: LinkInfo::new("file.vectorcraft"),
        key: key.into(),
        bounding: true,
        page_box: Default::default(),
        width: frame.width(),
        height: frame.height(),
        xf,
        placement: Default::default(),
    }
}

/// What a file holds: its definitions, its art and the box that it is placed by.
type Read = (Document, Node, Rect);

/// A document prepared for export with the file of `p`, which holds `read`.
fn mounted(p: &PlacedDocument, read: Read) -> Document {
    mounted_all(vec![(p, read)])
}

/// [`mounted`] with each of `files`.
fn mounted_all(files: Vec<(&PlacedDocument, Read)>) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let placed: Vec<PlacedDocument> = files.iter().map(|(p, _)| (*p).clone()).collect();
    for (p, read) in files {
        let file = super::empty_file();
        vectorcraft_doc::placed_document::prime(p, file.bytes.clone(), read);
        d.images.insert(p.key.clone(), file);
    }
    d.mount_placed_resources(placed);
    d
}

fn node(p: &PlacedDocument) -> Node {
    Node::new(NodeId(700), NodeKind::PlacedDocument(Box::new(p.clone())))
}

/// [`mounted`] with the file of `outer`, which shows the file of `inner`, which holds `art`.
fn mounted_in_file(outer: &PlacedDocument, inner: &PlacedDocument, art: Node) -> Document {
    // Mounting the outer file reads the inner one under this name.
    let named = PlacedDocument { key: format!("placed:{}/{}", outer.key, inner.key), ..inner.clone() };
    let blob = super::empty_file();
    vectorcraft_doc::placed_document::prime(&named, blob.bytes.clone(), (Document::new(100.0, 100.0), art, PAGE));
    let mut file = Document::new(100.0, 100.0);
    file.images.insert(inner.key.clone(), blob);
    mounted(outer, (file, node(inner), PAGE))
}

/// What the exporters leave room for round `n`, and the box that they look at on its own.
fn room(d: &Document, n: &Node) -> (f64, Option<Rect>) {
    let boxes = d.symbol_boxes();
    (type_reach_within(&boxes, n), file_art_box(&boxes, n))
}

/// `n` alone in `d`, as print looks for the art in it, with room to make `left` objects. `None` when `n` stays as
/// it is.
fn shown_as_art(d: &Document, n: &Node, left: usize) -> Option<Document> {
    let mut d = d.clone();
    d.layers = vec![Arc::new(n.clone())];
    match with_outlying_files_as_art(&d, left, &|_| vec![]) {
        Cow::Borrowed(_) => None,
        Cow::Owned(shown) => Some(shown),
    }
}

/// The box of what [`shown_as_art`] makes of `n`.
fn measured(d: &Document, n: &Node, left: usize) -> Option<Rect> {
    let shown = shown_as_art(d, n, left)?;
    shown.layers[0].visual_bounds_with(&shown.symbol_boxes())
}

/// [`letters_box`] of `n` in `d`, with room to make the most art that one object may take.
fn letters_of(d: &Document, n: &Node) -> Option<Rect> {
    letters_box(&d.symbol_boxes(), n, &mut { MAX_LOOKED_AT })
}

/// `n` drawn smaller toward the right, and where that puts `at`.
fn in_perspective(n: &Node, at: Point) -> (Node, Point) {
    let mut n = n.clone();
    let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
    n.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment { projection, ..Default::default() }));
    let nearer = 1.0 + 0.001 * at.x;
    (n, Point::new(at.x / nearer, at.y / nearer))
}

/// Are `a` and `b` the same box?
fn same(a: Option<Rect>, b: Option<Rect>) -> bool {
    a.is_some() && b.is_some() && past_box(a, b) == 0.0 && past_box(b, a) == 0.0
}

/// The art that baking makes of a file counts where it paints past the box that the file is placed by, and
/// only in a document that has the file mounted.
#[test]
fn baked_art_past_the_box_of_a_placed_file_counts() {
    let p = placed("reach-baked", PAGE, Affine::IDENTITY);
    let mut d = mounted(&p, (Document::new(100.0, 100.0), square(40.0), PAGE));
    assert_eq!(room(&d, &node(&p)), (0.0, None), "the art of the file stays in its box");
    d.bake_placed_art(&p.key, square(120.0));
    assert_eq!(room(&d, &node(&p)), (40.0, Some(Rect::new(120.0, 40.0, 140.0, 60.0))));
    assert_eq!(room(&Document::new(200.0, 200.0), &node(&p)), (0.0, None), "a document that has not read the file");
    // Baked art with more objects and anchors than the room, which the art of the file would fit in.
    d.bake_placed_art(&p.key, Node::group(NodeId(2), (0..20).map(|_| Arc::new(square(120.0))).collect()));
    for left in [50, MAX_LOOKED_AT] {
        assert_eq!(measured(&d, &node(&p), left), Some(Rect::new(120.0, 40.0, 140.0, 60.0)), "{left}");
    }
    let rough = shown_as_art(&d, &node(&p), 50).unwrap();
    let exact = shown_as_art(&d, &node(&p), MAX_LOOKED_AT).unwrap();
    assert!(exact.layers[0].count() > rough.layers[0].count());
}

/// The room holds the art of the file wherever an object shows it, and a clipping path leaves none. Print
/// measures the art itself, and uses the room only for art that it can't make.
#[test]
fn objects_that_show_a_placed_file_leave_room_for_its_art() {
    let p = placed("reach-held", PAGE, Affine::IDENTITY);
    let mut d = mounted(&p, (Document::new(100.0, 100.0), square(120.0), PAGE));
    d.symbols.push(Symbol { name: "Placed".into(), dynamic: false, art: Arc::new(node(&p)) });
    let mut hidden = node(&p);
    hidden.visible = false;
    d.symbols.push(Symbol { name: "Hidden".into(), dynamic: false, art: Arc::new(hidden) });
    let drawn = |n: &Node| expand_live_deep(Some(&d), n).visual_bounds().unwrap();
    let group = Node::group(NodeId(701), vec![Arc::new(node(&p))]);
    let repeat = Node::new(NodeId(702), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(node(&p))], 0.0, 0.0)));
    let mut shown = vec![("a group", drawn(&group), group), ("a Repeat", drawn(&repeat), repeat)];
    let art = Rect::new(120.0, 40.0, 140.0, 60.0);
    for (what, symbol, xf) in [
        ("a moved instance", "Placed", Affine::translate((10.0, 0.0))),
        ("a scaled instance", "Placed", Affine::scale(2.0)),
        ("a turned instance", "Placed", craft_geom::rotate_deg(30.0)),
        ("an instance of a symbol whose art is hidden", "Hidden", Affine::IDENTITY),
    ] {
        let instance = Node::new(NodeId(703), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
        shown.push((what, xf.transform_rect_bbox(art), instance));
    }
    for (what, painted, n) in shown {
        let own = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
        let (reach, held) = room(&d, &n);
        let needed = past_box(Some(painted), Some(own));
        assert!(needed > 0.0 && reach >= needed - 1e-6, "{what}: {reach} pt of room, {needed} needed");
        assert!(reach < 100.0, "{what}: {reach} pt of room");
        assert!(held.is_some() && past_box(Some(painted), held) == 0.0, "{what}: {held:?} does not hold {painted:?}");
        let exact = measured(&d, &n, MAX_LOOKED_AT);
        assert!(same(exact, Some(painted)), "{what}: {exact:?}, not {painted:?}");
        let rough = measured(&d, &n, 0);
        assert!(rough.is_some() && past_box(Some(painted), rough) == 0.0, "{what}: {rough:?} does not hold {painted:?}");
    }

    let clip = Node::path(NodeId(704), shapes::rectangle(PAGE), Appearance::default());
    let clipped = Node::new(NodeId(705), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(node(&p))], clip: true });
    assert_eq!(type_reach_within(&d.symbol_boxes(), &clipped), 0.0, "a clipping path");

    // Print has the room for type, and for a symbol inside more symbols than it makes the art of.
    let graphic = super::typereach::inline_graphic(&d, "Placed");
    let (reach, held) = room(&d, &graphic);
    let of_type = measured(&d, &graphic, MAX_LOOKED_AT);
    assert!(reach >= 40.0 - 1e-6 && held.is_some(), "type: {reach} pt of room");
    assert!(of_type.is_some() && past_box(held, of_type) == 0.0, "type: {of_type:?} does not hold {held:?}");
    let instance = |symbol: &str| Node::new(NodeId(706), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let mut shown = "Placed".to_string();
    for level in 0..12 {
        let name = format!("Level {level}");
        d.symbols.push(Symbol { name: name.clone(), dynamic: false, art: Arc::new(instance(&shown)) });
        shown = name;
    }
    let deep = measured(&d, &instance(&shown), MAX_LOOKED_AT);
    assert!(deep.is_some() && past_box(Some(art), deep) == 0.0, "symbols in symbols: {deep:?} does not hold {art:?}");
    assert!(past_box(deep, Some(art)) > 0.0, "the innermost symbols count by their room");
}

/// The anchors in the art of a symbol take from what print makes to look at, as its objects do.
#[test]
fn art_with_more_anchors_than_print_makes_counts_in_its_room() {
    let p = placed("reach-anchors", PAGE, Affine::IDENTITY);
    let mut d = mounted(&p, (Document::new(100.0, 100.0), square(120.0), PAGE));
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let star = Node::path(NodeId(710), shapes::star(Point::new(50.0, 50.0), 20.0, 10.0, 150, 0.0), look);
    let art = Node::group(NodeId(711), vec![Arc::new(node(&p)), Arc::new(star)]);
    d.symbols.push(Symbol { name: "Detailed".into(), dynamic: false, art: Arc::new(art) });
    let instance = Node::new(NodeId(712), NodeKind::SymbolInstance { symbol: "Detailed".into(), xf: Affine::IDENTITY });
    let (_, held) = room(&d, &instance);
    assert_eq!(measured(&d, &instance, 200), held, "less than its 300 anchors");
    let exact = measured(&d, &instance, 1_000);
    assert!(exact.is_some() && past_box(held, exact) > 0.0, "{exact:?} is not smaller than {held:?}");

    // The first of three instances takes most of what print makes for all of them.
    let instance = Arc::new(instance);
    let group = Node::group(NodeId(713), vec![instance; 3]);
    let shown = shown_as_art(&d, &group, 400).unwrap();
    let boxes = shown.symbol_boxes();
    let copies = shown.layers[0].children().unwrap();
    for (at, expected) in [exact, held, held].into_iter().enumerate() {
        assert!(same(copies[at].visual_bounds_with(&boxes), expected), "instance {at}");
    }
}

/// The 9-slice guides of a symbol cut its paths at more anchors, which count as well.
#[test]
fn sliced_symbol_art_over_the_anchor_budget_counts_in_its_room() {
    use vectorcraft_doc::SymbolNineSlice;
    use vectorcraft_doc::pattern::art_size;

    let p = placed("reach-sliced-anchors", PAGE, Affine::IDENTITY);
    let mut d = mounted(&p, (Document::new(100.0, 100.0), square(120.0), PAGE));
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let star = Node::path(NodeId(720), shapes::star(Point::new(50.0, 50.0), 45.0, 10.0, 150, 0.0), look);
    let art = Arc::new(Node::group(NodeId(721), vec![Arc::new(node(&p)), Arc::new(star)]));
    d.symbols.push(Symbol { name: "Sliced".into(), dynamic: false, art: art.clone() });
    d.set_symbol_nine_slice("Sliced", Some(SymbolNineSlice::default()));
    let xf = Affine::scale(2.0);
    let instance = Node::new(NodeId(722), NodeKind::SymbolInstance { symbol: "Sliced".into(), xf });
    let sliced = d.place_symbol_art("Sliced", &art, xf).unwrap();
    assert!(art_size(&sliced) > art_size(&art));
    let (_, held) = room(&d, &instance);
    let rough = shown_as_art(&d, &instance, art_size(&sliced) - 1).unwrap();
    assert!(same(rough.layers[0].visual_bounds_with(&rough.symbol_boxes()), held));
    assert_eq!(rough.layers[0].count(), 4, "a group of the instance and the group with its filled box");
    let exact = shown_as_art(&d, &instance, MAX_LOOKED_AT).unwrap();
    assert!(exact.layers[0].count() > rough.layers[0].count());
}

/// Where there is no room to make the art of a placed file, the file counts in the boxes that the caller gives for
/// it too, with the effects on the file. Any other object stays as it was beside its box.
#[test]
fn objects_whose_art_is_not_made_count_for_what_they_paint_past_its_box() {
    let p = placed("reach-beside", PAGE, Affine::IDENTITY);
    let letters = super::typereach::wedge(Point::new(40.0, 100.0), true);
    let mut d = mounted(&p, (Document::new(200.0, 200.0), (*letters).clone(), PAGE));
    let mut file = node(&p);
    file.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30}), visible: true });
    let repeat = Node::new(NodeId(702), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(node(&p))], 0.0, 0.0)));
    d.layers = vec![Arc::new(file.clone()), Arc::new(repeat.clone())];
    let shown = with_outlying_files_as_art(&d, 0, &|n| letters_of(&d, n).into_iter().collect());
    let [of_file, of_repeat] = &shown.layers[..] else { panic!("expected two objects") };
    let painted: Vec<_> = of_file.children().unwrap().iter().map(|c| c.geometric_bounds()).collect();
    assert_eq!(painted, [file_art_box(&d.symbol_boxes(), &file), letters_of(&d, &file)]);
    assert!(past_box(painted[1], painted[0]) > 0.0, "the letters reach past the box of the art: {painted:?}");
    assert_eq!(of_file.appearance.effects, file.appearance.effects);
    let [_, kept] = &of_repeat.children().unwrap()[..] else { panic!("expected the filled box and the Repeat") };
    assert_eq!(**kept, repeat);
}

/// Print looks at the art in place of a file with the transparency and effects of the file. Files that it leaves
/// out, a file that other art is clipped by and one whose art stays in its box stay files.
#[test]
fn print_looks_at_the_art_of_files_that_paint_past_their_boxes() {
    let p = placed("reach-as-art", PAGE, Affine::IDENTITY);
    let d = mounted(&p, (Document::new(100.0, 100.0), square(120.0), PAGE));
    let mut dressed = node(&p);
    dressed.opacity = 0.25;
    dressed.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 5}), visible: true });
    let shown = shown_as_art(&d, &dressed, MAX_LOOKED_AT).unwrap();
    let art = &shown.layers[0];
    assert!(matches!(art.kind, NodeKind::Group { .. }), "{:?}", art.kind);
    assert_eq!((art.opacity, &art.appearance.effects), (dressed.opacity, &dressed.appearance.effects));

    let mut hidden = node(&p);
    hidden.visible = false;
    let mut template = (*d.layers[0]).clone();
    let NodeKind::Layer { children, template: on, .. } = &mut template.kind else { panic!("expected a layer") };
    children.push(Arc::new(node(&p)));
    *on = true;
    let mut clip = node(&p);
    clip.set_clipping_path(true);
    let clipped = Node::new(NodeId(705), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(40.0))], clip: true });
    for (what, n) in [("a hidden file", hidden), ("a template layer", template), ("a clipping path", clipped)] {
        assert!(shown_as_art(&d, &n, MAX_LOOKED_AT).is_none(), "{what}");
    }
    let inside = placed("reach-in-its-box", PAGE, Affine::IDENTITY);
    let d = mounted(&inside, (Document::new(100.0, 100.0), square(40.0), PAGE));
    assert!(shown_as_art(&d, &node(&inside), MAX_LOOKED_AT).is_none(), "art in the box");
}

/// A file placed in the file counts as the file shows it.
#[test]
fn art_of_a_file_in_a_placed_file_counts_past_the_box_of_both() {
    let (outer, inner) = (placed("reach-outer", PAGE, Affine::IDENTITY), placed("reach-inner", PAGE, Affine::IDENTITY));
    let d = mounted_in_file(&outer, &inner, square(120.0));
    assert_eq!(room(&d, &node(&outer)), (40.0, Some(Rect::new(0.0, 0.0, 140.0, 100.0))));
    assert_eq!(measured(&d, &node(&outer), MAX_LOOKED_AT), Some(Rect::new(120.0, 40.0, 140.0, 60.0)));
}

/// An uneven placement draws strokes at its mean scale, which can take them past the box that it stretches
/// the art to. The room holds them, those of a file in the file too.
#[test]
fn the_room_for_unevenly_placed_art_holds_its_strokes() {
    let xf = Affine::scale_non_uniform(4.0, 1.0);
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
    let line = Node::path(NodeId(1), shapes::line(Point::new(10.0, 110.0), Point::new(60.0, 110.0)), look);
    let stretched = xf.transform_rect_bbox(line.visual_bounds().unwrap());
    let p = placed("reach-uneven", PAGE, xf);
    let (outer, inner) = (placed("reach-uneven-outer", PAGE, xf), placed("reach-uneven-inner", PAGE, Affine::IDENTITY));
    let d = mounted(&p, (Document::new(100.0, 100.0), line.clone(), PAGE));
    let in_file = mounted_in_file(&outer, &inner, line);
    for (what, d, p) in [("a file", d, p), ("a file in a file", in_file, outer)] {
        let drawn = expand_live_deep(Some(&d), &node(&p)).visual_bounds();
        assert!(past_box(drawn, Some(stretched)) > 0.0, "{what}: the stroke passes the stretched box");
        let (reach, held) = room(&d, &node(&p));
        assert!(reach >= past_box(drawn, Some(p.bounds())) - 1e-6, "{what}: {reach} pt of room for {drawn:?}");
        assert!(held.is_some() && past_box(drawn, held) == 0.0, "{what}: {held:?} does not hold {drawn:?}");
        let exact = measured(&d, &node(&p), MAX_LOOKED_AT);
        assert!(same(exact, drawn), "{what}: {exact:?}, not {drawn:?}");
    }
}

/// Letters that paint past the box of a file, as the spikes of their strokes do, count in the room as
/// they do outside a file. They do not count in the box of its fills and strokes.
#[test]
fn letters_in_a_placed_file_leave_the_room_that_they_leave_outside_one() {
    let letters = super::typereach::wedge(Point::new(40.0, 100.0), true);
    let plain = Document::new(200.0, 200.0);
    let frame = letters.visual_bounds_with(&plain.symbol_boxes()).unwrap();
    let outside = type_reach_within(&plain.symbol_boxes(), &letters);
    assert!(outside > 0.0);
    let p = placed("reach-letters", frame, Affine::IDENTITY);
    let d = mounted(&p, (Document::new(200.0, 200.0), (*letters).clone(), frame));
    let (reach, held) = room(&d, &node(&p));
    assert!((reach - outside).abs() < 1e-6, "{reach} pt of room in the file, {outside} outside");
    assert_eq!(held, None);
}

/// The letters in a placed file count where the file is placed, also in the groups, the symbols and the files that
/// it shows. Those that do not show, and those in a clip group, do not count.
#[test]
fn letters_in_a_placed_file_count_where_it_places_them() {
    let letters = super::typereach::wedge(Point::new(40.0, 100.0), true);
    let plain = Document::new(200.0, 200.0);
    let xf = Affine::translate((30.0, 0.0)) * Affine::scale(2.0);
    let placed_letters = |n: &Node| letters_of(&plain, n).map(|b| xf.transform_rect_bbox(b));
    let want = placed_letters(&letters);
    assert!(want.is_some());
    let group =
        |letters: &Arc<Node>, clip: bool| Node::new(NodeId(730), NodeKind::Group { children: vec![Arc::new(square(40.0)), letters.clone()], clip });
    let mut hidden = group(&letters, false);
    hidden.visible = false;
    let clear = Node { opacity: 0.0, ..group(&letters, false) };
    let (tilted, _) = in_perspective(&letters, Point::ZERO);
    let want_tilted = placed_letters(&tilted);
    assert!(want_tilted.is_some() && want_tilted != want);
    let mut file = Document::new(100.0, 100.0);
    file.symbols.push(Symbol { name: "Letters".into(), dynamic: false, art: letters.clone() });
    let instance = Node::new(NodeId(731), NodeKind::SymbolInstance { symbol: "Letters".into(), xf: Affine::IDENTITY });
    let cases = [
        ("a group", group(&letters, false), want),
        ("a symbol", group(&Arc::new(instance.clone()), false), want),
        ("hidden art", hidden, None),
        ("art at 0% opacity", clear, None),
        ("a clip group", group(&letters, true), None),
        ("type in perspective", group(&Arc::new(tilted), false), want_tilted),
    ];
    for (what, art, want) in cases {
        let p = placed("reach-letters-in-art", PAGE, xf);
        let d = mounted(&p, (file.clone(), art, PAGE));
        assert_eq!(letters_of(&d, &node(&p)), want, "{what}");
    }
    let (outer, inner) = (placed("reach-letters-outer", PAGE, xf), placed("reach-letters-inner", PAGE, Affine::IDENTITY));
    let d = mounted_in_file(&outer, &inner, (*letters).clone());
    assert_eq!(letters_of(&d, &node(&outer)), want, "a file in a file");
    assert_eq!(letters_of(&plain, &node(&outer)), None, "a document that has not read the file");

    // The art of a symbol in the file is made once, with what is left for the caller's objects. With nothing left the
    // letters count in the room for them.
    let (hanging, _, glyphs) = super::typereach::hanging();
    file.symbols[0].art = Arc::new(hanging);
    let want = Some(xf.transform_rect_bbox(glyphs));
    let p = placed("reach-letters-in-symbol", PAGE, xf);
    let d = mounted(&p, (file, instance, PAGE));
    let boxes = d.symbol_boxes();
    let mut left = MAX_LOOKED_AT;
    let letters = letters_box(&boxes, &node(&p), &mut left);
    assert!(same(letters, want), "{letters:?}, not {want:?}");
    let once = left;
    assert!(once < MAX_LOOKED_AT, "the art comes off what is left");
    assert_eq!((letters_box(&boxes, &node(&p), &mut left), left), (letters, once), "the next place of the file");
    let room = letters_box(&d.symbol_boxes(), &node(&p), &mut 0);
    assert!(past_box(want, room) == 0.0 && past_box(room, want) > 0.0, "{room:?} is no room for {want:?}");
}

/// The letters in a symbol or a live object count where it draws them, also in a symbol that it shows. They count in
/// the room round the object where there is no room to make its art, in perspective and for type that clips other
/// art. An object that no letters pass counts for none.
#[test]
fn letters_in_symbols_and_live_objects_count_where_they_are_drawn() {
    let (text, area, glyphs) = super::typereach::hanging();
    let mut d = Document::new(200.0, 200.0);
    let instance = |symbol: &str, xf| Node::new(NodeId(750), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
    let symbol = |name: &str, art: Node| Symbol { name: name.into(), dynamic: false, art: Arc::new(art) };
    let (inner, outer) = (Affine::translate((5.0, 0.0)), Affine::translate((30.0, 10.0)) * Affine::scale(2.0));
    d.symbols = vec![symbol("Letters", text.clone()), symbol("Outer", instance("Letters", inner)), symbol("Square", square(40.0))];
    assert!(same(text.visual_bounds(), Some(area)) && same(letters_of(&d, &text), Some(glyphs)));

    let repeat = RepeatSpec::grid(vec![Arc::new(text.clone())], 10.0, 10.0);
    // Three copies each way, 10 pt apart as the area of the type measures them. All the art of a live object counts.
    let first = area.union(glyphs);
    let last = first + 2.0 * craft_geom::Vec2::new(area.width() + 10.0, area.height() + 10.0);
    for (what, n, want) in [
        ("an instance", instance("Letters", outer), outer.transform_rect_bbox(glyphs)),
        ("an instance of a symbol that shows one", instance("Outer", outer), (outer * inner).transform_rect_bbox(glyphs)),
        ("a Repeat", Node::new(NodeId(751), NodeKind::Repeat(repeat)), first.union(last)),
    ] {
        let exact = letters_of(&d, &n);
        assert!(same(exact, Some(want)), "{what}: {exact:?}, not {want:?}");
        let room = letters_box(&d.symbol_boxes(), &n, &mut 0);
        assert!(past_box(Some(want), room) == 0.0 && past_box(room, Some(want)) > 0.0, "{what}: {room:?} is no room for {want:?}");
    }

    // The lower left corner of the glyph is left of the area. The spike of a mitered stroke on the glyph ends 28 pt
    // past the tip at (110, 90).
    let (corner, spike) = (Point::new(glyphs.x0, 100.0), Point::new(130.0, 90.0));
    let clip = Node::new(NodeId(752), NodeKind::Group { children: vec![Arc::new(text.clone()), Arc::new(square(70.0))], clip: true });
    let (tilted, tilted_spike) = in_perspective(&super::typereach::wedge(Point::new(40.0, 100.0), true), spike);
    let (instance_in_perspective, tilted_corner) = in_perspective(&instance("Letters", Affine::IDENTITY), corner);
    for (what, n, drawn) in [
        ("type in perspective", tilted, tilted_spike),
        ("an instance in perspective", instance_in_perspective, tilted_corner),
        ("type that clips", clip, corner),
    ] {
        let own = n.visual_bounds_with(&d.symbol_boxes());
        let letters = letters_of(&d, &n);
        assert!(own.is_some_and(|b| !b.contains(drawn)), "{what}: {own:?} holds {drawn:?}");
        assert!(letters.is_some_and(|b| b.contains(drawn)) && past_box(own, letters) == 0.0, "{what}: {letters:?}, {drawn:?}");
    }
    for (what, n) in [("a path", square(40.0)), ("a symbol without type", instance("Square", outer))] {
        assert_eq!(letters_of(&d, &n), None, "{what}");
    }
}

/// The art made to find the letters in symbols comes off what is left, so symbols that each show the one before
/// them twice are not followed to the end. Their letters count in the room round them then.
#[test]
fn letters_in_symbols_that_double_at_each_level_take_no_more_than_is_left() {
    let (text, _, glyphs) = super::typereach::hanging();
    let mut d = Document::new(200.0, 200.0);
    let instance = |symbol: &str| Node::new(NodeId(760), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    d.symbols.push(Symbol { name: "Level 0".into(), dynamic: false, art: Arc::new(text) });
    for level in 1..=25 {
        let below = Arc::new(instance(&format!("Level {}", level - 1)));
        let twice = vec![below.clone(), below];
        d.symbols.push(Symbol { name: format!("Level {level}"), dynamic: false, art: Arc::new(Node::group(NodeId(761), twice)) });
    }
    for (level, exact) in [(3, true), (25, false)] {
        let mut left = 1_000;
        let letters = letters_box(&d.symbol_boxes(), &instance(&format!("Level {level}")), &mut left);
        assert_eq!(same(letters, Some(glyphs)), exact, "level {level}: {letters:?}");
        assert!(past_box(Some(glyphs), letters) == 0.0, "level {level}: {letters:?} does not hold {glyphs:?}");
        assert_eq!(left > 10, exact, "level {level}: {left} left");
    }
}

/// A line at the left side of [`PAGE`], drawn with `brush`.
fn line_at_the_side(brush: Option<&str>) -> Node {
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = brush.map(str::to_owned);
    Node::path(NodeId(770), shapes::line(Point::new(1.0, 40.0), Point::new(1.0, 60.0)), look)
}

/// Brush art shows where a stroke with a brush does: in an inline graphic and on the frame of type too, and not where
/// it is hidden or outside a clipping path. A symbol shows its art also when the root of that art is hidden, and the
/// steps of a blend draw what is hidden in its keys. Until a document mounts a file that it has read, the file can hold
/// some.
#[test]
fn brush_art_shows_where_a_stroke_with_a_brush_does() {
    use vectorcraft_doc::TextKind;

    let brushed = || Arc::new(line_at_the_side(Some("3 pt. Round")));
    let hidden = Arc::new(Node { visible: false, ..line_at_the_side(Some("3 pt. Round")) });
    let mut d = Document::new(200.0, 200.0);
    d.symbols.push(Symbol { name: "Brushed".into(), dynamic: false, art: brushed() });
    d.symbols.push(Symbol { name: "Hidden".into(), dynamic: false, art: hidden.clone() });
    let instance = Node::new(NodeId(774), NodeKind::SymbolInstance { symbol: "Hidden".into(), xf: Affine::IDENTITY });
    let clip = |members: [Arc<Node>; 2]| Node::new(NodeId(772), NodeKind::Group { children: members.to_vec(), clip: true });
    let compound = NodeKind::Compound { children: vec![brushed()], rule: craft_geom::FillRule::NonZero };
    let blend =
        |key: Node| Node::new(NodeId(776), NodeKind::Blend { children: vec![Arc::new(key.clone()), Arc::new(key)], spec: Default::default() });
    let group_of = |member: &Arc<Node>| Node::group(NodeId(775), vec![member.clone()]);
    let mut unstroked = line_at_the_side(Some("3 pt. Round"));
    unstroked.appearance.stroke_mut().unwrap().visible = false;
    let (mut framed, ..) = super::typereach::hanging();
    assert!(!draws_brush_art(&d.symbol_boxes(), &framed), "type");
    let NodeKind::Text(t) = &mut framed.kind else { panic!("expected type") };
    assert!(matches!(t.kind, TextKind::Area { .. }));
    t.type_path_paint = Some(Box::new((*brushed().appearance).clone()));
    for (what, n, want) in [
        ("an inline graphic", (*super::typereach::inline_graphic(&d, "Brushed")).clone(), true),
        ("the frame of type", framed, true),
        ("a clipping path", clip([brushed(), Arc::new(square(40.0))]), true),
        ("a line in a clip group", clip([Arc::new(square(40.0)), brushed()]), false),
        ("a path of a compound path", Node::new(NodeId(773), compound), false),
        ("a hidden line", group_of(&hidden), false),
        ("the hidden art of a symbol", instance, true),
        ("the hidden keys of a blend", blend((*hidden).clone()), true),
        ("a hidden line in the keys of a blend", blend(group_of(&hidden)), true),
        ("the hidden strokes of the keys of a blend", blend(unstroked.clone()), true),
        ("a hidden stroke", unstroked, false),
        ("the hidden plain keys of a blend", blend(Node { visible: false, ..line_at_the_side(None) }), false),
    ] {
        assert_eq!(draws_brush_art(&d.symbol_boxes(), &n), want, "{what}");
    }

    let p = placed("reach-brushed-unmounted", PAGE, Affine::IDENTITY);
    let d = mounted(&p, (Document::new(100.0, 100.0), line_at_the_side(None), PAGE));
    assert!(!draws_brush_art(&d.symbol_boxes(), &node(&p)), "a file without a brush");
    let mut unmounted = Document::new(200.0, 200.0);
    unmounted.images = d.images.clone();
    assert!(p.art_read(Some(&unmounted)).0.is_some(), "the file is read");
    assert!(draws_brush_art(&unmounted.symbol_boxes(), &node(&p)), "a file that is not mounted");
}

/// The files that an object shows leave room for their brush art: those in a symbol and in an inline graphic, and the
/// brushes in the symbols and the files of a file too. Files without a brush leave none, also where their letters
/// paint past their boxes.
#[test]
fn only_files_with_a_brush_leave_room_for_brush_art() {
    let line = line_at_the_side;
    let brushed = || line(Some("3 pt. Round"));
    let (p, inner) = (placed("reach-brushed", PAGE, Affine::IDENTITY), placed("reach-brushed-inner", PAGE, Affine::IDENTITY));
    let mut file = Document::new(100.0, 100.0);
    file.symbols.push(Symbol { name: "Brushed".into(), dynamic: false, art: Arc::new(brushed()) });
    let instance = |symbol: &str| Node::new(NodeId(771), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let (letters, ..) = super::typereach::hanging();
    let of = |art: Node| mounted(&p, (file.clone(), art, PAGE));
    for (what, mut d, has_brush) in [
        ("a brushed line", of(brushed()), true),
        ("a symbol with a brushed line", of(instance("Brushed")), true),
        ("a file with a brushed line", mounted_in_file(&p, &inner, brushed()), true),
        ("a plain line", of(line(None)), false),
        ("letters past the box", of(letters.clone()), false),
        ("a file with letters past its box", mounted_in_file(&p, &inner, letters), false),
    ] {
        d.symbols.push(Symbol { name: "Placed".into(), dynamic: false, art: Arc::new(node(&p)) });
        let graphic = (*super::typereach::inline_graphic(&d, "Placed")).clone();
        let boxes = d.symbol_boxes();
        for (holder, n) in [("the file", node(&p)), ("a symbol", instance("Placed")), ("an inline graphic", graphic)] {
            let (reach, all) = (file_brush_reach(&boxes, &n), type_reach_within(&boxes, &n));
            assert_eq!(reach, if has_brush { all } else { 0.0 }, "{what}, in {holder}");
            assert!(!has_brush || reach > 0.0, "{what}, in {holder}");
            assert_eq!(draws_brush_art(&boxes, &n), has_brush, "{what}, in {holder}");
        }
    }
}

/// The files in the tiles of all the patterns are measured with one allowance. A file whose art takes more than an
/// object may take counts in its room, and the files in the patterns after it still count where their art is.
#[test]
fn a_large_file_in_one_pattern_leaves_room_to_measure_those_in_others() {
    use vectorcraft_doc::PatternDef;

    let (large, small) = (placed("reach-tile-large", PAGE, Affine::IDENTITY), placed("reach-tile-small", PAGE, Affine::IDENTITY));
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let star = Node::path(NodeId(740), shapes::star(Point::new(150.0, 50.0), 20.0, 10.0, 1000, 0.0), look);
    let star = Arc::new(star);
    let stars = Node::group(NodeId(742), vec![star; 60]);
    assert!(vectorcraft_doc::pattern::art_size(&stars) > MAX_LOOKED_AT);
    let page = || Document::new(100.0, 100.0);
    let mut d = mounted_all(vec![(&large, (page(), stars, PAGE)), (&small, (page(), square(120.0), PAGE))]);
    d.symbols.push(Symbol { name: "Small".into(), dynamic: false, art: Arc::new(node(&small)) });
    let instance = Node::new(NodeId(741), NodeKind::SymbolInstance { symbol: "Small".into(), xf: Affine::IDENTITY });
    d.patterns = vec![PatternDef::new("Large", vec![Arc::new(node(&large))]), PatternDef::new("Small", vec![Arc::new(instance.clone())])];
    crate::file_reach::measure_tiles(&mut d);
    let (_, room_of_large) = room(&d, &node(&large));
    assert_eq!(d.patterns[0].file_art, room_of_large);
    let (_, room_of_small) = room(&d, &instance);
    let art = Some(Rect::new(120.0, 40.0, 140.0, 60.0));
    assert!(past_box(room_of_small, art) > 0.0, "{room_of_small:?} is no larger than the art");
    assert_eq!(d.patterns[1].file_art, art);
}

/// The letters in the files of a tile count where they pass the boxes of the files, so that the copy after a cell is
/// drawn for the letters that it paints into the cell. Those of a file in an inline graphic count with the room for
/// them. Letters in the box of their file add nothing.
#[test]
fn letters_in_the_files_of_a_tile_count_past_the_boxes_of_the_files() {
    use vectorcraft_doc::PatternDef;

    let (text, area, glyphs) = super::typereach::hanging();
    // The box of a file starts 5 pt inside the tile.
    let place = Affine::translate((5.0, area.y0));
    let (hanging, inside) = (placed("reach-tile-hanging", area, place), placed("reach-tile-inside", area.union(glyphs), place));
    let file = || Document::new(200.0, 200.0);
    let mut d = mounted_all(vec![(&hanging, (file(), text.clone(), area)), (&inside, (file(), text, area.union(glyphs)))]);
    let letters = glyphs - area.origin().to_vec2() + craft_geom::Vec2::new(5.0, area.y0);
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let round_them = Node::path(NodeId(784), shapes::rectangle(letters.inflate(1.0, 1.0)), look);
    let both = Node::group(NodeId(785), vec![Arc::new(round_them), Arc::new(node(&hanging))]);
    for (name, art) in [("Hanging", node(&hanging)), ("Both", both)] {
        d.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
    }
    let instance = |symbol: &str| Node::new(NodeId(780), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let clip = Node::path(NodeId(781), shapes::rectangle(hanging.bounds()), Appearance::default());
    let clipped = Node::new(NodeId(782), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(node(&hanging))], clip: true });
    let hidden = Node { visible: false, ..node(&hanging) };
    // The graphic starts 5 pt inside the tile too, and the letters hang 20 pt past it.
    let mut in_type = (*super::typereach::inline_graphic(&d, "Hanging")).clone();
    let own = in_type.visual_bounds_with(&d.symbol_boxes()).unwrap();
    let NodeKind::Text(t) = &mut in_type.kind else { panic!("expected type") };
    t.xf = Affine::translate((5.0 - own.x0, 0.0)) * t.xf;
    let (reach, _) = room(&d, &in_type);
    assert!(reach >= 20.0, "{reach}");
    let in_type_room = in_type.visual_bounds_with(&d.symbol_boxes()).map(|b| b.inflate(reach, reach));
    for (what, n, want) in [
        ("a file", node(&hanging), Some(letters)),
        ("a file in a group", Node::group(NodeId(783), vec![Arc::new(node(&hanging))]), Some(letters)),
        ("a file in a symbol", instance("Hanging"), Some(letters)),
        ("a file in a symbol whose other art is round the letters", instance("Both"), Some(letters)),
        ("a file in an inline graphic", in_type, in_type_room),
        ("a file whose box holds its letters", node(&inside), None),
        ("a file in a clip group", clipped, None),
        ("a hidden file", hidden, None),
    ] {
        d.patterns = vec![PatternDef::new("Letters", vec![Arc::new(n)])];
        d.patterns[0].tile = PAGE;
        crate::file_reach::measure_tiles(&mut d);
        let found = d.patterns[0].file_art;
        assert!(found == want || same(found, want), "{what}: {found:?}, not {want:?}");
        let after = craft_geom::Vec2::new(PAGE.width(), 0.0);
        assert_eq!(d.patterns[0].offsets_covering(PAGE).contains(&after), want.is_some(), "{what}");
    }
}
