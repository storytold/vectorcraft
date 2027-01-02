use craft::ui::dialog::{DialogId, PromptChoice};
use craft::ui::menu::PanelMenu;
use egui::{Key, Modifiers, vec2};
use vectorcraft_engine::Session;

use super::*;
use crate::dialogs::{symbol_delete, symbol_options};
use crate::tests::panel_harness::Panel;
use craft::ui::primitives::textures::{ThumbRender, ThumbRequest, ThumbSource as _};
use vectorcraft_doc::Node;
use vectorcraft_ui_dialogs::panels::symbols::testing::{render_art, render_thumb, thumb_px};
use vectorcraft_ui_dialogs::panels::symbols::{SymbolPictures, SymbolThumb};

include!("../../tests/support/panels/symbols/tests.rs");

/// Opaque art pixels of `img` apart from its white paper, and those of them that are red.
fn painted(img: &vectorcraft_render::Rendered<Vec<u32>>) -> (usize, usize) {
    let bytes: &[u8] = bytemuck::cast_slice(&img.pixels);
    let painted: Vec<&[u8; 4]> = bytes.as_chunks::<4>().0.iter().filter(|p| p[3] > 200 && p[..3] != [255; 3]).collect();
    let red = painted.iter().filter(|p| p[0] > 150 && p[1] < 80 && p[2] < 80).count();
    (painted.len(), red)
}

/// A thumbnail is at most 1,024 pixels on a side, whatever the size of the chip it draws.
#[test]
fn thumbnails_are_bounded_in_size() {
    assert_eq!(thumb_px(40.0, 2.0), 80);
    assert_eq!(thumb_px(1.0, 1.0), 8);
    assert_eq!(thumb_px(100_000.0, 2.0), 1024);
    assert_eq!(thumb_px(f32::NAN, 1.0), 8);
}

/// Art drawn into a box fills the box, its bounds stretched to the box's proportions, as the
/// art's map scales it; art with no area draws nothing.
#[test]
fn mapped_art_fills_its_box_in_the_box_s_proportions() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("symbol.new", &json!({"name": "Wide"})).unwrap();
    let doc = &*s.doc().unwrap().doc;
    let art = vectorcraft_effects::graphic_bounds(doc, "Wide").expect("the art's bounds");
    let mut r = vectorcraft_render::Renderer::new();
    // A square box draws the 2:1 art stretched to fill it, as its map scales it.
    let img = render_art(&mut r, doc, "Wide", art, (40, 40)).expect("the art");
    let (painted, red) = painted(&img);
    assert!(red * 10 >= 40 * 40 * 9 && red == painted, "{painted} painted, {red} red");
    assert!(render_art(&mut r, doc, "Wide", craft_geom::Rect::new(0.0, 0.0, 0.0, 10.0), (40, 40)).is_none());
}

/// A symbol that nests another (a library's included) shows the nested art in its
/// thumbnail: the preview keeps the document's symbols and patterns, not its art.
#[test]
fn thumbnails_show_the_symbols_a_symbol_nests() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    // The instance "Dot" leaves behind becomes all of "Badge".
    s.execute("symbol.new", &json!({"name": "Dot"})).unwrap();
    s.execute("symbol.new", &json!({"name": "Badge"})).unwrap();
    // Other art of the document stays out of the preview.
    s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    let lib = vectorcraft_engine::cmd::symbollib::SymbolLibrary::from_document(&s.doc().unwrap().doc, &["Badge".into()], "Kit".into()).unwrap();
    let mut r = vectorcraft_render::Renderer::new();
    for doc in [&*s.doc().unwrap().doc, &lib.doc] {
        let img = render_thumb(&mut r, doc, "Badge", 32).expect("a thumbnail");
        let (painted, red) = painted(&img);
        assert!(painted > 0 && red * 10 >= painted * 9, "the nested Dot paints it: {painted} painted, {red} red");
    }
}

/// Don't Fill Open Paths takes the fills of the open paths in a symbol's preview, so an unchanged symbol
/// gets a new thumbnail key.
#[test]
fn symbol_thumbnail_keys_follow_dont_fill_open_paths() {
    let _steady = vectorcraft_plugins::steady::steady_plugins();
    let mut off = Document::new(100.0, 100.0);
    let art = Node::group(off.alloc_id(), vec![]);
    off.symbols.push(vectorcraft_doc::Symbol { name: "Plain".into(), art: Arc::new(art), dynamic: false });
    let mut on = off.clone();
    // The keys hold the active color settings, which another test can change.
    vectorcraft_color::cms::with_active(vectorcraft_color::cms::active(), || {
        assert_eq!(Thumbs::of(&off).key("Plain"), Thumbs::of(&on).key("Plain"));
        on.setup.dont_fill_open_paths = true;
        assert_ne!(Thumbs::of(&off).key("Plain"), Thumbs::of(&on).key("Plain"));
    });
}

/// A symbol with a nested symbol replaced for one instance is not listed, and has a picture key for
/// the preview of a 3D object's surface that draws it.
#[test]
fn a_variant_has_a_picture_key() {
    use vectorcraft_doc::{Appearance, Symbol, SymbolVariant};
    let mut d = Document::new(100.0, 100.0);
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    for name in ["Card", "Card [0: Star]"] {
        let art = Node::path(d.alloc_id(), shape.clone(), Appearance::default_art());
        d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: true });
    }
    d.set_symbol_variant("Card [0: Star]", Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
    assert_eq!(d.listed_symbols().count(), 1);
    assert!(Thumbs::of(&d).key("Card [0: Star]").is_some());
}

/// A document put in CMYK draws its symbols' previews through ink planes: an unchanged symbol (a
/// Gray fill keeps its color) gets a new thumbnail key, and its thumbnail shows the Gray fill as
/// the CMYK page does.
#[test]
fn symbol_thumbnails_follow_the_document_color_mode() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, ColorMode, Symbol};
    let _steady = vectorcraft_plugins::steady::steady_plugins();
    let mut rgb = Document::new(100.0, 100.0);
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    let art = Node::path(rgb.alloc_id(), shape, Appearance::basic(Paint::solid(Color::gray(0.9)), Paint::None, 0.0));
    rgb.symbols.push(Symbol { name: "Plain".into(), art: Arc::new(art.clone()), dynamic: false });
    let mut cmyk = rgb.clone();
    cmyk.color_mode = ColorMode::Cmyk;
    assert_ne!(Thumbs::of(&rgb).key("Plain"), Thumbs::of(&cmyk).key("Plain"));
    let cmyk = Arc::new(cmyk);
    let before = document_symbols(&cmyk, 1);
    let lib = Arc::new(SymbolLibrary { name: "Plain".into(), doc: (*cmyk).clone() });
    let library_before = library_symbols(&lib);
    let settings = vectorcraft_color::cms::ColorSettings { cmyk: vectorcraft_color::cms::FOGRA51_CMYK.into(), ..Default::default() };
    let cms = Arc::new(vectorcraft_color::cms::Cms::new(&settings).unwrap());
    vectorcraft_color::cms::with_active(cms, || {
        let after = document_symbols(&cmyk, 1);
        let library_after = library_symbols(&lib);
        assert_ne!(library_before.key("Plain"), library_after.key("Plain"), "library keys refresh too");
        assert!(Rc::ptr_eq(&library_after, &library_symbols(&lib)), "idle library frames reuse keys");
        assert_ne!(after.key("Plain"), before.key("Plain"), "profile changes refresh memoized keys");
        assert!(Rc::ptr_eq(&after, &document_symbols(&cmyk, 1)), "idle frames reuse keys");
        assert_eq!(after.key("Missing"), None, "missing symbols have no picture key");
        assert_eq!(after.key("Plain"), document_symbols(&cmyk, 2).key("Plain"), "unrelated edits keep the picture");
    });
    let centre = |d: &Document| {
        let img = render_thumb(&mut vectorcraft_render::Renderer::new(), d, "Plain", 20).expect("a thumbnail");
        img.pixels[10 * 20 + 10].to_ne_bytes()
    };
    // The art drawn on a CMYK page.
    let mut page = Document::new_with_mode(10.0, 10.0, ColorMode::Cmyk);
    let layer = page.layers[0].id;
    page.insert(Some(layer), 0, art).unwrap();
    let want = vectorcraft_render::Renderer::new().render_region(&page, page.artboards[0].rect, 1.0, false).pixel(5, 5);
    let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1);
    assert!(near(centre(&cmyk), want), "{:?} vs the page's {want:?}", centre(&cmyk));
    assert!(!near(centre(&rgb), want), "an RGB document shows the Gray fill another way");
}

/// The symbol instances' controls of the Control bar.
fn symbol_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    control_bar(app, ui);
}

/// The Symbols panel, with its menu's rows and states read and drawn every frame, as the dock
/// reads them.
fn panel_and_menu(app: &mut VectorcraftApp, ui: &mut Ui) {
    show(app, ui);
    let mut states = CommandStates::new();
    menu_states(app, &mut states);
    PanelMenu::new(menu_rows(app), Vec::new()).show(ui);
}

/// The Symbols panel, where a second document with a Leaf of its own becomes active while a symbol
/// of the first document (the one with two symbols) is dragged.
fn second_document_mid_drag(app: &mut VectorcraftApp, ui: &mut Ui) {
    let first = app.session.active().is_some_and(|st| st.doc.symbols.len() == 2);
    if first && craft::ui::runtime::drag::active::<ListDrag<SymbolKey>>(ui.ctx()).is_some() {
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
        app.run("symbol.new", json!({"name": "Leaf"})).unwrap();
    }
    show(app, ui);
}

use crate::testing::windowed;

/// Answers the open delete question with `choice`, as its button does (`Proceed`: Yes or Expand
/// Instances; `Alternate`: Delete Instances; `Cancel`: No or Cancel), then the frame's pump runs
/// the answer.
// PLAN: `dialogs::host::pump` (hub-w2, host.rs:130) must call `symbol_delete::pump` (ap.AS16); its list leaves it out.
fn choose(app: &mut VectorcraftApp, choice: PromptChoice) {
    set_field(app, "choice", json!(choice));
    let (ctx, (id, ..)) = (window(app), top(app).expect("a delete question"));
    assert!(app.dialogs().expect("a window").with(|h| h.confirm_by_id(&ctx, id)), "the question takes {choice:?}");
    crate::dialogs::host::pump(app, &ctx);
}

/// Which delete question is open: `Some(true)` for the in-use one, `Some(false)` for "Delete the
/// selected symbol?" (or symbols), `None` for neither. Only the in-use question takes the Alternate
/// answer (Delete Instances).
fn delete_question(app: &VectorcraftApp) -> Option<bool> {
    let (id, _, _) = top(app).filter(|(_, key, _)| key == symbol_delete::KIND)?;
    let ctx = window(app);
    app.dialogs()?.with(|h| {
        let in_use = h.set_json_field(&ctx, id, "choice", json!(PromptChoice::Alternate)).is_ok();
        // The probe leaves the question's default answer as it was.
        h.set_json_field(&ctx, id, "choice", json!(PromptChoice::Proceed)).expect("every delete question answers Proceed");
        Some(in_use)
    })
}

