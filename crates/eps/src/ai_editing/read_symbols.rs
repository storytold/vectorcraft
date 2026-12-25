//! The copies of symbols that baking needs for the instances whose art an appearance reads
//! ([`Document::read_symbols_apart`]), taken out of the document again once it is baked.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::repeater_template::template_name_in;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

/// Show the symbols of the document again in place of their copies in `doc`, which is baked, and take
/// out the copies that nothing shows then. A copy whose baked art draws otherwise than its symbol's
/// stays for the instances that show it, and so does a copy that shows such a copy: a blend in the art
/// places its steps otherwise without a template layer it holds, for example. `copies`: the names of
/// the symbols by the names of their copies. `source`: the document before it had copies. `styled`: the
/// objects kept as they were before baking. Returns the names of the copies taken out.
pub(super) fn join<'a>(
    doc: &mut Document,
    source: &Document,
    copies: &HashMap<String, String>,
    styled: impl Iterator<Item = &'a mut Arc<Node>>,
) -> HashSet<String> {
    let mut names = Names { of: copies.iter().map(|(copy, name)| (copy.as_str(), name.as_str())).collect(), unnamed: unnamed_sources(source) };
    let differing = differing(doc, &names);
    names.of.retain(|copy, _| !differing.contains(*copy));
    let mut styled: Vec<&mut Arc<Node>> = styled.collect();
    for n in doc.art_roots_mut().chain(styled.iter_mut().map(|n| &mut **n)) {
        if let Some(new) = names.put_back(n) {
            *n = new;
        }
    }
    let shown = shown_copies(doc, copies, styled.iter().map(|n| &***n));
    let unused: HashSet<String> = copies.keys().filter(|copy| !shown.contains(*copy)).cloned().collect();
    doc.symbols.retain(|s| !unused.contains(&s.name));
    unused
}

/// The symbols that instances show in place of copies.
struct Names<'a> {
    /// The names of the symbols by the names of their copies.
    of: HashMap<&'a str, &'a str>,
    /// [`unnamed_sources`].
    unnamed: HashSet<(NodeId, String)>,
}

impl Names<'_> {
    /// `n` with the symbols in place of their copies in every instance in it, or `None` when nothing
    /// changes. A source of a repeat that had no name of its own loses the one that
    /// [`Document::read_symbols_apart`] gave it.
    fn put_back(&self, n: &Node) -> Option<Arc<Node>> {
        let mut new: Option<Node> = None;
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && let Some(name) = self.of.get(symbol.as_str())
            && let NodeKind::SymbolInstance { symbol, .. } = &mut new.get_or_insert_with(|| n.clone()).kind
        {
            *symbol = (*name).into();
        }
        if let Some(art) = n.extras().mask.as_deref().and_then(|m| self.put_back(&m.art))
            && let Some(mask) = new.get_or_insert_with(|| n.clone()).extras_if_any().and_then(|e| e.mask.as_mut())
        {
            mask.art = art;
        }
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            let Some(mut changed) = self.put_back(c) else { continue };
            // A source that still shows a copy, with other art changed in its opacity mask, keeps the name.
            let shows_symbol_again = matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if self.of.contains_key(symbol.as_str()));
            if matches!(n.kind, NodeKind::Repeat(_))
                && shows_symbol_again
                && let Some(name) = &c.name
                && self.unnamed.contains(&(c.id, name.clone()))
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

/// The sources of the repeats of `doc` that have no name of their own, each with the name that
/// [`Document::read_symbols_apart`] gives it with a copy. The objects of several symbols can share an id,
/// so the id alone does not tell a source without a name from one that has another name.
fn unnamed_sources(doc: &Document) -> HashSet<(NodeId, String)> {
    let mut unnamed = HashSet::new();
    for root in doc.art_roots() {
        walk_with_masks(root, &mut |n| {
            if matches!(n.kind, NodeKind::Repeat(_)) {
                let sources = n.children().into_iter().flatten().filter(|c| c.name.as_deref().is_none_or(str::is_empty));
                unnamed.extend(sources.filter_map(|c| Some((c.id, template_name_in(c, Some(doc))?.to_owned()))));
            }
        });
    }
    unnamed
}

