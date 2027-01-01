use serde_json::json;

use super::*;

mod actionstudio;
pub(super) mod adjust;
mod appearance;
mod areafit;
mod assets_3d;
mod bboxrotate;
pub(crate) mod blendfidelity;
mod brushlib;
mod brushsym;
mod build;
mod canvas;
pub(super) mod clip;
mod clipboard;
mod clipflavours;
mod closed_documents;
mod cmdsplit;
mod colorcontrast;
mod colorize;
pub(super) mod colormgmt;
mod compound_shape;
mod compoundpaint;
pub(super) mod dcs;
mod document_close;
mod document_move;
mod draw2;
mod dynamic_symbols;
mod dynamic_text;
mod effect_inks;
mod envelope_edit;
pub(super) mod expand;
mod expand_incomplete_effects;
mod exportwork;
mod eyedropper;
mod file;
#[cfg(not(target_arch = "wasm32"))]
mod file_sets;
mod fileinfo;
mod flatten;
mod fontfiles;
mod freeform;
mod globaledit;
mod glyphbounds;
mod gradient;
mod halftone;
mod history_bookmarks;
mod history_document;
mod history_mem;
mod ids_without_selection;
mod inline;
mod interaction_commands;
mod journal;
pub(super) mod large_edits;
mod layers;
mod legacy_ai;
mod library;
mod library_notes;
mod library_text;
mod library_type;
mod link_paths;
mod link_size_limit;
mod linkfiles;
pub(super) mod links;
pub(super) mod linkspanel;
mod linkwatch;
mod liquify;
mod live;
pub(super) mod menucmds;
mod mesh_picks;
mod missing_links;
mod newdoc;
mod objexpand;
mod opacitymask;
pub(super) mod outlinestroke;
mod package;
#[cfg(not(target_arch = "wasm32"))]
mod packs;
mod paintopacity;
mod paintproxy;
mod panelcmds;
mod params;
mod params_cache;
mod pathfinder_effects;
mod pathlength;
mod pathops;
mod pattern;
mod pdfraster;
pub(super) mod persp_select;
mod perspgrid;
mod place;
mod placed_document;
mod plugin_events;
mod plugins;
mod prefs;
mod prefs_roots;
pub(super) mod previewbounds;
mod print;
mod printadvanced;
mod rastersettings;
mod recovery;
mod repeater;
mod saveoptions;
mod script_actions;
mod script_console;
mod script_dialogs;
mod script_dollar;
mod script_dom;
mod script_dom_images;
mod script_dom_paths;
mod script_dom_prefs;
mod script_dom_resources;
mod script_dom_tracing;
mod script_engine_names;
mod script_engines;
mod script_folder;
mod script_include;
mod script_io;
mod script_palettes;
mod script_print;
mod script_raster_capture;
mod script_run;
mod script_save_open;
mod script_screens;
mod script_styles;
mod script_swatch_colors;
mod script_tags;
mod script_text;
mod script_text_lists;
mod script_text_selection;
mod script_threads;
mod script_user_text;
mod script_xmp;
mod select_ids_first;
mod shaper;
mod shapetools;
mod step_subjects;
mod store;
mod stored_path;
mod swatchcmds;
mod swatches;
mod swatchlib;
mod symboledit;
mod textedit;
pub(super) mod textimport;
mod toolsettings;
mod transform_again_history;
mod transform_each_key;
mod trap_groups;
mod turn_direction;
mod turnedkeys;
mod typearea;
pub(super) mod typeclip;
mod typeedge;
mod typepath;
mod undo_during_drag;
mod variables;
mod vector_bevel;
mod xform;

include!("tests/support/shared/tests.rs");
include!("tests/support/shared/tagged_ink.rs");

/// An unknown command id or parameter key of 200,000 characters is answered without measuring
/// its distance to every id and key: it takes no more character comparisons than one of 20.
#[test]
fn a_long_unknown_command_id_is_answered_at_once() {
    use crate::cmd::params::DISTANCE_CELLS;
    let mut s = session();
    let mut compared = |id: &str| {
        DISTANCE_CELLS.set(0);
        assert!(matches!(s.execute(id, &json!({})), Err(EngineError::UnknownCommand(_))), "{}", id.len());
        let e = crate::check_params("file.new", &json!({ id: 1 })).unwrap_err();
        assert!(e.to_string().contains("the command takes:"), "{e}");
        DISTANCE_CELLS.get()
    };
    let short = compared(&"x".repeat(20));
    let long = compared(&"x".repeat(200_000));
    assert!(short > 0, "a 20-character id is measured against the ids near its length");
    assert!(long <= short, "200,000 characters: {long} comparisons, 20 characters: {short}");
}

