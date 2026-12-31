//! Replace Symbol on a symbol instance nested in a dynamic symbol's art, for one instance of the
//! dynamic symbol: that instance draws a variant of the symbol ([`vectorcraft_doc::SymbolVariant`]).
//! This module makes the variants and keeps their art as the base symbol has it with the replacements
//! in it, and every edit drops the variants nothing draws.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};

use vectorcraft_doc::{SymbolSwap, SymbolVariant, TextKind, TextWrap, VariantLookup, symbol_overrides};

use super::symbols::{art_symbols, rename_everywhere, selected_instances};
use super::{
    Arc, Document, EngineError, Node, NodeId, NodeKind, Result, Session, Symbol, SymbolRegistration, Value, bad, brush, dynamic, given, ids_json,
    json, named_ids, set_natural_size,
};
use crate::cmd::clipboard::{SymbolOptions, resources::same_but_ids};
use crate::cmd::object::check_shared_masks;
use crate::cmd::repeater::{refresh_changed_stored_wrap, same_stored_wrap_inputs};
use crate::cmd::textwrap::WrapRefreshBudget;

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
    let variants = VariantLookup::default();
    let mut plan: Vec<(NodeId, String, Vec<SymbolSwap>)> = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(NodeKind::SymbolInstance { symbol, .. }) = d.node(*id).map(|n| &n.kind) else { continue };
        let base = variants.base_symbol(d, symbol);
        let sym = variants.symbol(d, base).ok_or_else(|| bad(cmd, format!("no symbol named `{base}`")))?;
        dynamic::refuse_static(sym, cmd)?;
        let path = match &path {
            Some(path) => path.clone(),
            None => dynamic::path_param(p, &sym.art, cmd)?,
        };
        let Some(NodeKind::SymbolInstance { symbol: own, .. }) = symbol_overrides::part(&sym.art, &path).map(|n| &n.kind) else {
            return Err(bad(cmd, "the object at path is not a symbol instance in the symbol's art"));
        };
        if variants.symbols_hold(d, [name], base) {
            return Err(EngineError::Other("a symbol can't hold an instance of itself".into()));
        }
        let mut swaps = variants.variant(d, symbol).map(|v| v.swaps.clone()).unwrap_or_default();
        if !swaps.iter().any(|swap| swap.path == path && swap.symbol == name) {
            swaps.retain(|swap| swap.path != path);
            if variants.base_symbol(d, own) != name {
                swaps.push(d.symbol_swap(path, own, name));
            }
        }
        swaps.sort_by(|a, b| a.path.cmp(&b.path));
        plan.push((*id, base.to_string(), swaps));
    }
    let warning = crate::cmd::colorcmds::edit_if_changed(s, "Replace Symbol", |before, d| {
        let mut wrap = WrapRefreshBudget::new();
        for (id, base, swaps) in &plan {
            let to = if swaps.is_empty() { base.clone() } else { variant_for(d, base, swaps, &mut wrap)? };
            show_symbol(d, *id, &to);
        }
        let changed = plan.iter().any(|(id, ..)| before.node(*id) != d.node(*id));
        Ok((wrap.warning().filter(|_| changed), changed))
    })?;
    if let Some(warning) = warning {
        s.note_settled_warning(warning);
    }
    Ok(json!({ "ids": ids_json(ids) }))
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

/// `art` without what a layout around wrap objects gives its area type: the wrap shapes, and the
/// measured layout of type that is no wrap object itself.
fn without_wrap(art: &Arc<Node>) -> Arc<Node> {
    fn strip(n: &mut Arc<Node>) {
        let n = Arc::make_mut(n);
        let measured = n.extras().wrap.is_some();
        if let NodeKind::Text(t) = &mut n.kind
            && matches!(t.kind, TextKind::Area { .. })
        {
            t.wrap.clear();
            if !measured {
                (t.cached_bounds, t.cached_ink, t.cached_fit) = (None, None, None);
                t.cached_baselines.clear();
            }
        }
        n.children_mut().into_iter().flatten().for_each(strip);
    }
    let mut art = art.clone();
    strip(&mut art);
    art
}

