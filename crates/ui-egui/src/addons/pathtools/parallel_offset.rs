//! The Parallel Offset panel (Path Precision Tools): dockable controls for single-sided
//! parallel curve offsetting (Offset Distance, Arrow Step, Copies, Corners: Miter / Round /
//! Bevel, Miter Limit, Delete Original Curve, and an icon-only tool activation button on the right
//! edge) with always-on live preview.

use craft::behavior::IconId;
use craft::ui::buttons::ToggleButton;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _};
use craft::ui::display::Text;
use craft::ui::pickers::Select;
use craft::ui::text::NumberField;
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind};
use vectorcraft_tools::Overlay;
use vectorcraft_tools::addons::parallel_offset as tool;
use vectorcraft_tools::addons::parallel_offset::geom::{CornerJoin, offset_subpath_copies};

use super::{row, run};
use crate::addons::options_focus;
use crate::canvas::rulers::general_lengths;
use crate::panels::empty_state;
use crate::{VectorcraftApp, fields};

/// The panel's id (`window.panel {panel: "parallelOffset"}`).
pub const ID: &str = "parallelOffset";
/// The menu command that selects the Parallel Offset Tool and reveals this panel.
pub const TOOL_COMMAND: &str = "addon.pathtools.parallelOffsetTool";

/// Most selected paths previewed live on the canvas to keep dragging responsive.
const MAX_PREVIEW_PATHS: usize = 64;
/// Most subpaths previewed across all selected paths in one pass.
const MAX_PREVIEW_SUBPATHS: usize = 256;

const CORNER_ENTRIES: [(&str, &str); 3] = [("miter", "Miter"), ("round", "Round"), ("bevel", "Bevel")];

/// Object › Plug-ins › Path Precision Tools › Parallel Offset Tool.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    app.try_select_tool(tool::ID)?;
    crate::panel_docking::reveal_panel(app, ID)
}

/// Read the current Parallel Offset tool options with defaults.
struct Options {
    distance: f64,
    step: f64,
    count: u32,
    side: f64,
    joins: CornerJoin,
    miter_limit: f64,
    delete_original: bool,
}

fn read_options(app: &VectorcraftApp) -> Options {
    let opts = app.session.tool_options_of(tool::ID);
    Options {
        distance: opts.get("distance").and_then(Value::as_f64).unwrap_or(tool::DISTANCE),
        step: opts.get("step").and_then(Value::as_f64).unwrap_or(tool::STEP),
        count: opts.get("count").and_then(Value::as_u64).map_or(tool::COUNT, |c| c as u32),
        side: opts.get("side").and_then(Value::as_f64).unwrap_or(1.0),
        joins: opts.get("joins").and_then(Value::as_str).and_then(CornerJoin::from_key).unwrap_or(CornerJoin::Miter),
        miter_limit: opts.get("miterLimit").and_then(Value::as_f64).unwrap_or(tool::MITER_LIMIT),
        delete_original: opts.get("deleteOriginal").and_then(Value::as_bool).unwrap_or(false),
    }
}

/// Collect editable path node IDs from `root` (matching `addon.pathtools.parallelOffset`).
fn collect_editable_paths(doc: &Document, id: NodeId, out: &mut Vec<NodeId>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    let Some(node) = doc.node(id) else { return };
    if !node.visible || node.locked || node.is_template() || !doc.is_editable(id) {
        return;
    }
    match &node.kind {
        NodeKind::Path { guide: false, .. } => {
            if !out.contains(&id) {
                out.push(id);
            }
        }
        NodeKind::Compound { children, .. } | NodeKind::Group { children, .. } => {
            for c in children {
                collect_editable_paths(doc, c.id, out, limit);
            }
        }
        _ => {}
    }
}

fn selected_paths(app: &VectorcraftApp, limit: usize) -> Vec<NodeId> {
    let Some(st) = app.session.active() else { return vec![] };
    let mut out = Vec::new();
    for &id in &st.selection.objects {
        collect_editable_paths(&st.doc, id, &mut out, limit);
    }
    out
}

/// Always-on live preview overlays while the Parallel Offset panel is visible and another tool
/// (e.g. Selection) is active. When the Parallel Offset Tool itself is active, the tool owns its
/// own hover, direction arrows, and live preview so a newly created offset does not show a stray
/// preview before the user picks it.
pub(crate) fn preview_overlays(app: &mut VectorcraftApp, pass: u64) -> Vec<Overlay> {
    if app.ui.parallel_offset_shown_pass.is_none_or(|shown| pass.saturating_sub(shown) > 1) {
        return vec![];
    }
    if app.session.tool_id() == tool::ID {
        return vec![];
    }
    let Some(st) = app.session.active() else { return vec![] };
    let targets = selected_paths(app, MAX_PREVIEW_PATHS);
    if targets.is_empty() {
        return vec![];
    }
    let opts = read_options(app);
    let signed = opts.distance * if opts.side < 0.0 { -1.0 } else { 1.0 };
    let mut overlays = Vec::new();
    let mut subpaths_seen = 0usize;
    for id in targets {
        let Some(node) = st.doc.node(id) else { continue };
        let NodeKind::Path { path, .. } = &node.kind else { continue };
        for sp in &path.subpaths {
            if subpaths_seen >= MAX_PREVIEW_SUBPATHS {
                return overlays;
            }
            subpaths_seen += 1;
            for copy in offset_subpath_copies(sp, signed, opts.count, opts.joins, opts.miter_limit) {
                overlays.push(Overlay::Path { path: copy.to_bezpath(), color: tool::PREVIEW_RED, width: 1.5, dashed: false });
            }
        }
    }
    overlays
}

