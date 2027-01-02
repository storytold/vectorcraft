//! Live effects in the art of placed files, which an export applies as it applies those of the document.

use super::*;

/// The page of the files ([`placed_in`]).
const PAGE: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);

/// What shows a placed document in a document, given that document.
type Hold = fn(&mut Document, Node) -> Node;

/// What makes an object that holds the art it is given.
type Holder = fn(Node) -> Node;

fn as_it_is(_: &mut Document, n: Node) -> Node {
    n
}

fn in_a_symbol(d: &mut Document, n: Node) -> Node {
    add_symbol(d, "Placed", n);
    instance(702, "Placed", Affine::IDENTITY)
}

fn in_a_mask(_: &mut Document, n: Node) -> Node {
    masked_square(702, n, false)
}

fn in_a_tile(d: &mut Document, n: Node) -> Node {
    d.patterns.push(vectorcraft_doc::PatternDef::new("Placed", vec![Arc::new(n)]));
    patterned(704, "Placed")
}

/// A level line of 200 pt with a Scatter brush that draws `n` at 50 and 150 pt along it, if `n` is as wide as
/// [`PAGE`].
fn in_a_brush(d: &mut Document, n: Node) -> Node {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let kind = BrushKind::Scatter(Scatter { art: n, ..Default::default() });
    vectorcraft_brush::store(d, &[Brush { name: "Placed".into(), kind }]);
    let path = shapes::line(Point::new(100.0, 200.0), Point::new(300.0, 200.0));
    let mut line = Node::path(NodeId(705), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    line.appearance.stroke_mut().unwrap().brush = Some("Placed".into());
    line
}

fn with_an_empty_frame(_: &mut Document, mut n: Node) -> Node {
    let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
    p.width = 0.0;
    n
}

/// A square as large as [`PAGE`], clipped by `n`.
fn as_a_clipping_path(_: &mut Document, n: Node) -> Node {
    let clipped = Node::path(NodeId(707), shapes::rectangle(PAGE), Appearance::default_art());
    Node::new(NodeId(706), NodeKind::Group { children: vec![Arc::new(n), Arc::new(clipped)], clip: true })
}

/// A document whose layer starts with what `hold` makes of the file `key` placed by `xf`, and the placed
/// document itself.
fn showing(key: &str, xf: Affine, read: (Document, Node), hold: impl FnOnce(&mut Document, Node) -> Node) -> (Document, Node) {
    let mut d = doc_with(Node::group(NodeId(700), vec![]));
    let placed = placed_in(&mut d, key, 701, xf, read);
    let shown = hold(&mut d, placed.clone());
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, shown).unwrap();
    (d, placed)
}

/// A file without resources that shows `art`.
fn file_of(art: Node) -> (Document, Node) {
    (Document::new(100.0, 100.0), art)
}

/// A file that shows what `hold` makes of another one with the art `art`, placed by `xf`. Mounting it as
/// `outer` reads the inner one again, under a name of its own.
fn file_in_file(outer: &str, xf: Affine, art: &Node, hold: impl FnOnce(Node) -> Node) -> (Document, Node) {
    let mut file = Document::new(100.0, 100.0);
    let key = format!("{outer}-inner");
    let inner = placed_in(&mut file, &key, 950, xf, file_of(art.clone()));
    let NodeKind::PlacedDocument(p) = &inner.kind else { panic!("a placed document") };
    let mounted = PlacedDocument { key: format!("placed:{outer}/{key}"), ..(**p).clone() };
    let read = (Document::new(100.0, 100.0), Node::group(NodeId(0), vec![Arc::new(art.clone())]), PAGE);
    vectorcraft_doc::placed_document::prime(&mounted, file.images[&key].bytes.clone(), read);
    (file, hold(inner))
}

