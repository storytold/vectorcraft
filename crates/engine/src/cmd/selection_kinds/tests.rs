//! The checks that ask about the kinds of the selected objects, against the same checks with every selected object looked
//! at one by one, and how often they look at the document.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::appearance::{AppearanceItem, StrokeLayer};
use vectorcraft_doc::{Document, Effect, MaskEdit, Node, NodeId, NodeKind, Selection, SymbolPart, path_lookups};

use super::{LOOKED_AT, ObjectKinds, unsurveyed};
use crate::cmd::appearance::row_targets;
use crate::cmd::graph::is_design_art;
use crate::cmd::{can_collect_selection, can_join_selection, expand, find_command, selected_member_modes};
use crate::{DocState, Session};

/// The commands behind the checks that ask about kinds and then look at the selected objects, one for each check.
/// [`found_one_by_one`] has the commands that the kinds answer alone.
const COMMANDS: &[&str] = &[
    "addon.image.removeBackground",
    "addon.image.removeColorMask",
    "effect.expandAppearance",
    "object.blend.replaceSpine",
    "object.clippingMask.editContents",
    "object.clippingMask.editMask",
    "object.clippingMask.release",
    "object.intertwine.release",
    "object.mockup.make",
    "object.mockup.release",
    "object.mockup.replaceArtwork",
    "object.objectsOnPath.expand",
    "object.repeat.release",
    "object.slice.release",
    "object.textWrap.release",
    "object.ungroup",
    "select.same.linkBlockSeries",
    "text.thread.create",
    "text.thread.remove",
    "type.createOutlines",
    "type.dynamicText",
    "type.dynamicTextPreset",
    "type.fitHeadline",
    "type.fitTextToPath",
    "type.pathCenter.top",
    "type.pathTextDistance",
    "type.scaleTextAttributes",
];

fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"))
}

/// The object that `cmd` makes with `p`.
fn made(s: &mut Session, cmd: &str, p: Value) -> NodeId {
    let out = run(s, cmd, p);
    NodeId(out["id"].as_u64().unwrap_or_else(|| panic!("{cmd} gives no id: {out}")))
}

/// A square in `cell` of a grid of twenty columns, where it overlaps the next one.
fn square(s: &mut Session, cell: u32) -> NodeId {
    let (x, y) = (35 * (cell % 20), 50 * (cell / 20));
    made(s, "shape.rectangle", json!({"x": x, "y": y, "width": 40, "height": 40}))
}

/// What `cmd` makes of the squares in `cell` and the next one.
fn joined(s: &mut Session, cmd: &str, cell: u32) -> NodeId {
    let pair = [cell, cell + 1].map(|cell| square(s, cell).0);
    run(s, "select.set", json!({"ids": pair}));
    made(s, cmd, json!({}))
}

fn line(s: &mut Session, y: u32) -> NodeId {
    made(s, "shape.line", json!({"x1": 20, "y1": y, "x2": 180, "y2": y + 10}))
}

