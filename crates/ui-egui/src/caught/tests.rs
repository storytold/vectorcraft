//! The window after a panic of its UI: it draws whole again, and it closes as it does without one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use craft::keymap::CommandRef;
use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, HostedUnsavedChangesDialog, StackDialog, dialog_id};
use craft::ui::display::Text;
use craft::ui::docking::GroupAt;
use craft::ui::popover::Popover;
use craft::ui::runtime::access::Role;
use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
use craft::ui::shell::embed::CloseDecision;
use craft::ui::testing::Fixture;
use craft::ui::text::TextField;
use egui::{Ui, pos2, vec2};
use vectorcraft_engine::Session;
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::{dock_part, rail_part};
use crate::canvas::{busy_tool, dispatch};
use crate::menus::model::gate_lets;
use crate::testing::expect_caught_panics;
use crate::{Services, VectorcraftApp};

/// A window that `draw` draws under the app's guard, followed by the text "Under it".
struct Window {
    app: Rc<RefCell<VectorcraftApp>>,
    fixture: Fixture,
}

impl Window {
    fn new(mut draw: impl FnMut(&mut VectorcraftApp, &mut Ui) + 'static) -> Window {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.session.add_document(vectorcraft_doc::Document::new(612.0, 792.0), None);
        app.sync_views();
        let host = app.host.clone();
        let app = Rc::new(RefCell::new(app));
        let shown = Rc::clone(&app);
        let mut fixture = Fixture::new(move |ui| {
            let mut app = shown.borrow_mut();
            app.adopt_context(ui.ctx());
            app.guarded_pass(ui, |app, ui| {
                draw(app, ui);
                Text::new("Under it").show(ui);
            });
        });
        crate::testing::install(fixture.ctx());
        fixture.room(vec2(900.0, 600.0)).host(host);
        fixture.settle();
        Window { app, fixture }
    }

    /// Runs `frames` frames: the messages of the panics the app caught in them.
    fn caught_in(&mut self, frames: usize) -> Vec<String> {
        expect_caught_panics(|| {
            for _ in 0..frames {
                self.fixture.frame(Vec::new());
            }
        })
        .1
    }

    /// Whether the last frame painted `text`.
    fn paints(&self, text: &str) -> bool {
        self.fixture.texts().iter().any(|t| t.text == text)
    }
}

/// A popup whose content panics while it is open closes, and the window under it draws again. Opened again with content
/// that works, it shows.
#[test]
fn a_popup_whose_content_panics_closes_and_the_window_draws_whole() {
    let fails = Rc::new(Cell::new(false));
    let open = Rc::new(Cell::new(true));
    let (failing, opened) = (Rc::clone(&fails), Rc::clone(&open));
    let mut window = Window::new(move |_, ui| {
        let mut shown = opened.get();
        Popover::new("Settings", Bind::bound(&mut shown)).at_point(pos2(200.0, 200.0)).show(ui, |ui, _| {
            assert!(!failing.get(), "the popup failed");
            Text::new("In the popup").show(ui);
        });
        opened.set(shown);
    });
    assert!(window.paints("In the popup") && window.paints("Under it"), "the popup shows over the window");

    fails.set(true);
    assert_eq!(window.caught_in(2), ["the popup failed"], "the content runs once more and never again");
    assert!(!open.get(), "the popup closed");
    assert!(window.paints("Under it"), "the window under the popup draws");
    assert_eq!(window.app.borrow().ui.status, "Internal error: the popup failed (please report this bug)");
    assert_eq!(window.caught_in(4), Vec::<String>::new());

    fails.set(false);
    open.set(true);
    window.fixture.settle();
    assert!(window.paints("In the popup"), "the popup opens again");
}

/// A field whose window panics while the field has the keyboard loses it, and the next pass draws the whole window.
#[test]
fn a_panic_while_a_field_has_the_keyboard_takes_the_keyboard_from_it() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let mut name = String::from("Layer 1");
    let mut window = Window::new(move |_, ui| {
        let _ = TextField::new("Name", Bind::bound(&mut name)).show(ui);
        let focused = ui.ctx().memory(|memory| memory.focused()).is_some();
        assert!(!(failing.get() && focused), "the focused field failed");
    });
    let fields = window.fixture.by_role(Role::TEXT_INPUT);
    assert_eq!(fields.len(), 1, "the field shows");
    window.fixture.click(&fields[0]);
    window.fixture.settle();
    let focused = |window: &Window| window.fixture.ctx().memory(|memory| memory.focused());
    assert!(focused(&window).is_some(), "the click gave the field the keyboard");

    fails.set(true);
    assert_eq!(window.caught_in(4), ["the focused field failed"], "one pass panics");
    assert_eq!(focused(&window), None, "nothing has the keyboard");
    assert!(window.paints("Under it"), "the window under the field draws");
    assert_eq!(window.app.borrow().caught.window, None, "the window goes on");
}

