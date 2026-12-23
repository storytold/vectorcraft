//! Landing on the end of an open path with the pointer a few points beside it: a path drawn from or
//! to the end starts or finishes exactly on it, and the end of one path moved to another's meets it.
//! Every press, move and release is a window event, at two zooms and pixel densities.

use craft_geom::{Point, Vec2};
use egui::{Pos2, vec2};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use super::*;

/// Two open paths far enough apart on screen that no snap near an end of one reaches the other.
struct Ends {
    app: VectorcraftApp,
    ctx: egui::Context,
    density: f32,
    /// The first path: a corner anchor between its two ends.
    a: (NodeId, [Point; 3]),
    /// The second path: a line.
    b: (NodeId, [Point; 2]),
}

/// The views the tests run in, as (zoom, device pixels a point).
const VIEWS: [(f64, f32); 2] = [(1.0, 1.0), (83.1, 1.25)];

impl Ends {
    /// The two paths with nothing selected, `tool` chosen and the canvas drawn. The paths cover the
    /// same part of the window at every zoom.
    fn new(tool: &str, (zoom, density): (f64, f32)) -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.ui.task_bar = false;
        app.ui.view.rulers = false;
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, density, vec![]);
        let center = Point::new(137.0, 113.0);
        let view = app.view_mut().unwrap();
        (view.zoom, view.center) = (zoom, center);
        let point = 1.0 / app.view_info().zoom;
        let at = |x: f64, y: f64| center + Vec2::new(x, y) * point;
        let a = [at(-150.0, -60.0), at(-120.0, -140.0), at(-60.0, -90.0)];
        let b = [at(50.0, 70.0), at(160.0, 30.0)];
        let ids = [&a[..], &b[..]].map(|points| {
            let anchors: Vec<_> = points.iter().map(|p| json!({"x": p.x, "y": p.y})).collect();
            NodeId(app.run("path.create", json!({"anchors": anchors, "closed": false})).unwrap()["id"].as_u64().unwrap())
        });
        app.run("select.none", json!({})).unwrap();
        app.select_tool(tool);
        frame(&mut app, &ctx, density, vec![]);
        assert_eq!((app.view().unwrap().zoom, ctx.pixels_per_point()), (zoom, density), "the view the canvas drew");
        Self { app, ctx, density, a: (ids[0], a), b: (ids[1], b) }
    }

    /// Smart Guides and Snap to Point both `on` or both off.
    fn snapping(mut self, on: bool) -> Self {
        (self.app.ui.view.smart_guides, self.app.ui.view.snap_to_point) = (on, on);
        self
    }

    /// 2 points of the window along the path from its end `end` towards `next` and 2 off to the
    /// side: within the snapping tolerance of the end, while the nearest point of the path is not
    /// the end.
    fn beside(&self, end: Point, next: Point) -> Point {
        let along = (next - end).normalize() * (2.0 / self.app.view_info().zoom);
        end + along + Vec2::new(-along.y, along.x)
    }

    /// Where the pointer goes to be over `p`.
    fn on_screen(&self, p: Point) -> Pos2 {
        self.app.canvas_view().unwrap().to_screen(p)
    }

    fn step(&mut self, events: Vec<egui::Event>) {
        frame(&mut self.app, &self.ctx, self.density, events);
    }

    /// Hover over `p`, then press and release there.
    fn click(&mut self, p: Point) {
        let at = self.on_screen(p);
        self.step(vec![egui::Event::PointerMoved(at)]);
        self.step(vec![button(at, true)]);
        self.step(vec![button(at, false)]);
    }

    /// Press over `from` and release over `to`, with a move halfway.
    fn drag(&mut self, from: Point, to: Point) {
        let (from, to) = (self.on_screen(from), self.on_screen(to));
        self.step(vec![egui::Event::PointerMoved(from)]);
        self.step(vec![button(from, true)]);
        self.step(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
        self.step(vec![egui::Event::PointerMoved(to)]);
        self.step(vec![button(to, false)]);
    }

    /// The anchors of path `id`, none when it is gone.
    fn anchors(&self, id: NodeId) -> Vec<Point> {
        let path = self.app.session.active().unwrap().doc.node(id).and_then(|n| n.path_data());
        path.into_iter().flat_map(|path| path.anchors().map(|(_, _, a)| a.p)).collect()
    }

    /// Whether `got` holds the places `want` the pointer went to: within a tenth of a point of the
    /// window, whose positions are rounded, where a snap onto a path or its end moves 2 or more.
    fn followed(&self, got: &[Point], want: &[Point]) -> bool {
        within(got, want, 0.1 / self.app.view_info().zoom)
    }

    /// The paths besides the first two.
    fn drawn(&self) -> Vec<NodeId> {
        let mut found = vec![];
        self.app.session.active().unwrap().doc.walk(|n| {
            if n.path_data().is_some() && ![self.a.0, self.b.0].contains(&n.id) {
                found.push(n.id);
            }
        });
        found
    }
}

