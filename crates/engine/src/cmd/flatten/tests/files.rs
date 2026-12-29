use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_doc::placed_document::MAX_DEPTH;
use vectorcraft_doc::{Appearance, CharStyle, Document, Effect, InlineArt, MAX_INLINE_DEPTH, Node, NodeId, NodeKind, Symbol, TextObject, TextRun};
use vectorcraft_flatten::testing::{EFFECT_INCOMPLETE, Files, Holds, places_files};
use vectorcraft_flatten::{Applied, FlattenOptions, apply, plan};

use crate::tests_links::{BLUE, Folder, RED, near, session, write};

/// Art past the limit of one flattening is refused before the document changes.
#[test]
fn files_and_symbols_that_make_too_many_objects_are_refused() {
    let dir = Folder::new("flatten-files-limit");
    let src = dir.file("two.vectorcraft");
    let mut file = Document::new(100.0, 50.0);
    file.title = "flatten-files-limit".into();
    for _ in 0..2 {
        let n = Node::path(file.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default());
        file.insert(Some(file.layers[0].id), 0, n).unwrap();
    }
    write(&src, &vectorcraft_format::save_file(&file));
    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": src, "at": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap();
    let mut d = Document::clone(&s.doc().unwrap().doc);
    let art =
        Node::group(d.alloc_id(), vec![Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), Appearance::default()))]);
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    let mark = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::new(mark, NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY })).unwrap();

    let before = d.clone();
    for id in [NodeId(placed), mark] {
        let mut files = Files::with_left(1);
        let o = FlattenOptions::default();
        let open = |d: &mut Document, files: &mut Files| if id == mark { files.open_symbol(d, id, &o) } else { files.open(d, id, None) };
        assert!(open(&mut d, &mut files).unwrap_err().to_string().contains("too many objects"), "{id:?}");
        assert!(d == before, "a refused file or symbol changes nothing: {id:?}");
        files.left = 100;
        open(&mut d, &mut files).unwrap();
        assert!(matches!(d.node(id).unwrap().kind, NodeKind::Group { .. }), "{id:?}");
        assert!(files.left < 100, "the art counts: {id:?}");
        d = before.clone();
    }
}

/// The unpainted path of the box that a file's unclipped art gets in an envelope counts toward
/// the limit with the art.
#[test]
fn the_box_a_file_gets_in_an_envelope_counts_toward_the_limit() {
    let dir = Folder::new("flatten-files-box");
    let src = dir.file("one.vectorcraft");
    let mut file = Document::new(100.0, 50.0);
    file.title = "flatten-files-box".into();
    let look = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
    let n = Node::path(file.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look);
    file.insert(Some(file.layers[0].id), 0, n).unwrap();
    write(&src, &vectorcraft_format::save_file(&file));
    // A turned link clipped to its box also gets a group around the clip group.
    for (crop, angle) in [("bounding", 0), ("bounding", 30), ("artboard", 0), ("artboard", 30)] {
        let case = format!("{crop}, {angle} degrees");
        let mut s = session();
        let mut p = json!({"path": src, "at": [200, 150]});
        if crop == "bounding" {
            p["crop"] = json!(crop);
        }
        let placed = s.execute("file.place", &p).unwrap()["ids"][0].clone();
        let id = NodeId(placed.as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [placed]})).unwrap();
        if angle != 0 {
            s.execute("object.rotate", &json!({"angle": angle, "ids": [placed]})).unwrap();
        }
        s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap();
        let mut d = Document::clone(&s.doc().unwrap().doc);

        let before = d.clone();
        let mut files = Files::with_left(100);
        files.open(&mut d, id, None).unwrap();
        let made = d.node(id).unwrap().count_with_masks() as u64;
        assert_eq!(files.left, 100 - made, "{case}: the groups, the box and the art count: {made}");

        d = before.clone();
        let mut files = Files::with_left(made - 1);
        assert!(files.open(&mut d, id, None).unwrap_err().to_string().contains("too many objects"), "{case}");
        assert!(d == before, "{case}: a refused file changes nothing");
    }
}

