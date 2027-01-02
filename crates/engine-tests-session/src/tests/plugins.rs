//! WebAssembly plug-ins (#121): object filters through `plugin.run` (one undo step,
//! transactional), live-effect plug-ins in appearance stacks, and the `plugin.*` management
//! commands.

use craft_geom::{PathData, Point, SubPath};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_plugins::wat as tpl;

use crate::*;

pub(super) use vectorcraft_engine_test_support::plugins::PREFS_FOLDER;

include!("../../../engine/src/tests/support/plugins.rs");

/// The example Desaturate plug-in (built from `crates/plugins/example`).
const DESATURATE: &[u8] = include_bytes!("../../../plugins/tests/fixtures/desaturate.wasm");
const DESATURATE_ID: &str = "org.vectorcraft.example.desaturate";

#[test]
fn plug_in_host_capabilities_are_available_before_opening_a_document() {
    let mut s = Session::new();
    let caps = run(&mut s, "plugin.capabilities", json!({}));
    assert_eq!(caps["apiLevels"], json!({"min": 1, "max": vectorcraft_plugins::permissions::API_LEVEL}));
    assert_eq!(caps["wasmAbiVersion"], vectorcraft_plugins::ABI_VERSION);
    assert_eq!(caps["kinds"], json!(vectorcraft_plugins::Kind::ALL));
    assert!(caps["events"]["names"].as_array().unwrap().contains(&json!("selection.changed")));
    let imports = caps["wasmHostImports"]["functions"].as_array().unwrap();
    assert!(imports.iter().any(|entry| entry["name"] == "vc_progress" && entry["permission"] == "progress"));
    assert_eq!(run(&mut s, "plugin.capabilities", Value::Null), caps);
    assert!(s.execute("plugin.capabilities", &json!({"id": "example"})).is_err());
    assert!(s.execute("plugin.capabilities", &json!([])).is_err());
}

fn node(s: &Session, id: NodeId) -> vectorcraft_doc::Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

#[test]
fn object_filter_recolours_the_selection_as_one_undo_step() {
    let mut s = session();
    let info = install(&mut s, DESATURATE);
    assert_eq!((info["id"].as_str(), info["kind"].as_str()), (Some(DESATURATE_ID), Some("filter")));
    let a = rect(&mut s, 10.0, "#ff0000");
    let b = rect(&mut s, 40.0, "#0000ff");
    run(&mut s, "select.all", json!({}));
    let undo = s.doc().unwrap().history.undo.len();
    let r = run(&mut s, "plugin.run", json!({"id": DESATURATE_ID, "params": {"amount": 100}}));
    assert_eq!(r["ids"], json!([a.0, b.0]));
    for id in [a, b] {
        let [r, g, b] = node(&s, id).appearance.fill_paint().color().unwrap().to_rgb_uncalibrated();
        assert!((r - g).abs() < 1e-6 && (g - b).abs() < 1e-6, "grey: {r} {g} {b}");
    }
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1);
    assert_eq!(st.history.undo.last().unwrap().label, "Desaturate");
    assert_eq!(st.selection.objects, [a, b]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, a).appearance.fill_paint(), Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    // Plug-in parameters may also be top-level keys; wrong types are refused before it runs.
    run(&mut s, "plugin.run", json!({"id": DESATURATE_ID, "amount": 0}));
    assert_eq!(node(&s, a).appearance.fill_paint(), Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    assert!(matches!(s.execute("plugin.run", &json!({"id": DESATURATE_ID, "amount": "all"})), Err(EngineError::BadParams { .. })));
}

/// `plugin.run` refuses an `ids` list with an entry that is not an object id, with an error naming
/// the key, the entry and its value, and changes nothing; so does a null `ids`. With `ids` left out
/// the filter runs on the selection, as it does on the list of the selection.
#[test]
fn object_filter_ids_entries_must_be_ids_and_ids_left_out_take_the_selection() {
    // A session with the plug-in, a red and a blue rectangle, and the red one selected. The
    // document has no creation date, so documents made in different seconds compare equal.
    let fresh = || {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 400, "height": 200, "created": null}));
        install(&mut s, DESATURATE);
        let a = rect(&mut s, 10.0, "#ff0000");
        let b = rect(&mut s, 40.0, "#0000ff");
        run(&mut s, "select.set", json!({"ids": [a.0]}));
        (s, a, b)
    };
    let (_, a, b) = fresh();
    for (bad, entry) in [(json!(["abc"]), r#"entry 0 is "abc""#), (json!([a.0, true]), "entry 1 is true"), (json!([{}]), "entry 0 is {}")] {
        let (mut s, ..) = fresh();
        let st = s.doc().unwrap();
        let before = (st.doc.clone(), st.selection.clone(), st.history.undo.len());
        let r = s.execute("plugin.run", &json!({"id": DESATURATE_ID, "amount": 100, "ids": bad}));
        let want = format!("`ids` {entry}, not a non-negative integer object id");
        assert!(matches!(&r, Err(EngineError::BadParams { cmd, msg }) if cmd == "plugin.run" && *msg == want), "{bad}: {r:?}");
        let st = s.doc().unwrap();
        assert!((st.doc.clone(), st.selection.clone(), st.history.undo.len()) == before, "{bad}: something changed");
    }
    {
        let (mut s, ..) = fresh();
        let before = s.doc().unwrap().doc.clone();
        let r = s.execute("plugin.run", &json!({"id": DESATURATE_ID, "amount": 100, "ids": null}));
        assert!(matches!(&r, Err(EngineError::BadParams { cmd, .. }) if cmd == "plugin.run"), "{r:?}");
        assert!(s.doc().unwrap().doc == before, "a null `ids` changes nothing");
    }
    let gray = |s: &Session, id: NodeId| {
        let [r, g, b] = node(s, id).appearance.fill_paint().color().unwrap().to_rgb_uncalibrated();
        (r - g).abs() < 1e-6 && (g - b).abs() < 1e-6
    };
    let mut docs = vec![];
    for ids in [None, Some(json!([a.0]))] {
        let (mut s, ..) = fresh();
        let mut p = json!({"id": DESATURATE_ID, "amount": 100});
        if let Some(ids) = &ids {
            p["ids"] = ids.clone();
        }
        let r = run(&mut s, "plugin.run", p);
        assert_eq!(r["ids"], json!([a.0]), "{ids:?}");
        assert!(gray(&s, a) && !gray(&s, b), "{ids:?}: only the selected rectangle turns gray");
        docs.push(s.doc().unwrap().doc.clone());
    }
    assert!(docs.windows(2).all(|w| w[0] == w[1]), "left out and the selection's list give the same document");
}

#[test]
fn object_filters_add_replace_and_generate_objects() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    let b = rect(&mut s, 40.0, "#00ff00");
    run(&mut s, "select.all", json!({}));
    // Keeps A, drops B and adds a triangle above A.
    let out =
        json!({"objects": [{"id": a.0}, {"path": triangle(), "fills": [{"type": "solid", "color": {"model": "gray", "k": 1}}], "name": "Tri"}]});
    install_wat(&mut s, &tpl::returning(&tpl::manifest("test.engine.replace", "filter", "{}"), &out.to_string()));
    let r = run(&mut s, "plugin.run", json!({"id": "test.engine.replace"}));
    let ids: Vec<NodeId> = r["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    assert_eq!(ids[0], a);
    let st = s.doc().unwrap();
    assert!(st.doc.node(b).is_none());
    let layer: Vec<NodeId> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(layer, [a, ids[1]]);
    assert_eq!(st.doc.node(ids[1]).unwrap().name.as_deref(), Some("Tri"));
    assert_eq!(st.selection.objects, ids);
    // A generator with nothing selected adds to the current layer.
    let generated = json!({"objects": [{"path": triangle()}]});
    install_wat(&mut s, &tpl::returning(&tpl::manifest("test.engine.generate", "filter", "{}"), &generated.to_string()));
    run(&mut s, "select.none", json!({}));
    let r = run(&mut s, "plugin.run", json!({"id": "test.engine.generate"}));
    let made = NodeId(r["ids"][0].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().last().unwrap().id, made);
}

