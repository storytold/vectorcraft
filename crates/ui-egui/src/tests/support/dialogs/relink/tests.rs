fn png(rgb: [u8; 3]) -> Vec<u8> {
    let [r, g, b] = rgb;
    let img = craft_image_codecs::Image::from_raw(
        40,
        30,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        [r, g, b, 255].repeat(40 * 30),
    )
    .unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// A fresh folder with the PNG files `names` → (app with a document, folder).
fn setup(name: &str, names: &[&str]) -> (VectorcraftApp, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("vectorcraft-relink-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("new")).unwrap();
    for n in names {
        std::fs::write(dir.join(n), png([200, 0, 0])).unwrap();
    }
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    (app, dir)
}

fn place(app: &mut VectorcraftApp, path: &std::path::Path) -> u64 {
    app.run("file.place", json!({"path": path.to_string_lossy()})).unwrap()["ids"][0].as_u64().unwrap()
}
