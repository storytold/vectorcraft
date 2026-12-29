//! External references of DXF drawings through the commands: found from the drawing's folder (as
//! stored, with Windows separators, or by file name), listed by `document.dxfInfo` with the file
//! found, read from the path `dxf.xrefPaths` gives, and placed as `document.open` reads them.

use std::path::PathBuf;

use serde_json::{Value, json};
use vectorcraft_engine::file_access::{AutomationRoots, confine};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_dxfxref.rs");
include!("../../../../engine/src/tests/support/cmd/fileio/tests_dxfxref_read.rs");

#[test]
fn a_reference_is_found_from_the_drawings_folder_with_windows_separators() {
    let dir = Folder::new("relative");
    dir.write("plans/plan.dxf", &plan());
    let path = dir.write("host.dxf", &host(r"plans\plan.dxf"));
    let info = Session::new().execute("document.dxfInfo", &json!({"path": path})).unwrap();
    let found = PathBuf::from(info["xrefs"][0]["found"].as_str().unwrap());
    assert_eq!(found.canonicalize().unwrap(), PathBuf::from(dir.file("plans/plan.dxf")).canonicalize().unwrap());
    assert_eq!((info["xrefs"][0]["name"].as_str(), info["xrefs"][0]["path"].as_str()), (Some("Plan"), Some(r"plans\plan.dxf")));
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(symbols(&s), ["Plan"], "{r}");
    assert!(warnings(&r).iter().all(|w| !w.contains("external")), "{r}");
}

#[test]
fn a_reference_moved_beside_the_drawing_is_found_by_its_file_name() {
    let dir = Folder::new("byname");
    dir.write("plan.dxf", &plan());
    let path = dir.write("host.dxf", &host(r"C:\projects\old\plan.dxf"));
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(symbols(&s), ["Plan"]);
}

/// A drawing fitted to the artboard is laid out again when the artboard changed since it was read. A
/// drawing it references, or the drawing itself, that is gone or damaged by then comes in as it was first
/// read, at the new size and with its fixed line weights, and the reply says so once. A drawing that
/// changed and can be read comes in as it is now.
#[test]
fn a_drawing_laid_out_again_keeps_the_references_that_are_gone() {
    let host = |weight: &str, reference: &str| {
        let blocks = [(0, "BLOCK"), (2, "Plan"), (70, "4"), (10, "0"), (20, "0"), (3, "Plan"), (1, reference), (0, "ENDBLK")];
        let insert = [(0, "INSERT"), (8, "0"), (2, "Plan"), (10, "0"), (20, "0")];
        let line = [(0, "LINE"), (8, "0"), (370, weight), (10, "0"), (20, "0"), (11, "10"), (21, "5")];
        dxf(&blocks, &[&insert[..], &line[..]].concat())
    };
    // The width of the placed line and of its stroke.
    let line = |s: &Session, r: &Value| {
        let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
        let group = s.doc().unwrap().doc.node(id).unwrap();
        let line = group.children().unwrap().iter().find(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })).unwrap();
        (line.geometric_bounds().unwrap().width(), line.appearance.stroke().unwrap().width)
    };
    let one_mm = 72.0 / 25.4;
    // What each file holds when the drawing is laid out again (`None`: it is gone), the weight of the
    // line in millimeters and whether files were kept.
    let (first, thicker, damaged) = (host("100", "plans/plan.dxf"), host("200", "plans/plan.dxf"), b"damaged".to_vec());
    for (case, drawing, reference, weight, kept) in [
        ("both there", Some(&first), Some(&plan()), 1.0, false),
        ("the drawing changed", Some(&thicker), Some(&plan()), 2.0, false),
        ("the drawing changed, the reference gone", Some(&thicker), None, 2.0, true),
        ("the reference gone", Some(&first), None, 1.0, true),
        ("the reference gone, with backslashes", Some(&host("200", r"plans\plan.dxf")), None, 2.0, true),
        ("the reference gone, with a dot prefix", Some(&host("200", r".\plans\plan.dxf")), None, 2.0, true),
        ("the reference damaged", Some(&first), Some(&damaged), 1.0, true),
        ("the drawing gone", None, Some(&plan()), 1.0, true),
        ("both gone", None, None, 1.0, true),
    ] {
        let dir = Folder::new("laid-out-again");
        dir.write("plans/plan.dxf", &plan());
        let path = dir.write("host.dxf", &first);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let read = s.prepare_place(&json!({"path": path, "dxf": {"fit": true}})).unwrap().read().unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
        for (name, bytes) in [("host.dxf", drawing), ("plans/plan.dxf", reference)] {
            match bytes {
                Some(bytes) => {
                    dir.write(name, bytes);
                }
                None => std::fs::remove_file(dir.file(name)).unwrap(),
            }
        }
        let r = s.place_read(read).unwrap();
        assert_eq!(symbols(&s), ["Plan"], "{case}: {r}");
        let (width, stroke) = line(&s, &r);
        assert!((width - 1200.0).abs() < 1.0, "{case}: {width}");
        assert!((stroke - weight * one_mm).abs() < 1e-6, "{case}: {stroke}");
        let notes = r["warnings"].as_array().map_or(0, |w| w.iter().filter(|w| *w == vectorcraft_engine::cmd::place::KEPT_FILES).count());
        assert_eq!(notes, usize::from(kept), "{case}: {r}");
    }
}

