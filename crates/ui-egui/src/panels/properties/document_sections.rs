//! The Properties panel's Document sections, shown with nothing selected.

use craft::behavior::{CancelReason, EditEvent, IconId, Mixed};
use craft::keymap::CommandRef;
use craft::ui::buttons::{Button, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, MemoProps, MemoView, Outbox, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::pickers::Select;
use craft::ui::runtime::env::{Label, LengthUnits, UnitKind};
use craft::ui::text::NumberField;
use egui::Ui;
use serde_json::json;
use vectorcraft_doc::Unit;

use super::artboard_sections::rearrange_button;
use super::selection_sections::{Live, SectionProps};
use crate::VectorcraftApp;
use crate::edits::EditPath;
use crate::panels::{self, transform};

/// The panel with nothing selected: the document's units, Document Setup and artboards, the
/// Appearance fill and stroke, the view's rulers, grids, guides and snapping (unless Preferences hide
/// Snap Options), the keyboard increment, Constrain Angle and Scale Strokes & Effects, and Quick Actions.
///
/// Every section but Appearance shows in a `MemoView` keyed on what it reads, header and body together,
/// so a frame that changes none of it replays the whole section. What a section picks comes back
/// through an `Outbox` and runs after it. Rulers & Grids also has the Grid Options popover
/// ([`super::grid_options`]), and runs in every pass while that is open. Appearance's Fill and Stroke rows show in a `MemoView` of
/// their own ([`super::appearance_section::fill_stroke_rows`]).
pub(super) fn document_sections(app: &mut VectorcraftApp, ui: &mut Ui) {
    let lang = crate::i18n::current();
    let units = app.session.general_unit();
    let unit = Unit::ALL.iter().position(|u| *u == units).unwrap_or(usize::MAX);
    let artboards = app.session.active().map_or(0, |d| d.doc.artboards.len());
    let mut picked_units = Vec::new();
    let document = DocumentProps { unit, units, artboards, lang, picked: Outbox::new(&mut picked_units) };
    memoized("properties-document", document, document_section, ui);
    if let Some(u) = picked_units.pop() {
        app.run("document.setUnits", json!({ "units": u.label() })).ok();
    }
    super::section(tl!("Appearance")).show(ui, |ui, _| super::appearance_section::fill_stroke_rows(app, ui));
    let rulers = ShownInputs { shown: shown(app, &RULERS), live: Live(app.ui.properties_panel.grid_options_open), lang };
    memoized("properties-rulers", SectionProps { app, inputs: rulers }, rulers_section, ui);
    memoized("properties-guides", ShownProps { shown: shown(app, &GUIDES), lang }, guides_section, ui);
    // Preferences › User Interface › Hide Snap Options in the Properties Panel.
    if !app.session.prefs.hide_properties_snap_options {
        let mut snaps = Vec::new();
        let (point, grid) = (app.ui.view.snap_to_point, app.ui.view.snap_to_grid);
        let snap = SnapProps { point, grid, lang, picked: Outbox::new(&mut snaps) };
        memoized("properties-snap", snap, snap_section, ui);
        for command in snaps {
            app.run(command, json!({})).ok();
        }
    }
    let mut prefs = Vec::new();
    // Read again after the Units commit above, so the key and `lengths` come from the same General unit.
    let general = app.session.general_unit();
    let unit = Unit::ALL.iter().position(|u| *u == general).unwrap_or(usize::MAX);
    let (increment, scale) = (app.session.prefs.keyboard_increment, app.session.prefs.scale_strokes);
    let angle = app.session.prefs.constrain_angle;
    let (bare_points, lengths) = (app.session.prefs.numbers_without_units_are_points, crate::canvas::rulers::general_lengths(app));
    let picked = Outbox::new(&mut prefs);
    let preferences = PreferencesProps { increment, unit, bare_points, lengths, angle, scale, lang, picked };
    memoized("properties-preferences", preferences, preferences_section, ui);
    for pick in prefs {
        match pick {
            PreferencePick::Number(key, event) => {
                let mut set = |app: &mut VectorcraftApp, v: &Option<f64>, _| {
                    if let Some(value) = *v {
                        app.run("prefs.set", json!({ "key": key, "value": value })).ok();
                    }
                };
                // Another edit already ended this one and kept its value.
                let settled = event.id().is_some_and(|id| app.settled_previews.contains(&id));
                crate::edits::apply_event(app, &event, &EditPath::Scope, &mut set);
                // A preference is outside the document's undo scope, so a canceled edit puts the value it began from back
                // here. A value set elsewhere stays, and so do the value of a settled edit and the last value of a field
                // that left the panel mid-edit: its cancel only comes when the field shows again.
                if let EditEvent::Cancel { reason, before: Some(Mixed::Same(before)), .. } = &event
                    && !settled
                    && !reason.document_moved()
                    && *reason != CancelReason::Removed
                {
                    set(app, before, panels::Live::Released);
                }
            }
            PreferencePick::ScaleStrokes(on) => transform::set_pref(app, "scaleStrokes", on),
        }
    }
    memoized("properties-quick-actions", Language { lang }, quick_actions_section, ui);
}

/// Shows `section` in a `MemoView` with `id`, keyed on `props`. A section scrolled out of view still runs or replays, so
/// its controls keep their focus stops and accessibility nodes. Tests can show it directly instead, to compare where
/// the memoized sections land with where direct ones do.
pub(super) fn memoized<P: MemoProps>(id: &'static str, props: P, section: fn(&mut P, &mut Ui), ui: &mut Ui) {
    memoized_with_layout(id, props, None, section, ui);
}

/// [`memoized`] whose containers measure under the version `layout` instead of the key's: a section whose values change
/// and whose rows stay starts from what its containers measured last. `None` measures under the key.
pub(super) fn memoized_with_layout<P: MemoProps>(id: &'static str, props: P, layout: Option<u64>, section: fn(&mut P, &mut Ui), ui: &mut Ui) {
    #[cfg(test)]
    if tests::shown_directly() {
        let mut props = props;
        section(&mut props, ui);
        return;
    }
    let view = MemoView::new(id, props, section).shown_out_of_view();
    let _ = match layout {
        Some(layout) => view.layout_version(layout).show(ui),
        None => view.show(ui),
    };
}

/// The Document section: its header and [`document_body`].
fn document_section(p: &mut DocumentProps<'_>, ui: &mut Ui) {
    super::section(tl!("Document")).show(ui, |ui, _| document_body(p, ui));
}

/// The Rulers & Grids section: its header and [`rulers_body`].
fn rulers_section(p: &mut SectionProps<'_, ShownInputs>, ui: &mut Ui) {
    super::section(tl!("Rulers & Grids")).show(ui, |ui, _| rulers_body(p, ui));
}

/// The Guides section: its header and [`guides_body`].
fn guides_section(p: &mut ShownProps, ui: &mut Ui) {
    super::section(tl!("Guides")).show(ui, |ui, _| guides_body(p, ui));
}

/// The Snap Options section: its header and [`snap_body`].
fn snap_section(p: &mut SnapProps<'_>, ui: &mut Ui) {
    super::section(tl!("Snap Options")).show(ui, |ui, _| snap_body(p, ui));
}

/// The Preferences section: its header and [`preferences_body`].
fn preferences_section(p: &mut PreferencesProps<'_>, ui: &mut Ui) {
    super::section(tl!("Preferences")).show(ui, |ui, _| preferences_body(p, ui));
}

/// The Quick Actions section: its header and [`quick_actions_body`].
fn quick_actions_section(p: &mut Language, ui: &mut Ui) {
    super::section(tl!("Quick Actions")).show(ui, |ui, _| quick_actions_body(p, ui));
}

/// What a section that reads only command states reads besides them: the interface language of its labels.
#[derive(MemoProps)]
struct Language {
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
}

/// What the Document section reads: the document's units and how many artboards it has.
#[derive(MemoProps)]
struct DocumentProps<'a> {
    /// The index of `units` in [`Unit::ALL`].
    unit: usize,
    #[memo_props(covered_by = "unit", reason = "the unit's index in Unit::ALL")]
    units: Unit,
    /// How many artboards the document has (Rearrange All shows for more than one).
    artboards: usize,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
    /// The units chosen in the Units menu.
    picked: Outbox<'a, Unit>,
}

