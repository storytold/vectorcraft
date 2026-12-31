//! Fill and stroke given to a path of a compound path paint the compound path (#3692): the
//! compound holds the paint, so a member's own appearance is never drawn. The proxies and the Stroke
//! panel show the compound's paint for a member (#11855), and the paint a member keeps is not shown.

use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::Knockout;

use crate::*;

include!("../../../engine/src/tests/support/compoundpaint.rs");

/// A compound path of two black rectangles and a loose black rectangle → (compound, members, loose).
fn compound() -> (Session, NodeId, Vec<NodeId>, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "object.compoundPath.make", json!({}));
    let compound = s.doc().unwrap().selection.objects[0];
    let loose = rect(&mut s, 100.0);
    run(&mut s, "paint.setFill", json!({"color": "#000000", "ids": [compound.0, loose.0]}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": [compound.0, loose.0]}));
    let doc = &s.doc().unwrap().doc;
    let members: Vec<NodeId> = doc.node(compound).unwrap().children().into_iter().flatten().map(|m| m.id).collect();
    assert_eq!(members.len(), 2);
    (s, compound, members, loose)
}

/// The hex of `id`'s own top fill (`fill`) or stroke, `None` when it has none or it isn't solid.
fn paint(s: &Session, id: NodeId, fill: bool) -> Option<String> {
    match s.doc().unwrap().doc.node(id).unwrap().appearance.paint_at(None, fill)? {
        Paint::Solid { color, .. } => Some(color.to_hex()),
        _ => None,
    }
}

fn solid(hex: &str) -> Option<String> {
    Some(hex.to_string())
}

#[test]
fn a_fill_given_to_a_member_id_paints_its_compound() {
    let (mut s, compound, members, loose) = compound();
    let member_paint = paint(&s, members[0], true);
    run(&mut s, "paint.setFill", json!({"color": "#ff00ff", "ids": [members[0].0, members[1].0, loose.0]}));
    assert_eq!(paint(&s, compound, true), solid("#ff00ff"), "the compound path takes the fill");
    assert_eq!(paint(&s, loose, true), solid("#ff00ff"));
    assert_eq!(paint(&s, members[0], true), member_paint, "the member's own appearance is left alone");
    assert_eq!(paint(&s, compound, false), solid("#000000"), "the stroke stays");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(paint(&s, compound, true), solid("#000000"), "one undo step");
}

#[test]
fn a_stroke_given_to_a_selected_member_paints_its_compound() {
    let (mut s, compound, members, _) = compound();
    run(&mut s, "select.set", json!({"ids": [members[1].0]}));
    run(&mut s, "paint.setStroke", json!({"color": "#00ff00"}));
    assert_eq!(paint(&s, compound, false), solid("#00ff00"));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    assert_eq!(paint(&s, compound, true), solid("#0000ff"));
}

#[test]
fn the_members_of_one_compound_are_one_target() {
    let (mut s, compound, members, _) = compound();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [compound.0]}));
    // Swapped once per id, the two members would swap the compound path back.
    run(&mut s, "paint.swap", json!({"ids": [members[0].0, members[1].0]}));
    assert_eq!(paint(&s, compound, true), solid("#000000"), "swapped once, not once per member");
    assert_eq!(paint(&s, compound, false), solid("#ff0000"));
}

#[test]
fn a_group_with_a_compound_still_paints_the_compound_once() {
    let (mut s, compound, _, loose) = compound();
    run(&mut s, "select.set", json!({"ids": [compound.0, loose.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [group.0]}));
    run(&mut s, "paint.swap", json!({"ids": [group.0]}));
    assert_eq!(paint(&s, compound, true), solid("#000000"));
    assert_eq!(paint(&s, compound, false), solid("#ff0000"));
    assert_eq!(paint(&s, loose, false), solid("#ff0000"));
}

/// Gives `id`, a member of a compound, a `color` fill and a `color` stroke of `weight` pt of its own, which
/// are never drawn: an imported file can keep them.
fn give_unused_paint(s: &mut Session, id: NodeId, color: &str, weight: f64) {
    let paint = Paint::solid(Color::from_hex(color).unwrap());
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let ap = &mut d.node_mut(id).unwrap().appearance;
    ap.set_fill(paint.clone());
    ap.set_stroke(paint);
    ap.stroke_mut().unwrap().width = weight;
}

/// The hex of the fill and of the stroke the proxies show, and the weight the Stroke panel shows.
fn shown(s: &Session) -> (String, String, f64) {
    let (fill, stroke) = s.proxy_paints();
    (fill.color().unwrap().to_hex(), stroke.color().unwrap().to_hex(), s.shown_stroke().unwrap().width)
}

/// A compound made by `make` of two rectangles with unused paints that differ, painted red with a blue
/// 5 pt stroke → (compound, members, a loose rectangle).
fn compound_with_unused_paint(make: &str) -> (Session, NodeId, [NodeId; 2], NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let members = [rect(&mut s, 0.0), rect(&mut s, 10.0)];
    let loose = rect(&mut s, 100.0);
    run(&mut s, "select.set", json!({"ids": [members[0].0, members[1].0]}));
    let compound = NodeId(run(&mut s, make, json!({}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [compound.0]}));
    run(&mut s, "paint.setStroke", json!({"color": "#0000ff", "ids": [compound.0]}));
    run(&mut s, "stroke.set", json!({"weight": 5, "ids": [compound.0]}));
    give_unused_paint(&mut s, members[0], "#00ff00", 2.975);
    give_unused_paint(&mut s, members[1], "#ffff00", 9.0);
    (s, compound, members, loose)
}

const COMPOUNDS: [&str; 2] = ["object.compoundPath.make", "object.compoundShape.make"];

#[test]
fn pathfinder_effect_on_selected_compound_members_edits_the_compound_without_regrouping() {
    for make in COMPOUNDS {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 100}));
        let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        run(&mut s, make, json!({}));
        let compound = s.doc().unwrap().selection.objects[0];
        let before = s.doc().unwrap().doc.node(compound).unwrap().clone();
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let result = run(&mut s, "effect.apply", json!({"effect": "pathfinder.add"}));
        assert_eq!(result["ids"], json!([compound.0]), "{make}");
        let after = s.doc().unwrap().doc.node(compound).unwrap();
        assert_eq!(after.children(), before.children(), "{make} must preserve its original members and their hierarchy");
        assert_eq!(after.appearance.effects.last().unwrap().id, "pathfinder.add", "{make}");
    }
}

/// #11855: the proxies and the Stroke panel show the compound's paints for a selected member, for both
/// and for the compound itself, and they are not mixed, though the members' unused paints differ.
#[test]
fn the_paints_of_a_compound_show_for_its_members() {
    for make in COMPOUNDS {
        let (mut s, compound, [a, b], loose) = compound_with_unused_paint(make);
        for ids in [vec![a], vec![a, b], vec![compound], vec![compound, b]] {
            run(&mut s, "select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
            assert_eq!(shown(&s), ("#ff0000".into(), "#0000ff".into(), 5.0), "{make} {ids:?}");
            assert_eq!(s.proxy_mixed(), (false, false), "{make} {ids:?}");
            assert!(!s.active().unwrap().stroke_mixed().weight, "{make} {ids:?}");
            assert_eq!((s.paint.fill.color().unwrap().to_hex(), s.paint.stroke_width), ("#ff0000".into(), 5.0), "{make} {ids:?}: new art");
        }
        run(&mut s, "select.set", json!({"ids": [a.0, loose.0]}));
        assert_eq!(s.proxy_mixed(), (true, true), "{make}: the loose path's paints differ");
        assert!(s.active().unwrap().stroke_mixed().weight, "{make}");
        // Each command's result shows at once.
        run(&mut s, "select.set", json!({"ids": [b.0]}));
        run(&mut s, "paint.setFill", json!({"color": "#00ffff"}));
        run(&mut s, "stroke.set", json!({"weight": 7}));
        assert_eq!(shown(&s), ("#00ffff".into(), "#0000ff".into(), 7.0), "{make}");
        assert_eq!(paint(&s, b, true), solid("#ffff00"), "{make}: the member's own paint is left alone");
    }
}

/// Inverting a selected or given member recolors its compound once and leaves every member's
/// own appearance unchanged, including groups and Live Paint groups inside a compound shape.
#[test]
fn inverting_compound_members_recolors_only_the_compound() {
    for (make, nested) in [
        ("object.compoundPath.make", None),
        ("object.compoundShape.make", None),
        ("object.compoundShape.make", Some("object.group")),
        ("object.compoundShape.make", Some("livePaint.make")),
    ] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 100}));
        let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
        let member = if let Some(nested) = nested {
            run(&mut s, "select.set", json!({"ids": [a.0]}));
            NodeId(run(&mut s, nested, json!({}))["id"].as_u64().unwrap())
        } else {
            a
        };
        run(&mut s, "select.set", json!({"ids": [member.0, b.0]}));
        let compound = NodeId(run(&mut s, make, json!({}))["id"].as_u64().unwrap());
        run(&mut s, "paint.setStroke", json!({"color": "#0000ff", "ids": [compound.0]}));
        give_unused_paint(&mut s, member, "#00ff00", 2.0);
        give_unused_paint(&mut s, b, "#ffff00", 9.0);
        let appearances = |s: &Session| {
            let mut own = vec![];
            s.doc().unwrap().doc.node(compound).unwrap().walk(&mut |n| {
                if n.id != compound {
                    own.push((n.id, n.appearance.clone()));
                }
            });
            own
        };
        let before = appearances(&s);
        s.fill_active = true;
        for given in [false, true] {
            for ids in [vec![member.0], vec![member.0, b.0]] {
                run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [compound.0]}));
                run(&mut s, "select.set", json!({"ids": ids}));
                assert_eq!(s.appearance_item(), None);
                let params = if given { json!({"ids": ids}) } else { json!({}) };
                run(&mut s, "paint.invert", params);
                assert_eq!(paint(&s, compound, true), solid("#00ffff"), "{make} {nested:?} {given} {ids:?}");
                let (fill, stroke) = s.proxy_paints();
                assert_eq!(fill.color().unwrap().to_hex(), "#00ffff");
                assert_eq!(stroke.color().unwrap().to_hex(), "#0000ff");
                assert_eq!(appearances(&s), before, "every member keeps its own appearance");
            }
        }
    }
}

/// A member that leaves the selection takes out only its own share of the compound's paints: the other
/// member is still compared with the loose path.
#[test]
fn a_member_taken_out_of_the_selection_leaves_the_other_members_paints() {
    for make in COMPOUNDS {
        let (mut s, _, [a, b], loose) = compound_with_unused_paint(make);
        let loose_weight = s.doc().unwrap().doc.node(loose).unwrap().appearance.stroke().unwrap().width;
        run(&mut s, "select.set", json!({"ids": [a.0, b.0, loose.0]}));
        (s.paint.fill, s.paint.stroke_width) = (Paint::None, 0.5);
        run(&mut s, "select.toggle", json!({"id": a.0}));
        assert_eq!((s.paint.fill.clone(), s.paint.stroke_width), (Paint::None, 0.5), "{make}: b and the loose path differ");
        run(&mut s, "select.toggle", json!({"id": b.0}));
        assert_eq!(s.paint.stroke_width, loose_weight, "{make}: the loose path alone");
        run(&mut s, "select.toggle", json!({"id": loose.0}));
        run(&mut s, "select.add", json!({"ids": [a.0]}));
        assert_eq!(s.paint.stroke_width, 5.0, "{make}: the compound's weight");
    }
}

/// With New Art Has Basic Appearance off, new art takes the appearance that draws a selected member.
#[test]
fn new_art_takes_the_compounds_appearance_for_a_member() {
    for make in COMPOUNDS {
        let (mut s, compound, [a, _], _) = compound_with_unused_paint(make);
        run(&mut s, "object.setProps", json!({"ids": [compound.0], "opacity": 50}));
        run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
        run(&mut s, "select.set", json!({"ids": [a.0]}));
        run(&mut s, "select.none", json!({}));
        let new = rect(&mut s, 150.0);
        assert_eq!(paint(&s, new, true), solid("#ff0000"), "{make}");
        let n = s.doc().unwrap().doc.node(new).unwrap();
        assert_eq!((n.appearance.stroke().unwrap().width, n.opacity), (5.0, 0.5), "{make}");
        // A compound without fills and strokes draws nothing, whatever its members keep.
        for _ in 0..2 {
            run(&mut s, "appearance.removeItem", json!({"ids": [compound.0], "index": 0}));
        }
        run(&mut s, "select.set", json!({"ids": [a.0]}));
        run(&mut s, "select.none", json!({}));
        let bare = rect(&mut s, 160.0);
        let n = s.doc().unwrap().doc.node(bare).unwrap();
        assert!(n.appearance.fill_paint().is_none() && n.appearance.stroke_paint().is_none(), "{make}: {:?}", n.appearance);
    }
}

/// The contrast is measured with the color that draws a selected member, the compound's.
#[test]
fn contrast_measures_the_compounds_color_for_a_member() {
    for make in COMPOUNDS {
        let (mut s, compound, [a, b], loose) = compound_with_unused_paint(make);
        s.fill_active = true;
        let red = run(&mut s, "color.contrast", json!({"color": "#ff0000", "against": "#ffffff"}));
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        assert_eq!(run(&mut s, "color.contrast", json!({"against": "#ffffff"}))["ratio"], red["ratio"], "{make}");
        // Beside art of the same color at another opacity a shown member counts, as its compound, and a hidden one does not.
        run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [loose.0]}));
        run(&mut s, "object.setProps", json!({"ids": [compound.0], "opacity": 50}));
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(a).unwrap().visible = false;
        s.doc_mut().unwrap().selection.set([loose, b]);
        let e = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err().to_string();
        assert!(e.contains("colors differ"), "{make}: {e}");
        s.doc_mut().unwrap().selection.set([loose, a]);
        assert_eq!(run(&mut s, "color.contrast", json!({"against": "#ffffff"}))["ratio"], red["ratio"], "{make}");
    }
}

#[test]
fn contrast_uses_a_groups_top_fill_when_the_active_compound_row_is_missing() {
    let (mut s, compound, [member, _], child) = compound_with_unused_paint(COMPOUNDS[0]);
    let other_child = rect(&mut s, 145.0);
    run(&mut s, "paint.setFill", json!({"color": "#0000ff", "ids": [child.0, other_child.0]}));
    run(&mut s, "select.set", json!({"ids": [child.0, other_child.0]}));
    let group = run(&mut s, "object.group", json!({}))["id"].clone();
    run(&mut s, "appearance.addFill", json!({"ids": [group]}));
    run(&mut s, "appearance.setItem", json!({"ids": [group], "index": 0, "color": "#ff0000", "opacity": 50}));
    run(&mut s, "appearance.addFill", json!({"ids": [compound.0]}));
    run(&mut s, "select.set", json!({"ids": [member.0, group]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 2}));
    s.fill_active = true;
    let expected = run(&mut s, "color.contrast", json!({"color": "#ff0000", "against": "#ffffff", "opacity": 100}));
    let measured = run(&mut s, "color.contrast", json!({"against": "#ffffff", "opacity": 100}));
    assert_eq!(measured["ratio"], expected["ratio"]);
}

