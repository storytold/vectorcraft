use std::cell::{RefCell, RefMut};
use std::rc::Rc;

use craft::ui::testing::Fixture;
use craft::ui::testing::focus::{AccessActionKind, primary_button};
use egui::{Key, Modifiers};
use vectorcraft_engine::Session;
use vectorcraft_plugins::steady::{SteadyPlugins, steady_plugins};
use vectorcraft_text::test_fonts::{SteadyFonts, steady_fonts};

use super::*;

/// The app's canvas in a window, with the Escapes the canvas leaves and the end of each frame run as the window runs them.
struct Window {
    app: Rc<RefCell<VectorcraftApp>>,
    fx: Fixture,
    /// Keeps other tests from changing the fonts or picture cache key between frames.
    _steady: (SteadyFonts, SteadyPlugins),
}

impl Window {
    /// The window on `app`, comparing the selected text in `fonts` once the copies show.
    fn comparing(app: VectorcraftApp, fonts: Value) -> Self {
        let mut window = Self::open(app, fonts);
        window.settle();
        window
    }

    /// Opens a comparison before its first frame.
    fn open(mut app: VectorcraftApp, fonts: Value) -> Self {
        let steady = (steady_fonts(FontDb::global()), steady_plugins());
        app.run("type.compareFonts", json!({"fonts": fonts})).unwrap();
        let app = Rc::new(RefCell::new(app));
        let shown = Rc::clone(&app);
        let mut fx = Fixture::new(move |ui| {
            let mut app = shown.borrow_mut();
            crate::canvas::show(&mut app, ui);
            crate::shortcuts::escape(&mut app, ui.ctx());
            pump(&mut app, ui.ctx());
        });
        fx.room(vec2(1000.0, 700.0));
        crate::testing::install(fx.ctx());
        app.borrow_mut().adopt_context(fx.ctx());
        Self { app, fx, _steady: steady }
    }

    fn app(&self) -> RefMut<'_, VectorcraftApp> {
        self.app.borrow_mut()
    }

    /// Runs frames until the copies show. Each font takes a frame of its own after the first, and one
    /// `Fixture::settle` stops after a few frames.
    fn settle(&mut self) {
        crate::testing::fixture_input(&mut self.app.borrow_mut(), &mut self.fx);
        for _ in 0..4 {
            self.fx.settle();
        }
        crate::testing::fixture_input(&mut self.app.borrow_mut(), &mut self.fx);
    }

    /// The card that keeps `font`.
    fn card(&self, font: &str) -> Option<Rect> {
        self.fx.by_label(font).map(|card| card.rect)
    }

    fn click(&mut self, name: &str) {
        let target = self.fx.by_label(name).unwrap_or_else(|| panic!("no {name:?}"));
        self.fx.click(&target);
        self.settle();
    }

    fn key(&mut self, key: Key) {
        self.fx.key(key, Modifiers::NONE);
        self.settle();
    }

    fn comparing_now(&self) -> bool {
        active(&self.app())
    }
}

/// A document with selected point type in Source Sans 3 at 24 pt, and its id.
fn app(text: &str) -> (VectorcraftApp, NodeId) {
    app_on_board(text, 600, 400, 24)
}

fn app_on_board(text: &str, width: u32, height: u32, size: u32) -> (VectorcraftApp, NodeId) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": width, "height": height})).unwrap();
    let text = json!({"x": 20, "y": 60, "text": text, "font": "Source Sans 3", "size": size});
    let id = app.run("text.create", text).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    (app, NodeId(id))
}

fn two() -> Value {
    json!([{"font": "Inter"}, {"font": "JetBrains Mono"}])
}

const SIX_NAMES: [&str; 6] = ["Inter", "JetBrains Mono", "Source Serif 4", "Inter Medium", "Source Sans 3 Bold", "Source Sans 3"];

fn six() -> Value {
    json!([
        {"font": "Inter"},
        {"font": "JetBrains Mono"},
        {"font": "Source Serif 4"},
        {"font": "Inter", "style": "Medium"},
        {"font": "Source Sans 3", "style": "Bold"},
        {"font": "Source Sans 3"},
    ])
}

fn document(app: &VectorcraftApp) -> (Arc<Document>, usize) {
    let st = app.session.active().unwrap();
    (st.doc.clone(), st.history.undo.len())
}

/// The font and size of the first character of text `id`.
fn style(app: &VectorcraftApp, id: NodeId) -> (String, f64) {
    match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (t.first_style().font_family, t.first_style().size),
        _ => panic!("not text"),
    }
}