/// A dock panel whose body panics in each pass shows the error in its place after two passes, the rest of the window
/// draws, and Try Again runs its body again.
#[test]
fn a_panel_that_keeps_panicking_stops_until_try_again() {
    let fails = Rc::new(Cell::new(true));
    let failing = Rc::clone(&fails);
    let (mut window, caught) = expect_caught_panics(|| {
        Window::new(move |app, ui| {
            dock_part(app, ui, "swatches", |_, ui| {
                assert!(!failing.get(), "the panel failed");
                Text::new("In the panel").show(ui);
            });
        })
    });
    assert_eq!(caught, ["the panel failed", "the panel failed"], "the body runs twice");
    assert!(window.app.borrow().caught.stopped("swatches"));
    assert!(window.paints("Under it"), "the rest of the window draws");
    assert_eq!(window.app.borrow().caught.logged.len(), 1, "the same error is logged once");

    fails.set(false);
    let again = window.fixture.by_label("Try Again").expect("the panel has a Try Again button");
    window.fixture.click(&again);
    window.fixture.settle();
    assert!(window.paints("In the panel") && window.paints("Under it"), "the panel shows its body");
}

/// A panel that panics in the first pass of each frame alone stops as well, though each frame's last pass is whole.
#[test]
fn a_panel_that_panics_in_each_frames_first_pass_stops() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let mut window = Window::new(move |app, ui| {
        dock_part(app, ui, "layers", |_, ui| {
            assert!(!(failing.get() && ui.ctx().current_pass_index() == 0), "the first pass failed");
        });
    });
    fails.set(true);
    assert_eq!(window.caught_in(5), ["the first pass failed", "the first pass failed"], "the body fails in two frames");
    assert!(window.app.borrow().caught.stopped("layers"));
    assert!(window.paints("Under it"), "the rest of the window draws");
}

/// A panel whose first pass of each frame is whole but discarded, and whose second one panics, stops as well: no frame
/// was whole.
#[test]
fn a_panel_that_panics_after_a_discarded_pass_stops() {
    let fails = Rc::new(Cell::new(false));
    let discarded = Rc::new(Cell::new(0));
    let (failing, counted) = (Rc::clone(&fails), Rc::clone(&discarded));
    let mut window = Window::new(move |app, ui| {
        dock_part(app, ui, "layers", |_, ui| {
            if failing.get() {
                assert!(ui.ctx().current_pass_index() == 0, "the second pass failed");
                ui.ctx().request_discard("the panel lays out again");
                counted.set(counted.get() + usize::from(ui.ctx().will_discard()));
            }
        });
    });
    fails.set(true);
    assert_eq!(window.caught_in(5), ["the second pass failed", "the second pass failed"], "the body fails in two frames");
    assert_eq!(discarded.get(), 2, "the first pass of both frames was whole and discarded");
    assert!(window.app.borrow().caught.stopped("layers"));
    assert!(window.paints("Under it"), "the rest of the window draws");
}

/// A tool rail that panics in each pass stops alone, and its button runs it again.
#[test]
fn a_rail_that_keeps_panicking_stops_until_its_button_is_pressed() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let mut window = Window::new(move |app, ui| {
        let at = GroupAt::Show(ui.available_rect_before_wrap());
        rail_part(app, ui, "tools", at, |_, ui| {
            assert!(!failing.get(), "the rail failed");
            Text::new("In the rail").show(ui);
            0.0
        });
    });
    fails.set(true);
    assert_eq!(window.caught_in(4), ["the rail failed", "the rail failed"], "the rail runs twice");
    assert!(window.app.borrow().caught.stopped("tools") && window.paints("Under it"), "the rest of the window draws");

    fails.set(false);
    let again = window.fixture.by_label("Try Again").expect("the rail has a Try Again button");
    window.fixture.click(&again);
    window.fixture.settle();
    assert!(window.paints("In the rail"), "the rail shows again");
}

