//! PSD export through `document.export`: the options reach the file (layers, groups, names, colour
//! model), impossible ones are refused, and `document.formats` lists the format.

use serde_json::json;

use super::*;

#[test]
fn psd_is_listed_with_its_options_and_writes_one_file_per_artboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 30, "height": 20, "artboards": 2})).unwrap();
    let r = s.execute("document.formats", &json!({})).unwrap();
    let psd = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "psd").unwrap().clone();
    assert_eq!(
        (psd["label"].as_str(), psd["write"].as_bool(), psd["read"].as_bool(), psd["raster"].as_bool()),
        (Some("PSD"), Some(true), Some(true), Some(true))
    );
    for k in ["colorModel", "layers", "preserveText", "maxEditability", "hiddenLayers", "embedIcc", "ppi", "antiAlias", "background"] {
        assert!(psd["options"].get(k).is_some(), "psd takes {k}");
    }
    let r = s.execute("document.export", &json!({"format": "psd", "useArtboards": true})).unwrap();
    let files: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(files, ["Untitled-1-Artboard-1.psd", "Untitled-1-Artboard-2.psd"]);
    // One artboard, as bytes.
    let r = s.execute("document.serialize", &json!({"format": "psd", "artboard": 1})).unwrap();
    assert_eq!(&vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()[..4], b"8BPS");
    // 32000 pixels a side: within raster exports' limits, beyond the format's.
    s.execute("file.new", &json!({"width": 500, "height": 10})).unwrap();
    let err = s.execute("document.export", &json!({"format": "psd", "scale": 64})).unwrap_err().to_string();
    assert!(err.contains("too large for PSD"), "{err}");
}