/// The panel menu's row of command `id` (`params` tells apart the rows of one command) and whether
/// its state lets it fire.
fn menu_row(app: &VectorcraftApp, id: &str, params: Option<&Value>) -> (CommandRef, bool) {
    let row = menu_rows(app)
        .into_iter()
        .find_map(|row| match row {
            PanelRow::Command(command) if command.id == id && params.is_none_or(|p| command.params == *p) => Some(command),
            _ => None,
        })
        .unwrap_or_else(|| panic!("a {id} row in the panel menu"));
    let mut states = CommandStates::new();
    menu_states(app, &mut states);
    let enabled = states.get(&row).is_some_and(CommandState::is_enabled);
    (row, enabled)
}

/// Fires the panel menu's row of `id` with `mods` held, as the fired-command loop runs a panel row
/// (`Fired::mods`): the panel's own rows through [`run`], catalog commands with the params
/// [`fired_params`] gives them.
fn fire_menu_row(app: &mut VectorcraftApp, id: &str, params: Option<&Value>, mods: Mods) {
    let (row, enabled) = menu_row(app, id, params);
    assert!(enabled, "{id} is enabled");
    let mut params = row.params.clone();
    if let Some(ran) = run(app, &row.id, &params) {
        ran.unwrap_or_else(|e| panic!("{id}: {e}"));
        return;
    }
    fired_params(&row.id, &mut params, mods);
    app.run(&row.id, params).unwrap_or_else(|e| panic!("{id}: {e}"));
}

/// The views the panel menu's view rows show checked.
fn checked_view(app: &VectorcraftApp) -> Vec<&'static str> {
    let mut states = CommandStates::new();
    menu_states(app, &mut states);
    let checked = |view: &str| {
        let row = CommandRef::with_params("ui.panelView", json!({"panel": "symbols", "view": view}));
        states.get(&row).is_some_and(|s| s.is_enabled() && s.is_checked() == Some(true))
    };
    ["thumbnail", "smallList", "largeList"].into_iter().filter(|&view| checked(view)).collect()
}

/// Whether the selection is one ordinary path: the art a Shift drop or click keeps.
fn art_still_selected(app: &VectorcraftApp) -> bool {
    let Some(st) = app.session.active() else { return false };
    matches!(st.selection.objects.as_slice(), [id] if st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. })))
}

/// Width over height of symbol `name`'s art at its natural size (the art is kept in a square, its size beside it).
fn art_ratio(app: &VectorcraftApp, name: &str) -> f64 {
    let natural = app.session.active().unwrap().doc.symbol_natural_xf(name);
    symbol_art(app, name).geometric_bounds().map(|b| natural.transform_rect_bbox(b)).map_or(0.0, |b| b.width() / b.height())
}

/// `one_rect` with the rectangle named "Art": a document without symbols.
fn art_only() -> VectorcraftApp {
    let mut app = one_rect();
    let rect = app.session.active().unwrap().selection.objects[0];
    name_object(&mut app, rect, "Art");
    app
}

/// `leaf_dot_and_rect` with the rectangle named "Art" and Leaf's instance named "Placed": Layers
/// rows that share no name with a symbol.
fn drop_doc() -> VectorcraftApp {
    let (mut app, rect) = leaf_dot_and_rect();
    let placed = instance_of(&app, "Leaf").expect("a Leaf instance");
    name_object(&mut app, placed, "Placed");
    name_object(&mut app, rect, "Art");
    app
}

/// `abc_doc` after Select All Unused: A and C are picked.
fn picked_doc() -> VectorcraftApp {
    let mut app = abc_doc();
    fire_menu_row(&mut app, ROW_SELECT_UNUSED, None, Mods::NONE);
    app
}

/// The views a table runs each row in: the grid and a list.
const VIEWS: [&str; 2] = ["thumbnail", "smallList"];

/// What a table row leaves, asserted on the panel with the undo steps before the row and the row's
/// name.
type Check = fn(&mut Panel, usize, &str);

/// Drops on the Symbols panel, in Thumbnail View and a list view, run the command each stands for:
/// art dragged from a Layers row onto the list makes a symbol of it (Shift at the release keeps the
/// art as ordinary art), and onto a symbol without Alt makes a new symbol too; a symbol dragged
/// from the panel onto New Symbol is duplicated, with art selected or none, and onto Delete Symbol
/// is deleted as a click deletes it: asked about, at once with Alt when unused, and with every
/// symbol Select All Unused picked when it is one of them. Each is one undo step.
#[test]
fn drop_to_command() {
    const EMPTY: &str = "No symbols in this document";
    let rows: [(&str, Setup, &str, &str, Modifiers, Check); 11] = [
        ("art on the list", art_only, "Art", EMPTY, Modifiers::NONE, |p, undo, what| {
            let mut app = p.app();
            assert_eq!(symbols(&mut app), ["New Symbol"], "{what}");
            assert_eq!(art(&app, "New Symbol"), (1, 0), "{what}: the art became an instance");
            assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
        }),
        ("art on the list with Shift", art_only, "Art", EMPTY, Modifiers::SHIFT, |p, undo, what| {
            let mut app = p.app();
            assert_eq!(symbols(&mut app), ["New Symbol"], "{what}");
            assert_eq!(art(&app, "New Symbol"), (0, 1), "{what}: the art stays ordinary art");
            assert!(art_still_selected(&app), "{what}: and stays selected");
            assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
        }),
        ("plain art on a symbol", drop_doc, "Art", "Leaf", Modifiers::NONE, |p, undo, what| {
            let mut app = p.app();
            assert_eq!(symbols(&mut app), ["Leaf", "Dot", "New Symbol"], "{what}: a new symbol");
            assert_eq!(art(&app, "New Symbol"), (1, 0), "{what}: the art became its instance");
            assert!((art_ratio(&app, "Leaf") - 1.0).abs() < 1e-6, "{what}: Leaf keeps its square art");
            assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
        }),
        ("a symbol on New Symbol", drop_doc, "Leaf", "New Symbol", Modifiers::NONE, |p, undo, what| {
            let mut app = p.app();
            assert_eq!(symbols(&mut app), ["Leaf", "Dot", "Leaf copy"], "{what}: a copy of the dragged symbol");
            assert_eq!(dialog_kind(&app), None, "{what}: no Symbol Options");
            assert_eq!(art(&app, "Leaf copy").0, 0, "{what}: no instance placed");
            assert_eq!(current(&app).as_deref(), Some("Dot"), "{what}: Dot stays current");
            assert!(art_still_selected(&app), "{what}: the selection is unchanged");
            assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
        }),
        (
            "a symbol on New Symbol with nothing selected",
            || {
                let mut app = leaf_and_dot();
                app.run("select.none", json!({})).unwrap();
                app
            },
            "Dot",
            "New Symbol",
            Modifiers::NONE,
            |p, undo, what| {
                let mut app = p.app();
                assert_eq!(symbols(&mut app), ["Leaf", "Dot", "Dot copy"], "{what}: the button takes the drop though clicks are off");
                assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
            },
        ),
        ("an unused symbol on Delete Symbol", drop_doc, "Dot", "Delete Symbol", Modifiers::NONE, |p, undo, what| {
            let mut app = p.app();
            assert_eq!(delete_question(&app), Some(false), "{what}: asks first");
            assert_eq!(symbols(&mut app), ["Leaf", "Dot"], "{what}: nothing goes while it asks");
            choose(&mut app, PromptChoice::Proceed);
            assert_eq!(symbols(&mut app), ["Leaf"], "{what}: Yes deletes the dragged symbol");
            assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
        }),
        ("an unused symbol on Delete Symbol with Alt", drop_doc, "Dot", "Delete Symbol", Modifiers::ALT, |p, undo, what| {
            let mut app = p.app();
            assert_eq!(dialog_kind(&app), None, "{what}: asks nothing");
            assert_eq!(symbols(&mut app), ["Leaf"], "{what}: deleted at once");
            assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
        }),
        ("a used symbol on Delete Symbol with Alt", drop_doc, "Leaf", "Delete Symbol", Modifiers::ALT, |p, undo, what| {
            let mut app = p.app();
            assert_eq!(delete_question(&app), Some(true), "{what}: the in-use question, Alt or not");
            choose(&mut app, PromptChoice::Alternate);
            assert_eq!((symbols(&mut app), art(&app, "Leaf").0), (vec!["Dot".to_string()], 0), "{what}: Delete Instances");
            assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
        }),
        ("a picked symbol on Delete Symbol", picked_doc, "A", "Delete Symbol", Modifiers::NONE, |p, undo, what| {
            let mut app = p.app();
            assert_eq!(delete_question(&app), Some(false), "{what}: one question");
            choose(&mut app, PromptChoice::Proceed);
            assert_eq!(symbols(&mut app), ["B"], "{what}: about every picked symbol");
            assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
        }),
        ("a picked symbol on Delete Symbol with Alt", picked_doc, "C", "Delete Symbol", Modifiers::ALT, |p, undo, what| {
            let mut app = p.app();
            assert_eq!(dialog_kind(&app), None, "{what}: asks nothing");
            assert_eq!(symbols(&mut app), ["B"], "{what}: the picked symbols go");
            assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
        }),
        ("a symbol the pick left out on Delete Symbol", picked_doc, "B", "Delete Symbol", Modifiers::ALT, |p, undo, what| {
            let mut app = p.app();
            assert_eq!(delete_question(&app), Some(true), "{what}: asked about on its own");
            choose(&mut app, PromptChoice::Proceed);
            assert_eq!((symbols(&mut app), art(&app, "B")), (vec!["A".to_string(), "C".to_string()], (0, 1)), "{what}: Expand Instances");
            assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
        }),
    ];
    for (what, setup, from, to, mods, check) in rows {
        for view in VIEWS {
            let mut app = setup();
            app.run("ui.panelView", json!({"panel": "symbols", "view": view})).unwrap();
            let undo = undo_len(&app);
            let mut p = harness(app, art_and_symbols);
            p.drag(from, to, mods);
            check(&mut p, undo, &format!("{what}, {view}"));
        }
    }
}

