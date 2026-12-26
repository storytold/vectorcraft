//! Type in the art of a `.ai` file's symbols. The reader keeps each text object of a symbol's
//! definition as an empty text slot ([`ai::slot_of`]), and the import fills it with the type the
//! file's text document makes of its story, placed in the symbol's space. Instances of the symbol
//! then draw the type wherever they are, as the page draws it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

use kurbo::BezPath;
use vectorcraft_doc::TextObject;

use super::build::{SlotFonts, frames_join_slots, place_frame_paint};
use super::plan::{Made, StoryReads, blank_frame, make_slots};
use super::slots::{
    Content, Filled, MAX_PAIRS, MAX_TEXT, OUTLINE_REACH, SYMBOLS_LEFT_OUT, SlotInfo, box_with_line, collect_slots, drawn_box, extent, fill_slots,
    private_use, words,
};
use super::{Affine, Arc, Document, Node, NodeId, NodeKind, PathData, Rect, ai};
use crate::import::ate::area_length_fits;

/// How deep instances inside symbols' art are followed to find where their type draws.
const MAX_NESTING: usize = 16;

/// How deep a symbol's groups are searched for type: as deep as the reader keeps them.
const MAX_GROUP_DEPTH: usize = 1024;

/// How many places of symbols' type [`instance_type_boxes`] finds at most.
const MAX_PLACES: usize = 10_000;

/// How many objects [`instance_type_boxes`] visits at most, inside instances included.
const MAX_VISITS: usize = 100_000;

/// Why a file whose symbols hold type the text document doesn't make isn't read from its layers.
const SYMBOL_TYPE_UNREAD: &str = "a symbol holds type that its text document doesn't make";

/// Why a file whose symbols hold more type than an import makes isn't read from its layers.
const SYMBOL_TYPE_TOO_LONG: &str = "it has too much text";

/// Why a symbol whose type the file's large canvas scale takes out of the ranges a document has is
/// left out, and why the file isn't read from its layers when they can't do without the symbol.
const SYMBOL_TYPE_TOO_LARGE: &str = "a symbol's type is too large at its large canvas scale";

/// Why a file isn't read from its layers when the placement walk hits a visit, placement, depth,
/// or nesting limit, or when comparing the places with the page exceeds a comparison or search limit.
const SYMBOL_TYPE_PLACES: &str = "its symbols' type is placed too many times, or too deep in other symbols, to compare with its page";

/// The most texts next to each other on the page that are compared with a region as one.
const MAX_SPLIT: usize = 16;

/// Why layer slots that need page type can't be filled when symbol instances also draw it.
pub(super) const SYMBOL_TYPE_SHARED_PAGE: &str = "its symbols' type and its layers' type that isn't made share its page";

/// The text objects' own frames and paths, by their slot's id ([`ai::Structure::slot_frames`]).
type Frames = HashMap<NodeId, Option<BezPath>>;

/// The regions of the type in each symbol's space, by the symbol's name.
type Regions = HashMap<String, Vec<Region>>;

/// Text objects made from the text document: the story, the frame's place in it, and the object's id.
type MadeText = Vec<(u32, usize, NodeId)>;

/// What each text slot became, by the slot's id.
type FilledSlots = HashMap<NodeId, Filled>;

/// Where a symbol's type draws, whether it shows, and its spelling shared by every instance.
pub(super) struct Region {
    rect: Rect,
    visible: bool,
    spelling: Arc<Spelling>,
}

/// The lowercased words and runs of non-ASCII characters, each with how often it is there, and the
/// characters with whitespace removed. Private-use characters split words and non-ASCII runs.
#[derive(Default)]
struct Spelling {
    words: BTreeMap<String, usize>,
    non_ascii_runs: BTreeMap<String, usize>,
    characters: String,
    has_private_use: bool,
}

impl Spelling {
    fn add(&mut self, text: &str) {
        let text = text.to_lowercase();
        for word in words(&text) {
            *self.words.entry(word).or_default() += 1;
        }
        for run in text.split(|c: char| c.is_ascii() || c.is_whitespace() || private_use(c)).filter(|run| !run.is_empty()) {
            *self.non_ascii_runs.entry(run.to_owned()).or_default() += 1;
        }
        self.characters.extend(text.chars().filter(|c| !c.is_whitespace()));
        self.has_private_use |= text.chars().any(private_use);
    }

    /// The spelling of `text`.
    fn of(text: &str) -> Self {
        let mut spelling = Self::default();
        spelling.add(text);
        spelling
    }

    /// The pieces of type that a region must hold to hold this: the words and the runs of non-ASCII
    /// characters, each with how often it is there, or without ASCII words all the characters.
    fn pieces(&self) -> impl Iterator<Item = (Piece<'_>, usize)> {
        let wordless = self.words.is_empty();
        let words = self.words.iter().map(|(w, times)| (Piece::Word(w, self.has_private_use), *times));
        let runs = self.non_ascii_runs.iter().filter(move |_| !wordless).map(|(r, times)| (Piece::Run(r), *times));
        words.chain(runs).chain(wordless.then_some((Piece::Characters(&self.characters), 1)))
    }

    /// Checks whether this spelling holds `piece`, spending one search per substring check.
    fn holds(&self, piece: Piece<'_>, checks: &mut Checks) -> Result<bool, &'static str> {
        match piece {
            Piece::Word(word, false) => Ok(self.words.contains_key(word)),
            Piece::Word(word, true) => {
                for own in self.words.keys() {
                    checks.search()?;
                    if own.contains(word) {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Piece::Run(run) | Piece::Characters(run) => {
                checks.search()?;
                Ok(self.characters.contains(run))
            }
        }
    }

    /// Checks whether this spelling holds the page's type, however often the page has each piece:
    /// it can draw type twice, as a fill and a stroke.
    fn matches(&self, page: &Self, checks: &mut Checks) -> Result<bool, &'static str> {
        for (piece, _) in page.pieces() {
            if !self.holds(piece, checks)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// A piece of the page's type ([`Spelling::pieces`]).
#[derive(Clone, Copy)]
enum Piece<'a> {
    /// A word, and whether it can match inside a word of a region's type.
    Word(&'a str, bool),
    /// A run of non-ASCII characters.
    Run(&'a str),
    /// All the characters of type without ASCII words.
    Characters(&'a str),
}

impl<'a> Piece<'a> {
    fn text(self) -> &'a str {
        match self {
            Piece::Word(text, _) | Piece::Run(text) | Piece::Characters(text) => text,
        }
    }
}

/// What is left of the limits on comparing page type with regions: [`MAX_PAIRS`] searches, and
/// [`MAX_PAIRS`] comparisons of places past the first text of each page object, whose comparisons
/// the limit on page objects and regions counts.
struct Checks {
    searches: usize,
    places: usize,
}

impl Checks {
    fn new() -> Self {
        Self { searches: MAX_PAIRS, places: MAX_PAIRS }
    }

    /// Spends one search.
    fn search(&mut self) -> Result<(), &'static str> {
        self.searches = self.searches.checked_sub(1).ok_or(SYMBOL_TYPE_PLACES)?;
        Ok(())
    }

    /// Spends `count` comparisons of places.
    fn compare(&mut self, count: usize) -> Result<(), &'static str> {
        self.places = self.places.checked_sub(count).ok_or(SYMBOL_TYPE_PLACES)?;
        Ok(())
    }
}

/// The art space of the text document (y up, as [`Story::place`] gives it with the center
/// `template` of the template box) → a symbol's space, which is the canvas's (y down, as the
/// symbol's art is written).
fn to_symbol(template: (f64, f64)) -> Affine {
    let c = crate::import::ate::CANVAS_CENTRE;
    Affine::new([1.0, 0.0, 0.0, -1.0, c - template.0, c + template.1])
}

/// Where the type of the symbols goes.
#[derive(Clone, Copy)]
pub(super) struct SymbolSpace<'a> {
    /// The text objects' own frames, in the symbols' space as the file writes them.
    pub(super) frames: &'a Frames,
    /// The center of the file's template box.
    pub(super) template: Option<(f64, f64)>,
    /// How many times its size in the file the symbols' art is ([`ai::Structure::symbol_scale`]).
    pub(super) scale: f64,
}

/// Do the type's dimensions, spacing and bounds fit the document's ranges? The lengths clamped when
/// the type is made are compared before that ([`Story::clamped_lengths_fit`](crate::import::ate::Story::clamped_lengths_fit)).
fn within_ranges(node: &Node) -> bool {
    let NodeKind::Text(t) = &node.kind else { return true };
    let runs = t.runs.iter().all(|run| {
        let mut kept = run.style.clone();
        kept.keep_dimensions_in_range();
        (kept.size, kept.leading, kept.baseline_shift) == (run.style.size, run.style.leading, run.style.baseline_shift)
    });
    let paras = std::iter::once(&t.para).chain(&t.paras).all(|para| {
        let mut kept = para.clone();
        kept.keep_spacing_in_range();
        kept == *para
    });
    let reach = |r: Rect| [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.abs() <= vectorcraft_doc::MAX_COORD);
    runs && paras && area_length_fits(t.area.first_baseline_min) && node.geometric_bounds().is_none_or(reach)
}

/// Does the art of any of `doc`'s symbols hold a text slot?
pub(super) fn symbols_hold_type(doc: &Document) -> bool {
    doc.symbols.iter().any(|s| holds_slot(&s.art, 0))
}

/// Does `n` or an object in it hold a text slot? Art deeper than any the reader keeps counts as
/// holding one, so that the import fills or leaves out what it holds.
pub(super) fn holds_slot(n: &Node, depth: usize) -> bool {
    if ai::slot_of(n.name.as_deref()).is_some() || depth > MAX_GROUP_DEPTH {
        return true;
    }
    !matches!(n.kind, NodeKind::Compound { .. }) && n.children().is_some_and(|c| c.iter().any(|c| holds_slot(c, depth + 1)))
}

/// The spelling of the type in `n` and in its groups.
fn node_spelling(n: &Node, out: &mut Spelling, depth: usize) {
    if let NodeKind::Text(t) = &n.kind {
        out.add(&t.plain_text());
    }
    if depth < MAX_GROUP_DEPTH {
        for c in n.children().into_iter().flatten() {
            node_spelling(c, out, depth + 1);
        }
    }
}

/// The objects in the art of `doc`'s symbols, by their ids.
pub(super) fn symbol_objects(doc: &Document) -> HashMap<NodeId, &Node> {
    fn add<'a>(n: &'a Node, depth: usize, out: &mut HashMap<NodeId, &'a Node>) {
        out.insert(n.id, n);
        if depth < MAX_GROUP_DEPTH {
            n.children().into_iter().flatten().for_each(|c| add(c, depth + 1, out));
        }
    }
    let mut out = HashMap::new();
    doc.symbols.iter().for_each(|s| add(&s.art, 0, &mut out));
    out
}

/// What each text slot in `art` (a symbol's) takes: the type the text document `texts` makes of
/// its story in the symbol's space, an empty frame for a blank story in an area frame or on a path,
/// and nothing for a blank story of point type. The type is made at the art's scale (`space`), as
/// the layers' type is at theirs, and `bind` sets it in the fonts the file's PDF part
/// carries for it. The slots come with what they take. Each slot's story size
/// ([`StoryReads::size`]) and frame's path elements count against `budget` before any story is
/// decoded and any frame path or type is made. An error when the text document doesn't make one of
/// the stories, when a story flows through more than one frame, when the slots would take more
/// than `budget`, or when the scale takes type out of the ranges a document has ([`within_ranges`]).
fn symbol_content(
    art: &Arc<Node>,
    read: &mut StoryReads<'_>,
    space: SymbolSpace<'_>,
    budget: &mut usize,
    bind: &mut dyn FnMut(&mut TextObject) -> bool,
) -> Result<(Vec<Content>, Vec<SlotInfo>), &'static str> {
    let SymbolSpace { frames, template, scale } = space;
    let template = template.ok_or(SYMBOL_TYPE_UNREAD)?;
    let mut infos: Vec<SlotInfo> = vec![];
    collect_slots(std::slice::from_ref(art), true, &mut infos);
    if infos.iter().any(|i| i.look.is_some() || i.story.is_none() || i.frame > 0) {
        return Err(SYMBOL_TYPE_UNREAD);
    }
    let mut length = 0usize;
    for info in &infos {
        let (_, size) = read.size(info).filter(|(frames, _)| *frames == 1).ok_or(SYMBOL_TYPE_UNREAD)?;
        let frame_len = frames.get(&info.id).and_then(Option::as_ref).map_or(0, |p| p.elements().len());
        length = length.saturating_add(size).saturating_add(frame_len);
    }
    *budget = budget.checked_sub(length).ok_or(SYMBOL_TYPE_TOO_LONG)?;
    let stories = read.stories(&infos);
    if stories.iter().any(Option::is_none) {
        return Err(SYMBOL_TYPE_UNREAD);
    }
    let own = Affine::scale(scale);
    let to = own * to_symbol(template);
    if scale != 1.0 && infos.iter().zip(stories.iter().flatten()).any(|(info, story)| !story.clamped_lengths_fit(info.frame, to)) {
        return Err(SYMBOL_TYPE_TOO_LARGE);
    }
    for info in &mut infos {
        info.art_path = frames.get(&info.id).and_then(Option::as_ref).map(|p| PathData::from_bezpath(&(own * p.clone())));
    }
    let made = make_slots(&infos, &stories, Some(template), to, &mut read.notes, bind);
    let mut content = Vec::with_capacity(infos.len());
    for ((info, story), made) in infos.iter().zip(&stories).zip(made) {
        let story = story.as_ref().ok_or(SYMBOL_TYPE_UNREAD)?;
        let made = made.or_else(|| story.is_blank().then(|| blank_frame(info, story, template, to, &mut read.notes)).flatten());
        match made {
            Some((node, _)) if scale != 1.0 && !within_ranges(&node) => return Err(SYMBOL_TYPE_TOO_LARGE),
            Some((node, region)) => content.push(Content::Made(node, region, true)),
            None if story.blank_point(info.frame) => content.push(Content::Empty),
            None => return Err(SYMBOL_TYPE_UNREAD),
        }
    }
    Ok((content, infos))
}

/// The regions of the type in `content` (a symbol's, [`symbol_content`], with its slots `infos`) in
/// the symbol's space: where each story lies, and where its type draws as it is laid out here
/// ([`drawn_box`]), which its scale, tracking or baseline shift can put outside of that.
fn type_regions(content: &[Content], infos: &[SlotInfo]) -> Vec<Region> {
    let region = |(content, info): (&Content, &SlotInfo)| {
        let Content::Made(node, Some(story), _) = content else { return None };
        let mut spelling = Spelling::default();
        node_spelling(node, &mut spelling, 0);
        let drawn = drawn_box(node).filter(|b| b.is_finite() && !b.is_zero_area());
        Some(Region { rect: drawn.map_or(*story, |b| story.union(b)), visible: info.shown, spelling: Arc::new(spelling) })
    };
    content.iter().zip(infos).filter_map(region).collect()
}

/// The symbols that `art` uses, in instances, inline graphics and effects, its opacity masks included.
fn references(art: &Node) -> HashSet<String> {
    let mut names: HashSet<String> = vectorcraft_doc::art_symbol_references(art, true).into_iter().map(str::to_owned).collect();
    vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| names.extend(vectorcraft_effects::graphic_symbols(n)));
    names
}

/// Symbols used by artwork outside the layers and the Symbols panel, and the definitions whose art
/// uses each symbol. The art of a variant is complete in itself, so it doesn't use its base symbol by
/// being one.
struct SymbolUsers {
    artwork: HashSet<String>,
    definitions: HashMap<String, Vec<String>>,
}

impl SymbolUsers {
    fn of(doc: &Document) -> Self {
        let brushes = vectorcraft_brush::library(doc);
        let artwork = doc
            .graph_designs
            .iter()
            .map(|g| &*g.art)
            .chain(doc.patterns.iter().flat_map(|p| p.art.iter().map(Arc::as_ref)))
            .chain(brushes.iter().flat_map(|b| b.art()))
            .flat_map(references)
            .chain(doc.graphic_styles.iter().flat_map(|g| vectorcraft_effects::appearance_graphic_symbols(&g.appearance)))
            .collect();
        let mut definitions: HashMap<String, Vec<String>> = HashMap::new();
        for (name, used) in doc.symbols.iter().map(|s| (&s.name, references(&s.art))) {
            for used in used {
                definitions.entry(used).or_default().push(name.clone());
            }
        }
        Self { artwork, definitions }
    }
}

/// What the unread kind of a symbol's instance is called, as the reader names it.
const SYMBOLS: &str = "symbols";

/// The layers without the instances of the symbols left out, and what those instances were.
type LayersLeft = (Vec<Arc<Node>>, LeftOut);

/// The instances on the layers whose symbols are left out.
#[derive(Default)]
pub(super) struct LeftOut {
    /// The symbols left out.
    symbols: HashSet<String>,
    /// Why the first of them is.
    reason: &'static str,
    /// The top-level objects that show one of their instances, for the page's art to replace.
    unread: Vec<NodeId>,
    /// Was an instance that does not show taken out?
    hidden: bool,
}

impl LeftOut {
    /// Adds the objects to those the reader left unread (`unread`, `hidden_unread`,
    /// [`ai::Structure`]). Returns an error when art set aside for envelopes, styled type, or blends
    /// uses a symbol being left out (`aside`, [`ai::WarpedType::symbols_aside`]).
    pub(super) fn mark(
        self,
        unread: &mut Vec<(NodeId, Vec<String>)>,
        hidden_unread: &mut BTreeSet<String>,
        aside: &HashSet<String>,
    ) -> Result<(), &'static str> {
        if !aside.is_disjoint(&self.symbols) {
            return Err(self.reason);
        }
        if self.hidden {
            hidden_unread.insert(SYMBOLS.into());
        }
        let at: HashMap<NodeId, usize> = unread.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
        for object in self.unread {
            match at.get(&object) {
                Some(i) => unread.get_mut(*i).into_iter().for_each(|(_, kinds)| add_symbols(kinds)),
                None => unread.push((object, vec![SYMBOLS.into()])),
            }
        }
        Ok(())
    }
}