/// The copies show with the document and its undo history as they were, so nothing of them can be saved
/// or exported; a click on one gives the text its font in one undo step and removes them all.
#[test]
fn a_click_keeps_one_font_in_one_undo_step() {
    let (app, id) = app("Compare");
    let (doc, undo) = document(&app);
    let mut window = Window::comparing(app, two());
    assert!(window.card("Inter").is_some() && window.card("JetBrains Mono").is_some());
    let (now, steps) = document(&window.app());
    assert!(Arc::ptr_eq(&doc, &now), "the document holds nothing of the comparison");
    assert_eq!(steps, undo);

    window.click("JetBrains Mono");
    assert!(!window.comparing_now());
    assert_eq!((window.card("Inter"), window.card("JetBrains Mono")), (None, None));
    assert_eq!(style(&window.app(), id), ("JetBrains Mono".to_owned(), 24.0));
    assert_eq!(document(&window.app()).1, undo + 1);
    assert_eq!(window.app().recent_fonts().first().map(String::as_str), Some("JetBrains Mono"));
    window.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(style(&window.app(), id).0, "Source Sans 3");
}

/// Six fonts show at once, clear of the text and of each other.
#[test]
fn six_fonts_show_beside_the_text() {
    let (app, id) = app("Compare");
    let window = Window::comparing(app, six());
    let mut taken = vec![{
        let app = window.app();
        let bounds = app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        let view = app.canvas_view().unwrap();
        Rect::from_points(&view.quad(bounds))
    }];
    for name in SIX_NAMES {
        let card = window.card(name).unwrap_or_else(|| panic!("{name} shows"));
        assert!(taken.iter().all(|other| !other.shrink(1.0).intersects(card.shrink(1.0))), "{name} at {card:?} over one of {taken:?}");
        taken.push(card);
    }
}

#[test]
fn six_fonts_fit_below_text_on_a_narrow_artboard() {
    let (mut app, id) = app_on_board("Type", 120, 120, 48);
    let view = app.view_mut().unwrap();
    view.zoom = 5.0;
    view.center = craft_geom::Point::new(60.0, 60.0);
    view.fitted = true;
    let mut window = Window::comparing(app, six());
    for _ in 0..MAX_FITS {
        window.settle();
    }
    let app = window.app();
    let view = app.canvas_view().unwrap();
    let doc = &app.session.active().unwrap().doc;
    let bounds = vectorcraft_render::painted_bounds(doc, doc.node(id).unwrap()).unwrap();
    let bottom = Rect::from_points(&view.quad(bounds)).bottom();
    let mut above = bottom;
    for name in SIX_NAMES {
        let card = window.card(name).unwrap_or_else(|| panic!("{name} shows"));
        assert!(card.top() > above, "{name} at {card:?} should follow the previous item");
        assert!(view.rect.contains_rect(card), "{name} at {card:?} outside {:?}", view.rect);
        above = card.bottom();
    }
}

/// Escape and Cancel each end the comparison and leave the text as it was.
#[test]
fn escape_and_cancel_leave_the_text_as_it_was() {
    let end: [fn(&mut Window); 2] = [|w| w.key(Key::Escape), |w| w.click("Cancel")];
    for end in end {
        let (app, _) = app("Compare");
        let (doc, undo) = document(&app);
        let mut window = Window::comparing(app, two());
        assert!(window.comparing_now());
        end(&mut window);
        assert!(!window.comparing_now());
        assert_eq!(window.card("Inter"), None);
        assert_eq!(window.app().ui.status, "Compare Fonts canceled");
        let (now, steps) = document(&window.app());
        assert!(Arc::ptr_eq(&doc, &now));
        assert_eq!(steps, undo);
        assert!(!window.app().session.active().unwrap().selection.is_empty(), "the text stays selected");
    }
}

/// The first copy has the keyboard: Enter keeps its font, and Space, which pans the canvas, does not.
#[test]
fn enter_keeps_the_focused_font() {
    let (app, id) = app("Compare");
    let mut window = Window::comparing(app, two());
    window.key(Key::Space);
    assert!(window.comparing_now());
    window.key(Key::Enter);
    assert!(!window.comparing_now());
    assert_eq!(style(&window.app(), id).0, "Inter");
}

/// Keeping a composite font with one part missing and one part's style missing shows two warnings in the status bar.
#[test]
fn a_kept_fonts_warnings_stay_apart_in_the_status_bar() {
    const FONT: &str = "CF Compare Warnings";
    let (mut app, id) = app("A1");
    let parts = json!({
        "kanji": {"font": "Source Sans 3"},
        "roman": {"font": "No Such Part Font"},
        "numerals": {"font": "Source Sans 3", "style": "Black Wide"},
    });
    app.run("type.compositeFonts.set", json!({"fonts": [{"name": FONT, "parts": parts}]})).unwrap();
    let mut window = Window::comparing(app, json!([{"font": FONT}, {"font": "Inter"}]));
    window.key(Key::Enter);
    assert_eq!(style(&window.app(), id).0, FONT);
    let shown = window.app().status_parts();
    assert!(matches!(&shown[..], [family, style] if family.contains("No Such Part Font") && style.contains("Black Wide")), "{shown:?}");
}