/// Art dropped in the blank space of the panel makes a symbol of it in one undo step: beside a thumbnail, below the
/// last symbol in both views, and beside and below the message of a document without symbols.
#[test]
fn art_dropped_in_the_blank_space_around_the_symbols_makes_a_symbol() {
    const EMPTY: &str = "No symbols in this document";
    // What the drop is next to, whether it lands at the panel's end edge, and whether it lands halfway to the footer.
    let cases: [(&str, Setup, &str, &str, bool, bool); _] = [
        ("beside a thumbnail", drop_doc, "thumbnail", "Dot", true, false),
        ("below the thumbnails", drop_doc, "thumbnail", "Dot", false, true),
        ("below the rows", drop_doc, "smallList", "Dot", false, true),
        ("beside the empty message", art_only, "thumbnail", EMPTY, true, false),
        ("below the empty message", art_only, "thumbnail", EMPTY, false, true),
    ];
    for (what, setup, view, anchor, beside, below) in cases {
        let mut app = setup();
        app.run("ui.panelView", json!({"panel": "symbols", "view": view})).unwrap();
        let undo = undo_len(&app);
        let before = symbols(&mut app);
        let mut p = harness(app, art_and_symbols);
        // A name or a title as it is painted, whose control is as wide as the panel; a thumbnail paints no name.
        let near = p.painted(anchor).first().copied().unwrap_or_else(|| p.rect(anchor));
        let footer = p.rect("New Symbol");
        let x = if beside { footer.center().x } else { near.center().x };
        let y = if below { near.bottom().midpoint(footer.top()) } else { near.center().y };
        assert!(!near.contains(egui::pos2(x, y)), "{what}: the drop is clear of {near:?}");
        p.drag_to("Art", egui::pos2(x, y), Modifiers::NONE);
        let mut app = p.app();
        assert_eq!(symbols(&mut app), [before, vec!["New Symbol".to_string()]].concat(), "{what}");
        assert_eq!(art(&app, "New Symbol"), (1, 0), "{what}: the art became an instance");
        assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
    }
}

/// Art dragged from contents that File › Revert replaced during the drag makes no symbol in the blank space.
#[test]
fn stale_art_dropped_below_the_symbols_makes_no_symbol() {
    let mut p = harness(drop_doc(), art_and_symbols);
    let undo = undo_len(&p.app());
    let (near, footer) = (p.rect("Dot"), p.rect("New Symbol"));
    let to = egui::pos2(near.center().x, near.bottom().midpoint(footer.top()));
    let from = p.rect("Art").center();
    p.drag_hold_between(from, to);
    p.app().session.active_mut().unwrap().reverts += 1;
    p.frame();
    assert!(craft::ui::runtime::drag::active::<PanelDrag>(p.ctx()).is_some(), "the art is still dragged");
    p.release();
    let mut app = p.app();
    assert_eq!(symbols(&mut app), ["Leaf", "Dot"]);
    assert_eq!(undo_len(&app), undo);
}

/// The panel's footer buttons, a click and a double click on a symbol, its item menu, the panel
/// menu's rows and the Control bar's symbol controls run their commands, with what the modifiers
/// held decide: Shift on New Symbol (the button or the menu row) and on Redefine Symbol keeps the
/// selected art as ordinary art, Alt on New Symbol skips Symbol Options; Symbol Options edits the
/// current symbol; Sort by Name sorts in one undo step and adds none when in order.
#[test]
fn footer_or_menu_row_with_modifiers_to_command() {
    let with_all = || {
        let mut app = leaf_and_dot();
        app.run("select.all", json!({})).unwrap();
        app
    };
    let rect = || leaf_dot_and_rect().0;
    let ab = || {
        let mut app = abc_doc();
        app.run("symbol.delete", json!({"name": "C"})).unwrap();
        app.run("symbol.setCurrent", json!({"name": "B"})).unwrap();
        app
    };
    let leaf_selected = || {
        let mut app = leaf_and_dot();
        let leaf = instance_of(&app, "Leaf").expect("a Leaf instance");
        app.run("select.set", json!({"ids": [leaf.0]})).unwrap();
        app
    };
    type Show = fn(&mut VectorcraftApp, &mut Ui);
    type Act = fn(&mut Panel);
    let rows: [(&str, Setup, Show, Act, Check); 22] = [
        (
            "New Symbol with Shift",
            rect,
            show,
            |p| p.click_with("New Symbol", Modifiers::SHIFT),
            |p, undo, what| {
                let mut app = p.app();
                assert_eq!(dialog_kind(&app).as_deref(), Some(symbol_options::KIND), "{what}: asks for Symbol Options");
                assert_eq!(symbols(&mut app).len(), 2, "{what}: no symbol before OK");
                ok(&mut app);
                assert_eq!(art(&app, "New Symbol"), (0, 1), "{what}: the rectangle stays ordinary art");
                assert!(art_still_selected(&app), "{what}: and stays selected");
                assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
            },
        ),
        (
            "New Symbol with Shift and Alt",
            rect,
            show,
            |p| p.click_with("New Symbol", Modifiers::SHIFT | Modifiers::ALT),
            |p, undo, what| {
                let mut app = p.app();
                assert_eq!(dialog_kind(&app), None, "{what}: Alt skips Symbol Options");
                assert_eq!(symbols(&mut app), ["Leaf", "Dot", "New Symbol"], "{what}");
                assert_eq!(art(&app, "New Symbol"), (0, 1), "{what}: the rectangle stays ordinary art");
                assert!(art_still_selected(&app), "{what}: and stays selected");
                assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
            },
        ),
        (
            "New Symbol with Alt",
            rect,
            show,
            |p| p.click_with("New Symbol", Modifiers::ALT),
            |p, _, what| {
                let app = p.app();
                assert_eq!(dialog_kind(&app), None, "{what}: Alt skips Symbol Options");
                assert_eq!(art(&app, "New Symbol"), (1, 0), "{what}: the rectangle becomes an instance");
            },
        ),
        (
            "Symbol Options",
            with_all,
            show,
            |p| p.click("Symbol Options"),
            |p, undo, what| {
                let mut app = p.app();
                assert_eq!(dialog_kind(&app).as_deref(), Some(symbol_options::KIND), "{what}");
                assert_eq!(field(&app, "name"), json!("Dot"), "{what}: on the current symbol");
                cancel(&mut app);
                assert_eq!(undo_len(&app), undo, "{what}: opening it adds no undo step");
                assert_eq!(symbols(&mut app), ["Leaf", "Dot"], "{what}");
            },
        ),
        (
            "Symbol Options with Alt",
            || {
                let mut app = leaf_and_dot();
                app.run("select.all", json!({})).unwrap();
                app.run("symbol.setCurrent", json!({"name": "Leaf"})).unwrap();
                app
            },
            show,
            |p| p.click_with("Symbol Options", Modifiers::ALT),
            |p, _, what| {
                let app = p.app();
                assert_eq!(dialog_kind(&app).as_deref(), Some(symbol_options::KIND), "{what}");
                assert_eq!(field(&app, "name"), json!("Leaf"), "{what}: on the current symbol");
            },
        ),
        (
            "Symbol Options without symbols",
            art_only,
            show,
            |p| p.click("Symbol Options"),
            |p, _, what| {
                assert!(!p.enabled("Symbol Options"), "{what}: disabled without a current symbol");
                assert_eq!(dialog_kind(&p.app()), None, "{what}: no symbol, no dialog");
            },
        ),
        (
            "a click on a symbol",
            leaf_and_dot,
            show,
            |p| p.click("Leaf"),
            |p, _, what| {
                let app = p.app();
                assert_eq!((editing(&app), current(&app)), (None, Some("Leaf".into())), "{what}: makes it current");
            },
        ),
        (
            "a double click on a symbol",
            leaf_and_dot,
            show,
            |p| p.double_click("Leaf"),
            |p, _, what| {
                let app = p.app();
                assert_eq!(editing(&app).as_deref(), Some("Leaf"), "{what}: edits it");
                assert_eq!(art(&app, "Leaf").0, 1, "{what}: no instance is placed");
            },
        ),
        (
            "a double click on a symbol in Large List View",
            || {
                let mut app = leaf_and_dot();
                app.run("ui.panelView", json!({"panel": "symbols", "view": "largeList"})).unwrap();
                app
            },
            show,
            |p| p.double_click("Dot"),
            |p, _, what| {
                let app = p.app();
                assert_eq!(editing(&app).as_deref(), Some("Dot"), "{what}: edits it");
                assert_eq!(art(&app, "Dot").0, 0, "{what}: no instance is placed");
            },
        ),
        (
            "Redefine Symbol in the menu with Shift",
            rect,
            show,
            |p| fire_menu_row(&mut p.app(), "symbol.update", None, Mods::SHIFT),
            |p, undo, what| {
                let app = p.app();
                assert!((art_ratio(&app, "Dot") - 3.0).abs() < 1e-6, "{what}: Dot is the 60 × 20 rectangle");
                assert_eq!(art(&app, "Dot"), (0, 1), "{what}: the rectangle stays ordinary art");
                assert!(art_still_selected(&app), "{what}: and stays selected");
                assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
            },
        ),
        (
            "Redefine Symbol in the menu",
            rect,
            show,
            |p| fire_menu_row(&mut p.app(), "symbol.update", None, Mods::NONE),
            |p, _, what| {
                assert_eq!(art(&p.app(), "Dot"), (1, 0), "{what}: the rectangle becomes an instance");
            },
        ),
        (
            "New Symbol… in the menu with Shift",
            rect,
            show,
            |p| fire_menu_row(&mut p.app(), "ui.symbolOptions", Some(&json!({})), Mods::SHIFT),
            |p, undo, what| {
                let mut app = p.app();
                assert_eq!(dialog_kind(&app).as_deref(), Some(symbol_options::KIND), "{what}: asks for Symbol Options");
                ok(&mut app);
                assert_eq!(art(&app, "New Symbol"), (0, 1), "{what}: the rectangle stays ordinary art, though Shift was let go before OK");
                assert!(art_still_selected(&app), "{what}: and stays selected");
                assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
            },
        ),
        (
            "New Symbol… in the menu",
            rect,
            show,
            |p| fire_menu_row(&mut p.app(), "ui.symbolOptions", Some(&json!({})), Mods::NONE),
            |p, _, what| {
                let mut app = p.app();
                ok(&mut app);
                assert_eq!(art(&app, "New Symbol"), (1, 0), "{what}: the rectangle becomes an instance");
            },
        ),
        (
            "Sort by Name",
            || {
                let mut app = VectorcraftApp::new(Session::new(), Default::default());
                app.run("file.new", json!({"width": 300, "height": 100})).unwrap();
                for (i, name) in ["bee", "Cat", "ant"].into_iter().enumerate() {
                    app.run("shape.rectangle", json!({"x": 10.0 + 40.0 * i as f64, "y": 10, "width": 30, "height": 20})).unwrap();
                    app.run("symbol.new", json!({"name": name})).unwrap();
                }
                app
            },
            show,
            |p| fire_menu_row(&mut p.app(), "symbol.sortByName", None, Mods::NONE),
            |p, undo, what| {
                let mut app = p.app();
                assert_eq!(symbols(&mut app), ["ant", "bee", "Cat"], "{what}: name order, ignoring case");
                assert_eq!(undo_len(&app), undo + 1, "{what}: one undo step");
                fire_menu_row(&mut app, "symbol.sortByName", None, Mods::NONE);
                assert_eq!(undo_len(&app), undo + 1, "{what}: already in order, no undo step");
            },
        ),
        (
            "Sort by Name with one symbol",
            || {
                let mut app = one_rect();
                app.run("symbol.new", json!({})).unwrap();
                app
            },
            show,
            |_| {},
            |p, _, what| assert!(!menu_row(&p.app(), "symbol.sortByName", None).1, "{what}: needs two symbols"),
        ),
        (
            "a view row",
            leaf_and_dot,
            show,
            |p| fire_menu_row(&mut p.app(), "ui.panelView", Some(&json!({"panel": "symbols", "view": "largeList"})), Mods::NONE),
            |p, _, what| {
                let app = p.app();
                assert_eq!(app.ui.symbols_view, View::LargeList, "{what}");
                assert_eq!(checked_view(&app), ["largeList"], "{what}: one view row checked");
            },
        ),
        (
            "the item menu's Duplicate Symbol",
            ab,
            show,
            |p| {
                p.secondary_click("A");
                p.click("Duplicate Symbol");
            },
            |p, _, what| {
                let mut app = p.app();
                assert_eq!(symbols(&mut app), ["A", "B", "A copy"], "{what}: duplicates the symbol under the pointer");
            },
        ),
        (
            "the item menu's Edit Symbol",
            ab,
            show,
            |p| {
                p.secondary_click("A");
                p.click("Edit Symbol");
            },
            |p, _, what| {
                let app = p.app();
                assert_eq!(editing(&app).as_deref(), Some("A"), "{what}: edits the symbol under the pointer, not the current B");
            },
        ),
        (
            "the item menu's Select All Instances",
            || {
                let mut app = abc_doc();
                for _ in 0..2 {
                    app.run("symbol.place", json!({"name": "A"})).unwrap();
                }
                app.run("select.none", json!({})).unwrap();
                app
            },
            show,
            |p| {
                p.secondary_click("A");
                p.click("Select All Instances");
            },
            |p, _, what| {
                let app = p.app();
                let st = app.session.active().unwrap();
                let picked: Vec<bool> = st
                    .selection
                    .objects
                    .iter()
                    .map(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::SymbolInstance { symbol, .. }) if symbol == "A"))
                    .collect();
                assert_eq!(picked, [true, true], "{what}: both instances of A");
            },
        ),
        (
            "the Control bar's Edit Symbol",
            leaf_selected,
            symbol_bar,
            |p| p.click("Edit Symbol"),
            |p, _, what| {
                let app = p.app();
                assert_eq!(editing(&app).as_deref(), Some("Leaf"), "{what}: the selected instance's symbol");
                assert!(instance_of(&app, "Leaf").is_some(), "{what}: the instance keeps its link");
            },
        ),
        (
            "the Control bar's Replace",
            || {
                let mut app = VectorcraftApp::new(Session::new(), Default::default());
                app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
                for (name, x) in [("Leaf", 10), ("Star", 150)] {
                    app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 30})).unwrap();
                    app.run("symbol.new", json!({"name": name})).unwrap();
                }
                let leaf = instance_of(&app, "Leaf").expect("a Leaf instance");
                app.run("select.set", json!({"ids": [leaf.0]})).unwrap();
                app
            },
            symbol_bar,
            |p| {
                p.click("Replace:");
                p.click("Star");
            },
            |p, _, what| {
                let app = p.app();
                let st = app.session.active().unwrap();
                let replaced = st.selection.objects.first().and_then(|id| st.doc.node(*id)).map(|n| &n.kind);
                assert!(matches!(replaced, Some(NodeKind::SymbolInstance { symbol, .. }) if symbol == "Star"), "{what}: the instance is replaced");
            },
        ),
        (
            "the Control bar with art selected",
            rect,
            symbol_bar,
            |_| {},
            |p, _, what| {
                assert!(!p.shows("Replace:"), "{what}: no Replace menu for art that is not an instance");
            },
        ),
    ];
    for (what, setup, draw, act, check) in rows {
        let app = setup();
        let undo = undo_len(&app);
        let mut p = harness(app, draw);
        act(&mut p);
        check(&mut p, undo, what);
    }
}

