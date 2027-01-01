//! What this version can't read of a stored brush library stays when the library is written again.

use std::sync::Arc;

use serde_json::Value;

use super::*;
use crate::entries::read_as_new;
use crate::stored_art::StoredArt;

/// A document that stores `entries` as its brush library.
fn storing(entries: Value) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.unknown.insert(DOC_KEY.into(), entries);
    d
}

fn nib(name: &str) -> Brush {
    Brush { name: name.into(), ..calli(0.0, 100.0, 3.0) }
}

/// A stored brush of a type that this version doesn't have.
fn later(name: &str) -> Value {
    json!({ "name": name, "type": "later", "settings": { "flow": 0.5 } })
}

/// Art with an id at each object: a group (1) of two rectangles (2 and 3).
fn leaf_art() -> Node {
    let rect = |id| Arc::new(Node { id: NodeId(id), ..rect_art(10.0, 4.0) });
    Node::group(NodeId(1), vec![rect(2), rect(3)])
}

/// `brush` as it is stored, with fields that this version doesn't have: in the entry, in the root of its art,
/// in the last object of that art and in the kind of that object.
fn with_later_fields(brush: &Brush) -> Value {
    let mut entry = serde_json::to_value(brush).unwrap();
    entry["flow"] = json!(0.5);
    entry["art"]["later"] = json!({ "a": [1, 2] });
    let last = entry["art"]["kind"]["children"].as_array_mut().unwrap().last_mut().unwrap();
    last["later"] = json!("b");
    last["kind"]["later"] = json!(true);
    entry
}

fn leaf() -> Brush {
    Brush { name: "Leaf".into(), ..art_brush(leaf_art(), ArtScale::Stretch) }
}

/// An entry that can't be read as a brush stays after as many of the brushes that stay as it followed
/// before the edit.
#[test]
fn unread_entries_keep_their_places() {
    let stored = json!([nib("A"), later("X"), nib("B"), later("Y")]);
    let cases: [(&str, &[&str], &[&str]); _] = [
        ("no change", &["A", "B"], &["A", "X", "B", "Y"]),
        ("a new brush at the end", &["A", "B", "C"], &["A", "X", "B", "Y", "C"]),
        ("a new brush at the start", &["C", "A", "B"], &["C", "A", "X", "B", "Y"]),
        ("the first brush deleted", &["B"], &["X", "B", "Y"]),
        ("the brushes swapped", &["B", "A"], &["B", "X", "A", "Y"]),
        ("every brush deleted", &[], &["X", "Y"]),
    ];
    for (edit, brushes, expected) in cases {
        let mut d = storing(stored.clone());
        let lib: Vec<Brush> = brushes.iter().map(|name| nib(name)).collect();
        store(&mut d, &lib);
        assert_eq!(stored_names(&d).collect::<Vec<_>>(), expected, "{edit}");
        assert_eq!(library(&d), lib, "{edit}");
        let unread: Vec<&Value> = d.unknown[DOC_KEY].as_array().unwrap().iter().filter(|entry| entry["type"] == "later").collect();
        assert_eq!(unread, [&later("X"), &later("Y")], "{edit}");
    }
}

