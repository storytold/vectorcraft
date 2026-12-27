use std::collections::HashSet;

use crate::menus;
use craft::{
    keymap::{Overrides, Trigger},
    menu::shortcuts::JSON_FORMAT,
};
use serde_json::{Value, json};
use vectorcraft_ui_egui::{VectorcraftApp, keymap::stored_key, testing::steps::shortcut_editor::parse_chord};

pub(crate) use vectorcraft_ui_egui::shortcut_editor::*;

mod tests {
    use super::*;

    include!("../../ui-egui/src/tests/support/shortcut_editor/tests.rs");

    /// Direct automation uses the same raw-file bound and a bounded native read when available.
    #[test]
    fn shortcut_import_refuses_oversized_native_json_and_accepts_small_json() {
        let (mut app, _) = app();
        let prefs = serde_json::to_value(&app.session.prefs).unwrap();
        let saved = serde_json::to_value(&app.ui.shortcut_sets).unwrap();
        let requested = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = requested.clone();
        app.services.read = Some(Box::new(|_| panic!("a bounded reader is available")));
        app.services.read_head = Some(Box::new(move |path, cap| {
            seen.set(cap);
            let mut bytes = imported_json();
            if path == "/large.json" {
                bytes.resize(cap, b' ');
            } else if path == "/limit.json" {
                bytes.resize(craft::keymap::MAX_EXPORT_BYTES, b' ');
            }
            Ok(bytes)
        }));
        let error = app.run("shortcuts.import", json!({"path": "/large.json"})).unwrap_err();
        assert_eq!(error, "shortcut set file too large");
        assert_eq!(requested.get(), (craft::keymap::MAX_EXPORT_BYTES + 1).max(vectorcraft_engine::cmd::shortcutset::READ_LIMIT));
        assert_eq!(serde_json::to_value(&app.session.prefs).unwrap(), prefs);
        assert_eq!(serde_json::to_value(&app.ui.shortcut_sets).unwrap(), saved);
        let result = app.run("shortcuts.import", json!({"path": "/small.json"})).unwrap();
        assert_eq!(result["set"], "Studio");
        assert!(app.run("shortcuts.import", json!({"path": "/limit.json"})).is_ok(), "the exact byte limit is allowed");
    }

    /// Loading the settings removes a saved set's mouse-button bindings from the set itself, so the
    /// Keyboard Shortcuts dialog and `shortcuts.export` do not read them either; the set in use stays.
    #[test]
    fn loading_the_settings_drops_mouse_button_bindings_from_saved_sets() {
        let mut ui = crate::state::UiState::default();
        let mut mouse = Overrides::new();
        assert!(mouse.insert(stored_key("edit.undo"), vec!["Shift+MMB".to_string()]));
        assert!(mouse.insert(stored_key("edit.redo"), vec!["Shift+MMB".to_string(), "F5".to_string()]));
        ui.shortcut_sets.save_as("Mouse", mouse, &BUILTINS).unwrap();
        let mut other = Overrides::new();
        assert!(other.insert(stored_key("edit.redo"), vec!["F6".to_string()]));
        ui.shortcut_sets.save_as("Other", other.clone(), &BUILTINS).unwrap();
        let ui = ui.sanitized();
        let sets = &ui.shortcut_sets;
        assert_eq!(sets.active_name(&BUILTINS), "Other");
        let saved = sets.get("Mouse", &BUILTINS).unwrap_or_else(|| panic!("no set Mouse"));
        assert_eq!(saved.get(&stored_key("edit.undo")), None);
        assert_eq!(saved.get(&stored_key("edit.redo")), Some(&["F5".to_string()][..]));
        assert_eq!(sets.get("Other", &BUILTINS), Some(&other));
    }

