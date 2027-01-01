//! The symbols whose instances are in the contents of an envelope of the editing data
//! ([`super::envelope`]), which the envelope is drawn with where it is compared with its drawn art.
//!
//! An envelope can hold symbol instances
//! (<https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/distort-objects-with-envelopes.html>).
//! The drawn art has the symbols' art bent from the box of that art. A document measures an instance
//! in an envelope as a square of a fixed size instead, so the envelope is given the box it maps from
//! ([`Shown::mapped_from_art`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::union_opt;
use kurbo::Affine;
use vectorcraft_doc::live::{EnvelopeSource, generation_refusals, keep_envelope_source, with_inner_generation_budget};
use vectorcraft_doc::{Document, MAX_SLICE_GROWTH, Node, NodeId, NodeKind, Symbol};

use super::envelope::saved_margin;
use super::obj::Obj;
use super::{DrawnSteps, StepRoom};
use crate::symbol_guides::{Grid, Options};

/// The most objects that the instances in an envelope's contents may draw, those in the art of
/// symbols inside symbols, the steps of blends and the copies of repeats counted each time, for the
/// envelope to be compared with them: VectorCraft's own limit. A few small symbols that hold
/// instances of each other can draw any number.
const MAX_DRAWN: usize = 10_000;
/// How deep symbols may nest in the art of those instances.
const MAX_NESTING: usize = 32;

/// The symbols that the instances in an envelope's contents show, directly or in the art of other
/// symbols, with their 9-slice guides.
pub(super) struct Shown {
    doc: Document,
    art: HashMap<String, Arc<Node>>,
    /// What takes the art of a symbol back to the size it was read at ([`Self::at_scale`]).
    back: Affine,
}

impl Shown {
    /// Those that `envelope` and `drawn`, its drawn art, show of the symbols of `doc`, whose 9-slice
    /// guides are read as `guides`. `None` when they have no instance, and when the instances can't be
    /// drawn as the opened document draws them: one of a symbol that `doc` doesn't have, that holds itself
    /// or that has art not made yet (`unmade`), one that a live object or a geometry effect repeats or
    /// reshapes, and more than [`MAX_DRAWN`] objects.
    /// With `scaled`, the art of the symbols is still to be drawn at another scale ([`Self::at_scale`]),
    /// which changes how large the corners of a symbol with 9-slice guides come out, so such a symbol
    /// gives `None` too.
    pub(super) fn of<'a>(
        both: [&'a Node; 2],
        doc: &'a Document,
        guides: &'a [(String, Option<Grid>)],
        scaled: bool,
        unmade: &'a dyn Fn(&Node) -> bool,
    ) -> Option<Self> {
        let sliced = guides.iter().filter(|(_, grid)| grid.is_some()).map(|(name, _)| name.as_str()).collect();
        let drawn = Drawn::by(both, doc, sliced, unmade)?;
        let of_shown = |name: &str| drawn.counts.contains_key(name);
        let guides: Vec<_> = guides.iter().filter(|(name, _)| of_shown(name)).cloned().collect();
        if scaled && !guides.is_empty() {
            return None;
        }
        let mut shown = Document::new(1.0, 1.0);
        shown.symbols = doc.symbols.iter().filter(|s| of_shown(&s.name)).cloned().collect();
        // Guides that can't be used are noted when the document gets its own.
        crate::symbol_guides::settle(&mut shown, &guides);
        let art = art_by_name(&shown);
        Some(Self { doc: shown, art, back: Affine::IDENTITY })
    }

    /// The symbols with their art drawn `k` times as large, as the reader of a Large Canvas file draws it
    /// once the file is read: with its strokes and effects, and with the blends that would then make
    /// another number of steps as their drawn steps, those in `steps` or the ones they make now. The
    /// copies of those steps get ids of `doc`, whose own symbols stay as they are. As they are without `k`.
    /// `None` when the instances in `both`, the envelope and its drawn art, can't be drawn with those steps
    /// ([`Self::of`]), or when the steps show a symbol that isn't one of these.
    pub(super) fn at_scale(
        mut self,
        k: Option<f64>,
        both: [&Node; 2],
        doc: &mut Document,
        steps: &DrawnSteps,
        unmade: &dyn Fn(&Node) -> bool,
    ) -> Option<Self> {
        let Some(k) = k else { return Some(self) };
        let mut room = StepRoom::default();
        std::mem::swap(&mut doc.symbols, &mut self.doc.symbols);
        crate::import::put_back_in_symbols(doc, steps, k, &mut room);
        room.refill();
        crate::import::keep_steps_in_symbols(doc, k, &mut room);
        std::mem::swap(&mut doc.symbols, &mut self.doc.symbols);
        Drawn::by(both, &self.doc, HashSet::new(), unmade)?;
        crate::import::scale_symbol_art(&mut self.doc.symbols, k);
        self.art = art_by_name(&self.doc);
        self.back = Affine::scale(1.0 / k);
        Some(self)
    }

