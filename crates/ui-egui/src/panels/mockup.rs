//! Mockup panel (Window → Mockup): artwork laid on a surface of a photo. Make lays the other selected
//! objects on the selected photo (`object.mockup.make`). With a Mockup selected, or something in
//! it, the panel bends the surface, places its corners and moves, scales and turns the artwork on it
//! (`object.mockup.set`), lets the artwork follow the photo's folds or a depth picture
//! (`object.mockup.relief`), opens the artwork for editing (`object.envelope.editContents`),
//! replaces it (`object.mockup.replaceArtwork`) and takes the Mockup apart
//! (`object.mockup.release`). The surface's corners and the artwork are also moved by their handles
//! on the canvas, with the Selection tool.

use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Politeness, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::form::{Field, FieldGroup, SliderField, SliderFieldLayout};
use craft::ui::layout_components::Row;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::text::NumberField;
use egui::{IdSalt, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use super::live_run;
use crate::VectorcraftApp;
use crate::canvas::general_lengths;
use crate::edits::{EditPath, apply_edits, apply_number};

/// The panel's id (`window.panel {panel: "mockup"}`).
pub const ID: &str = "mockup";

const SET: &str = "object.mockup.set";
/// The undo step of a changed value, as `object.mockup.set` names it.
const EDIT: &str = "Edit Mockup";

/// A button that is dimmed unless `on`; its click.
fn button(ui: &mut Ui, label: &'static str, on: bool) -> bool {
    clicked(&Button::new(label).enabled(on).show(ui))
}

/// A slider of the percentage `value`, whose changes set `params` of it.
fn percent(app: &mut VectorcraftApp, ui: &mut Ui, target: IdSalt, label: &'static str, low: f64, value: f64, params: impl Fn(f64) -> Value) {
    Field::new(label).show(ui, |ui, _| {
        let out = SliderField::new(label, Bind::given(value), low..=100.0)
            .layout(SliderFieldLayout::Inline)
            .unit("%")
            .step(1.0)
            .edit_target(target)
            .show(ui);
        apply_edits(app, &out.edit, EditPath::Preview, |app, v, phase| live_run(app, EDIT, SET, params(*v), phase));
    });
}

/// The one selected image outside the Mockup `mockup`, which can be read as its depth picture.
fn depth_picture(app: &VectorcraftApp, mockup: u64) -> Option<NodeId> {
    let st = app.session.active()?;
    let mut images = st.selection.objects.iter().copied().filter(|id| {
        let image = st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Image(_)));
        image && !st.doc.ancestry(*id).unwrap_or_default().contains(&NodeId(mockup))
    });
    images.next().filter(|_| images.next().is_none())
}

