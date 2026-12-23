//! Replace Symbol on a symbol instance nested in a dynamic symbol's art, for one instance of the
//! dynamic symbol: that instance draws a variant of the symbol ([`vectorcraft_doc::SymbolVariant`]).
//! This module makes the variants and keeps their art as the base symbol has it with the replacements
//! in it, and every edit drops the variants nothing draws.

use std::collections::BTreeSet;
use std::hash::{Hash as _, Hasher as _};

use vectorcraft_doc::{SymbolSwap, SymbolVariant, symbol_overrides};

use super::symbols::{art_symbols, rename_graphics, selected_instances};
use super::{
    Affine, Arc, Document, EngineError, Node, NodeId, NodeKind, Result, Session, Symbol, SymbolRegistration, Value, bad, brush, dynamic, given,
    ids_json, json, named_ids, set_natural_size,
};
use crate::cmd::clipboard::{SymbolOptions, resources::same_but_ids};
use crate::cmd::symboledit::holds_symbol;

/// Instances, and the path of a nested instance in their symbol's art: `None` for the command's `path`.
type NestedTarget = (Vec<NodeId>, Option<Vec<u32>>);

/// What `symbol.replace` acts on inside instances: the nested instance `path` names, or with no
/// `path`, `ids` or `id` the one selected with Direct Selection. `None` when the instances
/// themselves are replaced.
pub(super) fn nested_target(s: &Session, p: &Value) -> Result<Option<NestedTarget>> {
    let named = named_ids(p)?.is_some();
    let picked = s.doc()?.selection.symbol_part.clone().filter(|_| !named);
    if given(p, "path").is_some() {
        let ids = match picked {
            Some(sp) => vec![sp.instance],
            None => selected_instances(s, p)?,
        };
        return Ok(Some((ids, None)));
    }
    let d = &s.doc()?.doc;
    Ok(picked.filter(|sp| nested_symbol(d, sp.instance, &sp.path).is_some()).map(|sp| (vec![sp.instance], Some(sp.path))))
}

/// The symbol the nested instance at `path` in the art of instance `id` shows; `None` when `path`
/// names no symbol instance there.
fn nested_symbol(d: &Document, id: NodeId, path: &[u32]) -> Option<String> {
    let NodeKind::SymbolInstance { symbol, .. } = &d.node(id)?.kind else { return None };
    let art = &d.symbols.iter().find(|s| s.name == *symbol)?.art;
    match &symbol_overrides::part(art, path)?.kind {
        NodeKind::SymbolInstance { symbol, .. } => Some(symbol.clone()),
        _ => None,
    }
}

/// Replace the nested instance at `path` (else the `path` of `p`) of each of the instances `ids` of
/// dynamic symbols by symbol `name`, for those instances alone. The symbol's own nested symbol takes
/// the replacement back. No undo step is recorded when nothing changes.
pub(super) fn replace_nested(s: &mut Session, p: &Value, ids: &[NodeId], path: Option<Vec<u32>>, name: &str, cmd: &str) -> Result<Value> {
    if ids.is_empty() {
        return Err(EngineError::Other("no symbol instances selected".into()));
    }
    let d = &s.doc()?.doc;
    let mut plan: Vec<(NodeId, String, Vec<SymbolSwap>)> = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(NodeKind::SymbolInstance { symbol, .. }) = d.node(*id).map(|n| &n.kind) else { continue };
        let base = d.base_symbol(symbol);
        let sym = d.symbols.iter().find(|x| x.name == base).ok_or_else(|| bad(cmd, format!("no symbol named `{base}`")))?;
        dynamic::refuse_static(sym, cmd)?;
        let path = match &path {
            Some(path) => path.clone(),
            None => dynamic::path_param(p, &sym.art, cmd)?,
        };
        let Some(NodeKind::SymbolInstance { symbol: own, .. }) = symbol_overrides::part(&sym.art, &path).map(|n| &n.kind) else {
            return Err(bad(cmd, "the object at path is not a symbol instance in the symbol's art"));
        };
        if holds(d, name, base) {
            return Err(EngineError::Other("a symbol can't hold an instance of itself".into()));
        }
        let mut swaps = d.symbol_variant(symbol).map(|v| v.swaps).unwrap_or_default();
        if !swaps.iter().any(|swap| swap.path == path && swap.symbol == name) {
            swaps.retain(|swap| swap.path != path);
            if d.base_symbol(own) != name {
                swaps.push(d.symbol_swap(path, own, name));
            }
        }
        swaps.sort_by(|a, b| a.path.cmp(&b.path));
        plan.push((*id, base.to_string(), swaps));
    }
    crate::cmd::colorcmds::edit_if_changed(s, "Replace Symbol", |before, d| {
        for (id, base, swaps) in &plan {
            let to = if swaps.is_empty() { base.clone() } else { variant_for(d, base, swaps)? };
            show_symbol(d, *id, &to);
        }
        Ok(((), plan.iter().any(|(id, ..)| before.node(*id) != d.node(*id))))
    })?;
    Ok(json!({ "ids": ids_json(ids) }))
}

