//! The width profile library (`stroke.widthProfile.*`): saved profiles kept with the preferences
//! next to the built-in ones, applied by name with `stroke.set {profile}`.

use serde_json::{Value, json};
use vectorcraft_doc::WidthProfile;

use crate::*;

fn session_with_line() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let r = s.execute("shape.line", &json!({"x1": 10, "y1": 100, "x2": 150, "y2": 100})).unwrap();
    (s, NodeId(r["id"].as_u64().unwrap()))
}

fn profile(s: &Session, id: NodeId) -> Option<WidthProfile> {
    s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().profile.clone()
}

fn custom() -> WidthProfile {
    WidthProfile { points: vec![(0.0, 0.2, 0.2), (0.3, 1.6, 0.8), (1.0, 0.5, 0.5)] }
}

/// Give the line `p` as its variable width (as the Width tool would).
fn set_profile(s: &mut Session, id: NodeId, p: WidthProfile) {
    s.edit("Width", |d, _| {
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().profile = Some(p);
        Ok(())
    })
    .unwrap();
}

fn ids(list: &Value) -> Vec<&str> {
    list["profiles"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect()
}

#[test]
fn add_list_apply_delete_reset() {
    let (mut s, id) = session_with_line();
    let built_in: Vec<&str> = WidthProfile::PRESETS.iter().map(|p| p.id).collect();
    let list = s.execute("stroke.widthProfile.list", &json!({})).unwrap();
    assert_eq!(ids(&list), built_in);
    assert_eq!(list["current"], "uniform");
    // Nothing to save from a plain stroke, or from a built-in profile.
    assert!(s.execute("stroke.widthProfile.add", &json!({})).is_err());
    s.execute("stroke.set", &json!({"profile": "lens"})).unwrap();
    assert!(s.execute("stroke.widthProfile.add", &json!({})).is_err());

    set_profile(&mut s, id, custom());
    assert_eq!(s.execute("stroke.widthProfile.list", &json!({})).unwrap()["current"], "custom");
    let undo_depth = s.doc().unwrap().history.undo.len();
    assert_eq!(s.execute("stroke.widthProfile.add", &json!({})).unwrap()["name"], "Width Profile 1");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_depth, "the library is not part of the document");
    // Listed after the built-ins, and now the stroke's profile.
    let list = s.execute("stroke.widthProfile.list", &json!({})).unwrap();
    assert_eq!(ids(&list).last(), Some(&"Width Profile 1"));
    assert_eq!(list["current"], "Width Profile 1");
    let row = list["profiles"].as_array().unwrap().last().unwrap().clone();
    assert_eq!((row["builtIn"].clone(), row["points"][1].clone()), (json!(false), json!([0.3, 1.6, 0.8])));
    // The same profile can't be saved twice.
    assert!(s.execute("stroke.widthProfile.add", &json!({"name": "Again"})).is_err());

    // Apply it by name to another stroke.
    let other = NodeId(s.execute("shape.line", &json!({"x1": 10, "y1": 150, "x2": 150, "y2": 150})).unwrap()["id"].as_u64().unwrap());
    assert!(profile(&s, other).is_none());
    s.execute("stroke.set", &json!({"profile": "Width Profile 1"})).unwrap();
    assert_eq!(profile(&s, other), Some(custom()));
    assert!(s.execute("stroke.set", &json!({"profile": "Nope"})).is_err());

    // Delete it (the selected stroke's): strokes keep their widths.
    assert_eq!(s.execute("stroke.widthProfile.delete", &json!({})).unwrap()["deleted"], "Width Profile 1");
    assert_eq!(ids(&s.execute("stroke.widthProfile.list", &json!({})).unwrap()), built_in);
    assert_eq!(profile(&s, other), Some(custom()));
    assert!(s.execute("stroke.set", &json!({"profile": "Width Profile 1"})).is_err());

    // Reset removes every saved profile.
    s.execute("stroke.widthProfile.add", &json!({"name": " Ribbon "})).unwrap();
    set_profile(&mut s, other, WidthProfile { points: vec![(0.0, 1.0, 0.0), (1.0, 0.0, 1.0)] });
    s.execute("stroke.widthProfile.add", &json!({"name": "Twist"})).unwrap();
    assert_eq!(s.prefs.width_profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Ribbon", "Twist"]);
    assert_eq!(s.execute("stroke.widthProfile.reset", &json!({})).unwrap()["removed"], 2);
    assert!(s.prefs.width_profiles.is_empty());
    assert!(s.execute("stroke.widthProfile.reset", &json!({})).is_err(), "nothing left to reset");
}

#[test]
fn uniform_cant_be_deleted_and_built_ins_delete_and_reset() {
    let (mut s, id) = session_with_line();
    set_profile(&mut s, id, custom());
    for taken in ["lens", "Taper Start", "UNIFORM"] {
        assert!(s.execute("stroke.widthProfile.add", &json!({"name": taken})).is_err(), "{taken}");
    }
    assert!(s.execute("stroke.widthProfile.add", &json!({"name": "  "})).is_err());
    s.execute("stroke.widthProfile.add", &json!({"name": "Mine"})).unwrap();

    // Uniform cannot be deleted by id or label, nor when selected on the stroke.
    s.execute("stroke.set", &json!({"profile": "uniform"})).unwrap();
    assert!(s.execute("stroke.widthProfile.delete", &json!({})).is_err());
    for u in ["uniform", "Uniform", "UNIFORM"] {
        let e = s.execute("stroke.widthProfile.delete", &json!({"name": u})).unwrap_err().to_string();
        assert!(e.contains("Uniform"), "{u}: {e}");
    }

    // Non-uniform built-in profiles CAN be deleted (by name/id or active selection) and restored on Reset.
    assert_eq!(s.execute("stroke.widthProfile.delete", &json!({"name": "Lens"})).unwrap()["deleted"], "lens");
    assert!(!s.profile_entries().any(|e| e.id == "lens"));
    s.execute("stroke.set", &json!({"profile": "pinch"})).unwrap();
    assert_eq!(s.execute("stroke.widthProfile.delete", &json!({})).unwrap()["deleted"], "pinch");
    assert!(!s.profile_entries().any(|e| e.id == "pinch"));
    assert!(s.execute("stroke.widthProfile.delete", &json!({"name": "Lens"})).is_err(), "already deleted");

    assert!(s.execute("stroke.widthProfile.delete", &json!({"name": "Other"})).is_err());
    assert_eq!(s.next_profile_name(), "Width Profile 1");
    assert_eq!(s.execute("stroke.widthProfile.delete", &json!({"name": "Mine"})).unwrap()["deleted"], "Mine");

    // Reset restores all deleted built-ins as well.
    assert!(s.execute("stroke.widthProfile.reset", &json!({})).is_ok());
    assert_eq!(ids(&s.execute("stroke.widthProfile.list", &json!({})).unwrap()), WidthProfile::PRESETS.iter().map(|p| p.id).collect::<Vec<_>>());
}

#[test]
fn saved_profiles_round_trip_with_the_preferences() {
    let (mut s, id) = session_with_line();
    set_profile(&mut s, id, custom());
    s.execute("stroke.widthProfile.add", &json!({"name": "Mine"})).unwrap();
    let json = s.prefs.to_json();
    assert_eq!(json["widthProfiles"][0]["name"], "Mine");
    let back: Prefs = serde_json::from_value(json).unwrap();
    assert_eq!(back, s.prefs);
    // Without saved profiles nothing is written, and older preference files load with none.
    assert!(Prefs::default().to_json().get("widthProfiles").is_none());
    let old: Prefs = serde_json::from_value(json!({"keyboardIncrement": 2})).unwrap();
    assert!(old.width_profiles.is_empty());
    // Setting and resetting other preferences keeps them.
    s.execute("prefs.set", &json!({"key": "keyboardIncrement", "value": 3})).unwrap();
    s.execute("prefs.reset", &json!({})).unwrap();
    assert_eq!(s.prefs.width_profiles.len(), 1);
    // A restarted session (preferences applied from the saved file) lists them again.
    let mut fresh = Session::new();
    fresh.apply_prefs(back);
    assert!(fresh.resolve_profile("Mine").is_some_and(|p| p == Some(custom())));
}

#[test]
fn every_built_in_applies_and_the_params_doc_names_them() {
    let (mut s, id) = session_with_line();
    let spec = command_specs().iter().find(|c| c.id == "stroke.set").unwrap();
    for p in WidthProfile::PRESETS {
        assert!(spec.params.contains(&format!("\"{}\"", p.id)), "{}", p.id);
        s.execute("stroke.set", &json!({"profile": p.id})).unwrap();
        assert_eq!(s.execute("stroke.widthProfile.list", &json!({})).unwrap()["current"], p.id);
        assert_eq!(profile(&s, id).map(|w| w.points), (p.id != "uniform").then(|| p.points.to_vec()));
    }
}

#[test]
fn move_reorders_presets_and_saved_profiles_while_keeping_uniform_pinned() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap();
    s.execute("stroke.set", &json!({"weight": 6.0})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id, "t": 0.35, "left": 12.0, "right": 3.0})).unwrap();
    s.execute("stroke.widthProfile.add", &json!({"name": "Alpha"})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id, "t": 0.7, "left": 2.0, "right": 14.0})).unwrap();
    s.execute("stroke.widthProfile.add", &json!({"name": "Beta"})).unwrap();

    // Uniform cannot be moved, even when named by display label.
    assert!(s.execute("stroke.widthProfile.move", &json!({"name": "uniform", "to": 2})).is_err());
    assert!(s.execute("stroke.widthProfile.move", &json!({"name": "Uniform", "to": 1})).is_err());

    // Moving a built-in ("wave") and a saved profile ("Beta") puts them at exact slots after Uniform.
    s.execute("stroke.widthProfile.move", &json!({"name": "wave", "to": 0})).unwrap();
    s.execute("stroke.widthProfile.move", &json!({"name": "Beta", "to": 0})).unwrap();

    let ids: Vec<String> = s.profile_entries().map(|e| e.id.to_owned()).collect();
    assert_eq!(ids[0], "uniform", "Uniform stays pinned first");
    assert_eq!(ids[1], "Beta", "saved profile moves right after Uniform");
    assert_eq!(ids[2], "wave", "built-in preset moves after Beta");

    // Order survives preferences JSON round-trip.
    let saved_prefs = serde_json::to_string(&s.prefs).unwrap();
    let mut restored = Session::new();
    restored.prefs = serde_json::from_str(&saved_prefs).unwrap();
    let restored_ids: Vec<String> = restored.profile_entries().map(|e| e.id.to_owned()).collect();
    assert_eq!(restored_ids, ids);

    // Reset works even if only built-ins were reordered (no saved profiles).
    let mut built_ins_only = Session::new();
    built_ins_only.execute("stroke.widthProfile.move", &json!({"name": "wave", "to": 0})).unwrap();
    assert!(built_ins_only.execute("stroke.widthProfile.reset", &json!({})).is_ok());
    let default_ids: Vec<String> = built_ins_only.profile_entries().map(|e| e.id.to_owned()).collect();
    assert_eq!(default_ids, vec!["uniform", "lens", "taperStart", "taperEnd", "pinch", "teardrop", "wave"]);
}