/// #4918: Select All Unused picks the symbols nothing places, Delete Symbol asks once and
/// deletes them all in one undo step, and a click on a symbol picks one again.
#[test]
fn select_all_unused_picks_the_unused_symbols_and_delete_deletes_them() {
    let mut p = panel(abc_doc());
    fire_menu_row(&mut p.app(), ROW_SELECT_UNUSED, None, Mods::NONE);
    assert_eq!(marked(&p.app()), ["A", "C"]);
    let undo = undo_len(&p.app());
    fire_menu_row(&mut p.app(), ROW_DELETE, None, Mods::NONE);
    assert_eq!(delete_question(&p.app()), Some(false), "asked once, about both");
    choose(&mut p.app(), PromptChoice::Proceed);
    assert_eq!(symbols(&mut p.app()), ["B"]);
    assert_eq!(undo_len(&p.app()), undo + 1, "one undo step");
    assert!(marked(&p.app()).is_empty(), "the deleted ones are no longer picked");
    // Undone, they are back; Select All Unused again, then a click on a symbol picks just it.
    p.app().run("edit.undo", json!({})).unwrap();
    fire_menu_row(&mut p.app(), ROW_SELECT_UNUSED, None, Mods::NONE);
    assert_eq!(marked(&p.app()).len(), 2);
    p.click("A");
    assert!(marked(&p.app()).is_empty());
    // With nothing unused, the row reports it and picks nothing.
    p.app().run("symbol.delete", json!({"names": ["A", "C"]})).unwrap();
    fire_menu_row(&mut p.app(), ROW_SELECT_UNUSED, None, Mods::NONE);
    assert!(marked(&p.app()).is_empty());
}

/// Picks made in one document don't carry to another with symbols of the same names, and a
/// picked symbol that gained a use since (here in a brush's art) isn't deleted (#4918 review).
#[test]
fn picked_symbols_stay_with_their_document_and_are_rechecked_before_deleting() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let make = |app: &mut VectorcraftApp| {
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
        let id = app.run("symbol.new", json!({"name": "A"})).unwrap()["id"].as_u64().unwrap();
        app.run("edit.clear", json!({"ids": [id]})).unwrap();
    };
    make(&mut app);
    fire_menu_row(&mut app, ROW_SELECT_UNUSED, None, Mods::NONE);
    assert_eq!(marked(&app), ["A"]);
    make(&mut app);
    assert!(marked(&app).is_empty(), "not in the other document");
    // Back in the first one: A gains a use in a brush's art, then Delete (Alt: no question).
    fire_menu_row(&mut app, ROW_SELECT_UNUSED, None, Mods::NONE);
    let id = app.run("symbol.place", json!({"name": "A"})).unwrap()["id"].as_u64().unwrap();
    app.run("brush.new", json!({"type": "art", "name": "B", "ids": [id]})).unwrap();
    app.run("edit.clear", json!({"ids": [id]})).unwrap();
    let picked = marked(&app);
    assert_eq!(picked, ["A"]);
    delete(&mut app, &picked, None, true);
    assert_eq!(symbols(&mut app), ["A"], "still used by the brush, so kept");
}

/// Does the selection hold a symbol instance that `wanted` takes, found by walking every
/// selected subtree on each call: what the cached flags must match.
fn walked(app: &VectorcraftApp, wanted: impl Fn(&Node) -> bool) -> bool {
    app.session.active().is_some_and(|st| {
        st.selection.objects.iter().any(|id| {
            let mut any = false;
            if let Some(n) = st.doc.node(*id) {
                n.walk(&mut |c| any |= matches!(c.kind, NodeKind::SymbolInstance { .. }) && wanted(c));
            }
            any
        })
    })
}

/// Any instance, one with appearance changes, one Reset Transformation changes: walked again.
fn walked_flags(app: &VectorcraftApp) -> [bool; 3] {
    let Some(doc) = app.session.active().map(|st| st.doc.clone()) else { return [false; 3] };
    [
        walked(app, |_| true),
        walked(app, |c| !c.extras().symbol_overrides.is_empty()),
        walked(app, |c| vectorcraft_engine::cmd::reset_transformation_changes(&doc.symbol_boxes(), c)),
    ]
}

fn cached_flags(app: &mut VectorcraftApp) -> [bool; 3] {
    [has_instances_selected(app), changed_instances_selected(app), transformed_instances_selected(app)]
}

fn scans() -> usize {
    INSTANCE_SCANS.with(std::cell::Cell::get)
}

/// The Symbols and Properties panels' instance flags (Break Link, Reset Symbol Instance and the
/// Properties panel's Reset, Reset Transformation) are those a walk of the selection gives, for
/// plain, changed, scaled and grouped instances, several selected objects, nothing selected,
/// Undo and another document; the selection is walked once per document revision, however
/// often they are read.
#[test]
fn instance_flags_are_found_once_per_revision_and_match_a_walk_of_the_selection() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let rect = id(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap());
    let second = id(app.run("shape.rectangle", json!({"x": 60, "y": 10, "width": 40, "height": 40})).unwrap());
    let other = id(app.run("shape.rectangle", json!({"x": 300, "y": 10, "width": 40, "height": 40})).unwrap());
    // Reads every flag several times; the walk runs only when the revision changed.
    let check = |app: &mut VectorcraftApp, want: [bool; 3], what: &str| {
        let before = scans();
        for _ in 0..3 {
            assert_eq!(cached_flags(app), want, "{what}");
        }
        assert_eq!(walked_flags(app), want, "{what}: a walk of the selection agrees");
        assert!(scans() - before <= 1, "{what}: walked {} times", scans() - before);
    };
    app.run("select.set", json!({"ids": [rect]})).unwrap();
    check(&mut app, [false; 3], "no instance");
    // Two objects, so the instance's art is a group whose first object can be painted.
    let inst = id(app.run("symbol.new", json!({"name": "S", "ids": [rect, second], "type": "dynamic"})).unwrap());
    app.run("select.set", json!({"ids": [inst]})).unwrap();
    check(&mut app, [true, false, false], "a plain instance");
    app.run("symbol.instance.setAppearance", json!({"id": inst, "path": [0], "fill": "#ff0000"})).unwrap();
    app.run("select.set", json!({"ids": [inst]})).unwrap();
    check(&mut app, [true, true, false], "an instance with appearance changes");
    let scaled = id(app.run("symbol.place", json!({"name": "S", "x": 200, "y": 100})).unwrap());
    app.run("select.set", json!({"ids": [scaled]})).unwrap();
    app.run("object.scale", json!({"sx": 150, "sy": 50})).unwrap();
    check(&mut app, [true, false, true], "a scaled instance");
    app.run("select.set", json!({"ids": [scaled, other]})).unwrap();
    let group = id(app.run("object.group", json!({})).unwrap());
    app.run("select.set", json!({"ids": [group]})).unwrap();
    check(&mut app, [true, false, true], "an instance in a selected group");
    app.run("select.set", json!({"ids": [inst, group]})).unwrap();
    check(&mut app, [true, true, true], "several selected objects");
    app.run("select.set", json!({"ids": [other]})).unwrap();
    check(&mut app, [false; 3], "select.set to a path");
    app.run("select.none", json!({})).unwrap();
    check(&mut app, [false; 3], "nothing selected");
    // Undo takes the group apart again.
    app.run("edit.undo", json!({})).unwrap();
    let undone = walked_flags(&app);
    check(&mut app, undone, "after Undo");
    // At one revision the walk runs once; a new revision walks again.
    app.run("select.set", json!({"ids": [inst, scaled]})).unwrap();
    let before = scans();
    cached_flags(&mut app);
    cached_flags(&mut app);
    assert_eq!(scans(), before + 1);
    app.run("select.set", json!({"ids": [inst]})).unwrap();
    cached_flags(&mut app);
    assert_eq!(scans(), before + 2);
    // Another document has its own uid, so its flags are found again.
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let plain = id(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap());
    app.run("select.set", json!({"ids": [plain]})).unwrap();
    check(&mut app, [false; 3], "another document");
}

