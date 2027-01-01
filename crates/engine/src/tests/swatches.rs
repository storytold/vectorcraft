//! Swatches: colour groups as first-class swatch homes (colour mode, spot plates, PDF, Document
//! Info), naming and kinds, Swatch Options edits reaching linked art, deleting, new swatches in
//! groups and colour groups made from artwork.

use serde_json::{Value, json};

use crate::*;

include!("support/swatches.rs");

#[test]
fn color_mode_ungrouped_skips_unchanged_paint_snapshot() {
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let before = s.paint.clone();
    run(&mut s, "file.documentColorMode", json!({"mode": "cmyk"}));
    assert_eq!(s.paint, before);
    assert!(s.doc().unwrap().history.undo.last().unwrap().color_mode_paints.is_none());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(doc(&s).color_mode, vectorcraft_doc::ColorMode::Rgb);
    assert_eq!(s.paint, before);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(doc(&s).color_mode, vectorcraft_doc::ColorMode::Cmyk);
    assert_eq!(s.paint, before);
}

#[test]
fn batch_preview_that_switches_documents_rolls_back_every_step() {
    let mut s = color_mode_preview_session(false);
    let before = s.paint.clone();
    let journal = s.journal.len();
    let docs = s.docs.len();
    let active = s.active;
    s.begin_interaction("Batch Preview").unwrap();
    let result = s.preview(
        "command.batch",
        &json!({"commands": [
            {"command": "file.documentColorMode", "params": {"mode": "cmyk"}},
            {"command": "file.new", "params": {"width": 100, "height": 100}}
        ]}),
    );
    assert!(result.is_err());
    assert_eq!(s.docs.len(), docs);
    assert_eq!(s.active, active);
    assert_eq!(doc(&s).color_mode, vectorcraft_doc::ColorMode::Rgb);
    assert_eq!(s.paint, before);
    s.cancel_interaction().unwrap();
    assert_eq!(s.journal.len(), journal);
}

#[test]
fn color_mode_preview_commit_converts_new_art_once_and_keeps_exact_history() {
    for selected in [false, true] {
        let mut s = color_mode_preview_session(selected);
        let before = s.paint.clone();
        let depth = s.doc().unwrap().history.undo.len();
        let mut expected = color_mode_preview_session(false);
        expected.paint = before.clone();
        run(&mut expected, "file.documentColorMode", json!({"mode":"cmyk", "grays":"black"}));
        // The template is intentionally independent from selected artwork.
        let after = expected.paint.clone();
        s.begin_interaction("Document Color Mode").unwrap();
        for grays in ["profile", "black", "profile", "black"] {
            s.preview("file.documentColorMode", &json!({"mode":"cmyk", "grays":grays})).unwrap();
            assert_eq!(s.paint, before, "preview must leave new-art paints tentative");
            assert_eq!(s.doc().unwrap().history.undo.len(), depth);
        }
        s.commit_interaction().unwrap();
        assert_eq!(s.paint, after);
        assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1);
        let e = s.doc().unwrap().history.undo.last().unwrap();
        assert_eq!(e.color_mode_paints, Some((before.clone(), after.clone())));
        let history_bytes = e.bytes;
        assert!(history_bytes >= 2 * std::mem::size_of::<vectorcraft_tools::PaintDefaults>());
        for _ in 0..3 {
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.paint, before);
            assert_eq!(doc(&s).color_mode, vectorcraft_doc::ColorMode::Rgb);
            assert_eq!(s.doc().unwrap().history.redo.last().unwrap().color_mode_paints, Some((before.clone(), after.clone())));
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(s.paint, after);
            assert_eq!(s.doc().unwrap().history.undo.last().unwrap().bytes, history_bytes);
        }
        s.commit_interaction().unwrap();
        assert_eq!(s.paint, after, "a second commit cannot convert twice");
    }
}