/// Show the dockable Parallel Offset panel.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    app.ui.parallel_offset_shown_pass = Some(ui.ctx().cumulative_pass_nr());
    if app.session.active().is_none() {
        empty_state(ui, "dc-parallel-offset", tl!("No document"), tl!("Open a document to offset paths."));
        return;
    }

    let tool_active = app.session.tool_id() == tool::ID;
    let opts = read_options(app);
    let lengths = general_lengths(app);
    let mut updates = Map::new();

    let focus = options_focus::take(app, ui, tool::ID);
    let dist_field = |ui: &mut Ui| {
        let field =
            fields::size_field(ui, tl!("Offset Distance"), Some(opts.distance), lengths).range(tool::DISTANCE_RANGE.0..=tool::DISTANCE_RANGE.1);
        let field = match focus {
            Some(focus) => field.request_focus(focus),
            None => field,
        };
        field.show(ui).edit.events.landed().and_then(|v| *v)
    };
    let mut activate_tool = None;
    let dist_update = ui
        .horizontal(|ui| {
            let d = row(ui, "Distance", "parallel-offset-distance", dist_field);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                activate_tool = ToggleButton::new(tl!("Parallel Offset Tool"), Bind::given(tool_active))
                    .icon(IconId::new("dc-parallel-offset"))
                    .icon_only()
                    .tooltip(tl!("Activate Parallel Offset Tool"))
                    .show(ui)
                    .value()
                    .copied();
            });
            d
        })
        .inner;
    if activate_tool == Some(true) && !tool_active {
        run(app, "tool.select", json!({ "tool": tool::ID }));
    }
    if let Some(d) = dist_update {
        updates.insert("distance".into(), json!(d));
    }

    let step_field = |ui: &mut Ui| {
        fields::size_field(ui, tl!("Arrow Step"), Some(opts.step), lengths)
            .range(tool::STEP_RANGE.0..=tool::STEP_RANGE.1)
            .tooltip(tl!("Distance increment when pressing Up/Down arrows"))
            .show(ui)
            .edit
            .events
            .landed()
            .and_then(|v| *v)
    };
    let step_update = ui
        .horizontal(|ui| {
            let s = row(ui, "Step", "parallel-offset-step", step_field);
            Text::new(tl!("(for up, down arrow)")).show(ui);
            s
        })
        .inner;
    if let Some(s) = step_update {
        updates.insert("step".into(), json!(s));
    }

    let count_field = |ui: &mut Ui| {
        let field = NumberField::new(tl!("Copies"), Bind::given(Some(f64::from(opts.count))))
            .range(f64::from(tool::COUNT_RANGE.0)..=f64::from(tool::COUNT_RANGE.1))
            .fixed_decimals(0);
        field.show(ui).edit.events.landed().and_then(|v| *v).map(|v| v.round() as u64)
    };
    if let Some(c) = row(ui, "Copies", "parallel-offset-count", count_field) {
        updates.insert("count".into(), json!(c));
    }

    let corner_entries: Vec<Entry<&'static str>> = CORNER_ENTRIES.iter().map(|&(k, label)| Entry::new(k, tl!(label))).collect();
    let corner_field = |ui: &mut Ui| Select::new(tl!("Corners"), Bind::given(opts.joins.as_str()), &corner_entries).show(ui).events.landed().copied();
    if let Some(joins) = row(ui, "Corners", "parallel-offset-joins", corner_field) {
        updates.insert("joins".into(), json!(joins));
    }

    if opts.joins == CornerJoin::Miter {
        let miter_field = |ui: &mut Ui| {
            let field = NumberField::new(tl!("Miter Limit"), Bind::given(Some(opts.miter_limit)))
                .range(tool::MITER_LIMIT_RANGE.0..=tool::MITER_LIMIT_RANGE.1)
                .fixed_decimals(2);
            field.show(ui).edit.events.landed().and_then(|v| *v)
        };
        if let Some(m) = row(ui, "Miter Limit", "parallel-offset-miter", miter_field) {
            updates.insert("miterLimit".into(), json!(m));
        }
    }

    if let Some(on) = Checkbox::new(Bind::given(opts.delete_original)).label(tl!("Delete Original Curve")).show(ui).value().copied() {
        updates.insert("deleteOriginal".into(), json!(on));
    }

    if !updates.is_empty() {
        run(app, "tool.setOption", json!({ "tool": tool::ID, "values": updates }));
        ui.ctx().request_repaint();
    }

    Text::new(tl!(
        "Click a curve on the canvas, then click either side to create the parallel offset. Use Up/Down arrows to adjust the offset distance."
    ))
    .show(ui);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;

    #[test]
    fn live_preview_emits_overlays_by_default_while_panel_is_visible() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let id = app.run("shape.line", json!({"x1": 100, "y1": 50, "x2": 100, "y2": 200})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();

        // Panel not shown yet -> no preview overlays.
        assert!(preview_overlays(&mut app, 10).is_empty());

        // Render panel -> live preview is always on -> overlays emitted.
        let mut panel = Panel::new(app, show);
        panel.frame();
        let pass = panel.ctx().cumulative_pass_nr();
        assert_eq!(preview_overlays(&mut panel.app(), pass).len(), 1);

        // Increase copies to 3 -> 3 live preview curves immediately.
        panel.app().run("tool.setOption", json!({"tool": tool::ID, "values": {"count": 3}})).unwrap();
        assert_eq!(preview_overlays(&mut panel.app(), pass).len(), 3);

        // When Parallel Offset Tool itself is active, the tool owns canvas preview directly.
        panel.app().run("tool.select", json!({"tool": tool::ID})).unwrap();
        assert!(preview_overlays(&mut panel.app(), pass).is_empty());
    }
}
