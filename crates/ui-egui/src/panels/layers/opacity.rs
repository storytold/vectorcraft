//! The Opacity slider and field under Search All, shown while Show Opacity in the panel's menu is on (off by default).
//!
//! It uses `transparency.set` with the `ids` from [`controls::opacity_targets`] or the engine's mask editing target.
//! A drag shows each value on the canvas and its release is one undo step. Objects
//! with different opacities show a dash in the field and leave the slider without a value, with its thumb at the start.
//! Locked or hidden rows alone dim both controls.

use craft::behavior::{EditEvents, Mixed};
use craft::layers::ui::filter::{FilterBy, LayerFilter, LayerFilterBar};
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::Divider;
use craft::ui::form::{Field, SliderField, SliderFieldLayout};
use craft::ui::layout_components::Stack;
use craft::ui::runtime::env::UnitKind;
use egui::{Rect, Ui};
use serde_json::json;
use vectorcraft_doc::NodeId;

use super::{VectorcraftApp, controls};
use crate::edits::apply_number_event;
use crate::panels::{SelectionTarget, live_run, selection_target};

/// The picked points of gradient meshes, by mesh.
type MeshPoints = Option<Vec<(NodeId, Vec<usize>)>>;

/// What an unfinished value of the control is for: it is dropped when this changes.
type Target = (SelectionTarget, Vec<NodeId>, bool, MeshPoints);

/// What the control shows and sets.
#[derive(Clone, Debug)]
pub(super) struct Shown {
    /// The key the rows were listed at with the document's `uid` and `reverts`, for `targets`.
    listed: (u64, (u64, u64)),
    targets: controls::OpacityTargets,
    /// The picked points of `targets`, which take the opacity in place of their meshes.
    points: MeshPoints,
    /// In percent; `None` where the objects differ or with none.
    opacity: Option<f64>,
}

impl Shown {
    /// The [`Target`] of the control.
    pub(super) fn edit_target(&self, app: &VectorcraftApp) -> Target {
        (selection_target(app), self.targets.ids.clone(), self.targets.masked_object, self.points.clone())
    }
}

/// The picked gradient mesh points of `targets`.
fn mesh_points(app: &VectorcraftApp, targets: &controls::OpacityTargets) -> MeshPoints {
    if targets.masked_object { app.session.mesh_points_picked() } else { app.session.mesh_points_picked_on(&targets.ids) }
}

/// The picked gradient mesh points that the control sets, `None` while Show Opacity is off.
pub(crate) fn opacity_points(app: &VectorcraftApp) -> MeshPoints {
    let shown = app.ui.layers_ui.opacity.as_ref().filter(|_| app.ui.layers_panel.show_opacity)?;
    mesh_points(app, &shown.targets)
}

/// What the control shows in this pass, `None` while Show Opacity is off. It is read again only after the document, the
/// highlighted rows, the selection or the picked mesh points change. The rows are listed before
/// ([`super::refresh_rows`]).
pub(super) fn shown(app: &mut VectorcraftApp) -> Option<Shown> {
    if !app.ui.layers_panel.show_opacity {
        app.ui.layers_ui.opacity = None;
        return None;
    }
    let listed = app.ui.layers_ui.rows.as_ref().map(|(key, document, _)| (*key, *document))?;
    let current = app.ui.layers_ui.opacity.as_ref().is_some_and(|shown| shown.listed == listed && shown.points == opacity_points(app));
    if !current {
        let targets = controls::opacity_targets(app.session.active()?);
        let points = mesh_points(app, &targets);
        let opacity = if targets.masked_object { app.session.transparency_info() } else { app.session.transparency_info_of(&targets.ids) }.opacity;
        app.ui.layers_ui.opacity = Some(Shown { listed, targets, points, opacity });
    }
    app.ui.layers_ui.opacity.clone()
}

/// The filter bar with the control under it, drawn in place of the bar of the panel.
pub(super) struct Header {
    /// Key focus is in Search All.
    pub(super) search_focused: bool,
    /// Where it shows.
    pub(super) rect: Rect,
    /// The edits of the control in this pass, for [`apply`].
    pub(super) edits: Option<Edits>,
}

/// The edits of the control in one pass, in percent.
pub(super) struct Edits {
    events: EditEvents<f64>,
    /// How many of the first events are of the number field left blank, which sets nothing.
    blank: usize,
}

/// Draws the filter bar over `filter`, the control showing `shown` and a line under them.
pub(super) fn header(ui: &mut Ui, filter: &mut LayerFilter, shown: &Shown, target: &Target) -> Header {
    let (mut search_focused, mut edits) = (false, None);
    let on = shown.targets.editable;
    let stack = Stack::new().fill_width().show(ui, |ui, _| {
        search_focused |= LayerFilterBar::new(Bind::bound(&mut *filter)).filter_types([FilterBy::Objects]).show(ui).search_focused();
        let slider = Field::new(tl!("Opacity")).enabled(on).show(ui, |ui, _| {
            SliderField::new(tl!("Opacity"), Bind::given(shown.opacity.map_or(Mixed::Mixed, Mixed::Same)), 0.0..=100.0)
                .layout(SliderFieldLayout::Inline)
                .unit_kind(UnitKind::Percent)
                .step(1.0)
                .typed_decimals(2)
                .enabled(on)
                .edit_target(target)
                .show(ui)
        });
        // A run of the body without events does not replace those of another run.
        if let Some(output) = slider.inner.filter(|output| !output.edit.events.is_empty()) {
            let blank = if output.emptied.is_some() { output.edit.events.len() - output.slid_events } else { 0 };
            edits = Some(Edits { events: output.edit.events, blank });
        }
        Divider::horizontal().show(ui);
    });
    Header { search_focused, rect: stack.output.rect, edits }
}

/// Runs the edits of the control on the objects it showed. A field left blank puts back what its typing previewed.
pub(super) fn apply(app: &mut VectorcraftApp, shown: &Shown, edits: &Edits) {
    let ids: Vec<u64> = shown.targets.ids.iter().map(|id| id.0).collect();
    for (at, event) in edits.events.iter().enumerate() {
        let event = event.clone().map(|percent| (at >= edits.blank).then_some(percent));
        apply_number_event(app, &event, &mut |app, percent, phase| {
            let params = if shown.targets.masked_object { json!({ "opacity": percent }) } else { json!({ "ids": ids, "opacity": percent }) };
            live_run(app, "Opacity", "transparency.set", params, phase);
        });
    }
}
