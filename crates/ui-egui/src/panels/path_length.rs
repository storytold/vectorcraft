//! Path Length panel: the length the selected paths have together, and a field that scales the
//! selection to an entered length (`object.setLength`).

use craft::behavior::{EditEvent, GestureId};
use craft::theme::variant::Tone;
use craft::ui::contract::{Bind, Politeness, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::Field;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::text::NumberField;
use egui::{IdSalt, Ui};
use serde_json::json;
use vectorcraft_engine::ShownDocument;

use super::transform;
use crate::VectorcraftApp;
use crate::canvas::general_lengths;
use crate::edits::settle_other_preview;

/// The panel's id (`window.panel {panel: "pathLength"}`).
pub const ID: &str = "pathLength";

/// What the panel remembers between frames.
#[derive(Clone, Debug, Default)]
pub struct PathLengthUi {
    draft: Option<Draft>,
}

/// A length being typed and not entered yet.
#[derive(Clone, Copy, Debug)]
struct Draft {
    /// The field's edit it belongs to.
    id: GestureId,
    /// What was selected while it was typed ([`transform::selection_target`]).
    target: IdSalt,
    length: f64,
    /// The panel was drawn since [`drop_unshown_draft`] last ran.
    shown: bool,
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.active().is_none() {
        super::empty_state(ui, "ruler", tl!("No document"), tl!("Open a document to see the length of its paths."));
        return;
    }
    let length = app.session.selection_path_length();
    let (lengths, target) = (general_lengths(app), transform::selection_target(app));
    let mut edit = None;
    Field::new(tl!("Length")).enabled(length.is_ok()).show(ui, |ui, _| {
        let field = NumberField::length(tl!("Length"), Bind::given(length.as_ref().ok().copied()), lengths)
            .enabled(length.is_ok())
            .edit_target(target)
            .show(ui);
        edit = Some(field.edit);
    });
    // Only a field with the focus still holds what was typed into it.
    if ui.memory(|memory| memory.focused().is_none()) {
        app.ui.path_length_panel.draft = None;
    }
    if let Some(draft) = &mut app.ui.path_length_panel.draft {
        draft.shown = true;
    }
    for event in edit.iter().flat_map(|edit| edit.events.iter()) {
        apply(app, event, target);
    }
    if let Err(why) = &length {
        Notice::new(Tone::Neutral, tl!(why).to_owned()).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
    }
}

/// Runs an entered value once, and keeps one being typed for a press on the canvas ([`commit_draft`]).
fn apply(app: &mut VectorcraftApp, event: &EditEvent<Option<f64>>, target: IdSalt) {
    let (id, entered) = match event {
        EditEvent::Update { id, value, .. } => {
            app.ui.path_length_panel.draft = value.map(|length| Draft { id: *id, target, length, shown: true });
            return;
        }
        EditEvent::Commit { id, after, .. } => (Some(*id), *after),
        EditEvent::Set { after, .. } => (None, *after),
        EditEvent::Cancel { id, .. } => (Some(*id), None),
        _ => return,
    };
    app.ui.path_length_panel.draft = None;
    // The canvas press that ended this edit ran its value already.
    if id.is_some_and(|id| app.settled_previews.remove(&id)) {
        return;
    }
    if let Some(length) = entered {
        settle_other_preview(app, id.as_ref());
        set_length(app, length);
    }
}

/// Runs the length being typed on the paths it was typed for, before a press on the canvas can select others. The
/// field's own commit after it is ignored. Gives the document as the canvas showed it before, when it ran one.
pub(crate) fn commit_draft(app: &mut VectorcraftApp) -> Option<ShownDocument> {
    if let Some(draft) = app.ui.path_length_panel.draft.take()
        && crate::panel_docking::panel_body_shown(app, ID)
        && draft.target == transform::selection_target(app)
    {
        let shown = app.session.shown_document();
        app.settled_previews.insert(draft.id);
        set_length(app, draft.length);
        return shown;
    }
    None
}

/// Forgets a draft whose panel was not drawn in the pass that ends: its field is gone, and the edit with it.
pub(crate) fn drop_unshown_draft(app: &mut VectorcraftApp) {
    let draft = &mut app.ui.path_length_panel.draft;
    if draft.as_mut().is_some_and(|draft| !std::mem::take(&mut draft.shown)) {
        *draft = None;
    }
}

/// Applies the entered length about the shared Transform reference point and reports a refusal.
fn set_length(app: &mut VectorcraftApp, value: f64) {
    let origin = transform::reference_origin(app);
    let params = transform::on_canvas(app, json!({"length": value, "origin": origin}));
    if let Err(error) = app.run("object.setLength", params) {
        app.ui.status = error;
    }
}

#[cfg(test)]
mod tests {
    use craft::behavior::Mixed;
    use craft::ui::contract::Role;
    use craft_geom::{PathData, Point, Rect, Vec2};
    use egui::{Key, Modifiers};
    use vectorcraft_doc::{NodeId, NodeKind, TextObject};
    use vectorcraft_engine::Session;
    use vectorcraft_tools::blendwidget::{BlendControl, BlendWidget};
    use vectorcraft_tools::objects_on_path::Widgets;
    use vectorcraft_tools::text::{Port, port_centre};
    use vectorcraft_tools::{Cursor, Mods, Overlay};

    use super::*;
    use crate::tests::panel_harness::Panel;

    /// The panel over a new document measured in points, with a 60 by 40 pt rectangle selected.
    fn panel() -> (Panel, NodeId) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("document.setUnits", json!({"units": "pt"})).unwrap();
        let made = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 40})).unwrap();
        (Panel::new(app, show), NodeId(made["id"].as_u64().unwrap()))
    }

    fn bounds(panel: &Panel, id: NodeId) -> Rect {
        panel.app().session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
    }

    /// The number the field shows, and whether it takes input.
    fn field(panel: &Panel) -> (Option<String>, bool) {
        (panel.value_role("Length", Role::SPIN_BUTTON), panel.enabled_role("Length", Role::SPIN_BUTTON))
    }

    fn undo_steps(panel: &Panel) -> usize {
        panel.app().session.active().unwrap().history.undo.len()
    }

    #[test]
    fn a_typed_length_scales_the_selection_about_the_shared_reference_point_in_one_undo_step() {
        let (mut panel, id) = panel();
        assert_eq!(field(&panel), (Some("200 pt".into()), true));
        panel.app().ui.transform_panel.reference_point = 0;
        let steps = undo_steps(&panel);
        let before = bounds(&panel, id);
        panel.focus("Length");
        panel.key(Key::A, Modifiers::COMMAND);
        for digit in ["5", "0", "0"] {
            panel.type_text(digit);
            assert_eq!((bounds(&panel, id), undo_steps(&panel)), (before, steps));
        }
        panel.key(Key::Enter, Modifiers::NONE);
        let b = bounds(&panel, id);
        assert!((b.x0 - 100.0).abs() < 1e-6 && (b.y0 - 100.0).abs() < 1e-6, "the top left corner stays: {b:?}");
        assert!((b.width() - 150.0).abs() < 1e-6 && (b.height() - 100.0).abs() < 1e-6, "{b:?}");
        assert_eq!(undo_steps(&panel), steps + 1);
        panel.frame();
        assert_eq!(field(&panel), (Some("500 pt".into()), true));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(bounds(&panel, id), Rect::new(100.0, 100.0, 160.0, 140.0));
    }

    #[test]
    fn the_field_reads_and_takes_the_documents_unit() {
        let (mut panel, id) = panel();
        panel.app().run("document.setUnits", json!({"units": "in"})).unwrap();
        panel.type_into("Length", "10");
        let b = bounds(&panel, id);
        assert!((2.0 * (b.width() + b.height()) - 720.0).abs() < 1e-3, "10 inches: {b:?}");
    }

    /// A length that is refused leaves the art and the history alone and says why in the status bar.
    #[test]
    fn a_zero_is_refused_with_a_message() {
        let (mut panel, id) = panel();
        let (before, steps) = (bounds(&panel, id), undo_steps(&panel));
        let status = panel.app().ui.status.clone();
        panel.focus("Length");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("0");
        assert_eq!(panel.app().ui.status, status);
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!((bounds(&panel, id), undo_steps(&panel)), (before, steps));
        assert!(panel.app().ui.status.contains("0.01 pt or more"), "{}", panel.app().ui.status);
    }

    #[test]
    fn a_pixel_aligned_square_accepts_420_typed_one_digit_at_a_time() {
        let (mut panel, _) = panel();
        panel.app().run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        panel.app().run("paint.setStroke", json!({"none": true})).unwrap();
        panel.app().run("object.setPixelAligned", json!({"on": true})).unwrap();
        panel.app().ui.transform_panel.reference_point = 0;
        let steps = undo_steps(&panel);
        panel.focus("Length");
        panel.key(Key::A, Modifiers::COMMAND);
        for digit in ["4", "2", "0"] {
            panel.type_text(digit);
            assert_eq!(panel.app().session.selection_path_length().unwrap(), 40.0);
            assert_eq!(undo_steps(&panel), steps);
        }
        panel.key(Key::Enter, Modifiers::NONE);

        let length = panel.app().session.selection_path_length().unwrap();
        assert!((length - 420.0).abs() < 1e-6, "{length}");
        assert_eq!(undo_steps(&panel), steps + 1);
    }

    /// A press on the canvas ends the typing: the value goes to the paths it was typed for, once, before the press
    /// selects anything, and a refusal is shown.
    #[test]
    fn a_canvas_press_enters_the_typed_length_for_the_paths_it_was_typed_for() {
        for (typed, length) in [("500", 500.0), ("0", 200.0)] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            app.run("document.setUnits", json!({"units": "pt"})).unwrap();
            let other = NodeId(app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
            let id = NodeId(app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
            app.run("window.panel", json!({"panel": "Path Length"})).unwrap();
            let mut panel = Panel::new(app, show);
            let (steps, small) = (undo_steps(&panel), bounds(&panel, other));
            panel.focus("Length");
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(typed);
            commit_draft(&mut panel.app());
            panel.app().session.select(|_, sel| sel.set([other])).unwrap();
            panel.frame();
            panel.key(Key::Enter, Modifiers::NONE);
            let b = bounds(&panel, id);
            assert!((2.0 * (b.width() + b.height()) - length).abs() < 1e-6, "{typed}: {b:?}");
            assert_eq!(bounds(&panel, other), small, "{typed}");
            assert_eq!(undo_steps(&panel), steps + usize::from(length != 200.0), "{typed}");
            let refused = panel.app().ui.status.contains("0.01 pt or more");
            assert_eq!(refused, typed == "0", "{}", panel.app().ui.status);
        }
    }

    #[test]
    fn a_real_canvas_press_commits_the_draft_and_ignores_its_late_commit() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        // The press on this one is outside the rotate zone around the corners of the other's scaled box, at (55, 70).
        let other = NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let id = NodeId(app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
        app.run("window.panel", json!({"panel": "Path Length"})).unwrap();
        app.select_tool("selection");
        let mut panel = Panel::new(app, crate::canvas::show);
        let press = panel.app().canvas_view().unwrap().to_screen(craft_geom::Point::new(20.0, 20.0));
        let (steps, small) = (undo_steps(&panel), bounds(&panel, other));
        let gesture = GestureId::new(1);
        {
            let mut app = panel.app();
            let target = transform::selection_target(&mut app);
            apply(&mut app, &EditEvent::update(gesture, Some(500.0)), target);
        }
        panel.press_at_next_frame(press);
        let scaled = bounds(&panel, id);
        assert!((2.0 * (scaled.width() + scaled.height()) - 500.0).abs() < 1e-6, "{scaled:?}");
        panel.release();
        {
            let mut app = panel.app();
            assert_eq!(app.session.active().unwrap().selection.objects, vec![other]);
            let target = transform::selection_target(&mut app);
            apply(&mut app, &EditEvent::commit(gesture, Mixed::Same(Some(200.0)), Some(500.0)), target);
        }
        assert_eq!(bounds(&panel, other), small);
        assert_eq!(undo_steps(&panel), steps + 1);
    }

    /// The press is aimed at an object that the resized path's rotate zone reaches only once the length is entered. It
    /// selects that object instead of turning the path.
    #[test]
    fn a_real_canvas_press_is_made_on_the_art_shown_before_the_typed_length() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let other = NodeId(app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 54, "height": 69})).unwrap()["id"].as_u64().unwrap());
        let id = NodeId(app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
        app.run("window.panel", json!({"panel": "Path Length"})).unwrap();
        app.select_tool("selection");
        app.ui.transform_panel.reference_point = 4;
        let mut panel = Panel::new(app, crate::canvas::show);
        // The path's top left corner is at (55, 70) once it is 500 pt long.
        let press = panel.app().canvas_view().unwrap().to_screen(craft_geom::Point::new(55.0, 70.0)) - egui::vec2(9.0, 9.0);
        let (steps, small) = (undo_steps(&panel), bounds(&panel, other));
        {
            let mut app = panel.app();
            let target = transform::selection_target(&mut app);
            apply(&mut app, &EditEvent::update(GestureId::new(1), Some(500.0)), target);
        }
        panel.press_at_next_frame(press);
        assert_eq!(panel.app().session.active().unwrap().selection.objects, vec![other], "the press selects the object under it");
        assert!(!panel.app().session.in_interaction(), "the press turns nothing");
        panel.release();
        let scaled = bounds(&panel, id);
        assert!((scaled.x0 - 55.0).abs() < 1e-6 && (scaled.y0 - 70.0).abs() < 1e-6, "{scaled:?}");
        assert!((2.0 * (scaled.width() + scaled.height()) - 500.0).abs() < 1e-6, "{scaled:?}");
        assert_eq!(bounds(&panel, other), small);
        assert_eq!(undo_steps(&panel), steps + 1);
    }

    fn made(app: &mut VectorcraftApp, command: &str, params: serde_json::Value) -> NodeId {
        NodeId(app.run(command, params).unwrap()["id"].as_u64().unwrap())
    }

    fn node(app: &VectorcraftApp, id: NodeId) -> &vectorcraft_doc::Node {
        app.session.active().unwrap().doc.node(id).unwrap()
    }

    /// The canvas over a 400 by 400 pt document that `build` draws in, with `tool`, nothing to snap to and the center of
    /// the selection as the reference point. Gives what `build` gives as well.
    fn canvas(tool: &str, build: impl FnOnce(&mut VectorcraftApp) -> NodeId) -> (Panel, NodeId) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let id = build(&mut app);
        app.run("window.panel", json!({"panel": "Path Length"})).unwrap();
        app.select_tool(tool);
        app.ui.transform_panel.reference_point = 4;
        let view = &mut app.ui.view;
        (view.smart_guides, view.snap_to_point, view.corner_widgets) = (false, false, false);
        (Panel::new(app, crate::canvas::show), id)
    }

    /// Types twice the length the selection has, without entering it.
    fn type_twice_the_length(panel: &Panel) {
        let mut app = panel.app();
        let length = app.session.selection_path_length().unwrap() * 2.0;
        let target = transform::selection_target(&mut app);
        apply(&mut app, &EditEvent::update(GestureId::new(1), Some(length)), target);
    }

    fn on_screen(panel: &Panel, at: Point) -> egui::Pos2 {
        panel.app().canvas_view().unwrap().to_screen(at)
    }

    /// Presses at `from` in the next frame and moves the pointer by `by`, keeping the button down.
    fn press_and_move(panel: &mut Panel, from: Point, by: Vec2) {
        let (press, to) = (on_screen(panel, from), on_screen(panel, from + by));
        panel.press_at_next_frame(press);
        panel.frame_with(vec![egui::Event::PointerMoved(to)]);
    }

    /// A widget or point of the object it is given, dragged with the pointer.
    struct Drag {
        what: &'static str,
        tool: &'static str,
        build: fn(&mut VectorcraftApp) -> NodeId,
        /// A point clicked before the length is typed.
        click: Option<Point>,
        /// Where the press goes: on the widget as the document has it.
        at: fn(&VectorcraftApp, NodeId) -> Point,
        by: Vec2,
        /// What the drag changes.
        read: fn(&VectorcraftApp, NodeId) -> Vec<f64>,
        /// The drag shows a value next to the pointer.
        readout: bool,
    }

    /// The press of `drag` enters a length twice the selection's, on the widget where the canvas shows it. The drag then
    /// does what it does when the length was entered before and the press is on the widget where the resized art has it.
    ///
    /// The assertion "as when the length was entered first" fails when the press looks for the widget on the resized art,
    /// where it is no longer under the pointer, or when the drag counts the pointer's positions from the widget's old
    /// place.
    #[track_caller]
    fn assert_the_press_takes_what_it_shows(drag: &Drag) {
        let what = drag.what;
        let start = || {
            let (mut panel, id) = canvas(drag.tool, drag.build);
            if let Some(at) = drag.click {
                let at = on_screen(&panel, at);
                panel.click_at(at);
            }
            let shown = (drag.at)(&panel.app(), id);
            type_twice_the_length(&panel);
            (panel, id, shown)
        };
        let (mut first, id, shown) = start();
        commit_draft(&mut first.app());
        first.frame();
        let resized = (drag.at)(&first.app(), id);
        let moved = on_screen(&first, shown).distance(on_screen(&first, resized));
        assert!(moved > 10.0, "{what}: the length leaves it under the press, {moved} px away");
        let before = (drag.read)(&first.app(), id);
        press_and_move(&mut first, resized, drag.by);
        first.release();
        let want = (drag.read)(&first.app(), id);
        let same = |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-2);
        assert!(!same(&want, &before), "{what}: the drag changes nothing: {want:?}");

        let (mut panel, id, shown) = start();
        let steps = undo_steps(&panel);
        press_and_move(&mut panel, shown, drag.by);
        if drag.readout {
            let mut app = panel.app();
            let view = app.view_info();
            let readouts = app.session.overlays(view).into_iter().filter_map(|o| if let Overlay::Measure { p, .. } = o { Some(p) } else { None });
            let readouts: Vec<Point> = readouts.collect();
            let pointer = shown + drag.by;
            assert!(
                readouts.len() == 1 && readouts[0].distance(pointer) < 1e-2,
                "{what}: the readout is by the pointer at {pointer:?}: {readouts:?}"
            );
        }
        panel.release();
        let got = (drag.read)(&panel.app(), id);
        assert!(same(&got, &want), "{what}: {got:?}, as when the length was entered first: {want:?}");
        assert_eq!(undo_steps(&panel), steps + 2, "{what}: the length and the drag are a step each");
    }

    /// Three squares on a line, 30 pt apart from 10 pt on.
    fn squares_on_a_line(app: &mut VectorcraftApp) -> NodeId {
        let squares = [0, 40, 80].map(|x| made(app, "shape.rectangle", json!({"x": 150 + x, "y": 100, "width": 20, "height": 20})).0);
        let line = made(app, "shape.line", json!({"x1": 150, "y1": 200, "x2": 250, "y2": 200}));
        let group = made(app, "object.objectsOnPath.attach", json!({"path": line.0, "ids": squares}));
        app.run("object.objectsOnPath.options", json!({"ids": [group.0], "spacing": 30, "start": 10})).unwrap();
        app.run("select.set", json!({"ids": [group.0]})).unwrap();
        group
    }

    /// What the widgets of a group of [`squares_on_a_line`] set: the angle, the start, the distance and the order.
    fn on_the_line(app: &VectorcraftApp, group: NodeId) -> Vec<f64> {
        let on_path = node(app, group).extras().objects_on_path.as_deref().unwrap();
        let values = [on_path.rotate, on_path.start, on_path.spacing.unwrap()];
        values.into_iter().chain(on_path.members.iter().map(|member| member.id.0 as f64)).collect()
    }

    fn widgets(app: &VectorcraftApp) -> Widgets {
        let st = app.session.active().unwrap();
        Widgets::of(&st.doc, &st.selection, app.view_info().zoom)
    }

    #[test]
    fn a_canvas_press_that_enters_a_length_drags_the_objects_on_path_widgets() {
        let drag = |what, at: fn(&VectorcraftApp, NodeId) -> Point, by, readout| Drag {
            what,
            tool: "selection",
            build: squares_on_a_line,
            click: None,
            at,
            by,
            read: on_the_line,
            readout,
        };
        for drag in [
            drag("Rotate All", |app, _| widgets(app).rotate_all.unwrap().at, Vec2::new(30.0, 10.0), true),
            drag("Space", |app, _| widgets(app).space.unwrap().at, Vec2::new(-30.0, 0.0), true),
            drag("Move All", |app, _| widgets(app).move_all.unwrap().at, Vec2::new(20.0, 0.0), true),
            drag("Select/Move", |app, _| widgets(app).members[0].at, Vec2::new(70.0, 0.0), false),
        ] {
            assert_the_press_takes_what_it_shows(&drag);
        }
    }

    /// Type on the open path `d`, selected with a square that has a length to set.
    fn type_on(app: &mut VectorcraftApp, d: &str) -> NodeId {
        let path = made(app, "path.create", json!({"d": d}));
        let text = made(app, "text.createInPath", json!({"path": path.0, "mode": "onPath", "text": "Slide", "size": 12, "at": [140, 210]}));
        let square = made(app, "shape.rectangle", json!({"x": 180, "y": 240, "width": 40, "height": 40}));
        app.run("select.set", json!({"ids": [text.0, square.0]})).unwrap();
        text
    }

    fn text(app: &VectorcraftApp, id: NodeId) -> &TextObject {
        let NodeKind::Text(text) = &node(app, id).kind else { panic!("type") };
        text
    }

    #[test]
    fn a_canvas_press_that_enters_a_length_drags_the_end_bracket_and_a_handle_of_type_on_a_path() {
        assert_the_press_takes_what_it_shows(&Drag {
            what: "the end bracket",
            tool: "selection",
            build: |app| type_on(app, "M140 200 L260 200"),
            click: None,
            at: |app, id| text(app, id).type_path().unwrap().subpaths[0].anchors[1].p,
            by: Vec2::new(-40.0, 0.0),
            read: |app, id| {
                let (start, end) = text(app, id).kind.path_span().unwrap();
                vec![start, end]
            },
            readout: false,
        });
        assert_the_press_takes_what_it_shows(&Drag {
            what: "a direction handle",
            tool: "directSelection",
            build: |app| type_on(app, "M140 200 C140 120 260 120 260 200"),
            click: None,
            at: |app, id| text(app, id).type_path().unwrap().subpaths[0].anchors[0].h_out,
            by: Vec2::new(20.0, 10.0),
            read: |app, id| anchor_points(&text(app, id).type_path().unwrap()),
            readout: false,
        });
    }

    /// The anchors of `path` with their handle ends, as numbers.
    fn anchor_points(path: &PathData) -> Vec<f64> {
        path.anchors().flat_map(|(_, _, a)| [a.p, a.h_in, a.h_out]).flat_map(|p| [p.x, p.y]).collect()
    }

    #[test]
    fn a_canvas_press_that_enters_a_length_drags_a_mesh_point() {
        fn points(app: &VectorcraftApp, id: NodeId) -> Vec<Point> {
            let NodeKind::Mesh(mesh) = &node(app, id).kind else { panic!("a mesh") };
            mesh.points.iter().map(|point| point.p).collect()
        }
        assert_the_press_takes_what_it_shows(&Drag {
            what: "a mesh point",
            tool: "directSelection",
            build: |app| {
                let mesh = made(app, "shape.rectangle", json!({"x": 120, "y": 120, "width": 60, "height": 60}));
                app.run("object.mesh.create", json!({"ids": [mesh.0], "rows": 1, "cols": 1})).unwrap();
                let square = made(app, "shape.rectangle", json!({"x": 220, "y": 220, "width": 40, "height": 40}));
                app.run("select.set", json!({"ids": [mesh.0, square.0]})).unwrap();
                mesh
            },
            click: None,
            at: |app, id| points(app, id)[0],
            by: Vec2::new(15.0, 10.0),
            read: |app, id| points(app, id).iter().flat_map(|p| [p.x, p.y]).collect(),
            readout: false,
        });
    }

    /// A selected blend of two squares whose spine goes down to a smooth point at (200, 250), halfway along it.
    fn blend(app: &mut VectorcraftApp) -> NodeId {
        let keys = [90, 290].map(|x| made(app, "shape.rectangle", json!({"x": x, "y": 140, "width": 20, "height": 20})).0);
        let blend = made(app, "object.blend.make", json!({"ids": keys, "steps": 1}));
        app.run("object.blend.spine.addAnchor", json!({"id": blend.0, "x": 200, "y": 150})).unwrap();
        app.run("object.blend.spine.moveAnchor", json!({"id": blend.0, "anchor": 1, "x": 200, "y": 250})).unwrap();
        app.run("object.blend.spine.convertAnchor", json!({"id": blend.0, "anchor": 1, "to": "smooth", "x": 240, "y": 250})).unwrap();
        app.run("select.set", json!({"ids": [blend.0]})).unwrap();
        blend
    }

    /// The widgets beside the middle of the spine keep their distance from it on screen, so the length moves them with it.
    #[test]
    fn a_canvas_press_that_enters_a_length_drags_a_blends_own_widgets() {
        fn widget(app: &VectorcraftApp, control: BlendControl) -> Point {
            let st = app.session.active().unwrap();
            let widgets = BlendWidget::of(&st.doc, &st.selection, app.view_info().zoom, Vec2::new(0.0, -1.0));
            widgets.iter().find(|widget| widget.control == control).unwrap().at
        }
        let drag = |what, at: fn(&VectorcraftApp, NodeId) -> Point| Drag {
            what,
            tool: "selection",
            build: blend,
            click: None,
            at,
            by: Vec2::new(40.0, 0.0),
            read: |app, id| {
                let NodeKind::Blend { spec, .. } = &node(app, id).kind else { panic!("a blend") };
                vec![spec.color_shift, spec.ease.ramp]
            },
            readout: true,
        };
        assert_the_press_takes_what_it_shows(&drag("the color shift widget", |app, _| widget(app, BlendControl::Appearance)));
        assert_the_press_takes_what_it_shows(&drag("the easing widget", |app, _| widget(app, BlendControl::Easing)));
    }

    #[test]
    fn a_canvas_press_that_enters_a_length_drags_a_point_and_a_handle_of_a_blend_spine() {
        fn spine(app: &VectorcraftApp, id: NodeId) -> PathData {
            let NodeKind::Blend { children, spec } = &node(app, id).kind else { panic!("a blend") };
            vectorcraft_doc::live::blend_spine(children, spec).unwrap().0
        }
        let drag = |what, click, at: fn(&VectorcraftApp, NodeId) -> Point, by| Drag {
            what,
            tool: "directSelection",
            build: blend,
            click,
            at,
            by,
            read: |app, id| anchor_points(&spine(app, id)),
            readout: false,
        };
        assert_the_press_takes_what_it_shows(&drag("a spine point", None, |app, id| spine(app, id).subpaths[0].anchors[1].p, Vec2::new(20.0, 15.0)));
        // A click on the point shows its handles.
        let point = Some(Point::new(200.0, 250.0));
        assert_the_press_takes_what_it_shows(&drag(
            "a spine handle",
            point,
            |app, id| spine(app, id).subpaths[0].anchors[1].h_out,
            Vec2::new(10.0, 20.0),
        ));
    }

    #[test]
    fn a_canvas_press_that_enters_a_length_drags_a_selected_ruler_guide() {
        fn guide(app: &VectorcraftApp) -> f64 {
            app.session.active().unwrap().doc.ruler_guides()[0].pos
        }
        assert_the_press_takes_what_it_shows(&Drag {
            what: "a ruler guide",
            tool: "selection",
            build: |app| {
                let square = made(app, "shape.rectangle", json!({"x": 180, "y": 180, "width": 40, "height": 40}));
                app.run("guide.add", json!({"vertical": true, "pos": 130})).unwrap();
                app.run("select.set", json!({"ids": [square.0]})).unwrap();
                app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
                square
            },
            click: None,
            at: |app, _| Point::new(guide(app), 20.0),
            by: Vec2::new(30.0, 0.0),
            read: |app, _| vec![guide(app)],
            readout: false,
        });
    }

    /// The text of a frame, loaded by a click on its out port, goes where the canvas showed the press: into the rectangle
    /// there, or into a new frame on empty canvas. The square selected with the frame covers both points once it is twice
    /// as large, so a press that looks for the target on the resized art threads the text into the square.
    #[test]
    fn a_canvas_press_that_enters_a_length_threads_loaded_text_into_what_it_shows() {
        for (press, into_the_target) in [(Point::new(60.0, 90.0), true), (Point::new(100.0, 90.0), false)] {
            let mut ids = (NodeId(0), NodeId(0));
            let (mut panel, frame) = canvas("selection", |app| {
                let target = made(app, "shape.rectangle", json!({"x": 40, "y": 70, "width": 40, "height": 40}));
                let area = json!({"width": 100, "height": 40});
                let long = "Words that fill more than the frame holds. ".repeat(20);
                let frame = made(app, "text.create", json!({"x": 200, "y": 200, "text": long, "size": 20, "area": area}));
                let square = made(app, "shape.rectangle", json!({"x": 120, "y": 120, "width": 60, "height": 60}));
                app.run("select.set", json!({"ids": [frame.0, square.0]})).unwrap();
                ids = (target, square);
                frame
            });
            let (target, square) = ids;
            let port = {
                let app = panel.app();
                port_centre(text(&app, frame), Port::Out, 1.0 / app.view_info().zoom).unwrap()
            };
            let port = on_screen(&panel, port);
            panel.click_at(port);
            type_twice_the_length(&panel);
            let at = on_screen(&panel, press);
            panel.press_at_next_frame(at);
            let covered = bounds(&panel, square);
            assert!(covered.contains(press), "the resized square is under the press: {covered:?}");
            let cursor = {
                let mut app = panel.app();
                let view = app.view_info();
                app.session.cursor(press, Mods::default(), view)
            };
            assert_eq!(cursor, if into_the_target { Cursor::LoadedTextLink } else { Cursor::LoadedText }, "{press:?}");
            panel.release();
            let app = panel.app();
            let threads = &app.session.active().unwrap().doc.text_threads;
            assert_eq!(threads.len(), 1, "{threads:?}");
            assert_eq!(threads[0][0], frame);
            assert_eq!(threads[0][1] == target, into_the_target, "{press:?}: {threads:?}");
            assert_ne!(threads[0][1], square, "{press:?}: the text goes to what the canvas showed");
        }
    }

    /// Every anchor is picked while the length is typed, so the segment is all that changes in the selection.
    #[test]
    fn a_segment_pick_drops_the_typed_length() {
        let (mut panel, id) = panel();
        panel.app().run("window.panel", json!({"panel": "Path Length"})).unwrap();
        panel
            .app()
            .session
            .select(|_, sel| {
                sel.anchors.insert(id, (0..4).map(|anchor| (0, anchor)).collect());
            })
            .unwrap();
        panel.frame();
        let before = bounds(&panel, id);
        panel.focus("Length");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("500");
        assert!(panel.app().ui.path_length_panel.draft.is_some());
        let status = panel.app().ui.status.clone();
        panel
            .app()
            .session
            .select(|_, sel| {
                sel.segments.insert(id, [(0, 0)].into_iter().collect());
            })
            .unwrap();
        commit_draft(&mut panel.app());
        assert!(panel.app().ui.path_length_panel.draft.is_none());
        assert_eq!(bounds(&panel, id), before);
        assert_eq!(panel.app().ui.status, status);
    }

    /// A length typed for one selection is not run on another.
    #[test]
    fn a_canvas_press_drops_a_length_typed_for_another_selection() {
        let (mut panel, id) = panel();
        panel.app().run("window.panel", json!({"panel": "Path Length"})).unwrap();
        let before = bounds(&panel, id);
        panel.focus("Length");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("500");
        panel.app().run("select.none", json!({})).unwrap();
        commit_draft(&mut panel.app());
        assert_eq!(bounds(&panel, id), before);
        assert!(!panel.app().ui.status.contains("nothing selected"), "{}", panel.app().ui.status);
    }

    /// A length being typed when the panel is hidden is not run by a press after the panel shows again.
    #[test]
    fn a_length_typed_in_a_panel_that_is_hidden_is_dropped() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 40})).unwrap();
        app.run("window.panel", json!({"panel": "Path Length"})).unwrap();
        let ctx = crate::testing::ui_context();
        let frame = |app: &mut VectorcraftApp| {
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0)));
            crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect, ..Default::default() });
        };
        frame(&mut app);
        let target = transform::selection_target(&mut app);
        apply(&mut app, &EditEvent::update(GestureId::new(1), Some(500.0)), target);
        app.run("window.panel.close", json!({"panel": ID})).unwrap();
        assert!(app.ui.path_length_panel.draft.is_some());
        // The draft counts as drawn in the pass it was typed in, so it can take a second frame to go.
        frame(&mut app);
        frame(&mut app);
        app.run("window.panel", json!({"panel": "Path Length"})).unwrap();
        let steps = app.session.active().unwrap().history.undo.len();
        // The canvas takes a press before the panel is drawn again.
        commit_draft(&mut app);
        assert_eq!(app.session.selection_path_length(), Ok(200.0));
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps);
    }

    /// Without a length to set, the field is disabled and the panel says why.
    #[test]
    fn a_selection_without_a_length_disables_the_field() {
        let (mut panel, id) = panel();
        assert!(field(&panel).1);
        panel
            .app()
            .session
            .select(|_, sel| {
                sel.anchors.insert(id, [(0, 0), (0, 1)].into_iter().collect());
            })
            .unwrap();
        panel.frame();
        panel.frame();
        assert!(!field(&panel).1);
        assert!(panel.texts().iter().any(|(text, _)| text.contains("only some points of a path")), "{:?}", panel.texts());
        // The notice is a status region of its own, not one of the app's one-time announcements.
        let why = panel.app().session.selection_path_length().unwrap_err();
        assert!(panel.announces(&why), "the reason is announced: {:?}", panel.read_out());
        panel.app().run("select.none", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(!field(&panel).1);
        assert!(panel.texts().iter().any(|(text, _)| text.contains("nothing selected")), "{:?}", panel.texts());
    }

    #[test]
    fn the_window_menu_command_shows_the_panel() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("window.panel", json!({"panel": "Path Length"})).unwrap();
        assert!(crate::panel_docking::showing(&app.ui, ID));
        let panel = Panel::new(app, |app, ui| crate::dock::panel_body(app, ui, ID));
        assert!(panel.shows_role("Length", Role::SPIN_BUTTON), "{:?}", panel.read_out());
    }
}