/// With a fill row active, a selected group without fills of its own counts with its contents' colors: beside an active
/// row of no paint they differ from it.
#[test]
fn contrast_reads_the_contents_of_a_group_without_rows_beside_an_active_row() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let (first, a, b) = (rect(&mut s, 10.0), rect(&mut s, 120.0), rect(&mut s, 145.0));
    run(&mut s, "paint.setFill", json!({"none": true, "ids": [first.0]}));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff", "ids": [a.0, b.0]}));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let group = run(&mut s, "object.group", json!({}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [first.0, group]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    s.fill_active = true;
    let e = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err().to_string();
    assert!(e.contains("colors differ"), "{e}");
}

#[test]
fn contrast_accepts_matching_group_contents_beside_an_active_row() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let (first, a, b) = (rect(&mut s, 10.0), rect(&mut s, 120.0), rect(&mut s, 145.0));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff", "ids": [first.0, a.0, b.0]}));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let group = run(&mut s, "object.group", json!({}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [first.0, group]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    s.fill_active = true;
    assert!(!s.proxy_mixed().0);
    let expected = run(&mut s, "color.contrast", json!({"color": "#0000ff", "against": "#ffffff"}));
    let measured = run(&mut s, "color.contrast", json!({"against": "#ffffff"}));
    assert_eq!(measured["ratio"], expected["ratio"]);

    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [b.0]}));
    assert_eq!(s.appearance_item(), Some(0));
    assert!(s.proxy_mixed().0);
    let e = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err().to_string();
    assert!(e.contains("colors differ"), "{e}");
}

#[test]
fn contrast_reads_a_targeted_layers_active_fill_row() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 60.0));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [a.0]}));
    run(&mut s, "paint.setFill", json!({"color": "#00ff00", "ids": [b.0]}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": [a.0]}));
    run(&mut s, "paint.setStroke", json!({"color": "#ff0000", "ids": [b.0]}));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "object.group", json!({}));
    let layer = s.doc().unwrap().doc.layers[0].id;
    run(&mut s, "layer.target", json!({"id": layer.0}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "color": "#0000ff"}));
    assert!(s.proxy_mixed().0);

    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    assert_eq!(s.proxy_mixed(), (false, true));
    let expected = run(&mut s, "color.contrast", json!({"color": "#0000ff", "against": "#ffffff"}));
    let measured = run(&mut s, "color.contrast", json!({"against": "#ffffff"}));
    assert_eq!(measured["ratio"], expected["ratio"]);
}

/// With a selected path of a compound, "below" is the art under the whole compound, not the compound's
/// own fill.
#[test]
fn contrast_below_a_member_hides_its_compound() {
    for make in COMPOUNDS {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 100}));
        // Two paths that do not overlap, so the center of each is inside the compound's fill.
        let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 60.0));
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        run(&mut s, make, json!({}));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        s.fill_active = true;
        let on_white = run(&mut s, "color.contrast", json!({"color": "#ff0000", "against": "#ffffff"}));
        for id in [a, b] {
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            assert_eq!(run(&mut s, "color.contrast", json!({"against": "below"}))["ratio"], on_white["ratio"], "{make} {id:?}");
        }
    }
}

fn brush(s: &Session, id: NodeId) -> Option<String> {
    s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().and_then(|st| st.brush.clone())
}

/// The brush commands given a member, or run with members selected, change the compound's stroke once and
/// leave the stroke a member keeps and never draws as it is.
#[test]
fn a_brush_given_to_a_member_goes_to_its_compound() {
    for make in COMPOUNDS {
        for given in [false, true] {
            let (mut s, compound, [a, b], _) = compound_with_unused_paint(make);
            std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(b).unwrap().appearance.stroke_mut().unwrap().brush = Some("Dots".into());
            let own = |s: &Session| [a, b].map(|id| s.doc().unwrap().doc.node(id).unwrap().appearance.clone());
            let before = own(&s);
            let target = if given { json!([a.0, b.0]) } else { json!(null) };
            let with = |mut p: Value| {
                if given {
                    p["ids"] = target.clone();
                }
                p
            };
            run(&mut s, "select.set", json!({"ids": if given { vec![] } else { vec![a.0, b.0] }}));
            let steps = s.doc().unwrap().history.undo.len();
            assert_eq!(run(&mut s, "brush.apply", with(json!({"name": "Charcoal"})))["ids"], json!([compound.0]), "{make}");
            assert_eq!(brush(&s, compound).as_deref(), Some("Charcoal"), "{make}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{make}");
            assert_eq!(crate::cmd::drawn_brush(&s.doc().unwrap().doc, b), Some("Charcoal"), "{make}: the member shows the compound's brush");
            let r = run(&mut s, "brush.objectOptions", with(json!({"params": {"width": 150}})));
            assert_eq!(r["changed"], json!([compound.0]), "{make}");
            let readback = run(&mut s, "brush.objectOptions", with(json!({})));
            assert_eq!(readback["options"]["width"], json!(150.0), "{make}: {readback}");
            if !given {
                assert_eq!(run(&mut s, "brush.remove", json!({}))["ids"], json!([compound.0]), "{make}");
                assert_eq!(brush(&s, compound), None, "{make}");
                run(&mut s, "edit.undo", json!({}));
                assert_eq!(brush(&s, compound).as_deref(), Some("Charcoal"), "{make}");
            }
            assert_eq!(own(&s), before, "{make}: the members keep their own strokes");
        }
    }
}

/// Expand Brush Strokes given a member of a compound shape replaces the shape with a group: the shape
/// without its brushed stroke, still editable, and brush art around the area its members make.
#[test]
fn expanding_a_brushed_compound_shape_follows_its_area() {
    let (mut s, shape, [a, b], _) = compound_with_unused_paint("object.compoundShape.make");
    run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [a.0]}));
    let r = run(&mut s, "object.expandBrush", json!({"ids": [b.0]}));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(shape).is_none(), "the group replaces the shape");
    let group = doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    let [kept, art] = group.children().unwrap().as_slice() else { panic!("the group holds the shape and one outline") };
    assert!(kept.is_compound_shape() && kept.appearance.stroke().is_none());
    assert_eq!(kept.appearance.fill_paint(), Paint::solid(Color::from_hex("#ff0000").unwrap()));
    // The members span x 0 to 40 and 10 to 50: the brush goes around both, not along the edges inside.
    let outline = art.path_data().unwrap();
    let covers = |x: f64, y: f64| craft_geom::Shape::contains(&outline.to_bezpath(), craft_geom::Point::new(x, y));
    assert!(covers(0.0, 20.0) && covers(50.0, 20.0), "brush art on the outer edges");
    assert!(!covers(10.0, 20.0) && !covers(40.0, 20.0), "none on the members' edges inside the area");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(brush(&s, shape).as_deref(), Some("3 pt. Round"), "one undo step");
    // A shape whose area is past the budget is refused and stays as it was.
    let n = craft_pathops::SHAPE_BUILDER_MAX_SEGMENTS + 1;
    let points: Vec<craft_geom::Point> = (0..n)
        .map(|k| craft_geom::Point::new(20.0, 20.0) + craft_geom::Vec2::from_angle(k as f64 * std::f64::consts::TAU / n as f64) * 20.0)
        .collect();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Path { path, .. } = &mut d.node_mut(a).unwrap().kind else { panic!("a rectangle") };
    *path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
    let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let e = s.execute("object.expandBrush", &json!({"ids": [shape.0]})).unwrap_err().to_string();
    assert!(e.contains("too complex to expand"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

#[test]
fn expanding_a_compound_keeps_a_brush_below_its_fill() {
    for transformed in [false, true] {
        let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
        run(&mut s, "appearance.moveItem", json!({"ids": [shape.0], "from": 1, "to": 0}));
        run(&mut s, "object.setProps", json!({"ids": [shape.0], "opacity": 50, "blend": "multiply"}));
        if transformed {
            run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 90}, "ids": [shape.0], "item": null}));
        }
        let before = s.doc().unwrap().doc.clone();
        let source = before.node(shape).unwrap();
        let drawn = if transformed {
            vectorcraft_render::effects::evaluate_container(Some(&before), source).unwrap()
        } else {
            vectorcraft_render::effects::compound_shape_art(Some(&before), source, None).unwrap()
        };
        let paths = if transformed { drawn.children().unwrap().iter().map(AsRef::as_ref).collect::<Vec<_>>() } else { vec![&drawn] };
        let pieces: Vec<_> = paths.into_iter().filter_map(|path| vectorcraft_brush::node_pieces(&before, path)).flatten().collect();
        let bounds = vectorcraft_brush::pieces_bounds(&pieces).unwrap();
        let steps = s.doc().unwrap().history.undo.len();

        let result = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
        let doc = &s.doc().unwrap().doc;
        let group = doc.node(NodeId(result["ids"][0].as_u64().unwrap())).unwrap();
        let [art, kept] = group.children().unwrap().as_slice() else { panic!("brush art stays below one editable compound") };
        assert!(kept.is_compound_shape() && kept.appearance.stroke().is_none());
        assert_eq!(kept.appearance.fill_paint(), source.appearance.fill_paint());
        assert_eq!(art.geometric_bounds().unwrap(), bounds, "object transform: {transformed}");
        assert_eq!((group.opacity, group.blend), (source.opacity, source.blend));
        assert!(kept.has_default_transparency(), "moving the base must not apply transparency twice");
        assert!(art.has_default_transparency());
        assert_eq!(kept.appearance.effects, source.appearance.effects, "the editable fill keeps its geometry effect");
        assert!(group.appearance.effects.is_empty(), "Transform is not applied to the generated art again");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn expanding_a_compound_ignores_hidden_or_unpainted_rows_in_paint_order() {
    for hidden in [false, true] {
        let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
        run(&mut s, "appearance.addFill", json!({"ids": [shape.0]}));
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let ap = &mut d.node_mut(shape).unwrap().appearance;
        let vectorcraft_doc::AppearanceItem::Fill(fill) = ap.items.last_mut().unwrap() else { panic!("new top fill") };
        if hidden {
            fill.visible = false;
        } else {
            fill.paint = Paint::None;
        }
        let result = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
        let doc = &s.doc().unwrap().doc;
        let group = doc.node(NodeId(result["ids"][0].as_u64().unwrap())).unwrap();
        let [kept, art] = group.children().unwrap().as_slice() else { panic!("silent fill does not interleave visible paint") };
        assert!(kept.is_compound_shape());
        assert!(art.path_data().is_some(), "brush stays above the visible fill");
        assert_eq!(kept.appearance.items.len(), 2, "both fill rows stay editable");
    }
}

/// Expand keeps a stroke of no weight that draws a white image as the editable base below the brush
/// art, also while the stroke is hidden. One with a clear Rasterize draws nothing, so the brush art
/// alone is left.
#[test]
fn expanding_a_compound_keeps_a_stroke_of_no_weight_that_draws() {
    for (background, visible) in [("white", true), ("white", false), ("transparent", true)] {
        let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let ap = &mut d.node_mut(shape).unwrap().appearance;
        ap.items.retain(|item| matches!(item, vectorcraft_doc::AppearanceItem::Stroke(_)));
        let mut row = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
        row.visible = visible;
        row.effects = vec![vectorcraft_doc::Effect { id: "rasterize".into(), params: json!({"background": background}), visible: true }];
        let row = vectorcraft_doc::AppearanceItem::Stroke(row);
        ap.items.insert(0, row.clone());
        let result = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
        let doc = &s.doc().unwrap().doc;
        let group = doc.node(NodeId(result["ids"][0].as_u64().unwrap())).unwrap();
        let what = format!("a {background} image, shown {visible}");
        let (art, base) = group.children().unwrap().split_last().unwrap();
        assert!(!art.is_compound_shape() && art.path_data().is_some(), "{what}: the brush art is on top");
        if background == "white" {
            let [kept] = base else { panic!("{what}: one editable base") };
            assert!(kept.is_compound_shape(), "{what}");
            assert_eq!(kept.appearance.items, [row], "{what}");
        } else {
            assert!(base.is_empty(), "{what}: nothing else draws");
        }
    }
}

#[test]
fn expanding_keeps_hidden_paint_editable_without_changing_paint_order() {
    for make in COMPOUNDS {
        for remaining in ["fill", "stroke", "none"] {
            let (mut s, shape, [member, _], _) = compound_with_unused_paint(make);
            run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [member.0]}));
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let ap = &mut d.node_mut(shape).unwrap().appearance;
            ap.items.retain(|item| matches!(item, vectorcraft_doc::AppearanceItem::Stroke(_)));
            match remaining {
                "fill" => {
                    let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
                    fill.visible = false;
                    ap.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
                }
                "stroke" => {
                    let mut stroke = ap.stroke().unwrap().clone();
                    stroke.brush = None;
                    stroke.visible = false;
                    ap.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
                }
                _ => {}
            }
            let expected = ap
                .items
                .iter()
                .filter(|item| !matches!(item, vectorcraft_doc::AppearanceItem::Stroke(st) if st.brush.is_some()))
                .cloned()
                .collect::<Vec<_>>();
            let before = s.doc().unwrap().doc.clone();
            let result = run(&mut s, "object.expandBrush", json!({"ids": [member.0]}));
            let doc = &s.doc().unwrap().doc;
            assert!(doc.node(shape).is_none());
            let group = doc.node(NodeId(result["ids"][0].as_u64().unwrap())).unwrap();
            let children = group.children().unwrap();
            if remaining == "none" {
                assert_eq!(children.len(), 1, "a brush-only compound needs no base");
            } else {
                let [base, art] = children.as_slice() else { panic!("hidden paint stays editable: {make} {remaining}") };
                assert_eq!(base.appearance.items, expected);
                assert!(art.path_data().is_some(), "hidden paint does not move the brush below the base");
            }
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn expanding_a_compound_refuses_interleaved_paint_without_changes() {
    for transformed in [false, true] {
        let (mut s, shape, [a, b], loose) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0, loose.0]}));
        run(&mut s, "appearance.addFill", json!({"ids": [shape.0]}));
        if transformed {
            run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 90}, "ids": [shape.0], "item": null}));
        }
        run(&mut s, "object.setProps", json!({"ids": [loose.0], "opacity": 50}));
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "select.set", json!({"ids": [loose.0, a.0, b.0]}));
        let st = s.doc().unwrap();
        let (before, selection) = (st.doc.clone(), st.selection.clone());
        let history = |s: &Session| {
            let h = &s.doc().unwrap().history;
            [&h.undo, &h.redo]
                .map(|steps| steps.iter().map(|step| (step.label.clone(), step.doc.clone(), step.selection.clone())).collect::<Vec<_>>())
        };
        let steps = history(&s);
        assert!(!steps[1].is_empty());
        // Even the ordinary path listed before the compound must remain untouched.
        let e = s.execute("object.expandBrush", &json!({})).unwrap_err().to_string();
        assert!(e.contains("interleaves") && e.contains("splitting the editable compound shape"), "{e}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(history(&s), steps);
    }
}