#[test]
fn zoom_and_input_changes_restore_focus_to_the_second_card() {
    let (app, id) = app("Compare");
    let mut window = Window::comparing(app, two());
    let card = window.fx.by_label("JetBrains Mono").unwrap();
    window.fx.access(AccessActionKind::Focus, &card);
    assert_eq!(window.fx.tree().focused_key(), card.node);
    let store = pictures(window.fx.ctx());
    store.hold(true);
    window.app().view_mut().unwrap().zoom *= 1.25;
    window.settle();
    assert!(window.fx.tree().is_disabled_key(card.node));
    store.hold(false);
    window.settle();
    assert_eq!(window.fx.tree().focused_key(), card.node);
    let protect = window.app().session.prefs.missing_glyph_protection;
    window.app().session.prefs.missing_glyph_protection = !protect;
    window.settle();
    assert_eq!(window.fx.tree().focused_key(), card.node);
    window.key(Key::Enter);
    assert_eq!(style(&window.app(), id).0, "JetBrains Mono");
}

/// A press on the canvas in the frame that starts drawing the pictures again keeps the focus off the card.
#[test]
fn a_press_as_the_zoom_changes_drops_the_card_focus() {
    let (app, _) = app("Compare");
    let mut window = Window::comparing(app, two());
    let card = window.fx.by_label("JetBrains Mono").unwrap();
    window.fx.access(AccessActionKind::Focus, &card);
    assert_eq!(window.fx.tree().focused_key(), card.node);
    let store = pictures(window.fx.ctx());
    store.hold(true);
    window.app().view_mut().unwrap().zoom *= 1.25;
    let blank = card.rect.center_bottom() + vec2(0.0, 80.0);
    window.fx.frame(vec![primary_button(blank, true)]);
    window.fx.frame(vec![primary_button(blank, false)]);
    window.settle();
    assert!(window.comparing_now());
    assert!(window.fx.tree().is_disabled_key(card.node));
    store.hold(false);
    window.settle();
    assert!(!window.fx.tree().is_disabled_key(card.node));
    assert_ne!(window.fx.tree().focused_key(), card.node);
}

#[test]
fn zoom_leaves_focus_on_cancel() {
    let (app, _) = app("Compare");
    let mut window = Window::comparing(app, two());
    let cancel = window.fx.by_label("Cancel").unwrap();
    window.fx.access(AccessActionKind::Focus, &cancel);
    assert_eq!(window.fx.tree().focused_key(), cancel.node);
    window.app().view_mut().unwrap().zoom *= 1.25;
    window.settle();
    assert_eq!(window.fx.tree().focused_key(), cancel.node);
}

#[test]
fn initial_pictures_leave_focus_on_cancel() {
    let (app, _) = app("Compare");
    let mut window = Window::open(app, two());
    let store = pictures(window.fx.ctx());
    store.hold(true);
    window.settle();
    let cancel = window.fx.by_label("Cancel").unwrap();
    assert_ne!(window.fx.tree().focused_key(), cancel.node);
    window.fx.access(AccessActionKind::Focus, &cancel);
    assert_eq!(window.fx.tree().focused_key(), cancel.node);
    store.hold(false);
    window.settle();
    let card = window.fx.by_label("Inter").unwrap();
    assert!(!window.fx.tree().is_disabled_key(card.node));
    assert_eq!(window.fx.tree().focused_key(), cancel.node);
}

/// A card without its picture keeps nothing, by click or key, until the picture shows.
#[test]
fn a_font_is_kept_only_once_it_shows() {
    let (app, id) = app("Compare");
    let (doc, undo) = document(&app);
    let selection = app.session.active().unwrap().selection.clone();
    let mut window = Window::open(app, two());
    let ctx = window.fx.ctx().clone();
    pictures(&ctx).hold(true);
    window.settle();
    let card = window.fx.by_label("JetBrains Mono").unwrap();
    assert!(window.fx.tree().is_disabled_key(card.node));
    assert_eq!(window.fx.tree().description_of(card.node), Some("The text is being drawn in this font"));
    window.key(Key::Enter);
    window.click("JetBrains Mono");
    assert!(window.comparing_now());
    let (now, steps) = document(&window.app());
    assert!(Arc::ptr_eq(&doc, &now));
    assert_eq!(steps, undo);
    assert_eq!(window.app().session.active().unwrap().selection, selection);
    pictures(&ctx).hold(false);
    window.settle();
    let card = window.fx.by_label("JetBrains Mono").unwrap();
    assert!(!window.fx.tree().is_disabled_key(card.node));
    assert_eq!(window.fx.tree().description_of(card.node), Some("Keep this font"));
    assert_eq!(window.fx.tree().focused_key(), window.fx.by_label("Inter").unwrap().node);
    window.click("JetBrains Mono");
    assert_eq!(style(&window.app(), id).0, "JetBrains Mono");
}

