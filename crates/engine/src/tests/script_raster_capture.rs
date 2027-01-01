//! Rasterizing and capturing art from a script: `Document.rasterize`, `Document.imageCapture`,
//! `RasterizeOptions`, `ImageCaptureOptions` and `object.rasterize` with `ids` and `clipBounds`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::*;

include!("support/script_raster_capture.rs");

/// The new `RasterItem` is bound to the image's exact id, also for an id above 2^53, which a
/// script number does not hold exactly.
#[test]
fn script_rasterize_binds_an_image_id_above_two_to_the_53() {
    let (mut s, a, _) = doc();
    let big = (1u64 << 53) + 1;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let out = log(&mut s, &format!("{RASTERIZE_A} var r = d.rasterize(a); vc.log(r.typename); r.name = 'img';"));
    assert_eq!(out, [json!("RasterItem")]);
    let st = s.active().unwrap();
    assert!(st.doc.node(a).is_none(), "the source art is replaced");
    let mut named = Vec::new();
    st.doc.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) {
            named.push((n.id, n.name.clone()));
        }
    });
    assert_eq!(named.len(), 1, "{named:?}");
    assert!(named[0].0.0 > 1u64 << 53, "{named:?}");
    assert_eq!(named[0].1.as_deref(), Some("img"), "the item names the image itself");
}

/// A destination that becomes a second name of an open document's file after the capture's checks,
/// while the art renders, is refused as the export commits its file.
#[test]
fn capture_refuses_a_destination_linked_to_an_open_document_during_the_export() {
    let base = folder("rebind");
    let (mut s, dir) = capture_doc(&base);
    let source = dir.join("source.vectorcraft");
    std::fs::write(&source, b"kept").unwrap();
    s.active_mut().unwrap().path = Some(source.to_string_lossy().into_owned());
    let target = dir.join("late.png");
    let probe = dir.join("probe-link");
    if std::fs::hard_link(&source, &probe).is_err() {
        // The volume has no hard links.
        let _ = std::fs::remove_dir_all(base);
        return;
    }
    std::fs::remove_file(&probe).unwrap();
    let (from, to) = (source.clone(), target.clone());
    crate::script::dom::BEFORE_CAPTURE_EXPORT.with(|f| *f.borrow_mut() = Some(Box::new(move || std::fs::hard_link(&from, &to).unwrap())));
    let e = file_failure(&mut s, &base, &format!("Folder.userData; app.activeDocument.imageCapture(new File({}));", quoted(&target)));
    assert!(e.contains("cannot write over an open document"), "{e}");
    assert_eq!(std::fs::read(&source).unwrap(), b"kept");
    assert_eq!(std::fs::read(&target).unwrap(), b"kept", "the late link is left as it was");
    let _ = std::fs::remove_dir_all(base);
}

/// A capture of all the art is as large as the art that a linked file draws and shows it, also when the file
/// is removed once the area has been measured. A file that the script may not read counts as its saved
/// preview, in the area too.
#[test]
fn capture_draws_the_linked_file_it_was_measured_with() {
    use vectorcraft_doc::placed_document::with_previews;

    let base = folder("linked");
    let (_, dir) = capture_doc(&base);
    let mut file = Session::new();
    file.execute("file.new", &json!({"width": 60, "height": 60})).unwrap();
    let square = rect(&mut file, 10.0, 10.0, 30.0, 30.0);
    paint(&mut file, &[square], "#ff0000");
    // The file draws its square 40 pt to the right of the box that it is placed by.
    let layer = file.doc().unwrap().doc.layers[0].id.0;
    let moved = json!({"ids": [layer], "item": null, "effect": "distort.transform", "params": {"moveH": 40}});
    file.execute("effect.apply", &moved).unwrap();
    let bytes = vectorcraft_format::save_file(&file.doc().unwrap().doc);

    let forget = |doc: &Document| drop(with_previews(|| doc.with_placed_art().into_owned()));
    // Opens a document in the folder `at` with a link to the file there, before the file is back.
    let opened = |at: &Path| {
        let (path, parent) = (at.join("square.vectorcraft"), at.join("parent.vectorcraft"));
        std::fs::write(&path, &bytes).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        s.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [200, 150], "crop": "bounding"})).unwrap();
        s.execute("document.save", &json!({"path": parent.to_string_lossy()})).unwrap();
        std::fs::remove_file(&path).unwrap();
        let (mut s, _) = capture_doc(&base);
        s.execute("document.open", &json!({"path": parent.to_string_lossy()})).unwrap();
        let doc = s.active().unwrap().doc.clone();
        let previews: Vec<bool> = doc.images.values().map(|blob| blob.is_proxy()).collect();
        assert_eq!(previews, [true], "the document has only the preview");
        forget(&doc);
        (s, doc, path)
    };
    let capture = |s: &mut Session, name: &str| {
        let target = dir.join(name);
        run_file(s, &base, &format!("app.activeDocument.imageCapture(new File({}));", quoted(&target))).unwrap();
        std::fs::read(&target).unwrap()
    };

    let (mut s, doc, path) = opened(&dir);
    let with_preview = capture(&mut s, "preview.png");
    std::fs::write(&path, &bytes).unwrap();
    let linked = path.clone();
    let remove = move || {
        std::fs::remove_file(linked).unwrap();
        forget(&doc);
    };
    crate::script::dom::BEFORE_CAPTURE_EXPORT.with(|f| *f.borrow_mut() = Some(Box::new(remove)));
    let removed = capture(&mut s, "removed.png");
    assert!(!path.exists(), "the file was removed before the art was drawn");
    std::fs::write(&path, &bytes).unwrap();
    let with_file = capture(&mut s, "file.png");
    assert_eq!(removed, with_file);
    assert_ne!(with_preview, with_file, "the preview alone gives another picture");

    let (mut s, _, path) = opened(&base.join("outside"));
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(capture(&mut s, "outside.png"), with_preview);
    let _ = std::fs::remove_dir_all(base);
}
