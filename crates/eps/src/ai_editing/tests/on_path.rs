//! Objects on Path groups written, then read back by the reader.

use craft_geom::Point;
use vectorcraft_doc::objects_on_path::{CENTER, ObjectsOnPath, place};
use vectorcraft_doc::{Effect, NodeId};

use super::*;

/// The path of the groups, painted with a plain line.
fn spine(doc: &mut Document, path: PathData) -> Node {
    Node::path(doc.alloc_id(), path, Appearance::basic(Paint::None, solid(Color::BLACK), 1.0))
}

/// An Objects on Path group of `path` and the objects `members`, which lie along it from the last
/// one in the stacking order to the first.
fn attached(doc: &mut Document, path: Node, members: Vec<Node>, pivot: u8, rotate: f64) -> Node {
    let order: Vec<&Node> = members.iter().rev().collect();
    let record = ObjectsOnPath::new(path.id, &order, pivot, rotate);
    let mut g = group(doc, std::iter::once(path).chain(members).collect(), false);
    g.extras_mut().objects_on_path = Some(Box::new(record));
    place(&mut g, &doc.symbol_boxes());
    g
}

/// Three rectangles of different sizes.
fn tags(doc: &mut Document) -> Vec<Node> {
    [(10.0, 6.0), (14.0, 8.0), (20.0, 12.0)].map(|(w, h)| square(doc, Rect::new(5.0, 5.0, 5.0 + w, 5.0 + h), Color::rgb(1.0, 0.0, 0.0))).into()
}

fn bend() -> PathData {
    PathData::from_bezpath(&kurbo::BezPath::from_svg("M40 60 C80 20 120 100 160 60").unwrap())
}

fn ring() -> PathData {
    shapes::ellipse(Rect::new(40.0, 40.0, 160.0, 120.0))
}

/// `doc` with `g` on its layer.
fn holding(mut doc: Document, g: Node) -> Document {
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, g).unwrap();
    doc
}

fn first(doc: &Document) -> &Node {
    &doc.layers[0].children().unwrap()[0]
}

fn record(g: &Node) -> Option<&ObjectsOnPath> {
    g.extras().objects_on_path.as_deref()
}

fn child(g: &Node, id: NodeId) -> &Node {
    g.children().unwrap().iter().find(|c| c.id == id).unwrap()
}

/// The bounds of the objects of `g` in their order along the path.
fn along(g: &Node) -> Vec<Rect> {
    record(g).unwrap().members.iter().map(|m| child(g, m.id).geometric_bounds().unwrap()).collect()
}

/// The bounds [`along`] gives once the path of `g` runs straight down instead.
fn moved(doc: &Document, g: &Node) -> Vec<Rect> {
    let (mut g, id) = (g.clone(), record(g).unwrap().path);
    let path = g.children_mut().unwrap().iter_mut().find(|c| c.id == id).unwrap();
    let NodeKind::Path { path, live, .. } = &mut Arc::make_mut(path).kind else { panic!("the path") };
    (*path, *live) = (shapes::line(Point::new(100.0, 20.0), Point::new(100.0, 180.0)), None);
    assert!(place(&mut g, &doc.symbol_boxes()));
    along(&g)
}

fn assert_near(got: &[Rect], want: &[Rect], why: &str) {
    assert_eq!(got.len(), want.len(), "{why}");
    for (a, b) in got.iter().zip(want) {
        let off = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1];
        assert!(off.iter().all(|v| v.abs() < 0.02), "{why}: {got:?}, not {want:?}");
    }
}

/// Is `doc` written with the warning about groups written plain?
fn warns(doc: &Document) -> bool {
    export_ai_editing(doc, &opts()).unwrap().warnings.iter().any(|w| w == writer::ON_PATH)
}