/// The effects in a placed file are applied at the size of the file and placed with it, wherever an export
/// shows it.
#[test]
fn effects_in_a_placed_file_are_baked_wherever_it_shows() {
    let holds: [(&str, Hold); _] =
        [("a layer", as_it_is), ("a symbol", in_a_symbol), ("a mask", in_a_mask), ("a pattern tile", in_a_tile), ("the art of a brush", in_a_brush)];
    let turned = Affine::translate((30.0, 40.0)) * craft_geom::rotate_deg(30.0) * Affine::scale_non_uniform(2.0, 0.5);
    for (place, hold) in holds {
        for xf in [Affine::IDENTITY, turned] {
            let (d, n) = showing("effects-baked", xf, file_of(moved_square(900)), hold);
            let scoped = vectorcraft_brush::with_placed_brushes(&d);
            for placing in [None, Some((true, u64::MAX, ALL))] {
                let out = bake(&scoped, placing).unwrap();
                let want = xf.transform_rect_bbox(MOVED);
                assert_boxes(&written_boxes(&out, &n), &[want], &format!("in {place}, placed by {xf:?}, placing {placing:?}"));
            }
        }
    }
}

/// A file that only a brush shows draws, and the export warns when it does not fit, only where a stroke with the
/// brush paints.
#[test]
fn a_file_in_the_art_of_a_brush_draws_where_a_stroke_paints() {
    const KEY: &str = "effects-in-a-brush";
    let (d, _) = showing(KEY, Affine::IDENTITY, file_of(moved_square(900)), in_a_brush);
    let (mut hidden, mut clear, mut zero_width, mut plain) = (d.clone(), d.clone(), d.clone(), d.clone());
    hidden.node_mut(NodeId(705)).unwrap().appearance.stroke_mut().unwrap().visible = false;
    clear.node_mut(NodeId(705)).unwrap().appearance.stroke_mut().unwrap().opacity = 0.0;
    zero_width.node_mut(NodeId(705)).unwrap().appearance.stroke_mut().unwrap().width = 0.0;
    plain.node_mut(NodeId(705)).unwrap().appearance.stroke_mut().unwrap().brush = None;
    for (what, d, draws) in [
        ("a stroke", d, true),
        ("a hidden stroke", hidden, false),
        ("a clear stroke", clear, false),
        ("a stroke without a width", zero_width, false),
        ("no brush", plain, false),
    ] {
        let drawn = drawn_files(&vectorcraft_brush::with_placed_brushes(&d), ALL);
        assert_eq!(drawn, HashSet::from_iter(draws.then(|| KEY.to_owned())), "{what}");
    }
}

/// A stroke reaches as far as an effect moves the art of a file in its brush.
#[test]
fn a_brushed_stroke_reaches_as_far_as_the_art_of_a_file_in_its_brush() {
    let mut far = moved_square(900);
    far.appearance.effects = vec![fx("distort.transform", json!({"moveH": 200}))];
    let (d, _) = showing("effects-reach-from-a-brush", Affine::IDENTITY, file_of(far), in_a_brush);
    let out = bake_document(&vectorcraft_brush::with_placed_brushes(&d)).unwrap();
    let (symbols, brushes) = (out.symbol_boxes(), vectorcraft_brush::BrushLookup::default());
    let reach = BrushArtBaker::default().reach(&symbols, &brushes, out.node(NodeId(705)).unwrap());
    // The last copy has the middle of the page 50 pt before the end of the line, and the square, with its stroke
    // of 1 pt, ends 170.5 pt to the right of that middle. The box of the line can end up to 0.5 pt past it.
    assert!((reach - 120.25).abs() < 0.5, "{reach}");
}