fn picture(s: &mut Session) -> NodeId {
    let png = vectorcraft_trace::Raster::from_fn(8, 8, |_, _| [90, 90, 90, 255]).encode_png();
    run(s, "file.place", json!({"name": "picture.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false}));
    s.doc().unwrap().selection.objects[0]
}

/// A group of a square and a graph whose columns are drawn with a graph design.
fn group_with_a_graph(s: &mut Session) -> NodeId {
    let tile = made(s, "shape.rectangle", json!({"x": 900, "y": 20, "width": 10, "height": 10}));
    run(s, "select.set", json!({"ids": [tile.0]}));
    run(s, "graph.design", json!({"new": "Tile"}));
    let chart =
        json!({"type": "column", "x": 500, "y": 800, "width": 170, "height": 74, "series": ["a"], "categories": ["x", "y"], "rows": [[4], [9]]});
    let graph = made(s, "graph.create", chart);
    run(s, "graph.column", json!({"id": graph.0, "design": "Tile"}));
    run(s, "select.set", json!({"ids": [graph.0, tile.0]}));
    made(s, "object.group", json!({}))
}

/// The fill and the stroke of a path that Expand leaves as it is.
fn flat() -> [Value; 2] {
    [json!({"color": "#3366cc"}), json!({"none": true})]
}

/// The fill and the stroke of a path that Expand outlines.
fn stroked() -> [Value; 2] {
    [json!({"none": true}), json!({"color": "#202020"})]
}

/// A path that is no live shape, with what the commands for the fill and the stroke make of `paints`.
fn drawn_path(s: &mut Session, paints: [Value; 2]) -> NodeId {
    let path = made(s, "path.create", json!({"d": "M900 500L950 500L950 550Z"}));
    for (cmd, mut paint) in ["paint.setFill", "paint.setStroke"].into_iter().zip(paints) {
        paint["ids"] = json!([path.0]);
        run(s, cmd, paint);
    }
    path
}

/// Opens a document with an object of each kind that the checks look for, each made by its command, and gives the
/// objects by what they are.
fn open_document(s: &mut Session) -> Vec<(&'static str, NodeId)> {
    run(s, "file.new", json!({"width": 1000, "height": 1000}));
    let path = square(s, 0);
    made(s, "object.slice.create", json!({"x": 20, "y": 80, "width": 40, "height": 40}));
    let effect = square(s, 1);
    run(s, "effect.apply", json!({"effect": "distort.roughen", "params": {"size": 3, "detail": 5, "seed": 7}}));
    let [locked, hidden, slice, wrap, symbol, envelope, repeat, mesh, member] = [2, 3, 4, 5, 6, 7, 8, 9, 10].map(|cell| square(s, cell));
    run(s, "object.slice.make", json!({"ids": [slice.0]}));
    run(s, "object.textWrap.make", json!({"ids": [wrap.0]}));
    run(s, "object.mesh.create", json!({"ids": [mesh.0], "rows": 1, "cols": 1}));
    let (spine, frame) = (line(s, 600), line(s, 700));
    let photo = picture(s);
    run(s, "object.setBounds", json!({"x": 600, "y": 600, "width": 300, "height": 300, "reference": 0}));
    let art = made(s, "shape.rectangle", json!({"x": 700, "y": 700, "width": 100, "height": 100}));
    run(s, "select.set", json!({"ids": [photo.0, art.0]}));
    let chart =
        json!({"type": "column", "x": 300, "y": 800, "width": 170, "height": 74, "series": ["a"], "categories": ["x", "y"], "rows": [[4], [9]]});
    let mut objects = vec![
        ("path", path),
        ("path with an effect", effect),
        ("locked path", locked),
        ("hidden path", hidden),
        ("slice", slice),
        ("wrap object", wrap),
        ("mesh", mesh),
        ("mockup", made(s, "object.mockup.make", json!({}))),
        ("image", picture(s)),
        ("open path", line(s, 650)),
        ("symbol instance", made(s, "symbol.new", json!({"name": "Box", "ids": [symbol.0]}))),
        ("envelope", made(s, "object.envelope.makeWithWarp", json!({"ids": [envelope.0], "style": "arc", "bend": 40}))),
        ("repeat", made(s, "object.repeat.grid", json!({"ids": [repeat.0], "rows": 2, "cols": 2}))),
        ("objects on a path", made(s, "object.objectsOnPath.attach", json!({"path": spine.0, "ids": [member.0]}))),
        ("group", joined(s, "object.group", 20)),
        ("clip group", joined(s, "object.clippingMask.make", 22)),
        ("compound path", joined(s, "object.compoundPath.make", 24)),
        ("compound shape", joined(s, "object.compoundShape.make", 26)),
        ("blend", joined(s, "object.blend.make", 28)),
        ("intertwine", joined(s, "object.intertwine.make", 30)),
        ("point type", made(s, "text.create", json!({"x": 20, "y": 800, "text": "Point", "size": 12}))),
        ("area type", made(s, "text.create", json!({"x": 100, "y": 800, "size": 12, "area": {"width": 160, "height": 60}, "text": "Area"}))),
        ("type on a path", made(s, "text.createInPath", json!({"path": frame.0, "mode": "onPath", "text": "O", "size": 18}))),
        ("graph", made(s, "graph.create", chart)),
        ("group with a graph", group_with_a_graph(s)),
    ];
    let second = made(s, "text.create", json!({"x": 100, "y": 880, "size": 12, "area": {"width": 160, "height": 60}, "text": "Second"}));
    run(s, "select.set", json!({"ids": [named(&objects, "area type").0, second.0]}));
    run(s, "text.thread.create", json!({}));
    run(s, "layer.setProps", json!({"id": locked.0, "locked": true}));
    run(s, "layer.setProps", json!({"id": hidden.0, "visible": false}));
    let ramp = json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 1, "color": "#004080"}]}});
    objects.extend([
        ("flat path", drawn_path(s, flat())),
        ("stroked path", drawn_path(s, stroked())),
        ("path with a gradient", drawn_path(s, [ramp, json!({"none": true})])),
    ]);
    objects
}