/// A dialog that panics whenever it shows.
struct FailingDialog;

impl StackDialog for FailingDialog {
    type Result = ();

    fn id(&self) -> DialogId {
        dialog_id("caught-test.failing")
    }

    fn show(&mut self, _: &mut Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        panic!("the dialog failed")
    }
}

/// A dialog that panics in each pass closes after two passes, and the window goes on.
#[test]
fn a_dialog_that_keeps_panicking_closes() {
    let mut window = Window::new(|app, ui| {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
    });
    let dialogs = window.app.borrow().dialogs().expect("the window has a dialog host");
    dialogs.with(|host| host.open(FailingDialog));
    assert_eq!(window.caught_in(3), ["the dialog failed", "the dialog failed"], "the dialog runs twice");
    assert!(!dialogs.with(|host| host.is_open::<FailingDialog>()), "the dialog closed");
    assert!(window.paints("Under it"), "the window draws");
    assert_eq!(window.app.borrow().caught.window, None, "the window goes on");
}

/// Each different message is logged once, however many others are logged between two of its panics.
#[test]
fn a_message_is_logged_once_after_many_others() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let messages: Vec<String> = (0..200).map(|n| format!("error {n}")).collect();
    expect_caught_panics(|| messages.iter().for_each(|msg| app.caught_panic(msg)));
    assert_eq!(app.caught.logged.len(), messages.len(), "no message is forgotten");
    expect_caught_panics(|| app.caught_panic(&messages[0]));
    assert_eq!(app.caught.logged.len(), messages.len(), "the first message is known");
}

/// A dimension placed between clicks ends when its document stops: it holds up neither a save nor the shortcuts.
#[test]
fn a_document_that_stops_ends_what_its_tool_started_between_clicks() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let mut window = Window::new(move |app, ui| {
        let part = crate::doc_windows::docked_part(app);
        dock_part(app, ui, &part, |_, _| assert!(!failing.get(), "the document failed"));
    });
    place_dimension(&mut window.app.borrow_mut());
    fails.set(true);
    assert_eq!(window.caught_in(4), ["the document failed", "the document failed"], "the document runs twice");
    let app = window.app.borrow();
    assert!(!app.session.in_interaction(), "no preview holds up a save");
    assert!(!busy_tool(&app), "no pick holds up the shortcuts");
}

/// `ui.inspect` gives no rectangle for the bars of a canvas that stopped: its error shows in their place. After Try Again
/// it gives none until the canvas draws them.
#[test]
fn inspection_hides_the_bars_of_a_stopped_canvas() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let mut window = Window::new(move |app, ui| {
        let part = crate::doc_windows::docked_part(app);
        dock_part(app, ui, &part, |_, _| assert!(!failing.get(), "the document failed"));
    });
    let fields = ["/taskBar/rect", "/quickPenToolbar/rect", "/freeTransformWidget"];
    {
        let mut app = window.app.borrow_mut();
        let rect = Some(egui::Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 30.0)));
        app.canvas.bars =
            crate::caches::ShownBars { window: crate::doc_windows::current_key(&app), task: rect, quick_pen: rect, free_transform: rect };
        let inspected = crate::control::inspect(&app, window.fixture.ctx());
        for field in fields {
            assert_eq!(inspected.pointer(field), Some(&serde_json::json!([10.0, 20.0, 100.0, 30.0])));
        }
    }
    fails.set(true);
    assert_eq!(window.caught_in(4), ["the document failed", "the document failed"]);
    for stopped in [true, false] {
        if !stopped {
            fails.set(false);
            let again = window.fixture.by_label("Try Again").expect("the document has a Try Again button");
            window.fixture.click(&again);
            window.fixture.settle();
        }
        let app = window.app.borrow();
        assert_eq!(crate::doc_windows::current_stopped(&app), stopped);
        let inspected = crate::control::inspect(&app, window.fixture.ctx());
        for field in fields {
            assert_eq!(inspected.pointer(field), Some(&serde_json::Value::Null), "{field}, stopped: {stopped}");
        }
    }
}

/// Clicks both ends of a dimension, whose line then follows the pointer with no button held.
fn place_dimension(app: &mut VectorcraftApp) {
    app.select_tool("dimension");
    click(app, 400.0, 400.0);
    click(app, 450.0, 420.0);
    let view = app.view_info();
    dispatch(app, &PointerEvent::new(PointerKind::Move, 420.0, 300.0), view);
    assert!(app.canvas.grab.is_none() && app.session.in_interaction(), "the dimension follows the pointer with no press");
}

