//! DXF export through the commands: options, artboards, selection, images, and the formats that
//! can't be written (PICT, which opens, and PageMaker).

use serde_json::{Value, json};

use super::*;

include!("../../tests/support/cmd/fileio/tests_dxf.rs");

/// Where the clipping path of [`clipped_board`] starts, and how many of the members of its layer a
/// drawing cropped to the artboard holds: the one on the artboard when the clipping path is on the
/// artboard too, and none when it is right of it.
const CLIPPED_BOARDS: [(f64, usize); 2] = [(5.0, 1), (150.0, 0)];

/// A 100 × 100 pt document whose layer has an unpainted clipping path, 10 pt wide from `left`, and
/// two black rectangles, the first on the artboard and the second right of it.
fn clipped_board(left: f64) -> vectorcraft_doc::Document {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node, NodeKind};
    let mut doc = Document::new(100.0, 100.0);
    let mut rectangle = |x, fill| {
        Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 10.0, x + 10.0, 20.0)),
            Appearance::basic(fill, Paint::None, 0.0),
        )
    };
    let mut clip = rectangle(left, Paint::None);
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let inside = rectangle(10.0, Paint::solid(Color::BLACK));
    let outside = rectangle(170.0, Paint::solid(Color::BLACK));
    let NodeKind::Layer { clip: clipping, children, .. } = &mut Arc::make_mut(&mut doc.layers[0]).kind else { panic!("expected a layer") };
    *clipping = true;
    *children = vec![Arc::new(clip), Arc::new(inside), Arc::new(outside)];
    doc
}

#[test]
fn cropped_cad_export_writes_a_clipping_layer_s_members_only_with_its_path_on_the_artboard() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    let p = json!({"version": "2000", "includeHatches": false});
    for (left, members) in CLIPPED_BOARDS {
        let doc = clipped_board(left);
        let expected = vec!["LWPOLYLINE"; members];
        for trim in [false, true] {
            let files = with_trim_inner_lobes(trim, || dxf::encode(&doc, &p, Some(true), false)).unwrap().files;
            let bytes = &files[0].1;
            assert_eq!(entities(std::str::from_utf8(bytes).unwrap()), expected, "DXF, path from {left}, trimming {trim}");

            #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
            {
                vectorcraft_cad::dwg::allow_in_process();
                let files = with_trim_inner_lobes(trim, || dxf::encode(&doc, &p, Some(true), true)).unwrap().files;
                let (decoded, _) = craft_dwg::decode(&files[0].1, craft_dwg::Limits::DEFAULT).unwrap();
                assert_eq!(entities(std::str::from_utf8(&decoded).unwrap()), expected, "DWG, path from {left}, trimming {trim}");
            }
        }
    }
}

#[test]
fn cropped_wmf_writes_a_clipping_layer_s_members_only_with_its_path_on_the_artboard() {
    check_metafile_members(vectorcraft_metafile::Kind::Wmf);
}

#[test]
fn cropped_pict_writes_a_clipping_layer_s_members_only_with_its_path_on_the_artboard() {
    check_metafile_members(vectorcraft_metafile::Kind::Pict);
}

fn check_metafile_members(kind: vectorcraft_metafile::Kind) {
    use vectorcraft_metafile::Kind;
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    for (left, members) in CLIPPED_BOARDS {
        let doc = clipped_board(left);
        for trim in [false, true] {
            let files = with_trim_inner_lobes(trim, || super::metafile::encode(&doc, &json!({}), Some(true), kind)).unwrap().files;
            let bytes = &files[0].1;
            // A picture without art opens as an empty document.
            let imported = if kind == Kind::Pict {
                vectorcraft_metafile::import_pict(bytes).unwrap().document
            } else {
                vectorcraft_metafile::import(bytes).unwrap().document
            };
            let mut paths = 0;
            imported.walk(|n| paths += usize::from(n.path_data().is_some()));
            assert_eq!(paths, members, "{kind:?}, path from {left}, trimming {trim}");
        }
    }
}

/// `binary` writes every drawing as a binary DXF that opens again, through both commands and to a
/// file; ASCII by default, and with CNC / CAM.
#[test]
fn binary_writes_a_binary_dxf_that_opens_again() {
    let is_binary = |bytes: &[u8]| bytes.starts_with(vectorcraft_cad::import::BINARY_SENTINEL);
    let mut s = two_boards();
    for p in [json!({}), json!({"binary": false}), json!({"dxfPreset": "cnc"})] {
        assert!(!is_binary(&b64(&s.execute("document.exportDxf", &p).unwrap())), "{p}");
    }
    let r = s.execute("document.export", &json!({"format": "dxf", "useArtboards": true, "binary": true})).unwrap();
    let files = r["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(files.iter().all(|f| is_binary(&b64(f))), "each artboard's drawing");
    let dir = std::env::temp_dir().join(format!("vc-dxf-binary-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cut.dxf").to_string_lossy().to_string();
    s.execute("document.exportDxf", &json!({"path": path, "dxfPreset": "cnc", "binary": true})).unwrap();
    assert!(is_binary(&std::fs::read(&path).unwrap()));
    let r = s.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(r["format"], "dxf");
    let mut paths = 0;
    s.doc().unwrap().doc.walk(|n| paths += usize::from(n.children().is_none()));
    assert_eq!(paths, 2, "the outlines of both rectangles");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn bad_dxf_options_are_refused() {
    let mut s = two_boards();
    for p in [
        json!({"version": "2019"}),
        json!({"colors": 12}),
        json!({"scale": 0}),
        json!({"scale": -2}),
        json!({"unit": "furlong"}),
        json!({"rasterFormat": "gif"}),
        json!({"preserve": "both"}),
        json!({"alterPaths": "yes"}),
        json!({"includeImages": "no"}),
        json!({"includeHatches": 0}),
        json!({"groupBlocks": "yes"}),
        json!({"binary": "yes"}),
    ] {
        let e = s.execute("document.exportDxf", &p).unwrap_err().to_string();
        assert!(e.contains("DXF"), "{p}: {e}");
    }
    // Export for Screens writes images, SVG and PDF only.
    assert!(s.execute("document.exportForScreens", &json!({"formats": [{"format": "dxf"}]})).is_err());
}

#[test]
fn formats_list_dxf_and_what_can_not_be_written() {
    let mut s = Session::new();
    let r = s.execute("document.formats", &json!({})).unwrap();
    let dxf = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "dxf").unwrap().clone();
    // Read too since DXF import (tests_dxfimport).
    assert_eq!((dxf["read"].as_bool(), dxf["write"].as_bool()), (Some(true), Some(true)));
    for o in [
        "version",
        "unit",
        "scale",
        "scaleLineweights",
        "colors",
        "rasterFormat",
        "includeImages",
        "includeHatches",
        "preserve",
        "alterPaths",
        "outlineText",
        "groupBlocks",
        "binary",
        "selectedOnly",
        "useArtboards",
    ] {
        assert!(dxf["options"].get(o).is_some(), "{o}");
    }
    assert!(r["writable"].as_array().unwrap().contains(&json!("dxf")));
    let unsupported: Vec<&str> = r["unsupported"].as_array().unwrap().iter().map(|u| u["id"].as_str().unwrap()).collect();
    assert_eq!(unsupported, ["pmd"]);
}