/// The object of `objects` that is a `what`.
fn named(objects: &[(&'static str, NodeId)], what: &str) -> NodeId {
    objects.iter().find(|(name, _)| *name == what).unwrap_or_else(|| panic!("the document has no {what}")).1
}

/// Every object in `id`, at any depth.
fn inside(s: &Session, id: NodeId) -> Vec<NodeId> {
    let mut out = vec![];
    s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| out.push(n.id));
    out.split_off(1)
}

/// Selects `ids` as they are given, ids that name no object included.
fn select(s: &mut Session, ids: &[NodeId]) {
    s.doc_mut().unwrap().selection = Selection { objects: ids.to_vec(), ..Selection::default() };
}

/// What the checks say about the selection, without the lists that name each selected object.
fn offers(s: &Session) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = COMMANDS.iter().map(|id| (*id, format!("{:?}", find_command(id).unwrap().offered(s)))).collect();
    out.extend([
        ("Join", format!("{:?}", can_join_selection(s))),
        ("Collect in New Layer", can_collect_selection(s.doc().unwrap()).to_string()),
        ("Expand waits for Expand Appearance", expand::has_appearance(s).to_string()),
        ("Expand", expand::has_expandable(s).to_string()),
        ("aligned rows", s.can_edit_aligned_appearance_rows().to_string()),
        ("Graph Data", crate::has_graph_selection(s).to_string()),
    ]);
    out
}

/// The commands that the kinds of the selected objects answer alone: whether a look at the objects one by one finds what
/// each of them works on, and what it says when it finds none.
fn found_one_by_one(st: &DocState) -> [(&'static str, bool, &'static str); 8] {
    let objects = || st.selection.objects.iter().filter_map(|id| st.doc.node(*id));
    let image = objects().any(|n| matches!(n.kind, NodeKind::Image(_)));
    let holds_path = |n: &Node| {
        let mut found = false;
        n.walk(&mut |child| found |= matches!(child.kind, NodeKind::Path { guide: false, .. }));
        found
    };
    // The objects that hold a selected one count from `from` steps above it: 0 is the object itself.
    let around = |from: usize, test: fn(&Node) -> bool| {
        let mut ways = st.selection.objects.iter().filter_map(|id| st.doc.ancestry(*id));
        ways.any(|way| way.iter().rev().skip(from).any(|id| st.doc.node(*id).is_some_and(test)))
    };
    let live = |test: fn(&Node) -> bool| st.selection.symbol_part.is_none() && around(0, test);
    [
        ("object.path.simplify", objects().any(holds_path), "select a path"),
        ("addon.image.colorMask", image, "select an image"),
        ("object.createObjectMosaic", image, "select an image"),
        ("object.blend.release", live(|n| matches!(n.kind, NodeKind::Blend { .. })), "select a blend"),
        ("object.envelope.release", live(|n| matches!(n.kind, NodeKind::Envelope { .. })), "select an envelope"),
        ("object.mesh.expand", live(|n| matches!(n.kind, NodeKind::Mesh(_))), "select a gradient mesh"),
        ("object.compoundShape.release", around(0, Node::is_compound_shape), "select a compound shape"),
        ("object.compoundShape.setMode", around(1, Node::is_compound_shape), "select members of a compound shape"),
    ]
}

/// [`offers`] with the lists that the Appearance and Pathfinder panels read.
fn answers(s: &Session) -> Vec<(&'static str, String)> {
    let mut out = offers(s);
    let stacks: Vec<NodeId> = s.doc().unwrap().appearance_selection().map(|n| n.id).collect();
    let rows = |p: Value| format!("{:?}", row_targets(s, &p, "appearance.setItem").map_err(|e| e.to_string()));
    out.extend([
        ("stacks", format!("{stacks:?}")),
        ("row targets", rows(json!({}))),
        ("row targets in the contents", rows(json!({"target": "contents"}))),
        ("modes", format!("{:?}", selected_member_modes(s))),
    ]);
    out
}

