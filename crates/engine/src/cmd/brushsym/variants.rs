//! Replace Symbol on a symbol instance nested in a dynamic symbol's art, for one instance of the
//! dynamic symbol: that instance draws a variant of the symbol ([`vectorcraft_doc::SymbolVariant`]).
//! This module makes the variants and keeps their art as the base symbol has it with the replacements
//! in it, and every edit drops the variants nothing draws.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};

use vectorcraft_doc::{SymbolSwap, SymbolVariant, TextKind, TextWrap, VariantLookup, symbol_overrides};

use super::symbols::{art_symbols, selected_instances, show_renamed};
use super::{
    Arc, Document, EngineError, Node, NodeId, NodeKind, Result, Session, Symbol, SymbolRegistration, Value, bad, brush, dynamic, given, ids_json,
    json, named_ids, set_natural_size,
};
use crate::cmd::clipboard::{SymbolOptions, resources::same_but_ids};
use crate::cmd::object::check_shared_masks;
use crate::cmd::repeater::{refresh_changed_stored_wrap, same_stored_wrap_inputs};
use crate::cmd::textwrap::WrapRefreshBudget;
use crate::cmd::unique_name;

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
    // Whether symbol `name` holds each base symbol met so far.
    let mut held: HashMap<&str, bool> = HashMap::new();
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
        if *held.entry(base).or_insert_with(|| variants.symbols_hold(d, [name], base)) {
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
        let mut known = KnownVariants::of(d);
        for (id, base, swaps) in &plan {
            let to = if swaps.is_empty() { base.clone() } else { variant_for(d, &mut known, base, swaps, &mut wrap)? };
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

/// The symbols and the variants of a document, read once for a command that finds or makes a variant for each
/// of many instances.
struct KnownVariants {
    symbols: VariantLookup,
    /// The variants with their names, under the name that [`variant_name`] gives a new one with their base
    /// symbol and replacements.
    made: HashMap<String, Vec<(String, SymbolVariant)>>,
}

impl KnownVariants {
    fn of(d: &Document) -> Self {
        let mut known = Self { symbols: VariantLookup::default(), made: HashMap::new() };
        d.symbol_variants().into_iter().for_each(|(name, v)| known.note(name, v));
        known
    }

    fn note(&mut self, name: String, v: SymbolVariant) {
        self.made.entry(variant_name(&v.of, &v.swaps)).or_default().push((name, v));
    }

    /// The name of the variant of symbol `base` with exactly `swaps`.
    fn name_of(&self, base: &str, swaps: &[SymbolSwap]) -> Option<&str> {
        let same = self.made.get(&variant_name(base, swaps))?;
        same.iter().find(|(_, v)| v.of == base && v.swaps == swaps).map(|(name, _)| name.as_str())
    }
}

/// The variant of symbol `base` with exactly `swaps`: the document's, else a new one. `known` holds the
/// variants of `d`, and takes in the new one.
fn variant_for(d: &mut Document, known: &mut KnownVariants, base: &str, swaps: &[SymbolSwap], wrap: &mut WrapRefreshBudget) -> Result<String> {
    if let Some(name) = known.name_of(base, swaps) {
        return Ok(name.to_string());
    }
    let sym = known.symbols.symbol(d, base).ok_or_else(|| EngineError::Other(format!("no symbol named `{base}`")))?;
    let (art, dynamic) = (sym.art.clone(), sym.dynamic);
    check_shared_masks([&*art])?;
    let name = known.symbols.unique_name(d, &variant_name(base, swaps));
    // Its area type flows around the new symbols that are wrap objects, or are in one, as on the canvas.
    let art = refresh_changed_stored_wrap(&art, known.symbols.art_with_swaps(d, &art, swaps), wrap)?;
    let art = Arc::new(d.reid_stored(&art));
    d.symbols.push(Symbol { name: name.clone(), art, dynamic });
    known.symbols.added(d);
    SymbolOptions::of(d, base).give(d, &name);
    let variant = SymbolVariant { of: base.to_string(), swaps: swaps.to_vec() };
    known.symbols.set(d, &name, Some(&variant));
    if known.symbols.variant(d, &name).is_some() {
        known.note(name.clone(), variant);
    }
    Ok(name)
}

/// Follow symbols `names`, whose art became `by` times as large, across and down, in the replacements of
/// variants. One of them that is a replacement is drawn that much larger. What replaces an instance of one
/// keeps its size, although the replaced instance is scaled by `by`.
pub(super) fn resize_replacements(d: &mut Document, names: &HashSet<String>, by: [f64; 2]) {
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
        if edited.contains(name) {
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
        if !edited.contains(name) {
            return Ok(own.clone());
        }
        let wraps_again = changed.get(name).is_some_and(|wraps| *wraps) || wrap_options(own) != wrap_options(&swapped);
        Ok(wrapped_or_kept(base, own, swapped, wraps_again, wrap))
    })?;
    let (here, there) = (VariantLookup::default(), VariantLookup::default());
    for name in &edited {
        let Some(art) = there.symbol(&staged, name).map(|s| s.art.clone()) else { continue };
        let Some(place) = here.place(d, name).filter(|place| !Arc::ptr_eq(&d.symbols[*place].art, &art)) else { continue };
        d.symbols[place].art = Arc::new(d.reid_stored(&art));
    }
    Ok(())
}

/// The names of the variants of the symbol being edited.
fn edited_variants(d: &Document) -> BTreeSet<String> {
    let Some(edit) = &d.symbol_edit else { return BTreeSet::new() };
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
    let mut plain = HashMap::new();
    // The symbols keep their names and places here, so one lookup serves every variant.
    let mut variants = VariantLookup::default();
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
        let swapped = crate::cmd::connector::on_ports(d, &v.of, variants.art_with_swaps(d, &art, &v.swaps), &variants);
        let art = lay_out(&name, &art, &own, swapped)?;
        // The art keeps its objects' ids while it draws the same.
        let same = same_but_ids(std::slice::from_ref(&own), std::slice::from_ref(&art));
        let art = if same { own } else { Arc::new(d.reid_stored(&art)) };
        if let Some(own) = d.symbols.get_mut(place) {
            (own.art, own.dynamic) = (art, dynamic);
        }
        if v.swaps.is_empty() {
            plain.insert(name, v.of);
        }
    }
    if !plain.is_empty() {
        show_renamed(d, &plain);
        drop_unused_variants(d);
    }
    Ok(())
}