/// The name that a brush's random variation starts from goes with the brush to its new name and away with a deleted
/// one. A copy and a new brush have none, and the record of an entry that can't be read stays as it is.
#[test]
fn seed_names_follow_the_brush_entries_that_stay() {
    let stored = json!([nib("Nib"), nib("Plain"), nib("Nib"), later("Later")]);
    let record = json!({"Nib": "Original", "Nib 2": "Second", "Free": "Left", "Later": {"future": true}});
    let rename = MadeFrom { stored: "Nib", name: "Free", new_art: &[] };
    let rename_plain = MadeFrom { stored: "Plain", ..rename };
    let rename_clean = MadeFrom { name: "Quill", ..rename };
    type Case<'a> = (&'a [&'a str], &'a [MadeFrom<'a>], Value);
    let cases: [Case<'_>; _] = [
        (&["Plain", "Nib 2"], &[], json!({"Nib 2": "Second", "Later": {"future": true}})),
        (&["Free"], &[rename], json!({"Free": "Original", "Later": {"future": true}})),
        (&["Quill"], &[rename_clean], json!({"Quill": "Original", "Later": {"future": true}})),
        (&["Free"], &[rename_plain], json!({"Later": {"future": true}})),
        (&["Nib", "Free"], &[rename], json!({"Nib": "Original", "Later": {"future": true}})),
        (&["Free"], &[], json!({"Later": {"future": true}})),
    ];
    for (names, made_from, expected) in cases {
        let mut d = storing(stored.clone());
        d.unknown.insert(SEED_NAMES.into(), record.clone());
        let lib: Vec<_> = names.iter().map(|name| nib(name)).collect();
        store_from(&mut d, &lib, made_from);
        assert_eq!(d.unknown[SEED_NAMES], expected, "{names:?} from {made_from:?}");
        assert_eq!(library(&d), lib);
    }
}

/// A document with no stored brushes can have the name recorded already. It stays when the brush is stored and goes
/// when the brush does.
#[test]
fn a_seed_name_without_a_stored_library_stays_until_its_brush_is_deleted() {
    let mut d = Document::new(100.0, 100.0);
    let seed = json!({"Nib": "Original"});
    d.unknown.insert(SEED_NAMES.into(), seed.clone());
    store(&mut d, &[nib("Nib")]);
    assert_eq!(d.unknown[SEED_NAMES], seed);
    store(&mut d, &[]);
    assert!(!d.unknown.contains_key(SEED_NAMES));
}

/// The fields that this version doesn't have stay in the entry of a brush that stays, that changes, that gets
/// another name and that is copied. An object that leaves the art takes its own with it.
#[test]
fn unread_fields_stay_at_every_depth() {
    let entry = with_later_fields(&leaf());
    let stored = |lib: &[Brush], made_from: &[MadeFrom<'_>]| {
        let mut d = storing(json!([entry]));
        assert_eq!(library(&d), [leaf()]);
        store_from(&mut d, lib, made_from);
        d.unknown[DOC_KEY].clone()
    };
    let changed = |field: &str, value: Value| {
        let mut entry = entry.clone();
        entry[field] = value;
        entry
    };
    let edited = |edit: &dyn Fn(&mut ArtBrush)| {
        let mut brush = leaf();
        let BrushKind::Art(art) = &mut brush.kind else { panic!("not an art brush") };
        edit(art);
        brush
    };
    let petal = Brush { name: "Petal".into(), ..leaf() };
    let named_petal = MadeFrom { stored: "Leaf", name: "Petal", new_art: &[] };
    assert_eq!(stored(&[leaf()], &[]), json!([entry]));
    assert_eq!(stored(&[edited(&|b| b.width = 50.0)], &[]), json!([changed("width", json!(50.0))]));
    assert_eq!(stored(std::slice::from_ref(&petal), &[named_petal]), json!([changed("name", json!("Petal"))]));
    assert_eq!(stored(&[leaf(), petal.clone()], &[named_petal]), json!([entry, changed("name", json!("Petal"))]));
    // Without the name that it was made from, a brush is a new one.
    assert_eq!(stored(&[leaf(), petal.clone()], &[]), json!([entry, petal]));

    // The last object is found by its id once the one before it is gone.
    let first_gone = stored(&[edited(&|b| drop(b.art.children_mut().unwrap().remove(0)))], &[]);
    let mut expected = entry.clone();
    expected["art"]["kind"]["children"].as_array_mut().unwrap().remove(0);
    assert_eq!(first_gone, json!([expected]));
    let last_gone = stored(&[edited(&|b| drop(b.art.children_mut().unwrap().pop()))], &[]);
    let mut expected = entry.clone();
    expected["art"]["kind"]["children"].as_array_mut().unwrap().pop();
    assert_eq!(last_gone, json!([expected]));

    // An object that gets another kind keeps its own fields and loses those of its old kind.
    let grouped = stored(
        &[edited(&|b| {
            let last = Arc::make_mut(b.art.children_mut().unwrap().last_mut().unwrap());
            last.kind = Node::group(last.id, vec![]).kind;
        })],
        &[],
    );
    let last = &grouped[0]["art"]["kind"]["children"][1];
    assert_eq!(last["later"], "b");
    assert!(last["kind"].get("later").is_none());

    // Other art has none of them, also when its objects have the ids of those it replaces or are equal to them. The entry
    // keeps its own.
    let other = Node { id: NodeId(9), ..rect_art(6.0, 6.0) };
    let same_ids = Node { name: Some("Stem".into()), ..leaf_art() };
    let new_art = MadeFrom { stored: "Leaf", name: "Leaf", new_art: &["art"] };
    for (art, made_from) in [(other, vec![]), (same_ids, vec![new_art]), (leaf_art(), vec![new_art])] {
        let replaced = edited(&|b| b.art = art.clone());
        let mut expected = serde_json::to_value(&replaced).unwrap();
        expected["flow"] = json!(0.5);
        assert_eq!(stored(&[replaced], &made_from), json!([expected]));
    }
}

/// The objects in the art of a copy can have other ids and other settings than those that they are copies of, as its
/// symbol sets get. They keep the fields of those, and only a tile that the copy got other art in does not.
#[test]
fn a_copy_keeps_the_unread_fields_of_its_art() {
    let chain = |name: &str, side: Node, start: Node| Brush {
        name: name.into(),
        kind: BrushKind::Pattern(PatternBrush { side, start: Some(start), ..Default::default() }),
    };
    let mark = |mut entry: Value, tiles: &[&str]| {
        for tile in tiles {
            entry[tile]["later"] = json!("a");
            entry[tile]["kind"]["children"][0]["later"] = json!("b");
        }
        entry
    };
    let original = chain("Chain", leaf_art(), leaf_art());
    let other = Node { name: Some("Stem".into()), ..leaf_art() };
    assert_eq!(chain("Chain", other.clone(), leaf_art()).new_art(&original), ["side"]);
    let copy = chain("Chain copy", other, Node { id: NodeId(11), opacity: 0.5, ..leaf_art() });
    let entry = mark(serde_json::to_value(&original).unwrap(), &["side", "start"]);
    let mut d = storing(json!([entry]));
    let made_from = MadeFrom { stored: "Chain", name: "Chain copy", new_art: &["side"] };
    store_from(&mut d, &[original, copy.clone()], &[made_from]);
    assert_eq!(d.unknown[DOC_KEY], json!([entry, mark(serde_json::to_value(&copy).unwrap(), &["start"])]));
}

/// A later brush of a repeated name is stored under the number that the library lists it with, which the
/// strokes name too, so it keeps that name when the brush before it goes.
#[test]
fn a_numbered_brush_keeps_its_listed_name_and_its_fields() {
    let mut second = serde_json::to_value(nib("Nib")).unwrap();
    second["flow"] = json!(0.5);
    let mut d = storing(json!([nib("Nib"), second]));
    let mut lib = library(&d);
    assert_eq!(lib[1].name, "Nib 2");
    // An edit of that entry alone leaves its name.
    let wider = Brush { name: "Nib 2".into(), ..calli(0.0, 100.0, 8.0) };
    let mut entry = second.clone();
    update_entry(&mut entry, &lib[1], &wider);
    let mut expected = second.clone();
    expected["size"] = json!(8.0);
    assert_eq!(entry, expected);

    lib.remove(0);
    store(&mut d, &lib);
    second["name"] = json!("Nib 2");
    assert_eq!(d.unknown[DOC_KEY], json!([second]));
}

/// The name of an entry that can't be read is taken, as a numbered copy of it is.
#[test]
fn a_new_brush_does_not_take_the_name_of_an_unread_entry() {
    let d = storing(json!([nib("Nib"), later("Mop"), later("Mop 2")]));
    let lib = library(&d);
    assert_eq!(lib, [nib("Nib")]);
    assert_eq!(unique_name(&d, &lib, "Mop"), "Mop 3");
    assert_eq!(unique_name(&d, &lib, "Nib"), "Nib 2");
    assert_eq!(unique_name(&d, &lib, "Fan"), "Fan");
}

/// An entry that can't be read takes no number from the brushes of a repeated name, so the strokes of a stored document
/// keep the brushes that they draw with.
#[test]
fn an_unread_entry_takes_no_number_from_a_repeated_brush_name() {
    let wide = Brush { name: "Nib 2".into(), ..calli(0.0, 100.0, 8.0) };
    let repeated = Brush { name: "Nib".into(), ..wide.clone() };
    let mut d = storing(json!([nib("Nib"), repeated, later("Nib 2")]));
    let lib = library(&d);
    assert_eq!(lib, [nib("Nib"), wide.clone()]);
    assert_eq!(find(&d, "Nib 2"), Some(wide));
    store(&mut d, &lib);
    assert_eq!(library(&d), lib);
    assert_eq!(stored_names(&d).collect::<Vec<_>>(), ["Nib", "Nib 2", "Nib 2"]);
    assert_eq!(d.unknown[DOC_KEY][2], later("Nib 2"));
}

/// A stored brush of a blend between two rectangles (2 and 3), and the brush that it is read as. The list of the matched
/// points of the blend has a row that can't be read, and one with a field that this version doesn't have.
fn blend_entry() -> (Value, Brush) {
    let children = leaf_art().children().unwrap().to_vec();
    let art = Node::new(NodeId(1), NodeKind::Blend { children, spec: Box::default() });
    let mut entry = serde_json::to_value(art_brush(art, ArtScale::Stretch)).unwrap();
    entry["art"]["kind"]["spec"]["matches"] = json!([
        {"later": "another match"},
        {"keys": [2, 3], "contours": [], "later": true}
    ]);
    let brush = Brush::from_json(entry.clone()).unwrap();
    let NodeKind::Blend { spec, .. } = &brush.art()[0].kind else { panic!("expected a blend") };
    assert_eq!(spec.matches.len(), 1);
    (entry, brush)
}

/// The matched points in a copy whose objects have other ids keep the field, and name those objects. The row that can't be
/// read goes, since it can name objects by the ids before.
#[test]
fn a_copy_keeps_the_unread_fields_of_its_blend_matches() {
    let (mut entry, was) = blend_entry();
    let mut expected = entry.clone();
    for (child, id) in expected["art"]["kind"]["children"].as_array_mut().unwrap().iter_mut().zip([12, 13]) {
        child["id"] = json!(id);
    }
    expected["art"]["kind"]["spec"]["matches"] = json!([{"keys": [12, 13], "contours": [], "later": true}]);

    let mut copy = was.clone();
    for art in copy.art_mut() {
        let NodeKind::Blend { children, spec } = &mut art.kind else { panic!("expected a blend") };
        for (child, id) in children.iter_mut().zip([12, 13]) {
            Arc::make_mut(child).id = NodeId(id);
        }
        spec.matches[0].keys = [NodeId(12), NodeId(13)];
    }
    update_entry_with_copy(&mut entry, &was, &copy);
    assert_eq!(entry, expected);
}

/// A list that an edit does not touch stays as it is stored, also the rows that its reader leaves out: here the matched
/// points of a blend.
#[test]
fn a_brush_width_edit_keeps_unread_blend_matches() {
    let (mut entry, was) = blend_entry();
    let mut now = was.clone();
    let BrushKind::Art(art) = &mut now.kind else { panic!("expected an art brush") };
    art.width = 50.0;
    let mut expected = entry.clone();
    expected["width"] = json!(50.0);
    update_entry(&mut entry, &was, &now);
    assert_eq!(entry, expected);
}

/// A Hue Shift without a stored key has the color that the art uses most. An edit of the art's color writes the key that
/// the brush had, since the entry would be read with another one. The other parts stay as they are stored.
#[test]
fn an_art_color_edit_keeps_the_inferred_hue_shift_key() {
    let mut entry = serde_json::to_value(art_brush(rect_art(10.0, 4.0), ArtScale::Stretch)).unwrap();
    entry["flow"] = json!(0.5);
    let stored_width = json!(ArtBrush::WIDTH_RANGE.1 + 1.0);
    entry["width"] = stored_width.clone();
    entry["colorization"] = json!({"method": "hueShift", "later": true});
    let was = Brush::from_json(entry.clone()).unwrap();
    assert_eq!(was.kind.colorization(), Colorization::HueShift { key: Color::BLACK });
    let mut now = was.clone();
    let red = Color::rgb(1.0, 0.0, 0.0);
    now.art_mut()[0].appearance = Appearance::basic(Paint::solid(red), Paint::None, 0.0).into();
    update_entry(&mut entry, &was, &now);
    assert_eq!(Brush::from_json(entry.clone()).unwrap(), now);
    assert_eq!((&entry["colorization"]["later"], &entry["flow"]), (&json!(true), &json!(0.5)));
    assert_eq!(entry["width"], stored_width);
}

/// An entry that still reads as another brush once its parts are corrected is written without what it kept. Here the
/// correction gives the art its color, which the Hue Shift without a stored key then takes.
#[test]
fn an_entry_that_still_reads_as_another_brush_keeps_nothing() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let entry = |color| {
        let mut art = rect_art(10.0, 4.0);
        art.appearance = Appearance::basic(Paint::solid(color), Paint::None, 0.0).into();
        let mut brush = art_brush(art, ArtScale::Stretch);
        let BrushKind::Art(art) = &mut brush.kind else { panic!("expected an art brush") };
        art.colorization = Colorization::HueShift { key: red };
        stored_form(&brush)
    };
    let new = entry(blue);
    let mut merged = entry(red);
    merged["colorization"] = json!({"method": "hueShift"});
    merged["later"] = json!(true);
    assert_eq!(Brush::from_json(merged.clone()).unwrap().kind.colorization(), Colorization::HueShift { key: red });
    assert_eq!(read_as_new(merged, new.clone()), new);
}

/// Older versions left the mark of a clipping path on a path that is not the first one of its clip. It is read as
/// nothing, and it stays so when an edit takes out the clipping path before it. The other fields that this version
/// doesn't have stay.
#[test]
fn an_edit_does_not_put_an_unused_value_to_use() {
    let mut art = leaf_art();
    let NodeKind::Group { clip, children } = &mut art.kind else { panic!("not a group") };
    *clip = true;
    let NodeKind::Path { clipping, .. } = &mut Arc::make_mut(&mut children[0]).kind else { panic!("not a path") };
    *clipping = true;
    let mut entry = with_later_fields(&art_brush(art, ArtScale::Stretch));
    entry["art"]["kind"]["children"][1]["kind"]["clipping"] = json!(true);
    let was = Brush::from_json(entry.clone()).unwrap();
    let marks =
        |b: &Brush| -> Vec<bool> { b.art()[0].children().unwrap().iter().map(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. })).collect() };
    assert_eq!(marks(&was), [true, false]);
    let mut now = was.clone();
    now.art_mut()[0].children_mut().unwrap().remove(0);
    let mut expected = entry.clone();
    expected["art"]["kind"]["children"].as_array_mut().unwrap().remove(0);
    expected["art"]["kind"]["children"][0]["kind"].as_object_mut().unwrap().remove("clipping");
    update_entry(&mut entry, &was, &now);
    assert_eq!(entry, expected);
    let read = Brush::from_json(entry).unwrap();
    assert_eq!(marks(&read), [false]);
    assert_eq!(read, now);
}

