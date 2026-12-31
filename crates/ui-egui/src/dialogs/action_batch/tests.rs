use craft::automation::actions::{Action, ActionStep};
use craft::ui::contract::Role;
use craft::ui::dialog::StackDialog as _;
use egui::{Key, Modifiers};
use vectorcraft_engine::Session;

use super::*;
use crate::dialogs::actions::pump;
use crate::tests::panel_harness::Panel;
use crate::{VectorcraftApp, file_asks};
use serde_json::{Value, json};

/// An app with one set holding `steps` as the action "Draw", and a window to show dialogs in.
fn app_with(steps: Vec<ActionStep>) -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.ui.actions = Default::default();
    app.ui.actions.push(Action { set: Some("Test".into()), ..Action::new("Draw", steps) }).unwrap();
    app
}

/// Sets the open dialog's fields as `ui.dialog.set` does.
fn set_fields(app: &VectorcraftApp, fields: &[(&str, Value)]) {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|host| {
        for (field, value) in fields {
            host.get_mut::<BatchDialog>().unwrap().set_json_field(&ctx, field, value.clone()).unwrap();
        }
    });
}

#[test]
fn batch_folder_answers_belong_to_the_dialog_that_asked() {
    let step = ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    let mut app = app_with(vec![step]);
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let dialogs = app.dialogs().unwrap();
    let request_folders = |app: &mut VectorcraftApp| {
        dialogs.with(|host| host.get_mut::<BatchDialog>().unwrap().asked.extend([BatchPath::Source, BatchPath::Destination]));
        pump(app, &ctx);
    };
    let folders = || {
        dialogs.with(|host| {
            let fields = host.get::<BatchDialog>().unwrap().fields();
            (fields.folder.clone(), fields.destination_folder.clone())
        })
    };
    let answer = |app: &mut VectorcraftApp, source: &str, destination: &str| {
        picker.answer(&[destination]);
        picker.answer(&[source]);
        file_asks::poll(app);
    };

    open(&mut app, 0, 0).unwrap();
    request_folders(&mut app);
    assert_eq!(picker.requests().len(), 2);
    dialogs.with(|host| host.cancel::<BatchDialog>(&ctx));
    open(&mut app, 0, 0).unwrap();
    set_fields(&app, &[("folder", json!("new-source")), ("destinationFolder", json!("new-destination"))]);
    answer(&mut app, "old-source", "old-destination");
    assert_eq!(folders(), ("new-source".into(), "new-destination".into()));

    request_folders(&mut app);
    assert_eq!(picker.requests().len(), 4);
    answer(&mut app, "picked-source", "picked-destination");
    assert_eq!(folders(), ("picked-source".into(), "picked-destination".into()));
}

/// Batch plays an action recorded with a key its command no longer reads, as Play does.
#[test]
fn an_action_with_a_key_no_longer_read_still_plays_in_a_batch() {
    let old = json!({"x": 10, "y": 10, "width": 20, "height": 20, "cornerStyle": "round"});
    let mut app = app_with(vec![ActionStep::new("shape.rectangle", old.clone())]);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("dataset.new", json!({"name": "a"})).unwrap();
    assert!(app.run("shape.rectangle", old).is_err());
    open(&mut app, 0, 0).unwrap();
    set_fields(&app, &[("source", json!("datasets")), ("destination", json!("none"))]);
    let ctx = app.ui_ctx.clone().unwrap();
    // OK files the choices, the pump answers them, and the next OK closes the dialog with them.
    assert!(!app.dialogs().unwrap().with(|host| host.confirm::<BatchDialog>(&ctx)));
    pump(&mut app, &ctx);
    assert!(app.dialogs().unwrap().with(|host| host.confirm::<BatchDialog>(&ctx)));
    assert!(!app.dialogs().unwrap().with(|host| host.is_open::<BatchDialog>()));
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 1);
    assert!(!app.session.replaying());
}