#[test]
fn expanding_a_compound_refuses_visible_brushed_stroke_row_effects_without_changes() {
    for (effect, params) in [("distort.transform", json!({"moveH": 90})), ("blur.gaussian", json!({"radius": 5}))] {
        for transformed in [false, true] {
            let (mut s, shape, [a, b], loose) = compound_with_unused_paint("object.compoundShape.make");
            run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0, loose.0]}));
            let ap = &s.doc().unwrap().doc.node(shape).unwrap().appearance;
            let row = ap.items.iter().position(|item| matches!(item, vectorcraft_doc::AppearanceItem::Stroke(st) if st.brush.is_some())).unwrap();
            run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [shape.0], "item": row}));
            if transformed {
                run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveV": 30}, "ids": [shape.0], "item": null}));
            }
            // Keep a redo step too: a refusal must neither add an undo step nor clear redo.
            run(&mut s, "object.setProps", json!({"ids": [loose.0], "opacity": 50}));
            run(&mut s, "edit.undo", json!({}));
            run(&mut s, "select.set", json!({"ids": [loose.0, a.0, b.0]}));
            let st = s.doc().unwrap();
            let (before, selection) = (st.doc.clone(), st.selection.clone());
            let history = |s: &Session| {
                let h = &s.doc().unwrap().history;
                [&h.undo, &h.redo]
                    .map(|steps| steps.iter().map(|step| (step.label.clone(), step.doc.clone(), step.selection.clone())).collect::<Vec<_>>())
            };
            let steps = history(&s);
            assert!(!steps[1].is_empty());
            // The ordinary path precedes the failing compound; selected members stand for the shape.
            let e = s.execute("object.expandBrush", &json!({})).unwrap_err().to_string();
            assert!(e.contains("brushed stroke") && e.contains("Appearance effects"), "{effect}: {e}");
            assert!(e.contains("turn them off") && e.contains("Expand Appearance first"), "{e}");
            assert_eq!(s.doc().unwrap().doc, before, "{effect}, object transform: {transformed}");
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(history(&s), steps);
        }
    }
}

#[test]
fn expanding_a_compound_drops_a_brushed_row_with_hidden_effects_and_keeps_other_rows_effects() {
    let rows = ["painted", "unpainted", "zero-width"];
    for (row, object_effect) in rows.into_iter().flat_map(|row| [None, Some(true), Some(false)].map(|effect| (row, effect))) {
        let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let ap = &mut d.node_mut(shape).unwrap().appearance;
        ap.stroke_mut().unwrap().effects = vec![
            vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 90}), visible: false },
            vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 5}), visible: false },
        ];
        let mut plain = ap.stroke().unwrap().clone();
        plain.brush = None;
        for effect in &mut plain.effects {
            effect.visible = true;
        }
        for item in &mut ap.items {
            if let vectorcraft_doc::AppearanceItem::Fill(fill) = item {
                fill.effects = plain.effects.clone();
            }
        }
        // A hidden brushed row is removed too when the visible row targets the compound.
        let mut hidden = ap.stroke().unwrap().clone();
        hidden.visible = false;
        // A silent brushed row is still removed, even though it generates no brush art.
        if row == "unpainted" {
            ap.stroke_mut().unwrap().paint = Paint::None;
        } else if row == "zero-width" {
            ap.stroke_mut().unwrap().width = 0.0;
        }
        ap.items.push(vectorcraft_doc::AppearanceItem::Stroke(hidden));
        ap.items.insert(1, vectorcraft_doc::AppearanceItem::Stroke(plain));
        if let Some(visible) = object_effect {
            ap.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveV": 30}), visible });
        }
        let before = s.doc().unwrap().doc.clone();
        let mut kept_paint = before.node(shape).unwrap().appearance.clone();
        kept_paint.items.retain(|item| !matches!(item, vectorcraft_doc::AppearanceItem::Stroke(st) if st.brush.is_some()));
        let steps = s.doc().unwrap().history.undo.len();
        let result = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(shape).is_none());
        let group = doc.node(NodeId(result["ids"][0].as_u64().unwrap())).unwrap();
        let children = group.children().unwrap();
        let kept = &children[0];
        assert!(kept.is_compound_shape());
        assert_eq!(kept.appearance, kept_paint, "other paint rows keep their visible effects; the brushed row is removed");
        if row == "painted" {
            let [_, art] = children.as_slice() else { panic!("the group holds the editable base and brush outline") };
            assert!(art.geometric_bounds().is_some(), "hidden effects still allow brush art");
            assert!(art.appearance.effects.is_empty(), "row effects are not copied onto expanded art");
        } else {
            assert_eq!(children.len(), 1, "the silent brushed row leaves only the editable base");
        }
        assert!(group.appearance.effects.is_empty());
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before, "undo restores the brushed row and its hidden effects");
    }
}

#[test]
fn expanding_a_compound_keeps_object_transparency_on_the_whole_replacement() {
    for transformed in [false, true] {
        for masked in [false, true] {
            let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
            run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
            run(
                &mut s,
                "object.setProps",
                json!({
                    "ids": [shape.0], "opacity": 50, "blend": "multiply",
                    "isolate": true, "knockout": "on", "knockoutShape": true
                }),
            );
            if masked {
                give_mask(&mut s, shape);
            }
            if transformed {
                run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 90}, "ids": [shape.0], "item": null}));
            }
            let before = s.doc().unwrap().doc.node(shape).unwrap().clone();
            let result = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
            let group_id = NodeId(result["ids"][0].as_u64().unwrap());
            assert_eq!(transparency(&s, group_id), (before.opacity, before.blend, before.isolate, before.knockout, before.knockout_shape));
            let doc = &s.doc().unwrap().doc;
            let group = doc.node(group_id).unwrap();
            let [kept, art] = group.children().unwrap().as_slice() else { panic!("the group holds the editable fill and brush outline") };
            assert!(kept.is_compound_shape() && kept.appearance.stroke().is_none());
            assert_eq!(kept.appearance.fill_paint(), before.appearance.fill_paint());
            assert_eq!(kept.children().unwrap().len(), before.children().unwrap().len());
            assert!(kept.has_default_transparency(), "the editable fill must not composite the object's transparency again");
            assert!(art.has_default_transparency(), "the outline composites through the same outer group");
            match (before.extras().mask.as_deref(), group.extras().mask.as_deref()) {
                (Some(source), Some(replacement)) => {
                    assert_eq!(
                        (replacement.clip, replacement.invert, replacement.disabled, replacement.linked),
                        (source.clip, source.invert, source.disabled, source.linked)
                    );
                    assert_eq!(replacement.art.geometric_bounds(), source.art.geometric_bounds());
                    assert_eq!(replacement.art.appearance, source.art.appearance);
                }
                (None, None) => {}
                _ => panic!("the whole replacement keeps the object's opacity mask"),
            }
        }
    }
}

/// The drawing owner sets the selection's place in the stack, including nested compounds and
/// picked symbol members. Later artwork must still block the background read.
#[test]
fn contrast_below_a_compound_member_rejects_art_above_its_owner() {
    for make in COMPOUNDS {
        for nested in [false, true] {
            for picked in [false, true] {
                let mut s = Session::new();
                run(&mut s, "file.new", json!({"width": 200, "height": 100}));
                let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 60.0));
                run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
                let mut owner = NodeId(run(&mut s, make, json!({}))["id"].as_u64().unwrap());
                // Compound paths are picked whole; compound shapes expose their members.
                let mut path = if make == "object.compoundPath.make" { vec![] } else { vec![0] };
                if nested {
                    let c = rect(&mut s, 110.0);
                    run(&mut s, "select.set", json!({"ids": [owner.0, c.0]}));
                    owner = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
                    path.insert(0, 0);
                }
                run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [owner.0]}));
                let instance = picked.then(|| {
                    // A later symbol sibling forces coverage to render the private symbol copy.
                    let distant = rect(&mut s, 160.0);
                    path.insert(0, 0);
                    let r = run(&mut s, "symbol.new", json!({"name": "Compounds", "ids": [owner.0, distant.0], "type": "dynamic"}));
                    NodeId(r["id"].as_u64().unwrap())
                });
                let later = rect(&mut s, 160.0);
                run(&mut s, "paint.setFill", json!({"color": "#000000", "ids": [later.0]}));
                run(&mut s, "select.set", json!({"ids": [instance.unwrap_or(a).0]}));
                if let Some(instance) = instance {
                    let doc = &s.active().unwrap().doc;
                    assert!(vectorcraft_doc::hit::symbol_part_outline(doc, doc.node(instance).unwrap(), &path).is_some(), "a valid symbol pick");
                    s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance, path });
                }
                let selection = s.active().unwrap().selection.clone();
                let original = s.active().unwrap().doc.clone();
                let r = run(&mut s, "color.contrast", json!({"color": "#ff0000", "against": "below"}));
                assert_eq!(r["against"], "#ffffff", "{make} nested={nested} picked={picked}: the compound does not cover itself");
                assert!(std::sync::Arc::ptr_eq(&original, &s.active().unwrap().doc), "sampling preserves the document");
                run(&mut s, "select.set", json!({"ids": [later.0]}));
                let bounds = if picked && !nested && make == "object.compoundShape.make" {
                    json!({"x": 15, "y": 15, "width": 10, "height": 10, "reference": 0})
                } else {
                    json!({"x": 0, "y": 0, "width": 200, "height": 100, "reference": 0})
                };
                run(&mut s, "object.setBounds", bounds);
                s.active_mut().unwrap().selection = selection;
                let result = s.execute("color.contrast", &json!({"color": "#ff0000", "against": "below"}));
                assert!(result.is_err(), "{make} nested={nested} picked={picked}: overlapping art must block the read: {result:?}");
                let e = result.unwrap_err().to_string();
                assert!(e.contains("art above the selection"), "{make} nested={nested} picked={picked}: {e}");
                assert!(s.execute("color.contrast", &json!({"color": "#ff0000", "against": "#ffffff"})).is_ok());
                if picked {
                    // Move the overlap into the instance, above the compound owner.
                    let doc = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc);
                    let mut overlap = doc.node(later).unwrap().clone();
                    overlap.id = doc.alloc_id();
                    doc.node_mut(later).unwrap().visible = false;
                    let art = &mut doc.symbols.iter_mut().find(|sym| sym.name == "Compounds").unwrap().art;
                    let from = overlap.geometric_bounds().unwrap();
                    let to = art.geometric_bounds().unwrap();
                    let xf = craft_geom::Affine::translate(to.center().to_vec2())
                        * craft_geom::Affine::scale_non_uniform(to.width() / from.width(), to.height() / from.height())
                        * craft_geom::Affine::translate(-from.center().to_vec2());
                    overlap.transform(xf, false);
                    std::sync::Arc::make_mut(art).children_mut().unwrap()[1] = std::sync::Arc::new(overlap);
                    let e = s.execute("color.contrast", &json!({"color": "#ff0000"})).unwrap_err().to_string();
                    assert!(e.contains("art above the selection"), "later symbol art still covers the compound: {e}");
                }
            }
        }
    }
}

#[test]
fn expanding_a_transformed_compound_uses_the_area_its_brush_drew() {
    for transform in [json!({"moveH": 90}), json!({"scaleH": 200, "scaleV": 50, "strokes": false})] {
        let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": transform, "ids": [shape.0], "item": null}));
        let doc = &s.doc().unwrap().doc;
        let evaluated = vectorcraft_render::effects::evaluate_container(Some(doc), doc.node(shape).unwrap()).unwrap();
        let pieces: Vec<_> = evaluated.children().unwrap().iter().filter_map(|child| vectorcraft_brush::node_pieces(doc, child)).flatten().collect();
        let drawn = vectorcraft_brush::pieces_bounds(&pieces).unwrap();

        let result = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
        let doc = &s.doc().unwrap().doc;
        let group = doc.node(NodeId(result["ids"][0].as_u64().unwrap())).unwrap();
        let [kept, art] = group.children().unwrap().as_slice() else { panic!("the group holds the editable fill and brush outline") };
        assert!(kept.is_compound_shape());
        assert_eq!(art.geometric_bounds().unwrap(), drawn, "{transform}");
    }
}

/// Expand Brush Strokes on a compound shape whose copies each carry the shadow listed before its
/// Transform effect: one group per copy, each with its shadow, its fill and its brush art, that
/// draws as the shape did.
#[test]
fn expanding_a_compound_whose_copies_carry_a_shadow_keeps_each_copys_shadow() {
    let (mut s, shape, _, loose) = compound_with_unused_paint("object.compoundShape.make");
    run(&mut s, "edit.clear", json!({"ids": [loose.0]}));
    run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
    let shadow = json!({"x": 5, "y": 40, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow, "ids": [shape.0], "item": null}));
    let copies = json!({"moveH": 90, "copies": 1});
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": copies, "ids": [shape.0], "item": null}));
    let render = |s: &Session| {
        let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 200, 100, craft_geom::Affine::IDENTITY, &opts)
    };
    let before = render(&s);
    assert_eq!(before.pixel(120, 70), [0, 255, 0, 255], "the copy's shadow");
    let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
    let group = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
    assert!(group.appearance.effects.is_empty(), "nothing is left to apply to all the copies");
    let copies = group.children().unwrap();
    assert_eq!(copies.len(), 2);
    for copy in copies {
        assert_eq!(copy.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
        let mut brushed = 0;
        copy.walk(&mut |n| brushed += usize::from(vectorcraft_brush::has_brush(n)));
        assert_eq!(brushed, 0, "the brush strokes are art now");
        assert_eq!(copy.children().unwrap().len(), 2, "the fill and the brush art");
    }
    let after = render(&s);
    let far = before.pixels.iter().zip(after.pixels.iter()).filter(|(a, b)| a.abs_diff(**b) > 64).count();
    assert_eq!(far, 0, "the expanded copies draw as the shape did");
}

