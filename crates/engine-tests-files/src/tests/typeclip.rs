//! Type that clips a group or layer keeps its clipping region and paint when outlined.

use std::sync::Arc;

use craft_geom::{Affine, Rect};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, Node, NodeKind, TextObject};
use vectorcraft_render::{Rendered, Renderer};

use crate::*;

include!("../../../engine/src/tests/support/typeclip.rs");

/// The one object clip group `mask` clips.
fn art_of(d: &Document, mask: NodeId) -> NodeId {
    let (_, mut clipped) = vectorcraft_doc::split_clipping_path(d.node(mask).unwrap().children().unwrap()).unwrap();
    clipped.next().unwrap().id
}

/// Convert All Text to Outlines, with and without the strokes, leaves a clip group of opaque art
/// looking as it did: the bars, color glyph art, strokes and frame of the type do not clip, and
/// what the type paints stays.
#[test]
fn flattening_type_that_clips_keeps_its_region_and_paint() {
    let _fonts = adding_fonts();
    let mut wrong = vec![];
    for strokes in [false, true] {
        for TypeClip { name, session: mut s, mask, .. } in type_clips() {
            let before = picture(&s.doc().unwrap().doc);
            let r = s.execute("object.flattenTransparency", &json!({"ids": [mask.0], "textToOutlines": true, "strokesToOutlines": strokes})).unwrap();
            assert_eq!(r["ids"], json!([mask.0]), "{name}: the clip group keeps its id");
            let doc = &s.doc().unwrap().doc;
            vectorcraft_testkit::invariants::check_document(doc).unwrap();
            assert!(outlined(doc.node(mask).unwrap()), "{name}");
            let mut marks = vec![];
            doc.node(mask).unwrap().walk(&mut |n| marks.extend(n.extras().clip_wrapper.then_some(n.id)));
            wrong.extend(same_look(&format!("{name}, strokes {strokes}"), &before, &picture(doc)).err());
            // Release Clipping Mask takes the clip group apart, as it did before.
            assert_eq!(marks.len(), 1, "{name}: one clip group has the mark of Make Clipping Mask");
            assert!(doc.node(marks[0]).unwrap().clips(), "{name}");
            s.execute("select.set", &json!({"ids": [marks[0].0]})).unwrap();
            s.execute("object.clippingMask.release", &json!({})).unwrap();
            assert!(s.doc().unwrap().doc.node(marks[0]).is_none(), "{name}");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The fill and stroke of a clip group itself stay inside the letters of the type that clips it,
/// and lose their overprints with Preserve Overprints off.
#[test]
fn flattening_type_that_clips_a_painted_group_keeps_the_groups_paint_inside_the_letters() {
    let _fonts = adding_fonts();
    let mut wrong = vec![];
    for TypeClip { name, session: mut s, mask } in type_clips() {
        s.edit("Paint the group", |d, _| {
            paint_group(d, mask);
            Ok(())
        })
        .unwrap();
        let before = picture(&s.doc().unwrap().doc);
        s.execute("object.flattenTransparency", &json!({"ids": [mask.0], "textToOutlines": true, "preserveOverprints": false})).unwrap();
        let doc = &s.doc().unwrap().doc;
        wrong.extend(same_look(&name, &before, &picture(doc)).err());
        let (mut own, mut overprints) = (false, false);
        doc.node(mask).unwrap().walk(&mut |n| {
            own |= n.children().is_some() && !n.appearance.items.is_empty();
            overprints |= n.appearance.items.iter().any(|i| i.overprint());
        });
        if !own || overprints {
            wrong.push(format!("{name}: own paint {own}, overprints {overprints}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Flattening the type in a repeat that clips gives the path that takes the repeat's place, and
/// the art flattened with it.
#[test]
fn flattening_type_in_a_live_object_that_clips_gives_the_region() {
    let _fonts = adding_fonts();
    for TypeClip { name, session: mut s, mask } in type_clips().into_iter().filter(|c| c.name.contains("repeat")) {
        let before = &s.doc().unwrap().doc;
        let (clip, art) = (clip_of(before, mask), art_of(before, mask).0);
        let mut text = None;
        clip.walk(&mut |n| text = text.or(matches!(n.kind, NodeKind::Text(_)).then_some(n.id.0)));
        let r = s.execute("object.flattenTransparency", &json!({"ids": [text, art], "textToOutlines": true})).unwrap();
        let region = clip_of(&s.doc().unwrap().doc, mask).id.0;
        let ids: std::collections::HashSet<u64> = r["ids"].as_array().unwrap().iter().map(|id| id.as_u64().unwrap()).collect();
        assert_eq!(ids, [region, art].into(), "{name}");
    }
}

/// Type that a clip group clips keeps its paint when that group is itself a clipping path, which it
/// is no part of.
#[test]
fn flattening_type_inside_a_clip_group_that_clips_keeps_its_paint() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let text = id(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap());
    let rect = json!({"x": 0, "y": 0, "width": 100, "height": 80});
    let inner = id(s.execute("shape.rectangle", &rect).unwrap());
    let inner = id(s.execute("object.clippingMask.make", &json!({"ids": [text, inner]})).unwrap());
    let art = id(s.execute("shape.rectangle", &rect).unwrap());
    let outer = s
        .edit("Clip by the clip group", |d, _| {
            let nodes = [d.remove(NodeId(inner))?, d.remove(NodeId(art))?];
            let outer = d.alloc_id();
            let mut group = Node::group(outer, nodes.to_vec());
            group.set_clips(true);
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(group));
            Ok(outer)
        })
        .unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [outer.0], "textToOutlines": true})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let letters = doc.node(art_of(doc, NodeId(inner))).unwrap();
    let mut painted = false;
    letters.walk(&mut |c| painted |= c.path_data().is_some() && c.appearance.items.iter().any(|i| i.is_fill()));
    assert!(outlined(letters) && painted, "{letters:#?}");
}

/// Type that is hidden or locked stays so as outlines.
#[test]
fn flattening_hidden_type_to_outlines_keeps_it_hidden_and_locked() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let text = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap());
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [text.0, rect]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.edit("Hide", |d, _| {
        let n = d.node_mut(text).unwrap();
        (n.visible, n.locked) = (false, true);
        Ok(())
    })
    .unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [group.0], "textToOutlines": true})).unwrap();
    let outlines = s.doc().unwrap().doc.node(group).unwrap().children().unwrap()[0].clone();
    assert!(outlined(&outlines));
    assert_eq!((outlines.visible, outlines.locked), (false, true));
}