#[test]
fn canceled_choices_keep_the_batch_source_destination_and_file_name() {
    let mut app = app_with(vec![ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))]);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("dataset.new", json!({"name": "a"})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    open(&mut *panel.app(), 0, 0).unwrap();
    set_fields(&panel.app(), &[("source", json!("datasets"))]);
    panel.frame();
    let fields = |panel: &Panel| panel.app().dialogs().unwrap().with(|host| host.get::<BatchDialog>().unwrap().fields().clone());
    let is_open = |panel: &Panel| panel.app().dialogs().unwrap().with(|host| host.is_open::<BatchDialog>());
    let original = fields(&panel);
    for (name, key) in [("Play", Key::ArrowUp), ("Destination", Key::ArrowUp), ("File Name", Key::ArrowDown)] {
        panel.click_role(name, Role::COMBO_BOX);
        panel.key(key, Modifiers::NONE);
        assert_ne!(fields(&panel), original, "the popup previews {name}");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert!(is_open(&panel), "Escape closes only the {name} popup");
        assert_eq!(fields(&panel), original, "Escape restores {name}");
    }
    panel.click_role("Destination", Role::COMBO_BOX);
    panel.key(Key::Home, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    let chosen = fields(&panel);
    assert_eq!((chosen.source, chosen.destination), (BatchSource::DataSets, BatchDestination::None));
    panel.click("OK");
    panel.frame();
    panel.frame();
    assert!(!is_open(&panel));
    let app = panel.app();
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 1);
    assert!(!app.session.replaying());
}

/// Runs the action "Draw" as a batch from the dialog with `fields`, pressing OK in a panel, and
/// gives the panel after the frames that close the dialog and show what follows it.
fn batch_in_panel(app: VectorcraftApp, fields: &[(&str, Value)]) -> Panel {
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    open(&mut *panel.app(), 0, 0).unwrap();
    set_fields(&panel.app(), fields);
    panel.frame();
    panel.click("OK");
    for _ in 0..4 {
        panel.frame();
    }
    assert!(!panel.app().dialogs().unwrap().with(|host| host.is_open::<BatchDialog>()));
    panel
}

/// The message the batch left: its text and its lines, one for each failed source.
fn told(panel: &Panel) -> Option<(String, Vec<String>)> {
    panel.app().told.0.last().map(|(message, detail)| (message.clone(), detail.lines().map(str::to_owned).collect()))
}

/// An app holding the action "Draw" with `steps` and a document with the data sets `names`.
fn with_data_sets(steps: Vec<ActionStep>, names: &[String]) -> VectorcraftApp {
    let mut app = app_with(steps);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    for name in names {
        app.run("dataset.new", json!({"name": name})).unwrap();
    }
    app
}

/// A step that fails on every document: Align with nothing selected.
fn failing_align() -> ActionStep {
    ActionStep::new("object.align", json!({}))
}

#[test]
fn a_file_that_fails_is_listed_with_its_error() {
    let folder = std::env::temp_dir().join(format!("vc-ui-batch-failed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"><rect x="10" y="10" width="40" height="30"/></svg>"#;
    std::fs::write(folder.join("a.svg"), svg).unwrap();
    std::fs::write(folder.join("b.svg"), "not an svg").unwrap();
    let app = app_with(vec![ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))]);
    let fields = [("folder", json!(folder.to_string_lossy())), ("destination", json!("none")), ("stopOnError", json!(false))];
    let panel = batch_in_panel(app, &fields);
    let _ = std::fs::remove_dir_all(&folder);
    assert_eq!(panel.app().ui.status, "Batch: 2 processed, 1 failed");
    let (message, lines) = told(&panel).expect("a message lists the failed file");
    assert_eq!(message, "Batch: 2 processed, 1 failed");
    let bad = folder.join("b.svg").to_string_lossy().into_owned();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let error = lines[0].strip_prefix(&format!("{bad}: ")).unwrap_or_else(|| panic!("{lines:?}"));
    assert!(!error.is_empty() && !error.contains("action step"), "the open's own error: {lines:?}");
    assert!(panel.texts().iter().any(|(text, _)| text.contains(&lines[0])), "the message shows the line");
}