    /// `n`, art of the envelope or its drawn art, with its instances placed as the opened document places
    /// them, so that they draw the art of [`Self::at_scale`] where and as large as they drew it before.
    pub(super) fn placed<'a>(&self, n: &'a Node) -> Cow<'a, Node> {
        if self.back == Affine::IDENTITY {
            return Cow::Borrowed(n);
        }
        let mut placed = n.clone();
        crate::import::place_instances_in(&mut placed, self.back);
        Cow::Owned(placed)
    }

    /// Gives `doc` the symbols, which it has none of.
    pub(super) fn put_in(&self, doc: &mut Document) {
        doc.symbols.clone_from(&self.doc.symbols);
        for s in &self.doc.symbols {
            Options::of(&self.doc, &s.name).give(doc, &s.name);
        }
    }

    /// The art of the symbol of each instance in `n`, one for every instance.
    pub(super) fn art_in<'a>(&'a self, n: &Node) -> Vec<&'a Arc<Node>> {
        let mut found = vec![];
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                found.extend(self.art.get(symbol));
            }
        });
        found
    }

    /// Envelope `kind`, read from dictionary `o`, mapping from the box of the art that its contents
    /// draw, with the margins of that art's strokes where the file saves its size with them
    /// ([`saved_margin`]). `None` where it maps from that box already.
    pub(super) fn mapped_from_art(&self, o: &Obj, kind: &NodeKind, scale: f64) -> Option<NodeKind> {
        let NodeKind::Envelope { content, options, .. } = kind else { return None };
        let boxes = self.doc.symbol_boxes();
        let (mut stroked, mut plain) = (None, None);
        for c in content {
            let c = self.placed(c);
            stroked = union_opt(stroked, c.visual_bounds_with(&boxes));
            plain = union_opt(plain, c.geometric_bounds_with(&boxes));
        }
        let (stroked, plain) = (stroked?, plain?);
        let margin = if options.distort_appearance { saved_margin(o, stroked, plain, scale).unwrap_or_default() } else { [0.0; 4] };
        let was = *options;
        let mut envelope = Node::new(NodeId(0), kind.clone());
        if let NodeKind::Envelope { options, .. } = &mut envelope.kind {
            options.bounds_margin = margin;
        }
        keep_envelope_source(&mut envelope, Some(EnvelopeSource { bounds: plain, edit_margin: false }));
        let moved = matches!(&envelope.kind, NodeKind::Envelope { options, .. } if *options != was);
        moved.then_some(envelope.kind)
    }
}

/// The art of each symbol of `doc` by the symbol's name.
fn art_by_name(doc: &Document) -> HashMap<String, Arc<Node>> {
    doc.symbols.iter().map(|s| (s.name.clone(), Arc::clone(&s.art))).collect()
}

/// Whether `n`, its descendants, or any of their opacity masks contain a symbol instance.
pub(super) fn holds_instance(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. })
        || n.extras().mask.as_ref().is_some_and(|mask| holds_instance(&mask.art))
        || n.children().into_iter().flatten().any(|child| holds_instance(child))
}

/// Collects instance names and counts objects other than ruler guides, including mask art.
/// Returns false when the art exceeds the object budget or an instance can be copied or reshaped.
fn instances_in<'a>(n: &'a Node, found: &mut Vec<&'a str>, left: &mut usize) -> bool {
    let Some(remaining) = left.checked_sub(usize::from(!n.is_ruler_guide())) else { return false };
    *left = remaining;
    let before = found.len();
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        found.push(symbol);
    }
    if !n.children().into_iter().flatten().all(|c| instances_in(c, found, left)) {
        return false;
    }
    let holds_once = matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Envelope { .. });
    if found.len() > before && !holds_once {
        return false;
    }
    if n.extras().mask.as_ref().is_some_and(|mask| !instances_in(&mask.art, found, left)) {
        return false;
    }
    let reshaped = |effects: &[vectorcraft_doc::Effect]| vectorcraft_effects::has_geometry(effects);
    found.len() == before || !(reshaped(&n.appearance.effects) || n.appearance.items.iter().any(|i| reshaped(i.effects())))
}