impl ai::WarpedType {
    /// The symbols used by art waiting for type ([`Self::waiting_art`]), drawn art kept for live
    /// envelopes (`drawn`), and the key objects of blends waiting for type (`keys`). The flag
    /// `compared` indicates whether the layers have a page for comparison. At the data's scale
    /// (`scale` is 1), the set is empty because all symbols stay in the document.
    pub(crate) fn symbols_aside(&self, scale: f64, compared: bool, drawn: &[(NodeId, Node)], keys: Vec<&Node>) -> HashSet<String> {
        if scale == 1.0 {
            return HashSet::new();
        }
        drawn.iter().map(|(_, art)| art).chain(keys).chain(self.waiting_art(compared)).flat_map(references).collect()
    }
}

/// Names [`SYMBOLS`] among the unread `kinds` of an object, once.
fn add_symbols(kinds: &mut Vec<String>) {
    if !kinds.iter().any(|k| k == SYMBOLS) {
        kinds.push(SYMBOLS.into());
    }
}

/// Takes the instances of the symbols left out off the layers ([`SymbolText::leave_out`]).
struct Leaving {
    /// The box of each of the symbols' art in its space, without the type that isn't made.
    boxes: HashMap<String, Option<Rect>>,
    out: LeftOut,
}

/// Visibility, opacity, and shape use along the path to the current node.
#[derive(Clone, Copy)]
struct LeavingState {
    /// Whether all nodes on the path are visible.
    visible: bool,
    /// Whether any node on the path has zero opacity.
    transparent: bool,
    /// Whether the enclosing container knocks out overlapping art.
    knockout: bool,
    /// Whether a non-layer node on the path has text wrap.
    wraps: bool,
    /// Whether a zero-opacity node knocks out art or an enclosing appearance uses the shape.
    shape_used: bool,
}

impl Leaving {
    /// `n` without the instances in it, `None` when it is one and leaves the layers. `top` is the
    /// top-level object it is in. Hidden instances are removed. Visible instances with text wrap
    /// on themselves or an enclosing non-layer object require the whole page. At zero opacity,
    /// knockout or an enclosing appearance can still use the shape and require the whole page.
    /// Other zero-opacity instances are removed. Instances that show leave a box for the page's
    /// art to replace. Returns an error when an instance needs the whole page or has no usable box
    /// to leave, or when other artwork uses one of the symbols.
    fn node(&mut self, n: &Arc<Node>, top: Option<NodeId>, mut state: LeavingState) -> Result<Option<Arc<Node>>, &'static str> {
        let layer = n.is_layer();
        state.visible &= n.visible;
        let transparent = n.opacity <= 0.0;
        state.transparent |= transparent;
        state.wraps |= !layer && n.extras().wrap.is_some();
        state.shape_used |= transparent && state.knockout && !n.knockout_shape;
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind
            && let Some(art) = self.boxes.get(symbol).copied()
        {
            if state.visible && (state.wraps || (state.transparent && state.shape_used)) {
                return Err(self.out.reason);
            }
            if !state.visible || state.transparent {
                self.out.hidden = true;
                return Ok(None);
            }
            return self.instance(n, art.map(|b| xf.transform_rect_bbox(b)), top).map(Some);
        }
        let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else {
            return if references(n).is_disjoint(&self.out.symbols) { Ok(Some(Arc::clone(n))) } else { Err(self.out.reason) };
        };
        self.look(n)?;
        let top = if layer { None } else { top.or(Some(n.id)) };
        state.knockout = n.knocks_out(state.knockout);
        state.shape_used |= !n.appearance.items.is_empty() || !n.appearance.effects.is_empty();
        let mut kept = Vec::with_capacity(children.len());
        for child in children {
            kept.extend(self.node(child, top, state)?);
        }
        if kept.len() == children.len() && kept.iter().zip(children).all(|(a, b)| Arc::ptr_eq(a, b)) {
            return Ok(Some(Arc::clone(n)));
        }
        let mut changed = Node::clone(n);
        if let Some(children) = changed.children_mut() {
            *children = kept;
        }
        Ok(Some(Arc::new(changed)))
    }

    /// Leaves the box of a showing instance and marks its top-level object for replacement.
    /// The box must have finite, positive area so the page's art can match the object.
    fn instance(&mut self, n: &Node, drawn: Option<Rect>, top: Option<NodeId>) -> Result<Arc<Node>, &'static str> {
        self.look(n)?;
        let b = drawn.filter(|b| b.area().is_finite() && b.area() > 0.0).ok_or(self.out.reason)?;
        // The instances in one object come one after another.
        let object = top.unwrap_or(n.id);
        if self.out.unread.last() != Some(&object) {
            self.out.unread.push(object);
        }
        let mut stand_in = Node::clone(n);
        let path = craft_geom::shapes::rectangle(b);
        stand_in.kind = NodeKind::Path { path, rule: craft_geom::FillRule::NonZero, live: None, clipping: false, guide: false };
        Ok(Arc::new(stand_in))
    }

    /// An error when the effects or the opacity mask of `n` itself use one of the symbols.
    fn look(&self, n: &Node) -> Result<(), &'static str> {
        let symbols = &self.out.symbols;
        let used = vectorcraft_effects::graphic_symbols(n).iter().any(|s| symbols.contains(s))
            || n.extras().mask.as_ref().is_some_and(|m| !references(&m.art).is_disjoint(symbols));
        if used { Err(self.out.reason) } else { Ok(()) }
    }
}

/// Tracks the text budget spent reading symbols, including definitions left out on a scaled canvas.
struct SymbolText {
    remaining: usize,
    omitted: HashSet<String>,
    /// Why the first symbol left out is.
    reason: &'static str,
    users: Option<SymbolUsers>,
}

impl SymbolText {
    fn new() -> Self {
        Self { remaining: MAX_TEXT, omitted: HashSet::new(), reason: "", users: None }
    }

    /// `doc`'s layers without the instances of the symbols left out, and what those instances were.
    /// `None` when no symbol is left out. An error when the layers use one of the symbols where only
    /// the whole page can stand in for it ([`Leaving::node`]).
    fn leave_out(&self, doc: &Document) -> Result<Option<LayersLeft>, &'static str> {
        if self.omitted.is_empty() {
            return Ok(None);
        }
        let measured = doc.symbol_boxes();
        let left = doc.symbols.iter().filter(|s| self.omitted.contains(&s.name));
        let boxes = left.map(|s| (s.name.clone(), s.art.visual_bounds_with(&measured))).collect();
        let out = LeftOut { symbols: self.omitted.clone(), reason: self.reason, ..Default::default() };
        let mut leaving = Leaving { boxes, out };
        let mut layers = Vec::with_capacity(doc.layers.len());
        let state = LeavingState { visible: true, transparent: false, knockout: doc.page_knockout, wraps: false, shape_used: false };
        for layer in &doc.layers {
            layers.extend(leaving.node(layer, None, state)?);
        }
        Ok(Some((layers, leaving.out)))
    }

    /// Records the budget `remaining` after reading symbol `name` and returns its content.
    /// Returns `None` when the symbol and the definitions that use it are left out. Their charges
    /// stay spent. Returns an error when artwork outside the layers uses one of them or the scale is 1.
    fn keep<T>(
        &mut self,
        doc: &Document,
        space: SymbolSpace<'_>,
        name: &str,
        remaining: usize,
        result: Result<T, &'static str>,
    ) -> Result<Option<T>, &'static str> {
        if let Err(reason) = result
            && space.scale == 1.0
        {
            return Err(reason);
        }
        self.remaining = remaining;
        match result {
            Ok(content) => Ok(Some(content)),
            Err(reason) => {
                if self.omitted.is_empty() {
                    self.reason = reason;
                }
                let users = self.users.get_or_insert_with(|| SymbolUsers::of(doc));
                let mut pending = vec![name];
                while let Some(name) = pending.pop() {
                    if users.artwork.contains(name) {
                        return Err(reason);
                    }
                    if self.omitted.insert(name.to_owned()) {
                        pending.extend(users.definitions.get(name).into_iter().flatten().map(String::as_str));
                    }
                }
                Ok(None)
            }
        }
    }
}

