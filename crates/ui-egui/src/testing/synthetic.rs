//! Control-channel input and the whole-frame helpers the key tests drive.

use craft::automation::control::{ControlRequest, Reply};
use serde_json::Value;

use crate::VectorcraftApp;

/// Send one control request (it must succeed). A confirm that files a dialog's held OK is answered in the frames the
/// test runs after it, which check what the OK did.
pub fn control(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, params: Value) {
    let (req, _rx) = ControlRequest::new(method, params);
    match crate::control::handle(app, ctx, &req) {
        Reply::Done(r) => assert_eq!(r["ok"], true, "{r}"),
        Reply::AfterHeldOk { .. } => {}
        _ => panic!("not done"),
    }
}

/// One whole app frame (`tick` and `ui`, as production runs them) in an 800 × 600 window with
/// `events`, so test keys go through the key stage, the board and `run_fired`. The first pass of a
/// context builds the keymap: a test that presses a key at once runs one empty frame first.
pub fn key_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    key_frame_output(app, ctx, events);
}

/// [`key_frame`] → the frame's output.
pub fn key_frame_output(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    let time = ctx.input(|i| i.time) + 0.05;
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        focused: true,
        time: Some(time),
        events,
        ..Default::default()
    };
    crate::testing::app_frame(app, ctx, raw)
}

/// Takes the typing in progress back out of the document, leaving its edit to be applied when it is kept.
pub fn unapply_typing(app: &mut VectorcraftApp) {
    let st = app.session.active_mut().unwrap();
    let it = st.interaction.as_ref().unwrap();
    st.doc = it.doc.clone();
    st.revision = it.revision;
}
