/// A fresh app with a document `width` by `height` points.
fn app_with(width: u32, height: u32) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": width, "height": height})).unwrap();
    app
}

/// A context that makes screen-reader nodes, set up as the app runs.
fn reader() -> egui::Context {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    ctx
}

/// One whole app frame in a window 1200 points wide and `height` tall; returns the screen-reader nodes.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, events: Vec<Event>, height: f32) -> Vec<Node> {
    let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, height)));
    let mut out = crate::testing::app_frame(app, ctx, egui::RawInput { time: Some(time), events, screen_rect, ..Default::default() });
    out.platform_output.accesskit_update.take().map(|update| update.nodes.into_iter().map(|(_, node)| node).collect()).unwrap_or_default()
}

/// Three frames from `t0`, enough for the dock to measure; returns the last one's nodes.
fn settled(app: &mut VectorcraftApp, ctx: &egui::Context, t0: f64, height: f32) -> Vec<Node> {
    frame(app, ctx, t0, vec![], height);
    frame(app, ctx, t0 + 0.05, vec![], height);
    frame(app, ctx, t0 + 0.1, vec![], height)
}

/// A click at `at`, then a settled frame; returns that frame's nodes.
fn click(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, at: Pos2, height: f32) -> Vec<Node> {
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(app, ctx, time, vec![Event::PointerMoved(at), button(true)], height);
    frame(app, ctx, time + 0.05, vec![button(false)], height);
    frame(app, ctx, time + 0.1, vec![], height)
}

/// Where a screen-reader node is drawn.
fn bounds(node: &Node) -> Option<egui::Rect> {
    let b = node.bounds()?;
    Some(egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
}

/// The node named `label`. The rail's Color, Gradient and None chips share their names with buttons and wells of the
/// panels right of the rail, so of several nodes the leftmost color well is taken.
fn named<'a>(nodes: &'a [Node], label: &str) -> Option<&'a Node> {
    let left = |n: &Node| bounds(n).map_or(f32::INFINITY, |r| r.left());
    let wells = nodes.iter().filter(|n| n.role() == Role::ColorWell && n.label() == Some(label));
    wells.min_by(|a, b| left(a).total_cmp(&left(b))).or_else(|| nodes.iter().find(|n| n.label() == Some(label)))
}

/// Where the node named `label` is drawn.
fn named_rect(nodes: &[Node], label: &str) -> egui::Rect {
    named(nodes, label).and_then(bounds).unwrap_or_else(|| panic!("{label} is drawn"))
}

/// The name of `tool`'s button: the rail names a tool by its label (its shortcut is in its tip).
fn button_name(tool: &ToolInfo) -> String {
    tl!(tool.label).to_string()
}

/// Where the button of `tool` is drawn, found by its name among the rail's tool buttons.
fn tool_rect(nodes: &[Node], tool: &str) -> egui::Rect {
    let name = tool_info(tool).map(button_name).unwrap_or_default();
    nodes.iter().find(|n| n.toggled().is_some() && n.label() == Some(name.as_str())).and_then(bounds).unwrap_or_else(|| panic!("{name} is drawn"))
}

/// The rects of the Tools rail's tool buttons, top to bottom then left to right.
fn cells(app: &VectorcraftApp, nodes: &[Node]) -> Vec<egui::Rect> {
    let names: Vec<String> = slots(app).iter().flat_map(|(_, tools)| tools.iter()).filter_map(|id| tool_info(id).map(button_name)).collect();
    let mut found: Vec<egui::Rect> = nodes
        .iter()
        .filter(|n| n.role() == Role::Button && n.toggled().is_some() && n.label().is_some_and(|l| names.iter().any(|name| name == l)))
        .filter_map(bounds)
        .collect();
    found.sort_by(|a, b| a.top().total_cmp(&b.top()).then(a.left().total_cmp(&b.left())));
    found
}

/// Whether a control still has a visible area after clipping.
fn shown(r: &egui::Rect) -> bool {
    r.width() > 0.0 && r.height() > 0.0
}

/// The open tool-options dialog: its id and the fields automation reads.
fn tool_dialog(app: &VectorcraftApp) -> Option<(DialogId, serde_json::Value)> {
    app.dialogs()?.with(|host| host.open_dialogs().pop()).map(|d| (d.id, d.fields.unwrap_or_default()))
}

/// The shapes a frame painted inside `button`, leaving out its own fill and edge, which span it.
fn painted_in(shapes: &[egui::Shape], button: egui::Rect) -> Vec<&egui::Shape> {
    shapes
        .iter()
        .filter(|shape| {
            let b = shape.visual_bounding_rect();
            b.is_positive() && button.expand(0.01).contains_rect(b) && !(b.width() > button.width() * 0.9 && b.height() > button.height() * 0.9)
        })
        .collect()
}

/// The square a button's glyph is painted in: the largest shape painted inside it.
fn glyph_square(shapes: &[egui::Shape], button: egui::Rect) -> egui::Rect {
    painted_in(shapes, button)
        .into_iter()
        .map(egui::Shape::visual_bounding_rect)
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .unwrap_or_else(|| panic!("a glyph is painted in {button:?}"))
}

/// Whether `glyph` is `side` points square.
fn square_of(glyph: egui::Rect, side: f32) -> bool {
    (glyph.width() - side).abs() < 0.01 && (glyph.height() - side).abs() < 0.01
}
