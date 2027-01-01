//! Appearance editing depth: moving and copying effects between the object and its fills and
//! strokes, duplicating and removing several items, Show All Hidden Attributes.

use serde_json::{Value, json};
use vectorcraft_doc::Node;
use vectorcraft_render::encode::{RasterExportOptions, RasterFormat};

use crate::*;

/// A selected 100×100 rectangle with the default appearance `[Fill white, Stroke black]`.
fn session_with_rect() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    (s, NodeId(r["id"].as_u64().unwrap()))
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// Effect ids of the object (`None`) or of item `i`.
fn fx(s: &Session, id: NodeId, item: Option<usize>) -> Vec<String> {
    node(s, id).appearance.effects_at(item).unwrap().iter().map(|e| e.id.clone()).collect()
}

/// The offsets of a preview are prepared for each target of a new or edited Offset Path effect, on the object and on a
/// fill or stroke, and the document stays as it was. Preparation returns `None` for another effect, refused values,
/// or no target.
/// A document that draws plug-in effects prepares a run that makes no offsets, giving `Some(0)`.
#[test]
fn offsets_are_prepared_for_offset_path_effects_alone() {
    use vectorcraft_doc::cancel::CancelToken;
    use vectorcraft_engine::cmd::OffsetRun;
    let (mut s, id) = session_with_rect();
    run(&mut s, "shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100}));
    run(&mut s, "select.all", json!({}));
    let new = |params: Value, item: Value| json!({"effect": "path.offsetPath", "params": params, "item": item});
    let made = |s: &mut Session, cmd: &str, p: &Value| OffsetRun::prepare(s, cmd, p).map(|run| run.run(&CancelToken::new()));
    let before = s.doc().unwrap().doc.clone();
    for item in [Value::Null, json!(1)] {
        assert_eq!(made(&mut s, "effect.apply", &new(json!({"offset": 4}), item)), Some(2));
    }
    let stopped = CancelToken::new();
    stopped.cancel();
    let p = new(json!({"offset": 4}), Value::Null);
    let prepared = OffsetRun::prepare(&mut s, "effect.apply", &p).unwrap();
    assert_eq!(prepared.run(&stopped), 0);
    assert!(prepared.is_for(&s, "effect.apply", &p));
    assert!(!prepared.is_for(&s, "effect.apply", &new(json!({"offset": 5}), Value::Null)));
    assert!(!prepared.is_for(&s, "effect.setParams", &p));
    assert_eq!(s.doc().unwrap().doc, before);

    for refused in [json!({"offset": "4"}), json!({"joins": "sideways"}), json!([])] {
        assert_eq!(made(&mut s, "effect.apply", &new(refused, Value::Null)), None);
    }
    assert_eq!(made(&mut s, "effect.apply", &json!({"effect": "distort.roughen", "item": null})), None);

    run(&mut s, "effect.apply", new(json!({"offset": 4}), Value::Null));
    assert!(!prepared.is_for(&s, "effect.apply", &p), "the document changed");
    let edit = |params: Value| json!({"index": 0, "item": null, "params": params});
    assert_eq!(made(&mut s, "effect.setParams", &edit(json!({"offset": 6}))), Some(2));
    assert_eq!(made(&mut s, "effect.setParams", &edit(json!({"joins": "sideways"}))), None);
    assert_eq!(made(&mut s, "effect.setParams", &json!({"index": 3, "item": null, "params": {"offset": 6}})), None);

    run(&mut s, "effect.apply", json!({"effect": "distort.roughen", "item": null}));
    assert_eq!(made(&mut s, "effect.setParams", &json!({"index": 1, "item": null, "params": {"size": 6}})), None);
    run(&mut s, "select.none", json!({}));
    assert_eq!(made(&mut s, "effect.apply", &p), None);

    let doc = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc);
    let plugin = vectorcraft_doc::Effect { id: "plugin.missing".into(), params: json!({}), visible: true };
    doc.node_mut(id).unwrap().appearance.effects.push(plugin);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    assert_eq!(made(&mut s, "effect.apply", &p), Some(0));
}