/// An edit writes the automatic layer name of an object under its present name, and the older name of the field
/// goes: an object that has both can't be read.
#[test]
fn an_edited_entry_has_one_automatic_layer_name() {
    let mut entry = with_later_fields(&leaf());
    entry["art"]["eps_page_layer"] = json!(7);
    let was = Brush::from_json(entry.clone()).unwrap();
    assert_eq!(was.art()[0].extras().auto_layer_name, Some(7));
    let mut now = was.clone();
    now.art_mut()[0].name = Some("Stem".into());
    update_entry(&mut entry, &was, &now);
    assert_eq!(Brush::from_json(entry.clone()).unwrap(), now);
    assert_eq!((entry["art"].get("eps_page_layer"), &entry["art"]["auto_layer_name"]), (None, &json!(7)));
    assert_eq!((&entry["flow"], &entry["art"]["later"]), (&json!(0.5), &json!({ "a": [1, 2] })));
}

/// Art that holds an image gets ids of its own when it is stored and when it is mounted. The fields that this
/// version doesn't have stay with their objects, and so does an entry that can't be read.
#[test]
fn art_with_new_ids_keeps_its_unread_fields() {
    let dots = Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art: linked_art(2.0, 2.0), ..Default::default() }) };
    let entry = with_later_fields(&dots);
    let check = |d: &Document, name: Value| {
        let stored = d.unknown[DOC_KEY].as_array().unwrap();
        assert_eq!((stored.len(), &stored[0]), (2, &later("X")));
        let art = &stored[1]["art"];
        let image = &art["kind"]["children"][1];
        let ids = [art, image].map(|object| object["id"].as_u64());
        assert!(!ids.contains(&Some(0)) && ids[0] != ids[1], "the objects have ids of their own: {ids:?}");
        assert_eq!(art["name"], name);
        assert_eq!((&stored[1]["flow"], &art["later"]), (&json!(0.5), &json!({ "a": [1, 2] })));
        assert_eq!((&image["later"], &image["kind"]["later"]), (&json!("b"), &json!(true)));
    };
    let mut d = storing(json!([later("X"), entry]));
    let lib = library(&d);
    store(&mut d, &lib);
    check(&d, Value::Null);

    let mut d = storing(json!([later("X"), entry]));
    let mut art = StoredArt::read(&d);
    art.mount(&mut d);
    let root = d.mounted_art[0].0.id;
    d.stored_node_mut(root).unwrap().name = Some("changed".into());
    art.write_back(&mut d);
    check(&d, json!("changed"));
}

/// New ids can take more than the ids: a blend whose keys have no ids of their own loses matched points that don't
/// cover all its keys. It keeps its unread fields.
#[test]
fn a_blend_that_loses_its_matches_with_new_ids_keeps_its_unread_fields() {
    let children = vec![Arc::new(rect_art(10.0, 4.0)), Arc::new(rect_art(10.0, 4.0)), Arc::new(linked_art(2.0, 2.0))];
    let art = Node::new(NodeId(0), NodeKind::Blend { children, spec: Box::default() });
    let mut entry = serde_json::to_value(art_brush(art, ArtScale::Stretch)).unwrap();
    entry["art"]["kind"]["spec"]["matches"] = json!([{"keys": [0, 0], "contours": []}]);
    entry["art"]["later"] = json!("a");
    let mut d = storing(json!([entry]));
    let lib = library(&d);
    store(&mut d, &lib);
    let art = &d.unknown[DOC_KEY][0]["art"];
    assert_ne!(art["id"], json!(0));
    assert_eq!((&art["later"], art["kind"]["spec"].get("matches")), (&json!("a"), None));
}
