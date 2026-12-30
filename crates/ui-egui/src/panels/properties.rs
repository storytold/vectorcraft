//! The Properties panel: sections that change with the selection.

use std::sync::Arc;

use craft::behavior::{ColumnWidth, IconId, Proposal};
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{BodyCx, LabelScheme, Pad, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::FieldGroup;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::patterns::panels::Inspector;

use craft::ui::primitives::IconSpec;
use craft::ui::runtime::commands::CommandRef;
use craft::ui::sections::{HeaderStrength, Panel};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::{LiveShape, Node, NodeId, NodeKind};

use super::{first_selected, section};
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;

/// Run-only state of the Properties panel.
#[derive(Clone, Debug, Default)]
pub struct PropertiesUi {
    /// The Global Edit Options popover is open.
    pub global_edit_open: bool,
    /// The separate Quick Actions panel's Global Edit Options popover.
    quick_actions_global_edit_open: bool,
    /// The panel's More Options popover is open.
    pub more_options_open: bool,
    /// The Grid Options popover of the Rulers & Grids section is open.
    pub(crate) grid_options_open: bool,
    /// The cache of `appearance_section::edited_strokes_profiled`, keyed by (document uid, revision,
    /// active Appearance row).
    pub edited_profiled: Option<(ProfiledKey, bool)>,
    /// The Quick Actions last listed, with the [`quick_actions_key`] they were listed at.
    quick_actions: Option<(u64, Arc<[quick_actions::Shown]>)>,
    /// The content, the icon preferences and whether Snap Options is hidden, as the sections were last measured for them.
    measured: Option<(u64, crate::icons::ToolIcons, bool)>,
    /// The document (uid, revision) the sections were last shown for.
    revision: Option<(u64, u64)>,
    /// An edit made during a drag whose sections are not measured yet.
    measure_pending: bool,
    /// The selection whose Transform field should take the focus when the panel shows it.
    focus_selection: Option<SelectionFocus>,
    /// The Stroke popover that the Appearance rows' Stroke link opens was open when the rows last ran.
    pub(super) stroke_popover_open: bool,
    /// The Tool Options value being typed or scrubbed, not committed yet.
    tool_draft: Option<tool_section::ToolDraft>,
    /// The Control bar option being edited for the active tool.
    pub(crate) bar_tool_draft: Option<tool_section::ToolDraft>,
    /// The values of the tool's option rows during an edit that has not ended.
    rows_draft: Option<tool_rows::RowsDraft>,
    /// The row edit saved on a canvas press while the field may still commit it.
    rows_saved_on_press: Option<tool_rows::RowsSavedOnPress>,
    /// What the tool's option rows remember beside the saved options.
    remembered: tool_rows::Remembered,
}

impl PropertiesUi {
    /// Focus, edits and nested controls need a real body pass while they are active.
    pub(crate) fn memo_pending(&self) -> bool {
        self.focus_selection.is_some()
            || self.tool_draft.is_some()
            || self.rows_draft.is_some()
            || self.rows_saved_on_press.is_some()
            || self.global_edit_open
            || self.more_options_open
            || self.grid_options_open
            || self.stroke_popover_open
    }

    /// The panel remeasures the edited sections when the interaction ends.
    pub(crate) fn memo_measure_pending(&self) -> bool {
        self.measure_pending
    }
}

#[derive(Clone, Debug)]
struct SelectionFocus {
    content: u64,
    selection: vectorcraft_doc::Selection,
    flyout_frame: Option<u64>,
}

impl SelectionFocus {
    fn ready(&mut self, ui: &Ui, in_flyout: bool) -> bool {
        field_ready(ui, in_flyout, &mut self.flyout_frame)
    }
}

/// Whether a field drawn in this run of its panel can take a focus that a command asked for: not in a run that only
/// measures. A newly opened flyout gives one of its group's controls the focus after it draws the panel, so a field
/// `in_flyout` waits for the frame after the first one, which `flyout_frame` keeps.
pub(crate) fn field_ready(ui: &Ui, in_flyout: bool, flyout_frame: &mut Option<u64>) -> bool {
    if ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx()) {
        return false;
    }
    let frame = ui.ctx().cumulative_frame_nr();
    if in_flyout && *flyout_frame.get_or_insert(frame) == frame {
        ui.ctx().request_repaint();
        return false;
    }
    true
}

