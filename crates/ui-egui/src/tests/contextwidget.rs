//! Tap and hold on the canvas: on an object in the Touch workspace it opens the Context widget, anywhere else the
//! canvas context menu, and the tool draws and moves nothing.

use craft_geom::Point;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, TouchDeviceId, TouchId, TouchPhase, vec2};
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use super::taskbar::{BAR as TASK_BAR, Rig, on_canvas};
use crate::VectorcraftApp;
use crate::touch::{Source, set_pen_seen, set_source};
use crate::workspaces::{self, ESSENTIALS, TOUCH};

/// The widget's access name.
const WIDGET: &str = "Context Widget";

/// A point of the rectangle [`app`] draws, and one off every object, in the document.
const ON: Point = Point::new(150.0, 150.0);
const OFF: Point = Point::new(350.0, 250.0);

/// Longer than any click, in seconds.
const LONG: f64 = 2.0;

/// An app in `workspace` with one rectangle, not selected.
fn app(workspace: &str) -> (VectorcraftApp, NodeId) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    workspaces::switch(&mut app, workspace).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.none", json!({})).unwrap();
    (app, NodeId(id))
}

fn screen(rig: &mut Rig, p: Point) -> Pos2 {
    rig.fx.settle();
    rig.app().canvas_view().unwrap().to_screen(p)
}

