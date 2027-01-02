//! The Properties panel's Appearance section (Fill, Stroke, Variable Width Profile, Opacity and
//! the effect controls) and Global Edit, whose options the Control bar shows too.

use craft::behavior::IconId;
use craft::keymap::CommandRef;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Gap, LabelScheme, MemoProps, MemoView, Props as _, Show as _, ShowContainer as _, Sizing, Trigger, clicked};
use craft::ui::display::{Elide, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::Menu;
use craft::ui::popover::Popover;
use craft::ui::style::TypeRole;
use craft::ui::text::{NumberField, TextField};
use egui::{Response, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, Unit, WidthProfile};
use vectorcraft_engine::cmd::globaledit;

use super::document_sections::memoized_with_layout;
use super::selection_sections::{Live, SectionProps, gesture_layout, previewing};
use crate::VectorcraftApp;
use crate::edits::apply_scoped_number;
use crate::panels::{self, appearance, first_selected, stroke};

/// The Appearance section for the selected objects: their Fill and Stroke, the stroke's width
/// profile, Opacity and the effect controls.
///
/// It shows in a `MemoView` keyed on [`AppearanceInputs`], so a frame that changes nothing it shows replays it.
pub(super) fn appearance_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(n) = first_selected(app) else { return };
    let inputs = AppearanceInputs::of(app, ui.ctx(), &n);
    let layout = gesture_layout(app, ui.ctx());
    memoized_with_layout("properties-appearance", SectionProps { app, inputs }, layout, appearance_body, ui);
}

/// The Appearance section's header and rows.
fn appearance_body(p: &mut SectionProps<'_, AppearanceInputs>, ui: &mut Ui) {
    #[cfg(test)]
    super::selection_sections::tests::count_run(super::selection_sections::tests::Section::Appearance);
    let app = &mut *p.app;
    let Some(n) = first_selected(app) else { return };
    super::section(tl!("Appearance")).show(ui, |ui, _| {
        fill_stroke_rows(app, ui);
        width_profile_row(app, ui);
        opacity_row(app, ui);
        effects_row(app, ui, &n);
    });
}

/// What can change the Appearance section from outside it.
#[derive(MemoProps)]
struct AppearanceInputs {
    /// What the Fill and Stroke rows follow, with the interface language and whether the section runs in every pass.
    rows: RowInputs,
    /// A generation of what the Profile, Opacity and effect rows show and edit.
    shown: u64,
    /// The plug-ins' revision: the fx button's menu lists their effects.
    plugins: u64,
}

impl AppearanceInputs {
    /// The inputs of the section now, with `n` the first selected object.
    fn of(app: &mut VectorcraftApp, ctx: &egui::Context, n: &Node) -> Self {
        let effects: Vec<(Option<usize>, usize, String)> = shown_effects(app, n).into_iter().map(|(item, k, id)| (item, k, id.to_owned())).collect();
        // Only a single effect is named. Its name follows the interface language and the plug-ins.
        let named = match effects.as_slice() {
            [(_, _, id)] => Some(appearance::shown_effect_label(id)),
            _ => None,
        };
        let shown = (
            (n.id, shared_opacity(app), panels::selection_target(app)),
            (effects, named, effects_editable(app)),
            profile_shows(app).then(|| stroke::profile_select_inputs(app, ctx)),
        );
        AppearanceInputs {
            rows: RowInputs::of(app, ctx),
            shown: crate::dock::inputs::generation(ctx, "properties-appearance", shown),
            plugins: vectorcraft_plugins::registry::revision(),
        }
    }
}

/// The command button that shows `panel` in the dock, for the More Options icons.
fn panel_button<'a>(icon: &'static str, panel: &str, label: &'static str) -> IconButton<'a> {
    IconButton::command(IconId::new(icon), CommandRef::with_params("window.panel.activate", json!({ "panel": panel }))).label(label)
}

