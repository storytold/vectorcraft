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
