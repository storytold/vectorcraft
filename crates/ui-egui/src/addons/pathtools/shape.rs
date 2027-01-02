//! The Parametric Shape panel (Path Precision Tools): the selected parametric shape's numbers as
//! fields (kind, count, size, rotation, the kind's own values, corner radius, slice angles), edited with
//! `addon.pathtools.shape.set`; with no shape selected, the same fields set the Parametric Shape
//! Tool's next shape (`tool.setOption`). Convert turns selected plain shapes into parametric ones.
//! Canceling a field edit or a Shape choice restores its opening value: on a selected shape the
//! edit is one undo step that the cancel takes back, and the tool's next shape keeps its option.
//! For the tool's next shape, a highlighted Shape entry applies only once it is chosen. Open Slice
//! draws a slice as an open path, without the straight edges to the shape's center.

use craft::behavior::{EditEvent, EditEvents, GestureId};
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, Sizing, clicked};
use craft::ui::display::{Divider, Text};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft::ui::text::NumberField;
use craft_geom::Point;
use egui::{IdSalt, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_tools::addons::parametric_shape::{
    self as tool, MAX_COUNT, MAX_SIZE, MIN_COUNT, MIN_SIZE, ParametricShape, ShapeKind, apply, read, read_drawn,
};
use vectorcraft_ui_dialogs::range_note::note_range;

use super::{place, row, run};
use crate::addons::options_focus;
use crate::canvas::rulers::general_lengths;
use crate::edits::{EditPath, apply_event};
use crate::field_grid::halves;
use crate::panels::empty_state;
use crate::panels::properties::report_range;
use crate::panels::transform::shape_edit_target;
use crate::{VectorcraftApp, fields};

/// The panel's id (`window.panel {panel: "parametricShape"}`).
pub const ID: &str = "parametricShape";

/// The kind's name in the interface.
fn kind_label(kind: ShapeKind) -> &'static str {
    match kind {
        ShapeKind::Rectangle => "Rectangle",
        ShapeKind::Ellipse => "Ellipse",
        ShapeKind::Polygon => "Polygon",
        ShapeKind::Star => "Star",
        ShapeKind::Ring => "Ring",
        ShapeKind::Arrow => "Arrow",
        ShapeKind::Cross => "Cross",
        ShapeKind::Heart => "Heart",
        ShapeKind::Gear => "Gear",
        ShapeKind::Bubble => "Speech Bubble",
    }
}

/// The labels of the kind's own values `a` and `b`.
fn value_labels(kind: ShapeKind) -> [&'static str; 2] {
    match kind {
        ShapeKind::Star | ShapeKind::Ring => ["Inner Radius", ""],
        ShapeKind::Arrow => ["Head", "Shaft"],
        ShapeKind::Cross => ["Offset", "Thickness"],
        ShapeKind::Heart => ["Depth", "Point"],
        ShapeKind::Gear => ["Tooth Height", ""],
        ShapeKind::Bubble => ["Tail", "Tip"],
        ShapeKind::Rectangle | ShapeKind::Ellipse | ShapeKind::Polygon => ["", ""],
    }
}

/// The one selected object that reads as a parametric shape.
fn selected(app: &VectorcraftApp) -> Option<(NodeId, ParametricShape)> {
    let st = app.session.active()?;
    match st.selection.objects.as_slice() {
        [id] => st.doc.node(*id).and_then(read).map(|s| (*id, s)),
        _ => None,
    }
}

/// What the panel edits: the selected parametric shape, else the tool's next shape over a 100 × 100 polygon.
pub(super) fn target(app: &VectorcraftApp) -> (Option<NodeId>, ParametricShape) {
    if let Some((id, shape)) = selected(app) {
        return (Some(id), shape);
    }
    let fallback = ParametricShape::new(ShapeKind::Polygon, Point::ZERO, 100.0, 100.0);
    (None, apply(fallback, &app.session.tool_options_of(tool::ID)).unwrap_or(fallback))
}

