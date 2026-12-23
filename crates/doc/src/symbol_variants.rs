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
use std::sync::Arc;

use crate::symbol_overrides::{part_mut, short_path};
use crate::{Document, Node, NodeId, NodeKind, Symbol};

/// Document unknown key: `{ variantName: {of, swaps: [{path, symbol, scale}]} }`.
pub const SYMBOL_VARIANTS: &str = "symbolVariants";

/// One nested instance replaced in a variant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SymbolSwap {
    /// The nested instance in the base symbol's art, as [`crate::symbol_overrides::part`] names it.
    #[serde(deserialize_with = "short_path")]
    pub path: Vec<u32>,
    /// The symbol drawn in its place.
    pub symbol: String,
    /// What the replacement's transform scales the nested instance's by, across and down: their
    /// symbols' natural sizes as a ratio when it was made. Redefining either symbol at another size
    /// leaves it as it is.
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

impl Document {
    fn stored_variant(&self, name: &str) -> Option<&serde_json::Value> {
        self.unknown.get(SYMBOL_VARIANTS)?.get(name)
    }

    /// The symbol that `name` is a variant of; `None` for an ordinary symbol. A stored variant whose
    /// base symbol is missing, or is a variant itself, counts as an ordinary symbol.
    pub fn variant_base(&self, name: &str) -> Option<&str> {
        let of = self.stored_variant(name)?.get("of")?.as_str()?;
        (of != name && self.stored_variant(of).is_none() && self.symbols.iter().any(|s| s.name == of)).then_some(of)
    }

    /// The symbol the Symbols panel shows for symbol `name`: its base when `name` is a variant, else
    /// `name` itself.
    pub fn base_symbol<'a>(&'a self, name: &'a str) -> &'a str {
        self.variant_base(name).unwrap_or(name)
    }

    /// The symbols the Symbols panel lists: every symbol but the variants, in the document's order.
    pub fn listed_symbols(&self) -> impl Iterator<Item = &Symbol> {
        self.symbols.iter().filter(|s| self.variant_base(&s.name).is_none())
    }

    /// What makes symbol `name` a variant; `None` for an ordinary symbol.
    pub fn symbol_variant(&self, name: &str) -> Option<SymbolVariant> {
        self.variant_base(name)?;
        SymbolVariant::deserialize(self.stored_variant(name)?).ok()
    }

    /// The document's variants with their names, in name order (empty for most documents).
    pub fn symbol_variants(&self) -> Vec<(String, SymbolVariant)> {
        let Some(m) = self.unknown.get(SYMBOL_VARIANTS).and_then(|m| m.as_object()) else { return vec![] };
        m.keys().filter(|n| self.symbols.iter().any(|s| s.name == **n)).filter_map(|n| Some((n.clone(), self.symbol_variant(n)?))).collect()
    }

    /// Symbol `name` and its variants.
    pub fn symbol_family(&self, name: &str) -> Vec<String> {
        std::iter::once(name.to_string()).chain(self.symbol_variants().into_iter().filter(|(_, v)| v.of == name).map(|(n, _)| n)).collect()
    }

    /// The object of a base symbol's art that object `id` of one of its variants' art is a copy of;
    /// `None` when `id` is in no variant's art.
    pub fn variant_source(&self, id: NodeId) -> Option<NodeId> {
        fn find(copy: &Node, own: &Node, id: NodeId) -> Option<NodeId> {
            if copy.id == id {
                return Some(own.id);
            }
            if let (Some(copy), Some(own)) = (&copy.extras().mask, &own.extras().mask)
                && let Some(found) = find(&copy.art, &own.art, id)
            {
                return Some(found);
            }
            copy.children()?.iter().zip(own.children()?).find_map(|(copy, own)| find(copy, own, id))
        }
        let art = |name: &str| self.symbols.iter().find(|s| s.name == name).map(|s| &s.art);
        self.symbol_variants().iter().find_map(|(name, v)| find(art(name)?, art(&v.of)?, id))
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
        let has = |name: &str| self.symbols.iter().any(|s| s.name == name);
        let mut out = art.clone();
        for swap in swaps {
            let nested = crate::symbol_overrides::part(&out, &swap.path).map(|n| &n.kind);
            let Some(NodeKind::SymbolInstance { symbol: old, xf }) = nested else { continue };
            if *old == swap.symbol || !has(&swap.symbol) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(id: u64, symbol: &str) -> Arc<Node> {
        Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::scale(2.0) }))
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
        assert_eq!(d.symbol_family("Card"), ["Card", "Card variant"]);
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