/// `cmd::index` keeps a number that fits in a `usize` and reads a larger one (2^32 or more on a
/// 32-bit build) as `usize::MAX`.
#[test]
fn index_reads_a_number_past_usize_max_as_usize_max() {
    let past_u32 = u64::from(u32::MAX) + 1;
    #[cfg(target_pointer_width = "64")]
    let expected = 1usize << 32;
    #[cfg(not(target_pointer_width = "64"))]
    let expected = usize::MAX;
    assert_eq!(cmd::index(0), 0);
    assert_eq!(cmd::index(7), 7);
    assert_eq!(cmd::index(past_u32), expected);
    assert_eq!(cmd::index(u64::MAX), usize::MAX);
}

#[test]
fn the_command_index_keeps_the_first_spec_of_an_id() {
    let base = &command_specs()[0];
    let specs = [
        CommandSpec { id: "test.twice", label: "First", ..*base },
        CommandSpec { id: "test.once", ..*base },
        CommandSpec { id: "test.twice", label: "Second", ..*base },
    ];
    let index = crate::cmd::index_by_id(&specs);
    assert_eq!(index.len(), 2);
    assert!(index.get("test.twice").is_some_and(|c| std::ptr::eq(*c, &specs[0])));
    assert!(index.get("test.once").is_some_and(|c| std::ptr::eq(*c, &specs[1])));
    assert!(!index.contains_key("test.none"));
}

#[test]
fn object_mosaic_square_count_is_the_nearest_whole_count() {
    use crate::cmd::menucmds::mosaic_square_count;
    assert_eq!(mosaic_square_count(10, 100.0, 50.0, 0.0, 0.0), 5);
    assert_eq!(mosaic_square_count(3, 100.0, 50.0, 0.0, 0.0), 2);
    assert_eq!(mosaic_square_count(0, 100.0, 50.0, 0.0, 0.0), 1);
    assert_eq!(mosaic_square_count(10, 0.0, 50.0, 0.0, 0.0), 1);
    assert_eq!(mosaic_square_count(1000, 1.0, 1000.0, 0.0, 0.0), 1000);
    // Spacing wider than a cell leaves 10% of it, on either side.
    assert_eq!(mosaic_square_count(10, 100.0, 50.0, 50.0, 0.0), 50);
    // 10 columns of 1 pt tiles (9 pt gaps) over 100 pt; rows 100 pt apart are capped too, so 10 rows draw 1 pt.
    assert_eq!(mosaic_square_count(10, 100.0, 100.0, 9.0, 100.0), 10);
    // 15 pt tiles over 50 pt: 3 rows draw 16.7 pt and 4 rows 12.5 pt, so 3.
    assert_eq!(mosaic_square_count(1, 15.0, 50.0, 0.0, 0.0), 3);
}

#[test]
fn a_panicking_command_rolls_back_instead_of_crashing() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 50.0);
    let before = s.doc().unwrap().doc.clone();
    let undo_steps = s.doc().unwrap().history.undo.len();
    // A bug halfway through a command: the document was already changed in place, inside a
    // nested command.
    let r = s.run_guarded("test.panic", |s| {
        let st = s.doc_mut()?;
        Arc::make_mut(&mut st.doc).remove(a)?;
        st.selection = Selection::default();
        s.run_nested(|_| panic!("boom"))
    });
    match r {
        Err(EngineError::Internal { cmd, msg }) => assert_eq!((cmd.as_str(), msg.as_str()), ("test.panic", "boom")),
        other => panic!("expected an internal error, got {other:?}"),
    }
    let st = s.doc().unwrap();
    assert!(Arc::ptr_eq(&st.doc, &before), "document rolled back");
    assert_eq!(st.selection.objects, vec![a]);
    assert_eq!(st.history.undo.len(), undo_steps);
    assert_eq!(s.depth, 0);
    // The session keeps working (and journaling top-level commands).
    let b = rect(&mut s, 200.0, 10.0, 50.0, 50.0);
    assert!(s.doc().unwrap().doc.node(b).is_some());
    assert_eq!(s.journal.last().map(|j| j.0.as_str()), Some("shape.rectangle"));
}