/// Whether the slice of what the panel edits ([`target`]) is drawn open: shape `id`, else the tool's next shape.
fn slice_open(app: &VectorcraftApp, id: Option<NodeId>) -> bool {
    match id {
        Some(id) => app.session.active().and_then(|st| st.doc.node(id)).and_then(read_drawn).is_some_and(|s| s.slice_open),
        None => app.session.tool_options_of(tool::ID).get("sliceOpen").and_then(Value::as_bool).unwrap_or_default(),
    }
}

/// The Open Slice checkbox, showing `open`: a click's edit, as the params it sends.
fn open_slice_box(ui: &mut Ui, open: bool) -> EditEvents<Option<Value>> {
    Checkbox::new(Bind::given(open))
        .label(tl!("Open Slice"))
        .tooltip(tl!("Draw a slice as an open path, without the straight edges to the center"))
        .show(ui)
        .events
        .map(|on| Some(json!({ "sliceOpen": on })))
}

/// Whether anchors are direct-selected, so that the selection's box is the box around them.
fn anchors_selected(app: &VectorcraftApp) -> bool {
    app.session
        .active()
        .is_some_and(|st| vectorcraft_effects::preview::anchor_bounds_with(&st.selection, &st.doc, app.session.bounds_measure()).is_some())
}

/// Whether something is selected and none of it is a parametric shape Convert could take.
pub(super) fn plain_selected(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| !st.selection.is_empty()) && selected(app).is_none()
}

/// The params a number field's edits send, `to` of each number it leaves; an edit that carries no number
/// sends none, and its gesture still begins and ends.
///
/// Shows `field`; the message of a number past its range goes to `range`.
fn number(ui: &mut Ui, field: NumberField<'_>, range: &mut Option<String>, to: impl Fn(f64) -> Value) -> EditEvents<Option<Value>> {
    let out = field.show(ui);
    note_range(ui, out.out_of_range.as_ref(), range);
    out.edit.events.map(|v| v.map(&to))
}

/// The W or H gesture in progress and the point its values keep in place.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Resize {
    gesture: GestureId,
    /// The `reference` of `addon.pathtools.shape.set`; none keeps the shape's center.
    reference: Option<usize>,
}

/// The `reference` a W or H value of `gesture` sends. The Transform panel and the Control bar share
/// one reference point locator, and W and H keep the point of the shape's bounding box chosen there
/// in place. With anchors direct-selected the locator shows their box, so the shape keeps its center
/// instead (none). Each value of a gesture keeps the point its first one kept: that one clears the
/// direct-selected anchors.
fn resize_reference(app: &mut VectorcraftApp, gesture: Option<GestureId>) -> Option<usize> {
    if let Some(resize) = app.ui.parametric_shape_resize.filter(|resize| Some(resize.gesture) == gesture) {
        return resize.reference;
    }
    let reference = (!anchors_selected(app)).then_some(app.ui.transform_panel.reference_point);
    app.ui.parametric_shape_resize = gesture.map(|gesture| Resize { gesture, reference });
    reference
}

/// Runs `addon.pathtools.shape.set` with `p`, a value of `gesture` or a step of its own (none), on
/// the selected shape `id`.
fn set(app: &mut VectorcraftApp, id: NodeId, gesture: Option<GestureId>, p: &Value) {
    let mut p = p.clone();
    p["id"] = json!(id.0);
    if p.get("width").or_else(|| p.get("height")).is_some()
        && let Some(reference) = resize_reference(app, gesture)
    {
        p["reference"] = json!(reference);
        // The locator's point is on the box the canvas shows.
        if app.session.prefs.bounding_box_stays_square {
            p["basis"] = json!("page");
        }
    }
    run(app, "addon.pathtools.shape.set", p);
}