/// A reference that is gone when its drawing is laid out again isn't replaced by another drawing of the
/// same file name beside the host drawing. The same drawing found there counts as the file.
#[test]
fn a_drawing_laid_out_again_takes_no_other_drawing_of_the_same_name() {
    let other = dxf(&[], &[(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "30")]);
    for (case, beside, kept) in [("another drawing", other, 1), ("the same drawing", plan(), 0)] {
        let dir = Folder::new("laid-out-again-same-name");
        let reference = dir.write("plans/plan.dxf", &plan());
        dir.write("plan.dxf", &beside);
        let path = dir.write("host.dxf", &host("plans/plan.dxf"));
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let read = s.prepare_place(&json!({"path": path, "dxf": {"fit": true}})).unwrap().read().unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
        std::fs::remove_file(reference).unwrap();
        let r = s.place_read(read).unwrap();
        assert_eq!(symbols(&s), ["Plan"], "{case}: {r}");
        let notes = r["warnings"].as_array().map_or(0, |w| w.iter().filter(|w| *w == vectorcraft_engine::cmd::place::KEPT_FILES).count());
        assert_eq!(notes, kept, "{case}: {r}");
        // The first drawing is a level line and fits the width; the other one fits the height.
        let doc = &s.doc().unwrap().doc;
        let placed = doc.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
        let b = placed.geometric_bounds_with(&doc.symbol_boxes()).unwrap();
        assert!((b.width() - 1200.0).abs() < 1.0 && b.height() < 1.0, "{case}: {b:?}");
    }
}

/// When a reference's folder is gone and a copy of the reference is beside the host drawing, the
/// references inside it still come in as they were first read.
#[test]
fn a_drawing_laid_out_again_keeps_the_references_inside_one_that_was_copied() {
    let nested = dxf(
        &[(0, "BLOCK"), (2, "Door"), (70, "4"), (10, "0"), (20, "0"), (3, "Door"), (1, "door.dxf"), (0, "ENDBLK")],
        &[(0, "INSERT"), (8, "0"), (2, "Door"), (10, "0"), (20, "0")],
    );
    let place = |gone: bool| {
        let dir = Folder::new("laid-out-again-nested");
        dir.write("plans/plan.dxf", &nested);
        dir.write("plans/door.dxf", &plan());
        dir.write("plan.dxf", &nested);
        let path = dir.write("host.dxf", &host("plans/plan.dxf"));
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let read = s.prepare_place(&json!({"path": path, "dxf": {"fit": true}})).unwrap().read().unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
        if gone {
            std::fs::remove_dir_all(dir.file("plans")).unwrap();
        }
        s.place_read(read).unwrap();
        symbols(&s)
    };
    let there = place(false);
    assert_eq!(there.len(), 2, "{there:?}");
    assert_eq!(place(true), there);
}