#[test]
fn effects_reorder_within_a_list_and_undo_in_one_step() {
    let (mut s, id) = session_with_rect();
    for e in ["distort.twist", "distort.roughen", "stylize.dropShadow"] {
        run(&mut s, "effect.apply", json!({ "effect": e }));
    }
    let r = run(&mut s, "effect.move", json!({"from": 0, "to": 2}));
    assert_eq!((r["index"].clone(), r["item"].clone()), (json!(2), Value::Null));
    assert_eq!(fx(&s, id, None), ["distort.roughen", "stylize.dropShadow", "distort.twist"]);
    // Past the end lands last.
    run(&mut s, "effect.move", json!({"from": 0, "to": 9}));
    assert_eq!(fx(&s, id, None), ["stylize.dropShadow", "distort.twist", "distort.roughen"]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(fx(&s, id, None), ["distort.twist", "distort.roughen", "stylize.dropShadow"]);
    assert!(s.execute("effect.move", &json!({"from": 3, "to": 0})).is_err());
}

#[test]
fn effects_move_and_copy_between_the_object_and_its_items() {
    let (mut s, id) = session_with_rect();
    run(&mut s, "effect.apply", json!({"effect": "distort.twist"}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "item": 1}));
    // Into the stroke, above its own effect.
    let r = run(&mut s, "effect.move", json!({"from": 0, "fromItem": null, "to": 1, "toItem": 1}));
    assert_eq!((r["index"].clone(), r["item"].clone()), (json!(1), json!(1)));
    assert!(fx(&s, id, None).is_empty());
    assert_eq!(fx(&s, id, Some(1)), ["path.offsetPath", "distort.twist"]);
    // Out of the stroke onto the fill, as a copy (Alt-drag): the stroke keeps it.
    run(&mut s, "effect.move", json!({"from": 0, "fromItem": 1, "to": 0, "toItem": 0, "copy": true}));
    assert_eq!(fx(&s, id, Some(0)), ["path.offsetPath"]);
    assert_eq!(fx(&s, id, Some(1)), ["path.offsetPath", "distort.twist"]);
    // Back out to the object, one undo step each.
    run(&mut s, "effect.move", json!({"from": 1, "fromItem": 1, "to": 0, "toItem": null}));
    assert_eq!(fx(&s, id, None), ["distort.twist"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(fx(&s, id, None).is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(fx(&s, id, Some(0)).is_empty());
    // A missing item is an error, not a silent no-op.
    assert!(s.execute("effect.move", &json!({"from": 0, "fromItem": 1, "to": 0, "toItem": 7})).is_err());
}

/// The `onArt` of effect `index` of the object (`None`) or of item `i`, when it has one.
fn on_art(s: &Session, id: NodeId, item: Option<usize>, index: usize) -> Option<bool> {
    node(s, id).appearance.effects_at(item).unwrap()[index].params.get("onArt").map(|on| on.as_bool().unwrap())
}

/// A group of one rectangle, selected.
fn grouped_rect(s: &mut Session) -> NodeId {
    let member = run(s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
    NodeId(run(s, "object.group", json!({"ids": [member]}))["id"].as_u64().unwrap())
}

/// A new Outline Stroke, Convert to Shape or Scribble on a whole path works on what its fill and
/// stroke draw; `onArt: false` applies it to the path. On a fill or stroke, and on a group in the same
/// step, the option is left out.
#[test]
fn new_effects_on_a_whole_path_work_on_what_it_draws() {
    for (command, effect) in
        [("effect.apply", "path.outlineStroke"), ("appearance.addEffect", "stylize.scribble"), ("effect.apply", "convertToShape.ellipse")]
    {
        let (mut s, path) = session_with_rect();
        let group = grouped_rect(&mut s);
        let steps = s.doc().unwrap().history.undo.len();
        run(&mut s, command, json!({"ids": [path.0, group.0], "item": null, "effect": effect}));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        assert_eq!((on_art(&s, path, None, 0), on_art(&s, group, None, 0)), (Some(true), None), "{effect}");
        assert!(vectorcraft_render::effects::has_painted_effects(&node(&s, path)), "{effect}");

        run(&mut s, command, json!({"ids": [path.0], "item": 1, "effect": effect}));
        assert_eq!(on_art(&s, path, Some(1), 0), None, "{effect} on the stroke");
        run(&mut s, command, json!({"ids": [path.0], "item": null, "effect": effect, "params": {"onArt": false}}));
        assert_eq!(on_art(&s, path, None, 1), Some(false), "{effect} with the option off");
    }
}

/// A new effect of a compound path has `onArt` on, and one of a compound clipping path is applied
/// without it.
#[test]
fn a_new_effect_of_a_compound_clipping_path_has_no_on_art() {
    let (mut s, path) = session_with_rect();
    let other = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [path.0, other]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    let given = json!({"ids": [compound.0], "item": null, "effect": "path.outlineStroke"});
    run(&mut s, "effect.apply", given.clone());
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(compound).unwrap().set_clipping_path(true);
    run(&mut s, "effect.apply", given.clone());
    assert_eq!((on_art(&s, compound, None, 0), on_art(&s, compound, None, 1)), (Some(true), None));

    // `onArt: true` given for it is refused, and nothing changes.
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let mut explicit = given;
    explicit["params"] = json!({"onArt": true});
    for (command, p) in
        [("effect.apply", explicit), ("effect.setParams", json!({"ids": [compound.0], "item": null, "index": 1, "params": {"onArt": true}}))]
    {
        let err = s.execute(command, &p).unwrap_err().to_string();
        assert!(err.contains("`onArt` requires"), "{command}: {err}");
        assert_eq!((s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len()), before, "{command}");
    }
}

/// `Session::effect_on_art` is on for a new effect of a path, and none for one of its stroke, for a
/// path with a group and for an effect without the option. For an applied effect it is the option
/// that all the edited objects have, off when an effect is saved without it.
#[test]
fn effect_on_art_is_the_option_every_target_takes() {
    let effect = "stylize.scribble";
    let (mut s, path) = session_with_rect();
    let other = NodeId(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].as_u64().unwrap());
    let group = grouped_rect(&mut s);
    let new = |s: &Session, id: &str, p: Value| s.effect_on_art(id, &p, None);
    assert_eq!(new(&s, effect, json!({"ids": [path.0, other.0], "item": null})), Some(true));
    assert_eq!(new(&s, effect, json!({"ids": [path.0], "item": 1})), None);
    assert_eq!(new(&s, effect, json!({"ids": [path.0, group.0], "item": null})), None);
    assert_eq!(new(&s, "distort.roughen", json!({"ids": [path.0], "item": null})), None);

    run(&mut s, "effect.apply", json!({"ids": [path.0], "item": null, "effect": effect}));
    run(&mut s, "effect.apply", json!({"ids": [other.0], "item": null, "effect": effect, "defaultOnArt": false}));
    let applied = |s: &Session, ids: Value| s.effect_on_art(effect, &json!({"ids": ids, "item": null, "aligned": true}), Some(0));
    assert_eq!(applied(&s, json!([path.0])), Some(true));
    assert_eq!(applied(&s, json!([other.0])), Some(false));
    assert_eq!(applied(&s, json!([path.0, other.0])), None);

    // A row that doesn't exist and another effect at the index give none. An edit by index leaves out a path
    // with no effect there.
    assert_eq!(new(&s, effect, json!({"ids": [path.0], "item": 9})), None);
    assert_eq!(s.effect_on_art("path.outlineStroke", &json!({"ids": [path.0], "item": null}), Some(0)), None);
    let bare = run(&mut s, "shape.rectangle", json!({"x": 40, "y": 10, "width": 20, "height": 20}))["id"].clone();
    assert_eq!(s.effect_on_art(effect, &json!({"ids": [path.0, bare], "item": null}), Some(0)), Some(true));

    // A file can store the switch as a number, which draws as on unless it is 0.
    for (stored, on) in [(1, true), (0, false)] {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(path).unwrap().appearance.effects[0].params["onArt"] = json!(stored);
        assert_eq!(applied(&s, json!([path.0])), Some(on));
    }
}

/// A compound clipping path without its mark, as read from a file, can't have `onArt` on: it is the first member
/// of its clip group.
#[test]
fn effect_on_art_is_none_for_an_unmarked_compound_clipping_path() {
    let (mut s, _) = session_with_rect();
    let parts = [100, 150].map(|x| run(&mut s, "shape.rectangle", json!({"x": x, "y": 100, "width": 20, "height": 20}))["id"].clone());
    run(&mut s, "select.set", json!({"ids": parts}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    let given = json!({"ids": [compound.0], "item": null});
    assert_eq!(s.effect_on_art("path.outlineStroke", &given, None), Some(true));
    let above = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 10}))["id"].clone();
    let group = NodeId(run(&mut s, "object.group", json!({"ids": [compound.0, above]}))["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let vectorcraft_doc::NodeKind::Group { clip, .. } = &mut doc.node_mut(group).unwrap().kind else { panic!("a group") };
    *clip = true;
    assert_eq!(node(&s, group).clipping_path().map(|n| n.id), Some(compound));
    assert!(node(&s, compound).accepts_on_art(None));
    assert_eq!(s.effect_on_art("path.outlineStroke", &given, None), None);
}

/// `defaultOnArt: false` leaves the option out on a path, and an `onArt` in `params` is taken over it. The
/// journal keeps the `defaultOnArt` used, for a step of a batch too, so playing it gives the same effect.
#[test]
fn default_on_art_applies_when_params_leave_the_option_out() {
    for (given, applied, recorded) in [
        (json!({}), Some(true), Some(json!(true))),
        (json!({"defaultOnArt": false}), None, Some(json!(false))),
        (json!({"defaultOnArt": false, "params": {"onArt": true}}), Some(true), Some(json!(false))),
        (json!({"defaultOnArt": true, "params": {"onArt": false}}), Some(false), Some(json!(true))),
        (json!({"params": {"onArt": true}}), Some(true), None),
    ] {
        let mut p = json!({"item": null, "effect": "path.outlineStroke"});
        p.as_object_mut().unwrap().extend(given.as_object().unwrap().clone());
        for batch in [false, true] {
            let (mut s, path) = session_with_rect();
            if batch {
                run(&mut s, "command.batch", json!({"commands": [{"command": "effect.apply", "params": p}]}));
            } else {
                run(&mut s, "effect.apply", p.clone());
            }
            assert_eq!(on_art(&s, path, None, 0), applied, "{p}, batch {batch}");
            let (command, entry) = s.journal.last().unwrap().clone();
            let step = if batch { &entry["commands"][0]["params"] } else { &entry };
            assert_eq!(step.get("defaultOnArt").cloned(), recorded, "{p}, batch {batch}");

            run(&mut s, "edit.undo", json!({}));
            s.replay(&command, &entry).unwrap();
            assert_eq!(on_art(&s, path, None, 0), applied, "{p} played, batch {batch}");
        }
    }
}

/// An effect plug-in's own parameter named `onArt` stays when its effect moves to a fill.
#[test]
fn a_plugin_effects_own_on_art_moves_with_it() {
    let (mut s, path) = session_with_rect();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let effect = vectorcraft_doc::Effect { id: "plugin.test.lines".into(), params: json!({"onArt": true}), visible: true };
    doc.node_mut(path).unwrap().appearance.effects.push(effect);
    run(&mut s, "effect.move", json!({"ids": [path.0], "from": 0, "fromItem": null, "to": 0, "toItem": 0}));
    assert_eq!((fx(&s, path, None), on_art(&s, path, Some(0), 0)), (vec![], Some(true)));
}

/// An Outline Stroke saved without `onArt` opens without it, draws on the path, and stays so when its
/// options are edited.
#[test]
fn an_effect_saved_without_on_art_stays_on_the_path() {
    let (mut s, path) = session_with_rect();
    run(&mut s, "effect.apply", json!({"ids": [path.0], "item": null, "effect": "path.outlineStroke"}));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(path).unwrap().appearance.effects[0].params = json!({});
    *doc = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(on_art(&s, path, None, 0), None);
    assert!(!vectorcraft_render::effects::has_painted_effects(&node(&s, path)));

    run(&mut s, "effect.setParams", json!({"ids": [path.0], "item": null, "index": 0, "params": {"width": 6}}));
    assert_eq!(node(&s, path).appearance.effects[0].params, json!({"width": 6}));
}

/// A new Scribble's journal entry records `defaultOnArt`, so playing it gives the same effects, a
/// group's without the option included. A step saved without it plays on the path, as when it was
/// recorded, and one that gives `onArt: true` is refused for a group, as it is live.
#[test]
fn a_played_step_has_on_art_on_only_when_it_records_it() {
    let (mut s, path) = session_with_rect();
    let group = grouped_rect(&mut s);
    let given = json!({"ids": [path.0, group.0], "item": null, "effect": "stylize.scribble"});
    run(&mut s, "effect.apply", given.clone());
    let applied = [node(&s, path).appearance.effects.clone(), node(&s, group).appearance.effects.clone()];
    let (command, recorded) = s.journal.last().unwrap().clone();
    assert_eq!((command.as_str(), &recorded["defaultOnArt"]), ("effect.apply", &json!(true)));

    run(&mut s, "edit.undo", json!({}));
    s.replay(&command, &recorded).unwrap();
    assert_eq!([node(&s, path).appearance.effects.clone(), node(&s, group).appearance.effects.clone()], applied);

    run(&mut s, "edit.undo", json!({}));
    s.replay("effect.apply", &given).unwrap();
    assert_eq!((fx(&s, path, None), on_art(&s, path, None, 0)), (vec!["stylize.scribble".to_string()], None));

    let mut explicit = given;
    explicit["params"] = json!({"onArt": true});
    assert!(s.replay("effect.apply", &explicit).is_err());

    // The default doesn't take the place of a value that is no switch, which draws as off.
    run(&mut s, "edit.undo", json!({}));
    let malformed = json!({"ids": [path.0], "item": null, "effect": "stylize.scribble", "params": {"onArt": null}, "defaultOnArt": true});
    s.replay("effect.apply", &malformed).unwrap();
    assert_eq!(node(&s, path).appearance.effects[0].params["onArt"], Value::Null);
}

#[test]
fn new_effect_steps_fill_only_missing_on_art_defaults() {
    use vectorcraft_engine::cmd::set_new_effect_step_defaults;

    for (command, mut params, expected) in [
        ("appearance.addEffect", json!({"effect": "stylize.scribble"}), json!(true)),
        ("effect.apply", json!({"id": "convertToShape.ellipse", "params": {}}), json!(true)),
        ("effect.apply", json!({"effect": "path.outlineStroke", "defaultOnArt": false}), json!(false)),
    ] {
        set_new_effect_step_defaults(command, &mut params);
        assert_eq!(params["defaultOnArt"], expected);
    }

    for (command, mut params) in [
        ("effect.apply", json!({"effect": "path.outlineStroke", "params": {"onArt": false}})),
        ("effect.apply", json!({"effect": "blur.gaussian"})),
        ("effect.setParams", json!({"effect": "path.outlineStroke"})),
    ] {
        let original = params.clone();
        set_new_effect_step_defaults(command, &mut params);
        assert_eq!(params, original);
    }
}

#[test]
fn a_batch_checks_default_on_art_before_running_its_first_step() {
    let (mut s, _) = session_with_rect();
    for command in ["effect.apply", "appearance.addEffect"] {
        // Step 1 would fail on the rectangle's empty effect stack.
        let batch = json!({"commands": [
            {"command": "effect.remove", "params": {"index": 0}},
            {"command": command, "params": {"effect": "path.outlineStroke", "defaultOnArt": "true"}}
        ]});
        let err = s.execute("command.batch", &batch).unwrap_err().to_string();
        assert!(err.contains(command) && err.contains("`defaultOnArt` must be true or false"), "{err}");
    }
}

#[test]
fn a_batch_checks_scribble_angle_before_saving() {
    let dir = vectorcraft_testkit::TempDir::new("batch-scribble-angle");
    let path = dir.join("scribble.vectorcraft");
    let (mut s, id) = session_with_rect();
    run(&mut s, "effect.apply", json!({"effect": "stylize.scribble", "ids": [id.0], "item": null}));
    let batch = json!({"commands": [
        {"command": "file.saveAs", "params": {"path": path, "modified": 2_000_000_100}},
        {"command": "effect.setParams", "params": {"index": 0, "ids": [id.0], "item": null, "params": {"angle": 45}, "scribbleAngle": "left"}}
    ]});
    // Saved steps are checked before the first one runs too.
    for saved in [false, true] {
        let ran = if saved { s.replay("command.batch", &batch) } else { s.execute("command.batch", &batch) };
        let err = ran.unwrap_err().to_string();
        assert!(err.contains("effect.setParams") && err.contains("`scribbleAngle` must be counterclockwise or clockwise"), "{err}");
        assert!(!path.exists(), "saved: {saved}");
    }
    let err = s.replay("action.batch", &batch).unwrap_err().to_string();
    assert!(err.contains("action step 2 (`effect.setParams`) failed") && err.contains("`scribbleAngle`"), "{err}");
    let preview = json!({"discard": true, "preview": batch["commands"][1], "commands": [batch["commands"][0]]});
    let err = s.replay("command.batch", &preview).unwrap_err().to_string();
    assert!(err.contains("`scribbleAngle` must be counterclockwise or clockwise"), "{err}");
    assert!(!path.exists(), "the preview is checked before the save");
}

/// The word for a Pucker & Bloat's amount is checked before a batch saves a file, also in saved steps.
#[test]
fn a_batch_checks_the_pucker_and_bloat_word_before_saving() {
    let dir = vectorcraft_testkit::TempDir::new("batch-pucker-word");
    let path = dir.join("pucker.vectorcraft");
    let (mut s, id) = session_with_rect();
    run(&mut s, "effect.apply", json!({"effect": "distort.puckerBloat", "ids": [id.0], "item": null}));
    let batch = json!({"commands": [
        {"command": "file.saveAs", "params": {"path": path, "modified": 2_000_000_100}},
        {"command": "effect.setParams", "params": {"index": 0, "ids": [id.0], "item": null, "params": {"amount": 45}, "puckerBloatAmount": "most"}}
    ]});
    for saved in [false, true] {
        let ran = if saved { s.replay("command.batch", &batch) } else { s.execute("command.batch", &batch) };
        let err = ran.unwrap_err().to_string();
        assert!(err.contains("`puckerBloatAmount` must be full or half"), "{err}");
        assert!(!path.exists(), "saved: {saved}");
    }
    // An apply takes its amount as given, so only `full` may be beside it.
    for (command, name) in [("effect.apply", "effect"), ("appearance.addEffect", "id")] {
        for word in ["most", "half"] {
            let apply = json!({name: "distort.puckerBloat", "params": {"amount": 45}, "puckerBloatAmount": word});
            let batch = json!({"commands": [batch["commands"][0], {"command": command, "params": apply}]});
            for saved in [false, true] {
                let ran = if saved { s.replay("command.batch", &batch) } else { s.execute("command.batch", &batch) };
                let err = ran.unwrap_err().to_string();
                assert!(err.contains(command) && err.contains("`puckerBloatAmount` must be full"), "{word}, saved: {saved}: {err}");
                assert!(!path.exists(), "{command}, {word}, saved: {saved}");
            }
        }
    }
    let shadow = json!({"effect": "stylize.dropShadow", "ids": [id.0], "item": null, "puckerBloatAmount": "most"});
    s.replay("effect.apply", &shadow).unwrap();
    assert_eq!(node(&s, id).appearance.effects.len(), 2, "another effect's step does not read the word");
}

/// The steps of an `action.batch` inside a batch are checked before the outer batch saves a file.
#[test]
fn a_batch_checks_the_steps_of_an_action_batch_in_it_before_saving() {
    let dir = vectorcraft_testkit::TempDir::new("batch-nested-action");
    let path = dir.join("nested.vectorcraft");
    let (mut s, id) = session_with_rect();
    run(&mut s, "effect.apply", json!({"effect": "stylize.scribble", "ids": [id.0], "item": null}));
    for (command, params, reason) in [
        ("effect.setParams", json!({"index": 0, "params": {"angle": 45}, "scribbleAngle": "left"}), "`scribbleAngle` must be"),
        ("effect.apply", json!({"effect": "path.outlineStroke", "params": {"width": "10 pt"}}), "`width` must be a number"),
    ] {
        let nested = json!({"source": "datasets", "commands": [{"command": command, "params": params}]});
        let batch = json!({"commands": [
            {"command": "file.saveAs", "params": {"path": path, "modified": 2_000_000_100}},
            {"command": "action.batch", "params": nested}
        ]});
        let err = s.execute("command.batch", &batch).unwrap_err().to_string();
        assert!(err.contains(&format!("action step 1 (`{command}`) failed")) && err.contains(reason), "{err}");
        assert!(!path.exists(), "{command} is checked before the save");
    }
}

/// A saved step with a known word plays with a key that its command does not read.
#[test]
fn a_saved_scribble_step_plays_with_a_key_no_command_reads() {
    let (mut s, id) = session_with_rect();
    run(&mut s, "effect.apply", json!({"effect": "stylize.scribble", "ids": [id.0], "item": null}));
    let step = json!({"index": 0, "ids": [id.0], "item": null, "params": {"angle": 45}, "scribbleAngle": "clockwise", "formerKey": 1});
    s.replay("command.batch", &json!({"commands": [{"command": "effect.setParams", "params": step}]})).unwrap();
    assert_eq!(node(&s, id).appearance.effects[0].params["angle"].as_f64(), Some(-45.0));
}

/// An effect with `onArt` on that moves or is copied to a fill or stroke loses the option there, and
/// moving it back leaves it off. The original of a copy keeps it.
#[test]
fn an_on_art_effect_moved_to_a_fill_or_stroke_loses_the_option() {
    let (mut s, path) = session_with_rect();
    run(&mut s, "effect.apply", json!({"ids": [path.0], "item": null, "effect": "stylize.scribble"}));
    let to = |from: Option<usize>, item: Option<usize>, copy: bool| json!({"ids": [path.0], "from": 0, "fromItem": from, "to": 0, "toItem": item, "copy": copy});
    run(&mut s, "effect.move", to(None, Some(0), true));
    assert_eq!((on_art(&s, path, None, 0), on_art(&s, path, Some(0), 0)), (Some(true), None));

    run(&mut s, "effect.move", to(None, Some(1), false));
    assert!(fx(&s, path, None).is_empty());
    assert_eq!(on_art(&s, path, Some(1), 0), None);
    run(&mut s, "effect.move", to(Some(1), None, false));
    assert_eq!((fx(&s, path, None), on_art(&s, path, None, 0)), (vec!["stylize.scribble".to_string()], None));

    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(on_art(&s, path, None, 0), Some(true));
}

/// A group from a document whose effect has `onArt` on keeps it when its effects are reordered.
#[test]
fn reordering_effects_keeps_on_art() {
    let (mut s, _) = session_with_rect();
    let group = grouped_rect(&mut s);
    for effect in ["stylize.scribble", "distort.twist"] {
        run(&mut s, "effect.apply", json!({"ids": [group.0], "item": null, "effect": effect}));
    }
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(group).unwrap().appearance.effects[0].params["onArt"] = json!(true);
    run(&mut s, "effect.move", json!({"ids": [group.0], "from": 0, "fromItem": null, "to": 1}));
    assert_eq!((fx(&s, group, None), on_art(&s, group, None, 1)), (vec!["distort.twist".to_string(), "stylize.scribble".to_string()], Some(true)));
}

/// A Scribble added to a path and a group at once, on what the path draws and on the group's outlines,
/// is one row of the two: an aligned edit reorders, changes and removes it in both.
#[test]
fn an_effect_added_to_a_path_and_a_group_is_edited_in_both() {
    let (mut s, path) = session_with_rect();
    let group = grouped_rect(&mut s);
    let ids = json!([path.0, group.0]);
    for effect in ["stylize.scribble", "distort.twist"] {
        run(&mut s, "effect.apply", json!({"ids": ids, "item": null, "effect": effect}));
    }
    run(&mut s, "effect.move", json!({"ids": ids, "from": 0, "fromItem": null, "to": 1, "aligned": true}));
    for id in [path, group] {
        assert_eq!(fx(&s, id, None), ["distort.twist", "stylize.scribble"]);
    }
    run(&mut s, "effect.setParams", json!({"ids": ids, "item": null, "index": 1, "params": {"spacing": 7}, "aligned": true}));
    for (id, on) in [(path, Some(true)), (group, None)] {
        assert_eq!((node(&s, id).appearance.effects[1].params["spacing"].as_f64(), on_art(&s, id, None, 1)), (Some(7.0), on));
    }
    run(&mut s, "effect.remove", json!({"ids": ids, "item": null, "index": 1, "aligned": true}));
    for id in [path, group] {
        assert_eq!(fx(&s, id, None), ["distort.twist"]);
    }
}

#[test]
fn invalid_effect_move_flags_leave_the_effects_alone() {
    let (mut s, id) = session_with_rect();
    run(&mut s, "effect.apply", json!({"effect": "distort.twist"}));
    let before_undo = s.doc().unwrap().history.undo.len();
    let to_fill = json!({"from": 0, "fromItem": null, "to": 0, "toItem": 0});
    for (key, value) in [("copy", json!("true")), ("copy", json!(1)), ("aligned", json!("false")), ("copy", Value::Null), ("aligned", Value::Null)] {
        let mut params = to_fill.clone();
        params[key] = value;
        assert!(s.execute("effect.move", &params).is_err(), "accepted {params}");
        assert_eq!(fx(&s, id, None), ["distort.twist"], "moved the effect for {params}");
        assert!(fx(&s, id, Some(0)).is_empty(), "copied the effect for {params}");
        assert_eq!(s.doc().unwrap().history.undo.len(), before_undo, "recorded undo for {params}");
    }
    // Leaving the flags out is a move.
    run(&mut s, "effect.move", to_fill);
    assert!(fx(&s, id, None).is_empty());
    assert_eq!(fx(&s, id, Some(0)), ["distort.twist"]);
}

/// `effect.duplicate` copies a fill's effect right after it.
#[test]
fn duplicate_selected_works_for_effects() {
    let (mut s, id) = session_with_rect();
    run(&mut s, "effect.apply", json!({"effect": "distort.roughen", "item": 0}));
    run(&mut s, "effect.duplicate", json!({"index": 0, "item": 0}));
    assert_eq!(fx(&s, id, Some(0)), ["distort.roughen", "distort.roughen"]);
}

/// `appearance.duplicateItem` copies a fill/stroke to a given position, and `appearance.removeItem` with `indices` removes several at once.
#[test]
fn items_duplicate_to_a_position_and_several_remove_at_once() {
    let (mut s, id) = session_with_rect();
    run(&mut s, "appearance.addFill", json!({})); // [Fill, Stroke, Fill]
    run(&mut s, "appearance.setItem", json!({"index": 2, "color": "#ff0000"}));
    // Alt-dragging the top fill to the bottom copies it there.
    run(&mut s, "appearance.duplicateItem", json!({"index": 2, "to": 0}));
    let kinds = |s: &Session| node(s, id).appearance.items.iter().map(|i| i.kind_name()).collect::<Vec<_>>();
    assert_eq!(kinds(&s), ["fill", "fill", "stroke", "fill"]);
    assert_eq!(node(&s, id).appearance.items[0].paint(), node(&s, id).appearance.items[3].paint());
    // Duplicating several copies each above itself.
    run(&mut s, "appearance.duplicateItem", json!({"indices": [0, 2]}));
    assert_eq!(kinds(&s), ["fill", "fill", "fill", "stroke", "stroke", "fill"]);
    // Several with `to` are copied as one block there (Alt-dragging highlighted rows).
    run(&mut s, "appearance.duplicateItem", json!({"indices": [0, 1], "to": 3}));
    assert_eq!(kinds(&s), ["fill", "fill", "fill", "fill", "fill", "stroke", "stroke", "fill"]);
    s.execute("edit.undo", &json!({})).unwrap();
    // Removing several in one step; the active item follows.
    run(&mut s, "appearance.setActiveItem", json!({"index": 5}));
    run(&mut s, "appearance.removeItem", json!({"indices": [4, 0, 1]}));
    assert_eq!(kinds(&s), ["fill", "stroke", "fill"]);
    assert_eq!(s.appearance_item(), Some(2));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id).appearance.items.len(), 6);
}

#[test]
fn show_all_hidden_attributes() {
    let (mut s, id) = session_with_rect();
    run(&mut s, "effect.apply", json!({"effect": "distort.twist"}));
    run(&mut s, "effect.apply", json!({"effect": "distort.roughen", "item": 1}));
    assert!(s.execute("appearance.showAllHidden", &json!({})).is_err(), "nothing hidden yet");
    run(&mut s, "appearance.setItem", json!({"index": 0, "visible": false}));
    run(&mut s, "effect.setParams", json!({"index": 0, "visible": false, "item": null}));
    run(&mut s, "effect.setParams", json!({"index": 0, "visible": false, "item": 1}));
    assert!(node(&s, id).appearance.has_hidden());
    let r = run(&mut s, "appearance.showAllHidden", json!({}));
    assert_eq!(r["ids"], json!([id.0]));
    let n = node(&s, id);
    assert!(!n.appearance.has_hidden());
    assert!(n.appearance.effects[0].visible && n.appearance.items[1].effects()[0].visible && n.appearance.items[0].visible());
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(node(&s, id).appearance.has_hidden());
}

/// A Warp applied now takes its style's Bézier net (`version` 1) unless a map is given, an edit
/// keeps the map the effect has (one saved before the version existed keeps the earlier map), and
/// a map this build doesn't draw is refused.
#[test]
fn warps_keep_the_map_their_version_names() {
    let (mut s, id) = session_with_rect();
    let version = |s: &Session| node(s, id).appearance.effects[0].params.get("version").cloned();
    run(&mut s, "effect.apply", json!({"effect": "warp.flag", "params": {"bend": 40}}));
    assert_eq!(version(&s), Some(json!(vectorcraft_doc::live::WARP_NET)));
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"bend": 20}, "warpStyle": "arc"}));
    assert_eq!(version(&s), Some(json!(vectorcraft_doc::live::WARP_NET)));
    // As a file saved before the version existed gives it.
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    if let Some(Value::Object(p)) = doc.node_mut(id).and_then(|n| n.appearance.effects.first_mut()).map(|e| &mut e.params) {
        p.remove("version");
    }
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"bend": 10, "horizontal": 20}}));
    assert_eq!(version(&s), None);
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"version": 1}}));
    assert_eq!(version(&s), Some(json!(1)));
    run(&mut s, "effect.apply", json!({"effect": "warp.arc", "params": {"version": 0}}));
    assert_eq!(node(&s, id).appearance.effects[1].params["version"], json!(0));
    // A whole number given as a float is that version.
    run(&mut s, "effect.setParams", json!({"index": 1, "params": {"version": 1.0}}));
    assert_eq!(node(&s, id).appearance.effects[1].params["version"], json!(1));
    run(&mut s, "effect.setParams", json!({"index": 1, "params": {"version": 0.0}}));
    assert_eq!(node(&s, id).appearance.effects[1].params["version"], json!(0));
    for bad in [json!(2), json!(-1), json!(0.5), json!("1")] {
        assert!(s.execute("effect.apply", &json!({"effect": "warp.arc", "params": {"version": bad}})).is_err(), "{bad}");
        assert!(s.execute("effect.setParams", &json!({"index": 0, "params": {"version": bad}})).is_err(), "{bad}");
    }
    assert_eq!(node(&s, id).appearance.effects.len(), 2);
}