/// An Objects on Path group opens with its path, its objects in their order along it, Pivot and
/// Rotate, and its objects go where they would have when its path changes: on an open and a closed
/// path, turned, scaled, reflected about its objects' centers, and on a large canvas.
#[test]
fn objects_on_path_groups_are_read_back_live() {
    let cases = [
        ("open", 200.0, bend(), CENTER, 0.0, Affine::IDENTITY),
        ("closed, turned from the top left", 200.0, ring(), 0, 30.0, Affine::IDENTITY),
        ("scaled from the right", 400.0, bend(), 5, -45.0, Affine::scale(1.5)),
        ("reflected", 200.0, bend(), CENTER, 20.0, Affine::new([-1.0, 0.0, 0.0, 1.0, 200.0, 0.0])),
        ("on a large canvas", 20_000.0, bend(), 2, 10.0, Affine::IDENTITY),
    ];
    for (why, size, path, pivot, rotate, xf) in cases {
        let mut doc = Document::new(size, size);
        let (path, members) = (spine(&mut doc, path), tags(&mut doc));
        let mut g = attached(&mut doc, path, members, pivot, rotate);
        g.transform(xf, false);
        let doc = holding(doc, g);
        assert!(!warns(&doc), "{why}");
        let back = read_back(&doc);
        let (was, is) = (first(&doc), first(&back));
        let (rec, old) = (record(is).unwrap_or_else(|| panic!("{why}: a plain group")), record(was).unwrap());
        assert_eq!((rec.pivot, rec.spacing, rec.start), (pivot, None, 0.0), "{why}");
        assert!((rec.rotate - old.rotate).abs() < 1e-9, "{why}: {}", rec.rotate);
        let angles = |r: &ObjectsOnPath| r.members.iter().map(|m| m.angle).collect::<Vec<_>>();
        assert_eq!((rec.members.len(), old.members.len()), (3, 3), "{why}");
        assert!(angles(rec).iter().zip(angles(old)).all(|(a, b)| (a - b).abs() < 1e-9), "{why}");
        assert_near(&along(is), &along(was), why);
        assert_near(&moved(&back, is), &moved(&doc, was), why);
    }
}

/// A key path with an inside stroke keeps both its art style and its attachment record.
#[test]
fn an_objects_on_path_group_keeps_its_key_paths_inside_stroke() {
    use vectorcraft_doc::StrokeAlign;
    let mut doc = Document::new(200.0, 200.0);
    let mut path = spine(&mut doc, ring());
    path.appearance.stroke_mut().unwrap().align = StrokeAlign::Inside;
    let members = tags(&mut doc);
    let g = attached(&mut doc, path, members, CENTER, 0.0);
    let doc = holding(doc, g);
    let out = export_ai_editing(&doc, &opts()).unwrap();
    assert!(!out.warnings.iter().any(|w| w == writer::ON_PATH || w == writer::STROKES), "{:?}", out.warnings);
    let back = crate::ai_alone(&out.program).unwrap().0;
    let g = first(&back);
    let rec = record(g).expect("the attachment record");
    assert_eq!(rec.members.len(), 3);
    assert_eq!(child(g, rec.path).appearance.stroke().unwrap().align, StrokeAlign::Inside);
}

/// A group with a Drop Shadow along the path that fits the object limit only without its art style is
/// written without it and keeps its place on the path.
#[test]
fn an_object_on_a_path_keeps_its_place_without_room_for_its_art_style() {
    let mut doc = Document::new(200.0, 200.0);
    let (path, mut members) = (spine(&mut doc, ring()), tags(&mut doc));
    let last = members.pop().unwrap();
    let mut shadowed = group(&mut doc, vec![last], false);
    shadowed.appearance.effects.push(drop_shadow());
    members.push(shadowed);
    let g = attached(&mut doc, path, members, CENTER, 0.0);
    let doc = holding(doc, g);
    let read = crate::import::objects_read(&export_ai_editing(&doc, &opts()).unwrap().program).unwrap();
    for (room, effects) in [(read, 1), (read - 1, 0)] {
        let out = export_within(&doc, &opts(), room).unwrap();
        assert!(!out.warnings.iter().any(|w| w == writer::ON_PATH), "room for {room}: {:?}", out.warnings);
        let back = crate::ai_alone(&out.program).unwrap().0;
        let is = first(&back);
        assert_eq!(record(is).map(|r| r.members.len()), Some(3), "room for {room}");
        assert_eq!(is.children().unwrap()[3].appearance.effects.len(), effects, "room for {room}");
        assert_near(&along(is), &along(first(&doc)), "in their places");
    }
}

