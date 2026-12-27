use std::cell::{RefCell, RefMut};
use std::rc::Rc;
use std::sync::Arc;

use craft::behavior::Mixed;
use craft::ui::runtime::access::Role;
use craft::ui::testing::{Fixture, Target};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::i18n::LangExt;

include!("../tests/support/chrome/tests.rs");

/// Draws part of the window's chrome over the app.
type Draw = Box<dyn FnMut(&mut crate::VectorcraftApp, &mut egui::Ui)>;

/// The app with part of its chrome shown in a framework fixture. Every frame runs on the fixture's one context, so a
/// press and its release, or a hover and its tooltip, reach the same widgets. The part shown can change between
/// frames ([`Shown::draw`]), as the window shows the tabs, the bars and Properties side by side. The commands the
/// frames fire run as the window runs them.
struct Shown {
    fixture: Fixture,
    app: Rc<RefCell<crate::VectorcraftApp>>,
    draw: Rc<RefCell<Draw>>,
}

impl Shown {
    /// `draw` over `app` in a room of size `room`; no frame has run yet.
    fn new(app: crate::VectorcraftApp, room: egui::Vec2, draw: impl FnMut(&mut crate::VectorcraftApp, &mut egui::Ui) + 'static) -> Self {
        let app = Rc::new(RefCell::new(app));
        let draw: Rc<RefCell<Draw>> = Rc::new(RefCell::new(Box::new(draw)));
        let (shown, drawn) = (Rc::clone(&app), Rc::clone(&draw));
        let mut fixture = Fixture::new(move |ui| {
            let mut draw = drawn.borrow_mut();
            (*draw)(&mut shown.borrow_mut(), ui);
        });
        fixture.room(room);
        // The fixture's context is the app's window, as a host's is.
        app.borrow_mut().ui_ctx = Some(fixture.ctx().clone());
        Shown { fixture, app, draw }
    }

    /// The app. Drop the borrow before the next frame: the frames borrow the app to draw.
    fn app(&self) -> RefMut<'_, crate::VectorcraftApp> {
        self.app.borrow_mut()
    }

    /// Shows `draw` from the next frame on.
    fn draw(&mut self, draw: impl FnMut(&mut crate::VectorcraftApp, &mut egui::Ui) + 'static) -> &mut Self {
        *self.draw.borrow_mut() = Box::new(draw);
        self
    }

    /// One frame of the canvas, as the window draws it beside the chrome: a fit or zoom a command asked for waits for
    /// the canvas (a view request, canvas-w10 note 3). Then the status bar again, and the view keeps the rect the test
    /// gave it.
    fn canvas_pass(&mut self) -> &mut Self {
        let rect = self.app().view().map(|v| v.rect);
        self.draw(crate::canvas::show).frame(vec![]);
        if let Some(rect) = rect {
            let mut app = self.app();
            if let Some(view) = app.view_mut() {
                view.rect = rect;
            }
        }
        self.draw(status_bar_and_readouts)
    }

    /// The room every following frame shows the chrome in.
    fn room(&mut self, room: egui::Vec2) -> &mut Self {
        self.fixture.room(room);
        self
    }

    /// One frame with `events`, then the commands it fired.
    fn frame(&mut self, events: Vec<egui::Event>) -> &mut Self {
        self.run_fired();
        self.fixture.frame(events);
        self.run_fired();
        self
    }

    /// Frames with no events until the chrome is at rest, then the commands they fired.
    fn settle(&mut self) -> &mut Self {
        self.run_fired();
        self.fixture.settle();
        self.run_fired();
        self
    }

    /// Runs the commands the frames since the last call fired, as the window runs them, and gives the fixture the
    /// app's input for the next frame.
    fn run_fired(&mut self) {
        crate::testing::fixture_input(&mut self.app.borrow_mut(), &mut self.fixture);
    }

    /// Moves the fixture's clock on by `seconds` before the next frame.
    fn advance(&mut self, seconds: f64) -> &mut Self {
        self.fixture.advance(seconds);
        self
    }

    /// The control named `label` in the latest frame.
    fn find(&self, label: &str) -> Option<Target> {
        self.fixture.by_label(label)
    }

    /// A fresh frame, then the control named `label`.
    fn named(&mut self, label: &str) -> Target {
        self.frame(Vec::new());
        self.find(label).unwrap_or_else(|| panic!("no {label:?} in {:?}", self.names()))
    }

    /// The named control in the window's title bar. The Tools panel can have a control with the same name.
    fn app_bar_control(&self, prefix: &str) -> Option<Target> {
        let tree = self.fixture.tree();
        let ctx = self.fixture.ctx();
        let window = ctx.content_rect();
        let title_height = craft::ui::runtime::env::Env::of_root(ctx).tokens.size.bar.title;
        let title_bar = egui::Rect::from_min_size(window.min, egui::vec2(window.width(), title_height));
        tree.keys()
            .into_iter()
            .filter(|key| tree.role_of(*key) != Some(Role::LABEL) && tree.name_of(*key).is_some_and(|name| name.starts_with(prefix)))
            .filter_map(|key| self.fixture.target(key))
            .find(|target| title_bar.contains(target.rect.center()))
    }

    /// The menu row named `label` in the latest frame. A title bar button can have the same name.
    fn menu_item(&self, label: &str) -> Option<Target> {
        let tree = self.fixture.tree();
        self.fixture.by_role(Role::MENU_ITEM).into_iter().find(|row| tree.name_of(row.node) == Some(label))
    }

    /// The names the latest frame gives screen readers.
    fn names(&self) -> Vec<String> {
        let tree = self.fixture.tree();
        tree.keys().into_iter().filter_map(|key| tree.name_of(key)).map(str::to_owned).collect()
    }

    /// Whether the latest frame names or paints `text`.
    fn shows(&self, text: &str) -> bool {
        self.find(text).is_some() || self.fixture.texts().iter().any(|t| t.text == text)
    }

    /// The latest frame's AccessKit tree.
    fn tree(&self) -> &craft::ui::runtime::egui::access::AccessTree {
        self.fixture.tree()
    }

    /// The texts the latest frame painted, with where each lies.
    fn texts(&self) -> Vec<StatusText> {
        self.fixture.texts().iter().map(|t| StatusText { text: t.text.clone(), at: t.rect.min, bounds: t.rect }).collect()
    }

    /// Clicks the control named `label`.
    fn click(&mut self, label: &str) -> &mut Self {
        let target = self.named(label);
        self.click_on(&target)
    }

    /// Clicks `target`.
    fn click_on(&mut self, target: &Target) -> &mut Self {
        self.fixture.click(target);
        self.run_fired();
        self
    }

    /// Clicks at `at`, where no control needs to be.
    fn click_at(&mut self, at: egui::Pos2) -> &mut Self {
        self.fixture.click_at(at);
        self.run_fired();
        self
    }

    /// Presses at `from`, moves by `by` and releases.
    fn drag_at(&mut self, from: egui::Pos2, by: egui::Vec2) -> &mut Self {
        self.fixture.drag_at(from, by);
        self.run_fired();
        self
    }

    /// A press and release of `key`.
    fn key(&mut self, key: egui::Key) -> &mut Self {
        self.fixture.key(key, egui::Modifiers::NONE);
        self.run_fired();
        self
    }

    /// Where the pointer is.
    fn pointer(&self) -> Option<egui::Pos2> {
        self.fixture.ctx().input(|i| i.pointer.hover_pos())
    }

    /// Whether the node of `target` is checked.
    fn checked(&self, target: &Target) -> bool {
        self.tree().toggled_of(target.node) == Some(Mixed::Same(true))
    }
}

/// #8687: the framework buttons and the shared menu run the existing commands, retain their live accessible
/// state, and leave the document, selection, history, tool, view and unconfirmed pixel options untouched.
#[test]
fn review_8687_status_snapping_uses_existing_commands_and_accessible_state() {
    let mut bar = status_readout_app();
    bar.room(egui::vec2(2200.0, 300.0));
    let (document, selection, history, tool, camera) = {
        let mut app = bar.app();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 30})).unwrap();
        app.ui.view.smart_guides = false;
        app.ui.view.snap_to_point = false;
        app.ui.view.snap_to_grid = false;
        app.ui.view.snap_to_pixel = false;
        app.ui.view.snap_to_glyph = false;
        app.run("prefs.set", json!({"key": "alignmentGuides", "value": true})).unwrap();
        let st = app.session.active().unwrap();
        (
            json!(st.doc.as_ref()),
            st.selection.clone(),
            (st.history.undo.len(), st.history.redo.len()),
            app.session.tool_id().to_owned(),
            app.view().map(|v| (v.zoom, v.rotation)),
        )
    };
    for (name, command) in [("Smart Guides", "view.smartGuides"), ("Snap to Point", "view.snapToPoint"), ("Snap to Grid", "view.snapToGrid")] {
        let button = bar.settle().named(name);
        assert_eq!(bar.tree().role_of(button.node), Some(Role::BUTTON));
        // Native IconButton exposes its active state as pressed/toggled through its BUTTON role.
        assert_eq!(bar.tree().toggled_of(button.node), Some(Mixed::Same(false)));
        let before = bar.app().run_count;
        bar.click_on(&button).settle();
        assert_eq!(bar.app().run_count, before + 1, "direct {name} uses the existing command entry");
        assert_eq!(crate::menus::checked(&bar.app(), command, &json!({})), Some(true));
        let button = bar.named(name);
        assert_eq!(bar.tree().toggled_of(button.node), Some(Mixed::Same(true)));
        crate::menus::invoke(&mut bar.app(), command, json!({}));
        let button = bar.settle().named(name);
        assert_eq!(bar.tree().toggled_of(button.node), Some(Mixed::Same(false)), "reverse commands refresh the live button");
    }
    for (menu, name, command) in [
        ("Smart Guides Options", "Smart Guides", "view.smartGuides"),
        ("Snapping", "Snap to Point", "view.snapToPoint"),
        ("Snapping", "Snap to Grid", "view.snapToGrid"),
        ("Snapping", "Snap to Pixel", "view.snapToPixel"),
        ("Snapping", "Snap to Glyph", "view.snapToGlyph"),
    ] {
        bar.click(menu).settle();
        // The menu follows the direct buttons in the tree; select the checked menu row by role.
        let row = review_8687_menu_row(&bar, name);
        assert!(!bar.checked(&row));
        let before = bar.app().run_count;
        bar.click_on(&row).settle();
        assert_eq!(bar.app().run_count, before + 1, "menu {name} uses the existing command entry");
        assert_eq!(crate::menus::checked(&bar.app(), command, &json!({})), Some(true));
        bar.key(egui::Key::Escape);
        crate::menus::invoke(&mut bar.app(), command, json!({}));
        bar.settle().click(menu).settle();
        assert!(!bar.checked(&review_8687_menu_row(&bar, name)), "menu rereads external command state");
        bar.key(egui::Key::Escape);
    }
    bar.click("Snapping").settle();
    let preferences = {
        let app = bar.app();
        [("Snap to Tangent", app.session.prefs.snap_tangent), ("Snap to Perpendicular", app.session.prefs.snap_perpendicular)]
    };
    for (name, on) in preferences {
        assert_eq!(bar.checked(&review_8687_menu_row(&bar, name)), on);
    }
    bar.key(egui::Key::Escape).click("Smart Guides Options").settle();
    let row = review_8687_menu_row(&bar, "Alignment Guides");
    assert!(bar.checked(&row));
    bar.click_on(&row).settle();
    assert!(!bar.app().session.prefs.alignment_guides);
    bar.key(egui::Key::Escape).click("Snapping").settle();
    let pixel = bar.app().session.prefs.pixel_snap;
    bar.click(tl!("Pixel Snapping Options…")).settle();
    {
        let app = bar.app();
        let dialogs = app.dialogs().expect("the native dialog host");
        let id = craft::ui::dialog::dialog_id(crate::dialogs::pixel_snap_options::KIND);
        dialogs.with(|host| {
            let dialog = host.open_dialogs().into_iter().find(|dialog| dialog.id == id).expect("the existing Pixel Snapping Options dialog");
            assert_eq!(dialog.key.as_deref(), Some(crate::dialogs::pixel_snap_options::KIND));
            assert_eq!(dialog.fields, Some(json!({"drawing": pixel.drawing, "moving": pixel.moving, "scaling": pixel.scaling})));
            assert!(host.cancel_by_id(bar.fixture.ctx(), id));
            assert!(!host.open_dialogs().iter().any(|dialog| dialog.id == id));
        });
        assert_eq!(app.session.prefs.pixel_snap, pixel, "closing without OK changes no option");
        let st = app.session.active().unwrap();
        assert_eq!(json!(st.doc.as_ref()), document);
        assert_eq!(st.selection, selection);
        assert_eq!((st.history.undo.len(), st.history.redo.len()), history);
        assert_eq!(app.session.tool_id(), tool);
        assert_eq!(app.view().map(|v| (v.zoom, v.rotation)), camera);
    }
    bar.settle().click("Snapping").settle();
    bar.click(tl!("Snap to Glyph Options…")).settle();
    let app = bar.app();
    let glyph = app
        .dialogs()
        .expect("the native dialog host")
        .with(|host| host.open_dialogs().into_iter().find(|dialog| dialog.key.as_deref() == Some(crate::dialogs::glyph_snap_options::KIND)));
    assert_eq!(glyph.expect("the Snap to Glyph Options dialog").fields, Some(json!(app.session.prefs.glyph_snap)));
}

fn review_8687_menu_row(bar: &Shown, name: &str) -> Target {
    let tree = bar.tree();
    let rows: Vec<_> = tree
        .keys()
        .into_iter()
        .filter(|key| tree.role_of(*key) == Some(Role::MENU_ITEM_CHECK_BOX))
        .filter(|key| tree.name_of(*key) == Some(name) && tree.toggled_of(*key).is_some())
        .collect();
    assert_eq!(rows.len(), 1, "one live checked menu row named {name}");
    bar.fixture.target(rows[0]).unwrap()
}

/// #8687: fit ranks replace raw pixel reservations. The direct group leaves whole, then the Smart Guides menu, then the
/// Snapping menu, while the navigation, info, message and higher-priority readouts keep their places and controls stay
/// in the bar.
#[test]
fn review_8687_status_snapping_fits_full_menu_and_omitted_real_frames() {
    let mut bar = status_readout_app();
    bar.app().hover_doc = Some(craft_geom::Point::new(7.0, 5.0));
    let mut stages = Vec::new();
    let (mut message_origin, mut info_origin) = (None, None);
    for width in (400..=2200).rev().step_by(10).map(|w| w as f32) {
        bar.room(egui::vec2(width, 300.0)).settle();
        let direct: Vec<_> = ["Smart Guides", "Snap to Point", "Snap to Grid"].into_iter().filter_map(|name| bar.find(name)).collect();
        let menu = bar.find("Snapping");
        let guides = bar.find("Smart Guides Options");
        assert!(direct.is_empty() || direct.len() == 3, "the direct group remains whole at {width}");
        let stage = if !direct.is_empty() {
            3
        } else if guides.is_some() {
            2
        } else if menu.is_some() {
            1
        } else {
            0
        };
        assert!(stage != 3 || guides.is_some(), "the toggles leave before the Smart Guides menu at {width}");
        assert!(stage < 2 || menu.is_some(), "the Smart Guides menu leaves before Snapping at {width}");
        if let Some(previous) = stages.last() {
            assert!(stage <= *previous, "controls cannot return as the bar narrows");
        }
        if stages.last() != Some(&stage) {
            stages.push(stage);
        }
        let texts = bar.texts();
        let message = status_text(&texts, "Saved recovery data");
        let info = status_text(&texts, "Selection");
        let controls_band = bar.find("Zoom").unwrap().rect.union(bar.find("Rotation").unwrap().rect);
        assert!(message.bounds.left() >= info.bounds.right());
        for (origin, at) in [(&mut message_origin, message.at), (&mut info_origin, info.at)] {
            if let Some(first) = *origin {
                assert_eq!(at, first, "snapping cannot displace core status content");
            } else {
                *origin = Some(at);
            }
        }
        for name in ["Zoom", "Rotation", "First Artboard", "Previous Artboard", "Next Artboard", "Last Artboard"] {
            assert!(bar.find(name).is_some(), "{name} remains at {width}");
        }
        let mut rects = Vec::new();
        for target in direct.into_iter().chain(guides).chain(menu) {
            let rect = target.rect;
            assert!(rect.left() >= info.bounds.right() && rect.right() <= width);
            assert!(rect.top() >= controls_band.top() && rect.bottom() <= controls_band.bottom(), "closed controls stay in the status bar's row");
            assert!(!rect.intersects(message.bounds), "controls leave the message its own rectangle");
            assert!(rects.iter().all(|old: &egui::Rect| !old.intersects(rect)), "controls do not overlap");
            rects.push(rect);
        }
        for field in texts.iter().filter(|t| t.text.starts_with("X:") || t.text.starts_with("Y:") || t.text.starts_with("render")) {
            assert!(field.bounds.left() >= info.bounds.right());
            assert!(!field.bounds.intersects(message.bounds));
            assert!(rects.iter().all(|r| !r.intersects(field.bounds)));
        }
        if stage == 0 {
            break;
        }
    }
    assert_eq!(stages, [3, 2, 1, 0], "real frames reach full, both menus, Snapping alone, then omitted");
}

/// A tab dropped on the strip lands at an index among all the open documents: the documents without a tab (the
/// floating ones) keep their places in the documents' order, and a document with two views moves as one (#5663).
#[test]
fn a_drop_counts_the_documents_the_strip_does_not_show() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    for _ in 0..6 {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    }
    for index in [1, 3, 4] {
        app.run("window.arrange.floatInWindow", json!({ "index": index })).unwrap();
    }
    let docked = |app: &crate::VectorcraftApp| crate::doc_windows::docked_windows(app);
    assert_eq!(docked(&app).iter().map(|w| w.0).collect::<Vec<_>>(), [0, 2, 5], "documents 1, 3 and 4 float");
    let dropped = |from: usize, before: Option<usize>| {
        let before = before.map(|d| docked(&app).into_iter().find(|w| w.0 == d).unwrap_or_else(|| panic!("document {d} has a tab")));
        super::tabs::reorder_target(&app, from, before)
    };
    assert_eq!(dropped(0, None), 5, "after the last tab: last, as 0 leaves its place");
    assert_eq!(dropped(0, Some(5)), 4, "before document 5: just before it once 0 has left its place");
    assert_eq!(dropped(5, Some(0)), 0, "before document 0: first");
    assert_eq!(dropped(5, Some(2)), 2, "before document 2: the floating document 1 stays before it");
    assert_eq!(dropped(2, None), 5, "after the last tab");
    // Document 1 has two views, side by side on the strip.
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    for _ in 0..3 {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    }
    crate::doc_windows::show_window(&mut app, (1, 1));
    app.run("window.newWindow", json!({})).unwrap();
    let views: Vec<_> = docked(&app).into_iter().filter(|w| w.0 == 1).collect();
    assert_eq!(views.len(), 2, "document 1 has two tabs");
    let first = docked(&app).into_iter().find(|w| w.0 == 0);
    assert_eq!(super::tabs::reorder_target(&app, 1, first), 0, "both views' document goes first");
    for view in views {
        assert_eq!(super::tabs::reorder_target(&app, 2, Some(view)), 1, "before either of document 1's tabs: before the document");
    }
    let last = docked(&app).into_iter().find(|w| w.0 == 2);
    assert_eq!(super::tabs::reorder_target(&app, 0, last), 1, "past both of document 1's tabs: after the document");
}

/// `layers` without their ruler guides: the art.
fn art_of(layers: &[Arc<vectorcraft_doc::Node>]) -> Vec<vectorcraft_doc::Node> {
    layers
        .iter()
        .map(|l| {
            let mut l = vectorcraft_doc::Node::clone(l);
            l.strip_ruler_guides();
            l
        })
        .collect()
}

#[test]
fn hints_name_keys_as_the_menus_do() {
    // A drawn frame gives the window its keymap, which the Search Commands shortcut is read from.
    let mut app = crate::VectorcraftApp::new(Session::new(), crate::Services::default());
    crate::tests_synthetic::key_frame(&mut app, &crate::testing::ui_context(), vec![]);
    let text = |tool: &str| super::hint_segments(&app, tool).into_iter().map(|(s, _)| s).collect::<String>();
    for tool in vectorcraft_tools::catalog::all_tools().map(|t| t.id) {
        let hint = text(tool);
        assert!(!hint.contains("Option"), "{tool}: {hint}");
        assert!(cfg!(target_os = "macos") || !hint.contains("Cmd"), "{tool}: {hint}");
    }
    let pretty = crate::keymap::chord_text;
    assert!(text("selection").contains(&pretty("Alt+Drag")));
    assert!(text("rectangle").contains(&pretty("Alt+Drag")));
    assert!(text("zoom").contains(&pretty("Alt+Click")));
    assert!(text("rotate").contains(&pretty("Alt+Click")));
    assert!(text("eyedropper").contains(&pretty("Alt+Click")));
    assert!(text("perspectiveSelection").contains(&pretty("Alt+Drag")) && text("perspectiveSelection").contains("perpendicular"));
    // The place cursor is no tool of the catalog, so it has no hint of its own.
    assert!(text("place").contains(&pretty("Cmd+Shift+/")), "the Search Commands shortcut");
    if !cfg!(target_os = "macos") {
        assert!(text("zoom").contains("Alt+Click") && text("place").contains("Ctrl+Shift+/"));
    }
    // A modifier on its own is named as it is in a chord.
    let (alone, chord) = if cfg!(target_os = "macos") { ("⌘ while", "⌘A") } else { ("Ctrl while", "Ctrl+A") };
    assert_eq!(pretty("Cmd+A"), chord);
    assert!(text("freeTransform").contains(alone), "{}", text("freeTransform"));
    let (alone, chord) = if cfg!(target_os = "macos") { ("⌥ pressed", "⌥A") } else { ("Alt pressed", "Alt+A") };
    assert_eq!(pretty("Alt+A"), chord);
    assert!(text(vectorcraft_tools::quickpen::ID).contains(alone), "{}", text(vectorcraft_tools::quickpen::ID));
}

/// A tool of the catalog cannot ship without a hint: the help bar would show the generic Search Commands line for it.
#[test]
fn every_catalog_tool_has_a_hint_of_its_own() {
    let without: Vec<&str> = vectorcraft_tools::catalog::all_tools().map(|t| t.id).filter(|id| super::tool_hint(id, false).is_none()).collect();
    assert!(without.is_empty(), "tools without a hint in chrome/hints.rs: {without:?}");
    assert!(super::tool_hint("place", false).is_none(), "a tool outside the catalog has none");
}

/// The Rotate View tool's hint names its drag, Shift's step and both ways to reset the rotation, which
/// `tests::rotateview` and `toolbar::tests` run.
#[test]
fn the_rotate_view_hint_says_how_to_reset_the_rotation() {
    let hint: String = super::tool_hint("rotateView", false).unwrap().into_iter().map(|(s, _)| s).collect();
    assert!(hint.starts_with("Drag to turn the view") && hint.contains("in 15° steps"), "{hint}");
    assert!(hint.contains("Double-click the canvas or the tool to reset the rotation"), "{hint}");
}

/// As the window narrows, the app bar gives up its right-hand controls one at a time, each before the one after it:
/// Discord, the search and last the workspace switcher; each keeps its whole width until it goes. Whatever shows lies inside the window. Safe Mode's rows are in `tests/safe_mode.rs`, whose
/// process owns the Safe Mode switch.
#[test]
fn the_app_bar_gives_up_its_right_hand_controls_in_order() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let app = crate::VectorcraftApp::new(Session::new(), Default::default());
    // The bar is the shell's title bar, which only the whole window's frame draws.
    let mut bar = Shown::new(app, egui::vec2(1600.0, 600.0), |app, ui| app.ui(ui));
    // In the order the bar gives them up; the search's name goes on with its chord.
    let controls = ["Discord", "Search commands", "Choose a workspace"];
    let mut before: Option<Vec<bool>> = None;
    let mut search_widths = vec![];
    for width in (30..=160).rev().map(|w| w as f32 * 10.0) {
        bar.room(egui::vec2(width, 600.0));
        bar.frame(Vec::new()).frame(Vec::new());
        let shown: Vec<Option<Target>> = controls.iter().map(|c| bar.app_bar_control(c)).collect();
        for (control, target) in controls.iter().zip(&shown) {
            if let Some(t) = target {
                assert!(t.rect.left() >= 0.0 && t.rect.right() <= width, "{width}: {control} at {:?} lies inside the window", t.rect);
            }
        }
        let on: Vec<bool> = shown.iter().map(Option::is_some).collect();
        assert_eq!(on.len(), 3);
        assert!(width < 1600.0 || on.iter().all(|o| *o), "a wide bar shows every control: {on:?}");
        assert!(on.windows(2).all(|w| !w[0] || w[1]), "{width}: a control outlasted one the bar gives up after it: {on:?}");
        if let Some(before) = &before {
            assert!(on.iter().zip(before).all(|(now, was)| !now || *was), "{width}: a control came back as the window narrowed: {on:?}");
        }
        if let Some(search) = shown[1] {
            search_widths.push(search.rect.width());
        }
        before = Some(on);
    }
    let (widest, narrowest) = (search_widths.first().copied(), search_widths.last().copied());
    assert!(widest.zip(narrowest).is_some_and(|(w, n)| n >= w - 0.5), "the search keeps its width until it goes: {search_widths:?}");
}

#[test]
fn home_keeps_discord_and_leaves_secondary_community_links_to_help_and_about() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.ui.recent_files.push("/art/Recent sample.vectorcraft".to_owned());
    // Draw Home through the canvas in a room tall enough to show both Recent and Learn.
    let mut window = Shown::new(app, egui::vec2(1000.0, 2400.0), crate::canvas::show);
    window.fixture.os(craft::window::policy::Os::Windows);
    window.settle();
    for name in ["Welcome to VectorCraft", "New file", "Open", "Recent sample.vectorcraft", "Quick skill guide", "Join our Discord"] {
        assert!(window.shows(name), "Home keeps {name:?}");
    }
    for name in ["ArtCraft website", "VectorCraft on getartcraft.com", "Source code on GitHub"] {
        assert!(!window.shows(name), "Home no longer lists {name:?}");
    }

    // Mount the production title slot so its fitted bar can make the menu narrower than
    // its natural width. The same shell shows the About dialog after the menu fires.
    window
        .draw(|app, ui| {
            use craft::ui::{runtime::env::WindowKey, shell::AppShell};
            AppShell::new(WindowKey::main()).title_bar_if(true, |_| None, super::app_bar).show(ui, app);
        })
        .room(egui::vec2(1600.0, 1000.0))
        .settle();
    assert!(crate::menus::home_showing(&window.app()));
    let links = ["Join Our Discord", "ArtCraft Website", "VectorCraft on getartcraft.com", "VectorCraft on GitHub"];
    let help = window.app_bar_control("Help").expect("Help is visible in the wide Home bar");
    window.click_on(&help).settle();
    for name in links {
        assert!(window.find(name).is_some(), "wide Help exposes {name:?}");
    }
    assert!(window.menu_item("About VectorCraft").is_some());
    window.key(egui::Key::Escape).settle();

    // Keep the supported 800-point desktop window, and vary UI Scaling as the host does.
    let overflow = [1.0_f32, 1.25, 1.5, 1.75, 2.0]
        .into_iter()
        .find_map(|scale| {
            window.app().session.prefs.ui_scaling = f64::from(scale);
            window.fixture.ctx().set_zoom_factor(scale);
            let room = egui::vec2(800.0, 1000.0) / scale;
            window.fixture.window(room);
            window.settle();
            assert!((window.fixture.ctx().content_rect().width() - room.x).abs() < 0.5);
            if window.app_bar_control("Help").is_some() {
                return None;
            }
            window.app_bar_control("…").or_else(|| window.app_bar_control("Menu"))
        })
        .expect("Help moves into the overflow menu as Home narrows");
    window.click_on(&overflow).settle();
    let help = window.named("Help");
    window.frame(vec![egui::Event::PointerMoved(help.center())]).settle();
    for name in links {
        assert!(window.find(name).is_some(), "overflow Help exposes {name:?}");
    }
    let about = window.menu_item("About VectorCraft").expect("overflow Help lists About VectorCraft");
    window.click_on(&about);
    window.app().session.prefs.ui_scaling = 1.0;
    window.fixture.ctx().set_zoom_factor(1.0);
    window.room(egui::vec2(1600.0, 1000.0)).settle();
    for name in ["ArtCraft website", "VectorCraft on getartcraft.com", "Source code on GitHub"] {
        assert!(window.find(name).is_some(), "About exposes {name:?}");
    }

    let about = crate::credits::about_info(&mut window.app());
    assert_eq!(about.community.as_ref().map(|link| link.url.as_str()), Some("https://discord.gg/artcraft"));
    assert_eq!(
        about.links.iter().map(|link| link.url.as_str()).collect::<Vec<_>>(),
        ["https://getartcraft.com", "https://getartcraft.com/apps/vectorcraft", "https://github.com/storytold/vectorcraft"]
    );
}

/// A click on the title bar's Close caption button asks the window to close, and the close reaches the app's close guard
/// as an OS close does: with a modified document the window stays and the Unsaved Changes question shows.
#[test]
fn the_title_bars_close_button_closes_the_window() {
    use craft::window::policy::{Backend, Desktop, Frame, Os, Runtime, TitleBarPref, WindowKind, decide};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    // The window the desktop host opens on Windows: decorations off, and the title bar draws the caption buttons.
    let desktop = Desktop::detect(Backend::X11);
    let decision = decide(Os::Windows, Runtime::Native, Backend::X11, &desktop, WindowKind::Main, TitleBarPref::Integrated, None);
    assert!(matches!(decision.frame, Frame::Integrated(_)), "{:?}", decision.frame);
    let ctx = egui::Context::default();
    craft::ui::shell::embed::install(&ctx, craft::ui::testing::install_spec().frame(decision), &crate::ui_fonts()).expect("the runtime installs");
    craft::ui::testing::windows::set_os(&ctx, Os::Windows);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.add_document(vectorcraft_doc::Document::new(612.0, 792.0), None);
    app.sync_views();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    let room = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 600.0));
    let frame = |app: &mut crate::VectorcraftApp, events: Vec<egui::Event>| {
        let out = crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect: Some(room), events, ..Default::default() });
        out.viewport_output.get(&egui::ViewportId::ROOT).is_some_and(|root| root.commands.contains(&egui::ViewportCommand::Close))
    };
    // The Close button sits at the bar's right end, flush with the window's top right corner.
    let at = egui::pos2(room.right() - 4.0, 4.0);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let mut closed = false;
    for events in [vec![], vec![], vec![egui::Event::PointerMoved(at)]] {
        closed |= frame(&mut app, events);
    }
    assert!(!closed, "no close before the click");
    for events in [vec![button(true)], vec![button(false)], vec![]] {
        closed |= frame(&mut app, events);
    }
    assert!(closed, "the Close caption button asks the main window to close");
    // The host answers the close with the window's close event, which `embed::logic` takes to the app's close guard.
    let mut raw = egui::RawInput { screen_rect: Some(room), ..Default::default() };
    raw.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    let mut decision = None;
    ctx.run_ui(raw, |ui| {
        app.ui(ui);
        craft::ui::shell::embed::logic(ui.ctx(), || {
            let answer = app.close_decision();
            decision = Some(answer);
            answer
        });
    })
    .textures_delta
    .clear();
    assert_eq!(decision, Some(craft::ui::shell::embed::CloseDecision::Hold), "the modified document keeps the window open");
    let asks = app.dialogs().is_some_and(|dialogs| dialogs.with(|host| host.get::<craft::ui::dialog::HostedUnsavedChangesDialog>().is_some()));
    assert!(asks, "the close asks about the modified document");
}

/// The app bar's right-hand controls stand at least `space.gap.item` apart, the gap between neighboring controls in a
/// bar, so a hovered control's highlight does not touch the one beside it.
#[test]
fn the_app_bar_keeps_its_right_hand_controls_an_item_gap_apart() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let gap = Rc::new(std::cell::Cell::new(0.0_f32));
    let read = Rc::clone(&gap);
    let mut bar = Shown::new(app, egui::vec2(1600.0, 600.0), move |app, ui| {
        read.set(craft::ui::runtime::env::Env::of(ui).tokens.space.gap.item);
        app.ui(ui);
    });
    bar.frame(Vec::new()).frame(Vec::new());
    assert!(gap.get() > 0.0, "the item gap is read from the theme");
    let controls = ["Discord", "Search commands", "Choose a workspace"];
    let rects: Vec<egui::Rect> = controls.iter().map(|c| bar.app_bar_control(c).unwrap_or_else(|| panic!("{c} shows")).rect).collect();
    for pair in rects.windows(2) {
        let between = pair[1].left() - pair[0].right();
        assert!(between >= gap.get() - 0.5, "neighboring controls {pair:?} are {between} apart, under the item gap {}", gap.get());
    }
}

/// The app bar alone in a window whose frame `chrome` draws.
fn app_bar_in(chrome: craft::host::target::WindowChrome) -> Shown {
    use craft::ui::{runtime::env::WindowKey, shell::AppShell};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let mut bar = Shown::new(app, egui::vec2(1600.0, 1000.0), |app, ui| {
        AppShell::new(WindowKey::main()).title_bar_if(true, |_| None, super::app_bar).show(ui, app);
    });
    bar.fixture.os(craft::window::policy::Os::Windows).chrome(chrome);
    bar.settle();
    bar
}

/// The ArtCraft mark shows in every window frame, directly left of Home and right of the app icon where the bar draws
/// one, and stays inside the bar at UI scales 1 and 2.
#[test]
fn the_artcraft_mark_sits_left_of_home_in_every_window_frame() {
    use craft::host::target::WindowChrome;
    for (chrome, has_icon) in [(WindowChrome::Integrated, true), (WindowChrome::Native, false)] {
        let mut bar = app_bar_in(chrome);
        for scale in [1.0_f32, 2.0] {
            bar.app().session.prefs.ui_scaling = f64::from(scale);
            bar.fixture.ctx().set_zoom_factor(scale);
            bar.fixture.window(egui::vec2(1600.0, 1000.0) / scale);
            bar.settle();
            let rect = |name: &str| bar.app_bar_control(name).map(|control| control.rect);
            let mark = rect("About VectorCraft").unwrap_or_else(|| panic!("the mark shows in {:?}", bar.names()));
            let home = rect("Home").expect("Home shows");
            let window = bar.fixture.ctx().content_rect();
            let title = craft::ui::runtime::env::Env::of_root(bar.fixture.ctx()).tokens.size.bar.title;
            assert!(mark.top() >= window.top() && mark.bottom() <= window.top() + title, "{mark:?} is outside the {title} pt bar");
            assert!(mark.right() <= home.left(), "the mark {mark:?} is left of Home {home:?}");
            let icon = rect("VectorCraft");
            assert_eq!(icon.is_some(), has_icon, "the app icon in {chrome:?}");
            assert!(icon.is_none_or(|icon| icon.right() <= mark.left()), "the app icon {icon:?} is left of the mark {mark:?}");
        }
    }
}

/// macOS: the app bar's first control starts right after the room the host gives for the window buttons it centered on
/// the bar. They stand farther in the taller the bar is on the screen, so at UI scale 2 they reach past the room the
/// title bar keeps by itself.
#[test]
fn the_app_bar_clears_the_window_buttons_centered_on_it() {
    use craft::host::target::WindowChrome;
    let mut bar = app_bar_in(WindowChrome::Inset);
    // The room in screen points for three buttons of 14 points, 23 apart, in the middle of the 32 point bar.
    for (scale, room) in [(1.0_f32, 78.0_f32), (2.0, 110.0)] {
        bar.app().session.prefs.ui_scaling = f64::from(scale);
        bar.app().titlebar_inset = room / scale;
        bar.fixture.ctx().set_zoom_factor(scale);
        bar.fixture.window(egui::vec2(1600.0, 1000.0) / scale);
        bar.settle();
        let first = bar.app_bar_control("VectorCraft").unwrap_or_else(|| panic!("the app icon shows in {:?}", bar.names())).rect;
        let start = first.left() * scale;
        assert!(start >= room - 0.5, "scale {scale}: the app icon starts at {start}, over the buttons' room of {room}");
        assert!(start <= room + 16.0 * scale, "scale {scale}: the app icon starts at {start}, away from the buttons' room of {room}");
    }
}

/// A click on the ArtCraft mark opens the About dialog, and so do Enter and Space once Tab has reached the mark.
#[test]
fn the_artcraft_mark_opens_about_from_the_pointer_and_the_keyboard() {
    use craft::host::target::WindowChrome;
    let link = "ArtCraft website";
    let mut clicked = app_bar_in(WindowChrome::Integrated);
    assert!(clicked.find(link).is_none(), "About is closed");
    let mark = clicked.app_bar_control("About VectorCraft").expect("the mark shows");
    clicked.click_on(&mark).settle();
    assert!(clicked.find(link).is_some(), "a click opens About");

    for activate in [egui::Key::Enter, egui::Key::Space] {
        let mut keyed = app_bar_in(WindowChrome::Integrated);
        let mark = keyed.app_bar_control("About VectorCraft").expect("the mark shows");
        // A round of Tab passes every stop of the bar.
        let reached = (0..16).any(|_| {
            keyed.key(egui::Key::Tab).settle();
            keyed.tree().focused_key() == mark.node
        });
        assert!(reached, "Tab reaches the mark");
        keyed.key(activate).settle();
        assert!(keyed.find(link).is_some(), "{activate:?} opens About");
    }
}