/// Place Object in Same Document shows for a Folder source and takes the place of Destination,
/// whose choice is kept.
#[test]
fn place_in_same_document_replaces_the_destination() {
    const PLACE: &str = "Place Object in Same Document";
    let app = with_data_sets(vec![failing_align()], &["Alpha".to_string()]);
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    open(&mut *panel.app(), 0, 0).unwrap();
    set_fields(&panel.app(), &[("source", json!("folder")), ("destination", json!("folder")), ("destinationFolder", json!("/out"))]);
    panel.frame();
    let fields = |panel: &Panel| panel.app().dialogs().unwrap().with(|host| host.get::<BatchDialog>().unwrap().fields().clone());
    assert!(panel.shows_role("Destination", Role::COMBO_BOX));
    assert_eq!(params(&fields(&panel), "Draw", vec![])["placeInSameDocument"], false);
    panel.click(PLACE);
    panel.frame();
    assert!(fields(&panel).place_in_same_document);
    assert!(!panel.shows_role("Destination", Role::COMBO_BOX));
    assert!(panel.painted("Destination Folder:").is_empty());
    let sent = params(&fields(&panel), "Draw", vec![]);
    assert_eq!((&sent["placeInSameDocument"], &sent["destination"]), (&json!(true), &json!("none")));
    assert!(sent.get("destinationFolder").is_none(), "{sent}");

    set_fields(&panel.app(), &[("source", json!("datasets"))]);
    panel.frame();
    assert!(!panel.shows_role(PLACE, Role::CHECK_BOX));
    assert!(panel.shows_role("Destination", Role::COMBO_BOX));
    let sent = params(&fields(&panel), "Draw", vec![]);
    assert!(sent.get("placeInSameDocument").is_none(), "{sent}");
    assert_eq!((&sent["destination"], &sent["destinationFolder"]), (&json!("folder"), &json!("/out")));
}

