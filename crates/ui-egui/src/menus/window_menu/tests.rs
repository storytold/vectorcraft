use std::collections::{HashMap, HashSet};

use craft::keymap::CommandRef;

use super::*;
use crate::VectorcraftApp;
use crate::i18n::{Lang, set_current};

/// The Window menu's rows in one layout.
fn window(one_list: bool) -> Vec<Node> {
    rows(&Listed { panels_in_one_list: one_list, ..Listed::default() })
}

/// The labels of `nodes`, with `None` for a separator.
fn labels(nodes: &[Node]) -> Vec<Option<&str>> {
    nodes
        .iter()
        .map(|node| match node {
            Node::Item(item) => Some(item.label.as_str()),
            Node::Submenu { label, .. } | Node::Heading(label) => Some(label.as_str()),
            _ => None,
        })
        .collect()
}

/// The labels of the submenu `label` of `nodes`, without its separators.
fn submenu<'a>(nodes: &'a [Node], label: &str) -> Vec<&'a str> {
    nodes
        .iter()
        .find_map(|node| match node {
            Node::Submenu { label: name, children, .. } if name == label => Some(labels(children).into_iter().flatten().collect()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no submenu {label}"))
}

/// The menu path of each command row, by the command and its params.
fn paths(nodes: &[Node]) -> HashMap<String, Vec<String>> {
    fn walk(nodes: &[Node], path: &mut Vec<String>, out: &mut HashMap<String, Vec<String>>) {
        for node in nodes {
            match node {
                Node::Item(item) => {
                    let held = out.insert(item.command.key(), path.clone());
                    assert!(held.is_none(), "{} is listed twice", item.command.key());
                }
                Node::Submenu { label, children, .. } => {
                    path.push(label.to_string());
                    walk(children, path, out);
                    path.pop();
                }
                _ => {}
            }
        }
    }
    let mut out = HashMap::new();
    walk(nodes, &mut vec![], &mut out);
    out
}

/// A new panel has to choose its place in the Window menu.
#[test]
fn every_panel_has_a_place() {
    let missing: Vec<_> = crate::state::all_panels().filter(|(id, _)| place(id).is_none()).collect();
    assert!(missing.is_empty(), "add an arm to `place` for {missing:?}");
    assert_eq!(place("no such panel"), None);
}

#[test]
fn parametric_panel_follows_the_preference_in_both_window_layouts() {
    set_current(Lang::EN);
    for panels_in_one_list in [false, true] {
        for parametric_relations in [false, true] {
            let menu = rows(&Listed { panels_in_one_list, parametric_relations, ..Listed::default() });
            let at_top = labels(&menu).contains(&Some("Parametric Relations"));
            assert_eq!(at_top, panels_in_one_list && parametric_relations);
            if !panels_in_one_list {
                assert_eq!(submenu(&menu, OBJECT_TOOLS).contains(&"Parametric Relations"), parametric_relations);
            }
        }
    }
}

#[test]
fn unlisted_panels_have_no_window_panel_row_in_either_layout() {
    set_current(Lang::EN);
    let unlisted: HashSet<_> = crate::state::all_panels().map(|(id, _)| id).filter(|id| place(id) == Some(Place::Unlisted)).collect();
    assert!(!unlisted.is_empty(), "at least one panel is unlisted");

    for one_list in [false, true] {
        for key in paths(&window(one_list)).into_keys().filter(|key| key.starts_with("window.panel ")) {
            let command = CommandRef::parse_key(&key).expect("a Window panel command key");
            let panel = command.params["panel"].as_str().expect("the panel ID");
            assert!(!unlisted.contains(panel), "{panel} appears in Window with one_list={one_list}");
        }
    }
}

#[test]
fn the_specialized_panels_the_bars_and_the_libraries_are_in_submenus() {
    set_current(Lang::EN);
    let menu = window(false);
    assert_eq!(submenu(&menu, "Color Tools"), ["Color Guide", "Color Themes", "Color Wheel", "Swatch Strip"]);
    assert_eq!(submenu(&menu, "Object Tools"), ["Blend", "Path Length", "Pattern Options", "Repeater"]);
    assert_eq!(submenu(&menu, "Images"), ["Concept to Vector", "Image Trace", "Mockup"]);
    assert_eq!(submenu(&menu, "Output"), ["Asset Export", "Document Info", "Flattener Preview", "Production Preflight", "Separations Preview"]);
    assert_eq!(submenu(&menu, "Web and Scripting"), ["CSS Properties", "Script Console", "SVG Interactivity", "SVG Source", "Variables"]);
    assert_eq!(submenu(&menu, "Artwork Libraries"), ["Brush Libraries", "Graphic Style Libraries", "Swatch Libraries", "Symbol Libraries"]);
    assert_eq!(
        submenu(&menu, "Type"),
        ["Character", "Character Styles", "Fonts", "Glyphs", "OpenType", "Paragraph", "Paragraph Styles", "Retype", "Tabs"]
    );
    assert!(submenu(&menu, "Toolbars").starts_with(&["Document Bar", "Status Bar", "Help Bar", "Contextual Task Bar", "Quick Pen Toolbar"]));
    let top = labels(&menu);
    for moved in ["Color Guide", "Blend", "Mockup", "Asset Export", "Variables", "Fonts", "Document Bar", "Brush Libraries"] {
        assert!(!top.contains(&Some(moved)), "{moved} is in a submenu only");
    }
    for kept in ["Layers", "Links", "Swatches", "Control", "Tools", "Plug-ins"] {
        assert!(top.contains(&Some(kept)), "{kept} stays at the top level");
    }
}

/// The other layout lists the panels, bars and libraries at the top level, with the type panels in their submenu.
#[test]
fn one_list_has_every_panel_bar_and_library_at_the_top_level() {
    set_current(Lang::EN);
    let menu = window(true);
    let top = labels(&menu);
    let bars = ["Control", "Document Bar", "Status Bar", "Help Bar", "Contextual Task Bar", "Quick Pen Toolbar", "Tools", "Toolbars"].map(Some);
    assert!(top.windows(bars.len()).any(|rows| rows == bars), "{top:?}");
    let libraries = [None, Some("Brush Libraries"), Some("Graphic Style Libraries"), Some("Swatch Libraries"), Some("Symbol Libraries"), None];
    assert!(top.windows(libraries.len()).any(|rows| rows == libraries), "{top:?}");
    for label in ["Layers", "Color Guide", "Blend", "Mockup", "Asset Export", "Variables", "Fonts", "Retype"] {
        assert!(top.contains(&Some(label)), "{label}");
    }
    assert_eq!(submenu(&menu, "Type"), ["Character", "Character Styles", "Glyphs", "OpenType", "Paragraph", "Paragraph Styles", "Tabs"]);
    for group in ["Color Tools", "Object Tools", "Images", "Output", "Web and Scripting", "Artwork Libraries"] {
        assert!(!top.contains(&Some(group)), "{group}");
    }
}

/// The layouts differ in the paths alone: each lists the same commands once, and the row that switches between them is
/// the last one at the top level, in a section of its own.
#[test]
fn both_layouts_hold_the_same_commands_and_end_with_the_switch() {
    let (grouped, listed) = (window(false), window(true));
    let keys = |nodes: &[Node]| paths(nodes).into_keys().collect::<HashSet<_>>();
    assert_eq!(keys(&grouped), keys(&listed));
    for menu in [&grouped, &listed] {
        let [.., before, last] = menu.as_slice() else { panic!("two rows") };
        assert!(matches!(before, Node::Separator));
        assert!(matches!(last, Node::Item(item) if item.command.id == ONE_LIST && item.label == "Show All Panels in One List"));
    }
}

/// The menu item and the checkbox in Preferences turn the same setting: each shows the other's change, the menu has the
/// new layout when it is built next, and neither is an edit of the document.
#[test]
fn the_menu_item_and_the_preference_change_the_layout() {
    set_current(Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    let grouped = |app: &mut VectorcraftApp| {
        crate::menus::model::refresh(app, &ctx);
        let menu = app.menus.bar.menus.iter().find(|menu| menu.title == "Window").unwrap();
        labels(&menu.children).contains(&Some("Color Tools"))
    };
    let checked = |app: &VectorcraftApp| crate::menus::checked(app, ONE_LIST, &json!({}));
    assert!(grouped(&mut app), "off by default");
    assert_eq!(checked(&app), Some(false));
    crate::prefs_dialog::open(&mut app, None);
    assert_eq!(app.run(ONE_LIST, json!({})), Ok(json!(true)));
    assert_eq!(crate::prefs_dialog::fields(&app).unwrap()["windowPanelsInOneList"], json!(true), "the checkbox shows it");
    assert_eq!(checked(&app), Some(true));
    assert!(!grouped(&mut app));
    app.run("prefs.set", json!({"key": "windowPanelsInOneList", "value": false})).unwrap();
    assert_eq!(checked(&app), Some(false), "the item shows the preference");
    assert!(grouped(&mut app));
    let doc = app.session.active().unwrap();
    assert!(doc.history.undo.is_empty() && !doc.is_dirty(), "a preference is no edit of the document");
}
