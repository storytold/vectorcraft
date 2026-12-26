fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

/// The chunk types of RIFF WebP file `file`, in order.
fn webp_chunks(file: &[u8]) -> Vec<[u8; 4]> {
    assert_eq!((&file[..4], &file[8..12]), (&b"RIFF"[..], &b"WEBP"[..]));
    let mut chunks = Vec::new();
    let mut at = 12;
    while at + 8 <= file.len() {
        let len = u32::from_le_bytes([file[at + 4], file[at + 5], file[at + 6], file[at + 7]]) as usize;
        chunks.push([file[at], file[at + 1], file[at + 2], file[at + 3]]);
        at += 8 + len + len % 2;
    }
    chunks
}

/// The size and straight RGBA pixels of image file `file`.
fn rgba(file: &[u8]) -> (u32, u32, Vec<u8>) {
    let img = craft_image_codecs::decode(file).unwrap();
    let (w, h) = img.dimensions();
    (w, h, img.to_rgba8())
}

/// A 120 × 80 pt document filled with a grid of rectangles in 96 colors.
fn varied_art() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 120, "height": 80})).unwrap();
    for row in 0..8 {
        for col in 0..12 {
            s.execute("shape.rectangle", &json!({"x": col * 10, "y": row * 10, "width": 10, "height": 10})).unwrap();
            let color = format!("#{:02x}{:02x}{:02x}", col * 21, row * 32, (col * 7 + row * 23) % 256);
            s.execute("paint.setFill", &json!({"color": color})).unwrap();
        }
    }
    s
}
