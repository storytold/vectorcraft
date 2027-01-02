//! The Properties panel's Transform, Align, Pathfinder and Quick Actions sections for a selection, each in a `MemoView`
//! of its own. The Appearance section is in [`super::appearance_section`] and the type sections are in
//! [`super::type_sections`].

use craft::ui::contract::{MemoKey, MemoProps, ShowContainer as _};
use craft::ui::layout_components::Row;
use egui::Ui;

use super::document_sections::memoized_with_layout;
use crate::VectorcraftApp;
use crate::dock::inputs;
use crate::panels;

/// Whether a section runs in every pass: while a popover it opens is open, or an edit is in progress that can change what
/// it shows and that its other inputs do not follow. Its key then changes in every pass, so the containers in it measure
/// as they do shown directly.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Live(pub(super) bool);

impl MemoProps for Live {
    fn key(&self, key: &mut MemoKey) {
        if self.0 {
            key.changes_every_pass();
        } else {
            key.feed_hash(&0u8);
        }
    }
}

/// Whether a panel's field, a dialog or a menu previews an edit, or the active tool computes one
/// ([`vectorcraft_engine::Session::tool_waiting`]). The active tool's own gesture (a drag on the canvas, the Type tool's
/// typing) is not such a preview, and neither is the font of the font menu's row under the pointer or the keys
/// ([`crate::font_menu::owns_preview`]): the sections key on the values and the revision they change.
pub(super) fn previewing(app: &VectorcraftApp) -> bool {
    let session = &app.session;
    !app.edit_previews.is_empty()
        || !app.edit_scopes.is_empty()
        || session.tool_waiting()
        || (session.in_interaction() && !session.interaction_joined_by_tool() && !crate::font_menu::owns_preview(app))
}

/// The version the containers in a section measure under while the active tool's gesture is in progress: one for the
/// gesture and the selection it edits. The gesture changes the values a section shows and keeps its rows, so the
/// containers start from what they measured for the last key press or move. `None` outside a gesture, where each section
/// measures under its own key.
pub(super) fn gesture_layout(app: &VectorcraftApp, ctx: &egui::Context) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let st = app.session.active()?;
    let it = st.interaction.as_ref().filter(|_| app.session.interaction_joined_by_tool() && !previewing(app))?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (st.uid, it.id, inputs::selection(app, ctx)).hash(&mut h);
    Some(h.finish())
}

/// What a section shows: the app, read through `inputs`.
#[derive(MemoProps)]
pub(super) struct SectionProps<'a, I> {
    #[memo_props(covered_by = "inputs", reason = "each section reads the app only where its inputs follow it")]
    pub(super) app: &'a mut VectorcraftApp,
    pub(super) inputs: I,
}

/// What can change the Transform section and the Corner rows from outside them.
#[derive(MemoProps)]
struct TransformInputs {
    /// The document and its revision, which a move, a typed character and an edit change: the fields show the bounds, the
    /// angle and the live shape of the selection, and Rotate drops a value typed into it when the revision changes.
    document: Option<(u64, u64, u64)>,
    /// The selected artwork, anchors and segments.
    selection: Option<u64>,
    /// The active tool: the Corner rows show with the Direct Selection tool.
    tool: &'static str,
    /// A generation of what the fields read besides the document: the Transform panel's settings, the rulers and units.
    shown: u64,
    /// The fonts and hyphenation exceptions ([`vectorcraft_text::layout_inputs`]), which the bounds of type come from.
    fonts: u64,
    /// Whether the section runs in every pass ([`Live`]).
    live: Live,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
}

impl TransformInputs {
    fn of(app: &VectorcraftApp, ctx: &egui::Context) -> Self {
        let shown = (
            inputs::transform(app),
            crate::canvas::general_lengths(app),
            vectorcraft_render::effects::stroke::trim_key(),
            (app.session.prefs.single_corner_radius, app.ui.constrain_pie_angle),
        );
        let pending = app.ui.properties_panel.more_options_open
            || app.ui.properties_panel.focus_selection.is_some()
            || panels::transform::memo_pending(app, ctx)
            || app.session.active().is_some_and(|st| st.undo_group.is_some());
        TransformInputs {
            document: app.session.active().map(|st| (st.uid, st.reverts, st.revision)),
            selection: inputs::selection(app, ctx),
            tool: app.session.tool_id(),
            shown: inputs::generation(ctx, "properties-transform", shown),
            fonts: vectorcraft_text::layout_inputs(),
            live: Live(pending || previewing(app)),
            lang: crate::i18n::current(),
        }
    }
}

/// The Transform section and the Corner rows of Direct-Selected corners.
pub(super) fn transform(app: &mut VectorcraftApp, ui: &mut Ui) {
    let inputs = TransformInputs::of(app, ui.ctx());
    let layout = gesture_layout(app, ui.ctx());
    memoized_with_layout("properties-transform", SectionProps { app, inputs }, layout, transform_body, ui);
}

