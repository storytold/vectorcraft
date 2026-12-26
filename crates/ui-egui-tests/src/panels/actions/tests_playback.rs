use super::tests_support::*;
use super::*;
use craft::automation::actions::{Action, ActionList, ActionStep};
use vectorcraft_engine::Session;

/// An action recorded with a key its command no longer reads still plays, accelerated and one
/// step at a time, though the same command run by itself is refused.
#[test]
fn an_action_with_a_key_no_longer_read_still_plays() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let id =
        vectorcraft_doc::NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let old = json!({"dx": 5, "dy": 0, "dyy": 1});
    assert!(app.run("object.move", old.clone()).is_err());
    app.ui.actions.replace(ActionList::new());
    push_set(&mut app, "Test", vec![action("Move", &[("object.move", old.clone()), ("object.move", old)])]);
    let x = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    let before = x(&app);
    play(&mut app, 0, 0).unwrap();
    assert!((x(&app) - before - 10.0).abs() < 1e-9, "both moves ran");
    app.ui.action_playback.speed = PlaybackSpeed::Step;
    assert_eq!(play(&mut app, 0, 0).unwrap()["pending"], json!(1));
    assert!((x(&app) - before - 15.0).abs() < 1e-9, "the first step ran");
    assert!(!app.session.replaying());
}

/// A saved frame gradient uses the current frame and refuses an ambiguous design selection.
#[test]
fn a_frame_gradient_action_targets_one_editable_frame_and_refuses_a_mixed_selection() {
    use vectorcraft_color::{GradientKind, Paint};
    use vectorcraft_doc::{NodeId, NodeKind};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 800, "created": null})).unwrap();
    let make_frame = |app: &mut VectorcraftApp, x, y, text| {
        app.run("text.create", json!({"x": x, "y": y, "text": text, "area": {"width": 120, "height": 40}})).unwrap()["id"].as_u64().unwrap()
    };
    let source = make_frame(&mut app, 10, 10, "Source");
    app.run("select.typePath", json!({"ids": [source]})).unwrap();
    let start = app.session.journal.len();
    app.run("paint.editGradient", json!({"kind": "linear", "stroke": false})).unwrap();
    let steps = app.session.journal_for_action(start);
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].0, "paint.editGradient");
    assert_eq!(steps[0].1["typePath"], true);
    app.ui.actions.replace(ActionList::new());
    let action = Action::new("Frame fill", steps.into_iter().map(ActionStep::from).collect());
    push_set(&mut app, "Frame tests", vec![action]);

    let design = make_frame(&mut app, 600, 600, "Frame");
    app.run("select.set", json!({"ids": [design]})).unwrap();
    app.run("graph.design", json!({"new": "Frame"})).unwrap();
    let graph = app
        .run("graph.create", json!({"type": "column", "x": 100, "y": 100, "width": 300, "height": 200, "csv": ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,-1,6"}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    app.run("graph.column", json!({"id": graph, "seriesIndexes": [0], "design": "Frame"})).unwrap();
    let mut generated = None;
    let doc = &app.session.active().unwrap().doc;
    doc.node(NodeId(graph)).unwrap().walk(&mut |node| {
        if matches!(&node.kind, NodeKind::Text(text) if text.type_path_outline().is_some()) {
            generated = Some(node.id);
        }
    });
    let generated = generated.expect("the design has a generated text frame");
    assert!(doc.is_graph_design_art(generated));

    let target = make_frame(&mut app, 10, 100, "Target");
    let target_fill = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(NodeId(target)).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("expected an editable frame") };
        match text.type_path_paint.as_deref().map(|appearance| appearance.fill_paint()) {
            Some(Paint::Gradient(gradient)) => Some(gradient.gradient.kind),
            _ => None,
        }
    };
    assert_ne!(target_fill(&app), Some(GradientKind::Linear));
    app.run("select.typePath", json!({"ids": [generated.0, target]})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.selection.objects.len(), 2);
    let artwork = st.doc.clone();
    let selection = st.selection.clone();
    let undo = undo_steps(&app);
    let error = play(&mut app, 0, 0).unwrap_err();
    assert!(error.contains("action step 1 (`paint.editGradient`) failed:"), "{error}");
    assert!(error.contains("exactly one selected text frame"), "{error}");
    let st = app.session.active().unwrap();
    assert_eq!(st.doc, artwork);
    assert_eq!(st.selection, selection);
    assert_eq!(undo_steps(&app), undo);

    app.run("select.set", json!({"ids": [target]})).unwrap();
    let undo = undo_steps(&app);
    play(&mut app, 0, 0).unwrap();
    assert_eq!(target_fill(&app), Some(GradientKind::Linear));
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.node(NodeId(source)), artwork.node(NodeId(source)));
    assert_eq!(doc.node(generated), artwork.node(generated));
    assert_eq!(undo_steps(&app), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, artwork);
}