/// Art that an effect in a placed file moves into the next tile brings the copy before a cell into that cell. A
/// document that is baked already is measured again.
#[test]
fn copies_of_a_tile_follow_the_art_of_its_placed_files() {
    fn in_a_group(_: &mut Document, n: Node) -> Node {
        Node::group(NodeId(703), vec![Arc::new(n)])
    }
    let holds: [(&str, Hold); _] = [("a file", as_it_is), ("a group", in_a_group), ("a symbol instance", in_a_symbol)];
    let before = craft_geom::Vec2::new(-PAGE.width(), 0.0);
    for (what, hold) in holds {
        let mut square = moved_square(900);
        for moves in [true, false] {
            let (mut d, _) = showing("effects-tile-reach", Affine::IDENTITY, file_of(square.clone()), |d, n| {
                let art = hold(d, n);
                in_a_tile(d, art)
            });
            d.patterns[0].tile = PAGE;
            let first = bake_document(&d).unwrap();
            let mut again = first.clone();
            again.patterns[0].file_art = Some(Rect::ZERO);
            let again = bake_document(&again).unwrap();
            for (pass, out) in [("first", first), ("second", again)] {
                let def = out.pattern("Placed").unwrap();
                // The square has a stroke of 1 pt.
                let measured = def.file_art.is_some_and(|b| near_rect(b, MOVED.inflate(0.5, 0.5)));
                assert_eq!((measured, def.file_art.is_some()), (moves, moves), "{what}, {pass} bake: {:?}", def.file_art);
                assert_eq!(def.offsets_covering(PAGE).contains(&before), moves, "{what}, {pass} bake");
            }
            square.appearance.effects.clear();
        }
    }
}

/// The effects in a file that is placed in a placed file are baked too.
#[test]
fn effects_in_a_file_placed_in_a_placed_file_are_baked() {
    let (outer, inner) = (Affine::translate((5.0, 0.0)) * Affine::scale(2.0), Affine::translate((30.0, 40.0)) * Affine::scale(0.5));
    let (d, n) = showing("effects-outer", outer, file_in_file("effects-outer", inner, &moved_square(900), |n| n), as_it_is);
    let out = bake_document(&d).unwrap();
    assert_boxes(&written_boxes(&out, &n), &[(outer * inner).transform_rect_bbox(MOVED)], "the art of the inner file");
}

/// The opacity masks in a file and the tiles of its patterns are baked for an export that writes them.
#[test]
fn masks_and_pattern_tiles_of_a_placed_file_are_baked_when_they_are_written() {
    const KEY: &str = "effects-in-parts";
    let mut file = Document::new(100.0, 100.0);
    file.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(902))]));
    let masked = masked_square(900, moved_square(901), false);
    let art = Node::group(NodeId(899), vec![Arc::new(masked), Arc::new(patterned(903, "Tile"))]);
    let (d, _) = showing(KEY, Affine::IDENTITY, (file, art), as_it_is);
    for (masks, tiles) in [(true, true), (true, false), (false, true), (false, false)] {
        let out = bake(&d, Some((true, u64::MAX, WrittenLayers { masks, tiles, ..ALL }))).unwrap();
        let art = out.placed_art_of(KEY).unwrap();
        let mask = mask_art(find(&art, 900).unwrap()).1.is_some_and(|b| near_rect(b, MOVED));
        let Paint::Pattern { pattern, .. } = find(&art, 903).unwrap().appearance.fill_paint() else { panic!("a pattern") };
        assert_eq!((mask, tile_moved(&out, &pattern)), (masks, tiles), "masks written: {masks}, tiles written: {tiles}");
    }
}

/// An export that leaves opacity masks out still bakes the other art of placed files.
#[test]
fn an_export_that_writes_layers_differently_bakes_placed_files() {
    const KEY: &str = "effects-by-layer";
    let masked = masked_square(911, moved_square(912), false);
    let art = vec![Arc::new(distorted_repeater(900)), Arc::new(moved_square(910)), Arc::new(masked)];
    let (d, n) = showing(KEY, Affine::IDENTITY, file_of(Node::group(NodeId(899), art)), as_it_is);
    let out = bake_document_placing_symbols_by_layer(&d, true, &|_| WrittenLayers::default()).unwrap();
    assert!(!found(&out, &n), "the Repeater is distorted");
    let art = out.placed_art_of(KEY).unwrap();
    let boxes = [find(&art, 910).and_then(Node::geometric_bounds), mask_art(find(&art, 911).unwrap()).1];
    assert_eq!(boxes.map(|b| b.is_some_and(|b| near_rect(b, MOVED))), [true, false]);
}