/// The ids and the record are written in the reader's form, the objects' angles counterclockwise in
/// art space.
#[test]
fn objects_on_path_groups_are_written_in_their_form() {
    let mut doc = Document::new(200.0, 200.0);
    let path = spine(&mut doc, shapes::line(Point::new(100.0, 20.0), Point::new(100.0, 180.0)));
    let member = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 6.0), Color::BLACK);
    let g = attached(&mut doc, path, vec![member], 3, 0.0);
    let text = program(&holding(doc, g));
    let id = |n: usize| format!("00000000-0000-4000-8000-{n:012x}");
    assert!(text.contains(&format!("%_/ArtDictionary :\n%_({}) /String (Persistent ID) ,\n%_1 /Bool (KeyPath) ,\n%_;\n", id(0))), "{text}");
    let down = -std::f64::consts::FRAC_PI_2;
    let object = format!("%_0 /Int (ConstraintArtOrderId) ,\n%_({}) /String (Persistent ID) ,\n%_({down}) /String (BBAccumRotation) ,\n", id(1));
    assert!(text.contains(&object), "{text}");
    let options = vectorcraft_testkit::ai::on_path_options(1, 3, 0.0, "");
    let record = vectorcraft_testkit::ai::on_path_record("Adobe Align On Path", &[&id(0), &id(1)], &options); // brand-ok: the record's name in the files
    let array = &record[record.find("%_/Array :").unwrap()..record.find("%_; /Recorded").unwrap()];
    assert!(text.contains(array), "{array}\n{text}");
}

/// A group on a path is an object of another one, and both open live with ids of their own; a type
/// object stays type and an object of its group.
#[test]
fn nested_groups_and_type_stay_objects_on_a_path() {
    let mut doc = Document::new(200.0, 200.0);
    let (path, members) = (spine(&mut doc, shapes::line(Point::new(0.0, 0.0), Point::new(30.0, 0.0))), tags(&mut doc));
    let inner = attached(&mut doc, path, members, CENTER, 0.0);
    let title = text_node(&mut doc, vectorcraft_doc::TextObject::point(Point::new(5.0, 5.0), "Title", style(12.0, Color::BLACK)));
    let path = spine(&mut doc, bend());
    let outer = attached(&mut doc, path, vec![inner, title], CENTER, 0.0);
    let doc = holding(doc, outer);
    assert!(!warns(&doc));
    let back = read_back(&doc);
    let g = first(&back);
    let rec = record(g).expect("the outer group");
    assert_eq!(rec.members.len(), 2);
    let NodeKind::Text(t) = &child(g, rec.members[0].id).kind else { panic!("{:?}", child(g, rec.members[0].id).kind) };
    assert!(t.plain_text().contains("Title"));
    let inner = child(g, rec.members[1].id);
    assert_eq!(record(inner).expect("the inner group").members.len(), 3);
    assert_near(&along(inner), &along(child(first(&doc), record(first(&doc)).unwrap().members[1].id)), "the inner group");
}

/// A group in a clipping group opens live, and so does one whose start is the path's first anchor but
/// for rounding or whole turns.
#[test]
fn a_clipped_objects_on_path_group_starting_at_the_first_anchor_is_read_back_live() {
    let mut doc = Document::new(200.0, 200.0);
    let (path, members) = (spine(&mut doc, ring()), tags(&mut doc));
    let len = vectorcraft_doc::objects_on_path::path_length(&ring()).unwrap().0;
    let g = attached(&mut doc, path, members, CENTER, 0.0);
    for start in [1e-12, len - 1e-10, len, -len] {
        let (mut doc, mut g) = (doc.clone(), g.clone());
        g.extras_mut().objects_on_path.as_deref_mut().unwrap().start = start;
        let cut = clipping(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 120.0)));
        let around = group(&mut doc, vec![cut, g], true);
        let doc = holding(doc, around);
        assert!(!warns(&doc), "{start}");
        let mut live = 0;
        read_back(&doc).walk(|n| live += usize::from(record(n).is_some()));
        assert_eq!(live, 1, "{start}");
    }
}

