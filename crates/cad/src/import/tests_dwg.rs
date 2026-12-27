//! DWG import: drawings written as DXF, converted to DWG by craft-dwg's writer (2004 and 2018) or
//! acadrust's (R12, R13 and R14), come in as the DXF does; leaders of a 2018 drawing run along their
//! text; damaged files are errors. craft-dwg reads and writes DWG everywhere but wasm32 and FreeBSD
//! on aarch64.
#![cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]

use craft_geom::{Rect, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeKind, Unit};

use super::*;
use crate::{DxfOptions, DxfVersion};

/// A drawing in millimetres on a layer named `Walls`: a red rectangle and a blue ellipse.
fn dxf() -> Vec<u8> {
    dxf_as(DxfVersion::R2000)
}

/// [`dxf`] written as a DXF of `version`.
fn dxf_as(version: DxfVersion) -> Vec<u8> {
    let mut d = Document::new(200.0, 100.0);
    let layer = d.add_layer(Some("Walls"));
    let stroke = |c| Appearance::basic(Paint::None, Paint::solid(c), 1.0);
    let rect = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0)), stroke(Color::rgb(1.0, 0.0, 0.0)));
    let oval = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(120.0, 20.0, 180.0, 80.0)), stroke(Color::rgb(0.0, 0.0, 1.0)));
    for n in [rect, oval] {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let o = DxfOptions { version, region: d.artboards[0].rect, unit: Unit::Millimeters, ..DxfOptions::default() };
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

/// `dxf` as an R12, R13 or R14 DWG file, the version the DXF declares, written by acadrust: the
/// reader craft-dwg reads DWG with. craft-dwg's own writer starts at 2000.
fn old_dwg(dxf: &[u8]) -> Vec<u8> {
    let doc = acadrust::DxfReader::from_reader(std::io::Cursor::new(dxf.to_vec())).and_then(acadrust::DxfReader::read).unwrap();
    acadrust::DwgWriter::write_to_vec(&doc).unwrap()
}

/// `dwg`, a DWG file of `version`, imports as the art `dxf` imports as, and its info names its
/// version and layer.
fn assert_comes_in_as(dxf: &[u8], dwg: &[u8], version: DxfVersion) {
    assert!(crate::is_dwg(dwg) && !crate::is_dwg(dxf));
    assert_eq!(craft_dwg::version(dwg).as_deref(), Some(version.acadver()));
    let o = ImportOptions { unit: Some(Unit::Millimeters), scale: Some(1.0), ..ImportOptions::default() };
    let want = art(&import(dxf, &o).unwrap().document);
    assert_eq!(want.len(), 1, "{want:?}");
    // An R12 DXF writes layer names in capitals.
    assert!(want[0].0.as_deref().is_some_and(|n| n.eq_ignore_ascii_case("Walls")), "{want:?}");
    assert_eq!(want[0].1.len(), 2, "{want:?}");
    assert_eq!(art(&import(dwg, &o).unwrap().document), want, "{}", version.id());
    let i = info(dwg).unwrap();
    assert_eq!(i.version, version.id(), "{i:?}");
    assert!(i.layers.iter().any(|l| Some(l) == want[0].0.as_ref()), "{i:?}");
}

#[test]
fn a_dwg_drawing_comes_in_as_its_dxf_does() {
    let (dxf, dwg) = (dxf(), dwg());
    assert_comes_in_as(&dxf, &dwg, DxfVersion::R2004);
    let i = info(&dwg).unwrap();
    assert_eq!((i.units.as_str(), i.unit, i.layouts.first().map(String::as_str)), ("Millimeters", Unit::Millimeters, Some("Model")));
}

#[test]
fn r12_r13_and_r14_dwg_drawings_come_in_as_their_dxf_does() {
    crate::dwg::allow_in_process();
    for version in [DxfVersion::R12, DxfVersion::R13, DxfVersion::R14] {
        let dxf = dxf_as(version);
        assert_comes_in_as(&dxf, &old_dwg(&dxf), version);
    }
}

#[test]
fn a_2018_dwg_drawing_comes_in_as_its_dxf_does() {
    crate::dwg::allow_in_process();
    let dxf = dxf_as(DxfVersion::R2018);
    assert_comes_in_as(&dxf, &craft_dwg::dxf_to_dwg_as(&dxf, "AC1032").unwrap(), DxfVersion::R2018);
}

#[test]
fn a_leader_of_a_2018_dwg_runs_along_its_text() {
    use acadrust::entities::Leader;
    use acadrust::{CadDocument, EntityType, MText, Vector3};
    crate::dwg::allow_in_process();
    // Text 30 wide above the line of its leader, with a gap of 2: the format stores no width with
    // a leader from 2010 on.
    let mut d = CadDocument::new();
    let style = d.dim_styles.get_mut("Standard").unwrap();
    (style.dimscale, style.dimgap, style.dimtad) = (1.0, 2.0, 1);
    let mut text = MText::with_value("Note", Vector3::new(122.0, 30.0, 0.0)).with_height(7.0);
    text.extents_width = 30.0;
    let text = d.add_entity(EntityType::MText(Box::new(text))).unwrap();
    let mut leader = Leader::from_vertices([(0.0, 0.0), (100.0, 0.0), (120.0, 20.0)].map(|(x, y)| Vector3::new(x, y, 0.0)).to_vec());
    leader.annotation_handle = text;
    // Its dimension style's color is "by block" and the conversion stores "by layer" for that, so it
    // keeps its own.
    leader.common.color = acadrust::Color::Index(1);
    d.add_entity(EntityType::Leader(leader)).unwrap();
    let dwg = acadrust::DwgWriter::write_to_vec(&d).unwrap();
    assert_eq!(craft_dwg::version(&dwg).as_deref(), Some(DxfVersion::R2018.acadver()));
    let o = ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), center: false, ..ImportOptions::default() };
    let r = import(&dwg, &o).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("gives no width")), "{:?}", r.warnings);
    // The leader is a group with its line first.
    let line = r.document.layers.iter().filter_map(|l| l.children()).flatten().find_map(|n| match &n.kind {
        NodeKind::Group { children, .. } => children.first(),
        _ => None,
    });
    let line = line.unwrap();
    let end = line.geometric_bounds().unwrap().x1;
    assert!((end - 152.0).abs() < 1e-9, "{end}");
    let Some(Paint::Solid { color, .. }) = line.appearance.stroke().map(|s| &s.paint) else { panic!("{:?}", line.appearance) };
    assert_eq!(color.to_rgba8(1.0), [255, 0, 0, 255]);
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

