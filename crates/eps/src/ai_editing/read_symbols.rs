//! The copies of symbols that baking needs for the instances whose art an appearance reads
//! ([`Document::read_symbols_apart`]), taken out of the document again once it is baked.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::repeater_template::template_name_in;
use vectorcraft_doc::swatches::walk_with_masks_once;
use vectorcraft_doc::{ChangedMasks, Document, Node, NodeId, NodeKind};

/// Show the symbols of the document again in place of their copies in `doc`, which is baked, and take
/// out the copies that nothing shows then. A copy whose baked art draws otherwise than its symbol's
/// stays for the instances that show it: a blend in the art places its steps otherwise without a template
/// layer it holds, for example. So does a copy when, in one place of their art, one of it and its symbol
/// shows such a copy and the other shows the symbol of that one. Art that the editing data does not hold
/// ([`Tree::is_written`]) keeps no copy. `copies`: the names of the symbols by the names of their copies.
/// `source`: the document before it had copies. `styled`: the objects kept as they were before baking,
/// each with the art it is in. Returns the names of the copies taken out.
pub(super) fn join<'a>(
    doc: &mut Document,
    source: &Document,
    copies: &HashMap<String, String>,
    styled: impl Iterator<Item = (Tree<'a>, &'a mut Arc<Node>)>,
) -> HashSet<String> {
    let mut names = Names { of: copies.iter().map(|(copy, name)| (copy.as_str(), name.as_str())).collect(), copies, sources: repeat_sources(source) };
    let differing = differing(doc, &names);
    // Every copy, those that stay included, goes from the art that is not written.
    names.put_back_roots(doc, |tree| !tree.is_written());
    names.of.retain(|copy, _| !differing.contains(*copy));
    names.put_back_roots(doc, |tree| tree.is_written());
    let mut styled: Vec<(Tree, &mut Arc<Node>)> = styled.collect();
    let mut masks = HashMap::new();
    for (tree, n) in &mut styled {
        if let Some(new) = names.put_back(n, *tree, &mut masks) {
            **n = new;
        }
    }
    let shown = shown_copies(doc, copies, styled.iter().map(|(tree, n)| (*tree, &***n)));
    let unused: HashSet<String> = copies.keys().filter(|copy| !shown.contains(*copy)).cloned().collect();
    doc.symbols.retain(|s| !unused.contains(&s.name));
    unused
}

/// The art of a document that an object is in. An object of one can have the id of an object of another.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Tree<'a> {
    /// The layers.
    Layers,
    /// The art of the symbol of this name.
    Symbol(&'a str),
    /// The art of the graph design of this name.
    Design(&'a str),
    /// The tile art of the pattern of this name.
    Pattern(&'a str),
    /// The pattern being edited as it was, and mounted art.
    Other,
}

impl Tree<'_> {
    /// Whether the editing data can hold instances that are in this art, or their art. It holds a graph
    /// design only when that is made of paths ([`crate::ai_graph::Designs::art`]), and neither the pattern
    /// being edited as it was nor mounted art.
    fn is_written(self) -> bool {
        match self {
            Tree::Layers | Tree::Symbol(_) | Tree::Pattern(_) => true,
            Tree::Design(_) | Tree::Other => false,
        }
    }
}

/// The art that each of [`Document::art_roots`] is, in the same order.
fn trees(doc: &Document) -> impl Iterator<Item = Tree<'_>> {
    let layers = doc.layers.iter().map(|_| Tree::Layers);
    let symbols = doc.symbols.iter().map(|s| Tree::Symbol(&s.name));
    let designs = doc.graph_designs.iter().map(|g| Tree::Design(&g.name));
    let patterns = doc.patterns.iter().flat_map(|p| p.art.iter().map(move |_| Tree::Pattern(&p.name)));
    layers.chain(symbols).chain(designs).chain(patterns).chain(std::iter::repeat(Tree::Other))
}

/// The sources of repeats, each by its id and the name it has with a copy, and whether
/// [`Document::read_symbols_apart`] gives it that name: false when it is the source's own.
type Sources = HashMap<(NodeId, String), bool>;

