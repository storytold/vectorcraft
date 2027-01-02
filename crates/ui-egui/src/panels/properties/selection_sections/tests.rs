use super::super::document_sections::tests::show_directly;
use super::*;
use crate::i18n::LangExt as _;
use crate::tests::panel_harness::Panel;
use craft::behavior::Mixed;
use craft::ui::contract::Role;
use serde_json::{Value, json};
use vectorcraft_tools::PointerKind;

/// A section of the Properties panel that counts its runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::panels::properties) enum Section {
    Transform,
    Appearance,
    Align,
    Pathfinder,
    QuickActions,
}

thread_local! {
    /// How many times this thread ran each [`Section`], in the enum's order.
    static RUNS: std::cell::Cell<[u64; 5]> = const { std::cell::Cell::new([0; 5]) };
}

pub(in crate::panels::properties) fn count_run(section: Section) {
    RUNS.with(|runs| {
        let mut now = runs.get();
        now[section as usize] += 1;
        runs.set(now);
    });
}

/// How many times each section ran in the next `frames` frames, in [`Section`]'s order.
fn runs_in(panel: &mut Panel, frames: usize) -> [u64; 5] {
    runs_during(|| {
        for _ in 0..frames {
            panel.frame();
        }
    })
}

/// How many times each section ran while `drive` ran, in [`Section`]'s order.
pub(in crate::panels::properties) fn runs_during(drive: impl FnOnce()) -> [u64; 5] {
    let before = RUNS.with(std::cell::Cell::get);
    drive();
    let after = RUNS.with(std::cell::Cell::get);
    std::array::from_fn(|i| after[i] - before[i])
}

/// `a` and `b` added section by section.
fn sum(a: [u64; 5], b: [u64; 5]) -> [u64; 5] {
    std::array::from_fn(|i| a[i] + b[i])
}

/// A new document.
fn new_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    app
}

/// The Properties panel as the dock shows it over `app`, after the frames that settle it. While it lasts, no other
/// thread's font or plug-in runs a section ([`Panel::steady`]).
fn docked(app: VectorcraftApp) -> Panel {
    let mut panel = Panel::showing(app, |app, ui| crate::dock::panel_body(app, ui, "properties")).steady();
    panel.room(egui::vec2(400.0, 1600.0));
    runs_in(&mut panel, 10);
    assert_eq!(runs_in(&mut panel, 5), [0; 5], "idle frames replay every section");
    panel
}

/// A rectangle at (20, 20), 60 by 40 points → its id.
fn rectangle(app: &mut VectorcraftApp) -> Value {
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap()["id"].clone()
}

/// The panel over one selected rectangle ([`rectangle`]).
fn one_rectangle() -> Panel {
    let mut app = new_app();
    let id = rectangle(&mut app);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    docked(app)
}