#[test]
fn opening_and_each_failed_render_are_announced_once() {
    let (app, _) = app("Compare");
    let mut window = Window::open(app, two());
    {
        let mut app = window.app();
        let comparison = app.canvas.font_comparison.as_mut().unwrap();
        comparison.fail_pictures = true;
        // Keep the view fixed so only the layout input change starts another render.
        comparison.fits_left = 0;
    }
    crate::testing::fixture_input(&mut window.app.borrow_mut(), &mut window.fx);
    let layout = "Compare Fonts. Setting the text in the selected fonts.";
    let failed = "The text could not be drawn in these fonts";
    for pass in 0..2 {
        let mut said = Vec::new();
        for _ in 0..8 {
            window.fx.frame(Vec::new());
            said.extend(craft::ui::runtime::frame::take_output(window.fx.ctx()).announcements);
        }
        assert_eq!(
            said.iter().map(String::as_str).filter(|text| [layout, failed].contains(text)).collect::<Vec<_>>(),
            [layout, failed],
            "each layout and its failure are announced once (render {})",
            pass + 1
        );
        assert!(window.fx.texts().iter().any(|text| text.text == failed));
        assert!(window.comparing_now());
        let mut app = window.app();
        app.session.prefs.missing_glyph_protection = !app.session.prefs.missing_glyph_protection;
    }
}

#[test]
fn an_empty_continuation_card_explains_why_it_is_blank() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "Hi", "font": "Source Sans 3", "area": {"width": 120, "height": 40}});
    let first = app.run("text.create", area).unwrap()["id"].clone();
    let continuation = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 200, "height": 200})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [first, continuation]})).unwrap();
    app.run("text.thread.create", json!({})).unwrap();
    app.run("select.set", json!({"ids": [continuation]})).unwrap();

    let mut window = Window::comparing(app, two());
    let note = "This frame shows no text in this font";
    assert!(window.fx.texts().iter().any(|text| text.text == note));
    for font in ["Inter", "JetBrains Mono"] {
        let card = window.fx.by_label(font).unwrap();
        assert!(window.fx.tree().description_of(card.node).is_some_and(|description| description.contains(note)));
        assert!(!window.fx.tree().is_disabled_key(card.node));
    }
    window.click("JetBrains Mono");
    assert!(!window.comparing_now());
    assert_eq!(style(&window.app(), NodeId(first.as_u64().unwrap())).0, "JetBrains Mono");
}

/// Invalidating the text or changing its editing context ends the comparison.
#[test]
fn the_comparison_ends_with_its_text_or_its_document() {
    type Edit = fn(&mut VectorcraftApp, NodeId);
    let edits: [(&str, Edit); 7] = [
        ("a locked artboard", |app, _| {
            app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
        }),
        ("an edit to the text", |app, id| {
            app.run("text.setStyle", json!({"ids": [id.0], "size": 30})).unwrap();
        }),
        ("a locked layer", |app, id| {
            let layer = document(app).0.ancestry(id).unwrap()[0];
            app.run("layer.setProps", json!({"id": layer.0, "locked": true})).unwrap();
        }),
        ("a hidden layer", |app, id| {
            let layer = document(app).0.ancestry(id).unwrap()[0];
            app.run("layer.setProps", json!({"id": layer.0, "visible": false})).unwrap();
        }),
        ("an isolated shape", |app, _| {
            let shape = app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
            app.run("object.isolate", json!({"id": shape["id"]})).unwrap();
        }),
        ("another document", |app, _| {
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        }),
        ("a closed document", |app, _| {
            app.session.execute("file.close", &json!({})).unwrap();
        }),
    ];
    for (what, edit) in edits {
        let (mut app, id) = app("Compare");
        app.run("type.compareFonts", json!({"fonts": two()})).unwrap();
        app.run("shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap();
        pump(&mut app, &egui::Context::default());
        assert!(active(&app), "a new shape is not the text");
        edit(&mut app, id);
        pump(&mut app, &egui::Context::default());
        assert!(!active(&app), "{what}");
        assert!(app.ui.status.starts_with("Compare Fonts ended"), "{what}: {}", app.ui.status);
    }
}

#[test]
fn deselecting_new_text_on_a_locked_artboard_ends_the_comparison() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
    app.run("text.create", json!({"x": 20, "y": 60, "text": "Compare", "font": "Source Sans 3", "size": 24})).unwrap();

    let mut window = Window::comparing(app, two());
    assert!(window.comparing_now());
    let (doc, _) = document(&window.app());
    window.app().run("select.none", json!({})).unwrap();
    assert!(Arc::ptr_eq(&doc, &document(&window.app()).0));
    window.settle();
    assert!(!window.comparing_now());
}