fn transform_body(p: &mut SectionProps<'_, TransformInputs>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run(tests::Section::Transform);
    super::transform_section(p.app, ui);
    super::transform_section::corner_rows(p.app, ui);
}

/// The Align section reads only command states, which its view follows, besides the interface language of its labels. The
/// menu of More Align options also reads whether the Align panel shows, only while the menu is open: the click that opens
/// it runs the section.
#[derive(MemoProps)]
struct Language {
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
}

/// The Align section.
pub(super) fn align(app: &mut VectorcraftApp, ui: &mut Ui) {
    let inputs = Language { lang: crate::i18n::current() };
    memoized_with_layout("properties-align", SectionProps { app, inputs }, None, align_body, ui);
}

fn align_body(p: &mut SectionProps<'_, Language>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run(tests::Section::Align);
    super::section(tl!("Align")).show(ui, |ui, _| {
        Row::new().wrap(true).show(ui, |ui, _| {
            panels::align::align_buttons(p.app, ui);
            panels::align::more_options(p.app, ui);
        });
    });
}

/// What can change the Pathfinder section from outside it, besides command states.
#[derive(MemoProps)]
struct PathfinderInputs {
    /// The count that the Shape Mode buttons are on by ([`panels::pathfinder::button_operands`]).
    operands: usize,
    /// A generation of the modes of the selected compound-shape members.
    modes: u64,
    /// A generation of the Shape Mode shortcut inputs.
    shortcuts: u64,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
}

/// The Pathfinder section.
pub(super) fn pathfinder(app: &mut VectorcraftApp, ui: &mut Ui) {
    let modes = vectorcraft_engine::cmd::selected_member_modes(&app.session);
    let inputs = PathfinderInputs {
        operands: panels::pathfinder::button_operands(app, ui),
        modes: inputs::generation(ui.ctx(), "properties-pathfinder", modes),
        shortcuts: inputs::generation(ui.ctx(), "properties-shape-mode-shortcuts", panels::pathfinder::shortcut_inputs(app, ui.ctx())),
        lang: crate::i18n::current(),
    };
    memoized_with_layout("properties-pathfinder", SectionProps { app, inputs }, None, pathfinder_body, ui);
}

fn pathfinder_body(p: &mut SectionProps<'_, PathfinderInputs>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run(tests::Section::Pathfinder);
    super::pathfinder_section(p.app, ui);
}

/// What can change the Quick Actions section from outside it, besides the states of the commands its buttons run.
#[derive(MemoProps)]
struct QuickActionsInputs {
    /// Whether the Image Trace button shows.
    is_image: bool,
    /// A generation of the buttons listed, the trace presets and the Global Edit row.
    shown: u64,
    /// Whether the section runs in every pass: while the Global Edit Options popover is open ([`Live`]).
    live: Live,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
}

impl QuickActionsInputs {
    fn of(app: &mut VectorcraftApp, ctx: &egui::Context, is_image: bool) -> Self {
        let actions = super::shown_quick_actions(app);
        let images = crate::place::SeveralImages::selected(app).map(|images| (images.shown(app), images));
        let global_edit = (crate::menus::enabled(app, "select.globalEdit"), app.session.active().is_some_and(|st| st.global_edit.is_some()));
        let unite_tip = super::quick_actions::unite_tip(app, ctx, &actions);
        let shown = (
            actions,
            unite_tip,
            images,
            global_edit,
            app.session.trace_presets_revision(),
            app.ui_direction().is_rtl(),
            crate::icons::ToolIcons::of(&app.session.prefs),
        );
        QuickActionsInputs {
            is_image,
            shown: inputs::generation(ctx, "properties-quick-actions", shown),
            live: Live(app.ui.properties_panel.global_edit_open),
            lang: crate::i18n::current(),
        }
    }
}

/// The Quick Actions section. `is_image`: one raster image is selected, which offers Image Trace.
pub(super) fn quick_actions(app: &mut VectorcraftApp, ui: &mut Ui, is_image: bool) {
    let inputs = QuickActionsInputs::of(app, ui.ctx(), is_image);
    memoized_with_layout("properties-selection-quick-actions", SectionProps { app, inputs }, None, quick_actions_body, ui);
}

fn quick_actions_body(p: &mut SectionProps<'_, QuickActionsInputs>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run(tests::Section::QuickActions);
    let is_image = p.inputs.is_image;
    let app = &mut *p.app;
    super::section(tl!("Quick Actions")).show(ui, |ui, _| {
        if is_image {
            panels::image_trace::trace_button(app, ui);
        }
        super::quick_action_buttons(app, ui);
        super::appearance_section::global_edit_row(app, ui);
    });
}

#[cfg(test)]
pub(super) mod tests;
