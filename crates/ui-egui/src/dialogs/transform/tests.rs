use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use craft::ui::patterns::form_dialogs::HostedParamDialog;

/// An app with one rectangle (100, 100, 60 × 20) and a window context whose host the frames run.
struct Rig {
    app: VectorcraftApp,
    ctx: egui::Context,
}

impl Rig {
    fn new() -> Self {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 20})).unwrap();
        let ctx = app.ui_ctx.clone().expect("a window");
        // The window's first frame gives it its dialog host.
        crate::testing::app_frame(&mut app, &ctx, Default::default());
        Rig { app, ctx }
    }

    /// One frame: the host shows its dialogs, then the module pumps and the held OKs run.
    fn frame(&mut self) {
        let host = self.app.dialogs().unwrap();
        let mut out = self.ctx.run_ui(egui::RawInput::default(), |ui| host.with(|h| h.run(ui)));
        out.textures_delta.clear();
        crate::dialogs::host::pump(&mut self.app, &self.ctx);
    }

    /// One frame with `events` in its input, then the pump as in `frame`.
    fn frame_events(&mut self, events: Vec<egui::Event>) {
        let host = self.app.dialogs().unwrap();
        let mut out = self.ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| host.with(|h| h.run(ui)));
        out.textures_delta.clear();
        crate::dialogs::host::pump(&mut self.app, &self.ctx);
    }

    /// A key press and release in one frame.
    fn key(&mut self, key: egui::Key) {
        let event = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        self.frame_events(vec![event(true), event(false)]);
    }

    /// The first object's bounding-box angle: the preview turns it with the object, with the sign of the angle.
    fn bbox_angle(&self) -> f64 {
        self.app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].bbox_angle
    }

    /// A preview angle is derived geometry, so compare it signed with a tight absolute tolerance.
    fn assert_bbox_angle(&self, expected: f64, what: &str) {
        let actual = self.bbox_angle();
        assert!((actual - expected).abs() < 1e-6, "{what}: bbox_angle actual {actual}, expected {expected}");
    }

    fn id(&self) -> egui::Id {
        self.app.object_dialogs.transform.as_ref().unwrap().id
    }

    /// Opens the dialog of menu command `cmd` and runs its first frame.
    fn open(&mut self, cmd: &str) {
        assert!(crate::dialogs::object_dialogs::open_from_menu(&mut self.app, cmd));
        self.frame();
    }

    /// Sets a field as a control client would, with no frame after it.
    fn set_now(&mut self, field: &str, value: Value) {
        let id = self.id();
        self.app.dialogs().unwrap().with(|h| h.set_json_field(&self.ctx, id, field, value)).unwrap();
    }

    fn set(&mut self, field: &str, value: Value) {
        self.set_now(field, value);
        self.frame();
    }

    /// OK: the held OK is answered in the first frame and the dialog closes in the second.
    fn confirm(&mut self) {
        let id = self.id();
        self.app.dialogs().unwrap().with(|h| h.confirm_by_id(&self.ctx, id));
        self.frame();
        self.frame();
    }

    fn cancel(&mut self) {
        let id = self.id();
        self.app.dialogs().unwrap().with(|h| h.cancel_by_id(&self.ctx, id));
        self.frame();
    }

    fn number(&self, key: &str) -> f64 {
        let id = self.id();
        self.app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().number(key))).unwrap()
    }

    fn flag(&self, key: &str) -> bool {
        let id = self.id();
        self.app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().bool(key))).unwrap()
    }

    fn direction(&self) -> String {
        let id = self.id();
        self.app
            .dialogs()
            .unwrap()
            .with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().text("direction")).map(str::to_owned))
            .unwrap()
    }

    fn bounds(&self) -> craft_geom::Rect {
        self.app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].geometric_bounds().unwrap()
    }

    fn size(&self) -> (f64, f64) {
        let b = self.bounds();
        (b.width().round(), b.height().round())
    }

    fn undo_steps(&self) -> usize {
        self.app.session.doc().unwrap().history.undo.len()
    }

    fn last_command(&self) -> (String, Value) {
        self.app.session.journal.last().cloned().unwrap()
    }
}

#[test]
fn transform_preview_pauses_before_editing_a_second_drawing() {
    let mut rig = two_drawings();
    rig.open("object.move");
    rig.set("dx", json!(35));
    assert_eq!(rig.bounds().x0, 135.0);
    rig.app.run("document.activate", json!({"index": 1})).unwrap();
    rig.frame();
    assert_eq!(rig.bounds().x0, 10.0);
    assert!(!rig.app.session.in_interaction());

    rig.app.run("document.activate", json!({"index": 0})).unwrap();
    rig.frame();
    assert_eq!(rig.bounds().x0, 135.0);
    rig.confirm();
    assert_eq!(rig.bounds().x0, 135.0);
    assert!(!rig.app.session.in_interaction());
}