#[test]
fn color_mode_preview_commit_joins_paint_history_and_group_cancel_restores_it() {
    for cancel in [false, true] {
        let mut s = color_mode_preview_session(false);
        let before = s.paint.clone();
        let depth = s.doc().unwrap().history.undo.len();
        s.begin_undo_group();
        // Existing grouped metadata must keep its original snapshot when the preview commits.
        run(&mut s, "file.documentColorMode", json!({"mode":"cmyk"}));
        s.begin_interaction("Document Color Mode").unwrap();
        s.preview("object.convertDocumentColorMode", &json!({"mode":"rgb"})).unwrap();
        s.commit_interaction().unwrap();
        let after = s.paint.clone();
        let e = s.doc().unwrap().history.undo.last().unwrap();
        assert_eq!(e.color_mode_paints, Some((before.clone(), after.clone())));
        assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1);
        s.end_undo_group(cancel);
        if cancel {
            assert_eq!(s.paint, before);
            assert_eq!(s.doc().unwrap().history.undo.len(), depth);
        } else {
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.paint, before);
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(s.paint, after);
        }
    }
}

#[test]
fn failed_batches_restore_pending_swatch_renames_after_eviction() {
    let mut s = session();
    let uid = s.active().unwrap().uid;
    run(&mut s, "swatch.new", json!({"name": "Lagoon", "color": "#008080"}));
    run(&mut s, "swatch.edit", json!({"name": "Lagoon", "newName": "Ink 0 letter"}));
    let mut commands = Vec::new();
    for i in 0..=MAX_SWATCH_RENAMES {
        commands.push(json!({"command": "swatch.edit", "params": {"name": format!("Ink {i} letter"), "newName": format!("Ink {} letter", i + 1)}}));
    }
    commands.push(json!({"command": "command.batch", "params": {"commands": []}}));
    assert!(s.execute("command.batch", &json!({"commands": commands})).is_err());
    assert!(doc(&s).swatch("Ink 0 letter").is_some());
    assert_eq!(s.take_swatch_renames(), vec![(uid, "Lagoon".to_owned(), "Ink 0 letter".to_owned())]);
    commands.pop();
    run(&mut s, "command.batch", json!({"commands": commands}));
    let renames = s.take_swatch_renames();
    let expected: Vec<_> = (1..=MAX_SWATCH_RENAMES).map(|i| (uid, format!("Ink {i} letter"), format!("Ink {} letter", i + 1))).collect();
    assert_eq!(renames, expected, "only the newest renames remain, in order");
}

/// Squashing commands must keep the same ordered identity delivery as an undo group.
#[test]
fn swatch_history_squash_keeps_ordered_identity_edits() {
    for delete in [false, true] {
        let mut s = session();
        s.execute("swatch.new", &json!({"name": "Ink", "color": "#0066cc", "spot": true})).unwrap();
        s.subscribe_swatch_changes();
        let from = s.doc().unwrap().history.undo.len();
        s.execute("swatch.edit", &json!({"name": "Ink", "newName": "Middle"})).unwrap();
        s.execute("swatch.edit", &json!({"name": "Middle", "newName": "Final"})).unwrap();
        if delete {
            s.execute("swatch.delete", &json!({"name": "Final"})).unwrap();
            s.execute("swatch.new", &json!({"name": "Ink", "color": "#cc2200", "spot": true})).unwrap();
        }
        let expected: Vec<_> = s.doc().unwrap().history.undo.iter().skip(from).flat_map(|e| e.swatch_edits.clone()).collect();
        crate::cmd::menucmds::squash(&mut s, from, "Palette");
        s.take_swatch_notifications();
        for undo in [true, false] {
            s.execute(if undo { "edit.undo" } else { "edit.redo" }, &json!({})).unwrap();
            let (changes, lost) = s.take_swatch_notifications();
            let edits: Vec<_> = changes.into_iter().map(|c| c.edit).collect();
            let want = if undo { expected.iter().rev().map(|e| e.reversed()).collect() } else { expected.clone() };
            assert_eq!(edits, want, "delete {delete}, undo {undo}");
            assert!(!lost);
        }
    }
}

