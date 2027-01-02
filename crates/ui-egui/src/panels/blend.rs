//! Blend panel (Window → Blend): Make, Create Spine (whether new blends get a spine), the Spacing,
//! Orientation, Fill to Stroke as Rings and Blend Stroke Edges of the selected blends (with no blend
//! selected, the options new blends start with), Reverse Front to Back, Reverse Spine, Replace Spine, Expand and
//! Release. Each control runs its Object → Blend command (`object.blend.make`,
//! `object.blend.createSpine`, `object.blend.options` and the others), so a change of the selected
//! blends' spacing or orientation shows on the canvas at once as one undo step. An option in which the
//! selected blends differ is mixed, or blank in a number field, and a value set there goes to each of
//! them. Make is dimmed until two or more objects are selected. Create Spine, Fill to Stroke as Rings
//! and Blend Stroke Edges are always available. Spacing and Orientation are dimmed until a blend or two
//! or more objects are selected, and the other buttons are dimmed until a blend is selected. Type and
//! Ramp are dimmed until the steps of a selected blend follow its spine, and they and Reverse Spine are
//! dimmed while a selected blend was made without a spine.

use std::mem::discriminant;
use std::ops::RangeInclusive;
use std::sync::Arc;

use craft::behavior::{IconId, Mixed};
use craft::ui::buttons::Button;
use craft::ui::choice::{Checkbox, Segmented};
use craft::ui::contract::{Bind, EditResponse, Entry, FieldLabelRole, Props as _, Show as _, ShowContainer as _, SideLabel, clicked};
use craft::ui::display::Divider;
use craft::ui::form::{Field, FieldGroup};
use craft::ui::form::{SliderField, SliderFieldLayout};
use craft::ui::layout_components::Row;
use craft::ui::pickers::Select;
use craft::ui::text::NumberField;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::live::BlendSpineMode;
use vectorcraft_doc::{BlendSpec, NodeId, NodeKind, SymbolPart};

use super::{Live, live_run, selection_len};
use crate::VectorcraftApp;
use crate::dialogs::blend_options::SPACING;
// PLAN: assumed `edits` module path for wg.A16 and `widgets::general_lengths` for cv.B5b
use crate::canvas::general_lengths;
use crate::edits::{EditPath, apply_edits, apply_number};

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

/// The options in which the selected blends differ, and whether Type and Ramp can be set. All are `false` with no blend
/// selected.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Compared {
    /// The spacing modes differ.
    mode: bool,
    /// The spacing modes differ, or the steps or distances of the one mode do.
    spacing: bool,
    orientation: bool,
    easing: bool,
    ramp: bool,
    shift: bool,
    rings: bool,
    stroke_edges: bool,
    /// Type and Ramp can be set: the steps of a blend follow its spine ([`BlendSpec::eases_along_spine`]), and no
    /// blend was made without a spine, for which the command refuses them.
    eases: bool,
}

impl Compared {
    fn of(blends: &[&BlendSpec]) -> Self {
        let Some((first, rest)) = blends.split_first() else { return Self::default() };
        let differs = |same: fn(&BlendSpec, &BlendSpec) -> bool| rest.iter().any(|blend| !same(first, blend));
        Self {
            mode: differs(|a, b| discriminant(&a.spacing) == discriminant(&b.spacing)),
            spacing: differs(|a, b| a.spacing == b.spacing),
            orientation: differs(|a, b| a.orientation == b.orientation),
            easing: differs(|a, b| a.ease.kind == b.ease.kind),
            ramp: differs(|a, b| a.ease.ramp == b.ease.ramp),
            shift: differs(|a, b| a.color_shift == b.color_shift),
            rings: differs(|a, b| a.rings == b.rings),
            stroke_edges: differs(|a, b| a.stroke_edges == b.stroke_edges),
            eases: blends.iter().any(|blend| blend.eases_along_spine()) && !blends.iter().any(|blend| blend.no_spine),
        }
    }
}