/// The app bar's Home is a small control (`size.control.sm` high), and each menu title keeps `space.pad.control`
/// between its text and the edges of its highlight.
#[test]
fn the_app_bar_home_is_small_and_menu_titles_pad_their_text() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let read = Rc::new(std::cell::Cell::new((0.0_f32, 0.0_f32)));
    let set = Rc::clone(&read);
    let mut bar = Shown::new(app, egui::vec2(1600.0, 600.0), move |app, ui| {
        let tokens = &craft::ui::runtime::env::Env::of(ui).tokens;
        set.set((tokens.size.control.sm, tokens.space.pad.control));
        app.ui(ui);
    });
    bar.frame(Vec::new()).frame(Vec::new());
    let (small, pad) = read.get();
    assert!(small > 0.0 && pad > 0.0, "the sizes are read from the theme");
    let home = bar.app_bar_control("Home").unwrap_or_else(|| panic!("Home shows in {:?}", bar.names())).rect;
    assert!(home.height() <= small + 0.5, "Home is {} high, over the small control height {small}", home.height());
    let texts = bar.texts();
    for title in ["File", "Edit", "Object"] {
        let rect = bar.find(title).unwrap_or_else(|| panic!("{title} shows in {:?}", bar.names())).rect;
        let text =
            texts.iter().find(|t| t.text == title && rect.contains(t.bounds.center())).unwrap_or_else(|| panic!("{title}'s text in {texts:?}"));
        let (left, right) = (text.bounds.left() - rect.left(), rect.right() - text.bounds.right());
        assert!(left >= pad - 0.5 && right >= pad - 0.5, "{title}'s text is {left} and {right} from its edges, under {pad}");
    }
}

/// A panel menu opened from any group of the dock, the low ones included, stays below the app bar: a long menu stops
/// under the bar and scrolls, so it never covers the bar's search, workspace switcher or window buttons.
#[test]
fn panel_menus_stay_below_the_app_bar() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.add_document(vectorcraft_doc::Document::new(612.0, 792.0), None);
    app.sync_views();
    let mut bar = Shown::new(app, egui::vec2(1440.0, 900.0), |app, ui| app.ui(ui));
    bar.settle();
    // Actions, whose panel menu is long, gets a group of its own low in the dock.
    crate::menus::invoke(&mut bar.app(), "window.collapseDock", json!({"collapsed": false}));
    bar.settle();
    crate::menus::invoke(&mut bar.app(), "window.panel.dock", json!({"panel": "actions", "below": "properties"}));
    bar.settle();
    let title_height = craft::ui::runtime::env::Env::of_root(bar.fixture.ctx()).tokens.size.bar.title;
    let buttons = |bar: &Shown| -> Vec<Target> {
        let tree = bar.tree();
        tree.keys().into_iter().filter(|key| tree.name_of(*key) == Some("Panel Menu")).filter_map(|key| bar.fixture.target(key)).collect()
    };
    let count = buttons(&bar).len();
    assert!(count > 1, "the dock shows several panel menu buttons: {:?}", bar.names());
    for at in 0..count {
        let mut shown = buttons(&bar);
        shown.sort_by(|a, b| a.rect.top().total_cmp(&b.rect.top()));
        let button = *shown.get(at).expect("closing a panel menu keeps every dock group's menu button in reach");
        bar.click_on(&button).settle();
        let menus: Vec<egui::Rect> = {
            let tree = bar.tree();
            tree.keys()
                .into_iter()
                .filter(|key| tree.role_of(*key) == Some(Role::MENU))
                .filter_map(|key| bar.fixture.target(key))
                .map(|t| t.rect)
                .collect()
        };
        assert!(!menus.is_empty(), "the panel menu at {:?} opens", button.rect);
        for menu in menus {
            assert!(menu.top() >= title_height - 0.5, "the panel menu {menu:?} of the button at {:?} reaches over the app bar", button.rect);
        }
        bar.key(egui::Key::Escape).settle();
    }
}

/// A text the status bar painted, with where it lies.
#[derive(Debug)]
struct StatusText {
    text: String,
    at: egui::Pos2,
    bounds: egui::Rect,
}

/// The texts of the status bar at rest.
fn status_readout_frame(bar: &mut Shown) -> Vec<StatusText> {
    bar.settle().texts()
}

/// Find a required text record by prefix, failing the test when it is absent.
fn status_text<'a>(texts: &'a [StatusText], prefix: &str) -> &'a StatusText {
    texts.iter().find(|t| t.text.starts_with(prefix)).unwrap_or_else(|| panic!("missing {prefix:?}: {texts:?}"))
}

/// The status bar with its pointer position and timings, as the window fills them in after the bar.
fn status_bar_and_readouts(app: &mut crate::VectorcraftApp, ui: &mut egui::Ui) {
    super::status_bar(app, ui);
    super::status_readouts(app, ui);
}

/// The status bar shown alone over `app`, in a window 1200 points wide.
fn status_shown(mut app: crate::VectorcraftApp) -> Shown {
    super::status_bar::test_readout_region(&mut app, "en-US");
    Shown::new(app, egui::vec2(1200.0, 300.0), status_bar_and_readouts)
}

/// An English test document with a status message, its status bar shown in a window 1400 points wide.
fn status_readout_app() -> Shown {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.ui.status = "Saved recovery data for Untitled-1".to_owned();
    let mut bar = status_shown(app);
    bar.room(egui::vec2(1400.0, 300.0));
    bar
}

/// The status bar keeps the message and every readout where they are while the readouts' values change: a readout
/// takes the width of its widest value, so a longer value does not push the ones after it, and the readouts never
/// overlap. Screen readers get a readout's whole value.
#[test]
fn the_status_bar_stands_still_while_its_readouts_change() {
    let mut bar = status_readout_app();
    let mut baseline = None;
    for (render, frame, fps, x, y) in [
        (233.4, 4.9, 80.0, -662.25, 1647.9),
        (9.8, 1.0, 120.0, 7.0, 5.0),
        (100000.0, 10000.0, 1000.0, -1000.0, 100000.0),
        (99999.9, 9999.9, 999.0, -999.99, 9999.99),
    ] {
        let (x_value, y_value) = {
            let mut app = bar.app();
            app.perf = crate::Perf { render_ms: render, frame_ms: frame, fps, ..Default::default() };
            app.hover_doc = Some(craft_geom::Point::new(x, y));
            (app.session.general_unit().readout(x), app.session.general_unit().readout(y))
        };
        let texts = status_readout_frame(&mut bar);
        let fps_text = format!("{fps:.0} fps");
        let readouts = [
            ("render", format!("{render:.1} ms")),
            ("ui ", format!("{frame:.1} ms")),
            (fps_text.as_str(), fps_text.clone()),
            ("X:", x_value),
            ("Y:", y_value),
        ];
        let mut fields: Vec<&StatusText> = readouts
            .iter()
            .map(|(prefix, value)| {
                let text = status_text(&texts, prefix);
                assert!(text.text.contains(value.as_str()), "{text:?} must contain {value:?}");
                text
            })
            .collect();
        fields.sort_by(|a, b| a.at.x.total_cmp(&b.at.x));
        assert_eq!(fields.len(), 5, "{fields:?}");
        assert!(fields.windows(2).all(|w| w[0].bounds.right() <= w[1].bounds.left()), "a readout overlaps the next: {fields:?}");
        let lefts = ["Saved recovery data", "render", "ui ", fps_text.as_str(), "X:", "Y:"].map(|p| status_text(&texts, p).at.x);
        if let Some(first) = baseline {
            assert_eq!(lefts, first, "the message or a readout moved as the values changed");
        } else {
            baseline = Some(lefts);
        }
    }
    bar.app().perf.render_ms = 1000000.0;
    bar.settle();
    assert!(bar.find("render 1000000.0 ms").is_some(), "screen readers receive the complete value: {:?}", bar.names());
}

/// The displayed numbers and samples follow the region independently of the English interface and document units.
#[test]
fn status_readouts_use_regional_numbers_without_changing_document_values() {
    let mut bar = status_readout_app();
    {
        let mut app = bar.app();
        super::status_bar::test_readout_region(&mut app, "de-DE");
        app.hover_doc = Some(craft_geom::Point::new(7.25, -0.001));
        app.perf = crate::Perf { render_ms: 1.5, frame_ms: 4.3, fps: 60.4, ..Default::default() };
    }
    let readout_pos = |texts: &[StatusText]| ["X:", "Y:", "render", "ui "].map(|prefix| status_text(texts, prefix).at.x);
    let german = status_readout_frame(&mut bar);
    assert_eq!(status_text(&german, "X:").text, "X: 7,25 pt");
    assert_eq!(status_text(&german, "Y:").text, "Y: 0,00 pt", "no negative zero");
    assert_eq!(status_text(&german, "render").text, "render 1,5 ms");
    assert_eq!(status_text(&german, "ui ").text, "ui 4,3 ms");
    assert!(german.iter().any(|t| t.text == "60 fps"));
    bar.app().hover_doc = Some(craft_geom::Point::new(78.5, -12.5));
    let moved = status_readout_frame(&mut bar);
    assert_eq!(readout_pos(&german), readout_pos(&moved), "regional samples keep the readout positions fixed");
    let pointer = bar.app().hover_doc;
    let unit = bar.app().session.general_unit();
    super::status_bar::test_readout_region(&mut bar.app(), "ar-EG");
    let arabic = status_readout_frame(&mut bar);
    assert!(status_text(&arabic, "X:").text.contains("٧٨٫٥٠"));
    assert!(status_text(&arabic, "render").text.contains("١٫٥"));
    assert!(arabic.iter().any(|t| t.text == "٦٠ fps"));
    assert_eq!(bar.app().hover_doc, pointer);
    assert_eq!(bar.app().session.general_unit(), unit);
    let reserved_x = bar.find(&status_text(&arabic, "X:").text).expect("X readout exposes its reserved room").rect.width();
    bar.app().run("view.statusBarShow", json!({"show": "undos"})).unwrap();
    let format = craft::i18n::Format::from_tag("ar-EG");
    assert_eq!(bar.app().host.language_code(), "en");
    let sample = super::status_bar::pointer_sample(&format);
    assert!(sample.contains("٨٨٨٨٫٨٨"), "the reservation sample uses Arabic digits and decimal separator: {sample:?}");
    let german_sample = super::status_bar::pointer_sample(&craft::i18n::Format::from_tag("de-DE"));
    assert!(german_sample.contains("8888,88"), "the reservation sample uses the German decimal separator: {german_sample:?}");
    let expected = {
        let app = bar.app();
        let history = &app.session.active().unwrap().history;
        format!("Undos: {}  Redos: {}", format.integer(history.undo.len() as u64), format.integer(history.redo.len() as u64))
    };
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == expected));

    // Measure the localized sample as a real Text in the same fixture and type role.
    let reference = format!("X: {sample} {}", unit.suffix());
    let shown = reference.clone();
    bar.draw(move |_, ui| {
        use craft::ui::contract::{Show as _, ShowContainer as _};
        use craft::ui::display::{Shade, Text};
        use craft::ui::layout_components::Row;
        use craft::ui::style::TypeRole;
        Row::new().show(ui, |ui, _| {
            Text::new(shown.clone()).role(TypeRole::Mono).shade(Shade::Muted).sample(shown.clone()).show(ui);
        });
    });
    bar.settle();
    let reference_width = bar.find(&reference).expect("localized sample is visible").rect.width();
    assert!((reserved_x - reference_width).abs() <= 1.0, "Arabic X reserves {reserved_x} pt, its localized sample measures {reference_width} pt");
}

/// The status message stays where it is as the pointer enters the canvas and leaves it, and the coordinates show only
/// while it is over the canvas.
#[test]
fn status_messages_keep_their_origin_when_the_pointer_enters_and_leaves() {
    let mut bar = status_readout_app();
    let mut first = None;
    for hover in [None, Some(craft_geom::Point::new(7.0, 5.0)), None] {
        bar.app().hover_doc = hover;
        let texts = status_readout_frame(&mut bar);
        let left = status_text(&texts, "Saved recovery data").at.x;
        if let Some(first) = first {
            assert_eq!(left, first, "the message moved as the pointer went {}", if hover.is_some() { "in" } else { "out" });
        } else {
            first = Some(left);
        }
        assert_eq!(texts.iter().any(|t| t.text.starts_with("X:")), hover.is_some());
    }
}

/// The notes the status message lists: in its screen-reader description, and in the tooltip that shows once the
/// pointer has rested on the message past the tooltip delay. The message is the text that starts with `prefix`.
fn listed_on_hover(bar: &mut Shown, prefix: &str) -> (Option<String>, Vec<String>) {
    let texts = status_readout_frame(bar);
    let message = status_text(&texts, prefix);
    let (text, at) = (message.text.clone(), message.bounds.center());
    let described = bar.find(&text).and_then(|t| bar.tree().description_of(t.node).map(str::to_owned));
    bar.frame(vec![egui::Event::PointerMoved(at)]);
    bar.advance(2.0).frame(Vec::new()).frame(Vec::new());
    let shown = bar.texts().into_iter().filter(|t| t.text.contains("• ")).map(|t| t.text).collect();
    bar.frame(vec![egui::Event::PointerGone]).frame(Vec::new());
    (described, shown)
}

/// The status message of an open with several notes lists them on hover, and screen readers receive them after the
/// message, while the status bar shows that message. A later message leaves the list out, and so does an open with
/// one note.
#[test]
fn the_message_of_an_open_with_several_notes_lists_them_on_hover() {
    let mut bar = status_readout_app();
    let notes = vec!["the file's layers weren't read".to_string(), "a brush wasn't read".to_string()];
    {
        let mut app = bar.app();
        app.ui.status = crate::io::opened_with_notes(2, &notes[0]);
        let status = app.ui.status.clone();
        app.ui.status_notes = Some((status, notes));
    }
    let listed = "• the file's layers weren't read\n• a brush wasn't read";
    let (described, shown) = listed_on_hover(&mut bar, "Opened");
    assert!(described.as_deref().is_some_and(|d| d.contains(listed)), "screen readers receive the notes: {described:?}");
    assert!(shown.iter().any(|t| t.contains(listed)), "the tooltip lists the notes: {shown:?}");

    bar.app().ui.status = "Saved recovery data for Untitled-1".to_owned();
    let (described, shown) = listed_on_hover(&mut bar, "Saved");
    assert!(!described.as_deref().is_some_and(|d| d.contains("• ")) && shown.is_empty(), "a later message lists nothing: {described:?} {shown:?}");

    // One note is the message itself: no list.
    {
        let mut app = bar.app();
        app.ui.status = crate::io::opened_with_notes(1, "a brush wasn't read");
        let status = app.ui.status.clone();
        app.ui.status_notes = Some((status, vec!["a brush wasn't read".to_string()]));
    }
    let (described, shown) = listed_on_hover(&mut bar, "Opened");
    assert!(!described.as_deref().is_some_and(|d| d.contains("• ")) && shown.is_empty(), "one note lists nothing: {described:?} {shown:?}");
}

#[test]
fn crowded_open_notes_keep_the_skipped_compensation_warning_visible() {
    let mut bar = status_readout_app();
    bar.room(egui::vec2(1400.0, 850.0));
    let warning = vectorcraft_engine::cmd::colormgmt::CMYK_BPC_WARNING;
    let mut notes = vec!["the file's layers weren't read".to_string()];
    notes.extend((1..32).map(|i| format!("Import diagnostic {i}")));
    notes.push(warning.to_string());
    crate::io::show_opened(&mut bar.app(), None, notes);

    let summary = "Opened with 33 notes: the file's layers weren't read";
    let (described, shown) = listed_on_hover(&mut bar, summary);
    let described = described.expect("open notes are available to assistive technology");
    assert!(described.contains(warning), "{described}");
    let hover = shown.join("\n");
    assert!(hover.contains(warning), "{hover}");
    assert_eq!(hover.lines().filter(|line| line.starts_with("• ")).count(), 30, "{hover}");
    assert!(hover.contains("… (+3)"), "{hover}");
}

#[test]
fn document_command_status_translates_each_import_warning() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.services.read = Some(Box::new(|path: &str| std::fs::read(path).map_err(|e| e.to_string())));
    let folder = vectorcraft_testkit::TempDir::new("localized-import-warnings");
    let path = folder.join("damaged.pdf");
    let pdf = vectorcraft_testkit::ai::pdf(b"%AI12_CompressedData not zlib", "0 g 150 20 100 60 re f");
    std::fs::write(&path, &pdf).unwrap();
    let bytes = json!({"name": "damaged.pdf", "dataBase64": vectorcraft_format::base64_encode(&pdf)});
    let de = crate::i18n::Lang::from_code("de").unwrap();
    for (command, params) in [("document.open", bytes.clone()), ("file.newFromTemplate", bytes), ("file.revert", json!({"confirmed": true}))] {
        if command == "file.revert" {
            crate::io::open_path(&mut app, path.to_str().unwrap()).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
        }
        let reply = app.run(command, params).unwrap();
        let notes = crate::io::notes_of(&reply);
        assert_eq!(notes.len(), 2, "{command}: {reply}");
        let english = notes.join("; ");
        let german = notes.iter().map(|note| crate::i18n::message(de, note)).collect::<Vec<_>>().join("; ");
        assert_ne!(german, english, "fixture must have a translated warning");
        crate::i18n::set_current(de);
        assert_eq!(super::status_bar::status_message(&app), german, "{command}");
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(super::status_bar::status_message(&app), english, "{command}");
    }
    // Another producer can use the same text as an ordinary message.
    let summary = app.ui.status.clone();
    app.status(&summary);
    crate::i18n::set_current(de);
    assert_eq!(super::status_bar::status_message(&app), crate::i18n::message(de, &summary));
}

/// A print receipt and the warnings after it are translated one by one: the receipt's own
/// placeholder does not take in the warnings.
#[test]
fn print_receipt_status_translates_the_receipt_apart_from_its_warnings() {
    use vectorcraft_render::effects::stroke::STROKE_OUTLINE_LOBES;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let de = crate::i18n::Lang::from_code("de").unwrap();
    let receipt = "Sent to Office";
    let fonts = "fonts not copied: Example Sans";
    let linked = "1 linked image output as its preview: its source is missing, unreadable, or has changed (relink or update it)";
    assert_eq!(crate::i18n::message(de, receipt), "An Office gesendet");
    assert_ne!(crate::i18n::message(de, fonts), fonts, "fixture must have a translated warning");
    // The warnings each status shows after the receipt, in order.
    let cases = [
        (vec![fonts], vec![fonts]),
        (vec![linked, STROKE_OUTLINE_LOBES], vec![linked, STROKE_OUTLINE_LOBES]),
        (vec![STROKE_OUTLINE_LOBES, fonts], vec![STROKE_OUTLINE_LOBES]),
        (vec![fonts, STROKE_OUTLINE_LOBES], vec![fonts, STROKE_OUTLINE_LOBES]),
    ];
    for (warnings, shown) in cases {
        let german = std::iter::once(receipt).chain(shown).map(|part| crate::i18n::message(de, part)).collect::<Vec<_>>().join(" — ");
        crate::print::show_printed(&mut app, receipt.into(), warnings.iter().map(|w| (*w).to_string()).collect());
        let english = app.ui.status.clone();
        crate::i18n::set_current(de);
        assert_eq!(super::status_bar::status_message(&app), german, "{warnings:?}");
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(super::status_bar::status_message(&app), english, "{warnings:?}");
    }
    // Another message with the same text is translated whole.
    let english = app.ui.status.clone();
    app.status(&english);
    crate::i18n::set_current(de);
    assert_eq!(super::status_bar::status_message(&app), crate::i18n::message(de, &english));
    crate::i18n::set_current(crate::i18n::Lang::EN);
}

/// The status message of a failed script run shows text the script threw as it is, even when it
/// reads like one of the app's own errors, and translates the words around it; the app's own error
/// is translated. Both a run that ends in one call and a run the frames take to its end show it.
#[test]
fn german_script_status_preserves_authored_error_and_translates_native_error() {
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").expect("de registered"));
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let failed = |app: &mut crate::VectorcraftApp, source: &str, frames: bool| {
        app.session.script_frames = frames;
        let r = app.run("script.run", json!({"source": source, "name": "t.js"}));
        if frames {
            assert_eq!(r.map(|v| v["running"].clone()), Ok(json!(true)), "{source}");
            for _ in 0..1_000 {
                if !app.session.script_running() {
                    break;
                }
                crate::script_runs::poll(app);
            }
        } else {
            assert!(r.is_err(), "{source}");
        }
        assert!(!app.session.script_running());
        super::status_bar::status_message(app)
    };
    let long = "invalid array length ".repeat(120);
    for frames in [false, true] {
        let shown = failed(&mut app, "throw new Error('invalid array length')", frames);
        assert_eq!(shown, "t.js: Zeile 1, Spalte 1: Error: invalid array length (ausgelöst)");
        let shown = failed(&mut app, "throw 'invalid array length'", frames);
        assert_eq!(shown, "t.js: Zeile 1, Spalte 1: invalid array length (ausgelöst)");
        let shown = failed(&mut app, "new Array(-1)", frames);
        assert!(shown.starts_with("t.js: Zeile 1, Spalte 1: ") && shown.contains("ungültige Array-Länge"), "{shown}");
        for text in ["", "invalid array length\nsecond line", "{name}: {e}", "t.js: line 1, column 1: invalid array length (thrown)", long.as_str()] {
            let source = format!("throw {}", serde_json::to_string(text).unwrap());
            assert_eq!(failed(&mut app, &source, frames), format!("t.js: Zeile 1, Spalte 1: {text} (ausgelöst)"), "{text}");
        }
    }
    // Another message, even one spelled like the script's text, is translated as before.
    failed(&mut app, "throw 'invalid array length'", false);
    app.ui.status = "invalid array length".to_string();
    assert_eq!(super::status_bar::status_message(&app), "ungültige Array-Länge");
    // A change of language while the message stays keeps the script's text.
    failed(&mut app, "throw new Error('invalid array length')", false);
    crate::i18n::set_current(crate::i18n::Lang::from_code("fr").expect("fr registered"));
    assert_eq!(super::status_bar::status_message(&app), "t.js\u{a0}: ligne 1, colonne 1\u{a0}: Error: invalid array length (levée)");
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(super::status_bar::status_message(&app), app.ui.status);
    // After a run that completes, the message is an ordinary one.
    app.session.script_frames = false;
    app.run("script.run", json!({"source": "1", "name": "t.js"})).unwrap();
    assert_eq!(app.session.script_authored_failure(), None);
}

#[test]
fn an_export_status_keeps_the_folder_and_translates_the_reveal_error() {
    let mut app = crate::testing::windowed(crate::VectorcraftApp::new(Session::new(), Default::default()));
    let dir = vectorcraft_testkit::TempDir::new("status-reveal-error");
    let folder = dir.join("out is not available");
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.to_string_lossy().replace('\\', "/");
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
    app.run("file.exportForScreens", json!({"folder": folder, "formats": [{"format": "png", "scale": "1x", "suffix": ""}], "openLocation": true}))
        .unwrap();
    assert!(app.ui.status.contains("no file manager here"), "{}", app.ui.status);
    let previous = crate::i18n::current();
    let swedish = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
    let expected_error = crate::i18n::message(swedish, "no file manager here");
    assert_ne!(expected_error, "no file manager here");
    crate::i18n::set_current(swedish);
    let shown = super::status_bar::status_message(&app);
    let notes = [app.ui.status.clone(), "Saved".to_string()];
    let hover = super::status_bar::listed_notes(&app.ui, &notes, 5);
    crate::i18n::set_current(previous);
    assert!(shown.contains(&folder) && shown.ends_with(&format!("({expected_error})")), "{shown}");
    assert!(hover.contains(&format!("• {shown}")), "{hover}");
    app.status("Saved");
    assert!(app.ui.status_reveal_error.is_none());
}

#[test]
fn svg_source_warning_free_direct_save_is_shown_in_the_current_language() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("translated-save-status");
    let path = dir.join("drawing with spaces.vectorcraft");
    let previous = crate::i18n::current();
    let french = crate::i18n::Lang::from_code("fr").expect("French is bundled");
    crate::i18n::set_current(french);
    let result = app.run("document.save", json!({"path": path, "pdfCompatible": false})).unwrap();
    let shown = super::status_bar::status_message(&app);
    crate::i18n::set_current(previous);

    assert!(crate::io::notes_of(&result).is_empty());
    assert!(app.ui.status_notes.is_none());
    assert_eq!(shown, format!("{} enregistré", path.display()));
}

#[test]
fn swedish_script_status_keeps_the_name_and_translates_a_native_error() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.script_frames = false;
    let name = "script file read refused: demo.js";
    assert!(app.run("script.run", json!({"source": "const = 1;", "name": name})).is_err());
    assert!(app.ui.status.starts_with(name), "{}", app.ui.status);

    let previous = crate::i18n::current();
    let swedish = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
    let sample = app.ui.status.replacen(name, "proof.js", 1);
    let translated = crate::i18n::message(swedish, &sample);
    assert_ne!(sample, translated);
    assert_ne!(crate::i18n::message(swedish, &app.ui.status), translated.replacen("proof.js", name, 1));
    crate::i18n::set_current(swedish);
    let shown = super::status_bar::status_message(&app);
    crate::i18n::set_current(previous);
    assert_eq!(shown, translated.replacen("proof.js", name, 1));
}

#[test]
fn swedish_startup_status_keeps_script_names_after_the_round() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let name = "script file read refused: demo.js";
    let error = "line 1, column 1: SyntaxError (syntax)";
    crate::script_runs::reply_notes(&mut app, &json!({"failed": [{"name": name, "error": error}], "truncated": true}));
    assert!(app.ui.startup_notes.is_empty());
    assert_eq!(app.ui.status, format!("{name}: {error}"));
    crate::script_runs::reply_notes(&mut app, &json!({}));

    let previous = crate::i18n::current();
    crate::i18n::set_current(crate::i18n::Lang::from_code("sv").expect("Swedish is bundled"));
    let shown = super::status_bar::status_message(&app);
    let notes = &app.ui.status_notes.as_ref().unwrap().1;
    let hover = super::status_bar::listed_notes(&app.ui, notes, 5);
    crate::i18n::set_current(previous);
    assert!(shown.starts_with(name) && shown != app.ui.status, "{shown}");
    assert!(hover.contains(&format!("• {shown}")), "{hover}");
}

/// A paste's message and its notes stay in English whatever the interface language, for the control
/// channel and MCP, and the hover list shows the notes in the language it is drawn in. An unknown
/// feature's name stays as it is, even when it reads like a message that has a translation.
#[test]
fn dropped_features_are_stored_in_english_and_translated_where_they_are_drawn() {
    use crate::i18n::{Lang, set_current, tr};
    use vectorcraft_engine::cmd::clipboard::{Clipboard, Feature, Report};
    let language = |code: &str| Lang::from_code(code).expect("the language is bundled");
    let (german, swedish) = (language("de"), language("sv"));
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let mut report = Report::default();
    report.drop_feature(Feature::Opacity);
    let name = "No matches found";
    report.drop_feature(Feature::Other(name.into()));
    let previous = crate::i18n::current();
    set_current(german);
    app.adopt_copy(Clipboard::default(), &report);
    let notes = app.ui.status_notes.clone().expect("the notes are kept").1;
    let in_german = super::status_bar::listed_notes(&app.ui, &notes, 5);
    set_current(swedish);
    let in_swedish = super::status_bar::listed_notes(&app.ui, &notes, 5);
    set_current(previous);
    assert_eq!(app.ui.status, "Pasted without 2 features: Opacity");
    assert_eq!(notes, ["Opacity", "Unknown feature: No matches found"]);
    assert_ne!(crate::i18n::message(german, name), name, "the catalog has the message");
    for (lang, hover) in [(german, in_german), (swedish, in_swedish)] {
        let label = tr(lang, "Opacity");
        assert_ne!(label, "Opacity", "the catalog has the label");
        let unknown = crate::i18n::message_keeping(lang, "Unknown feature: ", name, "");
        assert!(unknown.contains(name), "{unknown}");
        assert_eq!(hover, format!("• {label}\n• {unknown}"));
    }
}

#[test]
fn swedish_startup_notes_keep_a_scripts_authored_error() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.script_frames = false;
    let name = "script file read refused: now.js";
    let error = "a new document has no artboard";
    let result = app.run("script.run", json!({"name": name, "source": format!("throw {error:?}")})).unwrap_err();
    crate::script_runs::ended_with_error(&mut app, true, result);
    app.run("script.run", json!({"name": "next.js", "source": "1"})).unwrap();
    crate::script_runs::stopped_between_runs(&mut app);

    let previous = crate::i18n::current();
    let swedish = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
    assert_ne!(crate::i18n::message(swedish, error), error);
    crate::i18n::set_current(swedish);
    let notes = &app.ui.status_notes.as_ref().unwrap().1;
    let hover = super::status_bar::listed_notes(&app.ui, notes, 5);
    let failure = "Script print failed: offline".to_string();
    let (status, notes) = app.ui.status_notes.as_mut().unwrap();
    let startup_index = notes.iter().position(|note| note.contains(error)).unwrap();
    notes.swap(0, startup_index);
    app.ui.status_startup_note_text.swap(0, startup_index);
    status.clone_from(&failure);
    notes.push(failure.clone());
    app.ui.status.clone_from(&failure);
    let print_status = super::status_bar::status_message(&app);
    crate::i18n::set_current(previous);
    assert!(hover.lines().any(|line| line.contains(name) && line.contains(error) && !line.contains("(thrown)")), "{hover}");
    assert_eq!(print_status, crate::i18n::message(swedish, &failure));
}

/// A plug-in run's notice shows in the status bar after the plug-in's name once its output is
/// applied: the words around it are translated and the notice itself never is, even when it reads
/// like one of the app's own messages. A run whose output is refused shows no notice, and the next
/// status message replaces the notice.
#[test]
fn plugin_notice_shows_after_the_plug_in_s_name_and_is_never_translated() {
    use vectorcraft_plugins::wat as tpl;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let install = |app: &mut crate::VectorcraftApp, id: &str, output: &str| {
        let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), output)).unwrap();
        app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module), "replace": true})).unwrap();
    };
    let id = "test.ui.notice";
    install(&mut app, id, r#"{"objects":[],"notice":"invalid array length"}"#);
    let r = app.run("plugin.run", json!({"id": id})).unwrap();
    assert_eq!(r["notice"], json!("invalid array length"));
    assert_eq!(app.ui.status, format!("Plug-in “Test {id}”: invalid array length"));
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").expect("de registered"));
    assert_eq!(super::status_bar::status_message(&app), format!("Plug-in „Test {id}“: invalid array length"));
    // The same words as an ordinary message are translated.
    app.status("invalid array length");
    assert_eq!(super::status_bar::status_message(&app), "ungültige Array-Länge");
    crate::i18n::set_current(crate::i18n::Lang::EN);
    // An output refused for its notice shows no notice.
    let bad = "test.ui.notice.bad";
    install(&mut app, bad, r#"{"objects":[],"notice":"\u0007"}"#);
    app.status("");
    assert!(app.run("plugin.run", json!({"id": bad})).is_err());
    assert!(!app.ui.status.starts_with("Plug-in “"), "{}", app.ui.status);
    // A plug-in step of a batch, as an action plays it, shows its notice too.
    app.status("");
    app.replay("command.batch", json!({"commands": [{"command": "plugin.run", "params": {"id": id}}, {"command": "select.none"}]})).unwrap();
    assert_eq!(app.ui.status, format!("Plug-in “Test {id}”: invalid array length"));
    // A batch without a plug-in step leaves the status bar as it is.
    app.status("kept");
    app.run("command.batch", json!({"commands": [{"command": "select.none"}]})).unwrap();
    assert_eq!(app.ui.status, "kept");
    // The notice keeps the plug-in's name when a later step of the batch removes the plug-in.
    app.status("");
    let run_and_remove = json!({"commands": [{"command": "plugin.run", "params": {"id": id}}, {"command": "plugin.remove", "params": {"id": id}}]});
    app.run("command.batch", run_and_remove).unwrap();
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    assert_eq!(app.ui.status, format!("Plug-in “Test {id}”: invalid array length"));
    // A name's closing ellipsis is dropped, and a name that is only an ellipsis shows the plug-in's id.
    for (name, shown) in [("Resize…", "Resize"), (" … ", id)] {
        let r = json!({"plugin": id, "ids": [], "notice": "done", "pluginName": name});
        crate::plugin_runs::show_notice(&mut app, "plugin.run", &r);
        assert_eq!(app.ui.status, format!("Plug-in “{shown}”: done"));
    }
    app.run("plugin.remove", json!({"id": bad})).unwrap();
}

/// The message of an open that starts with a line about its linked files lists the open's notes on
/// hover and for screen readers, in a wide and in a narrow window. A later message leaves the list
/// out.
#[test]
fn combined_open_and_link_status_lists_notes_on_hover_and_for_accessibility() {
    let mut bar = status_readout_app();
    let notes = vec!["the file's layers weren't read".to_string(), "a brush wasn't read".to_string()];
    let notice = crate::dialogs::missing_links::changed_on_disk_status(2);
    let opened = crate::io::opened_with_notes(2, &notes[0]);
    crate::io::show_opened(&mut bar.app(), Some(notice.clone()), notes);
    let status = bar.app().ui.status.clone();
    assert!(status.starts_with(&notice) && status.ends_with(&opened), "{status}");
    let listed = "• the file's layers weren't read\n• a brush wasn't read";
    for width in [1400.0, 700.0] {
        bar.room(egui::vec2(width, 300.0));
        let (described, shown) = listed_on_hover(&mut bar, "2 linked");
        assert!(described.as_deref().is_some_and(|d| d.contains(listed)), "screen readers receive the notes at {width}: {described:?}");
        assert!(shown.iter().any(|t| t.contains(listed)), "the tooltip lists the notes at {width}: {shown:?}");
    }

    bar.room(egui::vec2(1400.0, 300.0));
    bar.app().ui.status = crate::dialogs::missing_links::changed_on_disk_status(1);
    let (described, shown) = listed_on_hover(&mut bar, "1 linked");
    assert!(!described.as_deref().is_some_and(|d| d.contains("• ")) && shown.is_empty(), "a later message lists nothing: {described:?} {shown:?}");
}

/// While Cmd/Ctrl is held, Current Tool names the selection tool a press would borrow: Direct
/// Selection with the Selection tool chosen, and the Selection tool again once the key is let go.
#[test]
fn current_tool_names_the_selection_tool_cmd_lends() {
    let bar = status_readout_app();
    let app = bar.app();
    let cmd = vectorcraft_tools::Mods { cmd: true, ..Default::default() };
    assert_eq!(app.session.tool_id(), "selection");
    assert_eq!(super::status_bar::info_text(&app, &cmd).0, "Direct Selection");
    assert_eq!(super::status_bar::info_text(&app, &Default::default()).0, "Selection");
}

/// The status bar's info field shows the readout `view.statusBarShow` chooses: the navigator's
/// artboard name, the tool in use, the date and time, the undo and redo counts, or the document's
/// color profile.
#[test]
fn the_status_bar_info_field_shows_the_chosen_readout() {
    // Assigning a profile to the front document changes the process's active color settings.
    if !crate::testing::in_own_process("chrome::tests::the_status_bar_info_field_shows_the_chosen_readout") {
        return;
    }
    let mut bar = status_readout_app();
    let texts = status_readout_frame(&mut bar);
    assert!(texts.iter().any(|t| t.text == "Selection"), "Current Tool by default: {texts:?}");

    let first = {
        let mut app = bar.app();
        app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 100, "name": "Back Cover"})).unwrap();
        app.run("view.statusBarShow", json!({"show": "artboardName"})).unwrap();
        app.session.active().unwrap().doc.artboards[0].name.clone()
    };
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == first), "the first artboard's name");
    bar.app().run("view.goToArtboard", json!({"index": 1})).unwrap();
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == "Back Cover"), "the navigator's artboard");

    bar.app().run("view.statusBarShow", json!({"show": "undos"})).unwrap();
    let counts = |app: &crate::VectorcraftApp| {
        let h = &app.session.active().unwrap().history;
        format!("Undos: {}  Redos: {}", h.undo.len(), h.redo.len())
    };
    let before = bar.app().session.active().unwrap().history.undo.len();
    bar.app().session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    assert_eq!(counts(&bar.app()), format!("Undos: {}  Redos: 0", before + 1));
    let shown = counts(&bar.app());
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == shown));
    bar.app().run("edit.undo", json!({})).unwrap();
    let shown = counts(&bar.app());
    assert_eq!(shown, format!("Undos: {before}  Redos: 1"));
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == shown), "the redo step counts");
    // The labels take the UI language's colon (#7991).
    let fr = crate::i18n::Lang::from_code("fr").unwrap();
    crate::i18n::set_current(fr);
    let (french, _) = super::status_bar::info_text(&bar.app(), &Default::default());
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(french, format!("{}\u{a0}: {before}  {}\u{a0}: 1", crate::i18n::tr(fr, "Undos"), crate::i18n::tr(fr, "Redos")));

    bar.app().run("view.statusBarShow", json!({"show": "colorProfile"})).unwrap();
    let working = vectorcraft_color::cms::working_settings();
    let mode_working = |app: &crate::VectorcraftApp| match app.session.active().unwrap().doc.color_mode {
        vectorcraft_doc::ColorMode::Rgb => working.rgb.clone(),
        vectorcraft_doc::ColorMode::Cmyk => working.cmyk.clone(),
    };
    let untagged = vectorcraft_color::cms::canonical_name(&mode_working(&bar.app())).to_string();
    assert_eq!(super::color_profile_name(&bar.app().session.active().unwrap().doc), untagged, "untagged: the working space");
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == untagged));
    // A profile assigned for the document's color mode shows; one that is not available shows the
    // working space the document draws through.
    let (key, assigned) = match bar.app().session.active().unwrap().doc.color_mode {
        vectorcraft_doc::ColorMode::Rgb => ("rgb", vectorcraft_color::cms::PROPHOTO_RGB),
        vectorcraft_doc::ColorMode::Cmyk => ("cmyk", vectorcraft_color::cms::DEVICE_CMYK),
    };
    bar.app().run("edit.assignProfile", json!({ key: assigned })).unwrap();
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == assigned), "the assigned profile");
    {
        let mut app = bar.app();
        let st = app.session.active_mut().unwrap();
        std::sync::Arc::make_mut(&mut st.doc).color_profiles =
            vectorcraft_doc::ColorProfiles { rgb: Some("Not Installed".into()), cmyk: Some("Not Installed".into()) };
    }
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == untagged), "an unavailable profile: the working space");

    // The date follows the host's region, independently of the English interface language.
    use craft::host::{AppInfo, Host};
    use craft::i18n::{CalendarDate, DateFormat, DateStyle, DateTime, I18n, Region, TimeZone};
    use std::sync::Arc;
    let dates = DateFormat::new(&Region::from_tag("de-DE"));
    let english_dates = DateFormat::new(&Region::from_tag("en-US"));
    // English is a built-in source language, so this host needs no external language catalogs.
    let (i18n, problems) = I18n::from_owned([], &[]);
    assert!(problems.is_empty(), "{problems:?}");
    i18n.set_dates(dates.clone());
    bar.app().host =
        Arc::new(Host::builder(AppInfo { id: "test", name: "Test", version: "0" }).i18n(Arc::new(i18n)).lang(craft::i18n::Lang::EN).build());
    assert_eq!(bar.app().host.language_code(), "en");
    bar.app().run("view.statusBarShow", json!({"show": "dateTime"})).unwrap();
    let now = || DateTime::from_system(std::time::SystemTime::now(), TimeZone::Local);
    let before = dates.format(now(), DateStyle::DATE_TIME);
    let texts = status_readout_frame(&mut bar);
    let after = dates.format(now(), DateStyle::DATE_TIME);
    assert!(texts.iter().any(|t| t.text == before || t.text == after), "a regional date and time: {texts:?}");
    let sample = DateTime { date: CalendarDate::new(2026, 3, 7).unwrap(), hour: 9, minute: 5, second: 59 };
    assert_eq!(super::date_time_label(&dates, sample), dates.format(sample, DateStyle::DATE_TIME));
    assert_ne!(super::date_time_label(&dates, sample), super::date_time_label(&english_dates, sample), "date order and clock follow the region");

    // Without a document the field shows a dash, which can still be clicked.
    {
        let mut app = bar.app();
        app.run("view.statusBarShow", json!({"show": "undos"})).unwrap();
        while app.session.active().is_some() {
            app.session.execute("file.close", &json!({})).unwrap();
        }
    }
    assert!(status_readout_frame(&mut bar).iter().any(|t| t.text == "–"));
}