/// Preview identities precede commands that use them; rollback reverses only delivered edits.
#[test]
fn swatch_delivery_tracks_commands_during_previews() {
    use crate::swatch_state::SwatchEdit;
    for renamed in [false, true] {
        for command in ["none", "delete", "rename"] {
            for ending in ["cancel", "replace", "failed replacement", "commit"] {
                let mut s = session();
                run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0066cc"}));
                s.subscribe_swatch_changes();
                s.begin_interaction("Palette").unwrap();
                let name = if renamed { "Preview" } else { "Ink" };
                s.preview("swatch.edit", &json!({"name": "Ink", "newName": name, "color": "#00ff00"})).unwrap();
                // A command with no identity edits must not expose a tentative rename.
                run(&mut s, "swatch.edit", json!({"name": name, "color": "#112233"}));
                assert!(s.take_swatch_changes().is_empty());
                match command {
                    "delete" => {
                        run(&mut s, "swatch.delete", json!({"name": name}));
                    }
                    "rename" => {
                        run(&mut s, "swatch.edit", json!({"name": name, "newName": "Final"}));
                    }
                    _ => {}
                }
                let forward: Vec<_> = s.take_swatch_changes().into_iter().map(|c| c.edit).collect();
                let delivered = command != "none";
                assert_eq!(forward.len(), if delivered { 1 + usize::from(renamed) } else { 0 });
                if delivered && renamed {
                    assert_eq!(forward[0], SwatchEdit::Rename { from: "Ink".into(), to: "Preview".into() });
                }
                if command == "rename" {
                    assert_eq!(forward.last(), Some(&SwatchEdit::Rename { from: name.into(), to: "Final".into() }));
                }
                match ending {
                    "cancel" => s.cancel_interaction().unwrap(),
                    "replace" => {
                        s.preview("swatch.edit", &json!({"name": "Ink", "color": "#ff0000"})).unwrap();
                    }
                    "failed replacement" => {
                        assert!(s.preview("swatch.edit", &json!({"name": "Missing", "color": "#ff0000"})).is_err());
                    }
                    _ => s.commit_interaction().unwrap(),
                }
                let changes: Vec<_> = s.take_swatch_changes().into_iter().map(|c| c.edit).collect();
                if ending == "commit" {
                    let expected = if renamed && !delivered { vec![SwatchEdit::Rename { from: "Ink".into(), to: "Preview".into() }] } else { vec![] };
                    assert_eq!(changes, expected);
                    let final_name = if command == "rename" { "Final" } else { name };
                    assert_eq!(doc(&s).swatch(final_name).is_none(), command == "delete");
                } else {
                    assert!(doc(&s).swatch("Ink").is_some());
                    assert_eq!(changes, forward.iter().rev().map(|e| e.reversed()).collect::<Vec<_>>(), "{ending}, {command}, renamed {renamed}");
                    s.cancel_interaction().unwrap();
                    assert!(s.take_swatch_changes().is_empty());
                }
            }
        }
    }
}