/// Draws the panel: Make Mockup, and the settings of the selected Mockup or how to make one.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let selected = vectorcraft_engine::cmd::mockup::selected_mockup(&app.session);
    if button(ui, tl!("Make Mockup"), crate::menus::enabled(app, "object.mockup.make")) {
        app.run("object.mockup.make", json!({})).ok();
    }
    let info = selected.and_then(|id| app.session.execute("object.mockup.info", &json!({ "id": id.0 })).ok());
    let Some(info) = info else {
        let how = tl!("Select a photo and the artwork to lay on it, then click Make Mockup. The artwork stays editable.");
        Notice::new(Tone::Neutral, how.to_owned()).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        return;
    };
    let mockup = &info["id"];
    let target = super::transform::selection_target(app);
    let number = |v: &Value| v.as_f64().unwrap_or(0.0);

    FieldGroup::new(tl!("Surface")).show(ui, |ui, _| {
        let [down, across] = [number(&info["bend"][0]), number(&info["bend"][1])];
        percent(app, ui, target, tl!("Bend Down:"), -100.0, down, |v| json!({ "id": mockup, "bend": [v, across] }));
        percent(app, ui, target, tl!("Bend Across:"), -100.0, across, |v| json!({ "id": mockup, "bend": [down, v] }));
        if let Some(strength) = info["strength"].as_f64() {
            percent(app, ui, target, tl!("Relief:"), 0.0, strength, |v| json!({ "id": mockup, "strength": v }));
        }
        let mut source = None;
        if button(ui, tl!("Follow Photo Folds"), true) {
            source = Some(json!({ "id": mockup, "source": "photo" }));
        }
        let depth = depth_picture(app, mockup.as_u64().unwrap_or_default());
        if button(ui, tl!("Use Selected Depth Picture"), depth.is_some())
            && let Some(depth) = depth
        {
            source = Some(json!({ "id": mockup, "source": "depth", "depth": depth.0 }));
        }
        if button(ui, tl!("Remove Relief"), !info["strength"].is_null()) {
            source = Some(json!({ "id": mockup, "source": "none" }));
        }
        if let Some(params) = source {
            app.run("object.mockup.relief", params).ok();
        }
    });

    corner_fields(app, ui, target, &info);

    FieldGroup::new(tl!("Artwork")).show(ui, |ui, _| {
        let fields = [
            ("x", tl!("Horizontal:"), "%", -10_000.0..=10_000.0),
            ("y", tl!("Vertical:"), "%", -10_000.0..=10_000.0),
            ("width", tl!("Width:"), "%", 0.1..=10_000.0),
            ("height", tl!("Height:"), "%", 0.1..=10_000.0),
            ("rotation", tl!("Rotation:"), "°", -360.0..=360.0),
        ];
        for (key, label, unit, range) in fields {
            Field::new(label).id_salt(key).show(ui, |ui, _| {
                let out = NumberField::new(label, Bind::given(Some(number(&info["placement"][key]))))
                    .range(range.clone())
                    .unit(unit)
                    .id_salt(key)
                    .edit_target(target)
                    .show(ui);
                apply_number(app, &out.edit, |app, v, phase| {
                    live_run(app, EDIT, SET, json!({ "id": mockup, "placement": {key: v} }), phase);
                });
            });
        }
        let editing = info["editing"] == true;
        if button(ui, if editing { tl!("Done Editing Artwork") } else { tl!("Edit Artwork") }, true) {
            edit_artwork(app, &info, !editing);
        }
    });

    Row::new().fill_width().show(ui, |ui, _| {
        for (label, command) in [(tl!("Replace Artwork"), "object.mockup.replaceArtwork"), (tl!("Release"), "object.mockup.release")] {
            if button(ui, label, crate::menus::enabled(app, command)) {
                app.run(command, json!({})).ok();
            }
        }
    });
}

/// The places of the surface's corners from the rulers' origin, as the canvas handles set them. They
/// are all dimmed when a corner has no place on the page, as past the vanishing line of a distorted
/// photo.
fn corner_fields(app: &mut VectorcraftApp, ui: &mut Ui, target: IdSalt, info: &Value) {
    let labels = [
        [tl!("Top Left X:"), tl!("Top Left Y:")],
        [tl!("Top Right X:"), tl!("Top Right Y:")],
        [tl!("Bottom Right X:"), tl!("Bottom Right Y:")],
        [tl!("Bottom Left X:"), tl!("Bottom Left Y:")],
    ];
    let (origin, lengths) = (app.ruler_origin(), general_lengths(app));
    let placed = info["corners"].as_array().is_some_and(|corners| !corners.iter().any(Value::is_null));
    FieldGroup::new(tl!("Corners")).show(ui, |ui, _| {
        for (corner, labels) in labels.into_iter().enumerate() {
            for (axis, (label, zero)) in labels.into_iter().zip([origin.x, origin.y]).enumerate() {
                Field::new(label).show(ui, |ui, _| {
                    let now = info["corners"][corner][axis].as_f64().map(|v| v - zero);
                    let out = NumberField::length(label, Bind::given(now), lengths).enabled(placed).edit_target(target).show(ui);
                    apply_number(app, &out.edit, |app, v, phase| {
                        let mut corners = info["corners"].clone();
                        corners[corner][axis] = json!(v + zero);
                        live_run(app, EDIT, SET, json!({ "id": info["id"], "corners": corners }), phase);
                    });
                });
            }
        }
    });
}

/// Opens the flat artwork of the Mockup `info` describes for editing, or lays it on its surface again
/// and selects the Mockup.
fn edit_artwork(app: &mut VectorcraftApp, info: &Value, editing: bool) {
    let command = "object.envelope.editContents";
    if app.run("select.set", json!({ "ids": [info["artwork"]] })).is_ok() && app.run(command, json!({ "editing": editing })).is_ok() && !editing {
        app.run("select.set", json!({ "ids": [info["id"]] })).ok();
    }
}