/// The Document section's body: Units, Document Setup, Edit Artboards and Rearrange All.
fn document_body(p: &mut DocumentProps<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run();
    Field::new(tl!("Units")).show(ui, |ui, _| {
        let entries: Vec<Entry<Unit>> = Unit::ALL.iter().map(|u| Entry::new(*u, tl!(u.label()))).collect();
        let out = Select::new(tl!("Units"), Bind::given(p.units), &entries).show(ui);
        if let Some(u) = out.events.committed() {
            p.picked.send(*u);
        }
    });
    Row::new().wrap(true).show(ui, |ui, _| {
        Button::command(CommandRef::new("file.documentSetup")).label(tl!("Document Setup")).show(ui);
        Button::command(CommandRef::with_params("tool.select", json!({ "tool": "artboard" }))).label(tl!("Edit Artboards")).show(ui);
        if p.artboards > 1 {
            rearrange_button(ui, p.artboards);
        }
    });
}

/// What the Guides section reads: whether each of its toggles is on. The Show and Hide commands it runs name the change
/// in their labels and report no checked state, so the buttons read the state itself.
#[derive(MemoProps)]
struct ShownProps {
    /// Whether each of the section's commands is on, in their order; `false` past the last one.
    shown: [bool; 3],
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
}

/// What the Rulers & Grids section reads: what [`ShownProps`] holds, and whether it runs in every pass.
#[derive(MemoProps)]
struct ShownInputs {
    /// Whether each of the section's commands is on, in their order.
    shown: [bool; 3],
    /// Whether the section runs in every pass: while the Grid Options popover, which shows preferences, is open.
    live: Live,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
}