/// The opacity of the selected objects in percent, compared and shown in hundredths of a percent as in the Transparency
/// panel. `None` while they differ. Cached per document revision in `PropertiesUi::shared_opacity`.
fn shared_opacity(app: &mut VectorcraftApp) -> Option<f64> {
    let st = app.session.active()?;
    let key = (st.uid, st.revision);
    if let Some((k, shared)) = app.ui.properties_panel.shared_opacity
        && k == key
    {
        return shared;
    }
    let mut each = st.selection.objects.iter().filter_map(|id| st.doc.node(*id)).map(|n| (f64::from(n.opacity) * 10_000.0).round() as i64);
    let shared = each.next().filter(|first| each.all(|other| other == *first)).map(|first| first as f64 / 100.0);
    app.ui.properties_panel.shared_opacity = Some((key, shared));
    shared
}

/// The Opacity field, blank while the selected objects differ, and the icon that shows the Transparency panel.
fn opacity_row(app: &mut VectorcraftApp, ui: &mut Ui) {
    Row::new().labels(LabelScheme::Inspector).show(ui, |ui, _| {
        let shown = shared_opacity(app);
        let target = panels::selection_target(app);
        let out = Field::new(tl!("Opacity"))
            .sizing(Sizing::Content)
            .show(ui, |ui, _| {
                NumberField::new(tl!("Opacity"), Bind::given(shown)).range(0.0..=100.0).unit("%").fixed_decimals(0).edit_target(&target).show(ui)
            })
            .inner;
        if let Some(out) = out {
            apply_scoped_number(app, &out.edit.events, |app, opacity| {
                app.run("object.setProps", json!({ "opacity": opacity })).ok();
            });
        }
        panel_button("ellipsis", "transparency", tl!("Transparency")).show(ui);
    });
}

/// Whether the effect row adds and removes effects: not for a part of a symbol instance.
fn effects_editable(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| st.selection.symbol_part.is_none())
}

/// The effects of `n` while it is the one selected object: the fill's and stroke's (with the Appearance row that holds
/// each) as well as its own. None for several objects.
fn shown_effects<'n>(app: &VectorcraftApp, n: &'n Node) -> Vec<(Option<usize>, usize, &'n str)> {
    if panels::selection_len(app) != 1 {
        return vec![];
    }
    let own = n.appearance.effects.iter().enumerate().map(|(k, e)| (None, k, e.id.as_str()));
    let items =
        n.appearance.items.iter().enumerate().flat_map(|(i, it)| it.effects().iter().enumerate().map(move |(k, e)| (Some(i), k, e.id.as_str())));
    own.chain(items).collect()
}

/// The fx button that opens the effect menu, as the Appearance panel's does, the Delete icon and
/// the icon that shows the Appearance panel.
fn effects_row(app: &mut VectorcraftApp, ui: &mut Ui, n: &Node) {
    let editable = effects_editable(app);
    let effects = shown_effects(app, n);
    Row::new().show(ui, |ui, _| {
        let fx = Button::new("fx").tooltip(tl!("Add New Effect")).enabled(editable).show(ui);
        if editable {
            Menu::new(tl!("Add New Effect")).opened_by(&fx.response, Trigger::Click).show(ui, |ui, _| appearance::fx_menu(app, ui));
        }
        effect_delete(app, ui, n.id, &effects, editable);
        panel_button("ellipsis", "appearance", tl!("Appearance panel")).show(ui);
    });
}

/// The Delete icon beside the fx button, as the Properties panel overview has it
/// (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/properties-panel-overview.html>):
/// with one effect applied, its name and an icon that removes it (`effect.remove`); with several,
/// the icon shows the Appearance panel to remove them there. Nothing without effects.
fn effect_delete(app: &mut VectorcraftApp, ui: &mut Ui, id: NodeId, effects: &[(Option<usize>, usize, &str)], editable: bool) {
    match effects {
        [] => {}
        [(item, k, effect)] => {
            Text::new(appearance::shown_effect_label(effect)).elide(Elide::End).show(ui);
            if IconButton::new(IconId::new("trash-2")).label(tl!("Remove Effect")).enabled(editable).show(ui).clicked() {
                app.run("effect.remove", json!({"ids": [id.0], "item": item, "index": k})).ok();
            }
        }
        _ => {
            panel_button("trash-2", "appearance", tl!("Remove Effect")).show(ui);
        }
    }
}

