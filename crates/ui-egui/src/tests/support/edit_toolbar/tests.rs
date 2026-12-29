/// Tall enough for the whole Basic toolbar, the whole drawer and the whole Add Tool… menu.
const SCREEN: egui::Vec2 = vec2(1000.0, 5000.0);
/// The rail's Edit Toolbar button, by its access name.
const EDIT: &str = "Edit Toolbar"; // PLAN: assumed `RailWords::edit_toolbar` in English

/// What a frame drew, by access name: (name, bounds).
type Nodes = Vec<(String, Rect)>;

fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app
}

fn slots(app: &VectorcraftApp) -> Vec<Vec<&'static str>> {
    crate::toolbar::slots(app).into_iter().map(|(_, s)| s).collect()
}

/// The slot holding `tool`.
fn slot_of(app: &VectorcraftApp, tool: &str) -> Option<usize> {
    slots(app).iter().position(|s| s.contains(&tool))
}

fn ctx() -> egui::Context {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    ctx
}

/// One whole app frame at `time`; returns the named nodes it drew.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, events: Vec<Event>) -> Nodes {
    let input = RawInput { time: Some(time), events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)), ..Default::default() };
    let out = crate::testing::app_frame(app, ctx, input);
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    nodes
        .into_iter()
        .filter_map(|(_, n)| {
            let b = n.bounds()?;
            Some((n.label()?.to_string(), Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))))
        })
        .collect()
}

/// Two frames, so a drawer or menu opened by the first has its size and is drawn.
fn settle(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) -> Nodes {
    frame(app, ctx, time, vec![]);
    frame(app, ctx, time + 0.05, vec![])
}

/// The bounds of the nodes called `name`, top first.
fn named(nodes: &Nodes, name: &str) -> Vec<Rect> {
    let mut at: Vec<Rect> = nodes.iter().filter(|(n, _)| n.trim() == name).map(|(_, r)| *r).collect();
    at.sort_by(|a, b| a.top().total_cmp(&b.top()).then(a.left().total_cmp(&b.left())));
    at
}

/// The first node called `name` that lies inside `within`.
fn inside(nodes: &Nodes, name: &str, within: Rect) -> Rect {
    named(nodes, name).into_iter().find(|r| within.contains(r.center())).unwrap_or_else(|| panic!("no `{name}` inside {within:?}"))
}

/// The open drawer: the Edit Toolbar node that holds its cells, larger than the ••• buttons of that name.
fn drawer(nodes: &Nodes) -> Rect {
    named(nodes, EDIT).into_iter().max_by(|a, b| a.area().total_cmp(&b.area())).expect("the drawer is open")
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

fn click(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, at: Pos2) -> Nodes {
    frame(app, ctx, time, vec![Event::PointerMoved(at), button(at, true)]);
    frame(app, ctx, time + 0.05, vec![button(at, false)]);
    settle(app, ctx, time + 0.1)
}

/// What a frame drew inside the toolbar called Mine, by access name: (name, bounds, dimmed).
fn on_mine(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) -> Vec<(String, Rect, bool)> {
    frame(app, ctx, time, vec![]);
    let input = RawInput { time: Some(time + 0.05), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)), ..Default::default() };
    let out = crate::testing::app_frame(app, ctx, input);
    let nodes: Vec<(String, Rect, bool)> = out
        .platform_output
        .accesskit_update
        .map(|u| u.nodes)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, n)| {
            let b = n.bounds()?;
            let rect = Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
            Some((n.label()?.to_string(), rect, n.is_disabled()))
        })
        .collect();
    let bar = nodes.iter().filter(|(n, ..)| n == "Mine").map(|(_, r, _)| *r).max_by(|a, b| a.area().total_cmp(&b.area()));
    let Some(bar) = bar else { return vec![] };
    nodes.into_iter().filter(|(n, r, _)| n != "Mine" && bar.contains(r.center())).collect()
}

/// The button inside the toolbar called Mine whose name is `name`: its bounds and whether it is dimmed.
fn mine_button(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, name: &str) -> Option<(Rect, bool)> {
    on_mine(app, ctx, time).into_iter().find(|(n, ..)| n.trim() == name).map(|(_, r, off)| (r, off))
}