#[test]
fn transform_ok_waits_for_its_original_drawing() {
    let mut rig = two_drawings();
    rig.open("object.scale");
    rig.set("preview", json!(false));
    rig.set("sx", json!(200));
    rig.app.run("document.activate", json!({"index": 1})).unwrap();
    let steps = rig.undo_steps();
    let id = rig.id();
    let dialogs = rig.app.dialogs().unwrap();
    rig.confirm();
    assert!(matches!(dialogs.with(|h| h.held_state(id)), Some(craft::ui::dialog::HeldOk::Refused(_))));
    assert_eq!(rig.size(), (25.0, 15.0));
    assert_eq!(rig.undo_steps(), steps);

    rig.app.run("document.activate", json!({"index": 0})).unwrap();
    crate::tests::picks::answer_dialog(&mut rig.app, id, &[], true);
    assert_eq!(rig.size().0, 120.0);
    assert!(rig.app.object_dialogs.transform.is_none());
    assert!(dialogs.with(|h| h.get_by_id::<HostedParamDialog>(id).is_none()));
}

#[test]
fn cancelling_transform_leaves_a_second_drawings_interaction_alone() {
    let mut rig = two_drawings();
    rig.open("object.move");
    rig.set("dx", json!(35));
    assert!(rig.app.session.in_interaction());
    rig.app.run("document.activate", json!({"index": 1})).unwrap();
    rig.app.session.begin_interaction("The second drawing's edit").unwrap();
    rig.cancel();
    assert_eq!(rig.app.session.active().unwrap().interaction.as_ref().unwrap().label, "The second drawing's edit");
    assert_eq!(rig.bounds().x0, 10.0);
}

#[test]
fn transform_refuses_its_draft_after_file_revert() {
    let mut rig = Rig::new();
    let dir = vectorcraft_testkit::TempDir::new("transform-revert");
    rig.app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    rig.app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    rig.app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
    rig.open("object.move");
    rig.set("dx", json!(35));
    assert_eq!(rig.bounds().x0, 135.0);

    rig.app.run("file.revert", json!({"confirmed": true})).unwrap();
    rig.app.run("select.all", json!({})).unwrap();
    rig.frame();
    assert_eq!(rig.bounds().x0, 100.0, "the draft must not preview on the restored drawing");
    let steps = rig.undo_steps();
    let id = rig.id();
    let dialogs = rig.app.dialogs().unwrap();
    rig.confirm();
    assert_eq!(rig.bounds().x0, 100.0, "OK must not move the restored drawing's art");
    assert_eq!(rig.undo_steps(), steps);
    assert!(matches!(
        dialogs.with(|h| h.held_state(id)),
        Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
    ));
}

fn two_drawings() -> Rig {
    let mut rig = Rig::new();
    rig.app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    rig.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 25, "height": 15})).unwrap();
    rig.app.run("document.activate", json!({"index": 0})).unwrap();
    rig
}

#[test]
fn scale_options_start_from_and_update_the_preferences() {
    let mut rig = Rig::new();
    rig.app.run("select.all", json!({})).unwrap();
    rig.app.run("prefs.set", json!({"values": {"scaleStrokes": true, "scaleCorners": false}})).unwrap();
    rig.open("object.scale");
    assert_eq!((rig.flag("strokes"), rig.flag("corners")), (true, false));
    rig.set("sx", json!(200));
    rig.set("strokes", json!(false));
    rig.set("corners", json!(true));
    rig.confirm();
    let prefs = &rig.app.session.prefs;
    assert_eq!((prefs.scale_strokes, prefs.scale_corners), (false, true));
    let (cmd, p) = rig.last_command();
    assert_eq!((cmd.as_str(), &p["strokes"], &p["corners"]), ("object.scale", &json!(false), &json!(true)));
}

/// OK with Preview on keeps one undo step that Transform Again repeats; Cancel leaves the
/// document and its history as they were.
#[test]
fn ok_with_a_preview_is_one_undo_step_and_cancel_restores() {
    let mut rig = Rig::new();
    let steps = rig.undo_steps();
    rig.open("object.rotate");
    rig.set("angle", json!(90));
    assert!(rig.app.session.in_interaction());
    assert_eq!(rig.size(), (20.0, 60.0), "the canvas shows the preview");
    rig.cancel();
    assert!(!rig.app.session.in_interaction());
    assert_eq!((rig.size(), rig.undo_steps()), ((60.0, 20.0), steps));
    rig.open("object.rotate");
    rig.set("angle", json!(90));
    rig.confirm();
    assert!(!rig.app.session.in_interaction());
    assert_eq!((rig.size(), rig.undo_steps()), ((20.0, 60.0), steps + 1));
    assert_eq!(rig.last_command().0, "object.rotate");
    rig.app.run("object.transformAgain", json!({})).unwrap();
    assert_eq!(rig.size(), (60.0, 20.0));
}