/// Reveal Properties and focus the Rotate field of the selected artwork once it is drawn.
pub(crate) fn focus_selection(app: &mut VectorcraftApp) -> Result<Value, String> {
    // A rejected command must not leave an earlier focus request waiting for the panel.
    app.ui.properties_panel.focus_selection = None;
    if app.ui.screen_mode >= 3 {
        return Err("panels can't be shown in Presentation Mode".into());
    }
    if app.session.tool_id() == "artboard" || first_selected(app).is_none() || app.selection_box().is_none() {
        return Err("select artwork with editable transform properties first".into());
    }
    if !crate::panel_docking::visible(app, "properties") {
        crate::panel_docking::reveal_panel(app, "properties")?;
    }
    // Activate the requested tab even when another icon opened its group.
    app.run("window.panel.activate", json!({"panel": "properties"}))?;
    app.ui.properties_panel.focus_selection = Some(SelectionFocus {
        content: content_key(app),
        selection: app.session.active().map(|st| st.selection.clone()).unwrap_or_default(),
        flyout_frame: None,
    });
    Ok(json!({"field": "rotate"}))
}

/// Discard a request after the shell has applied this pass's panel visibility.
pub(crate) fn cancel_hidden_focus(app: &mut VectorcraftApp) {
    cancel_inactive_focus(app);
    if !crate::panel_docking::panels_shown(app) {
        app.ui.properties_panel.focus_selection = None;
    }
}

/// Discard a request when Properties closes, minimizes or loses its active tab. Shell visibility
/// is checked after its pass so a queued reveal can finish before a hidden panel is rejected.
pub(crate) fn cancel_inactive_focus(app: &mut VectorcraftApp) {
    use crate::panel_docking::{flyout_tab, group_minimized, layout_of, showing};
    let layout = layout_of(&app.ui);
    if app.ui.properties_panel.focus_selection.is_some()
        && (app.ui.screen_mode >= 3
            || !showing(&app.ui, "properties")
            || group_minimized(layout, "properties")
            || flyout_tab(layout, "properties").is_some_and(|front| front != "properties"))
    {
        app.ui.properties_panel.focus_selection = None;
    }
}

/// Closes the popovers of the Properties and Quick Actions panels while their panel is out of view: closed, minimized,
/// behind another tab or hidden with the other panels. A popover left open would open again, and take the focus, when
/// the panel comes back. Runs after the shell's pass, which decides what shows.
pub(crate) fn close_hidden_popovers(app: &mut VectorcraftApp) {
    use crate::panel_docking::panel_body_shown;
    if !panel_body_shown(app, "properties") {
        super::close_properties_paint_popover(app);
        let state = &mut app.ui.properties_panel;
        state.global_edit_open = false;
        state.more_options_open = false;
        state.grid_options_open = false;
        state.stroke_popover_open = false;
    }
    if !panel_body_shown(app, QUICK_ACTIONS_ID) {
        app.ui.properties_panel.quick_actions_global_edit_open = false;
    }
}

/// The key of [`PropertiesUi::edited_profiled`]: (document uid, revision, active Appearance row).
type ProfiledKey = (u64, u64, Option<usize>);

/// Two equal columns: the Quick Actions and the paired buttons of the sections.
const HALVES: [ColumnWidth; 2] = [ColumnWidth::fill(1.0); 2];

/// One Quick Actions button: its label and the command it runs.
#[derive(Clone, Debug)]
pub(crate) struct QuickAction {
    /// The button's label.
    pub label: &'static str,
    /// The command the button runs.
    pub command: &'static str,
}

/// The independently dockable panel exposing the Properties Quick Actions.
pub(crate) const QUICK_ACTIONS_ID: &str = "quickActions";

/// Show just the actions for the current document, artboard or artwork, using the same buttons
/// as Properties. User-customized actions stay shared while a popover belongs to its own panel.
pub(crate) fn show_quick_actions(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else {
        app.ui.properties_panel.quick_actions_global_edit_open = false;
        super::empty_state(ui, "dc-actions", tl!("No document open"), tl!("Open a document to see its quick actions."));
        return;
    };
    let n_sel = st.selection.len();
    let n_artboards = st.doc.artboards.len();
    if app.session.tool_id() == "artboard" {
        app.ui.properties_panel.quick_actions_global_edit_open = false;
        artboard_sections::quick_actions_buttons(ui, n_artboards);
    } else if let Some(first) = first_selected(app) {
        if n_sel == 1 && matches!(&first.kind, NodeKind::Image(_)) {
            super::image_trace::trace_button(app, ui);
        }
        quick_action_buttons(app, ui);
        let mut open = app.ui.properties_panel.quick_actions_global_edit_open;
        appearance_section::global_edit_row_with_flag(app, ui, &mut open);
        app.ui.properties_panel.quick_actions_global_edit_open = open;
    } else {
        app.ui.properties_panel.quick_actions_global_edit_open = false;
        if super::transform::selected_guides(app).is_some() {
            super::empty_state(ui, "dc-actions", tl!("No Quick Actions"), tl!("Select artwork to see its quick actions."));
        } else {
            document_sections::quick_actions_buttons(ui);
        }
    }
}