/// Run Create Outlines on `id` and check that only outlines are left in the test document.
fn create_outlines(s: &mut Session, id: NodeId, name: &str) -> Vec<NodeId> {
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let r = s.execute("type.createOutlines", &json!({})).unwrap_or_else(|err| panic!("{name}: {err}"));
    let doc = &s.doc().unwrap().doc;
    vectorcraft_testkit::invariants::check_document(doc).unwrap();
    assert!(doc.layers.iter().all(|l| outlined(l)), "{name}");
    let ids: Vec<_> = r["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
    assert!(!ids.is_empty() && ids.iter().all(|id| doc.node(*id).is_some()), "{name}: {ids:?}");
    ids
}

/// The type in `d`, which holds one type object.
fn the_type(d: &Document) -> NodeId {
    let mut text = None;
    d.walk(|n| text = text.or(matches!(n.kind, NodeKind::Text(_)).then_some(n.id)));
    text.unwrap()
}

/// Create Outlines leaves a clip group or clipping layer looking as it did: the bars, strokes and
/// frame of the type do not clip, and what the type paints stays.
#[test]
fn creating_outlines_of_type_that_clips_keeps_its_region_and_paint() {
    let _fonts = adding_fonts();
    let mut wrong = vec![];
    for layer in [false, true] {
        for TypeClip { name, session: mut s, mask } in type_clips() {
            let name = format!("{name}, layer {layer}");
            let mut guide = None;
            if layer {
                s.edit("Clipping layer", |d, _| {
                    guide = Some(as_clipping_layer(d, mask));
                    Ok(())
                })
                .unwrap();
            }
            let before = picture(&s.doc().unwrap().doc);
            let target = if layer { the_type(&s.doc().unwrap().doc) } else { mask };
            create_outlines(&mut s, target, &name);
            let doc = &s.doc().unwrap().doc;
            wrong.extend(same_look(&name, &before, &picture(doc)).err());
            if layer {
                assert_eq!(doc.layers[0].children().unwrap().last().map(|n| n.id), guide, "{name}: the ruler guide stays last");
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Create Outlines leaves the text wrap of type that clips on the clipping path alone: the art of
/// what the type paints has none.
#[test]
fn creating_outlines_of_type_that_clips_keeps_its_text_wrap_on_the_clipping_path() {
    let _fonts = adding_fonts();
    let wrap = vectorcraft_doc::TextWrap { offset: 9.0, invert: false };
    let clips: Vec<_> = type_clips().into_iter().filter(|c| c.name.contains("in None")).collect();
    assert_eq!(clips.len(), 11);
    for TypeClip { name, session: mut s, mask } in clips {
        let text = the_type(&s.doc().unwrap().doc);
        s.execute("object.textWrap.make", &json!({"ids": [text.0], "offset": 9})).unwrap();
        create_outlines(&mut s, mask, &name);
        let (mut all, mut clipping) = (vec![], vec![]);
        s.doc().unwrap().doc.walk(|n| {
            all.extend(n.extras().wrap);
            if n.clips() {
                clipping.extend(n.clipping_path().and_then(|c| c.extras().wrap));
            }
        });
        assert_eq!((all, clipping), (vec![wrap], vec![wrap]), "{name}");
    }
}

/// Create Outlines on clipping type with an effect of its own leaves the clip group looking as it
/// did.
#[test]
fn creating_outlines_of_type_with_an_effect_that_clips_keeps_its_region_and_paint() {
    let _fonts = adding_fonts();
    let effects = [
        ("distort.transform", json!({"moveH": 30.0, "scaleV": 120.0})),
        ("distort.transform", json!({"moveH": 60.0, "moveV": 60.0, "random": true})),
        ("distort.roughen", json!({"size": 12.0, "relative": false, "detail": 10.0})),
        ("stylize.dropShadow", json!({"x": 12.0, "y": 12.0, "blur": 0.0})),
        ("threeD.extrude", json!({"depth": 20.0})),
    ];
    let mut wrong = vec![];
    for (effect, params) in effects {
        // Roughen and 3D can change painted type when outlined, so compare only their regions.
        let region_only = effect == "distort.roughen" || effect.starts_with("threeD");
        let clips = |c: &TypeClip| c.name.contains("in None") && (!region_only || c.name.starts_with("bars"));
        let mut cases: Vec<_> = type_clips().into_iter().filter(clips).collect();
        if effect == "distort.roughen" {
            let (session, mask) = type_clip(
                |t| {
                    bars(t);
                    let mut second = t.runs[0].clone();
                    second.text = t.runs[0].text.split_off(2);
                    second.style.tracking = 40.0;
                    t.runs.push(second);
                    t.xf *= Affine::scale_non_uniform(1.0, 1.5);
                },
                false,
                None,
                false,
            );
            cases.push(TypeClip { name: "uneven bars in two runs".into(), session, mask });
        }
        for TypeClip { name, session: mut s, mask } in cases {
            let text = the_type(&s.doc().unwrap().doc);
            s.execute("effect.apply", &json!({"ids": [text.0], "effect": effect, "params": params, "item": null})).unwrap();
            let before = picture(&s.doc().unwrap().doc);
            create_outlines(&mut s, mask, &name);
            wrong.extend(same_look(&format!("{name}, {effect} {params}"), &before, &picture(&s.doc().unwrap().doc)).err());
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn outlining_clipping_type_keeps_the_look_of_seeded_opacity_masks() {
    use vectorcraft_doc::{Appearance, AppearanceItem, Effect, FillLayer, OpacityMask};

    let _fonts = adding_fonts();
    for perspective in [false, true] {
        let (mut s, clip) = type_clip(painted, true, None, perspective);
        let label = if perspective { "projected mask" } else { "flat mask" };
        let text = the_type(&s.doc().unwrap().doc);
        s.edit("Seeded opacity mask", |d, _| {
            let effect = || Effect { id: "distort.transform".into(), params: json!({"moveH": 95.0, "random": true}), visible: true };
            let mut mask = |r: Rect| {
                let path = craft_geom::shapes::rectangle(r);
                let appearance = Appearance::basic(Paint::solid(Color::from_hex("#ffffff").unwrap()), Paint::None, 0.0);
                let mut shape = Node::path(d.alloc_id(), path, appearance);
                shape.appearance.effects.push(effect());
                OpacityMask::new(shape, true)
            };
            let mut main = mask(Rect::new(395.0, 230.0, 515.0, 520.0));
            // The available Transform still bakes when another row cannot paint.
            let mut hidden = FillLayer::new(Paint::solid(Color::BLACK));
            hidden.visible = false;
            hidden.effects.push(Effect { id: "plugin.test.engine.expandabsent".into(), params: json!({}), visible: true });
            Arc::make_mut(&mut main.art).appearance.items.push(AppearanceItem::Fill(hidden));
            let mut disabled = mask(Rect::new(400.0, 230.0, 720.0, 520.0));
            disabled.disabled = true;
            Arc::make_mut(&mut main.art).extras_mut().mask = Some(Box::new(disabled));
            d.node_mut(text).unwrap().extras_mut().mask = Some(Box::new(main));
            Ok(())
        })
        .unwrap();
        let before = picture(&s.doc().unwrap().doc);
        create_outlines(&mut s, clip, label);
        let doc = &s.doc().unwrap().doc;
        same_look(label, &before, &picture(doc)).unwrap();
        let mut kept = false;
        vectorcraft_doc::swatches::walk_with_masks(doc.node(clip).unwrap(), &mut |node| {
            if let Some(mask) = &node.extras().mask
                && mask.disabled
            {
                kept |= mask.art.appearance.effects.iter().any(|effect| effect.id == "distort.transform");
            }
        });
        assert!(kept, "{label}: the disabled nested mask stays editable");
    }
}

/// Painted clipping type on a plane with a random Transform and a missing effect is refused, and
/// the document, selection and history stay as they were.
#[test]
fn creating_outlines_of_projected_clipping_type_with_random_transform_refuses_a_missing_effect() {
    refuses_incomplete_clipping_outlines(true, "Create Outlines: Perspective geometry effects could not be applied in full; text was left editable");
}

#[test]
fn creating_outlines_of_flat_clipping_type_with_random_transform_refuses_a_missing_effect() {
    refuses_incomplete_clipping_outlines(false, "Create Outlines could not apply all clipping text effects. The text remains editable.");
}

fn refuses_incomplete_clipping_outlines(on_plane: bool, message: &str) {
    let _fonts = adding_fonts();
    let (mut s, mask) = type_clip(painted, false, None, on_plane);
    let text = the_type(&s.doc().unwrap().doc);
    s.execute("effect.apply", &json!({"ids": [text.0], "effect": "distort.transform", "params": {"moveH": 60.0, "random": true}})).unwrap();
    s.edit("Add unavailable effect", |d, _| {
        d.node_mut(text).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
            id: "plugin.missing-clipping-type-test-effect".into(),
            params: json!({}),
            visible: true,
        });
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
    let state = |s: &Session| {
        let d = s.doc().unwrap();
        (d.doc.clone(), d.selection.clone(), d.history.undo.len(), d.history.redo.len())
    };
    let before = state(&s);

    let error = s.execute("type.createOutlines", &json!({})).unwrap_err();

    assert_eq!(error.to_string(), message);
    assert_eq!(state(&s), before);
}

/// A missing effect on projected type in a clipping repeat prevents Create Outlines from
/// replacing the repeat with its fallback region.
#[test]
fn creating_outlines_of_projected_type_in_a_clipping_repeat_refuses_a_missing_effect() {
    let _fonts = adding_fonts();
    let (mut s, mask) = type_clip(bars, false, Some("repeat.grid"), true);
    let text = the_type(&s.doc().unwrap().doc);
    s.edit("Add unavailable effect", |d, _| {
        let n = d.node_mut(text).unwrap();
        assert!(n.projection().is_some());
        n.appearance.effects.push(vectorcraft_doc::Effect {
            id: "plugin.missing-clipping-type-test-effect".into(),
            params: json!({}),
            visible: true,
        });
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
    let state = |s: &Session| {
        let d = s.doc().unwrap();
        (d.doc.clone(), d.selection.clone(), d.history.undo.len(), d.history.redo.len())
    };
    let before = state(&s);

    let error = s.execute("type.createOutlines", &json!({})).unwrap_err();

    assert_eq!(error.to_string(), "Create Outlines: Perspective geometry effects could not be applied in full; text was left editable");
    assert_eq!(state(&s), before);
}

#[test]
fn creating_outlines_of_a_clipping_repeat_checks_ruby_on_every_text() {
    let _fonts = adding_fonts();
    let (mut s, mask) = type_clip(bars, false, Some("repeat.grid"), false);
    let text = the_type(&s.doc().unwrap().doc);
    let ruby_text = s
        .edit("Add text to the clipping repeat", |d, _| {
            let repeat = d.parent_of(text).unwrap();
            let mut other = d.node(text).unwrap().clone();
            other.id = d.alloc_id();
            let id = other.id;
            d.node_mut(repeat).unwrap().children_mut().unwrap().push(Arc::new(other));
            Ok(id)
        })
        .unwrap();
    s.execute("select.set", &json!({"ids": [ruby_text.0]})).unwrap();
    s.execute("type.ruby", &json!({"start": 0, "end": 1, "text": "x".repeat(210_000)})).unwrap();
    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
    let state = |s: &Session| {
        let d = s.doc().unwrap();
        (d.doc.clone(), d.selection.clone(), d.history.undo.len(), d.history.redo.len())
    };
    let before = state(&s);

    let error = s.execute("type.createOutlines", &json!({})).unwrap_err();

    assert_eq!(error.to_string(), "Create Outlines: Ruby readings were omitted by bounded layout; text was left editable");
    assert_eq!(state(&s), before);
}

/// Create Outlines and Flatten Transparency leave a clipping repeat as it was when it makes more
/// objects than live evaluation allows, since the region it clips to would miss some of them. The
/// Flattener Preview gives the error of Flatten Transparency. A hidden one does not stop the
/// flattening or its preview.
#[test]
fn outlining_type_in_a_clipping_repeat_refuses_too_many_objects() {
    use vectorcraft_doc::live::with_generation_budget;

    let _fonts = adding_fonts();
    let (mut s, mask) = type_clip(bars, false, Some("repeat.grid"), false);
    let text = the_type(&s.doc().unwrap().doc);
    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
    let state = |s: &Session| {
        let d = s.doc().unwrap();
        (d.doc.clone(), d.selection.clone(), d.history.undo.len(), d.history.redo.len())
    };
    let before = state(&s);
    let flatten = json!({"ids": [text.0], "textToOutlines": true});
    for (command, params, message) in [
        ("type.createOutlines", json!({}), "Create Outlines: the clipping path makes too many objects; text was left editable"),
        ("object.flattenTransparency", flatten.clone(), "Flatten Transparency: the blends, envelopes and repeats make too many objects"),
        ("flattener.preview", flatten, "Flatten Transparency: the blends, envelopes and repeats make too many objects"),
    ] {
        let error = with_generation_budget(1, || s.execute(command, &params)).unwrap_err();
        assert_eq!(error.to_string(), message);
        assert_eq!(state(&s), before, "{command}");
    }

    let other = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [mask.0, other]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.edit("Hide", |d, _| {
        d.node_mut(mask).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    for command in ["flattener.preview", "object.flattenTransparency"] {
        with_generation_budget(1, || s.execute(command, &json!({"ids": [group], "textToOutlines": true}))).unwrap();
    }
    assert!(s.doc().unwrap().doc.node(text).is_some(), "the hidden repeat keeps its type");

    // A visible one that clips nothing that shows gives no error in the preview or the command.
    s.edit("Show the repeat, hide the art", |d, _| {
        let mask = d.node_mut(mask).unwrap();
        mask.visible = true;
        let clip_at = mask.clipping_path_index().unwrap();
        Arc::make_mut(&mut mask.children_mut().unwrap()[1 - clip_at]).visible = false;
        Ok(())
    })
    .unwrap();
    for command in ["flattener.preview", "object.flattenTransparency"] {
        with_generation_budget(1, || s.execute(command, &json!({"ids": [group], "textToOutlines": true}))).unwrap();
        assert!(s.doc().unwrap().doc.node(text).is_some(), "{command}: the repeat keeps its type");
    }

    // A fill of the clip group or of the group around it paints the region.
    for painted in [mask, NodeId(group)] {
        s.edit("Fill", |d, _| {
            let fill = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            d.node_mut(painted).unwrap().appearance = fill.into();
            Ok(())
        })
        .unwrap();
        for command in ["flattener.preview", "object.flattenTransparency"] {
            let error = with_generation_budget(1, || s.execute(command, &json!({"ids": [group], "textToOutlines": true}))).unwrap_err();
            assert_eq!(error.to_string(), "Flatten Transparency: the blends, envelopes and repeats make too many objects", "{command}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// With strokes kept, Flatten Transparency leaves a clipping repeat that makes too many objects
/// live when the art it clips is at 0% opacity and knocks nothing out. The opacity of the repeat
/// itself does not change what it clips to.
#[test]
fn flattening_type_in_a_clipping_repeat_of_unpainted_art_keeps_it_past_the_object_limit() {
    use vectorcraft_doc::Knockout;
    use vectorcraft_doc::live::with_generation_budget;

    let _fonts = adding_fonts();
    for (case, art, repeat, knockout, strokes, kept) in [
        ("unpainted art", 0.0, 1.0, false, false, true),
        ("repeat at 0%", 1.0, 0.0, false, false, false),
        ("unpainted art that knocks out", 0.0, 1.0, true, false, false),
        ("unpainted art with strokes to outlines", 0.0, 1.0, false, true, false),
    ] {
        let (mut s, mask) = type_clip(bars, false, Some("repeat.grid"), false);
        let text = the_type(&s.doc().unwrap().doc);
        s.edit("Opacity", |d, _| {
            let layer = d.ancestry(mask).unwrap()[0];
            d.node_mut(layer).unwrap().knockout = if knockout { Knockout::On } else { Knockout::Neutral };
            let mask = d.node_mut(mask).unwrap();
            mask.opacity = art;
            let clip_at = mask.clipping_path_index().unwrap();
            Arc::make_mut(&mut mask.children_mut().unwrap()[clip_at]).opacity = repeat;
            Ok(())
        })
        .unwrap();
        let params = json!({"ids": [text.0], "textToOutlines": true, "strokesToOutlines": strokes});
        let error = with_generation_budget(1, || s.execute("object.flattenTransparency", &params)).err().map(|e| e.to_string());
        let refusal = "Flatten Transparency: the blends, envelopes and repeats make too many objects";
        assert_eq!(error.as_deref(), (!kept).then_some(refusal), "{case}");
        assert!(s.doc().unwrap().doc.node(text).is_some(), "{case}: the repeat keeps its type");
    }
}

/// A clipping container's geometry effect reshapes the letters of its mask, hidden or shown, painted
/// or not, and the separate stroke contours of an unevenly scaled hidden mask. The underline and
/// strikethrough bars of the mask are no part of what it clips to.
#[test]
fn creating_outlines_of_type_keeps_the_region_reshaped_by_its_clipping_container() {
    let _fonts = adding_fonts();
    let cases: [(bool, &str, Change, bool); 8] = [
        (false, "bars", bars, false),
        (true, "bars", bars, false),
        (false, "painted", painted, false),
        (true, "painted", painted, false),
        (false, "painted", painted, true),
        (true, "painted", painted, true),
        (false, "uneven", uneven, true),
        (true, "uneven", uneven, true),
    ];
    for (layer, kind, change, hidden) in cases {
        let (mut s, mask) = type_clip(change, false, None, false);
        let holder = if layer {
            s.edit("Clipping layer", |d, _| {
                as_clipping_layer(d, mask);
                Ok(d.layers[0].id)
            })
            .unwrap()
        } else {
            mask
        };
        let text = the_type(&s.doc().unwrap().doc);
        s.execute(
            "effect.apply",
            &json!({"ids": [holder.0], "effect": "distort.transform", "params": {"moveV": 15.0, "scaleV": 120.0}, "item": null}),
        )
        .unwrap();
        if hidden {
            s.edit("Hide", |d, _| {
                d.node_mut(text).unwrap().visible = false;
                Ok(())
            })
            .unwrap();
        }
        let doc = &s.doc().unwrap().doc;
        let before = picture(doc);
        let name = format!("clipping {} with Transform, {kind}, hidden {hidden}", if layer { "layer" } else { "group" });
        if kind == "bars" || hidden {
            let mut without_bars = Document::clone(doc);
            let NodeKind::Text(t) = &mut without_bars.node_mut(text).unwrap().kind else { panic!("clipping type") };
            for r in &mut t.runs {
                (r.style.underline, r.style.strikethrough) = (false, false);
            }
            t.cached_bounds = None;
            same_look(&format!("{name}, without its bars"), &before, &picture(&without_bars)).unwrap();
        }
        let selection = if hidden && !layer { holder } else { text };
        let ids = create_outlines(&mut s, selection, &name);
        let doc = &s.doc().unwrap().doc;
        if hidden {
            assert!(ids.iter().all(|id| !doc.node(*id).unwrap().visible), "{name}");
        }
        same_look(&name, &before, &picture(doc)).unwrap();
        if !layer && kind == "painted" && !hidden {
            let wrapper = doc.node(holder).unwrap();
            let bounds = wrapper.clip_paint_bounds().unwrap();
            let inner = bounds.clip;
            assert!(!bounds.paint.is_empty() && bounds.paint.iter().all(|id| wrapper.children().unwrap().iter().any(|part| part.id == *id)));
            s.edit("Set opacity", |d, _| {
                d.node_mut(inner).unwrap().opacity = 0.75;
                Ok(())
            })
            .unwrap();
            s.execute("select.set", &json!({"ids": [inner.0]})).unwrap();
            s.execute("object.clippingMask.release", &json!({})).unwrap();
            assert!(!s.doc().unwrap().doc.node(inner).unwrap().clips());
            s.edit("Clip again", |d, _| {
                d.node_mut(inner).unwrap().set_clips(true);
                Ok(())
            })
            .unwrap();
            assert!(s.doc().unwrap().doc.node(holder).unwrap().extras().clip_paint_bounds.is_none());
        }
    }
}

/// Grouping the separated paint must keep it outside the clipping holder's geometry-effect bounds.
#[test]
fn grouping_separated_clipping_paint_keeps_the_reference_bounds() {
    let _fonts = adding_fonts();
    for layer in [false, true] {
        let (mut s, mask) = type_clip(painted, false, None, false);
        let holder = if layer {
            s.edit("Clipping layer", |d, _| {
                as_clipping_layer(d, mask);
                Ok(d.layers[0].id)
            })
            .unwrap()
        } else {
            mask
        };
        let text = the_type(&s.doc().unwrap().doc);
        s.execute(
            "effect.apply",
            &json!({"ids": [holder.0], "effect": "distort.transform", "params": {"moveV": 15.0, "scaleV": 120.0}, "item": null}),
        )
        .unwrap();
        create_outlines(&mut s, text, "outlined clipping paint");
        let doc = &s.doc().unwrap().doc;
        let bounds = doc.node(holder).unwrap().clip_paint_bounds().unwrap();
        let clip = bounds.clip;
        let paint = bounds.paint.clone();
        assert!(!paint.is_empty());
        // Group one paint object in place, avoiding any change in paint order.
        let original = paint[0];
        let before = picture(doc);
        s.execute("select.set", &json!({"ids": [original.0]})).unwrap();
        let result = s.execute("object.group", &json!({})).unwrap();
        let grouped = NodeId(result["id"].as_u64().unwrap());
        let doc = &s.doc().unwrap().doc;
        let new_bounds = doc.node(holder).unwrap().clip_paint_bounds().unwrap();
        assert_eq!(new_bounds.clip, clip);
        assert!(new_bounds.excludes_node(doc.node(grouped).unwrap()));
        assert!(new_bounds.excludes(original));
        same_look("grouped separated clipping paint", &before, &picture(doc)).unwrap();
        let holder_node = doc.node(holder).unwrap();
        let group_index = holder_node.children().unwrap().iter().position(|child| child.id == grouped).unwrap();
        let copy = Document::clone(doc).reid(holder_node);
        let copy_group = &copy.children().unwrap()[group_index];
        let copied_paint = copy_group.children().unwrap()[0].id;
        let copied_bounds = copy.clip_paint_bounds().unwrap();
        assert_ne!(copied_paint, original);
        assert!(copied_bounds.excludes(copied_paint));
        assert!(copied_bounds.excludes_node(copy_group));
        assert!(!copied_bounds.excludes(original));
        // Ungrouping before any ordinary artwork enters the group preserves its look as well.
        s.execute("object.ungroup", &json!({})).unwrap();
        same_look("ungrouped paint-only group", &before, &picture(&s.doc().unwrap().doc)).unwrap();
        s.execute("select.set", &json!({"ids": [original.0]})).unwrap();
        let grouped = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        let ordinary = NodeId(s.execute("shape.rectangle", &json!({"x": 580, "y": 480, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap());
        s.edit("Add ordinary art to the group", |d, _| {
            let ordinary = d.remove(ordinary)?;
            d.insert(Some(grouped), usize::MAX, (*ordinary).clone())?;
            Ok(())
        })
        .unwrap();
        let doc = &s.doc().unwrap().doc;
        let new_bounds = doc.node(holder).unwrap().clip_paint_bounds().unwrap();
        assert!(!new_bounds.excludes_node(doc.node(grouped).unwrap()), "ordinary art must count");
        s.execute("select.set", &json!({"ids": [grouped.0]})).unwrap();
        s.execute("object.ungroup", &json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let restored = doc.node(holder).unwrap().clip_paint_bounds().unwrap();
        assert!(restored.excludes(original));
        assert!(!restored.excludes(grouped));
        assert!(!restored.excludes(ordinary), "ungrouped ordinary art must count");
    }
}

/// Offset Path of a clip group whose clipping type paints: the offsets of the separated paint stay
/// outside the bounds the group's effect measures, as that paint does, also when the paint is in a
/// see-through group, which takes the offsets inside it, and when only the paint is selected.
#[test]
fn offsets_of_separated_clipping_paint_keep_the_reference_bounds() {
    let _fonts = adding_fonts();
    for (grouped, direct) in [(false, false), (false, true), (true, false), (true, true)] {
        let name = format!("grouped {grouped}, selected directly {direct}");
        let (mut s, holder) = type_clip(painted, false, None, false);
        let text = the_type(&s.doc().unwrap().doc);
        let params = json!({"moveV": 15.0, "scaleV": 120.0});
        s.execute("effect.apply", &json!({"ids": [holder.0], "effect": "distort.transform", "params": params, "item": null})).unwrap();
        create_outlines(&mut s, text, "outlined clipping paint");
        let mut paint = s.doc().unwrap().doc.node(holder).unwrap().clip_paint_bounds().unwrap().paint[0];
        if grouped {
            s.execute("select.set", &json!({"ids": [paint.0]})).unwrap();
            let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
            s.edit("See-through paint", |d, _| {
                d.node_mut(group).unwrap().opacity = 0.5;
                Ok(())
            })
            .unwrap();
            paint = group;
        }
        let selected = if direct { paint } else { holder };
        s.execute("select.set", &json!({"ids": [selected.0]})).unwrap();
        s.execute("object.path.offsetPath", &json!({"offset": 2})).unwrap();
        let st = s.doc().unwrap();
        let node = st.doc.node(holder).unwrap();
        let bounds = node.clip_paint_bounds().unwrap();
        // Everything beside the clip group is separated paint or an offset of it.
        let beside: Vec<_> = node.children().unwrap().iter().filter(|c| c.id != bounds.clip).collect();
        let mut new = 0;
        for c in &beside {
            c.walk(&mut |n| new += usize::from(st.selection.objects.contains(&n.id)));
        }
        assert!(new > 0, "{name}: the separated paint has offsets");
        let measured: Vec<_> = beside.iter().filter(|c| !bounds.excludes_node(c)).map(|c| c.id).collect();
        assert_eq!(measured, [], "{name}");
    }
}

/// Traps of the separated paint of clipping type go above it, and stay outside the bounds the group's
/// effect measures as that paint does. The strokes of type scaled unevenly are filled shapes, whose
/// edges meet the clipped art; those of other type make no traps, and the art covers its fill.
#[test]
fn traps_of_separated_clipping_paint_keep_the_reference_bounds() {
    let _fonts = adding_fonts();
    let (mut s, holder) = type_clip(uneven, false, None, false);
    let text = the_type(&s.doc().unwrap().doc);
    let params = json!({"moveV": 15.0, "scaleV": 120.0});
    s.execute("effect.apply", &json!({"ids": [holder.0], "effect": "distort.transform", "params": params, "item": null})).unwrap();
    create_outlines(&mut s, text, "outlined clipping paint");
    s.execute("select.set", &json!({"ids": [holder.0]})).unwrap();
    s.execute("object.pathfinder.trap", &json!({"thickness": 2})).unwrap();
    let st = s.doc().unwrap();
    let node = st.doc.node(holder).unwrap();
    let bounds = node.clip_paint_bounds().unwrap();
    let top = node.children().unwrap().last().unwrap();
    assert_eq!(st.selection.objects, [top.id], "the traps are the group's topmost member");
    assert!(bounds.excludes_node(top));
}

/// Roughen on a union mask keeps using the contour order of each text run after outlining.
#[test]
fn creating_outlines_of_type_in_a_roughened_union_mask_keeps_its_region() {
    let _fonts = adding_fonts();
    let (mut s, mask) = type_clip(bars, false, Some("group"), false);
    let group = clip_of(&s.doc().unwrap().doc, mask).id;
    s.edit("Clip by union", |d, _| {
        d.node_mut(group).unwrap().extras_mut().clip_intersect = false;
        Ok(())
    })
    .unwrap();
    s.execute(
        "effect.apply",
        &json!({"ids": [group.0], "effect": "distort.roughen", "params": {"size": 8.0, "relative": false, "detail": 10.0}, "item": null}),
    )
    .unwrap();
    let before = picture(&s.doc().unwrap().doc);
    create_outlines(&mut s, mask, "union mask with Roughen");
    same_look("union mask with Roughen", &before, &picture(&s.doc().unwrap().doc)).unwrap();
}

/// The effects of a group that clips by union reshape the letters, which clip without their bars.
#[test]
fn creating_outlines_of_type_in_a_group_with_geometry_effects_keeps_its_region() {
    let _fonts = adding_fonts();
    let clips =
        |c: &TypeClip| matches!(c.name.as_str(), "bars, in Some(\"group\"), perspective false" | "painted, in Some(\"group\"), perspective false");
    for TypeClip { name, session: mut s, mask } in type_clips().into_iter().filter(clips) {
        let group = clip_of(&s.doc().unwrap().doc, mask).id;
        s.edit("Clip by union", |d, _| {
            d.node_mut(group).unwrap().extras_mut().clip_intersect = false;
            Ok(())
        })
        .unwrap();
        s.execute(
            "effect.apply",
            &json!({"ids": [group.0], "effect": "distort.transform", "params": {"moveV": 30.0, "scaleV": 120.0}, "item": null}),
        )
        .unwrap();
        let before = picture(&s.doc().unwrap().doc);
        create_outlines(&mut s, mask, &name);
        same_look(&name, &before, &picture(&s.doc().unwrap().doc)).unwrap();
    }
}

/// Effects on a group that clips by overlap reshape the glyph outlines without bars.
#[test]
fn creating_outlines_of_type_in_an_overlap_group_with_geometry_effects_keeps_its_region() {
    let _fonts = adding_fonts();
    for nested in [false, true] {
        let (mut s, mask) = type_clip(bars, false, Some("group"), false);
        let group = clip_of(&s.doc().unwrap().doc, mask).id;
        s.edit("Clip by overlap", |d, _| {
            let path = craft_geom::shapes::rectangle(Rect::new(400.0, 250.0, 700.0, 500.0));
            let rect = Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::basic(Paint::None, Paint::None, 0.0));
            let n = d.node_mut(group).unwrap();
            n.children_mut().unwrap().push(Arc::new(rect));
            n.extras_mut().clip_intersect = true;
            assert!(n.clips_by_overlap());
            Ok(())
        })
        .unwrap();
        s.execute(
            "effect.apply",
            &json!({"ids": [group.0], "effect": "distort.transform", "params": {"moveV": 30.0, "scaleV": 120.0}, "item": null}),
        )
        .unwrap();
        if nested {
            s.edit("Nest overlap group", |d, _| {
                let outer = d.alloc_id();
                let holder = d.node_mut(mask).unwrap();
                let clip_at = holder.clipping_path_index().unwrap();
                let clip = &mut holder.children_mut().unwrap()[clip_at];
                Arc::make_mut(clip).set_clipping_path(false);
                let mut n = Node::group(outer, vec![clip.clone()]);
                n.set_clipping_path(true);
                n.appearance.effects = clip.appearance.effects.clone();
                *clip = Arc::new(n);
                Ok(())
            })
            .unwrap();
        }
        let name = format!("overlap bars, nested {nested}");
        let before = picture(&s.doc().unwrap().doc);
        create_outlines(&mut s, mask, &name);
        same_look(&name, &before, &picture(&s.doc().unwrap().doc)).unwrap();
    }
}

/// The inline graphics of clipping type do not change the region that its effects give it, and stay
/// as art when it paints.
#[test]
fn creating_outlines_of_clipping_type_with_an_inline_graphic_keeps_its_region() {
    /// Without the bars, only the graphic draws beside spaces.
    fn unbarred(t: &mut TextObject) {
        painted(t);
        without_bars(t);
    }
    let _fonts = adding_fonts();
    let with_inline = |change: Change, characters: &str| {
        let (mut s, mask) = type_clip(change, false, None, false);
        let text = the_type(&s.doc().unwrap().doc);
        s.execute("text.setText", &json!({"ids": [text.0], "text": characters})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 60, "height": 90})).unwrap()["id"].as_u64().unwrap();
        s.execute("symbol.new", &json!({"ids": [id], "name": "Box"})).unwrap();
        s.execute("text.insertInline", &json!({"id": text.0, "at": 2, "symbol": "Box"})).unwrap();
        (s, mask, text)
    };
    let (mut s, mask, text) = with_inline(bars, "HE O");
    s.execute("effect.apply", &json!({"ids": [text.0], "effect": "distort.transform", "params": {"scaleV": 60.0}, "item": null})).unwrap();
    let before = picture(&s.doc().unwrap().doc);
    create_outlines(&mut s, mask, "bars");
    same_look("bars", &before, &picture(&s.doc().unwrap().doc)).unwrap();

    let cases: [(&str, Change, &str); _] = [("painted", painted, "HE O"), ("only spaces beside the graphic", unbarred, "    ")];
    for (what, change, characters) in cases {
        let (mut s, mask, _) = with_inline(change, characters);
        create_outlines(&mut s, mask, what);
        let mut instances = 0;
        s.doc().unwrap().doc.node(mask).unwrap().walk(&mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
        assert_ne!(instances, 0, "{what}");
    }
}

/// Clipping type that Edit Text shows flat is outlined where it clips once Edit Text ends.
#[test]
fn creating_outlines_of_clipping_type_during_edit_text_clips_on_its_plane() {
    let _fonts = adding_fonts();
    for TypeClip { name, session: mut s, mask } in type_clips().into_iter().filter(|c| c.name.contains("in None, perspective true")) {
        let before = picture(&s.doc().unwrap().doc);
        let text = the_type(&s.doc().unwrap().doc);
        s.execute("perspective.editText", &json!({"id": text.0})).unwrap();
        create_outlines(&mut s, mask, &name);
        same_look(&name, &before, &picture(&s.doc().unwrap().doc)).unwrap();
    }
}

/// Type in a repeat that clips, selected on its own, gives a selection of the region that takes the
/// repeat's place, next to the other selected art.
#[test]
fn creating_outlines_of_type_in_a_repeat_that_clips_selects_its_region() {
    let _fonts = adding_fonts();
    let TypeClip { session: mut s, mask, .. } = type_clips().into_iter().find(|c| c.name.contains("repeat")).unwrap();
    let doc = Document::clone(&s.doc().unwrap().doc);
    let art = art_of(&doc, mask);
    s.execute("select.set", &json!({"ids": [the_type(&doc).0, art.0]})).unwrap();
    let r = s.execute("type.createOutlines", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let region = clip_of(&st.doc, mask).id;
    assert_eq!(r["ids"], json!([region.0]));
    let (mut selected, mut want) = (st.selection.objects.clone(), [region, art]);
    selected.sort();
    want.sort();
    assert_eq!(selected, want);
}

/// Painted frame of a thread that clips: its outlines leave the thread, and the other frame keeps
/// its text.
#[test]
fn creating_outlines_of_a_threaded_frame_that_clips_leaves_the_thread() {
    let _fonts = adding_fonts();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running past the first frame. ".repeat(3);
    let a = id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 60}})).unwrap());
    let b = id(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let art = id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 160, "height": 80})).unwrap());
    let mask = NodeId(id(s.execute("object.clippingMask.make", &json!({"ids": [a, art]})).unwrap()));
    let clip = clip_of(&s.doc().unwrap().doc, mask).id;
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [clip.0]})).unwrap();
    let text = |s: &Session| match &s.doc().unwrap().doc.node(NodeId(b)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("the second frame"),
    };
    let flowed = text(&s);
    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();
    assert!(outlined(s.doc().unwrap().doc.node(mask).unwrap()));
    assert_eq!(text(&s), flowed);
    assert!(s.doc().unwrap().doc.text_threads.is_empty(), "{:?}", s.doc().unwrap().doc.text_threads);
}

/// Outlining the second frame of a thread that clips preserves its continued paragraph's layout.
#[test]
fn creating_outlines_of_a_continued_paragraph_that_clips_keeps_its_layout() {
    let _fonts = adding_fonts();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running past the first frame. ".repeat(3);
    let a = id(s.execute("text.create", &json!({"x": 400, "y": 250, "text": story, "size": 18, "area": {"width": 150, "height": 60}})).unwrap());
    let art = id(s.execute("shape.rectangle", &json!({"x": 520, "y": 330, "width": 180, "height": 170})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [art]})).unwrap();
    let b = id(s.execute("shape.rectangle", &json!({"x": 400, "y": 330, "width": 300, "height": 170})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "firstLineIndent": 40})).unwrap();
    let mask = NodeId(id(s.execute("object.clippingMask.make", &json!({"ids": [art, b]})).unwrap()));
    let clip = clip_of(&s.doc().unwrap().doc, mask).id;
    assert_eq!(clip, NodeId(b));
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [clip.0]})).unwrap();
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(clip).unwrap().kind else { panic!("the second frame") };
    assert!(t.first_para_continues && !t.plain_text().is_empty());
    let before = picture(&s.doc().unwrap().doc);
    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(outlined(doc.node(mask).unwrap()));
    same_look("continued paragraph", &before, &picture(doc)).unwrap();
}

/// Underlined clipping type becomes a clipping path with a path per letter, the letters unpainted,
/// and the type selected on its own gives a selection of its pieces. One undo brings it back.
#[test]
fn creating_outlines_of_clipping_type_keeps_a_path_per_letter_and_selects_the_pieces() {
    let _fonts = adding_fonts();
    let TypeClip { session: mut s, mask, .. } = type_clips().into_iter().find(|c| c.name.starts_with("painted, in None")).unwrap();
    let before = Document::clone(&s.doc().unwrap().doc);
    let ids = create_outlines(&mut s, the_type(&before), "painted");
    let st = s.doc().unwrap();
    let (mut selected, mut want) = (st.selection.objects.clone(), ids.clone());
    selected.sort();
    want.sort();
    assert_eq!(selected, want);
    let clips: Vec<_> = ids.iter().filter_map(|id| st.doc.node(*id)).filter(|n| n.is_clipping_path()).collect();
    let [clip] = clips.as_slice() else { panic!("one clipping path: {clips:?}") };
    let letters = clip.children().expect("a group of letters");
    assert_eq!(letters.len(), 3, "H, E and O");
    assert!(letters.iter().all(|l| l.appearance.items.iter().all(|i| i.paint().is_none())));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(mask), before.node(mask));
}

/// Painted type in a group that clips becomes letters without fill or stroke, and the clip group
/// looks as it did.
#[test]
fn creating_outlines_of_painted_type_in_a_group_that_clips_gives_unpainted_letters() {
    let _fonts = adding_fonts();
    let TypeClip { name, session: mut s, mask } =
        type_clips().into_iter().find(|c| c.name == "painted, in Some(\"group\"), perspective false").unwrap();
    let before = picture(&s.doc().unwrap().doc);
    create_outlines(&mut s, mask, &name);
    let doc = &s.doc().unwrap().doc;
    let clip = clip_of(doc, mask);
    assert!(clip.is_clipping_path(), "{name}");
    let mut paths = 0;
    clip.walk(&mut |n| {
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            paths += 1;
            assert!(!n.appearance.items.iter().any(|i| !i.paint().is_none()), "{name}: {:?}", n.appearance);
        }
    });
    assert!(paths >= 3, "{name}: a path per letter, {paths}");
    same_look(&name, &before, &picture(doc)).unwrap();
}

/// Hidden, locked clipping type goes on clipping and its pieces, the frame included, stay hidden
/// and locked.
#[test]
fn creating_outlines_of_hidden_clipping_type_keeps_its_pieces_hidden_and_locked() {
    let _fonts = adding_fonts();
    for TypeClip { name, session: mut s, mask } in type_clips().into_iter().filter(|c| c.name.contains("in None") && c.name.contains("false")) {
        let text = the_type(&s.doc().unwrap().doc);
        s.edit("Hide", |d, _| {
            let n = d.node_mut(text).unwrap();
            (n.visible, n.locked) = (false, true);
            Ok(())
        })
        .unwrap();
        let before = picture(&s.doc().unwrap().doc);
        let ids = create_outlines(&mut s, mask, &name);
        let doc = &s.doc().unwrap().doc;
        assert!(ids.iter().filter_map(|id| doc.node(*id)).all(|n| !n.visible && n.locked), "{name}");
        // The clip, the fills and the strokes, then the frame.
        let pieces = if name.starts_with("framed") { 4 } else { 1 };
        assert!(ids.len() >= pieces, "{name}: {ids:?}");
        same_look(&name, &before, &picture(doc)).unwrap();
    }
}

/// Clipping type without letters shows nothing of what it clips, with an effect or without, and
/// neither do its outlines. The frame it paints stays.
#[test]
fn creating_outlines_of_clipping_type_without_letters_keeps_the_art_hidden() {
    let _fonts = adding_fonts();
    let empty = |c: &TypeClip| c.name.starts_with("bars, in None") || c.name.starts_with("framed, in None");
    let clips = || type_clips().into_iter().filter(empty);
    for (TypeClip { name, session: mut s, mask }, effect) in clips().map(|c| (c, false)).chain(clips().map(|c| (c, true))) {
        let text = the_type(&s.doc().unwrap().doc);
        s.execute("text.setText", &json!({"ids": [text.0], "text": "  "})).unwrap();
        if effect {
            s.execute("effect.apply", &json!({"ids": [text.0], "effect": "distort.transform", "params": {"moveH": 30.0}, "item": null})).unwrap();
            s.edit("Frame effect", |d, _| {
                let n = d.node_mut(text).unwrap();
                let effects = n.appearance.effects.clone();
                if let NodeKind::Text(t) = &mut n.kind
                    && let Some(frame) = &mut t.type_path_paint
                {
                    frame.effects = effects;
                }
                Ok(())
            })
            .unwrap();
        }
        let art = art_of(&s.doc().unwrap().doc, mask);
        let before = picture(&s.doc().unwrap().doc);
        create_outlines(&mut s, mask, &name);
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(art).is_some() && !doc.node(art).unwrap().is_clipping_path(), "{name}");
        same_look(&name, &before, &picture(doc)).unwrap();
    }
}

