//! The graph designs of placed files, for [`Document::placed_as_groups`]: the designs that the
//! graphs of the files name join the document's own, and the graphs name them as the document does.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::{ReadDocument, brush_names, each_mut, rename_resources, unsliced_name, walk_all};
use crate::{Document, GraphDesign, Node, NodeKind};

/// The designs that the graphs of one placed file name for their series and the document has under
/// another name, with that name; `None` for one to let go of.
type Names = BTreeMap<String, Option<String>>;

/// [`Names`] by the key of the placed file ([`super::PlacedDocument::key`]).
pub(super) struct PlacedDesigns(BTreeMap<String, Names>);

impl PlacedDesigns {
    /// Copy the designs that the graphs of the files read for `d` name into `d`, which
    /// [`Document::with_editable_placed_art`] prepared, and rename those that the graphs in the symbols
    /// and patterns that the files added to `d` name. A design that differs from the one `d` has under
    /// its name gets a free name (`Coin 2`), as does one whose name a graph of `d` gives for a design
    /// that `d` lacks. A graph lets go of a design that is not copied when `d` has another under its name.
    pub(super) fn join(d: &mut Document) -> Self {
        let files = d.placed_reads.files.clone();
        let reads = files.iter().filter_map(|(key, read)| Some((key, read.as_deref()?)));
        let used: Vec<_> = reads.map(|(key, read)| (key, read, named(read))).filter(|(_, _, names)| !names.is_empty()).collect();
        if used.is_empty() {
            return Self(BTreeMap::new());
        }
        let lacking = lacking(d);
        let mut all = BTreeMap::new();
        let mut left = vec![];
        for (key, read, used) in used {
            let mut names = Names::new();
            for name in &used {
                let design = read.doc.graph_designs.iter().find(|g| g.name == *name);
                match design.and_then(|design| copy(d, design, key, &used, &lacking)) {
                    Some(new) if new == *name => {}
                    Some(new) => {
                        names.insert(name.clone(), Some(new));
                    }
                    None => left.push((key.clone(), name.clone())),
                }
            }
            all.insert(key.clone(), names);
        }
        // Once every file's designs are in: a later file can bring a design of the name.
        for (key, name) in left {
            if d.graph_designs.iter().any(|g| g.name == name) {
                all.entry(key).or_default().insert(name, None);
            }
        }
        all.retain(|_, names| !names.is_empty());
        for (key, names) in &all {
            let Some(read) = files.get(key).and_then(Option::as_deref) else { continue };
            let [symbols, patterns] = resources(d, key, read);
            let symbols = d.symbols.iter_mut().filter(|s| symbols.contains(&s.name)).map(|s| &mut s.art);
            let patterns = d.patterns.iter_mut().filter(|p| patterns.contains(&p.name)).flat_map(|p| &mut p.art);
            for art in symbols.chain(patterns) {
                let mut any = false;
                designs_in(art, &mut |name| any |= names.contains_key(name));
                if any {
                    rename(Arc::make_mut(art), names);
                }
            }
        }
        Self(all)
    }

    /// The graphs in `group`, the art that a placed document of `key` shows, name their designs as
    /// the document does. The group's own opacity mask is the placed document's, not the file's.
    pub(super) fn rename_in(&self, group: &mut Node, key: &str) {
        let Some(names) = self.0.get(key) else { return };
        for art in group.children_mut().into_iter().flatten() {
            rename(Arc::make_mut(art), names);
        }
    }
}

/// Visit the name of each design that the graphs in `n` name, opacity-mask art included.
fn designs_in<'a>(n: &'a Node, f: &mut impl FnMut(&'a str)) {
    walk_all(n, &mut |c| {
        if let Some(graph) = &c.extras().graph {
            graph.design_names().for_each(&mut *f);
        }
    });
}

