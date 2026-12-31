//! The Repeater panel's source artwork: the list, and the buttons that add, replace, remove and move its entries.

use std::borrow::Cow;
use std::sync::Arc;

use craft::behavior::{Selection, keyed};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, CollectionEvent, Entry, SelectMode, Show as _, ShowCollection as _, ShowContainer as _};
use craft::ui::display::Text;
use craft::ui::layout_components::Row;
use craft::ui::list::ThumbAspect;
use craft::ui::pickers::Select;
use craft::ui::primitives::textures::{Priority, ThumbPaint, ThumbRequest};
use craft::ui::tile_grid::{Tile, TileGrid};
use serde_json::{Value, json};
use vectorcraft_doc::repeater_sources::SourceSelection;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, RepeatKind};

use super::{dimmed_for, row};
use crate::panels::layers::{LINK_THUMBS, NodeThumb, NodeThumbs, link_thumbnails};

/// The Repeater a [`SourceList`] belongs to: its document's `uid`, its id, and the document's `reverts`,
/// `history_restores` and `rollbacks`, after each of which the ids can name other artwork.
pub type Shown = (u64, NodeId, [u64; 3]);

/// What the source controls keep between frames for the Repeater they show.
#[derive(Default)]
pub struct SourceList {
    /// The user closed the panel's Sources section. It stays closed for the next Repeater.
    pub closed: bool,
    shown: Option<Shown>,
    selection: Selection<NodeId>,
    symbol: String,
}

impl SourceList {
    /// Draws the source controls of the Repeater `shown` of `doc`. Returns the `object.repeater.editSources` params of
    /// the button clicked, or of Delete or Backspace on the selected source. The selected source is dropped when `shown`
    /// changes, and the chosen symbol when it names another Repeater.
    pub fn show(&mut self, ui: &mut egui::Ui, doc: &Arc<Document>, shown: Shown) -> Option<Value> {
        let (uid, repeater, _) = shown;
        if self.shown != Some(shown) {
            if self.shown.is_none_or(|(was_uid, was, _)| (was_uid, was) != (uid, repeater)) {
                self.symbol.clear();
            }
            self.selection = Selection::default();
            self.shown = Some(shown);
        }
        let sources = repeated_art(doc, repeater)?;
        let deleted = source_grid(ui, uid, doc, sources, &mut self.selection).filter(|_| sources.len() > 1);
        let choices: Vec<_> = std::iter::once(Entry::new(String::new(), tl!("Choose Symbol")))
            .chain(doc.listed_symbols().map(|symbol| Entry::new(symbol.name.clone(), symbol.name.clone())))
            .collect();
        row(ui, tl!("Symbol"), |ui, name| {
            let picked = Select::new(name.to_owned(), Bind::given(self.symbol.clone()), &choices).show(ui);
            if let Some(symbol) = picked.events.committed() {
                self.symbol.clone_from(symbol);
            }
        });
        let edit = self.buttons(ui, doc, sources, repeater);
        if doc.symbols.is_empty() {
            Text::new(tl!("Add a symbol to the drawing to use it as a Repeater source.")).show(ui);
        }
        edit.or_else(|| deleted.map(|source| json!({ "id": repeater.0, "action": "remove", "source": source.0 })))
    }

    /// The buttons under the list. The ones that cannot act stay in place, dimmed.
    fn buttons(&self, ui: &mut egui::Ui, doc: &Document, sources: &[Arc<Node>], repeater: NodeId) -> Option<Value> {
        let can_add = !self.symbol.is_empty() && doc.symbols.iter().any(|symbol| symbol.name == self.symbol);
        let selected = self.selection.items.first().and_then(|id| sources.iter().position(|source| source.id == *id));
        let no_symbol = (!can_add).then(|| tl!("Choose a symbol first."));
        let no_source = selected.is_none().then(|| tl!("Select a source first."));
        let only_source = (sources.len() <= 1).then(|| tl!("A Repeater needs at least one source."));
        let is_first = (selected == Some(0)).then(|| tl!("This source is already the first one."));
        let is_last = selected.is_some_and(|index| index + 1 >= sources.len()).then(|| tl!("This source is already the last one."));
        let mut edit = None;
        Row::new().wrap(true).show(ui, |ui, _| {
            if button_unless(ui, tl!("Add Symbol"), no_symbol) {
                edit = Some(json!({ "id": repeater.0, "action": "add", "symbol": self.symbol }));
            }
            for (label, off, action, step) in [
                (tl!("Replace"), no_source.or(no_symbol), "replace", 0),
                (tl!("Remove"), no_source.or(only_source), "remove", 0),
                (tl!("Move Earlier"), no_source.or(is_first), "move", -1),
                (tl!("Move Later"), no_source.or(is_last), "move", 1),
            ] {
                if button_unless(ui, label, off)
                    && let Some(index) = selected
                {
                    let mut params = json!({ "id": repeater.0, "action": action, "source": sources[index].id.0 });
                    match action {
                        "replace" => params["symbol"] = json!(self.symbol),
                        "move" => params["to"] = json!(index.saturating_add_signed(step)),
                        _ => {}
                    }
                    edit = Some(params);
                }
            }
        });
        edit
    }
}