/// Outlines of clipping type without letters that paints only its frame, with an effect that reshapes it
/// and Crop Marks, keep the frame below the hidden art and the marks above it.
#[test]
fn creating_outlines_of_clipping_type_without_letters_keeps_its_crop_marks_over_its_frame() {
    fn only_frame(t: &mut TextObject) {
        framed(t);
        for r in &mut t.runs {
            (r.style.fill, r.style.stroke) = (Paint::None, Paint::None);
        }
    }
    let _fonts = adding_fonts();
    let (mut s, mask) = type_clip(only_frame, true, None, false);
    let text = the_type(&s.doc().unwrap().doc);
    s.execute("text.setText", &json!({"ids": [text.0], "text": "  "})).unwrap();
    for (effect, params) in [("distort.transform", json!({"moveH": 30.0})), ("cropMarks", json!({}))] {
        s.execute("effect.apply", &json!({"ids": [text.0], "effect": effect, "params": params, "item": null})).unwrap();
    }
    let before = picture(&s.doc().unwrap().doc);
    create_outlines(&mut s, mask, "only the frame");
    let doc = &s.doc().unwrap().doc;
    same_look("only the frame", &before, &picture(doc)).unwrap();
    let art = doc.node(mask).unwrap().children().unwrap();
    let marked = |n: &Node| {
        let mut marked = false;
        n.walk(&mut |c| marked |= c.appearance.has_crop_marks());
        marked
    };
    let pieces: Vec<(bool, bool)> = art.iter().map(|c| (c.clips(), marked(c))).collect();
    assert_eq!(pieces, [(false, false), (true, false), (false, true)], "the frame, the clip group and the marks, bottom to top");
}