/// Takes the objects that the blends and repeats in `n`, mask art included, draw beyond those they hold
/// from `left`. Returns false when they draw more than that.
fn take_copies(n: &Node, left: &mut usize) -> bool {
    if matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_)) {
        let refusals = generation_refusals();
        // What it holds was counted before and gives its place to the art.
        let held = n.count_with_masks();
        let mut room = left.saturating_add(held);
        let art = with_inner_generation_budget(&mut room, || vectorcraft_effects::expand_live_deep(None, n));
        let more = art.count_with_masks().saturating_sub(held);
        let rest = left.checked_sub(more).filter(|_| generation_refusals() == refusals);
        *left = rest.unwrap_or(0);
        // The art in masks isn't expanded with the rest, so its copies are still to be taken.
        let expanded = !matches!(art.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_));
        return rest.is_some() && expanded && take_copies(&art, left);
    }
    n.extras().mask.as_ref().is_none_or(|mask| take_copies(&mask.art, left)) && n.children().into_iter().flatten().all(|c| take_copies(c, left))
}

/// How many objects the instances of the symbols of a document draw.
struct Drawn<'a> {
    symbols: HashMap<&'a str, &'a Symbol>,
    unmade: &'a dyn Fn(&Node) -> bool,
    /// The symbols with 9-slice guides, which can draw an object in pieces: each of their objects counts
    /// as the most it can become.
    sliced: HashSet<&'a str>,
    /// The objects one instance of a symbol draws and how many symbols deep it nests, itself included, by
    /// the symbol's name; `None` while they are counted, which an instance of a symbol in its own art
    /// finds, and where they can't be.
    counts: HashMap<&'a str, Option<(usize, usize)>>,
}

