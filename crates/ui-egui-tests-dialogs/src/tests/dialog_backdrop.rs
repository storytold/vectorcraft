//! The window behind a dialog keeps its colors: the dialog darkens nothing and grays no control out, and it still takes
//! the presses and the keys.

use egui::accesskit::{Node, Role};
use egui::{Event, Modifiers, PointerButton, Pos2, Rect, Shape};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

/// A window on a drawing of a selected red square, with a frame driver whose clock moves each frame. The app reads the
/// driver's clock, and the status bar shows `frame_ms` as the frame and render times, so its readouts change only when
/// a test changes `frame_ms`.
struct Window {
    app: VectorcraftApp,
    ctx: egui::Context,
    time: f64,
    frame_ms: f64,
}

impl Window {
    fn new() -> Self {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.session.prefs.show_status_bar_timings = true;
        let ctx = app.ui_ctx().clone().unwrap();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        app.run("select.all", json!({})).unwrap();
        // The two-column toolbar also shows Search.
        app.run("window.toolbarColumns", json!({"double": true})).unwrap();
        Window { app, ctx, time: 0.0, frame_ms: 1.0 }
    }

    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 0.25;
        self.app.now_override = Some(self.time);
        self.app.perf.frame_ms = self.frame_ms;
        self.app.perf.render_ms = self.frame_ms;
        let screen_rect = Some(Self::screen());
        crate::testing::app_frame(&mut self.app, &self.ctx, egui::RawInput { time: Some(self.time), events, screen_rect, ..Default::default() })
    }

    /// The last of the frames that lay the window out and end its animations.
    fn settled(&mut self) -> egui::FullOutput {
        for _ in 0..8 {
            self.frame(vec![]);
        }
        self.frame(vec![])
    }

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 850.0))
    }

    fn click(&mut self, at: Pos2) {
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.frame(vec![]);
    }
}

fn bounds(node: &Node) -> Option<Rect> {
    let b = node.bounds()?;
    Some(Rect::from_min_max(Pos2::new(b.x0 as f32, b.y0 as f32), Pos2::new(b.x1 as f32, b.y1 as f32)))
}

/// The nodes assistive technology reports: not hidden, and not below a hidden node.
fn reported(out: &egui::FullOutput) -> Vec<Node> {
    let Some(update) = &out.platform_output.accesskit_update else { return Vec::new() };
    let node = |id| update.nodes.iter().find(|(at, _)| *at == id).map(|(_, node)| node);
    let mut pending: Vec<_> = update.tree.iter().map(|tree| tree.root).collect();
    let mut found = Vec::new();
    while let Some(node) = pending.pop().and_then(node) {
        if !node.is_hidden() {
            pending.extend(node.children());
            found.push(node.clone());
        }
    }
    found
}

/// The shapes a frame painted, without empty shapes, which paint nothing. A slot that runs its controls can leave an
/// empty shape that was reserved for paint and never filled; the same slot replaying its last run adds none.
fn painted(out: &egui::FullOutput) -> Vec<Shape> {
    crate::tests_labels::flat_painted_shapes(&out.shapes).into_iter().filter(|shape| !matches!(shape, Shape::Noop)).collect()
}

/// Opens a dialog over a settled window with `open` and checks that the window behind it paints as it did without the
/// dialog, with nothing but the dialog's own shapes over it.
fn keeps_the_window_colors(open: impl Fn(&mut VectorcraftApp)) {
    let mut window = Window::new();
    let before = painted(&window.settled());
    open(&mut window.app);
    let out = window.settled();
    let dialog = reported(&out).iter().filter(|n| n.role() == Role::Dialog).find_map(bounds).expect("a dialog is open");
    let after = painted(&out);
    let changed = before.iter().zip(&after).position(|(was, is)| was != is);
    assert_eq!(changed.map(|at| (&before[at], &after[at])), None, "the window behind paints the same shapes");
    let over = after.get(before.len()..).expect("the dialog paints over the window");
    assert!(!over.is_empty(), "the dialog is painted");
    for shape in over {
        // A dialog's shadow reaches past its edges, and never over the whole window.
        let wide = shape.visual_bounding_rect();
        assert!(!wide.contains_rect(Window::screen().shrink(1.0)), "{shape:?} covers the window behind the dialog {dialog:?}");
    }
}