/// A generator can make guides and lock what it adds, in its one undo step; those objects are left
/// out of the selection that follows, as Make Guides and Object › Lock leave them.
#[test]
fn filters_make_guides_and_locked_objects_left_unselected() {
    let mut s = session();
    let out = json!({"objects": [
        {"path": triangle(), "name": "Guide", "guide": true},
        {"path": triangle(), "name": "Locked", "locked": true},
        {"path": triangle(), "name": "Plain"}]});
    install_wat(&mut s, &tpl::returning(&tpl::manifest("test.engine.guides", "filter", "{}"), &out.to_string()));
    let undo = s.doc().unwrap().history.undo.len();
    let r = run(&mut s, "plugin.run", json!({"id": "test.engine.guides"}));
    let ids: Vec<NodeId> = r["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    assert!(matches!(node(&s, ids[0]).kind, vectorcraft_doc::NodeKind::Path { guide: true, .. }));
    assert!(node(&s, ids[1]).locked);
    let st = s.doc().unwrap();
    assert_eq!(st.selection.objects, [ids[2]]);
    assert_eq!(st.history.undo.len(), undo + 1);
}

/// A compound path handed back with its path as it was keeps its members, hidden and locked ones
/// included. A changed path replaces its members, and is refused while a member is hidden, locked,
/// a guide or not a path, as is turning it into a plain path.
#[test]
fn a_filter_keeps_or_replaces_a_compound_path_s_members_whole() {
    use craft_geom::FillRule;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, NodeKind};
    let mut s = session();
    let compound_of = |s: &mut Session, members: Vec<Node>| {
        let mut id = NodeId(0);
        s.edit("Set up", |d, _| {
            let n = Node::new(d.alloc_id(), NodeKind::Compound { children: members.into_iter().map(Arc::new).collect(), rule: FillRule::NonZero });
            let layer = d.layers[0].id;
            id = d.insert(Some(layer), usize::MAX, n).unwrap();
            Ok(())
        })
        .unwrap();
        id
    };
    let members = |s: &Session, id: NodeId| match &node(s, id).kind {
        NodeKind::Compound { children, .. } => children.iter().map(|c| (c.id, c.visible, c.locked, c.path_data().cloned())).collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let new_ids = |s: &mut Session| s.edit("Set up", |d, _| Ok([d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id()])).unwrap();
    let [a, b, c, d] = new_ids(&mut s);
    let [g, h, i, j] = new_ids(&mut s);
    let hidden = |id: NodeId, x: f64| {
        let mut n = Node::path(id, square_at(x), Appearance::default());
        n.visible = false;
        n
    };
    let locked = |id: NodeId, x: f64| {
        let mut n = Node::path(id, square_at(x), Appearance::default());
        n.locked = true;
        n
    };
    // A member with an empty subpath, which plug-in output can't hold, still counts as handed back.
    let empty = Node::path(g, PathData::single(SubPath::polyline(&[], false)), Appearance::default());
    let kept = compound_of(&mut s, vec![hidden(a, 40.0), locked(b, 80.0), empty]);
    let plain =
        compound_of(&mut s, vec![Node::path(c, square_at(120.0), Appearance::default()), Node::path(d, square_at(160.0), Appearance::default())]);
    let was = members(&s, kept);
    install_wat(&mut s, &tpl::module(&tpl::manifest("test.engine.compound.echo", "filter", "{}"), tpl::ECHO, "", 1));
    run(&mut s, "plugin.run", json!({"id": "test.engine.compound.echo", "ids": [kept.0]}));
    assert_eq!(members(&s, kept), was, "handed back as it was, the members stay as they were");
    // New geometry for a compound with a hidden or a locked member, or the same geometry as a plain
    // path, is refused, and the document is left alone.
    let mut moved = square_at(200.0);
    moved.subpaths.extend(square_at(240.0).subpaths);
    let reshape = |id: &str, target: NodeId, extra: Value| {
        let mut o = json!({"id": target.0, "path": moved.clone()});
        o.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        tpl::returning(&tpl::manifest(id, "filter", "{}"), &json!({ "objects": [o] }).to_string())
    };
    let hidden_only = compound_of(&mut s, vec![hidden(h, 360.0)]);
    let locked_only = compound_of(&mut s, vec![Node::path(i, square_at(360.0), Appearance::default()), locked(j, 380.0)]);
    // A member that is itself a compound path, shown and unlocked but holding a hidden member: its
    // geometry isn't in the input, so a new path or a plain path would drop it.
    let [k, l, m, _] = new_ids(&mut s);
    let inner = Node::new(k, NodeKind::Compound { children: vec![Arc::new(hidden(l, 400.0))], rule: FillRule::NonZero });
    let nested = compound_of(&mut s, vec![Node::path(m, square_at(440.0), Appearance::default()), inner]);
    let was_nested = node(&s, nested).clone();
    run(&mut s, "plugin.run", json!({"id": "test.engine.compound.echo", "ids": [nested.0]}));
    assert_eq!(node(&s, nested).kind, was_nested.kind, "handed back as it was, a nested compound member stays");
    let flagged = "a hidden, locked or guide member";
    for (target, why) in [(hidden_only, flagged), (locked_only, flagged), (nested, "a member that isn't a path")] {
        install_wat(&mut s, &reshape("test.engine.compound.reshape", target, json!({})));
        let flatten = tpl::returning(
            &tpl::manifest("test.engine.compound.flatten", "filter", "{}"),
            &json!({"objects": [{"id": target.0, "type": "path"}]}).to_string(),
        );
        install_wat(&mut s, &flatten);
        let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        for id in ["test.engine.compound.reshape", "test.engine.compound.flatten"] {
            let e = s.execute("plugin.run", &json!({"id": id, "ids": [target.0]})).unwrap_err().to_string();
            assert!(e.contains(&format!("compound path {} has {why}", target.0)), "{id}: {e}");
            assert_eq!((s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len()), before, "{id}");
        }
    }
    // Without such members, new geometry replaces the members: one per subpath, in the old members' places.
    install_wat(&mut s, &reshape("test.engine.compound.reshape", plain, json!({})));
    run(&mut s, "plugin.run", json!({"id": "test.engine.compound.reshape", "ids": [plain.0]}));
    let now = members(&s, plain);
    assert_eq!(now.iter().map(|m| m.3.clone()).collect::<Vec<_>>(), [Some(square_at(200.0)), Some(square_at(240.0))]);
    assert!(now.iter().all(|m| m.1 && !m.2), "shown and unlocked members: {now:?}");
    assert_eq!(now.iter().map(|m| m.0).collect::<Vec<_>>(), [c, d], "the members keep their places' ids");
    // A guide member is refused the same way, unless the output sets `guide` for the whole object.
    let guide_of = |s: &mut Session| {
        let [e, f, ..] = new_ids(s);
        let mut guide_member = Node::path(e, square_at(280.0), Appearance::default());
        if let NodeKind::Path { guide, .. } = &mut guide_member.kind {
            *guide = true;
        }
        compound_of(s, vec![guide_member, Node::path(f, square_at(320.0), Appearance::default())])
    };
    let guides = |s: &Session, id: NodeId| match &node(s, id).kind {
        NodeKind::Compound { children, .. } => children.iter().map(|c| matches!(c.kind, NodeKind::Path { guide: true, .. })).collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let guide = guide_of(&mut s);
    install_wat(&mut s, &reshape("test.engine.compound.reshape", guide, json!({})));
    let err = s.execute("plugin.run", &json!({"id": "test.engine.compound.reshape", "ids": [guide.0]})).unwrap_err().to_string();
    assert!(err.contains("guide member"), "{err}");
    let flatten = tpl::returning(
        &tpl::manifest("test.engine.compound.flatten.unflagged", "filter", "{}"),
        &json!({"objects": [{"id": guide.0, "type": "path"}]}).to_string(),
    );
    install_wat(&mut s, &flatten);
    let err = s.execute("plugin.run", &json!({"id": "test.engine.compound.flatten.unflagged", "ids": [guide.0]})).unwrap_err().to_string();
    assert!(err.contains(&format!("compound path {} has {flagged}", guide.0)), "{err}");
    assert_eq!(guides(&s, guide), [true, false], "a refused flatten leaves the guide member as it was");
    for (id, on) in [("test.engine.compound.unguide", false), ("test.engine.compound.reguide", true)] {
        let target = guide_of(&mut s);
        install_wat(&mut s, &reshape(id, target, json!({ "guide": on })));
        run(&mut s, "plugin.run", json!({"id": id, "ids": [target.0]}));
        assert_eq!(members(&s, target).iter().map(|m| m.3.clone()).collect::<Vec<_>>(), [Some(square_at(200.0)), Some(square_at(240.0))], "{id}");
        assert_eq!(guides(&s, target), [on, on], "{id}: every new member takes the output's `guide`");
    }
    // Turning it into a plain path is allowed the same way when the output sets `guide`.
    let target = guide_of(&mut s);
    let flatten = tpl::returning(
        &tpl::manifest("test.engine.compound.flatten.guide", "filter", "{}"),
        &json!({"objects": [{"id": target.0, "type": "path", "guide": true}]}).to_string(),
    );
    install_wat(&mut s, &flatten);
    run(&mut s, "plugin.run", json!({"id": "test.engine.compound.flatten.guide", "ids": [target.0]}));
    assert!(matches!(node(&s, target).kind, NodeKind::Path { guide: true, .. }), "{:?}", node(&s, target).kind);
}

#[test]
fn failing_plugins_leave_the_document_and_history_alone() {
    let mut s = session();
    rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "select.all", json!({}));
    let man = |id: &str| tpl::manifest(id, "filter", "{}");
    install_wat(&mut s, &tpl::module(&man("test.engine.trap"), "unreachable", "", 1));
    install_wat(&mut s, &tpl::returning(&man("test.engine.far"), r#"{"objects":[{"path":{"subpaths":[{"anchors":[{"p":[0,0]},{"p":[1e9,0]}]}]}}]}"#));
    install_wat(&mut s, &tpl::returning(&man("test.engine.declines"), r#"{"error":"Select two paths."}"#));
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for id in ["test.engine.trap", "test.engine.far", "test.engine.declines", "test.engine.missing"] {
        let e = s.execute("plugin.run", &json!({"id": id})).unwrap_err();
        if id == "test.engine.declines" {
            assert!(e.to_string().contains("Select two paths."), "{e}");
        }
        assert_eq!(s.doc().unwrap().doc, before, "{id}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{id}");
    }
}

/// A filter's output may report a `notice`, which `plugin.run` returns once the output is applied,
/// escaped and capped by the host, with the plug-in's name as `pluginName`. It needs no permission: a filter granted none reports one too.
/// A `notice` that is not a string refuses the output, and the document and history stay as they
/// were.
#[test]
fn a_filter_s_notice_is_returned_once_its_output_is_applied() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000").0;
    let quiet = "test.engine.notice.none";
    install(&mut s, &asking(quiet, "[]", &json!({"objects": [], "notice": "Nothing to tidy"})));
    let r = run(&mut s, "plugin.run", json!({"id": quiet}));
    assert_eq!((&r["plugin"], &r["notice"]), (&json!(quiet), &json!("Nothing to tidy")));
    assert_eq!(r["pluginName"], json!(format!("Test {quiet}")));
    let reading = |s: &mut Session, id: &str, output: &Value| {
        let data = vectorcraft_format::base64_encode(&asking(id, r#"["doc.read"]"#, output));
        run(s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"], "replace": true}))
    };
    let noisy = "test.engine.notice.escaped";
    let long = format!("Done\u{202E}\n{}", "x".repeat(500));
    reading(&mut s, noisy, &json!({"objects": [{"id": id}], "notice": long}));
    let shown = run(&mut s, "plugin.run", json!({"id": noisy, "ids": [id]}))["notice"].as_str().unwrap_or_default().to_string();
    assert!(shown.starts_with("Done\\u{202E}\\u{000A}xx") && shown.ends_with('…'), "{shown}");
    assert_eq!(shown.chars().count(), vectorcraft_plugins::objects::MAX_NOTICE_CHARS);
    let plain = "test.engine.notice.plain";
    reading(&mut s, plain, &json!({"objects": [{"id": id}]}));
    let r = run(&mut s, "plugin.run", json!({"id": plain, "ids": [id]}));
    assert!(r.get("notice").is_none() && r.get("pluginName").is_none(), "{r}");
    let bad = "test.engine.notice.bad";
    install(&mut s, &asking(bad, "[]", &json!({"objects": [], "notice": 3})));
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let e = s.execute("plugin.run", &json!({"id": bad})).unwrap_err().to_string();
    assert!(e.contains("`notice` must be a string with visible text"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// A plug-in command's result carries its run's `notice` beside the command's id, and so does the
/// step of a batch that runs it.
#[test]
fn a_plugin_command_returns_its_run_s_notice() {
    let mut s = session();
    let id = "test.engine.notice.command";
    let commands = r#"[{"id":"count","label":"Count"}]"#;
    install_wat(&mut s, &tpl::returning(&with_commands(id, "filter", commands), r#"{"objects":[],"notice":"Counted 0 objects"}"#));
    let count = crate::cmd::plugin::command_id(id, "count");
    let r = run(&mut s, &count, json!({}));
    assert_eq!((&r["command"], &r["notice"]), (&json!("count"), &json!("Counted 0 objects")));
    let batch = run(&mut s, "command.batch", json!({"commands": [{"command": count, "params": {}}]}));
    assert!(batch.to_string().contains("Counted 0 objects"), "{batch}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A batch step that runs a command of a plug-in an earlier step installs is refused with params that
/// are not an object before the plug-in is installed, and so is a batch's preview that names such a
/// command. While the plug-in is not installed, the command with an object or null params is unknown,
/// and so is a command id that is not a plug-in's, whatever its params are.
#[test]
fn a_batch_checks_the_params_of_a_command_whose_plugin_it_installs() {
    let mut s = session();
    let id = "test.engine.batch.params";
    let commands = r#"[{"id":"count","label":"Count"}]"#;
    let wasm = wat::parse_str(tpl::returning(&with_commands(id, "filter", commands), r#"{"objects":[]}"#)).unwrap();
    let install = json!({"command": "plugin.install", "params": {"dataBase64": vectorcraft_format::base64_encode(&wasm)}});
    let count = crate::cmd::plugin::command_id(id, "count");
    let step = |params: &Value| json!({"command": count, "params": params});
    for (params, got) in [(json!([]), "an array"), (json!("all"), "a string"), (json!(1), "a number"), (json!(true), "true or false")] {
        let refused = format!("invalid parameters for `{count}`: the params must be an object, not {got}");
        for batch in [
            json!({"commands": [install, step(&params)]}),
            json!({"commands": [install], "discard": true, "preview": step(&params)}),
            json!({"commands": [install], "discard": true, "preview": {"command": "command.batch", "params": {"commands": [install, step(&params)]}}}),
        ] {
            assert_eq!(s.execute("command.batch", &batch).unwrap_err().to_string(), refused, "{batch}");
            assert!(vectorcraft_plugins::registry::get(id).is_none(), "nothing is installed: {batch}");
        }
    }
    for (command, params) in [(count.as_str(), json!({})), (count.as_str(), json!(null)), ("nope", json!([]))] {
        let error = s.execute("command.batch", &json!({"commands": [{"command": command, "params": params}]})).unwrap_err().to_string();
        assert!(error.contains(&format!("unknown command `{command}`")), "{error}");
    }
    let ran = run(&mut s, "command.batch", json!({"commands": [install, step(&json!({}))]}));
    assert_eq!(ran["results"][1]["command"], "count", "{ran}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A filter `id` with the one parameter `name`, which its command `count` has too.
fn with_parameter(id: &str, name: &str) -> Vec<u8> {
    let params = json!({name: {"type": "number", "min": 0, "max": 10, "default": 0}});
    let commands = json!([{"id": "count", "label": "Count", "params": params}]);
    let manifest = json!({"id": id, "name": "Parameter Test", "version": "1", "kind": "filter", "params": params, "commands": commands});
    wat::parse_str(tpl::returning(&manifest.to_string(), r#"{"objects":[]}"#)).unwrap()
}

/// A batch step that runs a plug-in which an earlier step replaces takes the parameters of the new version, and is
/// refused with one that only the version before it took.
#[test]
fn a_batch_checks_a_run_against_the_version_an_earlier_step_installs() {
    let mut s = session();
    let id = "test.engine.batch.replaced";
    let count = crate::cmd::plugin::command_id(id, "count");
    let data = vectorcraft_format::base64_encode(&with_parameter(id, "after"));
    let replace = json!({"command": "plugin.install", "params": {"dataBase64": data, "replace": true}});
    for (command, named) in [("plugin.run", json!({"id": id, "ids": []})), (count.as_str(), json!({"ids": []}))] {
        let batch = |name: &str| {
            let mut params = named.clone();
            params["params"] = json!({name: 1});
            json!({"commands": [replace, {"command": command, "params": params}]})
        };
        install(&mut s, &with_parameter(id, "before"));
        let ran = run(&mut s, "command.batch", batch("after"));
        assert_eq!(ran["results"][1]["plugin"], id, "{command}: {ran}");
        install(&mut s, &with_parameter(id, "before"));
        let refused = s.execute("command.batch", &batch("before")).unwrap_err().to_string();
        assert!(refused.contains("batch step 1") && refused.contains("unknown parameter `params.before`"), "{command}: {refused}");
    }
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// While a newer version of a plug-in is still loading, a parameter that only this version takes passes the check made
/// before the run, which installs the version first. One that it does not take is refused once it is installed.
#[test]
fn a_run_is_checked_against_the_version_that_is_still_loading() {
    // Removing a plug-in from a store records it with the key of the process's key store.
    vectorcraft_engine::store::grant_keys::keep_grant_keys_in_memory();
    let id = "test.engine.loading.params";
    let (folder, path) = store_with("plugin-loading-params", id);
    std::fs::write(&path, with_parameter(id, "after")).unwrap();
    let mut s = session();
    install(&mut s, &with_parameter(id, "before"));
    s.load_plugins_in_background(true);
    s.attach_plugin_store(folder.0.clone());
    assert!(s.plugins_loading(), "the stored version loads in the background");
    let params = |name: &str| json!({"id": id, "ids": [], "params": {name: 1}});
    assert_eq!(s.check_params("plugin.run", &params("after")).map_err(|e| e.to_string()), Ok(()));
    assert_eq!(run(&mut s, "plugin.run", params("after"))["plugin"], id);
    let refused = s.check_params("plugin.run", &params("before")).unwrap_err().to_string();
    assert!(refused.contains("unknown parameter `params.before`"), "{refused}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// Serialization checks the installed exporter's parameters while another plug-in loads.
#[test]
fn serialization_checks_the_installed_exporter_during_plugin_loads() {
    // Removing a plug-in from a store records it with the key of the process's key store.
    vectorcraft_engine::store::grant_keys::keep_grant_keys_in_memory();
    let loading = "test.engine.loading.serialize";
    let exporter = "test.engine.serialize.params";
    let (folder, _) = store_with("plugin-loading-serialize", loading);
    let mut s = session();
    let declared = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    install_wat(&mut s, &tpl::echo_exporter(&tpl::exporter(exporter, r#"["tlsp"]"#, declared), tpl::Echo::Params));
    s.load_plugins_in_background(true);
    s.attach_plugin_store(folder.0.clone());
    assert!(s.plugins_loading(), "the stored plug-in loads in the background");

    let params = json!({"format": format!("plugin.{exporter}"), "params": {"densty": 2}});
    let checked = s.check_params("document.serialize", &params).unwrap_err().to_string();
    let executed = s.execute("document.serialize", &params).unwrap_err().to_string();
    let expected = "unknown parameter `params.densty`; did you mean `params.density`?";
    assert!(checked.contains(expected), "{checked}");
    assert!(executed.contains(expected), "{executed}");

    run(&mut s, "plugin.remove", json!({"id": exporter}));
    run(&mut s, "plugin.remove", json!({"id": loading}));
}

#[test]
fn live_effect_plugins_reshape_editable_art_and_expand() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    // An effect that draws a triangle, and one that hands the geometry back.
    let tri = json!({"objects": [{"path": triangle()}]});
    install_wat(
        &mut s,
        &tpl::returning(&tpl::manifest("test.engine.tri", "effect", r#"{"size":{"type":"number","min":0,"max":10,"default":3}}"#), &tri.to_string()),
    );
    install_wat(&mut s, &tpl::module(&tpl::manifest("test.engine.echo", "effect", "{}"), tpl::ECHO, "", 1));
    let catalog = run(&mut s, "effect.list", json!({}))["catalog"].clone();
    let entry = catalog.as_array().unwrap().iter().find(|e| e["id"] == "plugin.test.engine.tri").expect("listed");
    assert_eq!((entry["label"].as_str(), entry["menu"].clone()), (Some("Test test.engine.tri…"), json!(["Effect", "Plug-ins"])));
    assert_eq!(entry["defaults"], json!({"size": 3.0}));
    // A filter can't be applied as an effect, nor an effect run as a filter.
    install(&mut s, DESATURATE);
    assert!(s.execute("effect.apply", &json!({"ids": [a.0], "effect": format!("plugin.{DESATURATE_ID}")})).is_err());
    assert!(s.execute("plugin.run", &json!({"id": "test.engine.tri"})).is_err());

    let effected = |s: &Session| {
        let n = node(s, a);
        let path = n.path_data().unwrap().clone();
        let b = path.bounds().unwrap();
        vectorcraft_render::effects::apply_geometry(&n.appearance.effects, &path, b)
    };
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "plugin.test.engine.echo"}));
    assert_eq!(effected(&s), *node(&s, a).path_data().unwrap(), "identity");
    // Re-evaluated when the object changes (non-destructive).
    run(&mut s, "select.all", json!({}));
    run(&mut s, "object.move", json!({"dx": 50, "dy": 0}));
    assert_eq!(effected(&s), *node(&s, a).path_data().unwrap());
    // A parameter of another type than the manifest gives it is refused.
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let wrong = json!({"ids": [a.0], "effect": "plugin.test.engine.tri", "params": {"size": "4 pt"}});
    let e = s.execute("effect.apply", &wrong).unwrap_err().to_string();
    assert!(e.contains("`size` must be a number"), "{e}");
    assert_eq!((s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len()), before);
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "plugin.test.engine.tri", "params": {"size": 4}}));
    assert_eq!(effected(&s), triangle());
    let e = s.execute("effect.setParams", &json!({"ids": [a.0], "index": 1, "params": {"size": true}})).unwrap_err().to_string();
    assert!(e.contains("`size` must be a number"), "{e}");
    assert_eq!(node(&s, a).appearance.effects[1].params, json!({"size": 4}));
    // Uninstalled: the geometry is drawn as it is.
    run(&mut s, "plugin.remove", json!({"id": "test.engine.tri"}));
    assert_eq!(effected(&s), *node(&s, a).path_data().unwrap());
    install_wat(&mut s, &tpl::returning(&tpl::manifest("test.engine.tri", "effect", "{}"), &tri.to_string()));
    // Expand Appearance bakes it.
    run(&mut s, "select.all", json!({}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let mut baked = None;
    s.doc().unwrap().doc.walk(|n| {
        if let Some(p) = n.path_data() {
            baked = Some(p.clone());
        }
    });
    assert_eq!(baked.unwrap().bounds(), triangle().bounds());
}

/// A live effect is given its object's fills and strokes, read only, and which of them it sits on;
/// a change of paint runs it again.
#[test]
fn live_effects_are_given_their_object_s_paints() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "paint.setStroke", json!({"ids": [id.0], "color": "#000000"}));
    run(&mut s, "stroke.set", json!({"ids": [id.0], "weight": 5}));
    // The red fill as the host writes paints: a JSON value, its keys sorted.
    let red = serde_json::to_value(&node(&s, id).appearance.fill().unwrap().paint).unwrap().to_string();
    let tri = json!({"objects": [{"path": triangle()}]}).to_string();
    // Each draws the triangle while it is given what it looks for, else hands the geometry back.
    let effect = |id: &str, given, needle: &str| tpl::when_given(&tpl::manifest(id, "effect", "{}"), given, needle, &tri);
    install_wat(&mut s, &effect("test.engine.wide", tpl::Given::Input, r#""width":5.0"#));
    install_wat(&mut s, &effect("test.engine.red", tpl::Given::Input, &format!(r#""fills":[{red}]"#)));
    install_wat(&mut s, &effect("test.engine.second", tpl::Given::Params, r#""item":{"stroke":1}"#));
    let effected = |s: &Session, item: Option<usize>| {
        let n = node(s, id);
        let path = n.path_data().unwrap().clone();
        let ctx = vectorcraft_render::effects::GeomContext::of(&n);
        let (effects, ctx) = match item {
            Some(i) => match &n.appearance.items[i] {
                vectorcraft_doc::AppearanceItem::Stroke(st) => (st.effects.clone(), ctx.item(&n.appearance.items[i])),
                other => panic!("not a stroke: {other:?}"),
            },
            None => (n.appearance.effects.clone(), ctx),
        };
        vectorcraft_render::effects::apply_geometry_with(&effects, &path, path.bounds().unwrap(), &ctx)
    };
    let own = node(&s, id).path_data().unwrap().clone();
    let remove = |s: &mut Session| run(s, "effect.remove", json!({"ids": [id.0], "index": 0, "item": null}));
    for effect in ["plugin.test.engine.wide", "plugin.test.engine.red"] {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": effect, "item": null}));
        assert_eq!(effected(&s, None), triangle(), "{effect}: given the 5 pt stroke and the red fill");
        remove(&mut s);
    }
    // Run again once the stroke is thinner.
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.wide", "item": null}));
    run(&mut s, "stroke.set", json!({"ids": [id.0], "weight": 3, "item": 1}));
    assert_eq!(effected(&s, None), own, "a 3 pt stroke");
    remove(&mut s);
    // On the second of two strokes, and not on the first.
    run(&mut s, "appearance.addStroke", json!({"ids": [id.0]}));
    let top = node(&s, id).appearance.items.len() - 1;
    for item in [1, top] {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.second", "item": item}));
    }
    assert_eq!(effected(&s, Some(1)), own, "the first stroke");
    assert_eq!(effected(&s, Some(top)), triangle(), "the second stroke");
}

/// Expand gives a plug-in effect on a fill the context drawing gives it (`_context.item`), so a
/// gradient fill is expanded into the shape the canvas fills.
#[test]
fn expanding_a_fill_gives_its_plug_in_effect_the_fill_it_sits_on() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
    let tri = json!({"objects": [{"path": triangle()}]}).to_string();
    let on_fill = tpl::when_given(&tpl::manifest("test.engine.onfill", "effect", "{}"), tpl::Given::Params, r#""item":{"fill":0}"#, &tri);
    install_wat(&mut s, &on_fill);
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.onfill", "item": fill}));
    // Drawn, the gradient fills the triangle: a point of it outside the rectangle is painted.
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let drawn = vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 40, 40, craft_geom::Affine::IDENTITY, &opts);
    assert_ne!(drawn.pixel(15, 1), [255, 255, 255, 255], "drawn as a triangle");
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.expand", json!({"steps": 2}));
    // The gradient's strips sit in a clip group whose clipping path is the shape filled.
    let group = s.doc().unwrap().selection.objects[0];
    let clip = node(&s, group).children().unwrap()[0].clone();
    assert_eq!(clip.path_data().unwrap().bounds(), triangle().bounds(), "the triangle the canvas fills");
}

/// A plug-in effect on a fill, before the fill's own 3D Revolve, is given the fill it sits on
/// (`_context.item`), so the fill revolves the shape the plug-in returns for it.
#[test]
fn a_fills_revolve_gives_the_plug_in_effect_before_it_the_fill_it_sits_on() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let tri = json!({"objects": [{"path": triangle()}]}).to_string();
    let on_fill = tpl::when_given(&tpl::manifest("test.engine.revolvefill", "effect", "{}"), tpl::Given::Params, r#""item":{"fill":0}"#, &tri);
    install_wat(&mut s, &on_fill);
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.revolvefill", "item": fill}));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "threeD.revolve", "item": fill}));
    let n = node(&s, id);
    // The same object with the triangle as its path and only the Revolve on its fill.
    let mut expected = n.clone();
    if let vectorcraft_doc::NodeKind::Path { path, .. } = &mut expected.kind {
        *path = triangle();
    }
    expected.appearance.items[fill].effects_mut().retain(|e| e.id == "threeD.revolve");
    let art = vectorcraft_render::effects::revolve_art(&n).unwrap();
    assert_eq!(art, vectorcraft_render::effects::revolve_art(&expected).unwrap(), "the fill revolves the triangle");
}

/// The manifest of a test live effect `id` that declares `paintOutput` (at `api` 2), or that
/// doesn't (`paints` off).
fn painting(id: &str, paints: bool) -> String {
    let declared = if paints { r#","api":2,"paintOutput":true"# } else { "" };
    format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect"{declared},"params":{{}}}}"#)
}

/// A 20 × 20 square at `x`, 40.
fn square_at(x: f64) -> PathData {
    PathData::single(SubPath::polyline(&[Point::new(x, 40.0), Point::new(x + 20.0, 40.0), Point::new(x + 20.0, 60.0), Point::new(x, 60.0)], true))
}

fn solid(hex: &str) -> Value {
    serde_json::to_value(Paint::solid(Color::from_hex(hex).unwrap())).unwrap()
}

/// The 200 × 200 top left of the document, drawn on white.
fn drawn(s: &Session) -> vectorcraft_render::Rendered {
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 200, 200, craft_geom::Affine::IDENTITY, &opts)
}

const WHITE: [u8; 4] = [255, 255, 255, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// A live effect that declares `paintOutput` draws each piece it returns by itself, with the paints
/// it gives (a piece without `fills` keeps the object's), in place of the object; the same output
/// from an effect that doesn't declare it is one path painted by the object's fill. Drawing and
/// export leave the document alone, and Expand Appearance writes the pieces as ordinary paths in
/// one undo step.
#[test]
fn a_painted_live_effect_draws_its_pieces_with_their_own_paints() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let out = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#00ff00")]}, {"path": square_at(80.0)}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.paints", true), &out));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.geometry", false), &out));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.geometry"}));
    let img = drawn(&s);
    assert_eq!((img.pixel(50, 50), img.pixel(90, 50), img.pixel(15, 15)), (RED, RED, WHITE), "without paintOutput the paint is ignored");
    run(&mut s, "effect.remove", json!({"ids": [id.0], "index": 0}));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.paints"}));
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let img = drawn(&s);
    assert_eq!((img.pixel(50, 50), img.pixel(90, 50), img.pixel(15, 15)), (GREEN, RED, WHITE), "each piece with its own paint");
    // An upstream paint edit reaches the piece that keeps the object's fill; Undo brings it back.
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "color": "#0000ff"}));
    assert_eq!((drawn(&s).pixel(50, 50), drawn(&s).pixel(90, 50)), (GREEN, BLUE));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(drawn(&s).pixel(90, 50), RED);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(drawn(&s).pixel(90, 50), BLUE);
    run(&mut s, "edit.undo", json!({}));
    let svg = s.execute("document.export", &json!({"format": "svg"})).unwrap();
    let svg = String::from_utf8(vectorcraft_format::base64_decode(svg["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(svg.contains("#00ff00") && svg.contains("#ff0000"), "{svg}");
    assert_eq!(s.doc().unwrap().doc, before, "drawing and export don't change the document");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // Expanded: two ordinary paths, green and red, and no live effect, as one undo step.
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "effect.expandAppearance", json!({}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let mut paths = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let Some(p) = n.path_data() {
            assert!(n.appearance.effects.is_empty(), "no live effect left");
            paths.push((p.bounds(), n.appearance.fill().map(|f| f.paint.clone())));
        }
    });
    let fill = |hex: &str| Some(Paint::solid(Color::from_hex(hex).unwrap()));
    assert_eq!(paths, [(square_at(40.0).bounds(), fill("#00ff00")), (square_at(80.0).bounds(), fill("#ff0000"))]);
    assert_eq!(drawn(&s).pixel(50, 50), GREEN);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, id).appearance.effects[0].id, "plugin.test.engine.paints");
}

/// A piece that an effect declaring `appearanceOutput` returns with 50% opacity, Multiply and
/// Offset Path keeps that look in SVG and PDF export, which leave the document alone, and Expand
/// Appearance writes it as an ordinary path that draws the same, with the opacity and blending
/// mode applied once, in one undo step.
#[test]
fn a_painted_piece_s_look_is_exported_and_expanded() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let piece = json!({"path": square_at(40.0), "fills": [solid("#00ff00")], "opacity": 0.5, "blend": "Multiply",
        "effects": [{"id": "path.offsetPath", "params": {"offset": 5}}]});
    let manifest =
        r#"{"id":"test.engine.looks","name":"Looks","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{}}"#;
    install_wat(&mut s, &tpl::returning(manifest, &json!({ "objects": [piece] }).to_string()));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.looks"}));
    assert_eq!(run(&mut s, "plugin.info", json!({"id": "test.engine.looks"}))["lastError"], Value::Null);
    let near = |got: [u8; 4], want: [u8; 3]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 8);
    let img = drawn(&s);
    let (inside, grown, outside) = (img.pixel(50, 50), img.pixel(37, 50), img.pixel(32, 50));
    assert!(near(inside, [128, 255, 128]) && near(grown, [128, 255, 128]), "half green, grown by the offset: {inside:?} {grown:?}");
    assert_eq!((outside, img.pixel(15, 15)), (WHITE, WHITE));
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let svg = s.execute("document.export", &json!({"format": "svg"})).unwrap();
    let svg = String::from_utf8(vectorcraft_format::base64_decode(svg["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(svg.contains("#00ff00") && svg.contains("multiply") && svg.contains("0.5"), "{svg}");
    let pdf = s.execute("document.export", &json!({"format": "pdf"})).unwrap();
    let pdf = vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().unwrap()).unwrap();
    assert!(pdf.windows(9).any(|w| w == b"/Multiply"), "the PDF sets the blending mode");
    let back = vectorcraft_pdf::import(&pdf).unwrap();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let read = vectorcraft_render::Renderer::new().render(&back, 200, 200, craft_geom::Affine::IDENTITY, &opts);
    let (got_inside, got_grown) = (read.pixel(50, 50), read.pixel(37, 50));
    assert!(
        near(got_inside, [128, 255, 128]) && near(got_grown, [128, 255, 128]),
        "the PDF's piece is half green and grown: {got_inside:?} {got_grown:?}"
    );
    assert_eq!(read.pixel(32, 50), WHITE);
    assert_eq!(s.doc().unwrap().doc, before, "export doesn't change the document");
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "effect.expandAppearance", json!({}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let (mut opacity, mut multiplies) = (1.0_f32, 0);
    s.doc().unwrap().doc.walk(|n| {
        assert!(n.appearance.effects.iter().all(|e| !e.id.starts_with("plugin.")), "no plug-in effect left");
        opacity *= n.opacity;
        multiplies += usize::from(n.blend == vectorcraft_color::BlendMode::Multiply);
    });
    assert_eq!((opacity, multiplies), (0.5, 1), "the look applies once");
    let img = drawn(&s);
    assert_eq!((img.pixel(50, 50), img.pixel(37, 50), img.pixel(32, 50)), (inside, grown, outside), "expanded, it draws the same");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, id).appearance.effects[0].id, "plugin.test.engine.looks");
}

/// On a fill, a painted effect returns only fills: they replace that fill on each piece. A result
/// that breaks a rule (strokes from an effect on a fill, a swatch the document doesn't have) is
/// refused whole: the object is drawn as if the effect weren't there, and `plugin.info` names the
/// plug-in and the field.
#[test]
fn a_painted_effect_on_a_fill_and_refused_results() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let fills = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#00ff00")]}]}).to_string();
    let strokes = json!({"objects": [{"path": square_at(40.0), "strokes": [{"paint": solid("#00ff00"), "width": 2}]}]}).to_string();
    let mut gone = solid("#00ff00");
    gone["swatch"] = json!("Not a swatch");
    let unknown = json!({"objects": [{"path": square_at(40.0), "fills": [gone]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.fillpaint", true), &fills));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.strokepaint", true), &strokes));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.swatchpaint", true), &unknown));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.fillpaint", "item": fill}));
    let img = drawn(&s);
    assert_eq!((img.pixel(50, 50), img.pixel(15, 15)), (GREEN, WHITE), "the fill's piece, green");
    assert_eq!(run(&mut s, "plugin.info", json!({"id": "test.engine.fillpaint"}))["lastError"], Value::Null);
    // A second painted effect on the same fill paints what it returns too.
    let blue = json!({"objects": [{"path": square_at(80.0), "fills": [solid("#0000ff")]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.bluepaint", true), &blue));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.bluepaint", "item": fill}));
    let img = drawn(&s);
    assert_eq!((img.pixel(90, 50), img.pixel(50, 50), img.pixel(15, 15)), (BLUE, WHITE, WHITE), "the second effect's piece, blue");
    run(&mut s, "effect.remove", json!({"ids": [id.0], "index": 1, "item": fill}));
    run(&mut s, "effect.remove", json!({"ids": [id.0], "index": 0, "item": fill}));
    for (effect, item, field) in
        [("test.engine.strokepaint", json!(fill), "objects[0].strokes"), ("test.engine.swatchpaint", Value::Null, "objects[0].fills[0].swatch")]
    {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": format!("plugin.{effect}"), "item": item}));
        let img = drawn(&s);
        assert_eq!((img.pixel(50, 50), img.pixel(15, 15)), (WHITE, RED), "{effect}: drawn as it is");
        let e = run(&mut s, "plugin.info", json!({"id": effect}))["lastError"].as_str().unwrap_or_default().to_string();
        assert!(e.starts_with(&format!("Test {effect}: ")) && e.contains(field), "{effect}: {e}");
        let n = node(&s, id);
        let kept = if item.is_null() { n.appearance.effects.clone() } else { n.appearance.items[fill].effects().to_vec() };
        assert_eq!(kept.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), [format!("plugin.{effect}")], "the effect record stays");
        run(&mut s, "effect.remove", json!({"ids": [id.0], "index": 0, "item": item}));
    }
}

/// A failed object effect must not disappear when projected type is outlined.
#[test]
fn outlining_projected_type_refuses_failed_object_plugins() {
    let (mut s, _) = crate::tests_persp_select::persp_session();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 430, "y": 400, "text": "HELLO", "size": 48}))["id"].as_u64().unwrap());
    run(&mut s, "perspective.attach", json!({"ids": [t.0], "plane": "right"}));
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    let painted = "test.engine.outlinepaint";
    let plain = "test.engine.outlineplain";
    install_wat(&mut s, &tpl::returning(&painting(painted, true), &leaf_square()));
    install_wat(&mut s, &tpl::returning(&painting(plain, false), "invalid JSON"));
    for plugin in [painted, plain, "test.engine.outlineabsent"] {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(t).unwrap().appearance.effects =
            vec![vectorcraft_doc::Effect { id: format!("plugin.{plugin}"), params: json!({}), visible: true }];
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let redo = s.doc().unwrap().history.redo.len();
        let selection = s.doc().unwrap().selection.objects.clone();
        for command in ["type.createOutlines", "object.expand"] {
            let error = s.execute(command, &json!({})).unwrap_err();
            assert!(
                matches!(error, EngineError::Other(message) if message.starts_with("Create Outlines: Perspective geometry effects")),
                "{command}: {plugin}"
            );
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(s.doc().unwrap().history.undo.len(), undo);
            assert_eq!(s.doc().unwrap().history.redo.len(), redo);
            assert_eq!(s.doc().unwrap().selection.objects, selection);
        }
    }
    run(&mut s, "plugin.remove", json!({"id": painted}));
    run(&mut s, "plugin.remove", json!({"id": plain}));
}

/// A fill's Drop Shadow before a painted effect that returns two fills, and a 200% Transform effect
/// after it: the shadow of each returned fill follows the Transform effect. The square the effect
/// returns spans 25 to 65 pt once scaled about the center of the square with its shadow, so both
/// half-opaque shadows, 20 pt to the right, cover 80 pt as they cover 70 pt.
#[test]
fn a_shadow_on_each_fill_a_painted_effect_returns_follows_the_transform_after_it() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let out = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#00ff00"), solid("#0000ff")]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.shadowedfills", true), &out));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    for (effect, params) in [
        ("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "opacity": 50})),
        ("plugin.test.engine.shadowedfills", json!({})),
        ("distort.transform", json!({"scaleH": 200, "scaleV": 200})),
    ] {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": effect, "params": params, "item": fill}));
    }
    let img = drawn(&s);
    let (near, far) = (img.pixel(70, 50), img.pixel(80, 50));
    assert_ne!(near, WHITE, "the shadows reach past the square");
    assert_eq!(far, near, "both shadows at 20 pt");
}

/// A Transform effect with Scale Strokes & Effects on after a painted effect on a fill leaves the
/// Drop Shadow after it as it is on every paint the piece is drawn with.
#[test]
fn a_transform_after_a_painted_fill_effect_leaves_the_later_shadow_on_every_paint() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let two = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#00ff00"), solid("#0000ff")]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.twopaints", true), &two));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.twopaints", "item": fill}));
    let mut n = node(&s, id);
    let later = [
        vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"scaleH": 200, "scaleV": 200, "strokes": true}), visible: true },
        vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({"x": 10.0, "y": 0.0, "blur": 0.0}), visible: true },
    ];
    n.appearance.items[fill].effects_mut().extend(later);
    let art = vectorcraft_render::effects::reshape(Some(&s.doc().unwrap().doc), &n, None).unwrap();
    let mut offsets = vec![];
    art.walk(&mut |m| {
        for item in &m.appearance.items {
            for r in vectorcraft_render::effects::raster_effects(item.effects()) {
                if let vectorcraft_render::effects::RasterFx::DropShadow { dx, dy, .. } = r {
                    offsets.push((dx, dy));
                }
            }
        }
    });
    assert_eq!(offsets, [(10.0, 0.0), (10.0, 0.0)], "one shadow on each of the piece's two fills");
}

/// A result refused for a swatch the document doesn't have stays cached: once the document has the
/// swatch, the next check of that result clears the error.
#[test]
fn a_refused_swatch_s_error_clears_once_the_document_has_the_swatch() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let mut later = solid("#00ff00");
    later["swatch"] = json!("Later");
    let output = json!({"objects": [{"path": square_at(40.0), "fills": [later]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.laterswatch", true), &output));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.laterswatch"}));
    drawn(&s);
    assert!(run(&mut s, "plugin.info", json!({"id": "test.engine.laterswatch"}))["lastError"].is_string());
    run(&mut s, "swatch.new", json!({"name": "Later", "color": "#00ff00", "global": true}));
    drawn(&s);
    assert_eq!(run(&mut s, "plugin.info", json!({"id": "test.engine.laterswatch"}))["lastError"], Value::Null);
}

/// An effect that paints nothing has no references to check, so replacing a refused painted effect
/// with one clears the refusal's error once it runs.
#[test]
fn a_replacement_that_paints_nothing_clears_a_refused_swatch_s_error() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let mut gone = solid("#00ff00");
    gone["swatch"] = json!("Absent");
    let output = json!({"objects": [{"path": square_at(40.0), "fills": [gone]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.replaced", true), &output));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.replaced"}));
    drawn(&s);
    assert!(run(&mut s, "plugin.info", json!({"id": "test.engine.replaced"}))["lastError"].is_string());
    install_wat(&mut s, &tpl::returning(&painting("test.engine.replaced", false), &output));
    drawn(&s);
    assert_eq!(run(&mut s, "plugin.info", json!({"id": "test.engine.replaced"}))["lastError"], Value::Null);
}

/// A painted effect on a group may link its pieces to the document's swatches.
#[test]
fn a_painted_group_effect_links_to_the_document_s_swatches() {
    let mut s = session();
    rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00", "global": true}));
    run(&mut s, "select.all", json!({}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let mut leaf = solid("#00ff00");
    leaf["swatch"] = json!("Leaf");
    let out = json!({"objects": [{"path": square_at(40.0), "fills": [leaf]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.grouppaint", true), &out));
    run(&mut s, "effect.apply", json!({"ids": [g.0], "effect": "plugin.test.engine.grouppaint"}));
    let img = drawn(&s);
    assert_eq!((img.pixel(50, 50), img.pixel(15, 15)), (GREEN, WHITE), "the group's piece, green");
}

/// A painted effect on a group leaves the group's art as it is when a path in it has a linked
/// opacity mask, which can't take the pieces as the path does: the mask still covers the path.
#[test]
fn a_painted_group_effect_leaves_art_with_a_linked_mask_as_it_is() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    let m = rect(&mut s, 10.0, "#ffffff");
    run(&mut s, "select.set", json!({"ids": [a.0, m.0]}));
    run(&mut s, "transparency.makeOpacityMask", json!({}));
    rect(&mut s, 100.0, "#0000ff");
    run(&mut s, "select.all", json!({}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let out = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#00ff00")]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.maskedpaint", true), &out));
    run(&mut s, "effect.apply", json!({"ids": [g.0], "effect": "plugin.test.engine.maskedpaint"}));
    let art = vectorcraft_render::effects::evaluate_container(Some(&s.doc().unwrap().doc), &node(&s, g)).unwrap();
    let mut masked = vec![];
    art.walk(&mut |c| masked.extend(c.extras().mask.as_ref().map(|k| (c.geometric_bounds(), k.art.geometric_bounds()))));
    assert!(!masked.is_empty(), "the masked path");
    for (path, mask) in masked {
        assert_eq!(path, mask, "the mask covers the path");
    }
}

/// The output of a painted effect that returns one green square linked to swatch `Leaf`.
fn leaf_square() -> String {
    let mut leaf = solid("#00ff00");
    leaf["swatch"] = json!("Leaf");
    json!({"objects": [{"path": square_at(40.0), "fills": [leaf]}]}).to_string()
}

/// A Pathfinder operation and baked appearance take a painted effect's pieces, swatch links
/// included, as the canvas draws them: a group with a painted effect inside a group with a live
/// Pathfinder effect draws the green piece, and baking a path's appearance gives the piece linked
/// to the swatch.
#[test]
fn pathfinder_and_baked_appearance_take_painted_pieces_with_swatch_links() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.leafpaint", true), &leaf_square()));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let inner = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [inner.0], "effect": "plugin.test.engine.leafpaint"}));
    let outer = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [outer.0], "effect": "pathfinder.add"}));
    let img = drawn(&s);
    assert_eq!((img.pixel(50, 50), img.pixel(15, 15)), (GREEN, WHITE), "the Pathfinder operation takes the green piece");

    let id = rect(&mut s, 120.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.leafpaint"}));
    let st = s.doc().unwrap();
    let baked = vectorcraft_render::effects::bake_appearance(Some(&st.doc), st.doc.node(id).unwrap()).unwrap();
    let mut fills = vec![];
    baked.walk(&mut |n| {
        if let Some(p) = n.path_data() {
            fills.push((p.bounds(), n.appearance.fill().map(|f| f.paint.clone())));
        }
    });
    let mut leaf = Paint::solid(Color::from_hex("#00ff00").unwrap());
    if let Paint::Solid { swatch, .. } = &mut leaf {
        *swatch = Some("Leaf".into());
    }
    assert_eq!(fills, [(square_at(40.0).bounds(), Some(leaf))]);
}

/// A swatch-linked piece on screen is drawn when the path it comes from is off screen: the
/// renderer's bounds of the path take in the piece.
#[test]
fn a_swatch_linked_piece_is_not_culled_with_its_off_screen_path() {
    let mut s = session();
    let id = rect(&mut s, 500.0, "#ff0000");
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.culled", true), &leaf_square()));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.culled"}));
    assert_eq!(drawn(&s).pixel(50, 50), GREEN);
}

/// The renderer measures a painted piece with its own strokes: a piece off screen whose wide stroke
/// reaches the view is drawn, and the bounds raster effects work over take in that stroke, on a
/// path with no stroke of its own and with a blur on the stroke the effect is on.
#[test]
fn a_piece_s_own_stroke_counts_in_the_bounds_of_what_is_drawn() {
    let mut s = session();
    let wide = json!({"objects": [{"path": square_at(-120.0), "strokes": [{"paint": solid("#00ff00"), "width": 300}]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.widestroke", true), &wide));
    let id = rect(&mut s, -300.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.widestroke"}));
    assert_eq!(drawn(&s).pixel(30, 50), GREEN, "only the piece's stroke is on screen");
    let bounds = |s: &Session, id: NodeId| vectorcraft_render::drawn_bounds(&s.doc().unwrap().doc, &node(s, id)).unwrap();
    assert!(bounds(&s, id).x1 >= 50.0, "{:?}", bounds(&s, id));

    let blurred = rect(&mut s, -300.0, "#ff0000");
    run(&mut s, "paint.setStroke", json!({"ids": [blurred.0], "color": "#0000ff"}));
    let stroke = node(&s, blurred).appearance.items.iter().position(|i| !i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"ids": [blurred.0], "effect": "plugin.test.engine.widestroke", "item": stroke}));
    run(&mut s, "effect.apply", json!({"ids": [blurred.0], "effect": "blur.gaussian", "params": {"radius": 10}, "item": stroke}));
    assert!(bounds(&s, blurred).x1 > 55.0, "the blur spreads the piece's stroke: {:?}", bounds(&s, blurred));
}

/// A retained renderer's kept bounds follow the document's swatches: a swatch-linked piece on
/// screen appears when its swatch is added, though the path it comes from is off screen.
#[test]
fn a_retained_renderer_shows_a_piece_once_its_swatch_exists() {
    let mut s = session();
    let id = rect(&mut s, 500.0, "#ff0000");
    install_wat(&mut s, &tpl::returning(&painting("test.engine.lateleaf", true), &leaf_square()));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.lateleaf"}));
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = vectorcraft_render::Renderer::new();
    let at_piece = |r: &mut vectorcraft_render::Renderer, s: &Session| {
        r.render(&s.doc().unwrap().doc, 200, 200, craft_geom::Affine::IDENTITY, &opts).pixel(50, 50)
    };
    assert_eq!(at_piece(&mut r, &s), WHITE, "the piece is refused");
    run(&mut s, "select.none", json!({}));
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
    assert_eq!(at_piece(&mut r, &s), GREEN, "the piece is drawn with its swatch");
}

/// Object › Expand of a gradient fill works piece by piece, for a painted effect on the object and
/// on the fill: a piece that keeps the gradient has it expanded, and a piece with a paint of its own,
/// here linked to the document's swatch, keeps that paint on its own path.
#[test]
fn expanding_a_gradient_fill_keeps_each_piece_s_own_paint() {
    for on_fill in [false, true] {
        let mut s = session();
        let id = rect(&mut s, 10.0, "#ff0000");
        run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
        run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
        let mut leaf = solid("#00ff00");
        leaf["swatch"] = json!("Leaf");
        let out = json!({"objects": [{"path": square_at(40.0), "fills": [leaf]}, {"path": square_at(100.0)}]}).to_string();
        install_wat(&mut s, &tpl::returning(&painting("test.engine.expandref", true), &out));
        let item = if on_fill { json!(node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap()) } else { Value::Null };
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.expandref", "item": item}));
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.expand", json!({"object": false, "fill": true, "stroke": false}));
        let img = drawn(&s);
        assert_eq!((img.pixel(15, 15), img.pixel(50, 50)), (WHITE, GREEN), "on_fill {on_fill}: the input is gone and the piece keeps its paint");
        assert!(![WHITE, GREEN].contains(&img.pixel(110, 50)), "on_fill {on_fill}: the other piece shows the gradient");
        let mut own = Paint::solid(Color::from_hex("#00ff00").unwrap());
        if let Paint::Solid { swatch, .. } = &mut own {
            *swatch = Some("Leaf".into());
        }
        let mut kept = vec![];
        let mut plugins = 0;
        s.doc().unwrap().doc.walk(|n| {
            plugins += n
                .appearance
                .effects
                .iter()
                .chain(n.appearance.items.iter().flat_map(|i| i.effects()))
                .filter(|e| e.id.starts_with("plugin."))
                .count();
            if n.path_data().is_some_and(|p| p.bounds() == square_at(40.0).bounds()) {
                kept.push(n.appearance.fill().map(|f| f.paint.clone()));
            }
        });
        assert_eq!(kept, [Some(own)], "on_fill {on_fill}");
        assert_eq!(plugins, 0, "on_fill {on_fill}: no live effect is left");
    }
}

/// `object.expand.info` measures each piece a painted effect returns: a piece whose repeating
/// gradient needs more runs across it than are written (1,000) reports no gradient to expand, as
/// Expand leaves it a gradient, and the same gradient in 10 runs reports one.
#[test]
fn expand_info_measures_the_gradient_on_each_painted_piece() {
    for (end, expands) in [(120.0, true), (100.2, false)] {
        let mut s = session();
        let id = rect(&mut s, 10.0, "#ff0000");
        let gradient = json!({"kind": "linear", "spread": "repeat", "repeats": 10, "start": [100, 50], "end": [end, 50]});
        run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": gradient}));
        let out = json!({"objects": [{"path": square_at(100.0)}]}).to_string();
        install_wat(&mut s, &tpl::returning(&painting("test.engine.expandruns", true), &out));
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.expandruns"}));
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        let info = s.execute("object.expand.info", &json!({})).unwrap();
        assert_eq!((info["gradient"].clone(), info["fill"].clone()), (json!(expands), json!(expands)), "{end}");
        let only_fill = s.execute("object.expand", &json!({"object": false, "fill": true, "stroke": false}));
        assert_eq!(only_fill.is_ok(), expands, "{end}: {only_fill:?}");
    }
}

/// `object.expand.info` goes by the fills of the pieces a painted effect returns, whatever fill the
/// object has of its own: a gradient or a pattern that only a piece has is reported, and a gradient of
/// the object that no piece keeps is not, nor one that stays because the effect fails. Expand with only
/// Fill on changes the object in the same cases. An effect on the fill leaves Object nothing to expand,
/// so the menu item is on when a piece has such a fill.
#[test]
fn expand_info_goes_by_the_fills_of_the_painted_pieces() {
    use vectorcraft_color::{Gradient, GradientPaint};
    let gradient = serde_json::to_value(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())))).unwrap();
    let pattern = serde_json::to_value(Paint::Pattern { pattern: "Tiles".into(), xf: craft_geom::Affine::IDENTITY }).unwrap();
    let mut gone = solid("#00ff00");
    gone["swatch"] = json!("Not a swatch");
    // Whether the object has a gradient fill, the fills of the second piece, and the `fill` and `gradient` reported.
    let cases = [
        ("solid", false, solid("#0000ff"), (false, false)),
        ("pattern", false, pattern, (true, false)),
        ("gradient", false, gradient, (true, true)),
        ("replaced", true, solid("#0000ff"), (false, false)),
        ("failed", true, gone, (false, false)),
    ];
    for (name, own_gradient, second, (fill, gradient)) in cases {
        for on_fill in [false, true] {
            let what = format!("{name}, on_fill {on_fill}");
            let mut s = session();
            let id = rect(&mut s, 10.0, "#ff0000");
            // A plain path, as Object expands a live rectangle.
            s.edit("Set up", |d, _| {
                if let vectorcraft_doc::NodeKind::Path { live, .. } = &mut d.node_mut(id).unwrap().kind {
                    *live = None;
                }
                Ok(())
            })
            .unwrap();
            let tile = rect(&mut s, 300.0, "#00ff00");
            run(&mut s, "object.pattern.make", json!({"ids": [tile.0], "name": "Tiles", "edit": false}));
            if own_gradient {
                run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
            }
            let out = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#00ff00")]}, {"path": square_at(100.0), "fills": [second]}]});
            let plugin = format!("test.engine.infofills.{name}");
            install_wat(&mut s, &tpl::returning(&painting(&plugin, true), &out.to_string()));
            let item = if on_fill { json!(node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap()) } else { Value::Null };
            run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": format!("plugin.{plugin}"), "item": item}));
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            let info = run(&mut s, "object.expand.info", json!({}));
            assert_eq!((&info["fill"], &info["gradient"]), (&json!(fill), &json!(gradient)), "{what}");
            assert_eq!(info["object"], json!(!on_fill), "{what}");
            assert_eq!(crate::cmd::expand::has_expandable(&s), fill || !on_fill, "{what}");
            let only_fill = s.execute("object.expand", &json!({"object": false, "fill": true, "stroke": false}));
            assert_eq!(only_fill.is_ok(), fill, "{what}: {only_fill:?}");
        }
    }
}

/// Installs a painted live effect `plugin` that returns one square with the fill `piece`, and puts it on
/// object `id`, or on the object's `"fill"` or `"stroke"` when `on` names one.
fn add_painted_square(s: &mut Session, id: NodeId, plugin: &str, piece: &Value, on: Option<&str>) {
    let out = json!({"objects": [{"path": square_at(40.0), "fills": [piece]}]}).to_string();
    install_wat(s, &tpl::returning(&painting(plugin, true), &out));
    let item = on.map(|on| node(s, id).appearance.items.iter().position(|i| i.is_fill() == (on == "fill")).unwrap());
    run(s, "effect.apply", json!({"ids": [id.0], "effect": format!("plugin.{plugin}"), "item": item}));
}

/// The fill of a linear gradient.
fn gradient_piece() -> Value {
    serde_json::to_value(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())))).unwrap()
}

/// A selected compound shape of two squares, its own fill `#ff0000` and no stroke.
fn red_compound_shape(s: &mut Session) -> NodeId {
    let members = [rect(s, 10.0, "#00ff00"), rect(s, 15.0, "#0000ff")];
    run(s, "select.set", json!({"ids": members.map(|id| id.0)}));
    let shape = NodeId(run(s, "object.compoundShape.make", json!({"mode": "add"}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"ids": [shape.0], "color": "#ff0000"}));
    run(s, "select.set", json!({"ids": [shape.0]}));
    shape
}

/// How many gradient fills the document's objects have.
fn gradient_fills(s: &Session) -> usize {
    let mut count = 0;
    s.doc().unwrap().doc.walk(|n| {
        let gradient =
            |i: &&vectorcraft_doc::AppearanceItem| matches!(i, vectorcraft_doc::AppearanceItem::Fill(f) if matches!(f.paint, Paint::Gradient(_)));
        count += n.appearance.items.iter().filter(gradient).count();
    });
    count
}

/// Stroke makes a compound shape with a stroke the pieces that a painted effect on its fill returns, and
/// Fill then expands their gradients. `object.expand.info` reports such a gradient in `strokeArt`, and
/// not a gradient of the shape that no piece keeps.
#[test]
fn expand_info_reports_the_fills_of_the_pieces_of_a_stroked_compound_shape() {
    for fill in [true, false] {
        let mut s = session();
        let shape = red_compound_shape(&mut s);
        run(&mut s, "paint.setStroke", json!({"ids": [shape.0], "color": "#0000ff"}));
        add_painted_square(&mut s, shape, "test.engine.infoshape", &gradient_piece(), Some("fill"));
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((&info["fill"], &info["gradient"]), (&json!(true), &json!(true)));
        assert_eq!(info["strokeArt"], json!({"fill": true, "gradient": true}));
        run(&mut s, "object.expand", json!({"object": false, "stroke": true, "fill": fill}));
        assert_eq!(gradient_fills(&s), usize::from(!fill), "fill {fill}");
    }
    let mut s = session();
    let shape = red_compound_shape(&mut s);
    run(&mut s, "paint.setFill", json!({"ids": [shape.0], "gradient": {"kind": "linear"}}));
    run(&mut s, "paint.setStroke", json!({"ids": [shape.0], "color": "#0000ff"}));
    add_painted_square(&mut s, shape, "test.engine.infoshapesolid", &solid("#00ff00"), Some("fill"));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!((&info["fill"], &info["gradient"], &info["strokeArt"]), (&json!(false), &json!(false), &Value::Null));
}

/// `object.expand.info` reports no fill of a compound shape whose stroke has a painted effect that fails,
/// although its gradient fill has none: Stroke can't make the shape a path then, and Expand fails.
#[test]
fn expand_info_reports_no_fill_of_a_compound_shape_whose_stroke_effect_fails() {
    let mut gone = solid("#00ff00");
    gone["swatch"] = json!("Not a swatch");
    let mut s = session();
    let shape = red_compound_shape(&mut s);
    run(&mut s, "paint.setFill", json!({"ids": [shape.0], "gradient": {"kind": "linear"}}));
    run(&mut s, "paint.setStroke", json!({"ids": [shape.0], "color": "#0000ff"}));
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["strokeArt"], json!({"fill": true, "gradient": true}));
    add_painted_square(&mut s, shape, "test.engine.infoshapefails", &gone, Some("stroke"));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!((&info["fill"], &info["gradient"], &info["strokeArt"]), (&json!(false), &json!(false), &Value::Null));
    let expanded = s.execute("object.expand", &json!({"object": false}));
    assert!(expanded.is_err(), "{expanded:?}");
}

/// Object makes a compound shape with a painted effect of its own the pieces, stroke or not, so
/// `object.expand.info` reports their gradient without `strokeArt`.
#[test]
fn expand_info_reports_the_fills_of_the_pieces_of_a_compound_shape_with_an_effect() {
    for fill in [true, false] {
        let mut s = session();
        let shape = red_compound_shape(&mut s);
        add_painted_square(&mut s, shape, "test.engine.infoshapeown", &gradient_piece(), None);
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((&info["object"], &info["fill"], &info["gradient"]), (&json!(true), &json!(true), &json!(true)));
        assert_eq!(info["strokeArt"], Value::Null);
        run(&mut s, "object.expand", json!({"fill": fill}));
        assert_eq!(gradient_fills(&s), usize::from(!fill), "fill {fill}");
    }
}

/// `strokeArt` is left out when the pieces of another selected path have a gradient too, which Fill
/// expands with Stroke off.
#[test]
fn expand_info_leaves_out_stroke_art_beside_a_path_whose_piece_has_a_gradient() {
    let mut s = session();
    let shape = red_compound_shape(&mut s);
    run(&mut s, "paint.setFill", json!({"ids": [shape.0], "gradient": {"kind": "linear"}}));
    run(&mut s, "paint.setStroke", json!({"ids": [shape.0], "color": "#0000ff"}));
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["strokeArt"], json!({"fill": true, "gradient": true}));
    let path = rect(&mut s, 60.0, "#ff0000");
    add_painted_square(&mut s, path, "test.engine.infobeside", &gradient_piece(), Some("fill"));
    run(&mut s, "select.set", json!({"ids": [shape.0, path.0]}));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert_eq!((&info["fill"], &info["gradient"], &info["strokeArt"]), (&json!(true), &json!(true), &Value::Null));
}

/// `object.expand.info` reports a gradient that only a piece in the art of a symbol instance has in
/// `symbolArt`, as Fill reaches it with Object on.
#[test]
fn expand_info_reports_the_fills_of_the_pieces_in_symbol_art() {
    for (piece, gradient) in [(gradient_piece(), true), (solid("#00ff00"), false)] {
        let mut s = session();
        let path = rect(&mut s, 10.0, "#ff0000");
        add_painted_square(&mut s, path, "test.engine.infosymbol", &piece, Some("fill"));
        run(&mut s, "select.set", json!({"ids": [path.0]}));
        let instance = run(&mut s, "symbol.new", json!({"name": "Art"}))["id"].clone();
        run(&mut s, "select.set", json!({"ids": [instance]}));
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((&info["fill"], &info["gradient"]), (&json!(gradient), &json!(gradient)));
        assert_eq!(info["symbolArt"], json!({"fill": gradient, "stroke": false, "gradient": gradient}));
    }
}

/// Object › Expand of a pattern fill works piece by piece: a piece that keeps the pattern has its
/// tiles expanded, and a piece with a paint of its own keeps that paint.
#[test]
fn expanding_a_pattern_fill_keeps_each_piece_s_own_paint() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let tile = rect(&mut s, 300.0, "#00ff00");
    run(&mut s, "object.pattern.make", json!({"ids": [tile.0], "name": "Tiles", "edit": false}));
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "swatch": "Tiles"}));
    let out = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#0000ff")]}, {"path": square_at(100.0)}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.expandtiles", true), &out));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.expandtiles"}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.expand", json!({"object": false, "fill": true, "stroke": false}));
    let img = drawn(&s);
    assert_eq!((img.pixel(15, 15), img.pixel(50, 50)), (WHITE, BLUE), "the input is gone and the piece keeps its paint");
    assert!(near(img.pixel(110, 50), GREEN), "the other piece shows the tiles");
    let mut patterns = 0;
    s.doc().unwrap().doc.walk(|n| patterns += n.appearance.items.iter().filter(|i| matches!(i.paint(), Paint::Pattern { .. })).count());
    assert_eq!(patterns, 0, "the tiles are objects");
}

/// A path's bounds and the paints of its fills and strokes, each stroke with its weight.
type PaintedPath = (Option<craft_geom::Rect>, Vec<(Paint, Option<f64>)>);

/// The paths of `id`'s reshaped art that paint, in paint order, each with the fills and strokes of
/// it that paint.
fn painted_paths(s: &Session, id: NodeId) -> Vec<PaintedPath> {
    let st = s.doc().unwrap();
    let art = vectorcraft_render::effects::reshape(Some(&st.doc), st.doc.node(id).unwrap(), None).unwrap();
    let mut paths = vec![];
    art.walk(&mut |n| {
        if let Some(p) = n.path_data() {
            let items: Vec<_> = n
                .appearance
                .items
                .iter()
                .map(|i| match i {
                    vectorcraft_doc::AppearanceItem::Fill(f) => (f.paint.clone(), None),
                    vectorcraft_doc::AppearanceItem::Stroke(st) => (st.paint.clone(), Some(st.width)),
                })
                .filter(|(paint, _)| !paint.is_none())
                .collect();
            if !items.is_empty() {
                paths.push((p.bounds(), items));
            }
        }
    });
    paths
}

fn paint(hex: &str) -> Paint {
    Paint::solid(Color::from_hex(hex).unwrap())
}

/// Two painted effects on one fill, the first returning a piece with two fills: the second runs on
/// each of them, told which fill it is on. On the second fill it returns a blue square at 80 pt; on
/// the first it returns a result that is refused, which leaves only that fill, red, on the square at
/// 40 pt.
#[test]
fn a_later_painted_effect_runs_on_every_fill_a_piece_returns() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let two = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#ff0000"), solid("#00ff00")]}]}).to_string();
    let blue = json!({"objects": [{"path": square_at(80.0), "fills": [solid("#0000ff")]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.twofills", true), &two));
    install_wat(&mut s, &tpl::when_given(&painting("test.engine.onsecond", true), tpl::Given::Params, r#""item":{"fill":1}"#, &blue));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.twofills", "item": fill}));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.onsecond", "item": fill}));
    let img = drawn(&s);
    assert_eq!((img.pixel(50, 50), img.pixel(90, 50)), (RED, BLUE), "the first fill as it was, the second moved and blue");
    let (a, b) = (square_at(40.0).bounds(), square_at(80.0).bounds());
    assert_eq!(painted_paths(&s, id), [(a, vec![(paint("#ff0000"), None)]), (b, vec![(paint("#0000ff"), None)])]);
    // The same result for both fills: each is replaced.
    let one = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#0000ff")]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.onsecond", true), &one));
    assert_eq!(painted_paths(&s, id), [(a, vec![(paint("#0000ff"), None)]), (a, vec![(paint("#0000ff"), None)])]);
}

/// On a stroke, a later painted effect runs on each stroke the first returns, with its own weight
/// and place among them, and keeps their order.
#[test]
fn a_later_painted_effect_runs_on_every_stroke_a_piece_returns() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "paint.setStroke", json!({"ids": [id.0], "color": "#000000"}));
    let two = json!({"objects": [{"path": square_at(40.0), "strokes": [{"paint": solid("#ff0000"), "width": 2}, {"paint": solid("#00ff00"), "width": 6}]}]})
        .to_string();
    let blue = json!({"objects": [{"path": square_at(80.0), "strokes": [{"paint": solid("#0000ff"), "width": 4}]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.twostrokes", true), &two));
    install_wat(&mut s, &tpl::when_given(&painting("test.engine.onsecondstroke", true), tpl::Given::Params, r#""item":{"stroke":1}"#, &blue));
    let stroke = node(&s, id).appearance.items.iter().position(|i| !i.is_fill()).unwrap();
    for effect in ["plugin.test.engine.twostrokes", "plugin.test.engine.onsecondstroke"] {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": effect, "item": stroke}));
    }
    let stroked: Vec<_> = painted_paths(&s, id).into_iter().filter(|(_, items)| items.iter().any(|(_, w)| w.is_some())).collect();
    let (a, b) = (square_at(40.0).bounds(), square_at(80.0).bounds());
    assert_eq!(stroked, [(a, vec![(paint("#ff0000"), Some(2.0))]), (b, vec![(paint("#0000ff"), Some(4.0))])]);
}

/// A third painted effect runs on every fill the second returned, for each fill the first returned.
#[test]
fn a_third_painted_effect_visits_every_fill_from_the_second() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let first = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#ff0000"), solid("#00ff00")]}]}).to_string();
    let second = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#0000ff"), solid("#00ffff")]}]}).to_string();
    let third = json!({"objects": [{"path": square_at(80.0), "fills": [solid("#ffff00")]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.third.a", true), &first));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.third.b", true), &second));
    install_wat(&mut s, &tpl::when_given(&painting("test.engine.third.c", true), tpl::Given::Params, r#""item":{"fill":1}"#, &third));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    for effect in ["a", "b", "c"] {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": format!("plugin.test.engine.third.{effect}"), "item": fill}));
    }
    let (a, b) = (square_at(40.0).bounds(), square_at(80.0).bounds());
    let pair = [(a, vec![(paint("#0000ff"), None)]), (b, vec![(paint("#ffff00"), None)])];
    assert_eq!(painted_paths(&s, id), [pair.clone(), pair].concat());
}

/// A later live effect that changes geometry only runs on each fill a painted effect returned, told
/// which fill it is on: on the second it moves the square to 80 pt, and the first stays at 40 pt.
#[test]
fn a_later_geometry_effect_uses_each_generated_fill_s_context() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let two = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#ff0000"), solid("#00ff00")]}]}).to_string();
    let moved = json!({"objects": [{"path": square_at(80.0)}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.geomfills", true), &two));
    install_wat(&mut s, &tpl::when_given(&painting("test.engine.geomsecond", false), tpl::Given::Params, r#""item":{"fill":1}"#, &moved));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    for effect in ["plugin.test.engine.geomfills", "plugin.test.engine.geomsecond"] {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": effect, "item": fill}));
    }
    let (a, b) = (square_at(40.0).bounds(), square_at(80.0).bounds());
    assert_eq!(painted_paths(&s, id), [(a, vec![(paint("#ff0000"), None)]), (b, vec![(paint("#00ff00"), None)])]);
}

/// A later Outline Stroke effect runs on each stroke a painted effect returned, with that stroke's
/// weight: the 2 pt stroke's outline is 22 pt wide and the 6 pt stroke's 26 pt, in their order.
#[test]
fn a_later_outline_stroke_uses_each_generated_stroke_s_weight() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "paint.setStroke", json!({"ids": [id.0], "color": "#000000"}));
    let two = json!({"objects": [{"path": square_at(40.0), "strokes": [{"paint": solid("#ff0000"), "width": 2}, {"paint": solid("#00ff00"), "width": 6}]}]})
        .to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.outlinestrokes", true), &two));
    let stroke = node(&s, id).appearance.items.iter().position(|i| !i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.outlinestrokes", "item": stroke}));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "path.outlineStroke", "params": {}, "item": stroke}));
    let st = s.doc().unwrap();
    let art = vectorcraft_render::effects::reshape(Some(&st.doc), st.doc.node(id).unwrap(), None).unwrap();
    // Each outline is a compound path (the ring around the square): its width and its strokes.
    let mut outlines = vec![];
    art.walk(&mut |n| {
        if let vectorcraft_doc::NodeKind::Compound { children, .. } = &n.kind {
            let bounds = children.iter().filter_map(|c| c.path_data().and_then(PathData::bounds)).reduce(|a, b| a.union(b));
            let strokes: Vec<_> = n
                .appearance
                .items
                .iter()
                .filter_map(|i| match i {
                    vectorcraft_doc::AppearanceItem::Stroke(st) => Some((st.paint.clone(), st.width)),
                    vectorcraft_doc::AppearanceItem::Fill(_) => None,
                })
                .collect();
            outlines.push((bounds.map(|b| (b.width() * 1000.0).round() / 1000.0), strokes));
        }
    });
    assert_eq!(
        outlines,
        [(Some(22.0), vec![(paint("#ff0000"), 2.0)]), (Some(26.0), vec![(paint("#00ff00"), 6.0)])],
        "each stroke is outlined at its own weight"
    );
}

/// A later painted effect's runs on the fills a piece returned share the effects' budget: each run
/// that fits gives all its pieces, and once the budget is spent the remaining fills stay together
/// on the piece's path, with none of their run's pieces.
#[test]
fn painted_fills_share_the_budget_without_partial_results() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let fills = vec![solid("#ff0000"); vectorcraft_plugins::objects::MAX_ITEMS];
    let first = json!({"objects": [{"path": square_at(40.0), "fills": fills}]}).to_string();
    let tiny = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(0.1, 0.0), Point::new(0.0, 0.1)], true));
    let many = json!({"objects": vec![json!({"path": tiny}); 400]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.budget.fills", true), &first));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.budget.many", true), &many));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    for effect in ["plugin.test.engine.budget.fills", "plugin.test.engine.budget.many"] {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": effect, "item": fill}));
    }
    let paths = painted_paths(&s, id);
    let tinies = paths.iter().filter(|(b, _)| *b == tiny.bounds()).count();
    let kept: Vec<_> = paths.iter().filter(|(b, _)| *b == square_at(40.0).bounds()).collect();
    assert_eq!(kept.len(), 1, "the fills left out stay together");
    let ran = vectorcraft_plugins::objects::MAX_ITEMS - kept[0].1.len();
    assert!(ran > 1 && !kept[0].1.is_empty(), "{ran} runs gave their pieces");
    assert_eq!(tinies, ran * 400, "every run that fit gave all its pieces");
    assert!(paths.len() <= vectorcraft_plugins::objects::MAX_OBJECTS, "{} paths", paths.len());
}

/// A later painted effect runs on each of 256 fills a painted effect returned on an 8,000-anchor
/// path, although 256 copies of that path would pass the effects' budget, when what it returns
/// fits.
#[test]
fn a_later_painted_effect_runs_on_many_fills_of_a_large_piece_when_its_results_fit() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let zigzag: Vec<Point> = (0..8_000).map(|i| Point::new(40.0 + f64::from(i) * 20.0 / 8_000.0, if i % 2 == 0 { 40.0 } else { 60.0 })).collect();
    let large = PathData::single(SubPath::polyline(&zigzag, true));
    let fills = vec![solid("#ff0000"); vectorcraft_plugins::objects::MAX_ITEMS];
    let first = json!({"objects": [{"path": large, "fills": fills}]}).to_string();
    let tiny = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(0.1, 0.0), Point::new(0.0, 0.1)], true));
    let small = json!({"objects": [{"path": tiny}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.large.fills", true), &first));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.large.small", true), &small));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    for effect in ["plugin.test.engine.large.fills", "plugin.test.engine.large.small"] {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": effect, "item": fill}));
    }
    let paths = painted_paths(&s, id);
    let tinies = paths.iter().filter(|(b, _)| *b == tiny.bounds()).count();
    assert_eq!(tinies, vectorcraft_plugins::objects::MAX_ITEMS, "every fill's run");
    assert!(paths.iter().all(|(b, _)| *b != large.bounds()), "no fill left on the large path");
}

/// An open path of `curves` tall curves, each drawn with about 5,200 lines.
fn tall_curves(curves: u32) -> PathData {
    let h = 3_000_000.0;
    let anchors = (0..=curves)
        .map(|i| {
            let x = 40.0 + f64::from(i);
            craft_geom::Anchor::with_handles(Point::new(x, 0.0), Point::new(x, -h), Point::new(x, h))
        })
        .collect();
    PathData::single(SubPath::new(anchors, false))
}

/// A later painted effect's run on the first of two fills a painted effect returned on a path that
/// takes most of the effects' budget gives its result when it and the second fill's result fit
/// together, although the result and another copy of the path would not.
#[test]
fn a_later_painted_run_counts_the_results_after_it_before_keeping_room_for_its_input() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let (large, result) = (tall_curves(1_000), tall_curves(600));
    let tiny = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(0.1, 0.0), Point::new(0.0, 0.1)], true));
    let two = json!({"objects": [{"path": large, "fills": [solid("#ff0000"), solid("#00ff00")]}]}).to_string();
    let on_first = json!({"objects": [{"path": result}]}).to_string();
    let on_second = json!({"objects": [{"path": tiny}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.tall.fills", true), &two));
    let second = painting("test.engine.tall.each", true);
    install_wat(&mut s, &tpl::when_given_else(&second, tpl::Given::Params, r#""item":{"fill":0}"#, &on_first, &on_second));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    for effect in ["plugin.test.engine.tall.fills", "plugin.test.engine.tall.each"] {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": effect, "item": fill}));
    }
    let want = [(result.bounds(), vec![(paint("#ff0000"), None)]), (tiny.bounds(), vec![(paint("#00ff00"), None)])];
    assert_eq!(painted_paths(&s, id), want, "both runs give their results");
}

/// When the results of a later painted effect's runs on the two fills of a large path do not fit
/// together, and the first fill's result and another copy of the path do not fit either, the first
/// fill stays on the path and the second fill's result, which fits beside the path, is drawn.
#[test]
fn a_later_painted_run_that_did_not_fit_beside_an_earlier_result_fits_once_that_is_left_out() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let (large, first, second) = (tall_curves(577), tall_curves(1_058), tall_curves(770));
    let two = json!({"objects": [{"path": large, "fills": [solid("#ff0000"), solid("#00ff00")]}]}).to_string();
    let on_first = json!({"objects": [{"path": first}]}).to_string();
    let on_second = json!({"objects": [{"path": second}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.refit.fills", true), &two));
    let each = painting("test.engine.refit.each", true);
    install_wat(&mut s, &tpl::when_given_else(&each, tpl::Given::Params, r#""item":{"fill":0}"#, &on_first, &on_second));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    for effect in ["plugin.test.engine.refit.fills", "plugin.test.engine.refit.each"] {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": effect, "item": fill}));
    }
    let want = [(large.bounds(), vec![(paint("#ff0000"), None)]), (second.bounds(), vec![(paint("#00ff00"), None)])];
    assert_eq!(painted_paths(&s, id), want, "the second fill's result is drawn");
}

/// A Transform effect before a painted effect on a fill moves the fill's placed gradient: a piece
/// that keeps the fill, and the fill drawn on the moved shape after a refused result, both have the
/// gradient at its moved position.
#[test]
fn a_painted_effect_on_a_fill_keeps_a_placed_gradient_with_its_moved_shape() {
    let mut gone = solid("#00ff00");
    gone["swatch"] = json!("Not a swatch");
    for (name, out, want) in [
        ("keeps", json!({"objects": [{"path": square_at(40.0)}]}).to_string(), square_at(40.0).bounds()),
        ("refused", json!({"objects": [{"path": square_at(40.0), "fills": [gone]}]}).to_string(), square_at(110.0).bounds()),
    ] {
        let mut s = session();
        let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 40, "width": 20, "height": 20}))["id"].as_u64().unwrap());
        run(&mut s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
        let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
        run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "paint.setGradientGeom", json!({"start": [14, 50], "end": [26, 50], "stroke": false}));
        let plugin = format!("test.engine.carry{name}");
        install_wat(&mut s, &tpl::returning(&painting(&plugin, true), &out));
        let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "distort.transform", "params": {"moveH": 100}, "item": fill}));
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": format!("plugin.{plugin}"), "item": fill}));
        let st = s.doc().unwrap();
        let art = vectorcraft_render::effects::reshape(Some(&st.doc), st.doc.node(id).unwrap(), None).unwrap();
        let mut seen = vec![];
        art.walk(&mut |n| {
            if let (Some(p), Some(Paint::Gradient(g))) = (n.path_data(), n.appearance.items.iter().find(|i| i.is_fill()).map(|i| i.paint())) {
                seen.push((p.bounds(), g.geom.map(|g| (g.start.x, g.end.x))));
            }
        });
        assert_eq!(seen, [(want, Some((114.0, 126.0)))], "{name}");
    }
}

/// The geometry of a painted result that names a swatch counts only when the document has that
/// swatch: without a document, and with one that lacks it, the effect keeps its input.
#[test]
fn painted_geometry_is_used_only_when_its_references_are_in_the_document() {
    use vectorcraft_render::effects::{GeomContext, apply_geometry_with};
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    install_wat(&mut s, &tpl::returning(&painting("test.engine.geomref", true), &leaf_square()));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.geomref"}));
    let n = node(&s, id);
    let path = n.path_data().unwrap().clone();
    let input = path.bounds().unwrap();
    let geometry = |doc: Option<&vectorcraft_doc::Document>| {
        apply_geometry_with(&n.appearance.effects, &path, input, &GeomContext { doc, ..GeomContext::of(&n) }).bounds()
    };
    assert_eq!(geometry(None), Some(input), "no document");
    assert_eq!(geometry(Some(&s.doc().unwrap().doc)), Some(input), "no such swatch");
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
    assert_eq!(geometry(Some(&s.doc().unwrap().doc)), square_at(40.0).bounds(), "the piece's geometry");
}

/// Type with a painted effect, in a group with a live Pathfinder effect: the operation takes the
/// piece linked to the document's swatch.
#[test]
fn pathfinder_takes_the_swatch_linked_pieces_of_type() {
    let mut s = session();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 20}))["id"].as_u64().unwrap());
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.typepaint", true), &leaf_square()));
    run(&mut s, "effect.apply", json!({"ids": [t.0], "effect": "plugin.test.engine.typepaint"}));
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [g.0], "effect": "pathfinder.divide"}));
    assert_eq!(drawn(&s).pixel(50, 50), GREEN);
}