/// The variant of symbol `base` with exactly `swaps`: the document's, else a new one.
fn variant_for(d: &mut Document, base: &str, swaps: &[SymbolSwap], wrap: &mut WrapRefreshBudget) -> Result<String> {
    if let Some((name, _)) = d.symbol_variants().into_iter().find(|(_, v)| v.of == base && v.swaps == swaps) {
        return Ok(name);
    }
    let sym = d.symbols.iter().find(|s| s.name == base).ok_or_else(|| EngineError::Other(format!("no symbol named `{base}`")))?;
    let (art, dynamic) = (sym.art.clone(), sym.dynamic);
    check_shared_masks([&*art])?;
    let name = d.unique_symbol_name(&variant_name(base, swaps));
    // Its area type flows around the new symbols that are wrap objects, or are in one, as on the canvas.
    let art = refresh_changed_stored_wrap(&art, d.art_with_swaps(&art, swaps), wrap)?;
    let art = Arc::new(d.reid_with_connectors(&art));
    d.symbols.push(Symbol { name: name.clone(), art, dynamic });
    SymbolOptions::of(d, base).give(d, &name);
    d.set_symbol_variant(&name, Some(&SymbolVariant { of: base.to_string(), swaps: swaps.to_vec() }));
    Ok(name)
}