/// The Rulers & Grids section's commands with their icons.
const RULERS: [(&str, &str); 3] = [("view.rulers", "ruler"), ("view.grid", "grid-3x3"), ("view.transparencyGrid", "square-dashed")];

/// The Guides section's commands with their icons.
const GUIDES: [(&str, &str); 2] = [("view.guides", "layout-grid"), ("view.smartGuides", "sparkles")];

/// Whether each of `commands` is on ([`crate::menus::toggle_on`]), in their order.
fn shown(app: &VectorcraftApp, commands: &[(&str, &str)]) -> [bool; 3] {
    let mut shown = [false; 3];
    for (on, (command, _)) in shown.iter_mut().zip(commands) {
        *on = crate::menus::toggle_on(app, command, &serde_json::Value::Null) == Some(true);
    }
    shown
}

/// Icon toggles for `commands`, each on while its `shown` entry is, with `after` run after each one to add what belongs
/// beside it. The enabled state and the tooltip come from the command, which each click runs (Trim View dims the grid
/// and guides buttons and keeps their settings).
fn view_toggles(commands: &[(&'static str, &'static str)], shown: &[bool; 3], ui: &mut Ui, mut after: impl FnMut(&'static str, &mut Ui)) {
    Row::new().show(ui, |ui, _| {
        for (&(command, icon), &on) in commands.iter().zip(shown) {
            ToggleButton::new(Label::Empty, Bind::given(on)).command(CommandRef::new(command)).icon(IconId::new(icon)).icon_only().show(ui);
            after(command, ui);
        }
    });
}

/// The Rulers & Grids section's body, with the Grid Options button beside Show Grid.
fn rulers_body(p: &mut SectionProps<'_, ShownInputs>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run();
    let app = &mut *p.app;
    view_toggles(&RULERS, &p.inputs.shown, ui, |command, ui| {
        if command == "view.grid" {
            super::grid_options::button(app, ui);
        }
    });
}

/// The Guides section's body: Show Guides and Smart Guides.
fn guides_body(p: &mut ShownProps, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run();
    view_toggles(&GUIDES, &p.shown, ui, |_, _| {});
}

/// What the Snap Options section reads: whether Snap to Point and Snap to Grid are on.
#[derive(MemoProps)]
struct SnapProps<'a> {
    point: bool,
    grid: bool,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
    /// The command of each checkbox clicked.
    picked: Outbox<'a, &'static str>,
}

