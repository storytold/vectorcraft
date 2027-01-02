//! Symbol instances nested in a dynamic symbol's art, replaced by another symbol for one instance of
//! the dynamic symbol
//! (<https://web.archive.org/web/20210601162814/https://helpx.adobe.com/pdf/illustrator_reference.pdf#page=185>).
//!
//! An instance with such a replacement draws a *variant* of its symbol: a symbol of
//! [`Document::symbols`] whose art is the base symbol's with the replacements in it, so everything
//! that draws, measures or exports an instance reads the variant like any other symbol. What makes a
//! symbol a variant is stored under [`SYMBOL_VARIANTS`], keyed by the variant's name. The engine
//! works a variant's art out again when the base symbol changes, and the Symbols panel lists the
//! base symbol only.

use craft_geom::Affine;
use serde::{Deserialize, Serialize};
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::symbol_overrides::{part, part_mut, short_path};
use crate::{ChangedMasks, Document, Node, NodeId, NodeKind, StoredRoot, Symbol, SymbolBoxes};

/// Document unknown key: `{ variantName: {of, swaps: [{path, symbol, scale}]} }`.
pub const SYMBOL_VARIANTS: &str = "symbolVariants";

/// The name of each variant's base symbol, by the variant's name ([`Document::variant_bases`]).
pub type VariantBases = HashMap<String, String>;

/// One nested instance replaced in a variant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SymbolSwap {
    /// The nested instance in the base symbol's art, as [`crate::symbol_overrides::part`] names it.
    #[serde(deserialize_with = "short_path")]
    pub path: Vec<u32>,
    /// The symbol drawn in its place.
    pub symbol: String,
    /// What the replacement's transform scales the nested instance's by, across and down: their
    /// symbols' natural sizes as a ratio. Redefining either symbol at another size changes it with that size.
    pub scale: [f64; 2],
}

/// What makes a symbol a variant of another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SymbolVariant {
    /// The base symbol's name.
    pub of: String,
    /// The replaced nested instances, in the order of their paths.
    pub swaps: Vec<SymbolSwap>,
}

/// Name each unnamed source of the Template Repeaters in art `n` that draws a variant after its base
/// symbol, so that it matches its area in a document without the variant's link. `base` gives the
/// name of a variant's base symbol, and `None` for any other symbol. `masks` is for all the trees of
/// one pass, whose objects go on sharing their opacity masks.
pub fn name_template_sources_with<'b>(n: &mut Node, base: &dyn Fn(&str) -> Option<&'b str>, masks: &mut ChangedMasks) {
    name_own_sources(n, base);
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        let named = masks.changed(&mask.art, |art, masks| {
            let mut art = art.clone();
            name_template_sources_in_with(&mut art, base, masks).then_some(art)
        });
        if let Some(art) = named {
            mask.art = art;
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        name_template_sources_in_with(c, base, masks);
    }
}

/// [`name_template_sources_with`] of shared art, which stays shared when it holds no such source.
pub fn name_template_sources_in<'b>(art: &mut Arc<Node>, base: &dyn Fn(&str) -> Option<&'b str>) {
    name_template_sources_in_with(art, base, &mut ChangedMasks::default());
}

/// [`name_template_sources_in`] for one tree of a pass over several, with `masks` for all of them.
/// Returns whether the art holds such a source.
pub fn name_template_sources_in_with<'b>(art: &mut Arc<Node>, base: &dyn Fn(&str) -> Option<&'b str>, masks: &mut ChangedMasks) -> bool {
    // A second handle, so only the nodes on the way to such a source are copied.
    let mut named = Arc::clone(art);
    if matches!(&art.kind, NodeKind::Repeat(r) if r.template_layout() && r.source.iter().any(|s| unnamed_source_base(s, base).is_some())) {
        name_own_sources(Arc::make_mut(&mut named), base);
    }
    let mask = art.extras().mask.as_deref().and_then(|mask| {
        masks.changed(&mask.art, |art, masks| {
            let mut art = art.clone();
            name_template_sources_in_with(&mut art, base, masks).then_some(art)
        })
    });
    if let Some(new) = mask
        && let Some(mask) = Arc::make_mut(&mut named).extras_if_any().and_then(|e| e.mask.as_deref_mut())
    {
        mask.art = new;
    }
    for i in 0..named.children().map_or(0, Vec::len) {
        let Some(mut child) = named.children().and_then(|children| children.get(i)).cloned() else { continue };
        if name_template_sources_in_with(&mut child, base, masks)
            && let Some(slot) = Arc::make_mut(&mut named).children_mut().and_then(|children| children.get_mut(i))
        {
            *slot = child;
        }
    }
    let found = !Arc::ptr_eq(&named, art);
    if found {
        *art = named;
    }
    found
}

/// Name the unnamed sources of `n`, when that is a Template Repeater, as [`name_template_sources_with`] does.
fn name_own_sources<'b>(n: &mut Node, base: &dyn Fn(&str) -> Option<&'b str>) {
    if let NodeKind::Repeat(r) = &mut n.kind
        && r.template_layout()
    {
        for source in &mut r.source {
            if let Some(name) = unnamed_source_base(source, base) {
                Arc::make_mut(source).name = Some(name.to_string());
            }
        }
    }
}

/// The base symbol's name of the variant that unnamed instance `n` draws; `None` for any other object.
fn unnamed_source_base<'b>(n: &Node, base: &dyn Fn(&str) -> Option<&'b str>) -> Option<&'b str> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    base(symbol).filter(|_| n.name.as_deref().is_none_or(str::is_empty))
}

/// The symbols referenced by instances and, when requested, inline graphics, including in opacity masks.
pub fn art_symbol_references(n: &Node, inline_graphics: bool) -> Vec<&str> {
    let mut out = vec![];
    crate::swatches::walk_with_masks(n, &mut |c| match &c.kind {
        NodeKind::SymbolInstance { symbol, .. } => out.push(symbol.as_str()),
        NodeKind::Text(t) if inline_graphics => out.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.as_str())),
        _ => {}
    });
    out
}

