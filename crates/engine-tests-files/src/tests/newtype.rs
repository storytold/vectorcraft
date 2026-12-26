//! The character settings chosen with no type selected (`text.newTypeStyle`), which the Type tools
//! give the type they make next, and the `attrs` of `text.create` and `text.createInPath`.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{CharAlign, CharStyle, NodeId, NodeKind};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

const ID: &str = "text.newTypeStyle";

fn session() -> Session {
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn err(s: &mut Session, cmd: &str, p: Value) -> String {
    s.execute(cmd, &p).expect_err(cmd).to_string()
}

/// A press at `from` with the tool `tool`, dragged to `to` and released.
fn drag(s: &mut Session, tool: &str, from: (f64, f64), to: (f64, f64)) {
    let v = ViewInfo::default();
    s.select_tool(tool, v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, from.0, from.1), v).unwrap();
    if from != to {
        s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, to.0, to.1), v).unwrap();
}

/// The style of the first run of the type object `id`.
fn style(s: &Session, id: u64) -> CharStyle {
    match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.runs[0].style.clone(),
        k => panic!("not type: {k:?}"),
    }
}

/// The style of the one type object in the document.
fn only_style(s: &Session) -> CharStyle {
    let mut styles = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            styles.push(t.runs[0].style.clone());
        }
    });
    assert_eq!(styles.len(), 1);
    styles.remove(0)
}

fn chosen(s: &mut Session) -> Value {
    run(s, ID, json!({}))["attrs"].clone()
}

/// Type → Point Type, a dragged frame, Area Type and Type on a Path all start with the settings
/// chosen, and `text.create` run without `attrs` does not.
#[test]
fn every_type_tool_makes_type_with_the_settings_chosen() {
    for (tool, from, to) in [
        ("type", (400.0, 400.0), (400.0, 400.0)),
        ("type", (400.0, 400.0), (500.0, 500.0)),
        ("areaType", (100.0, 150.0), (100.0, 150.0)),
        ("typeOnPath", (100.0, 150.0), (100.0, 150.0)),
    ] {
        let mut s = session();
        run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}));
        run(&mut s, "select.none", json!({}));
        run(&mut s, ID, json!({"font": "Inter", "size": 30, "hScale": 80, "features": ["frac", "ordn"]}));
        drag(&mut s, tool, from, to);
        let st = only_style(&s);
        assert_eq!((st.font_family.as_str(), st.size, st.h_scale), ("Inter", 30.0, 80.0), "{tool}");
        assert_eq!(st.features, ["frac", "ordn"], "{tool}");
    }
    let mut s = session();
    run(&mut s, ID, json!({"size": 30}));
    let id = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "a"}))["id"].as_u64().unwrap();
    assert_eq!(style(&s, id).size, CharStyle::default().size, "a command makes the type it is asked for");
}

/// Choosing settings adds to those chosen before, records no undo step and leaves the document
/// unchanged; `reset` goes back to none, and `{}` reads them.
#[test]
fn settings_add_up_until_reset_without_an_undo_step() {
    let mut s = session();
    let (doc, revision, undo) = {
        let st = s.doc().unwrap();
        (st.doc.clone(), st.revision, st.history.undo.len())
    };
    assert_eq!(chosen(&mut s), json!({}));
    run(&mut s, ID, json!({"size": 30}));
    assert_eq!(run(&mut s, ID, json!({"tracking": 50}))["attrs"], json!({"size": 30.0, "tracking": 50.0}));
    assert_eq!(chosen(&mut s), json!({"size": 30.0, "tracking": 50.0}), "reading them changes nothing");
    let plain = CharStyle::default().size;
    assert_eq!(run(&mut s, ID, json!({"size": plain}))["attrs"], json!({"tracking": 50.0}), "a setting back at its default is not kept");
    assert_eq!(run(&mut s, ID, json!({"reset": true, "size": 20}))["attrs"], json!({"size": 20.0}));
    assert_eq!(run(&mut s, ID, json!({"reset": true}))["attrs"], json!({}));
    let st = s.doc().unwrap();
    assert!(Arc::ptr_eq(&st.doc, &doc));
    assert_eq!((st.revision, st.history.undo.len()), (revision, undo));
}