/// `ui.action.play` plays an action by its name; `set` narrows the search to the set it names. A
/// name no action has, a name no action in the named set has, and a `set` that is not a name are
/// refused, and then nothing plays.
#[test]
fn play_action_by_name_finds_the_action_and_the_set_narrows_it() {
    let mut app = app_with_sets();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let far = action("Nudge Far", &[("object.move", json!({"dx": 5, "dy": 0}))]);
    app.ui.actions.push(Action { set: Some("Other".into()), ..far }).unwrap();
    let id = app.session.active().unwrap().selection.objects.clone();
    let x = |app: &VectorcraftApp| app.session.active().unwrap().doc.bounds_of(&id, false).unwrap().x0;
    let before = x(&app);
    assert_eq!(app.run(PLAY_ACTION, json!({"action": "Nope"})).unwrap_err(), "no such action");
    assert_eq!(app.run(PLAY_ACTION, json!({"action": "Nudge", "set": "Other"})).unwrap_err(), "no such action", "Nudge is in Mine");
    assert_eq!(app.run(PLAY_ACTION, json!({"action": "Nudge", "set": "Missing"})).unwrap_err(), "no such action");
    assert_eq!(app.run(PLAY_ACTION, json!({})).unwrap_err(), "no such action");
    assert_eq!(app.run(PLAY_ACTION, json!({"action": "Nudge", "set": 0})).unwrap_err(), "no such action set");
    assert_eq!(x(&app), before, "nothing played");
    app.run(PLAY_ACTION, json!({"action": "Nudge Far", "set": "Other"})).unwrap();
    assert_eq!(x(&app), before + 5.0, "Other's Nudge Far played");
    app.run(PLAY_ACTION, json!({"action": "Nudge"})).unwrap();
    assert_eq!(x(&app), before + 6.0, "a name plays its action without a set");
}

#[test]
fn playback_options_sets_each_speed_and_refuses_bad_values() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert_eq!(app.ui.action_playback, PlaybackOptions { speed: PlaybackSpeed::Accelerated, seconds: 1 }, "Accelerated is the default");
    assert_eq!(app.run(PLAYBACK_OPTIONS, json!({"speed": "step"})).unwrap(), json!({"speed": "step", "seconds": 1}));
    assert_eq!(app.run(PLAYBACK_OPTIONS, json!({"speed": "pause", "seconds": 2})).unwrap(), json!({"speed": "pause", "seconds": 2}));
    assert_eq!(app.run(PLAYBACK_OPTIONS, json!({"speed": "accelerated"})).unwrap(), json!({"speed": "accelerated", "seconds": 2}), "seconds kept");
    assert_eq!(app.run(PLAYBACK_OPTIONS, json!({"seconds": 60})).unwrap(), json!({"speed": "accelerated", "seconds": 60}), "speed kept");
    let kept = app.ui.action_playback;
    for bad in [json!({"speed": "fast"}), json!({"speed": null}), json!({"speed": 1})] {
        assert_eq!(app.run(PLAYBACK_OPTIONS, bad.clone()).unwrap_err(), "speed must be accelerated, step or pause", "{bad}");
    }
    for bad in [json!(0), json!(61), json!(2.5), json!(-1), json!("2"), json!(null)] {
        let p = json!({"speed": "pause", "seconds": bad});
        assert_eq!(app.run(PLAYBACK_OPTIONS, p).unwrap_err(), "seconds must be a whole number from 1 to 60", "{bad}");
    }
    assert_eq!(app.ui.action_playback, kept, "a refused value changes nothing");
    // Kept with the UI preferences; a saved value that is not valid loads as the default.
    app.run(PLAYBACK_OPTIONS, json!({"speed": "pause", "seconds": 5})).unwrap();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    let ui = serde_json::from_value::<crate::UiState>(saved.clone()).unwrap();
    assert_eq!(ui.action_playback, PlaybackOptions { speed: PlaybackSpeed::Pause, seconds: 5 });
    for bad in [json!({"speed": "pause", "seconds": 0}), json!({"speed": "slow", "seconds": 5}), json!("step")] {
        saved["action_playback"] = bad;
        assert_eq!(serde_json::from_value::<crate::UiState>(saved.clone()).unwrap().action_playback, PlaybackOptions::default());
    }
}