/// Type whose fill has a painted effect, in a group with a geometry effect inside a live Pathfinder
/// effect: the operation takes the piece linked to the document's swatch.
#[test]
fn pathfinder_takes_swatch_linked_pieces_of_type_in_a_reshaped_group() {
    let mut s = session();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 20}))["id"].as_u64().unwrap());
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.memberpaint", true), &leaf_square()));
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "item": 0}));
    run(&mut s, "effect.apply", json!({"effect": "plugin.test.engine.memberpaint", "item": 0}));
    let inner = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [inner.0], "effect": "path.offsetPath", "params": {"offset": 0}}));
    let outer = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [outer.0], "effect": "pathfinder.divide"}));
    assert_eq!(drawn(&s).pixel(50, 50), GREEN);
}

/// A painted effect on an image's own fill that links its piece to a swatch: hit tests and bounds
/// use the piece the canvas draws.
#[test]
fn an_image_s_painted_fill_is_hit_and_measured_as_drawn() {
    let mut s = session();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(30, 30, image::Rgba([255, 0, 0, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let r = run(&mut s, "file.place", json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [65, 65]}));
    let im = NodeId(r["ids"][0].as_u64().unwrap());
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
    let mut leaf = solid("#00ff00");
    leaf["swatch"] = json!("Leaf");
    let out = json!({"objects": [{"path": square_at(120.0), "fills": [leaf]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.imagepaint", true), &out));
    run(&mut s, "select.set", json!({"ids": [im.0]}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "item": 0}));
    run(&mut s, "effect.apply", json!({"effect": "convertToShape.rectangle", "item": 0}));
    run(&mut s, "effect.apply", json!({"effect": "plugin.test.engine.imagepaint", "item": 0}));
    assert_eq!(drawn(&s).pixel(130, 50), GREEN, "the canvas draws the piece");
    let doc = &s.doc().unwrap().doc;
    assert!(vectorcraft_doc::hit::hit_test(doc, Point::new(130.0, 50.0), Default::default()).is_some(), "a click on the piece hits the image");
    let boxes = doc.symbol_boxes();
    assert!(doc.node(im).unwrap().reach_bounds_with(&boxes).unwrap().x1 >= 140.0, "the bounds take in the piece");
}

/// A path with a painted effect takes part in a Pathfinder operation as its pieces, each with its
/// own paint and the path's opacity: Divide on a group holding it makes one face per piece,
/// painted as the piece is.
#[test]
fn a_path_with_a_painted_effect_takes_part_in_pathfinder_as_its_pieces() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let out = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#00ff00")]}, {"path": square_at(80.0), "fills": [solid("#0000ff")]}]})
        .to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.twopaint", true), &out));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.twopaint"}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [g.0], "effect": "pathfinder.divide"}));
    let img = drawn(&s);
    assert_eq!((img.pixel(50, 50), img.pixel(90, 50), img.pixel(15, 15)), (GREEN, BLUE, WHITE), "one face per piece");
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "transparency.set", json!({"item": null, "opacity": 50}));
    let st = s.doc().unwrap();
    let hook = |c: &vectorcraft_doc::Node| vectorcraft_render::effects::outline_object(Some(&st.doc), c);
    let faces = vectorcraft_render::effects::pathfinder_children(Some(&st.doc), st.doc.node(g).unwrap(), Some(&hook)).unwrap();
    let faces: Vec<_> = faces.iter().map(|f| (f.appearance.fill().map(|f| f.paint.clone()), f.opacity)).collect();
    let fill = |hex: &str| Some(Paint::solid(Color::from_hex(hex).unwrap()));
    assert_eq!(faces, [(fill("#0000ff"), 0.5), (fill("#00ff00"), 0.5)]);
}

/// Art a renderer keeps for an object with a painted effect is made again when a swatch its pieces
/// name leaves the document (the object is then drawn as if the effect weren't there) and when
/// Undo brings the swatch back.
#[test]
fn kept_art_follows_the_swatches_painted_pieces_name() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.keptpaint", true), &leaf_square()));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.keptpaint"}));
    let mut r = vectorcraft_render::Renderer::new();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut draw = |s: &Session| {
        let img = r.render(&s.doc().unwrap().doc, 200, 200, craft_geom::Affine::IDENTITY, &opts);
        (img.pixel(50, 50), img.pixel(15, 15))
    };
    assert_eq!(draw(&s), (GREEN, WHITE), "the piece, green");
    run(&mut s, "swatch.delete", json!({"name": "Leaf"}));
    assert_eq!(draw(&s), (WHITE, RED), "without the swatch, the object as it is");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(draw(&s), (GREEN, WHITE), "the swatch back, the piece again");
}

/// A piece linked to a global swatch shows the swatch's edited color, in art a renderer keeps and
/// in a kept raster of a blur over it, and its earlier color after Undo.
#[test]
fn a_piece_linked_to_a_global_swatch_takes_its_edited_color() {
    for blur in [false, true] {
        let mut s = session();
        let id = rect(&mut s, 10.0, "#ff0000");
        install_wat(&mut s, &tpl::returning(&painting("test.engine.globalleaf", true), &leaf_square()));
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.globalleaf"}));
        if blur {
            run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "blur.gaussian", "params": {"radius": 1}}));
        }
        run(&mut s, "select.none", json!({}));
        run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00", "global": true}));
        let mut r = vectorcraft_render::Renderer::new();
        let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let mut at_piece = |s: &Session| r.render(&s.doc().unwrap().doc, 200, 200, craft_geom::Affine::IDENTITY, &opts).pixel(50, 50);
        assert!(near(at_piece(&s), GREEN), "the piece, in the swatch's color (blur {blur})");
        run(&mut s, "swatch.edit", json!({"name": "Leaf", "color": "#0000ff"}));
        let px = at_piece(&s);
        assert!(near(px, BLUE), "the swatch's new color (blur {blur}): {px:?}");
        run(&mut s, "edit.undo", json!({}));
        assert!(near(at_piece(&s), GREEN), "the swatch's color after Undo (blur {blur})");
    }
}

/// Art a renderer keeps for an object whose plug-in starts to paint its pieces when it is replaced
/// follows the swatches those pieces name from then on.
#[test]
fn kept_art_follows_the_swatches_once_a_replaced_plugin_paints() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.laterpaint", false), &leaf_square()));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.laterpaint"}));
    let mut r = vectorcraft_render::Renderer::new();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut draw = |s: &Session| {
        let img = r.render(&s.doc().unwrap().doc, 200, 200, craft_geom::Affine::IDENTITY, &opts);
        (img.pixel(50, 50), img.pixel(15, 15))
    };
    assert_eq!(draw(&s), (RED, WHITE), "the square in the object's paint");
    install_wat(&mut s, &tpl::returning(&painting("test.engine.laterpaint", true), &leaf_square()));
    assert_eq!(draw(&s), (GREEN, WHITE), "the piece, green");
    run(&mut s, "swatch.delete", json!({"name": "Leaf"}));
    assert_eq!(draw(&s), (WHITE, RED), "without the swatch, the object as it is");
}

/// Whether `px` is within 2 levels of `want` on every channel. The samples sit well inside their
/// shapes, so a blur changes them only by rounding.
fn near(px: [u8; 4], want: [u8; 4]) -> bool {
    px.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2)
}

/// A kept raster of a blur over a painted effect is made again when a swatch its piece names
/// leaves the document (the object is then drawn as if the effect weren't there) and when Undo
/// brings the swatch back.
#[test]
fn a_kept_raster_follows_the_swatches_painted_pieces_name() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "#00ff00"}));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.blurpaint", true), &leaf_square()));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.blurpaint"}));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "blur.gaussian", "params": {"radius": 1}}));
    let mut r = vectorcraft_render::Renderer::new();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut draw = |s: &Session| r.render(&s.doc().unwrap().doc, 200, 200, craft_geom::Affine::IDENTITY, &opts);
    let img = draw(&s);
    assert!(near(img.pixel(50, 50), GREEN) && near(img.pixel(15, 15), WHITE), "the piece, green and blurred");
    run(&mut s, "swatch.delete", json!({"name": "Leaf"}));
    let img = draw(&s);
    assert!(near(img.pixel(50, 50), WHITE) && near(img.pixel(15, 15), RED), "without the swatch, the object as it is: {:?}", img.pixel(50, 50));
    run(&mut s, "edit.undo", json!({}));
    let img = draw(&s);
    assert!(near(img.pixel(50, 50), GREEN) && near(img.pixel(15, 15), WHITE), "the swatch back, the piece again");
}

/// A kept raster of a blur over a painted effect is made again when the tile of a pattern its
/// piece names changes and the pattern keeps its name.
#[test]
fn a_kept_raster_follows_the_tiles_of_patterns_painted_pieces_name() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let green = rect(&mut s, 300.0, "#00ff00");
    let blue = rect(&mut s, 320.0, "#0000ff");
    let tile = |r: f64, art: vectorcraft_doc::Node| vectorcraft_doc::pattern::PatternDef {
        tile: craft_geom::Rect::new(r, 10.0, r + 10.0, 20.0),
        ..vectorcraft_doc::pattern::PatternDef::new("Tiles", vec![std::sync::Arc::new(art)])
    };
    let (first, second) = (tile(300.0, node(&s, green)), tile(320.0, node(&s, blue)));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).patterns.push(first);
    let paint = serde_json::to_value(Paint::Pattern { pattern: "Tiles".into(), xf: craft_geom::Affine::IDENTITY }).unwrap();
    let out = json!({"objects": [{"path": square_at(40.0), "fills": [paint]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.tilepaint", true), &out));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.tilepaint"}));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "blur.gaussian", "params": {"radius": 1}}));
    let mut r = vectorcraft_render::Renderer::new();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut draw = |s: &Session| r.render(&s.doc().unwrap().doc, 200, 200, craft_geom::Affine::IDENTITY, &opts).pixel(50, 50);
    assert!(near(draw(&s), GREEN), "the piece in the green tile");
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).patterns[0] = second;
    let px = draw(&s);
    assert!(near(px, BLUE), "the piece in the new tile: {px:?}");
}

