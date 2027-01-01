//! Opening PSD and PSB files with their layers as layers (`document.open`'s `layers` and
//! `hiddenLayers`): names, visibility, opacity, blend modes, groups, layer masks, clipped layers
//! and blend modes VectorCraft lacks merged, 16-bit and PSB files, VectorCraft's own PSD export
//! read back, and damaged files read without a panic. Placing them with their layers as objects
//! (`file.place`'s `layers` and `hiddenLayers`), and `document.psdInfo`.

use super::*;
use serde_json::json;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_psdlayers.rs");

#[test]
fn psd_info_counts_the_layers_without_opening_the_file() {
    let mut s = Session::new();
    let info = |s: &mut Session, f: &[u8]| s.execute("document.psdInfo", &json!({"dataBase64": vectorcraft_format::base64_encode(f)}));
    let r = info(&mut s, &file(8, 8, &stack(), 8, false, false)).unwrap();
    assert_eq!(r, json!({"format": "psd", "width": 8, "height": 8, "layers": 5, "hiddenLayers": 1, "groups": 2, "slices": 0, "layerComps": []}));
    let r = info(&mut s, &file(4, 2, &[layer("x", [0, 0, 2, 2], [9, 9, 9, 255])], 16, true, true)).unwrap();
    assert_eq!((&r["format"], &r["width"], &r["height"], &r["layers"]), (&json!("psb"), &json!(4), &json!(2), &json!(1)), "{r}");
    // Layer records that can't be read count as no layers: the file opens as its merged image.
    let mut cut = file(4, 4, &[layer("x", [0, 0, 4, 4], [9, 9, 9, 255])], 8, false, false);
    let at = cut.windows(4).position(|w| w == [0, 0, 0, 18]).unwrap();
    cut[at..at + 4].copy_from_slice(&1000u32.to_be_bytes());
    assert_eq!(info(&mut s, &cut).unwrap()["layers"], json!(0));
    assert!(info(&mut s, b"not a psd").unwrap_err().to_string().contains("not a PSD file"));
}

/// A file with whole layers that ends in its merged image opens with a warning.
#[test]
fn a_layered_file_cut_in_its_merged_image_opens_with_a_warning() {
    let whole = file(4, 4, &[layer("x", [0, 0, 4, 4], [9, 9, 9, 255])], 8, false, false);
    for (bytes, warnings) in [(&whole[..], json!([])), (&whole[..whole.len() - 1], json!([psdread::MERGED_CUT_SHORT]))] {
        let mut s = Session::new();
        let r = open_bytes(&mut s, "art.psd", bytes, None).unwrap();
        assert_eq!(r["warnings"], warnings, "{r}");
        assert_eq!(s.doc().unwrap().doc.layers[0].name.as_deref(), Some("x"));
    }
}

#[test]
fn psd_info_lists_the_layer_comps() {
    let r = Session::new().execute("document.psdInfo", &json!({"dataBase64": vectorcraft_format::base64_encode(&comps_file())})).unwrap();
    assert_eq!(
        r["layerComps"],
        json!([
            {"id": 1, "name": "Hide Two", "comment": ""},
            {"id": 2, "name": "Move One", "comment": "for the poster"},
            {"id": 3, "name": "Dim One", "comment": ""},
        ])
    );
    assert!(r.get("layerCompsError").is_none());
}

#[test]
fn psd_info_reports_a_truncated_layer_comps_descriptor() {
    let mut resource = b"8BIM".to_vec();
    resource.extend(1065u16.to_be_bytes());
    resource.extend([0, 0]);
    resource.extend(4u32.to_be_bytes());
    resource.extend(16u32.to_be_bytes());
    let layers = [layer("One", [0, 0, 2, 2], [9, 9, 9, 255])];
    let f = file_in(4, 4, &layers, 8, (false, false), 3, &resource);
    let r = Session::new().execute("document.psdInfo", &json!({"dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
    assert_eq!(r["layers"], 1);
    assert_eq!(r["layerComps"], json!([]));
    assert_eq!(r["layerCompsError"], "the layer comps can't be read");
}

#[test]
fn psd_info_reports_a_malformed_layer_comps_list() {
    let layers = [layer("One", [0, 0, 2, 2], [9, 9, 9, 255])];
    for items in [
        vec![],
        vec![("list", D::Long(1))],
        vec![("list", D::List(vec![D::Long(1)]))],
        vec![("list", D::List(vec![D::Obj(vec![("Nm  ", D::Text("One"))])]))],
        vec![("list", D::List(vec![D::Obj(vec![("compID", D::Text("1"))])]))],
        // A comp that doesn't say what it records, or says it in another way than with a number.
        vec![("list", D::List(vec![D::Obj(vec![("compID", D::Long(1))])]))],
        vec![("list", D::List(vec![D::Obj(vec![("compID", D::Long(1)), ("capturedInfo", D::Text("7"))])]))],
    ] {
        let f = file_in(4, 4, &layers, 8, (false, false), 3, &comp_descriptor_resource(&items));
        let r = Session::new().execute("document.psdInfo", &json!({"dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
        assert_eq!(r["layers"], 1);
        assert_eq!(r["layerComps"], json!([]));
        assert_eq!(r["layerCompsError"], "the layer comps can't be read");
    }
}