/// The panel over two selected rectangles, [`rectangle`] and one to the right of it.
fn two_rectangles() -> Panel {
    let mut app = new_app();
    let a = rectangle(&mut app);
    let b = app.run("shape.rectangle", json!({"x": 120, "y": 20, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    docked(app)
}

/// Sends a pointer event of `kind` at (`x`, `y`) in document space to the active tool.
pub(in crate::panels::properties) fn pointer(panel: &mut Panel, kind: PointerKind, x: f64, y: f64) {
    let mut app = panel.app();
    let view = app.view_info();
    app.session.pointer(&vectorcraft_tools::PointerEvent::new(kind, x, y), view).unwrap();
}

/// Starts a drag of `tool` at (`x`, `y`) and moves it until the drag previews its edit, then runs two frames.
pub(in crate::panels::properties) fn start_drag(panel: &mut Panel, tool: &str, x: f64, y: f64) {
    panel.app().select_tool(tool);
    runs_in(panel, 6);
    pointer(panel, PointerKind::Down, x, y);
    for d in [4.0, 8.0, 12.0] {
        pointer(panel, PointerKind::Drag, x + d, y + d);
    }
    assert!(panel.app().session.interaction_joined_by_tool(), "the {tool} drag previews its edit");
    runs_in(panel, 2);
}

/// The runs of twenty characters typed at the caret of a point type object, each over two frames. With `direct` the
/// sections show outside their `MemoView`s.
fn runs_of_typing(direct: bool) -> [u64; 5] {
    show_directly(direct);
    let mut app = new_app();
    let text = app.run("text.create", json!({"x": 40, "y": 140, "text": "HHHHHHHHHHHH", "size": 36})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": text, "anchor": 12, "caret": 12}));
    let mut panel = docked(app);
    let width = panel.value("Width");
    let mut runs = [0; 5];
    for _ in 0..20 {
        {
            let mut app = panel.app();
            let view = app.view_info();
            app.session.tool_text("H", view).unwrap();
        }
        runs = sum(runs, runs_in(&mut panel, 2));
    }
    assert!(panel.app().session.interaction_joined_by_tool(), "the characters were typed in one typing session");
    assert_ne!(panel.value("Width"), width, "the Transform section shows the wider type");
    show_directly(false);
    runs
}

/// A typed character changes the width the Transform section shows and nothing in the Appearance, Align and Quick Actions
/// sections, which replay. Shown directly, every section runs whenever the panel's body does. It runs in a process of its
/// own ([`crate::testing::in_own_process`]): the sections' inputs hold the fonts' generation, which is the whole
/// process's.
#[test]
fn typing_runs_the_transform_section_alone() {
    if !crate::testing::in_own_process("panels::properties::selection_sections::tests::typing_runs_the_transform_section_alone") {
        return;
    }
    let (direct, memoized) = (runs_of_typing(true), runs_of_typing(false));
    eprintln!("perf typed=20 direct={direct:?} memoized={memoized:?}");
    for section in [Section::Transform, Section::Appearance, Section::Align, Section::QuickActions] {
        assert!(direct[section as usize] >= 20, "shown directly, each character runs the {section:?} section: {direct:?}");
    }
    assert!(memoized[0] >= 20, "each character runs the Transform section: {memoized:?}");
    assert!(memoized[0] <= direct[0], "a character runs the Transform section no more often than the panel's body: {memoized:?}");
    assert_eq!(memoized[1..], [0; 4], "no character runs another section");
}

/// The runs of twenty moves of the two rectangles with the Selection tool, each with a pause of one frame after it.
fn runs_of_moves(direct: bool) -> [u64; 5] {
    show_directly(direct);
    let mut panel = two_rectangles();
    start_drag(&mut panel, "selection", 50.0, 40.0);
    let mut x = panel.value("X position");
    let mut runs = [0; 5];
    for k in 0..20 {
        let d = 14.0 + 2.0 * f64::from(k);
        pointer(&mut panel, PointerKind::Drag, 50.0 + d, 40.0 + d * 0.5);
        runs = sum(runs, runs_in(&mut panel, 2));
        let now = panel.value("X position");
        assert_ne!(now, x, "after move {k} the Transform section shows where the selection moved");
        x = now;
    }
    pointer(&mut panel, PointerKind::Up, 102.0, 66.0);
    runs_in(&mut panel, 10);
    assert_eq!(runs_in(&mut panel, 5), [0; 5], "after the drag, idle frames replay every section");
    show_directly(false);
    runs
}

/// A drag that moves the selection runs the Transform section on every move, and the other sections replay.
#[test]
fn moves_run_the_transform_section_alone() {
    let (direct, memoized) = (runs_of_moves(true), runs_of_moves(false));
    eprintln!("perf moves=20 direct={direct:?} memoized={memoized:?}");
    assert_eq!(direct.map(|n| n >= 20), [true; 5], "shown directly, each move runs every section: {direct:?}");
    assert!(memoized[0] >= 20, "each move runs the Transform section: {memoized:?}");
    assert_eq!(memoized[1..], [0; 4], "no move runs another section");
}

/// The text the Stroke row's weight field shows.
fn weight(panel: &Panel) -> Option<String> {
    panel.value_role("Weight", Role::SPIN_BUTTON)
}

/// With Scale Strokes & Effects on, each step of a scale drag on a handle changes the stroke's weight: the Appearance
/// section runs and shows it. The Align and Quick Actions sections replay.
#[test]
fn a_scale_with_strokes_shows_the_weight_at_each_step() {
    let mut panel = one_rectangle();
    panel.app().run("stroke.set", json!({"weight": 4})).unwrap();
    panel.app().session.prefs.scale_strokes = true;
    start_drag(&mut panel, "selection", 80.0, 60.0);
    let (mut shown, mut quiet) = (vec![weight(&panel)], [0; 2]);
    for k in 1..=6 {
        let d = 12.0 + 20.0 * f64::from(k);
        pointer(&mut panel, PointerKind::Drag, 80.0 + d, 60.0 + d);
        let runs = runs_in(&mut panel, 1);
        assert!(runs[Section::Appearance as usize] > 0, "step {k} runs the Appearance section");
        quiet = [quiet[0] + runs[Section::Align as usize], quiet[1] + runs[Section::QuickActions as usize]];
        shown.push(weight(&panel));
        let wanted = crate::panels::current_stroke(&panel.app()).map(|s| s.width).unwrap();
        let field = shown.last().cloned().flatten().unwrap();
        let number: f64 = field.trim_end_matches(" pt").parse().unwrap();
        assert!((number - wanted).abs() < 0.01, "step {k}: the field shows {field:?} for a weight of {wanted}");
    }
    let steps = shown.len();
    shown.dedup();
    assert_eq!(shown.len(), steps, "every step shows another weight: {shown:?}");
    assert_eq!(quiet, [0; 2], "the Align and Quick Actions sections replay");
}

/// A drag of a corner widget shows the corner radius at each move.
#[test]
fn a_corner_drag_shows_the_radius_at_each_move() {
    let mut panel = one_rectangle();
    panel.app().select_tool("directSelection");
    runs_in(&mut panel, 10);
    let radius = |panel: &Panel| panel.value_role("Corner Radius", Role::SPIN_BUTTON);
    let sharp = radius(&panel);
    assert!(sharp.is_some(), "the panel shows the radius");
    pointer(&mut panel, PointerKind::Down, 70.0, 50.0);
    let mut shown = vec![sharp];
    for d in [4.0, 7.0, 10.0] {
        pointer(&mut panel, PointerKind::Drag, 70.0 - d, 50.0 - d);
        assert!(panel.app().session.interaction_joined_by_tool(), "the corner drag previews its edit");
        runs_in(&mut panel, 1);
        shown.push(radius(&panel));
    }
    let steps = shown.len();
    shown.dedup();
    assert_eq!(shown.len(), steps, "every move shows another radius: {shown:?}");
}

/// A scale drag on a handle of point type shows its scaled Font Size at each step.
#[test]
fn a_scale_of_point_type_shows_its_font_size_at_each_step() {
    let mut app = new_app();
    let text = app.run("text.create", json!({"x": 40, "y": 140, "text": "HHHH", "size": 36})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    let mut panel = docked(app);
    panel.app().select_tool("selection");
    let corner = panel.app().selection_box().unwrap().reference_point(8);
    start_drag(&mut panel, "selection", corner.x, corner.y);
    let size = |panel: &Panel| panel.value("Font size");
    let mut shown = vec![size(&panel)];
    for k in 1..=4 {
        let d = 12.0 + 15.0 * f64::from(k);
        pointer(&mut panel, PointerKind::Drag, corner.x + d, corner.y + d);
        runs_in(&mut panel, 1);
        shown.push(size(&panel));
    }
    let steps = shown.len();
    shown.dedup();
    assert_eq!(shown.len(), steps, "every step shows another size: {shown:?}");
}

/// The pointer over an Align button runs the Align section and no other.
#[test]
fn the_pointer_over_an_align_button_runs_the_align_section_alone() {
    let mut panel = two_rectangles();
    panel.hover("Horizontal Align Left");
    let runs = runs_in(&mut panel, 10);
    eprintln!("perf hover=10 runs={runs:?}");
    assert!(runs[Section::Align as usize] > 0, "the pointer runs the Align section: {runs:?}");
    assert_eq!(runs[Section::Transform as usize], 0, "no frame runs the Transform section");
    assert_eq!(runs.iter().sum::<u64>(), runs[Section::Align as usize], "no frame runs another section: {runs:?}");
}

/// A change of the fonts' inputs that another thread makes while the sections' runs are counted runs none of them: it
/// waits until the panel is dropped. The Transform section's inputs hold those of the fonts. It runs in a process of its
/// own ([`crate::testing::in_own_process`]): the Language packs are the whole process's.
#[test]
fn a_font_change_on_another_thread_waits_for_the_counted_panel() {
    if !crate::testing::in_own_process("panels::properties::selection_sections::tests::a_font_change_on_another_thread_waits_for_the_counted_panel") {
        return;
    }
    use vectorcraft_text::{FontDb, test_fonts};
    let mut panel = one_rectangle();
    let before = vectorcraft_text::layout_inputs();
    let changing = std::thread::spawn(|| vectorcraft_text::hyphen::change_language_packs(|| ()));
    let asked = || test_fonts::font_change_asked(changing.thread().id()) || changing.is_finished();
    vectorcraft_testkit::wait_until("the thread to ask for its change", asked);
    // A thread's first guard waits for a change that can start, so a change the panel did not hold back has ended here.
    let guard = test_fonts::steady_fonts(FontDb::global());
    let runs = runs_in(&mut panel, 5);
    drop(guard);
    drop(panel);
    changing.join().unwrap();
    assert_eq!(runs, [0; 5], "the change waits, and every section replays");
    assert_ne!(vectorcraft_text::layout_inputs(), before, "the change is made once the panel is dropped");
}

/// The menu of More Align options sets how Align measures objects: each row shows whether its preference is on and turns
/// it on. The rows are the Align panel's, with their names and preferences.
#[test]
fn more_align_options_sets_how_align_measures() {
    let mut panel = one_rectangle();
    let open = |panel: &mut Panel, submenu: bool| {
        panel.click("More Align options");
        if submenu {
            panel.click_menu_item("Align to Glyph Bounds");
        }
        panel.frame();
    };
    let on = |panel: &Panel| {
        let app = panel.app();
        let prefs = &app.session.prefs;
        [prefs.use_preview_bounds, prefs.align_optical_centers, prefs.align_glyph_bounds_point, prefs.align_glyph_bounds_area]
    };
    let mut expected = [false; 4];
    assert_eq!(on(&panel), expected, "off by default");
    let rows = [("Use Preview Bounds", false), ("Align by Optical Center", false), ("Point Text", true), ("Area Text", true)];
    for (i, (row, submenu)) in rows.into_iter().enumerate() {
        open(&mut panel, submenu);
        assert_eq!(panel.toggled_role(row, Role::MENU_ITEM_CHECK_BOX), Some(Mixed::Same(false)), "{row} is off");
        panel.click_menu_item(row);
        expected[i] = true;
        assert_eq!(on(&panel), expected, "{row} turns its preference on");
        panel.frame();
        open(&mut panel, submenu);
        assert_eq!(panel.toggled_role(row, Role::MENU_ITEM_CHECK_BOX), Some(Mixed::Same(true)), "{row} is checked");
        for _ in 0..=usize::from(submenu) {
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        }
        panel.frame();
        assert!(!panel.shows("Use Preview Bounds"), "the menu closes");
    }
}

/// Show Panel in the menu of More Align options shows the Align panel, which has the rest of the Align controls, and
/// leaves it shown when its flyout is open or it already floats. A panel closed with its tab group comes back with it.
#[test]
fn more_align_options_shows_the_align_panel() {
    let mut panel = one_rectangle();
    panel.app().run("window.workspace", json!({"name": "Layout"})).unwrap();
    panel.app().ui.open_panel = None;
    panel.frame();
    assert!(!crate::panel_docking::visible(&panel.app(), "align"), "its flyout is closed");
    let show = |panel: &mut Panel| {
        panel.click("More Align options");
        panel.click_menu_item("Show Panel");
        panel.frame();
        let app = panel.app();
        assert!(crate::panel_docking::visible(&app, "align"), "{}", app.ui.status);
    };
    for _ in 0..2 {
        show(&mut panel);
        assert_eq!(panel.app().ui.open_panel.as_deref(), Some("align"), "its flyout is open");
    }
    // Closed with its tab group, it comes back with the group's other tabs.
    crate::panel_docking::hide_group(&mut panel.app(), "align").unwrap();
    let group = panel.app().ui.docking_hidden_groups.last().cloned().unwrap();
    assert!(group.len() > 1, "Align shares its group: {group:?}");
    assert_eq!(group.iter().find(|id| crate::panel_docking::open(&panel.app().ui, id)), None, "the group is closed");
    show(&mut panel);
    assert_eq!(group.iter().find(|id| !crate::panel_docking::open(&panel.app().ui, id)), None, "the whole group is back");
    panel.app().run("window.panel.float", json!({"panel": "align"})).unwrap();
    panel.frame();
    show(&mut panel);
}

/// A change made outside the sections shows in them: an opacity and a weight set by a command, undone and redone,
/// and selections of more artwork.
#[test]
fn outside_changes_and_undo_show_in_the_sections() {
    let mut panel = one_rectangle();
    let opacity = |panel: &Panel| panel.value_role("Opacity", Role::SPIN_BUTTON);
    let before = (opacity(&panel), weight(&panel));
    panel.app().run("object.setProps", json!({"opacity": 40})).unwrap();
    panel.app().run("stroke.set", json!({"weight": 7})).unwrap();
    runs_in(&mut panel, 2);
    let after = (opacity(&panel), weight(&panel));
    assert!(after.0.as_deref().is_some_and(|v| v.starts_with("40")), "the field shows the new opacity: {after:?}");
    assert!(after.1.as_deref().is_some_and(|v| v.starts_with('7')), "the field shows the new weight: {after:?}");
    for _ in 0..2 {
        panel.app().run("edit.undo", json!({})).unwrap();
    }
    runs_in(&mut panel, 2);
    assert_eq!((opacity(&panel), weight(&panel)), before, "Undo shows the old values");
    for _ in 0..2 {
        panel.app().run("edit.redo", json!({})).unwrap();
    }
    runs_in(&mut panel, 2);
    assert_eq!((opacity(&panel), weight(&panel)), after, "Redo shows the new values");
    assert!(!panel.shows("Group"), "one rectangle offers no Group");
    panel.app().run("shape.rectangle", json!({"x": 200, "y": 20, "width": 40, "height": 40})).unwrap();
    panel.app().run("select.all", json!({})).unwrap();
    let runs = runs_in(&mut panel, 2);
    assert!(panel.shows("Group"), "two rectangles offer Group");
    assert!(runs[Section::Pathfinder as usize] > 0, "a second shape to combine runs the Pathfinder section: {runs:?}");
    panel.app().run("shape.rectangle", json!({"x": 300, "y": 20, "width": 40, "height": 40})).unwrap();
    panel.app().run("select.all", json!({})).unwrap();
    let runs = runs_in(&mut panel, 1);
    // No operation needs more than two shapes, so the section counts no further and stays as drawn.
    assert_eq!(runs[Section::Pathfinder as usize], 0, "a third shape changes nothing in the Pathfinder section: {runs:?}");
}

/// A new interface theme runs every section.
#[test]
fn a_theme_change_runs_every_section() {
    let mut panel = two_rectangles();
    let brightness = panel.app().session.prefs.ui_brightness.clone();
    let other = if brightness == "light" { "dark" } else { "light" };
    panel.app().session.prefs.ui_brightness = other.into();
    let runs = runs_in(&mut panel, 2);
    assert_eq!(runs.map(|n| n > 0), [true; 5], "every section draws in the new theme: {runs:?}");
}

/// A new interface language shows in every section. It runs in a process of its own ([`crate::testing::in_own_process`]):
/// the interface language is the whole process's.
#[test]
fn a_language_change_shows_in_every_section() {
    if !crate::testing::in_own_process("panels::properties::selection_sections::tests::a_language_change_shows_in_every_section") {
        return;
    }
    let mut panel = two_rectangles();
    let de = crate::i18n::Lang::from_code("de").expect("de registered");
    crate::i18n::set_current(de);
    runs_in(&mut panel, 3);
    let texts = panel.texts();
    for heading in ["Transform", "Appearance", "Align", "Pathfinder", "Quick Actions"] {
        let wanted = crate::i18n::tr(de, heading);
        assert!(texts.iter().any(|(text, _)| text == wanted), "the {heading} section shows {wanted:?}: {texts:?}");
    }
}

/// The name of a plug-in effect beside the fx button follows the plug-in: once a version with another name is installed,
/// the section shows that name. It runs in a process of its own ([`crate::testing::in_own_process`]): the plug-ins are
/// the whole process's.
#[test]
fn a_renamed_plug_in_shows_in_the_appearance_section() {
    if !crate::testing::in_own_process("panels::properties::selection_sections::tests::a_renamed_plug_in_shows_in_the_appearance_section") {
        return;
    }
    use vectorcraft_plugins::wat as tpl;
    let id = "test.properties.hatch";
    let module = |name: &str| {
        let manifest = format!(r#"{{"id":"{id}","name":"{name}","version":"1","kind":"effect","params":{{}}}}"#);
        wat::parse_str(tpl::module(&manifest, tpl::ECHO, "", 1)).unwrap()
    };
    let mut app = new_app();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module("Cross Hatch"))})).unwrap();
    let rectangle = rectangle(&mut app);
    app.run("select.set", json!({"ids": [rectangle]})).unwrap();
    app.run("effect.apply", json!({"effect": format!("plugin.{id}")})).unwrap();
    let mut panel = docked(app);
    let shows = |panel: &Panel, name: &str| panel.texts().iter().any(|(text, _)| text == name);
    assert!(shows(&panel, "Cross Hatch"), "the effect row shows the plug-in's name: {:?}", panel.texts());
    vectorcraft_plugins::registry::install_bytes(&module("Weave")).unwrap();
    runs_in(&mut panel, 2);
    assert!(shows(&panel, "Weave"), "the row shows the new name: {:?}", panel.texts());
    assert!(!shows(&panel, "Cross Hatch"), "the row no longer shows the old name");
}

/// After each of a long series of changes in a mixed order, the replayed sections show what a fresh run shows: with the
/// replay audit on, a section that would replay runs too, and the audit panics at the first difference.
#[test]
fn replayed_sections_show_what_fresh_runs_do_after_mixed_changes() {
    let mut panel = two_rectangles();
    panel.room(egui::vec2(290.0, 1600.0));
    runs_in(&mut panel, 10);
    craft::ui::testing::audit_replays(panel.ctx(), true);
    // A fixed sequence, so that a failure repeats (a linear congruential generator).
    let mut seed = 0x2545_f491_u32;
    let mut pick = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % n
    };
    let mut audited = [0; 5];
    for step in 0..80 {
        let (change, on, n) = (pick(12), pick(2) == 1, pick(3));
        eprintln!("step {step}: change {change} {on} {n}");
        {
            let mut app = panel.app();
            match change {
                0 => app.select_tool(["selection", "directSelection", "width"][n]),
                1 => drop(app.run("paint.setFill", json!({"color": (["#20c040", "#c02080", "#3050f0"][n])})).unwrap()),
                2 => drop(app.run("stroke.set", json!({"weight": (n + 1)})).unwrap()),
                3 if on => drop(app.run("select.all", json!({})).unwrap()),
                3 => {
                    let last = app.session.active().and_then(|st| st.selection.objects.last().copied()).unwrap();
                    app.run("select.set", json!({"ids": [last.0]})).unwrap();
                }
                4 => drop(app.run("prefs.set", json!({"key": "unitsGeneral", "value": (["points", "millimeters", "inches"][n])})).unwrap()),
                5..=7 => drop(app.run("object.setProps", json!({"opacity": (40 + 20 * n)})).unwrap()),
                8 => drop(app.run("object.move", json!({"dx": (n + 1), "dy": 2})).unwrap()),
                9 => app.session.prefs.ui_brightness = ["dark", "light", "mediumDark"][n].into(),
                10 => drop(app.run("effect.apply", json!({"effect": "stylize.dropShadow"})).unwrap()),
                _ => drop(app.run("edit.duplicate", json!({})).unwrap()),
            }
        }
        audited = sum(audited, runs_in(&mut panel, 4));
        // Some of the opacity edits are undone, and some of those redone.
        let history: &[&str] = match change {
            6 => &["edit.undo"],
            7 => &["edit.undo", "edit.redo"],
            _ => &[],
        };
        for id in history {
            panel.app().run(id, json!({})).unwrap();
            audited = sum(audited, runs_in(&mut panel, 4));
        }
    }
    craft::ui::testing::audit_replays(panel.ctx(), false);
    assert_eq!(audited.map(|n| n > 0), [true; 5], "the audit ran every section: {audited:?}");
}

/// What the panel over two rectangles shows: its texts with their places, its controls with their names, values and
/// automation keys, and the stops that Tab visits from the X field.
fn shown(direct: bool) -> (Vec<(String, egui::Rect)>, Vec<String>, Vec<String>) {
    show_directly(direct);
    let mut panel = two_rectangles();
    let (texts, controls) = (panel.texts(), panel.control_list());
    panel.focus("X position");
    let mut stops = vec![panel.focus_stop()];
    for _ in 0..40 {
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        stops.push(panel.focus_stop());
    }
    show_directly(false);
    (texts, controls, stops)
}

/// The sections in their `MemoView`s land where sections shown directly do, with the same controls, names, values,
/// automation keys and Tab order.
#[test]
fn memoized_sections_show_what_direct_ones_do() {
    let (direct, memoized) = (shown(true), shown(false));
    for heading in ["Transform", "Appearance", "Align", "Pathfinder", "Quick Actions"] {
        assert!(direct.0.iter().any(|(text, _)| text == heading), "the panel shows {heading:?}: {:?}", direct.0);
    }
    assert!(direct.2.iter().any(|stop| stop.contains("Opacity")), "Tab reaches the Opacity field: {:?}", direct.2);
    assert_eq!(memoized.0, direct.0, "the texts and their places");
    assert_eq!(memoized.1, direct.1, "the controls");
    assert_eq!(memoized.2, direct.2, "the Tab order");
}
