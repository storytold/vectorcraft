fn session(width: f64, height: f64, artboards: usize) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": width, "height": height, "artboards": artboards})).unwrap();
    s
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

/// An opaque black 20 pt square covers the top-left corner of a 100 pt square of 40% black.
/// The group has a transparent Bitmap Rasterize at 2400 ppi (more than 8.4 million pixels),
/// followed by a Gaussian Blur when `blur` is set.
fn large_transparent_bitmap(blur: bool) -> Session {
    let mut s = session(100.0, 100.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let opaque = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [id], "opacity": 40})).unwrap();
    s.execute("select.set", &json!({"ids": [id, opaque]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let params = json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    if blur {
        s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 0.1}})).unwrap();
    }
    s
}
