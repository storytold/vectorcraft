//! Commands for the source list in the Repeater panel.

use std::sync::Arc;

use craft_geom::{Affine, Point, union_opt};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, RepeatKind, RepeatSpec, SymbolBoxes, VariantLookup};

use super::super::brushsym::{natural_size, place_xf};
use super::super::{CommandSpec, Result, Session, bad, cmd, has_doc, id_param, str_param};
use super::{fit_hex_cell, layouts_valid, repeaters, replacing, validate_containing, validate_template_sources};

const LIST: &str = "object.repeater.sources";
const EDIT: &str = "object.repeater.editSources";

pub(super) fn specs() -> [CommandSpec; 2] {
    [
        cmd!(
            query "object.repeater.sources",
            "Repeater Sources",
            [],
            None,
            "{id?: Repeater (default: the single selected Repeater)} → {id, sources: [{id, name, symbol}]} in placement order",
            has_doc,
            list
        ),
        cmd!(
            "object.repeater.editSources",
            "Edit Repeater Sources",
            [],
            None,
            "{id?: Repeater, action: add|replace|remove|move, symbol?: name (add or replace), source?: source id (replace, remove or move), to?: zero-based index (move)} edit the source list as one undo step; no undo step when nothing changes → {id, sources: [{id, name, symbol}]}",
            has_doc,
            edit
        ),
    ]
}

pub(super) fn target(s: &Session, params: &Value, command: &str) -> Result<NodeId> {
    let ids = if params.get("id").is_some() {
        let id = id_param(params, "id").ok_or_else(|| bad(command, "id must be a Repeater object id"))?;
        repeaters(s, &json!({ "ids": [id.0] }), command)?
    } else {
        repeaters(s, &json!({}), command)?
    };
    match ids.as_slice() {
        [id] => Ok(*id),
        _ => Err(bad(command, "select one Repeater or specify its id")),
    }
}

fn source_list(doc: &Document, id: NodeId, spec: &RepeatSpec) -> Value {
    let variants = VariantLookup::default();
    let sources: Vec<_> = spec
        .repeated()
        .iter()
        .map(|source| {
            let symbol = match &source.kind {
                NodeKind::SymbolInstance { symbol, .. } => Some(variants.base_symbol(doc, symbol)),
                _ => None,
            };
            json!({ "id": source.id.0, "name": source.name, "symbol": symbol })
        })
        .collect();
    json!({ "id": id.0, "sources": sources })
}

pub(super) fn read(doc: &Document, id: NodeId, command: &str) -> Result<RepeatSpec> {
    match doc.node(id).map(|node| &node.kind) {
        Some(NodeKind::Repeat(spec)) if matches!(spec.kind, RepeatKind::Repeater(_)) => Ok(spec.clone()),
        _ => Err(bad(command, "the Repeater no longer exists")),
    }
}

fn list(s: &mut Session, params: &Value) -> Result<Value> {
    let id = target(s, params, LIST)?;
    let doc = &s.doc()?.doc;
    Ok(source_list(doc, id, &read(doc, id, LIST)?))
}

fn edit(s: &mut Session, params: &Value) -> Result<Value> {
    let id = target(s, params, EDIT)?;
    let doc = &s.doc()?.doc;
    if !doc.is_editable(id) {
        return Err(bad(EDIT, "the Repeater is hidden or locked"));
    }
    let original = read(doc, id, EDIT)?;
    let mut proposal = original.clone();
    let added = match str_param(params, "action") {
        Some("add") => {
            let symbols = doc.symbol_boxes();
            let bounds = original.repeated().iter().fold(None, |acc, node| union_opt(acc, node.geometric_bounds_with(&symbols)));
            let at = bounds.map_or(Point::ZERO, |bounds| bounds.center());
            let source = symbol_instance(&symbols, params, NodeId(0), at)?;
            proposal.source.insert(original.repeated().len(), source);
            Some(original.repeated().len())
        }
        Some("replace") => {
            let index = source_index(doc, &original, params)?;
            let old = &original.source[index];
            if let NodeKind::SymbolInstance { symbol, .. } = &old.kind
                && Some(doc.base_symbol(symbol)) == str_param(params, "symbol")
            {
                return Ok(source_list(doc, id, &original));
            }
            let symbols = doc.symbol_boxes();
            let at = old.geometric_bounds_with(&symbols).map_or(Point::ZERO, |bounds| bounds.center());
            let mut replacement = symbol_instance(&symbols, params, old.id, at)?;
            Arc::make_mut(&mut replacement).name.clone_from(&old.name);
            proposal.source[index] = replacement;
            None
        }
        Some("remove") => {
            let index = source_index(doc, &original, params)?;
            if original.repeated().len() == 1 {
                return Err(bad(EDIT, "keep at least one Repeater source"));
            }
            proposal.source.remove(index);
            None
        }
        Some("move") => {
            let index = source_index(doc, &original, params)?;
            let destination = params
                .get("to")
                .and_then(Value::as_u64)
                .and_then(|index| usize::try_from(index).ok())
                .filter(|&index| index < original.repeated().len())
                .ok_or_else(|| bad(EDIT, "to must be the index of an existing source"))?;
            let source = proposal.source.remove(index);
            proposal.source.insert(destination, source);
            None
        }
        _ => return Err(bad(EDIT, "action must be add, replace, remove, or move")),
    };
    if proposal == original {
        return Ok(source_list(doc, id, &original));
    }
    if let Some(index) = added {
        Arc::make_mut(&mut proposal.source[index]).id = NodeId(doc.peek_next_id());
    }
    let mut staged = replacing(doc, id, &proposal);
    if added.is_some() {
        staged.alloc_id();
    }
    if let RepeatKind::Repeater(grid) = &proposal.kind {
        let mut grid = grid.clone();
        fit_hex_cell(&proposal, &mut grid, &staged, EDIT)?;
        proposal.kind = RepeatKind::Repeater(grid);
        validate_template_sources(&proposal, &staged, EDIT)?;
        let node = staged.node_mut(id).ok_or_else(|| bad(EDIT, "the Repeater no longer exists"))?;
        node.kind = NodeKind::Repeat(proposal.clone());
    }
    validate_containing(doc, &staged, &[id], EDIT)?;
    if !layouts_valid(&staged, &[id]) {
        return Err(bad(EDIT, "the source list exceeds the Repeater layout limits"));
    }
    s.edit("Edit Repeater Sources", |doc, _| {
        if added.is_some() {
            doc.alloc_id();
        }
        let answer = source_list(doc, id, &proposal);
        let node = doc.node_mut(id).ok_or_else(|| bad(EDIT, "the Repeater no longer exists"))?;
        node.kind = NodeKind::Repeat(proposal);
        Ok(answer)
    })
}