#[test]
fn presentation_mode_refuses_to_start_and_ends_a_comparison() {
    let (mut app, _) = app("Compare");
    let params = json!({"fonts": two()});
    app.run("type.compareFonts", params.clone()).unwrap();
    app.run("view.presentation", json!({})).unwrap();

    let serial = app.canvas.font_comparison.as_ref().unwrap().serial;
    let error = app.run("type.compareFonts", params.clone()).unwrap_err();
    assert_eq!(error, "Compare Fonts is unavailable in Presentation Mode");
    assert_eq!(app.canvas.font_comparison.as_ref().unwrap().serial, serial);

    pump(&mut app, &egui::Context::default());
    assert!(!active(&app));
    assert_eq!(app.ui.status, "Compare Fonts ended because Presentation Mode started");
    assert!(app.run("type.compareFonts", params).is_err());
    assert!(!active(&app));
}

#[test]
fn home_screen_refuses_to_start_and_ends_a_comparison() {
    let (mut app, _) = app("Compare");
    app.run("type.compareFonts", json!({"fonts": two()})).unwrap();
    app.run("app.home", json!({})).unwrap();
    let error = app.run("type.compareFonts", json!({"fonts": two()})).unwrap_err();
    assert_eq!(error, "Open the document canvas to compare fonts");

    let ctx = crate::testing::ui_context();
    crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
    assert!(crate::menus::home_covers_document(&app));
    assert!(!active(&app));
    assert_eq!(app.ui.status, "Compare Fonts ended because the Home screen opened");
}

/// Fonts the command can't compare start nothing, and leave a comparison already on as it is.
#[test]
fn refused_fonts_leave_the_comparison_on() {
    let (mut app, _) = app("Compare");
    for params in [json!([]), json!("Inter")] {
        let error = app.run("type.compareFonts", params).unwrap_err();
        assert!(error.contains("`fonts` must be a list"), "{error}");
    }
    let seven: Vec<Value> = (0..7).map(|_| json!({"font": "Inter"})).collect();
    for fonts in [json!([{"font": "Inter"}]), json!(seven), json!([{"font": "Inter"}, {"font": "No Such Font 21433"}])] {
        assert!(app.run("type.compareFonts", json!({"fonts": fonts})).is_err(), "{fonts}");
        assert!(!active(&app));
    }
    app.run("type.compareFonts", json!({"fonts": two()})).unwrap();
    assert!(app.run("type.compareFonts", json!({"fonts": [{"font": "Inter"}]})).is_err());
    assert!(active(&app));
}

/// Fonts to compare while the Type tool edits the text end the edit first, so the copies hold what was
/// typed.
#[test]
fn an_active_type_edit_ends_first() {
    let (mut app, id) = app("Compare");
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    let view = app.view_info();
    assert!(app.session.tool_ime_target(view).is_some(), "the text is being edited");
    app.run("type.compareFonts", json!({"id": id.0, "fonts": two()})).unwrap();
    assert!(app.session.tool_ime_target(view).is_none());
    pump(&mut app, &egui::Context::default());
    assert!(active(&app));
}

/// A copy whose font lacks characters of the text stays, and its card names them.
#[test]
fn a_card_names_the_characters_its_font_lacks() {
    const SHORT: &str = "Compare Fonts Card 21433";
    let outline = craft_geom::Shape::to_path(&DocRect::new(50.0, 0.0, 450.0, 700.0), 0.1);
    let info = vectorcraft_text::FileFontInfo { family: SHORT.into(), style: "Regular".into(), ..Default::default() };
    let glyphs = [vectorcraft_text::FileGlyph { ch: 'a', outline, advance: 500.0 }];
    FontDb::global().add_font(vectorcraft_text::build_file_font(&info, &glyphs).unwrap());
    let (app, _) = app("abca");
    let window = Window::comparing(app, json!([{"font": "Inter"}, {"font": SHORT}]));
    let card = window.fx.by_label(SHORT).unwrap();
    let description = window.fx.tree().description_of(card.node).unwrap();
    assert!(description.contains("Keep this font") && description.contains("Not in this font: b c"));
    let notes: Vec<_> = window.fx.texts().iter().filter(|t| t.text.starts_with("Not in this font")).map(|t| t.text.clone()).collect();
    assert_eq!(notes, ["Not in this font: b c"]);
}