/// A Free Distort applied now bends the whole outline (no `version`), an edit of its corners keeps
/// the map it has, and a map this build doesn't draw is refused.
#[test]
fn a_free_distort_keeps_the_map_its_version_names() {
    let (mut s, id) = session_with_rect();
    let version = |s: &Session| node(s, id).appearance.effects[0].params.get("version").cloned();
    run(&mut s, "effect.apply", json!({"effect": "distort.freeDistort", "params": {"corners": [[0, 0], [1, 0.2], [1, 1], [0, 1]]}}));
    assert_eq!(version(&s), None);
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"version": 1.0}}));
    assert_eq!(version(&s), Some(json!(1)));
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"corners": [[0, 0], [1, 0.4], [1, 1], [0, 1]]}}));
    assert_eq!(version(&s), Some(json!(1)));
    for bad in [json!(2), json!(-1), json!(0.5), json!("1")] {
        assert!(s.execute("effect.apply", &json!({"effect": "distort.freeDistort", "params": {"version": bad}})).is_err(), "{bad}");
        assert!(s.execute("effect.setParams", &json!({"index": 0, "params": {"version": bad}})).is_err(), "{bad}");
    }
    assert_eq!(node(&s, id).appearance.effects.len(), 1);
}

#[test]
fn rendered_warning_is_in_effect_command_results() {
    let (mut s, _) = session_with_rect();
    run(
        &mut s,
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [
            {"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}
        ]}}),
    );
    let warning = vectorcraft_render::effects::rendered::OPAQUE_ONLY;
    let applied = run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"render": {"mode": "rendered"}}}));
    assert_eq!(applied["warning"], warning);
    let shaded = run(&mut s, "effect.setParams", json!({"index": 0, "item": null, "params": {"render": {"mode": "shaded"}}}));
    assert!(shaded.get("warning").is_none());
    let params = json!({"index": 0, "item": null, "params": {"render": {"mode": "rendered"}}});
    assert_eq!(run(&mut s, "effect.setParams", params.clone())["warning"], warning);
    assert_eq!(run(&mut s, "effect.setParams", params)["warning"], warning, "unchanged settings still report the fallback");
    run(&mut s, "paint.setFill", json!({"color": "#338ad6"}));
    let plain = run(&mut s, "effect.setParams", json!({"index": 0, "item": null, "params": {"render": {"mode": "rendered", "quality": "low"}}}));
    assert!(plain.get("warning").is_none());
}