/// Rotate's rows for the angle ticks are preferences. OK at 0° saves them and rotates nothing, so it adds no undo step.
/// With an angle, the rotation is one step whose params do not hold them, and undoing it leaves them. Cancel leaves both.
#[test]
fn rotate_saves_its_angle_ticks_outside_the_rotation() {
    let mut rig = Rig::new();
    let steps = rig.undo_steps();
    let ticks = |rig: &Rig| (rig.app.session.prefs.rotation_angle_ticks, rig.app.session.prefs.rotation_tick_step);
    assert_eq!(ticks(&rig), (false, 5.0));
    rig.open("object.rotate");
    assert_eq!((rig.flag("rotationAngleTicks"), rig.number("rotationTickStep")), (false, 5.0));
    rig.set("rotationAngleTicks", json!(true));
    rig.set("rotationTickStep", json!(20));
    rig.cancel();
    assert_eq!(ticks(&rig), (false, 5.0), "Cancel saves nothing");

    rig.open("object.rotate");
    rig.set("rotationAngleTicks", json!(true));
    rig.set("rotationTickStep", json!(20));
    rig.confirm();
    assert!(rig.app.object_dialogs.transform.is_none(), "OK closes the dialog");
    assert!(!rig.app.session.in_interaction());
    assert_eq!(ticks(&rig), (true, 20.0));
    assert_eq!(rig.app.ui.engine_prefs["rotationTickStep"], json!(20.0), "the preferences to save hold it");
    assert_eq!((rig.size(), rig.undo_steps()), ((60.0, 20.0), steps), "nothing turned");

    rig.open("object.rotate");
    assert_eq!((rig.flag("rotationAngleTicks"), rig.number("rotationTickStep")), (true, 20.0), "it opens on the saved step");
    rig.set("angle", json!(90));
    rig.set("rotationTickStep", json!(7.5));
    rig.confirm();
    assert_eq!(ticks(&rig), (true, 7.5));
    assert_eq!((rig.size(), rig.undo_steps()), ((20.0, 60.0), steps + 1));
    let rotated = rig.app.session.journal.iter().rev().find(|(id, _)| id == "object.rotate").expect("the rotation ran");
    assert_eq!(rotated.1["angle"], json!(90.0));
    assert!(rotated.1.as_object().unwrap().keys().all(|key| !key.starts_with("rotation")), "{}", rotated.1);
    rig.app.run("edit.undo", json!({})).unwrap();
    assert_eq!((rig.size(), ticks(&rig)), ((60.0, 20.0), (true, 7.5)));
}

/// Rotate with Copy on at 0° makes a copy in one undo step. The angle ticks set with it stay when the copy is undone.
#[test]
fn rotate_at_zero_with_copy_still_copies() {
    let mut rig = Rig::new();
    let steps = rig.undo_steps();
    let objects = |rig: &Rig| rig.app.session.doc().unwrap().doc.layers[0].children().unwrap().len();
    assert_eq!(objects(&rig), 1);
    rig.open("object.rotate");
    rig.set("copy", json!(true));
    rig.set("rotationAngleTicks", json!(true));
    rig.confirm();
    assert_eq!((objects(&rig), rig.undo_steps()), (2, steps + 1));
    assert!(rig.app.session.prefs.rotation_angle_ticks);
    rig.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(objects(&rig), 1);
    assert!(rig.app.session.prefs.rotation_angle_ticks);
}

/// Rotate unlocked keeps the signed angle as entered: a negative angle turns clockwise, a positive one
/// counterclockwise, and the direction field stays unlocked.
#[test]
fn rotate_unlocked_keeps_the_signed_angle() {
    let mut rig = Rig::new();
    rig.open("object.rotate");
    assert_eq!(rig.direction(), "", "it opens unlocked");
    rig.set("angle", json!(-30));
    assert_eq!(rig.direction(), "");
    rig.confirm();
    assert_eq!(rig.last_command().1["angle"], json!(-30.0));
    rig.open("object.rotate");
    rig.set("angle", json!(30));
    rig.confirm();
    assert_eq!(rig.last_command().1["angle"], json!(30.0));
}

/// A clockwise lock applies its sign to the magnitude: a negative entry stays clockwise and a positive one
/// turns clockwise too, and the typed angle is never rewritten by the lock.
#[test]
fn rotate_clockwise_lock_uses_the_magnitude() {
    let mut rig = Rig::new();
    rig.open("object.rotate");
    rig.set("direction", json!("clockwise"));
    assert_eq!(rig.direction(), "clockwise");
    rig.set("angle", json!(-45));
    rig.confirm();
    assert_eq!(rig.last_command().1["angle"], json!(-45.0));
    rig.open("object.rotate");
    rig.set("direction", json!("clockwise"));
    rig.set("angle", json!(45));
    assert_eq!(rig.number("angle"), 45.0, "the lock does not rewrite the typed magnitude");
    rig.confirm();
    assert_eq!(rig.last_command().1["angle"], json!(-45.0));
}

