use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_render::effects;

use crate::{NodeId, Session};

fn session_with_rect() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    (s, NodeId(r["id"].as_u64().unwrap()))
}

fn node(s: &Session, id: NodeId) -> vectorcraft_doc::Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

/// A path whose stroke names a brush the document lacks, so Expand Appearance outlines it, and is
/// too complex to outline.
pub(crate) fn path_with_a_missing_brush() -> (Session, NodeId) {
    let (mut s, id) = crate::tests_outlinestroke::filled_path_with_complex_stroke();
    s.edit("Set the missing brush", |d, _| {
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some("Missing brush".into());
        Ok(())
    })
    .unwrap();
    (s, id)
}

#[test]
fn expand_appearance_reports_a_stroke_too_complex_to_outline() {
    let (mut s, id) = path_with_a_missing_brush();
    let before = s.doc().unwrap().doc.clone();

    let error = s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap_err();

    assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn expand_appearance_leaves_crop_marks_when_the_stroke_cannot_be_outlined() {
    let (mut s, id) = path_with_a_missing_brush();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "cropMarks", "params": {}})).unwrap();
    let before = s.doc().unwrap().doc.clone();

    let error = s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap_err();

    assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn expand_appearance_warns_when_a_stroke_fails_and_another_object_expands() {
    let (mut s, id) = path_with_a_missing_brush();
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [rect], "effect": "path.offsetPath", "params": {"offset": 10}, "item": null})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, rect]})).unwrap();
    let path_before = node(&s, id);
    let rect_before = node(&s, NodeId(rect));
    assert!(!rect_before.appearance.effects.is_empty());

    let out = s.execute("effect.expandAppearance", &json!({})).unwrap();

    assert_eq!(out["warning"], json!("Expand Appearance left some objects as they were because a stroke is too complex to outline"));
    assert_eq!(out["ids"], json!([rect]));
    assert_eq!(node(&s, id), path_before);
    assert_ne!(node(&s, NodeId(rect)), rect_before);
    assert!(node(&s, NodeId(rect)).appearance.effects.is_empty());
}

/// Expand with Stroke off fails with Expand Appearance's reason when that step is all there is to do.
#[test]
fn expand_with_stroke_off_reports_a_stroke_too_complex_to_outline() {
    let (mut s, id) = path_with_a_missing_brush();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "cropMarks", "params": {}})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();

    let error = s.execute("object.expand", &json!({"stroke": false})).unwrap_err();

    assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn expand_with_stroke_off_forwards_the_appearance_warning() {
    let (mut s, id) = path_with_a_missing_brush();
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [rect], "effect": "path.offsetPath", "params": {"offset": 10}, "item": null})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, rect]})).unwrap();
    let path_before = node(&s, id);

    let out = s.execute("object.expand", &json!({"stroke": false})).unwrap();

    assert_eq!(out["warning"], json!(super::STROKES_LEFT));
    assert_eq!(node(&s, id), path_before);
    assert!(node(&s, NodeId(rect)).appearance.effects.is_empty());
}

/// Expand warns about the object it left as it is when only a step after Expand Appearance, here
/// the live rectangle becoming a path, changes something.
#[test]
fn expand_with_stroke_off_warns_when_only_a_later_step_changes_art() {
    let (mut s, id) = path_with_a_missing_brush();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "cropMarks", "params": {}})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.edit("Give the rectangle a basic appearance", |d, _| {
        d.node_mut(NodeId(rect)).unwrap().appearance = Default::default();
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [id.0, rect]})).unwrap();
    let path_before = node(&s, id);
    assert!(matches!(node(&s, NodeId(rect)).kind, NodeKind::Path { live: Some(_), .. }));

    let out = s.execute("object.expand", &json!({"stroke": false})).unwrap();

    assert_eq!(out["warning"], json!(super::STROKES_LEFT));
    assert_eq!(node(&s, id), path_before);
    assert!(matches!(node(&s, NodeId(rect)).kind, NodeKind::Path { live: None, .. }));
}

#[test]
fn revolve_commands_keep_profile_live_edit_options_expand_and_undo() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":300})).unwrap();
    let r = s.execute("path.create", &json!({"d":"M 150 40 L 180 60 L 180 140 L 150 160"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let source = node(&s, id).path_data().unwrap().clone();
    s.execute("effect.apply", &json!({"effect":"threeD.revolve","ids":[id.0],"item":null})).unwrap();
    let before = effects_for_test(&s, id);
    assert_eq!(node(&s, id).path_data(), Some(&source));
    let doc = &s.doc().unwrap().doc;
    let restored = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(restored.node(id).unwrap().path_data(), Some(&source));
    assert_eq!(effects::revolve_art(restored.node(id).unwrap()).unwrap(), before);
    let pdf = s.execute("document.serialize", &json!({"format":"pdf"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().unwrap()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
    assert!(s.execute("effect.apply", &json!({"effect":"threeD.revolve","ids":[id.0],"item":null})).is_err());
    assert!(s.execute("effect.duplicate", &json!({"index":0,"ids":[id.0],"item":null})).is_err());
    s.execute("effect.setParams", &json!({"index":0,"params":{"angle":180,"offset":10},"ids":[id.0],"item":null})).unwrap();
    assert_ne!(effects_for_test(&s, id), before);
    assert!(s.execute("effect.setParams", &json!({"index":0,"params":{"edge":"invalid"},"ids":[id.0],"item":null})).is_err());
    s.execute("effect.expandAppearance", &json!({"ids":[id.0]})).unwrap();
    assert!(matches!(node(&s, id).kind, NodeKind::Group { .. }));
    assert!(!effects::has_revolve(&node(&s, id)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id).path_data(), Some(&source));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(effects_for_test(&s, id), before);
}

/// `effect.setParams` checks the values it is given for a 3D effect when the same edit hides it:
/// a bad value is refused and the document is left as it was, and good values are stored.
#[test]
fn hiding_a_3d_effect_still_checks_its_new_values() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let rect = |s: &mut Session, x: u32| {
        NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap())
    };
    let classic = rect(&mut s, 20);
    s.execute("effect.apply", &json!({"effect": effects::CLASSIC_EXTRUDE, "ids": [classic.0], "item": null})).unwrap();
    let extrude = rect(&mut s, 120);
    s.execute("effect.apply", &json!({"effect": effects::EXTRUDE, "ids": [extrude.0], "item": null})).unwrap();
    let profile = NodeId(s.execute("path.create", &json!({"d": "M 300 40 L 330 60 L 330 140 L 300 160"})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"effect": effects::REVOLVE, "ids": [profile.0], "item": null})).unwrap();
    for (id, params, why) in [
        (classic, json!({"depth": 2001}), "`depth` must be between 0 and 2000"),
        (classic, json!({"surface": "glossy"}), "`surface` must be one of"),
        (classic, json!({"bevel": "wavy"}), "bevel must be none or one of"),
        (extrude, json!({"lights": []}), "lights must contain one to ten lights"),
        (extrude, json!({"lightColor": "red"}), "lightColor must be an opaque RGB color"),
        (profile, json!({"edge": "top"}), "Revolve edge must be left or right"),
    ] {
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let p = json!({"ids": [id.0], "index": 0, "item": null, "params": params, "visible": false});
        let e = s.execute("effect.setParams", &p).unwrap_err().to_string();
        assert!(e.contains(why), "{params}: {e}");
        assert_eq!(s.doc().unwrap().doc, before, "{params}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{params}");
    }
    // A hidden switch of 3D type checks the values given with it for the new type.
    let before = s.doc().unwrap().doc.clone();
    let p = json!({"ids": [extrude.0], "index": 0, "item": null, "threeDType": "inflate", "params": {"lights": []}, "visible": false});
    let e = s.execute("effect.setParams", &p).unwrap_err().to_string();
    assert!(e.contains("lights must contain one to ten lights"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    // Hiding alone checks nothing.
    s.execute("effect.setParams", &json!({"ids": [extrude.0], "index": 0, "item": null, "visible": false})).unwrap();
    assert!(!node(&s, extrude).appearance.effects[0].visible);
    s.execute("effect.setParams", &json!({"ids": [classic.0], "index": 0, "item": null, "params": {"depth": 2000}, "visible": false})).unwrap();
    let e = &node(&s, classic).appearance.effects[0];
    assert_eq!((e.params["depth"].as_f64(), e.visible), (Some(2000.0), false));
    // A value the effect already holds is not checked again: a key it does not take, as a file
    // can carry, does not stop a hidden edit of another value.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(classic).unwrap().appearance.effects[0].params["extra"] = json!(1);
    s.execute("effect.setParams", &json!({"ids": [classic.0], "index": 0, "item": null, "params": {"depth": 10}, "visible": false})).unwrap();
    assert_eq!(node(&s, classic).appearance.effects[0].params["depth"].as_f64(), Some(10.0));
}

/// Extrude & Bevel, Inflate and Rotate: applied by command, saved and reopened, edited,
/// exported, expanded and undone; one 3D effect per object.
#[test]
fn solid_effects_apply_save_edit_export_expand_and_undo() {
    for effect in effects::SOLIDS {
        let (mut s, id) = session_with_rect();
        let source = node(&s, id).path_data().unwrap().clone();
        s.execute("effect.apply", &json!({"effect": effect, "ids": [id.0], "item": null})).unwrap();
        let art = effects::solid_art(&node(&s, id)).unwrap();
        assert_eq!(node(&s, id).path_data(), Some(&source), "{effect}: the source stays editable");
        let doc = &s.doc().unwrap().doc;
        let restored = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
        assert_eq!(effects::solid_art(restored.node(id).unwrap()).unwrap(), art, "{effect}: reopens the same");
        // One 3D effect per object, whichever kind.
        for other in ["threeD.revolve", "threeD.extrude", "threeD.rotate"] {
            assert!(s.execute("effect.apply", &json!({"effect": other, "ids": [id.0], "item": null})).is_err(), "{effect} + {other}");
        }
        s.execute("effect.setParams", &json!({"index": 0, "params": {"rotationY": 50, "rotationX": 10}, "ids": [id.0], "item": null})).unwrap();
        assert_ne!(effects::solid_art(&node(&s, id)).unwrap(), art, "{effect}: options change the art");
        assert!(s.execute("effect.setParams", &json!({"index": 0, "params": {"bevel": "nope"}, "ids": [id.0], "item": null})).is_err());
        let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
        let svg = svg["data"].as_str().or_else(|| svg["text"].as_str()).map(str::to_string).unwrap_or_else(|| svg.to_string());
        assert!(vectorcraft_testkit::svg_shapes(&svg) >= 2, "{effect}: exported as vector faces");
        s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
        assert!(matches!(node(&s, id).kind, NodeKind::Group { .. }), "{effect}");
        assert!(!effects::has_solid(&node(&s, id)));
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node(&s, id).appearance.effects.len(), 0, "{effect}: back to the plain rectangle");
    }
}

/// #4506: a 3D effect on a group builds a solid from each member, turned about one shared axis;
/// the members stay editable. A group holding a clipping group builds from the art it shows, and a
/// group holding what can't become a solid is refused.
#[test]
fn solid_effects_apply_to_a_group_and_its_members_stay_editable() {
    for effect in effects::SOLIDS {
        let (mut s, a) = session_with_rect();
        let b = s.execute("shape.ellipse", &json!({"x": 250, "y": 120, "width": 80, "height": 60})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [a.0, b]})).unwrap();
        let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("effect.apply", &json!({"effect": effect, "ids": [g.0], "item": null})).unwrap();
        let art = effects::solid_art(&node(&s, g)).unwrap_or_else(|| panic!("{effect}"));
        assert_eq!(node(&s, g).children().unwrap().len(), 2, "{effect}: the members stay as they were");
        // A member moved, the solid follows.
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        s.execute("object.move", &json!({"dx": -40, "dy": 0})).unwrap();
        assert_ne!(effects::solid_art(&node(&s, g)).unwrap(), art, "{effect}");
        let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
        let svg = svg["data"].as_str().or_else(|| svg["text"].as_str()).map(str::to_string).unwrap_or_else(|| svg.to_string());
        assert!(vectorcraft_testkit::svg_shapes(&svg) >= 4, "{effect}: both members exported as vector faces");
        s.execute("effect.expandAppearance", &json!({"ids": [g.0]})).unwrap();
        assert!(!effects::has_solid(&node(&s, g)), "{effect}: expanded");
    }
    // A clipping group in the group: each effect builds from the art it shows.
    for effect in effects::SOLIDS {
        let (mut s, _, g) = group_with_a_clipping_group();
        s.execute("effect.apply", &json!({"effect": effect, "ids": [g.0], "item": null})).unwrap_or_else(|e| panic!("{effect}: {e}"));
        let n = node(&s, g);
        assert_eq!(n.children().unwrap().len(), 2, "{effect}: the members stay as they were");
        let art = effects::solid_art_in(Some(&s.doc().unwrap().doc), &n);
        assert!(art.is_some_and(|a| a.visual_bounds().is_some()), "{effect}: draws its solid");
    }
    // An image in the group: refused, nothing changed.
    let (mut s, _, g) = group_with_an_image();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("effect.apply", &json!({"effect": "threeD.extrude", "ids": [g.0], "item": null})).unwrap_err().to_string();
    assert!(err.contains("Image Trace"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before, "nothing changed");
}

/// Extrude & Bevel is refused, and nothing changes, on a path whose fill's and strokes' solids each
/// fit but together pass the limit of their faces; with one stroke the effect applies.
#[test]
fn extrude_is_refused_when_its_solids_together_are_too_complex() {
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem};
    let (mut s, id) = session_with_rect();
    let points: Vec<craft_geom::Point> = (0..16_384)
        .map(|k| {
            let (sin, cos) = (k as f64 * std::f64::consts::TAU / 16_384.0).sin_cos();
            craft_geom::Point::new(20_000.0 + 10_000.0 * cos, 20_000.0 + 10_000.0 * sin)
        })
        .collect();
    let polygon = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
    let painted = |strokes: usize| {
        let mut items = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).items;
        let stroke = AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::WHITE), 20.0));
        items.extend(std::iter::repeat_n(stroke, strokes));
        items
    };
    let set = |s: &mut Session, strokes: usize| {
        let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Path { path, live, .. } = &mut n.kind else { panic!("a path") };
        *path = polygon.clone();
        *live = None;
        n.appearance.items = painted(strokes);
    };
    // The fill's solid and each stroke's fit on their own; sixty strokes' together do not.
    set(&mut s, 60);
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("effect.apply", &json!({"effect": "threeD.extrude", "ids": [id.0], "item": null})).unwrap_err().to_string();
    assert!(err.contains("The 3D surface is too complex; simplify the shape"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before, "nothing changed");
    set(&mut s, 1);
    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "ids": [id.0], "item": null})).unwrap();
    assert!(effects::solid_art(&node(&s, id)).is_some());
}