/// With room for one distorted Repeater, the one in a placed file takes it only where the export writes the
/// hidden object or the mask that shows the file in its layer. Elsewhere that of the document does.
#[test]
fn a_placed_repeater_is_charged_only_where_its_layer_has_it_written() {
    for in_mask in [false, true] {
        for written in [false, true] {
            let own = distorted_repeater(910);
            let mut d = doc_with(own.clone());
            let first = d.layers[0].id;
            let second = d.add_layer(None);
            let file = placed_repeater(&mut d, "repeater-by-layer", 701, Affine::IDENTITY);
            let holder = if in_mask { masked_square(702, file.clone(), false) } else { Node { visible: false, ..file.clone() } };
            d.insert(Some(if written { first } else { second }), 1, holder).unwrap();
            let room = repeater_cost(&d, &own);
            let layers = |l: &Node| WrittenLayers { hidden_objects: !in_mask && l.id == first, masks: in_mask && l.id == first, ..ALL };
            let out = with_repeater_allowance(room, || bake_document_placing_symbols_by_layer(&d, true, &layers)).unwrap();
            let own_live = matches!(out.node(own.id).unwrap().kind, NodeKind::Repeat(_));
            assert_eq!((own_live, found(&out, &file)), (written, !written), "in a mask: {in_mask}, written: {written}");
        }
    }
}

/// The tiles of a file's patterns are baked also where only the art of a brush paints with them: a brush of the
/// document that shows the file, or one of the file itself.
#[test]
fn pattern_tiles_of_a_placed_file_in_brush_art_are_baked() {
    const KEY: &str = "pattern-in-brush-file";
    for of_the_file in [false, true] {
        let mut file = Document::new(100.0, 100.0);
        file.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(902))]));
        let art = patterned(903, "Tile");
        let (art, hold): (Node, Hold) = if of_the_file { (in_a_brush(&mut file, art), as_it_is) } else { (art, in_a_brush) };
        let (d, _) = showing(KEY, Affine::IDENTITY, (file, art), hold);
        let out = bake_document_placing_symbols(&vectorcraft_brush::with_placed_brushes(&d), true, ALL).unwrap();
        assert!(tile_moved(&out, &format!("{}Tile", out.placed_prefix(KEY))), "a brush of the file: {of_the_file}");
    }
}

/// A writer that applies the effects in placed files itself gets their art as it is. Only a file with a
/// distorted Repeater is baked for it.
#[test]
fn a_writer_that_applies_effects_gets_a_placed_file_as_it_is() {
    const KEY: &str = "effects-left-to-the-writer";
    let with_repeater = Node::group(NodeId(899), vec![Arc::new(moved_square(950)), Arc::new(distorted_repeater(900))]);
    for (art, baked) in [(moved_square(950), false), (with_repeater, true)] {
        let (d, _) = showing(KEY, Affine::IDENTITY, file_of(art), as_it_is);
        let out = bake_document_without_masks(&d).unwrap();
        assert_eq!(out.baked_placed_art(KEY).is_some(), baked);
    }
}

/// A file keeps its own art where baking makes too many objects of it for a writer. The export warns of
/// that when the file draws.
#[test]
fn a_placed_file_too_large_when_baked_counts_as_art_left_out() {
    const KEY: &str = "effects-too-large";
    for (shown, counted) in [(true, 1), (false, 0)] {
        let (d, _) = showing(KEY, Affine::IDENTITY, file_of(moved_square(900)), as_it_is);
        let mut d = d.with_placed_art().into_owned();
        let mut files = PlacedFiles::of(&d, &[], FileBake { masks: true, effects: true });
        files.too_many = 1;
        let drawn = std::mem::take(&mut files.drawn);
        assert_eq!(drawn.len(), 1, "the file draws");
        let before = art_left_out();
        assert!(!files.bake(&mut d, drawn, FilePass::Effects { shown }, None).0);
        assert_eq!(art_left_out() - before, counted, "the file draws: {shown}");
        assert!(d.baked_placed_art(KEY).is_none());
    }
}

/// A file with an effect that cannot be applied whole is named for the warning of the export.
#[test]
fn a_placed_file_with_an_effect_left_incomplete_is_named() {
    const KEY: &str = "effects-incomplete";
    let mut art = moved_square(900);
    let named = |art: &Node| resources_left_incomplete(&showing(KEY, Affine::IDENTITY, file_of(art.clone()), as_it_is).0, ALL).files;
    assert_eq!(named(&art), HashSet::new());
    art.appearance.effects.insert(0, fx("plugin.test.effects.absent", json!({})));
    assert_eq!(named(&art), HashSet::from([KEY.to_owned()]));
}