/// Is symbol `name` symbol `of` (or a variant of it), or does its art hold an instance of `of`,
/// directly or through the symbols it nests?
fn holds(d: &Document, name: &str, of: &str) -> bool {
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
    holds_symbol(d, &instance, of, &mut Default::default())
}

/// Make instance `id` draw symbol `name`, of the natural size its own has. Nothing is copied when it
/// draws that symbol already.
fn show_symbol(d: &mut Document, id: NodeId, name: &str) {
    if !matches!(d.node(id).map(|n| &n.kind), Some(NodeKind::SymbolInstance { symbol, .. }) if symbol != name) {
        return;
    }
    if let Some(NodeKind::SymbolInstance { symbol, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
        *symbol = name.to_string();
    }
}

/// The name a variant of symbol `base` is made with, `Card [0: Star]`: it tells variants of one symbol
/// apart, so a copied instance pasted after its variant was dropped finds its own again, and it
/// keeps clear of the names people give symbols. Other apps list it.
fn variant_name(base: &str, swaps: &[SymbolSwap]) -> String {
    const MAX_LEN: usize = 200;
    let swap = |s: &SymbolSwap| format!("{}: {}", s.path.iter().map(u32::to_string).collect::<Vec<_>>().join("."), s.symbol);
    let name = format!("{base} [{}]", swaps.iter().map(swap).collect::<Vec<_>>().join(", "));
    if name.len() <= MAX_LEN {
        return name;
    }
    let mut hash = std::hash::DefaultHasher::new();
    name.hash(&mut hash);
    format!("{base} [{} replaced, {:016x}]", swaps.len(), hash.finish())
}

/// The variant of symbol `base` with exactly `swaps`: the document's, else a new one.
fn variant_for(d: &mut Document, base: &str, swaps: &[SymbolSwap]) -> Result<String> {
    if let Some((name, _)) = d.symbol_variants().into_iter().find(|(_, v)| v.of == base && v.swaps == swaps) {
        return Ok(name);
    }
    let sym = d.symbols.iter().find(|s| s.name == base).ok_or_else(|| EngineError::Other(format!("no symbol named `{base}`")))?;
    let (art, dynamic) = (sym.art.clone(), sym.dynamic);
    let name = d.unique_symbol_name(&variant_name(base, swaps));
    let art = d.art_with_swaps(&art, swaps);
    let art = Arc::new(d.reid_with_connectors(&art));
    d.symbols.push(Symbol { name: name.clone(), art, dynamic });
    SymbolOptions::of(d, base).give(d, &name);
    d.set_symbol_variant(&name, Some(&SymbolVariant { of: base.to_string(), swaps: swaps.to_vec() }));
    Ok(name)
}

/// The document keys that hold a setting of each symbol, by name.
const SETTINGS: [&str; 6] = [
    vectorcraft_doc::SYMBOL_VARIANTS,
    vectorcraft_doc::SYMBOL_SIZES,
    vectorcraft_doc::SYMBOL_REGISTRATION,
    vectorcraft_doc::SYMBOL_EXPORT_TYPE,
    vectorcraft_doc::SYMBOL_NINE_SLICE,
    vectorcraft_doc::SYMBOL_PIXEL_ALIGNED,
];

/// Work the variants out again after an edit of `before` that changed a symbol or a setting of one
/// ([`derive_variants`]). A document without variants is left at once.
pub(crate) fn refresh_symbol_variants(before: &Document, doc: &mut Arc<Document>) {
    if !doc.unknown.contains_key(vectorcraft_doc::SYMBOL_VARIANTS) {
        return;
    }
    let same = before.symbols.len() == doc.symbols.len()
        && before.symbols.iter().zip(&doc.symbols).all(|(a, b)| Arc::ptr_eq(&a.art, &b.art) && a.name == b.name && a.dynamic == b.dynamic)
        && SETTINGS.iter().all(|k| before.unknown.get(*k) == doc.unknown.get(*k));
    if !same {
        derive_variants(Arc::make_mut(doc));
    }
}

/// Give each variant its base symbol's art, with the variant's replacements in it, and its base's
/// Symbol Options and type. A replacement goes, and the symbol's own nested symbol shows again, when
/// its object is no longer a symbol instance, its symbol is gone, that symbol now holds the base, or
/// the base became static. The instances of a variant left without replacements are the base's.
pub(crate) fn derive_variants(d: &mut Document) {
    let mut plain = vec![];
    for (name, mut v) in d.symbol_variants() {
        let Some(base) = d.symbols.iter().find(|s| s.name == v.of) else { continue };
        let (art, dynamic) = (base.art.clone(), base.dynamic);
        let kept = v.swaps.len();
        v.swaps.retain(|swap| {
            dynamic
                && symbol_overrides::part(&art, &swap.path).is_some_and(|n| matches!(n.kind, NodeKind::SymbolInstance { .. }))
                && d.symbols.iter().any(|s| s.name == swap.symbol)
                && !holds(d, &swap.symbol, &v.of)
        });
        if v.swaps.len() != kept {
            d.set_symbol_variant(&name, Some(&v));
        }
        SymbolOptions::of(d, &v.of).give(d, &name);
        let Some(own) = d.symbols.iter().find(|s| s.name == name).map(|s| s.art.clone()) else { continue };
        let art = d.art_with_swaps(&art, &v.swaps);
        // The art keeps its objects' ids while it draws the same.
        let same = same_but_ids(std::slice::from_ref(&own), std::slice::from_ref(&art));
        let art = if same { own } else { Arc::new(d.reid_with_connectors(&art)) };
        if let Some(own) = d.symbols.iter_mut().find(|s| s.name == name) {
            (own.art, own.dynamic) = (art, dynamic);
        }
        if v.swaps.is_empty() {
            plain.push((name, v.of));
        }
    }
    if !plain.is_empty() {
        show_everywhere(d, &plain);
        drop_unused_variants(d);
    }
}

/// Name the variants again after symbol `renamed` took that name ([`variant_name`]), those of it and
/// those with it as a replacement, with their instances following.
pub(super) fn rename_variants(d: &mut Document, renamed: &str) {
    let mut names = vec![];
    for (old, v) in d.symbol_variants() {
        let name = variant_name(&v.of, &v.swaps);
        if name == old || (v.of != renamed && v.swaps.iter().all(|swap| swap.symbol != renamed)) {
            continue;
        }
        let new = d.unique_symbol_name(&name);
        SymbolOptions::of(d, &old).give(d, &new);
        if let Some(sym) = d.symbols.iter_mut().find(|s| s.name == old) {
            sym.name.clone_from(&new);
        }
        forget_symbol(d, &old);
        d.set_symbol_variant(&new, Some(&v));
        names.push((old, new));
    }
    if !names.is_empty() {
        show_everywhere(d, &names);
    }
}

/// Make every instance of the first symbol of a pair of `names`, and every graphic on a 3D object that
/// draws it, draw the second: in the layers, the art of symbols, graph designs, patterns and brushes,
/// and opacity masks.
fn show_everywhere(d: &mut Document, names: &[(String, String)]) {
    names.iter().for_each(|(from, to)| rename_graphics(d, from, to));
    let patterns = d.patterns.iter_mut().chain(d.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()));
    let trees = d.layers.iter_mut().chain(d.symbols.iter_mut().map(|s| &mut s.art)).chain(d.graph_designs.iter_mut().map(|g| &mut g.art));
    for art in trees.chain(patterns.flat_map(|p| &mut p.art)).filter(|art| shows_any(art, names)) {
        show_others(Arc::make_mut(art), names);
    }
    let mut lib = brush::library(d);
    if lib.iter().flat_map(|b| b.art()).any(|art| shows_any(art, names)) {
        lib.iter_mut().flat_map(|b| b.art_mut()).for_each(|art| show_others(art, names));
        brush::store(d, &lib);
    }
}