/// The panel for what is selected: the selection's kind as its heading, then its sections (Edit
/// Artboards' with the Artboard tool; with no art or ruler guide selected, the document's, after the active tool's Tool
/// Options when no slice is selected either and the tool's options are a dialog
/// ([`crate::toolbar::has_options_dialog`])).
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    super::transform::end_interrupted_rotate_preview(app, ui);
    let inspector = Inspector::new(tl!("Properties")).title_strength(HeaderStrength::Quiet);
    let Some(key) = target_key(app) else {
        close_paint_popovers(app, ui);
        close_grid_options(app, ui);
        close_selection_popovers(app, ui);
        // The panel's own empty state, inside the roomy pad: the inspector's notice has no pad of its own.
        inspector.target("no-document").show(ui, |ui, _| {
            super::empty_state(ui, "settings", tl!("No document open"), tl!("Open a document to see its properties."));
        });
        return;
    };
    let n_sel = app.session.active().map_or(0, |st| st.selection.len());
    let anchors = crate::chrome::anchor_controls(app);
    let first = first_selected(app);
    // Edit Artboards (the Artboard tool): the active artboard, whatever is selected.
    let editing_artboards = app.session.tool_id() == "artboard";
    // Ruler guides selected on their own (a click on one): their position.
    let guides = super::transform::selected_guides(app);
    if editing_artboards || (first.is_none() && guides.is_some()) {
        close_paint_popovers(app, ui);
    }
    // The document's sections, which hold the Grid Options button, show with nothing selected.
    if editing_artboards || first.is_some() || guides.is_some() {
        close_grid_options(app, ui);
    }
    if editing_artboards || first.is_none() {
        close_selection_popovers(app, ui);
    }
    let header = heading(first.as_deref(), n_sel, editing_artboards, guides.is_some());
    let content = content_key(app);
    if app
        .ui
        .properties_panel
        .focus_selection
        .as_ref()
        .is_some_and(|target| target.content != content || app.session.active().is_none_or(|st| st.selection != target.selection))
    {
        app.ui.properties_panel.focus_selection = None;
    }
    let revision = app.session.active().map(|st| (st.uid, st.revision));
    let prefs = &app.session.prefs;
    let measured = (content, crate::icons::ToolIcons::of(prefs), prefs.hide_properties_snap_options);
    let content_changed = app.ui.properties_panel.measured.replace(measured) != Some(measured);
    let edited = std::mem::replace(&mut app.ui.properties_panel.revision, revision) != revision;
    // A drag on the canvas, or a scrubbed field, moves the revision on every pointer move without changing which
    // sections show: the sections are measured again for an edit once the drag ends, not on each move. The edit stays
    // pending until then, also when the release itself does not move the revision.
    let dragging = app.session.active().is_some_and(|st| st.interaction.is_some() || st.undo_group.is_some());
    let pending = app.ui.properties_panel.measure_pending || edited;
    let changed = content_changed || (pending && !dragging);
    app.ui.properties_panel.measure_pending = pending && !changed;
    let pen = pen_options(app);
    let mut sections = |ui: &mut Ui, _: &mut BodyCx<'_>| {
        // The reference panel's labels end in a colon beside fields that keep their own width.
        Stack::new().fill_width().labels(LabelScheme::Form).show(ui, |ui, _| {
            if pen {
                section(tl!("Pen")).show(ui, |ui, _| crate::canvas::parametric::auto_relations(app, ui));
            }
            if editing_artboards {
                artboard_sections::artboard_sections(app, ui);
            } else if first.is_none() {
                match guides {
                    Some(guides) => transform_section::guide_sections(app, ui, guides),
                    None => {
                        if tool_section::eligible(app) {
                            tool_section::tool_section(app, ui);
                        }
                        document_sections::document_sections(app, ui);
                    }
                }
            } else {
                body(app, ui, first.as_deref(), n_sel, anchors);
            }
        });
    };
    // The panel `Inspector::show` makes, shown here so that new sections are measured before they are placed and the
    // frame is not discarded and drawn again.
    let mut panel = Panel::new(header).titled().strength(HeaderStrength::Quiet).labels(LabelScheme::Inspector).pad(Pad::None);
    // Memoized sections take their IDs from this panel. The Pen header inserts
    // a sibling above them, so keep its layout separate across tool switches.
    panel = panel.id_salt(egui::IdSalt::new((key, pen)));
    if changed {
        #[cfg(test)]
        SECTION_MEASURES.with(|n| n.set(n.get() + 1));
        let _ = panel.measure_in(ui, Proposal::Size(ui.available_size()), &mut sections);
    }
    panel.show(ui, sections);
}

/// Drop only the Properties paint popovers when their anchor rows disappear.
fn close_paint_popovers(app: &mut VectorcraftApp, ui: &Ui) {
    if ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    super::close_properties_paint_popover(app);
    app.ui.properties_panel.stroke_popover_open = false;
}