/// Settings that belong to characters or to art, and values the character settings refuse, are
/// errors that leave the settings as they were.
#[test]
fn what_new_type_takes_no_setting_from_is_refused() {
    let mut s = session();
    run(&mut s, ID, json!({"size": 30}));
    for (key, value) in [("id", json!(1)), ("start", json!(0)), ("fill", json!("#ff0000")), ("strokeWidth", json!(2)), ("kerningBefore", json!(20))] {
        let e = err(&mut s, ID, json!({ key: value, "tracking": 10 }));
        assert!(e.contains(key) && e.contains("new type"), "{e}");
    }
    for bad in [json!({"sise": 40}), json!({"size": 0}), json!({"size": "big"}), json!({"language": "Klingon"}), json!({"reset": "yes"})] {
        s.execute(ID, &bad).expect_err(&bad.to_string());
    }
    assert_eq!(chosen(&mut s), json!({"size": 30.0}));
    let mut none = Session::new();
    assert!(none.execute(ID, &json!({"size": 30})).is_err(), "no document");
    assert!(none.new_type_char_style(&Default::default()).is_none());
}

/// A face is kept whole: a style chosen for a family stays with it, and an installed font missing
/// here is chosen with a warning.
#[test]
fn a_chosen_face_is_kept_whole() {
    let mut s = session();
    let out = run(&mut s, ID, json!({"font": "Source Sans 3", "style": "Bold"}));
    assert_eq!((&out["attrs"]["font_family"], &out["attrs"]["font_style"]), (&json!("Source Sans 3"), &json!("Bold")));
    assert!(out.get("warning").is_none(), "{out}");
    let out = run(&mut s, ID, json!({"font": "Nonexistent Sans Probe"}));
    assert!(out["warning"].as_str().is_some_and(|w| w.contains("Nonexistent Sans Probe")), "{out}");
    let out = run(&mut s, ID, json!({"tracking": 10}));
    assert!(out.get("warning").is_none(), "only a font change warns: {out}");
}

/// The default language chosen in a document in another one reaches new type, and so does a
/// Character Alignment.
#[test]
fn the_default_language_and_a_character_alignment_reach_new_type() {
    let mut s = session();
    run(&mut s, "document.setup", json!({"language": "German"}));
    let german = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "a"}))["id"].as_u64().unwrap();
    assert_eq!(style(&s, german).language.as_deref(), Some("de"));
    let attrs = run(&mut s, ID, json!({"language": "English: USA", "charAlign": "emBoxTop"}))["attrs"].clone();
    let id = run(&mut s, "text.create", json!({"x": 10, "y": 90, "text": "a", "attrs": attrs}))["id"].as_u64().unwrap();
    let st = style(&s, id);
    assert_eq!((st.language, st.char_align), (None, CharAlign::EmBoxTop));
}

/// `text.create` and `text.createInPath` check `attrs` before they make anything, and their own
/// `size`, `font` and `style` win over it.
#[test]
fn attrs_are_checked_and_give_way_to_the_named_params() {
    let mut s = session();
    let path = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}))["id"].clone();
    let doc = s.doc().unwrap().doc.clone();
    for bad in [json!([1]), json!("bold"), json!({"no_such": 1}), json!({"size": -5}), json!({"kerningBefore": 5}), json!({"tracking": "wide"})] {
        for (cmd, mut p) in
            [("text.create", json!({"x": 10, "y": 50, "text": "a"})), ("text.createInPath", json!({"path": path, "mode": "area", "text": "a"}))]
        {
            p["attrs"] = bad.clone();
            assert!(s.execute(cmd, &p).is_err(), "{cmd} takes {bad}");
        }
    }
    assert_eq!(*s.doc().unwrap().doc, *doc);
    let attrs = json!({"size": 30, "tracking": 50, "font_family": "Source Sans 3", "font_style": "Bold"});
    let p = json!({"x": 10, "y": 50, "text": "a", "size": 12, "font": "Inter", "attrs": attrs});
    let id = run(&mut s, "text.create", p)["id"].as_u64().unwrap();
    let st = style(&s, id);
    assert_eq!((st.size, st.tracking, st.font_family.as_str(), st.font_style.as_str()), (12.0, 50.0, "Inter", "Regular"));
}

