//! Type in the art of a `.ai` file's symbols. The reader keeps each text object of a symbol's
//! definition as an empty text slot ([`ai::slot_of`]), and the import fills it with the type the
//! file's text document makes of its story, placed in the symbol's space. Instances of the symbol
//! then draw the type wherever they are, as the page draws it.

use std::collections::{BTreeSet, HashMap, HashSet};

use kurbo::BezPath;
use vectorcraft_doc::TextObject;

use super::build::SlotFonts;
use super::plan::{Made, StoryReads, blank_frame, make_slots};
use super::slots::{Content, MAX_PAIRS, MAX_TEXT, SlotInfo, collect_slots, fill_slots, private_use, words};
use super::{Affine, Arc, Document, Node, NodeId, NodeKind, PathData, Rect, ai};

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

/// Why a file isn't read from its layers when the placement walk hits a visit, placement, depth,
/// or nesting limit, or when comparing the places with the page exceeds a comparison or search limit.
const SYMBOL_TYPE_PLACES: &str = "its symbols' type is placed too many times, or too deep in other symbols, to compare with its page";

/// Why layer slots that need page type can't be filled when symbol instances also draw it.
pub(super) const SYMBOL_TYPE_SHARED_PAGE: &str = "its symbols' type and its layers' type that isn't made share its page";

/// The text objects' own frames and paths, by their slot's id ([`ai::Structure::slot_frames`]).
type Frames = HashMap<NodeId, BezPath>;

/// The regions of the type in each symbol's space, by the symbol's name.
type Regions = HashMap<String, Vec<Region>>;

/// Text objects made from the text document: the story, the frame's place in it, and the object's id.
type MadeText = Vec<(u32, usize, NodeId)>;

/// Where a symbol's type draws, whether it shows, and its spelling shared by every instance.
pub(super) struct Region {
    rect: Rect,
    visible: bool,
    spelling: Arc<Spelling>,
}

/// The lowercased words, runs of non-ASCII characters, and characters with whitespace removed.
/// Private-use characters split words and non-ASCII runs.
#[derive(Default)]
struct Spelling {
    words: BTreeSet<String>,
    non_ascii_runs: BTreeSet<String>,
    characters: String,
    has_private_use: bool,
}

impl Spelling {
    fn add(&mut self, text: &str) {
        let text = text.to_lowercase();
        self.words.extend(words(&text));
        self.non_ascii_runs
            .extend(text.split(|c: char| c.is_ascii() || c.is_whitespace() || private_use(c)).filter(|run| !run.is_empty()).map(str::to_owned));
        self.characters.extend(text.chars().filter(|c| !c.is_whitespace()));
        self.has_private_use |= text.chars().any(private_use);
    }