/// The record of a group names only ids its members have: an object whose Pathfinder effect is applied
/// is written as its pieces alone when it has no room for its shadow and its opacity mask together,
/// and the group then has no record.
#[test]
fn a_record_names_no_id_of_a_member_taken_out_at_the_object_limit() {
    let mut doc = Document::new(200.0, 200.0);
    let path = spine(&mut doc, bend());
    let label = ann(&mut doc);
    let member = with_member(&mut doc, label, vec![fx("pathfinder.trim", serde_json::json!({})), drop_shadow()]);
    let row = tags(&mut doc);
    let art = group(&mut doc, row, false);
    let g = attached(&mut doc, path, vec![with_mask(member, art)], CENTER, 0.0);
    let doc = holding(doc, g);
    let written = |max: usize| {
        let text = String::from_utf8_lossy(&export_within(&doc, &opts(), max).unwrap().program).into_owned();
        (text.contains("(Constraint Data)"), text.matches("/String (Persistent ID)").count(), text.contains("(AI9_Mask)"))
    };
    let all = crate::import::objects_read(program(&doc).as_bytes()).unwrap();
    assert_eq!(written(all), (true, 2, true));
    let mut masks = 0;
    for max in 1..all {
        let (record, ids, mask) = written(max);
        assert!(!record || ids == 2, "room for {max} of {all}: {ids} ids");
        masks += usize::from(mask);
    }
    assert!(masks > 0, "the pieces leave room for the mask");
}

/// The records written stay within the most the reader reads, a group's own coming after those of the
/// groups in it.
#[test]
fn objects_on_path_records_stay_within_the_readers_limit() {
    let mut doc = Document::new(200.0, 200.0);
    let one = |doc: &mut Document, member: Option<Node>| {
        let path = spine(doc, shapes::line(Point::new(10.0, 10.0), Point::new(90.0, 10.0)));
        let member = member.unwrap_or_else(|| square(doc, Rect::new(0.0, 0.0, 5.0, 5.0), LEAF));
        attached(doc, path, vec![member], CENTER, 0.0)
    };
    for _ in 1..crate::import::MAX_ON_PATH_RECORDS {
        let g = one(&mut doc, None);
        doc = holding(doc, g);
    }
    assert!(!warns(&doc));
    let inner = one(&mut doc, None);
    let outer = one(&mut doc, Some(inner));
    let doc = holding(doc, outer);
    assert!(warns(&doc));
    assert_eq!(program(&doc).matches("(Constraint Dict)").count(), crate::import::MAX_ON_PATH_RECORDS);
}

/// How many objects the reader counts in `doc` as it is written.
fn objects(doc: &Document) -> usize {
    crate::import::objects_read(&export_ai_editing(doc, &opts()).unwrap().program).unwrap()
}

/// A group with a drop shadow stays an object on its path at every object limit: with its shadow where
/// both its drawn look and the group fit, else without it.
#[test]
fn a_shadowed_group_written_again_without_its_effect_stays_an_object_on_its_path() {
    let build = |effects: &[Effect]| {
        let mut doc = Document::new(200.0, 200.0);
        let path = spine(&mut doc, bend());
        let squares = [(0.0, LEAF), (8.0, Color::BLACK)].map(|(x, c)| square(&mut doc, Rect::new(x, 0.0, x + 6.0, 6.0), c));
        let held = with_effects(group(&mut doc, squares.into(), false), effects);
        let g = attached(&mut doc, path, vec![held], CENTER, 0.0);
        holding(doc, g)
    };
    let doc = build(&[drop_shadow()]);
    let (least, most) = (objects(&build(&[])), objects(&doc));
    assert!(least < most, "{least} and {most} objects");
    for max in least..=most {
        let what = format!("room for {max} of {most}");
        let out = export_within(&doc, &opts(), max).unwrap();
        let whole = max == most;
        assert_eq!(out.warnings.iter().any(|w| w == writer::EFFECTS), !whole, "{what}: {:?}", out.warnings);
        assert!(!out.warnings.iter().any(|w| w == writer::ON_PATH), "{what}: {:?}", out.warnings);
        let back = crate::ai_alone(&out.program).unwrap().0;
        let g = first(&back);
        let rec = record(g).unwrap_or_else(|| panic!("{what}: a plain group"));
        assert_eq!(rec.members.len(), 1, "{what}");
        assert_eq!(child(g, rec.members[0].id).appearance.effects.len(), usize::from(whole), "{what}");
        assert_near(&along(g), &along(first(&doc)), &what);
    }
}

