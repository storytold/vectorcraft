use std::{collections::HashSet, path::Path};

use serde_json::Value;
use vectorcraft_engine::{Result, Session, cmd::fileio::batch_overwrites_one_file};

#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use serde_json::json;

    include!("../../../../engine/src/tests/support/cmd/fileio/action_batch/tests.rs");

    #[test]
    fn the_error_log_lists_each_failed_file() {
        let src = tmp("log-src");
        let bad = src.join("b.svg");
        write_svg(&src, "a.svg", "#f00");
        std::fs::write(&bad, "not an svg").unwrap();
        let log = tmp("log-out").join("errors.txt");
        std::fs::write(&log, "an earlier log").unwrap();
        let mut p = failing_batch(&src, &log, false);
        p["commands"] = json!([{"command": "object.unlockAll", "params": {}}]);
        let r = Session::new().execute("action.batch", &p).unwrap();
        assert_eq!((&r["count"], &r["failed"]), (&json!(2), &json!(1)), "{r}");
        assert_eq!(r["errorLogPath"], json!(log.to_string_lossy()));
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert_eq!((lines[0], lines[2]), ("Batch: Center", "2 processed, 1 failed"));
        assert!(lines[1].starts_with(&format!("{}: ", bad.display())), "{text}");
    }

    #[test]
    fn the_error_log_of_a_stopped_batch_says_it_stopped() {
        let log = tmp("log-stop").join("errors.txt");
        let mut s = with_data_sets(&["Alpha", "Beta"]);
        for (stop, failed) in [(true, vec!["Alpha"]), (false, vec!["Alpha", "Beta"])] {
            let mut p = failing_batch(Path::new("unused"), &log, stop);
            p["source"] = json!("datasets");
            s.execute("action.batch", &p).unwrap();
            let text = std::fs::read_to_string(&log).unwrap();
            for name in ["Alpha", "Beta"] {
                let line = format!("\n{name}: action step 1 (`object.align`) failed: ");
                assert_eq!(text.contains(&line), failed.contains(&name), "{text}");
            }
            assert_eq!(text.contains("\nStop on Errors ended the batch at this error.\n"), stop, "{text}");
            assert!(text.ends_with(&format!("\n{0} processed, {0} failed\n", failed.len())), "{text}");
        }
    }

    /// The reply of a batch without failures names the log, which gives the counts alone.
    #[test]
    fn a_batch_without_errors_still_writes_its_log() {
        let log = tmp("log-clean").join("errors.txt");
        let mut p = failing_batch(Path::new("unused"), &log, true);
        p["source"] = json!("datasets");
        p["label"] = json!("Two\nlines");
        p["commands"] = json!([{"command": "object.unlockAll", "params": {}}]);
        with_data_sets(&["Alpha"]).execute("action.batch", &p).unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "Batch: Two lines\n1 processed, 0 failed\n");
    }

    #[test]
    fn an_error_log_that_cannot_be_written_stops_the_batch_before_it_opens_a_file() {
        let src = tmp("log-refused-src");
        let source = write_svg(&src, "a.svg", "#f00");
        let before = std::fs::read(&source).unwrap();
        let missing = src.join("missing").join("errors.txt");
        for (path, message) in [
            (json!(5), "`errorLogPath` must be a string"),
            (json!(" "), "`errorLogPath` must name a file"),
            (json!(source.to_string_lossy()), "`errorLogPath` names a source file or the file of an open document"),
            (json!(missing.to_string_lossy()), "errors.txt"),
        ] {
            let mut s = Session::new();
            let mut p = failing_batch(&src, &missing, true);
            p["errorLogPath"] = path;
            let e = s.execute("action.batch", &p).unwrap_err().to_string();
            assert!(e.contains(message), "{e}");
            assert!(s.active().is_none(), "no file was opened");
        }
        assert_eq!(std::fs::read(&source).unwrap(), before, "the source file is kept");
    }

    /// A log is not written over the file of an open document, nor made when the batch is refused.
    #[test]
    fn the_error_log_keeps_an_open_documents_file_and_waits_for_the_checks() {
        let dir = tmp("log-open");
        let file = dir.join("open.vectorcraft");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("file.saveAs", &json!({"path": file.to_string_lossy()})).unwrap();
        let before = std::fs::read(&file).unwrap();
        let mut p = failing_batch(Path::new("unused"), &file, true);
        p["source"] = json!("datasets");
        let e = s.execute("action.batch", &p).unwrap_err().to_string();
        assert!(e.contains("the file of an open document"), "{e}");
        assert_eq!(std::fs::read(&file).unwrap(), before);

        let log = dir.join("errors.txt");
        std::fs::write(&log, "keep").unwrap();
        p["errorLogPath"] = json!(log.to_string_lossy());
        assert!(Session::new().execute("action.batch", &p).is_err(), "no document is open");
        assert_eq!(std::fs::read(&log).unwrap(), b"keep");
        p["datasetFileNaming"] = json!("filenumber");
        let e = s.execute("action.batch", &p).unwrap_err().to_string();
        assert!(e.contains("`datasetFileNaming` must be"), "{e}");
        assert_eq!(std::fs::read(&log).unwrap(), b"keep");
    }

    /// A client that may not read a loaded library's folder does not find the folder in the log: the
    /// library is named as replies name it.
    #[test]
    fn the_error_log_hides_the_folder_of_a_library_the_client_may_not_read() {
        use crate::file_access::{AutomationRoots, confine};

        let base = tmp("log-library");
        let (inside, outside) = (base.join("in"), base.join("kept-out"));
        for f in [&inside, &outside] {
            std::fs::create_dir_all(f).unwrap();
        }
        let library = outside.join("Kit.gpl").to_string_lossy().into_owned();
        std::fs::write(&library, "GIMP Palette\nName: Kit\n#\n255 0 0\tRed\n").unwrap();
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("swatch.library.load", &json!({"path": library})).unwrap();
        let mut p = failing_batch(Path::new("unused"), &inside.join("errors.txt"), true);
        p["source"] = json!("datasets");
        // There is no brush library of that id, so the step's error names it.
        let id = format!("loaded/{library}");
        p["commands"] = json!([{"command": "brush.addFromLibrary", "params": {"library": id, "name": "Dots"}}]);
        let roots = AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
        let r = confine(roots.as_ref(), || s.execute("action.batch", &p)).unwrap();
        assert!(r["processed"][0]["error"].as_str().unwrap().contains("Kit.gpl"), "{r}");
        let text = std::fs::read_to_string(inside.join("errors.txt")).unwrap();
        assert!(text.contains("`loaded/Kit.gpl`"), "{text}");
        assert!(!text.contains("kept-out"), "{text}");
    }

    /// A file that a step wrote at the log's path is kept, and the reply says the log was not written.
    #[test]
    fn the_error_log_does_not_replace_a_file_a_step_wrote() {
        let log = tmp("log-step").join("art.svg");
        let mut p = failing_batch(Path::new("unused"), &log, true);
        p["source"] = json!("datasets");
        p["commands"] = json!([{"command": "document.export", "params": {"format": "svg", "path": log.to_string_lossy()}}]);
        let r = with_data_sets(&["Alpha"]).execute("action.batch", &p).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(r.get("errorLogPath").is_none(), "{r}");
        assert!(r["errorLogError"].as_str().unwrap().contains("the file was written while the batch ran"), "{r}");
        assert!(std::fs::read_to_string(&log).unwrap().contains("<svg"));
    }

    /// The log exists before the output names are picked, so a data set's file is numbered past it.
    #[test]
    fn a_data_set_file_does_not_take_the_name_of_the_error_log() {
        let dest = tmp("log-name");
        let log = dest.join("Alpha.svg");
        let mut p = failing_batch(Path::new("unused"), &log, true);
        p["source"] = json!("datasets");
        p["datasetFileNaming"] = json!("dataSetName");
        p["destinationFolder"] = json!(dest.to_string_lossy());
        p["commands"] = json!([{"command": "document.export", "params": {"format": "svg"}}]);
        let r = with_data_sets(&["Alpha"]).execute("action.batch", &p).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Alpha-2.svg", "Alpha.svg"]);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "Batch: Center\n1 processed, 0 failed\n");
    }

    #[test]
    fn batch_folder_runs_action_and_saves_to_destination() {
        let src = tmp("src");
        let dest = tmp("dest");
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src, "b.svg", "#0f0");
        let mut s = Session::new();
        // Need a document so command.batch's has_doc passes after the first open leaves one.
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "object.unlockAll", "params": {}}],
                    "label": "Unlock"
                }),
            )
            .unwrap();
        assert_eq!(r["count"], 2);
        assert_eq!(r["failed"], 0);
        assert!(dest.join("a.svg").is_file(), "a.svg written");
        assert!(dest.join("b.svg").is_file(), "b.svg written");
    }

    /// The name and geometric bounds of each object in the first layer of the active document,
    /// bottom first.
    fn placed_groups(s: &Session) -> Vec<(String, craft_geom::Rect)> {
        let layer = &s.active().unwrap().doc.layers[0];
        layer.children().unwrap().iter().map(|n| (n.name.clone().unwrap_or_default(), n.geometric_bounds().unwrap())).collect()
    }

    /// Each file's art, with what the steps drew, is a group centered on the first artboard, and the
    /// files are closed and unchanged.
    #[test]
    fn batch_places_every_file_in_the_open_document() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place");
        let files = [write_svg(&dir, "a.svg", "#f00"), write_svg(&dir, "b.svg", "#0f0")];
        let before = files.each_ref().map(|f| std::fs::read(f).unwrap());
        let mut s = target();
        let uid = s.active().unwrap().uid;
        // Without a stroke, the drawn art the group is centered by has the bounds of the paths.
        let square = json!([
            {"command": "paint.setStroke", "params": {"none": true}},
            {"command": "shape.rectangle", "params": {"x": 60, "y": 10, "width": 30, "height": 30}},
        ]);
        let r = place_batch(&mut s, &dir, json!({"commands": square})).unwrap();
        assert_eq!((&r["count"], &r["failed"]), (&json!(2), &json!(0)), "{r}");
        assert_eq!(s.documents().len(), 1, "the files are closed");
        assert_eq!(s.active().unwrap().uid, uid);
        let groups = placed_groups(&s);
        assert_eq!(groups.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["a.svg", "b.svg"]);
        for (name, bounds) in &groups {
            assert!((bounds.width() - 80.0).abs() < 1e-6 && (bounds.height() - 30.0).abs() < 1e-6, "{name}: {bounds:?}");
            let center = bounds.center();
            assert!((center.x - 300.0).abs() < 1e-6 && (center.y - 200.0).abs() < 1e-6, "{name}: {bounds:?}");
        }
        let st = s.active().unwrap();
        let ids: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        assert_eq!(st.selection.objects, ids);
        assert_eq!([&r["processed"][0]["placed"], &r["processed"][1]["placed"]], [&json!(ids[0].0), &json!(ids[1].0)]);
        assert_eq!(files.each_ref().map(|f| std::fs::read(f).unwrap()), before, "the files on disk are unchanged");
    }

    /// An object that a random Transform effect moves in its file is moved as far where the batch places it.
    #[test]
    fn batch_placing_keeps_the_values_of_random_transforms() {
        use vectorcraft_doc::random_transform::{flag, num, share};

        let dir = vectorcraft_testkit::TempDir::new("batch-place-random");
        let mut in_file = 0.0;
        write_document(&dir.join("a.vectorcraft"), |doc| {
            let mut art = square_at(doc, 10.0);
            let params = json!({"moveH": 40, "random": true});
            art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            in_file = 40.0 * share(art.id.0, 2);
            art
        });
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let mut placed = vec![];
        s.active().unwrap().doc.walk(|n| {
            placed.extend(n.appearance.effects.iter().map(|e| (flag(&e.params, "random", false), num(&e.params, "moveH", 0.0))));
        });
        let [(random, moved)] = placed.as_slice() else { panic!("one effect: {placed:?}") };
        assert!(!random && (moved - in_file).abs() < 1e-6, "{placed:?}, expected {in_file}");
    }

    #[test]
    fn batch_placing_is_one_undo_step() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-undo");
        write_svg(&dir, "a.svg", "#f00");
        write_svg(&dir, "b.svg", "#0f0");
        let mut s = target();
        let steps = s.active().unwrap().history.undo.len();
        place_batch(&mut s, &dir, json!({})).unwrap();
        let history = &s.active().unwrap().history.undo;
        assert_eq!(history.len(), steps + 1);
        assert_eq!(history.last().unwrap().label, "Icons");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(placed_groups(&s).is_empty());
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(placed_groups(&s).len(), 2);
    }

    /// A file that cannot be opened, one without art and one whose document a step closed are errors
    /// in their rows; Stop on Errors ends the batch there and keeps what was placed.
    #[test]
    fn batch_placing_reports_files_it_cannot_place() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-errors");
        write_svg(&dir, "a.svg", "#f00");
        std::fs::write(dir.join("b.svg"), "not an svg").unwrap();
        std::fs::write(dir.join("c.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"/>"#).unwrap();
        write_svg(&dir, "d.svg", "#0f0");
        for (stop, count, failed, names) in [(true, 2, 1, &["a.svg"][..]), (false, 4, 2, &["a.svg", "d.svg"][..])] {
            let mut s = target();
            let r = place_batch(&mut s, &dir, json!({"stopOnError": stop})).unwrap();
            assert_eq!((&r["count"], &r["failed"], &r["stopped"]), (&json!(count), &json!(failed), &json!(stop)), "{r}");
            assert_eq!(placed_groups(&s).iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), names);
            assert_eq!(s.documents().len(), 1, "the files that failed are closed too");
            if !stop {
                let error = r["processed"][2]["error"].as_str().unwrap();
                assert!(error.contains("`c.svg` has no art to place"), "{error}");
            }
        }

        let mut s = target();
        let steps = s.active().unwrap().history.undo.len();
        let r = place_batch(&mut s, &dir, json!({"commands": [{"command": "file.close"}]})).unwrap();
        let error = r["processed"][0]["error"].as_str().unwrap();
        assert!(error.contains("the action closed the file's document"), "{error}");
        assert_eq!(s.documents().len(), 1);
        assert_eq!(s.active().unwrap().history.undo.len(), steps, "a batch that places nothing adds no undo step");
    }

    /// A file that opens but has no art to place is in the error log. A batch refused because no
    /// document is open leaves an earlier log as it is.
    #[test]
    fn batch_placing_logs_files_it_cannot_place() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-log");
        let out = vectorcraft_testkit::TempDir::new("batch-place-log-out");
        write_svg(&dir, "a.svg", "#f00");
        let empty = dir.join("b.svg");
        std::fs::write(&empty, r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"/>"#).unwrap();
        let log = out.join("errors.txt");
        std::fs::write(&log, "an earlier log").unwrap();
        let options = json!({"stopOnError": false, "errorLogPath": log.to_string_lossy()});
        assert!(place_batch(&mut Session::new(), &dir, options.clone()).is_err());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "an earlier log");

        let r = place_batch(&mut target(), &dir, options).unwrap();
        assert_eq!((&r["failed"], &r["errorLogPath"]), (&json!(1), &json!(log.to_string_lossy())), "{r}");
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert_eq!((lines[0], lines[2]), ("Batch: Icons", "2 processed, 1 failed"));
        assert!(lines[1].starts_with(&format!("{}: ", empty.display())) && lines[1].contains("has no art to place"), "{text}");
    }

    /// The refusals come before a file is opened and leave the document as it is.
    #[test]
    fn batch_placing_refuses_what_it_cannot_do() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-refused");
        write_svg(&dir, "a.svg", "#f00");
        let error = place_batch(&mut Session::new(), &dir, json!({})).unwrap_err().to_string();
        assert!(error.contains("needs an open document"), "{error}");

        let mut s = target();
        let steps = s.active().unwrap().history.undo.len();
        for (options, expected) in [
            (json!({"placeInSameDocument": "yes"}), "`placeInSameDocument` must be true or false"),
            (json!({"source": "datasets"}), "`source` must be `folder`"),
            (json!({"destination": "saveAndClose"}), "`destination` must be `none`"),
            (json!({"destination": "folder", "destinationFolder": dir.to_string_lossy()}), "`destination` must be `none`"),
            (json!({"folder": dir.join("missing").to_string_lossy()}), "missing"),
            (
                json!({"commands": [{"command": "object.unlockAll"}, {"command": "edit.undoGroup.end"}]}),
                "action step 2 (`edit.undoGroup.end`) failed: ",
            ),
            (json!({"commands": [{"command": "file.revert"}]}), "action step 1 (`file.revert`) failed: it does not work with"),
            (json!({"commands": [{"command": "file.closeAll"}]}), "action step 1 (`file.closeAll`) failed: it does not work with"),
            (json!({"commands": [{"command": "file.closeOthers"}]}), "action step 1 (`file.closeOthers`) failed: it does not work with"),
            (json!({"commands": [{"command": "file.closeToTheRight"}]}), "action step 1 (`file.closeToTheRight`) failed: it does not work with"),
            (json!({"commands": [{"command": "edit.clearHistory"}]}), "action step 1 (`edit.clearHistory`) failed: it does not work with"),
        ] {
            let error = place_batch(&mut s, &dir, options.clone()).unwrap_err().to_string();
            assert!(error.contains(expected), "{options}: {error}");
        }
        assert_eq!(s.active().unwrap().history.undo.len(), steps);
        let layer = s.active().unwrap().doc.layers[0].id;
        s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
        assert!(place_batch(&mut s, &dir, json!({})).is_err(), "the layer that takes new art is locked");
        assert_eq!(s.documents().len(), 1);
        assert!(placed_groups(&s).is_empty());
    }

    /// The group holds the art of every artboard and the artboards' background colors.
    #[test]
    fn batch_placing_takes_the_art_of_every_artboard() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-artboards");
        let mut source = Session::new();
        source.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        source.execute("artboard.setProps", &json!({"index": 0, "color": "#ff0000"})).unwrap();
        source.execute("artboard.new", &json!({"x": 200, "y": 0, "width": 100, "height": 80})).unwrap();
        source.execute("shape.rectangle", &json!({"x": 210, "y": 10, "width": 20, "height": 20})).unwrap();
        source.execute("document.save", &json!({"path": dir.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let groups = placed_groups(&s);
        assert_eq!(groups.len(), 1);
        let bounds = groups[0].1;
        assert!((bounds.width() - 230.0).abs() < 1e-6 && (bounds.height() - 80.0).abs() < 1e-6, "{bounds:?}");
    }

    /// A layer's opacity stays on its art, on a group with the layer's name.
    #[test]
    fn batch_placing_keeps_the_look_of_a_layer() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-layer-look");
        let mut source = Session::new();
        source.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        source.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let layer = source.active().unwrap().doc.layers[0].clone();
        source.execute("transparency.set", &json!({"ids": [layer.id.0], "opacity": 50})).unwrap();
        source.execute("document.save", &json!({"path": dir.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let children = s.active().unwrap().doc.layers[0].children().unwrap();
        assert_eq!(children.len(), 1);
        let members = children[0].children().unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!((members[0].name.as_ref(), members[0].opacity), (layer.name.as_ref(), 0.5));
        assert!(matches!(members[0].kind, vectorcraft_doc::NodeKind::Group { .. }));
    }

    /// Undo takes back the edits that came before a placing batch in the same `command.batch`.
    #[test]
    fn a_placing_batch_keeps_the_undo_of_the_steps_before_it() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-nested");
        write_svg(&dir, "a.svg", "#f00");
        let mut s = target();
        let steps = s.active().unwrap().history.undo.len();
        let place = json!({"folder": dir.to_string_lossy(), "placeInSameDocument": true, "commands": [{"command": "object.unlockAll"}]});
        let commands = json!([
            {"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 20, "height": 20}},
            {"command": "action.batch", "params": place},
        ]);
        s.execute("command.batch", &json!({"commands": commands})).unwrap();
        assert_eq!(placed_groups(&s).len(), 2, "the rectangle and the file's group");
        while s.active().unwrap().history.undo.len() > steps {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        assert!(placed_groups(&s).is_empty());
    }

    /// A batch or a script that runs as a step of a `command.batch` leaves the rest of that batch running as a batch: an
    /// edit after it stays when a later step makes another document active.
    #[test]
    fn a_batch_goes_on_after_a_step_that_runs_steps_of_its_own() {
        for step in steps_that_run_steps() {
            let mut s = with_data_sets(&["A"]);
            s.execute("file.new", &json!({})).unwrap();
            s.execute("document.activate", &json!({"index": 0})).unwrap();
            let commands = json!([
                step,
                {"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 20, "height": 20}},
                {"command": "document.activate", "params": {"index": 1}},
            ]);
            s.execute("command.batch", &json!({"commands": commands})).unwrap();
            assert_eq!(s.documents()[0].doc.layers[0].children().unwrap().len(), 1, "{step}: the rectangle stays");
        }
    }

    /// When a step after a nested batch or a script fails, the undo group that an earlier step canceled is open again,
    /// with its journal entries.
    #[test]
    fn a_batch_that_fails_after_a_nested_run_gives_back_the_canceled_undo_group() {
        for step in steps_that_run_steps() {
            let mut s = with_data_sets(&["A"]);
            s.execute("edit.undoGroup.begin", &json!({})).unwrap();
            s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
            let journal = s.journal.clone();
            let end = json!({"command": "edit.undoGroup.end", "params": {"cancel": true}});
            let commands = json!([end, step, {"command": "object.align", "params": {}}]);
            let error = s.execute("command.batch", &json!({"commands": commands})).unwrap_err().to_string();
            assert!(error.contains("batch step 2 (`object.align`) failed"), "{step}: {error}");
            assert_eq!(s.journal, journal, "{step}");
            assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1, "{step}: the rectangle is back");
            s.execute("edit.undoGroup.end", &json!({})).unwrap();
        }
    }

    /// Batch steps that run commands of their own.
    fn steps_that_run_steps() -> [Value; 2] {
        [
            json!({"command": "action.batch", "params": {"source": "datasets", "commands": [{"command": "object.unlockAll"}]}}),
            json!({"command": "script.run", "params": {"source": "vc.run('object.unlockAll', {});", "name": "t.js"}}),
        ]
    }

    /// The row of a placed file names the linked file that was not found; other rows have no warnings.
    #[test]
    fn batch_placing_gives_the_warnings_of_each_file() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-warnings");
        write_svg(&dir, "a.svg", "#f00");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><image href="gone.png" width="20" height="20"/></svg>"#;
        std::fs::write(dir.join("b.svg"), svg).unwrap();
        let r = place_batch(&mut target(), &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(r["processed"][0].get("warnings").is_none(), "{r}");
        let warnings = r["processed"][1]["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().filter(|w| w.as_str().unwrap().contains("gone.png")).count(), 1, "{warnings:?}");
    }

    /// A clip that shows no art does not move the group off center, as with File › Place.
    #[test]
    fn batch_placing_centers_an_svg_without_its_empty_clips() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-empty-clip");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">
            <defs><clipPath id="window"><rect x="225" y="155" width="100" height="80"/></clipPath></defs>
            <rect x="10" y="10" width="10" height="20"/>
            <g clip-path="url(#window)"><rect x="240" y="170" width="30" height="40" style="display:none"/></g>
        </svg>"#;
        std::fs::write(dir.join("a.svg"), svg).unwrap();
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let layer = &s.active().unwrap().doc.layers[0];
        let mut centers = Vec::new();
        for node in layer.children().unwrap() {
            node.walk(&mut |n| {
                if let Some(b) = n.geometric_bounds().filter(|b| n.children().is_none() && b.width() == 10.0) {
                    centers.push(b.center());
                }
            });
        }
        assert_eq!(centers.len(), 1, "the visible rectangle");
        assert!((centers[0].x - 300.0).abs() < 1e-6 && (centers[0].y - 200.0).abs() < 1e-6, "{centers:?}");
    }

    /// A file whose steps fail is closed too, so its row keeps the warnings of opening it.
    #[test]
    fn batch_placing_keeps_the_warnings_of_a_failed_file() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-failed-warnings");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><image href="gone.png" width="20" height="20"/></svg>"#;
        std::fs::write(dir.join("a.svg"), svg).unwrap();
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({"commands": [{"command": "object.align", "params": {}}]})).unwrap();
        let row = &r["processed"][0];
        assert!(row["error"].as_str().unwrap().contains("`object.align`"), "{r}");
        let warnings = row["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("gone.png")), "{r}");
        assert_eq!(s.documents().len(), 1);
    }

    /// A file that is not placed leaves the groups placed before it selected, not what its steps
    /// selected in their document.
    #[test]
    fn batch_placing_selects_its_groups_after_a_failed_file() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-failed-selection");
        write_svg(&dir, "a.svg", "#f00");
        std::fs::write(dir.join("b.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"/>"#).unwrap();
        let mut s = target();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        let steps = json!([{"command": "document.activate", "params": {"index": 0}}, {"command": "select.all"}]);
        let r = place_batch(&mut s, &dir, json!({"commands": steps})).unwrap();
        assert_eq!((&r["count"], &r["failed"]), (&json!(2), &json!(1)), "{r}");
        let placed = r["processed"][0]["placed"].as_u64().unwrap();
        assert_eq!(s.active().unwrap().selection.objects, [vectorcraft_doc::NodeId(placed)]);
    }

    /// The frames of a thread are one thread in the document they are placed in, by a batch, by
    /// File › Place without Link and by Break Link, and the second frame's list goes on counting.
    #[test]
    fn batch_placing_keeps_threaded_type_threaded() {
        // The text and list count of each frame of the active document's one thread.
        let thread = |s: &Session| {
            let doc = &s.active().unwrap().doc;
            assert_eq!(doc.text_threads.len(), 1);
            let texts = doc.text_threads[0].iter().map(|id| match &doc.node(*id).unwrap().kind {
                vectorcraft_doc::NodeKind::Text(t) => (t.plain_text(), t.list_count),
                _ => panic!("a thread joins text frames"),
            });
            texts.collect::<Vec<_>>()
        };
        let dir = vectorcraft_testkit::TempDir::new("batch-place-threads");
        let path = dir.join("a.vectorcraft").to_string_lossy().into_owned();
        let mut source = Session::new();
        source.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
        let items = (1..=10).map(|i| format!("Item {i}")).collect::<Vec<_>>().join("\n");
        let area = json!({"x": 10, "y": 10, "text": items, "area": {"width": 150, "height": 60}});
        let a = source.execute("text.create", &area).unwrap()["id"].clone();
        let b = source.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].clone();
        source.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        source.execute("text.thread.create", &json!({})).unwrap();
        source.execute("text.setFormat", &json!({"ids": [a, b], "list": "number"})).unwrap();
        source.execute("document.save", &json!({"path": path})).unwrap();
        let expected = thread(&source);
        assert!(expected.len() == 2 && expected[1].1 > 0, "{expected:?}");

        let mut batch = target();
        let r = place_batch(&mut batch, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(thread(&batch), expected, "the batch");
        let mut placed = target();
        placed.execute("file.place", &json!({"path": path, "link": false})).unwrap();
        assert_eq!(thread(&placed), expected, "File › Place");
        let mut linked = target();
        let ids = linked.execute("file.place", &json!({"path": path, "link": true})).unwrap()["ids"].clone();
        assert!(linked.active().unwrap().doc.text_threads.is_empty());
        linked.execute("links.embed", &json!({"ids": ids})).unwrap();
        assert_eq!(thread(&linked), expected, "Break Link");
    }

    /// A 100×80 pt document at `path` that shows `art`.
    fn write_document(path: &std::path::Path, art: impl FnOnce(&mut vectorcraft_doc::Document) -> vectorcraft_doc::Node) {
        let mut doc = vectorcraft_doc::Document::new(100.0, 80.0);
        let art = art(&mut doc);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, art).unwrap();
        std::fs::write(path, vectorcraft_format::save_file(&doc)).unwrap();
    }

    /// A 20×20 pt square of `doc` with its left edge at `x`.
    fn square_at(doc: &mut vectorcraft_doc::Document, x: f64) -> vectorcraft_doc::Node {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 10.0, x + 20.0, 30.0));
        vectorcraft_doc::Node::path(doc.alloc_id(), path, Default::default())
    }

    /// The template layers in a group and the hidden layers in an opacity mask are not placed, and
    /// art on them near the edge of the canvas does not keep the file out.
    #[test]
    fn batch_placing_leaves_out_template_layers_in_groups() {
        use vectorcraft_doc::{Document, LayerColor, Node, NodeKind, OpacityMask};

        /// A group of a square and a layer that is a template, or else hidden, its art far out.
        fn group(doc: &mut Document, is_template: bool) -> Node {
            let shown = square_at(doc, 10.0);
            let far = square_at(doc, 3_999_900.0);
            let mut left_out = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
            left_out.visible = is_template;
            if let NodeKind::Layer { children, template, .. } = &mut left_out.kind {
                children.push(far.into());
                *template = is_template;
            }
            Node::group(doc.alloc_id(), vec![shown.into(), left_out.into()])
        }
        let dir = vectorcraft_testkit::TempDir::new("batch-place-template-in-group");
        write_document(&dir.join("a.vectorcraft"), |doc| {
            let mask = group(doc, false);
            let mut art = group(doc, true);
            art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            art
        });
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let (mut paths, mut layers) = (0, 0);
        for node in s.active().unwrap().doc.layers[0].children().unwrap() {
            vectorcraft_doc::swatches::walk_with_masks(node, &mut |n| {
                paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
                layers += usize::from(n.is_layer());
            });
        }
        assert_eq!((paths, layers), (2, 0), "the square and the one in its mask");
    }

    /// [`square_at`] made into a guide.
    fn guide_at(doc: &mut vectorcraft_doc::Document, x: f64) -> vectorcraft_doc::Node {
        let mut path = square_at(doc, x);
        if let vectorcraft_doc::NodeKind::Path { guide, .. } = &mut path.kind {
            *guide = true;
        }
        path
    }

    /// The guides in a group and in an opacity mask are not placed, and a guide near the edge of the
    /// canvas does not keep the file out. The clipping path of a group stays, and so does a path of
    /// a compound path that is a guide, because the compound path draws it.
    #[test]
    fn batch_placing_leaves_out_guides_in_groups() {
        use vectorcraft_doc::{Node, NodeKind, OpacityMask};

        const FAR: f64 = 3_999_900.0;
        let dir = vectorcraft_testkit::TempDir::new("batch-place-guide-in-group");
        write_document(&dir.join("a.vectorcraft"), |doc| {
            let mask = vec![square_at(doc, 10.0).into(), guide_at(doc, FAR).into()];
            let mask = Node::group(doc.alloc_id(), mask);
            let compound = vec![square_at(doc, 10.0).into(), guide_at(doc, 40.0).into()];
            let compound = Node::new(doc.alloc_id(), NodeKind::Compound { children: compound, rule: Default::default() });
            let mut clipping = square_at(doc, 10.0);
            if let NodeKind::Path { clipping, .. } = &mut clipping.kind {
                *clipping = true;
            }
            let clipped = vec![clipping.into(), square_at(doc, 10.0).into(), guide_at(doc, FAR).into()];
            let clipped = Node::new(doc.alloc_id(), NodeKind::Group { children: clipped, clip: true });
            let members = vec![compound.into(), clipped.into(), guide_at(doc, FAR).into()];
            let mut art = Node::group(doc.alloc_id(), members);
            art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            art
        });
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let (mut paths, mut guides, mut clipping_paths) = (0, 0, 0);
        for node in s.active().unwrap().doc.layers[0].children().unwrap() {
            vectorcraft_doc::swatches::walk_with_masks(node, &mut |n| {
                paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
                guides += usize::from(n.is_guide());
                clipping_paths += usize::from(matches!(n.kind, NodeKind::Path { clipping: true, .. }));
            });
        }
        // The mask's square, the compound path's square and guide, and the clipped square and its clipping path.
        assert_eq!((paths, guides, clipping_paths), (5, 1, 1));
    }

    /// A guide stays in a group or layer whose gradient spans it, and in a group inside that one, so
    /// the gradient runs over the same box as in the file.
    #[test]
    fn batch_placing_keeps_a_guide_that_a_gradient_spans() {
        use vectorcraft_color::{Gradient, GradientPaint, Paint};
        use vectorcraft_doc::{AppearanceItem, FillLayer, Node};

        // The gradient is on a group with a guide, or on the layer, with a guide beside the group.
        for on_layer in [false, true] {
            let dir = vectorcraft_testkit::TempDir::new("batch-place-gradient-guide");
            write_document(&dir.join("a.vectorcraft"), |doc| {
                let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
                let fill = vec![AppearanceItem::Fill(FillLayer::new(gradient))];
                let inner = vec![square_at(doc, 10.0).into(), guide_at(doc, 40.0).into()];
                let inner = Node::group(doc.alloc_id(), inner);
                let guide = guide_at(doc, 70.0);
                if on_layer {
                    let layer = doc.layers[0].id;
                    doc.insert(Some(layer), 0, guide).unwrap();
                    std::sync::Arc::make_mut(&mut doc.layers[0]).appearance.items = fill;
                    return inner;
                }
                let mut group = Node::group(doc.alloc_id(), vec![inner.into(), guide.into()]);
                group.appearance.items = fill;
                group
            });
            let mut s = target();
            let r = place_batch(&mut s, &dir, json!({})).unwrap();
            assert_eq!(r["failed"], 0, "{r}");
            let bounds = placed_groups(&s)[0].1;
            assert!((bounds.width() - 80.0).abs() < 1e-6, "on_layer {on_layer}, from the square to the far guide: {bounds:?}");
        }
    }

    /// A file whose opacity-mask art would leave the canvas is not placed.
    #[test]
    fn batch_placing_checks_where_opacity_masks_lie() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-far-mask");
        write_document(&dir.join("a.vectorcraft"), |doc| {
            let mut art = square_at(doc, 10.0);
            let mask = square_at(doc, 3_999_900.0);
            art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, false)));
            art
        });
        let mut s = target();
        let r = place_batch(&mut s, &dir, json!({})).unwrap();
        let error = r["processed"][0]["error"].as_str().unwrap();
        assert!(error.contains("placed art lies outside the canvas"), "{error}");
        assert!(placed_groups(&s).is_empty());
    }

    /// With Override Open off, the document a step opens stays open and the file is still placed.
    #[test]
    fn batch_placing_leaves_the_documents_a_step_opens() {
        let dir = vectorcraft_testkit::TempDir::new("batch-place-opens");
        let other = vectorcraft_testkit::TempDir::new("batch-place-opens-other");
        write_svg(&dir, "a.svg", "#f00");
        let extra = write_svg(&other, "extra.svg", "#00f");
        let mut s = target();
        let uid = s.active().unwrap().uid;
        let open = json!([{"command": "document.open", "params": {"path": extra.to_string_lossy()}}]);
        let r = place_batch(&mut s, &dir, json!({"overrideOpen": false, "commands": open})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(s.documents().len(), 2);
        assert_eq!(s.active().unwrap().uid, uid);
        assert_eq!(placed_groups(&s).iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["a.svg"]);
    }

    #[test]
    fn batch_numbers_a_font_export_that_would_replace_its_open_source() {
        let dir = vectorcraft_testkit::TempDir::new("batch-font-over-source");
        let source = write_svg(&dir, "A.svg", "#f00");
        let before = std::fs::read(&source).unwrap();

        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": (dir.to_string_lossy()),
                    "destination": "none",
                    "destinationFolder": (dir.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((dir.join("A-2.svg"))), "{result}");
        assert_eq!(std::fs::read(&source).unwrap(), before);
    }

    /// A drawing with a file of its own still holds the name of the file it was read from, which the
    /// font exports refuse as a destination, also when that file is no longer on disk.
    #[test]
    fn batch_numbers_font_exports_past_the_file_a_saved_drawing_was_read_from() {
        let dest = vectorcraft_testkit::TempDir::new("batch-font-read-from");
        let other = vectorcraft_testkit::TempDir::new("batch-font-read-from-saved");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let state = s.active_mut().unwrap();
        state.path = Some(other.join("Saved.vectorcraft").to_string_lossy().into_owned());
        state.links_from = Some(dest.join("Alpha.svg").to_string_lossy().into_owned());

        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((dest.join("Alpha-2.svg"))), "{result}");
    }

    #[test]
    fn batch_numbers_font_exports_past_another_open_drawings_file() {
        let dest = vectorcraft_testkit::TempDir::new("batch-font-other-drawing");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        s.active_mut().unwrap().path = Some(dest.join("Alpha.svg").to_string_lossy().into_owned());
        assert!(s.set_active(0));

        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((dest.join("Alpha-2.svg"))), "{result}");
        assert!(dest.join("Alpha-2.svg").is_file());
    }

    /// Override Export points a font collection step at the destination folder, so each data set
    /// writes its own collection instead of replacing the recorded file.
    #[test]
    fn batch_redirects_font_collection_exports_for_each_data_set() {
        let dest = vectorcraft_testkit::TempDir::new("batch-font-collection");
        let elsewhere = vectorcraft_testkit::TempDir::new("batch-font-collection-recorded");
        let recorded = elsewhere.join("Recorded.ttc");
        let mut s = font_family_with_data_sets();

        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [
                        {"command": "document.exportFontCollection", "params": {"format": "ttc", "path": (recorded.to_string_lossy())}},
                        {"command": "document.exportFontCollection", "params": {"format": "ttc", "path": (recorded.to_string_lossy())}},
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        for (index, name) in ["Alpha", "Beta"].into_iter().enumerate() {
            let results = &result["processed"][index]["result"]["results"];
            assert_eq!(results[0]["path"], json!((dest.join(format!("{name}.ttc")))), "{name} collection: {result}");
            assert_eq!(results[1]["path"], json!((dest.join(format!("{name}-2.ttc")))), "{name} second collection: {result}");
            assert!(dest.join(format!("{name}.ttc")).is_file(), "{name}.ttc written");
        }
        assert!(!recorded.exists(), "the recorded collection path is not written");
    }

    /// A Save As step that moves the document elsewhere does not free its input file's name.
    #[test]
    fn batch_numbers_a_font_export_over_its_input_after_a_save_as() {
        let dir = vectorcraft_testkit::TempDir::new("batch-font-over-input-after-save-as");
        let source = write_svg(&dir, "A.svg", "#f00");
        let before = std::fs::read(&source).unwrap();
        let other = vectorcraft_testkit::TempDir::new("batch-font-save-as-elsewhere");
        let moved = other.join("Moved.vectorcraft");

        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": (dir.to_string_lossy()),
                    "destination": "none",
                    "destinationFolder": (dir.to_string_lossy()),
                    "overrideSave": false,
                    "overrideExport": true,
                    "commands": [
                        {"command": "file.saveAs", "params": {"path": (moved.to_string_lossy())}},
                        {"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}},
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert!(moved.exists(), "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][1]["path"], json!((dir.join("A-2.svg"))), "{result}");
        assert_eq!(std::fs::read(&source).unwrap(), before);
    }

    /// A redirected font export gets a numbered path and preserves its imported source.
    #[test]
    fn batch_numbers_a_font_export_that_would_replace_its_imported_source() {
        let dir = vectorcraft_testkit::TempDir::new("batch-font-over-imported-source");
        let source = dir.join("A.svg");
        let mut drawing = Session::new();
        drawing.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        drawing.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
        // The embedded template opens untitled and retains the vector outline for the glyph.
        std::sync::Arc::make_mut(&mut drawing.doc_mut().unwrap().doc).template = true;
        drawing.execute("document.export", &json!({"path": source, "format": "svg", "preserveEditing": true})).unwrap();
        let before = std::fs::read(&source).unwrap();

        let mut session = Session::new();
        let result = session
            .execute(
                "action.batch",
                &json!({
                    "folder": (dir.to_string_lossy()),
                    "destination": "none",
                    "destinationFolder": (dir.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let opened = session.doc().unwrap();
        assert!(opened.path.is_none());
        assert_eq!(opened.links_from.as_deref().map(Path::new), Some(source.as_path()));
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((dir.join("A-2.svg"))), "{result}");
        assert_eq!(std::fs::read(&source).unwrap(), before);
    }

    /// A linked destination folder gets a numbered font export and preserves the source drawing.
    #[cfg(unix)]
    #[test]
    fn batch_numbers_a_font_export_through_a_linked_destination_folder() {
        let dir = vectorcraft_testkit::TempDir::new("batch-font-linked-source");
        let source = write_svg(&dir, "A.svg", "#f00");
        let before = std::fs::read(&source).unwrap();
        let link_dir = vectorcraft_testkit::TempDir::new("batch-font-linked-destination");
        let link = link_dir.join("linked");
        std::os::unix::fs::symlink(&dir, &link).unwrap();

        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": (dir.to_string_lossy()),
                    "destination": "none",
                    "destinationFolder": (link.to_string_lossy()),
                    "overrideExport": true,
                    "commands": [{"command": "document.exportFont", "params": {"format": "svg", "family": "Proof", "sequence": "A"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(result["processed"][0]["result"]["results"][0]["path"], json!((link.join("A-2.svg"))), "{result}");
        assert_eq!(std::fs::read(&source).unwrap(), before);
    }

    #[test]
    fn batch_folder_reserves_the_actual_numbered_export() {
        let root = vectorcraft_testkit::TempDir::new("batch-folder-numbered-export");
        let (src, dest) = (root.join("src"), root.join("dest"));
        let sub = src.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir(&dest).unwrap();
        write_svg(&src, "A.svg", "#f00");
        write_svg(&sub, "A-3.svg", "#0f0");
        let existing = dest.join("A-2.svg");
        std::fs::write(&existing, b"keep").unwrap();

        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": src,
                    "includeSubdirs": true,
                    "destination": "folder",
                    "destinationFolder": dest,
                    "overrideExport": true,
                    "commands": [{"command": "document.export", "params": {"format": "svg"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["count"], 2, "{result}");
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(std::fs::read(&existing).unwrap(), b"keep");
        let first_export = &result["processed"][0]["result"]["results"][0]["path"];
        assert_eq!(first_export, &json!((dest.join("A-3.svg"))));
        assert_eq!(file_names(&dest).len(), 5, "expected four distinct batch outputs and the existing file: {result}");
    }

    #[test]
    fn batch_refuses_options_of_the_wrong_type_before_it_writes() {
        let src = tmp("types-src");
        let dest = tmp("types-dest");
        write_svg(&src, "a.svg", "#f00");
        let mut s = Session::new();
        let cases = [
            ("stopOnError", json!("false"), "`stopOnError` must be true or false"),
            ("overrideOpen", json!(0), "`overrideOpen` must be true or false"),
            ("overrideSave", json!("true"), "`overrideSave` must be true or false"),
            ("overrideExport", json!([]), "`overrideExport` must be true or false"),
            ("includeSubdirs", json!(1), "`includeSubdirs` must be true or false"),
            ("source", json!(1), "`source` must be a string"),
            ("source", json!("files"), "`source` must be `folder` or `datasets`"),
            ("destination", json!(true), "`destination` must be a string"),
            ("destination", json!("nowhere"), "`destination` must be `none`, `saveAndClose` or `folder`"),
            ("folder", json!(5), "`folder` must be a string"),
            ("label", json!(5), "`label` must be a string"),
            ("datasetFileNaming", json!(3), "`datasetFileNaming` must be a string"),
        ];
        for (key, value, message) in cases {
            let out = dest.join(key);
            let mut p = json!({
                "folder": src.to_string_lossy(),
                "destination": "folder",
                "destinationFolder": out.to_string_lossy(),
                "commands": [{"command": "object.unlockAll", "params": {}}],
            });
            p[key] = value;
            let e = s.execute("action.batch", &p).unwrap_err().to_string();
            assert!(e.contains(message), "{key}: {e}");
            assert!(!out.exists(), "{key}: the destination folder was created");
        }
        let e = s
            .execute("action.batch", &json!({"folder": src.to_string_lossy(), "destination": "folder", "destinationFolder": 7, "commands": [{"command": "object.unlockAll"}]}))
            .unwrap_err()
            .to_string();
        assert!(e.contains("`destinationFolder` must be a string"), "{e}");
        assert!(s.active().is_none(), "no file was opened");
        // Saving to a folder needs the folder.
        let e = s
            .execute(
                "action.batch",
                &json!({"folder": src.to_string_lossy(), "destination": "folder", "commands": [{"command": "object.unlockAll"}]}),
            )
            .unwrap_err()
            .to_string();
        assert!(e.contains("`destinationFolder` is required when destination is `folder`"), "{e}");
        assert!(s.active().is_none(), "no file was opened");
        assert_eq!(std::fs::read_dir(&src).unwrap().count(), 1, "nothing was written next to the source file");
    }

    #[cfg(unix)]
    #[test]
    fn batch_folder_keeps_backslash_in_source_file_name() {
        let src = tmp("backslash-src");
        let dest = tmp("backslash-dest");
        write_svg(&src, "a\\b.svg", "#f00");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "folder",
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "stopOnError": true,
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["count"], 1, "{r}");
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(r["stopped"], false, "{r}");
        assert!(dest.join("a\\b.svg").is_file(), "{r}");
    }

    #[cfg(unix)]
    #[test]
    fn batch_folder_override_export_keeps_backslash_in_source_file_name() {
        let src = tmp("backslash-export-src");
        let dest = tmp("backslash-export-dest");
        write_svg(&src, "a\\b.svg", "#f00");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "folder",
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "stopOnError": true,
                    "commands": [{"command": "document.export", "params": {"format": "svg"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["count"], 1, "{r}");
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(r["stopped"], false, "{r}");
        assert_eq!(file_names(&dest), ["a\\b-2.svg", "a\\b.svg"], "{r}");
    }

    #[test]
    fn batch_skips_open_steps_when_override_open() {
        let src = tmp("open");
        let dest = tmp("open-out");
        write_svg(&src, "only.svg", "#00f");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "overrideOpen": true,
                    "commands": [
                        {"command": "document.open", "params": {"path": "/no/such/file.svg"}},
                        {"command": "object.unlockAll", "params": {}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(dest.join("only.svg").is_file());
    }

    /// Override Export names each file with the extension of the format the step names, however
    /// the step spells it; a format given by one of its extensions keeps that extension.
    #[test]
    fn batch_override_export_names_files_with_the_format_s_extension() {
        let src = tmp("ext-src");
        write_svg(&src, "a.svg", "#f00");
        let cases = [(".svg", "a.svg"), ("SVG", "a.svg"), ("svg", "a.svg"), ("png8", "a.png"), ("template", "a.vctemplate"), (".JPEG", "a.jpeg")];
        for (i, (format, want)) in cases.into_iter().enumerate() {
            let dest = tmp(&format!("ext-out-{i}"));
            let mut s = Session::new();
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "folder": src.to_string_lossy(),
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": [{"command": "document.export", "params": {"format": format}}]
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{format}: {r}");
            assert_eq!(file_names(&dest), [want], "{format}: {r}");
        }
        // An unknown format keeps its spelling, and the step fails with the export's error.
        let dest = tmp("ext-out-unknown");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "xyz"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        assert!(r["processed"][0]["error"].as_str().is_some_and(|e| e.contains("unknown format `xyz`")), "{r}");
        assert!(file_names(&dest).is_empty(), "{r}");
    }

    /// Override Export writes an Export for Screens step's files into a folder for each source file
    /// inside the destination folder, under the names the export gives them, whether the step names
    /// a folder of its own, takes one from an export preset or names none. With Override Export off,
    /// the files go to the step's folder.
    #[test]
    fn batch_override_export_sends_export_for_screens_files_to_the_destination_folder() {
        let src = tmp("screens-src");
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src, "b.svg", "#0f0");
        let own = tmp("screens-own");
        let svg = json!([{"format": "svg"}]);
        let preset = json!({"name": "Own Folder", "settings": {"formats": svg, "folder": own.to_string_lossy()}});
        let steps = [json!({"folder": own.to_string_lossy(), "formats": svg}), json!({"exportPreset": "Own Folder"}), json!({"formats": svg})];
        for (i, params) in steps.into_iter().enumerate() {
            let dest = tmp(&format!("screens-out-{i}"));
            let mut s = Session::new();
            s.execute("document.exportPresets.save", &preset).unwrap();
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "folder": src.to_string_lossy(),
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": [{"command": "document.exportForScreens", "params": params}]
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{params}: {r}");
            assert_eq!(file_names(&dest), ["a", "b"], "{params}: {r}");
            for stem in ["a", "b"] {
                assert_eq!(file_names(&dest.join(stem)), ["Artboard-1.svg"], "{params}: {r}");
            }
            assert!(file_names(&own).is_empty(), "{params}: {r}");
        }
        let dest = tmp("screens-out-off");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "overrideExport": false,
                    "commands": [{"command": "document.exportForScreens", "params": {"folder": own.to_string_lossy(), "formats": svg}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&own), ["Artboard-1.svg"], "{r}");
        assert!(file_names(&dest).is_empty(), "{r}");
    }

    /// Two source files with the same name in different subfolders get Export for Screens folders of
    /// their own: the second one's folder is numbered, as a repeated data set name is.
    #[test]
    fn batch_override_export_numbers_export_for_screens_folders_of_files_with_the_same_name() {
        let src = tmp("screens-same-src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src.join("sub"), "a.svg", "#0f0");
        let dest = tmp("screens-same-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "includeSubdirs": true,
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        for folder in file_names(&dest) {
            println!("{folder}/: {:?}", file_names(&dest.join(&folder)));
        }
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a", "a-2"], "{r}");
        for (folder, fill) in [("a", "#ff0000"), ("a-2", "#00ff00")] {
            assert_eq!(file_names(&dest.join(folder)), ["Artboard-1.svg"], "{r}");
            let svg = std::fs::read_to_string(dest.join(folder).join("Artboard-1.svg")).unwrap();
            assert!(svg.contains(fill), "{folder}: {svg}");
        }
    }

    /// Source file names that differ only in case (`a.svg` and `sub/A.svg`) get Export for Screens
    /// folders of their own: names are compared without case, so the second folder is numbered,
    /// since Windows and macOS would make `a` and `A` one folder.
    #[test]
    fn batch_override_export_numbers_folders_that_differ_only_in_case() {
        let src = tmp("screens-case-src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src.join("sub"), "A.svg", "#0f0");
        let dest = tmp("screens-case-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "includeSubdirs": true,
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["A-2", "a"], "{r}");
        for (folder, fill) in [("a", "#ff0000"), ("A-2", "#00ff00")] {
            assert_eq!(file_names(&dest.join(folder)), ["Artboard-1.svg"], "{r}");
            let svg = std::fs::read_to_string(dest.join(folder).join("Artboard-1.svg")).unwrap();
            assert!(svg.contains(fill), "{folder}: {svg}");
        }
    }

    /// A source file with nothing left of its name without its extension (` .svg`) gets the folder
    /// `file`, numbered before a source file named `file.svg` takes it.
    #[test]
    fn batch_override_export_names_the_folder_of_an_empty_name_file() {
        let src = tmp("screens-empty-src");
        write_svg(&src, " .svg", "#f00");
        write_svg(&src, "file.svg", "#0f0");
        let dest = tmp("screens-empty-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["file", "file-2"], "{r}");
        for (folder, fill) in [("file", "#ff0000"), ("file-2", "#00ff00")] {
            assert_eq!(file_names(&dest.join(folder)), ["Artboard-1.svg"], "{r}");
            let svg = std::fs::read_to_string(dest.join(folder).join("Artboard-1.svg")).unwrap();
            assert!(svg.contains(fill), "{folder}: {svg}");
        }
    }

    /// A source file whose name without its extension ends in a period (`a..svg`) gets the folder
    /// name without it, numbered after the folder of `a.svg`: Windows drops the period from a folder
    /// name, so `a.` and `a` would be one folder there.
    #[test]
    fn batch_override_export_numbers_folders_that_differ_by_a_trailing_period() {
        let src = tmp("screens-period-src");
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src, "a..svg", "#0f0");
        let dest = tmp("screens-period-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a", "a-2"], "{r}");
        for folder in ["a", "a-2"] {
            assert_eq!(file_names(&dest.join(folder)), ["Artboard-1.svg"], "{r}");
        }
    }

    /// A source file's Export for Screens folder does not take the name of a file the Folder
    /// destination saved for an earlier source: `a.svg` is saved as `a.svg`, so the folder of
    /// `a.svg.svg` is numbered.
    #[test]
    fn batch_override_export_numbers_folders_named_like_a_saved_file() {
        let src = tmp("screens-file-src");
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src, "a.svg.svg", "#0f0");
        let dest = tmp("screens-file-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a", "a.svg", "a.svg-2", "a.svg-2.svg"], "{r}");
        for folder in ["a", "a.svg-2"] {
            assert_eq!(file_names(&dest.join(folder)), ["Artboard-1.svg"], "{r}");
        }
    }

    /// With the destination folder the same as the source folder, a file's output does not replace
    /// another source file before Batch opens it: `a..svg` would be saved as `a.svg`, so it is saved
    /// as `a-2.svg`, and `a.svg` is saved over itself.
    #[test]
    fn batch_does_not_save_over_another_source_file_in_the_destination_folder() {
        let src = tmp("in-place");
        write_svg(&src, "a..svg", "#f00");
        write_svg(&src, "a.svg", "#0f0");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": src.to_string_lossy(),
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&src), ["a-2.svg", "a..svg", "a.svg"], "{r}");
        for (file, fill) in [("a-2.svg", "#ff0000"), ("a.svg", "#00ff00")] {
            let svg = std::fs::read_to_string(src.join(file)).unwrap();
            assert!(svg.contains(fill), "{file}: {svg}");
        }
    }

    /// With the destination folder the same as the source folder and `includeSubdirs`, an Export for
    /// Screens folder does not take the name of a subfolder that holds source files: the folder of
    /// `a.svg` is `a-2`, so `a/Artboard-1.svg` is opened as it was.
    #[test]
    fn batch_does_not_export_into_a_source_subfolder() {
        let src = tmp("in-place-sub");
        std::fs::create_dir_all(src.join("a")).unwrap();
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src.join("a"), "Artboard-1.svg", "#0f0");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "includeSubdirs": true,
                    "destinationFolder": src.to_string_lossy(),
                    "commands": [{"command": "document.exportForScreens", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        let source = std::fs::read_to_string(src.join("a").join("Artboard-1.svg")).unwrap();
        assert!(source.contains("fill=\"#0f0\""), "{r}: {source}");
        let export = std::fs::read_to_string(src.join("a-2").join("Artboard-1.svg")).unwrap();
        assert!(export.contains("#ff0000"), "{r}: {export}");
    }

    /// With the destination folder the same as the source folder, a save's artboard files do not
    /// replace another source file: `a.vectorcraft` would also write `a-Artboard-1.vectorcraft`, so
    /// it is saved as `a-2`.
    #[test]
    fn batch_does_not_save_artboard_files_over_another_source_file() {
        let src = tmp("in-place-artboards");
        let mut s = Session::new();
        for (name, width) in [("a.vectorcraft", 20), ("a-Artboard-1.vectorcraft", 30)] {
            s.execute("file.new", &json!({"width": width, "height": 20, "artboards": 1})).unwrap();
            s.execute("document.save", &json!({"path": src.join(name).to_string_lossy()})).unwrap();
        }
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": src.to_string_lossy(),
                    "commands": [{"command": "document.save", "params": {"separateArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(
            file_names(&src),
            ["a-2-Artboard-1.vectorcraft", "a-2.vectorcraft", "a-Artboard-1-Artboard-1.vectorcraft", "a-Artboard-1.vectorcraft", "a.vectorcraft"],
            "{r}"
        );
        s.execute("document.open", &json!({"path": src.join("a-Artboard-1.vectorcraft").to_string_lossy()})).unwrap();
        assert_eq!(s.doc().unwrap().doc.artboards[0].rect.width(), 30.0, "{r}");
    }

    /// Data sets whose names differ only by a trailing period (`a` and `a.`) get Export Assets
    /// folders of their own: the second one's folder is numbered.
    #[test]
    fn batch_override_export_numbers_data_set_folders_that_differ_by_a_trailing_period() {
        let dest = tmp("assets-period-out");
        let mut s = with_data_sets(&["a", "a."]);
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("assets.add", &json!({"ids": [id], "name": "Logo"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "assets.export", "params": {"formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_a", "Untitled_a-2"], "{r}");
        for folder in ["Untitled_a", "Untitled_a-2"] {
            assert_eq!(file_names(&dest.join(folder)), ["Logo.svg"], "{r}");
        }
    }

    /// Two source files with the same name in different subfolders are saved under names of their
    /// own, by Override Save and by the Folder destination: the second one's name is numbered.
    #[test]
    fn batch_numbers_saved_files_of_source_files_with_the_same_name() {
        let src = tmp("save-same-src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src.join("sub"), "a.svg", "#0f0");
        let save = json!([{"command": "file.saveAs", "params": {"format": "svg"}}]);
        let unlock = json!([{"command": "object.unlockAll", "params": {}}]);
        for (tag, destination, commands) in [("save", "none", save), ("folder", "folder", unlock)] {
            let dest = tmp(&format!("save-same-{tag}"));
            let mut s = Session::new();
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "folder": src.to_string_lossy(),
                        "includeSubdirs": true,
                        "destination": destination,
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": commands
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{tag}: {r}");
            for (file, fill) in [("a.svg", "#ff0000"), ("a-2.svg", "#00ff00")] {
                let svg = std::fs::read_to_string(dest.join(file)).unwrap();
                assert!(svg.contains(fill), "{tag}: {file}: {svg}");
            }
        }
    }

    /// A file that was in the destination folder before the batch keeps its contents: Override
    /// Export, Override Save and the Folder destination number the source file's name as they do
    /// over data sets, so `a.svg` writes `a-2.svg`.
    #[test]
    fn batch_keeps_a_file_already_in_the_destination_folder() {
        let src = tmp("keep-existing-src");
        write_svg(&src, "a.svg", "#f00");
        let export = json!([{"command": "document.export", "params": {"format": "svg"}}]);
        let save = json!([{"command": "file.saveAs", "params": {"format": "svg"}}]);
        let unlock = json!([{"command": "object.unlockAll", "params": {}}]);
        for (tag, destination, commands) in [("export", "none", export), ("save", "none", save), ("folder", "folder", unlock)] {
            let dest = tmp(&format!("keep-existing-{tag}"));
            std::fs::write(dest.join("a.svg"), b"keep").unwrap();
            let mut s = Session::new();
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "folder": src.to_string_lossy(),
                        "destination": destination,
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": commands
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join("a.svg")).unwrap(), b"keep", "{tag}: {r}");
            assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{tag}: {r}");
            let svg = std::fs::read_to_string(dest.join("a-2.svg")).unwrap();
            assert!(svg.contains("#ff0000"), "{tag}: {svg}");
        }
    }

    /// On a case-sensitive file system, `a.SVG` saved in place as `a.svg` does not replace the other
    /// source file `a.svg`: only the source file itself may take its output's name.
    #[cfg(target_os = "linux")]
    #[test]
    fn batch_does_not_save_over_a_source_file_whose_name_differs_only_in_case() {
        let src = tmp("in-place-case");
        write_svg(&src, "a.SVG", "#f00");
        if src.join("a.svg").exists() {
            // The temporary folder is on a case-insensitive volume.
            return;
        }
        write_svg(&src, "a.svg", "#0f0");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destination": "folder",
                    "destinationFolder": src.to_string_lossy(),
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&src), ["a-2.svg", "a.SVG", "a.svg"], "{r}");
        for (file, fill) in [("a-2.svg", "#ff0000"), ("a.svg", "#00ff00")] {
            let svg = std::fs::read_to_string(src.join(file)).unwrap();
            assert!(svg.contains(fill), "{file}: {svg}");
        }
    }

    /// A link in the destination folder to the source file is a file of its own there: Batch
    /// exports `a-2.svg` and leaves the link in place.
    #[cfg(unix)]
    #[test]
    fn batch_keeps_a_link_to_the_source_file_in_the_destination_folder() {
        let src = tmp("keep-link-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("keep-link-out");
        std::os::unix::fs::symlink(src.join("a.svg"), dest.join("a.svg")).unwrap();
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "svg"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(dest.join("a.svg").symlink_metadata().unwrap().file_type().is_symlink(), "{r}");
        assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{r}");
    }

    /// Saves `a.vectorcraft`, with `artboards` artboards and a rectangle, into a new source folder
    /// named for `tag`.
    fn native_source(tag: &str, artboards: u32) -> std::path::PathBuf {
        let src = tmp(tag);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": artboards})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        src
    }

    /// An EPS save of two artboards with Use Artboards also writes `<name>_<artboard>.eps`, so a
    /// number whose artboard file is already in the destination folder is skipped too.
    #[test]
    fn batch_skips_a_number_whose_eps_artboard_file_already_exists() {
        let src = native_source("keep-eps-src", 2);
        let dest = tmp("keep-eps-out");
        for name in ["a.eps", "a-2_Artboard-1.eps"] {
            std::fs::write(dest.join(name), b"keep").unwrap();
        }
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "file.saveAs", "params": {"format": "eps", "useArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        for name in ["a.eps", "a-2_Artboard-1.eps"] {
            assert_eq!(std::fs::read(dest.join(name)).unwrap(), b"keep", "{name}: {r}");
        }
        assert!(dest.join("a-3.eps").exists(), "{r}");
    }

    /// A JPEG export with a client-side image map also writes `a.html`, so an `a.html` already in the
    /// destination folder numbers the source file's name.
    #[test]
    fn batch_keeps_an_existing_file_named_like_an_image_map() {
        let src = tmp("keep-map-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 1})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        s.execute("attributes.set", &json!({"url": "https://example.com/a", "imageMap": "rectangle"})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let dest = tmp("keep-map-out");
        std::fs::write(dest.join("a.html"), b"keep").unwrap();
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "jpg", "imageMap": "client"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-2.html", "a-2.jpg", "a.html"], "{r}");
        // Export Selection writes the image alone (it refuses art with a map area), so the `a.html`
        // does not number the name of an object without one.
        let dest = tmp("keep-map-selection-out");
        std::fs::write(dest.join("a.html"), b"keep").unwrap();
        let commands = json!([
            {"command": "shape.rectangle", "params": {"x": 4, "y": 4, "width": 5, "height": 5}},
            {"command": "document.exportSelection", "params": {"format": "jpg", "imageMap": "client"}}
        ]);
        let r = batch_into(&src, &dest, json!({}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a.html", "a.jpg"], "{r}");

        // Two exports whose images differ in extension each keep the image map they write.
        let dest = tmp("keep-map-steps");
        let step = |format: &str| json!({"command": "document.export", "params": {"format": format, "imageMap": "client"}});
        let r = batch_into(&src, &dest, json!({}), json!([step("jpg"), step("jpeg")]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a-2.html", "a-2.jpeg", "a.html", "a.jpg"], "{r}");
    }

    /// An export after one that wrote only artboard files takes the unnumbered name, so a file
    /// already there with the name of its image map numbers the source file's or data set's name.
    #[test]
    fn batch_keeps_an_existing_image_map_when_a_later_export_is_unnumbered() {
        let src = tmp("keep-map-later-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        s.execute("attributes.set", &json!({"url": "https://example.com/a", "imageMap": "rectangle"})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let dest = tmp("keep-map-later-out");
        std::fs::write(dest.join("a.html"), b"keep").unwrap();
        let boards = json!({"command": "document.export", "params": {"format": "jpg", "useArtboards": true}});
        let mapped = json!({"command": "document.export", "params": {"format": "jpg", "imageMap": "client"}});
        let r = batch_into(&src, &dest, json!({}), json!([boards.clone(), mapped.clone()]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{r}");
        let written = ["a-2-Artboard-1.jpg", "a-2-Artboard-2.jpg", "a-2.html", "a-2.jpg", "a.html"];
        assert_eq!(file_names(&dest), written, "{r}");

        let dest = tmp("keep-map-later-data-set-out");
        std::fs::write(dest.join("a.html"), b"keep").unwrap();
        s.execute("dataset.new", &json!({"name": "a"})).unwrap();
        let p = json!({
            "source": "datasets", "datasetFileNaming": "dataSetName",
            "destinationFolder": dest.to_string_lossy(),
            "commands": [boards, mapped]
        });
        let r = s.execute("action.batch", &p).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), written, "{r}");
    }

    /// A JPEG export writes an image map only for an image that shows an object with a URL and an Image
    /// Map shape, so an `a.html` in the destination folder numbers the source file's name when the step
    /// exports the artboard or the `rect` that shows the object, and not when it exports another one.
    /// After a step that can change the art, an object anywhere in the document numbers the name.
    #[test]
    fn batch_reserves_an_image_map_only_where_the_export_shows_a_mapped_object() {
        let src = tmp("keep-map-region-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 6, "height": 6})).unwrap();
        s.execute("attributes.set", &json!({"url": "https://example.com/a", "imageMap": "rectangle"})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let select = json!({"command": "select.all", "params": {}});
        let shift = json!({"command": "object.move", "params": {"dx": 100, "dy": 100}});
        let plain: &[&str] = &["a.html", "a.jpg"];
        let numbered: &[&str] = &["a-2.html", "a-2.jpg", "a.html"];
        for (tag, before, options, expected) in [
            ("first", vec![], json!({}), numbered),
            ("second", vec![], json!({"artboard": 1}), plain),
            ("range", vec![], json!({"range": "2"}), plain),
            ("rect-on", vec![], json!({"rect": [0, 0, 10, 10]}), numbered),
            ("rect-off", vec![], json!({"rect": [10, 10, 10, 10]}), plain),
            ("art", vec![], json!({"useArtboards": false}), numbered),
            // A step before the export moves the object into the exported area.
            ("moved", vec![select, shift], json!({"rect": [100, 100, 10, 10]}), numbered),
        ] {
            let dest = tmp(&format!("keep-map-region-{tag}"));
            std::fs::write(dest.join("a.html"), b"keep").unwrap();
            let mut params = json!({"format": "jpg", "imageMap": "client"});
            params.as_object_mut().unwrap().extend(options.as_object().unwrap().clone());
            let mut commands = before;
            commands.push(json!({"command": "document.export", "params": params}));
            let r = batch_into(&src, &dest, json!({}), Value::Array(commands));
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{tag}: {r}");
            assert_eq!(file_names(&dest), expected, "{tag}: {r}");
        }
    }

    /// A symbol instance with a URL and an Image Map shape counts where its symbol's art shows: a
    /// `rect` that shows only the stroke in the art numbers the name, and one past the stroke does not.
    #[test]
    fn batch_reserves_an_image_map_where_the_export_shows_the_art_of_a_mapped_symbol_instance() {
        let src = tmp("keep-map-symbol-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        // The path ends at 8 pt and its 4 pt stroke at 10 pt.
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 6, "height": 6})).unwrap();
        s.execute("stroke.set", &json!({"weight": 4})).unwrap();
        s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
        s.execute("attributes.set", &json!({"url": "https://example.com/a", "imageMap": "rectangle"})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let plain: &[&str] = &["a.html", "a.jpg"];
        let numbered: &[&str] = &["a-2.html", "a-2.jpg", "a.html"];
        for (tag, rect, expected) in [("stroke", [9, 2, 10, 10], numbered), ("past", [11, 2, 9, 10], plain)] {
            let dest = tmp(&format!("keep-map-symbol-{tag}"));
            std::fs::write(dest.join("a.html"), b"keep").unwrap();
            let export = json!({"command": "document.export", "params": {"format": "jpg", "imageMap": "client", "rect": rect}});
            let r = batch_into(&src, &dest, json!({}), json!([export]));
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{tag}: {r}");
            assert_eq!(file_names(&dest), expected, "{tag}: {r}");
        }
    }

    /// An object whose URL an image map leaves out does not count: no map is written, so an `a.html` in
    /// the destination folder does not number the source file's name. It does count after a step that
    /// can give it another URL.
    #[test]
    fn batch_reserves_no_image_map_for_an_object_whose_url_the_map_leaves_out() {
        let src = tmp("keep-map-refused-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 6, "height": 6})).unwrap();
        s.execute("attributes.set", &json!({"url": "javascript:alert(1)", "imageMap": "rectangle"})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let select = json!({"command": "select.all", "params": {}});
        let relink = json!({"command": "attributes.set", "params": {"url": "https://example.com/a"}});
        let plain: &[&str] = &["a.html", "a.jpg"];
        let numbered: &[&str] = &["a-2.html", "a-2.jpg", "a.html"];
        for (tag, mut commands, expected) in [("as-saved", vec![], plain), ("relinked", vec![select, relink], numbered)] {
            let dest = tmp(&format!("keep-map-refused-{tag}"));
            std::fs::write(dest.join("a.html"), b"keep").unwrap();
            commands.push(json!({"command": "document.export", "params": {"format": "jpg", "imageMap": "client"}}));
            let r = batch_into(&src, &dest, json!({}), Value::Array(commands));
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join("a.html")).unwrap(), b"keep", "{tag}: {r}");
            assert_eq!(file_names(&dest), expected, "{tag}: {r}");
        }
    }

    /// A destination folder the batch may write but not read still keeps its files: the write
    /// access alone decides whether a name there is taken.
    #[test]
    fn batch_keeps_a_file_in_a_destination_folder_it_may_only_write() {
        let src = tmp("write-only-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("write-only-out");
        std::fs::write(dest.join("a.svg"), b"keep").unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[src.as_path()], &[dest.as_path()]).unwrap();
        let commands = json!([{"command": "document.export", "params": {"format": "svg"}}]);
        let r = crate::file_access::confine(roots.as_ref(), || batch_into(&src, &dest, json!({}), commands));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a.svg")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{r}");
    }

    /// An export step that gives `useArtboards: false` writes one file, so an artboard file already
    /// in the destination folder does not number the source file's name.
    #[test]
    fn batch_export_without_artboard_files_ignores_an_existing_artboard_file() {
        let src = native_source("keep-one-png-src", 2);
        let dest = tmp("keep-one-png-out");
        std::fs::write(dest.join("a-Artboard-1.png"), b"keep").unwrap();
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "png", "useArtboards": false}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-Artboard-1.png")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-Artboard-1.png", "a.png"], "{r}");
    }

    /// A save step that gives `separateArtboards: false` writes no artboard files, so an artboard
    /// file already in the destination folder does not number the source file's name.
    #[test]
    fn batch_save_without_artboard_files_ignores_an_existing_artboard_file() {
        let src = native_source("keep-separate-src", 1);
        let dest = tmp("keep-separate-out");
        std::fs::write(dest.join("a-Artboard-1.vectorcraft"), b"keep").unwrap();
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.save", "params": {"separateArtboards": false}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-Artboard-1.vectorcraft")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-Artboard-1.vectorcraft", "a.vectorcraft"], "{r}");
    }

    /// Runs a folder batch of `commands` on `src` into `dest` with `options` → the batch's reply.
    fn batch_into(src: &std::path::Path, dest: &std::path::Path, options: Value, commands: Value) -> Value {
        let mut p = json!({"folder": src.to_string_lossy(), "destinationFolder": dest.to_string_lossy(), "commands": commands});
        if let (Some(p), Some(options)) = (p.as_object_mut(), options.as_object()) {
            p.extend(options.clone());
        }
        Session::new().execute("action.batch", &p).unwrap()
    }

    /// A folder with `a.vectorcraft`, whose one artboard is the glyph `A` of a font.
    fn font_source(tag: &str) -> std::path::PathBuf {
        let src = tmp(tag);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 1000})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 50, "y": 200, "width": 450, "height": 600})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        src
    }

    /// A step saves the source file as `a.pdf` in the destination folder, so the specimen after it
    /// takes a number. The number skips `a-2.pdf`, which was in the folder before the batch.
    #[test]
    fn batch_numbered_specimen_skips_a_file_already_in_the_destination_folder() {
        let src = font_source("specimen-number-src");
        let dest = tmp("specimen-number-out");
        std::fs::write(dest.join("a-2.pdf"), b"keep").unwrap();
        let commands = json!([
            {"command": "document.save", "params": {"path": dest.join("a.pdf").to_string_lossy(), "format": "pdf"}},
            {"command": crate::font_specimen::COMMAND, "params": {"family": "Proof", "sample": "A", "sizes": [12]}}
        ]);
        let r = batch_into(&src, &dest, json!({"overrideSave": false}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-2.pdf")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-2.pdf", "a-3.pdf", "a.pdf"], "{r}");
        assert!(std::fs::read(dest.join("a-3.pdf")).unwrap().starts_with(b"%PDF-"), "{r}");
    }

    /// With Override Export off, a specimen step keeps its recorded path: it fails instead of
    /// replacing a file that was in the destination folder before the batch.
    #[test]
    fn batch_specimen_with_its_own_path_keeps_a_file_already_in_the_destination_folder() {
        let src = font_source("specimen-own-path-src");
        let dest = tmp("specimen-own-path-out");
        std::fs::write(dest.join("proof.pdf"), b"keep").unwrap();
        let params = json!({"family": "Proof", "sample": "A", "sizes": [12], "path": dest.join("proof.pdf").to_string_lossy()});
        let commands = json!([{"command": crate::font_specimen::COMMAND, "params": params}]);
        let r = batch_into(&src, &dest, json!({"overrideExport": false}), commands);
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("proof.pdf was in the destination folder before the batch"), "{r}");
        assert_eq!(std::fs::read(dest.join("proof.pdf")).unwrap(), b"keep", "{r}");
    }

    /// The destination folder is a link to a folder the batch may write only a subfolder of: an
    /// export into that subfolder fails instead of replacing a file that was there before the batch.
    #[cfg(unix)]
    #[test]
    fn batch_keeps_a_file_in_the_writable_subfolder_of_a_linked_destination_folder() {
        let src = tmp("linked-dest-src");
        write_svg(&src, "a.svg", "#f00");
        let real = tmp("linked-dest-real");
        let sub = real.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("a.svg"), b"keep").unwrap();
        let dest = tmp("linked-dest-links").join("out");
        std::os::unix::fs::symlink(&real, &dest).unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[src.as_path()], &[sub.as_path()]).unwrap();
        let params = json!({"path": dest.join("sub").join("a.svg").to_string_lossy()});
        let commands = json!([{"command": "document.export", "params": params}]);
        let r = crate::file_access::confine(roots.as_ref(), || batch_into(&src, &dest, json!({"overrideExport": false}), commands));
        assert_eq!(std::fs::read(sub.join("a.svg")).unwrap(), b"keep", "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("a.svg was in the destination folder before the batch"), "{r}");
    }

    /// A step that renames an artboard changes the names of the artboard files a later export
    /// writes, after Batch picked the file's name: the export fails instead of replacing a file
    /// that was in the destination folder before the batch.
    #[test]
    fn batch_keeps_a_file_named_like_an_artboard_a_step_renamed() {
        let src = native_source("keep-renamed-src", 2);
        let dest = tmp("keep-renamed-out");
        std::fs::write(dest.join("a-Cover.png"), b"keep").unwrap();
        let commands = json!([
            {"command": "artboard.setProps", "params": {"index": 0, "name": "Cover"}},
            {"command": "document.export", "params": {"format": "png", "useArtboards": true}}
        ]);
        let r = batch_into(&src, &dest, json!({}), commands);
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("a-Cover.png was in the destination folder before the batch"), "{r}");
        assert_eq!(std::fs::read(dest.join("a-Cover.png")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-Cover.png"], "{r}");
    }

    /// A save step that Override Save points into the destination folder checks the later steps'
    /// writes for files of earlier steps; the export after it still fails instead of replacing a file
    /// that was in the destination folder before the batch.
    #[test]
    fn batch_with_a_redirected_save_keeps_a_file_named_like_a_renamed_artboard() {
        let src = native_source("keep-renamed-save-src", 2);
        let dest = tmp("keep-renamed-save-out");
        std::fs::write(dest.join("a-Cover.png"), b"keep").unwrap();
        let commands = json!([
            {"command": "artboard.setProps", "params": {"index": 0, "name": "Cover"}},
            {"command": "document.save", "params": {}},
            {"command": "document.export", "params": {"format": "png", "useArtboards": true}}
        ]);
        let r = batch_into(&src, &dest, json!({}), commands);
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("a-Cover.png was in the destination folder before the batch"), "{r}");
        assert_eq!(std::fs::read(dest.join("a-Cover.png")).unwrap(), b"keep", "{r}");
    }

    /// An SVG export that links its images writes each beside the SVG, named after its bytes: a
    /// file by that name with other bytes stays and the export fails, and a file with the same bytes
    /// is written again.
    #[test]
    fn batch_keeps_a_file_named_like_an_image_an_svg_links_to() {
        let src = tmp("keep-linked-src");
        let mut s = super::super::tests_svg::image_session();
        s.execute("document.save", &json!({"path": src.join("a.vectorcraft").to_string_lossy()})).unwrap();
        let probe = tmp("keep-linked-probe");
        let r = s.execute("document.export", &json!({"path": probe.join("a.svg").to_string_lossy(), "images": "link"})).unwrap();
        let linked = std::path::PathBuf::from(r["linked"][0].as_str().unwrap());
        let name = linked.file_name().unwrap();
        let commands = json!([{"command": "document.export", "params": {"format": "svg", "images": "link"}}]);
        for (tag, existing, failed) in [("other", b"keep".to_vec(), 1), ("same", std::fs::read(&linked).unwrap(), 0)] {
            let dest = tmp(&format!("keep-linked-{tag}"));
            std::fs::write(dest.join(name), &existing).unwrap();
            let r = batch_into(&src, &dest, json!({}), commands.clone());
            assert_eq!(r["failed"], failed, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join(name)).unwrap(), existing, "{tag}: {r}");
        }
    }

    /// A step that saves the source file with `separateArtboards` makes the Folder destination's
    /// save write artboard files too, so an artboard file already in the destination folder numbers
    /// the name.
    #[test]
    fn batch_folder_save_counts_remembered_artboard_files() {
        let src = native_source("keep-remembered-src", 2);
        let dest = tmp("keep-remembered-out");
        std::fs::write(dest.join("a-Artboard-1.vectorcraft"), b"keep").unwrap();
        let options = json!({"destination": "folder", "overrideSave": false});
        let r = batch_into(&src, &dest, options, json!([{"command": "document.save", "params": {"separateArtboards": true}}]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-Artboard-1.vectorcraft")).unwrap(), b"keep", "{r}");
        assert_eq!(
            file_names(&dest),
            ["a-2-Artboard-1.vectorcraft", "a-2-Artboard-2.vectorcraft", "a-2.vectorcraft", "a-Artboard-1.vectorcraft"],
            "{r}"
        );
    }

    /// A legacy `.ai` save writes a file for each artboard whatever `separateArtboards` says, so an
    /// artboard file already in the destination folder numbers the name. A null beside the path
    /// leaves the version its `options` give.
    #[test]
    fn batch_counts_the_artboard_files_of_a_legacy_ai_save() {
        let src = native_source("keep-legacy-ai-src", 2);
        for (tag, params) in [
            ("beside", json!({"format": "ai", "aiVersion": "7", "separateArtboards": false})),
            ("nested", json!({"format": "ai", "aiVersion": null, "options": {"aiVersion": "7", "separateArtboards": false}})),
        ] {
            let dest = tmp(&format!("keep-legacy-ai-{tag}"));
            std::fs::write(dest.join("a-Artboard-1.ai"), b"keep").unwrap();
            let r = batch_into(&src, &dest, json!({}), json!([{"command": "document.save", "params": params}]));
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join("a-Artboard-1.ai")).unwrap(), b"keep", "{tag}: {r}");
            assert_eq!(file_names(&dest), ["a-2-Artboard-1.ai", "a-2-Artboard-2.ai", "a-Artboard-1.ai"], "{tag}: {r}");
        }
    }

    /// A hard link in the destination folder to the source file is a file of its own there: Batch
    /// exports `a-2.svg` and leaves the link in place.
    #[cfg(unix)]
    #[test]
    fn batch_keeps_a_hard_link_to_the_source_file_in_the_destination_folder() {
        use std::os::unix::fs::MetadataExt;
        let src = tmp("keep-hard-link-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("keep-hard-link-out");
        std::fs::hard_link(src.join("a.svg"), dest.join("a.svg")).unwrap();
        let r = batch_into(&src, &dest, json!({}), json!([{"command": "document.export", "params": {"format": "svg"}}]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{r}");
        assert_eq!(dest.join("a.svg").metadata().unwrap().ino(), src.join("a.svg").metadata().unwrap().ino(), "{r}");
    }

    /// A link in the destination folder that leads nowhere keeps its name: Batch exports `a-2.svg`
    /// instead of writing through or over the link.
    #[cfg(unix)]
    #[test]
    fn batch_keeps_a_dangling_link_in_the_destination_folder() {
        let src = tmp("keep-dangling-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("keep-dangling-out");
        std::os::unix::fs::symlink(dest.join("missing.svg"), dest.join("a.svg")).unwrap();
        let r = batch_into(&src, &dest, json!({}), json!([{"command": "document.export", "params": {"format": "svg"}}]));
        assert_eq!(r["failed"], 0, "{r}");
        assert!(dest.join("a.svg").symlink_metadata().unwrap().file_type().is_symlink(), "{r}");
        assert_eq!(file_names(&dest), ["a-2.svg", "a.svg"], "{r}");
    }

    /// An Export for Screens step whose folder is a link in the destination folder to a folder there
    /// writes into that folder: a link to a folder is not a file the batch would replace.
    #[cfg(unix)]
    #[test]
    fn batch_export_for_screens_into_a_link_to_a_folder_in_the_destination_folder() {
        let src = tmp("screens-link-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("screens-link-out");
        std::fs::create_dir(dest.join("real")).unwrap();
        std::os::unix::fs::symlink(dest.join("real"), dest.join("shots")).unwrap();
        let params = json!({"folder": dest.join("shots").to_string_lossy(), "formats": [{"format": "svg"}]});
        let commands = json!([{"command": "document.exportForScreens", "params": params}]);
        let r = batch_into(&src, &dest, json!({"overrideExport": false}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert!(!file_names(&dest.join("real")).is_empty(), "{r}");
        assert!(dest.join("shots").symlink_metadata().unwrap().file_type().is_symlink(), "{r}");
    }

    /// A data set document opened through a link to a file in the destination folder saves through
    /// that link: the file the link leads to is the document's own file.
    #[cfg(unix)]
    #[test]
    fn batch_saves_a_document_opened_through_a_link_into_the_destination_folder() {
        let dest = tmp("own-link-out");
        let links = tmp("own-link-links");
        with_data_sets(&["Alpha"]).execute("document.save", &json!({"path": dest.join("doc.vectorcraft").to_string_lossy()})).unwrap();
        std::os::unix::fs::symlink(dest.join("doc.vectorcraft"), links.join("doc.vectorcraft")).unwrap();
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": links.join("doc.vectorcraft").to_string_lossy()})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "saveAndClose",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "shape.rectangle", "params": {"x": 2, "y": 2, "width": 10, "height": 10}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(links.join("doc.vectorcraft").symlink_metadata().unwrap().file_type().is_symlink(), "{r}");
    }

    /// Runs a data set batch of `commands` on a document saved with `separateArtboards`, with
    /// `Alpha-Artboard-1.vectorcraft` already in the destination folder → the batch's reply and the
    /// names in that folder.
    fn remembered_artboards_batch(tag: &str, options: Value, commands: Value) -> (Value, Vec<String>) {
        let own = tmp(&format!("{tag}-own"));
        let dest = tmp(&format!("{tag}-out"));
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("document.save", &json!({"path": own.join("doc.vectorcraft").to_string_lossy(), "separateArtboards": true})).unwrap();
        std::fs::write(dest.join("Alpha-Artboard-1.vectorcraft"), b"keep").unwrap();
        let mut p = json!({
            "source": "datasets",
            "destination": "folder",
            "destinationFolder": dest.to_string_lossy(),
            "datasetFileNaming": "dataSetName",
            "commands": commands
        });
        if let (Some(p), Some(options)) = (p.as_object_mut(), options.as_object()) {
            p.extend(options.clone());
        }
        let r = s.execute("action.batch", &p).unwrap();
        (r, file_names(&dest))
    }

    /// A save step that gives options to another open document leaves the remembered options of the
    /// data set document as they are, so an artboard file already in the destination folder numbers
    /// the name.
    #[test]
    fn batch_folder_save_after_saving_another_document_counts_artboard_files() {
        let other = tmp("another-document").join("other.vectorcraft");
        let commands = json!([
            {"command": "file.new", "params": {"width": 20, "height": 20}},
            {"command": "document.save", "params": {"path": other.to_string_lossy(), "options": {"preview": null}}},
            {"command": "document.activate", "params": {"index": 0}}
        ]);
        let (r, names) = remembered_artboards_batch("another", json!({"overrideSave": false}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(names, ["Alpha-2-Artboard-1.vectorcraft", "Alpha-2.vectorcraft", "Alpha-Artboard-1.vectorcraft"], "{r}");
    }

    /// A save step with `useRememberedOptions: false` and no options leaves the Folder destination's
    /// save no options, so an artboard file already in the destination folder does not number the name.
    #[test]
    fn batch_folder_save_without_remembered_options_ignores_artboard_files() {
        let commands = json!([{"command": "document.save", "params": {"useRememberedOptions": false}}]);
        let (r, names) = remembered_artboards_batch("forget", json!({"overrideSave": false}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(names, ["Alpha-Artboard-1.vectorcraft", "Alpha.vectorcraft"], "{r}");
    }

    /// A save step whose `options` give a null replaces the remembered options, as the save does, so
    /// an artboard file already in the destination folder does not number the name.
    #[test]
    fn batch_folder_save_after_a_null_option_ignores_artboard_files() {
        let commands = json!([{"command": "document.save", "params": {"options": {"preview": null}}}]);
        let (r, names) = remembered_artboards_batch("null-option", json!({"overrideSave": false}), commands);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(names, ["Alpha-Artboard-1.vectorcraft", "Alpha.vectorcraft"], "{r}");
    }

    /// After a step saves the source file as legacy `.ai` files, the Folder destination's save
    /// writes one for each artboard too, so an artboard file already there numbers the name.
    #[test]
    fn batch_folder_save_counts_the_artboard_files_of_a_remembered_legacy_ai() {
        let src = tmp("remembered-legacy-ai-src");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        s.execute("document.save", &json!({"path": src.join("a.ai").to_string_lossy()})).unwrap();
        let dest = tmp("remembered-legacy-ai-out");
        std::fs::write(dest.join("a-Artboard-1.ai"), b"keep").unwrap();
        let options = json!({"destination": "folder", "overrideSave": false});
        let r = batch_into(&src, &dest, options, json!([{"command": "document.save", "params": {"aiVersion": "7"}}]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-Artboard-1.ai")).unwrap(), b"keep", "{r}");
        assert_eq!(file_names(&dest), ["a-2-Artboard-1.ai", "a-2-Artboard-2.ai", "a-Artboard-1.ai"], "{r}");
    }

    /// Override Export writes an Export Assets step's files into a folder for each data set inside
    /// the destination folder, under the assets' names.
    #[test]
    fn batch_override_export_sends_asset_export_files_to_the_destination_folder() {
        let own = tmp("assets-own");
        let dest = tmp("assets-out");
        let mut s = with_data_sets(&["a", "b"]);
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("assets.add", &json!({"ids": [id], "name": "Logo"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "assets.export", "params": {"folder": own.to_string_lossy(), "formats": [{"format": "svg"}]}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_a", "Untitled_b"], "{r}");
        for stem in ["Untitled_a", "Untitled_b"] {
            assert_eq!(file_names(&dest.join(stem)), ["Logo.svg"], "{r}");
        }
        assert!(file_names(&own).is_empty(), "{r}");
    }

    /// Over a folder of files, an Export 3D Assets step without a `folder` of its own writes into a
    /// folder for each source file, and one that is already in the destination folder keeps its
    /// contents: the source file's folder is numbered.
    #[test]
    fn batch_override_export_gives_each_source_file_a_folder_of_3d_assets() {
        let src = vectorcraft_testkit::TempDir::new("batch-assets-3d-src");
        for name in ["a.vectorcraft", "b.vectorcraft"] {
            with_3d_asset(&[]).execute("document.save", &json!({"path": src.join(name).to_string_lossy()})).unwrap();
        }
        let dest = vectorcraft_testkit::TempDir::new("batch-assets-3d-src-out");
        std::fs::create_dir(dest.join("a")).unwrap();
        std::fs::write(dest.join("a").join("Box.obj"), b"keep").unwrap();
        let r = batch_into(&src, &dest, json!({}), json!([{"command": "assets.export3D", "params": {}}]));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["a", "a-2", "b"], "{r}");
        assert_eq!(std::fs::read(dest.join("a").join("Box.obj")).unwrap(), b"keep", "{r}");
        for folder in ["a-2", "b"] {
            assert_eq!(file_names(&dest.join(folder)), ["Box.mtl", "Box.obj"], "{r}");
        }
    }

    /// Two Export 3D Assets steps with folders of their own share the data set's folder, and the
    /// later one writes over the files of the earlier one instead of numbering its own.
    #[test]
    fn batch_override_export_gives_two_3d_asset_steps_one_folder() {
        let first = vectorcraft_testkit::TempDir::new("batch-assets-3d-first");
        let second = vectorcraft_testkit::TempDir::new("batch-assets-3d-second");
        let dest = vectorcraft_testkit::TempDir::new("batch-assets-3d-shared");
        let r = with_3d_asset(&["a"])
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "assets.export3D", "params": {"folder": first.to_string_lossy()}},
                        {"command": "assets.export3D", "params": {"folder": second.to_string_lossy()}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_a"], "{r}");
        assert_eq!(file_names(&dest.join("Untitled_a")), ["Box.mtl", "Box.obj"], "{r}");
    }

    /// Override Save names each file with the extension of the format the step names, also over
    /// data sets.
    #[test]
    fn batch_override_save_names_files_with_the_format_s_extension() {
        for (i, format) in [".svg", "SVG", ".PDF"].into_iter().enumerate() {
            let dest = tmp(&format!("ext-save-{i}"));
            let mut s = with_data_sets(&["a"]);
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "source": "datasets",
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": [{"command": "file.saveAs", "params": {"format": format}}]
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{format}: {r}");
            let want = format!("Untitled_a.{}", format.trim_start_matches('.').to_ascii_lowercase());
            assert_eq!(file_names(&dest), [want], "{format}: {r}");
        }
    }

    #[test]
    fn batch_datasets_applies_each_row() {
        let dest = tmp("sets");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let id = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "A"})).unwrap()["id"].as_u64().unwrap();
        s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
        s.execute("variable.bind", &json!({"variable": "Name", "ids": [id]})).unwrap();
        s.execute("dataset.capture", &json!({})).unwrap();
        s.execute("text.setText", &json!({"ids": [id], "text": "B"})).unwrap();
        s.execute("dataset.capture", &json!({})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "object.unlockAll", "params": {}}],
                    "label": "Per set"
                }),
            )
            .unwrap();
        assert_eq!(r["count"], 2, "{r}");
        assert_eq!(r["failed"], 0, "{r}");
        let written: Vec<_> = std::fs::read_dir(&dest).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
        assert_eq!(written.len(), 2, "{written:?}");
    }

    #[test]
    fn batch_data_set_rows_keep_selection_warnings() {
        use vectorcraft_engine_test_support::links::{Folder, RED, place, png, session, write};

        let dir = Folder::new("batch-data-set-warnings");
        let (photo, broken) = (dir.file("photo.png"), dir.file("broken.eps"));
        write(&photo, &png(40, 30, RED));
        write(&broken, b"%!PS-Adobe-3.0 EPSF-3.0\n%%EndComments\nnosuchoperator\n%%EOF\n");
        let mut s = session();
        let id = place(&mut s, &photo);
        s.execute("variable.define", &json!({"name": "Photo", "kind": "image"})).unwrap();
        s.execute("variable.bind", &json!({"variable": "Photo", "ids": [id.0]})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha", "values": {"Photo": broken}})).unwrap();
        s.execute("select.set", &json!({"ids": []})).unwrap();
        let selected = s.execute("dataset.select", &json!({"name": "Alpha"})).unwrap();
        assert_eq!(selected["warnings"].as_array().unwrap().len(), 1, "{selected}");

        for (commands, failed) in [(json!([{"command": "object.unlockAll"}]), 0), (open_then_failing_align(), 1)] {
            let r = s.execute("action.batch", &json!({"source": "datasets", "commands": commands, "stopOnError": false})).unwrap();
            assert_eq!(r["count"], 1, "{r}");
            assert_eq!(r["failed"], failed, "{r}");
            let row = &r["processed"][0];
            assert_eq!(row["dataset"], "Alpha", "{r}");
            assert_eq!(row["warnings"], selected["warnings"], "{r}");
        }
    }

    #[test]
    fn batch_data_sets_reserve_the_actual_numbered_export() {
        let dest = vectorcraft_testkit::TempDir::new("batch-data-set-numbered-export");
        let existing = dest.join("A-2-4.svg");
        std::fs::write(&existing, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 2})).unwrap();
        for name in ["A", "A-3-3"] {
            s.execute("dataset.new", &json!({"name": name})).unwrap();
        }

        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destination": "folder",
                    "destinationFolder": (dest.to_string_lossy()),
                    "overrideExport": true,
                    "overrideSave": true,
                    "commands": [
                        {"command": "artboard.rename", "params": {"index": 0, "name": "3"}},
                        {"command": "artboard.rename", "params": {"index": 1, "name": "4"}},
                        {"command": "document.export", "params": {"format": "svg", "useArtboards": true, "artboards": [0, 1]}},
                        {"command": "file.saveAs", "params": {"format": "svg", "useArtboards": false, "modified": null}},
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["count"], 2, "{result}");
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(std::fs::read(&existing).unwrap(), b"keep");
        let first_exports = result["processed"][0]["result"]["results"][2]["files"].as_array().unwrap();
        let second_save = &result["processed"][1]["result"]["results"][3]["path"];
        assert!(first_exports.contains(&json!((dest.join("A-3-3.svg")))), "{result}");
        assert!(!first_exports.contains(second_save), "the second data set overwrote the first export: {result}");
        assert_eq!(file_names(&dest).len(), 9, "expected eight distinct batch outputs and the existing file: {result}");
    }

    /// A Data Sets batch whose Save step has no path saves the document's own file. When that file is
    /// outside the client's read and write roots, each row's error keeps the write root and names the
    /// file by its file name, with Stop on Error on and off. A source folder the client gives stays
    /// whole in the error.
    #[test]
    fn dataset_batch_step_error_hides_document_path() {
        use crate::file_access::{AutomationRoots, confine};

        let base = tmp("roots-error");
        let (inside, outside) = (base.join("in"), base.join("kept-out"));
        for f in [&inside, &outside] {
            std::fs::create_dir_all(f).unwrap();
        }
        let mut s = with_data_sets(&["Alpha", "Beta"]);
        let own = outside.join("doc.vectorcraft").to_string_lossy().into_owned();
        s.execute("document.save", &json!({"path": own})).unwrap();
        let roots = AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
        let root = crate::cmd::findfiles::plain(std::fs::canonicalize(&inside).unwrap()).display().to_string();
        let hidden = outside.to_string_lossy().into_owned();
        for (stop, rows) in [(true, 1), (false, 2)] {
            let p = json!({"source": "datasets", "stopOnError": stop, "commands": [{"command": "document.save", "params": {}}]});
            let r = confine(roots.as_ref(), || s.execute("action.batch", &p)).unwrap();
            assert_eq!((r["failed"].as_u64(), r["processed"].as_array().map(Vec::len)), (Some(rows), Some(rows as usize)), "{r}");
            for row in r["processed"].as_array().unwrap() {
                let e = row["error"].as_str().unwrap_or_default();
                let want =
                    format!("action step 1 (`document.save`) failed: automation path rejected: outside the write root {root}: doc.vectorcraft");
                assert_eq!(e, want, "{r}");
            }
            assert!(!r.to_string().contains(&hidden), "{r}");
        }
        let p = json!({"source": "folder", "folder": hidden, "commands": [{"command": "object.unlockAll", "params": {}}]});
        let e = confine(roots.as_ref(), || s.execute("action.batch", &p)).unwrap_err().to_string();
        assert!(e.contains(&hidden), "{e}");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn batch_data_set_naming_choices_and_omitted_default() {
        for (i, (naming, want)) in [
            (Some("fileNumber"), ["source001.vectorcraft", "source002.vectorcraft"]),
            (Some("fileDataSetName"), ["source_Alpha.vectorcraft", "source_Beta.vectorcraft"]),
            (Some("dataSetName"), ["Alpha.vectorcraft", "Beta.vectorcraft"]),
            (None, ["source_Alpha.vectorcraft", "source_Beta.vectorcraft"]),
        ]
        .into_iter()
        .enumerate()
        {
            let dest = tmp(&format!("choice-{i}"));
            let mut s = with_data_sets(&["Alpha", "Beta"]);
            let saved = tmp(&format!("saved-{i}")).join("source.vectorcraft");
            s.execute("document.save", &json!({"path": saved.to_string_lossy()})).unwrap();
            let r = named_batch(&mut s, &dest, naming);
            assert_eq!(r["failed"], 0, "{r}");
            assert_eq!(file_names(&dest), want, "{naming:?}: {r}");
        }
    }

    #[test]
    fn batch_data_set_name_collisions_and_existing_files() {
        let clear = tmp("choice-collision-clear");
        let mut s = with_data_sets(&["a:b", "a-b"]);
        let r = named_batch(&mut s, &clear, Some("dataSetName"));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&clear), ["a-b-2.vectorcraft", "a-b.vectorcraft"]);
        let dest = tmp("choice-collision");
        std::fs::write(dest.join("a-b.vectorcraft"), b"keep").unwrap();
        let mut s = with_data_sets(&["a:b", "a-b"]);
        let r = named_batch(&mut s, &dest, Some("dataSetName"));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("a-b.vectorcraft")).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["a-b-2.vectorcraft", "a-b-3.vectorcraft", "a-b.vectorcraft"]);
    }

    #[test]
    fn batch_data_set_name_avoids_windows_device_files() {
        let dest = tmp("choice-device");
        let mut s = with_data_sets(&["CON"]);
        let r = named_batch(&mut s, &dest, Some("dataSetName"));
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["CON-.vectorcraft"]);
    }

    #[test]
    fn batch_override_export_keeps_existing_output() {
        let dest = tmp("choice-existing-export");
        std::fs::write(dest.join("Alpha.svg"), b"keep").unwrap();
        let mut s = with_data_sets(&["Alpha"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "svg"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(dest.join("Alpha.svg")).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["Alpha-2.svg", "Alpha.svg"]);
    }

    #[test]
    fn batch_artboard_export_keeps_existing_output() {
        vectorcraft_cad::dwg::allow_in_process();
        let drawing = if vectorcraft_cad::dwg::DECODES { "dwg" } else { "dxf" };
        for (command, ext, joiner) in [("document.export", "png", "-"), ("document.exportEps", "eps", "_"), ("document.exportDxf", drawing, "-")] {
            let dest = vectorcraft_testkit::TempDir::new("choice-existing-artboard-export");
            let file = |stem, board| format!("{stem}{joiner}Artboard-{board}.{ext}");
            let existing = dest.join(file("Alpha", 1));
            std::fs::write(&existing, b"keep").unwrap();
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
            s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
            let r = s
                .execute(
                    "action.batch",
                    &json!({
                        "source": "datasets", "datasetFileNaming": "dataSetName",
                        "destinationFolder": dest.to_string_lossy(),
                        "commands": [{"command": command, "params": {"format": ext, "useArtboards": true}}]
                    }),
                )
                .unwrap();
            assert_eq!(r["failed"], 0, "{command}: {r}");
            assert_eq!(std::fs::read(existing).unwrap(), b"keep", "{command}");
            assert_eq!(file_names(&dest), [file("Alpha-2", 1), file("Alpha-2", 2), file("Alpha", 1)], "{command}");
        }
    }

    /// A step whose command does not write its `format` fails its data set and writes no file.
    #[test]
    fn batch_reports_an_export_step_with_a_format_its_command_does_not_write() {
        let dest = vectorcraft_testkit::TempDir::new("batch-refused-format");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportEps", "params": {"format": "svg"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        assert!(r["processed"][0]["error"].as_str().unwrap().contains("`format` must be eps here, not `svg`"), "{r}");
        assert_eq!(file_names(&dest), [""; 0], "{r}");
    }

    #[test]
    fn batch_remembered_separate_artboards_keeps_existing_output() {
        let source = tmp("choice-remembered-separate-source");
        let dest = tmp("choice-remembered-separate-dest");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("document.save", &json!({"path": source.join("source.vectorcraft").to_string_lossy(), "separateArtboards": true})).unwrap();
        assert!(source.join("source-Artboard-1.vectorcraft").exists());
        let existing = dest.join("Alpha-Artboard-1.vectorcraft");
        std::fs::write(&existing, b"keep").unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.save"}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(existing).unwrap(), b"keep");
        assert_eq!(
            file_names(&dest),
            ["Alpha-2-Artboard-1.vectorcraft", "Alpha-2-Artboard-2.vectorcraft", "Alpha-2.vectorcraft", "Alpha-Artboard-1.vectorcraft",]
        );
    }

    #[test]
    fn batch_single_artboard_save_keeps_existing_artboard_file() {
        let source = tmp("choice-single-artboard-source");
        let dest = tmp("choice-single-artboard-dest");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 1})).unwrap();
        s.execute(
            "document.save",
            &json!({
                "path": source.join("source.vectorcraft").to_string_lossy(),
                "separateArtboards": true
            }),
        )
        .unwrap();
        assert!(source.join("source-Artboard-1.vectorcraft").exists());

        let existing = dest.join("Alpha-Artboard-1.vectorcraft");
        std::fs::write(&existing, b"keep").unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.save", "params": {"separateArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(existing).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["Alpha-2-Artboard-1.vectorcraft", "Alpha-2.vectorcraft", "Alpha-Artboard-1.vectorcraft"]);
    }

    #[test]
    fn batch_pdf_export_ignores_artboard_named_file() {
        let dest = tmp("choice-pdf-artboard-name");
        let existing = dest.join("Alpha-Artboard-1.pdf");
        std::fs::write(&existing, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.export", "params": {"format": "pdf"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(existing).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["Alpha-Artboard-1.pdf", "Alpha.pdf"]);
    }

    #[test]
    fn batch_separate_artboards_ignores_unrelated_extension() {
        let dest = tmp("choice-separate-unrelated-extension");
        let unrelated = dest.join("Alpha-photo.png");
        std::fs::write(&unrelated, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.save", "params": {"separateArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(std::fs::read(unrelated).unwrap(), b"keep");
        assert_eq!(file_names(&dest), ["Alpha-Artboard-1.vectorcraft", "Alpha-Artboard-2.vectorcraft", "Alpha-photo.png", "Alpha.vectorcraft"]);
    }

    #[test]
    fn batch_separate_artboards_reserves_prior_output_names() {
        let dest = tmp("choice-separate-reserved");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "artboards": 2})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha-Artboard-1"})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.save", "params": {"separateArtboards": true}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert!(dest.join("Alpha-Artboard-1.vectorcraft").exists());
        assert!(dest.join("Alpha-Artboard-1-2.vectorcraft").exists());
    }

    #[test]
    fn batch_redirected_save_does_not_replace_an_earlier_redirected_export() {
        let dest = tmp("save-over-export");
        let mut s = with_data_sets(&["Alpha"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "document.export", "params": {"format": "pdf"}},
                        {"command": "file.saveAs", "params": {"format": "pdf"}}
                    ]
                }),
            )
            .unwrap();
        // The export numbers its name past the save's, so the save writes its own file.
        assert_eq!(r["failed"], 0, "{r}");
        let results = &r["processed"][0]["result"]["results"];
        assert!(results[0]["path"].as_str().is_some_and(|p| p.ends_with("Alpha-2.pdf")), "{r}");
        assert!(results[1]["path"].as_str().is_some_and(|p| p.ends_with("Alpha.pdf")), "{r}");
        assert_eq!(file_names(&dest), ["Alpha-2.pdf", "Alpha.pdf"]);
    }

    #[test]
    fn batch_redirected_save_checks_artboard_files_named_after_a_rename() {
        let dest = tmp("save-after-rename");
        let mut s = with_data_sets(&["Alpha", "Alpha-Notes"]);
        // The stems are planned with the artboard named `Artboard 1`, so `Alpha-Notes` keeps its name.
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "artboard.rename", "params": {"index": 0, "name": "Notes"}},
                        {"command": "file.saveAs", "params": {"separateArtboards": true}}
                    ]
                }),
            )
            .unwrap();
        // As the `Alpha-Notes` pass runs, its save is numbered past the files the `Alpha` pass wrote.
        assert_eq!(r["failed"], 0, "{r}");
        let files = r["processed"][1]["result"]["results"][1]["files"].as_array().cloned().unwrap_or_default();
        let files: Vec<_> = files.iter().filter_map(Value::as_str).filter_map(|p| std::path::Path::new(p).file_name()?.to_str()).collect();
        assert_eq!(files, ["Alpha-Notes-2.vectorcraft", "Alpha-Notes-2-Notes.vectorcraft"], "{r}");
        assert_eq!(
            file_names(&dest),
            ["Alpha-Notes-2-Notes.vectorcraft", "Alpha-Notes-2.vectorcraft", "Alpha-Notes.vectorcraft", "Alpha.vectorcraft"]
        );
        let mut opened = Session::new();
        opened.execute("document.open", &json!({"path": dest.join("Alpha-Notes.vectorcraft").to_string_lossy()})).unwrap();
        assert_eq!(opened.doc().unwrap().doc.artboards.len(), 1);
    }

    #[test]
    fn batch_redirected_save_checks_an_export_another_step_wrote_again() {
        let dest = tmp("save-after-copy-over-export");
        let mut s = with_data_sets(&["Alpha"]);
        // The export numbers its name past the save's to `Alpha-2.ai`; the rename then gives the
        // save's artboard file that name.
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "document.export", "params": {"format": "ai"}},
                        {"command": "file.saveCopy", "params": {"path": dest.join("Alpha-2.ai").to_string_lossy()}},
                        {"command": "artboard.rename", "params": {"index": 0, "name": "2"}},
                        {"command": "file.saveAs", "params": {"format": "ai", "separateArtboards": true}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("action step 4 (`file.saveAs`) failed: the save would replace Alpha-2.ai"), "{error}");
        assert_eq!(file_names(&dest), ["Alpha-2.ai"]);
    }

    #[test]
    fn batch_redirected_save_checks_a_file_the_destination_save_wrote_again() {
        let dest = tmp("save-after-destination-save");
        let mut s = with_data_sets(&["Alpha-Notes", "Alpha"]);
        // The first pass writes `Alpha-Notes.vectorcraft` with its Save As step and again as its
        // destination file; the second pass's Save As names its artboard file the same. Each pass
        // starts with the artboard named `Artboard 1`, so `Alpha` keeps its stem.
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                    "destination": "folder", "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "artboard.rename", "params": {"index": 0, "name": "Notes"}},
                        {"command": "file.saveAs", "params": {"separateArtboards": true}},
                        {"command": "artboard.rename", "params": {"index": 0, "name": "Artboard 1"}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][1]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace Alpha-Notes.vectorcraft"), "{error}");
        assert!(!dest.join("Alpha.vectorcraft").exists());
    }

    #[test]
    fn batch_redirected_save_checks_files_that_steps_wrote_at_their_own_paths() {
        let steps = [
            (false, json!({"command": "document.export", "params": {"format": "pdf"}})),
            (false, json!({"command": "document.exportPdf", "params": {}})),
            (true, json!({"command": "file.saveCopy", "params": {"format": "pdf"}})),
        ];
        for (n, (override_export, mut step)) in steps.into_iter().enumerate() {
            let dest = tmp(&format!("save-over-own-path-{n}"));
            let own = dest.join("Alpha.pdf");
            step["params"]["path"] = json!(own.to_string_lossy());
            let batch = |commands: Value| {
                with_data_sets(&["Alpha"])
                    .execute(
                        "action.batch",
                        &json!({
                            "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                            "destinationFolder": dest.to_string_lossy(), "overrideExport": override_export, "commands": commands
                        }),
                    )
                    .unwrap()
            };
            let r = batch(json!([step, {"command": "file.saveAs", "params": {"format": "pdf"}}]));
            assert_eq!(r["failed"], 1, "{r}");
            let error = r["processed"][0]["error"].as_str().unwrap_or_default();
            assert!(error.contains("action step 2 (`file.saveAs`) failed: the save would replace Alpha.pdf"), "{error}");
            assert_eq!(file_names(&dest), ["Alpha.pdf"]);
        }
    }

    /// Plays `commands` on the data set `Alpha` with the Folder destination → the batch's reply.
    fn alpha_into(dest: &std::path::Path, override_save: bool, commands: Value) -> Value {
        with_data_sets(&["Alpha"])
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                    "destination": "folder", "destinationFolder": dest.to_string_lossy(),
                    "overrideSave": override_save, "commands": commands
                }),
            )
            .unwrap()
    }

    /// The number of objects on the first layer of the document in the file at `path`.
    fn saved_objects(path: &std::path::Path) -> usize {
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": path.to_string_lossy()})).unwrap();
        s.doc().unwrap().doc.layers[0].children().map_or(0, |children| children.len())
    }

    #[test]
    fn batch_folder_save_keeps_a_copy_a_step_saved_at_its_own_path() {
        let dest = tmp("folder-save-over-copy");
        let own = dest.join("Alpha.vectorcraft");
        let r = alpha_into(
            &dest,
            true,
            json!([
                {"command": "file.saveCopy", "params": {"path": own.to_string_lossy()}},
                {"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 20, "height": 20}}
            ]),
        );
        assert_eq!(saved_objects(&own), 0, "the copy saved before the rectangle is kept: {r}");
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace Alpha.vectorcraft, which an earlier step of this batch wrote"), "{error}");
        assert_eq!(file_names(&dest), ["Alpha.vectorcraft"]);
    }

    /// The Folder destination exports a source in a format that Save does not write; the export keeps a
    /// file that a step wrote too.
    #[test]
    fn batch_folder_export_keeps_a_file_a_step_wrote_at_its_own_path() {
        let (src, dest) = (tmp("folder-export-over-step-src"), tmp("folder-export-over-step"));
        let export = |path: &std::path::Path, scale: f64| json!({"path": path.to_string_lossy(), "format": "png", "scale": scale});
        with_data_sets(&[]).execute("document.export", &export(&src.join("a.png"), 1.0)).unwrap();
        let options = json!({"destination": "folder", "overrideExport": false, "stopOnError": false});
        let r = batch_into(&src, &dest, options, json!([{"command": "document.export", "params": export(&dest.join("a.png"), 2.0)}]));
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace a.png, which an earlier step of this batch wrote"), "{error}");
        assert_eq!(file_names(&dest), ["a.png"]);
    }

    /// The Folder destination writes the document again to the file that a save step of the same pass
    /// saved it to, with the changes made since.
    #[test]
    fn batch_folder_save_writes_again_the_file_a_save_step_saved_the_document_to() {
        for override_save in [true, false] {
            let dest = tmp(&format!("folder-save-after-save-{override_save}"));
            let own = dest.join("Alpha.vectorcraft");
            let r = alpha_into(
                &dest,
                override_save,
                json!([
                    {"command": "file.saveAs", "params": {"path": own.to_string_lossy()}},
                    {"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 20, "height": 20}}
                ]),
            );
            assert_eq!(r["failed"], 0, "{r}");
            assert_eq!(saved_objects(&own), 1, "{r}");
            assert_eq!(file_names(&dest), ["Alpha.vectorcraft"]);
        }
    }

    /// A save step on another document, which the action opened, wrote the file that the destination
    /// save, or a later save step on the data set's document, would write.
    #[test]
    fn batch_saves_keep_a_file_a_step_saved_another_document_to() {
        for (n, last) in [None, Some(json!({"command": "file.saveAs", "params": {}}))].into_iter().enumerate() {
            let dest = tmp(&format!("save-over-another-document-{n}"));
            let own = dest.join("Alpha.vectorcraft");
            let mut commands = vec![
                json!({"command": "file.new", "params": {"width": 20, "height": 20}}),
                json!({"command": "shape.rectangle", "params": {"x": 2, "y": 2, "width": 5, "height": 5}}),
                json!({"command": "document.save", "params": {"path": own.to_string_lossy()}}),
                json!({"command": "document.activate", "params": {"index": 0}}),
            ];
            commands.extend(last);
            let r = alpha_into(&dest, true, json!(commands));
            assert_eq!(saved_objects(&own), 1, "the other document's file is kept: {r}");
            assert_eq!(r["failed"], 1, "{r}");
            let error = r["processed"][0]["error"].as_str().unwrap_or_default();
            assert!(error.contains("the save would replace Alpha.vectorcraft, which an earlier step of this batch wrote"), "{error}");
        }
    }

    /// Two source files link the same image in a folder that the batch may write but not read:
    /// the later source's save writes the same image again.
    #[test]
    fn batch_saves_link_one_image_in_a_folder_the_batch_may_only_write() {
        use vectorcraft_testkit::TempDir;

        let src = TempDir::new("write-only-linked-src");
        let mut s = super::super::tests_svg::image_session();
        for name in ["a.svg", "b.svg"] {
            s.execute("file.saveCopy", &json!({"path": src.join(name).to_string_lossy(), "format": "svg", "images": "embed"})).unwrap();
        }
        let probe = TempDir::new("write-only-linked-probe");
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": src.join("a.svg").to_string_lossy()})).unwrap();
        let r = s.execute("document.export", &json!({"path": probe.join("a.svg").to_string_lossy(), "images": "link"})).unwrap();
        let image = std::path::PathBuf::from(r["linked"][0].as_str().unwrap());
        let name = image.file_name().unwrap();
        let steps = TempDir::new("write-only-linked-steps");
        let step = steps.join("step.svg");
        let step = step.to_string_lossy();
        for (tag, options, params) in [
            ("step", json!({"stopOnError": false}), json!({"format": "svg", "images": "link"})),
            // The step's options are the ones the Folder destination's save uses.
            (
                "folder",
                json!({"destination": "folder", "overrideSave": false, "stopOnError": false}),
                json!({"path": step, "format": "svg", "images": "link"}),
            ),
        ] {
            let dest = TempDir::new(&format!("write-only-linked-{tag}"));
            let roots = crate::file_access::AutomationRoots::new(&[src.as_path()], &[dest.as_path(), steps.as_path()]).unwrap();
            let commands = json!([{"command": "file.saveAs", "params": params}]);
            let r = crate::file_access::confine(roots.as_ref(), || batch_into(&src, &dest, options, commands));
            assert_eq!(r["failed"], 0, "{tag}: {r}");
            let mut expected = vec!["a.svg".to_string(), "b.svg".to_string(), name.to_string_lossy().into_owned()];
            expected.sort();
            assert_eq!(file_names(&dest), expected, "{tag}: {r}");
            assert_eq!(std::fs::read(dest.join(name)).unwrap(), std::fs::read(&image).unwrap(), "{tag}: {r}");
        }
    }

    /// The Folder destination exports DXF sources with their images beside them: two drawings with
    /// the same images are both written to a folder that the batch may write but not read.
    #[test]
    fn batch_exports_dxf_sources_with_one_image_into_a_folder_the_batch_may_only_write() {
        use vectorcraft_testkit::TempDir;

        let linked = super::super::tests_dxfimport::Linked::new("batch-write-only");
        let plan = std::path::PathBuf::from(linked.drawing());
        let src = plan.parent().unwrap();
        std::fs::copy(&plan, src.join("second.dxf")).unwrap();
        let probe = TempDir::new("write-only-dxf-probe");
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": plan.to_string_lossy()})).unwrap();
        let r = s.execute("document.export", &json!({"path": probe.join("plan.dxf").to_string_lossy(), "format": "dxf"})).unwrap();
        let images: Vec<_> = r["linked"].as_array().unwrap().iter().map(|p| std::path::PathBuf::from(p.as_str().unwrap())).collect();
        assert!(!images.is_empty(), "{r}");

        let dest = TempDir::new("write-only-dxf");
        let roots = crate::file_access::AutomationRoots::new(&[src], &[dest.as_path()]).unwrap();
        let options = json!({"destination": "folder", "stopOnError": false});
        let r = crate::file_access::confine(roots.as_ref(), || batch_into(src, &dest, options, json!([{"command": "object.unlockAll"}])));
        assert_eq!((r["count"].as_u64(), r["failed"].as_u64()), (Some(2), Some(0)), "{r}");
        let mut expected = file_names(&probe);
        expected.push("second.dxf".into());
        expected.sort();
        assert_eq!(file_names(&dest), expected, "{r}");
        for image in &images {
            assert_eq!(std::fs::read(dest.join(image.file_name().unwrap())).unwrap(), std::fs::read(image).unwrap(), "{r}");
        }
    }

    /// The Folder destination's files count as written: when an artboard renamed by a step gives a
    /// later file's artboard file the name of an earlier file's save, the later save fails.
    #[test]
    fn batch_folder_save_keeps_the_file_it_wrote_for_an_earlier_source() {
        let (src, dest) = (tmp("folder-save-over-earlier-src"), tmp("folder-save-over-earlier"));
        for name in ["Alpha-Notes", "Alpha"] {
            let path = src.join(format!("{name}.vectorcraft"));
            with_data_sets(&[]).execute("document.save", &json!({"path": path.to_string_lossy()})).unwrap();
        }
        let copies = tmp("folder-save-over-earlier-steps");
        let r = batch_into(
            &src,
            &dest,
            json!({"destination": "folder", "overrideSave": false, "stopOnError": false}),
            json!([
                {"command": "artboard.rename", "params": {"index": 0, "name": "Notes"}},
                {"command": "document.save", "params": {"path": copies.join("step.vectorcraft").to_string_lossy(), "separateArtboards": true}}
            ]),
        );
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][1]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace Alpha-Notes.vectorcraft"), "{error}");
        assert_eq!(file_names(&dest), ["Alpha-Notes-Notes.vectorcraft", "Alpha-Notes.vectorcraft"], "{r}");
    }

    /// A data set whose name gives the file of an earlier data set's destination save, as an artboard
    /// has been renamed since the names were picked, takes the next suffix.
    #[test]
    fn batch_data_set_named_like_an_earlier_folder_save_takes_the_next_name() {
        let (own, dest) = (tmp("folder-save-earlier-set-own"), tmp("folder-save-earlier-set"));
        let mut s = with_data_sets(&["Alpha-Notes", "Alpha"]);
        s.execute("document.save", &json!({"path": own.join("doc.vectorcraft").to_string_lossy(), "separateArtboards": true})).unwrap();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName",
                    "destination": "folder", "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "artboard.rename", "params": {"index": 0, "name": "Notes"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(
            file_names(&dest),
            ["Alpha-2-Notes.vectorcraft", "Alpha-2.vectorcraft", "Alpha-Notes-Notes.vectorcraft", "Alpha-Notes.vectorcraft"],
            "{r}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn batch_redirected_save_checks_an_export_that_wrote_its_earlier_file_under_another_name() {
        use std::os::unix::fs::PermissionsExt as _;
        /// Gives a folder mode 0o755 again when dropped, also when an assertion fails, so the test
        /// folder can be removed.
        struct Unlock(std::path::PathBuf);
        impl Drop for Unlock {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
            }
        }
        let dest = tmp("save-after-linked-export");
        let other = tmp("save-after-linked-export-other");
        let own = other.join("a.svg");
        write_svg(&dest, "a.svg", "red");
        // The source file, which the batch may save over in its folder, has a second name in another
        // folder. Neither folder takes a new file, so each step writes into the one file.
        std::fs::hard_link(dest.join("a.svg"), &own).unwrap();
        let _unlock = [Unlock(dest.clone()), Unlock(other.clone())];
        for folder in [&dest, &other] {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        }
        if std::fs::write(dest.join("probe"), b"").is_ok() {
            return; // An account that may write anyway (root) replaces each name with its own file.
        }
        let mut s = with_data_sets(&[]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": dest.to_string_lossy(), "stopOnError": false,
                    "destinationFolder": dest.to_string_lossy(), "overrideExport": false,
                    "commands": [
                        {"command": "file.saveAs", "params": {"format": "svg"}},
                        {"command": "document.export", "params": {"format": "svg", "responsive": true, "path": own.to_string_lossy()}},
                        {"command": "file.saveAs", "params": {"format": "svg"}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(error.contains("action step 3 (`file.saveAs`) failed: the save would replace a.svg"), "{error}");
        let kept = std::fs::read_to_string(&own).unwrap();
        let root = kept.split_once("<svg").and_then(|(_, rest)| rest.split_once('>')).map(|(root, _)| root);
        assert!(root.is_some_and(|root| !root.contains(" width=")), "the responsive export is kept: {kept}");
    }

    /// Whether the folder `dir` opens a name in another case as the same file.
    fn folder_ignores_case(dir: &std::path::Path) -> bool {
        let probe = dir.join("case-probe");
        std::fs::write(&probe, b"").unwrap();
        let ignores = dir.join("CASE-PROBE").exists();
        std::fs::remove_file(probe).unwrap();
        ignores
    }

    /// Plays a Save As of each artboard with the artboard renamed to `notes` for the save on the data
    /// sets `Alpha-Notes` and `alpha`: the first pass writes `Alpha-Notes.vectorcraft`, and the second
    /// saves its artboard file as `alpha-notes.vectorcraft`. The artboard gets its name back after the
    /// save, so the second pass is named before the batch can tell that the two names meet.
    fn save_over_a_name_in_another_case(dest: &std::path::Path) -> Value {
        let mut s = with_data_sets(&["Alpha-Notes", "alpha"]);
        s.execute(
            "action.batch",
            &json!({
                "source": "datasets", "datasetFileNaming": "dataSetName", "stopOnError": false,
                "destinationFolder": dest.to_string_lossy(),
                "commands": [
                    {"command": "artboard.rename", "params": {"index": 0, "name": "notes"}},
                    {"command": "file.saveAs", "params": {"separateArtboards": true}},
                    {"command": "artboard.rename", "params": {"index": 0, "name": "Artboard 1"}}
                ]
            }),
        )
        .unwrap()
    }

    #[test]
    fn batch_redirected_save_checks_a_name_in_another_case_in_a_folder_that_ignores_case() {
        let dest = tmp("save-case-ignored");
        if !folder_ignores_case(&dest) {
            return; // The folder tells names in another case apart; the next test covers it.
        }
        let r = save_over_a_name_in_another_case(&dest);
        assert_eq!(r["failed"], 1, "{r}");
        let error = r["processed"][1]["error"].as_str().unwrap_or_default();
        assert!(error.contains("the save would replace alpha-notes.vectorcraft"), "{error}");
        assert_eq!(file_names(&dest), ["Alpha-Notes-notes.vectorcraft", "Alpha-Notes.vectorcraft"]);
    }

    #[test]
    fn batch_redirected_save_keeps_a_name_in_another_case_in_a_folder_that_tells_case_apart() {
        let dest = tmp("save-case-kept");
        if folder_ignores_case(&dest) {
            return; // The folder opens names in another case as one file; the test before covers it.
        }
        let r = save_over_a_name_in_another_case(&dest);
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Alpha-Notes-notes.vectorcraft", "Alpha-Notes.vectorcraft", "alpha-notes.vectorcraft", "alpha.vectorcraft"]);
    }

    /// A later source named like the image an SVG export links to does not export over that image.
    #[test]
    fn batch_folder_reserves_the_linked_images_of_an_svg_export() {
        let root = vectorcraft_testkit::TempDir::new("batch-linked-image-names");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        let png = s.execute("document.serialize", &json!({"format": "png"})).unwrap();
        s.execute("document.open", &json!({"name": "dot.png", "dataBase64": png["dataBase64"]})).unwrap();
        let first = root.join("a.vectorcraft");
        s.execute("document.save", &json!({"path": first})).unwrap();
        let probe = root.join("probe");
        std::fs::create_dir(&probe).unwrap();
        let alone = s.execute("document.export", &json!({"path": probe.join("a.svg"), "images": "link"})).unwrap();
        let image = Path::new(alone["linked"][0].as_str().unwrap()).file_name().unwrap().to_owned();
        assert_eq!(Path::new(&image).extension().unwrap(), "png");

        // `z/img….vectorcraft` comes after `a.vectorcraft`, and its PNG export would take the image's name.
        let src = root.join("src");
        let sub = src.join("z");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::copy(&first, src.join("a.vectorcraft")).unwrap();
        std::fs::copy(&first, sub.join(Path::new(&image).with_extension("vectorcraft"))).unwrap();
        let dest = root.join("dest");
        std::fs::create_dir(&dest).unwrap();
        let result = Session::new()
            .execute(
                "action.batch",
                &json!({
                    "folder": src, "includeSubdirs": true, "destinationFolder": dest,
                    "commands": [
                        {"command": "document.export", "params": {"format": "svg", "images": "link"}},
                        {"command": "document.export", "params": {"format": "png"}},
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["count"], 2, "{result}");
        assert_eq!(result["failed"], 0, "{result}");
        let rows = result["processed"].as_array().unwrap();
        assert_eq!(rows[0]["result"]["results"][0]["linked"], json!([dest.join(&image)]), "{result}");
        let png = rows[1]["result"]["results"][1]["path"].as_str().unwrap();
        assert_ne!(Path::new(png), dest.join(&image), "the PNG export replaced the linked image: {result}");
        assert_eq!(std::fs::read(dest.join(&image)).unwrap(), std::fs::read(probe.join(&image)).unwrap());
    }

    /// An export that writes one file takes the unnumbered name after an export that wrote only artboard
    /// files, and an export of every artboard is numbered past an earlier one.
    #[test]
    fn batch_gives_a_single_export_the_free_name_beside_artboard_exports() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 40, "height": 40, "artboards": 2})).unwrap();
        for (index, name) in ["A", "B"].into_iter().enumerate() {
            s.execute("artboard.rename", &json!({"index": index, "name": name})).unwrap();
        }
        s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let export = |params: Value| json!({"command": "document.export", "params": params});
        let png = || export(json!({"format": "png", "useArtboards": true}));
        let svg = || export(json!({"format": "svg", "artboards": [0, 1]}));
        for (first, second, want) in [
            (png(), export(json!({"format": "png", "useArtboards": false})), ["Alpha-A.png", "Alpha-B.png", "Alpha.png"].as_slice()),
            (png(), export(json!({"format": "png"})), &["Alpha-A.png", "Alpha-B.png", "Alpha.png"]),
            (png(), export(json!({"format": "png", "useArtboards": true, "artboards": [1]})), &["Alpha-A.png", "Alpha-B.png", "Alpha.png"]),
            (svg(), export(json!({"format": "svg"})), &["Alpha-A.svg", "Alpha-B.svg", "Alpha.svg"]),
            (svg(), export(json!({"format": "svg", "svg": {"useArtboards": false}})), &["Alpha-A.svg", "Alpha-B.svg", "Alpha.svg"]),
            (png(), png(), &["Alpha-2-A.png", "Alpha-2-B.png", "Alpha-A.png", "Alpha-B.png"]),
            (svg(), export(json!({"format": "svg", "svg": {"range": "all"}})), &["Alpha-2-A.svg", "Alpha-2-B.svg", "Alpha-A.svg", "Alpha-B.svg"]),
        ] {
            let dest = vectorcraft_testkit::TempDir::new("batch-single-beside-artboards");
            let commands = json!([first, second]);
            let params = json!({
                "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()), "commands": commands
            });
            let result = s.execute("action.batch", &params).unwrap();
            assert_eq!(result["failed"], 0, "{result}");
            assert_eq!(file_names(&dest), want, "{commands}");
        }
    }

    /// Each command that writes one file at its path writes a file for each data set in the
    /// destination folder, in its own extension, and keeps a file that was there before.
    #[test]
    fn batch_writes_a_file_for_each_data_set_with_every_export_to_a_path() {
        let elsewhere = vectorcraft_testkit::TempDir::new("batch-recorded-export");
        for (command, params, ext) in [
            ("document.exportPdf", json!({}), "pdf"),
            ("document.exportEps", json!({}), "eps"),
            ("document.exportDxf", json!({}), "dxf"),
            ("document.exportForWeb", json!({"format": "jpg"}), "jpg"),
            ("document.exportForWeb", json!({"preset": "PNG-24"}), "png"),
            ("document.exportForOffice", json!({}), "png"),
            ("cut.export", json!({"machine": "generic-dmpl"}), "dmpl"),
            ("cut.export", json!({"machine": "summa-s2-75"}), "dmp"),
        ] {
            let dest = vectorcraft_testkit::TempDir::new("batch-every-export");
            let there = dest.join(format!("Alpha.{ext}"));
            std::fs::write(&there, b"keep").unwrap();
            let recorded = elsewhere.join(format!("card.{ext}"));
            let mut s = with_data_sets(&["Alpha", "Beta"]);
            let made = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
            let mut params = params;
            params["path"] = json!(recorded);
            if command == "cut.export" {
                params["ids"] = json!([made["id"]]);
            }
            let result = s
                .execute(
                    "action.batch",
                    &json!({
                        "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
                        "commands": [{"command": command, "params": params}],
                    }),
                )
                .unwrap();
            assert_eq!(result["failed"], 0, "{command}: {result}");
            assert_eq!(result.get("warning"), None, "{command}: {result}");
            let written = [format!("Alpha-2.{ext}"), format!("Alpha.{ext}"), format!("Beta.{ext}")];
            assert_eq!(file_names(&dest), written, "{command}: {result}");
            assert_eq!(std::fs::read(&there).unwrap(), b"keep", "{command}");
            assert!(!recorded.exists(), "{command} does not write at its recorded path");
        }
    }

    /// A Save for Web step that writes a page, or the images of slices, which are named after the
    /// document, writes them into a folder for each data set.
    #[test]
    fn batch_writes_the_pages_and_slices_of_each_data_set_into_its_own_folder() {
        for (params, page) in [(json!({"output": "html"}), true), (json!({"slices": "all"}), false)] {
            let dest = vectorcraft_testkit::TempDir::new("batch-web-slices");
            let mut s = with_data_sets(&["Alpha", "Beta"]);
            let made = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
            s.execute("object.slice.make", &json!({"ids": [made["id"]]})).unwrap();
            let result = s
                .execute(
                    "action.batch",
                    &json!({
                        "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
                        "commands": [{"command": "document.exportForWeb", "params": params}],
                    }),
                )
                .unwrap();
            assert_eq!(result["failed"], 0, "{params}: {result}");
            assert_eq!(file_names(&dest), ["Alpha", "Beta"], "{params}: {result}");
            let images = file_names(&dest.join("Alpha").join("images"));
            assert!(images.len() > 1, "{params}: the slice and the slices around it: {images:?}");
            assert_eq!(images, file_names(&dest.join("Beta").join("images")), "{params}");
            assert_eq!(dest.join("Beta").join("Beta.html").exists(), page, "{params}");
        }
    }

    #[test]
    fn batch_removes_the_empty_folder_of_a_failed_web_export() {
        let dest = vectorcraft_testkit::TempDir::new("batch-web-failed");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "document.exportForWeb", "params": {"output": "html", "slices": "selected"}}],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 1, "{result}");
        assert!(result["processed"][0]["error"].as_str().unwrap().contains("no selected slice"), "{result}");
        assert!(file_names(&dest).is_empty(), "{result}");

        // The folder's name fits. The page's name in it, five bytes longer, does not, and the page is
        // written after the export has made its images folder.
        let mut s = with_data_sets(&["a".repeat(252).as_str()]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let batch = json!({
            "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": dest.to_string_lossy(),
            "commands": [{"command": "document.exportForWeb", "params": {"output": "html"}}],
        });
        let result = s.execute("action.batch", &batch).unwrap();
        assert_eq!(result["failed"], 1, "{result}");
        assert!(file_names(&dest).is_empty(), "{result}");
    }

    /// A second page of the same action goes into a folder inside the first one's, and a step without
    /// file access makes no folder.
    #[test]
    fn batch_keeps_the_pages_of_two_steps_apart() {
        let dest = vectorcraft_testkit::TempDir::new("batch-web-two-pages");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let mut batch = json!({
            "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
            "commands": [{"command": "document.exportForWeb", "params": {"output": "html"}, "fileAccess": false}],
        });
        let refused = s.execute("action.batch", &batch).unwrap();
        assert_eq!(refused["failed"], 1, "{refused}");
        assert!(file_names(&dest).is_empty(), "{refused}");
        // The first step's images are in a folder with the name the second step's folder would get.
        let page = |images: &str| {
            let settings = json!({"output": "html", "outputSettings": {"imagesFolder": images}});
            json!({"command": "document.exportForWeb", "params": settings})
        };
        batch["commands"] = json!([page("Alpha-2"), page("")]);
        let result = s.execute("action.batch", &batch).unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let folder = dest.join("Alpha");
        assert_eq!(file_names(&folder), ["Alpha-2", "Alpha-3", "Alpha.html"], "{result}");
        assert_eq!(file_names(&folder.join("Alpha-2")), ["Alpha.gif"], "{result}");
        assert_eq!(file_names(&folder.join("Alpha-3")), ["Alpha.gif", "Alpha.html"], "{result}");
    }

    /// A step names its file by the preset an earlier step of the action saved.
    #[test]
    fn batch_names_a_web_image_by_a_preset_saved_in_the_action() {
        let dest = vectorcraft_testkit::TempDir::new("batch-web-new-preset");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let commands = json!([
            {"command": "webExport.presets.save", "params": {"name": "Photo card", "format": "jpg"}},
            {"command": "document.exportForWeb", "params": {"preset": "Photo card"}},
        ]);
        let batch = json!({
            "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()), "commands": commands,
        });
        let result = s.execute("action.batch", &batch).unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(file_names(&dest), ["Alpha.jpg"], "{result}");

        // A new session has no such preset, so the name is picked before the extension is known.
        std::fs::write(dest.join("Alpha.jpg"), b"keep").unwrap();
        let result = with_data_sets(&["Alpha"]).execute("action.batch", &batch).unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(file_names(&dest), ["Alpha-2.jpg", "Alpha.jpg"], "{result}");
        assert_eq!(std::fs::read(dest.join("Alpha.jpg")).unwrap(), b"keep");
    }

    /// A preset saved during the action can change an image export into a page. The page skips
    /// existing folders and stems planned for other data sets before nesting later pages.
    #[test]
    fn batch_uses_a_free_sibling_for_a_web_folder_only_known_during_the_pass() {
        // Two images of `Alpha` are planned as `Alpha` and `Alpha-2`, so the other data set gets `Alpha-2-2`.
        for (names, pages, folder, other) in [
            (&["Alpha"][..], 2, "Alpha-2", None),
            (&["Alpha", "Alpha-2"][..], 1, "Alpha-3", Some("Alpha-2")),
            (&["Alpha", "Alpha-2"][..], 2, "Alpha-2", Some("Alpha-2-2")),
        ] {
            let dest = vectorcraft_testkit::TempDir::new("batch-web-new-page-preset");
            std::fs::create_dir(dest.join("Alpha")).unwrap();
            std::fs::write(dest.join("Alpha").join("keep.txt"), b"keep").unwrap();
            let mut s = with_data_sets(names);
            s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
            let page = json!({"command": "document.exportForWeb", "params": {"preset": "Photo page"}});
            let mut commands = vec![json!({"command": "webExport.presets.save", "params": {"name": "Photo page", "output": "html"}})];
            commands.extend(std::iter::repeat_n(page, pages));
            let batch = json!({
                "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
                "commands": commands,
            });
            let result = s.execute("action.batch", &batch).unwrap();
            assert_eq!(result["failed"], 0, "{result}");
            assert_eq!(file_names(&dest.join("Alpha")), ["keep.txt"], "{result}");
            assert!(dest.join(folder).join("Alpha.html").is_file(), "{result}");
            assert_eq!(dest.join(folder).join("Alpha-2").join("Alpha.html").is_file(), pages == 2, "{result}");
            if let Some(other) = other {
                assert!(dest.join(other).join(format!("{other}.html")).is_file(), "{result}");
            }
        }
    }

    /// A page preset saved during a folder batch also skips an existing folder and nests later pages.
    #[test]
    fn batch_from_folder_uses_a_free_sibling_for_a_web_folder_only_known_during_the_pass() {
        let src = vectorcraft_testkit::TempDir::new("batch-folder-web-source");
        write_svg(&src, "Alpha.svg", "#f00");
        let dest = vectorcraft_testkit::TempDir::new("batch-folder-web-new-page-preset");
        std::fs::create_dir(dest.join("Alpha")).unwrap();
        let kept = dest.join("Alpha").join("keep.txt");
        std::fs::write(&kept, b"keep").unwrap();
        let page = json!({"command": "document.exportForWeb", "params": {"preset": "Photo page"}});
        let batch = json!({
            "source": "folder", "folder": (src.to_string_lossy()), "destinationFolder": (dest.to_string_lossy()),
            "commands": [
                {"command": "webExport.presets.save", "params": {"name": "Photo page", "output": "html"}},
                page, page,
            ],
        });
        let result = Session::new().execute("action.batch", &batch).unwrap();
        assert_eq!((&result["count"], &result["failed"]), (&json!(1), &json!(0)), "{result}");
        assert_eq!(file_names(&dest.join("Alpha")), ["keep.txt"], "{result}");
        assert_eq!(std::fs::read(&kept).unwrap(), b"keep");
        let folder = dest.join("Alpha-2");
        assert!(folder.join("Alpha.html").is_file(), "{result}");
        assert!(folder.join("Alpha-2").join("Alpha.html").is_file(), "{result}");
    }

    /// A cut file with no machine or language takes the extension of the language that the
    /// document's registration marks need.
    #[test]
    fn batch_names_a_cut_file_by_the_language_of_the_registration_marks() {
        let dest = vectorcraft_testkit::TempDir::new("batch-cut-marks");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 612, "height": 792})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let made = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 50, "height": 60})).unwrap();
        s.execute("cut.marks", &json!({})).unwrap();
        let batch = json!({
            "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
            "commands": [{"command": "cut.export", "params": {"ids": [made["id"]]}}],
        });
        let result = s.execute("action.batch", &batch).unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(file_names(&dest), ["Alpha.gpgl"], "{result}");
    }

    /// The folder of a page is made also when its images go beside it, not into a folder of their own.
    #[test]
    fn batch_makes_the_folder_of_a_page_with_its_images_beside_it() {
        let dest = vectorcraft_testkit::TempDir::new("batch-web-beside");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let step = json!({"command": "document.exportForWeb", "params": {"output": "html", "outputSettings": {"imagesFolder": ""}}});
        let batch = json!({
            "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()), "commands": [step],
        });
        let result = s.execute("action.batch", &batch).unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(file_names(&dest.join("Alpha")), ["Alpha.gif", "Alpha.html"], "{result}");
    }

    /// A semicolon-separated file and a recorded PDF export with Convert text to outlines give one
    /// PDF for each row, with that row's text as outlines.
    #[test]
    fn batch_writes_an_outlined_pdf_for_each_row_of_a_semicolon_separated_file() {
        let dest = vectorcraft_testkit::TempDir::new("batch-outlined-rows");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let id = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Name"})).unwrap()["id"].as_u64().unwrap();
        s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
        s.execute("variable.bind", &json!({"variable": "Name", "ids": [id]})).unwrap();
        s.execute("dataset.import", &json!({"csv": "Name;City\nAnna;Paris\nBob;Oslo\n"})).unwrap();
        for outline in [true, false] {
            let folder = dest.join(if outline { "outlined" } else { "live" });
            std::fs::create_dir(&folder).unwrap();
            let params = json!({"path": (dest.join("card.pdf")), "preserveEditing": false, "advanced": {"outlineText": outline}});
            let result = s
                .execute(
                    "action.batch",
                    &json!({
                        "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (folder.to_string_lossy()),
                        "commands": [{"command": "document.exportPdf", "params": params}],
                    }),
                )
                .unwrap();
            assert_eq!(result["failed"], 0, "{result}");
            assert_eq!(file_names(&folder), ["Data Set 1.pdf", "Data Set 2.pdf"], "{result}");
            let texts = ["Data Set 1.pdf", "Data Set 2.pdf"].map(|name| {
                let mut opened = Session::new();
                opened.execute("document.open", &json!({"path": (folder.join(name))})).unwrap();
                let mut texts = Vec::new();
                opened.doc().unwrap().doc.walk(|n| {
                    if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
                        texts.push(t.plain_text().trim().to_string());
                    }
                });
                texts
            });
            let live = [vec!["Anna".to_string()], vec!["Bob".to_string()]];
            assert_eq!(texts, if outline { [vec![], vec![]] } else { live }, "outlined: {outline}");
        }
    }

    #[test]
    fn batch_numbers_a_specimen_past_a_pdf_an_earlier_step_wrote_at_its_own_path() {
        let dest = vectorcraft_testkit::TempDir::new("batch-explicit-pdf");
        let recorded = dest.join("Alpha.pdf");
        let unrelated = dest.join("Alpha-2.pdf");
        std::fs::write(&unrelated, b"keep").unwrap();
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "file.print", "params": {"path": recorded, "format": "pdf"}},
                        {"command": crate::font_specimen::COMMAND, "params": {"family": "Proof", "sample": "A", "sizes": [12]}}
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let results = &result["processed"][0]["result"]["results"];
        assert_eq!(results[0]["path"], json!(recorded));
        assert_eq!(results[1]["path"], json!((dest.join("Alpha-3.pdf"))), "the specimen keeps the PDF the earlier step wrote: {result}");
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"keep");
    }

    /// A step that writes into the destination folder at a path of its own (a saved copy, a print
    /// to a file) makes its file count as written: a later redirected export of the same pass takes
    /// the next number, and a later data set whose name would write that file takes the next suffix.
    #[test]
    fn batch_redirected_export_keeps_files_other_steps_wrote_at_their_own_paths() {
        for (command, extra) in [("file.saveCopy", json!({"format": "pdf"})), ("file.print", json!({"format": "pdf"}))] {
            let dest = vectorcraft_testkit::TempDir::new("batch-own-path-pdf");
            let own = dest.join("Alpha.pdf");
            let mut params = json!({"path": own});
            params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let mut s = with_data_sets(&["Alpha", "Beta"]);
            s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
            let result = s
                .execute(
                    "action.batch",
                    &json!({
                        "source": "datasets",
                        "datasetFileNaming": "dataSetName",
                        "destinationFolder": (dest.to_string_lossy()),
                        "commands": [
                            {"command": command, "params": params},
                            {"command": "document.export", "params": {"format": "pdf"}}
                        ],
                    }),
                )
                .unwrap();
            assert_eq!(result["failed"], 0, "{command}: {result}");
            for (index, name) in ["Alpha-2.pdf", "Beta.pdf"].into_iter().enumerate() {
                let export = &result["processed"][index]["result"]["results"][1];
                assert_eq!(export["path"], json!((dest.join(name))), "{command}: the export keeps the file the earlier step wrote: {result}");
            }
            assert_eq!(file_names(&dest), ["Alpha-2.pdf", "Alpha.pdf", "Beta.pdf"], "{command}: {result}");
        }
    }

    /// A step that writes `Beta.pdf` at a path of its own while the first data set plays moves the
    /// data set named Beta to the next free name, so its redirected export does not replace it.
    #[test]
    fn batch_data_set_named_like_a_file_an_earlier_pass_wrote_takes_the_next_name() {
        let dest = vectorcraft_testkit::TempDir::new("batch-own-path-later-set");
        let own = dest.join("Beta.pdf");
        let mut s = with_data_sets(&["Alpha", "Beta"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "file.print", "params": {"path": own, "format": "pdf"}},
                        {"command": "document.export", "params": {"format": "pdf"}}
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let export = |index: usize| result["processed"][index]["result"]["results"][1]["path"].clone();
        assert_eq!(export(0), json!((dest.join("Alpha.pdf"))), "{result}");
        assert_eq!(export(1), json!((dest.join("Beta-2.pdf"))), "the second data set keeps the file the first pass wrote: {result}");
    }

    /// In a pass with a redirected save step, whose checks keep their own write record, a file a later
    /// step writes at a path of its own still counts as written: the redirected export after it takes
    /// the next number.
    #[test]
    fn batch_redirected_export_after_a_redirected_save_keeps_a_file_written_at_its_own_path() {
        let dest = vectorcraft_testkit::TempDir::new("batch-save-then-own-path");
        let own = dest.join("Alpha.pdf");
        let mut s = with_data_sets(&["Alpha"]);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 60})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "datasetFileNaming": "dataSetName",
                    "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "file.saveAs", "params": {"format": "svg"}},
                        {"command": "file.print", "params": {"path": own, "format": "pdf"}},
                        {"command": "document.export", "params": {"format": "pdf"}}
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let results = &result["processed"][0]["result"]["results"];
        assert_eq!(results[0]["path"], json!((dest.join("Alpha.svg"))), "{result}");
        assert_eq!(results[2]["path"], json!((dest.join("Alpha-2.pdf"))), "the export keeps the PDF the earlier step wrote: {result}");
        assert_eq!(file_names(&dest), ["Alpha-2.pdf", "Alpha.pdf", "Alpha.svg"], "{result}");
    }

    #[test]
    fn batch_font_proof_keeps_artboard_exports_after_a_rename() {
        let dest = vectorcraft_testkit::TempDir::new("batch-renamed-artboard");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 500, "artboards": 2})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("artboard.rename", &json!({"index": 1, "name": "B"})).unwrap();
        let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|board| board.rect).collect();
        for board in boards {
            s.execute("shape.rectangle", &json!({"x": board.x0 + 20., "y": board.y0 + 50., "width": 100, "height": 300})).unwrap();
        }
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "artboard.rename", "params": {"index": 0, "name": "2"}},
                        {"command": "document.export", "params": {"format": "png", "useArtboards": true, "artboards": [0, 1]}},
                        {"command": "document.exportFont", "params": {"format": "png", "family": "Proof"}},
                        {"command": "document.exportFont", "params": {"format": "png", "family": "Proof"}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        let results = &result["processed"][0]["result"]["results"];
        let exported = results[1]["files"].as_array().unwrap();
        assert_eq!(exported.len(), 2);
        assert!(exported.iter().any(|path| std::path::Path::new(path.as_str().unwrap()).ends_with("Alpha-2.png")));
        let proof = &results[2]["path"];
        assert!(proof.is_string());
        assert!(exported.iter().all(|path| path != proof), "the proof at {proof} overwrites an artboard export: {exported:?}");
        let second = &results[3]["path"];
        assert!(second.is_string());
        assert_ne!(second, proof, "the second proof overwrites the first");
        assert!(exported.iter().all(|path| path != second), "the second proof at {second} overwrites an artboard export: {exported:?}");
        assert!(std::path::Path::new(second.as_str().unwrap()).ends_with("Alpha-3.png"), "{second}");
    }

    #[test]
    fn batch_font_proof_skips_an_existing_numbered_file_after_artboard_renames() {
        let dest = vectorcraft_testkit::TempDir::new("batch-existing-numbered-proof");
        let unrelated = dest.join("Alpha-4.png");
        std::fs::write(&unrelated, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 500, "artboards": 2})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("artboard.rename", &json!({"index": 1, "name": "B"})).unwrap();
        let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|board| board.rect).collect();
        for board in boards {
            s.execute("shape.rectangle", &json!({"x": board.x0 + 20., "y": board.y0 + 50., "width": 100, "height": 300})).unwrap();
        }
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha-5"})).unwrap();
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
                    "commands": [
                        {"command": "artboard.rename", "params": {"index": 0, "name": "2"}},
                        {"command": "artboard.rename", "params": {"index": 1, "name": "3"}},
                        {"command": "document.export", "params": {"format": "png", "useArtboards": true, "artboards": [0, 1]}},
                        {"command": "document.exportFont", "params": {"format": "png", "family": "Proof"}},
                        {"command": "document.exportFont", "params": {"format": "png", "family": "Proof"}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"keep");
        let processed = result["processed"].as_array().unwrap();
        assert_eq!(processed.len(), 2);
        assert_eq!(processed[0]["result"]["results"][4]["path"], json!((dest.join("Alpha-5.png"))));
        let mut paths = HashSet::new();
        for row in processed {
            let results = &row["result"]["results"];
            let artboards = results[2]["files"].as_array().unwrap();
            assert_eq!(artboards.len(), 2);
            for path in artboards.iter().chain([&results[3]["path"], &results[4]["path"]]) {
                assert!(paths.insert(path.as_str().unwrap().to_lowercase()), "multiple steps wrote {path}: {result}");
            }
        }
    }

    #[test]
    fn batch_skips_an_existing_file_named_in_the_export_artboard_order() {
        let dest = vectorcraft_testkit::TempDir::new("batch-picked-artboard-order");
        // Artboards 0, 2, 1 named X, X-2, X write `-X`, `-X-2` and `-X-3`; document order never gives `X-3`.
        let unrelated = dest.join("Alpha-2-X-3.png");
        std::fs::write(&unrelated, b"keep").unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 3})).unwrap();
        for (index, name) in ["X", "X", "X-2"].into_iter().enumerate() {
            s.execute("artboard.rename", &json!({"index": index, "name": name})).unwrap();
        }
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let export = |order: [usize; 3]| json!({"command": "document.export", "params": {"format": "png", "useArtboards": true, "artboards": order}});
        let result = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()),
                    "commands": [export([0, 1, 2]), export([0, 2, 1])]
                }),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"keep");
        let files = result["processed"][0]["result"]["results"][1]["files"].as_array().unwrap();
        assert_eq!(files.len(), 3, "{result}");
        assert!(files.iter().all(|file| file != &json!(unrelated)), "{result}");
    }

    #[test]
    fn batch_rejects_unknown_data_set_naming_but_ignores_it_for_folders() {
        let mut s = with_data_sets(&["Alpha"]);
        let e = s
            .execute("action.batch", &json!({"source": "datasets", "datasetFileNaming": "other", "commands": [{"command": "object.unlockAll"}]}))
            .unwrap_err();
        let msg = e.to_string();
        for value in ["fileNumber", "fileDataSetName", "dataSetName"] {
            assert!(msg.contains(value), "{msg}");
        }
        assert!(
            s.execute("action.batch", &json!({"source": "datasets", "datasetFileNaming": 7, "commands": [{"command": "object.unlockAll"}]})).is_err()
        );
        let src = tmp("folder-ignore-src");
        write_svg(&src, "one.svg", "#f00");
        let r = s.execute("action.batch", &json!({"source": "folder", "folder": src.to_string_lossy(), "datasetFileNaming": "other", "commands": [{"command": "object.unlockAll"}]})).unwrap();
        assert_eq!(r["failed"], 0, "{r}");
    }

    #[test]
    fn batch_keeps_data_set_files_inside_the_destination_folder() {
        let root = tmp("set-names-root");
        let dest = root.join("out");
        // The folder that `a/../../x` would pass through on its way out of `out`.
        std::fs::create_dir_all(dest.join("Untitled_a")).unwrap();
        let mut s = with_data_sets(&["a/../../x", "../y"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "stopOnError": false,
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_..-y.vectorcraft", "Untitled_a", "Untitled_a-..-..-x.vectorcraft"], "{r}");
        assert_eq!(file_names(&root), ["out"], "nothing is written outside the destination folder");
    }

    #[test]
    fn batch_saves_data_sets_named_with_separators() {
        let dest = tmp("set-names-sep");
        let exports = tmp("set-names-sep-export");
        let mut s = with_data_sets(&["a/b", "c\\d", "e:f"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "stopOnError": false,
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_a-b.vectorcraft", "Untitled_c-d.vectorcraft", "Untitled_e-f.vectorcraft"], "{r}");
        // Override Export points each data set's export at the destination folder under the same name.
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destinationFolder": exports.to_string_lossy(),
                    "stopOnError": false,
                    "commands": [{"command": "document.export", "params": {"format": "svg"}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&exports), ["Untitled_a-b.svg", "Untitled_c-d.svg", "Untitled_e-f.svg"], "{r}");
    }

    /// Windows does not allow `<`, `>`, `"`, `|`, `?`, `*` or control characters in a file name:
    /// Batch writes them as `-` in a data set's name, on every platform.
    #[test]
    fn batch_saves_data_sets_named_with_characters_windows_does_not_allow() {
        let dest = tmp("set-names-win");
        let mut s = with_data_sets(&["a?b", "c*d<e>", "f\"g|h", "i\u{7}j"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "stopOnError": false,
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(
            file_names(&dest),
            ["Untitled_a-b.vectorcraft", "Untitled_c-d-e-.vectorcraft", "Untitled_f-g-h.vectorcraft", "Untitled_i-j.vectorcraft"],
            "{r}"
        );
    }

    #[test]
    fn batch_gives_each_data_set_a_file_of_its_own() {
        let dest = tmp("set-names-same");
        let mut s = with_data_sets(&["a:b", "a-b", "A-B"]);
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "source": "datasets",
                    "destination": "folder",
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [{"command": "object.unlockAll", "params": {}}]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_eq!(file_names(&dest), ["Untitled_A-B-3.vectorcraft", "Untitled_a-b-2.vectorcraft", "Untitled_a-b.vectorcraft"], "{r}");
    }

    /// A save step with no file to write to fails its data set instead of counting as done, and
    /// Stop on Errors stops there.
    #[test]
    fn a_save_step_that_writes_no_file_fails_its_data_set() {
        let own = "the document has no file of its own to save to";
        let given = "no file to save to was given";
        for (id, reason) in [("document.save", own), ("file.saveAs", given), ("file.saveCopy", given), ("file.saveAsTemplate", given)] {
            for (stop, rows) in [(true, 1), (false, 2)] {
                let mut s = with_data_sets(&["A", "B"]);
                let steps = json!([{"command": "object.unlockAll"}, {"command": id, "params": {}}]);
                let r = s.execute("action.batch", &json!({"source": "datasets", "stopOnError": stop, "commands": steps})).unwrap();
                assert_eq!((r["count"].as_u64(), r["failed"].as_u64(), r["stopped"].as_bool()), (Some(rows), Some(rows), Some(stop)), "{r}");
                for row in r["processed"].as_array().unwrap() {
                    assert_eq!(row["error"], format!("action step 2 (`{id}`) failed: {reason}"), "{r}");
                }
                assert!(s.doc().unwrap().path.is_none(), "{id}");
            }
        }
        // A document restored by Data Recovery keeps its path, and Save writes no file for it.
        let path = tmp("recovered-save-step").join("template.vectorcraft");
        let mut s = saved_with_two_data_sets(&path);
        let bytes = std::fs::read(&path).unwrap();
        s.doc_mut().unwrap().recovered = true;
        let r = s.execute("action.batch", &json!({"source": "datasets", "commands": [{"command": "document.save"}]})).unwrap();
        assert_eq!(r["processed"], json!([{"dataset": "A", "error": format!("action step 1 (`document.save`) failed: {own}")}]), "{r}");
        assert_eq!(r["stopped"], true, "{r}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "the file stays as it was");
    }

    #[test]
    fn one_file_rule_covers_save_and_close_and_steps_left_in_place() {
        let saved = saved_with_two_data_sets(&tmp("one-file-rule").join("template.vectorcraft"));
        let unsaved = with_data_sets(&["a"]);
        let with = |extra: Value| {
            let mut p = json!({"source": "datasets", "commands": [{"command": "document.export", "params": {"path": "/x/a.png"}}]});
            for (k, v) in extra.as_object().unwrap() {
                p[k] = v.clone();
            }
            batch_overwrites_one_file(&saved, &p)
        };
        assert!(with(json!({})), "an export with its own path");
        assert!(!with(json!({"destination": "folder", "destinationFolder": "/out"})));
        assert!(with(json!({"destination": "folder", "destinationFolder": "/out", "overrideExport": false})));
        assert!(!with(json!({"destination": "folder", "destinationFolder": "/out", "overrideSave": false})));
        assert!(!with(json!({"source": "folder"})), "a folder source opens a file per pass");
        assert!(with(json!({"destination": "saveAndClose", "commands": [{"command": "object.unlockAll"}]})));
        let saved_as = json!({"commands": [{"command": "file.saveAs", "params": {"path": "/x/a.svg"}}]});
        assert!(with(saved_as.clone()));
        assert!(!with(json!({"destination": "folder", "destinationFolder": "/out", "commands": saved_as["commands"]})));
        assert!(!with(json!({"commands": [{"command": "file.saveAs", "params": {}}]})), "no path: the step writes no file");
        assert!(!with(json!({"commands": [{"command": "document.export", "params": {"format": "png"}}]})), "no path: the data comes back");
        let copy = json!([{"command": "file.saveCopy", "params": {"path": "/x/a.vectorcraft"}}]);
        assert!(with(json!({"destination": "folder", "destinationFolder": "/out", "commands": copy})), "Override Save leaves copies alone");
        let save = |format: Option<&str>| {
            let params = format.map_or(json!({}), |f| json!({"format": f}));
            json!({"source": "datasets", "commands": [{"command": "document.save", "params": params}]})
        };
        assert!(batch_overwrites_one_file(&saved, &save(None)), "the document's own file");
        assert!(batch_overwrites_one_file(&saved, &save(Some("vectorcraft"))), "the document's own format");
        assert!(!batch_overwrites_one_file(&unsaved, &save(None)), "a document never saved has no file to write");
        assert!(!batch_overwrites_one_file(&saved, &save(Some("svg"))), "another format without a path: the data comes back");
        assert!(!with(json!({"commands": [{"command": "file.saveCopy", "params": {"folder": "/x"}}]})), "a folder alone: the data comes back");
        let screens = json!([{"command": "document.exportForScreens", "params": {"folder": "/x"}}]);
        assert!(
            !with(json!({"destination": "folder", "destinationFolder": "/out", "commands": screens})),
            "Override Export gives each data set its own folder"
        );
        assert!(
            with(json!({"destination": "folder", "destinationFolder": "/out", "overrideExport": false, "commands": screens})),
            "without Override Export the step keeps its folder"
        );
        assert!(with(json!({"commands": screens})), "without a destination folder the step keeps its folder");
        assert!(!with(json!({"commands": [{"command": "document.exportForScreens", "params": {}}]})));
        let preset = json!([{"command": "document.exportForScreens", "params": {"exportPreset": "Logo Package"}}]);
        assert!(!with(json!({"commands": preset})), "a preset without a folder: the data comes back");
        for id in
            ["document.exportPdf", "document.exportEps", "document.exportDxf", "document.exportForWeb", "document.exportForOffice", "cut.export"]
        {
            let step = json!([{"command": id, "params": {"path": "/x/a.out"}}]);
            assert!(!with(json!({"destination": "folder", "destinationFolder": "/out", "commands": step})), "{id} gets a file for each data set");
            assert!(
                with(json!({"destination": "folder", "destinationFolder": "/out", "overrideExport": false, "commands": step})),
                "{id} keeps its path without Override Export"
            );
            assert!(with(json!({"commands": step})), "{id} keeps its path without a destination folder");
            assert!(!with(json!({"commands": [{"command": id, "params": {}}]})), "{id} without a path: the data comes back");
        }
        for id in ["css.export", "document.exportForWeb.saveColorTable", "links.unembed", "file.print"] {
            let step = json!([{"command": id, "params": {"path": "/x/a.out"}}]);
            assert!(with(json!({"destination": "folder", "destinationFolder": "/out", "commands": step})), "{id} keeps its path");
        }
        for id in ["css.export", "document.exportForWeb.saveColorTable", "links.unembed"] {
            assert!(!with(json!({"commands": [{"command": id, "params": {}}]})), "{id} without a path: the data comes back");
        }
        let compare = |params: Value| json!({"commands": [{"command": "document.compare", "params": params}]});
        assert!(with(compare(json!({"path": "/x/a.png", "diffPath": "/x/diff.png"}))), "each comparison replaces the picture of the last");
        assert!(!with(compare(json!({"path": "/x/a.png"}))), "the image at `path` is only read");
        let package = |params: Value| json!({"destinationFolder": "/out", "commands": [{"command": "file.package", "params": params}]});
        assert!(with(package(json!({"folder": "/x"}))), "each package replaces the last in its own folder");
        assert!(with(package(json!({"folder": ""}))), "an empty folder still writes the package");
        assert!(!with(package(json!({}))), "without a folder the package data comes back");
        let save_then_package = |params: Value| json!({"destinationFolder": "/out", "commands": [{"command": "document.save"}, {"command": "file.package", "params": params}]});
        assert!(!with(save_then_package(json!({"folder": "/x"}))), "the redirected save gives each package its own name");
        assert!(with(save_then_package(json!({"folder": "/x", "name": "Fixed"}))), "an explicit name keeps the package folder fixed");
        let package = json!({"command": "file.package", "params": {"folder": "/x"}});
        let (save, save_as) = (json!({"command": "document.save"}), json!({"command": "file.saveAs"}));
        let template = json!({"command": "document.save", "params": {"format": "template"}});
        for (steps, warned) in [
            // A save after the package leaves the last data set's name for the next one.
            (json!([package, save]), true),
            (json!([package, save, package]), true),
            (json!([template, package, save_as]), true),
            (json!([save_as, package]), false),
            (json!([save, package, package, save]), false),
        ] {
            assert_eq!(with(json!({"destinationFolder": "/out", "commands": steps})), warned, "{steps}");
        }
        let close = json!({"destination": "saveAndClose", "destinationFolder": "/out", "commands": [{"command": "object.unlockAll"}, save]});
        assert!(!with(close), "Save and Close comes after every step");
        // The save may be of the document that a step before it made or activated.
        for (id, warned) in [("document.activate", true), ("file.new", true), ("file.recovery.restore", true), ("document.open", false)] {
            let steps = json!([{"command": id}, {"command": "document.save"}, {"command": "document.activate", "params": {"index": 0}}, package]);
            assert!(with(json!({"destinationFolder": "/out", "commands": steps})), "{id}, then back to the data sets' document");
            let steps = json!([{"command": id}, {"command": "document.save"}, package]);
            assert_eq!(with(json!({"destinationFolder": "/out", "commands": steps})), warned, "{id}, then a package");
            let steps = json!([{"command": id}, {"command": "document.save"}]);
            let close = json!({"destination": "saveAndClose", "destinationFolder": "/out", "commands": steps});
            assert_eq!(with(close), warned, "{id}, then Save and Close");
        }
    }

    /// For every engine command and param that name a write destination, the batch warns when the
    /// step keeps that destination, or the pair is exempt for one of the reasons below.
    #[test]
    fn every_command_that_writes_files_is_covered_or_is_exempt() {
        const EXEMPT: &[(&str, &str)] = &[
            // A batch does not run in a batch.
            ("action.batch", "destinationFolder"),
            ("action.batch", "errorLogPath"),
            // A number is added when the name is taken.
            ("addon.document.exportAllOpen", "folder"),
            ("addon.document.saveTimestampedCopy", "folder"),
            ("links.unembed", "folder"),
            // Paired PDFs refuse existing files.
            ("cut.exportPdfs", "folder"),
            // Batch Trace traces the files in a folder.
            ("addon.document.batchTraceFolder", "destinationFolder"),
            // These only set a preference.
            ("prefs.set", "recoveryFolder"),
            ("prefs.set", "templatesFolder"),
            // Libraries, presets, preferences and settings.
            ("brush.saveLibrary", "path"),
            ("document.exportPresets.export", "path"),
            ("file.info.saveTemplate", "path"),
            ("flattener.presets.export", "path"),
            ("graphicStyle.saveLibrary", "path"),
            ("imageTrace.presets.export", "path"),
            ("library.export", "path"),
            ("material.export", "path"),
            ("pdf.preset.export", "path"),
            ("perspective.presets.export", "path"),
            ("prefs.export", "path"),
            ("print.presets.export", "path"),
            ("swatch.library.save", "path"),
            ("symbol.saveLibrary", "path"),
            ("type.compositeFonts.export", "path"),
            ("type.mojikumiSets.export", "path"),
            ("view.proofSetup.save", "path"),
            // Every data set in one file.
            ("dataset.export", "path"),
            ("variable.saveLibrary", "path"),
        ];
        let session = with_data_sets(&["A", "B"]);
        let warns = |id: &str, key: &str| {
            let step = json!({"command": id, "params": {key: "/x/a.out"}});
            batch_overwrites_one_file(&session, &json!({"source": "datasets", "commands": [step]}))
        };
        let mut not_covered: Vec<_> = vectorcraft_testkit::path_roots::write_destinations().filter(|(id, key)| !warns(id, key)).collect();
        let mut exempt = EXEMPT.to_vec();
        not_covered.sort_unstable();
        exempt.sort_unstable();
        assert_eq!(not_covered, exempt);
    }

    /// An asset export that names a folder writes every data set there unless Override Export gives
    /// each its own; one that names none returns its files.
    #[test]
    fn batch_warns_for_a_fixed_folder_in_recorded_asset_exports() {
        let session = with_data_sets(&["A", "B"]);
        for id in ["assets.export", "assets.export3D"] {
            let warns = |batch: Value, params: Value| {
                let mut p = json!({"source": "datasets", "commands": [{"command": id, "params": params}]});
                p.as_object_mut().unwrap().extend(batch.as_object().unwrap().clone());
                batch_overwrites_one_file(&session, &p)
            };
            let kept = json!({"folder": "/x"});
            assert!(warns(json!({}), kept.clone()), "{id} keeps its folder without a destination folder");
            assert!(warns(json!({"destinationFolder": "/out", "overrideExport": false}), kept.clone()), "{id} keeps its folder");
            assert!(!warns(json!({"destinationFolder": "/out"}), kept), "{id} gets a folder for each data set");
            for none in [json!({}), json!({"folder": ""}), json!({"folder": null})] {
                assert!(!warns(json!({}), none.clone()), "{id} {none}: the data comes back");
            }
        }
    }

    #[test]
    fn batch_warns_for_fixed_paths_in_recorded_font_exports() {
        let session = with_data_sets(&["A", "B"]);
        for (id, step) in [
            (crate::font_specimen::COMMAND, json!({"path": "/x/example.pdf"})),
            ("document.exportFont", json!({"path": "/x/example.woff2", "format": "woff2"})),
            ("document.exportFontFeatures", json!({"path": "/x/example.fea"})),
            ("document.exportFontCollection", json!({"path": "/x/example.ttc", "format": "ttc"})),
        ] {
            let mut params = json!({
                "source": "datasets", "destination": "folder", "destinationFolder": "/out", "overrideExport": false,
                "commands": [{"command": id, "params": step}]
            });
            assert!(batch_overwrites_one_file(&session, &params), "{id} keeps its recorded path with Override Export off");
            params["overrideExport"] = json!(true);
            assert!(!batch_overwrites_one_file(&session, &params), "{id} writes separate files with Override Export on");
        }
    }

    #[test]
    fn batch_refuses_save_and_close_over_data_sets_of_a_converted_or_recovered_document() {
        for converted in [true, false] {
            let path = tmp(if converted { "converted-sets" } else { "recovered-sets" }).join("template.vectorcraft");
            let mut s = saved_with_two_data_sets(&path);
            let bytes = std::fs::read(&path).unwrap();
            let (active, revision) = {
                let st = s.doc_mut().unwrap();
                if converted {
                    st.converted = true;
                } else {
                    st.recovered = true;
                }
                (st.doc.variables.active_dataset.clone(), st.revision)
            };
            let msg = save_and_close_over_data_sets(&mut s).unwrap_err().to_string();
            assert!(msg.ends_with("save the document with Save As before Save and Close"), "{msg}");
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "the file is not written");
            let st = s.doc().unwrap();
            assert_eq!(st.doc.variables.active_dataset, active, "no data set is selected");
            assert_eq!(st.revision, revision, "no step runs");
        }
    }

    #[test]
    fn batch_refuses_save_and_close_over_data_sets_of_an_unsaved_document() {
        let mut s = with_data_sets(&["a", "b"]);
        let (active, revision) = {
            let st = s.doc().unwrap();
            (st.doc.variables.active_dataset.clone(), st.revision)
        };
        let msg = save_and_close_over_data_sets(&mut s).unwrap_err().to_string();
        assert!(msg.ends_with("the document has never been saved"), "{msg}");
        let st = s.doc().unwrap();
        assert_eq!(st.doc.variables.active_dataset, active, "no data set is selected");
        assert_eq!(st.revision, revision, "no step runs");
        assert!(st.path.is_none());
    }

    #[test]
    fn batch_save_and_close_saves_and_closes_each_source_file() {
        let src = tmp("save-close-src");
        let a = write_svg(&src, "a.svg", "#f00");
        let before = std::fs::read(&a).unwrap();
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({"folder": src.to_string_lossy(), "destination": "saveAndClose", "commands": [{"command": "object.unlockAll", "params": {}}]}),
            )
            .unwrap();
        assert_eq!(r["failed"], 0, "{r}");
        assert_ne!(std::fs::read(&a).unwrap(), before, "the source file is saved over");
        assert_eq!(file_names(&src), ["a.svg"], "{r}");
        assert!(s.doc().is_err(), "the source file is closed");
    }

    #[test]
    fn batch_refuses_nesting_and_empty_commands() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        assert!(s.execute("action.batch", &json!({"commands": []})).is_err());
        assert!(
            s.execute(
                "action.batch",
                &json!({
                    "folder": ".",
                    "commands": [{"command": "command.batch", "params": {"commands": []}}]
                })
            )
            .is_err()
        );
    }

    /// The steps of the step-number tests: an Open the batch skips, a step that works, and one that
    /// fails (an Align with nothing selected).
    fn open_then_failing_align() -> Value {
        json!([
            {"command": "document.open", "params": {"path": "/no/such/file.svg"}},
            {"command": "object.unlockAll", "params": {}},
            {"command": "object.align", "params": {}}
        ])
    }

    /// The step a source's error names, after `action step ` and before ` failed: `.
    fn named_step(r: &Value, row: usize) -> String {
        let e = r["processed"][row]["error"].as_str().unwrap_or_default();
        assert!(!e.contains("batch step"), "{r}");
        e.strip_prefix("action step ").and_then(|e| e.split_once(" failed: ")).map(|(step, _)| step.to_string()).unwrap_or_else(|| e.to_string())
    }

    /// A failed step of a folder batch is named by its place in the `commands` sent, from 1, with the
    /// Open step that Override Open skips counted; the reason follows unchanged.
    #[test]
    fn a_folder_batch_error_names_the_step_in_the_commands_sent() {
        let src = tmp("step-number-src");
        write_svg(&src, "a.svg", "#f00");
        write_svg(&src, "b.svg", "#0f0");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        // `command.batch` itself still numbers its steps from 0.
        let reason = s
            .execute(
                "command.batch",
                &json!({"commands": [{"command": "object.unlockAll", "params": {}}, {"command": "object.align", "params": {}}]}),
            )
            .unwrap_err()
            .to_string();
        let reason = reason.strip_prefix("batch step 1 (`object.align`) failed: ").unwrap_or_else(|| panic!("{reason}")).to_string();
        for (stop, rows) in [(true, 1), (false, 2)] {
            let r = s
                .execute("action.batch", &json!({"folder": src.to_string_lossy(), "stopOnError": stop, "commands": open_then_failing_align()}))
                .unwrap();
            assert_eq!(r["failed"], rows, "{r}");
            for row in 0..rows {
                assert_eq!(r["processed"][row]["error"], format!("action step 3 (`object.align`) failed: {reason}"), "{r}");
            }
        }
    }

    /// With Override Open off, a recorded Open step runs, and its failure is named as the first step.
    #[test]
    fn a_recorded_open_that_fails_is_the_first_step() {
        let src = tmp("step-number-open-src");
        write_svg(&src, "a.svg", "#f00");
        let mut s = Session::new();
        let r = s
            .execute("action.batch", &json!({"folder": src.to_string_lossy(), "overrideOpen": false, "commands": open_then_failing_align()}))
            .unwrap();
        assert_eq!(named_step(&r, 0), "1 (`document.open`)", "{r}");
    }

    /// A data set batch, which always skips Open steps, names a failed step by its place in the
    /// `commands` sent for every data set it fails on.
    #[test]
    fn a_data_set_batch_error_names_the_step_in_the_commands_sent() {
        let mut s = with_data_sets(&["Alpha", "Beta"]);
        for (stop, rows) in [(true, 1), (false, 2)] {
            let r = s.execute("action.batch", &json!({"source": "datasets", "stopOnError": stop, "commands": open_then_failing_align()})).unwrap();
            assert_eq!(r["failed"], rows, "{r}");
            for row in 0..rows {
                assert_eq!(named_step(&r, row), "3 (`object.align`)", "{r}");
            }
        }
    }

    /// A recorded export that Override Export points into the destination folder keeps its place in
    /// the `commands` sent when it fails.
    #[test]
    fn a_redirected_export_that_fails_keeps_its_place() {
        let src = tmp("step-number-export-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = tmp("step-number-export-out");
        let mut s = Session::new();
        let r = s
            .execute(
                "action.batch",
                &json!({
                    "folder": src.to_string_lossy(),
                    "destinationFolder": dest.to_string_lossy(),
                    "commands": [
                        {"command": "document.open", "params": {"path": "/no/such/file.svg"}},
                        {"command": "object.unlockAll", "params": {}},
                        // Nothing is selected, so the export of the selection fails.
                        {"command": "document.exportForScreens", "params": {"selection": "one", "formats": [{"format": "svg"}]}}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        assert_eq!(named_step(&r, 0), "3 (`document.exportForScreens`)", "{r}");
    }

    /// A source file that does not open, which the batch opens itself, gives the open's own error
    /// with no step number.
    #[test]
    fn a_source_that_does_not_open_names_no_step() {
        let src = tmp("step-number-bad-src");
        std::fs::write(src.join("a.svg"), "not an svg").unwrap();
        let mut s = Session::new();
        let r = s.execute("action.batch", &json!({"folder": src.to_string_lossy(), "commands": open_then_failing_align()})).unwrap();
        assert_eq!(r["failed"], 1, "{r}");
        let e = r["processed"][0]["error"].as_str().unwrap_or_default();
        assert!(!e.is_empty() && !e.contains("action step") && !e.contains("batch step"), "{r}");
    }

    /// A `prefs.import` step, which `command.batch` does not run, is refused before any file opens.
    #[test]
    fn a_prefs_import_step_is_refused_before_any_file_opens() {
        let src = tmp("step-number-prefs-src");
        write_svg(&src, "a.svg", "#f00");
        let mut s = Session::new();
        let p = json!({"folder": src.to_string_lossy(), "commands": [{"command": "object.unlockAll"}, {"command": "prefs.import", "params": {}}]});
        let e = s.execute("action.batch", &p).unwrap_err().to_string();
        assert!(e.contains("action step 2 (`prefs.import`) failed: `prefs.import` runs on its own, not as a batch step"), "{e}");
        assert!(s.active().is_none(), "no file was opened");
    }

    #[test]
    fn batch_accepts_null_and_omitted_specimen_params() {
        for step in [json!({"command": crate::font_specimen::COMMAND, "params": null}), json!({"command": crate::font_specimen::COMMAND})] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
            let params = json!({"source": "datasets", "commands": [step]});
            let result = s.execute("action.batch", &params);
            assert!(result.is_ok(), "{step}: {result:?}");
            let result = result.unwrap();
            assert_eq!(
                result["processed"][0]["error"],
                "action step 1 (`document.exportFontSpecimen`) failed: invalid parameters for `document.exportFontSpecimen`: Specify a font family."
            );
        }
    }

    /// A wrong `index` or `view` of Close Others and Close to the Right is refused before the first step writes its file.
    #[test]
    fn a_wrong_tab_to_close_is_refused_before_the_batch_writes() {
        let src = tmp("invalid-close-src");
        write_svg(&src, "a.svg", "#f00");
        let dest = vectorcraft_testkit::TempDir::new("invalid-close-dest");
        let output = dest.join("art.svg");
        for (command, params, key) in [("file.closeOthers", json!({"index": "1"}), "index"), ("file.closeToTheRight", json!({"view": 1.5}), "view")] {
            let mut s = Session::new();
            let export = json!({"command": "document.export", "params": {"path": output, "format": "svg"}});
            let steps = json!([export, {"command": command, "params": params}]);
            let error = s.execute("action.batch", &json!({"folder": src, "commands": steps})).unwrap_err().to_string();
            assert!(error.contains(&format!("`{key}` must be a non-negative integer")), "{command} {params}: {error}");
            assert!(!output.exists(), "{command} {params}");
            assert!(s.documents().is_empty(), "{command} {params}");
        }
    }

    #[test]
    fn invalid_font_options_are_refused_before_any_batch_step_runs() {
        let src = tmp("invalid-font-options-src");
        let drawing = write_svg(&src, "a.svg", "#f00");
        let dest = vectorcraft_testkit::TempDir::new("invalid-font-options-dest");
        let first_output = dest.join("art.svg");
        let mut direct = Session::new();
        direct.execute("document.open", &json!({"path": drawing})).unwrap();
        for (command, params, message) in [
            (crate::font_specimen::COMMAND, json!({"baseline": 1001}), "Use an integer baseline from 0 to 1,000."),
            (crate::font_specimen::COMMAND, json!({"margin": "50"}), "Use an integer margin from 0 to 500."),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Proof", "sequence": "A", "sample": (["A"; 21].join("\n"))}),
                "Use 1 to 20 proof lines of up to 80 characters each.",
            ),
            ("document.exportFont", json!({"format": "ttf", "margin": 501}), "Use an integer margin from 0 to 500."),
            ("document.exportFont", json!({"format": "ttf", "autoSpace": 1}), "autoSpace must be a boolean."),
            ("document.exportFont", json!({"format": "ttf", "acknowledgeLoss": "true"}), "acknowledgeLoss must be a boolean."),
            ("document.exportFont", json!({"format": "unknown"}), "Unknown font format."),
            (
                "document.exportFont",
                json!({"format": "web", "family": "Proof", "sequence": "A", "sample": (["A"; 21].join("\r"))}),
                "Use 1 to 20 proof lines of up to 80 characters each.",
            ),
            (
                "document.exportFont",
                json!({"format": "png", "family": "Proof", "sequence": "A", "sample": (["A"; 21].join("\n"))}),
                "Use 1 to 20 proof lines of up to 80 characters each.",
            ),
            (
                "document.exportFont",
                json!({"format": "csv", "family": "Proof", "sequence": "A", "sample": ("A".repeat(81))}),
                "Use 1 to 20 proof lines of up to 80 characters each.",
            ),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Bad/Name", "sequence": "A"}),
                "Use 1 to 48 letters A to Z, digits, spaces or hyphens for the family.",
            ),
            (
                "document.exportFont",
                json!({"format": "ttf", "family": "Proof", "sequence": "A", "pairs": "AV nope"}),
                "Enter pairs as AV -60, To -30 using mapped characters.",
            ),
            ("document.exportFontFeatures", json!({"sequence": "A", "pairs": "AV nope"}), "Enter pairs as AV -60, To -30 using mapped characters."),
            (
                "document.exportFont",
                json!({"format": "ttf", "family": "Proof", "sequence": "A", "features": {"previewWeight": 399}}),
                "Use a preview weight from 400 to 900 and an alternate index from 0 to 32.",
            ),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Proof", "sequence": "A", "features": {"previewAlternate": 33}}),
                "Use a preview weight from 400 to 900 and an alternate index from 0 to 32.",
            ),
            (
                "document.exportFont",
                json!({"format": "ttf", "family": "Proof", "sequence": "A", "features": {"previewWidth": 74}}),
                "Use a preview width from 75 to 100 and a slant from -12 to 0. Start a slant axis with upright outlines.",
            ),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Proof", "sequence": "A", "features": {"previewSlant": 1}}),
                "Use a preview width from 75 to 100 and a slant from -12 to 0. Start a slant axis with upright outlines.",
            ),
            (
                "document.exportFont",
                json!({"format": "ttf", "family": "Proof", "sequence": "A", "features": {"previewFeatures": ["liga"]}}),
                "Choose distinct OpenType preview tags.",
            ),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Proof", "sequence": "A", "features": {"previewFeatures": ["smcp", "smcp"]}}),
                "Choose distinct OpenType preview tags.",
            ),
            (
                "document.exportFont",
                json!({"format": "ttf", "family": "Proof", "sequence": "A", "features": {"italicAngle": -12}}),
                "Use an angle from -45 to 45 degrees for italic styles.",
            ),
            (
                crate::font_specimen::COMMAND,
                json!({"family": "Proof", "sequence": "A", "features": {"metadata": {"vendorUrl": "ftp://example.com"}}}),
                "Use absolute HTTP or HTTPS URLs in font metadata.",
            ),
            ("document.exportFont", json!({"format": "ttf", "family": "Proof", "path": " "}), "Specify a nonempty path."),
            (crate::font_specimen::COMMAND, json!({"family": "Proof", "path": ""}), "Specify a nonempty path."),
            ("document.exportFontCollection", json!({}), "Specify a font collection format."),
            ("document.exportFontCollection", json!({"format": "ttf"}), "Choose TTC or OTC for a font collection."),
            ("document.exportFontCollection", json!({"format": "ttc", "acknowledgeLoss": "true"}), "acknowledgeLoss must be a boolean."),
            ("document.exportFontCollection", json!({"format": "otc", "documents": [0, 0]}), "List each drawing once."),
            ("document.exportFontCollection", json!({"format": "ttc", "path": " "}), "Specify a nonempty path."),
        ] {
            let mut batch = Session::new();
            let result = batch.execute(
                "action.batch",
                &json!({
                    "folder": src,
                    "commands": [
                        {"command": "document.export", "params": {"format": "svg", "path": first_output}},
                        {"command": command, "params": params},
                    ],
                }),
            );
            assert!(!first_output.exists(), "the earlier export ran before rejecting {command} with {params}");
            assert!(batch.active().is_none(), "a source file was opened");
            let own = direct.execute(command, &params).unwrap_err().to_string();
            assert_eq!(own, format!("invalid parameters for `{command}`: {message}"));
            assert_eq!(result.unwrap_err().to_string(), format!("invalid parameters for `action.batch`: action step 2 (`{command}`) failed: {own}"));
        }
    }

    #[test]
    fn a_blank_font_path_passes_the_batch_checks_only_when_override_export_replaces_it() {
        use super::super::super::params::check_params;
        for (command, params) in [
            ("document.exportFont", json!({"format": "ttf", "family": "Proof", "path": " "})),
            (crate::font_specimen::COMMAND, json!({"family": "Proof", "path": " "})),
            ("document.exportFontCollection", json!({"format": "ttc", "path": " "})),
        ] {
            let step = json!({"command": command, "params": params});
            let batch = |extra: Value| {
                let mut p = json!({"source": "datasets", "commands": [step.clone()]});
                p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
                check_params("action.batch", &p)
            };
            assert!(batch(json!({"destinationFolder": "out"})).is_ok(), "{command}");
            assert!(batch(json!({"destinationFolder": "out", "overrideExport": true})).is_ok(), "{command}");
            assert!(batch(json!({"destinationFolder": "out", "overrideExport": false})).is_err(), "{command}");
            assert!(batch(json!({})).is_err(), "{command}");
        }
    }

    #[test]
    fn batch_writes_a_specimen_whose_blank_path_override_export_replaces() {
        let dest = vectorcraft_testkit::TempDir::new("batch-specimen-blank-path");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 1000})).unwrap();
        s.execute("artboard.rename", &json!({"index": 0, "name": "A"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 50, "y": 200, "width": 450, "height": 600})).unwrap();
        s.execute("dataset.new", &json!({"name": "Alpha"})).unwrap();
        let specimen = json!({"command": crate::font_specimen::COMMAND, "params": {"family": "Proof", "sample": "A", "sizes": [12], "path": " "}});
        let result = s
            .execute(
                "action.batch",
                &json!({"source": "datasets", "datasetFileNaming": "dataSetName", "destinationFolder": (dest.to_string_lossy()), "commands": [specimen]}),
            )
            .unwrap();
        assert_eq!(result["failed"], 0, "{result}");
        assert!(std::fs::read(dest.join("Alpha.pdf")).unwrap().starts_with(b"%PDF-"), "{result}");
    }

    /// Each step the checks before the batch refuse is named by its place in `commands`, from 1,
    /// as a step that fails as it runs is, and no source file is opened.
    #[test]
    fn a_refused_step_is_named_by_its_place_from_1() {
        let src = tmp("step-number-refused-src");
        write_svg(&src, "a.svg", "#f00");
        let prefix = "invalid parameters for `action.batch`: ";
        let cases = [
            (json!({"params": {}}), "action step 2 failed: missing `command`"),
            (json!({"command": "select.al"}), "action step 2 (`select.al`) failed: unknown command `select.al`; did you mean `select.all`?"),
            (json!({"command": "command.batch", "params": {"commands": []}}), "action step 2 (`command.batch`) failed: batches cannot nest"),
            (json!({"command": "action.batch", "params": {}}), "action step 2 (`action.batch`) failed: batches cannot nest"),
            (
                json!({"command": "view.saved.new", "params": {"center": [0, 0], "zoom": 0}}),
                "action step 2 (`view.saved.new`) failed: invalid parameters for `view.saved.new`: `zoom` must be a number > 0, not 0",
            ),
        ];
        for (step, want) in cases {
            let mut s = Session::new();
            let p = json!({"folder": src.to_string_lossy(), "commands": [{"command": "object.unlockAll"}, step]});
            let e = s.execute("action.batch", &p).unwrap_err().to_string();
            assert_eq!(e, format!("{prefix}{want}"), "{step}");
            assert!(s.active().is_none(), "{step}: a file was opened");
            assert!(s.journal.is_empty(), "{step}: a step ran");
        }
    }

    /// The parameter check of an `action.batch` names the step whose params it refuses, from 1;
    /// that of a `command.batch` passes the step's error on as it is.
    #[test]
    fn the_parameter_check_names_the_refused_step() {
        let bad_view = json!({"command": "view.saved.new", "params": {"center": [0, 0], "zoom": 0}});
        let commands = json!([{"command": "object.unlockAll"}, {"command": "select.all"}, bad_view]);
        let own = "invalid parameters for `view.saved.new`: `zoom` must be a number > 0, not 0";
        let e = crate::cmd::params::check_params("action.batch", &json!({"commands": commands})).unwrap_err().to_string();
        assert_eq!(e, format!("invalid parameters for `action.batch`: action step 3 (`view.saved.new`) failed: {own}"));
        let e = crate::cmd::params::check_params("command.batch", &json!({"commands": commands})).unwrap_err().to_string();
        assert_eq!(e, own);
    }

    /// The ids of the File menu's Open… and Save in the app (`file.open`, `file.save`) and
    /// `document.close` are not engine commands, so a step with one is refused before the batch
    /// starts, with Override Open and Override Save on or off.
    #[test]
    fn steps_with_ids_that_are_not_engine_commands_are_refused() {
        let src = tmp("step-number-aliases-src");
        write_svg(&src, "a.svg", "#f00");
        for id in ["file.open", "file.save", "document.close"] {
            for overrides in [true, false] {
                let mut s = Session::new();
                let p = json!({
                    "folder": src.to_string_lossy(),
                    "overrideOpen": overrides,
                    "overrideSave": overrides,
                    "commands": [{"command": "object.unlockAll"}, {"command": id, "params": {}}],
                });
                let e = s.execute("action.batch", &p).unwrap_err().to_string();
                assert!(
                    e.starts_with(&format!("invalid parameters for `action.batch`: action step 2 (`{id}`) failed: unknown command `{id}`")),
                    "{e}"
                );
                assert!(s.active().is_none(), "{id}: a file was opened");
            }
        }
    }

    /// `command.batch` keeps its own numbering, from 0, for a step that fails.
    #[test]
    fn command_batch_keeps_its_own_step_numbers() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let e = s
            .execute("command.batch", &json!({"commands": [{"command": "object.unlockAll"}, {"command": "object.align", "params": {}}]}))
            .unwrap_err();
        assert!(e.to_string().starts_with("batch step 1 (`object.align`) failed: "), "{e}");
    }
}