/// The symbols that instances show in place of copies.
struct Names<'a> {
    /// The names of the symbols by the names of their copies, without the copies that stay.
    of: HashMap<&'a str, &'a str>,
    /// The names of the symbols by the names of all their copies.
    copies: &'a HashMap<String, String>,
    /// [`repeat_sources`].
    sources: HashMap<Tree<'a>, Sources>,
}

impl Names<'_> {
    /// [`Self::put_back`] for each of [`Document::art_roots`] of `doc` whose [`Tree`] is `wanted`.
    fn put_back_roots(&self, doc: &mut Document, wanted: impl Fn(Tree) -> bool) {
        let (mut changed, mut masks) = (vec![], HashMap::new());
        for (root, tree) in doc.art_roots().zip(trees(doc)) {
            changed.push(if wanted(tree) { self.put_back(root, tree, &mut masks) } else { None });
        }
        drop(masks);
        for (root, new) in doc.art_roots_mut().zip(changed) {
            if let Some(new) = new {
                *root = new;
            }
        }
    }

    /// `n`, which is in the art `tree`, with the symbols in place of their copies in every instance in
    /// it, or `None` when nothing changes. A source of a repeat that had no name of its own loses the one
    /// that [`Document::read_symbols_apart`] gave it. `masks` holds the changed art of the opacity masks for the
    /// other objects of the same art that have them, while the copies to take out stay the same.
    fn put_back<'t>(&'t self, n: &Node, tree: Tree<'t>, masks: &mut HashMap<Tree<'t>, ChangedMasks>) -> Option<Arc<Node>> {
        // The art of a copy has the sources of its symbol's.
        let tree = match tree {
            Tree::Symbol(name) => Tree::Symbol(self.copies.get(name).map_or(name, |symbol| symbol.as_str())),
            tree => tree,
        };
        self.put_back_in(n, self.sources.get(&tree), masks.entry(tree).or_default())
    }

    /// Whether a source of a repeat, in art that has `sources`, had no name before it got `name` with a
    /// copy. Baking can put the art of a symbol where its instance was, with the ids that some of its
    /// objects had, so a source that `sources` does not have is looked up in the other art.
    fn was_unnamed(&self, sources: Option<&Sources>, id: NodeId, name: &str) -> bool {
        let source = (id, name.to_owned());
        match sources.and_then(|sources| sources.get(&source)) {
            Some(given) => *given,
            None => self.sources.values().any(|sources| sources.get(&source) == Some(&true)),
        }
    }

    /// [`Self::put_back`] for `n` in art that has `sources`.
    fn put_back_in(&self, n: &Node, sources: Option<&Sources>, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
        let mut new: Option<Node> = None;
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && let Some(name) = self.of.get(symbol.as_str())
            && let NodeKind::SymbolInstance { symbol, .. } = &mut new.get_or_insert_with(|| n.clone()).kind
        {
            *symbol = (*name).into();
        }
        let mask = n.extras().mask.as_deref();
        if let Some(art) = mask.and_then(|m| masks.changed(&m.art, |art, masks| self.put_back_in(art, sources, masks)))
            && let Some(mask) = new.get_or_insert_with(|| n.clone()).extras_if_any().and_then(|e| e.mask.as_mut())
        {
            mask.art = art;
        }
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            let Some(mut changed) = self.put_back_in(c, sources, masks) else { continue };
            // A source that still shows a copy, with other art changed in its opacity mask, keeps the name.
            let shows_symbol_again = matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if self.of.contains_key(symbol.as_str()));
            if matches!(n.kind, NodeKind::Repeat(_))
                && shows_symbol_again
                && let Some(name) = &c.name
                && self.was_unnamed(sources, c.id, name)
            {
                Arc::make_mut(&mut changed).name = None;
            }
            if let Some(slot) = new.get_or_insert_with(|| n.clone()).children_mut().and_then(|children| children.get_mut(i)) {
                *slot = changed;
            }
        }
        new.map(Arc::new)
    }
}