/// A document with a linked file `path` that holds one stroked rectangle, and the link's id.
fn linked_frame(path: &str, title: &str) -> (Document, NodeId) {
    let mut file = Document::new(100.0, 50.0);
    file.title = title.into();
    let look = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 4.0);
    let n = Node::path(file.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look);
    file.insert(Some(file.layers[0].id), 0, n).unwrap();
    write(path, &vectorcraft_format::save_file(&file));
    let mut s = session();
    let id = s.execute("file.place", &json!({"path": path, "at": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap();
    (Document::clone(&s.doc().unwrap().doc), NodeId(id))
}

/// The parts of a placed document never knock each other out, so the art that takes its place
/// draws as it did with Knockout Group On, and neutral in a knockout group.
#[test]
fn an_opened_file_with_a_knockout_group_draws_the_same() {
    use vectorcraft_doc::Knockout;
    let dir = Folder::new("flatten-files-knockout");
    let src = dir.file("overlap.vectorcraft");
    let mut file = Document::new(100.0, 50.0);
    file.title = "flatten-files-knockout".into();
    for (i, (x, [r, g, b])) in [(10.0, RED), (40.0, BLUE)].into_iter().enumerate() {
        let look = Appearance::basic(Paint::solid(vectorcraft_color::Color::rgb8(r, g, b)), Paint::None, 0.0);
        let mut n = Node::path(file.alloc_id(), shapes::rectangle(Rect::new(x, 5.0, x + 50.0, 45.0)), look);
        n.opacity = 0.5;
        file.insert(Some(file.layers[0].id), i, n).unwrap();
    }
    write(&src, &vectorcraft_format::save_file(&file));
    // Where the squares overlap, and the blue one alone.
    let shown = |d: &Document| {
        let image = vectorcraft_render::Renderer::new().render_region(d, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true);
        [200, 230].map(|x| {
            let [r, g, b, _] = image.pixel(x, 150);
            [r, g, b]
        })
    };
    for grouped in [false, true] {
        let mut s = session();
        let id = s.execute("file.place", &json!({"path": src, "at": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap();
        let holder = if grouped { s.execute("object.group", &json!({"ids": [id]})).unwrap()["id"].as_u64().unwrap() } else { id };
        s.execute("transparency.set", &json!({"ids": [holder], "knockout": "on"})).unwrap();
        let mut d = Document::clone(&s.doc().unwrap().doc);
        let before = shown(&d);
        assert!(!near(before[0], before[1]), "in a knockout group: {grouped}: the red square shows through: {before:?}");
        Files::new().open(&mut d, NodeId(id), None).unwrap();
        let art = d.node(NodeId(id)).unwrap();
        assert_eq!((art.kind_label(), art.knockout), ("Clip Group", Knockout::Off), "in a knockout group: {grouped}");
        for (got, want) in shown(&d).into_iter().zip(before) {
            assert!(near(got, want), "in a knockout group: {grouped}: {got:?}, want {want:?}");
        }
    }
}

/// A file that is read when the flattening is planned and can't be read when it is applied
/// leaves its placed document linked, and the count of those that stay has it.
#[test]
fn a_file_lost_after_planning_stays_linked_and_counts() {
    let dir = Folder::new("flatten-files-lost");
    let (mut d, id) = linked_frame(&dir.file("frame.vectorcraft"), "flatten-files-lost");
    let o = FlattenOptions { strokes_to_outlines: true, ..Default::default() };
    let plan = plan(&d, &[id], &o, true, None).unwrap();
    assert!(plan.work.iter().any(|k| k.changes) && plan.work.iter().all(|k| k.unread == 0), "the file is read for the plan");
    d.images.clear();
    let mut applied = Applied::default();
    apply(&mut d, &mut Default::default(), plan, &o, &mut HashSet::new(), &mut applied).unwrap();
    assert!(matches!(d.node(id).unwrap().kind, NodeKind::PlacedDocument(_)));
    assert_eq!((applied.unread, applied.live.len()), (1, 0));
}

/// A Pathfinder effect on a placed document does nothing. The art that takes its place leaves the
/// visible one off, which would combine that art, and keeps a hidden one listed.
#[test]
fn an_opened_file_leaves_out_the_placed_documents_pathfinder_effect() {
    let dir = Folder::new("flatten-files-pathfinder");
    let (mut d, id) = linked_frame(&dir.file("frame.vectorcraft"), "flatten-files-pathfinder");
    let effect = |id: &str, visible| Effect { id: id.into(), params: json!({}), visible };
    let kept = [effect("pathfinder.divide", false), effect("stylize.dropShadow", true)];
    let n = d.node_mut(id).unwrap();
    n.appearance.effects = vec![effect("pathfinder.add", true)];
    n.appearance.effects.extend(kept.clone());
    Files::new().open(&mut d, id, None).unwrap();
    let group = d.node(id).unwrap();
    assert!(matches!(group.kind, NodeKind::Group { .. }));
    assert_eq!(group.appearance.effects, kept);
}

/// The art of a file in an envelope gets the box that the envelope measures also when the placed
/// document or the envelope has a Pathfinder effect, which does nothing there.
#[test]
fn a_pathfinder_effect_keeps_the_box_a_file_gets_in_an_envelope() {
    let dir = Folder::new("flatten-files-pathfinder-box");
    let src = dir.file("frame.vectorcraft");
    linked_frame(&src, "flatten-files-pathfinder-box");
    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": src, "at": [200, 150], "crop": "bounding"})).unwrap()["ids"][0].clone();
    let id = NodeId(placed.as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [placed]})).unwrap();
    s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap();
    let d = Document::clone(&s.doc().unwrap().doc);
    let (envelope, ..) = d.position(id).unwrap();
    let envelope = envelope.unwrap();
    assert!(matches!(d.node(envelope).unwrap().kind, NodeKind::Envelope { .. }));

    let opened = |on: Option<NodeId>| {
        let mut d = d.clone();
        if let Some(on) = on {
            d.node_mut(on).unwrap().appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
        }
        Files::new().open(&mut d, id, None).unwrap();
        d.node(id).unwrap().clone()
    };
    let plain = opened(None);
    let first = &plain.children().unwrap()[0];
    assert!(matches!(first.kind, NodeKind::Path { .. }), "the box");
    assert!(*first.appearance == Appearance::basic(Paint::None, Paint::None, 0.0), "the box has no paint");
    for on in [id, envelope] {
        assert!(opened(Some(on)) == plain, "{on:?}");
    }
}

/// A placed document without a height draws nothing: nothing in its file is outlined, and it
/// takes nothing off the limit.
#[test]
fn a_placed_document_without_a_size_holds_nothing_and_does_not_count_toward_the_limit() {
    let dir = Folder::new("flatten-files-flat");
    let (mut d, id) = linked_frame(&dir.file("frame.vectorcraft"), "flatten-files-flat");
    let link = |d: &Document| match &d.node(id).unwrap().kind {
        NodeKind::PlacedDocument(p) => p.clone(),
        _ => panic!("a placed document"),
    };
    let mut files = Files::new();
    assert!(files.placed(&d, &link(&d)).strokes);
    if let NodeKind::PlacedDocument(p) = &mut d.node_mut(id).unwrap().kind {
        p.height = 0.0;
    }
    assert_eq!(files.placed(&d, &link(&d)), Holds::default());

    let before = d.clone();
    files.left = 100;
    files.open(&mut d, id, None).unwrap();
    assert!(d == before && files.stays(id), "it stays linked");
    assert_eq!(files.left, 100);
}

/// The art drawn for a symbol instance with an effect on its fill holds the copies of a Repeat
/// in the symbol, and each copy counts toward the limit.
#[test]
fn the_drawn_copies_of_a_repeat_in_a_symbol_count_toward_the_limit() {
    let mut s = session();
    let tile = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 9, "height": 9})).unwrap()["id"].clone();
    let repeat = s.execute("object.repeat.grid", &json!({"ids": [tile], "rows": 3, "cols": 3})).unwrap()["id"].as_u64().unwrap();
    let mut d = Document::clone(&s.doc().unwrap().doc);
    let art = d.remove(NodeId(repeat)).unwrap();
    d.symbols.push(Symbol { dynamic: false, name: "Tiles".into(), art });
    let id = d.alloc_id();
    let mut n = Node::new(id, NodeKind::SymbolInstance { symbol: "Tiles".into(), xf: Affine::IDENTITY });
    *n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
    n.appearance.items[0].effects_mut().push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 3}), visible: true });
    d.insert(Some(d.layers[0].id), 0, n).unwrap();

    let before = d.clone();
    let mut files = Files::with_left(100);
    files.open_symbol(&mut d, id, &FlattenOptions::default()).unwrap();
    let made = d.node(id).unwrap().count_with_masks() as u64;
    assert!(made > 9, "nine copies: {made}");
    assert_eq!(files.left, 100 - made);

    d = before.clone();
    let mut files = Files::with_left(made - 1);
    assert!(files.open_symbol(&mut d, id, &FlattenOptions::default()).unwrap_err().to_string().contains("too many objects"));
    assert!(d == before, "a refused symbol changes nothing");
}