fn pen_options(app: &VectorcraftApp) -> bool {
    app.session.prefs.parametric_relations && app.session.tool_id() == "pen" && !app.ui.control_bar
}

/// Closes the Grid Options popover when its button is not shown, so it does not open again with the button.
fn close_grid_options(app: &mut VectorcraftApp, ui: &Ui) {
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        app.ui.properties_panel.grid_options_open = false;
    }
}

/// Closes More Options and the Global Edit Options when no artwork's sections show their buttons.
fn close_selection_popovers(app: &mut VectorcraftApp, ui: &Ui) {
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        app.ui.properties_panel.more_options_open = false;
        app.ui.properties_panel.global_edit_open = false;
    }
}

/// What the sections show besides the document's revision: the document, the selection, the tool and isolation mode.
fn content_key(app: &VectorcraftApp) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    app.session.tool_id().hash(&mut h);
    (app.session.prefs.parametric_relations, pen_options(app)).hash(&mut h);
    if let Some(st) = app.session.active() {
        let selection = &st.selection;
        (st.uid, st.isolation, &selection.objects, selection.key, selection.target, &selection.slices).hash(&mut h);
        for (id, anchors) in &selection.anchors {
            (id, anchors.len()).hash(&mut h);
        }
        for (id, segments) in &selection.segments {
            (id, segments.len()).hash(&mut h);
        }
    }
    h.finish()
}

/// The document's uid: production's field ids do not change with the selection, so neither does the key and the
/// scroll position stays.
fn target_key(app: &VectorcraftApp) -> Option<u64> {
    app.session.active().map(|st| st.uid)
}

fn relation_buttons(app: &VectorcraftApp, ui: &mut Ui) {
    let relations = crate::canvas::parametric::relation_tiles(app);
    let show_relation = |ui: &mut Ui, kind| {
        let glyph = crate::canvas::parametric::RelationGlyph(kind);
        let command = CommandRef::with_params("sketch.choose", json!({ "kind": kind }));
        let name = tl!(kind.label());
        IconButton::command(IconSpec::glyph(&glyph), command).label(name).tooltip(name).show(ui);
    };
    Row::new().wrap(true).show(ui, |ui, _| {
        let Some((&last, preceding)) = relations.split_last() else {
            let name = tl!("Choose points or edges…");
            IconButton::command(IconId::new("link"), "sketch.panel").label(name).tooltip(name).show(ui);
            return;
        };
        for &kind in preceding {
            show_relation(ui, kind);
        }
        // Keep More beside the last action when the dock is narrowed.
        Row::new().show(ui, |ui, _| {
            show_relation(ui, last);
            let name = tl!("All relations and dimensions");
            IconButton::command(IconId::new("ellipsis"), "sketch.panel").label(name).tooltip(name).show(ui);
        });
    });
}

/// The sections of a selection, in the reference order.
fn body(app: &mut VectorcraftApp, ui: &mut Ui, first: Option<&Node>, n_sel: usize, anchors: crate::chrome::AnchorControls) {
    let kind = first.map(|n| &n.kind);
    if n_sel == 1
        && let Some(NodeKind::Group { clip: true, children }) = kind
    {
        let has_contents = children.len() > 1;
        Grid::new(&HALVES).show(ui, |ui, _| {
            Button::command("object.clippingMask.editMask").label(tl!("Edit Clipping Path")).show(ui);
            if has_contents {
                Button::command("object.clippingMask.editContents").label(tl!("Edit Contents")).show(ui);
            }
        });
    }
    selection_sections::transform(app, ui);
    // The Gradient tool: the gradient's type and, for a freeform one, how clicks add points (#921).
    if app.session.tool_id() == "gradient" {
        section(tl!("Gradient")).show(ui, |ui, _| {
            FieldGroup::new(tl!("Gradient")).show(ui, |ui, _| {
                super::gradient::type_row(app, ui);
                super::gradient::draw_radios(app, ui);
            });
        });
    }
    let is_image = n_sel == 1 && matches!(kind, Some(NodeKind::Image(_)));
    if is_image || (n_sel == 1 && matches!(kind, Some(NodeKind::PlacedDocument(_)))) {
        object_sections::image_section(app, ui);
    }
    if let Some((preset, view)) = crate::panels::image_trace::selected_trace(app) {
        object_sections::trace_section(app, ui, &preset, view);
    }
    if let Some(oop) = object_sections::selected_objects_on_path(app) {
        object_sections::objects_on_path_section(app, ui, &oop);
    }
    graph::section(app, ui);
    if matches!(kind, Some(NodeKind::Text(_))) {
        type_sections(app, ui);
    }
    if crate::dialogs::dimension::selected(app).is_some() {
        crate::dialogs::dimension::properties_section(app, ui);
    }
    appearance_section::appearance_section(app, ui);
    selection_sections::align(app, ui);
    if app.session.prefs.parametric_relations && matches!(kind, Some(NodeKind::Path { .. })) {
        section(tl!("Relations")).show(ui, |ui, _| relation_buttons(app, ui));
    }
    if n_sel > 1 {
        selection_sections::pathfinder(app, ui);
    }
    if anchors != crate::chrome::AnchorControls::None {
        section(tl!("Anchor Point")).show(ui, |ui, _| crate::chrome::anchor_buttons(app, ui, anchors));
    }
    selection_sections::quick_actions(app, ui, is_image);
}

