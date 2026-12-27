//! Panel bodies: what the dock area ([`crate::panel_docking`]) draws inside a docked, floating or
//! flyout panel.

use craft::ui::contract::{Lazy, MemoKey, MemoProps, MemoView, Props as _, Scroll, ShowContainer as _};
use craft::ui::layout_components::Stack;
use egui::Ui;

pub(crate) mod inputs;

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

/// The memoized panels with special handling for geometry and selection during a canvas drag.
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
    /// as in a body shown directly. Typing changes the geometry once per key, so there they run on its new generation
    /// and replay in the passes between keys.
    fn live(self, app: &VectorcraftApp, ctx: &egui::Context) -> Live {
        match self {
            DragShows::Style => Live::Drag(GestureStyle::generation(app, ctx).0, 0),
            DragShows::Rows => Live::Drag(0, GestureRows::generation(app, ctx).0),
            DragShows::Geometry => match GestureGeometry::generation(app, ctx) {
                (_, true) if !typing(app) => Live::EveryPass,
                (geometry, _) => Live::Drag(GestureStyle::generation(app, ctx).0, geometry),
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
                | crate::panels::path_length::ID
                | "pathfinder"
                | "patternOptions"
                | crate::panels::properties::QUICK_ACTIONS_ID
                | "repeater"
                | "stroke"
                | "tabs"
                | "threeD"
                | "transform"
                | "transparency"
        ) =>
        {
            // These panels lay out forms. Collection panels own their scrolling viewport
            // and reserve their own footer outside it.
            let scroll = if empty_state_only(app, ui.ctx(), id) { Scroll::vertical().overlay().at_rest() } else { Scroll::vertical() };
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
fn empty_state_only(app: &VectorcraftApp, ctx: &egui::Context, id: &str) -> bool {
    if !matches!(id, "character" | "paragraph") {
        return false;
    }
    type EmptyGate = (Option<(u64, u64, u64)>, Option<u64>, u64, &'static str, bool, bool);
    let gate: EmptyGate = (
        app.session.active().map(|st| (st.uid, st.reverts, st.revision)),
        inputs::selection(app, ctx),
        inputs::text_context(app, ctx),
        app.session.tool_id(),
        app.session.tool_wants_text(),
        app.ui.snap_to_glyph_options,
    );
    let cache = egui::Id::unique(("dock-empty-state", id, ctx.viewport_id()));
    if let Some((previous, empty)) = ctx.data(|data| data.get_temp::<(EmptyGate, bool)>(cache))
        && previous == gate
    {
        return empty;
    }
    let empty = match id {
        "character" => panels::character::shows_only_empty_state(app),
        "paragraph" => panels::paragraph::shows_only_empty_state(app),
        _ => false,
    };
    ctx.data_mut(|data| data.insert_temp(cache, (gate, empty)));
    empty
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
    if p.id == "docInfo" {
        // The report resolves font metadata as it is built. Its document cache has no font key.
        let id = egui::Id::unique("document-info-fonts");
        let fonts = vectorcraft_text::layout_inputs();
        let previous = ui.data_mut(|data| {
            let previous = data.get_temp::<u64>(id);
            data.insert_temp(id, fonts);
            previous
        });
        if previous != Some(fonts) {
            p.app.canvas.doc_info = None;
        }
    }
    panels::show_icon_panel(p.app, ui, p.id);
}

/// Shows panel `id`'s `body`: in a `MemoView` keyed on [`BodyInputs`] for a panel in [`MEMOIZED`] or
/// [`DRAG_MEMOIZED`], without recording for moving Properties geometry, and directly for other panels. The body
/// applies its picks in the pass it receives them, and a memoized view runs in every pass the pointer or the focus engages it.
fn memoized(app: &mut VectorcraftApp, ui: &mut Ui, id: &str, body: fn(&mut BodyProps<'_>, &mut Ui)) {
    let listed = MEMOIZED.contains(&id) || DRAG_MEMOIZED.contains(&id);
    #[cfg(not(target_arch = "wasm32"))]
    if matches!(id, "character" | "properties") {
        crate::font_library::follow_menu(app, ui.ctx());
    }
    #[cfg(test)]
    let memoized = listed && !tests::shown_directly();
    #[cfg(not(test))]
    let memoized = listed;
    // Outside the MemoView: a replayed frame still shows the panel.
    if id == "appearance" {
        panels::appearance::put_popups_away_if_hidden(app, ui);
    }
    // A moving Properties panel must draw live geometry. Avoid recording a body it cannot replay in this pass.
    // Once the geometry stops, its changed generation keys the next recorded body.
    let properties_moving = memoized && id == "properties" && drag_moves_geometry(app, ui.ctx());
    if memoized && !properties_moving && id == "properties" {
        panels::properties::prepare_memo(app);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let recheck = matches!(id, "character" | "properties").then(|| crate::font_menu::recently_added_recheck(app)).flatten();
    let inputs = (memoized && !properties_moving).then(|| BodyInputs::of(app, ui.ctx(), id));
    let mut props = BodyProps { app: &mut *app, id, inputs };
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
    // Typing changes the values in these bodies on each key and keeps their layout: the containers start from what they
    // measured for the last character, as in a body shown directly.
    let layout = (DragShows::of(id) == Some(DragShows::Geometry)).then(|| typing_interaction(props.app)).flatten();
    let view = MemoView::new(("panel-body", id), props, body).shown_out_of_view();
    let _ = match layout {
        Some(layout) => view.layout_version(layout).show(ui),
        None => view.show(ui),
    };
    // A replayed body does not read the Recently Added fonts again. Draw a pass when the list the body last read may
    // change, which changes the body's key ([`inputs::panel`]). Draw one at once when that instant passed after the
    // reading taken before this pass, or when the body cached a list whose instant has already passed.
    #[cfg(not(target_arch = "wasm32"))]
    if matches!(id, "character" | "properties") {
        match crate::font_menu::recently_added_recheck(app) {
            Some((at, false)) => ui.ctx().request_repaint_after(at.duration_since(std::time::SystemTime::now()).unwrap_or_default()),
            Some((at, true)) if recheck != Some((at, true)) => ui.ctx().request_repaint(),
            _ => {}
        }
    }
}

/// Whether panel `id`'s body shows in a `MemoView` keyed on [`BodyInputs`] ([`memoized`]).
pub(crate) fn is_memoized(id: &str) -> bool {
    MEMOIZED.contains(&id) || DRAG_MEMOIZED.contains(&id)
}

/// A version that differs in every pass: what the dock gets for a column that runs in every pass while it stays keyed,
/// so its contents keep their places and sizes from one pass to the next.
pub(crate) fn every_pass(ctx: &egui::Context) -> u64 {
    let mut key = MemoKey::new();
    key.feed_hash(&("every pass", ctx.cumulative_pass_nr()));
    version_of(&key)
}

/// The version the dock gets for what `key` holds.
pub(crate) fn version_of(key: &MemoKey) -> u64 {
    let key = key.finish();
    (key as u64) ^ ((key >> 64) as u64)
}

/// The version of what panel `id`'s body shows, for a body that [`memoized`] keys on [`BodyInputs`] ([`is_memoized`]):
/// the key of those inputs, the Character and Paragraph panels' empty state and the display-size button in the panel's
/// header. In the passes in which the body runs whatever its key (a live preview or drag, moving Properties geometry,
/// or an Appearance popover that closes when its body stops running) it is [`every_pass`], so the dock runs the column
/// holding it. Before a Recently Added font list is due to be read again, it asks for a pass at the time it is due.
pub(crate) fn body_version(app: &VectorcraftApp, ctx: &egui::Context, id: &str) -> u64 {
    if id == "appearance" && (app.ui.appearance_panel.popup_row.is_some() || app.ui.appearance_panel.swatches_for.is_some()) {
        return every_pass(ctx);
    }
    // A replayed body does not read the Recently Added fonts again: draw a pass when the list it last read may change.
    // The inputs of both panels hold whether that instant passed ([`inputs::panel`]), so the version changes once then.
    #[cfg(not(target_arch = "wasm32"))]
    if matches!(id, "character" | "properties")
        && let Some((at, false)) = crate::font_menu::recently_added_recheck(app)
    {
        ctx.request_repaint_after(at.duration_since(std::time::SystemTime::now()).unwrap_or_default());
    }
    if id == "properties" && drag_moves_geometry(app, ctx) {
        return every_pass(ctx);
    }
    let inputs = BodyInputs::of(app, ctx, id);
    if inputs.live == Live::EveryPass {
        return every_pass(ctx);
    }
    let mut key = MemoKey::new();
    inputs.key(&mut key);
    key.feed_hash(&(id, empty_state_only(app, ctx, id), crate::panel_docking::size_button(app, id)));
    // The Quick Actions the body lists come from a cache that [`panels::properties::prepare_memo`] refreshes only
    // when the body runs.
    if id == "properties" {
        key.feed_hash(&panels::properties::quick_actions_version(app));
    }
    version_of(&key)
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

/// Options shared with the Stroke popover, including the last disabled dash pattern.
#[derive(MemoProps)]
struct StrokeOptions {
    hide_options: bool,
    scale_linked: bool,
    dash_last: Option<(Vec<f64>, bool)>,
}

/// What a dock body reads, including panel state that can change between commands.
#[derive(MemoProps)]
struct BodyInputs {
    /// The document's identity and revision. A tool drag uses its baseline revision for the panels
    /// that follow its [`DragShows`] readings.
    document: Option<(u64, u64, u64)>,
    /// The selected artwork, anchors, segments and key object.
    selection: Option<u64>,
    /// Inputs sampled at the panel's turn, independently of the document revision.
    panel: u64,
    #[memo_props(hash = "the saved tool icon family used in Properties")]
    properties_icons: Option<crate::icons::ToolIcons>,
    editing: Option<u64>,
    cms: u64,
    /// The active tool.
    tool: &'static str,
    /// A shared fingerprint of the active tool's actual options.
    tool_options: u64,
    /// Whether the fill is in front of the stroke.
    fill_active: bool,
    /// The options replaced by the Layers Panel Options dialog's OK callback.
    #[memo_props(hash = "the Layers panel's saved display options")]
    layers_options: Option<panels::layers::PanelOptions>,
    /// The Color panel's settings, also edited by the paint chip's Color Mixer popover.
    color_options: Option<craft::color_ui::ui::ColorPanelState>,
    /// The color shown in a picked mode, which a pick changes without a command.
    color_mode_view: Option<panels::color::ModeView>,
    /// Options shared with the Stroke popover, including the last disabled dash pattern.
    stroke_options: Option<StrokeOptions>,
    /// The browser state shared with a paint chip's Swatches popover. `None` for every panel but Swatches: no other
    /// body reads it.
    swatches: Option<panels::swatches::BodyInputs>,
    /// Whether the Swatches footer's library button is pressed. `None` for every panel but Swatches.
    swatch_libraries_open: Option<bool>,
    /// Which font preview owns the current document edit.
    font_preview: Option<u64>,
    /// While a gesture previews its edit (a scrubbed field, a drag on the canvas) or a tool computes its edit,
    /// [`Live::EveryPass`]: a preview can change what new art takes without a command, so the bodies run in every pass
    /// until it ends. For a panel with a [`DragShows`] while the active tool drags on the canvas, what
    /// [`DragShows::live`] gives instead, and for another panel while the Type tool's typing is open, [`Live::Typing`].
    live: Live,
    /// The fonts and hyphenation exceptions ([`vectorcraft_text::layout_inputs`]).
    fonts: u64,
    /// The plug-ins installed.
    plugins: u64,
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
        let live = if inputs::pending(app, ctx, id) {
            Live::EveryPass
        } else if let Some(shows) = shows {
            shows.live(app, ctx)
        } else if !waiting && typing(app) {
            Live::Typing
        } else if in_interaction || waiting || (DRAG_MEMOIZED.contains(&id) && app.session.active().is_some_and(|st| st.undo_group.is_some())) {
            Live::EveryPass
        } else {
            Live::Idle
        };
        let document = app.session.active().map(|d| match &d.interaction {
            Some(it) if tool_drag => (d.uid, d.reverts, it.revision),
            _ => (d.uid, d.reverts, d.revision),
        });
        BodyInputs {
            live,
            document,
            selection: inputs::selection(app, ctx),
            panel: inputs::panel(app, ctx, id),
            properties_icons: (id == "properties").then(|| crate::icons::ToolIcons::of(&app.session.prefs)),
            editing: (STYLE_PANELS.contains(&id) || DRAG_MEMOIZED.contains(&id) || matches!(id, "colorThemes" | "glyphs"))
                .then(|| inputs::generation(ctx, "dock-editing", inputs::editing(app, ctx))),
            cms: panels::color_key(),
            tool: app.session.tool_id(),
            tool_options: inputs::tool_options(app, ctx),
            fill_active: app.session.fill_active,
            layers_options: (id == "layers").then(|| app.ui.layers_panel.clone()),
            color_options: matches!(id, "color" | "gradient").then_some(app.ui.color_panel),
            color_mode_view: app.ui.color_mode_view.clone().filter(|_| matches!(id, "color" | "gradient")),
            stroke_options: matches!(id, "stroke" | "properties").then(|| {
                let stroke = &app.ui.stroke_panel;
                StrokeOptions { hide_options: stroke.hide_options, scale_linked: stroke.scale_linked, dash_last: stroke.dash_last.clone() }
            }),
            swatches: swatches.then(|| panels::swatches::BodyInputs::of(app)),
            swatch_libraries_open: swatches.then(|| panels::library_panel::any_open::<panels::swatches::SwatchLibraries>(&app.ui)),
            font_preview: crate::font_menu::owns_preview(app).then(|| app.session.preview_count()),
            fonts: vectorcraft_text::layout_inputs(),
            plugins: vectorcraft_plugins::registry::revision(),
            lang: crate::i18n::current(),
        }
    }
}

/// Whether the active document's interaction is the Type tool's typing. Each typed character moves the document's
/// revision, which the bodies' [`BodyInputs`] hold, and the caret moves the Type tool's options, so a panel without a
/// [`DragShows`] runs again on each key and replays in the passes between keys.
fn typing(app: &VectorcraftApp) -> bool {
    typing_interaction(app).is_some()
}

/// The id of the Type tool's typing interaction ([`typing`]) in the active document.
fn typing_interaction(app: &VectorcraftApp) -> Option<u64> {
    let it = app.session.active()?.interaction.as_ref()?;
    (app.session.interaction_joined_by_tool() && it.label == "Typing").then_some(it.id)
}

/// Whether a drag of the active tool moved what [`GestureGeometry`] reads in this pass. Typing ([`typing`]) is not a
/// drag: it changes the geometry once per key and then rests.
fn drag_moves_geometry(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    app.session.interaction_joined_by_tool() && !app.session.tool_waiting() && !typing(app) && GestureGeometry::generation(app, ctx).1
}

/// When a panel body runs again besides its other [`BodyInputs`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Live {
    /// Only when another input changes.
    Idle,
    /// While the Type tool's typing is open ([`typing`]), for a panel without a [`DragShows`]: only when another input
    /// changes, as [`Live::Idle`], with a key of its own so that the typing beginning or ending runs the body.
    Typing,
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
            Live::Typing => key.feed_hash(&1u8),
            Live::EveryPass => key.changes_every_pass(),
            Live::Drag(style, shown) => key.feed_hash(&(2u8, style, shown)),
        }
    }
}

/// One reading of what a drag can change, kept with its pass, document revision and a generation
/// that moves when the reading changes. Later bodies can share the reading while the document holds still.
/// Each viewport keeps its own reading: viewports count their passes separately, so a pass in a floating window can
/// have the number of a pass in the main window.
struct Kept<T> {
    pass: u64,
    document: Option<(u64, u64)>,
    generation: u64,
    moved: bool,
    seen: Option<std::sync::Arc<T>>,
}

impl<T> Clone for Kept<T> {
    fn clone(&self) -> Self {
        Kept { pass: self.pass, document: self.document, generation: self.generation, moved: self.moved, seen: self.seen.clone() }
    }
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Kept { pass: 0, document: None, generation: 0, moved: false, seen: None }
    }
}

impl<T: Send + Sync + 'static> Kept<T> {
    /// The generation of the reading kept under `salt` for this pass's viewport, and whether this pass moved it: `read`
    /// runs once per pass of each viewport while its document revision holds. A reading that `differs` from that
    /// viewport's last one, or a missing one, moves the generation.
    fn generation(
        ctx: &egui::Context,
        salt: &'static str,
        document: Option<(u64, u64)>,
        read: impl FnOnce() -> Option<T>,
        differs: impl FnOnce(&T, &T) -> bool,
    ) -> (u64, bool) {
        let id = egui::Id::unique(("dock-gesture", salt, ctx.viewport_id()));
        let pass = ctx.cumulative_pass_nr();
        let mut kept = ctx.data_mut(|d| d.get_temp::<Kept<T>>(id)).unwrap_or_default();
        if kept.seen.is_some() && kept.pass == pass && kept.document == document {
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
        kept.document = document;
        kept.seen = seen.map(std::sync::Arc::new);
        let generation = (kept.generation, kept.moved);
        ctx.data_mut(|d| d.insert_temp(id, kept));
        generation
    }
}

/// A command or preview can change the active drawing between two bodies in one pass.
fn gesture_revision(app: &VectorcraftApp) -> Option<(u64, u64)> {
    app.session.active().map(|st| (st.uid, st.revision))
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
        Kept::generation(ctx, "style", gesture_revision(app), || Self::read(app), |last: &StyleSeen, now| last != now)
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
            gesture_revision(app),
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
            gesture_revision(app),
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
            polytonic_ends: t.polytonic_ends,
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
            whole_width: t.whole_width,
            list_count: t.list_count,
            file_fonts: t.file_fonts.clone(),
            source_lines: t.source_lines.clone(),
            list_level_counts: t.list_level_counts.clone(),
            type_path_paint: t.type_path_paint.clone(),
            cached_bounds: None,
            cached_baselines: Vec::new(),
            cached_ink: None,
            cached_fit: None,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};

    use egui::Ui;
    use serde_json::json;
    use vectorcraft_engine::Session;

    use crate::VectorcraftApp;
    use crate::tests::panel_harness::Panel;

    thread_local! {
        /// How many times this thread ran a panel body.
        static BODY_RUNS: Cell<u64> = const { Cell::new(0) };
        /// Tool-options encodings used to build panel input keys on this thread.
        static TOOL_OPTIONS_KEYS: Cell<u64> = const { Cell::new(0) };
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

    pub(super) fn count_tool_options_key() {
        TOOL_OPTIONS_KEYS.with(|n| n.set(n.get() + 1));
    }

    pub(super) fn count_live_properties_capture() {
        LIVE_PROPERTIES_CAPTURES.with(|n| n.set(n.get() + 1));
    }

    /// How many panel bodies this thread has run so far.
    pub(crate) fn runs() -> u64 {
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
        panel_with_paint(id, false)
    }

    fn panel_with_paint(id: &'static str, record: bool) -> Panel {
        SHOWN.with(|s| *s.borrow_mut() = id);
        let app = properties_app();
        let mut panel = if record { Panel::recording(app, draw) } else { Panel::new(app, draw) };
        panel.frame();
        panel.frame();
        panel
    }

    /// Restore normal replay even if an exact-scope audit assertion panics.
    struct ReplayAudit(egui::Context);

    impl Drop for ReplayAudit {
        fn drop(&mut self) {
            craft::ui::testing::audit_replays(&self.0, false);
        }
    }

    /// How many times `frames` frames run the body.
    fn runs_in(panel: &mut Panel, frames: usize) -> u64 {
        let before = runs();
        for _ in 0..frames {
            panel.frame();
        }
        runs() - before
    }

    /// Finish requested picture batches and animations before measuring an idle interval. The finite
    /// frame count catches runaway work; it is not a wall-clock or rendering-speed bound.
    fn finish_requested_frames(panel: &mut Panel, id: &str) {
        let mut quiet = 0;
        for frame in 0..256 {
            panel.frame();
            quiet = if panel.next_frame_asked() { 0 } else { quiet + 1 };
            if quiet == 2 {
                eprintln!("perf19562 settled_panel={id} requested_frames={}", frame + 1);
                return;
            }
        }
        panic!("{id} still requests frames after the fixture's 256-frame runaway guard");
    }

    /// Rejected app commands advance the dispatch counter but change neither the document nor the panel's contents.
    fn unchanged_after_rejected_commands(id: &'static str) {
        let mut panel = panel(id);
        runs_in(&mut panel, 12);
        if id == "glyphs" {
            finish_requested_frames(&mut panel, id);
            assert_eq!(runs_in(&mut panel, 1), 0, "the completed Glyphs frame replays before the measured commands");
            assert!(!panel.next_frame_asked(), "the Glyphs grid has no remaining requested pictures");
        }
        let shown = panel.values();
        let texts = panel.texts();
        let document = panel.app().session.active().map(|d| (d.uid, d.revision));
        let mut body_runs = 0;
        for _ in 0..8 {
            assert!(panel.app().run("__perf19562_unregistered__", json!({})).is_err());
            assert_eq!(panel.app().session.active().map(|d| (d.uid, d.revision)), document);
            body_runs += runs_in(&mut panel, 1);
            assert_eq!(panel.values(), shown, "the rejected command changes no {id} values");
            assert_eq!(panel.texts(), texts, "the rejected command changes no {id} text or placement");
        }
        eprintln!("perf19562 panel={id} rejected_commands=8 body_runs={body_runs}");
        assert_eq!(body_runs, 0, "unchanged {id} inputs must replay after rejected commands");
    }

    #[test]
    fn perf19562_rejected_commands_replay_color() {
        unchanged_after_rejected_commands("color");
    }

    #[test]
    fn perf19562_rejected_commands_replay_stroke() {
        unchanged_after_rejected_commands("stroke");
    }

    #[test]
    fn perf19562_rejected_commands_replay_layers() {
        unchanged_after_rejected_commands("layers");
    }

    #[test]
    fn perf19562_rejected_commands_replay_doc_info() {
        unchanged_after_rejected_commands("docInfo");
    }

    fn unchanged_idle_body_replays(id: &'static str) {
        let mut panel = panel(id);
        runs_in(&mut panel, 12);
        let shown = panel.values();
        let texts = panel.texts();
        let count = runs_in(&mut panel, 8);
        eprintln!("perf19562 panel={id} idle_frames=8 body_runs={count}");
        assert_eq!(panel.values(), shown);
        assert_eq!(panel.texts(), texts);
        assert_eq!(count, 0, "settled idle {id} contents must replay");
    }

    #[test]
    fn perf19562_idle_align_replays() {
        unchanged_idle_body_replays("align");
    }

    #[test]
    fn perf19562_idle_transform_replays() {
        unchanged_idle_body_replays("transform");
    }

    #[test]
    fn perf19562_idle_properties_replays() {
        unchanged_idle_body_replays("properties");
    }

    #[test]
    fn perf19562_tool_options_are_encoded_once_for_unchanged_inputs_in_a_pass() {
        let panel = panel("color");
        let ctx = egui::Context::default();
        let before = TOOL_OPTIONS_KEYS.with(Cell::get);
        {
            let app = panel.app();
            for id in super::MEMOIZED {
                let _ = super::BodyInputs::of(&app, &ctx, id);
            }
        }
        let encoded = TOOL_OPTIONS_KEYS.with(Cell::get) - before;
        eprintln!("perf19562 panels={} tool_options_encodings={encoded}", super::MEMOIZED.len());
        assert_eq!(encoded, 1, "unchanged tool options are encoded once for the viewport pass");
    }

    #[test]
    fn help_bar_toggle_replays_unchanged_panel_bodies() {
        for id in super::MEMOIZED.into_iter().chain(super::DRAG_MEMOIZED) {
            let mut panel = panel(id);
            runs_in(&mut panel, 12);
            if id == "glyphs" {
                finish_requested_frames(&mut panel, id);
                assert_eq!(runs_in(&mut panel, 1), 0, "the completed Glyphs frame replays before the measured command");
                assert!(!panel.next_frame_asked(), "the Glyphs grid has no remaining requested pictures");
            }
            let before = panel.app().ui.help_bar;
            let values = panel.values();
            let texts = panel.texts();
            panel.app().run("window.helpBar", json!({})).unwrap();
            assert_eq!(panel.app().ui.help_bar, !before, "the command changed the Help Bar");
            assert_eq!(runs_in(&mut panel, 2), 0, "{id} replays");
            assert_eq!(panel.values(), values);
            assert_eq!(panel.texts(), texts);
        }
    }

    #[test]
    fn rejected_commands_replay_every_settled_panel_body() {
        for id in super::MEMOIZED.into_iter().chain(super::DRAG_MEMOIZED) {
            unchanged_after_rejected_commands(id);
        }
    }

    #[test]
    fn properties_replays_after_help_toggle_and_refreshes_arranged_quick_actions() {
        let mut panel = panel("properties");
        panel.room(egui::vec2(360.0, 720.0));
        panel.app().ui.quick_actions.insert("path".into(), vec!["object.lock".into()]);
        runs_in(&mut panel, 12);
        assert!(panel.enabled("Lock"));
        assert!(!panel.shows("Offset Path"));

        panel.app().run("window.helpBar", json!({})).unwrap();
        assert_eq!(runs_in(&mut panel, 2), 0);
        assert!(panel.enabled("Lock"));

        panel.app().ui.quick_actions.insert("path".into(), vec!["object.path.offsetPath".into()]);
        assert!(runs_in(&mut panel, 2) > 0);
        assert!(!panel.shows("Lock"));
        assert!(panel.enabled("Offset Path"));
    }

    #[test]
    fn gradient_options_hidden_directly_remove_the_type_controls() {
        let mut panel = panel("gradient");
        runs_in(&mut panel, 12);
        assert!(panel.shows("Edit Gradient"));
        crate::panels::set_part_hidden(&mut panel.app(), "gradient-hide-options", true);
        assert!(runs_in(&mut panel, 2) > 0);
        assert!(!panel.shows("Edit Gradient"));
    }

    #[test]
    fn stroke_unit_preference_refreshes_the_displayed_weight() {
        let mut panel = panel("stroke");
        panel.app().run("stroke.set", json!({"weight": 72})).unwrap();
        runs_in(&mut panel, 12);
        assert_eq!(runs_in(&mut panel, 5), 0);
        assert_eq!(panel.value("Weight").as_deref().and_then(leading_number), Some(72.0));
        panel.app().session.prefs.units_stroke = "millimeters".into();
        assert!(runs_in(&mut panel, 2) > 0);
        assert_eq!(panel.value("Weight").as_deref().and_then(leading_number), Some(25.4));
    }

    #[test]
    fn new_art_color_refreshes_without_a_document_or_command() {
        let mut panel = panel("color");
        assert!(panel.app().session.close_document(0));
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 5), 0);
        let values = panel.values();
        panel.app().session.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(51, 102, 153));
        assert!(runs_in(&mut panel, 2) > 0);
        assert_ne!(panel.values(), values);
        assert!(panel.shows_value_with(|v| v.eq_ignore_ascii_case("336699")));
    }

    #[test]
    fn same_pass_tool_option_change_updates_the_properties_field() {
        use craft::ui::contract::MemoKey;
        use std::rc::Rc;

        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.select_tool("scallop");
        app.session.set_tool_option("complexity", &json!(7));
        let change = Rc::new(Cell::new(false));
        let pending = Rc::clone(&change);
        let mut panel = Panel::showing(app, move |app, ui| {
            if pending.replace(false) {
                let before = super::BodyInputs::of(app, ui.ctx(), "properties");
                app.session.set_tool_option("complexity", &json!(12));
                let after = super::BodyInputs::of(app, ui.ctx(), "properties");
                assert_ne!(MemoKey::of(&after), MemoKey::of(&before));
            }
            super::panel_body(app, ui, "properties");
        });
        assert_eq!(panel.value("Complexity").as_deref().and_then(leading_number), Some(7.0));
        change.set(true);
        panel.frame();
        assert_eq!(panel.value("Complexity").as_deref().and_then(leading_number), Some(12.0));
    }

    #[test]
    fn memoized_properties_consumes_next_frame_flyout_focus() {
        let mut panel = panel("properties");
        runs_in(&mut panel, 12);
        assert_eq!(runs_in(&mut panel, 5), 0);
        assert!(!panel.focused("Rotate"));
        {
            let mut app = panel.app();
            app.run("window.focusSelectionProperties", json!({})).unwrap();
            app.ui.open_panel = Some("properties".into());
        }
        panel.frame();
        assert!(!panel.focused("Rotate"), "the first flyout frame defers focus");
        panel.frame();
        assert!(panel.focused("Rotate"), "the next frame delivers focus");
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
        let counters = |app: &VectorcraftApp| (app.run_count, app.session.journal.len(), app.session.journal.rewrites());
        let before = super::BodyInputs::of(&panel.app(), panel.ctx(), "layers");
        let before_commands = counters(&panel.app());
        let options = panel.app().ui.layers_panel.clone();
        panel.app().ui.layers_panel = crate::panels::layers::PanelOptions { layers_only: true, ..options };
        let after = super::BodyInputs::of(&panel.app(), panel.ctx(), "layers");
        assert_eq!(after.document, before.document);
        assert_eq!(counters(&panel.app()), before_commands);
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

    /// Picking the mode the settings already hold changes which values show without a command or a new setting.
    #[test]
    fn a_picked_color_mode_refreshes_the_body() {
        let mut panel = panel("color");
        {
            let mut app = panel.app();
            app.run("paint.setFill", json!({"color": "#336699", "keepModel": true})).unwrap();
            app.ui.color_panel.mode = craft::color_ui::ui::ColorPanelMode::CmykSliders;
        }
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "the Color panel has settled");
        let values = panel.values();
        {
            let mut app = panel.app();
            let target = crate::panels::color::target_now(&app);
            crate::panels::color::set_mode(&mut app, &target, craft::color_ui::ui::ColorPanelMode::CmykSliders);
        }
        assert!(runs_in(&mut panel, 2) > 0, "the pick runs the body again");
        assert_ne!(panel.values(), values, "the fields show inks");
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

    /// A completed Location gesture keeps tracking an external preview until its owner ends. The retired
    /// tracking still rejects late events, but does not keep an unfocused, idle panel running.
    #[test]
    fn a_completed_gradient_location_replays_after_its_joined_preview_ends() {
        for commit in [false, true] {
            let mut panel = panel("gradient");
            let room = egui::vec2(320.0, 1200.0);
            panel.room(room);
            let stops = json!([
                {"offset": 0, "color": "#ffffff"},
                {"offset": 0.4, "color": "#808080"},
                {"offset": 0.6, "color": "#404040"},
                {"offset": 1, "color": "#000000"},
            ]);
            panel.app().run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
            panel.app().run("gradient.selectStop", json!({"index": 1})).unwrap();
            panel.advance(0.5);
            runs_in(&mut panel, 12);
            let read_stops = |app: &VectorcraftApp| match crate::panels::active_paint(app) {
                vectorcraft_color::Paint::Gradient(gradient) => gradient.gradient.stops,
                _ => panic!("the selected rectangle has a gradient fill"),
            };
            let before = read_stops(&panel.app());
            {
                let mut app = panel.app();
                app.begin_interaction("Other edit").unwrap();
                app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": stops})).unwrap();
            }
            panel.frame();
            assert!(panel.app().session.in_interaction(), "the external preview remains open before the Location gesture");
            let role = craft::ui::contract::Role::SPIN_BUTTON;
            assert!(panel.enabled_role("Location", role), "the real Location control accepts the joined gesture");
            assert_eq!(panel.numeric_role("Location", role).and_then(|number| number.value), Some(40.0));
            assert_eq!(panel.app().session.selected_stop(), Some(1));
            // Production permits label scrubbing, not dragging the numeric field's body. A real
            // focused wheel gesture takes the same Location edit-event path under that policy.
            panel.wheel_field("Location", 40);
            {
                let app = panel.app();
                eprintln!(
                    "perf19562 joined_location commit={commit} value={:?} stops={:?} shown={:?} interaction={} tracking={:?}",
                    panel.numeric_role("Location", role).and_then(|number| number.value),
                    read_stops(&app),
                    app.session.shown_stop(),
                    app.session.in_interaction(),
                    crate::panels::gradient::location_gesture(&app),
                );
            }
            assert_eq!(panel.app().session.shown_stop(), Some(2), "the gray stop moved past its neighbor");
            assert_eq!(panel.numeric_role("Location", craft::ui::contract::Role::SPIN_BUTTON).and_then(|number| number.value), Some(80.0),);
            panel.end_wheel();
            assert!(panel.app().session.in_interaction(), "ending Location does not end the preview it joined");
            assert!(crate::panels::gradient::location_gesture(&panel.app()).is_some(), "the joined gesture keeps tracking its owner");
            {
                let mut app = panel.app();
                if commit {
                    app.session.commit_interaction().unwrap();
                } else {
                    app.session.cancel_interaction().unwrap();
                }
                app.sync_views();
            }
            panel.frame();
            let mut expected = before;
            if commit {
                expected[1].offset = 0.8;
                expected.sort_by(|left, right| left.offset.total_cmp(&right.offset));
            }
            assert_eq!(read_stops(&panel.app()), expected, "only the gray stop moves, and cancel restores every stop");
            assert_eq!(panel.app().session.selected_stop(), Some(if commit { 2 } else { 1 }));
            assert_eq!(
                panel.numeric_role("Location", craft::ui::contract::Role::SPIN_BUTTON).and_then(|number| number.value),
                Some(if commit { 80.0 } else { 40.0 }),
            );
            assert!(panel.enabled("Delete Stop"), "the restored or committed gray stop remains editable");
            // A focused field or a hovered body intentionally stays live; end those engagements first.
            panel.click_at(egui::pos2(8.0, room.y - 8.0));
            panel.frame_with(vec![egui::Event::PointerMoved(egui::pos2(room.x + 20.0, room.y + 20.0))]);
            panel.advance(0.5);
            runs_in(&mut panel, 12);
            assert!(!panel.focused("Location"), "the counter does not measure a focused field");
            assert!(!panel.app().session.in_interaction() && !panel.app().session.tool_waiting());
            assert!(crate::panels::gradient::location_gesture(&panel.app()).is_some(), "the completed record remains to reject late events");
            let count = runs_in(&mut panel, 10);
            eprintln!("perf19562 retired_gradient commit={commit} idle_frames=10 body_runs={count}");
            assert_eq!(count, 0, "retired joined tracking does not rebuild an idle Gradient body");
        }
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

    /// With the preview off, a placed file read in the background, without an edit of the document, runs the
    /// Separations Preview panel again and lists the file's spot ink.
    #[test]
    fn a_placed_file_read_later_lists_its_ink_in_the_separations_panel() {
        use vectorcraft_doc::{Document, ImageBlob, LinkInfo, Node, NodeId, NodeKind, PlacedDocument};

        let _view = crate::testing::DefaultProofView::new();
        let mut panel = panel("separations");
        let mut doc = Document::new(100.0, 100.0);
        let placed = PlacedDocument {
            link: LinkInfo::new("later-ink.vectorcraft"),
            key: "separations-later-ink".into(),
            bounding: false,
            page_box: Default::default(),
            width: 20.0,
            height: 20.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", b"later ink".to_vec());
        let bytes = blob.bytes.clone();
        doc.images.insert(placed.key.clone(), blob);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, Node::new(NodeId(50), NodeKind::PlacedDocument(Box::new(placed.clone())))).unwrap();
        assert!(panel.app().session.replace_document(0, doc));
        runs_in(&mut panel, 10);
        let lists_ink = |panel: &Panel| panel.texts().iter().any(|(text, _)| text == "Later Ink (spot)");
        assert!(!lists_ink(&panel), "the file is not read yet");

        let mut file = Document::new(20.0, 20.0);
        let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 1.0, 1.0, 0.0));
        file.swatches.push(vectorcraft_color::Swatch { name: "Later Ink".into(), paint, global: true, spot: true });
        let read = (file, Node::group(NodeId(1), vec![]), craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
        vectorcraft_doc::placed_document::prime(&placed, bytes, read);
        assert!(runs_in(&mut panel, 2) > 0, "the read runs the Separations Preview panel again");
        assert!(lists_ink(&panel), "and it lists the ink: {:?}", panel.texts());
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

    #[test]
    fn idle_geometry_panels_replay_until_their_inputs_change() {
        for id in super::DRAG_MEMOIZED {
            let mut panel = panel(id);
            runs_in(&mut panel, 8);
            assert_eq!(runs_in(&mut panel, 5), 0, "idle frames replay {id}");
            if id == "align" {
                assert!(panel.shows("Distribute Spacing"));
                panel.app().run("ui.align.hideOptions", json!({})).unwrap();
                assert!(runs_in(&mut panel, 2) > 0);
                assert!(!panel.shows("Distribute Spacing"));
            } else {
                let before = panel.value("X position").expect("the X field shows");
                panel.app().ui.transform_panel.reference_point = 0;
                assert!(runs_in(&mut panel, 2) > 0);
                let after = panel.value("X position").expect("the X field still shows");
                assert_ne!(after, before, "{id} shows the selected reference point");
            }
            runs_in(&mut panel, 8);
            assert_eq!(runs_in(&mut panel, 5), 0, "the updated {id} body replays");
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

    /// Panel `id` drawn by `draw` in `room` where it shows only its empty state: Paragraph over a document with
    /// nothing selected, Character without a document.
    fn empty_panel(id: &'static str, draw: fn(&mut VectorcraftApp, &mut Ui), room: egui::Vec2) -> Panel {
        SHOWN.with(|s| *s.borrow_mut() = id);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        if id != "character" {
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        }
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

    /// Introducing an outer memo view must also preserve the idle panels' existing plain layout.
    /// Each fixture keeps one mode throughout construction and both edits, with its own app and caches.
    #[test]
    fn geometry_panel_pixels_match_the_plain_layout_through_selection_changes() {
        use egui_kittest::TestRenderer as _;

        struct Picture {
            size: (u32, u32),
            bytes: Vec<u8>,
        }

        fn pictures(id: &'static str, direct: bool) -> Vec<Picture> {
            struct Restore(bool);
            impl Drop for Restore {
                fn drop(&mut self) {
                    DIRECT.with(|mode| mode.set(self.0));
                }
            }
            let _restore = Restore(DIRECT.with(|mode| mode.replace(direct)));
            let mut panel = panel_with_paint(id, true);
            let mut renderer = egui_kittest::wgpu::WgpuTestRenderer::new();
            let mut pictures = Vec::new();
            for changed in [false, true] {
                if changed {
                    panel.app().run("shape.rectangle", json!({"x": 60, "y": 70, "width": 25, "height": 30})).unwrap();
                }
                runs_in(&mut panel, 12);
                finish_requested_frames(&mut panel, id);
                let before = runs();
                panel.frame();
                let body_runs = runs() - before;
                if direct {
                    assert!(body_runs > 0, "the plain {id} body actually draws");
                } else {
                    assert_eq!(body_runs, 0, "the settled {id} body replays");
                }
                let mut paint = panel.take_paint();
                renderer.handle_delta(&mut paint.textures_delta);
                let image = renderer.render(panel.ctx(), &paint).expect("the independent panel fixture renders");
                assert!(image.width() > 0 && image.height() > 0);
                assert!(image.pixels().any(|pixel| pixel.0[3] != 0), "{id} draws visible pixels");
                pictures.push(Picture { size: image.dimensions(), bytes: image.into_raw() });
            }
            pictures
        }

        for id in super::DRAG_MEMOIZED {
            let plain = pictures(id, true);
            let memo = pictures(id, false);
            assert_eq!(plain.len(), 2, "the plain history includes the initial and changed selection");
            assert_eq!(memo.len(), plain.len(), "both fixtures run the full same history");
            for (step, (plain, memo)) in plain.iter().zip(&memo).enumerate() {
                assert_eq!(memo.size, plain.size, "{id} keeps the plain layout's image dimensions at step {step}");
                assert!(
                    memo.bytes == plain.bytes,
                    "{id} changes the plain layout's pixels at step {step}; first differing channel {:?}",
                    memo.bytes.iter().zip(&plain.bytes).position(|(left, right)| left != right),
                );
                eprintln!("perf19562 plain_layout_panel={id} step={step} pixels={} differing_channels=0", memo.size.0 * memo.size.1);
            }
        }
    }

    /// Compare actual rendered frames, including retained textures and font-atlas updates, rather than
    /// only text positions or shapes. A replay must paint exactly what a fresh outer body paints.
    #[test]
    fn settled_panel_replay_preserves_rendered_pixels() {
        use egui_kittest::TestRenderer as _;

        for id in super::MEMOIZED.into_iter().chain(super::DRAG_MEMOIZED) {
            let mut panel = panel_with_paint(id, true);
            let mut renderer = egui_kittest::wgpu::WgpuTestRenderer::new();
            for changed in [false, true] {
                if changed {
                    panel.app().run("shape.rectangle", json!({"x": 60, "y": 70, "width": 25, "height": 30})).unwrap();
                }
                runs_in(&mut panel, 12);
                finish_requested_frames(&mut panel, id);
                let before = runs();
                panel.frame();
                assert_eq!(runs(), before, "the settled {id} frame replays before its pixels are captured");
                let mut paint = panel.take_paint();
                renderer.handle_delta(&mut paint.textures_delta);
                let replay = renderer.render(panel.ctx(), &paint).expect("the recorded replay renders");
                assert!(replay.width() > 0 && replay.height() > 0, "{id} renders a real image");
                assert!(replay.pixels().any(|pixel| pixel.0[3] != 0), "{id} paints visible pixels");
                let fresh = {
                    let _reset = ReplayAudit(panel.ctx().clone());
                    craft::ui::testing::audit_replays(panel.ctx(), true);
                    // The audit reruns the outer body in its exact memoized scope. Nested views may
                    // replay, as they do in an ordinary fresh body; no widget IDs or layout versions change.
                    let before = runs();
                    panel.frame();
                    assert!(runs() > before, "the audit actually reruns the {id} body");
                    let mut paint = panel.take_paint();
                    renderer.handle_delta(&mut paint.textures_delta);
                    renderer.render(panel.ctx(), &paint).expect("the fresh outer body renders")
                };
                assert_eq!(replay.dimensions(), fresh.dimensions(), "{id} keeps its rendered dimensions after edit={changed}");
                assert!(replay.as_raw() == fresh.as_raw(), "{id} replay and fresh body pixels differ after edit={changed}");
                eprintln!("perf19562 pixels_panel={id} edit={changed} pixels={} differing_channels=0", replay.width() * replay.height());
            }
        }
    }

    /// When a thumbnail job finishes, it requests a frame. The Layers thumbnail store gains a picture after the job runs,
    /// the panel settles, and the next frame replays the body.
    #[test]
    fn settled_layers_panel_replays_after_a_thumbnail_job_lands() {
        let jobs = std::sync::Arc::new(craft::host::ManualJobs::new());
        SHOWN.with(|s| *s.borrow_mut() = "layers");
        let mut panel = Panel::new(properties_app_with_jobs(jobs.clone()), draw);
        jobs.run_all();
        finish_requested_frames(&mut panel, "layers");
        assert_eq!(jobs.waiting(), 0, "no job waits before the edit");
        let uid = panel.app().session.active().map(|st| st.uid).expect("a document is open");
        let picture_bytes = |panel: &Panel| crate::panels::layers::layer_thumbnails(panel.ctx(), uid).cache().statistics(panel.ctx()).bytes;
        let before = picture_bytes(&panel);
        let d: String = std::iter::once("M 0 0".to_owned()).chain((1..=2_100).map(|i| format!(" L {} {}", i % 190, (i * 7) % 190))).collect();
        panel.app().run("path.create", json!({ "d": d })).unwrap();
        runs_in(&mut panel, 12);
        assert!(jobs.waiting() > 0, "a Layers thumbnail of the long path is queued as a job");
        assert!(runs_in(&mut panel, 1) > 0, "the body runs while its thumbnail waits");
        assert!(!panel.next_frame_asked(), "the panel asks for no frame while the job waits");
        jobs.run_all();
        assert!(panel.next_frame_asked(), "the job's end asks for the frame that shows its picture");
        finish_requested_frames(&mut panel, "layers");
        assert!(picture_bytes(&panel) > before, "the Layers thumbnail store gains a picture after the job runs");
        assert_eq!(runs_in(&mut panel, 1), 0, "the settled Layers frame replays after the thumbnail job's picture lands");
    }

    #[test]
    fn settled_geometry_panel_replay_preserves_clipped_shapes() {
        // Use panels whose content has no asynchronously produced thumbnail texture.
        for id in super::DRAG_MEMOIZED.into_iter().chain(["attributes", "cssProperties", "docInfo"]) {
            let mut panel = panel(id);
            for changed in [false, true] {
                if changed {
                    panel.app().run("shape.rectangle", json!({"x": 60, "y": 70, "width": 25, "height": 30})).unwrap();
                }
                runs_in(&mut panel, 12);
                let before = runs();
                let painted = |shapes: Vec<(egui::Rect, egui::Shape)>| {
                    // Noop is an allocation placeholder and the tessellator paints nothing for it.
                    shapes.into_iter().filter(|(_, shape)| !matches!(shape, egui::Shape::Noop)).collect::<Vec<_>>()
                };
                let replay = painted(panel.clipped_shapes());
                assert_eq!(runs(), before, "{id} captures a replay");
                assert!(!replay.is_empty(), "{id} paints clipped shapes");
                let fresh = {
                    let _reset = ReplayAudit(panel.ctx().clone());
                    craft::ui::testing::audit_replays(panel.ctx(), true);
                    let before = runs();
                    let fresh = painted(panel.clipped_shapes());
                    assert!(runs() > before, "the audit actually reruns the {id} body");
                    fresh
                };
                assert_eq!(replay, fresh, "{id} ordered paint and clips after edit={changed}");
            }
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
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.select_tool("circle");
        app.session.set_tool_option("roundSizes", &json!(false));
        let encodings = TOOL_OPTIONS_KEYS.with(Cell::get);
        let mut options = Vec::new();
        let reading = Cell::new(1u32);
        let generation = |ctx: &egui::Context| super::Kept::generation(ctx, "viewports", None, || Some(reading.get()), |a: &u32, b| a != b);
        let mut floating = Vec::new();
        for change in [false, true, false] {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let main_pass = ui.ctx().cumulative_pass_nr();
                generation(ui.ctx());
                let main_options = super::inputs::tool_options(&app, ui.ctx());
                if change {
                    reading.set(2);
                    app.session.set_tool_option("roundSizes", &json!(true));
                }
                ui.ctx().show_viewport_immediate(child, egui::ViewportBuilder::default(), |ui, _| {
                    assert_eq!(ui.ctx().cumulative_pass_nr(), main_pass, "the two windows are at the same pass number");
                    floating.push(generation(ui.ctx()));
                    let floating_options = super::inputs::tool_options(&app, ui.ctx());
                    options.push((main_options, floating_options));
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
        assert_eq!(options[0].0, options[0].1);
        assert_ne!(options[1].0, options[1].1, "the floating window reads the change made after the main window's read");
        assert_eq!(options[2].0, options[2].1);
        assert_eq!(TOOL_OPTIONS_KEYS.with(Cell::get) - encodings, 4, "each viewport encodes each of its two distinct option readings once");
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

    /// Creates a document with a rectangle selected, after the installed fonts' scan ends. The jobs queued through its
    /// host run on the calling thread.
    fn properties_app() -> VectorcraftApp {
        // A body that waits for a job's picture (a Layers row thumbnail made on a lane) runs in every pass until the
        // picture lands, and asks for no pass while it waits. On a worker thread, how many passes that takes depends
        // on the machine's load, so a pass meant to replay could run the body. Inline jobs finish in the pass that
        // queues them, and their wake asks for the pass that applies the picture.
        properties_app_with_jobs(std::sync::Arc::new(craft::host::InlineJobs))
    }

    /// [`properties_app`] with its background jobs run by `jobs`.
    fn properties_app_with_jobs(jobs: std::sync::Arc<dyn craft::host::Jobs>) -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        // The scan of the installed fonts, which the app starts, changes the fonts' generation when it ends, and the
        // bodies' inputs hold that generation: wait for it, or an idle frame that it ends in runs the body.
        vectorcraft_text::FontDb::global().family_list();
        app.host = std::sync::Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs).build());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        app
    }

    /// What the Properties panel shows of the app that can change without a command runs it again within three frames
    /// without input after it changes, and the frames after replay it.
    #[test]
    fn what_the_properties_panel_reads_without_a_command_runs_it() {
        type Change = fn(&mut VectorcraftApp);
        let changes: [(&str, Change); _] = [
            ("the reference point", |app| app.ui.transform_panel.reference_point = 0),
            ("the Align To choice", |app| app.ui.align_to = crate::panels::align::AlignTo::Artboard),
            ("the distribute spacing", |app| app.ui.align_spacing = 12.0),
            ("the rulers", |app| app.ui.view.rulers = !app.ui.view.rulers),
            ("Snap to Grid", |app| app.ui.view.snap_to_grid = !app.ui.view.snap_to_grid),
            ("Smart Guides", |app| app.ui.view.smart_guides = !app.ui.view.smart_guides),
            ("the open panel flyout", |app| app.ui.open_panel = Some("color".into())),
            ("the Quick Actions arranged", |app| {
                app.ui.quick_actions.insert("path".into(), vec!["object.lock".into()]);
            }),
            ("the active artboard's ruler origin", |app| {
                let before = app.ruler_origin();
                let artboard = app.view().unwrap().artboard;
                // Update the stored offset directly so the document revision stays fixed.
                let doc = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
                let id = doc.artboards[artboard].id;
                doc.artboard_ruler_origins.insert(id, craft_geom::Vec2::new(12.0, 18.0));
                assert_ne!(app.ruler_origin(), before, "the ruler origin moves");
            }),
            ("the saved tracing presets", |app| {
                let before = app.session.trace_presets_revision();
                let mut prefs = app.session.prefs.clone();
                prefs.trace_presets.push(vectorcraft_engine::cmd::TracePreset { name: "Proof Trace".into(), params: Default::default() });
                app.session.apply_prefs(prefs);
                assert_ne!(app.session.trace_presets_revision(), before);
            }),
            ("the stroke unit", |app| app.session.prefs.units_stroke = "millimeters".into()),
            ("numbers without units", |app| {
                let points = app.session.prefs.numbers_without_units_are_points;
                app.session.prefs.numbers_without_units_are_points = !points;
            }),
            ("the keyboard increment", |app| app.session.prefs.keyboard_increment = 3.0),
            ("Constrain Angle", |app| app.session.prefs.constrain_angle = 15.0),
            ("Scale Corners", |app| app.session.prefs.scale_corners = !app.session.prefs.scale_corners),
            ("Scale Strokes & Effects", |app| app.session.prefs.scale_strokes = !app.session.prefs.scale_strokes),
            ("new art with basic appearance", |app| app.session.prefs.new_art_basic = !app.session.prefs.new_art_basic),
            ("Use Preview Bounds", |app| app.session.prefs.use_preview_bounds = !app.session.prefs.use_preview_bounds),
            ("Measure Type by Glyph Bounds", |app| app.session.prefs.type_glyph_bounds = !app.session.prefs.type_glyph_bounds),
            ("Keep Bounding Box Square to the Page", |app| {
                app.session.prefs.bounding_box_stays_square = !app.session.prefs.bounding_box_stays_square;
            }),
            ("Trim Inner Stroke Lobes", |app| {
                app.session.prefs.trim_inner_stroke_lobes = !app.session.prefs.trim_inner_stroke_lobes;
            }),
            ("Constrain Proportions", |app| app.session.prefs.constrain_proportions = !app.session.prefs.constrain_proportions),
            ("Use Registration Point for Symbol", |app| {
                app.session.prefs.use_registration_point_for_symbol = !app.session.prefs.use_registration_point_for_symbol;
            }),
            ("Show Contour Gradient", |app| app.session.prefs.show_contour_gradient = !app.session.prefs.show_contour_gradient),
            ("the East Asian Type unit", |app| app.session.prefs.units_asian_type = "ha".into()),
            ("the font preview size", |app| app.session.prefs.font_preview_size = "large".into()),
            ("the recent font limit", |app| app.session.prefs.recent_fonts_count += 1),
            ("the saved artboard presets", |app| {
                app.session
                    .prefs
                    .new_doc_presets
                    .push(vectorcraft_engine::cmd::newdoc::DocSettings { name: "Custom Size".into(), ..Default::default() });
            }),
            ("the Global Edit settings", |app| app.session.global_edit_options.appearance = !app.session.global_edit_options.appearance),
            ("the interface direction", |app| app.session.prefs.ui_direction = "rtl".into()),
            ("the favorite fonts", |app| app.ui.favorite_fonts.push("Test Family".into())),
            ("the font filters", |app| app.ui.font_filters.variable = !app.ui.font_filters.variable),
            ("Fade Region Outside Artboard", |app| {
                app.session.prefs.fade_region_outside_artboard = !app.session.prefs.fade_region_outside_artboard;
            }),
            ("Update While Dragging", |app| {
                app.session.prefs.artboard_update_while_dragging = !app.session.prefs.artboard_update_while_dragging;
            }),
            ("Convert to Artboards Offset", |app| app.session.prefs.convert_to_artboards_offset += 1.0),
            ("Include Locked and Hidden", |app| {
                app.session.prefs.move_locked_with_artboard = !app.session.prefs.move_locked_with_artboard;
            }),
        ];
        let next = std::rc::Rc::new(Cell::<Option<(&str, Change)>>::new(None));
        let before_draw = next.clone();
        let mut panel = Panel::showing(properties_app(), move |app, ui| {
            if let Some((what, change)) = before_draw.take() {
                let revision = app.session.active().unwrap().revision;
                let commands = app.run_count;
                change(app);
                assert_eq!(app.run_count, commands, "{what} changes without an app command");
                assert_eq!(app.session.active().unwrap().revision, revision, "{what} leaves the document revision unchanged");
            }
            // The renderer publishes trimming process-wide. This panel uses its own preference.
            let trim = app.session.prefs.trim_inner_stroke_lobes;
            vectorcraft_render::effects::stroke::with_trim_inner_lobes(trim, || super::panel_body(app, ui, "properties"));
        });
        runs_in(&mut panel, 5);
        let mut missed = Vec::new();
        for (what, change) in changes {
            panel.advance(1.0);
            runs_in(&mut panel, 3);
            assert_eq!(runs_in(&mut panel, 3), 0, "idle frames replay the Properties panel before {what} changes");
            next.set(Some((what, change)));
            if runs_in(&mut panel, 3) == 0 {
                missed.push(what);
            }
        }
        assert!(missed.is_empty(), "changed without a command, these replay a stale Properties panel: {missed:?}");
        panel.advance(1.0);
        runs_in(&mut panel, 3);
        assert_eq!(runs_in(&mut panel, 5), 0, "the frames after replay it");
    }

    /// Hide Snap Options in the Properties Panel takes the Snap Options section out of the replayed panel and leaves its
    /// neighbors and the snapping itself as they were. Turned off, it brings the section back. Hide Snapping Controls in
    /// the Status Bar leaves the panel alone.
    #[test]
    fn hiding_snap_options_removes_only_that_section_from_properties() {
        let mut app = properties_app();
        app.run("select.none", json!({})).unwrap();
        let mut panel = Panel::showing(app, |app, ui| super::panel_body(app, ui, "properties"));
        panel.room(egui::vec2(400.0, 1400.0));
        runs_in(&mut panel, 12);
        let names = |panel: &Panel| panel.texts().into_iter().map(|(text, _)| text).collect::<Vec<_>>();
        let snaps = |panel: &Panel| {
            let app = panel.app();
            (app.ui.view.snap_to_point, app.ui.view.snap_to_grid)
        };
        let (shown, before) = (names(&panel), snaps(&panel));
        let section = ["Snap Options", "Snap to Point", "Snap to Grid"];
        for name in section {
            assert!(shown.iter().any(|text| text == name), "the panel shows {name} by default: {shown:?}");
        }
        let set = |panel: &mut Panel, key: &str, value: bool| {
            panel.app().run("prefs.set", json!({"key": key, "value": value})).unwrap();
            runs_in(panel, 3)
        };
        let measures = || crate::panels::properties::SECTION_MEASURES.with(Cell::get);
        set(&mut panel, "hideStatusBarSnapping", true);
        assert_eq!(names(&panel), shown, "the status bar's setting leaves the panel alone");

        assert_eq!(runs_in(&mut panel, 3), 0, "idle frames replay the panel");
        let measured = measures();
        assert!(set(&mut panel, "hidePropertiesSnapOptions", true) > 0, "the setting runs the replayed panel");
        assert!(measures() > measured, "the sections left are measured before they are placed");
        let rest: Vec<String> = shown.iter().filter(|text| !section.contains(&text.as_str())).cloned().collect();
        assert_eq!(names(&panel), rest, "only the Snap Options section leaves the panel");
        assert_eq!(snaps(&panel), before, "hiding the section changes no snapping");

        let measured = measures();
        set(&mut panel, "hidePropertiesSnapOptions", false);
        assert!(measures() > measured, "the section is measured before it comes back");
        assert_eq!(names(&panel), shown, "the section comes back");
    }

    /// A saved artboard preset added without a command, with the active artboard's size, names the artboard's size in
    /// the Artboard tool's Preset menu button in the frames after without input.
    #[test]
    fn a_saved_artboard_preset_added_without_a_command_shows_in_the_properties_panel() {
        let mut app = properties_app();
        app.select_tool("artboard");
        let save = std::rc::Rc::new(Cell::new(false));
        let before_draw = save.clone();
        let mut panel = Panel::showing(app, move |app, ui| {
            if before_draw.replace(false) {
                let preset =
                    vectorcraft_engine::cmd::newdoc::DocSettings { name: "Square Board".into(), width: 200.0, height: 200.0, ..Default::default() };
                app.session.prefs.new_doc_presets.push(preset);
            }
            super::panel_body(app, ui, "properties");
        });
        runs_in(&mut panel, 5);
        assert!(panel.shows("Custom"), "the artboard matches no preset");
        assert_eq!(runs_in(&mut panel, 1), 0, "idle frames replay Properties");
        save.set(true);
        runs_in(&mut panel, 3);
        assert!(panel.shows("Square Board"), "the Preset menu button names the saved preset");
    }

    /// A replayed Properties panel still asks for a repaint when the Recently Added font filter's list expires.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn replaying_properties_requests_a_repaint_by_the_recently_added_font_deadline() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, SystemTime};

        let mut app = properties_app();
        let fonts = vectorcraft_text::FontDb::global();
        let now = SystemTime::now();
        let until_deadline = Duration::from_secs(3600);
        app.ui.font_filters.sets.push("recently-added".into());
        app.canvas.recently_added = Some((fonts.generation(), now, Arc::from(vec!["Test Family".into()]), Some(now + until_deadline)));
        let mut panel = Panel::showing(app, |app, ui| super::panel_body(app, ui, "properties"));
        panel.advance(1.0);
        runs_in(&mut panel, 5);

        let requested = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&requested);
        panel.ctx().set_repaint_observer(move |request| {
            // The long delay distinguishes the font deadline from immediate and animation repaints.
            if request.viewport_id == egui::ViewportId::ROOT && (until_deadline / 2..=until_deadline).contains(&request.delay) {
                observed.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(runs_in(&mut panel, 1), 0, "the observed frame only replays Properties");
        assert!(requested.load(Ordering::Relaxed), "the replay requests a repaint by the font deadline");
    }

    /// Properties runs without input when the Recently Added font filter's list is due for a recheck.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn the_recently_added_deadline_passing_runs_properties() {
        use std::sync::Arc;
        use std::time::{Duration, SystemTime};

        let mut app = properties_app();
        let fonts = vectorcraft_text::FontDb::global();
        let now = SystemTime::now();
        app.ui.font_filters.sets.push("recently-added".into());
        app.canvas.recently_added = Some((fonts.generation(), now, Arc::from(vec!["Test Family".into()]), Some(now + Duration::from_secs(3600))));
        let pass_deadline = std::rc::Rc::new(Cell::new(false));
        let before_draw = pass_deadline.clone();
        let mut panel = Panel::showing(app, move |app, ui| {
            if before_draw.replace(false) {
                let (_, asked_at, _, recheck) = app.canvas.recently_added.as_mut().expect("the Recently Added list is cached");
                *recheck = Some(*asked_at - Duration::from_secs(1));
            }
            super::panel_body(app, ui, "properties");
        });
        runs_in(&mut panel, 5);
        assert_eq!(runs_in(&mut panel, 1), 0, "idle frames replay Properties");
        pass_deadline.set(true);
        assert!(runs_in(&mut panel, 1) > 0, "a passed Recently Added deadline runs Properties");
    }

    /// Adds type to `app`'s document and selects it, with the Type tool editing it and the caret at its end.
    fn edit_type(app: &mut VectorcraftApp) {
        let text = app.run("text.create", json!({"x": 100, "y": 140, "text": "HHHH", "size": 36})).unwrap();
        let text = text["id"].as_u64().expect("text.create answers the new type's id");
        app.run("select.set", json!({"ids": [text]})).unwrap();
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": text, "anchor": 4, "caret": 4}));
    }

    /// Panel `id` over a document with type in it selected, the Type tool editing the type with the caret at its end,
    /// after its first frames.
    fn typing_panel(id: &'static str) -> Panel {
        let mut panel = panel(id);
        edit_type(&mut panel.app());
        runs_in(&mut panel, 12);
        if id == "glyphs" {
            finish_requested_frames(&mut panel, id);
        }
        panel
    }

    /// Types `text` with the Type tool, as a key typed on the canvas does.
    fn type_into_canvas(panel: &mut Panel, text: &str) {
        let mut app = panel.app();
        let view = app.view_info();
        app.session.tool_text(text, view).unwrap();
    }

    /// The texts of the body shown in the last frame, in the order they are drawn.
    fn shown(panel: &Panel) -> Vec<String> {
        panel.texts().into_iter().map(|(text, _)| text).collect()
    }

    /// The texts a frame that runs the body directly, outside its `MemoView`, shows.
    fn shown_by_a_direct_run(panel: &mut Panel) -> Vec<String> {
        DIRECT.with(|d| d.set(true));
        panel.frame();
        DIRECT.with(|d| d.set(false));
        shown(panel)
    }

    /// Each typed character runs the Properties and Transform panels once, in the frame that shows it, and the frame
    /// after replays them: typing changes the type once per key, where a drag moves it in every frame.
    #[test]
    fn a_typed_character_runs_the_geometry_panels_once() {
        for id in ["properties", "transform"] {
            let mut panel = typing_panel(id);
            let (mut on_keys, mut after_keys) = (0, 0);
            for _ in 0..20 {
                type_into_canvas(&mut panel, "x");
                on_keys += runs_in(&mut panel, 1);
                after_keys += runs_in(&mut panel, 1);
            }
            assert_eq!((on_keys, after_keys), (20, 0), "20 characters run {id} in the frames that show them only");
        }
    }

    /// The components that ran in the last pass of the frame that shows the last of three typed characters, measuring
    /// runs included, with panel `id`'s body shown in its `MemoView` or, with `direct`, directly.
    fn typed_component_runs(id: &'static str, direct: bool) -> u32 {
        let mut panel = typing_panel(id);
        DIRECT.with(|d| d.set(direct));
        for _ in 0..3 {
            runs_in(&mut panel, 1);
            type_into_canvas(&mut panel, "x");
            runs_in(&mut panel, 1);
        }
        let runs = craft::ui::runtime::measure::last_pass_runs(panel.ctx()).iter().map(|(_, n)| n).sum();
        DIRECT.with(|d| d.set(false));
        runs
    }

    /// The frame that shows a typed character runs no more components with the body kept for the frame after it than
    /// with the body shown directly.
    #[test]
    fn a_typed_character_measures_the_geometry_panels_as_direct_ones() {
        for id in ["properties", "transform"] {
            let (memoized, direct) = (typed_component_runs(id, false), typed_component_runs(id, true));
            assert!(direct > 0, "a typed character runs the {id} panel's components");
            assert!(memoized <= direct, "a typed character runs {memoized} components of the {id} panel in its view, {direct} directly");
        }
    }

    /// The version of the column holding the Properties panel changes with each typed character and holds in the frame
    /// after it, so the dock replays the column there.
    #[test]
    fn the_properties_column_keeps_its_version_between_characters() {
        let mut app = properties_app();
        edit_type(&mut app);
        let versions = std::rc::Rc::new(RefCell::new(Vec::new()));
        let seen = versions.clone();
        let mut panel = Panel::showing(app, move |app, ui| {
            let version = super::body_version(app, ui.ctx(), "properties");
            seen.borrow_mut().push(version);
            super::panel_body(app, ui, "properties");
        });
        runs_in(&mut panel, 12);
        versions.borrow_mut().clear();
        for _ in 0..5 {
            type_into_canvas(&mut panel, "x");
            runs_in(&mut panel, 2);
        }
        let mut versions = std::mem::take(&mut *versions.borrow_mut());
        assert_eq!(versions.len(), 10);
        versions.dedup();
        assert_eq!(versions.len(), 5, "one version for each character");
    }

    /// After each typed character, when the typing stops and when it ends, the Properties and Transform panels show what
    /// their bodies run directly show: the width of the type grows with its text.
    #[test]
    fn the_geometry_panels_show_the_typed_text_between_characters() {
        for id in ["properties", "transform"] {
            let mut panel = typing_panel(id);
            let same_as_direct = |panel: &mut Panel, when: &str| {
                let values = |panel: &Panel| {
                    let mut values = panel.values();
                    values.sort();
                    values
                };
                let (texts, replayed) = (panel.texts(), values(panel));
                shown_by_a_direct_run(panel);
                assert_eq!(texts, panel.texts(), "the {id} texts and their places {when}");
                assert_eq!(replayed, values(panel), "the {id} values {when}");
                runs_in(panel, 2);
            };
            for (k, text) in ["W", "i", "\n", "W", "wide words"].into_iter().enumerate() {
                let width = panel.value("Width");
                type_into_canvas(&mut panel, text);
                runs_in(&mut panel, 1);
                if k == 0 {
                    assert_ne!(panel.value("Width"), width, "the frame that shows a character shows the {id} width with it");
                }
                same_as_direct(&mut panel, &format!("after {text:?}"));
                type_into_canvas(&mut panel, text);
                runs_in(&mut panel, 2);
                same_as_direct(&mut panel, &format!("a frame after {text:?}"));
            }
            panel.app().session.commit_interaction().unwrap();
            runs_in(&mut panel, 1);
            same_as_direct(&mut panel, "after the typing ended");
        }
    }

    /// The memoized panels that follow no reading of a drag of the active tool ([`super::DragShows`]).
    fn panels_without_drag_readings() -> impl Iterator<Item = &'static str> {
        super::MEMOIZED.into_iter().filter(|id| super::DragShows::of(id).is_none())
    }

    /// While the Type tool's typing is open, a memoized panel without a [`super::DragShows`] (Document Info, Glyphs,
    /// Separations Preview and the others) runs once for each typed character and replays in the frames between
    /// characters, where it ran in every frame before. After each character it shows what a body run directly shows.
    #[test]
    fn typing_replays_the_panels_without_drag_readings_between_characters() {
        for id in panels_without_drag_readings() {
            let mut panel = typing_panel(id);
            let (mut on_keys, mut between_keys) = (0, 0);
            for _ in 0..10 {
                type_into_canvas(&mut panel, "x");
                on_keys += runs_in(&mut panel, 1);
                if id == "glyphs" {
                    // The Glyphs grid draws its glyph pictures in batches, in frames it asks for.
                    finish_requested_frames(&mut panel, id);
                }
                between_keys += runs_in(&mut panel, 3);
                assert_eq!(shown(&panel), shown_by_a_direct_run(&mut panel), "the {id} body shows the typed text's document");
                runs_in(&mut panel, 1);
            }
            assert_eq!(panel.app().session.active().and_then(|d| d.interaction.as_ref()).map(|it| it.label.clone()).as_deref(), Some("Typing"));
            eprintln!("perf panel={id} typed=10 runs_on_keys={on_keys} runs_between_keys={between_keys}");
            assert_eq!(on_keys, 10, "each typed character runs {id}");
            assert_eq!(between_keys, 0, "frames between typed characters replay {id}");
        }
    }

    /// Text typed into selected type runs the panels without a [`super::DragShows`] (the CSS Properties panel shows the
    /// type's new width, the Glyphs panel the glyph at the caret), and so does the typing's end: each then shows what a
    /// body run directly shows, and the frames after replay it.
    #[test]
    fn the_typing_and_its_end_run_the_panels_without_drag_readings() {
        for id in panels_without_drag_readings() {
            let mut panel = typing_panel(id);
            let before = shown(&panel);
            type_into_canvas(&mut panel, "Wide text");
            assert!(runs_in(&mut panel, 1) > 0, "the typed text runs {id}");
            if matches!(id, "cssProperties" | "glyphs") {
                assert_ne!(shown(&panel), before, "{id} shows the typed text: the type's CSS width, the glyph at the caret");
            }
            assert_eq!(shown(&panel), shown_by_a_direct_run(&mut panel), "the {id} body shows the typed text");
            runs_in(&mut panel, 4);
            panel.app().session.commit_interaction().unwrap();
            assert!(!panel.app().session.in_interaction(), "the typing ended");
            assert!(runs_in(&mut panel, 1) > 0, "the typing's end runs {id}");
            assert_eq!(shown(&panel), shown_by_a_direct_run(&mut panel), "the {id} body shows the document after the typing");
            runs_in(&mut panel, 4);
            assert_eq!(runs_in(&mut panel, 4), 0, "the frames after the typing replay {id}");
        }
    }
}
