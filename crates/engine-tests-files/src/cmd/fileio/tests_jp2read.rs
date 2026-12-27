//! JPEG 2000 Open, Place, pixel and resolution regressions using original synthetic fixtures.

use super::*;
use serde_json::json;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_jp2read.rs");
include!("../../../../engine/src/tests/support/cmd/fileio/tests_jp2read_public.rs");

const PPI300: &[u8] = include_bytes!("../../../../engine/tests/fixtures/jpeg2000/checker-300ppi.jp2");

#[test]
fn resolution_boxes_prefer_display_then_last_valid_axis_and_72_fallback() {
    let check = |children: &[Vec<u8>], want: (f64, f64)| {
        let file = with_resolution(children);
        let got = ppi::resolution(&file).unwrap();
        assert!((got.0 - want.0).abs() < 0.01 && (got.1 - want.1).abs() < 0.01, "{got:?} != {want:?}");
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "a.jp2", "dataBase64": vectorcraft_format::base64_encode(&file)})).unwrap();
        let size = s.doc().unwrap().doc.artboards[0].rect.size();
        assert!((size.width - 144.0 / want.0).abs() < 0.01 && (size.height - 144.0 / want.1).abs() < 0.01);
    };
    check(&[], (72.0, 72.0));
    check(&[res(b"resc", 30000, 30000)], (300.0, 300.0));
    check(&[res(b"resd", 15000, 15000)], (150.0, 150.0));
    check(&[res(b"resc", 30000, 30000), res(b"resd", 15000, 15000)], (150.0, 150.0));
    check(&[res(b"resd", 15000, 15000), res(b"resc", 30000, 30000)], (150.0, 150.0));
    check(&[res(b"resd", 30000, 15000), res(b"resc", 7500, 7500)], (150.0, 300.0));
    check(&[res(b"resd", 0, 15000), res(b"resc", 30000, 30000)], (150.0, 300.0));
    check(&[res(b"resc", 30000, 30000), res(b"resd", 0, 15000)], (150.0, 300.0));
    check(&[res(b"resc", 30000, 15000)], (150.0, 300.0));
    assert_eq!(ppi::resolution(RAW), Some((72.0, 72.0)));
    assert!((ppi::resolution(PPI300).unwrap().0 - 300.0).abs() < 0.01);
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "a.jp2", "dataBase64": vectorcraft_format::base64_encode(PPI300)})).unwrap();
    let size = s.doc().unwrap().doc.artboards[0].rect.size();
    assert!((size.width - 0.48).abs() < 0.001 && (size.height - 0.48).abs() < 0.001);
    let blob = s.doc().unwrap().doc.images.values().next().unwrap();
    let stored = ppi::resolution(&blob.bytes).unwrap();
    assert!((stored.0 - 300.0).abs() < 0.01 && (stored.1 - 300.0).abs() < 0.01);
}