/// A command that recorded an undo step and then panicked leaves Undo and Redo as they were.
#[test]
fn a_panic_after_an_edit_leaves_undo_and_redo_as_they_were() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 50.0);
    rect(&mut s, 200.0, 10.0, 50.0, 50.0);
    s.execute("edit.undo", &json!({})).unwrap();
    let (undo, redo) = (s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len());
    assert_eq!((undo, redo), (1, 1));
    let r = s.run_guarded("test.panic", |s| {
        s.execute("edit.clear", &json!({"ids": [a.0]}))?;
        s.run_nested(|_| panic!("boom"))
    });
    assert!(matches!(r, Err(EngineError::Internal { .. })));
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, redo));
    assert!(st.doc.node(a).is_some());
}

/// A panic rolls back every document the command touched, and the active one stays the same.
#[test]
fn a_panic_rolls_back_other_documents_and_keeps_the_active_one() {
    let mut s = session();
    let first = rect(&mut s, 10.0, 10.0, 100.0, 50.0);
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let second = rect(&mut s, 40.0, 10.0, 20.0, 20.0);
    let second_uid = s.doc().unwrap().uid;
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let first_uid = s.doc().unwrap().uid;
    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
    let picks = s.draw_mode_picks;
    // Give the other document a parked target eligible to resume on the same mode pick.
    let second_left = Some((second, picks));
    s.docs[1].draw_inside_left = second_left;
    let second_before = s.docs[1].doc.clone();
    let steps = s.docs[1].history.undo.len();
    let r = s.run_guarded("test.panic", |s| {
        s.execute("document.activate", &json!({"index": 1}))?;
        assert_eq!(s.doc()?.uid, second_uid);
        assert_eq!((s.draw_mode, s.draw_inside), (DrawMode::Inside, Some(second)));
        assert_eq!(s.docs[0].draw_inside_left, Some((first, picks)));
        assert_eq!(s.doc()?.draw_inside_left, None);
        s.execute("view.drawMode", &json!({"mode": "normal"}))?;
        let st = s.doc_mut()?;
        st.history.undo.clear();
        Arc::make_mut(&mut st.doc).remove(second)?;
        s.run_nested(|_| panic!("boom"))
    });
    match r {
        Err(EngineError::Internal { cmd, msg }) => assert_eq!((cmd.as_str(), msg.as_str()), ("test.panic", "boom")),
        other => panic!("expected an internal error, got {other:?}"),
    }
    assert!(Arc::ptr_eq(&s.docs[1].doc, &second_before));
    assert_eq!(s.docs[1].history.undo.len(), steps);
    assert_eq!(s.doc().unwrap().uid, first_uid);
    assert_eq!((s.draw_mode, s.draw_inside), (DrawMode::Inside, Some(first)));
    assert_eq!(s.draw_mode_picks, picks);
    assert_eq!(s.doc().unwrap().draw_inside_left, None);
    assert_eq!(s.docs[1].draw_inside_left, second_left);
}

/// A document opened by a command stays open after the command panics, and its parked Draw
/// Inside target is cleared so a later Draw Normal pick cannot bring it back on activation.
#[test]
fn a_panic_clears_draw_inside_parked_in_a_new_document() {
    let mut s = session();
    let r = s.run_guarded("test.panic", |s| {
        s.execute("file.new", &json!({"width": 400, "height": 400}))?;
        let target = rect(s, 10.0, 10.0, 20.0, 20.0);
        s.execute("select.set", &json!({"ids": [target.0]}))?;
        s.execute("view.drawMode", &json!({"mode": "inside"}))?;
        s.execute("document.activate", &json!({"index": 0}))?;
        assert_eq!(s.docs[1].draw_inside_left, Some((target, s.draw_mode_picks)));
        s.run_nested(|_| panic!("boom"))
    });
    match r {
        Err(EngineError::Internal { cmd, msg }) => assert_eq!((cmd.as_str(), msg.as_str()), ("test.panic", "boom")),
        other => panic!("expected an internal error, got {other:?}"),
    }
    assert_eq!(s.docs.len(), 2);
    assert_eq!(s.docs[1].draw_inside_left, None);
    s.execute("view.drawMode", &json!({"mode": "normal"})).unwrap();
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    assert_eq!((s.draw_mode, s.draw_inside), (DrawMode::Normal, None));
}