/// An option as its control shows it: mixed while the selected blends differ in it (`differs`), else `value`.
fn shown<T>(differs: bool, value: T) -> Mixed<T> {
    if differs { Mixed::Mixed } else { Mixed::Same(value) }
}

/// The label, options key and percentage range for a Ramp or Shift slider, and whether the selected blends differ in it.
struct PercentSlider {
    label: &'static str,
    key: &'static str,
    range: RangeInclusive<f64>,
    differs: bool,
}

/// The Ramp or Shift slider: `slider.key` of `object.blend.options` over `slider.range`. A drag
/// previews the selected blends and its release records one undo step; a change without a drag,
/// from the keyboard, records one at once. A value typed into its field and not yet committed is
/// dropped when the [`EditTarget`] changes, and an enabled field keeps the focus.
fn percent_slider(app: &mut VectorcraftApp, ui: &mut Ui, target: &EditTarget, slider: PercentSlider, value: Option<f64>, on: bool) {
    let PercentSlider { label, key, range, differs } = slider;
    Field::new(label).enabled(on).show(ui, |ui, _| {
        let value = value.unwrap_or(0.0).clamp(*range.start(), *range.end());
        let out = SliderField::new(label, Bind::given(shown(differs, value)), range.clone())
            .layout(SliderFieldLayout::Inline)
            .unit("%")
            .step(1.0)
            .enabled(on)
            .edit_target(target)
            .show(ui);
        apply_edits(app, &out.edit, EditPath::Preview, |app, v, phase| {
            live_run(app, "Blend Options", "object.blend.options", json!({ key: *v }), phase);
        });
    });
}

/// The Steps, Distance, Ramp and Shift draft key: the document uid, how many times File › Revert,
/// Undo or Redo and other rollbacks replaced its content (after which a node id can name another
/// object), as [`crate::panels::SelectionTarget`] counts them, and each selected object id paired
/// with its nearest blend id, or None when it resolves to no blend. Symbol-part selections resolve
/// to no blend, as the Blend commands require. A field drops an unfinished value when this key
/// changes, even when the new target shows the same value. The fields share this key, which is
/// reused until the document or selection changes.
pub(super) type EditTarget = Option<((u64, u64, u64, u64), Arc<Vec<(NodeId, Option<NodeId>)>>)>;

/// The resolved objects also hold the selection's ids, so checking the cache copies no selection.
struct TargetCache {
    document: (u64, u64, u64, u64),
    revision: u64,
    symbol_part: Option<SymbolPart>,
    objects: Arc<Vec<(NodeId, Option<NodeId>)>>,
    compared: Compared,
}

/// The active document's uid with its revert, history restore and rollback counts, and each
/// selected id with its resolved blend id, then how the options of those blends compare. Resolution
/// uses the same nearest-node finder and symbol-part guard as the Blend commands. Unchanged document
/// revisions and selections reuse the resolved objects and the comparison between passes.
pub(super) fn edit_target(app: &VectorcraftApp, ctx: &egui::Context) -> (EditTarget, Compared) {
    let Some(st) = app.session.active() else { return Default::default() };
    let document = (st.uid, st.reverts, st.history_restores, st.rollbacks);
    let key = egui::Id::unique("blend-edit-target");
    if let Some(held) = ctx.data(|d| d.get_temp::<Arc<TargetCache>>(key))
        && held.document == document
        && held.revision == st.revision
        && held.symbol_part == st.selection.symbol_part
        && held.objects.iter().map(|(id, _)| id).eq(st.selection.objects.iter())
    {
        return (Some((document, held.objects.clone())), held.compared);
    }
    let mut find = st.doc.nearest_finder();
    let mut specs: Vec<&BlendSpec> = Vec::new();
    let mut objects: Vec<(NodeId, Option<NodeId>)> = Vec::with_capacity(st.selection.objects.len());
    for id in &st.selection.objects {
        let blend = if st.selection.symbol_part.is_none() { find.nearest(*id, |n| matches!(n.kind, NodeKind::Blend { .. })) } else { None };
        if let Some(NodeKind::Blend { spec, .. }) = blend.map(|n| &n.kind) {
            specs.push(spec);
        }
        objects.push((*id, blend.map(|n| n.id)));
    }
    let (objects, compared) = (Arc::new(objects), Compared::of(&specs));
    let symbol_part = st.selection.symbol_part.clone();
    let cache = TargetCache { document, revision: st.revision, symbol_part, objects: objects.clone(), compared };
    ctx.data_mut(|d| d.insert_temp(key, Arc::new(cache)));
    (Some((document, objects)), compared)
}

