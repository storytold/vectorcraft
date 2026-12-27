fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64, color: Value) -> NodeId {
    let id = NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": color})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
    id
}

/// The process color the active color settings give `c` in CMYK (the default intent).
fn to_cmyk(c: Color) -> Color {
    let cms = cms::active();
    cms.convert(&c, cms::Model::Cmyk, cms.settings().intent)
}

/// Brush art uses a linked tint, while the stroke overrides the library's Hue Shift key.
fn tint_key_document() -> (Session, NodeId, Color) {
    let mut s = session();
    let base = Color::rgb(0.2, 0.4, 0.6);
    s.execute("swatch.new", &json!({"name": "Brush Ink", "color": base, "global": true})).unwrap();
    let art = rect(&mut s, 0.0, 0.0, 20.0, 5.0, json!(base));
    s.execute("paint.setFill", &json!({"ids": [art.0], "swatch": "Brush Ink", "tint": 50})).unwrap();
    s.execute("brush.new", &json!({"type": "art", "name": "Tint Bar", "ids": [art.0]})).unwrap();
    let stroke = rect(&mut s, 30.0, 0.0, 20.0, 10.0, json!("#000000"));
    s.execute("select.set", &json!({"ids": [stroke.0]})).unwrap();
    s.execute("brush.apply", &json!({"name": "Tint Bar"})).unwrap();
    s.execute("brush.objectOptions", &json!({"params": {"colorization": {"method": "hueShift", "key": base.tinted(0.5)}}})).unwrap();
    (s, stroke, base)
}

/// The error `cmd` gives for `params`: it must name `msg`.
fn refused(s: &mut Session, cmd: &str, params: Value, msg: &str) {
    let e = match s.execute(cmd, &params) {
        Ok(r) => panic!("{cmd} {params} gave {r}"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains(msg), "{cmd} {params}: {e}");
}