/// An effect on a group that reshapes paths alone draws a rendered member's shaded faces, and the result says
/// so. One that images take does not.
#[test]
fn a_group_effect_that_shows_a_rendered_members_faces_warns() {
    let (mut s, _) = session_with_rect();
    run(&mut s, "paint.setFill", json!({"color": "#338ad6"}));
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"render": {"mode": "rendered", "quality": "low"}}}));
    run(&mut s, "object.group", json!({}));
    let moved = run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 10}}));
    assert!(moved.get("warning").is_none(), "{moved}");
    let offset = run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}}));
    assert_eq!(offset["warning"], vectorcraft_render::effects::rendered::PATHS_ONLY);
}

/// The color space of each color image (not a soft mask) in PDF `bytes`, in order.
fn image_spaces(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = vec![];
    for (at, _) in text.match_indices("/Subtype/Image") {
        let start = text[..at].rfind(" obj").unwrap_or(0);
        let end = text[at..].find("stream").map_or(text.len(), |e| at + e);
        let dict = &text[start..end];
        let Some(cs) = dict.find("/ColorSpace") else { continue };
        let name = dict[cs + "/ColorSpace".len()..].trim_start_matches(['[', ' ', '/']);
        let space: String = name.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if space != "DeviceGray" {
            out.push(space);
        }
    }
    out
}