/// The sources of the repeats of `doc`, by the art they are in.
fn repeat_sources(doc: &Document) -> HashMap<Tree<'_>, Sources> {
    let mut found: HashMap<Tree, Sources> = HashMap::new();
    for (root, tree) in doc.art_roots().zip(trees(doc)) {
        let sources = found.entry(tree).or_default();
        walk_with_masks_once(root, &mut HashSet::new(), &mut |n| {
            if !matches!(n.kind, NodeKind::Repeat(_)) {
                return;
            }
            for c in n.children().into_iter().flatten() {
                let Some(name) = template_name_in(c, Some(doc)) else { continue };
                let given = c.name.as_deref().is_none_or(str::is_empty);
                // Of two sources with the same id and name, one that has the name of its own keeps it.
                sources.entry((c.id, name.to_owned())).and_modify(|both| *both &= given).or_insert(given);
            }
        });
    }
    found
}

/// Call `f` with the symbol of every instance in `n`, the art of opacity masks included except that of those in
/// `seen` ([`walk_with_masks_once`]).
fn each_symbol<'a>(n: &'a Node, seen: &mut HashSet<*const Node>, f: &mut dyn FnMut(&'a str)) {
    walk_with_masks_once(n, seen, &mut |n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            f(symbol);
        }
    });
}

/// The art that the instances of each symbol name show in `doc`: that of the first symbol of the name.
fn arts_by_name(doc: &Document) -> HashMap<&str, &Arc<Node>> {
    let mut arts = HashMap::new();
    for s in &doc.symbols {
        arts.entry(s.name.as_str()).or_insert(&s.art);
    }
    arts
}

/// Two opacity masks, by the addresses of their art, in trees that stay in memory and unchanged.
type MaskPair = (*const Node, *const Node);

/// Call `f` with the symbols that an instance in `a` and the one in its place in `b` show. Both have the same
/// objects ([`same_art`]), the art of opacity masks included. Two masks in the same place are looked at once
/// however many objects have them, and `seen` holds them.
fn each_symbol_pair<'a>(a: &'a Node, b: &'a Node, seen: &mut HashSet<MaskPair>, f: &mut dyn FnMut(&'a str, &'a str)) {
    if let (NodeKind::SymbolInstance { symbol, .. }, NodeKind::SymbolInstance { symbol: other, .. }) = (&a.kind, &b.kind) {
        f(symbol, other);
    }
    if let (Some(mask), Some(other)) = (a.extras().mask.as_deref(), b.extras().mask.as_deref())
        && seen.insert((Arc::as_ptr(&mask.art), Arc::as_ptr(&other.art)))
    {
        each_symbol_pair(&mask.art, &other.art, seen, f);
    }
    for (c, other) in a.children().into_iter().flatten().zip(b.children().into_iter().flatten()) {
        each_symbol_pair(c, other, seen, f);
    }
}

/// The copies in `names` whose art in `doc` is not that of their symbols, and those that show one of
/// these, at any depth, where the art of their symbols shows another symbol. One that both show in the
/// same places makes no difference between them.
fn differing(doc: &Document, names: &Names) -> HashSet<String> {
    let arts = arts_by_name(doc);
    let mut found: Vec<&str> = vec![];
    let mut holders: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut masks = HashMap::new();
    for (&copy, &name) in &names.of {
        let (Some(art), Some(own)) = (arts.get(copy), arts.get(name)) else {
            found.push(copy);
            continue;
        };
        // The symbol's own art shows copies too, in the instances that an appearance in it reads.
        let (joined, own_joined) = (names.put_back(art, Tree::Symbol(copy), &mut masks), names.put_back(own, Tree::Symbol(name), &mut masks));
        if !same_art(joined.as_deref().unwrap_or(art), own_joined.as_deref().unwrap_or(own), &mut HashSet::new()) {
            found.push(copy);
            continue;
        }
        // Both have the same instances in the same order. Two that show different symbols show a symbol
        // and its copy, and are the same only when that copy goes.
        each_symbol_pair(art, own, &mut HashSet::new(), &mut |shown, own_shown| {
            if shown == own_shown {
                return;
            }
            for symbol in [shown, own_shown].into_iter().filter(|symbol| names.of.contains_key(*symbol)) {
                holders.entry(symbol).or_default().push(copy);
            }
        });
    }
    let mut differing = HashSet::new();
    while let Some(copy) = found.pop() {
        if differing.insert(copy.to_owned()) {
            found.extend(holders.get(copy).into_iter().flatten());
        }
    }
    differing
}

