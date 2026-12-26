//! Tests for Set Fold Angle: a fold line's own angle, where it is kept, and how the fold uses it.

use crate::*;
use serde_json::{Value, json};

include!("../../../../../../engine/src/tests/support/cmd/addons/packaging/angle/tests.rs");

/// Whether panel `p` of a fold is the tray's top wall (y 100 to 140): the middle of the bounds of
/// its outline's points (absolute moves and lines only) is above the base.
fn top_wall(p: &Value) -> bool {
    let d = p["outline"].as_str().unwrap();
    let parts = d.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'));
    let n: Vec<f64> = parts.filter(|t| !t.is_empty()).map(|t| t.parse().unwrap()).collect();
    let ys = n.iter().skip(1).step_by(2).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &t| (lo.min(t), hi.max(t)));
    (ys.0 + ys.1) / 2.0 < 140.0
}

fn vector(v: &Value) -> [f64; 3] {
    let a = v.as_array().unwrap();
    [a[0].as_f64().unwrap(), a[1].as_f64().unwrap(), a[2].as_f64().unwrap()]
}

#[test]
fn a_crease_named_in_ids_is_set_after_the_menu_found_none_in_the_selection() {
    let mut s = session();
    let (outline, creases) = tray(&mut s);
    s.execute("select.set", &json!({"ids": [outline]})).unwrap();
    assert!((find_command(SET).unwrap().enabled)(&s).is_err(), "a cut line does not fold");
    let r = s.execute(SET, &json!({"angle": 30, "ids": [creases[0]]})).unwrap();
    assert_eq!(r["changed"].as_u64(), Some(1), "{r}");
    assert!((find_command(SET).unwrap().enabled)(&s).is_err(), "the selection is still the cut line");
}

#[test]
fn the_selection_s_fold_angles_count_a_crease_and_its_selected_group_once() {
    let mut s = session();
    let (_, creases) = tray(&mut s);
    s.execute(SET, &json!({"angle": 45, "ids": [creases[0]]})).unwrap();
    s.execute("select.set", &json!({"ids": [creases[0], creases[1]]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0].0;
    s.execute("select.set", &json!({"ids": [group, creases[0]]})).unwrap();
    let f = crate::cmd::selection_fold_angles(&s);
    assert_eq!((f.lines, f.angle, f.own), (2, None, 1), "{f:?}");
}

#[test]
fn a_tray_wall_with_its_own_angle_stands_at_that_angle() {
    let mut s = session();
    let (_, creases) = tray(&mut s);
    // The top wall (y 100 to 140) folds at 45°.
    s.execute(SET, &json!({"angle": 45, "ids": [creases[0]]})).unwrap();
    let r = s.execute("addon.packaging.fold", &json!({})).unwrap();
    let base = r["base"].as_u64().unwrap() as usize;
    let mut angles: Vec<f64> = r["hinges"].as_array().unwrap().iter().map(|h| h["angle"].as_f64().unwrap()).collect();
    angles.sort_by(f64::total_cmp);
    assert_eq!(angles, [45.0, 90.0, 90.0, 90.0]);
    for (i, p) in r["panels"].as_array().unwrap().iter().enumerate().filter(|(i, _)| *i != base) {
        let z = vector(&p["frame"]["z"]);
        let top = top_wall(p);
        let tilt = if top { std::f64::consts::FRAC_1_SQRT_2 } else { 0.0 };
        assert!((z[2] - tilt).abs() < 1e-9, "panel {i}: {p}");
    }
}

#[test]
fn a_negative_angle_folds_a_crease_toward_the_print() {
    let mut s = session();
    let (_, creases) = tray(&mut s);
    s.execute(SET, &json!({"angle": -90, "ids": [creases[0]]})).unwrap();
    let r = s.execute("addon.packaging.fold", &json!({})).unwrap();
    let base = r["base"].as_u64().unwrap() as usize;
    let mut up = 0;
    for p in r["panels"].as_array().unwrap().iter().enumerate().filter(|(i, _)| *i != base).map(|(_, p)| p) {
        // The top wall folds toward the print, so its printed side faces back over the base
        // (toward -y in the y-up frame); the other walls stand square to the base as before.
        let top = top_wall(p);
        let z = vector(&p["frame"]["z"]);
        if top {
            assert!((z[1] + 1.0).abs() < 1e-9, "the top wall's print faces the base: {p}");
            up += 1;
        } else {
            assert!(z[2].abs() < 1e-9, "{p}");
        }
    }
    assert_eq!(up, 1);
}

#[test]
fn roles_reports_the_angle_the_selected_fold_lines_share() {
    let mut s = session();
    let (outline, creases) = tray(&mut s);
    let r = s.execute("addon.packaging.roles", &json!({"ids": [creases[0], creases[1]]})).unwrap();
    assert_eq!((r["foldAngle"].as_f64(), r["ownAngles"].as_u64()), (Some(90.0), Some(0)), "the role's angle: {r}");
    s.execute(SET, &json!({"angle": 30, "ids": [creases[0]]})).unwrap();
    let r = s.execute("addon.packaging.roles", &json!({"ids": [creases[0], creases[1]]})).unwrap();
    assert_eq!((r["foldAngle"].clone(), r["ownAngles"].as_u64()), (Value::Null, Some(1)), "they differ: {r}");
    let r = s.execute("addon.packaging.roles", &json!({"ids": [creases[0], outline]})).unwrap();
    assert_eq!((r["foldAngle"].as_f64(), r["ownAngles"].as_u64()), (Some(30.0), Some(1)), "a cut line has no angle: {r}");
    let r = s.execute("addon.packaging.roles", &json!({"ids": [outline]})).unwrap();
    assert!(r["foldAngle"].is_null(), "{r}");
    // A partial cut folds at -90° unless it has an angle of its own.
    role(&mut s, "partialCut", &[creases[2]]);
    let r = s.execute("addon.packaging.roles", &json!({"ids": [creases[2]]})).unwrap();
    assert_eq!((r["foldAngle"].as_f64(), r["foldLines"].as_u64()), (Some(-90.0), Some(1)), "{r}");
}
