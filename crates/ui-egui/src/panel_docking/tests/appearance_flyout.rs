//! The Appearance panel in the icon column's flyout: its swatches open their swatch pickers on a type object.

use vectorcraft_doc::{AppearanceItem, NodeId, NodeKind};

use super::*;

/// The color of a swatch the tests add, picked from the swatch pickers.
const PICK: &str = "#2979ff";

/// Where a swatch's paint shows in the type object: its own fill, its own stroke or its characters' fill.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Fill,
    Stroke,
    Characters,
}

impl Harness {
    /// A type object with its own fill and stroke, selected, with the Appearance panel open in its icon column's
    /// flyout and the stroke row highlighted.
    fn type_in_appearance_flyout() -> (Self, NodeId) {
        let mut h = Self::new();
        h.app.run("file.new", json!({"width": 400, "height": 300, "colorMode": "rgb"})).unwrap();
        let id = h.app.run("text.create", json!({"x": 40, "y": 80, "text": "Type"})).unwrap()["id"].as_u64().expect("the text's id");
        h.app.run("select.set", json!({"ids": [id]})).unwrap();
        h.app.run("appearance.addFill", json!({})).unwrap();
        h.app.run("appearance.addStroke", json!({})).unwrap();
        h.app.run("swatch.new", json!({"name": "Picked blue", "color": PICK})).unwrap();
        let stroke = node(&h.app, NodeId(id)).appearance.items.iter().rposition(|it| !it.is_fill()).expect("the object's stroke");
        crate::panels::appearance::select_row(&mut h.app, crate::panels::appearance::Sel::Item(stroke));
        h.app.run("window.panel", json!({"panel": "appearance"})).unwrap();
        h.frames(3);
        assert_eq!(h.app.ui.open_panel.as_deref(), Some("appearance"), "the Appearance panel opens in its icon column's flyout");
        (h, NodeId(id))
    }

    /// The center of the node labeled `label` in the last frame.
    fn center_of(&self, label: &str) -> Option<Pos2> {
        self.labeled(label).map(|rect| rect.center())
    }
}

/// The text node `id` of the active document.
fn node(app: &VectorcraftApp, id: NodeId) -> vectorcraft_doc::Node {
    app.session.active().expect("a document").doc.node(id).expect("the text").clone()
}

/// The color `row` of text `id` paints with, as hex.
fn row_color(app: &VectorcraftApp, id: NodeId, row: Row) -> Option<String> {
    let node = node(app, id);
    let item = |fill: bool| node.appearance.items.iter().rev().find(|it| it.is_fill() == fill).map(AppearanceItem::paint).cloned();
    let paint = match row {
        Row::Fill => item(true),
        Row::Stroke => item(false),
        Row::Characters => match &node.kind {
            NodeKind::Text(text) => text.runs.first().map(|run| run.style.fill.clone()),
            _ => None,
        },
    };
    paint.and_then(|p| p.color().map(|c| c.to_hex()))
}

/// In the Appearance panel's flyout, a click on a type object's Fill, Stroke or Characters fill swatch opens its swatch
/// picker with the stroke row highlighted, and a swatch picked from it paints that row alone and closes the picker
/// while the flyout stays open.
#[test]
fn a_flyout_appearance_panels_swatches_open_their_pickers_on_a_type_object() {
    const ROWS: [Row; 3] = [Row::Fill, Row::Stroke, Row::Characters];
    for (swatch, row) in [("Stroke swatch", Row::Stroke), ("Characters fill swatch", Row::Characters), ("Fill swatch", Row::Fill)] {
        let (mut h, id) = Harness::type_in_appearance_flyout();
        let before = ROWS.map(|r| row_color(&h.app, id, r));
        assert_ne!(row_color(&h.app, id, row).as_deref(), Some(PICK), "{swatch}: the row starts in another color");
        let at = h.center_of(swatch).unwrap_or_else(|| panic!("the flyout shows the {swatch}"));
        h.click(at);
        h.frames(2);
        assert!(h.app.ui.appearance_panel.swatches_for.is_some(), "{swatch} opens its swatch picker");
        let chip = h.center_of("Picked blue").unwrap_or_else(|| panic!("{swatch}'s picker shows the document's swatches"));
        assert_eq!(h.app.ui.open_panel.as_deref(), Some("appearance"), "{swatch}: the flyout stays open with its picker");
        h.click(chip);
        h.frames(2);
        assert_eq!(row_color(&h.app, id, row).as_deref(), Some(PICK), "{swatch}: the pick paints its row");
        for (other, was) in ROWS.into_iter().zip(before) {
            if other != row {
                assert_eq!(row_color(&h.app, id, other), was, "{swatch}: the pick leaves the {other:?} row as it was");
            }
        }
        assert!(h.app.ui.appearance_panel.swatches_for.is_none(), "{swatch}: the pick closes the picker");
        assert_eq!(h.app.ui.open_panel.as_deref(), Some("appearance"), "{swatch}: the flyout stays open after the pick");
    }
}