/// Every painted piece counts against the effects' budget, however small its path: two painted
/// effects in a stack that each return 350 tiny triangles make no more than 100,000 objects, not
/// 350 × 350 of them.
#[test]
fn painted_pieces_keep_to_the_effects_budget() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let tiny = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(0.1, 0.0), Point::new(0.0, 0.1)], true));
    let out = json!({"objects": vec![json!({"path": tiny}); 350]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.many", true), &out));
    for _ in 0..2 {
        run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.many"}));
    }
    let st = s.doc().unwrap();
    let art = vectorcraft_render::effects::reshape(Some(&st.doc), st.doc.node(id).unwrap(), None).unwrap();
    let mut paths = 0;
    art.walk(&mut |n| paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })));
    assert!((350..=100_000).contains(&paths), "{paths} paths");
}

/// A clock for a document's deferrals that reads `step` milliseconds later each time it is read;
/// the test changes the step as it goes.
fn stepping_clock(step: &std::sync::Arc<std::sync::atomic::AtomicU64>) -> vectorcraft_plugins::deferred::Clock {
    let (now, step) = (std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)), step.clone());
    std::sync::Arc::new(move || Some(now.fetch_add(step.load(std::sync::atomic::Ordering::Relaxed), std::sync::atomic::Ordering::Relaxed)))
}

/// While a document is drawn on screen, the plug-in effects of its first view share a time budget.
/// A stage left out draws its input art, is listed by `effect.deferredStatus`, and stays left out
/// on later drawings; Effect › Refresh Deferred Effects runs it again with a fresh budget, and an
/// export draws every stage. Another document has a budget of its own.
#[test]
fn the_first_view_defers_plug_in_effects_past_its_budget() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    let b = rect(&mut s, 30.0, "#ff0000");
    for (id, x) in [("test.engine.deferred.a", 100.0), ("test.engine.deferred.b", 140.0)] {
        let out = json!({"objects": [{"path": square_at(x)}]}).to_string();
        install_wat(&mut s, &tpl::returning(&tpl::manifest(id, "effect", "{}"), &out));
    }
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "plugin.test.engine.deferred.a"}));
    run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": "plugin.test.engine.deferred.b"}));
    // Each reading is 3 s later: the first run's result comes back after the budget, and the
    // second run doesn't start.
    let step = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(3_000));
    let fx = vectorcraft_plugins::deferred::Deferrals::with_clock(stepping_clock(&step));
    s.doc_mut().unwrap().plugin_effects = fx.clone();
    let img = fx.view(|| drawn(&s));
    fx.first_view_done();
    assert_eq!((img.pixel(15, 15), img.pixel(35, 15), img.pixel(110, 50), img.pixel(150, 50)), (RED, RED, WHITE, WHITE), "the input art");
    assert_eq!(fx.take_report(), Some(2));
    let status = run(&mut s, "effect.deferredStatus", json!({}));
    let listed = |id: NodeId, plugin: &str| json!({"objectId": id.0, "effectIndex": 0, "pluginId": plugin, "reason": "budget"});
    assert_eq!(status, json!({"budgetMs": 2000, "effects": [listed(a, "test.engine.deferred.a"), listed(b, "test.engine.deferred.b")]}));
    assert_eq!(fx.view(|| drawn(&s)).pixel(110, 50), WHITE, "a later drawing leaves it deferred");

    // Refreshed with a fresh budget, in which the clock stands still.
    assert!(s.execute("effect.refreshDeferred", &json!({"ids": ["a"]})).is_err());
    assert!(s.execute("effect.refreshDeferred", &json!({"ids": [999_999]})).is_err(), "not an object of the document");
    step.store(0, std::sync::atomic::Ordering::Relaxed);
    let refreshed = run(&mut s, "effect.refreshDeferred", json!({"ids": [a.0]}));
    assert_eq!(refreshed, json!({"refreshed": 1, "stillDeferred": 0, "failed": 0}));
    let img = fx.view(|| drawn(&s));
    assert_eq!((img.pixel(110, 50), img.pixel(150, 50)), (RED, WHITE));
    assert_eq!(run(&mut s, "effect.deferredStatus", json!({}))["effects"], json!([listed(b, "test.engine.deferred.b")]));

    // An export draws every stage; the view then uses the result.
    let svg = s.execute("document.export", &json!({"format": "svg"})).unwrap();
    let svg = String::from_utf8(vectorcraft_format::base64_decode(svg["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(svg.contains(r#"<rect x="140" y="40" width="20" height="20""#), "the square at 140: {svg}");
    assert_eq!(fx.view(|| drawn(&s)).pixel(150, 50), RED);
    assert_eq!(run(&mut s, "effect.deferredStatus", json!({}))["effects"], json!([]));
    assert!(s.execute("effect.refreshDeferred", &json!({})).is_err(), "nothing is deferred");

    // Another document: its first view has a budget of its own.
    let mut other = session();
    let c = rect(&mut other, 50.0, "#ff0000");
    let out = json!({"objects": [{"path": square_at(170.0)}]}).to_string();
    install_wat(&mut other, &tpl::returning(&tpl::manifest("test.engine.deferred.c", "effect", "{}"), &out));
    run(&mut other, "effect.apply", json!({"ids": [c.0], "effect": "plugin.test.engine.deferred.c"}));
    let still = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let fx_c = vectorcraft_plugins::deferred::Deferrals::with_clock(stepping_clock(&still));
    other.doc_mut().unwrap().plugin_effects = fx_c.clone();
    assert_eq!(fx_c.view(|| drawn(&other)).pixel(180, 50), RED);
    fx_c.first_view_done();
    assert_eq!(fx_c.take_report(), Some(0));
}

/// A later painted effect deferred on the fills a piece returned is listed once, at its place among
/// the object's fill's effects, and a refresh of the object runs it on each of them.
#[test]
fn deferred_runs_on_the_fills_a_piece_returned_keep_the_fill_s_stage() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let two = json!({"objects": [{"path": square_at(40.0), "fills": [solid("#ff0000"), solid("#00ff00")]}]}).to_string();
    let blue = json!({"objects": [{"path": square_at(80.0), "fills": [solid("#0000ff")]}]}).to_string();
    install_wat(&mut s, &tpl::returning(&painting("test.engine.deferred.two", true), &two));
    install_wat(&mut s, &tpl::returning(&painting("test.engine.deferred.later", true), &blue));
    let fill = node(&s, id).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.deferred.two", "item": fill}));
    // The first effect's result is kept from a drawing outside a view's budget.
    assert_eq!(drawn(&s).pixel(50, 50), GREEN);
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "plugin.test.engine.deferred.later", "item": fill}));
    let step = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(3_000));
    let fx = vectorcraft_plugins::deferred::Deferrals::with_clock(stepping_clock(&step));
    s.doc_mut().unwrap().plugin_effects = fx.clone();
    let img = fx.view(|| drawn(&s));
    assert_eq!((img.pixel(50, 50), img.pixel(90, 50)), (GREEN, WHITE), "the fills on the first effect's piece");
    let places = run(&mut s, "effect.deferredStatus", json!({}))["effects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["objectId"].as_u64().unwrap(), e["item"].as_u64(), e["effectIndex"].as_u64().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(places, [(id.0, Some(fill as u64), 1)], "the fill's stage, listed once");
    step.store(0, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(run(&mut s, "effect.refreshDeferred", json!({"ids": [id.0]})), json!({"refreshed": 1, "stillDeferred": 0, "failed": 0}));
    let img = fx.view(|| drawn(&s));
    assert_eq!((img.pixel(50, 50), img.pixel(90, 50)), (WHITE, BLUE), "both fills replaced");
}

/// Deferred stages are listed where their effects are: after an effect that changes no geometry,
/// and on a fill after a Transform effect that reaches its appearance, each of two instances of
/// one plug-in at its own place.
#[test]
fn deferred_stages_are_listed_at_their_effects_places() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    let b = rect(&mut s, 60.0, "#ff0000");
    let out = json!({"objects": [{"path": square_at(110.0)}]}).to_string();
    // An effect that paints its pieces: the object is drawn from its reshaped art.
    install_wat(&mut s, &tpl::returning(&painting("test.engine.deferred.at", true), &out));
    const FX: &str = "plugin.test.engine.deferred.at";
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "stylize.dropShadow"}));
    for _ in 0..2 {
        run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": FX}));
    }
    run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": "distort.transform", "params": {"strokes": true}, "item": 0}));
    for _ in 0..2 {
        run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": FX, "item": 0}));
    }
    // No run has time to give a result.
    let step = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(3_000));
    let fx = vectorcraft_plugins::deferred::Deferrals::with_clock(stepping_clock(&step));
    s.doc_mut().unwrap().plugin_effects = fx.clone();
    fx.view(|| drawn(&s));
    let places = run(&mut s, "effect.deferredStatus", json!({}))["effects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["objectId"].as_u64().unwrap(), e["item"].as_u64(), e["effectIndex"].as_u64().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(places, [(a.0, None, 1), (a.0, None, 2), (b.0, Some(0), 1), (b.0, Some(0), 2)]);
}

/// A plug-in effect listed after a group's Pathfinder effect keeps its place in the deferred list
/// when each copy of the group's Transform effect carries the shadow listed before it.
#[test]
fn a_deferred_stage_after_a_pathfinder_effect_keeps_its_place_when_copies_carry_a_shadow() {
    let mut s = session();
    let ids = [rect(&mut s, 10.0, "#ff0000").0, rect(&mut s, 15.0, "#ff0000").0];
    run(&mut s, "select.set", json!({"ids": ids}));
    let g = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    let out = json!({"objects": [{"path": square_at(110.0)}]}).to_string();
    install_wat(&mut s, &tpl::returning(&tpl::manifest("test.engine.deferred.combined", "effect", "{}"), &out));
    for (effect, params) in [
        ("pathfinder.add", json!({})),
        ("plugin.test.engine.deferred.combined", json!({})),
        ("stylize.dropShadow", json!({})),
        ("distort.transform", json!({"moveV": 60, "copies": 1})),
    ] {
        run(&mut s, "effect.apply", json!({"ids": [g], "effect": effect, "params": params, "item": null}));
    }
    // No run has time to give a result.
    let step = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(3_000));
    let fx = vectorcraft_plugins::deferred::Deferrals::with_clock(stepping_clock(&step));
    s.doc_mut().unwrap().plugin_effects = fx.clone();
    fx.view(|| drawn(&s));
    let status = run(&mut s, "effect.deferredStatus", json!({}));
    let listed = status["effects"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{status}");
    assert_eq!((listed[0]["objectId"].as_u64(), listed[0]["effectIndex"].as_u64()), (Some(g), Some(1)), "{status}");
}

#[test]
fn sampling_a_plate_preserves_normal_preview_deferrals() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    let out = json!({"objects": [{"path": square_at(110.0)}]}).to_string();
    install_wat(&mut s, &tpl::returning(&tpl::manifest("test.engine.deferred.plate", "effect", "{}"), &out));
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "plugin.test.engine.deferred.plate"}));
    let step = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(3_000));
    let fx = vectorcraft_plugins::deferred::Deferrals::with_clock(stepping_clock(&step));
    s.doc_mut().unwrap().plugin_effects = fx.clone();
    fx.view(|| drawn(&s));
    fx.first_view_done();
    let before = fx.list();
    assert_eq!(before.len(), 1);

    step.store(0, std::sync::atomic::Ordering::Relaxed);
    let sample = run(&mut s, "color.samplePlate", json!({"x": 15.0, "y": 10.0, "plate": "Magenta"}));
    assert!(sample["percent"].is_number());
    assert_eq!(fx.list(), before);
}

/// A refresh that does not draw a stage (its object, or a group holding it, is hidden) leaves it
/// deferred, and a stage whose effect has been removed or hidden, or whose object has been removed,
/// is no longer listed and does not enable Effect › Refresh Deferred Effects.
#[test]
fn refresh_keeps_stages_it_did_not_draw_and_drops_removed_ones() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    let b = rect(&mut s, 30.0, "#ff0000");
    let c = rect(&mut s, 50.0, "#ff0000");
    let out = json!({"objects": [{"path": square_at(110.0)}]}).to_string();
    install_wat(&mut s, &tpl::returning(&tpl::manifest("test.engine.deferred.kept", "effect", "{}"), &out));
    run(&mut s, "effect.apply", json!({"ids": [a.0, b.0, c.0], "effect": "plugin.test.engine.deferred.kept"}));
    run(&mut s, "select.set", json!({"ids": [c.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let step = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(3_000));
    let fx = vectorcraft_plugins::deferred::Deferrals::with_clock(stepping_clock(&step));
    s.doc_mut().unwrap().plugin_effects = fx.clone();
    fx.view(|| drawn(&s));
    fx.first_view_done();
    let listed = |s: &mut Session| {
        run(s, "effect.deferredStatus", json!({}))["effects"].as_array().unwrap().iter().map(|e| e["objectId"].as_u64().unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(listed(&mut s), [a.0, b.0, c.0]);

    s.execute("object.hide", &json!({"ids": [a.0, g.0]})).unwrap();
    step.store(0, std::sync::atomic::Ordering::Relaxed);
    let refreshed = run(&mut s, "effect.refreshDeferred", json!({"ids": [a.0, c.0]}));
    assert_eq!(refreshed, json!({"refreshed": 0, "stillDeferred": 2, "failed": 0}), "a hidden object is not drawn");
    assert_eq!(listed(&mut s), [a.0, b.0, c.0]);

    run(&mut s, "effect.remove", json!({"ids": [a.0], "index": 0}));
    assert_eq!(listed(&mut s), [b.0, c.0], "its effect was removed");
    run(&mut s, "effect.setParams", json!({"ids": [b.0], "index": 0, "visible": false}));
    assert_eq!(listed(&mut s), [c.0], "its effect was hidden");
    s.execute("edit.clear", &json!({"ids": [b.0, g.0]})).unwrap();
    assert_eq!(listed(&mut s), Vec::<u64>::new(), "its object was deleted");
    assert!(s.execute("effect.refreshDeferred", &json!({})).is_err(), "nothing is deferred");
}

/// A deferred stage in a symbol's art is listed by the object in that art, and a refresh runs it
/// where the symbol is placed.
#[test]
fn deferred_stages_in_symbol_art_are_listed_and_refreshed() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    let out = json!({"objects": [{"path": square_at(110.0)}]}).to_string();
    install_wat(&mut s, &tpl::returning(&tpl::manifest("test.engine.deferred.symbol", "effect", "{}"), &out));
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "plugin.test.engine.deferred.symbol"}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let instance = run(&mut s, "symbol.new", json!({"name": "Deferred"}))["id"].as_u64().unwrap();
    let step = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(3_000));
    let fx = vectorcraft_plugins::deferred::Deferrals::with_clock(stepping_clock(&step));
    s.doc_mut().unwrap().plugin_effects = fx.clone();
    fx.view(|| drawn(&s));
    fx.first_view_done();
    assert_eq!(fx.take_report(), Some(1));
    let effects = run(&mut s, "effect.deferredStatus", json!({}))["effects"].clone();
    let object = effects[0]["objectId"].as_u64().unwrap();
    assert_eq!(effects.as_array().map(Vec::len), Some(1), "{effects}");
    assert!(object != instance && s.doc().unwrap().doc.node(NodeId(object)).is_none(), "an object of the symbol's art: {effects}");

    step.store(0, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(run(&mut s, "effect.refreshDeferred", json!({})), json!({"refreshed": 1, "stillDeferred": 0, "failed": 0}));
    assert_eq!(run(&mut s, "effect.deferredStatus", json!({}))["effects"], json!([]));
}

/// `effect.refreshDeferred` takes the id of an object in the art of a symbol, pattern, brush or
/// opacity mask, as `effect.deferredStatus` lists it: one with a deferred stage is refreshed, and
/// one without (or whose stage is gone) adds nothing to the counts. The id of art that is no
/// longer in the document is an error.
#[test]
fn refresh_takes_objects_in_definition_art() {
    let mut s = session();
    const FX: &str = "plugin.test.engine.deferred.nested";
    let out = json!({"objects": [{"path": square_at(110.0)}]}).to_string();
    install_wat(&mut s, &tpl::returning(&tpl::manifest("test.engine.deferred.nested", "effect", "{}"), &out));
    // A symbol whose art holds an object with the effect and one without.
    let staged = rect(&mut s, 10.0, "#ff0000");
    let plain = rect(&mut s, 30.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"ids": [staged.0], "effect": FX}));
    run(&mut s, "select.set", json!({"ids": [staged.0, plain.0]}));
    run(&mut s, "symbol.new", json!({"name": "Nested"}));
    // A pattern, an art brush (its source deleted) and an opacity mask, none with a stage.
    let tile = rect(&mut s, 50.0, "#00ff00");
    run(&mut s, "select.set", json!({"ids": [tile.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tile", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let bar = rect(&mut s, 70.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [bar.0]}));
    run(&mut s, "brush.new", json!({"type": "art", "name": "Bar"}));
    run(&mut s, "edit.clear", json!({"ids": [bar.0]}));
    let masked = rect(&mut s, 90.0, "#ff0000");
    let mask = rect(&mut s, 90.0, "#ffffff");
    run(&mut s, "select.set", json!({"ids": [masked.0, mask.0]}));
    run(&mut s, "transparency.makeOpacityMask", json!({}));
    // A layer object with a stage that stays deferred, and one without.
    let kept = rect(&mut s, 130.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"ids": [kept.0], "effect": FX}));
    let bare = rect(&mut s, 150.0, "#ff0000");

    // The ids of the objects of `art` that are not in the layers.
    let nested = |s: &Session, art: &vectorcraft_doc::Node| {
        let d = &s.doc().unwrap().doc;
        let mut ids = Vec::new();
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            if d.node(n.id).is_none() {
                ids.push(n.id.0);
            }
        });
        ids
    };
    let d = s.doc().unwrap().doc.clone();
    let in_symbol = nested(&s, &d.symbols[0].art);
    let in_pattern = d.patterns.iter().flat_map(|p| p.art.iter().flat_map(|a| nested(&s, a))).collect::<Vec<_>>();
    let brushes = vectorcraft_brush::library(&d);
    let in_brush = brushes.iter().flat_map(|b| b.art().into_iter().flat_map(|a| nested(&s, a)).collect::<Vec<_>>()).collect::<Vec<_>>();
    let in_mask = d.node(masked).and_then(|n| n.extras().mask.as_ref()).map(|m| nested(&s, &m.art)).unwrap_or_default();
    for (what, ids) in [("symbol", &in_symbol), ("pattern", &in_pattern), ("brush", &in_brush), ("opacity mask", &in_mask)] {
        assert!(!ids.is_empty(), "the {what} art has an object outside the layers");
    }

    let step = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(3_000));
    let fx = vectorcraft_plugins::deferred::Deferrals::with_clock(stepping_clock(&step));
    s.doc_mut().unwrap().plugin_effects = fx.clone();
    fx.view(|| drawn(&s));
    fx.first_view_done();
    let listed = |s: &mut Session| {
        run(s, "effect.deferredStatus", json!({}))["effects"].as_array().unwrap().iter().map(|e| e["objectId"].as_u64().unwrap()).collect::<Vec<_>>()
    };
    let deferred = listed(&mut s);
    let [nested_staged, last] = deferred[..] else { panic!("two stages: {deferred:?}") };
    assert!(in_symbol.contains(&nested_staged) && last == kept.0, "{deferred:?} {in_symbol:?}");
    let Some(&nested_plain) = in_symbol.iter().find(|i| **i != nested_staged) else { panic!("{in_symbol:?}") };

    // Objects without a stage, each on its own and together: nothing to refresh.
    let none = json!({"refreshed": 0, "stillDeferred": 0, "failed": 0});
    let mut plain_ids = vec![nested_plain, in_pattern[0], in_brush[0], in_mask[0], bare.0];
    for id in &plain_ids {
        assert_eq!(run(&mut s, "effect.refreshDeferred", json!({"id": id})), none, "object {id}");
    }
    assert_eq!(run(&mut s, "effect.refreshDeferred", json!({"ids": plain_ids})), none);
    assert_eq!(listed(&mut s), [nested_staged, kept.0]);

    // The staged object of the symbol's art, by its id, with the others.
    step.store(0, std::sync::atomic::Ordering::Relaxed);
    plain_ids.push(nested_staged);
    assert_eq!(run(&mut s, "effect.refreshDeferred", json!({"ids": plain_ids})), json!({"refreshed": 1, "stillDeferred": 0, "failed": 0}));
    assert_eq!(listed(&mut s), [kept.0]);
    // Its stage is gone; the object is still there.
    assert_eq!(run(&mut s, "effect.refreshDeferred", json!({"id": nested_staged})), none);

    // Art no longer in the document, and an id of no object.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).patterns.clear();
    assert!(s.execute("effect.refreshDeferred", &json!({"id": in_pattern[0]})).is_err(), "the pattern is gone");
    assert!(s.execute("effect.refreshDeferred", &json!({"ids": [nested_plain, 999_999]})).is_err(), "not an object of the document");
    assert_eq!(listed(&mut s), [kept.0]);
}

/// A filter is given its objects' effect records and their strokes' join, cap and miter limit, and
/// may return them. The records are admitted as effect.apply would admit them; one that isn't
/// refuses the whole output, and nothing changes.
#[test]
fn filters_set_effects_and_stroke_styles() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    install_wat(
        &mut s,
        &tpl::module(&tpl::manifest("test.engine.fx", "effect", r#"{"n":{"type":"int","min":0,"max":3,"default":1}}"#), tpl::ECHO, "", 1),
    );
    let black = json!({"type": "solid", "color": {"model": "gray", "k": 1.0}});
    let out = |fx: Value| json!({"objects": [{"id": id.0, "strokes": [{"paint": black, "width": 4, "join": "round", "cap": "square", "miterLimit": 4}], "effects": fx}]});
    let filter = |s: &mut Session, name: &str, fx: Value| {
        install_wat(s, &tpl::returning(&tpl::manifest(name, "filter", "{}"), &out(fx).to_string()));
        s.execute("plugin.run", &json!({"id": name, "ids": [id.0]}))
    };
    let fx = json!([{"id": "distort.roughen", "params": {"size": 3}}, {"id": "plugin.test.engine.fx", "params": {"n": 2}, "visible": false}]);
    filter(&mut s, "test.engine.setfx", fx).unwrap();
    let n = node(&s, id);
    let st = n.appearance.stroke().unwrap();
    assert_eq!((st.width, st.join, st.cap, st.miter_limit), (4.0, vectorcraft_doc::LineJoin::Round, vectorcraft_doc::LineCap::Square, 4.0));
    let effects = &n.appearance.effects;
    assert_eq!(effects.iter().map(|e| (e.id.as_str(), e.visible)).collect::<Vec<_>>(), [("distort.roughen", true), ("plugin.test.engine.fx", false)]);
    assert_eq!(effects[0].params, vectorcraft_render::effects::merged_params("distort.roughen", &json!({"size": 3})), "filled in");
    assert_eq!(effects[1].params, json!({"n": 2}));
    // Handed back unchanged (an echo), nothing changes, not even the records' parameters.
    install_wat(&mut s, &tpl::module(&tpl::manifest("test.engine.same", "filter", "{}"), tpl::ECHO, "", 1));
    let before = s.doc().unwrap().doc.clone();
    run(&mut s, "plugin.run", json!({"id": "test.engine.same", "ids": [id.0]}));
    assert_eq!(s.doc().unwrap().doc, before);
    // Refused: what effect.apply refuses, a live effect that isn't installed, parameters its
    // manifest refuses, a texture to read from a file, two 3D effects.
    for (name, fx, why) in [
        ("test.engine.unknown", json!([{"id": "distort.nothing"}]), "no such effect"),
        ("test.engine.key", json!([{"id": "distort.roughen", "params": {"bogus": 1}}]), "bogus"),
        ("test.engine.gone", json!([{"id": "plugin.test.engine.gone"}]), "no such effect"),
        ("test.engine.badn", json!([{"id": "plugin.test.engine.fx", "params": {"n": "two"}}]), "`n`"),
        ("test.engine.file", json!([{"id": "distort.glass", "params": {"textureImage": {"path": "/etc/hosts"}}}]), "textureImage"),
        ("test.engine.file2", json!([{"id": "texture.texturizer", "params": {"textureImage": {"path": "/etc/hosts"}}}]), "textureImage"),
        ("test.engine.file3", json!([{"id": "artistic.roughPastels", "params": {"textureImage": {"path": "/etc/hosts"}}}]), "textureImage"),
        ("test.engine.two3d", json!([{"id": "threeD.extrude"}, {"id": "threeD.extrude"}]), "one 3D effect"),
    ] {
        let e = filter(&mut s, name, fx).unwrap_err().to_string();
        assert!(e.contains("objects[0].effects") && e.contains(why), "{name}: {e}");
        assert_eq!(s.doc().unwrap().doc, before, "{name}");
    }
}

/// Adds symbol `name` to the active document: a black triangle, or with `anchors` a path of that
/// many anchors that paints nothing.
fn add_symbol(s: &mut Session, name: &str, anchors: Option<usize>) {
    use vectorcraft_doc::{Appearance, Symbol};
    s.edit("Set up", |d, _| {
        let path = match anchors {
            Some(n) => PathData::single(SubPath::polyline(&(0..n).map(|i| Point::new((i % 100) as f64, (i % 7) as f64)).collect::<Vec<_>>(), false)),
            None => triangle(),
        };
        let mut art = vectorcraft_doc::Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0));
        if anchors.is_some() {
            art.appearance.items.clear();
        }
        d.symbols.push(Symbol { name: name.into(), art: std::sync::Arc::new(art), dynamic: false });
        Ok(())
    })
    .unwrap();
}