/// `view.statusBarShow` takes only the five readouts, leaving the choice as it was otherwise, and the
/// choice is saved with the UI state, which reads a value it does not know as Current Tool.
#[test]
fn the_status_bar_show_choice_is_checked_and_saved() {
    let bar = status_readout_app();
    let mut app = bar.app();
    assert_eq!(app.run("view.statusBarShow", json!({"show": "dateTime"})).unwrap(), json!("dateTime"));
    for bad in [json!({}), json!({"show": "zoom"}), json!({"show": 2}), json!({"show": null}), json!({"show": "DateTime"})] {
        let err = app.run("view.statusBarShow", bad.clone()).unwrap_err();
        assert!(err.contains("`show` must be one of artboardName, currentTool, dateTime, undos, colorProfile"), "{bad}: {err}");
        assert_eq!(app.ui.status_bar_show, super::StatusBarShow::DateTime, "{bad} leaves the choice");
    }
    let saved = serde_json::to_value(&app.ui).unwrap();
    assert_eq!(saved["status_bar_show"], json!("dateTime"));
    let read: crate::state::UiState = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(read.status_bar_show, super::StatusBarShow::DateTime);
    for (stored, shown) in [
        (json!("colorProfile"), super::StatusBarShow::ColorProfile),
        (json!("zoom"), super::StatusBarShow::CurrentTool),
        (json!(7), super::StatusBarShow::CurrentTool),
    ] {
        let mut v = saved.clone();
        v["status_bar_show"] = stored;
        assert_eq!(serde_json::from_value::<crate::state::UiState>(v).unwrap().status_bar_show, shown);
    }
    let mut v = saved;
    v.as_object_mut().unwrap().remove("status_bar_show");
    assert_eq!(
        serde_json::from_value::<crate::state::UiState>(v).unwrap().status_bar_show,
        super::StatusBarShow::CurrentTool,
        "state saved before it"
    );
}

/// The status bar's Rotation box shows the view's angle: a preset angle shows its row's label, an angle between the
/// presets shows rounded to a whole degree, and a pick from the list still turns the view.
#[test]
fn the_status_bar_rotation_box_shows_the_view_angle() {
    let mut bar = status_readout_app();
    let rotation = |bar: &mut Shown, angle: f64| {
        bar.app().run("view.rotate", json!({ "angle": angle })).unwrap();
        let rotation = bar.settle().find("Rotation").unwrap_or_else(|| panic!("the status bar has the Rotation box"));
        let value = bar.tree().value_of(rotation.node).map(str::to_owned);
        (rotation, value)
    };
    for (angle, shown) in [(17.0, "17°"), (37.4, "37°"), (-0.3, "0°"), (-122.6, "-123°")] {
        let (_, value) = rotation(&mut bar, angle);
        assert_eq!(value.as_deref(), Some(shown), "the box at {angle}°");
        assert!(bar.texts().iter().any(|t| t.text == shown), "the box draws {shown}");
    }
    let (_, value) = rotation(&mut bar, 45.0);
    assert_eq!(value.as_deref(), Some("45°"));
    // From an angle between the presets, the list still turns the view to the row picked.
    let (opener, _) = rotation(&mut bar, 17.0);
    bar.click_on(&opener).settle();
    bar.click("-45°").settle();
    assert_eq!(bar.app().view().map(|v| v.rotation), Some(-45.0));
    let rotation = bar.find("Rotation").unwrap_or_else(|| panic!("the status bar has the Rotation box"));
    assert_eq!(bar.tree().value_of(rotation.node), Some("-45°"));
}

#[test]
fn the_status_bar_rotation_picker_requires_a_document_view() {
    let mut bar = status_readout_app();
    bar.app().run("file.close", json!({})).unwrap();
    assert!(bar.app().view().is_none());
    bar.settle().click("Rotation").settle();
    assert!(bar.find("-45°").is_none(), "the picker stays closed without a view");

    bar.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    bar.settle().click("Rotation").settle();
    bar.click("-45°").settle();
    assert_eq!(bar.app().view().map(|v| v.rotation), Some(-45.0));
}

/// While background work runs the status bar shows it where the message was, with the count of the jobs after the
/// first, and the message of the work's result takes the same place when it ends. Screen readers find the progress.
#[test]
fn background_activity_keeps_the_status_message_origin() {
    let mut bar = status_readout_app();
    let before = status_text(&status_readout_frame(&mut bar), "Saved recovery data").at.x;
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let mut app = bar.app();
        app.services.write_shared = Some(std::sync::Arc::new(|_, _| Ok(())));
        crate::background::run(
            &mut app,
            true,
            "Saving test.vectorcraft".to_owned(),
            None,
            move |_| {
                rx.recv().unwrap();
                Ok(json!({}))
            },
            |app, result| {
                app.status("Saved recovery data for Untitled-1");
                result
            },
        )
        .unwrap();
    }
    let busy = status_readout_frame(&mut bar);
    assert_eq!(status_text(&busy, "Saving test.vectorcraft").at.x, before, "the work shows where the message was");
    crate::background::run(&mut bar.app(), true, "Exporting test.svg".to_owned(), None, |_| Ok(json!({})), |_, result| result).unwrap();
    let several = status_readout_frame(&mut bar);
    let message = status_text(&several, "Saving test.vectorcraft");
    assert!(message.text.ends_with("(+1)"), "{message:?}");
    assert_eq!(message.at.x, before);
    assert!(!bar.fixture.by_role(Role::PROGRESS_INDICATOR).is_empty(), "the busy progress stays accessible: {:?}", bar.names());
    tx.send(()).unwrap();
    crate::background::wait_all(&mut bar.app());
    let after = status_readout_frame(&mut bar);
    assert_eq!(status_text(&after, "Saved recovery data").at.x, before, "the result's message takes the same place");
}

/// Artboard navigation updates the active artboard and fitted view together.
#[test]
fn the_artboard_navigator_goes_to_artboards_and_fitting_shows_the_current_one() {
    use craft_geom::Point;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    // Three 200 × 100 artboards in a row, centred at x = 100, 320 and 540.
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("artboard.new", json!({})).unwrap();
    app.run("artboard.new", json!({})).unwrap();
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(460.0, 260.0));
    let mut bar = status_shown(app);
    // Where the view is once the canvas has drawn.
    let at = |bar: &mut Shown| {
        bar.canvas_pass();
        let app = bar.app();
        let view = app.view().unwrap();
        (view.artboard, view.center)
    };
    bar.click("Next Artboard");
    assert_eq!(at(&mut bar), (1, Point::new(320.0, 50.0)), "next");
    bar.click("Last Artboard");
    assert_eq!(at(&mut bar), (2, Point::new(540.0, 50.0)), "last");
    bar.click("Previous Artboard");
    assert_eq!(at(&mut bar), (1, Point::new(320.0, 50.0)), "previous");
    // Fit Artboard in Window and Actual Size show the navigator's artboard.
    bar.app().run("view.setZoom", json!({"zoom": 300, "center": [0, 0]})).unwrap();
    bar.app().run("view.fitArtboard", json!({})).unwrap();
    assert_eq!(at(&mut bar), (1, Point::new(320.0, 50.0)));
    bar.app().run("view.actualSize", json!({})).unwrap();
    let center = at(&mut bar).1;
    let baseline = crate::state::zoom_baseline(bar.app().print_ppi());
    assert_eq!((center, bar.app().view().unwrap().zoom), (Point::new(320.0, 50.0), baseline));
    bar.click("First Artboard");
    assert_eq!(at(&mut bar), (0, Point::new(100.0, 50.0)), "first");
    // The command also takes an index, clamped to the last artboard.
    let mut app = bar.app();
    assert_eq!(app.run("view.goToArtboard", json!({"index": 9})), Ok(json!({"index": 2})));
    assert!(app.run("view.goToArtboard", json!({"index": "sideways"})).is_err());
}

/// Read the painted coordinates while checking that drawing never changes the source
/// position, document, selection or either branch of its edit history.
fn assert_status_coordinates(bar: &mut Shown, expected: Option<&str>) {
    let read = |app: &crate::VectorcraftApp| {
        let state =
            app.session.active().map(|st| (st.doc.clone(), st.selection.clone(), st.history.undo.len(), st.history.redo.len(), st.is_dirty()));
        (app.hover_doc, state)
    };
    let (hover, before) = read(&bar.app());
    let texts = status_readout_frame(bar);
    let coordinates: Vec<&str> =
        texts.iter().filter_map(|t| (t.text.starts_with("X: ") || t.text.starts_with("Y: ")).then_some(t.text.as_str())).collect();
    let expected: Vec<&str> = expected.into_iter().flat_map(|text| text.split("  ")).collect();
    assert_eq!(coordinates, expected, "{texts:?}");
    let (hover_after, after) = read(&bar.app());
    assert_eq!(hover_after, hover, "tools still receive the absolute document position");
    assert_eq!(after, before, "painting is read-only");
}

#[test]
fn status_coordinates_follow_global_ruler_origins_and_general_units() {
    use craft_geom::Point;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("view.globalRulers", json!({"global": true})).unwrap();
    app.session.active_mut().unwrap().mark_saved();
    app.hover_doc = Some(Point::new(72.0, 144.0));
    let mut bar = status_shown(app);
    assert_status_coordinates(&mut bar, Some("X: 72.00 pt  Y: 144.00 pt"));
    bar.app().run("document.setRulerOrigin", json!({"x": 36, "y": 72})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 36.00 pt  Y: 72.00 pt"));
    bar.app().run("document.setRulerOrigin", json!({"x": -72, "y": 216})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 144.00 pt  Y: -72.00 pt"));
    bar.app().run("document.setUnits", json!({"units": "Inches"})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 2.00 in  Y: -1.00 in"));
    bar.app().run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 50.80 mm  Y: -25.40 mm"));
    bar.app().run("document.resetRulerOrigin", json!({})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 25.40 mm  Y: 50.80 mm"));
    // Keep a nonempty Redo branch as well as Undo while painting.
    bar.app().run("edit.undo", json!({})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 50.80 mm  Y: -25.40 mm"));
}

#[test]
fn status_coordinates_follow_the_active_artboard_and_ruler_mode() {
    use craft_geom::Point;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("artboard.new", json!({"x": 700, "y": -250, "width": 200, "height": 150})).unwrap();
    app.hover_doc = Some(Point::new(760.0, -210.0));
    app.run("document.setRulerOrigin", json!({"artboard": 0, "x": 25, "y": 30})).unwrap();
    app.run("view.goToArtboard", json!({"index": 0})).unwrap();
    let mut bar = status_shown(app);
    assert_status_coordinates(&mut bar, Some("X: 735.00 pt  Y: -240.00 pt"));
    bar.app().run("view.goToArtboard", json!({"index": 1})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 60.00 pt  Y: 40.00 pt"));
    bar.app().run("document.setRulerOrigin", json!({"artboard": 1, "x": 800, "y": -190})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: -40.00 pt  Y: -20.00 pt"));
    bar.app().run("view.globalRulers", json!({"global": true})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 760.00 pt  Y: -210.00 pt"));
    bar.app().run("document.setRulerOrigin", json!({"x": -20, "y": -10})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 780.00 pt  Y: -200.00 pt"));
    bar.app().run("view.globalRulers", json!({"global": false})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: -40.00 pt  Y: -20.00 pt"));
    bar.app().run("document.resetRulerOrigin", json!({"artboard": 1})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 60.00 pt  Y: 40.00 pt"));
    bar.app().run("view.goToArtboard", json!({"index": 0})).unwrap();
    assert_status_coordinates(&mut bar, Some("X: 735.00 pt  Y: -240.00 pt"));
}

#[test]
fn status_coordinates_handle_missing_pointer_or_document() {
    let mut bar = status_shown(crate::VectorcraftApp::new(Session::new(), Default::default()));
    assert_status_coordinates(&mut bar, None);
    bar.app().hover_doc = Some(craft_geom::Point::new(42.0, -21.0));
    assert_status_coordinates(&mut bar, Some("X: 42.00 pt  Y: -21.00 pt"));
    {
        let mut app = bar.app();
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("document.setRulerOrigin", json!({"x": 10, "y": 20})).unwrap();
        app.hover_doc = None;
    }
    assert_status_coordinates(&mut bar, None);
}

#[test]
fn status_coordinates_keep_the_inspected_point_relative_after_an_origin_change() {
    let mut bar = status_readout_app();
    {
        let mut app = bar.app();
        app.run("view.globalRulers", json!({"global": true})).unwrap();
        app.run("document.setRulerOrigin", json!({"x": 36, "y": 72})).unwrap();
        app.hover_doc = Some(craft_geom::Point::new(72.0, 144.0));
    }
    // PLAN: the readouts keep no hovered value once the pointer leaves the canvas (the retention memory is gone, :777's verdict), so the point stays inspected through `hover_doc`.
    let inspecting = status_readout_frame(&mut bar);
    assert_eq!(status_text(&inspecting, "X:").text, "X: 36.00 pt");
    assert_eq!(status_text(&inspecting, "Y:").text, "Y: 72.00 pt");
    bar.app().run("document.setRulerOrigin", json!({"x": -72, "y": 216})).unwrap();
    let before = bar.app().session.active().unwrap().doc.clone();
    let inspecting = status_readout_frame(&mut bar);
    assert_eq!(status_text(&inspecting, "X:").text, "X: 144.00 pt");
    assert_eq!(status_text(&inspecting, "Y:").text, "Y: -72.00 pt");
    assert_eq!(bar.app().hover_doc, Some(craft_geom::Point::new(72.0, 144.0)), "the readouts never change the absolute canvas hover state");
    assert_eq!(bar.app().session.active().unwrap().doc, before, "painting is read-only");
    bar.app().hover_doc = None;
    let gone = status_readout_frame(&mut bar);
    assert!(!gone.iter().any(|field| field.text.starts_with("X:") || field.text.starts_with("Y:")));
}

/// The navigator shows the active artboard's number and name, and its list shows every artboard
/// by number and name. Choosing one goes to it as the navigator's buttons do
/// (`view.goToArtboard`): it becomes the active artboard and the Artboard tool's, the view
/// centers on it, and the list closes.
#[test]
fn the_artboard_navigator_lists_the_artboards_by_number_and_name() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "name": "Front"})).unwrap();
    app.run("artboard.setProps", json!({"index": 1, "name": "Back"})).unwrap();
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(460.0, 260.0));
    app.select_tool("artboard");
    app.run("view.goToArtboard", json!({"index": 1})).unwrap();
    let first = app.session.active().unwrap().doc.artboards[0].rect.center();
    let mut bar = status_shown(app);
    bar.room(egui::vec2(1200.0, 600.0));
    let entries = ["1  Front", "2  Back", "3  Artboard 3"];
    bar.settle();
    assert!(bar.shows("2  Back"), "the field shows artboard 2's number and name: {:?}", bar.names());
    assert!(bar.find("1  Front").is_none(), "the list is closed: {:?}", bar.names());
    bar.click("Artboard");
    let rows: Vec<Target> = entries.iter().map(|e| bar.find(e).unwrap_or_else(|| panic!("the list shows {e:?}: {:?}", bar.names()))).collect();
    assert_eq!(rows.len(), 3);
    assert!(rows.windows(2).all(|w| w[0].rect.bottom() <= w[1].rect.top()), "the rows in the artboards' order: {rows:?}");
    bar.click_on(&rows[0]);
    bar.canvas_pass();
    {
        let app = bar.app();
        let view = app.view().unwrap();
        assert_eq!((view.artboard, view.center), (0, first), "Front, fitted in the window");
        assert_eq!(app.session.tool_options()["active"], json!(0));
    }
    bar.settle();
    assert!(bar.shows("1  Front"), "{:?}", bar.names());
    assert!(bar.find("2  Back").is_none(), "the list closed: {:?}", bar.names());
}

/// Where the artboard flows keep the canvas: below the strip the tabs and the status bar take at the top of their
/// fixture, and left of Properties, so no click of theirs lands on it.
const ARTBOARD_CANVAS: egui::Rect = egui::Rect { min: egui::pos2(0.0, 60.0), max: egui::pos2(800.0, 300.0) };

/// The room the artboard flows draw the status bar, the tabs and Properties in.
const ARTBOARD_ROOM: egui::Vec2 = egui::vec2(1200.0, 700.0);

/// Properties docked at the right, as the window shows it.
fn properties(app: &mut crate::VectorcraftApp, ui: &mut egui::Ui) {
    egui::Panel::right("navigation-properties").exact_size(300.0).show(ui, |ui| crate::panels::properties::show(app, ui));
}

fn artboard_navigation_app(tool: &str) -> (Shown, vectorcraft_doc::NodeId) {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.view_mut().unwrap().rect = ARTBOARD_CANVAS;
    app.select_tool(tool);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    (Shown::new(app, ARTBOARD_ROOM, super::status_bar), vectorcraft_doc::NodeId(id))
}

/// Click the actual status-bar Next control, without sending a canvas pointer event.
fn artboard_navigation_next(bar: &mut Shown) {
    bar.draw(super::status_bar);
    let next = bar.named("Next Artboard");
    assert!(!bar.app().view().unwrap().rect.contains(next.center()));
    bar.click_on(&next);
    bar.canvas_pass();
}

/// Properties' Delete Artboard button, once Properties shows the board named `shown`.
fn properties_delete(bar: &mut Shown, shown: &str) -> Target {
    bar.draw(properties);
    bar.settle();
    assert!(bar.shows(shown), "Properties shows the board {shown:?}: {:?}", bar.names());
    let delete = bar.named("Delete Artboard");
    assert!(!bar.app().view().unwrap().rect.contains(delete.center()));
    delete
}

/// Delete the shown artboard with `key`, or with Properties' Delete Artboard button.
fn trigger_artboard_delete(bar: &mut Shown, key: Option<egui::Key>, before: &vectorcraft_doc::Document) {
    if let Some(key) = key {
        key_through_the_app(&mut bar.app(), key, egui::Modifiers::NONE);
    } else {
        let delete = properties_delete(bar, &before.artboards[1].name);
        bar.click_on(&delete);
    }
}

/// None clicks Properties' Delete Artboard; Some routes the real key through shortcuts.
fn artboard_navigation_delete(key: Option<egui::Key>) {
    for multiple in [false, true] {
        artboard_navigation_delete_case(key, multiple);
    }
}

fn artboard_navigation_delete_case(key: Option<egui::Key>, multiple: bool) {
    let (mut bar, id) = artboard_navigation_app("artboard");
    let (before, selection, undo) = {
        let mut app = bar.app();
        let selected = if multiple { json!([0, 2]) } else { json!([0]) };
        app.session.set_tool_option("selected", &selected);
        assert_eq!(app.view().unwrap().artboard, 0);
        assert_eq!(app.session.tool_options()["active"], json!(0));
        assert_eq!(app.session.tool_options()["selected"], selected);
        app.session.active_mut().unwrap().mark_saved();
        let st = app.session.active().unwrap();
        (st.doc.clone(), st.selection.clone(), st.history.undo.len())
    };
    navigate_to_next_board(&mut bar, &before, &selection, undo);
    delete_navigated_board(&mut bar, key, id, &before, &selection, undo);
}

fn navigate_to_next_board(bar: &mut Shown, before: &vectorcraft_doc::Document, selection: &vectorcraft_doc::Selection, undo: usize) {
    artboard_navigation_next(bar);
    let app = bar.app();
    assert_eq!(app.view().unwrap().artboard, 1, "Next shows board 2");
    assert_eq!(app.session.tool_options()["active"], json!(1), "Next must change the destructive target before deletion");
    assert_eq!(app.session.tool_options()["selected"], json!([1]), "navigation replaces the old artboard multiselection");
    assert_eq!(app.view().unwrap().center, before.artboards[1].rect.center());
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.as_ref(), before, "navigation only changes view and tool state");
    assert_eq!(&st.selection, selection, "ordinary artwork stays selected");
    assert_eq!(st.history.undo.len(), undo);
    assert!(st.history.redo.is_empty());
    assert!(!st.is_dirty());
}

fn delete_navigated_board(
    bar: &mut Shown,
    key: Option<egui::Key>,
    id: vectorcraft_doc::NodeId,
    before: &vectorcraft_doc::Document,
    selection: &vectorcraft_doc::Selection,
    undo: usize,
) {
    trigger_artboard_delete(bar, key, before);
    let mut app = bar.app();
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.artboards, vec![before.artboards[0].clone(), before.artboards[2].clone()], "first and third original board records survive");
    assert_eq!(st.doc.node(id), before.node(id), "selected artwork survives unchanged");
    assert_eq!(&st.selection, selection);
    assert_eq!(st.history.undo.len(), undo + 1);
    assert_eq!(st.history.undo.last().unwrap().label, "Delete Artboard");
    assert!(st.history.redo.is_empty());
    assert!(st.is_dirty());
    let deleted = st.doc.clone();
    app.run("edit.undo", json!({})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.as_ref(), before, "one Undo restores every board and the artwork");
    assert_eq!(&st.selection, selection);
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, 1));
    assert!(!st.is_dirty());
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, deleted);
}

#[test]
fn artboard_navigation_next_then_delete_uses_shown_board() {
    artboard_navigation_delete(Some(egui::Key::Delete));
}

#[test]
fn artboard_navigation_next_then_backspace_uses_shown_board() {
    artboard_navigation_delete(Some(egui::Key::Backspace));
}

#[test]
fn artboard_navigation_next_then_properties_delete_uses_shown_board() {
    artboard_navigation_delete(None);
}

/// Navigating artboards preserves other tools, their selections and undo history.
#[test]
fn artboard_navigation_preserves_other_tools_selection_and_history() {
    for tool in ["selection", "rectangle"] {
        let (mut bar, _) = artboard_navigation_app(tool);
        let (redo, before, selection, history, options) = {
            let mut app = bar.app();
            app.run("object.move", json!({"dx": 7, "dy": 9})).unwrap();
            let redo = app.session.active().unwrap().doc.clone();
            app.run("edit.undo", json!({})).unwrap();
            app.session.active_mut().unwrap().mark_saved();
            let st = app.session.active().unwrap();
            let before = st.doc.clone();
            let selection = st.selection.clone();
            let history = (st.history.undo.len(), st.history.redo.len());
            assert_eq!(history.1, 1);
            (redo, before, selection, history, app.session.tool_options())
        };

        artboard_navigation_next(&mut bar);

        let mut app = bar.app();
        assert_eq!(app.view().unwrap().artboard, 1);
        assert_eq!(app.view().unwrap().center, before.artboards[1].rect.center());
        assert_eq!(app.session.tool_id(), tool);
        assert_eq!(app.session.tool_options(), options);
        let st = app.session.active().unwrap();
        assert_eq!(st.doc, before);
        assert_eq!(st.selection, selection);
        assert_eq!((st.history.undo.len(), st.history.redo.len()), history);
        assert!(!st.is_dirty());
        app.run("edit.redo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc, redo, "navigation preserves the original Redo branch");
    }
}

#[test]
fn the_tab_title_names_the_opacity_mask_while_it_is_edited() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    let title = |s: &Session| super::tab_title(s.active().unwrap(), 1.0, false, None);
    assert!(title(&s).ends_with("(RGB/Preview)"), "{}", title(&s));
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    assert!(title(&s).ends_with("(<Opacity Mask>/Opacity Mask)"), "{}", title(&s));
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    assert!(title(&s).ends_with("(RGB/Preview)"));
}

/// #3797: each document's tab names its own Outline or Preview.
#[test]
fn only_the_outlined_documents_tab_reads_outline() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.run("view.outline", json!({})).unwrap();
    let titles: Vec<String> = (0..app.session.documents().len()).filter_map(|i| super::document_window_title(&app, (i, 1))).collect();
    assert!(titles[0].ends_with("(RGB/Preview)"), "{titles:?}");
    assert!(titles[1].ends_with("(RGB/Outline)"), "{titles:?}");
}

/// The Control bar shown alone over `app`, in a window 1600 points wide.
fn control_shown(app: crate::VectorcraftApp) -> Shown {
    Shown::new(app, egui::vec2(1600.0, 300.0), super::control_bar)
}

/// Clicks the switch `name` on and off again: each click sets the preference that `value` reads and asks the host to
/// save it, and the switch shows it.
fn switches_its_preference(bar: &mut Shown, name: &str, value: fn(&vectorcraft_engine::Prefs) -> bool) {
    bar.app().take_prefs_changed();
    for want in [true, false] {
        bar.click(name).settle();
        assert_eq!(value(&bar.app().session.prefs), want, "a click on {name} sets the preference");
        assert!(bar.app().take_prefs_changed(), "a click on {name} asks the host to save the preferences");
        let target = bar.named(name);
        assert_eq!(bar.checked(&target), want, "{name} shows the preference");
    }
}

/// While the Width tool is active, the Control bar has the switch of the start arrow preference; with another tool it
/// does not.
#[test]
fn the_width_tools_start_arrow_switch_sets_its_preference() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let name = "Start Arrow";
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("selection");
    let mut bar = control_shown(app);
    bar.settle();
    assert!(bar.find(name).is_none(), "the Selection tool has no start arrow");
    bar.app().select_tool("width");
    bar.settle();
    switches_its_preference(&mut bar, name, |prefs| prefs.width_tool_start_arrow);
}

/// The Control bar over a new document with `tool` active, in English.
fn tool_bar(tool: &str) -> Shown {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool(tool);
    let mut bar = control_shown(app);
    bar.room(egui::vec2(1600.0, 700.0)).settle();
    bar
}

/// Each row of the Pen Options menu turns its preference the other way, saves it, and shows it when the menu opens
/// again. Auto Add/Delete is on while Disable Auto Add/Delete is off.
#[test]
fn the_pen_options_menu_sets_the_pens_preferences() {
    let mut bar = tool_bar("pen");
    for (label, key, off) in [("Rubber Band", "penRubberBand", json!(false)), ("Auto Add/Delete", "disableAutoAddDelete", json!(true))] {
        for on in [false, true] {
            bar.click("Pen Options").settle();
            let row = bar.named(label);
            assert_eq!(bar.checked(&row), !on, "{label} before the click");
            bar.click_on(&row).settle();
            let value = bar.app().run("prefs.get", json!({ "key": key })).unwrap();
            assert_eq!(value == off, !on, "{label} sets {key}");
            assert_eq!(bar.app().ui.engine_prefs[key], value, "{key} is saved");
            assert!(bar.find(label).is_none(), "{label} closes the menu");
        }
    }
}

/// The Curvature tool's Rubber Band and the Scissors tool's Show Nearest Cut Point are switches in the Control bar: a
/// click sets the preference, and the switch follows a change made anywhere else.
#[test]
fn the_curvature_and_scissors_switches_set_their_preferences() {
    for (tool, name, key) in
        [("curvature", "Rubber Band", "curvatureRubberBand"), ("scissors", "Show Nearest Cut Point", "highlightNearestScissorsCut")]
    {
        let mut bar = tool_bar(tool);
        let before = bar.app().run("prefs.get", json!({ "key": key })).unwrap() == json!(true);
        let shown = bar.named(name);
        assert_eq!(bar.checked(&shown), before, "{name} shows the preference");
        bar.click(name).settle();
        assert_eq!(bar.app().run("prefs.get", json!({ "key": key })).unwrap(), json!(!before), "a click on {name} sets {key}");
        assert_eq!(bar.app().ui.engine_prefs[key], json!(!before), "{key} is saved");
        let shown = bar.named(name);
        assert_eq!(bar.checked(&shown), !before);
        bar.app().run("prefs.set", json!({ "key": key, "value": before })).unwrap();
        bar.settle();
        let shown = bar.named(name);
        assert_eq!(bar.checked(&shown), before, "{name} follows the preference");
    }
}

/// The options of the Pen, Curvature and Scissors tools show only while their own tool is active, with the bar's Tool
/// Options on.
#[test]
fn the_pen_curvature_and_scissors_options_show_only_with_their_tool() {
    let mut bar = tool_bar("selection");
    let names = ["Pen Options", "Rubber Band", "Show Nearest Cut Point"];
    for (tool, own) in [("selection", None), ("pen", Some(0)), ("curvature", Some(1)), ("scissors", Some(2)), ("smartPen", None)] {
        bar.app().select_tool(tool);
        bar.settle();
        let shown = names.map(|name| bar.find(name).is_some());
        assert_eq!(shown, std::array::from_fn(|i| Some(i) == own), "{tool}");
    }
    bar.app().select_tool("scissors");
    bar.app().run("window.control.options", json!({"group": "toolOptions", "visible": false})).unwrap();
    bar.settle();
    assert!(bar.find("Show Nearest Cut Point").is_none(), "Tool Options is off");
}

/// A narrow bar leaves the Snapping menu out before the active tool's switch.
#[test]
fn the_scissors_switch_outlasts_snapping_in_a_narrow_bar() {
    let mut bar = tool_bar("scissors");
    let seen = control_bar_widths(&mut bar, &["Show Nearest Cut Point", "Snapping"]);
    assert!(seen.iter().any(|shown| shown[0] && shown[1]), "a wide bar shows both");
    assert!(seen.iter().any(|shown| shown[0] && !shown[1]), "some width shows the switch without Snapping");
    assert!(seen.iter().all(|shown| shown[0] || !shown[1]), "Snapping leaves first");
}

/// The start arrow switch has no other place, so the Control bar shows it whole before the panel menu from 400 points
/// up, with an object selected, and takes its clicks at 400.
#[test]
fn a_narrow_control_bar_keeps_the_start_arrow_switch() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let name = "Start Arrow";
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    app.select_tool("width");
    let mut bar = control_shown(app);
    for width in (400..=1600).rev().step_by(50) {
        bar.room(egui::vec2(width as f32, 300.0)).settle();
        let (switch, menu) = (bar.named(name).rect, bar.named("Panel menu").rect);
        assert!(switch.min.x >= 0.0 && switch.max.x <= menu.min.x, "{width}: the switch {switch:?} lies before the panel menu {menu:?}");
    }
    switches_its_preference(&mut bar, name, |prefs| prefs.width_tool_start_arrow);
}

/// While anchor points are selected, the Control bar has the switch of the interpolation preference; it has none for a
/// path selected as a whole. A narrow bar leaves the switch out before the anchor buttons.
#[test]
fn the_interpolate_switch_shows_with_selected_anchor_points() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let name = "Interpolate Control Points When Moving Anchors";
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("path.create", json!({"anchors": [{"x": 10, "y": 10}, {"x": 90, "y": 10}, {"x": 90, "y": 90}]})).unwrap()["id"].clone();
    app.select_tool("directSelection");
    let mut bar = control_shown(app);
    bar.settle();
    assert!(bar.find("Convert Selected Anchor Points to Corner").is_some(), "the whole path shows the convert buttons");
    assert!(bar.find(name).is_none(), "the whole path has no switch");
    bar.app().run("select.anchors", json!({"id": id, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    bar.settle();
    switches_its_preference(&mut bar, name, |prefs| prefs.interpolate_control_points);

    let seen = control_bar_widths(&mut bar, &[name, "Remove Anchor Points"]);
    assert!(seen.iter().all(|shown| !shown[0] || shown[1]), "the switch leaves before the anchor buttons");
    assert!(seen.iter().any(|shown| shown[1] && !shown[0]), "some width shows the anchor buttons without the switch");
}

/// The Control slot, which replays while its inputs stay the same, follows the interpolation preference its switch shows.
#[test]
fn the_control_slot_follows_the_interpolate_preference() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    let before = super::control_version(&app, &ctx).expect("the slot has a version");
    assert_eq!(super::control_version(&app, &ctx), Some(before));
    app.run("prefs.set", json!({"key": "interpolateControlPoints", "value": true})).unwrap();
    assert_ne!(super::control_version(&app, &ctx), Some(before));
}

/// The Control bar over a new document with one open path and the Direct Selection tool, in a window with room for a
/// menu, and the path's id. Nothing is selected.
fn direct_selection_bar() -> (Shown, serde_json::Value) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("path.create", json!({"anchors": [{"x": 10, "y": 10}, {"x": 90, "y": 10}, {"x": 90, "y": 90}]})).unwrap()["id"].clone();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("directSelection");
    let mut bar = control_shown(app);
    bar.room(egui::vec2(2400.0, 500.0)).settle();
    (bar, id)
}

/// Each row of the Point Options menu turns its preference the other way, which `prefs.get` and the saved preferences
/// then hold, and shows it when the menu opens again. The other three stay as they were.
#[test]
fn the_point_options_menu_sets_each_preference() {
    let (mut bar, _) = direct_selection_bar();
    let rows = [
        ("Show Handles When Multiple Anchors Are Selected", "showHandlesMultipleAnchors", false),
        ("Delete Removes Anchor Points and Keeps Paths Joined", "deleteKeepsPathsJoined", true),
        ("Double-Click Adds Anchor Points", "doubleClickAddsAnchorPoints", true),
        ("Keep Handle Angles When Reshaping Segments", "reshapeKeepsHandleAngles", true),
    ];
    let values = |bar: &Shown| rows.map(|(_, key, _)| bar.app().run("prefs.get", json!({ "key": key })).unwrap());
    for (i, (label, key, want)) in rows.into_iter().enumerate() {
        let mut expected = values(&bar);
        bar.click("Point Options").settle();
        let row = bar.named(label);
        assert_eq!(bar.checked(&row), !want, "{label} before the click");
        bar.click_on(&row).settle();
        expected[i] = json!(want);
        assert_eq!(values(&bar), expected, "{label} changes its own preference");
        assert_eq!(bar.app().ui.engine_prefs[key], json!(want), "{label} is saved");
        bar.click("Point Options").settle();
        let row = bar.named(label);
        assert_eq!(bar.checked(&row), want, "{label} after the click");
        bar.key(egui::Key::Escape).settle();
    }
}

