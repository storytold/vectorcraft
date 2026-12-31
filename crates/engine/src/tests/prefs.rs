//! Preferences: `prefs.get` / `prefs.set` / `prefs.reset` / `prefs.list`.

use serde_json::{Value, json};

use super::{in_own_process, session};
use crate::cmd::prefscmds::{
    PREF_SPECS, PREFS_FORMAT, ROWLESS_SAMPLES, SavedPrefs, import_for_build, list_for_build, list_row, set_for_build, spec, unread_warning,
};
use crate::*;

#[test]
fn linux_global_menu_defaults_off_and_round_trips() {
    let key = "linuxGlobalMenu";
    let legacy: Prefs = serde_json::from_value(json!({"menuToggleCheckmarks": false})).unwrap();
    assert!(!legacy.linux_global_menu);
    assert_eq!(legacy.to_json()[key], json!(false));

    let mut s = Session::new();
    assert!(!s.prefs.linux_global_menu);
    assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(false));
    s.execute("prefs.set", &json!({"key": key, "value": true})).unwrap();
    let saved: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert!(saved.linux_global_menu);
    s.execute("prefs.reset", &json!({"category": "User Interface"})).unwrap();
    assert!(!s.prefs.linux_global_menu);
}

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

/// A batch whose step fails or panics puts back the preferences its `prefs.reset` and `prefs.set` steps changed, with
/// the guide lock and the tool that follow them, and lists none of its resets. A batch that ends keeps them all.
#[test]
fn a_failed_batch_puts_back_the_preferences() {
    let changes = [
        json!({"command": "prefs.reset", "params": {}}),
        json!({"command": "prefs.set", "params": {"values": {"cornerRadius": 30, "lockGuidesByDefault": true}}}),
    ];
    let batch = |discard: bool, end: &[Value]| {
        let steps = [&changes[..], end].concat();
        json!({"discard": discard, "commands": steps})
    };
    let prepared = || {
        let mut s = session();
        s.select_tool("roundedRectangle", ViewInfo::default()).unwrap();
        s.execute("prefs.set", &json!({"values": {"keyboardIncrement": 7, "cornerRadius": 20}})).unwrap();
        s.execute("prefs.reset", &json!({"category": "Type"})).unwrap();
        s
    };
    let fails = json!({"command": "select.set", "params": {"ids": [999_999]}});
    let panics = json!({"command": "view.capsLock", "params": {}});
    for (discard, end) in [(false, &fails), (true, &fails), (false, &panics), (true, &panics)] {
        let mut s = prepared();
        let before = s.prefs.clone();
        if end == &panics {
            crate::cmd::PANIC_IN.set(Some("view.capsLock"));
        }
        s.execute("command.batch", &batch(discard, std::slice::from_ref(end))).unwrap_err();
        let case = format!("discard: {discard}, last step: {end}");
        assert_eq!(s.prefs, before, "{case}");
        assert_eq!(s.tool_options()["cornerRadius"], json!(20.0), "{case}");
        assert!(!s.menu.guides_locked, "{case}");
        assert_eq!(s.take_prefs_resets(), [Some("Type")], "{case}: only the reset before the batch is listed");
    }

    let mut s = prepared();
    s.execute("command.batch", &batch(false, &[])).unwrap();
    assert_eq!((s.prefs.keyboard_increment, s.prefs.corner_radius, s.menu.guides_locked), (1.0, 30.0, true));
    assert_eq!(s.take_prefs_resets(), [Some("Type"), None]);
}

/// Taking the preferences back leaves the hyphenation exceptions and the Additional Fonts Folder that another session
/// set after this one did.
#[test]
fn preferences_taken_back_leave_the_type_settings_another_session_set_since() {
    // Both are the whole process's: other tests lay out type through them.
    if !in_own_process("tests::prefs::preferences_taken_back_leave_the_type_settings_another_session_set_since") {
        return;
    }
    let (theirs, own) = (crate::tests_links::Folder::new("since-fonts-theirs"), crate::tests_links::Folder::new("since-fonts-own"));
    let set = |s: &mut Session, exceptions: &str, folder: &std::path::Path| {
        let values = json!({"hyphenationExceptions": exceptions, "fontsFolder": folder.display().to_string()});
        s.execute("prefs.set", &json!({ "values": values })).unwrap();
    };
    let (mut s, mut other) = (session(), session());
    let saved = SavedPrefs::of(&s);
    set(&mut s, "ty-pog", &own.0);
    set(&mut other, "hap-pen", &theirs.0);
    saved.restore(&mut s);
    assert_eq!((s.prefs.hyphenation_exceptions.as_str(), s.prefs.fonts_folder.as_str()), ("", ""));
    assert_eq!(vectorcraft_text::hyphenation_exceptions(), "hap-pen");
    assert_eq!(vectorcraft_text::user_font_dirs(), std::slice::from_ref(&theirs.0));
}