/// A click of the active tool at a point of the document.
fn click(app: &mut VectorcraftApp, x: f64, y: f64) {
    let view = app.view_info();
    dispatch(app, &PointerEvent::new(PointerKind::Down, x, y), view);
    dispatch(app, &PointerEvent::new(PointerKind::Up, x, y), view);
}

/// A circle with a first point and a typed value ends whole when its document stops, though the first Escape only
/// empties the value.
#[test]
fn a_document_that_stops_ends_a_circle_with_a_typed_value() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let mut window = Window::new(move |app, ui| {
        let part = crate::doc_windows::docked_part(app);
        dock_part(app, ui, &part, |_, _| assert!(!failing.get(), "the document failed"));
    });
    {
        let mut app = window.app.borrow_mut();
        app.select_tool("circle");
        click(&mut app, 400.0, 400.0);
        let view = app.view_info();
        app.session.tool_text("40", view).unwrap();
        assert!(app.canvas.grab.is_none() && busy_tool(&app) && app.session.tool_value_box_open(), "the circle waits for its second point");
    }
    fails.set(true);
    let mut caught = Vec::new();
    for _ in 0..4 {
        if caught.len() < 2 {
            caught.extend(window.caught_in(1));
        }
    }
    assert_eq!(caught, ["the document failed", "the document failed"], "the document runs twice");
    assert!(!busy_tool(&window.app.borrow()), "the first point is gone with the value");

    click(&mut window.app.borrow_mut(), 420.0, 420.0);
    assert_eq!(window.caught_in(2), Vec::<String>::new());
    assert!(busy_tool(&window.app.borrow()), "a point a client places just after the stop waits for its next call");

    let key = Fired::new(CommandRef::new("tool:selection"), FireSource::Key, FirePhase::Press, 0.0);
    let ctx = window.fixture.ctx().clone();
    let mut app = window.app.borrow_mut();
    crate::shortcuts::run_fired(&mut app, &ctx, &key);
    assert!(!busy_tool(&app) && app.session.tool_id() == "selection", "a key ends what the client left, and runs");
}

/// A pointer loaded from an overflow port drops its text when the document stops. Text that a client loads after the
/// stop goes at the next key, which runs its command.
#[test]
fn a_document_that_stops_drops_loaded_text() {
    use serde_json::json;
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_tools::text::{Port, port_centre};

    for tool in ["selection", "type"] {
        let fails = Rc::new(Cell::new(false));
        let failing = Rc::clone(&fails);
        let mut window = Window::new(move |app, ui| {
            let part = crate::doc_windows::docked_part(app);
            dock_part(app, ui, &part, |_, _| assert!(!failing.get(), "the document failed"));
        });
        let port = {
            let mut app = window.app.borrow_mut();
            let text =
                json!({"x": 20, "y": 20, "text": "Words that overflow the frame. ".repeat(4), "size": 20, "area": {"width": 100, "height": 40}});
            let id = NodeId(app.session.execute("text.create", &text).unwrap()["id"].as_u64().unwrap());
            app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            app.select_tool(tool);
            let view = app.view_info();
            let NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected type") };
            let port = port_centre(text, Port::Out, 1.0 / view.zoom).unwrap();
            click(&mut app, port.x, port.y);
            assert!(app.session.tool_holds_loaded_text(), "{tool}: the pointer holds the overflow text");
            port
        };
        fails.set(true);
        assert_eq!(window.caught_in(4), ["the document failed", "the document failed"], "{tool}: the document runs twice");
        assert!(!window.app.borrow().session.tool_holds_loaded_text(), "{tool}: the pointer drops the text");

        click(&mut window.app.borrow_mut(), port.x, port.y);
        assert_eq!(window.caught_in(2), Vec::<String>::new());
        assert!(window.app.borrow().session.tool_holds_loaded_text(), "{tool}: text a client loads after the stop stays loaded");

        let key = Fired::new(CommandRef::new("select.none"), FireSource::Key, FirePhase::Press, 0.0);
        let ctx = window.fixture.ctx().clone();
        let mut app = window.app.borrow_mut();
        crate::shortcuts::run_fired(&mut app, &ctx, &key);
        assert!(!app.session.tool_holds_loaded_text(), "{tool}: a key drops the text");
        assert!(app.session.doc().unwrap().selection.is_empty(), "{tool}: the key deselects the type");
        assert_eq!(app.session.tool_id(), tool);
    }
}

