//! Blend panel (Window → Blend): Make, Create Spine (whether new blends get a spine), the Spacing
//! and Orientation of the selected blend (with no blend selected, the options new blends start
//! with), Reverse Front to Back, Reverse Spine, Replace Spine, Expand and Release. Each control
//! runs its Object → Blend command (`object.blend.make`, `object.blend.createSpine`,
//! `object.blend.options` and the others), so a change of the selected blend's spacing or
//! orientation shows on the canvas at once as one undo step. Make is dimmed until two or more
//! objects are selected. Create Spine is always available. Spacing and Orientation are dimmed until
//! a blend or two or more objects are selected, and the other buttons are dimmed until a blend is
//! selected. Easing and Reverse Spine are dimmed for a blend made without a spine.

use std::ops::RangeInclusive;
use std::sync::Arc;

use craft::behavior::IconId;
use craft::ui::buttons::Button;
use craft::ui::choice::Segmented;
use craft::ui::contract::{Bind, Entry, FieldLabelRole, Props as _, Show as _, ShowContainer as _, SideLabel, clicked};
use craft::ui::display::Divider;
use craft::ui::form::{Field, FieldGroup};
use craft::ui::form::{SliderField, SliderFieldLayout};
use craft::ui::layout_components::Row;
use craft::ui::pickers::Select;
use craft::ui::runtime::focus::{self, FocusTarget};
use craft::ui::text::NumberField;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::live::BlendSpineMode;
use vectorcraft_doc::{NodeId, NodeKind, SymbolPart};

use super::selection_len;
use crate::VectorcraftApp;
use crate::dialogs::blend_options::SPACING;
// PLAN: assumed `edits` module path for wg.A16 and `widgets::general_lengths` for cv.B5b
use crate::canvas::general_lengths;
use crate::edits::{EditPath, apply_edits};

pub const ID: &str = "blend";

/// A button running `cmd`, dimmed while `cmd` is unavailable on the selection.
fn action(app: &mut VectorcraftApp, ui: &mut Ui, label: &'static str, cmd: &str) {
    if clicked(&Button::new(label).enabled(available(app, cmd)).show(ui)) {
        app.run(cmd, json!({})).ok();
    }
}