#[test]
fn accelerated_playback_plays_every_step_as_one_undo_step() {
    let (mut app, x) = app_with_three_moves();
    let before = undo_steps(&app);
    play(&mut app, 0, 0).unwrap();
    assert_eq!(x(&app), 7.0);
    assert_eq!(undo_steps(&app), before + 1);
    assert!(app.ui.action_playing.is_none());
    assert_eq!(tick_playback(&mut app, 0.0), None, "nothing waits for a frame");
}

#[test]
fn step_by_step_plays_one_step_per_frame_and_redraws_between_steps() {
    let (mut app, x) = app_with_three_moves();
    app.run(PLAYBACK_OPTIONS, json!({"speed": "step"})).unwrap();
    let before = undo_steps(&app);
    assert_eq!(play(&mut app, 0, 0).unwrap()["pending"], json!(2));
    assert_eq!(x(&app), 1.0, "the first step runs at once");
    assert_eq!(frame(&mut app, 0.0), None, "the frame after Play draws the first step");
    assert_eq!(x(&app), 1.0, "and runs no step, even when Play ran after the canvas drew");
    assert_eq!(frame(&mut app, 0.0), Some(0.0), "the window draws again before the next step");
    assert_eq!(x(&app), 3.0, "one more step in this frame");
    assert_eq!(frame(&mut app, 0.0), None, "the last step ends the playback");
    assert_eq!(x(&app), 7.0);
    assert!(app.ui.action_playing.is_none());
    assert_eq!(frame(&mut app, 0.0), None);
    assert_eq!(x(&app), 7.0);
    assert_eq!(undo_steps(&app), before + 3, "each step is its own undo step");
    assert_eq!(app.session.active().unwrap().history.undo.last().unwrap().label, "Three Moves");
}

#[test]
fn step_by_step_runs_no_step_until_the_window_draws_the_one_before() {
    let (mut app, x) = app_with_three_moves();
    app.run(PLAYBACK_OPTIONS, json!({"speed": "step"})).unwrap();
    play(&mut app, 0, 0).unwrap();
    // A hidden window runs logic passes only, which draw nothing.
    for _ in 0..3 {
        assert_eq!(tick_playback(&mut app, 0.0), None, "no step runs and no frame is asked for");
    }
    assert_eq!(x(&app), 1.0);
    playback_drawn(&mut app);
    assert_eq!(tick_playback(&mut app, 0.0), Some(0.0));
    assert_eq!(x(&app), 3.0, "the step after a drawn frame runs");
    for _ in 0..3 {
        assert_eq!(tick_playback(&mut app, 0.0), None);
    }
    assert_eq!(x(&app), 3.0, "the next step waits until the window draws this one");
    playback_drawn(&mut app);
    assert_eq!(tick_playback(&mut app, 0.0), None, "the last step ends the playback");
    assert_eq!(x(&app), 7.0);
}

#[test]
fn pause_for_waits_the_seconds_between_steps() {
    let (mut app, x) = app_with_three_moves();
    app.run(PLAYBACK_OPTIONS, json!({"speed": "pause", "seconds": 2})).unwrap();
    play(&mut app, 0, 0).unwrap();
    assert_eq!(x(&app), 1.0);
    assert_eq!(tick_playback(&mut app, 10.0), Some(2.0), "the pause starts in the frame after the first step");
    assert_eq!(tick_playback(&mut app, 11.5), Some(0.5));
    assert_eq!(x(&app), 1.0, "nothing runs before the pause has passed");
    assert_eq!(tick_playback(&mut app, 12.0), Some(0.0), "the next frame comes promptly");
    assert_eq!(x(&app), 3.0, "the second step runs after 2 s");
    assert_eq!(tick_playback(&mut app, 12.0), Some(2.0), "and starts the next pause");
    assert!(tick_playback(&mut app, 13.9).is_some_and(|wait| (wait - 0.1).abs() < 1e-9));
    assert_eq!(x(&app), 3.0);
    assert_eq!(tick_playback(&mut app, 14.0), None);
    assert_eq!(x(&app), 7.0, "the third step runs 2 s after the second");
    assert!(app.ui.action_playing.is_none());
}

