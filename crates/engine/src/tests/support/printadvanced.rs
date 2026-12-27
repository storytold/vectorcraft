/// A 200 × 100 CMYK document: a cyan square under a yellow one whose fill overprints, and a
/// half-transparent magenta one; their ids.
fn session() -> (Session, [u64; 3]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    let mut ids = [0; 3];
    for (i, (x, color)) in [(10, "#00ffff"), (40, "#ffff00"), (120, "#ff00ff")].into_iter().enumerate() {
        let r = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap();
        ids[i] = r["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [ids[i]], "color": color})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [ids[i]], "none": true})).unwrap();
    }
    s.execute("object.setOverprint", &json!({"ids": [ids[1]], "fill": true})).unwrap();
    s.execute("transparency.set", &json!({"ids": [ids[2]], "opacity": 50, "item": null})).unwrap();
    (s, ids)
}

fn settings(v: Value) -> PrintSettings {
    serde_json::from_value(v).unwrap()
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

/// `doc` rendered over its artboard at 2 px/pt on white.
fn pixels(doc: &Document, opts: RenderOptions) -> Vec<u8> {
    let opts = RenderOptions { background: Some([255; 4]), skip_templates: true, ..opts };
    Renderer::new().render_region_with(doc, Rect::new(0.0, 0.0, 200.0, 100.0), 2.0, &opts).pixels
}

fn text(doc: &mut Document, overprints: bool, inlines: &[&str]) -> Node {
    let style = CharStyle { size: 24.0, overprint_fill: overprints, ..Default::default() };
    let mut text = TextObject::point(Point::new(10.0, 28.0), "H", style);
    text.runs.extend(inlines.iter().map(|name| TextRun::inline(InlineArt::new(*name), CharStyle::default())));
    Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
}

fn patch(doc: &mut Document, name: &str, color: Color, rect: Rect) -> Node {
    let mut node = Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    node.name = Some(name.to_string());
    node
}

fn named<'a>(root: &'a Node, name: &str) -> Option<&'a Node> {
    let mut found = None;
    root.walk(&mut |node| {
        if node.name.as_deref() == Some(name) {
            found = Some(node);
        }
    });
    found
}

/// A clip group whose clipping path is area type with an overprinting stroke and no fill.
fn stroked_type_clip(doc: &mut Document, stroke: &Paint) -> Node {
    use vectorcraft_doc::TextKind;

    let mut mask = text(doc, false, &[]);
    let frame = Rect::new(10.0, 10.0, 180.0, 90.0);
    let NodeKind::Text(t) = &mut mask.kind else { panic!("expected text") };
    t.xf = Affine::IDENTITY;
    t.kind = TextKind::Area { frame: shapes::rectangle(frame) };
    let style = &mut t.runs[0].style;
    style.fill = Paint::None;
    style.stroke = stroke.clone();
    style.stroke_width = 4.0;
    style.overprint_stroke = true;
    let art = patch(doc, "Clipped art", Color::rgb(0.0, 1.0, 1.0), frame);
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    group.set_clips(true);
    group
}