/// Outlines of painted clipping type with an effect that reshapes it and Crop Marks have the marks on
/// the art over the clip group and not on the clipping path.
#[test]
fn creating_outlines_of_reshaped_clipping_type_moves_its_crop_marks_off_the_clipping_path() {
    let _fonts = adding_fonts();
    let (mut s, mask) = type_clip(painted, false, None, false);
    let text = the_type(&s.doc().unwrap().doc);
    for (effect, params) in [("distort.transform", json!({"moveH": 30.0})), ("cropMarks", json!({}))] {
        s.execute("effect.apply", &json!({"ids": [text.0], "effect": effect, "params": params, "item": null})).unwrap();
    }
    create_outlines(&mut s, mask, "painted");
    let marked = |n: &Node| {
        let mut marked = false;
        n.walk(&mut |c| marked |= c.appearance.has_crop_marks());
        marked
    };
    let art = s.doc().unwrap().doc.node(mask).unwrap().children().unwrap();
    let pieces: Vec<(bool, bool)> = art.iter().map(|c| (c.clips(), marked(c))).collect();
    assert_eq!(pieces, [(true, false), (false, true)], "the clip group and the strokes with the marks, bottom to top");
}

/// A clip group of a blue rectangle whose clipping path is the group of two threaded frames of type with `change`, painting as
/// its members do ([`vectorcraft_doc::NodeExtras::clip_pieces`]): the session, the clip group and the frames.
fn story_clip(change: Change) -> (Session, NodeId, [NodeId; 2]) {
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    // Make Clipping Mask clips to the topmost object: the rectangle goes below the frames.
    let art = id(s.execute("shape.rectangle", &json!({"x": 430, "y": 240, "width": 200, "height": 90})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [art]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [art]})).unwrap();
    let area = json!({"x": 400, "y": 250, "text": "HEO HEO HEO", "size": 48, "area": {"width": 140, "height": 70}});
    let a = id(s.execute("text.create", &area).unwrap());
    let b = id(s.execute("shape.rectangle", &json!({"x": 560, "y": 250, "width": 140, "height": 70})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let story = NodeId(id(s.execute("object.group", &json!({})).unwrap()));
    let mask = NodeId(id(s.execute("object.clippingMask.make", &json!({"ids": [art, story.0]})).unwrap()));
    let frames = [NodeId(a), NodeId(b)];
    s.edit("Painted story", |d, _| {
        let story = d.node_mut(story).unwrap();
        story.extras_mut().clip_intersect = false;
        story.extras_mut().clip_pieces = true;
        for frame in frames {
            let Some(NodeKind::Text(t)) = d.node_mut(frame).map(|n| &mut n.kind) else { panic!("type") };
            change(t);
            t.cached_bounds = None;
        }
        Ok(())
    })
    .unwrap();
    (s, mask, frames)
}

/// The selection tools pick a frame of a story that clips on the frame's edge, where no letter shows the
/// clipped art, and find the art below after it. Other tools find only the art below.
#[test]
fn a_frame_of_a_story_that_clips_is_picked_on_its_edge() {
    use vectorcraft_doc::hit::{HitOptions, leaves_at};

    let (mut s, _, [first, _]) = story_clip(|_| ());
    let below = s.execute("shape.rectangle", &json!({"x": 380, "y": 300, "width": 200, "height": 40})).unwrap();
    let below = NodeId(below["id"].as_u64().unwrap());
    s.execute("object.arrange.sendToBack", &json!({"ids": [below.0]})).unwrap();
    let edge = craft_geom::Point::new(470.0, 320.0);
    let picked = [true, false].map(|clip_outlines| {
        let opt = HitOptions { clip_outlines, tol: 1.0, ..Default::default() };
        leaves_at(&s.doc().unwrap().doc, edge, opt).iter().map(|h| h.leaf).collect::<Vec<_>>()
    });
    assert_eq!(picked, [vec![first, below], vec![below]]);
}

/// The stroke of a path that clips together with type is hit past the path, where it paints.
#[test]
fn the_stroke_of_a_path_beside_type_that_clips_is_hit_outside_the_path() {
    use vectorcraft_doc::hit::{HitOptions, hit_test};

    let (mut s, mask, _) = story_clip(painted);
    let path = s.execute("shape.rectangle", &json!({"x": 600, "y": 340, "width": 80, "height": 40})).unwrap();
    let path = NodeId(path["id"].as_u64().unwrap());
    s.execute("paint.setStroke", &json!({"color": "#ff0000", "ids": [path.0]})).unwrap();
    s.execute("stroke.set", &json!({"weight": 8, "ids": [path.0]})).unwrap();
    s.edit("Clip by the path too", |d, _| {
        let path = d.remove(path)?;
        let story = d.node(mask).unwrap().clipping_path().unwrap().id;
        d.node_mut(story).unwrap().children_mut().unwrap().push(path);
        Ok(())
    })
    .unwrap();
    let at = |y: f64| hit_test(&s.doc().unwrap().doc, craft_geom::Point::new(640.0, y), HitOptions::default()).map(|h| h.leaf);
    assert_eq!([at(338.0), at(330.0)], [Some(path), None], "on the stroke, and past it");
}

/// A story that clips, with a path in front of the first frame and a point on both strokes
/// outside the clipping region.
fn overlapping_clip_strokes() -> (Session, NodeId, [NodeId; 2], craft_geom::Point) {
    use craft_geom::{Point, Shape as _};

    let (mut s, mask, [first, _]) = story_clip(|t| {
        for r in &mut t.runs {
            (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::BLACK), 8.0);
        }
    });
    let d = &s.doc().unwrap().doc;
    let story = d.node(mask).unwrap().clipping_path().unwrap().id;
    let (letters, _) = vectorcraft_render::effects::clip_outline(d.node(first).unwrap()).unwrap();
    let bounds = letters.bounding_box();
    let p = (0..100)
        .map(|i| Point::new(bounds.x0 + bounds.width() * f64::from(i) / 100.0, bounds.y0 - 1.0))
        .find(|p| craft_geom::hit::stroke_contains(&letters, 0.0, 2.0, *p))
        .unwrap();
    let shape = craft_geom::shapes::rectangle(Rect::new(p.x - 10.0, p.y + 2.0, p.x + 10.0, p.y + 12.0));
    let path = s
        .edit("Add a stroke beside the letters", |d, _| {
            let path = d.alloc_id();
            let piece = Node::path(path, shape, vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0));
            d.node_mut(story).unwrap().children_mut().unwrap().push(Arc::new(piece));
            Ok(path)
        })
        .unwrap();
    (s, story, [first, path], p)
}