#[test]
fn rename_updates_saved_profile_in_place_and_refuses_built_ins() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap();
    s.execute("stroke.set", &json!({"weight": 6.0})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id, "t": 0.35, "left": 12.0, "right": 3.0})).unwrap();
    s.execute("stroke.widthProfile.add", &json!({"name": "Alpha"})).unwrap();
    s.execute("stroke.widthProfile.move", &json!({"name": "Alpha", "to": 1})).unwrap();

    assert!(s.execute("stroke.widthProfile.rename", &json!({"name": "uniform", "to": "Other"})).is_err());
    assert!(s.execute("stroke.widthProfile.rename", &json!({"name": "lens", "to": "Other"})).is_err());
    assert!(s.execute("stroke.widthProfile.rename", &json!({"name": "Alpha", "to": "   "})).is_err());
    assert!(s.execute("stroke.widthProfile.rename", &json!({"name": "Alpha", "to": "Wave"})).is_err());

    s.execute("stroke.widthProfile.rename", &json!({"name": "Alpha", "to": "Renamed"})).unwrap();
    let ids: Vec<String> = s.profile_entries().map(|e| e.id.to_owned()).collect();
    assert_eq!(ids[0], "uniform");
    assert_eq!(ids[2], "Renamed", "renamed profile keeps its custom slot");
}