#[test]
fn paper_contrasts_with_the_fill_above_the_characters() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, TextObject};

    let text = TextObject::point(craft_geom::Point::ZERO, "a", CharStyle::default());
    let mut node = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
    node.appearance.set_fill(Paint::solid(Color::WHITE));
    assert_eq!(paper(&node), Color32::BLACK);
    node.appearance.set_contents_at(1);
    assert_eq!(paper(&node), Color32::WHITE);
}

/// The note lists the first missing characters and marks that there are more.
#[test]
fn the_note_stops_after_the_first_missing_characters() {
    let listed: Vec<char> = ('a'..='z').collect();
    assert_eq!(missing_note(&[]), None);
    assert_eq!(missing_note(&listed[..8]).as_deref(), Some("Not in this font: a b c d e f g h"));
    assert_eq!(missing_note(&listed).as_deref(), Some("Not in this font: a b c d e f g h …"));
}

/// The cards go right of the text in as many columns as the artboard has room for, under it when it has
/// room for none there, in one column on a narrow artboard, and in one row without an artboard.
#[test]
fn cards_follow_the_room_on_the_artboard() {
    let cells = [vec2(100.0, 40.0), vec2(80.0, 50.0), vec2(90.0, 30.0)];
    let gap = 10.0;
    let text = Rect::from_min_size(pos2(20.0, 20.0), vec2(120.0, 40.0));
    let board = |width: f32| Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.0)));

    let row = place(text, None, &cells, gap);
    assert_eq!(row.len(), cells.len());
    assert!(row.iter().all(|c| c.left() > text.right() && c.top() == text.top()));
    assert!(row[1].left() > row[0].right() && row[2].left() > row[1].right());

    let wrapped = place(text, board(360.0), &cells, gap);
    assert_eq!(wrapped[1].top(), text.top());
    assert_eq!(wrapped[2].left(), wrapped[0].left());
    assert!(wrapped[2].top() > wrapped[1].bottom());
    assert!(wrapped.iter().all(|c| c.left() > text.right() && c.right() <= 360.0));

    let below = place(text, board(235.0), &cells, gap);
    assert!(below.iter().all(|c| c.top() > text.bottom() && c.right() <= 235.0));
    assert_eq!(below[0].left(), text.left());
    assert_eq!(below[1].top(), below[0].top());

    let column = place(text, board(130.0), &cells, gap);
    assert_eq!(column.len(), cells.len());
    assert!(column.iter().all(|c| c.left() == text.left()));
    assert!(column[1].top() > column[0].bottom() && column[2].top() > column[1].bottom());
}

/// The copies' pictures that lack a CMYK image, for want of memory for its inks, are made again while the comparison shows
/// them, and stay once they have the image.
#[test]
fn pictures_without_an_image_are_made_again() {
    use crate::canvas::INKS_RETRY_SECS;
    use vectorcraft_doc::cmyk::with_image_room;

    let (mut app, _) = app("O");
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    let id = doc.alloc_id();
    let photo = crate::testing::cmyk_photo(doc, id, [0, 183, 37, 71]);
    doc.patterns.push(vectorcraft_doc::PatternDef::new("Photo", vec![Arc::new(photo)]));
    app.run("paint.setFill", json!({"pattern": "Photo"})).unwrap();
    // The canvas draws on this thread, whose memory the test holds.
    app.canvas.worker_started = true;
    // The pictures made `waits` waits after the last ones. The canvas's are larger.
    let made = |window: &mut Window, waits: f64| {
        window.fx.advance(waits * (INKS_RETRY_SECS + 0.1));
        window.settle();
        let mut paint = window.fx.take_paint().expect("the window records what it paints");
        let uploads = paint.textures_delta.set.values().flatten().filter(|delta| delta.is_whole());
        let pictures: Vec<Arc<egui::ColorImage>> = uploads
            .filter_map(|delta| {
                let egui::ImageData::Color(image) = &delta.image;
                let [width, height] = image.size;
                (width < 200 && height < 200).then(|| image.clone())
            })
            .collect();
        paint.textures_delta.clear();
        pictures
    };
    let (mut window, without) = with_image_room(1, || {
        let mut window = Window::open(app, two());
        window.fx.record_paint();
        let first = made(&mut window, 0.0);
        assert!(!first.is_empty(), "the copies are drawn");
        assert!(made(&mut window, 0.0).is_empty(), "and their pictures kept");
        let again = made(&mut window, 1.0);
        assert!(!again.is_empty(), "they are made again");
        assert!(again.iter().all(|picture| first.contains(picture)), "without the image");
        (window, first)
    });
    let with = made(&mut window, 1.0);
    assert!(!with.is_empty(), "they are made again");
    assert!(with.iter().all(|picture| !without.contains(picture)), "with the image");
    assert!(made(&mut window, 1.0).is_empty(), "which stay");
}