/// In a CMYK document, PDF export writes a rendered 3D object as one image, kept in the RGB it is
/// lit in by default and converted to CMYK by Press Quality. A drop shadow's image holds the ink
/// amounts of its color either way.
#[test]
fn a_rendered_3d_object_in_a_cmyk_pdf_is_an_rgb_image_and_a_shadow_a_cmyk_one() {
    let spaces = |effect: &str, params: Value, preset: Option<&str>| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 300, "colorMode": "cmyk"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "paint.setFill", json!({"color": "#338ad6"}));
        run(&mut s, "effect.apply", json!({"effect": effect, "item": null, "params": params}));
        let v = s.execute("document.exportPdf", &preset.map_or(json!({}), |name| json!({"preset": name}))).unwrap();
        image_spaces(&vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap())
    };
    let rendered = json!({"render": {"mode": "rendered", "quality": "low"}});
    let shadow = json!({"x": 6.0, "y": 6.0, "blur": 3.0, "opacity": 75.0});
    for preset in [None, Some("Press Quality")] {
        let three_d = spaces("threeD.extrude", rendered.clone(), preset);
        let dropped = spaces("stylize.dropShadow", shadow.clone(), preset);
        assert_eq!(three_d.len(), 1, "{preset:?}: one image of the rendered object: {three_d:?}");
        assert_eq!(dropped, ["DeviceCMYK"], "{preset:?}: the shadow's inks");
        assert_eq!(three_d == ["DeviceCMYK"], preset.is_some(), "{preset:?}: the rendered object: {three_d:?}");
    }
}