/// A counterclockwise lock turns a negative entry counterclockwise, and switching the lock keeps the typed
/// magnitude while the preview is running: the preview's geometry flips to the new locked direction.
#[test]
fn rotate_counterclockwise_lock_uses_the_magnitude_and_lock_change_keeps_it() {
    let mut rig = Rig::new();
    rig.open("object.rotate");
    rig.set("direction", json!("counterclockwise"));
    rig.set("angle", json!(-30));
    assert!(rig.app.session.in_interaction(), "the preview runs");
    rig.assert_bbox_angle(30.0, "a negative entry previews counterclockwise under the lock");
    rig.confirm();
    assert_eq!(rig.last_command().1["angle"], json!(30.0));

    // A fresh rectangle, so the second preview sequence starts unrotated.
    let mut rig = Rig::new();
    rig.open("object.rotate");
    rig.set("angle", json!(45));
    rig.assert_bbox_angle(45.0, "an unlocked positive entry previews as entered");
    rig.set("direction", json!("clockwise"));
    assert_eq!(rig.number("angle"), 45.0, "changing the lock does not change the magnitude");
    rig.assert_bbox_angle(-45.0, "the preview flips to the new locked direction");
    assert!(rig.app.session.in_interaction());
    // A direct typed edit under the lock previews with the locked sign, magnitude as typed.
    rig.set("angle", json!(-20));
    assert_eq!(rig.number("angle"), -20.0);
    rig.assert_bbox_angle(-20.0, "a direct typed edit under the lock previews with the locked sign");
    rig.set("direction", json!("counterclockwise"));
    assert_eq!(rig.number("angle"), -20.0);
    rig.assert_bbox_angle(20.0, "the preview flips back without rewriting the typed angle");
    rig.confirm();
    assert_eq!(rig.last_command().1["angle"], json!(20.0));
}

/// The direction buttons work by keyboard: Tab moves from the Angle field to Clockwise, then to
/// Counterclockwise, and Space activates the focused one, locking, switching and unlocking in turn.
#[test]
fn rotate_direction_buttons_work_by_keyboard() {
    let mut rig = Rig::new();
    rig.open("object.rotate");
    rig.set("angle", json!(30));
    rig.key(egui::Key::Tab);
    rig.key(egui::Key::Space);
    assert_eq!(rig.direction(), "clockwise", "Space on the focused Clockwise button locks it");
    rig.key(egui::Key::Space);
    assert_eq!(rig.direction(), "", "Space on the locked button unlocks it");
    rig.key(egui::Key::Tab);
    rig.key(egui::Key::Space);
    assert_eq!(rig.direction(), "counterclockwise", "Tab then Space locks Counterclockwise");
    rig.key(egui::Key::Space);
    assert_eq!(rig.direction(), "", "Space on the locked Counterclockwise button unlocks it");
    // Shift+Tab moves back to Clockwise, whose Space switches the lock.
    let shift_tab = |pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::SHIFT };
    rig.frame_events(vec![shift_tab(true), shift_tab(false)]);
    rig.key(egui::Key::Space);
    assert_eq!(rig.direction(), "clockwise", "Shift+Tab then Space switches the lock to Clockwise");
    rig.cancel();
    assert_eq!(rig.size(), (60.0, 20.0));
}

/// A locked direction goes through Copy the same way as OK, and a locked zero still turns nothing.
#[test]
fn rotate_lock_applies_to_copy_and_zero_stays_zero() {
    let mut rig = Rig::new();
    let steps = rig.undo_steps();
    rig.open("object.rotate");
    rig.set("direction", json!("clockwise"));
    rig.set("angle", json!(30));
    rig.set("copy", json!(true));
    rig.confirm();
    assert_eq!(rig.last_command().1["angle"], json!(-30.0));
    assert_eq!(rig.app.session.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
    assert_eq!(rig.undo_steps(), steps + 1);

    rig.open("object.rotate");
    rig.set("direction", json!("clockwise"));
    rig.set("angle", json!(0));
    rig.confirm();
    assert_eq!(rig.undo_steps(), steps + 1, "a locked zero adds no undo step");
}

/// Cancelling a locked rotation restores the art and history, as an unlocked cancel does.
#[test]
fn cancelling_a_locked_rotate_restores() {
    let mut rig = Rig::new();
    let steps = rig.undo_steps();
    rig.open("object.rotate");
    rig.set("direction", json!("clockwise"));
    rig.set("angle", json!(90));
    assert!(rig.app.session.in_interaction());
    rig.cancel();
    assert!(!rig.app.session.in_interaction());
    assert_eq!((rig.size(), rig.undo_steps()), ((60.0, 20.0), steps));
}

/// With nothing selected, or no document, the Rotate tool's options open for the angle ticks alone: OK saves them and
/// runs no rotation. Object › Transform › Rotate stays off.
#[test]
fn the_rotate_tools_options_open_with_nothing_to_rotate() {
    let mut rig = Rig::new();
    let steps = rig.undo_steps();
    rig.app.run("select.set", json!({"ids": []})).unwrap();
    assert!(!crate::menus::enabled(&rig.app, "object.rotate"));
    assert_eq!(rig.app.run("tool.options", json!({"tool": "rotate"})), Ok(json!({"dialog": "rotate"})));
    rig.frame();
    rig.frame();
    let (id, ctx) = (rig.id(), rig.ctx.clone());
    let set_angle = rig.app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, "angle", json!(45)));
    assert!(set_angle.is_err(), "the angle is dimmed");
    rig.set("rotationAngleTicks", json!(true));
    rig.set("rotationTickStep", json!(30));
    assert!(!rig.app.session.in_interaction(), "nothing is previewed");
    rig.confirm();
    assert!(rig.app.object_dialogs.transform.is_none());
    assert_eq!((rig.app.session.prefs.rotation_angle_ticks, rig.app.session.prefs.rotation_tick_step), (true, 30.0));
    assert_eq!((rig.size(), rig.undo_steps()), ((60.0, 20.0), steps));

    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().expect("a window");
    crate::testing::app_frame(&mut app, &ctx, Default::default());
    let mut rig = Rig { app, ctx };
    assert!(rig.app.session.active().is_none());
    assert_eq!(rig.app.run("tool.options", json!({"tool": "rotate"})), Ok(json!({"dialog": "rotate"})));
    rig.frame();
    rig.set("rotationAngleTicks", json!(true));
    rig.confirm();
    assert!(rig.app.session.prefs.rotation_angle_ticks);

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert_eq!(app.run("tool.options", json!({"tool": "rotate"})), Err("no window".into()), "no dialog opens without a window");
}

