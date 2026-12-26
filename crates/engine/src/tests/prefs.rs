//! Preferences: `prefs.get` / `prefs.set` / `prefs.reset` / `prefs.list`.

use serde_json::json;

use crate::cmd::prefscmds::{
    PREF_SPECS, PREFS_FORMAT, ROWLESS_SAMPLES, import_for_build, list_for_build, list_row, set_for_build, spec, unread_warning,
};
use crate::*;

#[test]
fn set_reports_when_tab_title_width_cannot_take_effect() {
    let mut s = Session::new();
    let key = "regularWidthTabTitles";
    for value in [true, false] {
        let params = json!({"values": {"regularWidthTabTitles": value, "showToolTips": false}});
        let result = set_for_build(&mut s, &params, false, false).unwrap();
        let warnings = result["warnings"].as_array().cloned().unwrap_or_default();
        assert_eq!(warnings.len(), 1, "one warning without the face: {result}");
        assert!(warnings[0].as_str().is_some_and(|w| w.contains(key)), "the warning names the preference: {result}");
        assert!(warnings[0].as_str().is_some_and(|w| w.contains("does not change tab titles")), "the warning explains the effect: {result}");
        assert_eq!(result, json!({"regularWidthTabTitles": value, "showToolTips": false, "warnings": warnings}));
        assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(value), "the value is stored all the same");

        let result = set_for_build(&mut s, &params, true, false).unwrap();
        assert_eq!(result, json!({"regularWidthTabTitles": value, "showToolTips": false}), "no warning with the face");
    }
    let other = set_for_build(&mut s, &json!({"key": "showToolTips", "value": true}), false, false).unwrap();
    assert_eq!(other, json!({"showToolTips": true}), "other preferences get no warning without the face");
    let before = s.prefs.to_json();
    // The valid change sorts before the invalid key, so applying entries one at a time would leak it.
    let invalid = json!({"values": {"largeTabs": !s.prefs.large_tabs, "regularWidthTabTitles": "on"}});
    assert!(set_for_build(&mut s, &invalid, false, false).is_err());
    assert_eq!(s.prefs.to_json(), before, "an invalid value changes no preferences");
}

#[test]
fn list_reports_when_tab_title_width_cannot_take_effect() {
    let mut s = Session::new();
    s.prefs.regular_width_tab_titles = true;
    let params = json!({});
    let reply = list_for_build(&mut s, &params, false, false).unwrap();
    let warned: Vec<_> = reply.as_array().unwrap().iter().filter(|row| row.get("warnings").is_some()).collect();
    assert_eq!(warned.len(), 1);
    assert_eq!(warned[0]["key"], json!("regularWidthTabTitles"));
    assert_eq!(warned[0]["value"], json!(true));

    let reply = list_for_build(&mut s, &params, true, false).unwrap();
    let rows = reply.as_array().cloned().unwrap_or_default();
    assert_eq!(rows.len(), PREF_SPECS.len(), "every preference is listed with the face");
    assert!(rows.iter().all(|row| row.get("warnings").is_none()), "no row warns with the face");
}

#[test]
fn import_reports_when_tab_title_width_cannot_take_effect() {
    let mut s = Session::new();
    let key = "regularWidthTabTitles";
    let set_params = json!({"key": key, "value": true});
    let set_reply = set_for_build(&mut Session::new(), &set_params, false, false).unwrap();
    for value in [true, false] {
        let file = json!({"format": PREFS_FORMAT, "version": 1, "prefs": {"regularWidthTabTitles": value}}).to_string();
        let params = json!({"data": file});
        for face_embedded in [false, true] {
            let reply = import_for_build(&mut s, &params, face_embedded, false).unwrap();
            let expected = if value && !face_embedded { json!({"imported": 1, "warnings": set_reply["warnings"]}) } else { json!({"imported": 1}) };
            assert_eq!(reply, expected, "value={value}, face_embedded={face_embedded}");
            assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(value));
        }
    }
    set_for_build(&mut s, &set_params, false, false).unwrap();
    let file = json!({"format": PREFS_FORMAT, "version": 1, "prefs": {"showToolTips": false}}).to_string();
    let reply = import_for_build(&mut s, &json!({"data": file}), false, false).unwrap();
    assert_eq!(reply, json!({"imported": 1}));
    assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(true));

    let before = s.prefs.to_json();
    let file = json!({"format": PREFS_FORMAT, "version": 1, "prefs": {"largeTabs": !s.prefs.large_tabs, "regularWidthTabTitles": "off"}}).to_string();
    assert!(import_for_build(&mut s, &json!({"data": file}), false, false).is_err());
    assert_eq!(s.prefs.to_json(), before, "an invalid value changes no preferences");
}

