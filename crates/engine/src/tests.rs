use serde_json::json;

use super::*;
use craft_geom::Point;
use vectorcraft_tools::{PointerEvent, PointerKind, ToolKey};

mod actionset;
pub(super) mod adjust;
mod ai_open_path;
mod ai_perspective;
mod anchor_edit_work;
mod appearance;
mod areafit;
mod arrowheads;
mod assets;
mod assets_3d;
mod attributes;
mod bboxrotate;
mod bevels;
pub(crate) mod blendfidelity;
mod blendopts;
mod blendpaint;
mod blendspine;
mod bristle_strokes;
mod brushlib;
mod brushsym;
mod build;
mod cancel;
mod canvas;
mod caret_kerning;
mod charstroke;
mod circle_through;
pub(super) mod clip;
mod clipboard;
mod clipflavours;
mod clippaint;
mod cmdsplit;
mod cmykflatten;
mod colorcontrast;
mod colorguide;
mod colorguidelib;
mod colorize;
pub(super) mod colormgmt;
mod colorthemes;
mod colourfonts;
mod compare;
mod compound_path_holes;
mod compound_shape;
mod compoundpaint;
mod constrain_new;
mod constrain_tools;
mod containers;
mod css;
mod curvature_circle;
mod cut;
mod cutjob;
mod dashalign;
pub(super) mod dcs;
mod delete_keeps_joined;
mod distort;
mod docsetup;
mod document_close;
mod document_move;
mod docx_backgrounds;
mod docx_headers;
mod docx_merged_cells;
mod docx_notes;
mod docx_picture_bullets;
mod docx_picture_opacity;
mod docx_pictures;
mod docx_shape_fills;
mod docx_shape_text;
mod docx_symbols;
mod docx_theme_fills;
mod double_click_adds_anchor;
mod drag_tool_switch;
mod draw2;
mod dynamic_symbols;
mod dynamic_text;
mod ease_arc_ends;
mod editcolors;
mod effectedit;
mod emptytype;
mod envelope;
mod envelope_distort;
mod envelope_edit;
mod escape_during_drag;
pub(super) mod expand;
mod expand_incomplete_effects;
mod expand_own_effects;
mod expand_symbols;
mod eyedropper;
mod file;
mod fileinfo;
mod fill_area;
mod flatpresets;
mod flatpreview;
mod flatten;
mod flatten_placed_type;
mod focal;
mod fontfiles;
mod fontlist;
mod freeform;
mod globaledit;
mod glyphbounds;
mod gradient;
mod gradpanel;
mod gradpresets;
mod gradspan;
mod guide_clipboard;
mod halftone;
mod history_bookmarks;
mod history_document;
mod history_mem;
mod ids_without_selection;
mod inline;
mod interaction_commands;
mod interactivity;
mod interpolate_handles;
mod intertwine;
mod isolation_removed;
mod isolation_scope;
mod journal;
mod keep_handle_angles;
mod keyanchor;
mod keyguide;
mod knockout;
mod labspots;
pub(super) mod large_edits;
mod layerclip;
mod layers;
mod legacy_ai;
mod library;
mod library_notes;
mod library_roots;
mod library_text;
mod library_type;
mod link_paths;
mod linked_stops;
mod linkfiles;
pub(super) mod links;
pub(super) mod linkspanel;
mod linkwatch;
mod liquify;
mod live;
mod live_ellipse_anchors;
mod livecorners;
#[cfg(not(target_arch = "wasm32"))]
mod lossy_exports;
mod maskview;
pub(super) mod menucmds;
mod mesh_picks;
mod missing_links;
mod moved;
mod nativefile;
mod newart;
mod newdoc;
mod newtype;
mod objects_on_path;
mod objexpand;
mod offset_groups;
mod opacitymask;
mod open_path_fills;
mod outlineobject;
pub(super) mod outlinestroke;
mod outside_align;
mod overprint;
mod package;
#[cfg(not(target_arch = "wasm32"))]
mod packs;
mod paintbrush_click_dot;
mod paintbrush_pressure_status;
mod paintopacity;
mod paintproxy;
mod panelcmds;
mod paragraphs;
mod params;
mod params_cache;
mod path_menu_enabled;
mod pathfinder_clip;
mod pathfinder_effects;
mod pathlength;
mod pathops;
mod pathtype;
mod pattern;
mod pdffidelity;
mod pdfmarks;
mod pdfpresets;
mod pdfraster;
mod persp_infer;
mod persp_planes;
pub(super) mod persp_select;
mod persp_text;
mod perspgrid;
mod pixelalign;
mod place;
mod placed_document;
#[cfg(not(target_arch = "wasm32"))]
mod plugin_archives;
mod plugin_events;
mod plugin_files;
mod plugin_tools;
mod plugins;
mod prefs;
mod prefs_file;
mod prefs_roots;
mod previewbounds;
mod print;
mod printadvanced;
mod printppd;
mod printpresets;
mod printpreview;
mod printps;
mod printtiling;
mod proxyitems;
mod puppetwarp;
mod push_together;
mod quickpen;
mod rasterfilters;
mod rastersettings;
mod recolor;
mod recovery;
mod reflecthit;
mod registration;
mod repeat_edit;
mod repeater;
mod save;
mod saveoptions;
mod scale_symbol_art_strokes;
mod scalestrokes;
mod script_actions;
mod script_console;
mod script_dialogs;
mod script_dollar;
mod script_dom;
mod script_dom_defaults;
mod script_dom_images;
mod script_dom_item_settings;
mod script_dom_paths;
mod script_dom_perspective;
mod script_dom_prefs;
mod script_dom_resources;
mod script_dom_tracing;
mod script_dom_transform;
mod script_engines;
mod script_folder;
mod script_include;
mod script_io;
mod script_modules;
mod script_palettes;
mod script_plugins;
mod script_print;
mod script_raster_capture;
mod script_run;
mod script_save_open;
mod script_screens;
mod script_scriptui;
mod script_styles;
mod script_tags;
mod script_text;
mod script_text_lists;
mod script_text_selection;
mod script_threads;
mod script_user_text;
mod script_variables;
mod script_workspaces;
mod script_xmp;
mod scripts;
mod segment_nudge;
mod select_effects;
mod select_ids_first;
mod shaper;
mod shapetools;
mod shortcutset;
mod simplify_part;
mod slices;
mod smartguides;
mod smooth_path;
mod spelling;
mod splitkeys;
mod step_subjects;
mod store;
mod stored_path;
mod strokegeom;
mod strokegradient;
mod strokereach;
mod strokeux;
mod stylelib;
mod stylelib_brushes;
mod stylepanel;
mod styles;
mod svgfilter;
mod swatchcmds;
mod swatches;
mod swatchlib;
mod symbol_nine_slice;
mod symbolbounds;
mod symboledit;
mod symbolism_options;
mod symbolism_shift;
mod symbollib;
mod tangent_line;
mod targeting;
mod textcombos;
mod textedit;
pub(super) mod textimport;
mod three_point_arc;
mod tileedge;
mod tints;
mod toolsettings;
mod transform_again_history;
mod transformfx;
mod transparencygrid;
mod trap;
mod trap_groups;
mod turn_direction;
mod turnedkeys;
mod type_paste;
mod typearea;
pub(super) mod typeclip;
mod typeglyphbounds;
mod typepath;
mod typescale;
mod typeundo;
mod undo_during_drag;
mod ungroup_keeps_clips;
mod units;
mod unused_items;
mod variables;
mod warp_images;
mod webexport;
mod widthpoints;
mod widthprofiles;
mod widthtool;
mod xform;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

/// Takes the typing in progress back out of the document, leaving its edit to be applied when it is kept.
pub(crate) fn unapply_typing(s: &mut Session) {
    let st = s.active_mut().unwrap();
    let it = st.interaction.as_ref().unwrap();
    st.doc = it.doc.clone();
    st.revision = it.revision;
}

/// The active document's selected ruler guides, by their `guide.list` indexes.
pub(crate) fn selected_guides(s: &Session) -> Vec<usize> {
    let st = s.doc().unwrap();
    crate::cmd::guide_indexes(&st.doc, &st.selection.guides)
}

/// The active document's key guide, by its `guide.list` index.
pub(crate) fn key_guide(s: &Session) -> Option<usize> {
    let st = s.doc().unwrap();
    st.selection.key_guide.and_then(|k| crate::cmd::guide_indexes(&st.doc, &[k]).first().copied())
}

/// Runs the unit test `path` (`tests::newdoc::...`) again in a child process of the test binary
/// → whether this is that child. For a test that changes process-wide state the tests running
/// beside it read, such as the active color settings.
pub(crate) fn in_own_process(path: &str) -> bool {
    const CHILD: &str = "VECTORCRAFT_TEST_OWN_PROCESS";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let output =
        std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", path, "--nocapture"]).env(CHILD, "1").output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "{path} failed in its own process:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    false
}

#[test]
fn create_and_undo_redo() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 50.0);
    assert!(s.doc().unwrap().doc.node(a).is_some());
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(a).is_none());
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(a).is_some());
    assert!(s.execute("edit.redo", &json!({})).is_err());
}

/// Clear History removes the steps to undo and the steps to redo. The document and the selection
/// stay as they are, Undo and Redo are then disabled, and clearing is not a step itself.
#[test]
fn clear_history_removes_every_step_and_keeps_the_document() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 50.0);
    let b = rect(&mut s, 200.0, 10.0, 100.0, 50.0);
    rect(&mut s, 400.0, 10.0, 100.0, 50.0);
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (2, 1));
    let (doc, selection, dirty) = (st.doc.clone(), st.selection.clone(), st.is_dirty());
    assert_eq!(s.execute("edit.clearHistory", &json!({})).unwrap(), json!({"cleared": 3}));
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (0, 0));
    assert!(Arc::ptr_eq(&st.doc, &doc), "the document is the one from before clearing");
    assert_eq!((&st.selection, st.is_dirty()), (&selection, dirty));
    assert!(st.doc.node(a).is_some() && st.doc.node(b).is_some());
    for cmd in ["edit.undo", "edit.redo", "edit.clearHistory"] {
        assert!(matches!(s.execute(cmd, &json!({})), Err(EngineError::Disabled(..))), "{cmd}");
    }
    // A new edit is a step again: undoing it goes back to the document the history was cleared at.
    rect(&mut s, 600.0, 10.0, 100.0, 50.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &doc));
    assert!(s.execute("edit.undo", &json!({})).is_err());
}

/// Clear History is disabled without a document and in a document with no step to undo or redo.
#[test]
fn clear_history_needs_a_step_to_clear() {
    let mut s = Session::new();
    assert!(matches!(s.execute("edit.clearHistory", &json!({})), Err(EngineError::Disabled(..))), "no document");
    s.execute("file.new", &json!({})).unwrap();
    match s.execute("edit.clearHistory", &json!({})) {
        Err(EngineError::Disabled(_, why)) => assert_eq!(why, "no history to clear"),
        other => panic!("a new document: {other:?}"),
    }
}

/// A drag still in progress when the history is cleared ends, and its change stays in the document
/// without a step to undo it.
#[test]
fn clear_history_keeps_a_drag_in_progress_in_the_document() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 50.0);
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 30, "dy": 0})).unwrap();
    assert_eq!(s.execute("edit.clearHistory", &json!({})).unwrap(), json!({"cleared": 2}));
    assert!(!s.in_interaction());
    let st = s.doc().unwrap();
    assert_eq!(st.doc.node(a).unwrap().geometric_bounds().unwrap().x0, 40.0);
    assert!(st.history.undo.is_empty() && st.history.redo.is_empty());
}

#[test]
fn preview_count_increases_for_every_call_including_errors() {
    let mut s = session();
    let before = s.preview_count();
    assert!(s.preview("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).is_err());
    assert_eq!(s.preview_count(), before + 1, "a call without an interaction still counts");

    s.begin_interaction("Rectangle").unwrap();
    for x in [1, 2] {
        let before = s.preview_count();
        s.preview("shape.rectangle", &json!({"x": x, "y": 0, "width": 5, "height": 5})).unwrap();
        assert_eq!(s.preview_count(), before + 1, "each successful call counts once");
    }
    let before = s.preview_count();
    assert!(s.preview("nope", &json!({})).is_err());
    assert_eq!(s.preview_count(), before + 1, "a failed command still counts");
}

#[test]
fn preview_count_increases_for_deferred_pointer_previews() {
    let mut s = session();
    s.prefs.real_time_drawing = false;
    let id = rect(&mut s, 10.0, 10.0, 100.0, 50.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    s.begin_interaction("Panel scrub").unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 30.0, 35.0), v).unwrap();
    for x in [60.0, 90.0] {
        let before = s.preview_count();
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, 35.0), v).unwrap();
        assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview.is_some(), "the drag queues a deferred preview");
        assert!(s.preview_count() > before, "each queued preview increases the count");
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0, 10.0, "the move waits for release");
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, 90.0, 35.0), v).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0 > 10.0, "release applies the queued move");
}

#[test]
fn preview_count_is_unchanged_by_deferred_preview_overlays() {
    let mut s = session();
    s.prefs.real_time_drawing = false;
    let id = rect(&mut s, 10.0, 10.0, 100.0, 50.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    s.begin_interaction("Panel scrub").unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 30.0, 35.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 60.0, 35.0), v).unwrap();
    assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview.is_some(), "the drag queues a deferred preview");

    let before = s.preview_count();
    assert!(!s.overlays(v).is_empty(), "the canvas draws feedback for the queued preview");
    assert_eq!(s.preview_count(), before, "drawing the canvas leaves the preview count unchanged");
    s.pointer(&PointerEvent::new(PointerKind::Up, 60.0, 35.0), v).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0 > 10.0, "measuring feedback leaves the move queued for release");
}

#[test]
fn unknown_and_disabled() {
    let mut s = Session::new();
    assert!(matches!(s.execute("nope", &json!({})), Err(EngineError::UnknownCommand(_))));
    assert!(matches!(s.execute("object.group", &json!({})), Err(EngineError::Disabled(..))));
}

#[test]
fn unknown_command_names_the_nearest_id() {
    let mut s = session();
    for typo in ["select.al", "Select.All", "selcet.all"] {
        let e = s.execute(typo, &json!({})).unwrap_err();
        assert!(matches!(&e, EngineError::UnknownCommandNear(id, near) if id == typo && near == "select.all"), "{typo}: {e:?}");
        assert_eq!(e.to_string(), format!("unknown command `{typo}`; did you mean `select.all`?"));
    }
    let e = s.execute("nope", &json!({})).unwrap_err();
    assert!(matches!(&e, EngineError::UnknownCommand(id) if id == "nope"), "{e:?}");
    assert_eq!(e.to_string(), "unknown command `nope`");
    let e = s.execute("command.batch", &json!({"commands": [{"command": "select.al", "params": {}}]})).unwrap_err();
    assert!(e.to_string().contains("did you mean `select.all`?"), "{e}");
}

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

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn action_batch_names_the_nearest_command_id() {
    let mut s = session();
    let e = s.execute("action.batch", &json!({"source": "dataSets", "commands": [{"command": "select.al"}]})).unwrap_err();
    assert_eq!(
        e.to_string(),
        "invalid parameters for `action.batch`: action step 1 (`select.al`) failed: unknown command `select.al`; did you mean `select.all`?"
    );
    let e = s.execute("action.batch", &json!({"source": "dataSets", "commands": [{"command": "nope"}]})).unwrap_err();
    assert_eq!(e.to_string(), "invalid parameters for `action.batch`: action step 1 (`nope`) failed: unknown command `nope`");
}

#[test]
fn group_ungroup() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(a), Some(g));
    assert_eq!(d.node(g).unwrap().children().unwrap().len(), 2);
    s.execute("object.ungroup", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(g).is_none());
    assert_eq!(d.parent_of(a), d.layers.first().map(|l| l.id));
    assert_eq!(s.doc().unwrap().selection.len(), 2);
}

/// Makes 10 pt squares at (0, 90) and (50, 100) into a compound path or group with the commands in
/// `make`, each run on the selection (the last one makes `outer`), draws a 10 pt square `r` at
/// (200, 0), selects the second square and `r`, and sets the selection's `key` to that square
/// → (session, key, outer, r).
fn key_inside(make: &[&str]) -> (Session, NodeId, NodeId, NodeId) {
    let mut s = session();
    let a = rect(&mut s, 0.0, 90.0, 10.0, 10.0);
    let key = rect(&mut s, 50.0, 100.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [a.0, key.0]})).unwrap();
    let mut outer = key;
    for cmd in make {
        outer = NodeId(s.execute(cmd, &json!({})).unwrap()["id"].as_u64().unwrap());
    }
    let r = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [key.0, r.0]})).unwrap();
    s.select(|_, sel| sel.key = Some(key)).unwrap();
    (s, key, outer, r)
}

/// Aligns the selection left to its key object and, after Undo, spaces it 5 pt apart vertically
/// → the top-left corners of `outer` and `r` after each.
fn aligned_then_spaced(s: &mut Session, outer: NodeId, r: NodeId) -> [((f64, f64), (f64, f64)); 2] {
    let at = |s: &Session, id| {
        let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        (b.x0, b.y0)
    };
    s.execute("object.align", &json!({"horizontal": "left", "bounds": "geometric"})).unwrap();
    let aligned = (at(s, outer), at(s, r));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.distributeSpacing", &json!({"axis": "vertical", "spacing": 5, "bounds": "geometric"})).unwrap();
    [aligned, (at(s, outer), at(s, r))]
}

/// Align and Distribute Spacing move a compound path as one object. With one of its members as the
/// key object, the compound path stays where it is: Align moves the others to the member's edge,
/// and Distribute Spacing spaces them from the compound path.
#[test]
fn a_compound_path_that_contains_the_key_object_stays_in_place() {
    let (mut s, key, outer, r) = key_inside(&["object.compoundPath.make"]);
    assert_eq!(s.doc().unwrap().selection.key, Some(key));
    let [aligned, spaced] = aligned_then_spaced(&mut s, outer, r);
    assert_eq!(aligned, ((0.0, 90.0), (50.0, 0.0)), "it stays, the other moved to the key");
    assert_eq!(spaced, ((0.0, 90.0), (200.0, 75.0)), "5 pt apart, it stays");
}

/// The key object stays the key when the group that contains it is added to the selection, by
/// `select.add` or by the Group Selection tool's click on a selected member. Align and Distribute
/// Spacing move that group as one object, and the group stays where it is, also when the key is in
/// a group inside it.
#[test]
fn a_selected_group_that_contains_the_key_object_stays_in_place() {
    for make in [&["object.group"][..], &["object.group", "object.group"]] {
        let (mut s, key, outer, r) = key_inside(make);
        s.execute("select.add", &json!({"ids": [outer.0]})).unwrap();
        assert_eq!(s.doc().unwrap().selection.key, Some(key), "{make:?}");
        let [aligned, spaced] = aligned_then_spaced(&mut s, outer, r);
        assert_eq!(aligned, ((0.0, 90.0), (50.0, 0.0)), "{make:?}: it stays, the other moved to the key");
        assert_eq!(spaced, ((0.0, 90.0), (200.0, 75.0)), "{make:?}: 5 pt apart, it stays");
    }
}

/// With a spacing, Distribute moves a compound path or selected group that contains the key object
/// as one object and keeps it in place: the other object's left (top) edge goes that far from its
/// left (top) edge.
#[test]
fn distribute_with_a_spacing_keeps_what_contains_the_key_object_in_place() {
    for (make, add) in [(&["object.compoundPath.make"][..], false), (&["object.group"], true), (&["object.group", "object.group"], true)] {
        let (mut s, key, outer, r) = key_inside(make);
        if add {
            s.execute("select.add", &json!({"ids": [outer.0]})).unwrap();
        }
        assert_eq!(s.doc().unwrap().selection.key, Some(key), "{make:?}");
        s.execute("object.distribute", &json!({"horizontal": "left", "spacing": 5, "bounds": "geometric"})).unwrap();
        assert_eq!(starts(&s, &[outer, r], false), [0.0, 5.0], "{make:?}: 5 pt right of it, it stays");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("object.distribute", &json!({"vertical": "top", "spacing": 5, "bounds": "geometric"})).unwrap();
        assert_eq!(starts(&s, &[outer, r], true), [90.0, 85.0], "{make:?}: 5 pt above it, it stays");
    }
}

#[test]
fn arrange_order() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let c = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    let order = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>();
    assert_eq!(order(&s), vec![b, c, a]);
    s.execute("object.arrange.sendBackward", &json!({})).unwrap();
    assert_eq!(order(&s), vec![b, a, c]);
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    assert_eq!(order(&s), vec![a, b, c]);
    s.execute("object.arrange.bringForward", &json!({})).unwrap();
    assert_eq!(order(&s), vec![b, a, c]);
}

#[test]
fn transform_and_again() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    let b = s.doc().unwrap().doc.node(a).unwrap().geometric_bounds().unwrap();
    assert_eq!(b.x0, 10.0);
    s.execute("object.move", &json!({"dx": 0, "dy": 20, "copy": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
}

#[test]
fn rotate_and_scale() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let b = s.doc().unwrap().doc.node(a).unwrap().geometric_bounds().unwrap();
    assert!((b.width() - 10.0).abs() < 1e-9 && (b.height() - 20.0).abs() < 1e-9);
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    let b = s.doc().unwrap().doc.node(a).unwrap().geometric_bounds().unwrap();
    assert!((b.width() - 20.0).abs() < 1e-9);
    // Scale Strokes & Effects is off by default: the stroke keeps its weight
    assert_eq!(s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width(), 1.0);
    // and scales with the object when asked
    s.execute("object.scale", &json!({"sx": 200, "strokes": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width(), 2.0);
}

#[test]
fn copy_paste_front_back() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let _b = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let r = s.execute("edit.pasteInFront", &json!({})).unwrap();
    let c = NodeId(r["ids"][0].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.index_path(c).unwrap()[1], 1);
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 4);
    s.execute("edit.cut", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 3);
}

#[test]
fn fill_and_stroke_commands() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4, "cap": "round", "dash": [3, 2]})).unwrap();
    let n = s.doc().unwrap().doc.node(a).unwrap().clone();
    assert_eq!(n.appearance.fill_paint().color().unwrap().to_hex(), "#ff0000");
    let st = n.appearance.stroke().unwrap();
    assert_eq!(st.width, 4.0);
    assert_eq!(st.cap, vectorcraft_doc::LineCap::Round);
    assert_eq!(st.dash.as_ref().unwrap().pattern, vec![3.0, 2.0]);
    s.execute("paint.swap", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_paint().color().unwrap().to_hex(), "#ff0000");
    s.execute("paint.setFill", &json!({"swatch": "Cyan"})).unwrap();
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial"}})).unwrap();
}

#[test]
fn stroke_rejects_invalid_dash_components_and_preserves_defaults_on_error() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 40.0, 30.0);
    s.execute("stroke.set", &json!({"weight": 3, "dash": [6, 3]})).unwrap();
    let previous_weight = s.paint.stroke_width;
    let previous_stroke = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().cloned();

    for params in [
        json!({"weight": 10, "dash": [6, "not a number", 3]}),
        json!({"weight": 10, "ids": "not an array"}),
        json!({"weight": 10, "item": "invalid"}),
        json!({"weight": 10, "arrowAlign": "unknown"}),
    ] {
        assert!(s.execute("stroke.set", &params).is_err(), "{params} must fail");
        assert_eq!(s.paint.stroke_width, previous_weight, "failed stroke edit changed new-art defaults");
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().cloned(), previous_stroke);
    }

    // A valid dash list still updates the selected stroke and new-art default width.
    s.execute("stroke.set", &json!({"weight": 7, "dash": [4, 2]})).unwrap();
    assert_eq!(s.paint.stroke_width, 7.0);
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().width, 7.0);

    // With nothing selected the panel sets up the next object drawn: a rejected edit doesn't.
    s.execute("select.none", &json!({})).unwrap();
    let next = s.new_art();
    assert!(s.execute("stroke.set", &json!({"weight": 12, "dash": [2, 2], "arrowAlign": "unknown"})).is_err());
    assert_eq!(s.new_art(), next);
    s.execute("stroke.set", &json!({"weight": 12, "dash": [2, 2]})).unwrap();
    let next = s.new_art();
    let stroke = next.stroke().unwrap();
    assert_eq!((stroke.width, stroke.dash.as_ref().map(|d| d.pattern.clone())), (12.0, Some(vec![2.0, 2.0])));
}

#[test]
fn rejected_paint_edits_leave_new_art_defaults_and_focus_unchanged() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    let defaults = s.paint.clone();
    let focused = s.fill_active;
    let original_fill = s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint();
    let original_stroke = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke_paint();

    // Both shortcut commands used to change defaults before checking invalid ids.
    for (command, params) in [
        ("paint.swap", json!({"ids": "not an array"})),
        ("paint.default", json!({"ids": ["not an object id"]})),
        ("paint.setFill", json!({"color": "#123456", "ids": [false]})),
        ("paint.setStroke", json!({"color": "#123456", "ids": "not an array"})),
        ("paint.setFill", json!({"color": "#123456", "item": "invalid"})),
    ] {
        assert!(s.execute(command, &params).is_err(), "{command} should reject {params}");
        assert_eq!(s.paint, defaults, "{command} changed new-art defaults on failure");
        assert_eq!(s.fill_active, focused, "{command} changed the active proxy on failure");
        let appearance = &s.doc().unwrap().doc.node(id).unwrap().appearance;
        assert_eq!(appearance.fill_paint(), original_fill);
        assert_eq!(appearance.stroke_paint(), original_stroke);
    }

    // Successful operations still update both the selected object and new-art defaults.
    s.execute("paint.swap", &json!({})).unwrap();
    assert_eq!(s.paint.fill, defaults.stroke);
    assert_eq!(s.paint.stroke, defaults.fill);
}

#[test]
fn select_same_fill() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    let _c = {
        s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        rect(&mut s, 40.0, 0.0, 10.0, 10.0)
    };
    // Setting a fill also recolours the current selection (b), so b and c are blue, a green.
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    let r = s.execute("select.same.fillColor", &json!({})).unwrap();
    assert_eq!(r["count"], 2);
    assert!(!s.doc().unwrap().selection.contains(a));
    // Reselect after Deselect repeats it from the same reference object (#903).
    let blue = s.doc().unwrap().selection.objects.clone();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.reselect", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, blue);
    // With its reference object gone, it fails as Select Same does, and selects nothing.
    s.execute("select.none", &json!({})).unwrap();
    for id in &blue {
        s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    }
    assert!(s.execute("select.reselect", &json!({})).is_err());
    assert!(s.doc().unwrap().selection.objects.is_empty());
}

#[test]
fn layers_and_lock_hide() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let l2 = NodeId(s.execute("layer.new", &json!({"name": "Ink"})).unwrap()["id"].as_u64().unwrap());
    let b = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    assert_eq!(s.doc().unwrap().doc.layer_of(b), Some(l2));
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
    s.execute("object.unlockAll", &json!({})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    s.execute("object.showAll", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(a).unwrap().visible);
    s.execute("layer.delete", &json!({"id": l2.0})).unwrap();
    assert!(s.doc().unwrap().doc.node(b).is_none());
}

/// A key object is one object of a selection of several: a Shift-click (`select.toggle`) or a
/// hidden or deleted row that leaves one object selected clears the key, and `select.key` sets
/// none on a single selected object. A Shift-drag marquee that leaves two or more objects selected
/// keeps the key in either order of its ids. `select.key` also sets none on a group selected with
/// only its own member, and sets it once another object is selected.
#[test]
fn a_lone_selected_object_is_not_the_key_object() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 100.0, 30.0, 20.0, 20.0);
    let c = rect(&mut s, 200.0, 60.0, 10.0, 10.0);
    let key = |s: &Session| s.doc().unwrap().selection.key;
    let objects = |s: &Session| s.doc().unwrap().selection.objects.clone();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    assert_eq!(key(&s), Some(b));
    s.execute("select.toggle", &json!({"id": a.0})).unwrap();
    assert_eq!(objects(&s), vec![b]);
    assert_eq!(key(&s), None, "the Shift-click left one object");
    s.execute("select.key", &json!({"id": b.0})).unwrap();
    assert_eq!(key(&s), None, "one object selected");
    for ids in [[a.0, c.0], [c.0, a.0]] {
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        s.execute("select.key", &json!({"id": b.0})).unwrap();
        s.execute("select.toggle", &json!({"ids": ids})).unwrap();
        assert_eq!((objects(&s), key(&s)), (vec![b, c], Some(b)), "the marquee toggled {ids:?}");
    }
    // The Group Selection tool's second click on a member adds its group.
    s.execute("select.set", &json!({"ids": [b.0, c.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.execute("select.add", &json!({"ids": [g.0]})).unwrap();
    s.execute("select.key", &json!({"id": g.0})).unwrap();
    assert_eq!(key(&s), None, "a group and its own member");
    s.execute("select.add", &json!({"ids": [a.0]})).unwrap();
    s.execute("select.key", &json!({"id": g.0})).unwrap();
    assert_eq!(key(&s), Some(g), "another object outside the group");
    s.execute("select.set", &json!({"ids": [a.0, g.0]})).unwrap();
    s.execute("select.key", &json!({"id": g.0})).unwrap();
    assert_eq!(key(&s), Some(g));
    s.execute("layer.setProps", &json!({"id": a.0, "visible": false})).unwrap();
    assert_eq!((objects(&s), key(&s)), (vec![g], None), "hiding the other object's row left one object");
    s.execute("layer.setProps", &json!({"id": a.0, "visible": true})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, g.0]})).unwrap();
    s.execute("select.key", &json!({"id": g.0})).unwrap();
    assert_eq!(key(&s), Some(g));
    s.execute("layer.delete", &json!({"id": a.0})).unwrap();
    assert_eq!(objects(&s), vec![g]);
    assert_eq!(key(&s), None, "deleting the other object's row left one object");
}

#[test]
fn clipping_and_compound() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 25.0, 25.0, 50.0, 50.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.doc().unwrap().doc.node(NodeId(c)).unwrap().kind_label(), "Compound Path");
    s.execute("object.compoundPath.release", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.len(), 2);
    let g = s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.doc().unwrap().doc.node(NodeId(g)).unwrap().kind_label(), "Clip Group");
    // Edit Contents selects the clipped art; Edit Clipping Path the mask (also from inside the group).
    s.execute("object.clippingMask.editContents", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    s.execute("object.clippingMask.editMask", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
}

/// #1163: a path of several subpaths (an SVG `d` with several `M`s) is a compound path to Release:
/// one path per subpath, each with the path's paint, in its stacking order, in one undo step.
#[test]
fn release_splits_a_path_of_several_subpaths() {
    let mut s = session();
    let id = NodeId(
        s.execute("path.create", &json!({"d": "M0 0 L10 0 L10 10 Z M20 0 L30 0 L30 10 Z M40 0 L50 0 L50 10 Z"})).unwrap()["id"].as_u64().unwrap(),
    );
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("object.compoundPath.release", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1);
    let sel = st.selection.objects.clone();
    assert_eq!((sel.len(), sel[0]), (3, id), "the first keeps its id");
    let layer = st.doc.layers[0].children().unwrap();
    for (k, n) in sel.iter().map(|i| st.doc.node(*i).unwrap()).enumerate() {
        let NodeKind::Path { path, .. } = &n.kind else { panic!("a path") };
        assert_eq!(path.subpaths.len(), 1);
        assert_eq!(path.bounds().unwrap().x0, 20.0 * k as f64, "in order");
        assert_eq!(n.appearance.fill_paint().color().unwrap().to_hex(), "#ff0000", "the path's paint");
        assert_eq!(layer[k].id, n.id, "stacked bottom to top");
    }
}

/// `object.align` without `horizontal` or `vertical` (an unknown key such as `align` counts as
/// neither) returns an error: nothing moves, and the undo and redo stacks stay as they were.
#[test]
fn align_without_a_direction_is_refused() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 50.0, 30.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let stacks = |s: &Session| (s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len());
    let before = stacks(&s);
    for p in [json!({}), json!({"align": "left"}), json!({"to": "artboard"})] {
        let e = s.execute("object.align", &p).expect_err(&p.to_string());
        assert_eq!(e.to_string(), "invalid parameters for `object.align`: give horizontal or vertical", "{p}");
    }
    let error = s.execute("object.align", &json!({"horizontal": null, "vertical": null})).unwrap_err().to_string();
    assert!(error.contains("horizontal"), "{error}");
    assert_eq!(stacks(&s), before, "no undo step, and the redo step is kept");
    assert_eq!(s.doc().unwrap().doc.node(b).unwrap().geometric_bounds().unwrap().x0, 50.0, "nothing moved");
}

/// Align, Distribute and Distribute Spacing refuse a `patterns` given as text or as another value
/// that is not true or false, naming the key: nothing moves and no undo step is recorded. True,
/// false and null still work.
#[test]
fn align_and_distribute_refuse_a_boolean_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 50.0, 30.0, 10.0, 10.0);
    let c = rect(&mut s, 70.0, 60.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
    let state = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        (history(s), [b, c].map(|id| d.node(id).unwrap().geometric_bounds().unwrap().x0))
    };
    let before = state(&s);
    let calls = [
        ("object.align", json!({"horizontal": "left", "patterns": "true"})),
        ("object.distribute", json!({"horizontal": "left", "patterns": "false"})),
        ("object.distributeSpacing", json!({"axis": "horizontal", "spacing": 5, "patterns": 1})),
        ("object.align", json!({"horizontal": "left", "patterns": null})),
    ];
    for (cmd, p) in calls {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`patterns` must be true or false"), "{cmd} {p}: {r:?}");
        assert_eq!(state(&s), before, "{cmd} {p}");
    }
    s.execute("object.align", &json!({"horizontal": "left"})).unwrap();
    s.execute("object.distribute", &json!({"vertical": "top", "patterns": false})).unwrap();
    s.execute("object.distributeSpacing", &json!({"axis": "vertical", "patterns": true})).unwrap();
    assert_eq!(state(&s).1, [0.0, 0.0]);
}

/// Align, Distribute and Distribute Spacing to an artboard refuse an `artboard` given as text or as
/// another value that is not a number, naming the key: nothing moves and no undo step is recorded.
/// A null is refused too, and a key left out uses the active artboard.
#[test]
fn align_and_distribute_refuse_an_artboard_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 50.0, 30.0, 10.0, 10.0);
    let c = rect(&mut s, 70.0, 60.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
    let calls = [
        ("object.align", json!({"horizontal": "right", "to": "artboard", "artboard": "0"})),
        ("object.distribute", json!({"horizontal": "left", "to": "artboard", "artboard": [0]})),
        ("object.distributeSpacing", json!({"axis": "horizontal", "to": "artboard", "artboard": true})),
        ("object.align", json!({"horizontal": "right", "to": "artboard", "artboard": null})),
    ]
    .map(|(cmd, p)| not_a_number(cmd, p, "artboard"));
    let wrong = not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    s.execute("object.align", &json!({"horizontal": "right", "to": "artboard"})).unwrap();
    let right = |id: NodeId| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x1;
    assert_eq!([right(a), right(b), right(c)], [s.doc().unwrap().doc.artboards[0].rect.x1; 3]);
}

/// Align, Distribute and Distribute Spacing return an error that lists the choices of a param
/// given a value outside them: nothing moves and no undo step is recorded. A null value counts as
/// not given, and Distribute Spacing without an `axis` spaces the objects horizontally.
#[test]
fn align_and_distribute_reject_bad_params_without_changing_state() {
    let mut s = session();
    let ids: Vec<NodeId> = [0.0, 50.0, 200.0].into_iter().map(|x| rect(&mut s, x, x / 2.0, 10.0, 10.0)).collect();
    s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    let bounds = |s: &Session| ids.iter().map(|id| s.doc().unwrap().doc.node(*id).unwrap().geometric_bounds().unwrap()).collect::<Vec<_>>();
    let before = bounds(&s);
    let undo = s.doc().unwrap().history.undo.len();
    let h = "`horizontal` must be one of left, center, right";
    let v = "`vertical` must be one of top, center, bottom";
    let align_h = "`horizontal` must be one of left, center, right, outsideLeft, outsideRight";
    let align_v = "`vertical` must be one of top, center, bottom, outsideTop, outsideBottom";
    let to = "`to` must be one of selection, artboard, key";
    let align_to = "`to` must be one of selection, artboard, key, auto";
    for (cmd, p, msg) in [
        ("object.align", json!({"horizontal": "middle"}), align_h),
        ("object.align", json!({"vertical": "centre"}), align_v),
        ("object.align", json!({"horizontal": true}), align_h),
        ("object.align", json!({"horizontal": "left", "to": "page"}), align_to),
        ("object.align", json!({"horizontal": "left", "to": 0}), align_to),
        ("object.align", json!({"horizontal": "left", "bounds": false}), "`bounds` must be one of preview, geometric"),
        ("object.align", json!({"horizontal": "left", "vertical": "middle"}), align_v),
        ("object.distribute", json!({"horizontal": "middle"}), h),
        ("object.distribute", json!({"vertical": "centre"}), v),
        ("object.distribute", json!({"horizontal": "left", "vertical": "middle"}), v),
        ("object.distribute", json!({"horizontal": "left", "to": "page"}), to),
        ("object.distribute", json!({"horizontal": "left", "spacing": "5"}), "`spacing` must be a number"),
        ("object.distributeSpacing", json!({"axis": "diagonal"}), "`axis` must be one of horizontal, vertical"),
        ("object.distributeSpacing", json!({"axis": "vertical", "spacing": "5"}), "`spacing` must be a number"),
        ("object.distributeSpacing", json!({"axis": "vertical", "to": 0}), to),
    ] {
        let e = s.execute(cmd, &p).expect_err(&format!("{cmd} {p}"));
        assert_eq!(e.to_string(), format!("invalid parameters for `{cmd}`: {msg}"));
    }
    assert_eq!(bounds(&s), before, "nothing moved");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    assert!(s.execute("object.align", &json!({"vertical": "top", "bounds": null})).is_err());
    s.execute("object.align", &json!({"vertical": "top"})).unwrap();
    assert!(bounds(&s).iter().all(|b| b.y0 == 0.0), "aligned to the top");
    s.execute("object.distributeSpacing", &json!({})).unwrap();
    assert_eq!(bounds(&s).iter().map(|b| b.x0).collect::<Vec<_>>(), [0.0, 100.0, 200.0], "equal horizontal gaps");
}

#[test]
fn align_left() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 50.0, 30.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.align", &json!({"horizontal": "left"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(b).unwrap().geometric_bounds().unwrap().x0, 0.0);
}

/// Align to Artboard aligns to artboard `artboard` (the app passes the active one). Without it, or
/// with one the document doesn't have, it aligns to the artboard under the center of the
/// selection, or to the first artboard when no artboard is there. Align to Selection does not use
/// `artboard`.
#[test]
fn align_to_artboard_uses_the_artboard_named() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let a = rect(&mut s, boards[1].x0 + 10.0, boards[1].y0 + 10.0, 20.0, 20.0);
    let b = rect(&mut s, boards[1].x0 + 50.0, boards[1].y0 + 40.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let x0 = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    s.execute("object.align", &json!({"horizontal": "left", "to": "artboard", "artboard": 2})).unwrap();
    assert_eq!((x0(&s, a), x0(&s, b)), (boards[2].x0, boards[2].x0), "the left edges are on artboard 2's");
    for (p, left) in [
        (json!({"horizontal": "left", "to": "artboard"}), boards[1].x0),
        (json!({"horizontal": "left", "to": "artboard", "artboard": 9}), boards[1].x0),
        (json!({"horizontal": "left", "to": "selection", "artboard": 2}), boards[1].x0 + 10.0),
    ] {
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("object.align", &p).unwrap();
        assert_eq!((x0(&s, a), x0(&s, b)), (left, left), "{p}");
    }
    // A selection whose center is on no artboard aligns to the first.
    let c = rect(&mut s, boards[1].x0 + 10.0, boards[1].y1 + 50.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    s.execute("object.align", &json!({"horizontal": "left", "to": "artboard"})).unwrap();
    assert_eq!(x0(&s, c), boards[0].x0, "off every artboard: the first");
}

/// Rectangles `(x, width)`, 20 pt tall at y 10, selected → their ids. `vertical`: the same
/// numbers on the other axis, `(y, height)` of rectangles 20 pt wide at x 10.
fn selected_row(s: &mut Session, row: &[(f64, f64)], vertical: bool) -> Vec<NodeId> {
    let ids: Vec<NodeId> =
        row.iter().map(|&(at, size)| if vertical { rect(s, 10.0, at, 20.0, size) } else { rect(s, at, 10.0, size, 20.0) }).collect();
    s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    ids
}

/// The left edges of `ids`, or with `vertical` their top edges.
fn starts(s: &Session, ids: &[NodeId], vertical: bool) -> Vec<f64> {
    let b = |id| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    ids.iter().map(|id| if vertical { b(*id).y0 } else { b(*id).x0 }).collect()
}

/// With Align to Artboard, Distribute moves the first object until its left edge is on the
/// artboard's left edge, and it moves the last one until its right edge is on the artboard's right
/// edge. It spaces the left edges evenly between them, and two objects are enough. With Align to
/// Selection or to the key object, the first and last objects stay put, and two objects don't move.
/// `artboard` names the artboard.
#[test]
fn distribute_to_artboard_puts_the_outermost_objects_on_its_edges() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400, "artboards": 2})).unwrap();
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let ids = selected_row(&mut s, &[(100.0, 20.0), (150.0, 20.0), (260.0, 20.0)], false);
    s.execute("object.distribute", &json!({"horizontal": "left", "to": "artboard"})).unwrap();
    assert_eq!(starts(&s, &ids, false), [0.0, 190.0, 380.0], "on artboard 0's edges");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.distribute", &json!({"horizontal": "left", "to": "artboard", "artboard": 1})).unwrap();
    let x0 = boards[1].x0;
    assert_eq!(starts(&s, &ids, false), [x0, x0 + 190.0, x0 + 380.0], "on artboard 1's edges");
    for p in [json!({"horizontal": "left", "to": "selection"}), json!({"horizontal": "left", "to": "key"}), json!({"horizontal": "left"})] {
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("object.distribute", &p).unwrap();
        assert_eq!(starts(&s, &ids, false), [100.0, 180.0, 260.0], "{p}");
    }
    let pair = selected_row(&mut s, &[(100.0, 20.0), (260.0, 40.0)], false);
    s.execute("object.distribute", &json!({"horizontal": "left", "to": "selection"})).unwrap();
    assert_eq!(starts(&s, &pair, false), [100.0, 260.0], "two objects stay put");
    s.execute("object.distribute", &json!({"horizontal": "left", "to": "artboard"})).unwrap();
    assert_eq!(starts(&s, &pair, false), [0.0, 360.0], "two objects on the artboard's edges");
}

/// With Align to Artboard, each Distribute button spaces its own line between the first and last
/// objects (20, 60 and 40 pt wide or tall), which go to the artboard's edges: left edges, centers
/// or right edges, and top edges, centers or bottom edges.
#[test]
fn distribute_to_artboard_spaces_the_line_of_each_button() {
    for vertical in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let ids = selected_row(&mut s, &[(100.0, 20.0), (150.0, 60.0), (300.0, 40.0)], vertical);
        let (axis, lines) = if vertical { ("vertical", ["top", "center", "bottom"]) } else { ("horizontal", ["left", "center", "right"]) };
        for (line, middle) in lines.into_iter().zip([180.0, 165.0, 150.0]) {
            s.execute("object.distribute", &json!({axis: line, "to": "artboard"})).unwrap();
            assert_eq!(starts(&s, &ids, vertical), [0.0, middle, 360.0], "{axis} {line}");
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
}

/// With Align to Artboard and no spacing, Distribute Spacing puts the first object's left (top)
/// edge on the artboard's left (top) edge, and it puts the last one's right (bottom) edge on the
/// artboard's right (bottom) edge, with equal gaps between the objects; two objects are enough.
/// Without Align to Artboard the outermost edges stay put, and with a spacing the key object stays
/// put, with Align to Artboard too.
#[test]
fn distribute_spacing_to_artboard_spans_it_with_equal_gaps() {
    for vertical in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let ids = selected_row(&mut s, &[(100.0, 20.0), (150.0, 60.0), (300.0, 40.0)], vertical);
        let axis = if vertical { "vertical" } else { "horizontal" };
        // The objects are 120 pt wide (tall) together, which leaves 280 pt for the gaps on the
        // artboard and 120 pt between the outermost edges.
        s.execute("object.distributeSpacing", &json!({"axis": axis, "to": "artboard"})).unwrap();
        assert_eq!(starts(&s, &ids, vertical), [0.0, 160.0, 360.0], "{axis}: 140 pt gaps");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("object.distributeSpacing", &json!({"axis": axis, "to": "selection"})).unwrap();
        assert_eq!(starts(&s, &ids, vertical), [100.0, 180.0, 300.0], "{axis}: 60 pt gaps");
        s.execute("edit.undo", &json!({})).unwrap();
        s.select(|_, sel| sel.key = Some(ids[1])).unwrap();
        s.execute("object.distributeSpacing", &json!({"axis": axis, "spacing": 10, "to": "artboard"})).unwrap();
        assert_eq!(starts(&s, &ids, vertical), [120.0, 150.0, 220.0], "{axis}: 10 pt from the key");
        let pair = selected_row(&mut s, &[(100.0, 20.0), (260.0, 40.0)], vertical);
        s.execute("object.distributeSpacing", &json!({"axis": axis, "to": "artboard"})).unwrap();
        assert_eq!(starts(&s, &pair, vertical), [0.0, 360.0], "{axis}: two objects");
    }
}

/// With a spacing and a key object, each Distribute button keeps the key object (20, 60 and 40 pt
/// wide or tall, the key in the middle) in place and places the left edges, centers or right edges
/// (top edges, centers or bottom edges) that far apart, outward from the key's, in their order on
/// that line. A spacing of 0 puts them all on the key's line, and two objects are enough.
/// Without a key object the spacing is not used, and with one it is used with Align to Artboard too.
#[test]
fn distribute_with_a_spacing_spaces_the_objects_from_the_key_object() {
    for vertical in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let ids = selected_row(&mut s, &[(100.0, 20.0), (150.0, 60.0), (260.0, 40.0)], vertical);
        let (axis, lines) = if vertical { ("vertical", ["top", "center", "bottom"]) } else { ("horizontal", ["left", "center", "right"]) };
        s.execute("object.distribute", &json!({axis: lines[0], "spacing": 10})).unwrap();
        assert_eq!(starts(&s, &ids, vertical), [100.0, 180.0, 260.0], "{axis}: no key object, evenly between the outermost");
        s.execute("edit.undo", &json!({})).unwrap();
        s.select(|_, sel| sel.key = Some(ids[1])).unwrap();
        for (line, at) in lines.into_iter().zip([[140.0, 150.0, 160.0], [160.0, 150.0, 170.0], [180.0, 150.0, 180.0]]) {
            for to in [json!("key"), json!("artboard"), json!(null)] {
                let mut params = json!({axis: line, "spacing": 10});
                if !to.is_null() {
                    params["to"] = to.clone();
                }
                s.execute("object.distribute", &params).unwrap();
                assert_eq!(starts(&s, &ids, vertical), at, "{axis} {line} to {to}: 10 pt from the key");
                s.execute("edit.undo", &json!({})).unwrap();
            }
        }
        s.execute("object.distribute", &json!({axis: lines[0], "spacing": 0, "to": "key"})).unwrap();
        assert_eq!(starts(&s, &ids, vertical), [150.0; 3], "{axis}: on the key's line");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [ids[0].0, ids[2].0]})).unwrap();
        s.select(|_, sel| sel.key = Some(ids[2])).unwrap();
        s.execute("object.distribute", &json!({axis: lines[0], "spacing": 30, "to": "key"})).unwrap();
        assert_eq!(starts(&s, &[ids[0], ids[2]], vertical), [230.0, 260.0], "{axis}: two objects");
    }
}

#[test]
fn align_both_centers() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 20.0, 40.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.align", &json!({"horizontal": "center", "vertical": "center"})).unwrap();
    let gb_a = s.doc().unwrap().doc.node(a).unwrap().geometric_bounds().unwrap();
    let gb_b = s.doc().unwrap().doc.node(b).unwrap().geometric_bounds().unwrap();
    assert!((gb_a.center().x - gb_b.center().x).abs() < 1e-6);
    assert!((gb_a.center().y - gb_b.center().y).abs() < 1e-6);
}

/// #541: with the Selection tool, a click on one object of the selection makes it the key object:
/// aligning to the key moves the others to it, Distribute Spacing spaces them from it, and a click
/// on the key again lets it go.
#[test]
fn a_click_sets_the_key_object_that_align_and_spacing_keep_still() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 100.0, 30.0, 20.0, 20.0);
    let c = rect(&mut s, 300.0, 60.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let click = |s: &mut Session| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 110.0, 40.0), v).unwrap();
        }
    };
    click(&mut s);
    assert_eq!(s.doc().unwrap().selection.key, Some(b));
    assert_eq!(s.doc().unwrap().selection.objects.len(), 3, "the selection stays");
    let x0 = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    // With a key object, aligning aligns to it (the Control bar and Properties name no target).
    s.execute("object.align", &json!({"horizontal": "left", "bounds": "geometric"})).unwrap();
    assert_eq!((x0(&s, a), x0(&s, b), x0(&s, c)), (100.0, 100.0, 100.0), "the others moved to the key");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.distributeSpacing", &json!({"axis": "horizontal", "spacing": 5, "bounds": "geometric"})).unwrap();
    assert_eq!((x0(&s, a), x0(&s, b), x0(&s, c)), (85.0, 100.0, 125.0), "5 pt apart, the key still");
    click(&mut s);
    assert_eq!(s.doc().unwrap().selection.key, None, "a click on the key again lets it go");
}

#[test]
fn selection_tool_drag_is_one_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let undo_before = s.doc().unwrap().history.undo.len();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 150.0), v).unwrap();
    for x in [155.0, 160.0, 170.0, 180.0] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, 150.0), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, 180.0, 150.0), v).unwrap();
    let b = s.doc().unwrap().doc.node(a).unwrap().geometric_bounds().unwrap();
    assert_eq!(b.x0, 130.0);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1);
    assert_eq!(s.journal.last().unwrap().0, "object.transform");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(a).unwrap().geometric_bounds().unwrap().x0, 100.0);
}

/// The pointer button is held from a press or a drag until a release or a move. The Dimension
/// tool stays busy after its first click with the button released, waiting for the second one.
#[test]
fn the_pointer_is_held_from_a_press_until_a_release_or_a_move() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("dimension", v).unwrap();
    let mut held = vec![];
    for (kind, x) in [(PointerKind::Down, 100.0), (PointerKind::Drag, 100.0), (PointerKind::Up, 100.0)] {
        s.pointer(&PointerEvent::new(kind, x, 100.0), v).unwrap();
        held.push(s.pointer_held());
    }
    assert!(s.tool_busy(), "the first point waits for the second");
    for (kind, x) in [(PointerKind::Move, 200.0), (PointerKind::Down, 300.0), (PointerKind::Drag, 310.0), (PointerKind::Move, 320.0)] {
        s.pointer(&PointerEvent::new(kind, x, 100.0), v).unwrap();
        held.push(s.pointer_held());
    }
    assert_eq!(held, [true, true, false, false, true, true, false]);
}

/// A tool holds a press from the moment the button goes down, before it is busy, until the release
/// or a move. A tool chosen or started afresh during the press holds none, though the button is
/// still down, and neither does one whose press the app ended.
#[test]
fn a_tool_holds_a_press_until_the_release_or_a_fresh_tool() {
    let v = ViewInfo::default();
    let press = |tool: &str| {
        let mut s = session();
        s.select_tool(tool, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
        assert!(!s.tool_busy() && s.tool_holds_press(), "{tool}: pressed before it is busy");
        s
    };
    for tool in ["dimension", "rotate"] {
        for kind in [PointerKind::Up, PointerKind::Move] {
            let mut s = press(tool);
            s.pointer(&PointerEvent::new(kind, 100.0, 100.0), v).unwrap();
            assert!(!s.tool_holds_press(), "{tool}: {kind:?} ends it");
        }
        let mut s = press(tool);
        s.select_tool("selection", v).unwrap();
        assert!(s.pointer_held() && !s.tool_holds_press(), "{tool}: another tool took no press");
        let mut s = press(tool);
        s.reset_tool();
        assert!(s.pointer_held() && !s.tool_holds_press(), "{tool}: started afresh");
        let mut s = press(tool);
        s.execute("file.new", &json!({})).unwrap();
        assert!(s.pointer_held() && !s.tool_holds_press(), "{tool}: another document");
        let mut s = press(tool);
        s.forget_tool_press();
        assert!(s.pointer_held() && !s.tool_holds_press(), "{tool}: the press ended where it landed");
    }
    // A Cmd press lends the Pen a selection tool; choosing the Pen again gives it back without the press.
    let mut s = session();
    s.select_tool("pen", v).unwrap();
    let cmd = vectorcraft_tools::Mods { cmd: true, ..Default::default() };
    s.pointer(&PointerEvent { mods: cmd, ..PointerEvent::new(PointerKind::Down, 100.0, 100.0) }, v).unwrap();
    assert!(s.tool_holds_press(), "the lent tool holds the press");
    s.select_tool("pen", v).unwrap();
    assert!(s.pointer_held() && !s.tool_holds_press(), "the Pen took no press");
    // The Dimension tool given back that way still waits for its second point, and took no press either.
    let mut s = session();
    s.select_tool("dimension", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 100.0, 100.0), v).unwrap();
    }
    s.pointer(&PointerEvent { mods: cmd, ..PointerEvent::new(PointerKind::Down, 300.0, 100.0) }, v).unwrap();
    assert!(s.tool_id() != "dimension" && s.tool_holds_press(), "the lent tool holds the press");
    s.select_tool("dimension", v).unwrap();
    assert!(s.pointer_held() && s.tool_busy(), "the first point still waits for the second");
    assert!(!s.tool_holds_press(), "the Dimension tool took no press");
    s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 100.0), v).unwrap();
    assert!(s.tool_busy() && s.tool_holds_press(), "its next press is its own");
}

/// How many steps there are to undo and to redo, and whether the document has unsaved changes.
pub(crate) fn history(s: &Session) -> (usize, usize, bool) {
    let st = s.doc().unwrap();
    (st.history.undo.len(), st.history.redo.len(), st.is_dirty())
}

/// A call to `cmd` with `p` that must fail with "`key` must be true or false".
pub(crate) fn not_a_switch(cmd: &str, p: serde_json::Value, key: &str) -> (String, serde_json::Value, String) {
    (cmd.to_string(), p, format!("`{key}` must be true or false"))
}

/// A call to `cmd` with `p` that must fail with "`key` must be a number, not <value>", the value
/// `p` gives for `key`.
pub(crate) fn not_a_number(cmd: &str, p: serde_json::Value, key: &str) -> (String, serde_json::Value, String) {
    let msg = format!("`{key}` must be a number, not {}", p[key]);
    (cmd.to_string(), p, msg)
}

/// The calls among `calls` (a command, its params and the error it must give) that do not fail
/// with that error, or that change the document or its history, as "command params".
pub(crate) fn not_refused(s: &mut Session, calls: &[(String, serde_json::Value, String)]) -> Vec<String> {
    calls
        .iter()
        .filter(|(cmd, p, want)| {
            let (before, h) = (s.doc().unwrap().doc.clone(), history(s));
            let r = s.execute(cmd, p);
            !(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want) && s.doc().unwrap().doc == before && history(s) == h)
        })
        .map(|(cmd, p, _)| format!("{cmd} {p}"))
        .collect()
}

/// Select `ids` with a move of them left to redo, and mark the document saved.
pub(crate) fn select_with_a_step_to_redo(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
}

/// An Align that moves nothing (one object on the artboard's left edge, a pair already aligned, a
/// pair that an earlier Align left a rounding error apart) records no undo step: the step to redo
/// stays, the document stays unmodified, and the journal, which the Actions panel records from,
/// still has the command.
#[test]
fn an_align_that_moves_nothing_records_no_undo_step() {
    let mut s = session();
    let x0 = |s: &Session, id| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    let left = json!({"horizontal": "left"});
    let a = rect(&mut s, 0.0, 50.0, 40.0, 40.0);
    select_with_a_step_to_redo(&mut s, &[a]);
    let before = history(&s);
    assert_eq!((before.1, before.2), (1, false), "a step to redo, and nothing unsaved");
    // Object › Align sends no `to`, and the Align panel aligns one object to the artboard.
    for p in [left.clone(), json!({"horizontal": "left", "to": "artboard"})] {
        s.execute("object.align", &p).unwrap();
        assert_eq!(history(&s), before, "one object and no key: {p}");
        assert_eq!(s.journal.last().unwrap(), &("object.align".to_string(), p));
    }
    let b = rect(&mut s, 0.0, 200.0, 80.0, 20.0);
    select_with_a_step_to_redo(&mut s, &[a, b]);
    let before = history(&s);
    s.execute("object.align", &left).unwrap();
    assert_eq!(history(&s), before, "a pair already aligned");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!((x0(&s, a), x0(&s, b)), (5.0, 5.0), "Redo brings back the move");
    // An Align that moves something is one undo step, and it clears Redo.
    let c = rect(&mut s, 120.0, 300.0, 20.0, 20.0);
    select_with_a_step_to_redo(&mut s, &[a, c]);
    let undo = history(&s).0;
    s.execute("object.align", &left).unwrap();
    assert_eq!(history(&s), (undo + 1, 0, true));
    assert_eq!(x0(&s, c), 5.0);
    // Aligning a rectangle at 51.8 to one at 10.7 leaves it a rounding error off 10.7, and a
    // second Align records no step.
    let d = rect(&mut s, 10.7, 400.0, 20.0, 20.0);
    let e = rect(&mut s, 51.8, 450.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [d.0, e.0]})).unwrap();
    s.execute("object.align", &left).unwrap();
    assert!(x0(&s, e) != 10.7 && (x0(&s, e) - 10.7).abs() < 1e-12, "{}", x0(&s, e));
    s.doc_mut().unwrap().mark_saved();
    let before = history(&s);
    s.execute("object.align", &left).unwrap();
    assert_eq!(history(&s), before, "a pair the first Align aligned");
}

/// Distribute and Distribute Spacing over objects already evenly spaced move nothing and record no
/// undo step either.
#[test]
fn a_distribute_that_moves_nothing_records_no_undo_step() {
    let mut s = session();
    // The rectangles are 20 pt wide and 30 pt apart.
    let ids = [0.0, 50.0, 100.0].map(|x| rect(&mut s, x, 0.0, 20.0, 20.0));
    select_with_a_step_to_redo(&mut s, &ids);
    let before = history(&s);
    let calls = [
        ("object.distribute", json!({"horizontal": "left"})),
        ("object.distribute", json!({"horizontal": "center"})),
        ("object.distribute", json!({"horizontal": "right"})),
        ("object.distributeSpacing", json!({"axis": "horizontal"})),
        ("object.distributeSpacing", json!({"axis": "horizontal", "spacing": 30})),
    ];
    for (id, p) in calls {
        s.execute(id, &p).unwrap();
        assert_eq!(history(&s), before, "{id} {p}");
        assert_eq!(s.journal.last().unwrap(), &(id.to_string(), p));
    }
    // Distribute Spacing keeps the key object still and spaces the others from it.
    s.execute("select.key", &json!({"id": ids[1].0})).unwrap();
    assert_eq!(s.doc().unwrap().selection.key, Some(ids[1]));
    s.execute("object.distributeSpacing", &json!({"axis": "horizontal", "spacing": 30})).unwrap();
    assert_eq!(history(&s), before, "spaced 30 pt from the key object");
    // After the middle one moves 10 pt right, Distribute moves it back in one undo step.
    s.execute("select.set", &json!({"ids": [ids[1].0]})).unwrap();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("select.set", &json!({"ids": ids.map(|i| i.0)})).unwrap();
    let undo = history(&s).0;
    s.execute("object.distribute", &json!({"horizontal": "left"})).unwrap();
    assert_eq!(history(&s).0, undo + 1);
    assert_eq!(s.doc().unwrap().doc.node(ids[1]).unwrap().geometric_bounds().unwrap().x0, 50.0);
    // For rectangles 30.1 pt apart, the gap Distribute Spacing computes moves the third one by a
    // rounding error.
    let ids = [0.1, 50.2, 100.3].map(|x| rect(&mut s, x, 100.0, 20.0, 20.0));
    select_with_a_step_to_redo(&mut s, &ids);
    let before = history(&s);
    s.execute("object.distributeSpacing", &json!({"axis": "horizontal"})).unwrap();
    assert_eq!(history(&s), before, "30.1 pt apart");
    // Distributing these three leaves the middle one a rounding error off halfway between the
    // others, and a second Distribute records no step.
    let ids = [40.045, 433.482, 1935.587].map(|x| rect(&mut s, x, 200.0, 20.0, 20.0));
    s.execute("select.set", &json!({"ids": ids.map(|i| i.0)})).unwrap();
    s.execute("object.distribute", &json!({"horizontal": "left"})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let before = history(&s);
    s.execute("object.distribute", &json!({"horizontal": "left"})).unwrap();
    assert_eq!(history(&s), before, "three objects the first Distribute spaced");
}

/// Move by 0 pt, Rotate and Shear by 0°, Scale to 100%, an identity Transform, Set Bounds with the
/// current position and size, a Nudge of 0 (of objects, anchors or ruler guides), a Transform with
/// no object to transform and a Selection tool drag that ends where it started record no undo
/// step. Transform Again then repeats the identity, and a Nudge of 0 of a live rectangle's anchor
/// leaves the rectangle a live shape.
#[test]
fn a_transform_that_moves_nothing_records_no_undo_step() {
    let mut s = session();
    // The Nudges of a guide and of anchors below use this ruler guide and this plain path.
    s.execute("guide.add", &json!({"vertical": true, "pos": 600})).unwrap();
    let made = s.execute("path.create", &json!({"anchors": [{"x": 300, "y": 300}, {"x": 400, "y": 300}]})).unwrap();
    let path = NodeId(made["id"].as_u64().unwrap());
    let a = rect(&mut s, 10.0, 20.0, 40.0, 30.0);
    select_with_a_step_to_redo(&mut s, &[a]);
    let before = history(&s);
    let calls = [
        ("object.move", json!({"dx": 0, "dy": 0})),
        ("object.rotate", json!({"angle": 0})),
        ("object.scale", json!({"sx": 100})),
        ("object.shear", json!({"angle": 0})),
        ("object.transform", json!({"matrix": [1, 0, 0, 1, 0, 0]})),
        ("object.nudge", json!({"dx": 0, "dy": 0})),
        ("object.setBounds", json!({})),
        ("object.transformAgain", json!({})),
    ];
    for (id, p) in calls {
        assert_eq!(s.execute(id, &p).unwrap(), json!({"ids": [a.0]}), "{id} {p}");
        assert_eq!(history(&s), before, "{id} {p}");
        // The journal adds the scale frame, the scale and rotation pivots and the guide box and guide line defaults for
        // every transform except Move and Nudge, so replaying on another selection keeps those options.
        let mut recorded = p;
        if !matches!(id, "object.move" | "object.nudge") {
            recorded["guideBox"] = json!(true);
            recorded["guideLines"] = json!(true);
        }
        if id == "object.scale" {
            recorded["basis"] = json!("page");
            recorded["pivot"] = json!("page");
        }
        if id == "object.rotate" {
            recorded["pivot"] = json!("shape");
        }
        if id == "object.shear" {
            recorded["keepBoxAngle"] = json!(true);
        }
        assert_eq!(s.journal.last().unwrap(), &(id.to_string(), recorded));
    }
    assert_eq!(
        s.doc().unwrap().last_transform,
        Some(LastTransform::Matrix(Affine::IDENTITY, json!({"copy": false, "typeAreas": false, "patterns": false, "objects": true})))
    );
    // A Nudge of 0 with an anchor of the rectangle direct-selected keeps it a live shape.
    let is_live = |s: &Session| matches!(s.doc().unwrap().doc.node(a).unwrap().kind, NodeKind::Path { live: Some(_), .. });
    assert!(is_live(&s), "a rectangle is a live shape");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]]})).unwrap();
    s.execute("object.nudge", &json!({"dx": 0, "dy": 0})).unwrap();
    assert!(is_live(&s), "a Nudge of 0 keeps it a live shape");
    assert_eq!(history(&s), before, "an anchor of the live rectangle, then object.nudge");
    // A Nudge of 0 with anchors direct-selected or with only a ruler guide selected, and a
    // Transform with nothing selected or with ids that name no object, with or without a copy,
    // record no undo step either.
    let calls = [
        ("select.anchors", json!({"id": path.0, "anchors": [[0, 0]]}), "object.nudge", json!({"dx": 0, "dy": 0})),
        ("guide.select", json!({"indexes": [0]}), "object.nudge", json!({"dx": 0, "dy": 0})),
        ("select.set", json!({"ids": []}), "object.transform", json!({"matrix": [1, 0, 0, 1, 5, 0]})),
        ("select.set", json!({"ids": []}), "object.transform", json!({"matrix": [1, 0, 0, 1, 5, 0], "copy": true})),
        ("select.set", json!({"ids": [a.0]}), "object.transform", json!({"matrix": [1, 0, 0, 1, 5, 0], "ids": [999999]})),
        ("select.set", json!({"ids": [a.0]}), "object.transform", json!({"matrix": [1, 0, 0, 1, 5, 0], "ids": [999999], "copy": true})),
    ];
    for (select, sp, id, p) in calls {
        s.execute(select, &sp).unwrap();
        s.execute(id, &p).unwrap();
        assert_eq!(history(&s), before, "{select} {sp}, then {id} {p}");
    }
    // A copy of no object lists no copies and keeps the selection.
    let p = json!({"matrix": [1, 0, 0, 1, 5, 0], "ids": [999999], "copy": true});
    assert_eq!(s.execute("object.transform", &p).unwrap(), json!({"ids": []}));
    assert_eq!(s.doc().unwrap().selection.objects, [a]);
    // A Selection tool drag that ends where it started records no undo step either. Back at the
    // start, the revision advances, so views redraw the object where it was.
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let x0 = |s: &Session| s.doc().unwrap().doc.node(a).unwrap().geometric_bounds().unwrap().x0;
    let revision = |s: &Session| s.doc().unwrap().revision;
    s.pointer(&PointerEvent::new(PointerKind::Down, 30.0, 35.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 60.0, 35.0), v).unwrap();
    assert_ne!(x0(&s), 10.0, "the preview moves it");
    let moved = revision(&s);
    s.pointer(&PointerEvent::new(PointerKind::Drag, 30.0, 35.0), v).unwrap();
    assert_eq!(x0(&s), 10.0);
    assert!(revision(&s) > moved, "views redraw it back at the start");
    s.pointer(&PointerEvent::new(PointerKind::Up, 30.0, 35.0), v).unwrap();
    assert_eq!(history(&s), before, "a drag back to the start");
    assert_eq!(s.journal.last().unwrap().0, "object.transform");
    // With a copy, a Move by 0 pt duplicates the object in one undo step.
    let count = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    let n = count(&s);
    s.execute("object.move", &json!({"dx": 0, "dy": 0, "copy": true})).unwrap();
    assert_eq!(history(&s), (before.0 + 1, 0, true));
    assert_eq!(count(&s), n + 1);
}

/// #1408: with anchors selected with Direct Selection, the Transform commands and tools transform
/// those anchors alone, about the centre of their own box; a copy still copies the whole object.
#[test]
fn transforms_act_on_direct_selected_anchors() {
    let mut s = session();
    let square = json!({"anchors": [{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 100, "y": 100}, {"x": 0, "y": 100}], "closed": true});
    let id = NodeId(s.execute("path.create", &square).unwrap()["id"].as_u64().unwrap());
    let points = |s: &Session| -> Vec<(f64, f64)> {
        let NodeKind::Path { path, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("a path") };
        path.subpaths[0].anchors.iter().map(|a| (a.p.x.round(), a.p.y.round())).collect()
    };
    let top = json!({"id": id.0, "anchors": [[0, 0], [0, 1]]});
    s.execute("select.anchors", &top).unwrap();
    let cases = [
        ("object.scale", json!({"sx": 50}), [(25.0, 0.0), (75.0, 0.0)]),
        ("object.scale", json!({"sx": 50, "origin": [0, 100]}), [(0.0, 50.0), (50.0, 50.0)]),
        ("object.rotate", json!({"angle": 90}), [(50.0, 50.0), (50.0, -50.0)]),
        ("object.reflect", json!({"axis": "vertical"}), [(100.0, 0.0), (0.0, 0.0)]),
        ("object.shear", json!({"angle": 45, "axis": "vertical", "origin": [0, 0]}), [(0.0, 0.0), (100.0, 100.0)]),
        ("object.move", json!({"dx": 10, "dy": -10}), [(10.0, -10.0), (110.0, -10.0)]),
        ("object.transform", json!({"matrix": [1, 0, 0, 1, 5, 5], "anchors": true}), [(5.0, 5.0), (105.0, 5.0)]),
    ];
    for (cmd, p, [a, b]) in cases {
        s.execute(cmd, &p).unwrap();
        assert_eq!(points(&s), [a, b, (100.0, 100.0), (0.0, 100.0)], "{cmd} {p}");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.anchors", &top).unwrap();
    }
    // Transform Again repeats it on the anchors.
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!(points(&s), [(20.0, 0.0), (120.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.anchors", &top).unwrap();
    // Without `anchors`, object.transform (the Selection tool's) takes the whole path, and so does a copy.
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 5]})).unwrap();
    assert_eq!(points(&s), [(5.0, 5.0), (105.0, 5.0), (105.0, 105.0), (5.0, 105.0)]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.anchors", &top).unwrap();
    let copies = s.execute("object.scale", &json!({"sx": 50, "copy": true})).unwrap();
    assert_eq!(copies["ids"].as_array().unwrap().len(), 1);
    assert_eq!(points(&s), [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], "the original stays");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.anchors", &top).unwrap();
    // The Scale tool: a drag from (100, 50) to (75, 50) halves the top edge about its centre (50, 0).
    let v = ViewInfo::default();
    s.select_tool("scale", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 50.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 75.0, 50.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 75.0, 50.0), v).unwrap();
    assert_eq!(points(&s), [(25.0, 0.0), (75.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
}

/// #1952: an optional number given as a string (`"60 mm"`) is an error naming the key, not a value
/// silently ignored; the object and its undo history stay as they were.
#[test]
fn a_string_for_an_optional_transform_number_is_an_error() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 40.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let before = history(&s);
    let bounds = |s: &Session| s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    let box0 = bounds(&s);
    let calls = [
        ("object.setBounds", json!({"width": "60 mm"})),
        ("object.setBounds", json!({"x": "abc"})),
        ("object.move", json!({"dx": "5"})),
        ("object.nudge", json!({"dy": true})),
        ("object.rotate", json!({"angle": "45"})),
        ("object.scale", json!({"sx": 50, "sy": "50%"})),
        ("object.shear", json!({"angle": [10]})),
    ];
    for (cmd, p) in calls {
        let key = p.as_object().unwrap().keys().rfind(|k| !p[*k].is_number()).unwrap().clone();
        match s.execute(cmd, &p) {
            Err(EngineError::BadParams { cmd: c, msg }) => {
                assert_eq!(c, cmd);
                assert!(msg.contains(&format!("`{key}`")), "{cmd}: {msg}");
            }
            other => panic!("{cmd} {p}: expected BadParams, got {other:?}"),
        }
        assert_eq!(history(&s), before, "{cmd} {p}");
        assert_eq!(bounds(&s), box0, "{cmd} {p}");
    }
    // A null is refused too; numbers and a key left out still work.
    assert!(s.execute("object.setBounds", &json!({"width": 60, "height": null})).is_err());
    assert_eq!(bounds(&s), box0);
    s.execute("object.setBounds", &json!({"width": 60})).unwrap();
    assert!((bounds(&s).width() - 60.0).abs() < 1e-9);
}

/// A transform option given as text or as another value that is not true or false (`"false"`, 1)
/// is an error naming the key, with Scale Strokes & Effects on. The object, its stroke and its undo
/// history stay as they were, and no copy is made. So is a null. False still works: `object.scale` with
/// `strokes: false` scales the object and leaves its stroke width as it is.
#[test]
fn a_boolean_given_as_text_for_a_transform_is_an_error() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "scaleStrokes", "value": true})).unwrap();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 40.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 5})).unwrap();
    let bounds = |s: &Session| s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    let state = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        (history(s), bounds(s), d.node(a).unwrap().appearance.stroke_width(), d.layers[0].children().unwrap().len())
    };
    let before = state(&s);
    let calls = [
        ("object.transform", json!({"matrix": [2, 0, 0, 2, 0, 0], "strokes": "false"}), "strokes"),
        ("object.transform", json!({"matrix": [1, 0, 0, 1, 5, 0], "anchors": "true"}), "anchors"),
        ("object.move", json!({"dx": 5, "copy": "true"}), "copy"),
        ("object.move", json!({"dx": 5, "objects": 0}), "objects"),
        ("object.nudge", json!({"dx": 1, "big": "true"}), "big"),
        ("object.nudge", json!({"dx": 1, "fine": "true"}), "fine"),
        ("object.rotate", json!({"angle": 45, "absolute": "true"}), "absolute"),
        ("object.scale", json!({"sx": 200, "strokes": "false"}), "strokes"),
        ("object.scale", json!({"sx": 200, "corners": [true]}), "corners"),
        ("object.scale", json!({"sx": 200, "corners": null}), "corners"),
        ("object.reflect", json!({"patterns": "true"}), "patterns"),
        ("object.shear", json!({"angle": 10, "typeAreas": 1}), "typeAreas"),
        ("object.transformAgain", json!({"copy": "true"}), "copy"),
        ("object.setBounds", json!({"width": 100, "proportional": "true"}), "proportional"),
        ("object.setBounds", json!({"width": 100, "copy": "false"}), "copy"),
    ];
    for (cmd, p, key) in calls {
        let r = s.execute(cmd, &p);
        let want = format!("`{key}` must be true or false");
        assert!(matches!(&r, Err(EngineError::BadParams { cmd: c, msg }) if c == cmd && *msg == want), "{cmd} {p}: {r:?}");
        assert_eq!(state(&s), before, "{cmd} {p}");
    }
    s.execute("object.scale", &json!({"sx": 200, "strokes": false, "copy": false})).unwrap();
    let (b, w) = (bounds(&s), s.doc().unwrap().doc.node(a).unwrap().appearance.stroke_width());
    assert_eq!((b.width(), w), (100.0, before.2));
}

/// Object Properties' opacity, Live Shape Properties' corner radius and polygon sides, and the
/// Transform panel's reference point given as text or as another value that is not a number are an
/// error naming the key, and so is Live Shape Properties' relative rounding given as anything but
/// true or false; the objects and the undo history stay as they were. A null is refused the same
/// way, and numbers still work.
#[test]
fn object_properties_live_shapes_and_bounds_refuse_a_number_or_boolean_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let poly = NodeId(s.execute("shape.polygon", &json!({"cx": 100, "cy": 100, "radius": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let mut calls = [
        ("object.setProps", json!({"id": a.0, "opacity": "50"}), "opacity"),
        ("object.setLiveShape", json!({"ids": [a.0], "radius": "5"}), "radius"),
        ("object.setLiveShape", json!({"ids": [poly.0], "sides": "8"}), "sides"),
        ("object.setBounds", json!({"width": 40, "reference": "0"}), "reference"),
        ("object.setBounds", json!({"width": 40, "reference": 0, "x": null}), "x"),
    ]
    .map(|(cmd, p, key)| not_a_number(cmd, p, key))
    .to_vec();
    calls.push(not_a_switch("object.setLiveShape", json!({"ids": [a.0], "radius": 5, "relativeRadii": "true"}), "relativeRadii"));
    let wrong = not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    s.execute("object.setProps", &json!({"id": a.0, "opacity": 50})).unwrap();
    s.execute("object.setBounds", &json!({"width": 40, "reference": 0})).unwrap();
    let n = s.doc().unwrap().doc.node(a).unwrap().clone();
    assert_eq!((n.opacity, n.geometric_bounds().unwrap()), (0.5, craft_geom::Rect::new(0.0, 0.0, 40.0, 20.0)));
}

/// The shape tools' commands and the Pen's `path.create` refuse a number or an on/off option given
/// as text or as another value of the wrong kind, null included, naming the key, and draw nothing.
#[test]
fn shape_commands_refuse_a_number_or_boolean_given_as_text() {
    let mut s = session();
    let star = json!({"cx": 100, "cy": 100, "radius1": 20});
    let flare = json!({"cx": 100, "cy": 100});
    let spiral = json!({"cx": 100, "cy": 100, "radius": 40});
    let with = |base: &serde_json::Value, key: &str, v: serde_json::Value| {
        let mut p = base.clone();
        p[key] = v;
        p
    };
    let mut calls: Vec<_> = [
        ("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10, "radius": "2"}), "radius"),
        ("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 20, "rotation": "45"}), "rotation"),
        ("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 20, "sides": "8"}), "sides"),
        ("shape.star", with(&star, "radius2", json!("10")), "radius2"),
        ("shape.star", with(&star, "rotation", json!([45])), "rotation"),
        ("shape.star", with(&star, "points", json!("7")), "points"),
        ("shape.flare", with(&flare, "diameter", json!("100")), "diameter"),
        ("shape.flare", with(&flare, "opacity", json!("50")), "opacity"),
        ("shape.flare", with(&flare, "largest", json!(true)), "largest"),
        ("shape.flare", with(&flare, "rays", json!("15")), "rays"),
        ("shape.flare", with(&flare, "rotation", json!("90")), "rotation"),
        ("shape.flare", json!({"cx": 100, "cy": 100, "x2": "300", "y2": 300}), "x2"),
        ("shape.flare", with(&flare, "direction", json!("45")), "direction"),
        ("shape.flare", with(&flare, "seed", json!("7")), "seed"),
        ("shape.flare", with(&flare, "ringSeed", json!("7")), "ringSeed"),
        ("shape.spiral", with(&spiral, "decay", json!("80")), "decay"),
        ("shape.spiral", with(&spiral, "segments", json!("10")), "segments"),
        ("shape.star", with(&star, "radius2", json!(null)), "radius2"),
        ("shape.flare", with(&flare, "x2", json!(null)), "x2"),
    ]
    .into_iter()
    .map(|(cmd, p, key)| not_a_number(cmd, p, key))
    .collect();
    calls.extend(
        [
            ("shape.spiral", with(&spiral, "clockwise", json!("false")), "clockwise"),
            ("shape.arc", json!({"x1": 0, "y1": 0, "x2": 50, "y2": 50, "closed": "true"}), "closed"),
            ("path.create", json!({"anchors": [{"x": 0, "y": 0}, {"x": 50, "y": 0}], "closed": 1}), "closed"),
        ]
        .map(|(cmd, p, key)| not_a_switch(cmd, p, key)),
    );
    let wrong = not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    s.execute("shape.star", &json!({"cx": 100, "cy": 100, "radius1": 20})).unwrap();
    s.execute("shape.flare", &json!({"cx": 100, "cy": 100, "diameter": 50, "seed": 7})).unwrap();
    s.execute("shape.arc", &json!({"x1": 0, "y1": 0, "x2": 50, "y2": 50, "closed": false})).unwrap();
}

/// `path.create` given path data (`d`) refuses a `closed` other than true or false, as it does with
/// `anchors`, and draws nothing; with true or false it draws the path data, which alone decides
/// whether the path is closed.
#[test]
fn path_create_with_path_data_refuses_closed_given_as_text() {
    let mut s = session();
    let d = "M0 0 L10 0 L10 10";
    let calls = [json!("true"), json!(1), json!([true]), json!(null)].map(|v| not_a_switch("path.create", json!({"d": d, "closed": v}), "closed"));
    let wrong = not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    for closed in [json!(true), json!(false)] {
        let id = NodeId(s.execute("path.create", &json!({"d": d, "closed": closed})).unwrap()["id"].as_u64().unwrap());
        let NodeKind::Path { path, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("a path") };
        assert_eq!((path.subpaths.len(), path.anchor_count(), path.is_closed()), (1, 3, false), "closed: {closed}");
    }
}

/// #1824: with anchors selected with Direct Selection, the Transform panel's X/Y/W/H
/// (`object.setBounds`) are the box around those anchors, and only they move or scale.
#[test]
fn set_bounds_acts_on_direct_selected_anchors() {
    let mut s = session();
    let square = json!({"anchors": [{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 100, "y": 100}, {"x": 0, "y": 100}], "closed": true});
    let id = NodeId(s.execute("path.create", &square).unwrap()["id"].as_u64().unwrap());
    let points = |s: &Session| -> Vec<(f64, f64)> {
        let NodeKind::Path { path, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("a path") };
        path.subpaths[0].anchors.iter().map(|a| (a.p.x.round(), a.p.y.round())).collect()
    };
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1]]})).unwrap();
    s.execute("object.setBounds", &json!({"x": 130, "reference": 0})).unwrap();
    assert_eq!(points(&s), [(0.0, 0.0), (130.0, 0.0), (100.0, 100.0), (0.0, 100.0)], "only the selected anchor moves");
    s.execute("object.setBounds", &json!({"y": 20, "reference": 4})).unwrap();
    assert_eq!(points(&s), [(0.0, 0.0), (130.0, 20.0), (100.0, 100.0), (0.0, 100.0)]);
    // Two anchors: W scales their box about the reference point, the others stay.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2], [0, 3]]})).unwrap();
    s.execute("object.setBounds", &json!({"width": 50, "reference": 3})).unwrap();
    assert_eq!(points(&s), [(0.0, 0.0), (130.0, 20.0), (50.0, 100.0), (0.0, 100.0)]);
    // The path selected whole moves as a whole.
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.setBounds", &json!({"x": 10, "reference": 0})).unwrap();
    assert_eq!(points(&s), [(10.0, 0.0), (140.0, 20.0), (60.0, 100.0), (10.0, 100.0)]);
}

/// `object.setBounds` reads a `reference` past 8 as 8, the bottom-right point, as
/// `object.transformEach` does, for a path selected whole and for direct-selected anchors. Before,
/// 9 read as the bottom-left point, 2^32 as the bottom center, and a 32-bit build read 2^32 as the
/// top-left point.
#[test]
fn set_bounds_reads_a_reference_past_8_as_8() {
    for reference in [9, 1u64 << 32] {
        for anchors in [false, true] {
            let mut s = session();
            let square = json!({"anchors": [{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 100, "y": 100}, {"x": 0, "y": 100}], "closed": true});
            let id = NodeId(s.execute("path.create", &square).unwrap()["id"].as_u64().unwrap());
            if anchors {
                s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1], [0, 2], [0, 3]]})).unwrap();
            } else {
                s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            }
            s.execute("object.setBounds", &json!({"width": 50, "height": 50, "reference": reference})).unwrap();
            let NodeKind::Path { path, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("a path") };
            let points: Vec<(f64, f64)> = path.subpaths[0].anchors.iter().map(|a| (a.p.x.round(), a.p.y.round())).collect();
            assert_eq!(points, [(50.0, 50.0), (100.0, 50.0), (100.0, 100.0), (50.0, 100.0)], "reference {reference}, anchors {anchors}");
        }
    }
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

/// Arrange commands that leave the stacking order as it is record no undo step: Bring to Front and
/// Bring Forward on the front objects, Send to Back and Send Backward on the back ones, and Send to
/// Current Layer on objects already on top of the current layer.
#[test]
fn an_arrange_that_changes_no_order_records_no_undo_step() {
    let mut s = session();
    let ids = [0.0, 30.0, 60.0].map(|x| rect(&mut s, x, 0.0, 20.0, 20.0));
    let order = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>();
    let calls = [
        (vec![ids[2]], "object.arrange.bringToFront"),
        (vec![ids[2]], "object.arrange.bringForward"),
        (vec![ids[0]], "object.arrange.sendToBack"),
        (vec![ids[0]], "object.arrange.sendBackward"),
        (vec![ids[2]], "object.arrange.sendToCurrentLayer"),
        (vec![ids[1], ids[2]], "object.arrange.bringToFront"),
        (vec![ids[1], ids[2]], "object.arrange.bringForward"),
        (vec![ids[0], ids[1]], "object.arrange.sendToBack"),
        (vec![ids[0], ids[1]], "object.arrange.sendBackward"),
        (vec![ids[1], ids[2]], "object.arrange.sendToCurrentLayer"),
    ];
    for (sel, c) in calls {
        select_with_a_step_to_redo(&mut s, &sel);
        let before = history(&s);
        s.execute(c, &json!({})).unwrap();
        assert_eq!(history(&s), before, "{c} {sel:?}");
        assert_eq!(order(&s), ids, "{c} {sel:?}");
    }
    // Bring to Front on the back object is one undo step, and it clears Redo.
    select_with_a_step_to_redo(&mut s, &[ids[0]]);
    let undo = history(&s).0;
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    assert_eq!(history(&s), (undo + 1, 0, true));
    assert_eq!(order(&s), [ids[1], ids[2], ids[0]]);
}

/// Ungroup, Release Compound Path and Release Clipping Mask with none of their objects selected,
/// and Expand Shape with no live shape selected, record no undo step and keep the selection and its
/// key object.
#[test]
fn ungroup_release_and_expand_shape_with_nothing_to_act_on_record_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 40.0, 0.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    // Expand Shape makes the two rectangles plain paths in one undo step.
    let undo = history(&s).0;
    s.execute("object.expandShape", &json!({})).unwrap();
    assert_eq!(history(&s).0, undo + 1);
    select_with_a_step_to_redo(&mut s, &[a, b]);
    s.execute("select.key", &json!({"id": a.0})).unwrap();
    let (before, selection) = (history(&s), s.doc().unwrap().selection.clone());
    assert_eq!(selection.key, Some(a));
    for c in ["object.ungroup", "object.compoundPath.release", "object.clippingMask.release", "object.expandShape"] {
        s.execute(c, &json!({})).unwrap();
        assert_eq!(history(&s), before, "{c}");
        assert_eq!(s.doc().unwrap().selection, selection, "{c}");
        assert_eq!(s.journal.last().unwrap().0, c);
    }
    // Ungroup with a group selected is one undo step.
    s.execute("object.group", &json!({})).unwrap();
    let undo = history(&s).0;
    s.execute("object.ungroup", &json!({})).unwrap();
    assert_eq!(history(&s).0, undo + 1);
}

/// Unlock All with nothing locked and Show All with nothing hidden record no undo step and keep the
/// selection. Lock with every selected object already locked and Hide with every one already
/// hidden record no undo step and deselect them.
#[test]
fn lock_hide_unlock_all_and_show_all_with_nothing_to_do_record_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    select_with_a_step_to_redo(&mut s, &[a]);
    let before = history(&s);
    for c in ["object.unlockAll", "object.showAll"] {
        assert_eq!(s.execute(c, &json!({})).unwrap(), json!({"count": 0}), "{c}");
        assert_eq!(history(&s), before, "{c}");
        assert_eq!(s.doc().unwrap().selection.objects, [a], "{c}");
    }
    // With the object locked or hidden, each is one undo step that selects it.
    for (off, on) in [("object.lock", "object.unlockAll"), ("object.hide", "object.showAll")] {
        s.execute(off, &json!({})).unwrap();
        let undo = history(&s).0;
        assert_eq!(s.execute(on, &json!({})).unwrap(), json!({"count": 1}), "{on}");
        assert_eq!(history(&s).0, undo + 1, "{on}");
        assert_eq!(s.doc().unwrap().selection.objects, [a], "{on}");
    }
    // Object Properties locks (then hides) a new rectangle `b`, and `select.set` selects it.
    // Lock (then Hide) deselects it and records no undo step. With `a` selected too, it is one
    // undo step.
    for (c, props) in [("object.lock", json!({"locked": true})), ("object.hide", json!({"visible": false}))] {
        let b = rect(&mut s, 40.0, 0.0, 20.0, 20.0);
        s.execute("object.setProps", &props).unwrap();
        select_with_a_step_to_redo(&mut s, &[a]);
        s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
        let before = history(&s);
        s.execute(c, &json!({})).unwrap();
        assert_eq!(history(&s), before, "{c}");
        assert!(s.doc().unwrap().selection.objects.is_empty(), "{c}");
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        s.execute(c, &json!({})).unwrap();
        assert_eq!(history(&s), (before.0 + 1, 0, true), "{c} with a");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// Unlock All and Show All with `scope: "group"` unlock or show only the objects inside the groups
/// that hold the selected objects: the group nearest above a selected object, or a selected group
/// itself. With no selected object in a group they are refused and change nothing.
#[test]
fn unlock_all_and_show_all_within_the_groups_of_the_selection() {
    let mut s = session();
    let ids = |s: &mut Session, cmd: &str| NodeId(s.execute(cmd, &json!({})).unwrap()["id"].as_u64().unwrap());
    let [a, b, m, k, h, s1, s2, j, j2] = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0].map(|i| rect(&mut s, i * 30.0, 0.0, 20.0, 20.0));
    // `g` holds `m`, `k`, `h` and the group `sub`, which holds `s1` and `s2`; `other` holds `j` and `j2`.
    s.execute("select.set", &json!({"ids": [s1.0, s2.0]})).unwrap();
    let sub = ids(&mut s, "object.group");
    s.execute("select.set", &json!({"ids": [m.0, k.0, h.0, sub.0]})).unwrap();
    let g = ids(&mut s, "object.group");
    s.execute("select.set", &json!({"ids": [j.0, j2.0]})).unwrap();
    let other = ids(&mut s, "object.group");
    for id in [a, k, s1, j] {
        s.execute("layer.setProps", &json!({"id": id.0, "locked": true})).unwrap();
    }
    s.execute("layer.setProps", &json!({"id": h.0, "visible": false})).unwrap();
    let locked = |s: &Session| [a, k, s1, j].map(|id| s.doc().unwrap().doc.node(id).unwrap().locked);
    let group = json!({"scope": "group"});

    // A member of `g`, or `g` itself, selected: `k` and `s1` inside `sub` are unlocked and selected.
    for selected in [m, g] {
        s.execute("select.set", &json!({"ids": [selected.0]})).unwrap();
        let before = history(&s);
        assert_eq!(s.execute("object.unlockAll", &group).unwrap(), json!({"count": 2}), "{selected:?}");
        assert_eq!(locked(&s), [true, false, false, true], "{selected:?}");
        assert_eq!(s.doc().unwrap().selection.objects, [k, s1], "{selected:?}");
        assert_eq!(history(&s).0, before.0 + 1, "{selected:?}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // `s2` selected: only `sub` counts. With `m` selected too, `sub`'s objects are taken once.
    for (selected, count) in [(vec![s2.0], 1), (vec![m.0, s2.0], 2)] {
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        assert_eq!(s.execute("object.unlockAll", &group).unwrap(), json!({"count": count}), "{selected:?}");
        assert!(!s.doc().unwrap().doc.node(s1).unwrap().locked, "{selected:?}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // Show All within `g` shows `h` and selects it; `other` holds nothing hidden.
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    assert_eq!(s.execute("object.showAll", &group).unwrap(), json!({"count": 1}));
    assert_eq!(s.doc().unwrap().selection.objects, [h]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    assert_eq!(s.execute("object.showAll", &group).unwrap(), json!({"count": 0}));

    // `b`, outside every group, or nothing selected: refused, and nothing changes.
    for selected in [vec![b.0], vec![]] {
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        let (doc, before) = (s.doc().unwrap().doc.clone(), history(&s));
        for cmd in ["object.unlockAll", "object.showAll"] {
            let e = s.execute(cmd, &group).unwrap_err();
            assert!(matches!(&e, EngineError::Other(msg) if msg == "nothing selected is in a group"), "{cmd}: {e:?}");
        }
        assert!(s.doc().unwrap().doc == doc && history(&s) == before, "{selected:?}");
    }
    // Any other scope is refused; `scope: "document"` and no scope take the whole document.
    let e = s.execute("object.unlockAll", &json!({"scope": "layer"})).unwrap_err();
    assert!(matches!(&e, EngineError::BadParams { msg, .. } if msg == "`scope` must be one of document, group"), "{e:?}");
    assert_eq!(s.execute("object.unlockAll", &json!({"scope": "document"})).unwrap(), json!({"count": 4}));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute("object.showAll", &json!({})).unwrap(), json!({"count": 1}));
}

/// Set Bounds with the current position and size records no undo step on a rotated object, with
/// and without Use Preview Bounds, and on an unrotated object with Use Preview Bounds. In these
/// cases computing the transform can leave a rounding error in it.
#[test]
fn set_bounds_with_the_current_position_and_size_records_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 40.0, 30.0);
    s.execute("stroke.set", &json!({"weight": 5})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let c = rect(&mut s, 0.1, 0.05, 10.1, 6.06);
    s.execute("stroke.set", &json!({"weight": 0.3})).unwrap();
    select_with_a_step_to_redo(&mut s, &[a]);
    let before = history(&s);
    for (id, preview) in [(a, false), (a, true), (c, true)] {
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
        // The Transform panel's values: X and Y place the reference point, W and H are the sides.
        let b = s.transform_box(&[id]).unwrap();
        let (rp, w, h) = (b.reference_point(4), b.rect.width(), b.rect.height());
        for p in [json!({}), json!({"x": rp.x, "y": rp.y, "width": w, "height": h}), json!({"width": w, "proportional": true})] {
            assert_eq!(s.execute("object.setBounds", &p).unwrap(), json!({"ids": [id.0]}), "{p}");
            assert_eq!(history(&s), before, "{id:?}, Use Preview Bounds {preview}: {p}");
            assert_eq!(s.journal.last().unwrap().0, "object.setBounds");
        }
    }
    // A new width is one undo step, and it clears Redo.
    s.execute("object.setBounds", &json!({"width": 50})).unwrap();
    assert_eq!(history(&s), (before.0 + 1, 0, true));
}

/// Object Properties with the values the objects already have records no undo step: every
/// property, data already set or already absent, and no object. A value that differs on one of
/// the objects is one undo step, and an id that names no object is still an error.
#[test]
fn object_properties_already_set_record_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 40.0, 0.0, 20.0, 20.0);
    let set = json!({"ids": [a.0], "name": "A", "opacity": 50, "blend": "Multiply", "knockout": "on", "data": {"pivot": "1,2"}});
    s.execute("object.setProps", &set).unwrap();
    select_with_a_step_to_redo(&mut s, &[a, b]);
    let before = history(&s);
    let defaults = json!({
        "id": b.0, "name": "", "visible": true, "locked": false, "opacity": 100, "blend": "Normal", "isolate": false,
        "knockout": "neutral", "knockoutShape": false, "data": {"pivot": null}
    });
    let calls =
        [set, defaults, json!({"id": a.0, "data": {"data-pivot": "1,2", "other": null}}), json!({"visible": true}), json!({}), json!({"ids": []})];
    for p in calls {
        s.execute("object.setProps", &p).unwrap();
        assert_eq!(history(&s), before, "{p}");
        assert_eq!(s.journal.last().unwrap(), &("object.setProps".to_string(), p));
    }
    // `a` already has 50% opacity, and `b` does not.
    s.execute("object.setProps", &json!({"opacity": 50})).unwrap();
    assert_eq!(history(&s), (before.0 + 1, 0, true));
    assert!(s.execute("object.setProps", &json!({"ids": [999999], "visible": true})).is_err());
}

/// Object Properties refuses `visible`, `locked`, `isolate` or `knockoutShape` given as text or as
/// another value that is not true or false, naming the key, and leaves the object and the undo
/// history as they were; so is a null. True and false still set the value, and a key left out
/// leaves it as it is.
#[test]
fn object_properties_refuse_a_boolean_given_as_text() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let props = |s: &Session| {
        let n = s.doc().unwrap().doc.node(a).unwrap().clone();
        (n.visible, n.locked, n.isolate, n.knockout_shape)
    };
    let before = (history(&s), props(&s));
    for (key, p) in [
        ("visible", json!({"id": a.0, "visible": "false"})),
        ("locked", json!({"id": a.0, "locked": "true"})),
        ("locked", json!({"id": a.0, "locked": null})),
        ("isolate", json!({"id": a.0, "opacity": 50, "isolate": 1})),
        ("knockoutShape", json!({"id": a.0, "knockoutShape": [true]})),
    ] {
        let r = s.execute("object.setProps", &p);
        let want = format!("`{key}` must be true or false");
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{p}: {r:?}");
        assert_eq!((history(&s), props(&s)), before, "{p}");
    }
    s.execute("object.setProps", &json!({"id": a.0, "visible": false, "isolate": true})).unwrap();
    assert_eq!(props(&s), (false, false, true, false));
}

/// Live Shape Properties that a shape already has record no undo step: a polygon's sides, angle,
/// radius, side length and equal sides, an ellipse's pie, Invert Pie on a whole ellipse, and the
/// radius and kind its corners have (given corners, the Direct-Selected one, or all). A value that
/// differs is one undo step. Setting the radius of a rectangle that kept a scale in its transform
/// is one undo step too, because it folds the scale into the rectangle's size.
#[test]
fn live_shape_properties_already_set_record_no_undo_step() {
    let mut s = session();
    let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
    let r = rect(&mut s, 0.0, 0.0, 100.0, 60.0);
    let polygon = id(s.execute("shape.polygon", &json!({"cx": 300, "cy": 100, "radius": 50, "sides": 6})).unwrap());
    let ellipse = id(s.execute("shape.ellipse", &json!({"x": 0, "y": 200, "width": 80, "height": 40})).unwrap());
    let star = id(s.execute("shape.star", &json!({"cx": 300, "cy": 300, "radius1": 60, "radius2": 30})).unwrap());
    // The rectangle's corners get 8 pt radii, its top-right corner gets 12 pt, and the polygon gets
    // 30 pt sides.
    for p in [json!({"id": r.0, "radius": 8}), json!({"id": r.0, "corners": [1], "radius": 12}), json!({"id": polygon.0, "sideLength": 30})] {
        s.execute("object.setLiveShape", &p).unwrap();
    }
    let NodeKind::Path { live: Some(l), .. } = &s.doc().unwrap().doc.node(polygon).unwrap().kind else { panic!("not a live polygon") };
    let (angle, radius) = (l.polygon_angle().unwrap(), l.polygon_radius().unwrap());
    select_with_a_step_to_redo(&mut s, &[r, polygon, ellipse, star]);
    let before = history(&s);
    let calls = [
        json!({"id": polygon.0, "sides": 6, "polygonAngle": angle, "polygonRadius": radius, "makeSidesEqual": true}),
        json!({"id": polygon.0, "sideLength": 30, "kind": "round"}),
        json!({"id": ellipse.0, "pieStart": 0, "pieEnd": 360}),
        json!({"id": ellipse.0, "invertPie": true}),
        json!({"id": r.0, "corners": [0, 2, 3], "radius": 8, "kind": "round"}),
        json!({"items": [{"id": r.0, "corners": [1]}], "radius": 12}),
        json!({"id": star.0, "radius": 0}),
    ];
    for p in calls {
        s.execute("object.setLiveShape", &p).unwrap();
        assert_eq!(history(&s), before, "{p}");
        assert_eq!(s.journal.last().unwrap(), &("object.setLiveShape".to_string(), p));
    }
    // With an anchor of the top-left corner direct-selected, the radius applies to that corner.
    s.execute("select.anchors", &json!({"id": r.0, "anchors": [[0, 0]]})).unwrap();
    s.execute("object.setLiveShape", &json!({"radius": 8})).unwrap();
    assert_eq!(history(&s), before, "the Direct-Selected corner");
    for p in [json!({"id": polygon.0, "sides": 7}), json!({"id": ellipse.0, "pieEnd": 90}), json!({"radius": 9})] {
        let undo = history(&s).0;
        s.execute("object.setLiveShape", &p).unwrap();
        assert_eq!(history(&s).0, undo + 1, "{p}");
    }
    // The rectangle is now 50 × 60 pt with 10 pt corners, stretched to 100 × 60 pt by its
    // transform, as files from before #291 saved it. Setting the radius its corners show makes the
    // corners circles.
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { path, live: Some(live), .. } = &mut d.node_mut(r).unwrap().kind else { panic!("not a live rectangle") };
        let xf = Affine::scale_non_uniform(2.0, 1.0);
        **live = vectorcraft_doc::LiveShape::Rectangle { w: 50.0, h: 60.0, radii: [10.0; 4], kinds: Default::default(), radii_relative: false, xf };
        *path = live.to_path();
    }
    let shown = vectorcraft_doc::LiveCorners::of(s.doc().unwrap().doc.node(r).unwrap()).unwrap().radius(0);
    let undo = history(&s).0;
    s.execute("object.setLiveShape", &json!({"id": r.0, "radius": shown})).unwrap();
    assert_eq!(history(&s).0, undo + 1, "a stretched rectangle");
}

#[test]
fn rectangle_tool_draws() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("rectangle", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 60.0, 40.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 110.0, 60.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 110.0, 60.0), v).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers[0].children().unwrap().len(), 1);
    let b = d.layers[0].children().unwrap()[0].geometric_bounds().unwrap();
    assert_eq!((b.width(), b.height()), (100.0, 50.0));
    assert_eq!(s.doc().unwrap().history.undo.len(), 1);
}

#[test]
fn pen_tool_draws_closed_path() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("pen", v).unwrap();
    for (x, y) in [(10.0, 10.0), (100.0, 10.0), (100.0, 100.0)] {
        s.pointer(&PointerEvent::new(PointerKind::Down, x, y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, x, y), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 10.0, 10.0), v).unwrap();
    let d = &s.doc().unwrap().doc;
    let n = &d.layers[0].children().unwrap()[0];
    let p = n.path_data().unwrap();
    assert_eq!(p.anchor_count(), 3);
    assert!(p.is_closed());
}

/// Auto Add/Delete: a Pen click on a selected path's segment adds an anchor, unless General →
/// Disable Auto Add/Delete is on.
#[test]
fn pen_click_on_a_selected_path_adds_an_anchor_unless_disabled() {
    let mut s = session();
    let v = ViewInfo::default();
    let r = s.execute("path.create", &json!({"anchors": [{"x": 10, "y": 100}, {"x": 110, "y": 100}, {"x": 210, "y": 100}]})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.all", &json!({})).unwrap();
    s.select_tool("pen", v).unwrap();
    let click = |s: &mut Session| {
        s.pointer(&PointerEvent::new(PointerKind::Down, 60.0, 101.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 60.0, 101.0), v).unwrap();
    };
    click(&mut s);
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers[0].children().unwrap().len(), 1);
    assert_eq!(d.node(id).unwrap().path_data().unwrap().anchor_count(), 4);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("prefs.set", &json!({"key": "disableAutoAddDelete", "value": true})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    click(&mut s);
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers[0].children().unwrap().len(), 2, "a new path starts");
    assert_eq!(d.node(id).unwrap().path_data().unwrap().anchor_count(), 3);
}

/// Pen interactions exercised through the real preview/commit and undo machinery.
mod pen_interactions {
    use super::*;
    use craft_geom::{AnchorKind, PathData, Point};
    use vectorcraft_tools::{Cursor, Mods};

    fn gesture(s: &mut Session, pts: &[(f64, f64)], mods: Mods, v: ViewInfo) {
        let (first, last) = (pts[0], pts[pts.len() - 1]);
        s.pointer(&PointerEvent::new(PointerKind::Down, first.0, first.1).with_mods(mods), v).unwrap();
        for &(x, y) in &pts[1..] {
            s.pointer(&PointerEvent::new(PointerKind::Drag, x, y).with_mods(mods), v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, last.0, last.1).with_mods(mods), v).unwrap();
    }

    fn path(s: &Session, id: NodeId) -> PathData {
        s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
    }

    fn curve() -> (Session, NodeId, ViewInfo) {
        let mut s = session();
        let v = ViewInfo::default();
        s.select_tool("pen", v).unwrap();
        gesture(&mut s, &[(100.0, 300.0)], Mods::default(), v);
        gesture(&mut s, &[(213.0, 313.0), (233.0, 333.0), (253.0, 353.0)], Mods::default(), v);
        let id = s.doc().unwrap().selection.objects[0];
        assert_eq!(path(&s, id).anchor_count(), 2);
        (s, id, v)
    }

    fn nearby_endpoints(zoom: f64) -> (Session, NodeId, ViewInfo) {
        let mut s = session();
        let v = ViewInfo { zoom, smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
        let end_x = 100.0 + 6.0 / zoom;
        let created = s
            .execute(
                "path.create",
                &json!({"anchors": [
                    {"x": 100.0, "y": 300.0},
                    {"x": end_x, "y": 300.0, "in": [end_x, 280.0], "out": [end_x, 320.0]}
                ]}),
            )
            .unwrap();
        let id = NodeId(created["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("prefs.set", &json!({"key": "selectionTolerance", "value": 8})).unwrap();
        s.select_tool("pen", v).unwrap();
        (s, id, v)
    }

    #[test]
    fn overlapping_endpoints_convert_the_terminal_anchor_without_closing_and_undo() {
        for zoom in [0.5, 1.0, 2.0] {
            for grid in [false, true] {
                for alt in [false, true] {
                    let (mut s, id, v) = nearby_endpoints(zoom);
                    let v = ViewInfo { snap_to_grid: grid, ..v };
                    let before = path(&s, id);
                    let last = before.subpaths[0].anchors[1];
                    gesture(&mut s, &[(last.p.x, last.p.y)], Mods::default(), v);
                    let steps = s.doc().unwrap().history.undo.len();
                    let mods = Mods { alt, ..Mods::default() };
                    assert_eq!(s.cursor(last.p, mods, v), Cursor::PenConvert);
                    gesture(&mut s, &[(last.p.x, last.p.y)], mods, v);
                    let converted = path(&s, id);
                    assert!(!converted.is_closed(), "zoom={zoom}, grid={grid}, alt={alt}");
                    assert_eq!(converted.anchor_count(), 2);
                    assert_eq!(converted.subpaths[0].anchors[0], before.subpaths[0].anchors[0]);
                    let a = converted.subpaths[0].anchors[1];
                    assert_eq!(a.h_out, a.p);
                    assert_eq!(a.h_in, if alt { a.p } else { last.h_in });
                    assert!(!s.in_interaction() && !s.tool_busy());
                    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
                    s.execute("edit.undo", &json!({})).unwrap();
                    assert_eq!(path(&s, id), before);
                    s.execute("edit.redo", &json!({})).unwrap();
                    assert_eq!(path(&s, id), converted);
                }
            }
        }
    }

    #[test]
    fn overlapping_endpoints_reverse_from_the_first_anchor_and_undo() {
        for zoom in [0.5, 1.0, 2.0] {
            for grid in [false, true] {
                let (mut s, id, v) = nearby_endpoints(zoom);
                let v = ViewInfo { snap_to_grid: grid, ..v };
                let before = path(&s, id);
                let first = before.subpaths[0].anchors[0].p;
                let steps = s.doc().unwrap().history.undo.len();
                assert_eq!(s.cursor(first, Mods::default(), v), Cursor::PenContinue);
                gesture(&mut s, &[(first.x, first.y)], Mods::default(), v);
                let reversed = path(&s, id);
                assert_eq!(reversed.subpaths[0].anchors[0].p, before.subpaths[0].anchors[1].p);
                assert_eq!(reversed.subpaths[0].anchors[1].p, first);
                assert!(!reversed.is_closed());
                assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(path(&s, id), before);
                s.execute("edit.redo", &json!({})).unwrap();
                assert_eq!(path(&s, id), reversed);
                gesture(&mut s, &[(400.0, 500.0)], Mods::default(), v);
                let extended = path(&s, id);
                assert_eq!(extended.anchor_count(), 3);
                assert_eq!(extended.subpaths[0].anchors.to_vec()[..2], reversed.subpaths[0].anchors);
                assert!(!s.in_interaction() && !s.tool_busy());
                assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1);
            }
        }
    }

    /// #544: snapping and the configured pick radius must not steal a terminal-anchor press.
    #[test]
    fn terminal_conversion_keeps_the_curve_and_is_undoable() {
        let (mut s, id, v) = curve();
        let before = path(&s, id);
        let steps = s.doc().unwrap().history.undo.len();
        s.execute("prefs.set", &json!({"key": "selectionTolerance", "value": 8})).unwrap();
        let v = ViewInfo { zoom: 2.0, snap_to_grid: true, ..v };
        let pos = Point::new(213.0, 316.0); // Six screen pixels from the anchor.
        assert_eq!(s.cursor(pos, Mods::default(), v), Cursor::PenConvert);
        gesture(&mut s, &[(pos.x, pos.y)], Mods::default(), v);
        let converted = path(&s, id);
        let last = converted.subpaths[0].anchors[1];
        assert_eq!(last.p, Point::new(213.0, 313.0));
        assert_eq!(last.h_in, before.subpaths[0].anchors[1].h_in);
        assert_eq!(last.h_out, last.p);
        assert_eq!(last.kind, AnchorKind::Corner);
        assert_eq!(converted.to_bezpath(), before.to_bezpath(), "the completed curve is untouched");
        assert_eq!(converted.anchor_count(), 2);
        assert!(!s.in_interaction());
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(&s, id), before);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(path(&s, id), converted);
        gesture(&mut s, &[(300.0, 400.0)], Mods::default(), v);
        let extended = path(&s, id);
        assert_eq!(extended.anchor_count(), 3);
        assert_eq!(extended.subpaths[0].anchors.to_vec()[..2], converted.subpaths[0].anchors);
        assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1);
    }

    #[test]
    fn terminal_handle_drag_keeps_the_incoming_handle_and_shift_constraint() {
        let (mut s, id, v) = curve();
        let before = path(&s, id);
        let steps = s.doc().unwrap().history.undo.len();
        let shift = Mods { shift: true, ..Mods::default() };
        gesture(&mut s, &[(213.0, 313.0), (223.0, 323.0), (233.0, 343.0), (243.0, 353.0)], shift, v);
        let moved = path(&s, id);
        let last = moved.subpaths[0].anchors[1];
        assert_eq!(last.h_in, before.subpaths[0].anchors[1].h_in);
        assert_eq!(last.h_out, last.p + craft_geom::constrain_angle(Point::new(243.0, 353.0) - last.p, 45.0));
        assert_eq!(moved.to_bezpath(), before.to_bezpath());
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "all previews are one undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(&s, id), before);
    }

    /// #516: the last anchor honors Alt's Anchor Point behavior, and drawing continues afterwards.
    #[test]
    fn alt_on_the_terminal_anchor_converts_both_handles_and_resumes() {
        let (mut s, id, v) = curve();
        let alt = Mods { alt: true, ..Mods::default() };
        gesture(&mut s, &[(213.0, 313.0), (243.0, 343.0), (243.0, 353.0)], alt, v);
        let last = path(&s, id).subpaths[0].anchors[1];
        assert_eq!(last.kind, AnchorKind::Smooth);
        assert_eq!(last.h_in, Point::new(183.0, 273.0));
        assert_eq!(last.h_out, Point::new(243.0, 353.0));
        gesture(&mut s, &[(213.0, 313.0)], alt, v);
        let last = path(&s, id).subpaths[0].anchors[1];
        assert_eq!((last.h_in, last.h_out), (last.p, last.p));
        gesture(&mut s, &[(300.0, 400.0)], Mods::default(), v);
        assert_eq!(path(&s, id).anchor_count(), 3);
        assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1);
    }

    #[test]
    fn modifiers_on_a_subsequent_anchor_keep_the_retracted_terminal_curve() {
        let (mut s, id, v) = curve();
        let v = ViewInfo { smart_guides: false, snap_to_point: false, ..v };
        gesture(&mut s, &[(213.0, 313.0)], Mods::default(), v);
        let before = path(&s, id);
        let steps = s.doc().unwrap().history.undo.len();
        let alt = Mods { alt: true, ..Mods::default() };
        for (kind, x, y, mods) in [
            (PointerKind::Down, 310.0, 430.0, Mods::default()),
            (PointerKind::Drag, 340.0, 450.0, Mods::default()),
            (PointerKind::Drag, 370.0, 480.0, alt),
            (PointerKind::Drag, 380.0, 500.0, Mods { space: true, ..alt }),
            (PointerKind::Drag, 380.0, 490.0, Mods { shift: true, ..alt }),
            (PointerKind::Up, 380.0, 490.0, Mods::default()),
        ] {
            s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), v).unwrap();
        }
        let extended = path(&s, id);
        assert_eq!(extended.anchor_count(), 3);
        assert_eq!(extended.subpaths[0].anchors.to_vec()[..2], before.subpaths[0].anchors);
        let a = extended.subpaths[0].anchors[2];
        assert_eq!(a.p, Point::new(320.0, 450.0));
        assert_eq!(a.h_in, Point::new(290.0, 430.0), "Alt freezes the incoming handle and Space translates it");
        assert_eq!(a.h_out, a.p + craft_geom::constrain_angle(Point::new(380.0, 490.0) - a.p, 45.0));
        assert_eq!(a.kind, AnchorKind::Corner);
        assert!(!s.in_interaction());
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(&s, id), before);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(path(&s, id), extended);
    }

    #[test]
    fn cancelling_a_pen_preview_restores_the_curve_without_a_history_step() {
        for kind in ["place", "handle", "close", "alt"] {
            let (mut s, id, v) = curve();
            let before = path(&s, id);
            let steps = s.doc().unwrap().history.undo.len();
            let at = match kind {
                "place" => (300.0, 400.0),
                "close" => (100.0, 300.0),
                _ => (213.0, 313.0),
            };
            let mods = Mods { alt: kind == "alt", ..Mods::default() };
            s.pointer(&PointerEvent::new(PointerKind::Down, at.0, at.1).with_mods(mods), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, at.0 + 25.0, at.1 + 40.0).with_mods(mods), v).unwrap();
            assert_ne!(path(&s, id), before);
            s.cancel_interaction().unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Up, at.0 + 25.0, at.1 + 40.0), v).unwrap();
            assert_eq!(path(&s, id), before, "{kind}");
            assert!(!s.in_interaction());
            assert!(!s.tool_busy());
            assert_eq!(s.doc().unwrap().history.undo.len(), steps);
            // Closing ends drawing; resuming from the terminal end still edits the same path.
            if kind == "close" {
                gesture(&mut s, &[(213.0, 313.0)], Mods::default(), v);
            }
            gesture(&mut s, &[(400.0, 500.0)], Mods::default(), v);
            assert_eq!(path(&s, id).anchor_count(), 3);
            assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1);
        }
    }

    #[test]
    fn ending_the_first_anchor_drag_keeps_one_undoable_path() {
        for key in [Some(ToolKey::Escape), Some(ToolKey::Enter), None] {
            let mut s = session();
            let v = ViewInfo::default();
            s.select_tool("pen", v).unwrap();
            let steps = s.doc().unwrap().history.undo.len();
            s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 300.0), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 140.0, 320.0), v).unwrap();
            let id = s.doc().unwrap().selection.objects[0];
            let preview = path(&s, id);
            match key {
                Some(k) => {
                    s.tool_key(k, Mods::default(), v).unwrap();
                }
                None => {
                    s.select_tool("selection", v).unwrap();
                }
            }
            assert!(!s.in_interaction());
            assert!(!s.tool_busy());
            assert_eq!(path(&s, id), preview);
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
            if key.is_some() {
                s.pointer(&PointerEvent::new(PointerKind::Up, 140.0, 320.0), v).unwrap();
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(s.doc().unwrap().doc.node(id).is_none());
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(path(&s, id), preview);
            s.select_tool("pen", v).unwrap();
            gesture(&mut s, &[(500.0, 500.0)], Mods::default(), v);
            assert_eq!(path(&s, id), preview);
            assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
        }
    }

    /// #516: ending a drag must keep the preview as one undo step, with no transaction left open.
    #[test]
    fn ending_a_pen_drag_finishes_its_transaction() {
        for kind in ["place", "handle", "close", "alt"] {
            for key in [Some(ToolKey::Escape), Some(ToolKey::Enter), None] {
                let (mut s, id, v) = curve();
                let before = path(&s, id);
                let steps = s.doc().unwrap().history.undo.len();
                let at = match kind {
                    "place" => (300.0, 400.0),
                    "close" => (100.0, 300.0),
                    _ => (213.0, 313.0),
                };
                let mods = Mods { alt: kind == "alt", ..Mods::default() };
                s.pointer(&PointerEvent::new(PointerKind::Down, at.0, at.1).with_mods(mods), v).unwrap();
                s.pointer(&PointerEvent::new(PointerKind::Drag, at.0 + 25.0, at.1 + 40.0).with_mods(mods), v).unwrap();
                let preview = path(&s, id);
                assert!(s.in_interaction());
                match key {
                    Some(k) => {
                        s.tool_key(k, Mods::default(), v).unwrap();
                    }
                    None => {
                        s.select_tool("selection", v).unwrap();
                    }
                }
                assert!(!s.in_interaction(), "{kind}, {key:?}");
                assert!(!s.tool_busy());
                assert_eq!(path(&s, id), preview);
                assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
                if key.is_some() {
                    // A delayed button release after Enter/Escape must not re-open or re-commit.
                    s.pointer(&PointerEvent::new(PointerKind::Up, at.0 + 25.0, at.1 + 40.0), v).unwrap();
                    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
                }
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(path(&s, id), before);
                s.execute("edit.redo", &json!({})).unwrap();
                assert_eq!(path(&s, id), preview);
                s.select_tool("pen", v).unwrap();
                gesture(&mut s, &[(500.0, 500.0)], Mods::default(), v);
                assert_eq!(path(&s, id), preview, "the ended path stays as it was");
                assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2, "a new path starts");
            }
        }
    }

    #[test]
    fn shift_click_closes_an_oblique_path_before_constraining_a_new_point() {
        let (mut s, id, v) = curve();
        let shift = Mods { shift: true, ..Mods::default() };
        assert_eq!(s.cursor(Point::new(100.0, 300.0), shift, v), Cursor::PenClose);
        gesture(&mut s, &[(100.0, 300.0)], shift, v);
        assert!(path(&s, id).is_closed());
        assert_eq!(path(&s, id).anchor_count(), 2);
    }

    #[test]
    fn an_ended_path_resumes_from_either_end_with_grid_snapping() {
        for first in [false, true] {
            let (mut s, id, v) = curve();
            let before = path(&s, id);
            s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
            let v = ViewInfo { snap_to_grid: true, ..v };
            let end = before.subpaths[0].anchors[usize::from(!first)].p;
            assert_eq!(s.cursor(end, Mods::default(), v), Cursor::PenContinue);
            gesture(&mut s, &[(end.x, end.y)], Mods::default(), v);
            gesture(&mut s, &[(400.0, 500.0)], Mods::default(), v);
            let resumed = path(&s, id);
            assert_eq!(resumed.anchor_count(), 3);
            assert_eq!(resumed.subpaths[0].anchors[1].p, end);
            assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1);
        }
    }
}

#[test]
fn direct_selection_moves_one_anchor() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.none", &json!({})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("directSelection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 90.0, 90.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 90.0, 90.0), v).unwrap();
    let p = s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().clone();
    assert_eq!(p.subpaths[0].anchors[0].p, craft_geom::Point::new(90.0, 90.0));
    assert_eq!(p.subpaths[0].anchors[1].p, craft_geom::Point::new(200.0, 100.0));
}

/// #1816: with Snap to Grid on, a dragged anchor lands on the grid's subdivisions, not on whole
/// points, even with Snap to Pixel left on too.
#[test]
fn direct_selection_snaps_anchors_to_the_grid() {
    let mut s = session();
    let a = rect(&mut s, 101.0, 101.0, 100.0, 100.0);
    s.execute("select.none", &json!({})).unwrap();
    let step = s.doc().unwrap().doc.grid.spacing / f64::from(s.doc().unwrap().doc.grid.subdivisions.max(1));
    let on_grid = |v: f64| (v / step - (v / step).round()).abs() < 1e-9;
    let v = ViewInfo { snap_to_grid: true, snap_to_pixel: true, ..ViewInfo::default() };
    s.select_tool("directSelection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 101.0, 101.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 131.0, 113.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 131.0, 113.0), v).unwrap();
    let p = s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().clone();
    let moved = p.subpaths[0].anchors[0].p;
    assert!(on_grid(moved.x) && on_grid(moved.y), "anchor at {moved:?}, grid step {step}");
    assert_eq!(p.subpaths[0].anchors[1].p, craft_geom::Point::new(201.0, 101.0));
}

/// #2054: with Snap to Grid on, a bounding-box handle dragged with the Selection tool or the Free
/// Transform tool lands the corner it moves on the grid, even with Snap to Pixel left on too; the
/// opposite corner stays put.
#[test]
fn bounding_box_handles_snap_to_the_grid() {
    for tool in ["selection", "freeTransform"] {
        let mut s = session();
        let a = rect(&mut s, 101.0, 101.0, 100.0, 100.0);
        let step = s.doc().unwrap().doc.grid.spacing / f64::from(s.doc().unwrap().doc.grid.subdivisions.max(1));
        let on_grid = |v: f64| (v / step - (v / step).round()).abs() < 1e-9;
        let v = ViewInfo { snap_to_grid: true, snap_to_pixel: true, ..ViewInfo::default() };
        s.select_tool(tool, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 201.0, 201.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 230.0, 214.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 230.0, 214.0), v).unwrap();
        let b = s.doc().unwrap().doc.node(a).unwrap().geometric_bounds().unwrap();
        assert!(on_grid(b.x1) && on_grid(b.y1), "{tool}: {b:?}, grid step {step}");
        assert!((b.x0 - 101.0).abs() < 1e-9 && (b.y0 - 101.0).abs() < 1e-9, "{tool}: {b:?}");
    }
}

/// A Shift-constrained move with Snap to Grid on stays level: the square's left or right edge
/// lands on a gridline across, and its top stays where it was, off the grid.
#[test]
fn a_shift_move_snapped_to_the_grid_stays_on_its_line() {
    let mut s = session();
    let a = rect(&mut s, 101.0, 101.0, 100.0, 100.0);
    let step = s.doc().unwrap().doc.grid.spacing / f64::from(s.doc().unwrap().doc.grid.subdivisions.max(1));
    let on_grid = |v: f64| (v / step - (v / step).round()).abs() < 1e-9;
    let v = ViewInfo { snap_to_grid: true, ..ViewInfo::default() };
    let shift = vectorcraft_tools::Mods { shift: true, ..Default::default() };
    s.select_tool("selection", v).unwrap();
    for (kind, x, y) in [(PointerKind::Down, 151.0, 151.0), (PointerKind::Drag, 180.0, 153.0), (PointerKind::Up, 180.0, 153.0)] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(shift), v).unwrap();
    }
    let b = s.doc().unwrap().doc.node(a).unwrap().geometric_bounds().unwrap();
    assert!((on_grid(b.x0) || on_grid(b.x1)) && (b.y0 - 101.0).abs() < 1e-9, "{b:?}, grid step {step}");
}

/// Follow-up to #1254: toggling or adding anchors of a path selected as a whole starts from all
/// its anchors, so toggling one deselects it alone and adding one keeps them all.
#[test]
fn select_anchors_toggle_and_add_start_from_a_whole_path() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let picked = |s: &Session| s.doc().unwrap().selection.partial(a).map(|set| set.iter().copied().collect::<Vec<_>>());
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "toggle"})).unwrap();
    assert_eq!(picked(&s), Some(vec![(0, 1), (0, 2), (0, 3)]));
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    assert!(picked(&s).is_none_or(|v| v.len() == 4), "{:?}", picked(&s));
    assert!(s.doc().unwrap().selection.contains(a));
}

/// Follow-up to #1254: Shift-clicking an anchor of a path selected as a whole (with the Selection
/// tool) deselects that anchor and keeps the others, as in Illustrator.
#[test]
fn direct_selection_shift_click_deselects_one_anchor_of_a_whole_path() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let v = ViewInfo::default();
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("selection", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 150.0, 150.0), v).unwrap();
    }
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert!(s.doc().unwrap().selection.partial(a).is_none(), "selected whole");
    s.select_tool("directSelection", v).unwrap();
    let shift = vectorcraft_tools::Mods { shift: true, ..Default::default() };
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 100.0, 100.0).with_mods(shift), v).unwrap();
    }
    let sel = &s.doc().unwrap().selection;
    assert_eq!(sel.partial(a).map(|set| set.iter().copied().collect::<Vec<_>>()), Some(vec![(0, 1), (0, 2), (0, 3)]));
}

/// Dragging a curved segment with Direct Selection bends it (its anchors stay), and dragging a
/// straight one moves its two anchors, not the whole path; each is one undo step.
#[test]
fn direct_selection_drags_segments() {
    let mut s = session();
    let v = ViewInfo::default();
    let drag = |s: &mut Session, from: (f64, f64), to: (f64, f64)| {
        s.pointer(&PointerEvent::new(PointerKind::Down, from.0, from.1), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, to.0, to.1), v).unwrap();
    };
    let arch = &json!({"anchors": [{"x": 100, "y": 200, "out": [100, 100]}, {"x": 300, "y": 200, "in": [300, 100]}]});
    let arch = NodeId(s.execute("path.create", arch).unwrap()["id"].as_u64().unwrap());
    let square = &json!({"anchors": [{"x": 150, "y": 400}, {"x": 150, "y": 300}, {"x": 250, "y": 300}, {"x": 250, "y": 400}], "closed": true});
    let square = NodeId(s.execute("path.create", square).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("directSelection", v).unwrap();
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);
    // The arch's middle, 40 up: the curve bends, its two anchors stay.
    drag(&mut s, (200.0, 125.0), (200.0, 85.0));
    let sp = s.doc().unwrap().doc.node(arch).unwrap().path_data().unwrap().subpaths[0].clone();
    let (a, b) = (sp.anchors[0], sp.anchors[1]);
    assert_eq!((a.p, b.p), (craft_geom::Point::new(100.0, 200.0), craft_geom::Point::new(300.0, 200.0)), "the anchors stay");
    assert!(a.h_out.y < 100.0 && b.h_in.y < 100.0, "the curve bent up: {a:?} {b:?}");
    assert_eq!(steps(&s), before + 1);
    // The square's top edge, 40 up: its two anchors move, the bottom two stay.
    drag(&mut s, (200.0, 300.0), (200.0, 260.0));
    let sq = s.doc().unwrap().doc.node(square).unwrap().geometric_bounds().unwrap();
    assert_eq!((sq.y0, sq.y1, sq.x0, sq.x1), (260.0, 400.0, 150.0, 250.0), "the edge moved, the rest stayed");
    assert_eq!(steps(&s), before + 2);
    // Its fill still moves the whole square.
    drag(&mut s, (200.0, 350.0), (200.0, 330.0));
    let sq = s.doc().unwrap().doc.node(square).unwrap().geometric_bounds().unwrap();
    assert_eq!((sq.y0, sq.y1), (240.0, 380.0), "the whole path moved");
}

#[test]
fn text_create_has_bounds() {
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hello VectorCraft", "size": 24})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap().clone();
    let b = n.geometric_bounds().unwrap();
    assert!(b.width() > 100.0, "{b:?}");
}

#[test]
fn inspect_lists_everything() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let v = s.execute("document.inspect", &json!({})).unwrap();
    assert_eq!(v["layers"][0]["children"][0]["kind"], "Rectangle");
    assert!(s.commands().len() > 100);
}

#[test]
fn inspect_point_ruby_keeps_the_existing_point_text_shape() {
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "漢字", "size": 24})).unwrap()["id"].as_u64().unwrap();
    let ruby = vec![vectorcraft_doc::RubySpan::new(0, "漢字".len(), "かんじ")];
    s.execute("text.editRange", &json!({"id": id, "start": 0, "end": "漢字".len(), "insert": "漢字", "ruby": ruby})).unwrap();
    let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text.create returns point text") };
    assert_eq!(text.plain_text(), "漢字");
    assert_eq!(text.ruby, ruby, "the fixture's benign annotation is stored");

    let v = s.execute("document.inspect", &json!({"ids": [id]})).unwrap();
    let summary = &v["nodes"][0];
    assert_eq!(summary["text"], "漢字");
    assert!(summary.get("overflow").is_none(), "point text keeps its existing summary fields: {summary}");
    assert!(summary.get("fitScale").is_none(), "point text has no fit scale: {summary}");
    assert!(summary.get("rubyOmitted").is_none(), "ordinary Ruby remains present in layout: {summary}");
}

/// A compound path reports the paint that lives on it, and any node reports a blend other than Normal.
#[test]
fn inspect_reports_compound_paint_and_blend() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    let b = rect(&mut s, 10.0, 10.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setProps", &json!({"id": c, "blend": "Multiply"})).unwrap();
    let v = s.execute("document.inspect", &json!({})).unwrap();
    let node = &v["layers"][0]["children"][0];
    assert_eq!(node["id"], c);
    assert_eq!(node["kind"], "Compound Path");
    assert!(node["fill"].as_str().is_some_and(|f| f != "None"), "compound paint: {node}");
    assert!(node.get("stroke").is_some() && node.get("strokeWidth").is_some(), "{node}");
    assert_eq!(node["blend"], "Multiply");
    let plain = rect(&mut s, 80.0, 0.0, 10.0, 10.0);
    let v = s.execute("document.inspect", &json!({})).unwrap();
    let plain = v["layers"][0]["children"].as_array().unwrap().iter().find(|n| n["id"] == plain.0).unwrap();
    assert!(plain.get("blend").is_none(), "Normal is omitted: {plain}");
}

/// A compound path made of a group (outlined type is one) takes the paint of the backmost path in
/// it, not the group's own (none): it drew nothing. A compound path in the group gives the paint
/// that painted its paths.
#[test]
fn compound_of_a_group_takes_its_backmost_paths_paint() {
    let paint = |s: &Session, id: u64| (*s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance).clone();
    let made = |s: &mut Session, cmd: &str| s.execute(cmd, &json!({})).unwrap()["id"].as_u64().unwrap();
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let b = rect(&mut s, 10.0, 10.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    let red = paint(&s, a.0);
    assert_ne!(red, paint(&s, b.0));
    assert_ne!(red, Default::default());
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    made(&mut s, "object.group");
    let c = made(&mut s, "object.compoundPath.make");
    assert_eq!(paint(&s, c), red, "the backmost path's paint");
    // Grouped again and joined with a path in front: the paint the compound path gave its paths.
    let g = made(&mut s, "object.group");
    let front = rect(&mut s, 20.0, 20.0, 5.0, 5.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("select.set", &json!({"ids": [g, front.0]})).unwrap();
    let c = made(&mut s, "object.compoundPath.make");
    assert_eq!(paint(&s, c), red);
    assert_eq!(s.doc().unwrap().doc.node(NodeId(c)).unwrap().children().unwrap().len(), 3);
}
/// Compound paths joined into one keep their own holes: each one's paths turn together, so the
/// counters of outlined letters stay open (they filled in when every path was turned alone).
#[test]
fn joined_compound_paths_keep_their_holes() {
    let made = |s: &mut Session, cmd: &str| s.execute(cmd, &json!({})).unwrap()["id"].as_u64().unwrap();
    let mut s = session();
    let mut rings = vec![];
    for x in [0.0, 100.0, 200.0] {
        let (outer, inner) = (rect(&mut s, x, 0.0, 40.0, 40.0), rect(&mut s, x + 10.0, 10.0, 10.0, 10.0));
        s.execute("select.set", &json!({"ids": [outer.0, inner.0]})).unwrap();
        rings.push(made(&mut s, "object.compoundPath.make"));
    }
    let turns = |s: &Session, id: u64| -> Vec<f64> {
        let d = &s.doc().unwrap().doc;
        d.node(NodeId(id)).unwrap().children().unwrap().iter().map(|p| p.path_data().unwrap().subpaths[0].signed_area().signum()).collect()
    };
    let drawn: Vec<f64> = rings.iter().flat_map(|&r| turns(&s, r)).collect();
    s.execute("select.set", &json!({"ids": rings})).unwrap();
    made(&mut s, "object.group");
    let c = made(&mut s, "object.compoundPath.make");
    let turns = turns(&s, c);
    assert_eq!(turns.len(), 6);
    for ring in turns.chunks(2) {
        assert_eq!(ring[0], -ring[1], "a hole runs against its outline: {turns:?}");
    }
    // The rings are apart, so each runs the way it did.
    assert_eq!(turns, drawn, "each contour keeps its direction");
}
/// `document.node {summary: true}` answers the `document.inspect` shape for one node:
/// the same fields the full-tree summary carries, without serializing the whole tree.
#[test]
fn document_node_summary_matches_inspect() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0).0;
    let full = s.execute("document.node", &json!({"id": id})).unwrap();
    assert!(full.get("bounds").is_none(), "full object JSON carries geometry, not bounds: {full}");
    let summary = s.execute("document.node", &json!({"id": id, "summary": true})).unwrap();
    let v = s.execute("document.inspect", &json!({})).unwrap();
    let node = v["layers"][0]["children"].as_array().unwrap().iter().find(|n| n["id"] == id).cloned().unwrap();
    assert_eq!(summary, node, "{summary} vs {node}");
    assert!(s.execute("document.node", &json!({"id": 999999, "summary": true})).is_err());
}

/// #1389: the paint of a compound path is on the compound, which reports it; its members report
/// that they are members instead of a paint they don't have. Every node reports a blend mode
/// that isn't Normal, as it does an opacity below 100%.
#[test]
fn inspect_reports_a_compound_paths_paint_and_blend_modes() {
    let mut s = session();
    let plain = rect(&mut s, 300.0, 0.0, 50.0, 50.0).0;
    let (a, b) = (rect(&mut s, 0.0, 0.0, 200.0, 200.0), rect(&mut s, 50.0, 50.0, 100.0, 100.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 3})).unwrap();
    s.execute("object.setProps", &json!({"opacity": 80, "blend": "Color Burn"})).unwrap();
    let v = s.execute("document.inspect", &json!({})).unwrap();
    let nodes = v["layers"][0]["children"].as_array().unwrap();
    let compound = nodes.iter().find(|n| n["kind"] == "Compound Path").unwrap();
    assert_eq!((&compound["fill"], &compound["stroke"], &compound["strokeWidth"]), (&json!("#ff0000"), &json!("#0000ff"), &json!(3.0)), "{compound}");
    assert_eq!(compound["blend"], "Color Burn", "{compound}");
    // The label is what `object.setProps` takes.
    s.execute("object.setProps", &json!({"blend": compound["blend"]})).unwrap();
    let members = compound["children"].as_array().unwrap();
    assert_eq!(members.len(), 2);
    for m in members {
        assert_eq!(m["compoundMember"], true, "{m}");
        assert!(["fill", "stroke", "strokeWidth", "strokeOptions", "blend"].iter().all(|k| m.get(k).is_none()), "{m}");
        // One member read on its own says the same.
        assert_eq!(&s.execute("document.node", &json!({"id": m["id"], "summary": true})).unwrap(), m);
    }
    assert_eq!(s.execute("document.node", &json!({"id": compound["id"], "summary": true})).unwrap(), *compound);
    // A plain object: no blend while it is Normal, nothing about compound paths.
    let plain = nodes.iter().find(|n| n["id"] == plain).unwrap();
    assert!(plain.get("blend").is_none() && plain.get("compoundMember").is_none() && plain.get("fill").is_some(), "{plain}");
    // A group has a blend mode too, and still no paint.
    s.execute("select.set", &json!({"ids": [plain["id"]]})).unwrap();
    let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setProps", &json!({"ids": [g], "blend": "Multiply"})).unwrap();
    let group = s.execute("document.node", &json!({"id": g, "summary": true})).unwrap();
    assert!(group["blend"] == "Multiply" && group.get("fill").is_none(), "{group}");
}

#[test]
fn isolating_an_object_that_doesnt_exist_says_so() {
    let mut s = session();
    let e = s.execute("object.isolate", &json!({"id": 999_999})).unwrap_err();
    assert_eq!(e.to_string(), EngineError::NoNode(NodeId(999_999)).to_string());
    assert!(!e.to_string().contains("type"), "{e}");
}

/// `object.isolate` refuses a locked or hidden group, a group in a locked or hidden layer, a locked
/// or hidden member of a group, and a guide path while Lock Guides is on. Isolation mode stays off,
/// and a Selection tool drag over the art does what it does without the call. A group that is neither is isolated, and the drag moves its
/// member.
#[test]
fn isolate_refuses_locked_or_hidden_art_and_locked_guides() {
    const HIDDEN_OR_LOCKED: &str = "invalid parameters for `object.isolate`: the object is hidden or locked";
    let x0 = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    // A drag 30 pt to the right from the left edge of `a`.
    let drag = |s: &mut Session| {
        let v = ViewInfo::default();
        s.select_tool("selection", v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 101.0, 115.0), v).unwrap();
        for x in [111.0, 121.0, 131.0] {
            s.pointer(&PointerEvent::new(PointerKind::Drag, x, 115.0), v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 131.0, 115.0), v).unwrap();
    };
    // A group of `a` and another rectangle, on the only layer.
    let group = |s: &mut Session| {
        let a = rect(s, 100.0, 100.0, 30.0, 30.0);
        let b = rect(s, 200.0, 100.0, 30.0, 30.0);
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        (NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap()), a)
    };
    // Each case locks, hides or guides something, given the layer, the group and `a`, and returns
    // the id to isolate.
    type Case = (&'static str, fn(&mut Session, NodeId, NodeId, NodeId) -> NodeId, &'static str);
    let cases: [Case; 7] = [
        ("locked group", |s, _, g, _| set_then(s, "object.setProps", g, "locked", true, g), HIDDEN_OR_LOCKED),
        ("hidden group", |s, _, g, _| set_then(s, "object.setProps", g, "visible", false, g), HIDDEN_OR_LOCKED),
        ("locked layer", |s, l, g, _| set_then(s, "layer.setProps", l, "locked", true, g), HIDDEN_OR_LOCKED),
        ("hidden layer", |s, l, g, _| set_then(s, "layer.setProps", l, "visible", false, g), HIDDEN_OR_LOCKED),
        ("locked member", |s, _, _, a| set_then(s, "object.setProps", a, "locked", true, a), HIDDEN_OR_LOCKED),
        ("hidden member", |s, _, _, a| set_then(s, "object.setProps", a, "visible", false, a), HIDDEN_OR_LOCKED),
        (
            "guide path",
            |s, _, _, a| {
                s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
                s.execute("view.guides.make", &json!({})).unwrap();
                s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
                a
            },
            "guides are locked",
        ),
    ];
    // Each case runs with and without `object.isolate` before the drag. Every case runs, and the
    // wrong ones are listed: (case, what isolating gave, the isolated id, where the drag left `a`,
    // where it leaves `a` with no isolating).
    let mut wrong = vec![];
    for (name, make, error) in cases {
        let run = |isolate: bool| {
            let mut s = session();
            let (g, a) = group(&mut s);
            let layer = s.doc().unwrap().doc.layers[0].id;
            let target = make(&mut s, layer, g, a);
            let r = isolate.then(|| s.execute("object.isolate", &json!({"id": target.0})).map_err(|e| e.to_string()));
            let isolation = s.doc().unwrap().isolation;
            drag(&mut s);
            (r, isolation, x0(&s, a))
        };
        let ((r, isolation, x), (_, _, without)) = (run(true), run(false));
        if (&r, isolation, x) != (&Some(Err(error.to_string())), None, without) {
            wrong.push((name, r, isolation, x, without));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // Neither locked nor hidden: isolated, and the drag moves the member.
    let mut s = session();
    let (g, a) = group(&mut s);
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    assert_eq!(s.doc().unwrap().isolation, Some(g));
    drag(&mut s);
    assert_eq!(x0(&s, a), 130.0, "the member moved");
}

/// Sets `key` of `id` to `on` with `cmd`, and gives back `then`.
fn set_then(s: &mut Session, cmd: &str, id: NodeId, key: &str, on: bool, then: NodeId) -> NodeId {
    s.execute(cmd, &json!({"ids": [id.0], key: on})).unwrap();
    then
}

/// A ring (a compound path with a hole) and its isolated paths.
fn isolated_ring(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    let outer = rect(s, 0.0, 0.0, 40.0, 40.0);
    let hole = rect(s, 10.0, 10.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [outer.0, hole.0]})).unwrap();
    let c = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.isolate", &json!({"id": c.0})).unwrap();
    s.execute("select.set", &json!({"ids": [hole.0]})).unwrap();
    (c, outer, hole)
}

/// A path of a compound path selected alone is an object of its own for the transforms: the hole
/// of a ring moves without the ring around it, in the isolated compound path and outside it, where
/// Group Selection selects it (#2441). Selecting the compound path moves the whole ring.
#[test]
fn an_isolated_compound_paths_member_moves_alone() {
    let x0 = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    let mut s = session();
    let (c, outer, hole) = isolated_ring(&mut s);
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 30, 0]})).unwrap();
    assert_eq!((x0(&s, outer), x0(&s, hole)), (0.0, 40.0), "only the hole moved");
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!((x0(&s, outer), x0(&s, hole)), (0.0, 45.0), "Move: only the hole");
    s.execute("object.exitIsolation", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [hole.0]})).unwrap();
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    assert_eq!((x0(&s, outer), x0(&s, hole)), (0.0, 50.0), "not isolated: still only the hole");
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!((x0(&s, outer), x0(&s, hole)), (5.0, 55.0), "the compound path selected: the whole ring");
}

/// Rotate Bounding Box and Reset Bounding Box take the same objects as the transforms: a path of
/// a compound path selected alone turns or squares its own box, and the compound path selected
/// turns its box and its paths'.
#[test]
fn rotate_bounding_box_of_a_compound_paths_member_turns_only_that_path() {
    let angle = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().bbox_angle;
    let mut s = session();
    let (c, outer, hole) = isolated_ring(&mut s);
    s.execute("object.exitIsolation", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [hole.0]})).unwrap();
    s.execute("object.rotateBoundingBox", &json!({"angle": 30})).unwrap();
    assert_eq!((angle(&s, c), angle(&s, outer), angle(&s, hole)), (0.0, 0.0, 30.0), "only the hole's box turned");
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    s.execute("object.rotateBoundingBox", &json!({"angle": 10})).unwrap();
    assert_eq!((angle(&s, c), angle(&s, outer), angle(&s, hole)), (10.0, 10.0, 40.0), "the compound path and its paths");
    s.execute("select.set", &json!({"ids": [hole.0]})).unwrap();
    assert_eq!(s.execute("object.resetBoundingBox", &json!({})).unwrap()["changed"], 1);
    assert_eq!((angle(&s, c), angle(&s, outer), angle(&s, hole)), (10.0, 10.0, 0.0), "Reset squared only the hole's box");
}

/// The X, Y, W and H of the Properties and Transform panels run `object.setBounds`, which takes the
/// same objects as the other transforms: a path of a compound path selected alone sets its own
/// box and leaves the ring around it (#4046). The hole is off-centre, and a plain rectangle
/// outside the ring keeps "everything moved" from passing.
#[test]
fn set_bounds_of_a_compound_paths_member_sets_only_that_path() {
    let x = |s: &Session, id: NodeId| {
        let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        (b.x0, b.x1)
    };
    let mut s = session();
    let (c, outer, hole) = isolated_ring(&mut s);
    let other = rect(&mut s, 100.0, 0.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [hole.0]})).unwrap();
    s.execute("object.setBounds", &json!({"width": 20, "reference": 0})).unwrap();
    assert_eq!((x(&s, outer), x(&s, hole)), ((0.0, 40.0), (10.0, 30.0)), "isolated: only the hole is wider");
    s.execute("object.setBounds", &json!({"x": 25, "reference": 0})).unwrap();
    assert_eq!((x(&s, outer), x(&s, hole)), ((0.0, 40.0), (25.0, 45.0)), "isolated: only the hole moved");
    s.execute("object.exitIsolation", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [hole.0]})).unwrap();
    s.execute("object.setBounds", &json!({"x": 12, "reference": 0})).unwrap();
    assert_eq!((x(&s, outer), x(&s, hole)), ((0.0, 40.0), (12.0, 32.0)), "not isolated: still only the hole");
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    s.execute("object.setBounds", &json!({"x": 5, "reference": 0})).unwrap();
    assert_eq!((x(&s, outer), x(&s, hole)), ((5.0, 45.0), (17.0, 37.0)), "the compound path selected: the whole ring");
    assert_eq!(x(&s, other), (100.0, 110.0), "the rectangle outside never moves");
}

/// `depth` and `childLimit` slice a summary read; a level that shows fewer children
/// than it has reports `childCount`, and invalid values are rejected, not reinterpreted.
#[test]
fn document_node_summary_slices_with_depth_and_limit() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    s.execute("select.all", &json!({})).unwrap();
    let inner = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    s.execute("select.all", &json!({})).unwrap();
    let outer = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let mut read = |p: Value| s.execute("document.node", &p).unwrap();

    let g = read(json!({"id": outer, "summary": true}));
    assert_eq!(g["children"].as_array().map(Vec::len), Some(2));
    assert!(g.get("childCount").is_none(), "nothing truncated: {g}");
    // Limits beyond the tree are the whole tree, byte for byte.
    assert_eq!(read(json!({"id": outer, "summary": true, "depth": u64::MAX, "childLimit": u64::MAX})), g);

    let one = read(json!({"id": outer, "summary": true, "childLimit": 1}));
    assert_eq!(one["children"].as_array().map(Vec::len), Some(1));
    assert_eq!(one["childCount"], 2);

    let flat = read(json!({"id": outer, "summary": true, "depth": 0}));
    assert!(flat.get("children").is_none(), "{flat}");
    assert_eq!(flat["childCount"], 2);

    // Limits compose per level: the outer children show; the inner group's own
    // children don't, and it says so.
    let shallow = read(json!({"id": outer, "summary": true, "depth": 1}));
    let kids = shallow["children"].as_array().unwrap();
    assert_eq!(kids.len(), 2);
    assert!(shallow.get("childCount").is_none(), "{shallow}");
    let nested = kids.iter().find(|n| n["id"] == inner).unwrap();
    assert!(nested.get("children").is_none(), "{nested}");
    assert_eq!(nested["childCount"], 2);

    for bad in [
        json!({"id": outer, "summary": true, "depth": -1}),
        json!({"id": outer, "summary": true, "depth": 1.5}),
        json!({"id": outer, "summary": true, "childLimit": "many"}),
        // A slice of the full object JSON would silently be the whole subtree.
        json!({"id": outer, "depth": 0}),
        json!({"id": outer, "summary": false, "childLimit": 1}),
    ] {
        assert!(s.execute("document.node", &bad).is_err(), "{bad}");
    }
}

/// `document.inspect` slices the layer tree with the same options; artboards and the
/// rest always come whole, and the default output is unchanged.
#[test]
fn document_inspect_slices_the_layer_tree() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();

    let full = s.execute("document.inspect", &json!({})).unwrap();
    assert!(full["layers"][0].get("childCount").is_none(), "{full}");
    let flat = s.execute("document.inspect", &json!({"depth": 0})).unwrap();
    assert!(flat["layers"][0].get("children").is_none(), "{flat}");
    assert_eq!(flat["layers"][0]["childCount"], 1);
    assert_eq!(flat["artboards"], full["artboards"]);
    assert_eq!(flat["objects"], full["objects"]);
    let one = s.execute("document.inspect", &json!({"childLimit": 0})).unwrap();
    assert_eq!(one["layers"][0]["children"], json!([]));
    assert_eq!(one["layers"][0]["childCount"], 1);
    assert!(s.execute("document.inspect", &json!({"depth": "deep"})).is_err());
}

/// `document.inspect` scoped by `ids`, `kind`, `limit` and `offset`: each entry is the node as
/// the full tree lists it, bad input is an error, and the unscoped reply keeps its shape.
#[test]
fn document_inspect_scopes_by_ids_kind_and_page() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0).0;
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0).0;
    s.execute("select.all", &json!({})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let c = rect(&mut s, 40.0, 0.0, 10.0, 10.0).0;
    let mut ins = |p: Value| s.execute("document.inspect", &p).unwrap();

    let full = ins(json!({}));
    assert!(full.get("nodes").is_none() && full.get("total").is_none(), "{full}");
    let layer = full["layers"][0].clone();
    let layer_id = layer["id"].as_u64().unwrap();
    let find = |tree: &Value, id: u64| -> Value {
        fn walk(n: &Value, id: u64) -> Option<Value> {
            if n["id"] == id {
                return Some(n.clone());
            }
            n["children"].as_array()?.iter().find_map(|c| walk(c, id))
        }
        walk(tree, id).unwrap()
    };

    // ids: just those nodes, in the order given, equal to their part of the full tree.
    let some = ins(json!({"ids": [c, group]}));
    assert!(some.get("layers").is_none());
    assert_eq!(some["nodes"], json!([find(&layer, c), find(&layer, group)]));
    assert_eq!(some["total"], 2);
    assert_eq!(some["artboards"], full["artboards"]);
    assert_eq!(ins(json!({"ids": [group], "depth": 0}))["nodes"][0].get("children"), None);

    // kind: every match with its ancestor path, top of the stack first; paged.
    let paths = ins(json!({"kind": "rectangle"}));
    let ids: Vec<u64> = paths["nodes"].as_array().unwrap().iter().map(|n| n["id"].as_u64().unwrap()).collect();
    assert_eq!(ids, [c, b, a]);
    assert_eq!(paths["nodes"][1]["path"], json!([layer_id, group]));
    assert_eq!(paths["total"], 3);
    let page = ins(json!({"kind": "Rectangle", "offset": 1, "limit": 1}));
    assert_eq!(page["nodes"].as_array().map(Vec::len), Some(1));
    assert_eq!(page["nodes"][0]["id"], b);
    assert_eq!(page["total"], 3);
    assert_eq!(ins(json!({"kind": "Rectangle", "offset": 99}))["nodes"], json!([]));
    assert_eq!(ins(json!({"kind": "Rectangle", "ids": [group]}))["total"], 2);

    // limit/offset alone page the top layers.
    let paged = ins(json!({"limit": 0}));
    assert_eq!(paged["layers"], json!([]));
    assert_eq!(paged["total"], 1);

    for bad in
        [json!({"ids": [999_999]}), json!({"ids": "all"}), json!({"ids": [-1]}), json!({"kind": 3}), json!({"limit": -1}), json!({"offset": 1.5})]
    {
        assert!(s.execute("document.inspect", &bad).is_err(), "{bad}");
    }
}

/// `document.find` searches names, kinds and type content across the whole tree and
/// answers ids with ancestor paths plus the total, so capped replies stay explicit.
#[test]
fn document_find_searches_names_kinds_and_text() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0).0;
    s.execute("object.setProps", &json!({"ids": [a], "name": "Hero Banner"})).unwrap();
    rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    s.execute("select.all", &json!({})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let mut find = |p: Value| s.execute("document.find", &p).unwrap();

    let v = find(json!({"name": "hero"}));
    assert_eq!(v["total"], 1);
    assert_eq!(v["matches"][0]["id"], a);
    assert_eq!(v["matches"][0]["path"], json!([1, group]));

    let v = find(json!({"kind": "group"}));
    assert_eq!(v["total"], 1);
    assert_eq!(v["matches"][0]["id"], group);

    // `limit: 0` counts without listing; a missing filter is rejected, not a full dump.
    let v = find(json!({"kind": "rectangle", "limit": 0}));
    assert_eq!(v["matches"].as_array().map(Vec::len), Some(0));
    assert_eq!(v["total"], 2);
    assert!(s.execute("document.find", &json!({})).is_err());
    assert!(s.execute("document.find", &json!({"name": ""})).is_err());
    assert!(s.execute("document.find", &json!({"name": "hero", "limit": "many"})).is_err());
    // A filter of the wrong type is rejected, not dropped (dropping it would widen the search).
    assert!(s.execute("document.find", &json!({"kind": "group", "name": 5})).is_err());
    assert_eq!(s.execute("document.find", &json!({"kind": "nope"})).unwrap()["total"], 0);
}

/// `document.find` filters by geometric bounds (inside or touching a rectangle, width, height,
/// thickness and area) and by anchor count, and `select: true` selects the matches that can be
/// selected.
#[test]
fn document_find_filters_by_geometry_and_selects() {
    let mut s = session();
    let big = rect(&mut s, 0.0, 0.0, 100.0, 100.0).0;
    let sliver = rect(&mut s, 200.0, 0.0, 95.0, 0.9).0;
    let star = s.execute("shape.star", &json!({"cx": 400, "cy": 50, "radius1": 40, "radius2": 20, "points": 5})).unwrap()["id"].as_u64().unwrap();
    let left = rect(&mut s, 600.0, 0.0, 10.0, 10.0).0;
    let right = rect(&mut s, 620.0, 0.0, 10.0, 10.0).0;
    let compound = s.execute("object.compoundPath.make", &json!({"ids": [left, right]})).unwrap()["id"].as_u64().unwrap();
    let hidden = rect(&mut s, 0.0, 300.0, 5.0, 5.0).0;
    s.execute("object.hide", &json!({"ids": [hidden]})).unwrap();
    let locked = rect(&mut s, 20.0, 300.0, 5.0, 5.0).0;
    s.execute("object.lock", &json!({"ids": [locked]})).unwrap();
    let dot = rect(&mut s, 40.0, 300.0, 5.0, 5.0).0;
    let found = |s: &mut Session, p: Value| {
        let v = s.execute("document.find", &p).unwrap();
        let mut ids: Vec<u64> = v["matches"].as_array().unwrap().iter().map(|m| m["id"].as_u64().unwrap()).collect();
        ids.sort_unstable();
        assert_eq!(v["total"], ids.len(), "{p}");
        ids
    };
    let sorted = |mut v: Vec<u64>| {
        v.sort_unstable();
        v
    };

    // Edges count as inside; a rectangle touching the bounds intersects them.
    assert_eq!(found(&mut s, json!({"within": [0, 0, 100, 100]})), [big]);
    assert_eq!(found(&mut s, json!({"within": [0, 0, 99, 100]})), Vec::<u64>::new());
    assert_eq!(found(&mut s, json!({"intersects": [100, 0, 100, 0.5], "kind": "rectangle"})), sorted(vec![big, sliver]));
    // Size: a thin sliver of either orientation, and the bounds' area.
    assert_eq!(found(&mut s, json!({"maxThickness": 1})), [sliver]);
    assert_eq!(found(&mut s, json!({"maxHeight": 1})), [sliver]);
    assert_eq!(found(&mut s, json!({"minWidth": 90, "maxWidth": 96})), [sliver]);
    assert_eq!(found(&mut s, json!({"minArea": 9000, "maxArea": 10000})), [big]);
    assert_eq!(found(&mut s, json!({"maxArea": 30})), sorted(vec![hidden, locked, dot]));
    // Anchors: a compound path counts its members' together; the layer never matches.
    assert_eq!(found(&mut s, json!({"minAnchors": 10, "maxAnchors": 10})), [star]);
    assert_eq!(found(&mut s, json!({"minAnchors": 8, "maxAnchors": 8})), [compound]);
    let four = sorted(vec![big, sliver, left, right, hidden, locked, dot]);
    assert_eq!(found(&mut s, json!({"maxAnchors": 4})), four);

    // A find that only reads is not journaled; one that selects is, so an action replays it.
    let journaled = s.journal.len();
    s.execute("document.find", &json!({"maxAnchors": 4})).unwrap();
    assert_eq!(s.journal.len(), journaled);
    // select: every match except hidden, locked and compound members; the reply counts them.
    let v = s.execute("document.find", &json!({"maxAnchors": 4, "select": true, "limit": 0})).unwrap();
    assert_eq!(s.journal_for_action(journaled), [("document.find".to_string(), json!({"maxAnchors": 4, "select": true, "limit": 0}))]);
    assert_eq!((v["total"].clone(), v["selected"].clone()), (json!(7), json!(3)));
    let selection = |s: &Session| sorted(s.doc().unwrap().selection.objects.iter().map(|i| i.0).collect());
    assert_eq!(selection(&s), sorted(vec![big, sliver, dot]));
    // Without select the selection stays, and the reply has no `selected`.
    let v = s.execute("document.find", &json!({"maxThickness": 1})).unwrap();
    assert!(v.get("selected").is_none(), "{v}");
    assert_eq!(selection(&s), sorted(vec![big, sliver, dot]));
    // Select > Reselect repeats the find.
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.reselect", &json!({})).unwrap();
    assert_eq!(selection(&s), sorted(vec![big, sliver, dot]));
    // A compound path matched selects as itself.
    s.execute("document.find", &json!({"minAnchors": 8, "maxAnchors": 8, "select": true})).unwrap();
    assert_eq!(selection(&s), [compound]);
    // Inside an isolated compound path its members are what selects.
    s.execute("object.isolate", &json!({"id": compound})).unwrap();
    let v = s.execute("document.find", &json!({"maxAnchors": 4, "select": true})).unwrap();
    assert_eq!(v["selected"], 2);
    assert_eq!(selection(&s), sorted(vec![left, right]));

    for bad in [
        json!({"within": [0, 0, -1, 5]}),
        json!({"within": [0, 0, 1]}),
        json!({"intersects": "everywhere"}),
        json!({"minArea": -1}),
        json!({"maxWidth": "5 pt"}),
        json!({"minWidth": 5, "maxWidth": 1}),
        json!({"minAnchors": 1.5}),
        json!({"maxThickness": 1, "select": "yes"}),
        json!({"select": true}),
    ] {
        assert!(s.execute("document.find", &bad).is_err(), "{bad}");
    }
}

/// `document.find {select: true}` counts the objects it selected: a guide path that Lock Guides
/// leaves out of the selection is a match, not a selected object.
#[test]
fn document_find_counts_the_objects_it_selected() {
    let mut s = session();
    let guide = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    s.execute("select.set", &json!({"ids": [guide.0]})).unwrap();
    s.execute("view.guides.make", &json!({})).unwrap();
    rect(&mut s, 20.0, 0.0, 5.0, 5.0);
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    let v = s.execute("document.find", &json!({"maxArea": 30, "select": true})).unwrap();
    assert_eq!((v["total"].clone(), v["selected"].clone()), (json!(2), json!(1)));
    assert_eq!(s.doc().unwrap().selection.objects.len(), 1);
}

/// Select > Object reports the number of objects it selected: a guide path that Lock Guides
/// leaves out is not counted.
#[test]
fn select_object_counts_the_objects_it_selected() {
    let mut s = session();
    let line = |s: &mut Session, x: f64| {
        let id = s.execute("path.create", &json!({"anchors": [{"x": x, "y": 0}, {"x": x + 10.0, "y": 10}]})).unwrap()["id"].as_u64().unwrap();
        s.execute("brush.apply", &json!({"name": "Charcoal", "ids": [id]})).unwrap();
        id
    };
    let guide = line(&mut s, 0.0);
    s.execute("select.set", &json!({"ids": [guide]})).unwrap();
    s.execute("view.guides.make", &json!({})).unwrap();
    line(&mut s, 20.0);
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    for cmd in ["select.object.openPaths", "select.object.brushStrokes"] {
        let v = s.execute(cmd, &json!({})).unwrap();
        assert_eq!((v["count"].clone(), s.doc().unwrap().selection.objects.len()), (json!(1), 1), "{cmd}");
    }
}

/// The geometric filters of `document.find` match objects only: a layer or sublayer whose bounds
/// fit is not a match, so `total` counts what `select: true` can select. The text filters still
/// find layers.
#[test]
fn document_find_geometric_filters_leave_out_layers() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 5.0, 5.0).0;
    let sub = s.execute("layer.newSublayer", &json!({})).unwrap()["id"].as_u64().unwrap();
    let b = rect(&mut s, 10.0, 0.0, 5.0, 5.0).0;
    assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(b)), Some(NodeId(sub)));
    let found = |s: &mut Session, p: Value| {
        let v = s.execute("document.find", &p).unwrap();
        let mut ids: Vec<u64> = v["matches"].as_array().unwrap().iter().map(|m| m["id"].as_u64().unwrap()).collect();
        ids.sort_unstable();
        assert_eq!(v["total"], ids.len(), "{p}");
        ids
    };
    assert_eq!(found(&mut s, json!({"within": [0, 0, 15, 5]})), [a, b]);
    assert_eq!(found(&mut s, json!({"intersects": [0, 0, 1, 1]})), [a]);
    assert_eq!(found(&mut s, json!({"maxArea": 30})), [a, b]);
    assert_eq!(found(&mut s, json!({"minWidth": 15})), Vec::<u64>::new());
    assert_eq!(found(&mut s, json!({"kind": "layer", "within": [0, 0, 15, 5]})), Vec::<u64>::new());
    assert_eq!(found(&mut s, json!({"kind": "layer"})).len(), 2);
    let v = s.execute("document.find", &json!({"within": [0, 0, 15, 5], "select": true})).unwrap();
    assert_eq!((v["total"].clone(), v["selected"].clone()), (json!(2), json!(2)));
}

/// Type reports the paint its characters show, and its own object-level paint apart from it.
#[test]
fn inspect_reports_the_paint_of_types_characters() {
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 50, "y": 60, "text": "HI", "size": 24})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [id]})).unwrap();
    let node = |s: &mut Session| {
        let v = s.execute("document.inspect", &json!({})).unwrap();
        v["layers"][0]["children"].as_array().unwrap().iter().find(|n| n["id"] == id).cloned().unwrap()
    };
    let t = node(&mut s);
    assert_eq!((t["fill"].as_str(), t["stroke"].as_str(), t["strokeWidth"].as_f64()), (Some("#ff0000"), Some("None"), Some(0.0)), "{t}");
    assert!(t.get("objectFill").is_none(), "no object-level paint: {t}");
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [id]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#00ff00", "ids": [id]})).unwrap();
    s.execute("stroke.set", &json!({"weight": 3, "ids": [id]})).unwrap();
    let t = node(&mut s);
    assert_eq!((t["fill"].as_str(), t["stroke"].as_str(), t["strokeWidth"].as_f64()), (Some("#0000ff"), Some("#00ff00"), Some(3.0)), "{t}");
    // An object-level fill on the type stays distinguishable from its characters' paint.
    s.execute("appearance.addFill", &json!({"ids": [id]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffff00", "item": 0, "ids": [id]})).unwrap();
    let t = node(&mut s);
    assert_eq!(t["objectFill"], "#ffff00", "{t}");
    assert_eq!(t["fill"], "#0000ff", "{t}");
    // A path keeps reporting its own appearance.
    let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [r]})).unwrap();
    let v = s.execute("document.inspect", &json!({})).unwrap();
    let rect = v["layers"][0]["children"].as_array().unwrap().iter().find(|n| n["id"] == r).cloned().unwrap();
    assert_eq!(rect["fill"], "#ff0000");
    assert!(rect.get("objectFill").is_none());
}

#[test]
fn every_command_has_unique_id_and_doc() {
    let mut ids: Vec<&str> = command_specs().iter().map(|c| c.id).collect();
    let n = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), n);
    assert!(command_specs().iter().all(|c| !c.params.is_empty() && !c.label.is_empty()));
}

/// Ids that name no built-in command: commands only the app runs, near misses of real ids and
/// plug-in command ids of plug-ins that are not installed.
const NOT_BUILT_IN: &[&str] =
    &["", "file.save", "file.open", "edit.preferences", "select", "select.none.", "SELECT.NONE", " select.none", "plugin.nobody.cmd", "plugin."];

/// The spec a search of the built-in list in order finds for `id`.
fn first_built_in(id: &str) -> Option<&'static CommandSpec> {
    command_specs().iter().find(|c| c.id == id)
}

#[test]
fn find_command_finds_the_spec_a_search_of_the_list_finds() {
    let misses: Vec<String> = NOT_BUILT_IN.iter().map(|id| (*id).to_string()).chain((0..200).map(|i| format!("missing.command{i}"))).collect();
    for id in command_specs().iter().map(|c| c.id.to_string()).chain(misses) {
        let (found, first) = (find_command(&id), first_built_in(&id));
        assert!(found.map(std::ptr::from_ref) == first.map(std::ptr::from_ref), "{id:?}");
        assert_eq!(found.is_none(), NOT_BUILT_IN.contains(&id.as_str()) || id.starts_with("missing."), "{id:?}");
    }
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

/// Times [`find_command`] against a search of the built-in list in order (the lookup before the
/// index), in one process, over every built-in id and 200 ids that name no command, and
/// `select.none` run 100,000 times on a document with one rectangle.
/// Run with `cargo test --release -p vectorcraft-engine --lib command_lookup_timing -- --ignored --nocapture`.
#[test]
#[ignore = "manual timing probe; wall-clock performance depends on machine load"]
fn command_lookup_timing() {
    use std::hint::black_box;
    use std::time::Instant;
    let hits: Vec<&str> = command_specs().iter().map(|c| c.id).collect();
    let missing: Vec<String> = (0..200 - NOT_BUILT_IN.len()).map(|i| format!("missing.command{i}")).collect();
    let misses: Vec<&str> = NOT_BUILT_IN.iter().copied().chain(missing.iter().map(String::as_str)).collect();
    let linear = |id: &str| first_built_in(id).or_else(|| crate::cmd::plugin::find_spec(id));
    for id in hits.iter().chain(&misses) {
        assert!(find_command(id).map(std::ptr::from_ref) == linear(id).map(std::ptr::from_ref), "{id:?}");
    }
    let per_lookup = |ids: &[&str], f: &dyn Fn(&str) -> Option<&'static CommandSpec>| {
        let rounds = 50;
        let start = Instant::now();
        for _ in 0..rounds {
            for id in ids {
                black_box(f(black_box(id)));
            }
        }
        start.elapsed().as_nanos() as f64 / (rounds * ids.len()) as f64
    };
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    println!("{} built-in ids, {} ids that name no command", hits.len(), misses.len());
    for (what, ids) in [("built-in id", &hits), ("no such command", &misses)] {
        let (mut old, mut new) = (Vec::new(), Vec::new());
        for run in 0..7 {
            // Alternates which lookup goes first, so a change in machine load falls on both.
            if run % 2 == 0 {
                old.push(per_lookup(ids, &linear));
                new.push(per_lookup(ids, &find_command));
            } else {
                new.push(per_lookup(ids, &find_command));
                old.push(per_lookup(ids, &linear));
            }
        }
        println!("{what}: search of the list {old:.0?} ns, median {:.0}; index {new:.0?} ns, median {:.0}", median(old.clone()), median(new.clone()));
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    let runs: Vec<f64> = (0..7)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..100_000 {
                black_box(s.execute("select.none", &json!({})).unwrap());
            }
            start.elapsed().as_nanos() as f64 / 100_000.0
        })
        .collect();
    println!("select.none: {runs:.0?} ns a command, median {:.0}", median(runs.clone()));
}

// test-lint: allow no-assertion a robustness test: a command may refuse `{}`, but must not panic
#[test]
fn every_command_survives_empty_params() {
    // Robustness: no command may panic on {} (with and without a selection).
    // The view toggles among them flip the process-wide proof view.
    let _proof_view = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for sel in [false, true] {
        for c in command_specs().iter().filter(|c| crate::runs_with_empty_params(c.id)) {
            let mut s = session();
            let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
            rect(&mut s, 20.0, 0.0, 10.0, 10.0);
            s.execute("edit.copy", &json!({})).ok();
            if sel {
                s.execute("select.all", &json!({})).unwrap();
            } else {
                s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
            }
            let _ = s.execute(c.id, &json!({}));
        }
    }
}

#[test]
fn flare_tool_two_step_gesture_is_one_undo() {
    let mut s = session();
    let v = ViewInfo::default();
    let undo_before = s.doc().unwrap().history.undo.len();
    s.select_tool("flare", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 240.0, 200.0), v).unwrap();
    // ↓ twice: 13 rays (one compound path with a subpath per ray).
    s.tool_key(ToolKey::Down, Default::default(), v).unwrap();
    s.tool_key(ToolKey::Down, Default::default(), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 240.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Move, 500.0, 400.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 500.0, 400.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 500.0, 400.0), v).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo_before + 1);
    let g = st.doc.node(st.selection.objects[0]).unwrap();
    assert_eq!(g.name.as_deref(), Some("Flare"));
    // Halo + rays + centre + 10 rings; the rings reach towards the end point.
    let NodeKind::Group { children, .. } = &g.kind else { panic!("flare is a group") };
    assert_eq!(children.len(), 13);
    let b = g.geometric_bounds().unwrap();
    assert!(b.x1 > 400.0 && b.y1 > 300.0, "{b:?}");
    let centre = children.iter().find(|c| c.name.as_deref() == Some("Center")).unwrap().geometric_bounds().unwrap();
    assert!((centre.width() - 80.0).abs() < 0.5);
    let rays = children.iter().find(|c| c.name.as_deref() == Some("Rays")).unwrap();
    assert_eq!(rays.path_data().unwrap().subpaths.len(), 13);
}

/// `shape.flare`'s `rotation` turns the rays clockwise about the center, and leaves the halo, the
/// center and the rings as they are.
#[test]
fn flare_rotation_turns_only_the_rays() {
    use craft_geom::Affine;
    let mut s = session();
    let parts = |s: &mut Session, rotation: f64| {
        let p = json!({"cx": 200, "cy": 200, "diameter": 60, "rays": 9, "rings": 4, "x2": 400, "y2": 300, "seed": 3, "rotation": rotation});
        let id = NodeId(s.execute("shape.flare", &p).unwrap()["id"].as_u64().unwrap());
        let NodeKind::Group { children, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("flare is a group") };
        children.iter().map(|c| (c.name.clone(), c.path_data().unwrap().clone())).collect::<Vec<_>>()
    };
    let plain = parts(&mut s, 0.0);
    let turned = parts(&mut s, 90.0);
    assert_eq!(plain.len(), turned.len());
    let quarter = Affine::translate((200.0, 200.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::translate((-200.0, -200.0));
    for ((name, a), (_, b)) in plain.iter().zip(&turned) {
        let pa: Vec<Point> = a.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|k| k.p)).collect();
        let pb: Vec<Point> = b.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|k| k.p)).collect();
        let want: Vec<Point> = if name.as_deref() == Some("Rays") { pa.iter().map(|&p| quarter * p).collect() } else { pa };
        assert_eq!(pb.len(), want.len(), "{name:?}");
        for (p, q) in pb.iter().zip(&want) {
            assert!(p.distance(*q) < 1e-6, "{name:?}: {p:?} is not {q:?}");
        }
    }
}

/// A flare keeps its settings: `shape.editFlare` draws it again with the settings changed, in its
/// place and transformed as it has been since, as one undo step (none when nothing changes). A
/// flare with a changed part, a locked one and an expanded one are not edited.
#[test]
fn edit_flare_draws_a_transformed_flare_again_in_its_place_in_one_undo_step() {
    let mut s = session();
    let p = json!({"cx": 200, "cy": 200, "diameter": 60, "rays": 9, "rings": 4, "x2": 400, "y2": 200, "seed": 3});
    let id = NodeId(s.execute("shape.flare", &p).unwrap()["id"].as_u64().unwrap());
    // Reflected twice, sheared and back, turned a quarter and moved: it stays a flare.
    for (c, p) in [
        ("object.reflect", json!({"axis": "vertical"})),
        ("object.reflect", json!({"axis": "horizontal"})),
        ("object.shear", json!({"angle": 30})),
        ("object.shear", json!({"angle": -30})),
        ("object.rotate", json!({"angle": 90})),
        ("object.move", json!({"dx": 50, "dy": 10})),
    ] {
        s.execute(c, &p).unwrap();
    }
    let spec = |s: &Session| flare_settings(&s.doc().unwrap().doc, id).expect("still a flare");
    let part = |s: &Session, name: &str| {
        let g = s.doc().unwrap().doc.node(id).unwrap();
        g.children().unwrap().iter().filter(|c| c.name.as_deref() == Some(name)).map(|c| c.geometric_bounds().unwrap()).collect::<Vec<_>>()
    };
    let (c, e) = (spec(&s).center().unwrap(), spec(&s).end().unwrap());
    // The quarter turn made the rings run vertically, 200 points from the center.
    assert!((c.distance(e) - 200.0).abs() < 1e-6 && (c.x - e.x).abs() < 1e-6, "{c:?} {e:?}");
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("shape.editFlare", &json!({"diameter": 100, "rings": 6, "rays": 0})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
    let centre = part(&s, "Center")[0];
    assert!(centre.center().distance(c) < 1e-6 && (centre.width() - 100.0).abs() < 1e-6, "{centre:?}");
    assert_eq!((part(&s, "Ring").len(), part(&s, "Rays").len()), (6, 0));
    assert!(spec(&s).end().unwrap().distance(e) < 1e-6, "the end point stays");
    // Each ring lies on the line from the center to the end point.
    assert!(part(&s, "Ring").iter().all(|r| (r.center().x - c.x).abs() < 1e-6), "{:?}", part(&s, "Ring"));
    // The center handle, where it is drawn now: the end point stays where it is.
    s.execute("shape.editFlare", &json!({"ids": [id.0], "cx": c.x + 20.0, "cy": c.y})).unwrap();
    assert!(spec(&s).center().unwrap().distance(Point::new(c.x + 20.0, c.y)) < 1e-6);
    assert!(spec(&s).end().unwrap().distance(e) < 1e-6);
    assert!(part(&s, "Center")[0].center().distance(Point::new(c.x + 20.0, c.y)) < 1e-6);
    // The end handle, then the path length and direction.
    s.execute("shape.editFlare", &json!({"x2": c.x + 20.0, "y2": c.y + 80.0})).unwrap();
    assert!(spec(&s).end().unwrap().distance(Point::new(c.x + 20.0, c.y + 80.0)) < 1e-6);
    // The path length and direction are where the flare is drawn now, though it was turned.
    s.execute("shape.editFlare", &json!({"direction": 0, "pathLength": 50})).unwrap();
    assert!(spec(&s).end().unwrap().distance(Point::new(c.x + 70.0, c.y)) < 1e-6, "{:?}", spec(&s).end());
    s.execute("edit.undo", &json!({})).unwrap();
    // Nothing changes: no undo step.
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("shape.editFlare", &json!({"diameter": 100})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // Bad values are refused.
    for bad in [json!({"rings": 2.5}), json!({"diameter": "big"}), json!({"cx": 10}), json!({"diameter": 1e20})] {
        assert!(s.execute("shape.editFlare", &bad).is_err(), "{bad}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(spec(&s).end().unwrap().distance(e) < 1e-6, "undo puts the end point back");
    // A changed part: no longer a flare.
    s.edit("Opacity", |d, _| {
        let ring = d.node(id).unwrap().children().unwrap().iter().find(|c| c.name.as_deref() == Some("Center")).unwrap().id;
        d.node_mut(ring).unwrap().opacity = 0.25;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.execute("shape.editFlare", &json!({"rings": 3})).unwrap_err().to_string(), "select a flare");
    s.execute("edit.undo", &json!({})).unwrap();
    // A locked flare.
    s.execute("object.lock", &json!({})).unwrap();
    assert!(s.execute("shape.editFlare", &json!({"ids": [id.0], "rings": 3})).is_err());
    s.execute("object.unlockAll", &json!({})).unwrap();
    // Object › Expand: a plain group that is no longer a flare.
    s.execute("object.expand", &json!({"object": true, "fill": false, "stroke": false})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().extras().flare.is_none());
    assert!(s.execute("shape.editFlare", &json!({"rings": 3})).is_err());
}

/// `shape.flare` reads whole-number counts written as floats, and refuses fractions.
#[test]
fn flare_counts_are_whole_numbers() {
    let mut s = session();
    let id = NodeId(s.execute("shape.flare", &json!({"cx": 100, "cy": 100, "rays": 4.0, "rings": 2})).unwrap()["id"].as_u64().unwrap());
    let g = s.doc().unwrap().doc.node(id).unwrap();
    let rays = g.children().unwrap().iter().find(|c| c.name.as_deref() == Some("Rays")).unwrap();
    assert_eq!(rays.path_data().unwrap().subpaths.len(), 4);
    assert!(s.execute("shape.flare", &json!({"cx": 100, "cy": 100, "rays": 2.5})).is_err());
}

/// `shape.flare` given only one of `x2` and `y2`, the other left out, refuses the call naming the
/// missing one, draws nothing and adds no undo step. A null one is refused as not a number.
#[test]
fn flare_requires_both_endpoint_coordinates() {
    let mut s = session();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.node_count(), st.history.undo.len(), st.history.redo.len())
    };
    let before = state(&s);
    for (p, msg) in [
        (json!({"cx": 100, "cy": 100, "x2": 300}), "missing number `y2`"),
        (json!({"cx": 100, "cy": 100, "x2": 300, "y2": null}), "`y2` must be a number, not null"),
        (json!({"cx": 100, "cy": 100, "y2": 300}), "missing number `x2`"),
        (json!({"cx": 100, "cy": 100, "x2": null, "y2": 300}), "`x2` must be a number, not null"),
    ] {
        let err = s.execute("shape.flare", &p).expect_err(&p.to_string()).to_string();
        assert_eq!(err, format!("invalid parameters for `shape.flare`: {msg}"), "{p}");
        assert_eq!(state(&s), before, "{p}");
    }
}

/// `shape.flare` with neither `x2` nor `y2` places the rings' end point from `pathLength` and
/// `direction`; with both it uses them.
#[test]
fn flare_omitted_endpoint_coordinates_use_path_fallback() {
    let mut s = session();
    let mut end = |p: serde_json::Value| {
        let id = NodeId(s.execute("shape.flare", &p).unwrap()["id"].as_u64().unwrap());
        let spec = flare_settings(&s.doc().unwrap().doc, id).expect("a flare");
        Point::new(spec.params["x2"].as_f64().unwrap(), spec.params["y2"].as_f64().unwrap())
    };
    let e = end(json!({"cx": 100, "cy": 100, "pathLength": 200, "direction": 0}));
    assert!((e.x - 300.0).abs() < 1e-9 && (e.y - 100.0).abs() < 1e-9, "{e:?}");
    assert_eq!(end(json!({"cx": 100, "cy": 100, "pathLength": 200, "direction": 0, "x2": 40, "y2": 70})), Point::new(40.0, 70.0));
}

/// Settings a file holds with only one of `x2` and `y2` are not a flare's: the group stays as art,
/// but is not a flare that can be edited.
#[test]
fn flare_settings_with_a_lone_endpoint_coordinate_are_not_a_flare() {
    let mut s = session();
    let id = NodeId(s.execute("shape.flare", &json!({"cx": 100, "cy": 100, "rings": 2})).unwrap()["id"].as_u64().unwrap());
    let mut d = (*s.doc().unwrap().doc).clone();
    assert!(flare_settings(&d, id).is_some());
    let mut extras = d.node_mut(id).unwrap().extras_mut();
    let spec = extras.flare.as_deref_mut().expect("flare settings");
    spec.params.as_object_mut().unwrap().remove("y2");
    drop(extras);
    assert!(flare_settings(&d, id).is_none());
}

/// `shape.editFlare` on a flare scaled far down: a `pathLength`, an end point or a center that,
/// taken back to where the flare was drawn, is not a finite number is an error, and the flare keeps
/// its settings.
#[test]
fn edit_flare_end_points_that_are_not_finite_are_errors() {
    let mut s = session();
    let id = NodeId(s.execute("shape.flare", &json!({"cx": 100, "cy": 100, "rings": 2})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.scale", &json!({"sx": 1e-4, "sy": 1e-4})).unwrap();
    let before = flare_settings(&s.doc().unwrap().doc, id).expect("a flare");
    for (p, key) in [
        (json!({"pathLength": 1e305}), "x2"),
        (json!({"x2": 1e305, "y2": 0}), "x2"),
        (json!({"x2": 0, "y2": -1e305}), "y2"),
        (json!({"cx": 1e305, "cy": 0}), "cx"),
    ] {
        let err = s.execute("shape.editFlare", &p).unwrap_err().to_string();
        assert!(err.ends_with(&format!("{key} must be a finite coordinate")), "{p}: {err}");
        assert_eq!(flare_settings(&s.doc().unwrap().doc, id).expect("still a flare"), before, "{p}");
    }
}

/// A flare drawn again keeps its parts' pixel-aligned property, whatever the document's Align New
/// Objects to Pixel Grid is now, and a pixel-aligned flare that was moved is still a flare.
#[test]
fn edit_flare_keeps_its_parts_pixel_alignment() {
    let mut s = session();
    let aligned = |s: &Session, id: NodeId| -> Vec<bool> {
        s.doc().unwrap().doc.node(id).unwrap().children().unwrap().iter().map(|c| c.extras().pixel_aligned).collect()
    };
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    let on = NodeId(s.execute("shape.flare", &json!({"cx": 100.3, "cy": 200.6, "rings": 2})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.move", &json!({"dx": 10.25, "dy": 3.5})).unwrap();
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": false})).unwrap();
    let part = |s: &Session, id: NodeId, name: &str| -> NodeId {
        s.doc().unwrap().doc.node(id).unwrap().children().unwrap().iter().find(|c| c.name.as_deref() == Some(name)).unwrap().id
    };
    let centre = part(&s, on, "Center");
    s.execute("shape.editFlare", &json!({"rings": 4})).unwrap();
    assert!(aligned(&s, on).len() > 4 && aligned(&s, on).iter().all(|a| *a));
    // Each part drawn again keeps its id and its own property: without the rays, the center does
    // not take theirs.
    assert_eq!(part(&s, on, "Center"), centre);
    s.execute("object.setPixelAligned", &json!({"ids": [centre.0], "on": false})).unwrap();
    s.execute("select.set", &json!({"ids": [on.0]})).unwrap();
    s.execute("shape.editFlare", &json!({"rays": 0})).unwrap();
    let node = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().extras().pixel_aligned;
    assert!(!node(&s, centre) && node(&s, part(&s, on, "Halo")));
    let off = NodeId(s.execute("shape.flare", &json!({"cx": 300.3, "cy": 200.6, "rings": 2})).unwrap()["id"].as_u64().unwrap());
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    s.execute("shape.editFlare", &json!({"rings": 4})).unwrap();
    assert!(aligned(&s, off).iter().all(|a| !*a));
}

/// `shape.flare`'s `ringSeed` places the rings along the path anew and keeps their count and
/// sizes and the other parts; the same `ringSeed` draws the same flare, neighboring ones differ,
/// and a seed that is not a whole number of at least 0 (for `ringSeed`, below 2^53) is refused.
#[test]
fn flare_ring_seed_moves_only_the_rings() {
    let mut s = session();
    let parts = |s: &mut Session, ring_seed: Option<u64>| {
        let mut p = json!({"cx": 200, "cy": 200, "diameter": 60, "rays": 9, "rings": 6, "x2": 400, "y2": 300, "seed": 3});
        if let Some(r) = ring_seed {
            p["ringSeed"] = json!(r);
        }
        let id = NodeId(s.execute("shape.flare", &p).unwrap()["id"].as_u64().unwrap());
        let NodeKind::Group { children, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("flare is a group") };
        children.iter().map(|c| (c.name.clone(), c.geometric_bounds().unwrap())).collect::<Vec<_>>()
    };
    let plain = parts(&mut s, None);
    let placed = parts(&mut s, Some(11));
    assert_eq!(placed, parts(&mut s, Some(11)));
    assert_eq!(plain.len(), placed.len());
    let mut moved = 0;
    for ((name, a), (_, b)) in plain.iter().zip(&placed) {
        if name.as_deref() == Some("Ring") {
            assert!((a.width() - b.width()).abs() < 1e-9, "a ring keeps its size");
            moved += usize::from(a.center().distance(b.center()) > 1e-6);
        } else {
            assert_eq!(a, b, "{name:?}");
        }
    }
    assert_eq!(moved, 6, "every ring moves");
    assert_ne!(parts(&mut s, Some(0)), parts(&mut s, Some(1)), "neighboring seeds place the rings differently");
    let undo = s.doc().unwrap().history.undo.len();
    for bad in [json!(-1), json!(2.5), json!(true), json!(1u64 << 53)] {
        assert!(s.execute("shape.flare", &json!({"cx": 0, "cy": 0, "ringSeed": bad})).is_err(), "{bad}");
    }
    for bad in [json!(-1), json!(2.5), json!(true)] {
        assert!(s.execute("shape.flare", &json!({"cx": 0, "cy": 0, "seed": bad})).is_err(), "{bad}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn flare_small_ring_seeds_spread_the_first_ring_along_the_path() {
    let mut s = session();
    let mut positions = Vec::new();
    for seed in [0, 1, 2, 5, 11, (1u64 << 53) - 1] {
        let p = json!({"cx": 20, "cy": 30, "x2": 1020, "y2": 30, "rays": 0, "rings": 1, "ringSeed": seed});
        let id = NodeId(s.execute("shape.flare", &p).unwrap()["id"].as_u64().unwrap());
        let NodeKind::Group { children, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("flare is a group") };
        let ring = children.iter().find(|n| n.name.as_deref() == Some("Ring")).unwrap();
        let center = ring.geometric_bounds().unwrap().center();
        assert!((20.0..=1020.0).contains(&center.x), "seed {seed}: {center:?}");
        assert!((center.y - 30.0).abs() < 1e-9);
        positions.push(center.x);
    }
    assert!((positions[0] - positions[1]).abs() > 1.0, "neighboring small seeds visibly move the first ring: {positions:?}");
    let lo = positions[..5].iter().copied().fold(f64::INFINITY, f64::min);
    let hi = positions[..5].iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(hi - lo > 250.0, "small seeds spread the first ring along the path: {positions:?}");
}

/// A flare drawn with a small `ringSeed` and then drawn again by `shape.editFlare` keeps its first
/// ring where `shape.flare` put it: the SplitMix64-initialized Xorshift64 stream's first value
/// along the path, for each seed.
#[test]
fn edit_flare_draws_the_first_ring_of_a_small_ring_seed_where_it_was() {
    let first_t = |seed: u64| {
        let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        let mut state = z ^ (z >> 31);
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    let ring_x = |s: &Session, id: NodeId| {
        let NodeKind::Group { children, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("flare is a group") };
        children.iter().find(|n| n.name.as_deref() == Some("Ring")).unwrap().geometric_bounds().unwrap().center().x
    };
    let mut s = session();
    for seed in [0, 1, 2, 5, 11] {
        let p = json!({"cx": 20, "cy": 30, "x2": 1020, "y2": 30, "rays": 0, "rings": 1, "ringSeed": seed});
        let id = NodeId(s.execute("shape.flare", &p).unwrap()["id"].as_u64().unwrap());
        let expected = 20.0 + 1000.0 * first_t(seed);
        assert!((ring_x(&s, id) - expected).abs() < 1e-6, "seed {seed}: drawn at {}, expected {expected}", ring_x(&s, id));
        s.execute("shape.editFlare", &json!({"ids": [id.0], "opacity": 80})).unwrap();
        assert!((ring_x(&s, id) - expected).abs() < 1e-6, "seed {seed}: drawn again at {}, expected {expected}", ring_x(&s, id));
        s.execute("shape.editFlare", &json!({"ids": [id.0], "opacity": 40})).unwrap();
        assert!((ring_x(&s, id) - expected).abs() < 1e-6, "seed {seed}: a second edit keeps the ring");
    }
}

/// `shape.ellipse` without `anchors`, or with 4, draws the live ellipse it always drew.
#[test]
fn ellipse_with_four_anchors_is_the_live_ellipse() {
    let mut s = session();
    let draw = |s: &mut Session, extra: Option<u64>| {
        let mut p = json!({"x": 40, "y": 30, "width": 120, "height": 80});
        if let Some(n) = extra {
            p["anchors"] = json!(n);
        }
        let id = NodeId(s.execute("shape.ellipse", &p).unwrap()["id"].as_u64().unwrap());
        s.doc().unwrap().doc.node(id).unwrap().clone()
    };
    let (plain, four) = (draw(&mut s, None), draw(&mut s, Some(4)));
    for n in [&plain, &four] {
        assert!(matches!(n.live_shape(), Some(vectorcraft_doc::LiveShape::Ellipse { .. })), "{:?}", n.live_shape());
        assert_eq!(n.path_data().unwrap().anchor_count(), 4);
    }
    assert_eq!(plain.path_data(), four.path_data());
    assert_eq!(plain.live_shape(), four.live_shape());
}

/// Any other count draws a closed plain path of that many smooth anchors on the ellipse, its
/// bounds the typed size, as one undo step.
#[test]
fn ellipse_anchors_draw_that_many_anchors_on_the_ellipse() {
    let mut s = session();
    let (x, y, w, h) = (40.0, 30.0, 120.0, 80.0);
    let (c, rx, ry) = (Point::new(x + w / 2.0, y + h / 2.0), w / 2.0, h / 2.0);
    for n in [2u64, 3, 5, 6, 8] {
        let undo = s.doc().unwrap().history.undo.len();
        let id = NodeId(s.execute("shape.ellipse", &json!({"x": x, "y": y, "width": w, "height": h, "anchors": n})).unwrap()["id"].as_u64().unwrap());
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{n}: one undo step");
        let node = s.doc().unwrap().doc.node(id).unwrap();
        assert!(node.live_shape().is_none(), "{n}: a plain path");
        let path = node.path_data().unwrap();
        assert_eq!(path.subpaths.len(), 1);
        let sp = &path.subpaths[0];
        assert!(sp.closed, "{n}");
        assert_eq!(sp.anchors.len() as u64, n);
        for a in &sp.anchors {
            assert_eq!(a.kind, craft_geom::AnchorKind::Smooth, "{n}");
            let on = ((a.p.x - c.x) / rx).powi(2) + ((a.p.y - c.y) / ry).powi(2);
            assert!((on - 1.0).abs() < 0.01, "{n}: {:?} is off the ellipse ({on})", a.p);
        }
        let b = path.bounds().unwrap();
        for (got, want) in [(b.x0, x), (b.y0, y), (b.x1, x + w), (b.y1, y + h)] {
            assert!((got - want).abs() < 1e-6, "{n}: bounds {b:?}");
        }
    }
    // The first anchor is the left one, and they run clockwise on screen, as the live ellipse's do.
    let id = NodeId(s.execute("shape.ellipse", &json!({"x": x, "y": y, "width": w, "height": h, "anchors": 8})).unwrap()["id"].as_u64().unwrap());
    let sp = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].clone();
    assert!(sp.anchors[0].p.distance(Point::new(x, c.y)) < 1e-6, "{:?}", sp.anchors[0].p);
    assert!(sp.anchors[2].p.distance(Point::new(c.x, y)) < 1e-6, "{:?}", sp.anchors[2].p);
}

/// An `anchors` that is not a whole number from 2 to 1000 is refused, and nothing is drawn.
#[test]
fn ellipse_refuses_a_bad_anchor_count() {
    let mut s = session();
    let undo = s.doc().unwrap().history.undo.len();
    let range = |got: &str| format!("`anchors` must be a whole number between 2 and 1000 (got {got})");
    for (bad, want) in [
        (json!(0), range("0")),
        (json!(1), range("1")),
        (json!(2.5), range("2.5")),
        (json!(-3), range("-3")),
        (json!(1001), range("1001")),
        (json!("x"), "`anchors` must be a number, not \"x\"".to_string()),
        (json!("6"), "`anchors` must be a number, not \"6\"".to_string()),
        (json!(true), "`anchors` must be a number, not true".to_string()),
    ] {
        let e = s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 50, "height": 50, "anchors": bad})).unwrap_err().to_string();
        assert!(e.contains(&want), "{bad}: {e}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert!(s.doc().unwrap().doc.layers[0].children().unwrap().is_empty());
}

/// Through the session, Ctrl/Cmd in the Flare tool's center drag keeps the center's size while the
/// drag sizes the halo, and the flare drawn keeps both.
#[test]
fn flare_tool_ctrl_keeps_the_center_while_the_drag_sizes_the_halo() {
    let mut s = session();
    let v = ViewInfo::default();
    let cmd = vectorcraft_tools::Mods { cmd: true, ..Default::default() };
    s.select_tool("flare", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 240.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 200.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 200.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 500.0, 400.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 500.0, 400.0), v).unwrap();
    let st = s.doc().unwrap();
    let g = st.doc.node(st.selection.objects[0]).unwrap();
    let NodeKind::Group { children, .. } = &g.kind else { panic!("flare is a group") };
    let width = |name: &str| children.iter().find(|c| c.name.as_deref() == Some(name)).unwrap().geometric_bounds().unwrap().width();
    // The center as the key found it (80); the halo as a 160-point center with 20 % growth would
    // have it: 80 × 1.2 × 1.6 = 153.6 radius.
    assert!((width("Center") - 80.0).abs() < 0.5, "{}", width("Center"));
    assert!((width("Halo") - 2.0 * 153.6).abs() < 0.5, "{}", width("Halo"));
}

#[test]
fn reshape_moves_the_grabbed_point_and_its_neighbourhood() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    // Grab the middle of the top edge: a new anchor appears there and moves the full delta.
    s.execute("path.reshape", &json!({"id": r.0, "x": 50.0, "y": 0.0, "dx": 0.0, "dy": -40.0})).unwrap();
    let st = s.doc().unwrap();
    let pd = st.doc.node(r).unwrap().path_data().unwrap().clone();
    assert_eq!(pd.anchor_count(), 5);
    let pts: Vec<_> = pd.anchors().map(|(_, _, a)| a.p).collect();
    assert!(pts.iter().any(|p| (p.x - 50.0).abs() < 1e-6 && (p.y + 40.0).abs() < 1e-6), "{pts:?}");
    // Top corners follow partially, bottom corners (far away) stay put.
    let tl = pts.iter().find(|p| p.x < 1.0 && p.y < 0.0).expect("top-left moved up");
    assert!(tl.y > -40.0);
    assert!(pts.iter().filter(|p| (p.y - 100.0).abs() < 1e-9).count() == 2);
}

#[test]
fn reshape_falloff_follows_arc_length_on_open_paths() {
    let mut s = session();
    let id = NodeId(
        s.execute(
            "path.create",
            &json!({
                "anchors": [{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 200, "y": 0}, {"x": 300, "y": 0}],
                "closed": false
            }),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("path.reshape", &json!({"id": id.0, "x": 300.0, "y": 0.0, "dx": 0.0, "dy": 100.0, "radius": 250.0})).unwrap();
    let pts: Vec<_> = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert!((pts[3].y - 100.0).abs() < 1e-6, "grabbed end moves full delta: {pts:?}");
    assert!(pts[0].y.abs() < 1e-6, "far end stays put: {pts:?}");
    assert!(pts[2].y > 1.0 && pts[2].y < 100.0, "mid-anchor moves partially: {pts:?}");
    assert!(pts[1].y < pts[2].y, "nearer anchors move more: {pts:?}");
}

/// An open path for the Reshape tests.
fn reshape_open_path(s: &mut Session, anchors: Value) -> NodeId {
    NodeId(s.execute("path.create", &json!({"anchors": anchors, "closed": false})).unwrap()["id"].as_u64().unwrap())
}

/// The anchors of the path's first subpath.
fn reshape_anchors(s: &Session, id: NodeId) -> Vec<craft_geom::Anchor> {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.to_vec()
}

/// The share of the drag an anchor takes at `u` of the way from an end to the grabbed point.
fn reshape_share(u: f64) -> f64 {
    u * u * (3.0 - 2.0 * u)
}

/// Six anchors 100 apart along a zigzag 300 wide and 80 high.
fn reshape_zigzag() -> Value {
    json!([{"x": 0, "y": 0}, {"x": 60, "y": 80}, {"x": 120, "y": 0}, {"x": 180, "y": 80}, {"x": 240, "y": 0}, {"x": 300, "y": 80}])
}

#[test]
fn reshape_of_an_end_stretches_an_open_path_to_its_other_end() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_zigzag());
    let before = reshape_anchors(&s, id);
    s.execute("path.reshape", &json!({"id": id.0, "x": 300.0, "y": 80.0, "dx": 20.0, "dy": 50.0})).unwrap();
    let after = reshape_anchors(&s, id);
    assert_eq!(after.len(), 6);
    let moved: Vec<craft_geom::Vec2> = after.iter().zip(&before).map(|(a, b)| a.p - b.p).collect();
    assert_eq!(moved[0], craft_geom::Vec2::ZERO, "the other end stays in place: {moved:?}");
    for (i, m) in moved.iter().enumerate() {
        let share = reshape_share(i as f64 / 5.0);
        assert!((m.x - 20.0 * share).abs() < 1e-9 && (m.y - 50.0 * share).abs() < 1e-9, "anchor {i} takes {share} of the drag: {moved:?}");
    }
    assert_eq!(moved.len(), 6, "{moved:?}");
    assert!(moved.windows(2).all(|w| w[0].y < w[1].y), "each anchor moves less than the one after it: {moved:?}");
    // The path has no handles, and gets none.
    assert!(after.iter().all(|a| a.h_in == a.p && a.h_out == a.p), "{after:?}");
}

#[test]
fn reshape_of_a_middle_anchor_leaves_both_ends_of_an_open_path_in_place() {
    let mut s = session();
    let id = reshape_open_path(&mut s, json!([{"x": 0, "y": 0}, {"x": 30, "y": 0}, {"x": 200, "y": 0}, {"x": 230, "y": 0}, {"x": 400, "y": 0}]));
    s.execute("path.reshape", &json!({"id": id.0, "x": 200.0, "y": 0.0, "dx": 0.0, "dy": 100.0})).unwrap();
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert_eq!(y.len(), 5, "the grab was on an anchor, so none is added");
    assert_eq!((y[0], y[2], y[4]), (0.0, 100.0, 0.0), "{y:?}");
    // Each side is measured from its own end: 30 of 200 on the left, 170 of 200 on the right.
    assert!((y[1] - 100.0 * reshape_share(0.15)).abs() < 1e-9, "{y:?}");
    assert!((y[3] - 100.0 * reshape_share(0.85)).abs() < 1e-9, "{y:?}");
}

#[test]
fn reshape_keeps_the_handles_of_a_smooth_anchor_in_line() {
    let mut s = session();
    let id = reshape_open_path(
        &mut s,
        json!([
            {"x": 0, "y": 0, "out": [40, 0]},
            {"x": 100, "y": 0, "in": [60, 0], "out": [140, 0], "smooth": true},
            {"x": 200, "y": 0, "in": [160, 0]}
        ]),
    );
    s.execute("path.reshape", &json!({"id": id.0, "x": 200.0, "y": 0.0, "dx": 0.0, "dy": 100.0})).unwrap();
    let a = reshape_anchors(&s, id);
    // The control polygon is 200 long and the middle anchor is halfway: it takes half the drag,
    // and its handles, 40 either side, take 0.2 and 0.8 of it.
    assert!((a[1].p.y - 50.0).abs() < 1e-9 && (a[1].h_in.y - 20.0).abs() < 1e-9 && (a[1].h_out.y - 80.0).abs() < 1e-9, "{a:?}");
    let (to_in, to_out) = (a[1].h_in - a[1].p, a[1].h_out - a[1].p);
    assert!(to_in.cross(to_out).abs() < 1e-9 && to_in.dot(to_out) < 0.0, "the handles stay opposite each other: {a:?}");
    // The end that stays keeps its handle, and the grabbed end's handle moves with it.
    assert_eq!((a[0].p, a[0].h_out), (Point::new(0.0, 0.0), Point::new(40.0, 0.0)));
    assert_eq!((a[2].p, a[2].h_in), (Point::new(200.0, 100.0), Point::new(160.0, 100.0)));
}

/// A `radius` still bounds the reach on an open path, as it did before the path stretched to its ends.
#[test]
fn reshape_with_a_radius_moves_only_the_anchors_within_it() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_zigzag());
    s.execute("path.reshape", &json!({"id": id.0, "x": 300.0, "y": 80.0, "dx": 0.0, "dy": 50.0, "radius": 150.0})).unwrap();
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert_eq!(&y[..4], &[0.0, 80.0, 0.0, 80.0], "anchors 200 or more along the path stay: {y:?}");
    assert!(y[4] > 0.0 && y[4] < 50.0 && y[5] == 130.0, "{y:?}");
}

#[test]
fn reshape_measures_an_open_path_along_its_control_polygon() {
    let mut s = session();
    // The first segment's control polygon is 60 + 100 + 60 long, its chord 100 and its arc 150 to
    // 160; the second segment is a line 100 long.
    let id = reshape_open_path(&mut s, json!([{"x": 0, "y": 0, "out": [0, 60]}, {"x": 100, "y": 0, "in": [100, 60]}, {"x": 200, "y": 0}]));
    s.execute("path.reshape", &json!({"id": id.0, "x": 200.0, "y": 0.0, "dx": 0.0, "dy": 100.0})).unwrap();
    let a = reshape_anchors(&s, id);
    let u: f64 = 220.0 / 320.0;
    assert!((a[1].p.y - 100.0 * reshape_share(u)).abs() < 1e-9, "{a:?}");
    // The in handle lies 160 along the polygon, and takes the share on the tangent line at its anchor.
    let handle = reshape_share(u) + 6.0 * u * (1.0 - u) * (160.0 / 320.0 - u);
    assert!((a[1].h_in.y - 60.0 - 100.0 * handle).abs() < 1e-9, "{a:?}");
    // The end that stays keeps its handle.
    assert_eq!((a[0].p, a[0].h_out), (Point::new(0.0, 0.0), Point::new(0.0, 60.0)));
}

#[test]
fn reshape_of_a_point_on_a_segment_stretches_an_open_path_from_the_new_anchor() {
    let mut s = session();
    let id = reshape_open_path(&mut s, json!([{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 200, "y": 0}, {"x": 300, "y": 0}]));
    s.execute("path.reshape", &json!({"id": id.0, "x": 250.0, "y": 0.0, "dx": 0.0, "dy": 100.0})).unwrap();
    let p: Vec<Point> = reshape_anchors(&s, id).iter().map(|a| a.p).collect();
    assert_eq!(p.len(), 5, "the grab adds an anchor: {p:?}");
    assert_eq!((p[0], p[3], p[4]), (Point::new(0.0, 0.0), Point::new(250.0, 100.0), Point::new(300.0, 0.0)), "{p:?}");
    assert!((p[1].y - 100.0 * reshape_share(0.4)).abs() < 1e-9 && (p[2].y - 100.0 * reshape_share(0.8)).abs() < 1e-9, "{p:?}");
}

#[test]
fn reshape_of_an_end_of_a_two_anchor_path_moves_only_that_end() {
    let mut s = session();
    let id = reshape_open_path(&mut s, json!([{"x": 0, "y": 0, "out": [30, 0]}, {"x": 100, "y": 0, "in": [70, 0]}]));
    s.execute("path.reshape", &json!({"id": id.0, "x": 100.0, "y": 0.0, "dx": 10.0, "dy": 50.0})).unwrap();
    let a = reshape_anchors(&s, id);
    assert_eq!((a[0].p, a[0].h_out), (Point::new(0.0, 0.0), Point::new(30.0, 0.0)));
    assert_eq!((a[1].p, a[1].h_in), (Point::new(110.0, 50.0), Point::new(80.0, 50.0)));
}

#[test]
fn reshape_keeps_smooth_anchors_on_both_sides_of_the_grabbed_one_in_line() {
    let mut s = session();
    // Smooth anchors with handles of unequal length, on a curve, before and after the grabbed anchor.
    let id = reshape_open_path(
        &mut s,
        json!([
            {"x": 0, "y": 0},
            {"x": 100, "y": 50, "in": [80, 40], "out": [160, 80], "smooth": true},
            {"x": 250, "y": 0, "in": [220, 0], "out": [290, 0], "smooth": true},
            {"x": 400, "y": 60, "in": [340, 90], "out": [420, 50], "smooth": true},
            {"x": 500, "y": 0}
        ]),
    );
    let before = reshape_anchors(&s, id);
    s.execute("path.reshape", &json!({"id": id.0, "x": 250.0, "y": 0.0, "dx": 35.0, "dy": -80.0})).unwrap();
    let a = reshape_anchors(&s, id);
    let drag = craft_geom::Vec2::new(35.0, -80.0);
    assert_eq!((a[2].p - before[2].p, a[2].h_in - before[2].h_in, a[2].h_out - before[2].h_out), (drag, drag, drag));
    for i in [1, 3] {
        let (to_in, to_out) = (a[i].h_in - a[i].p, a[i].h_out - a[i].p);
        assert!(to_in.cross(to_out).abs() < 1e-9 && to_in.dot(to_out) < 0.0, "anchor {i}'s handles stay opposite each other: {a:?}");
        let moved = a[i].p - before[i].p;
        assert!(
            moved.cross(drag).abs() < 1e-9 && moved.hypot() > 1.0 && moved.hypot() < drag.hypot() - 1.0,
            "anchor {i} takes part of the drag: {a:?}"
        );
        // The handle on the grabbed anchor's side moves farther than its anchor, and the other one less.
        let (h_in, h_out) = ((a[i].h_in - before[i].h_in).hypot(), (a[i].h_out - before[i].h_out).hypot());
        let (nearer, farther) = if i == 1 { (h_out, h_in) } else { (h_in, h_out) };
        assert!(nearer > moved.hypot() + 1.0 && farther < moved.hypot() - 1.0, "anchor {i}: {a:?}");
    }
    assert_eq!((a[0].p, a[4].p), (before[0].p, before[4].p));
}

#[test]
fn reshape_moves_a_long_handle_against_the_drag_to_keep_its_anchor_smooth() {
    let mut s = session();
    let id =
        reshape_open_path(&mut s, json!([{"x": 0, "y": 0}, {"x": 100, "y": 0, "in": [10, 0], "out": [190, 0], "smooth": true}, {"x": 400, "y": 0}]));
    s.execute("path.reshape", &json!({"id": id.0, "x": 400.0, "y": 0.0, "dx": 0.0, "dy": 100.0})).unwrap();
    let a = reshape_anchors(&s, id);
    // The anchor is a quarter of the way along and takes 0.15625 of the drag. The tangent line
    // there has slope 1.125, and each handle lies 0.225 of the way from the anchor: the in handle
    // takes 0.15625 - 0.253125, a share below 0, and the out handle 0.15625 + 0.253125.
    assert!((a[1].p.y - 15.625).abs() < 1e-9 && (a[1].h_in.y + 9.6875).abs() < 1e-9 && (a[1].h_out.y - 40.9375).abs() < 1e-9, "{a:?}");
    let (to_in, to_out) = (a[1].h_in - a[1].p, a[1].h_out - a[1].p);
    assert!(to_in.cross(to_out).abs() < 1e-9 && to_in.dot(to_out) < 0.0, "the handles stay opposite each other: {a:?}");
}

#[test]
fn reshape_refuses_a_negative_radius() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_zigzag());
    let before = reshape_anchors(&s, id);
    let steps = s.doc().unwrap().history.undo.len();
    let e = s.execute("path.reshape", &json!({"id": id.0, "x": 300.0, "y": 80.0, "dx": 0.0, "dy": 50.0, "radius": -50.0})).unwrap_err();
    assert!(e.to_string().contains("`radius` must be 0 or more"), "{e}");
    assert_eq!(reshape_anchors(&s, id), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

#[test]
fn reshape_by_no_distance_on_an_anchor_records_no_undo_step() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_zigzag());
    let before = reshape_anchors(&s, id);
    let steps = s.doc().unwrap().history.undo.len();
    for params in [json!({"id": id.0, "x": 300.0, "y": 80.0}), json!({"id": id.0, "x": 120.0, "y": 0.0, "dx": 0.0, "dy": 0.0, "radius": 40.0})] {
        s.execute("path.reshape", &params).unwrap();
    }
    assert_eq!(reshape_anchors(&s, id), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    // A drag that moves the anchor is still one step.
    s.execute("path.reshape", &json!({"id": id.0, "x": 300.0, "y": 80.0, "dx": 0.0, "dy": 1.0})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
}

/// Seven anchors 70 apart along a line, from x 0 to x 420.
fn reshape_line_of_seven() -> Value {
    json!([{"x": 0, "y": 0}, {"x": 70, "y": 0}, {"x": 140, "y": 0}, {"x": 210, "y": 0}, {"x": 280, "y": 0}, {"x": 350, "y": 0}, {"x": 420, "y": 0}])
}

#[test]
fn reshape_with_two_focal_points_moves_the_anchors_between_them_whole() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_line_of_seven());
    s.execute("path.reshape", &json!({"id": id.0, "x": 280.0, "y": 0.0, "dx": 0.0, "dy": 100.0, "focal": [[0, 2]]})).unwrap();
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert_eq!(&y[2..5], &[100.0, 100.0, 100.0], "both focal points and the anchor between them: {y:?}");
    assert_eq!((y[0], y[6]), (0.0, 0.0), "the ends stay: {y:?}");
    // Each side stretches from its own end to its nearer focal point, 140 along the path.
    assert!((y[1] - 100.0 * reshape_share(0.5)).abs() < 1e-9 && (y[5] - 100.0 * reshape_share(0.5)).abs() < 1e-9, "{y:?}");
}

#[test]
fn reshape_of_a_closed_path_selected_whole_moves_all_of_it() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let before = s.doc().unwrap().doc.node(r).unwrap().path_data().unwrap().clone();
    s.execute("path.reshape", &json!({"id": r.0, "x": 0.0, "y": 0.0, "dx": 15.0, "dy": -40.0, "focal": []})).unwrap();
    let after = s.doc().unwrap().doc.node(r).unwrap().path_data().unwrap().clone();
    assert_eq!(after.anchor_count(), before.anchor_count(), "a grab on an anchor adds none");
    let drag = craft_geom::Vec2::new(15.0, -40.0);
    for ((_, _, a), (_, _, b)) in after.anchors().zip(before.anchors()) {
        assert_eq!((a.p - b.p, a.h_in - b.h_in, a.h_out - b.h_out), (drag, drag, drag), "{after:?}");
    }
}

#[test]
fn reshape_leaves_the_anchors_that_are_not_selected_in_place() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_line_of_seven());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2], [0, 3], [0, 4], [0, 5]], "mode": "set"})).unwrap();
    s.execute("path.reshape", &json!({"id": id.0, "x": 350.0, "y": 0.0, "dx": 0.0, "dy": 100.0, "focal": []})).unwrap();
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert_eq!((y[0], y[1], y[5], y[6]), (0.0, 0.0, 100.0, 0.0), "{y:?}");
    // The stretch runs from the last anchor that is not selected, 280 from the focal point.
    for i in 2..5 {
        let u = (i as f64 - 1.0) / 4.0;
        assert!((y[i] - 100.0 * reshape_share(u)).abs() < 1e-9, "anchor {i} takes {u} of the way: {y:?}");
    }
}

/// A step with neither `focal` nor `radius`, as one recorded before focal points, plays as it did
/// then: the selection does not matter, and a closed path follows with the default falloff.
#[test]
fn reshape_without_focal_or_radius_keeps_the_earlier_rule() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_line_of_seven());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2], [0, 3], [0, 4], [0, 5]], "mode": "set"})).unwrap();
    s.execute("path.reshape", &json!({"id": id.0, "x": 350.0, "y": 0.0, "dx": 0.0, "dy": 100.0})).unwrap();
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert_eq!((y[0], y[5], y[6]), (0.0, 100.0, 0.0), "{y:?}");
    // Anchor 1 is not selected and still takes its share, measured from the end 350 away.
    for i in 1..5 {
        let u = i as f64 / 5.0;
        assert!((y[i] - 100.0 * reshape_share(u)).abs() < 1e-9, "anchor {i} takes {u} of the way: {y:?}");
    }
    // `focal: null` is the same as leaving it out.
    let r = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("path.reshape", &json!({"id": r.0, "x": 0.0, "y": 0.0, "dx": 0.0, "dy": -40.0, "focal": null})).unwrap();
    let pts: Vec<Point> = s.doc().unwrap().doc.node(r).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect();
    assert!(pts.contains(&Point::new(0.0, -40.0)), "{pts:?}");
    assert!(pts.contains(&Point::new(100.0, 100.0)), "the far corner stays: {pts:?}");
}

#[test]
fn reshape_of_a_partly_selected_closed_path_stretches_between_the_anchors_that_stay() {
    let mut s = session();
    let id = NodeId(
        s.execute(
            "path.create",
            &json!({"anchors": [{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 200, "y": 0}, {"x": 200, "y": 100}, {"x": 100, "y": 100}, {"x": 0, "y": 100}], "closed": true}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    // Anchors 5, 0, 1 and 2 are selected; 3 and 4 stay. The walk runs 4, 5, 0, 1, 2, 3.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 5], [0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
    s.execute("path.reshape", &json!({"id": id.0, "x": 0.0, "y": 0.0, "dx": 0.0, "dy": -50.0, "focal": []})).unwrap();
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert_eq!((y[0], y[3], y[4]), (-50.0, 100.0, 100.0), "{y:?}");
    // From anchor 4 to the focal point is 200: anchor 5 is halfway. From anchor 3 back to it is
    // 300: anchor 2 is a third of the way and anchor 1 two thirds.
    let want = [(5, 100.0 + -50.0 * reshape_share(0.5)), (2, -50.0 * reshape_share(1.0 / 3.0)), (1, -50.0 * reshape_share(2.0 / 3.0))];
    for (i, w) in want {
        assert!((y[i] - w).abs() < 1e-9, "anchor {i}: {y:?}");
    }
}

#[test]
fn reshape_of_a_segment_keeps_the_selected_anchors_and_selects_the_new_one() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_line_of_seven());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 3], [0, 4], [0, 5]], "mode": "set"})).unwrap();
    s.execute("path.reshape", &json!({"id": id.0, "x": 245.0, "y": 0.0, "dx": 0.0, "dy": 60.0, "focal": [[0, 5]]})).unwrap();
    let a = reshape_anchors(&s, id);
    assert_eq!(a.len(), 8, "the grab adds an anchor between 210 and 280");
    let selected: Vec<(usize, usize)> = s.doc().unwrap().selection.partial(id).unwrap().iter().copied().collect();
    assert_eq!(selected, vec![(0, 3), (0, 4), (0, 5), (0, 6)], "the same points stay selected, with the new one");
    // The focal point given before the anchor was added still names the anchor at 350.
    let y: Vec<f64> = a.iter().map(|a| a.p.y).collect();
    assert_eq!(&y[4..7], &[60.0, 60.0, 60.0], "{y:?}");
    assert_eq!((y[0], y[1], y[2], y[7]), (0.0, 0.0, 0.0, 0.0), "{y:?}");
}

#[test]
fn reshape_of_a_segment_with_a_selected_anchor_index_past_the_end_does_not_panic() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_line_of_seven());
    let past = usize::MAX;
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, past]], "mode": "set"})).unwrap();
    s.execute("path.reshape", &json!({"id": id.0, "x": 175.0, "y": 0.0, "dx": 0.0, "dy": 10.0})).unwrap();
    s.execute("path.reshape", &json!({"id": id.0, "x": 105.0, "y": 0.0, "dx": 0.0, "dy": 10.0})).unwrap();
    assert_eq!(reshape_anchors(&s, id).len(), 9);
}

#[test]
fn reshape_of_a_segment_keeps_a_selected_segment_as_its_two_halves() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_line_of_seven());
    s.execute("select.segments", &json!({"id": id.0, "segments": [[0, 2], [0, 4]], "mode": "set"})).unwrap();
    s.execute("path.reshape", &json!({"id": id.0, "x": 175.0, "y": 0.0, "dx": 0.0, "dy": 0.0})).unwrap();
    let st = s.doc().unwrap();
    let segments: Vec<(usize, usize)> = st.selection.segments[&id].iter().copied().collect();
    assert_eq!(segments, vec![(0, 2), (0, 3), (0, 5)]);
    let anchors: Vec<(usize, usize)> = st.selection.partial(id).unwrap().iter().copied().collect();
    assert_eq!(anchors, vec![(0, 2), (0, 3), (0, 4), (0, 5), (0, 6)], "the new anchor moves with the segment's ends");
}

#[test]
fn reshape_moves_only_the_subpaths_with_a_focal_point() {
    let mut s = session();
    let id = NodeId(s.execute("path.create", &json!({"d": "M0 0 L100 0 L200 0 M0 100 L100 100 L200 100"})).unwrap()["id"].as_u64().unwrap());
    s.execute("path.reshape", &json!({"id": id.0, "x": 200.0, "y": 0.0, "dx": 0.0, "dy": 40.0, "focal": []})).unwrap();
    let pd = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
    let y: Vec<Vec<f64>> = pd.subpaths.iter().map(|sp| sp.anchors.iter().map(|a| a.p.y).collect()).collect();
    assert_eq!(y[1], vec![100.0, 100.0, 100.0], "{y:?}");
    assert_eq!((y[0][0], y[0][2]), (0.0, 40.0), "{y:?}");
    // A focal point on the other subpath stretches that one too.
    s.execute("path.reshape", &json!({"id": id.0, "x": 200.0, "y": 40.0, "dx": 0.0, "dy": 10.0, "focal": [[1, 1]]})).unwrap();
    let pd = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
    assert_eq!(pd.subpaths[1].anchors.iter().map(|a| a.p.y).collect::<Vec<_>>(), vec![100.0, 110.0, 100.0]);
}

#[test]
fn reshape_refuses_a_focal_point_that_is_not_an_anchor() {
    let mut s = session();
    let id = reshape_open_path(&mut s, reshape_line_of_seven());
    let before = reshape_anchors(&s, id);
    for (focal, want) in [
        (json!([[0, 7]]), "`focal` names [0, 7], which is not an anchor of the path"),
        (json!([[1, 0]]), "`focal` names [1, 0], which is not an anchor of the path"),
        (json!([[0, -1]]), "invalid anchor index -1"),
        (json!({"0": 1}), "`focal` must be an array of [subpath, anchor] pairs"),
    ] {
        let e = s.execute("path.reshape", &json!({"id": id.0, "x": 420.0, "y": 0.0, "dx": 0.0, "dy": 10.0, "focal": focal})).unwrap_err();
        assert!(e.to_string().contains(want), "{e}");
    }
    assert_eq!(reshape_anchors(&s, id), before);
    let steps = s.doc().unwrap().history.undo.len();
    // An empty `focal` chooses the focal-point rule too, so it cannot go with `radius` either.
    for focal in [json!([[0, 2]]), json!([])] {
        let e =
            s.execute("path.reshape", &json!({"id": id.0, "x": 420.0, "y": 0.0, "dx": 0.0, "dy": 10.0, "focal": focal, "radius": 50.0})).unwrap_err();
        assert!(e.to_string().contains("`focal` and `radius` cannot be used together"), "{focal}: {e}");
    }
    assert_eq!(reshape_anchors(&s, id), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

/// The line of seven, selected whole, with the Reshape tool picked.
fn reshape_tool_on_a_line(s: &mut Session) -> NodeId {
    let id = reshape_open_path(s, reshape_line_of_seven());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.select_tool("reshape", ViewInfo::default()).unwrap();
    id
}

/// Presses at `a`, drags to `b` unless it is `a` (a click), and releases, with Shift when `shift`.
fn reshape_gesture(s: &mut Session, a: (f64, f64), b: (f64, f64), shift: bool) {
    let v = ViewInfo::default();
    let mods = vectorcraft_tools::Mods { shift, ..vectorcraft_tools::Mods::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, a.0, a.1).with_mods(mods), v).unwrap();
    if a != b {
        s.pointer(&PointerEvent::new(PointerKind::Drag, b.0, b.1).with_mods(mods), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, b.0, b.1).with_mods(mods), v).unwrap();
}

/// Where the Reshape tool draws its highlighted focal points.
fn reshape_highlights(s: &mut Session) -> Vec<Point> {
    s.overlays(ViewInfo::default())
        .into_iter()
        .filter_map(|o| match o {
            vectorcraft_tools::Overlay::Anchor { p, filled: true, .. } => Some(p),
            _ => None,
        })
        .collect()
}

#[test]
fn reshape_tool_shift_click_adds_focal_points_that_a_drag_moves_together() {
    let mut s = session();
    let id = reshape_tool_on_a_line(&mut s);
    let steps = s.doc().unwrap().history.undo.len();
    reshape_gesture(&mut s, (140.0, 0.0), (140.0, 0.0), false);
    reshape_gesture(&mut s, (280.0, 0.0), (280.0, 0.0), true);
    assert_eq!(reshape_highlights(&mut s), vec![Point::new(140.0, 0.0), Point::new(280.0, 0.0)]);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "a click on an anchor is not an edit");
    reshape_gesture(&mut s, (280.0, 0.0), (280.0, 100.0), false);
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert_eq!(&y[2..5], &[100.0, 100.0, 100.0], "{y:?}");
    assert!((y[1] - 50.0).abs() < 1e-9 && (y[5] - 50.0).abs() < 1e-9 && y[0] == 0.0 && y[6] == 0.0, "{y:?}");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "the drag is one step");
    assert_eq!(reshape_highlights(&mut s), vec![Point::new(140.0, 100.0), Point::new(280.0, 100.0)], "the focal points stay highlighted");
}

#[test]
fn reshape_tool_shift_click_on_a_focal_point_removes_it_and_a_click_starts_again() {
    for (clicks, want) in [
        // Shift-click 140 again: only 280 is a focal point.
        (vec![(140.0, false), (280.0, true), (140.0, true)], vec![Point::new(280.0, 0.0)]),
        // A click without Shift: only 350 is a focal point.
        (vec![(140.0, false), (280.0, true), (350.0, false)], vec![Point::new(350.0, 0.0)]),
    ] {
        let mut s = session();
        let id = reshape_tool_on_a_line(&mut s);
        for (x, shift) in clicks {
            reshape_gesture(&mut s, (x, 0.0), (x, 0.0), shift);
        }
        assert_eq!(reshape_highlights(&mut s), want);
        let at = (want[0].x, 0.0);
        reshape_gesture(&mut s, at, (at.0, 100.0), false);
        let full = reshape_anchors(&s, id).iter().filter(|a| a.p.y == 100.0).count();
        assert_eq!(full, 1, "only the dragged focal point moves whole: {:?}", reshape_anchors(&s, id));
    }
}

#[test]
fn reshape_tool_focal_point_stays_its_anchor_when_another_anchor_moves_onto_it() {
    let mut s = session();
    let id = reshape_tool_on_a_line(&mut s);
    reshape_gesture(&mut s, (280.0, 0.0), (280.0, 0.0), false);
    // Anchor 2 now lies where the focal point, anchor 4, lies.
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 2, "x": 280.0, "y": 0.0})).unwrap();
    // A Shift-click adds the last anchor, and a drag from it moves it and anchor 4 whole.
    reshape_gesture(&mut s, (420.0, 0.0), (420.0, 0.0), true);
    reshape_gesture(&mut s, (420.0, 0.0), (420.0, 100.0), false);
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert!(y[4] == 100.0 && y[6] == 100.0 && y[2] < 100.0, "{y:?}");
}

#[test]
fn reshape_tool_anchor_added_before_a_focal_point_keeps_it_highlighted() {
    let mut s = session();
    let id = reshape_tool_on_a_line(&mut s);
    reshape_gesture(&mut s, (280.0, 0.0), (280.0, 0.0), false);
    // A Shift-click on the segment from 70 to 140 adds anchor 2, before the focal point.
    reshape_gesture(&mut s, (105.0, 0.0), (105.0, 0.0), true);
    assert_eq!(reshape_anchors(&s, id).len(), 8);
    assert_eq!(reshape_highlights(&mut s), vec![Point::new(280.0, 0.0), Point::new(105.0, 0.0)]);
    // A drag from the added anchor moves both focal points whole.
    reshape_gesture(&mut s, (105.0, 0.0), (105.0, 40.0), false);
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert!(y[2] == 40.0 && y[5] == 40.0, "{y:?}");
}

#[test]
fn reshape_tool_focal_point_moved_by_another_edit_is_not_passed_to_another_anchor() {
    let mut s = session();
    let id = reshape_tool_on_a_line(&mut s);
    reshape_gesture(&mut s, (280.0, 0.0), (280.0, 0.0), false);
    // The focal point, anchor 4, moves away, and anchor 2 takes its old place.
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 4, "x": 280.0, "y": 50.0})).unwrap();
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 2, "x": 280.0, "y": 0.0})).unwrap();
    assert_eq!(reshape_highlights(&mut s), vec![]);
    // A Shift-click adds the last anchor, and a drag from it moves it alone as the focal point.
    reshape_gesture(&mut s, (420.0, 0.0), (420.0, 0.0), true);
    assert_eq!(reshape_highlights(&mut s), vec![Point::new(420.0, 0.0)]);
    reshape_gesture(&mut s, (420.0, 0.0), (420.0, 100.0), false);
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert!(y[6] == 100.0 && y[2] < 100.0, "{y:?}");
}

#[test]
fn reshape_tool_drag_from_an_anchor_that_is_not_highlighted_moves_only_it_whole() {
    let mut s = session();
    let id = reshape_tool_on_a_line(&mut s);
    reshape_gesture(&mut s, (140.0, 0.0), (140.0, 0.0), false);
    reshape_gesture(&mut s, (350.0, 0.0), (350.0, 100.0), false);
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert!(y[2] < 100.0 && y[5] == 100.0, "{y:?}");
    assert_eq!(reshape_highlights(&mut s), vec![Point::new(350.0, 100.0)]);
}

#[test]
fn reshape_tool_click_on_a_segment_adds_a_highlighted_anchor() {
    let mut s = session();
    let id = reshape_tool_on_a_line(&mut s);
    let steps = s.doc().unwrap().history.undo.len();
    reshape_gesture(&mut s, (140.0, 0.0), (140.0, 0.0), false);
    reshape_gesture(&mut s, (245.0, 0.0), (245.0, 0.0), true);
    assert_eq!(reshape_anchors(&s, id).len(), 8);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "adding the anchor is one step");
    assert_eq!(reshape_highlights(&mut s), vec![Point::new(140.0, 0.0), Point::new(245.0, 0.0)]);
    reshape_gesture(&mut s, (245.0, 0.0), (245.0, 60.0), false);
    let a = reshape_anchors(&s, id);
    assert_eq!((a[2].p.y, a[3].p.y, a[4].p.y), (60.0, 60.0, 60.0), "{a:?}");
    // Undo takes back the drag, then the added anchor. The highlights stay where the drag left
    // them, where no anchor is now, so none shows.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(reshape_anchors(&s, id).len(), 7);
    assert!(reshape_highlights(&mut s).is_empty());
}

#[test]
fn reshape_tool_escape_during_a_drag_keeps_the_path_and_its_focal_points() {
    let mut s = session();
    let id = reshape_tool_on_a_line(&mut s);
    let before = reshape_anchors(&s, id);
    let steps = s.doc().unwrap().history.undo.len();
    reshape_gesture(&mut s, (140.0, 0.0), (140.0, 0.0), false);
    reshape_gesture(&mut s, (280.0, 0.0), (280.0, 0.0), true);
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, 280.0, 0.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 90.0), v).unwrap();
    assert_ne!(reshape_anchors(&s, id), before, "the preview moves the path");
    s.tool_key(ToolKey::Escape, vectorcraft_tools::Mods::default(), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 90.0), v).unwrap();
    assert_eq!(reshape_anchors(&s, id), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    assert_eq!(reshape_highlights(&mut s), vec![Point::new(140.0, 0.0), Point::new(280.0, 0.0)]);
}

#[test]
fn reshape_tool_shift_drag_from_an_anchor_that_is_not_highlighted_moves_only_it() {
    let mut s = session();
    let id = reshape_tool_on_a_line(&mut s);
    reshape_gesture(&mut s, (140.0, 0.0), (140.0, 0.0), false);
    // Shift keeps the drag's angle; the highlighted anchor at 140 does not move whole with it.
    reshape_gesture(&mut s, (350.0, 0.0), (350.0, 100.0), true);
    let y: Vec<f64> = reshape_anchors(&s, id).iter().map(|a| a.p.y).collect();
    assert!(y[5] == 100.0 && y[2] < 100.0, "{y:?}");
    assert_eq!(reshape_highlights(&mut s), vec![Point::new(350.0, 100.0)]);
}

#[test]
fn reshape_tool_click_on_a_curved_segment_highlights_the_anchor_it_adds() {
    // Points on the curve from 0 to 300, away from its anchors, each clicked from off it on a
    // new copy of the path.
    let c = craft_geom::CubicBez::new(Point::new(0.0, 0.0), Point::new(40.0, -90.0), Point::new(230.0, 110.0), Point::new(300.0, 0.0));
    for k in 1..60 {
        let t = 0.05 + 0.015 * f64::from(k);
        for off in [(0.3, -0.2), (-2.1, 1.7), (2.6, 2.2)] {
            let mut s = session();
            let id = NodeId(
                s.execute(
                    "path.create",
                    &json!({"anchors": [{"x": 0, "y": 0, "out": [40, -90]}, {"x": 300, "y": 0, "in": [230, 110]}, {"x": 600, "y": 0}]}),
                )
                .unwrap()["id"]
                    .as_u64()
                    .unwrap(),
            );
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.select_tool("reshape", ViewInfo::default()).unwrap();
            let q = craft_geom::ParamCurve::eval(&c, t);
            reshape_gesture(&mut s, (q.x + off.0, q.y + off.1), (q.x + off.0, q.y + off.1), false);
            let a = reshape_anchors(&s, id);
            assert_eq!(a.len(), 4, "t {t}, {off:?}");
            assert_eq!(reshape_highlights(&mut s), vec![a[1].p], "t {t}, {off:?}");
        }
    }
}

#[test]
fn reshape_tool_leaves_a_locked_or_hidden_path_alone() {
    for command in ["object.lock", "object.hide"] {
        let mut s = session();
        let id = reshape_tool_on_a_line(&mut s);
        let before = reshape_anchors(&s, id);
        s.execute(command, &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).ok();
        reshape_gesture(&mut s, (420.0, 0.0), (420.0, 0.0), false);
        reshape_gesture(&mut s, (420.0, 0.0), (420.0, 60.0), false);
        assert_eq!(reshape_anchors(&s, id), before, "{command}");
        assert!(reshape_highlights(&mut s).is_empty(), "{command}");
    }
}

#[test]
fn graph_tool_drag_creates_a_graph_and_asks_for_data() {
    let mut s = session();
    let v = ViewInfo::default();
    let undo_before = s.doc().unwrap().history.undo.len();
    s.select_tool("pieGraph", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 300.0, 250.0), v).unwrap();
    let ui = s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 250.0), v).unwrap();
    assert!(ui.iter().any(|r| matches!(r, crate::UiRequest::Dialog(k, _) if k == "graphData")), "{ui:?}");
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo_before + 1);
    let g = st.doc.node(st.selection.objects[0]).unwrap();
    assert_eq!(g.extras().graph.as_ref().unwrap().kind, vectorcraft_doc::GraphKind::Pie);
    assert_eq!(g.extras().graph.as_ref().unwrap().rect, craft_geom::Rect::new(100.0, 100.0, 300.0, 250.0));
}

#[test]
fn stale_current_layer_id_never_targets_a_reused_id() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 5.0, 5.0, 10.0, 10.0);
    let layer = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("edit.undo", &json!({})).unwrap();
    // The undone layer's id is handed out again, here to a compound path.
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let c = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(c, layer, "precondition: id reused");
    // Undo gives back the layer that was current before New Layer; a remembered id left over
    // from elsewhere still names the compound path now.
    s.doc_mut().unwrap().active_layer = Some(c);
    let d = rect(&mut s, 50.0, 50.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [d.0]})).unwrap();
    s.execute("object.arrange.sendToCurrentLayer", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.node(c).unwrap().children().unwrap().len(), 2, "the compound path holds only the two rectangles it was made from");
    assert!(doc.parent_of(d).is_some_and(|p| doc.node(p).unwrap().is_layer()));
    // layer.delete without an id must not delete the compound path.
    s.execute("layer.delete", &json!({})).ok();
    assert!(s.doc().unwrap().doc.node(c).is_some());
}

/// An untagged PNG supplies display RGB, including when Mosaic turns it into gray tiles.
fn mosaic_preserves_display_samples(gray: bool) {
    use vectorcraft_color::{Color, Paint, cms};
    let rgb = [200u8, 60, 40].map(|v| f32::from(v) / 255.0);
    let want = if gray { [0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]; 3] } else { rgb };
    let raster = vectorcraft_trace::Raster::from_fn(12, 4, |x, _| {
        if x < 4 {
            [200, 60, 40, 255]
        } else if x < 8 {
            [200, 60, 40, 128]
        } else {
            [0, 255, 0, 0]
        }
    });
    let png = raster.encode_png();
    for profile in [cms::SRGB, cms::PROPHOTO_RGB] {
        let settings = cms::ColorSettings { rgb: profile.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let mut s = session();
            s.execute("edit.assignProfile", &json!({"rgb": profile})).unwrap();
            s.execute("file.place", &json!({"name": "tiles.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
            assert_eq!(cms::active_settings().rgb, profile);
            let st = s.doc().unwrap();
            let vectorcraft_doc::NodeKind::Image(image) = &st.doc.node(st.selection.objects[0]).unwrap().kind else {
                panic!("expected a placed image")
            };
            let source = &st.doc.images[&image.key];
            let (_, icc, _) = source.grid_samples_with_profile(1, 1).unwrap();
            assert!(icc.is_none(), "the fixture is untagged");
            let decoded = vectorcraft_trace::Raster::decode(&source.bytes).unwrap();
            assert_eq!(decoded.pixel(0, 0), [200, 60, 40, 255]);
            assert_eq!(decoded.pixel(4, 0), [200, 60, 40, 128]);
            assert_eq!(decoded.pixel(8, 0)[3], 0);
            if profile == cms::PROPHOTO_RGB {
                let misread = Color::rgb(want[0], want[1], want[2]).to_rgb();
                assert!(misread.iter().zip(want).any(|(a, b)| (a - b).abs() > 5.0 / 255.0), "{misread:?}");
            }
            let result = s.execute("object.createObjectMosaic", &json!({"columns": 3, "rows": 1, "gray": gray})).unwrap();
            assert_eq!(result["tiles"], json!(2));
            let st = s.doc().unwrap();
            let group = st.doc.node(NodeId(result["id"].as_u64().unwrap())).unwrap();
            let tiles = group.children().unwrap();
            assert_eq!(tiles.len(), 2);
            for (tile, alpha) in tiles.iter().zip([1.0, 128.0 / 255.0]) {
                assert!((tile.opacity - alpha).abs() < 1e-6);
                let Paint::Solid { color, .. } = tile.appearance.fill_paint() else { panic!("expected a solid tile") };
                assert!(matches!(color, Color::Rgb { .. }));
                let shown = color.to_rgb();
                assert!(shown.iter().zip(want).all(|(a, b)| (a - b).abs() <= 2.0 / 255.0), "{profile}, gray={gray}: {shown:?} vs {want:?}");
            }
        });
    }
}

// Shared synthetic tagged image fixture for the image-to-vector color guards.
pub(crate) const TAGGED_INK: [u8; 3] = [140, 75, 60];

pub(crate) fn prophoto_png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    use image::ImageEncoder as _;
    use vectorcraft_color::cms;

    let pixels = image::RgbaImage::from_fn(width, height, |x, y| image::Rgba(pixel(x, y)));
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder.set_icc_profile(cms::icc_bytes(cms::PROPHOTO_RGB).unwrap().to_vec()).unwrap();
    image::DynamicImage::ImageRgba8(pixels).write_with_encoder(encoder).unwrap();
    png
}

pub(crate) fn tagged_working_display(blob: &vectorcraft_doc::ImageBlob) -> [f32; 3] {
    use vectorcraft_color::cms::{self, IccProfile, Intent, ProfileKind};

    let (_, bytes, kind) = blob.grid_samples_with_profile(1, 1).unwrap();
    assert_eq!(kind, ProfileKind::Rgb);
    let bytes = bytes.expect("placement retained the ICC profile");
    assert_eq!(bytes[..], cms::icc_bytes(cms::PROPHOTO_RGB).unwrap()[..]);
    assert!(vectorcraft_doc::cmyk::valid_icc(&bytes, *b"RGB "));
    let source = IccProfile::from_bytes(None, &bytes).unwrap();
    assert_eq!(cms::active().uses_rgb_icc(&source), cms::active_settings().rgb == cms::PROPHOTO_RGB);
    let native = TAGGED_INK.map(|v| f32::from(v) / 255.0);
    let shown = source.to_srgb_into(&native, Intent::RelativeColorimetric).unwrap();
    assert!(shown.iter().zip(native).any(|(a, b)| (a - b).abs() > 5.0 / 255.0));
    shown
}

pub(crate) fn assert_tagged_ink(color: vectorcraft_color::Color, expected: [f32; 3]) {
    use vectorcraft_color::Color;

    let shown = color.to_rgb();
    assert!(shown.iter().zip(expected).all(|(a, b)| (a - b).abs() <= 2.0 / 255.0), "{shown:?} vs {expected:?}");
    let Color::Rgb { r, g, b } = color else { panic!("expected working RGB") };
    if vectorcraft_color::cms::active_settings().rgb == vectorcraft_color::cms::PROPHOTO_RGB {
        let native = TAGGED_INK.map(|v| f32::from(v) / 255.0);
        assert!([r, g, b].iter().zip(native).all(|(a, b)| (a - b).abs() <= 1.0 / 25_500.0), "working RGB: {color:?} vs {native:?}");
    }
}

#[test]
fn object_mosaic_preserves_tagged_working_rgb() {
    mosaic_tagged_rgb(vectorcraft_color::cms::PROPHOTO_RGB);
}

#[test]
fn object_mosaic_uses_displayed_colors_of_other_rgb_profiles() {
    mosaic_tagged_rgb(vectorcraft_color::cms::SRGB);
    mosaic_tagged_rgb(vectorcraft_color::cms::DISPLAY_P3);
}

#[test]
fn object_mosaic_uses_displayed_colors_of_a_linear_gray_profile() {
    use image::ImageEncoder as _;
    use vectorcraft_color::{Paint, cms};

    let mut profile = cms::icc_bytes(cms::GRAY).unwrap().to_vec();
    let be = |bytes: &[u8], at| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let entry = (0..be(&profile, 128)).map(|i| 132 + i * 12).find(|&i| &profile[i..i + 4] == b"kTRC").unwrap();
    let start = be(&profile, entry + 4);
    assert!(be(&profile, entry + 8) >= 14);
    // A one-entry curve tag holds its gamma in unsigned 8.8 fixed point: 1.0 here.
    profile[entry + 8..entry + 12].copy_from_slice(&14u32.to_be_bytes());
    profile[start..start + 14].copy_from_slice(b"curv\0\0\0\0\0\0\0\x01\x01\0");
    let source = vectorcraft_doc::source_icc::source_profile(Some(&profile), false).expect("non-sRGB gray");
    let shown = source.to_srgb_into(&[128.0 / 255.0], cms::Intent::RelativeColorimetric).unwrap();
    let gray = shown.iter().sum::<f32>() / 3.0;
    assert!(gray > 0.65);
    let pixels = image::ImageBuffer::from_pixel(4, 4, image::LumaA([128u8, 128]));
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder.set_icc_profile(profile).unwrap();
    image::DynamicImage::ImageLumaA8(pixels).write_with_encoder(encoder).unwrap();

    let settings = cms::ColorSettings { rgb: cms::SRGB.into(), ..Default::default() };
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
        let mut s = session();
        s.execute("edit.assignProfile", &json!({"rgb": cms::SRGB})).unwrap();
        s.execute("file.place", &json!({"name": "gray.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
        let result = s.execute("object.createObjectMosaic", &json!({"columns": 1, "rows": 1})).unwrap();
        let group = s.doc().unwrap().doc.node(NodeId(result["id"].as_u64().unwrap())).unwrap();
        let tile = &group.children().unwrap()[0];
        assert!((tile.opacity - 128.0 / 255.0).abs() < 1e-6);
        let Paint::Solid { color, .. } = tile.appearance.fill_paint() else { panic!("a solid tile") };
        for component in color.to_rgb() {
            assert!((component - gray).abs() <= 2.0 / 255.0, "{color:?} vs {gray}");
        }
    });
}

fn mosaic_tagged_rgb(working: &str) {
    use vectorcraft_color::{Paint, cms};
    if !in_own_process("tests::object_mosaic_preserves_tagged_working_rgb") {
        return;
    }
    let [r, g, b] = TAGGED_INK;
    let png = prophoto_png(12, 4, |x, _| {
        if x < 4 {
            [r, g, b, 255]
        } else if x < 8 {
            [r, g, b, 128]
        } else {
            [0, 255, 0, 0]
        }
    });
    let settings = cms::ColorSettings { rgb: working.into(), ..Default::default() };
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
        let mut s = session();
        s.execute("edit.assignProfile", &json!({"rgb": working})).unwrap();
        s.execute("file.place", &json!({"name": "tagged.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
        let st = s.doc().unwrap();
        let id = st.selection.objects[0];
        let vectorcraft_doc::NodeKind::Image(image) = &st.doc.node(id).unwrap().kind else { panic!("expected a placed image") };
        let expected = tagged_working_display(&st.doc.images[&image.key]);
        let undo = st.history.undo.len();
        let result = s.execute("object.createObjectMosaic", &json!({"columns": 3, "rows": 1})).unwrap();
        assert_eq!(result["tiles"], json!(2));
        let st = s.doc().unwrap();
        assert_eq!(st.history.undo.len(), undo + 1);
        let group = st.doc.node(NodeId(result["id"].as_u64().unwrap())).unwrap();
        let tiles = group.children().unwrap();
        assert_eq!(tiles.len(), 2);
        for (tile, alpha) in tiles.iter().zip([1.0, 128.0 / 255.0]) {
            assert!((tile.opacity - alpha).abs() < 1e-6);
            let Paint::Solid { color, .. } = tile.appearance.fill_paint() else { panic!("expected a solid tile") };
            assert_tagged_ink(color, expected);
        }
    });
}

#[test]
fn object_mosaic_preserves_display_rgb_in_working_space() {
    if !in_own_process("tests::object_mosaic_preserves_display_rgb_in_working_space") {
        return;
    }
    mosaic_preserves_display_samples(false);
}

#[test]
fn object_mosaic_preserves_display_gray_in_working_space() {
    if !in_own_process("tests::object_mosaic_preserves_display_gray_in_working_space") {
        return;
    }
    mosaic_preserves_display_samples(true);
}

#[test]
fn object_mosaic_tiles_follow_the_image_colours() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [a.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [a.0]})).unwrap();
    let b = rect(&mut s, 50.0, 0.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [b.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [b.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    let r = s.execute("object.createObjectMosaic", &json!({"columns": 2, "rows": 1, "spacingX": 4, "deleteRaster": true})).unwrap();
    assert_eq!(r["tiles"], json!(2));
    let st = s.doc().unwrap();
    let g = st.doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap();
    let tiles = g.children().unwrap();
    let fill = |n: &vectorcraft_doc::Node| n.appearance.fill_paint();
    assert_eq!(fill(&tiles[0]), vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
    assert_eq!(fill(&tiles[1]), vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)));
    // 4 pt spacing: each 50 pt tile shrinks to 46 pt; the image is gone.
    assert!((tiles[0].geometric_bounds().unwrap().width() - 46.0).abs() < 1e-6);
    assert!(!st.doc.layers[0].children().unwrap().iter().any(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_))));
}

/// On an image changed by Perspective Distort, each tile is its cell placed between the image's corners: its four
/// anchors are the cell's corners mapped as the image's pixels are, in one undo step. A new size resizes the warped
/// tiles as it resizes the image's bounds, and spacing is measured at the mean length of the image's sides.
#[test]
fn object_mosaic_tiles_of_a_distorted_image_follow_its_corners() {
    use craft_geom::Point;
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [a.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [a.0]})).unwrap();
    let b = rect(&mut s, 50.0, 0.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [b.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [b.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    s.execute("object.distort", &json!({"corners": [[20, 0], [80, 0], [100, 50], [0, 50]]})).unwrap();
    let image = s.doc().unwrap().selection.objects.clone();
    let node = s.doc().unwrap().doc.node(image[0]).unwrap().clone();
    assert!(node.is_distorted_image());
    let vectorcraft_doc::NodeKind::Image(im) = &node.kind else { panic!("not an image") };
    let (w, h) = (f64::from(im.width), f64::from(im.height));
    let map = node.image_map().unwrap();
    let at = |x: f64, y: f64| map.apply(Point::new(x, y)).unwrap();
    let anchors = |n: &vectorcraft_doc::Node| n.path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect::<Vec<_>>();
    let near = |got: &[Point], want: &[Point]| got.len() == want.len() && got.iter().zip(want).all(|(g, w)| g.distance(*w) < 1e-6);
    let tiles_of = |s: &Session, r: &serde_json::Value| {
        s.doc().unwrap().doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap().children().unwrap().iter().map(|t| (**t).clone()).collect::<Vec<_>>()
    };
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("object.createObjectMosaic", &json!({"columns": 2, "rows": 2})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let tiles = tiles_of(&s, &r);
    assert_eq!(tiles.len(), 4);
    for (i, t) in tiles.iter().enumerate() {
        let (x0, y0) = ((i % 2) as f64 * w / 2.0, (i / 2) as f64 * h / 2.0);
        let want = [at(x0, y0), at(x0 + w / 2.0, y0), at(x0 + w / 2.0, y0 + h / 2.0), at(x0, y0 + h / 2.0)];
        assert!(near(&anchors(t), &want), "tile {i}: {:?} against {want:?}", anchors(t));
    }
    // The first tile starts at the image's top left corner and its right side halves the top edge; the row line is
    // nearer the narrow top, as the perspective puts the image's middle row there.
    assert!(anchors(&tiles[0])[0].distance(Point::new(20.0, 0.0)) < 1e-6, "{:?}", anchors(&tiles[0]));
    assert!((anchors(&tiles[0])[1].x - 50.0).abs() < 1e-6, "{:?}", anchors(&tiles[0]));
    assert!(anchors(&tiles[0])[2].y < 24.0, "{:?}", anchors(&tiles[0]));
    let fill = |n: &vectorcraft_doc::Node| n.appearance.fill_paint();
    assert_eq!(fill(&tiles[0]), vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
    assert_eq!(fill(&tiles[1]), vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)));
    // Twice the width: the warped tiles stretch from the left of the image's bounds.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({ "ids": image })).unwrap();
    let r = s.execute("object.createObjectMosaic", &json!({"columns": 2, "rows": 2, "width": 200, "percentages": true})).unwrap();
    let tiles = tiles_of(&s, &r);
    let stretched = |p: Point| Point::new(p.x * 2.0, p.y);
    assert!(near(&anchors(&tiles[3]), &[at(w / 2.0, h / 2.0), at(w, h / 2.0), at(w, h), at(w / 2.0, h)].map(stretched)), "{:?}", anchors(&tiles[3]));
    // 8 pt between columns: the image's top and bottom sides are 60 and 100 pt long, so a pixel is 80 / w pt across
    // and the gap is w / 10 pixels, half of it on each side of a tile.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({ "ids": image })).unwrap();
    let r = s.execute("object.createObjectMosaic", &json!({"columns": 2, "rows": 1, "spacingX": 8})).unwrap();
    let tiles = tiles_of(&s, &r);
    let g = w / 20.0;
    assert!(near(&anchors(&tiles[0]), &[at(g, 0.0), at(w / 2.0 - g, 0.0), at(w / 2.0 - g, h), at(g, h)]), "{:?}", anchors(&tiles[0]));
}

/// Columns and rows that are not whole numbers (a fraction, a negative number, a string or another value) are an
/// error naming the key, and no mosaic is made; 2.0 columns are two columns.
#[test]
fn object_mosaic_refuses_columns_and_rows_that_are_not_whole_numbers() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = undo(&s);
    for (p, msg) in [
        (json!({"columns": 2.5}), "`columns` must be a whole number"),
        (json!({"rows": -1}), "`rows` must be a whole number"),
        (json!({"columns": "4"}), "`columns` must be a number, not \"4\""),
        (json!({"rows": true}), "`rows` must be a number, not true"),
    ] {
        let r = s.execute("object.createObjectMosaic", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg: m, .. }) if m == msg), "{p}: {r:?}");
        assert_eq!(undo(&s), before, "{p}");
    }
    let r = s.execute("object.createObjectMosaic", &json!({"columns": 2.0, "rows": 1.0})).unwrap();
    assert_eq!(r["tiles"], json!(2));
}

/// A new width or height, or a spacing, given as text or as another value that is not a number is an error naming the
/// key, and no mosaic is made.
#[test]
fn object_mosaic_refuses_a_size_or_spacing_given_as_text() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = undo(&s);
    for (p, msg) in [
        (json!({"width": "200"}), "`width` must be a number, not \"200\""),
        (json!({"columns": 2, "height": "50 pt"}), "`height` must be a number, not \"50 pt\""),
        (json!({"spacingX": "4"}), "`spacingX` must be a number, not \"4\""),
        (json!({"spacingY": [4]}), "`spacingY` must be a number, not [4]"),
        (json!({"spacingX": null}), "`spacingX` must be a number, not null"),
    ] {
        let r = s.execute("object.createObjectMosaic", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg: m, .. }) if m == msg), "{p}: {r:?}");
        assert_eq!(undo(&s), before, "{p}");
    }
    let r = s.execute("object.createObjectMosaic", &json!({"columns": 2, "rows": 1, "width": 200})).unwrap();
    assert_eq!(r["tiles"], json!(2));
}

/// Gray or Delete Raster given as text or as another value that is not true or false is an error naming the key. No
/// mosaic is made and the image stays; so is a null. True still works.
#[test]
fn object_mosaic_refuses_a_boolean_given_as_text() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let images = |s: &Session| {
        s.doc().unwrap().doc.layers[0].children().unwrap().iter().filter(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_))).count()
    };
    let before = (undo(&s), images(&s));
    for (p, msg) in [
        (json!({"gray": "true"}), "`gray` must be true or false"),
        (json!({"columns": 2, "gray": 1}), "`gray` must be true or false"),
        (json!({"deleteRaster": "false"}), "`deleteRaster` must be true or false"),
        (json!({"deleteRaster": [true]}), "`deleteRaster` must be true or false"),
        (json!({"deleteRaster": null}), "`deleteRaster` must be true or false"),
    ] {
        let r = s.execute("object.createObjectMosaic", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg: m, .. }) if m == msg), "{p}: {r:?}");
        assert_eq!((undo(&s), images(&s)), before, "{p}");
    }
    let r = s.execute("object.createObjectMosaic", &json!({"columns": 2, "rows": 1, "gray": true})).unwrap();
    assert_eq!((r["tiles"].clone(), images(&s)), (json!(2), 1));
}

/// The size of the mosaic a call makes from the 100 × 50 pt image selected in `s`, with its column and row counts.
fn mosaic_size(s: &mut Session, p: serde_json::Value) -> (f64, f64, serde_json::Value, serde_json::Value) {
    let image = s.doc().unwrap().selection.objects.clone();
    let r = s.execute("object.createObjectMosaic", &p).unwrap();
    let b = s.doc().unwrap().doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap().geometric_bounds().unwrap();
    s.execute("select.set", &json!({ "ids": image })).unwrap();
    ((b.width() * 1e6).round() / 1e6, (b.height() * 1e6).round() / 1e6, r["columns"].clone(), r["rows"].clone())
}

/// Resize Using Percentages reads the new width and height as percentages of the image's size; Constrain Ratio keeps
/// the image's proportions, the named side leading; Use Ratio makes the tiles square from the count on the
/// constrained side (columns by default), and the call answers the counts it used.
#[test]
fn object_mosaic_resizes_by_percentages_constrains_the_ratio_and_squares_the_tiles() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    assert_eq!(mosaic_size(&mut s, json!({"columns": 2, "rows": 1})), (100.0, 50.0, json!(2), json!(1)));
    assert_eq!(mosaic_size(&mut s, json!({"width": 50, "height": 200, "percentages": true})), (50.0, 100.0, json!(10), json!(10)));
    // A side left out is 100% of the image's.
    assert_eq!(mosaic_size(&mut s, json!({"width": 150, "percentages": true})).0, 150.0);
    assert_eq!(mosaic_size(&mut s, json!({"width": 200, "height": 10, "constrain": "width"})), (200.0, 100.0, json!(10), json!(10)));
    assert_eq!(mosaic_size(&mut s, json!({"width": 10, "height": 25, "constrain": "height"})), (50.0, 25.0, json!(10), json!(10)));
    assert_eq!(mosaic_size(&mut s, json!({"width": 50, "constrain": "width", "percentages": true})), (50.0, 25.0, json!(10), json!(10)));
    // Square tiles: 10 columns of 10 pt over 50 pt are 5 rows; 4 rows of 12.5 pt over 100 pt are 8 columns.
    assert_eq!(mosaic_size(&mut s, json!({"columns": 10, "rows": 3, "useRatio": true})), (100.0, 50.0, json!(10), json!(5)));
    assert_eq!(mosaic_size(&mut s, json!({"columns": 3, "rows": 4, "useRatio": true, "constrain": "height"})), (100.0, 50.0, json!(8), json!(4)));
    // A side named for Use Ratio is kept without Constrain Ratio: the size stays as given.
    assert_eq!(mosaic_size(&mut s, json!({"rows": 4, "height": 100, "useRatio": "height"})), (100.0, 100.0, json!(4), json!(4)));
    // On a new size: 30 columns over 300 × 50 pt are 5 rows.
    assert_eq!(mosaic_size(&mut s, json!({"columns": 30, "width": 300, "useRatio": true})), (300.0, 50.0, json!(30), json!(5)));
    // The count is kept within 1..1000.
    assert_eq!(mosaic_size(&mut s, json!({"columns": 1, "width": 1, "height": 5000, "useRatio": true})).3, json!(1000));
    assert_eq!(mosaic_size(&mut s, json!({"columns": 1, "width": 5000, "height": 1, "useRatio": true})).3, json!(1));
    // A size under 0.1 pt grows in proportion while Constrain Ratio keeps it.
    let (w, h, ..) = mosaic_size(&mut s, json!({"width": 0.1, "constrain": "width"}));
    assert!((w - 0.2).abs() < 1e-6 && (h - 0.1).abs() < 1e-6, "{w} × {h}");
    // A side Constrain Ratio works out above 1,000,000 pt shrinks to it, in proportion: a height of
    // 1,000,000 pt over the 100 × 50 pt image would need a width of 2,000,000 pt.
    assert_eq!(mosaic_size(&mut s, json!({"height": 1e6, "constrain": "height"})), (1e6, 5e5, json!(10), json!(10)));
    // An image 20,000,000 times wider than it is tall has no such size: the call is refused.
    s.execute("object.scale", &json!({"sx": 1, "sy": 1e-7})).unwrap();
    let r = s.execute("object.createObjectMosaic", &json!({"width": 1e6, "constrain": "width"}));
    let msg = "the image's proportions leave no size with both sides between 0.1 and 1000000 pt";
    assert!(matches!(&r, Err(EngineError::BadParams { msg: m, .. }) if m == msg), "{r:?}");
}

/// Use Ratio squares the tiles as drawn: with 4 pt between columns, 10 columns of 10 pt cells draw 6 pt wide, so the
/// rows are 6 pt plus their own 4 pt apart (5 rows down 50 pt); on an image turned 90°, the tiles are measured along
/// its own axes.
#[test]
fn object_mosaic_use_ratio_takes_spacing_and_turned_images_into_account() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    let image = s.doc().unwrap().selection.objects.clone();
    let counts = |s: &Session, p: serde_json::Value| crate::cmd::mosaic_counts(s, &p).unwrap();
    assert_eq!(counts(&s, json!({"columns": 10, "useRatio": true, "spacingX": 4, "spacingY": 4})), (10, 5));
    assert_eq!(counts(&s, json!({"columns": 10, "useRatio": true, "spacingX": 4})), (10, 8));
    assert_eq!(counts(&s, json!({"columns": 10, "rows": 7})), (10, 7), "without Use Ratio the counts are kept");
    let r = s.execute("object.createObjectMosaic", &json!({"columns": 10, "useRatio": true, "spacingX": 4})).unwrap();
    let g = s.doc().unwrap().doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap().clone();
    let t = g.children().unwrap()[0].geometric_bounds().unwrap();
    assert!((t.width() - 6.0).abs() < 1e-6 && (t.height() - 6.25).abs() < 1e-6, "{t:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({ "ids": image })).unwrap();
    // Turned 90°, the image's 100 pt side runs down the page; 10 columns along it are still 5 rows across its 50.
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    assert_eq!(counts(&s, json!({"columns": 10, "useRatio": true})), (10, 5));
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

/// A Constrain Ratio side that is not "width" or "height", a new size of 0 or less, and Use Ratio or Resize Using
/// Percentages given as text are errors naming the key; no mosaic is made.
#[test]
fn object_mosaic_refuses_a_bad_ratio_side_size_or_switch() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = undo(&s);
    for (p, msg) in [
        (json!({"constrain": "both"}), "`constrain` must be one of \"width\", \"height\" or null"),
        (json!({"constrain": 1}), "`constrain` must be one of \"width\", \"height\" or null"),
        (json!({"width": 0}), "`width` must be between 0.1 and 1000000 (got 0)"),
        (json!({"height": -5, "percentages": true}), "`height` must be between 0.1 and 1000000 (got -5)"),
        (json!({"width": 2e6, "percentages": true}), "`width` must be between 0.1 and 1000000 (got 2000000)"),
        // A side Constrain Ratio works out is not used, but a size given for it is still checked.
        (json!({"width": 200, "height": 0, "constrain": "width"}), "`height` must be between 0.1 and 1000000 (got 0)"),
        (json!({"useRatio": "true"}), "`useRatio` must be one of \"width\", \"height\", true, false or null"),
        (json!({"useRatio": 1}), "`useRatio` must be one of \"width\", \"height\", true, false or null"),
        (json!({"percentages": 1}), "`percentages` must be true or false"),
        (json!({"percentages": null}), "`percentages` must be true or false"),
    ] {
        let r = s.execute("object.createObjectMosaic", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg: m, .. }) if m == msg), "{p}: {r:?}");
        assert_eq!(undo(&s), before, "{p}");
    }
    let r = s.execute("object.createObjectMosaic", &json!({"constrain": null, "useRatio": null})).unwrap();
    assert_eq!(r["tiles"], json!(100));
}

#[test]
fn snap_to_pixel_rounds_drawing_and_moves() {
    let mut s = session();
    let v = ViewInfo { snap_to_pixel: true, smart_guides: false, ..Default::default() };
    s.select_tool("rectangle", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 10.3, 10.6), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 60.4, 40.2), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 60.4, 40.2), v).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert_eq!((b.x0, b.y0, b.x1, b.y1), (10.0, 11.0, 60.0, 40.0));
    s.select_tool("selection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 30.0, 30.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 37.3, 34.8), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 37.3, 34.8), v).unwrap();
    let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert_eq!((b.x0, b.y0), (17.0, 16.0));
}

/// Pixel Snapping Options (`view.snapToPixel.options`): with While Drawing off a rectangle drawn
/// with Snap to Pixel on keeps its fractional corners while a move still lands on whole pixels, and
/// with While Moving off a move keeps its fractional offset while drawing snaps again.
#[test]
fn pixel_snapping_options_choose_the_edits_snap_to_pixel_rounds() {
    let mut s = session();
    let v = ViewInfo { snap_to_pixel: true, smart_guides: false, snap_to_point: false, ..Default::default() };
    let drag = |s: &mut Session, tool: &str, from: (f64, f64), to: (f64, f64)| {
        s.select_tool(tool, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, from.0, from.1), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, to.0, to.1), v).unwrap();
    };
    let bounds = |s: &Session, id| {
        let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        (b.x0, b.y0, b.x1, b.y1)
    };
    s.execute("view.snapToPixel.options", &json!({"drawing": false})).unwrap();
    drag(&mut s, "rectangle", (10.25, 10.5), (60.5, 40.25));
    let id = s.doc().unwrap().selection.objects[0];
    assert_eq!(bounds(&s, id), (10.25, 10.5, 60.5, 40.25), "drawing does not snap");
    drag(&mut s, "selection", (30.0, 30.0), (37.5, 34.75));
    assert_eq!(bounds(&s, id).0, 18.0, "moving still snaps the left edge");
    assert_eq!(bounds(&s, id).1, 15.0, "moving still snaps the top edge");
    s.execute("view.snapToPixel.options", &json!({"drawing": true, "moving": false})).unwrap();
    drag(&mut s, "selection", (40.0, 30.0), (45.25, 33.5));
    assert_eq!((bounds(&s, id).0, bounds(&s, id).1), (23.25, 18.5), "moving does not snap");
    drag(&mut s, "rectangle", (100.25, 100.5), (140.5, 130.75));
    let drawn = s.doc().unwrap().selection.objects[0];
    assert_eq!(bounds(&s, drawn), (100.0, 101.0, 141.0, 131.0), "drawing snaps again");
}

#[test]
fn shaper_turns_rough_strokes_into_live_shapes_and_scribbles_punch_fills() {
    let mut s = session();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("shaper", v).unwrap();
    let stroke = |s: &mut Session, pts: &[(f64, f64)]| {
        s.pointer(&PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1), v).unwrap();
        for p in &pts[1..] {
            s.pointer(&PointerEvent::new(PointerKind::Drag, p.0, p.1), v).unwrap();
        }
        let l = pts[pts.len() - 1];
        s.pointer(&PointerEvent::new(PointerKind::Up, l.0, l.1), v).unwrap();
    };
    // A rough rectangle.
    let mut rect = vec![];
    for (a, b) in
        [((100.0, 100.0), (300.0, 102.0)), ((300.0, 102.0), (298.0, 200.0)), ((298.0, 200.0), (101.0, 199.0)), ((101.0, 199.0), (103.0, 104.0))]
    {
        for i in 0..20 {
            let t = i as f64 / 20.0;
            rect.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
        }
    }
    stroke(&mut s, &rect);
    let id = s.doc().unwrap().selection.objects[0];
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert!(matches!(n.live_shape(), Some(vectorcraft_doc::LiveShape::Rectangle { .. })), "{:?}", n.kind_label());
    // A zig-zag inside it clears its fill while retaining the editable original and stroke.
    let zig: Vec<(f64, f64)> = (0..30).map(|i| (150.0 + (i % 2) as f64 * 80.0, 120.0 + i as f64 * 2.0)).collect();
    stroke(&mut s, &zig);
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap(), &n);
    let group = s.doc().unwrap().doc.node(s.doc().unwrap().selection.objects[0]).unwrap();
    assert!(group.extras().shaper.is_some());
    assert!(group.children().unwrap().iter().skip(1).all(|n| n.appearance.fill_paint().is_none()));
    assert!(group.children().unwrap().iter().skip(1).any(|n| !n.appearance.stroke_paint().is_none()));
}

#[test]
fn shaper_square_started_mid_edge_closes_on_pointer_release_and_undoes_once() {
    let mut s = session();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("shaper", v).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    for (kind, x, y) in [
        (PointerKind::Down, 150.0, 100.0),
        (PointerKind::Drag, 200.0, 105.0),
        (PointerKind::Drag, 194.0, 200.0),
        (PointerKind::Drag, 110.0, 191.0),
        (PointerKind::Drag, 100.0, 100.0),
        (PointerKind::Up, 150.0, 100.0),
    ] {
        s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
    }
    let id = *s.doc().unwrap().selection.objects.first().expect("recognized square");
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().live_shape(), Some(vectorcraft_doc::LiveShape::Rectangle { .. })));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).is_none());
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).is_some());
}

#[test]
fn shaper_creates_upright_or_inverted_live_triangles_with_one_undo_step() {
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    for direction in [0.0_f64, 180.0] {
        let mut s = session();
        s.select_tool("shaper", v).unwrap();
        let undo = s.doc().unwrap().history.undo.len();
        let corners: Vec<Point> = (0..3)
            .map(|i| {
                let angle = (direction + 7.0 - 90.0).to_radians() + std::f64::consts::TAU * i as f64 / 3.0;
                Point::new(200.0 + 70.0 * angle.cos(), 200.0 + 70.0 * angle.sin())
            })
            .collect();
        let mut pts = vec![];
        for i in 0..3 {
            for j in 0..20 {
                pts.push(corners[i] + (corners[(i + 1) % 3] - corners[i]) * (j as f64 / 20.0));
            }
        }
        // Begin midway along an edge; the release closes the final segment.
        pts.rotate_left(7);
        s.pointer(&PointerEvent::new(PointerKind::Down, pts[0].x, pts[0].y), v).unwrap();
        for p in &pts[1..] {
            s.pointer(&PointerEvent::new(PointerKind::Drag, p.x, p.y), v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, pts[0].x, pts[0].y), v).unwrap();
        let id = *s.doc().unwrap().selection.objects.first().expect("recognized triangle");
        let node = s.doc().unwrap().doc.node(id).unwrap().clone();
        let Some(vectorcraft_doc::LiveShape::Polygon { sides: 3, xf, .. }) = node.live_shape() else {
            panic!("expected live triangle, got {:?}", node.kind_label());
        };
        let [a, b, c, d, _, _] = xf.as_coeffs();
        let (sin, cos) = direction.to_radians().sin_cos();
        for (actual, expected) in [(a, cos), (b, sin), (c, -sin), (d, cos)] {
            assert!((actual - expected).abs() < 1e-12, "direction {direction}, transform {xf:?}");
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(id).is_none());
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap(), &node);
    }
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

/// New layers and sublayers share one "Layer N" numbering, whatever art the document holds, and
/// never repeat a name.
#[test]
fn new_layers_and_sublayers_are_numbered_together() {
    let name = |s: &Session, id: &Value| s.doc().unwrap().doc.node(NodeId(id["id"].as_u64().unwrap())).unwrap().display_name().to_string();
    let mut s = session();
    let sub = s.execute("layer.newSublayer", &json!({})).unwrap();
    assert_eq!(name(&s, &sub), "Layer 2", "not its parent's name");
    for x in [0.0, 60.0, 120.0, 180.0, 240.0] {
        rect(&mut s, x, 0.0, 50.0, 50.0);
    }
    let layer = s.execute("layer.new", &json!({})).unwrap();
    assert_eq!(name(&s, &layer), "Layer 3", "after the sublayer, not a repeat of it");
    let sub = s.execute("layer.newSublayer", &json!({})).unwrap();
    assert_eq!(name(&s, &sub), "Layer 4", "the art doesn't count");
}

/// #785: objects given are used as given (a value that isn't an object id fails, never the
/// selection instead), and `text.setRangeStyle` works on the selected type object without `id`.
#[test]
fn given_targets_are_used_as_given_and_range_style_takes_the_selected_type() {
    let mut s = session();
    let first = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "first", "size": 30})).unwrap()["id"].clone();
    s.execute("text.create", &json!({"x": 10, "y": 140, "text": "second", "size": 30})).unwrap();
    for bad in [
        json!({"id": "$1.id", "size": 60}),
        json!({"id": 2.5, "size": 60}),
        json!({"ids": [first.clone(), "$1.id"], "size": 60}),
        json!({"ids": 3, "size": 60}),
    ] {
        assert!(s.execute("text.setStyle", &bad).is_err(), "{bad}");
    }
    // Another kind of id (an effect's) is still not an object id.
    let sel = s.doc().unwrap().selection.objects.clone();
    assert!(s.execute("effect.apply", &json!({"id": "stylize.dropShadow"})).is_ok());
    assert_eq!(s.doc().unwrap().selection.objects, sel);
    // The selected type object (the second) is styled when no id is given.
    let r = s.execute("text.setRangeStyle", &json!({"start": 0, "end": 3, "style": "Bold"})).unwrap();
    assert_ne!(r["id"], first);
    s.execute("select.all", &json!({})).unwrap();
    assert!(s.execute("text.setRangeStyle", &json!({"start": 0, "end": 3, "size": 40})).is_err(), "two type objects: which one?");
    assert!(s.execute("text.setRangeStyle", &json!({"id": "two", "size": 40})).is_err());
}

/// #785: commands whose `ids` or `id` the shared check doesn't read (it reads `id` where it stands
/// for `ids` of one) refuse one that isn't an object id. They don't act on the selection, the
/// current layer or a new object instead, and the document, the selection, the undo history,
/// isolation mode and the shown opacity mask stay as they are.
#[test]
fn malformed_ids_are_refused_by_commands_that_default_to_the_selection() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 80.0, 60.0);
    let b = rect(&mut s, 140.0, 120.0, 80.0, 60.0);
    let graph = s.execute("graph.create", &json!({"type": "column", "x": 400, "y": 300, "width": 120, "height": 80, "rows": [[1, 2]]})).unwrap();
    let text = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "type", "size": 30})).unwrap()["id"].clone();
    let ids = [json!([a.0, "x"]), json!(3)];
    let id = [json!("2"), json!("$1.id"), json!(2.5), json!("abc"), json!(true), json!({})];
    let commands = [
        ("object.blend.make", json!({}), "ids", &ids[..], json!([a.0, b.0])),
        ("object.envelope.makeWithWarp", json!({}), "ids", &ids[..], json!([a.0, b.0])),
        ("graph.setData", json!({"rows": [[3, 4]]}), "id", &id[..], json!([graph["id"]])),
        ("imageTrace.make", json!({}), "id", &id[..], json!([a.0])),
        ("perspective.plane.matchObject", json!({}), "id", &id[..], json!([a.0])),
        ("perspective.editText", json!({}), "id", &id[..], json!([a.0])),
        ("layer.clippingMask.toggle", json!({}), "id", &id[..], json!([a.0, b.0])),
        ("layer.newSublayer", json!({}), "parent", &id[..], json!([a.0])),
        ("object.isolate", json!({}), "id", &id[..], json!([a.0])),
        ("graphicStyle.new", json!({"name": "From a"}), "id", &id[..], json!([a.0])),
        ("charStyle.new", json!({"name": "From type"}), "id", &id[..], json!([text])),
        ("paraStyle.new", json!({"name": "From type"}), "id", &id[..], json!([text])),
        ("charStyle.apply", json!({"name": "[Normal Character Style]"}), "id", &id[..], json!([text])),
        ("type.step", json!({"attribute": "size"}), "id", &id[..], json!([text])),
        ("layer.releaseToLayers", json!({"build": true}), "id", &id[..], json!([a.0])),
        ("layer.locate", json!({}), "id", &id[..], json!([a.0])),
        ("transparency.editOpacityMask", json!({}), "id", &id[..], json!([a.0])),
        ("transparency.viewOpacityMask", json!({}), "id", &id[..], json!([a.0])),
        ("links.info", json!({}), "id", &id[..], json!([a.0])),
        ("links.unembed", json!({}), "id", &id[..], json!([a.0])),
        ("links.goTo", json!({}), "id", &id[..], json!([a.0])),
        ("shaper.release", json!({}), "id", &id[..], json!([a.0])),
        ("shaper.expand", json!({}), "id", &id[..], json!([a.0])),
        ("image.info", json!({}), "id", &id[..], json!([a.0])),
        ("symbol.edit", json!({}), "id", &id[..], json!([a.0])),
        ("object.blend.spine.addAnchor", json!({"x": 120, "y": 110}), "id", &id[..], json!([a.0])),
        ("path.curvature", json!({"points": [[0, 0], [50, 40], [100, 0]]}), "id", &id[..], json!([a.0])),
        ("css.export", json!({"unnamed": true}), "id", &id[..], json!([a.0])),
    ];
    let mut wrong = vec![];
    for (cmd, params, key, values, selected) in commands {
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        for bad in values {
            let mut p = params.clone();
            if let Some(p) = p.as_object_mut() {
                p.insert(key.into(), bad.clone());
            }
            let st = s.doc().unwrap();
            let (doc, selection, undo, modes) = (st.doc.clone(), st.selection.clone(), st.history.undo.len(), (st.isolation, st.mask_view));
            let r = s.execute(cmd, &p);
            let named = |e: &str| e.contains("object id") || e.contains("step reference") || e.contains(&format!("`{key}` must be"));
            let refused = r.as_ref().err().map(|e| e.to_string()).is_some_and(|e| named(&e));
            let st = s.doc().unwrap();
            let same = st.doc == doc && st.selection == selection && st.history.undo.len() == undo && (st.isolation, st.mask_view) == modes;
            if !(refused && same) {
                wrong.push(format!("{cmd} {p}: {r:?}, document unchanged: {same}"));
            }
            if !same {
                let st = s.doc_mut().unwrap();
                (st.doc, st.selection, (st.isolation, st.mask_view)) = (doc, selection, modes);
                st.history.undo.truncate(undo);
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An omitted `id` still means the selection, a null one is refused, and an object id names that
/// object. `effect.apply` with the effect given as `id` (its older key) still applies it to the
/// selection, as one undo step.
#[test]
fn an_omitted_id_still_means_the_selection_and_effect_apply_takes_an_effect_as_id() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 80.0, 60.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    for p in [json!({}), json!({"id": a.0})] {
        assert_eq!(s.execute("layer.locate", &p).unwrap()["id"], a.0, "{p}");
    }
    for p in [json!({"unnamed": true}), json!({"id": a.0, "unnamed": true})] {
        assert_eq!(s.execute("css.export", &p).unwrap()["rules"], 1, "{p}");
    }
    assert!(s.execute("layer.locate", &json!({"id": null})).is_err());
    assert!(s.execute("css.export", &json!({"id": null, "unnamed": true})).is_err());
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("effect.apply", &json!({"id": "stylize.dropShadow"})).unwrap();
    assert_eq!(r["ids"], json!([a.0]));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
}

#[test]
fn malformed_anchor_selection_never_replaces_or_partially_changes_selection() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 30.0, 20.0);
    let b = rect(&mut s, 50.0, 10.0, 30.0, 20.0);
    let expected = s.doc().unwrap().selection.objects.clone();
    let expected_anchors = s.doc().unwrap().selection.anchors.clone();
    for p in [
        json!({"id": a.0, "anchors": [[0, 0], ["bad", 2]]}),
        json!({"id": a.0, "anchors": [[0, 0, 1]]}),
        json!({"id": a.0, "anchors": "not an array"}),
        json!({"id": u64::MAX, "anchors": []}),
        json!({"id": a.0, "anchors": [], "mode": "missing"}),
    ] {
        assert!(s.execute("select.anchors", &p).is_err(), "{p}");
        assert_eq!(s.doc().unwrap().selection.objects, expected);
        assert_eq!(s.doc().unwrap().selection.anchors, expected_anchors);
    }
    for p in [
        json!({"items": [{"id": a.0, "anchors": [[0, 0]]}, {"id": b.0, "anchors": [[0, "bad"]]}]}),
        json!({"items": [{"id": a.0, "anchors": [[0, 0]]}, {"id": "bad", "anchors": [[0, 0]]}]}),
        json!({"items": [{"id": u64::MAX, "anchors": []}]}),
        json!({"items": [{"id": a.0}]}),
    ] {
        assert!(s.execute("select.anchorsMany", &p).is_err(), "{p}");
        assert_eq!(s.doc().unwrap().selection.objects, expected);
        assert_eq!(s.doc().unwrap().selection.anchors, expected_anchors);
    }
    s.execute("select.anchorsMany", &json!({"items": [{"id": a.0, "anchors": [[0, 0]]}]})).unwrap();
    assert!(s.doc().unwrap().selection.contains(a));
    assert!(!s.doc().unwrap().selection.contains(b));
}

/// The selection commands and Curvature edits refuse a mode or op they do not know, and leave the
/// selection, the document and the undo history as they were.
#[test]
fn an_unknown_selection_mode_or_curvature_op_is_refused_without_changes() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 30.0, 20.0);
    let b = rect(&mut s, 50.0, 10.0, 30.0, 20.0);
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let objects = s.doc().unwrap().selection.objects.clone();
    let anchors = s.doc().unwrap().selection.anchors.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let mut wrong = vec![];
    for (cmd, p, says) in [
        ("select.segments", json!({"id": a.0, "segments": [[0, 0]], "mode": "bogus"}), "unknown mode"),
        ("select.anchorsMany", json!({"items": [{"id": a.0, "anchors": [[0, 0]]}], "mode": "bogus"}), "unknown mode"),
        ("select.magicWand", json!({"id": a.0, "mode": "bogus"}), "unknown mode"),
        ("path.curvatureEdit", json!({"id": a.0, "op": "bogus", "anchor": 0, "x": 0, "y": 0}), "unknown op"),
    ] {
        match s.execute(cmd, &p) {
            Err(e) if e.to_string().contains(says) => {}
            other => wrong.push(format!("{cmd}: {other:?}")),
        }
        let st = s.doc().unwrap();
        let changed = st.selection.objects != objects || st.selection.anchors != anchors || st.doc != doc || st.history.undo.len() != undo;
        if changed {
            wrong.push(format!("{cmd} changed the selection, the document or the undo history"));
            s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// #1232: through the session, Direct Selection's corner widgets pick corners across paths. With
/// a corner of `a` picked and `b` selected whole, a Shift-click on a widget of `b` deselects that
/// corner and keeps `b`'s other corners and `a`'s pick; one on a widget of `a` that is not picked
/// adds its corner. A Ctrl/Cmd-click (the Selection tool, lent) leaves the picks as they are.
#[test]
fn corner_widgets_pick_corners_across_paths_through_the_session() {
    let mut s = session();
    let v = ViewInfo::default();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    let all = json!([[0, 0], [0, 1], [0, 2], [0, 3]]);
    let start = json!({"items": [{"id": a.0, "anchors": [[0, 0]]}, {"id": b.0, "anchors": all}]});
    s.select_tool("directSelection", v).unwrap();
    let click = |s: &mut Session, x: f64, y: f64, mods: vectorcraft_tools::Mods| {
        s.execute("select.anchorsMany", &start).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, x, y).with_mods(mods), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, x, y).with_mods(mods), v).unwrap();
        let sel = &s.doc().unwrap().selection;
        assert!(sel.contains(a) && sel.contains(b), "both stay selected");
        (sel.partial(a).cloned(), sel.partial(b).cloned())
    };
    let shift = vectorcraft_tools::Mods { shift: true, ..Default::default() };
    // The top-right widget of b.
    assert_eq!(click(&mut s, 390.0, 110.0, shift), (Some([(0, 0)].into()), Some([(0, 0), (0, 2), (0, 3)].into())));
    // The top-right widget of a, not picked.
    assert_eq!(click(&mut s, 190.0, 110.0, shift), (Some([(0, 0), (0, 1)].into()), None));
    let cmd = vectorcraft_tools::Mods { cmd: true, ..Default::default() };
    assert_eq!(click(&mut s, 190.0, 110.0, cmd), (Some([(0, 0)].into()), None), "a Ctrl/Cmd-click leaves the picks");
}

/// Through the session, with a rounded corner of an octagon still picked, dragging the widget of
/// another corner rounds that corner alone: the picked corner keeps its radius, at the start of
/// the drag and after it.
#[test]
fn dragging_another_corner_keeps_a_rounded_picked_corner() {
    let mut s = session();
    let v = ViewInfo::default();
    let c = Point::new(400.0, 300.0);
    let anchors: Vec<serde_json::Value> = (0..8)
        .map(|k| {
            let a = (22.5 + 45.0 * k as f64).to_radians();
            json!({"x": c.x + 150.0 * a.cos(), "y": c.y + 150.0 * a.sin()})
        })
        .collect();
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors, "closed": true})).unwrap()["id"].as_u64().unwrap());
    s.select_tool("directSelection", v).unwrap();
    let radius = |s: &Session, k: usize| vectorcraft_doc::LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap().radius(k);
    // The center of corner `k`'s widget, and whether it is picked.
    let widget = |s: &Session, k: usize| {
        let st = s.doc().unwrap();
        let w = vectorcraft_tools::corners::CornerWidgets::of(&st.doc, &st.selection, v.zoom, true).unwrap();
        let i = w.corners().iter().position(|&c| c == k).unwrap();
        w.visible_on().nth(i).map(|(_, at, picked)| (at, picked)).unwrap()
    };
    // Presses corner `k`'s widget and drags it 20 pt toward the center in steps, checking corner
    // `keep`'s radius after each step.
    let drag = |s: &mut Session, k: usize, keep: Option<(usize, f64)>| {
        let (at, _) = widget(s, k);
        let dir = (c - at).normalize();
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        for step in [5.0, 10.0, 20.0] {
            let p = at + dir * step;
            s.pointer(&PointerEvent::new(PointerKind::Drag, p.x, p.y), v).unwrap();
            if let Some((other, r)) = keep {
                assert!((radius(s, other) - r).abs() < 1e-9, "corner {other} keeps radius {r} at step {step}, not {}", radius(s, other));
            }
        }
        let p = at + dir * 20.0;
        s.pointer(&PointerEvent::new(PointerKind::Up, p.x, p.y), v).unwrap();
    };
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    drag(&mut s, 0, None);
    let first = radius(&s, 0);
    assert!(first > 0.0, "the first corner rounds");
    // Pick the rounded corner again by its anchors, as the user leaves it selected.
    let picked: Vec<(usize, usize)> =
        vectorcraft_doc::LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap().anchors_of(&[0].into()).into_iter().collect();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": picked, "mode": "set"})).unwrap();
    assert!(widget(&s, 0).1 && !widget(&s, 2).1, "corner 0 picked, corner 2 not");
    drag(&mut s, 2, Some((0, first)));
    assert!(radius(&s, 2) > 0.0, "the dragged corner rounds");
    assert!((radius(&s, 0) - first).abs() < 1e-9, "the picked corner keeps its radius");
}

#[test]
fn path_commands_reject_bad_anchors_before_modifying_geometry() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 50.0, 30.0);
    let original_points: Vec<_> = s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().anchors().map(|(_, _, an)| an.p).collect();
    let history = s.doc().unwrap().history.undo.len();
    let valid = json!({"x": 10, "y": 20});
    for invalid in [
        json!({"x": "bad", "y": 40}),
        json!({"x": 50}),
        json!({"x": 50, "y": 40, "in": [0]}),
        json!({"x": 50, "y": 40, "out": [1, "bad"]}),
        json!({"x": 50, "y": 40, "smooth": "yes"}),
    ] {
        let anchors = json!([valid.clone(), invalid]);
        assert!(s.execute("path.create", &json!({"anchors": anchors})).is_err(), "{anchors}");
        assert!(s.execute("path.setAnchors", &json!({"id": a.0, "subpaths": [{"anchors": anchors}]})).is_err(), "{anchors}");
        let points: Vec<_> = s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().anchors().map(|(_, _, an)| an.p).collect();
        assert_eq!(points, original_points);
        assert_eq!(s.doc().unwrap().history.undo.len(), history);
    }
    assert!(s.execute("path.setAnchors", &json!({"id": a.0, "subpaths": [{"anchors": []}, {"closed": true}]})).is_err());
    assert!(s.execute("path.setAnchors", &json!({"id": a.0, "subpaths": [{"anchors": [valid.clone()], "closed": "yes"}]})).is_err());
    // The Pen's append reads its anchor the same way.
    assert!(s.execute("path.appendAnchor", &json!({"id": a.0, "x": 5, "y": 5, "out": [1]})).is_err());
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
    s.execute("path.setAnchors", &json!({"id": a.0, "subpaths": [{"anchors": [{"x": 0, "y": 0}, {"x": 30, "y": 40}], "closed": false}]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().anchor_count(), 2);
}

/// `path.setAnchors` refuses points past the canvas whether the path is selected, unselected, or
/// selected only by anchors that the new points no longer have.
#[test]
fn set_anchors_refuses_points_past_the_canvas_on_any_path() {
    let far = json!([{"anchors": [{"x": 0, "y": 0}, {"x": 5.0e6, "y": 0}], "closed": false}]);
    for selection in ["none", "whole", "lost anchor"] {
        let mut s = session();
        let a = rect(&mut s, 10.0, 20.0, 50.0, 30.0);
        match selection {
            "none" => s.execute("select.none", &json!({})).unwrap(),
            "lost anchor" => s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 3]], "mode": "set"})).unwrap(),
            _ => Value::Null,
        };
        let points = s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().subpaths.clone();
        let history = s.doc().unwrap().history.undo.len();
        assert!(s.execute("path.setAnchors", &json!({"id": a.0, "subpaths": far})).is_err(), "{selection}");
        assert_eq!(s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().subpaths, points, "{selection}");
        assert_eq!(s.doc().unwrap().history.undo.len(), history, "{selection}");
    }
}

/// #1163: `file.list` lists a folder's files and folders by name, held to the automation read root
/// when one is in force.
#[test]
fn file_list_lists_a_folder_within_the_read_root() {
    let base = std::env::temp_dir().join(format!("vc-file-list-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["in/sub", "outside"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    std::fs::write(base.join("in/b.svg"), "<svg/>").unwrap();
    std::fs::write(base.join("in/a.pdf"), "1234").unwrap();
    let path = |d: &str| base.join(d).to_string_lossy().into_owned();
    let mut s = Session::new();
    let r = s.execute("file.list", &json!({"path": path("in")})).unwrap();
    assert_eq!(
        r["entries"],
        json!([{"name": "a.pdf", "kind": "file", "size": 4}, {"name": "b.svg", "kind": "file", "size": 6}, {"name": "sub", "kind": "folder"}])
    );
    assert_eq!(r["truncated"], false);
    let roots = crate::file_access::AutomationRoots::new(&[&base.join("in")], &[]).unwrap().unwrap();
    crate::file_access::confine(Some(&roots), || {
        assert!(s.execute("file.list", &json!({"path": path("in/sub")})).is_ok());
        assert!(s.execute("file.list", &json!({"path": path("outside")})).is_err(), "outside the read root");
    });
    assert!(s.execute("file.list", &json!({"path": path("in/b.svg")})).is_err(), "not a folder");
    assert!(s.execute("file.list", &json!({})).is_err());
    let _ = std::fs::remove_dir_all(base);
}

/// #1180: with anchor points selected (Direct Selection), Align moves those points, not the whole
/// path: to the points' own bounds, or to the artboard.
#[test]
fn align_moves_selected_anchor_points() {
    let mut s = session();
    let id = NodeId(s.execute("path.create", &json!({"d": "M100 40 L200 60 L150 160 Z"})).unwrap()["id"].as_u64().unwrap());
    let anchors = |s: &Session| -> Vec<(f64, f64)> {
        s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
    };
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("object.align", &json!({"vertical": "top", "to": "selection"})).unwrap();
    assert_eq!(anchors(&s), [(100.0, 40.0), (200.0, 40.0), (150.0, 160.0)]);
    s.execute("object.align", &json!({"horizontal": "center", "to": "artboard"})).unwrap();
    let mid = s.doc().unwrap().doc.artboards[0].rect.center().x;
    assert_eq!(anchors(&s), [(mid, 40.0), (mid, 40.0), (150.0, 160.0)], "the third point stays");
    // A path selected whole still moves as an object.
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.align", &json!({"vertical": "top", "to": "artboard"})).unwrap();
    assert_eq!(anchors(&s)[2].1 - anchors(&s)[0].1, 120.0, "its shape kept");
}

/// #1636: with anchor points selected, the Distribute commands space those points, on one path
/// or across paths, and leave the other points and the paths' objects where they are.
#[test]
fn distribute_spaces_selected_anchor_points() {
    let mut s = session();
    let new = |s: &mut Session, d: &str| NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
    let a = new(&mut s, "M10 10 L20 50 L100 30 L60 90");
    let pts = |s: &Session, id: NodeId| -> Vec<(f64, f64)> {
        s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
    };
    // One path selected whole is one object: nothing to distribute.
    assert!(s.execute("object.distribute", &json!({"horizontal": "center"})).is_err());
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
    for h in ["left", "center", "right"] {
        s.execute("object.distribute", &json!({"horizontal": h})).unwrap();
        assert_eq!(pts(&s, a), [(10.0, 10.0), (55.0, 50.0), (100.0, 30.0), (60.0, 90.0)], "{h}: a point has no width");
    }
    let steps = history(&s);
    s.execute("object.distribute", &json!({"horizontal": "left"})).unwrap();
    assert_eq!(history(&s), steps, "already distributed: no undo step");
    s.execute("object.distribute", &json!({"vertical": "top"})).unwrap();
    assert_eq!(pts(&s, a), [(10.0, 10.0), (55.0, 50.0), (100.0, 30.0), (60.0, 90.0)], "10, 30, 50 are even already");
    s.execute("object.distributeSpacing", &json!({"axis": "vertical", "spacing": 5})).unwrap();
    assert_eq!(pts(&s, a), [(10.0, 10.0), (55.0, 20.0), (100.0, 15.0), (60.0, 90.0)], "5 apart from the first, in order");
    assert!(s.execute("object.distribute", &json!({})).is_err());
    // Across paths: the points of both, with the second path's unselected point left alone.
    let b = new(&mut s, "M40 200 L400 300");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    s.execute("object.distributeSpacing", &json!({"axis": "horizontal"})).unwrap();
    assert_eq!((pts(&s, a)[0].0, pts(&s, b), pts(&s, a)[2].0), (10.0, vec![(55.0, 200.0), (400.0, 300.0)], 100.0));
}

/// With anchor points selected, the Distribute commands space the points among themselves and
/// don't use `to: "artboard"` or `artboard`. A `to` outside the three values is an error for them
/// too, and nothing moves.
#[test]
fn distribute_spaces_anchor_points_among_themselves_with_to_artboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400, "artboards": 2})).unwrap();
    let id = NodeId(s.execute("path.create", &json!({"d": "M10 10 L20 50 L100 20 L60 90"})).unwrap()["id"].as_u64().unwrap());
    let pts = |s: &Session| -> Vec<(f64, f64)> {
        s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
    };
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
    let to = "`to` must be one of selection, artboard, key";
    for (cmd, p) in [("object.distribute", json!({"horizontal": "left", "to": "page"})), ("object.distributeSpacing", json!({"to": 0}))] {
        let e = s.execute(cmd, &p).expect_err(&format!("{cmd} {p}"));
        assert_eq!(e.to_string(), format!("invalid parameters for `{cmd}`: {to}"));
    }
    assert_eq!(pts(&s), [(10.0, 10.0), (20.0, 50.0), (100.0, 20.0), (60.0, 90.0)], "nothing moved");
    s.execute("object.distribute", &json!({"horizontal": "left", "to": "artboard", "artboard": 1})).unwrap();
    assert_eq!(pts(&s), [(10.0, 10.0), (55.0, 50.0), (100.0, 20.0), (60.0, 90.0)], "between the first and the last point");
    s.execute("object.distributeSpacing", &json!({"axis": "vertical", "to": "artboard"})).unwrap();
    assert_eq!(pts(&s), [(10.0, 10.0), (55.0, 50.0), (100.0, 30.0), (60.0, 90.0)], "equal gaps between 10 and 50");
}

/// Repeating anchor Align must leave one Undo for the move that actually changed the path.
#[test]
fn repeating_anchor_alignment_does_not_consume_undo() {
    let mut s = session();
    let id = NodeId(s.execute("path.create", &json!({"d": "M100 40 L200 60 L150 160 Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    let original = s.doc().unwrap().doc.clone();
    let top = json!({"vertical": "top", "to": "selection"});
    s.execute("object.align", &top).unwrap();
    let aligned = s.doc().unwrap().doc.clone();
    assert_ne!(serde_json::to_value(&original).unwrap(), serde_json::to_value(&aligned).unwrap());
    let before = history(&s);
    s.execute("object.align", &top).unwrap();
    assert_eq!(history(&s), before, "the repeated Align adds no undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(serde_json::to_value(&s.doc().unwrap().doc).unwrap(), serde_json::to_value(&original).unwrap());
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(serde_json::to_value(&s.doc().unwrap().doc).unwrap(), serde_json::to_value(&aligned).unwrap());
}

/// As whole-object Align does, tiny rounding differences leave a saved path and its Redo intact.
#[test]
fn a_noop_anchor_alignment_keeps_redo_and_saved_state() {
    let mut s = session();
    let id =
        NodeId(s.execute("path.create", &json!({"d": "M0.0000000005 40 C50 40 40 60 0.0000000005 60 L20 100"})).unwrap()["id"].as_u64().unwrap());
    select_with_a_step_to_redo(&mut s, &[id]);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    let before = history(&s);
    assert_eq!((before.1, before.2), (1, false));
    let doc = s.doc().unwrap().doc.clone();
    let revision = s.doc().unwrap().revision;
    let left = json!({"horizontal": "left", "to": "artboard"});
    s.execute("object.align", &left).unwrap();
    assert_eq!(history(&s), before);
    assert_eq!(s.doc().unwrap().revision, revision);
    assert_eq!(
        serde_json::to_value(&s.doc().unwrap().doc).unwrap(),
        serde_json::to_value(&doc).unwrap(),
        "anchors, handles and other artwork unchanged"
    );
    assert_eq!(s.journal.last().unwrap(), &("object.align".to_string(), left));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_ne!(serde_json::to_value(&s.doc().unwrap().doc).unwrap(), serde_json::to_value(&doc).unwrap(), "Redo still restores the earlier move");
}

/// #1197: Make Compound Path cuts holes where the paths in front overlap the backmost one, also
/// when they were drawn running the same way.
#[test]
fn a_compound_path_has_holes_where_its_paths_overlap() {
    let mut s = session();
    let square = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let diamond = NodeId(s.execute("path.create", &json!({"d": "M50 -20 L120 50 L50 120 L-20 50 Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [square.0, diamond.0]})).unwrap();
    let c = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let hit =
        |x: f64, y: f64| vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, Point::new(x, y), Default::default()).map(|h| h.top_object(None));
    assert_eq!(hit(50.0, 50.0), None, "the overlap is a hole");
    assert_eq!(hit(3.0, 3.0), Some(c), "the square's corner is filled");
    assert_eq!(hit(110.0, 50.0), Some(c), "the diamond's point outside the square is filled");
}

/// Direct commands in a panel preview replay with that preview, or disappear when it is replaced or canceled.
#[test]
fn panel_preview_journals_direct_commands_only_when_kept() {
    for preview in ["none", "single", "batch"] {
        for ending in ["commit", "cancel", "replace", "failed preview"] {
            let mut s = session();
            rect(&mut s, 10.0, 10.0, 40.0, 40.0);
            s.begin_interaction("Move").unwrap();
            let batch = json!({
                "label": "Panel move", "fileAccess": false, "requireSavePath": true, "artboard": 0,
                "commands": [{"command": "object.move", "params": {"dx": 10, "dy": 0}}]
            });
            match preview {
                "single" => {
                    s.preview("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
                }
                "batch" => {
                    s.preview("command.batch", &batch).unwrap();
                }
                _ => {}
            }
            s.execute("object.move", &json!({"dx": 0, "dy": 15})).unwrap();
            s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            let shown = s.doc().unwrap().doc.clone();
            let journal = s.journal.len();
            assert!(s.execute("object.move", &json!({"dx": "invalid"})).is_err());
            assert_eq!(s.doc().unwrap().doc, shown, "a refused direct edit leaves the preview unchanged");
            assert_eq!(s.journal.len(), journal, "a refused edit adds no journal entry");
            match ending {
                "cancel" => s.cancel_interaction().unwrap(),
                "replace" => {
                    s.preview("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
                    s.commit_interaction().unwrap();
                }
                "failed preview" => {
                    assert!(s.preview("object.move", &json!({"dx": "invalid"})).is_err());
                    s.commit_interaction().unwrap();
                }
                _ => s.commit_interaction().unwrap(),
            }
            if preview == "batch" && ending == "commit" {
                let (_, params) = s.journal.since(0).last().unwrap();
                let mut options = params.clone();
                let commands = options.as_object_mut().unwrap().remove("commands").unwrap();
                let mut expected_options = batch.clone();
                expected_options.as_object_mut().unwrap().remove("commands");
                for key in ["artboard", "fileAccess", "requireSavePath"] {
                    expected_options.as_object_mut().unwrap().remove(key);
                }
                assert_eq!(options, expected_options, "only the label applies to the combined batch");
                let steps = commands.as_array().unwrap();
                assert_eq!(steps[0]["fileAccess"], batch["fileAccess"]);
                assert_eq!(steps[0]["requireSavePath"], batch["requireSavePath"]);
                assert!(steps[1..].iter().all(|step| step.get("fileAccess").is_none() && step.get("requireSavePath").is_none()));
                assert!(
                    commands.as_array().unwrap().iter().all(|step| step["command"] != "command.batch"),
                    "the committed steps can replay without nesting"
                );
            }
            let mut replay = Session::new();
            for (command, params) in s.journal.since(0) {
                replay.replay(command, params).unwrap();
            }
            assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "replay reproduces the document after {ending}");
            if ending != "commit" {
                assert_ne!(s.doc().unwrap().doc, shown, "{ending} discards the direct edits with the old preview");
            }
        }
    }
}

/// Direct commands that a canceled or replaced panel preview drops are journaled, so a replay keeps
/// what they did outside the previewed document (here the clipboard) and still drops their edits.
#[test]
fn panel_preview_journals_dropped_direct_commands() {
    for preview in ["none", "single", "batch"] {
        for ending in ["cancel", "replace", "failed preview"] {
            let mut s = session();
            rect(&mut s, 10.0, 10.0, 40.0, 40.0);
            let before = s.doc().unwrap().doc.clone();
            s.begin_interaction("Move").unwrap();
            match preview {
                "single" => {
                    s.preview("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
                }
                "batch" => {
                    let batch = json!({"commands": [{"command": "object.move", "params": {"dx": 10, "dy": 0}}]});
                    s.preview("command.batch", &batch).unwrap();
                }
                _ => {}
            }
            s.execute("object.move", &json!({"dx": 0, "dy": 15})).unwrap();
            s.execute("edit.copy", &json!({})).unwrap();
            match ending {
                "cancel" => s.cancel_interaction().unwrap(),
                "replace" => {
                    s.preview("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
                    s.commit_interaction().unwrap();
                }
                _ => {
                    assert!(s.preview("object.move", &json!({"dx": "invalid"})).is_err());
                    s.commit_interaction().unwrap();
                }
            }
            if ending != "replace" {
                assert_eq!(s.doc().unwrap().doc, before, "{preview} {ending}: the direct move is dropped with the preview");
            }
            s.execute("edit.paste", &json!({"dx": 5, "dy": 5})).unwrap();
            let mut replay = Session::new();
            for (command, params) in s.journal.since(0) {
                replay.replay(command, params).unwrap_or_else(|e| panic!("{preview} {ending}: {command} fails on replay: {e}"));
            }
            assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "{preview} {ending}: replay pastes what the live session copied");
            assert_eq!(replay.paint, s.paint, "{preview} {ending}: replay keeps the same new-art paints");
            let entry = s.journal.since(0).iter().find(|(id, p)| id == "command.batch" && p["discard"] == true);
            let (_, entry) = entry.unwrap_or_else(|| panic!("{preview} {ending}: the dropped commands are journaled"));
            assert_eq!(entry["preview"].is_object(), preview != "none", "{preview} {ending}: the entry names the preview they ran on");
            assert!(
                s.journal_for_action(0).iter().all(|(id, p)| !(id == "command.batch" && p["discard"] == true)),
                "{preview} {ending}: an action leaves the dropped commands out"
            );
        }
    }
}

/// An undo group begun inside a panel's preview is journaled where it began, and the Copy that the
/// canceled preview drops stays in the journal when the group is canceled, as it stays on the clipboard.
#[test]
fn a_dropped_preview_copy_replays_around_undo_groups() {
    for begin_inside in [false, true] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 40.0, 40.0);
        if !begin_inside {
            s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        }
        s.begin_interaction("Move").unwrap();
        s.preview("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        if begin_inside {
            s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        }
        s.execute("edit.copy", &json!({})).unwrap();
        s.cancel_interaction().unwrap();
        s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
        s.execute("edit.paste", &json!({"dx": 5, "dy": 5})).unwrap();
        let mut replay = Session::new();
        for (command, params) in s.journal.since(0) {
            replay.replay(command, params).unwrap_or_else(|e| panic!("begin inside {begin_inside}: {command} fails on replay: {e}"));
        }
        assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "begin inside {begin_inside}: replay pastes what the live session copied");
    }
}

/// Canceling an undo group with an edit drops the dropped preview's Copy from the journal with the
/// group's other commands, as it drops a Copy run in the group outside a preview.
#[test]
fn a_canceled_undo_group_drops_the_dropped_preview_copy_like_a_copy() {
    for in_preview in [false, true] {
        let mut s = session();
        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        rect(&mut s, 10.0, 10.0, 40.0, 40.0);
        if in_preview {
            s.begin_interaction("Move").unwrap();
            s.preview("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        }
        s.execute("edit.copy", &json!({})).unwrap();
        if in_preview {
            s.cancel_interaction().unwrap();
        }
        s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
        let copies = s.journal.since(0).iter().filter(|(id, p)| id == "edit.copy" || (id == "command.batch" && p["discard"] == true)).count();
        assert_eq!(copies, 0, "in preview {in_preview}: the group's Copy is dropped with it");
    }
}

/// The steps of a batch with `discard: true` run as they ran in the live preview: a Document Color
/// Mode step leaves the new-art paints to the preview's end, so a shape drawn after it and copied keeps
/// the paints it was drawn with, and the paints stay as they were.
#[test]
fn a_discarding_batch_runs_its_steps_as_the_preview_ran_them() {
    let mut s = session();
    let paint = s.paint.clone();
    let steps = json!([
        {"command": "file.documentColorMode", "params": {"mode": "cmyk"}},
        {"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 20, "height": 20}},
        {"command": "edit.copy"}
    ]);
    s.execute("command.batch", &json!({"discard": true, "commands": steps})).unwrap();
    assert_eq!(s.paint, paint, "the new-art paints stay as they were");
    let pasted = s.execute("edit.paste", &json!({"dx": 0, "dy": 0})).unwrap();
    let id = NodeId(pasted["ids"][0].as_u64().unwrap());
    let fill = s.doc().unwrap().doc.node(id).unwrap().appearance.items.iter().find_map(|item| match item {
        vectorcraft_doc::AppearanceItem::Fill(fill) => Some(fill.paint.clone()),
        _ => None,
    });
    assert_eq!(fill.as_ref(), Some(&paint.fill), "the copy has the paints the shape was drawn with");
}

/// The undo group of another document does not take the dropped preview's Copy: canceling that group
/// keeps it in the journal, as on the clipboard.
#[test]
fn another_documents_undo_group_keeps_the_dropped_preview_copy() {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 40.0, 40.0);
    s.execute("file.new", &json!({})).unwrap();
    rect(&mut s, 50.0, 50.0, 20.0, 20.0);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    rect(&mut s, 100.0, 100.0, 10.0, 10.0);
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert!(s.journal.since(0).iter().any(|(id, p)| id == "command.batch" && p["discard"] == true), "the dropped Copy stays journaled");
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

/// An undo group neither begins nor ends in a preview, a batch's steps included, so the commands a
/// canceled preview drops are never journaled with one as their preview, and a replay runs them.
#[test]
fn an_undo_group_does_not_begin_or_end_in_a_preview() {
    let in_batch = |id: &str| json!({"commands": [{"command": id}, {"command": "object.move", "params": {"dx": 10, "dy": 0}}]});
    for (command, params) in [
        ("edit.undoGroup.begin", json!({})),
        ("edit.undoGroup.end", json!({})),
        ("command.batch", in_batch("edit.undoGroup.begin")),
        ("command.batch", in_batch("edit.undoGroup.end")),
    ] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 40.0, 40.0);
        s.begin_interaction("Move").unwrap();
        let e = s.preview(command, &params).unwrap_err().to_string();
        assert!(e.contains("in a preview"), "{params}: {e}");
        s.execute("edit.copy", &json!({})).unwrap();
        s.cancel_interaction().unwrap();
        s.execute("edit.paste", &json!({"dx": 5, "dy": 5})).unwrap();
        let mut replay = Session::new();
        for (id, p) in s.journal.since(0) {
            replay.replay(id, p).unwrap_or_else(|e| panic!("{params}: {id} fails on replay: {e}"));
        }
        assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "{params}: replay pastes what the live session copied");
    }
}

/// Canceling an undo group drops a batch with `discard: true` whole, also when its preview is a batch
/// of its own, whose steps are not the entry's.
#[test]
fn a_canceled_undo_group_drops_a_discarding_batch_with_a_batch_preview_whole() {
    let mut s = session();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    rect(&mut s, 10.0, 10.0, 40.0, 40.0);
    let discard = json!({
        "discard": true,
        "preview": {"command": "command.batch", "params": {"commands": [{"command": "object.move", "params": {"dx": 5, "dy": 0}}]}},
        "commands": [{"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 10, "height": 10}}, {"command": "edit.copy"}]
    });
    s.execute("command.batch", &discard).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    let left: Vec<_> = s.journal.since(0).iter().filter(|(id, _)| id == "command.batch").map(|(_, p)| p.clone()).collect();
    assert!(left.is_empty(), "the group's discarding batch is dropped whole: {left:?}");
}

/// A dropped Document Color Mode preview, on its own or as a step of a batch preview, replays with the
/// new-art paints the live preview left: the preview puts back the paints it started from, so the
/// steps after it draw with those paints.
#[test]
fn a_dropped_color_mode_preview_replays_with_the_live_new_art_paints() {
    let mode = json!({"command": "file.documentColorMode", "params": {"mode": "cmyk"}});
    for (command, params) in [("file.documentColorMode", mode["params"].clone()), ("command.batch", json!({"commands": [mode.clone()]}))] {
        let mut s = session();
        s.prefs.new_art_basic = false;
        rect(&mut s, 10.0, 10.0, 40.0, 40.0);
        s.begin_interaction("Document Color Mode").unwrap();
        s.preview(command, &params).unwrap();
        rect(&mut s, 80.0, 10.0, 40.0, 40.0);
        s.execute("edit.copy", &json!({})).unwrap();
        s.cancel_interaction().unwrap();
        s.execute("edit.paste", &json!({"dx": 5, "dy": 5})).unwrap();
        let mut replay = Session::new();
        replay.prefs.new_art_basic = false;
        for (id, p) in s.journal.since(0) {
            replay.replay(id, p).unwrap_or_else(|e| panic!("{command}: {id} fails on replay: {e}"));
        }
        assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "{command}: replay pastes the shape with the paints it was drawn with live");
        assert_eq!(replay.paint, s.paint, "{command}: replay keeps the same new-art paints");
    }
}

/// A dropped preview that selected art with other paints, begun with a dot selected (which gives new
/// art no look), replays with the new-art paints the live cancel put back, while a shape drawn in the
/// preview has the paints of the art it selected.
#[test]
fn a_dropped_preview_begun_from_a_dot_replays_with_the_opening_new_art_paints() {
    let mut s = session();
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let other = rect(&mut s, 10.0, 10.0, 40.0, 40.0);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("path.freehand", &json!({"points": [[100, 100]], "dot": true, "style": "brush"})).unwrap();
    let opening = s.paint.clone();
    s.begin_interaction("Select").unwrap();
    s.preview("select.set", &json!({"ids": [other.0]})).unwrap();
    assert_ne!(s.paint.fill, opening.fill, "the preview gives new art the paints of the art it selects");
    rect(&mut s, 80.0, 10.0, 40.0, 40.0);
    s.execute("edit.copy", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(s.paint, opening, "the cancel puts back the opening paints");
    let mut replay = Session::new();
    let replay_journal = |replay: &mut Session, s: &Session, from: usize| {
        for (id, p) in s.journal.since(from) {
            replay.replay(id, p).unwrap_or_else(|e| panic!("{id} fails on replay: {e}"));
        }
    };
    replay_journal(&mut replay, &s, 0);
    assert_eq!(replay.paint, s.paint, "replay puts back the opening paints");
    let replayed = s.journal.len();
    s.execute("edit.paste", &json!({"dx": 5, "dy": 5})).unwrap();
    replay_journal(&mut replay, &s, replayed);
    assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "replay pastes the shape with the paints it was drawn with live");
}

/// A batch with `discard: true` whose preview has an unknown key, in the preview, in its params or in
/// a step of a batch preview, or that names an unknown command, as its preview, as a step of a batch
/// preview or as a step, fails before it ends a preview that is open: that preview stays open and can
/// still be canceled.
#[test]
fn a_discarding_batch_checks_its_preview_before_it_ends_an_open_preview() {
    let copy = json!([{"command": "edit.copy"}]);
    for (preview, commands) in [
        (json!({"command": "object.move", "param": {"dx": 5}}), copy.clone()),
        (json!({"command": "object.move", "params": {"dx": 5, "dz": 1}}), copy.clone()),
        (json!({"command": "command.batch", "params": {"commands": [{"command": "object.move", "params": {"dx": 5, "dz": 1}}]}}), copy.clone()),
        (json!({"command": "object.mvoe", "params": {}}), copy.clone()),
        (json!({"command": "command.batch", "params": {"commands": [{"command": "object.mvoe", "params": {"dx": 5}}]}}), copy.clone()),
        (json!({"command": "object.move", "params": {"dx": 5}}), json!([{"command": "edit.copy"}, {"command": "edit.cpoy"}])),
    ] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 40.0, 40.0);
        let before = s.doc().unwrap().doc.clone();
        s.begin_interaction("Move").unwrap();
        s.preview("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        let batch = json!({"discard": true, "preview": preview, "commands": commands});
        let e = s.execute("command.batch", &batch).unwrap_err().to_string();
        assert!(e.contains("unknown"), "{preview}: {e}");
        assert!(s.doc().unwrap().interaction.is_some(), "{preview}: the open preview stays open");
        s.cancel_interaction().unwrap();
        assert_eq!(s.doc().unwrap().doc, before, "{preview}: the open preview's Move is canceled");
    }
}

/// Preview restrictions apply to its steps while later standalone saves keep their original options.
#[test]
fn panel_preview_direct_saves_keep_standalone_options() {
    for file_access in [false, true] {
        for require_path in [false, true] {
            for to_file in [false, true] {
                let dir = vectorcraft_testkit::TempDir::new("preview-save-options");
                let path = dir.join("copy.vectorcraft");
                let mut s = session();
                rect(&mut s, 10.0, 10.0, 40.0, 40.0);
                s.begin_interaction("Panel move").unwrap();
                s.preview(
                    "command.batch",
                    &json!({
                        "fileAccess": file_access, "requireSavePath": require_path,
                        "commands": [{"command": "object.move", "params": {"dx": 10, "dy": 0}}]
                    }),
                )
                .unwrap();
                let params = if to_file { json!({"path": path}) } else { json!({}) };
                let saved = s.execute("document.save", &params).unwrap();
                assert!(saved.get(if to_file { "path" } else { "dataBase64" }).is_some());
                s.execute("object.move", &json!({"dx": 0, "dy": 15})).unwrap();
                s.commit_interaction().unwrap();
                if to_file {
                    std::fs::remove_file(&path).unwrap();
                }
                let mut replay = Session::new();
                for (id, params) in s.journal.since(0) {
                    replay.replay(id, params).unwrap();
                }
                assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "standalone save replays with its original options");
                assert_eq!(replay.doc().unwrap().path, s.doc().unwrap().path);
                assert_eq!(path.exists(), to_file, "replay writes a standalone file save");
            }
        }
    }
}

/// Appended standalone commands keep their own artboard defaults when a batch preview names another board.
#[test]
fn panel_preview_direct_commands_keep_standalone_artboards() {
    for command in
        ["select.allOnArtboard", "artboard.fitToArt", "artboard.fitToSelection", "edit.pasteInPlace", "edit.pasteInFront", "edit.pasteInBack"]
    {
        let key = if command.starts_with("artboard.") { "index" } else { "artboard" };
        for params in [json!({}), json!({key: 0}), json!({key: 1})] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
            let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
            for board in &boards {
                rect(&mut s, board.x0 + 10.0, board.y0 + 10.0, 20.0, 20.0);
            }
            s.execute("edit.copy", &json!({})).unwrap();
            s.begin_interaction("Panel move").unwrap();
            s.preview(
                "command.batch",
                &json!({"artboard": 1, "commands": [
                    {"command": "select.allOnArtboard", "params": {}},
                    {"command": "object.move", "params": {"dx": 5, "dy": 0}}
                ]}),
            )
            .unwrap();
            s.execute(command, &params).unwrap();
            s.execute("object.move", &json!({"dx": 0, "dy": 15})).unwrap();
            s.commit_interaction().unwrap();
            let mut replay = Session::new();
            for (id, params) in s.journal.since(0) {
                replay.replay(id, params).unwrap();
            }
            assert_eq!(replay.doc().unwrap().selection, s.doc().unwrap().selection, "{command}: selection replays");
            assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "{command}: standalone defaults and explicit boards replay");
        }
    }
}

/// Restoring either an owned or joined scope invalidates preview snapshots; accepting it keeps them usable.
#[test]
fn scope_restoration_discards_stale_panel_interactions() {
    for joined in [false, true] {
        for cancel in [false, true] {
            let mut s = session();
            rect(&mut s, 10.0, 10.0, 40.0, 40.0);
            let original = s.doc().unwrap().doc.clone();
            let undo = s.doc().unwrap().history.undo.len();
            if joined {
                s.begin_undo_group();
            }
            let scope = s.begin_undo_scope().unwrap();
            s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
            s.begin_interaction("Move").unwrap();
            s.preview("object.move", &json!({"dx": 0, "dy": 15})).unwrap();
            let shown = s.doc().unwrap().doc.clone();
            s.end_undo_scope(scope, cancel);
            if cancel {
                assert!(!s.in_interaction(), "restoring the scope discards its preview snapshot");
                assert!(s.preview("object.move", &json!({"dx": 30, "dy": 0})).is_err(), "a late update cannot revive the canceled scope");
                s.commit_interaction().unwrap();
                s.cancel_interaction().unwrap();
                assert_eq!(s.doc().unwrap().doc, original, "late terminal events keep the restored document");
                assert_eq!(s.doc().unwrap().history.undo.len(), undo, "late terminal events add no stale undo target");
            } else {
                assert!(s.in_interaction(), "accepting the scope keeps its preview snapshot valid");
                s.commit_interaction().unwrap();
                assert_eq!(s.doc().unwrap().doc, shown, "commit keeps the valid preview");
            }
            if joined {
                s.end_undo_group(false);
            }
        }
    }
}

/// A standalone Fit keeps board 0 when replayed beside direct edits, even with several boards selected.
#[test]
fn panel_preview_fit_targets_survive_batch_conversion() {
    for source in ["preview", "direct", "batch"] {
        for params in [json!({}), json!(null), json!({"index": 1}), json!({"indices": [0, 1]})] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
            let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
            for board in &boards {
                rect(&mut s, board.x0 + 10.0, board.y0 + 10.0, 20.0, 20.0);
            }
            s.select_tool("artboard", ViewInfo::default()).unwrap();
            s.set_tool_option("selected", &json!([0, 1]));
            s.begin_interaction("Fit").unwrap();
            if source == "preview" {
                s.preview("artboard.fitToArt", &params).unwrap();
            } else {
                if source == "batch" {
                    s.preview("command.batch", &json!({"commands": [{"command": "object.move", "params": {"dx": 1, "dy": 0}}]})).unwrap();
                } else {
                    s.preview("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
                }
                s.execute("artboard.fitToArt", &params).unwrap();
            }
            s.execute("object.move", &json!({"dx": 0, "dy": 15})).unwrap();
            let shown = s.doc().unwrap().doc.clone();
            assert!(s.execute("artboard.fitToArt", &json!({"index": 99})).is_err());
            assert_eq!(s.doc().unwrap().doc, shown, "a refused fit leaves the shown document alone");
            s.commit_interaction().unwrap();
            let mut replay = Session::new();
            replay.select_tool("artboard", ViewInfo::default()).unwrap();
            replay.set_tool_option("selected", &json!([0, 1]));
            for (id, params) in s.journal.since(0) {
                replay.replay(id, params).unwrap();
            }
            assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "{source} {params}: fit targets survive conversion");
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

/// A queued tool preview replaces earlier panel edits just as an eager tool preview does.
#[test]
fn deferred_tool_previews_discard_replaced_panel_edits() {
    use vectorcraft_tools::Action;
    for (previous, params) in [("object.move", json!({"dx": 10, "dy": 0})), ("shape.rectangle", json!({"x": 30, "y": 30, "width": 20, "height": 20}))]
    {
        for realtime in [false, true] {
            for ending in ["commit", "cancel", "failed preview"] {
                let mut s = session();
                let moved_id = rect(&mut s, 10.0, 10.0, 100.0, 50.0);
                let original = s.doc().unwrap().doc.clone();
                s.prefs.real_time_drawing = realtime;
                s.begin_interaction("Panel scrub").unwrap();
                s.preview(previous, &params).unwrap();
                s.execute("object.move", &json!({"dx": 0, "dy": 15})).unwrap();
                let rollbacks = s.doc().unwrap().rollbacks;
                s.apply_actions(vec![Action::Begin("Tool move".into()), Action::Preview("object.move".into(), json!({"dx": 30, "dy": 0}))]).unwrap();
                assert_eq!(s.doc().unwrap().rollbacks > rollbacks, previous == "shape.rectangle", "discarding allocated nodes advances rollbacks");
                if !realtime {
                    assert_eq!(s.doc().unwrap().doc, original, "queuing a replacement restores the snapshot before discarding direct edits");
                }
                match ending {
                    "cancel" => {
                        s.apply_actions(vec![Action::Cancel]).unwrap();
                    }
                    "failed preview" => {
                        s.apply_actions(vec![Action::Preview("object.move".into(), json!({"dx": "invalid"})), Action::Commit]).unwrap();
                    }
                    _ => {
                        s.apply_actions(vec![Action::Commit]).unwrap();
                    }
                }
                let mut replay = Session::new();
                for (id, params) in s.journal.since(0) {
                    replay.replay(id, params).unwrap();
                }
                assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "{realtime} {ending}: replay matches the tool result");
                if ending != "commit" {
                    assert_eq!(s.doc().unwrap().doc, original, "cancellation or failure discards every preview edit");
                } else {
                    let before = original.node(moved_id).unwrap().geometric_bounds().unwrap();
                    let after = s.doc().unwrap().doc.node(moved_id).unwrap().geometric_bounds().unwrap();
                    assert!((after.x0 - before.x0 - 30.0).abs() < 1e-9, "release applies the queued move to the original shape");
                    assert_eq!(after.y0, before.y0, "replacement discards the earlier vertical move");
                }
            }
        }
    }
}

/// A direct edit replaces an unapplied tool preview without adding phantom replay commands.
#[test]
fn review_queued_preview_before_direct_edit() {
    use vectorcraft_tools::Action;
    for realtime in [false, true] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 100.0, 50.0);
        s.prefs.real_time_drawing = realtime;
        s.begin_interaction("Panel").unwrap();
        s.apply_actions(vec![Action::Begin("Move".into()), Action::Preview("object.move".into(), json!({"dx": 30, "dy": 0}))]).unwrap();
        s.execute("object.move", &json!({"dx": 0, "dy": 15})).unwrap();
        let shown = s.doc().unwrap().doc.clone();
        s.apply_actions(vec![Action::Commit]).unwrap();
        assert_eq!(s.doc().unwrap().doc, shown);
        let mut replay = Session::new();
        for (id, params) in s.journal.since(0) {
            replay.replay(id, params).unwrap();
        }
        assert_eq!(replay.doc().unwrap().doc, shown);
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

#[test]
fn review_combined_selection_paints() {
    for basic in [true, false] {
        let mut s = session();
        s.prefs.new_art_basic = basic;
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let red = rect(&mut s, 10.0, 10.0, 40.0, 40.0);
        s.execute("paint.setFill", &json!({"color": "#0000ff", "defaultsOnly": true})).unwrap();
        rect(&mut s, 150.0, 10.0, 40.0, 40.0);
        s.take_shape_drawn();
        s.begin_interaction("Move").unwrap();
        s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        s.execute("select.set", &json!({"ids": [red.0]})).unwrap();
        rect(&mut s, 80.0, 10.0, 40.0, 40.0);
        s.commit_interaction().unwrap();
        let mut replay = Session::new();
        replay.prefs.new_art_basic = basic;
        for (id, params) in s.journal.since(0) {
            replay.replay(id, params).unwrap();
        }
        assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "standalone selection paints survive replay");
        assert!(!replay.take_shape_drawn(), "replay suppresses shape notifications");
    }
}

#[test]
fn review_appended_shape_notifies_transform_panel() {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 40.0, 40.0);
    s.take_shape_drawn();
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    rect(&mut s, 80.0, 10.0, 40.0, 40.0);
    s.commit_interaction().unwrap();
    assert!(s.take_shape_drawn(), "the appended rectangle notifies the panel");
}

#[test]
fn review_combined_appearance_updates_keep_new_art_inheritance() {
    let mut s = session();
    s.prefs.new_art_basic = false;
    rect(&mut s, 10.0, 10.0, 40.0, 40.0);
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    rect(&mut s, 80.0, 10.0, 40.0, 40.0);
    s.commit_interaction().unwrap();
    let mut replay = Session::new();
    replay.prefs.new_art_basic = false;
    for (id, params) in s.journal.since(0) {
        replay.replay(id, params).unwrap();
    }
    assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "standalone appearance edits update the next shape on replay");
}
