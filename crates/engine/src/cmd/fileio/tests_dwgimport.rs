//! DWG through the commands: `document.open`, `document.dxfInfo` and File → Place read a DWG
//! drawing as the DXF it converts to, with the DXF options; DWG is in the format table as read
//! only, and exporting one says to write DXF. craft-dwg reads and writes DWG everywhere but wasm32
//! and FreeBSD on aarch64.
#![cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]

use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind};

use super::tests_dxfimport::plan;
use super::*;

fn b64(bytes: &[u8]) -> String {
    vectorcraft_format::base64_encode(bytes)
}

/// The DXF test drawing as a DWG 2004 file, written by craft-dwg.
fn plan_dwg() -> Vec<u8> {
    vectorcraft_cad::dwg::allow_in_process();
    craft_dwg::dxf_to_dwg_as(&plan(), "AC1018").unwrap()
}

fn open(s: &mut Session, name: &str, bytes: &[u8], extra: Value) -> crate::Result<Value> {
    let mut p = json!({"name": name, "dataBase64": b64(bytes)});
    if let (Some(p), Value::Object(e)) = (p.as_object_mut(), extra) {
        p.extend(e);
    }
    s.execute("document.open", &p)
}

fn layer_names(s: &Session) -> Vec<String> {
    s.doc().unwrap().doc.layers.iter().filter_map(|l| l.name.clone()).collect()
}

fn leaves(s: &Session) -> Vec<Node> {
    let mut out = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if n.children().is_none() {
            out.push(n.clone());
        }
    });
    out
}

#[test]
fn document_open_reads_a_dwg_drawing_as_its_dxf() {
    let mut s = Session::new();
    open(&mut s, "plan.dxf", &plan(), json!({})).unwrap();
    let (want_layers, want_board, want_leaves) = (layer_names(&s), s.doc().unwrap().doc.artboards[0].rect, leaves(&s).len());
    let r = open(&mut s, "plan.dwg", &plan_dwg(), json!({})).unwrap();
    assert_eq!((r["format"].as_str(), r["title"].as_str()), (Some("dwg"), Some("plan.dwg")));
    assert_eq!(layer_names(&s), want_layers);
    let st = s.doc().unwrap();
    let board = st.doc.artboards[0].rect;
    assert!((board.width() - want_board.width()).abs() < 1e-6 && (board.height() - want_board.height()).abs() < 1e-6, "{board:?}");
    assert_eq!(st.doc.units, vectorcraft_doc::Unit::Millimeters);
    assert_eq!(leaves(&s).len(), want_leaves);
    assert_eq!(leaves(&s).iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count(), 2, "the block's two inserts");
    // The DXF options apply.
    open(&mut s, "plan.dwg", &plan_dwg(), json!({"dxf": {"fit": true, "mergeLayers": true}})).unwrap();
    assert_eq!(layer_names(&s), ["Layer 1"]);
    assert!(open(&mut s, "plan.dwg", &plan_dwg(), json!({"dxf": {"layout": "Sheet 9"}})).is_err());
}

/// A DWG drawing copied in a file manager pastes the objects its DXF pastes; a DXF given as DWG is
/// refused.
#[test]
fn a_copied_dwg_drawing_pastes_as_its_dxf_does() {
    use crate::cmd::clipboard::{DWG, PASTE_ORDER, file_flavour};
    let dwg = plan_dwg();
    assert_eq!(file_flavour("plan.dwg", &dwg, &PASTE_ORDER), Some(DWG));
    let pasted = |data: &[u8], format: &str| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        s.execute("clipboard.importCad", &json!({"dataBase64": b64(data), "format": format})).unwrap();
        s.execute("edit.paste", &json!({"center": [300, 200]})).unwrap();
        leaves(&s).iter().map(|n| n.geometric_bounds()).collect::<Vec<_>>()
    };
    let (from_dwg, from_dxf) = (pasted(&dwg, "dwg"), pasted(&plan(), "dxf"));
    assert!(!from_dwg.is_empty());
    assert_eq!(from_dwg.len(), from_dxf.len());
    for (a, b) in from_dwg.iter().zip(&from_dxf) {
        let close = match (a, b) {
            (Some(a), Some(b)) => [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-3),
            (a, b) => a.is_none() && b.is_none(),
        };
        assert!(close, "{a:?} {b:?}");
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    assert!(s.execute("clipboard.importCad", &json!({"dataBase64": b64(&plan()), "format": "dwg"})).is_err());
}

#[test]
fn a_dwg_opened_is_never_written_back_as_dwg() {
    let dir = std::env::temp_dir().join(format!("vc-dwg-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("plan.dwg");
    let dwg = plan_dwg();
    std::fs::write(&path, &dwg).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path.to_string_lossy()})).unwrap();
    let e = s.execute("document.save", &json!({"path": path.to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains("not DWG"), "{e}");
    let e = s.execute("document.export", &json!({"format": "dwg"})).unwrap_err().to_string();
    assert!(e.contains("export DXF instead"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), dwg, "the drawing is unchanged");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dxf_info_and_place_read_a_dwg() {
    let mut s = Session::new();
    let dxf = s.execute("document.dxfInfo", &json!({"dataBase64": b64(&plan())})).unwrap();
    let dwg = s.execute("document.dxfInfo", &json!({"dataBase64": b64(&plan_dwg())})).unwrap();
    for k in ["units", "layouts", "unit", "scale"] {
        assert_eq!(dwg[k], dxf[k], "{k}");
    }
    let layers: Vec<&str> = dwg["layers"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(layers.contains(&"Walls") && layers.contains(&"Notes"), "{layers:?}");
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("file.place", &json!({"name": "plan.dwg", "dataBase64": b64(&plan_dwg()), "dxf": {"fit": true}})).unwrap();
    assert_eq!(r["format"], "dwg");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
    let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert!((b.width() - 600.0).abs() < 1.0 && (b.center().y - 200.0).abs() < 0.5, "fitted to the artboard: {b:?}");
}

#[test]
fn dwg_is_read_only_and_detected_by_content() {
    let f = format("dwg").unwrap();
    assert!(f.read && !f.write);
    assert!(OPEN_EXTS.contains(&"dwg") && PLACE_EXTS.contains(&"dwg") && UNASSOCIATED_EXTS.contains(&"dwg"));
    assert_eq!(detect("drawing.bin", &plan_dwg()).map(|f| f.id), Some("dwg"), "the content tells");
    let mut s = Session::new();
    let r = s.execute("document.formats", &json!({})).unwrap();
    assert!(r["readable"].as_array().unwrap().contains(&json!("dwg")));
    assert!(!r["writable"].as_array().unwrap().contains(&json!("dwg")));
    assert!(r["unsupported"].as_array().unwrap().iter().all(|u| u["id"] != "dwg"));
}