/// Buttons side by side, each (label, command).
fn actions(app: &mut VectorcraftApp, ui: &mut Ui, row: &[(&'static str, &str)]) {
    Row::new().fill_width().show(ui, |ui, _| {
        for &(label, cmd) in row {
            action(app, ui, label, cmd);
        }
    });
}

/// Can `cmd` run on the selection? Make needs two or more objects, the other commands need a
/// selected blend, and Reverse Spine needs every selected blend to have a spine.
fn available(app: &VectorcraftApp, cmd: &str) -> bool {
    crate::menus::enabled(app, cmd)
        && (cmd != "object.blend.make" || selection_len(app) >= 2)
        && (cmd != "object.blend.reverseSpine" || !selects_blend_without_spine(app))
}

/// Is a blend made without a spine selected? Each selected object counts as its nearest blend,
/// itself or an ancestor, as the Object › Blend commands resolve it, so a key selected with Direct
/// Selection counts as its blend.
fn selects_blend_without_spine(app: &VectorcraftApp) -> bool {
    let Some(st) = app.session.active().filter(|st| st.selection.symbol_part.is_none()) else { return false };
    let mut find = st.doc.nearest_finder();
    st.selection.objects.iter().any(|id| {
        let blend = find.nearest(*id, |n| matches!(n.kind, NodeKind::Blend { .. }));
        matches!(blend.map(|n| &n.kind), Some(NodeKind::Blend { spec, .. }) if spec.no_spine)
    })
}

/// `object.blend.options` parameters for spacing mode `mode`, with the step count and distance
/// the panel shows.
fn spacing_params(mode: &str, steps: f64, distance: f64) -> Value {
    match mode {
        "steps" => json!({"spacing": "steps", "steps": steps}),
        "distance" => json!({"spacing": "distance", "distance": distance}),
        _ => json!({"spacing": "smooth"}),
    }
}

/// The label, options key and percentage range for a Ramp or Shift slider.
struct PercentSlider {
    label: &'static str,
    key: &'static str,
    range: RangeInclusive<f64>,
}

/// The Ramp or Shift slider: `slider.key` of `object.blend.options` over `slider.range`. A drag
/// previews the selected blends and its release records one undo step; a change without a drag,
/// from the keyboard, records one at once. A value typed into its field and not yet committed is
/// dropped when the [`EditTarget`] changes, and an enabled field keeps the focus.
fn percent_slider(app: &mut VectorcraftApp, ui: &mut Ui, target: &EditTarget, slider: PercentSlider, value: Option<f64>, on: bool) {
    let PercentSlider { label, key, range } = slider;
    Field::new(label).enabled(on).show(ui, |ui, _| {
        let shown = value.unwrap_or(0.0).clamp(*range.start(), *range.end());
        // Until the craft-libs pin includes storytold/craft-libs#5024 (`SliderField::edit_target`),
        // which then replaces this: when the edit target changes, the slider field gets a new id salt
        // only if its number field held focus in the last pass or holds it now, so an unfinished
        // value is dropped and never committed to the new target. Otherwise its id stays the same,
        // including during a drag. When the id changes, the focus moves to the new track if the old
        // track holds it now, or to the new number field if the old number field holds it now.
        // Other focus moves keep their destination.
        let held = ui.scope_id().with(("blend-percent-target", key));
        let mut kept = ui.ctx().data(|d| d.get_temp::<PercentField>(held)).unwrap_or_default();
        let previous_round = kept.round;
        if &kept.target != target {
            kept.target = target.clone();
            let ctx = ui.ctx();
            let track_focused = kept.track.is_some_and(|id| focus::has(ctx, id));
            let typed_focused = kept.typed.is_some_and(|id| focus::has(ctx, id));
            if kept.typed_focused || typed_focused {
                kept.round = kept.round.wrapping_add(1);
                kept.hand_off = if track_focused {
                    Some("slider")
                } else if typed_focused {
                    Some("field")
                } else {
                    None
                };
            }
        }
        let out = SliderField::new(label, Bind::given(shown), range.clone())
            .layout(SliderFieldLayout::Inline)
            .unit("%")
            .step(1.0)
            .enabled(on)
            .id_salt(("blend-percent", key, kept.round))
            .show(ui);
        // The slider field's children are keyed "slider" (the track) and "field" (the number field
        // that takes typing). A measuring pass moves no focus, so the hand-off waits for a pass that
        // does.
        let typed = out.edit.response.id.with("field");
        // Disabled children have no focus stop. A request for one can outlive this target.
        if !on {
            kept.hand_off = None;
        } else if ui.input(|i| i.pointer.any_pressed()) {
            // Pointer focus moves settle at the end of the pass against the old ids. When these
            // children are replaced, a primary press on the visible part of the row, on this layer,
            // focuses the new child under it, even if released in this frame. Other button presses
            // cancel the hand-off. SliderField exposes only the whole response; response_of supplies
            // its child rects. A track press gets focus, but its drag cannot start on the replacement
            // this frame.
            let pressed = ui.input(|i| {
                i.events.iter().find_map(|event| match event {
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => Some(*pos),
                    _ => None,
                })
            });
            kept.hand_off = if previous_round != kept.round || kept.hand_off.is_some() {
                let on_row = |at: &egui::Pos2| {
                    out.edit.response.rect.contains(*at) && ui.clip_rect().contains(*at) && ui.ctx().layer_id_at(*at) == Some(ui.layer_id())
                };
                pressed.filter(on_row).and_then(|at| {
                    ["field", "slider"].into_iter().find(|child| {
                        craft::ui::contract::response_of(ui, out.edit.response.id.with(child)).is_some_and(|response| response.rect.contains(at))
                    })
                })
            } else {
                None
            };
        }
        if let Some(child) = kept.hand_off
            && focus::request(ui.ctx(), FocusTarget::Id(out.edit.response.id.with(child)))
        {
            kept.hand_off = None;
        }
        kept.typed_focused = focus::has(ui.ctx(), typed);
        kept.typed = Some(typed);
        kept.track = Some(out.edit.response.id.with("slider"));
        ui.ctx().data_mut(|d| d.insert_temp(held, kept));
        apply_edits(app, &out.edit, EditPath::Preview, |app, v, phase| {
            crate::panels::live_run(app, "Blend Options", "object.blend.options", json!({ key: *v }), phase);
        });
    });
}

/// The Steps, Distance, Ramp and Shift draft key: the document uid, its File › Revert count, and
/// each selected object id paired with its nearest blend id, or None when it resolves to no blend.
/// Symbol-part selections resolve to no blend, as the Blend commands require. A field drops an
/// unfinished value when this key changes, even when the new target shows the same value.
/// [`settings`] reuses this key until the document or selection changes and shares it with its fields.
pub(super) type EditTarget = Option<(u64, u64, Arc<Vec<(NodeId, Option<NodeId>)>>)>;

/// The resolved objects also hold the selection's ids, so checking the cache copies no selection.
struct TargetCache {
    uid: u64,
    revision: u64,
    reverts: u64,
    symbol_part: Option<SymbolPart>,
    objects: Arc<Vec<(NodeId, Option<NodeId>)>>,
}

/// What the Ramp or Shift slider field keeps between passes: the [`EditTarget`] it last showed, the
/// round its id salt is on, the ids of its number field and its track, whether its number field
/// held focus in the last pass, and the child that still needs focus in a new round.
#[derive(Clone, Default)]
struct PercentField {
    target: EditTarget,
    round: u64,
    typed: Option<egui::Id>,
    track: Option<egui::Id>,
    typed_focused: bool,
    hand_off: Option<&'static str>,
}

/// The active document's uid and revert count, with each selected id and its resolved blend id.
/// Resolution uses the same nearest-node finder and symbol-part guard as the Blend commands.
/// Unchanged document revisions and selections reuse the resolved objects between passes.
pub(super) fn edit_target(app: &VectorcraftApp, ctx: &egui::Context) -> EditTarget {
    let st = app.session.active()?;
    let key = egui::Id::unique("blend-edit-target");
    if let Some(held) = ctx.data(|d| d.get_temp::<Arc<TargetCache>>(key))
        && held.uid == st.uid
        && held.revision == st.revision
        && held.reverts == st.reverts
        && held.symbol_part == st.selection.symbol_part
        && held.objects.iter().map(|(id, _)| id).eq(st.selection.objects.iter())
    {
        return Some((st.uid, st.reverts, held.objects.clone()));
    }
    let mut find = st.doc.nearest_finder();
    let objects: Vec<(NodeId, Option<NodeId>)> = st
        .selection
        .objects
        .iter()
        .map(|id| {
            let blend =
                if st.selection.symbol_part.is_none() { find.nearest(*id, |n| matches!(n.kind, NodeKind::Blend { .. })).map(|n| n.id) } else { None };
            (*id, blend)
        })
        .collect();
    let objects = Arc::new(objects);
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            Arc::new(TargetCache {
                uid: st.uid,
                revision: st.revision,
                reverts: st.reverts,
                symbol_part: st.selection.symbol_part.clone(),
                objects: objects.clone(),
            }),
        );
    });
    Some((st.uid, st.reverts, objects))
}