/// The step takes 1° to 180°. Another value is refused and the row keeps what it had.
#[test]
fn rotates_angle_tick_step_refuses_a_step_out_of_range() {
    let mut rig = Rig::new();
    rig.open("object.rotate");
    rig.set("rotationAngleTicks", json!(true));
    let (id, ctx) = (rig.id(), rig.ctx.clone());
    for bad in [json!(0), json!(180.5), json!("15")] {
        let set = rig.app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, "rotationTickStep", bad.clone()));
        assert!(set.is_err(), "{bad}");
        assert_eq!(rig.number("rotationTickStep"), 5.0, "{bad}");
    }
}

/// Rotate opened over a previewing Scale: Scale's dialog closes, and nothing it does afterwards ends
/// Rotate's preview.
#[test]
fn rotate_opened_over_scale_closes_scale_and_keeps_previewing() {
    let mut rig = Rig::new();
    let steps = rig.undo_steps();
    rig.open("object.scale");
    rig.set("sx", json!(200));
    let scale = rig.id();
    rig.open("object.rotate");
    rig.set("angle", json!(90));
    let dialogs = rig.app.dialogs().unwrap();
    assert!(dialogs.with(|h| h.get_by_id::<HostedParamDialog>(scale).is_none()), "Scale's dialog stays open beside Rotate");
    dialogs.with(|h| h.cancel_by_id(&rig.ctx, scale));
    rig.frame();
    assert!(rig.app.session.in_interaction());
    assert_eq!(rig.size(), (20.0, 60.0), "Rotate's preview stays on the canvas");
    rig.cancel();
    rig.frame();
    assert!(!rig.app.session.in_interaction());
    assert_eq!((rig.size(), rig.undo_steps()), ((60.0, 20.0), steps));
}

/// Shear on a key its blend draws a quarter turn round, 20 wide and 60 high about (130, 110): the preview and OK
/// slant it along the horizontal as it is drawn.
#[test]
fn shear_goes_by_a_turned_blend_key_as_it_is_drawn() {
    let mut rig = Rig::new();
    let key = rig.app.session.active().unwrap().selection.objects[0];
    let first = rig.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 20, "height": 20})).unwrap()["id"].clone();
    rig.app.run("object.arrange.sendToBack", json!({"ids": [first]})).unwrap();
    let blend = rig.app.run("object.blend.make", json!({"ids": [first, key.0], "steps": 1, "orientation": "path"})).unwrap()["id"].clone();
    rig.app.run("object.blend.spine.addAnchor", json!({"id": blend, "x": 80, "y": 70})).unwrap();
    rig.app.run("object.blend.spine.moveAnchor", json!({"id": blend, "anchor": 1, "x": 130, "y": 30})).unwrap();
    rig.app.run("select.set", json!({"ids": [key.0]})).unwrap();
    let drawn = |rig: &Rig| {
        let b = vectorcraft_doc::hit::drawn_object(&rig.app.session.doc().unwrap().doc, key).unwrap().geometric_bounds().unwrap();
        (b.width().round(), b.height().round(), b.center().x.round(), b.center().y.round())
    };
    assert_eq!(drawn(&rig), (20.0, 60.0, 130.0, 110.0));
    let steps = rig.undo_steps();
    rig.open("object.shear");
    rig.set("angle", json!(45));
    assert_eq!(drawn(&rig), (80.0, 60.0, 130.0, 110.0), "the preview");
    rig.confirm();
    assert_eq!(drawn(&rig), (80.0, 60.0, 130.0, 110.0), "OK");
    assert_eq!(rig.undo_steps(), steps + 1);
}