/// An incomplete effect in a placed file counts for the export's warning where the file draws.
#[test]
fn only_a_drawn_file_counts_for_the_incomplete_bake_warning() {
    let mut art = moved_square(900);
    art.appearance.effects.insert(0, fx("plugin.test.effects.absent", json!({})));
    for (opacity, counted) in [(0.0, 0), (1.0, 1)] {
        let (d, _) = showing("effects-incomplete-warning", Affine::IDENTITY, file_of(art.clone()), |_, n| Node { opacity, ..n });
        let before = crate::incomplete_bakes();
        assert!(bake_document_placing_symbols(&d, true, ALL).is_some());
        assert_eq!(crate::incomplete_bakes() - before, counted, "placement opacity: {opacity}");
    }
}

/// The patterns that only a placed file paints with are among those that the document draws once its files
/// are mounted, unless the frame that the file is placed by is empty or the file is a clipping path.
#[test]
fn the_patterns_of_placed_files_are_drawn() {
    const KEY: &str = "patterns-drawn";
    let holds: [(&str, Hold, bool); _] =
        [("a file", as_it_is, true), ("a file with an empty frame", with_an_empty_frame, false), ("a clipping path", as_a_clipping_path, false)];
    for (what, hold, drawn) in holds {
        let mut file = Document::new(100.0, 100.0);
        file.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(902))]));
        let (d, _) = showing(KEY, Affine::IDENTITY, (file, patterned(903, "Tile")), hold);
        assert_eq!(drawn_patterns(&d, true), HashSet::new(), "{what} without its art");
        let mounted = d.with_placed_art();
        let art = mounted.placed_art_of(KEY).unwrap();
        let Paint::Pattern { pattern, .. } = find(&art, 903).unwrap().appearance.fill_paint() else { panic!("a pattern") };
        let names = HashSet::from_iter(drawn.then_some(pattern));
        assert_eq!(drawn_patterns(&mounted, true), names, "{what}");
    }
}

/// `n` in an envelope that bends the paths in it after their effects apply, or before with Distort
/// Appearance off.
fn bent(n: Node, distort_appearance: bool) -> Node {
    let mut envelope = envelope(n, false);
    let NodeKind::Envelope { options, .. } = &mut envelope.kind else { panic!("an envelope") };
    options.distort_appearance = distort_appearance;
    envelope
}

/// An envelope bends the art of a placed file, and the effects in it apply before the bend or after it, as
/// with art of the document itself. So it does where another file shows the file, and when it is in a file. A
/// symbol of the file is bent as a symbol of the art is: both from the square that stands for a symbol.
#[test]
fn an_envelope_bends_a_placed_file_as_it_bends_the_art_in_it() {
    const KEY: &str = "effects-bent";
    // The page gives the art the box that a file is placed by.
    let page = Node::path(NodeId(898), shapes::rectangle(PAGE), Appearance::default_art());
    let art = Node::group(NodeId(899), vec![Arc::new(page), Arc::new(moved_square(900))]);
    // Plain baking leaves the effects in a symbol of the document to an export that places symbols.
    let placing_symbols = Some((true, u64::MAX, ALL));
    let boxes = |d: &Document, placing| {
        let out = bake(d, placing).unwrap();
        let shown = out.layers[0].children().unwrap()[0].clone();
        written_boxes(&out, &shown)
    };
    let [after, before] = [false, true].map(|distort| {
        let want = boxes(&doc_with(bent(art.clone(), distort)), None);
        let mut with_symbol = doc_with(bent(instance(702, "Placed", Affine::IDENTITY), distort));
        add_symbol(&mut with_symbol, "Placed", art.clone());
        let of_symbol = boxes(&with_symbol, placing_symbols);
        // Each file is read for `KEY` in turn.
        let check = |what: &str, want: &[Rect], read: (Document, Node), hold: &dyn Fn(&mut Document, Node) -> Node| {
            let (d, _) = showing(KEY, Affine::IDENTITY, read, hold);
            for placing in [None, placing_symbols] {
                assert_boxes(&boxes(&d, placing), want, &format!("{what}, Distort Appearance: {distort}, placing {placing:?}"));
            }
        };
        check("a file", &want, file_of(art.clone()), &|_, n| bent(n, distort));
        check("a symbol", &of_symbol, file_of(art.clone()), &|d, n| bent(in_a_symbol(d, n), distort));
        check("a file in a file", &want, file_in_file(KEY, Affine::IDENTITY, &art, |n| n), &|_, n| bent(n, distort));
        check("an envelope in a file", &want, file_in_file(KEY, Affine::IDENTITY, &art, |n| bent(n, distort)), &as_it_is);
        want
    });
    assert!(near_rect(after[0], before[0]) && !near_rect(after[1], before[1]), "the effect apart from the bend: {after:?}, {before:?}");
}