/// A state that the checks ask about beside the kinds of the selected objects, by its name. The function sets it for a
/// document with the group given.
type State = (&'static str, fn(&mut DocState, NodeId));

const PLAIN: State = ("no other state", |_, _| {});

const PICKED_SLICE: State = ("a slice picked with the Slice Selection tool", |st, _| {
    st.selection.objects.clear();
    st.selection.slices = vec![st.doc.slices[0].id];
});

const TARGETED_LAYER_SLICE: State = ("a target circle on a sliced layer", |st, group| {
    let layer = st.doc.ancestry(group).unwrap()[0];
    Arc::make_mut(&mut st.doc).node_mut(layer).unwrap().extras_mut().slice = Some(Box::default());
    st.selection.objects.clear();
    st.selection.target = Some(layer);
});

const PAINTED_LAYER: State = ("a layer with a stroke and an effect of its own", |st, group| {
    let layer = st.doc.ancestry(group).unwrap()[0];
    let look = &mut Arc::make_mut(&mut st.doc).node_mut(layer).unwrap().appearance;
    look.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb8(255, 0, 0)), 3.0)));
    look.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 4}), visible: true });
});

const STATES: &[State] = &[
    PICKED_SLICE,
    TARGETED_LAYER_SLICE,
    PAINTED_LAYER,
    ("a layer that clips", |st, group| {
        let at = st.doc.index_path(group).unwrap()[0];
        let layer = Arc::make_mut(&mut Arc::make_mut(&mut st.doc).layers[at]);
        let NodeKind::Layer { clip, .. } = &mut layer.kind else { panic!("the group is in no layer") };
        *clip = true;
    }),
    ("a mask that is edited", |st, group| {
        let layer = st.doc.ancestry(group).unwrap()[0];
        Arc::make_mut(&mut st.doc).mask_edit = Some(MaskEdit { object: group, layer });
    }),
    ("an isolated group", |st, group| st.isolation = Some(group)),
    ("a target circle on a group", |st, group| st.selection.target = Some(group)),
    ("a target circle on a layer", |st, group| st.selection.target = Some(st.doc.ancestry(group).unwrap()[0])),
    ("a symbol part", |st, group| st.selection.symbol_part = Some(SymbolPart { instance: group, path: vec![0] })),
    ("a highlighted row", |st, group| st.layer_rows = vec![group]),
];

/// Selects `ids` in `clean` in the state given, and compares the answers with those that look at every selected object.
fn agree(s: &mut Session, clean: &Arc<Document>, (state, set): State, group: NodeId, ids: &[NodeId]) {
    select(s, ids);
    let st = s.doc_mut().unwrap();
    st.doc = Arc::clone(clean);
    (st.isolation, st.layer_rows) = (None, vec![]);
    set(st, group);
    let mut baseline = unsurveyed(|| answers(s));
    // Join asks for a path first, which the kinds answer alone.
    if let Err(reason) = crate::cmd::has_selected_path(s) {
        baseline.iter_mut().find(|(name, _)| *name == "Join").unwrap().1 = format!("{:?}", Err::<(), _>(reason));
    }
    assert_eq!(answers(s), baseline, "{state}, {ids:?} selected");

    for (id, found, reason) in found_one_by_one(s.doc().unwrap()) {
        let offered = find_command(id).unwrap().offered(s);
        assert_eq!(offered.is_ok(), found, "{id}, {state}, {ids:?} selected: {offered:?}");
        // With nothing selected, or a part of a symbol instance, some commands name that as the reason.
        if state == PLAIN.0 && !ids.is_empty() && !found {
            let expected = Err(reason.to_string());
            assert_eq!(offered, expected, "{id}, {ids:?} selected");
            if id == "object.path.simplify" {
                assert_eq!(can_join_selection(s), expected, "Join, {ids:?} selected");
            }
        }
        if id == "object.blend.release" {
            assert_eq!(s.has_selected_blend(), found, "Blend Options, {state}, {ids:?} selected");
        }
    }
}