    /// A tool whose default has a modifier takes that default back after it was cleared; other
    /// modifier shortcuts for it, and its default for another tool, are still refused.
    #[test]
    fn a_tool_takes_back_its_own_default_with_alt() {
        let (mut app, _ctx) = app();
        app.run("shortcuts.set", json!({"id": "tool:quickPen", "shortcut": ""})).unwrap();
        assert_eq!(row(&mut app, "tool:quickPen").unwrap()["shortcut"], Value::Null);
        app.run("shortcuts.set", json!({"id": "tool:quickPen", "shortcut": "Alt+P"})).unwrap();
        assert_eq!(row(&mut app, "tool:quickPen").unwrap()["shortcut"], spelled("Alt+P"));
        for text in ["Alt+Q", "Cmd+P"] {
            assert!(app.run("shortcuts.set", json!({"id": "tool:quickPen", "shortcut": text})).is_err(), "{text}");
        }
        assert!(app.run("shortcuts.set", json!({"id": "tool:pen", "shortcut": "Alt+P", "force": true})).is_err());
        assert_eq!(row(&mut app, "tool:quickPen").unwrap()["shortcut"], spelled("Alt+P"));
    }

    /// `shortcuts.export` writes the set in use as craft-keymap JSON, which `shortcuts.import`
    /// reads back to the same shortcuts; a set in the form earlier versions wrote imports too, and a
    /// file in neither form changes nothing.
    #[test]
    fn export_import_round_trip() {
        let (mut app, _ctx) = app();
        let written = writer(&mut app);
        app.run("shortcuts.set", json!({"id": "tool:pen", "shortcut": "Shift+9"})).unwrap();
        app.run("shortcuts.set", json!({"id": "edit.preferences", "shortcut": ""})).unwrap();
        app.run("shortcuts.export", json!({"path": "/sets/Mine.json"})).unwrap();
        let file: Value = serde_json::from_slice(&written.borrow()[0].1).unwrap();
        assert_eq!(file["format"], JSON_FORMAT);
        app.run("shortcuts.reset", json!({})).unwrap();
        assert_ne!(row(&mut app, "tool:pen").unwrap()["shortcut"], spelled("Shift+9"));
        app.run("shortcuts.import", json!({ "data": file })).unwrap();
        assert_eq!(row(&mut app, "tool:pen").unwrap()["shortcut"], spelled("Shift+9"));
        assert_eq!(row(&mut app, "edit.preferences").unwrap()["shortcut"], Value::Null);
        app.run("shortcuts.reset", json!({})).unwrap();
        let old = json!({"format": "vectorcraft-shortcuts", "version": 1, "set": "Studio", "overrides": {"tool:pen": "Shift+8"}});
        app.run("shortcuts.import", json!({ "data": old })).unwrap();
        assert_eq!(app.ui.shortcut_sets.active(), "Studio");
        assert_eq!(row(&mut app, "tool:pen").unwrap()["shortcut"], spelled("Shift+8"));
        let sets = app.ui.shortcut_sets.clone();
        assert!(app.run("shortcuts.import", json!({"data": {"overrides": {"x": "Cmd+Nope+Q"}}})).is_err());
        assert!(app.run("shortcuts.import", json!({"data": {}})).is_err());
        assert_eq!(app.ui.shortcut_sets, sets);
    }