/// Expand Brush Strokes on a compound shape whose only raster effect is a shadow on its own fill, with
/// its Transform effect making a copy: one group per copy, each with its fill, which has the shadow,
/// and its brush art, that draws as the shape did.
#[test]
fn expanding_a_compound_whose_copies_carry_a_fills_shadow_keeps_each_copys_shadow() {
    let (mut s, shape, _, loose) = compound_with_unused_paint("object.compoundShape.make");
    run(&mut s, "edit.clear", json!({"ids": [loose.0]}));
    run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
    s.edit("Fill shadow", |d, _| {
        let params = json!({"x": 5, "y": 40, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
        let fill = d.node_mut(shape).unwrap().appearance.items.iter_mut().find(|i| i.is_fill()).unwrap();
        fill.effects_mut().push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
        Ok(())
    })
    .unwrap();
    let copies = json!({"moveH": 90, "copies": 1});
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": copies, "ids": [shape.0], "item": null}));
    let render = |s: &Session| {
        let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 200, 100, craft_geom::Affine::IDENTITY, &opts)
    };
    let before = render(&s);
    assert_eq!(before.pixel(120, 70), [0, 255, 0, 255], "the shadow of the copy's fill");
    let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
    let group = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
    assert!(group.appearance.effects.is_empty(), "nothing is left to apply to all the copies");
    let copies = group.children().unwrap();
    assert_eq!(copies.len(), 2);
    for copy in copies {
        let (mut brushed, mut shadows) = (0, 0);
        copy.walk(&mut |n| {
            brushed += usize::from(vectorcraft_brush::has_brush(n));
            shadows += n.appearance.items.iter().flat_map(|i| i.effects()).filter(|e| e.id == "stylize.dropShadow").count();
        });
        assert_eq!((brushed, shadows), (0, 1), "the brush strokes are art now, and the fill keeps its shadow");
        assert_eq!(copy.children().unwrap().len(), 2, "the fill and the brush art");
    }
    let after = render(&s);
    let far = before.pixels.iter().zip(after.pixels.iter()).filter(|(a, b)| a.abs_diff(**b) > 64).count();
    assert_eq!(far, 0, "the expanded copies draw as the shape did");
}

/// Expand Brush Strokes on such a shape keeps its hidden fill and its hidden stroke without a brush in
/// each copy, hidden and at their place in the paint order, on the copy's own geometry. A hidden
/// brushed stroke goes, as it does from a shape without copies.
#[test]
fn expanding_a_compound_whose_copies_carry_a_shadow_keeps_its_hidden_paint() {
    use vectorcraft_doc::AppearanceItem;
    let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
    run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
    for (effect, params) in [("stylize.dropShadow", json!({"x": 5, "y": 40, "blur": 0})), ("distort.transform", json!({"moveH": 90, "copies": 1}))] {
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [shape.0], "item": null}));
    }
    let hidden = s
        .edit("Hidden paint", |d, _| {
            let ap = &mut d.node_mut(shape).unwrap().appearance;
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
            fill.visible = false;
            let mut brushed = ap.stroke().unwrap().clone();
            brushed.visible = false;
            let mut stroke = brushed.clone();
            stroke.brush = None;
            let hidden = [AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)];
            // The visible fill, the hidden rows, then the visible brushed stroke.
            let at = ap.items.iter().position(|item| matches!(item, AppearanceItem::Stroke(_))).unwrap();
            ap.items.splice(at..at, hidden.iter().cloned().chain([AppearanceItem::Stroke(brushed)]));
            Ok(hidden)
        })
        .unwrap();
    let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
    let copies = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap().children().unwrap();
    assert_eq!(copies.len(), 2);
    for copy in copies {
        let [painted, fill, stroke, art] = copy.children().unwrap().as_slice() else {
            panic!("the fill, both hidden rows and the brush art: {:?}", copy.children().unwrap().len())
        };
        let painted_rows = &painted.appearance.items;
        assert!(!painted_rows.is_empty() && painted_rows.iter().all(AppearanceItem::visible));
        for (kept, row) in [fill, stroke].into_iter().zip(&hidden) {
            assert_eq!(kept.appearance.items, std::slice::from_ref(row), "the hidden row stays as it was");
            assert_eq!(kept.path_data(), painted.path_data(), "on the copy's own area");
        }
        let mut brushed = 0;
        art.walk(&mut |n| brushed += usize::from(vectorcraft_brush::has_brush(n)));
        assert_eq!(brushed, 0);
    }
}

/// Expand Brush Strokes on such a shape whose fills have geometry effects of their own, one fill
/// hidden, keeps both in each copy with those effects, on the copy's own geometry.
#[test]
fn expanding_a_compound_whose_copies_carry_a_shadow_keeps_its_fills_geometry_effects() {
    use vectorcraft_doc::AppearanceItem;
    let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
    run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
    for (effect, params) in [("stylize.dropShadow", json!({"x": 5, "y": 40, "blur": 0})), ("distort.transform", json!({"moveH": 90, "copies": 1}))] {
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [shape.0], "item": null}));
    }
    let fills = s
        .edit("Offset fills", |d, _| {
            let ap = &mut d.node_mut(shape).unwrap().appearance;
            let fill = |visible: bool, offset: i32| {
                let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
                fill.visible = visible;
                fill.effects = vec![vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": offset}), visible: true }];
                AppearanceItem::Fill(fill)
            };
            let fills = [fill(true, 5), fill(false, 8)];
            // Both fills, then the visible brushed stroke.
            let at = ap.items.iter().position(|item| matches!(item, AppearanceItem::Stroke(_))).unwrap();
            ap.items.splice(..at, fills.iter().cloned());
            Ok(fills)
        })
        .unwrap();
    let area = s.doc().unwrap().doc.node(shape).unwrap().geometric_bounds().unwrap();
    let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
    let copies = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap().children().unwrap();
    assert_eq!(copies.len(), 2);
    // The last copy is lowest and the original on top.
    for (copy, moved) in copies.iter().zip([90.0, 0.0]) {
        assert_eq!(copy.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
        let [painted, hidden, _] = copy.children().unwrap().as_slice() else {
            panic!("both fills and the brush art: {:?}", copy.children().unwrap().len())
        };
        for (kept, row) in [painted, hidden].into_iter().zip(&fills) {
            assert_eq!(kept.appearance.items, std::slice::from_ref(row), "the fill keeps its offset");
            let bounds = kept.path_data().unwrap().bounds().unwrap();
            assert!((bounds.x0 - area.x0 - moved).abs() < 0.01 && (bounds.x1 - area.x1 - moved).abs() < 0.01, "{bounds:?} for {area:?}");
        }
    }
}

/// Expand Brush Strokes on such a shape whose fills have a Transform effect with Random on, one fill
/// hidden: each copy holds the art that the visible fill draws there, with no random effect left for
/// the new objects' ids to change, and the document draws as before. The hidden fill keeps its
/// effect. With an effect of a missing plug-in on the visible fill too, the command is refused.
#[test]
fn expanding_a_compound_whose_copies_carry_a_shadow_keeps_where_random_put_its_fills() {
    use vectorcraft_doc::AppearanceItem;
    let (mut s, shape, _, loose) = compound_with_unused_paint("object.compoundShape.make");
    run(&mut s, "edit.clear", json!({"ids": [loose.0]}));
    run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
    let shadow = json!({"x": 5, "y": 40, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    for (effect, params) in [("stylize.dropShadow", shadow), ("distort.transform", json!({"moveH": 90, "copies": 1}))] {
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [shape.0], "item": null}));
    }
    s.edit("Random fills", |d, _| {
        let ap = &mut d.node_mut(shape).unwrap().appearance;
        let fill = |visible: bool| {
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
            fill.visible = visible;
            let params = json!({"moveH": 40, "random": true});
            fill.effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true }];
            AppearanceItem::Fill(fill)
        };
        let at = ap.items.iter().position(|item| matches!(item, AppearanceItem::Stroke(_))).unwrap();
        ap.items.splice(..at, [fill(true), fill(false)]);
        Ok(())
    })
    .unwrap();
    let render = |s: &Session| {
        let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 200, 100, craft_geom::Affine::IDENTITY, &opts)
    };
    let missing = vectorcraft_doc::Effect { id: "plugin.test.notinstalled".into(), params: json!({}), visible: true };
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.node_mut(shape).unwrap().appearance.items[0].effects_mut().push(missing);
    let kept = s.doc().unwrap().doc.clone();
    let e = s.execute("object.expandBrush", &json!({"ids": [shape.0]})).unwrap_err().to_string();
    assert!(e.contains("random Transform effect"), "{e}");
    assert_eq!(s.doc().unwrap().doc, kept);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.node_mut(shape).unwrap().appearance.items[0].effects_mut().pop();

    let before = render(&s);
    let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
    let copies = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap().children().unwrap();
    assert_eq!(copies.len(), 2);
    let random = |n: &vectorcraft_doc::Node| {
        let mut count = 0;
        n.walk(&mut |m| count += m.appearance.items.iter().flat_map(|item| item.effects()).filter(|e| e.id == "distort.transform").count());
        count
    };
    for copy in copies {
        let [painted, hidden, _] = copy.children().unwrap().as_slice() else {
            panic!("both fills and the brush art: {:?}", copy.children().unwrap().len())
        };
        assert_eq!(random(painted), 0, "the visible fill is the art it draws");
        assert_eq!(random(hidden), 1, "the hidden fill keeps its effect");
        assert!(!hidden.appearance.items.iter().any(AppearanceItem::visible));
    }
    let after = render(&s);
    let far = before.pixels.iter().zip(after.pixels.iter()).filter(|(a, b)| a.abs_diff(**b) > 64).count();
    assert_eq!(far, 0, "the expanded copies draw as the shape did");
}

/// Expand Brush Strokes on such a shape is refused, and leaves it as it was, when the copies stop at
/// the effects budget: the groups that replace the shape would hold fewer copies than it asks for.
/// A hidden fill makes no difference to that.
#[test]
fn copies_past_the_budget_refuse_expanding_a_compound_that_carries_a_shadow() {
    let (mut s, shape, [a, _], _) = compound_with_unused_paint("object.compoundShape.make");
    run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
    for (effect, params) in [("stylize.dropShadow", json!({"x": 5, "y": 40, "blur": 0})), ("distort.transform", json!({"moveH": 1, "copies": 1000}))]
    {
        run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [shape.0], "item": null}));
    }
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    // A star of 4,000 corners about 3 pt apart around the other member.
    let points: Vec<craft_geom::Point> = (0..4000)
        .map(|k| {
            let radius = if k % 2 == 0 { 2000.0 } else { 1900.0 };
            craft_geom::Point::new(20.0, 20.0) + craft_geom::Vec2::from_angle(f64::from(k) * std::f64::consts::TAU / 4000.0) * radius
        })
        .collect();
    let NodeKind::Path { path, .. } = &mut d.node_mut(a).unwrap().kind else { panic!("a rectangle") };
    *path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
    for hidden in [false, true] {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if hidden {
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
            fill.visible = false;
            d.node_mut(shape).unwrap().appearance.items.insert(0, vectorcraft_doc::AppearanceItem::Fill(fill));
        }
        let drawn = vectorcraft_render::effects::evaluate_container(Some(d), d.node(shape).unwrap()).unwrap();
        assert!(drawn.children().unwrap().len() < 1001, "the budget stops the copies");
        let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let e = s.execute("object.expandBrush", &json!({"ids": [shape.0]})).unwrap_err().to_string();
        assert!(e.contains("make fewer copies"), "hidden fill {hidden}: {e}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    }
    // A brushed stroke that draws nothing leaves the shape editable, and its Transform effect still
    // asks for every copy.
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(shape).unwrap();
    n.appearance.stroke_mut().unwrap().paint = Paint::None;
    let effects = n.appearance.effects.clone();
    let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
    let group = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
    let [kept] = group.children().unwrap().as_slice() else { panic!("the group holds the shape alone") };
    assert!(kept.is_compound_shape());
    assert_eq!(kept.appearance.effects, effects);
}

/// Expand Brush Strokes on such a shape with a hidden fill is refused, and leaves it as it was, when
/// the copies stop at the effects budget: for its hidden fill when all the copies fit without it, and
/// for its effects when they do not.
#[test]
fn hidden_paint_on_copies_past_the_budget_refuses_expanding() {
    // The shape and each copy hold the area, the fill and the brushed stroke, about 4,000 anchors each: 149
    // copies stay within the 2 million anchors of the budget, and the hidden fill's fourth path passes it.
    for (copies, fit, refused) in [(149, true, "hidden fills and strokes"), (1000, false, "a geometry effect on the compound shape")] {
        let (mut s, shape, [a, _], _) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
        for (effect, params) in
            [("stylize.dropShadow", json!({"x": 5, "y": 40, "blur": 0})), ("distort.transform", json!({"moveH": 1, "copies": copies}))]
        {
            run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [shape.0], "item": null}));
        }
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        // A star of 4,000 corners about 3 pt apart around the other member.
        let points: Vec<craft_geom::Point> = (0..4000)
            .map(|k| {
                let radius = if k % 2 == 0 { 2000.0 } else { 1900.0 };
                craft_geom::Point::new(20.0, 20.0) + craft_geom::Vec2::from_angle(f64::from(k) * std::f64::consts::TAU / 4000.0) * radius
            })
            .collect();
        let NodeKind::Path { path, .. } = &mut d.node_mut(a).unwrap().kind else { panic!("a rectangle") };
        *path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
        fill.visible = false;
        d.node_mut(shape).unwrap().appearance.items.insert(0, vectorcraft_doc::AppearanceItem::Fill(fill));
        let drawn = vectorcraft_render::effects::evaluate_container(Some(d), d.node(shape).unwrap()).unwrap();
        let made = drawn.children().unwrap().len();
        assert!(made <= copies + 1 && (made == copies + 1) == fit, "{copies}: {made} fit the budget without the hidden fill");
        let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let e = s.execute("object.expandBrush", &json!({"ids": [shape.0]})).unwrap_err().to_string();
        assert!(e.contains(refused), "{copies}: {e}");
        assert_eq!(s.doc().unwrap().doc, before, "{copies}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{copies}");
    }
}

/// Expand Brush Strokes on a compound shape with a live-effect plug-in that is not installed, on the
/// shape beside a shadow that its copies carry, on the shape alone or on a member, is refused and
/// leaves the shape as it was: the brush art would be made without the effect. With the effect hidden
/// the shape expands. With a brushed stroke at an opacity of 0, which draws nothing, the shape expands
/// too: it stays editable with the effect, beside art at that opacity unless its copies carry a shadow.
#[test]
fn expanding_a_compound_refuses_brush_art_without_an_effect_that_did_not_run() {
    use vectorcraft_doc::{Effect, Node};

    const MISSING: &str = "plugin.test.engine.notinstalled";
    fn holds(n: &Node) -> bool {
        n.appearance.effects.iter().any(|e| e.id == MISSING && e.visible) || n.children().into_iter().flatten().any(|c| holds(c))
    }
    fn brushed(n: &Node) -> bool {
        vectorcraft_brush::has_brush(n) || n.children().into_iter().flatten().any(|c| brushed(c))
    }
    for place in ["beside copies with a shadow", "on the shape", "on a member"] {
        let (mut s, shape, [member, _], loose) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0, loose.0]}));
        let owner = if place == "on a member" { member } else { shape };
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(owner).unwrap().appearance.effects.push(Effect { id: MISSING.into(), params: json!({}), visible: true });
        if place == "beside copies with a shadow" {
            for (effect, params) in
                [("stylize.dropShadow", json!({"x": 5, "y": 40, "blur": 0})), ("distort.transform", json!({"moveH": 90, "copies": 1}))]
            {
                run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [shape.0], "item": null}));
            }
            assert!(vectorcraft_render::effects::copies_carry_raster(s.doc().unwrap().doc.node(shape).unwrap()), "{place}");
        }
        // The loose rectangle can expand, and is listed first: it stays as it was too.
        let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let selected = s.doc().unwrap().selection.objects.clone();
        let e = s.execute("object.expandBrush", &json!({"ids": [loose.0, shape.0]})).unwrap_err().to_string();
        assert!(e.contains("could not be applied in full"), "{place}: {e}");
        assert_eq!(s.doc().unwrap().doc, before, "{place}");
        assert_eq!(s.doc().unwrap().selection.objects, selected, "{place}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{place}");

        for silent in [false, true] {
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            if silent {
                d.node_mut(shape).unwrap().appearance.stroke_mut().unwrap().opacity = 0.0;
            } else {
                d.node_mut(owner).unwrap().appearance.effects.iter_mut().find(|e| e.id == MISSING).unwrap().visible = false;
            }
            let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
            let group = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
            assert!(!brushed(group), "{place}, silent: {silent}");
            if silent {
                let (shapes, art): (Vec<&Node>, Vec<&Node>) =
                    group.children().unwrap().iter().map(AsRef::as_ref).partition(|c| c.is_compound_shape());
                assert!(shapes.len() == 1 && holds(shapes[0]), "{place}: the editable shape keeps the effect");
                // The stroke on copies that carry the shadow leaves no art.
                assert_eq!(art.is_empty(), place == "beside copies with a shadow", "{place}");
                assert!(art.iter().all(|c| c.opacity <= 0.0), "{place}: the art of the stroke stays at its opacity of 0");
            } else {
                // The group itself, or the first of its copies.
                let art: &Node = if place == "beside copies with a shadow" { &group.children().unwrap()[0] } else { group };
                assert_eq!(art.children().unwrap().len(), 2, "{place}: the fill and the brush art");
            }
            s.doc_mut().unwrap().doc = before.clone();
        }
    }
}