/// `attrs` take the PostScript name of a font, as `charStyle.new` does. Checked against the
/// attributes of selected type, which leave it out, it was refused as unknown.
#[test]
fn attrs_take_a_fonts_postscript_name() {
    let mut s = session();
    let attrs = json!({"font_family": "Test", "font_postscript": "Test-Custom"});
    let id = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "a", "attrs": attrs}))["id"].as_u64().unwrap();
    let st = style(&s, id);
    assert_eq!((st.font_family.as_str(), st.font_postscript.as_deref()), ("Test", Some("Test-Custom")));
}

/// Each preview starts from the settings chosen before it, a canceled one puts them back, and a
/// kept one stays without an undo step.
#[test]
fn a_preview_replaces_the_one_before_it_and_goes_back_when_canceled() {
    let mut s = session();
    run(&mut s, ID, json!({"size": 30}));
    let undo = s.doc().unwrap().history.undo.len();
    let kept = json!({"size": 30.0});
    s.begin_interaction("Font").unwrap();
    s.preview(ID, &json!({"tracking": 50})).unwrap();
    s.preview(ID, &json!({"hScale": 80})).unwrap();
    assert_eq!(Value::Object((*s.doc().unwrap().new_type_attrs).clone()), json!({"size": 30.0, "h_scale": 80.0}));
    s.cancel_interaction().unwrap();
    assert_eq!(chosen(&mut s), kept);
    s.begin_interaction("Font").unwrap();
    s.preview(ID, &json!({"tracking": 50})).unwrap();
    assert!(s.preview(ID, &json!({"size": 0})).is_err());
    assert_eq!(Value::Object((*s.doc().unwrap().new_type_attrs).clone()), kept, "a refused preview shows nothing");
    s.preview(ID, &json!({"tracking": 50})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(chosen(&mut s), json!({"size": 30.0, "tracking": 50.0}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// Canceling an undo scope (a panel field's scrub) puts the settings back, inside an undo group
/// too, and ending it keeps them.
#[test]
fn canceling_an_undo_scope_puts_the_settings_back() {
    for grouped in [false, true] {
        let mut s = session();
        run(&mut s, ID, json!({"size": 30}));
        if grouped {
            run(&mut s, "edit.undoGroup.begin", json!({}));
        }
        for cancel in [true, false] {
            let scope = s.begin_undo_scope().unwrap();
            let journal = s.journal.len();
            run(&mut s, ID, json!({"tracking": 50}));
            s.end_undo_scope(scope, cancel);
            assert_eq!(s.journal.len(), journal + usize::from(!cancel), "the journal drops what was canceled");
            let expected = if cancel { json!({"size": 30.0}) } else { json!({"size": 30.0, "tracking": 50.0}) };
            assert_eq!(chosen(&mut s), expected, "grouped {grouped}, cancel {cancel}");
        }
    }
}

/// Canceling an undo group puts the settings back, with or without an edit in it, and ending it keeps
/// them. The journal drops what was canceled, a batch included.
#[test]
fn canceling_an_undo_group_puts_the_settings_back() {
    for (cancel, edits) in [(true, true), (true, false), (false, true)] {
        let mut s = session();
        run(&mut s, ID, json!({"size": 30}));
        run(&mut s, "edit.undoGroup.begin", json!({}));
        if edits {
            run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
        }
        run(&mut s, "command.batch", json!({"commands": [{"command": ID, "params": {"size": 40}}]}));
        run(&mut s, "edit.undoGroup.end", json!({ "cancel": cancel }));
        assert_eq!(chosen(&mut s), json!({"size": if cancel { 30.0 } else { 40.0 }}), "cancel {cancel}, edits {edits}");
        assert_eq!(s.journal.iter().any(|(id, _)| id == "command.batch"), !cancel, "cancel {cancel}, edits {edits}");
    }
}

/// A cancel takes the choice out of a batch in the journal and keeps the batch's other steps, for an
/// undo group and for a scope in one.
#[test]
fn a_cancel_takes_the_choice_out_of_a_mixed_batch() {
    for scoped in [false, true] {
        let mut s = session();
        run(&mut s, "variable.define", json!({"name": "A", "kind": "text"}));
        let highlight = json!({"command": "variable.highlight", "params": {"variable": "A"}});
        run(&mut s, "edit.undoGroup.begin", json!({}));
        let scope = scoped.then(|| s.begin_undo_scope().unwrap());
        run(&mut s, "command.batch", json!({"commands": [{"command": ID, "params": {"size": 40}}, highlight.clone()]}));
        match scope {
            Some(scope) => s.end_undo_scope(scope, true),
            None => drop(run(&mut s, "edit.undoGroup.end", json!({"cancel": true}))),
        }
        assert_eq!(chosen(&mut s), json!({}), "scoped {scoped}");
        let batch = s.journal.iter().find(|(id, _)| id == "command.batch").unwrap_or_else(|| panic!("scoped {scoped}: the batch is gone"));
        let left: Vec<&Value> = batch.1["commands"].as_array().unwrap().iter().map(|c| &c["command"]).collect();
        assert_eq!(left, ["variable.highlight"], "scoped {scoped}");
    }
}

/// A cancel takes the settings that a kept preview chose out of the journal, also when a command run
/// in the preview made it a batch.
#[test]
fn a_cancel_takes_a_kept_preview_out_of_the_journal() {
    let mut s = session();
    run(&mut s, "variable.define", json!({"name": "A", "kind": "text"}));
    run(&mut s, "edit.undoGroup.begin", json!({}));
    s.begin_interaction("Font").unwrap();
    s.preview(ID, &json!({"tracking": 50})).unwrap();
    run(&mut s, "variable.highlight", json!({"variable": "A"}));
    s.commit_interaction().unwrap();
    run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
    assert_eq!(chosen(&mut s), json!({}));
    assert!(!s.journal.iter().any(|(id, p)| id == ID || p.to_string().contains(ID)), "{:?}", s.journal);
}

/// Keeping a preview of something else does not journal a choice made in it that a scope canceled, and
/// journals one made before the scope.
#[test]
fn a_canceled_choice_is_not_journaled_with_the_preview_it_was_made_in() {
    for before in [false, true] {
        let mut s = session();
        run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
        s.begin_interaction("Bounds").unwrap();
        s.preview("object.setBounds", &json!({"width": 150})).unwrap();
        if before {
            run(&mut s, ID, json!({"size": 30}));
        }
        let scope = s.begin_undo_scope().unwrap();
        run(&mut s, ID, json!({"size": 40}));
        s.end_undo_scope(scope, true);
        s.commit_interaction().unwrap();
        assert_eq!(chosen(&mut s), if before { json!({"size": 30.0}) } else { json!({}) }, "chosen before {before}");
        let journal: String = s.journal.iter().map(|(_, p)| p.to_string()).collect();
        assert_eq!(journal.contains("\"size\":30"), before, "{journal}");
        assert!(!journal.contains("\"size\":40"), "{journal}");
    }
}

/// A preview that replaces the one a choice was made in drops the choice, and a scope begun before it
/// does not bring the choice, or the settings previewed then, back.
#[test]
fn a_canceled_scope_does_not_bring_back_a_replaced_preview() {
    let mut s = session();
    s.begin_interaction("Font").unwrap();
    s.preview(ID, &json!({"tracking": 50})).unwrap();
    run(&mut s, ID, json!({"size": 30}));
    let scope = s.begin_undo_scope().unwrap();
    s.preview(ID, &json!({"tracking": 60})).unwrap();
    run(&mut s, ID, json!({"size": 40}));
    s.end_undo_scope(scope, true);
    assert_eq!(Value::Object((*s.doc().unwrap().new_type_attrs).clone()), json!({}));
    s.commit_interaction().unwrap();
    assert!(!s.journal.iter().any(|(id, p)| id == ID || p.to_string().contains(ID)), "{:?}", s.journal);
}

/// The same choice made again after the preview was replaced is the scope's own, so its cancel takes it.
#[test]
fn a_canceled_scope_takes_a_choice_repeated_in_a_later_preview() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
    s.begin_interaction("Bounds").unwrap();
    s.preview("object.setBounds", &json!({"width": 150})).unwrap();
    run(&mut s, ID, json!({"size": 30}));
    let scope = s.begin_undo_scope().unwrap();
    s.preview("object.setBounds", &json!({"width": 200})).unwrap();
    run(&mut s, ID, json!({"size": 30}));
    s.end_undo_scope(scope, true);
    s.commit_interaction().unwrap();
    assert_eq!(chosen(&mut s), json!({}));
    assert!(!s.journal.iter().any(|(id, p)| id == ID || p.to_string().contains(ID)), "{:?}", s.journal);
}

/// A preview that ended in the scope it was open before leaves nothing behind when the scope is
/// canceled, whether it was canceled or kept.
#[test]
fn a_canceled_scope_does_not_bring_back_a_preview_that_ended_in_it() {
    for kept in [false, true] {
        let mut s = session();
        s.begin_interaction("Font").unwrap();
        s.preview(ID, &json!({"tracking": 50})).unwrap();
        run(&mut s, ID, json!({"size": 30}));
        let scope = s.begin_undo_scope().unwrap();
        if kept {
            s.commit_interaction().unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        s.end_undo_scope(scope, true);
        assert_eq!(chosen(&mut s), json!({}), "kept {kept}");
        assert!(!s.journal.iter().any(|(id, p)| id == ID || p.to_string().contains(ID)), "kept {kept}: {:?}", s.journal);
    }
}

/// Canceling a scope, or an undo group begun from outside a dialog, leaves a preview of settings from
/// before it on show, to be kept or canceled.
#[test]
fn a_cancel_leaves_a_preview_from_before_it() {
    let shown = |s: &Session| Value::Object((*s.doc().unwrap().new_type_attrs).clone());
    for (dialog, keep) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut s = session();
        s.begin_interaction("Font").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = dialog;
        s.preview(ID, &json!({"tracking": 50})).unwrap();
        if dialog {
            run(&mut s, "edit.undoGroup.begin", json!({}));
            run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
        } else {
            let scope = s.begin_undo_scope().unwrap();
            s.end_undo_scope(scope, true);
        }
        assert!(s.in_interaction(), "dialog {dialog}");
        assert_eq!(shown(&s), json!({"tracking": 50.0}), "dialog {dialog}");
        if keep {
            s.commit_interaction().unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        assert_eq!(chosen(&mut s), if keep { json!({"tracking": 50.0}) } else { json!({}) }, "dialog {dialog}");
        assert_eq!(s.journal.iter().filter(|(id, _)| id == ID).count(), usize::from(keep), "dialog {dialog}");
    }
}

/// A scope in a group with an edit ends the preview open when it is canceled, and the settings
/// previewed go with it.
#[test]
fn a_preview_that_a_canceled_scope_ends_leaves_no_settings() {
    let mut s = session();
    run(&mut s, ID, json!({"size": 30}));
    run(&mut s, "edit.undoGroup.begin", json!({}));
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
    s.begin_interaction("Font").unwrap();
    s.preview(ID, &json!({"tracking": 50})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    s.end_undo_scope(scope, true);
    assert!(!s.in_interaction());
    assert_eq!(chosen(&mut s), json!({"size": 30.0}));
}

/// Settings chosen by a command while type is typed stay when the typing is canceled, as the journal
/// holds them. Settings previewed in it do not.
#[test]
fn settings_chosen_while_typing_outlast_its_cancel() {
    // The last case chooses what the preview already shows.
    for (previewed, ran) in [(false, true), (true, false), (true, true)] {
        let mut s = session();
        let id = run(&mut s, "text.create", json!({"x": 40, "y": 60, "text": "A"}))["id"].clone();
        s.begin_interaction("Typing").unwrap();
        s.preview("text.setText", &json!({"id": id, "text": "AB"})).unwrap();
        if previewed {
            s.preview(ID, &json!({"size": 30})).unwrap();
        }
        if ran {
            run(&mut s, ID, json!({"size": 30}));
        }
        assert!(s.in_interaction());
        s.cancel_interaction().unwrap();
        assert_eq!(chosen(&mut s), if ran { json!({"size": 30.0}) } else { json!({}) }, "previewed {previewed}");
        assert_eq!(s.journal.iter().filter(|(id, _)| id == ID).count(), usize::from(ran), "previewed {previewed}");
    }
}

/// A command from outside a dialog that cancels the group also cancels the settings the dialog
/// previews, which was set aside while it ran.
#[test]
fn a_group_canceled_under_a_dialog_does_not_bring_its_settings_back() {
    let mut s = session();
    run(&mut s, ID, json!({"size": 30}));
    run(&mut s, "edit.undoGroup.begin", json!({}));
    s.begin_interaction("Font").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview(ID, &json!({"size": 40})).unwrap();
    run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
    assert_eq!(Value::Object((*s.doc().unwrap().new_type_attrs).clone()), json!({"size": 30.0}));
    s.commit_interaction().unwrap();
    assert_eq!(chosen(&mut s), json!({"size": 30.0}));
}

/// Settings chosen while something else is previewed are from before a scope begun after them.
#[test]
fn a_canceled_scope_keeps_settings_chosen_before_it_in_a_preview() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
    s.begin_interaction("Bounds").unwrap();
    s.preview("object.setBounds", &json!({"width": 150})).unwrap();
    run(&mut s, ID, json!({"size": 30}));
    let scope = s.begin_undo_scope().unwrap();
    s.end_undo_scope(scope, true);
    assert_eq!(Value::Object((*s.doc().unwrap().new_type_attrs).clone()), json!({"size": 30.0}));
}

/// Settings that a canceled scope chose do not come back with an interaction begun in it: not with a
/// preview of others, not with its cancel, and a preview of settings on show ends.
#[test]
fn a_canceled_scope_takes_its_settings_from_an_open_interaction() {
    let shown = |s: &Session| Value::Object((*s.doc().unwrap().new_type_attrs).clone());
    for previewed in [false, true] {
        let mut s = session();
        run(&mut s, ID, json!({"size": 30}));
        let scope = s.begin_undo_scope().unwrap();
        run(&mut s, ID, json!({"size": 40}));
        s.begin_interaction("Font").unwrap();
        if previewed {
            s.preview(ID, &json!({"tracking": 50})).unwrap();
        }
        s.end_undo_scope(scope, true);
        assert_eq!(shown(&s), json!({"size": 30.0}), "previewed {previewed}");
        assert_eq!(s.in_interaction(), !previewed);
        if !previewed {
            s.preview(ID, &json!({"tracking": 50})).unwrap();
            assert_eq!(shown(&s), json!({"size": 30.0, "tracking": 50.0}));
            s.cancel_interaction().unwrap();
            assert_eq!(shown(&s), json!({"size": 30.0}));
        }
    }
}

/// File › Revert keeps the settings, as the document stays open, also those chosen by an earlier step
/// of its batch.
#[test]
fn a_revert_keeps_the_settings() {
    let dir = vectorcraft_testkit::TempDir::new("new-type-revert");
    let path = dir.join("revert.vectorcraft").to_string_lossy().into_owned();
    let mut s = session();
    run(&mut s, "document.save", json!({ "path": path }));
    run(&mut s, ID, json!({"size": 30}));
    for size in [30.0, 40.0] {
        run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
        if size == 30.0 {
            run(&mut s, "file.revert", json!({}));
        } else {
            run(&mut s, "command.batch", json!({"commands": [{"command": ID, "params": {"size": size}}, {"command": "file.revert"}]}));
        }
        assert_eq!(chosen(&mut s), json!({ "size": size }));
    }
}

/// A command run while a dialog previews other settings adds to those from before the preview, so
/// that a cancel keeps only the command's; one that chooses none leaves the preview on show.
#[test]
fn settings_chosen_under_a_dialog_leave_its_preview_out() {
    let shown = |s: &Session| Value::Object((*s.doc().unwrap().new_type_attrs).clone());
    let mut s = session();
    run(&mut s, "variable.define", json!({"name": "A", "kind": "text"}));
    s.begin_interaction("Settings").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview(ID, &json!({"tracking": 50})).unwrap();
    run(&mut s, "variable.highlight", json!({"variable": "A"}));
    assert_eq!(shown(&s), json!({"tracking": 50.0}));
    run(&mut s, ID, json!({"size": 30}));
    s.preview(ID, &json!({"tracking": 50})).unwrap();
    assert_eq!(shown(&s), json!({"size": 30.0, "tracking": 50.0}));
    s.cancel_interaction().unwrap();
    assert_eq!(shown(&s), json!({"size": 30.0}));
}

/// The journal records a choice run directly and one kept from a preview alike, and not a read.
#[test]
fn the_journal_records_the_settings_chosen() {
    let mut s = session();
    let from = s.journal.len();
    run(&mut s, ID, json!({}));
    run(&mut s, ID, json!({"size": 30}));
    s.begin_interaction("Font").unwrap();
    s.preview(ID, &json!({"tracking": 20})).unwrap();
    s.preview(ID, &json!({"tracking": 50})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.journal.since(from), [(ID.to_string(), json!({"size": 30})), (ID.to_string(), json!({"tracking": 50}))]);
}

/// Settings chosen by a command while a tool drags stay when the drag is canceled.
#[test]
fn settings_chosen_during_a_drag_outlast_its_cancel() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("rectangle", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0), v).unwrap();
    assert!(s.in_interaction());
    run(&mut s, ID, json!({"size": 30}));
    s.pointer(&PointerEvent::new(PointerKind::Drag, 220.0, 220.0), v).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(chosen(&mut s), json!({"size": 30.0}));
}

/// Superscript and small caps chosen for new type take the proportions Document Setup has when the
/// type is made, also after an undone change to them.
#[test]
fn chosen_small_caps_and_superscript_follow_document_setup() {
    let mut s = session();
    run(&mut s, ID, json!({"smallCaps": true, "position": "superscript"}));
    let was = s.doc().unwrap().doc.setup.clone();
    run(&mut s, "document.setup", json!({"smallCapsSize": 50, "superscript": {"size": 40}}));
    let now = s.doc().unwrap().doc.setup.clone();
    assert_eq!(chosen(&mut s)["small_caps"], json!(50.0));
    drag(&mut s, "type", (400.0, 400.0), (400.0, 400.0));
    let st = only_style(&s);
    assert_eq!((st.small_caps, st.position), (Some(50.0), vectorcraft_doc::CharPosition::Superscript(now.superscript)));
    let mut s = session();
    run(&mut s, "document.setup", json!({"smallCapsSize": 50}));
    run(&mut s, ID, json!({"smallCaps": true}));
    run(&mut s, "edit.undo", json!({}));
    let shown = s.new_type_char_style(&s.doc().unwrap().new_type_attrs).unwrap();
    assert_eq!(shown.small_caps, Some(was.small_caps_size));
}

/// An OpenType tag that an opened file gave [Normal Character Style] stays beside a feature chosen
/// for new type, and the Type tool makes type with both. A command given another unknown tag fails.
#[test]
fn a_file_tag_of_the_normal_style_stays_with_a_chosen_feature() {
    let mut s = session();
    let tag = vectorcraft_text::FILE_DISCRETIONARY_LIGATURE;
    let attrs = json!({ "features": [tag] }).as_object().unwrap().clone();
    let normal = vectorcraft_doc::TextStyleDef::new("[Normal Character Style]", attrs);
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).char_styles.push(normal);
    run(&mut s, ID, json!({"featureChanges": ["frac"]}));
    drag(&mut s, "type", (400.0, 400.0), (400.0, 400.0));
    assert_eq!(only_style(&s).features, [tag, "frac"]);
    let e = err(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "a", "attrs": {"features": ["zzzz"]}}));
    assert!(e.contains("zzzz"), "{e}");
}