/// The variant that `value` of [`SYMBOL_VARIANTS`] describes; `None` when it does not read.
fn read_variant(value: &serde_json::Value) -> Option<SymbolVariant> {
    #[cfg(test)]
    tests::VARIANTS_READ.with(|n| n.set(n.get() + 1));
    SymbolVariant::deserialize(value).ok()
}

/// The symbols and stored variants of a document by name, for work that goes through many of them:
/// the symbols' names are read once, by the first lookup that needs them, and each stored variant once,
/// by the first lookup of its name. It answers for that document only. After it has answered, a variant
/// is changed with [`Self::set`], a symbol added at the end is noted with [`Self::added`], and no symbol
/// may be renamed, moved or removed.
#[derive(Debug, Default)]
pub struct VariantLookup {
    /// The place in [`Document::symbols`] of the first symbol of each name.
    pub(crate) places: OnceCell<Arc<HashMap<String, usize>>>,
    /// The stored variants looked up so far, by the variant's name; `None` for one that does not read.
    stored: RefCell<HashMap<String, Option<Arc<SymbolVariant>>>>,
    /// The first number after each name that [`Self::unique_name`] has not found taken.
    next: RefCell<HashMap<String, usize>>,
}

impl VariantLookup {
    /// The variant stored for symbol `name`, when it reads.
    fn stored(&self, doc: &Document, name: &str) -> Option<Arc<SymbolVariant>> {
        let value = doc.unknown.get(SYMBOL_VARIANTS)?.get(name)?;
        if let Some(known) = self.stored.borrow().get(name) {
            return known.clone();
        }
        let v = read_variant(value).map(Arc::new);
        self.stored.borrow_mut().insert(name.to_string(), v.clone());
        v
    }

    /// The place in [`Document::symbols`] of the first symbol of each name. The first call reads the names, and the
    /// later ones answer from them, with the symbols noted with [`Self::added`] since. No symbol may be renamed,
    /// moved or removed in between.
    pub(crate) fn places(&self, doc: &Document) -> &Arc<HashMap<String, usize>> {
        self.places.get_or_init(|| Arc::new(doc.symbol_names()))
    }

    /// The place in [`Document::symbols`] of the first symbol named `name`.
    pub fn place(&self, doc: &Document, name: &str) -> Option<usize> {
        self.places(doc).get(name).copied()
    }