/// Expand Brush Strokes on a compound shape whose copies do not carry a shadow of their own makes the
/// brush art around all the copies, draws as before, keeps the shape editable and gives the group the
/// shadow. With Scale Strokes & Effects on, each copy is an object of its own: the command is refused
/// while a brushed stroke draws, and leaves the shape as it was. With the Transform effect hidden, or
/// the stroke at an opacity of 0, it is not refused.
#[test]
fn brush_art_goes_around_copies_that_carry_no_shadow_unless_they_scale_strokes() {
    use vectorcraft_doc::{AppearanceItem, Effect};

    fn ids(effects: &[Effect]) -> Vec<&str> {
        effects.iter().map(|e| e.id.as_str()).collect()
    }
    const SHADOW: &str = "stylize.dropShadow";
    const TRANSFORM: &str = "distort.transform";
    for case in ["hidden shadow", "shadow after the copies", "linked opacity mask"] {
        let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
        let mut stack = [(SHADOW, json!({"x": 5, "y": 40, "blur": 0})), (TRANSFORM, json!({"moveH": 90, "copies": 1}))];
        match case {
            "shadow after the copies" => stack.reverse(),
            "linked opacity mask" => {
                give_mask(&mut s, shape);
                assert!(s.doc().unwrap().doc.node(shape).unwrap().extras().mask.as_ref().unwrap().linked);
            }
            _ => {}
        }
        for (effect, params) in stack {
            run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [shape.0], "item": null}));
        }
        let edit = |s: &mut Session, change: &dyn Fn(&mut vectorcraft_doc::Appearance)| {
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            change(&mut d.node_mut(shape).unwrap().appearance);
        };
        let hide = |ap: &mut vectorcraft_doc::Appearance, id: &str| ap.effects.iter_mut().find(|e| e.id == id).unwrap().visible = false;
        if case == "hidden shadow" {
            edit(&mut s, &|ap| hide(ap, SHADOW));
        }
        let render = |s: &Session| {
            let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 200, 100, craft_geom::Affine::IDENTITY, &opts)
        };
        let (plain, drawn) = (s.doc().unwrap().doc.clone(), render(&s));
        let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
        let group = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
        let [kept, art] = group.children().unwrap().as_slice() else { panic!("{case}: the editable shape and the brush art") };
        assert!(kept.is_compound_shape() && !vectorcraft_brush::has_brush(kept), "{case}");
        assert_eq!((ids(&kept.appearance.effects), ids(&group.appearance.effects)), (vec![TRANSFORM], vec![SHADOW]), "{case}");
        let reach = art.geometric_bounds().unwrap();
        assert!(reach.x0 < 5.0 && reach.x1 > 135.0, "{case}: around both copies, {reach:?}");
        let far = drawn.pixels.iter().zip(render(&s).pixels.iter()).filter(|(a, b)| a.abs_diff(**b) > 64).count();
        assert_eq!(far, 0, "{case}: it draws as the shape did");
        s.doc_mut().unwrap().doc = plain;

        edit(&mut s, &|ap| {
            let transform = ap.effects.iter_mut().find(|e| e.id == TRANSFORM).unwrap();
            transform.params["strokes"] = json!(true);
        });
        let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let e = s.execute("object.expandBrush", &json!({"ids": [shape.0]})).unwrap_err().to_string();
        assert!(e.contains("turn off the effect that groups"), "{case}: {e}");
        assert_eq!(s.doc().unwrap().doc, before, "{case}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{case}");

        for silent in [false, true] {
            edit(&mut s, &|ap| {
                if silent {
                    let Some(AppearanceItem::Stroke(st)) = ap.items.iter_mut().find(|i| !i.is_fill()) else { panic!("the brushed stroke") };
                    st.opacity = 0.0;
                } else {
                    hide(ap, TRANSFORM);
                }
            });
            let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
            let group = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
            let children = group.children().unwrap();
            // The editable shape, and with the Transform effect hidden the brush art.
            assert_eq!(children.len(), if silent { 1 } else { 2 }, "{case}, silent: {silent}");
            assert!(children[0].is_compound_shape() && !vectorcraft_brush::has_brush(&children[0]), "{case}, silent: {silent}");
            assert_eq!(ids(&children[0].appearance.effects), [TRANSFORM], "{case}, silent: {silent}");
            assert_eq!(ids(&group.appearance.effects), [SHADOW], "{case}, silent: {silent}");
            // Back to the shape as it was refused.
            s.doc_mut().unwrap().doc = before.clone();
        }
    }
}

/// Expand Brush Strokes on such a shape whose brushed stroke draws nothing, for want of a paint, a
/// width, an opacity or painted art in its brush, keeps the shape editable with its shadow and its
/// Transform effect.
#[test]
fn expanding_a_silent_brush_keeps_the_effects_that_a_compounds_copies_carry() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Scatter};
    use vectorcraft_doc::Appearance;

    for silent in ["width", "paint", "opacity", "no art", "art at 0% opacity", "unpainted art"] {
        let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
        for (effect, params) in
            [("stylize.dropShadow", json!({"x": 5, "y": 40, "blur": 0})), ("distort.transform", json!({"moveH": 90, "copies": 1}))]
        {
            run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [shape.0], "item": null}));
        }
        let effects = s
            .edit("Silent brush", |d, _| {
                let st = d.node_mut(shape).unwrap().appearance.stroke_mut().unwrap();
                let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                let kind = match silent {
                    "width" => {
                        st.width = 0.0;
                        None
                    }
                    "paint" => {
                        st.paint = Paint::None;
                        None
                    }
                    "opacity" => {
                        st.opacity = 0.0;
                        None
                    }
                    "no art" => {
                        let art = vectorcraft_doc::Node::path(NodeId(0), craft_geom::PathData::new(vec![]), black);
                        Some(BrushKind::Scatter(Scatter { art, ..Default::default() }))
                    }
                    "art at 0% opacity" => {
                        let tile = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 5.0, 5.0));
                        let dot = vectorcraft_doc::Node::path(NodeId(0), tile, black);
                        let mut art = vectorcraft_doc::Node::group(NodeId(0), vec![std::sync::Arc::new(dot)]);
                        art.opacity = 0.0;
                        Some(BrushKind::Scatter(Scatter { art, ..Default::default() }))
                    }
                    _ => {
                        let tile = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 5.0));
                        let art = vectorcraft_doc::Node::path(NodeId(0), tile, Appearance::default());
                        Some(BrushKind::Art(ArtBrush { art, ..Default::default() }))
                    }
                };
                if let Some(kind) = kind {
                    vectorcraft_brush::store(d, &[Brush { name: "3 pt. Round".into(), kind }]);
                }
                Ok(d.node(shape).unwrap().appearance.effects.clone())
            })
            .unwrap();
        assert_eq!(effects.len(), 2);
        let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
        let group = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
        assert!(group.appearance.effects.is_empty(), "{silent}: the effects apply once");
        let [kept] = group.children().unwrap().as_slice() else { panic!("{silent}: the group holds the shape alone") };
        assert!(kept.is_compound_shape() && !vectorcraft_brush::has_brush(kept), "{silent}");
        assert_eq!(kept.appearance.effects, effects, "{silent}");
    }
}

/// Expand Brush Strokes on such a shape keeps in each copy the art of a scatter brush that only an SVG
/// filter paints: on a path without a fill or stroke, or on a fill at 0% opacity. With the filter
/// hidden the brush draws nothing, and the shape stays editable.
#[test]
fn expanding_a_brush_whose_art_only_an_svg_filter_paints_keeps_that_art() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::{Appearance, Effect};

    for (on_fill, visible) in [(false, true), (true, true), (false, false), (true, false)] {
        let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [shape.0]}));
        for (effect, params) in
            [("stylize.dropShadow", json!({"x": 5, "y": 40, "blur": 0})), ("distort.transform", json!({"moveH": 90, "copies": 1}))]
        {
            run(&mut s, "effect.apply", json!({"effect": effect, "params": params, "ids": [shape.0], "item": null}));
        }
        s.edit("Flooded brush art", |d, _| {
            let xml = r##"<filter id="Flood"><feFlood flood-color="#ff0000"/></filter>"##;
            let flood = Effect { id: Appearance::SVG_FILTER.into(), params: json!({"name": "Flood", "xml": xml}), visible };
            let mut appearance = Appearance::default();
            if on_fill {
                let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
                fill.opacity = 0.0;
                fill.effects = vec![flood];
                appearance.items = vec![vectorcraft_doc::AppearanceItem::Fill(fill)];
            } else {
                appearance.effects = vec![flood];
            }
            let tile = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 5.0, 5.0));
            let art = vectorcraft_doc::Node::path(NodeId(0), tile, appearance);
            vectorcraft_brush::store(d, &[Brush { name: "3 pt. Round".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            Ok(())
        })
        .unwrap();
        let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
        let group = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
        let parts = group.children().unwrap();
        if !visible {
            assert_eq!(parts.len(), 1, "on the fill: {on_fill}: the shape alone");
            assert!(parts[0].is_compound_shape(), "on the fill: {on_fill}");
            continue;
        }
        assert_eq!(parts.len(), 2, "on the fill: {on_fill}: one group per copy");
        for copy in parts {
            assert!(!copy.is_compound_shape(), "on the fill: {on_fill}");
            let mut flooded = 0;
            copy.walk(&mut |n| {
                let rows = n.appearance.items.iter().flat_map(|item| item.effects());
                flooded += n.appearance.effects.iter().chain(rows).filter(|e| e.id == Appearance::SVG_FILTER).count();
            });
            assert!(flooded > 0, "on the fill: {on_fill}: the copy keeps its brush art");
        }
    }
}

/// The outermost compound shape draws everything in it, so a path in a compound path or a group in the
/// compound shape, and that group, take and show the compound shape's paints.
#[test]
fn nested_objects_in_a_compound_shape_take_and_show_its_paint() {
    for nested in ["object.compoundPath.make", "object.group"] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 100}));
        let (a, b, c) = (rect(&mut s, 0.0), rect(&mut s, 10.0), rect(&mut s, 20.0));
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let inner = NodeId(run(&mut s, nested, json!({}))["id"].as_u64().unwrap());
        run(&mut s, "appearance.addStroke", json!({"ids": [inner.0]}));
        run(&mut s, "select.set", json!({"ids": [inner.0, c.0]}));
        let shape = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
        give_unused_paint(&mut s, a, "#00ff00", 2.975);
        let own = |s: &Session| [a, b, inner].map(|id| s.doc().unwrap().doc.node(id).unwrap().appearance.clone());
        let before = own(&s);
        for (id, weight) in [(a, 6.0), (inner, 7.0)] {
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
            run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
            run(&mut s, "stroke.set", json!({ "weight": weight }));
            assert_eq!(shown(&s), ("#ff0000".into(), "#0000ff".into(), weight), "{nested} {id:?}");
            assert_eq!(paint(&s, shape, true), solid("#ff0000"), "{nested} {id:?}");
            assert_eq!(s.doc().unwrap().doc.node(shape).unwrap().appearance.stroke().unwrap().width, weight, "{nested} {id:?}");
            assert_eq!(own(&s), before, "{nested} {id:?}: nothing in the compound shape changes");
        }
    }
}

/// Paint edits of a group's contents preserve the enclosing compound shape's appearance.
#[test]
fn painting_group_contents_in_a_compound_shape_leaves_the_shape_alone() {
    for given in [false, true] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 100}));
        let (a, b, c) = (rect(&mut s, 0.0), rect(&mut s, 10.0), rect(&mut s, 100.0));
        let group = NodeId(run(&mut s, "object.group", json!({"ids": [a.0, b.0]}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [group.0, c.0]}));
        let shape = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [group.0]}));
        let appearances = |s: &Session| [shape, group, c].map(|id| s.doc().unwrap().doc.node(id).unwrap().appearance.clone());
        let before = appearances(&s);
        for (cmd, mut p) in [
            ("paint.setFill", json!({"color": "#ff0000"})),
            ("stroke.set", json!({"weight": 7})),
            ("paint.invert", json!({"stroke": false})),
            ("paint.editGradient", json!({"stroke": false, "kind": "radial"})),
            ("paint.setGradientGeom", json!({"stroke": false, "start": [0, 0], "end": [80, 0]})),
        ] {
            p["target"] = json!("contents");
            if given {
                p["ids"] = json!([group.0]);
            }
            let members_before = [a, b].map(|id| s.doc().unwrap().doc.node(id).unwrap().appearance.clone());
            run(&mut s, cmd, p);
            for (id, was) in [a, b].into_iter().zip(members_before) {
                let n = s.doc().unwrap().doc.node(id).unwrap();
                assert_ne!(n.appearance, was, "{cmd} edits each member, given: {given}");
                match cmd {
                    "paint.setFill" => assert_eq!(paint(&s, id, true), solid("#ff0000")),
                    "stroke.set" => assert_eq!(n.appearance.stroke().unwrap().width, 7.0),
                    "paint.invert" => assert_eq!(paint(&s, id, true), solid("#00ffff")),
                    "paint.editGradient" => {
                        assert!(
                            matches!(n.appearance.fill_paint(), Paint::Gradient(g) if g.gradient.kind == vectorcraft_color::GradientKind::Radial)
                        );
                    }
                    _ => {}
                }
            }
            if cmd == "paint.invert" {
                assert_eq!(s.last_solid.to_hex(), "#00ffff", "the remembered paint comes from the edited members");
            }
            assert_eq!(appearances(&s), before, "{cmd} preserves the shape, group and sibling, given: {given}");
        }
    }
}

/// The Eyedropper picks up the compound's appearance from one of its members, and a pick from a selected
/// member changes nothing.
#[test]
fn a_member_gives_the_eyedropper_its_compounds_appearance() {
    for make in COMPOUNDS {
        let (mut s, compound, [a, _], loose) = compound_with_unused_paint(make);
        run(&mut s, "select.set", json!({"ids": [loose.0]}));
        run(&mut s, "appearance.copyFrom", json!({"source": a.0}));
        assert_eq!((paint(&s, loose, true), paint(&s, loose, false)), (solid("#ff0000"), solid("#0000ff")), "{make}");
        let before = s.doc().unwrap().doc.node(compound).unwrap().clone();
        run(&mut s, "select.set", json!({"ids": [a.0]}));
        run(&mut s, "appearance.copyFrom", json!({"source": a.0}));
        assert_eq!(*s.doc().unwrap().doc.node(compound).unwrap(), before, "{make}");
    }
}

