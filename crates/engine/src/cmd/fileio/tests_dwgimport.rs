//! DWG through the commands: `document.open`, `document.dxfInfo` and File → Place read a DWG
//! drawing as the DXF it converts to, with the DXF options; `document.export` writes the DXF
//! writer's drawing as a DWG of version 2000 or later. craft-dwg reads and writes DWG everywhere but
//! wasm32 and FreeBSD on aarch64.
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
    assert_eq!(std::fs::read(&path).unwrap(), dwg, "the drawing is unchanged");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The bytes of the one file `document.export` handed back.
fn exported(r: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
}

#[test]
fn document_export_writes_a_dwg_that_opens_as_the_drawing_its_dxf_holds() {
    vectorcraft_cad::dwg::allow_in_process();
    let mut s = Session::new();
    open(&mut s, "plan.dxf", &plan(), json!({})).unwrap();
    let dxf = exported(&s.execute("document.export", &json!({"format": "dxf", "version": "2000"})).unwrap());
    let r = s.execute("document.export", &json!({"format": "dwg", "version": "2000"})).unwrap();
    let dwg = exported(&r);
    assert_eq!(craft_dwg::version(&dwg).as_deref(), Some("AC1015"));
    assert!(r["warnings"].as_array().is_none_or(|w| w.iter().all(|w| !w.as_str().unwrap_or("").starts_with("DWG:"))), "{r}");
    open(&mut s, "again.dxf", &dxf, json!({})).unwrap();
    let (want_layers, want_leaves) = (layer_names(&s), leaves(&s).len());
    open(&mut s, "again.dwg", &dwg, json!({})).unwrap();
    assert_eq!(layer_names(&s), want_layers);
    assert_eq!(leaves(&s).len(), want_leaves);
    // The default version is 2018, and `.dwg` in the path picks the format.
    let dir = std::env::temp_dir().join(format!("vc-dwg-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("out.dwg");
    let r = s.execute("document.export", &json!({"path": path.to_string_lossy()})).unwrap();
    assert_eq!(r["format"], "dwg");
    assert_eq!(craft_dwg::version(&std::fs::read(&path).unwrap()).as_deref(), Some("AC1032"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_dwg_version_before_2000_is_refused_and_nothing_is_written() {
    vectorcraft_cad::dwg::allow_in_process();
    let mut s = Session::new();
    open(&mut s, "plan.dxf", &plan(), json!({})).unwrap();
    let dir = std::env::temp_dir().join(format!("vc-dwg-r14-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.dwg");
    for version in ["R12", "R13", "R14"] {
        let e = s.execute("document.export", &json!({"path": path.to_string_lossy(), "version": version})).unwrap_err().to_string();
        assert!(e.contains(&format!("DWG version `{version}`")) && e.contains("2000") && e.contains("2018"), "{e}");
    }
    assert!(!path.exists());
    // The same versions are DXF versions.
    let r = s.execute("document.export", &json!({"format": "dxf", "version": "R14"})).unwrap();
    assert!(String::from_utf8_lossy(&exported(&r)).contains("AC1014"));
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
fn dwg_is_read_and_written_and_detected_by_content() {
    let f = format("dwg").unwrap();
    assert!(f.read && f.write);
    let version = f.options.iter().find(|o| o.name == "version").unwrap();
    assert!(!version.description.contains("R14") && version.description.contains("2000"), "{}", version.description);
    assert!(OPEN_EXTS.contains(&"dwg") && PLACE_EXTS.contains(&"dwg") && UNASSOCIATED_EXTS.contains(&"dwg"));
    assert_eq!(detect("drawing.bin", &plan_dwg()).map(|f| f.id), Some("dwg"), "the content tells");
    let mut s = Session::new();
    let r = s.execute("document.formats", &json!({})).unwrap();
    assert!(r["readable"].as_array().unwrap().contains(&json!("dwg")));
    assert!(r["writable"].as_array().unwrap().contains(&json!("dwg")));
    assert!(r["unsupported"].as_array().unwrap().iter().all(|u| u["id"] != "dwg"));
}
