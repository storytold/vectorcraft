//! Panel bodies: what the dock area ([`crate::panel_docking`]) draws inside a docked, floating or
//! flyout panel.

use craft::ui::contract::{Lazy, MemoKey, MemoProps, MemoView, Props as _, Scroll, ShowContainer as _};
use craft::ui::layout_components::Stack;
use egui::Ui;

use crate::state::DockTab;
use crate::{VectorcraftApp, panels};

/// The panels whose bodies show in a `MemoView` ([`memoized`]): a frame that changes none of what [`BodyInputs`] holds
/// replays the body instead of running it again.
const MEMOIZED: [&str; 17] = [
    "anchorInspector",
    "appearance",
    "assetExport",
    "attributes",
    "character",
    "color",
    "colorThemes",
    "cssProperties",
    "docInfo",
    "flattenerPreview",
    "glyphs",
    "gradient",
    "layers",
    "paragraph",
    "separations",
    "stroke",
    "swatches",
];

/// The memoized panels that show what objects are painted with and what new art takes, and nothing of where objects
/// are: while the active tool drags on the canvas they run again only when [`GestureStyle`] changes, not on every move.
const STYLE_PANELS: [&str; 7] = ["appearance", "character", "color", "gradient", "paragraph", "stroke", "swatches"];

/// The panels shown in a `MemoView` that replays them only while the active tool drags on the canvas: outside such a
/// drag their key changes in every pass ([`Live::EveryPass`]), so every pass runs them, as it runs a panel outside
/// [`MEMOIZED`].
const DRAG_MEMOIZED: [&str; 3] = ["align", "properties", "transform"];

/// What a panel shows of a drag of the active tool on the canvas, which decides the moves that run its body again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DragShows {
    /// What [`GestureStyle`] reads: the panels in [`STYLE_PANELS`], and the Align panel, whose buttons follow the
    /// selection and the artboards.
    Style,
    /// The Layers panel's rows and the selection they mark ([`GestureRows`]), and not the paint [`GestureStyle`] reads.
    Rows,
    /// What [`GestureStyle`] reads and where the selection is ([`GestureGeometry`]): the Transform and Properties
    /// panels, whose fields show the selection's position and size while a drag moves it.
    Geometry,
}

impl DragShows {
    /// What panel `id` shows of a drag; `None` for a panel that runs on every move.
    fn of(id: &str) -> Option<Self> {
        match id {
            "layers" => Some(DragShows::Rows),
            "properties" | "transform" => Some(DragShows::Geometry),
            "align" => Some(DragShows::Style),
            _ if STYLE_PANELS.contains(&id) => Some(DragShows::Style),
            _ => None,
        }
    }

    /// When this panel runs again in this pass: the Layers panel on a new generation of [`GestureRows`], every other
    /// panel on a new generation of [`GestureStyle`]. The Transform and Properties panels also run in every pass in which
    /// [`GestureGeometry`] changed, which a drag that moves the selection does on each move, so their containers measure
    /// as in a body shown directly.
    fn live(self, app: &VectorcraftApp, ctx: &egui::Context) -> Live {
        match self {
            DragShows::Style => Live::Drag(GestureStyle::generation(app, ctx).0, 0),
            DragShows::Rows => Live::Drag(0, GestureRows::generation(app, ctx).0),
            DragShows::Geometry => match GestureGeometry::generation(app, ctx) {
                (_, true) => Live::EveryPass,
                (geometry, false) => Live::Drag(GestureStyle::generation(app, ctx).0, geometry),
            },
        }
    }
}

/// Panel `id`'s contents in the room its group gives it; content taller than the group scrolls in
/// the group's body.
pub(crate) fn panel_body(app: &mut VectorcraftApp, ui: &mut Ui, id: &str) {
    match DockTab::from_id(id) {
        Some(DockTab::Properties) => memoized(app, ui, id, properties_body),
        Some(DockTab::Layers) => memoized(app, ui, id, layers_body),
        Some(DockTab::Libraries) => panels::libraries(app, ui),
        None if matches!(
            id,
            "align"
                | "attributes"
                | "blend"
                | "character"
                | "color"
                | "docInfo"
                | "magicWand"
                | "openType"
                | "paragraph"
                | "pathfinder"
                | "patternOptions"
                | "stroke"
                | "tabs"
                | "transform"
                | "transparency"
        ) =>
        {
            // These panels lay out forms. Collection panels own their scrolling viewport
            // and reserve their own footer outside it.
            let scroll = if empty_state_only(app, id) { Scroll::vertical().overlay().at_rest() } else { Scroll::vertical() };
            Stack::new().id_salt(id).fill().scroll(scroll).show(ui, |ui, _| memoized(app, ui, id, icon_panel_body));
        }
        None => memoized(app, ui, id, icon_panel_body),
    }
}

/// Whether panel `id` is the Character or Paragraph panel showing only its empty state. Its body then scrolls with an
/// overlay bar, which leaves the message its full width: a scroll body measures its content beside the bar's lane, and a
/// message that wraps onto one more line there kept a bar it did not need. This case is temporary: the craft-libs pin
/// bump that includes craft-libs#4898, which fixes the measuring run, removes it and the two `shows_only_empty_state`
/// helpers.
fn empty_state_only(app: &VectorcraftApp, id: &str) -> bool {
    match id {
        "character" => panels::character::shows_only_empty_state(app),
        "paragraph" => panels::paragraph::shows_only_empty_state(app),
        _ => false,
    }
}

/// The Layers panel's body.
fn layers_body(p: &mut BodyProps<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run();
    panels::layers::show(p.app, ui);
}

/// The Properties panel's body.
fn properties_body(p: &mut BodyProps<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run();
    panels::properties::show(p.app, ui);
}

/// An icon panel's body.
fn icon_panel_body(p: &mut BodyProps<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run();
    panels::show_icon_panel(p.app, ui, p.id);
}

/// Shows panel `id`'s `body`: in a `MemoView` keyed on [`BodyInputs`] for a panel in [`MEMOIZED`] or
/// [`DRAG_MEMOIZED`], without recording for moving Properties geometry, and directly for other panels. The body
/// applies its picks in the pass it receives them, and a memoized view runs in every pass the pointer or the focus engages it.
fn memoized(app: &mut VectorcraftApp, ui: &mut Ui, id: &str, body: fn(&mut BodyProps<'_>, &mut Ui)) {
    let listed = MEMOIZED.contains(&id) || DRAG_MEMOIZED.contains(&id);
    #[cfg(test)]
    let memoized = listed && !tests::shown_directly();
    #[cfg(not(test))]
    let memoized = listed;
    // A moving Properties panel must draw live geometry. Avoid recording a body it cannot replay in this pass.
    // Once the geometry stops, its changed generation keys the next recorded body.
    let properties_moving = memoized
        && id == "properties"
        && app.session.interaction_joined_by_tool()
        && !app.session.tool_waiting()
        && GestureGeometry::generation(app, ui.ctx()).1;
    let inputs = (memoized && !properties_moving).then(|| BodyInputs::of(app, ui.ctx(), id));
    let mut props = BodyProps { app, id, inputs };
    if properties_moving {
        // Properties owns its scroll view. Use the MemoView's child scope to preserve field IDs and scroll state.
        let _ = Lazy::new(("panel-body", id), 0.0).show(ui, |ui| body(&mut props, ui));
        return;
    }
    if !memoized {
        body(&mut props, ui);
        return;
    }
    #[cfg(test)]
    if id == "properties"
        && props.app.session.interaction_joined_by_tool()
        && props.inputs.as_ref().is_some_and(|inputs| inputs.live == Live::EveryPass)
    {
        tests::count_live_properties_capture();
    }
    let _ = MemoView::new(("panel-body", id), props, body).shown_out_of_view().show(ui);
}

/// What a panel body shows: the app, read through [`BodyInputs`].
#[derive(MemoProps)]
struct BodyProps<'a> {
    #[memo_props(covered_by = "inputs", reason = "the bodies read the app only where BodyInputs follows it")]
    app: &'a mut VectorcraftApp,
    /// The panel's id.
    id: &'a str,
    /// `None` for a body shown directly.
    inputs: Option<BodyInputs>,
}