/// A symbol instance whose art has an effect that can't be applied, here in an envelope that the
/// effect on the instance's fill evaluates, is refused where it shows. A hidden one stays an
/// instance and takes nothing off the limit. Without [`FlattenOptions::whole_effects`] the art
/// drawn for it takes its place.
#[test]
fn an_instance_with_an_incomplete_effect_is_refused_or_stays() {
    let mut s = session();
    let tile = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 9, "height": 9})).unwrap()["id"].as_u64().unwrap();
    s.edit("Set up", |d, _| {
        let missing = Effect { id: "plugin.test.engine.absent".into(), params: json!({}), visible: true };
        d.node_mut(NodeId(tile)).unwrap().appearance.effects.push(missing);
        Ok(())
    })
    .unwrap();
    let envelope = s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
    let mut d = Document::clone(&s.doc().unwrap().doc);
    let art = d.remove(NodeId(envelope)).unwrap();
    d.symbols.push(Symbol { dynamic: false, name: "Bent".into(), art });
    let id = d.alloc_id();
    let mut n = Node::new(id, NodeKind::SymbolInstance { symbol: "Bent".into(), xf: Affine::IDENTITY });
    *n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
    n.appearance.items[0].effects_mut().push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 3}), visible: true });
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let whole = FlattenOptions { whole_effects: true, ..FlattenOptions::default() };

    let shown = d.clone();
    let error = Files::with_left(100).open_symbol(&mut d, id, &whole).unwrap_err().to_string();
    assert!(error.contains(EFFECT_INCOMPLETE), "{error}");
    assert!(d == shown, "a refused symbol changes nothing");

    d.node_mut(id).unwrap().visible = false;
    let hidden = d.clone();
    let mut files = Files::with_left(100);
    files.open_symbol(&mut d, id, &whole).unwrap();
    assert!(d == hidden, "a hidden instance stays");
    assert_eq!(files.left, 100);

    files.open_symbol(&mut d, id, &FlattenOptions::default()).unwrap();
    assert!(matches!(d.node(id).unwrap().kind, NodeKind::Group { .. }), "the drawn art");

    d = shown;
    d.node_mut(id).unwrap().opacity = 0.0;
    let clear = d.clone();
    let mut files = Files::with_left(100);
    files.open_symbol(&mut d, id, &whole).unwrap();
    assert!(d == clear, "a visible instance at 0% opacity stays");
    assert_eq!(files.left, 100);

    let instance = d.remove(id).unwrap();
    let mut group = Node::group(d.alloc_id(), vec![instance]);
    group.knockout = vectorcraft_doc::Knockout::On;
    d.insert(Some(d.layers[0].id), 0, group).unwrap();
    let knockout = d.clone();
    let error = Files::with_left(100).open_symbol(&mut d, id, &whole).unwrap_err().to_string();
    assert!(error.contains(EFFECT_INCOMPLETE), "{error}");
    assert!(d == knockout, "a refused instance in a knockout group changes nothing");
}