/// Whether a stroke that `stroke.set` edits has a width profile
/// ([`vectorcraft_engine::Session::edited_strokes_profiled`]), cached per document revision and
/// active Appearance row in `PropertiesUi::edited_profiled`. False while the Type tool edits text or
/// a tool paints the stroke ([`vectorcraft_engine::Session::tool_paints`]), when the list edits the stroke the panel shows.
fn edited_strokes_profiled(app: &mut VectorcraftApp) -> bool {
    if panels::character::text_editing(app).is_some() || app.session.tool_paints(true) {
        return false;
    }
    let Some(st) = app.session.active() else { return false };
    let key = (st.uid, st.revision, app.session.appearance_item());
    if let Some((k, v)) = app.ui.properties_panel.edited_profiled
        && k == key
    {
        return v;
    }
    let v = app.session.edited_strokes_profiled();
    app.ui.properties_panel.edited_profiled = Some((key, v));
    v
}

/// The stroke's Variable Width Profile (the Control bar's list), shown while the Width tool is in
/// use or the stroke has a variable width, as the Properties panel overview places it
/// (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/properties-panel-overview.html>).
/// The row also shows when the shown stroke is uniform and another stroke the list edits has a
/// variable width ([`edited_strokes_profiled`]), so that Uniform can remove it.
fn width_profile_row(app: &mut VectorcraftApp, ui: &mut Ui) {
    if profile_shows(app) {
        Field::new(tl!("Profile")).show(ui, |ui, _| stroke::profile_select(app, ui));
    }
}

/// Whether [`width_profile_row`] shows.
fn profile_shows(app: &mut VectorcraftApp) -> bool {
    let stroke = panels::current_stroke(app);
    let profile = stroke.as_ref().and_then(|s| s.profile.as_ref());
    app.session.tool_id() == "width" || WidthProfile::id_of(profile) != "uniform" || edited_strokes_profiled(app)
}

/// The Fill and Stroke rows, with the Control bar's widgets: the chips (a click opens the
/// swatches, Shift-click the mixer), the Stroke link that opens the Stroke panel as a popover
/// and the weight field with its presets. With nothing selected they set up the next object.
///
/// They show in a `MemoView` keyed on [`RowInputs`], so a frame that changes nothing they show replays them.
pub(super) fn fill_stroke_rows(app: &mut VectorcraftApp, ui: &mut Ui) {
    let inputs = RowInputs::of(app, ui.ctx());
    let layout = gesture_layout(app, ui.ctx());
    let props = RowProps { app, inputs };
    #[cfg(test)]
    if super::document_sections::tests::shown_directly() {
        let mut props = props;
        let open = rows(&mut props, ui);
        props.app.ui.properties_panel.stroke_popover_open = open;
        return;
    }
    let view = MemoView::new("properties-fill-stroke", props, rows).shown_out_of_view();
    let open = match layout {
        Some(layout) => view.layout_version(layout).show(ui),
        None => view.show(ui),
    };
    let open = open.unwrap_or(false);
    app.ui.properties_panel.stroke_popover_open = open;
}

/// What the Fill and Stroke rows show: the app, read through [`RowInputs`].
#[derive(MemoProps)]
struct RowProps<'a> {
    #[memo_props(covered_by = "inputs", reason = "the rows read the app only where RowInputs follows it")]
    app: &'a mut VectorcraftApp,
    inputs: RowInputs,
}

/// What can change the Fill and Stroke rows from outside them.
#[derive(MemoProps)]
struct RowInputs {
    /// The fill and the stroke the chips show ([`panels::current_paints`]), as digests of their values.
    paints: (u64, u64),
    /// The active color conversions used by the chips.
    color: u64,
    /// Whether the selected objects' fills, and their strokes, differ ([`panels::mixed_paints`]).
    mixed: (bool, bool),
    /// The weight the field shows ([`stroke::shown_weight`]): `None` where the edited strokes differ.
    weight: Option<f64>,
    /// The weight field's edit target ([`stroke::edit_target`]) as [`stroke::target_key`] hashes it: the document, its
    /// revision, the selection, the active Appearance row, the characters the Type tool edits and the paint new art
    /// takes.
    target: u64,
    /// The index of the unit strokes show in (Preferences › Units › Stroke) in [`Unit::ALL`].
    unit: usize,
    /// Numbers without units are points (Preferences › Units).
    bare_points: bool,
    /// Whether the rows run in every pass ([`Live`]).
    live: Live,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
}