/// The symbols that the graphics and Map Art of a filter's 3D effect name are looked up in the
/// document, as `effect.apply` looks them up: one it has is taken, one it lacks is refused with the
/// same reason and changes nothing. An object whose 3D effect already names a symbol that is gone
/// keeps it when a filter changes the effect.
#[test]
fn a_filters_3d_graphics_name_symbols_of_the_document() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    add_symbol(&mut s, "Mark", None);
    let filter = |s: &mut Session, name: &str, effect: Value| {
        let out = json!({"objects": [{"id": id.0, "effects": [effect]}]}).to_string();
        install_wat(s, &tpl::returning(&tpl::manifest(name, "filter", "{}"), &out));
        s.execute("plugin.run", &json!({"id": name, "ids": [id.0]}))
    };
    let before = s.doc().unwrap().doc.clone();
    for (i, (effect, params)) in [
        ("threeD.extrude", json!({"graphics": [{"symbol": "Mark"}, {"symbol": "Gone"}]})),
        ("threeD.revolve", json!({"graphics": [{"symbol": "Gone"}]})),
        ("threeD.classicExtrude", json!({"mapArt": [{"surface": 1, "symbol": "Gone"}]})),
    ]
    .into_iter()
    .enumerate()
    {
        let menu = s.execute("effect.apply", &json!({"ids": [id.0], "effect": effect, "item": null, "params": params})).unwrap_err().to_string();
        assert!(menu.contains("no symbol named `Gone`"), "{effect}: {menu}");
        let e = filter(&mut s, &format!("test.engine.gone3d{i}"), json!({"id": effect, "params": params})).unwrap_err().to_string();
        assert!(e.contains("objects[0].effects") && e.contains("no symbol named `Gone`"), "{effect}: {e}");
        assert_eq!(s.doc().unwrap().doc, before, "{effect}");
    }
    let maps = json!({"mapArt": [{"surface": 1, "symbol": "Mark"}]});
    filter(&mut s, "test.engine.mapart", json!({"id": "threeD.classicExtrude", "params": maps})).unwrap();
    assert_eq!(node(&s, id).appearance.effects[0].params["mapArt"][0]["symbol"], "Mark");
    let graphics = json!([{"symbol": "Mark", "face": "front", "x": 0.0, "y": 0.0, "scale": 100.0, "rotation": 0.0}]);
    filter(&mut s, "test.engine.graphics", json!({"id": "threeD.extrude", "params": {"depth": 10, "graphics": graphics}})).unwrap();
    assert_eq!(node(&s, id).appearance.effects[0].params["graphics"], graphics);
    // The symbol goes, and a filter makes the solid deeper.
    s.edit("Set up", |d, _| {
        d.symbols.clear();
        Ok(())
    })
    .unwrap();
    filter(&mut s, "test.engine.deeper", json!({"id": "threeD.extrude", "params": {"depth": 20, "graphics": graphics}})).unwrap();
    let kept = &node(&s, id).appearance.effects[0];
    assert_eq!((kept.params["depth"].as_f64(), &kept.params["graphics"]), (Some(20.0), &graphics));
    // A filter given that object may copy it, and one given an object without it can't name it.
    let plain = rect(&mut s, 50.0, "#ff0000");
    let copying = |s: &mut Session, name: &str, given: NodeId| {
        let copy = json!({"path": triangle(), "effects": [{"id": "threeD.extrude", "params": {"graphics": graphics}}]});
        let out = json!({"objects": [{"id": given.0}, copy]}).to_string();
        install_wat(s, &tpl::returning(&tpl::manifest(name, "filter", "{}"), &out));
        s.execute("plugin.run", &json!({"id": name, "ids": [given.0]}))
    };
    let before = s.doc().unwrap().doc.clone();
    let e = copying(&mut s, "test.engine.other", plain).unwrap_err().to_string();
    assert!(e.contains("objects[1].effects") && e.contains("no symbol named `Mark`"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    let made = copying(&mut s, "test.engine.copies", id).unwrap();
    let copy = NodeId(made["ids"][1].as_u64().unwrap());
    assert_eq!(node(&s, copy).appearance.effects[0].params["graphics"], graphics);
}

/// The 3D effects of one output map a limited amount of symbol art together: eight objects that
/// each map a symbol of 600,000 anchors are refused, and one alone is taken, as `effect.apply` takes
/// it. Hidden, all are taken: a hidden effect's art is not read.
#[test]
fn a_filters_3d_effects_map_a_limited_amount_of_symbol_art() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..8).map(|i| rect(&mut s, 10.0 + 40.0 * f64::from(i), "#ff0000")).collect();
    add_symbol(&mut s, "Long", Some(600_000));
    let filter = |s: &mut Session, name: &str, ids: &[NodeId], visible: bool| {
        let effects = json!([{"id": "threeD.extrude", "params": {"graphics": [{"symbol": "Long"}]}, "visible": visible}]);
        let objects: Vec<Value> = ids.iter().map(|id| json!({"id": id.0, "effects": effects})).collect();
        install_wat(s, &tpl::returning(&tpl::manifest(name, "filter", "{}"), &json!({"objects": objects}).to_string()));
        s.execute("plugin.run", &json!({"id": name, "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}))
    };
    let before = s.doc().unwrap().doc.clone();
    let e = filter(&mut s, "test.engine.longall", &ids, true).unwrap_err().to_string();
    assert!(e.contains("].effects") && e.contains("too much symbol art"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    filter(&mut s, "test.engine.longhidden", &ids, false).unwrap();
    assert_eq!(ids.iter().filter(|id| !node(&s, **id).appearance.effects[0].visible).count(), ids.len());
    run(&mut s, "edit.undo", json!({}));
    filter(&mut s, "test.engine.longone", &ids[..1], true).unwrap();
    assert_eq!(node(&s, ids[0]).appearance.effects[0].params["graphics"][0]["symbol"], "Long");
    let params = json!({"graphics": [{"symbol": "Long"}]});
    run(&mut s, "effect.apply", json!({"ids": [ids[1].0], "effect": "threeD.extrude", "item": null, "params": params}));
    assert_eq!(node(&s, ids[1]).appearance.effects[0].params["graphics"][0]["symbol"], "Long");
}

/// The region of a clipping path measured while the geometry of an output is limited is whole: it is
/// kept for later clicks and measurements. Its steps count.
#[test]
fn a_clipping_region_kept_for_clicks_is_whole_inside_a_geometry_limit() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_render::effects;
    // A session registers how the document measures such a region.
    let _s = Session::new();
    let member = |id: u64, x: f64| {
        std::sync::Arc::new(vectorcraft_doc::Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Default::default()))
    };
    let mut mask = vectorcraft_doc::Node::group(NodeId(1), vec![member(2, 0.0), member(3, 4.0)]);
    mask.extras_mut().clip_intersect = true;
    let before = effects::geometry_work();
    let limited = effects::within_geometry_work(0, || mask.clip_box(None)).expect("the members overlap");
    assert!(effects::geometry_work() > before);
    assert!((limited.x0 - 4.0).abs() < 0.01 && (limited.x1 - 10.0).abs() < 0.01, "{limited:?}");
    assert_eq!(mask.clip_box(None), Some(limited), "the same region after the limit");
}

/// A filter keeps data with the document: it writes it with `documentData` in the same undo step as
/// its objects (`null` removes it) and reads what it last wrote in `_context.documentData`, which
/// no other filter is given. It is the document's foreign data, so the native file keeps it with
/// no section of its own. More than the limit is refused.
#[test]
fn filters_keep_their_data_with_the_document() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let pid = "test.engine.data";
    let returning = |out: Value| tpl::returning(&tpl::manifest(pid, "filter", "{}"), &out.to_string());
    let keep = |data: Value| json!({"objects": [{"id": id.0}], "documentData": data});
    let data = |s: &Session| s.doc().unwrap().doc.plugin_data(pid).cloned();
    let filter = |s: &mut Session, pid: &str| s.execute("plugin.run", &json!({"id": pid, "ids": [id.0]}));
    install_wat(&mut s, &returning(keep(json!({"pen": 2}))));
    filter(&mut s, pid).unwrap();
    assert_eq!(data(&s), Some(json!({"pen": 2})));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(data(&s), None, "one undo step with the objects");
    run(&mut s, "edit.redo", json!({}));
    // Read back: these name the object only when they are given what they look for.
    let named = |name: &str| json!({"objects": [{"id": id.0, "name": name}]}).to_string();
    let when_given =
        |pid: &str, needle: &str, name: &str| tpl::when_given(&tpl::manifest(pid, "filter", "{}"), tpl::Given::Params, needle, &named(name));
    install_wat(&mut s, &when_given(pid, r#""documentData":{"pen":2}"#, "Pen 2"));
    filter(&mut s, pid).unwrap();
    assert_eq!(node(&s, id).name.as_deref(), Some("Pen 2"));
    // Another filter is given nothing: what a filter keeps is its own.
    let other = "test.engine.other";
    install_wat(&mut s, &when_given(other, r#""documentData":null"#, "Nothing kept"));
    filter(&mut s, other).unwrap();
    assert_eq!(node(&s, id).name.as_deref(), Some("Nothing kept"));
    // Saved with the document, among its foreign data.
    let saved = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(saved.plugin_data(pid), Some(&json!({"pen": 2})));
    assert_eq!(saved.unknown.get(vectorcraft_doc::plugin_data::PLUGIN_DATA), Some(&json!({pid: {"pen": 2}})));
    // Too much is refused, and the document stays as it was; null removes the data.
    let before = s.doc().unwrap().doc.clone();
    let big = "x".repeat(vectorcraft_plugins::objects::MAX_DOCUMENT_DATA);
    install_wat(&mut s, &returning(keep(json!(big))));
    let e = filter(&mut s, pid).unwrap_err().to_string();
    assert!(e.contains("documentData"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    install_wat(&mut s, &returning(keep(Value::Null)));
    filter(&mut s, pid).unwrap();
    assert_eq!(data(&s), None);
}

/// A filter run whose output changes nothing (an echo) records no undo step, leaves a saved
/// document unmodified and the document as it was, and still selects its objects. One that changes
/// one of the objects records exactly one step, and running it again records none.
#[test]
fn a_filter_run_that_changes_nothing_records_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    let b = rect(&mut s, 40.0, "#0000ff");
    let echo = "test.engine.noop.echo";
    install_wat(&mut s, &tpl::module(&tpl::manifest(echo, "filter", "{}"), tpl::ECHO, "", 1));
    run(&mut s, "select.none", json!({}));
    s.doc_mut().unwrap().mark_saved();
    let (doc, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let r = run(&mut s, "plugin.run", json!({"id": echo, "ids": [a.0, b.0]}));
    assert_eq!(r["ids"], json!([a.0, b.0]));
    let st = s.doc().unwrap();
    assert!(std::sync::Arc::ptr_eq(&st.doc, &doc), "the document stays as it was");
    assert_eq!((st.history.undo.len(), st.is_dirty()), (undo, false), "no undo step; still saved");
    assert_eq!(st.selection.objects, [a, b], "its objects are selected");
    // Renaming one object of the two is one undo step.
    let renamer = "test.engine.noop.renamer";
    let renamed = json!({"objects": [{"id": a.0, "name": "Renamed"}, {"id": b.0}]});
    install_wat(&mut s, &tpl::returning(&tpl::manifest(renamer, "filter", "{}"), &renamed.to_string()));
    run(&mut s, "plugin.run", json!({"id": renamer, "ids": [a.0, b.0]}));
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.is_dirty()), (undo + 1, true));
    assert_eq!(node(&s, a).name.as_deref(), Some("Renamed"));
    // Run again, it renames nothing: no second step.
    run(&mut s, "plugin.run", json!({"id": renamer, "ids": [a.0, b.0]}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    for id in [echo, renamer] {
        run(&mut s, "plugin.remove", json!({"id": id}));
    }
}

/// A filter that writes the data it already keeps with the document records no undo step; writing
/// other data, or removing it, records one, and removing data it does not keep records none.
#[test]
fn a_filter_that_keeps_the_same_data_records_no_undo_step() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let pid = "test.engine.noop.data";
    let keep = |s: &mut Session, data: Value| {
        let out = json!({"objects": [{"id": id.0}], "documentData": data});
        install_wat(s, &tpl::returning(&tpl::manifest(pid, "filter", "{}"), &out.to_string()));
        run(s, "plugin.run", json!({"id": pid, "ids": [id.0]}));
        s.doc().unwrap().history.undo.len()
    };
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(keep(&mut s, json!({"pen": 2})), undo + 1);
    assert_eq!(keep(&mut s, json!({"pen": 2})), undo + 1, "the same data: no step");
    assert_eq!(keep(&mut s, json!({"pen": 3})), undo + 2);
    assert_eq!(keep(&mut s, Value::Null), undo + 3, "removed");
    assert_eq!(keep(&mut s, Value::Null), undo + 3, "nothing kept to remove: no step");
    assert_eq!(s.doc().unwrap().doc.plugin_data(pid), None);
    run(&mut s, "plugin.remove", json!({"id": pid}));
}

/// A plug-in command whose run changes nothing records no undo step, and so does a filter or a
/// command that may call commands and hands back what it is given.
#[test]
fn a_plugin_command_that_changes_nothing_records_no_undo_step() {
    let mut s = session();
    rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "select.all", json!({}));
    let undo = s.doc().unwrap().history.undo.len();
    let id = "test.engine.noop.cmds";
    install_wat(&mut s, &grower(id));
    run(&mut s, &format!("plugin.{id}.tidy"), json!({}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "tidy hands back its input");
    run(&mut s, "plugin.remove", json!({"id": id}));
    let calling = "test.engine.noop.calling";
    install_echo_calling(&mut s, calling, r#"[{"id":"same","label":"Same"}]"#);
    run(&mut s, &format!("plugin.{calling}.same"), json!({}));
    run(&mut s, "plugin.run", json!({"id": calling}));
    assert!(!s.in_interaction());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "an echo that may call commands");
    run(&mut s, "plugin.remove", json!({"id": calling}));
}

#[test]
fn plugin_management_commands() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    install(&mut s, DESATURATE);
    let list = run(&mut s, "plugin.list", json!({}));
    assert!(list["plugins"].as_array().unwrap().iter().any(|p| p["id"] == DESATURATE_ID));
    let info = run(&mut s, "plugin.info", json!({"id": DESATURATE_ID}));
    assert_eq!(info["defaults"], json!({"amount": 100.0}));
    assert_eq!(info["params"], "{amount: 0..100 (100)}");
    assert_eq!(info["manifest"]["kind"], "filter");
    // Refused installs.
    for bad in [
        json!({}),
        json!({"dataBase64": "!!"}),
        json!({"dataBase64": "AGFzbQ=="}),
        json!({"dataBase64": vectorcraft_format::base64_encode(DESATURATE), "replace": false}),
    ] {
        assert!(s.execute("plugin.install", &bad).is_err(), "{bad}");
    }
    assert!(s.execute("plugin.info", &json!({"id": "test.engine.nothing"})).is_err());
    assert!(s.execute("plugin.remove", &json!({"id": "test.engine.nothing"})).is_err());
    assert!(s.execute("plugin.reload", &json!({})).is_err(), "no folder set");

    // The Additional Plug-ins Folder preference installs what's in it.
    let dir = std::env::temp_dir().join(format!("vectorcraft-engine-plugins-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = tpl::returning(&tpl::manifest("test.engine.folder", "filter", "{}"), r#"{"objects":[]}"#);
    std::fs::write(dir.join("folder.wasm"), wat::parse_str(src).unwrap()).unwrap();
    std::fs::write(dir.join("broken.wasm"), b"\0asm?").unwrap();
    run(&mut s, "prefs.set", json!({"key": "pluginsFolder", "value": dir.display().to_string()}));
    assert!(vectorcraft_plugins::registry::get("test.engine.folder").is_some());
    run(&mut s, "plugin.remove", json!({"id": "test.engine.folder"}));
    let r = run(&mut s, "plugin.reload", json!({}));
    assert_eq!(r["loaded"], json!(["test.engine.folder"]));
    assert_eq!(r["failed"].as_array().unwrap().len(), 1);
    assert_eq!(run(&mut s, "plugin.list", json!({}))["folder"]["loaded"], json!(["test.engine.folder"]));
    std::fs::remove_dir_all(&dir).ok();
}

/// Clearing the Additional Plug-ins Folder forgets the folder: setting the same folder again
/// installs what is in it, as setting any other folder does.
#[test]
fn plugins_folder_set_again_after_clearing_installs_its_plugins() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let dir = crate::tests_links::Folder::new("plugin-folder-cleared");
    let id = "test.engine.foldercleared";
    let src = tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#);
    std::fs::write(dir.0.join("cleared.wasm"), wat::parse_str(src).unwrap()).unwrap();
    let mut s = session();
    let folder = json!({"key": "pluginsFolder", "value": dir.0.display().to_string()});
    run(&mut s, "prefs.set", folder.clone());
    assert_eq!(run(&mut s, "plugin.list", json!({}))["folder"]["loaded"], json!([id]), "installed from the folder");
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    run(&mut s, "prefs.set", json!({"key": "pluginsFolder", "value": ""}));
    assert_eq!(run(&mut s, "plugin.list", json!({}))["folder"]["loaded"], json!(null), "a cleared folder loads nothing");
    // A failed batch that set the folder forgets it too. The plug-in it installed stays.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let steps = json!([{"command": "prefs.set", "params": folder.clone()}, {"command": "select.set", "params": {"ids": [999_999]}}]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    assert_eq!(run(&mut s, "plugin.list", json!({}))["folder"]["loaded"], json!(null), "the failed batch forgets the folder");
    run(&mut s, "plugin.remove", json!({"id": id}));
    run(&mut s, "prefs.set", folder);
    assert_eq!(run(&mut s, "plugin.list", json!({}))["folder"]["loaded"], json!([id]), "installed again when the folder is set again");
    run(&mut s, "plugin.remove", json!({"id": id}));
    // A failed batch that cleared the folder puts it back without installing the plug-in removed before the batch.
    let steps = json!([{"command": "prefs.reset"}, {"command": "select.set", "params": {"ids": [999_999]}}]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    assert_eq!(s.prefs.plugins_folder, dir.0.display().to_string());
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "the removed plug-in stays removed");
}

/// Under automation read roots, `plugin.list` names the plug-in folder last loaded, its failed
/// files and a plug-in's source file only inside them: a folder outside is `null`, and a file
/// outside is named by its file name.
#[test]
fn plugin_list_leaves_out_paths_outside_the_read_root() {
    use crate::file_access::{AutomationRoots, confine};
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let base = crate::tests_links::Folder::new("plugin-list-read-root");
    let (inside, outside) = (base.0.join("in"), base.0.join("out"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let id = "test.engine.listroots";
    let src = tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#);
    std::fs::write(outside.join("hidden.wasm"), wat::parse_str(src).unwrap()).unwrap();
    std::fs::write(outside.join("broken.wasm"), b"\0asm?").unwrap();
    let folder = outside.to_string_lossy().to_string();
    let mut s = session();
    let r = run(&mut s, "plugin.reload", json!({"path": folder}));
    assert_eq!(r["loaded"], json!([id]), "{r}");
    let broken = outside.join("broken.wasm").to_string_lossy().to_string();
    let source = outside.join("hidden.wasm").to_string_lossy().to_string();
    let entry = |list: &Value| list["plugins"].as_array().unwrap().iter().find(|p| p["id"] == id).cloned().unwrap();

    // The person sees the paths.
    let person = run(&mut s, "plugin.list", json!({}));
    assert_eq!((&person["folder"]["folder"], &person["folder"]["failed"][0]["file"]), (&json!(folder), &json!(broken)), "{person}");
    assert_eq!(entry(&person)["source"], json!(source));

    // The client sees their names.
    let roots = AutomationRoots::new(&[&inside], &[]).unwrap();
    let listed = confine(roots.as_ref(), || s.execute("plugin.list", &json!({}))).unwrap();
    let report = &listed["folder"];
    assert_eq!((&report["folder"], &report["loaded"], &report["failed"][0]["file"]), (&Value::Null, &json!([id]), &json!("broken.wasm")), "{listed}");
    assert_eq!(entry(&listed)["source"], "hidden.wasm");
    let info = confine(roots.as_ref(), || s.execute("plugin.info", &json!({"id": id}))).unwrap();
    assert_eq!(info["source"], "hidden.wasm");
    let outside_text = json!(folder).to_string();
    for reply in [&listed, &info] {
        assert!(!reply.to_string().contains(outside_text.trim_matches('"')), "no path outside the root: {reply}");
    }

    // A read root holding the folder shows it whole.
    let wider = AutomationRoots::new(&[&outside], &[]).unwrap();
    let listed = confine(wider.as_ref(), || s.execute("plugin.list", &json!({}))).unwrap();
    assert_eq!(listed["folder"]["folder"], json!(folder), "{listed}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// An open plug-in file is named by the real path `std::fs::canonicalize` gives its path, the form
/// the automation roots are kept in.
#[cfg(any(unix, windows))]
#[test]
fn an_open_plugin_file_is_named_by_its_real_path() {
    let base = crate::tests_links::Folder::new("plugin-opened-path");
    let file = base.0.join("a.wasm");
    std::fs::write(&file, b"\0asm").unwrap();
    let open = std::fs::File::open(&file).unwrap();
    let named = vectorcraft_plugins::registry::opened_path(&open, &file).ok();
    drop(open);
    assert_eq!(named, Some(std::fs::canonicalize(&file).unwrap()));
}

/// Under automation read roots, a plug-in file inside them installs by its path, as the real path
/// of the open file passes the roots too, and one outside them is refused.
#[test]
fn a_plugin_file_installs_under_the_read_root_that_holds_it() {
    use crate::file_access::{AutomationRoots, confine};
    let base = crate::tests_links::Folder::new("plugin-install-read-root");
    let (inside, outside) = (base.0.join("in"), base.0.join("out"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let id = "test.engine.installroots";
    let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap();
    std::fs::write(inside.join("a.wasm"), &module).unwrap();
    std::fs::write(outside.join("b.wasm"), &module).unwrap();
    let roots = AutomationRoots::new(&[&inside], &[]).unwrap();
    let mut s = session();
    let install =
        |s: &mut Session, file: std::path::PathBuf| confine(roots.as_ref(), || s.execute("plugin.install", &json!({"path": file.to_string_lossy()})));
    let refused = install(&mut s, outside.join("b.wasm"));
    assert!(refused.as_ref().is_err_and(|e| e.to_string().contains("b.wasm")), "{refused:?}");
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "nothing installed from outside the root");
    let installed = install(&mut s, inside.join("a.wasm"));
    assert!(installed.is_ok(), "{installed:?}");
    assert!(vectorcraft_plugins::registry::remove(id), "installed from inside the root");
}

/// Under automation read roots, a plug-in turned off for the next launch is listed with a file
/// outside them named by its file name, and `plugin.setEnabled` turns it on by that name.
#[test]
fn disabled_plugins_name_files_outside_the_read_root_by_their_names() {
    if !in_own_process("disabled_plugins_name_files_outside_the_read_root_by_their_names") {
        return;
    }
    use crate::file_access::{AutomationRoots, confine};
    let base = crate::tests_links::Folder::new("plugin-disabled-read-root");
    let (inside, outside) = (base.0.join("in"), base.0.join("out"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let id = "test.engine.disabledroots";
    let src = tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#);
    let file = outside.join("off.wasm");
    std::fs::write(&file, wat::parse_str(src).unwrap()).unwrap();
    let file = file.to_string_lossy().to_string();
    let mut s = session();
    run(&mut s, "plugin.install", json!({"path": file}));
    let roots = AutomationRoots::new(&[&inside], &[]).unwrap();
    // The client turns it off by the source plugin.list shows.
    let listed = confine(roots.as_ref(), || s.execute("plugin.list", &json!({}))).unwrap();
    let source = listed["plugins"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap()["source"].clone();
    assert_eq!(source, "off.wasm", "{listed}");
    confine(roots.as_ref(), || s.execute("plugin.setEnabled", &json!({"file": source, "enabled": false}))).unwrap();
    assert_eq!(run(&mut s, "plugin.safeMode", json!({}))["disabled"][0]["file"], json!(file), "the person sees the path");

    let outside_text = json!(outside.to_string_lossy()).to_string();
    for cmd in ["plugin.list", "plugin.safeMode"] {
        let r = confine(roots.as_ref(), || s.execute(cmd, &json!({}))).unwrap();
        assert_eq!(r["disabled"][0]["file"], "off.wasm", "{cmd}: {r}");
        assert!(!r.to_string().contains(outside_text.trim_matches('"')), "{cmd}: no path outside the root: {r}");
    }
    let r = confine(roots.as_ref(), || s.execute("plugin.setEnabled", &json!({"file": "off.wasm", "enabled": true}))).unwrap();
    assert_eq!((&r["changed"], &r["disabled"]), (&json!(true), &json!([])), "{r}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// While a session loads the plug-ins folder in the background, another session's `plugin.list`
/// reports the folder as loading; once the load installs, it reports what loaded.
#[test]
fn another_session_lists_a_folder_still_loading_as_loading() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("another_session_lists_a_folder_still_loading_as_loading") {
        return;
    }
    let id = "test.engine.listedloading";
    let (folder, _) = store_with("plugin-listed-loading", id);
    let mut background = session();
    background.load_plugins_in_background(true);
    run(&mut background, "prefs.set", json!({"values": {"pluginsFolder": folder.0.display().to_string()}}));
    let mut other = session();
    let listed = run(&mut other, "plugin.list", json!({}));
    assert_eq!(listed["folder"]["loading"], true, "{listed}");
    background.finish_plugin_loads();
    let listed = run(&mut other, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(id));
    assert_eq!(listed["folder"]["loaded"], json!([id]), "{listed}");
    assert!(listed["folder"].get("loading").is_none(), "{listed}");
}

/// A failed batch whose step set the plug-ins folder, which loads in the background, installs nothing from it later.
#[test]
fn a_failed_batch_ends_the_folder_load_its_step_started() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let id = "test.engine.batchfolder";
    let (folder, _) = store_with("plugin-batch-folder", id);
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    s.load_plugins_in_background(true);
    // The failing step does not wait for the load, as one that may edit or sets a preference would.
    assert!(!crate::waits_for_plugin_loads("prefs.get"));
    let steps = json!([
        {"command": "prefs.set", "params": {"key": "pluginsFolder", "value": folder.0.display().to_string()}},
        {"command": "prefs.get", "params": {"key": "noSuchPreference"}},
    ]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    assert!(!s.plugins_loading());
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    assert_eq!(s.prefs.plugins_folder, "");
}

/// A batch that changes the plug-ins folder and fails while another session loads its own folder
/// leaves that load reported, and doesn't load the folder it puts back again: a plug-in removed from
/// it since stays removed.
#[test]
fn a_failed_batch_leaves_the_folder_load_of_another_session() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("a_failed_batch_leaves_the_folder_load_of_another_session") {
        return;
    }
    let (removed, loading, set) = ("test.engine.batchother.removed", "test.engine.batchother.loading", "test.engine.batchother.set");
    let (own_folder, _) = store_with("plugin-batch-other-own", removed);
    let (loading_folder, _) = store_with("plugin-batch-other-loading", loading);
    let (set_folder, _) = store_with("plugin-batch-other-set", set);
    let mut s = session();
    run(&mut s, "prefs.set", json!({"values": {"pluginsFolder": own_folder.0.display().to_string()}}));
    assert!(vectorcraft_plugins::registry::remove(removed), "installed from the folder");
    let mut background = session();
    background.load_plugins_in_background(true);
    run(&mut background, "prefs.set", json!({"values": {"pluginsFolder": loading_folder.0.display().to_string()}}));
    // The first batch leaves the record of the other session's load in place; the second replaces it.
    for folder in [String::new(), set_folder.0.display().to_string()] {
        let steps = json!([
            {"command": "prefs.set", "params": {"key": "pluginsFolder", "value": folder}},
            {"command": "select.set", "params": {"ids": [999_999]}},
        ]);
        s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
        assert!(vectorcraft_plugins::registry::get(removed).is_none(), "loaded again after a batch set {folder:?}");
        let listed = run(&mut s, "plugin.list", json!({}));
        assert_eq!(listed["folder"]["loading"], true, "after a batch set {folder:?}: {listed}");
    }
    background.finish_plugin_loads();
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(loading) && vectorcraft_plugins::registry::remove(set));
    assert_eq!(listed["folder"]["loaded"], json!([loading]), "{listed}");
}

/// A batch that sets the plug-ins folder and clears it again before it fails puts back the report of
/// the folder that another session loaded.
#[test]
fn a_failed_batch_that_cleared_its_plugins_folder_puts_back_another_sessions() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("a_failed_batch_that_cleared_its_plugins_folder_puts_back_another_sessions") {
        return;
    }
    let (theirs, set) = ("test.engine.batchcleared.theirs", "test.engine.batchcleared.set");
    let (their_folder, _) = store_with("plugin-batch-cleared-theirs", theirs);
    let (set_folder, _) = store_with("plugin-batch-cleared-set", set);
    let (mut other, mut s) = (session(), session());
    run(&mut other, "prefs.set", json!({"values": {"pluginsFolder": their_folder.0.display().to_string()}}));
    let steps = json!([
        {"command": "prefs.set", "params": {"key": "pluginsFolder", "value": set_folder.0.display().to_string()}},
        {"command": "prefs.set", "params": {"key": "pluginsFolder", "value": ""}},
        {"command": "select.set", "params": {"ids": [999_999]}},
    ]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(theirs) && vectorcraft_plugins::registry::remove(set));
    assert_eq!(listed["folder"]["loaded"], json!([theirs]), "{listed}");
}

/// The report of a `plugin.reload` in a batch that fails stays: its plug-ins stay installed.
#[test]
fn a_failed_batch_leaves_the_report_of_its_plugin_reload() {
    // Other tests' `prefs.set` replaces the folder last loaded, which the process keeps.
    if !in_own_process("a_failed_batch_leaves_the_report_of_its_plugin_reload") {
        return;
    }
    let (set, reloaded) = ("test.engine.batchreload.set", "test.engine.batchreload.reloaded");
    let (set_folder, _) = store_with("plugin-batch-reload-set", set);
    let (reloaded_folder, _) = store_with("plugin-batch-reload-reloaded", reloaded);
    let mut s = session();
    run(&mut s, "prefs.set", json!({"values": {"pluginsFolder": set_folder.0.display().to_string()}}));
    let steps = json!([
        {"command": "prefs.set", "params": {"key": "pluginsFolder", "value": ""}},
        {"command": "plugin.reload", "params": {"path": reloaded_folder.0.display().to_string()}},
        {"command": "select.set", "params": {"ids": [999_999]}},
    ]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(vectorcraft_plugins::registry::remove(set) && vectorcraft_plugins::registry::remove(reloaded));
    assert_eq!(listed["folder"]["loaded"], json!([reloaded]), "{listed}");
}

/// A session that waits for its loads and sets the plug-ins folder another session is still
/// loading in the background loads the folder itself: its plug-in is installed when `prefs.set`
/// returns, and the other session's load, when it installs, counts the same module as loaded.
#[test]
fn a_folder_another_session_is_loading_is_loaded_by_a_session_that_waits() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let id = "test.engine.sharedfolder";
    let (folder, _) = store_with("plugin-shared-folder", id);
    let path = folder.0.display().to_string();
    let mut background = session();
    background.load_plugins_in_background(true);
    run(&mut background, "prefs.set", json!({"values": {"pluginsFolder": path}}));
    assert!(background.plugins_loading(), "the folder loads in the background");
    let mut waits = session();
    run(&mut waits, "prefs.set", json!({"values": {"pluginsFolder": path}}));
    assert!(vectorcraft_plugins::registry::get(id).is_some(), "prefs.set returned before the folder's plug-in installed");
    let report = run(&mut background, "plugin.list", json!({}));
    assert!(!background.plugins_loading());
    assert!(vectorcraft_plugins::registry::remove(id), "{report}");
}

/// A filter that asks for a heavy budget installs only once the user agrees (`allowHeavy`);
/// `plugin.inspect` tells whoever installs it so beforehand, and installs nothing.
#[test]
fn a_heavy_filter_installs_once_the_user_agrees() {
    let mut s = session();
    let id = "test.engine.heavy";
    let data = vectorcraft_format::base64_encode(&heavy(id, 1));
    // With the file's name, as the app passes it.
    let inspected = run(&mut s, "plugin.inspect", json!({"dataBase64": data, "name": "route.wasm"}));
    assert_eq!((inspected["id"].as_str(), inspected["budget"].as_str()), (Some(id), Some("heavy")));
    assert_eq!(inspected["source"], "route.wasm");
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "inspecting installs nothing");
    let e = s.execute("plugin.install", &json!({"dataBase64": data})).unwrap_err().to_string();
    assert!(e.contains("heavy budget") && e.contains("5 minutes") && e.contains("allowHeavy"), "{e}");
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    let info = run(&mut s, "plugin.install", json!({"dataBase64": data, "allowHeavy": true}));
    assert_eq!(info["budget"], "heavy");
    assert_eq!(vectorcraft_plugins::registry::get(id).unwrap().limits().fuel_base, vectorcraft_plugins::HEAVY_FUEL);
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(listed["plugins"].as_array().unwrap().iter().any(|p| p["id"] == id && p["budget"] == "heavy"));
    // A light plug-in's entry says nothing of budgets.
    assert!(install(&mut s, DESATURATE).get("budget").is_none());
}

/// The refusal of a heavy filter names it as prompts show text: a right-to-left override in its
/// name is escaped, so it can't reorder the message around it.
#[test]
fn a_heavy_filter_refusal_escapes_its_name() {
    let mut s = session();
    // The override as a JSON escape in the manifest.
    let rlo = format!("\\u{:04X}", 0x202E);
    let manifest = format!(r#"{{"id":"test.engine.heavy.name","name":"Route{rlo}txt.exe","version":"1","kind":"filter","budget":"heavy"}}"#);
    let module = wat::parse_str(tpl::spinning(&manifest, 1, r#"{"objects":[]}"#)).unwrap();
    let e = s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap_err().to_string();
    assert!(e.contains("“Route\\u{202E}txt.exe” asks for a heavy budget"), "{e}");
}

/// A module that carries its manifest in a `vc_manifest` custom section is inspected and installed
/// without any of its code running: its start function traps and its `vc_manifest` export loops.
#[test]
fn a_plugin_with_a_manifest_section_installs_without_running() {
    let mut s = session();
    let id = "test.engine.section";
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"filter","abi":1}}"#);
    let extra = r#"(func (export "vc_manifest") (result i64) (loop $l (br $l)) (i64.const 0)) (func $trap unreachable) (start $trap)"#;
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::sectioned(&manifest, tpl::ECHO, extra, 1)).unwrap());
    let inspected = run(&mut s, "plugin.inspect", json!({"dataBase64": data}));
    assert_eq!(inspected["id"], id);
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "inspecting installs nothing");
    assert_eq!(run(&mut s, "plugin.install", json!({"dataBase64": data}))["id"], id);
    assert!(vectorcraft_plugins::registry::get(id).is_some());
    run(&mut s, "plugin.remove", json!({"id": id}));
}

#[test]
fn invalid_install_flags_are_refused() {
    let mut s = session();
    let id = "test.engine.heavy.flags";
    let data = vectorcraft_format::base64_encode(&heavy(id, 1));
    for allow in [json!("true"), json!(1), json!(null)] {
        let e = s.execute("plugin.install", &json!({"dataBase64": data, "allowHeavy": allow})).unwrap_err().to_string();
        assert!(e.contains("`allowHeavy` must be true or false"), "allowHeavy {allow}: {e}");
        assert!(vectorcraft_plugins::registry::get(id).is_none(), "installed with allowHeavy {allow}");
    }
    // Left out, the flag asks for the user's agreement.
    let e = s.execute("plugin.install", &json!({"dataBase64": data})).unwrap_err().to_string();
    assert!(e.contains("heavy budget"), "{e}");
    run(&mut s, "plugin.install", json!({"dataBase64": data, "allowHeavy": true}));
    for replace in [json!("false"), json!(0), json!(null)] {
        let e = s.execute("plugin.install", &json!({"dataBase64": data, "allowHeavy": true, "replace": replace})).unwrap_err().to_string();
        assert!(e.contains("`replace` must be true or false"), "replace {replace}: {e}");
    }
    run(&mut s, "plugin.install", json!({"dataBase64": data, "allowHeavy": true}));
    assert!(vectorcraft_plugins::registry::get(id).is_some());
    // A plug-in with the usual budget is refused too.
    let light = "test.engine.light.flags";
    let manifest = format!(r#"{{"id":"{light}","name":"Test {light}","version":"1","kind":"filter"}}"#);
    let output = json!({"objects": [{"path": triangle(), "name": "Plug-in"}]});
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::spinning(&manifest, 1, &output.to_string())).unwrap());
    let e = s.execute("plugin.install", &json!({"dataBase64": data, "allowHeavy": "false"})).unwrap_err().to_string();
    assert!(e.contains("`allowHeavy` must be true or false"), "{e}");
    assert!(vectorcraft_plugins::registry::get(light).is_none());
}

/// A plug-in whose manifest lists permissions installs only once they are all granted (`grant`),
/// which `plugin.inspect` tells beforehand (`needsApproval`) with the permissions and the module's
/// hash. The grant is recorded with that hash and covers only that module: replacing the plug-in
/// (`replace: true`) with one with other bytes needs a new grant. Removing it forgets the grant. A
/// plug-in without `permissions` installs as before, with the ones its kind implies.
#[test]
fn a_plugin_that_lists_permissions_installs_once_they_are_granted() {
    let mut s = session();
    let id = "test.engine.permissions.install";
    let empty = json!({"objects": []});
    let data = |perms: &str| vectorcraft_format::base64_encode(&asking(id, perms, &empty));
    let reads = data(r#"["doc.read"]"#);
    let inspected = run(&mut s, "plugin.inspect", json!({"dataBase64": reads}));
    assert_eq!((&inspected["needsApproval"], &inspected["permissions"]), (&json!(true), &json!(["doc.read"])));
    let hash = vectorcraft_plugins::permissions::sha256_hex(&asking(id, r#"["doc.read"]"#, &empty));
    assert_eq!(inspected["hash"], hash);
    assert!(vectorcraft_plugins::registry::get(id).is_none(), "inspecting installs nothing");
    // Refused without a grant that holds every permission it lists, naming them.
    for (grant, says) in [
        (Value::Null, "asks for the permissions doc.read"),
        (json!([]), "asks for the permissions doc.read"),
        (json!(["doc.write"]), "asks for the permissions doc.read"),
        (json!(["doc.read", "net.fetch"]), "unknown permission `net.fetch`"),
        (json!("doc.read"), "`grant` must be a list"),
        (json!([1]), "`grant` must be a list"),
    ] {
        let e = s.execute("plugin.install", &json!({"dataBase64": reads, "grant": grant})).unwrap_err().to_string();
        assert!(e.contains(says), "grant {grant}: {e}");
        assert!(vectorcraft_plugins::registry::get(id).is_none(), "installed with grant {grant}");
    }
    // `hash` pins the module the user was shown.
    for wrong in [json!("0".repeat(64)), json!(1)] {
        let e = s.execute("plugin.install", &json!({"dataBase64": reads, "grant": ["doc.read"], "hash": wrong})).unwrap_err().to_string();
        assert!(e.contains("SHA-256 `hash`"), "hash {wrong}: {e}");
        assert!(vectorcraft_plugins::registry::get(id).is_none(), "installed with hash {wrong}");
    }
    let installed = run(&mut s, "plugin.install", json!({"dataBase64": reads, "grant": ["doc.read"], "hash": hash}));
    assert_eq!(installed["permissions"], json!(["doc.read"]));
    let g = vectorcraft_plugins::registry::granted(id).unwrap();
    assert_eq!((g.hash.as_str(), g.permissions.as_slice()), (hash.as_str(), &[vectorcraft_plugins::permissions::Permission::DocRead][..]));
    // Replaced with another module that lists the same permissions: granted again, the grant now
    // records the new module's hash.
    let other = asking(id, r#"["doc.read"]"#, &json!({"objects": [], "error": null}));
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": vectorcraft_format::base64_encode(&other)}))["needsApproval"], true);
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&other), "grant": ["doc.read"], "replace": true}));
    assert_eq!(vectorcraft_plugins::registry::granted(id).unwrap().hash, vectorcraft_plugins::permissions::sha256_hex(&other));
    // One that asks for more is refused until it is granted all of them.
    let more = data(r#"["doc.read","doc.write"]"#);
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": more}))["needsApproval"], true);
    let e = s.execute("plugin.install", &json!({"dataBase64": more, "replace": true})).unwrap_err().to_string();
    assert!(e.contains("doc.read, doc.write") && e.contains("`grant`"), "{e}");
    assert_eq!(vectorcraft_plugins::registry::get(id).unwrap().manifest().permissions().len(), 1, "the one installed stays");
    run(&mut s, "plugin.install", json!({"dataBase64": more, "grant": ["doc.write", "doc.read", "state"], "replace": true}));
    assert_eq!(vectorcraft_plugins::registry::granted(id).unwrap().permissions.len(), 2, "only what it lists is recorded");
    // Removed, it is asked again.
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(vectorcraft_plugins::registry::granted(id).is_none());
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": reads}))["needsApproval"], true);
    // A plug-in without `permissions` installs as before, with its kind's.
    let plain = install(&mut s, DESATURATE);
    assert_eq!(plain["permissions"], json!(["doc.read", "doc.write", "state"]));
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": vectorcraft_format::base64_encode(DESATURATE)}))["needsApproval"], false);
}

/// A module with other bytes under an id that was granted is not covered, even when it lists the
/// same permissions: `plugin.inspect` says so, `plugin.install` refuses it and leaves the installed
/// module and its grant alone, and a new `grant` installs it and records its hash. The same bytes
/// install again without asking, and a module that lists no permissions never asks.
#[test]
fn a_grant_covers_only_the_module_that_was_approved() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let mut s = session();
    let id = "test.engine.permissions.bytes";
    let first = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let changed = asking(id, r#"["doc.read"]"#, &json!({"objects": [], "error": null}));
    let (first_data, changed_data) = (vectorcraft_format::base64_encode(&first), vectorcraft_format::base64_encode(&changed));
    let (first_hash, changed_hash) = (sha256_hex(&first), sha256_hex(&changed));
    run(&mut s, "plugin.install", json!({"dataBase64": first_data, "grant": ["doc.read"]}));
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": changed_data}))["needsApproval"], true);
    let e = s.execute("plugin.install", &json!({"dataBase64": changed_data, "replace": true})).unwrap_err().to_string();
    assert!(e.contains("doc.read") && e.contains("`grant`"), "{e}");
    let e = s.execute("plugin.install", &json!({"dataBase64": changed_data, "replace": true, "hash": changed_hash})).unwrap_err().to_string();
    assert!(e.contains("`grant`"), "`hash` is not an approval: {e}");
    assert_eq!(vectorcraft_plugins::registry::get(id).unwrap().hash(), first_hash, "the installed module stays");
    assert_eq!(vectorcraft_plugins::registry::granted(id).unwrap().hash, first_hash, "its grant stays");
    // The same bytes need no new grant.
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": first_data}))["needsApproval"], false);
    run(&mut s, "plugin.install", json!({"dataBase64": first_data}));
    // A new grant installs the changed module, and the old bytes are no longer covered.
    run(&mut s, "plugin.install", json!({"dataBase64": changed_data, "grant": ["doc.read"], "hash": changed_hash, "replace": true}));
    assert_eq!(vectorcraft_plugins::registry::get(id).unwrap().hash(), changed_hash);
    assert_eq!(vectorcraft_plugins::registry::granted(id).unwrap().hash, changed_hash);
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": first_data}))["needsApproval"], true);
    run(&mut s, "plugin.remove", json!({"id": id}));

    // A manifest without a list, or with an empty one, asks for nothing, whatever its bytes.
    let exempt = "test.engine.permissions.exempt";
    for (permissions, out) in [("null", json!({"objects": []})), ("null", json!({"objects": [], "error": null})), ("[]", json!({"objects": []}))] {
        let data = vectorcraft_format::base64_encode(&asking(exempt, permissions, &out));
        assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": data}))["needsApproval"], false, "{permissions}");
        run(&mut s, "plugin.install", json!({"dataBase64": data, "replace": true}));
    }
    run(&mut s, "plugin.remove", json!({"id": exempt}));
}

/// Installing a module that lists no permissions under a granted id forgets the grant, so the
/// formerly approved bytes need a new approval. A refused install leaves the grant, and a module
/// that lists permissions keeps replacing it as before.
#[test]
fn a_module_without_permissions_ends_the_grant_of_its_id() {
    use vectorcraft_plugins::permissions::sha256_hex;
    let mut s = session();
    let id = "test.engine.permissions.replaced";
    let empty = json!({"objects": []});
    let approved = asking(id, r#"["doc.read"]"#, &empty);
    let approved_data = vectorcraft_format::base64_encode(&approved);
    let granted = || vectorcraft_plugins::registry::granted(id).map(|g| g.hash);
    for permissions in ["null", "[]"] {
        let plain = vectorcraft_format::base64_encode(&asking(id, permissions, &empty));
        run(&mut s, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"], "replace": true}));
        // Refused installs change nothing.
        let e = s.execute("plugin.install", &json!({"dataBase64": plain, "hash": "0".repeat(64), "replace": true})).unwrap_err().to_string();
        assert!(e.contains("SHA-256 `hash`"), "{e}");
        let e = s.execute("plugin.install", &json!({"dataBase64": plain, "replace": false})).unwrap_err().to_string();
        assert!(e.contains("already installed"), "{e}");
        let e = s.execute("plugin.install", &json!({"dataBase64": plain})).unwrap_err().to_string();
        assert!(e.contains("`replace: true`"), "{e}");
        assert_eq!(granted(), Some(sha256_hex(&approved)), "{permissions}: a refused install leaves the grant");

        run(&mut s, "plugin.install", json!({"dataBase64": plain, "replace": true}));
        assert_eq!(granted(), None, "{permissions}");
        assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": approved_data}))["needsApproval"], true, "{permissions}");
        let e = s.execute("plugin.install", &json!({"dataBase64": approved_data, "replace": true})).unwrap_err().to_string();
        assert!(e.contains("`grant`"), "{permissions}: {e}");
        assert!(!vectorcraft_plugins::registry::get(id).unwrap().manifest().asks_permissions(), "{permissions}: the module installed stays");
    }
    // With no module installed under the id, the grant ends the same way.
    run(&mut s, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"], "replace": true}));
    vectorcraft_plugins::registry::remove(id);
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&asking(id, "null", &empty))}));
    assert_eq!(granted(), None);
    // A module that lists permissions records its own grant.
    run(&mut s, "plugin.install", json!({"dataBase64": approved_data, "grant": ["doc.read"], "replace": true}));
    assert_eq!(granted(), Some(sha256_hex(&approved)));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A plug-in folder reports a changed module as needing approval and still loads the other files;
/// granted on its own, the changed module loads from the folder. A session without a store uses the
/// grants held by the process.
#[test]
fn a_plugin_folder_skips_a_changed_module_until_it_is_approved() {
    let _folder = PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let id = "test.engine.permissions.folderbytes";
    let plain = "test.engine.permissions.folderplain";
    let first = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let changed = asking(id, r#"["doc.read"]"#, &json!({"objects": [], "error": null}));
    let dir = crate::tests_links::Folder::new("plugin-folder-changed-module");
    let file = dir.0.join("asks.wasm");
    std::fs::write(&file, &first).unwrap();
    std::fs::write(dir.0.join("plain.wasm"), asking(plain, "null", &json!({"objects": []}))).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&first), "grant": ["doc.read"]}));
    let path = json!({"path": dir.0.display().to_string()});
    let r = run(&mut s, "plugin.reload", path.clone());
    assert_eq!((r["loaded"].as_array().unwrap().len(), r["failed"].as_array().unwrap().len()), (2, 0), "{r}");

    std::fs::write(&file, &changed).unwrap();
    let r = run(&mut s, "plugin.reload", path.clone());
    assert_eq!(r["loaded"], json!([plain]), "the other file still loads");
    let failed = r["failed"].as_array().unwrap();
    assert_eq!(failed.len(), 1, "{r}");
    assert!(failed[0]["file"].as_str().unwrap().ends_with("asks.wasm"), "{r}");
    let why = failed[0]["error"].as_str().unwrap();
    assert!(why.contains("needs approval") && why.contains("doc.read"), "{why}");
    let hash = vectorcraft_plugins::permissions::sha256_hex(&first);
    assert_eq!(vectorcraft_plugins::registry::get(id).unwrap().hash(), hash, "the module installed earlier stays");

    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&changed), "grant": ["doc.read"], "replace": true}));
    let r = run(&mut s, "plugin.reload", path);
    assert_eq!(r["failed"], json!([]), "approved on its own, it loads: {r}");
    run(&mut s, "plugin.remove", json!({"id": id}));
    run(&mut s, "plugin.remove", json!({"id": plain}));
}

/// The host enforces what a filter was granted: without `doc.write` an output that changes the
/// document is refused and nothing changes, without `doc.read` it is given no objects, and without
/// `state` it is given no data kept with the document and may not write any.
#[test]
fn a_filter_does_only_what_its_permissions_allow() {
    let mut s = session();
    let id = rect(&mut s, 10.0, "#ff0000");
    let filter = |s: &mut Session, pid: &str| s.execute("plugin.run", &json!({"id": pid, "ids": [id.0]}));
    let grant = |s: &mut Session, wasm: &[u8], perms: Value| {
        run(s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(wasm), "grant": perms, "replace": true}));
    };
    // Denied `doc.write`: renaming the object is refused, and the document and history stay.
    let reader = "test.engine.permissions.reader";
    grant(&mut s, &asking(reader, r#"["doc.read"]"#, &json!({"objects": [{"id": id.0, "name": "Changed"}]})), json!(["doc.read"]));
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let e = filter(&mut s, reader).unwrap_err().to_string();
    assert!(e.contains("wasn't granted `doc.write`"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // Deleting it (leaving it out of the output) and adding objects are changes too.
    for out in [json!({"objects": []}), json!({"objects": [{"id": id.0}, {"path": triangle()}]})] {
        grant(&mut s, &asking(reader, r#"["doc.read"]"#, &out), json!(["doc.read"]));
        assert!(filter(&mut s, reader).is_err(), "{out}");
        assert_eq!(s.doc().unwrap().doc, before, "{out}");
    }
    // Returning the object unchanged changes nothing, so it may.
    grant(&mut s, &asking(reader, r#"["doc.read"]"#, &json!({"objects": [{"id": id.0}]})), json!(["doc.read"]));
    filter(&mut s, reader).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers, before.layers);
    // Granted `doc.write` alone: it is given no objects, so its triangle is added beside the
    // rectangle rather than replacing it.
    let writer = "test.engine.permissions.writer";
    let manifest = format!(r#"{{"id":"{writer}","name":"W","kind":"filter","permissions":["doc.write"]}}"#);
    let added = json!({"objects": [{"path": triangle(), "name": "Given nothing"}]});
    let src = tpl::when_given(&manifest, tpl::Given::Input, r#"{"objects":[]}"#, &added.to_string());
    grant(&mut s, &wat::parse_str(src).unwrap(), json!(["doc.write"]));
    let made = filter(&mut s, writer).unwrap();
    let new = NodeId(made["ids"][0].as_u64().unwrap());
    assert_eq!(node(&s, new).name.as_deref(), Some("Given nothing"));
    assert!(s.doc().unwrap().doc.node(id).is_some(), "the rectangle it wasn't given stays");
    // Without `state`: kept data is not handed over, and writing some is refused.
    run(
        &mut s,
        "plugin.install",
        json!({"dataBase64": vectorcraft_format::base64_encode(&asking("test.engine.permissions.keeper", "null", &json!({"objects": [{"id": id.0}], "documentData": {"pen": 1}})))}),
    );
    filter(&mut s, "test.engine.permissions.keeper").unwrap();
    let stateless = "test.engine.permissions.keeper";
    let manifest = format!(r#"{{"id":"{stateless}","name":"K","kind":"filter","permissions":["doc.read","doc.write"]}}"#);
    let src =
        tpl::when_given(&manifest, tpl::Given::Params, r#""documentData":null"#, &json!({"objects": [{"id": id.0, "name": "No data"}]}).to_string());
    grant(&mut s, &wat::parse_str(src).unwrap(), json!(["doc.read", "doc.write"]));
    filter(&mut s, stateless).unwrap();
    assert_eq!(node(&s, id).name.as_deref(), Some("No data"), "given no kept data");
    let before = s.doc().unwrap().doc.clone();
    grant(
        &mut s,
        &asking(stateless, r#"["doc.read","doc.write"]"#, &json!({"objects": [{"id": id.0}], "documentData": {"pen": 2}})),
        json!(["doc.read", "doc.write"]),
    );
    let e = filter(&mut s, stateless).unwrap_err().to_string();
    assert!(e.contains("wasn't granted `state`"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().doc.plugin_data(stateless), Some(&json!({"pen": 1})));
}

/// A filter whose manifest lists `inputs` is also given the selected type, read-only: an echo
/// changes nothing, and an output that leaves the type out or changes it is refused with the
/// document and undo history as they were, handed in from a run made elsewhere too. A filter
/// without `inputs` is not given the type and so never deletes it. Installing one that lists
/// `inputs` needs the user's grant.
#[test]
fn read_only_kind_field_and_omission_refuse_without_undo() {
    use cmd::plugin::FilterRun;
    let mut s = session();
    let r = rect(&mut s, 10.0, "#ff0000");
    let t = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 80, "text": "Hi"}))["id"].as_u64().unwrap());
    let reads =
        |id: &str| format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read","doc.write"],"inputs":["type"]}}"#);
    // Each case installs another module under the same id, in place of the last (`replace: true`).
    let install_wat = |s: &mut Session, src: &str| {
        let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
        run(s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"], "replace": true}))
    };
    let echo = "test.engine.inputs.echo";
    let module = tpl::module(&reads(echo), tpl::ECHO, "", 1);
    let data = vectorcraft_format::base64_encode(&wat::parse_str(&module).unwrap());
    let e = s.execute("plugin.install", &json!({"dataBase64": data})).unwrap_err().to_string();
    assert!(e.contains("asks for the permissions doc.read, doc.write"), "{e}");
    let listed = install_wat(&mut s, &module);
    assert_eq!(listed["inputs"], json!(["type"]));
    let p = |id: &str| json!({"id": id, "ids": [r.0, t.0]});
    let before = s.doc().unwrap().doc.clone();
    assert_eq!(run(&mut s, "plugin.run", p(echo))["ids"], json!([r.0, t.0]));
    assert_eq!(s.doc().unwrap().doc.layers, before.layers, "an echo changes nothing");
    for (output, says) in [
        (json!({"objects": [{"id": r.0}]}), format!("objects (id {}): a read-only object was left out", t.0)),
        (json!({"objects": [{"id": r.0}, {"id": t.0, "name": "Renamed"}]}), format!("objects[1] (id {}): read-only field 'name' changed", t.0)),
        (json!({"objects": [{"id": r.0}, {"id": t.0}, {"type": "type", "path": triangle()}]}), "`type` must be \"path\" or \"compound\"".into()),
    ] {
        let id = "test.engine.inputs.bad";
        install_wat(&mut s, &tpl::returning(&reads(id), &output.to_string()));
        let (doc, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let e = s.execute("plugin.run", &p(id)).unwrap_err().to_string();
        assert!(e.contains(&says), "{says}: {e}");
        assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&doc, undo), "{output}");
        // Handed in from a run made away from plugin.run, it is refused the same way.
        let made = FilterRun::prepare(&s, &p(id)).unwrap();
        let out = made.run().unwrap();
        made.hand_in(&mut s, out);
        let e = s.execute("plugin.run", &p(id)).unwrap_err().to_string();
        assert!(e.contains(&says), "handed in: {e}");
        assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&doc, undo), "handed in: {output}");
    }
    // Without `inputs` the type isn't given, so leaving it out keeps it.
    let legacy = "test.engine.inputs.legacy";
    install_wat(&mut s, &tpl::returning(&tpl::manifest(legacy, "filter", "{}"), &json!({"objects": [{"id": r.0, "name": "Kept"}]}).to_string()));
    assert_eq!(run(&mut s, "plugin.run", p(legacy))["ids"], json!([r.0]));
    assert_eq!(node(&s, r).name.as_deref(), Some("Kept"));
    assert!(matches!(node(&s, t).kind, vectorcraft_doc::NodeKind::Text(_)), "the type stays");
    // A manifest that lists `inputs` below `api` 2 doesn't install.
    let old = format!(r#"{{"id":"{echo}","name":"Old","kind":"filter","inputs":["type"]}}"#);
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::module(&old, tpl::ECHO, "", 1)).unwrap());
    let e = s.execute("plugin.install", &json!({"dataBase64": data})).unwrap_err().to_string();
    assert!(e.contains("`inputs` needs `api` 2"), "{e}");
}

#[test]
fn typed_filter_deletion_respects_explicit_scope_and_undo() {
    let mut s = session();
    let path = rect(&mut s, 10.0, "#ff0000");
    let text = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 80, "text": "Hi"}))["id"].as_u64().unwrap());
    let id = "test.engine.delete.typed";
    let manifest = json!({
        "id": id, "name": "Delete input", "kind": "filter",
        "api": vectorcraft_plugins::permissions::DELETE_INPUTS_API,
        "permissions": ["doc.read", "doc.write"], "inputs": ["type"], "deleteInputs": ["type"]
    });
    let output = json!({"objects": [{"id": path.0}, {"id": text.0, "delete": true}]});
    let wat = tpl::returning(&manifest.to_string(), &output.to_string());
    let data = vectorcraft_format::base64_encode(&wat::parse_str(&wat).unwrap());
    let refused = s.execute("plugin.install", &json!({"dataBase64": data, "grant": ["doc.read"]}));
    assert!(refused.is_err());
    let installed = run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]}));
    assert_eq!(installed["deleteInputs"], json!(["type"]));

    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let refused = s.execute("plugin.run", &json!({"id": id, "ids": [path.0]})).unwrap_err().to_string();
    assert!(refused.contains("id of a typed input object"), "{refused}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    let applied = run(&mut s, "plugin.run", json!({"id": id, "ids": [path.0, text.0]}));
    assert_eq!(applied["ids"], json!([path.0]));
    assert!(s.doc().unwrap().doc.node(text).is_none());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.node(text), before.node(text));
    run(&mut s, "edit.redo", json!({}));
    assert!(s.doc().unwrap().doc.node(text).is_none());
}