#[test]
fn place_in_same_document_puts_the_files_in_the_open_document() {
    let folder = vectorcraft_testkit::TempDir::new("ui-batch-place");
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"><rect x="10" y="10" width="40" height="30"/></svg>"#;
    for name in ["a.svg", "b.svg"] {
        std::fs::write(folder.join(name), svg).unwrap();
    }
    let step = || ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    let fields = [("folder", json!(folder.to_string_lossy())), ("placeInSameDocument", json!(true))];
    let panel = batch_in_panel(with_data_sets(vec![step()], &[]), &fields);
    assert_eq!(panel.app().ui.status, "Batch: 2 processed");
    assert_eq!(panel.app().session.documents().len(), 1);
    assert_eq!(panel.app().session.active().unwrap().doc.layers[0].children().unwrap().len(), 2);

    assert!(told(&panel).is_none());

    let linked = svg.replace("</svg>", r#"<image href="gone.png" x="60" width="20" height="20"/></svg>"#);
    std::fs::write(folder.join("b.svg"), linked).unwrap();
    let panel = batch_in_panel(with_data_sets(vec![step()], &[]), &fields);
    let (message, lines) = told(&panel).expect("a message gives the warnings of the placed file");
    assert_eq!(message, "Batch: 2 processed");
    assert!(!lines.is_empty());
    for line in &lines {
        assert!(line.contains("b.svg: "), "{lines:?}");
    }
    assert!(lines.iter().any(|line| line.contains("gone.png")), "{lines:?}");

    let mut panel = Panel::new(app_with(vec![step()]), crate::tests::picks::dialogs);
    open(&mut *panel.app(), 0, 0).unwrap();
    set_fields(&panel.app(), &fields);
    panel.frame();
    panel.click("OK");
    for _ in 0..4 {
        panel.frame();
    }
    let is_open = panel.app().dialogs().unwrap().with(|host| host.is_open::<BatchDialog>());
    assert!(is_open, "without a document the dialog stays open");
    assert!(panel.app().session.active().is_none());
}

/// The warnings of a file that failed are listed, without those its error gives.
#[test]
fn the_warnings_of_a_failed_file_are_listed_once() {
    let row = json!({"path": "a.dxf", "error": "`a.dxf` has no art to place: no reference", "warnings": ["no reference", "no font"]});
    assert_eq!(warning_lines(&json!({"processed": [row]})), ["a.dxf: no font"]);
    let row = json!({"dataset": "Alpha", "warnings": ["no font"]});
    assert_eq!(warning_lines(&json!({"processed": [row]})), ["Alpha: no font"]);
}

/// A warning is left out for the error that gives it only when the message lists that error.
#[test]
fn the_warnings_of_a_failure_that_is_only_counted_are_listed() {
    let row = |n: usize| json!({"path": format!("{n}.dxf"), "error": "no art to place: no reference", "warnings": ["no reference"]});
    let placed = json!({"path": "placed.svg", "result": {}});
    let rows: Vec<Value> = std::iter::once(placed).chain((1..=LISTED_FAILURES + 1).map(row)).collect();
    let result = json!({"processed": rows});
    let last = LISTED_FAILURES + 1;
    assert!(!failure_lines(&result).iter().any(|line| line.starts_with(&format!("{last}.dxf"))));
    assert_eq!(warning_lines(&result), [format!("{last}.dxf: no reference")]);
}

#[test]
fn a_data_set_that_fails_is_listed_with_its_step_error() {
    let names = ["Alpha".to_string(), "Beta".to_string()];
    for (stop, listed) in [(false, vec!["Alpha", "Beta"]), (true, vec!["Alpha"])] {
        let app = with_data_sets(vec![failing_align()], &names);
        let panel = batch_in_panel(app, &[("source", json!("datasets")), ("destination", json!("none")), ("stopOnError", json!(stop))]);
        let (message, lines) = told(&panel).expect("a message lists the failed data sets");
        assert_eq!(message, format!("Batch: {} processed, {} failed", listed.len(), listed.len()));
        for (line, name) in lines.iter().zip(&listed) {
            assert!(line.starts_with(&format!("{name}: action step 1 (`object.align`) failed: ")), "{lines:?}");
        }
        let stopped = lines.last().is_some_and(|line| line == "Stop on Errors ended the batch at this error.");
        assert_eq!(lines.len(), listed.len() + usize::from(stop), "{lines:?}");
        assert_eq!(stopped, stop, "{lines:?}");
    }
}

#[test]
fn many_failures_list_the_first_and_count_the_rest() {
    let names: Vec<String> = (1..=25).map(|n| format!("Set {n}")).collect();
    let app = with_data_sets(vec![failing_align()], &names);
    let panel = batch_in_panel(app, &[("source", json!("datasets")), ("destination", json!("none")), ("stopOnError", json!(false))]);
    let (message, lines) = told(&panel).expect("a message lists the failed data sets");
    assert_eq!(message, "Batch: 25 processed, 25 failed");
    assert_eq!(lines.len(), LISTED_FAILURES + 1, "{lines:?}");
    for (line, name) in lines[..LISTED_FAILURES].iter().zip(&names) {
        assert!(line.starts_with(&format!("{name}: action step 1")), "{lines:?}");
    }
    assert_eq!(lines[LISTED_FAILURES], "and 15 more");
}

#[test]
fn a_batch_without_failures_shows_only_the_counts() {
    let step = ActionStep::new("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    let app = with_data_sets(vec![step], &["Alpha".to_string()]);
    let panel = batch_in_panel(app, &[("source", json!("datasets")), ("destination", json!("none"))]);
    assert_eq!(panel.app().ui.status, "Batch: 1 processed");
    assert!(told(&panel).is_none());
    assert!(!panel.app().any_dialog_open());
}

/// Log Errors to File shows the Error Log row, whose Browse… asks where to save the log; OK
/// without a file keeps the dialog open.
#[test]
fn the_dialog_logs_errors_to_the_chosen_file() {
    let folder = std::env::temp_dir().join(format!("vc-ui-batch-log-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let log = folder.join("errors.txt");
    let mut app = with_data_sets(vec![failing_align()], &["Alpha".to_string()]);
    let picker = crate::tests::picks::scripted(&mut app);
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    open(&mut *panel.app(), 0, 0).unwrap();
    set_fields(&panel.app(), &[("source", json!("datasets")), ("destination", json!("none"))]);
    panel.frame();
    let is_open = |panel: &Panel| panel.app().dialogs().unwrap().with(|host| host.is_open::<BatchDialog>());
    let browses = |panel: &Panel| panel.texts().iter().filter(|(text, _)| text == "Browse…").count();
    assert_eq!(browses(&panel), 0, "the row waits for the checkbox");
    panel.click_role("Log Errors to File", Role::CHECK_BOX);
    assert_eq!(browses(&panel), 1);
    panel.click("OK");
    panel.frame();
    assert!(is_open(&panel), "a log needs a file");
    assert!(told(&panel).is_none(), "nothing played");

    panel.click("Browse…");
    panel.frame();
    let requests = picker.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].kind, craft::host::PickKind::Save);
    picker.answer_saved(&log.to_string_lossy(), None);
    file_asks::poll(&mut panel.app());
    panel.frame();
    panel.click("OK");
    for _ in 0..4 {
        panel.frame();
    }
    assert!(!is_open(&panel));
    let text = std::fs::read_to_string(&log);
    let _ = std::fs::remove_dir_all(&folder);
    let text = text.unwrap();
    assert!(text.starts_with("Batch: Draw\nAlpha: action step 1 (`object.align`) failed: "), "{text}");
}

#[test]
fn the_error_log_is_sent_only_with_its_checkbox() {
    let mut fields = BatchFields { error_log_path: "/x/errors.txt".into(), ..BatchFields::default() };
    assert!(params(&fields, "Test", vec![]).get("errorLogPath").is_none());
    fields.log_errors = true;
    assert_eq!(params(&fields, "Test", vec![])["errorLogPath"], "/x/errors.txt");
}

/// A log that could not be written is told even when every file played.
#[test]
fn a_log_that_was_not_written_is_told() {
    let mut app = app_with(vec![failing_align()]);
    let result = json!({"processed": [{"dataset": "Alpha"}], "count": 1, "failed": 0, "stopped": false, "errorLogError": "/x/errors.txt: full"});
    report(&mut app, &result);
    assert_eq!(app.ui.status, "Batch: 1 processed");
    let (message, detail) = app.told.0.last().expect("a message tells about the log");
    assert_eq!((message.as_str(), detail.as_str()), ("Batch: 1 processed", "The error log was not written: /x/errors.txt: full"));
}

#[test]
fn a_long_error_is_cut_short() {
    let long = "é".repeat(ERROR_CHARS + 50);
    let result = json!({
        "processed": [{"path": "/in/a.svg", "error": long}, {"path": "/in/b.svg"}, {"dataset": "Alpha", "error": "short"}],
        "count": 3, "failed": 2, "stopped": false,
    });
    let lines = failure_lines(&result);
    assert_eq!(lines, [format!("/in/a.svg: {}…", "é".repeat(ERROR_CHARS)), "Alpha: short".to_string()]);
    assert_eq!(shortened(&"é".repeat(ERROR_CHARS)), "é".repeat(ERROR_CHARS), "an error of the length is kept whole");
}

#[test]
fn data_set_naming_params_follow_dialog_choice() {
    let mut fields = BatchFields::default();
    assert_eq!(fields.dataset_file_naming, DatasetNaming::FileNumber);
    fields.source = BatchSource::DataSets;
    for (choice, name) in
        [(DatasetNaming::FileNumber, "fileNumber"), (DatasetNaming::FileDataSetName, "fileDataSetName"), (DatasetNaming::DataSetName, "dataSetName")]
    {
        fields.dataset_file_naming = choice;
        assert_eq!(params(&fields, "Test", vec![])["datasetFileNaming"], name);
    }
    fields.dataset_file_naming = DatasetNaming::DataSetName;
    for destination in [BatchDestination::None, BatchDestination::SaveAndClose] {
        fields.destination = destination;
        let p = params(&fields, "Test", vec![]);
        assert!(p.get("datasetFileNaming").is_none(), "{destination:?}: {p}");
        assert!(p.get("destinationFolder").is_none(), "{destination:?}: {p}");
    }
    fields.destination = BatchDestination::Folder;
    fields.source = BatchSource::Folder;
    assert!(params(&fields, "Test", vec![]).get("datasetFileNaming").is_none());
}

#[test]
fn data_sets_warn_about_a_recorded_save_left_in_place() {
    let save = ActionStep::new("document.save", json!({"path": "/x/a.vectorcraft"}));
    let app = app_with(vec![save]);
    let warns = |source, destination, override_save| {
        let fields = BatchFields { source, destination, override_save, destination_folder: "/out".into(), ..BatchFields::default() };
        overwrites_one_file(&app, 0, 0, &fields)
    };
    let (folder, data_sets) = (BatchSource::Folder, BatchSource::DataSets);
    assert!(!warns(folder, BatchDestination::None, true), "a folder source opens a file per pass");
    assert!(warns(data_sets, BatchDestination::None, true));
    assert!(warns(data_sets, BatchDestination::SaveAndClose, true));
    assert!(!warns(data_sets, BatchDestination::Folder, true), "Override Save points the save into the folder");
    assert!(warns(data_sets, BatchDestination::Folder, false));
}