/// Clearing a group's contents preserves the enclosing compound shape's appearance and transparency.
#[test]
fn clearing_group_contents_in_a_compound_shape_leaves_the_shape_alone() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (a, b, c) = (rect(&mut s, 0.0), rect(&mut s, 10.0), rect(&mut s, 100.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addStroke", json!({"ids": [group.0]}));
    run(&mut s, "select.set", json!({"ids": [group.0, c.0]}));
    let shape = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [shape.0]}));
    run(&mut s, "object.setProps", json!({"ids": [shape.0], "opacity": 50, "blend": "multiply"}));
    give_unused_paint(&mut s, a, "#00ff00", 2.0);
    give_unused_paint(&mut s, b, "#ffff00", 9.0);
    let appearances = |s: &Session| [shape, group, c].map(|id| s.doc().unwrap().doc.node(id).unwrap().appearance.clone());
    let before = appearances(&s);
    let before_transparency = transparency(&s, shape);

    // A path in the group is edited alone, then the group's contents.
    run(&mut s, "appearance.clear", json!({"ids": [a.0], "target": "contents"}));
    assert_eq!((paint(&s, a, true), paint(&s, b, true)), (None, solid("#ffff00")));
    assert_eq!(appearances(&s), before);
    run(&mut s, "appearance.clear", json!({"ids": [group.0], "target": "contents"}));

    for id in [a, b] {
        assert_eq!(paint(&s, id, true), None, "the member's fill is cleared");
        assert_eq!(paint(&s, id, false), None, "the member's stroke is cleared");
    }
    assert_eq!(appearances(&s), before, "the shape, group and sibling keep their appearances");
    assert_eq!(transparency(&s, shape), before_transparency);
}

/// A face and its Live Paint group in a compound shape take and show the compound shape's fill.
#[test]
fn a_live_paint_face_and_group_in_a_compound_shape_take_and_show_its_fill() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
    let live = NodeId(run(&mut s, "livePaint.make", json!({"ids": [a.0]}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [live.0, b.0]}));
    let shape = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    let face = vectorcraft_tools::builder::faces(s.doc().unwrap().doc.node(live).unwrap())[0].id;
    let own = |s: &Session| [live, face].map(|id| s.doc().unwrap().doc.node(id).unwrap().appearance.clone());
    let before = own(&s);
    for (id, color) in [(face, "#ff0000"), (live, "#0000ff")] {
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "paint.setFill", json!({"color": color}));
        assert_eq!(paint(&s, shape, true), solid(color));
        assert_eq!(s.proxy_paints().0.color().unwrap().to_hex(), color);
        assert_eq!(own(&s), before, "the group and face keep their own appearances");
    }
    // The face selected first shows the compound shape's fill, though its group is selected too.
    let loose = rect(&mut s, 150.0);
    run(&mut s, "paint.setFill", json!({"color": "#00ff00", "ids": [loose.0]}));
    run(&mut s, "select.set", json!({"ids": [face.0, loose.0, live.0]}));
    assert_eq!(s.proxy_paints().0.color().unwrap().to_hex(), "#0000ff");
    // The reversed Eyedropper gives the clicked object what the group is drawn with.
    run(&mut s, "select.set", json!({"ids": [live.0]}));
    run(&mut s, "appearance.copyFrom", json!({"source": loose.0, "reverse": true}));
    assert_eq!(paint(&s, loose, true), solid("#0000ff"));
    // An edit of the Live Paint group's contents stays in it and leaves its hidden source path alone.
    let source = s.doc().unwrap().doc.node(a).unwrap().appearance.clone();
    run(&mut s, "appearance.clear", json!({"ids": [live.0], "target": "contents"}));
    assert_eq!(paint(&s, face, true), None);
    assert_eq!(paint(&s, shape, true), solid("#0000ff"));
    assert_eq!(s.doc().unwrap().doc.node(a).unwrap().appearance, source);
}

/// The opacity, blend mode, Isolate Blending, Knockout Group and Knockout Shape of `id`.
fn transparency(s: &Session, id: NodeId) -> (f32, BlendMode, bool, Knockout, bool) {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape)
}

/// The id and the clip and invert settings of `id`'s opacity mask, `None` when it has none.
fn mask(s: &Session, id: NodeId) -> Option<(NodeId, bool, bool)> {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    n.extras().mask.as_deref().map(|m| (m.art.id, m.clip, m.invert))
}

/// An opacity mask made from a new rectangle for `id`, with Invert Mask on → the mask art's id.
fn give_mask(s: &mut Session, id: NodeId) -> NodeId {
    let art = rect(s, 5.0);
    run(s, "select.set", json!({"ids": [id.0, art.0]}));
    run(s, "transparency.makeOpacityMask", json!({}));
    run(s, "transparency.setOpacityMask", json!({"ids": [id.0], "invert": true}));
    art
}

#[test]
fn release_gives_each_path_the_compound_paths_transparency() {
    let (mut s, compound, members, _) = compound();
    let set = json!({"ids": [compound.0], "opacity": 50, "blend": "multiply", "isolate": true, "knockout": "on", "knockoutShape": true});
    run(&mut s, "object.setProps", set);
    run(&mut s, "select.set", json!({"ids": [compound.0]}));
    run(&mut s, "object.compoundPath.release", json!({}));
    let released = s.doc().unwrap().selection.objects.clone();
    assert_eq!(released, members);
    for id in released {
        assert_eq!(transparency(&s, id), (0.5, BlendMode::Multiply, true, Knockout::On, true), "path {id:?}");
        assert_eq!(paint(&s, id, true), solid("#000000"));
    }
}

#[test]
fn release_gives_each_path_the_compound_paths_opacity_mask() {
    let (mut s, compound, members, _) = compound();
    let art = give_mask(&mut s, compound);
    run(&mut s, "select.set", json!({"ids": [compound.0]}));
    run(&mut s, "object.compoundPath.release", json!({}));
    // The mask art is in document coordinates, so each path masked by it draws as its part of the
    // masked compound path did. The first path keeps the art; the others get copies with ids of
    // their own, since stored art is in the document once.
    let masks: Vec<_> = members.iter().map(|id| mask(&s, *id)).collect();
    assert_eq!(masks[0], Some((art, true, true)));
    let (copy, clip, invert) = masks[1].unwrap();
    assert!((clip, invert) == (true, true) && copy != art, "{masks:?}");
    let geometry = |id: NodeId, art: NodeId| {
        let n = s.doc().unwrap().doc.node(id).unwrap();
        let m = n.extras().mask.as_deref().unwrap();
        assert_eq!(m.art.id, art);
        m.art.geometric_bounds()
    };
    assert_eq!(geometry(members[0], art), geometry(members[1], copy));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(mask(&s, compound), Some((art, true, true)), "one undo step gives the compound path its mask back");
}

#[test]
fn make_takes_the_backmost_objects_transparency_and_release_gives_it_back() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (back, front) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    run(&mut s, "object.setProps", json!({"ids": [back.0], "opacity": 50, "blend": "screen", "knockout": "off"}));
    run(&mut s, "object.setProps", json!({"ids": [front.0], "opacity": 80}));
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    assert_eq!(transparency(&s, compound), (0.5, BlendMode::Screen, false, Knockout::Off, false));
    run(&mut s, "object.compoundPath.release", json!({}));
    for id in [back, front] {
        assert_eq!(transparency(&s, id), (0.5, BlendMode::Screen, false, Knockout::Off, false), "path {id:?}");
    }
}

#[test]
fn make_takes_the_backmost_objects_opacity_mask() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (back, front) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    let art = give_mask(&mut s, back);
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    assert_eq!(mask(&s, compound), Some((art, true, true)));
    // The backmost path gives its mask to the compound path rather than keeping a second one.
    assert_eq!(mask(&s, back), None);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(mask(&s, back), Some((art, true, true)), "one undo step gives the path its mask back");
}

#[test]
fn make_from_a_group_takes_the_groups_transparency() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (back, front) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    run(&mut s, "object.setProps", json!({"ids": [back.0], "opacity": 80}));
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "object.setProps", json!({"ids": [group.0], "opacity": 50, "blend": "multiply"}));
    let art = give_mask(&mut s, group);
    run(&mut s, "select.set", json!({"ids": [group.0]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    // The group's 50% applied to the backmost path's 80%.
    assert_eq!(transparency(&s, compound), (0.4, BlendMode::Multiply, false, Knockout::Neutral, false));
    assert_eq!(mask(&s, compound), Some((art, true, true)));
}

/// A compound path of two rectangles with a red fill, a blue 5 pt stroke, transparency, an opacity
/// mask, the even-odd rule and pixel alignment, and a loose rectangle → (compound, members, loose, the
/// mask's art).
fn looked_compound() -> (Session, NodeId, [NodeId; 2], NodeId, NodeId) {
    let (mut s, compound, members, loose) = compound_with_unused_paint("object.compoundPath.make");
    let set = json!({"ids": [compound.0], "opacity": 50, "blend": "multiply", "isolate": true, "knockout": "on", "knockoutShape": true});
    run(&mut s, "object.setProps", set);
    run(&mut s, "path.setFillRule", json!({"rule": "evenOdd", "ids": [compound.0]}));
    run(&mut s, "object.setPixelAligned", json!({"on": true, "ids": [compound.0]}));
    let art = give_mask(&mut s, compound);
    run(&mut s, "select.none", json!({}));
    (s, compound, members, loose, art)
}

fn fill_rule(s: &Session, id: NodeId) -> craft_geom::FillRule {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => *rule,
        _ => panic!("{id:?} is not a path"),
    }
}

/// Checks that path `path` has the look of [`looked_compound`]'s compound path, whose mask has the art
/// `art`, and that the compound path `compound` still has it.
fn check_look(s: &Session, compound: NodeId, path: NodeId, art: NodeId, by: &str) {
    let d = &s.doc().unwrap().doc;
    assert_eq!(paint(s, path, true), solid("#ff0000"), "{by}: fill");
    assert_eq!(paint(s, path, false), solid("#0000ff"), "{by}: stroke");
    let (n, c) = (d.node(path).unwrap(), d.node(compound).unwrap());
    assert_eq!(n.appearance, c.appearance, "{by}");
    assert_eq!(transparency(s, path), (0.5, BlendMode::Multiply, true, Knockout::On, true), "{by}");
    assert_eq!(fill_rule(s, path), craft_geom::FillRule::EvenOdd, "{by}");
    assert!(n.extras().pixel_aligned, "{by}");
    // Stored art is in the document once, so the path's mask has a copy of the art.
    assert_eq!(mask(s, compound), Some((art, true, true)), "{by}: the compound path keeps its mask");
    let (copy, clip, invert) = mask(s, path).unwrap();
    assert_eq!((clip, invert), (true, true), "{by}");
    assert_ne!(copy, art, "{by}");
    let bounds = |id: NodeId| d.node(id).unwrap().extras().mask.as_deref().unwrap().art.geometric_bounds();
    let expected = bounds(compound);
    assert_eq!(bounds(path), expected, "{by}");
}

/// The commands that take a path out of a compound path into a layer.
const TAKE_OUT: [&str; 4] = ["layer.move", "layer.collectInNew", "layer.merge", "node.move"];

/// Runs `command`, one of [`TAKE_OUT`], for `path`, a path of a compound path on the first layer.
fn take_out(s: &mut Session, command: &str, path: NodeId) {
    let layer = s.doc().unwrap().doc.layers[0].id;
    let params = match command {
        "layer.move" => json!({"ids": [path.0], "target": layer.0, "place": "inside"}),
        "layer.collectInNew" => json!({"ids": [path.0]}),
        "layer.merge" => json!({"ids": [path.0, layer.0]}),
        _ => json!({"id": path.0, "parent": layer.0}),
    };
    run(s, command, params);
}

/// A path that a command takes out of a compound path into a layer is painted on the canvas.
#[test]
fn a_path_taken_out_of_a_compound_path_is_painted() {
    for command in TAKE_OUT {
        let (mut s, compound, members, _) = compound();
        take_out(&mut s, command, members[1]);
        // The second path reaches from x 10 to 50, the first only to 40.
        let hit = vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, craft_geom::Point::new(45.0, 20.0), Default::default());
        assert!(hit.is_some(), "{command}");
        assert_eq!(paint(&s, compound, true), solid("#000000"), "{command}");
    }
}

/// A path that a command takes out of a compound path into a layer has the look the compound path drew
/// it with. The compound path keeps its look and its other path, and one Undo puts everything back.
#[test]
fn a_path_taken_out_of_a_compound_path_keeps_its_look() {
    for command in TAKE_OUT {
        let (mut s, compound, members, _, art) = looked_compound();
        let path = members[1];
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        take_out(&mut s, command, path);
        let d = &s.doc().unwrap().doc;
        assert!(d.parent_of(path).and_then(|p| d.node(p)).unwrap().is_layer(), "{command}");
        check_look(&s, compound, path, art, command);
        let left: Vec<NodeId> = d.node(compound).unwrap().children().unwrap().iter().map(|c| c.id).collect();
        assert_eq!(left, members[..1], "{command}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before, "{command}: undone");
    }
}

/// Two paths, the first one linked to the graphic style Member, made into one compound path.
fn compound_of_a_styled_path() -> (Session, NodeId, [NodeId; 2]) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let paths = [rect(&mut s, 0.0), rect(&mut s, 10.0)];
    run(&mut s, "paint.setFill", json!({"color": "#00ff00", "ids": [paths[0].0]}));
    run(&mut s, "graphicStyle.new", json!({"id": paths[0].0, "name": "Member"}));
    assert_eq!(style_link(&s, paths[0]).as_deref(), Some("Member"));
    run(&mut s, "select.set", json!({"ids": paths.map(|p| p.0)}));
    run(&mut s, "object.compoundPath.make", json!({}));
    let compound = s.doc().unwrap().selection.objects[0];
    (s, compound, paths)
}

/// The name of the graphic style that `id` itself is linked to.
fn style_link(s: &Session, id: NodeId) -> Option<String> {
    let d = &s.doc().unwrap().doc;
    let link = d.node(id).unwrap().extras().graphic_style?;
    Some(d.graphic_style_by_id(link).unwrap().name.clone())
}

/// A path that leaves a compound path, released, moved or copied, is linked to the graphic style of
/// the compound path, whose look it takes, and not to the style it had before.
#[test]
fn a_path_out_of_a_compound_path_takes_its_graphic_style() {
    let release = "object.compoundPath.release";
    for styled in [false, true] {
        for command in [release, "copy"].into_iter().chain(TAKE_OUT) {
            let (mut s, compound, paths) = compound_of_a_styled_path();
            run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [compound.0]}));
            if styled {
                run(&mut s, "graphicStyle.new", json!({"id": compound.0, "name": "Sign"}));
            }
            let mut out = paths[0];
            if command == release {
                run(&mut s, "select.set", json!({"ids": [compound.0]}));
                run(&mut s, release, json!({}));
            } else if command == "copy" {
                let layer = s.doc().unwrap().doc.layers[0].id;
                let made = run(&mut s, "layer.move", json!({"ids": [out.0], "target": layer.0, "place": "inside", "copy": true}));
                out = NodeId(made["ids"][0].as_u64().unwrap());
            } else {
                take_out(&mut s, command, out);
            }
            assert_eq!(paint(&s, out, true), solid("#ff0000"), "{command}");
            assert_eq!(style_link(&s, out).as_deref(), styled.then_some("Sign"), "{command}, styled: {styled}");
        }
    }
}