/// Follow symbols `names`, whose art became `by` times as large, across and down, in the replacements of
/// variants. One of them that is a replacement is drawn that much larger. What replaces an instance of one
/// keeps its size, although the replaced instance is scaled by `by`.
pub(super) fn resize_replacements(d: &mut Document, names: &[String], by: [f64; 2]) {
    let lookup = VariantLookup::default();
    let mut resized = vec![];
    for (variant, mut v) in d.symbol_variants() {
        let Some(base) = lookup.symbol(d, &v.of) else { continue };
        let mut changed = false;
        for swap in &mut v.swaps {
            let Some(NodeKind::SymbolInstance { symbol: own, .. }) = symbol_overrides::part(&base.art, &swap.path).map(|n| &n.kind) else {
                continue;
            };
            let [x, y] = match (names.contains(own), names.contains(&swap.symbol)) {
                (true, false) => [1.0 / by[0], 1.0 / by[1]],
                (false, true) => by,
                _ => continue,
            };
            let scale = [swap.scale[0] * x, swap.scale[1] * y];
            // The scale that a new replacement gets has none of the rounding of this one, and [`variant_for`]
            // finds a variant by an equal scale.
            let new = d.symbol_swap(vec![], own, &swap.symbol).scale;
            let near = scale.iter().zip(&new).all(|(a, b)| (a - b).abs() <= 1e-9 * b.abs());
            swap.scale = if near { new } else { scale };
            changed = true;
        }
        if changed {
            resized.push((variant, v));
        }
    }
    for (variant, v) in resized {
        d.set_symbol_variant(&variant, Some(&v));
    }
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

/// Whether `doc` has the symbols of `before`, with the very art and the settings they have there.
pub(crate) fn same_symbols(before: &Document, doc: &Document) -> bool {
    before.symbols.len() == doc.symbols.len()
        && before.symbols.iter().zip(&doc.symbols).all(|(a, b)| Arc::ptr_eq(&a.art, &b.art) && a.name == b.name && a.dynamic == b.dynamic)
        && SETTINGS.iter().all(|k| before.unknown.get(*k) == doc.unknown.get(*k))
}

/// Work the variants out again after an edit of `before` that changed a symbol or a setting of one
/// ([`derive_variants`]). A document without variants is left at once. The variants of a symbol whose art
/// the edit has yet to write back from its editing layer keep theirs until then
/// ([`crate::cmd::symboledit::sync`]).
pub(crate) fn refresh_symbol_variants(before: &Document, doc: &mut Arc<Document>, wrap: &mut WrapRefreshBudget) -> Result<()> {
    if !doc.unknown.contains_key(vectorcraft_doc::SYMBOL_VARIANTS) {
        return Ok(());
    }
    if same_symbols(before, doc) {
        return Ok(());
    }
    let waits = crate::cmd::symboledit::waits_for_sync(before, doc);
    let waiting = doc.symbol_variants().into_iter().filter(|(_, v)| waits.as_ref() == Some(&v.of)).map(|(name, _)| name).collect();
    derive_variants_but(Arc::make_mut(doc), &waiting, wrap)
}

/// Give each variant its base symbol's art, with the variant's replacements in it, and its base's
/// Symbol Options and type. A replacement goes, and the symbol's own nested symbol shows again, when
/// its object is no longer a symbol instance, its symbol is gone, that symbol now holds the base, or
/// the base became static. The instances of a variant left without replacements are the base's. Fails
/// when flowing area type around the replacements exceeds the limit of `wrap`, or when a variant would
/// copy the opacity masks shared in the art of its base into too many objects.
pub(crate) fn derive_variants(d: &mut Document, wrap: &mut WrapRefreshBudget) -> Result<()> {
    derive_variants_but(d, &HashSet::new(), wrap)
}

/// [`derive_variants`], with the art of the variants `waiting` left as it is.
fn derive_variants_but(d: &mut Document, waiting: &HashSet<String>, wrap: &mut WrapRefreshBudget) -> Result<()> {
    derive_each(d, |name, base, own, swapped| {
        // Type that already flows around the replacements is not laid out again.
        if waiting.contains(name) || already_flows(base, own, &swapped) { Ok(own.clone()) } else { refresh_changed_stored_wrap(base, swapped, wrap) }
    })
}

/// [`derive_variants`] after Delete Symbol changed the art of the symbols and of the variants `changed`. Those
/// that are `true` there have other wrap objects or area type, and their type is not wrapped again yet. The type
/// of the others keeps its shapes. Each variant takes the text wrap options that its base symbol has now. Where
/// wrapping its type again is more work than `wrap` has left, the type keeps the shapes it had
/// ([`WrapRefreshBudget::keep_shapes`]). The variants of the symbol being edited keep their art here
/// ([`derive_edited_variants`]).
pub(super) fn derive_changed_variants(d: &mut Document, changed: &HashMap<String, bool>, wrap: &mut WrapRefreshBudget) -> Result<()> {
    if changed.is_empty() {
        return Ok(());
    }
    let edited = edited_variants(d);
    derive_each(d, |name, base, own, swapped| {
        if edited.iter().any(|variant| variant == name) {
            return Ok(own.clone());
        }
        // The type in the base's opacity masks is wrapped already.
        let wraps_again = changed.get(name).is_some_and(|wraps| *wraps) || !flows_outside_masks(base, own, &swapped);
        Ok(wrapped_or_kept(base, own, swapped, wraps_again, wrap))
    })
}

/// [`derive_changed_variants`] for the variants of the symbol being edited, whose own art Delete Symbol
/// changed on the editing layer since `before`. They get the art that [`crate::cmd::symboledit::sync`] gives
/// them after the edit, which then leaves it as it is and takes nothing from the limit of the edit.
pub(super) fn derive_edited_variants(
    before: &Document,
    d: &mut Document,
    changed: &HashMap<String, bool>,
    wrap: &mut WrapRefreshBudget,
) -> Result<()> {
    let edited = edited_variants(d);
    if edited.is_empty() {
        return Ok(());
    }
    // The edit writes the layer's art back itself, and moves the places of the replacements with it.
    let mut staged = d.clone();
    let written = crate::cmd::symboledit::write_back(before, &mut staged, &mut WrapRefreshBudget::new())?;
    if written.is_none() && !edited.iter().any(|name| changed.contains_key(name)) {
        return Ok(());
    }
    derive_each(&mut staged, |name, base, own, swapped| {
        if !edited.iter().any(|variant| variant == name) {
            return Ok(own.clone());
        }
        let wraps_again = changed.get(name).is_some_and(|wraps| *wraps) || wrap_options(own) != wrap_options(&swapped);
        Ok(wrapped_or_kept(base, own, swapped, wraps_again, wrap))
    })?;
    for name in &edited {
        let Some(art) = staged.symbols.iter().find(|s| s.name == *name).map(|s| s.art.clone()) else { continue };
        let Some(place) = d.symbols.iter().position(|s| s.name == *name && !Arc::ptr_eq(&s.art, &art)) else { continue };
        d.symbols[place].art = Arc::new(d.reid_with_connectors(&art));
    }
    Ok(())
}

/// The names of the variants of the symbol being edited.
fn edited_variants(d: &Document) -> Vec<String> {
    let Some(edit) = &d.symbol_edit else { return vec![] };
    d.symbol_variants().into_iter().filter(|(_, v)| v.of == edit.symbol).map(|(name, _)| name).collect()
}

/// `f` on `d` while `d` has no variants when a symbol is being edited, so that the work of wrapping the type of
/// the edited symbol's variants does not count in `f` ([`derive_edited_variants`]).
pub(super) fn without_edited_variants<T>(d: &mut Document, f: impl FnOnce(&mut Document) -> T) -> T {
    let variants = if d.symbol_edit.is_some() { d.unknown.get_mut(vectorcraft_doc::SYMBOL_VARIANTS).map(std::mem::take) } else { None };
    let out = f(d);
    if let Some(variants) = variants {
        d.unknown.insert(vectorcraft_doc::SYMBOL_VARIANTS.into(), variants);
    }
    out
}

/// The text wrap options in `art` outside its opacity masks, in the order of its objects. The type in the
/// masks of the art that a variant takes from its base is wrapped already.
fn wrap_options(art: &Node) -> Vec<TextWrap> {
    let mut found = vec![];
    art.walk(&mut |n| found.extend(n.extras().wrap));
    found
}

/// `swapped`, the art of symbol `base` with a variant's replacements in it, with its type wrapped again when
/// `wraps_again` and `wrap` has room for it. Otherwise the type has the shapes of the type in `own`, the
/// variant's art.
fn wrapped_or_kept(base: &Arc<Node>, own: &Arc<Node>, mut swapped: Arc<Node>, wraps_again: bool, wrap: &mut WrapRefreshBudget) -> Arc<Node> {
    if wraps_again {
        if let Ok(art) = refresh_changed_stored_wrap(base, swapped.clone(), wrap) {
            return art;
        }
        wrap.keep_shapes();
    }
    take_type_shapes(&mut swapped, own);
    swapped
}

/// [`already_flows`] for the type that is in no opacity mask of the art.
fn flows_outside_masks(base: &Arc<Node>, own: &Arc<Node>, swapped: &Arc<Node>) -> bool {
    fn drop_masks(mut art: Arc<Node>) -> Arc<Node> {
        fn strip(n: &mut Arc<Node>) {
            let n = Arc::make_mut(n);
            if n.extras().mask.is_some() {
                n.extras_mut().mask = None;
            }
            n.children_mut().into_iter().flatten().for_each(strip);
        }
        strip(&mut art);
        art
    }
    !same_stored_wrap_inputs(base, swapped) && same_but_ids(&[drop_masks(without_wrap(own))], &[drop_masks(without_wrap(swapped))])
}

/// Is `own`, the art of a variant, `swapped` with its type wrapped around the replacements? `base` is the
/// art of the base symbol.
fn already_flows(base: &Arc<Node>, own: &Arc<Node>, swapped: &Arc<Node>) -> bool {
    !same_stored_wrap_inputs(base, swapped) && same_but_ids(&[without_wrap(own)], &[without_wrap(swapped)])
}

/// Give the area type of `art` that wraps around other objects the shapes and measured layout of the type in
/// the same place of `from`. Groups that hold another number of objects there keep theirs.
fn take_type_shapes(art: &mut Arc<Node>, from: &Node) {
    let n = Arc::make_mut(art);
    let wraps_others = n.extras().wrap.is_none();
    if let (NodeKind::Text(t), NodeKind::Text(old)) = (&mut n.kind, &from.kind)
        && wraps_others
        && matches!(t.kind, TextKind::Area { .. })
    {
        t.wrap.clone_from(&old.wrap);
        (t.cached_bounds, t.cached_ink, t.cached_fit) = (old.cached_bounds, old.cached_ink, old.cached_fit);
        t.cached_baselines.clone_from(&old.cached_baselines);
    }
    if let (Some(children), Some(old)) = (n.children_mut(), from.children())
        && children.len() == old.len()
    {
        children.iter_mut().zip(old).for_each(|(c, old)| take_type_shapes(c, old));
    }
}

/// [`derive_variants`] with the art that `lay_out` returns for each variant. It gets the variant's name, the
/// base symbol's art, the art that the variant has, and the base symbol's art with the replacements in it.
fn derive_each(d: &mut Document, mut lay_out: impl FnMut(&str, &Arc<Node>, &Arc<Node>, Arc<Node>) -> Result<Arc<Node>>) -> Result<()> {
    let mut plain = vec![];
    // The symbols keep their names and places here, so one lookup serves every variant.
    let mut variants = VariantLookup::default();
    let mut port_index = None;
    for (name, mut v) in d.symbol_variants() {
        let Some(base) = variants.symbol(d, &v.of) else { continue };
        let (art, dynamic) = (base.art.clone(), base.dynamic);
        let kept = v.swaps.len();
        v.swaps.retain(|swap| {
            dynamic
                && symbol_overrides::part(&art, &swap.path).is_some_and(|n| matches!(n.kind, NodeKind::SymbolInstance { .. }))
                && variants.place(d, &swap.symbol).is_some()
                && !variants.symbols_hold(d, [swap.symbol.as_str()], &v.of)
        });
        if v.swaps.len() != kept {
            variants.set(d, &name, Some(&v));
        }
        SymbolOptions::of(d, &v.of).give(d, &name);
        let Some(place) = variants.place(d, &name) else { continue };
        let Some(own) = d.symbols.get(place).map(|s| s.art.clone()) else { continue };
        // Comparing the art below copies its masks too.
        check_shared_masks([&*art])?;
        let swapped = crate::cmd::connector::on_ports(d, &v.of, variants.art_with_swaps(d, &art, &v.swaps), &mut port_index);
        let art = lay_out(&name, &art, &own, swapped)?;
        // The art keeps its objects' ids while it draws the same.
        let same = same_but_ids(std::slice::from_ref(&own), std::slice::from_ref(&art));
        let art = if same { own } else { Arc::new(d.reid_with_connectors(&art)) };
        if let Some(own) = d.symbols.get_mut(place) {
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
    Ok(())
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
        // Another symbol of the old name goes with it.
        d.symbols.retain(|s| s.name != old);
        forget_settings(d, &old);
        d.set_symbol_variant(&new, Some(&v));
        names.push((old, new));
    }
    if !names.is_empty() {
        show_everywhere(d, &names);
    }
}

/// Make everything that shows the first symbol of a pair of `names` show the second
/// ([`rename_everywhere`]). The areas of Repeater templates take a variant's instances by its base
/// symbol's name, which stays, so they are left as they are.
fn show_everywhere(d: &mut Document, names: &[(String, String)]) {
    names.iter().for_each(|(from, to)| rename_everywhere(d, from, to, None));
}

/// The symbols that instances and graphics of `d` place: in the art (opacity masks included), graph
/// designs, pattern tiles and the tiles that pattern editing's Cancel puts back, the art of the
/// document's brushes and graphic styles, the symbols `also`, and the art of every symbol one of
/// those places. A variant's base symbol counts with the variant.
pub(crate) fn placed_symbols(d: &Document, also: Vec<String>) -> BTreeSet<String> {
    let mut todo = also;
    let lib = brush::library(d);
    let patterns = d.patterns.iter().chain(d.pattern_edit.iter().filter_map(|pe| pe.original.as_ref()));
    let trees = d.layers.iter().map(|l| &**l).chain(d.graph_designs.iter().map(|g| &*g.art));
    trees.chain(patterns.flat_map(|p| p.art.iter().map(|n| &**n))).chain(lib.iter().flat_map(|b| b.art())).for_each(|n| art_symbols(n, &mut todo));
    // A graphic in a graphic style draws its symbol's art wherever the style is applied.
    todo.extend(d.graphic_styles.iter().flat_map(|g| vectorcraft_render::effects::appearance_graphic_symbols(&g.appearance)));
    // `also` can hold every symbol, so each one's art is looked up instead of searched for.
    let mut arts: HashMap<&str, Vec<&Node>> = HashMap::new();
    d.symbols.iter().for_each(|sym| arts.entry(&sym.name).or_default().push(&sym.art));
    let variants = VariantLookup::default();
    let mut used = BTreeSet::new();
    while let Some(name) = todo.pop() {
        if !used.contains(&name) {
            arts.get(name.as_str()).into_iter().flatten().for_each(|art| art_symbols(art, &mut todo));
            todo.extend(variants.base(d, &name).map(str::to_string));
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
    forget_symbols(d, &variants.into_iter().map(|(name, _)| name).filter(|name| !used.contains(name)).collect());
}

/// Delete the definitions of the symbols `names` with everything the document keeps under their names.
pub(super) fn forget_symbols(d: &mut Document, names: &HashSet<String>) {
    d.symbols.retain(|x| !names.contains(&x.name));
    names.iter().for_each(|name| forget_settings(d, name));
}

/// Delete everything the document keeps under the name of symbol `name`.
fn forget_settings(d: &mut Document, name: &str) {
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
    let variants = VariantLookup::default();
    for id in ids {
        let base = match d.node(*id).map(|n| &n.kind) {
            Some(NodeKind::SymbolInstance { symbol, .. }) => variants.base_symbol(d, symbol).to_string(),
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