/// A copy's picture is drawn again when the view zooms or turns or a plug-in is installed, and not when it pans.
#[test]
fn a_pan_keeps_the_pictures() {
    use vectorcraft_plugins::{registry, wat as tpl};

    let (app, _) = app("Compare");
    let fonts = steady_fonts(FontDb::global());
    let _plugins = steady_plugins();
    let mut comparison = FontComparison::new(&app, &json!({"fonts": two()})).unwrap();
    assert!(comparison.set_next() && comparison.set_next() && comparison.ready());
    let key = PictureKey { serial: comparison.serial, copy: 0 };
    let revision = |view: Affine| Pictures::new(&comparison, view).revision(&key, &ThumbRequest::exact(100.0, 1.0));
    let still = revision(Affine::IDENTITY);
    assert_eq!(revision(Affine::translate((40.0, 7.0))), still);
    assert_ne!(revision(Affine::scale(2.0)), still);
    assert_ne!(revision(Affine::rotate(0.5)), still);
    let id = "test.ui.compare.picture";
    let effect = wat::parse_str(tpl::module(&tpl::manifest(id, "effect", "{}"), tpl::ECHO, "", 1)).unwrap();
    // The install waits for the plug-in guards of the other tests, and one of them may be waiting to
    // change the fonts. A font change between the two readings would also redraw the picture, so those
    // readings are taken again.
    drop(fonts);
    let (before, installed) = (0..100)
        .find_map(|_| {
            let fonts = vectorcraft_text::layout_inputs();
            let before = revision(Affine::IDENTITY);
            registry::install_bytes(&effect).unwrap();
            let installed = revision(Affine::IDENTITY);
            let same_fonts = vectorcraft_text::layout_inputs() == fonts;
            assert!(registry::remove(id));
            same_fonts.then_some((before, installed))
        })
        .expect("the fonts settle");
    assert_ne!(installed, before, "a plug-in was installed");
}

/// The pictures are converted into the monitor's profile as the canvas is.
#[test]
fn the_pictures_follow_the_monitor_profile() {
    // A round letter has edge pixels of every coverage.
    let (mut app, _) = app("O");
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    let _steady = (steady_fonts(FontDb::global()), steady_plugins());
    let mut comparison = FontComparison::new(&app, &json!({"fonts": two()})).unwrap();
    assert!(comparison.set_next());
    let key = PictureKey { serial: comparison.serial, copy: 0 };
    let request = ThumbRequest::exact(64.0, 1.0);
    let picture = |source: &Pictures<'_>| {
        let ThumbRender::Later(draw) = source.render(&key, &request) else { panic!("the copy has a picture") };
        let Ok(LoadedPicture::Image(image)) = draw(&Default::default()) else { panic!("the copy is drawn") };
        image.pixels
    };
    let plain = Pictures::new(&comparison, Affine::IDENTITY);
    let mut converted = Pictures::new(&comparison, Affine::IDENTITY);
    converted.display = Some(Arc::new(crate::display_profile::tests::transform()));
    converted.display_key = 1;
    assert_ne!(plain.revision(&key, &request), converted.revision(&key, &request));
    let display = converted.display.as_deref();
    let (before, after) = (picture(&plain), picture(&converted));
    let inside = before.iter().position(|p| p.a() == 255).unwrap();
    assert_ne!(before[inside], after[inside]);
    assert_eq!(after[inside], color32(display, before[inside]));

    // An edge is blended with the paper before the conversion.
    let edge = before.iter().position(|p| (100..=155).contains(&p.a())).unwrap();
    let paper = paper(&comparison.copies[0].node);
    let want = color32(display, paper.blend(before[edge])).to_array();
    let shown = color32(display, paper).blend(after[edge]).to_array();
    assert!((0..3).all(|c| want[c].abs_diff(shown[c]) <= 3), "{shown:?} against {want:?}");
}

/// Changing Enable Missing Glyph Protection sets the text again, and leaving it does not.
#[test]
fn the_copies_follow_missing_glyph_protection() {
    let (app, _) = app("Compare");
    let _steady = vectorcraft_text::test_fonts::steady_fonts(FontDb::global());
    let mut comparison = FontComparison::new(&app, &json!({"fonts": two()})).unwrap();
    assert!(comparison.set_next() && comparison.set_next() && comparison.ready());
    let (protect, serial) = (comparison.protect, comparison.serial);
    let (doc, _) = document(&app);
    comparison.follow(&doc, protect);
    assert!(comparison.ready());
    comparison.follow(&doc, !protect);
    assert!(comparison.copies.is_empty());
    assert_ne!(comparison.serial, serial, "its old pictures are not shown again");
}

