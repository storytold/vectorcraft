/// One pass of the panel in a 300 × 800 window, one second after the previous one.
fn pass(app: &mut VectorcraftApp, ctx: &egui::Context) {
    pass_then(app, ctx, |_| ());
}

/// [`pass`], then `read` at the end of the pass: what it returns. A frame may run more than one pass; the last one's
/// reading counts.
fn pass_then<T>(app: &mut VectorcraftApp, ctx: &egui::Context, read: impl Fn(&egui::Context) -> T) -> T {
    let time = ctx.input(|i| i.time) + 1.0;
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 800.0));
    let mut got = None;
    let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), ..Default::default() }, |ui| {
        show(app, ui);
        got = Some(read(ui.ctx()));
    });
    out.textures_delta.clear();
    got.expect("the pass ran")
}

/// The active document's pending reveal request.
fn reveal_of(app: &VectorcraftApp) -> Option<LayersReveal> {
    app.session.active().and_then(|st| st.layers_reveal)
}

/// The panel options of the app.
fn options(app: &mut VectorcraftApp) -> &mut PanelOptions {
    &mut app.ui.layers_panel
}

fn is_open(app: &VectorcraftApp, id: NodeId) -> bool {
    app.session.active().is_some_and(|st| st.layers_open.contains(id))
}

fn parent(app: &VectorcraftApp, id: NodeId) -> Option<NodeId> {
    app.session.active().and_then(|st| st.doc.parent_of(id))
}

/// A layer of `n` groups of one path each, with only the layer open, as a document opens → (app, layer, the paths in
/// stacking order, so the first is in the bottom row). The path in group `i` is named `Path {i}`.
fn groups_of_one(n: usize) -> (VectorcraftApp, NodeId, Vec<NodeId>) {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::Appearance;
    let mut d = Document::new(1000.0, 1000.0);
    let mut groups = vec![];
    let mut paths = vec![];
    for i in 0..n {
        let r = Rect::new(0.0, i as f64, 1.0, i as f64 + 1.0);
        let mut path = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default());
        path.name = Some(format!("Path {i}"));
        paths.push(path.id);
        groups.push(Arc::new(Node::group(d.alloc_id(), vec![Arc::new(path)])));
    }
    *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = groups;
    let layer = d.layers[0].id;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.add_document(d, None);
    (app, layer, paths)
}