/// The settings chosen lie over the character attributes of a redefined [Normal Paragraph Style]: one
/// that it gives already is not kept, and one back at VectorCraft's default is.
#[test]
fn settings_lie_over_the_normal_paragraph_styles_character_attributes() {
    let mut s = session();
    let chars = json!({"size": 24.0, "charAlign": "emBoxTop"});
    run(&mut s, "paraStyle.setAttrs", json!({"name": "[Normal Paragraph Style]", "charAttrs": chars}));
    assert_eq!(run(&mut s, ID, json!({"size": 24, "tracking": 50}))["attrs"], json!({"tracking": 50.0}));
    drag(&mut s, "type", (400.0, 400.0), (400.0, 400.0));
    let st = only_style(&s);
    assert_eq!((st.size, st.tracking, st.char_align), (24.0, 50.0, CharAlign::EmBoxTop));
    let roman = run(&mut s, ID, json!({"reset": true, "charAlign": "romanBaseline"}))["attrs"].clone();
    assert_eq!(roman, json!({"charAlign": "romanBaseline"}));
    let id = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "a", "attrs": roman}))["id"].as_u64().unwrap();
    let st = style(&s, id);
    assert_eq!((st.size, st.char_align), (24.0, CharAlign::RomanBaseline));
}

/// A setting chosen stays when a style later gives the same value and another setting is chosen, so
/// that new type keeps it when the style changes again. A new value or `reset` takes it out.
#[test]
fn a_chosen_setting_stays_when_a_style_later_gives_it() {
    let mut s = session();
    let normal = |s: &mut Session, chars: Value| {
        run(s, "paraStyle.setAttrs", json!({"name": "[Normal Paragraph Style]", "charAttrs": chars}));
    };
    run(&mut s, ID, json!({"size": 30}));
    normal(&mut s, json!({"size": 30.0}));
    assert_eq!(chosen(&mut s), json!({"size": 30.0}));
    assert_eq!(run(&mut s, ID, json!({"tracking": 50}))["attrs"], json!({"size": 30.0, "tracking": 50.0}));
    normal(&mut s, json!({"size": 18.0}));
    drag(&mut s, "type", (400.0, 400.0), (400.0, 400.0));
    let st = only_style(&s);
    assert_eq!((st.size, st.tracking), (30.0, 50.0));
    assert_eq!(run(&mut s, ID, json!({"size": 18}))["attrs"], json!({"tracking": 50.0}));
    normal(&mut s, json!({"tracking": 50.0}));
    assert_eq!(run(&mut s, ID, json!({"reset": true}))["attrs"], json!({}));
}