/// Whether `a` and `b` are the same art but for the ids of the objects in them: baking gives the art it
/// makes new ones. Two opacity masks in the same place are compared once however many objects have them, and
/// `compared` holds them: one pair that differs makes the whole art differ.
fn same_art(a: &Node, b: &Node, compared: &mut HashSet<MaskPair>) -> bool {
    if std::ptr::eq(a, b) {
        return true;
    }
    let (mut masks, mut others) = (vec![], vec![]);
    without_ids(a, &mut masks) == without_ids(b, &mut others)
        && masks.len() == others.len()
        && masks.iter().zip(&others).all(|(a, b)| !compared.insert((Arc::as_ptr(a), Arc::as_ptr(b))) || same_art(a, b, compared))
}

/// The art tree `root` with every id 0, and with the places of the objects in the tree where an object
/// names others by their ids. The art of an opacity mask is a tree of its own: it is added to `masks`, and the
/// mask has an empty group in its place.
fn without_ids(root: &Node, masks: &mut Vec<Arc<Node>>) -> Node {
    let (mut places, mut place) = (HashMap::new(), u64::MAX);
    root.walk(&mut |n| {
        // An id that repeats names the first object that has it.
        places.entry(n.id).or_insert(NodeId(place));
        place -= 1;
    });
    without_ids_in(root, &places, masks)
}

/// [`without_ids`] for `n`, in a tree whose objects have the `places` by their ids.
fn without_ids_in(n: &Node, places: &HashMap<NodeId, NodeId>, masks: &mut Vec<Arc<Node>>) -> Node {
    let mut new = Node { id: NodeId(0), ..n.clone() };
    let name = |id: &mut NodeId| *id = places.get(id).copied().unwrap_or(*id);
    if let Some(e) = new.extras_if_any() {
        if let Some(mask) = e.mask.as_mut() {
            masks.push(std::mem::replace(&mut mask.art, Arc::new(Node::group(NodeId(0), vec![]))));
        }
        if let Some(bounds) = e.clip_paint_bounds.as_mut() {
            bounds.rename(places);
        }
        if let Some(connector) = e.connector.as_mut() {
            [&mut connector.start, &mut connector.end].into_iter().flatten().for_each(|link| name(&mut link.object));
        }
        if let Some(on_path) = e.objects_on_path.as_mut() {
            name(&mut on_path.path);
            on_path.members.iter_mut().for_each(|m| name(&mut m.id));
        }
    }
    if let NodeKind::Text(t) = &mut new.kind
        && let Some(fitted) = &mut t.fitted
    {
        name(&mut fitted.path);
    }
    if let NodeKind::Blend { spec, .. } = &mut new.kind {
        for pair in &mut spec.matches {
            pair.keys.iter_mut().chain(pair.members.iter_mut().flatten().flatten()).for_each(name);
        }
    }
    for c in new.children_mut().into_iter().flatten() {
        *c = Arc::new(without_ids_in(c, places, masks));
    }
    new
}