impl RowInputs {
    /// The inputs of the rows now.
    fn of(app: &VectorcraftApp, ctx: &egui::Context) -> Self {
        let (fill, stroke_paint) = panels::current_paints(app);
        let mixed = panels::mixed_paints(app, ctx);
        let weight = stroke::shown_weight(app, panels::current_stroke(app).as_ref(), &panels::stroke_mixed(app, ctx));
        let unit = app.session.stroke_unit();
        // A chip's popover (Swatches, Color Mixer, Gradient) and the Stroke popover show whole panels, which read far more
        // of the app than the rows do. A field's, a dialog's or a menu's preview can change what the rows show without
        // anything the key follows. The active tool's gesture changes it only where the paints or the weight change.
        let popover = app.ui.paint_popover.is_some() || app.ui.properties_panel.stroke_popover_open;
        RowInputs {
            paints: (stroke::paint_digest(&fill), stroke::paint_digest(&stroke_paint)),
            color: panels::color_key(),
            mixed,
            weight,
            target: stroke::target_key(&stroke::edit_target(app, ctx)),
            unit: Unit::ALL.iter().position(|u| *u == unit).unwrap_or(usize::MAX),
            bare_points: app.session.prefs.numbers_without_units_are_points,
            live: Live(popover || previewing(app)),
            lang: crate::i18n::current(),
        }
    }
}

/// The rows of [`fill_stroke_rows`]. Returns whether the Stroke popover is open.
fn rows(p: &mut RowProps<'_>, ui: &mut Ui) -> bool {
    #[cfg(test)]
    tests::count_run();
    let app = &mut *p.app;
    let weight = stroke::shown_weight(app, panels::current_stroke(app).as_ref(), &panels::stroke_mixed(app, ui.ctx()));
    Row::new().show(ui, |ui, _| {
        panels::properties_paint_chip(app, ui, false);
        Text::new(tl!("Fill")).show(ui);
    });
    let open = Row::new()
        .labels(LabelScheme::Inspector)
        .show(ui, |ui, _| {
            panels::properties_paint_chip(app, ui, true);
            stroke::properties_link_field(app, ui, tl!("Stroke"), weight)
        })
        .inner;
    // A row whose body did not run leaves the popover as it was.
    open.unwrap_or(app.ui.properties_panel.stroke_popover_open)
}

/// Start Global Edit (Stop Global Edit while it is on) with the Global Edit Options beside it, in
/// Quick Actions as the help page places them
/// (<https://helpx.adobe.com/illustrator/desktop/manage-objects/edit-objects/edit-similar-objects.html>).
pub(super) fn global_edit_row(app: &mut VectorcraftApp, ui: &mut Ui) {
    // A copy, so the popover's flag does not borrow `app` while its body runs commands.
    let mut open = app.ui.properties_panel.global_edit_open;
    global_edit_row_with_flag(app, ui, &mut open);
    app.ui.properties_panel.global_edit_open = open;
}

/// A Global Edit row with the popover state owned by its enclosing panel.
pub(super) fn global_edit_row_with_flag(app: &mut VectorcraftApp, ui: &mut Ui, open: &mut bool) {
    if !crate::menus::enabled(app, "select.globalEdit") {
        // The options do not open again with the row.
        *open = false;
        return;
    }
    let on = app.session.active().is_some_and(|d| d.global_edit.is_some());
    Row::new().show(ui, |ui, _| {
        // The command's own state gives its title: Start or Stop Global Edit. It takes the row up to the options.
        Button::command("select.globalEdit").sizing(Sizing::FillWidth).show(ui);
        let options = IconButton::new(IconId::new("chevron-down")).label(tl!("Global Edit Options")).enabled(!on).show(ui);
        global_edit_popover(app, ui, &options.response, open);
    });
}