/// What can change a panel body from outside it: the active document's edits, selection and view (its revision), the
/// documents open, every command run (panel menus, shortcuts, other panels and dialogs, and the commands a tool runs on
/// the session), a gesture's previews, the active tool and its
/// options (the Type tool's text selection), the fill or stroke in front, a font preview, the fonts and plug-ins
/// installed, the interface language, and panel settings shared with dialogs and popovers.
#[derive(MemoProps)]
struct BodyInputs {
    /// The active document's uid and revision; for a panel with a [`DragShows`] while the active tool drags on the
    /// canvas, the revision of the document the drag previews its edit on.
    document: Option<(u64, u64)>,
    /// How many documents are open.
    documents: usize,
    /// How many commands the app has run.
    commands: u64,
    /// How many commands the session journaled, and how many times it rewrote its journal: a tool runs its commands
    /// on the session without the app (the Gradient tool's click on a stop).
    journal: (usize, u64),
    /// The active tool.
    tool: &'static str,
    /// The active tool's options, as JSON.
    tool_options: String,
    /// Whether the fill is in front of the stroke.
    fill_active: bool,
    /// The options replaced by the Layers Panel Options dialog's OK callback.
    #[memo_props(hash = "the Layers panel's saved display options")]
    layers_options: panels::layers::PanelOptions,
    /// The Color panel's settings, also edited by the paint chip's Color Mixer popover.
    color_options: craft::color_ui::ui::ColorPanelState,
    /// Options shared with the Stroke popover, including the last disabled dash pattern.
    stroke_options: (bool, bool, Option<(Vec<f64>, bool)>),
    /// The Glyphs category can change without a command when the canvas opens its alternates.
    glyphs_category: Option<String>,
    /// The browser state shared with a paint chip's Swatches popover. `None` for every panel but Swatches: no other
    /// body reads it.
    swatches: Option<panels::swatches::BodyInputs>,
    /// Whether the Swatches footer's library button is pressed. `None` for every panel but Swatches.
    swatch_libraries_open: Option<bool>,
    /// Whether a font preview shows in the document.
    font_preview: bool,
    /// While a gesture previews its edit (a scrubbed field, a drag on the canvas) or a tool computes its edit,
    /// [`Live::EveryPass`]: a preview can change what new art takes without a command, so the bodies run in every pass
    /// until it ends. For a panel with a [`DragShows`] while the active tool drags on the canvas, what
    /// [`DragShows::live`] gives instead. [`Live::EveryPass`] in every pass for a panel in [`DRAG_MEMOIZED`] outside
    /// such a drag.
    live: Live,
    /// The fonts and hyphenation exceptions ([`vectorcraft_text::layout_inputs`]).
    fonts: u64,
    /// The plug-ins installed.
    plugins: u64,
    /// The profile catalog generation and its warnings. Only Separations draws those controls.
    separations_profiles: Option<(u64, Vec<String>)>,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
}

impl BodyInputs {
    /// The inputs of panel `id`'s body.
    fn of(app: &VectorcraftApp, ctx: &egui::Context, id: &str) -> Self {
        let swatches = id == "swatches";
        let waiting = app.session.tool_waiting();
        let in_interaction = app.session.in_interaction();
        // Each preview moves the document's revision, so a tool's drag keys these panels on the revision it began from.
        let shows = DragShows::of(id).filter(|_| in_interaction && !waiting && app.session.interaction_joined_by_tool());
        let tool_drag = shows.is_some();
        let live = if let Some(shows) = shows {
            shows.live(app, ctx)
        } else if in_interaction || waiting || DRAG_MEMOIZED.contains(&id) {
            Live::EveryPass
        } else {
            Live::Idle
        };
        let document = app.session.active().map(|d| match &d.interaction {
            Some(it) if tool_drag => (d.uid, it.revision),
            _ => (d.uid, d.revision),
        });
        BodyInputs {
            live,
            document,
            documents: app.session.documents().len(),
            commands: app.run_count,
            journal: (app.session.journal.len(), app.session.journal.rewrites()),
            tool: app.session.tool_id(),
            tool_options: app.session.tool_options().to_string(),
            fill_active: app.session.fill_active,
            layers_options: app.ui.layers_panel.clone(),
            color_options: app.ui.color_panel,
            stroke_options: (app.ui.stroke_panel.hide_options, app.ui.stroke_panel.scale_linked, app.ui.stroke_panel.dash_last.clone()),
            glyphs_category: (id == "glyphs").then(|| app.ui.glyphs_panel.category.clone()),
            swatches: swatches.then(|| panels::swatches::BodyInputs::of(app)),
            swatch_libraries_open: swatches.then(|| panels::library_panel::any_open::<panels::swatches::SwatchLibraries>(&app.ui)),
            font_preview: app.font_preview_owner.is_some(),
            fonts: vectorcraft_text::layout_inputs(),
            plugins: vectorcraft_plugins::registry::revision(),
            separations_profiles: (id == "separations").then(|| {
                // Discovery can change without an app command. Refresh before looking up the
                // memoized body so a fresh listing can invalidate the previous display.
                use vectorcraft_color::cms;
                let (_, warnings) = cms::installed::listing_and_warnings(false);
                (cms::profiles_generation(), warnings)
            }),
            lang: crate::i18n::current(),
        }
    }
}

/// When a panel body runs again besides its other [`BodyInputs`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Live {
    /// Only when another input changes.
    Idle,
    /// In every pass. The key takes the pass number and is marked as changing in every pass, so the containers in the
    /// body measure as they do in a body shown directly instead of measuring afresh in each pass.
    EveryPass,
    /// When one of the generations of what the panel shows of a drag of the active tool changes ([`DragShows::live`]).
    Drag(u64, u64),
}

impl MemoProps for Live {
    fn key(&self, key: &mut MemoKey) {
        match *self {
            Live::Idle => key.feed_hash(&0u8),
            Live::EveryPass => key.changes_every_pass(),
            Live::Drag(style, shown) => key.feed_hash(&(2u8, style, shown)),
        }
    }
}

/// One reading of what a drag can change, kept in the context's memory with the pass it was read in, a generation
/// that moves each time a pass finds it changed, and whether the pass it was read in moved it. The memory holds the
/// pass's reading behind an `Arc`, so each panel after the first in a pass copies only the pass and the generation.
/// Each viewport keeps its own reading: viewports count their passes separately, so a pass in a floating window can
/// have the number of a pass in the main window.
struct Kept<T> {
    pass: u64,
    generation: u64,
    moved: bool,
    seen: Option<std::sync::Arc<T>>,
}

impl<T> Clone for Kept<T> {
    fn clone(&self) -> Self {
        Kept { pass: self.pass, generation: self.generation, moved: self.moved, seen: self.seen.clone() }
    }
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Kept { pass: 0, generation: 0, moved: false, seen: None }
    }
}

impl<T: Send + Sync + 'static> Kept<T> {
    /// The generation of the reading kept under `salt` for this pass's viewport, and whether this pass moved it: `read`
    /// runs once per pass of each viewport, and a reading that `differs` from that viewport's last one, or a missing one,
    /// moves the generation.
    fn generation(ctx: &egui::Context, salt: &'static str, read: impl FnOnce() -> Option<T>, differs: impl FnOnce(&T, &T) -> bool) -> (u64, bool) {
        let id = egui::Id::unique(("dock-gesture", salt, ctx.viewport_id()));
        let pass = ctx.cumulative_pass_nr();
        let mut kept = ctx.data_mut(|d| d.get_temp::<Kept<T>>(id)).unwrap_or_default();
        if kept.seen.is_some() && kept.pass == pass {
            return (kept.generation, kept.moved);
        }
        let seen = read();
        kept.moved = match (kept.seen.as_deref(), seen.as_ref()) {
            (Some(last), Some(now)) => differs(last, now),
            _ => true,
        };
        if kept.moved {
            kept.generation += 1;
        }
        kept.pass = pass;
        kept.seen = seen.map(std::sync::Arc::new);
        let generation = (kept.generation, kept.moved);
        ctx.data_mut(|d| d.insert_temp(id, kept));
        generation
    }
}

/// What a drag of the active tool can change that the panels with [`DragShows::Style`] show: the active document, its
/// selection and artboard count, the appearance, opacity, blend mode and type of each selected object and of the
/// objects inside it, the units lengths show in, and the paint new art takes.
struct GestureStyle;

/// One pass's [`GestureStyle`].
#[derive(Clone, PartialEq)]
struct StyleSeen {
    document: u64,
    selection: vectorcraft_doc::Selection,
    artboards: usize,
    objects: Vec<Option<ObjectStyle>>,
    target: Option<ObjectStyle>,
    /// The General, Stroke and Type units, and whether a number without a unit is read as points.
    units: (vectorcraft_doc::Unit, vectorcraft_doc::Unit, vectorcraft_doc::Unit, bool),
    paint: vectorcraft_tools::PaintDefaults,
}

/// The [`GestureStyle`] of a selected object or an object inside one. Shared appearances compare by address first, so
/// an appearance a move copies compares equal without being read.
#[derive(Clone, PartialEq)]
struct ObjectStyle {
    appearance: vectorcraft_doc::Shared<vectorcraft_doc::Appearance>,
    opacity: f32,
    blend: vectorcraft_color::BlendMode,
    kind: &'static str,
    text: Option<Box<vectorcraft_doc::TextObject>>,
}