/// A selected 100 pt square filled blue with no stroke, rendered by Extrude at Low quality, and
/// `after` (effect, params) applied after it.
fn rendered_square(after: &[(&str, Value)]) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "paint.setFill", json!({"color": "#338ad6"}));
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"render": {"mode": "rendered", "quality": "low"}}}));
    for (effect, params) in after {
        run(&mut s, "effect.apply", json!({"effect": effect, "item": null, "params": params}));
    }
    s
}

/// The `/Width` of each color image (not a soft mask) in PDF `bytes`.
fn image_widths(bytes: &[u8]) -> Vec<u32> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = vec![];
    for (at, _) in text.match_indices("/Subtype/Image") {
        let start = text[..at].rfind(" obj").unwrap_or(0);
        let end = text[at..].find("stream").map_or(text.len(), |e| at + e);
        let dict = &text[start..end];
        if dict.contains("/DeviceGray") {
            continue;
        }
        if let Some(w) = dict.find("/Width") {
            out.push(dict[w + "/Width".len()..].trim_start().chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap());
        }
    }
    out
}

/// `render.colorModel` outside document, grayscale and bitmap is refused before the document
/// changes. A valid one is saved with the effect and read back, and Grayscale gives the image
/// Expand Appearance leaves gray pixels, stored as a gray PNG.
#[test]
fn a_rendered_3d_color_model_is_checked_saved_and_drawn() {
    let mut s = rendered_square(&[]);
    let object = |s: &Session| {
        let mut found = None;
        for l in &s.doc().unwrap().doc.layers {
            l.walk(&mut |n| {
                if n.appearance.effects.iter().any(|e| e.id == "threeD.extrude") {
                    found = Some(n.clone());
                }
            });
        }
        found.unwrap()
    };
    let before = object(&s);
    let undo = s.doc().unwrap().history.undo.len();
    for bad in [json!("sepia"), json!("rgb"), json!(null), json!(2)] {
        let params = json!({"index": 0, "item": null, "params": {"render": {"mode": "rendered", "colorModel": bad}}});
        let e = s.execute("effect.setParams", &params).unwrap_err().to_string();
        assert!(e.contains("colorModel (document, grayscale or bitmap)"), "{bad}: {e}");
    }
    assert_eq!(object(&s), before, "a refused color model leaves the object unchanged");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    run(
        &mut s,
        "effect.setParams",
        json!({"index": 0, "item": null, "params": {"render": {"mode": "rendered", "quality": "low", "colorModel": "grayscale"}}}),
    );
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let mut models = vec![];
    for l in &back.layers {
        l.walk(&mut |n| {
            for e in n.appearance.effects.iter().filter(|e| e.id == "threeD.extrude") {
                models.push(vectorcraft_render::effects::render_settings(&e.id, &e.params).map(|r| r.color_model));
            }
        });
    }
    assert_eq!(models, vec![Some(vectorcraft_doc::RasterColorModel::Grayscale)], "the saved file keeps the color model");
    run(&mut s, "effect.expandAppearance", json!({}));
    let doc = &s.doc().unwrap().doc;
    let mut keys = vec![];
    for l in &doc.layers {
        l.walk(&mut |n| {
            if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
                keys.push(im.key.clone());
            }
        });
    }
    assert_eq!(keys.len(), 1, "{keys:?}");
    let decoded = image::load_from_memory(&doc.images[&keys[0]].bytes).unwrap();
    assert!(matches!(decoded.color(), image::ColorType::L8 | image::ColorType::La8), "a gray image is stored gray: {:?}", decoded.color());
    let pixels = decoded.to_rgba8();
    let opaque = pixels.pixels().filter(|p| p[3] == 255).count();
    assert!(opaque > 0, "the image covers the solid");
    let colored: Vec<_> = pixels.pixels().filter(|p| p[3] > 0 && !(p[0] == p[1] && p[1] == p[2])).take(4).collect();
    assert!(colored.is_empty(), "pixels with color in a grayscale image: {colored:?}");
}