    /// Checks whether this spelling holds the page's type, spending one search per substring check.
    fn matches(&self, page: &Self, searches: &mut usize) -> Result<bool, &'static str> {
        let mut search = |text: &str, piece: &str| -> Result<bool, &'static str> {
            *searches = searches.checked_sub(1).ok_or(SYMBOL_TYPE_PLACES)?;
            Ok(text.contains(piece))
        };
        if page.words.is_empty() {
            return search(&self.characters, &page.characters);
        }
        if page.has_private_use {
            'pieces: for piece in &page.words {
                for word in &self.words {
                    if search(word, piece)? {
                        continue 'pieces;
                    }
                }
                return Ok(false);
            }
        } else if !page.words.is_subset(&self.words) {
            return Ok(false);
        }
        for run in &page.non_ascii_runs {
            if !search(&self.characters, run)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// The art space of the text document (y up, as [`Story::place`] gives it with the center
/// `template` of the template box) → a symbol's space, which is the canvas's (y down, as the
/// symbol's art is written).
fn to_symbol(template: (f64, f64)) -> Affine {
    let c = crate::import::ate::CANVAS_CENTRE;
    Affine::new([1.0, 0.0, 0.0, -1.0, c - template.0, c + template.1])
}

/// Does the art of any of `doc`'s symbols hold a text slot?
pub(super) fn symbols_hold_type(doc: &Document) -> bool {
    doc.symbols.iter().any(|s| holds_slot(&s.art, 0))
}

/// Does `n` or an object in it hold a text slot? Art deeper than any the reader keeps counts as
/// holding one, so that the import fills or leaves out what it holds.
fn holds_slot(n: &Node, depth: usize) -> bool {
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

/// The text objects in the art of `doc`'s symbols, by their ids.
pub(super) fn symbol_text_objects(doc: &Document) -> HashMap<NodeId, &TextObject> {
    fn add<'a>(n: &'a Node, depth: usize, out: &mut HashMap<NodeId, &'a TextObject>) {
        if let NodeKind::Text(t) = &n.kind {
            out.insert(n.id, t);
        }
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
/// and nothing for a blank story of point type. `frames` has the text objects' own frames, in the
/// symbol's space as the file writes them, and `bind` sets type in the fonts the file's PDF part
/// carries for it. With the slots' regions in the symbol's space. Each slot's story size
/// ([`StoryReads::size`]) and frame's path elements count against `budget` before any story is
/// decoded and any frame path or type is made. An error when the text document doesn't make one of
/// the stories, when a story flows through more than one frame, or when the slots would take more
/// than `budget`.
fn symbol_content(
    art: &Arc<Node>,
    read: &mut StoryReads<'_>,
    frames: &Frames,
    template: (f64, f64),
    budget: &mut usize,
    bind: &mut dyn FnMut(&mut TextObject) -> bool,
    notes: &mut Vec<String>,
) -> Result<(Vec<Content>, Vec<Region>), &'static str> {
    let mut infos: Vec<SlotInfo> = vec![];
    collect_slots(std::slice::from_ref(art), true, &mut infos);
    if infos.iter().any(|i| i.look.is_some() || i.story.is_none() || i.frame > 0) {
        return Err(SYMBOL_TYPE_UNREAD);
    }
    let mut length = 0usize;
    for info in &infos {
        let (_, size) = read.size(info).filter(|(frames, _)| *frames == 1).ok_or(SYMBOL_TYPE_UNREAD)?;
        let frame_len = frames.get(&info.id).map_or(0, |p| p.elements().len());
        length = length.saturating_add(size).saturating_add(frame_len);
    }
    *budget = budget.checked_sub(length).ok_or(SYMBOL_TYPE_TOO_LONG)?;
    let stories = read.stories(&infos);
    if stories.iter().any(Option::is_none) {
        return Err(SYMBOL_TYPE_UNREAD);
    }
    for info in &mut infos {
        info.art_path = frames.get(&info.id).map(PathData::from_bezpath);
    }
    let to = to_symbol(template);
    let made = make_slots(&infos, &stories, Some(template), to, notes, bind);
    let mut regions = vec![];
    let mut content = Vec::with_capacity(infos.len());
    for ((info, story), made) in infos.iter().zip(&stories).zip(made) {
        let story = story.as_ref().ok_or(SYMBOL_TYPE_UNREAD)?;
        let made = made.or_else(|| story.is_blank().then(|| blank_frame(info, story, template, to)).flatten());
        match made {
            Some((node, region)) => {
                if let Some(rect) = region {
                    let mut spelling = Spelling::default();
                    node_spelling(&node, &mut spelling, 0);
                    regions.push(Region { rect, visible: info.shown, spelling: Arc::new(spelling) });
                }
                content.push(Content::Made(node, region, true));
            }
            None if story.blank_point(info.frame) => content.push(Content::Empty),
            None => return Err(SYMBOL_TYPE_UNREAD),
        }
    }
    Ok((content, regions))
}

/// Gives the total story sizes and frame path elements the symbols' slots take, as
/// [`fill_symbol_type`] counts them. Gives `None` when any slot's type isn't made or the total
/// exceeds [`MAX_TEXT`].
pub(super) fn symbol_type_made(doc: &Document, read: &mut StoryReads<'_>, frames: &Frames, template: Option<(f64, f64)>) -> Option<usize> {
    let mut budget = MAX_TEXT;
    for symbol in doc.symbols.iter().filter(|s| holds_slot(&s.art, 0)) {
        symbol_content(&symbol.art, read, frames, template?, &mut budget, &mut |_| false, &mut vec![]).ok()?;
    }
    Some(MAX_TEXT - budget)
}

/// Fills the text slots in the art of `doc`'s symbols with the type that the text document makes of
/// their stories, taken from `read` (see [`symbol_content`]), with the text objects' own `frames`
/// and the center `template` of the file's template box, set in the fonts `fonts` has for it. Gives
/// the regions of the type in each symbol's space, by the symbol's name, the total story sizes
/// and frame path elements its slots take, and the text objects made. An error when a symbol holds
/// type that isn't made, or when the slots take more than [`MAX_TEXT`] in all: the file then isn't
/// read from its layers.
fn fill_symbol_type(
    doc: &mut Document,
    read: &mut StoryReads<'_>,
    (frames, template): (&Frames, Option<(f64, f64)>),
    names: &HashMap<NodeId, String>,
    fonts: &mut SlotFonts<'_>,
    notes: &mut Vec<String>,
) -> Result<(Regions, usize, MadeText), String> {
    let (mut regions, mut made) = (HashMap::new(), vec![]);
    let mut budget = MAX_TEXT;
    for i in 0..doc.symbols.len() {
        let Some(art) = doc.symbols.get(i).map(|s| s.art.clone()).filter(|a| holds_slot(a, 0)) else { continue };
        let Some(template) = template else { return Err(SYMBOL_TYPE_UNREAD.into()) };
        let (content, boxes) = symbol_content(&art, read, frames, template, &mut budget, &mut |t| fonts.bind(t, &mut doc.images), notes)?;
        let mut nodes = vec![art];
        let (mut empty, mut filled) = (0, HashMap::new());
        fill_slots(doc, &mut nodes, &mut content.into_iter(), names, &mut empty, &mut made, &mut vec![], &mut filled)?;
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
    Ok((regions, MAX_TEXT - budget, made))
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
        let unmade = infos.iter().zip(made).any(|(i, m)| !i.shown && i.look.is_none() && m.is_none());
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
}

/// Fills the type of `doc`'s symbols ([`fill_symbol_type`]).
/// Takes the page type their instances draw from the shown and hidden lists selected for filtering.
/// With no page text, skips placing and matching the regions. If the walk, comparisons, or substring
/// searches exceed their limits, returns an error before taking any page type.
pub(super) fn take_symbol_type(
    doc: &mut Document,
    read: &mut StoryReads<'_>,
    frames: (&Frames, Option<(f64, f64)>),
    names: &HashMap<NodeId, String>,
    [(shown, filter_shown), (hidden, filter_hidden)]: [(&mut TextObjects, bool); 2],
    fonts: &mut SlotFonts<'_>,
    notes: &mut Vec<String>,
) -> Result<SymbolType, String> {
    if !symbols_hold_type(doc) {
        return Ok(SymbolType::default());
    }
    let (regions, size, made) = fill_symbol_type(doc, read, frames, names, fonts, notes)?;
    let (instances, removed) = take_page_type(doc, &regions, [shown, hidden], [filter_shown, filter_hidden])?;
    Ok(SymbolType { size, instances, removed, made })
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

/// Checks whether a page list contains type drawn by instances, allowing at most `MAX_PAIRS`
/// object and region pairs and `MAX_PAIRS` substring searches.
fn page_shares_instance_type(objects: &[Vec<Arc<Node>>], boxes: &[Region], visible_only: bool) -> Result<bool, &'static str> {
    if objects.len().saturating_mul(boxes.len()) > MAX_PAIRS {
        return Err(SYMBOL_TYPE_PLACES);
    }
    if !boxes.is_empty() {
        let mut searches = MAX_PAIRS;
        for object in objects {
            if in_instance_type(object, boxes, visible_only, &mut searches)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Removes page text matching symbol instances at `boxes` from each supplied list and returns the
/// objects removed from the shown list. Returns an error before filtering either list if the
/// object and region pairs or the substring searches across both lists exceed `MAX_PAIRS`.
fn take_instance_type(boxes: &[Region], page: PageType<'_>) -> Result<TextObjects, &'static str> {
    if boxes.is_empty() {
        return Ok(vec![]);
    }
    let count: usize = page.iter().flatten().map(|objects| objects.len()).sum();
    if count.saturating_mul(boxes.len()) > MAX_PAIRS {
        return Err(SYMBOL_TYPE_PLACES);
    }
    let [shown, hidden] = page;
    let mut searches = MAX_PAIRS;
    let mut matches = |list: &Option<&mut TextObjects>, visible_only| {
        list.iter().flat_map(|objects| objects.iter()).map(|o| in_instance_type(o, boxes, visible_only, &mut searches)).collect::<Result<Vec<_>, _>>()
    };
    let mut shown_matches = matches(&shown, true)?.into_iter();
    let mut hidden_matches = matches(&hidden, false)?.into_iter();
    let removed = shown.map_or_else(Vec::new, |objects| objects.extract_if(.., |_| shown_matches.next() == Some(true)).collect());
    if let Some(objects) = hidden {
        objects.retain(|_| hidden_matches.next() != Some(true));
    }
    Ok(removed)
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

/// Is `object` (the page's text object, with the strokes round it) the type of a symbol's
/// instance? At least half of it lies in the region, which contains all its words and runs of
/// non-ASCII characters. When page type has a private-use character, each word piece can match
/// inside a word of the region's type.
/// For type without ASCII words, the region's type must hold its non-whitespace characters as
/// one run. Shown page type matches only regions that show. Among regions that pass these
/// visibility and overlap checks, each shared spelling is compared at most once per page object.
/// Returns an error if a substring search is needed after the search budget runs out.
fn in_instance_type(object: &[Arc<Node>], boxes: &[Region], visible_only: bool, searches: &mut usize) -> Result<bool, &'static str> {
    let Some(r) = super::slots::extent(object) else { return Ok(false) };
    let mut page = Spelling::default();
    for n in object {
        if let NodeKind::Text(t) = &n.kind {
            page.add(&t.plain_text());
        }
    }
    if page.characters.is_empty() {
        return Ok(false);
    }
    let mut checked_spellings = HashSet::new();
    for b in boxes {
        if (!visible_only || b.visible)
            && b.rect.intersect(r).area().max(0.0) >= 0.5 * r.area().max(1e-9)
            && checked_spellings.insert(Arc::as_ptr(&b.spelling))
            && b.spelling.matches(&page, searches)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Symbol};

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
        let mut spelling = Spelling::default();
        spelling.add(text);
        Region { rect, visible: true, spelling: Arc::new(spelling) }
    }

    fn matches_instance_type(object: &[Arc<Node>], boxes: &[Region], visible_only: bool) -> bool {
        let mut searches = MAX_PAIRS;
        in_instance_type(object, boxes, visible_only, &mut searches).unwrap()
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

    /// A hidden instance's type matches hidden page type at its place.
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
            let mut searches = 0;
            assert_eq!(in_instance_type(&object, &boxes, true, &mut searches), Err(SYMBOL_TYPE_PLACES));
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