/// A filter at `api` 3 that lists type, images and symbol instances in `writes` changes a type
/// object's characters, an image's transform and opacity and the symbol an instance shows, as one
/// undo step that undo takes back and redo gives again, and the changes are kept when the document
/// is saved and opened. An echo records no undo step; a refused write, and a write by a filter that
/// lists the kinds in `inputs` alone, leave the document and the history as they were.
#[test]
fn a_filter_that_writes_type_images_and_instances_is_one_undo_step() {
    use craft_geom::Affine;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, NodeKind, Symbol};
    let mut s = session();
    let r = rect(&mut s, 10.0, "#ff0000");
    let t = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 80, "text": "Hi"}))["id"].as_u64().unwrap());
    let (mut image, mut inst) = (NodeId(0), NodeId(0));
    s.edit("Set up", |d, _| {
        for name in ["Sun", "Moon"] {
            let art = Arc::new(Node::path(d.alloc_id(), triangle(), Appearance::default()));
            d.symbols.push(Symbol { name: name.into(), art, dynamic: false });
        }
        let layer = d.layers[0].id;
        let im = vectorcraft_doc::ImageObject {
            key: "none".into(),
            width: 4,
            height: 2,
            xf: Affine::translate((100.0, 20.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        image = d.insert(Some(layer), usize::MAX, n).unwrap();
        let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sun".into(), xf: Affine::translate((200.0, 20.0)) });
        inst = d.insert(Some(layer), usize::MAX, n).unwrap();
        Ok(())
    })
    .unwrap();
    let manifest = |id: &str, writes: &str| {
        format!(
            r#"{{"id":"{id}","name":"Revise","kind":"filter","api":3,"permissions":["doc.read","doc.write"],"inputs":["type","image","symbolInstance"]{writes}}}"#
        )
    };
    let all = r#","writes":["type","image","symbolInstance"]"#;
    let put = |s: &mut Session, src: &str| {
        let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
        run(s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"], "replace": true}))
    };
    let p = |id: &str| json!({"id": id, "ids": [r.0, t.0, image.0, inst.0]});
    let style = match &node(&s, t).kind {
        NodeKind::Text(x) => serde_json::to_value(&x.runs[0].style).unwrap(),
        _ => panic!("type"),
    };
    let edits = json!({"objects": [
        {"id": r.0},
        {"id": t.0, "text": {"runs": [{"text": "Bye now", "style": style}]}},
        {"id": image.0, "transform": [2, 0, 0, 2, 50, 60], "opacity": 0.25},
        {"id": inst.0, "symbolId": "Moon"},
    ]});
    let writer = "test.engine.writes.revise";
    let listed = put(&mut s, &tpl::returning(&manifest(writer, all), &edits.to_string()));
    assert_eq!((&listed["api"], &listed["writes"]), (&json!(3), &json!(["type", "image", "symbolInstance"])));
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    assert_eq!(run(&mut s, "plugin.run", p(writer))["ids"], json!([r.0, t.0, image.0, inst.0]));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let check = |d: &vectorcraft_doc::Document| {
        let NodeKind::Text(x) = &d.node(t).unwrap().kind else { panic!("type") };
        assert_eq!(x.plain_text(), "Bye now");
        let NodeKind::Image(im) = &d.node(image).unwrap().kind else { panic!("image") };
        assert_eq!((im.xf, d.node(image).unwrap().opacity), (Affine::new([2.0, 0.0, 0.0, 2.0, 50.0, 60.0]), 0.25));
        assert!(
            matches!(&d.node(inst).unwrap().kind, NodeKind::SymbolInstance { symbol, xf } if symbol == "Moon" && *xf == Affine::translate((200.0, 20.0)))
        );
    };
    let after = s.doc().unwrap().doc.clone();
    check(&after);
    assert!(matches!(&after.node(t).unwrap().kind, NodeKind::Text(x) if x.cached_bounds.is_some()), "the type is laid out again");
    assert_eq!(s.doc().unwrap().selection.objects, [r, t, image, inst]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.layers, before.layers);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.doc().unwrap().doc.layers, after.layers);
    check(&vectorcraft_format::load(&vectorcraft_format::save(&after, false)).unwrap());
    // An echo changes nothing and records no undo step.
    let echo = "test.engine.writes.echo";
    put(&mut s, &tpl::module(&manifest(echo, all), tpl::ECHO, "", 1));
    let (doc, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    run(&mut s, "plugin.run", p(echo));
    assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&doc, undo), "an echo records no undo step");
    // Refused writes leave the document and the history as they were, also when a valid change
    // comes before the refused one.
    let bad = "test.engine.writes.bad";
    let retyped = json!({"id": t.0, "text": {"runs": [{"text": "Hello again", "style": style}]}});
    for (writes, output, says) in [
        (
            all,
            json!({"objects": [{"id": r.0}, retyped, {"id": image.0}, {"id": inst.0, "symbolId": "Nowhere"}]}),
            format!("objects[3] (id {}).symbolId: 'Nowhere' is not a symbol in this document", inst.0),
        ),
        (
            all,
            json!({"objects": [{"id": r.0}, {"id": t.0}, {"id": image.0, "opacity": 1.5}, {"id": inst.0}]}),
            format!("objects[2] (id {}).opacity: must be a number from 0 to 1", image.0),
        ),
        ("", edits.clone(), format!("objects[1] (id {}): read-only field 'text.kind' changed", t.0)),
    ] {
        put(&mut s, &tpl::returning(&manifest(bad, writes), &output.to_string()));
        let (doc, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let e = s.execute("plugin.run", &p(bad)).unwrap_err().to_string();
        assert!(e.contains(&says), "{says}: {e}");
        assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&doc, undo), "{output}");
    }
}

/// A plug-in command, of a filter or of a live effect, whose manifest lists `context` is given it
/// too, with nothing selected.
#[test]
fn a_plugin_command_reads_the_document_context_without_a_selection() {
    let mut s = session();
    let made = json!({"objects": [{"path": triangle(), "name": "Saw layers"}]}).to_string();
    for (id, kind, permissions) in [
        ("test.engine.context.command", "filter", r#"["doc.read","doc.write"]"#),
        ("test.engine.context.effectcommand", "effect", r#"["doc.read","doc.write","effect.render"]"#),
    ] {
        let manifest = format!(
            r#"{{"id":"{id}","name":"Test {id}","kind":"{kind}","api":3,"permissions":{permissions},"context":["layers"],"commands":[{{"id":"look","label":"Look"}}]}}"#
        );
        let src = tpl::when_given_else(&manifest, tpl::Given::Params, r#""layers":["#, &made, r#"{"objects":[]}"#);
        let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
        let grant: Vec<Value> = serde_json::from_str(permissions).unwrap();
        run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": grant, "replace": true}));
        run(&mut s, "select.none", json!({}));
        let ids = run(&mut s, &format!("plugin.{id}.look"), json!({}))["ids"].clone();
        assert_eq!(ids.as_array().map(Vec::len), Some(1), "{kind}: {ids}");
        assert_eq!(node(&s, NodeId(ids[0].as_u64().unwrap())).name.as_deref(), Some("Saw layers"), "{kind}");
    }
}

/// A filter that writes type, run while typing is in progress: the plug-in is given the typed
/// text, so an echo keeps it, also where the typing's edit is not in the document yet. An output
/// that is refused leaves the document and the history as they were and the typing in progress;
/// typing not in the document yet is kept as its own step before the plug-in is given its input.
#[test]
fn a_filter_that_writes_type_is_given_the_typing_in_progress() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let manifest = |id: &str| {
        format!(
            r#"{{"id":"{id}","name":"Retype","kind":"filter","api":3,"permissions":["doc.read","doc.write"],"inputs":["type"],"writes":["type"]}}"#
        )
    };
    let put = |s: &mut Session, src: &str| {
        let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
        run(s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"], "replace": true}))
    };
    let plain = |s: &Session, t: NodeId| match &node(s, t).kind {
        NodeKind::Text(x) => x.plain_text(),
        _ => panic!("type"),
    };
    let labels = |s: &Session| s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>();
    let typing = |applied: bool| {
        let mut s = session();
        let v = ViewInfo::default();
        let t = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 100, "text": "A", "size": 20}))["id"].as_u64().unwrap());
        s.select_tool("type", v).unwrap();
        let b = s.doc().unwrap().doc.bounds_of(&[t], false).unwrap();
        for k in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(k, b.x1 - 1.0, b.center().y), v).unwrap();
        }
        s.tool_text("B", v).unwrap();
        if !applied {
            super::unapply_typing(&mut s);
        }
        assert_eq!(plain(&s, t), if applied { "AB" } else { "A" });
        (s, t)
    };
    let bang = "test.engine.writes.typing.bang";
    let bad = "test.engine.writes.typing.bad";
    for applied in [false, true] {
        // The plug-in adds "!" to the text it is given: "AB" or, given only "A", "A".
        let (mut s, t) = typing(applied);
        let style = match &node(&s, t).kind {
            NodeKind::Text(x) => serde_json::to_value(&x.runs[0].style).unwrap(),
            _ => panic!("type"),
        };
        let retyped = |text: &str| json!({"objects": [{"id": t.0, "text": {"runs": [{"text": text, "style": style}]}}]}).to_string();
        put(&mut s, &tpl::when_given_else(&manifest(bang), tpl::Given::Input, r#""AB""#, &retyped("AB!"), &retyped("A!")));
        run(&mut s, "plugin.run", json!({"id": bang, "ids": [t.0]}));
        assert_eq!(plain(&s, t), "AB!", "applied {applied}: the plug-in is given the typed text");
        let steps = labels(&s);
        assert_eq!(steps[steps.len() - 2..], ["Typing", "Retype"], "applied {applied}");

        let (mut s, t) = typing(applied);
        put(&mut s, &tpl::returning(&manifest(bad), &json!({"objects": [{"id": t.0, "transform": [0, 0, 0, 0, 0, 0]}]}).to_string()));
        let undo = labels(&s);
        let e = s.execute("plugin.run", &json!({"id": bad, "ids": [t.0]})).unwrap_err().to_string();
        assert!(e.contains("transform: flattens the object to a line or a point"), "{e}");
        assert_eq!(plain(&s, t), "AB", "applied {applied}");
        if applied {
            assert_eq!(labels(&s), undo, "the refused output leaves the history as it was");
            assert!(s.in_interaction(), "and the typing in progress");
        } else {
            assert_eq!(labels(&s)[undo.len()..], ["Typing"], "only the typing is kept");
        }
    }
}

/// A run past its memory budget fails before the plug-in starts, with the document and undo
/// history as they were: a read-only object whose other fields don't fit, a path and a compound
/// path that don't fit, and parameters past the input's half of the cap, with objects selected or
/// with none. The module has one page of memory, the most it may have, so a run that started would
/// report that the plug-in ran out of memory instead.
#[test]
fn a_run_past_the_memory_budget_fails_before_the_plugin_starts() {
    use craft_geom::FillRule;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, NodeKind};
    use vectorcraft_plugins::{Limits, Plugin, registry};
    let id = "test.engine.inputs.budget";
    let params: Vec<String> = (0..9).map(|i| format!(r#""p{i}":{{"type":"string","maxLength":4096}}"#)).collect();
    let manifest = format!(
        r#"{{"id":"{id}","name":"Budget","kind":"filter","api":2,"permissions":["doc.read","doc.write"],"inputs":["type"],"params":{{{}}}}}"#,
        params.join(",")
    );
    let module = wat::parse_str(tpl::module(&manifest, "unreachable", "", 1)).unwrap();
    // One page of memory: the input and the parameters share 32 KiB. The module lists permissions,
    // so its grant is recorded first.
    let plugin = Plugin::load(&module, Limits { max_memory_bytes: 1 << 16, ..Limits::default() }).unwrap();
    registry::grant(vectorcraft_plugins::permissions::GrantToken::after_engine_approval(vectorcraft_plugins::permissions::Grant {
        id: id.into(),
        hash: plugin.hash().to_string(),
        permissions: plugin.manifest().permissions(),
    }));
    registry::install(plugin).unwrap();
    let mut s = session();
    let small = rect(&mut s, 10.0, "#ff0000");
    let long = rect(&mut s, 30.0, "#00ff00");
    let t = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 80, "text": "Hi"}))["id"].as_u64().unwrap());
    let mut compound = NodeId(0);
    s.edit("Set up", |d, _| {
        d.node_mut(t).unwrap().name = Some("n".repeat(40_000));
        let points: Vec<Point> = (0..4_000).map(|i| Point::new(f64::from(i), 0.0)).collect();
        let outline = PathData::single(SubPath::polyline(&points, false));
        if let NodeKind::Path { path, .. } = &mut d.node_mut(long).unwrap().kind {
            *path = outline.clone();
        }
        let member = Node::path(d.alloc_id(), outline, Appearance::default());
        let n = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(member)], rule: FillRule::NonZero });
        let layer = d.layers[0].id;
        compound = d.insert(Some(layer), usize::MAX, n).unwrap();
        Ok(())
    })
    .unwrap();
    let padding: Value = (0..9).map(|i| (format!("p{i}"), json!("x".repeat(4096)))).collect::<serde_json::Map<_, _>>().into();
    let too_large = "memory budget (the selection is too large to hand over)";
    let named = format!("memory budget (object {} needs", t.0);
    let with_padding = |ids: Vec<u64>| {
        let mut p = padding.clone();
        p["id"] = json!(id);
        p["ids"] = json!(ids);
        p
    };
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    for (p, says) in [
        (json!({"id": id, "ids": [t.0]}), named.as_str()),
        (json!({"id": id, "ids": [long.0]}), too_large),
        (json!({"id": id, "ids": [compound.0]}), too_large),
        (with_padding(vec![small.0]), too_large),
        (with_padding(vec![]), too_large),
    ] {
        let e = s.execute("plugin.run", &p).unwrap_err().to_string();
        assert!(e.contains(says), "{says}: {e}");
        assert_eq!((s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len()), before, "{says}");
    }
    assert!(registry::remove(id) && registry::revoke(id));
}

/// The app runs a heavy filter away from the session ([`cmd::plugin::FilterRun`]) and hands its
/// output in: `plugin.run` with the same params applies it, as one undo step, without running the
/// plug-in again. Only once, and only for the same run: objects that changed since, or the plug-in
/// installed again, run the plug-in instead.
#[test]
fn a_filter_run_made_elsewhere_is_applied_by_plugin_run() {
    use cmd::plugin::FilterRun;
    let mut s = session();
    let id = "test.engine.handin";
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&heavy(id, 1)), "allowHeavy": true}));
    let p = json!({"id": id, "ids": []});
    let named = |s: &Session, ids: &Value| s.doc().unwrap().doc.node(NodeId(ids[0].as_u64().unwrap())).unwrap().name.clone();
    // What it computed, as the app hands it in; here marked, so the test sees which output applied.
    let r = FilterRun::prepare(&s, &p).unwrap();
    assert!(r.current(&s));
    let output = String::from_utf8(r.run().unwrap()).unwrap().replace("Plug-in", "Handed in");
    r.hand_in(&mut s, output.clone().into_bytes());
    let undo = s.doc().unwrap().history.undo.len();
    let made = run(&mut s, "plugin.run", p.clone())["ids"].clone();
    assert_eq!(named(&s, &made).as_deref(), Some("Handed in"));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    // Once only: the next run runs the plug-in.
    let made = run(&mut s, "plugin.run", p.clone())["ids"].clone();
    assert_eq!(named(&s, &made).as_deref(), Some("Plug-in"));
    // Made for objects that changed since, it isn't theirs.
    let obj = rect(&mut s, 10.0, "#ff0000");
    let on = json!({"id": id, "ids": [obj.0]});
    let stale = FilterRun::prepare(&s, &on).unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [obj.0], "color": "#00ff00"}));
    assert!(!stale.current(&s), "the document changed");
    stale.hand_in(&mut s, output.clone().into_bytes());
    let made = run(&mut s, "plugin.run", on)["ids"].clone();
    assert_eq!(named(&s, &made).as_deref(), Some("Plug-in"), "made for objects that changed since");
    // A plug-in installed again is another one.
    let again = FilterRun::prepare(&s, &p).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&heavy(id, 1)), "allowHeavy": true}));
    assert!(!again.current(&s));
    again.hand_in(&mut s, output.into_bytes());
    let made = run(&mut s, "plugin.run", p)["ids"].clone();
    assert_eq!(named(&s, &made).as_deref(), Some("Plug-in"), "made by the plug-in installed before");
}