/// Rotate reopened after Undo ended its preview (taking back the move before it, not the preview) and a newer
/// Rotate edit began: the newer edit stays through the reopened dialog's first preview, a passive frame, OK and
/// Cancel.
#[test]
fn rotate_reopened_after_undo_keeps_a_newer_edit() {
    let mut rig = Rig::new();
    rig.app.run("object.move", json!({"dx": 10, "dy": 0})).unwrap();
    rig.open("object.rotate");
    rig.set("angle", json!(90));
    assert_eq!(rig.size(), (20.0, 60.0));
    rig.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(rig.size(), (60.0, 20.0));
    assert_eq!(rig.app.session.doc().unwrap().history.redo.last().map(|h| h.label.as_str()), Some("Move"), "Undo took back the move");
    let steps = rig.undo_steps();
    rig.app.session.begin_interaction("Rotate").unwrap();
    rig.app.session.preview("object.rotate", &json!({"angle": 45})).unwrap();
    let newer = rig.size();
    assert_ne!(newer, (60.0, 20.0));
    let label = |rig: &Rig| rig.app.session.active().and_then(|doc| doc.interaction.as_ref()).map(|it| it.label.clone());

    rig.open("object.rotate");
    assert_eq!((rig.size(), label(&rig).as_deref()), (newer, Some("Rotate")), "the reopened dialog's first preview");
    rig.frame();
    assert_eq!(rig.size(), newer, "a passive frame");
    rig.set("angle", json!(30));
    assert_eq!(rig.size(), newer, "a new angle while the newer edit is in progress");
    let (id, dialogs) = (rig.id(), rig.app.dialogs().unwrap());
    rig.confirm();
    assert_eq!((rig.size(), rig.undo_steps()), (newer, steps), "OK");
    assert!(matches!(
        dialogs.with(|h| h.held_state(id)),
        Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Finish the active edit")
    ));
    rig.cancel();
    assert_eq!((rig.size(), rig.undo_steps(), label(&rig).as_deref()), (newer, steps, Some("Rotate")), "Cancel");
    rig.app.session.commit_interaction().unwrap();
    assert_eq!((rig.size(), rig.undo_steps()), (newer, steps + 1));
}

/// With Preview off, OK keeps a pending typed value as its own undo step before transforming.
#[test]
fn transform_ok_keeps_typing_before_its_own_step() {
    let mut rig = Rig::new();
    rig.open("object.rotate");
    rig.set("preview", json!(false));
    rig.set("angle", json!(90));
    let before = rig.bounds();
    let steps = rig.undo_steps();
    rig.app.session.begin_interaction("Typing").unwrap();
    rig.app.session.preview("object.move", &json!({"dx": 15})).unwrap();
    let typed = rig.bounds();
    assert_ne!(typed, before);

    rig.confirm();
    assert!(rig.app.object_dialogs.transform.is_none());
    assert!(!rig.app.session.in_interaction());
    assert_eq!(rig.bounds().center(), typed.center());
    assert_eq!(rig.size(), (20.0, 60.0));
    assert_eq!(rig.undo_steps(), steps + 2);
    rig.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(rig.bounds(), typed, "the first Undo keeps the typed value");
    rig.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(rig.bounds(), before, "the next Undo takes back the typed value");
}

/// A failed transform after keeping typing leaves the dialog available for correction and retry.
#[test]
fn transform_ok_after_typing_can_retry_a_failed_command() {
    let mut rig = Rig::new();
    rig.open("object.scale");
    rig.set("preview", json!(false));
    rig.set("sx", json!(0));
    let steps = rig.undo_steps();
    rig.app.session.begin_interaction("Typing").unwrap();
    rig.app.session.preview("object.move", &json!({"dx": 15})).unwrap();
    let typed = rig.bounds();
    let (id, dialogs) = (rig.id(), rig.app.dialogs().unwrap());

    rig.confirm();
    assert!(matches!(dialogs.with(|h| h.held_state(id)), Some(craft::ui::dialog::HeldOk::Refused(_))));
    assert_eq!(rig.id(), id);
    assert!(!rig.app.session.in_interaction());
    assert_eq!((rig.bounds(), rig.undo_steps()), (typed, steps + 1));

    rig.set("sx", json!(200));
    rig.confirm();
    assert!(rig.app.object_dialogs.transform.is_none());
    assert_eq!(rig.size(), (120.0, 40.0));
    assert_eq!(rig.undo_steps(), steps + 2);
    rig.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(rig.bounds(), typed);
}

/// A transform dialog sends its command's params: Reflect and Shear by name and by angle, and
/// Transform Objects off.
#[test]
fn a_transform_dialog_sends_its_commands_params() {
    type Fields<'a> = Vec<(&'a str, Value)>;
    let rows: [(&str, Fields<'_>, &str, Value); 5] = [
        ("object.reflect", vec![("axis", json!("horizontal"))], "axis", json!("horizontal")),
        ("object.reflect", vec![("axis", json!("angle")), ("angle", json!(45))], "axis", json!(45.0)),
        ("object.shear", vec![("axis", json!("vertical")), ("angle", json!(45))], "axis", json!("vertical")),
        ("object.shear", vec![("axis", json!("angle")), ("axisAngle", json!(30)), ("angle", json!(45))], "axis", json!(30.0)),
        ("object.reflect", vec![("objects", json!(false))], "objects", json!(false)),
    ];
    for (cmd, sets, key, want) in rows {
        let mut rig = Rig::new();
        rig.open(cmd);
        for (field, value) in sets {
            rig.set(field, value);
        }
        rig.confirm();
        let (id, p) = rig.last_command();
        assert_eq!((id.as_str(), &p[key]), (cmd, &want), "{cmd} {key}");
    }
}