#[test]
fn a_tool_options_dialog_keeps_the_window_colors() {
    keeps_the_window_colors(|app| {
        crate::toolbar::open_options(app, "pencil").unwrap();
    });
}

#[test]
fn preferences_keeps_the_window_colors() {
    keeps_the_window_colors(|app| {
        app.run("edit.preferences", json!({})).unwrap();
    });
}

#[test]
fn about_keeps_the_window_colors() {
    keeps_the_window_colors(|app| {
        app.run("help.about", json!({})).unwrap();
    });
}

/// The window paints the same shapes whether its bars run their controls or replay their last run: a new status message
/// runs the status bar, and the next frame, with the same message, replays every bar.
#[test]
fn a_replayed_status_bar_paints_the_shapes_of_its_run() {
    use craft::ui::testing::{MemoRun, last_pass_memo_runs};

    let bars = |ctx: &egui::Context| -> Vec<(egui::Id, MemoRun)> {
        last_pass_memo_runs(ctx).into_iter().filter(|(name, _, _)| name.contains("::app_shell::SlotView<")).map(|(_, id, run)| (id, run)).collect()
    };
    let mut window = Window::new();
    let _steady = crate::testing::steady_inputs();
    window.settled();
    window.app.status("Saved recovery data");
    let run = window.frame(vec![]);
    let ran: Vec<_> = bars(&window.ctx).into_iter().filter(|(_, run)| matches!(run, MemoRun::Ran)).map(|(id, _)| id).collect();
    let [status] = ran[..] else { panic!("a new status message runs the status bar alone, not {ran:?}") };
    let replay = window.frame(vec![]);
    let replayed = bars(&window.ctx);
    assert!(replayed.iter().any(|(id, _)| *id == status), "the status bar shows as a memoized bar in the next frame");
    assert!(replayed.iter().all(|(_, run)| matches!(run, MemoRun::Replayed)), "the same message replays every bar");
    assert_eq!(painted(&run), painted(&replay), "a replayed bar paints the shapes its run painted");
    // The timings show in their own room: new frame times replay every bar too.
    window.frame_ms = 2.0;
    window.frame(vec![]);
    let timed = bars(&window.ctx);
    assert_eq!(timed.len(), replayed.len(), "every bar shows as a memoized bar");
    assert!(timed.iter().all(|(_, run)| matches!(run, MemoRun::Replayed)), "new frame times replay every bar");
}

/// The controls behind a dialog look as they did, and take no press: a click on a tool or on the canvas outside the
/// dialog changes neither the tool nor the selection and leaves the dialog open. Assistive technology does not reach
/// the tool either.
#[test]
fn a_dialog_still_blocks_the_window_behind_it() {
    let mut window = Window::new();
    let named = |nodes: &[Node]| nodes.iter().find(|n| n.label().is_some_and(|l| l.starts_with("Direct Selection"))).cloned();
    let tool = named(&reported(&window.settled())).expect("the toolbar has Direct Selection");
    let at = bounds(&tool).unwrap().center();
    crate::toolbar::open_options(&mut window.app, "pencil").unwrap();
    let out = window.settled();
    assert_eq!(named(&reported(&out)), None, "assistive technology does not reach the tool behind the dialog");
    let dialog = crate::dialogs::host::top_dialog(&window.app);
    assert!(dialog.is_some(), "the dialog is open");
    let (current, selected) = (window.app.session.tool_id().to_owned(), window.app.session.doc().unwrap().selection.clone());
    window.click(at);
    let canvas = window.app.canvas_view().unwrap().rect.left_top() + egui::vec2(20.0, 20.0);
    window.click(canvas);
    assert_eq!(window.app.session.tool_id(), current, "a click on a tool behind the dialog chooses nothing");
    assert_eq!(window.app.session.doc().unwrap().selection, selected, "a click on the canvas behind the dialog keeps the selection");
    assert_eq!(crate::dialogs::host::top_dialog(&window.app), dialog, "the dialog stays open");
}