/// A font chosen stays whole when a style later gives it, and none of it stays when the font the
/// styles give is chosen instead.
#[test]
fn a_chosen_font_stays_or_goes_whole() {
    let mut s = session();
    let normal = |s: &mut Session, font: &str| {
        let chars = json!({"font_family": font, "font_style": "Regular"});
        run(s, "paraStyle.setAttrs", json!({"name": "[Normal Paragraph Style]", "charAttrs": chars}));
    };
    normal(&mut s, "Source Sans 3");
    let inter = run(&mut s, ID, json!({"font": "Inter"}))["attrs"].clone();
    assert_eq!((&inter["font_family"], &inter["font_style"]), (&json!("Inter"), &json!("Regular")));
    normal(&mut s, "Inter");
    let mut kept = inter;
    kept["tracking"] = json!(50.0);
    assert_eq!(run(&mut s, ID, json!({"tracking": 50}))["attrs"], kept);
    normal(&mut s, "Source Sans 3");
    assert_eq!(run(&mut s, ID, json!({"font": "Source Sans 3"}))["attrs"], json!({"tracking": 50.0}));
}

/// A discarded batch leaves the settings as they were, and another document has its own.
#[test]
fn a_discarded_batch_and_another_document_leave_the_settings_alone() {
    let mut s = session();
    run(&mut s, ID, json!({"size": 30}));
    run(&mut s, "command.batch", json!({"discard": true, "commands": [{"command": ID, "params": {"size": 40}}]}));
    assert_eq!(chosen(&mut s), json!({"size": 30.0}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    assert_eq!(chosen(&mut s), json!({}));
}