/// A file looked at as the deepest one read is looked into again when it is placed directly.
#[test]
fn a_file_at_the_depth_limit_is_looked_into_again_nearer_the_top() {
    let dir = Folder::new("flatten-files-depth");
    let mut deepest = session();
    let p = json!({"x": 20, "y": 80, "text": "HH", "size": 60, "font": vectorcraft_text::FALLBACK_FAMILY});
    deepest.execute("text.create", &p).unwrap();
    let mut inner = dir.file("deepest.vectorcraft");
    deepest.execute("document.save", &json!({"path": inner})).unwrap();
    let mut chain = vec![];
    for i in 0..=MAX_DEPTH {
        let mut s = session();
        let id = s.execute("file.place", &json!({"path": inner, "at": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap();
        inner = dir.file(&format!("around-{i}.vectorcraft"));
        s.execute("document.save", &json!({"path": inner})).unwrap();
        let d = Document::clone(&s.doc().unwrap().doc);
        let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(id)).map(|n| n.kind.clone()) else { panic!("a placed document") };
        chain.push((d, p));
    }
    let mut files = Files::new();
    // `chain[i]` places a file that `i` files surround the type in.
    let (d, p) = &chain[MAX_DEPTH];
    assert!(!files.placed(d, p).text, "too deep to be read");
    let (d, p) = &chain[1];
    assert!(files.placed(d, p).text);
    // A file in the art of an opened one is a file deeper than when it is placed directly.
    let (d, p) = &chain[MAX_DEPTH - 1];
    assert!(files.placed_within(d, p, None).text, "the deepest file read");
    files.opened.insert(NodeId(1), vec!["around".into()]);
    assert!(!files.placed_within(d, p, Some(NodeId(1))).text, "too deep in an opened file");
}

/// Inline graphics are looked into as deep as they draw, also in type whose graphics go so deep
/// that looking at them all would run out of stack.
#[test]
fn inline_graphics_are_looked_into_as_deep_as_they_draw() {
    let dir = Folder::new("flatten-files-inline");
    let (mut linked, id) = linked_frame(&dir.file("frame.vectorcraft"), "flatten-files-inline");
    let link = linked.remove(id).unwrap();
    let type_with = |d: &mut Document, graphic: usize| {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.runs = vec![TextRun::inline(InlineArt::new(graphic.to_string()), CharStyle::default())];
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
    };
    let drawn = MAX_INLINE_DEPTH as usize;
    for (graphics, looked_at) in [(1, true), (drawn, true), (drawn + 1, false), (10_000, false)] {
        // Each graphic holds type with the next one, and the last one is the link.
        let mut d = linked.clone();
        let mut symbols = vec![];
        for i in 1..graphics {
            let art = Arc::new(type_with(&mut d, i));
            symbols.push(Symbol { dynamic: false, name: (i - 1).to_string(), art });
        }
        symbols.push(Symbol { dynamic: false, name: (graphics - 1).to_string(), art: link.clone() });
        d.symbols.extend(symbols);
        let n = type_with(&mut d, 0);

        let (mut files, mut holds) = (Files::new(), Holds::default());
        files.art(&d, &n, (true, false), &mut HashMap::new(), &mut holds);
        assert_eq!(holds.text_strokes, looked_at, "the strokes of the link in {graphics} graphics");
        let count = files.files_with_art(&d, &n, false, &mut HashMap::new());
        assert_eq!(count, usize::from(looked_at), "the links in {graphics} graphics");
        assert_eq!(files.inline, 0);
        assert!(places_files(&d, &n), "{graphics} graphics");
    }
}