/// How many objects the first layer of the current document holds.
fn art(app: &VectorcraftApp) -> usize {
    app.session.active().and_then(|doc| doc.doc.layers[0].children()).map_or(0, Vec::len)
}

/// A press a client holds is dropped when its document stops: the anchor the Pen was placing is not kept, and the Slice
/// tool, whose Escape leaves a press that has not dragged, is free.
#[test]
fn a_document_that_stops_drops_the_press_a_client_holds() {
    for (tool, drawn) in [("pen", 1), ("slice", 0)] {
        let fails = Rc::new(Cell::new(false));
        let failing = Rc::clone(&fails);
        let mut window = Window::new(move |app, ui| {
            let part = crate::doc_windows::docked_part(app);
            dock_part(app, ui, &part, |_, _| assert!(!failing.get(), "the document failed"));
        });
        {
            let mut app = window.app.borrow_mut();
            app.select_tool(tool);
            let view = app.view_info();
            dispatch(&mut app, &PointerEvent::new(PointerKind::Down, 100.0, 100.0), view);
            assert!(app.canvas.grab.is_none() && app.session.pointer_held() && busy_tool(&app), "{tool}: the client holds the press");
            assert_eq!(art(&app), drawn, "{tool}: what the press shows");
        }
        fails.set(true);
        assert_eq!(window.caught_in(4), ["the document failed", "the document failed"], "{tool}: the document runs twice");
        let app = window.app.borrow();
        assert_eq!(art(&app), 0, "{tool}: what the press showed is gone with it");
        assert!(!app.session.pointer_held() && !app.session.in_interaction() && !busy_tool(&app), "{tool}: the tool holds nothing");
    }
}