/// The names of the symbols, with their copies without 9-slice guides, and the patterns that the
/// placed file of `key` added to prepared document `d`. Not those of the file that `d` already had
/// one of its own for.
fn resources(d: &Document, key: &str, read: &ReadDocument) -> [BTreeSet<String>; 2] {
    let prefix = d.placed_prefix(key);
    let mounted = &d.placed_reads.mounted;
    let symbols = read.doc.symbols.iter().flat_map(|s| [format!("{prefix}{}", s.name), unsliced_name(&prefix, &s.name)]);
    let patterns = read.doc.patterns.iter().map(|p| format!("{prefix}{}", p.name));
    [symbols.filter(|name| mounted.symbols.contains(name)).collect(), patterns.filter(|name| mounted.patterns.contains(name)).collect()]
}

/// The designs that graphs of prepared document `d` itself, not those of the placed files, name and
/// `d` does not have.
fn lacking(d: &Document) -> BTreeSet<String> {
    let mounted = &d.placed_reads.mounted;
    let original = d.pattern_edit.iter().filter_map(|pe| pe.original.as_ref());
    let own = d
        .layers
        .iter()
        .chain(d.symbols.iter().filter(|s| !mounted.symbols.contains(&s.name)).map(|s| &s.art))
        .chain(d.patterns.iter().filter(|p| !mounted.patterns.contains(&p.name)).chain(original).flat_map(|p| &p.art))
        .chain(d.mounted_art.iter().map(|(n, _)| n));
    let mut names = BTreeSet::new();
    for art in own {
        designs_in(art, &mut |name| {
            if !names.contains(name) && !d.graph_designs.iter().any(|g| g.name == name) {
                names.insert(name.to_owned());
            }
        });
    }
    names
}

/// The names of the designs that the graphs in the art of a placed file, its symbols and its
/// patterns name.
fn named(read: &ReadDocument) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let symbols = read.doc.symbols.iter().map(|s| &s.art);
    for art in std::iter::once(&read.art).chain(symbols).chain(read.doc.patterns.iter().flat_map(|p| &p.art)) {
        designs_in(art, &mut |name| {
            if !names.contains(name) {
                names.insert(name.to_owned());
            }
        });
    }
    names
}

fn rename(n: &mut Node, names: &Names) {
    each_mut(n, &mut |c| {
        if let Some(graph) = c.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
            graph.map_designs(|design| {
                if let Some(new) = design.as_deref().and_then(|name| names.get(name)) {
                    *design = new.clone();
                }
            });
        }
    });
}

/// The name `d` has `design` of the placed file of `key` under, after copying it in when `d` lacks
/// it: its own name, or a numbered one that is not one of the file's `used` names. A name in
/// `lacking` is not free. When `d` holds as many designs as a document keeps, the name of a numbered
/// one that draws the same, or `None`. Also `None` when the four-digit range is exhausted.
fn copy(d: &mut Document, design: &GraphDesign, key: &str, used: &BTreeSet<String>, lacking: &BTreeSet<String>) -> Option<String> {
    let mut art = design.art.clone();
    // Its resources are in `d` under these names.
    let brushes = brush_names(Some(d), key, d.placed_reads.brush_dependencies.is_some());
    rename_resources(Arc::make_mut(&mut art), &d.placed_prefix(key), brushes);
    let stem = GraphDesign::numbered_stem(&design.name);
    let numbered = (2..10_000).map(|i| format!("{stem} {i}")).filter(|name| !used.contains(name));
    for name in std::iter::once(design.name.clone()).chain(numbered).filter(|name| !lacking.contains(name)) {
        match d.graph_designs.iter().find(|g| g.name == name) {
            Some(g) if same(&g.art, &art) => return Some(name),
            Some(_) => {}
            None if d.graph_designs.len() >= GraphDesign::MAX => {
                let number = |name: &str| name.strip_prefix(stem)?.strip_prefix(' ')?.parse::<usize>().ok();
                let shared = |g: &&GraphDesign| number(&g.name).is_some() && !used.contains(&g.name) && !lacking.contains(&g.name);
                return d.graph_designs.iter().filter(shared).find(|g| same(&g.art, &art)).map(|g| g.name.clone());
            }
            None => {
                d.graph_designs.push(GraphDesign { name: name.clone(), art });
                return Some(name);
            }
        }
    }
    None
}