/// A square with the box that a file is placed by, masked by `art`.
fn masked_page(art: Node) -> Node {
    let page = Node::path(NodeId(898), shapes::rectangle(PAGE), Appearance::default_art());
    page.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false))))
}

/// The boxes of the painted paths in the opacity masks that an export draws for the first object of `d`.
fn written_mask_boxes(d: &Document) -> Vec<Rect> {
    let out = bake(d, Some((true, u64::MAX, ALL))).unwrap_or_else(|| d.clone());
    mask_boxes(&out, &out.layers[0].children().unwrap()[0])
}

/// The boxes of the painted paths in the opacity masks of what a writer expands `n`, an object of `d`, into.
fn mask_boxes(d: &Document, n: &Node) -> Vec<Rect> {
    let mut boxes = vec![];
    crate::expand_live_deep(Some(d), n).walk(&mut |n| {
        if let Some(mask) = &n.extras().mask {
            boxes.extend(written_boxes(d, &mask.art));
        }
    });
    boxes
}

/// An envelope with Distort Appearance off in the art of a Scatter brush bends a placed file before the effects in
/// it apply, as it bends the same art without the file. So it does in a symbol that the brush stamps, and where the
/// file is in an opacity mask or has one.
#[test]
fn an_envelope_in_scatter_brush_art_bends_placed_files_before_their_effects() {
    use vectorcraft_brush::{BrushLookup, stroke_pieces_within};
    const KEY: &str = "effects-bent-in-a-brush";
    let page = Node::path(NodeId(898), shapes::rectangle(PAGE), Appearance::default_art());
    let art = Node::group(NodeId(899), vec![Arc::new(page), Arc::new(moved_square(900))]);
    // The boxes of what a writer draws along the line, or of the opacity masks there.
    let boxes = |d: &Document, masks: bool| {
        let scoped = vectorcraft_brush::with_placed_brushes(d);
        let out = bake_document_placing_symbols(&scoped, true, ALL).unwrap_or_else(|| scoped.into_owned());
        let line = out.node(NodeId(705)).unwrap();
        let (brush, stroke) = BrushLookup::default().resolved_stroke(&out, line.appearance.stroke().unwrap()).unwrap();
        let mut left = 100_000;
        let pieces = stroke_pieces_within(&out, &brush, &line.path_data().unwrap().to_bezpath(), &stroke, &mut left);
        let baked = BrushArtBaker::default().bake(&out, pieces);
        baked.iter().flat_map(|n| if masks { mask_boxes(&out, n) } else { written_boxes(&out, n) }).collect::<Vec<_>>()
    };
    let without_file = |art: Node, hold: Hold| {
        let mut d = doc_with(Node::group(NodeId(700), vec![]));
        let stamp = hold(&mut d, art);
        let line = in_a_brush(&mut d, stamp);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, line).unwrap();
        d
    };
    let cases: [(&str, Node, Hold, bool); _] = [
        ("a file", art.clone(), |_, n| bent(n, false), false),
        ("a file in a symbol", art.clone(), |d, n| in_a_symbol(d, bent(n, false)), false),
        ("a file in a mask", moved_square(900), |_, n| bent(masked_page(n), false), true),
        ("a file with a mask", masked_page(moved_square(900)), |_, n| bent(n, false), true),
    ];
    for (what, art, hold, masks) in cases {
        let want = boxes(&without_file(art.clone(), hold), masks);
        let (d, _) = showing(KEY, Affine::IDENTITY, file_of(art), |d, n| {
            let stamp = hold(d, n);
            in_a_brush(d, stamp)
        });
        assert_boxes(&boxes(&d, masks), &want, what);
    }
    let [after, before] = [false, true].map(|distort| {
        let hold: Hold = if distort { |_, n| bent(n, true) } else { |_, n| bent(n, false) };
        boxes(&without_file(art.clone(), hold), false)
    });
    assert_eq!(after.len(), before.len());
    assert!(after.iter().zip(&before).any(|(a, b)| !near_rect(*a, *b)), "the order of the bend and the effect shows: {after:?}");
}