fn source_index(doc: &Document, spec: &RepeatSpec, params: &Value) -> Result<usize> {
    let source = id_param(params, "source").ok_or_else(|| bad(EDIT, "source must be an object id"))?;
    let index = spec.repeated().iter().position(|node| node.id == source).ok_or_else(|| bad(EDIT, "the source is no longer in this Repeater"))?;
    if !doc.is_editable(source) {
        return Err(bad(EDIT, "the source is hidden or locked"));
    }
    Ok(index)
}

fn symbol_instance(symbols: &SymbolBoxes<'_>, params: &Value, id: NodeId, at: Point) -> Result<Arc<Node>> {
    let name = str_param(params, "symbol").ok_or_else(|| bad(EDIT, "symbol must be the name of a document symbol"))?;
    if symbols.symbol(name).is_none() {
        return Err(bad(EDIT, format!("no symbol named `{name}`")));
    }
    let doc = symbols.document();
    let size = natural_size(doc, name);
    let registration = doc.symbol_registration(name);
    let anchor = at + registration.offset_from_center(size.0, size.1);
    let xf = place_xf(anchor, size, registration);
    let mut node = Node::new(id, NodeKind::SymbolInstance { symbol: name.to_owned(), xf });
    if let Some(bounds) = node.geometric_bounds_with(symbols) {
        node.transform(Affine::translate(at - bounds.center()), false);
    }
    Ok(Arc::new(node))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::{Symbol, SymbolVariant};

    /// Listing the sources of a Repeater that are instances of symbol variants reads the document's symbols once,
    /// not once for each source.
    #[test]
    fn many_changed_sources_are_listed_with_one_read_of_the_symbols() {
        const COUNT: usize = 100;
        let mut doc = Document::new(100.0, 100.0);
        let art = Arc::new(Node::group(NodeId(1), vec![]));
        // The base symbol is the last one, so that a search for it passes all the others.
        for i in 0..COUNT {
            let name = format!("Card {i}");
            doc.symbols.push(Symbol { name: name.clone(), art: art.clone(), dynamic: true });
            doc.set_symbol_variant(&name, Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
        }
        doc.symbols.push(Symbol { name: "Card".into(), art: art.clone(), dynamic: true });
        let instance = |i: usize| {
            let kind = NodeKind::SymbolInstance { symbol: format!("Card {i}"), xf: Affine::IDENTITY };
            Arc::new(Node::new(NodeId(10 + i as u64), kind))
        };
        let spec = RepeatSpec::repeater((0..COUNT).map(instance).collect(), art);
        let before = vectorcraft_doc::symbols_read();
        let list = source_list(&doc, NodeId(5), &spec);
        let read = vectorcraft_doc::symbols_read() - before;
        assert!(read <= doc.symbols.len(), "{read} symbols read, {} in the document", doc.symbols.len());
        let sources: Vec<(u64, &str)> =
            list["sources"].as_array().unwrap().iter().map(|row| (row["id"].as_u64().unwrap(), row["symbol"].as_str().unwrap())).collect();
        assert_eq!(sources, (0..COUNT as u64).map(|i| (10 + i, "Card")).collect::<Vec<_>>());
    }
}