/// Gives the total story sizes and frame path elements charged when reading symbols, including
/// those left out, as [`fill_symbol_type`] counts them. Gives `None` if an error prevents reading
/// the file from its layers, or if the layers show an instance of a symbol left out, which only the
/// page draws.
pub(super) fn symbol_type_made(doc: &Document, read: &mut StoryReads<'_>, space: SymbolSpace<'_>) -> Option<usize> {
    let mut text = SymbolText::new();
    for symbol in doc.symbols.iter().filter(|s| holds_slot(&s.art, 0)) {
        if text.omitted.contains(&symbol.name) {
            continue;
        }
        let mut remaining = text.remaining;
        let result = symbol_content(&symbol.art, read, space, &mut remaining, &mut |_| false);
        let _ = text.keep(doc, space, &symbol.name, remaining, result).ok()?;
    }
    let shown = text.leave_out(doc).ok()?.is_some_and(|(_, left)| !left.unread.is_empty());
    (!shown).then_some(MAX_TEXT - text.remaining)
}

/// Fills the text slots in the art of `doc`'s symbols with the type that the text document makes of
/// their stories, taken from `read` and placed by `space` (see [`symbol_content`]), set in the fonts
/// `fonts` has for it. Gives the regions of the type in each symbol's space, by the symbol's name
/// (none unless `place`: they are for comparing with the page's type), the total story sizes and
/// frame path elements charged when reading symbols, including those left out, the text objects
/// made, what each slot became, and the instances left out. On a scaled canvas, a symbol whose type
/// can't be made and the definitions that use it are left out with their instances on the layers
/// ([`SymbolText`]). Returns an error when recovering the omitted instances requires the
/// whole page.
fn fill_symbol_type(
    doc: &mut Document,
    read: &mut StoryReads<'_>,
    space: SymbolSpace<'_>,
    names: &HashMap<NodeId, String>,
    place: bool,
    fonts: &mut SlotFonts<'_>,
    notes: &mut Vec<String>,
) -> Result<(Regions, usize, MadeText, FilledSlots, LeftOut), String> {
    let (mut regions, mut made, mut filled) = (HashMap::new(), vec![], HashMap::new());
    let mut text = SymbolText::new();
    for i in 0..doc.symbols.len() {
        let Some(symbol) = doc.symbols.get(i).filter(|s| !text.omitted.contains(&s.name) && holds_slot(&s.art, 0)) else { continue };
        let art = symbol.art.clone();
        let mut remaining = text.remaining;
        let result = symbol_content(&art, read, space, &mut remaining, &mut |t| fonts.bind(t, &mut doc.images));
        let Some((mut content, infos)) = text.keep(doc, space, &symbol.name, remaining, result)? else { continue };
        let boxes = if place { type_regions(&content, &infos) } else { vec![] };
        // The art takes the layers' place while its text objects' frames are painted. A symbol
        // whose type clips its group is left out when it is read.
        let layers = std::mem::replace(&mut doc.layers, vec![art]);
        let framed = place_frame_paint(doc, 0, &infos, &mut content, &BTreeSet::new(), notes);
        let mut nodes = std::mem::replace(&mut doc.layers, layers);
        let mut empty = 0;
        fill_slots(doc, &mut nodes, &mut content.into_iter(), names, &mut empty, &mut made, &mut vec![], &mut filled)?;
        frames_join_slots(framed, &mut filled);
        // The symbol's art was its one text object, of a blank story of point type: nothing is left of it.
        let art = match nodes.pop() {
            Some(one) if nodes.is_empty() => one,
            last => Arc::new(Node::group(doc.alloc_id(), nodes.into_iter().chain(last).collect())),
        };
        if let Some(s) = doc.symbols.get_mut(i) {
            regions.insert(s.name.clone(), boxes);
            s.art = art;
        }
    }
    let mut left_out = LeftOut::default();
    if let Some((layers, left)) = text.leave_out(doc)? {
        (doc.layers, left_out) = (layers, left);
        remove_unread_symbols(doc, &text.omitted, notes);
        regions.retain(|name, _| !text.omitted.contains(name));
        let kept = symbol_objects(doc);
        made.retain(|(_, _, id)| kept.contains_key(id));
        filled.retain(|_, f| f.objects.is_empty() || f.objects.iter().any(|id| kept.contains_key(id)));
    }
    Ok((regions, MAX_TEXT - text.remaining, made, filled, left_out))
}

/// Removes the unread definitions and their symbol properties. The variants of a removed symbol
/// become ordinary symbols, their art as it is.
fn remove_unread_symbols(doc: &mut Document, omitted: &HashSet<String>, notes: &mut Vec<String>) {
    let variants = doc.variant_bases();
    doc.symbols.retain(|s| !omitted.contains(&s.name));
    for (name, base) in variants {
        if omitted.contains(&base) {
            doc.set_symbol_variant(&name, None);
        }
    }
    for name in omitted {
        doc.set_symbol_registration(name, vectorcraft_doc::SymbolRegistration::CENTER);
        doc.clear_symbol_export_type(name);
        doc.set_symbol_nine_slice(name, None);
        doc.set_symbol_variant(name, None);
    }
    notes.push(SYMBOLS_LEFT_OUT.into());
}

/// The page's text objects, each with the strokes around it.
type TextObjects = Vec<Vec<Arc<Node>>>;

/// The optional lists of shown and hidden page text objects, in that order.
type PageType<'a> = [Option<&'a mut TextObjects>; 2];

/// The instance regions still needed for the shown or hidden page type.
#[derive(Default)]
pub(super) struct InstanceType {
    boxes: Vec<Region>,
    filtered: [bool; 2],
}

impl InstanceType {
    /// The regions to compare with shown page type that hasn't been filtered.
    pub(super) fn shown(&self) -> &[Region] {
        if self.filtered[0] { &[] } else { &self.boxes }
    }

    /// Checks whether unmade hidden slots could take a symbol instance's hidden page type.
    pub(super) fn check_hidden(&self, infos: &[SlotInfo], made: &[Option<Made>], hidden: &[Vec<Arc<Node>>]) -> Result<(), &'static str> {
        if self.filtered[1] || self.boxes.is_empty() || hidden.is_empty() {
            return Ok(());
        }
        let unmade = infos.iter().zip(made).any(|(i, m)| !i.shown && !i.key && i.look.is_none() && m.is_none());
        if unmade && page_shares_instance_type(hidden, &self.boxes, false)? {
            return Err(SYMBOL_TYPE_SHARED_PAGE);
        }
        Ok(())
    }
}

/// What [`take_symbol_type`] filled and took.
#[derive(Default)]
pub(super) struct SymbolType {
    /// The total story sizes and frame path elements the symbols' slots take.
    pub(super) size: usize,
    /// The regions for the page lists that weren't filtered.
    pub(super) instances: InstanceType,
    /// The objects removed from the shown page list.
    pub(super) removed: TextObjects,
    /// The text objects made in the symbols' art.
    pub(super) made: MadeText,
    /// What each text slot of the symbols' art became.
    pub(super) filled: FilledSlots,
    /// The instances on the layers whose symbols are left out.
    pub(super) left_out: LeftOut,
}

/// Fills the type of `doc`'s symbols ([`fill_symbol_type`]).
/// Takes the page type their instances draw from the shown and hidden lists selected for filtering.
/// With no page text, skips placing and matching the regions. If the walk, comparisons, or substring
/// searches exceed their limits, returns an error before taking any page type.
pub(super) fn take_symbol_type(
    doc: &mut Document,
    read: &mut StoryReads<'_>,
    space: SymbolSpace<'_>,
    names: &HashMap<NodeId, String>,
    [(shown, filter_shown), (hidden, filter_hidden)]: [(&mut TextObjects, bool); 2],
    fonts: &mut SlotFonts<'_>,
    notes: &mut Vec<String>,
) -> Result<SymbolType, String> {
    if !symbols_hold_type(doc) {
        return Ok(SymbolType::default());
    }
    let place = !shown.is_empty() || !hidden.is_empty();
    let (regions, size, made, filled, left_out) = fill_symbol_type(doc, read, space, names, place, fonts, notes)?;
    let (instances, removed) = take_page_type(doc, &regions, [shown, hidden], [filter_shown, filter_hidden])?;
    Ok(SymbolType { size, instances, removed, made, filled, left_out })
}

/// Places symbol type and filters the selected page lists when there is page type to compare.
fn take_page_type(
    doc: &Document,
    regions: &Regions,
    [shown, hidden]: [&mut TextObjects; 2],
    filter: [bool; 2],
) -> Result<(InstanceType, TextObjects), &'static str> {
    if shown.is_empty() && hidden.is_empty() {
        return Ok((InstanceType::default(), vec![]));
    }
    let (boxes, cut_short) = instance_type_boxes(doc, regions);
    if cut_short {
        return Err(SYMBOL_TYPE_PLACES);
    }
    let removed = take_instance_type(&boxes, [filter[0].then_some(shown), filter[1].then_some(hidden)])?;
    let boxes = if filter == [true, true] { vec![] } else { boxes };
    Ok((InstanceType { boxes, filtered: filter }, removed))
}

/// Removes shown page text drawn by symbol instances, within the same comparison and substring
/// search limits as [`take_symbol_type`].
pub(super) fn without_instance_type(mut objects: TextObjects, boxes: &[Region]) -> Result<TextObjects, &'static str> {
    take_instance_type(boxes, [Some(&mut objects), None])?;
    Ok(objects)
}

/// Checks whether any shown page text matches a visible symbol instance's type, within the
/// same comparison and substring search limits as [`take_symbol_type`].
pub(super) fn shows_instance_type(objects: &[Vec<Arc<Node>>], boxes: &[Region]) -> Result<bool, &'static str> {
    page_shares_instance_type(objects, boxes, true)
}