/// On the canvas, the effects in the art of an opacity mask apply after a Repeat places the mask and after an
/// envelope with Distort Appearance off bends it, and before an envelope with Distort Appearance on does. An
/// export draws the same mask. One that leaves masks out keeps the live object.
#[test]
fn effects_in_a_mask_apply_when_the_canvas_applies_them_in_a_live_object() {
    // With whether the effects apply after the object places or bends the mask.
    let cases: [(&str, Holder, bool); _] = [
        ("a Repeat", |n| Node::new(NodeId(800), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::radial(vec![Arc::new(n)], 4, Some(40.0)))), true),
        ("an envelope", |n| bent(n, false), true),
        ("an envelope with Distort Appearance", |n| bent(n, true), false),
    ];
    // The square of `moved_square` without its effect.
    let square = Rect::new(10.0, 40.0, 20.0, 50.0);
    for (what, make, after) in cases {
        let boxes = |art: Node| written_mask_boxes(&doc_with(make(masked_page(art))));
        let plain = |b: Rect| boxes(Node::path(NodeId(900), shapes::rectangle(b), Appearance::default_art()));
        let moved_after: Vec<Rect> = plain(square).into_iter().map(|b| Affine::translate((100.0, 0.0)).transform_rect_bbox(b)).collect();
        let moved_before = plain(MOVED);
        assert!(moved_after.iter().zip(&moved_before).any(|(a, b)| !near_rect(*a, *b)), "the order shows in {what}: {moved_after:?}");
        assert_boxes(&boxes(moved_square(900)), if after { &moved_after } else { &moved_before }, what);
        let d = doc_with(make(masked_page(moved_square(900))));
        let out = bake(&d, Some((true, u64::MAX, WrittenLayers { masks: false, ..ALL }))).unwrap_or_else(|| d.clone());
        assert!(vectorcraft_doc::live::is_live(&out.layers[0].children().unwrap()[0]), "{what} without masks");
    }
}

/// An envelope bends a mask in a placed file, and a placed file in a mask, as it does those without the file.
#[test]
fn an_envelope_bends_masks_with_placed_files_as_it_bends_other_masks() {
    const KEY: &str = "effects-bent-mask";
    let want = [false, true].map(|distort| {
        let want = written_mask_boxes(&doc_with(bent(masked_page(moved_square(900)), distort)));
        let (d, _) = showing(KEY, Affine::IDENTITY, file_of(masked_page(moved_square(900))), |_, n| bent(n, distort));
        assert_boxes(&written_mask_boxes(&d), &want, &format!("a mask in a file, Distort Appearance: {distort}"));
        let (d, _) = showing(KEY, Affine::IDENTITY, file_of(moved_square(900)), |_, n| bent(masked_page(n), distort));
        assert_boxes(&written_mask_boxes(&d), &want, &format!("a file in a mask, Distort Appearance: {distort}"));
        want
    });
    // The export places a symbol that has nothing else to bake.
    let (d, _) = showing(KEY, Affine::IDENTITY, file_of(moved_square(900)), |d, n| in_a_symbol(d, bent(masked_page(n), false)));
    assert_boxes(&written_mask_boxes(&d), &want[0], "a file in a mask in a symbol");
}