/// Two sessions that both set the process-wide settings and both take their preferences back leave them as they were
/// before either, whichever goes back first.
#[test]
fn settings_put_back_can_be_taken_back_by_the_session_that_set_them() {
    // All are the whole process's: other tests lay out type, outline strokes and render through them.
    if !in_own_process("tests::prefs::settings_put_back_can_be_taken_back_by_the_session_that_set_them") {
        return;
    }
    let (first, second) = (crate::tests_links::Folder::new("nested-fonts-first"), crate::tests_links::Folder::new("nested-fonts-second"));
    let set = |s: &mut Session, exceptions: &str, folder: &std::path::Path, trims: bool, threads: u32| {
        let values = json!({
            "hyphenationExceptions": exceptions,
            "fontsFolder": folder.display().to_string(),
            "trimInnerStrokeLobes": trims,
            "renderThreads": threads,
        });
        s.execute("prefs.set", &json!({ "values": values })).unwrap();
    };
    let now = || {
        (
            vectorcraft_text::hyphenation_exceptions(),
            vectorcraft_text::user_font_dirs(),
            vectorcraft_render::effects::stroke::trims_inner_lobes_globally(),
            vectorcraft_render::default_threads_override(),
        )
    };
    for outer_goes_first in [false, true] {
        let (mut outer, mut inner) = (session(), session());
        let before = now();
        let saved_outer = SavedPrefs::of(&outer);
        set(&mut outer, "ty-pog", &first.0, true, 1);
        let of_outer = now();
        let saved_inner = SavedPrefs::of(&inner);
        set(&mut inner, "hap-pen", &second.0, false, 2);
        let of_inner = now();
        if outer_goes_first {
            saved_outer.restore(&mut outer);
            assert_eq!(now(), of_inner, "the later settings stay");
            saved_inner.restore(&mut inner);
        } else {
            saved_inner.restore(&mut inner);
            assert_eq!(now(), of_outer);
            saved_outer.restore(&mut outer);
        }
        assert_eq!(now(), before, "the outer one goes first: {outer_goes_first}");
    }
}

/// Taking the preferences back leaves the stroke trimming and the render thread count that another session set after
/// this one did, also when it set the same values.
#[test]
fn preferences_taken_back_leave_what_another_session_set_since() {
    // Both are the whole process's.
    if !in_own_process("tests::prefs::preferences_taken_back_leave_what_another_session_set_since") {
        return;
    }
    let trims = vectorcraft_render::effects::stroke::trims_inner_lobes_globally;
    let threads = vectorcraft_render::default_threads_override;
    let set = |s: &mut Session, trim: bool, threads: i32| {
        s.execute("prefs.set", &json!({"values": {"trimInnerStrokeLobes": trim, "renderThreads": threads}})).unwrap();
    };
    let (mut s, mut other) = (session(), session());
    let saved = SavedPrefs::of(&s);
    set(&mut s, true, 3);
    set(&mut other, true, 3);
    saved.restore(&mut s);
    assert_eq!((trims(), threads()), (true, Some(3)), "the other session's writes stay");

    // Preferences taken back inside others that are taken back too: what the inner ones put back is this session's.
    let outer = SavedPrefs::of(&s);
    set(&mut s, false, 4);
    let inner = SavedPrefs::of(&s);
    set(&mut s, true, 5);
    inner.restore(&mut s);
    assert_eq!((trims(), threads()), (false, Some(4)));
    outer.restore(&mut s);
    assert_eq!((trims(), threads()), (true, Some(3)));
}
