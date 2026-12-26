fn command(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap()
}

pub(super) fn png() -> Vec<u8> {
    let image = image::RgbaImage::from_fn(8, 4, |x, _| image::Rgba(if x < 4 { [255, 20, 20, 255] } else { [20, 20, 255, 255] }));
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
pub(super) fn texture_zip() -> Vec<u8> {
    let mut zip = craft_zip::Writer::new();
    zip.add("Sample_BaseColor.png", &png(), craft_zip::Compression::Stored).unwrap();
    zip.finish().unwrap()
}

fn set_up() -> Session {
    let mut s = Session::new();
    command(&mut s, "file.new", json!({"width": 100, "height": 100}));
    s
}

fn import(s: &mut Session) -> String {
    #[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
    let (name, bytes) = ("Sample.zip", texture_zip());
    #[cfg(all(target_arch = "wasm32", not(feature = "material-archives")))]
    let (name, bytes) = ("Sample.png", png());
    command(s, "material.import", json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)}))["name"]
        .as_str()
        .unwrap()
        .to_string()
}