/// The group-code limit of a DWG's conversion is the one its DXF is read within, and a DXF that is
/// damaged is still read up to the damage.
#[test]
fn a_converted_drawing_is_read_within_its_own_group_code_limit() {
    let converted = |dxf: &[u8], max_tags| crate::dwg::Converted { dxf: dxf.to_vec(), notes: vec!["left out".into()], max_tags };
    let whole = b"0\nSECTION\n2\nHEADER\n0\nENDSEC\n0\nEOF\n";
    let (tags, notes) = converted_tags(&converted(whole, 4)).unwrap();
    assert_eq!((tags.len(), notes), (4, vec!["left out".to_string()]));
    assert_eq!(converted_tags(&converted(whole, 3)).unwrap_err(), "the drawing is too large to open");
    let (tags, notes) = converted_tags(&converted(b"0\nSECTION\n2\nHEADER\nbad\nvalue\n", 4)).unwrap();
    assert_eq!((tags.len(), notes.len()), (2, 2), "the damage is noted too: {notes:?}");
}

#[test]
fn a_drawing_the_memory_does_not_hold_is_not_called_damaged() {
    for bytes in [&b"0\nSECTION\n"[..], reader::BINARY_SENTINEL] {
        let e = checked_tags(bytes, Err(craft_dxf::DxfError::OutOfMemory { tags: 5 })).unwrap_err();
        assert!(e.contains("not enough memory"), "{e}");
    }
}

#[test]
fn a_dwg_drawing_with_an_ad_version_code_comes_in_as_its_ac_one_does() {
    let o = ImportOptions { unit: Some(Unit::Millimeters), scale: Some(1.0), ..ImportOptions::default() };
    let ac = dwg();
    let mut ad = ac.clone();
    ad[1] = b'D';
    assert_eq!(art(&import(&ad, &o).unwrap().document), art(&import(&ac, &o).unwrap().document));
}