/// The Pathfinder section, shown for two or more selected objects. Its Shape Mode buttons are the
/// Pathfinder panel's: Alt read from the click, the Compound Shapes setting and selected
/// compound-shape members work here too, and the buttons show the selected members' mode (#6333).
pub(crate) fn pathfinder_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    section(tl!("Pathfinder")).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            super::pathfinder::shape_mode_buttons(app, ui, ["dc-pf-unite", "dc-pf-minus-front", "dc-pf-intersect", "dc-pf-exclude"]);
            more_options(ui, "pathfinder", tl!("More Pathfinder options"));
        });
    });
}

fn quick_action_buttons(app: &mut VectorcraftApp, ui: &mut Ui) {
    // Several images and nothing else: Embed and Unembed… for them, first.
    let images = crate::place::SeveralImages::selected(app);
    let actions = shown_quick_actions(app);
    crate::custom_toolbars::icons::register_for(actions.iter().map(|action| action.id.as_str()).chain(["object.path.outlineStroke", "links.embed"]));
    let rtl = app.ui_direction().is_rtl();
    let tools = crate::icons::ToolIcons::of(&app.session.prefs);
    let mut unite = None;
    Row::new().wrap(true).show(ui, |ui, _| {
        if let Some(images) = &images {
            for action in images.shown(app) {
                let icon = match action {
                    crate::place::LinkAction::Embed => "dc-embed-link",
                    crate::place::LinkAction::Unembed => "link",
                    crate::place::LinkAction::EditOriginal => "external-link",
                };
                if Button::new(action.label()).icon(IconId::new(icon)).show(ui).clicked() {
                    images.run(app, action);
                }
            }
        }
        for (i, action) in actions.iter().enumerate() {
            unite = unite.or(quick_actions::button(ui, action, (i, actions.len()), rtl, tools));
        }
        unite = unite.or(quick_actions::more_button(app, ui, &actions));
    });
    // Unite is the Pathfinder panel's Shape Mode: Alt, read from the click, and the Compound Shapes setting make a
    // compound shape, and selected compound-shape members take the mode (#6333).
    if let Some(alt) = unite {
        let members = !vectorcraft_engine::cmd::selected_member_modes(&app.session).is_empty();
        super::pathfinder::shape_mode(app, "unite", vectorcraft_doc::ShapeMode::Add, members, alt);
    }
}

/// Refresh inputs for the action definitions. The dock compares what's shown after this refresh.
/// The fonts are left out: they change while the installed ones are scanned and when one is loaded, and the default
/// actions lay type out only where it masks art selected with a Live Paint group.
fn quick_actions_key(app: &VectorcraftApp) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    crate::icons::ToolIcons::of(&app.session.prefs).hash(&mut h);
    app.session.tool_id().hash(&mut h);
    app.session.tool_wants_text().hash(&mut h);
    app.session.tool_composing().hash(&mut h);
    app.session.active().map(|st| (st.uid, st.reverts, st.revision, st.isolation)).hash(&mut h);
    if let Some(ctx) = &app.ui_ctx {
        crate::dock::inputs::selection(app, ctx).hash(&mut h);
    }
    crate::i18n::current().code().hash(&mut h);
    app.any_dialog_open().hash(&mut h);
    if app.ui.quick_actions.is_empty() {
        // Merge Live Paint reads the art that masks show, which a plug-in's effect on a mask can change.
        vectorcraft_render::effects::plugin_revision().hash(&mut h);
        // These checks can change whether a default is listed. Their published values
        // avoid reclassifying the selected artwork after unrelated shell commands.
        for id in [
            "object.repeat.options",
            "type.createOutlines",
            "ui.retype",
            "type.retype",
            "object.lock",
            "object.isolate",
            "object.clippingMask.make",
            "object.path.offsetPath",
            "object.path.simplify",
            "object.arrange.bringToFront",
            "object.group",
            "object.ungroup",
        ] {
            app.menus.states.get(&CommandRef::new(id)).map(|state| state.is_enabled()).hash(&mut h);
        }
    } else {
        // Arranged menu items may have dynamic labels and additional selection requirements.
        crate::menus::model::state_key(app, None).hash(&mut h);
        if let Some(ctx) = &app.ui_ctx {
            crate::dock::inputs::text_context(app, ctx).hash(&mut h);
        } else {
            super::character::text_editing(app).hash(&mut h);
        }
        app.ui.quick_actions.hash(&mut h);
    }
    app.session.prefs.ungroup_keeps_clipping_masks.hash(&mut h);
    h.finish()
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has listed the Quick Actions.
    pub(crate) static QUICK_ACTION_LISTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many times this thread has measured the panel's sections before showing them.
    pub(crate) static SECTION_MEASURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Refresh the derived action list before the dock decides whether it can replay.