/// A compound path is linked to the graphic style of the backmost path, whose look it takes, and gives
/// the link to its paths when it is released.
#[test]
fn a_compound_path_takes_the_graphic_style_of_the_backmost_path() {
    let (mut s, compound, paths) = compound_of_a_styled_path();
    assert_eq!(style_link(&s, compound).as_deref(), Some("Member"));
    run(&mut s, "object.compoundPath.release", json!({}));
    for path in paths {
        assert_eq!(style_link(&s, path).as_deref(), Some("Member"));
    }
}

/// A copy that Alt-dragging the row of a compound path's path makes in a layer has the compound path's
/// look, with mask art of its own, and the path stays as it was.
#[test]
fn a_row_copied_out_of_a_compound_path_has_its_look() {
    let (mut s, compound, members, loose, art) = looked_compound();
    let before = s.doc().unwrap().doc.node(compound).unwrap().clone();
    let out = run(&mut s, "layer.move", json!({"ids": [members[1].0], "target": loose.0, "place": "above", "copy": true}));
    check_look(&s, compound, NodeId(out["ids"][0].as_u64().unwrap()), art, "copy");
    assert_eq!(s.doc().unwrap().doc.node(compound), Some(&before));
}

/// Two paths taken out in one step each get mask art of their own, and the compound path stays, empty.
#[test]
fn all_paths_taken_out_of_a_compound_path_keep_its_look() {
    let (mut s, compound, members, loose, art) = looked_compound();
    run(&mut s, "layer.move", json!({"ids": [members[0].0, members[1].0], "target": loose.0, "place": "above"}));
    for path in members {
        check_look(&s, compound, path, art, "both");
    }
    assert_ne!(mask(&s, members[0]).unwrap().0, mask(&s, members[1]).unwrap().0);
    assert_eq!(s.doc().unwrap().doc.node(compound).unwrap().children().map(Vec::len), Some(0));
}

/// A path keeps its own opacity mask when the compound path it leaves has none.
#[test]
fn a_path_taken_out_of_an_unmasked_compound_path_keeps_its_own_mask() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (back, front, loose) = (rect(&mut s, 0.0), rect(&mut s, 10.0), rect(&mut s, 100.0));
    let art = give_mask(&mut s, front);
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [compound.0]}));
    run(&mut s, "layer.move", json!({"ids": [front.0], "target": loose.0, "place": "above"}));
    assert_eq!(paint(&s, front, true), solid("#ff0000"));
    assert_eq!(mask(&s, front), Some((art, true, true)));
}

/// The paths of a compound shape have paint of their own: one moved out of it keeps that.
#[test]
fn a_path_taken_out_of_a_compound_shape_keeps_its_own_paint() {
    let (mut s, _, members, loose) = compound_with_unused_paint("object.compoundShape.make");
    let own = s.doc().unwrap().doc.node(members[1]).unwrap().appearance.clone();
    run(&mut s, "layer.move", json!({"ids": [members[1].0], "target": loose.0, "place": "above"}));
    assert_eq!(paint(&s, members[1], true), solid("#ffff00"));
    assert_eq!(s.doc().unwrap().doc.node(members[1]).unwrap().appearance, own);
}

/// The layers, and the art of the pattern "Tile" when there is one.
fn layers_and_tile(s: &Session) -> (Vec<Arc<vectorcraft_doc::Node>>, Vec<Arc<vectorcraft_doc::Node>>) {
    let d = &s.doc().unwrap().doc;
    (d.layers.clone(), d.pattern("Tile").map(|p| p.art.clone()).unwrap_or_default())
}

/// Two paths of a compound path that a command gets by id with an object outside it stand for the
/// compound path: the result is that of the same command on the selection, with the compound path's
/// paint. It is one undo step.
#[test]
fn paths_of_a_compound_path_given_by_id_stand_for_it() {
    for (command, params) in [
        ("transparency.makeOpacityMask", json!({})),
        ("object.blend.make", json!({"steps": 2})),
        ("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20})),
        ("object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2})),
        ("object.envelope.makeWithTopObject", json!({})),
        ("object.pattern.make", json!({"name": "Tile", "edit": false})),
        ("object.repeat.grid", json!({})),
        ("object.repeater.make", json!({})),
        ("livePaint.make", json!({})),
    ] {
        let (mut selected, _, members, loose) = compound();
        let ids = json!([members[0].0, members[1].0, loose.0]);
        run(&mut selected, "select.set", json!({ "ids": ids }));
        run(&mut selected, command, params.clone());
        let expected = layers_and_tile(&selected);

        let (mut s, ..) = compound();
        run(&mut s, "select.none", json!({}));
        let before = layers_and_tile(&s);
        let steps = s.doc().unwrap().history.undo.len();
        let mut given = params;
        given["ids"] = ids;
        run(&mut s, command, given);
        assert_eq!(layers_and_tile(&s), expected, "{command}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(layers_and_tile(&s), before, "{command}: undone");
    }
}

/// Make Opacity Mask given paths of a compound path and an object above it masks the compound path,
/// which keeps its paths and its paint. Given those paths alone, it gives the compound path an empty
/// mask and enters mask editing.
#[test]
fn an_opacity_mask_made_for_paths_of_a_compound_path_masks_it() {
    for picked in [1..2, 0..2] {
        let (mut s, compound, members, loose) = compound();
        let mut ids: Vec<u64> = members[picked.clone()].iter().map(|m| m.0).collect();
        ids.push(loose.0);
        let made = run(&mut s, "transparency.makeOpacityMask", json!({ "ids": ids }));
        assert_eq!(made, json!({"id": compound.0, "editing": false}), "{picked:?}");
        assert_eq!(mask(&s, compound).map(|(art, ..)| art), Some(loose), "{picked:?}");
        assert_eq!(paint(&s, compound, true), solid("#000000"), "{picked:?}");
        let kept: Vec<NodeId> = s.doc().unwrap().doc.node(compound).unwrap().children().unwrap().iter().map(|c| c.id).collect();
        assert_eq!(kept, members, "{picked:?}");
    }
    let (mut s, compound, members, _) = compound();
    let made = run(&mut s, "transparency.makeOpacityMask", json!({"ids": [members[0].0, members[1].0]}));
    assert_eq!(made, json!({"id": compound.0, "editing": true}));
}

/// Live Paint Merge given a path of a compound path by id takes the whole compound path into the
/// Live Paint group.
#[test]
fn live_paint_merge_takes_the_compound_path_of_a_path_given_by_id() {
    let (mut s, compound, members, loose) = compound();
    let group = NodeId(run(&mut s, "livePaint.make", json!({"ids": [loose.0]}))["id"].as_u64().unwrap());
    run(&mut s, "livePaint.merge", json!({"ids": [group.0, members[1].0]}));
    let d = &s.doc().unwrap().doc;
    assert!(d.ancestry(compound).unwrap().contains(&group), "the compound path is in the Live Paint group");
    let kept: Vec<NodeId> = d.node(compound).unwrap().children().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(kept, members);
}

/// Live Paint Fill given a path of a compound path by id, alone or with another object, makes the
/// whole compound path live, as for the selected path: the edges have the compound path's stroke,
/// and the clicked face takes the fill. It is one undo step.
#[test]
fn live_paint_fill_takes_the_compound_path_of_a_path_given_by_id() {
    use vectorcraft_tools::builder::{edges, is_live_paint};

    for with_loose in [false, true] {
        let (mut selected, _, members, loose) = compound();
        let mut ids = vec![members[0].0];
        if with_loose {
            ids.push(loose.0);
        }
        run(&mut selected, "select.set", json!({ "ids": ids }));
        run(&mut selected, "livePaint.fill", json!({"point": [5, 20], "color": "#ff0000"}));
        let expected = layers_and_tile(&selected);

        let (mut s, compound, members, _) = compound();
        run(&mut s, "select.none", json!({}));
        let before = layers_and_tile(&s);
        let steps = s.doc().unwrap().history.undo.len();
        let filled = run(&mut s, "livePaint.fill", json!({"ids": ids, "point": [5, 20], "color": "#ff0000"}));
        assert_eq!(layers_and_tile(&s), expected, "with the loose object: {with_loose}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        assert_eq!(paint(&s, NodeId(filled["face"].as_u64().unwrap()), true), solid("#ff0000"));

        let d = &s.doc().unwrap().doc;
        let group = d.node(NodeId(filled["group"].as_u64().unwrap())).unwrap();
        assert!(is_live_paint(group));
        assert!(d.ancestry(compound).unwrap().contains(&group.id), "the compound path is in the Live Paint group");
        let kept: Vec<NodeId> = d.node(compound).unwrap().children().unwrap().iter().map(|c| c.id).collect();
        assert_eq!(kept, members);
        let edges: Vec<NodeId> = edges(group).iter().map(|e| e.id).collect();
        assert!(!edges.is_empty());
        for edge in edges {
            assert_eq!(paint(&s, edge, false), solid("#000000"), "with the loose object: {with_loose}");
        }
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(layers_and_tile(&s), before);
    }
}

/// The Live Paint Bucket reads a selected path of a compound path as the compound path: a click on
/// another path of it makes the compound path live, and a triple-click whose first click makes the
/// group compares the fill of the compound path, so a far face with that fill is painted too.
#[test]
fn the_live_paint_bucket_takes_the_compound_path_of_a_selected_path() {
    use vectorcraft_tools::builder::{live_paint_at, visible_face_at};
    use vectorcraft_tools::{PointerEvent, PointerKind};

    // x = 45 is in the second path only, and x = 5 in the first only.
    for x in [45.0, 5.0] {
        let (mut s, compound, members, loose) = compound();
        run(&mut s, "select.set", json!({"ids": [members[0].0, loose.0]}));
        assert_eq!(s.doc().unwrap().selection.objects, [members[0], loose]);
        let v = ViewInfo::default();
        s.select_tool("livePaintBucket", v).unwrap();
        s.paint.fill = Paint::solid(Color::from_hex("#00ff00").unwrap());
        for kind in [
            PointerKind::Down,
            PointerKind::Up,
            PointerKind::Down,
            PointerKind::Up,
            PointerKind::DoubleClick,
            PointerKind::Down,
            PointerKind::Up,
            PointerKind::TripleClick,
        ] {
            s.pointer(&PointerEvent::new(kind, x, 20.0), v).unwrap();
        }
        let d = &s.doc().unwrap().doc;
        let group = live_paint_at(d, craft_geom::Point::new(x, 20.0)).expect("the click made a Live Paint group");
        assert!(d.ancestry(compound).unwrap().contains(&group), "x = {x}: the compound path is in the Live Paint group");
        let faces = [x, 120.0].map(|x| visible_face_at(d.node(group).unwrap(), craft_geom::Point::new(x, 20.0)).unwrap().id);
        assert_eq!(faces.map(|f| paint(&s, f, true)), [solid("#00ff00"), solid("#00ff00")], "x = {x}");
    }
}

/// The first Bucket click isolates the new Live Paint group and the second repaints the same face.
#[test]
fn the_live_paint_bucket_repaints_a_face_after_converting_an_isolated_compound_path() {
    use vectorcraft_tools::builder::{live_paint_at, visible_face_at};
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let (mut s, compound, members, _) = compound();
    run(&mut s, "object.isolate", json!({"id": compound.0}));
    run(&mut s, "select.set", json!({"ids": [members[0].0]}));
    assert_eq!(s.doc().unwrap().isolation, Some(compound));
    assert_eq!(s.doc().unwrap().selection.objects, [members[0]]);
    let v = ViewInfo::default();
    s.select_tool("livePaintBucket", v).unwrap();
    let point = craft_geom::Point::new(5.0, 20.0);

    let click = |s: &mut Session, color: &str| {
        s.paint.fill = Paint::solid(Color::from_hex(color).unwrap());
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, point.x, point.y), v).unwrap();
        }
        let st = s.doc().unwrap();
        let group = live_paint_at(&st.doc, point).expect("the Bucket makes a Live Paint group");
        assert_eq!(st.isolation, Some(group));
        let face = visible_face_at(st.doc.node(group).unwrap(), point).unwrap().id;
        assert_eq!(paint(s, face, true), solid(color));
        (group, face)
    };
    let (group, face) = click(&mut s, "#ff0000");
    assert_eq!(click(&mut s, "#00ff00"), (group, face));

    run(&mut s, "edit.undo", json!({}));
    assert_eq!(paint(&s, face, true), solid("#ff0000"));
    assert_eq!(s.doc().unwrap().isolation, Some(group));
    run(&mut s, "edit.undo", json!({}));
    let st = s.doc().unwrap();
    assert!(st.doc.node(group).is_none());
    assert_eq!(st.isolation, None);
}

/// Live Paint Fill preserves isolation on the group that contains the converted artwork.
#[test]
fn live_paint_fill_preserves_isolation_on_the_enclosing_group() {
    let (mut s, compound, members, _) = compound();
    let group = NodeId(run(&mut s, "object.group", json!({"ids": [compound.0]}))["id"].as_u64().unwrap());
    run(&mut s, "object.isolate", json!({"id": group.0}));
    let filled = run(&mut s, "livePaint.fill", json!({"ids": [members[0].0], "point": [5, 20], "color": "#ff0000"}));
    let made = NodeId(filled["group"].as_u64().unwrap());
    let face = NodeId(filled["face"].as_u64().unwrap());
    let st = s.doc().unwrap();
    assert_eq!(st.isolation, Some(group));
    assert_eq!(st.doc.parent_of(made), Some(group));
    assert_eq!(st.doc.parent_of(face), Some(made));
    assert_eq!(paint(&s, face, true), solid("#ff0000"));
}

#[test]
fn live_paint_merge_returns_isolation_to_the_symbol_editing_layer() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let outside = rect(&mut s, 0.0);
    let group = NodeId(run(&mut s, "livePaint.make", json!({"ids": [outside.0]}))["id"].as_u64().unwrap());
    let art = rect(&mut s, 60.0);
    run(&mut s, "symbol.new", json!({"name": "Box", "ids": [art.0]}));
    let layer = NodeId(run(&mut s, "symbol.edit", json!({"name": "Box"}))["layer"].as_u64().unwrap());
    let drawn = rect(&mut s, 100.0);
    run(&mut s, "object.isolate", json!({"id": drawn.0}));
    assert_eq!(s.doc().unwrap().isolation, Some(drawn));

    run(&mut s, "livePaint.merge", json!({"ids": [group.0, drawn.0]}));
    let st = s.doc().unwrap();
    assert!(st.doc.ancestry(drawn).unwrap().contains(&group));
    assert_eq!(st.doc.symbol_edit.as_ref().unwrap().layer, layer);
    assert_eq!(st.isolation, Some(layer));
}