    /// [`Document::symbol_boxes`] that find the symbols of `doc` as this lookup does, without reading their
    /// names again.
    pub fn symbol_boxes<'d>(&self, doc: &'d Document) -> SymbolBoxes<'d> {
        doc.symbol_boxes().with_names(self.places(doc))
    }

    /// The first symbol of `doc` named `name`.
    pub fn symbol<'d>(&self, doc: &'d Document, name: &str) -> Option<&'d Symbol> {
        doc.symbols.get(self.place(doc, name)?)
    }

    /// [`Document::variant_base`].
    pub fn base<'d>(&self, doc: &'d Document, name: &str) -> Option<&'d str> {
        let v = self.stored(doc, name)?;
        if v.of == name || self.stored(doc, &v.of).is_some() {
            return None;
        }
        self.symbol(doc, &v.of).map(|s| s.name.as_str())
    }

    /// [`Document::base_symbol`].
    pub fn base_symbol<'d>(&self, doc: &'d Document, name: &'d str) -> &'d str {
        self.base(doc, name).unwrap_or(name)
    }

    /// Is the art at `root` of `doc` a symbol variant's ([`Self::base`])? It is worked out from its base
    /// symbol's art, so its objects are drawn but never listed or changed by their ids.
    pub fn is_variant_art(&self, doc: &Document, root: StoredRoot) -> bool {
        matches!(root, StoredRoot::Symbol(i) if doc.symbols.get(i).is_some_and(|s| self.base(doc, &s.name).is_some()))
    }

    /// What makes symbol `name` a variant, as [`Document::symbol_variant`] gives it.
    pub fn variant(&self, doc: &Document, name: &str) -> Option<Arc<SymbolVariant>> {
        self.base(doc, name)?;
        self.stored(doc, name)
    }

    /// [`Document::set_symbol_variant`], which the lookups that follow take in.
    pub fn set(&mut self, doc: &mut Document, name: &str, v: Option<&SymbolVariant>) {
        doc.set_symbol_variant(name, v);
        self.stored.get_mut().remove(name);
    }

    /// Note the symbol just added at the end of [`Document::symbols`].
    pub fn added(&mut self, doc: &Document) {
        if let (Some(places), Some(last)) = (self.places.get_mut(), doc.symbols.last()) {
            Arc::make_mut(places).entry(last.name.clone()).or_insert(doc.symbols.len() - 1);
        }
    }

    /// [`Document::unique_symbol_name`].
    pub fn unique_name(&self, doc: &Document, base: &str) -> String {
        let taken = |name: &str| {
            #[cfg(test)]
            tests::NAMES_TRIED.with(|n| n.set(n.get() + 1));
            self.place(doc, name).is_some()
        };
        if !taken(base) {
            return base.to_string();
        }
        let mut next = self.next.borrow_mut();
        let from = next.get(base).copied().unwrap_or(2);
        let free = (from..).map(|i| (i, format!("{base} {i}"))).find(|(_, name)| !taken(name));
        let Some((i, name)) = free else { return base.to_string() };
        next.insert(base.to_string(), i);
        name
    }

    /// [`Document::symbols_hold`].
    pub fn symbols_hold<'a>(&self, doc: &'a Document, names: impl IntoIterator<Item = &'a str>, of: &str) -> bool {
        let mut todo: Vec<&str> = names.into_iter().collect();
        let mut seen = HashSet::new();
        while let Some(name) = todo.pop() {
            if !seen.insert(name) {
                continue;
            }
            if name == of || self.base(doc, name) == Some(of) {
                return true;
            }
            todo.extend(self.symbol(doc, name).into_iter().flat_map(|s| art_symbol_references(&s.art, false)));
        }
        false
    }

    /// [`Document::art_with_swaps`].
    pub fn art_with_swaps(&self, doc: &Document, art: &Arc<Node>, swaps: &[SymbolSwap]) -> Arc<Node> {
        let mut out = art.clone();
        for swap in swaps {
            let nested = part(&out, &swap.path).map(|n| &n.kind);
            let Some(NodeKind::SymbolInstance { symbol: old, xf }) = nested else { continue };
            if *old == swap.symbol || self.place(doc, &swap.symbol).is_none() {
                continue;
            }
            let placed = *xf * Affine::scale_non_uniform(swap.scale[0], swap.scale[1]);
            let Some(n) = part_mut(Arc::make_mut(&mut out), &swap.path) else { continue };
            if let NodeKind::SymbolInstance { symbol, xf } = &mut n.kind {
                symbol.clone_from(&swap.symbol);
                *xf = placed;
            }
            // The nested instance's own changes name objects of the old symbol's art.
            if !n.extras().symbol_overrides.is_empty() {
                n.extras_mut().symbol_overrides.clear();
            }
        }
        out
    }

    /// [`Document::variant_holds`].
    pub fn holds(&self, doc: &Document, art: &Node, v: &SymbolVariant) -> bool {
        let Some(base) = self.symbol(doc, &v.of).filter(|s| s.dynamic) else { return false };
        if !v.swaps.iter().all(|swap| self.place(doc, &swap.symbol).is_some()) {
            return false;
        }
        // The replaced objects by the path of the group they are in, as their places in it.
        let mut swapped: HashMap<&[u32], HashSet<usize>> = HashMap::new();
        for swap in &v.swaps {
            match swap.path.split_last() {
                Some((last, parents)) if !swapped.entry(parents).or_default().insert(*last as usize) => return false,
                None if v.swaps.len() > 1 => return false,
                _ => {}
            }
        }
        // Does `swap` put `copy` where `own` stands? The art itself is replaced at an empty path.
        let replaced = |own: &Node, copy: &Node, swap: &SymbolSwap| match (&own.kind, &copy.kind) {
            (NodeKind::SymbolInstance { symbol: own, xf }, NodeKind::SymbolInstance { symbol: copy, xf: placed }) => {
                // [`Self::art_with_swaps`] leaves an instance of the new symbol as it is.
                let [sx, sy] = if own == copy { [1.0, 1.0] } else { swap.scale };
                let moved = (*xf * Affine::scale_non_uniform(sx, sy)).as_coeffs();
                let [a, b, c, d, ..] = moved;
                // An `.ai` file keeps ten decimals of `xf`, and the scale multiplies what they leave
                // out. A share of the axis's length bounds that for an instance scaled to almost nothing.
                let axis = |scale: f64, length: f64| 1e-6 + (1e-10 * scale.abs()).min(1e-4 * length);
                let (across, down) = (axis(sx, a.hypot(b)), axis(sy, c.hypot(d)));
                let tolerances = [across, across, down, down, 1e-6, 1e-6];
                moved.iter().zip(placed.as_coeffs()).zip(tolerances).all(|((m, p), tolerance)| (m - p).abs() < tolerance)
            }
            _ => false,
        };
        let alike = |own: &Node, copy: &Node| match (&own.kind, &copy.kind) {
            (NodeKind::SymbolInstance { symbol: own, .. }, NodeKind::SymbolInstance { symbol: copy, .. }) => own == copy,
            (own, copy) => std::mem::discriminant(own) == std::mem::discriminant(copy),
        };
        // Each group on the paths is compared once, however many of its objects are replaced.
        let mut compared: HashSet<&[u32]> = HashSet::new();
        v.swaps.iter().all(|swap| {
            let (Some(own), Some(copy)) = (part(&base.art, &swap.path), part(art, &swap.path)) else { return false };
            replaced(own, copy, swap)
                && (0..swap.path.len()).all(|depth| {
                    let path = &swap.path[..depth];
                    if !compared.insert(path) {
                        return true;
                    }
                    let children = |art| part(art, path).and_then(Node::children);
                    let (Some(own), Some(copy)) = (children(&base.art), children(art)) else { return false };
                    let here = swapped.get(path);
                    own.len() == copy.len()
                        && own.iter().zip(copy).enumerate().all(|(i, (own, copy))| here.is_some_and(|at| at.contains(&i)) || alike(own, copy))
                })
        }) && !self.symbols_hold(doc, v.swaps.iter().map(|swap| swap.symbol.as_str()), &v.of)
    }
}

impl Document {
    /// The variant stored for symbol `name`, when it reads.
    fn stored_variant(&self, name: &str) -> Option<SymbolVariant> {
        read_variant(self.unknown.get(SYMBOL_VARIANTS)?.get(name)?)
    }

    /// The symbol that `name` is a variant of; `None` for an ordinary symbol. A stored variant that
    /// does not read, or whose base symbol is missing or is a variant itself, counts as an ordinary
    /// symbol. It searches the symbols for the base symbol: look many names up with a [`VariantLookup`].
    pub fn variant_base(&self, name: &str) -> Option<&str> {
        let of = self.stored_variant(name)?.of;
        let base = self.symbols.iter().find(|s| {
            #[cfg(any(test, feature = "symbol-read-count"))]
            crate::symbols::SYMBOLS_READ.with(|c| c.set(c.get() + 1));
            s.name == of
        })?;
        (of != name && self.stored_variant(&of).is_none()).then_some(base.name.as_str())
    }

    /// The symbol the Symbols panel shows for symbol `name`: its base when `name` is a variant, else
    /// `name` itself.
    pub fn base_symbol<'a>(&'a self, name: &'a str) -> &'a str {
        self.variant_base(name).unwrap_or(name)
    }

    /// The symbols the Symbols panel lists: every symbol but the variants, in the document's order.
    pub fn listed_symbols(&self) -> impl Iterator<Item = &Symbol> {
        let variants = VariantLookup::default();
        self.symbols.iter().filter(move |s| variants.base(self, &s.name).is_none())
    }

    /// What makes symbol `name` a variant; `None` for an ordinary symbol.
    pub fn symbol_variant(&self, name: &str) -> Option<SymbolVariant> {
        self.variant_base(name)?;
        self.stored_variant(name)
    }

    /// Does `n` hold an instance of symbol `name` (opacity masks included), directly or through the
    /// art of the symbols it holds instances of? An instance of a variant of `name` counts as one of
    /// `name`.
    pub fn art_holds_symbol(&self, n: &Node, name: &str) -> bool {
        VariantLookup::default().symbols_hold(self, art_symbol_references(n, false), name)
    }

