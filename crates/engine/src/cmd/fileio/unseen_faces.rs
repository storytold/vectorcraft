//! Which 3D effects an exported file shows. The reasons that an export gives for shaded faces count these alone.

use std::collections::HashMap;
use std::sync::Arc;

use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::live::shows_hidden_members;
use vectorcraft_doc::swatches::{node_paints, node_paints_mut};
use vectorcraft_doc::{Document, Effect, Node, NodeKind, Symbol, owns_members_appearance};
use vectorcraft_render::effects::{builds_faces, cuts_members, is_three_d, paints};

use super::export::{HeldArt, HiddenArtwork};

/// Which 3D effects of an object show in the art that the objects around it draw.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ShownFaces {
    /// Those of the object itself.
    own: bool,
    /// Those of its fills and strokes.
    paint: bool,
    /// Those in its opacity mask.
    mask: bool,
}

impl ShownFaces {
    const ALL: Self = Self { own: true, paint: true, mask: true };
    const NONE: Self = Self { own: false, paint: false, mask: false };
}

/// `doc` with the 3D effects hidden that a file that holds `held` does not show. They are those of guides, of objects
/// that paint no fill or stroke, and of the members of a compound path or compound shape, of an object whose own 3D
/// effect builds faces from their outlines, and of a group or layer whose Pathfinder effect gives them other shapes. The
/// effects of their fills and strokes still show under that Pathfinder effect.
///
/// A hidden object that the file leaves out gets 0% opacity, where nothing in it counts. An object at 0% opacity that
/// the file holds ([`HeldArt::clear`]) becomes opaque, and a key that the steps of a blend show becomes visible and
/// opaque.
pub(super) fn without_unseen_faces(doc: &Document, held: HeldArt) -> Document {
    let mut unseen = UnseenFaces::new(doc, held);
    let mut out = doc.clone();
    unseen.hide_in(&mut out.layers, held.hidden);
    // No file holds the hidden members of [`HeldArt::replaced`] in the art of symbols and patterns.
    unseen.held.replaced = false;
    let hidden = held.hidden.in_resources();
    for symbol in &mut out.symbols {
        unseen.hide_in(std::slice::from_mut(&mut symbol.art), hidden);
    }
    for pattern in &mut out.patterns {
        unseen.hide_in(&mut pattern.art, hidden);
    }
    while let Some((art, shown, name)) = unseen.left.pop() {
        let art = unseen.object(art, shown, HiddenArtwork::Omitted, false).map_or_else(|| art.clone(), Arc::new);
        out.symbols.push(Symbol { name, art, dynamic: false });
    }
    out
}