/// Overlapping strokes of a path and type are picked in the order the pieces paint.
#[test]
fn clicks_pick_overlapping_clipping_strokes_in_member_order() {
    use vectorcraft_doc::hit::{HitOptions, hit_test_passing};

    let (mut s, story, [text, path], p) = overlapping_clip_strokes();
    let hit = |s: &Session, skip| {
        let opt = HitOptions { tol: 0.5, ..Default::default() };
        hit_test_passing(&s.doc().unwrap().doc, p, opt, &|id| Some(id) == skip).map(|h| h.leaf)
    };
    assert_eq!(hit(&s, None), Some(path));
    assert_eq!(hit(&s, Some(path)), Some(text));
    s.edit("Reverse the clip pieces", |d, _| {
        d.node_mut(story).unwrap().children_mut().unwrap().reverse();
        Ok(())
    })
    .unwrap();
    assert_eq!(hit(&s, None), Some(text));
    assert_eq!(hit(&s, Some(text)), Some(path));
}

#[test]
fn a_clipping_stroke_takes_clicks_over_the_painted_type_frame() {
    use craft_geom::Point;
    use vectorcraft_doc::hit::{HitOptions, hit_test_passing};

    let (mut s, mask, _) = story_clip(|t| {
        t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    });
    let story = s.doc().unwrap().doc.node(mask).unwrap().clipping_path().unwrap().id;
    let path = s
        .edit("Add a clipping path", |d, _| {
            let id = d.alloc_id();
            let shape = craft_geom::shapes::rectangle(Rect::new(510.0, 314.0, 535.0, 340.0));
            let piece = Node::path(id, shape, vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0));
            d.node_mut(story).unwrap().children_mut().unwrap().push(Arc::new(piece));
            Ok(id)
        })
        .unwrap();
    let opt = HitOptions { tol: 0.5, ..Default::default() };
    let d = &s.doc().unwrap().doc;
    let at = |skip| hit_test_passing(d, Point::new(525.0, 312.0), opt, &|id| Some(id) == skip).map(|h| h.leaf);
    assert_eq!([at(None), at(Some(path))], [Some(path), Some(story)]);
}