/// One canvas frame on an 800 × 600 point window with `density` device pixels a point.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, density: f32, events: Vec<egui::Event>) {
    let mut raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
    raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(density);
    let mut out = ctx.run_ui(raw, |ui| show(app, ui));
    out.textures_delta.clear();
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// Whether `got` holds the points `want`, in order, each within `tol`.
fn within(got: &[Point], want: &[Point], tol: f64) -> bool {
    got.len() == want.len() && got.iter().zip(want).all(|(a, b)| a.distance(*b) < tol)
}

/// Whether `got` holds exactly the points `want`, up to floating-point rounding.
fn same(got: &[Point], want: &[Point]) -> bool {
    within(got, want, 1e-9)
}

/// The Pen pressed beside an end of an unselected open path goes on from that end, and a click
/// beside an end of the other path then joins the two there. The press picks the end itself, so
/// this holds with Smart Guides and Snap to Point off too.
#[test]
fn the_pen_goes_on_from_one_paths_end_and_joins_anothers() {
    for view in VIEWS {
        for snapping in [true, false] {
            let mut ends = Ends::new("pen", view).snapping(snapping);
            let ((a, [a0, a1, a2]), (b, [b0, b1])) = (ends.a, ends.b);
            ends.click(ends.beside(a2, a1));
            assert!(same(&ends.anchors(a), &[a0, a1, a2]) && ends.drawn().is_empty(), "the press adds nothing: {view:?}, snapping {snapping}");
            ends.click(ends.beside(b0, b1));
            assert!(same(&ends.anchors(a), &[a0, a1, a2, b0, b1]), "{view:?}, snapping {snapping}: {:?}", ends.anchors(a));
            assert!(ends.anchors(b).is_empty() && ends.drawn().is_empty(), "one path is left: {view:?}, snapping {snapping}");
        }
    }
}

/// A line drawn from beside one path's end to beside another's runs exactly from end to end. With
/// Smart Guides and Snap to Point off, it runs where the pointer went.
#[test]
fn a_line_runs_from_one_paths_end_to_anothers() {
    for view in VIEWS {
        for snapping in [true, false] {
            let mut ends = Ends::new("lineSegment", view).snapping(snapping);
            let ((a, [a0, a1, a2]), (b, [b0, b1])) = (ends.a, ends.b);
            let (from, to) = (ends.beside(a2, a1), ends.beside(b0, b1));
            ends.drag(from, to);
            let drawn = ends.drawn();
            assert_eq!(drawn.len(), 1, "{view:?}, snapping {snapping}");
            let line = ends.anchors(drawn[0]);
            let landed = if snapping { same(&line, &[a2, b0]) } else { ends.followed(&line, &[from, to]) };
            assert!(landed, "{view:?}, snapping {snapping}: {line:?}");
            assert!(same(&ends.anchors(a), &[a0, a1, a2]) && same(&ends.anchors(b), &[b0, b1]), "the two paths stay: {view:?}");
        }
    }
}

/// Direct Selection moves one path's end exactly onto another's and leaves the rest of both paths
/// alone. With Smart Guides and Snap to Point off, the end goes where the pointer went.
#[test]
fn direct_selection_moves_one_paths_end_onto_anothers() {
    for view in VIEWS {
        for snapping in [true, false] {
            let mut ends = Ends::new("directSelection", view).snapping(snapping);
            let ((a, [a0, a1, a2]), (b, [b0, b1])) = (ends.a, ends.b);
            let to = ends.beside(b0, b1);
            ends.drag(a2, to);
            let moved = ends.anchors(a);
            assert!(same(&moved[..2], &[a0, a1]), "only the end moves: {view:?}: {moved:?}");
            let landed = if snapping { same(&moved[2..], &[b0]) } else { ends.followed(&moved[2..], &[to]) };
            assert!(landed, "{view:?}, snapping {snapping}: {moved:?}");
            assert!(same(&ends.anchors(b), &[b0, b1]), "{view:?}");
        }
    }
}

/// The Selection tool moves a whole open path held by its end so that the end meets another path's.
/// With Smart Guides and Snap to Point off, the path moves as far as the pointer did.
#[test]
fn a_path_held_by_its_end_moves_onto_anothers_end() {
    for view in VIEWS {
        for snapping in [true, false] {
            let mut ends = Ends::new("selection", view).snapping(snapping);
            let ((a, points), (b, [b0, b1])) = (ends.a, ends.b);
            let to = ends.beside(b0, b1);
            ends.drag(points[2], to);
            let moved = ends.anchors(a);
            let by = |d: Vec2| points.map(|p| p + d);
            let landed = if snapping { same(&moved, &by(b0 - points[2])) } else { ends.followed(&moved, &by(to - points[2])) };
            assert!(landed, "{view:?}, snapping {snapping}: {moved:?}");
            assert!(same(&ends.anchors(b), &[b0, b1]), "{view:?}, snapping {snapping}");
        }
    }
}