/// The edit target of the number fields: the [`shape_edit_target`] of the selected shape (none for the tool's next
/// shape) and the id of the shape's kind, which decides what the own values mean.
type FieldTarget = (Option<IdSalt>, &'static str);

/// The fields of the values that depend on the kind of `s`, and its rotation; `edits` gets what they edited this pass.
/// A field drops an unfinished value when `target` changes. `range` gets the message of a number past its field's range.
fn own_values(
    ui: &mut Ui,
    s: &ParametricShape,
    lengths: LengthUnits,
    target: FieldTarget,
    edits: &mut Vec<EditEvents<Option<Value>>>,
    range: &mut Option<String>,
) {
    if s.kind.counted() {
        let count = |ui: &mut Ui| {
            let field = NumberField::new(tl!("Count"), Bind::given(Some(f64::from(s.count)))).range(f64::from(MIN_COUNT)..=f64::from(MAX_COUNT));
            let field = field.fixed_decimals(0).sizing(Sizing::FillWidth).edit_target(target);
            Some(number(ui, field, range, |v| json!({ "count": v })))
        };
        edits.extend(place(ui, "Count", "parametric-shape-count", count));
    }
    let rotation = |ui: &mut Ui| {
        let field = NumberField::new(tl!("Rotation"), Bind::given(Some(s.rotation))).unit_kind(UnitKind::Degrees);
        let field = field.fixed_decimals(1).sizing(Sizing::FillWidth).edit_target(target);
        Some(number(ui, field, range, |v| json!({ "rotation": v })))
    };
    edits.extend(place(ui, "Rotation", "parametric-shape-rotation", rotation));
    // The kind's own values, as percentages of their fraction.
    for ((key, v), (limits, label)) in [("a", s.a), ("b", s.b)].into_iter().zip(s.kind.values().into_iter().zip(value_labels(s.kind))) {
        let Some(r) = limits else { continue };
        let own = |ui: &mut Ui| {
            let field = NumberField::new(tl!(label), Bind::given(Some(v * 100.0))).range(r.min * 100.0..=r.max * 100.0);
            let field = field.unit_kind(UnitKind::Percent).fixed_decimals(0).sizing(Sizing::FillWidth).edit_target(target);
            Some(number(ui, field, range, |x| json!({ key: x / 100.0 })))
        };
        edits.extend(place(ui, label, key, own));
    }
    if s.kind.rounds() {
        let radius = |ui: &mut Ui| {
            let field = fields::size_field(ui, tl!("Corner Radius"), Some(s.radius), lengths).range(0.0..=MAX_SIZE);
            Some(number(ui, field.sizing(Sizing::FillWidth).edit_target(target), range, |v| json!({ "radius": v })))
        };
        edits.extend(place(ui, "Corner Radius", "parametric-shape-radius", radius));
    }
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.active().is_none() {
        empty_state(ui, "dc-parametric-shape", tl!("No document"), tl!("Open a document to draw parametric shapes."));
        return;
    }
    let (id, s) = target(app);
    let target: FieldTarget = (id.map(|_| shape_edit_target(app)), s.kind.id());
    let plain = plain_selected(app);
    let lengths = general_lengths(app);
    if id.is_none() {
        Text::new(tl!("Select a parametric shape to edit it. With none selected, these set the next shape.")).show(ui);
    }
    // Each field's edits this pass, as the params they send.
    let mut edits: Vec<EditEvents<Option<Value>>> = Vec::new();
    let mut range = None;
    let entries: Vec<Entry<ShapeKind>> = ShapeKind::ALL
        .into_iter()
        .map(|k| {
            let label = kind_label(k);
            Entry::new(k, tl!(label))
        })
        .collect();
    let focus = options_focus::take(app, ui, tool::ID);
    let kind = |ui: &mut Ui| {
        // Not the kind, which this list edits.
        let select = Select::new(tl!("Shape"), Bind::given(s.kind), &entries).edit_target(target.0);
        let select = match focus {
            Some(focus) => select.request_focus(focus),
            None => select,
        };
        Some(select.show(ui).events.map(|k| Some(json!({ "kind": k.id() }))))
    };
    let shape = row(ui, "Shape", "parametric-shape-kind", kind).unwrap_or_default();
    halves(ui, "parametric-shape-size", |ui| {
        for (label, key, v) in [("W", "width", s.width), ("H", "height", s.height)] {
            let size = |ui: &mut Ui| {
                let field = fields::size_field(ui, tl!(label), Some(v), lengths).range(MIN_SIZE..=MAX_SIZE);
                Some(number(ui, field.sizing(Sizing::FillWidth).edit_target(target), &mut range, |v| json!({ key: v })))
            };
            edits.extend(place(ui, label, key, size));
        }
    });
    halves(ui, "parametric-shape-values", |ui| own_values(ui, &s, lengths, target, &mut edits, &mut range));
    if s.kind.slices() {
        halves(ui, "parametric-shape-slice", |ui| {
            for (label, key, value) in [("Slice Start", "sliceStart", s.slice_start), ("Slice End", "sliceEnd", s.slice_end)] {
                let angle = |ui: &mut Ui| {
                    let field = NumberField::new(tl!(label), Bind::given(Some(value))).range(0.0..=360.0).unit_kind(UnitKind::Degrees);
                    let field = field.fixed_decimals(1).sizing(Sizing::FillWidth).edit_target(target);
                    Some(number(ui, field, &mut range, |angle| json!({ key: angle })))
                };
                edits.extend(place(ui, label, key, angle));
            }
        });
        edits.push(open_slice_box(ui, slice_open(app, id)));
    }
    Divider::horizontal().show(ui);
    let convert = clicked(&Button::new(tl!("Convert to Parametric Shape")).sizing(Sizing::FillWidth).enabled(plain).show(ui));
    let sliced = app.session.active().is_some_and(|st| {
        st.selection.objects.iter().any(|id| st.doc.is_editable(*id) && st.doc.node(*id).and_then(read).is_some_and(|shape| shape.sliced()))
    });
    let reverse = clicked(&Button::new(tl!("Reverse Slice")).sizing(Sizing::FillWidth).enabled(sliced).show(ui));
    let duplicate = clicked(&Button::new(tl!("Duplicate and Reverse Slice")).sizing(Sizing::FillWidth).enabled(sliced).show(ui));
    report_range(app, range);
    match id {
        // One undo step per gesture; a cancel reverts it.
        Some(id) => {
            for event in shape.iter().chain(edits.iter().flatten()) {
                apply_event(app, event, &EditPath::Scope, &mut |app, p: &Option<Value>, _| {
                    if let Some(p) = p {
                        set(app, id, event.id(), p);
                    }
                });
                if matches!(event, EditEvent::Commit { .. } | EditEvent::Cancel { .. }) {
                    app.ui.parametric_shape_resize.take_if(|resize| Some(resize.gesture) == event.id());
                }
            }
        }
        // The value each field holds after its events: a cancel's is the opening value. A Shape entry
        // applies once it is chosen, since a new kind resets the kind's own count and values.
        None => {
            // An edit that began on a shape no longer selected is canceled without a value, and its undo step ends.
            for event in shape.iter().chain(edits.iter().flatten()).filter(|event| matches!(event, EditEvent::Cancel { .. })) {
                apply_event(app, event, &EditPath::Scope, &mut |_, _: &Option<Value>, _| {});
                app.ui.parametric_shape_resize.take_if(|resize| Some(resize.gesture) == event.id());
            }
            for values in shape.committed().into_iter().chain(edits.iter().filter_map(EditEvents::landed)).flatten() {
                run(app, "tool.setOption", json!({ "tool": tool::ID, "values": values }));
            }
        }
    }
    if convert {
        run(app, "addon.pathtools.shape.convert", json!({}));
    } else if reverse {
        run(app, "addon.pathtools.shape.reverseSlice", json!({}));
    } else if duplicate {
        run(app, "addon.pathtools.shape.duplicateReverseSlice", json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    use vectorcraft_tools::{PointerEvent, PointerKind};

    include!("../../tests/support/addons/pathtools/shape/tests.rs");

    /// The tool's next shape from the tool options `options`.
    fn next_shape(options: &Value) -> ParametricShape {
        let fallback = ParametricShape::new(ShapeKind::Polygon, Point::ZERO, 100.0, 100.0);
        apply(fallback, options).unwrap()
    }

    /// Double-clicks the canvas with the Parametric Shape Tool and answers the shape it places.
    fn draw_next(app: &mut VectorcraftApp) -> ParametricShape {
        app.run("select.set", json!({"ids": []})).unwrap();
        app.select_tool(tool::ID);
        let view = app.view_info();
        crate::canvas::dispatch(app, &PointerEvent::new(PointerKind::DoubleClick, 150.0, 150.0), view);
        let (_, shape) = selected(app).expect("the double-click places a selected parametric shape");
        shape
    }

    #[test]
    fn canceling_a_next_shape_field_restores_the_tool_option_and_enter_keeps_it() {
        for &(kind, label, key, text) in TYPED {
            for cancel in [false, true] {
                let mut panel = Panel::new(app(kind), show);
                let before = panel.app().session.tool_options_of(tool::ID);
                let doc = panel.app().session.active().unwrap().doc.clone();
                let undo = undo_len(&panel.app());
                panel.click_role(label, Role::SPIN_BUTTON);
                panel.key(Key::A, Modifiers::COMMAND);
                panel.type_text(text);
                panel.frame();
                let proposed = panel.app().session.tool_options_of(tool::ID);
                assert_ne!(proposed[key], before[key], "{label} changes the next shape while typing");
                if cancel {
                    panel.key(Key::Escape, Modifiers::NONE);
                    assert_eq!(panel.app().session.tool_options_of(tool::ID), before, "{label} restores on Escape");
                } else {
                    panel.key(Key::Enter, Modifiers::NONE);
                }
                panel.frame();
                let kept = if cancel { before.clone() } else { proposed.clone() };
                assert_eq!(panel.app().session.tool_options_of(tool::ID), kept, "{label}, canceled: {cancel}");
                assert!(panel.shows(label), "{label}: the panel stays open");
                let mut app = panel.app();
                assert_eq!(app.session.active().unwrap().doc, doc, "{label} only changes the tool's next shape");
                assert_eq!(undo_len(&app), undo, "{label} adds no undo step");
                let drawn = draw_next(&mut app);
                assert_eq!(drawn, ParametricShape { center: drawn.center, ..next_shape(&kept) }, "{label}: the next shape drawn");
            }
        }
    }

    #[test]
    fn canceling_a_next_shape_kind_keeps_the_tool_options_and_enter_chooses_it() {
        let mut app = app("gear");
        app.run("tool.setOption", json!({"tool": tool::ID, "values": {"count": 9, "a": 0.5}})).unwrap();
        let mut panel = Panel::new(app, show);
        let before = panel.app().session.tool_options_of(tool::ID);
        panel.click_role("Shape", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.frame();
        assert_eq!(panel.app().session.tool_options_of(tool::ID), before, "a highlighted entry is not applied before it is chosen");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert_eq!(panel.app().session.tool_options_of(tool::ID), before, "Escape keeps the next shape's kind, count and values");
        assert!(panel.shows("Shape"), "the panel stays open");
        {
            let mut app = panel.app();
            let drawn = draw_next(&mut app);
            assert_eq!(drawn, ParametricShape { center: drawn.center, ..next_shape(&before) }, "the next shape drawn keeps the earlier options");
            assert_eq!((drawn.kind, drawn.count), (ShapeKind::Gear, 9));
            app.select_tool("selection");
            app.run("select.set", json!({"ids": []})).unwrap();
        }
        panel.frame();
        panel.click_role("Shape", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        let chosen = panel.app().session.tool_options_of(tool::ID);
        assert_eq!(chosen["kind"], json!("bubble"), "Enter chooses the highlighted kind");
    }

    /// `app_with_shape("gear")` with one of its anchors direct-selected and the top-left reference point chosen.
    fn app_with_selected_anchor() -> (VectorcraftApp, NodeId) {
        let (mut app, id) = app_with_shape("gear");
        app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        app.ui.transform_panel.reference_point = 0;
        assert!(anchors_selected(&app));
        (app, id)
    }

    /// The first value of a size edit clears the direct-selected anchors, and the later ones still keep the
    /// shape's center. The next edit keeps the reference point, which the locator then shows on the shape's box.
    #[test]
    fn every_value_of_a_size_edit_keeps_the_center_with_anchors_direct_selected() {
        for label in ["W", "H"] {
            let (app, id) = app_with_selected_anchor();
            let mut panel = Panel::new(app, show);
            let before = shape_of(&panel.app(), id);
            let size = |shape: &ParametricShape| if label == "W" { shape.width } else { shape.height };
            let undo = undo_len(&panel.app());
            panel.click_role(label, Role::SPIN_BUTTON);
            for value in [160.0, 40.0, 120.0] {
                panel.key(Key::A, Modifiers::COMMAND);
                panel.type_text(&value.to_string());
                panel.frame();
                let typed = shape_of(&panel.app(), id);
                assert!((size(&typed) - value).abs() < 1e-6, "{label} changes the shape while typing: {typed:?}");
                assert!(typed.center.distance(before.center) < 1e-6, "{label} {value}: the center moved to {:?}", typed.center);
            }
            assert!(!anchors_selected(&panel.app()), "{label}: the edit clears the direct-selected anchors");
            panel.key(Key::Enter, Modifiers::NONE);
            panel.frame();
            let was = {
                let mut app = panel.app();
                let committed = shape_of(&app, id);
                assert!(committed.center.distance(before.center) < 1e-6, "{label}: Enter keeps the center: {committed:?}");
                assert_eq!(undo_len(&app), undo + 1, "{label}: the edit is one undo step");
                assert!(app.ui.parametric_shape_resize.is_none(), "{label}: Enter ends the resize");
                app.selection_box().unwrap().reference_point(0)
            };
            panel.type_into(label, "60");
            let mut app = panel.app();
            let next = shape_of(&app, id);
            assert!((size(&next) - 60.0).abs() < 1e-6, "{label}: the next edit resizes the shape: {next:?}");
            let moved = app.selection_box().unwrap().reference_point(0).distance(was);
            assert!(moved < 1e-6, "{label}: the next edit moved the reference point {moved} pt");
            assert!(next.center.distance(before.center) > 1.0, "{label}: the next edit moves the center: {next:?}");
        }
    }

    /// A width typed for one shape and not entered stays with that shape: another shape of the same size and the
    /// tool's next shape keep theirs, and the undo step of the typing has ended.
    #[test]
    fn an_unfinished_width_does_not_reach_another_shape_or_the_next_one() {
        for deselect in [false, true] {
            let (mut app, first) = app_with_shape("gear");
            let params = json!({"kind": "gear", "center": [150, 150], "width": 100, "height": 80, "radius": 2});
            let second = NodeId(app.run("addon.pathtools.shape.create", params).unwrap()["id"].as_u64().unwrap());
            app.run("select.set", json!({"ids": [first.0]})).unwrap();
            let mut panel = Panel::new(app, show);
            let next = next_shape(&panel.app().session.tool_options_of(tool::ID));
            let before = shape_of(&panel.app(), second);
            panel.click_role("W", Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("160");
            panel.frame();
            assert!((shape_of(&panel.app(), first).width - 160.0).abs() < 1e-9, "W changes the shape while typing");
            let ids = if deselect { vec![] } else { vec![second.0] };
            panel.app().run("select.set", json!({ "ids": ids })).unwrap();
            panel.frame();
            assert!(panel.app().edit_scopes.is_empty(), "deselect {deselect}: the typing's undo step has ended");
            assert!(panel.app().ui.parametric_shape_resize.is_none(), "deselect {deselect}: the resize has ended");
            panel.key(Key::Enter, Modifiers::NONE);
            panel.frame();
            let app = panel.app();
            assert!((shape_of(&app, first).width - 160.0).abs() < 1e-9, "deselect {deselect}: the first shape keeps what was typed for it");
            assert_eq!(shape_of(&app, second), before, "deselect {deselect}: the other shape stays");
            assert_eq!(next_shape(&app.session.tool_options_of(tool::ID)), next, "deselect {deselect}: the next shape stays");
        }
    }

    /// A width typed for the next shape and not entered is dropped when the next shape gets another kind.
    #[test]
    fn an_unfinished_width_of_the_next_shape_does_not_reach_another_kind() {
        let mut panel = Panel::new(app("gear"), show);
        panel.click_role("W", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("20+");
        panel.app().run("tool.setOption", json!({"tool": tool::ID, "values": {"kind": "star"}})).unwrap();
        panel.frame();
        panel.type_text("30");
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        let next = next_shape(&panel.app().session.tool_options_of(tool::ID));
        assert_eq!(next.kind, ShapeKind::Star);
        assert!((next.width - 30.0).abs() < 1e-6, "the star takes 30, not 20+30: {next:?}");
    }

    /// The Shape picker drops its highlighted entry when another gear is selected.
    #[test]
    fn a_highlighted_shape_kind_does_not_reach_another_shape() {
        let (mut app, first) = app_with_shape("gear");
        let params = json!({"kind": "gear", "center": [230, 150], "width": 100, "height": 80, "radius": 2});
        let second = NodeId(app.run("addon.pathtools.shape.create", params).unwrap()["id"].as_u64().unwrap());
        app.run("select.set", json!({"ids": [first.0]})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.click_role("Shape", Role::COMBO_BOX);
        // Hover moves the highlight without applying a live preview to the first gear.
        panel.hover("Speech Bubble");
        assert!(panel.shows_role("Speech Bubble", Role::LIST_BOX_OPTION), "the Shape list is open");
        panel.app().run("select.set", json!({"ids": [second.0]})).unwrap();
        panel.frame();
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        let app = panel.app();
        assert_eq!(shape_of(&app, first).kind, ShapeKind::Gear, "the first shape keeps its kind");
        assert_eq!(shape_of(&app, second).kind, ShapeKind::Gear, "the second shape keeps its kind");
    }

    /// With Keep Bounding Box Square to the Page on, W keeps the reference point of the box that the canvas
    /// shows, square to the page, for a shape turned after it was drawn.
    #[test]
    fn a_size_edit_keeps_the_reference_point_of_a_box_kept_square() {
        let (mut app, _) = app_with_shape("gear");
        app.run("object.rotate", json!({"angle": 30})).unwrap();
        app.run("prefs.set", json!({"key": "boundingBoxStaysSquare", "value": true})).unwrap();
        app.ui.transform_panel.reference_point = 0;
        let was = app.selection_box().unwrap();
        assert_eq!(was.angle, 0.0);
        let mut panel = Panel::new(app, show);
        panel.type_into("W", "160");
        let now = panel.app().selection_box().unwrap();
        assert!(now.rect.width() > was.rect.width() + 1.0, "{was:?} became {now:?}");
        assert!(now.reference_point(0).distance(was.reference_point(0)) < 1e-6, "{was:?} became {now:?}");
    }

    #[test]
    fn an_emptied_or_canceled_size_field_puts_back_the_shape_with_anchors_direct_selected() {
        for cancel in [false, true] {
            let (app, id) = app_with_selected_anchor();
            let mut panel = Panel::new(app, show);
            let before = shape_of(&panel.app(), id);
            panel.click_role("W", Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("160");
            panel.frame();
            assert_ne!(shape_of(&panel.app(), id), before, "W changes the shape while typing");
            if cancel {
                panel.key(Key::Escape, Modifiers::NONE);
            } else {
                panel.key(Key::A, Modifiers::COMMAND);
                panel.key(Key::Backspace, Modifiers::NONE);
                panel.key(Key::Enter, Modifiers::NONE);
            }
            panel.frame();
            let app = panel.app();
            assert_eq!(shape_of(&app, id), before, "the shape is where and as large as it was, canceled: {cancel}");
            assert!(app.ui.parametric_shape_resize.is_none(), "the resize ends, canceled: {cancel}");
        }
    }
}