/// The Snap Options section's body: Snap to Point and Snap to Grid.
fn snap_body(p: &mut SnapProps<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run();
    for (command, label, on) in [("view.snapToPoint", tl!("Snap to Point"), p.point), ("view.snapToGrid", tl!("Snap to Grid"), p.grid)] {
        if Checkbox::new(Bind::given(on)).label(label).show(ui).value().is_some() {
            p.picked.send(command);
        }
    }
}

/// What the Preferences section reads: the keyboard increment in the General unit, Constrain Angle, and Scale Strokes &
/// Effects.
#[derive(MemoProps)]
struct PreferencesProps<'a> {
    /// The keyboard increment, in points.
    increment: f64,
    /// The index of the General unit in [`Unit::ALL`].
    unit: usize,
    /// Numbers without units are points (Preferences › Units).
    bare_points: bool,
    #[memo_props(covered_by = "unit", reason = "made from the General unit and bare_points alone (canvas::rulers::lengths)")]
    lengths: LengthUnits,
    /// Constrain Angle, in degrees.
    angle: f64,
    /// Scale Strokes & Effects is on.
    scale: bool,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
    /// The edits of the keyboard increment and Constrain Angle, and the Scale Strokes & Effects choice.
    picked: Outbox<'a, PreferencePick>,
}