/// Name the variants again after symbol `renamed` took that name ([`variant_name`]), those of it and
/// those with it as a replacement, with their instances following.
pub(super) fn rename_variants(d: &mut Document, renamed: &str) {
    let mut taken: HashSet<String> = d.symbols.iter().map(|s| s.name.clone()).collect();
    let mut names: HashMap<String, String> = HashMap::new();
    for (old, v) in d.symbol_variants() {
        let name = variant_name(&v.of, &v.swaps);
        if name == old || (v.of != renamed && v.swaps.iter().all(|swap| swap.symbol != renamed)) {
            continue;
        }
        let new = unique_name(&name, |n| taken.contains(n));
        SymbolOptions::of(d, &old).give(d, &new);
        forget_settings(d, &old);
        d.set_symbol_variant(&new, Some(&v));
        // A variant that follows can take the old name.
        taken.remove(&old);
        taken.insert(new.clone());
        names.insert(old, new);
    }
    if names.is_empty() {
        return;
    }
    // The first symbol of an old name takes the new one, and another symbol of the old name goes.
    let mut given = HashSet::new();
    d.symbols.retain_mut(|sym| {
        let Some(new) = names.get(&sym.name) else { return true };
        sym.name.clone_from(new);
        given.insert(new)
    });
    show_renamed(d, &names);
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

/// Does instance `n` of `d` differ from its symbol as Reset Symbol Instance undoes: appearance changes of
/// its own, or a nested symbol replaced for it? `variants` looks up the variants of `d`, for all the
/// instances that a caller goes through.
pub fn instance_changed(d: &Document, variants: &VariantLookup, n: &Node) -> bool {
    matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if !n.extras().symbol_overrides.is_empty() || variants.base(d, symbol).is_some())
}