/// A path with a Warp on its fill or on its stroke stays an object on its path, with the Warp live. So
/// does one with a Warp of the earlier map that has no bend or is hidden.
#[test]
fn a_warped_path_stays_an_object_on_its_path() {
    let arc = || fx("warp.arc", serde_json::json!({"bend": 40.0}));
    // GUARDS: a path with one of these was written as its drawn look, without the Warp.
    let flat = || earlier_warp("warp.arc", serde_json::json!({"bend": 0.0}));
    let hidden = || Effect { visible: false, ..earlier_warp("warp.arc", serde_json::json!({"bend": 40.0})) };
    let fill = || AppearanceItem::Fill(FillLayer::new(solid(LEAF)));
    let stroke = || AppearanceItem::Stroke(StrokeLayer::new(solid(Color::BLACK), 1.0));
    let looks = [
        ("on a fill", vec![with_effect(fill(), arc())]),
        ("on a stroke", vec![fill(), with_effect(stroke(), arc())]),
        ("of the earlier map without a bend", vec![with_effect(fill(), flat())]),
        ("of the earlier map, hidden", vec![with_effect(fill(), hidden())]),
    ];
    for (what, items) in looks {
        let mut doc = Document::new(200.0, 200.0);
        let path = spine(&mut doc, bend());
        let mut members = tags(&mut doc);
        members[1].appearance = Appearance { items, ..Appearance::default() }.into();
        let bent = members[1].id;
        let g = attached(&mut doc, path, members, CENTER, 0.0);
        let at = record(&g).unwrap().members.iter().position(|m| m.id == bent).unwrap();
        let doc = holding(doc, g);
        assert!(!warns(&doc), "{what}");
        let back = read_back(&doc);
        let g = first(&back);
        let rec = record(g).unwrap_or_else(|| panic!("{what}: a plain group"));
        let read = child(g, rec.members[at].id);
        assert!(matches!(read.kind, NodeKind::Path { .. }), "{what}: {read:?}");
        let warps: Vec<&str> = read.appearance.items.iter().flat_map(|i| i.effects()).map(|e| e.id.as_str()).collect();
        assert_eq!(warps, ["warp.arc"], "{what}");
        assert_near(&along(g), &along(first(&doc)), what);
    }
}

/// An Objects on Path group in a group with a drop shadow is written plain, with the warning, only
/// where the shadow is kept: without room for that, it stays live and the warning is not given.
#[test]
fn an_objects_on_path_group_stays_live_where_the_group_around_it_loses_its_effect() {
    let build = |effects: &[Effect]| {
        let mut doc = Document::new(200.0, 200.0);
        let (path, members) = (spine(&mut doc, bend()), tags(&mut doc));
        let g = attached(&mut doc, path, members, CENTER, 0.0);
        let held = with_effects(group(&mut doc, vec![g], false), effects);
        holding(doc, held)
    };
    let doc = build(&[drop_shadow()]);
    let (least, most) = (objects(&build(&[])), objects(&doc));
    assert!(least < most, "{least} and {most} objects");
    for max in least..=most {
        let what = format!("room for {max} of {most}");
        let out = export_within(&doc, &opts(), max).unwrap();
        let whole = max == most;
        assert_eq!(out.warnings.iter().any(|w| w == writer::EFFECTS), !whole, "{what}: {:?}", out.warnings);
        assert_eq!(out.warnings.iter().any(|w| w == writer::ON_PATH), whole, "{what}: {:?}", out.warnings);
        let back = crate::ai_alone(&out.program).unwrap().0;
        let held = first(&back);
        assert_eq!(held.appearance.effects.len(), usize::from(whole), "{what}");
        let children = held.children().unwrap();
        assert_eq!(children.len(), 1, "{what}");
        assert_eq!(record(&children[0]).is_some(), !whole, "{what}");
    }
}