    /// Is one of the symbols `names` symbol `of` (or a variant of it), or does its art hold an instance
    /// of `of`, directly or through the symbols it nests?
    pub fn symbols_hold<'a>(&'a self, names: impl IntoIterator<Item = &'a str>, of: &str) -> bool {
        VariantLookup::default().symbols_hold(self, names, of)
    }

    /// Can a symbol with art `art` be the variant `v`? Its base symbol must be a dynamic symbol that no
    /// replacement is or holds, and the document must have every replacement's symbol. The paths of `v`
    /// must still name the objects of the base symbol's art that they name in `art`. The objects beside
    /// each one on the path must be of the same kinds. Those that are not replaced must show the same
    /// symbols, and each replaced one must stand where its replacement does. Two replacements of one
    /// object never hold.
    pub fn variant_holds(&self, art: &Node, v: &SymbolVariant) -> bool {
        VariantLookup::default().holds(self, art, v)
    }

    /// Make each stored variant that does not hold with all the others stored an ordinary symbol
    /// ([`Self::variant_holds`]), its art as it is. One pass is enough: with fewer variants, no other
    /// one stops holding.
    pub fn drop_broken_variants(&mut self) {
        let Some(stored) = self.unknown.get(SYMBOL_VARIANTS).and_then(|m| m.as_object()) else { return };
        let variants = VariantLookup::default();
        let holds = |name: &str| {
            let (Some(v), Some(sym)) = (variants.variant(self, name), variants.symbol(self, name)) else { return false };
            variants.holds(self, &sym.art, &v)
        };
        let broken: Vec<String> = stored.keys().filter(|name| !holds(name)).cloned().collect();
        for name in broken {
            self.set_symbol_variant(&name, None);
        }
    }

    /// The document's variants with their names, in name order (empty for most documents).
    pub fn symbol_variants(&self) -> Vec<(String, SymbolVariant)> {
        let Some(m) = self.unknown.get(SYMBOL_VARIANTS).and_then(|m| m.as_object()) else { return vec![] };
        let variants = VariantLookup::default();
        let variant = |n: &String| {
            let v = variants.variant(self, n)?;
            Some((n.clone(), SymbolVariant::clone(&v)))
        };
        m.keys().filter(|n| variants.place(self, n).is_some()).filter_map(variant).collect()
    }

    /// The base symbols of the document's variants.
    pub fn variant_bases(&self) -> VariantBases {
        self.symbol_variants().into_iter().map(|(name, v)| (name, v.of)).collect()
    }

    /// The names of symbol `name` and of its variants.
    pub fn symbol_family(&self, name: &str) -> HashSet<String> {
        std::iter::once(name.to_string()).chain(self.symbol_variants().into_iter().filter(|(_, v)| v.of == name).map(|(n, _)| n)).collect()
    }

    /// The objects of the base symbols' art that the objects `ids` of their variants' art are copies of, by
    /// the ids of the copies. An id that is in no variant's art is left out, and the first variant in name
    /// order counts for one that several of them hold.
    pub fn variant_sources(&self, ids: &HashSet<NodeId>) -> HashMap<NodeId, NodeId> {
        /// Adds the sources of `copy` and of the objects in it, until `sources` has one for each of `ids`.
        /// Returns whether it has.
        fn add(copy: &Node, own: &Node, ids: &HashSet<NodeId>, sources: &mut HashMap<NodeId, NodeId>) -> bool {
            if ids.contains(&copy.id) {
                sources.entry(copy.id).or_insert(own.id);
            }
            if sources.len() == ids.len() {
                return true;
            }
            if let (Some(copy), Some(own)) = (&copy.extras().mask, &own.extras().mask)
                && add(&copy.art, &own.art, ids, sources)
            {
                return true;
            }
            let (copies, own) = (copy.children().into_iter().flatten(), own.children().into_iter().flatten());
            copies.zip(own).any(|(copy, own)| add(copy, own, ids, sources))
        }
        let mut sources = HashMap::new();
        if ids.is_empty() {
            return sources;
        }
        let variants = VariantLookup::default();
        for name in self.unknown.get(SYMBOL_VARIANTS).and_then(|m| m.as_object()).into_iter().flat_map(|m| m.keys()) {
            if let Some(copy) = variants.symbol(self, name)
                && let Some(v) = variants.variant(self, name)
                && let Some(own) = variants.symbol(self, &v.of)
                && add(&copy.art, &own.art, ids, &mut sources)
            {
                break;
            }
        }
        sources
    }

    /// Make symbol `name` the variant `v`, or an ordinary symbol with `None`. The map goes when it is
    /// empty.
    pub fn set_symbol_variant(&mut self, name: &str, v: Option<&SymbolVariant>) {
        match v.and_then(|v| serde_json::to_value(v).ok()) {
            Some(v) => {
                let m = self.unknown.entry(SYMBOL_VARIANTS.to_string()).or_insert_with(|| serde_json::json!({}));
                if let Some(o) = m.as_object_mut() {
                    o.insert(name.into(), v);
                }
            }
            None => {
                let Some(o) = self.unknown.get_mut(SYMBOL_VARIANTS).and_then(|m| m.as_object_mut()) else { return };
                o.remove(name);
                if o.is_empty() {
                    self.unknown.remove(SYMBOL_VARIANTS);
                }
            }
        }
    }

    /// Follow a renamed symbol in the variants of it and in the replacements by it.
    pub fn rename_in_symbol_variants(&mut self, from: &str, to: &str) {
        let Some(o) = self.unknown.get_mut(SYMBOL_VARIANTS).and_then(|m| m.as_object_mut()) else { return };
        let rename = |v: Option<&mut serde_json::Value>| {
            if let Some(v) = v.filter(|v| v.as_str() == Some(from)) {
                *v = to.into();
            }
        };
        for v in o.values_mut() {
            rename(v.get_mut("of"));
            for swap in v.get_mut("swaps").and_then(|s| s.as_array_mut()).into_iter().flatten() {
                rename(swap.get_mut("symbol"));
            }
        }
    }

    /// Symbol `new` in place of the nested instance of symbol `old` at `path`, turned and scaled as
    /// that is, at the new symbol's own size.
    pub fn symbol_swap(&self, path: Vec<u32>, old: &str, new: &str) -> SymbolSwap {
        // Neither natural size is zero ([`Document::symbol_natural_xf`]).
        let ([ow, _, _, oh, ..], [nw, _, _, nh, ..]) = (self.symbol_natural_xf(old).as_coeffs(), self.symbol_natural_xf(new).as_coeffs());
        SymbolSwap { path, symbol: new.into(), scale: [nw / ow, nh / oh] }
    }

    /// `art`, a dynamic symbol's, with `swaps` in it: each nested instance draws its new symbol over
    /// the same place. A replacement whose path names no instance, or whose symbol the document does
    /// not have, is left out.
    pub fn art_with_swaps(&self, art: &Arc<Node>, swaps: &[SymbolSwap]) -> Arc<Node> {
        VariantLookup::default().art_with_swaps(self, art, swaps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// How many stored variants [`read_variant`] has read on this thread.
        pub(super) static VARIANTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// How many names [`VariantLookup::unique_name`] has looked up on this thread.
        pub(super) static NAMES_TRIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn instance(id: u64, symbol: &str) -> Arc<Node> {
        Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::scale(2.0) }))
    }

    /// Naming the source of a Template Repeater in an opacity mask that the objects of several trees share
    /// makes one copy of the mask, which they share.
    #[test]
    fn a_template_source_in_a_shared_opacity_mask_is_named_once_for_all_its_objects() {
        use crate::repeater::{RepeaterGeometry, RepeaterGrid};

        let mut grid = RepeaterGrid::for_source(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
        grid.geometry = RepeaterGeometry::Template;
        let kind = crate::RepeatKind::Repeater(Box::new(grid));
        let repeater = Node::new(NodeId(3), NodeKind::Repeat(crate::RepeatSpec { kind, source: vec![instance(4, "Card variant")] }));
        let mask = crate::OpacityMask::new(repeater, true);
        let masked = |id| Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone())));
        let (mut objects, mut roots) = ([masked(10), masked(11)], [Arc::new(masked(12)), Arc::new(masked(13))]);

        let base = |name: &str| (name == "Card variant").then_some("Card");
        let mut masks = ChangedMasks::default();
        objects.iter_mut().for_each(|n| name_template_sources_with(n, &base, &mut masks));
        assert_eq!(roots.each_mut().map(|n| name_template_sources_in_with(n, &base, &mut masks)), [true, true]);

        let art = |n: &Node| n.extras().mask.as_deref().unwrap().art.clone();
        let first = art(&objects[0]);
        assert_eq!([&objects[1], &*roots[0], &*roots[1]].map(|n| Arc::ptr_eq(&art(n), &first)), [true; 3]);
        let NodeKind::Repeat(named) = &first.kind else { panic!("the mask's art is the repeater") };
        assert_eq!(named.source[0].name.as_deref(), Some("Card"));
    }

    /// A document with symbols Card (holding an instance of Dot), Dot, Star and Card's variant.
    fn doc() -> Document {
        let mut d = Document::new(100.0, 100.0);
        for (name, nested) in [("Card", Some("Dot")), ("Dot", None), ("Star", None), ("Card variant", Some("Star"))] {
            let art = Node::group(NodeId(1), nested.map(|n| instance(2, n)).into_iter().collect());
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: true });
        }
        d.unknown.insert(crate::SYMBOL_SIZES.into(), serde_json::json!({ "Dot": [20.0, 20.0], "Star": [40.0, 10.0] }));
        let swaps = vec![d.symbol_swap(vec![0], "Dot", "Star")];
        d.set_symbol_variant("Card variant", Some(&SymbolVariant { of: "Card".into(), swaps }));
        d
    }

    #[test]
    fn a_variant_is_listed_as_its_base_and_follows_renames() {
        let mut d = doc();
        assert_eq!(d.base_symbol("Card variant"), "Card");
        assert_eq!(d.base_symbol("Star"), "Star");
        assert_eq!(d.listed_symbols().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Card", "Dot", "Star"]);
        assert_eq!(d.symbol_family("Card"), HashSet::from(["Card", "Card variant"].map(String::from)));
        d.symbols[0].name = "Badge".into();
        d.rename_in_symbol_variants("Card", "Badge");
        d.symbols[2].name = "Sun".into();
        d.rename_in_symbol_variants("Star", "Sun");
        let v = d.symbol_variant("Card variant").unwrap();
        assert_eq!((v.of.as_str(), v.swaps[0].symbol.as_str()), ("Badge", "Sun"));
        d.set_symbol_variant("Card variant", None);
        assert!(d.unknown.get(SYMBOL_VARIANTS).is_none());
        assert_eq!(d.base_symbol("Card variant"), "Card variant");
    }

    /// A stored variant of a missing symbol, of itself or of another variant is an ordinary symbol.
    #[test]
    fn a_variant_without_an_ordinary_base_is_an_ordinary_symbol() {
        for of in ["Gone", "Card variant", "Dot"] {
            let mut d = doc();
            let v = SymbolVariant { of: "Star".into(), swaps: vec![] };
            d.set_symbol_variant("Dot", Some(&v));
            d.set_symbol_variant("Card variant", Some(&SymbolVariant { of: of.into(), swaps: vec![] }));
            assert_eq!(d.variant_base("Card variant"), None, "{of}");
            assert!(d.listed_symbols().any(|s| s.name == "Card variant"), "{of}");
        }
    }

    /// A stored variant whose replacements do not read is an ordinary symbol in every lookup.
    #[test]
    fn a_variant_that_does_not_read_is_an_ordinary_symbol() {
        let mut d = doc();
        d.unknown.insert(SYMBOL_VARIANTS.into(), serde_json::json!({ "Card variant": { "of": "Card", "swaps": [{ "path": "0" }] } }));
        assert_eq!(d.variant_base("Card variant"), None);
        assert_eq!(d.listed_symbols().count(), 4);
        assert_eq!(d.symbol_family("Card"), HashSet::from(["Card".to_string()]));
        d.set_symbol_variant("Dot", Some(&SymbolVariant { of: "Card variant".into(), swaps: vec![] }));
        assert_eq!(d.variant_base("Dot"), Some("Card variant"), "it can have variants of its own");
    }

    /// The paths of a variant hold while the objects around them stay, and not once an object is put
    /// in front of the replaced one.
    #[test]
    fn a_variants_paths_hold_until_an_object_moves_them() {
        let mut d = doc();
        let v = d.symbol_variant("Card variant").unwrap();
        let art = d.art_with_swaps(&d.symbols[0].art, &v.swaps);
        assert!(d.variant_holds(&art, &v));
        d.symbols[0].art = Arc::new(Node::group(NodeId(1), vec![instance(3, "Star"), instance(2, "Dot")]));
        assert!(!d.variant_holds(&art, &v));
        let two = d.art_with_swaps(&Arc::new(Node::group(NodeId(1), vec![instance(2, "Dot"), instance(3, "Star")])), &v.swaps);
        assert!(!d.variant_holds(&two, &v), "Dot stands where Star stood");
        let mut turned = Node::group(NodeId(1), vec![instance(2, "Dot")]);
        if let NodeKind::SymbolInstance { xf, .. } = &mut Arc::make_mut(&mut turned.children_mut().unwrap()[0]).kind {
            *xf = Affine::translate((30.0, 0.0)) * *xf;
        }
        d.symbols[0].art = Arc::new(turned);
        assert!(!d.variant_holds(&art, &v), "another Dot, elsewhere");
    }

    /// A variant holds only while its base symbol is dynamic and no replacement is the base symbol or
    /// holds it, directly, in an opacity mask, through another symbol or as another variant of it.
    #[test]
    fn a_variant_of_a_static_symbol_or_with_its_base_in_a_replacement_does_not_hold() {
        let mut d = doc();
        let v = d.symbol_variant("Card variant").unwrap();
        let art = d.art_with_swaps(&d.symbols[0].art, &v.swaps);
        d.symbols[0].dynamic = false;
        assert!(!d.variant_holds(&art, &v), "static");
        d.symbols[0].dynamic = true;
        assert!(d.variant_holds(&art, &v));
        let holding = |name: &str| Arc::new(Node::group(NodeId(1), vec![instance(2, name)]));
        let mut masked = Node::group(NodeId(1), vec![]);
        masked.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(Arc::unwrap_or_clone(instance(2, "Card")), true)));
        d.symbols.push(Symbol { name: "Tile".into(), art: holding("Card"), dynamic: false });
        for art_of_star in [holding("Card"), Arc::new(masked), holding("Tile"), holding("Card variant")] {
            d.symbols[2].art = art_of_star;
            assert!(!d.variant_holds(&art, &v), "{:?}", d.symbols[2].art);
        }
        // Symbols that hold each other are looked at once.
        (d.symbols[2].art, d.symbols[4].art) = (holding("Tile"), holding("Star"));
        assert!(d.variant_holds(&art, &v));
        assert!(d.art_holds_symbol(&d.symbols[2].art, "Star"));
        assert!(!d.art_holds_symbol(&d.symbols[2].art, "Dot"));
    }

    /// A variant does not hold in a document without the symbol of one of its replacements.
    #[test]
    fn a_variant_with_a_missing_replacement_symbol_does_not_hold() {
        let mut d = doc();
        let v = d.symbol_variant("Card variant").unwrap();
        let art = d.art_with_swaps(&d.symbols[0].art, &v.swaps);
        assert!(d.variant_holds(&art, &v));
        d.symbols[2].name = "Star 2".into();
        assert!(!d.variant_holds(&art, &v));
    }

    /// A replacement that another stored variant makes an instance of the base symbol ends the first
    /// one's link, whichever was stored first. The other one stays linked, and no art changes.
    #[test]
    fn a_variant_broken_by_another_one_becomes_an_ordinary_symbol() {
        let mut d = doc();
        let swap =
            |symbol: &str| SymbolVariant { of: "Card".into(), swaps: vec![SymbolSwap { path: vec![0], symbol: symbol.into(), scale: [1.0, 1.0] }] };
        let art = Arc::new(Node::group(NodeId(1), vec![instance(2, "Card variant")]));
        d.symbols.push(Symbol { name: "Outer".into(), art: art.clone(), dynamic: true });
        d.set_symbol_variant("Card variant", None);
        assert!(d.variant_holds(&art, &swap("Card variant")), "the replacement is an ordinary symbol so far");
        d.set_symbol_variant("Outer", Some(&swap("Card variant")));
        d.set_symbol_variant("Card variant", Some(&swap("Star")));
        let symbols = d.symbols.clone();
        d.drop_broken_variants();
        assert_eq!(d.symbol_variants(), [("Card variant".to_string(), swap("Star"))]);
        assert_eq!(d.symbols, symbols);
    }

    /// A much larger replacement of a tiny nested instance holds when both matrices are rounded to ten
    /// decimals, as an `.ai` file keeps them, and not where the instance has another size.
    #[test]
    fn a_replacement_scaled_up_holds_after_its_matrices_are_rounded() {
        let mut d = doc();
        let rounded = |v: f64| (v * 1e10).round() / 1e10;
        let placed = |symbol: &str, scale: f64| {
            let art = NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::scale(scale) };
            Arc::new(Node::group(NodeId(1), vec![Arc::new(Node::new(NodeId(2), art))]))
        };
        let (own, ratio) = (0.000_012_345_678_912_3, 100_000.0);
        let v = SymbolVariant { of: "Card".into(), swaps: vec![SymbolSwap { path: vec![0], symbol: "Star".into(), scale: [ratio, ratio] }] };
        let art = placed("Star", rounded(own * ratio));
        d.symbols[0].art = placed("Dot", rounded(own));
        assert!(d.variant_holds(&art, &v));
        d.symbols[0].art = placed("Dot", rounded(own * 1.001));
        assert!(!d.variant_holds(&art, &v), "another size");
    }

    /// Thousands of replacements in one group are compared in one pass over it, and two of the same
    /// object do not hold.
    #[test]
    fn many_replacements_in_one_group_hold_and_repeated_ones_do_not() {
        const COUNT: u32 = 20_000;
        let mut d = doc();
        d.symbols[0].art = Arc::new(Node::group(NodeId(1), (0..COUNT).map(|i| instance(2 + u64::from(i), "Dot")).collect()));
        let swaps = (0..COUNT).map(|i| SymbolSwap { path: vec![i], symbol: "Star".into(), scale: [1.0, 1.0] }).collect();
        let mut v = SymbolVariant { of: "Card".into(), swaps };
        let art = d.art_with_swaps(&d.symbols[0].art, &v.swaps);
        assert!(d.variant_holds(&art, &v));
        v.swaps.push(v.swaps[0].clone());
        assert!(!d.variant_holds(&art, &v));
    }

    /// Work that goes through every symbol or variant reads the document's symbols once or twice, not
    /// once for each of them.
    #[test]
    fn many_variants_are_looked_up_with_one_read_of_the_symbols() {
        const COUNT: usize = 100;
        let holding = |name: &str| Arc::new(Node::group(NodeId(1), vec![instance(2, name)]));
        let mut d = Document::new(100.0, 100.0);
        // The base symbol is the last one, so that a search for it passes all the others.
        for i in 0..COUNT {
            let name = format!("Card {i}");
            d.symbols.push(Symbol { name: name.clone(), art: holding("Star"), dynamic: true });
            let swaps = vec![SymbolSwap { path: vec![0], symbol: "Star".into(), scale: [1.0, 1.0] }];
            d.set_symbol_variant(&name, Some(&SymbolVariant { of: "Card".into(), swaps }));
        }
        for (name, art) in [("Star", Arc::new(Node::group(NodeId(1), vec![]))), ("Card", holding("Dot"))] {
            d.symbols.push(Symbol { name: name.into(), art, dynamic: true });
        }
        let few = |what: &str, work: &mut dyn FnMut()| {
            let before = crate::symbols::symbols_read();
            work();
            let read = crate::symbols::symbols_read() - before;
            assert!(read <= 2 * (COUNT + 2), "{what}: {read} symbols read");
        };
        few("listed", &mut || assert_eq!(d.listed_symbols().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Star", "Card"]));
        few("variants", &mut || assert_eq!(d.symbol_variants().len(), COUNT));
        few("holds a missing symbol", &mut || assert!(!d.symbols_hold(d.symbols.iter().map(|s| s.name.as_str()), "Gone")));
        let ids = HashSet::from([NodeId(1), NodeId(2), NodeId(99)]);
        few("sources", &mut || assert_eq!(d.variant_sources(&ids), HashMap::from([(NodeId(1), NodeId(1)), (NodeId(2), NodeId(2))])));
        few("stored object", &mut || assert!(d.stored_node(NodeId(99)).is_none()));
        let sources: Vec<Arc<Node>> = (0..COUNT).map(|i| instance(3, &format!("Card {i}"))).collect();
        let boxes = d.symbol_boxes();
        few("names of template sources", &mut || {
            let names = sources.iter().map(|n| crate::repeater_template::template_name_in(n, |symbol| boxes.base_symbol(symbol)));
            assert_eq!(names.collect::<Vec<_>>(), vec![Some("Card"); COUNT]);
        });
        let mut kept = d.clone();
        few("drop broken", &mut || kept.drop_broken_variants());
        assert_eq!(kept.symbol_variants(), d.symbol_variants());
    }

    /// A lookup gives the free names that the document gives, for a name that was free and for one that has
    /// numbered copies, whether or not a symbol takes the name given before.
    #[test]
    fn a_lookup_gives_the_free_names_that_the_document_gives() {
        let mut d = doc();
        let mut symbols = VariantLookup::default();
        let cases = [
            ("Moon", "Moon", true),
            ("Moon", "Moon 2", false),
            ("Moon", "Moon 2", true),
            ("Moon", "Moon 3", true),
            ("Card", "Card 2", true),
            ("Moon 3", "Moon 3 2", true),
            ("Moon", "Moon 4", false),
            ("Card", "Card 3", false),
        ];
        for (base, name, takes_it) in cases {
            assert_eq!((symbols.unique_name(&d, base).as_str(), d.unique_symbol_name(base).as_str()), (name, name));
            if takes_it {
                d.symbols.push(Symbol { name: name.into(), art: Arc::new(Node::group(NodeId(1), vec![])), dynamic: false });
                symbols.added(&d);
            }
        }
    }

    /// Naming many symbols after one name looks up a few names for each of them, not all the names given before.
    #[test]
    fn many_symbols_of_one_name_are_numbered_with_a_few_lookups_each() {
        const COUNT: usize = 100;
        let mut d = Document::new(100.0, 100.0);
        let mut symbols = VariantLookup::default();
        let before = NAMES_TRIED.with(std::cell::Cell::get);
        for _ in 0..COUNT {
            let name = symbols.unique_name(&d, "Moon");
            d.symbols.push(Symbol { name, art: Arc::new(Node::group(NodeId(1), vec![])), dynamic: false });
            symbols.added(&d);
        }
        let tried = NAMES_TRIED.with(std::cell::Cell::get) - before;
        assert!(tried <= 3 * COUNT, "{tried} names looked up");
        let wanted: Vec<String> = (1..=COUNT).map(|i| if i == 1 { "Moon".to_string() } else { format!("Moon {i}") }).collect();
        assert_eq!(d.symbols.iter().map(|s| s.name.clone()).collect::<Vec<_>>(), wanted);
    }

    /// A lookup that has answered takes in the variants it sets and the symbols it is told of, as the
    /// document's own lookups find them.
    #[test]
    fn a_lookup_takes_in_the_variants_it_sets_and_the_symbols_it_is_told_of() {
        let mut d = doc();
        let mut variants = VariantLookup::default();
        assert_eq!((variants.base(&d, "Card variant"), variants.base_symbol(&d, "Star")), (Some("Card"), "Star"));
        let empty = Arc::new(Node::group(NodeId(1), vec![]));
        for (name, place) in [("Moon", 4), ("Star", 2)] {
            d.symbols.push(Symbol { name: name.into(), art: empty.clone(), dynamic: false });
            variants.added(&d);
            assert_eq!(variants.place(&d, name), Some(place), "the first symbol of the name");
        }
        let swap = |scale: f64| SymbolSwap { path: vec![0], symbol: "Star".into(), scale: [scale, 1.0] };
        let of = |of: &str, swaps: Vec<SymbolSwap>| Some(SymbolVariant { of: of.into(), swaps });
        // A variant of a missing symbol, one of a variant, and one whose scale does not read back are
        // ordinary symbols.
        let steps = [
            ("Moon", of("Card", vec![swap(1.0)]), Some("Card")),
            ("Moon", of("Gone", vec![]), None),
            ("Moon", of("Card variant", vec![]), None),
            ("Card variant", None, Some("Card variant")),
            ("Moon", of("Card", vec![swap(f64::NAN)]), None),
        ];
        for (name, v, base) in steps {
            variants.set(&mut d, name, v.as_ref());
            assert_eq!(variants.base(&d, "Moon"), base, "{v:?}");
            assert_eq!(d.variant_base("Moon"), base, "{v:?}");
            assert_eq!(variants.variant(&d, "Moon").as_deref(), d.symbol_variant("Moon").as_ref(), "{v:?}");
        }
    }

    /// Looking for a stored object reads the variants whose art it passes, and none for an object it
    /// finds before them. One lookup reads each variant once, and only those it is asked for.
    #[test]
    fn only_the_variants_a_lookup_comes_to_are_read() {
        let mut d = Document::new(100.0, 100.0);
        let art = |id: u64| Arc::new(Node::group(NodeId(id), vec![]));
        for (i, name) in ["Card", "Card a", "Star", "Card b", "Card c", "Dot"].into_iter().enumerate() {
            d.symbols.push(Symbol { name: name.into(), art: art(101 + i as u64), dynamic: true });
            if name.starts_with("Card ") {
                d.set_symbol_variant(name, Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
            }
        }
        let read = |work: &mut dyn FnMut()| {
            let before = VARIANTS_READ.with(std::cell::Cell::get);
            work();
            VARIANTS_READ.with(std::cell::Cell::get) - before
        };
        // Card, Star after one variant, Dot after all three, and an object of a variant's art.
        for (id, passed, found) in [(101, 0, true), (103, 1, true), (106, 3, true), (102, 3, false)] {
            assert_eq!(read(&mut || assert_eq!(d.stored_node(NodeId(id)).is_some(), found, "{id}")), passed, "{id}");
        }
        // The sources of objects read the variants up to the last one that holds one of them, each once: all
        // of them when an object is in no variant's art, and none without objects.
        for (ids, copies, passed) in [(vec![101, 102, 104, 105], vec![102, 104, 105], 3), (vec![102], vec![102], 1), (vec![], vec![], 0)] {
            let ids: HashSet<NodeId> = ids.into_iter().map(NodeId).collect();
            let sources: HashMap<NodeId, NodeId> = copies.into_iter().map(|id| (NodeId(id), NodeId(101))).collect();
            assert_eq!(read(&mut || assert_eq!(d.variant_sources(&ids), sources)), passed, "{ids:?}");
        }
        let variants = VariantLookup::default();
        assert_eq!(read(&mut || assert_eq!(variants.base(&d, "Dot"), None)), 0);
        assert_eq!(read(&mut || assert_eq!(variants.base(&d, "Card b"), Some("Card"))), 1);
        assert_eq!(read(&mut || assert!(variants.variant(&d, "Card b").is_some())), 0);
        // One that does not read is looked at once too.
        d.unknown.insert(SYMBOL_VARIANTS.into(), serde_json::json!({ "Card a": { "of": "Card", "swaps": 0 } }));
        let variants = VariantLookup::default();
        let ordinary = || assert_eq!(variants.base(&d, "Card a"), None);
        assert_eq!(read(&mut || (0..2).for_each(|_| ordinary())), 1);
    }

    /// A symbol whose art is one instance has it replaced at an empty path, which holds while that
    /// art is an instance in the same place.
    #[test]
    fn an_empty_path_holds_while_the_art_is_an_instance() {
        let mut d = doc();
        d.symbols[0].art = instance(2, "Dot");
        let v = SymbolVariant { of: d.symbols[0].name.clone(), swaps: vec![SymbolSwap { path: vec![], symbol: "Star".into(), scale: [1.0, 1.0] }] };
        let art = d.art_with_swaps(&d.symbols[0].art, &v.swaps);
        assert!(matches!(&art.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Star"));
        assert!(d.variant_holds(&art, &v));
        d.symbols[0].art = Arc::new(Node::group(NodeId(1), vec![instance(2, "Dot")]));
        assert!(!d.variant_holds(&art, &v), "a group holds the instance");
    }

    /// The new symbol takes the nested instance's place at its own natural size; a path that names no
    /// instance and a missing symbol change nothing.
    #[test]
    fn a_swap_keeps_the_nested_instances_placement() {
        let mut d = doc();
        d.unknown.insert(crate::SYMBOL_SIZES.into(), serde_json::json!({ "Dot": [10.0, 10.0], "Star": [40.0, 10.0] }));
        let art = d.symbols[0].art.clone();
        let swap = |path: Vec<u32>, symbol: &str| [SymbolSwap { symbol: symbol.into(), ..d.symbol_swap(path, "Dot", "Star") }];
        let placed = |art: &Node| match &art.children().unwrap()[0].kind {
            NodeKind::SymbolInstance { symbol, xf } => (symbol.clone(), xf.as_coeffs()),
            _ => panic!("an instance"),
        };
        let star = swap(vec![0], "Star");
        let out = d.art_with_swaps(&art, &star);
        // Four times Star's 40 × 10 where Dot stood at four times 10 × 10, in units of the 20 pt symbol box.
        assert_eq!(placed(&out), ("Star".to_string(), [8.0, 0.0, 0.0, 2.0, 0.0, 0.0]));
        assert_eq!(d.art_with_swaps(&art, &swap(vec![], "Star")), art);
        assert_eq!(d.art_with_swaps(&art, &swap(vec![7], "Star")), art);
        assert_eq!(d.art_with_swaps(&art, &swap(vec![0], "Gone")), art);
        // Without the sizes of the symbols, and without Dot, Star keeps its place.
        d.unknown.remove(crate::SYMBOL_SIZES);
        d.symbols.retain(|s| s.name != "Dot");
        assert_eq!(d.art_with_swaps(&art, &star), out);
    }
}