/// The symbol the nested symbol instance selected with Direct Selection shows, as the Symbols panel
/// names it; `None` when no nested instance is selected.
pub fn picked_nested_symbol(d: &Document, selection: &vectorcraft_doc::Selection) -> Option<String> {
    let sp = selection.symbol_part.as_ref()?;
    let nested = nested_symbol(d, sp.instance, &sp.path)?;
    Some(d.base_symbol(&nested).to_string())
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::Cell;

    use craft_geom::Affine;
    use vectorcraft_doc::symbols_read;

    use super::super::symbols::RENAME_WALKS;
    use super::*;

    /// How many instances [`many_cards`] makes.
    pub(in crate::cmd::brushsym) const COUNT: usize = 100;

    fn instance(d: &mut Document, symbol: &str) -> Node {
        let kind = NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY };
        Node::new(d.alloc_id(), kind)
    }

    /// A document with [`COUNT`] instances of the dynamic symbol Card, whose art shows Dot and Moon, and with as
    /// many plain symbols named Star 0, Star 1 and so on. Card is the last symbol, so that a search for it passes
    /// all the others.
    pub(in crate::cmd::brushsym) fn many_cards() -> (Document, Vec<NodeId>) {
        let mut d = Document::new(100.0, 100.0);
        for name in (0..COUNT).map(|i| format!("Star {i}")).chain(["Dot", "Moon"].map(String::from)) {
            let art = Arc::new(Node::group(d.alloc_id(), vec![]));
            d.symbols.push(Symbol { name, art, dynamic: false });
        }
        let nested = ["Dot", "Moon"].map(|symbol| Arc::new(instance(&mut d, symbol)));
        let art = Arc::new(Node::group(d.alloc_id(), nested.to_vec()));
        d.symbols.push(Symbol { name: "Card".into(), art, dynamic: true });
        let layer = d.layers[0].id;
        let mut ids = vec![];
        for _ in 0..COUNT {
            let card = instance(&mut d, "Card");
            ids.push(card.id);
            d.insert(Some(layer), usize::MAX, card).unwrap();
        }
        (d, ids)
    }

    /// The replacement of the first nested symbol of Card by `symbol`.
    fn swaps(symbol: &str) -> Vec<SymbolSwap> {
        vec![SymbolSwap { path: vec![0], symbol: symbol.into(), scale: [1.0, 1.0] }]
    }

    /// A document whose stored variants can't be read keeps them as they are, and each replacement in it makes an
    /// ordinary symbol of its own.
    #[test]
    fn replacements_make_separate_symbols_when_variant_metadata_is_malformed() {
        let (mut d, _) = many_cards();
        let malformed = json!([]);
        d.unknown.insert(vectorcraft_doc::SYMBOL_VARIANTS.into(), malformed.clone());
        let (mut known, mut wrap) = (KnownVariants::of(&d), WrapRefreshBudget::new());
        let swaps = swaps("Star 0");
        let first = variant_for(&mut d, &mut known, "Card", &swaps, &mut wrap).unwrap();
        let second = variant_for(&mut d, &mut known, "Card", &swaps, &mut wrap).unwrap();
        assert_eq!([first.as_str(), second.as_str()], ["Card [0: Star 0]", "Card [0: Star 0] 2"]);
        assert_eq!(d.unknown[vectorcraft_doc::SYMBOL_VARIANTS], malformed);
        assert_eq!(d.symbols.len(), COUNT + 5);
    }

    /// Shows another Star in place of the Dot in each of the instances `ids` of Card, and returns the names of the
    /// variants.
    pub(in crate::cmd::brushsym) fn change_each(d: &mut Document, ids: &[NodeId]) -> Vec<String> {
        let (mut known, mut wrap) = (KnownVariants::of(d), WrapRefreshBudget::new());
        let mut names = vec![];
        for (i, id) in ids.iter().enumerate() {
            let name = variant_for(d, &mut known, "Card", &swaps(&format!("Star {i}")), &mut wrap).unwrap();
            show_symbol(d, *id, &name);
            names.push(name);
        }
        names
    }

    /// The symbols that the instances `ids` show.
    fn shown(d: &Document, ids: &[NodeId]) -> Vec<String> {
        let symbol = |id: &NodeId| match &d.node(*id).unwrap().kind {
            NodeKind::SymbolInstance { symbol, .. } => symbol.clone(),
            kind => panic!("a symbol instance: {kind:?}"),
        };
        ids.iter().map(symbol).collect()
    }

    /// Replacing a nested symbol in many instances, each by another symbol, reads the document's symbols a few
    /// times, not once for each instance. An instance with replacements that another one has shows its variant.
    #[test]
    fn many_instances_get_their_variants_with_a_few_reads_of_the_symbols() {
        let (mut d, ids) = many_cards();
        let before = symbols_read();
        let names = change_each(&mut d, &ids);
        let read = symbols_read() - before;
        assert!(read <= 10 * d.symbols.len(), "{read} symbols read, {} in the document", d.symbols.len());
        assert_eq!(names, (0..COUNT).map(|i| format!("Card [0: Star {i}]")).collect::<Vec<_>>());
        assert_eq!(shown(&d, &ids), names);

        assert_eq!(change_each(&mut d, &ids), names);
        assert_eq!((d.symbol_variants().len(), d.symbols.len()), (COUNT, 2 * COUNT + 3));
        let variants = VariantLookup::default();
        let before = symbols_read();
        let changed = ids.iter().filter(|id| instance_changed(&d, &variants, d.node(**id).unwrap())).count();
        let read = symbols_read() - before;
        assert_eq!(changed, COUNT);
        assert!(read <= d.symbols.len(), "{read} symbols read, {} in the document", d.symbols.len());
    }

    /// The variants of a renamed symbol take their new names together: one walk of the document shows all of them
    /// under these names.
    #[test]
    fn many_variants_take_their_new_names_in_one_walk() {
        let (mut d, ids) = many_cards();
        change_each(&mut d, &ids);
        let card = d.symbols.iter_mut().find(|sym| sym.name == "Card").unwrap();
        card.name = "Badge".into();
        d.rename_in_symbol_variants("Card", "Badge");
        let before = RENAME_WALKS.with(Cell::get);
        rename_variants(&mut d, "Badge");
        assert_eq!(RENAME_WALKS.with(Cell::get) - before, 1);
        let names: Vec<String> = (0..COUNT).map(|i| format!("Badge [0: Star {i}]")).collect();
        assert_eq!(shown(&d, &ids), names);
        let variants = VariantLookup::default();
        assert_eq!(names.iter().map(|name| variants.base(&d, name)).collect::<Vec<_>>(), vec![Some("Badge"); COUNT]);
        assert_eq!(d.symbols.iter().filter(|sym| sym.name.starts_with("Card")).count(), 0);
        // Nothing is renamed again when the names are right.
        rename_variants(&mut d, "Badge");
        assert_eq!(RENAME_WALKS.with(Cell::get) - before, 1);
    }

    /// A variant can take the name that another one has until then. Each instance goes on showing its own.
    #[test]
    fn a_variant_can_take_the_old_name_of_another_one() {
        let (mut d, ids) = many_cards();
        let art = d.symbols.iter().find(|sym| sym.name == "Card").unwrap().art.clone();
        // Two variants that are stored under other names than those of their replacements.
        for (i, name, star) in [(0, "Card [0: Star 0]", "Star 2"), (1, "Card [0: Star 1]", "Star 0")] {
            d.symbols.push(Symbol { name: name.into(), art: art.clone(), dynamic: true });
            d.set_symbol_variant(name, Some(&SymbolVariant { of: "Card".into(), swaps: swaps(star) }));
            show_symbol(&mut d, ids[i], name);
        }
        rename_variants(&mut d, "Card");
        assert_eq!(shown(&d, &ids[..3]), ["Card [0: Star 2]", "Card [0: Star 0]", "Card"]);
        let replaced_by = |name: &str| d.symbol_variant(name).map(|v| v.swaps[0].symbol.clone());
        let stored = ["Card [0: Star 0]", "Card [0: Star 1]", "Card [0: Star 2]"].map(replaced_by);
        assert_eq!(stored, [Some("Star 0".to_string()), None, Some("Star 2".to_string())]);
        assert_eq!(
            d.symbols.iter().skip(COUNT + 2).map(|sym| sym.name.as_str()).collect::<Vec<_>>(),
            ["Card", "Card [0: Star 2]", "Card [0: Star 0]"]
        );
    }

    /// Where two symbols have the name of a variant, the first one takes the variant's new name and the other goes.
    /// The instances of the variant show the first one.
    #[test]
    fn a_renamed_variant_keeps_its_first_definition() {
        let (mut d, ids) = many_cards();
        let (old, new) = ("Old Card", "Card [0: Star 0]");
        let base = d.symbol("Card").unwrap().art.clone();
        let v = SymbolVariant { of: "Card".into(), swaps: swaps("Star 0") };
        let first = d.art_with_swaps(&base, &v.swaps);
        assert_ne!(first, base);
        for art in [&first, &base] {
            d.symbols.push(Symbol { name: old.into(), art: art.clone(), dynamic: true });
        }
        d.set_symbol_variant(old, Some(&v));
        show_symbol(&mut d, ids[0], old);

        rename_variants(&mut d, "Card");

        assert_eq!(shown(&d, &ids[..1]), [new]);
        let named = |name: &str| d.symbols.iter().filter(|s| s.name == name).map(|s| s.art.clone()).collect::<Vec<_>>();
        assert_eq!((named(old), named(new)), (vec![], vec![first]));
        assert_eq!(d.symbol_variant(new), Some(v));
    }
}