pub(crate) fn prepare_memo(app: &mut VectorcraftApp) {
    if app.session.tool_id() != "artboard" && app.session.active().is_some_and(|st| !st.selection.objects.is_empty()) {
        refresh_quick_actions(app);
    }
}

/// The key [`prepare_memo`] refreshes the Quick Actions on, while they show: a key that differs from the one the
/// cache was built for means the panel lists other actions.
pub(crate) fn quick_actions_version(app: &VectorcraftApp) -> Option<u64> {
    let has_actions = app.session.tool_id() != "artboard" && app.session.active().is_some_and(|st| !st.selection.objects.is_empty());
    has_actions.then(|| quick_actions_key(app))
}

/// The displayed definitions and command states. The cache's refresh key is internal to Properties.
pub(crate) fn memo_quick_actions(app: &VectorcraftApp) -> impl PartialEq + Send + Sync + use<> {
    let has_actions = app.session.tool_id() != "artboard" && app.session.active().is_some_and(|st| !st.selection.objects.is_empty());
    has_actions.then(|| {
        let actions = app.ui.properties_panel.quick_actions.as_ref().map(|(_, actions)| Arc::clone(actions)).unwrap_or_default();
        let state = |run: &CommandRef| app.menus.states.get(run).cloned();
        let states = actions.iter().map(|action| state(&action.run)).collect::<Vec<_>>();
        (actions, states, state(&CommandRef::new("select.globalEdit")))
    })
}

/// [`quick_actions::shown`], listed again only when [`quick_actions_key`] changed.
fn shown_quick_actions(app: &mut VectorcraftApp) -> Arc<[quick_actions::Shown]> {
    refresh_quick_actions(app);
    app.ui.properties_panel.quick_actions.as_ref().map(|(_, actions)| Arc::clone(actions)).unwrap_or_default()
}

fn refresh_quick_actions(app: &mut VectorcraftApp) {
    let key = quick_actions_key(app);
    if app.ui.properties_panel.quick_actions.as_ref().is_some_and(|(kept, _)| *kept == key) {
        return;
    }
    let actions = quick_actions::shown(app).into();
    app.ui.properties_panel.quick_actions = Some((key, actions));
}

/// The ellipsis button that shows the panel `panel` for the section's further options.
fn more_options(ui: &mut Ui, panel: &str, tip: &'static str) {
    IconButton::command(IconId::new("ellipsis"), CommandRef::with_params("window.panel", json!({ "panel": panel }))).label(tip).show(ui);
}

/// The Quick Actions the selection offers, in order.
#[cfg(test)]
pub(crate) fn quick_actions(app: &mut VectorcraftApp) -> Vec<QuickAction> {
    prioritized_actions(app).into_iter().filter_map(|(action, on)| on.then_some(action)).collect()
}

/// The order used on the panel and when initializing a custom list.
fn prioritized_actions(app: &mut VectorcraftApp) -> Vec<(QuickAction, bool)> {
    let mut actions = default_actions(app);
    let priority: &[&str] = match quick_actions::kind(app) {
        Some("type") => &["ui.findAndReplace", "type.createOutlines", "ui.retype"],
        Some("image") => {
            &["ui.cropImage", "object.maskImage", crate::addons::image::REMOVE_BACKGROUND, "ui.retype", crate::panels::concept_vector::OPEN]
        }
        Some("path") => &["object.expandShape", "object.path.offsetPath", "object.path.simplify", "ui.recolorDialog"],
        Some("group") => &["object.isolate", "object.ungroup", "ui.recolorDialog"],
        Some("multiple") => &["object.group", "object.clippingMask.make", quick_actions::UNITE, "livePaint.merge"],
        _ => &[],
    };
    actions.sort_by_key(|(action, _)| priority.iter().position(|command| *command == action.command).unwrap_or(priority.len()));
    actions
}

