//! DWG import: drawings written as DXF, converted to DWG by craft-dwg's writer, come in as the DXF
//! does; damaged files are errors. craft-dwg reads and writes DWG everywhere but wasm32 and FreeBSD
//! on aarch64.
#![cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]

use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, Unit};
use vectorcraft_geom::{Rect, shapes};

use super::*;
use crate::{DxfOptions, DxfVersion};

/// A drawing in millimetres on a layer named `Walls`: a red rectangle and a blue ellipse.
fn dxf() -> Vec<u8> {
    let mut d = Document::new(200.0, 100.0);
    let layer = d.add_layer(Some("Walls"));
    let stroke = |c| Appearance::basic(Paint::None, Paint::solid(c), 1.0);
    let rect = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0)), stroke(Color::rgb(1.0, 0.0, 0.0)));
    let oval = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(120.0, 20.0, 180.0, 80.0)), stroke(Color::rgb(0.0, 0.0, 1.0)));
    for n in [rect, oval] {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let o = DxfOptions { version: DxfVersion::R2000, region: d.artboards[0].rect, unit: Unit::Millimeters, ..DxfOptions::default() };
    crate::export(&d, &o).unwrap().bytes
}

fn dwg() -> Vec<u8> {
    crate::dwg::allow_in_process();
    craft_dwg::dxf_to_dwg_as(&dxf(), "AC1018").unwrap()
}

/// A layer's name, and each of its objects' bounds (to 0.01 pt) and stroke color.
type LayerArt = (Option<String>, Vec<([i64; 4], Option<[u8; 4]>)>);

/// Each layer holding art.
fn art(doc: &Document) -> Vec<LayerArt> {
    let r = |v: f64| (v * 100.0).round() as i64;
    doc.layers
        .iter()
        .filter_map(|layer| {
            let objects: Vec<_> = layer
                .children()?
                .iter()
                .map(|n| {
                    let b = n.geometric_bounds().unwrap();
                    let stroke = match n.appearance.stroke().map(|s| &s.paint) {
                        Some(Paint::Solid { color, .. }) => Some(color.to_rgba8(1.0)),
                        _ => None,
                    };
                    ([r(b.x0), r(b.y0), r(b.x1), r(b.y1)], stroke)
                })
                .collect();
            (!objects.is_empty()).then(|| (layer.name.clone(), objects))
        })
        .collect()
}

#[test]
fn a_dwg_drawing_comes_in_as_its_dxf_does() {
    let (dxf, dwg) = (dxf(), dwg());
    assert!(crate::is_dwg(&dwg) && !crate::is_dwg(&dxf));
    let o = ImportOptions { unit: Some(Unit::Millimeters), scale: Some(1.0), ..ImportOptions::default() };
    let want = art(&import(&dxf, &o).unwrap().document);
    assert_eq!(want.len(), 1, "{want:?}");
    assert_eq!(want[0].0.as_deref(), Some("Walls"));
    assert_eq!(want[0].1.len(), 2, "{want:?}");
    assert_eq!(art(&import(&dwg, &o).unwrap().document), want);
    let i = info(&dwg).unwrap();
    assert_eq!((i.units.as_str(), i.unit, i.layouts.first().map(String::as_str)), ("Millimeters", Unit::Millimeters, Some("Model")));
    assert!(i.layers.iter().any(|l| l == "Walls"), "{i:?}");
}

#[test]
fn a_damaged_dwg_is_an_error_that_names_dwg() {
    let mut cut = dwg();
    cut.truncate(cut.len() / 3);
    let e = import(&cut, &ImportOptions::default()).unwrap_err();
    assert!(e.contains("DWG"), "{e}");
    assert!(info(&cut).is_err());
    // A drawing of a version the DWG reader skips is refused by its version, without reading it.
    for (old, name) in [
        (&b"AC1.50\x00\x00\x00\x00"[..], "DWG R2.05 (AC1.50)"),
        (b"MC0.0\x00\x00\x00\x00", "DWG R1.0 (MC0.0)"),
        (b"AC1004\x00\x00\x00\x00", "DWG R9 (AC1004)"),
    ] {
        let e = import(old, &ImportOptions::default()).unwrap_err();
        assert!(e.starts_with(&format!("this drawing is {name},")) && e.contains("DXF"), "{e}");
        assert_eq!(info(old).unwrap_err(), e);
    }
    assert_eq!(import(b"AC1018", &ImportOptions::default()).unwrap_err(), "DWG: the file is cut short");
}

#[test]
fn a_dwg_drawing_with_an_ad_version_code_comes_in_as_its_ac_one_does() {
    let o = ImportOptions { unit: Some(Unit::Millimeters), scale: Some(1.0), ..ImportOptions::default() };
    let ac = dwg();
    let mut ad = ac.clone();
    ad[1] = b'D';
    assert_eq!(art(&import(&ad, &o).unwrap().document), art(&import(&ac, &o).unwrap().document));
}