#[test]
fn type_path_only_keeps_the_stroke_of_a_path_beside_clipping_type() {
    use vectorcraft_doc::hit::{HitOptions, hit_test_passing};

    let (s, _, [text, path], p) = overlapping_clip_strokes();
    let d = &s.doc().unwrap().doc;
    let at = |type_path_only, skip| {
        let opt = HitOptions { type_path_only, tol: 0.5, ..Default::default() };
        hit_test_passing(d, p, opt, &|id| Some(id) == skip).map(|h| h.leaf)
    };
    assert_eq!([at(true, None), at(true, Some(path)), at(false, Some(path))], [Some(path), None, Some(text)]);
}

/// The locked list reaches a locked piece outside the clipping region under an unlocked stroke.
#[test]
fn locked_objects_at_lists_the_locked_piece_on_its_clipping_stroke() {
    use vectorcraft_doc::hit::{HitOptions, locked_objects_at};

    let (mut s, _, [text, _], p) = overlapping_clip_strokes();
    s.edit("Lock the clipping text", |d, _| {
        d.node_mut(text).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    let opt = HitOptions { tol: 0.5, ..Default::default() };
    assert_eq!(locked_objects_at(&s.doc().unwrap().doc, p, opt), [text]);
}

/// A locked frame in a mask is listed by its own ID at its unpainted edge.
#[test]
fn locked_objects_at_lists_the_locked_piece_on_its_type_path() {
    use craft_geom::Point;
    use vectorcraft_doc::hit::{HitOptions, hit_test, locked_objects_at};

    let (mut s, _, [text, _]) = story_clip(|_| ());
    let edge = Point::new(470.0, 320.0);
    let opt = HitOptions { tol: 0.5, ..Default::default() };
    let selecting = HitOptions { clip_outlines: true, ..opt };
    assert_eq!(hit_test(&s.doc().unwrap().doc, edge, selecting).map(|h| h.leaf), Some(text));
    s.edit("Lock the clipping text", |d, _| {
        d.node_mut(text).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    assert_eq!(locked_objects_at(&s.doc().unwrap().doc, edge, opt), [text]);
}

#[test]
fn releasing_a_clip_group_keeps_clip_pieces_on_its_clipped_story() {
    let _fonts = adding_fonts();
    let (mut s, mask, _) = story_clip(painted);
    let (group, story) = s
        .edit("Clip the painted story", |d, sel| {
            let original = d.remove(mask)?;
            let mut children = original.children().unwrap().clone();
            // The art goes on top of the story and clips it.
            children.swap(0, 1);
            Arc::make_mut(&mut children[0]).set_clipping_path(false);
            Arc::make_mut(&mut children[1]).set_clipping_path(true);
            let story = children[0].id;
            let group = d.alloc_id();
            d.insert(Some(d.layers[0].id), usize::MAX, Node::new(group, NodeKind::Group { children, clip: true }))?;
            sel.set([group]);
            Ok((group, story))
        })
        .unwrap();

    s.execute("object.clippingMask.release", &json!({})).unwrap();

    let doc = &s.doc().unwrap().doc;
    assert!(!doc.node(group).unwrap().clips());
    assert!(doc.node(story).unwrap().extras().clip_pieces);
}

/// Outlining the painted type of a story that clips leaves the clip group looking as it did, in Create Outlines of the clip
/// group, in that of one frame, whose other frame stays type, and in Convert All Text to Outlines. One undo brings the type
/// back.
#[test]
fn outlining_a_painted_story_that_clips_keeps_its_region_and_paint() {
    let _fonts = adding_fonts();
    let kinds: [(&str, Change); 2] = [("painted", painted), ("framed", framed)];
    for (name, change) in kinds {
        for how in ["clip group", "one frame", "flatten"] {
            let what = format!("{name}, {how}");
            let (mut s, mask, frames) = story_clip(change);
            let before = Document::clone(&s.doc().unwrap().doc);
            let shown = picture(&before);
            let clip = before.node(mask).unwrap().clipping_path().unwrap();
            assert!(clip.clips_as_type(), "{what}: {clip:?}");
            match how {
                "clip group" => drop(create_outlines(&mut s, mask, &what)),
                "one frame" => {
                    s.execute("select.set", &json!({"ids": [frames[0].0]})).unwrap();
                    s.execute("type.createOutlines", &json!({})).unwrap();
                    let mut left = vec![];
                    s.doc().unwrap().doc.walk(|n| left.extend(matches!(n.kind, NodeKind::Text(_)).then_some(n.id)));
                    assert_eq!(left, [frames[1]], "{what}: the other frame clips and paints as one object");
                }
                _ => {
                    let params = json!({"ids": [mask.0], "textToOutlines": true, "strokesToOutlines": true});
                    s.execute("object.flattenTransparency", &params).unwrap();
                    assert!(outlined(s.doc().unwrap().doc.node(mask).unwrap()), "{what}");
                }
            }
            let doc = &s.doc().unwrap().doc;
            vectorcraft_testkit::invariants::check_document(doc).unwrap();
            same_look(&what, &shown, &picture(doc)).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc.node(mask), before.node(mask), "{what}");
        }
    }
}

#[test]
fn flattening_one_painted_clipping_frame_keeps_the_other_frames_paint() {
    let _fonts = adding_fonts();
    let (mut s, _, [first, second]) = story_clip(framed);
    let before = picture(&s.doc().unwrap().doc);

    s.execute("object.flattenTransparency", &json!({"ids": [first.0], "textToOutlines": true})).unwrap();

    let doc = &s.doc().unwrap().doc;
    let mut live = vec![];
    doc.walk(|n| live.extend(matches!(n.kind, NodeKind::Text(_)).then_some(n.id)));
    assert_eq!(live, [second]);
    let clip = doc.node(doc.parent_of(second).unwrap()).unwrap();
    assert!(clip.clips_as_type());
    let paint = doc.node(second).unwrap().clip_paint();
    assert!(paint.background.is_some() && paint.fill.is_some() && paint.stroke.is_some());
    vectorcraft_testkit::invariants::check_document(doc).unwrap();
    same_look("one flattened frame", &before, &picture(doc)).unwrap();
}

#[test]
fn outlining_one_clipping_frame_leaves_the_path_painted_once() {
    let _fonts = adding_fonts();
    let (mut s, _, [first, second]) = story_clip(framed);
    let color = Paint::solid(Color::rgb8(120, 40, 180));
    let path = s
        .edit("Add a painted clip piece", |d, _| {
            let group = d.parent_of(first).unwrap();
            let shape = craft_geom::shapes::rectangle(Rect::new(430.0, 370.0, 480.0, 420.0));
            let mut appearance = vectorcraft_doc::Appearance::basic(color.clone(), Paint::None, 1.0);
            appearance.items.retain(|item| item.is_fill());
            let mut path = Node::path(d.alloc_id(), shape, appearance);
            path.opacity = 0.4;
            Ok(d.insert(Some(group), usize::MAX, path)?)
        })
        .unwrap();
    let before = picture(&s.doc().unwrap().doc);

    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();

    let doc = &s.doc().unwrap().doc;
    let left = doc.node(path).unwrap().appearance.items.iter().filter(|item| !item.paint().is_none()).count();
    assert_eq!(left, 0, "the path in the clipping group paints nothing now");
    let mut live = vec![];
    let mut painted_paths = 0;
    doc.walk(|n| {
        live.extend(matches!(n.kind, NodeKind::Text(_)).then_some(n.id));
        painted_paths += usize::from(n.appearance.items.iter().any(|item| item.paint() == &color));
    });
    assert_eq!(live, [second]);
    assert_eq!(painted_paths, 1);
    vectorcraft_testkit::invariants::check_document(doc).unwrap();
    same_look("one outlined frame beside a path", &before, &picture(doc)).unwrap();
}

#[test]
fn outlining_a_hidden_clipping_frame_keeps_its_paint_hidden() {
    let _fonts = adding_fonts();
    let (mut s, mask, [first, hidden]) = story_clip(framed);
    let frame = Paint::solid(Color::rgb8(120, 40, 180));
    let letters = Paint::solid(Color::rgb8(50, 200, 120));
    s.edit("Hide a painted frame", |d, _| {
        let n = d.node_mut(hidden).unwrap();
        n.visible = false;
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(frame.clone(), Paint::None, 1.0)));
        for run in &mut t.runs {
            run.style.fill = letters.clone();
        }
        Ok(())
    })
    .unwrap();
    let before = picture(&s.doc().unwrap().doc);

    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();
    let n = s.doc().unwrap().doc.node(hidden).unwrap();
    let NodeKind::Text(t) = &n.kind else { panic!("type") };
    assert!(!n.visible && t.type_path_paint.as_ref().unwrap().items.iter().any(|item| item.paint() == &frame));
    assert!(t.runs.iter().any(|run| run.style.fill == letters));

    create_outlines(&mut s, mask, "hidden clipping frame");

    let doc = &s.doc().unwrap().doc;
    for paint in [frame, letters] {
        let mut found = false;
        doc.walk(|n| {
            if n.appearance.items.iter().any(|item| item.paint() == &paint) {
                found = true;
                let ancestry = doc.ancestry(n.id).unwrap();
                assert!(ancestry.iter().any(|id| !doc.node(*id).unwrap().visible));
            }
        });
        assert!(found, "{paint:?}");
    }
    same_look("outlined hidden frame", &before, &picture(doc)).unwrap();
}

/// Take the underline and strikethrough of `t` off, which draw under spaces too.
fn without_bars(t: &mut TextObject) {
    for r in &mut t.runs {
        (r.style.underline, r.style.strikethrough) = (false, false);
    }
}

/// The number of groups in `n` that hold no objects.
fn empty_groups(n: &Node) -> usize {
    let mut empty = 0;
    n.walk(&mut |c| empty += usize::from(c.children().is_some_and(|members| members.is_empty())));
    empty
}

/// The fill and stroke of clipping type without letters add no object in Create Outlines and Flatten
/// Transparency: the clip group keeps its two members, or becomes the type's painted frame and the clip group.
#[test]
fn outlining_clipping_type_without_letters_adds_no_empty_group() {
    fn filled(t: &mut TextObject) {
        painted(t);
        without_bars(t);
    }
    fn filled_and_framed(t: &mut TextObject) {
        framed(t);
        without_bars(t);
    }
    let _fonts = adding_fonts();
    let kinds: [(&str, Change, bool, Option<&str>); 3] =
        [("filled", filled, false, None), ("framed", filled_and_framed, true, None), ("filled in a group", filled, false, Some("group"))];
    for (name, change, frame, holder) in kinds {
        for (flattens, effect) in [(false, false), (false, true), (true, false), (true, true)] {
            let what = format!("{name}, flattens {flattens}, effect {effect}");
            let (mut s, mask) = type_clip(change, frame, holder, false);
            let text = the_type(&s.doc().unwrap().doc);
            s.execute("text.setText", &json!({"ids": [text.0], "text": "  "})).unwrap();
            assert!(s.doc().unwrap().doc.node(text).unwrap().paints_as_clip(), "{what}: the spaces have a fill and a stroke");
            if effect {
                s.execute("effect.apply", &json!({"ids": [text.0], "effect": "distort.transform", "params": {"moveH": 30.0}, "item": null})).unwrap();
            }
            let before = picture(&s.doc().unwrap().doc);
            if flattens {
                s.execute("object.flattenTransparency", &json!({"ids": [mask.0], "textToOutlines": true})).unwrap();
            } else {
                create_outlines(&mut s, mask, &what);
            }
            let doc = &s.doc().unwrap().doc;
            vectorcraft_testkit::invariants::check_document(doc).unwrap();
            let n = doc.node(mask).unwrap();
            assert!(outlined(n), "{what}");
            assert_eq!(empty_groups(n), 0, "{what}");
            assert_eq!((n.children().unwrap().len(), n.clips()), (2, !frame), "{what}");
            same_look(&what, &before, &picture(doc)).unwrap();
        }
    }
}

/// The Crop Marks of clipping type without letters go around the reach of its strokes, and Create Outlines
/// leaves them there: for type that clips on its own, also in a painted frame whose stroke reaches past the
/// thin one of its characters, and for a frame of a story that clips. The outlines keep no copy of the type.
#[test]
fn outlining_stroked_clipping_type_without_letters_keeps_its_crop_marks_in_place() {
    let _fonts = adding_fonts();
    let marks = |doc: &Document, n: &Node| vectorcraft_render::effects::crop_marks_art(Some(doc), n).unwrap().visual_bounds().unwrap();
    let placed = |kind: &str, change: Change, story: bool, width: f64| {
        let what = format!("{kind}, a stroke of {width} pt");
        let (mut s, mask, text) = if story {
            let (s, mask, [_, blank]) = story_clip(change);
            (s, mask, blank)
        } else {
            let (s, mask) = type_clip(change, true, None, false);
            let text = the_type(&s.doc().unwrap().doc);
            (s, mask, text)
        };
        s.edit("Leave only spaces", |d, _| {
            d.text_threads.clear();
            let Some(NodeKind::Text(t)) = d.node_mut(text).map(|n| &mut n.kind) else { panic!("type") };
            without_bars(t);
            for r in &mut t.runs {
                r.text = " ".into();
                r.style.stroke_width = width;
            }
            t.cached_bounds = None;
            Ok(())
        })
        .unwrap();
        s.execute("effect.apply", &json!({"ids": [text.0], "effect": "cropMarks", "params": {}, "item": null})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let before = marks(doc, &doc.node(text).unwrap().clip_paint().stroke.unwrap());
        create_outlines(&mut s, mask, &what);
        let doc = &s.doc().unwrap().doc;
        let (mut after, mut kept) = (vec![], 0);
        doc.node(mask).unwrap().walk(&mut |n| {
            after.extend(n.appearance.has_crop_marks().then(|| marks(doc, n)));
            kept += usize::from(n.extras().marks_around.is_some());
        });
        assert_eq!(kept, 0, "{what}: objects that keep the type their marks were measured by");
        let [after] = after[..] else { panic!("{what}: one object has the marks, not {after:?}") };
        let moved = [after.x0 - before.x0, after.y0 - before.y0, after.x1 - before.x1, after.y1 - before.y1];
        assert!(moved.map(f64::abs).iter().sum::<f64>() < 1e-6, "{what}: {before:?} to {after:?}");
        before
    };
    let cases: [(&str, Change, bool); _] = [("alone", painted, false), ("in a painted frame", framed, false), ("in a story", painted, true)];
    for (kind, change, story) in cases {
        let [thin, wide] = [2.0, 22.0].map(|width| placed(kind, change, story, width));
        assert!(thin.x0 - wide.x0 > 5.0 && wide.y1 - thin.y1 > 5.0, "{kind}: {thin:?} and {wide:?}");
    }
}

/// A frame without letters in a painted story that clips adds no empty group when the story is
/// outlined, and stays type, with its paint, when only the other frame is.
#[test]
fn outlining_a_clipping_story_with_a_frame_without_letters_adds_no_empty_group() {
    let _fonts = adding_fonts();
    let kinds: [(&str, Change); 2] = [("painted", painted), ("framed", framed)];
    for (name, change) in kinds {
        for how in ["clip group", "one frame", "flatten"] {
            let what = format!("{name}, {how}");
            let (mut s, mask, [first, blank]) = story_clip(change);
            s.edit("Empty the second frame", |d, _| {
                d.text_threads.clear();
                let Some(NodeKind::Text(t)) = d.node_mut(blank).map(|n| &mut n.kind) else { panic!("type") };
                without_bars(t);
                for r in &mut t.runs {
                    r.text = " ".into();
                }
                t.cached_bounds = None;
                Ok(())
            })
            .unwrap();
            assert!(s.doc().unwrap().doc.node(blank).unwrap().paints_as_clip(), "{what}: the spaces have a fill and a stroke");
            let before = picture(&s.doc().unwrap().doc);
            match how {
                "clip group" => drop(create_outlines(&mut s, mask, &what)),
                "one frame" => {
                    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
                    s.execute("type.createOutlines", &json!({})).unwrap();
                }
                _ => drop(s.execute("object.flattenTransparency", &json!({"ids": [mask.0], "textToOutlines": true})).unwrap()),
            }
            let doc = &s.doc().unwrap().doc;
            vectorcraft_testkit::invariants::check_document(doc).unwrap();
            let mut left = vec![];
            doc.walk(|n| left.extend(matches!(n.kind, NodeKind::Text(_)).then_some(n.id)));
            assert_eq!(left, if how == "one frame" { vec![blank] } else { vec![] }, "{what}");
            assert_eq!(empty_groups(doc.node(mask).unwrap()), 0, "{what}");
            same_look(&what, &before, &picture(doc)).unwrap();
        }
    }
}

#[test]
fn creating_outlines_of_one_overlapping_clipping_frame_requires_all_linked_type() {
    let _fonts = adding_fonts();
    let (mut s, _, [first, second]) = story_clip(framed);
    s.edit("Overlap clipping frames", |d, _| {
        d.node_mut(second).unwrap().transform(Affine::translate((-100.0, 0.0)), true);
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
    let state = |s: &Session| {
        let d = s.doc().unwrap();
        (d.doc.clone(), d.selection.clone(), d.history.undo.len(), d.history.redo.len())
    };
    let before = state(&s);

    let error = s.execute("type.createOutlines", &json!({})).unwrap_err();

    assert_eq!(error.to_string(), "Select all the linked type in the clipping path to create outlines.");
    assert_eq!(state(&s), before);

    let result = s.execute("object.flattenTransparency", &json!({"ids": [first.0], "textToOutlines": true})).unwrap();
    assert_eq!(result["warning"], "Some clipping type could not be converted to outlines.");
    assert_eq!(result["ids"], json!([first.0]));
    assert_eq!(state(&s), before, "nothing changed, so there is no undo step");
}

#[test]
fn an_ordinary_group_mask_keeps_its_type_frame_paint() {
    let _fonts = adding_fonts();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let art = id(s.execute("shape.rectangle", &json!({"x": 400, "y": 250, "width": 180, "height": 180})).unwrap());
    let params = json!({"x": 430, "y": 280, "text": "HEO", "size": 32, "area": {"width": 110, "height": 65}});
    let text = id(s.execute("text.create", &params).unwrap());
    s.execute("select.set", &json!({"ids": [text]})).unwrap();
    let group = id(s.execute("object.group", &json!({})).unwrap());
    let frame = s
        .edit("Paint the type frame", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(NodeId(text)).unwrap().kind else { panic!("type") };
            framed(t);
            Ok(t.type_path_paint.clone())
        })
        .unwrap();
    let mask = id(s.execute("object.clippingMask.make", &json!({"ids": [art, group]})).unwrap());
    for clips in [true, false] {
        let doc = &s.doc().unwrap().doc;
        let mut without = Document::clone(doc);
        let NodeKind::Text(t) = &mut without.node_mut(NodeId(text)).unwrap().kind else { panic!("type") };
        assert_eq!(t.type_path_paint.take(), frame, "clips: {clips}");
        assert_eq!(picture(doc).pixels == picture(&without).pixels, clips, "clips: {clips}");
        if clips {
            s.execute("select.set", &json!({"ids": [mask]})).unwrap();
            s.execute("object.clippingMask.release", &json!({})).unwrap();
        }
    }
}

/// The group of a painted story can be a clipping path again after Release Clipping Mask, and when it
/// is moved out of its clip group. It then clips without paint, as any group does, and the paint of
/// its frames shows again after the next release.
#[test]
fn a_painted_story_that_no_longer_clips_can_be_made_a_mask_again() {
    let _fonts = adding_fonts();
    for released in [true, false] {
        let (mut s, mask, [first, second]) = story_clip(framed);
        let story = s.doc().unwrap().doc.parent_of(first).unwrap();
        if released {
            s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
            s.execute("object.clippingMask.release", &json!({})).unwrap();
            let doc = &s.doc().unwrap().doc;
            assert!(doc.node(mask).is_none(), "the clip group is taken apart");
            assert!(!doc.node(story).unwrap().extras().clip_pieces);
        } else {
            s.edit("Move the story out", |d, _| {
                let layer = d.layers[0].id;
                d.move_node(story, Some(layer), usize::MAX)?;
                Ok(())
            })
            .unwrap();
            s.execute("select.set", &json!({"ids": [mask.0, story.0]})).unwrap();
        }
        let again = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
        let clip = s.doc().unwrap().doc.node(again).unwrap().clipping_path().unwrap();
        assert_eq!(clip.id, story, "released: {released}");
        let marks = clip.extras();
        assert!(marks.clip_intersect && !marks.clip_pieces && clip.is_clipping_path(), "released: {released}");
        let paint = clip.clip_paint();
        assert!(paint.background.is_none() && paint.fill.is_none() && paint.stroke.is_none(), "released: {released}");

        s.execute("select.set", &json!({"ids": [again.0]})).unwrap();
        s.execute("object.clippingMask.release", &json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(again).is_none(), "released: {released}: the remade mask is taken apart");
        for frame in [first, second] {
            let NodeKind::Text(t) = &doc.node(frame).unwrap().kind else { panic!("type") };
            assert!(t.type_path_paint.is_some(), "released: {released}: frame {frame:?}");
        }
    }
}

/// The members of the clip group keep their ids, and one undo brings the type back.
#[test]
fn flattening_type_that_clips_keeps_the_clipped_art_and_undoes_in_one_step() {
    let _fonts = adding_fonts();
    for TypeClip { name, session: mut s, mask, .. } in type_clips() {
        let before = Document::clone(&s.doc().unwrap().doc);
        let art = art_of(&before, mask);
        s.execute("object.flattenTransparency", &json!({"ids": [mask.0], "textToOutlines": true})).unwrap();
        assert!(s.doc().unwrap().doc.node(art).is_some(), "{name}: the rectangle stays");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(mask), before.node(mask), "{name}");
    }
}