/// Checks whether a page list, of `shown` or hidden type, contains type drawn by instances that show
/// or don't, allowing at most `MAX_PAIRS` object and region pairs and [`Checks`] more.
fn page_shares_instance_type(objects: &[Vec<Arc<Node>>], boxes: &[Region], shown: bool) -> Result<bool, &'static str> {
    if objects.len().saturating_mul(boxes.len()) > MAX_PAIRS {
        return Err(SYMBOL_TYPE_PLACES);
    }
    if !boxes.is_empty() {
        let mut checks = Checks::new();
        for object in objects {
            if instance_type_in(object, boxes, shown, &mut checks)?.contains(&true) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Takes what `taken` marks of each of `objects` out of them, as the objects it was in. The rest of
/// an object stays.
fn take_marked(objects: &mut TextObjects, taken: Vec<Vec<bool>>) -> TextObjects {
    let mut removed = vec![];
    for (object, marks) in std::mem::take(objects).into_iter().zip(taken) {
        let mut marks = marks.into_iter();
        let (gone, kept): (Vec<_>, Vec<_>) = object.into_iter().partition(|_| marks.next() == Some(true));
        if gone.is_empty() || !kept.is_empty() {
            objects.push(kept);
        }
        if !gone.is_empty() {
            removed.push(gone);
        }
    }
    removed
}

/// Removes page text matching symbol instances at `boxes` from each supplied list and returns what
/// was removed from the shown list. Returns an error before filtering either list if the object and
/// region pairs exceed `MAX_PAIRS`, or the comparisons across both lists exceed [`Checks`].
fn take_instance_type(boxes: &[Region], page: PageType<'_>) -> Result<TextObjects, &'static str> {
    if boxes.is_empty() {
        return Ok(vec![]);
    }
    let count: usize = page.iter().flatten().map(|objects| objects.len()).sum();
    if count.saturating_mul(boxes.len()) > MAX_PAIRS {
        return Err(SYMBOL_TYPE_PLACES);
    }
    let [shown, hidden] = page;
    let mut checks = Checks::new();
    let mut matches = |list: &Option<&mut TextObjects>, shown| {
        list.iter().flat_map(|objects| objects.iter()).map(|o| instance_type_in(o, boxes, shown, &mut checks)).collect::<Result<Vec<_>, _>>()
    };
    let (shown_matches, hidden_matches) = (matches(&shown, true)?, matches(&hidden, false)?);
    if let Some(objects) = hidden {
        take_marked(objects, hidden_matches);
    }
    Ok(shown.map_or_else(Vec::new, |objects| take_marked(objects, shown_matches)))
}

/// Where the type of `doc`'s symbols draws on the document: `regions` (each symbol's type's
/// regions in its space, by its name) placed by every instance on the layers, and by instances
/// inside the art of the symbols they show. Art whose instances reach no such type isn't walked
/// ([`art_to_walk`]). It visits at most [`MAX_VISITS`] objects and finds at most [`MAX_PLACES`]
/// places. Also reports whether a visit, placement, group depth, or instance
/// nesting limit cut the walk short. Without regions the walk is skipped.
fn instance_type_boxes(doc: &Document, regions: &Regions) -> (Vec<Region>, bool) {
    if regions.values().all(Vec::is_empty) {
        return (vec![], false);
    }
    let mut walk = Placing { symbols: art_to_walk(doc, regions), regions, visits: 0, out: vec![], cut_short: false };
    for l in &doc.layers {
        walk.place(l, Affine::IDENTITY, true, 0, 0);
        if walk.cut_short {
            break;
        }
    }
    (walk.out, walk.cut_short)
}

/// The art of `doc`'s symbols that shows an instance of a symbol with type in `regions`, directly or
/// through other symbols, by the symbols' names. Each symbol's art is searched once. Art grouped
/// deeper than the walk goes counts as such.
fn art_to_walk<'a>(doc: &'a Document, regions: &'a Regions) -> HashMap<&'a str, &'a Arc<Node>> {
    let mut open: Vec<&str> = regions.iter().filter(|(_, r)| !r.is_empty()).map(|(name, _)| name.as_str()).collect();
    let mut walked: HashSet<&str> = HashSet::new();
    let mut shown_in: HashMap<&str, HashSet<&str>> = HashMap::new();
    for s in &doc.symbols {
        let name = s.name.as_str();
        let mut instances = HashSet::new();
        if !instances_in(&s.art, 0, &mut instances) {
            walked.insert(name);
            open.push(name);
        }
        for shown in instances {
            shown_in.entry(shown).or_default().insert(name);
        }
    }
    while let Some(name) = open.pop() {
        open.extend(shown_in.get(name).into_iter().flatten().copied().filter(|by| walked.insert(by)));
    }
    doc.symbols.iter().map(|s| (s.name.as_str(), &s.art)).filter(|(name, _)| walked.contains(name)).collect()
}

/// Adds the names of the symbols whose instances are in `n`, at `depth` groups, to `out`. Whether
/// `n` is grouped no deeper than [`MAX_GROUP_DEPTH`].
fn instances_in<'a>(n: &'a Node, depth: usize, out: &mut HashSet<&'a str>) -> bool {
    if depth > MAX_GROUP_DEPTH {
        return false;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        out.insert(symbol.as_str());
        return true;
    }
    n.children().into_iter().flatten().all(|c| instances_in(c, depth + 1, out))
}

/// The walk of [`instance_type_boxes`].
struct Placing<'a> {
    /// [`art_to_walk`].
    symbols: HashMap<&'a str, &'a Arc<Node>>,
    regions: &'a Regions,
    visits: usize,
    out: Vec<Region>,
    cut_short: bool,
}

impl Placing<'_> {
    /// Places the type of the instances in `n`, which `xf` takes to the document. `visible` says
    /// whether its ancestors show. `depth` counts its groups and instances, and `nesting` counts its
    /// instances. Records when a visit, placement, depth, or nesting limit cuts the walk short.
    fn place(&mut self, n: &Node, xf: Affine, visible: bool, depth: usize, nesting: usize) {
        if depth > MAX_GROUP_DEPTH || self.visits >= MAX_VISITS {
            self.cut_short = true;
            return;
        }
        self.visits += 1;
        let visible = visible && n.visible;
        if let NodeKind::SymbolInstance { symbol, xf: own } = &n.kind {
            let at = xf * *own;
            for region in self.regions.get(symbol).into_iter().flatten() {
                if self.out.len() >= MAX_PLACES {
                    self.cut_short = true;
                    return;
                }
                self.out.push(Region {
                    rect: at.transform_rect_bbox(region.rect),
                    visible: visible && region.visible,
                    spelling: Arc::clone(&region.spelling),
                });
            }
            if let Some(art) = self.symbols.get(symbol.as_str()).copied() {
                if nesting >= MAX_NESTING {
                    self.cut_short = true;
                } else {
                    self.place(art, at, visible, depth + 1, nesting + 1);
                }
            }
            return;
        }
        for c in n.children().into_iter().flatten() {
            self.place(c, xf, visible, depth + 1, nesting);
            if self.cut_short {
                break;
            }
        }
    }
}

/// Which parts of `object` (the page's text object, with the strokes round it) are the type of
/// symbols' instances. Page type that is `shown` matches only regions that show, and hidden page type
/// only those that don't.
///
/// All of the object is when one region has it ([`has_type`]), its texts read apart or as one, as
/// the page can split a word. Otherwise each of its texts is compared on its own, as the page groups
/// type next to other type on a line: it is when one region has it, or several regions have it
/// together ([`have_type_together`]), or one region has it with those next to it
/// ([`take_split_type`]). A stroke goes with the text it overlaps the most, and stays with text that
/// isn't an instance's where that is as near. A fill and its outlined line go together
/// ([`box_with_line`]).
///
/// Returns an error when `checks` runs out.
fn instance_type_in(object: &[Arc<Node>], boxes: &[Region], shown: bool, checks: &mut Checks) -> Result<Vec<bool>, &'static str> {
    let mut taken = vec![false; object.len()];
    let Some(r) = extent(object) else { return Ok(taken) };
    let near: Vec<&Region> = boxes.iter().filter(|b| b.visible == shown && b.rect.intersect(r).area() > 0.0).collect();
    if near.is_empty() {
        return Ok(taken);
    }
    let texts: Vec<(usize, Rect, String)> = object
        .iter()
        .enumerate()
        .filter_map(|(i, n)| if let NodeKind::Text(t) = &n.kind { Some((i, n.visual_bounds()?, t.plain_text())) } else { None })
        .filter(|(.., text)| !text.trim().is_empty())
        .collect();
    let mut apart = Spelling::default();
    texts.iter().for_each(|(.., text)| apart.add(text));
    if apart.characters.is_empty() {
        return Ok(taken);
    }
    let several = texts.len() > 1;
    let joined = || Spelling::of(&texts.iter().map(|(.., text)| text.as_str()).collect::<String>());
    if has_type(&near, r, &apart, checks)? || (several && has_type(&near, r, &joined(), checks)?) {
        return Ok(vec![true; object.len()]);
    }
    for (k, (i, at, text)) in texts.iter().enumerate() {
        if k > 0 {
            checks.compare(near.len())?;
        }
        let page = Spelling::of(text);
        if let Some(mark) = taken.get_mut(*i) {
            *mark = (several && has_type(&near, *at, &page, checks)?) || have_type_together(&near, *at, &page, checks)?;
        }
    }
    take_split_type(&texts, &near, &mut taken, checks)?;
    let of_text = |i: usize| texts.iter().any(|(t, ..)| *t == i);
    let marked: Vec<(Rect, bool)> = texts.iter().map(|(i, at, _)| (*at, taken.get(*i) == Some(&true))).collect();
    if marked.iter().any(|(_, theirs)| *theirs) {
        for i in 0..object.len() {
            checks.compare(texts.len())?;
            if of_text(i) {
                continue;
            }
            let reach = box_with_line(object, i, |n| n.visual_bounds()).unwrap_or_default().inflate(OUTLINE_REACH, OUTLINE_REACH);
            let nearest =
                marked.iter().map(|(at, theirs)| (reach.intersect(*at).area(), !theirs)).max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            if let Some(mark) = taken.get_mut(i) {
                *mark = nearest.is_some_and(|(_, kept)| !kept);
            }
        }
    }
    Ok(taken)
}

/// Marks in `taken` the runs of an object's `texts` (their place in the object, box and text) that no
/// region has apart but one of `near` has as one, as the page can split a word beside other type on
/// its line. A run has at most [`MAX_SPLIT`] texts, and the longest from each text goes.
fn take_split_type(texts: &[(usize, Rect, String)], near: &[&Region], taken: &mut [bool], checks: &mut Checks) -> Result<(), &'static str> {
    let mut start = 0;
    while start < texts.len() {
        let mut end = start + 1;
        let mut joined = String::new();
        let mut around: Option<Rect> = None;
        for (k, (i, at, text)) in texts.iter().enumerate().skip(start).take(MAX_SPLIT) {
            if taken.get(*i) == Some(&true) {
                break;
            }
            joined.push_str(text);
            let r = around.map_or(*at, |a| a.union(*at));
            around = Some(r);
            if k > start {
                checks.compare(near.len())?;
                if has_type(near, r, &Spelling::of(&joined), checks)? {
                    end = k + 1;
                }
            }
        }
        if end > start + 1 {
            for (i, ..) in texts.iter().take(end).skip(start) {
                if let Some(mark) = taken.get_mut(*i) {
                    *mark = true;
                }
            }
        }
        start = end;
    }
    Ok(())
}

/// Does one of the regions `near` have the `page`'s type at `r`? At least half of `r` lies in the
/// region, which contains all the type's words and runs of non-ASCII characters. When page type has
/// a private-use character, each word piece can match inside a word of the region's type. For type
/// without ASCII words, the region's type must hold its non-whitespace characters as one run. Each
/// shared spelling is compared at most once.
fn has_type(near: &[&Region], r: Rect, page: &Spelling, checks: &mut Checks) -> Result<bool, &'static str> {
    let mut checked = HashSet::new();
    for b in near {
        if b.rect.intersect(r).area() >= 0.5 * r.area().max(1e-9) && checked.insert(Arc::as_ptr(&b.spelling)) && b.spelling.matches(page, checks)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The first place of `text` in `within`, from its byte `from` on, that overlaps none of `spent`.
fn free_place(text: &str, within: &str, spent: &[Range<usize>], mut from: usize, checks: &mut Checks) -> Result<Option<Range<usize>>, &'static str> {
    loop {
        checks.search()?;
        let Some(at) = within.get(from..).and_then(|rest| rest.find(text)) else { return Ok(None) };
        let place = from + at..from + at + text.len();
        checks.compare(spent.len())?;
        match spent.iter().filter(|s| s.start < place.end && place.start < s.end).map(|s| s.end).max() {
            Some(end) => from = end,
            None => return Ok(Some(place)),
        }
    }
}

/// Adds to `spent` the places of `text` in `within` that overlap none of it nor each other, `most` at
/// most. How many there are.
fn take_places(text: &str, within: &str, spent: &mut Vec<Range<usize>>, most: usize, checks: &mut Checks) -> Result<usize, &'static str> {
    let mut places: Vec<Range<usize>> = vec![];
    while places.len() < most
        && let Some(place) = free_place(text, within, spent, places.last().map_or(0, |p| p.end), checks)?
    {
        places.push(place);
    }
    let taken = places.len();
    spent.extend(places);
    Ok(taken)
}

/// A region that lies where a text of the page does, and what of its type the text takes.
struct Holder<'a> {
    region: &'a Region,
    /// The part of the region inside the text's box.
    inside: Rect,
    /// The area of `inside`, less what each region that gives type covers of it.
    adds: f64,
    gives: bool,
    /// Has it given all its type as one?
    gave_all: bool,
    /// The words it has given whole, each with how often.
    words: HashMap<&'a str, usize>,
    /// What it has given of each copy of its words, for page type that can match inside a word.
    in_words: HashMap<(&'a str, usize), Vec<Range<usize>>>,
    /// What it has given of its characters, as runs.
    in_characters: Vec<Range<usize>>,
}

impl<'a> Holder<'a> {
    fn new(region: &'a Region, r: Rect) -> Self {
        let inside = region.rect.intersect(r);
        let (words, in_words) = (HashMap::new(), HashMap::new());
        Self { region, inside, adds: inside.area(), gives: false, gave_all: false, words, in_words, in_characters: vec![] }
    }