/// A group of a clipping group (a rectangle clipped by an ellipse) and a rectangle: the session,
/// the clipping group and the group.
fn group_with_a_clipping_group() -> (Session, NodeId, NodeId) {
    let (mut s, a) = session_with_rect();
    let b = s.execute("shape.ellipse", &json!({"x": 120, "y": 120, "width": 60, "height": 60})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a.0, b]})).unwrap();
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let c = s.execute("shape.rectangle", &json!({"x": 250, "y": 250, "width": 50, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [clip.0, c]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    (s, clip, g)
}

/// A group of a rectangle and an image: the session, the image and the group.
fn group_with_an_image() -> (Session, NodeId, NodeId) {
    let (mut s, a) = session_with_rect();
    let image = s
        .edit("Place", |d, _| {
            let id = d.alloc_id();
            let img = vectorcraft_doc::ImageObject {
                key: "k".into(),
                width: 4,
                height: 4,
                xf: craft_geom::Affine::translate((250.0, 250.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let (parent, index, _) = d.position(a).unwrap();
            d.insert(parent, index + 1, vectorcraft_doc::Node::new(id, NodeKind::Image(Box::new(img))))?;
            Ok(id)
        })
        .unwrap();
    s.execute("select.set", &json!({"ids": [a.0, image.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    (s, image, g)
}

/// #4715: type extrudes as its glyph outlines, painted with its characters' colour, and stays
/// type: editing its text reshapes the solid.
#[test]
fn type_extrudes_as_its_glyphs_and_stays_editable() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let t = s.execute("text.create", &json!({"x": 50, "y": 100, "text": "3D", "size": 72})).unwrap();
    let id = NodeId(t["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#cc2200"})).unwrap();
    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "ids": [id.0], "item": null})).unwrap();
    let n = node(&s, id);
    assert!(matches!(n.kind, NodeKind::Text(_)), "still type");
    let art = effects::solid_art(&n).expect("a solid of the glyphs");
    let mut faces = 0;
    let mut tinted = false;
    art.walk(&mut |c| {
        if c.path_data().is_some() {
            faces += 1;
            // Shaded from the characters' red: red stays the strongest channel.
            if let Some([r, g, b, _]) = c.appearance.fill_paint().color().map(|c| c.to_rgba8(1.0)) {
                tinted |= r > g && r > b;
            }
        }
    });
    assert!(faces > 2 && tinted, "{faces} faces, tinted {tinted}");
    s.execute("text.setText", &json!({"ids": [id.0], "text": "3DD"})).unwrap();
    assert_ne!(effects::solid_art(&node(&s, id)).unwrap(), art, "the solid follows the edited text");
}

/// #3617: Revolve takes live type and stays type, updating when the text changes, and saves,
/// exports, expands and undoes as one step.
#[test]
fn type_revolves_as_its_glyphs_and_stays_editable() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let t = s.execute("text.create", &json!({"x": 50, "y": 100, "text": "O", "size": 72})).unwrap();
    let id = NodeId(t["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#cc2200"})).unwrap();
    s.execute("effect.apply", &json!({"effect": "threeD.revolve", "ids": [id.0], "item": null, "params": {"segments": 16}})).unwrap();
    let n = node(&s, id);
    assert!(matches!(n.kind, NodeKind::Text(_)), "still type");
    let art = effects::revolve_art(&n).expect("a surface of the glyphs");
    let mut tinted = false;
    art.walk(&mut |c| {
        if let Some([r, g, b, _]) = c.appearance.fill_paint().color().map(|c| c.to_rgba8(1.0)) {
            tinted |= r > g && r > b;
        }
    });
    assert!(tinted, "shaded from the characters' red");
    let doc = &s.doc().unwrap().doc;
    let restored = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(effects::revolve_art(restored.node(id).unwrap()).unwrap(), art, "the same art after a save");
    let meshes = effects::three_d_meshes(&n).unwrap();
    assert_eq!(meshes.len(), 1, "one mesh of every contour of the type");
    s.execute("text.setText", &json!({"ids": [id.0], "text": "OO"})).unwrap();
    assert_ne!(effects::revolve_art(&node(&s, id)).unwrap(), art, "the surface follows the edited text");
    s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
    assert!(!effects::has_revolve(&node(&s, id)), "expanded");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(node(&s, id).kind, NodeKind::Text(_)));
    assert!(effects::has_revolve(&node(&s, id)));
    // Extrude & Bevel on type expands the same way.
    s.execute("effect.remove", &json!({"index": 0, "ids": [id.0], "item": null})).unwrap();
    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "ids": [id.0], "item": null})).unwrap();
    s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
    assert!(!effects::has_solid(&node(&s, id)), "expanded");
}

/// Revolve refuses type with no outlines, and a group with no visible shape, without adding an
/// effect. Extrude & Bevel gives the same reason for empty type.
#[test]
fn revolve_refuses_type_and_groups_without_a_shape() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    for text in ["", "   "] {
        let t = s.execute("text.create", &json!({"x": 50, "y": 100, "text": text, "size": 72})).unwrap();
        let id = NodeId(t["id"].as_u64().unwrap());
        for effect in ["threeD.revolve", "threeD.extrude"] {
            let err = s.execute("effect.apply", &json!({"effect": effect, "ids": [id.0], "item": null})).unwrap_err().to_string();
            assert!(err.contains("at least two anchors"), "{effect}, {text:?}: {err}");
            assert!(node(&s, id).appearance.effects.is_empty());
        }
    }
    let (mut s, a) = session_with_rect();
    let b = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    for member in [a.0, b] {
        s.execute("select.set", &json!({"ids": [member]})).unwrap();
        s.execute("object.hide", &json!({})).unwrap();
    }
    let err = s.execute("effect.apply", &json!({"effect": "threeD.revolve", "ids": [g.0], "item": null})).unwrap_err().to_string();
    assert!(err.contains("group holding a shape"), "{err}");
    assert!(node(&s, g).appearance.effects.is_empty());
}

/// A Revolve on one fill is checked in that fill's paint, and `effect.setParams` on it as well.
#[test]
fn revolve_on_a_fill_is_checked_in_that_fills_paint() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{AppearanceItem, FillLayer};
    let (mut s, id) = session_with_rect();
    // The paint copies of 100 faces reach the 256 MiB budget: 8 segments stay under, 64 pass it.
    let count = (256 << 20) / (4 * 100 * std::mem::size_of::<GradientStop>());
    let stops = (0..count).map(|i| GradientStop::new(i as f32 / count as f32, Color::rgb(1.0, 0.0, 0.0))).collect();
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    s.edit("fills", |d, _| {
        let n = d.node_mut(id).unwrap();
        n.appearance.items =
            vec![AppearanceItem::Fill(FillLayer::new(ramp)), AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))))];
        Ok(())
    })
    .unwrap();
    let err = s.execute("effect.apply", &json!({"effect": "threeD.revolve", "ids": [id.0], "item": 0})).unwrap_err().to_string();
    assert!(err.contains("simplify the gradient"), "{err}");
    assert!(node(&s, id).appearance.items[0].effects().is_empty());
    s.execute("effect.apply", &json!({"effect": "threeD.revolve", "ids": [id.0], "item": 0, "params": {"segments": 8}})).unwrap();
    let err = s.execute("effect.setParams", &json!({"index": 0, "ids": [id.0], "item": 0, "params": {"segments": 128}})).unwrap_err().to_string();
    assert!(err.contains("simplify the gradient"), "{err}");
}

/// A hidden Revolve still counts as the object's one Revolve: a second one is refused, and the
/// hidden one can be shown again over the geometry effects after it.
#[test]
fn a_second_revolve_is_refused_over_a_hidden_one() {
    let (mut s, id) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": "threeD.revolve", "ids": [id.0], "item": null})).unwrap();
    s.execute("effect.setParams", &json!({"index": 0, "ids": [id.0], "item": null, "visible": false})).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.roughen", "ids": [id.0], "item": null})).unwrap();
    let err = s.execute("effect.apply", &json!({"effect": "threeD.revolve", "ids": [id.0], "item": null})).unwrap_err().to_string();
    assert!(err.contains("one Revolve effect"), "{err}");
    let ids: Vec<_> = node(&s, id).appearance.effects.iter().map(|e| e.id.clone()).collect();
    assert_eq!(ids, ["threeD.revolve", "distort.roughen"]);
    s.execute("effect.setParams", &json!({"index": 0, "ids": [id.0], "item": null, "visible": true})).unwrap();
    assert!(node(&s, id).appearance.effects[0].visible);
}

/// Revolve on a group sweeps every member about one axis on the left edge of their bounds, keeps
/// each member's paint, follows an edited member, expands and undoes as one step.
#[test]
fn revolve_on_a_group_shares_one_axis_and_members_stay_editable() {
    let (mut s, a) = session_with_rect();
    s.execute("paint.setFill", &json!({"ids": [a.0], "color": "#cc2200"})).unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 250, "y": 100, "width": 50, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [b], "color": "#0022cc"})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"effect": "threeD.revolve", "ids": [g.0], "item": null, "params": {"segments": 16, "rotationX": 90}})).unwrap();
    assert_eq!(node(&s, g).children().unwrap().len(), 2, "the members stay as they were");
    let art = effects::revolve_art(&node(&s, g)).expect("a surface of the members");
    // The axis is the left edge of both members together (x = 100), so the right member's far
    // wall sweeps out to 200 pt from it on either side: x = 300 and x = -100.
    let bounds = art.visual_bounds().unwrap();
    assert!((bounds.x1 - 300.0).abs() < 2.0 && (bounds.x0 + 100.0).abs() < 2.0, "{bounds:?}");
    let (mut red, mut blue) = (false, false);
    art.walk(&mut |c| {
        if let Some([r, _, b, _]) = c.appearance.fill_paint().color().map(|c| c.to_rgba8(1.0)) {
            red |= r > b;
            blue |= b > r;
        }
    });
    assert!(red && blue, "each member keeps its own paint");
    assert_eq!(effects::three_d_meshes(&node(&s, g)).unwrap().len(), 2, "a mesh for each member");
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    let svg = svg["data"].as_str().or_else(|| svg["text"].as_str()).map(str::to_string).unwrap_or_else(|| svg.to_string());
    assert!(vectorcraft_testkit::svg_shapes(&svg) >= 4, "both members exported as vector faces");
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("object.move", &json!({"dx": -40, "dy": 0})).unwrap();
    assert_ne!(effects::revolve_art(&node(&s, g)).unwrap(), art, "a moved member reshapes the surface");
    s.execute("effect.expandAppearance", &json!({"ids": [g.0]})).unwrap();
    assert!(!effects::has_revolve(&node(&s, g)), "expanded");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(effects::has_revolve(&node(&s, g)));
}

/// A group holding what can't be swept is refused as a whole, and an image is named. A clipping
/// group, alone or in a group, sweeps the art it shows.
#[test]
fn revolve_refuses_a_group_with_a_member_it_can_not_sweep() {
    let (mut s, image, g) = group_with_an_image();
    let before = s.doc().unwrap().doc.clone();
    for target in [image, g] {
        let err = s.execute("effect.apply", &json!({"effect": "threeD.revolve", "ids": [target.0], "item": null})).unwrap_err().to_string();
        assert!(err.contains("Revolve") && err.contains("Image Trace"), "{err}");
        assert_eq!(s.doc().unwrap().doc, before, "nothing changed");
    }
    for clipping_group_itself in [true, false] {
        let (mut s, clip, g) = group_with_a_clipping_group();
        let target = if clipping_group_itself { clip } else { g };
        s.execute("effect.apply", &json!({"effect": "threeD.revolve", "ids": [target.0], "item": null}))
            .unwrap_or_else(|e| panic!("{clipping_group_itself}: {e}"));
        let art = effects::revolve_art_in(Some(&s.doc().unwrap().doc), &node(&s, target));
        assert!(art.is_some_and(|a| a.visual_bounds().is_some()), "{clipping_group_itself}: draws its surface");
    }
}