/// What [`without_unseen_faces`] has made so far.
struct UnseenFaces<'a> {
    doc: &'a Document,
    held: HeldArt,
    /// The art of each symbol by name. The first of a name is the one drawn.
    symbols: HashMap<&'a str, &'a Arc<Node>>,
    /// The name of each symbol made of a symbol whose instance shows only some of its 3D effects.
    made: HashMap<(&'a str, ShownFaces), String>,
    /// The symbols named in `made` whose art is still to be made, with the art of the symbol that each comes from.
    left: Vec<(&'a Arc<Node>, ShownFaces, String)>,
    /// What was made of the art of each mask. Objects can share a mask.
    masks: HashMap<*const Node, Option<Arc<Node>>>,
}

impl<'a> UnseenFaces<'a> {
    fn new(doc: &'a Document, held: HeldArt) -> Self {
        let mut symbols = HashMap::new();
        for symbol in &doc.symbols {
            symbols.entry(symbol.name.as_str()).or_insert(&symbol.art);
        }
        Self { doc, held, symbols, made: HashMap::new(), left: vec![], masks: HashMap::new() }
    }

    /// [`Self::member`] of each of `art`, the layers or the art of a symbol or pattern, in place.
    fn hide_in(&mut self, art: &mut [Arc<Node>], hidden: HiddenArtwork) {
        for n in art {
            if let Some(changed) = self.member(n, ShownFaces::ALL, hidden, false) {
                *n = Arc::new(changed);
            }
        }
    }

    /// [`Self::object`] of `n`, which can be hidden. The effects of the groups and layers around a hidden object that
    /// the file holds leave it as it is.
    fn member(&mut self, n: &Node, shown: ShownFaces, hidden: HiddenArtwork, in_blend: bool) -> Option<Node> {
        if n.visible || in_blend {
            return self.object(n, shown, hidden, in_blend);
        }
        if hidden.holds(n) {
            return self.object(n, ShownFaces::ALL, hidden, false);
        }
        let mut out = n.clone();
        out.opacity = 0.0;
        Some(out)
    }

    /// `n` with the 3D effects that `shown` says, and with those of its members, its mask and its symbol that show in
    /// it. `hidden` says which hidden objects in `n` the file holds, and `in_blend` whether the steps of a blend show
    /// `n`. `None` when nothing changes.
    fn object(&mut self, n: &Node, shown: ShownFaces, hidden: HiddenArtwork, in_blend: bool) -> Option<Node> {
        // A guide and an object that paints no fill or stroke have no faces. The steps of a blend can paint such a key.
        let drawn_by_paint = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_));
        let shown = if drawn_by_paint && !in_blend && !n.paints_as_clip() { ShownFaces::NONE } else { shown };
        let mut out = self.own_look(n, shown, in_blend);
        let (built, cut) = (shown.own && self.builds_from_members(n), cuts_members(n));
        // A compound path or compound shape draws one area. A 3D effect on a compound shape without paint of its own
        // builds from the members, in their paint.
        let members_paint = built && n.is_compound_shape() && !n.appearance.items.iter().any(paints);
        let inside = if owns_members_appearance(n) && !members_paint {
            ShownFaces::NONE
        } else {
            ShownFaces { own: shown.own && !built && !cut, paint: shown.paint && !built, mask: shown.mask && (built || !cut) }
        };
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && let Some(name) = self.symbol(symbol, inside)
            && let NodeKind::SymbolInstance { symbol, .. } = &mut out.get_or_insert_with(|| n.clone()).kind
        {
            *symbol = name;
        }
        if let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled) {
            if !shown.mask {
                out.get_or_insert_with(|| n.clone()).extras_mut().mask = None;
            } else if let Some(art) = self.mask_art(&mask.art)
                && let Some(mask) = out.get_or_insert_with(|| n.clone()).extras_mut().mask.as_mut()
            {
                mask.art = art;
            }
        }
        // The hidden members of other objects are in no file.
        let ordinary = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
        let hidden = if ordinary && !built && (self.held.replaced || !cut) { hidden } else { HiddenArtwork::Omitted };
        let members = shows_hidden_members(n, in_blend);
        for (i, child) in n.children().into_iter().flatten().enumerate() {
            if let Some(changed) = self.member(child, inside, hidden, members)
                && let Some(child) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|c| c.get_mut(i))
            {
                *child = Arc::new(changed);
            }
        }
        out
    }

    /// `n` with the 3D effects of its own, its fills and its strokes that `shown` says. `None` when nothing changes.
    fn own_look(&self, n: &Node, shown: ShownFaces, in_blend: bool) -> Option<Node> {
        let mut out: Option<Node> = None;
        if !shown.own && has_three_d(&n.appearance.effects) {
            hide_three_d(&mut out.get_or_insert_with(|| n.clone()).appearance.effects);
        }
        if !shown.paint && n.appearance.items.iter().any(|i| has_three_d(i.effects())) {
            out.get_or_insert_with(|| n.clone()).appearance.items.iter_mut().for_each(|i| hide_three_d(i.effects_mut()));
        }
        // The tiles of a member do not show in the area that it is part of. A solid color keeps the member painted.
        if shown == ShownFaces::NONE && node_paints(n).any(has_tiles) {
            let tiled = node_paints_mut(out.get_or_insert_with(|| n.clone())).filter(|p| has_tiles(p));
            tiled.for_each(|p| *p = Paint::solid(Color::BLACK));
        }
        // The faces of an object around `n` depend on the opacity that `n` has.
        if shown.own || shown.paint {
            if in_blend && !n.visible {
                out.get_or_insert_with(|| n.clone()).visible = true;
            }
            if (in_blend || self.held.clear) && n.opacity <= 0.0 {
                out.get_or_insert_with(|| n.clone()).opacity = 1.0;
            }
        }
        out
    }

    /// Does a visible 3D effect of `n` itself build faces from its members or from the art of its symbol?
    fn builds_from_members(&self, n: &Node) -> bool {
        let holds_art = matches!(n.kind, NodeKind::SymbolInstance { .. }) || n.children().is_some_and(|c| !c.is_empty());
        holds_art && builds_faces(self.doc, n)
    }

    /// The name of the symbol for an instance of `symbol` that shows what `shown` says of its art. `None` when the
    /// instance keeps its symbol.
    fn symbol(&mut self, symbol: &str, shown: ShownFaces) -> Option<String> {
        if shown == ShownFaces::ALL {
            return None;
        }
        let (&symbol, &art) = self.symbols.get_key_value(symbol)?;
        if let Some(name) = self.made.get(&(symbol, shown)) {
            return Some(name.clone());
        }
        let mut name = format!("\0{}", self.made.len());
        while self.symbols.contains_key(name.as_str()) {
            name.insert(0, '\0');
        }
        self.made.insert((symbol, shown), name.clone());
        self.left.push((art, shown, name.clone()));
        Some(name)
    }

    /// [`Self::object`] of `art`, the art of an enabled mask.
    fn mask_art(&mut self, art: &Arc<Node>) -> Option<Arc<Node>> {
        let key = Arc::as_ptr(art);
        if let Some(made) = self.masks.get(&key) {
            return made.clone();
        }
        let made = self.object(art, ShownFaces::ALL, HiddenArtwork::Omitted, false).map(Arc::new);
        self.masks.insert(key, made.clone());
        made
    }
}

/// Is one of `effects` a visible 3D effect?
fn has_three_d(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && is_three_d(&e.id))
}

/// Hide the 3D effects among `effects`.
fn hide_three_d(effects: &mut [Effect]) {
    effects.iter_mut().filter(|e| is_three_d(&e.id)).for_each(|e| e.visible = false);
}

fn has_tiles(paint: &Paint) -> bool {
    matches!(paint, Paint::Pattern { .. })
}