/// When a command closes the active document and then panics, the closed tab stays closed and
/// the fallback tab resumes Draw Inside on its parked target.
#[test]
fn a_panic_resumes_draw_inside_on_the_fallback_document() {
    let mut s = session();
    let first_uid = s.doc().unwrap().uid;
    let target = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    assert_eq!(s.active, Some(1));
    assert_eq!(s.docs[0].draw_inside_left, Some((target, s.draw_mode_picks)));

    let r = s.run_guarded("test.panic", |s| {
        s.execute("file.close", &json!({}))?;
        assert_eq!(s.doc()?.uid, first_uid);
        assert_eq!((s.draw_mode, s.draw_inside), (DrawMode::Inside, Some(target)));
        s.run_nested(|_| panic!("boom"))
    });
    match r {
        Err(EngineError::Internal { cmd, msg }) => assert_eq!((cmd.as_str(), msg.as_str()), ("test.panic", "boom")),
        other => panic!("expected an internal error, got {other:?}"),
    }
    assert_eq!(s.docs.len(), 1);
    assert_eq!(s.doc().unwrap().uid, first_uid);
    assert_eq!((s.draw_mode, s.draw_inside), (DrawMode::Inside, Some(target)));
    assert_eq!(s.doc().unwrap().draw_inside_left, None);
}

/// When a command closes the document in Draw Inside and then panics, the closed document stays
/// closed and Draw Inside ends: the object with the same id in the document left in front is not
/// drawn into.
#[test]
fn a_panic_discards_draw_inside_when_its_document_stays_closed() {
    let mut s = session();
    let first_uid = s.doc().unwrap().uid;
    let first = rect(&mut s, 10.0, 10.0, 100.0, 100.0);
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let target = rect(&mut s, 10.0, 10.0, 100.0, 100.0);
    assert_eq!(first, target);
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();

    let r = s.run_guarded("test.panic", |s| {
        s.execute("file.close", &json!({}))?;
        s.run_nested(|_| panic!("boom"))
    });
    match r {
        Err(EngineError::Internal { cmd, msg }) => assert_eq!((cmd.as_str(), msg.as_str()), ("test.panic", "boom")),
        other => panic!("expected an internal error, got {other:?}"),
    }
    assert_eq!(s.docs.len(), 1);
    assert_eq!(s.doc().unwrap().uid, first_uid);
    assert_eq!((s.draw_mode, s.draw_inside), (DrawMode::Normal, None));
    let shape = rect(&mut s, 20.0, 20.0, 40.0, 40.0);
    let d = &s.doc().unwrap().doc;
    assert!(d.parent_of(shape).and_then(|p| d.node(p)).is_some_and(|p| p.is_layer()));
    assert!(matches!(d.node(first).unwrap().kind, NodeKind::Path { clipping: false, .. }));
}