/// The Point Options menu shows a change made in Preferences or by `prefs.set`.
#[test]
fn the_point_options_menu_follows_the_preferences() {
    let (mut bar, _) = direct_selection_bar();
    bar.app().run("prefs.set", json!({"values": {"showHandlesMultipleAnchors": false, "reshapeKeepsHandleAngles": true}})).unwrap();
    bar.settle().click("Point Options").settle();
    for (label, on) in [
        ("Show Handles When Multiple Anchors Are Selected", false),
        ("Double-Click Adds Anchor Points", false),
        ("Keep Handle Angles When Reshaping Segments", true),
    ] {
        let row = bar.named(label);
        assert_eq!(bar.checked(&row), on, "{label}");
    }
}

/// The Point Options menu shows only with the Direct Selection tool, a document open and the bar's Tool Options on, with
/// or without the anchor buttons beside it.
#[test]
fn the_point_options_menu_shows_only_with_direct_selection() {
    let (mut bar, id) = direct_selection_bar();
    let shows = |bar: &mut Shown| bar.settle().find("Point Options").is_some();
    assert!(shows(&mut bar), "nothing is selected");
    bar.app().run("select.anchors", json!({"id": id, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    assert!(shows(&mut bar), "an anchor point is selected");
    assert!(bar.find("Remove Anchor Points").is_some());
    for tool in ["selection", "groupSelection", "anchorPoint", "pen"] {
        bar.app().select_tool(tool);
        assert!(!shows(&mut bar), "{tool}");
    }
    bar.app().select_tool("directSelection");
    assert!(shows(&mut bar), "the menu comes back with the tool");
    for (group, menu) in [("anchors", true), ("toolOptions", false)] {
        bar.app().run("window.control.options", json!({"group": group, "visible": false})).unwrap();
        assert_eq!(shows(&mut bar), menu, "{group} is off");
        bar.app().run("window.control.options", json!({"group": group, "visible": true})).unwrap();
        assert!(shows(&mut bar), "{group} is on again");
    }
    // A saved document closes without a question.
    bar.app().session.active_mut().unwrap().mark_saved();
    bar.app().run("file.close", json!({})).unwrap();
    assert!(bar.app().session.active().is_none());
    assert!(!shows(&mut bar), "no document is open");
}

/// With an anchor point selected, a narrow bar leaves Snapping out before the Point Options menu, and the menu before the
/// Interpolate switch and the anchor buttons.
#[test]
fn the_point_options_menu_leaves_a_narrow_bar_between_snapping_and_interpolate() {
    let (mut bar, id) = direct_selection_bar();
    bar.app().run("select.anchors", json!({"id": id, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let names = ["Point Options", "Snapping", "Interpolate Control Points When Moving Anchors", "Remove Anchor Points"];
    let seen = control_bar_widths_from(&mut bar, &names, 3000);
    assert!(seen.iter().any(|shown| shown.iter().all(|shows| *shows)), "a wide bar shows them all");
    assert!(seen.iter().any(|shown| shown[0] && !shown[1]), "some width shows the menu without Snapping");
    assert!(seen.iter().all(|shown| !shown[1] || shown[0]), "Snapping leaves before the menu");
    assert!(seen.iter().any(|shown| !shown[0] && shown[2] && shown[3]), "some width shows the anchor controls without the menu");
    assert!(seen.iter().all(|shown| !shown[0] || shown[2] && shown[3]), "the menu leaves before the anchor controls");
}

/// Once its label has left the bar, the Interpolate switch stands as far from the last anchor button as the anchor buttons
/// stand from each other. The Point Options menu stands farther from the button before it, whether anchor points or a
/// whole path are selected.
#[test]
fn the_interpolate_switch_and_the_point_options_menu_keep_clear_of_the_anchor_buttons() {
    /// The distance from the end of the control named `before` to the start of the one named `after`, when both show.
    fn between(bar: &Shown, before: &str, after: &str) -> Option<f32> {
        Some(bar.find(after)?.rect.left() - bar.find(before)?.rect.right())
    }
    let (join, cut) = ("Connect Selected End Points", "Cut Path at Selected Anchor Points");
    let (switch, menu) = ("Interpolate Control Points When Moving Anchors", "Point Options");
    let (mut bar, id) = direct_selection_bar();
    bar.app().run("select.anchors", json!({"id": id, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    bar.settle();
    let gap = between(&bar, join, cut).expect("the anchor buttons show");
    assert!(gap > 0.0, "the anchor buttons stand apart");
    let labeled = between(&bar, cut, switch).expect("a wide bar shows the switch");
    let mut least = labeled;
    for width in (8..=24).rev().map(|hundreds| hundreds as f32 * 100.0) {
        bar.room(egui::vec2(width, 500.0)).settle();
        least = between(&bar, cut, switch).map_or(least, |distance| least.min(distance));
        if let Some(distance) = between(&bar, switch, menu) {
            assert!(distance > gap, "at {width} the menu is {distance} from the switch, the anchor buttons {gap} apart");
        }
    }
    assert!(least < labeled, "some width shows the switch without its label");
    assert!((least - gap).abs() < 0.5, "the switch is {least} from the anchor buttons, which are {gap} apart");

    bar.room(egui::vec2(2400.0, 500.0));
    bar.app().run("select.set", json!({"ids": [id]})).unwrap();
    bar.settle();
    assert!(bar.find(cut).is_none(), "a whole path has only the Convert buttons");
    let distance = between(&bar, "Convert Selected Anchor Points to Smooth", menu).expect("the menu shows after the Convert buttons");
    assert!(distance > gap, "the menu is {distance} from the Convert buttons");
}

/// The Control slot, which replays while its inputs stay the same, follows the preferences of the Point Options menu and
/// the Tool Icons style of its button.
#[test]
fn the_control_slot_follows_the_point_options() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    for (key, value) in [
        ("showHandlesMultipleAnchors", json!(false)),
        ("deleteKeepsPathsJoined", json!(true)),
        ("doubleClickAddsAnchorPoints", json!(true)),
        ("reshapeKeepsHandleAngles", json!(true)),
        ("uiToolIcons", json!("current")),
    ] {
        let before = super::control_version(&app, &ctx).expect("the slot has a version");
        assert_eq!(super::control_version(&app, &ctx), Some(before), "nothing changed before {key}");
        app.run("prefs.set", json!({"key": key, "value": value})).unwrap();
        assert_ne!(super::control_version(&app, &ctx), Some(before), "{key}");
    }
}

/// With the Circle tool, the Control bar shows From Center unchecked; a click on it turns the option on and checks
/// it, and a second click turns it off and unchecks it.
#[test]
fn the_circle_tool_s_from_center_checkbox_sets_the_option() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("circle");
    let mut bar = control_shown(app);
    let from_center = |bar: &Shown| bar.app().session.tool_options()["fromCenter"].clone();
    assert_eq!(from_center(&bar), json!(false));
    let target = bar.named("From Center");
    assert!(!bar.checked(&target), "From Center starts unchecked");
    for want in [true, false] {
        bar.click("From Center").settle();
        assert_eq!(from_center(&bar), json!(want));
        let target = bar.named("From Center");
        assert_eq!(bar.checked(&target), want, "the checkbox shows the option");
    }
}

/// As the Control bar narrows, its Smart Guides menu leaves before the Snapping menu, and neither comes back.
#[test]
fn the_control_bar_s_smart_guides_menu_leaves_before_snapping() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    let mut bar = control_shown(app);
    let mut stages = Vec::new();
    for width in (60..=300).rev().map(|w| w as f32 * 10.0) {
        bar.room(egui::vec2(width, 300.0)).settle();
        let stage = (bar.find("Smart Guides Options").is_some(), bar.find("Snapping").is_some());
        if stages.last() != Some(&stage) {
            stages.push(stage);
        }
    }
    assert_eq!(stages, [(true, true), (false, true), (false, false)]);
}

/// In the Control bar's Smart Guides and Snapping menus a group's heading is nearer to its own rows than to the row
/// above it, which belongs to another group.
#[test]
fn the_control_bar_s_snapping_menu_headings_stand_apart_from_the_group_above() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let mut bar = control_shown(app);
    // Tall enough for every row of the menus.
    bar.room(egui::vec2(1600.0, 900.0)).settle();
    for (menu, above, heading, below) in [
        ("Smart Guides Options", "Invoke Distance Guides", "Highlights and Labels", "Object Highlighting"),
        ("Snapping", "Snap to Slices", "Snapping Scope", "Snap Only to the Active Artboard"),
    ] {
        bar.click(menu).settle();
        let [above, title, below] = [above, heading, below].map(|name| bar.find(name).unwrap_or_else(|| panic!("no {name:?} in {menu}")).rect);
        let (before, after) = (title.top() - above.bottom(), below.top() - title.bottom());
        assert!(before > after, "{heading}: {before} points under the row above, {after} over its own rows");
        bar.key(egui::Key::Escape).settle();
    }
}

/// The rows of the Control bar's Smart Guides and Snapping menus show the shortcut their command has now: a new one
/// after a change, and none once it is removed.
#[test]
fn the_control_bar_s_snapping_menus_show_the_current_shortcuts() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(1600.0, 900.0)).settle();
    let shown = |bar: &mut Shown, menu: &str, row: &str| {
        bar.click(menu).settle();
        let node = review_8687_menu_row(bar, row).node;
        let shortcut = bar.tree().shortcut_of(node).map(str::to_owned);
        bar.key(egui::Key::Escape).settle();
        shortcut
    };
    let chord = |text: &str| Some(crate::keymap::chord_text(text));
    assert_eq!(shown(&mut bar, "Smart Guides Options", "Smart Guides"), chord("Cmd+U"));
    assert_eq!(shown(&mut bar, "Smart Guides Options", "Object Highlighting"), None, "a command with no shortcut");
    assert_eq!(shown(&mut bar, "Snapping", "Snap to Tangent"), None, "a row that sets a preference");

    for (menu, row, id) in [
        ("Smart Guides Options", "Smart Guides", "view.smartGuides"),
        ("Smart Guides Options", "Object Highlighting", "view.smartGuides.objectHighlighting"),
        ("Snapping", "Snap to Glyph", "view.snapToGlyph"),
    ] {
        bar.app().run("shortcuts.set", json!({"id": id, "shortcut": "Shift+F11", "force": true})).unwrap();
        bar.settle();
        assert_eq!(shown(&mut bar, menu, row), chord("Shift+F11"), "{row} after a change");
        bar.app().run("shortcuts.set", json!({"id": id, "shortcut": ""})).unwrap();
        bar.settle();
        assert_eq!(shown(&mut bar, menu, row), None, "{row} once its shortcut is removed");
    }

    // A set of angles is a choice of one command, and each has a shortcut of its own.
    let id = craft::keymap::CommandRef::with_params("view.smartGuides.constructionAngles", json!({"angles": "30° Angles"})).key();
    bar.app().run("shortcuts.set", json!({"id": id, "shortcut": "Shift+F11", "force": true})).unwrap();
    bar.settle().click("Smart Guides Options").settle().click("Construction Guide Angles").settle();
    for (row, wanted) in [("30° Angles", chord("Shift+F11")), ("45° Angles", None)] {
        let node = review_8687_menu_row(&bar, row).node;
        assert_eq!(bar.tree().shortcut_of(node), wanted.as_deref(), "{row}");
    }
}

/// With the Rotate tool, the Control bar's Angle Ticks and Level Guides buttons show their preferences pressed or not,
/// and a click flips each one alone. They leave with the tool.
#[test]
fn the_rotate_tool_s_control_bar_switches_angle_ticks_and_level_guides() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.run("prefs.set", json!({"values": {"rotationAngleTicks": false, "rotationLevelGuides": false}})).unwrap();
    app.select_tool("rotate");
    let mut bar = control_shown(app);
    let shown = |bar: &mut Shown, name: &str| {
        let button = bar.named(name);
        bar.tree().toggled_of(button.node)
    };
    for (clicked, want) in [("Angle Ticks", [true, false]), ("Level Guides", [true, true]), ("Angle Ticks", [false, true])] {
        bar.click(clicked).settle();
        let prefs = bar.app().session.prefs.clone();
        assert_eq!([prefs.rotation_angle_ticks, prefs.rotation_level_guides], want, "after a click on {clicked}");
        assert_eq!([shown(&mut bar, "Angle Ticks"), shown(&mut bar, "Level Guides")], want.map(|on| Some(Mixed::Same(on))));
    }
    // A change made elsewhere shows on the bar.
    bar.app().run("prefs.set", json!({"key": "rotationAngleTicks", "value": true})).unwrap();
    bar.settle();
    assert_eq!(shown(&mut bar, "Angle Ticks"), Some(Mixed::Same(true)));
    bar.app().select_tool("selection");
    bar.settle();
    assert!(bar.find("Angle Ticks").is_none() && bar.find("Level Guides").is_none());
}

/// With the Circle tool, Round Sizes sets its option, and the Control bar has the Size list only while From Center is
/// on.
#[test]
fn the_circle_tool_s_control_bar_has_round_sizes_and_the_size_from_a_center() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("circle");
    let mut bar = control_shown(app);
    bar.click("Round Sizes").settle();
    assert_eq!(bar.app().session.tool_options()["roundSizes"], json!(true));
    assert!(!bar.shows("Size:"));
    bar.click("From Center").settle();
    assert!(bar.shows("Size:"));
}

/// With the Trim at Crossings Tool, the Control bar shows Join checked; a click on it turns the option off and
/// unchecks it, and a second click turns it on again.
#[test]
fn the_trim_tool_s_join_checkbox_sets_the_option() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool(vectorcraft_tools::addons::trim::ID);
    let mut bar = control_shown(app);
    let join = |bar: &Shown| bar.app().session.tool_options()["join"].clone();
    assert_eq!(join(&bar), json!(true));
    let target = bar.named("Join");
    assert!(bar.checked(&target), "Join starts checked");
    for want in [false, true] {
        bar.click("Join").settle();
        assert_eq!(join(&bar), json!(want));
        let target = bar.named("Join");
        assert_eq!(bar.checked(&target), want, "the checkbox shows the option");
    }
}

/// With the Select by Path tool, the Control bar shows Ignore Fill Areas unchecked; a click on it
/// turns the option on and checks it, and a second click turns it off and unchecks it.
#[test]
fn the_select_by_path_tool_s_ignore_fill_areas_checkbox_sets_the_option() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool(vectorcraft_tools::select_by_path::ID);
    let mut bar = control_shown(app);
    let ignore = |bar: &Shown| bar.app().session.tool_options()[vectorcraft_tools::select_by_path::IGNORE_FILL_AREAS].clone();
    assert_eq!(ignore(&bar), json!(false));
    let target = bar.named("Ignore Fill Areas");
    assert!(!bar.checked(&target), "Ignore Fill Areas starts unchecked");
    for want in [true, false] {
        bar.click("Ignore Fill Areas").settle();
        assert_eq!(ignore(&bar), json!(want));
        let target = bar.named("Ignore Fill Areas");
        assert_eq!(bar.checked(&target), want, "the checkbox shows the option");
    }
}

/// The Control bar's isolation button, if it shows: Isolate Selected Object, Exit Isolation Mode or Exit Symbol
/// Editing Mode.
fn isolation_button(bar: &mut Shown) -> Option<Target> {
    bar.settle();
    ["Isolate Selected Object", "Exit Isolation Mode", "Exit Symbol Editing Mode"].iter().find_map(|name| bar.find(name))
}

/// Entering isolation mode leaves the canvas where it was: the breadcrumb bar is drawn over the
/// canvas and takes no layout height from it (#3126).
#[test]
fn the_isolation_bar_does_not_take_layout_height_from_the_canvas() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
    // Where the canvas starts below the tabs, as the frame laid it out.
    let below = Rc::new(std::cell::Cell::new(0.0));
    let seen = Rc::clone(&below);
    let mut bar = Shown::new(app, egui::vec2(1200.0, 700.0), move |app, ui| {
        super::doc_tabs(app, ui);
        let area = ui.available_rect_before_wrap();
        seen.set(area.top());
        super::isolation_bar(app, ui, area);
        assert_eq!(ui.available_rect_before_wrap().top(), area.top(), "the bar takes no layout space");
    });
    bar.settle();
    let before = below.get();
    bar.app().run("object.isolate", json!({"id": id})).unwrap();
    assert!(bar.app().session.active().unwrap().isolation.is_some());
    bar.settle();
    assert_eq!(below.get(), before, "isolation mode leaves the canvas where it was");
}

/// The isolation bar shown over the top of a 1200 × 700 canvas.
fn isolation_shown(app: crate::VectorcraftApp) -> Shown {
    Shown::new(app, egui::vec2(1200.0, 700.0), |app, ui| {
        let area = ui.max_rect();
        super::isolation_bar(app, ui, area);
    })
}

/// A point on the isolation bar's own surface: right of its crumbs, at the end of the path, which fills the bar up
/// to the pattern editing buttons at its right.
fn isolation_bar_surface(bar: &mut Shown) -> egui::Pos2 {
    let path = bar.named("Isolation path");
    egui::pos2(path.rect.right() - 8.0, path.center().y)
}

/// An empty part of the isolation bar owns the click even when the document canvas is underneath.
#[test]
fn empty_isolation_bar_exits_without_clicking_through_to_the_canvas() {
    use vectorcraft_doc::NodeId;

    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 420})).unwrap();
    let art = app.run("shape.rectangle", json!({"x": 90, "y": 130, "width": 170, "height": 120})).unwrap()["id"].as_u64().unwrap();
    let clip = app.run("shape.rectangle", json!({"x": 105, "y": 140, "width": 130, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [art, clip]})).unwrap();
    let group = app.run("object.clippingMask.make", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    app.run("object.isolate", json!({"id": group})).unwrap();
    app.run("select.set", json!({"ids": [art]})).unwrap();

    let mut shown = Shown::new(app, egui::vec2(1200.0, 700.0), crate::VectorcraftApp::canvas_area);
    shown.settle();
    let canvas = shown.app().canvas_view().unwrap();
    // Inside the artboard, above and to the right of the clip group and clear of the scroll bars.
    let empty_canvas = canvas.to_screen(craft_geom::Point::new(350.0, 65.0));
    assert!(canvas.rect.shrink(16.0).contains(empty_canvas), "the blank document point must be in the canvas interior");
    {
        let app = shown.app();
        let doc = app.session.active().unwrap();
        assert_eq!((doc.isolation, doc.selection.objects.as_slice()), (Some(NodeId(group)), [NodeId(art)].as_slice()));
    }

    shown.click_at(empty_canvas);
    {
        let app = shown.app();
        let doc = app.session.active().unwrap();
        assert_eq!(doc.isolation, Some(NodeId(group)));
        assert!(doc.selection.objects.is_empty(), "a blank click on the canvas deselects");
    }

    shown.app().run("select.set", json!({"ids": [art]})).unwrap();
    shown.settle();
    let path = shown.named("Isolation path");
    // The short crumbs are at the start of a row that fills the bar. Click its empty middle.
    let empty_bar = path.center();
    assert!(canvas.rect.contains(empty_bar) && empty_canvas.y > path.rect.bottom(), "the bar overlays the canvas above the blank point");
    shown.click_at(empty_bar);
    let app = shown.app();
    let doc = app.session.active().unwrap();
    assert_eq!(doc.isolation, None, "the bar exits isolation in the full canvas");
    assert_eq!(doc.selection.objects, vec![NodeId(group)], "leaving selects the clipping group");
}

/// The names of the isolation bar's controls in the latest frame that screen readers read with `role`, sorted.
fn isolation_names(bar: &Shown, role: Role) -> Vec<String> {
    let tree = bar.tree();
    let mut names: Vec<String> =
        tree.keys().into_iter().filter(|key| tree.role_of(*key) == Some(role)).filter_map(|key| tree.name_of(key)).map(str::to_owned).collect();
    names.sort();
    names
}

/// The isolation bar's back arrow: the leftmost button named `name`.
fn isolation_back(bar: &mut Shown, name: &str) -> Target {
    bar.frame(Vec::new());
    let tree = bar.tree();
    let keys: Vec<_> = tree.keys().into_iter().filter(|key| tree.role_of(*key) == Some(Role::BUTTON) && tree.name_of(*key) == Some(name)).collect();
    keys.into_iter()
        .filter_map(|key| bar.fixture.target(key))
        .min_by(|a, b| a.rect.left().total_cmp(&b.rect.left()))
        .unwrap_or_else(|| panic!("no {name:?} button in {:?}", bar.names()))
}

/// #4468: In nested isolation, clicking the back button steps up one level in the hierarchy,
/// and clicking ancestor breadcrumbs navigates directly to that isolation level.
#[test]
fn isolation_bar_navigation_and_back_button_steps_up() {
    use vectorcraft_doc::NodeId;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (rect(&mut app, 10.0), rect(&mut app, 50.0));
    // Group 1 contains a and b
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let g1 = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    let c = rect(&mut app, 90.0);
    // Group 2 contains g1 and c
    app.run("select.set", json!({"ids": [g1, c]})).unwrap();
    let g2 = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();

    // Isolate path a (deepest level: Layer 1 > <Group> > <Group> > <Path>)
    app.run("object.isolate", json!({"id": a})).unwrap();
    assert_eq!(app.session.active().unwrap().isolation, Some(NodeId(a)));
    let mut bar = isolation_shown(app);
    let isolation = |bar: &Shown| bar.app().session.active().unwrap().isolation;

    // Clicking back from `a` steps up to parent group `g1`
    bar.click("Back One Level");
    assert_eq!(isolation(&bar), Some(NodeId(g1)));

    // Clicking back from `g1` steps up to grandparent group `g2`
    bar.click("Back One Level");
    assert_eq!(isolation(&bar), Some(NodeId(g2)));

    // Clicking back from `g2` (parent is layer) exits isolation mode completely
    bar.click("Exit Isolation Mode");
    assert_eq!(isolation(&bar), None);

    // Deep isolate again to test clicking ancestor breadcrumb directly
    bar.app().run("object.isolate", json!({"id": a})).unwrap();
    assert_eq!(isolation(&bar), Some(NodeId(a)));

    // The first crumb is Layer 1. Clicking it exits isolation directly.
    bar.click("Layer 1");
    assert_eq!(isolation(&bar), None);

    // Deep isolate again to test clicking an intermediate ancestor group breadcrumb directly
    bar.app().run("object.isolate", json!({"id": a})).unwrap();
    assert_eq!(isolation(&bar), Some(NodeId(a)));

    // The second crumb is g2, the first "<Group>". Clicking it isolates g2 directly.
    bar.click("<Group>");
    assert_eq!(isolation(&bar), Some(NodeId(g2)));
}

/// With a sublayer isolated, the back arrow goes up one layer at a time and then leaves isolation
/// mode. The top-level layer's crumb leaves isolation mode from any depth, and a parent sublayer's
/// crumb isolates that sublayer.
#[test]
fn isolation_bar_back_button_steps_up_through_sublayers() {
    use vectorcraft_doc::NodeId;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let top = app.session.active().unwrap().doc.layers[0].id;
    let mid = NodeId(app.run("layer.newSublayer", json!({"parent": top.0, "name": "Sublayer B"})).unwrap()["id"].as_u64().unwrap());
    let deep = NodeId(app.run("layer.newSublayer", json!({"parent": mid.0, "name": "Sublayer C"})).unwrap()["id"].as_u64().unwrap());
    app.run("layer.setCurrent", json!({"id": deep.0})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    app.run("object.isolate", json!({"id": deep.0})).unwrap();
    let mut bar = isolation_shown(app);
    let isolation = |bar: &Shown| bar.app().session.active().unwrap().isolation;
    let steps = |bar: &Shown| bar.app().session.doc().unwrap().history.undo.len();

    let before = steps(&bar);
    bar.click("Back One Level");
    assert_eq!(isolation(&bar), Some(mid), "back from the deepest sublayer");
    bar.click("Back One Level");
    assert_eq!(isolation(&bar), Some(top), "back from the middle sublayer");
    bar.click("Exit Isolation Mode");
    assert_eq!(isolation(&bar), None, "back from the top-level layer");
    assert_eq!(steps(&bar), before, "no undo step");

    // "Layer 1" is the first crumb.
    bar.app().run("object.isolate", json!({"id": deep.0})).unwrap();
    bar.click("Layer 1");
    assert_eq!(isolation(&bar), None, "the top-level layer's crumb");

    // "Sublayer B" is the second crumb.
    bar.app().run("object.isolate", json!({"id": deep.0})).unwrap();
    bar.click("Sublayer B");
    assert_eq!(isolation(&bar), Some(mid), "the parent sublayer's crumb");
}

/// A click on the isolation bar's empty space leaves nested isolation mode altogether, selects the
/// isolated object as Exit Isolation Mode does and adds no undo step. A drag across the bar does not
/// leave it.
#[test]
fn isolation_bar_background_click_exits_nested_isolation() {
    use vectorcraft_doc::NodeId;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (rect(&mut app, 10.0), rect(&mut app, 50.0));
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let g1 = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    let c = rect(&mut app, 90.0);
    app.run("select.set", json!({"ids": [g1, c]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    app.run("object.isolate", json!({"id": a})).unwrap();
    let mut bar = isolation_shown(app);
    let empty = isolation_bar_surface(&mut bar);
    bar.drag_at(empty, egui::vec2(-200.0, 2.0));
    assert_eq!(bar.app().session.active().unwrap().isolation, Some(NodeId(a)), "a drag across the bar stays in isolation mode");
    let steps = bar.app().session.doc().unwrap().history.undo.len();
    bar.click_at(empty);
    let app = bar.app();
    let st = app.session.active().unwrap();
    assert_eq!((st.isolation, st.selection.objects.clone()), (None, vec![NodeId(a)]), "the click leaves isolation mode");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "no undo step");
}

/// While a pattern is edited, a click on the isolation bar's empty space leaves pattern editing
/// open; the back arrow still ends it as Done does.
#[test]
fn isolation_bar_background_click_leaves_pattern_edit_open() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let f = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [f]})).unwrap();
    app.run("object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    assert!(app.session.active().unwrap().doc.pattern_edit.is_some());
    let mut bar = isolation_shown(app);
    let empty = isolation_bar_surface(&mut bar);
    bar.click_at(empty);
    {
        let app = bar.app();
        let st = app.session.active().unwrap();
        assert!(st.doc.pattern_edit.is_some() && st.isolation.is_some(), "pattern editing stays open");
    }
    let back = isolation_back(&mut bar, "Done");
    bar.click_on(&back);
    let app = bar.app();
    let st = app.session.active().unwrap();
    assert!(st.doc.pattern_edit.is_none() && st.isolation.is_none(), "the back arrow ends pattern editing");
}

/// While an opacity mask is edited, a click on the isolation bar's empty space stops editing the
/// mask as Exit Isolation Mode does: the masked object is selected again.
#[test]
fn isolation_bar_background_click_stops_mask_editing() {
    use vectorcraft_doc::NodeId;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let obj = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap()["id"].as_u64().unwrap();
    let m = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [obj, m]})).unwrap();
    app.run("transparency.makeOpacityMask", json!({})).unwrap();
    app.run("transparency.editOpacityMask", json!({})).unwrap();
    assert!(app.session.active().unwrap().doc.mask_edit.is_some());
    let mut bar = isolation_shown(app);
    let empty = isolation_bar_surface(&mut bar);
    bar.click_at(empty);
    let app = bar.app();
    let st = app.session.active().unwrap();
    assert!(st.doc.mask_edit.is_none() && st.isolation.is_none(), "mask editing ends");
    assert_eq!(st.selection.objects, vec![NodeId(obj)]);
}

/// In symbol editing mode, a click on the isolation bar's empty space leaves the mode, also while a
/// group inside the symbol's art is isolated, and the symbol keeps the art drawn while editing.
#[test]
fn isolation_bar_background_click_leaves_nested_symbol_editing() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    app.run("symbol.new", json!({"name": "Box"})).unwrap();
    app.run("symbol.edit", json!({"name": "Box"})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 130, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let g = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("object.isolate", json!({"id": g})).unwrap();
    let mut bar = isolation_shown(app);
    let empty = isolation_bar_surface(&mut bar);
    bar.click_at(empty);
    {
        let app = bar.app();
        let st = app.session.active().unwrap();
        assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none(), "symbol editing mode ends");
        let symbol = st.doc.symbols.iter().find(|s| s.name == "Box").expect("the symbol");
        assert!(symbol.art.children().is_some_and(|c| c.len() >= 2), "the edit reached the symbol");
    }
    // Symbol editing entered while a group was isolated: the click leaves that isolation too.
    {
        let mut app = bar.app();
        let c = app.run("shape.rectangle", json!({"x": 200, "y": 150, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let d = app.run("shape.rectangle", json!({"x": 250, "y": 150, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [c, d]})).unwrap();
        let h = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
        app.run("object.isolate", json!({"id": h})).unwrap();
        app.run("symbol.edit", json!({"name": "Box"})).unwrap();
        assert!(app.session.active().unwrap().doc.symbol_edit.is_some());
    }
    bar.click_at(empty);
    let app = bar.app();
    let st = app.session.active().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none(), "the isolation from before symbol editing ends too");
}

/// A click on the current object's name at the end of the breadcrumbs, which is not a link, leaves
/// isolation mode as a click on the bar's empty space does.
#[test]
fn isolation_bar_click_on_the_current_name_exits() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("object.isolate", json!({"id": a})).unwrap();
    // The crumbs are "Layer 1 › <Path>"; the leaf is the isolated path's name.
    let leaf = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().display_name();
    let mut bar = isolation_shown(app);
    bar.click(&leaf);
    assert_eq!(bar.app().session.active().unwrap().isolation, None);
}

/// Screen readers call the isolation bar's back arrow by what it does: Back One Level, Exit Isolation Mode, Exit
/// Symbol Editing Mode, or Done while a pattern is edited, in the UI's language. Each crumb of the levels above is
/// a link with the name it shows, and the current object's name is not a control.
#[test]
fn the_isolation_bars_controls_have_screen_reader_names() {
    use vectorcraft_doc::NodeId;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (rect(&mut app, 10.0), rect(&mut app, 50.0));
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    let name = |app: &crate::VectorcraftApp, id: NodeId| app.session.active().unwrap().doc.node(id).unwrap().display_name();
    let st = app.session.active().unwrap();
    let (layer, group) = (st.doc.layer_of(NodeId(a)).unwrap(), st.doc.parent_of(NodeId(a)).unwrap());
    let (layer_name, group_name) = (name(&app, layer), name(&app, group));
    let mut bar = isolation_shown(app);
    let shown = |bar: &mut Shown, role: Role| {
        bar.frame(Vec::new());
        isolation_names(bar, role)
    };

    // A path in a group: back goes to the group.
    bar.app().run("object.isolate", json!({"id": a})).unwrap();
    assert_eq!(shown(&mut bar, Role::BUTTON), ["Back One Level"]);
    let mut crumbs = vec![layer_name.clone(), group_name.clone()];
    crumbs.sort();
    assert_eq!(shown(&mut bar, Role::LINK), crumbs, "the current object's name is not a link");

    // The group itself: back leaves isolation mode.
    bar.app().run("object.isolate", json!({"id": group.0})).unwrap();
    assert_eq!(shown(&mut bar, Role::BUTTON), ["Exit Isolation Mode"]);
    assert_eq!(shown(&mut bar, Role::LINK), std::slice::from_ref(&layer_name));

    // An isolated sublayer: back goes to its parent layer, and from the top-level layer it leaves.
    let sub = bar.app().run("layer.newSublayer", json!({"parent": layer.0, "name": "Sublayer B"})).unwrap()["id"].as_u64().unwrap();
    bar.app().run("object.isolate", json!({"id": sub})).unwrap();
    assert_eq!(shown(&mut bar, Role::BUTTON), ["Back One Level"]);
    bar.app().run("object.isolate", json!({"id": layer.0})).unwrap();
    assert_eq!(shown(&mut bar, Role::BUTTON), ["Exit Isolation Mode"]);
    bar.app().run("object.isolate", json!({"id": group.0})).unwrap();

    // In German.
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").expect("de registered"));
    let german = shown(&mut bar, Role::BUTTON);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(german, ["Isolationsmodus beenden"]);
    bar.app().run("object.exitIsolation", json!({"all": true})).unwrap();

    // Pattern editing: back is Done, beside Save a Copy, Done and Cancel.
    let c = rect(&mut bar.app(), 200.0);
    bar.app().run("select.set", json!({"ids": [c]})).unwrap();
    bar.app().run("object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    assert_eq!(shown(&mut bar, Role::BUTTON), ["Cancel", "Done", "Done", "Save a Copy"]);
    bar.app().run("object.pattern.cancel", json!({})).unwrap();

    // Symbol editing mode: back leaves it.
    let d = rect(&mut bar.app(), 300.0);
    bar.app().run("select.set", json!({"ids": [d]})).unwrap();
    bar.app().run("symbol.new", json!({"name": "Box"})).unwrap();
    bar.app().run("symbol.edit", json!({"name": "Box"})).unwrap();
    assert_eq!(shown(&mut bar, Role::BUTTON), ["Exit Symbol Editing Mode"]);
}

/// The Control bar's Isolate Selected Object isolates a path inside a group that Direct
/// Selection selected, and Exit Isolation Mode leaves with the path selected. Type, symbol
/// instances, blends, two objects and an envelope's contents get no isolate button, and pattern
/// editing gets no exit button.
#[test]
fn the_control_bar_isolates_the_selected_object_and_exits_isolation_mode() {
    use vectorcraft_doc::NodeId;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (rect(&mut app, 10.0), rect(&mut app, 50.0));
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": a, "anchors": [[0, 0]]})).unwrap();
    let mut bar = control_shown(app);
    let click = |bar: &mut Shown| {
        let button = isolation_button(bar).expect("the bar shows the isolation button");
        bar.click_on(&button);
    };
    click(&mut bar);
    assert_eq!(bar.app().session.active().unwrap().isolation, Some(NodeId(a)), "Isolate Selected Object isolates the path");
    click(&mut bar);
    {
        let app = bar.app();
        let st = app.session.active().unwrap();
        assert_eq!((st.isolation, st.selection.objects.clone()), (None, vec![NodeId(a)]), "Exit Isolation Mode selects the path");
    }
    bar.app().select_tool("selection");
    // Type, a symbol instance, a blend and two objects.
    let (text, symbol, blend) = {
        let mut app = bar.app();
        let text = app.run("text.create", json!({"x": 10, "y": 100, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
        let c = rect(&mut app, 100.0);
        app.run("select.set", json!({"ids": [c]})).unwrap();
        let symbol = app.run("symbol.new", json!({"name": "Box"})).unwrap()["id"].as_u64().unwrap();
        let (d, e) = (rect(&mut app, 150.0), rect(&mut app, 250.0));
        let blend = app.run("object.blend.make", json!({"ids": [d, e], "steps": 1})).unwrap()["id"].as_u64().unwrap();
        (text, symbol, blend)
    };
    for ids in [json!([text]), json!([symbol]), json!([blend]), json!([text, symbol])] {
        bar.app().run("select.set", json!({ "ids": ids })).unwrap();
        assert!(isolation_button(&mut bar).is_none(), "{ids}");
    }
    // An envelope's contents, while Edit Contents is on.
    {
        let mut app = bar.app();
        let g = rect(&mut app, 350.0);
        app.run("select.set", json!({"ids": [g]})).unwrap();
        app.run("object.envelope.makeWithWarp", json!({})).unwrap();
        app.run("object.envelope.editContents", json!({"editing": true})).unwrap();
        assert_eq!(app.session.active().unwrap().selection.objects, vec![NodeId(g)]);
    }
    assert!(isolation_button(&mut bar).is_none(), "the envelope's controls show instead");
    {
        let mut app = bar.app();
        let f = rect(&mut app, 300.0);
        app.run("select.set", json!({"ids": [f]})).unwrap();
        app.run("object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
        assert!(app.session.active().unwrap().isolation.is_some());
    }
    assert!(isolation_button(&mut bar).is_none(), "the isolation bar ends pattern editing");
}

/// In symbol editing mode the Control bar's isolation button is Exit Symbol Editing Mode and
/// leaves the mode. With a group isolated inside the symbol's art it is Exit Isolation Mode and
/// goes back to the symbol's art.
#[test]
fn the_control_bar_exits_symbol_editing_mode() {
    use vectorcraft_doc::NodeId;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    app.run("symbol.new", json!({"name": "Box"})).unwrap();
    app.run("symbol.edit", json!({"name": "Box"})).unwrap();
    let layer = app.session.active().unwrap().doc.symbol_edit.as_ref().expect("symbol editing mode").layer;
    let mut bar = control_shown(app);
    // The isolation button's label (the one exit label the bar shows), and a click on it.
    let label = |bar: &mut Shown| {
        bar.settle();
        let exits: Vec<&str> = ["Exit Symbol Editing Mode", "Exit Isolation Mode"].into_iter().filter(|l| bar.find(l).is_some()).collect();
        assert!(exits.len() <= 1, "{exits:?}");
        exits.into_iter().next()
    };
    let click = |bar: &mut Shown| {
        let button = isolation_button(bar).expect("the bar shows the isolation button");
        bar.click_on(&button);
    };
    assert_eq!(label(&mut bar), Some("Exit Symbol Editing Mode"));
    // Two rectangles drawn into the symbol's art, grouped and isolated.
    {
        let mut app = bar.app();
        let a = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let b = app.run("shape.rectangle", json!({"x": 130, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        let g = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
        app.run("object.isolate", json!({"id": g})).unwrap();
    }
    assert_eq!(label(&mut bar), Some("Exit Isolation Mode"));
    click(&mut bar);
    {
        let app = bar.app();
        let st = app.session.active().unwrap();
        assert_eq!((st.isolation, st.doc.symbol_edit.is_some()), (Some(layer), true), "back to the symbol's art");
    }
    assert_eq!(label(&mut bar), Some("Exit Symbol Editing Mode"));
    click(&mut bar);
    let app = bar.app();
    let st = app.session.active().unwrap();
    assert_eq!((st.isolation, st.doc.symbol_edit.is_some()), (None::<NodeId>, false), "symbol editing mode ends");
    // The symbol keeps the art drawn while editing.
    let symbol = st.doc.symbols.iter().find(|s| s.name == "Box").expect("the symbol");
    assert!(symbol.art.children().is_some_and(|c| c.len() >= 2), "the edit reached the symbol");
}

/// The Zoom tool's hint follows Performance › Animated Zoom (#394): a drag zooms as it goes,
/// or (off) zooms into the area dragged across.
#[test]
fn the_zoom_hint_follows_animated_zoom() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.select_tool("zoom");
    let mut bar = Shown::new(app, egui::vec2(1600.0, 300.0), super::hint_bar);
    let hint = |bar: &mut Shown| bar.settle().texts().into_iter().map(|t| t.text).collect::<String>();
    let on = hint(&mut bar);
    assert!(on.contains(" right or left to zoom in or out") && on.contains("Hold"), "{on}");
    bar.app().run("prefs.set", json!({"key": "animatedZoom", "value": false})).unwrap();
    let off = hint(&mut bar);
    assert!(off.contains(" to zoom into an area") && !off.contains("Hold"), "{off}");
}

/// The Selection tool's hint names the Shift drag of the spacing handle while a selected Repeater shows its handles,
/// and only then.
#[test]
fn the_selection_hint_names_the_spacing_handle_while_a_repeater_shows_it() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.select_tool("selection");
    let mut bar = Shown::new(app, egui::vec2(1600.0, 300.0), super::hint_bar);
    let gesture = format!("{} the spacing handle to change ", crate::keymap::chord_text("Shift+Drag"));
    let named = |bar: &mut Shown| {
        let hint = bar.settle().texts().into_iter().map(|t| t.text).collect::<String>();
        hint.contains(&gesture)
    };
    assert!(!named(&mut bar), "two paths");
    bar.app().run("object.repeater.make", json!({})).unwrap();
    assert!(named(&mut bar), "a selected Repeater");
    bar.app().ui.view.bounding_box = false;
    assert!(!named(&mut bar), "the bounding box hidden");
    bar.app().ui.view.bounding_box = true;
    bar.app().ui.view.edges = false;
    assert!(!named(&mut bar), "the edges hidden");
    bar.app().ui.view.edges = true;
    let home = crate::menus::home_key(&bar.app());
    bar.app().ui.home = Some(home);
    assert!(!named(&mut bar), "the Home screen");
    bar.app().ui.home = None;
    assert!(named(&mut bar), "back at the drawing");
    bar.app().select_tool("directSelection");
    assert!(!named(&mut bar), "a tool that does not show the handles");
    bar.fixture.hold(egui::Modifiers::COMMAND);
    bar.settle();
    let held = crate::canvas::held_mods(bar.fixture.ctx());
    assert_eq!(bar.app().session.shown_tool_id(&held), "selection", "Cmd lends the Selection tool");
    assert!(!named(&mut bar), "the handles take no press with Cmd held");
    bar.fixture.hold(egui::Modifiers::NONE);
    bar.app().select_tool("selection");
    bar.fixture.hold(egui::Modifiers::ALT);
    assert!(!named(&mut bar), "the handles take no press with Alt held");
    bar.fixture.hold(egui::Modifiers::SHIFT);
    assert!(named(&mut bar), "Shift is the gesture's own key");
    bar.fixture.hold(egui::Modifiers::NONE);
    bar.app().run("object.repeater.options", json!({"fixedTileCount": true})).unwrap();
    assert!(!named(&mut bar), "Fixed Tile Count on");
}

/// A nightly's window carries the nightly name, with and without a document, so the stable app's
/// window and taskbar entry never read the same.
#[test]
fn a_nightly_window_title_carries_the_nightly_name() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let nightly = crate::os_window::name_for(crate::os_window::LaunchIdentity::NightlyV1);
    assert_eq!(super::window_title_named(&app, nightly), "VectorCraft Nightly");
    app.run("file.new", json!({"width": 100, "height": 100, "name": "foo.svg"})).unwrap();
    let titled = super::window_title_named(&app, nightly);
    assert!(titled.contains("foo.svg") && titled.ends_with("\u{2014} VectorCraft Nightly"), "{titled}");
}

/// The document tabs over `app`, with the same per-frame view synchronization as the app.
fn tabs_with_views(app: &mut crate::VectorcraftApp, ui: &mut egui::Ui) {
    app.sync_views();
    super::doc_tabs(app, ui);
}

#[test]
fn the_document_title_leaves_room_beside_its_close_button() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "name": "Spacing proof"})).unwrap();
    let mut bar = Shown::new(app, egui::vec2(800.0, 100.0), tabs_with_views);
    bar.settle();
    let tab = bar.fixture.by_role(Role::TAB).into_iter().next().expect("the document tab");
    let title = bar.tree().name_of(tab.node).expect("the tab's accessible name");
    let close = bar.find(&format!("Close {title}")).expect("the tab's close button").rect;
    let title = bar.texts().into_iter().find(|text| text.text.contains("Spacing proof")).expect("the visible title").bounds;
    let inline = craft::theme::sizes::builtin(craft::theme::Size::Comfortable).base.space.gap.inline;
    let vertical = (title.top() - tab.rect.top()).min(tab.rect.bottom() - title.bottom());
    assert!(vertical + 0.5 >= inline, "title {title:?} has {vertical} points above and below it inside {:?}", tab.rect);
    let gap = (close.left() - title.right()).max(title.left() - close.right());
    assert!(gap + 0.5 >= inline, "title {title:?} is {gap} points from the close button {close:?}, at least the comfortable inline gap {inline}");
}

/// The document tabs, in the strip's order.
fn artboard_document_tabs(bar: &mut Shown) -> Vec<Target> {
    bar.draw(tabs_with_views);
    bar.settle();
    bar.fixture.by_role(Role::TAB)
}

fn artboard_document_click_tab(bar: &mut Shown, index: usize) {
    let tabs = artboard_document_tabs(bar);
    assert_eq!(tabs.len(), 2, "both real document tabs must be visible");
    assert!(!bar.app().view().unwrap().rect.contains(tabs[index].center()));
    bar.click_on(&tabs[index]);
    assert_eq!(bar.app().session.active_index(), Some(index), "the actual tab click must activate its document");
}

fn artboard_document_app() -> Shown {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "name": "Keep"})).unwrap();
    app.run("artboard.setProps", json!({"index": 1, "name": "Shown"})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    app.run("symbol.new", json!({"name": "Tab symbol"})).unwrap();
    app.run("shape.rectangle", json!({"x": 230, "y": 10, "width": 30, "height": 20})).unwrap();
    app.run("guide.add", json!({"artboard": 0, "pos": 20})).unwrap();
    app.run("guide.add", json!({"artboard": 1, "pos": 250, "vertical": true})).unwrap();
    // Neither tab nor Properties clicks enter the canvas; a canvas move could hide the bug. Each document's view
    // has the canvas.
    app.view_mut().unwrap().rect = ARTBOARD_CANVAS;
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    app.view_mut().unwrap().rect = ARTBOARD_CANVAS;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut bar = Shown::new(app, ARTBOARD_ROOM, tabs_with_views);
    artboard_document_click_tab(&mut bar, 0);
    bar
}