/// PDF and SVG export write one image for a rendered 3D object, and Expand Appearance leaves one
/// embedded image of the same size in pixels that covers the object.
#[test]
fn export_and_expand_write_one_image_of_a_rendered_3d_object() {
    let mut s = rendered_square(&[]);
    let pdf = s.execute("document.exportPdf", &json!({})).unwrap();
    let widths = image_widths(&vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().unwrap()).unwrap());
    assert_eq!(widths.len(), 1, "{widths:?}");
    let svg = s.execute("document.export", &json!({"format": "svg"})).unwrap();
    let svg = String::from_utf8(vectorcraft_format::base64_decode(svg["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(svg.matches("<image").count(), 1, "{svg}");
    run(&mut s, "effect.expandAppearance", json!({}));
    let mut found = vec![];
    for l in &s.doc().unwrap().doc.layers {
        l.walk(&mut |n| {
            if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
                found.push((**im).clone());
            }
        });
    }
    assert_eq!(found.len(), 1, "{found:?}");
    let im = &found[0];
    assert!(s.doc().unwrap().doc.images.contains_key(&im.key), "the image is embedded");
    assert_eq!(im.width, widths[0], "the PDF's image and the expanded image have the same pixels");
    let c = im.xf.as_coeffs();
    let (x0, x1) = (c[4], c[4] + f64::from(im.width) * c[0]);
    assert!(x0 <= 100.0 + 1e-6 && x1 >= 200.0 - 1e-6, "the image spans {x0} to {x1}");
}

/// PNG export draws a rendered 3D object as the canvas draws it at export quality. The rendered image takes as many
/// pixels as the shaded faces' bounds times the resolution over 72, rounded up to whole pixels as a
/// raster effect's image is (`effect_region` in `crates/engine/src/cmd/rasterfx.rs`), at the
/// effect's own resolution and at the document's raster effects resolution.
#[test]
fn png_export_matches_the_canvas_and_the_image_takes_the_raster_effect_size() {
    for (doc_ppi, resolution) in [(72.0, Some(150.0)), (150.0, None), (300.0, Some(37.0))] {
        let what = format!("document {doc_ppi} ppi, effect {resolution:?}");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 300, "rasterEffectsPpi": doc_ppi})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "paint.setFill", json!({"color": "#338ad6"}));
        let render = json!({"mode": "rendered", "quality": "low", "resolution": resolution});
        run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"render": render}}));
        let png = s.execute("document.export", &json!({"format": "png", "background": "transparent"})).unwrap();
        let png = image::load_from_memory(&vectorcraft_format::base64_decode(png["dataBase64"].as_str().unwrap()).unwrap()).unwrap().to_rgba8();
        let doc = &s.doc().unwrap().doc;
        // The canvas drawn at export quality (precise, supersampled and with templates left out) and
        // at the resolution PNG export takes by default, the document's raster resolution.
        let quality = RasterExportOptions::default().render_options(RasterFormat::Png);
        let canvas = vectorcraft_render::Renderer::new().render_region_with(doc, doc.artboards[0].rect, doc_ppi / 72.0, &quality);
        assert_eq!((png.width(), png.height()), (canvas.width, canvas.height), "{what}");
        let changed = png.as_raw().chunks(4).zip(canvas.to_straight().chunks(4)).filter(|(a, b)| a != b).count();
        assert_eq!(changed, 0, "{what}: pixels of the PNG export that differ from the canvas");
        let drawn = |s: &Session| {
            let doc = &s.doc().unwrap().doc;
            let mut object = None;
            for layer in &doc.layers {
                layer.walk(&mut |n| {
                    if n.appearance.effects.iter().any(|e| e.id == "threeD.extrude") {
                        object = Some(n.clone());
                    }
                });
            }
            vectorcraft_render::effects::solid_art_drawn_in(Some(doc), &object.unwrap()).unwrap()
        };
        let mut images = vec![];
        drawn(&s).walk(&mut |n| {
            if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
                images.push((**im).clone());
            }
        });
        assert_eq!(images.len(), 1, "{what}");
        run(&mut s, "effect.setParams", json!({"index": 0, "item": null, "params": {"render": {"mode": "shaded"}}}));
        let mut faces: Option<craft_geom::Rect> = None;
        drawn(&s).walk(&mut |n| {
            if let Some(b) = n.path_data().and_then(craft_geom::PathData::bounds) {
                faces = Some(faces.map_or(b, |f| f.union(b)));
            }
        });
        let faces = faces.unwrap();
        let scale = resolution.unwrap_or(doc_ppi) / 72.0;
        let expected = ((faces.width() * scale).ceil().max(1.0) as u32, (faces.height() * scale).ceil().max(1.0) as u32);
        assert_eq!((images[0].width, images[0].height), expected, "{what}: the image's pixels for faces {faces:?}");
    }
}