/// Scripts from before the Perspective angle give `perspective` as a 0–100 % strength: it is
/// stored as the angle that shows the same view, and a later angle replaces an earlier strength.
#[test]
fn an_earlier_perspective_strength_is_set_as_its_angle() {
    let (mut s, id) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": effects::EXTRUDE, "ids": [id.0], "item": null, "params": {"perspective": 60}})).unwrap();
    let params = |s: &Session| node(s, id).appearance.effects[0].params.clone();
    let angle_of = |pct: f64| effects::merged_params(effects::EXTRUDE, &json!({"perspective": pct}))["perspectiveAngle"].as_f64().unwrap();
    let angle = angle_of(60.0);
    assert!((angle - 30.12).abs() < 0.01, "{angle}");
    assert!(params(&s).get("perspective").is_none() && (params(&s)["perspectiveAngle"].as_f64().unwrap() - angle).abs() < 1e-12, "{}", params(&s));
    s.execute("effect.setParams", &json!({"index": 0, "params": {"perspective": 100}, "ids": [id.0], "item": null})).unwrap();
    assert!((params(&s)["perspectiveAngle"].as_f64().unwrap() - angle_of(100.0)).abs() < 1e-12);
    // A file of then: the strength stored; setting an angle replaces it.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.effects[0].params =
        json!({"depth": 50, "perspective": 60});
    s.execute("effect.setParams", &json!({"index": 0, "params": {"perspectiveAngle": 120}, "ids": [id.0], "item": null})).unwrap();
    assert_eq!(params(&s), json!({"depth": 50, "perspectiveAngle": 120}));
}

/// Scripts from before Rotation and Height give the light by `lightAzimuth` and
/// `lightElevation`: stored as the same light; a later Height keeps that light's Rotation.
#[test]
fn an_earlier_light_direction_is_set_as_rotation_and_height() {
    let (mut s, id) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": effects::ROTATE, "ids": [id.0], "item": null, "params": {"lightAzimuth": 180, "lightElevation": 0}}))
        .unwrap();
    let params = |s: &Session| node(s, id).appearance.effects[0].params.clone();
    // Straight from behind the object, level with it.
    assert!(params(&s).get("lightAzimuth").is_none() && params(&s).get("lightElevation").is_none(), "{}", params(&s));
    assert_eq!((params(&s)["lightHeight"].as_f64().unwrap().round(), &params(&s)["lightBehind"]), (90.0, &json!(true)));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.effects[0].params =
        json!({"lightAzimuth": 90, "lightElevation": 0});
    s.execute("effect.setParams", &json!({"index": 0, "params": {"lightHeight": 60}, "ids": [id.0], "item": null})).unwrap();
    assert_eq!(params(&s), json!({"lightRotation": 0.0, "lightHeight": 60, "lightBehind": false}));
}

/// Scripts from before Scribble's separate variations give one `variation`, which is stored as the
/// Path Overlap and Spacing variations. An angle is stored above -180° and up to 180°.
#[test]
fn scribble_stores_an_earlier_variation_as_two_and_its_angle_within_180() {
    let (mut s, id) = session_with_rect();
    let p = json!({"effect": "stylize.scribble", "ids": [id.0], "item": null, "params": {"angle": 270, "variation": 2}});
    s.execute("effect.apply", &p).unwrap();
    let params = |s: &Session| node(s, id).appearance.effects[0].params.clone();
    assert_eq!((params(&s)["angle"].as_f64(), params(&s).get("variation")), (Some(-90.0), None), "{}", params(&s));
    assert_eq!((&params(&s)["overlapVariation"], &params(&s)["spacingVariation"]), (&json!(2), &json!(2)));
    s.execute("effect.setParams", &json!({"index": 0, "params": {"angle": -200}, "ids": [id.0], "item": null})).unwrap();
    assert_eq!(params(&s)["angle"].as_f64(), Some(160.0));
    // A file of then stores its variation; setting one of the two keeps it for the other.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.effects[0].params = json!({"variation": 3});
    s.execute("effect.setParams", &json!({"index": 0, "params": {"spacingVariation": 1}, "ids": [id.0], "item": null})).unwrap();
    assert_eq!(params(&s), json!({"overlapVariation": 3, "spacingVariation": 1}));
}

fn effects_for_test(s: &Session, id: NodeId) -> vectorcraft_doc::Node {
    effects::revolve_art(&node(s, id)).unwrap()
}

#[test]
fn smooth_revolve_commands_validate_save_expand_and_undo() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":300})).unwrap();
    let r = s.execute("path.create", &json!({"d":"M150 40 C190 60 190 140 150 160"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"effect":"threeD.revolve","ids":[id.0],"item":null,"params":{"offset":20,"segments":16}})).unwrap();
    let initial = node(&s, id);
    let source = initial.path_data().unwrap().clone();
    assert!(!initial.appearance.effects[0].params.as_object().unwrap().contains_key("smoothShading"));
    assert!(initial.appearance.effects[0].params["cap"].as_bool().unwrap());
    let mut gradients = 0;
    effects_for_test(&s, id).walk(&mut |face| {
        gradients += face.appearance.items.iter().filter(|item| {
            matches!(item, vectorcraft_doc::AppearanceItem::Fill(fill) if matches!(fill.paint, vectorcraft_doc::color::Paint::Gradient(_)))
        }).count();
    });
    assert!(gradients > 0, "commands use smooth vector shading by default");
    s.execute("effect.setParams", &json!({"index":0,"ids":[id.0],"item":null,"params":{"lightAzimuth":30}})).unwrap();
    let smooth = node(&s, id);
    assert_eq!(smooth.path_data(), Some(&source));
    assert_ne!(effects_for_test(&s, id), effects::revolve_art(&initial).unwrap());
    let restored = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(effects::revolve_art(restored.node(id).unwrap()), Some(effects_for_test(&s, id)));
    s.execute("effect.expandAppearance", &json!({"ids":[id.0]})).unwrap();
    assert!(!effects::has_revolve(&node(&s, id)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id), smooth);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id), initial);
}

#[test]
fn revolve_caps_save_export_expand_and_undo_without_changing_the_source() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":300})).unwrap();
    let r = s.execute("path.create", &json!({"d":"M150 40 L150 160"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let source = node(&s, id).path_data().unwrap().clone();
    s.execute(
        "effect.apply",
        &json!({"effect":"threeD.revolve","ids":[id.0],"item":null,
        "params":{"offset":30,"rotationX":-35,"segments":16,"expandVisibleOnly":false,"cap":false}}),
    )
    .unwrap();
    let uncapped = node(&s, id);
    assert_eq!(uncapped.appearance.effects[0].params["cap"], json!(false));
    let count = |n: &vectorcraft_doc::Node| n.children().unwrap()[0].children().unwrap().len();
    let open_count = count(&effects_for_test(&s, id));
    s.execute("effect.setParams", &json!({"index":0,"ids":[id.0],"item":null,"params":{"cap":true}})).unwrap();
    let capped = node(&s, id);
    let art = effects_for_test(&s, id);
    assert_eq!(count(&art), open_count + 2, "each endpoint adds one continuous vector cap");
    assert_eq!(capped.path_data(), Some(&source));
    assert!(s.execute("effect.setParams", &json!({"index":0,"ids":[id.0],"item":null,"params":{"cap":"yes"}})).is_err());
    assert_eq!(node(&s, id), capped, "a bad boolean does not mutate the document");
    let restored = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(restored.node(id).unwrap().appearance.effects[0].params["cap"], json!(true));
    assert_eq!(effects::revolve_art(restored.node(id).unwrap()), Some(art.clone()));
    let pdf = s.execute("document.serialize", &json!({"format":"pdf"})).unwrap();
    assert!(vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().unwrap()).unwrap().starts_with(b"%PDF"));
    s.execute("effect.expandAppearance", &json!({"ids":[id.0]})).unwrap();
    assert_eq!(count(&node(&s, id)), count(&art));
    assert!(!effects::has_revolve(&node(&s, id)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id), capped);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id), uncapped);
}

#[test]
fn revolve_visibility_parameter_saves_expands_and_undoes_without_other_appearance_changes() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":300})).unwrap();
    let r = s.execute("path.create", &json!({"d":"M 150 40 L 180 60 L 180 140 L 150 160"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"effect":"threeD.revolve","ids":[id.0],"item":null})).unwrap();
    let live = node(&s, id);
    let restored = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(restored.node(id).unwrap().appearance.effects[0].params["expandVisibleOnly"], json!(true));
    let count = |n: &vectorcraft_doc::Node| n.children().unwrap()[0].children().unwrap().len();
    s.execute("effect.expandAppearance", &json!({"ids":[id.0]})).unwrap();
    let visible = count(&node(&s, id));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id), live);
    s.execute("effect.setParams", &json!({"index":0,"item":null,"ids":[id.0],"params":{"expandVisibleOnly":false}})).unwrap();
    s.execute("effect.expandAppearance", &json!({"ids":[id.0]})).unwrap();
    assert!(count(&node(&s, id)) > visible);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id).appearance.effects[0].params["expandVisibleOnly"], json!(false));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id), live);
    // The shared command still expands ordinary multiple-fill artwork as before.
    let r = s.execute("shape.rectangle", &json!({"x":10,"y":10,"width":20,"height":20})).unwrap();
    let ordinary = NodeId(r["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"effect":"distort.twist","ids":[ordinary.0],"params":{"angle":15}})).unwrap();
    s.execute("effect.expandAppearance", &json!({"ids":[ordinary.0]})).unwrap();
    assert!(node(&s, ordinary).appearance.effects.is_empty());
}

#[test]
fn apply_uses_catalog_defaults_and_undoes() {
    let (mut s, id) = session_with_rect();
    let r = s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": {"x": 3}})).unwrap();
    assert_eq!(r["index"], json!(0));
    let n = node(&s, id);
    assert_eq!(n.appearance.effects.len(), 1);
    assert_eq!(n.appearance.effects[0].params["x"], json!(3));
    assert_eq!(n.appearance.effects[0].params["opacity"], json!(75.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(node(&s, id).appearance.effects.is_empty());
    assert!(s.execute("effect.apply", &json!({"effect": "nope"})).is_err());
}

#[test]
fn warp_options_style_change_preserves_slot_and_visibility() {
    let (mut s, id) = session_with_rect();
    for effect in ["path.offsetPath", "warp.arc", "stylize.roundCorners"] {
        s.execute("effect.apply", &json!({"effect": effect, "item": 1})).unwrap();
    }
    s.execute("effect.setParams", &json!({"index": 1, "item": 1, "visible": false})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let result = s.execute("effect.setParams", &json!({"index": 1, "item": 1, "warpStyle": "flag", "params": {"bend": 25.0}}));
    assert!(result.is_ok(), "an applied warp can change style in place: {result:?}");
    let old = before.node(id).unwrap().appearance.effects_at(Some(1)).unwrap();
    let n = node(&s, id);
    let new = n.appearance.effects_at(Some(1)).unwrap();
    assert_eq!(new.len(), 3);
    assert_eq!(new[0], old[0]);
    assert_eq!(new[2], old[2]);
    assert_eq!(new[1].id, "warp.flag");
    assert_eq!(new[1].params["bend"], 25.0);
    assert!(!new[1].visible);
    assert!(n.appearance.effects.is_empty());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let after = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    assert!(!s.doc().unwrap().is_dirty());
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, after);
}

#[test]
fn warp_options_non_warp_target_rejection_is_atomic() {
    let (mut s, first) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": "warp.arc", "item": null})).unwrap();
    let second = s.execute("shape.rectangle", &json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "distort.twist", "item": null})).unwrap();
    s.execute("select.set", &json!({"ids": [first.0, second]})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let undo = s.doc().unwrap().history.undo.len();
    assert!(s.execute("effect.setParams", &json!({"index": 0, "item": null, "warpStyle": "flag"})).is_err());
    let state = s.doc().unwrap();
    assert_eq!(state.doc, before);
    assert_eq!(state.selection, selection);
    assert_eq!(state.history.undo.len(), undo);
    assert!(!state.is_dirty());
}

/// `effect.setParams` refuses a `visible` that is not true or false, when called and when a step
/// plays, and the effect, the document and the undo history stay as they were. `null` is refused
/// too when called; a step recorded with it leaves the visibility as it is.
#[test]
fn set_params_refuses_a_visible_that_is_not_true_or_false() {
    let (mut s, id) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": "distort.roughen", "item": null})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for visible in [json!(1), json!(0), json!("false"), json!([])] {
        let p = json!({"index": 0, "item": null, "visible": visible, "params": {"size": 9}});
        for replay in [false, true] {
            let r = if replay { s.replay("effect.setParams", &p) } else { s.execute("effect.setParams", &p) };
            let err = r.err().map(|e| e.to_string()).unwrap_or_default();
            assert!(err.contains("`visible` must be true or false"), "{visible} (replay {replay}): {err}");
            let state = s.doc().unwrap();
            assert_eq!(state.doc, before, "{visible} (replay {replay})");
            assert_eq!(state.history.undo.len(), undo, "{visible} (replay {replay})");
            assert!(!state.is_dirty());
        }
    }
    let null = json!({"index": 0, "item": null, "visible": null, "params": {"size": 9}});
    let err = s.execute("effect.setParams", &null).unwrap_err().to_string();
    assert!(err.contains("`visible` must be true or false"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
    s.replay("effect.setParams", &null).unwrap();
    let n = node(&s, id);
    assert!(n.appearance.effects[0].visible);
    assert_eq!(n.appearance.effects[0].params["size"], 9);
}

/// The effect `effect.setParams` checks the parameters against is the one it leaves: a Warp's new
/// style and a 3D effect's new type, and the effect as it is otherwise.
#[test]
fn set_params_checks_the_effect_it_leaves() {
    use super::edited_effect_id;
    assert_eq!(edited_effect_id("warp.arc", None, Some("flag")), "warp.flag");
    assert_eq!(edited_effect_id("warp.arc", None, None), "warp.arc");
    assert_eq!(edited_effect_id("distort.roughen", None, Some("flag")), "distort.roughen");
    assert_eq!(edited_effect_id("threeD.extrude", Some("threeD.revolve"), None), "threeD.revolve");
    assert_eq!(edited_effect_id("warp.arc", Some("threeD.revolve"), None), "warp.arc");
    let (mut s, _) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": "warp.arc", "item": null})).unwrap();
    let p = json!({"index": 0, "item": null, "warpStyle": "flag", "params": {"bend": 25}});
    assert_eq!(super::set_params_effects(&s, &p), ["warp.flag"]);
}

#[test]
fn list_remove_and_set_params() {
    let (mut s, id) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": "distort.twist"})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.outerGlow"})).unwrap();
    let l = s.execute("effect.list", &json!({})).unwrap();
    assert!(l["catalog"].as_array().unwrap().len() >= 34);
    assert_eq!(l["applied"][0]["effects"].as_array().unwrap().len(), 2);
    s.execute("effect.setParams", &json!({"index": 0, "params": {"angle": 45}, "visible": false})).unwrap();
    let e = &node(&s, id).appearance.effects[0];
    assert_eq!(e.params["angle"], json!(45));
    assert!(!e.visible);
    s.execute("effect.remove", &json!({"index": 0})).unwrap();
    let n = node(&s, id);
    assert_eq!(n.appearance.effects.len(), 1);
    assert_eq!(n.appearance.effects[0].id, "stylize.outerGlow");
    assert!(s.execute("effect.remove", &json!({"index": 5})).is_err());
}

