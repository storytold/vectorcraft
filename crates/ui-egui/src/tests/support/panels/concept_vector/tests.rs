/// A PNG of `w` × `h` pixels: black on the left half, a red square on the right, white elsewhere.
fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba(if x < w / 2 {
            [0, 0, 0, 255]
        } else if (w * 5 / 8..w * 7 / 8).contains(&x) && (h / 4..h * 3 / 4).contains(&y) {
            [220, 30, 30, 255]
        } else {
            [255; 4]
        })
    });
    let mut out = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

/// An app with a 400 × 300 document and one embedded image of 40 × 30 pixels, selected.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let data = vectorcraft_format::base64_encode(&png(40, 30));
    app.run("file.place", json!({"name": "art.png", "dataBase64": data, "link": false, "at": [60, 60]})).unwrap();
    app
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn root_count(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, |c| c.len())).sum()
}
