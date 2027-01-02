//! Opacity-mask editing and the Transparency panel's command reach (M3.25): commands act on the
//! masked object while its mask is edited, accept ids without a selection, take opacity in percent,
//! report mixed values, and saves and exports never carry the editing layer. Mask editing is not
//! entered in isolation mode, and isolation mode is not entered while a mask is edited.

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_render::{RenderOptions, Renderer};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::tests::{history, select_with_a_step_to_redo};
use crate::*;

include!("../../../engine/src/tests/support/opacitymask.rs");

fn test_png() -> Vec<u8> {
    let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([220, 30, 10, 255])));
    let mut bytes = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    bytes
}

fn add_test_bitmap(s: &mut Session, x: f64, y: f64, width: f64, height: f64) -> NodeId {
    use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind};

    let source =
        ImageObject { key: "test-bitmap".into(), width: 2, height: 2, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let corners = [
        craft_geom::Point::new(x, y),
        craft_geom::Point::new(x + width, y),
        craft_geom::Point::new(x + width, y + height),
        craft_geom::Point::new(x, y + height),
    ];
    s.edit("Place test bitmap", |d, sel| {
        let mut node = Node::new(d.alloc_id(), NodeKind::Image(Box::new(source.clone())));
        node.set_image_corners(corners).map_err(|e| EngineError::Other(e.to_string()))?;
        d.images.insert(source.key.clone(), ImageBlob::new("image/png", test_png()));
        let id = d.insert(Some(d.layers[0].id), usize::MAX, node)?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}

#[test]
fn bitmap_gradient_mask_changes_render_and_exports_as_a_soft_mask() {
    use vectorcraft_render::{RenderOptions, Renderer};

    let mut s = session();
    let background = rect(&mut s, 0.0, 300.0);
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [background.0]})).unwrap();
    add_test_bitmap(&mut s, 20.0, 20.0, 200.0, 200.0);
    let original = Renderer::new().render(doc(&s), 300, 300, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(original.pixel(40, 100), [220, 30, 10, 255]);
    assert_eq!(original.pixel(210, 100), [220, 30, 10, 255]);

    s.execute("transparency.makeOpacityMask", &json!({"gradient": true})).unwrap();
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    let rendered = Renderer::new().render(doc(&s), 300, 300, Affine::IDENTITY, &RenderOptions::default());
    let opaque_side = rendered.pixel(40, 100);
    let faded_side = rendered.pixel(210, 100);
    assert!(opaque_side[0] > faded_side[0] + 100, "the red image fades across its frame: {opaque_side:?} → {faded_side:?}");
    assert!(faded_side[2] > opaque_side[2] + 100, "the underlying blue artwork shows through: {opaque_side:?} → {faded_side:?}");

    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap()["text"].as_str().unwrap().to_string();
    assert!(svg.contains("<mask") && svg.contains("linearGradient"), "SVG carries the editable gradient opacity mask");
    let pdf = crate::export_pdf(doc(&s), &Default::default()).unwrap();
    let pdf_text = String::from_utf8_lossy(&pdf).replace(' ', "");
    assert!(pdf_text.contains("/SMask") && pdf_text.contains("/S/Luminosity"), "PDF carries a luminosity soft mask");

    let before_doc = doc(&s).clone();
    let before_selection = s.doc().unwrap().selection.clone();
    let before_undo = s.doc().unwrap().history.undo.len();
    assert!(s.execute("transparency.makeOpacityMask", &json!({"gradient": true})).is_err(), "an existing gradient mask cannot be replaced");
    assert!(*doc(&s) == before_doc);
    assert_eq!(s.doc().unwrap().selection, before_selection);
    assert_eq!(s.doc().unwrap().history.undo.len(), before_undo);
}

#[test]
fn a_sheared_bitmap_fades_along_its_edges_and_opens_with_fill_active() {
    use craft_geom::Point;
    use vectorcraft_color::Paint;

    let mut s = session();
    let image = add_test_bitmap(&mut s, 20.0, 20.0, 120.0, 80.0);
    let corners = [Point::new(20.0, 30.0), Point::new(140.0, 30.0), Point::new(170.0, 110.0), Point::new(50.0, 110.0)];
    s.edit("Shear test bitmap", |d, _| {
        d.node_mut(image).unwrap().set_image_corners(corners).unwrap();
        Ok(())
    })
    .unwrap();
    let stroke = s.execute("paint.toggleActive", &json!({"fill": false})).unwrap();
    assert_eq!(stroke["fillActive"], false);
    s.execute("transparency.makeOpacityMask", &json!({"gradient": true})).unwrap();
    assert!(s.fill_active, "editing a new gradient mask brings Fill forward");

    let Paint::Gradient(paint) = mask(&s, image).unwrap().art.appearance.fill_paint() else { panic!("gradient mask fill") };
    let geom = paint.geom.unwrap();
    let axis = geom.end - geom.start;
    let opacity_position = |point: Point| (point - geom.start).dot(axis) / axis.hypot2();
    for (i, point) in corners.into_iter().enumerate() {
        let expected = if i == 0 || i == 3 { 0.0 } else { 1.0 };
        assert!((opacity_position(point) - expected).abs() < 1e-9, "gradient aligns with edge at {point:?}");
    }

    s.select_tool("gradient", crate::tooling::ViewInfo::default()).unwrap();
    assert_eq!(s.tool_id(), "gradient");
    // This command uses the active paint when its own stroke argument is omitted.
    let (start, end) = ([28.0, 42.0], [138.0, 58.0]);
    s.execute("paint.setGradientGeom", &json!({"start": start, "end": end})).unwrap();
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    let Paint::Gradient(edited) = mask(&s, image).unwrap().art.appearance.fill_paint() else { panic!("edited gradient mask fill") };
    let edited = edited.geom.unwrap();
    assert_eq!(([edited.start.x, edited.start.y], [edited.end.x, edited.end.y]), (start, end));
}

#[test]
fn bitmap_gradient_mask_refuses_to_replace_an_existing_opacity_mask() {
    let mut s = session();
    let image = add_test_bitmap(&mut s, 20.0, 20.0, 200.0, 200.0);
    s.execute("transparency.makeOpacityMask", &json!({"gradient": false})).unwrap();
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    let original_mask = mask(&s, image).unwrap().clone();
    let before_doc = doc(&s).clone();
    let before_selection = s.doc().unwrap().selection.clone();
    let before_undo = s.doc().unwrap().history.undo.len();
    let err = s.execute("transparency.makeOpacityMask", &json!({"ids": [image.0], "gradient": true})).unwrap_err();
    assert!(err.to_string().ends_with("the bitmap already has an opacity mask"), "{err}");
    assert!(*doc(&s) == before_doc);
    assert_eq!(mask(&s, image), Some(&original_mask));
    assert_eq!(s.doc().unwrap().selection, before_selection);
    assert_eq!(s.doc().unwrap().history.undo.len(), before_undo);
}

/// #2727: the canvas passes `isolation` while mask art is edited; the editing layer is not drawn on
/// the page, so isolation dimming must not run or the artwork washes out.
#[test]
fn mask_editing_does_not_dim_the_canvas() {
    let mut s = session();
    editing_mask(&mut s);
    let st = s.doc().unwrap();
    let layer = st.isolation.expect("mask editing isolates the temporary layer");
    let render = |opts: &RenderOptions| Renderer::new().render(&st.doc, 300, 300, Affine::IDENTITY, opts);
    let plain = render(&RenderOptions::default());
    let canvas = render(&RenderOptions { isolated: Some(layer), ..Default::default() });
    assert_eq!(plain.pixel(50, 100), canvas.pixel(50, 100), "inside the mask");
    assert_eq!(plain.pixel(250, 100), canvas.pixel(250, 100), "outside the mask");
}