/// The window stops while the Shape Builder computes a merge on another thread, with a client's next press waiting for
/// it: the merge is applied, and the press ends.
#[test]
fn a_window_that_stops_applies_the_edit_a_tool_computes_and_ends_the_press_after_it() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let mut window = Window::new(move |_, _| assert!(!failing.get(), "the window failed"));
    {
        let mut app = window.app.borrow_mut();
        // Enough segments for the merge to run on another thread.
        for k in 0..40 {
            app.run("shape.rectangle", serde_json::json!({"x": 10 * k, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app.run("select.all", serde_json::json!({})).unwrap();
        app.select_tool("shapeBuilder");
        let view = app.view_info();
        dispatch(&mut app, &PointerEvent::new(PointerKind::Move, 15.0, 10.0), view);
        app.session.tool_poll(view, true).unwrap();
        click(&mut app, 15.0, 10.0);
        dispatch(&mut app, &PointerEvent::new(PointerKind::Down, 105.0, 10.0), view);
        assert!(app.session.tool_editing() && !app.session.pointer_held(), "the press waits for the merge");
    }
    fails.set(true);
    assert_eq!(window.caught_in(4), ["the window failed", "the window failed"], "the content runs twice");
    {
        // Waits for the merge and applies it, unless a frame did.
        let mut app = window.app.borrow_mut();
        let view = app.view_info();
        app.session.tool_poll(view, true).unwrap();
    }
    assert_eq!(window.caught_in(2), Vec::<String>::new());
    let app = window.app.borrow();
    assert_eq!(art(&app), 41, "the click before the stop merged");
    assert!(!app.session.tool_editing(), "no press waits for the merge");
    assert!(!app.session.pointer_held() && !busy_tool(&app), "the press after it ended");
}

/// The canvas panel stops while the current document shows in a floating window: what the tool started there goes on.
/// It ends when the document docks again, behind the panel's error.
#[test]
fn a_stopped_canvas_panel_leaves_the_tool_of_a_floating_document() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let mut window = Window::new(move |app, ui| {
        dock_part(app, ui, crate::panel_docking::CANVAS, |_, _| assert!(!failing.get(), "the canvas failed"));
    });
    {
        let mut app = window.app.borrow_mut();
        app.run("window.arrange.floatInWindow", serde_json::json!({})).unwrap();
        assert!(crate::doc_windows::current_floats(&app));
        place_dimension(&mut app);
    }
    fails.set(true);
    assert_eq!(window.caught_in(4), ["the canvas failed", "the canvas failed"], "the canvas panel runs twice");
    {
        let mut app = window.app.borrow_mut();
        assert!(app.caught.stopped(crate::panel_docking::CANVAS) && !crate::doc_windows::current_stopped(&app), "only the canvas panel stops");
        assert!(app.session.in_interaction() && busy_tool(&app), "the dimension still follows the pointer");
        app.run("window.arrange.consolidateAllWindows", serde_json::json!({})).unwrap();
        assert!(crate::doc_windows::current_stopped(&app), "the canvas panel holds the document again");
    }
    assert_eq!(window.caught_in(1), Vec::<String>::new());
    assert!(window.fixture.ctx().has_requested_repaint(), "a save that waited for the dimension goes on in the next frame");
    let app = window.app.borrow();
    assert!(!app.session.in_interaction() && !busy_tool(&app), "the dimension ends behind the error");
}

/// A panic while a panel shows in its icon column's flyout closes the flyout, and it stays closed.
#[test]
fn a_panic_closes_the_flyout_of_an_icon_column() {
    let (mut app, mut frame) = crate::opening::tests::with_panel_in_flyout();
    app.caught.failing = Some(("canvas", (0, 1)));
    let ((), caught) = expect_caught_panics(|| (0..4).for_each(|_| frame(&mut app)));
    assert_eq!(caught, ["the document failed", "the document failed"], "the document runs twice");
    assert_eq!(app.ui.open_panel, None, "the icon column holds no open panel");
    assert!(!app.any_dialog_open(), "the flyout does not open again");
}

/// While everything in the window panics, it shows the error, and closing it asks about the unsaved document.
#[test]
fn a_window_that_keeps_panicking_shows_the_error_and_asks_before_it_closes() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let mut window = Window::new(move |_, _| assert!(!failing.get(), "the window failed"));
    window.app.borrow_mut().run("shape.rectangle", serde_json::json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();

    {
        let mut app = window.app.borrow_mut();
        app.select_tool("selection");
        let view = app.view_info();
        let press = PointerEvent::new(PointerKind::Down, 50.0, 30.0);
        app.canvas.grab = Some(press.pos);
        dispatch(&mut app, &press, view);
        dispatch(&mut app, &PointerEvent::new(PointerKind::Drag, 90.0, 60.0), view);
        assert!(app.session.active().is_some_and(|doc| doc.interaction.is_some()), "the rectangle is being dragged");
    }

    fails.set(true);
    assert_eq!(window.caught_in(4), ["the window failed", "the window failed"], "the content runs twice");
    let error = "Internal error: the window failed (please report this bug)";
    assert_eq!(window.app.borrow().caught.window.as_deref(), Some(error));
    assert!(window.fixture.by_label("Try Again").is_some(), "the window shows the error with Try Again");
    {
        let mut app = window.app.borrow_mut();
        assert!(app.canvas.grab.is_none(), "the canvas has no press");
        assert!(app.session.active().is_some_and(|doc| doc.interaction.is_none()), "no drag holds up a save");
        let lets = |command| gate_lets(&app, &CommandRef::new(command));
        assert!(lets("file.save") && lets("file.close") && lets("app.quit"), "the document can be saved and closed");
        assert!(!lets("edit.clear") && !lets("edit.undo"), "no command edits the document while it does not show");
        // A click of the frame before, which runs as this frame begins.
        let clear = Fired::new(CommandRef::new("edit.clear"), FireSource::Menu, FirePhase::Press, 0.0);
        crate::shortcuts::run_fired(&mut app, window.fixture.ctx(), &clear);
        assert_eq!(app.session.active().map(|doc| doc.selection.objects.len()), Some(1), "a Clear fired before the stop does not run");
        app.status("The disk is full");
    }
    assert_eq!(window.caught_in(1), Vec::<String>::new());
    assert!(window.paints("The disk is full"), "the window shows what became of a save");

    assert_eq!(window.app.borrow_mut().close_decision(), CloseDecision::Hold, "the close waits for the answer");
    assert_eq!(window.caught_in(3), Vec::<String>::new());
    let dialogs = window.app.borrow().dialogs().expect("the window has a dialog host");
    assert!(dialogs.with(|host| host.is_open::<HostedUnsavedChangesDialog>()), "the question is open");
    assert!(window.fixture.by_label("Cancel").is_some(), "the question shows over the error");
    assert!(window.app.borrow().session.active().is_some_and(|doc| doc.is_dirty()), "the document keeps its change");
}