/// A heavy filter run away from the session reads what it keeps with the document
/// (`_context.documentData`) and hands its `documentData` back with its output: `plugin.run`
/// applies both as one undo step.
#[test]
fn a_filter_run_made_elsewhere_keeps_its_document_data() {
    use cmd::plugin::FilterRun;
    let mut s = session();
    let id = "test.engine.handindata";
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"filter","budget":"heavy"}}"#);
    let install = |s: &mut Session, src: String| {
        let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
        run(s, "plugin.install", json!({"dataBase64": data, "allowHeavy": true, "replace": true}));
    };
    // It first keeps the pens it found with the document.
    install(&mut s, tpl::returning(&manifest, &json!({"objects": [], "documentData": {"pens": 2}}).to_string()));
    run(&mut s, "plugin.run", json!({"id": id, "ids": []}));
    // Given those pens, it adds one, in the background; the output handed in is marked, so the
    // test sees it is the one that applied.
    let next = json!({"objects": [{"path": triangle(), "name": "Pen 3"}], "documentData": {"pens": 3}}).to_string();
    install(&mut s, tpl::when_given(&manifest, tpl::Given::Params, r#""documentData":{"pens":2}"#, &next));
    let p = json!({"id": id, "ids": []});
    let r = FilterRun::prepare(&s, &p).unwrap();
    let output = String::from_utf8(r.run().unwrap()).unwrap().replace("Pen 3", "Handed in");
    r.hand_in(&mut s, output.into_bytes());
    let undo = s.doc().unwrap().history.undo.len();
    let made = run(&mut s, "plugin.run", p)["ids"].clone();
    let st = s.doc().unwrap();
    assert_eq!(st.doc.node(NodeId(made[0].as_u64().unwrap())).unwrap().name.as_deref(), Some("Handed in"));
    assert_eq!(st.doc.plugin_data(id), Some(&json!({"pens": 3})));
    assert_eq!(st.history.undo.len(), undo + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.plugin_data(id), Some(&json!({"pens": 2})), "undone with its objects");
}

/// A run that waits for its document to be laid out in the fonts ([`cmd::plugin::WaitingRun`]) can
/// start after that, on the document as it then is. Any other change ends the wait.
#[test]
fn a_waiting_filter_run_ends_with_any_change_but_a_new_layout() {
    use cmd::plugin::{Ready, WaitingRun};
    /// What a change is called, and what makes it.
    type Change = (&'static str, fn(&mut Session));
    const ID: &str = "test.engine.waiting";
    fn install_filter(s: &mut Session) {
        install_wat(s, &tpl::returning(&tpl::manifest(ID, "filter", "{}"), r#"{"objects":[]}"#));
    }
    let mut s = session();
    install_filter(&mut s);
    let a = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "text.create", json!({"x": 10, "y": 80, "text": "Type"}));
    let p = json!({"id": ID});
    let changes: [Change; _] = [
        ("an edit", |s| {
            run(s, "paint.setFill", json!({"color": "#00ff00"}));
        }),
        ("another selection", |s| {
            run(s, "select.none", json!({}));
        }),
        ("another document in front", |s| {
            run(s, "file.new", json!({"width": 400, "height": 200}));
        }),
        ("the plug-in installed again", install_filter),
    ];
    for (change, make) in changes {
        s.set_active(0);
        run(&mut s, "select.set", json!({"ids": [a.0]}));
        let mut waiting = WaitingRun::new(&s, p.clone()).unwrap();
        let st = s.doc().unwrap();
        let revision = st.revision;
        st.doc.type_measured.set(u64::MAX);
        s.poll_fonts();
        assert!(s.doc().unwrap().revision > revision, "{change}: the type was not laid out again before it");
        assert!(waiting.current(&s), "{change}: laying type out again ended the wait");
        assert_eq!(waiting.prepare(&mut s).unwrap(), Ready::Now, "{change}");
        assert!(waiting.run().current(&s), "{change}: the run needs the new layout");
        make(&mut s);
        assert!(!waiting.current(&s), "{change}");
        assert_eq!(waiting.prepare(&mut s).unwrap(), Ready::Never, "{change}");
    }
}

/// A plug-in of API level 2 that uses the host imports lists `progress`, which the user grants like
/// any permission; a filter run made elsewhere then reports its progress, as a share, to the
/// progress the caller shows, and sees the caller's Cancel.
#[test]
fn a_level_2_filter_installs_with_progress_granted_and_reports_to_the_caller() {
    use crate::cmd::fileio::progress::{self, Progress};
    use crate::cmd::plugin::FilterRun;
    let mut s = session();
    let id = "test.engine.level2";
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read","doc.write","progress"]}}"#);
    let wasm = wat::parse_str(tpl::cooperating(&manifest, 1000, r#"{"objects":[]}"#, r#"{"objects":[]}"#)).unwrap();
    let data = vectorcraft_format::base64_encode(&wasm);
    let inspected = run(&mut s, "plugin.inspect", json!({"dataBase64": data}));
    assert_eq!((&inspected["needsApproval"], &inspected["permissions"]), (&json!(true), &json!(["doc.read", "doc.write", "progress"])));
    let e = s.execute("plugin.install", &json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap_err().to_string();
    assert!(e.contains("asks for the permissions doc.read, doc.write, progress"), "{e}");
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write", "progress"]}));
    let shown = Progress::new();
    let r = FilterRun::prepare(&s, &json!({"id": id})).unwrap();
    assert!(progress::scope(&shown, || r.run()).is_ok());
    assert_eq!((shown.counts(), shown.counts_share()), ((999, 1000), true));
    // Cancelled, it stops on its first step, and what it returns then is discarded.
    shown.cancel();
    let cancelled = progress::scope(&shown, || r.run());
    assert!(matches!(cancelled, Err(EngineError::Cancelled)), "{cancelled:?}");
    assert_eq!(shown.counts(), (0, 1000));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// In a session that wasn't started to accept them, `grant` and `allowHeavy` are refused whichever
/// way the command runs, a batch included, until an approval covers the module, its id, SHA-256 and
/// permissions. An approval is spent by the first install, whatever it does. A hash already approved
/// still installs.
#[test]
fn a_request_cannot_grant_what_only_a_person_approves() {
    let mut s = strict_session();
    let id = "test.engine.approval";
    let wasm = asking(id, r#"["doc.read"]"#, &json!({"objects": []}));
    let data = vectorcraft_format::base64_encode(&wasm);
    let refused = "take effect only in a session started with --allow-plugin-grants";
    let e = s.execute("plugin.install", &json!({"dataBase64": data, "grant": ["doc.read"]})).unwrap_err().to_string();
    assert!(e.contains(refused), "{e}");
    let e = s.execute("plugin.install", &json!({"dataBase64": data})).unwrap_err().to_string();
    assert!(e.contains("approve them in the desktop app") && e.contains("--allow-plugin-grants"), "{e}");
    let batch = json!({"commands": [{"command": "plugin.install", "params": {"dataBase64": data, "grant": ["doc.read"]}}]});
    let e = s.execute("command.batch", &batch).unwrap_err().to_string();
    assert!(e.contains(refused), "a batch can't grant: {e}");
    assert!(vectorcraft_plugins::registry::get(id).is_none());

    // Approved for other bytes, for another id or for other permissions: refused, and spent.
    let other = asking(id, r#"["doc.read"]"#, &json!({"objects": [{"name": "x"}]}));
    for wrong in [
        approval(id, &other, &["doc.read"], false),
        approval("test.engine.approval.other", &wasm, &["doc.read"], false),
        approval(id, &wasm, &["doc.read", "state"], false),
    ] {
        s.approve_plugin_install(wrong);
        let e = s.execute("plugin.install", &json!({"dataBase64": data, "grant": ["doc.read"]})).unwrap_err().to_string();
        assert!(e.contains(refused), "{e}");
    }
    assert!(vectorcraft_plugins::registry::get(id).is_none());

    // The approval for this module installs it once.
    s.approve_plugin_install(approval(id, &wasm, &["doc.read"], false));
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    assert_eq!(vectorcraft_plugins::registry::granted(id).map(|g| g.hash), Some(vectorcraft_plugins::permissions::sha256_hex(&wasm)));
    let e = s.execute("plugin.install", &json!({"dataBase64": data, "grant": ["doc.read"]})).unwrap_err().to_string();
    assert!(e.contains(refused), "the approval was spent: {e}");
    // A hash already approved installs without one.
    run(&mut s, "plugin.install", json!({"dataBase64": data}));
    run(&mut s, "plugin.remove", json!({"id": id}));

    // A refused install spends the approval too.
    s.approve_plugin_install(approval(id, &wasm, &["doc.read"], false));
    let e = s.execute("plugin.install", &json!({"dataBase64": data, "grant": ["doc.read"], "hash": "0"})).unwrap_err().to_string();
    assert!(e.contains("SHA-256"), "{e}");
    let e = s.execute("plugin.install", &json!({"dataBase64": data, "grant": ["doc.read"]})).unwrap_err().to_string();
    assert!(e.contains(refused), "{e}");
    // So does one refused for its params.
    s.approve_plugin_install(approval(id, &wasm, &["doc.read"], false));
    s.execute("plugin.install", &json!({"dataBase64": data, "grant": "doc.read"})).unwrap_err();
    let e = s.execute("plugin.install", &json!({"dataBase64": data, "grant": ["doc.read"]})).unwrap_err().to_string();
    assert!(e.contains(refused), "{e}");

    // The heavy budget needs its own agreement.
    let heavy_id = "test.engine.approval.heavy";
    let heavy_wasm = heavy(heavy_id, 1);
    let heavy_data = vectorcraft_format::base64_encode(&heavy_wasm);
    let e = s.execute("plugin.install", &json!({"dataBase64": heavy_data, "allowHeavy": true})).unwrap_err().to_string();
    assert!(e.contains(refused), "{e}");
    // Without a `permissions` list it has the ones its kind implies.
    let inspected = run(&mut s, "plugin.inspect", json!({"dataBase64": heavy_data}));
    let implied: Vec<&str> = inspected["permissions"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    s.approve_plugin_install(approval(heavy_id, &heavy_wasm, &implied, false));
    let e = s.execute("plugin.install", &json!({"dataBase64": heavy_data, "allowHeavy": true})).unwrap_err().to_string();
    assert!(e.contains(refused), "an approval without the heavy budget doesn't cover it: {e}");
    let e = s.execute("plugin.install", &json!({"dataBase64": heavy_data})).unwrap_err().to_string();
    assert!(e.contains("approve it in the desktop app"), "{e}");
    s.approve_plugin_install(approval(heavy_id, &heavy_wasm, &implied, true));
    run(&mut s, "plugin.install", json!({"dataBase64": heavy_data, "allowHeavy": true}));
    run(&mut s, "plugin.remove", json!({"id": heavy_id}));

    // A session started to accept them takes them from requests.
    s.allow_plugin_grants_from_requests();
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ["doc.read"]}));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A filter run the caller cancels (MCP's `notifications/cancelled`, the app's Cancel) stops between
/// two slices of its budget and changes nothing.
#[test]
fn a_cancelled_filter_run_changes_nothing() {
    let mut s = session();
    let id = "test.engine.cancelled";
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&heavy(id, 1 << 40)), "allowHeavy": true}));
    let before = s.doc().unwrap().doc.clone();
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let r = vectorcraft_doc::cancel::scope(&token, None, || s.execute("plugin.run", &json!({"id": id})));
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Preferences › Plug-ins & Scratch Disks › Plug-in Instruction Budget: with Normal a light filter
/// runs out of instructions and changes nothing; with Large the same installed filter finishes, as
/// one undo step, without being installed again. The time budget, Cancel and a heavy filter's
/// larger budget stay as they are, and setting Normal again applies to the next run.
#[test]
fn the_plugin_instruction_budget_preference_sets_a_filter_run_s_instructions() {
    use cmd::plugin::FilterRun;
    let mut s = session();
    let id = "test.engine.largebudget";
    let output = json!({"objects": [{"path": triangle(), "name": "Plug-in"}]}).to_string();
    // More steps than a light budget pays for, fewer than 5 times it.
    install_wat(&mut s, &tpl::spinning(&tpl::manifest(id, "filter", "{}"), 20_000_000, &output));
    let p = json!({"id": id, "ids": []});
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let e = s.execute("plugin.run", &p).unwrap_err().to_string();
    assert!(e.contains("instruction budget"), "{e}");
    assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&before, undo));

    run(&mut s, "prefs.set", json!({"key": "pluginInstructionBudget", "value": "large"}));
    let light = vectorcraft_plugins::Limits::default();
    let large = FilterRun::prepare(&s, &p).unwrap().limits().clone();
    assert_eq!(large, vectorcraft_plugins::Limits { fuel_base: vectorcraft_plugins::LARGE_FUEL, ..light.clone() });
    assert_eq!((large.fuel_per_byte, large.wall_time_ms), (light.fuel_per_byte, light.wall_time_ms));
    // Cancel still stops it, and it changes nothing.
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let r = vectorcraft_doc::cancel::scope(&token, None, || s.execute("plugin.run", &p));
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&before, undo));
    let made = run(&mut s, "plugin.run", p.clone())["ids"].clone();
    assert_eq!(made.as_array().map(Vec::len), Some(1));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);

    // A heavy filter keeps its larger budget with either choice.
    let heavy_id = "test.engine.largebudget.heavy";
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&heavy(heavy_id, 1)), "allowHeavy": true}));
    let hp = json!({"id": heavy_id, "ids": []});
    for budget in ["large", "normal"] {
        run(&mut s, "prefs.set", json!({"key": "pluginInstructionBudget", "value": budget}));
        let limits = FilterRun::prepare(&s, &hp).unwrap().limits().clone();
        let heavy_limits = (vectorcraft_plugins::HEAVY_FUEL, vectorcraft_plugins::HEAVY_WALL_TIME_MS);
        assert_eq!((limits.fuel_base, limits.wall_time_ms), heavy_limits, "{budget}");
    }

    // Normal again: the next run runs out of instructions.
    let undo = s.doc().unwrap().history.undo.len();
    let e = s.execute("plugin.run", &p).unwrap_err().to_string();
    assert!(e.contains("instruction budget"), "{e}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    run(&mut s, "plugin.remove", json!({"id": id}));
    run(&mut s, "plugin.remove", json!({"id": heavy_id}));
}

/// The manifest of a filter `id` named "Cmd Test" of `kind` with `commands` (a JSON list).
fn with_commands(id: &str, kind: &str, commands: &str) -> String {
    format!(r#"{{"id":"{id}","name":"Cmd Test","version":"1","kind":"{kind}","commands":{commands}}}"#)
}

/// Two commands: Grow, with a parameter, and Tidy, whose `menu` names another menu.
const GROW_AND_TIDY: &str = r#"[{"id":"grow","label":"Grow","params":{"by":{"type":"number","min":0,"max":10,"default":2}}},
    {"id":"tidy","label":"Tidy","menu":"File"}]"#;

/// A plug-in that adds a triangle when it runs as its command `grow` (`_context.command`) and
/// returns its input unchanged otherwise.
fn grower(id: &str) -> String {
    let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[5,0]},{"p":[5,5]}]}]}}]}"#;
    tpl::when_given(&with_commands(id, "filter", GROW_AND_TIDY), tpl::Given::Params, r#""command":"grow""#, triangle)
}

/// The command listing's entry for `id`.
fn listed(s: &Session, id: &str) -> Option<crate::cmd::CommandInfo> {
    s.commands().into_iter().find(|c| c.id == id)
}

fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, |c| c.len())).sum()
}

/// A plug-in's commands are commands of their own while it is installed: listed under Object ›
/// Plug-ins › its name whatever menu the manifest names, run with their checked parameters and
/// `_context.command` as one undo step named after them, and gone once it is removed or replaced
/// by a module without them.
#[test]
fn plugin_commands_are_registered_run_and_removed() {
    let mut s = session();
    let id = "test.engine.cmds";
    let (grow, tidy) = ("plugin.test.engine.cmds.grow", "plugin.test.engine.cmds.tidy");
    let info = install_wat(&mut s, &grower(id));
    assert_eq!(info["commands"][0]["command"], grow);
    assert_eq!(info["commands"][1]["label"], "Tidy");
    for (cmd, label) in [(grow, "Grow"), (tidy, "Tidy")] {
        let c = listed(&s, cmd).unwrap_or_else(|| panic!("{cmd} is listed"));
        assert_eq!((c.label, c.menu.as_slice()), (label, &["Object", "Plug-ins", "Cmd Test"][..]), "{cmd}");
        assert!(c.enabled, "{cmd}");
    }
    assert!(crate::cmd::find_command(grow).is_some());

    run(&mut s, "select.none", json!({}));
    let (before, undo) = (objects(&s), s.doc().unwrap().history.undo.len());
    let r = run(&mut s, grow, json!({"by": 3}));
    assert_eq!((r["plugin"].as_str(), r["command"].as_str()), (Some(id), Some("grow")));
    assert_eq!(objects(&s), before + 1, "the command added its triangle");
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.history.undo.last().unwrap().label.as_str()), (undo + 1, "Grow"));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(objects(&s), before);
    // Its parameters are checked before it runs.
    let e = s.execute(grow, &json!({"by": "lots"})).unwrap_err();
    assert!(matches!(&e, EngineError::BadParams { cmd, .. } if cmd == grow), "{e}");
    assert_eq!(objects(&s), before);
    // Another command of the same plug-in is told apart by its id.
    run(&mut s, tidy, json!({}));
    assert_eq!(objects(&s), before, "tidy returns its input unchanged");

    // Replaced by a module without commands, its commands are gone; installed again, back.
    install_wat(&mut s, &tpl::module(&tpl::manifest(id, "filter", "{}"), tpl::ECHO, "", 1));
    assert!(listed(&s, grow).is_none() && crate::cmd::find_command(grow).is_none());
    install_wat(&mut s, &grower(id));
    assert!(listed(&s, grow).is_some() && crate::cmd::find_command(grow).is_some());
    run(&mut s, "plugin.remove", json!({"id": id}));
    assert!(listed(&s, grow).is_none() && listed(&s, tidy).is_none());
    assert!(crate::cmd::find_command(grow).is_none() && crate::cmd::find_command(tidy).is_none());
    assert!(s.execute(grow, &json!({})).is_err(), "removed, it no longer runs");
}

/// At API level 2 a command's `menu` lists it in that menu with its plug-in's name after its
/// label, and `plugin.list` gives its `menu` with `after` escaped. A command whose label reads like
/// a built-in command of that menu, or like a command a plug-in with a lower id places there,
/// stays in its plug-in's submenu, and `plugin.list` marks it `placed: false`. Replaced by a module
/// whose command has no `menu`, a command is back in its submenu.
#[test]
fn placed_plugin_commands_are_listed_in_their_menu() {
    let mut s = session();
    let placing = |id: &str, name: &str, commands: &str| {
        let manifest = format!(r#"{{"id":"{id}","name":"{name}","api":2,"version":"1","kind":"filter","commands":{commands}}}"#);
        tpl::returning(&manifest, r#"{"objects":[]}"#)
    };
    let (ant, bee, cat) = ("test.engine.place.ant", "test.engine.place.bee", "test.engine.place.cat");
    let low = |id: &str| crate::cmd::plugin::command_id(id, "low");
    let menu_of = |s: &Session, command: &str| listed(s, command).map(|c| c.menu.iter().map(|m| m.to_string()).collect::<Vec<_>>());
    let in_select = json!([{"id": "low", "label": "Low Area", "menu": {"path": ["Select"], "after": "\u{202E}Inverse"}}]).to_string();
    let in_select = in_select.as_str();

    let info = install_wat(&mut s, &placing(ant, "Tidy", in_select));
    let menu = &info["commands"][0]["menu"];
    assert_eq!(menu["path"], json!(["Select"]));
    assert!(menu["after"].as_str().is_some_and(|a| a.ends_with("Inverse") && !a.contains('\u{202E}')), "escaped: {menu}");
    assert!(menu.get("placed").is_none(), "{menu}");
    let c = listed(&s, &low(ant)).expect("listed");
    assert_eq!((c.label, menu_of(&s, &low(ant))), ("Low Area (Tidy)", Some(vec!["Select".to_string()])));

    // Another plug-in of the same name placing the same label at the same spot stays in its submenu.
    let info = install_wat(&mut s, &placing(bee, "Tidy", in_select));
    assert_eq!(info["commands"][0]["menu"]["placed"], json!(false));
    assert_eq!(listed(&s, &low(bee)).map(|c| c.label), Some("Low Area"));
    assert_eq!(menu_of(&s, &low(bee)), Some(vec!["Object".into(), "Plug-ins".into(), "Tidy".into()]));
    assert_eq!(menu_of(&s, &low(ant)), Some(vec!["Select".to_string()]));

    // `Paste (in Place)` reads like Edit's Paste in Place; Keep is placed.
    let edit = r#"[{"id":"paste","label":"Paste","menu":{"path":["Edit"]}},{"id":"keep","label":"Keep","menu":{"path":["Edit"]}}]"#;
    let info = install_wat(&mut s, &placing(cat, "in Place", edit));
    assert_eq!(info["commands"][0]["menu"]["placed"], json!(false));
    assert!(info["commands"][1]["menu"].get("placed").is_none());
    let paste = crate::cmd::plugin::command_id(cat, "paste");
    assert_eq!(menu_of(&s, &paste), Some(vec!["Object".into(), "Plug-ins".into(), "in Place".into()]));
    assert_eq!(menu_of(&s, &crate::cmd::plugin::command_id(cat, "keep")), Some(vec!["Edit".to_string()]));
    // `Stop Global (Edit)` reads like the other label of Select's Start Global Edit.
    let dog = "test.engine.place.dog";
    let info = install_wat(&mut s, &placing(dog, "Edit", r#"[{"id":"stop","label":"Stop Global","menu":{"path":["Select"]}}]"#));
    assert_eq!(info["commands"][0]["menu"]["placed"], json!(false));
    run(&mut s, "plugin.remove", json!({"id": dog}));
    // Object's Show All has one label, so `Hide (All)` is placed beside it.
    let all = "test.engine.place.all";
    let info = install_wat(&mut s, &placing(all, "All", r#"[{"id":"hide","label":"Hide","menu":{"path":["Object"]}}]"#));
    assert!(info["commands"][0]["menu"].get("placed").is_none(), "{}", info["commands"][0]);
    assert_eq!(menu_of(&s, &crate::cmd::plugin::command_id(all, "hide")), Some(vec!["Object".to_string()]));
    run(&mut s, "plugin.remove", json!({"id": all}));
    // `Hide (Edges)` reads like the desktop app's View › Hide Edges, with or without the desktop app.
    let edges = "test.engine.place.edges";
    let info = install_wat(&mut s, &placing(edges, "Edges", r#"[{"id":"hide","label":"Hide","menu":{"path":["View"]}}]"#));
    assert_eq!(info["commands"][0]["menu"]["placed"], json!(false));
    run(&mut s, "plugin.remove", json!({"id": edges}));
    // Inspecting a plug-in that is not installed reports what installing it gives: of two commands
    // with one label at one spot, the second stays in its submenu.
    let twice = r#"[{"id":"a","label":"Low","menu":{"path":["Select"]}},{"id":"b","label":"Low","menu":{"path":["Select"]}}]"#;
    let data = vectorcraft_format::base64_encode(&wat::parse_str(placing("test.engine.place.eel", "Eel", twice)).unwrap());
    let inspected = run(&mut s, "plugin.inspect", json!({"dataBase64": data}));
    assert!(inspected["commands"][0]["menu"].get("placed").is_none(), "{inspected}");
    assert_eq!(inspected["commands"][1]["menu"]["placed"], json!(false), "{inspected}");

    // Replaced by a module whose command has no `menu`, Ant's command is back in its submenu and
    // Bee's takes the spot.
    install_wat(&mut s, &placing(ant, "Tidy", r#"[{"id":"low","label":"Low Area"}]"#));
    assert_eq!(menu_of(&s, &low(ant)), Some(vec!["Object".into(), "Plug-ins".into(), "Tidy".into()]));
    assert_eq!(menu_of(&s, &low(bee)), Some(vec!["Select".to_string()]));
    for id in [ant, bee, cat] {
        run(&mut s, "plugin.remove", json!({"id": id}));
    }
    assert!(listed(&s, &low(bee)).is_none());
}

/// `plugin.info`'s `manifest` gives each command's context menus in its `menu`, for a command
/// placed in another menu and for one listed only in context menus.
#[test]
fn plugin_info_gives_a_command_s_context_menus() {
    let mut s = session();
    let id = "test.engine.place.context";
    let commands = json!([
        {"id": "low", "label": "Low", "menu": {"path": ["Select"], "context": [{"menu": "canvas", "when": "selection"}]}},
        {"id": "tidy", "label": "Tidy", "menu": {"context": [{"menu": "layers", "when": "layerRow"}]}},
        {"id": "keep", "label": "Keep"}
    ]);
    let manifest = format!(r#"{{"id":"{id}","name":"Ctx","api":2,"version":"1","kind":"filter","commands":{commands}}}"#);
    install_wat(&mut s, &tpl::returning(&manifest, r#"{"objects":[]}"#));
    let info = run(&mut s, "plugin.info", json!({"id": id}));
    let shown = &info["manifest"]["commands"];
    assert_eq!(shown[0]["menu"], json!({"path": ["Select"], "context": [{"menu": "canvas", "when": "selection"}]}), "{info}");
    assert_eq!(shown[1]["menu"], json!({"context": [{"menu": "layers", "when": "layerRow"}]}), "{info}");
    assert!(shown[2].get("menu").is_none(), "{info}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A command run is journaled like any other, so an action records it with its parameters and
/// plays it back.
#[test]
fn actions_record_and_play_plugin_commands() {
    let mut s = session();
    let id = "test.engine.cmds.actions";
    let grow = crate::cmd::plugin::command_id(id, "grow");
    install_wat(&mut s, &grower(id));
    run(&mut s, "select.none", json!({}));
    let before = objects(&s);
    let start = s.journal.len();
    run(&mut s, &grow, json!({"by": 4}));
    let steps = s.journal_for_action(start);
    assert_eq!(steps, [(grow.clone(), json!({"by": 4}))]);
    run(&mut s, "edit.undo", json!({}));
    let commands: Vec<Value> = steps.iter().map(|(c, p)| json!({"command": c, "params": p})).collect();
    // The triangle a run adds is selected, and the next run would be given it: deselect between.
    let none = json!({"command": "select.none", "params": {}});
    run(&mut s, "command.batch", json!({"label": "Grow Twice", "commands": [commands[0].clone(), none, commands[0].clone()]}));
    assert_eq!(objects(&s), before + 2, "both steps ran");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// The `selected` of each object a run of filter `id` is given with params `p`.
fn picks_given(s: &Session, p: &Value) -> Vec<Value> {
    let r = cmd::plugin::FilterRun::prepare(s, p).unwrap();
    let v: Value = serde_json::from_slice(r.input()).unwrap();
    v["objects"].as_array().unwrap().iter().map(|o| o["selected"].clone()).collect()
}

/// A filter is given the anchors and segments picked with Direct Selection, however its objects
/// were chosen; handing the objects back is no edit, and the next run is given the same picks.
#[test]
fn a_filter_is_given_the_picked_anchors_and_segments() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0, "#ff0000"), rect(&mut s, 40.0, "#00ff00"));
    let id = "test.engine.picks";
    install_wat(&mut s, &tpl::module(&tpl::manifest(id, "filter", "{}"), tpl::ECHO, "", 1));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    assert_eq!(picks_given(&s, &json!({"id": id})), [Value::Null, Value::Null], "selected whole");
    run(&mut s, "select.anchors", json!({"id": a.0, "anchors": [[0, 1], [0, 2]]}));
    run(&mut s, "select.segments", json!({"id": b.0, "segments": [[0, 3]], "mode": "add"}));
    let picked = [json!({"anchors": [[0, 1], [0, 2]], "segments": []}), json!({"anchors": [], "segments": [[0, 3]]})];
    assert_eq!(picks_given(&s, &json!({"id": id})), picked);
    // Named by `ids`, as the app names them for a run it made in the background.
    assert_eq!(picks_given(&s, &json!({"id": id, "ids": [a.0, b.0]})), picked);
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    run(&mut s, "plugin.run", json!({"id": id}));
    assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&before, undo), "handed back as they were");
    assert_eq!(picks_given(&s, &json!({"id": id})), picked, "still picked");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A run made in the background no longer applies once the anchors or segments picked on its object
/// change: it was made for other input.
#[test]
fn a_run_made_elsewhere_applies_only_with_the_picks_it_was_given() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    let id = "test.engine.picks.background";
    install_wat(&mut s, &tpl::module(&tpl::manifest(id, "filter", "{}"), tpl::ECHO, "", 1));
    let on = json!({"id": id, "ids": [a.0]});
    let picked = json!({"id": a.0, "anchors": [[0, 1]]});
    let changes = [
        ("another anchor", "select.anchors", json!({"id": a.0, "anchors": [[0, 2]]})),
        ("one more anchor", "select.anchors", json!({"id": a.0, "anchors": [[0, 2]], "mode": "add"})),
        ("a segment", "select.segments", json!({"id": a.0, "segments": [[0, 0]]})),
        ("the whole object", "select.set", json!({"ids": [a.0]})),
        ("nothing", "select.none", json!({})),
    ];
    for (what, command, params) in changes {
        run(&mut s, "select.anchors", picked.clone());
        let made = cmd::plugin::FilterRun::prepare(&s, &on).unwrap();
        assert!(made.current(&s), "{what}: nothing changed yet");
        run(&mut s, command, params);
        assert!(!made.current(&s), "{what}");
    }
    // One given an object selected whole.
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let made = cmd::plugin::FilterRun::prepare(&s, &on).unwrap();
    assert!(made.current(&s));
    run(&mut s, "select.anchors", picked);
    assert!(!made.current(&s), "picked since");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A run that edits an object keeps what is picked on it while its path has the same anchors, and
/// selects it whole once it has others.
#[test]
fn a_run_keeps_the_picks_whose_anchors_it_kept() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "select.anchors", json!({"id": a.0, "anchors": [[0, 1]]}));
    let id = "test.engine.picks.kept";
    let answer = |s: &mut Session, object: Value| {
        install_wat(s, &tpl::returning(&tpl::manifest(id, "filter", "{}"), &json!({"objects": [object]}).to_string()));
        run(s, "plugin.run", json!({"id": id}));
        run(s, "plugin.remove", json!({"id": id}));
        s.doc().unwrap().selection.anchors.get(&a).cloned()
    };
    assert_eq!(answer(&mut s, json!({"id": a.0, "path": square_at(70.0)})), Some([(0, 1)].into()), "moved");
    assert_eq!(answer(&mut s, json!({"id": a.0, "path": triangle()})), None, "an anchor less");
    assert_eq!(s.doc().unwrap().selection.objects, [a]);
}

/// Picking a compound path's member with Direct Selection selects the member alone. A filter given
/// the compound path is given the pick with it, and leaves the member picked as it was.
#[test]
fn a_filter_given_a_compound_path_is_given_the_picks_on_its_members() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0, "#ff0000"), rect(&mut s, 40.0, "#ff0000"));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    let id = "test.engine.picks.compound";
    install_wat(&mut s, &tpl::module(&tpl::manifest(id, "filter", "{}"), tpl::ECHO, "", 1));
    let second = node(&s, compound).children().unwrap()[1].id;
    run(&mut s, "select.anchors", json!({"id": second.0, "anchors": [[0, 2]]}));
    let run_on = json!({"id": id, "ids": [compound.0]});
    assert_eq!(picks_given(&s, &run_on), [json!({"anchors": [[1, 2]], "segments": []})]);
    // A run made before another anchor of the member was picked does not apply with it.
    let made = cmd::plugin::FilterRun::prepare(&s, &run_on).unwrap();
    assert!(made.current(&s));
    run(&mut s, "select.anchors", json!({"id": second.0, "anchors": [[0, 1]]}));
    assert!(!made.current(&s));
    run(&mut s, "select.anchors", json!({"id": second.0, "anchors": [[0, 2]]}));
    let before = s.doc().unwrap().selection.clone();
    run(&mut s, "plugin.run", run_on.clone());
    assert_eq!(s.doc().unwrap().selection, before);
    // Selected itself, it stays selected whole.
    run(&mut s, "select.set", json!({"ids": [compound.0]}));
    run(&mut s, "plugin.run", run_on);
    assert_eq!(s.doc().unwrap().selection.objects, [compound]);
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// An action that picks anchors and runs a filter gives the filter the same picks when it plays.
#[test]
fn an_action_plays_a_filter_with_the_picks_it_was_recorded_with() {
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    let id = "test.engine.picks.actions";
    let named = json!({"objects": [{"id": a.0, "name": "Picked"}]}).to_string();
    let needle = r#""selected":{"anchors":[[0,2]],"segments":[]}"#;
    install_wat(&mut s, &tpl::when_given(&tpl::manifest(id, "filter", "{}"), tpl::Given::Input, needle, &named));
    let start = s.journal.len();
    run(&mut s, "select.anchors", json!({"id": a.0, "anchors": [[0, 2]]}));
    run(&mut s, "plugin.run", json!({"id": id}));
    assert_eq!(node(&s, a).name.as_deref(), Some("Picked"));
    let steps = s.journal_for_action(start);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.none", json!({}));
    assert_eq!(node(&s, a).name, None);
    for (command, params) in &steps {
        s.replay(command, params).unwrap();
    }
    assert_eq!(node(&s, a).name.as_deref(), Some("Picked"), "{steps:?}");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A command that traps leaves the document and its history as they were, and the error names
/// the plug-in and the command.
#[test]
fn a_failing_plugin_command_changes_nothing_and_names_itself() {
    let mut s = session();
    rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "select.all", json!({}));
    let id = "test.engine.cmds.trap";
    install_wat(&mut s, &tpl::module(&with_commands(id, "filter", r#"[{"id":"boom","label":"Boom"}]"#), "unreachable", "", 1));
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let e = s.execute(&crate::cmd::plugin::command_id(id, "boom"), &json!({})).unwrap_err().to_string();
    assert!(e.contains("“Cmd Test” › Boom: ") && e.contains("trapped"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A command that runs out of its instruction budget leaves the document and its history as they
/// were, and the error names the plug-in and the command.
#[test]
fn a_plugin_command_out_of_budget_changes_nothing_and_names_itself() {
    let mut s = session();
    rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "select.all", json!({}));
    let id = "test.engine.cmds.spin";
    let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[5,0]},{"p":[5,5]}]}]}}]}"#;
    // More steps than a light budget pays for (as the plug-in crate's budget test counts them).
    install_wat(&mut s, &tpl::spinning(&with_commands(id, "filter", r#"[{"id":"spin","label":"Spin"}]"#), 100_000_000, triangle));
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let e = s.execute(&crate::cmd::plugin::command_id(id, "spin"), &json!({})).unwrap_err().to_string();
    assert!(e.contains("“Cmd Test” › Spin: ") && e.contains("instruction budget"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// An `ids` that is not a list, or that holds an entry that is not an object id, is an error naming
/// `ids` for a plug-in command and for `plugin.run`, and is never read as the selection; so is a
/// null. Left out, `ids` is the selection.
#[test]
fn a_malformed_ids_is_refused_not_read_as_the_selection() {
    let mut s = session();
    let id = "test.engine.cmds.ids";
    let grow = crate::cmd::plugin::command_id(id, "grow");
    install_wat(&mut s, &grower(id));
    rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "select.all", json!({}));
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let cases = [
        (grow.as_str(), json!(5)),
        (grow.as_str(), json!([1, "x"])),
        (grow.as_str(), json!([-1])),
        ("plugin.run", json!("all")),
        ("plugin.run", json!([1.5])),
        (grow.as_str(), json!(null)),
        ("plugin.run", json!(null)),
    ];
    for (cmd, ids) in cases {
        let mut p = json!({"ids": ids});
        if cmd == "plugin.run" {
            p["id"] = json!(id);
        }
        let e = s.execute(cmd, &p).unwrap_err();
        assert!(matches!(&e, EngineError::BadParams { cmd: c, .. } if c == cmd), "{cmd} {ids}: {e}");
        let said = e.to_string();
        assert!(
            said.contains("ids must be an array of non-negative integer object ids") || said.contains("not a non-negative integer object id"),
            "{cmd} {ids}: {e}"
        );
        assert_eq!(s.doc().unwrap().doc, before, "{cmd} {ids}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{cmd} {ids}");
    }
    // Left out, the command runs on the selection.
    let r = run(&mut s, &grow, json!({}));
    assert_eq!(r["command"], "grow");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc, before);
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A live effect's commands are listed under Effect › Plug-ins and run under its permissions (with
/// commands it gets `doc.write` unless its list leaves it out), and labels show bidirectional
/// characters escaped. A malformed
/// `commands` entry is refused at install, and the error names it.
#[test]
fn effect_commands_labels_and_malformed_entries() {
    let mut s = session();
    let id = "test.engine.cmds.effect";
    let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[5,0]},{"p":[5,5]}]}]}}]}"#;
    install_wat(&mut s, &tpl::returning(&with_commands(id, "effect", "[{\"id\":\"flip\",\"label\":\"Flip\u{202E}txt\"}]"), triangle));
    let c = listed(&s, &crate::cmd::plugin::command_id(id, "flip")).expect("listed");
    assert_eq!((c.label, c.menu.as_slice()), ("Flip\\u{202E}txt", &["Effect", "Plug-ins", "Cmd Test"][..]));
    run(&mut s, "select.none", json!({}));
    // Without `permissions`, a live effect with commands may change the document: its command adds
    // the triangle, as one undo step.
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let out = run(&mut s, &crate::cmd::plugin::command_id(id, "flip"), json!({}));
    assert_eq!(out["ids"].as_array().map(Vec::len), Some(1), "{out}");
    assert_ne!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    run(&mut s, "plugin.remove", json!({"id": id}));
    // One that lists its permissions without `doc.write` is refused the change, and the document
    // stays as it was.
    let listed = format!(
        r#"{{"id":"{id}","name":"Cmd Test","version":"1","kind":"effect","permissions":["doc.read","effect.render"],"commands":[{{"id":"flip","label":"Flip"}}]}}"#
    );
    let wasm = wat::parse_str(tpl::returning(&listed, triangle)).unwrap();
    let hash = vectorcraft_plugins::permissions::sha256_hex(&wasm);
    let grant = json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": ["doc.read", "effect.render"], "hash": hash});
    run(&mut s, "plugin.install", grant);
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let e = s.execute(&crate::cmd::plugin::command_id(id, "flip"), &json!({})).unwrap_err().to_string();
    assert!(e.contains("wasn't granted `doc.write`"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    run(&mut s, "plugin.remove", json!({"id": id}));

    let bad = id.replace("effect", "bad");
    let wasm = wat::parse_str(tpl::module(&with_commands(&bad, "filter", r#"[{"id":"ok","label":"A"},{"id":"Bad","label":"B"}]"#), tpl::ECHO, "", 1));
    let e = s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm.unwrap())})).unwrap_err().to_string();
    assert!(e.contains("command `Bad`"), "{e}");
    assert!(vectorcraft_plugins::registry::get(&bad).is_none());
}

/// A filter that calls commands runs on the document with the edit in progress kept first: a move
/// still being previewed is its own undo step, and the filter is given the moved rectangle, which
/// its empty output then removes.
#[test]
fn a_filter_that_calls_commands_is_given_the_edit_in_progress() {
    let id = "test.engine.callsettle";
    let mut s = session();
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let wasm = wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true}));
    let paths = |s: &Session| s.doc().unwrap().doc.layers.first().and_then(|l| l.children()).map_or(0, |c| c.len());
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 7, "dy": 0})).unwrap();
    run(&mut s, "plugin.run", json!({"id": id}));
    assert!(!s.in_interaction());
    assert_eq!(paths(&s), 0, "the filter was given the moved rectangle and removed it");
    let labels: Vec<&str> = s.doc().unwrap().history.undo.iter().rev().take(2).map(|e| e.label.as_str()).collect();
    assert_eq!(labels, [format!("Test {id}").as_str(), "Move"]);
    run(&mut s, "edit.undo", json!({}));
    let x = run(&mut s, "document.inspect", json!({}))["layers"][0]["children"][0]["bounds"]["x"].clone();
    assert_eq!(x, json!(17.0), "undoing the filter brings back the moved rectangle");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// Installs a filter `id` that calls commands and hands back what it is given, with `commands` (a