/// Do `a` and `b` draw the same, whatever ids their objects have?
fn same(a: &Node, b: &Node) -> bool {
    let plain = |n: &Node| {
        let mut n = Document::new(0.0, 0.0).reid(n);
        each_mut(&mut n, &mut |c| {
            if let NodeKind::Text(text) = &mut c.kind {
                (text.cached_bounds, text.cached_ink) = (None, None);
                text.cached_baselines.clear();
            }
        });
        n
    };
    plain(a) == plain(b)
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Gradient, GradientPaint, Paint, Swatch};

    use super::super::{PageBox, PlacedDocument, prime};
    use super::*;
    use crate::{Appearance, ColumnDesign, GraphSpec, ImageBlob, LinkInfo, NodeId, OpacityMask, PatternDef, Symbol};

    fn square(color: Color) -> Node {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
        Node::path(NodeId(900), path, Appearance::basic(Paint::solid(color), Paint::None, 0.0))
    }

    fn design(name: &str, art: Node) -> GraphDesign {
        GraphDesign { name: name.into(), art: Arc::new(art) }
    }

    /// A graph whose first series names `marker` and whose second names `column`.
    fn graph(marker: &str, column: &str) -> Node {
        let mut n = Node::group(NodeId(2), vec![]);
        n.extras_mut().graph = Some(Box::new(GraphSpec {
            series_markers: vec![Some(marker.into())],
            series_columns: vec![None, Some(ColumnDesign { design: column.into(), ..Default::default() })],
            ..Default::default()
        }));
        n
    }

    /// The design of each series of the graphs in `n`, a marker's before a column's; `-` for none.
    fn designs(n: &Node) -> Vec<String> {
        let mut names = vec![];
        walk_all(n, &mut |c| {
            if let Some(g) = &c.extras().graph {
                let columns = g.series_columns.iter().skip(1).map(|c| c.as_ref().map(|c| c.design.clone()));
                names.extend(g.series_markers.iter().cloned().chain(columns).map(|name| name.unwrap_or_else(|| "-".into())));
            }
        });
        names
    }

    fn held(d: &Document) -> Vec<&str> {
        d.graph_designs.iter().map(|g| g.name.as_str()).collect()
    }

    fn placed(key: &str) -> PlacedDocument {
        PlacedDocument {
            link: LinkInfo::new("/art/sales.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        }
    }

    fn placed_node(id: u64, key: &str) -> Node {
        Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(key))))
    }

    /// Give `d` the file of `key`, read as `file` showing `art`. The read is kept for `read_key`: the
    /// key that the file has in the document that is saved.
    fn give(d: &mut Document, [key, read_key]: [&str; 2], file: Document, art: Vec<Node>) {
        let blob = ImageBlob::new("application/json", read_key.as_bytes().to_vec());
        let art = Node::group(NodeId(0), art.into_iter().map(Arc::new).collect());
        prime(&placed(read_key), blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 40.0, 20.0)));
        d.images.insert(key.into(), blob);
    }

    /// `d` with `nodes` at the back of its layer, as a save for an older version holds it.
    fn older(mut d: Document, nodes: Vec<Node>) -> Document {
        let layer = d.layers[0].id;
        for (i, n) in nodes.into_iter().enumerate() {
            d.insert(Some(layer), i, n).unwrap();
        }
        let mut d = d.with_editable_placed_art().into_owned();
        d.placed_as_groups();
        assert!(!d.has_placed());
        d
    }

    /// The designs that the graphs of a placed file name, in its art, its symbols and its patterns,
    /// join the document with the names of the resources their art uses. One the document has under
    /// the same name is shared, one that differs gets a free name, and one no graph names stays out.
    #[test]
    fn designs_of_placed_graphs_are_saved_for_older_versions() {
        let leaf = Node::new(NodeId(910), NodeKind::SymbolInstance { symbol: "Leaf".into(), xf: Affine::IDENTITY });
        let mut file = Document::new(40.0, 20.0);
        file.symbols.push(Symbol { dynamic: false, name: "Leaf".into(), art: Arc::new(square(Color::BLACK)) });
        file.symbols.push(Symbol { dynamic: false, name: "Chart".into(), art: Arc::new(graph("Coin", "Dot")) });
        file.patterns.push(PatternDef::new("Tile", vec![Arc::new(graph("Dot", "Coin"))]));
        file.graph_designs = vec![design("Coin", leaf), design("Dot", square(Color::BLACK)), design("Spare", square(Color::BLACK))];
        let mut d = Document::new(200.0, 200.0);
        d.graph_designs = vec![design("Coin", square(Color::WHITE)), design("Dot", Node { id: NodeId(5), ..square(Color::BLACK) })];
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, graph("Coin", "Dot")).unwrap();
        give(&mut d, ["older-designs"; 2], file, vec![graph("Coin", "Dot")]);
        let mut placement = placed_node(10, "older-designs");
        placement.extras_mut().mask = Some(Box::new(OpacityMask::new(graph("Coin", "Dot"), true)));
        let d = older(d, vec![placement]);
        assert_eq!(held(&d), ["Coin", "Dot", "Coin 2"]);
        let NodeKind::SymbolInstance { symbol, .. } = &d.graph_designs[2].art.kind else { panic!("a symbol instance") };
        assert_eq!(symbol, "placed:older-designs/Leaf");
        // The placed graph names the file's design. The document's own graphs, one of them in the
        // opacity mask of the placed document, name the document's.
        assert_eq!(designs(&d.layers[0]), ["Coin", "Dot", "Coin 2", "Dot", "Coin", "Dot"]);
        let chart = d.symbols.iter().find(|s| s.name == "placed:older-designs/Chart").unwrap();
        assert_eq!(designs(&chart.art), ["Coin 2", "Dot"]);
        assert_eq!(designs(&d.pattern("placed:older-designs/Tile").unwrap().art[0]), ["Dot", "Coin 2"]);
    }

    /// The document's own symbols and patterns, those with the names that the placed file's take
    /// included, name its designs still.
    #[test]
    fn designs_saved_for_older_versions_leave_the_documents_named_resources() {
        let chart = |marker: &str| (Arc::new(graph(marker, "Coin")), vec![Arc::new(graph(marker, "Coin"))]);
        let give_chart = |d: &mut Document, name: &str, marker: &str| {
            let (art, tile) = chart(marker);
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art });
            d.patterns.push(PatternDef::new(name, tile));
        };
        let mut file = Document::new(40.0, 20.0);
        file.graph_designs = vec![design("Coin", square(Color::BLACK)), design("Lost", square(Color::BLACK))];
        give_chart(&mut file, "Chart", "Lost");
        let mut d = Document::new(200.0, 200.0);
        d.graph_designs = vec![design("Coin", square(Color::WHITE))];
        // The document lacks the design `Lost`.
        give_chart(&mut d, "placed:older-own/Chart", "Lost");
        give(&mut d, ["older-own"; 2], file, vec![graph("Lost", "Coin")]);
        let d = older(d, vec![placed_node(10, "older-own")]);
        assert_eq!(held(&d), ["Coin", "Coin 2", "Lost 2"]);
        assert_eq!(designs(&d.layers[0]), ["Lost 2", "Coin 2"]);
        assert_eq!((d.symbols.len(), d.patterns.len()), (2, 2));
        assert_eq!([designs(&d.symbols[0].art), designs(&d.patterns[0].art[0])], [["Lost", "Coin"], ["Lost", "Coin"]]);
        // The file's own chart comes in under a name of its own, with the names its designs got.
        assert_eq!([&d.symbols[1].name, &d.patterns[1].name], ["placed:older-own~2/Chart"; 2]);
        assert_eq!([designs(&d.symbols[1].art), designs(&d.patterns[1].art[0])], [["Lost 2", "Coin 2"], ["Lost 2", "Coin 2"]]);
    }

    /// The objects of the designs that a placed file brings get new ids where the document or its own
    /// designs use theirs, or where they have none.
    #[test]
    fn designs_saved_for_older_versions_have_ids_of_their_own() {
        let with_id = |id, color| Node { id: NodeId(id), ..square(color) };
        let mut file = Document::new(40.0, 20.0);
        file.graph_designs =
            [("Coin", 900), ("Dot", 901), ("Bar", 0), ("Free", 902)].map(|(name, id)| design(name, with_id(id, Color::BLACK))).to_vec();
        let mut d = Document::new(200.0, 200.0);
        d.graph_designs = vec![design("Own", with_id(901, Color::WHITE))];
        give(&mut d, ["older-design-ids"; 2], file, vec![graph("Coin", "Dot"), Node { id: NodeId(3), ..graph("Bar", "Free") }]);
        let d = older(d, vec![placed_node(10, "older-design-ids"), with_id(900, Color::WHITE)]);
        let mut seen = BTreeSet::new();
        d.visit_stored(|n, _| assert!(n.id.0 != 0 && seen.insert(n.id), "{:?} repeats or is missing", n.id));
        assert_eq!(d.layers[0].children().unwrap().last().unwrap().id, NodeId(900));
        let id = |name: &str| d.graph_designs.iter().find(|g| g.name == name).unwrap().art.id;
        assert_eq!((id("Own"), id("Free")), (NodeId(901), NodeId(902)), "ids that nothing else has stay");
        assert_eq!(d.graph_designs.len(), 5);
    }

    /// Two files, one of them placed inside the other, that use a name for different designs keep
    /// their own, and a second file with the same design shares it.
    #[test]
    fn each_placed_file_keeps_its_own_designs_for_older_versions() {
        let with = |color: Color| {
            let mut file = Document::new(40.0, 20.0);
            file.graph_designs.push(design("Coin", square(color)));
            file
        };
        let mut d = Document::new(200.0, 200.0);
        let mut outer = with(Color::BLACK);
        give(&mut outer, ["inner", "placed:older-a/inner"], with(Color::WHITE), vec![graph("Coin", "Coin")]);
        give(&mut d, ["older-a"; 2], outer, vec![graph("Coin", "Coin"), placed_node(20, "inner")]);
        give(&mut d, ["older-b"; 2], with(Color::BLACK), vec![graph("Coin", "Coin")]);
        let d = older(d, vec![placed_node(10, "older-a"), placed_node(11, "older-b")]);
        assert_eq!(held(&d), ["Coin", "Coin 2"]);
        assert_eq!(
            d.graph_designs.iter().map(|g| g.art.appearance.fill_paint()).collect::<Vec<_>>(),
            [Paint::solid(Color::BLACK), Paint::solid(Color::WHITE)]
        );
        assert_eq!(designs(&d.layers[0]), ["Coin", "Coin", "Coin 2", "Coin 2", "Coin", "Coin"]);
    }

    /// A graph lets go of a design its file lacks when the document has one of that name, and keeps
    /// the name otherwise. A document with no room for another design shares an eligible matching
    /// design if it has one and keeps its own designs.
    #[test]
    fn designs_that_cannot_be_saved_for_older_versions_are_let_go() {
        let full = || (1..GraphDesign::MAX).map(|i| design(&format!("Design {i}"), square(Color::WHITE)));
        for (key, in_file, own, want) in [
            ("older-gone", false, vec![], "Coin"),
            ("older-taken", false, vec![design("Coin", square(Color::WHITE))], "-"),
            ("older-full", true, full().chain([design("Coin", square(Color::WHITE))]).collect(), "-"),
            (
                "older-full-shared",
                true,
                full().take(GraphDesign::MAX - 2).chain([design("Coin", square(Color::WHITE)), design("Coin 3", square(Color::BLACK))]).collect(),
                "Coin 3",
            ),
        ] {
            let mut file = Document::new(40.0, 20.0);
            if in_file {
                file.graph_designs.push(design("Coin", square(Color::BLACK)));
            }
            let mut d = Document::new(200.0, 200.0);
            d.graph_designs = own.clone();
            give(&mut d, [key; 2], file, vec![graph("Coin", "Coin")]);
            let d = older(d, vec![placed_node(10, key)]);
            assert_eq!(designs(&d.layers[0]), [want, want], "{key}");
            assert!(d.graph_designs == own, "{key}");
        }
    }

    /// A graph of the document that names a design the document lacks does not take the placed file's, in a
    /// layer and in the original of a pattern that is being edited.
    #[test]
    fn designs_saved_for_older_versions_leave_names_the_document_lacks() {
        for (key, in_original) in [("older-lacking", false), ("older-lacking-original", true)] {
            let mut file = Document::new(40.0, 20.0);
            file.graph_designs.push(design("Coin", square(Color::BLACK)));
            let mut d = Document::new(200.0, 200.0);
            let layer = d.layers[0].id;
            if in_original {
                let original = Some(PatternDef::new("Tile", vec![Arc::new(graph("Coin", "Coin"))]));
                d.pattern_edit = Some(crate::PatternEdit { pattern: "Tile".into(), layer, original });
            } else {
                d.insert(Some(layer), 0, graph("Coin", "Coin")).unwrap();
            }
            give(&mut d, [key; 2], file, vec![graph("Coin", "Coin")]);
            let d = older(d, vec![placed_node(10, key)]);
            assert_eq!(held(&d), ["Coin 2"], "{key}");
            let roots = d.art_roots().map(|root| designs(root)).collect::<Vec<_>>();
            assert_eq!(roots.concat(), ["Coin 2", "Coin 2", "Coin", "Coin"], "{key}");
        }
    }

    /// A symbol and a pattern of the document whose names a placed file's would take, as a file saved
    /// for an older version holds them, keep naming the document's designs, also one it lacks. Those
    /// that the file adds name the file's.
    #[test]
    fn graphs_in_the_documents_own_placed_resources_keep_their_designs() {
        let chart = |name: &str| Symbol { dynamic: false, name: name.into(), art: Arc::new(graph("Coin", "Gone")) };
        let tile = |name: &str| PatternDef::new(name, vec![Arc::new(graph("Coin", "Gone"))]);
        let mut file = Document::new(40.0, 20.0);
        file.graph_designs = ["Coin", "Gone"].map(|name| design(name, square(Color::BLACK))).to_vec();
        file.symbols = ["Chart", "Added"].map(chart).to_vec();
        file.patterns = ["Tile", "Added"].map(tile).to_vec();
        for in_symbol in [true, false] {
            let mut d = Document::new(200.0, 200.0);
            d.graph_designs.push(design("Coin", square(Color::WHITE)));
            let own = if in_symbol {
                d.symbols.push(chart("placed:older-own/Chart"));
                "Chart"
            } else {
                d.patterns.push(tile("placed:older-own/Tile"));
                "Tile"
            };
            give(&mut d, ["older-own"; 2], file.clone(), vec![graph("Coin", "Gone")]);
            let d = older(d, vec![placed_node(10, "older-own")]);
            assert_eq!(held(&d), ["Coin", "Coin 2", "Gone 2"], "{own}");
            assert_eq!(designs(&d.layers[0]), ["Coin 2", "Gone 2"], "{own}");
            let symbols = d.symbols.iter().map(|s| (&s.name, &s.art));
            let named = symbols.chain(d.patterns.iter().map(|p| (&p.name, &p.art[0]))).map(|(name, art)| (name.clone(), designs(art)));
            // The document's own is there first, and the file's come in beside it under a number.
            let mut want = ["Chart", "Added", "Tile", "Added"].map(|name| (format!("placed:older-own~2/{name}"), ["Coin 2", "Gone 2"])).to_vec();
            want.insert(if in_symbol { 0 } else { 2 }, (format!("placed:older-own/{own}"), ["Coin", "Gone"]));
            let want: Vec<_> = want.into_iter().map(|(name, designs)| (name, designs.map(str::to_owned).to_vec())).collect();
            assert_eq!(named.collect::<Vec<_>>(), want, "{own}");
        }
    }

    /// Colors of a placed file that link to a swatch the document defines differently keep their look
    /// without the link in a save for an older version: in the file's art, symbols, patterns and
    /// designs, and in the swatches it brings. The other links stay, also when the file is placed twice.
    #[test]
    fn placed_colors_do_not_link_to_other_swatches_of_the_document() {
        fn links(n: &Node) -> Vec<String> {
            let mut names = vec![];
            walk_all(n, &mut |c| {
                for item in &c.appearance.items {
                    match item.paint() {
                        Paint::Solid { swatch, .. } => names.push(swatch.clone()),
                        Paint::Gradient(g) => names.extend([g.swatch.clone(), g.gradient.stops[0].swatch.clone()]),
                        _ => {}
                    }
                }
            });
            names.into_iter().map(|name| name.unwrap_or_else(|| "-".into())).collect()
        }
        let linked = |name: &str| Paint::Solid { color: Color::BLACK, swatch: Some(name.into()), tint: 1.0 };
        let gradient = |name: Option<&str>, base: Option<&str>| {
            let mut paint = GradientPaint::new(Gradient::default());
            paint.swatch = name.map(str::to_owned);
            paint.gradient.stops[0].set_color(Color::BLACK, base.map(|base| (base.to_owned(), 1.0)));
            Paint::Gradient(Box::new(paint))
        };
        let swatch = |name: &str, paint: Paint| Swatch { name: name.into(), paint, global: true, spot: false };
        let filled = |paint: Paint| Arc::new(Node { appearance: Appearance::basic(paint, Paint::None, 0.0).into(), ..square(Color::BLACK) });
        let (black, white) = (Paint::solid(Color::BLACK), Paint::solid(Color::WHITE));

        let mut file = Document::new(40.0, 20.0);
        file.swatches.extend([
            swatch("Ink", black.clone()),
            swatch("Same", black.clone()),
            swatch("New", black.clone()),
            swatch("Tint", linked("Ink")),
            swatch("Shade", linked("Ink")),
            swatch("Fade", gradient(None, Some("Ink"))),
            swatch("Blend", gradient(None, Some("Same"))),
        ]);
        let paints = [
            linked("Ink"),
            linked("Same"),
            linked("New"),
            linked("Tint"),
            linked("Shade"),
            gradient(Some("Fade"), Some("Ink")),
            gradient(Some("Blend"), Some("Same")),
            // The file has no such swatch, and the document has one.
            linked("Lost"),
        ];
        let colors = Node::group(NodeId(0), paints.into_iter().map(filled).collect());
        file.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art: Arc::new(colors.clone()) });
        file.patterns.push(PatternDef::new("Tile", vec![Arc::new(colors.clone())]));
        file.graph_designs.push(design("Coin", colors.clone()));

        let mut d = Document::new(200.0, 200.0);
        // The document holds `Shade` as this save would bring it, without the link to `Ink`.
        d.swatches.extend([
            swatch("Ink", white.clone()),
            swatch("Same", black.clone()),
            swatch("Shade", black.clone()),
            swatch("Fade", white.clone()),
            swatch("Lost", white.clone()),
        ]);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node { id: NodeId(30), ..(*filled(linked("Ink"))).clone() }).unwrap();
        for key in ["older-inks", "older-inks-again"] {
            give(&mut d, [key; 2], file.clone(), vec![graph("Coin", "Coin"), colors.clone()]);
        }
        let d = older(d, vec![placed_node(10, "older-inks"), placed_node(11, "older-inks-again")]);

        let want = ["-", "Same", "New", "Tint", "Shade", "-", "-", "Blend", "Same", "-"];
        assert_eq!(links(&d.layers[0]), [&want[..], &want[..], &["Ink"]].concat());
        for key in ["older-inks", "older-inks-again"] {
            let badge = d.symbols.iter().find(|s| s.name == format!("placed:{key}/Badge")).unwrap();
            assert_eq!(links(&badge.art), want, "symbol of {key}");
            assert_eq!(links(&d.pattern(&format!("placed:{key}/Tile")).unwrap().art[0]), want, "pattern of {key}");
        }
        assert_eq!(held(&d), ["Coin"]);
        assert_eq!(links(&d.graph_designs[0].art), want);
        let paint = |name: &str| d.swatch(name).unwrap().paint.clone();
        assert_eq!(["Ink", "Tint", "New"].map(paint), [white, black.clone(), black]);
        assert_eq!(paint("Blend"), gradient(None, Some("Same")));
    }

    /// The free name of a design is no longer than a design's name can be.
    #[test]
    fn a_long_design_name_saved_for_older_versions_fits() {
        let name = "C".repeat(GraphDesign::MAX_NAME);
        let mut file = Document::new(40.0, 20.0);
        file.graph_designs.push(design(&name, square(Color::BLACK)));
        let mut d = Document::new(200.0, 200.0);
        d.graph_designs.push(design(&name, square(Color::WHITE)));
        give(&mut d, ["older-long"; 2], file, vec![graph(&name, &name)]);
        let d = older(d, vec![placed_node(10, "older-long")]);
        let new = &d.graph_designs[1].name;
        assert_ne!(*new, name);
        assert_eq!(GraphDesign::clean_name(new).as_ref(), Some(new));
        assert_eq!(designs(&d.layers[0]), [new.as_str(), new.as_str()]);
    }

    /// A design of the document or of a placed file that would pass the objects a design holds with
    /// the art of the file placed in it shows a symbol of that art, so opening the save keeps the
    /// design. One that fits shows the art. Neither shows the file's preview.
    #[test]
    fn designs_too_large_with_their_placed_art_are_saved_with_a_symbol_of_it() {
        let mut png = vec![];
        image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 200, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let png = Arc::new(png);
        let mut file = Document::new(40.0, 20.0);
        file.graph_designs.push(design("Coin", placed_node(20, "inner")));
        let many = || vec![square(Color::BLACK); GraphDesign::MAX_NODES];
        give(&mut file, ["inner", "placed:older-large/inner"], Document::new(40.0, 20.0), many());
        file.images.get_mut("inner").unwrap().proxy = Some(png.clone());
        let mut d = Document::new(200.0, 200.0);
        d.graph_designs = vec![
            design("Own", placed_node(21, "own-large")),
            design("Small", placed_node(22, "own-small")),
            design("Outer", placed_node(23, "own-outer")),
        ];
        // A file that holds one that is too large.
        let mut outer = Document::new(40.0, 20.0);
        give(&mut outer, ["inner", "placed:own-outer/inner"], Document::new(40.0, 20.0), many());
        outer.images.get_mut("inner").unwrap().proxy = Some(png.clone());
        give(&mut d, ["own-outer"; 2], outer, vec![placed_node(24, "inner")]);
        give(&mut d, ["own-large"; 2], Document::new(40.0, 20.0), many());
        give(&mut d, ["own-small"; 2], Document::new(40.0, 20.0), vec![square(Color::BLACK)]);
        for key in ["own-large", "own-small"] {
            d.images.get_mut(key).unwrap().proxy = Some(png.clone());
        }
        give(&mut d, ["older-large"; 2], file, vec![graph("Coin", "Coin")]);
        // An image of the document that has the key of the preview, with other bytes.
        let other = ImageBlob::new("image/png", vec![1]);
        let taken = ImageBlob::new("image/png", png.to_vec()).content_key();
        d.images.insert(taken.clone(), other.clone());
        let mut d = older(d, vec![placed_node(10, "older-large")]);
        assert_eq!(d.images[&taken], other);
        // What opening the save and saving it again do.
        d.tidy_graph_designs();
        d.drop_placed_resources();
        assert_eq!(held(&d), ["Own", "Small", "Outer", "Coin"]);
        // The paths and images in `art`.
        let drawn = |art: &Node| {
            let (mut paths, mut images) = (0, 0);
            walk_all(art, &mut |n| match &n.kind {
                NodeKind::Path { .. } => paths += 1,
                NodeKind::Image(_) => images += 1,
                _ => {}
            });
            (paths, images)
        };
        for i in [0, 2, 3] {
            let GraphDesign { name, art } = &d.graph_designs[i];
            let NodeKind::SymbolInstance { symbol, xf } = &art.kind else { panic!("{name} shows a symbol") };
            // The 20 × 20 square of a symbol in the box of the placed document.
            assert_eq!(*xf, Affine::translate((20.0, 10.0)) * Affine::scale_non_uniform(2.0, 1.0), "{name}");
            let shown: Vec<_> = d.symbols.iter().filter(|s| s.name == *symbol).map(|s| drawn(&s.art)).collect();
            assert_eq!(shown, [(GraphDesign::MAX_NODES, 0)], "{name} keeps all of the art, also of a file in a file");
        }
        assert_eq!(drawn(&d.graph_designs[1].art), (1, 0), "a design that fits keeps the art");
    }
}