#[test]
fn artboard_document_tab_roundtrip_properties_delete_uses_shown_board() {
    let mut bar = artboard_document_app();
    {
        let mut app = bar.app();
        app.select_tool("artboard");
        app.run("tool.setOption", json!({"key": "moveArt", "value": false})).unwrap();
        app.run("tool.setOption", json!({"key": "scaleArt", "value": true})).unwrap();
    }
    artboard_navigation_next(&mut bar);
    let (before, selection, undo, other, other_history) = {
        let mut app = bar.app();
        assert_eq!(app.view().unwrap().artboard, 1);
        assert_eq!(app.session.tool_options()["selected"], json!([1]), "start with the tool and navigator aligned");
        app.session.active_mut().unwrap().mark_saved();
        let before = app.session.active().unwrap().doc.clone();
        let selection = app.session.active().unwrap().selection.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let other = app.session.documents()[1].doc.clone();
        let other_history = (app.session.documents()[1].history.undo.len(), app.session.documents()[1].history.redo.len());
        (before, selection, undo, other, other_history)
    };

    // No direct set_active, tool reselection, or selected-option repair after this round trip.
    artboard_document_click_tab(&mut bar, 1);
    artboard_document_click_tab(&mut bar, 0);
    let (selected_before_delete, active_before_delete) = {
        let app = bar.app();
        assert_eq!(app.view().unwrap().artboard, 1, "the document keeps its displayed artboard");
        assert_eq!(app.session.active().unwrap().doc, before, "switching tabs is not a document edit");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(!app.session.active().unwrap().is_dirty());
        assert_eq!(app.session.tool_options()["moveArt"], json!(false));
        assert_eq!(app.session.tool_options()["scaleArt"], json!(true));
        (app.session.tool_options()["selected"].clone(), app.session.tool_options()["active"].clone())
    };

    let delete = properties_delete(&mut bar, "Shown");
    let commands = bar.app().run_count;
    bar.click_on(&delete);
    let mut app = bar.app();
    let st = app.session.active().unwrap();
    assert_eq!(
        st.doc.artboards.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
        vec!["Keep"],
        "Properties Delete after a document tab round trip must remove the shown board"
    );
    assert_eq!(selected_before_delete, json!([1]));
    assert_eq!(active_before_delete, json!(1));
    assert_eq!(st.doc.artboards, vec![before.artboards[0].clone()], "the original first board survives");
    assert_eq!(st.doc.ruler_guides(), vec![before.ruler_guides()[0].clone()], "only the deleted board's guide is removed");
    assert_eq!(art_of(&st.doc.layers), art_of(&before.layers), "artwork and symbol instances stay unchanged");
    assert_eq!(st.doc.symbols, before.symbols, "symbol definitions stay unchanged");
    assert_eq!(st.selection, selection);
    assert_eq!(app.run_count, commands.wrapping_add(1), "one command from the actual Properties control");
    assert_eq!(st.history.undo.len(), undo + 1);
    assert_eq!(st.history.undo.last().unwrap().label, "Delete Artboard");
    assert!(st.history.redo.is_empty());
    assert!(st.is_dirty());
    let deleted = st.doc.clone();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, before, "one Undo restores the correct board, guides and art");
    assert!(!app.session.active().unwrap().is_dirty());
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, deleted);
    assert_eq!(app.session.documents()[1].doc, other);
    assert_eq!((app.session.documents()[1].history.undo.len(), app.session.documents()[1].history.redo.len()), other_history);
}

#[test]
fn artboard_document_tab_same_document_preserves_multiselection_and_options() {
    let mut bar = artboard_document_app();
    bar.app().select_tool("artboard");
    artboard_navigation_next(&mut bar);
    let (options, before, history) = {
        let mut app = bar.app();
        app.run("tool.setOption", json!({"key": "selected", "value": [1, 0]})).unwrap();
        app.run("tool.setOption", json!({"key": "moveArt", "value": false})).unwrap();
        app.run("tool.setOption", json!({"key": "scaleArt", "value": true})).unwrap();
        let options = app.session.tool_options();
        let before = app.session.active().unwrap().doc.clone();
        let history = (app.session.active().unwrap().history.undo.len(), app.session.active().unwrap().history.redo.len());
        (options, before, history)
    };
    artboard_document_click_tab(&mut bar, 0);
    for _ in 0..3 {
        artboard_document_tabs(&mut bar);
    }
    let app = bar.app();
    assert_eq!(app.session.tool_options(), options, "an already-active tab must not collapse valid multiselection or options");
    assert_eq!(app.view().unwrap().artboard, 1);
    assert_eq!(app.session.active().unwrap().doc, before);
    assert_eq!((app.session.active().unwrap().history.undo.len(), app.session.active().unwrap().history.redo.len()), history);
}

#[test]
fn artboard_document_tab_roundtrip_preserves_other_tools() {
    for tool in ["selection", "rectangle"] {
        let mut bar = artboard_document_app();
        bar.app().select_tool(tool);
        artboard_navigation_next(&mut bar);
        let (before, selection, options, history) = {
            let app = bar.app();
            let before = app.session.active().unwrap().doc.clone();
            let selection = app.session.active().unwrap().selection.clone();
            let options = app.session.tool_options();
            let history = (app.session.active().unwrap().history.undo.len(), app.session.active().unwrap().history.redo.len());
            (before, selection, options, history)
        };
        artboard_document_click_tab(&mut bar, 1);
        artboard_document_click_tab(&mut bar, 0);
        let app = bar.app();
        assert_eq!(app.session.tool_id(), tool);
        assert_eq!(app.session.tool_options(), options);
        assert_eq!(app.view().unwrap().artboard, 1);
        assert_eq!(app.session.active().unwrap().doc, before);
        assert_eq!(app.session.active().unwrap().selection, selection);
        assert_eq!((app.session.active().unwrap().history.undo.len(), app.session.active().unwrap().history.redo.len()), history);
    }
}

/// The app bar's Home turns off with a second click, which returns to the active document. With no document open the
/// Home screen stays.
#[test]
fn a_second_click_on_home_returns_to_the_document() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let mut bar = Shown::new(app, egui::vec2(1600.0, 600.0), |app, ui| app.ui(ui));
    bar.frame(Vec::new()).frame(Vec::new());
    let home = |bar: &mut Shown| {
        let target = bar.app_bar_control("Home").unwrap_or_else(|| panic!("Home shows in {:?}", bar.names()));
        bar.click_on(&target).frame(Vec::new());
        crate::menus::home_showing(&bar.app())
    };
    assert!(home(&mut bar), "the first click shows the Home screen");
    assert!(!home(&mut bar), "the second click returns to the document");
    assert!(bar.app().ui.home.is_none());
    assert!(home(&mut bar), "a third click shows the Home screen again");
    bar.app().run("file.close", json!({})).unwrap();
    bar.frame(Vec::new());
    assert!(crate::menus::home_showing(&bar.app()), "with no document open the Home screen shows");
    assert!(home(&mut bar), "a click with no document open leaves the Home screen up");
}

/// With the Artboard tool, Cmd+F6 and Cmd+Shift+F6 switch documents as a click on a tab does: the
/// document switched back to keeps the artboard it shows as the tool's target, so the Properties
/// panel's Delete Artboard then removes that artboard. Switching is not an edit.
#[test]
fn cmd_f6_switches_documents_as_a_tab_click_does_with_the_artboard_tool() {
    let mut bar = artboard_document_app();
    bar.app().select_tool("artboard");
    artboard_navigation_next(&mut bar);
    let (before, undo) = {
        let app = bar.app();
        assert_eq!(app.session.tool_options()["selected"], json!([1]));
        (app.session.active().unwrap().doc.clone(), app.session.active().unwrap().history.undo.len())
    };
    press_f6(&mut bar.app(), egui::Modifiers::COMMAND);
    assert_eq!(bar.app().session.active_index(), Some(1));
    // The app draws frames while the other document is the current one.
    bar.draw(properties).settle();
    artboard_document_tabs(&mut bar);
    press_f6(&mut bar.app(), egui::Modifiers::COMMAND | egui::Modifiers::SHIFT);
    {
        let mut app = bar.app();
        assert_eq!(app.session.active_index(), Some(0));
        app.sync_views();
        assert_eq!(app.session.tool_options()["selected"], json!([1]), "the tool targets the displayed artboard");
        assert_eq!(app.view().unwrap().artboard, 1, "the document keeps its displayed artboard");
        assert_eq!(app.session.active().unwrap().doc, before, "switching documents is not a document edit");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }
    let delete = properties_delete(&mut bar, "Shown");
    bar.click_on(&delete);
    let names: Vec<_> = bar.app().session.active().unwrap().doc.artboards.iter().map(|a| a.name.clone()).collect();
    assert_eq!(names, ["Keep"], "Delete Artboard after the keys removes the artboard the document shows");
}

/// One history entry: its label, document and selection.
type HistoryRow = (String, Arc<vectorcraft_doc::Document>, Arc<vectorcraft_doc::Selection>);

/// The undo and redo entries of a document.
type HistoryDump = (Vec<HistoryRow>, Vec<HistoryRow>);

fn history_of(st: &vectorcraft_engine::DocState) -> HistoryDump {
    let entries =
        |items: &[vectorcraft_engine::HistoryEntry]| items.iter().map(|e| (e.label.clone(), e.doc.clone(), e.selection.clone())).collect::<Vec<_>>();
    (entries(&st.history.undo), entries(&st.history.redo))
}

fn assert_outside_canvas(bar: &Shown) {
    let p = bar.pointer().expect("a real chrome or panel pointer position");
    assert!(!bar.app().view().unwrap().rect.contains(p), "the pointer must stay outside the canvas: {p:?}");
}

/// Document A as it was saved, before its second tab closed and its shown board was deleted.
struct Baseline {
    uid: u64,
    revision: u64,
    before: Arc<vectorcraft_doc::Document>,
    selection: vectorcraft_doc::Selection,
    history_before: HistoryDump,
    history_limits: (usize, usize),
    expected: vectorcraft_doc::Document,
}

/// Close document B's tab with its close box, leaving A as it was.
fn close_b_tab(bar: &mut Shown, base: &Baseline) {
    let Baseline { uid, revision, before, selection, history_before, history_limits, expected: _ } = base;
    // Route from the status bar along the panel edge to the tab strip, never through canvas.
    bar.draw(tabs_with_views);
    for at in [egui::pos2(1000.0, 280.0), egui::pos2(1000.0, 20.0)] {
        bar.frame(vec![egui::Event::PointerMoved(at)]);
        assert_outside_canvas(bar);
    }
    artboard_document_click_tab(bar, 1);
    assert_outside_canvas(bar);
    let other_uid = {
        let mut app = bar.app();
        app.session.active_mut().unwrap().mark_saved();
        let other_uid = app.session.active().unwrap().uid;
        assert_ne!(other_uid, *uid);
        assert!(app.session.documents().iter().all(|d| !d.is_dirty()), "both ordinary documents are in saved state");
        assert!(!app.any_dialog_open());
        other_uid
    };
    eprintln!("ARTBOARD_CLOSE_TARGET_SETUP_READY");

    // B's tab and its close box, which the tab's name names.
    let tabs = artboard_document_tabs(bar);
    assert_outside_canvas(bar);
    assert_eq!(tabs.len(), 2);
    let title = bar.tree().name_of(tabs[1].node).unwrap_or_else(|| panic!("B's tab is named: {:?}", bar.names())).to_owned();
    let close = bar.find(&format!("Close {title}")).unwrap_or_else(|| panic!("B's tab has a close box: {:?}", bar.names()));
    assert!(!bar.app().view().unwrap().rect.contains(close.center()));
    bar.click_on(&close);
    assert_outside_canvas(bar);
    let app = bar.app();
    assert_eq!(app.session.documents().len(), 1, "B tab x must really close B");
    assert_eq!(app.session.active_index(), Some(0));
    assert_eq!(app.session.active().unwrap().uid, *uid, "the survivor is the original A, not a replacement document");
    assert!(app.session.documents().iter().all(|d| d.uid != other_uid));
    assert!(!app.any_dialog_open(), "a clean close must not leave a save/discard modal");
    drop(app);
    for _ in 0..2 {
        artboard_document_tabs(bar);
        assert_outside_canvas(bar);
    }
    let app = bar.app();
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.as_ref(), before.as_ref(), "closing B must not edit A");
    assert_eq!(&st.selection, selection);
    assert_eq!(history_of(st), *history_before, "closing B preserves all A Undo/Redo entries");
    assert_eq!(st.revision, *revision);
    assert_eq!((st.history.limit, st.history.byte_budget), *history_limits);
    assert!(!st.is_dirty());
    assert_eq!(app.view().unwrap().artboard, 1);
    eprintln!("ARTBOARD_CLOSE_TARGET_CLOSED_B");
}

/// Delete the board Properties shows, then Undo and Redo it.
fn delete_shown_board(bar: &mut Shown, base: &Baseline) {
    let Baseline { uid, revision, before, selection, history_before, history_limits, expected } = base;
    // Cross the tab strip to the Properties panel before moving down to its Delete control.
    bar.draw(|app, ui| {
        app.sync_views();
        properties(app, ui);
    });
    bar.frame(vec![egui::Event::PointerMoved(egui::pos2(1000.0, 20.0))]);
    assert_outside_canvas(bar);
    bar.settle();
    assert_outside_canvas(bar);
    assert!(bar.shows("Shown"), "actual Properties must display Shown before deletion: {:?}", bar.names());
    let tool_before_delete = {
        let app = bar.app();
        assert_eq!(app.view().unwrap().artboard, 1);
        app.session.tool_options()
    };
    eprintln!("ARTBOARD_CLOSE_TARGET_SHOWN_DISPLAYED tool={tool_before_delete}");
    let delete = bar.named("Delete Artboard");
    assert!(delete.center().x > bar.app().view().unwrap().rect.right(), "Delete is in the right panel");
    let commands = bar.app().run_count;
    bar.click_on(&delete);
    assert_outside_canvas(bar);
    let mut app = bar.app();
    let st = app.session.active().unwrap();
    assert_eq!(app.run_count, commands.wrapping_add(1), "the actual Properties click executes one command");
    assert_eq!(st.doc.artboards.len(), 1, "the real Delete action removed one board");
    assert_eq!(st.history.undo.len(), history_before.0.len() + 1);
    assert_eq!(st.history.undo.last().unwrap().label, "Delete Artboard");
    assert_eq!((st.history.limit, st.history.byte_budget), *history_limits);
    eprintln!("ARTBOARD_CLOSE_TARGET_DELETE_CLICKED tool_before={tool_before_delete}");
    // Do not assert tool alignment before this destructive-action oracle: it must expose the wrong deletion.
    assert_eq!(
        st.doc.artboards.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
        vec!["Keep"],
        "ARTBOARD_CLOSE_TARGET_WRONG_SURVIVOR: Properties showing Shown must delete Shown after closing B"
    );
    assert_eq!(st.doc.as_ref(), expected, "only Shown and its attached guide may be removed from the full document");
    assert_eq!(art_of(&st.doc.layers), art_of(&before.layers), "all artwork and symbol instances stay unchanged");
    assert_eq!(st.doc.symbols, before.symbols);
    assert_eq!(st.doc.ruler_guides(), vec![before.ruler_guides()[0].clone()]);
    assert_eq!(&st.selection, selection);
    assert_eq!(st.uid, *uid);
    assert_eq!(st.revision, revision + 1);
    undo_and_redo_the_deletion(&mut app, base);
}

/// Undo and Redo of the deletion that [`delete_shown_board`] made.
fn undo_and_redo_the_deletion(app: &mut crate::VectorcraftApp, base: &Baseline) {
    let Baseline { uid, before, selection, history_before, history_limits, expected, revision: _ } = base;
    let st = app.session.active().unwrap();
    let history_after = history_of(st);
    assert_eq!(&history_after.0[..history_before.0.len()], history_before.0.as_slice());
    let entry = history_after.0.last().unwrap();
    assert_eq!(entry.1.as_ref(), before.as_ref());
    assert_eq!(entry.2.as_ref(), selection);
    assert!(history_after.1.is_empty());
    assert!(st.is_dirty());
    let deleted = st.doc.clone();
    app.run("edit.undo", json!({})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.uid, *uid);
    assert_eq!(st.doc.as_ref(), before.as_ref(), "one Undo restores the full saved A including both boards, guides and artwork");
    assert_eq!(&st.selection, selection);
    assert_eq!(history_of(st).0, history_before.0);
    assert_eq!(st.history.redo.len(), 1);
    assert_eq!(st.history.redo[0].label, "Delete Artboard");
    assert_eq!(st.history.redo[0].doc.as_ref(), deleted.as_ref());
    assert_eq!(st.history.redo[0].selection.as_ref(), selection);
    assert!(!st.is_dirty());
    app.run("edit.redo", json!({})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.uid, *uid);
    assert_eq!(st.doc.as_ref(), expected, "one Redo repeats only the correct deletion");
    assert_eq!(&st.selection, selection);
    assert_eq!(history_of(st), history_after);
    assert_eq!((st.history.limit, st.history.byte_budget), *history_limits);
    assert!(st.is_dirty());
    assert_eq!(app.session.documents().len(), 1, "Undo/Redo do not reopen B");
    eprintln!("ARTBOARD_CLOSE_TARGET_MODEL_AND_HISTORY_PRESERVED");
}

#[test]
fn artboard_close_active_tab_properties_delete_uses_shown_board() {
    let mut bar = artboard_document_app();
    {
        let mut app = bar.app();
        app.select_tool("artboard");
        app.run("tool.setOption", json!({"key": "moveArt", "value": false})).unwrap();
        app.run("tool.setOption", json!({"key": "scaleArt", "value": true})).unwrap();
    }
    artboard_navigation_next(&mut bar);
    assert_outside_canvas(&bar);
    let mut app = bar.app();
    assert_eq!(app.view().unwrap().artboard, 1);
    assert_eq!(app.session.tool_options()["selected"], json!([1]), "the initial navigator action targets Shown");
    app.session.active_mut().unwrap().mark_saved();
    let st = app.session.active().unwrap();
    let (uid, revision) = (st.uid, st.revision);
    let before = st.doc.clone();
    let selection = st.selection.clone();
    let history_before = history_of(st);
    let history_limits = (st.history.limit, st.history.byte_budget);
    assert_eq!(before.artboards.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), vec!["Keep", "Shown"]);
    assert_eq!(before.ruler_guides().len(), 2);
    assert!(!selection.objects.is_empty());
    assert!(history_before.1.is_empty());
    assert!(!st.is_dirty());
    drop(app);
    let mut expected = before.as_ref().clone();
    expected.artboards = vec![before.artboards[0].clone()];
    let keep = before.ruler_guides()[0].id;
    expected.retain_guides(&mut vectorcraft_doc::Selection::default(), |g| g.id == keep);
    let base = Baseline { uid, revision, before, selection, history_before, history_limits, expected };
    close_b_tab(&mut bar, &base);
    delete_shown_board(&mut bar, &base);
}

/// The Rectangle, Rounded Rectangle, Ellipse, Polygon and Star tools show Hide Shape Widgets in the
/// Control bar, with a selection and without one; a click hides the widgets and the button then reads
/// Show Shape Widgets, and a second click shows them again. The Selection, Spiral and Line Segment
/// tools show no such button.
#[test]
fn the_shape_tools_control_bar_hides_and_shows_the_shape_widgets() {
    struct RestoreLanguage(crate::i18n::Lang);
    impl Drop for RestoreLanguage {
        fn drop(&mut self) {
            crate::i18n::set_current(self.0);
        }
    }
    let _language = RestoreLanguage(crate::i18n::current());
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    let mut bar = control_shown(app);
    let shows = |bar: &mut Shown, name: &str| bar.settle().find(name).is_some();
    for ids in [json!([id]), json!([])] {
        bar.app().run("select.set", json!({ "ids": ids })).unwrap();
        for tool in ["rectangle", "roundedRectangle", "ellipse", "polygon", "star"] {
            bar.app().select_tool(tool);
            assert!(shows(&mut bar, "Hide Shape Widgets"), "{tool} {ids}");
            bar.click("Hide Shape Widgets");
            assert!(!bar.app().ui.view.shape_widgets, "{tool} {ids}");
            assert!(!shows(&mut bar, "Hide Shape Widgets"), "{tool} {ids}");
            bar.click("Show Shape Widgets");
            assert!(bar.app().ui.view.shape_widgets, "{tool} {ids}");
        }
    }
    for tool in ["selection", "spiral", "lineSegment"] {
        bar.app().select_tool(tool);
        assert!(!shows(&mut bar, "Hide Shape Widgets"), "{tool}");
    }
}

/// The Control bar's Snapping and Smart Guides menus include the existing glyph and alignment settings. Pointer clicks
/// use their commands, and reopening reads the same state as View and Preferences (#6164).
#[test]
fn the_control_bar_snapping_menu_shares_glyph_and_alignment_settings() {
    struct RestoreLanguage(crate::i18n::Lang);
    impl Drop for RestoreLanguage {
        fn drop(&mut self) {
            crate::i18n::set_current(self.0);
        }
    }
    let _language = RestoreLanguage(crate::i18n::current());
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.snap_to_glyph = false;
    app.run("prefs.set", json!({"key": "alignmentGuides", "value": true})).unwrap();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(1200.0, 400.0));
    let room = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 400.0));
    // The menu row `name`, which shows inside the window and is checked while `on`.
    let check = |bar: &Shown, name: &str, on: bool| {
        let row = bar.find(name).unwrap_or_else(|| panic!("missing {name}: {:?}", bar.names()));
        assert!(room.contains_rect(row.rect), "menu control stays inside the window: {row:?}");
        assert_eq!(bar.checked(&row), on, "{name}");
        row
    };
    let open = |bar: &mut Shown| {
        bar.click("Snapping");
        bar.settle();
    };
    let open_guides = |bar: &mut Shown| {
        bar.click("Smart Guides Options");
        bar.settle();
    };
    let dismiss = |bar: &mut Shown| {
        let state = |app: &crate::VectorcraftApp| (app.ui.view.snap_to_glyph, app.session.prefs.to_json(), app.run_count);
        let before = state(&bar.app());
        bar.key(egui::Key::Escape).settle();
        assert!(bar.find("Snap to Glyph").is_none() && bar.find("Alignment Guides").is_none(), "Escape closes the menu");
        assert_eq!(state(&bar.app()), before, "dismissal changes no settings and runs no command");
    };
    open(&mut bar);
    let glyph = check(&bar, "Snap to Glyph", false);
    for name in ["Allow Snapping", "Snap to Point", "Snap to Grid", "Snap to Pixel", "Snap to Tangent", "Snap to Perpendicular"] {
        let row = bar.find(name).unwrap_or_else(|| panic!("missing {name}"));
        assert!(room.contains_rect(row.rect), "menu control stays inside the window: {row:?}");
    }
    bar.click_on(&glyph).settle();
    {
        let app = bar.app();
        assert!(app.ui.view.snap_to_glyph);
        assert_eq!(crate::menus::checked(&app, "view.snapToGlyph", &json!({})), Some(true));
        assert!(app.session.prefs.alignment_guides, "glyph snapping leaves Alignment Guides alone");
    }
    dismiss(&mut bar);
    open(&mut bar);
    check(&bar, "Snap to Glyph", true);
    dismiss(&mut bar);
    open_guides(&mut bar);
    let alignment = check(&bar, "Alignment Guides", true);
    let commands = bar.app().run_count;
    bar.click_on(&alignment).settle();
    let mut app = bar.app();
    assert!(app.run_count > commands, "Alignment Guides uses the app command entry point");
    assert_eq!(app.run("prefs.get", json!({"key": "alignmentGuides"})).unwrap(), json!(false));
    assert!(!app.session.prefs.alignment_guides);
    crate::prefs_dialog::snapshot(&mut app);
    let saved = serde_json::to_string(&app.ui.engine_prefs).unwrap();
    let mut restored = crate::VectorcraftApp::new(Session::new(), Default::default());
    restored.ui.engine_prefs = serde_json::from_str(&saved).unwrap();
    crate::prefs_dialog::restore(&mut restored);
    assert_eq!(
        restored.run("prefs.get", json!({"key": "alignmentGuides"})).unwrap(),
        json!(false),
        "Alignment Guides survives host preference persistence"
    );
    assert!(app.ui.view.snap_to_glyph, "Alignment Guides leaves glyph snapping alone");
    drop(app);
    dismiss(&mut bar);
    open(&mut bar);
    check(&bar, "Snap to Glyph", true);
    dismiss(&mut bar);
    open_guides(&mut bar);
    check(&bar, "Alignment Guides", false);
    // Changes made through the existing command surfaces are reflected on the next opening too.
    {
        let mut app = bar.app();
        crate::menus::invoke(&mut app, "view.snapToGlyph", json!({}));
        app.run("prefs.set", json!({"key": "alignmentGuides", "value": true})).unwrap();
    }
    dismiss(&mut bar);
    open_guides(&mut bar);
    check(&bar, "Alignment Guides", true);
    dismiss(&mut bar);
    open(&mut bar);
    check(&bar, "Snap to Glyph", false);
    // Snap Moved Objects by Nearest Point starts on; a click turns it off.
    let nearest = check(&bar, "Snap Moved Objects by Nearest Point", true);
    bar.click_on(&nearest).settle();
    assert!(!bar.app().session.prefs.snap_moved_nearest);
    dismiss(&mut bar);
    open(&mut bar);
    check(&bar, "Snap Moved Objects by Nearest Point", false);
    // So does Snap Moved Objects Tangent to Paths.
    let tangent = check(&bar, "Snap Moved Objects Tangent to Paths", true);
    bar.click_on(&tangent).settle();
    assert!(!bar.app().session.prefs.snap_moved_tangent);
    dismiss(&mut bar);
    open(&mut bar);
    check(&bar, "Snap Moved Objects Tangent to Paths", false);
    // Snap to Slices starts off; a click turns it on.
    let slices = check(&bar, "Snap to Slices", false);
    bar.click_on(&slices).settle();
    assert!(bar.app().session.prefs.snap_to_slices);
    dismiss(&mut bar);
    open(&mut bar);
    check(&bar, "Snap to Slices", true);
}

/// [`tool_menu_bar`] with the Selection tool.
fn selection_tool_bar() -> (Shown, impl Drop) {
    tool_menu_bar("selection")
}

/// The Control bar over a new document with `tool`, in English, and the guard that puts the language back.
fn tool_menu_bar(tool: &str) -> (Shown, impl Drop + use<>) {
    struct RestoreLanguage(crate::i18n::Lang);
    impl Drop for RestoreLanguage {
        fn drop(&mut self) {
            crate::i18n::set_current(self.0);
        }
    }
    let language = RestoreLanguage(crate::i18n::current());
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.select_tool(tool);
    let mut bar = control_shown(app);
    bar.room(egui::vec2(1600.0, 700.0)).settle();
    (bar, language)
}

/// Each row of the Selection Options menu writes its preference, which `prefs.get` and the saved preferences then hold,
/// and the menu shows the choice when it opens again. The three rules of the selection box replace each other.
#[test]
fn the_selection_options_menu_sets_each_selection_preference() {
    let (mut bar, _language) = selection_tool_bar();
    let rows = [
        ("Fully Enclosed", "marqueeSelection", json!("enclosed")),
        ("Drag Direction", "marqueeSelection", json!("directional")),
        ("Touching", "marqueeSelection", json!("touching")),
        ("Object Selection by Path Only", "objectSelectionByPathOnly", json!(true)),
        ("Type Object Selection by Path Only", "typeSelectionByPathOnly", json!(true)),
        ("Select Inside Unfilled Shapes", "selectInsideUnfilledShapes", json!(true)),
        ("Select Blends and Envelopes by Artwork", "selectBlendsAndEnvelopesByArt", json!(true)),
        ("Double-Click to Isolate", "doubleClickToIsolate", json!(false)),
    ];
    for (label, key, value) in rows {
        bar.click("Selection Options").settle();
        let row = bar.find(label).unwrap_or_else(|| panic!("no {label}: {:?}", bar.names()));
        let on = value != json!(false);
        assert_eq!(bar.checked(&row), !on, "{label} before the click");
        bar.click_on(&row).settle();
        assert_eq!(bar.app().run("prefs.get", json!({ "key": key })).unwrap(), value, "{label}");
        assert_eq!(bar.app().ui.engine_prefs[key], value, "{label} is saved");
        assert!(bar.find(label).is_none(), "{label} closes the menu");
        bar.click("Selection Options").settle();
        let row = bar.named(label);
        assert_eq!(bar.checked(&row), on, "{label} after the click");
        if key == "marqueeSelection" {
            let chosen: Vec<&str> = ["Touching", "Fully Enclosed", "Drag Direction"]
                .into_iter()
                .filter(|rule| bar.find(rule).is_some_and(|row| bar.checked(&row)))
                .collect();
            assert_eq!(chosen, [label], "one rule at a time");
        }
        bar.key(egui::Key::Escape).settle();
    }
}

/// The Selection Options menu follows a change made in Preferences or by `prefs.set`.
#[test]
fn the_selection_options_menu_follows_the_preferences() {
    let (mut bar, _language) = selection_tool_bar();
    bar.app()
        .run("prefs.set", json!({"values": {"marqueeSelection": "directional", "typeSelectionByPathOnly": true, "doubleClickToIsolate": false}}))
        .unwrap();
    bar.click("Selection Options").settle();
    for (label, on) in [
        ("Touching", false),
        ("Drag Direction", true),
        ("Type Object Selection by Path Only", true),
        ("Object Selection by Path Only", false),
        ("Double-Click to Isolate", false),
    ] {
        let row = bar.named(label);
        assert_eq!(bar.checked(&row), on, "{label}");
    }
}