#[test]
fn the_checks_answer_as_when_they_look_at_every_selected_object() {
    const STALE: NodeId = NodeId(999_999);
    let mut s = Session::new();
    let objects = open_document(&mut s);
    let empty_layer = made(&mut s, "layer.new", json!({}));
    let clean = Arc::clone(&s.doc().unwrap().doc);
    let (path, group) = (named(&objects, "path"), named(&objects, "group"));
    let art_layer = clean.ancestry(group).unwrap()[0];
    let mut all: Vec<NodeId> = objects.iter().map(|(_, id)| *id).collect();
    agree(&mut s, &clean, PLAIN, group, &all);
    all.extend([art_layer, empty_layer]);
    for id in &all {
        for state in [PLAIN].iter().chain(STATES) {
            agree(&mut s, &clean, *state, group, &[*id]);
        }
        agree(&mut s, &clean, PLAIN, group, &[path, *id]);
    }
    let odd: [&[NodeId]; 5] = [&[], &[STALE], &[STALE, path], &[path, STALE, path], &all];
    for ids in odd {
        agree(&mut s, &clean, PLAIN, group, ids);
    }
    assert_eq!(inside(&s, group).len(), 2, "the group holds its two squares");
    for (_, id) in &objects {
        let held = inside(&s, *id);
        for member in &held {
            agree(&mut s, &clean, PLAIN, group, &[*member]);
        }
        agree(&mut s, &clean, PLAIN, group, &held);
        agree(&mut s, &clean, PLAIN, group, &[&held[..], &[*id]].concat());
    }
}

#[test]
fn each_command_is_offered_for_its_kind_of_object_and_not_for_a_plain_path() {
    let mut s = Session::new();
    let objects = open_document(&mut s);
    let offered = |s: &Session, cmd: &str| find_command(cmd).unwrap().offered(s);
    let rows: [(&str, &[&str]); _] = [
        ("addon.image.colorMask", &["image"]),
        ("addon.image.removeBackground", &["image"]),
        ("effect.expandAppearance", &["path with an effect"]),
        ("object.blend.release", &["blend"]),
        ("object.blend.replaceSpine", &["blend", "open path"]),
        ("object.blend.reverseSpine", &["blend"]),
        ("object.clippingMask.editContents", &["clip group"]),
        ("object.clippingMask.editMask", &["clip group"]),
        ("object.clippingMask.release", &["clip group"]),
        ("object.compoundShape.release", &["compound shape"]),
        ("object.envelope.release", &["envelope"]),
        ("object.intertwine.release", &["intertwine"]),
        ("object.mesh.expand", &["mesh"]),
        ("object.mockup.make", &["image", "path"]),
        ("object.mockup.release", &["mockup"]),
        ("object.mockup.replaceArtwork", &["mockup", "path"]),
        ("object.objectsOnPath.expand", &["objects on a path"]),
        ("object.repeat.release", &["repeat"]),
        ("object.slice.release", &["slice"]),
        ("object.textWrap.release", &["wrap object"]),
        ("object.ungroup", &["group"]),
        ("select.same.linkBlockSeries", &["point type"]),
        ("text.thread.remove", &["area type"]),
        ("type.createOutlines", &["area type"]),
        ("type.dynamicTextPreset", &["type on a path"]),
        ("type.fitHeadline", &["area type"]),
        ("type.fitTextToPath", &["point type"]),
    ];
    for (cmd, kinds) in rows {
        let ids: Vec<NodeId> = kinds.iter().map(|what| named(&objects, what)).collect();
        select(&mut s, &ids);
        assert_eq!(offered(&s, cmd), Ok(()), "{cmd} with {kinds:?} selected");
        select(&mut s, &[named(&objects, "path")]);
        assert!(offered(&s, cmd).is_err(), "{cmd} with a plain path selected");
    }
    // A member of a compound shape takes another mode, and the compound shape itself does not.
    let shape = named(&objects, "compound shape");
    let members = inside(&s, shape);
    assert_eq!(members.len(), 2, "two squares make the compound shape");
    select(&mut s, &members[..1]);
    assert_eq!(offered(&s, "object.compoundShape.setMode"), Ok(()));
    select(&mut s, &[shape]);
    assert!(offered(&s, "object.compoundShape.setMode").is_err());
}