/// An object of a group on a path that is written without its style, as there is no room for it, keeps
/// its place in the group: the group opens live, or the save warns that it doesn't.
#[test]
fn an_object_on_a_path_cut_at_the_object_limit_keeps_its_place_in_the_group() {
    // GUARDS: the object's place went with the style taken out, and the group opened plain without
    // a warning.
    let mut doc = one_swatch_document(200.0, 200.0);
    let path = spine(&mut doc, bend());
    let fills = [sunset(), two_stops(Color::WHITE)].map(|g| AppearanceItem::Fill(FillLayer::new(gradient_paint(g, None, None))));
    let stack = painted(&mut doc, shapes::rectangle(Rect::new(5.0, 5.0, 25.0, 17.0)), fills.to_vec());
    let g = attached(&mut doc, path, vec![stack], CENTER, 0.0);
    let doc = holding(doc, g);
    let read = crate::import::objects_read(&export_ai_editing(&doc, &opts()).unwrap().program).unwrap();
    for less in 0..=2 {
        let out = export_within(&doc, &opts(), read - less).unwrap();
        assert_eq!(shown(&out.program).contains("\n1 (Anon 1) XW\n"), less == 0, "{less} less: {:?}", out.warnings);
        let back = crate::ai_alone(&out.program).unwrap().0;
        let warned = out.warnings.iter().any(|w| w == writer::ON_PATH);
        assert_eq!(record(first(&back)).is_none(), warned, "{less} less: {:?}", out.warnings);
    }
}