/// Spacing and Orientation, as `object.blend.info` reports them; a change runs
/// `object.blend.options`.
fn settings(app: &mut VectorcraftApp, ui: &mut Ui) {
    let info = app.session.execute("object.blend.info", &json!({})).unwrap_or_default();
    let target = &edit_target(app, ui.ctx());
    let mode = info["spacing"].as_str().unwrap_or("smooth");
    let steps = info["steps"].as_f64().unwrap_or(5.0);
    let distance = info["distance"].as_f64().unwrap_or(10.0);
    let mut change = None;
    let spacings: Vec<Entry<&'static str>> = SPACING.iter().map(|(v, l)| Entry::new(*v, *l)).collect();
    Field::new(tl!("Spacing:")).show(ui, |ui, _| {
        let picked = Select::new(tl!("Spacing:"), Bind::given(mode_id(mode)), &spacings).show(ui).events.committed().copied();
        if let Some(value) = picked.filter(|value| *value != mode) {
            change = Some(spacing_params(value, steps, distance));
        }
    });
    if mode == "distance" {
        Field::new(tl!("Distance:")).show(ui, |ui, _| {
            let out = NumberField::length(tl!("Distance:"), Bind::given(Some(distance)), general_lengths(app)).edit_target(target).show(ui);
            if let Some(d) = out.events.committed().copied().flatten() {
                change = Some(spacing_params("distance", steps, d));
            }
        });
    } else {
        // Smooth Color picks the count itself: the field shows the steps, disabled.
        let on = mode == "steps";
        Field::new(tl!("Steps:")).enabled(on).show(ui, |ui, _| {
            let out = NumberField::new(tl!("Steps:"), Bind::given(Some(steps)))
                .range(1.0..=1000.0)
                .commit_decimals(0)
                .enabled(on)
                .edit_target(target)
                .show(ui);
            if let Some(n) = out.events.committed().copied().flatten() {
                change = Some(spacing_params("steps", n, distance));
            }
        });
    }
    let orientations = [
        Entry::new("page", tl!("Align to Page")).icon(IconId::new("dc-blend-align-page")),
        Entry::new("path", tl!("Align to Path")).icon(IconId::new("dc-blend-align-path")),
    ];
    let orientation = if info["orientation"] == "path" { "path" } else { "page" };
    Field::new(tl!("Orientation:")).show(ui, |ui, _| {
        let picked = Segmented::new(tl!("Orientation:"), Bind::given(orientation), &orientations).show(ui).events.committed().copied();
        if let Some(value) = picked.filter(|value| *value != orientation) {
            change = Some(json!({ "orientation": value }));
        }
    });
    let selected = info["target"] == "blend";
    // Position easing needs a spine to run along: a replaced one, or Align to Path. A blend made
    // without a spine has none, and easing is refused while one is selected.
    let spined =
        info["hasSpine"] != false && (info["spine"]["explicit"] == true || info["orientation"] == "path") && !selects_blend_without_spine(app);
    let modes = ["easeIn", "easeOut", "easeInOut", "easeOutIn"];
    let labels = [tl!("Ease In"), tl!("Ease Out"), tl!("Ease In Out"), tl!("Ease Out In")];
    let easings: Vec<Entry<&'static str>> = modes.iter().zip(labels).map(|(m, l)| Entry::new(*m, l)).collect();
    let easing = modes.iter().copied().find(|m| Some(*m) == info["easingType"].as_str()).unwrap_or(modes[0]);
    Field::new(tl!("Type:")).enabled(selected && spined).show(ui, |ui, _| {
        let picked = Select::new(tl!("Type:"), Bind::given(easing), &easings).enabled(selected && spined).show(ui).events.committed().copied();
        if let Some(value) = picked.filter(|value| *value != easing) {
            change = Some(json!({"easingType": value}));
        }
    });
    percent_slider(
        app,
        ui,
        target,
        PercentSlider { label: tl!("Ramp:"), key: "ramp", range: 0.0..=100.0 },
        info["ramp"].as_f64(),
        selected && spined,
    );
    percent_slider(
        app,
        ui,
        target,
        PercentSlider { label: tl!("Shift:"), key: "colorShift", range: -100.0..=100.0 },
        info["colorShift"].as_f64(),
        selected,
    );
    if let Some(p) = change {
        app.run("object.blend.options", p).ok();
    }
}

