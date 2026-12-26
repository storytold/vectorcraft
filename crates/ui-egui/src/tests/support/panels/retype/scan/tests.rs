/// `text` at `x`, `y`, 30 points, outlined: the outlines' group.
fn outlined(app: &mut VectorcraftApp, x: f64, y: f64, text: &str, font: &str) -> Value {
    let p = json!({"x": x, "y": y, "text": text, "size": 30, "font": font, "style": "Regular"});
    let id = app.run("text.create", p).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    app.run("type.createOutlines", json!({})).unwrap()["ids"][0].clone()
}

/// Selects, in `app`, "Ranking" and, apart from it, "Find" in Source Sans 3 and "Wxy" in Source Serif 4, outlined, with
/// the Selection tool.
fn select_words(app: &mut VectorcraftApp) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let words = [(40.0, 100.0, "Ranking", "Source Sans 3"), (400.0, 300.0, "Find", "Source Sans 3"), (40.0, 200.0, "Wxy", "Source Serif 4")];
    let ids = words.map(|(x, y, text, font)| outlined(app, x, y, text, font));
    app.run("select.set", json!({ "ids": ids })).unwrap();
    app.select_tool("selection");
}

/// An app with those words, once Find Matching Fonts has searched them.
fn found() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    select_words(&mut app);
    find(&mut app);
    app
}

/// A search that compares the loaded fonts only.
fn find(app: &mut VectorcraftApp) -> Value {
    app.run("retype.find", json!({"installed": false})).unwrap()
}

fn state(app: &mut VectorcraftApp) -> Value {
    app.run("retype.scan", json!({})).unwrap()
}

fn list(app: &mut VectorcraftApp) -> Value {
    app.run("retype.list", json!({})).unwrap()
}

/// The middle of border `area` of group `group`.
fn middle(state: &Value, group: usize, area: usize) -> [f64; 2] {
    let side = |i: usize| state["groups"][group]["areas"][area][i].as_f64().unwrap();
    [(side(0) + side(2)) / 2.0, (side(1) + side(3)) / 2.0]
}

/// How many shapes the first font listed matches, once `family` is found among the listed fonts and those after them.
fn first_matched(app: &VectorcraftApp, family: &str) -> u64 {
    // Other tests load renamed copies of the bundled fonts, which tie with their originals.
    let v = &app.ui.retype;
    assert!(v.fonts.iter().chain(&v.rest).any(|f| f.family == family && f.matched == v.fonts[0].matched), "{family}: {:?} {:?}", v.fonts, v.rest);
    v.fonts[0].matched
}