/// A group the reader would leave plain, or whose objects would move otherwise when its path
/// changes, is written as a plain group with its art, with a warning.
#[test]
fn objects_on_path_groups_without_a_form_are_written_plain_with_a_warning() {
    type Change = fn(&mut Document, &mut Node);
    fn options(g: &mut Node, change: fn(&mut ObjectsOnPath)) {
        change(g.extras_mut().objects_on_path.as_deref_mut().unwrap());
    }
    fn path(g: &mut Node) -> &mut Node {
        Arc::make_mut(&mut g.children_mut().unwrap()[0])
    }
    fn object(g: &mut Node) -> &mut Node {
        Arc::make_mut(&mut g.children_mut().unwrap()[1])
    }
    let cases: [(&str, Change); 18] = [
        ("an object with a stroke written as its outline", |_, g| {
            let mut stroke = StrokeLayer::new(solid(LEAF), 4.0);
            stroke.align = vectorcraft_doc::StrokeAlign::Outside;
            object(g).appearance.items.push(AppearanceItem::Stroke(stroke));
            // Written without an art style, which would keep the stroke itself.
            object(g).knockout_shape = true;
        }),
        ("an object with a pattern written as its tiles", |doc, g| {
            let dot = square(doc, Rect::new(1.0, 1.0, 2.0, 2.0), LEAF);
            doc.patterns.push(vectorcraft_doc::PatternDef {
                tile: Rect::new(0.0, 0.0, 4.0, 4.0),
                tile_type: vectorcraft_doc::TileType::BrickByRow { offset: 0.5 },
                ..vectorcraft_doc::PatternDef::new("Bricks", vec![Arc::new(dot)])
            });
            object(g).appearance.set_fill(Paint::Pattern { pattern: "Bricks".into(), xf: Affine::IDENTITY });
            object(g).knockout_shape = true;
        }),
        ("an object with the source of a trace", |doc, g| {
            let inside = square(doc, Rect::new(60.0, 60.0, 70.0, 70.0), LEAF);
            let mut traced = group(doc, vec![inside], false);
            traced.extras_mut().trace = Some(Box::new(serde_json::json!({})));
            traced.id = object(g).id;
            *object(g) = traced;
        }),
        ("a guide of two parts", |_, g| {
            let NodeKind::Path { path, guide, .. } = &mut object(g).kind else { panic!("the object") };
            path.subpaths.extend(shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)).subpaths);
            *guide = true;
        }),
        ("another live object", |doc, g| {
            let inside = square(doc, Rect::new(60.0, 60.0, 70.0, 70.0), LEAF);
            object(g).kind = NodeKind::Intertwine { children: vec![Arc::new(inside)] };
        }),
        ("an instance of a symbol with such a stroke", |doc, g| {
            let mut stroke = StrokeLayer::new(solid(LEAF), 4.0);
            stroke.align = vectorcraft_doc::StrokeAlign::Outside;
            let mut art = square(doc, Rect::new(0.0, 0.0, 9.0, 9.0), LEAF);
            art.appearance.items.push(AppearanceItem::Stroke(stroke));
            doc.symbols.push(Symbol { dynamic: false, name: "Edged".into(), art: Arc::new(art) });
            let inner = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Edged".into(), xf: Affine::IDENTITY });
            let outer = group(doc, vec![inner], false);
            doc.symbols.push(Symbol { dynamic: false, name: "Around".into(), art: Arc::new(outer) });
            object(g).kind = NodeKind::SymbolInstance { symbol: "Around".into(), xf: Affine::translate((60.0, 60.0)) };
        }),
        ("a Space value", |_, g| options(g, |o| o.spacing = Some(12.0))),
        ("a later start", |_, g| options(g, |o| o.start = 8.0)),
        ("a sheared object", |_, g| options(g, |o| o.members[1].frame *= Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]))),
        ("a reflected object", |_, g| options(g, |o| o.members[1].frame *= Affine::scale_non_uniform(1.0, -1.0))),
        ("an object in a frame of almost no area", |_, g| options(g, |o| o.members[1].frame *= Affine::scale_non_uniform(1e-13, 1.0))),
        ("a child the record doesn't list", |_, g| options(g, |o| o.members.truncate(2))),
        ("an object listed twice", |_, g| options(g, |o| o.members[1] = o.members[0])),
        ("a stroke inside the path", |_, g| {
            path(g).appearance.stroke_mut().unwrap().align = vectorcraft_doc::StrokeAlign::Inside;
            // Written without an art style, which would keep the stroke on the path.
            path(g).knockout_shape = true;
        }),
        ("two strokes on the path", |_, g| {
            path(g).appearance.items.push(AppearanceItem::Stroke(StrokeLayer { opacity: 0.5, ..StrokeLayer::new(solid(LEAF), 4.0) }));
            // Written without an art style, which would hold both on one path.
            path(g).knockout_shape = true;
        }),
        ("a path of two parts", |_, g| {
            let NodeKind::Path { path, .. } = &mut path(g).kind else { panic!("the path") };
            path.subpaths.extend(shapes::line(Point::new(0.0, 0.0), Point::new(9.0, 0.0)).subpaths);
        }),
        ("a geometry effect on the group", |_, g| {
            let params = serde_json::json!({ "size": 3.0, "ridges": 4 });
            g.appearance.effects.push(Effect { id: "distort.zigZag".into(), params, visible: true });
        }),
        ("a group clipping it", |doc, g| {
            let cut = square(doc, Rect::new(0.0, 0.0, 120.0, 120.0), LEAF);
            let cut = group(doc, vec![cut], false);
            *g = group(doc, vec![cut, g.clone()], true);
        }),
    ];
    for (why, change) in cases {
        let mut doc = Document::new(200.0, 200.0);
        let (path, members) = (spine(&mut doc, ring()), tags(&mut doc));
        let mut g = attached(&mut doc, path, members, 0, 0.0);
        change(&mut doc, &mut g);
        let doc = holding(doc, g);
        let (warned, text, back) = as_tiles(|| (warns(&doc), program(&doc), read_back(&doc)));
        assert!(warned, "{why}");
        assert!(!text.contains("(Constraint Data)"), "{why}");
        let mut live = 0;
        back.walk(|n| live += usize::from(record(n).is_some()));
        assert_eq!(live, 0, "{why}");
    }
}