/// JSON list of command specs) in its manifest.
fn install_echo_calling(s: &mut Session, id: &str, commands: &str) {
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"],"commands":{commands}}}"#
    );
    let wasm = wat::parse_str(tpl::module(&manifest, tpl::ECHO, "", 1)).unwrap();
    run(s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true}));
}

/// With Real-time Drawing off, a 50 × 50 rectangle at (10, 10) whose move by 7 pt is still being
/// dragged: the tool has stored the move, which the document does not hold yet.
fn deferred_move(s: &mut Session) -> NodeId {
    let r = NodeId(run(s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}))["id"].as_u64().unwrap());
    run(s, "prefs.set", json!({"key": "realTimeDrawing", "value": false}));
    let move_by = vectorcraft_tools::Action::Preview("object.move".into(), json!({"dx": 7, "dy": 0}));
    s.apply_actions(vec![vectorcraft_tools::Action::Begin("Move".into()), move_by]).unwrap();
    assert_eq!(node(s, r).geometric_bounds().unwrap().x0, 10.0, "the move is not applied while it is dragged");
    r
}

/// The rectangle an echoing run during [`deferred_move`] left: moved, with the interaction ended and
/// the move the last undo step, since the run handed the rectangle back as it was and so records
/// none.
fn assert_moved_once(s: &Session, r: NodeId) {
    assert!(!s.in_interaction());
    assert_eq!(node(s, r).geometric_bounds().unwrap().x0, 17.0, "the filter was given the moved rectangle");
    let labels: Vec<&str> = s.doc().unwrap().history.undo.iter().rev().take(2).map(|e| e.label.as_str()).collect();
    assert_eq!(labels, ["Move", "Rectangle"]);
}

/// With Real-time Drawing off, `plugin.run` of a filter that calls commands during a drag applies
/// the dragged move first and gives the filter the moved rectangle, which it hands back as it was.
#[test]
fn a_filter_that_calls_commands_is_given_a_deferred_move() {
    let id = "test.engine.callsdeferred";
    let mut s = session();
    install_echo_calling(&mut s, id, "[]");
    let r = deferred_move(&mut s);
    run(&mut s, "plugin.run", json!({"id": id}));
    assert_moved_once(&s, r);
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A plug-in command that calls commands, run with Real-time Drawing off during a drag, is given
/// the moved rectangle as `plugin.run` is.
#[test]
fn a_plugin_command_that_calls_commands_is_given_a_deferred_move() {
    let id = "test.engine.callsdeferredcmd";
    let mut s = session();
    install_echo_calling(&mut s, id, r#"[{"id":"same","label":"Same"}]"#);
    let r = deferred_move(&mut s);
    run(&mut s, &format!("plugin.{id}.same"), json!({}));
    assert_moved_once(&s, r);
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// Installs a filter `id` that calls `select.all` and then returns no objects, so it removes the
/// objects it was given.
fn install_select_all_then_remove(s: &mut Session, id: &str) {
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let imports = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "select.all")
  (data (i32.const 0x2100) "{}")"#;
    let first = "(drop (call $vc_call (i32.const 0x2000) (i32.const 10) (i32.const 0x2100) (i32.const 2)))";
    let wasm = wat::parse_str(tpl::with_imports(&manifest, imports, first, r#"{"objects":[]}"#)).unwrap();
    run(s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true}));
}

/// Installs a filter `id` that calls `shape.rectangle` and then returns no objects.
fn install_draw_rectangle_then_remove(s: &mut Session, id: &str) {
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest =
        format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["shape.rectangle"]}}"#);
    let imports = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "shape.rectangle")
  (data (i32.const 0x2100) "{\22x\22:0,\22y\22:0,\22width\22:5,\22height\22:5}")"#;
    let first = "(drop (call $vc_call (i32.const 0x2000) (i32.const 15) (i32.const 0x2100) (i32.const 34)))";
    let wasm = wat::parse_str(tpl::with_imports(&manifest, imports, first, r#"{"objects":[]}"#)).unwrap();
    run(s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true}));
}

/// A command-calling filter that moves a path out and back leaves undo and redo alone.
#[test]
fn a_calling_filter_with_canceling_moves_keeps_redo() {
    let mut s = session();
    let path = run(&mut s, "path.create", json!({"d": "M 10 10 H 30 V 30 Z"}))["id"].as_u64().unwrap();
    run(&mut s, "object.move", json!({"dx": 4, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.none", json!({}));
    let id = "test.engine.calls.cancelingmoves";
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let command = "object.transform";
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["{command}"]}}"#);
    let mut imports = format!(
        r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
           (data (i32.const 0x2000) "{command}")"#
    );
    let mut calls = String::new();
    for (at, dx) in [(0x2100, 8), (0x2200, -8)] {
        let params = json!({"ids": [path], "matrix": [1, 0, 0, 1, dx, 0]}).to_string();
        imports.push_str(&format!(r#" (data (i32.const {at}) "{}")"#, tpl::string(&params)));
        calls.push_str(&format!(
            " (drop (call $vc_call (i32.const 0x2000) (i32.const {}) (i32.const {at}) (i32.const {})))",
            command.len(),
            params.len()
        ));
    }
    let wasm = wat::parse_str(tpl::with_imports(&manifest, &imports, &calls, r#"{"objects":[]}"#)).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true}));
    let st = s.doc().unwrap();
    let (before, undo) = (st.doc.clone(), st.history.undo.len());
    assert_eq!(st.history.redo.len(), 1);
    run(&mut s, "plugin.run", json!({"id": id}));
    let st = s.doc().unwrap();
    assert!(st.same_content(&before));
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, 1));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A filter may return a gradient of its input, with a contour distance no command sets, once a
/// command it called has repainted the object.
#[test]
fn a_filter_returns_the_gradient_it_was_given_after_a_call_replaced_it() {
    use vectorcraft_color::{ContourGradient, Gradient, GradientKind, GradientPaint};
    let id = "test.engine.repaints";
    let mut s = session();
    let r = rect(&mut s, 10.0, "#ff0000");
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Contour, ..Gradient::default() });
    g.contour = Some(ContourGradient { distance: 0.0, ..ContourGradient::default() });
    let fill = Paint::Gradient(Box::new(g));
    s.edit("Set up", |d, _| {
        if let Some(n) = d.node_mut(r) {
            n.appearance.set_fill(fill.clone());
        }
        Ok(())
    })
    .unwrap();
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest =
        format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["paint.setFill"]}}"#);
    let args = json!({"ids": [r.0], "color": "#0000ff"}).to_string();
    let imports = format!(
        r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "paint.setFill")
  (data (i32.const 0x2100) "{}")"#,
        tpl::string(&args)
    );
    let first = format!("(drop (call $vc_call (i32.const 0x2000) (i32.const 13) (i32.const 0x2100) (i32.const {})))", args.len());
    let output = json!({"objects": [{"id": r.0, "fills": [fill]}]}).to_string();
    let wasm = wat::parse_str(tpl::with_imports(&manifest, &imports, &first, &output)).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true}));
    run(&mut s, "select.set", json!({"ids": [r.0]}));
    run(&mut s, "plugin.run", json!({"id": id}));
    assert_eq!(node(&s, r).appearance.fill_paint(), fill);
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// Runs the job of a run that [`FilterRun::begin_calls`] started as the web build's plug-in worker
/// does, making each command call in `s` → its output.
fn run_job_away(s: &mut Session, job: &cmd::plugin::FilterJob) -> Vec<u8> {
    let (mut held, mut step) = job.plugin.begin_run(&job.input, &job.params, &job.limits, true);
    loop {
        match step {
            vectorcraft_plugins::Step::Done(out, _) => return out.unwrap(),
            vectorcraft_plugins::Step::Call { command, args } => {
                let answer = s.plugin_call(&command, &args);
                step = job.plugin.resume_run(&mut held, answer);
            }
        }
    }
}

/// A run of a filter that calls commands, made away from the session, holds the documents while
/// it waits: edits are refused, its calls run on the document, and `plugin.run` with its output
/// applies the calls and the output as one undo step, as a run on the page does.
#[test]
fn a_calling_run_made_away_from_the_session_is_one_undo_step() {
    use cmd::plugin::FilterRun;
    let id = "test.engine.callsaway";
    let mut s = session();
    install_select_all_then_remove(&mut s, id);
    let (a, b) = (rect(&mut s, 10.0, "#ff0000"), rect(&mut s, 40.0, "#00ff00"));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let before = s.doc().unwrap().history.undo.len();
    let job = FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": id})).unwrap();
    assert!(s.plugin_calls_open());
    assert!(matches!(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})), Err(EngineError::PluginBusy)));
    assert!(matches!(s.edit("x", |_, _| Ok(())), Err(EngineError::PluginBusy)));
    assert!(matches!(FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": id})), Err(EngineError::PluginBusy)));
    assert!(s.execute("document.inspect", &json!({})).is_ok(), "queries still run");
    let output = run_job_away(&mut s, &job);
    assert!(s.doc().unwrap().selection.objects.contains(&b), "the call selected everything");
    s.hand_in_plugin_calls(output);
    run(&mut s, "plugin.run", json!({"id": id}));
    assert!(!s.plugin_calls_open());
    assert!(s.doc().unwrap().doc.node(a).is_none() && s.doc().unwrap().doc.node(b).is_some(), "only the given object went");
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.node(a).is_some());
    assert_eq!(s.doc().unwrap().selection.objects, vec![a], "undo brings back the selection the run started from");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// While a run made away from the session holds the documents, a panel's answer with commands is
/// refused before it touches the run's undo step, which stays one step.
#[test]
fn a_panel_event_waits_for_a_calling_run_made_away_from_the_session() {
    use cmd::plugin::FilterRun;
    let (id, panel) = ("test.engine.callsawaypanel", "test.engine.callsawaypanel.panel");
    let mut s = session();
    install_select_all_then_remove(&mut s, id);
    let manifest = tpl::panel(panel, r#"["shape.rectangle"]"#, "[]");
    let answer = r#"{"panel":{},"commands":[{"command":"shape.rectangle","params":{"x":0,"y":0,"width":5,"height":5}}]}"#;
    let wasm = wat::parse_str(tpl::returning(&manifest, answer)).unwrap();
    let grant: Value = serde_json::from_str(tpl::PANEL_PERMISSIONS).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true}));
    let (a, b) = (rect(&mut s, 10.0, "#ff0000"), rect(&mut s, 40.0, "#00ff00"));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let before = s.doc().unwrap().history.undo.len();
    let job = FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": id})).unwrap();
    let click = json!({"id": panel, "event": {"type": "click", "target": "add"}});
    assert!(matches!(s.execute("plugin.panelEvent", &click), Err(EngineError::PluginBusy)));
    let output = run_job_away(&mut s, &job);
    s.hand_in_plugin_calls(output);
    run(&mut s, "plugin.run", json!({"id": id}));
    assert!(s.doc().unwrap().doc.node(a).is_none() && s.doc().unwrap().doc.node(b).is_some());
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1, "the run is still one undo step");
    run(&mut s, "plugin.remove", json!({"id": id}));
    run(&mut s, "plugin.remove", json!({"id": panel}));
}

/// A run made away from the session that ends without an output changes nothing: what its calls
/// did is undone and the documents are free again. `plugin.run` without its output is refused
/// while it holds them.
#[test]
fn a_calling_run_made_away_from_the_session_that_ends_changes_nothing() {
    use cmd::plugin::FilterRun;
    let id = "test.engine.callsawayend";
    let mut s = session();
    install_select_all_then_remove(&mut s, id);
    let (a, _) = (rect(&mut s, 10.0, "#ff0000"), rect(&mut s, 40.0, "#00ff00"));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let job = FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": id})).unwrap();
    run_job_away(&mut s, &job);
    assert!(matches!(s.execute("plugin.run", &json!({"id": id})), Err(EngineError::PluginBusy)), "no output was handed in");
    s.end_plugin_calls();
    assert!(!s.plugin_calls_open());
    assert_eq!((s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len()), before);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert!(s.plugin_call("select.all", &json!({})).is_err(), "no run waits for a call");
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5}));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A run made away from the session that ends after its calls changed the document advances `rollbacks`.
/// A run whose calls only changed the selection or that ends before any call keeps the rollback count.
#[test]
fn an_ended_calling_run_advances_rollbacks_only_when_its_calls_changed_the_document() {
    use cmd::plugin::FilterRun;
    let id = "test.engine.callsawayrollback";
    let draw_id = "test.engine.callsawayrollbackdraw";
    let mut s = session();
    install_select_all_then_remove(&mut s, id);
    install_draw_rectangle_then_remove(&mut s, draw_id);
    let (a, _) = (rect(&mut s, 10.0, "#ff0000"), rect(&mut s, 40.0, "#00ff00"));
    for (plugin_id, called, changed_document) in [(draw_id, true, true), (id, true, false), (id, false, false)] {
        run(&mut s, "select.set", json!({"ids": [a.0]}));
        let rollbacks = s.doc().unwrap().rollbacks;
        let job = FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": plugin_id})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        if called {
            run_job_away(&mut s, &job);
            assert_eq!(!std::sync::Arc::ptr_eq(&doc, &s.doc().unwrap().doc), changed_document, "the calls change only the intended state");
            assert_ne!(s.doc().unwrap().selection.objects, vec![a], "the calls change the selection");
        }
        s.end_plugin_calls();
        if changed_document {
            assert!(s.doc().unwrap().rollbacks > rollbacks, "an ended run whose calls changed the document advances the rollback count");
        } else if called {
            assert_eq!(s.doc().unwrap().rollbacks, rollbacks, "an ended run whose calls only changed the selection keeps the rollback count");
        } else {
            assert_eq!(s.doc().unwrap().rollbacks, rollbacks, "an ended run with no calls keeps the rollback count");
        }
    }
    run(&mut s, "plugin.remove", json!({"id": draw_id}));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// An output handed in for a run that holds the documents is dropped when that run ends: a later
/// run with the same input and params is not given it, and `plugin.run` without its own output is
/// refused.
#[test]
fn an_ended_calling_run_drops_the_output_handed_in_for_it() {
    use cmd::plugin::FilterRun;
    let id = "test.engine.callsawaystale";
    let mut s = session();
    install_select_all_then_remove(&mut s, id);
    let (a, b) = (rect(&mut s, 10.0, "#ff0000"), rect(&mut s, 40.0, "#00ff00"));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let job = FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": id})).unwrap();
    let output = run_job_away(&mut s, &job);
    s.hand_in_plugin_calls(output);
    s.end_plugin_calls();
    FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": id})).unwrap();
    assert!(matches!(s.execute("plugin.run", &json!({"id": id})), Err(EngineError::PluginBusy)), "the ended run's output was not kept");
    assert!(s.doc().unwrap().doc.node(a).is_some() && s.doc().unwrap().doc.node(b).is_some(), "nothing applied");
    s.end_plugin_calls();
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A plug-in command's run made away from the session applies through the command itself: an
/// output handed in for it, and the calls of one that holds the documents, are one undo step named
/// after the command.
#[test]
fn a_plugin_command_run_made_away_from_the_session_applies_through_the_command() {
    use cmd::plugin::FilterRun;
    let id = "test.engine.awaycommand";
    let mut s = session();
    let a = rect(&mut s, 10.0, "#ff0000");
    // It renames the object, so its run changes the document: a run that changes nothing records no step.
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"],"commands":[{{"id":"same","label":"Same"}}]}}"#
    );
    let renamed = json!({"objects": [{"id": a.0, "name": "Renamed"}]});
    let wasm = wat::parse_str(tpl::returning(&manifest, &renamed.to_string())).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true}));
    let cmd = format!("plugin.{id}.same");
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let undo = s.doc().unwrap().history.undo.len();
    let job = FilterRun::begin_calls(&mut s, &cmd, &json!({})).unwrap();
    assert!(matches!(s.execute("plugin.run", &json!({"id": id})), Err(EngineError::PluginBusy)), "only the command applies it");
    let output = run_job_away(&mut s, &job);
    s.hand_in_plugin_calls(output);
    run(&mut s, &cmd, json!({}));
    assert!(!s.plugin_calls_open());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Same");
    assert_eq!(node(&s, a).name.as_deref(), Some("Renamed"));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// The output of a plug-in command's held run does not apply once another session has installed
/// another module with the plug-in's id: the command is refused, and the run still holds the
/// documents until it ends, changing nothing.
#[test]
fn a_held_plugin_command_run_does_not_apply_after_its_plugin_is_replaced() {
    use cmd::plugin::FilterRun;
    let id = "test.engine.heldreplaced";
    let mut s = session();
    install_echo_calling(&mut s, id, r#"[{"id":"same","label":"Same"}]"#);
    let cmd = format!("plugin.{id}.same");
    let a = rect(&mut s, 10.0, "#ff0000");
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let job = FilterRun::begin_calls(&mut s, &cmd, &json!({})).unwrap();
    let output = run_job_away(&mut s, &job);
    install_echo_calling(&mut session(), id, r#"[{"id":"same","label":"Same"}]"#);
    s.hand_in_plugin_calls(output);
    assert!(s.execute(&cmd, &json!({})).is_err(), "the plug-in was replaced");
    assert!(s.plugin_calls_open());
    s.end_plugin_calls();
    assert_eq!((s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len()), before);
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A module that a load in another place checked installs from its bytes and the manifest that
/// load read, without running any of its code: a start function that would spend its whole budget
/// doesn't run.
#[test]
fn a_checked_module_installs_without_running_its_code() {
    let id = "test.engine.checked";
    let mut s = session();
    let manifest = tpl::manifest(id, "filter", "{}");
    let spins = "(start $spin) (func $spin (loop $l (br $l)))";
    let wasm = wat::parse_str(tpl::module(&manifest, tpl::ECHO, spins, 1)).unwrap();
    let data = vectorcraft_format::base64_encode(&wasm);
    assert!(s.execute("plugin.inspect", &json!({"dataBase64": data})).is_err(), "loading here runs the start function");
    s.hand_in_checked_plugin(&vectorcraft_plugins::permissions::sha256_hex(&wasm), manifest.clone().into_bytes());
    assert_eq!(run(&mut s, "plugin.inspect", json!({"dataBase64": data}))["id"], json!(id));
    assert_eq!(run(&mut s, "plugin.install", json!({"dataBase64": data, "replace": true}))["id"], json!(id));
    // Other bytes are loaded here, as before.
    let other = wat::parse_str(tpl::module(&manifest, tpl::ECHO, "(start $spin) (func $spin (loop $l (br $l))) (func $x)", 1)).unwrap();
    assert!(s.execute("plugin.inspect", &json!({"dataBase64": vectorcraft_format::base64_encode(&other)})).is_err());
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A run that holds the documents and ends before it changed anything leaves the document's
/// revision as it was, so another run made away from the session on that document still applies;
/// one whose calls changed the selection moves it on, so the restored document redraws.
#[test]
fn a_calling_run_that_ends_unchanged_keeps_the_revision() {
    use cmd::plugin::FilterRun;
    let (plain, caller) = ("test.engine.keeprev.plain", "test.engine.keeprev.caller");
    let mut s = session();
    install_wat(&mut s, &tpl::returning(&tpl::manifest(plain, "filter", "{}"), r#"{"objects":[]}"#));
    install_select_all_then_remove(&mut s, caller);
    let (a, _) = (rect(&mut s, 10.0, "#ff0000"), rect(&mut s, 40.0, "#00ff00"));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let first = FilterRun::prepare(&s, &json!({"id": plain})).unwrap();
    // It fails before its first call.
    FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": caller})).unwrap();
    s.end_plugin_calls();
    assert!(first.current(&s), "nothing changed: the other run still applies");
    let job = FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": caller})).unwrap();
    run_job_away(&mut s, &job);
    s.end_plugin_calls();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert!(!first.current(&s), "its call changed the selection, which was put back");
    run(&mut s, "plugin.remove", json!({"id": plain}));
    run(&mut s, "plugin.remove", json!({"id": caller}));
}

/// The output of a run that holds the documents applies only through the command and the params
/// it was started with: `plugin.run` for other objects is refused and leaves the run holding them.
#[test]
fn a_held_run_applies_only_with_the_params_it_was_started_with() {
    use cmd::plugin::FilterRun;
    let id = "test.engine.heldparams";
    let mut s = session();
    install_select_all_then_remove(&mut s, id);
    let (a, b) = (rect(&mut s, 10.0, "#ff0000"), rect(&mut s, 40.0, "#00ff00"));
    let job = FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": id, "ids": [a.0]})).unwrap();
    let output = run_job_away(&mut s, &job);
    s.hand_in_plugin_calls(output.clone());
    assert!(matches!(s.execute("plugin.run", &json!({"id": id, "ids": [b.0]})), Err(EngineError::PluginBusy)));
    assert!(s.plugin_calls_open());
    assert!(s.doc().unwrap().doc.node(a).is_some() && s.doc().unwrap().doc.node(b).is_some(), "nothing applied");
    s.hand_in_plugin_calls(output);
    run(&mut s, "plugin.run", json!({"id": id, "ids": [a.0]}));
    assert!(!s.plugin_calls_open());
    assert!(s.doc().unwrap().doc.node(a).is_none() && s.doc().unwrap().doc.node(b).is_some());
    run(&mut s, "plugin.remove", json!({"id": id}));
}

/// A clipboard import and a copy of Repeater geometry are refused while a run holds the documents:
/// the run's end would put back the clipboard it started with.
#[test]
fn a_clipboard_import_is_refused_while_a_run_holds_the_documents() {
    use cmd::plugin::FilterRun;
    let id = "test.engine.heldclipboard";
    let mut s = session();
    install_select_all_then_remove(&mut s, id);
    rect(&mut s, 10.0, "#ff0000");
    FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": id})).unwrap();
    for (command, params) in [("clipboard.importText", json!({"text": "Hello"})), ("object.repeater.geometry.copy", json!({}))] {
        assert!(matches!(s.execute(command, &params), Err(EngineError::PluginBusy)), "{command}");
    }
    s.end_plugin_calls();
    run(&mut s, "clipboard.importText", json!({"text": "Hello"}));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

#[test]
fn mutating_queries_are_refused_while_a_run_holds_the_documents() {
    use cmd::plugin::FilterRun;
    let id = "test.engine.heldqueries";
    let mut s = session();
    install_select_all_then_remove(&mut s, id);
    let a = rect(&mut s, 10.0, "#ff0000");
    rect(&mut s, 40.0, "#00ff00");
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let before = s.doc().unwrap().doc.clone();
    let prefs = s.prefs.to_json();
    FilterRun::begin_calls(&mut s, "plugin.run", &json!({"id": id})).unwrap();
    for (command, params) in [
        ("document.find", json!({"intersects": [0, 0, 400, 400], "select": true})),
        ("art.find", json!({"mode": "replace"})),
        ("prefs.set", json!({"key": "marqueeSelection", "value": "enclosed"})),
    ] {
        assert!(matches!(s.execute(command, &params), Err(EngineError::PluginBusy)), "{command}");
        assert_eq!(s.doc().unwrap().selection.objects, [a]);
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.prefs.to_json(), prefs);
    }
    assert!(s.execute("prefs.get", &json!({})).is_ok());
    assert!(s.execute("document.find", &json!({"intersects": [0, 0, 400, 400]})).is_ok());
    assert_eq!(run(&mut s, "art.find", json!({"mode": "preview"}))["count"], json!(2));
    s.end_plugin_calls();
    run(&mut s, "document.find", json!({"intersects": [0, 0, 400, 400], "select": true}));
    assert_eq!(s.doc().unwrap().selection.objects.len(), 2);
    run(&mut s, "prefs.set", json!({"key": "marqueeSelection", "value": "enclosed"}));
    assert_eq!(s.prefs.marquee_selection, "enclosed");
    run(&mut s, "plugin.remove", json!({"id": id}));
}

#[test]
fn document_filter_excludes_new_art_on_locked_artboards() {
    let mut s = session();
    let id = "test.engine.scope.locked-artboard-new-art";
    install_scoped_echo(&mut s, id, "document");
    run(&mut s, "artboard.setProps", json!({"index": 0, "locked": true}));
    let art = NodeId(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].as_u64().unwrap());
    let scoped = cmd::plugin::FilterRun::prepare(&s, &json!({"id": id})).unwrap();
    let explicit = cmd::plugin::FilterRun::prepare(&s, &json!({"id": id, "ids": [art.0]})).unwrap();
    assert!(scoped.inputs().is_empty());
    assert_eq!(explicit.inputs(), &[art]);
    assert!(explicit.current(&s));
    run(&mut s, "select.none", json!({}));
    assert!(!explicit.current(&s));
    run(&mut s, "plugin.remove", json!({"id": id}));
}

#[test]
fn isolated_compound_only_refuses_a_scope_that_reaches_it() {
    let mut s = session();
    let layer = s.doc().unwrap().current_layer().unwrap();
    let a = rect(&mut s, 12.0, "#ff0000");
    let b = rect(&mut s, 30.0, "#ff0000");
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let compound = run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap();
    let other = run(&mut s, "layer.new", json!({"name": "Other", "top": true}))["id"].as_u64().unwrap();
    let id = "test.engine.scope.isolated-compound";
    install_scoped_echo(&mut s, id, "activeLayer");
    let state = s.doc_mut().unwrap();
    state.isolation = Some(NodeId(compound));
    state.active_layer = Some(NodeId(other));
    let unrelated = cmd::plugin::FilterRun::prepare(&s, &json!({"id": id})).unwrap();
    assert!(unrelated.inputs().is_empty());
    s.doc_mut().unwrap().active_layer = Some(layer);
    let result = cmd::plugin::FilterRun::prepare(&s, &json!({"id": id}));
    assert!(result.is_err(), "the active layer includes the isolated compound");
    let member = s.doc().unwrap().doc.node(NodeId(compound)).unwrap().children().unwrap()[0].id;
    s.doc_mut().unwrap().isolation = Some(member);
    let result = cmd::plugin::FilterRun::prepare(&s, &json!({"id": id}));
    assert!(result.is_err(), "an isolated compound member is also unsupported");
    run(&mut s, "plugin.remove", json!({"id": id}));
}