#[test]
fn mask_options_act_on_the_masked_object_while_editing() {
    let mut s = session();
    let obj = editing_mask(&mut s);
    // The selection is the mask art; the panel's commands still reach the object's mask.
    assert!(!s.doc().unwrap().selection.contains(obj));
    s.execute("transparency.setOpacityMask", &json!({"clip": false, "invert": true})).unwrap();
    s.execute("transparency.unlinkOpacityMask", &json!({})).unwrap();
    s.execute("transparency.disableOpacityMask", &json!({})).unwrap();
    let m = mask(&s, obj).unwrap();
    assert!(!m.clip && m.invert && !m.linked && m.disabled);
    assert!(doc(&s).mask_edit.is_some(), "still editing");
    let info = s.execute("transparency.opacityMaskInfo", &json!({})).unwrap();
    assert_eq!(info[0]["id"], obj.0);
    // Opacity and blend go to the masked object too, not to the mask art.
    s.execute("transparency.set", &json!({"opacity": 40, "blend": "Multiply"})).unwrap();
    let n = doc(&s).node(obj).unwrap();
    assert!((n.opacity - 0.4).abs() < 1e-6 && n.blend == vectorcraft_color::BlendMode::Multiply);
    let info = s.execute("transparency.info", &json!({})).unwrap();
    assert_eq!((info["ids"].clone(), info["opacity"].clone(), info["editingMask"].clone()), (json!([obj.0]), json!(40.0), json!(obj.0)));
}

/// While the mask of a gradient mesh is edited, an opacity for some of the mesh's points goes to them, also with a
/// type path selected in the mask's art.
#[test]
fn an_opacity_for_mesh_points_reaches_the_masked_mesh_past_a_type_path_in_its_mask() {
    let mut s = session();
    let mesh = rect(&mut s, 0.0, 200.0);
    s.execute("object.mesh.create", &json!({"ids": [mesh.0], "rows": 1, "cols": 1})).unwrap();
    let text = json!({"x": 20, "y": 20, "text": "Hi", "area": {"width": 160, "height": 120}});
    let text = s.execute("text.create", &text).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [mesh.0, text]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({})).unwrap();
    let mask_text = s.doc().unwrap().selection.objects.clone();
    let [mask_text] = mask_text.as_slice() else { panic!("one object of the mask's art is selected: {mask_text:?}") };
    s.execute("select.typePath", &json!({"ids": [mask_text.0]})).unwrap();
    assert!(s.doc().unwrap().selection.is_type_paths());
    s.execute("transparency.set", &json!({"opacity": 40, "meshPoints": [{"id": mesh.0, "points": [1]}]})).unwrap();
    let n = doc(&s).node(mesh).unwrap();
    let vectorcraft_doc::NodeKind::Mesh(m) = &n.kind else { panic!("a gradient mesh") };
    let percents: Vec<f32> = m.points.iter().map(|p| (p.opacity * 100.0).round()).collect();
    assert_eq!((percents, n.opacity), (vec![100.0, 40.0, 100.0, 100.0], 1.0));
    let other = json!({"opacity": 40, "meshPoints": [{"id": mask_text.0, "points": [1]}]});
    assert!(matches!(s.execute("transparency.set", &other), Err(EngineError::BadParams { .. })), "the mask's art takes no points");
}

/// Disable, Enable, Unlink and Link Opacity Mask and Opacity Mask Options with the flags the masks
/// already have record no undo step, on the selection, with ids and while the mask is being edited:
/// the step to redo stays, the document stays unmodified and the journal still has the command. A
/// call that changes a flag on one of the masks is one undo step. A target without a mask and a
/// call that gives no flag are still errors.
#[test]
fn mask_options_already_set_record_no_undo_step() {
    let mut s = session();
    let masked = |s: &mut Session, x: f64| {
        let (obj, m) = (rect(s, x, 100.0), rect(s, x, 50.0));
        s.execute("select.set", &json!({"ids": [obj.0, m.0]})).unwrap();
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        obj
    };
    // `a`'s mask is as made (clipping, not inverted, enabled, linked); `b`'s has each flag the other
    // way.
    let (a, b) = (masked(&mut s, 0.0), masked(&mut s, 150.0));
    s.execute("transparency.setOpacityMask", &json!({"id": b.0, "clip": false, "invert": true, "disabled": true, "linked": false})).unwrap();
    select_with_a_step_to_redo(&mut s, &[a]);
    let before = history(&s);
    assert_eq!((before.1, before.2), (1, false), "a step to redo, and nothing unsaved");
    let calls = [
        ("transparency.enableOpacityMask", json!({})),
        ("transparency.linkOpacityMask", json!({})),
        ("transparency.setOpacityMask", json!({"clip": true, "invert": false, "disabled": false, "linked": true})),
        ("transparency.disableOpacityMask", json!({"id": b.0})),
        ("transparency.unlinkOpacityMask", json!({"ids": [b.0]})),
        ("transparency.setOpacityMask", json!({"ids": [b.0], "clip": false, "invert": true})),
    ];
    for (id, p) in calls {
        assert_eq!(s.execute(id, &p).unwrap(), Value::Null, "{id} {p}");
        assert_eq!(history(&s), before, "{id} {p}");
        assert_eq!(s.journal.last().unwrap(), &(id.to_string(), p));
    }
    // While `a`'s mask is edited, the selection is its mask art and the commands act on `a`.
    s.execute("transparency.editOpacityMask", &json!({"id": a.0})).unwrap();
    let art = s.doc().unwrap().selection.objects.clone();
    select_with_a_step_to_redo(&mut s, &art);
    let before = history(&s);
    assert_eq!((before.1, before.2), (1, false), "a step to redo, and nothing unsaved while editing");
    let calls = [
        ("transparency.enableOpacityMask", json!({})),
        ("transparency.linkOpacityMask", json!({})),
        ("transparency.setOpacityMask", json!({"clip": true, "linked": true})),
    ];
    for (id, p) in calls {
        assert_eq!(s.execute(id, &p).unwrap(), Value::Null, "{id} {p} while editing");
        assert_eq!(history(&s), before, "{id} {p} while editing");
        assert_eq!(s.journal.last().unwrap(), &(id.to_string(), p));
    }
    assert!(doc(&s).mask_edit.is_some(), "still editing");
    // `b`'s mask is disabled and `a`'s is not: disabling both is one undo step, and it clears Redo.
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    select_with_a_step_to_redo(&mut s, &[a, b]);
    let undo = history(&s).0;
    s.execute("transparency.disableOpacityMask", &json!({})).unwrap();
    assert_eq!(history(&s), (undo + 1, 0, true));
    assert!(mask(&s, a).unwrap().disabled && mask(&s, b).unwrap().disabled);
    let plain = rect(&mut s, 0.0, 20.0);
    let err = s.execute("transparency.enableOpacityMask", &json!({"id": plain.0})).unwrap_err();
    assert!(err.to_string().contains("no target object has an opacity mask"), "{err}");
    assert!(s.execute("transparency.setOpacityMask", &json!({"id": a.0})).is_err(), "no flag given");
}

