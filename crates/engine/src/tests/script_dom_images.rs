//! Placed and raster items in the script object model: placing a file with `PlacedItems.add()`,
//! relinking, embedding, the encoded image's header, and the file checks.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::*;

include!("support/script_dom_images.rs");

/// How many times the engine read the file at `path` on this thread since the last call.
#[cfg(not(target_arch = "wasm32"))]
fn reads_of(path: &Path) -> usize {
    crate::cmd::fileio::FILES_READ.with(|r| r.take().iter().filter(|p| crate::cmd::findfiles::same_path(Path::new(p), path)).count())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn placing_or_relinking_from_a_script_reads_the_file_once() {
    let base = folder("read-once");
    let (a, b) = (base.join("main/a.png"), base.join("main/b.png"));
    std::fs::write(&a, gray_png(10, 10)).unwrap();
    std::fs::write(&b, gray_png(20, 10)).unwrap();
    let mut s = session();
    reads_of(&a);
    log(&mut s, &base, &format!("app.activeDocument.placedItems.add().file = new File('{}');", js_path(&a)));
    assert_eq!(reads_of(&a), 1, "placing reads the file once");
    log(&mut s, &base, &format!("app.activeDocument.placedItems[0].relink(new File('{}'));", js_path(&b)));
    assert_eq!(reads_of(&b), 1, "relinking reads the file once");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn embed_keeps_an_exact_image_id_above_javascript_integer_precision() {
    let base = folder("embed-big-id");
    let png = base.join("main/a.png");
    std::fs::write(&png, gray_png(4, 4)).unwrap();
    let mut s = session();
    let big = (1u64 << 53) + 1;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let id = place(&mut s, &png, true);
    assert_eq!(id, NodeId(big));
    let out =
        log(&mut s, &base, "var d = app.activeDocument; d.placedItems[0].embed(); vc.log(d.placedItems.length); vc.log(d.rasterItems[0].embedded);");
    assert_eq!(out, [json!(0), json!(true)]);
    assert_eq!(images(&s), vec![(id, None)]);
    let _ = std::fs::remove_dir_all(base);
}

/// Assigning `file` binds the placed item to the image `file.place` made, by its exact id, also
/// for an id above 2^53, which a script number does not hold exactly.
#[test]
fn a_placed_items_file_binds_the_exact_id_of_the_image_placed() {
    let base = folder("big-id");
    let png = base.join("main/a.png");
    std::fs::write(&png, gray_png(4, 4)).unwrap();
    let mut s = session();
    let big = (1u64 << 53) + 1;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let out = log(
        &mut s,
        &base,
        &format!("var p = app.activeDocument.placedItems.add(); p.file = new File('{}'); vc.log(p.file.name); vc.log(p.width);", js_path(&png)),
    );
    assert_eq!(out, vec![json!("a.png"), json!(4)]);
    let imgs = images(&s);
    assert_eq!(imgs.len(), 1, "{imgs:?}");
    assert_eq!(imgs[0].0, NodeId(big));
    let _ = std::fs::remove_dir_all(base);
}

/// A PSD file with a clipping path, placed through a layer's and a group's `placedItems.add()`,
/// goes in as its whole clip group: the path still clips the image, and nothing is left elsewhere.
#[test]
fn a_clipped_file_placed_in_a_layer_or_group_keeps_its_clipping_path() {
    let base = folder("scoped-clipped");
    let psd = base.join("main/cut.psd");
    std::fs::write(&psd, crate::cmd::fileio::tests_psdread::clipped_psd()).unwrap();
    let mut s = session();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, f = new File('{}'), L = d.layers[0], g = L.groupItems.add(), top = d.layers.add();\
             var p = g.placedItems.add(); p.file = f; var q = L.placedItems.add(); q.file = f;\
             vc.log([p.parent === g.pageItems[0], p.parent.clipped, p.parent.pageItems.length]);\
             vc.log([q.parent === L.pageItems[0], q.parent.clipped, q.parent.pageItems.length]);\
             vc.log([g.pageItems.length, L.pageItems.length, top.pageItems.length, d.placedItems.length]);",
            js_path(&psd)
        ),
    );
    assert_eq!(out, [json!([true, true, 2]), json!([true, true, 2]), json!([1, 2, 0, 2])]);
    let _ = std::fs::remove_dir_all(base);
}