impl GestureStyle {
    /// The generation of the active document's [`GestureStyle`] in this pass, read once per pass of each viewport
    /// ([`Kept`]), and whether this pass moved it.
    fn generation(app: &VectorcraftApp, ctx: &egui::Context) -> (u64, bool) {
        Kept::generation(ctx, "style", || Self::read(app), |last: &StyleSeen, now| last != now)
    }

    /// The active document's style as this pass shows it; `None` without a document.
    fn read(app: &VectorcraftApp) -> Option<StyleSeen> {
        let st = app.session.active()?;
        let mut objects = Vec::new();
        for id in &st.selection.objects {
            match st.doc.node(*id) {
                Some(n) => ObjectStyle::of_tree(n, &mut objects),
                None => objects.push(None),
            }
        }
        let target = st.selection.target.and_then(|id| st.doc.node(id)).map(ObjectStyle::of);
        Some(StyleSeen {
            document: st.uid,
            selection: st.selection.clone(),
            artboards: st.doc.artboards.len(),
            objects,
            target,
            units: (
                app.session.general_unit(),
                app.session.stroke_unit(),
                app.session.type_unit(),
                app.session.prefs.numbers_without_units_are_points,
            ),
            paint: app.session.paint.clone(),
        })
    }
}

/// What a drag of the active tool can change that the Layers panel's rows show: the rows of the document's tree
/// ([`panels::layers::rows_differ`]), the selection they mark, the rows open, highlighted and revealed, the current layer
/// and isolation mode. Paint that a row shows only in its thumbnail is not read: as after a move, the thumbnails are
/// drawn again when the drag ends. Paint that marks a row as a styled target is read.
struct GestureRows;

/// One pass's [`GestureRows`].
struct RowsSeen {
    doc: std::sync::Arc<vectorcraft_doc::Document>,
    state: RowsState,
    xml_id: bool,
    lang: crate::i18n::Lang,
}

/// The parts of a document's editing state that [`RowsSeen`] compares by value.
#[derive(PartialEq)]
struct RowsState {
    selection: vectorcraft_doc::Selection,
    open: u64,
    highlighted: Vec<vectorcraft_doc::NodeId>,
    current: Option<vectorcraft_doc::NodeId>,
    isolation: Option<vectorcraft_doc::NodeId>,
    reveal: bool,
}

impl GestureRows {
    /// The generation of the active document's [`GestureRows`] in this pass, read once per pass of each viewport
    /// ([`Kept`]), and whether this pass moved it.
    fn generation(app: &VectorcraftApp, ctx: &egui::Context) -> (u64, bool) {
        Kept::generation(
            ctx,
            "rows",
            || Self::read(app),
            |last: &RowsSeen, now| {
                last.state != now.state
                    || (last.xml_id, last.lang) != (now.xml_id, now.lang)
                    || panels::layers::rows_differ(&last.doc, &now.doc, now.xml_id, now.lang)
            },
        )
    }

    /// The active document's rows as this pass shows them; `None` without a document.
    fn read(app: &VectorcraftApp) -> Option<RowsSeen> {
        let st = app.session.active()?;
        let state = RowsState {
            selection: st.selection.clone(),
            open: st.layers_open.generation(),
            highlighted: st.layer_rows.clone(),
            current: st.active_layer,
            isolation: st.isolation,
            reveal: st.layers_reveal.is_some(),
        };
        Some(RowsSeen { doc: st.doc.clone(), state, xml_id: panels::layers::by_xml_id(app), lang: crate::i18n::current() })
    }
}

/// What a drag of the active tool can change that the Transform and Properties panels show besides [`GestureStyle`]:
/// each selected object and ruler guide, which a move replaces, the artboards, what the rulers measure from (for the
/// active artboard too), the reference point, the symbols an instance's bounds come from and the threads of area type.
struct GestureGeometry;

/// One pass's [`GestureGeometry`]. The document is kept so that the addresses of its objects stay theirs.
struct GeometrySeen {
    doc: std::sync::Arc<vectorcraft_doc::Document>,
    /// The address of each selected object and ruler guide, 0 for one the document does not hold.
    selected: Vec<usize>,
    /// The zero point the position fields count from ([`VectorcraftApp::ruler_origin`]).
    origin: craft_geom::Point,
    /// The Transform panel's reference point, which the Properties panel shares.
    reference: usize,
}

/// Whether `a` and `b` list other symbols: a symbol whose art is not held in the same `Arc` counts as changed.
fn symbols_differ(a: &[vectorcraft_doc::Symbol], b: &[vectorcraft_doc::Symbol]) -> bool {
    a.len() != b.len() || a.iter().zip(b).any(|(x, y)| !std::sync::Arc::ptr_eq(&x.art, &y.art) || x.name != y.name || x.dynamic != y.dynamic)
}

impl GestureGeometry {
    /// The generation of the active document's [`GestureGeometry`] in this pass, read once per pass of each viewport
    /// ([`Kept`]), and whether this pass moved it.
    fn generation(app: &VectorcraftApp, ctx: &egui::Context) -> (u64, bool) {
        Kept::generation(
            ctx,
            "geometry",
            || Self::read(app),
            |last: &GeometrySeen, now| {
                let (a, b) = (&last.doc, &now.doc);
                last.selected != now.selected
                    || last.origin != now.origin
                    || last.reference != now.reference
                    || a.artboards != b.artboards
                    || a.units != b.units
                    || a.ruler_origin != b.ruler_origin
                    || a.rulers != b.rulers
                    || a.artboard_ruler_origins != b.artboard_ruler_origins
                    || a.text_threads != b.text_threads
                    || symbols_differ(&a.symbols, &b.symbols)
            },
        )
    }

    /// Where the active document's selection is in this pass; `None` without a document.
    fn read(app: &VectorcraftApp) -> Option<GeometrySeen> {
        let st = app.session.active()?;
        let address = |id: &vectorcraft_doc::NodeId| st.doc.node(*id).map_or(0, |n| std::ptr::from_ref(n).addr());
        let selected = st.selection.objects.iter().chain(&st.selection.guides).map(address).collect();
        Some(GeometrySeen { doc: st.doc.clone(), selected, origin: app.ruler_origin(), reference: app.ui.transform_panel.reference_point })
    }
}

impl ObjectStyle {
    fn of(node: &vectorcraft_doc::Node) -> Self {
        Self {
            appearance: node.appearance.clone(),
            opacity: node.opacity,
            blend: node.blend,
            kind: node.kind_label(),
            text: match &node.kind {
                vectorcraft_doc::NodeKind::Text(t) => Some(Box::new(Self::unplaced(t))),
                _ => None,
            },
        }
    }

    /// Pushes the style of `node` and of every object inside it, in order: the panels show a group's members' paint.
    fn of_tree(node: &vectorcraft_doc::Node, out: &mut Vec<Option<ObjectStyle>>) {
        out.push(Some(Self::of(node)));
        for child in node.children().into_iter().flatten() {
            Self::of_tree(child, out);
        }
    }