/// The Global Edit Options popover hanging from `opener`, a click on which toggles `open`. It is
/// closed while Global Edit is on, including when Global Edit starts with it open. The Control bar
/// shows the same popover with its own flag.
pub(crate) fn global_edit_popover(app: &mut VectorcraftApp, ui: &mut Ui, opener: &Response, open: &mut bool) {
    if app.session.active().is_some_and(|d| d.global_edit.is_some()) {
        *open = false;
    } else if clicked(opener) {
        *open = !*open;
    }
    Popover::new(tl!("Global Edit Options"), Bind::bound(open)).opened_by(opener).show(ui, |ui, _| global_edit_options(app, ui));
}

/// A checkbox of the Global Edit Options: the value a click gave it.
fn option_check(ui: &mut Ui, label: &'static str, on: bool) -> Option<bool> {
    Checkbox::new(Bind::given(on)).label(label).show(ui).events.committed().copied()
}

/// The Global Edit Options: what else similar objects must share (Match), where they may lie (On
/// Artboards) and how many objects that takes now. The Control bar's Global Edit Options dropdown
/// shows them too.
pub(crate) fn global_edit_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    let o = app.session.global_edit_options.clone();
    let set = |app: &mut VectorcraftApp, p: Value| crate::menus::invoke(app, "select.globalEditOptions", p);
    let caption = |ui: &mut Ui, text: &'static str| {
        Text::new(text).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
    };
    let results = global_edit_results(global_edit_count(app));
    // Each group is its caption over its options a row gap apart; the groups and the Results line are a stack gap
    // apart. A click is kept and run after the stack returns.
    let mut changes = Vec::new();
    Stack::new().gap(Gap::Stack).show(ui, |ui, _| {
        FieldGroup::new(tl!("Match")).show(ui, |ui, _| {
            caption(ui, tl!("Match"));
            if let Some(on) = option_check(ui, tl!("Appearance"), o.appearance) {
                changes.push(json!({ "appearance": on }));
            }
            if let Some(on) = option_check(ui, tl!("Size"), o.size) {
                changes.push(json!({ "size": on }));
            }
        });
        FieldGroup::new(tl!("On Artboards")).show(ui, |ui, _| {
            caption(ui, tl!("On Artboards"));
            if let Some(all) = option_check(ui, tl!("All Artboards"), o.artboards.is_none()) {
                changes.push(json!({ "artboards": if all { "all" } else { "1" } }));
            }
            // The Range row is always shown, and unavailable while All Artboards is on, so the options below it stay
            // where they are when All Artboards changes.
            let range = o.artboards.clone().unwrap_or_default();
            let typed = Field::new(tl!("Range:"))
                .show(ui, |ui, _| TextField::new(tl!("Range:"), Bind::given(range.clone())).enabled(o.artboards.is_some()).show(ui))
                .inner;
            if o.artboards.is_some()
                && let Some(range) = typed.and_then(|t| t.events.committed().cloned())
            {
                changes.push(json!({ "artboards": range }));
            }
            if let Some(on) = option_check(ui, tl!("Include Objects On Canvas"), o.include_canvas) {
                changes.push(json!({ "includeCanvas": on }));
            }
        });
        Text::new(results.clone()).shade(Shade::Muted).show(ui);
    });
    for p in changes {
        set(app, p);
    }
}

/// The options' line with how many objects Start Global Edit would take, in the interface language.
pub(crate) fn global_edit_results(n: usize) -> String {
    crate::i18n::tn(n as u64, "Result: {n}", "Results: {n}")
}

/// What the Results count was found for: the document, its revision, the options and the one
/// selected object.
pub(crate) type GlobalEditKey = (u64, u64, globaledit::Options, Option<u64>);