/// Laying out a drawing again skips a self-reference through a symlink that is gone or damaged,
/// even when the host file is replaced.
#[test]
#[cfg(unix)]
fn a_drawing_laid_out_again_skips_a_kept_self_reference_even_when_the_host_is_replaced() {
    let blocks = [(0, "BLOCK"), (2, "Plan"), (70, "4"), (10, "0"), (20, "0"), (3, "Plan"), (1, "link.dxf"), (0, "ENDBLK")];
    let entities = [(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "5"), (0, "INSERT"), (8, "0"), (2, "Plan"), (10, "0"), (20, "0")];
    let first = dxf(&blocks, &entities);
    for (host, replacement) in [("unchanged", None), ("damaged", Some(&b"damaged"[..])), ("same bytes", Some(first.as_slice()))] {
        for (symlink, replace) in [("removed", false), ("replaced", true)] {
            let case = format!("host: {host}, symlink: {symlink}");
            let dir = Folder::new("laid-out-again-cycle");
            let path = dir.write("host.dxf", &first);
            let link = dir.file("link.dxf");
            std::os::unix::fs::symlink("host.dxf", &link).unwrap();
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
            let read = s.prepare_place(&json!({"path": path, "dxf": {"fit": true}})).unwrap().read().unwrap();
            s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
            std::fs::remove_file(&link).unwrap();
            if replace {
                std::fs::write(&link, b"damaged").unwrap();
            }
            if let Some(bytes) = replacement {
                std::fs::rename(dir.write("replacement.dxf", bytes), &path).unwrap();
            }
            let r = s.place_read(read).unwrap();
            assert!(warnings(&r).iter().any(|w| w.contains("naming a drawing that holds them")), "{case}: {r}");
            assert!(symbols(&s).is_empty(), "{case}: the host isn't attached as its own reference: {r}");
        }
    }
}