/// A writer that puts a group in the place of an envelope gets the files in it baked when the group fits,
/// and with their own art within less room or where it can't take the baked ones. It pays for the group that it
/// gets, and the warnings are those of the effects that are left out: of distorted Repeaters, others, or both.
/// While an export bakes, it applies the others to the group later, so only the Repeaters count. Where neither
/// art will do, the writer gets no group and no warning.
#[test]
fn a_group_in_place_of_an_envelope_shows_placed_files_as_far_as_they_fit() {
    const KEY: &str = "group-in-room";
    const ALL_ROOM: usize = 1_000_000;
    let beside_a_repeater = |n: Node| Node::group(NodeId(899), vec![Arc::new(n), Arc::new(distorted_repeater(900))]);
    let mut with_symbol = Document::new(100.0, 100.0);
    add_symbol(&mut with_symbol, "Moved", moved_square(950));
    let in_symbol = (with_symbol, beside_a_repeater(instance(960, "Moved", Affine::IDENTITY)));
    // With whether the envelope holds a distorted Repeater of the document too, and whether the own art of the
    // file loses the effects of a distorted Repeater, and others.
    let cases = [
        ("an effect", file_of(moved_square(900)), false, [false, true]),
        ("a Repeater", file_of(distorted_repeater(900)), false, [true, false]),
        ("an effect beside a Repeater", file_of(beside_a_repeater(moved_square(950))), false, [true, true]),
        ("an effect in a symbol beside a Repeater", in_symbol, false, [true, true]),
        ("an effect in a file beside a Repeater", file_of(moved_square(900)), true, [false, true]),
    ];
    for (what, read, live_in_document, [repeater, others]) in cases {
        let (d, _) = showing(KEY, Affine::IDENTITY, read, |_, n| {
            let n = if live_in_document { Node::group(NodeId(703), vec![Arc::new(n), Arc::new(distorted_repeater(910))]) } else { n };
            envelope(n, false)
        });
        let mut d = d.with_placed_art().into_owned();
        // More objects than the Repeater has copies.
        d.bake_placed_art(KEY, squares(7.0, 1000));
        let host = d.layers[0].children().unwrap()[0].clone();
        let counts = || [crate::files_shown_unbaked(), crate::files_shown_undistorted(), art_left_out()];
        // The objects in the group, what it costs, and what is counted for the warnings, for a writer that takes
        // groups of `most` objects.
        let make = |room: usize, most: usize| -> (Option<usize>, usize, [u64; 3]) {
            let (before, mut left) = (counts(), room);
            let group = crate::painted_live_group_charged(&d, &host, &mut left, |group| group.count() <= most);
            let after = counts();
            (group.map(|n| n.count()), room - left, std::array::from_fn(|i| after[i] - before[i]))
        };
        let (whole, baked, none) = make(ALL_ROOM, usize::MAX);
        let (plain, own, _) = {
            let _source = SourceArt::show();
            make(ALL_ROOM, usize::MAX)
        };
        assert!(own < baked && plain < whole && plain.is_some(), "{what}: {plain:?} objects for {own}, {whole:?} for {baked}");
        assert_eq!(none, [0; 3], "{what}");
        assert_eq!(make(baked, usize::MAX), (whole, baked, [0; 3]), "{what}");
        let with_own_art = (plain, own, [1, u64::from(repeater), u64::from(others)]);
        assert_eq!(make(baked - 1, usize::MAX), with_own_art, "{what}");
        assert_eq!(make(ALL_ROOM, whole.unwrap() - 1), with_own_art, "{what}, for a writer that can't take the baked art");
        if repeater {
            let counting = COUNTING.replace(true);
            let (_, _, in_a_bake) = make(baked - 1, usize::MAX);
            COUNTING.set(counting);
            assert_eq!(in_a_bake, [1, 1, 0], "{what}, in a bake");
        }
        for (room, most) in [(own - 1, usize::MAX), (ALL_ROOM, plain.unwrap() - 1)] {
            let (group, _, counted) = make(room, most);
            assert_eq!((group, counted), (None, [0; 3]), "{what}: room for {room}, groups of {most}");
        }
    }
}