#[test]
fn expand_appearance_bakes_geometry() {
    let (mut s, id) = session_with_rect();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("effect.apply", &json!({"effect": "path.offsetPath", "params": {"offset": 10}})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    // One fill: the path itself, reshaped.
    let n = node(&s, id);
    let b = n.geometric_bounds().unwrap();
    assert!((b.width() - 120.0).abs() < 0.1, "{b:?}");
    assert!(n.appearance.effects.is_empty());
    assert!(matches!(n.kind, NodeKind::Path { live: None, .. }));
    // Nothing left to expand.
    assert!(s.execute("effect.expandAppearance", &json!({})).is_err());
}

/// Type that is hidden or locked in a selected group stays so as the art Expand Appearance and
/// Expand make of it for an effect of its own or of the group.
#[test]
fn expanding_grouped_type_with_an_effect_keeps_it_hidden_or_locked() {
    let states = [(true, false), (false, false), (true, true), (false, true)];
    for (command, on_group) in
        [("effect.expandAppearance", false), ("object.expand", false), ("effect.expandAppearance", true), ("object.expand", true)]
    {
        let (mut s, _) = session_with_rect();
        let texts = states.map(|_| s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi", "size": 36})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": texts})).unwrap();
        let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        let reshaped = if on_group { vec![group.0] } else { texts.to_vec() };
        s.execute("effect.apply", &json!({"ids": reshaped, "effect": "path.offsetPath", "params": {"offset": 2}, "item": null})).unwrap();
        s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        for (id, (visible, locked)) in texts.iter().zip(states) {
            let n = d.node_mut(NodeId(*id)).unwrap();
            (n.visible, n.locked) = (visible, locked);
        }
        s.execute(command, &json!({})).unwrap();
        let group = node(&s, group);
        group.walk(&mut |c| {
            assert!(
                !matches!(c.kind, NodeKind::Text(_)) && c.appearance.effects.is_empty() && c.geometric_bounds().is_some(),
                "{command}, effect on the group {on_group}: all expand"
            );
        });
        let members = group.children().unwrap();
        assert_eq!(members.iter().map(|c| (c.visible, c.locked)).collect::<Vec<_>>(), states, "{command}, effect on the group {on_group}");
    }
}

/// A locked path in a selected group stays locked as the art Expand Appearance and Expand make of
/// its Transform copies, and the copies inside that art are unlocked, so unlocking the art unlocks
/// all of it.
#[test]
fn expanding_transform_copies_of_a_locked_path_locks_only_the_art() {
    let shadow = json!({"effect": "stylize.dropShadow", "params": {}});
    let copies = json!({"effect": "distort.transform", "params": {"moveH": 120, "copies": 2}});
    for command in ["effect.expandAppearance", "object.expand"] {
        for effects in [vec![copies.clone()], vec![shadow.clone(), copies.clone()]] {
            let (mut s, id) = session_with_rect();
            for e in &effects {
                s.execute("effect.apply", e).unwrap();
            }
            let other = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            s.execute("select.set", &json!({"ids": [id.0, other]})).unwrap();
            let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
            std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().locked = true;
            s.execute(command, &json!({})).unwrap();
            let art = node(&s, id);
            let label = format!("{command}, {} effects", effects.len());
            assert!(art.locked && art.appearance.effects.iter().all(|e| e.id != "distort.transform"), "{label}");
            let mut leaves = 0;
            for c in art.children().unwrap() {
                c.walk(&mut |c| {
                    leaves += usize::from(c.children().is_none());
                    assert!(!c.locked, "{label}: unlocking the art unlocks its copies");
                });
            }
            assert!(leaves >= 3, "{label}: {leaves} pieces");
            assert!(!node(&s, group).locked, "{label}");
        }
    }
}

/// A locked object in a selected group whose shadow becomes an image under its art stays locked as
/// the group of the image and the art, and the art in that group is unlocked.
#[test]
fn expanding_the_shadow_of_a_locked_object_locks_only_the_group() {
    // With a stroke the path becomes a group of its fill and stroke; without, one path.
    for stroked in [true, false] {
        let (mut s, id) = session_with_rect();
        if !stroked {
            s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        }
        s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": {}})).unwrap();
        let other = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id.0, other]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().locked = true;
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        let art = node(&s, id);
        assert!(art.locked && art.appearance.effects.is_empty(), "stroked {stroked}: {}", art.kind_label());
        let members = art.children().unwrap();
        assert!(members.iter().any(|c| matches!(c.kind, NodeKind::Image(_))), "stroked {stroked}: the shadow is an image");
        assert_eq!(members.len(), if stroked { 3 } else { 2 }, "stroked {stroked}");
        for c in members {
            c.walk(&mut |c| assert!(!c.locked, "stroked {stroked}: unlocking the group unlocks its art"));
        }
    }
}

/// Each copy is an object of its own (#5612).
#[test]
fn expand_transform_copies_makes_a_group_of_the_copies() {
    let (mut s, id) = session_with_rect();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 120, "copies": 1}})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let n = node(&s, id);
    assert!(matches!(n.kind, NodeKind::Group { .. }), "{}", n.kind_label());
    assert_eq!(n.children().map(|c| c.len()), Some(2));
    let b = n.geometric_bounds().unwrap();
    assert!((b.x1 - 320.0).abs() < 1e-6, "{b:?}");
}

#[test]
fn pathfinder_effect_on_loose_objects_groups_them_first() {
    let (mut s, a) = session_with_rect();
    let b = NodeId(s.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let r = s.execute("effect.apply", &json!({"effect": "pathfinder.add"})).unwrap();
    assert_eq!(r["grouped"], true);
    let g = NodeId(r["ids"][0].as_u64().unwrap());
    let gn = node(&s, g);
    assert_eq!(gn.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), [a, b], "stacking order kept");
    assert!(vectorcraft_render::effects::has_pathfinder(&gn));
    assert_eq!(s.doc().unwrap().selection.objects, [g]);
    // Live: one united shape, so expanding leaves a single path.
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    assert_eq!(node(&s, g).children().unwrap().len(), 1);
    // Grouping and applying are one undo step.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(g).is_none());
    assert!(d.node(a).is_some_and(|n| n.appearance.effects.is_empty()) && d.parent_of(a) == d.parent_of(b));
    // A selection holding a group applies to each object as before; so does a single object.
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let r = s.execute("effect.apply", &json!({"effect": "pathfinder.add"})).unwrap();
    assert!(r.get("grouped").is_none());
    assert_eq!(node(&s, a).appearance.effects.len(), 1);
}

#[test]
fn pathfinder_effect_on_a_group_with_type_cuts_the_glyphs_out() {
    let (mut s, a) = session_with_rect();
    let t = NodeId(s.execute("text.create", &json!({"x": 110, "y": 180, "text": "H", "size": 100})).unwrap()["id"].as_u64().unwrap());
    let glyphs = effects::outline_text(&node(&s, t)).unwrap();
    let b = glyphs.geometric_bounds().unwrap();
    assert!(b.x0 > 105.0 && b.y0 > 105.0 && b.x1 < 195.0 && b.y1 < 195.0, "the type lies inside the square: {b:?}");
    let area = |n: &vectorcraft_doc::Node| effects::member_shapes(None, n).iter().map(|(p, r)| craft_pathops::area(p, *r)).sum::<f64>();
    let glyph_area = area(&glyphs);
    s.execute("select.set", &json!({"ids": [a.0, t.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"effect": "pathfinder.subtract"})).unwrap();
    // Live: the renderer leaves the glyph's place in the square empty.
    let doc = s.doc().unwrap().doc.clone();
    let img = vectorcraft_render::Renderer::new().render(&doc, 400, 400, craft_geom::Affine::IDENTITY, &Default::default());
    let empty = (105..195).flat_map(|y| (105..195).map(move |x| (x, y))).filter(|&(x, y)| img.pixel(x, y)[3] == 0).count();
    assert!(empty as f64 > glyph_area / 2.0, "{empty} empty pixels for a glyph area of {glyph_area}");
    // Expanded: the group holds the square minus the glyph.
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let left = area(&node(&s, g));
    assert!((left - (10_000.0 - glyph_area)).abs() < 0.5, "{left} left of the square for a glyph area of {glyph_area}");
}

/// A Pathfinder effect on a group renders live and expands to its result.
#[test]
fn pathfinder_effect_on_a_group_renders_live_and_expands() {
    let (mut s, a) = session_with_rect();
    let b = s.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b["id"]]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"effect": "pathfinder.subtract"})).unwrap();
    // Live: the renderer shows only the back square minus the front one.
    let doc = s.doc().unwrap().doc.clone();
    let img = vectorcraft_render::Renderer::new().render(&doc, 400, 400, craft_geom::Affine::IDENTITY, &Default::default());
    assert!(img.pixel(125, 150)[3] > 0);
    assert_eq!(img.pixel(200, 150)[3], 0);
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let n = node(&s, g);
    assert!(n.appearance.effects.is_empty());
    let ch = n.children().unwrap();
    assert_eq!(ch.len(), 1);
    assert!((ch[0].geometric_bounds().unwrap().width() - 50.0).abs() < 1e-6);
}

/// A Pathfinder effect on an object that isn't a group draws nothing, and Expand Appearance keeps
/// it that way: the pieces of a path with a fill and a stroke, of its copies and of type are not
/// combined, and an open path keeps its arrowhead.
#[test]
fn expand_appearance_does_not_run_the_pathfinder_effect_of_a_single_object() {
    fn made(s: &mut Session, what: &str) -> serde_json::Value {
        if what == "type" {
            let t = s.execute("text.create", &json!({"x": 50, "y": 250, "text": "HO", "size": 150})).unwrap();
            s.execute("select.set", &json!({"ids": [t["id"]]})).unwrap();
            s.execute("text.setStyle", &json!({"stroke": "#ff0000", "strokeWidth": 6})).unwrap();
            return t["id"].clone();
        }
        let d = if what == "arrow" { "M50 200L250 200" } else { "M50 50L200 50L200 200L50 200Z" };
        let id = s.execute("path.create", &json!({"d": d})).unwrap()["id"].clone();
        if what == "arrow" {
            s.execute("paint.setFill", &json!({"none": true})).unwrap();
        } else {
            s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        }
        s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
        s.execute("stroke.set", &json!({"weight": 10, "endArrow": if what == "arrow" { json!("Arrow") } else { json!(null) }})).unwrap();
        id
    }
    let drawn = |s: &Session| {
        let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), ..Default::default() };
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 400, 400, craft_geom::Affine::IDENTITY, &opts)
    };
    let copies = json!({"effect": "distort.transform", "params": {"moveH": 80, "moveV": 60, "copies": 1}});
    let offset = json!({"effect": "path.offsetPath", "params": {"offset": 3}});
    for (what, first) in [("square", None), ("square", Some(&copies)), ("arrow", None), ("type", Some(&offset)), ("type", Some(&copies))] {
        for op in ["pathfinder.add", "pathfinder.subtract"] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            let id = made(&mut s, what);
            if let Some(fx) = first {
                s.execute("effect.apply", fx).unwrap();
            }
            let without = drawn(&s);
            s.execute("effect.apply", &json!({"effect": op, "ids": [id]})).unwrap();
            let live = drawn(&s);
            assert!(live.pixels == without.pixels, "{what}, {first:?}: {op} draws nothing");
            s.execute("effect.expandAppearance", &json!({})).unwrap();
            let expanded = drawn(&s);
            let inked = live.pixels.chunks(4).filter(|p| p[..3] != [255; 3]).count();
            let differ =
                live.pixels.chunks(4).zip(expanded.pixels.chunks(4)).filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 96)).count();
            assert!(inked > 1000, "{what}, {first:?}: {inked} pixels");
            assert!(differ * 50 < inked, "{what}, {first:?}, {op}: {differ} of {inked} pixels differ");
        }
    }
}

/// Expand Appearance on a Transform effect with copies gives each copy its own gradient.
#[test]
fn expand_appearance_gives_each_copy_of_a_transform_its_own_gradient() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    let (mut s, id) = session_with_rect();
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    s.edit("gradient", |d, _| {
        let n = d.node_mut(id).unwrap();
        n.appearance.set_fill(ramp);
        Ok(())
    })
    .unwrap();
    s.execute("effect.apply", &json!({"effect":"distort.transform","ids":[id.0],"item":null})).unwrap();
    s.execute("effect.setParams", &json!({"index":0,"params":{"moveH":150,"copies":2},"ids":[id.0],"item":null})).unwrap();
    s.execute("effect.expandAppearance", &json!({"ids":[id.0]})).unwrap();
    let mut boxes = vec![];
    node(&s, id).walk(&mut |n| {
        if matches!(n.kind, NodeKind::Path { .. }) && matches!(n.appearance.fill_paint(), Paint::Gradient(_)) {
            boxes.push(n.geometric_bounds().unwrap().width());
        }
    });
    assert_eq!(boxes, vec![100.0; 3], "three squares, each with its own gradient");
}