#[test]
#[cfg(unix)]
fn reference_cycles_compare_file_identities_through_symlinked_folders() {
    // Each synthetic drawing has its own line and references the other drawing.
    let drawing = |stored: &str| {
        let blocks = [(0, "BLOCK"), (2, "Plan"), (70, "4"), (10, "0"), (20, "0"), (1, stored), (0, "ENDBLK")];
        let entities =
            [(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0"), (0, "INSERT"), (8, "0"), (2, "Plan"), (10, "0"), (20, "0")];
        dxf(&blocks, &entities)
    };
    for aliased_root in [false, true] {
        let dir = Folder::new(if aliased_root { "cycle-root-alias" } else { "cycle-back-alias" });
        let real = std::fs::canonicalize(&dir.0).unwrap();
        std::os::unix::fs::symlink(&real, dir.0.join("alias")).unwrap();
        let real_host = real.join("host.dxf").to_string_lossy().into_owned();
        let alias_host = real.join("alias/host.dxf").to_string_lossy().into_owned();
        let (opened, back) = if aliased_root { (&alias_host, &real_host) } else { (&real_host, &alias_host) };
        dir.write("host.dxf", &drawing("plans/plan.dxf"));
        dir.write("plans/plan.dxf", &drawing(back));
        let mut s = Session::new();
        let r = s.execute("document.open", &json!({"path": opened})).unwrap();
        assert!(warnings(&r).iter().any(|w| w.contains("naming a drawing that holds them")), "{r}");
        let doc = &s.documents()[s.active_index().unwrap()].doc;
        assert_eq!(symbols(&s), ["Plan"], "the host isn't attached inside its reference");
        assert!(matches!(&doc.symbols[0].art.kind, vectorcraft_doc::NodeKind::Path { .. }), "the reference keeps only its own line");
        let mut paths = 0;
        doc.walk(|n| {
            if matches!(&n.kind, vectorcraft_doc::NodeKind::Path { .. }) {
                paths += 1;
            }
        });
        assert_eq!(paths, 1, "the host's line is drawn once");
    }
}

#[test]
#[cfg(unix)]
fn reference_cycles_compare_file_identities_through_hard_links() {
    // plan.dxf references the host through a hard link: another name for the same file.
    let drawing = |stored: &str| {
        let blocks = [(0, "BLOCK"), (2, "Plan"), (70, "4"), (10, "0"), (20, "0"), (1, stored), (0, "ENDBLK")];
        let entities =
            [(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0"), (0, "INSERT"), (8, "0"), (2, "Plan"), (10, "0"), (20, "0")];
        dxf(&blocks, &entities)
    };
    let dir = Folder::new("cycle-hard-link");
    let host_path = dir.write("host.dxf", &drawing("plans/plan.dxf"));
    let link = dir.0.join("link.dxf");
    std::fs::hard_link(&host_path, &link).unwrap();
    dir.write("plans/plan.dxf", &drawing(&link.to_string_lossy()));
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": host_path})).unwrap();
    assert!(warnings(&r).iter().any(|w| w.contains("naming a drawing that holds them")), "{r}");
    assert_eq!(symbols(&s), ["Plan"], "the host isn't attached inside its reference");
}

/// A drawing whose file is gone, or damaged, when it is laid out again still skips a reference to itself
/// through a hard link that is there.
#[test]
#[cfg(unix)]
fn a_drawing_that_is_gone_skips_a_self_reference_through_a_hard_link() {
    let blocks = [(0, "BLOCK"), (2, "Plan"), (70, "4"), (10, "0"), (20, "0"), (3, "Plan"), (1, "link.dxf"), (0, "ENDBLK")];
    let entities = [(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "5"), (0, "INSERT"), (8, "0"), (2, "Plan"), (10, "0"), (20, "0")];
    for damaged in [false, true] {
        let dir = Folder::new("laid-out-again-hard-link");
        let path = dir.write("host.dxf", &dxf(&blocks, &entities));
        std::fs::hard_link(&path, dir.file("link.dxf")).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let read = s.prepare_place(&json!({"path": path, "dxf": {"fit": true}})).unwrap().read().unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
        std::fs::remove_file(&path).unwrap();
        if damaged {
            std::fs::write(&path, b"damaged").unwrap();
        }
        let r = s.place_read(read).unwrap();
        assert!(warnings(&r).iter().any(|w| w.contains("naming a drawing that holds them")), "damaged: {damaged}: {r}");
        assert!(symbols(&s).is_empty(), "damaged: {damaged}: {r}");
    }
}

/// A reference whose file is gone when the drawing is laid out again still skips a reference inside it to
/// a hard link of that file. Another drawing in place of the link comes in.
#[test]
#[cfg(unix)]
fn a_reference_that_is_gone_skips_a_reference_to_itself_through_a_hard_link() {
    let nested = dxf(
        &[(0, "BLOCK"), (2, "Inner"), (70, "4"), (10, "0"), (20, "0"), (3, "Inner"), (1, "link.dxf"), (0, "ENDBLK")],
        &[(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "5"), (0, "INSERT"), (8, "0"), (2, "Inner"), (10, "0"), (20, "0")],
    );
    for (gone, replaced, count) in [(false, false, 1), (true, false, 1), (true, true, 2)] {
        let case = format!("gone: {gone}, link replaced: {replaced}");
        let dir = Folder::new("laid-out-again-nested-hard-link");
        let reference = dir.write("nested.dxf", &nested);
        let link = dir.file("link.dxf");
        std::fs::hard_link(&reference, &link).unwrap();
        let path = dir.write("host.dxf", &host("nested.dxf"));
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let read = s.prepare_place(&json!({"path": path, "dxf": {"fit": true}})).unwrap().read().unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
        if gone {
            std::fs::remove_file(&reference).unwrap();
        }
        if replaced {
            std::fs::rename(dir.write("replacement.dxf", &plan()), &link).unwrap();
        }
        let r = s.place_read(read).unwrap();
        assert_eq!(symbols(&s).len(), count, "{case}: {r}");
        let cycle = warnings(&r).iter().any(|w| w.contains("naming a drawing that holds them"));
        assert_eq!(cycle, !replaced, "{case}: {r}");
    }
}

#[test]
fn a_missing_reference_warns_and_a_given_path_reads_it() {
    let dir = Folder::new("given");
    let moved = dir.write("plans/moved.dxf", &plan());
    let path = dir.write("host.dxf", &host("plan.dxf"));
    let info = Session::new().execute("document.dxfInfo", &json!({"path": path})).unwrap();
    assert_eq!(info["xrefs"], json!([{"name": "Plan", "path": "plan.dxf", "found": null, "checked": true}]), "{info}");
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": path})).unwrap();
    assert!(warnings(&r).iter().any(|w| w.contains("`Plan` (plan.dxf) wasn't found")), "{r}");
    assert!(symbols(&s).is_empty());
    let r = s.execute("document.open", &json!({"path": path, "dxf": {"xrefPaths": {"Plan": moved}}})).unwrap();
    assert_eq!(symbols(&s), ["Plan"], "{r}");
}

/// Under read roots, a reference whose given file is outside them is left out, with the warning a
/// missing file gets, and one inside them is read.
#[test]
fn a_reference_outside_the_read_root_is_left_out() {
    let dir = Folder::new("given-outside");
    let outside = dir.write("moved.dxf", &plan());
    let inside = dir.write("plans/moved.dxf", &plan());
    let path = dir.write("plans/host.dxf", &host("plan.dxf"));
    let roots = AutomationRoots::new(&[&PathBuf::from(dir.file("plans"))], &[]).unwrap();
    let params = |given: &str| json!({"path": path, "dxf": {"xrefPaths": {"Plan": given}}});
    let missing = |given: &str| format!("`Plan` ({given}) wasn't found");
    let open = |given: &str| {
        let mut s = Session::new();
        let r = confine(roots.as_ref(), || s.execute("document.open", &params(given))).unwrap();
        (symbols(&s), warnings(&r).iter().any(|w| w.contains(&missing(given))))
    };
    assert_eq!(open(&outside), (vec![], true));
    assert_eq!(open(&inside), (vec!["Plan".to_string()], false));

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let e = confine(roots.as_ref(), || s.execute("file.place", &params(&outside))).unwrap_err().to_string();
    assert!(e.contains("has no art to place") && e.contains(&missing(&outside)), "{e}");
    assert!(symbols(&s).is_empty());
    let r = confine(roots.as_ref(), || s.execute("file.place", &params(&inside))).unwrap();
    assert_eq!(symbols(&s), ["Plan"], "{r}");
    assert!(warnings(&r).iter().all(|w| !w.contains(&missing(&inside))), "{r}");
}

#[test]
fn xref_paths_must_name_a_reference_and_a_file() {
    let dir = Folder::new("bad");
    let path = dir.write("host.dxf", &host("plan.dxf"));
    for bad in [json!({"Plan": ""}), json!({" ": "/x.dxf"}), json!({"Plan": 3})] {
        let e = Session::new().execute("document.open", &json!({"path": path, "dxf": {"xrefPaths": bad}}));
        assert!(e.is_err(), "{bad}");
    }
}

#[test]
fn placing_a_drawing_reads_its_references() {
    let dir = Folder::new("place");
    dir.write("plan.dxf", &plan());
    let path = dir.write("host.dxf", &host("plan.dxf"));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.place", &json!({"path": path, "dxf": {}})).unwrap();
    assert_eq!(symbols(&s), ["Plan"]);
}

#[test]
fn a_drawing_with_only_a_missing_reference_names_it_when_it_cannot_be_placed() {
    let dir = Folder::new("place-missing");
    let path = dir.write("host.dxf", &host("plan.dxf"));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let e = s.execute("file.place", &json!({"path": path, "dxf": {}})).unwrap_err().to_string();
    assert!(e.contains("has no art to place") && e.contains("`Plan`") && e.contains("wasn't found"), "{e}");
    // The row of a batch that places the drawing names the reference too.
    let batch = json!({"folder": dir.file(""), "placeInSameDocument": true, "commands": [{"command": "object.unlockAll"}]});
    let r = s.execute("action.batch", &batch).unwrap();
    let e = r["processed"][0]["error"].as_str().unwrap();
    assert!(e.contains("has no art to place") && e.contains("`Plan`") && e.contains("wasn't found"), "{e}");
}

#[test]
fn dxf_info_looks_for_as_many_references_as_an_import_and_lists_the_rest_unchecked() {
    let dir = Folder::new("info-cap");
    dir.write("plan.dxf", &plan());
    let count = vectorcraft_cad::MAX_XREF_LOOKUPS + 2;
    let names: Vec<String> = (0..count).map(|i| format!("Ref{i:04}")).collect();
    let mut blocks: Vec<(i32, &str)> = vec![];
    for n in &names {
        blocks.extend([(0, "BLOCK"), (2, n.as_str()), (70, "4"), (10, "0"), (20, "0"), (3, n.as_str()), (1, "plan.dxf"), (0, "ENDBLK")]);
    }
    let path = dir.write("host.dxf", &dxf(&blocks, &[]));
    let info = Session::new().execute("document.dxfInfo", &json!({"path": path})).unwrap();
    let rows = info["xrefs"].as_array().unwrap();
    assert_eq!(rows.len(), count, "every reference is listed");
    let checked = rows.iter().filter(|r| r["checked"] == json!(true)).count();
    assert_eq!(checked, vectorcraft_cad::MAX_XREF_LOOKUPS);
    for r in rows {
        assert_eq!(r["path"], json!("plan.dxf"));
        assert_eq!(r["found"].is_string(), r["checked"] == json!(true), "{r}");
    }
    // Where the free memory is known, an import looks for all of them.
    let info =
        vectorcraft_doc::source::with_free(Some(u64::MAX), None, || Session::new().execute("document.dxfInfo", &json!({"path": path}))).unwrap();
    let rows = info["xrefs"].as_array().unwrap();
    assert_eq!(rows.iter().filter(|r| r["found"].is_string()).count(), count);
}

#[test]
fn a_drawing_opened_as_a_template_reads_its_references() {
    let dir = Folder::new("template");
    dir.write("plans/plan.dxf", &plan());
    let path = dir.write("host.dxf", &host("plans/plan.dxf"));
    let mut s = Session::new();
    s.execute("file.newFromTemplate", &json!({"path": path})).unwrap();
    assert_eq!(symbols(&s), ["Plan"]);
}