/// What the Preferences section reports: an edit of a number preference (the keyboard increment or Constrain Angle) with
/// its key, or Scale Strokes & Effects turned on or off.
enum PreferencePick {
    Number(&'static str, EditEvent<Option<f64>>),
    ScaleStrokes(bool),
}

/// The Preferences section's body: Keyboard Increment, Constrain Angle and Scale Strokes & Effects.
fn preferences_body(p: &mut PreferencesProps<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run();
    Field::new(tl!("Keyboard Increment")).show(ui, |ui, _| {
        // The engine's own range for the preference (`prefscmds.rs`): a larger value is an error.
        let out = NumberField::length(tl!("Keyboard Increment"), Bind::given(Some(p.increment)), p.lengths).range(0.001..=1296.0).show(ui);
        for event in out.edit.events.iter() {
            p.picked.send(PreferencePick::Number("keyboardIncrement", event.clone()));
        }
    });
    Field::new(tl!("Constrain Angle")).show(ui, |ui, _| {
        // The engine's own range for the preference, and the decimals its Preferences row commits.
        let field = NumberField::new(tl!("Constrain Angle"), Bind::given(Some(p.angle)))
            .unit_kind(UnitKind::Degrees)
            .range(-360.0..=360.0)
            .commit_decimals(1);
        for event in field.show(ui).edit.events.iter() {
            p.picked.send(PreferencePick::Number("constrainAngle", event.clone()));
        }
    });
    let out = Checkbox::new(Bind::given(p.scale)).label(tl!("Scale Strokes & Effects")).show(ui);
    if let Some(on) = out.value().copied() {
        p.picked.send(PreferencePick::ScaleStrokes(on));
    }
}

/// The Quick Actions section's body: Document Setup and Preferences. The reference panel's buttons name the dialog
/// without the menu's ellipsis.
fn quick_actions_body(_: &mut Language, ui: &mut Ui) {
    #[cfg(test)]
    tests::count_run();
    quick_actions_buttons(ui);
}

/// The document's actions, shared with the standalone panel.
pub(super) fn quick_actions_buttons(ui: &mut Ui) {
    crate::custom_toolbars::icons::register_for(["file.documentSetup"]);
    Row::new().wrap(true).show(ui, |ui, _| {
        for (command, label, icon) in
            [("file.documentSetup", tl!("Document Setup"), "dc-document-setup"), ("edit.preferences", tl!("Preferences"), "settings")]
        {
            Button::command(CommandRef::new(command)).label(label).icon(IconId::new(icon)).show(ui);
        }
    });
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::i18n::LangExt;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    thread_local! {
        /// How many times this thread ran a memoized Document section.
        static SECTION_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn count_run() {
        SECTION_RUNS.with(|n| n.set(n.get() + 1));
    }

    fn runs() -> u64 {
        SECTION_RUNS.with(std::cell::Cell::get)
    }

    thread_local! {
        /// This thread shows the memoized sections directly, outside their `MemoView`s.
        static DIRECT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Whether this thread shows the memoized sections, and the Appearance rows, directly.
    pub(in crate::panels::properties) fn shown_directly() -> bool {
        DIRECT.with(std::cell::Cell::get)
    }

    /// Makes this thread show the memoized sections directly with `direct`, and in their `MemoView`s without it.
    pub(in crate::panels::properties) fn show_directly(direct: bool) {
        DIRECT.with(|d| d.set(direct));
    }

    /// The runs of text the whole Properties panel paints with nothing selected, after idle frames that replay the
    /// memoized sections, with the sections shown in their `MemoView`s or, with `direct`, directly.
    fn panel_texts(direct: bool) -> Vec<(String, egui::Rect)> {
        DIRECT.with(|d| d.set(direct));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let mut panel = Panel::new(app, super::super::show);
        panel.frame();
        let before = runs();
        panel.frame();
        panel.frame();
        if !direct {
            assert_eq!(runs(), before, "the last frames replay the memoized sections");
        }
        let texts = panel.texts();
        DIRECT.with(|d| d.set(false));
        texts
    }

    /// Whole sections shown in `MemoView`s, header and body, land where the same sections shown directly do under the
    /// app's `SectionRhythm::Spaced` and `QuietHeader::Heads`: the Document section under the panel's heading draws no
    /// rule above it, and each later section keeps the stack's gap.
    #[test]
    fn memoized_sections_land_where_direct_ones_do() {
        let direct = panel_texts(true);
        for heading in ["Document", "Rulers & Grids", "Guides", "Snap Options", "Preferences", "Quick Actions", "Snap to Point"] {
            assert!(direct.iter().any(|(text, _)| text == heading), "the panel shows {heading:?}: {direct:?}");
        }
        let memoized = panel_texts(false);
        assert_eq!(memoized, direct, "memoized sections land where direct ones do");
    }

    /// In a panel too short for every section, the sections below the fold still register their controls, so Tab
    /// and a screen reader reach them before the panel scrolls.
    #[test]
    fn sections_below_the_fold_keep_their_controls() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let mut panel = Panel::new(app, super::super::show);
        panel.room(egui::vec2(300.0, 200.0));
        panel.frame();
        panel.frame();
        for name in ["Keyboard Increment", "Constrain Angle", "Scale Strokes & Effects", "Snap to Grid"] {
            assert!(panel.shows(name), "the panel registers {name:?} below the fold");
            assert!(panel.rect(name).top() > 200.0, "{name:?} is below the fold of a 200 pt panel");
        }
    }

    /// In German at a docked panel's width, the Document section's Document Setup, Edit Artboards and Rearrange All
    /// and the Quick Actions' Document Setup and Preferences show their whole labels: the buttons continue on a new line
    /// instead of being cut. It runs in a process of its own ([`crate::testing::in_own_process`]): the interface
    /// language is the whole process's.
    #[test]
    fn the_document_buttons_show_their_whole_german_labels() {
        if !crate::testing::in_own_process("panels::properties::document_sections::tests::the_document_buttons_show_their_whole_german_labels") {
            return;
        }
        let de = crate::i18n::Lang::from_code("de").expect("de registered");
        crate::i18n::set_current(de);
        let app = || {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
            app.run("artboard.new", json!({"x": 600, "y": 0, "width": 200, "height": 100})).unwrap();
            app
        };
        let panel = Panel::new(app(), document_sections);
        let labels: Vec<&str> =
            ["Document Setup", "Edit Artboards", "Rearrange All", "Preferences"].into_iter().map(|s| crate::i18n::tr(de, s)).collect();
        panel.assert_whole(&labels, crate::tests::panel_harness::ROOM.x);
        // In English the pairs fit beside each other and stay on one line.
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let panel = Panel::new(app(), document_sections);
        let (setup, edit) = (panel.painted("Document Setup"), panel.painted("Edit Artboards"));
        assert!((setup[0].center().y - edit[0].center().y).abs() <= 1.0, "Document Setup {setup:?} and Edit Artboards {edit:?} share a line");
    }

    #[test]
    fn canceling_the_units_popup_leaves_the_document_unchanged() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let initial = app.session.general_unit();
        let index = Unit::ALL.iter().position(|unit| *unit == initial).unwrap();
        let next = Unit::ALL[(index + 1) % Unit::ALL.len()];
        let original = app.session.active().unwrap().doc.clone();
        let revision = app.session.active().unwrap().revision;
        let undo = app.session.active().unwrap().history.undo.len();
        assert_eq!(original.units, initial);
        let mut panel = Panel::new(app, document_sections);
        panel.room(egui::vec2(400.0, 1000.0));
        panel.click_role("Units", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.active().unwrap().doc, original, "a highlighted choice does not edit document metadata");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        {
            let app = panel.app();
            let state = app.session.active().unwrap();
            assert_eq!(app.session.general_unit(), initial);
            assert_eq!(state.doc, original);
            assert_eq!(state.revision, revision);
            assert_eq!(state.history.undo.len(), undo);
        }
        panel.click_role("Units", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.active().unwrap().doc.units, next, "Enter applies the chosen document unit");
        assert_eq!(panel.app().session.general_unit(), next);
    }

    /// In a translated interface the Units menu shows the units in that language, and a unit picked from it is still
    /// the document's unit.
    #[test]
    fn the_units_menu_shows_the_units_in_the_interface_language() {
        let pt = crate::i18n::Lang::from_code("pt-br").expect("pt-br registered");
        let [points, units] = ["Points", "Units"].map(|w| crate::i18n::tr(pt, w));
        assert_ne!([points, units], ["Points", "Units"], "pt-br translates Points and Units");
        crate::i18n::set_current(pt);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200, "units": "Points"})).unwrap();
        let mut panel = Panel::new(app, document_sections);
        panel.room(egui::vec2(400.0, 1000.0));
        let shown = (panel.shows_value(points), panel.shows_value("Points"));
        panel.click_role(units, Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(shown, (true, false), "{:?}", panel.values());
        assert_eq!(panel.app().session.active().unwrap().doc.units, Unit::Picas);
    }

    /// Frames that change nothing the sections show replay them instead of laying them out again. A change one of
    /// them reads, from a command run elsewhere, runs it again, and it shows the change.
    #[test]
    fn idle_frames_replay_the_document_sections() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let mut panel = Panel::new(app, document_sections);
        panel.room(egui::vec2(400.0, 1000.0));
        panel.frame();
        panel.frame();
        let before = runs();
        for _ in 0..10 {
            panel.frame();
        }
        assert_eq!(runs() - before, 0, "idle frames run the memoized sections no more");
        let point = panel.app().ui.view.snap_to_point;
        panel.app().run("view.snapToPoint", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(runs() > before, "a new snap setting runs the sections again");
        assert_eq!(panel.app().ui.view.snap_to_point, !point);
        assert_eq!(panel.toggled("Snap to Point"), Some(craft::behavior::Mixed::Same(!point)), "and the checkbox shows it");
        panel.app().run("view.rulers", json!({})).unwrap();
        let mut per_frame = Vec::new();
        for _ in 0..12 {
            let at = runs();
            panel.frame();
            per_frame.push(runs() - at);
        }
        // A toggled button animates over the next frames, and a section runs while an animation in it has not ended.
        assert_eq!(per_frame[6..], [0; 6], "idle frames after a command run them no more: {per_frame:?}");
    }

    /// The frame that picks new units in the Units menu shows the Keyboard Increment in them: the Preferences
    /// section's key reads the General unit after the pick runs, as its lengths do.
    #[test]
    fn the_frame_that_picks_units_shows_the_increment_in_them() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let initial = app.session.general_unit();
        let mut panel = Panel::new(app, document_sections);
        panel.room(egui::vec2(400.0, 1000.0));
        panel.frame();
        let before = panel.value("Keyboard Increment");
        panel.click_role("Units", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        let enter =
            |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        panel.frame_with(vec![enter(true), enter(false)]);
        assert_ne!(panel.app().session.general_unit(), initial, "Enter applies the chosen unit");
        let picked = panel.value("Keyboard Increment");
        panel.frame();
        let settled = panel.value("Keyboard Increment");
        assert_ne!(settled, before, "the increment shows in the new unit");
        assert_eq!(picked, settled, "the frame of the pick already shows the increment in the new unit");
    }

    /// The memoized sections still take input: a click on Snap to Grid turns it on, once, and Scale Strokes & Effects
    /// sets its preference.
    #[test]
    fn the_memoized_sections_run_their_picks() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let grid = app.ui.view.snap_to_grid;
        let scale = app.session.prefs.scale_strokes;
        let mut panel = Panel::new(app, document_sections);
        panel.room(egui::vec2(400.0, 1000.0));
        panel.frame();
        panel.click("Snap to Grid");
        assert_eq!(panel.app().ui.view.snap_to_grid, !grid, "the click toggles Snap to Grid once");
        panel.click("Scale Strokes & Effects");
        assert_eq!(panel.app().session.prefs.scale_strokes, !scale);
    }

    /// An angle typed in the Constrain Angle field sets the preference, a sum of angles with degree signs too, a wrong one
    /// leaves it, and an angle set elsewhere shows in the field. The Keyboard Increment beside it stays as it was.
    #[test]
    fn the_constrain_angle_field_sets_and_shows_the_preference() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let increment = app.session.prefs.keyboard_increment;
        let mut panel = Panel::new(app, document_sections);
        panel.room(egui::vec2(400.0, 1000.0));
        panel.frame();
        panel.type_into("Constrain Angle", "-22.5");
        assert_eq!(panel.app().session.prefs.constrain_angle, -22.5);
        panel.type_into("Constrain Angle", "abc");
        assert_eq!(panel.app().session.prefs.constrain_angle, -22.5, "text that is no angle changes nothing");
        panel.type_into("Constrain Angle", "30\u{b0} + 15\u{b0}");
        assert_eq!(panel.app().session.prefs.constrain_angle, 45.0, "each number of a sum can carry a degree sign");
        panel.type_into("Constrain Angle", "10");
        assert_eq!(panel.app().session.prefs.constrain_angle, 10.0);
        panel.app().run("prefs.set", json!({"key": "constrainAngle", "value": 45.0})).unwrap();
        panel.frame();
        panel.frame();
        let shown = panel.value("Constrain Angle");
        assert!(shown.as_deref().is_some_and(|text| text.starts_with("45")), "the field shows an angle set elsewhere: {shown:?}");
        assert_eq!(panel.app().session.prefs.keyboard_increment, increment);
    }

    /// Escape in the Keyboard Increment or Constrain Angle field puts back the value the typing began from: each typed
    /// value sets the preference at once, and a preference has no undo step to take back.
    #[test]
    fn escape_in_a_preferences_field_puts_the_old_value_back() {
        for (name, key) in [("Keyboard Increment", "keyboardIncrement"), ("Constrain Angle", "constrainAngle")] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 300, "height": 200, "units": "Points"})).unwrap();
            app.run("prefs.set", json!({"key": key, "value": 5.0})).unwrap();
            let set = |panel: &Panel| panel.app().session.prefs.to_json()[key].as_f64();
            let mut panel = Panel::new(app, document_sections);
            panel.room(egui::vec2(400.0, 1000.0));
            panel.frame();
            panel.focus_role(name, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("45");
            assert_eq!(set(&panel), Some(45.0), "{name}: the typed value applies while it is typed");
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            assert_eq!(set(&panel), Some(5.0), "{name}: Escape puts the old value back");
            // An edit of another field that ends this one keeps its value, and Escape leaves that value.
            panel.focus_role(name, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("46");
            crate::edits::settle_other_preview(&mut panel.app(), None);
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            assert_eq!(set(&panel), Some(46.0), "{name}: Escape leaves the value of an edit that already ended");
            // A value set elsewhere while the field is typed in ends the edit and stays.
            panel.focus_role(name, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("45");
            panel.app().run("prefs.set", json!({"key": key, "value": 7.0})).unwrap();
            panel.frame();
            panel.frame();
            assert_eq!(set(&panel), Some(7.0), "{name}: the value set elsewhere stays");
        }
    }

    /// A Constrain Angle set while the field is away from the panel stays when the field shows again, though the wheel
    /// edit that was open when a selection took the field away only ends then.
    #[test]
    fn a_field_that_shows_again_keeps_the_angle_set_meanwhile() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let mut panel = Panel::new(app, super::super::show);
        panel.room(egui::vec2(400.0, 1600.0));
        panel.frame();
        panel.wheel_field("Constrain Angle", 2);
        assert!(panel.app().session.prefs.constrain_angle > 0.0, "the wheel turns the angle at once");
        panel.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 50})).unwrap();
        panel.frame();
        panel.frame();
        assert!(!panel.shows("Constrain Angle"), "with an object selected the Document sections are gone");
        panel.app().run("prefs.set", json!({"key": "constrainAngle", "value": 45.0})).unwrap();
        panel.app().run("select.none", json!({})).unwrap();
        for _ in 0..3 {
            panel.frame();
        }
        assert!(panel.shows("Constrain Angle"));
        assert_eq!(panel.app().session.prefs.constrain_angle, 45.0);
    }

    /// Each Rulers & Grids and Guides button is on while its setting is on and off while it is off, and a click runs
    /// the command once: the Show and Hide buttons, which read the state their label follows, and Smart Guides, which
    /// reads its checked state.
    #[test]
    fn view_toggles_show_whether_their_view_shows() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.ui.view.rulers = true;
        app.ui.view.grid = true;
        app.ui.view.guides = true;
        app.ui.view.smart_guides = true;
        app.run("view.transparencyGrid", json!({})).unwrap();
        let mut panel = Panel::new(app, document_sections);
        panel.room(egui::vec2(400.0, 1000.0));
        panel.frame();
        panel.frame();
        let transparency_grid = |app: &VectorcraftApp| app.session.active().is_some_and(|d| d.transparency_grid);
        for (hide, show, shown) in [
            ("Hide Rulers", "Show Rulers", (|app: &VectorcraftApp| app.ui.view.rulers) as fn(&VectorcraftApp) -> bool),
            ("Hide Grid", "Show Grid", |app: &VectorcraftApp| app.ui.view.grid),
            ("Hide Transparency Grid", "Show Transparency Grid", transparency_grid),
            ("Hide Guides", "Show Guides", |app: &VectorcraftApp| app.ui.view.guides),
            ("Smart Guides", "Smart Guides", |app: &VectorcraftApp| app.ui.view.smart_guides),
        ] {
            assert_eq!(panel.toggled(hide), Some(craft::behavior::Mixed::Same(true)), "{hide} is on while the view shows");
            let runs = panel.app().run_count;
            panel.click(hide);
            assert_eq!(panel.app().run_count, runs + 1, "{hide} runs its command once");
            assert!(!shown(&panel.app()), "{hide} hides the view");
            panel.frame();
            panel.frame();
            assert_eq!(panel.toggled(show), Some(craft::behavior::Mixed::Same(false)), "{show} is off while the view is hidden");
        }
    }
}
