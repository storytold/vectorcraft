//! Panel bodies: what the dock area ([`crate::panel_docking`]) draws inside a docked, floating or
//! flyout panel.

use craft::ui::contract::{MemoProps, MemoView, Props as _, Scroll, ShowContainer as _};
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

/// Panel `id`'s contents in the room its group gives it; content taller than the group scrolls in
/// the group's body.
pub(crate) fn panel_body(app: &mut VectorcraftApp, ui: &mut Ui, id: &str) {
    match DockTab::from_id(id) {
        Some(DockTab::Properties) => panels::properties::show(app, ui),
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

/// An icon panel's body.
fn icon_panel_body(p: &mut BodyProps<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run();
    panels::show_icon_panel(p.app, ui, p.id);
}

/// Shows panel `id`'s `body`: in a `MemoView` keyed on [`BodyInputs`] for a panel in [`MEMOIZED`], directly for any
/// other. What the body picks it carries out on the app in the run that picks it: a view runs in every pass the pointer
/// or the focus engages it.
fn memoized(app: &mut VectorcraftApp, ui: &mut Ui, id: &str, body: fn(&mut BodyProps<'_>, &mut Ui)) {
    #[cfg(test)]
    let memoized = MEMOIZED.contains(&id) && !tests::shown_directly();
    #[cfg(not(test))]
    let memoized = MEMOIZED.contains(&id);
    let inputs = memoized.then(|| BodyInputs::of(app, ui.ctx(), id));
    let mut props = BodyProps { app, id, inputs };
    if !memoized {
        body(&mut props, ui);
        return;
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
    /// The active document's uid and revision; for a panel in [`STYLE_PANELS`] while the active tool drags on the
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
    /// While a gesture previews its edit (a scrubbed field, a drag on the canvas) or a tool computes its edit, the
    /// pass: a preview can change what new art takes without a command, so the bodies run in every pass until it ends.
    /// For a panel in [`STYLE_PANELS`] while the active tool drags on the canvas, the generation of [`GestureStyle`]
    /// instead (`true` with it).
    live: Option<(bool, u64)>,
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
        let tool_drag = in_interaction && !waiting && STYLE_PANELS.contains(&id) && app.session.interaction_joined_by_tool();
        let live = match (in_interaction, waiting) {
            _ if tool_drag => Some((true, GestureStyle::generation(app, ctx))),
            (false, false) => None,
            _ => Some((false, ctx.cumulative_pass_nr())),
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

/// What a drag of the active tool can change that the panels in [`STYLE_PANELS`] show: the active document, its
/// selection, the appearance, opacity, blend mode and type of each selected object and of the objects inside it, and
/// the paint new art takes. Kept in the context's memory with the pass it was read in and a generation that moves each
/// time a pass finds it changed. The memory holds the pass's reading behind an `Arc`, so each panel after the first in
/// a pass copies only the pass and the generation.
#[derive(Clone, Default)]
struct GestureStyle {
    pass: u64,
    generation: u64,
    seen: Option<std::sync::Arc<StyleSeen>>,
}

/// One pass's [`GestureStyle`].
#[derive(Clone, PartialEq)]
struct StyleSeen {
    document: u64,
    selection: vectorcraft_doc::Selection,
    objects: Vec<Option<ObjectStyle>>,
    target: Option<ObjectStyle>,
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
    /// The generation of the active document's [`GestureStyle`] in this pass, read once per pass.
    fn generation(app: &VectorcraftApp, ctx: &egui::Context) -> u64 {
        let id = egui::Id::unique("dock-gesture-style");
        let pass = ctx.cumulative_pass_nr();
        let mut kept = ctx.data_mut(|d| d.get_temp::<GestureStyle>(id)).unwrap_or_default();
        if kept.seen.is_some() && kept.pass == pass {
            return kept.generation;
        }
        let seen = Self::read(app);
        if kept.seen.as_deref() != seen.as_ref() || seen.is_none() {
            kept.generation += 1;
        }
        kept.pass = pass;
        kept.seen = seen.map(std::sync::Arc::new);
        let generation = kept.generation;
        ctx.data_mut(|d| d.insert_temp(id, kept));
        generation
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
        Some(StyleSeen { document: st.uid, selection: st.selection.clone(), objects, target, paint: app.session.paint.clone() })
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
    /// coefficients, so it still compares different.
    fn unplaced(t: &vectorcraft_doc::TextObject) -> vectorcraft_doc::TextObject {
        let [a, b, c, d, ..] = t.xf.as_coeffs();
        vectorcraft_doc::TextObject {
            xf: craft_geom::Affine::new([a, b, c, d, 0.0, 0.0]),
            wrap: Vec::new(),
            cached_bounds: None,
            cached_baselines: Vec::new(),
            cached_ink: None,
            ..t.clone()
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

    fn preview_pointer(panel: &mut Panel, kind: vectorcraft_tools::PointerKind, x: f64, y: f64) {
        let mut app = panel.app();
        let view = app.view_info();
        app.session.pointer(&vectorcraft_tools::PointerEvent::new(kind, x, y), view).unwrap();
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
        preview_pointer(&mut panel, PointerKind::Down, 25.0, 30.0);
        preview_pointer(&mut panel, PointerKind::Drag, 45.0, 35.0);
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
        preview_pointer(&mut panel, PointerKind::Up, 45.0, 35.0);
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "the committed panel settles");
    }

    #[test]
    fn a_corner_drag_refreshes_the_live_shape_label_in_both_directions() {
        use vectorcraft_tools::PointerKind;

        let mut panel = panel("appearance");
        panel.app().select_tool("directSelection");
        runs_in(&mut panel, 10);
        preview_pointer(&mut panel, PointerKind::Down, 50.0, 51.0);
        preview_pointer(&mut panel, PointerKind::Drag, 45.0, 46.0);
        assert!(panel.app().session.interaction_joined_by_tool());
        runs_in(&mut panel, 1);
        assert!(panel.texts().iter().any(|(text, _)| text == "Rounded Rectangle"));
        preview_pointer(&mut panel, PointerKind::Drag, 65.0, 66.0);
        assert_eq!(crate::panels::appearance::object_label(&panel.app()), "Rectangle");
        assert!(runs_in(&mut panel, 1) > 0, "a sharp preview refreshes the label");
        assert!(panel.texts().iter().any(|(text, _)| text == "Rectangle"));
        preview_pointer(&mut panel, PointerKind::Drag, 40.0, 41.0);
        assert_eq!(crate::panels::appearance::object_label(&panel.app()), "Rounded Rectangle");
        assert!(runs_in(&mut panel, 1) > 0, "a rounded preview refreshes the label");
        assert!(panel.texts().iter().any(|(text, _)| text == "Rounded Rectangle"));
        preview_pointer(&mut panel, PointerKind::Drag, 35.0, 36.0);
        assert_eq!(runs_in(&mut panel, 1), 0, "a radius change that keeps the kind replays");
        preview_pointer(&mut panel, PointerKind::Up, 35.0, 36.0);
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
}