/// While the bounding box is turned, Scale and Reflect act along the page's axes: the page bounds of
/// the 60 × 20 pt rectangle at 30° (62 × 47 pt) get twice as wide, and a reflected box stands at -30°.
#[test]
fn scale_and_reflect_act_along_the_page_while_the_box_is_turned() {
    let turned = || {
        let mut rig = Rig::new();
        rig.app.run("object.rotate", json!({"angle": 30})).unwrap();
        assert_eq!(rig.size(), (62.0, 47.0));
        rig
    };
    let mut rig = turned();
    rig.open("object.scale");
    rig.set("uniform", json!(false));
    rig.set("sx", json!(200));
    rig.set("sy", json!(100));
    rig.confirm();
    assert_eq!(rig.size(), (124.0, 47.0));

    let mut rig = turned();
    rig.open("object.reflect");
    rig.set("axis", json!("vertical"));
    rig.confirm();
    let angle = rig.app.selection_box().unwrap().angle;
    assert!((angle + 30.0).abs() < 1e-6, "{angle}");
}

/// With Keep Bounding Box Square to the Page on, Rotate and Shear act about the center of the box the
/// canvas shows, that of the bounds on the page: half a turn leaves those bounds where they are.
#[test]
fn rotate_and_shear_act_about_the_center_of_a_box_kept_square() {
    for square in [false, true] {
        let mut rig = Rig::new();
        rig.app.run("path.create", json!({"d": "M100 40 L200 40 L100 90 Z"})).unwrap();
        rig.app.run("object.rotate", json!({"angle": 30})).unwrap();
        rig.app.run("prefs.set", json!({"key": "boundingBoxStaysSquare", "value": square})).unwrap();
        let before = rig.app.selection_page_box().unwrap().rect;
        rig.open("object.rotate");
        rig.set("angle", json!(180));
        rig.confirm();
        let after = rig.app.selection_page_box().unwrap().rect;
        assert_eq!(before.center().distance(after.center()) < 1e-6, square, "{before:?} became {after:?}");
        rig.open("object.shear");
        rig.set("angle", json!(20));
        rig.confirm();
        let (cmd, p) = rig.last_command();
        assert_eq!((cmd.as_str(), p.get("pivot").cloned()), ("object.shear", square.then(|| json!("page"))));
        // Direct-selected anchors shear about the center of their own box, which no `pivot` names.
        let id = rig.app.session.active().unwrap().selection.objects[0];
        rig.app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
        rig.open("object.shear");
        rig.set("angle", json!(20));
        rig.confirm();
        assert_eq!(rig.last_command().1.get("pivot"), None);
        // Their copy is of the whole objects, about the center of the box those show.
        rig.open("object.shear");
        rig.set("angle", json!(20));
        rig.set("copy", json!(true));
        rig.confirm();
        assert_eq!(rig.last_command().1.get("pivot").cloned(), square.then(|| json!("page")));
    }
}