/// Does art `n` (opacity masks included) hold an instance of the first symbol of a pair of `names`?
fn shows_any(n: &Node, names: &[(String, String)]) -> bool {
    let mut drawn = vec![];
    art_symbols(n, &mut drawn);
    drawn.iter().any(|name| names.iter().any(|(from, _)| from == name))
}

/// Make each instance in art `n` (opacity masks included) of the first symbol of a pair of `names`
/// draw the second, copying only the shared nodes on the way to one.
fn show_others(n: &mut Node, names: &[(String, String)]) {
    if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind
        && let Some((_, to)) = names.iter().find(|(from, _)| from == symbol)
    {
        symbol.clone_from(to);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut())
        && shows_any(&mask.art, names)
    {
        show_others(Arc::make_mut(&mut mask.art), names);
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| shows_any(c, names)) {
        show_others(Arc::make_mut(c), names);
    }
}

/// The symbols that instances and graphics of `d` place: in the art (opacity masks included), graph
/// designs, pattern tiles and the tiles that pattern editing's Cancel puts back, the art of the
/// document's brushes and graphic styles, the symbols `also`, and the art of every symbol one of
/// those places. A variant's base symbol counts with the variant.
pub(super) fn placed_symbols(d: &Document, also: Vec<String>) -> BTreeSet<String> {
    let mut todo = also;
    let lib = brush::library(d);
    let patterns = d.patterns.iter().chain(d.pattern_edit.iter().filter_map(|pe| pe.original.as_ref()));
    let trees = d.layers.iter().map(|l| &**l).chain(d.graph_designs.iter().map(|g| &*g.art));
    trees.chain(patterns.flat_map(|p| p.art.iter().map(|n| &**n))).chain(lib.iter().flat_map(|b| b.art())).for_each(|n| art_symbols(n, &mut todo));
    // A graphic in a graphic style draws its symbol's art wherever the style is applied.
    todo.extend(d.graphic_styles.iter().flat_map(|g| vectorcraft_render::effects::appearance_graphic_symbols(&g.appearance)));
    let mut used = BTreeSet::new();
    while let Some(name) = todo.pop() {
        if !used.contains(&name) {
            d.symbols.iter().filter(|sym| sym.name == name).for_each(|sym| art_symbols(&sym.art, &mut todo));
            todo.extend(d.variant_base(&name).map(str::to_string));
            used.insert(name);
        }
    }
    used
}