/// The Properties panel (its Reset quick action) and the Symbols panel (Break Link) share one
/// walk of the selection while the document does not change.
#[test]
fn properties_and_symbols_panels_walk_the_selection_once_per_revision() {
    /// A selected instance with appearance changes of its own.
    fn changed_instance() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        let rect = |app: &mut VectorcraftApp, x: f64| {
            app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap()
        };
        let ids = [rect(&mut app, 10.0), rect(&mut app, 60.0)];
        let inst = app.run("symbol.new", json!({"name": "S", "ids": ids, "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
        app.run("symbol.instance.setAppearance", json!({"id": inst, "path": [0], "fill": "#ff0000"})).unwrap();
        app.run("select.set", json!({"ids": [inst]})).unwrap();
        app
    }
    fn properties_panel(app: &mut VectorcraftApp, ui: &mut Ui) {
        super::super::properties::show(app, ui);
    }
    fn both_panels(app: &mut VectorcraftApp, ui: &mut Ui) {
        super::super::properties::show(app, ui);
        show(app, ui);
    }
    let before = scans();
    harness(changed_instance(), properties_panel);
    assert_eq!(scans(), before + 1, "the Properties panel reads the flags");
    let before = scans();
    let mut p = harness(changed_instance(), both_panels);
    for _ in 0..3 {
        p.frame();
    }
    assert_eq!(scans(), before + 1, "one walk for both panels over five frames");
    assert_eq!(cached_flags(&mut p.app()), [true, true, false]);
    assert_eq!(scans(), before + 1);
}

/// The names of the symbols the selected instances are instances of, each once, found by walking
/// every selected subtree on each call: what the cached list must match.
fn walked_names(app: &VectorcraftApp) -> Vec<String> {
    let Some(st) = app.session.active() else { return vec![] };
    let mut names = vec![];
    for n in st.selection.objects.iter().filter_map(|id| st.doc.node(*id)) {
        n.walk(&mut |c| {
            if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
                names.push(symbol.clone());
            }
        });
    }
    names.sort();
    names.dedup();
    names
}

thread_local! {
    /// [`panel_and_bar_lookups`] of this thread.
    static PANEL_AND_BAR_LOOKUPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The lookups by id that [`panel_and_bar`] has made on this thread, without those of the menus
/// the harness's frames rebuild.
fn panel_and_bar_lookups() -> u64 {
    PANEL_AND_BAR_LOOKUPS.with(std::cell::Cell::get)
}

/// The Symbols panel and the symbol instances' controls of the Control bar.
fn panel_and_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    let before = vectorcraft_doc::path_lookups();
    show(app, ui);
    control_bar(app, ui);
    PANEL_AND_BAR_LOOKUPS.with(|n| n.set(n.get() + vectorcraft_doc::path_lookups() - before));
}

/// The Symbols panel finds the names of the selected instances' symbols, and the Control bar the
/// symbol they share, once per document revision: over idle frames with 1,024 instances selected,
/// their draws look up at most one node per instance in all, and both follow a rename, Undo and a
/// new selection.
#[test]
fn linked_symbol_names_are_found_once_per_revision() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    for (x, name) in [(10, "S"), (60, "T")] {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap();
        app.run("symbol.new", json!({"name": name})).unwrap();
    }
    // Two instances, doubled nine times.
    for _ in 0..9 {
        app.run("select.all", json!({})).unwrap();
        app.run("edit.duplicate", json!({})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    let instances = app.session.active().map_or(0, |st| st.selection.objects.len()) as u64;
    assert_eq!(instances, 1024);
    let mut p = harness(app, panel_and_bar);
    assert_eq!(linked_symbols(&mut p.app()), ["S", "T"]);
    let before = panel_and_bar_lookups();
    for _ in 0..10 {
        p.frame();
    }
    let lookups = panel_and_bar_lookups() - before;
    assert!(lookups <= instances, "10 idle frames looked up {lookups} nodes for {instances} selected instances");
    let check = |p: &mut Panel, want: &[&str], shared: Option<&str>, what: &str| {
        p.frame();
        let mut app = p.app();
        assert_eq!(linked_symbols(&mut app), want, "{what}");
        assert_eq!(walked_names(&app), want, "{what}: a walk of the selection agrees");
        assert_eq!(selected_shared_symbol(&mut app).as_deref(), shared, "{what}: the Control bar's symbol");
        assert_eq!(app.session.active().and_then(shared_symbol).as_deref(), shared, "{what}: a walk of the selection agrees");
    };
    check(&mut p, &["S", "T"], Some(""), "two symbols' instances");
    p.app().run("symbol.options", json!({"name": "S", "newName": "R"})).unwrap();
    check(&mut p, &["R", "T"], Some(""), "after a rename");
    p.app().run("edit.undo", json!({})).unwrap();
    check(&mut p, &["S", "T"], Some(""), "after Undo");
    let t = instance_of(&p.app(), "T").expect("a T instance");
    p.app().run("select.set", json!({"ids": [t.0]})).unwrap();
    check(&mut p, &["T"], Some("T"), "one T instance selected");
    p.app().run("symbol.options", json!({"name": "T", "newName": "U"})).unwrap();
    check(&mut p, &["U"], Some("U"), "the selected instance's symbol renamed");
    let group = p.app().run("object.group", json!({})).unwrap()["id"].clone();
    p.app().run("select.set", json!({"ids": [group]})).unwrap();
    check(&mut p, &["U"], None, "the instance in a selected group");
    p.app().run("select.none", json!({})).unwrap();
    check(&mut p, &[], None, "nothing selected");
}

/// The symbol of many selected instances that each draw a variant of it is found for the panel, and for the
/// Control bar, with one read of the document's symbols.
#[test]
fn the_symbol_of_many_changed_instances_is_found_with_one_read_of_the_symbols() {
    use vectorcraft_doc::{Symbol, SymbolVariant, symbols_read};
    const COUNT: usize = 100;
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let ids = session
        .edit("Symbols", |d, _| {
            let layer = d.layers[0].id;
            let art = Arc::new(Node::group(d.alloc_id(), vec![]));
            let mut ids = vec![];
            for i in 0..COUNT {
                let name = format!("Card {i}");
                d.symbols.push(Symbol { name: name.clone(), art: art.clone(), dynamic: true });
                d.set_symbol_variant(&name, Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
                let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Default::default() });
                ids.push(instance.id);
                d.insert(Some(layer), usize::MAX, instance)?;
            }
            // The base symbol is the last one, so that a search for it passes all the others.
            d.symbols.push(Symbol { name: "Card".into(), art, dynamic: true });
            Ok(ids)
        })
        .unwrap();
    let selected: Vec<u64> = ids.iter().map(|id| id.0).collect();
    session.execute("select.set", &json!({"ids": selected})).unwrap();
    let st = session.active().unwrap();
    let held = st.doc.symbols.len();
    let before = symbols_read();
    assert_eq!(symbol_names(&st.doc, &ids), ["Card"]);
    let read = symbols_read() - before;
    assert!(read <= held, "{read} symbols read for the panel, {held} in the document");
    let before = symbols_read();
    assert_eq!(shared_symbol(st).as_deref(), Some("Card"));
    let read = symbols_read() - before;
    assert!(read <= held, "{read} symbols read for the Control bar, {held} in the document");
}

/// The Control bar's symbol does not walk a selected group for its instances while no reader has
/// walked that document version, as a group never shows the symbol controls; instances alone
/// selected are walked once, and a version already walked keeps its answer.
#[test]
fn the_control_bar_walks_only_a_selection_of_instances() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    let inst = app.run("symbol.new", json!({"name": "S"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [inst]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    let before = scans();
    for _ in 0..3 {
        assert_eq!(selected_shared_symbol(&mut app), None, "a selected group");
    }
    assert_eq!(scans(), before, "a selected group is not walked");
    assert!(has_instances_selected(&mut app), "the panel's readers walk the group");
    let lookups = vectorcraft_doc::path_lookups();
    for _ in 0..3 {
        assert_eq!(selected_shared_symbol(&mut app), None, "a walked group");
    }
    let lookups = vectorcraft_doc::path_lookups() - lookups;
    assert!(lookups <= 1, "3 reads of a walked group's symbol looked up {lookups} nodes");
    assert_eq!(scans(), before + 1, "one walk for the group");
    app.run("select.set", json!({"ids": [inst]})).unwrap();
    for _ in 0..3 {
        assert_eq!(selected_shared_symbol(&mut app).as_deref(), Some("S"), "a selected instance");
    }
    assert_eq!(scans(), before + 2, "one walk for the instance");
}

/// The picture the panel's tile shows of an imported symbol frames the symbol's whole art.
#[test]
fn an_imported_symbols_thumbnail_frames_its_whole_art() {
    // The symbol of the SVG import tests: an orange 20 × 20 square from (0, 0) with a white dot.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><defs><symbol id="Star" data-name="Gold Star"><path d="M0 0H20V20H0Z" fill="#e0a000"/><circle cx="10" cy="10" r="4" fill="#fff"/></symbol></defs><use href="#Star" x="20" y="30"/></svg>"##;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("document.open", json!({"name": "star.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
    let name = symbols(&mut app).into_iter().next().expect("the imported symbol");
    let st = app.session.active().unwrap();
    let keys = document_symbols(&st.doc, st.revision);
    let key = keys.key(&name).expect("the symbol's thumbnail key");
    // The tile's picture, as the thumbnail store has the panel's picture source render it.
    let pictures = SymbolPictures { doc: &st.doc, keys: &keys, name: &name };
    let ThumbRender::Ready(thumb) = pictures.render(&SymbolThumb::Symbol { key }, &ThumbRequest::for_cell(40.0, 1.0)) else {
        panic!("the thumbnail renders at once")
    };
    // The art fills it, a few pixels from each edge: its top-left corner is orange too, not only
    // the quarter the 20 × 20 square around the origin would frame.
    let [w, h] = thumb.size;
    let orange = |x: usize, y: usize| {
        let [r, g, b, a] = thumb.pixels[y * w + x].to_array();
        a == 255 && r > 200 && (130..190).contains(&g) && b < 40
    };
    let (inset_x, inset_y) = (w * 3 / 40, h * 3 / 40);
    assert!(orange(inset_x, inset_y) && orange(w - 1 - inset_x, h - 1 - inset_y), "{w} × {h}");
}

/// A stored picture of a symbol holds the symbol's art and that of a symbol it nests, which its key counts by address,
/// after the keys of the document are gone: no other art gets one of the addresses.
#[test]
fn a_stored_symbol_picture_holds_the_art_its_key_counts() {
    use vectorcraft_doc::{Appearance, Symbol};
    let mut doc = Document::new(100.0, 100.0);
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    let dot = Arc::new(Node::path(doc.alloc_id(), shape, Appearance::default_art()));
    let nested = NodeKind::SymbolInstance { symbol: "Dot".into(), xf: craft_geom::Affine::IDENTITY };
    let badge = Arc::new(Node::new(doc.alloc_id(), nested));
    for (name, art) in [("Dot", &dot), ("Badge", &badge)] {
        doc.symbols.push(Symbol { name: name.into(), art: art.clone(), dynamic: false });
    }
    let keys = Thumbs::of(&doc);
    let thumb = SymbolThumb::Symbol { key: keys.key("Badge").expect("the symbol's key") };
    let request = ThumbRequest::for_cell(40.0, 1.0);
    let guard = SymbolPictures { doc: &doc, keys: &keys, name: "Badge" }.revision_guard(&thumb, &request);
    drop(keys);
    let held = [&badge, &dot].map(Arc::weak_count);
    drop(guard);
    let left = [&badge, &dot].map(Arc::weak_count);
    assert!(held[0] > left[0], "the symbol's art: {held:?}, {left:?}");
    assert!(held[1] > left[1], "the nested symbol's art: {held:?}, {left:?}");
}

/// Both pictures of a symbol become images in the pixels they were rendered into.
#[test]
fn a_symbols_pictures_are_handed_to_their_images_without_a_copy() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap();
    s.execute("symbol.new", &json!({"name": "Wide"})).unwrap();
    let doc = &*s.doc().unwrap().doc;
    let art = vectorcraft_effects::graphic_bounds(doc, "Wide").expect("the art's bounds");
    let pictures = SymbolPictures { doc, keys: &Thumbs::of(doc), name: "Wide" };
    for (what, key) in [
        ("the symbol", SymbolThumb::Symbol { key: 1 }),
        ("its art", SymbolThumb::Art { key: 1, w: 40, h: 30, art: [art.x0, art.y0, art.x1, art.y1].map(f64::to_bits) }),
    ] {
        crate::canvas::clear_handed_over();
        let ThumbRender::Ready(image) = pictures.render(&key, &ThumbRequest::for_cell(40.0, 1.0)) else { panic!("{what} renders at once") };
        crate::canvas::assert_handed_over(&image, what);
    }
}

/// The symbol in symbol editing mode, if any.
fn editing(app: &VectorcraftApp) -> Option<String> {
    app.session.active()?.doc.symbol_edit.as_ref().map(|e| e.symbol.clone())
}

/// `ui.panelView` sets the Symbols, Graphic Styles and Swatches panels' views as the view rows
/// of their panel menus do, and answers the current view without `view`. An unknown panel or
/// view, or a view of another panel, is an error and changes nothing.
#[test]
fn panel_view_sets_the_view_of_each_panel() {
    use super::super::{graphic_styles, swatches};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 100})).unwrap();
    for (i, name) in ["ant", "bee"].into_iter().enumerate() {
        app.run("shape.rectangle", json!({"x": 10.0 + 40.0 * i as f64, "y": 10, "width": 30, "height": 20})).unwrap();
        app.run("symbol.new", json!({"name": name})).unwrap();
    }
    assert_eq!(app.run("ui.panelView", json!({"panel": "symbols"})).unwrap(), json!({"panel": "symbols", "view": "thumbnail"}));
    assert_eq!(checked_view(&app), ["thumbnail"], "Thumbnail View by default");
    let r = app.run("ui.panelView", json!({"panel": "symbols", "view": "largeList"})).unwrap();
    assert_eq!(r, json!({"panel": "symbols", "view": "largeList"}));
    assert_eq!(checked_view(&app), ["largeList"], "the panel menu checks it");
    fire_menu_row(&mut app, "ui.panelView", Some(&json!({"panel": "symbols", "view": "smallList"})), Mods::NONE);
    assert_eq!(app.run("ui.panelView", json!({"panel": "symbols"})).unwrap()["view"], "smallList", "the menu row sets it too");
    for bad in [
        json!({"panel": "symbols", "view": "mediumThumb"}),
        json!({"panel": "symbols", "view": 3}),
        json!({"panel": "brushes", "view": "smallList"}),
        json!({"view": "largeList"}),
    ] {
        assert!(app.run("ui.panelView", bad.clone()).is_err(), "{bad}");
    }
    assert_eq!(app.ui.symbols_view, View::SmallList, "unchanged");
    let r = app.run("ui.panelView", json!({"panel": "graphicStyles", "view": "largeList"})).unwrap();
    assert_eq!(r, json!({"panel": "graphicStyles", "view": "largeList"}));
    assert_eq!(app.ui.graphic_styles_view, graphic_styles::View::LargeList);
    assert_eq!(app.run("ui.panelView", json!({"panel": "swatches"})).unwrap()["view"], "mediumThumb");
    app.run("ui.panelView", json!({"panel": "swatches", "view": "largeThumb"})).unwrap();
    assert!(app.run("ui.panelView", json!({"panel": "swatches", "view": "thumbnail"})).is_err());
    assert_eq!(app.ui.swatches_view, swatches::View::LargeThumb, "unchanged by the error");
    assert_eq!(app.ui.symbols_view, View::SmallList, "each panel keeps its own view");
}