/// Expand is offered for the live shape, the stroke, the gradient or the effect of a path, and not for a flat fill alone.
/// A path keeps its stroke in a layer whose own stroke has an effect to follow.
#[test]
fn expand_is_offered_for_a_path_with_something_to_expand() {
    let mut s = Session::new();
    let objects = open_document(&mut s);
    let clean = Arc::clone(&s.doc().unwrap().doc);
    let (flat, group) = (named(&objects, "flat path"), named(&objects, "group"));
    let rows = [
        (PLAIN, "flat path", false),
        (PLAIN, "stroked path", true),
        (PLAIN, "path with a gradient", true),
        (PLAIN, "path with an effect", true),
        (PLAIN, "path", true),
        (PAINTED_LAYER, "flat path", false),
        (PAINTED_LAYER, "stroked path", false),
        (PAINTED_LAYER, "path", true),
    ];
    for (state, what, offered) in rows {
        agree(&mut s, &clean, state, group, &[flat, named(&objects, what)]);
        assert_eq!(expand::has_expandable(&s), offered, "a flat path and a {what}, {}", state.0);
    }
}

/// Once the kinds of many selected paths are known, the check of Expand looks up none of the flat ones, and only the
/// first of the stroked ones.
#[test]
fn expand_looks_up_few_of_many_paths() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 800}));
    for (what, paints, offered, lookups) in [("flat", flat(), false, 0), ("stroked", stroked(), true, 1)] {
        let paths: Vec<NodeId> = (0..40).map(|_| drawn_path(&mut s, paints.clone())).collect();
        select(&mut s, &paths);
        assert_eq!(expand::has_expandable(&s), offered, "40 {what} paths");
        let before = path_lookups();
        assert_eq!(expand::has_expandable(&s), offered, "40 {what} paths asked about again");
        assert_eq!(path_lookups() - before, lookups, "lookups for 40 {what} paths");
    }
}

/// Object > Slice > Release works on a slice that no selected object stands for: one picked with the Slice Selection tool,
/// and a layer that is a slice and has its target circle chosen.
#[test]
fn release_slice_is_offered_for_a_picked_slice_or_targeted_layer() {
    let mut s = Session::new();
    let objects = open_document(&mut s);
    let clean = Arc::clone(&s.doc().unwrap().doc);
    let group = named(&objects, "group");
    for (name, set) in [PICKED_SLICE, TARGETED_LAYER_SLICE] {
        agree(&mut s, &clean, (name, set), group, &[]);
        assert_eq!(find_command("object.slice.release").unwrap().offered(&s), Ok(()), "{name}");
    }
}

/// A command that the kinds of the selected objects answer alone looks at none of them when it is asked again, also when
/// only the last one is of its kind.
#[test]
fn a_kind_that_only_the_last_object_has_is_not_looked_for_again() {
    let mut s = Session::new();
    let objects = open_document(&mut s);
    let shape = named(&objects, "compound shape");
    let rows = [
        ("object.path.simplify", named(&objects, "path")),
        ("object.createObjectMosaic", named(&objects, "image")),
        ("object.blend.release", named(&objects, "blend")),
        ("object.compoundShape.release", shape),
        ("object.compoundShape.setMode", inside(&s, shape)[0]),
    ];
    for (id, last) in rows {
        select(&mut s, &[named(&objects, "point type"), named(&objects, "area type"), last]);
        let command = find_command(id).unwrap();
        assert_eq!(command.offered(&s), Ok(()), "{id} finds the last object");
        LOOKED_AT.set(0);
        let before = path_lookups();
        assert_eq!(command.offered(&s), Ok(()), "{id} asked again");
        assert_eq!((LOOKED_AT.get(), path_lookups() - before), (0, 0), "{id} asked again");
    }
}

/// An edit of the contents of a selected group takes the square in it, and not the art that the graph beside the square
/// draws from its design.
#[test]
fn an_edit_of_the_contents_of_a_group_leaves_out_the_art_of_a_graph_design() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 1000, "height": 1000}));
    let group = group_with_a_graph(&mut s);
    select(&mut s, &[group]);
    let d = &s.doc().unwrap().doc;
    let held = inside(&s, group);
    let art: Vec<NodeId> = held.iter().copied().filter(|id| is_design_art(d, *id)).collect();
    let square = d.node(group).unwrap().children().unwrap().iter().find(|n| n.path_data().is_some()).expect("the square is in the group").id;
    let targets = row_targets(&s, &json!({"target": "contents"}), "appearance.setItem").unwrap();
    assert!(targets.contains(&square), "{targets:?} without the square {square:?}");
    assert!(!art.is_empty(), "the graph draws its columns with the design");
    assert!(art.iter().all(|id| !targets.contains(id)), "{targets:?} with art of the design, {art:?}");
}