/// How many objects Start Global Edit would take now (the options' Results line), kept in
/// `app.canvas.global_edit_count` per [`GlobalEditKey`], as finding them walks the whole document.
pub(crate) fn global_edit_count(app: &mut VectorcraftApp) -> usize {
    let Some(st) = app.session.active() else { return 0 };
    let selected = match st.selection.objects.as_slice() {
        [id] => Some(id.0),
        _ => None,
    };
    let key: GlobalEditKey = (st.uid, st.revision, app.session.global_edit_options.clone(), selected);
    if let Some((k, count)) = &app.canvas.global_edit_count
        && *k == key
    {
        return *count;
    }
    let count = globaledit::match_count(&app.session);
    app.canvas.global_edit_count = Some((key, count));
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    thread_local! {
        /// How many times this thread ran the Fill and Stroke rows.
        static ROW_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn count_run() {
        ROW_RUNS.with(|n| n.set(n.get() + 1));
    }

    fn runs() -> u64 {
        ROW_RUNS.with(std::cell::Cell::get)
    }

    /// A new document, with a rectangle selected when `selected`.
    fn app(selected: bool) -> VectorcraftApp {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        if selected {
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
            app.run("select.set", json!({ "ids": [id] })).unwrap();
        }
        app
    }

    /// The whole Properties panel showing `app`, after the frames that settle it.
    fn panel(app: VectorcraftApp) -> Panel {
        let mut panel = Panel::new(app, super::super::show);
        panel.room(egui::vec2(400.0, 1000.0));
        for _ in 0..3 {
            panel.frame();
        }
        panel
    }

    /// How many times the rows ran in each of `n` frames.
    fn runs_per_frame(panel: &mut Panel, n: usize) -> Vec<u64> {
        (0..n)
            .map(|_| {
                let at = runs();
                panel.frame();
                runs() - at
            })
            .collect()
    }

    /// The text the Stroke row's weight field shows.
    fn weight(panel: &Panel) -> Option<String> {
        panel.value_role("Weight", Role::SPIN_BUTTON)
    }

    /// Frames that change nothing the rows show replay them, with nothing selected and with an object selected.
    #[test]
    fn idle_frames_replay_the_fill_and_stroke_rows() {
        for selected in [false, true] {
            let mut panel = panel(app(selected));
            assert!(weight(&panel).is_some(), "selected {selected}: the panel shows the weight field");
            let per_frame = runs_per_frame(&mut panel, 10);
            assert_eq!(per_frame, [0; 10], "selected {selected}: idle frames run the rows no more");
        }
    }

    /// A change made outside the rows (a command run elsewhere, a preference, the selection) runs them again, and they
    /// show it.
    #[test]
    fn the_rows_show_changes_made_outside_them() {
        let mut panel = panel(app(false));
        let start = weight(&panel);
        panel.app().run("stroke.set", json!({"weight": 5})).unwrap();
        panel.frame();
        let five = weight(&panel);
        assert_ne!(five, start, "a new weight for new art shows in the field");
        assert!(five.as_deref().is_some_and(|w| w.starts_with('5')), "the field shows 5 pt: {five:?}");
        panel.app().run("prefs.set", json!({"key": "unitsStroke", "value": "millimeters"})).unwrap();
        panel.frame();
        let mm = weight(&panel);
        assert!(mm.as_deref().is_some_and(|w| w.contains("mm")), "the weight shows in the new stroke unit: {mm:?}");
        let fill = panel.value("Fill");
        panel.app().run("paint.setFill", json!({"color": "#12ab34"})).unwrap();
        panel.frame();
        assert_ne!(panel.value("Fill"), fill, "the Fill chip shows the new fill");
        // Two objects whose strokes differ in weight leave the field blank.
        let a = panel.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
        let b = panel.app().run("shape.rectangle", json!({"x": 60, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
        panel.app().run("stroke.set", json!({"ids": [b], "weight": 2})).unwrap();
        panel.app().run("select.set", json!({ "ids": [a, b] })).unwrap();
        for _ in 0..2 {
            panel.frame();
        }
        assert_ne!(weight(&panel), mm, "a selection whose weights differ does not show the last weight");
        assert_eq!(runs_per_frame(&mut panel, 6)[3..], [0; 3], "after the changes, idle frames replay the rows again");
    }

    #[test]
    fn a_new_color_profile_runs_the_fill_and_stroke_rows() {
        use vectorcraft_color::cms::{self, Cms, ColorSettings};

        let srgb = std::sync::Arc::new(Cms::default());
        let p3 = std::sync::Arc::new(Cms::new(&ColorSettings { rgb: cms::DISPLAY_P3.into(), ..ColorSettings::default() }).unwrap());
        let mut panel = cms::with_active(srgb, || panel(app(true)));
        let before = runs();
        cms::with_active(p3, || panel.frame());
        assert!(runs() > before, "a new display conversion redraws the paint chips without a document edit");
    }

    /// While a chip's popover is open the rows run in every pass, and once it closes they replay again.
    #[test]
    fn the_rows_run_in_every_pass_while_a_chip_popover_is_open() {
        let mut panel = panel(app(true));
        panel.click("Fill");
        assert!(panel.app().ui.paint_popover.is_some(), "a click on the Fill chip opens its popover");
        let per_frame = runs_per_frame(&mut panel, 12);
        assert_eq!(per_frame.len(), 12);
        assert!(per_frame.iter().all(|n| *n > 0), "the rows run in each pass the popover is open: {per_frame:?}");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert!(panel.app().ui.paint_popover.is_none(), "Escape closes the popover");
        assert_eq!(runs_per_frame(&mut panel, 6)[3..], [0; 3], "once the popover closes, idle frames replay the rows");
    }

    /// While the Stroke popover is open, the rows run in every pass and the popover keeps its own options.
    /// Once it closes the rows replay again.
    #[test]
    fn the_rows_run_in_every_pass_while_the_stroke_popover_is_open() {
        let mut panel = panel(app(true));
        panel.click_role("Stroke", Role::LINK);
        assert!(panel.app().ui.properties_panel.stroke_popover_open, "a click on the Stroke link opens its popover");
        assert!(panel.shows("Dashed line"), "the popover shows the Stroke panel");
        let per_frame = runs_per_frame(&mut panel, 3);
        assert_eq!(per_frame.len(), 3);
        assert!(per_frame.iter().all(|n| *n > 0), "the rows run in each pass the popover is open");
        panel.app().ui.stroke_panel.hide_options = true;
        panel.frame();
        assert!(panel.shows("Dashed line"), "the popup keeps its options when the docked Stroke panel hides its own");
        panel.click_role("Stroke", Role::LINK);
        assert!(!panel.app().ui.properties_panel.stroke_popover_open, "a second click on the link closes the popover");
        let per_frame = runs_per_frame(&mut panel, 20);
        assert_eq!(per_frame[17..], [0; 3], "once the popover closes, idle frames replay the rows: {per_frame:?}");
    }

    #[test]
    fn hiding_paint_rows_closes_the_properties_popovers() {
        for stroke_link in [false, true] {
            let mut panel = panel(app(true));
            if stroke_link {
                panel.click_role("Stroke", Role::LINK);
                assert!(panel.app().ui.properties_panel.stroke_popover_open);
            } else {
                panel.click("Fill");
                assert!(panel.app().ui.paint_popover.is_some());
            }
            panel.app().select_tool("artboard");
            panel.frame();
            assert!(!panel.app().ui.properties_panel.stroke_popover_open);
            assert!(panel.app().ui.paint_popover.is_none());
            panel.app().select_tool("selection");
            panel.frame();
            panel.frame();
            assert!(weight(&panel).is_some());
            assert!(!panel.app().ui.properties_panel.stroke_popover_open);
            assert!(panel.app().ui.paint_popover.is_none());
        }
    }

    /// While an edit is in progress (a tool's gesture, a scrubbed field), the rows run in every pass: a preview can
    /// change what they show before the edit ends.
    #[test]
    fn the_rows_run_in_every_pass_during_an_edit() {
        let mut panel = panel(app(true));
        panel.app().session.begin_interaction("Test").unwrap();
        let per_frame = runs_per_frame(&mut panel, 3);
        assert_eq!(per_frame.len(), 3);
        assert!(per_frame.iter().all(|n| *n > 0), "the rows run in each pass of the edit");
        panel.app().session.cancel_interaction().unwrap();
        assert_eq!(runs_per_frame(&mut panel, 6)[3..], [0; 3], "after the edit, idle frames replay the rows");
    }
}