#[test]
fn pause_for_starts_each_pause_in_the_frame_after_the_step() {
    let (mut app, x) = app_with_three_moves();
    app.run(PLAYBACK_OPTIONS, json!({"speed": "pause", "seconds": 2})).unwrap();
    play(&mut app, 0, 0).unwrap();
    assert_eq!(tick_playback(&mut app, 0.0), Some(2.0));
    assert!(tick_playback(&mut app, 2.0).is_some());
    assert_eq!(x(&app), 3.0, "the second step runs");
    // The next frame comes later than the pause, for example after a slow step.
    assert_eq!(tick_playback(&mut app, 9.0), Some(2.0), "the pause starts in this frame");
    assert_eq!(x(&app), 3.0, "no step runs without a pause before it");
    assert_eq!(tick_playback(&mut app, 11.0), None);
    assert_eq!(x(&app), 7.0, "the third step runs 2 s after the frame that started the pause");
}

#[test]
fn stop_ends_a_paced_playback_and_another_action_waits_for_it() {
    let (mut app, x) = app_with_three_moves();
    app.run(PLAYBACK_OPTIONS, json!({"speed": "pause", "seconds": 1})).unwrap();
    play(&mut app, 0, 0).unwrap();
    assert_eq!(play(&mut app, 0, 0).unwrap_err(), "an action is already playing");
    assert_eq!(app.run(PLAY_ACTION, json!({"action": "Three Moves"})).unwrap_err(), "an action is already playing");
    assert_eq!(x(&app), 1.0);
    assert_eq!(app.run(STOP_RECORDING, json!({})).unwrap(), json!({"stopped": true}));
    assert_eq!(tick_playback(&mut app, 100.0), None);
    assert_eq!(x(&app), 1.0, "the steps after Stop do not run; the one played stays");
    assert_eq!(app.run(STOP_RECORDING, json!({})).unwrap(), json!({"stopped": false}));
    play(&mut app, 0, 0).unwrap();
    assert_eq!(x(&app), 2.0, "an action plays again after Stop");
}

/// A View menu step that fails is named by its place in the action, excluded steps counted.
#[test]
fn a_failing_view_item_names_the_step_in_the_action() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let mut outline = action("Outline", &[("object.move", json!({"dx": 1, "dy": 0})), ("view.outline", json!({}))]);
    outline.disabled.insert(0);
    app.ui.actions.replace(ActionList::new());
    push_set(&mut app, "Test", vec![outline]);
    assert_names_step(&play(&mut app, 0, 0).unwrap_err(), 2, "view.outline");
}

/// The script that `script.startup.run` runs after the startup scripts (its `then`) plays the
/// panel's actions too, as File › Scripts runs a script with Run Startup Scripts on.
#[test]
fn the_script_after_the_startup_scripts_plays_the_panels_actions() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    push_set(&mut app, "Mine", vec![action("Draw", &[("shape.rectangle", json!({"x": 0, "y": 10, "width": 10, "height": 10}))])]);
    app.session.script_frames = false;
    let then = json!({"source": "try { app.doScript('Draw', 'Mine'); vc.log('ok'); } catch (e) { vc.log(e.message); }", "name": "t.js"});
    let r = app.run("script.startup.run", json!({"reason": "menu", "then": then})).unwrap();
    assert_eq!(r["then"]["log"], json!(["ok"]), "{r}");
}