    /// A copy of `t` without what a move changes: the offset of its transform, the wrap shapes resolved from the
    /// objects around it, and its cached bounds, baselines and ink. A scale or rotation keeps its transform's other
    /// coefficients, so it still compares different. Only the fields kept are copied.
    fn unplaced(t: &vectorcraft_doc::TextObject) -> vectorcraft_doc::TextObject {
        let [a, b, c, d, ..] = t.xf.as_coeffs();
        vectorcraft_doc::TextObject {
            vertical: t.vertical,
            kind: t.kind.clone(),
            xf: craft_geom::Affine::new([a, b, c, d, 0.0, 0.0]),
            runs: t.runs.clone(),
            ruby: t.ruby.clone(),
            para: t.para.clone(),
            paras: t.paras.clone(),
            first_para_continues: t.first_para_continues,
            first_para_lead: t.first_para_lead,
            area: t.area.clone(),
            path_effect: t.path_effect,
            path_align: t.path_align,
            path_spacing: t.path_spacing,
            dynamic_text: t.dynamic_text,
            wrap: Vec::new(),
            optical_margin: t.optical_margin,
            anti_alias: t.anti_alias,
            system_layout: t.system_layout,
            fractional_widths: t.fractional_widths,
            list_count: t.list_count,
            file_fonts: t.file_fonts.clone(),
            list_level_counts: t.list_level_counts.clone(),
            cached_bounds: None,
            cached_baselines: Vec::new(),
            cached_ink: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use egui::Ui;
    use serde_json::json;
    use vectorcraft_engine::Session;

    use crate::VectorcraftApp;
    use crate::tests::panel_harness::Panel;

    thread_local! {
        /// How many times this thread ran a panel body.
        static BODY_RUNS: Cell<u64> = const { Cell::new(0) };
        /// Live geometry passes that still entered the Properties outer memo view.
        static LIVE_PROPERTIES_CAPTURES: Cell<u64> = const { Cell::new(0) };
        /// This thread shows the memoized bodies directly, outside their `MemoView`s.
        static DIRECT: Cell<bool> = const { Cell::new(false) };
        /// The panel [`draw`] shows.
        static SHOWN: RefCell<&'static str> = const { RefCell::new("") };
        /// The height of the body [`draw_unscrolled`] drew last.
        static UNSCROLLED_HEIGHT: Cell<f32> = const { Cell::new(0.0) };
    }

    pub(super) fn count_run() {
        BODY_RUNS.with(|n| n.set(n.get() + 1));
    }

    pub(super) fn count_live_properties_capture() {
        LIVE_PROPERTIES_CAPTURES.with(|n| n.set(n.get() + 1));
    }

    fn runs() -> u64 {
        BODY_RUNS.with(Cell::get)
    }

    pub(super) fn shown_directly() -> bool {
        DIRECT.with(Cell::get)
    }

    fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
        super::panel_body(app, ui, SHOWN.with(|s| *s.borrow()));
    }

    /// Panel `id` over a document with a rectangle selected, after its first frames.
    fn panel(id: &'static str) -> Panel {
        SHOWN.with(|s| *s.borrow_mut() = id);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        // The scan of the installed fonts, which the app starts, changes the fonts' generation when it ends, and the
        // bodies' inputs hold that generation: wait for it, or an idle frame that it ends in runs the body.
        vectorcraft_text::FontDb::global().family_list();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.frame();
        panel.frame();
        panel
    }

    /// How many times `frames` frames run the body.
    fn runs_in(panel: &mut Panel, frames: usize) -> u64 {
        let before = runs();
        for _ in 0..frames {
            panel.frame();
        }
        runs() - before
    }

    /// Frames that change nothing replay the Color panel's body. A fill set by a command run elsewhere runs it again,
    /// and its Hex field shows the new color; so does the fill or stroke brought to the front without a command, as
    /// the Contextual Task Bar does.
    #[test]
    fn idle_frames_replay_the_color_panel() {
        let mut panel = panel("color");
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Color panel");
        panel.app().run("paint.setFill", json!({"color": "#336699"})).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a new fill runs the Color panel again");
        assert!(panel.shows_value_with(|v| v.eq_ignore_ascii_case("336699")), "and it shows the fill: {:?}", panel.values());
        assert_eq!(runs_in(&mut panel, 10), 0, "the frames after replay it again");
        let active = panel.app().session.fill_active;
        panel.app().session.fill_active = !active;
        assert!(runs_in(&mut panel, 2) > 0, "the other well brought to the front runs the Color panel again");
    }

    #[test]
    fn idle_separations_panel_refreshes_after_installed_profile_warnings_clear() {
        use vectorcraft_color::cms;
        const TEST: &str = "dock::tests::idle_separations_panel_refreshes_after_installed_profile_warnings_clear";
        if !crate::testing::in_own_process(TEST) {
            return; // The isolated child changes the process-wide ICC folders.
        }
        const FILE: &str = "icc-profile-warning-fixture";
        let dir = vectorcraft_testkit::TempDir::new("separations-memo");
        let folder = dir.join(FILE);
        std::fs::write(&folder, b"not a directory").unwrap();
        cms::installed::use_folders(vec![folder.clone()]);
        let mut panel = panel("separations");
        let shows_warning = |panel: &Panel| panel.texts().iter().any(|(text, _)| text.contains(FILE));
        assert!(shows_warning(&panel), "the failed folder scan shows a warning");

        std::fs::remove_file(&folder).unwrap();
        cms::installed::rescan();
        assert!(cms::installed::warnings().is_empty());
        panel.frame();
        assert!(!shows_warning(&panel), "an idle frame clears the warning after the scan");
    }

    /// Frames that change nothing replay the Layers panel's body, and a new object, drawn by a command run elsewhere,
    /// runs it again and adds a row.
    #[test]
    fn idle_frames_replay_the_layers_panel() {
        let mut panel = panel("layers");
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Layers panel");
        let rows = panel.texts().len();
        panel.app().run("shape.ellipse", json!({"x": 80, "y": 80, "width": 40, "height": 40})).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a new object runs the Layers panel again");
        assert!(panel.texts().len() > rows, "and it shows a row for it");
        // The panel runs while it reveals the new row.
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "once the row is revealed, the frames after replay it again");
    }