impl<'a> Drawn<'a> {
    /// What the instances in `both` draw of the symbols of `doc`, those of the names `sliced` with 9-slice
    /// guides. `None` when there is no instance or one can't be drawn ([`Shown::of`]).
    fn by(both: [&'a Node; 2], doc: &'a Document, sliced: HashSet<&'a str>, unmade: &'a dyn Fn(&Node) -> bool) -> Option<Self> {
        let mut names = vec![];
        let mut left = usize::MAX;
        if !both.into_iter().all(|n| instances_in(n, &mut names, &mut left)) || names.is_empty() {
            return None;
        }
        let symbols = doc.symbols.iter().map(|s| (s.name.as_str(), s)).collect();
        let mut drawn = Drawn { symbols, unmade, sliced, counts: HashMap::new() };
        drawn.count_all(names, 0, 0)?;
        Some(drawn)
    }

    /// `drawn` and the objects that an instance of each of `names` draws, in the art of `nesting` symbols,
    /// and how many symbols deep the deepest of them nests.
    fn count_all(&mut self, names: Vec<&'a str>, drawn: usize, nesting: usize) -> Option<(usize, usize)> {
        names.into_iter().try_fold((drawn, 0), |(all, deepest), name| {
            let (more, deep) = self.count(name, nesting)?;
            let all = all.saturating_add(more);
            (all <= MAX_DRAWN).then_some((all, deepest.max(deep)))
        })
    }

    fn count(&mut self, name: &'a str, nesting: usize) -> Option<(usize, usize)> {
        if let Some(known) = self.counts.get(name) {
            return known.filter(|(_, deep)| nesting + deep <= MAX_NESTING);
        }
        self.counts.insert(name, None);
        let symbol = *self.symbols.get(name)?;
        let mut names = vec![];
        let mut left = MAX_DRAWN;
        if nesting >= MAX_NESTING || (self.unmade)(&symbol.art) || !instances_in(&symbol.art, &mut names, &mut left) {
            return None;
        }
        if !take_copies(&symbol.art, &mut left) {
            return None;
        }
        let growth = if self.sliced.contains(name) { MAX_SLICE_GROWTH as usize } else { 1 };
        let counted = self.count_all(names, MAX_DRAWN - left, nesting + 1);
        let counted = counted.map(|(all, deep)| (all.saturating_mul(growth), deep + 1)).filter(|(all, _)| *all <= MAX_DRAWN);
        self.counts.insert(name, counted);
        counted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(id: u64, symbol: &str) -> Arc<Node> {
        Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }))
    }

    /// A document with a symbol for each name, whose art is a group with an instance of each of the
    /// symbols named beside it.
    fn with_symbols(defs: &[(&str, &[&str])]) -> Document {
        let mut doc = Document::new(100.0, 100.0);
        for (name, held) in defs {
            let members = held.iter().map(|held| instance(1, held)).collect();
            doc.symbols.push(Symbol { name: (*name).into(), art: Arc::new(Node::group(NodeId(2), members)), dynamic: false });
        }
        doc
    }

    /// The names of the symbols that `content` shows of `doc`.
    fn shown(doc: &Document, content: &[Arc<Node>]) -> Option<Vec<String>> {
        let (envelope, drawn) = (Node::group(NodeId(9), content.to_vec()), Node::group(NodeId(8), vec![]));
        Shown::of([&envelope, &drawn], doc, &[], false, &|_| false).map(|shown| shown.doc.symbols.into_iter().map(|s| s.name).collect())
    }

    /// The symbols of the instances and those inside their art are found, and no others. Contents
    /// without an instance have none, and neither has an instance of a symbol the document doesn't have
    /// or of one that holds itself.
    #[test]
    fn the_symbols_that_an_envelopes_contents_show_are_found() {
        let doc = with_symbols(&[
            ("Inner", &[]),
            ("Outer", &["Inner", "Inner"]),
            ("Other", &[]),
            ("Lost", &["Missing"]),
            ("Loop", &["Back"]),
            ("Back", &["Loop"]),
        ]);
        let grouped = |name| Arc::new(Node::group(NodeId(3), vec![instance(4, name)]));
        assert_eq!(shown(&doc, &[instance(5, "Inner")]), Some(vec!["Inner".into()]));
        assert_eq!(shown(&doc, &[grouped("Outer")]), Some(vec!["Inner".into(), "Outer".into()]));
        assert_eq!(shown(&doc, &[Arc::new(Node::group(NodeId(3), vec![]))]), None);
        for name in ["Missing", "Lost", "Loop"] {
            assert_eq!(shown(&doc, &[instance(5, "Inner"), grouped(name)]), None, "{name}");
        }
    }

    /// Art that isn't made yet has no look to compare, in a symbol inside another too. Neither have
    /// 9-slice guides of art that is still to be scaled.
    #[test]
    fn symbols_with_art_that_is_still_to_change_are_not_drawn() {
        let doc = with_symbols(&[("Inner", &[]), ("Outer", &["Inner"])]);
        let (envelope, drawn) = (instance(5, "Outer"), Node::group(NodeId(8), vec![]));
        let both: [&Node; 2] = [&envelope, &drawn];
        let unmade = |art: &Node| art.children().is_none_or(Vec::is_empty);
        assert!(Shown::of(both, &doc, &[], false, &unmade).is_none());
        let guides = [("Inner".to_string(), Some([1.0, 3.0, 3.0, 1.0]))];
        assert!(Shown::of(both, &doc, &guides, false, &|_| false).is_some());
        assert!(Shown::of(both, &doc, &guides, true, &|_| false).is_none());
        assert!(Shown::of(both, &doc, &[("Other".to_string(), None)], true, &|_| false).is_some());
    }

    /// At ten times their size the symbols have strokes ten times as wide, an instance in their art is
    /// placed ten times as far, and a blend that would make another number of steps is the steps it makes
    /// now, or its drawn steps where the file has them. Steps that show a symbol the envelope doesn't show
    /// otherwise can't be drawn. The document keeps its own symbols, and an instance of the envelope is
    /// placed at a tenth.
    #[test]
    fn symbols_are_drawn_at_the_scale_they_open_at() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::Appearance;
        use vectorcraft_doc::blend::blend_steps;
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
        let square = |id: u64, x: f64, color: Color| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 4.0, 4.0));
            Arc::new(Node::path(NodeId(id), path, Appearance::basic(Paint::solid(color), Paint::solid(color), 1.0)))
        };
        let keys = vec![square(20, 0.0, Color::rgb(1.0, 0.0, 0.0)), square(21, 20.0, Color::rgb(0.0, 0.0, 1.0))];
        let spec = BlendSpec { spacing: BlendSpacing::SmoothColor, ..Default::default() };
        let steps: usize = blend_steps(&keys, &spec).into_iter().sum();
        let blend = Node::new(NodeId(22), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        assert!(!super::super::blend::same_steps_scaled(&blend.kind, 10.0));
        let at = |by: Affine| Node::new(NodeId(23), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: by });
        let mut doc = with_symbols(&[("Inner", &[]), ("Outer", &[]), ("Other", &[])]);
        doc.symbols[0].art = square(24, 0.0, Color::BLACK);
        doc.symbols[1].art = Arc::new(Node::group(NodeId(25), vec![Arc::new(at(Affine::translate((3.0, 4.0)))), Arc::new(blend.clone())]));
        let before = doc.symbols.clone();
        let (envelope, drawn) = (instance(5, "Outer"), Node::group(NodeId(8), vec![]));
        let mut scaled = |k: Option<f64>, steps: &DrawnSteps| {
            let both: [&Node; 2] = [&envelope, &drawn];
            let shown = Shown::of(both, &doc, &[], k.is_some(), &|_| false).expect("symbols");
            let scaled = shown.at_scale(k, both, &mut doc, steps, &|_| false);
            assert_eq!(doc.symbols, before);
            scaled
        };

        let same = scaled(None, &DrawnSteps::default()).expect("the symbols");
        assert_eq!(same.doc.symbols, before[..2]);
        assert!(matches!(same.placed(&envelope), Cow::Borrowed(_)));

        for (symbol, members) in [("Inner", Some(1)), ("Other", None)] {
            let mut steps = DrawnSteps::default();
            steps.remember(&blend, Node::group(NodeId(26), vec![instance(27, symbol)]).kind, false);
            let drawn = scaled(Some(10.0), &steps).map(|shown| shown.doc.symbols[1].art.children().expect("a group")[1].clone());
            assert_eq!(drawn.map(|steps| steps.children().map_or(0, Vec::len)), members, "{symbol}");
        }

        let large = scaled(Some(10.0), &DrawnSteps::default()).expect("the symbols at their scale");
        let [inner, outer] = large.doc.symbols.as_slice() else { panic!("two symbols: {:?}", large.doc.symbols) };
        let width = inner.art.appearance.stroke().map_or(0.0, |s| s.width);
        assert!((width - 10.0).abs() < 1e-9, "{width}");
        let [held, steps_now] = outer.art.children().expect("a group").as_slice() else { panic!("{:?}", outer.art) };
        let xf_of = |n: &Node| if let NodeKind::SymbolInstance { xf, .. } = n.kind { xf.as_coeffs() } else { panic!("{:?}", n.kind) };
        let near = |got: [f64; 6], want: [f64; 6]| got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9);
        assert!(near(xf_of(held), [1.0, 0.0, 0.0, 1.0, 30.0, 40.0]), "{held:?}");
        assert!(matches!(steps_now.kind, NodeKind::Group { .. }), "{:?}", steps_now.kind);
        assert_eq!(steps_now.children().map(Vec::len), Some(steps + 2));
        assert!(large.art_in(&envelope).into_iter().eq([&outer.art]));
        assert!(near(xf_of(&large.placed(&envelope)), [0.1, 0.0, 0.0, 0.1, 0.0, 0.0]));
    }

    /// Symbols nest 32 deep and no deeper, whichever of them the contents show first.
    #[test]
    fn the_nesting_limit_counts_symbols_seen_before() {
        let names: Vec<String> = (0..=MAX_NESTING).map(|i| format!("S{i}")).collect();
        let held: Vec<Vec<&str>> = (0..=MAX_NESTING).map(|i| names.get(i + 1).map(String::as_str).into_iter().collect()).collect();
        let defs: Vec<(&str, &[&str])> = names.iter().map(String::as_str).zip(held.iter().map(Vec::as_slice)).collect();
        let doc = with_symbols(&defs);
        for first in ["S1", "S32"] {
            assert_eq!(shown(&doc, &[instance(5, first), instance(6, "S0")]), None, "{first}");
            assert_eq!(shown(&doc, &[instance(5, first), instance(6, "S1")]).map(|names| names.len()), Some(MAX_NESTING), "{first}");
        }
    }

    /// Symbols that each hold two instances of the next draw twice as many objects at every level, so a
    /// few levels are drawn and many aren't.
    #[test]
    fn symbols_that_draw_too_many_objects_are_not_drawn() {
        let doubled = |levels: usize| {
            let names: Vec<String> = (0..=levels).map(|i| format!("S{i}")).collect();
            let held: Vec<Vec<&str>> = (0..=levels).map(|i| names.get(i + 1).map_or(vec![], |next| vec![next.as_str(); 2])).collect();
            let defs: Vec<(&str, &[&str])> = names.iter().map(String::as_str).zip(held.iter().map(Vec::as_slice)).collect();
            shown(&with_symbols(&defs), &[instance(5, "S0")]).map(|names| names.len())
        };
        assert_eq!(doubled(5), Some(6));
        assert_eq!(doubled(20), None);
        let mut doc = with_symbols(&[("Leaf", &[])]);
        let child = Arc::clone(&doc.symbols[0].art);
        doc.symbols[0].art = Arc::new(Node::group(NodeId(3), vec![Arc::clone(&child); MAX_DRAWN]));
        assert_eq!(shown(&doc, &[instance(5, "Leaf")]), None);
        // With 9-slice guides each object can be drawn in pieces.
        doc.symbols[0].art = Arc::new(Node::group(NodeId(3), vec![child; 1000]));
        let (envelope, drawn) = (instance(5, "Leaf"), Node::group(NodeId(8), vec![]));
        let both: [&Node; 2] = [&envelope, &drawn];
        let guides = [("Leaf".to_string(), Some([1.0, 3.0, 3.0, 1.0]))];
        assert!(Shown::of(both, &doc, &[], false, &|_| false).is_some());
        assert!(Shown::of(both, &doc, &guides, false, &|_| false).is_none());
    }

    /// The steps that a live blend in a symbol's art draws count each time an instance shows them, and so
    /// do those of one in a group or in an opacity mask.
    #[test]
    fn the_steps_of_a_blend_in_a_symbol_count_as_drawn() {
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
        let square = |x: f64| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 10.0, 10.0));
            Arc::new(Node::path(NodeId(4), path, vectorcraft_doc::Appearance::default()))
        };
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1_000), ..Default::default() });
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: vec![square(0.0), square(90.0)], spec });
        let grouped = Node::group(NodeId(2), vec![Arc::new(blend.clone())]);
        let mut masked = Node::group(NodeId(2), vec![square(0.0)]);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(grouped.clone(), true)));
        let short = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let mut around = Node::new(NodeId(5), NodeKind::Blend { children: vec![square(0.0), square(90.0)], spec: short });
        around.extras_mut().mask = masked.extras().mask.clone();
        let places = [("the art itself", blend), ("a group", grouped), ("an opacity mask", masked), ("the mask of a blend", around)];
        for (place, art) in places {
            let mut doc = with_symbols(&[("Steps", &[])]);
            doc.symbols[0].art = Arc::new(art);
            for (instances, drawn) in [(5, true), (11, false)] {
                let content: Vec<_> = (0..instances).map(|i| instance(10 + i, "Steps")).collect();
                assert_eq!(shown(&doc, &content).is_some(), drawn, "{instances} instances, the blend in {place}");
            }
        }
    }

    /// An instance that a Transform with copies draws again isn't drawn for the comparison, whether the
    /// effect is the instance's or that of a group around it.
    #[test]
    fn instances_under_a_geometry_effect_are_not_drawn() {
        let doc = with_symbols(&[("Inner", &[])]);
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), visible: true, params: serde_json::json!({ "copies": 3 }) };
        let affected = |mut n: Node| {
            n.appearance.effects.push(effect.clone());
            Arc::new(n)
        };
        let own = affected(Node::clone(&instance(5, "Inner")));
        let around = affected(Node::group(NodeId(3), vec![instance(5, "Inner")]));
        for (what, content) in [("its own", own), ("a group's", around)] {
            assert_eq!(shown(&doc, &[content]), None, "{what}");
        }
    }
}