/// Applies the edits of the Steps or Distance field through `params`, the `object.blend.options` parameters of a value.
/// With a blend selected (`selected`), the art shows each value of a scrub or a wheel run as it comes and the gesture
/// is one undo step. Without one the value is the spacing new blends start with, a preference no undo step holds: it is
/// set when the gesture ends, so Escape leaves it as it was. The command refuses a distance of 0: the "0" of a "0.5"
/// being typed leaves the blend at the last value it showed, and a 0 entered shows the refusal. (A field drops what is
/// typed when its value changes under it, so the "0" does not put the blend back.)
fn apply_count(app: &mut VectorcraftApp, edit: &EditResponse<Option<f64>>, selected: bool, params: impl Fn(f64) -> Value) {
    apply_number(app, edit, |app, count, phase| match phase {
        Live::Dragging if count <= 0.0 || !selected => {}
        _ if selected => live_run(app, "Blend Options", "object.blend.options", params(count), phase),
        _ => {
            app.run("object.blend.options", params(count)).ok();
        }
    });
}

/// Spacing, Orientation, easing and Shift of the first selected blend, as `object.blend.info` reports them (`info`), each
/// mixed or blank where the selected blends differ (`compared`).
fn settings(app: &mut VectorcraftApp, ui: &mut Ui, info: &Value, target: &EditTarget, compared: Compared) {
    let steps = (!compared.spacing).then(|| info["steps"].as_f64().unwrap_or(5.0));
    let distance = (!compared.spacing).then(|| info["distance"].as_f64().unwrap_or(10.0));
    let selected = info["target"] == "blend";
    let mut change = None;
    let spacing = shown(compared.mode, mode_id(info["spacing"].as_str().unwrap_or("smooth")));
    let spacings: Vec<Entry<&'static str>> = SPACING.iter().map(|(v, l)| Entry::new(*v, tl!(*l))).collect();
    Field::new(tl!("Spacing:")).show(ui, |ui, _| {
        let picked = Select::new(tl!("Spacing:"), Bind::given(spacing), &spacings).show(ui).events.committed().copied();
        if let Some(value) = picked.filter(|value| Mixed::Same(*value) != spacing) {
            // Without a count, each blend already in the mode keeps its own.
            change = Some(json!({ "spacing": value }));
        }
    });
    if spacing == Mixed::Same("distance") {
        Field::new(tl!("Distance:")).show(ui, |ui, _| {
            let out = NumberField::length(tl!("Distance:"), Bind::given(distance), general_lengths(app)).edit_target(target).show(ui);
            apply_count(app, &out.edit, selected, |d| json!({"spacing": "distance", "distance": d}));
        });
    } else {
        // Smooth Color picks the count itself: the field shows the steps, disabled. It is disabled for blends with
        // different modes too.
        let on = spacing == Mixed::Same("steps");
        Field::new(tl!("Steps:")).enabled(on).show(ui, |ui, _| {
            let out =
                NumberField::new(tl!("Steps:"), Bind::given(steps)).range(1.0..=1000.0).commit_decimals(0).enabled(on).edit_target(target).show(ui);
            apply_count(app, &out.edit, selected, |n| json!({"spacing": "steps", "steps": n.round()}));
        });
    }
    let orientations = [
        Entry::new("page", tl!("Align to Page")).icon(IconId::new("dc-blend-align-page")),
        Entry::new("path", tl!("Align to Path")).icon(IconId::new("dc-blend-align-path")),
    ];
    let orientation = shown(compared.orientation, if info["orientation"] == "path" { "path" } else { "page" });
    Field::new(tl!("Orientation:")).show(ui, |ui, _| {
        let picked = Segmented::new(tl!("Orientation:"), Bind::given(orientation), &orientations).show(ui).events.committed().copied();
        if let Some(value) = picked.filter(|value| Mixed::Same(*value) != orientation) {
            change = Some(json!({ "orientation": value }));
        }
    });
    let modes = ["easeIn", "easeOut", "easeInOut", "easeOutIn"];
    let labels = [tl!("Ease In"), tl!("Ease Out"), tl!("Ease In Out"), tl!("Ease Out In")];
    let easings: Vec<Entry<&'static str>> = modes.iter().zip(labels).map(|(m, l)| Entry::new(*m, l)).collect();
    let easing = shown(compared.easing, modes.iter().copied().find(|m| Some(*m) == info["easingType"].as_str()).unwrap_or(modes[0]));
    Field::new(tl!("Type:")).enabled(compared.eases).show(ui, |ui, _| {
        let picked = Select::new(tl!("Type:"), Bind::given(easing), &easings).enabled(compared.eases).show(ui).events.committed().copied();
        if let Some(value) = picked.filter(|value| Mixed::Same(*value) != easing) {
            change = Some(json!({"easingType": value}));
        }
    });
    let ramp = PercentSlider { label: tl!("Ramp:"), key: "ramp", range: 0.0..=100.0, differs: compared.ramp };
    percent_slider(app, ui, target, ramp, info["ramp"].as_f64(), compared.eases);
    let shift = PercentSlider { label: tl!("Shift:"), key: "colorShift", range: -100.0..=100.0, differs: compared.shift };
    percent_slider(app, ui, target, shift, info["colorShift"].as_f64(), selected);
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
    let info = app.session.execute("object.blend.info", &json!({})).unwrap_or_default();
    let (target, compared) = edit_target(app, ui.ctx());
    let rings = shown(compared.rings, info["rings"].as_bool().unwrap_or(false));
    let picked = Checkbox::new(Bind::given(rings)).label(tl!("Fill to Stroke as Rings")).show(ui).events.landed().cloned();
    if let Some(next) = picked.filter(|next| Mixed::Same(*next) != rings) {
        app.run("object.blend.options", json!({ "rings": next })).ok();
    }
    let edges = shown(compared.stroke_edges, info["strokeEdges"].as_bool().unwrap_or(false));
    let picked = Checkbox::new(Bind::given(edges)).label(tl!("Blend Stroke Edges")).show(ui).events.landed().cloned();
    if let Some(next) = picked.filter(|next| Mixed::Same(*next) != edges) {
        app.run("object.blend.options", json!({ "strokeEdges": next })).ok();
    }
    FieldGroup::new(tl!("Blend Options")).enabled(blend || selection_len(app) >= 2).show(ui, |ui, _| settings(app, ui, &info, &target, compared));
    // The button keeps its own name: the label says what it changes.
    Field::new(tl!("Direction:"))
        .side(SideLabel::new().role(FieldLabelRole::Describes))
        .show(ui, |ui, _| action(app, ui, tl!("Reverse Front to Back"), "object.blend.reverseFrontToBack"));
    Divider::horizontal().show(ui);
    actions(app, ui, &[(tl!("Reverse Spine"), "object.blend.reverseSpine"), (tl!("Replace Spine"), "object.blend.replaceSpine")]);
    Divider::horizontal().show(ui);
    actions(app, ui, &[(tl!("Expand"), "object.blend.expand"), (tl!("Release"), "object.blend.release")]);
}