    /// An item of Type › Change Case is a row of its own, without a default shortcut. Its shortcut survives a save and
    /// load of the settings and an export and import of the set. `shortcuts.list` leaves out the command without a case,
    /// and a case no item has is refused (#14628).
    #[test]
    fn a_change_case_item_keeps_its_shortcut_in_the_settings_and_an_exported_set() {
        let (mut app, _ctx) = app();
        let written = writer(&mut app);
        let (upper, chord) = (r#"type.changeCase {"case":"upper"}"#, "Cmd+Alt+Shift+F10");
        let listed = row(&mut app, upper).unwrap();
        assert_eq!((&listed["group"], &listed["label"]), (&json!("Type › Change Case"), &json!("UPPERCASE")));
        assert_eq!((&listed["shortcut"], &listed["default"]), (&Value::Null, &Value::Null));
        app.run("shortcuts.set", json!({"id": upper, "shortcut": chord})).unwrap();

        let saved = serde_json::to_value(&app.ui).unwrap();
        let loaded = serde_json::from_value::<crate::state::UiState>(saved).unwrap().sanitized();
        let texts = loaded.shortcut_sets.active_overrides(&BUILTINS).get(upper).map(<[String]>::to_vec);
        assert_eq!(texts, Some(vec![spelled(chord)]));

        app.run("shortcuts.export", json!({"path": "/sets/Case.json"})).unwrap();
        let file: Value = serde_json::from_slice(&written.borrow()[0].1).unwrap();
        app.run("shortcuts.reset", json!({})).unwrap();
        assert_eq!(row(&mut app, upper).unwrap()["shortcut"], Value::Null);
        app.run("shortcuts.import", json!({ "data": file })).unwrap();
        assert_eq!(row(&mut app, upper).unwrap()["shortcut"], spelled(chord));
        assert_eq!(row(&mut app, r#"type.changeCase {"case":"lower"}"#).unwrap()["shortcut"], Value::Null);

        assert!(row(&mut app, "type.changeCase").is_none(), "the command needs a case");
        let weird = r#"type.changeCase {"case":"weird"}"#;
        let refused = app.run("shortcuts.set", json!({"id": weird, "shortcut": "Cmd+Alt+Shift+F11"}));
        assert_eq!(refused, Err(format!("unknown tool or command `{weird}`")));
    }

    /// A menu item with params of its own is a row with its menu path and label and no default shortcut, whether its
    /// params are a number, a word or several, and its shortcut survives an export and import of the set.
    #[test]
    fn a_menu_item_with_params_of_its_own_has_a_row() {
        let (mut app, _ctx) = app();
        let written = writer(&mut app);
        for (key, group, label) in [
            (r#"type.pathOptions {"effect":"skew"}"#, "Type › Type on a Path", "Skew"),
            (r#"ui.recolorDialog {"colors":1,"preset":true}"#, "Edit › Edit Colors › Recolor with Preset", "1 Color Job…"),
        ] {
            let listed = row(&mut app, key).unwrap_or_else(|| panic!("{key} has a row"));
            assert_eq!((&listed["group"], &listed["label"]), (&json!(group), &json!(label)));
            assert_eq!((&listed["shortcut"], &listed["default"]), (&Value::Null, &Value::Null), "{key}");
        }

        let (angle, chord) = (r#"view.rotate {"angle":15.0}"#, "Cmd+Alt+Shift+F10");
        app.run("shortcuts.set", json!({"id": angle, "shortcut": chord})).unwrap();
        app.run("shortcuts.export", json!({"path": "/sets/Rotate.json"})).unwrap();
        let file: Value = serde_json::from_slice(&written.borrow()[0].1).unwrap();
        app.run("shortcuts.reset", json!({})).unwrap();
        assert_eq!(row(&mut app, angle).unwrap()["shortcut"], Value::Null);
        app.run("shortcuts.import", json!({ "data": file })).unwrap();
        assert_eq!(row(&mut app, angle).unwrap()["shortcut"], spelled(chord));

        let no_item = r#"view.rotate {"angle":17.0}"#;
        let refused = app.run("shortcuts.set", json!({"id": no_item, "shortcut": "Cmd+Alt+Shift+F11"}));
        assert_eq!(refused, Err(format!("unknown tool or command `{no_item}`")));
    }

    /// `shortcuts.exportText` writes the set in use with its name, and a path that can't be
    /// written or isn't a string gives an error and writes nothing.
    #[test]
    fn export_text_command_writes_the_sets_name_and_rejects_a_bad_path() {
        let (mut app, _ctx) = app();
        let written = writer(&mut app);
        let old = json!({"format": "vectorcraft-shortcuts", "version": 1, "set": "Studio", "overrides": {}});
        app.run("shortcuts.import", json!({ "data": old })).unwrap();
        assert_eq!(app.run("shortcuts.exportText", json!({"path": "/sets/Studio.txt"})), Ok(json!({"path": "/sets/Studio.txt"})));
        assert_eq!(
            app.run("shortcuts.exportText", json!({"path": "/missing/dir/Studio.txt"})),
            Err("can't write /missing/dir/Studio.txt".to_string())
        );
        assert_eq!(app.run("shortcuts.exportText", json!({"path": 5})), Err("`path` must be a string".to_string()));
        let files = written.borrow();
        let [(path, text)] = files.as_slice() else { panic!("{} files", files.len()) };
        assert_eq!(path, "/sets/Studio.txt");
        let text = String::from_utf8_lossy(text);
        assert!(text.lines().next().is_some_and(|title| title.contains("Studio")), "{text}");
    }

    /// `format` picks the file: text (the default) or the PDF sheet. A given path is written as
    /// text whatever its extension, and a bad `format` or `pageSize` is an error that writes nothing.
    #[test]
    fn export_text_command_writes_text_or_a_sheet() {
        let (mut app, _ctx) = app();
        let written = writer(&mut app);
        let files = with_steady_plugins(|| {
            written.borrow_mut().clear();
            app.run("shortcuts.exportText", json!({"path": "/a/plain.txt"})).unwrap();
            app.run("shortcuts.exportText", json!({"path": "/a/named.txt", "format": "text"})).unwrap();
            app.run("shortcuts.exportText", json!({"path": "/a/as-text.pdf"})).unwrap();
            app.run("shortcuts.exportText", json!({"path": "/a/sheet.pdf", "format": "sheet", "pageSize": "a4"})).unwrap();
            app.run("shortcuts.exportText", json!({"path": "/a/sheet.txt", "format": "sheet"})).unwrap();
            written.borrow().clone()
        });
        let [plain, named, as_text, sheet, sheet_as_named] = files.as_slice() else { panic!("{} files", files.len()) };
        for f in [named, as_text] {
            assert_eq!(f.1, plain.1, "{}", f.0);
        }
        assert!(!plain.1.starts_with(b"%PDF-"), "the text is no PDF");
        assert!(sheet.1.starts_with(b"%PDF-"), "{}", sheet.0);
        assert_eq!(sheet_as_named.0, "/a/sheet.txt", "a path is written as given");
        assert!(sheet_as_named.1.starts_with(b"%PDF-"));
        written.borrow_mut().clear();
        let mut err = |p: Value| app.run("shortcuts.exportText", p);
        assert_eq!(err(json!({"path": "/a/x", "format": "xlsx"})), Err("`format` must be one of text, sheet, csv".to_string()));
        assert_eq!(err(json!({"path": "/a/x", "format": "Sheet"})), Err("`format` must be one of text, sheet, csv".to_string()));
        assert_eq!(err(json!({"path": "/a/x", "format": 3})), Err("`format` must be a string".to_string()));
        assert_eq!(err(json!({"path": "/a/x", "pageSize": "legal"})), Err("`pageSize` must be one of letter, a4".to_string()));
        assert_eq!(err(json!({"path": "/a/x", "pageSize": "A4"})), Err("`pageSize` must be one of letter, a4".to_string()));
        assert!(written.borrow().is_empty());
    }

    /// Without a path, a file writer or a download, `shortcuts.exportText` returns the file: the
    /// text file under `text` and the sheet as base64 under `pdf`.
    #[test]
    fn export_text_without_a_file_returns_it() {
        let (mut app, _ctx) = app();
        let (text, sheet) =
            with_steady_plugins(|| (app.run("shortcuts.exportText", json!({})), app.run("shortcuts.exportText", json!({"format": "sheet"}))));
        let text = text.unwrap();
        assert!(text["text"].as_str().is_some_and(|t| !t.is_empty()), "{text}");
        let sheet = sheet.unwrap();
        // "%PDF-" in base64.
        assert!(sheet["pdf"].as_str().unwrap_or_default().starts_with("JVBERi0"), "{}", sheet.to_string().len());
    }

    #[test]
    fn entries_cover_tools_and_menu_commands() {
        assert!(entries().iter().any(|e| e.key == "tool:selection"));
        assert!(entries().iter().any(|e| e.key == "edit.preferences"));
        assert!(entries().iter().any(|e| e.key == "edit.undo"));
        let mut seen = HashSet::new();
        assert!(entries().iter().all(|e| seen.insert(e.key.clone())), "duplicate entries");
    }

    #[test]
    fn duplicate_can_be_given_a_shortcut() {
        // Duplicate has no default chord (#1539): it must still be listed so one can be set.
        assert_eq!(entry("edit.duplicate").as_ref().map(|e| e.group.as_str()), Some("Edit"));
        let (mut app, _ctx) = app();
        app.run("shortcuts.set", json!({"id": "edit.duplicate", "shortcut": "Cmd+Alt+Shift+F8"})).unwrap();
        assert_eq!(row(&mut app, "edit.duplicate").unwrap()["shortcut"], spelled("Cmd+Alt+Shift+F8"));
    }

    /// #2991: Enter Isolation Mode has no default key but runs on the selection, so it belongs in
    /// Edit › Keyboard Shortcuts.
    #[test]
    fn enter_isolation_mode_command_is_listed_and_assignable() {
        let e = entry("object.isolate").expect("listed");
        assert_eq!((e.label.as_str(), e.group.as_str(), e.is_tool), ("Enter Isolation Mode", "Object", false));
        assert_eq!(default_of("object.isolate"), None);
        let (mut app, _ctx) = app();
        app.run("shortcuts.set", json!({"id": "object.isolate", "shortcut": "Cmd+Alt+Shift+F11", "force": true})).unwrap();
        assert_eq!(row(&mut app, "object.isolate").unwrap()["shortcut"], spelled("Cmd+Alt+Shift+F11"));
    }

    /// `shortcuts.set`, `shortcuts.list` and `shortcuts.preset` reject a supplied param of the wrong
    /// type with an error naming it, and change nothing; an omitted or null param keeps its default.
    #[test]
    fn shortcut_commands_reject_a_param_of_the_wrong_type() {
        let (mut app, _ctx) = app();
        let sets = app.ui.shortcut_sets.clone();
        for (id, p, err) in [
            ("shortcuts.set", json!({"id": 5, "shortcut": "Cmd+Alt+Shift+F11"}), "`id` must be a string"),
            ("shortcuts.set", json!({"id": "object.isolate", "shortcut": 7}), "`shortcut` must be a string"),
            ("shortcuts.set", json!({"id": "object.isolate", "shortcut": "Cmd+Alt+Shift+F11", "force": "yes"}), "`force` must be true or false"),
            ("shortcuts.list", json!({"query": 5}), "`query` must be a string"),
            ("shortcuts.preset", json!({"name": true}), "`name` must be a string"),
        ] {
            assert_eq!(app.run(id, p.clone()), Err(err.to_string()), "{id} {p}");
            assert_eq!(app.ui.shortcut_sets, sets, "{id} {p}");
        }
        let (all, null_query) =
            with_steady_plugins(|| (app.run("shortcuts.list", json!({})).unwrap(), app.run("shortcuts.list", json!({"query": null}))));
        assert_eq!(null_query, Ok(all));
        let r = app.run("shortcuts.set", json!({"id": "object.isolate", "shortcut": "Cmd+Alt+Shift+F11", "force": null})).unwrap();
        assert_eq!(r["shortcut"], spelled("Cmd+Alt+Shift+F11"));
        assert!(app.run("shortcuts.preset", json!({"name": null})).unwrap_err().starts_with("unknown preset"));
    }

    /// `shortcuts.set {hold}` writes a `Hold X` binding beside the entry's shortcut, which it leaves
    /// alone; `shortcuts.list` reports both; Use Default (`shortcut: null`) and a new shortcut keep
    /// the hold, and an empty or null hold removes it.
    #[test]
    fn a_hold_shortcut_is_kept_apart_from_the_shortcut() {
        let (mut app, _ctx) = app();
        let before = row(&mut app, "paint.swap").unwrap()["shortcut"].clone();
        let r = app.run("shortcuts.set", json!({"id": "paint.swap", "hold": "x"})).unwrap();
        assert_eq!((r["hold"].clone(), r["shortcut"].clone()), (json!(spelled("X")), before.clone()));
        let saved = app.ui.shortcut_sets.active_overrides(&BUILTINS).get("paint.swap").map(<[String]>::to_vec).unwrap_or_default();
        assert!(saved.iter().any(|t| Trigger::parse(t).is_ok_and(|t| t.is_hold())), "{saved:?}");
        let hold = |app: &mut VectorcraftApp| row(app, "paint.swap").unwrap()["hold"].clone();
        assert_eq!(hold(&mut app), json!(spelled("X")));
        app.run("shortcuts.set", json!({"id": "paint.swap", "shortcut": null})).unwrap();
        assert_eq!(
            (hold(&mut app), row(&mut app, "paint.swap").unwrap()["shortcut"].clone()),
            (json!(spelled("X")), before),
            "Use Default keeps the hold"
        );
        app.run("shortcuts.set", json!({"id": "paint.swap", "shortcut": "Cmd+Alt+Shift+F9"})).unwrap();
        assert_eq!(hold(&mut app), json!(spelled("X")), "a new shortcut keeps the hold");
        app.run("shortcuts.set", json!({"id": "paint.swap", "hold": ""})).unwrap();
        assert_eq!(hold(&mut app), Value::Null, "an empty hold removes it");
        app.run("shortcuts.set", json!({"id": "paint.swap", "hold": "Shift+1"})).unwrap();
        app.run("shortcuts.set", json!({"id": "paint.swap", "hold": null})).unwrap();
        assert_eq!(hold(&mut app), Value::Null, "a null hold removes it");
    }

    /// A hold shortcut is a key that types a character, alone or with Alt, Shift or both; other keys,
    /// a clash without `force` and a hold that is not a string are refused and change nothing.
    #[test]
    fn hold_shortcuts_refuse_keys_that_cannot_wait() {
        let (mut app, _ctx) = app();
        let sets = app.ui.shortcut_sets.clone();
        for bad in ["Space", "Shift+Space", "~", "Shift+~", "Cmd+X", "Ctrl+X", "Cmd+Alt+X", "Left", "F5", "Enter", "Delete"] {
            let r = app.run("shortcuts.set", json!({"id": "paint.swap", "hold": bad}));
            assert!(r.is_err(), "{bad}: {r:?}");
        }
        for good in ["Alt+X", "Alt+Shift+X"] {
            let (mut fresh, _ctx) = self::app();
            let r = fresh.run("shortcuts.set", json!({"id": "paint.swap", "hold": good}));
            assert!(r.is_ok(), "{good}: {r:?}");
        }
        assert_eq!(app.run("shortcuts.set", json!({"id": "paint.swap", "hold": 5})), Err("`hold` must be a string".to_string()));
        assert_eq!(app.ui.shortcut_sets, sets);
        app.run("shortcuts.set", json!({"id": "paint.swap", "hold": "Shift+X"})).unwrap();
        let sets = app.ui.shortcut_sets.clone();
        assert!(app.run("shortcuts.set", json!({"id": "select.none", "hold": "Shift+X"})).is_err(), "a clash without force");
        // A refused hold leaves the shortcut given with it unchanged too.
        let r = app.run("shortcuts.set", json!({"id": "select.none", "shortcut": "Cmd+Alt+Shift+F9", "hold": "Shift+X"}));
        assert!(r.is_err());
        assert_eq!(app.ui.shortcut_sets, sets);
        let r = app.run("shortcuts.set", json!({"id": "select.none", "hold": "Shift+X", "force": true})).unwrap();
        assert_eq!(r["removedFrom"], json!(["paint.swap"]));
        assert_eq!(row(&mut app, "paint.swap").unwrap()["hold"], Value::Null);
    }

    /// Hold shortcuts survive both files: an old file's `holds` import as `Hold X` bindings, and
    /// the export writes them back.
    #[test]
    fn hold_shortcuts_export_and_import() {
        let (mut app, _ctx) = app();
        let written = writer(&mut app);
        let old = json!({"format": "vectorcraft-shortcuts", "version": 1, "set": "Studio", "overrides": {}, "holds": {"paint.swap": "X"}});
        app.run("shortcuts.import", json!({ "data": old })).unwrap();
        assert_eq!(row(&mut app, "paint.swap").unwrap()["hold"], spelled("X"));
        app.run("shortcuts.export", json!({"path": "/sets/Studio.json"})).unwrap();
        let file: Value = serde_json::from_slice(&written.borrow()[0].1).unwrap();
        app.run("shortcuts.reset", json!({})).unwrap();
        assert_eq!(row(&mut app, "paint.swap").unwrap()["hold"], Value::Null);
        app.run("shortcuts.import", json!({ "data": file })).unwrap();
        assert_eq!(row(&mut app, "paint.swap").unwrap()["hold"], spelled("X"));
    }

    /// Export Text…'s shortcut sheet and CSV file list a hold shortcut only while Hold Shortcuts is
    /// on, after the row's shortcuts.
    #[test]
    fn the_sheet_and_csv_list_hold_shortcuts_while_they_act() {
        let (mut app, _ctx) = app();
        let written = writer(&mut app);
        app.run("shortcuts.set", json!({"id": "paint.swap", "hold": "X"})).unwrap();
        let hold = format!("{} {}", tl!("Hold"), parse_chord("X").unwrap().display(crate::keymap::platform()));
        let files = with_steady_plugins(|| {
            written.borrow_mut().clear();
            for on in [false, false, true] {
                app.run("prefs.set", json!({"key": "holdShortcuts", "value": on})).unwrap();
                app.run("shortcuts.exportText", json!({"path": "/a.csv", "format": "csv"})).unwrap();
                app.run("shortcuts.exportText", json!({"path": "/a.pdf", "format": "sheet"})).unwrap();
            }
            app.run("prefs.set", json!({"key": "holdShortcuts", "value": false})).unwrap();
            written.borrow().clone()
        });
        let [(_, csv_off), (_, sheet_off), _, (_, sheet_off_again), (_, csv_on), (_, sheet_on)] = files.as_slice() else {
            panic!("{} files", files.len())
        };
        let (csv_off, csv_on) = (String::from_utf8_lossy(csv_off), String::from_utf8_lossy(csv_on));
        assert!(!csv_off.contains(&hold), "off, the CSV file lists no hold");
        assert!(csv_on.contains(&hold), "on, the CSV file lists it");
        // The writer stamps each file with the clock: its dates and its ID (fixed width), which differ
        // between two exports a second apart. The rest of the file is the same each time.
        let unstamped = |pdf: &[u8]| {
            let mut b: Vec<u8> = pdf.iter().map(|&c| if c.is_ascii_digit() { b'0' } else { c }).collect();
            for key in [&b"InstanceID>"[..], b"DocumentID>", b"/ID["] {
                let mut at = 0;
                while let Some(i) = b[at..].windows(key.len()).position(|w| w == key) {
                    let start = at + i + key.len();
                    let end = b[start..].iter().position(|&c| c == b'<' || c == b']').map_or(b.len(), |e| start + e);
                    b[start..end].fill(b'?');
                    at = end;
                }
            }
            b
        };
        assert_eq!(unstamped(sheet_off), unstamped(sheet_off_again), "the sheet is the same each time");
        assert_ne!(unstamped(sheet_off), unstamped(sheet_on), "on, the sheet lists the hold");
    }
}