/// Expand Appearance on a solid-filled path whose Transform effect makes copies gives a group of
/// one path per copy, each with the path's fill, not one compound path (#5612); a second Transform
/// effect's copies of those copies nest, a group per copy of the first.
#[test]
fn expand_appearance_makes_each_copy_of_a_transform_an_object() {
    use vectorcraft_color::{Color, Paint};
    let fill = |n: &vectorcraft_doc::Node| n.appearance.fill_paint().color();
    let (mut s, id) = session_with_rect();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("effect.apply", &json!({"effect":"distort.transform","ids":[id.0],"item":null})).unwrap();
    s.execute("effect.setParams", &json!({"index":0,"params":{"moveH":150,"copies":2},"ids":[id.0],"item":null})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    s.execute("effect.expandAppearance", &json!({"ids":[id.0]})).unwrap();
    let n = node(&s, id);
    assert!(matches!(n.kind, NodeKind::Group { clip: false, .. }), "{}", n.kind_label());
    assert!(n.appearance.effects.is_empty());
    let copies = n.children().unwrap();
    assert_eq!(copies.len(), 3, "the path and its two copies");
    let xs: Vec<f64> = copies.iter().map(|c| c.geometric_bounds().unwrap().x0).collect();
    assert_eq!(xs, vec![400.0, 250.0, 100.0], "the original on top");
    for c in copies {
        assert!(matches!(c.kind, NodeKind::Path { .. }), "{}", c.kind_label());
        assert_eq!(fill(c), Some(Color::rgb(1.0, 0.0, 0.0)));
        assert!((c.geometric_bounds().unwrap().width() - 100.0).abs() < 1e-9);
    }
    let mut ids: Vec<NodeId> = vec![];
    n.walk(&mut |c| ids.push(c.id));
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 4, "the group and each copy have ids of their own");
    // Two Transform effects: three columns, each a group of the column's two copies.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(*s.doc().unwrap().doc, *before);
    s.execute("effect.apply", &json!({"effect":"distort.transform","ids":[id.0],"item":null})).unwrap();
    s.execute("effect.setParams", &json!({"index":1,"params":{"moveV":150,"copies":1},"ids":[id.0],"item":null})).unwrap();
    s.execute("effect.expandAppearance", &json!({"ids":[id.0]})).unwrap();
    let columns = node(&s, id).children().unwrap().to_vec();
    assert_eq!(columns.len(), 3);
    for (col, x) in columns.iter().zip([400.0, 250.0, 100.0]) {
        let cells = col.children().unwrap_or_else(|| panic!("a column is a group: {}", col.kind_label()));
        let ys: Vec<(f64, f64)> = cells.iter().map(|c| (c.geometric_bounds().unwrap().x0, c.geometric_bounds().unwrap().y0)).collect();
        assert_eq!(ys, vec![(x, 250.0), (x, 100.0)]);
        assert!(cells.iter().all(|c| matches!(c.appearance.fill_paint(), Paint::Solid { .. })));
    }
}

/// The object's own effect ids, in order.
fn object_effects(s: &Session, id: NodeId) -> Vec<String> {
    node(s, id).appearance.effects.iter().map(|e| e.id.clone()).collect()
}

/// A rectangle with Drop Shadow, Outer Glow and Twist on the object.
fn three_effects() -> (Session, NodeId) {
    let (mut s, id) = session_with_rect();
    for e in ["stylize.dropShadow", "stylize.outerGlow", "distort.twist"] {
        s.execute("effect.apply", &json!({"effect": e, "ids": [id.0], "item": null})).unwrap();
    }
    assert_eq!(object_effects(&s, id), ["stylize.dropShadow", "stylize.outerGlow", "distort.twist"]);
    (s, id)
}

/// `effect.remove` with `indices` removes several effects in one undo step.
#[test]
fn remove_takes_several_effects_in_one_undo_step() {
    let (mut s, id) = three_effects();
    s.execute("effect.remove", &json!({"indices": [2, 0], "ids": [id.0], "item": null})).unwrap();
    assert_eq!(object_effects(&s, id), ["stylize.outerGlow"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(object_effects(&s, id), ["stylize.dropShadow", "stylize.outerGlow", "distort.twist"]);
    // An index past the list fails and changes nothing; so does an empty list.
    for bad in [json!([0, 3]), json!([]), json!(["x"])] {
        assert!(s.execute("effect.remove", &json!({"indices": bad, "ids": [id.0], "item": null})).is_err(), "{bad}");
        assert_eq!(object_effects(&s, id).len(), 3, "{bad}");
    }
}

/// `effect.duplicate` with `indices` puts each copy right after its original.
#[test]
fn duplicate_takes_several_effects_each_copy_after_its_original() {
    let (mut s, id) = three_effects();
    s.execute("effect.duplicate", &json!({"indices": [0, 2], "ids": [id.0], "item": null})).unwrap();
    assert_eq!(object_effects(&s, id), ["stylize.dropShadow", "stylize.dropShadow", "stylize.outerGlow", "distort.twist", "distort.twist"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(object_effects(&s, id).len(), 3);
    assert!(s.execute("effect.duplicate", &json!({"indices": [1, 5], "ids": [id.0], "item": null})).is_err());
    assert_eq!(object_effects(&s, id).len(), 3);
}

/// `effect.move` with several `from` lands them together, in their order.
#[test]
fn move_takes_several_effects_that_land_together_in_order() {
    // [Shadow, Glow, Twist]: Shadow and Twist moved to the end of the list land as one block.
    let (mut s, id) = three_effects();
    let r = s.execute("effect.move", &json!({"from": [0, 2], "to": 1, "ids": [id.0], "fromItem": null})).unwrap();
    assert_eq!(object_effects(&s, id), ["stylize.outerGlow", "stylize.dropShadow", "distort.twist"]);
    assert_eq!(r["index"], json!(1), "where the first of them landed");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(object_effects(&s, id), ["stylize.dropShadow", "stylize.outerGlow", "distort.twist"]);
    // Into the stroke's list (item 1), copying: the object keeps its effects.
    s.execute("effect.move", &json!({"from": [1, 2], "to": 0, "fromItem": null, "toItem": 1, "copy": true, "ids": [id.0]})).unwrap();
    let n = node(&s, id);
    let on_stroke: Vec<_> = n.appearance.items[1].effects().iter().map(|e| e.id.clone()).collect();
    assert_eq!(on_stroke, ["stylize.outerGlow", "distort.twist"]);
    assert_eq!(object_effects(&s, id).len(), 3);
    // A bad index fails and changes nothing.
    let before = node(&s, id).appearance;
    assert!(s.execute("effect.move", &json!({"from": [0, 9], "to": 0, "fromItem": null, "ids": [id.0]})).is_err());
    assert_eq!(node(&s, id).appearance, before);
}

/// A 3D effect's shadow is set with `effect.setParams` in one undo step, saved in the native file,
/// drawn in exports and kept as a path by Expand Appearance; settings out of range are refused
/// without an undo step.
#[test]
fn a_3d_shadow_is_one_undo_step_saved_exported_and_expanded() {
    let (mut s, id) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": effects::EXTRUDE, "ids": [id.0], "item": null})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    for (params, why) in [
        (json!({"shadowBounds": 401}), "shadowBounds must be a number from 10 to 400"),
        (json!({"shadowPosition": "left"}), "shadowPosition must be behind or below"),
    ] {
        let before = s.doc().unwrap().doc.clone();
        let e = s.execute("effect.setParams", &json!({"ids": [id.0], "index": 0, "item": null, "params": params})).unwrap_err().to_string();
        assert!(e.contains(why), "{params}: {e}");
        assert_eq!(s.doc().unwrap().doc, before);
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    let params = json!({"shadow": true, "shadowPosition": "below", "shadowDistance": 20, "shadowBounds": 150});
    s.execute("effect.setParams", &json!({"ids": [id.0], "index": 0, "item": null, "params": params})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let art = effects::solid_art(&node(&s, id)).unwrap();
    let shadow = art.children().unwrap()[0].clone();
    assert!(matches!(shadow.kind, NodeKind::Path { .. }));
    // Saved and opened again, the effect keeps its shadow settings and draws the same shadow.
    let doc = &s.doc().unwrap().doc;
    let restored = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    let fx = &restored.node(id).unwrap().appearance.effects[0];
    for (key, value) in params.as_object().unwrap() {
        assert_eq!(fx.params.get(key), Some(value), "{key}");
    }
    assert_eq!(effects::solid_art(restored.node(id).unwrap()).unwrap(), art);
    // SVG export draws it: one more shape than without the shadow.
    let shapes = |s: &mut Session| {
        let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
        let svg = svg["data"].as_str().or_else(|| svg["text"].as_str()).map(str::to_string).unwrap_or_else(|| svg.to_string());
        vectorcraft_testkit::svg_shapes(&svg)
    };
    let with = shapes(&mut s);
    s.execute("edit.undo", &json!({})).unwrap();
    let without = shapes(&mut s);
    assert_eq!(with, without + 1);
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
    let mut shadows = 0;
    s.doc().unwrap().doc.walk(|n| {
        if n.path_data().is_some() && n.path_data() == shadow.path_data() && n.appearance.items == shadow.appearance.items {
            shadows += 1;
        }
    });
    assert_eq!(shadows, 1);
}

/// With the light's Softness, the 3D shadow is blurred: the canvas paints past the hard shadow's
/// edge, the object's bounds take the blur in, SVG export blurs it as it does a Gaussian Blur
/// effect, and Expand Appearance keeps it as an image with no live effect left.
#[test]
fn a_soft_3d_shadow_is_drawn_measured_exported_and_expanded_blurred() {
    let (mut s, id) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": effects::EXTRUDE, "ids": [id.0], "item": null})).unwrap();
    let set = |s: &mut Session, params: serde_json::Value| {
        s.execute("effect.setParams", &json!({"ids": [id.0], "index": 0, "item": null, "params": params})).unwrap();
    };
    let draw = |s: &Session| {
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 400, 400, craft_geom::Affine::IDENTITY, &Default::default()).pixels
    };
    let bounds = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        vectorcraft_render::effect_bounds(&doc.symbol_boxes(), doc.node(id).unwrap()).unwrap()
    };
    let blurs = |s: &mut Session| {
        let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
        let svg = svg["data"].as_str().or_else(|| svg["text"].as_str()).map(str::to_string).unwrap_or_else(|| svg.to_string());
        svg.matches("<feGaussianBlur").count()
    };
    let none = draw(&s);
    set(&mut s, json!({"shadow": true, "shadowDistance": 50}));
    let (hard, hard_bounds, hard_blurs) = (draw(&s), bounds(&s), blurs(&mut s));
    let undo = s.doc().unwrap().history.undo.len();
    set(&mut s, json!({"lightSoftness": 100}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let (soft, soft_bounds) = (draw(&s), bounds(&s));
    // Pixels the hard shadow leaves as they are, the soft one paints.
    let spread = none.chunks(4).zip(hard.chunks(4)).zip(soft.chunks(4)).filter(|((n, h), s)| n == h && n != s).count();
    assert!(spread > 100, "{spread}");
    assert!(soft_bounds.contains_rect(hard_bounds) && soft_bounds.area() > hard_bounds.area(), "{hard_bounds:?} {soft_bounds:?}");
    assert_eq!(blurs(&mut s), hard_blurs + 1, "SVG export blurs the shadow as a Gaussian Blur effect");
    s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
    let (mut live, mut pictures) = (0, 0);
    s.doc().unwrap().doc.walk(|n| {
        live += usize::from(!n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty()));
        pictures += usize::from(matches!(n.kind, NodeKind::Image(_)));
    });
    assert_eq!((live, pictures), (0, 1), "the blurred shadow expands to an image");
}

/// Radial Blur's Blur Center: stored as given, drawn about that point of the object's bounds, and
/// a value outside 0 to 1 (or not a number) is refused with nothing changed and no undo step.
#[test]
fn radial_blur_center_is_stored_drawn_and_checked() {
    let (mut s, id) = session_with_rect();
    let draw = |s: &Session| {
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 300, 300, craft_geom::Affine::IDENTITY, &Default::default()).pixels
    };
    s.execute("effect.apply", &json!({"effect": "blur.radial", "params": {"amount": 40}})).unwrap();
    assert_eq!(node(&s, id).appearance.effects[0].params["centerX"], json!(0.5), "the default center is stored");
    let middle = draw(&s);
    s.execute("effect.setParams", &json!({"index": 0, "params": {"centerX": 0.5, "centerY": 0.5}})).unwrap();
    assert_eq!(draw(&s), middle, "the default center draws as before");
    s.execute("effect.setParams", &json!({"index": 0, "params": {"centerX": 0, "centerY": 1}})).unwrap();
    let params = node(&s, id).appearance.effects[0].params.clone();
    assert_eq!((params["centerX"].clone(), params["centerY"].clone()), (json!(0), json!(1)));
    let corner = draw(&s);
    assert_ne!(corner, middle, "the blur turns about the bottom-left corner");
    let undo = s.doc().unwrap().history.undo.len();
    for (cmd, params) in [
        ("effect.setParams", json!({"index": 0, "params": {"centerX": 1.5}})),
        ("effect.setParams", json!({"index": 0, "params": {"centerY": -0.01}})),
        ("effect.setParams", json!({"index": 0, "params": {"centerX": "0.5"}})),
        ("effect.apply", json!({"effect": "blur.radial", "params": {"centerY": 2}})),
    ] {
        let e = s.execute(cmd, &params).unwrap_err().to_string();
        assert!(e.contains("must be a number"), "{cmd} {params}: {e}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{cmd} {params}");
        assert_eq!(node(&s, id).appearance.effects.len(), 1, "{cmd} {params}");
        assert_eq!(draw(&s), corner, "{cmd} {params}");
    }
    // A replayed journal is checked too: the refusal is the command's own.
    let e = s.replay("effect.setParams", &json!({"index": 0, "params": {"centerX": 7}})).unwrap_err().to_string();
    assert!(e.contains("`centerX` must be a number from 0 to 1"), "{e}");
    // Moving the object moves the blur with it.
    s.execute("object.move", &json!({"ids": [id.0], "dx": 40, "dy": 20})).unwrap();
    let moved = draw(&s);
    let at = |px: &[u8], x: usize, y: usize| px[(y * 300 + x) * 4..][..4].to_vec();
    for (x, y) in [(95, 150), (150, 205), (205, 95), (120, 120)] {
        assert_eq!(at(&moved, x + 40, y + 20), at(&corner, x, y), "({x}, {y})");
    }
}

/// A Rasterize with transparent room around the art, before another Rasterize, splits the stack,
/// and the part after the split paints around content the room spreads. The Blur Center still
/// lies in the object's own bounds, so the blur draws as it does without the room.
#[test]
fn radial_blur_center_stays_in_the_object_when_the_stack_splits() {
    let draw = |room: bool| {
        let (mut s, _) = session_with_rect();
        let mut stack = vec![("rasterize", json!({})), ("blur.radial", json!({"amount": 60, "centerX": 0, "centerY": 0}))];
        if room {
            stack.insert(0, ("rasterize", json!({"addAround": 40})));
        }
        for (effect, params) in stack {
            s.execute("effect.apply", &json!({"effect": effect, "params": params})).unwrap();
        }
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 300, 300, craft_geom::Affine::IDENTITY, &Default::default()).pixels
    };
    let (plain, split) = (draw(false), draw(true));
    let alpha = |px: &[u8]| px.iter().skip(3).step_by(4).map(|a| u64::from(*a)).sum::<u64>();
    assert!(alpha(&plain) > 0, "the blurred art draws");
    let differ = (0..300 * 300).filter(|i| plain[i * 4 + 3].abs_diff(split[i * 4 + 3]) > 8).count();
    assert!(differ < 50, "{differ} pixels' coverage moved with the room around the art");
}

/// The raster budget charges each image its pixels before it is made: an image past what is left
/// is refused and counted, and the object keeps its blur.
#[test]
fn an_image_past_the_pixels_left_stays_unmade() {
    let (mut s, id) = session_with_rect();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "blur.gaussian", "params": {"radius": 3}})).unwrap();
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let n = d.node(id).cloned().unwrap();
    let pixels = super::rasterfx::raster_pixels(&d, &n, false, true);
    assert!(pixels > 10_000, "a 100 pt square at 72 ppi: {pixels}");

    let mut budget = super::RasterBudget { images: 10, pixels: pixels - 1, ..super::RasterBudget::new() };
    let rows = n.appearance.items.len();
    assert!(super::raster_image(&mut d, &n, rows, &mut budget).is_err());
    assert_eq!((budget.images, budget.pixels, budget.left), (10, pixels - 1, 1), "nothing is taken");

    let mut budget = super::RasterBudget { images: 10, pixels, ..super::RasterBudget::new() };
    let (image, _) = super::raster_image(&mut d, &n, rows, &mut budget).unwrap().expect("the image is made");
    let NodeKind::Image(img) = &image.kind else { panic!("not an image") };
    assert_eq!(u64::from(img.width) * u64::from(img.height), pixels, "the charge is the image's size");
    assert_eq!((budget.images, budget.pixels, budget.left), (9, 0, 0));

    let mut budget = super::RasterBudget { images: 0, pixels, ..super::RasterBudget::new() };
    assert!(super::raster_image(&mut d, &n, rows, &mut budget).is_err(), "no image is left");
}