    /// Takes `piece` from what the region still has, `most` times at most. How often it was there.
    fn take(&mut self, piece: Piece<'_>, most: usize, checks: &mut Checks) -> Result<usize, &'static str> {
        let region: &'a Region = self.region;
        let spelling: &'a Spelling = &region.spelling;
        if self.gave_all {
            return Ok(0);
        }
        match piece {
            Piece::Word(word, false) => {
                let Some((own, times)) = spelling.words.get_key_value(word) else { return Ok(0) };
                let given = self.words.entry(own).or_default();
                let taken = times.saturating_sub(*given).min(most);
                *given += taken;
                Ok(taken)
            }
            Piece::Word(word, true) => {
                let mut taken = 0;
                for (own, times) in &spelling.words {
                    checks.search()?;
                    if !own.contains(word) {
                        continue;
                    }
                    for copy in 0..*times {
                        if taken >= most {
                            return Ok(taken);
                        }
                        taken += take_places(word, own, self.in_words.entry((own, copy)).or_default(), most - taken, checks)?;
                    }
                }
                Ok(taken)
            }
            Piece::Run(run) | Piece::Characters(run) => take_places(run, &spelling.characters, &mut self.in_characters, most, checks),
        }
    }

    /// The first copy of its word `own`, which it has `times` times, that it has given nothing of.
    fn whole_copy(&self, own: &'a str, times: usize, checks: &mut Checks) -> Result<Option<usize>, &'static str> {
        for copy in 0..times {
            checks.search()?;
            if self.in_words.get(&(own, copy)).is_none_or(Vec::is_empty) {
                return Ok(Some(copy));
            }
        }
        Ok(None)
    }

    /// What the region can still add where the page draws the type of regions next to each other as
    /// one `piece`, without a space between them: one of its words or runs, or all of its type.
    fn parts(&self, piece: Piece<'_>, checks: &mut Checks) -> Result<BTreeSet<&'a str>, &'static str> {
        let region: &'a Region = self.region;
        let spelling: &'a Spelling = &region.spelling;
        let mut parts = BTreeSet::new();
        if self.gave_all {
            return Ok(parts);
        }
        let own = if matches!(piece, Piece::Word(..)) { &spelling.words } else { &spelling.non_ascii_runs };
        for (part, times) in own {
            checks.search()?;
            let left = match piece {
                Piece::Word(_, false) => self.words.get(part.as_str()).is_none_or(|given| given < times),
                Piece::Word(_, true) => self.whole_copy(part, *times, checks)?.is_some(),
                Piece::Run(_) | Piece::Characters(_) => free_place(part, &spelling.characters, &self.in_characters, 0, checks)?.is_some(),
            };
            if left {
                parts.insert(part.as_str());
            }
        }
        if !self.gives && !spelling.characters.is_empty() {
            parts.insert(&spelling.characters);
        }
        Ok(parts)
    }

    /// Gives `part` of a `piece`, one of its [`Holder::parts`].
    fn give_part(&mut self, piece: Piece<'_>, part: &'a str, checks: &mut Checks) -> Result<(), &'static str> {
        let region: &'a Region = self.region;
        let spelling: &'a Spelling = &region.spelling;
        match (piece, spelling.words.get(part)) {
            (Piece::Word(_, false), Some(_)) => *self.words.entry(part).or_default() += 1,
            (Piece::Word(_, true), Some(times)) => {
                if let Some(copy) = self.whole_copy(part, *times, checks)? {
                    self.in_words.entry((part, copy)).or_default().push(0..part.len());
                }
            }
            (Piece::Run(_) | Piece::Characters(_), _) if spelling.non_ascii_runs.contains_key(part) => {
                take_places(part, &spelling.characters, &mut self.in_characters, 1, checks)?;
            }
            _ => self.gave_all = true,
        }
        Ok(())
    }
}

/// Records that the holder at `k` gives type, which leaves the others that lie where it does less to
/// add ([`Holder::adds`]).
fn mark_giving(holders: &mut [Holder<'_>], k: usize, checks: &mut Checks) -> Result<(), &'static str> {
    let Some(h) = holders.get_mut(k).filter(|h| !h.gives) else { return Ok(()) };
    h.gives = true;
    let inside = h.inside;
    checks.compare(holders.len())?;
    for h in holders {
        h.adds = (h.adds - h.inside.intersect(inside).area()).max(0.0);
    }
    Ok(())
}

/// Do several of the regions `near` have the `page`'s type at `r` together? The page can draw the
/// type of text objects next to each other on a line as one text, with a space between them or none.
/// The regions give each piece of the type ([`Spelling::pieces`]) as often as it is in the text, each
/// from what it still has: the one that adds the most to what those before it cover of `r` first,
/// then words or runs of several end to end ([`made_of_parts`]). The regions that give cover at least
/// half of `r` in all.
fn have_type_together<'a>(near: &[&'a Region], r: Rect, page: &Spelling, checks: &mut Checks) -> Result<bool, &'static str> {
    let mut holders: Vec<Holder<'a>> = near.iter().map(|region| Holder::new(region, r)).filter(|h| h.adds > 0.0).collect();
    if holders.len() < 2 {
        return Ok(false);
    }
    // In order along the line. A region can reach as far to either side of where its type starts.
    let place = |h: &Holder<'_>| if r.width() >= r.height() { h.region.rect.center().x } else { h.region.rect.center().y };
    holders.sort_by(|a, b| place(a).total_cmp(&place(b)));
    let mut pieces: Vec<(Piece<'_>, usize, Vec<usize>)> = vec![];
    for (piece, times) in page.pieces() {
        let mut held: HashMap<*const Spelling, bool> = HashMap::new();
        let mut having = vec![];
        for (k, h) in holders.iter().enumerate() {
            checks.search()?;
            let spelling = &h.region.spelling;
            let has = match held.get(&Arc::as_ptr(spelling)) {
                Some(has) => *has,
                None => spelling.holds(piece, checks)?,
            };
            held.insert(Arc::as_ptr(spelling), has);
            if has {
                having.push(k);
            }
        }
        pieces.push((piece, times, having));
    }
    // Whole words that the fewest regions have come first, as they leave the least choice. Then the
    // longest of the others: what is found inside a longer piece isn't there again.
    pieces.sort_by_key(|(piece, _, having)| match piece {
        Piece::Word(_, false) => (false, having.len(), Reverse(0)),
        _ => (true, 0, Reverse(piece.text().len())),
    });
    let mut in_parts = vec![];
    for (piece, times, mut having) in pieces {
        let mut needed = times;
        while needed > 0 {
            checks.compare(having.len())?;
            let adds = |k: &usize| holders.get(*k).map_or(0.0, |h| h.adds);
            let Some((most, _)) = having.iter().enumerate().max_by(|(_, a), (_, b)| adds(a).total_cmp(&adds(b))) else { break };
            let k = having.swap_remove(most);
            let Some(h) = holders.get_mut(k) else { continue };
            let taken = h.take(piece, needed, checks)?;
            if taken > 0 {
                needed = needed.saturating_sub(taken);
                mark_giving(&mut holders, k, checks)?;
            }
        }
        if needed > 0 {
            in_parts.push((piece, needed));
        }
    }
    for (piece, times) in in_parts {
        for _ in 0..times {
            if !made_of_parts(piece, &mut holders, checks)? {
                return Ok(false);
            }
        }
    }
    let inside = holders.into_iter().filter(|h| h.gives).map(|h| h.inside).collect();
    Ok(covered_area(inside, checks)? >= 0.5 * r.area().max(1e-9))
}

/// Is `piece` made up of parts of `holders` ([`Holder::parts`]) end to end, at most one of each, in
/// the order they lie in or the other way round? Of the ways to make it, the holders of the one that
/// adds the most ([`Holder::adds`]) give their parts.
fn made_of_parts<'a>(piece: Piece<'_>, holders: &mut [Holder<'a>], checks: &mut Checks) -> Result<bool, &'static str> {
    let text = piece.text();
    let forward: Vec<usize> = (0..holders.len()).collect();
    let backward: Vec<usize> = forward.iter().rev().copied().collect();
    let mut widest: Option<(f64, Vec<(usize, &'a str)>)> = None;
    for order in [forward, backward] {
        // For each place in the piece that the parts of the holders so far reach end to end, the most
        // area their holders add and the last step there. A step is a holder, its part, and the step
        // before it.
        let mut reached: BTreeMap<usize, (f64, Option<usize>)> = BTreeMap::from([(0, (0.0, None))]);
        let mut steps: Vec<(usize, &'a str, Option<usize>)> = vec![];
        for k in order {
            let Some(h) = holders.get(k) else { continue };
            let parts = h.parts(piece, checks)?;
            let mut further = vec![];
            for (start, (area, last)) in &reached {
                let Some(rest) = text.get(*start..).filter(|rest| !rest.is_empty()) else { continue };
                for part in &parts {
                    checks.search()?;
                    if rest.starts_with(part) {
                        further.push((start + part.len(), area + h.adds, (k, *part, *last)));
                    }
                }
            }
            for (end, area, step) in further {
                if reached.get(&end).is_none_or(|(most, _)| area > *most) {
                    reached.insert(end, (area, Some(steps.len())));
                    steps.push(step);
                }
            }
        }
        let Some((area, last)) = reached.get(&text.len()) else { continue };
        if widest.as_ref().is_some_and(|(most, _)| area <= most) {
            continue;
        }
        let mut way = vec![];
        let mut last = *last;
        while let Some((k, part, before)) = last.and_then(|i| steps.get(i)) {
            way.push((*k, *part));
            last = *before;
        }
        widest = Some((*area, way));
    }
    let Some((_, way)) = widest else { return Ok(false) };
    for (k, part) in way {
        if let Some(h) = holders.get_mut(k) {
            h.give_part(piece, part, checks)?;
        }
        mark_giving(holders, k, checks)?;
    }
    Ok(true)
}

/// The area that `rects` cover together.
fn covered_area(mut rects: Vec<Rect>, checks: &mut Checks) -> Result<f64, &'static str> {
    let order = |a: &Rect, b: &Rect| {
        a.y0.total_cmp(&b.y0).then_with(|| a.x0.total_cmp(&b.x0)).then_with(|| a.y1.total_cmp(&b.y1)).then_with(|| a.x1.total_cmp(&b.x1))
    };
    rects.sort_by(order);
    rects.dedup();
    let mut edges: Vec<f64> = rects.iter().flat_map(|r| [r.x0, r.x1]).collect();
    edges.sort_by(f64::total_cmp);
    edges.dedup();
    let mut area = 0.0;
    for (x0, x1) in edges.iter().zip(edges.iter().skip(1)) {
        checks.compare(rects.len())?;
        let (mut height, mut below) = (0.0, f64::NEG_INFINITY);
        for r in rects.iter().filter(|r| r.x0 <= *x0 && r.x1 >= *x1) {
            height += (r.y1 - r.y0.max(below)).max(0.0);
            below = below.max(r.y1);
        }
        area += height * (x1 - x0);
    }
    Ok(area)
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Knockout, Symbol};

    use super::*;

    fn instance(doc: &mut Document, symbol: &str, xf: Affine) -> Arc<Node> {
        Arc::new(Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf }))
    }

    fn page_object(doc: &mut Document, r: Rect) -> Vec<Arc<Node>> {
        vec![Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(r), Appearance::default()))]
    }

    /// The page's text object `text` drawn at `at`, with a box of `r` round it.
    fn page_text(doc: &mut Document, r: Rect, at: (f64, f64), text: &str) -> Vec<Arc<Node>> {
        let mut object = page_object(doc, r);
        let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(at.0, at.1), text, Default::default());
        object.push(Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)))));
        object
    }

    fn region(rect: Rect, text: &str) -> Region {
        Region { rect, visible: true, spelling: Arc::new(Spelling::of(text)) }
    }

    fn matches_instance_type(object: &[Arc<Node>], boxes: &[Region], shown: bool) -> bool {
        let taken = instance_type_in(object, boxes, shown, &mut Checks::new()).unwrap();
        assert!(taken.iter().all(|t| *t == taken[0]), "the whole object or none of it: {taken:?}");
        taken[0]
    }

    /// The page's text `text` in a frame of `r`, which is its box.
    fn framed_text(doc: &mut Document, r: Rect, text: &str) -> Arc<Node> {
        let mut t = vectorcraft_doc::TextObject::point(r.origin(), text, Default::default());
        (t.xf, t.kind) = (Affine::IDENTITY, vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(r) });
        Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t))))
    }

    /// Type past a document's largest size, leading, baseline shift, indent, paragraph spacing, tab stop
    /// or first baseline minimum isn't within the ranges.
    #[test]
    fn type_with_one_length_past_its_limit_is_out_of_the_ranges() {
        use vectorcraft_doc::{MAX_COORD, TabAlign, TabStop};
        type Change = fn(&mut TextObject);
        let within = |change: Change| {
            let mut t = TextObject::point(craft_geom::Point::ORIGIN, "Sale", Default::default());
            t.paras = vec![t.para.clone()];
            change(&mut t);
            within_ranges(&Node::new(NodeId(1), NodeKind::Text(Box::new(t))))
        };
        let tab = |position: f64| TabStop { position, align: TabAlign::Left, leader: String::new(), align_on: '.' };
        assert!(within(|_| {}));
        let past: [(&str, Change); 7] = [
            ("size", |t| t.runs[0].style.size = 2.0 * MAX_COORD),
            ("leading", |t| t.runs[0].style.leading = Some(2.0 * MAX_COORD)),
            ("baseline shift", |t| t.runs[0].style.baseline_shift = -2.0 * MAX_COORD),
            ("indent", |t| t.para.left_indent = 2.0 * MAX_COORD),
            ("space before", |t| t.para.space_before = 2.0 * MAX_COORD),
            ("space after", |t| t.paras[0].space_after = 2.0 * MAX_COORD),
            ("first baseline", |t| t.area.first_baseline_min = 10_001.0),
        ];
        for (what, change) in past {
            assert!(!within(change), "{what}");
        }
        for (position, fits) in [(TabStop::MAX_POSITION, true), (TabStop::MAX_POSITION + 1.0, false)] {
            let mut t = TextObject::point(craft_geom::Point::ORIGIN, "Sale", Default::default());
            t.para.tabs = vec![tab(position)];
            assert_eq!(within_ranges(&Node::new(NodeId(1), NodeKind::Text(Box::new(t)))), fits, "tab stop {position}");
        }
    }

    /// What [`SymbolText::keep`] gives when the type of `doc`'s symbol Base can't be made on a canvas
    /// ten times as large as the data.
    fn fail_base(doc: &Document, text: &mut SymbolText) -> Result<Option<()>, &'static str> {
        let frames = Frames::new();
        let space = SymbolSpace { frames: &frames, template: None, scale: 10.0 };
        text.keep(doc, space, "Base", MAX_TEXT, Err(SYMBOL_TYPE_TOO_LARGE))
    }

    /// A showing instance leaves a box and marks its top-level object for replacement. A hidden
    /// instance is removed. An opacity mask, pattern, drawn envelope, or blend key object that uses
    /// an omitted symbol requires the whole page.
    #[test]
    fn the_layers_lose_the_instances_of_a_symbol_left_out() {
        let mut doc = Document::new(200.0, 100.0);
        let base = page_object(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0)).remove(0);
        doc.symbols.push(Symbol { dynamic: false, name: "Base".into(), art: base });
        let plain = page_object(&mut doc, Rect::new(100.0, 0.0, 110.0, 10.0)).remove(0);
        let top = instance(&mut doc, "Base", Affine::translate((20.0, 30.0)));
        let mut unseen = instance(&mut doc, "Base", Affine::IDENTITY);
        Arc::make_mut(&mut unseen).visible = false;
        let grouped = [instance(&mut doc, "Base", Affine::IDENTITY), instance(&mut doc, "Base", Affine::translate((50.0, 0.0)))];
        let group = Arc::new(Node::group(doc.alloc_id(), std::iter::once(plain.clone()).chain(grouped).collect()));
        let (top_id, group_id) = (top.id, group.id);
        *Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap() = vec![top.clone(), unseen, group];

        let mut text = SymbolText::new();
        assert_eq!(fail_base(&doc, &mut text), Ok(None));
        let (layers, left) = text.leave_out(&doc).unwrap().unwrap();
        let objects = layers[0].children().unwrap();
        assert_eq!(objects.iter().map(|n| n.id).collect::<Vec<_>>(), [top_id, group_id]);
        assert_eq!(objects[0].geometric_bounds(), Some(Rect::new(20.0, 30.0, 30.0, 40.0)));
        let members: Vec<_> = objects[1].children().unwrap().iter().map(|n| n.geometric_bounds().unwrap().x0).collect();
        assert_eq!(members, [100.0, 0.0, 50.0]);
        assert_eq!(references(&layers[0]), HashSet::new());
        let (mut unread, mut hidden_unread) = (vec![(group_id, vec!["placed files".to_string()])], BTreeSet::new());
        left.mark(&mut unread, &mut hidden_unread, &HashSet::new()).unwrap();
        let symbols = || SYMBOLS.to_string();
        assert_eq!(unread, [(group_id, vec!["placed files".to_string(), symbols()]), (top_id, vec![symbols()])]);
        assert_eq!(hidden_unread, BTreeSet::from([symbols()]));

        let drawn = [(group_id, Node::clone(&top))];
        let warped = ai::WarpedType::default();
        assert_eq!(warped.symbols_aside(1.0, false, &drawn, vec![&*top]), HashSet::new());
        for aside in [warped.symbols_aside(10.0, false, &drawn, vec![]), warped.symbols_aside(10.0, false, &[], vec![&*top])] {
            let (_, left) = text.leave_out(&doc).unwrap().unwrap();
            assert_eq!(left.mark(&mut vec![], &mut BTreeSet::new(), &aside), Err(SYMBOL_TYPE_TOO_LARGE));
        }
        let mut masked = doc.clone();
        let mut object = Node::clone(&plain);
        object.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::clone(&top), true)));
        *Arc::make_mut(&mut masked.layers[0]).children_mut().unwrap() = vec![Arc::new(object)];
        assert_eq!(text.leave_out(&masked).err(), Some(SYMBOL_TYPE_TOO_LARGE));
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![top]));
        assert_eq!(fail_base(&doc, &mut SymbolText::new()), Err(SYMBOL_TYPE_TOO_LARGE));
    }

    /// Transparent instances outside knockout leave the layers without page replacements.
    #[test]
    fn transparent_instances_leave_the_layers_without_page_replacements() {
        for grouped in [false, true] {
            let mut doc = Document::new(200.0, 100.0);
            let base = page_object(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0)).remove(0);
            doc.symbols.push(Symbol { dynamic: false, name: "Base".into(), art: base });
            let mut placed = instance(&mut doc, "Base", Affine::IDENTITY);
            let plain = page_object(&mut doc, Rect::new(100.0, 0.0, 110.0, 10.0)).remove(0);
            let object = if grouped {
                let mut group = Node::group(doc.alloc_id(), vec![placed, plain.clone()]);
                group.opacity = 0.0;
                Arc::new(group)
            } else {
                Arc::make_mut(&mut placed).opacity = 0.0;
                placed
            };
            *Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap() = vec![object];

            let mut text = SymbolText::new();
            assert_eq!(fail_base(&doc, &mut text), Ok(None));
            let (layers, left) = text.leave_out(&doc).unwrap().unwrap();
            assert!(left.unread.is_empty(), "grouped: {grouped}");
            assert!(left.hidden, "grouped: {grouped}");
            let objects = layers[0].children().unwrap();
            if grouped {
                assert_eq!(objects.len(), 1);
                let members = objects[0].children().unwrap();
                assert_eq!(members.len(), 1);
                assert!(Arc::ptr_eq(&members[0], &plain));
            } else {
                assert!(objects.is_empty());
            }
        }
    }

    /// Text wrap on a visible instance or its group requires the whole page at any opacity.
    #[test]
    fn text_wrap_requires_the_whole_page_for_visible_instances() {
        let cases = [
            ("opaque instance wrap", 1.0, None, 1.0, true),
            ("transparent instance wrap", 1.0, None, 0.0, true),
            ("opaque group wrap", 1.0, Some((1.0, true)), 0.0, false),
            ("transparent group wrap", 1.0, Some((0.0, true)), 1.0, false),
            ("instance wrap in transparent group", 1.0, Some((0.0, false)), 1.0, true),
            ("instance wrap in transparent layer", 0.0, None, 1.0, true),
            ("group wrap in transparent layer", 0.0, Some((1.0, true)), 1.0, false),
        ];
        let visibility = [(true, true, true), (true, true, false), (true, false, true), (false, true, true)];
        for (case, layer_opacity, group, instance_opacity, instance_wrap) in cases {
            for (layer_visible, group_visible, instance_visible) in visibility {
                if group.is_none() && !group_visible {
                    continue;
                }
                let mut doc = Document::new(200.0, 100.0);
                let base = page_object(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0)).remove(0);
                doc.symbols.push(Symbol { dynamic: false, name: "Base".into(), art: base });
                let mut placed = instance(&mut doc, "Base", Affine::IDENTITY);
                let placed_node = Arc::make_mut(&mut placed);
                placed_node.opacity = instance_opacity;
                placed_node.visible = instance_visible;
                placed_node.extras_mut().wrap = instance_wrap.then(Default::default);
                let object = if let Some((opacity, wraps)) = group {
                    let mut node = Node::group(doc.alloc_id(), vec![placed]);
                    node.opacity = opacity;
                    node.visible = group_visible;
                    node.extras_mut().wrap = wraps.then(Default::default);
                    Arc::new(node)
                } else {
                    placed
                };
                let layer = Arc::make_mut(&mut doc.layers[0]);
                layer.opacity = layer_opacity;
                layer.visible = layer_visible;
                *layer.children_mut().unwrap() = vec![object];

                let mut text = SymbolText::new();
                assert_eq!(fail_base(&doc, &mut text), Ok(None));
                let result = text.leave_out(&doc);
                if layer_visible && group_visible && instance_visible {
                    assert_eq!(result.err(), Some(SYMBOL_TYPE_TOO_LARGE), "{case}");
                    continue;
                }
                let (layers, left) = result.unwrap().unwrap();
                assert!(left.hidden, "{case}");
                assert!(left.unread.is_empty(), "{case}");
                let objects = layers[0].children().unwrap();
                let members = if group.is_some() { objects[0].children().unwrap() } else { objects };
                assert!(members.is_empty(), "{case}");
            }
        }
    }

    /// Knockout and live effects can use the shape of a visible transparent instance.
    #[test]
    fn transparent_instances_used_by_knockout_or_effects_require_the_whole_page_when_visible() {
        let cases = [
            ("shape-based knockout", Knockout::On, false, false, true),
            ("opacity-based knockout", Knockout::On, true, false, false),
            ("live effect", Knockout::Off, false, true, true),
        ];
        for (case, knockout, knockout_shape, effect, uses_shape) in cases {
            let mut doc = Document::new(200.0, 100.0);
            let base = page_object(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0)).remove(0);
            doc.symbols.push(Symbol { dynamic: false, name: "Base".into(), art: base });
            let mut placed = instance(&mut doc, "Base", Affine::IDENTITY);
            let placed_node = Arc::make_mut(&mut placed);
            placed_node.opacity = 0.0;
            placed_node.knockout_shape = knockout_shape;
            let plain = page_object(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0)).remove(0);
            let mut group = Node::group(doc.alloc_id(), vec![plain.clone(), placed]);
            group.knockout = knockout;
            if effect {
                group.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: Default::default(), visible: true });
            }
            let layer = Arc::make_mut(&mut doc.layers[0]);
            *layer.children_mut().unwrap() = vec![Arc::new(group)];

            let mut text = SymbolText::new();
            assert_eq!(fail_base(&doc, &mut text), Ok(None));
            for visible in [true, false] {
                let objects = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
                let members = Arc::make_mut(&mut objects[0]).children_mut().unwrap();
                Arc::make_mut(&mut members[1]).visible = visible;
                let result = text.leave_out(&doc);
                if visible && uses_shape {
                    assert_eq!(result.err(), Some(SYMBOL_TYPE_TOO_LARGE), "{case}");
                    continue;
                }
                let (layers, left) = result.unwrap().unwrap();
                assert!(left.hidden, "{case}");
                assert!(left.unread.is_empty(), "{case}");
                let members = layers[0].children().unwrap()[0].children().unwrap();
                assert_eq!(members.len(), 1, "{case}");
                assert!(Arc::ptr_eq(&members[0], &plain), "{case}");
            }
        }
    }

    /// The page's art is found by the box, so a group can't be replaced without the box of each of its
    /// instances.
    #[test]
    fn a_visible_instance_without_a_box_requires_the_whole_page_even_in_a_group() {
        let mut doc = Document::new(200.0, 100.0);
        let base = Arc::new(Node::group(doc.alloc_id(), vec![]));
        doc.symbols.push(Symbol { dynamic: false, name: "Base".into(), art: base });
        let placed = instance(&mut doc, "Base", Affine::IDENTITY);
        let plain = page_object(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0)).remove(0);
        let group = Arc::new(Node::group(doc.alloc_id(), vec![plain, placed]));
        *Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap() = vec![group];

        let mut text = SymbolText::new();
        assert_eq!(fail_base(&doc, &mut text), Ok(None));
        assert_eq!(text.leave_out(&doc).err(), Some(SYMBOL_TYPE_TOO_LARGE));
    }

    /// A variant whose own art doesn't show its base symbol stays, as an ordinary symbol, when the base
    /// is left out, also when the layers place it. A placed symbol whose art shows the base is left out
    /// with it.
    #[test]
    fn a_variant_outlives_a_base_symbol_that_is_left_out() {
        let mut doc = Document::new(200.0, 100.0);
        let base = page_object(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0)).remove(0);
        let own = page_object(&mut doc, Rect::new(0.0, 0.0, 20.0, 20.0)).remove(0);
        doc.symbols.push(Symbol { dynamic: true, name: "Base".into(), art: base.clone() });
        doc.symbols.push(Symbol { dynamic: true, name: "Variant".into(), art: own });
        doc.set_symbol_variant("Variant", Some(&vectorcraft_doc::SymbolVariant { of: "Base".into(), swaps: vec![] }));
        let placed = instance(&mut doc, "Variant", Affine::IDENTITY);
        let placed_id = placed.id;
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(placed);

        let mut shown = doc.clone();
        let nested = instance(&mut shown, "Base", Affine::IDENTITY);
        shown.symbols[1].art = nested;
        let mut text = SymbolText::new();
        assert_eq!(fail_base(&shown, &mut text), Ok(None));
        assert_eq!(text.omitted, HashSet::from(["Base".to_string(), "Variant".to_string()]));
        let (_, left) = text.leave_out(&shown).unwrap().unwrap();
        assert_eq!(left.unread, [placed_id]);

        let mut text = SymbolText::new();
        assert_eq!(fail_base(&doc, &mut text), Ok(None));
        let (layers, left) = text.leave_out(&doc).unwrap().unwrap();
        assert!(Arc::ptr_eq(&layers[0], &doc.layers[0]) && left.unread.is_empty() && !left.hidden);
        let mut notes = vec![];
        remove_unread_symbols(&mut doc, &text.omitted, &mut notes);
        assert_eq!(doc.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Variant"]);
        doc.symbols.push(Symbol { dynamic: true, name: "Base".into(), art: base });
        assert_eq!(doc.symbol_variant("Variant"), None);
        assert_eq!(notes, [SYMBOLS_LEFT_OUT]);
    }

    /// Texts next to each other on a line are compared one by one when no region has them all, each
    /// stroke goes with the text it is round, and the rest of the object stays.
    #[test]
    fn instance_type_is_taken_out_of_an_object_with_other_type() {
        let mut doc = Document::new(200.0, 100.0);
        let at = |k: f64| Rect::new(40.0 * k, 10.0, 40.0 * k + 38.0, 20.0);
        let mut object = vec![];
        for (k, text) in [(0.0, "Sale"), (1.0, "Notes"), (2.0, "Today")] {
            object.push(framed_text(&mut doc, at(k), text));
            object.extend(page_object(&mut doc, at(k)));
        }
        let boxes = [region(at(0.0), "Sale"), region(at(2.0), "Today")];
        let mut shown = vec![object.clone()];
        let removed = take_instance_type(&boxes, [Some(&mut shown), None]).unwrap();
        let ids = |objects: &TextObjects| objects.iter().map(|o| o.iter().map(|n| n.id).collect::<Vec<_>>()).collect::<Vec<_>>();
        let of = |k: &[usize]| vec![k.iter().map(|k| object[*k].id).collect::<Vec<_>>()];
        assert_eq!((ids(&removed), ids(&shown)), (of(&[0, 1, 4, 5]), of(&[2, 3])));
        // A stroke as near to type that stays as to type that goes stays.
        let between = page_object(&mut doc, Rect::new(38.0, 10.0, 40.0, 20.0)).remove(0);
        let object = [framed_text(&mut doc, at(0.0), "Sale"), between, framed_text(&mut doc, at(1.0), "Notes")];
        assert_eq!(instance_type_in(&object, &boxes, true, &mut Checks::new()), Ok(vec![true, false, false]));
    }

    /// A fill and its outlined line go to the same text: here the one their line overlaps the most,
    /// though the fill alone overlaps the other one more.
    #[test]
    fn a_fill_and_its_outlined_line_go_with_one_text() {
        use crate::import::graphics::{LINE_OUTLINE, STROKED_FILL};
        let mut doc = Document::new(100.0, 100.0);
        let at = |x0: f64, x1: f64| Rect::new(x0, 10.0, x1, 20.0);
        let (mut fill, mut line) = (page_object(&mut doc, at(8.0, 12.0)).remove(0), page_object(&mut doc, at(-2.0, 22.0)).remove(0));
        Arc::make_mut(&mut fill).name = Some(STROKED_FILL.into());
        Arc::make_mut(&mut line).name = Some(LINE_OUTLINE.into());
        let object = [framed_text(&mut doc, at(0.0, 10.0), "Sale"), fill, line, framed_text(&mut doc, at(12.0, 50.0), "Notes")];
        let of = |region: Region| instance_type_in(&object, &[region], true, &mut Checks::new());
        assert_eq!(of(region(at(0.0, 10.0), "Sale")), Ok(vec![true, false, false, false]));
        assert_eq!(of(region(at(12.0, 50.0), "Notes")), Ok(vec![false, true, true, true]));
    }

    /// The page can split a word into texts next to each other, as kerning does: they are the type of
    /// the region with that word, and one of them without the others isn't.
    #[test]
    fn a_word_the_page_splits_is_the_regions_word() {
        let mut doc = Document::new(100.0, 100.0);
        let boxes = [region(Rect::new(0.0, 0.0, 100.0, 50.0), "Point")];
        let mut at = |x0: f64, x1: f64, text: &str| framed_text(&mut doc, Rect::new(x0, 10.0, x1, 20.0), text);
        let (start, end, other) = (at(5.0, 25.0, "Po"), at(25.0, 55.0, "int"), at(25.0, 55.0, "ker"));
        assert!(matches_instance_type(&[start.clone(), end.clone()], &boxes, true));
        // Beside other type on the line, they go and the other stays.
        let notes = at(60.0, 95.0, "Notes");
        let before = at(-40.0, -5.0, "More");
        let line = [before, start.clone(), end, notes];
        assert_eq!(instance_type_in(&line, &boxes, true, &mut Checks::new()), Ok(vec![false, true, true, false]));
        assert!(!matches_instance_type(&[start.clone(), other], &boxes, true));
        assert!(!matches_instance_type(&[start], &boxes, true));
    }

    /// One text of the page can be the type of several regions that cover at least half of it, its
    /// words apart or run together.
    #[test]
    fn one_text_can_be_the_type_of_several_regions() {
        let mut doc = Document::new(200.0, 100.0);
        let part = |k: f64, text: &str| region(Rect::new(40.0 * k, 0.0, 40.0 * k + 30.0, 30.0), text);
        let mut is = |text: &str, boxes: &[Region]| {
            let object = [framed_text(&mut doc, Rect::new(0.0, 10.0, 110.0, 20.0), text)];
            matches_instance_type(&object, boxes, true)
        };
        let three = [part(0.0, "Sale"), part(1.0, "To"), part(2.0, "Day")];
        for text in ["Sale To Day", "SaleToDay", "Sale ToDay", "SaleTo Day"] {
            assert!(is(text, &three), "{text}");
        }
        for text in ["Sale To Night", "SaleToNight", "SaleXDay", "Sale 東京"] {
            assert!(!is(text, &three), "{text}");
        }
        let scripts = [part(0.0, "東京"), part(1.0, "大阪"), part(2.0, "Sale")];
        for text in ["東京大阪", "東京 大阪", "東京大阪 Sale"] {
            assert!(is(text, &scripts), "{text}");
        }
        assert!(!is("東京名古屋", &scripts));
        // Regions over less than half of it, or over the same part of it, aren't enough.
        assert!(!is("Sale Today", &[part(0.0, "Sale"), part(0.0, "Today")]));
        // Those that hold none of it don't count.
        assert!(!is("Sale Today", &[part(0.0, "Sale"), part(0.0, "Today"), part(1.0, "Other"), part(2.0, "More")]));
        // Regions together hold a word as often as the text does.
        assert!(!is("Sale Sale To", &three));
        assert!(is("Sale Sale To", &[part(0.0, "Sale"), part(1.0, "Sale"), part(2.0, "To")]));
        assert!(!is("東京 東京 大阪", &scripts));
        // The words run together are each a region's of their own, in the order the regions lie in.
        let wide = |text: &str| region(Rect::new(0.0, 0.0, 70.0, 30.0), text);
        assert!(!is("SaleSale", &[wide("Sale"), part(2.0, "Other")]));
        assert!(is("SaleSale", &[wide("Sale"), part(2.0, "Sale")]));
        assert!(is("SaleToday", &[wide("Today"), part(2.0, "Sale")]), "right to left");
        assert!(!is("SaleDayTo", &three));
        // A region gives its type once, as a word of its own or as part of one.
        assert!(!is("Sale SaleToday", &[wide("Sale"), part(2.0, "Today")]));
        assert!(is("SaleToDay", &[wide("Sale To"), part(2.0, "Day")]));
        // A region with the start of a word that others have all of doesn't count.
        let narrow = |x: f64, text: &str| region(Rect::new(x, 0.0, x + 15.0, 30.0), text);
        assert!(!is("TodayOnly", &[wide("Tod"), narrow(75.0, "Today"), narrow(92.0, "Only")]));
        // Regions that make the word either way round count.
        let right = region(Rect::new(40.0, 0.0, 110.0, 30.0), "Sale");
        assert!(is("SaleToday", &[narrow(0.0, "Sale"), narrow(20.0, "Today"), right]));
    }

    /// Each region gives each of its words and characters once to one text of the page, and the
    /// regions that give cover at least half of it.
    #[test]
    fn several_regions_give_their_type_once_to_one_text() {
        let mut doc = Document::new(200.0, 100.0);
        let mut is = |text: &str, boxes: &[Region]| {
            let object = [framed_text(&mut doc, Rect::new(0.0, 10.0, 110.0, 20.0), text)];
            matches_instance_type(&object, boxes, true)
        };
        // Regions of two ways to make it don't count together.
        let fifth = |x: f64, text: &str| region(Rect::new(x, 0.0, x + 22.0, 30.0), text);
        assert!(!is("AB", &[fifth(0.0, "A"), fifth(30.0, "B"), fifth(60.0, "A")]));
        // Letters of a region that the text doesn't have don't stand for type given twice.
        let half = |x: f64, text: &str| region(Rect::new(x, 0.0, x + 55.0, 30.0), text);
        assert!(!is("A AB", &[half(0.0, "A"), half(55.0, "B extra")]));
        for text in ["A B", "AB"] {
            assert!(is(text, &[half(0.0, "A"), half(55.0, "B extra")]), "{text}");
        }
        assert!(is("Sale Sales To", &[half(0.0, "Sale Sales"), half(55.0, "To")]));
        assert!(is("東 東京 大", &[half(0.0, "東 東京"), half(55.0, "大")]));
        // Neither does a character that two runs of the text share.
        let shared = [half(0.0, "Sale 東京大"), half(55.0, "To")];
        assert!(!is("Sale To 東京 京大", &shared));
        assert!(is("Sale To 東京 大", &shared));
        // Page type with a private-use character matches inside words, each part of one once.
        let inside = [half(0.0, "Quality"), half(55.0, "To")];
        assert!(is("Qual\u{E028}y To", &inside));
        assert!(!is("Qual\u{E028}y To al", &inside));
        // Of the regions with a word, those that add to what the others cover give it.
        let at = |x0: f64, x1: f64, text: &str| region(Rect::new(x0, 0.0, x1, 30.0), text);
        assert!(is("A B", &[at(0.0, 40.0, "A"), at(70.0, 105.0, "A"), at(0.0, 40.0, "B")]));
    }

    /// A text compared with several regions spends the same limits, and past them the import is told.
    #[test]
    fn comparing_texts_with_several_regions_is_limited() {
        let mut doc = Document::new(200.0, 100.0);
        let half = |k: f64| Rect::new(50.0 * k, 10.0, 50.0 * k + 50.0, 20.0);
        let boxes = [region(half(0.0), "Sale"), region(half(1.0), "Today")];
        let one = vec![framed_text(&mut doc, Rect::new(0.0, 10.0, 100.0, 20.0), "Sale Today")];
        let two = vec![framed_text(&mut doc, half(0.0), "Sale"), framed_text(&mut doc, half(1.0), "Today")];
        for object in [&one, &two] {
            assert_eq!(instance_type_in(object, &boxes, true, &mut Checks::new()), Ok(vec![true; object.len()]));
            let mut none = Checks { searches: 0, places: 0 };
            assert_eq!(instance_type_in(object, &boxes, true, &mut none), Err(SYMBOL_TYPE_PLACES));
        }
    }

    /// The type of a symbol draws where each instance puts it: one on a layer, and one inside
    /// another symbol's art, placed by both instances. The page's type there with the symbol's
    /// words is the symbols'; the page's type elsewhere, only partly there, or with other words,
    /// isn't.
    #[test]
    fn symbols_type_draws_where_their_instances_put_it() {
        let mut doc = Document::new(400.0, 400.0);
        let nested = instance(&mut doc, "Tag", Affine::translate((200.0, 0.0)));
        let outer = Node::group(doc.alloc_id(), vec![nested]);
        doc.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(outer), dynamic: false });
        let direct = instance(&mut doc, "Tag", Affine::translate((20.0, 30.0)));
        let shown = instance(&mut doc, "Outer", Affine::translate((0.0, 150.0)));
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, Arc::unwrap_or_clone(direct)).unwrap();
        doc.insert(Some(layer), usize::MAX, Arc::unwrap_or_clone(shown)).unwrap();
        let tag = vec![region(Rect::new(0.0, 0.0, 100.0, 50.0), "sale")];
        let regions = HashMap::from([("Tag".to_string(), tag), ("Outer".to_string(), vec![])]);
        let (boxes, _) = instance_type_boxes(&doc, &regions);
        let places: Vec<Rect> = boxes.iter().map(|b| b.rect).collect();
        assert_eq!(places, [Rect::new(20.0, 30.0, 120.0, 80.0), Rect::new(200.0, 150.0, 300.0, 200.0)]);
        let on_direct = page_text(&mut doc, Rect::new(22.0, 32.0, 118.0, 78.0), (30.0, 50.0), "Sale");
        let on_nested = page_text(&mut doc, Rect::new(202.0, 152.0, 298.0, 198.0), (210.0, 170.0), "SALE");
        let other_words = page_text(&mut doc, Rect::new(22.0, 32.0, 118.0, 78.0), (30.0, 50.0), "Caption");
        let part_of_a_word = page_text(&mut doc, Rect::new(22.0, 32.0, 118.0, 78.0), (30.0, 50.0), "ale");
        let no_words = page_object(&mut doc, Rect::new(22.0, 32.0, 118.0, 78.0));
        let elsewhere = page_text(&mut doc, Rect::new(150.0, 300.0, 250.0, 350.0), (160.0, 320.0), "Sale");
        let partly = page_text(&mut doc, Rect::new(90.0, 30.0, 190.0, 80.0), (100.0, 50.0), "Sale");
        assert!(matches_instance_type(&on_direct, &boxes, true));
        assert!(matches_instance_type(&on_nested, &boxes, true));
        for (what, object) in
            [("other words", other_words), ("part of a word", part_of_a_word), ("no words", no_words), ("elsewhere", elsewhere), ("partly", partly)]
        {
            assert!(!matches_instance_type(&object, &boxes, true), "{what}");
        }
        // Without type in any symbol, no place is looked for.
        assert!(instance_type_boxes(&doc, &HashMap::from([("Tag".to_string(), vec![])])).0.is_empty());
    }

    /// A hidden instance's type matches hidden page type at its place, and one that shows matches
    /// shown page type only.
    #[test]
    fn hidden_instance_takes_hidden_page_type() {
        let mut doc = Document::new(100.0, 100.0);
        let mut hidden = instance(&mut doc, "Tag", Affine::IDENTITY);
        Arc::make_mut(&mut hidden).visible = false;
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, Arc::unwrap_or_clone(hidden)).unwrap();
        let regions = HashMap::from([("Tag".into(), vec![region(Rect::new(0.0, 0.0, 100.0, 50.0), "Sale")])]);
        let (boxes, _) = instance_type_boxes(&doc, &regions);
        let object = page_text(&mut doc, Rect::new(5.0, 5.0, 95.0, 45.0), (10.0, 25.0), "Sale");
        assert!(!matches_instance_type(&object, &boxes, true));
        assert!(matches_instance_type(&object, &boxes, false));
        let showing = [region(Rect::new(0.0, 0.0, 100.0, 50.0), "Sale")];
        assert!(matches_instance_type(&object, &showing, true));
        assert!(!matches_instance_type(&object, &showing, false));
    }

    /// The characters of page type without ASCII words are compared at the instance's place.
    #[test]
    fn instance_type_matches_text_without_ascii_words() {
        let mut doc = Document::new(100.0, 100.0);
        let boxes = [region(Rect::new(0.0, 0.0, 100.0, 50.0), "東京")];
        let rect = Rect::new(5.0, 5.0, 95.0, 45.0);
        let same = page_text(&mut doc, rect, (10.0, 25.0), "東京");
        let different = page_text(&mut doc, rect, (10.0, 25.0), "大阪");
        assert!(matches_instance_type(&same, &boxes, true));
        assert!(!matches_instance_type(&different, &boxes, true));
    }

    /// A private-use ligature splits page type into pieces that match inside the region's word.
    #[test]
    fn instance_type_matches_word_pieces_around_a_ligature() {
        let mut doc = Document::new(100.0, 100.0);
        let boxes = [region(Rect::new(0.0, 0.0, 100.0, 50.0), "Quality")];
        let rect = Rect::new(5.0, 5.0, 95.0, 45.0);
        let ligature = page_text(&mut doc, rect, (10.0, 25.0), "Qual\u{E028}y");
        let different = page_text(&mut doc, rect, (10.0, 25.0), "Qualxy");
        assert!(matches_instance_type(&ligature, &boxes, true));
        assert!(!matches_instance_type(&different, &boxes, true));
    }

    /// Page type with ASCII words also compares runs of non-ASCII characters.
    #[test]
    fn instance_type_matches_non_ascii_runs_alongside_ascii_words() {
        let mut doc = Document::new(100.0, 100.0);
        let bounds = Rect::new(0.0, 0.0, 100.0, 50.0);
        let object = page_text(&mut doc, Rect::new(5.0, 5.0, 95.0, 45.0), (10.0, 25.0), "A 猫");
        assert!(!matches_instance_type(&object, &[region(bounds, "A 犬")], true));
        assert!(matches_instance_type(&object, &[region(bounds, "A 猫")], true));
    }

    /// Word pieces, non-ASCII runs, and text without ASCII words spend the substring search budget.
    #[test]
    fn instance_type_reports_an_empty_substring_search_budget() {
        let mut doc = Document::new(100.0, 100.0);
        let boxes = [region(Rect::new(0.0, 0.0, 100.0, 50.0), "Quality 東京")];
        let rect = Rect::new(5.0, 5.0, 95.0, 45.0);
        for text in ["Qual\u{E028}y", "東京", "Quality 東京"] {
            let object = page_text(&mut doc, rect, (10.0, 25.0), text);
            let mut checks = Checks { searches: 0, places: MAX_PAIRS };
            assert_eq!(instance_type_in(&object, &boxes, true, &mut checks), Err(SYMBOL_TYPE_PLACES));
        }
    }

    /// Matching page type is removed from both lists, and only the removed shown type is returned.
    /// Past `MAX_PAIRS` comparisons nothing is taken and the import is told.
    #[test]
    fn page_type_is_taken_within_the_comparison_limit() {
        let mut doc = Document::new(100.0, 100.0);
        let rect = Rect::new(5.0, 5.0, 95.0, 45.0);
        let (sale, note) = (page_text(&mut doc, rect, (10.0, 25.0), "Sale"), page_text(&mut doc, rect, (10.0, 25.0), "Note"));
        let mut hidden_region = region(Rect::new(0.0, 0.0, 100.0, 50.0), "Sale");
        hidden_region.visible = false;
        let mut boxes = [hidden_region];
        let (mut shown, mut hidden) = (vec![sale.clone(), note.clone()], vec![sale.clone(), note]);
        let removed = take_instance_type(&boxes, [Some(&mut shown), Some(&mut hidden)]).unwrap();
        assert!(removed.is_empty());
        assert_eq!((shown.len(), hidden.len()), (2, 1));
        boxes[0].visible = true;
        let removed = take_instance_type(&boxes, [Some(&mut shown), None]).unwrap();
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].iter().map(|n| n.id).collect::<Vec<_>>(), sale.iter().map(|n| n.id).collect::<Vec<_>>());
        assert_eq!(shown.len(), 1);
        let many: Vec<Region> = (0..10_000).map(|_| region(Rect::new(0.0, 0.0, 100.0, 50.0), "Sale")).collect();
        let mut crowded = vec![vec![]; MAX_PAIRS / many.len() + 1];
        assert!(matches!(take_instance_type(&many, [Some(&mut crowded), None]), Err(SYMBOL_TYPE_PLACES)));
        assert_eq!(crowded.len(), MAX_PAIRS / many.len() + 1);
    }

    /// An instance that shows itself contributes one place at each level through `MAX_NESTING`,
    /// and the walk reports that the nesting limit cut it short.
    #[test]
    fn instances_that_show_themselves_stop() {
        let mut doc = Document::new(100.0, 100.0);
        let inner = instance(&mut doc, "Loop", Affine::IDENTITY);
        let art = Node::group(doc.alloc_id(), vec![inner]);
        doc.symbols.push(Symbol { name: "Loop".into(), art: Arc::new(art), dynamic: false });
        let top = instance(&mut doc, "Loop", Affine::IDENTITY);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, Arc::unwrap_or_clone(top)).unwrap();
        let regions = HashMap::from([("Loop".to_string(), vec![region(Rect::new(0.0, 0.0, 1.0, 1.0), "")])]);
        let (boxes, cut_short) = instance_type_boxes(&doc, &regions);
        assert_eq!(boxes.len(), MAX_NESTING + 1);
        assert!(cut_short);
        let (mut shown, mut hidden) = (vec![], vec![]);
        let (instances, removed) = take_page_type(&doc, &regions, [&mut shown, &mut hidden], [true, true]).unwrap();
        assert!(instances.boxes.is_empty());
        assert!(removed.is_empty());
        hidden.push(page_object(&mut doc, Rect::new(0.0, 0.0, 1.0, 1.0)));
        assert!(matches!(take_page_type(&doc, &regions, [&mut shown, &mut hidden], [true, true]), Err(SYMBOL_TYPE_PLACES)));
    }

    /// Instances of symbols whose art shows no other symbol's type take one visit each, however many
    /// objects their art holds; the type of the symbols they are next to is still placed.
    #[test]
    fn art_that_shows_no_symbols_type_is_not_walked() {
        let mut doc = Document::new(100.0, 100.0);
        let nested = instance(&mut doc, "Tag", Affine::IDENTITY);
        for name in ["Plain", "Tag"] {
            let art = (0..MAX_VISITS / 100).flat_map(|_| page_object(&mut doc, Rect::new(0.0, 0.0, 1.0, 1.0))).collect();
            let art = Arc::new(Node::group(doc.alloc_id(), art));
            doc.symbols.push(Symbol { name: name.into(), art, dynamic: false });
        }
        let outer = Arc::new(Node::group(doc.alloc_id(), vec![nested]));
        doc.symbols.push(Symbol { name: "Outer".into(), art: outer, dynamic: false });
        let layer = doc.layers[0].id;
        for name in std::iter::repeat_n("Plain", 101).chain(std::iter::repeat_n("Tag", 101)).chain(["Outer"]) {
            let next = instance(&mut doc, name, Affine::IDENTITY);
            doc.children_mut(Some(layer)).unwrap().push(next);
        }
        let regions = HashMap::from([("Tag".into(), vec![region(Rect::new(0.0, 0.0, 1.0, 1.0), "")]), ("Plain".into(), vec![])]);
        assert_eq!(art_to_walk(&doc, &regions).into_keys().collect::<Vec<_>>(), ["Outer"]);
        let (boxes, cut_short) = instance_type_boxes(&doc, &regions);
        assert_eq!((boxes.len(), cut_short), (102, false));
    }

    /// The walk finds `MAX_PLACES` places, past which it reports that the limit cut it short. The
    /// objects after the last place are walked.
    #[test]
    fn instance_places_past_the_limit_cut_the_walk_short() {
        let mut doc = Document::new(100.0, 100.0);
        let art = Arc::new(Node::group(doc.alloc_id(), vec![]));
        doc.symbols.push(Symbol { name: "Tag".into(), art, dynamic: false });
        let regions = HashMap::from([("Tag".into(), vec![region(Rect::new(0.0, 0.0, 1.0, 1.0), "")])]);
        let layer = doc.layers[0].id;
        for _ in 0..MAX_PLACES {
            let next = instance(&mut doc, "Tag", Affine::IDENTITY);
            doc.children_mut(Some(layer)).unwrap().push(next);
        }
        // Art that places no type can still follow the last place.
        let plain = page_object(&mut doc, Rect::new(0.0, 0.0, 1.0, 1.0)).remove(0);
        doc.children_mut(Some(layer)).unwrap().push(plain);
        let (boxes, cut_short) = instance_type_boxes(&doc, &regions);
        assert_eq!((boxes.len(), cut_short), (MAX_PLACES, false));
        let past = instance(&mut doc, "Tag", Affine::IDENTITY);
        doc.children_mut(Some(layer)).unwrap().push(past);
        let (boxes, cut_short) = instance_type_boxes(&doc, &regions);
        assert_eq!((boxes.len(), cut_short), (MAX_PLACES, true));
    }
}