fn touch(finger: u64, phase: TouchPhase, pos: Pos2) -> Event {
    Event::Touch { device_id: TouchDeviceId(1), id: TouchId(finger), phase, pos, force: None }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

fn land(rig: &mut Rig, at: Pos2) {
    rig.fx.frame(vec![touch(0, TouchPhase::Start, at), Event::PointerMoved(at), button(at, true)]);
}

fn lift(rig: &mut Rig, at: Pos2) {
    rig.fx.frame(vec![touch(0, TouchPhase::End, at), button(at, false), Event::PointerGone]);
}

/// Time passes with the finger where it is.
fn wait(rig: &mut Rig, seconds: f64) {
    rig.fx.advance(seconds);
    rig.fx.idle(4);
}

/// A finger lands at `p` and stays; it is still down when this returns.
fn hold(rig: &mut Rig, p: Point) -> Pos2 {
    let at = screen(rig, p);
    land(rig, at);
    wait(rig, LONG);
    at
}

/// What a hold opened: whether the widget shows, and whether the context menu is open.
fn opened(rig: &mut Rig) -> (bool, bool) {
    let widget = rig.target(WIDGET).is_some();
    (widget, rig.app().ui.context_menu_at.is_some())
}

fn selected(rig: &Rig) -> Vec<NodeId> {
    rig.app().session.active().unwrap().selection.objects.clone()
}

/// Whichever tool has the press, a hold on an object in Touch selects it and opens the widget in place of the
/// Contextual Task Bar. The tool's press is dropped: neither the hold nor the lift draws, moves or adds an undo step.
#[test]
fn a_hold_on_an_object_in_touch_opens_the_context_widget() {
    for tool in ["selection", "directSelection", "rectangle", "pencil", "hand"] {
        let (mut app, id) = app(TOUCH);
        app.select_tool(tool);
        on_canvas(&mut app, |rig| {
            let state = |rig: &Rig| {
                let app = rig.app();
                let st = app.session.active().unwrap();
                (st.doc.clone(), st.history.undo.len())
            };
            let (doc, undo) = state(rig);
            let at = hold(rig, ON);
            assert_eq!(opened(rig), (true, false), "{tool}: held");
            assert_eq!(selected(rig), [id], "{tool}: the object is selected");
            assert!(rig.target(TASK_BAR).is_none(), "{tool}: the task bar gives way");
            lift(rig, at);
            assert_eq!(opened(rig), (true, false), "{tool}: the widget stays after the lift");
            let (now, steps) = state(rig);
            assert!(now == doc, "{tool}: the art is as it was");
            assert_eq!(steps, undo, "{tool}: no undo step");
            assert_eq!(rig.app().session.tool_id(), tool);
        });
    }
}

/// Off every object, and in every other workspace, a hold opens the canvas context menu, which stays after the lift.
#[test]
fn a_hold_elsewhere_opens_the_context_menu() {
    for (workspace, p, selects) in [(TOUCH, OFF, false), (ESSENTIALS, ON, true), (ESSENTIALS, OFF, false)] {
        let (mut app, id) = app(workspace);
        app.select_tool("rectangle");
        on_canvas(&mut app, |rig| {
            let at = hold(rig, p);
            assert_eq!(opened(rig), (false, true), "{workspace} {p:?}");
            assert_eq!(selected(rig), if selects { vec![id] } else { vec![] }, "{workspace} {p:?}");
            lift(rig, at);
            assert_eq!(opened(rig), (false, true), "{workspace} {p:?}: after the lift");
            assert_eq!(rig.app().session.active().unwrap().doc.layers[0].children().unwrap().len(), 1, "nothing is drawn");
        });
    }
}

/// A tap, a finger that moved, a second finger, a mouse, Enable Touch Gestures off and a palm once a pen has been seen
/// are no hold.
#[test]
fn other_presses_are_no_hold() {
    let (mut app, _) = app(TOUCH);
    app.select_tool("selection");
    on_canvas(&mut app, |rig| {
        let at = screen(rig, ON);
        land(rig, at);
        lift(rig, at);
        wait(rig, LONG);
        assert_eq!(opened(rig), (false, false), "a tap");

        let away = at + vec2(40.0, 0.0);
        land(rig, at);
        rig.fx.frame(vec![touch(0, TouchPhase::Move, away), Event::PointerMoved(away)]);
        rig.fx.frame(vec![touch(0, TouchPhase::Move, at), Event::PointerMoved(at)]);
        wait(rig, LONG);
        assert_eq!(opened(rig), (false, false), "a drag that came back to where it began");
        lift(rig, at);

        land(rig, at);
        rig.fx.frame(vec![touch(1, TouchPhase::Start, away)]);
        wait(rig, LONG);
        assert_eq!(opened(rig), (false, false), "two fingers");
        rig.fx.frame(vec![touch(1, TouchPhase::End, away)]);
        lift(rig, at);

        rig.fx.frame(vec![Event::PointerMoved(at), button(at, true)]);
        wait(rig, LONG);
        assert_eq!(opened(rig), (false, false), "a mouse");
        rig.fx.frame(vec![button(at, false)]);

        rig.app().session.prefs.touch_gestures = false;
        let at = hold(rig, ON);
        assert_eq!(opened(rig), (false, false), "Enable Touch Gestures off");
        lift(rig, at);
        rig.app().session.prefs.touch_gestures = true;

        for tool in ["twirl", "zoom"] {
            rig.app().select_tool(tool);
            let at = hold(rig, ON);
            assert_eq!(opened(rig), (false, false), "{tool} works while it is held still");
            lift(rig, at);
        }
        rig.app().select_tool("selection");

        set_source(Source::Pen);
        set_source(Source::Finger);
        let at = hold(rig, ON);
        let palm = opened(rig);
        lift(rig, at);
        set_pen_seen(false);
        set_source(Source::Mouse);
        assert_eq!(palm, (false, false), "a palm beside a pen");
    });
}

/// A tool that goes on from an earlier press, or whose press already edited the art, keeps a press that is held still: the
/// Pen adds its anchor to the path it draws, and Delete Anchor Point has deleted its anchor.
#[test]
fn a_tool_at_work_keeps_a_held_press() {
    let (mut app, id) = app(TOUCH);
    app.select_tool("pen");
    on_canvas(&mut app, |rig| {
        for p in [Point::new(250.0, 50.0), Point::new(300.0, 80.0)] {
            let at = screen(rig, p);
            land(rig, at);
            lift(rig, at);
        }
        let drawn = selected(rig);
        let at = hold(rig, ON);
        assert_eq!(opened(rig), (false, false), "the Pen");
        lift(rig, at);
        assert_eq!(selected(rig), drawn, "the path goes on");

        rig.app().select_tool("dimension");
        let at = screen(rig, Point::new(350.0, 200.0));
        land(rig, at);
        lift(rig, at);
        assert!(rig.app().session.tool_busy(), "the Dimension tool has its first point");
        let at = hold(rig, ON);
        assert_eq!(opened(rig), (false, false), "the Dimension tool's second point");
        lift(rig, at);

        let anchors = |rig: &Rig| rig.app().session.active().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.len();
        rig.app().select_tool("deleteAnchor");
        rig.app().run("select.set", json!({"ids": [id.0]})).unwrap();
        let at = hold(rig, Point::new(100.0, 100.0));
        assert_eq!((anchors(rig), opened(rig)), (3, (false, false)), "Delete Anchor Point");
        lift(rig, at);
        assert_eq!(anchors(rig), 3);
    });
}

/// Neither Presentation Mode nor a dialog that opened while the finger was down gives way to a hold.
#[test]
fn a_hold_opens_nothing_in_presentation_mode_or_under_a_dialog() {
    let (mut app, _) = app(TOUCH);
    app.select_tool("selection");
    on_canvas(&mut app, |rig| {
        let at = screen(rig, ON);
        rig.app().ui.screen_mode = 3;
        land(rig, at);
        wait(rig, LONG);
        lift(rig, at);
        rig.app().ui.screen_mode = 0;
        assert_eq!(opened(rig), (false, false), "Presentation Mode");

        rig.app().run("select.all", json!({})).unwrap();
        let at = screen(rig, ON);
        land(rig, at);
        crate::menus::invoke(&mut rig.app(), "object.transformEach", json!({}));
        assert!(rig.app().any_dialog_open());
        wait(rig, LONG);
        assert_eq!(opened(rig), (false, false), "a dialog");
    });
}

/// Presentation Mode that begins between the pass that drops a held press and the one that reports its end drops the
/// hold: nothing opens and nothing is selected after the mode ends. The Rectangle tool has the press: unlike the
/// Selection tool, it selects no object as the finger lands.
#[test]
fn a_hold_interrupted_by_presentation_mode_opens_nothing_after_it() {
    let (mut app, _) = app(TOUCH);
    app.select_tool("rectangle");
    on_canvas(&mut app, |rig| {
        let at = screen(rig, ON);
        land(rig, at);
        assert_eq!(selected(rig), [], "the press alone selects nothing");
        rig.fx.advance(LONG);
        for _ in 0..4 {
            if !rig.app().canvas.touch_hold.waits() {
                rig.fx.idle(1);
            }
        }
        assert!(rig.app().canvas.touch_hold.waits(), "the hold has dropped the press");
        rig.app().ui.screen_mode = 3;
        rig.fx.idle(4);
        lift(rig, at);
        rig.app().ui.screen_mode = 0;
        assert_eq!(opened(rig), (false, false));
        assert_eq!(selected(rig), []);
    });
}

/// Each button runs its command on the object and closes the widget, which offers only what fits the selection: Group
/// and Ungroup are left out for one plain object, Group shows for several and Ungroup for a group.
#[test]
fn the_widgets_buttons_run_their_commands() {
    let (mut app, id) = app(TOUCH);
    app.select_tool("selection");
    on_canvas(&mut app, |rig| {
        let count = |rig: &Rig| rig.app().session.active().unwrap().doc.layers[0].children().unwrap().len();
        let at = hold(rig, ON);
        lift(rig, at);
        for name in ["Cut", "Copy", "Duplicate", "Lock", "Delete", "More Options"] {
            assert!(rig.target(name).is_some(), "{name}");
        }
        for name in ["Group", "Ungroup"] {
            assert!(rig.target(name).is_none(), "{name} does not fit one path");
        }
        rig.click("Duplicate");
        assert_eq!((count(rig), rig.target(WIDGET).is_some()), (2, false));

        // A hold on one of several selected objects keeps them selected.
        rig.app().run("select.all", json!({})).unwrap();
        let at = hold(rig, ON);
        lift(rig, at);
        assert_eq!(selected(rig).len(), 2);
        assert!(rig.target("Ungroup").is_none());
        rig.click("Group");
        assert_eq!((count(rig), rig.target(WIDGET).is_some()), (1, false));
        let at = hold(rig, ON);
        lift(rig, at);
        assert!(rig.target("Group").is_none());
        rig.click("Ungroup");
        assert_eq!(count(rig), 2);

        rig.app().run("select.all", json!({})).unwrap();
        let at = hold(rig, ON);
        lift(rig, at);
        rig.click("Lock");
        assert!(rig.app().session.active().unwrap().doc.node(id).unwrap().locked);
        // Nothing under the finger can be selected now, so a hold opens the context menu, which offers Unlock.
        hold(rig, ON);
        assert_eq!(opened(rig), (false, true));
    });
}

/// More Options opens the canvas context menu; Escape, a press on the canvas, an edit and a change of tool or selection,
/// that of the object's anchors included, close it.
#[test]
fn the_widget_closes() {
    let (mut app, id) = app(TOUCH);
    app.select_tool("selection");
    on_canvas(&mut app, |rig| {
        let open = |rig: &mut Rig| {
            let at = hold(rig, ON);
            lift(rig, at);
            assert_eq!(opened(rig), (true, false));
        };
        open(rig);
        rig.app().select_tool("ellipse");
        assert_eq!(opened(rig), (false, false), "another tool");
        rig.app().select_tool("selection");

        open(rig);
        rig.app().run("object.move", json!({"dx": 2, "dy": 0})).unwrap();
        assert_eq!(opened(rig), (false, false), "the object moved");

        open(rig);
        rig.app().run("select.anchors", json!({"id": id.0, "anchors": [[0, 0]]})).unwrap();
        assert_eq!(selected(rig), [id], "the same object");
        assert_eq!(opened(rig), (false, false), "one of the object's anchors is selected");
        rig.app().run("select.none", json!({})).unwrap();

        open(rig);
        rig.fx.key(Key::Escape, Modifiers::NONE);
        assert_eq!(opened(rig), (false, false), "Escape");

        open(rig);
        let off = screen(rig, OFF);
        rig.fx.click_at(off);
        assert_eq!(opened(rig), (false, false), "a press on the canvas");

        open(rig);
        rig.click("More Options");
        assert_eq!(opened(rig), (false, true), "More Options");
    });
}