/// `command.batch` with `discard: true` runs its steps on the preview and cancels them: the document
/// and its undo history stay as they were, and the clipboard keeps what a step copied.
#[test]
fn a_discarding_batch_keeps_the_clipboard_and_puts_the_document_back() {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 40.0, 40.0);
    let (doc, history) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let discard = |steps: Value| {
        json!({
            "discard": true, "preview": {"command": "object.move", "params": {"dx": 10, "dy": 0}},
            "commands": steps
        })
    };
    let copy = json!([{"command": "object.move", "params": {"dx": 0, "dy": 15}}, {"command": "edit.copy"}]);
    s.execute("command.batch", &discard(copy)).unwrap();
    assert_eq!(s.doc().unwrap().doc, doc, "the steps' edits are undone");
    assert_eq!(s.doc().unwrap().history.undo.len(), history, "no undo step is added");
    assert_eq!(
        s.journal.since(0).last().unwrap().1,
        discard(json!([{"command": "object.move", "params": {"dx": 0, "dy": 15}}, {"command": "edit.copy"}]))
    );
    let pasted = s.execute("edit.paste", &json!({"dx": 0, "dy": 0})).unwrap();
    let id = NodeId(pasted["ids"][0].as_u64().unwrap());
    let bounds = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert_eq!((bounds.x0, bounds.y0), (20.0, 25.0), "the copy holds the object as the preview and the steps left it");
    for (params, error) in [
        (json!({"discard": true, "commands": []}), "requires a nonempty `commands`"),
        (json!({"discard": 1, "commands": [{"command": "edit.copy"}]}), "`discard` must be true or false"),
        (json!({"preview": {"command": "edit.copy"}, "commands": [{"command": "edit.copy"}]}), "`preview` requires `discard: true`"),
        (discard(json!([{"command": "edit.undoGroup.begin"}])), "is not a step of a batch with `discard: true`"),
        (
            discard(json!([{"command": "shape.drawTrail", "params": {"commands": [
                {"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 40, "height": 40}}
            ]}}])),
            "`shape.drawTrail` is not a step of a batch with `discard: true`",
        ),
        (
            discard(json!([{"command": "plugin.panelEvent", "params": {"id": "panel", "event": {"type": "click", "target": "go"}}}])),
            "`plugin.panelEvent` is not a step of a batch with `discard: true`",
        ),
        (
            json!({"discard": true, "preview": {"command": "edit.undoGroup.end", "params": {"cancel": true}}, "commands": [{"command": "edit.copy"}]}),
            "is not the preview of a batch with `discard: true`",
        ),
        (
            json!({
                "discard": true, "preview": {"command": "command.batch", "params": {"commands": [{"command": "edit.undoGroup.end"}]}},
                "commands": [{"command": "edit.copy"}]
            }),
            "`edit.undoGroup.end` is not the preview of a batch with `discard: true`",
        ),
        (discard(json!([{"command": "view.drawMode", "params": {"mode": "behind"}}, {"command": "file.new"}])), "cannot switch documents"),
        (
            discard(json!([{"command": "paint.setFill", "params": {"color": "#ff0000", "defaultsOnly": true}}, {"command": "file.new"}])),
            "cannot switch documents",
        ),
        (discard(json!([{"command": "edit.clearHistory"}])), "it ended the preview it ran in"),
        (
            json!({
                "discard": true,
                "preview": {"command": "command.batch", "params": {"commands": [
                    {"command": "edit.clearHistory"}, {"command": "object.move", "params": {"dx": 5, "dy": 0}}
                ]}},
                "commands": [{"command": "edit.copy"}]
            }),
            "the preview `command.batch` ended the preview it ran in",
        ),
        (
            json!({"discard": true, "requireSavePath": true, "commands": [{"command": "document.save"}]}),
            "the document has no file of its own to save to",
        ),
        (discard(json!([{"command": "view.capsLock", "params": {"on": true}}, {"command": "file.new"}])), "cannot switch documents"),
        (json!({"discard": true, "artboard": 0, "commands": [{"command": "edit.copy"}]}), "`artboard` is not accepted with `discard: true`"),
    ] {
        let state = |s: &Session| {
            let (draw_mode, picks) = (s.draw_mode, s.draw_mode_picks);
            (
                s.docs.len(),
                s.doc().unwrap().doc.clone(),
                s.doc().unwrap().history.undo.len(),
                s.journal.len(),
                s.paint.clone(),
                s.caps_lock,
                draw_mode,
                picks,
            )
        };
        let before = state(&s);
        let e = s.execute("command.batch", &params).unwrap_err().to_string();
        assert!(e.contains(error), "{params}: {e}");
        assert_eq!(state(&s), before, "{params}: nothing changes");
    }
    // The entry records what a step took from the preferences, as a batch's own steps do.
    let arc = json!([{"command": "shape.arc", "params": {"x1": 0, "y1": 0, "x2": 50, "y2": 50}}, {"command": "edit.copy"}]);
    s.execute("command.batch", &discard(arc)).unwrap();
    let (_, entry) = s.journal.since(0).last().unwrap();
    assert!(entry["commands"][0]["params"].get("easeEnds").is_some(), "{entry}");
    // So does the preview.
    let previewed = json!({
        "discard": true, "preview": {"command": "shape.arc", "params": {"x1": 0, "y1": 0, "x2": 50, "y2": 50}},
        "commands": [{"command": "edit.copy"}]
    });
    s.execute("command.batch", &previewed).unwrap();
    let (_, entry) = s.journal.since(0).last().unwrap();
    assert!(entry["preview"]["params"].get("easeEnds").is_some(), "{entry}");
}