/// Call `f` with the symbol of every instance in `n`, the art of opacity masks included.
fn each_symbol<'a>(n: &'a Node, f: &mut dyn FnMut(&'a str)) {
    walk_with_masks(n, &mut |n| {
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

/// The copies in `names` whose art in `doc` is not that of their symbols, and those that show one of
/// these at any depth.
fn differing(doc: &Document, names: &Names) -> HashSet<String> {
    let arts = arts_by_name(doc);
    let mut found: Vec<&str> = vec![];
    let mut holders: HashMap<&str, Vec<&str>> = HashMap::new();
    for (&copy, name) in &names.of {
        let (Some(art), Some(own)) = (arts.get(copy), arts.get(name)) else {
            found.push(copy);
            continue;
        };
        each_symbol(art, &mut |symbol| {
            if names.of.contains_key(symbol) {
                holders.entry(symbol).or_default().push(copy);
            }
        });
        // The symbol's own art shows copies too, in the instances that an appearance in it reads.
        let (joined, own_joined) = (names.put_back(art), names.put_back(own));
        if !same_art(joined.as_deref().unwrap_or(art), own_joined.as_deref().unwrap_or(own)) {
            found.push(copy);
        }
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
/// makes new ones.
fn same_art(a: &Node, b: &Node) -> bool {
    a == b || without_ids(a) == without_ids(b)
}

/// The art tree `root` with every id 0, and with the places of the objects in the tree where an object
/// names others by their ids. The art of an opacity mask is a tree of its own.
fn without_ids(root: &Node) -> Node {
    let (mut places, mut place) = (HashMap::new(), u64::MAX);
    root.walk(&mut |n| {
        // An id that repeats names the first object that has it.
        places.entry(n.id).or_insert(NodeId(place));
        place -= 1;
    });
    without_ids_in(root, &places)
}

/// [`without_ids`] for `n`, in a tree whose objects have the `places` by their ids.
fn without_ids_in(n: &Node, places: &HashMap<NodeId, NodeId>) -> Node {
    let mut new = Node { id: NodeId(0), ..n.clone() };
    let name = |id: &mut NodeId| *id = places.get(id).copied().unwrap_or(*id);
    if let Some(e) = new.extras_if_any() {
        if let Some(mask) = e.mask.as_mut() {
            mask.art = Arc::new(without_ids(&mask.art));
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
    if let NodeKind::Blend { spec, .. } = &mut new.kind {
        for pair in &mut spec.matches {
            pair.keys.iter_mut().chain(pair.members.iter_mut().flatten().flatten()).for_each(name);
        }
    }
    for c in new.children_mut().into_iter().flatten() {
        *c = Arc::new(without_ids_in(c, places));
    }
    new
}

/// The symbols among `copies` that `doc` and `styled` show, at any depth of symbols.
fn shown_copies<'a>(doc: &'a Document, copies: &HashMap<String, String>, styled: impl Iterator<Item = &'a Node>) -> HashSet<String> {
    let arts = arts_by_name(doc);
    let symbols = doc.layers.len()..doc.layers.len() + doc.symbols.len();
    let own_symbols = doc.symbols.iter().filter(|s| !copies.contains_key(&s.name)).map(|s| &*s.art);
    let others = doc.art_roots().enumerate().filter(|(i, _)| !symbols.contains(i)).map(|(_, root)| &**root);
    let mut found: Vec<&str> = vec![];
    for root in others.chain(own_symbols).chain(styled) {
        each_symbol(root, &mut |symbol| found.push(symbol));
    }
    let mut shown = HashSet::new();
    while let Some(symbol) = found.pop() {
        if copies.contains_key(symbol)
            && shown.insert(symbol.to_owned())
            && let Some(art) = arts.get(symbol)
        {
            each_symbol(art, &mut |symbol| found.push(symbol));
        }
    }
    shown
}
