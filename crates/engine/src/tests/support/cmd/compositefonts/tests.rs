/// A composite font named `name`: Source Sans 3 for the base, JetBrains Mono at half size for
/// Roman, Inter for numerals.
fn font(name: &str) -> Value {
    json!({"name": name, "parts": {
        "kanji": {"font": "Source Sans 3"},
        "roman": {"font": "JetBrains Mono", "size": 50, "baseline": 10},
        "numerals": {"font": "Inter", "hScale": 80},
    }})
}

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn text(s: &Session, id: u64) -> vectorcraft_doc::TextObject {
    match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

/// The native file of a document whose composite font `name` sets Roman at full size, with type
/// "Ab12" set in it → (the file, the type's id, its width).
fn full_roman_file(name: &str) -> (Vec<u8>, u64, f64) {
    let mut s = session();
    let mut full = font(name);
    full["parts"]["roman"]["size"] = json!(100);
    s.execute("type.compositeFonts.set", &json!({"fonts": [full]})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": name})).unwrap()["id"].as_u64().unwrap();
    let width = text(&s, id).cached_bounds.unwrap().width();
    (vectorcraft_format::save_file(&s.doc().unwrap().doc), id, width)
}

/// Install a font of family `family`, which no other test uses, with Inter's glyphs.
fn install(family: &str) {
    let db = vectorcraft_text::FontDb::global();
    let postscript = family.replace(' ', "");
    // The session that made the file ([`full_roman_file`]) registered its composite font.
    db.remove_composite_font(family);
    db.add_font(vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "1.0", &postscript)).unwrap());
    assert!(db.has_installed_family(family));
}

/// The advances of the glyphs of type `t`, laid out in the fonts in use.
fn advances(t: &vectorcraft_doc::TextObject) -> Vec<f64> {
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).glyphs.iter().map(|g| g.advance).collect()
}

/// `t` with its type set in `family`.
fn set_in(t: &vectorcraft_doc::TextObject, family: &str) -> vectorcraft_doc::TextObject {
    let mut t = t.clone();
    for r in &mut t.runs {
        r.style.font_family = family.into();
    }
    t
}

/// Open the native file `bytes` in `s` → the reply of `document.open`.
fn open_bytes(s: &mut Session, bytes: &[u8]) -> Value {
    let file = crate::cmd::fileio::read_for_open("clash.vectorcraft", bytes, None, &json!({}), false, false).unwrap();
    crate::cmd::fileio::open_read(s, file).unwrap()
}