/// Every default Quick Action in order, paired with whether the selection offers it.
pub(crate) fn default_actions(app: &mut VectorcraftApp) -> Vec<(QuickAction, bool)> {
    #[cfg(test)]
    QUICK_ACTION_LISTS.with(|n| n.set(n.get() + 1));
    let n_sel = super::selection_len(app);
    let first = first_selected(app);
    let kind = first.as_deref().map(|n| &n.kind);
    let (has_group, all_vector) = app.session.active().map_or((false, false), |st| {
        let kinds = || st.selection.objects.iter().map(|id| st.doc.node(*id).map(|node| &node.kind));
        (
            kinds().any(|kind| matches!(kind, Some(NodeKind::Group { .. }))),
            kinds().all(|kind| matches!(kind, Some(NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }))),
        )
    });
    // With Ungroup Keeps Clipping Masks on, Ungroup is offered only when a selected object it acts on is a group
    // that is neither a clip group nor a clipping path.
    let ungroups =
        has_group && (!app.session.prefs.ungroup_keeps_clipping_masks || vectorcraft_engine::cmd::selection_has_ungroup_target(&app.session));
    let is_live = matches!(kind, Some(NodeKind::Path { live: Some(l), .. }) if !matches!(**l, LiveShape::Path { .. }));
    // Blend Options for one selected blend, Merge Live Paint for a Live Paint group selected with more to merge into
    // it, as the Properties panel overview lists them
    // (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/properties-panel-overview.html>,
    // <https://helpx.adobe.com/illustrator/using/blending-objects.html>, #4817).
    let blend_options = n_sel == 1 && matches!(kind, Some(NodeKind::Blend { .. }));
    let merge_live_paint = can_merge_live_paint(app);
    // Repeat Options for one selected repeat, or one object of its source art in isolation mode (#5181).
    let repeat_options = n_sel == 1 && crate::menus::enabled(app, "object.repeat.options");
    let is_image = n_sel == 1 && matches!(kind, Some(NodeKind::Image(_)));
    let mut actions = vec![];
    let mut add = |on: bool, label: &'static str, command: &'static str| actions.push((QuickAction { label, command }, on));
    add(n_sel > 1, tl!("Group"), "object.group");
    add(n_sel > 1, tl!("Make Clipping Mask"), "object.clippingMask.make");
    add(n_sel > 1 && all_vector, tl!("Unite"), quick_actions::UNITE);
    add(merge_live_paint, tl!("Merge Live Paint"), "livePaint.merge");
    add(blend_options, tl!("Blend Options"), "ui.blendOptions");
    add(repeat_options, tl!("Repeat Options"), "object.repeat.options");
    add(ungroups, tl!("Ungroup"), "object.ungroup");
    add(n_sel == 1 && has_group, tl!("Isolate Group"), "object.isolate");
    add(is_live, tl!("Expand Shape"), "object.expandShape");
    // A dynamic symbol instance with appearance changes of its own: Reset shows the symbol's again.
    add(super::symbols::changed_instances_selected(app), tl!("Reset"), "symbol.instance.reset");
    add(multi_color(app), tl!("Recolor"), "ui.recolorDialog");
    add(is_image, tl!("Crop Image"), "ui.cropImage");
    add(is_image, tl!("Concept to Vector"), crate::panels::concept_vector::OPEN);
    add(is_image, tl!("Mask"), "object.maskImage");
    // Remove Background at once with its defaults.
    let remove_background = crate::addons::image::REMOVE_BACKGROUND;
    add(is_image && crate::menus::enabled(app, remove_background), tl!("Remove Background"), remove_background);
    let has_type = app
        .session
        .active()
        .is_some_and(|st| st.selection.objects.iter().any(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)))));
    // A type selection's own Quick Actions: Create Outlines, Retype and Find and Replace…
    // (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/properties-panel-overview.html>).
    // Retype also accepts outlined paths and placed images through its registered command's selection check.
    let retype = crate::menus::enabled(app, "type.retype") || (has_type && crate::menus::enabled(app, "ui.retype"));
    add(has_type && crate::menus::enabled(app, "type.createOutlines"), tl!("Create Outlines"), "type.createOutlines");
    add(retype, tl!("Retype"), "ui.retype");
    add(has_type, tl!("Find and Replace…"), "ui.findAndReplace");
    add(n_sel > 0, tl!("Offset Path"), "object.path.offsetPath");
    add(n_sel > 0, tl!("Simplify"), "object.path.simplify");
    add(true, tl!("Arrange: Bring to Front"), "object.arrange.bringToFront");
    add(true, tl!("Lock"), "object.lock");
    for (a, on) in &mut actions {
        if *on
            && matches!(
                a.command,
                "object.lock"
                    | "object.isolate"
                    | "object.clippingMask.make"
                    | "object.path.offsetPath"
                    | "object.path.simplify"
                    | "object.arrange.bringToFront"
                    | "object.group"
                    | "object.ungroup"
            )
        {
            *on = crate::menus::enabled(app, a.command);
        }
    }
    actions
}