/// Delete the variants that neither the art nor a symbol of the Symbols panel draws.
pub(crate) fn drop_unused_variants(d: &mut Document) {
    let variants = d.symbol_variants();
    let mut drawn = vec![];
    if !variants.is_empty() {
        d.layers.iter().for_each(|l| art_symbols(l, &mut drawn));
    }
    let drawn: BTreeSet<String> = drawn.into_iter().collect();
    // The layers draw every variant, or there are none.
    if variants.iter().all(|(name, _)| drawn.contains(name)) {
        return;
    }
    let listed = d.listed_symbols().map(|s| s.name.clone()).collect();
    let used = placed_symbols(d, listed);
    for (name, _) in variants.iter().filter(|(name, _)| !used.contains(name)) {
        forget_symbol(d, name);
    }
}

/// Delete the definition of symbol `name` with everything the document keeps under its name.
pub(super) fn forget_symbol(d: &mut Document, name: &str) {
    d.symbols.retain(|x| x.name != name);
    set_natural_size(d, name, None);
    d.set_symbol_registration(name, SymbolRegistration::CENTER);
    d.clear_symbol_export_type(name);
    d.set_symbol_nine_slice(name, None);
    d.set_symbol_pixel_aligned(name, false);
    d.set_symbol_variant(name, None);
}

/// Reset Symbol Instance for instances `ids`: each shows its symbol's own nested symbols and drops
/// its appearance changes.
pub(super) fn reset(d: &mut Document, ids: &[NodeId]) {
    for id in ids {
        let base = match d.node(*id).map(|n| &n.kind) {
            Some(NodeKind::SymbolInstance { symbol, .. }) => d.base_symbol(symbol).to_string(),
            _ => continue,
        };
        show_symbol(d, *id, &base);
        if let Some(n) = d.node_mut(*id).filter(|n| !n.extras().symbol_overrides.is_empty()) {
            n.extras_mut().symbol_overrides.clear();
        }
    }
}

/// Does instance `n` differ from its symbol as Reset Symbol Instance undoes: appearance changes of
/// its own, or a nested symbol replaced for it?
pub fn instance_changed(d: &Document, n: &Node) -> bool {
    matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if !n.extras().symbol_overrides.is_empty() || d.variant_base(symbol).is_some())
}

/// The symbol the nested symbol instance selected with Direct Selection shows, as the Symbols panel
/// names it; `None` when no nested instance is selected.
pub fn picked_nested_symbol(d: &Document, selection: &vectorcraft_doc::Selection) -> Option<String> {
    let sp = selection.symbol_part.as_ref()?;
    let nested = nested_symbol(d, sp.instance, &sp.path)?;
    Some(d.base_symbol(&nested).to_string())
}
