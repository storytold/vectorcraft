//! Opacity-mask editing and the Transparency panel's command reach (M3.25): commands act on the
//! masked object while its mask is edited, accept ids without a selection, take opacity in percent,
//! report mixed values, and saves and exports never carry the editing layer. Mask editing is not
//! entered in isolation mode, and isolation mode is not entered while a mask is edited.

use serde_json::{Value, json};

use crate::cmd::maskedit::MASK_EDIT_LAYER;
use crate::*;

include!("support/opacitymask.rs");

fn has_edit_layer(d: &Document) -> bool {
    d.layers.iter().any(|l| l.name.as_deref() == Some(MASK_EDIT_LAYER))
}

#[test]
fn release_while_editing_leaves_editing_first() {
    let mut s = session();
    let obj = editing_mask(&mut s);
    // Widen the mask while editing; releasing keeps that edit.
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    s.execute("transparency.releaseOpacityMask", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(st.doc.mask_edit.is_none() && st.isolation.is_none() && !has_edit_layer(&st.doc));
    assert!(mask(&s, obj).is_none());
    let layer = &st.doc.layers[0];
    let kids = layer.children().unwrap();
    assert_eq!(kids.len(), 2, "the object and its released mask art");
    assert_eq!(kids[1].geometric_bounds().unwrap().x0, 50.0);
    assert_eq!(st.active_layer, Some(layer.id));
    // One undo step restores the mask and editing mode.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(mask(&s, obj).is_some() && doc(&s).mask_edit.is_some());
}

/// Exit Isolation Mode while a mask is edited leaves mask editing as Stop Editing Opacity Mask
/// does: the mask keeps the edit, the editing layer is removed, nothing is isolated, the masked
/// object is selected on its layer, and one undo step returns to mask editing.
#[test]
fn exit_isolation_while_editing_leaves_mask_editing() {
    let mut s = session();
    let obj = editing_mask(&mut s);
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    s.execute("object.exitIsolation", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(st.doc.mask_edit.is_none() && st.isolation.is_none() && !has_edit_layer(&st.doc));
    assert_eq!(st.selection.objects, vec![obj]);
    assert_eq!(st.active_layer, Some(st.doc.layers[0].id));
    assert_eq!(st.history.undo.last().unwrap().label, "Stop Editing Opacity Mask");
    assert_eq!(mask(&s, obj).unwrap().art.geometric_bounds().unwrap().x0, 50.0);
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let layer = st.doc.mask_edit.map(|m| m.layer);
    assert!(layer.is_some() && st.isolation == layer, "back in mask editing");
}

#[test]
fn saving_while_editing_writes_no_editing_layer() {
    let mut s = session();
    let obj = editing_mask(&mut s);
    s.execute("object.move", &json!({"dx": 50, "dy": 0})).unwrap();
    let bytes = data(&s.execute("document.save", &json!({})).unwrap());
    let back = vectorcraft_format::load(&bytes).unwrap();
    assert!(back.mask_edit.is_none() && !has_edit_layer(&back));
    assert_eq!(back.layers.len(), 1);
    // The edit made while editing is in the saved mask.
    assert_eq!(back.node(obj).unwrap().extras().mask.as_ref().unwrap().art.geometric_bounds().unwrap().x0, 50.0);
    // Still editing in the session.
    assert!(doc(&s).mask_edit.is_some() && has_edit_layer(doc(&s)));
    // A file saved mid-edit by an older version (editing record and layer written) opens clean.
    let mut v: Value = serde_json::from_slice(&vectorcraft_format::save(doc(&s), false)).unwrap();
    let full = serde_json::to_value(doc(&s)).unwrap();
    v["document"]["layers"] = full["layers"].clone();
    v["document"]["mask_edit"] = json!({"object": obj.0, "layer": doc(&s).mask_edit.unwrap().layer.0});
    let old = vectorcraft_format::load(&serde_json::to_vec(&v).unwrap()).unwrap();
    assert!(old.mask_edit.is_none() && !has_edit_layer(&old) && old.layers.len() == 1);
}

#[test]
fn undo_and_redo_walk_in_and_out_of_mask_editing() {
    let mut s = session();
    let obj = rect(&mut s, 0.0, 200.0);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let layer = doc(&s).mask_edit.unwrap().layer;
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap();
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.mask_edit.map(|m| m.layer), st.isolation, st.active_layer == Some(layer), has_edit_layer(&st.doc))
    };
    let editing = (Some(layer), Some(layer), true, true);
    assert_eq!(state(&s), (None, None, false, false));
    // Back into editing with the drawn art, then before it, then before the mask.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(state(&s), editing);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(state(&s), editing);
    assert!(doc(&s).node(layer).unwrap().children().unwrap().is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(state(&s), (None, None, false, false));
    assert!(mask(&s, obj).is_none());
    // And forward again.
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(state(&s), editing);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(state(&s), (None, None, false, false));
    assert_eq!(mask(&s, obj).unwrap().art.geometric_bounds().unwrap().x1, 100.0);
}

/// With only rectangles and ellipses there are no references between objects.
/// Look at what the native writer keeps, ignoring fresh IDs from the working
/// layer, allocator position and the two dates set by Save.
fn saved_mask_art(s: &Session) -> Value {
    fn strip_ids(v: &mut Value) {
        match v {
            Value::Array(a) => a.iter_mut().for_each(strip_ids),
            Value::Object(o) => {
                o.remove("id");
                o.values_mut().for_each(strip_ids);
            }
            _ => {}
        }
    }
    let mut file: Value = serde_json::from_slice(&vectorcraft_format::save(doc(s), false)).unwrap();
    let mut art = file["document"].take();
    let obj = art.as_object_mut().unwrap();
    obj.remove("metadata");
    obj.remove("next_id");
    strip_ids(&mut art);
    art
}

#[test]
fn mask_visits_and_saves_follow_the_art_and_history() {
    if !crate::tests::in_own_process("tests::opacitymask::mask_visits_and_saves_follow_the_art_and_history") {
        return;
    }
    use cmd::fileio::{SaveMode, save_job, save_plan};
    // Repeat with saves whose completion can cross mask entry, exit and Undo.
    for seed in 1..=160_u64 {
        let mut job: Option<(cmd::fileio::SaveJob, _, _)> = None;
        let mut random = seed;
        let mut s = session();
        let obj = editing_mask(&mut s);
        s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        s.execute("edit.clearHistory", &json!({})).unwrap();
        s.doc_mut().unwrap().mark_saved();
        let mut saved = saved_mask_art(&s);
        // Each state has a visit number (zero outside the mask) and the
        // number of the last drawing. Enter parks any redo steps until
        // leaving without an intervening edit or save.
        let mut now = (0, 0);
        let mut saved_at = now;
        let (mut undo, mut redo) = (vec![], vec![]);
        let mut parked = std::collections::HashMap::new();
        let mut trace = String::new();
        for i in 1..=32 {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
            let action = match random >> 61 {
                0 | 1 if now.0 == 0 => 'E',
                0 | 1 => 'L',
                2 if !undo.is_empty() => 'U',
                3 if !redo.is_empty() => 'R',
                4 if seed > 128 => 'B',
                4 => 'S',
                5 => 'T',
                6 => 'F',
                _ => 'D',
            };
            trace.push(action);
            match action {
                'E' => {
                    s.execute("transparency.editOpacityMask", &json!({"id":obj.0})).unwrap();
                    parked.insert(i, std::mem::take(&mut redo));
                    undo.push(now);
                    now.0 = i;
                }
                'L' => {
                    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
                    if redo.is_empty()
                        && saved_at != now
                        && undo.last() == Some(&(0, now.1))
                        && let Some(old) = parked.remove(&now.0)
                    {
                        undo.pop();
                        redo = old;
                    } else {
                        parked.remove(&now.0);
                        undo.push(now);
                        redo.clear();
                    }
                    now.0 = 0;
                }
                'U' | 'R' => {
                    let (from, to, cmd) = if action == 'U' { (&mut undo, &mut redo, "edit.undo") } else { (&mut redo, &mut undo, "edit.redo") };
                    s.execute(cmd, &json!({})).unwrap();
                    to.push(now);
                    now = from.pop().unwrap();
                }
                'B' => {
                    if let Some((j, art, then)) = job.take() {
                        j.finish(s.doc_mut().unwrap());
                        saved = art;
                        saved_at = then;
                    } else {
                        let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path":"art.vectorcraft","modified":1_900_000_000+i})).unwrap();
                        job = Some((save_job(&mut s, plan).unwrap(), saved_mask_art(&s), now));
                    }
                }
                'S' | 'T' => {
                    let st = s.doc_mut().unwrap();
                    if action == 'T' {
                        cmd::fileio::stamp_save_dates(st, i);
                    }
                    st.mark_saved();
                    saved_at = now;
                }
                'F' => {
                    cmd::fonts::fonts_changed();
                    s.poll_fonts();
                    // Force the same replacement as remeasuring type after a
                    // font arrives, without depending on installed fonts.
                    s.doc_mut().unwrap().change_unsaved(|d| {
                        std::sync::Arc::make_mut(d);
                    });
                }
                _ => {
                    s.execute("shape.ellipse", &json!({"x":i,"y":20,"width":20,"height":20})).unwrap();
                    undo.push(now);
                    redo.clear();
                    now.1 = i;
                }
            }
            let art = saved_mask_art(&s);
            if matches!(action, 'S' | 'T') {
                saved = art.clone();
            }
            let st = s.doc().unwrap();
            assert_eq!(st.is_dirty(), art != saved, "dirty seed {seed} {trace}");
            assert_eq!(st.has_unsaved_work(), art != saved, "recovery seed {seed} {trace}");
            assert_eq!(st.doc.mask_edit.is_some(), now.0 != 0, "visit seed {seed} {trace}");
            assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo.len(), redo.len()), "history seed {seed} {trace}");
        }
    }
}