/// The Selection drop-down and the Randomize Sources button for the Repeater options `info`. Returns the
/// `object.repeater.options` params of a change.
pub fn selection_option(ui: &mut egui::Ui, info: &Value) -> Option<Value> {
    let entries = [
        Entry::new(SourceSelection::Together, tl!("All Sources")),
        Entry::new(SourceSelection::Cycle, tl!("Cycle Sources")),
        Entry::new(SourceSelection::Random, tl!("Random Sources")),
        Entry::new(SourceSelection::Backdrop, tl!("Sources by Backdrop")),
    ];
    let current = serde_json::from_value(info["sourceSelection"].clone()).unwrap_or(SourceSelection::Together);
    let mut edit = None;
    row(ui, tl!("Selection:"), |ui, name| {
        let picked = Select::new(name.to_owned(), Bind::given(current), &entries).show(ui);
        if let Some(selection) = picked.events.committed() {
            edit = Some(json!({ "sourceSelection": selection }));
        }
    });
    let fixed = (current != SourceSelection::Random).then(|| tl!("Set Selection to Random Sources to use this button."));
    if button_unless(ui, tl!("Randomize Sources"), fixed) {
        let seed = info["sourceSeed"].as_u64().and_then(|seed| u32::try_from(seed).ok()).unwrap_or(0);
        edit = Some(json!({ "sourceSeed": seed.wrapping_add(1) }));
    }
    edit
}

/// A button `label`, dimmed with a tooltip that gives the reason in `off`, if any. Returns whether it was clicked.
fn button_unless(ui: &mut egui::Ui, label: &'static str, off: Option<&'static str>) -> bool {
    dimmed_for(Button::new(label), label, off).show(ui).clicked()
}

/// The shapes the Repeater `id` of `doc` repeats, in order. `None` when `id` is not a Repeater.
pub fn repeated_art(doc: &Document, id: NodeId) -> Option<&[Arc<Node>]> {
    match doc.node(id).map(|node| &node.kind) {
        Some(NodeKind::Repeat(spec)) if matches!(spec.kind, RepeatKind::Repeater(_)) => Some(spec.repeated()),
        _ => None,
    }
}

fn source_label(doc: &Document, source: &Node) -> String {
    match &source.kind {
        NodeKind::SymbolInstance { symbol, .. } => doc.base_symbol(symbol).to_owned(),
        _ => source.name.clone().unwrap_or_else(|| tl!("Artwork").to_owned()),
    }
}

/// The list of `sources`. Returns the selected one when Delete or Backspace was pressed on it. The list takes these keys
/// on every tile, so that they do not go on to the canvas and delete the whole Repeater.
fn source_grid(ui: &mut egui::Ui, uid: u64, doc: &Arc<Document>, sources: &[Arc<Node>], selection: &mut Selection<NodeId>) -> Option<NodeId> {
    let source = keyed(sources, |source: &Arc<Node>| source.id).with_text(|source| Cow::Owned(source_label(doc, source)));
    let by_id: std::collections::HashMap<_, _> = sources.iter().map(|source| (source.id, source)).collect();
    let grid = TileGrid::new(tl!("Sources")).select(SelectMode::Single).max_rows(2).deletable(true).selection(Bind::bound(selection)).show_items(
        ui,
        &source,
        &mut |node, _| {
            let Some(&art) = by_id.get(node) else { return Tile::new(String::new()) };
            let name = source_label(doc, art);
            let (doc, art) = (doc.clone(), art.clone());
            Tile::new(name).thumb(ThumbAspect::SQUARE, move |painter, rect| {
                let ctx = painter.painter.ctx();
                let store = link_thumbnails(ctx);
                let nodes = NodeThumbs::new(&doc, |id| (art.id == id).then(|| art.clone()));
                let nodes = crate::ink_retry::InkRetry::new(ctx, LINK_THUMBS, &nodes);
                let request = ThumbRequest::for_cell(rect.width().max(rect.height()), painter.pixels_per_point());
                let state = store.state(ctx, &nodes, &NodeThumb { uid, node: art.id }, &request, Priority::VISIBLE);
                store.paint(painter, rect, &state, &ThumbPaint::default());
            })
        },
    );
    grid.response.events.iter().find_map(|event| match event {
        CollectionEvent::Delete(keys) => keys.iter().copied().find(|key| selection.items.first() == Some(key)),
        _ => None,
    })
}