#[test]
fn the_copies_follow_document_fonts_swatches_setup_and_brushes() {
    const MIX: &str = "Compare Fonts Canvas Mix";
    let definitions = |size| {
        json!({"fonts": [{
            "name": MIX, "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "JetBrains Mono", "size": size}}
        }]})
    };
    let (mut app, _) = app("Compare");
    let _steady = vectorcraft_text::test_fonts::steady_fonts(FontDb::global());
    app.run("type.compositeFonts.set", definitions(50)).unwrap();
    let mut w = Window::comparing(app, json!([{"font": MIX}, {"font": "Inter"}]));
    let copy = |app: &VectorcraftApp| {
        let c = app.canvas.font_comparison.as_ref().unwrap();
        assert!(c.ready());
        (c.serial, c.copies[0].bounds.unwrap().width())
    };
    let (serial, width) = copy(&w.app());

    w.app().run("shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap();
    w.settle();
    assert_eq!(copy(&w.app()), (serial, width));

    w.app().run("type.compositeFonts.set", definitions(100)).unwrap();
    w.settle();
    let (new_serial, new_width) = copy(&w.app());
    assert_ne!(new_serial, serial);
    assert!(new_width > width);

    let swatch = "Comparison Swatch";
    w.app().run("swatch.new", json!({"name": swatch, "color": "#336699"})).unwrap();
    w.settle();
    let swatch_serial = {
        let app = w.app();
        let serial = copy(&app).0;
        assert_ne!(serial, new_serial);
        let snapshot = &app.canvas.font_comparison.as_ref().unwrap().doc;
        assert!(snapshot.swatch(swatch).is_some());
        serial
    };

    let highlight = !document(&w.app()).0.setup.highlight_substituted_glyphs;
    w.app().run("document.setup", json!({"highlightSubstitutedGlyphs": highlight})).unwrap();
    w.settle();
    {
        let app = w.app();
        assert_ne!(copy(&app).0, swatch_serial);
        assert_eq!(app.canvas.font_comparison.as_ref().unwrap().doc.setup.highlight_substituted_glyphs, highlight);
    }

    let before_brush = copy(&w.app()).0;
    w.app().run("brush.new", json!({"type": "calligraphic", "name": "Comparison Brush"})).unwrap();
    w.settle();
    assert_ne!(copy(&w.app()).0, before_brush);

    w.app().run("type.compositeFonts.set", json!({"fonts": []})).unwrap();
    w.settle();
    assert!(!w.comparing_now());
    assert_eq!(w.app().ui.status, "Compare Fonts ended: its text, a font or its document changed");
}

/// The picture holds the whole copy and little more, in a turned view as in an upright one.
#[test]
fn a_picture_holds_the_whole_copy() {
    let (app, _) = app("H");
    let mut comparison = FontComparison::new(&app, &json!({"fonts": two()})).unwrap();
    assert!(comparison.set_next());
    for view in [Affine::translate((300.0, 90.0)), Affine::rotate(std::f64::consts::FRAC_PI_2)] {
        let pictures = Pictures::new(&comparison, view);
        let shown = pictures.shown_box(0).unwrap();
        let opts = vectorcraft_render::RenderOptions::for_preview();
        let picture = draw_copy(&comparison.doc, &comparison.copies[0].node, shown, pictures.linear, 64, &opts).unwrap();
        assert_eq!(picture.width.max(picture.height), 64);
        assert_eq!(picture.width > picture.height, shown.width() > shown.height());
        let inked: Vec<(u32, u32)> = (0..picture.width * picture.height)
            .filter(|i| picture.pixels[*i as usize] != 0)
            .map(|i| (i % picture.width, i / picture.width))
            .collect();
        assert!(!inked.is_empty());
        let (left, right) = (inked.iter().map(|p| p.0).min().unwrap(), inked.iter().map(|p| p.0).max().unwrap());
        let (top, bottom) = (inked.iter().map(|p| p.1).min().unwrap(), inked.iter().map(|p| p.1).max().unwrap());
        // A stem or an end of the H cut off leaves at most three quarters of a side.
        let whole = |from: u32, to: u32, side: u32| 4 * (to - from) > 3 * side;
        assert!(whole(left, right, picture.width) && whole(top, bottom, picture.height), "x {left} to {right}, y {top} to {bottom}");
    }
}

/// Light text gets dark paper, and dark text white.
#[test]
fn light_text_gets_dark_paper() {
    let paper_for = |color: &str| {
        let (mut app, id) = app("Compare");
        app.run("paint.setFill", json!({"color": color})).unwrap();
        paper(app.session.active().unwrap().doc.node(id).unwrap())
    };
    assert_eq!(paper_for("#000000"), Color32::WHITE);
    assert_eq!(paper_for("#ffffff"), Color32::BLACK);
}