/// The web build stores the archive preference and explains why it has no effect.
#[test]
fn plugin_zip_archives_warns_only_on_the_web_build() {
    let key = "pluginZipArchives";
    let warning = "pluginZipArchives is stored but has no effect: the web build does not read .zip archives.";
    let file = json!({"format": PREFS_FORMAT, "version": 1, "prefs": {"pluginZipArchives": false}}).to_string();
    for web_build in [true, false] {
        let mut s = Session::new();
        let set = set_for_build(&mut s, &json!({"key": key, "value": true}), true, web_build).unwrap();
        let rows = list_for_build(&mut s, &json!({}), true, web_build).unwrap();
        let row = rows.as_array().unwrap().iter().find(|row| row["key"] == key).unwrap();
        let import = import_for_build(&mut s, &json!({"data": file}), true, web_build).unwrap();
        let expected = web_build.then(|| json!([warning]));
        for reply in [&set, row, &import] {
            assert_eq!(reply.get("warnings"), expected.as_ref());
        }
        assert_eq!(row["value"], json!(true));
        assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(false));
    }
}

/// `prefs.list` names the control or gesture that stands in for a preference's row in the Preferences window and keeps
/// the rest of the row; a preference with a row has no `control`.
#[test]
fn list_names_the_control_of_a_preference_without_a_row() {
    let [at, always] = &ROWLESS_SAMPLES;
    assert_eq!(
        list_row(at, &json!(true)),
        json!({
            "key": "showToolTips", "category": "General", "section": "Options", "label": "Show Tool Tips",
            "kind": "bool", "value": true, "control": "Layers panel menu",
        })
    );
    let row = list_row(always, &json!(12.0));
    assert_eq!(row["control"], json!("Shift+Click with the Pen tool"));
    assert_eq!((&row["kind"], &row["max"], &row["measure"]), (&json!("number"), &json!(1296.0), &json!("general")));

    let list = Session::new().execute("prefs.list", &json!({})).unwrap();
    let row = list.as_array().unwrap().iter().find(|r| r["key"] == "keyboardIncrement").expect("listed");
    assert_eq!(row.get("control"), None);
}

/// Only a preference that nothing reads warns that it has no effect: one with a row or another control does not.
#[test]
fn only_a_preference_replaced_by_a_gesture_warns_that_it_has_no_effect() {
    let [at, always] = &ROWLESS_SAMPLES;
    assert_eq!(unread_warning(always).unwrap(), "cornerRadius is stored but has no effect: Shift+Click with the Pen tool always works.");
    assert_eq!(unread_warning(at), None);
    assert_eq!(unread_warning(spec("cornerRadius").expect("listed")), None);
}

/// The Scissors tool's Shift+Alt cut replaced `scissorsCutWidthProfile`: `prefs.set` stores the value and warns,
/// `prefs.import` stores it without a warning, and `prefs.list` names the gesture.
#[test]
fn the_replaced_scissors_preference_is_stored_and_warns_only_when_set() {
    let mut s = Session::new();
    let key = "scissorsCutWidthProfile";
    let reply = set_for_build(&mut s, &json!({"values": {(key): true, "showToolTips": false}}), true, false).unwrap();
    let warning = "scissorsCutWidthProfile is stored but has no effect: Shift+Alt+Click with the Scissors tool always works.";
    assert_eq!(reply, json!({(key): true, "showToolTips": false, "warnings": [warning]}));
    assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(true));

    let file = json!({"format": PREFS_FORMAT, "version": 1, "prefs": {(key): false}});
    let reply = import_for_build(&mut s, &json!({"data": file.to_string()}), true, false).unwrap();
    assert_eq!(reply, json!({"imported": 1}));
    assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(false));

    let list = s.execute("prefs.list", &json!({})).unwrap();
    let row = list.as_array().unwrap().iter().find(|r| r["key"] == key).expect("listed");
    assert_eq!(row["control"], json!("Shift+Alt+Click with the Scissors tool"));
}