/// Make Opacity Mask, Opacity Mask Options and the New Opacity Masks and page toggles refuse a
/// param of the wrong type with an error naming it, and leave the document, the selection, the
/// undo history and the defaults for new masks as they were. A param left out keeps its default.
#[test]
fn mask_commands_refuse_a_param_of_the_wrong_type() {
    let mut s = session();
    let (a, m) = (rect(&mut s, 0.0, 100.0), rect(&mut s, 0.0, 50.0));
    s.execute("select.set", &json!({"ids": [a.0, m.0]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let (b, c) = (rect(&mut s, 150.0, 100.0), rect(&mut s, 150.0, 50.0));
    s.execute("select.set", &json!({"ids": [b.0, c.0]})).unwrap();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.clone(), st.revision, history(s), st.selection.objects.clone(), s.new_mask_defaults())
    };
    let before = state(&s);
    let switch = |k: &str| format!("`{k}` must be true or false");
    for (cmd, p, want) in [
        ("transparency.makeOpacityMask", json!({"clip": "false"}), switch("clip")),
        ("transparency.makeOpacityMask", json!({"clip": 0}), switch("clip")),
        ("transparency.makeOpacityMask", json!({"invert": "true"}), switch("invert")),
        ("transparency.makeOpacityMask", json!({"invert": [true]}), switch("invert")),
        ("transparency.setOpacityMask", json!({"id": a.0, "clip": "no"}), switch("clip")),
        ("transparency.setOpacityMask", json!({"id": a.0, "clip": false, "invert": "yes"}), switch("invert")),
        ("transparency.setOpacityMask", json!({"id": a.0, "disabled": 1}), switch("disabled")),
        ("transparency.setOpacityMask", json!({"id": a.0, "linked": "false"}), switch("linked")),
        ("transparency.toggleNewMasksClipping", json!({"value": "true"}), switch("value")),
        ("transparency.toggleNewMasksInverted", json!({"value": 1}), switch("value")),
        ("transparency.togglePageKnockoutGroup", json!({"value": "on"}), switch("value")),
        ("transparency.togglePageIsolatedBlending", json!({"value": 0}), switch("value")),
    ] {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {p}: {r:?}");
        assert!(state(&s) == before, "{cmd} {p}: nothing changes");
    }
    // A null is refused; params left out take their defaults: a new mask clips and is not
    // inverted, a flag left out stays as it is, and a value left out toggles.
    let r = s.execute("transparency.makeOpacityMask", &json!({"clip": null}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == switch("clip")), "{r:?}");
    assert!(state(&s) == before, "a null changes nothing");
    let id = s.execute("transparency.makeOpacityMask", &json!({})).unwrap()["id"].as_u64().unwrap();
    let made = mask(&s, NodeId(id)).unwrap();
    assert!(made.clip && !made.invert);
    s.execute("transparency.setOpacityMask", &json!({"id": a.0, "invert": true})).unwrap();
    let set = mask(&s, a).unwrap();
    assert!(set.clip && set.invert && !set.disabled && set.linked);
    assert!(s.execute("transparency.setOpacityMask", &json!({"id": a.0})).is_err(), "no flag given");
    assert_eq!(s.execute("transparency.toggleNewMasksClipping", &json!({})).unwrap(), json!({"value": false}));
    assert_eq!(s.execute("transparency.toggleNewMasksInverted", &json!({})).unwrap(), json!({"value": true}));
    assert_eq!(s.new_mask_defaults(), (false, true));
    assert_eq!(s.execute("transparency.togglePageKnockoutGroup", &json!({})).unwrap(), json!({"value": true}));
    assert_eq!(s.execute("transparency.togglePageIsolatedBlending", &json!({})).unwrap(), json!({"value": true}));
    assert!(doc(&s).page_knockout && doc(&s).page_isolate);
}

/// #4538: while a mask is edited the Layers panel lists only the mask, so New Layer and New
/// Sublayer are refused instead of adding layers no row shows; they work again afterwards.
#[test]
fn new_layers_are_refused_while_a_mask_is_edited() {
    let mut s = session();
    editing_mask(&mut s);
    let layers = doc(&s).layers.len();
    for cmd in ["layer.new", "layer.newSublayer"] {
        assert!(s.execute(cmd, &json!({})).is_err(), "{cmd} while the mask is edited");
    }
    assert_eq!(doc(&s).layers.len(), layers);
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    let layers = doc(&s).layers.len();
    s.execute("layer.new", &json!({})).unwrap();
    assert_eq!(doc(&s).layers.len(), layers + 1);
}

/// Point type that a Type tool click placed in the mask and left empty is discarded when Stop
/// Editing Opacity Mask or Exit Isolation Mode leaves mask editing, so the mask does not keep it.
#[test]
fn empty_point_type_is_not_saved_into_the_mask() {
    for cmd in ["transparency.stopEditingOpacityMask", "object.exitIsolation"] {
        let mut s = session();
        s.prefs.placeholder_text = false;
        let obj = editing_mask(&mut s);
        let v = ViewInfo::default();
        s.select_tool("type", v).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 250.0, 250.0), v).unwrap();
        }
        assert!(s.tool_wants_text(), "{cmd}: the click places point type to edit");
        s.execute(cmd, &json!({})).unwrap();
        assert!(!s.tool_wants_text(), "{cmd}");
        let art = &mask(&s, obj).unwrap().art;
        assert!(art.children().is_none() && !matches!(art.kind, vectorcraft_doc::NodeKind::Text(_)), "{cmd}: the mask keeps only the square");
        assert_eq!(art.geometric_bounds().unwrap().x1, 100.0, "{cmd}");
        let labels = s.doc().unwrap().history.undo.iter().map(|e| e.label.as_str()).collect::<Vec<_>>();
        // The mask took the type in when it was placed, so its removal is a step of its own.
        assert_eq!(labels[labels.len() - 3..], ["Type", "Discard Empty Type", "Stop Editing Opacity Mask"], "{cmd}");
    }
}

/// The same while a Cmd/Ctrl press has lent the Selection tool to the Type tool: the command before
/// the release gives the Type tool back first, so the empty point type is still discarded.
#[test]
fn empty_point_type_is_not_saved_into_the_mask_during_a_cmd_press() {
    for cmd in ["transparency.stopEditingOpacityMask", "object.exitIsolation"] {
        let mut s = session();
        s.prefs.placeholder_text = false;
        let obj = editing_mask(&mut s);
        let v = ViewInfo::default();
        s.select_tool("type", v).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 250.0, 250.0), v).unwrap();
        }
        let press = Mods { cmd: true, ..Mods::default() };
        s.pointer(&PointerEvent::new(PointerKind::Down, 280.0, 280.0).with_mods(press), v).unwrap();
        assert_eq!(s.tool_id(), "selection", "{cmd}: the press lends the Selection tool");
        s.execute(cmd, &json!({})).unwrap();
        assert_eq!(s.tool_id(), "type", "{cmd}: the Type tool is back");
        assert!(!s.tool_wants_text(), "{cmd}");
        s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 280.0).with_mods(press), v).unwrap();
        let art = &mask(&s, obj).unwrap().art;
        assert!(art.children().is_none() && !matches!(art.kind, vectorcraft_doc::NodeKind::Text(_)), "{cmd}: the mask keeps only the square");
    }
}