/// The panel menu's Edit Symbol edits the selected instance's symbol, and with no instance
/// selected the symbol current in the panel.
#[test]
fn the_panel_menus_edit_symbol_edits_the_instances_symbol_or_the_panels() {
    let mut app = leaf_and_dot();
    fire_menu_row(&mut app, "symbol.edit", None, Mods::NONE);
    assert_eq!(editing(&app).as_deref(), Some("Dot"), "no instance selected: the panel's symbol");
    app.run("symbol.exitEditing", json!({})).unwrap();
    let leaf = instance_of(&app, "Leaf").expect("a Leaf instance");
    app.run("select.set", json!({"ids": [leaf.0]})).unwrap();
    fire_menu_row(&mut app, "symbol.edit", None, Mods::NONE);
    assert_eq!(editing(&app).as_deref(), Some("Leaf"), "the selected instance's symbol");
    assert_eq!(instance_of(&app, "Leaf"), Some(leaf), "the instance keeps its link");
}

/// Delete Symbol, from the panel's button or its menu, asks "Delete the selected symbol?" for a
/// symbol no instance uses, and the in-use question for one with instances, before changing
/// the document; No leaves it as it was and Yes deletes the symbol. Alt-click on the button
/// deletes an unused symbol without asking, and still asks for one with instances.
#[test]
fn delete_symbol_asks_first_and_alt_click_deletes_an_unused_symbol_at_once() {
    let mut p = panel(leaf_and_dot());
    let before = p.app().session.active().unwrap().doc.clone();
    let unchanged = |p: &Panel| Arc::ptr_eq(&before, &p.app().session.active().unwrap().doc);
    p.click("Delete Symbol");
    assert_eq!(delete_question(&p.app()), Some(false));
    assert!(unchanged(&p), "nothing changes while it asks");
    choose(&mut p.app(), PromptChoice::Cancel);
    assert_eq!(dialog_kind(&p.app()), None);
    assert!(unchanged(&p), "No changes nothing");
    fire_menu_row(&mut p.app(), ROW_DELETE, None, Mods::NONE);
    assert_eq!(delete_question(&p.app()), Some(false), "the menu row asks too");
    assert!(unchanged(&p));
    choose(&mut p.app(), PromptChoice::Proceed);
    assert_eq!(dialog_kind(&p.app()), None);
    assert_eq!(symbols(&mut p.app()), ["Leaf"], "Yes deletes it");
    // Alt-click on the button: an unused symbol goes without a question.
    p.app().run("edit.undo", json!({})).unwrap();
    p.app().run("symbol.setCurrent", json!({"name": "Dot"})).unwrap();
    p.click_with("Delete Symbol", Modifiers::ALT);
    assert_eq!(dialog_kind(&p.app()), None);
    assert_eq!(symbols(&mut p.app()), ["Leaf"]);
    // A symbol with an instance asks, with Alt held too, from the button and from the menu.
    p.app().run("symbol.setCurrent", json!({"name": "Leaf"})).unwrap();
    let before = p.app().session.active().unwrap().doc.clone();
    for alt in [Modifiers::NONE, Modifiers::ALT] {
        p.click_with("Delete Symbol", alt);
        assert_eq!(delete_question(&p.app()), Some(true), "{alt:?}");
        choose(&mut p.app(), PromptChoice::Cancel);
    }
    fire_menu_row(&mut p.app(), ROW_DELETE, None, Mods::NONE);
    assert_eq!(delete_question(&p.app()), Some(true));
    choose(&mut p.app(), PromptChoice::Cancel);
    assert!(Arc::ptr_eq(&before, &p.app().session.active().unwrap().doc), "Cancel changes nothing");
    assert_eq!(art(&p.app(), "Leaf"), (1, 0));
}