/// With Transform Objects off and anchors selected with Direct Selection, Rotate and Shear transform
/// the pattern tiles of the whole object, about the center of the box kept square to the page.
#[test]
fn rotate_and_shear_of_the_pattern_alone_act_about_the_center_of_a_box_kept_square() {
    for square in [false, true] {
        for cmd in ["object.rotate", "object.shear"] {
            let mut rig = Rig::new();
            rig.app.run("object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
            rig.app.run("object.pattern.done", json!({})).unwrap();
            rig.app.run("path.create", json!({"d": "M100 40 L200 40 L100 90 Z"})).unwrap();
            rig.app.run("paint.setFill", json!({"swatch": "Dots"})).unwrap();
            rig.app.run("object.rotate", json!({"angle": 30})).unwrap();
            rig.app.run("prefs.set", json!({"key": "boundingBoxStaysSquare", "value": square})).unwrap();
            let id = rig.app.session.active().unwrap().selection.objects[0];
            rig.app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
            rig.open(cmd);
            rig.set("angle", json!(20));
            rig.set("objects", json!(false));
            rig.set("patterns", json!(true));
            rig.confirm();
            let (last, p) = rig.last_command();
            assert_eq!((last.as_str(), p["objects"].clone()), (cmd, json!(false)));
            // Rotate records the pivot it used when none is given.
            let unnamed = (cmd == "object.rotate").then(|| json!("shape"));
            assert_eq!(p.get("pivot").cloned(), if square { Some(json!("page")) } else { unnamed }, "{cmd}, square {square}");
        }
    }
}

/// #1915: Move's Distance and Angle follow Horizontal and Vertical, and they follow them back.
/// The angle is counter-clockwise on the page and Vertical is down = +, so 90° moves up.
#[test]
fn move_takes_a_distance_and_an_angle() {
    let mut rig = Rig::new();
    rig.open("object.move");
    let fields = |rig: &Rig| ["dx", "dy", "distance", "angle"].map(|k| rig.number(k));
    assert_eq!(fields(&rig), [0.0, 0.0, 0.0, 0.0]);
    rig.set("distance", json!(10.0));
    rig.set("angle", json!(90.0));
    rig.frame();
    assert_eq!(fields(&rig), [0.0, -10.0, 10.0, 90.0]);
    rig.set("dx", json!(3.0));
    rig.set("dy", json!(4.0));
    rig.frame();
    assert_eq!(fields(&rig), [3.0, 4.0, 5.0, -53.130102]);
    rig.set("distance", json!(10.0));
    rig.set("angle", json!(270.0));
    rig.frame();
    assert_eq!(fields(&rig), [0.0, 10.0, 10.0, -90.0], "270° is -90°");
    rig.set("distance", json!(10.0));
    rig.set("angle", json!(90.0));
    rig.confirm();
    let (cmd, p) = rig.last_command();
    assert_eq!((cmd.as_str(), &p["dx"], &p["dy"]), ("object.move", &json!(0.0), &json!(-10.0)));
    let b = rig.bounds();
    assert_eq!((b.x0, b.y0), (100.0, 90.0));
}

/// A Distance and Angle set before the dialog's first frame, or just before OK, move by that
/// offset (as `ui.dialog.set` then `ui.dialog.confirm` from a control client).
#[test]
fn move_takes_a_distance_and_an_angle_set_before_a_frame() {
    let mut rig = Rig::new();
    // Up 10 pt with no frame, then right 20 pt (Move opens on the last offset) with one.
    for (with_frame, distance, angle, want, corner_after) in
        [(false, 10.0, 90.0, (0.0, -10.0), (100.0, 90.0)), (true, 20.0, 0.0, (20.0, 0.0), (120.0, 90.0))]
    {
        assert!(crate::dialogs::object_dialogs::open_from_menu(&mut rig.app, "object.move"));
        rig.set_now("distance", json!(distance));
        rig.set_now("angle", json!(angle));
        if with_frame {
            rig.frame();
            assert_eq!([rig.number("distance"), rig.number("angle")], [distance, angle], "the first frame keeps them");
        }
        rig.confirm();
        let (cmd, p) = rig.last_command();
        assert_eq!((cmd.as_str(), &p["dx"], &p["dy"]), ("object.move", &json!(want.0), &json!(want.1)), "with a frame: {with_frame}");
        let b = rig.bounds();
        assert_eq!((b.x0, b.y0), corner_after);
    }
}

/// Move opens on the offset of the last drag or Move, and with the Copy and Transform Objects
/// boxes it was last confirmed with: Enter, Enter makes copies at the same spacing.
#[test]
fn move_opens_on_the_last_move_and_checkboxes() {
    let mut rig = Rig::new();
    let open = |rig: &mut Rig| {
        crate::toolbar::open_options(&mut rig.app, "selection").unwrap();
        rig.frame();
        ([rig.number("dx"), rig.number("dy")], ["copy", "objects"].map(|k| rig.flag(k)))
    };
    assert_eq!(open(&mut rig), ([0.0, 0.0], [false, true]), "nothing moved yet");
    rig.cancel();
    // A drag: its offset, and a rotation since doesn't count.
    rig.app.session.begin_interaction("Move").unwrap();
    rig.app.session.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 20, 5]})).unwrap();
    rig.app.session.commit_interaction().unwrap();
    rig.app.run("object.rotate", json!({"angle": 90})).unwrap();
    rig.app.run("object.rotate", json!({"angle": -90})).unwrap();
    assert_eq!(open(&mut rig).0, [20.0, 5.0]);
    rig.set("dx", json!(30));
    rig.set("dy", json!(0));
    rig.set("copy", json!(true));
    rig.confirm();
    assert_eq!(open(&mut rig), ([30.0, 0.0], [true, true]));
    rig.confirm();
    let kids = rig.app.session.doc().unwrap().doc.layers[0].children().unwrap();
    let lefts: Vec<f64> = kids.iter().map(|n| n.geometric_bounds().unwrap().x0).collect();
    // The drag moved the rectangle from 100 to 120; each copy is 30 pt further.
    assert_eq!(lefts, [120.0, 150.0, 180.0], "a copy at 30 pt each time");
}

/// The Move dialog's Transform Patterns is as it was last confirmed with: its OK sets General ›
/// Transform Pattern Tiles, which it starts from.
#[test]
fn move_keeps_transform_patterns_in_the_preference() {
    let mut rig = Rig::new();
    rig.app.run("prefs.set", json!({"key": "transformPatternTiles", "value": false})).unwrap();
    rig.open("object.move");
    assert!(!rig.flag("patterns"));
    rig.set("patterns", json!(true));
    rig.confirm();
    assert!(rig.app.session.prefs.transform_pattern_tiles, "OK wrote the preference");
    rig.open("object.move");
    assert!(rig.flag("patterns"), "as confirmed");
    rig.cancel();
    rig.app.run("prefs.set", json!({"key": "transformPatternTiles", "value": false})).unwrap();
    rig.open("object.move");
    assert!(!rig.flag("patterns"), "the preference");
    rig.cancel();
}

/// OK with a move that takes the art off the drawing area says why over the dialog, which stays open, and the art and
/// the undo history stay as they were.
#[test]
fn a_move_off_the_drawing_area_tells_why_over_the_dialog() {
    let mut rig = Rig::new();
    rig.open("object.move");
    let (id, before, steps) = (rig.id(), rig.bounds(), rig.undo_steps());
    rig.set("dx", json!(30_000));
    rig.confirm();
    let (message, _) = crate::dialogs::confirm::open_message(&rig.app).expect("the message");
    assert!(message.contains(vectorcraft_engine::OFF_DRAWING_AREA_ERR), "{message}");
    assert_eq!(rig.id(), id, "the dialog stays");
    assert_eq!(rig.bounds(), before);
    assert_eq!(rig.undo_steps(), steps);
}
