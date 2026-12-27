//! The one test harness of Recolor Artwork: an app whose window shows its dialog host in a framework
//! fixture, each frame the host's pass and then the app's dialog pump, as the app runs them. Controls
//! are found by their accessible names; the dialog's fields are read and set as automation does.

use std::cell::{RefCell, RefMut};
use std::rc::Rc;

use craft::ui::dialog::{DialogHost, DialogId, HeldOk, dialog_id};
use craft::ui::runtime::access::Role;
use craft::ui::testing::pointer::part_rect_of_node;
use craft::ui::testing::{Fixture, Room, Target};
use egui::{Event, Modifiers, PointerButton, Pos2, Rect};
use serde_json::{Value, json};

use super::{Fields, GROUP_ACTION, KIND, RecolorDialog};
use crate::VectorcraftApp;

include!("../../tests/support/dialogs/recolor/fixture.rs");

#[test]
fn preserve_grays_can_be_clicked_in_a_narrow_localized_dialog() {
    use egui::accesskit::Role;
    use egui::{RawInput, pos2, vec2};

    for lang in ["de", "el"] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.session.prefs.interface_language = lang.into();
        app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(540.0, 500.0));
        let mut time = 0.0;
        let mut draw = |app: &mut VectorcraftApp, events| {
            time += 0.25;
            crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time), screen_rect: Some(screen), ..Default::default() })
        };
        draw(&mut app, vec![]);
        app.run("ui.recolorDialog", json!({})).unwrap();
        for _ in 0..5 {
            draw(&mut app, vec![]);
        }
        let out = draw(&mut app, vec![]);
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let label = crate::i18n::t("Grays");
        let bounds = nodes
            .iter()
            .find(|(_, node)| node.role() == Role::CheckBox && node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .unwrap_or_else(|| panic!("{lang} has no Preserve Grays checkbox"));
        let at = pos2(((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32);
        draw(&mut app, vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            draw(&mut app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }
        draw(&mut app, vec![]);
        let preserves_grays = app.dialogs().unwrap().with(|host| host.get::<RecolorDialog>().map(|d| d.fields.bool("preserveGrays")));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(preserves_grays, Some(true), "the pointer click toggles Preserve Grays in {lang}");
    }
}

/// The whole app in a window with Recolor Artwork open over a red square, and a frame driver.
fn open_over_app() -> (VectorcraftApp, impl FnMut(&mut VectorcraftApp, Vec<Event>) -> egui::FullOutput) {
    use egui::{RawInput, vec2};
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0));
    let mut time = 0.0;
    let mut draw = move |app: &mut VectorcraftApp, events| {
        time += 0.25;
        crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time), screen_rect: Some(screen), ..Default::default() })
    };
    draw(&mut app, vec![]);
    app.run("ui.recolorDialog", json!({})).unwrap();
    for _ in 0..8 {
        draw(&mut app, vec![]);
    }
    (app, draw)
}

/// The translucent rects that the frame `out` painted over the window behind the dialogs of `app`: those that cover a
/// point of the canvas no dialog covers, or the window's top corner.
fn scrims_behind_dialogs(app: &VectorcraftApp, out: &egui::FullOutput) -> usize {
    let at = app.canvas_view().expect("a canvas").rect.left_top() + egui::vec2(20.0, 20.0);
    let nodes = out.platform_output.accesskit_update.as_ref().map(|u| u.nodes.clone()).unwrap_or_default();
    for bounds in nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Dialog).filter_map(|(_, n)| n.bounds()) {
        let covers = (bounds.x0..=bounds.x1).contains(&f64::from(at.x)) && (bounds.y0..=bounds.y1).contains(&f64::from(at.y));
        assert!(!covers, "the probe {at:?} lies on the canvas outside every dialog, not in {bounds:?}");
    }
    let shapes = crate::tests_labels::flat_painted_shapes(&out.shapes);
    let corner = Pos2::new(1.0, 1.0);
    shapes
        .iter()
        .filter_map(|shape| if let egui::Shape::Rect(rect) = shape { Some(rect) } else { None })
        .filter(|rect| (1..u8::MAX).contains(&rect.fill.a()) && (rect.rect.contains(at) || rect.rect.contains(corner)))
        .count()
}

