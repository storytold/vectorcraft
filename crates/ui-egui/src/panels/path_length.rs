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
    use craft_geom::Rect;
    use egui::{Key, Modifiers};
    use vectorcraft_doc::NodeId;
    use vectorcraft_engine::Session;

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
            assert_eq!(panel.app().ui.status.contains("0.01 pt or more"), typed == "0", "{}", panel.app().ui.status);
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