#[test]
fn make_gradient_from_swatches_creates_even_stops_and_preserves_links() {
    use vectorcraft_color::{GradientKind, Paint};
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Plain Red", "color": "#ff0000"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Global Blue", "color": "#0000ff", "global": true})).unwrap();
    s.execute("swatch.new", &json!({"name": "Blue Tint", "swatch": "Global Blue", "tint": 40})).unwrap();

    // Validation errors: fewer than 2, missing, reserved, non-solid.
    assert!(s.execute("swatch.makeGradient", &json!({"names": ["Plain Red"]})).is_err());
    assert!(s.execute("swatch.makeGradient", &json!({"names": ["Plain Red", "Missing"]})).is_err());
    assert!(s.execute("swatch.makeGradient", &json!({"names": ["Plain Red", "[None]"]})).is_err());
    assert!(s.execute("swatch.makeGradient", &json!({"names": ["Plain Red", "White, Black"]})).is_err());

    let undo = s.doc().unwrap().history.undo.len();
    let res = s.execute("swatch.makeGradient", &json!({"names": ["Plain Red", "Global Blue", "Blue Tint"], "name": "Tri"})).unwrap();
    assert_eq!(res, json!({"name": "Tri", "stops": 3}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);

    let sw = doc(&s).swatch("Tri").expect("created gradient swatch");
    let Paint::Gradient(gp) = &sw.paint else { panic!("expected gradient paint, got {:?}", sw.paint) };
    assert_eq!(gp.gradient.kind, GradientKind::Linear);
    let stops = &gp.gradient.stops;
    assert_eq!(stops.len(), 3);
    assert!((stops[0].offset - 0.0).abs() < 1e-6 && stops[0].swatch.is_none());
    assert!((stops[1].offset - 0.5).abs() < 1e-6 && stops[1].swatch.as_deref() == Some("Global Blue") && (stops[1].tint - 1.0).abs() < 1e-6);
    assert!((stops[2].offset - 1.0).abs() < 1e-6 && stops[2].swatch.as_deref() == Some("Global Blue") && (stops[2].tint - 0.4).abs() < 1e-4);

    // Omitting name assigns a numbered default name matching swatch.new.
    let res2 = s.execute("swatch.makeGradient", &json!({"names": ["Plain Red", "Global Blue"]})).unwrap();
    assert_eq!(res2["name"], "New Gradient Swatch 1");
    assert_eq!(res2["stops"], 2);
    let res3 = s.execute("swatch.makeGradient", &json!({"names": ["Global Blue", "Plain Red"]})).unwrap();
    assert_eq!(res3["name"], "New Gradient Swatch 2");

    // Undo removes the last created swatch cleanly.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(doc(&s).swatch("New Gradient Swatch 2").is_none());
    assert!(doc(&s).swatch("Tri").is_some());

    // A tint whose base was deleted with unlink: false keeps its stored colour, link and tint;
    // reusing that base name with a non-global solid does not replace the tint's colour.
    let stored = doc(&s).swatch("Blue Tint").unwrap().paint.color().unwrap();
    s.execute("swatch.delete", &json!({"name": "Global Blue", "unlink": false})).unwrap();
    let res4 = s.execute("swatch.makeGradient", &json!({"names": ["Plain Red", "Blue Tint"], "name": "Orphan"})).unwrap();
    assert_eq!(res4, json!({"name": "Orphan", "stops": 2}));
    let Paint::Gradient(gp4) = &doc(&s).swatch("Orphan").unwrap().paint else { panic!("expected gradient paint") };
    assert_eq!(gp4.gradient.stops[1].color, stored);
    assert_eq!(gp4.gradient.stops[1].swatch.as_deref(), Some("Global Blue"));
    assert!((gp4.gradient.stops[1].tint - 0.4).abs() < 1e-4);

    s.execute("swatch.new", &json!({"name": "Global Blue", "color": "#00ff00", "global": false})).unwrap();
    let res5 = s.execute("swatch.makeGradient", &json!({"names": ["Plain Red", "Blue Tint"], "name": "Reused"})).unwrap();
    assert_eq!(res5, json!({"name": "Reused", "stops": 2}));
    let Paint::Gradient(gp5) = &doc(&s).swatch("Reused").unwrap().paint else { panic!("expected gradient paint") };
    assert_eq!(gp5.gradient.stops[1].color, stored);
    assert_eq!(gp5.gradient.stops[1].swatch.as_deref(), Some("Global Blue"));
    assert!((gp5.gradient.stops[1].tint - 0.4).abs() < 1e-4);
}