/// Recolor Artwork previews its colors on the art, so it leaves the window behind it undimmed (#10590).
#[test]
fn recolor_artwork_leaves_the_window_undimmed() {
    let (mut app, mut draw) = open_over_app();
    assert!(app.dialogs().unwrap().with(|host| host.is_open::<RecolorDialog>()), "Recolor Artwork is open");
    let out = draw(&mut app, vec![]);
    assert_eq!(scrims_behind_dialogs(&app, &out), 0, "no scrim over the window while Recolor Artwork previews");
    // A click on the canvas stays blocked: it does not reach the tool and clear the selection.
    let at = app.canvas_view().unwrap().rect.left_top() + egui::vec2(20.0, 20.0);
    let selected = app.session.doc().unwrap().selection.clone();
    let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    draw(&mut app, vec![Event::PointerMoved(at), press(true)]);
    draw(&mut app, vec![press(false)]);
    draw(&mut app, vec![]);
    assert_eq!(app.session.doc().unwrap().selection, selected, "the click under the dialog leaves the selection");
}

/// With the Color Theme Picker on, a click on the art reaches the picker's canvas tool through the dialog's modal
/// layer and becomes a pick.
#[test]
fn a_theme_picker_click_on_the_canvas_is_a_pick() {
    let (mut app, mut draw) = open_over_app();
    app.dialogs().unwrap().with(|host| host.get_mut::<RecolorDialog>().map(|d| d.fields.fields.insert(super::THEME_PICKER.into(), json!(true))));
    for _ in 0..3 {
        draw(&mut app, vec![]);
    }
    let at = app.canvas_view().unwrap().to_screen(craft::behavior::kurbo::Point::new(20.0, 20.0));
    let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    draw(&mut app, vec![Event::PointerMoved(at)]);
    draw(&mut app, vec![press(true)]);
    draw(&mut app, vec![press(false)]);
    for _ in 0..3 {
        draw(&mut app, vec![]);
    }
    let picks = app.dialogs().unwrap().with(|host| host.get::<RecolorDialog>().and_then(|d| d.fields.fields.get(super::THEME_PICKS).cloned()));
    let picks = picks.and_then(|p| p.as_array().cloned()).unwrap_or_default();
    assert_eq!(picks.len(), 1, "the click is one pick: {picks:?}");
    let at: Vec<f64> = picks[0]["at"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
    assert!(at.len() == 2 && (at[0] - 20.0).abs() < 0.5 && (at[1] - 20.0).abs() < 0.5, "at the point clicked: {at:?}");
}

/// A Color Picker opened from a row of Recolor Artwork leaves the window undimmed too, as the dialog below it does
/// (#10590).
#[test]
fn a_row_color_picker_leaves_the_window_undimmed() {
    use craft::color_ui::ui::ColorPickerDialog;
    use craft::ui::runtime::requests::ColorRequest;
    let (mut app, mut draw) = open_over_app();
    let red = crate::panels::srgba(&vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    let dialogs = app.dialogs().unwrap();
    dialogs.with(|host| host.get_mut::<RecolorDialog>().map(|d| d.color_request = Some(ColorRequest::new("0", red))));
    for _ in 0..8 {
        draw(&mut app, vec![]);
    }
    assert!(dialogs.with(|host| host.get::<ColorPickerDialog>().is_some()), "the row's Color Picker is open");
    assert!(dialogs.with(|host| host.is_open::<RecolorDialog>()), "over Recolor Artwork");
    let out = draw(&mut app, vec![]);
    assert_eq!(scrims_behind_dialogs(&app, &out), 0, "no scrim over the window while the row's picker is open");
}

impl Recolor {
    /// Gives the fixture the app's settings host for tests that reopen a picker.
    pub(crate) fn use_app_host(&mut self) {
        let host = self.app.borrow().host.clone();
        self.fixture.host(host);
    }

    /// Runs `f` on the open dialog with the app; `None` while it is not open.
    pub(crate) fn with_dialog<R>(&self, f: impl FnOnce(&VectorcraftApp, &mut RecolorDialog) -> R) -> Option<R> {
        let app = self.app.borrow();
        let dialogs = app.dialogs()?;
        dialogs.with(|host| host.get_mut::<RecolorDialog>().map(|d| f(&app, d)))
    }

    /// Requests the picker for row `i`.
    pub(crate) fn request_row_picker(&self, i: usize) {
        use craft::ui::runtime::requests::ColorRequest;

        self.with_dialog(|_, dialog| {
            dialog.color_request = Some(ColorRequest::new(i.to_string(), craft::theme::Srgba::rgb(0.0, 0.0, 0.0)));
        })
        .expect("Recolor Artwork is open");
    }

    /// Whether Recolor Artwork is open.
    pub(crate) fn is_open(&self) -> bool {
        self.host(|host, _| host.is_open::<RecolorDialog>()).unwrap_or(false)
    }

    /// The dialog's fields, the `__` marks included; empty while it is not open.
    pub(crate) fn fields(&self) -> Fields {
        self.with_dialog(|_, d| d.fields.clone()).unwrap_or_default()
    }

    /// Field `k`.
    pub(crate) fn field(&self, k: &str) -> Option<Value> {
        self.fields().fields.get(k).cloned()
    }

    /// The rows.
    pub(crate) fn rows(&self) -> Vec<Value> {
        super::rows(&self.fields())
    }

    /// What one frame without input draws.
    pub(crate) fn frame_shapes(&mut self) -> Vec<egui::Shape> {
        self.fixture.frame_shapes()
    }

    /// The widget that has the keyboard focus.
    pub(crate) fn focused(&self) -> Option<egui::Id> {
        self.fixture.focused()
    }

    /// A Color Groups button as `ui.dialog.set` of `groupAction` gives it, and the frame that runs it.
    pub(crate) fn act(&mut self, action: &str) -> Result<(), String> {
        self.set(GROUP_ACTION, json!(action))?;
        self.frame();
        Ok(())
    }

    /// OK as `ui.dialog.confirm` gives it: the frames in which the app commits the recolour and the
    /// dialog closes. `Err` with the reason the app refused it, which keeps the dialog open.
    pub(crate) fn confirm(&mut self) -> Result<(), String> {
        self.host(|host, ctx| host.confirm_by_id(ctx, Self::id()));
        self.frame().frame();
        match self.host(|host, _| host.held_state(Self::id())).flatten() {
            Some(HeldOk::Refused(reason)) => Err(reason.as_str().to_owned()),
            _ if self.is_open() => Err("Recolor Artwork stayed open".into()),
            _ => Ok(()),
        }
    }

    /// The slider named `label`: a channel's rail, not the number field that shares its name.
    pub(crate) fn slider(&self, label: &str) -> Option<Target> {
        let tree = self.fixture.tree();
        self.fixture.by_role(Role::SLIDER).into_iter().find(|t| tree.name_of(t.node) == Some(label))
    }

    /// Where the thumb of the slider named `label` runs, left to right: its track inset by half the thumb.
    pub(crate) fn slider_travel(&self, label: &str) -> Option<egui::Rangef> {
        let rail = self.slider(label)?;
        let thumb = part_rect_of_node(self.fixture.ctx(), rail.node.into(), craft::behavior::PartKey::new("thumb"))?.width();
        Some(egui::Rangef::new(rail.rect.left() + thumb / 2.0, rail.rect.right() - thumb / 2.0))
    }

    /// Whether the control named `label` takes input.
    pub(crate) fn enabled(&self, label: &str) -> bool {
        !self.fixture.tree().is_disabled_key(self.target(label).node)
    }

    /// The text field named `label`: a row's hex field, not the row's name.
    fn text_field(&self, label: &str) -> Target {
        let tree = self.fixture.tree();
        let field = self.fixture.by_role(Role::TEXT_INPUT).into_iter().find(|t| tree.name_of(t.node) == Some(label));
        field.unwrap_or_else(|| panic!("no text field named {label:?}"))
    }

    /// The text of the text field named `label`.
    pub(crate) fn text_of(&self, label: &str) -> String {
        self.fixture.tree().value_of(self.text_field(label).node).unwrap_or_default().to_owned()
    }

    /// Replaces the text of the text field named `label` with `text` and leaves the field with Tab.
    pub(crate) fn type_into(&mut self, label: &str, text: &str) -> &mut Self {
        let field = self.text_field(label);
        self.fixture.click(&field).key(egui::Key::A, Modifiers::COMMAND).type_text(text).key(egui::Key::Tab, Modifiers::NONE);
        self
    }

    /// The rects of the graphics objects inside `area` (a bar's parts), left to right.
    pub(crate) fn graphics_in(&self, area: Rect) -> Vec<Rect> {
        let mut rects: Vec<Rect> =
            self.fixture.by_role(Role::GRAPHICS_OBJECT).into_iter().map(|t| t.rect).filter(|r| area.contains_rect(*r)).collect();
        rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
        rects
    }

    /// A press at `at`, held, after the pointer moved there.
    pub(crate) fn press_at(&mut self, at: Pos2) -> &mut Self {
        self.fixture.frame(vec![Event::PointerMoved(at)]);
        self.fixture.frame(vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        self
    }

    /// The held button moved to `to`.
    pub(crate) fn move_to(&mut self, to: Pos2) -> &mut Self {
        self.fixture.frame(vec![Event::PointerMoved(to)]);
        self
    }

    /// The held button released at `at`, then a frame without input.
    pub(crate) fn release(&mut self, at: Pos2) -> &mut Self {
        self.fixture.release_at(at);
        self
    }
}