/// The steps a script's `app.doScript` plays act on the view's active artboard, as the panel's
/// playback does: Align to Artboard in a recorded batch, and Fit to Selected Art.
#[test]
fn a_script_plays_the_actions_on_the_active_artboard() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100, "units": "Points", "artboards": 2})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 30})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let align = json!({"command": "object.align", "params": {"horizontal": "left", "to": "artboard"}});
    let batch = json!({"commands": [align]});
    push_set(&mut app, "Mine", vec![action("Align", &[("command.batch", batch)]), action("Fit", &[("artboard.fitToSelection", json!({}))])]);
    let boards = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let was = boards(&app);
    app.view_mut().unwrap().artboard = 1;
    app.session.script_frames = false;
    let source = "app.doScript('Align', 'Mine'); app.doScript('Fit', 'Mine');";
    app.run("script.run", json!({"source": source, "name": "t.js"})).unwrap();
    let art = app.session.active().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id)], false).unwrap();
    assert_eq!(art.x0, was[1].x0, "aligned to artboard 2, the active one");
    assert_eq!(boards(&app), [was[0], art], "Fit to Selected Art resizes artboard 2 and leaves artboard 1");
}

#[test]
fn review_playback_snapshot_keeps_step_restrictions() {
    for speed in [PlaybackSpeed::Accelerated, PlaybackSpeed::Step] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("action-step-restrictions");
        let path = dir.join("forbidden.vectorcraft");
        app.ui.actions.replace(ActionList::new());
        push_set(
            &mut app,
            "Test",
            vec![action(
                "Restricted",
                &[(
                    "command.batch",
                    json!({"commands": [
                        {"command": "document.save", "params": {"path": path}, "fileAccess": false}
                    ]}),
                )],
            )],
        );
        app.ui.action_playback.speed = speed;
        assert!(play(&mut app, 0, 0).is_err(), "the snapshot keeps the step's refusal");
        assert!(!path.exists());
    }
}

#[test]
fn review_successful_restricted_dataset_playback() {
    let dir = vectorcraft_testkit::TempDir::new("action-restricted-image");
    let red = dir.join("red.png");
    let blue = dir.join("blue.png");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])).save(&red).unwrap();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255])).save(&blue).unwrap();
    for (restricted, outer) in [(false, false), (true, false), (true, true)] {
        for (speed, standalone) in
            [(PlaybackSpeed::Accelerated, false), (PlaybackSpeed::Accelerated, true), (PlaybackSpeed::Step, false), (PlaybackSpeed::Step, true)]
        {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({})).unwrap();
            let id = app.run("file.place", json!({"path": red})).unwrap()["ids"][0].as_u64().unwrap();
            app.run("variable.define", json!({"name": "Photo", "kind": "image"})).unwrap();
            app.run("variable.bind", json!({"variable": "Photo", "ids": [id]})).unwrap();
            app.run("dataset.new", json!({"name": "Blue", "values": {"Photo": blue}})).unwrap();
            app.ui.actions.replace(ActionList::new());
            push_set(
                &mut app,
                "Test",
                vec![action(
                    "Restricted",
                    &[(
                        "command.batch",
                        json!({"commands": [
            {"command": "dataset.select", "params": {"name": "Blue"}, "fileAccess": !restricted || outer}
        ], "fileAccess": !outer, "standalonePaints": standalone}),
                    )],
                )],
            );
            app.ui.action_playback.speed = speed;
            if restricted {
                app.session.script_frames = false;
                app.run("script.run", json!({"source": "app.doScript('Restricted', 'Test');", "name": "restriction-test.js"})).unwrap();
            }
            play(&mut app, 0, 0).unwrap();
            let doc = &app.session.active().unwrap().doc;
            let vectorcraft_doc::NodeKind::Image(placed) = &doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind else { panic!("image") };
            assert_eq!(placed.link.as_ref().unwrap().path, if restricted { red.to_string_lossy() } else { blue.to_string_lossy() });
        }
    }
}

#[test]
fn a_recorded_tab_switch_survives_a_missing_selection_in_panel_and_script_playback() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    app.run("file.new", json!({})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.ui.actions.replace(ActionList::new());
    let batch = json!({"commands": [
        {"command": "select.set", "params": {"ids": [999_999]}, "restoredSelection": true},
        {"command": "document.activate", "params": {"index": 1}}
    ]});
    push_set(&mut app, "Test", vec![action("Switch Tabs", &[("command.batch", batch)])]);

    play(&mut app, 0, 0).unwrap();
    assert_eq!(app.session.active_index(), Some(1));
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.session.script_frames = false;
    app.run("script.run", json!({"source": "app.doScript('Switch Tabs', 'Test');", "name": "switch-tabs.js"})).unwrap();
    assert_eq!(app.session.active_index(), Some(1));
}