/// The Selection Options menu shows only with the Selection tool, a document open and the bar's Tool Options on.
#[test]
fn the_selection_options_menu_shows_only_with_the_selection_tool() {
    let (mut bar, _language) = selection_tool_bar();
    let shows = |bar: &mut Shown| bar.settle().find("Selection Options").is_some();
    assert!(shows(&mut bar));
    for tool in ["directSelection", "groupSelection", "pen"] {
        bar.app().select_tool(tool);
        assert!(!shows(&mut bar), "{tool}");
    }
    bar.app().select_tool("selection");
    assert!(shows(&mut bar), "the menu comes back with the tool");
    bar.app().run("window.control.options", json!({"group": "toolOptions", "visible": false})).unwrap();
    assert!(!shows(&mut bar), "Tool Options is off");
    bar.app().run("window.control.options", json!({"group": "toolOptions", "visible": true})).unwrap();
    assert!(shows(&mut bar));
    bar.app().run("file.close", json!({})).unwrap();
    assert!(!shows(&mut bar), "no document is open");
}

/// With nothing selected and with a rectangle selected, a narrow bar leaves Snapping out before the Selection Options
/// menu.
#[test]
fn the_selection_options_menu_stays_on_a_narrow_bar_after_snapping() {
    let (mut bar, _language) = selection_tool_bar();
    for case in ["nothing selected", "a rectangle"] {
        if case == "a rectangle" {
            bar.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
        }
        let seen = control_bar_widths(&mut bar, &["Selection Options", "Snapping", "Stroke:"]);
        assert!(seen.iter().any(|s| s.iter().all(|shown| *shown)), "{case}: a wide bar shows them all");
        assert!(seen.iter().any(|s| s[0] && !s[1]), "{case}: some width shows it without Snapping");
        assert!(seen.iter().all(|s| !s[1] || s[0]), "{case}: Snapping shows only with it");
        assert!(seen.iter().all(|s| !s[0] || s[2]), "{case}: it shows only with Stroke");
    }
}

/// The Selection Options menu takes no room from the controls of a selected rectangle or of selected type: every width
/// that shows it shows them too, and some width shows them without it.
#[test]
fn the_selection_options_menu_leaves_before_the_controls_of_the_selection() {
    let (mut bar, _language) = selection_tool_bar();
    let [x, y, w, h] = BAR_FIELDS;
    let shared = ["Opacity:", "Recolor Artwork", "Horizontal Align Left", "Transform", "Reference point", x, y, w, h];
    let cases = [
        ("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20}), ["Profile", "Global Edit Options"]),
        ("text.create", json!({"x": 10, "y": 100, "text": "Hi"}), ["Character:", "Paragraph:"]),
    ];
    for (command, params, own) in cases {
        let id = bar.app().run(command, params).unwrap()["id"].clone();
        bar.app().run("select.set", json!({ "ids": [id] })).unwrap();
        let names: Vec<&str> = ["Selection Options"].into_iter().chain(own).chain(shared).collect();
        let seen = control_bar_widths(&mut bar, &names);
        assert!(seen.iter().any(|s| s.iter().all(|shown| *shown)), "{command}: a wide bar shows {names:?}");
        for s in &seen {
            assert!(!s[0] || s[1..].iter().all(|shown| *shown), "{command}: it shows only with {:?}: {s:?}", &names[1..]);
        }
        let without = seen.iter().any(|s| !s[0] && s[1..].iter().all(|shown| *shown));
        assert!(without, "{command}: some width shows {:?} without it", &names[1..]);
    }
}

/// Each row of the New Type Options menu turns its preference the other way, which `prefs.get` and the saved preferences
/// then hold, and shows it when the menu opens again. The other three stay as they were.
#[test]
fn the_new_type_options_menu_sets_each_preference() {
    let (mut bar, _language) = tool_menu_bar("type");
    let rows = [
        ("Fill New Type Objects With Placeholder Text", "placeholderText", false),
        ("Auto Size New Area Type", "autoSizeAreaType", true),
        ("Start Lists From Typed Markers", "typedLists", false),
        ("Show Character Alternates", "showCharacterAlternates", false),
    ];
    let values = |bar: &Shown| rows.map(|(_, key, _)| bar.app().run("prefs.get", json!({ "key": key })).unwrap());
    for (i, (label, key, want)) in rows.into_iter().enumerate() {
        let mut expected = values(&bar);
        bar.click("New Type Options").settle();
        let row = bar.named(label);
        assert_eq!(bar.checked(&row), !want, "{label} before the click");
        bar.click_on(&row).settle();
        expected[i] = json!(want);
        assert_eq!(values(&bar), expected, "{label} changes its own preference");
        assert_eq!(bar.app().ui.engine_prefs[key], json!(want), "{label} is saved");
        bar.click("New Type Options").settle();
        let row = bar.named(label);
        assert_eq!(bar.checked(&row), want, "{label} after the click");
        bar.key(egui::Key::Escape).settle();
    }
}

/// The New Type Options menu shows a change made in Preferences or by `prefs.set`.
#[test]
fn the_new_type_options_menu_follows_the_preferences() {
    let (mut bar, _language) = tool_menu_bar("areaType");
    bar.app().run("prefs.set", json!({"values": {"autoSizeAreaType": true, "typedLists": false}})).unwrap();
    bar.settle().click("New Type Options").settle();
    for (label, on) in [
        ("Fill New Type Objects With Placeholder Text", true),
        ("Auto Size New Area Type", true),
        ("Start Lists From Typed Markers", false),
        ("Show Character Alternates", true),
    ] {
        let row = bar.named(label);
        assert_eq!(bar.checked(&row), on, "{label}");
    }
}

/// The New Type Options menu shows only with a Type tool, a document open and the bar's Tool Options on, and the Character
/// group does not have to show.
#[test]
fn the_new_type_options_menu_shows_only_with_a_type_tool() {
    let (mut bar, _language) = tool_menu_bar("type");
    let shows = |bar: &mut Shown| bar.settle().find("New Type Options").is_some();
    assert!(shows(&mut bar));
    for (tool, shown) in
        [("selection", false), ("verticalTypeOnPath", true), ("touchType", false), ("areaType", true), ("pen", false), ("type", true)]
    {
        bar.app().select_tool(tool);
        assert_eq!(shows(&mut bar), shown, "{tool}");
    }
    for (group, menu) in [("character", true), ("toolOptions", false)] {
        bar.app().run("window.control.options", json!({"group": group, "visible": false})).unwrap();
        assert_eq!(shows(&mut bar), menu, "{group} is off");
        bar.app().run("window.control.options", json!({"group": group, "visible": true})).unwrap();
        assert!(shows(&mut bar), "{group} is on again");
    }
    bar.app().run("file.close", json!({})).unwrap();
    assert!(!shows(&mut bar), "no document is open");
}

/// A row of the New Type Options menu leaves the text being typed, and the characters selected in it, as they are, and
/// makes no undo step.
#[test]
fn the_new_type_options_menu_keeps_the_text_being_edited() {
    let (mut bar, _language) = tool_menu_bar("type");
    let editing = {
        let mut app = bar.app();
        app.run("text.create", json!({"x": 20, "y": 80, "text": "Letters"})).unwrap();
        app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
        app.session.set_tool_option("select", &json!({"start": 1, "end": 4}));
        crate::panels::character::text_editing(&app).expect("the text is being edited")
    };
    assert_eq!((editing.1, editing.2), (1, 4), "three characters are selected");
    // Room for the type, alignment and transform groups too, which show while text is edited.
    bar.room(egui::vec2(4000.0, 700.0)).settle();
    let undo = bar.app().session.active().unwrap().history.undo.len();
    bar.click("New Type Options").settle().click("Show Character Alternates").settle();
    let app = bar.app();
    assert!(!app.session.prefs.show_character_alternates, "the row ran");
    assert_eq!(crate::panels::character::text_editing(&app), Some(editing));
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}

/// With no type selected, a narrow bar leaves Snapping out before the New Type Options menu, and the menu before the
/// Character group.
#[test]
fn the_new_type_options_menu_leaves_a_narrow_bar_after_snapping() {
    let (mut bar, _language) = tool_menu_bar("type");
    let seen = control_bar_widths(&mut bar, &["Snapping", "New Type Options", "Character:"]);
    assert!(seen.iter().any(|s| s.iter().all(|shown| *shown)), "a wide bar shows them all");
    assert!(seen.iter().any(|s| !s[0] && s[1]), "some width shows it without Snapping");
    assert!(seen.iter().any(|s| !s[1] && s[2]), "some width shows the Character group without it");
    assert!(seen.iter().all(|s| (!s[0] || s[1]) && (!s[1] || s[2])), "they leave in that order");
}

/// The Selection tool's hint, with and without a Repeater's handles, names the key that switches the selection box's
/// rule during a drag. It comes after the hint to duplicate, which a narrow Help Bar would cut off otherwise.
#[test]
fn the_selection_hints_name_the_key_that_switches_the_selection_box() {
    for tool in ["selection", "selection.repeater"] {
        let hint = super::tool_hint(tool, false).unwrap();
        let key = hint.iter().position(|(text, bold)| *bold && text == "E").unwrap_or_else(|| panic!("{tool}: {hint:?}"));
        assert!(hint.get(key + 1).is_some_and(|(text, _)| text.contains("selection box")), "{tool}: {hint:?}");
        let duplicate = hint.iter().position(|(text, _)| text.contains("to duplicate"));
        assert!(duplicate.is_some_and(|at| at < key), "{tool}: {hint:?}");
    }
}

/// The labels of the Control bar panel menu's groups of options, in the menu's order.
const CONTROL_BAR_GROUP_LABELS: [&str; 15] = [
    "Snapping",
    "Anchor Points",
    "Tool Options",
    "Object Options",
    "Image Options",
    "Fill and Stroke",
    "Opacity",
    "Graphic Style",
    "Character",
    "Paragraph",
    "Vertical Alignment",
    "Align and Distribute",
    "Transform",
    "Artboard Options",
    "Document Options",
];

/// Opens the Control bar's panel menu with its button unless it is open.
fn open_control_bar_menu(bar: &mut Shown) {
    bar.settle();
    if bar.find("Dock to Bottom").is_none() {
        bar.click("Panel menu").settle();
    }
    assert!(bar.find("Dock to Bottom").is_some(), "the panel menu opens: {:?}", bar.names());
}

/// With every group of options off, the Control bar keeps its gripper, the selection's label and
/// its panel menu, which lists every group off; nothing selected shows no Document Setup either.
#[test]
fn the_control_bar_keeps_its_label_and_menu_with_every_group_off() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    for group in crate::chrome::CONTROL_BAR_GROUPS {
        app.run("window.control.options", json!({ "group": group, "visible": false })).unwrap();
    }
    let label = crate::panels::appearance::object_label(&app).to_owned();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(1400.0, 900.0)).settle();
    assert!(bar.shows(&label), "the label stays: {:?}", bar.names());
    for s in ["Snapping", "Stroke:", "Opacity:", "Style:", "Transform", BAR_FIELDS[0]] {
        assert!(!bar.shows(s), "{s} is off");
    }
    open_control_bar_menu(&mut bar);
    for label in CONTROL_BAR_GROUP_LABELS {
        let item = bar.find(label).unwrap_or_else(|| panic!("{label} is listed: {:?}", bar.names()));
        assert!(!bar.checked(&item), "{label} is listed, off");
    }
    bar.key(egui::Key::Escape);
    bar.app().run("select.set", json!({ "ids": [] })).unwrap();
    bar.settle();
    assert!(!bar.shows("Document Setup") && !bar.shows("Preferences"), "{:?}", bar.names());
}

/// The Control bar's selection label follows a selection whose middle object changes while its
/// length, first and last object stay the same, and a target circle with the selection unchanged.
#[test]
fn the_control_bar_label_follows_every_selected_object() {
    use crate::tests_removeanchors::{control_frame, has};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = |v: serde_json::Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let r: Vec<_> = (0..3).map(|i| id(app.run("shape.rectangle", json!({"x": i * 30, "y": 10, "width": 20, "height": 20})).unwrap())).collect();
    let t = id(app.run("text.create", json!({"x": 10, "y": 100, "text": "Hi"})).unwrap());
    app.run("select.set", json!({ "ids": r })).unwrap();
    let ctx = crate::testing::ui_context();
    let alike = crate::panels::appearance::object_label(&app);
    assert!(has(&control_frame(&mut app, &ctx, vec![]), alike), "{alike}");
    app.session.active_mut().unwrap().selection.objects[1] = t;
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "Mixed Objects"), "{bar:?}");
    let layer = app.session.active().unwrap().doc.default_layer().unwrap();
    app.session.active_mut().unwrap().selection.target = Some(layer);
    assert!(has(&control_frame(&mut app, &ctx, vec![]), "Layer"), "the targeted layer");
}

/// With `showSelectionCountInControlBar` enabled (off by default), the Control bar prefixes its
/// object label with the selection count in parentheses when two or more objects are selected,
/// counting a group as one object, and omits the count for zero/one object or a targeted layer
/// (#15375).
#[test]
fn the_control_bar_shows_selected_object_count_only_when_enabled_for_multiple_objects() {
    use crate::tests_removeanchors::{control_frame, has};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = |v: serde_json::Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let polys: Vec<_> =
        (0..5).map(|i| id(app.run("shape.polygon", json!({"cx": 30 + i * 40, "cy": 40, "radius": 15, "sides": 6})).unwrap())).collect();
    let t = id(app.run("text.create", json!({"x": 10, "y": 120, "text": "Hi"})).unwrap());
    let ctx = crate::testing::ui_context();

    // Off by default: multiple polygons show plain "Polygon".
    assert!(!app.session.prefs.show_selection_count_in_control_bar);
    app.run("select.set", json!({ "ids": polys })).unwrap();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "Polygon") && !has(&bar, "(5) Polygon"), "{bar:?}");

    // Turn preference on.
    app.run("prefs.set", json!({"key": "showSelectionCountInControlBar", "value": true})).unwrap();

    // No selection: no count.
    app.run("select.set", json!({ "ids": [] })).unwrap();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "No Selection"), "{bar:?}");

    // Single polygon: plain kind label without count.
    app.run("select.set", json!({ "ids": [polys[0]] })).unwrap();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "Polygon") && !has(&bar, "(1) Polygon"), "{bar:?}");

    // Five polygons: "(5) Polygon".
    app.run("select.set", json!({ "ids": polys })).unwrap();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "(5) Polygon"), "{bar:?}");

    // Two mixed objects: "(2) Mixed Objects".
    app.run("select.set", json!({ "ids": [polys[0], t] })).unwrap();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "(2) Mixed Objects"), "{bar:?}");

    // Targeted layer with multiple objects selected: plain "Layer" without count.
    let layer = app.session.active().unwrap().doc.default_layer().unwrap();
    app.session.active_mut().unwrap().selection.target = Some(layer);
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "Layer") && !has(&bar, "(2) Layer"), "{bar:?}");
    app.session.active_mut().unwrap().selection.target = None;

    // A group counts as one object (no count), even if one of its own children is also in the
    // selection; a group + another separate object counts as two.
    app.run("select.set", json!({ "ids": [polys[0], polys[1]] })).unwrap();
    let group_id = id(app.run("object.group", json!({})).unwrap());
    app.run("select.set", json!({ "ids": [group_id] })).unwrap();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "Group") && !has(&bar, "(1) Group") && !has(&bar, "(2) Group"), "{bar:?}");

    app.run("select.set", json!({ "ids": [group_id, polys[0]] })).unwrap();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "Group") && !has(&bar, "(2) Group"), "{bar:?}");

    app.run("select.set", json!({ "ids": [group_id, polys[0], t] })).unwrap();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "(2) Mixed Objects") && !has(&bar, "(3) Mixed Objects"), "{bar:?}");

    app.run("select.set", json!({ "ids": [group_id, t] })).unwrap();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "(2) Mixed Objects"), "{bar:?}");
}

/// Hovering the Control bar's object label with `showSelectionCountInControlBar` enabled shows
/// the selection's anchor point, closed path, and open path counts (omitting zero counts), and
/// shows nothing when the preference is off or when no path geometry is selected (#15449).
#[test]
fn the_control_bar_object_label_shows_path_counts_on_hover_when_enabled() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = |v: serde_json::Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let r1 = id(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap());
    let r2 = id(app.run("shape.rectangle", json!({"x": 50, "y": 10, "width": 30, "height": 20})).unwrap());
    let open = id(app.run("path.create", json!({"d": "M10 60 L40 60 L60 90"})).unwrap());
    let text = id(app.run("text.create", json!({"x": 10, "y": 130, "text": "Hi"})).unwrap());
    let intertwine_id = {
        let st = app.session.active_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        let layer_id = doc.layers[0].id;
        let ir = doc.node(r1).unwrap().clone();
        let io = doc.node(open).unwrap().clone();
        let ir = vectorcraft_doc::Node { id: doc.alloc_id(), ..ir };
        let io = vectorcraft_doc::Node { id: doc.alloc_id(), ..io };
        let intertwine_id = doc.alloc_id();
        doc.insert(
            Some(layer_id),
            usize::MAX,
            vectorcraft_doc::Node::new(intertwine_id, vectorcraft_doc::NodeKind::Intertwine { children: vec![Arc::new(ir), Arc::new(io)] }),
        )
        .unwrap();
        st.revision += 1;
        intertwine_id
    };
    let mut bar = control_shown(app);

    let hover_tip = |bar: &mut Shown, label: &str| -> (Option<String>, Vec<String>) {
        bar.settle();
        let at = bar.find(label).unwrap_or_else(|| panic!("missing `{label}` in {:?}", bar.names())).rect.center();
        let described = bar.find(label).and_then(|t| bar.tree().description_of(t.node).map(str::to_owned));
        bar.frame(vec![egui::Event::PointerMoved(at)]);
        bar.advance(2.0).frame(Vec::new()).frame(Vec::new());
        let shown: Vec<String> = bar
            .texts()
            .into_iter()
            .filter(|t| t.text.contains("Anchor Points:") || t.text.contains("Closed Paths:") || t.text.contains("Open Paths:"))
            .map(|t| t.text)
            .collect();
        bar.frame(vec![egui::Event::PointerGone]).frame(Vec::new());
        (described, shown)
    };

    // Preference off: hovering "Mixed Objects" shows no path counts tooltip.
    bar.app().run("select.set", json!({ "ids": [r1, open] })).unwrap();
    let (described, shown) = hover_tip(&mut bar, "Mixed Objects");
    assert!(described.is_none() && shown.is_empty(), "off by default: described={described:?}, shown={shown:?}");

    // Turn preference on.
    bar.app().run("prefs.set", json!({"key": "showSelectionCountInControlBar", "value": true})).unwrap();

    // Single closed rectangle: Anchor Points + Closed Paths only (no Open Paths).
    bar.app().run("select.set", json!({ "ids": [r1] })).unwrap();
    let (described, shown) = hover_tip(&mut bar, "Rectangle");
    let expected = "Anchor Points: 4\nClosed Paths: 1";
    assert_eq!(described.as_deref(), Some(expected));
    assert!(shown.iter().any(|t| t == expected), "{shown:?}");

    // Single open 3-point path: Anchor Points + Open Paths only (no Closed Paths).
    bar.app().run("select.set", json!({ "ids": [open] })).unwrap();
    let (described, shown) = hover_tip(&mut bar, "Path");
    let expected = "Anchor Points: 3\nOpen Paths: 1";
    assert_eq!(described.as_deref(), Some(expected));
    assert!(shown.iter().any(|t| t == expected), "{shown:?}");

    // Intertwine object: walks member paths inside the Intertwine container.
    bar.app().run("select.set", json!({ "ids": [intertwine_id] })).unwrap();
    let (described, shown) = hover_tip(&mut bar, "Intertwine");
    let expected = "Anchor Points: 7\nClosed Paths: 1\nOpen Paths: 1";
    assert_eq!(described.as_deref(), Some(expected));
    assert!(shown.iter().any(|t| t == expected), "{shown:?}");

    // Blend, Envelope, and Repeat containers: walk `children`, `content`, and `source` via `Node::children`.
    let b1 = id(bar.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap());
    let b2 = id(bar.app().run("shape.rectangle", json!({"x": 60, "y": 10, "width": 20, "height": 20})).unwrap());
    let blend_id = id(bar.app().run("object.blend.make", json!({"ids": [b1.0, b2.0], "steps": 1})).unwrap());
    bar.app().run("select.set", json!({ "ids": [blend_id] })).unwrap();
    let (described, shown) = hover_tip(&mut bar, "Blend");
    let expected = "Anchor Points: 8\nClosed Paths: 2";
    assert_eq!(described.as_deref(), Some(expected));
    assert!(shown.iter().any(|t| t == expected), "{shown:?}");

    let e_art = id(bar.app().run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 40})).unwrap());
    let e_top = id(bar.app().run("path.create", json!({"d": "M100 100 L130 80 L160 100 L160 140 L100 140 Z"})).unwrap());
    bar.app().run("select.set", json!({ "ids": [e_art, e_top] })).unwrap();
    let env_id = id(bar.app().run("object.envelope.makeWithTopObject", json!({})).unwrap());
    bar.app().run("select.set", json!({ "ids": [env_id] })).unwrap();
    let (described, shown) = hover_tip(&mut bar, "Envelope");
    let expected = "Anchor Points: 4\nClosed Paths: 1";
    assert_eq!(described.as_deref(), Some(expected));
    assert!(shown.iter().any(|t| t == expected), "{shown:?}");

    let rep_src = id(bar.app().run("path.create", json!({"d": "M10 10 L40 10 L60 40"})).unwrap());
    bar.app().run("select.set", json!({ "ids": [rep_src] })).unwrap();
    let rep_id = id(bar.app().run("object.repeat.mirror", json!({})).unwrap());
    bar.app().run("select.set", json!({ "ids": [rep_id] })).unwrap();
    let (described, shown) = hover_tip(&mut bar, "Mirror Repeat");
    let expected = "Anchor Points: 3\nOpen Paths: 1";
    assert_eq!(described.as_deref(), Some(expected));
    assert!(shown.iter().any(|t| t == expected), "{shown:?}");

    // Group of 2 rectangles (plus duplicate child in selection) + open path + text:
    // 8 + 3 = 11 anchors, 2 closed paths, 1 open path; child is not double-counted.
    bar.app().run("select.set", json!({ "ids": [r1, r2] })).unwrap();
    let group_id = id(bar.app().run("object.group", json!({})).unwrap());
    bar.app().session.active_mut().unwrap().selection.objects = vec![group_id, r1, open, text];
    let (described, shown) = hover_tip(&mut bar, "(3) Mixed Objects");
    let expected = "Anchor Points: 11\nClosed Paths: 2\nOpen Paths: 1";
    assert_eq!(described.as_deref(), Some(expected));
    assert!(shown.iter().any(|t| t == expected), "{shown:?}");

    // Overlapping appearance subjects (rowless graph series group + one of its child mark paths):
    // `appearance_selection()` retains both, and the shared visited set ensures the child mark is
    // counted only once regardless of selection order.
    let graph_id =
        id(bar.app().run("graph.create", json!({"type": "column", "x": 10, "y": 10, "width": 100, "height": 80, "csv": ",s1\nQ1,1"})).unwrap());
    let (series_group, series_mark) = {
        let app = bar.app();
        let doc = &app.session.active().unwrap().doc;
        let graph = doc.node(graph_id).unwrap();
        let sg = graph.children().unwrap().iter().find(|c| doc.is_graph_series_group(c)).expect("graph has a series group");
        assert!(sg.appearance.items.is_empty(), "series group is rowless");
        let mark = sg.children().unwrap().iter().find(|c| matches!(c.kind, vectorcraft_doc::NodeKind::Path { .. })).expect("series has a mark path");
        (sg.id, mark.id)
    };
    bar.app().run("select.set", json!({ "ids": [series_group] })).unwrap();
    let (sg_desc, sg_shown) = hover_tip(&mut bar, "Group");
    assert!(sg_desc.is_some() && !sg_shown.is_empty(), "series group has path counts: {sg_desc:?}");
    for overlapping in [vec![series_group, series_mark], vec![series_mark, series_group]] {
        bar.app().session.active_mut().unwrap().selection.objects = overlapping;
        assert_eq!(bar.app().session.appearance_selection().count(), 2);
        let (described, shown) = hover_tip(&mut bar, "(2) Mixed Objects");
        assert_eq!(described, sg_desc);
        assert_eq!(shown, sg_shown);
    }

    // Single text object (no paths): no path counts tooltip.
    bar.app().run("select.set", json!({ "ids": [text] })).unwrap();
    let (described, shown) = hover_tip(&mut bar, "Type");
    assert!(described.is_none() && shown.is_empty(), "text has no paths: described={described:?}, shown={shown:?}");
}

/// Toggling `showSelectionCountInControlBar` without changing the selection invalidates the
/// retained Control slot (`control_version`) so a single selected path's hover tooltip updates
/// immediately even when the Graphic Style group is hidden (#15449).
#[test]
fn toggling_selection_count_pref_updates_retained_control_bar_tooltip() {
    use craft::ui::runtime::env::WindowKey;
    use craft::ui::shell::AppShell;

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let r1 =
        vectorcraft_doc::NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({ "ids": [r1] })).unwrap();
    app.run("window.control.options", json!({ "group": "graphicStyle", "visible": false })).unwrap();

    let mut bar = Shown::new(app, egui::vec2(1600.0, 300.0), |app, ui| {
        let ctx = ui.ctx().clone();
        AppShell::new(WindowKey::main())
            .options_bar(true, |app| crate::chrome::control_version(app, &ctx), |ui, _, app| crate::chrome::control_bar(app, ui))
            .body(|_, _, _| {})
            .show(ui, app);
    });

    let hover_tip = |bar: &mut Shown| -> (Option<String>, Vec<String>) {
        bar.settle();
        let at = bar.find("Rectangle").unwrap_or_else(|| panic!("missing `Rectangle` in {:?}", bar.names())).rect.center();
        let described = bar.find("Rectangle").and_then(|t| bar.tree().description_of(t.node).map(str::to_owned));
        bar.frame(vec![egui::Event::PointerMoved(at)]);
        bar.advance(2.0).frame(Vec::new()).frame(Vec::new());
        let shown: Vec<String> = bar
            .texts()
            .into_iter()
            .filter(|t| t.text.contains("Anchor Points:") || t.text.contains("Closed Paths:") || t.text.contains("Open Paths:"))
            .map(|t| t.text)
            .collect();
        bar.frame(vec![egui::Event::PointerGone]).frame(Vec::new());
        (described, shown)
    };

    bar.settle();
    let v_off = crate::chrome::control_version(&bar.app(), bar.fixture.ctx());
    assert!(v_off.is_some(), "single selected path with Graphic Style hidden uses the retained Control slot");
    let (described, shown) = hover_tip(&mut bar);
    assert!(described.is_none() && shown.is_empty(), "pref off: described={described:?}, shown={shown:?}");

    // Enable the preference without changing the selection.
    bar.app().run("prefs.set", json!({"key": "showSelectionCountInControlBar", "value": true})).unwrap();
    let v_on = crate::chrome::control_version(&bar.app(), bar.fixture.ctx());
    assert!(v_on.is_some() && v_on != v_off, "enabling pref must change control_version ({v_off:?} -> {v_on:?})");
    let (described, shown) = hover_tip(&mut bar);
    let expected = "Anchor Points: 4\nClosed Paths: 1";
    assert_eq!(described.as_deref(), Some(expected));
    assert!(shown.iter().any(|t| t == expected), "{shown:?}");

    // Disable the preference without changing the selection.
    bar.app().run("prefs.set", json!({"key": "showSelectionCountInControlBar", "value": false})).unwrap();
    let v_off2 = crate::chrome::control_version(&bar.app(), bar.fixture.ctx());
    assert!(v_off2.is_some() && v_off2 != v_on, "disabling pref must change control_version ({v_on:?} -> {v_off2:?})");
    let (described, shown) = hover_tip(&mut bar);
    assert!(described.is_none() && shown.is_empty(), "pref off again: described={described:?}, shown={shown:?}");
}

/// A group of options that is off takes no room in the Control bar: with Fill and Stroke, Opacity
/// and Graphic Style off, or Transform off, the Align buttons fit a narrower window, and the panel
/// menu button still shows there.
#[test]
fn groups_that_are_off_leave_their_room_to_the_later_groups() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let ids: Vec<serde_json::Value> =
        [10, 100].iter().map(|x| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone()).collect();
    app.run("select.set", json!({ "ids": ids })).unwrap();
    let mut bar = control_shown(app);
    // The narrowest window, in steps of 10 points, whose bar shows the Align buttons.
    let narrowest = |bar: &mut Shown| {
        (40..=240).map(|w| w as f32 * 10.0).find(|&w| {
            bar.room(egui::vec2(w, 300.0)).settle();
            bar.find("Horizontal Align Left").is_some() && bar.find("Panel menu").is_some()
        })
    };
    let all = narrowest(&mut bar).expect("the Align buttons show in a wide window");
    for group in ["fillStroke", "opacity", "graphicStyle"] {
        bar.app().run("window.control.options", json!({ "group": group, "visible": false })).unwrap();
    }
    let fewer = narrowest(&mut bar).expect("they show with fewer groups");
    assert!(fewer < all, "the Align buttons fit {fewer} wide with three groups off, {all} with every group on");
    for group in ["fillStroke", "opacity", "graphicStyle"] {
        bar.app().run("window.control.options", json!({ "group": group, "visible": true })).unwrap();
    }
    bar.app().run("window.control.options", json!({"group": "transform", "visible": false})).unwrap();
    let no_transform = narrowest(&mut bar).expect("they show without Transform");
    assert!(no_transform < all, "without the Transform link's room the Align buttons fit {no_transform} wide, {all} with it");
}

/// The Control bar's align buttons take in the outside-edge ones while the General preference is on, and leave
/// them out again when it is turned off.
#[test]
fn the_control_bar_shows_the_outside_edge_buttons_with_the_preference() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let ids: Vec<serde_json::Value> =
        [10, 100].iter().map(|x| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone()).collect();
    app.run("select.set", json!({ "ids": ids })).unwrap();
    let mut bar = control_shown(app);
    let outside = ["Horizontal Align Outside Left", "Horizontal Align Outside Right", "Vertical Align Outside Top", "Vertical Align Outside Bottom"];
    bar.room(egui::vec2(2400.0, 300.0)).settle();
    assert!(bar.find("Horizontal Align Left").is_some() && outside.iter().all(|n| bar.find(n).is_none()), "off by default");
    bar.app().run("prefs.set", json!({"key": "alignOutsideEdges", "value": true})).unwrap();
    bar.settle();
    assert!(outside.iter().all(|n| bar.find(n).is_some()), "on with the preference");
    bar.app().run("prefs.set", json!({"key": "alignOutsideEdges", "value": false})).unwrap();
    bar.settle();
    assert!(outside.iter().all(|n| bar.find(n).is_none()), "off again");
}

/// With the Artboard tool, the Artboard Options group holds the artboard's own controls and the
/// Transform group the Transform link and the X/Y/W/H fields; each one off leaves the other, and
/// with Artboard Options off the fields find room in a window that is too narrow for them otherwise.
#[test]
fn the_artboard_tool_s_control_bar_follows_its_two_groups() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("artboard");
    let mut bar = control_shown(app);
    bar.room(egui::vec2(2400.0, 300.0)).settle();
    for s in ["Artboard", "Name:", "Transform", "Move Artwork with Artboard"] {
        assert!(bar.shows(s), "{s} shows with every group on: {:?}", bar.names());
    }
    let options = |bar: &mut Shown, visible: bool| {
        bar.app().run("window.control.options", json!({"group": "artboardOptions", "visible": visible})).unwrap();
    };
    // Some width shows the fields with Artboard Options off and leaves them out with it on.
    let freed = (40..=240).map(|w| w as f32 * 10.0).any(|w| {
        bar.room(egui::vec2(w, 300.0));
        options(&mut bar, true);
        let on = bar.settle().shows(BAR_FIELDS[0]);
        options(&mut bar, false);
        let off = bar.settle().shows(BAR_FIELDS[0]);
        !on && off
    });
    assert!(freed, "with Artboard Options off the fields find room in a window too narrow for them otherwise");
    options(&mut bar, false);
    bar.room(egui::vec2(2400.0, 300.0)).settle();
    assert!(!bar.shows("Name:") && !bar.shows("Move Artwork with Artboard"), "{:?}", bar.names());
    assert!(bar.shows("Artboard") && bar.shows("Transform") && bar.shows(BAR_FIELDS[0]), "{:?}", bar.names());
    options(&mut bar, true);
    bar.app().run("window.control.options", json!({"group": "transform", "visible": false})).unwrap();
    bar.settle();
    assert!(!bar.shows("Transform") && !bar.shows(BAR_FIELDS[0]), "{:?}", bar.names());
    assert!(bar.shows("Name:") && bar.shows("Move Artwork with Artboard"), "{:?}", bar.names());
}

/// While the Artboard tool is in use, the Control bar has Include Locked and Hidden between Move and Scale Artwork
/// with Artboard. A click sets the preference, and the box follows a change made elsewhere. It works while either
/// of the two is on. While both are off it is dimmed, a click leaves the preference as it is, and the tooltip gives
/// the reason.
#[test]
fn the_artboard_tool_s_control_bar_includes_locked_and_hidden_art() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let name = "Include Locked and Hidden";
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("selection");
    let mut bar = control_shown(app);
    bar.room(egui::vec2(3000.0, 300.0)).settle();
    assert!(bar.find(name).is_none(), "the Selection tool does not have it");
    bar.app().select_tool("artboard");
    bar.settle();
    let [before, own, after] = ["Move Artwork with Artboard", name, "Scale Artwork with Artboard"].map(|n| bar.named(n).rect);
    assert!(before.right() <= own.left() && own.right() <= after.left(), "{before:?} {own:?} {after:?}");
    let on = |bar: &Shown| bar.app().session.prefs.move_locked_with_artboard;
    for want in [true, false] {
        bar.click(name).settle();
        assert_eq!(on(&bar), want, "a click sets the preference");
        let target = bar.named(name);
        assert_eq!(bar.checked(&target), want, "the box shows it");
    }
    bar.app().run("prefs.set", json!({"key": "moveLockedWithArtboard", "value": true})).unwrap();
    let target = bar.settle().named(name);
    assert!(bar.checked(&target), "the box follows a change made elsewhere");
    assert!(!bar.tree().is_disabled_key(target.node));

    bar.click("Scale Artwork with Artboard").settle();
    bar.click("Move Artwork with Artboard").settle();
    bar.click(name).settle();
    assert!(!on(&bar), "a click sets the preference with Scale Artwork with Artboard alone");

    bar.click("Scale Artwork with Artboard").settle();
    let target = bar.named(name);
    assert!(bar.tree().is_disabled_key(target.node), "dimmed while neither option is on");
    bar.click_on(&target).settle();
    assert!(!on(&bar), "a click on the dimmed box changes nothing");
    bar.frame(vec![egui::Event::PointerGone]).settle();
    bar.frame(vec![egui::Event::PointerMoved(target.rect.center())]);
    bar.advance(2.0).frame(Vec::new()).frame(Vec::new());
    let reason = "Turn on Move Artwork with Artboard or Scale Artwork with Artboard to use this option.";
    assert!(bar.texts().iter().any(|t| t.text == reason), "the tooltip gives the reason: {:?}", bar.texts());
}

/// A Control bar that runs out of room leaves Include Locked and Hidden out before the Snapping menu and before Move and
/// Scale Artwork with Artboard, which show or go together.
#[test]
fn include_locked_and_hidden_leaves_the_control_bar_before_its_neighbors() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.select_tool("artboard");
    let mut bar = control_shown(app);
    let names = ["Include Locked and Hidden", "Snapping", "Move Artwork with Artboard", "Scale Artwork with Artboard"];
    let seen = control_bar_widths_from(&mut bar, &names, 3000);
    assert!(seen.iter().any(|s| s[0]), "a wide bar shows it");
    assert!(seen.iter().all(|s| !s[0] || (s[1] && s[2])), "it never shows without Snapping and its neighbors");
    assert!(seen.iter().any(|s| s[1] && s[2] && !s[0]), "some width shows them without it");
    assert!(seen.iter().all(|s| s[2] == s[3]), "its neighbors show or go together");
}

/// Whether the Control bar shows each of `names`, at each width from 2400 down to 150 points in 10-point steps.
fn control_bar_widths(bar: &mut Shown, names: &[&str]) -> Vec<Vec<bool>> {
    control_bar_widths_from(bar, names, 2400)
}

/// [`control_bar_widths`] from `widest` points down, for a bar with more members than 2400 points hold.
fn control_bar_widths_from(bar: &mut Shown, names: &[&str], widest: u16) -> Vec<Vec<bool>> {
    (15..=widest / 10)
        .rev()
        .map(|w| {
            bar.room(egui::vec2(w as f32 * 10.0, 300.0)).settle();
            names.iter().map(|name| bar.find(name).is_some()).collect()
        })
        .collect()
}