    /// Replacing the options outside app.run, as the dialog's OK callback does, refreshes an idle body.
    #[test]
    fn layers_options_changed_by_a_dialog_refresh_the_body() {
        let mut panel = panel("layers");
        panel.app().run("ui.layersExpand", json!({"open": true})).unwrap();
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "the Layers panel has settled");
        let texts = panel.texts();
        assert!(texts.iter().any(|(text, _)| text.contains("Rectangle")), "the object row shows: {texts:?}");
        let before = super::BodyInputs::of(&panel.app(), panel.ctx(), "layers");
        let options = panel.app().ui.layers_panel.clone();
        panel.app().ui.layers_panel = crate::panels::layers::PanelOptions { layers_only: true, ..options };
        let after = super::BodyInputs::of(&panel.app(), panel.ctx(), "layers");
        assert_eq!((after.document, after.commands, after.journal), (before.document, before.commands, before.journal));
        assert!(runs_in(&mut panel, 2) > 0, "the options run the body again without a command");
        assert!(!panel.texts().iter().any(|(text, _)| text.contains("Rectangle")), "Show Layers Only hides the object row");
        assert_eq!(runs_in(&mut panel, 10), 0, "the updated body replays again");
    }

    /// The Color Mixer can change display units without changing a paint or running a command.
    #[test]
    fn color_options_changed_in_a_popover_refresh_the_body() {
        let mut panel = panel("color");
        assert_eq!(runs_in(&mut panel, 10), 0, "the Color panel has settled");
        let values = panel.values();
        let percent = panel.app().ui.color_panel.rgb_percent;
        panel.app().ui.color_panel.rgb_percent = !percent;
        assert!(runs_in(&mut panel, 2) > 0, "shared Color Mixer settings run the body again");
        assert_ne!(panel.values(), values, "the RGB fields show the new units");
        assert_eq!(runs_in(&mut panel, 10), 0, "the updated body replays again");
    }

    /// A Swatches popover's find field filters the docked browser too, without a command.
    #[test]
    fn swatches_filter_changed_in_a_popover_refreshes_the_body() {
        let mut panel = panel("swatches");
        panel.app().run("swatch.new", json!({"name": "Memo swatch", "color": "#336699"})).unwrap();
        panel.app().ui.swatches_panel.show_find = true;
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "the Swatches panel has settled");
        panel.app().ui.swatches_panel.state.browser.filter = "No matching swatch".into();
        assert!(runs_in(&mut panel, 2) > 0, "the shared filter runs the body again");
        assert!(panel.shows_value_with(|v| v == "No matching swatch"), "the find field shows the new filter");
        assert_eq!(runs_in(&mut panel, 10), 0, "the updated body replays again");
    }

    /// Only the Swatches body reads the swatch browser, so a filter changed in a popover replays the Color panel.
    #[test]
    fn swatches_filter_does_not_run_the_color_panel() {
        let mut panel = panel("color");
        assert_eq!(runs_in(&mut panel, 10), 0, "the Color panel has settled");
        let inputs = super::BodyInputs::of(&panel.app(), panel.ctx(), "color");
        assert!(inputs.swatches.is_none() && inputs.swatch_libraries_open.is_none(), "the Color body's inputs hold no swatch state");
        panel.app().ui.swatches_panel.state.browser.filter = "No matching swatch".into();
        assert_eq!(runs_in(&mut panel, 10), 0, "the swatch filter replays the Color panel");
    }

    /// The Stroke popover changes linked arrowhead scales without a command.
    #[test]
    fn stroke_options_changed_in_a_popover_refresh_the_body() {
        let mut panel = panel("stroke");
        assert_eq!(runs_in(&mut panel, 10), 0, "the Stroke panel has settled");
        let linked = panel.app().ui.stroke_panel.scale_linked;
        panel.app().ui.stroke_panel.scale_linked = !linked;
        assert!(runs_in(&mut panel, 2) > 0, "shared Stroke popover settings run the body again");
        assert_eq!(panel.toggled("Make all settings the same"), Some(craft::behavior::Mixed::Same(!linked)));
        // The link toggle runs the panel while its animation finishes.
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "the updated body replays again");
    }

    /// A stop selected by a command the session runs without the app, as the Gradient tool's click on a stop does,
    /// runs the Gradient panel again.
    #[test]
    fn a_stop_selected_on_the_canvas_runs_the_gradient_panel() {
        let mut panel = panel("gradient");
        let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
        panel.app().run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
        panel.app().run("gradient.selectStop", json!({"index": 0})).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a new fill runs the Gradient panel");
        // The panel runs while the controls the gradient brought in finish their animations.
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Gradient panel");
        panel.app().session.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a stop selected through the session runs the Gradient panel again");
    }

    /// A stroke weight scrubbed outside the Stroke panel with nothing selected previews what new art takes, without a
    /// command or a new document revision: the panel runs in every frame of the gesture and shows the weight.
    #[test]
    fn a_weight_scrubbed_elsewhere_runs_the_stroke_panel() {
        let mut panel = panel("stroke");
        panel.app().run("select.none", json!({})).unwrap();
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Stroke panel");
        let scrub = |panel: &mut Panel, weight: f64| {
            let mut app = panel.app();
            crate::panels::live_run(&mut app, "Stroke Weight", "stroke.set", json!({"weight": weight}), crate::panels::Live::Dragging);
        };
        for weight in [6.0, 7.0] {
            scrub(&mut panel, weight);
            assert!(runs_in(&mut panel, 1) > 0, "a frame of the gesture at {weight} pt runs the Stroke panel");
        }
        assert!(panel.shows_value_with(|v| v.starts_with('7')), "the panel shows the 7 pt weight: {:?}", panel.values());
    }

    /// Frames that change nothing replay the Document Info panel's body, as they do in a floating window beside the
    /// canvas, and a new object, drawn by a command run elsewhere, runs it again with the new counts.
    #[test]
    fn idle_frames_replay_the_document_info_panel() {
        let mut panel = panel("docInfo");
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Document Info panel");
        let before = panel.texts().into_iter().map(|(text, _)| text).collect::<Vec<_>>();
        panel.app().run("shape.ellipse", json!({"x": 80, "y": 80, "width": 40, "height": 40})).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a new object runs the Document Info panel again");
        let after = panel.texts().into_iter().map(|(text, _)| text).collect::<Vec<_>>();
        assert_ne!(after, before, "and it shows the new counts");
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "the frames after replay it again");
    }

    /// Frames that change nothing replay the Separations Preview panel's body, and a spot color added by a command run
    /// elsewhere runs it again and lists the spot plate.
    #[test]
    fn idle_frames_replay_the_separations_panel() {
        let mut panel = panel("separations");
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Separations Preview panel");
        assert!(!panel.texts().iter().any(|(text, _)| text == "Memo Ink (spot)"), "no spot plate yet");
        let ink = json!({"name": "Memo Ink", "color": {"c": 0, "m": 60, "y": 100, "k": 0}, "spot": true});
        panel.app().run("swatch.new", ink).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a new spot color runs the Separations Preview panel again");
        assert!(panel.texts().iter().any(|(text, _)| text == "Memo Ink (spot)"), "and it lists the spot plate: {:?}", panel.texts());
    }

    /// The Selection tool dragging the selected rectangle previews a move on every pointer move without changing its
    /// paint: the Color panel runs in the drag's first frame and replays in the frames after it. A fill the selected
    /// rectangle takes during the drag without a command or a new revision runs it again and shows the new fill; so
    /// does the drag's end.
    #[test]
    fn a_canvas_drag_replays_the_color_panel_until_the_selection_paint_changes() {
        drag_then_paint(false);
    }

    /// As [`a_canvas_drag_replays_the_color_panel_until_the_selection_paint_changes`], with the rectangle in a group
    /// that the drag moves: a fill the rectangle takes inside the selected group runs the Color panel.
    #[test]
    fn a_canvas_drag_runs_the_color_panel_when_a_member_of_the_selected_group_changes_paint() {
        drag_then_paint(true);
    }

    /// The Selection tool dragging selected type moves its transform on every pointer move: the Character panel
    /// replays in the frames that only move it.
    #[test]
    fn a_canvas_drag_of_type_replays_the_character_panel() {
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let mut panel = panel("character");
        let at = {
            let mut app = panel.app();
            app.run("text.create", json!({"x": 100, "y": 140, "text": "HHHH", "size": 36})).unwrap();
            app.select_tool("selection");
            app.selection_bounds().unwrap().center()
        };
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Character panel");
        let drag = |panel: &mut Panel, kind: PointerKind, d: f64| {
            let mut app = panel.app();
            let view = app.view_info();
            app.session.pointer(&PointerEvent::new(kind, at.x + d, at.y + d), view).unwrap();
        };
        drag(&mut panel, PointerKind::Down, 0.0);
        for d in [4.0, 8.0, 12.0] {
            drag(&mut panel, PointerKind::Drag, d);
        }
        assert!(panel.app().session.interaction_joined_by_tool(), "the drag previews a move");
        runs_in(&mut panel, 1);
        let mut moves = 0;
        for k in 0..10 {
            drag(&mut panel, PointerKind::Drag, 14.0 + 2.0 * k as f64);
            moves += runs_in(&mut panel, 1);
        }
        let moved = panel.app().selection_bounds().unwrap().center();
        assert!(moved.x > at.x + 20.0, "the type moved: {at:?} to {moved:?}");
        assert_eq!(moves, 0, "frames that only move the type replay the Character panel");
        drag(&mut panel, PointerKind::Up, 34.0);
        assert!(runs_in(&mut panel, 1) > 0, "the drag's end runs the Character panel");
    }

    /// The pointer moving outside the Appearance panel, as it does over the canvas while a tool draws, replays the
    /// panel's body; the pointer moving over it runs it.
    #[test]
    fn pointer_moves_outside_the_appearance_panel_replay_it() {
        let mut panel = panel("appearance");
        runs_in(&mut panel, 10);
        let outside = crate::tests::panel_harness::ROOM.x + 40.0;
        let before = runs();
        for k in 0..10 {
            panel.frame_with(vec![egui::Event::PointerMoved(egui::pos2(outside + 3.0 * k as f32, 200.0))]);
        }
        assert_eq!(runs() - before, 0, "moves outside the panel replay it");
        let before = runs();
        panel.frame_with(vec![egui::Event::PointerMoved(egui::pos2(20.0, 20.0))]);
        assert!(runs() > before, "a move over the panel runs it");
    }

    /// Sends a pointer event of `kind` at (`x`, `y`) in document space to the active tool.
    fn pointer(panel: &mut Panel, kind: vectorcraft_tools::PointerKind, x: f64, y: f64) {
        let mut app = panel.app();
        let view = app.view_info();
        app.session.pointer(&vectorcraft_tools::PointerEvent::new(kind, x, y), view).unwrap();
    }

    /// Starts a drag of `tool` at (`x`, `y`) and moves it until the drag previews its edit, then runs one frame.
    fn start_drag(panel: &mut Panel, tool: &str, x: f64, y: f64) {
        use vectorcraft_tools::PointerKind;
        panel.app().select_tool(tool);
        runs_in(panel, 10);
        pointer(panel, PointerKind::Down, x, y);
        for d in [4.0, 8.0, 12.0] {
            pointer(panel, PointerKind::Drag, x + d, y + d);
        }
        assert!(panel.app().session.interaction_joined_by_tool(), "the {tool} drag previews its edit");
        runs_in(panel, 1);
    }

    /// How many times ten more moves of a drag from (`x`, `y`) run the body, one frame after each.
    fn runs_in_moves(panel: &mut Panel, x: f64, y: f64) -> u64 {
        let mut runs = 0;
        for k in 0..10 {
            let d = 14.0 + 2.0 * k as f64;
            pointer(panel, vectorcraft_tools::PointerKind::Drag, x + d, y + d * 0.5);
            runs += runs_in(panel, 1);
        }
        runs
    }

    /// The Selection tool dragging the selected rectangle moves it on every pointer move without changing the rows: the
    /// Layers panel replays. A name the rectangle takes during the drag without a command runs it again and shows the
    /// name; so does the drag's end.
    #[test]
    fn a_canvas_drag_replays_the_layers_panel_until_its_rows_change() {
        use vectorcraft_tools::PointerKind;
        let mut panel = panel("layers");
        panel.app().run("ui.layersExpand", json!({"open": true})).unwrap();
        start_drag(&mut panel, "selection", 30.0, 30.0);
        assert_eq!(runs_in_moves(&mut panel, 30.0, 30.0), 0, "frames that only move the rectangle replay the Layers panel");
        {
            let mut app = panel.app();
            let st = app.session.active_mut().unwrap();
            let id = st.selection.objects.first().copied().unwrap();
            std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap().name = Some("Dragged box".into());
            // A preview's edit moves the revision, which the panel lists its rows at.
            st.revision += 1;
        }
        assert!(runs_in(&mut panel, 1) > 0, "a new name of the dragged rectangle runs the Layers panel");
        assert!(panel.texts().iter().any(|(text, _)| text == "Dragged box"), "and its row shows the name: {:?}", panel.texts());
        pointer(&mut panel, PointerKind::Up, 60.0, 50.0);
        assert!(runs_in(&mut panel, 1) > 0, "the drag's end runs the Layers panel");
    }

    /// Outside a drag of the active tool, every frame runs the Transform, Properties and Align panels, as it did
    /// before they were shown in a `MemoView`.
    #[test]
    fn frames_outside_a_tool_drag_run_the_drag_memoized_panels() {
        for id in super::DRAG_MEMOIZED {
            let mut panel = panel(id);
            assert!(runs_in(&mut panel, 5) >= 5, "idle frames run the {id} panel");
        }
    }

    /// The components that ran in the last pass of an idle frame of panel `id`, measuring runs included, with its body
    /// shown in its `MemoView` or, with `direct`, directly.
    fn component_runs(id: &'static str, direct: bool) -> u32 {
        DIRECT.with(|d| d.set(direct));
        let mut panel = panel(id);
        panel.frame();
        let runs = craft::ui::runtime::measure::last_pass_runs(panel.ctx()).iter().map(|(_, n)| n).sum();
        DIRECT.with(|d| d.set(false));
        runs
    }

    /// The components that ran in the last pass of a frame of panel `id` after a move of a Selection tool drag, measuring
    /// runs included, with its body shown in its `MemoView` or, with `direct`, directly.
    fn drag_component_runs(id: &'static str, direct: bool) -> u32 {
        DIRECT.with(|d| d.set(direct));
        let mut panel = panel(id);
        start_drag(&mut panel, "selection", 30.0, 30.0);
        runs_in_moves(&mut panel, 30.0, 30.0);
        let runs = craft::ui::runtime::measure::last_pass_runs(panel.ctx()).iter().map(|(_, n)| n).sum();
        DIRECT.with(|d| d.set(false));
        runs
    }

    /// A body that runs in every frame measures what it holds as the same body shown directly does: an idle frame of
    /// the Transform, Properties and Align panels runs no more components in their `MemoView`s, and neither does a move
    /// of a drag that runs the Transform and Properties panels.
    #[test]
    fn bodies_run_in_every_frame_measure_as_direct_ones() {
        for id in super::DRAG_MEMOIZED {
            let (memoized, direct) = (component_runs(id, false), component_runs(id, true));
            assert!(direct > 0, "the {id} panel runs components");
            assert!(memoized <= direct, "an idle frame of the {id} panel runs {memoized} components in its view, {direct} directly");
        }
        for id in ["transform", "properties"] {
            let (memoized, direct) = (drag_component_runs(id, false), drag_component_runs(id, true));
            assert!(direct > 0, "a move runs the {id} panel's components");
            assert!(memoized <= direct, "a move runs {memoized} components of the {id} panel in its view, {direct} directly");
        }
    }

    /// The Selection tool dragging the selected rectangle moves it on every pointer move: the Transform and Properties
    /// panels run in the frame after each move and show its position in their X and Y fields, and the Align panel,
    /// whose buttons do not change, replays. Once a frame without a move has shown where the moves stopped, the next
    /// frames replay all three.
    #[test]
    fn a_canvas_drag_of_the_selection_runs_the_panels_that_show_its_position() {
        for id in ["transform", "properties", "align"] {
            let mut panel = panel(id);
            start_drag(&mut panel, "selection", 30.0, 30.0);
            if id == "align" {
                assert_eq!(runs_in_moves(&mut panel, 30.0, 30.0), 0, "frames that only move the rectangle replay the Align panel");
            } else {
                let mut shown = panel.values();
                for k in 0..10 {
                    let d = 14.0 + 2.0 * k as f64;
                    pointer(&mut panel, vectorcraft_tools::PointerKind::Drag, 30.0 + d, 30.0 + d * 0.5);
                    assert!(runs_in(&mut panel, 1) > 0, "move {k} runs the {id} panel");
                    let now = panel.values();
                    assert_ne!(now, shown, "after move {k} the {id} panel shows where the rectangle moved");
                    shown = now;
                    let at = {
                        let mut app = panel.app();
                        app.selection_bounds().unwrap().center() - app.ruler_origin().to_vec2()
                    };
                    for (field, want) in [("X position", at.x), ("Y position", at.y)] {
                        let value = panel.value(field);
                        assert!(
                            value.as_deref().and_then(leading_number).is_some_and(|got| (got - want).abs() < 0.01),
                            "after move {k} the {id} panel's {field} shows {want}: {value:?}"
                        );
                    }
                }
            }
            runs_in(&mut panel, 1);
            assert_eq!(runs_in(&mut panel, 5), 0, "frames of the drag without a move replay the {id} panel");
        }
    }

    #[test]
    fn a_rectangle_drag_updates_properties_without_capturing_a_live_body() {
        use vectorcraft_tools::PointerKind;
        let mut panel = panel("properties");
        panel.app().run("file.new", json!({"width": 200, "height": 200})).unwrap();
        start_drag(&mut panel, "rectangle", 60.0, 70.0);
        let captures = LIVE_PROPERTIES_CAPTURES.with(Cell::get);
        let mut previous = None;
        for (x, y) in [(90.0, 100.0), (102.0, 124.0), (125.0, 150.0)] {
            pointer(&mut panel, PointerKind::Drag, x, y);
            assert!(runs_in(&mut panel, 1) > 0, "moving the rectangle updates Properties");
            let (bounds, at) = {
                let app = panel.app();
                let st = app.session.active().unwrap();
                let bounds = st.doc.node(st.selection.objects[0]).unwrap().path_data().unwrap().bounds().unwrap();
                (bounds, bounds.center() - app.ruler_origin().to_vec2())
            };
            assert_ne!(previous.replace(bounds), Some(bounds), "each move resizes the rectangle");
            for (label, expected) in [("X position", at.x), ("Y position", at.y), ("Width", bounds.width()), ("Height", bounds.height())] {
                let value = panel.value(label);
                assert!(
                    value.as_deref().and_then(leading_number).is_some_and(|actual| (actual - expected).abs() < 0.01),
                    "drag to ({x}, {y}) shows {expected} for {label}: {value:?}"
                );
            }
        }
        assert_eq!(LIVE_PROPERTIES_CAPTURES.with(Cell::get), captures, "live Properties geometry never enters the outer memo view");
        runs_in(&mut panel, 1);
        assert_eq!(runs_in(&mut panel, 5), 0, "stationary drag frames replay the Properties body");

        let button = "Flip Along Horizontal Axis";
        panel.focus(button);
        assert!(panel.focused(button), "the button takes keyboard focus while the drag rests");
        pointer(&mut panel, PointerKind::Drag, 140.0, 165.0);
        panel.frame();
        assert!(panel.focused(button), "the moving Properties body keeps its keyboard focus");
        panel.frame();
        assert!(panel.focused(button), "the same button keeps focus once the drag rests again");
    }

    /// The number a field's value text starts with, before its unit: 42.5 for "42.5 pt".
    fn leading_number(value: &str) -> Option<f64> {
        let end = value.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(value.len());
        value[..end].parse().ok()
    }

    /// The Pencil tool selects the path it draws when its drag starts. Once the Align panel shows that selection, the
    /// moves that extend the path replay it, and the drag's end runs it.
    #[test]
    fn a_pencil_drag_replays_the_align_panel_while_the_selection_stays() {
        use vectorcraft_tools::PointerKind;
        let mut panel = panel("align");
        panel.app().run("select.none", json!({})).unwrap();
        start_drag(&mut panel, "pencil", 120.0, 120.0);
        runs_in(&mut panel, 10);
        assert_eq!(runs_in_moves(&mut panel, 120.0, 120.0), 0, "frames of the Pencil drag replay the Align panel");
        pointer(&mut panel, PointerKind::Up, 160.0, 140.0);
        assert!(runs_in(&mut panel, 1) > 0, "the drag's end runs the Align panel");
    }

    /// Changes the active document during a drag as a preview's edit does, moving its revision.
    fn edit_during_drag(panel: &mut Panel, edit: impl FnOnce(&mut vectorcraft_doc::Document, &vectorcraft_doc::Selection)) {
        let mut app = panel.app();
        let st = app.session.active_mut().unwrap();
        let selection = st.selection.clone();
        edit(std::sync::Arc::make_mut(&mut st.doc), &selection);
        st.revision += 1;
    }

    /// Sets the opacity of the first selected object to `opacity`.
    fn fade(opacity: f32) -> impl FnOnce(&mut vectorcraft_doc::Document, &vectorcraft_doc::Selection) {
        move |doc, sel| {
            let id = sel.objects.first().copied().unwrap();
            doc.node_mut(id).unwrap().opacity = opacity;
        }
    }

    /// A paint change of the dragged rectangle that its row does not show (a second opacity, once the row marks the
    /// first) replays the Layers panel while it runs the Align panel; a change of the selection, a layer targeted, runs the
    /// Layers panel, whose rows mark it.
    #[test]
    fn a_drag_runs_the_layers_panel_on_a_selection_change_and_not_on_a_paint_change() {
        let mut layers = panel("layers");
        layers.app().run("ui.layersExpand", json!({"open": true})).unwrap();
        start_drag(&mut layers, "selection", 30.0, 30.0);
        runs_in(&mut layers, 1);
        edit_during_drag(&mut layers, fade(0.25));
        assert!(runs_in(&mut layers, 1) > 0, "an opacity that the row marks as a styled target runs the Layers panel");
        edit_during_drag(&mut layers, fade(0.5));
        assert_eq!(runs_in(&mut layers, 3), 0, "another opacity during the drag replays the Layers panel");
        {
            let mut app = layers.app();
            let st = app.session.active_mut().unwrap();
            st.selection.target = Some(st.doc.layers[0].id);
        }
        assert!(runs_in(&mut layers, 1) > 0, "a layer targeted during the drag runs the Layers panel");

        let mut align = panel("align");
        start_drag(&mut align, "selection", 30.0, 30.0);
        runs_in(&mut align, 1);
        edit_during_drag(&mut align, fade(0.5));
        assert!(runs_in(&mut align, 1) > 0, "an opacity change during the drag runs the Align panel");
    }

    /// A ruler guide turned from vertical to horizontal during a drag, which names its row and picks its glyph, runs the
    /// Layers panel, and the row shows the new name.
    #[test]
    fn a_drag_runs_the_layers_panel_when_a_guide_turns() {
        let mut panel = panel("layers");
        let guide = {
            let mut app = panel.app();
            app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
            app.run("ui.layersExpand", json!({"open": true})).unwrap();
            let doc = &app.session.active().unwrap().doc;
            doc.ruler_guides().first().and_then(|g| g.id).unwrap()
        };
        start_drag(&mut panel, "selection", 30.0, 30.0);
        runs_in(&mut panel, 1);
        assert!(panel.texts().iter().any(|(text, _)| text == "<Vertical Guide>"), "{:?}", panel.texts());
        edit_during_drag(&mut panel, |doc, _| {
            if let vectorcraft_doc::NodeKind::RulerGuide { vertical, .. } = &mut doc.node_mut(guide).unwrap().kind {
                *vertical = false;
            }
        });
        assert!(runs_in(&mut panel, 1) > 0, "a guide that turns during the drag runs the Layers panel");
        assert!(panel.texts().iter().any(|(text, _)| text == "<Horizontal Guide>"), "{:?}", panel.texts());
    }

    /// A change of the General unit during a drag runs the Align panel, whose spacing field shows lengths in it.
    #[test]
    fn a_drag_runs_the_align_panel_when_the_unit_changes() {
        let mut panel = panel("align");
        start_drag(&mut panel, "selection", 30.0, 30.0);
        runs_in(&mut panel, 1);
        assert_eq!(runs_in(&mut panel, 3), 0, "frames without a change replay the Align panel");
        edit_during_drag(&mut panel, |doc, _| doc.units = vectorcraft_doc::Unit::Millimeters);
        assert!(runs_in(&mut panel, 1) > 0, "a unit change during the drag runs the Align panel");
        assert_eq!(runs_in(&mut panel, 3), 0, "and the frames after it replay it");
    }

    /// A reference point picked during a drag without a command runs the Transform and Properties panels, whose
    /// position fields count from it; frames that keep it replay them.
    #[test]
    fn a_drag_runs_the_geometry_panels_when_the_reference_point_changes() {
        for id in ["transform", "properties"] {
            let mut panel = panel(id);
            start_drag(&mut panel, "selection", 30.0, 30.0);
            runs_in(&mut panel, 1);
            assert_eq!(runs_in(&mut panel, 3), 0, "frames without a move replay the {id} panel");
            panel.app().ui.transform_panel.reference_point = 0;
            assert!(runs_in(&mut panel, 2) > 0, "a new reference point runs the {id} panel");
            assert_eq!(runs_in(&mut panel, 3), 0, "and the frames after it replay the {id} panel");
        }
    }

    #[test]
    fn a_targeted_layers_opacity_change_during_a_drag_refreshes_the_appearance_panel() {
        use vectorcraft_tools::PointerKind;

        let mut panel = panel("appearance");
        let layer = {
            let mut app = panel.app();
            let layer = app.session.active().unwrap().doc.layers[0].id;
            app.run("layer.target", json!({"id": layer.0})).unwrap();
            app.run("appearance.addFill", json!({})).unwrap();
            app.run("paint.setFill", json!({"gradient": {"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}})).unwrap();
            app.select_tool("gradient");
            layer
        };
        runs_in(&mut panel, 10);
        pointer(&mut panel, PointerKind::Down, 25.0, 30.0);
        pointer(&mut panel, PointerKind::Drag, 45.0, 35.0);
        assert!(panel.app().session.interaction_joined_by_tool());
        panel.app().session.active_mut().unwrap().selection.target = Some(layer);
        runs_in(&mut panel, 1);
        assert_eq!(crate::panels::appearance::object_label(&panel.app()), "Layer");
        {
            let mut app = panel.app();
            let st = app.session.active_mut().unwrap();
            std::sync::Arc::make_mut(&mut st.doc).node_mut(layer).unwrap().opacity = 0.5;
        }
        assert!(runs_in(&mut panel, 1) > 0, "the panel redraws when the targeted layer's own opacity changes");
        assert_eq!(runs_in(&mut panel, 10), 0, "an unchanged preview replays");
        pointer(&mut panel, PointerKind::Up, 45.0, 35.0);
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "the committed panel settles");
    }

    #[test]
    fn a_corner_drag_refreshes_the_live_shape_label_in_both_directions() {
        use vectorcraft_tools::PointerKind;

        let mut panel = panel("appearance");
        panel.app().select_tool("directSelection");
        runs_in(&mut panel, 10);
        pointer(&mut panel, PointerKind::Down, 50.0, 51.0);
        pointer(&mut panel, PointerKind::Drag, 45.0, 46.0);
        assert!(panel.app().session.interaction_joined_by_tool());
        runs_in(&mut panel, 1);
        assert!(panel.texts().iter().any(|(text, _)| text == "Rounded Rectangle"));
        pointer(&mut panel, PointerKind::Drag, 65.0, 66.0);
        assert_eq!(crate::panels::appearance::object_label(&panel.app()), "Rectangle");
        assert!(runs_in(&mut panel, 1) > 0, "a sharp preview refreshes the label");
        assert!(panel.texts().iter().any(|(text, _)| text == "Rectangle"));
        pointer(&mut panel, PointerKind::Drag, 40.0, 41.0);
        assert_eq!(crate::panels::appearance::object_label(&panel.app()), "Rounded Rectangle");
        assert!(runs_in(&mut panel, 1) > 0, "a rounded preview refreshes the label");
        assert!(panel.texts().iter().any(|(text, _)| text == "Rounded Rectangle"));
        pointer(&mut panel, PointerKind::Drag, 35.0, 36.0);
        assert_eq!(runs_in(&mut panel, 1), 0, "a radius change that keeps the kind replays");
        pointer(&mut panel, PointerKind::Up, 35.0, 36.0);
    }

    /// The Selection tool drags the rectangle, in a group with `grouped`, and a fill it takes during the drag shows.
    fn drag_then_paint(grouped: bool) {
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let mut panel = panel("color");
        let (moved, painted) = {
            let mut app = panel.app();
            let moved = app.session.active().and_then(|st| st.selection.objects.first().copied()).unwrap();
            app.run("shape.rectangle", json!({"x": 120, "y": 120, "width": 40, "height": 40})).unwrap();
            app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
            let painted = app.session.active().and_then(|st| st.selection.objects.first().copied()).unwrap();
            app.run("select.set", json!({"ids": [moved.0]})).unwrap();
            if grouped {
                app.run("object.group", json!({})).unwrap();
                let group = app.session.active().and_then(|st| st.selection.objects.first().copied()).unwrap();
                assert_ne!(group, moved, "the group is selected");
            }
            app.select_tool("selection");
            (moved, painted)
        };
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Color panel");
        let drag = |panel: &mut Panel, kind: PointerKind, at: f64| {
            let mut app = panel.app();
            let view = app.view_info();
            app.session.pointer(&PointerEvent::new(kind, at, at), view).unwrap();
        };
        drag(&mut panel, PointerKind::Down, 30.0);
        for at in [34.0, 38.0, 42.0] {
            drag(&mut panel, PointerKind::Drag, at);
        }
        assert!(panel.app().session.interaction_joined_by_tool(), "the drag previews a move");
        runs_in(&mut panel, 1);
        let mut moves = 0;
        for k in 0..10 {
            drag(&mut panel, PointerKind::Drag, 44.0 + 2.0 * k as f64);
            moves += runs_in(&mut panel, 1);
        }
        assert_eq!(moves, 0, "frames that only move the rectangle replay the Color panel");
        {
            let mut app = panel.app();
            let st = app.session.active_mut().unwrap();
            let fill = st.doc.node(painted).map(|n| n.appearance.clone()).unwrap();
            std::sync::Arc::make_mut(&mut st.doc).node_mut(moved).unwrap().appearance = fill;
        }
        assert!(runs_in(&mut panel, 1) > 0, "a fill the selected rectangle takes during the drag runs the Color panel");
        assert!(panel.shows_value_with(|v| v.eq_ignore_ascii_case("336699")), "and it shows the fill: {:?}", panel.values());
        drag(&mut panel, PointerKind::Up, 64.0);
        assert!(!panel.app().session.in_interaction(), "the drag has ended");
        assert!(runs_in(&mut panel, 1) > 0, "the drag's end runs the Color panel");
    }

    /// The Character or Paragraph empty state, drawn without a scroll body; [`UNSCROLLED_HEIGHT`] holds its height.
    fn draw_unscrolled(app: &mut VectorcraftApp, ui: &mut Ui) {
        let top = ui.min_rect().top();
        crate::panels::show_icon_panel(app, ui, SHOWN.with(|s| *s.borrow()));
        UNSCROLLED_HEIGHT.with(|h| h.set(ui.min_rect().bottom() - top));
    }

    /// Panel `id` drawn by `draw` over a document with nothing selected, in `room`.
    fn empty_panel(id: &'static str, draw: fn(&mut VectorcraftApp, &mut Ui), room: egui::Vec2) -> Panel {
        SHOWN.with(|s| *s.borrow_mut() = id);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(room);
        panel.frame();
        panel.frame();
        panel
    }

    /// The empty state's texts as `panel` paints them, in paint order.
    fn empty_state_texts(panel: &Panel, message: &str) -> Vec<(String, egui::Rect)> {
        panel.texts().into_iter().filter(|(text, _)| text == "No text selected" || text == message).collect()
    }

    /// In a dock group tall enough for the Character or Paragraph empty state at the group's full width, the dock body
    /// lays the message out as an unscrolled body does, and the wheel does not move it: the body shows no scroll bar
    /// and keeps no room for one. The groups are a little wider than the widths at which the message wraps onto one
    /// line fewer, so beside a bar's lane it would take one more line, and from the empty state's own height to about
    /// one line more.
    #[test]
    fn an_empty_state_that_fits_its_group_does_not_scroll() {
        let cases = [
            ("character", "Select a text object to edit its character attributes."),
            ("paragraph", "Select a text object to edit its paragraph attributes."),
        ];
        for (id, message) in cases {
            let height_at = |width: f32| {
                let tall = empty_panel(id, draw_unscrolled, egui::vec2(width, 1600.0));
                assert_eq!(empty_state_texts(&tall, message).len(), 2, "{id} shows its empty state: {:?}", tall.texts());
                UNSCROLLED_HEIGHT.with(Cell::get).ceil()
            };
            let mut widths = Vec::new();
            let mut last = height_at(120.0);
            for step in 1..=50 {
                let width = 120.0 + 4.0 * step as f32;
                let height = height_at(width);
                if height < last {
                    widths.extend([width, width + 2.0]);
                }
                last = height;
            }
            assert!(widths.len() >= 4, "{id}: the message wraps onto fewer lines as the group widens");
            for width in widths {
                let height = height_at(width);
                for extra in [0.0, 4.0, 8.0, 12.0] {
                    let room = egui::vec2(width, height + extra);
                    let unscrolled = empty_panel(id, draw_unscrolled, room);
                    let mut docked = empty_panel(id, draw, room);
                    docked.scroll_at(egui::pos2(width / 2.0, room.y / 2.0), -120.0);
                    assert_eq!(
                        empty_state_texts(&docked, message),
                        empty_state_texts(&unscrolled, message),
                        "{id} at {room:?}: the docked empty state is laid out and stays where the unscrolled one is"
                    );
                }
            }
        }
    }

    /// The texts `id`'s body paints after idle frames, shown in its `MemoView` or, with `direct`, directly.
    fn texts(id: &'static str, direct: bool) -> Vec<(String, egui::Rect)> {
        DIRECT.with(|d| d.set(direct));
        let mut panel = panel(id);
        panel.frame();
        let texts = panel.texts();
        DIRECT.with(|d| d.set(false));
        texts
    }

    /// A body shown in its `MemoView` lands where the same body shown directly does: a form panel in its scrolling
    /// stack, a collection panel that fills its room, and the Layers tab.
    #[test]
    fn memoized_bodies_land_where_direct_ones_do() {
        for id in ["stroke", "gradient", "layers"] {
            let direct = texts(id, true);
            assert!(!direct.is_empty(), "{id} paints text");
            assert_eq!(texts(id, false), direct, "the memoized {id} body lands where the direct one does");
        }
    }

    /// A floating window's passes are counted apart from the main window's, so the two can reach the same pass
    /// number. A reading that changes after the main window's pass moves the generation in the floating window's
    /// pass of the same number; a floating window's pass without a change keeps its generation.
    #[test]
    fn each_viewport_keeps_its_own_gesture_reading() {
        egui::Context::set_immediate_viewport_renderer(|ctx, mut viewport| {
            let id = viewport.ids.this;
            let viewports = std::iter::once((id, egui::ViewportInfo::default())).collect();
            let input = egui::RawInput { viewport_id: id, viewports, ..Default::default() };
            ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui)).textures_delta.clear();
        });
        let ctx = crate::testing::ui_context();
        ctx.set_embed_viewports(false);
        let child = egui::ViewportId::from_hash_of("floating panel");
        let reading = Cell::new(1u32);
        let generation = |ctx: &egui::Context| super::Kept::generation(ctx, "viewports", || Some(reading.get()), |a: &u32, b| a != b);
        let mut floating = Vec::new();
        for change in [false, true, false] {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let main_pass = ui.ctx().cumulative_pass_nr();
                generation(ui.ctx());
                if change {
                    reading.set(2);
                }
                ui.ctx().show_viewport_immediate(child, egui::ViewportBuilder::default(), |ui, _| {
                    assert_eq!(ui.ctx().cumulative_pass_nr(), main_pass, "the two windows are at the same pass number");
                    floating.push(generation(ui.ctx()));
                });
            })
            .textures_delta
            .clear();
        }
        assert_eq!(floating.len(), 3, "the floating window ran once in each frame");
        assert!(floating[1].1, "the change after the main window's pass moves the floating window's reading");
        assert_ne!(floating[1].0, floating[0].0, "and its generation");
        assert!(!floating[2].1, "a pass without a change does not move it");
        assert_eq!(floating[2].0, floating[1].0, "and keeps its generation");
    }

    /// The style key of type leaves out what a move changes (the offset of its transform and its cached layout) and
    /// keeps its scale and its type settings.
    #[test]
    fn the_style_key_of_type_keeps_what_a_move_does_not_change() {
        let panel = panel("character");
        let t = {
            let mut app = panel.app();
            app.run("text.create", json!({"x": 100, "y": 140, "text": "HHHH", "size": 36})).unwrap();
            let st = app.session.active().unwrap();
            let id = st.selection.objects.first().copied().unwrap();
            match &st.doc.node(id).unwrap().kind {
                vectorcraft_doc::NodeKind::Text(t) => vectorcraft_doc::TextObject::clone(t),
                _ => panic!("text.create makes type"),
            }
        };
        let key = |t: &vectorcraft_doc::TextObject| super::ObjectStyle::unplaced(t);
        let [a, b, c, d, e, f] = t.xf.as_coeffs();
        let mut moved = t.clone();
        moved.xf = craft_geom::Affine::new([a, b, c, d, e + 40.0, f + 25.0]);
        moved.cached_baselines = vec![(craft_geom::Point::new(0.0, 0.0), craft_geom::Point::new(90.0, 0.0))];
        assert_eq!(key(&moved), key(&t), "a move leaves the key as it was");
        assert!(key(&moved).cached_baselines.is_empty(), "the key holds no cached baselines");
        let mut scaled = t.clone();
        scaled.xf = craft_geom::Affine::new([a * 2.0, b, c, d * 2.0, e, f]);
        assert_ne!(key(&scaled), key(&t), "a scale changes the key");
        let mut vertical = t.clone();
        vertical.vertical = !t.vertical;
        assert_ne!(key(&vertical), key(&t), "vertical type changes the key");
        let mut counted = t.clone();
        counted.list_count += 1;
        assert_ne!(key(&counted), key(&t), "a list count changes the key");
    }
}