/// An object whose upper fill casts a shadow on the fill under it stays as it is when the raster
/// budget has no image left for that shadow: the document holds no image its expansion made, the
/// budget gets its charge back, and one object is counted.
#[test]
fn an_upper_fills_shadow_past_the_budget_leaves_the_object() {
    let (mut s, id) = session_with_rect();
    let shadow = json!({"x": 5, "y": 5, "blur": 2});
    s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
    let top = s.doc().unwrap().doc.node(id).unwrap().appearance.items.len() - 1;
    for item in [json!(top), json!(null)] {
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": shadow, "item": item})).unwrap();
    }
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let n = d.node(id).cloned().unwrap();
    let images = d.images.len();
    let mut budget = super::RasterBudget { images: 1, pixels: super::MAX_RASTER_PIXELS, ..super::RasterBudget::new() };
    let mut out = vec![];
    assert!(super::expanded_node(&mut d, n.clone(), &[], &mut Default::default(), &mut out, &mut budget).is_none());
    assert_eq!((budget.images, budget.pixels, budget.left), (1, super::MAX_RASTER_PIXELS, 1));
    assert_eq!(d.images.len(), images);
    assert!(out.is_empty());

    let mut budget = super::RasterBudget { images: 2, pixels: super::MAX_RASTER_PIXELS, ..super::RasterBudget::new() };
    let m = super::expanded_node(&mut d, n, &[], &mut Default::default(), &mut out, &mut budget).expect("the object expands");
    assert_eq!((budget.images, budget.left, d.images.len()), (0, 0, images + 2));
    assert!(super::rasterfx::raster_fx(&m).is_empty());
    assert_eq!(out, [(id, 0)]);
}

/// A group whose fill casts a shadow on its members stays as it is when the raster budget has no
/// image left for that shadow, and the members' own expansions keep their budget.
#[test]
fn a_group_fills_shadow_past_the_budget_leaves_the_group() {
    let (mut s, id) = session_with_rect();
    let g = NodeId(s.execute("object.group", &json!({"ids": [id.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("appearance.addFill", &json!({"ids": [g.0]})).unwrap();
    s.execute("effect.apply", &json!({"ids": [g.0], "effect": "stylize.dropShadow", "params": {"x": 5, "y": 5}, "item": 0})).unwrap();
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let n = d.node(g).cloned().unwrap();
    assert!(!super::rasterfx::raster_fx(&n).is_empty(), "the group's fill has the shadow");
    let images = d.images.len();
    let mut out = vec![];
    let mut budget = super::RasterBudget { images: 0, pixels: super::MAX_RASTER_PIXELS, ..super::RasterBudget::new() };
    assert!(super::expanded_node(&mut d, n.clone(), &[], &mut Default::default(), &mut out, &mut budget).is_none());
    assert_eq!((budget.images, budget.left, d.images.len(), out.len()), (0, 1, images, 0));

    let mut budget = super::RasterBudget { images: 1, pixels: super::MAX_RASTER_PIXELS, ..super::RasterBudget::new() };
    assert!(super::expanded_node(&mut d, n, &[], &mut Default::default(), &mut out, &mut budget).is_some());
    assert_eq!((budget.images, budget.left, d.images.len()), (0, 0, images + 1));
    assert_eq!(out, [(g, 0)]);
}

/// An object whose images keep its spot inks takes every image and its pixels from the raster
/// budget: the process colors', each ink's and the opacity mask's, or only the ink's of art in one
/// solid ink.
#[test]
fn the_images_of_spot_inks_count_toward_the_raster_budget() {
    let (mut s, id) = session_with_rect();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "blur.gaussian", "params": {"radius": 3}})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [id.0]})).unwrap();
    for (tint, made) in [(40, 3), (100, 1)] {
        s.execute("paint.setFill", &json!({"swatch": "Ink", "tint": tint, "ids": [id.0]})).unwrap();
        let mut d = s.doc().unwrap().doc.as_ref().clone();
        let n = d.node(id).cloned().unwrap();
        let pixels = super::rasterfx::raster_pixels(&d, &n, false, true);

        let mut budget = super::RasterBudget { images: 2, pixels: pixels * 10, ..super::RasterBudget::new() };
        assert!(super::raster_image(&mut d, &n, n.appearance.items.len(), &mut budget).is_err(), "{tint}%: three images may be needed");
        let mut budget = super::RasterBudget { images: 10, pixels: pixels * 3 - 1, ..super::RasterBudget::new() };
        assert!(super::raster_image(&mut d, &n, n.appearance.items.len(), &mut budget).is_err(), "{tint}%: and their pixels");

        let mut budget = super::RasterBudget { images: 10, pixels: pixels * 10, ..super::RasterBudget::new() };
        let before = d.images.len();
        assert!(super::raster_image(&mut d, &n, n.appearance.items.len(), &mut budget).unwrap().is_some());
        assert_eq!((d.images.len() - before, budget.images, budget.pixels), (made, 10 - made as u32, pixels * (10 - made as u64)), "{tint}%");
    }
}

/// A group whose Transform effect's copies each carry the drop shadow listed before it, with a
/// symbol instance whose random Transform effect takes its seed from the instance's id, stays as it
/// is when the raster budget has no image left for a copy's shadow, with none left or with one for
/// the first copy's: the copies keep the ids their random moves are drawn with, the group draws as
/// before, and the document holds no image the first copy's expansion made, nor the budget its
/// charge.
#[test]
fn copies_the_raster_budget_leaves_keep_their_random_moves() {
    let (mut s, id) = session_with_rect();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let id = NodeId(s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].as_u64().unwrap());
    let random = json!({"moveH": 40, "moveV": 40, "random": true});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": random})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    s.execute("effect.apply", &json!({"ids": [g.0], "effect": "stylize.dropShadow", "params": shadow})).unwrap();
    s.execute("effect.apply", &json!({"ids": [g.0], "effect": "distort.transform", "params": {"moveV": 150, "copies": 1}})).unwrap();
    let draw = |d: &vectorcraft_doc::Document| {
        vectorcraft_render::Renderer::new().render(d, 400, 400, craft_geom::Affine::IDENTITY, &Default::default()).pixels
    };
    for images in [0, 1] {
        let mut d = s.doc().unwrap().doc.as_ref().clone();
        let before = d.node(g).cloned().unwrap();
        assert!(effects::outer_effects(&before).len() < before.appearance.effects.len(), "each copy carries the shadow");
        let (drawn, keys) = (draw(&d), d.images.keys().cloned().collect::<Vec<_>>());

        let mut budget = super::RasterBudget { images, pixels: u64::MAX, ..super::RasterBudget::new() };
        let mut out = vec![];
        super::expand_node(&mut d, g, &[], &mut out, &mut budget);
        assert!(budget.left > 0, "{images}: a copy's shadow is left");
        assert!(out.is_empty(), "{images}: nothing expands: {out:?}");
        assert_eq!(d.node(g), Some(&before), "{images}: the group stays as it is");
        assert!(draw(&d) == drawn, "{images}: the group draws as before");
        assert_eq!(d.images.keys().cloned().collect::<Vec<_>>(), keys, "{images}: no image is added");
        assert_eq!((budget.images, budget.pixels), (images, u64::MAX), "{images}: the budget gets back what the copies took");
    }
}

/// A group whose Transform effect copies its symbol instance, which has a drop shadow and a random
/// Transform effect that takes its seed from the instance's id: each copy's instance has that id.
/// When the raster budget has no image left for a copy's shadow, with none left or with one for the
/// first copy's, the group stays as it is: the copies keep the ids their random moves are drawn
/// with, the group draws as before, and the document holds no image the first copy's expansion
/// made, nor the budget its charge. With the whole budget, the group expands and each object gets
/// an id of its own.
#[test]
fn a_member_the_raster_budget_leaves_keeps_its_random_move() {
    let (mut s, id) = session_with_rect();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let id = NodeId(s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].as_u64().unwrap());
    let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": shadow})).unwrap();
    let random = json!({"moveH": 40, "moveV": 40, "random": true});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": random})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids": [g.0], "effect": "distort.transform", "params": {"moveV": 150, "copies": 1}})).unwrap();
    let draw = |d: &vectorcraft_doc::Document| {
        vectorcraft_render::Renderer::new().render(d, 400, 400, craft_geom::Affine::IDENTITY, &Default::default()).pixels
    };
    for images in [0, 1, 1_024] {
        let mut d = s.doc().unwrap().doc.as_ref().clone();
        let before = d.node(g).cloned().unwrap();
        assert!(effects::outer_effects(&before).len() == before.appearance.effects.len(), "the copies carry no shadow of the group's");
        let art = effects::evaluate_container(Some(&d), &before).unwrap();
        let mut instances = 0;
        art.walk(&mut |n| instances += usize::from(n.id == id && super::has_seeded(n)));
        assert!(instances >= 2, "{images}: each copy's instance has the id and its random effect: {instances}");
        let (drawn, keys) = (draw(&d), d.images.keys().cloned().collect::<Vec<_>>());

        let mut budget = super::RasterBudget { images, pixels: u64::MAX, ..super::RasterBudget::new() };
        let mut out = vec![];
        super::expand_node(&mut d, g, &[], &mut out, &mut budget);
        if images < 2 {
            assert!(budget.left > 0, "{images}: a shadow is left");
            assert!(out.is_empty(), "{images}: nothing expands: {out:?}");
            assert_eq!(d.node(g), Some(&before), "{images}: the group stays as it is");
            assert!(draw(&d) == drawn, "{images}: the group draws as before");
            assert_eq!(d.images.keys().cloned().collect::<Vec<_>>(), keys, "{images}: no image is added");
            assert_eq!((budget.images, budget.pixels), (images, u64::MAX), "{images}: the budget gets back what the copies took");
        } else {
            assert_eq!(budget.left, 0, "no shadow is left");
            assert!(!out.is_empty(), "the group expands");
            let (mut ids, mut count, mut seeded) = (std::collections::HashSet::new(), 0, false);
            d.node(g).unwrap().walk(&mut |n| {
                ids.insert(n.id);
                count += 1;
                seeded |= super::has_seeded(n);
            });
            assert_eq!(ids.len(), count, "each object has an id of its own");
            assert!(!seeded, "no random Transform effect is left");
        }
    }
}