/// A 20 × 20 PNG, half black and half white, written to a folder `dir` of its own; its path.
fn half_png(dir: &str) -> std::path::PathBuf {
    let img = image::RgbaImage::from_fn(20, 20, |x, _| image::Rgba(if x < 10 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let dir = vectorcraft_testkit::temp_dir(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("half.png");
    std::fs::write(&path, &png).unwrap();
    path
}

/// As its room runs short the Control bar leaves its members out in its priority order: some width shows the first
/// of each pair without the second, which goes before it. Select Similar never shows while one of a selected image's
/// controls is left out, and the X, Y, W and H fields show or go together, before the groups ahead of them.
#[test]
fn the_control_bar_leaves_members_out_in_its_priority_order() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    let path = half_png("control-bar-priority");
    let linked = app.run("file.place", json!({"path": path, "link": true})).unwrap()["ids"].clone();
    let embedded = app.run("file.place", json!({"path": path, "link": false})).unwrap()["ids"].clone();
    let mut bar = control_shown(app);
    let select = |bar: &mut Shown, ids: serde_json::Value| {
        bar.app().run("select.set", json!({ "ids": ids })).unwrap();
    };
    let groups = |bar: &mut Shown, groups: &[&str], visible: bool| {
        for group in groups {
            bar.app().run("window.control.options", json!({ "group": group, "visible": visible })).unwrap();
        }
    };
    // A wide bar shows `kept` and `left`, and some width shows `kept` without `left`.
    let left_first = |bar: &mut Shown, case: &str, kept: &str, left: &str| {
        let seen = control_bar_widths(bar, &[kept, left]);
        assert!(seen.iter().any(|s| s[0] && s[1]), "{case}: a wide bar shows {kept} and {left}");
        assert!(seen.iter().any(|s| s[0] && !s[1]), "{case}: some width shows {kept} without {left}");
    };

    select(&mut bar, json!([rect]));
    groups(&mut bar, &["fillStroke"], false);
    left_first(&mut bar, "a rectangle", "Style:", "Opacity:");
    groups(&mut bar, &["fillStroke"], true);

    select(&mut bar, json!([]));
    groups(&mut bar, &["fillStroke", "opacity", "graphicStyle"], false);
    left_first(&mut bar, "nothing selected", "Preferences", "Document Setup");
    groups(&mut bar, &["fillStroke", "opacity", "graphicStyle"], true);

    select(&mut bar, linked);
    left_first(&mut bar, "a linked image", "Embed", "Edit Original");

    select(&mut bar, json!([]));
    bar.app().select_tool("artboard");
    left_first(&mut bar, "the Artboard tool", "Transform", "Rearrange All Artboards");
    bar.app().select_tool("selection");

    // With these groups off, the image's controls come right before Select Similar.
    select(&mut bar, embedded);
    let ahead = ["opacity", "graphicStyle", "alignDistribute", "transform"];
    groups(&mut bar, &ahead, false);
    let seen = control_bar_widths(&mut bar, &["Remove Background", "Select Similar Objects"]);
    assert!(seen.iter().any(|s| s[0] && s[1]), "a wide bar shows Select Similar after the image's controls");
    assert!(seen.iter().any(|s| s[0] && !s[1]), "some width shows the image's controls without Select Similar");
    assert!(seen.iter().all(|s| !s[1] || s[0]), "Select Similar shows while an image control is left out");
    groups(&mut bar, &ahead, true);

    select(&mut bar, json!([rect]));
    let [x, y, w, h] = BAR_FIELDS;
    let seen = control_bar_widths(&mut bar, &["Horizontal Align Left", x, y, w, h]);
    assert_eq!(seen.len(), 226);
    assert!(seen.iter().any(|s| s[0] && s[1]), "a wide bar shows the fields and the Align buttons");
    assert!(seen.iter().any(|s| s[0] && !s[1]), "some width shows the Align buttons without X and Y");
    assert!(seen.iter().all(|s| !s[0] || s[3] && s[4]), "the Align buttons leave before Width and Height");
    left_first(&mut bar, "a rectangle", x, "Opacity:");
}

#[test]
fn the_control_bar_keeps_size_and_aspect_lock_when_position_does_not_fit() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.ui_scaling = 1.25;
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.run("window.workspace", json!({"name": "Touch"})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [rect]})).unwrap();
    let mut bar = control_shown(app);
    let [x, y, w, h] = BAR_FIELDS;
    let lock = "Maintain aspect ratio";
    let reference = "Reference point";
    for units in ["Points", "Millimeters"] {
        bar.app().run("document.setUnits", json!({"units": units})).unwrap();
        // The reported window was 1026 pixels wide at 125% UI scaling.
        bar.room(egui::vec2(1026.0 / 1.25, 300.0)).settle();
        assert!([w, lock, h].into_iter().all(|name| bar.find(name).is_some()), "{units}: dimensions at the reported width: {:?}", bar.names());
        let seen = control_bar_widths(&mut bar, &[x, y, w, lock, h, reference]);
        assert_eq!(seen.len(), 226);
        assert!(seen.iter().any(|s| s[5]), "{units}: a wide bar shows the reference point");
        assert!(seen.iter().all(|s| s[0] == s[1]), "{units}: X and Y fit together");
        assert!(seen.iter().all(|s| s[2] == s[3] && s[2] == s[4]), "{units}: Width, Height and the lock fit together");
        assert!(seen.iter().all(|s| !s[0] || s[2]), "{units}: X and Y only fit with the size");
        assert!(seen.iter().all(|s| !s[5] || s[0]), "{units}: the reference point leaves before X and Y");
        assert!(seen.iter().any(|s| s[2] && !s[0]), "{units}: some width keeps size without the position");
    }

    bar.app().run("document.setUnits", json!({"units": "Points"})).unwrap();
    bar.app().run("prefs.set", json!({"key": "constrainProportions", "value": false})).unwrap();
    bar.room(egui::vec2(1026.0 / 1.25, 300.0)).settle();
    let width = [Role::SPIN_BUTTON, Role::TEXT_INPUT]
        .into_iter()
        .flat_map(|role| bar.fixture.by_role(role))
        .find(|t| bar.tree().name_of(t.node) == Some(w))
        .expect("the Width input");
    bar.click(lock).settle();
    assert!(bar.app().session.prefs.constrain_proportions, "the lock enables proportional resizing");
    bar.fixture.click(&width).key(egui::Key::A, egui::Modifiers::COMMAND).type_text("60");
    bar.run_fired();
    assert_eq!(bar.fixture.target(width.node).unwrap().rect, width.rect, "typing a value keeps the editing field in place");
    bar.key(egui::Key::Enter).settle();
    let bounds = bar.app().selection_box().unwrap().rect;
    assert!((bounds.width() - 60.0).abs() < 0.01, "Width changed to 60 points");
    assert!((bounds.height() - 40.0).abs() < 0.01, "Height kept the original proportions");
    assert!(bar.shows("Transform"), "the popover link is still available");

    let from = caption(&bar, w).expect("the Width caption").rect.center();
    let by = egui::vec2(24.0, 0.0);
    bar.fixture.drag_hold_at(from, by);
    bar.run_fired();
    assert_eq!(bar.fixture.target(width.node).unwrap().rect, width.rect, "scrubbing keeps the Width field in place");
    bar.fixture.release_at(from + by);
    bar.run_fired();
    let scrubbed = bar.app().selection_box().unwrap().rect;
    assert!((scrubbed.width() - bounds.width()).abs() > 0.01, "dragging the Width caption resized the object");
}

/// At every width the Control bar shows a shape tool's number fields on its one line, each label beside its box, or
/// leaves them out: none wraps onto a second line that the bar cuts off.
#[test]
fn the_shape_fields_stay_on_the_control_bar_s_one_line() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let mut bar = control_shown(app);
    let mut wrapped = Vec::new();
    for (tool, caption) in
        [("polygon", "Random"), ("star", "Random"), ("spiral", "Inner Radius"), ("rectangle", "End"), ("ellipse", "End"), ("box3d", "Angle")]
    {
        bar.app().select_tool(tool);
        for width in (400..=2000).step_by(8) {
            bar.room(egui::vec2(width as f32, 300.0)).settle();
            let texts = bar.texts();
            let Some(line) = texts.first().map(|text| text.bounds.center().y) else { continue };
            // A second line would lie at least half a control below the first.
            let off = texts.iter().filter(|text| (text.bounds.center().y - line).abs() > 4.0);
            wrapped.extend(off.map(|text| format!("{tool} at {width}: {:?} at {:?}, the line at {line}", text.text, text.bounds)));
        }
        assert!(bar.find(caption).is_some(), "a wide bar shows {caption} with the {tool} tool: {:?}", bar.names());
    }
    assert!(wrapped.is_empty(), "{wrapped:#?}");
}

/// With one stroked path selected, the X, Y, W and H fields leave the Control bar after the path's width profile,
/// Recolor Artwork and Opacity: every width that shows one of those shows the fields too.
#[test]
fn a_selected_path_keeps_the_inline_fields_after_its_detail_and_opacity() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("path.create", json!({"d": "M10 10 L60 40"})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let mut bar = control_shown(app);
    let names = [BAR_FIELDS[0], "Profile", "Recolor Artwork", "Opacity:"];
    let seen = control_bar_widths(&mut bar, &names);
    assert!(seen.iter().any(|s| s.iter().all(|shown| *shown)), "a wide bar shows {names:?}");
    for s in &seen {
        assert!(s[0] || !s[1..].iter().any(|shown| *shown), "{:?} show only with the fields: {s:?}", &names[1..]);
    }
}

/// With no type selected, the Control bar shows the Character group, for new type, while a Type tool is the tool in
/// use and the group is on, and the Paragraph group stays off.
#[test]
fn the_control_bar_shows_the_character_group_for_new_type_with_a_type_tool() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let mut bar = control_shown(app);
    for (tool, on, shown) in [("selection", true, false), ("type", true, true), ("verticalAreaType", true, true), ("type", false, false)] {
        bar.app().select_tool(tool);
        bar.app().run("window.control.options", json!({"group": "character", "visible": on})).unwrap();
        bar.settle();
        assert_eq!(bar.find("Character:").is_some(), shown, "{tool}, group on: {on}");
        assert!(bar.find("Paragraph:").is_none(), "{tool}: no paragraph to set");
    }
}

/// With type selected, the Character and Paragraph groups leave the Control bar before Opacity and the Style group: at
/// every width that shows the Character group, Opacity, Recolor Artwork and the Style chip show too, the Paragraph
/// group leaves before the Character group, the Align buttons leave before the Paragraph group, and some width shows
/// Opacity without them.
#[test]
fn the_type_groups_leave_the_control_bar_before_opacity_and_style() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let text = app.run("text.create", json!({"x": 10, "y": 100, "text": "Hi"})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [text] })).unwrap();
    let mut bar = control_shown(app);
    let names = ["Character:", "Paragraph:", "Opacity:", "Recolor Artwork", "Style:", "Horizontal Align Left"];
    let seen = control_bar_widths(&mut bar, &names);
    assert!(seen.iter().any(|s| s.iter().all(|shown| *shown)), "a wide bar shows {names:?}");
    for s in &seen {
        assert!(!s[0] || s[2..5].iter().all(|shown| *shown), "the Character group shows only with {:?}: {s:?}", &names[2..5]);
        assert!(!s[1] || s[0], "the Paragraph group shows only with the Character group: {s:?}");
        assert!(!s[5] || s[1], "the Align buttons show only with the Paragraph group: {s:?}");
    }
    assert!(seen.iter().any(|s| s[2] && !s[0]), "some width shows Opacity without the Character group");
}

/// With type selected, the Paragraph group's Align left, Align center and Align right buttons leave the Control bar
/// before its Paragraph: link: some width shows the link without them, and no width shows them without the link.
#[test]
fn the_paragraph_link_stays_on_the_control_bar_after_its_align_buttons_leave() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let text = app.run("text.create", json!({"x": 10, "y": 100, "text": "Hi"})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [text] })).unwrap();
    let mut bar = control_shown(app);
    let names = ["Paragraph:", "Align left", "Align center", "Align right"];
    let seen = control_bar_widths(&mut bar, &names);
    assert!(seen.iter().any(|s| s.iter().all(|shown| *shown)), "a wide bar shows {names:?}");
    for s in &seen {
        assert!(s[1..].iter().all(|shown| *shown == s[1]), "the three Align buttons show or go together: {s:?}");
        assert!(!s[1] || s[0], "the Align buttons show only with the Paragraph: link: {s:?}");
    }
    assert!(seen.iter().any(|s| s[0] && !s[1]), "some width shows the Paragraph: link without the Align buttons");
}

/// With area type selected, its vertical alignment buttons leave the Control bar before Opacity and the Style group,
/// and after the Align buttons that follow them, with the Character and Paragraph groups shown and with both off.
#[test]
fn the_vertical_alignment_buttons_leave_the_control_bar_before_opacity_and_style() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "Hi", "area": {"width": 100, "height": 120}});
    let text = app.run("text.create", area).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [text] })).unwrap();
    let mut bar = control_shown(app);
    let names = ["Align Top", "Opacity:", "Recolor Artwork", "Style:", "Horizontal Align Left", "Paragraph:"];
    for type_groups in [true, false] {
        for group in ["character", "paragraph"] {
            bar.app().run("window.control.options", json!({ "group": group, "visible": type_groups })).unwrap();
        }
        let case = if type_groups { "with the type groups" } else { "without the type groups" };
        let seen = control_bar_widths(&mut bar, &names);
        assert!(seen.iter().any(|s| s[..5].iter().all(|shown| *shown)), "{case}: a wide bar shows {:?}", &names[..5]);
        for s in &seen {
            assert!(!s[0] || s[1..4].iter().all(|shown| *shown), "{case}: Align Top shows only with {:?}: {s:?}", &names[1..4]);
            assert!(!s[4] || s[0], "{case}: the Align buttons show only with Align Top: {s:?}");
            assert!(type_groups || !s[5], "{case}: the Paragraph group is off: {s:?}");
            assert!(!type_groups || !s[0] || s[5], "{case}: Align Top shows only with the Paragraph group: {s:?}");
        }
        assert!(seen.iter().any(|s| s[1] && !s[0]), "{case}: some width shows Opacity without Align Top");
    }
}

/// While the Character and Paragraph groups, or area type's vertical alignment buttons, show for selected type, the
/// inline fields leave the Control bar before them and before the Align buttons: every width that shows one of the
/// fields shows those controls, the reference point leaves before X and Y, and X and Y leave before Width, Height and
/// the lock. With those groups off, selected point type keeps the ordinary order, the Align buttons leaving first.
#[test]
fn the_inline_fields_leave_the_control_bar_before_the_type_groups() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let point = app.run("text.create", json!({"x": 10, "y": 180, "text": "Hi"})).unwrap()["id"].clone();
    let area = json!({"x": 10, "y": 10, "text": "Hi", "area": {"width": 100, "height": 120}});
    let area = app.run("text.create", area).unwrap()["id"].clone();
    let mut bar = control_shown(app);
    let [x, y, w, h] = BAR_FIELDS;
    let fields = ["Reference point", x, y, w, "Maintain aspect ratio", h];
    let align = "Horizontal Align Left";
    let cases: [(&str, &serde_json::Value, [bool; 2], &[&str]); 4] = [
        ("point type", &point, [true, true], &["Character:", "Paragraph:", "Align left", "Align right", align]),
        ("point type with only Character", &point, [true, false], &["Character:", align]),
        ("point type with only Paragraph", &point, [false, true], &["Paragraph:", "Align left", align]),
        ("area type with only vertical alignment", &area, [false, false], &["Align Top", "Align Bottom", align]),
    ];
    let set_type_groups = |bar: &mut Shown, [character, paragraph]: [bool; 2]| {
        for (group, visible) in [("character", character), ("paragraph", paragraph)] {
            bar.app().run("window.control.options", json!({ "group": group, "visible": visible })).unwrap();
        }
    };
    for (case, text, type_groups, kept) in cases {
        set_type_groups(&mut bar, type_groups);
        bar.app().run("select.set", json!({ "ids": [text] })).unwrap();
        let names: Vec<&str> = kept.iter().copied().chain(fields).collect();
        let k = kept.len();
        let seen = control_bar_widths(&mut bar, &names);
        assert!(seen.iter().any(|s| s.iter().all(|shown| *shown)), "{case}: a wide bar shows {names:?}");
        for s in &seen {
            let (kept_shown, field_shown) = (&s[..k], &s[k..]);
            assert!(!field_shown.contains(&true) || !kept_shown.contains(&false), "{case}: the fields show only with {kept:?}: {s:?}");
            assert!(!field_shown[0] || field_shown[1] && field_shown[2], "{case}: the reference point leaves before X and Y: {s:?}");
            assert!(!field_shown[1] || field_shown[3..].iter().all(|shown| *shown), "{case}: X and Y leave before the size: {s:?}");
        }
        assert!(seen.iter().any(|s| !s[..k].contains(&false) && !s[k..].contains(&true)), "{case}: some width shows {kept:?} without the fields");
        assert!(seen.iter().any(|s| s[k + 1] && !s[k]), "{case}: some width shows X and Y without the reference point");
        assert!(seen.iter().any(|s| s[k + 3] && !s[k + 1]), "{case}: some width shows the size without X and Y");
    }

    set_type_groups(&mut bar, [false, false]);
    bar.app().run("select.set", json!({ "ids": [point] })).unwrap();
    let seen = control_bar_widths(&mut bar, &[align, w, h]);
    assert!(seen.iter().any(|s| s[0]), "without the type groups: a wide bar shows the Align buttons");
    assert!(seen.iter().all(|s| !s[0] || s[1] && s[2]), "without the type groups: the Align buttons leave before Width and Height");
    assert!(seen.iter().any(|s| s[1] && !s[0]), "without the type groups: some width shows the size without the Align buttons");
}

/// The Control bar has the Keep Bounding Box Square to the Page button with the Selection and Free Transform tools. A
/// click turns the preference on, and a bar that runs short of room leaves the button out before every other member.
#[test]
fn the_square_box_button_leaves_a_narrow_control_bar_first() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    const BUTTON: &str = "Keep Bounding Box Square to the Page";
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(2400.0, 300.0));
    for (tool, shown) in [("directSelection", false), ("freeTransform", true), ("selection", true)] {
        bar.app().select_tool(tool);
        assert_eq!(bar.settle().find(BUTTON).is_some(), shown, "{tool}");
    }
    bar.click(BUTTON).settle();
    assert!(bar.app().session.prefs.bounding_box_stays_square);
    let others = ["Select Similar Objects", "Snapping", "Height"];
    let seen = control_bar_widths(&mut bar, &[BUTTON, others[0], others[1], others[2]]);
    assert!(seen.iter().any(|s| s[0]), "a wide bar shows it");
    assert!(seen.iter().any(|s| !s[0] && s[1..].iter().all(|shown| *shown)), "some width leaves out the button alone");
    assert!(seen.iter().all(|s| !s[0] || s[1..].iter().all(|shown| *shown)), "it never shows while another member is left out");
}

/// The names of the bar's X, Y, W and H fields, in their order.
const BAR_FIELDS: [&str; 4] = ["X position", "Y position", "Width", "Height"];

/// The caption of the bar's field named `field`: the link that names it, not the field.
fn caption(bar: &Shown, field: &str) -> Option<Target> {
    let tree = bar.tree();
    bar.fixture.by_role(Role::LINK).into_iter().find(|t| tree.name_of(t.node) == Some(field))
}

/// The Control bar's labels that open a panel: a click on the Linked File or Embedded label shows the Links panel
/// in its dock, expanded or collapsed to icons, and a rectangle's label opens nothing. A click on the X, Y, W or H
/// caption opens the Transform panel under it and a second click closes it, leaving the selection and its bounds as
/// they were and no field with the keyboard.
#[test]
fn label_links_open_their_panels() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let path = half_png("control-bar-image-label");
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    let linked = app.run("file.place", json!({"path": path, "link": true})).unwrap()["ids"].clone();
    let embedded = app.run("file.place", json!({"path": path, "link": false})).unwrap()["ids"].clone();
    let links = crate::panels::links::ID;
    // The default layout floats Links: dock it beside Layers so that both passes reach a docked panel.
    app.run("window.panel", json!({"panel": links})).unwrap();
    app.run("window.panel.dock", json!({"panel": links, "onto": "layers"})).unwrap();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(2400.0, 600.0));
    // Closes the Links panel, clicks `name` on the bar and answers whether the panel shows.
    let click = |bar: &mut Shown, name: &str| {
        // Closing a panel that is already closed is an error that changes nothing.
        bar.app().run("window.panel.close", json!({"panel": links})).ok();
        assert!(!crate::panel_docking::visible(&bar.app(), links), "{name}: the panel is closed first");
        bar.click(name);
        crate::panel_docking::visible(&bar.app(), links)
    };
    // Whether Links floats, and whether it opens in its collapsed column's flyout.
    let placed = |bar: &Shown| {
        let app = bar.app();
        let layout = crate::panel_docking::layout_of(&app.ui);
        (layout.floating.iter().any(|w| w.panels().any(|p| p == links)), layout.opens_in_flyout(&links.to_owned()))
    };
    for collapsed in [false, true] {
        bar.app().run("window.collapseDock", json!({ "collapsed": collapsed })).unwrap();
        bar.app().run("select.set", json!({ "ids": linked })).unwrap();
        assert!(click(&mut bar, "Linked File"), "collapsed {collapsed}, status: {}", bar.app().ui.status);
        assert_eq!(placed(&bar), (false, collapsed), "Links opened in its dock, collapsed {collapsed}");
        bar.app().run("select.set", json!({ "ids": embedded })).unwrap();
        assert!(click(&mut bar, "Embedded"), "collapsed {collapsed}, status: {}", bar.app().ui.status);
        assert_eq!(placed(&bar), (false, collapsed), "Links opened in its dock, collapsed {collapsed}");
        bar.app().run("select.set", json!({ "ids": [id] })).unwrap();
        let name = crate::panels::appearance::object_label(&bar.app()).to_owned();
        assert!(!click(&mut bar, &name), "collapsed {collapsed}: a rectangle's label opens nothing");
    }

    let state = |bar: &Shown| {
        let app = bar.app();
        let st = app.session.active().unwrap();
        let b = st.doc.bounds_of(&st.selection.objects, false).unwrap();
        (st.selection.objects.len(), [b.x0, b.y0, b.x1, b.y1])
    };
    // The Transform panel's Rotate field is not on the bar itself.
    let open = |bar: &Shown| bar.find("Rotate").is_some();
    let before = state(&bar);
    for name in BAR_FIELDS {
        bar.settle();
        assert!(!open(&bar), "{name}: the Transform panel is closed at first");
        let at = caption(&bar, name).unwrap_or_else(|| panic!("no {name} caption: {:?}", bar.names()));
        bar.click_on(&at).settle();
        assert!(open(&bar), "{name}: a click on the caption opens the Transform panel");
        assert!(bar.fixture.ime().is_none(), "{name}: no field took the keyboard");
        assert_eq!(state(&bar), before, "{name}: the selection and its bounds stay");
        bar.click_on(&at).settle();
        assert!(!open(&bar), "{name}: a second click closes it");
    }
}

/// With the Artboard tool in use, the Control bar shows the Align buttons after the artboard
/// controls while it has room, and the Distribute buttons for two or more selected artboards with
/// Align to Artboard and three or more with Align to Selection. A
/// click aligns the selected artboards as the Align panel's button does. The group is left out
/// while the panel menu has it off.
#[test]
fn the_control_bar_aligns_the_selected_artboards_with_the_artboard_tool() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("artboard.new", json!({"x": 150, "y": 40, "width": 60, "height": 80})).unwrap();
    app.select_tool("artboard");
    let mut bar = control_shown(app);
    bar.room(egui::vec2(2400.0, 300.0));
    let button = |bar: &mut Shown, name: &str| bar.settle().find(name);
    bar.app().session.set_tool_option("selected", &json!([1]));
    assert!(button(&mut bar, "Vertical Align Top").is_some(), "one artboard: the Align buttons");
    assert!(button(&mut bar, "Horizontal Distribute Left").is_none(), "one artboard: no Distribute buttons");
    bar.app().session.set_tool_option("selected", &json!([1, 0]));
    assert!(button(&mut bar, "Horizontal Distribute Left").is_none(), "two artboards, Align to Selection: no Distribute buttons");
    bar.app().ui.align_to = crate::panels::align::AlignTo::Artboard;
    assert!(button(&mut bar, "Horizontal Distribute Left").is_some(), "two artboards, Align to Artboard: the Distribute buttons");
    bar.app().ui.align_to = crate::panels::align::AlignTo::Selection;
    let top = button(&mut bar, "Vertical Align Top").expect("Vertical Align Top");
    bar.click_on(&top);
    {
        let app = bar.app();
        let tops: Vec<f64> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect.y0).collect();
        assert_eq!(tops, [0.0, 0.0], "{}", app.ui.status);
    }
    bar.app().run("window.control.options", json!({"group": "alignDistribute", "visible": false})).unwrap();
    assert!(button(&mut bar, "Vertical Align Top").is_none(), "the group is off");
}

/// Two or more selected objects show all six Distribute Objects buttons in the Control bar;
/// a single object keeps the bar as it was. A click distributes as the Align panel's button does.
#[test]
fn the_control_bar_shows_the_distribute_buttons_for_two_or_more_objects() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone()
    };
    let (a, b, c) = (rect(&mut app, 10.0), rect(&mut app, 100.0), rect(&mut app, 200.0));
    let mut bar = control_shown(app);
    const DISTRIBUTE: [&str; 6] = [
        "Vertical Distribute Top",
        "Vertical Distribute Center",
        "Vertical Distribute Bottom",
        "Horizontal Distribute Left",
        "Horizontal Distribute Center",
        "Horizontal Distribute Right",
    ];
    let buttons = |bar: &mut Shown| {
        bar.settle();
        DISTRIBUTE.map(|name| bar.find(name))
    };
    bar.app().run("select.set", json!({"ids": [a]})).unwrap();
    // test-lint: allow all-unguarded the closure looks up the six names of DISTRIBUTE
    assert!(buttons(&mut bar).iter().all(Option::is_none), "one object: no distribute buttons");
    bar.app().run("select.set", json!({"ids": [a, b, c]})).unwrap();
    let shown = buttons(&mut bar);
    assert!(shown.iter().all(Option::is_some), "three objects: {shown:?}");
    let left_edges = shown[3].expect("Horizontal Distribute Left");
    bar.click_on(&left_edges);
    let left = |app: &crate::VectorcraftApp, id: &serde_json::Value| {
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap().x0
    };
    let app = bar.app();
    assert_eq!((left(&app, &a), left(&app, &b), left(&app, &c)), (10.0, 105.0, 200.0), "{}", app.ui.status);
}

/// The Control bar's Align To menu follows its Align buttons. It shows the Align panel's Align To
/// choice (Artboard for one object, which the buttons align to the artboard) and screen readers
/// get it as the value of a combo box named "Align To:". Its menu checks that choice, has Align to
/// Key Object off while no key object can be made, and a pick chooses as the Align panel does:
/// Artboard and Selection are stored with the UI state and let go of the key object, and Key
/// Object makes the topmost selected object the key, keeping the stored choice. The Align
/// buttons then align to the choice.
#[test]
fn the_control_bar_align_to_menu_chooses_what_align_aligns_to() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 40, "width": 30, "height": 20})).unwrap()["id"].clone()
    };
    let (a, b) = (rect(&mut app, 50.0), rect(&mut app, 150.0));
    let mut bar = control_shown(app);
    // The Align To menu and the value it shows.
    let menu = |bar: &mut Shown| {
        let menu = bar.settle().find("Align To:").unwrap_or_else(|| panic!("the Control bar has the Align To menu"));
        assert_eq!(bar.tree().role_of(menu.node), Some(Role::COMBO_BOX));
        (menu, bar.tree().value_of(menu.node).map(str::to_owned))
    };
    // Opens the menu, checks its rows and picks `pick`, or closes it with Escape.
    let choose = |bar: &mut Shown, checked: &str, key_on: bool, pick: Option<&str>| {
        let (opener, _) = menu(bar);
        bar.click_on(&opener).settle();
        for name in ["Align to Selection", "Align to Key Object", "Align to Artboard"] {
            let row = bar.find(name).unwrap_or_else(|| panic!("the menu lists {name}"));
            assert_eq!(bar.checked(&row), name == checked, "{name} checked");
            assert_eq!(bar.tree().is_disabled_key(row.node), name == "Align to Key Object" && !key_on, "{name} off");
        }
        match pick {
            Some(pick) => {
                bar.click(pick);
            }
            None => {
                bar.key(egui::Key::Escape);
            }
        }
        assert!(bar.settle().find("Align to Artboard").is_none(), "the menu closes");
    };
    let key = |bar: &Shown| bar.app().session.active().unwrap().selection.key;
    let x0 = |app: &crate::VectorcraftApp, id: &serde_json::Value| {
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap().x0
    };

    // One object: the buttons align it to the artboard, and Align to Key Object is off.
    bar.app().run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!(menu(&mut bar).1.as_deref(), Some("Align to Artboard"), "one object shows Artboard");
    choose(&mut bar, "Align to Artboard", false, None);
    assert_eq!(key(&bar), None);

    // Two objects: the stored choice, Selection.
    bar.app().run("select.set", json!({"ids": [a, b]})).unwrap();
    assert_eq!(menu(&mut bar).1.as_deref(), Some("Align to Selection"));
    choose(&mut bar, "Align to Selection", true, Some("Align to Artboard"));
    assert_eq!(bar.app().ui.align_to, crate::panels::align::AlignTo::Artboard, "the choice the Align panel shows");
    assert_eq!(menu(&mut bar).1.as_deref(), Some("Align to Artboard"));
    bar.click("Horizontal Align Left");
    {
        let app = bar.app();
        assert_eq!((x0(&app, &a), x0(&app, &b)), (0.0, 0.0), "aligned to the artboard: {}", app.ui.status);
    }

    // Key Object makes the topmost the key and keeps the stored choice.
    choose(&mut bar, "Align to Artboard", true, Some("Align to Key Object"));
    assert_eq!(key(&bar), Some(vectorcraft_doc::NodeId(b.as_u64().unwrap())), "the topmost object is the key");
    assert_eq!(bar.app().ui.align_to, crate::panels::align::AlignTo::Artboard, "the stored choice stays");
    assert_eq!(menu(&mut bar).1.as_deref(), Some("Align to Key Object"));

    // Selection lets go of the key and is stored.
    choose(&mut bar, "Align to Key Object", true, Some("Align to Selection"));
    assert_eq!(key(&bar), None, "the key object is let go");
    assert_eq!(bar.app().ui.align_to, crate::panels::align::AlignTo::Selection);
    assert_eq!(menu(&mut bar).1.as_deref(), Some("Align to Selection"));
}

/// What the latest frame paints in the Control bar's Style field.
struct StyleFace {
    /// The field's rect.
    field: egui::Rect,
    /// The rects of the textured meshes inside the field, each with the texel at its middle when the texture is known.
    pictures: Vec<(egui::Rect, Option<egui::Color32>)>,
    /// The rects the field fills, each with its fill, in paint order.
    fills: Vec<(egui::Rect, egui::Color32)>,
}

/// The Style field of the settled bar. `textures` holds the textures the frames uploaded since the fixture began
/// recording; the uploads of these frames are applied to it.
fn style_face(bar: &mut Shown, textures: &mut std::collections::HashMap<egui::TextureId, egui::ColorImage>) -> StyleFace {
    let field = bar.settle().named("Graphic Styles").rect;
    let mut paint = bar.fixture.take_paint().expect("the fixture records what it paints");
    for (id, delta) in paint.textures_delta.set.iter().flat_map(|(id, deltas)| deltas.iter().map(move |delta| (id, delta))) {
        let egui::ImageData::Color(image) = &delta.image;
        match delta.pos {
            None => {
                textures.insert(*id, egui::ColorImage::clone(image.as_ref()));
            }
            Some([x0, y0]) => {
                let Some(page) = textures.get_mut(id) else { continue };
                for (i, texel) in image.pixels.iter().enumerate() {
                    let (x, y) = (x0 + i % image.size[0], y0 + i / image.size[0]);
                    if x < page.size[0] && y < page.size[1] {
                        page.pixels[y * page.size[0] + x] = *texel;
                    }
                }
            }
        }
    }
    // The uploads are applied to `textures`, not to a renderer.
    paint.textures_delta.clear();
    let shapes = crate::tests_labels::flat_painted_shapes(&paint.shapes);
    let mut face = StyleFace { field, pictures: Vec::new(), fills: Vec::new() };
    for shape in shapes {
        match shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
                let rect = egui::Rect::from_points(&mesh.vertices.iter().map(|v| v.pos).collect::<Vec<_>>());
                if !field.contains_rect(rect) {
                    continue;
                }
                let uv = egui::Rect::from_points(&mesh.vertices.iter().map(|v| v.uv).collect::<Vec<_>>()).center();
                let texel = textures.get(&mesh.texture_id).map(|image| {
                    let x = ((uv.x * image.size[0] as f32) as usize).min(image.size[0] - 1);
                    let y = ((uv.y * image.size[1] as f32) as usize).min(image.size[1] - 1);
                    image.pixels[y * image.size[0] + x]
                });
                face.pictures.push((rect, texel));
            }
            egui::Shape::Rect(r) if field.contains_rect(r.rect) && r.fill != egui::Color32::TRANSPARENT => face.fills.push((r.rect, r.fill)),
            _ => {}
        }
    }
    face
}

/// The Control bar's Style chip is a swatch of the style the selection is linked to: the chip shows that style's
/// thumbnail, and white once the selection is linked to no style. It paints no style's name, and it keeps its width
/// whether the selection is linked or not and when a style with a long name is added.
#[test]
fn the_control_bar_style_chip_is_a_swatch_of_the_linked_style() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
    let mut bar = control_shown(app);
    bar.fixture.record_paint();
    let mut textures = std::collections::HashMap::new();
    bar.room(egui::vec2(2400.0, 300.0));
    let unlinked = style_face(&mut bar, &mut textures).field.width();
    let long = "A graphic style whose name is longer than any field on the bar";
    bar.app().run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    bar.app().run("graphicStyle.new", json!({"name": long})).unwrap();
    bar.app().run("graphicStyle.apply", json!({"name": long})).unwrap();
    let linked = bar.app().session.selection_graphic_style().is_some_and(|(g, linked)| linked && g.name == long);
    assert!(linked, "the rectangle is linked to the new style");
    let face = style_face(&mut bar, &mut textures);
    let shown = face.field.width();
    assert!((shown - unlinked).abs() < 0.5, "the swatch keeps its width: {unlinked} unlinked, {shown} linked to {long:?}");
    assert!(!bar.texts().iter().any(|t| t.text.contains(long)), "the swatch paints no style name: {:?}", bar.texts());
    let largest = |face: &StyleFace| face.pictures.iter().copied().max_by(|a, b| a.0.area().total_cmp(&b.0.area()));
    let Some((thumb, Some(texel))) = largest(&face) else { panic!("the field shows the style's thumbnail: {:?}", face.pictures) };
    assert!(texel.r() > 180 && texel.g() < 70 && texel.b() < 70, "the thumbnail shows the style's red fill: {texel:?}");

    // Break Link to Graphic Style: the field turns white where the thumbnail was.
    bar.app().run("graphicStyle.breakLink", json!({})).unwrap();
    assert!(bar.app().session.selection_graphic_style().is_none_or(|(_, linked)| !linked), "the rectangle is linked to no style");
    let face = style_face(&mut bar, &mut textures);
    assert!((face.field.width() - unlinked).abs() < 0.5, "the swatch keeps its width once unlinked");
    let middle = thumb.center();
    assert!(!face.pictures.iter().any(|(r, _)| r.contains(middle)), "no thumbnail shows once unlinked: {:?}", face.pictures);
    let top = face.fills.iter().rev().find(|(r, _)| r.contains(middle)).map(|(_, fill)| *fill);
    assert_eq!(top, Some(egui::Color32::WHITE), "the unlinked swatch is white: {:?}", face.fills);
}

/// The Control bar shows the Global Edit Options dropdown while Start Global Edit can run. Its
/// options are the session's, which the Properties panel's dropdown also sets: Match Size from
/// the Control bar narrows the Results and the objects Start Global Edit takes. The dropdown is off
/// and closed while Global Edit is on, and absent when the selection cannot start it.
#[test]
fn the_control_bar_shows_the_global_edit_options() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64, size: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 20, "width": size, "height": size})).unwrap()["id"].clone()
    };
    let a = rect(&mut app, 20.0, 40.0);
    rect(&mut app, 100.0, 40.0);
    rect(&mut app, 200.0, 80.0);
    let mut bar = control_shown(app);
    // A bar wide enough for every member: at 1600 points the inline fields take the room the dropdown leaves first.
    bar.room(egui::vec2(2400.0, 300.0));
    // Whether the latest frame shows the options' Results line.
    let results = |bar: &Shown| bar.names().iter().chain(bar.texts().iter().map(|t| &t.text)).any(|t| t.starts_with("Result"));
    bar.app().run("select.set", json!({"ids": []})).unwrap();
    assert!(bar.settle().find("Global Edit Options").is_none(), "nothing selected: no dropdown");
    bar.app().run("select.set", json!({"ids": [a]})).unwrap();
    bar.click("Global Edit Options").settle();
    assert!(bar.shows("Results: 3"), "the options open with their Results: {:?}", bar.names());
    bar.click("Size").settle();
    assert!(bar.app().session.global_edit_options.size, "Match Size is the session's option, shared with Properties");
    assert!(bar.shows("Results: 2"), "Size narrows the Results: {:?}", bar.names());
    bar.app().run("select.globalEdit", json!({})).unwrap();
    let ge = bar.app().session.active().unwrap().global_edit.as_ref().map(|g| g.members.len());
    assert_eq!(ge, Some(2), "Start Global Edit takes the two rectangles of the same size");
    let button = bar.named("Global Edit Options");
    assert!(bar.tree().is_disabled_key(button.node), "the options are off while Global Edit is on");
    // The closed popover's body still runs through its exit fade, so the options are looked for once it ends.
    assert!(!results(bar.advance(1.0).settle()), "Global Edit starting closes the open options");
    bar.app().run("select.globalEdit", json!({})).unwrap();
    assert!(!results(bar.settle()), "the options stay closed once Global Edit stops");
}