/// The type in a selected group is looked for again once the document changes, with the same group selected.
#[test]
fn type_put_into_the_selected_group_counts_at_once() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let [first, second] = [50, 100].map(|y| made(&mut s, "text.create", json!({"x": 20, "y": y, "text": "Type", "size": 12})));
    let beside = square(&mut s, 5);
    run(&mut s, "select.set", json!({"ids": [first.0, beside.0]}));
    let group = made(&mut s, "object.group", json!({}));
    let fits = |s: &Session| find_command("type.fitTextToPath").unwrap().offered(s);
    select(&mut s, &[group]);
    assert_eq!(fits(&s), Ok(()), "one type object in the group");
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let moved = doc.remove(second).unwrap();
    doc.insert(Some(group), 0, Arc::unwrap_or_clone(moved)).unwrap();
    assert_eq!(inside(&s, group).len(), 3, "the square and both type objects");
    assert!(fits(&s).is_err(), "two type objects in the group");
    select(&mut s, &[first]);
    assert_eq!(fits(&s), Ok(()), "one of them selected on its own");
}

/// A question about what the selected objects hold walks through them only as far as its answer needs, and one about the
/// objects themselves does not go into them.
#[test]
fn a_question_goes_into_a_selected_group_only_as_far_as_its_answer_needs() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 800}));
    let squares: Vec<u64> = (0..50).map(|cell| square(&mut s, cell).0).collect();
    run(&mut s, "select.set", json!({"ids": squares}));
    let group = made(&mut s, "object.group", json!({}));
    let ask = |s: &Session, kinds: ObjectKinds| {
        LOOKED_AT.set(0);
        (s.doc().unwrap().selects_none(kinds), LOOKED_AT.get())
    };
    select(&mut s, &[]);
    assert_eq!(ask(&s, ObjectKinds::GROUP | ObjectKinds::HOLDS_PATH), (true, 0), "nothing is selected");
    select(&mut s, &[group]);
    assert_eq!(ask(&s, ObjectKinds::HOLDS_PATH), (false, 2), "the group and the first square in it");
    assert_eq!(ask(&s, ObjectKinds::IMAGE), (true, 1), "the group alone");
    assert_eq!(ask(&s, ObjectKinds::HOLDS_TEXT), (true, 51), "the group and every square, as no type is in it");
    assert_eq!(ask(&s, ObjectKinds::HOLDS_BRUSH), (true, 0), "the walk for the type met no brush either");
    assert_eq!(ask(&s, ObjectKinds::GROUP | ObjectKinds::HOLDS_PATH), (false, 0), "both are known");
}

/// The checks look at each selected object twice between them: once for its kinds and once for what it holds.
#[test]
fn the_checks_of_a_large_selection_share_their_walks_over_it() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 800}));
    let squares: Vec<NodeId> = (0..300).map(|cell| square(&mut s, cell)).collect();
    let can_expand = |answers: &[(&str, String)]| answers.iter().any(|(check, answer)| *check == "effect.expandAppearance" && answer == "Ok(())");
    // A question that ends at the first square adds one look to the two at each of them.
    let looked_twice = |squares: u64, when: &str| {
        let looks = LOOKED_AT.replace(0);
        assert!((2 * squares..3 * squares).contains(&looks), "{when}: {looks} looks at {squares} squares");
    };
    select(&mut s, &squares);
    LOOKED_AT.set(0);
    let first = offers(&s);
    looked_twice(300, "a new selection");
    assert!(!can_expand(&first), "the squares are plain");
    let before = path_lookups();
    assert_eq!(offers(&s), first);
    let looked_up = path_lookups() - before;
    assert!(looked_up < 300, "{looked_up} lookups for the checks of 300 selected objects");
    assert_eq!(LOOKED_AT.get(), 0, "the same selection asked about again");
    select(&mut s, &squares[1..]);
    assert_eq!(offers(&s), first, "the other squares are plain too");
    looked_twice(299, "another selection");
    let square = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(squares[7]).unwrap();
    square.appearance.effects.push(Effect { id: "distort.roughen".into(), params: json!({"size": 3}), visible: true });
    assert!(can_expand(&offers(&s)), "the edited square has an effect to expand");
    looked_twice(299, "the same objects in an edited document");
}