/// An object with Crop Marks, a drop shadow and a random Transform effect that takes its seed from
/// the object's id stays as it is when the raster budget has no image left for its shadow: the
/// object keeps its id and its random move, and draws as before.
#[test]
fn crop_marks_the_raster_budget_leaves_keep_their_random_move() {
    let (mut s, id) = session_with_rect();
    let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": shadow})).unwrap();
    let random = json!({"moveH": 40, "moveV": 40, "random": true});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": random})).unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "cropMarks", "params": {}})).unwrap();
    let draw = |d: &vectorcraft_doc::Document| {
        vectorcraft_render::Renderer::new().render(d, 400, 400, craft_geom::Affine::IDENTITY, &Default::default()).pixels
    };
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let before = d.node(id).cloned().unwrap();
    assert!(effects::crop_marks_art(&before).is_some(), "the object has crop marks");
    let (drawn, keys) = (draw(&d), d.images.keys().cloned().collect::<Vec<_>>());

    let mut budget = super::RasterBudget { images: 0, pixels: u64::MAX, ..super::RasterBudget::new() };
    let mut out = vec![];
    super::expand_node(&mut d, id, &[], &mut out, &mut budget);
    assert!(budget.left > 0, "the shadow is left");
    assert!(out.is_empty(), "nothing expands: {out:?}");
    assert_eq!(d.node(id), Some(&before), "the object stays as it is");
    assert!(draw(&d) == drawn, "the object draws as before");
    assert_eq!(d.images.keys().cloned().collect::<Vec<_>>(), keys, "no image is added");
    assert_eq!((budget.images, budget.pixels), (0, u64::MAX), "the budget is as it was");
}

/// Both expansion and rasterizing a container must detect plug-in effects on drawable frames.
#[test]
fn type_path_review_safe_mode_preflight_checks_frame_effects() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let result = s.execute("text.create", &json!({"text": "Hi", "x": 20, "y": 20, "area": {"width": 100, "height": 80}})).unwrap();
    let id = NodeId(result["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    for on_row in [false, true] {
        let mut n = d.node(id).unwrap().clone();
        let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
        let mut ap =
            vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let effect = vectorcraft_doc::Effect { id: "plugin.test.frame".into(), params: json!({}), visible: true };
        if on_row {
            ap.items[0].effects_mut().push(effect);
        } else {
            ap.effects.push(effect);
        }
        t.type_path_paint = Some(Box::new(ap));
        assert!(super::holds_plugin_effect(d, &n, false, &mut Default::default(), &Default::default()));
        assert!(super::draws_plugin_effect(d, &n, &mut Default::default()));
        let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
        let ap = t.type_path_paint.as_mut().unwrap();
        if on_row {
            ap.items[0].effects_mut()[0].visible = false;
        } else {
            ap.effects[0].visible = false;
        }
        assert!(!super::holds_plugin_effect(d, &n, false, &mut Default::default(), &Default::default()));
        assert!(!super::draws_plugin_effect(d, &n, &mut Default::default()));
    }
}

/// The check for plug-in effects looks at the paths in a clipping path that expands, and not at a
/// path that is one by itself, whose effects Expand Appearance keeps.
#[test]
fn safe_mode_preflight_checks_the_paths_of_a_clipping_group() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Effect, Node};
    let shape = || craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
    let mut path = Node::path(NodeId(101), shape(), Appearance::default());
    path.set_clipping_path(true);
    path.appearance.effects.push(Effect { id: "plugin.test.clip".into(), params: json!({}), visible: true });
    let art = Arc::new(Node::path(NodeId(102), shape(), Appearance::default_art()));
    let clipped_by = |mask: Node| Node::new(NodeId(104), NodeKind::Group { children: vec![Arc::new(mask), art.clone()], clip: true });
    let d = Document::new(100.0, 100.0);
    let holds = |n: &Node| super::holds_plugin_effect(&d, n, false, &mut Default::default(), &Default::default());
    assert!(!holds(&clipped_by(path.clone())));
    assert!(holds(&clipped_by(Node::group(NodeId(103), vec![Arc::new(path.clone())]))));

    let target_holds = |mask: Node| {
        let (id, mut d) = (mask.id, Document::new(100.0, 100.0));
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(clipped_by(mask)));
        super::target_holds_plugin_effect(&d, id, &mut Default::default(), &Default::default())
    };

    // Hidden paint can reshape a clipping region, but hidden effects cannot.
    for fill in [true, false] {
        let mut hidden_paint = Node::path(NodeId(103), shape(), Appearance::default_art());
        hidden_paint.appearance.items.retain(|i| i.is_fill() == fill);
        let item = &mut hidden_paint.appearance.items[0];
        match item {
            vectorcraft_doc::appearance::AppearanceItem::Fill(f) => f.visible = false,
            vectorcraft_doc::appearance::AppearanceItem::Stroke(s) => s.visible = false,
        }
        item.effects_mut().extend(path.appearance.effects.clone());
        assert!(!holds(&hidden_paint));
        assert!(target_holds(hidden_paint.clone()));
        assert!(holds(&clipped_by(hidden_paint.clone())));
        // The fills and strokes of a compound path's members do not shape the region.
        let member = Arc::new(hidden_paint.clone());
        assert!(!target_holds(Node::new(NodeId(107), NodeKind::Compound { children: vec![member], rule: Default::default() })));
        hidden_paint.appearance.items[0].effects_mut()[0].visible = false;
        assert!(!target_holds(hidden_paint));
    }

    // A clip group that clips another, or a group around it that does, targeted on its own: the
    // effect of its clipping path counts, and that of the art it clips only when an effect of
    // either group reshapes that art as well.
    let mask = |effect: &str, clip: &Node, art: &Node| {
        let with_effect = |mut n: Node| {
            n.appearance.effects.push(Effect { id: effect.into(), params: json!({}), visible: true });
            n
        };
        let inner = Node::new(NodeId(103), NodeKind::Group { children: vec![Arc::new(clip.clone()), Arc::new(art.clone())], clip: true });
        let alone = target_holds(with_effect(inner.clone()));
        assert_eq!(target_holds(with_effect(Node::group(NodeId(106), vec![Arc::new(inner)]))), alone, "{effect}: in a group");
        alone
    };
    let mut plain = path.clone();
    plain.appearance.effects.clear();
    let mut affected = plain.clone();
    (affected.id, plain.id) = (NodeId(105), NodeId(105));
    affected.appearance.effects = path.appearance.effects.clone();
    assert!(mask("stylize.dropShadow", &path, &plain));
    plain.id = NodeId(101);
    assert!(!mask("stylize.dropShadow", &plain, &affected));
    assert!(mask("path.offsetPath", &plain, &affected));

    let mut hidden = Node::path(NodeId(105), shape(), Appearance::default_art());
    hidden.visible = false;
    hidden.appearance.effects = path.appearance.effects.clone();
    let visible = Node::path(NodeId(101), shape(), Appearance::default_art());
    let mut pieces = Node::group(NodeId(103), vec![Arc::new(visible), Arc::new(hidden)]);
    pieces.extras_mut().clip_pieces = true;
    assert!(effects::clip_paints(&pieces));
    assert!(target_holds(pieces.clone()));
    let mut d = Document::new(100.0, 100.0);
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(clipped_by(pieces.clone())));
    assert!(super::expandable_at(&d, NodeId(101), &[]));
    assert!(super::target_holds_plugin_effect(&d, NodeId(101), &mut Default::default(), &Default::default()));

    pieces.extras_mut().clip_pieces = false;
    pieces.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
    assert!(!effects::clip_paints(&pieces));
    assert!(super::clip_expandable(&pieces, &|_| false));
    assert!(!target_holds(pieces));
}

/// An enclosing geometry effect, Pathfinder effect or compound shape bakes the contributing sources
/// of a live clipping object. The last two also take the art that a nested clip group clips.
#[test]
fn safe_mode_preflight_checks_live_sources_in_an_overlap_mask() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Effect, Node};
    let shape = || craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
    let mut source = Node::path(NodeId(101), shape(), Appearance::default_art());
    source.appearance.effects.push(Effect { id: "plugin.test.clip".into(), params: json!({}), visible: true });
    let other = Arc::new(Node::path(NodeId(102), shape(), Appearance::default_art()));
    let mut blend = Node::new(NodeId(103), NodeKind::Blend { children: vec![Arc::new(source.clone()), other], spec: Box::default() });
    let geometry = Effect { id: "path.offsetPath".into(), params: json!({}), visible: true };
    let d = Document::new(100.0, 100.0);
    let holds = |n: &Node| super::clip_holds_plugin_effect(&d, n, &mut Default::default(), &Default::default());
    let overlap = |blend: &Node| {
        let nested = Node::group(NodeId(104), vec![Arc::new(blend.clone())]);
        let member = Arc::new(Node::path(NodeId(107), shape(), Appearance::default_art()));
        let mut mask = Node::group(NodeId(105), vec![Arc::new(nested), member]);
        mask.extras_mut().clip_intersect = true;
        mask
    };

    let mut mask = overlap(&blend);
    assert!(!holds(&mask));
    mask.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
    assert!(!holds(&mask));
    mask.appearance.effects.push(geometry.clone());
    assert!(holds(&mask));
    mask.appearance.effects[1].visible = false;
    assert!(!holds(&mask));

    // The effect can also be on a clip group whose clipping path is the overlap.
    let art = Arc::new(Node::path(NodeId(108), shape(), Appearance::default_art()));
    let mut outer = Node::new(NodeId(106), NodeKind::Group { children: vec![Arc::new(overlap(&blend)), art], clip: true });
    outer.appearance.effects.push(geometry.clone());
    assert!(holds(&outer));

    // A Pathfinder effect and a compound shape bake what their visible operands draw.
    let clipped = |art: &Node| {
        let clip = Arc::new(Node::path(NodeId(109), shape(), Appearance::default()));
        Node::new(NodeId(110), NodeKind::Group { children: vec![clip, Arc::new(art.clone())], clip: true })
    };
    let subtract = Effect { id: "pathfinder.subtract".into(), params: json!({}), visible: true };
    for compound in [false, true] {
        let operation = |operand: &Node| {
            let member = Arc::new(Node::path(NodeId(107), shape(), Appearance::default_art()));
            let mut n = Node::group(NodeId(105), vec![Arc::new(operand.clone()), member]);
            if compound {
                n.extras_mut().compound_shape = true;
            } else {
                n.appearance.effects.push(subtract.clone());
            }
            n
        };
        assert!(holds(&operation(&blend)), "compound shape {compound}: a blend");
        assert!(holds(&operation(&clipped(&source))), "compound shape {compound}: clipped art");
        assert!(holds(&operation(&clipped(&blend))), "compound shape {compound}: a clipped blend");
        let mut hidden = blend.clone();
        hidden.visible = false;
        assert!(!holds(&operation(&hidden)), "compound shape {compound}: a hidden blend");
        assert!(!holds(&operation(&clipped(&hidden))), "compound shape {compound}: a hidden clipped blend");
        // An operation in the source of a live object that a geometry effect bakes.
        let children = vec![Arc::new(operation(&clipped(&source))), Arc::new(Node::path(NodeId(102), shape(), Appearance::default_art()))];
        let mut outer_blend = Node::new(NodeId(111), NodeKind::Blend { children, spec: Box::default() });
        assert!(!holds(&outer_blend), "compound shape {compound}: an operation in a blend");
        outer_blend.appearance.effects.push(geometry.clone());
        assert!(holds(&outer_blend), "compound shape {compound}: an operation in a blend with Offset Path");
    }
    let mut off = Node::group(NodeId(105), vec![Arc::new(blend.clone())]);
    off.appearance.effects.push(Effect { visible: false, ..subtract.clone() });
    assert!(!holds(&off));
    // The fill of a compound shape that a Pathfinder effect takes keeps its effects on the result.
    let mut filled = Node::group(NodeId(112), vec![Arc::new(Node::path(NodeId(107), shape(), Appearance::default_art()))]);
    filled.extras_mut().compound_shape = true;
    filled.appearance = Appearance::default_art().into();
    filled.appearance.items[0].effects_mut().extend(source.appearance.effects.clone());
    let mut taken = Node::group(NodeId(105), vec![Arc::new(filled)]);
    assert!(!holds(&taken));
    taken.appearance.effects.push(subtract);
    assert!(holds(&taken));

    // A live object's own geometry effect also bakes its source region.
    blend.appearance.effects.push(geometry.clone());
    assert!(holds(&blend));

    // The steps from a guide are paths with its effects. A guide in a repeat stays a guide.
    let mut guide = source.clone();
    let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("expected a path") };
    *is_guide = true;
    let steps = |key: Node| {
        let other = Arc::new(Node::path(NodeId(102), shape(), Appearance::default_art()));
        let mut n = Node::new(NodeId(103), NodeKind::Blend { children: vec![Arc::new(key), other], spec: Box::default() });
        n.appearance.effects.push(geometry.clone());
        n
    };
    assert!(holds(&steps(guide.clone())), "a guide that is a key of a blend");
    assert!(holds(&steps(Node::group(NodeId(113), vec![Arc::new(guide.clone())]))), "a guide in a key of a blend");
    let unpaired = Node::new(NodeId(115), NodeKind::Group { children: vec![Arc::new(guide.clone())], clip: true });
    assert!(holds(&steps(unpaired)), "a guide in a key that does not pair with the other");
    let repeat = NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(guide)], 60.0, 60.0));
    let mut repeat = Node::new(NodeId(114), repeat);
    assert!(!holds(&steps(repeat.clone())), "a guide in a repeat in a blend");
    repeat.appearance.effects.push(geometry.clone());
    assert!(!holds(&repeat), "a guide in a repeat");

    // The shapes that a Shaper group keeps are not in the region. The art made from them is.
    let shaper = |kept: &Node, made: &Node| {
        let kept = Node::group(NodeId(116), vec![Arc::new(kept.clone())]);
        let mut n = Node::group(NodeId(117), vec![Arc::new(kept), Arc::new(made.clone())]);
        n.extras_mut().shaper = Some(Box::default());
        n
    };
    let plain = Node::path(NodeId(107), shape(), Appearance::default_art());
    let nested = |n: Node| Node::group(NodeId(118), vec![Arc::new(n)]);
    assert!(!holds(&steps(shaper(&source, &plain))), "shapes that a Shaper group in a blend keeps");
    assert!(!holds(&steps(nested(shaper(&source, &plain)))), "shapes that a Shaper group in a key keeps");
    assert!(holds(&steps(shaper(&plain, &source))), "the art of a Shaper group in a blend");
    // The fill of a group that a geometry effect reshapes covers the kept shapes as well.
    let mut filled = nested(shaper(&source, &plain));
    filled.appearance = Appearance::default_art().into();
    assert!(!holds(&steps(filled.clone())), "kept shapes in a group with a fill");
    filled.appearance.effects.push(geometry.clone());
    assert!(holds(&steps(filled)), "kept shapes under the fill of a group with Offset Path");
    // The hidden source image of an Image Trace object is not in the region either.
    let image = vectorcraft_doc::ImageObject {
        key: "source".into(),
        width: 2,
        height: 2,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut image = Node::new(NodeId(119), NodeKind::Image(Box::new(image)));
    image.visible = false;
    image.appearance.effects.clone_from(&source.appearance.effects);
    let traced = |image: Node, made: &Node| {
        let mut n = Node::group(NodeId(120), vec![Arc::new(image), Arc::new(made.clone())]);
        n.extras_mut().trace = Some(Box::new(json!({})));
        n
    };
    assert!(!holds(&steps(traced(image.clone(), &plain))), "the source image of an Image Trace object in a blend");
    assert!(holds(&steps(traced(image, &source))), "the art of an Image Trace object in a blend");
}