/// The Control bar's Select Similar Objects button selects the objects like the first selected one
/// by the attribute kept for the session (All at first), and the Select Similar Options menu beside
/// it selects by the item chosen, which is kept and checked from then on. Both show with something
/// selected while the Object Options group is on.
#[test]
fn the_control_bar_selects_similar_objects() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64, color: &str| {
        let id = app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
        id
    };
    let a = rect(&mut app, 20.0, "#ff0000");
    let b = rect(&mut app, 100.0, "#ff0000");
    let c = rect(&mut app, 200.0, "#0000ff");
    let mut bar = control_shown(app);
    bar.room(egui::vec2(2400.0, 300.0));
    let selected = |bar: &Shown| {
        let mut ids: Vec<u64> = bar.app().session.active().unwrap().selection.objects.iter().map(|i| i.0).collect();
        ids.sort();
        ids
    };
    let select = |bar: &mut Shown, ids: serde_json::Value| {
        bar.app().run("select.set", json!({ "ids": ids })).unwrap();
        bar.settle();
    };
    select(&mut bar, json!([]));
    assert!(bar.find("Select Similar Objects").is_none() && bar.find("Select Similar Options").is_none(), "nothing selected");
    select(&mut bar, json!([a]));
    bar.click("Select Similar Objects");
    assert_eq!(selected(&bar), vec![a, b], "All: the red rectangles");
    // The menu selects by the item chosen and keeps it.
    select(&mut bar, json!([a]));
    bar.click("Select Similar Options").settle();
    for label in [
        "All",
        "Fill Color",
        "Fill & Stroke",
        "Stroke Color",
        "Stroke Weight",
        "Opacity",
        "Blending Mode",
        "Appearance",
        "Graphic Style",
        "Shape",
        "Symbol Instance",
    ] {
        assert!(bar.find(label).is_some(), "{label} in the menu: {:?}", bar.names());
    }
    let all = bar.find("All").unwrap_or_else(|| panic!("All"));
    assert!(bar.checked(&all), "All is checked at first");
    bar.click("Stroke Color");
    assert_eq!(bar.app().session.select_similar, "strokeColor");
    assert_eq!(selected(&bar), vec![a, b, c], "Stroke Color: all three share the default stroke");
    select(&mut bar, json!([c]));
    bar.click("Select Similar Objects");
    assert_eq!(selected(&bar), vec![a, b, c], "the button keeps Stroke Color");
    bar.click("Select Similar Options").settle();
    let stroke = bar.find("Stroke Color").unwrap_or_else(|| panic!("Stroke Color"));
    assert!(bar.checked(&stroke), "the kept item is checked");
    bar.key(egui::Key::Escape);
    // The panel menu's Object Options group turns them off.
    bar.app().run("window.control.options", json!({"group": "objectOptions"})).unwrap();
    assert!(bar.settle().find("Select Similar Objects").is_none(), "Object Options off");
    bar.app().run("window.control.options", json!({"group": "objectOptions"})).unwrap();
    assert!(bar.settle().find("Select Similar Objects").is_some(), "Object Options on again");
}

/// Clicking Stroke:, Opacity: or Style: on the Control bar opens its panel in a popover anchored to that link rather
/// than at the window's left edge or in the dock flyout; Stroke: in the Control bar stays independent of Properties'
/// Stroke row.
#[test]
fn control_bar_panel_links_open_anchored_popovers() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let mut bar = Shown::new(app, egui::vec2(2400.0, 700.0), |app, ui| {
        super::control_bar(app, ui);
        crate::panels::properties::show(app, ui);
    });
    bar.room(egui::vec2(2400.0, 700.0)).settle();

    let assert_anchored = |bar: &Shown, link: &Target, content: &Target, label: &str| {
        assert!(link.rect.left() > 80.0, "{label}: link {:?} sits past the left edge", link.rect);
        assert!(content.rect.top() >= link.rect.bottom() - 2.0, "{label}: popover {:?} opens below {:?}", content.rect, link.rect);
        assert!(
            (content.rect.center().x - link.rect.center().x).abs() < 220.0 && content.rect.left() > 40.0,
            "{label}: popover {:?} anchors horizontally near {:?}, not on the left side",
            content.rect,
            link.rect
        );
        assert!(bar.app().ui.open_panel.is_none(), "{label}: opens as a popover rather than a dock flyout");
    };

    // Stroke: opens its popover under the Control bar's link and leaves Properties' Stroke row closed.
    let stroke_link = caption(&bar, "Stroke:").expect("Stroke: link");
    assert!(bar.find("Dashed line").is_none(), "Stroke popover starts closed");
    bar.click_on(&stroke_link).settle();
    let dashed: Vec<_> = bar.fixture.by_role(Role::CHECK_BOX).into_iter().filter(|t| bar.tree().name_of(t.node) == Some("Dashed line")).collect();
    assert_eq!(dashed.len(), 1, "Control bar and Properties keep separate Stroke popovers: {dashed:?}, names: {:?}", bar.names());
    assert_anchored(&bar, &stroke_link, &dashed[0], "Stroke:");
    bar.click_on(&stroke_link).settle();
    assert!(bar.find("Dashed line").is_none(), "a second click closes the Stroke popover");

    // Opacity: opens Transparency in an anchored popover.
    let opacity_link = caption(&bar, "Opacity:").expect("Opacity: link");
    assert!(bar.find("Isolate Blending").is_none(), "Transparency popover starts closed");
    bar.click_on(&opacity_link).settle();
    let isolate = bar.find("Isolate Blending").unwrap_or_else(|| panic!("Transparency popover opens: {:?}", bar.names()));
    assert_anchored(&bar, &opacity_link, &isolate, "Opacity:");
    bar.click_on(&opacity_link).settle();
    assert!(bar.find("Isolate Blending").is_none(), "a second click closes Transparency");

    // Style: opens Graphic Styles in an anchored popover.
    let style_link = caption(&bar, "Style:").expect("Style: link");
    assert!(bar.find("Break Link to Graphic Style").is_none(), "Graphic Styles popover starts closed");
    bar.click_on(&style_link).settle();
    assert!(bar.find("Break Link to Graphic Style").is_some(), "Graphic Styles popover opens: {:?}", bar.names());
    // The footer's buttons sit at the popover's ends, so the popover itself is checked against the link.
    let tree = bar.tree();
    let popover = bar.fixture.by_role(Role::DIALOG).into_iter().find(|t| tree.name_of(t.node) == Some("Graphic Styles"));
    let popover = popover.unwrap_or_else(|| panic!("the Graphic Styles popover is a dialog: {:?}", bar.names()));
    assert_anchored(&bar, &style_link, &popover, "Style:");
    bar.click_on(&style_link).settle();
    assert!(bar.find("Break Link to Graphic Style").is_none(), "a second click closes Graphic Styles");
}

/// The Transparency panel the Control bar's Opacity: link opens lays out across the popover's body: its two dividers
/// visibly cover both ends of the Blend Mode and Opacity row, and the Opacity field shows whole, with nothing cut off.
#[test]
fn the_control_bar_transparency_popover_lays_its_panel_out_across_the_body() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(2400.0, 700.0)).settle();
    let opacity_link = caption(&bar, "Opacity:").expect("Opacity: link");
    bar.click_on(&opacity_link).settle();
    let shapes = bar.fixture.frame_clipped_shapes();
    let control =
        |name, role| bar.fixture.by_role(role).into_iter().find(|t| bar.tree().name_of(t.node) == Some(name)).expect("the panel control has bounds");
    let blend = control("Blend Mode", Role::COMBO_BOX).rect;
    let field = control("Opacity", Role::SPIN_BUTTON);
    let isolate = bar.find("Isolate Blending").expect("the panel shows Isolate Blending").rect;
    let seen = bar.fixture.visible(&field).expect("the Opacity field is visible").rect.intersect(bar.fixture.ctx().content_rect());
    let field = field.rect;
    assert!(seen.contains_rect(field), "the Opacity field {field:?} shows whole, not cut at {seen:?}");

    let dividers: Vec<egui::Rect> = shapes
        .into_iter()
        .map(|(clip, shape)| shape.visual_bounding_rect().intersect(clip).intersect(bar.fixture.ctx().content_rect()))
        .filter(|r| r.height() > 0.0 && r.height() <= 2.0 && r.width() >= 8.0)
        .filter(|r| r.top() >= blend.bottom() && r.bottom() <= isolate.top())
        .filter(|r| r.left() >= blend.left() - 40.0 && r.left() <= field.right())
        .collect();
    assert_eq!(dividers.len(), 2, "two visible dividers between the Blend Mode row and Isolate Blending: {dividers:?}");
    for divider in dividers {
        assert!(
            divider.left() <= blend.left() + 1.0 && divider.right() >= field.right() - 1.0,
            "the visible divider {divider:?} covers the Blend Mode and Opacity row from {} to {}",
            blend.left(),
            field.right()
        );
    }
}

/// The Control bar's Fill and Stroke chips open a swatches popover as tall as its swatches and footer: in a window
/// with room to spare it ends above the window's bottom, and a taller window does not make it taller.
#[test]
fn control_bar_swatch_popovers_fit_their_swatches() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let mut bar = control_shown(app);
    let popover =
        |bar: &Shown, chip: &str| bar.fixture.by_role(Role::DIALOG).into_iter().find(|t| bar.tree().name_of(t.node) == Some(chip)).map(|t| t.rect);
    for chip in ["Fill", "Stroke"] {
        let mut heights = Vec::new();
        for tall in [900.0, 1800.0] {
            bar.room(egui::vec2(1600.0, tall)).settle();
            bar.click(chip).settle();
            let rect = popover(&bar, chip).unwrap_or_else(|| panic!("{chip}: the swatches popover opens: {:?}", bar.names()));
            assert!(rect.bottom() < tall - 1.0, "{chip}: the popover {rect:?} ends above the bottom of a window {tall} tall");
            heights.push(rect.height());
            bar.key(egui::Key::Escape).advance(1.0).settle();
            assert!(popover(&bar, chip).is_none(), "{chip}: Escape closes the popover");
        }
        assert!((heights[0] - heights[1]).abs() < 1.0, "{chip}: a taller window leaves the popover's height alone: {heights:?}");
    }
}

/// The Control bar over a document with one selected rectangle, in a window with room for every member.
fn style_bar() -> Shown {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(2400.0, 900.0)).settle();
    bar
}

/// The Style chip after the "Style:" link: the button named Graphic Styles, not its popover or the panel and the style
/// browser inside it, which carry the same name.
fn style_chip(bar: &Shown) -> Target {
    let tree = bar.tree();
    tree.keys()
        .into_iter()
        .filter(|key| tree.name_of(*key) == Some("Graphic Styles") && tree.role_of(*key) == Some(Role::BUTTON))
        .find_map(|key| bar.fixture.target(key))
        .expect("the Style chip is shown")
}

/// The open popovers of the Style link and chip.
fn style_popovers(bar: &Shown) -> Vec<egui::Rect> {
    let tree = bar.tree();
    bar.fixture.by_role(Role::DIALOG).into_iter().filter(|t| tree.name_of(t.node) == Some("Graphic Styles")).map(|t| t.rect).collect()
}

/// The Style link and the Style chip open the same popover, the Graphic Styles panel with its footer, under the chip.
/// A second click on either closes it, and a press and click on the other one leaves it open where it is.
#[test]
fn the_style_link_and_chip_open_one_popover() {
    let mut bar = style_bar();
    let (link, chip) = (caption(&bar, "Style:").expect("the Style: link"), style_chip(&bar));
    let mut opened = Vec::new();
    for (name, first, other) in [("link", &link, &chip), ("chip", &chip, &link)] {
        assert!(style_popovers(&bar).is_empty(), "{name}: the popover starts closed");
        bar.click_on(first).settle();
        let shown = style_popovers(&bar);
        assert_eq!(shown.len(), 1, "{name}: one popover opens: {:?}", bar.names());
        for control in ["Break Link to Graphic Style", "New Graphic Style (Alt-click to name it)"] {
            let button = bar.find(control).unwrap_or_else(|| panic!("{name}: the panel's footer shows {control}: {:?}", bar.names()));
            assert!(shown[0].contains_rect(button.rect), "{name}: {control} {:?} sits inside the popover {shown:?}", button.rect);
        }
        assert!(shown[0].top() >= chip.rect.bottom() - 2.0, "{name}: the popover {shown:?} opens below the chip {:?}", chip.rect);
        assert!((shown[0].left() - chip.rect.left()).abs() < 1.0, "{name}: the popover {shown:?} starts where the chip {:?} does", chip.rect);
        opened.push(shown.clone());

        bar.fixture.press(other);
        assert_eq!(style_popovers(&bar), shown, "{name}: a press on the other control leaves the popover as it is");
        bar.fixture.release(other);
        bar.advance(1.0).settle();
        assert_eq!(style_popovers(&bar), shown, "{name}: a click on the other control leaves the popover open in place");
        bar.click_on(other).advance(1.0).settle();
        assert!(style_popovers(&bar).is_empty(), "{name}: a second click on that control closes it");

        bar.click_on(first).settle();
        bar.click_on(first).advance(1.0).settle();
        assert!(style_popovers(&bar).is_empty(), "{name}: a second click on the control that opened it closes it");
    }
    assert_eq!(opened[0], opened[1], "the link and the chip open the popover at one place and size");
}

/// A click outside the popover and Escape close it, and Enter on the focused chip opens it again.
#[test]
fn the_style_popover_closes_outside_and_opens_by_key() {
    let mut bar = style_bar();
    let chip = style_chip(&bar);
    bar.click_on(&chip).settle();
    bar.click_at(egui::pos2(1200.0, 850.0)).advance(1.0).settle();
    assert!(style_popovers(&bar).is_empty(), "a press outside closes the popover");
    // It is closed for both controls: one click on either opens it.
    bar.click_on(&chip).settle();
    assert_eq!(style_popovers(&bar).len(), 1, "a click after a close outside opens it");
    bar.key(egui::Key::Escape).advance(1.0).settle();
    assert!(style_popovers(&bar).is_empty(), "Escape closes the popover");
    bar.key(egui::Key::Enter).settle();
    assert_eq!(style_popovers(&bar).len(), 1, "Enter on the chip, which has the focus again, opens it");
}

/// Escape gives the keyboard focus back to the control whose click opened the popover. A popover that is open when the
/// selection goes away, and the Style controls with it, stays closed once art is selected again.
#[test]
fn the_style_popover_gives_focus_back_and_closes_with_its_controls() {
    let mut bar = style_bar();
    let link = caption(&bar, "Style:").expect("the Style: link");
    bar.click_on(&link).settle();
    assert_eq!(style_popovers(&bar).len(), 1, "the link opens the popover");
    bar.key(egui::Key::Escape).advance(1.0).settle();
    assert!(style_popovers(&bar).is_empty(), "Escape closes the popover");
    let link = caption(&bar, "Style:").expect("the Style: link");
    assert_eq!(bar.tree().focused_key(), link.node, "Escape gives the focus back to the link that opened the popover");

    bar.click_on(&link).settle();
    assert_eq!(style_popovers(&bar).len(), 1, "the link opens the popover again");
    let selected = bar.app().session.active().unwrap().selection.objects.clone();
    bar.app().run("select.set", json!({ "ids": [] })).unwrap();
    bar.settle();
    assert!(caption(&bar, "Style:").is_none() && style_popovers(&bar).is_empty(), "with nothing selected the Style controls go");
    bar.app().run("select.set", json!({ "ids": selected })).unwrap();
    bar.settle();
    assert!(caption(&bar, "Style:").is_some(), "selecting the art again shows the Style controls");
    assert!(style_popovers(&bar).is_empty(), "the popover stays closed until a click opens it");
}

/// A bar too narrow for the Style controls leaves them out and closes their popover, which stays closed once the bar
/// has room for them again.
#[test]
fn the_style_popover_closes_when_a_narrow_bar_leaves_its_controls_out() {
    let mut bar = style_bar();
    let hidden = control_bar_widths(&mut bar, &["Style:"]).iter().position(|shown| !shown[0]).expect("some width leaves the Style: link out");
    let (wide, narrow) = (egui::vec2(2400.0, 900.0), egui::vec2(2400.0 - 10.0 * hidden as f32, 900.0));
    bar.room(wide).settle();
    let link = caption(&bar, "Style:").expect("the Style: link");
    bar.click_on(&link).settle();
    assert_eq!(style_popovers(&bar).len(), 1, "the link opens the popover");
    bar.room(narrow).settle();
    bar.advance(1.0).settle();
    assert!(caption(&bar, "Style:").is_none() && style_popovers(&bar).is_empty(), "the narrow bar leaves the Style controls out");
    bar.room(wide).settle();
    assert!(caption(&bar, "Style:").is_some(), "the wide bar shows the Style controls");
    assert!(style_popovers(&bar).is_empty(), "the popover stays closed until a click opens it");
}

#[test]
fn both_style_controls_announce_the_same_open_state() {
    let mut bar = style_bar();
    let link = caption(&bar, "Style:").expect("the Style: link");
    let assert_state = |bar: &Shown, open| {
        let tree = bar.tree();
        for target in [caption(bar, "Style:").expect("the Style: link"), style_chip(bar)] {
            assert_eq!(tree.has_popup_of(target.node), Some(craft::ui::contract::PopupKind::Dialog));
            assert_eq!(tree.expanded_of(target.node), Some(open));
        }
    };
    assert_state(&bar, false);
    bar.click_on(&link).settle();
    assert_state(&bar, true);
    bar.key(egui::Key::Escape).advance(1.0).settle();
    assert_state(&bar, false);
}

/// AccessKit Collapse on either Style control closes the popover, whichever control opened it.
#[test]
fn collapse_on_either_style_control_closes_the_popover() {
    use craft::ui::testing::focus::AccessActionKind;
    let mut bar = style_bar();
    for (opens, collapses) in [("link", "chip"), ("chip", "link"), ("link", "link"), ("chip", "chip")] {
        let control = |bar: &Shown, name: &str| if name == "link" { caption(bar, "Style:").expect("the Style: link") } else { style_chip(bar) };
        let opener = control(&bar, opens);
        bar.click_on(&opener).settle();
        assert_eq!(style_popovers(&bar).len(), 1, "a click on the {opens} opens the popover");
        let target = control(&bar, collapses);
        assert!(
            bar.tree().declares_key(target.node, craft::ui::testing::access::Declared::Collapse),
            "the {collapses} offers Collapse while the popover is open"
        );
        bar.fixture.access(AccessActionKind::Collapse, &target);
        bar.advance(1.0).settle();
        assert!(style_popovers(&bar).is_empty(), "Collapse on the {collapses} closes the popover the {opens} opened");
    }
}

/// The Graphic Styles popover is as tall as its styles and footer: a taller window leaves its height alone. A style
/// clicked in it applies to the selection at once, in one undo step, and the popover stays open.
#[test]
fn the_style_popover_fits_its_styles_and_applies_one_at_once() {
    let mut bar = style_bar();
    let (link, chip) = (caption(&bar, "Style:").expect("the Style: link"), style_chip(&bar));
    let mut heights = Vec::new();
    for tall in [900.0, 1800.0] {
        bar.room(egui::vec2(2400.0, tall)).settle();
        bar.click_on(&link).settle();
        heights.push(style_popovers(&bar)[0].height());
        bar.click_on(&link).advance(1.0).settle();
    }
    assert!((heights[0] - heights[1]).abs() < 1.0, "a taller window leaves the popover's height alone: {heights:?}");

    bar.click_on(&chip).settle();
    let (name, before) = {
        let app = bar.app();
        let st = app.session.active().unwrap();
        let style = st.doc.graphic_styles.iter().find(|g| g.name != vectorcraft_doc::DEFAULT_GRAPHIC_STYLE).expect("a new document has styles");
        (style.name.clone(), st.history.undo.len())
    };
    bar.click(&name).settle();
    {
        let app = bar.app();
        let linked = app.session.selection_graphic_style().map(|(g, linked)| (g.name.clone(), linked));
        assert_eq!(linked, Some((name, true)), "the clicked style is applied");
        assert_eq!(app.session.active().unwrap().history.undo.len(), before + 1, "in one undo step");
    }
    assert_eq!(style_popovers(&bar).len(), 1, "the popover stays open");
}

/// The Stroke popover that the Control bar's Stroke: link and the Properties panel's Stroke link open is as wide as a
/// dock column holds the Stroke panel: its controls, the arrowhead row that fills the width included, span no more
/// than a dock column, sit inside the popover, and a wider window leaves the popover's width alone (#11320).
#[test]
fn stroke_link_popovers_are_a_dock_column_wide() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let column = Rc::new(std::cell::Cell::new(0.0_f32));
    let seen = Rc::clone(&column);
    let mut bar = Shown::new(app, egui::vec2(1600.0, 1200.0), move |app, ui| {
        seen.set(craft::ui::runtime::env::Env::of(ui).tokens.tokens().size.dock.column);
        super::control_bar(app, ui);
        crate::panels::properties::show(app, ui);
    });
    // Controls only the Stroke panel shows: its first column, the arrowhead row that fills the width, and the end of the
    // Profile row. The Control bar has a Profile drop-down of its own, so the Profile select is left out.
    let names = ["Inside", "Dashed line", "Start arrowhead", "End arrowhead", "Swap start and end arrowheads", "Flip Across"];
    let roles = [Role::CHECK_BOX, Role::COMBO_BOX, Role::BUTTON, Role::RADIO_BUTTON];
    for opener in ["Stroke:", "Stroke"] {
        let mut widths = Vec::new();
        for wide in [1600.0, 3200.0] {
            bar.room(egui::vec2(wide, 1200.0)).settle();
            let link = caption(&bar, opener).unwrap_or_else(|| panic!("{opener}: the link is shown: {:?}", bar.names()));
            bar.click_on(&link).settle();
            let tree = bar.tree();
            let dialog = bar
                .fixture
                .by_role(Role::DIALOG)
                .into_iter()
                .find(|t| tree.name_of(t.node) == Some("Stroke"))
                .unwrap_or_else(|| panic!("{opener}: the Stroke popover opens: {:?}", bar.names()))
                .rect;
            let inside: Vec<egui::Rect> = roles
                .iter()
                .flat_map(|role| bar.fixture.by_role(*role))
                .filter(|t| tree.name_of(t.node).is_some_and(|n| names.contains(&n)))
                .map(|t| t.rect)
                .collect();
            assert_eq!(inside.len(), names.len(), "{opener}: the popover shows each named control once: {inside:?}");
            for r in &inside {
                assert!(dialog.contains_rect(*r), "{opener}: the control {r:?} sits inside the popover {dialog:?}");
            }
            let left = inside.iter().map(|r| r.left()).fold(f32::INFINITY, f32::min);
            let right = inside.iter().map(|r| r.right()).fold(f32::NEG_INFINITY, f32::max);
            assert!(
                right - left <= column.get(),
                "{opener}: in a window {wide} wide the controls span {left}..{right}, more than a dock column ({})",
                column.get()
            );
            widths.push(dialog.width());
            bar.click_on(&link).settle();
            assert!(bar.find("Dashed line").is_none(), "{opener}: a second click closes the popover");
        }
        assert!((widths[0] - widths[1]).abs() < 1.0, "{opener}: a wider window leaves the popover's width alone: {widths:?}");
    }
}

/// The popover a Fill or Stroke chip opens, found by the chip's name.
fn paint_chip_popover(bar: &Shown, chip: &str) -> Option<Target> {
    bar.fixture.by_role(Role::DIALOG).into_iter().find(|t| bar.tree().name_of(t.node) == Some(chip))
}

/// Shows the Fill and Stroke chips that `draw` lays out, with one rectangle selected, and checks that a second click
/// on a chip closes the popover the first click opened, that a Shift-click switches the open popover to the color
/// mixer and a second Shift-click closes it (#11338), and, where the chips sit `beside` each other so that the open
/// popover leaves the other chip uncovered, that a click on the other chip moves the popover there.
fn check_paint_chips_toggle(draw: impl FnMut(&mut crate::VectorcraftApp, &mut egui::Ui) + 'static, place: &str, beside: bool) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let mut bar = Shown::new(app, egui::vec2(1600.0, 900.0), draw);
    bar.settle();
    for (chip, other) in [("Fill", "Stroke"), ("Stroke", "Fill")] {
        assert!(paint_chip_popover(&bar, chip).is_none(), "{place} {chip}: starts closed");
        bar.click(chip).settle();
        assert!(paint_chip_popover(&bar, chip).is_some(), "{place} {chip}: a click opens the popover: {:?}", bar.names());
        bar.click(chip).advance(1.0).settle();
        assert!(paint_chip_popover(&bar, chip).is_none(), "{place} {chip}: a second click closes the popover");
        if !beside {
            continue;
        }
        bar.click(chip).settle();
        assert!(paint_chip_popover(&bar, chip).is_some(), "{place} {chip}: a third click opens it again");
        bar.click(other).advance(1.0).settle();
        assert!(
            paint_chip_popover(&bar, other).is_some() && paint_chip_popover(&bar, chip).is_none(),
            "{place} {chip}: a click on {other} moves the popover there"
        );
        bar.click(other).advance(1.0).settle();
        assert!(paint_chip_popover(&bar, other).is_none(), "{place} {other}: a second click closes the moved popover");
    }
    // The swatches have a footer with Show Swatch Kinds; the mixer has none.
    let swatches = |bar: &Shown| bar.find("Show Swatch Kinds").is_some();
    bar.click("Fill").settle();
    assert!(swatches(&bar), "{place}: a plain click opens the swatches");
    bar.fixture.hold(egui::Modifiers::SHIFT);
    bar.click("Fill").settle();
    assert!(paint_chip_popover(&bar, "Fill").is_some() && !swatches(&bar), "{place}: a Shift-click switches the open popover to the mixer");
    bar.click("Fill").advance(1.0).settle();
    bar.fixture.hold(egui::Modifiers::NONE);
    assert!(paint_chip_popover(&bar, "Fill").is_none(), "{place}: a second Shift-click closes the mixer");
}

/// A second click on the Control bar's Fill or Stroke chip closes the popover the first click opened.
#[test]
fn control_bar_paint_chips_close_their_popover_on_a_second_click() {
    check_paint_chips_toggle(super::control_bar, "Control bar", true);
}

/// A second click on the Properties panel's Fill or Stroke chip closes the popover the first click opened. The chips
/// sit in rows one above the other, so the Fill popover covers the Stroke chip.
#[test]
fn properties_paint_chips_close_their_popover_on_a_second_click() {
    check_paint_chips_toggle(crate::panels::properties::show, "Properties", false);
}

/// With one rectangle selected, the closed width profile drop-down paints the profile picture and omits its name.
/// The tooltip names the profile. At 1600 points the Control bar shows the X, Y, W and H fields. At 1720 points it
/// shows them with the width profile, Recolor Artwork and Global Edit Options. At 1000 points every node the bar
/// keeps lies inside it.
#[test]
fn the_control_bar_keeps_its_fields_beside_a_picture_only_width_profile() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let mut bar = control_shown(app);
    let [x, y, w, h] = BAR_FIELDS;
    bar.room(egui::vec2(1600.0, 300.0)).settle();
    for field in [x, y, w, h] {
        assert!(bar.find(field).is_some(), "1600: {field} shows: {:?}", bar.names());
    }
    bar.room(egui::vec2(1720.0, 300.0)).settle();
    for name in [x, y, w, h, "Profile", "Recolor Artwork", "Global Edit Options"] {
        assert!(bar.find(name).is_some(), "1720: {name} shows: {:?}", bar.names());
    }
    let profile = bar.find("Profile").unwrap();
    let named = bar.texts().into_iter().filter(|t| t.text.starts_with("Uni") && profile.rect.intersects(t.bounds)).count();
    assert_eq!(named, 0, "the closed picker paints no name");
    bar.frame(vec![egui::Event::PointerMoved(profile.rect.center())]);
    bar.advance(2.0).frame(Vec::new()).frame(Vec::new());
    let tip = "Variable Width Profile: Uniform";
    assert!(bar.texts().iter().any(|t| t.text == tip), "the tooltip reads {tip}: {:?}", bar.texts());
    bar.frame(vec![egui::Event::PointerGone]).frame(Vec::new());
    bar.room(egui::vec2(1000.0, 300.0)).settle();
    for key in bar.tree().keys() {
        if let Some(t) = bar.fixture.target(key) {
            let name = bar.tree().name_of(key);
            assert!(t.rect.left() >= 0.0 && t.rect.right() <= 1000.0, "1000: {name:?} at {:?} lies inside the bar", t.rect);
        }
    }
}

/// The closed width profile picker paints the full silhouette of the selected stroke profile inside its clip bounds.
/// The Uniform silhouette's center thickness is within 10% of the thickness at each end.
/// The custom silhouette is less than half as thick at the center as it is at either end.
#[test]
fn the_control_bar_s_closed_width_profile_paints_the_selected_profile() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let mut bar = control_shown(app);
    bar.room(egui::vec2(1700.0, 300.0)).settle();
    let extents = |bar: &mut Shown, state: &str| {
        let rect = bar.find("Profile").expect("the closed Profile picker is visible").rect;
        let mut meshes = Vec::new();
        let mut bounds = egui::Rect::NOTHING;
        for (clip, shape) in bar.fixture.frame_clipped_shapes() {
            let egui::Shape::Mesh(mesh) = shape else { continue };
            if mesh.texture_id != egui::TextureId::default() || mesh.indices.is_empty() {
                continue;
            }
            let mesh_bounds = mesh.calc_bounds();
            if !rect.contains_rect(mesh_bounds) {
                continue;
            }
            assert!(clip.contains_rect(mesh_bounds), "the closed Profile picker clips the silhouette for {state}");
            bounds = bounds.union(mesh_bounds);
            meshes.push(mesh);
        }
        assert!(!meshes.is_empty(), "the closed Profile picker paints a silhouette for {state}");
        [bounds.left(), bounds.center().x, bounds.right()].map(|x| {
            let mut top = f32::INFINITY;
            let mut bottom = f32::NEG_INFINITY;
            for mesh in &meshes {
                for &triangle in mesh.indices.as_chunks::<3>().0 {
                    let [a, b, c] = triangle.map(|index| mesh.vertices[index as usize].pos);
                    for (start, end) in [(a, b), (b, c), (c, a)] {
                        if x < start.x.min(end.x) || x > start.x.max(end.x) {
                            continue;
                        }
                        if start.x == end.x {
                            top = top.min(start.y).min(end.y);
                            bottom = bottom.max(start.y).max(end.y);
                        } else {
                            let t = (x - start.x) / (end.x - start.x);
                            let y = start.y + t * (end.y - start.y);
                            top = top.min(y);
                            bottom = bottom.max(y);
                        }
                    }
                }
            }
            assert!(bottom > top, "the silhouette for {state} has no thickness at x={x}");
            bottom - top
        })
    };
    let [left, middle, right] = extents(&mut bar, "Uniform");
    for (side, end) in [("left", left), ("right", right)] {
        assert!((middle - end).abs() <= 0.1 * end, "the Uniform center thickness {middle} is outside 10% of the {side} end {end}");
    }
    bar.app().run("stroke.widthProfile.set", json!({"ids": [id], "points": [[0, 1, 1], [0.5, 0.2, 0.2], [1, 1, 1]]})).unwrap();
    bar.settle();
    let [left, middle, right] = extents(&mut bar, "the custom profile");
    for (side, end) in [("left", left), ("right", right)] {
        assert!(middle < 0.5 * end, "the custom center thickness {middle} is at least half the {side} end thickness {end}");
    }
}

/// User Interface › Regular-Width Tab Titles: with a condensed tab-title face in the interface fonts, the document tabs
/// are narrower with the preference off (the default) than on, and turning it off again narrows them back. Large Tabs
/// follow the preference too and are as wide as standard-size ones. Without the condensed face, the preference has no
/// visible effect. Source Sans 3 Semibold stands in for the condensed face.
#[test]
fn regular_width_tab_titles_widens_the_document_tabs() {
    use craft::ui::fonts::{EmbeddedFace, Family, I18nScripts, SEMIBOLD, UiFonts};
    const TAB: EmbeddedFace = EmbeddedFace {
        family: "Source Sans 3",
        style: "Semibold",
        scripts: &["Latn"],
        bytes: include_bytes!("../../../../assets/fonts/SourceSans3-Semibold.ttf"),
        index: 0,
        role: Some("tab"),
    };
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100, "name": "Poster draft one"})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100, "name": "Second sheet"})).unwrap();
    let mut bar = Shown::new(app, egui::vec2(1600.0, 200.0), tabs_with_views);
    let fonts = |faces: &[EmbeddedFace]| {
        let semibold = Family::named(SEMIBOLD).weight(600);
        UiFonts::new(&I18nScripts).craft_faces(&vectorcraft_text::INTERFACE_FACES).craft_faces(faces).family(semibold)
    };
    fonts(&[TAB]).install(bar.fixture.ctx());
    let read = |bar: &mut Shown| -> Vec<f32> {
        bar.settle();
        bar.fixture.by_role(Role::TAB).iter().map(|tab| tab.rect.width()).collect()
    };
    let widths = |bar: &mut Shown, key: &str, on: bool| {
        bar.app().run("prefs.set", json!({"key": key, "value": on})).unwrap();
        read(bar)
    };
    let default = read(&mut bar);
    let condensed = widths(&mut bar, "regularWidthTabTitles", false);
    let regular = widths(&mut bar, "regularWidthTabTitles", true);
    let back = widths(&mut bar, "regularWidthTabTitles", false);
    assert_eq!(condensed.len(), 2, "both document tabs are shown: {condensed:?}");
    assert_eq!(default.len(), condensed.len(), "the same number of tabs are shown by default: {default:?}");
    for at in 0..2 {
        assert!((default[at] - condensed[at]).abs() < 0.01, "tab {at} has its condensed width by default: {default:?} vs {condensed:?}");
        assert!(condensed[at] < regular[at], "tab {at} widens for a regular-width title: {condensed:?} vs {regular:?}");
        assert!((back[at] - condensed[at]).abs() < 0.01, "turning the preference off narrows tab {at} back: {back:?} vs {condensed:?}");
    }
    let large = widths(&mut bar, "largeTabs", true);
    let large_regular = widths(&mut bar, "regularWidthTabTitles", true);
    assert_eq!(large.len(), 2, "both large tabs are shown: {large:?}");
    for at in 0..2 {
        assert!((large[at] - condensed[at]).abs() < 0.01, "large tab {at} is as wide as a standard-size one: {large:?} vs {condensed:?}");
        assert!((large_regular[at] - regular[at]).abs() < 0.01, "large tab {at} widens as a standard-size one: {large_regular:?} vs {regular:?}");
    }

    fonts(&[]).install(bar.fixture.ctx());
    let without_face = widths(&mut bar, "largeTabs", false);
    let fallback = widths(&mut bar, "regularWidthTabTitles", false);
    assert_eq!(fallback, without_face, "both settings use the label face when the condensed face is absent");
    assert_eq!(fallback, regular, "the fallback widths match the regular-width titles");
}

/// User Interface › Compact Tabs shrinks standard document tabs while leaving Large Tabs at their own height.
#[test]
fn compact_tabs_shrinks_standard_document_tabs_but_not_large_tabs() {
    use craft::ui::contract::Role;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100, "name": "Poster draft one"})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100, "name": "Second sheet"})).unwrap();
    let mut bar = Shown::new(app, egui::vec2(1600.0, 200.0), tabs_with_views);
    let heights = |bar: &mut Shown, key: &str, on: bool| -> Vec<f32> {
        bar.app().run("prefs.set", json!({"key": key, "value": on})).unwrap();
        bar.settle();
        bar.fixture.by_role(Role::TAB).iter().map(|tab| tab.rect.height()).collect()
    };
    let standard = heights(&mut bar, "compactTabs", false);
    let compact = heights(&mut bar, "compactTabs", true);
    assert_eq!(standard.len(), 2, "both document tabs are shown: {standard:?}");
    assert_eq!(compact.len(), 2, "both compact tabs are shown: {compact:?}");
    for at in 0..2 {
        assert!(compact[at] < standard[at], "tab {at} shrinks when compactTabs is on: {compact:?} vs {standard:?}");
    }
    let large_compact = heights(&mut bar, "largeTabs", true);
    let large_standard = heights(&mut bar, "compactTabs", false);
    assert_eq!(large_compact.len(), 2, "both large tabs are shown: {large_compact:?}");
    for at in 0..2 {
        assert!((large_compact[at] - large_standard[at]).abs() < 0.01, "large tab {at} keeps its height: {large_compact:?} vs {large_standard:?}");
    }
}