/// Releasing the masks of a group and of an object inside it puts each mask's art directly above
/// its object, as releasing one mask at a time does.
#[test]
fn release_of_a_masked_group_and_a_masked_object_inside_it_keeps_order_and_ids() {
    let mut s = session();
    let (a, m1) = (rect(&mut s, 0.0, 100.0), rect(&mut s, 0.0, 50.0));
    s.execute("transparency.makeOpacityMask", &json!({"ids": [a.0, m1.0]})).unwrap();
    let b = rect(&mut s, 150.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let m2 = rect(&mut s, 0.0, 300.0);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [group.0, m2.0]})).unwrap();
    let before = doc(&s).clone();
    let n = before.peek_next_id();
    s.execute("transparency.releaseOpacityMask", &json!({"ids": [group.0, a.0]})).unwrap();
    let ids = |n: &vectorcraft_doc::Node| n.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&doc(&s).layers[0]), [group, NodeId(n)]);
    assert_eq!(ids(doc(&s).node(group).unwrap()), [a, NodeId(n + 1), b]);
    assert!(mask(&s, group).is_none() && mask(&s, a).is_none());
    assert_eq!(s.doc().unwrap().selection.objects, [group, NodeId(n), a, NodeId(n + 1)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(*doc(&s) == before, "Undo gives back the document");
}

/// Opacity mask editing is not entered in pattern editing mode: Edit Opacity Mask and View Opacity
/// Mask are off for a masked object in the tile, and so is Make Opacity Mask for one object, which
/// would edit its new empty mask; a single target given in `ids` is refused. Make Opacity Mask with
/// two objects still masks one with the other. Pattern editing goes on, its layer still isolated.
/// After Done the mask is edited again.
#[test]
fn opacity_mask_editing_is_not_entered_in_pattern_editing_mode() {
    let mut s = session();
    let (obj, m) = (rect(&mut s, 0.0, 200.0), rect(&mut s, 0.0, 100.0));
    s.execute("transparency.makeOpacityMask", &json!({"ids": [obj.0, m.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [obj.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    let tile = doc(&s).pattern_edit.as_ref().unwrap().layer;
    let copy = doc(&s).node(tile).unwrap().children().unwrap()[0].id;
    assert!(mask(&s, copy).is_some(), "the tile's copy has the mask");
    let why = "finish editing the pattern first";
    let off = |s: &mut Session, cmd: &str, p: Value| {
        let err = s.execute(cmd, &p).unwrap_err();
        assert!(matches!(&err, EngineError::Disabled(id, w) if id == cmd && w == why), "{cmd} {p}: {err}");
    };
    off(&mut s, "transparency.editOpacityMask", json!({}));
    off(&mut s, "transparency.editOpacityMask", json!({"id": copy.0}));
    off(&mut s, "transparency.viewOpacityMask", json!({}));
    off(&mut s, "transparency.viewOpacityMask", json!({"on": true, "id": copy.0}));
    let one = rect(&mut s, 220.0, 30.0);
    s.execute("select.set", &json!({"ids": [one.0]})).unwrap();
    off(&mut s, "transparency.makeOpacityMask", json!({}));
    off(&mut s, "transparency.makeOpacityMask", json!({"ids": [one.0]}));
    // With two objects selected the command is on, and one target given in `ids` is refused.
    s.execute("select.set", &json!({"ids": [copy.0, one.0]})).unwrap();
    for target in [one, tile] {
        let err = s.execute("transparency.makeOpacityMask", &json!({"ids": [target.0]})).unwrap_err();
        assert!(err.to_string().ends_with(why), "{err}");
    }
    let st = s.doc().unwrap();
    assert!(st.doc.mask_edit.is_none() && st.mask_view.is_none() && mask(&s, one).is_none());
    assert_eq!((st.isolation, st.active_layer), (Some(tile), Some(tile)));
    // Two objects: the top one masks the other, without mask editing.
    let top = rect(&mut s, 220.0, 10.0);
    s.execute("select.set", &json!({"ids": [one.0, top.0]})).unwrap();
    let r = s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    assert_eq!(r, json!({"id": one.0, "editing": false}));
    assert_eq!(s.doc().unwrap().isolation, Some(tile));
    assert!(doc(&s).pattern_edit.is_some());
    s.execute("object.pattern.done", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({"id": obj.0})).unwrap();
    assert_eq!(doc(&s).mask_edit.map(|e| e.object), Some(obj));
}

/// In pattern editing mode a targeted sublayer holding two objects is one target, so Make Opacity
/// Mask is off for it.
#[test]
fn make_opacity_mask_is_off_for_a_targeted_sublayer_in_pattern_editing_mode() {
    let mut s = session();
    let obj = rect(&mut s, 0.0, 200.0);
    s.execute("select.set", &json!({"ids": [obj.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    let tile = doc(&s).pattern_edit.as_ref().unwrap().layer;
    let sub = s.execute("layer.newSublayer", &json!({"parent": tile.0})).unwrap()["id"].as_u64().unwrap();
    let (a, b) = (rect(&mut s, 220.0, 30.0), rect(&mut s, 260.0, 30.0));
    s.execute("layer.move", &json!({"ids": [a.0, b.0], "target": sub})).unwrap();
    let kids = doc(&s).node(NodeId(sub)).unwrap().children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>();
    assert_eq!(kids, vec![a, b], "the new objects are drawn in the sublayer");
    s.execute("layer.target", &json!({"id": sub})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects.len(), 2, "the sublayer's two objects are selected");
    let err = s.execute("transparency.makeOpacityMask", &json!({})).unwrap_err();
    let why = "finish editing the pattern first";
    assert!(matches!(&err, EngineError::Disabled(id, w) if id == "transparency.makeOpacityMask" && w == why), "{err}");
}

#[test]
fn one_object_gets_an_empty_mask_drawn_in_editing_mode() {
    let mut s = session();
    let obj = rect(&mut s, 0.0, 200.0);
    let r = s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    assert_eq!(r, json!({"id": obj.0, "editing": true}));
    let me = doc(&s).mask_edit.unwrap();
    assert_eq!(me.object, obj);
    assert_eq!(s.doc().unwrap().isolation, Some(me.layer));
    assert!(s.doc().unwrap().selection.is_empty());
    // An empty clipping mask hides the object; drawing white in editing mode reveals it there.
    let render = |s: &Session| vectorcraft_render::Renderer::new().render(doc(s), 300, 300, craft_geom::Affine::IDENTITY, &Default::default());
    assert_eq!(render(&s).pixel(50, 100)[3], 0);
    let m = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": [m]})).unwrap();
    let img = render(&s);
    assert!(img.pixel(50, 100)[3] > 200);
    assert_eq!(img.pixel(150, 100)[3], 0);
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    assert_eq!(mask(&s, obj).unwrap().art.geometric_bounds().unwrap().x1, 100.0);
    // Making a mask while editing one is refused.
    s.execute("transparency.editOpacityMask", &json!({"id": obj.0})).unwrap();
    assert!(s.execute("transparency.makeOpacityMask", &json!({"ids": [obj.0]})).is_err());
    // One undo step undoes making the empty mask and entering editing; isolation follows.
    let mut s = session();
    let obj = rect(&mut s, 0.0, 200.0);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let layer = doc(&s).mask_edit.unwrap().layer;
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(mask(&s, obj).is_none() && doc(&s).mask_edit.is_none());
    assert_eq!(s.doc().unwrap().isolation, None);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!((s.doc().unwrap().isolation, s.doc().unwrap().active_layer), (Some(layer), Some(layer)));
}

/// The command `cmd` with `p` is off, for `why`.
fn off(s: &mut Session, cmd: &str, p: Value, why: &str) {
    let err = s.execute(cmd, &p).unwrap_err();
    assert!(matches!(&err, EngineError::Disabled(id, w) if id == cmd && w == why), "{cmd} {p}: {err}");
}

/// Isolation mode is not entered while an opacity mask is edited: Enter Isolation Mode is off for
/// a group in the mask art and for one outside it, and mask editing goes on. After Stop Editing
/// Opacity Mask it isolates again.
#[test]
fn isolation_mode_is_not_entered_while_an_opacity_mask_is_edited() {
    let mut s = session();
    let group = |s: &mut Session, x: f64| {
        let (a, b) = (rect(s, x, 20.0), rect(s, x + 30.0, 20.0));
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap())
    };
    let outside = group(&mut s, 220.0);
    editing_mask(&mut s);
    let layer = s.doc().unwrap().isolation;
    let inside = group(&mut s, 0.0);
    for id in [inside, outside] {
        off(&mut s, "object.isolate", json!({"id": id.0}), "stop editing the opacity mask first");
        assert_eq!(s.doc().unwrap().isolation, layer);
        assert!(doc(&s).mask_edit.is_some(), "still editing");
    }
    s.execute("select.set", &json!({"ids": [inside.0]})).unwrap();
    off(&mut s, "object.isolate", json!({}), "stop editing the opacity mask first");
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    s.execute("object.isolate", &json!({"id": outside.0})).unwrap();
    assert_eq!(s.doc().unwrap().isolation, Some(outside));
}

/// Opacity mask editing is not entered in isolation mode: Edit Opacity Mask and View Opacity Mask
/// are off, and so is Make Opacity Mask for one object, which would edit its new empty mask. Make
/// Opacity Mask with two objects still masks one with the other. After Exit Isolation Mode the mask
/// is edited again.
#[test]
fn opacity_mask_editing_is_not_entered_in_isolation_mode() {
    let mut s = session();
    let (obj, m) = (rect(&mut s, 0.0, 200.0), rect(&mut s, 0.0, 100.0));
    s.execute("transparency.makeOpacityMask", &json!({"ids": [obj.0, m.0]})).unwrap();
    let other = rect(&mut s, 220.0, 30.0);
    s.execute("select.set", &json!({"ids": [obj.0, other.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("select.set", &json!({"ids": [obj.0]})).unwrap();
    let why = "exit isolation mode first";
    off(&mut s, "transparency.editOpacityMask", json!({}), why);
    off(&mut s, "transparency.editOpacityMask", json!({"id": obj.0}), why);
    off(&mut s, "transparency.viewOpacityMask", json!({}), why);
    off(&mut s, "transparency.viewOpacityMask", json!({"on": true, "id": obj.0}), why);
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    off(&mut s, "transparency.makeOpacityMask", json!({}), why);
    off(&mut s, "transparency.makeOpacityMask", json!({"ids": [other.0]}), why);
    // A layer given as the one target is refused too.
    let layer = doc(&s).layers[0].id;
    let err = s.execute("transparency.makeOpacityMask", &json!({"ids": [layer.0]})).unwrap_err();
    assert!(err.to_string().ends_with(why), "{err}");
    let st = s.doc().unwrap();
    assert!(st.doc.mask_edit.is_none() && st.mask_view.is_none() && mask(&s, other).is_none());
    assert_eq!(s.doc().unwrap().isolation, Some(g));
    // Two objects: the top one masks the other, without mask editing.
    let top = rect(&mut s, 220.0, 10.0);
    let r = s.execute("transparency.makeOpacityMask", &json!({"ids": [other.0, top.0]})).unwrap();
    assert_eq!(r, json!({"id": other.0, "editing": false}));
    assert_eq!(s.doc().unwrap().isolation, Some(g));
    // Two paths of a compound path, given or selected, are one object, the compound path.
    let (c1, c2) = (rect(&mut s, 250.0, 10.0), rect(&mut s, 265.0, 10.0));
    s.execute("select.set", &json!({"ids": [c1.0, c2.0]})).unwrap();
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    off(&mut s, "transparency.makeOpacityMask", json!({"ids": [c1.0, c2.0]}), why);
    s.execute("select.set", &json!({"ids": [c1.0, c2.0]})).unwrap();
    off(&mut s, "transparency.makeOpacityMask", json!({}), why);
    assert!(doc(&s).mask_edit.is_none() && mask(&s, compound).is_none());
    s.execute("object.exitIsolation", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({"id": obj.0})).unwrap();
    assert_eq!(doc(&s).mask_edit.map(|e| e.object), Some(obj));
}

/// In isolation mode, Make Opacity Mask is off for a targeted sublayer that holds two objects:
/// the sublayer is its one target, which would get an empty mask and enter mask editing.
#[test]
fn make_opacity_mask_is_off_for_a_targeted_sublayer_in_isolation_mode() {
    let mut s = session();
    let layer = doc(&s).layers[0].id;
    let sub = NodeId(s.execute("layer.newSublayer", &json!({"parent": layer.0})).unwrap()["id"].as_u64().unwrap());
    s.execute("layer.setCurrent", &json!({"id": sub.0})).unwrap();
    let (a, b) = (rect(&mut s, 0.0, 20.0), rect(&mut s, 40.0, 20.0));
    s.execute("object.isolate", &json!({"id": layer.0})).unwrap();
    s.execute("layer.target", &json!({"id": sub.0})).unwrap();
    assert_eq!(s.doc().unwrap().selection.target, Some(sub));
    off(&mut s, "transparency.makeOpacityMask", json!({}), "exit isolation mode first");
    // Two objects given in `ids` still mask one with the other.
    let r = s.execute("transparency.makeOpacityMask", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(r["editing"], json!(false));
}

#[test]
fn mask_and_transparency_commands_take_ids_without_a_selection() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 200.0), rect(&mut s, 0.0, 100.0));
    s.execute("select.none", &json!({})).unwrap();
    let r = s.execute("transparency.makeOpacityMask", &json!({"ids": [b.0, a.0], "invert": true})).unwrap();
    assert_eq!(r["id"], a.0, "the top object (b) masks the one below, whatever the order given");
    s.execute("select.none", &json!({})).unwrap();
    s.execute("transparency.setOpacityMask", &json!({"id": a.0, "clip": false})).unwrap();
    s.execute("transparency.disableOpacityMask", &json!({"ids": [a.0]})).unwrap();
    let m = mask(&s, a).unwrap();
    assert!(!m.clip && m.invert && m.disabled);
    s.execute("transparency.set", &json!({"ids": [a.0], "opacity": 25})).unwrap();
    assert!((doc(&s).node(a).unwrap().opacity - 0.25).abs() < 1e-6);
    assert!(s.execute("transparency.set", &json!({"opacity": 25})).is_err(), "no selection, no ids");
    let layer = s.execute("transparency.editOpacityMask", &json!({"id": a.0})).unwrap()["layer"].as_u64().unwrap();
    assert_eq!(doc(&s).mask_edit.unwrap().layer, NodeId(layer));
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("transparency.releaseOpacityMask", &json!({"id": a.0})).unwrap();
    assert!(mask(&s, a).is_none());
    let err = s.execute("transparency.releaseOpacityMask", &json!({"id": a.0})).unwrap_err();
    assert!(err.to_string().contains("no target object has an opacity mask"), "{err}");
}

#[test]
fn opacity_is_a_percentage_everywhere() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 100.0);
    s.execute("appearance.setItem", &json!({"index": 0, "opacity": 1})).unwrap();
    let fill_opacity = |s: &Session| match &doc(s).node(a).unwrap().appearance.items[0] {
        vectorcraft_doc::AppearanceItem::Fill(f) => f.opacity,
        vectorcraft_doc::AppearanceItem::Stroke(st) => st.opacity,
    };
    assert!((fill_opacity(&s) - 0.01).abs() < 1e-6);
    s.execute("appearance.setItem", &json!({"index": 0, "opacity": 100})).unwrap();
    assert_eq!(fill_opacity(&s), 1.0);
    s.execute("object.setProps", &json!({"opacity": 1})).unwrap();
    assert!((doc(&s).node(a).unwrap().opacity - 0.01).abs() < 1e-6);
    s.execute("object.setProps", &json!({"opacity": 150})).unwrap();
    assert_eq!(doc(&s).node(a).unwrap().opacity, 1.0);
    s.execute("transparency.set", &json!({"opacity": 0.5})).unwrap();
    assert!((doc(&s).node(a).unwrap().opacity - 0.005).abs() < 1e-6);
    // Appearance items take ids without a selection too.
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("appearance.setItem", &json!({"index": 0, "opacity": 30})).is_err(), "no selection, no ids");
    s.execute("appearance.setItem", &json!({"index": 0, "ids": [a.0], "opacity": 30})).unwrap();
    assert!((fill_opacity(&s) - 0.3).abs() < 1e-6);
}

#[test]
fn info_reports_mixed_values_as_null() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 100.0), rect(&mut s, 120.0, 100.0));
    s.execute("transparency.set", &json!({"ids": [a.0], "opacity": 50, "isolate": true})).unwrap();
    s.execute("transparency.set", &json!({"ids": [a.0, b.0], "blend": "Screen"})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let info = s.execute("transparency.info", &json!({})).unwrap();
    assert_eq!(
        info,
        json!({"ids": [a.0, b.0], "opacity": null, "blend": "Screen", "isolate": null, "knockout": "neutral", "knockoutShape": false, "editingMask": null, "pageIsolatedBlending": false, "pageKnockoutGroup": false})
    );
    let one = s.execute("transparency.info", &json!({"id": a.0})).unwrap();
    assert_eq!((one["opacity"].clone(), one["isolate"].clone()), (json!(50.0), json!(true)));
    let named = s.transparency_info_of(&[a]);
    assert_eq!((named.ids, named.opacity), (vec![a], Some(50.0)), "the named object alone, with both selected");
    assert_eq!(s.transparency_info_of(&[a, b]).opacity, None, "their opacities differ");
    assert_eq!(s.transparency_info_of(&[NodeId(u64::MAX)]).opacity, None, "no such object");
    let i = s.transparency_info();
    assert_eq!((i.opacity, i.blend, i.knockout), (None, Some(vectorcraft_color::BlendMode::Screen), Some(vectorcraft_doc::Knockout::Neutral)));
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.execute("transparency.info", &json!({})).unwrap()["opacity"], Value::Null);
    // Many targets are gathered in one walk of the tree.
    let ids: Vec<u64> = (0..12).map(|i| rect(&mut s, i as f64 * 20.0, 10.0).0).collect();
    s.execute("transparency.set", &json!({"ids": ids, "opacity": 30})).unwrap();
    let many = s.execute("transparency.info", &json!({"ids": ids})).unwrap();
    assert_eq!(many["opacity"], json!(30.0));
}

#[test]
fn named_transparency_info_defaults_without_a_document() {
    let s = Session::new();
    assert_eq!(s.transparency_info_of(&[NodeId(1)]), vectorcraft_engine::cmd::TransparencyInfo::default());
}

#[test]
fn exports_while_editing_leave_the_editing_layer_out() {
    let mut s = session();
    editing_mask(&mut s);
    let svg = |s: &mut Session| s.execute("document.serialize", &json!({"format": "svg"})).unwrap()["text"].as_str().unwrap().to_string();
    // The drawing alone: a PDF that preserves editing also carries the native document, whose ids
    // entering changed.
    let pdf = |s: &mut Session| data(&s.execute("document.export", &json!({"format": "pdf", "preserveEditing": false})).unwrap());
    let png = |s: &mut Session| data(&s.execute("document.export", &json!({"format": "png"})).unwrap());
    let (svg_editing, pdf_editing, png_editing) = (svg(&mut s), pdf(&mut s), png(&mut s));
    assert!(!svg_editing.contains("Opacity Mask Editing") && !svg_editing.contains("Opacity_Mask_Editing"));
    // Before the fix the editing layer's art was written too: the PDF would differ from the one
    // the document gives without it (same length: only the creation date may differ).
    let raw = crate::export_pdf(doc(&s), &Default::default()).unwrap();
    assert_ne!(raw.len(), pdf_editing.len(), "the editing layer would add content");
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    assert_eq!(svg(&mut s), svg_editing);
    assert_eq!(pdf(&mut s).len(), pdf_editing.len());
    assert_eq!(png(&mut s), png_editing);
}

#[test]
fn mask_flags_refuse_live_null_and_keep_saved_defaults() {
    for key in ["clip", "invert", "disabled", "linked"] {
        let mut s = session();
        let (a, m) = (rect(&mut s, 0.0, 100.0), rect(&mut s, 0.0, 50.0));
        s.execute("select.set", &json!({"ids": [a.0, m.0]})).unwrap();
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        let other = if key == "invert" { "clip" } else { "invert" };
        s.execute("transparency.setOpacityMask", &json!({"id": a.0, key: true, other: false})).unwrap();
        let params = json!({"id": a.0, key: null, other: true});
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let error = s.execute("transparency.setOpacityMask", &params).unwrap_err().to_string();
        assert!(error.contains(key), "{error}");
        assert!(s.doc().unwrap().doc == before);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        s.replay("transparency.setOpacityMask", &params).unwrap();
        let mask = mask(&s, a).unwrap();
        assert!(match key {
            "clip" => mask.clip,
            "invert" => mask.invert,
            "disabled" => mask.disabled,
            _ => mask.linked,
        });
        assert!(if other == "clip" { mask.clip } else { mask.invert });
    }
}

/// A saved document whose object (the id returned) has an opacity mask, with nothing being edited.
fn saved_with_a_mask() -> (Session, NodeId) {
    let mut s = session();
    let obj = editing_mask(&mut s);
    leave(&mut s);
    s.doc_mut().unwrap().mark_saved();
    (s, obj)
}

fn enter(s: &mut Session, obj: NodeId) {
    s.execute("transparency.editOpacityMask", &json!({"id": obj.0})).unwrap();
}

fn leave(s: &mut Session) {
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
}

fn draw(s: &mut Session) -> Value {
    s.execute("shape.ellipse", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()
}

fn dirty(s: &Session) -> bool {
    s.doc().unwrap().is_dirty()
}

fn steps(s: &Session) -> (usize, usize) {
    let h = &s.doc().unwrap().history;
    (h.undo.len(), h.redo.len())
}

/// Entering and leaving mask editing changes nothing to save: a saved document stays saved, and
/// leaving without a change takes the entering step back. Art drawn meanwhile makes the document
/// modified, also after leaving, and Undo back to the entering state makes it saved again.
#[test]
fn a_saved_document_stays_saved_while_a_mask_is_only_looked_at() {
    let (mut s, obj) = saved_with_a_mask();
    let (saved, before) = (s.doc().unwrap().doc.clone(), steps(&s));
    enter(&mut s, obj);
    assert!(!dirty(&s), "entering");
    leave(&mut s);
    assert!(!dirty(&s) && std::sync::Arc::ptr_eq(&saved, &s.doc().unwrap().doc), "leaving goes back to the document as it was");
    assert_eq!(steps(&s), before, "no step for either");
    enter(&mut s, obj);
    draw(&mut s);
    assert!(dirty(&s), "art drawn in the mask is an edit to save");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!dirty(&s), "and undone it is not");
    s.execute("edit.redo", &json!({})).unwrap();
    leave(&mut s);
    assert!(dirty(&s), "leaving keeps the document modified");
    // Saved while editing, leaving keeps it saved, and so does going back over entering and leaving.
    enter(&mut s, obj);
    s.doc_mut().unwrap().mark_saved();
    leave(&mut s);
    assert!(!dirty(&s) && doc(&s).mask_edit.is_none(), "saved while editing");
    // The last of the three is leaving the first time, after the art was drawn.
    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(!dirty(&s), "entering and leaving undone");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(dirty(&s), "the art drawn undone");
}

/// Undo after entering and leaving takes back the edit before them, and the redo steps that
/// entering cleared come back on leaving.
#[test]
fn entering_and_leaving_mask_editing_keep_the_redo_steps() {
    let (mut s, obj) = saved_with_a_mask();
    draw(&mut s);
    s.execute("edit.undo", &json!({})).unwrap();
    let before = steps(&s);
    assert!(before.1 > 0 && !dirty(&s));
    enter(&mut s, obj);
    leave(&mut s);
    assert_eq!(steps(&s), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(dirty(&s), "the ellipse is back");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!dirty(&s), "and gone again");
    // Entered again through Redo, leaving gives back the steps that the first entry cleared.
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    enter(&mut s, obj);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(doc(&s).mask_edit.is_some());
    leave(&mut s);
    assert_eq!(steps(&s), before);
}

/// Typing in progress when mask editing is entered or left is an edit to save of its own.
#[test]
fn typing_in_progress_around_mask_editing_is_an_edit_to_save() {
    for leaving in [false, true] {
        let (mut s, obj) = saved_with_a_mask();
        if leaving {
            enter(&mut s, obj);
        }
        s.begin_interaction("Typing").unwrap();
        let typed = json!({"x": 220, "y": 220, "width": 40, "height": 40});
        s.doc_mut().unwrap().interaction.as_mut().unwrap().preview = Some(("shape.rectangle".into(), typed.clone()));
        s.preview("shape.rectangle", &typed).unwrap();
        if leaving {
            leave(&mut s)
        } else {
            enter(&mut s, obj)
        }
        assert!(dirty(&s), "leaving: {leaving}");
        if !leaving {
            leave(&mut s);
            assert!(dirty(&s), "still there after leaving");
        }
    }
}

/// Previewing entering or leaving mask editing and canceling it changes neither the undo and redo
/// steps nor what leaving gives back, also after the preview ran again. It is the same with a dialog's
/// preview that another command set aside, whether that command changed the selection or was refused.
#[test]
fn canceled_previews_of_entering_and_leaving_a_mask_keep_the_history() {
    let edit = |obj: NodeId| ("transparency.editOpacityMask", json!({"id": obj.0}));
    let stop = || ("transparency.stopEditingOpacityMask", json!({}));
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Outside {
        Nothing,
        Refused,
        Deselect,
    }
    let canceled = |s: &mut Session, (cmd, params): (&str, Value), outside: Outside| {
        let (steps_before, in_mask) = (steps(s), doc(s).mask_edit.is_some());
        s.begin_interaction("Mask").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = outside != Outside::Nothing;
        for _ in 0..2 {
            s.preview(cmd, &params).unwrap();
            assert_eq!(doc(s).mask_edit.is_some(), !in_mask, "{cmd} is on show");
        }
        match outside {
            Outside::Nothing => {}
            Outside::Refused => {
                s.execute("layer.setProps", &json!({"id": u64::MAX, "name": "None"})).unwrap_err();
                assert_eq!(doc(s).mask_edit.is_some(), !in_mask, "{cmd} is on show again");
            }
            Outside::Deselect => {
                s.execute("select.none", &json!({})).unwrap();
                assert_eq!(doc(s).mask_edit.is_some(), in_mask, "{cmd} waits for the dialog's next pass");
            }
        }
        s.cancel_interaction().unwrap();
        assert_eq!((steps(s), doc(s).mask_edit.is_some()), (steps_before, in_mask), "{cmd}");
    };
    for outside in [Outside::Nothing, Outside::Refused, Outside::Deselect] {
        let (mut s, obj) = saved_with_a_mask();
        draw(&mut s);
        s.execute("edit.undo", &json!({})).unwrap();
        let before = steps(&s);
        // The entering step is in Redo, and the return it saved holds the ellipse's step.
        enter(&mut s, obj);
        s.execute("edit.undo", &json!({})).unwrap();
        canceled(&mut s, edit(obj), outside);
        s.execute("edit.redo", &json!({})).unwrap();
        canceled(&mut s, stop(), outside);
        assert!(!dirty(&s));
        leave(&mut s);
        assert_eq!(steps(&s), before, "outside: {outside:?}");
        s.execute("edit.redo", &json!({})).unwrap();
        assert!(dirty(&s), "the ellipse is back");
    }
}

/// A command that a dialog's preview was set aside for runs with the return from before the preview:
/// a save then moves it to the dated document. The preview shown again has its own return again.
#[test]
fn a_command_during_a_dialogs_preview_of_a_mask_uses_the_right_return() {
    let preview = |s: &mut Session, obj: NodeId| {
        s.begin_interaction("Mask").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        (it.dialog, it.dialog_preview) = (true, true);
        s.preview("transparency.editOpacityMask", &json!({"id": obj.0})).unwrap();
    };
    // Saved with the entering step in Redo, then entered again by Redo.
    let (mut s, obj) = saved_with_a_mask();
    draw(&mut s);
    s.execute("edit.undo", &json!({})).unwrap();
    let before = steps(&s);
    enter(&mut s, obj);
    s.execute("edit.undo", &json!({})).unwrap();
    preview(&mut s, obj);
    let was = doc(&s).metadata.modified;
    let dir = vectorcraft_testkit::TempDir::new("mask-preview-save");
    let path = dir.join("saved.vectorcraft");
    s.execute("document.save", &json!({"path": path, "modified": 1_000})).unwrap();
    // The dialog's next pass.
    s.preview("transparency.editOpacityMask", &json!({"id": obj.0})).unwrap();
    s.cancel_interaction().unwrap();
    assert_ne!(doc(&s).metadata.modified, was, "the save dated the document");
    s.execute("edit.redo", &json!({})).unwrap();
    leave(&mut s);
    assert_eq!(steps(&s), before, "saved during the preview");
    // Confirmed after a refused command.
    let (mut s, obj) = saved_with_a_mask();
    let before = steps(&s);
    preview(&mut s, obj);
    s.execute("layer.setProps", &json!({"id": u64::MAX, "name": "None"})).unwrap_err();
    s.commit_interaction().unwrap();
    assert!(doc(&s).mask_edit.is_some());
    leave(&mut s);
    assert_eq!(steps(&s), before, "the preview confirmed");
}

/// A discarded batch that enters or leaves mask editing changes neither the undo and redo steps nor
/// what leaving gives back.
#[test]
fn discarded_batches_of_entering_and_leaving_a_mask_keep_the_history() {
    let discard = |s: &mut Session, cmd: &str, params: Value| {
        let (steps_before, in_mask) = (steps(s), doc(s).mask_edit.is_some());
        s.execute("command.batch", &json!({"discard": true, "commands": [{"command": cmd, "params": params}]})).unwrap();
        assert_eq!((steps(s), doc(s).mask_edit.is_some()), (steps_before, in_mask), "{cmd}");
    };
    let (mut s, obj) = saved_with_a_mask();
    draw(&mut s);
    s.execute("edit.undo", &json!({})).unwrap();
    let before = steps(&s);
    discard(&mut s, "transparency.editOpacityMask", json!({"id": obj.0}));
    enter(&mut s, obj);
    discard(&mut s, "transparency.stopEditingOpacityMask", json!({}));
    leave(&mut s);
    assert_eq!(steps(&s), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(dirty(&s), "the ellipse is back");
}

/// Leaving an unchanged mask inside something that is then rolled back (a canceled undo group, a batch
/// that fails) brings mask editing back with the undo and redo steps it had, and leaving again gives
/// back what it gave before.
#[test]
fn rolling_back_the_exit_from_a_mask_keeps_the_history() {
    let stop = "transparency.stopEditingOpacityMask";
    let refused = json!({"command": "layer.setProps", "params": {"id": u64::MAX, "name": "None"}});
    let begin = |s: &mut Session| s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    let cancel = |s: &mut Session| s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    let failing = |s: &mut Session| s.execute("command.batch", &json!({"commands": [{"command": stop}, refused]})).unwrap_err();
    for case in ["group", "batch", "batch in a group", "batch, then a canceled group"] {
        let (mut s, obj) = saved_with_a_mask();
        draw(&mut s);
        s.execute("edit.undo", &json!({})).unwrap();
        let before = steps(&s);
        enter(&mut s, obj);
        let inside = steps(&s);
        match case {
            "group" => {
                begin(&mut s);
                leave(&mut s);
                assert!(doc(&s).mask_edit.is_none());
                cancel(&mut s);
            }
            "batch" => {
                failing(&mut s);
            }
            "batch in a group" => {
                begin(&mut s);
                failing(&mut s);
                s.execute("edit.undoGroup.end", &json!({})).unwrap();
            }
            _ => {
                begin(&mut s);
                s.execute("command.batch", &json!({"commands": [{"command": stop}]})).unwrap();
                cancel(&mut s);
            }
        }
        assert_eq!((steps(&s), doc(&s).mask_edit.is_some()), (inside, true), "{case}");
        leave(&mut s);
        assert_eq!(steps(&s), before, "{case}");
        assert!(!dirty(&s), "{case}");
    }
}

/// Entering and leaving a mask inside one undo group leaves no step, whether the group ends or is canceled.
#[test]
fn a_visit_to_a_mask_inside_an_undo_group_leaves_no_step() {
    for cancel in [false, true] {
        let (mut s, obj) = saved_with_a_mask();
        draw(&mut s);
        s.execute("edit.undo", &json!({})).unwrap();
        let before = steps(&s);
        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        enter(&mut s, obj);
        leave(&mut s);
        s.execute("edit.undoGroup.end", &json!({"cancel": cancel})).unwrap();
        assert_eq!((steps(&s), doc(&s).mask_edit.is_some(), dirty(&s)), (before, false, false), "cancel: {cancel}");
    }
}

/// Entering puts pixel-aligned mask art that a file holds off the pixel grid back on it. That changes
/// the mask, so the document has a change to save, also after an edit there is undone.
#[test]
fn entering_a_mask_whose_art_snaps_to_the_pixel_grid_is_a_change_to_save() {
    let (mut s, obj) = saved_with_a_mask();
    let st = s.doc_mut().unwrap();
    let mut extras = std::sync::Arc::make_mut(&mut st.doc).node_mut(obj).unwrap().extras_mut();
    let art = std::sync::Arc::make_mut(&mut extras.mask.as_mut().unwrap().art);
    art.transform(Affine::translate((0.3, 0.3)), true);
    art.extras_mut().pixel_aligned = true;
    drop(extras);
    st.mark_saved();
    let bounds = |s: &Session| doc(s).node(obj).unwrap().extras().mask.as_ref().unwrap().art.geometric_bounds();
    let opened = bounds(&s);
    enter(&mut s, obj);
    assert_ne!(bounds(&s), opened, "entering snapped the art");
    assert!(dirty(&s));
    draw(&mut s);
    s.execute("edit.undo", &json!({})).unwrap();
    leave(&mut s);
    assert_ne!(bounds(&s), opened);
    assert!(dirty(&s), "the snapped art is still to be saved");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(bounds(&s), opened);
    assert!(!dirty(&s));
}

/// A symbol set made with the Symbol Sprayer has its Symbol Set Density recorded by its id. Looking at a mask or
/// a symbol that holds one leaves no record for the copy on the editing layer, so the document stays saved.
#[test]
fn looking_at_a_mask_or_symbol_that_holds_a_symbol_set_keeps_the_document_saved() {
    let mut s = session();
    let swatch = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 8, "height": 8})).unwrap()["id"].clone();
    s.execute("symbol.new", &json!({"ids": [swatch], "name": "Dot"})).unwrap();
    let below = s.execute("shape.rectangle", &json!({"x": 0, "y": 100, "width": 300, "height": 100})).unwrap()["id"].clone();
    let points: Vec<Value> = (0..12).map(|i| json!([20 + i * 20, 150])).collect();
    let mut spray = || {
        s.execute("select.none", &json!({})).unwrap();
        s.execute("symbol.spray", &json!({"name": "Dot", "points": points, "radius": 10, "density": 8})).unwrap()["id"].clone()
    };
    let (in_mask, in_symbol) = (spray(), spray());
    s.execute("transparency.makeOpacityMask", &json!({"ids": [below, in_mask]})).unwrap();
    s.execute("symbol.new", &json!({"ids": [in_symbol], "name": "Dots"})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let saved = s.doc().unwrap().doc.clone();
    let recorded = saved.unknown.get(Document::SYMBOL_SET_DENSITY_KEY).cloned();
    assert!(recorded.as_ref().and_then(|r| r.as_object()).is_some_and(|r| r.len() >= 2), "both sets: {recorded:?}");
    let obj = json!({"id": below});
    let visits = [
        ("transparency.editOpacityMask", obj, "transparency.stopEditingOpacityMask"),
        ("symbol.edit", json!({"name": "Dots"}), "symbol.exitEditing"),
    ];
    for (enter, params, leave) in visits {
        s.execute(enter, &params).unwrap();
        assert!(!dirty(&s) || enter == "symbol.edit", "{enter}");
        s.execute(leave, &json!({})).unwrap();
        assert_eq!(doc(&s).unknown.get(Document::SYMBOL_SET_DENSITY_KEY), recorded.as_ref(), "{leave}");
        assert!(!dirty(&s) && std::sync::Arc::ptr_eq(&saved, &s.doc().unwrap().doc), "{leave}");
    }
}

/// An edit joined to the entering step (in an undo group) stays when mask editing is left, and a
/// batch that edits a mask is one step.
#[test]
fn edits_grouped_with_entering_mask_editing_are_kept() {
    let (mut s, obj) = saved_with_a_mask();
    let opacity = json!({"ids": [obj.0], "opacity": 40});
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    enter(&mut s, obj);
    s.execute("transparency.set", &opacity).unwrap();
    leave(&mut s);
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    assert!(doc(&s).node(obj).unwrap().opacity < 1.0 && dirty(&s));

    let (mut s, obj) = saved_with_a_mask();
    let before = steps(&s);
    let commands = json!([
        {"command": "transparency.editOpacityMask", "params": {"id": obj.0}},
        {"command": "shape.ellipse", "params": {"x": 20, "y": 20, "width": 40, "height": 40}},
        {"command": "transparency.stopEditingOpacityMask", "params": {}},
        {"command": "transparency.set", "params": opacity},
    ]);
    s.execute("command.batch", &json!({"commands": commands})).unwrap();
    assert_eq!(steps(&s).0, before.0 + 1);
    assert!(dirty(&s));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!dirty(&s) && doc(&s).mask_edit.is_none());
}

/// An undo group, a batch and a script can each enter mask editing and change other art in one step, as with
/// symbol editing. Leaving without an edit of the mask keeps that step and adds one of its own, and Undo and Redo
/// go through both. A run that only enters leaves a step that leaving takes back.
#[test]
fn leaving_a_mask_keeps_other_art_changed_in_the_step_that_entered() {
    for entered_by in ["undo group", "batch", "script"] {
        for edited in [true, false] {
            let case = format!("{entered_by}, edited {edited}");
            let (mut s, obj) = saved_with_a_mask();
            let (before, was) = (steps(&s), s.doc().unwrap().doc.clone());
            let mut calls = vec![("transparency.editOpacityMask", json!({"id": obj.0}))];
            if edited {
                calls.push(("transparency.set", json!({"ids": [obj.0], "opacity": 40})));
            }
            match entered_by {
                "undo group" => {
                    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
                    for (command, params) in &calls {
                        s.execute(command, params).unwrap();
                    }
                    s.execute("edit.undoGroup.end", &json!({})).unwrap();
                }
                "batch" => {
                    let commands: Vec<_> = calls.iter().map(|(command, params)| json!({"command": command, "params": params})).collect();
                    s.execute("command.batch", &json!({"commands": commands})).unwrap();
                }
                _ => {
                    let source: String = calls.iter().map(|(command, params)| format!("vc.run('{command}', {params});")).collect();
                    s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
                }
            }
            let editing = s.doc().unwrap().doc.clone();
            assert!(editing.mask_edit.is_some(), "{case}");
            assert_eq!(steps(&s).0, before.0 + 1, "{case}: one step");

            leave(&mut s);
            let left = s.doc().unwrap().doc.clone();
            assert!(left.mask_edit.is_none(), "{case}");
            assert_eq!(dirty(&s), edited, "{case}");
            if !edited {
                assert_eq!(steps(&s), before, "{case}: the entering step is taken back");
                continue;
            }
            assert!(left.node(obj).unwrap().opacity < 1.0, "{case}: leaving keeps the opacity");
            assert_eq!(steps(&s).0, before.0 + 2, "{case}: leaving is a step");
            for (command, state) in [("edit.undo", &editing), ("edit.undo", &was), ("edit.redo", &editing), ("edit.redo", &left)] {
                s.execute(command, &json!({})).unwrap();
                assert_eq!(s.doc().unwrap().doc, *state, "{case}: {command}");
            }
        }
    }
}

/// What a command writes on the editing layer after its edit (an add-on shape's own data) goes into
/// the mask on leaving, which is a change to save, also right after a save.
#[test]
fn leaving_mask_editing_that_writes_the_mask_is_an_edit_to_save() {
    let (mut s, obj) = saved_with_a_mask();
    enter(&mut s, obj);
    let star = s.execute("addon.shapes.star", &json!({"cx": 60, "cy": 60, "radius1": 30, "rounded": 2})).unwrap();
    let drawn = doc(&s).node(NodeId(star["id"].as_u64().unwrap())).unwrap().clone();
    s.doc_mut().unwrap().mark_saved();
    let stored = mask(&s, obj).unwrap().art.clone();
    leave(&mut s);
    let art = &mask(&s, obj).unwrap().art;
    assert!(art.children().unwrap().iter().any(|p| **p == drawn), "the star as drawn, with its own data");
    assert_eq!(dirty(&s), *art != stored);
}

/// Undo of a save made while editing, then entering again, gives the editing layer the id of the one
/// saved: leaving without a change still takes the entering step back.
#[test]
fn a_mask_editing_layer_saved_before_undo_is_not_the_one_left() {
    let (mut s, obj) = saved_with_a_mask();
    enter(&mut s, obj);
    let layer = doc(&s).mask_edit;
    s.doc_mut().unwrap().mark_saved();
    s.execute("edit.undo", &json!({})).unwrap();
    let before = steps(&s);
    enter(&mut s, obj);
    assert_eq!(doc(&s).mask_edit, layer);
    leave(&mut s);
    assert_eq!(steps(&s), before);
    assert!(!dirty(&s));
}

#[test]
fn undoing_a_new_mask_edit_after_undoing_exit_returns_to_saved_art() {
    let (mut s, obj) = saved_with_a_mask();
    enter(&mut s, obj);
    draw(&mut s);
    s.execute("edit.undo", &json!({})).unwrap();
    leave(&mut s);
    assert!(!dirty(&s));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!dirty(&s) && doc(&s).mask_edit.is_some());
    draw(&mut s);
    leave(&mut s);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(dirty(&s));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!dirty(&s), "the original mask is still saved after the previous exit left redo");
}

/// Leaving mask editing again after Undo brought it back gives the saved art again, though the
/// document saved after the first exit is still held.
#[test]
fn leaving_a_mask_again_after_undoing_the_saved_exit_stays_saved() {
    for edited_between in [false, true] {
        let (mut s, obj) = saved_with_a_mask();
        enter(&mut s, obj);
        draw(&mut s);
        leave(&mut s);
        s.doc_mut().unwrap().mark_saved();
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(!dirty(&s) && doc(&s).mask_edit.is_some());
        if edited_between {
            draw(&mut s);
            assert!(dirty(&s));
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(!dirty(&s));
        }
        leave(&mut s);
        assert!(!dirty(&s), "edited between: {edited_between}");
    }
}

/// A script that only enters mask editing is one undo step, though nothing is to be saved.
#[test]
fn a_script_that_enters_mask_editing_is_one_step() {
    let (mut s, obj) = saved_with_a_mask();
    let before = steps(&s);
    let source = format!("vc.run('transparency.editOpacityMask', {{id: {}}});", obj.0);
    s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
    assert!(doc(&s).mask_edit.is_some() && !dirty(&s));
    assert_eq!(steps(&s).0, before.0 + 1);
    leave(&mut s);
    assert_eq!(steps(&s), before, "leaving takes the script's step back");
}
