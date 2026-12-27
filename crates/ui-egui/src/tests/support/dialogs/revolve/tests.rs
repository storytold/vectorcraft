const SQUARE: &str = "M100 100 L200 100 L200 200 L100 200 Z";

fn app_with(d: &str) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":300,"height":300})).unwrap();
    app.run("path.create", json!({"d": d})).unwrap();
    app.run("paint.setFill", json!({"color":"#338ad6"})).unwrap();
    app
}

/// The dialog `effect.dialog` opens with `p` over `app`'s document.
fn opened(app: VectorcraftApp, p: Value) -> ThreeD {
    let mut h = ThreeD::new(app);
    // The first frames give the app its window.
    h.settle();
    reopen(&mut h, p);
    h
}

/// Opens the dialog again with `p`, as `effect.dialog` does.
fn reopen(h: &mut ThreeD, p: Value) {
    if let Err(e) = effect::open(&mut h.app(), &p) {
        panic!("the dialog did not open: {e}");
    }
    h.settle();
    assert!(h.app().three_d_dialog().is_some(), "the dialog opened");
}

/// The dialog of `effect` over a path drawn from `d`.
fn drawn(d: &str, effect: &str) -> ThreeD {
    opened(app_with(d), json!({"effect": effect, "item": null}))
}

/// An app with a one-surface symbol "Mark" and a path drawn from `d`, selected.
fn with_symbol(d: &str) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":300,"height":300})).unwrap();
    let mark = app.run("path.create", json!({"d":"M250 250L260 250L260 270L250 270Z"})).unwrap()["id"].clone();
    app.run("threeD.addGraphic", json!({"name":"Mark","ids":[mark]})).unwrap();
    app.run("path.create", json!({"d": d})).unwrap();
    app
}

fn doc(h: &ThreeD) -> std::sync::Arc<vectorcraft_doc::Document> {
    h.app().session.doc().unwrap().doc.clone()
}

/// The document as the dialog found it: the snapshot of the interaction its preview runs in, else the document.
fn source(h: &ThreeD) -> std::sync::Arc<vectorcraft_doc::Document> {
    let app = h.app();
    let state = app.session.doc().unwrap();
    state.interaction.as_ref().map_or_else(|| state.doc.clone(), |it| it.doc.clone())
}

/// The effect's stored params with the defaults filled in.
fn stored(h: &ThreeD, effect: &str) -> Value {
    let app = h.app();
    let state = app.session.doc().unwrap();
    merged_params(effect, &state.doc.node(state.selection.objects[0]).unwrap().appearance.effects[0].params)
}

fn undo(h: &ThreeD) {
    h.app().run("edit.undo", json!({})).unwrap();
}

/// The path of a star with 36 points: it has 72 corners, so its solid has two caps and 72 walls.
fn many_surfaces() -> String {
    let corners: Vec<String> = (0..72)
        .map(|i| {
            let (r, a) = (if i % 2 == 0 { 100.0 } else { 60.0 }, f64::from(i) * std::f64::consts::TAU / 72.0);
            format!("{:.3} {:.3}", 150.0 + r * a.cos(), 150.0 + r * a.sin())
        })
        .collect();
    format!("M{}Z", corners.join(" L"))
}

/// The color well named Color, with the color it shows.
fn color_well(h: &ThreeD) -> Option<String> {
    use craft::ui::contract::Role;
    let tree = h.fixture.tree();
    let well = h.fixture.by_role(Role::COLOR_WELL).into_iter().find(|t| tree.name_of(t.node) == Some("Color"));
    well.and_then(|t| tree.value_of(t.node).map(str::to_owned))
}