/// The symbols among `copies` that `doc` and `styled` show, at any depth of symbols. The art of a copy
/// and the `styled` objects in it count only when the copy is shown itself.
fn shown_copies<'a>(doc: &'a Document, copies: &HashMap<String, String>, styled: impl Iterator<Item = (Tree<'a>, &'a Node)>) -> HashSet<String> {
    let arts = arts_by_name(doc);
    let symbols = doc.layers.len()..doc.layers.len() + doc.symbols.len();
    let own_symbols = doc.symbols.iter().filter(|s| !copies.contains_key(&s.name)).map(|s| &*s.art);
    let others = doc.art_roots().enumerate().filter(|(i, _)| !symbols.contains(i)).map(|(_, root)| &**root);
    let (mut found, mut seen): (Vec<&str>, _) = (vec![], HashSet::new());
    for root in others.chain(own_symbols) {
        each_symbol(root, &mut seen, &mut |symbol| found.push(symbol));
    }
    let mut styled_in: HashMap<&str, Vec<&Node>> = HashMap::new();
    for (tree, n) in styled {
        match tree {
            Tree::Symbol(name) if copies.contains_key(name) => styled_in.entry(name).or_default().push(n),
            _ => each_symbol(n, &mut seen, &mut |symbol| found.push(symbol)),
        }
    }
    let mut shown = HashSet::new();
    while let Some(symbol) = found.pop() {
        if !copies.contains_key(symbol) || !shown.insert(symbol.to_owned()) {
            continue;
        }
        if let Some(art) = arts.get(symbol) {
            each_symbol(art, &mut seen, &mut |symbol| found.push(symbol));
        }
        for n in styled_in.get(symbol).into_iter().flatten() {
            each_symbol(n, &mut seen, &mut |symbol| found.push(symbol));
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_doc::shared_mask_art::{read_each, rows, shared_levels};
    use vectorcraft_doc::{Appearance, Symbol};

    use super::*;

    fn instance(doc: &mut Document, symbol: &str) -> Node {
        Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
    }

    fn square(doc: &mut Document, side: f64) -> Node {
        Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::default_art())
    }

    /// Instances in masks that objects share show the symbol again in place of its copy, and the objects
    /// still share the masks. A copy with art of its own stays.
    #[test]
    fn instances_in_shared_masks_show_the_symbol_again() {
        for differs in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let shown = instance(&mut doc, "Dot copy");
            for row in rows(&mut doc, &shown) {
                let what = format!("{}, a copy that differs: {differs}", row.name);
                doc.layers = vec![Arc::new(row.art)];
                doc.symbols = [("Dot", 10.0), ("Dot copy", if differs { 20.0 } else { 10.0 })]
                    .map(|(name, side)| Symbol { dynamic: false, name: name.into(), art: Arc::new(square(&mut doc, side)) })
                    .into();
                let source = doc.clone();
                let mut styled = doc.layers[0].clone();
                let copies = HashMap::from([("Dot copy".to_owned(), "Dot".to_owned())]);
                let unused = join(&mut doc, &source, &copies, std::iter::once((Tree::Layers, &mut styled)));
                let (name, out) = if differs { ("Dot copy", HashSet::new()) } else { ("Dot", HashSet::from(["Dot copy".to_owned()])) };
                assert_eq!(unused, out, "{what}");
                assert_eq!(doc.symbols.len(), 2 - unused.len(), "{what}");
                for n in [&doc.layers[0], &styled] {
                    let symbols = read_each(n, |n| if let NodeKind::SymbolInstance { symbol, .. } = &n.kind { Some(symbol.clone()) } else { None });
                    assert_eq!(symbols, vec![name; row.copies], "{what}");
                    assert_eq!(shared_levels(n), row.shared, "{what}");
                }
            }
        }
    }

    /// Two arts with shared masks are the same when they differ in the ids of their objects only, and the
    /// instances in the same place of both are paired once for each mask.
    #[test]
    fn art_with_shared_masks_is_compared_but_for_its_ids() {
        let mut doc = Document::new(100.0, 100.0);
        let [first, again, larger] = [10.0, 10.0, 20.0].map(|side| square(&mut doc, side));
        let [first, again, larger] = [first, again, larger].map(|n| rows(&mut doc, &n));
        for ((a, b), other) in first.iter().zip(&again).zip(&larger) {
            assert!(same_art(&a.art, &b.art, &mut HashSet::new()), "{}", a.name);
            assert!(!same_art(&a.art, &other.art, &mut HashSet::new()), "{}", a.name);
        }
        let [symbol, copy] = ["Dot", "Dot copy"].map(|name| instance(&mut doc, name));
        let [symbol, copy] = [symbol, copy].map(|n| rows(&mut doc, &n));
        for (a, b) in symbol.iter().zip(&copy) {
            let mut pairs = vec![];
            each_symbol_pair(&a.art, &b.art, &mut HashSet::new(), &mut |shown, other| pairs.push((shown, other)));
            assert_eq!(pairs, vec![("Dot", "Dot copy"); a.copies], "{}", a.name);
        }
    }
}
