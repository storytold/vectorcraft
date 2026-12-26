//! The Home icon shows the Home screen over open documents; Cmd+N opens the New Document dialog.

use serde_json::json;

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/home.rs");

/// A Pathfinder panel action makes a compound shape and reveals the document Home covered.
#[test]
fn a_panel_action_reveals_the_changed_document() {
    let mut app = app_with_doc();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("shape.rectangle", json!({"x": 30, "y": 30, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("app.home", json!({})).unwrap();
    assert!(app.ui.home.is_some(), "Home covers the document before the panel action");

    crate::menus::invoke(&mut app, "object.compoundShape.make", json!({"mode": "add"}));

    let d = app.session.active().expect("the document is open");
    assert!(
        d.selection.objects.iter().any(|id| d.doc.node(*id).is_some_and(|node| node.is_compound_shape())),
        "the panel action makes a compound shape"
    );
    assert!(app.ui.home.is_none(), "the changed document is revealed");
}

/// A file that is already open is not opened again, however it is asked for: Home › Recent Files,
/// File › Open Recent, File › Open, the Finder and a drop all focus its tab, unsaved edits and all
/// (#3455).
#[test]
fn reopening_an_open_file_focuses_its_tab() {
    let services = crate::Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    let d = std::env::temp_dir().join(format!("vc-home-reopen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("doc.vectorcraft").to_string_lossy().to_string();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 1, "y": 2, "width": 10, "height": 10})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    // An edit not saved yet.
    app.run("shape.rectangle", json!({"x": 20, "y": 2, "width": 10, "height": 10})).unwrap();
    let back = |app: &mut VectorcraftApp| {
        app.run("file.new", json!({})).unwrap();
        assert_eq!(app.session.documents().len(), 2);
    };
    let focused = |app: &VectorcraftApp, how: &str| {
        assert_eq!(app.session.documents().len(), 2, "{how}: no second copy");
        assert_eq!(app.session.active_index(), Some(0), "{how}");
        assert_eq!(app.session.doc().unwrap().doc.layers[0].children().unwrap().len(), 2, "{how}: the unsaved edit is kept");
        app.session.doc().unwrap().uid
    };
    back(&mut app);
    // Home › Recent Files, File › Open Recent, File › Open… and the Finder.
    let r = crate::io::open_reporting(&mut app, &path).unwrap();
    assert_eq!(r["activated"], true);
    let uid = focused(&app, "open_reporting");
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("file.close", json!({})).unwrap();
    back(&mut app);
    // File › Open with a path (an open dialog's answer, `app.open`), and a path spelled differently.
    let other = d.join(".").join("doc.vectorcraft").to_string_lossy().to_string();
    assert_eq!(app.run("file.open", json!({"path": other})).unwrap()["activated"], true);
    assert_eq!(focused(&app, "file.open"), uid);
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("file.close", json!({})).unwrap();
    back(&mut app);
    // A drop.
    crate::place::drop_files(&mut app, vec![(crate::place::DropTarget::Open, ("doc.vectorcraft".into(), Some(path.clone()), vec![]))]);
    assert_eq!(focused(&app, "drop"), uid);
    let _ = std::fs::remove_dir_all(d);
}

/// Asking again for a file that is already open moves it to the top of Open Recent, as opening it
/// did, under the spelling asked for, and lists it once.
#[test]
fn reopening_an_open_file_moves_it_to_the_top_of_open_recent() {
    let (mut app, d, path) = saved_and_another("recent");
    let elsewhere = d.join("elsewhere.svg").to_string_lossy().to_string();
    crate::io::note_recent(&mut app, &elsewhere);
    assert_eq!(app.ui.recent_files.first(), Some(&elsewhere));
    assert_eq!(crate::io::open_reporting(&mut app, &path).unwrap()["activated"], true);
    assert_eq!(app.ui.recent_files, [path.clone(), elsewhere.clone()], "the open file comes first");
    crate::io::note_recent(&mut app, &elsewhere);
    let other = d.join(".").join("doc.vectorcraft").to_string_lossy().to_string();
    assert_eq!(app.run("file.open", json!({"path": other})).unwrap()["activated"], true);
    assert_eq!(app.ui.recent_files, [other, elsewhere], "listed once, as asked for");
    let _ = std::fs::remove_dir_all(d);
}

/// With two documents open from one file, asking for the file again stays on the one in front.
#[test]
fn reopening_a_file_open_twice_stays_on_the_copy_in_front() {
    let (mut app, d, path) = saved_and_another("twice");
    app.run("document.open", json!({"path": path})).unwrap();
    assert_eq!((app.session.documents().len(), app.session.active_index()), (3, Some(2)));
    assert_eq!(app.run("file.open", json!({"path": path})).unwrap()["activated"], true);
    assert_eq!((app.session.documents().len(), app.session.active_index()), (3, Some(2)));
    let _ = std::fs::remove_dir_all(d);
}

/// Automation confined to a folder can't reach an open document saved outside it (#5369).
#[test]
fn a_confined_open_does_not_reach_an_open_document_outside_its_roots() {
    use vectorcraft_engine::file_access;
    let (mut app, d, path) = saved_and_another("roots");
    let inside = d.join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    let roots = file_access::AutomationRoots::new(&[inside.as_path()], &[]).unwrap();
    assert!(file_access::confine(roots.as_ref(), || app.run("file.open", json!({"path": path}))).is_err());
    assert_eq!((app.session.documents().len(), app.session.active_index()), (2, Some(1)));
    let _ = std::fs::remove_dir_all(d);
}