/// The in-use question: Expand Instances deletes the symbol and turns its instance into
/// ordinary art, Delete Instances deletes the symbol and its instance, each in one undo step.
#[test]
fn the_in_use_question_expands_or_deletes_the_instances() {
    for (choice, left) in [(PromptChoice::Proceed, (0, 1)), (PromptChoice::Alternate, (0, 0))] {
        let mut app = windowed(leaf_and_dot());
        symbol_delete::ask(&mut app, "Leaf", false);
        assert_eq!(delete_question(&app), Some(true));
        choose(&mut app, choice);
        assert_eq!(dialog_kind(&app), None);
        assert_eq!(symbols(&mut app), ["Dot"], "{choice:?}");
        assert_eq!(art(&app, "Leaf"), left, "{choice:?}");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!((symbols(&mut app), art(&app, "Leaf")), (vec!["Leaf".to_string(), "Dot".to_string()], (1, 0)), "one undo step");
    }
}

/// A symbol placed only in the art of another symbol gets the in-use question too, since deleting it
/// changes that art.
#[test]
fn a_symbol_used_only_inside_another_symbol_gets_the_in_use_question() {
    for (choice, paths) in [(PromptChoice::Proceed, 1), (PromptChoice::Alternate, 0)] {
        let mut app = windowed(leaf_and_dot());
        let leaf = instance_of(&app, "Leaf").unwrap();
        app.run("symbol.new", json!({"name": "Tree", "ids": [leaf.0]})).unwrap();
        assert_eq!(art(&app, "Leaf"), (0, 0), "no layer places Leaf");
        symbol_delete::ask(&mut app, "Leaf", true);
        assert_eq!(delete_question(&app), Some(true), "Alt asks as well");
        choose(&mut app, choice);
        assert_eq!(symbols(&mut app), ["Dot", "Tree"], "{choice:?}");
        let mut left = 0;
        app.session.active().unwrap().doc.symbol("Tree").unwrap().art.walk(&mut |n| left += usize::from(matches!(n.kind, NodeKind::Path { .. })));
        assert_eq!(left, paths, "{choice:?}");
    }
}

/// A question asked in one document deletes nothing once another is active, and Yes for a
/// symbol that has gained an instance since asks the in-use question instead.
#[test]
fn a_stale_delete_symbol_question_deletes_nothing() {
    let mut app = windowed(leaf_and_dot());
    symbol_delete::ask(&mut app, "Dot", false);
    assert_eq!(delete_question(&app), Some(false));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    app.run("symbol.new", json!({"name": "Dot"})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    choose(&mut app, PromptChoice::Proceed);
    assert_eq!(dialog_kind(&app), None);
    assert_eq!(symbols(&mut app), ["Dot"], "the other document keeps its symbol");
    // Back in the first document: Dot gains an instance while the question is open.
    app.run("document.activate", json!({"index": 0})).unwrap();
    symbol_delete::ask(&mut app, "Dot", false);
    assert_eq!(delete_question(&app), Some(false));
    app.run("symbol.place", json!({"name": "Dot"})).unwrap();
    choose(&mut app, PromptChoice::Proceed);
    assert_eq!(delete_question(&app), Some(true));
    assert_eq!(symbols(&mut app), ["Leaf", "Dot"]);
    assert_eq!(art(&app, "Dot"), (1, 0));
}

fn refuses_symbol_approval_after_revert(name: &str, choice: PromptChoice, after_fresh_approval: (usize, usize)) {
    let mut app = windowed(leaf_and_dot());
    let file = std::env::temp_dir().join(format!("vectorcraft-symbol-delete-{name}-{choice:?}-{}.vectorcraft", std::process::id()));
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
    app.run("file.saveAs", json!({"path": file.to_string_lossy()})).unwrap();
    let leaf = instance_of(&app, "Leaf").unwrap();
    let st = app.session.active().unwrap();
    let (uid, reverts) = (st.uid, st.reverts);

    app.run("symbol.place", json!({"name": "Leaf"})).unwrap();
    assert_eq!(art(&app, "Leaf"), (2, 0));
    symbol_delete::ask(&mut app, name, false);
    assert_eq!(delete_question(&app), Some(name == "Leaf"));
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let _ = std::fs::remove_file(file);
    let st = app.session.active().unwrap();
    assert_eq!((st.uid, st.reverts), (uid, reverts + 1));
    assert_eq!(instance_of(&app, "Leaf"), Some(leaf));
    assert_eq!(art(&app, "Leaf"), (1, 0));
    let undo = st.history.undo.len();

    choose(&mut app, choice);
    assert_eq!(symbols(&mut app), ["Leaf", "Dot"], "an old approval keeps the restored symbols");
    assert_eq!(art(&app, "Leaf"), (1, 0), "the restored instance stays unmodified");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert_eq!(app.ui.status, "The document was reverted. Reopen this dialog to continue.");

    symbol_delete::ask(&mut app, name, false);
    choose(&mut app, choice);
    assert!(!symbols(&mut app).iter().any(|symbol| symbol == name));
    assert_eq!(art(&app, "Leaf"), after_fresh_approval);
}

#[test]
fn old_delete_symbol_yes_keeps_the_symbol_restored_by_revert() {
    refuses_symbol_approval_after_revert("Dot", PromptChoice::Proceed, (1, 0));
}

#[test]
fn old_expand_instances_keeps_the_instance_restored_by_revert() {
    refuses_symbol_approval_after_revert("Leaf", PromptChoice::Proceed, (0, 1));
}

#[test]
fn old_delete_instances_keeps_the_instance_restored_by_revert() {
    refuses_symbol_approval_after_revert("Leaf", PromptChoice::Alternate, (0, 0));
}

/// The panel menu's Reset Transformation and the Control bar's Reset are enabled only while a
/// selected instance's scale, rotation or shear differs from its symbol's, and give the
/// instance its symbol's again.
#[test]
fn reset_transformation_is_enabled_for_a_transformed_instance_and_resets_it() {
    let mut app = leaf_and_dot();
    let leaf = instance_of(&app, "Leaf").expect("a Leaf instance");
    app.run("select.set", json!({"ids": [leaf.0]})).unwrap();
    let xf = |app: &VectorcraftApp| match app.session.active().unwrap().doc.node(leaf).map(|n| &n.kind) {
        Some(NodeKind::SymbolInstance { xf, .. }) => *xf,
        _ => panic!("the Leaf instance"),
    };
    let master = xf(&app);
    let row_enabled = |app: &VectorcraftApp| menu_row(app, "symbol.instance.resetTransform", None).1;
    // At its symbol's scale the menu row is disabled.
    assert!(!row_enabled(&app), "the row is disabled at the symbol's scale");
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    assert!(row_enabled(&app), "a turned instance enables it");
    fire_menu_row(&mut app, "symbol.instance.resetTransform", None, Mods::NONE);
    let close = |a: craft_geom::Affine, b: craft_geom::Affine| a.as_coeffs().iter().zip(b.as_coeffs()).all(|(x, y)| (x - y).abs() < 1e-9);
    assert!(close(xf(&app), master), "the menu row resets the instance: {:?} vs {master:?}", xf(&app));
    // The Control bar's Reset.
    let mut p = harness(app, symbol_bar);
    assert!(!p.enabled("Reset"), "Reset is disabled at the symbol's scale");
    let before = p.app().session.active().unwrap().doc.clone();
    p.click("Reset");
    assert!(Arc::ptr_eq(&before, &p.app().session.active().unwrap().doc), "a click on the disabled Reset changes nothing");
    p.app().run("object.scale", json!({"sx": 150, "sy": 50})).unwrap();
    p.frame();
    assert!(p.enabled("Reset"));
    p.click("Reset");
    assert!(close(xf(&p.app()), master), "the Control bar's Reset resets the instance: {:?} vs {master:?}", xf(&p.app()));
}

#[test]
fn symbol_bar_reset_names_its_shortcut_in_the_hover_text() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = leaf_and_dot();
    let leaf = instance_of(&app, "Leaf").expect("a Leaf instance");
    app.run("select.set", json!({"ids": [leaf.0]})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    let mut panel = harness(app, symbol_bar);
    panel.app().run("shortcuts.set", json!({"id": "symbol.instance.resetTransform", "shortcut": "Shift+F11", "force": true})).unwrap();
    panel.hover("Reset");
    panel.advance(2.0);
    panel.frame();
    panel.frame();
    let named = crate::keymap::with_keys("Reset Transformation", &[craft::keymap::Chord::parse("Shift+F11").unwrap()]);
    assert_eq!(panel.painted(&named).len(), 1, "{:?}", panel.texts());
}

/// The Control bar's Edit Symbol names the shortcut of its command in its hover text, and names none while a symbol
/// nested in a dynamic instance is selected, which the shortcut does not edit.
#[test]
fn edit_symbol_names_its_shortcut_in_the_hover_text() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = leaf_and_dot();
    let leaf = instance_of(&app, "Leaf").expect("a Leaf instance");
    let rect = app.run("shape.rectangle", json!({"x": 60, "y": 10, "width": 30, "height": 30})).unwrap()["id"].clone();
    let card = app.run("symbol.new", json!({"name": "Card", "ids": [leaf.0, rect], "type": "dynamic"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [card]})).unwrap();
    let mut p = harness(app, symbol_bar);
    p.app().run("shortcuts.set", json!({"id": "symbol.edit", "shortcut": "Shift+F11", "force": true})).unwrap();
    let named = crate::keymap::with_keys("Edit Symbol", &[craft::keymap::Chord::parse("Shift+F11").unwrap()]);
    for (part, wanted) in [(false, [1, 0]), (true, [0, 1])] {
        if part {
            p.app().run("symbol.instance.selectPart", json!({"id": card, "path": [0]})).unwrap();
            p.frame();
        }
        p.hover("Edit Symbol");
        p.advance(2.0);
        p.frame();
        p.frame();
        assert_eq!([named.as_str(), "Edit Symbol"].map(|text| p.painted(text).len()), wanted, "a nested part {part}: {:?}", p.texts());
    }
}