/// Canceling a preview puts back the Caps Lock state from before it, also when the journal plays, unless a
/// call outside the preview set it since.
#[test]
fn a_canceled_preview_puts_back_the_caps_lock_state() {
    let caps = |on: bool| json!({"commands": [{"command": "view.capsLock", "params": {"on": on}}]});
    for start in [false, true] {
        for ending in ["cancel", "commit", "call", "scope"] {
            let mut s = session();
            s.execute("view.capsLock", &json!({"on": start})).unwrap();
            let group = ending == "scope";
            if group {
                s.begin_undo_group();
                rect(&mut s, 10.0, 10.0, 40.0, 40.0);
            }
            s.begin_interaction("Caps Lock").unwrap();
            s.preview("command.batch", &caps(!start)).unwrap();
            s.preview("command.batch", &caps(!start)).unwrap();
            assert_eq!(s.caps_lock, !start, "the preview shows its state");
            match ending {
                "cancel" => s.cancel_interaction().unwrap(),
                "commit" => s.commit_interaction().unwrap(),
                "call" => {
                    s.execute("view.capsLock", &json!({"on": !start})).unwrap();
                    s.cancel_interaction().unwrap();
                }
                _ => {
                    s.end_undo_group(true);
                }
            }
            let back = matches!(ending, "cancel" | "scope");
            assert_eq!(s.caps_lock, if back { start } else { !start }, "{ending} from {start}");
        }
    }
}

/// Scope rollback restores tentative defaults without bringing back the preview's obsolete document.
#[test]
fn scope_restoration_cleans_up_tentative_paints() {
    for joined in [false, true] {
        for ending in ["cancel", "accept", "failed preview"] {
            let mut s = session();
            s.prefs.new_art_basic = true;
            rect(&mut s, 10.0, 10.0, 40.0, 40.0);
            let original = s.doc().unwrap().doc.clone();
            let paint = s.paint.clone();
            if joined {
                s.begin_undo_group();
            }
            let scope = s.begin_undo_scope().unwrap();
            s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
            s.begin_interaction("Fill").unwrap();
            s.preview("paint.setFill", &json!({"color": "#ff0000", "defaultsOnly": true})).unwrap();
            assert_ne!(s.paint.fill, paint.fill, "the preview changes the new-art fill");
            if ending == "failed preview" {
                assert!(s.preview("paint.setFill", &json!({"color": "invalid", "defaultsOnly": true})).is_err());
            }
            let identity = Arc::downgrade(&s.doc().unwrap().interaction.as_ref().unwrap().selection);
            s.end_undo_scope(scope, ending != "accept");
            if ending == "accept" {
                assert!(s.in_interaction(), "accepting the scope leaves the preview open");
                assert!(!s.doc().unwrap().was_canceled(&identity), "accepting records no cancellation");
                assert_ne!(s.paint.fill, paint.fill, "accepting keeps its tentative paint");
            } else {
                assert!(!s.in_interaction(), "canceling the scope discards its obsolete preview");
                let state = s.doc().unwrap();
                assert!(state.was_canceled(&identity), "scope rollback records the discarded preview's cancellation");
                assert_eq!(state.canceled_paints(&identity), Some((&paint.fill, &paint.stroke)), "the record retains the starting paints");
                assert_eq!(s.doc().unwrap().doc, original, "the scope baseline stays restored");
                assert_eq!(s.paint.fill, paint.fill, "scope cancellation restores the tentative fill");
                assert!(s.pending_paint.is_none(), "a discarded preview leaves no paint waiting to be remembered");
            }
            s.cancel_interaction().unwrap();
            assert!(s.doc().unwrap().was_canceled(&identity), "the final cancel keeps the cancellation identity");
            assert_eq!(s.paint.fill, paint.fill, "a late cancel keeps the original fill");
            if joined {
                s.end_undo_group(false);
            }
        }
    }
}

#[test]
fn review_copy_is_not_a_queued_preview() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 40.0, 40.0);
    let b = rect(&mut s, 80.0, 10.0, 40.0, 40.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.begin_interaction("Panel").unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let copies = s.copies;
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.execute("command.batch", &json!({"commands": []})).unwrap();
    assert_eq!(s.copies, copies, "settling does not execute Copy again");
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
}