#[test]
fn a_font_arriving_while_looking_at_a_mask_keeps_redo() {
    if !crate::tests::in_own_process("tests::opacitymask::a_font_arriving_while_looking_at_a_mask_keeps_redo") {
        return;
    }
    let mut s = session();
    let obj = editing_mask(&mut s);
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    rect(&mut s, 40., 20.);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({"id":obj.0})).unwrap();
    cmd::fonts::fonts_changed();
    s.poll_fonts();
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().is_dirty());
}

#[test]
fn stamping_the_document_before_redo_of_mask_entry_keeps_it_saved() {
    let mut s = session();
    let obj = editing_mask(&mut s);
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    rect(&mut s, 40., 20.);
    s.execute("transparency.editOpacityMask", &json!({"id":obj.0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc_mut().unwrap();
    cmd::fileio::stamp_save_dates(st, 1_900_000_000);
    st.mark_saved();
    let saved = saved_mask_art(&s);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(saved == saved_mask_art(&s));
    assert!(!s.doc().unwrap().is_dirty());
}

#[test]
fn saving_under_a_preview_in_a_mask_keeps_the_entering_step_clean() {
    use cmd::fileio::{SaveMode, save_job, save_plan};
    let mut s = session();
    editing_mask(&mut s);
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path":"art.vectorcraft","modified":1_900_000_000})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    s.begin_interaction("Fill Color").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("paint.setFill", &json!({"color":"#ff0000"})).unwrap();
    job.finish(s.doc_mut().unwrap());
    assert!(!s.doc().unwrap().has_unsaved_work());
    s.cancel_interaction().unwrap();
    let saved = saved_mask_art(&s);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(saved == saved_mask_art(&s));
    assert!(!s.doc().unwrap().is_dirty());
}

#[test]
fn a_save_from_before_a_mask_visit_finishing_during_it_keeps_redo() {
    use cmd::fileio::{SaveMode, save_job, save_plan};
    let mut s = session();
    let obj = editing_mask(&mut s);
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    rect(&mut s, 40., 20.);
    rect(&mut s, 60., 20.);
    s.execute("edit.undo", &json!({})).unwrap();
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path":"art.vectorcraft","modified":1_900_000_000})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    s.execute("transparency.editOpacityMask", &json!({"id":obj.0})).unwrap();
    job.finish(s.doc_mut().unwrap());
    assert!(!s.doc().unwrap().is_dirty());
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(doc(&s).metadata.modified, Some(1_900_000_000));
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().is_dirty());
}

#[test]
fn a_background_save_from_a_mask_keeps_its_dates_across_visits() {
    use cmd::fileio::{SaveMode, save_job, save_plan};
    for revisit in [false, true] {
        let mut s = session();
        let obj = editing_mask(&mut s);
        s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        rect(&mut s, 60., 20.);
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("transparency.editOpacityMask", &json!({"id":obj.0})).unwrap();
        let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path":"art.vectorcraft","modified":1_900_000_000})).unwrap();
        let job = save_job(&mut s, plan).unwrap();
        s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        if revisit {
            s.execute("transparency.editOpacityMask", &json!({"id":obj.0})).unwrap();
        }
        job.finish(s.doc_mut().unwrap());
        assert!(!s.doc().unwrap().is_dirty());
        if revisit {
            s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        }
        assert!(!s.doc().unwrap().is_dirty());
        assert_eq!(doc(&s).metadata.modified, Some(1_900_000_000));
        s.execute("edit.redo", &json!({})).unwrap();
        assert!(s.doc().unwrap().is_dirty());
    }
}

#[test]
fn a_recovery_copy_from_a_mask_covers_only_the_art_copied() {
    use cmd::recovery::{MemoryStore, RecoveryStore, jobs, nothing_to_lose};
    let mut s = session();
    let store: std::sync::Arc<dyn RecoveryStore> = std::sync::Arc::new(MemoryStore::default());
    s.recovery.set_store(store.clone());
    let obj = editing_mask(&mut s);
    let job = jobs(&mut s, &store).unwrap().0.pop().unwrap();
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    job.write().unwrap();
    s.execute("transparency.editOpacityMask", &json!({"id":obj.0})).unwrap();
    rect(&mut s, 70., 20.);
    job.finish(&mut s);
    assert!(!nothing_to_lose(s.doc().unwrap()));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(nothing_to_lose(s.doc().unwrap()));
    assert!(s.doc().unwrap().is_dirty());
}