/// While a symbol nested in a dynamic instance's art is selected, the Control bar's Replace shows
/// it and replaces it for that instance alone, as the panel menu's Replace Symbol does. The changed
/// instance counts as one of its own symbol: the panel and the Replace menu list no other symbol,
/// and Reset Symbol Instance is enabled.
#[test]
fn replace_acts_on_a_nested_symbol_selected_in_a_dynamic_instance() {
    use craft::ui::contract::Role;
    let mut app = leaf_and_dot();
    let leaf = instance_of(&app, "Leaf").expect("a Leaf instance");
    let rect = app.run("shape.rectangle", json!({"x": 60, "y": 10, "width": 30, "height": 30})).unwrap()["id"].clone();
    let card = app.run("symbol.new", json!({"name": "Card", "ids": [leaf.0, rect], "type": "dynamic"})).unwrap()["id"].clone();
    let instance = NodeId(card.as_u64().unwrap());
    app.run("symbol.instance.selectPart", json!({"id": card, "path": [0]})).unwrap();
    assert!(!menu_row(&app, "symbol.instance.reset", None).1, "nothing to reset yet");
    let mut p = harness(app, symbol_bar);
    assert_eq!(p.value_role("Replace:", Role::COMBO_BOX).as_deref(), Some("Leaf"), "the nested symbol");
    p.click("Replace:");
    p.click("Dot");
    assert_eq!(p.value_role("Replace:", Role::COMBO_BOX).as_deref(), Some("Dot"), "the replacement");
    let nested = |app: &VectorcraftApp| {
        let doc = &app.session.active().unwrap().doc;
        let Some(NodeKind::SymbolInstance { symbol, .. }) = doc.node(instance).map(|n| &n.kind) else { panic!("the Card instance") };
        let art = &doc.symbols.iter().find(|s| s.name == *symbol).unwrap().art;
        let nested = match &art.children().unwrap()[0].kind {
            NodeKind::SymbolInstance { symbol, .. } => symbol.clone(),
            _ => panic!("a nested instance"),
        };
        (doc.base_symbol(symbol).to_string(), nested)
    };
    assert_eq!(nested(&p.app()), ("Card".to_string(), "Dot".to_string()));
    let mut app = p.app();
    assert_eq!(symbols(&mut app), ["Leaf", "Dot", "Card"]);
    assert_eq!(linked_symbols(&mut app), ["Card"]);
    app.run("symbol.setCurrent", json!({"name": "Leaf"})).unwrap();
    fire_menu_row(&mut app, "symbol.replace", None, Mods::NONE);
    assert_eq!(nested(&app), ("Card".to_string(), "Leaf".to_string()), "the menu's Replace Symbol");
    app.run("symbol.replace", json!({"name": "Dot"})).unwrap();
    app.run("select.set", json!({"ids": [card]})).unwrap();
    fire_menu_row(&mut app, "symbol.instance.reset", None, Mods::NONE);
    assert_eq!(nested(&app), ("Card".to_string(), "Leaf".to_string()), "Reset brings the nested symbol back");
}

/// The current symbol as `symbol.list` answers it, read by running the command.
fn listed_current(app: &mut VectorcraftApp) -> Option<String> {
    app.run("symbol.list", json!({})).ok().and_then(|v| v["current"].as_str().map(str::to_string))
}

fn store_current(app: &mut VectorcraftApp, v: Value) {
    Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).unknown.insert("currentSymbol".into(), v);
}

/// The panel's current symbol is the one `symbol.list` answers: with no document, with no
/// symbols, with several symbols, with an instance of another symbol selected, and with a
/// stored name no symbol has.
#[test]
fn current_is_the_current_symbol_list_answers() {
    fn check(app: &mut VectorcraftApp, want: Option<&str>, case: &str) {
        let read = current(app);
        assert_eq!(read.as_deref(), want, "{case}");
        assert_eq!(read, listed_current(app), "{case}: symbol.list");
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    check(&mut app, None, "no document");
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    check(&mut app, None, "a document without symbols");
    for (name, x) in [("Leaf", 10), ("Dot", 80), ("Star", 150)] {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 30})).unwrap();
        app.run("symbol.new", json!({"name": name})).unwrap();
    }
    check(&mut app, Some("Star"), "several symbols, the newest current");
    app.run("symbol.setCurrent", json!({"name": "Leaf"})).unwrap();
    check(&mut app, Some("Leaf"), "the first symbol made current");
    let dot = instance_of(&app, "Dot").expect("a Dot instance");
    app.run("select.set", json!({"ids": [dot.0]})).unwrap();
    check(&mut app, Some("Leaf"), "an instance of Dot selected");
    app.run("symbol.setCurrent", json!({"name": "Dot"})).unwrap();
    check(&mut app, Some("Dot"), "a symbol that is not first");
    store_current(&mut app, json!("Gone"));
    check(&mut app, Some("Leaf"), "a stored name no symbol has");
    store_current(&mut app, json!(7));
    check(&mut app, Some("Leaf"), "a stored value that is not a name");
}

/// Idle frames of the panel and of its menu run no command (`symbol.list` included), so
/// they leave `run_count`, which the native menus watch, as it was.
#[test]
fn idle_frames_of_the_panel_and_its_menu_run_no_command() {
    let mut p = harness(leaf_and_dot(), panel_and_menu);
    let commands = p.app().run_count;
    p.frame();
    p.frame();
    assert_eq!(p.app().run_count, commands, "the panel and its menu");
    assert_eq!(current(&p.app()).as_deref(), Some("Dot"));
}

/// A symbol dragged from one document's panel and dropped on New Symbol after another document
/// with a symbol of the same name became active is duplicated in neither document.
#[test]
fn a_symbol_dragged_from_another_document_is_not_duplicated() {
    let mut p = harness(leaf_and_dot(), second_document_mid_drag);
    p.drag("Leaf", "New Symbol", Modifiers::NONE);
    let mut app = p.app();
    assert_eq!(symbols(&mut app), ["Leaf"], "no copy in the active document");
    assert_eq!(dialog_kind(&app), None);
    assert!(app.session.set_active(0));
    assert_eq!(symbols(&mut app), ["Leaf", "Dot"], "no copy in the first document");
}

/// In a list F2 renames a symbol in its row as one undo step; its instance follows, and it stays the current symbol.
#[test]
fn f2_in_a_list_renames_the_symbol_in_its_row() {
    for view in ["smallList", "largeList"] {
        let mut p = clicked_b(view);
        let undo = undo_len(&p.app());
        p.key(Key::F2, Modifiers::NONE);
        p.type_text("Leaf");
        assert!(p.shows_value("Leaf"), "{view}: the rename field is open in the row");
        p.key(Key::Enter, Modifiers::NONE);
        let mut app = p.app();
        assert_eq!(symbols(&mut app), ["A", "Leaf", "C"], "{view}");
        assert_eq!(undo_len(&app), undo + 1, "{view}: one undo step");
        assert_eq!(current(&app).as_deref(), Some("Leaf"), "{view}");
        assert!(instance_of(&app, "Leaf").is_some(), "{view}: the instance follows the name");
        assert_eq!(dialog_kind(&app), None, "{view}: no dialog opens");
    }
}

/// Renaming one of several picked symbols, in its row or in Symbol Options, keeps them all picked, the renamed one by its
/// new name. The picks of another document stay as they are.
#[test]
fn a_renamed_symbol_stays_picked() {
    for view in VIEWS {
        let mut app = picked_doc();
        app.run("ui.panelView", json!({"panel": "symbols", "view": view})).unwrap();
        let mut p = panel(app);
        p.click_with("B", Modifiers::COMMAND);
        assert_eq!(marked(&p.app()), ["A", "C", "B"], "{view}");
        p.key(Key::F2, Modifiers::NONE);
        if view == "thumbnail" {
            set_field(&p.app(), "name", json!("Leaf"));
            ok(&mut p.app());
        } else {
            p.type_text("Leaf");
            p.key(Key::Enter, Modifiers::NONE);
        }
        assert_eq!(marked(&p.app()), ["A", "C", "Leaf"], "{view}");
    }

    let mut app = picked_doc();
    let picks = app.ui.symbol_picks.clone();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    renamed(&mut app, "A", "Leaf");
    assert_eq!(app.ui.symbol_picks, picks, "the picks belong to the first document");
}

/// In Thumbnail View F2 opens the Symbol Options of the symbol with the keyboard cursor, and no field in the tile. Its
/// OK renames the symbol.
#[test]
fn f2_in_thumbnail_view_opens_the_symbol_options_of_the_symbol_at_the_cursor() {
    for (arrow, at_cursor, renamed) in [(false, "B", ["A", "Leaf", "C"]), (true, "C", ["A", "B", "Leaf"])] {
        let mut p = clicked_b("thumbnail");
        if arrow {
            p.key(Key::ArrowRight, Modifiers::NONE);
        }
        let undo = undo_len(&p.app());
        p.key(Key::F2, Modifiers::NONE);
        assert!(!p.shows_value(at_cursor), "no field opens in the tile of {at_cursor}");
        let mut app = p.app();
        assert_eq!(dialog_kind(&app).as_deref(), Some(symbol_options::KIND));
        assert_eq!(field(&app, "name"), json!(at_cursor));
        assert_eq!(undo_len(&app), undo, "opening the dialog records no undo step");
        set_field(&app, "name", json!("Leaf"));
        ok(&mut app);
        assert_eq!(symbols(&mut app), renamed);
        assert_eq!(undo_len(&app), undo + 1, "one undo step");
    }
}

/// Both symbol previews put white beneath translucent inks, as the page does.
/// Includes the first CMYK render's display conversion table setup.
#[test]
fn symbol_previews_put_paper_beneath_translucent_inks() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, ColorMode, Symbol};
    let mut mismatches = Vec::new();
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        for opacity in [1.0, 0.5] {
            let mut page = Document::new_with_mode(20.0, 20.0, mode);
            let bounds = craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0);
            let mut art = Node::path(
                page.alloc_id(),
                craft_geom::shapes::rectangle(bounds),
                Appearance::basic(Paint::solid(Color::gray(0.9)), Paint::None, 0.0),
            );
            art.opacity = opacity;
            page.symbols.push(Symbol { name: "Plain".into(), art: Arc::new(art.clone()), dynamic: false });
            page.insert(Some(page.layers[0].id), 0, art).unwrap();
            let want = vectorcraft_render::Renderer::new().render_region(&page, bounds, 1.0, true).pixel(10, 10);
            let mut r = vectorcraft_render::Renderer::new();
            let thumb = render_thumb(&mut r, &page, "Plain", 20).unwrap();
            let mapped = render_art(&mut r, &page, "Plain", bounds, (20, 20)).unwrap();
            if thumb.pixels[0].to_ne_bytes() != [255; 4] {
                mismatches.push(format!("thumbnail margin, {mode:?}, opacity={opacity}: missing white paper"));
            }
            for (name, img) in [("thumbnail", thumb), ("mapped", mapped)] {
                let got = img.pixels[10 * 20 + 10].to_ne_bytes();
                if !got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1) {
                    mismatches.push(format!("{name}, {mode:?}, opacity={opacity}: {got:?} vs {want:?}"));
                }
            }
            for (name, missing) in [
                ("missing thumbnail", render_thumb(&mut r, &page, "Missing", 20).unwrap()),
                ("missing mapped art", render_art(&mut r, &page, "Missing", bounds, (20, 20)).unwrap()),
            ] {
                if missing.pixels[10 * 20 + 10].to_ne_bytes() != [255; 4] {
                    mismatches.push(format!("{name}, {mode:?}: missing art should leave only paper"));
                }
            }
            assert!(render_art(&mut r, &page, "Plain", craft_geom::Rect::ZERO, (20, 20)).is_none(), "empty bounds have no preview");
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