#[test]
fn a_script_playing_a_recorded_drawing_keeps_its_explicit_new_art_paint() {
    use vectorcraft_doc::NodeId;

    for (script, keep_paint) in [(false, true), (true, true), (true, false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        app.run("appearance.setNewArtBasic", json!({"on": true})).unwrap();
        let rect = |x| json!({"x": x, "y": 20, "width": 30, "height": 25});
        let seed = app.run("shape.rectangle", rect(20)).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"ids": [seed], "color": "#c03020"})).unwrap();
        let original = app.session.active().unwrap().doc.node(NodeId(seed)).unwrap().appearance.fill().unwrap().paint.clone();

        let new_art = json!({"fill": {"color": "#2080c0"}});
        app.run("appearance.setNewArt", new_art.clone()).unwrap();
        let explicit = app.session.paint.fill.clone();
        assert_ne!(explicit, original);
        let batch = json!({"commands": [
            {"command": "shape.rectangle", "params": rect(70), "standalonePaints": true},
            {"command": "appearance.setNewArt", "params": new_art, "standalonePaints": true},
            {"command": "select.set", "params": {"ids": [seed]}, "standalonePaints": true,
                "restoredSelection": true, "keepNewArtPaints": keep_paint}
        ]});
        app.ui.actions.replace(ActionList::new());
        push_set(&mut app, "Test", vec![action("Draw", &[("command.batch", batch)])]);

        if script {
            app.session.script_frames = false;
            app.run("script.run", json!({"source": "app.doScript('Draw', 'Test');", "name": "draw.js"})).unwrap();
        } else {
            play(&mut app, 0, 0).unwrap();
        }
        assert_eq!(app.session.active().unwrap().selection.objects, [NodeId(seed)]);
        let next = app.run("shape.rectangle", rect(120)).unwrap()["id"].as_u64().unwrap();
        let fill = &app.session.active().unwrap().doc.node(NodeId(next)).unwrap().appearance.fill().unwrap().paint;
        assert_eq!(*fill, if keep_paint { explicit } else { original }, "script={script}");
    }
}

#[test]
fn review_playback_rejects_malformed_outer_options_before_saving() {
    for key in ["fileAccess", "requireSavePath", "standalonePaints"] {
        for speed in [PlaybackSpeed::Accelerated, PlaybackSpeed::Step] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({})).unwrap();
            let dir = vectorcraft_testkit::TempDir::new("action-options-preflight");
            let path = dir.join("forbidden.vectorcraft");
            app.ui.actions.replace(ActionList::new());
            push_set(
                &mut app,
                "Test",
                vec![action(
                    "Invalid",
                    &[(
                        "command.batch",
                        json!({key: "invalid", "commands": [
                            {"command": "document.save", "params": {"path": path}}
                        ]}),
                    )],
                )],
            );
            app.ui.action_playback.speed = speed;
            assert!(play(&mut app, 0, 0).is_err());
            assert!(!path.exists(), "malformed inherited options run no save step");
        }
    }
}

/// Flattening a recorded batch must retain malformed step flags for preflight.
#[test]
fn malformed_step_options_survive_restrictive_batch_options() {
    for (key, restrictive) in [("fileAccess", false), ("requireSavePath", true)] {
        for speed in [PlaybackSpeed::Accelerated, PlaybackSpeed::Step] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({})).unwrap();
            let before = app.session.active().unwrap().doc.clone();
            app.ui.actions.replace(ActionList::new());
            push_set(
                &mut app,
                "Test",
                vec![action(
                    "Invalid",
                    &[(
                        "command.batch",
                        json!({key: restrictive, "commands": [
                            {"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 20, "height": 20}, key: "invalid"},
                            {"command": "shape.rectangle", "params": {"x": 30, "y": 0, "width": 20, "height": 20}}
                        ]}),
                    )],
                )],
            );
            app.ui.action_playback.speed = speed;
            assert!(play(&mut app, 0, 0).is_err(), "{key}: malformed step options must be refused");
            assert_eq!(app.session.active().unwrap().doc, before, "preflight runs no drawing step");
        }
    }
}
