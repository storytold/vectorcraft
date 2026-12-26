//! DWG through the commands: `document.open`, `document.dxfInfo` and File → Place read a DWG
//! drawing as the DXF it converts to, with the DXF options; `document.export` writes the DXF
//! writer's drawing as a DWG of version 2000 or later. craft-dwg reads and writes DWG everywhere but
//! wasm32 and FreeBSD on aarch64.
#![cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]

use super::tests_dxfimport::plan;
use super::*;
use serde_json::{Value, json};

include!("../../tests/support/cmd/fileio/tests_dwgimport.rs");

/// `binary` is a DXF option: a DWG export writes the DWG it writes without it, and notes that the option
/// was not used.
#[test]
fn a_dwg_export_does_not_use_the_binary_dxf_option() {
    vectorcraft_cad::dwg::allow_in_process();
    assert!(!format("dwg").unwrap().options.iter().any(|o| o.name == "binary"));
    let mut s = Session::new();
    open(&mut s, "plan.dxf", &plan(), json!({})).unwrap();
    let r = s.execute("document.export", &json!({"format": "dwg", "version": "2000", "binary": true})).unwrap();
    assert_eq!(craft_dwg::version(&exported(&r)).as_deref(), Some("AC1015"));
    let warnings = r["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w == "`binary` was not used: DWG files don't read it"), "{warnings:?}");
}

/// A canceled export stops before converting any drawing to DWG.
#[test]
fn a_canceled_dwg_export_converts_no_drawing() {
    vectorcraft_cad::dwg::allow_in_process();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let token = crate::cancel::CancelToken::new();
    token.cancel();
    let r = crate::cancel::scope(&token, None, || super::dxf::encode(doc, &json!({}), Some(true), true));
    assert!(matches!(r, Err(EngineError::Cancelled)), "{:?}", r.map(|e| e.files.len()));
}