/// The `SPACING` id a Spacing select shows for `mode`, Smooth Color for an unknown one.
fn mode_id(mode: &str) -> &'static str {
    SPACING.iter().find(|(v, _)| *v == mode).map_or(SPACING[0].0, |(v, _)| v)
}

/// Create Spine: whether new blends get a spine. It shows the setting new blends take, whatever is
/// selected, and a change runs `object.blend.createSpine`; blends already made keep theirs.
fn create_spine(app: &mut VectorcraftApp, ui: &mut Ui) {
    let current = app.session.prefs.blend_options.unwrap_or_default().create_spine.id();
    let labels = [tl!("Auto"), tl!("Always"), tl!("Never")];
    let entries: Vec<Entry<&'static str>> = BlendSpineMode::ALL.iter().zip(labels).map(|(m, l)| Entry::new(m.id(), l)).collect();
    let mut picked = None;
    Field::new(tl!("Create Spine:")).show(ui, |ui, _| {
        picked = Select::new(tl!("Create Spine:"), Bind::given(current), &entries).show(ui).events.committed().copied();
    });
    if let Some(mode) = picked.filter(|mode| *mode != current) {
        app.run("object.blend.createSpine", json!({ "mode": mode })).ok();
    }
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let blend = crate::menus::enabled(app, "object.blend.release");
    action(app, ui, tl!("Make"), "object.blend.make");
    create_spine(app, ui);
    Divider::horizontal().show(ui);
    FieldGroup::new(tl!("Blend Options")).enabled(blend || selection_len(app) >= 2).show(ui, |ui, _| settings(app, ui));
    // The button keeps its own name: the label says what it changes.
    Field::new(tl!("Direction:"))
        .side(SideLabel::new().role(FieldLabelRole::Describes))
        .show(ui, |ui, _| action(app, ui, tl!("Reverse Front to Back"), "object.blend.reverseFrontToBack"));
    Divider::horizontal().show(ui);
    actions(app, ui, &[(tl!("Reverse Spine"), "object.blend.reverseSpine"), (tl!("Replace Spine"), "object.blend.replaceSpine")]);
    Divider::horizontal().show(ui);
    actions(app, ui, &[(tl!("Expand"), "object.blend.expand"), (tl!("Release"), "object.blend.release")]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    fn app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
        app.run("object.blend.createSpine", json!({"mode": "always"})).unwrap();
        for x in [10, 200] {
            app.run("shape.rectangle", json!({"x": x, "y": 30, "width": 30, "height": 30})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app.run("object.blend.make", json!({})).unwrap();
        app.run("object.blend.options", json!({"spacing": "smooth", "orientation": "path", "easingType": "easeIn", "ramp": 50})).unwrap();
        app
    }

    #[test]
    fn canceled_dropdown_choices_leave_blend_options_and_defaults_unchanged() {
        for label in ["Spacing:", "Type:", "Create Spine:"] {
            let app = app();
            let original = app.session.active().unwrap().doc.clone();
            let revision = app.session.active().unwrap().revision;
            let undo = app.session.active().unwrap().history.undo.len();
            let prefs = serde_json::to_value(app.session.prefs.blend_options).unwrap();
            let mut panel = Panel::new(app, show);
            panel.room(egui::vec2(400.0, 900.0));
            panel.click_role(label, Role::COMBO_BOX);
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            {
                let app = panel.app();
                let state = app.session.active().unwrap();
                assert_eq!(state.doc, original, "canceling {label} keeps the blend");
                assert_eq!(state.revision, revision);
                assert_eq!(state.history.undo.len(), undo);
                assert_eq!(serde_json::to_value(app.session.prefs.blend_options).unwrap(), prefs);
            }
            panel.click_role(label, Role::COMBO_BOX);
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            let info = panel.app().run("object.blend.info", json!({})).unwrap();
            if label == "Create Spine:" {
                assert_eq!(panel.app().session.prefs.blend_options.unwrap().create_spine, BlendSpineMode::Never);
                assert_eq!(panel.app().session.active().unwrap().doc, original);
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
            } else {
                assert_eq!(
                    if label == "Spacing:" { &info["spacing"] } else { &info["easingType"] },
                    if label == "Spacing:" { "steps" } else { "easeOut" }
                );
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
                panel.app().run("edit.undo", json!({})).unwrap();
                assert_eq!(panel.app().session.active().unwrap().doc, original);
            }
        }
    }

    #[test]
    fn canceled_step_and_distance_typing_leaves_the_blend_and_history_unchanged() {
        for (mode, label, key, typed, value) in [("steps", "Steps:", "steps", "12", 12.0), ("distance", "Distance:", "distance", "24 pt", 24.0)] {
            let mut app = app();
            app.run("object.blend.options", json!({"spacing": mode, "steps": 5, "distance": 10})).unwrap();
            let original = app.session.active().unwrap().doc.clone();
            let revision = app.session.active().unwrap().revision;
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, show);
            panel.room(egui::vec2(400.0, 900.0));
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(typed);
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            {
                let app = panel.app();
                let state = app.session.active().unwrap();
                assert_eq!(state.doc, original, "canceling {label} keeps the blend");
                assert_eq!(state.revision, revision);
                assert_eq!(state.history.undo.len(), undo);
            }
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(typed);
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            assert_eq!(panel.app().run("object.blend.info", json!({})).unwrap()[key], value);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
            panel.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }
}