/// Whether Merge Live Paint can take the selection: a Live Paint group and something more among the selected objects
/// it acts on, an outline to merge, and nothing Live Paint refuses.
fn can_merge_live_paint(app: &VectorcraftApp) -> bool {
    use vectorcraft_tools::builder::{is_live_paint, live_paint_takes};
    let roots = vectorcraft_engine::cmd::selected_root_ids(&app.session);
    app.session.active().is_some_and(|st| {
        let nodes = || roots.iter().filter_map(|id| st.doc.node(*id));
        roots.len() > 1 && nodes().any(is_live_paint) && nodes().all(live_paint_takes)
    }) && shows_live_paint_outline(app, &roots)
}

/// Whether one of `roots`, the outermost selected objects, has an outline for Live Paint that its own clipping masks
/// do not hide; memoised per document revision, which a change of the selection raises too, and per state of the
/// plug-ins and of type layout, which an effect on a mask and a mask made of type read.
fn shows_live_paint_outline(app: &VectorcraftApp, roots: &[NodeId]) -> bool {
    let Some(st) = app.session.active() else { return false };
    let key = (st.uid, st.revision, vectorcraft_render::effects::plugin_revision(), vectorcraft_text::layout_inputs());
    if let Some((_, shows)) = app.canvas.live_paint_outline.get().filter(|(k, _)| *k == key) {
        return shows;
    }
    let shows = roots.iter().filter_map(|id| st.doc.node(*id)).any(|n| vectorcraft_tools::builder::has_live_paint_outline(&st.doc, n));
    app.canvas.live_paint_outline.set(Some((key, shows)));
    shows
}

/// Whether the selection uses more than one colour (`recolor.colors` lists more than one,
/// [`vectorcraft_engine::Session::several_colors_used`]), which offers the Recolor quick action;
/// memoised per document revision.
pub(crate) fn multi_color(app: &mut VectorcraftApp) -> bool {
    let Some(st) = app.session.active() else { return false };
    let key = (st.uid, st.revision);
    if let Some((k, multi)) = app.canvas.multi_color
        && k == key
    {
        return multi;
    }
    let multi = app.session.several_colors_used();
    app.canvas.multi_color = Some((key, multi));
    multi
}

/// How many objects are selected (`n`), as the panel's heading and the status bar's Selected Objects readout show it.
pub(crate) fn object_count(n: usize) -> String {
    crate::i18n::tn(n as u64, "{n} Object", "{n} Objects")
}

/// The panel's heading: what the sections are for (the artboards with the Artboard tool, the
/// selected ruler guides), No Selection with nothing selected (the Document section follows it), else the
/// selection's kind.
fn heading(first: Option<&vectorcraft_doc::Node>, n_sel: usize, editing_artboards: bool, guides: bool) -> String {
    match (first, n_sel) {
        _ if editing_artboards => tl!("Artboard").to_string(),
        (None, _) if guides => tl!("Guides").to_string(),
        (None, _) => tl!("No Selection").to_string(),
        (_, n) if n > 1 => object_count(n),
        (Some(n), _) if crate::panels::image_trace::is_trace(n) => tl!("Image Tracing").to_string(),
        (Some(n), _) => tl!(n.kind_label()).to_string(),
    }
}

/// Whether a field, a dialog or the font menu previews an edit that can change what a type control outside the panels
/// shows ([`selection_sections::previewing`]).
pub(crate) fn previewing_type(app: &VectorcraftApp) -> bool {
    selection_sections::previewing(app) || crate::font_menu::owns_preview(app)
}

mod appearance_section;
mod artboard_sections;
mod document_sections;
mod grid_options;
mod object_sections;
mod selection_sections;
mod tool_rows;
mod tool_section;
mod transform_section;
mod type_sections;

pub(crate) use appearance_section::{GlobalEditKey, global_edit_popover};
pub(crate) use artboard_sections::{ArtboardSizeChoice, artboard_presets, artboard_size_controls, artboard_size_row};
pub(crate) use object_sections::objects_on_path_detachable;
pub(crate) use tool_rows::{RowEdits, range_message};
#[cfg(any(test, feature = "testing"))]
pub(crate) use tool_section::commit_tool_draft;
pub use tool_section::install_tool_draft_input;
#[cfg(any(test, feature = "testing"))]
pub(crate) use tool_section::note_routed_text_input;
pub(crate) use tool_section::{EditTarget, ToolDraft, commit_tool_draft_on_press, drop_unshown_tool_draft, show_number, track_number_draft};
pub use transform_section::transform_section;
pub(crate) use type_sections::focus_off_canvas;
pub use type_sections::type_sections;

pub(crate) mod dynamic_text;
pub(crate) use vectorcraft_ui_dialogs::panels::properties::graph;
pub(crate) mod quick_actions;
pub(crate) mod vertical_align {
    pub use vectorcraft_ui_dialogs::panels::properties::vertical_align::*;

    #[cfg(test)]
    mod tests;
}

#[cfg(test)]
mod tests;