/// The page bounds, in whole points, of the pixels the canvas covers in session `s`.
fn covered(s: &Session) -> (Vec<u8>, [u32; 4]) {
    let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, craft_geom::Rect::new(0.0, 0.0, 300.0, 300.0), 1.0, false);
    let mut b = [u32::MAX, u32::MAX, 0, 0];
    for (i, p) in img.pixels.chunks(4).enumerate() {
        if p[3] > 8 {
            let (x, y) = (i as u32 % img.width, i as u32 / img.width);
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
    }
    (img.pixels, b)
}

/// Gaussian Blur spreads a rendered 3D image past its edges and Transform moves it. Roughen
/// draws the shaded faces instead and reports why.
#[test]
fn effects_after_a_rendered_3d_effect_keep_the_image_or_reshape_the_faces() {
    let (_, at) = covered(&rendered_square(&[]));
    let (_, blurred) = covered(&rendered_square(&[("blur.gaussian", json!({"radius": 5.0}))]));
    assert!(blurred[0] + 2 <= at[0] && blurred[2] >= at[2] + 2, "blurred {blurred:?} against {at:?}");
    let (_, moved) = covered(&rendered_square(&[("distort.transform", json!({"moveH": 50.0}))]));
    assert_eq!([moved[0], moved[2]], [at[0] + 50, at[2] + 50], "moved {moved:?} against {at:?}");
    let rough = rendered_square(&[("distort.roughen", json!({"size": 5.0}))]);
    let doc = &rough.doc().unwrap().doc;
    let mut object = None;
    for layer in &doc.layers {
        layer.walk(&mut |n| {
            if n.appearance.effects.iter().any(|e| e.id == "threeD.extrude") {
                object = Some(n.clone());
            }
        });
    }
    let object = object.unwrap();
    let art = vectorcraft_render::effects::solid_art_drawn_in(Some(doc), &object).unwrap();
    let mut has_image = false;
    let mut has_faces = false;
    art.walk(&mut |n| {
        has_image |= matches!(n.kind, vectorcraft_doc::NodeKind::Image(_));
        has_faces |= n.path_data().is_some();
    });
    assert!(!has_image);
    assert!(has_faces);
    assert_eq!(
        vectorcraft_render::effects::rendered_warning(doc, &object).as_deref(),
        Some("A later effect reshapes the 3D object's paths; showing the shaded faces instead")
    );
}