/// A hidden plug-in effect in a live clipping path stops Expand Appearance only when the region it
/// bakes takes it: the copies of a repeat keep the visibility of its source, the steps of a blend can
/// show a hidden key, and a hidden clipping path, contour or Repeater boundary shapes the region.
#[test]
fn safe_mode_preflight_checks_hidden_sources_that_shape_a_live_mask() {
    use std::sync::Arc;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::{Appearance, Document, Effect, Node, RepeatKind, RepeatSpec, repeater::BoundaryDistortion};
    let path = |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
    let geometry = Effect { id: "path.offsetPath".into(), params: json!({}), visible: true };
    let shown = path(101);
    let mut source = path(102);
    source.appearance.effects.push(Effect { id: "plugin.test.clip".into(), params: json!({}), visible: true });
    let hidden = Node { visible: false, ..source.clone() };
    let d = Document::new(100.0, 100.0);
    let holds = |kind: NodeKind| {
        let mut n = Node::new(NodeId(103), kind);
        n.appearance.effects.push(geometry.clone());
        super::clip_holds_plugin_effect(&d, &n, &mut Default::default(), &Default::default())
    };
    let repeat = |source: &Node| NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(source.clone())], 60.0, 60.0));
    assert!(holds(repeat(&source)), "the source of a repeat");
    assert!(!holds(repeat(&hidden)), "a hidden source of a repeat");
    assert!(!holds(repeat(&Node::new(NodeId(104), repeat(&hidden)))), "a hidden source of a repeat in a repeat");
    let keys = vec![Arc::new(hidden.clone()), Arc::new(shown.clone())];
    assert!(holds(NodeKind::Blend { children: keys.clone(), spec: Box::default() }), "a hidden key of a blend");

    // The effects of a repeat in an envelope apply to a group of its copies, whose box takes in hidden ones.
    let envelope = |content: Node| NodeKind::Envelope {
        content: vec![Arc::new(content)],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(craft_geom::Affine::IDENTITY),
        options: EnvelopeOptions::NEW,
        fidelity: 50.0,
        editing: false,
    };
    let mut repeated = Node::new(NodeId(104), repeat(&hidden));
    assert!(!holds(envelope(repeated.clone())), "a hidden source of a repeat in an envelope");
    repeated.appearance.effects.push(geometry.clone());
    assert!(holds(envelope(repeated.clone())), "a hidden source of a repeat with Offset Path in an envelope");
    assert!(!holds(repeat(&repeated)), "a hidden source of a repeat with Offset Path in a repeat");

    let clipped = |clip: &Node| {
        let children = vec![Arc::new(clip.clone()), Arc::new(shown.clone())];
        Node::new(NodeId(105), NodeKind::Group { children, clip: true })
    };
    assert!(holds(repeat(&clipped(&hidden))), "a hidden clipping path in a repeat");
    let compound = Node::new(NodeId(106), NodeKind::Compound { children: keys.clone(), rule: Default::default() });
    assert!(holds(repeat(&compound)), "a hidden contour in a repeat");
    // A Pathfinder operation leaves out the hidden members of what it takes.
    for (operand, taken, case) in [
        (clipped(&hidden), false, "a hidden clipping path"),
        (compound, false, "a hidden contour"),
        (clipped(&source), true, "a visible clipping path"),
    ] {
        let mut operation = Node::group(NodeId(108), vec![Arc::new(operand), Arc::new(shown.clone())]);
        operation.appearance.effects.push(Effect { id: "pathfinder.subtract".into(), params: json!({}), visible: true });
        assert_eq!(holds(repeat(&operation)), taken, "{case} in an operand of Subtract in a repeat");
    }
    let group = Node { visible: false, ..Node::group(NodeId(107), keys) };
    assert!(!holds(repeat(&clipped(&group))), "a hidden member of a hidden clipping path in a repeat");

    let repeater = |distorted: bool, art: &Node, boundary: &Node| {
        let mut spec = RepeatSpec::repeater(vec![Arc::new(art.clone())], Arc::new(boundary.clone()));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.distorted = distorted;
        grid.boundary_distortion = distorted.then(|| Box::new(BoundaryDistortion { outline: None, effects: vec![geometry.clone()] }));
        NodeKind::Repeat(spec)
    };
    assert!(holds(repeater(false, &shown, &hidden)), "the hidden boundary of a Repeater");
    assert!(!holds(repeater(false, &hidden, &shown)), "a hidden source of a Repeater");
    assert!(holds(repeater(true, &hidden, &shown)), "a hidden source of a distorted Repeater");
}

/// A partial expansion must not change a random frame effect's seed when its image is over budget.
#[test]
fn type_path_review_expansion_budget_preserves_seeded_frame() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let result = s.execute("text.create", &json!({"text": "Hi", "x": 20, "y": 20, "area": {"width": 100, "height": 80}})).unwrap();
    let id = NodeId(result["id"].as_u64().unwrap());
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let n = d.node_mut(id).unwrap();
    let paint =
        vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
    n.appearance = paint.clone().into();
    let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
    let mut frame = paint;
    frame.effects = vec![
        vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true },
        vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 20, "random": true}), visible: true },
    ];
    t.type_path_paint = Some(Box::new(frame));
    let before = d.clone();
    let mut raster = super::RasterBudget { images: 0, pixels: u64::MAX, ..super::RasterBudget::new() };
    let mut out = vec![];
    super::expand_node(&mut d, id, &[], &mut out, &mut raster);
    assert!(raster.left > 0, "the frame image exceeds the budget");
    assert!(out.is_empty(), "the partial expansion is rolled back");
    assert_eq!(d.node(id), before.node(id), "the original IDs and effects stay intact");
    assert_eq!(d.images, before.images);
    assert_eq!((raster.images, raster.pixels), (0, u64::MAX));
}

/// Frame effects and nested frame effects both prevent unsafe renumbering after partial expansion.
#[test]
fn review6_seed_guard_reads_nested_frame_paint() {
    use vectorcraft_doc::{Appearance, CharStyle, Effect, Node, TextKind, TextObject};
    let mut t = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
    t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)) };
    let mut ap = Appearance::default_art();
    ap.effects.push(Effect { id: "distort.transform".into(), params: json!({"random": true}), visible: true });
    t.type_path_paint = Some(Box::new(ap));
    let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
    assert!(super::has_seeded_frame(&n));
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected text") };
    t.type_path_paint.as_mut().unwrap().effects[0].visible = false;
    assert!(!super::has_seeded_frame(&n));
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected text") };
    t.type_path_paint.as_mut().unwrap().effects[0].visible = true;
    let group = Node::group(NodeId(2), vec![std::sync::Arc::new(n)]);
    assert!(super::has_seeded_frame(&group));
    let mut masked = Node::group(NodeId(4), vec![]);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group, true)));
    assert!(super::has_seeded_frame(&masked), "mask artwork also retains seeded frame effects");
    masked.extras_mut().mask.as_mut().unwrap().art = std::sync::Arc::new(Node::group(NodeId(5), vec![]));
    assert!(!super::has_seeded_frame(&masked));
    assert!(!super::has_seeded_frame(&Node::group(NodeId(3), vec![])));
}

/// A failed raster piece leaves its clipping path intact while other art can expand.
#[test]
fn clipping_paint_over_budget_stays_live() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Node};

    for (clip_fails, alone, painted, compete, both) in [
        (true, false, true, false, false),
        (true, true, true, false, false),
        (false, false, true, false, false),
        (false, false, false, false, false),
        (false, false, true, true, false),
        (false, false, true, false, true),
    ] {
        let mut d = Document::new(100.0, 100.0);
        let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 50.0, 50.0));
        let mut mask = Node::path(d.alloc_id(), shape.clone(), Appearance::default_art());
        let mut art = Node::path(d.alloc_id(), shape, Appearance::default_art());
        mask.appearance.items.retain(|item| painted && item.is_fill() != compete);
        for (n, fails) in [(&mut mask, clip_fails || compete || both), (&mut art, !clip_fails)] {
            let effect = if fails { "stylize.dropShadow" } else { "path.offsetPath" };
            n.appearance.effects.push(effects::new_effect(effect, &json!({})).unwrap());
        }
        let group = d.alloc_id();
        Arc::make_mut(&mut d.layers[0])
            .children_mut()
            .unwrap()
            .push(Arc::new(Node::new(group, NodeKind::Group { children: vec![Arc::new(mask.clone()), Arc::new(art.clone())], clip: true })));
        let before = d.node(group).unwrap().clone();
        let mut raster = super::RasterBudget { images: if both { 2 } else { u32::from(compete) }, pixels: u64::MAX, ..super::RasterBudget::new() };
        let mut out = vec![];
        super::expand_node(&mut d, if alone { mask.id } else { group }, &[], &mut out, &mut raster);
        if both {
            assert_eq!(raster.left, 0);
            assert_eq!(raster.images, 0);
            assert!(out.contains(&art.id));
            d.node(group).unwrap().walk(&mut |n| {
                assert!(n.appearance.effects.is_empty());
                assert!(n.appearance.items.iter().all(|item| item.effects().is_empty()));
            });
            continue;
        }
        assert_eq!(raster.left, 1);
        if clip_fails {
            assert_eq!(d.node(mask.id), Some(&mask));
            if alone {
                assert_eq!(d.node(group), Some(&before));
                assert!(out.is_empty());
            } else {
                assert!(d.node(art.id).unwrap().appearance.effects.is_empty());
                assert!(out.contains(&art.id));
            }
        } else {
            assert_eq!(d.node(art.id), Some(&art));
            assert!(d.node(mask.id).unwrap().appearance.effects.is_empty());
            if !compete {
                assert!(out.contains(&mask.id));
            }
        }
        if compete {
            assert_eq!(d.images.len(), 1);
            assert_eq!(raster.images, 0);
            d.node(group).unwrap().walk(&mut |n| {
                if n.id != art.id {
                    assert!(n.appearance.effects.is_empty(), "clipping paint must expand");
                    assert!(n.appearance.items.iter().all(|item| item.effects().is_empty()));
                }
            });
        } else {
            assert!(d.images.is_empty());
        }
    }
}

/// Each clipping path of nested clip groups that can't expand is left, and counted, once.
#[test]
fn nested_clipping_paint_over_budget_stays_live() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Node};

    let mut d = Document::new(100.0, 100.0);
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 50.0, 50.0));
    let mut art = Node::path(d.alloc_id(), shape.clone(), Appearance::default_art());
    art.appearance.effects.push(effects::new_effect("path.offsetPath", &json!({})).unwrap());
    let art_id = art.id;
    let mut masks = vec![];
    for _ in 0..8 {
        let mut mask = Node::path(d.alloc_id(), shape.clone(), Appearance::default_art());
        mask.appearance.items.retain(|item| item.is_fill());
        mask.appearance.effects.push(effects::new_effect("stylize.dropShadow", &json!({})).unwrap());
        masks.push(mask.clone());
        art = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true });
    }
    let root = art.id;
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(art));
    let mut raster = super::RasterBudget { images: 0, pixels: u64::MAX, ..super::RasterBudget::new() };
    let mut out = vec![];
    super::expand_node(&mut d, root, &[], &mut out, &mut raster);
    assert_eq!(raster.left, masks.len());
    for mask in &masks {
        assert_eq!(d.node(mask.id), Some(mask));
        assert!(!out.contains(&mask.id));
    }
    assert!(d.node(art_id).unwrap().appearance.effects.is_empty());
    assert!(out.contains(&art_id));
    assert!(d.images.is_empty());
}