/// Exiting isolation adds the converted path to the enclosing Live Paint group's sources.
#[test]
fn live_paint_isolation_adds_a_converted_drawn_path_on_exit() {
    use vectorcraft_tools::builder::sources;

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let original = rect(&mut s, 0.0);
    let outer = NodeId(run(&mut s, "livePaint.make", json!({"ids": [original.0]}))["id"].as_u64().unwrap());
    run(&mut s, "object.isolate", json!({"id": outer.0}));
    let drawn = rect(&mut s, 60.0);
    assert_eq!(s.doc().unwrap().doc.parent_of(drawn), Some(outer));
    run(&mut s, "object.isolate", json!({"id": drawn.0}));
    let filled = run(&mut s, "livePaint.fill", json!({"ids": [drawn.0], "point": [80, 20], "color": "#ff0000"}));
    let inner = NodeId(filled["group"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().isolation, Some(inner));

    run(&mut s, "object.exitIsolation", json!({}));
    let st = s.doc().unwrap();
    assert_eq!(st.isolation, None);
    let outer_sources = sources(st.doc.node(outer).unwrap()).unwrap();
    assert_eq!(st.doc.parent_of(drawn), Some(outer_sources.id));
}

/// The Shape Builder commands given a path of a compound path by id take the whole compound path, as for
/// the selected path: the regions are those of the compound path, and the merged shape has its fill and
/// goes beside it. It is one undo step.
#[test]
fn shape_builder_commands_take_the_compound_path_of_a_path_given_by_id() {
    let points = json!([[5, 20], [120, 20]]);
    let start = || {
        let (mut s, compound, members, loose) = compound();
        run(&mut s, "paint.setFill", json!({"ids": [compound.0], "color": "#ff0000"}));
        (s, compound, [members[0].0, loose.0])
    };
    let (mut selected, _, ids) = start();
    run(&mut selected, "select.set", json!({"ids": ids}));
    run(&mut selected, "shapeBuilder.merge", json!({"points": points}));
    let expected = layers_and_tile(&selected);

    let (mut s, compound, ids) = start();
    run(&mut s, "select.none", json!({}));
    let regions = run(&mut s, "shapeBuilder.regions", json!({"ids": ids}));
    let whole = run(&mut s, "shapeBuilder.regions", json!({"ids": [compound.0, ids[1]]}));
    assert_eq!(regions, whole);
    let steps = s.doc().unwrap().history.undo.len();
    let made = run(&mut s, "shapeBuilder.merge", json!({"ids": ids, "points": points}));
    assert_eq!(layers_and_tile(&s), expected);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    let merged = NodeId(made["merged"].as_u64().unwrap());
    assert_eq!(paint(&s, merged, true), solid("#ff0000"));
    let d = &s.doc().unwrap().doc;
    assert!(d.node(d.parent_of(merged).unwrap()).unwrap().is_layer(), "the merged shape is not a path of the compound path");

    // x = 45 is in the other path of the compound path only.
    let (mut s, compound, ids) = start();
    let copy = run(&mut s, "shapeBuilder.copyRegion", json!({"ids": [ids[0]], "point": [45, 20]}));
    assert_eq!(copy["above"], json!(compound.0));
}

/// A hidden or locked member keeps Shape Builder Merge from taking the compound path by a member's id.
#[test]
fn shape_builder_merge_leaves_the_compound_path_of_a_locked_path_alone() {
    for locked in [true, false] {
        for named in [&[0][..], &[1], &[0, 1]] {
            let (mut s, compound, members, loose) = compound();
            let n = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(members[0]).unwrap();
            (n.locked, n.visible) = (locked, locked);
            let before = s.doc().unwrap().doc.node(compound).unwrap().clone();
            let ids: Vec<_> = named.iter().map(|&i| members[i].0).chain([loose.0]).collect();
            run(&mut s, "shapeBuilder.merge", json!({"ids": ids, "points": [[45, 20], [120, 20]], "fill": "#ff0000"}));
            assert_eq!(s.doc().unwrap().doc.node(compound), Some(&before), "locked: {locked}, named: {named:?}");
        }
    }
}

/// The Shape Builder tool reads a selected path of a compound path as the compound path: a click in an
/// area that only another path of it covers makes a shape there with the current fill.
#[test]
fn the_shape_builder_tool_takes_the_compound_path_of_a_selected_path() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let (mut s, _, members, loose) = compound();
    run(&mut s, "select.set", json!({"ids": [members[0].0, loose.0]}));
    let v = ViewInfo::default();
    s.select_tool("shapeBuilder", v).unwrap();
    s.paint.fill = Paint::solid(Color::from_hex("#00ff00").unwrap());
    let steps = s.doc().unwrap().history.undo.len();
    // x = 45 is in the second path only.
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 45.0, 20.0), v).unwrap();
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    let green: Vec<NodeId> = s.doc().unwrap().selection.objects.iter().copied().filter(|id| paint(&s, *id, true) == solid("#00ff00")).collect();
    let [made] = green[..] else { panic!("one shape has the current fill: {green:?}") };
    let d = &s.doc().unwrap().doc;
    assert!(d.node(d.parent_of(made).unwrap()).unwrap().is_layer(), "the shape is not a path of the compound path");
}

/// With a layer and a rectangle in it selected, a click of the Live Paint Bucket makes the
/// rectangle live and fills it.
#[test]
fn the_live_paint_bucket_fills_a_rectangle_selected_with_its_layer() {
    use vectorcraft_tools::builder::{live_paint_at, visible_face_at};
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let loose = rect(&mut s, 10.0);
    let layer = s.doc().unwrap().doc.layers[0].id;
    run(&mut s, "select.set", json!({"ids": [layer.0, loose.0]}));
    assert_eq!(s.doc().unwrap().selection.objects, [layer, loose]);

    let v = ViewInfo::default();
    s.select_tool("livePaintBucket", v).unwrap();
    s.paint.fill = Paint::solid(Color::from_hex("#00ff00").unwrap());
    let point = craft_geom::Point::new(30.0, 20.0);
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, point.x, point.y), v).unwrap();
    }

    let d = &s.doc().unwrap().doc;
    let group = live_paint_at(d, point).expect("the click made a Live Paint group");
    let face = visible_face_at(d.node(group).unwrap(), point).unwrap().id;
    assert_eq!(paint(&s, face, true), solid("#00ff00"));
}

/// A Repeater's `boundary` that names a path of a compound path is the compound path.
#[test]
fn a_repeater_boundary_given_as_a_path_of_a_compound_path_is_the_compound_path() {
    let (mut s, compound, members, loose) = compound();
    let params = json!({"ids": [members[1].0, loose.0], "boundary": members[1].0});
    let repeater = NodeId(run(&mut s, "object.repeater.make", params)["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    let held: Vec<NodeId> = d.node(repeater).unwrap().children().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(held, [loose, compound]);
}

/// Make Repeater refuses a locked or hidden path of a compound path given by id, and changes nothing.
#[test]
fn a_repeater_refuses_a_path_of_a_compound_path_that_cannot_be_edited() {
    for hidden in [false, true] {
        let (mut s, compound, members, loose) = compound();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let member = d.node_mut(members[1]).unwrap();
        member.locked = !hidden;
        member.visible = !hidden;
        let before = layers_and_tile(&s);
        let err = s.execute("object.repeater.make", &json!({"ids": [members[1].0, loose.0]})).unwrap_err();
        assert!(err.to_string().ends_with("each object must be editable"), "{err}");
        assert_eq!(layers_and_tile(&s), before);
        let params = json!({"ids": [compound.0, loose.0], "boundary": members[1].0});
        let err = s.execute("object.repeater.make", &params).unwrap_err();
        assert!(err.to_string().ends_with("each object must be editable"), "{err}");
        assert_eq!(layers_and_tile(&s), before);
    }
}

/// A hidden path of a compound path named with the group that holds it does not stop Make Repeater:
/// the group is the object, and the path adds none.
#[test]
fn a_repeater_accepts_a_group_named_with_its_hidden_compound_path_member() {
    let (mut s, compound, members, loose) = compound();
    let group = NodeId(run(&mut s, "object.group", json!({"ids": [compound.0]}))["id"].as_u64().unwrap());
    let member = members[1];
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(member).unwrap().visible = false;
    let params = json!({"ids": [group.0, member.0, loose.0]});
    let repeater = NodeId(run(&mut s, "object.repeater.make", params)["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    let held: Vec<NodeId> = d.node(repeater).unwrap().children().unwrap().iter().map(|c| c.id).collect();
    // The loose path is the boundary and goes last.
    assert_eq!(held, [group, loose]);
}

/// Make Repeater given a compound path and a hidden path of it takes the compound path.
#[test]
fn a_repeater_accepts_a_compound_path_named_with_its_hidden_member() {
    let (mut s, compound, members, loose) = compound();
    let member = members[1];
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(member).unwrap().visible = false;
    let params = json!({"ids": [compound.0, member.0, loose.0]});
    let repeater = NodeId(run(&mut s, "object.repeater.make", params)["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    let held: Vec<NodeId> = d.node(repeater).unwrap().children().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(held, [loose, compound]);
}

/// A blend counts a compound path's anchors through all of its paths, so a start for one of its paths
/// is refused and nothing changes.
#[test]
fn a_blend_start_for_a_path_of_a_compound_path_is_refused() {
    let (mut s, compound, members, loose) = compound();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("object.blend.make", &json!({"ids": [members[1].0, loose.0], "starts": [1, null]})).unwrap_err();
    assert!(err.to_string().ends_with(&format!("needs the id of its compound path, {}", compound.0)), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
    run(&mut s, "object.blend.make", json!({"ids": [compound.0, loose.0], "starts": [5, null]}));
}

/// Paths of one compound path are one object, so Blend and Make with Top Object given only those
/// refuse them and change nothing.
#[test]
fn commands_that_need_two_objects_refuse_the_paths_of_one_compound_path() {
    for (command, reason) in
        [("object.blend.make", "select at least two objects"), ("object.envelope.makeWithTopObject", "select the content and a path on top")]
    {
        let (mut s, _, members, _) = compound();
        let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let err = s.execute(command, &json!({"ids": [members[0].0, members[1].0]})).unwrap_err();
        assert!(err.to_string().ends_with(reason), "{command}: {err}");
        assert_eq!(s.doc().unwrap().doc, before, "{command}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{command}");
    }
}

/// Release Compound Path gives each path the fill rule the compound path drew it with.
#[test]
fn release_gives_each_path_the_compound_paths_fill_rule() {
    let (mut s, compound, members, _, _) = looked_compound();
    let own = members.map(|id| fill_rule(&s, id));
    assert_eq!(own, [craft_geom::FillRule::NonZero; 2]);
    run(&mut s, "select.set", json!({"ids": [compound.0]}));
    run(&mut s, "object.compoundPath.release", json!({}));
    let released = members.map(|id| fill_rule(&s, id));
    assert_eq!(released, [craft_geom::FillRule::EvenOdd; 2]);
}

#[test]
fn release_of_an_unmasked_compound_path_keeps_a_front_paths_own_mask() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (back, front) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    let art = give_mask(&mut s, front);
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    assert_eq!(mask(&s, compound), None);
    run(&mut s, "select.set", json!({"ids": [compound.0]}));
    run(&mut s, "object.compoundPath.release", json!({}));
    assert_eq!(mask(&s, front), Some((art, true, true)));
    assert_eq!(mask(&s, back), None);
}

#[test]
fn expanding_with_a_missing_brush_is_atomic_for_every_target_kind() {
    for make in ["object.compoundShape.make", "object.compoundPath.make"] {
        let (mut s, shape, _, loose) = compound_with_unused_paint(make);
        for id in [shape, loose] {
            run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [id.0]}));
        }
        for missing_target in [shape, loose] {
            s.edit("Missing brush", |d, _| {
                let n = d.node_mut(missing_target).unwrap();
                let mut missing = n.appearance.stroke().unwrap().clone();
                missing.brush = Some("Missing".into());
                n.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(missing));
                Ok(())
            })
            .unwrap();
            let before = s.doc().unwrap().doc.clone();
            let selected = s.doc().unwrap().selection.clone();
            let steps = s.doc().unwrap().history.undo.len();
            let err = s.execute("object.expandBrush", &json!({"ids": [loose.0, shape.0]})).unwrap_err().to_string();
            assert!(err.contains("Missing"), "{err}");
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(s.doc().unwrap().selection, selected);
            assert_eq!(s.doc().unwrap().history.undo.len(), steps);
            // Reversing target order must still refuse without any edit.
            let err = s.execute("object.expandBrush", &json!({"ids": [shape.0, loose.0]})).unwrap_err().to_string();
            assert!(err.contains("Missing"));
            run(&mut s, "edit.undo", json!({}));
        }
        assert!(!run(&mut s, "object.expandBrush", json!({"ids": [loose.0]}))["ids"].as_array().unwrap().is_empty());
    }
}

#[test]
fn expanding_keeps_hidden_sources_hidden_and_can_show_the_base() {
    for make in ["object.compoundShape.make", "object.compoundPath.make"] {
        for visible in [false, true] {
            for transformed in [false, true] {
                let (mut s, shape, _, loose) = compound_with_unused_paint(make);
                for id in [shape, loose] {
                    run(&mut s, "brush.apply", json!({"name": "3 pt. Round", "ids": [id.0]}));
                }
                if transformed && make == "object.compoundShape.make" {
                    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 90}, "ids": [shape.0], "item": null}));
                }
                // Hidden objects named by id are refused, so the selection holds them.
                run(&mut s, "select.set", json!({"ids": [shape.0, loose.0]}));
                let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                for id in [shape, loose] {
                    d.node_mut(id).unwrap().visible = visible;
                }
                let before = s.doc().unwrap().doc.clone();
                let out = run(&mut s, "object.expandBrush", json!({}));
                assert_eq!(out["ids"].as_array().unwrap().len(), 2, "both brushed targets expand");
                for id in out["ids"].as_array().unwrap() {
                    let n = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
                    assert_eq!(n.visible, visible);
                    assert!(!n.children().unwrap().is_empty(), "the expanded group contains its base and brush art");
                    assert!(n.children().unwrap().iter().all(|c| c.visible), "showing the group shows its base too");
                }
                run(&mut s, "edit.undo", json!({}));
                assert_eq!(s.doc().unwrap().doc, before);
            }
        }
    }
}

#[test]
fn expanding_a_compound_composites_stroke_rows_with_and_without_effects() {
    for transformed in [false, true] {
        let (mut s, shape, _, _) = compound_with_unused_paint("object.compoundShape.make");
        run(&mut s, "brush.apply", json!({"name": "Dots", "ids": [shape.0]}));
        s.edit("Row transparency", |d, _| {
            let st = d.node_mut(shape).unwrap().appearance.stroke_mut().unwrap();
            st.opacity = 0.5;
            st.blend = BlendMode::Multiply;
            Ok(())
        })
        .unwrap();
        if transformed {
            run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 90}, "ids": [shape.0], "item": null}));
        }
        let out = run(&mut s, "object.expandBrush", json!({"ids": [shape.0]}));
        let n = s.doc().unwrap().doc.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
        let row = n.children().unwrap().iter().find(|c| !c.is_compound_shape()).unwrap();
        assert_eq!((row.opacity, row.blend), (0.5, BlendMode::Multiply));
        assert!(row.isolate, "evaluated and unevaluated compounds preserve the live row backdrop");
        assert!(row.children().unwrap().len() > 1, "all scatter copies share a row composite");
        assert!(row.children().unwrap().iter().all(|c| c.opacity == 1.0 && c.blend == BlendMode::Normal));
    }
}
