/// The nodes of the top-level menu `title`.
fn menu_nodes(title: &str) -> Vec<Node> {
    menu_tree().into_iter().find(|(name, _)| *name == title).map(|(_, children)| children).unwrap_or_default()
}

/// The children of the submenu `label` among `nodes`.
fn submenu_nodes<'a>(nodes: &'a [Node], label: &str) -> Option<&'a [Node]> {
    nodes.iter().find_map(|n| match n {
        Node::Submenu { label: l, children, .. } if l == label => Some(children.as_slice()),
        _ => None,
    })
}

/// `(label, command id, params)` of the command items directly among `nodes`.
fn command_rows(nodes: &[Node]) -> Vec<(&str, &str, &Value)> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::Item(it) => Some((it.label.as_str(), it.command.id.as_str(), &it.command.params)),
            _ => None,
        })
        .collect()
}

/// One frame of the whole app on `ctx`, with `events` as the host's input.
fn app_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let raw =
        egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0))), ..Default::default() };
    crate::testing::app_frame(app, ctx, raw);
}

/// An app with a new document whose installed fonts are cataloged, after the frames that build its first menus and the
/// window's keymap. Each test that uses it runs in a process of its own ([`crate::testing::in_own_process`]): the menus'
/// key holds the installed plug-ins' revision and the fonts' generation, which are the whole process's, so a plug-in
/// that another test installs, or a font it adds, rebuilds this app's menus.
fn settled_app() -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    // The scan of the installed fonts, which the app starts, changes the fonts' generation when it ends: wait for it.
    vectorcraft_text::FontDb::global().family_list();
    app.run("file.new", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_frame(&mut app, &ctx, vec![]);
    }
    (app, ctx)
}

fn app_with_a_rectangle() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app
}

/// The type object `id` of the active document.
fn case_text(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not type"),
    }
}

/// A story of `w00x w01x …` threaded through three frames, laid out in the fallback font because
/// `family` is not available yet. → (the app with the Type tool chosen, the frames, the story)
fn story_before_its_font(family: &str) -> (VectorcraftApp, [u64; 3], String) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let story: String = (0..80).map(|i| format!("w{i:02}x ")).collect();
    let area = json!({"x": 10, "y": 10, "text": story, "font": family, "size": 12, "area": {"width": 150, "height": 60}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let mut add = |from: u64, rect: Value| app.run("text.thread.add", json!({"from": from, "rect": rect})).unwrap()["id"].as_u64().unwrap();
    let b = add(a, json!([300, 10, 150, 60]));
    let c = add(b, json!([300, 200, 150, 380]));
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    (app, [a, b, c], story)
}

/// Make `family`, whose glyphs are wider than the fallback font's, available from another session:
/// the documents of the app wait to be laid out in it.
fn add_font_elsewhere(family: &str) {
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let font = vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "Version 1.000", &postscript));
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font.expect("the test font builds")), 1);
    vectorcraft_engine::Session::new().execute("text.rescanFonts", &json!({})).unwrap();
}

/// The text of `frames` joined in thread order.
fn joined(app: &VectorcraftApp, frames: &[u64]) -> String {
    frames.iter().map(|f| case_text(app, *f).plain_text()).collect()
}

/// The words of frame `id`, each with the byte it starts at.
fn words_of(app: &VectorcraftApp, id: u64) -> Vec<(usize, String)> {
    let text = case_text(app, id).plain_text();
    text.split_whitespace().map(|w| (text.find(w).unwrap(), w.to_owned())).collect()
}

/// The positions of the separators among `nodes`.
fn separators(nodes: &[Node]) -> Vec<usize> {
    nodes.iter().enumerate().filter(|(_, n)| matches!(n, Node::Separator)).map(|(i, _)| i).collect()
}
