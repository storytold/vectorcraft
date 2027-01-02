use std::cell::Cell;
use std::collections::VecDeque;
use std::collections::hash_map::Entry;

use craft::pdf::syntax::object::ObjectIdentifier;
use vectorcraft_doc::cancel;
use vectorcraft_doc::source::Chunks;
use vectorcraft_doc::stroke_geometry::stretched::STROKED_FILL;
use vectorcraft_text::with_deep_stack;

use super::cid::drawn_paths;
use super::layer_clips::clip_layers;
use super::links::{Links, PageRects};
use super::reshaped::KeptFonts;
use super::state::{Builder, OutlinedLines};
use super::turns::{GroupArt, Turns, paint_turns};
use super::{
    Affine, Arc, Artboard, AtomicBool, BlendMode, ColorMode, Colors, Context, CropTo, Document, FillRule, HashMap, HashSet, ImportOptions,
    ImportReport, InterpreterCache, InterpreterSettings, InterpreterWarning, LayerColor, MAX_NESTING, Mutex, Node, NodeKind, Ocgs, Ordering, Paint,
    PdfError, Rect, Scan, Shape, Swatch, all_on, contains, reopen_changes_visibility, scan_page, white_cover,
};
use crate::import_text::keep_file_fonts;

/// Mixed into an image's cache key when it is read white inside an alpha soft mask.
pub(super) const WHITE_KEY: u128 = 0x7717_e000_a1fa;

/// Mixed into an image's cache key when a DeviceCMYK image there takes the output intent's profile.
pub(super) const INTENT_KEY: u128 = 0x1e7e_0c3c_0b5a;

/// Mixed into the cache key of an image's decoded samples when they leave out its mask, which is then the
/// opacity mask of the image.
pub(super) const MASK_APART_KEY: u128 = 0x50f7_3a5c_00a9;

/// Mixed into an image's cache key for the grayscale image of its alpha.
pub(super) const ALPHA_KEY: u128 = 0x5_3a5c;

/// The name of the paths text imports as.
pub(super) const TEXT_OUTLINES: &str = "<Text Outlines>";

/// The name of the paths the lines round text import as, where no stroke of one weight draws them.
pub(super) const TEXT_LINE_OUTLINES: &str = "<Text Stroke Outlines>";

/// A page whose overprint (ISO 32000-1 §8.6.7) is left out rather than given to the wrong objects.
pub(super) const OVERPRINT_UNREAD: &str = "the overprint of a page's objects couldn't be read: they knock out";

/// The document overprints as overprint mode 1 does.
pub(super) const OVERPRINT_ZERO_MODE: &str =
    "overprint in the mode where a process colour's zero tints knock out (/OPM 0) is imported as overprint, where they don't";

/// The deepest soft masks, patterns and type 3 glyphs are read within each other.
pub(super) const MAX_NESTED: u32 = 8;

/// About the memory an object of an import takes with its path, in bytes.
pub(super) const OBJECT_MEMORY: u64 = 1 << 10;

/// About the memory a path element of the outline of a line takes, in bytes.
pub(super) const OUTLINE_MEMORY: u64 = 64;

/// The most objects one import makes for each chunk of the file ([`Chunks::of_art`]): its paths, images
/// and their opacity masks, lines of type, and the copies of mask art each masked object takes. It is
/// half of what a saved document of one chunk may hold to open again
/// ([`vectorcraft_doc::node::MAX_READ_NODES`]: 4M, 512K in the web build), leaving room for the
/// groups, clips and layers around them. A page of a million short paths still comes in whole, as an
/// SVG or CAD drawing of two million objects does. What it stops is a small file drawing one form
/// over and over, which neither the scan's operator limit nor the interpreter's budgets bound
/// (#3569: 1 KB drawing 25 squares 32,000 times took 877 MB, about 1 KB an object, so this is
/// about 2 GB). A long path drawn, or a long clip round art, counts as more objects
/// ([`Builder::charge`]). The objects made only to mask objects that overlap one by one are not among
/// them: they are a quarter as many at most ([`Builder::split_objects_left`]).
const MAX_OBJECTS: usize = vectorcraft_doc::node::MAX_READ_NODES / 2;

/// Warning: the import reached [`MAX_OBJECTS`].
pub(crate) const TOO_MANY_OBJECTS: &str = "the file draws more objects than can be imported: the rest were left out";

/// Warning: [`MAX_OBJECTS`] left no room for the clip group of a clip larger than the artboard.
pub(crate) const CLIPS_LEFT_OUT: &str =
    "the file draws more objects than can be imported: art cut by a clipping path larger than its artboard opened unclipped";

/// Warning: a group that can't be split by layer holds art on a layer that doesn't print and other
/// art.
pub(crate) const WITHHELD_ART_PRINTS: &str =
    "some art on a layer that doesn't print is in one group with other art, so the whole group went to that art's layer, which prints";

/// Warning: a group that can't be split by layer holds art of a hidden layer and other art.
pub(crate) const HIDDEN_ART_MOVED: &str =
    "some art of a hidden layer is in one group with other art, so it went to that art's layer as a hidden object";

/// Warning: hidden layers opened without their art, which showing them for the import would have changed.
pub(super) const HIDDEN_LAYERS_LEFT_OUT: &str = "the original PDF layer visibility was kept and the art of hidden layers was left out";

/// Warning: hidden layers opened without their art, as the file couldn't be read with them shown.
pub(super) const HIDDEN_LAYERS_UNREAD: &str = "the art of hidden layers couldn't be read and was left out";

/// Warning: no room was left for a copy of a clipping path on the art of each layer it cuts
/// ([`Builder::pop_clip`]).
pub(super) const LAYERS_CLIPPED_TOGETHER: &str = "the file cuts the art of several layers with too many clipping paths, or too long ones, \
     to clip the art of each layer alone: some of it opened on another layer, and some art of hidden layers opened unclipped";

/// Warning: [`MAX_KEPT_LENGTH`] parted see-through glyphs that text knockout keeps one element.
pub(super) const GLYPHS_PARTED: &str =
    "some see-through text kept as outlines was too long to stay one object: its glyphs may show through each other where they overlap";

/// Warning: type filled and stroked with text knockout off stayed type though the strokes of its glyphs
/// overlap other glyphs ([`super::builder`]).
pub(super) const STROKES_KNOCK_OUT: &str = "some see-through text that is filled and stroked has text knockout turned off: \
     where only the stroke of a letter reaches another letter, the two do not show through each other as in the file";

/// Warning: strokes that the replacement text of their glyphs can't show ([`super::builder`]) are over
/// later letters that cover them in the file.
pub(super) const SPAN_OUTLINES_OVER_LETTERS: &str = "some text with replacement text has strokes that the text can't show: \
     they come in as outlines over all of it, also over later letters that cover them in the file";

/// Warning: a see-through glyph of text with replacement text is over one of its text object at the same
/// place, which it replaces in the file, and the two could not go in one knockout group
/// ([`super::builder`]).
pub(crate) const SPAN_LETTERS_SHOW_BELOW: &str = "some see-through letters of text with replacement text are drawn over letters at the same place: \
     they show the letters below them, which they replace in the file";

/// Warning: the import's objects and memory left no room for the knockout group of type and see-through type
/// over it, such as a stroke over its fill, that replaces it in the file ([`crate::import_lines`]).
pub(crate) const TYPE_STROKES_SHOW_FILLS: &str = "the file draws more objects than can be imported: \
     some see-through type shows the type below it, which it replaces in the file";

/// Warning: where glyphs in text with replacement text overlap, their strokes at another opacity than the
/// fills are over the fills of all of them, and strokes show through each other between type objects only
/// ([`super::builder`]).
pub(crate) const SPAN_STROKES_OVER_FILLS: &str = "some text with replacement text has strokes at another opacity than its fills: \
     where its letters overlap, the strokes are over the fills of all of them, \
     and they show through each other only where they are on different type objects";

/// Warning: a span with replacement text has more glyphs, or keeps more for them, than wait for its end to
/// divide the text over its lines ([`super::actual_text`]). Lines in a font kept with the document come in as
/// outlines and aren't left out.
pub(crate) const SPAN_TEXT_ON_FIRST_LINES: &str = "some text with replacement text is too long to divide over its lines: \
     its first lines have all of the text, and lines after them were left out";

/// Warning: the objects of a see-through group over other art of its knockout group became elements of
/// that group.
pub(super) const GROUP_TAKEN_APART: &str = "a see-through group that hides the art below it in a knockout group was taken apart: \
     its objects hide each other where they overlap";

/// Warning: a knockout group with a blend mode, in which an image mask leaves part of an earlier object,
/// became elements of the knockout group round it, over art of that one.
pub(crate) const GROUP_BLENDS_APART: &str = "a group with a blend mode that hides the art below it in a knockout group was taken apart: \
     where a mask mixes its objects, each blends on its own instead of their mix";

/// Warning: a group with an opacity, a blend mode or a soft mask of its own, whose see-through objects,
/// or the fill and stroke of one, overlap, is over other art of its knockout group.
pub(crate) const GROUP_SHOWS_BELOW: &str = "a group in a knockout group holds see-through art that overlaps: \
     the art below the group, which it should hide, may show through it";

/// Warning: an object or a group with a soft mask stays inside a form with a transparency of its own, over
/// other art of their knockout group.
pub(crate) const MASKS_SHOW_BELOW: &str = "art with a soft mask stays in a form with reduced opacity, a soft mask, a blend mode or isolation \
     of its own in a knockout group, and can't take it from the form: the art below, which it should hide, may show through it";

/// Warning: [`MAX_OBJECTS`] left no room for the group of an element of a knockout group that a color key,
/// an explicit mask or an image mask bounds.
pub(crate) const MASK_HIDES_BELOW: &str = "the file draws more objects than can be imported: \
     in a knockout group, the art under the clear parts of some images and image masks is hidden";

/// Warning: [`MAX_OBJECTS`] left no room for the group of an element of a knockout group whose opacity or soft
/// mask is part of its shape.
pub(super) const SHAPE_HIDES_BELOW: &str = "the file draws more objects than can be imported: \
     in a knockout group, some see-through art hides all of the art below it, some of which it should show";

/// Warning: the limits of an import left no room for a copy of a soft mask on each of two objects that
/// overlap.
pub(super) const MASK_SHARED: &str = "the file draws too many objects through soft masks, or too long ones, to mask each one alone: \
     some that overlap hide each other where they are see-through";

/// [`MAX_OBJECTS`], lowered by tests that need an import past it.
#[cfg(not(test))]
pub(super) fn max_objects() -> usize {
    MAX_OBJECTS
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_OBJECTS: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_OBJECTS) };
}

#[cfg(test)]
pub(super) fn max_objects() -> usize {
    TEST_MAX_OBJECTS.with(std::cell::Cell::get)
}

/// The longest the outlines of the glyphs kept until they are written are together, in path elements
/// (about 230 MB): past it they are written, and the glyphs after them are kept anew. A glyph of
/// type has about 30, so this is some 140,000 glyphs with nothing else drawn between them.
const MAX_KEPT_LENGTH: usize = 1 << 22;

/// [`MAX_KEPT_LENGTH`], lowered by tests that need glyphs past it.
#[cfg(not(test))]
pub(super) fn max_kept_length() -> usize {
    MAX_KEPT_LENGTH
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_MAX_KEPT_LENGTH: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_KEPT_LENGTH) };
}

#[cfg(test)]
pub(super) fn max_kept_length() -> usize {
    TEST_MAX_KEPT_LENGTH.with(std::cell::Cell::get)
}

/// The step name an import of more than one page reports through
/// [`vectorcraft_doc::cancel::progress`]: `(pages read, pages picked)`. When the pages are read a
/// second time, these steps end one page short and [`PAGE_AGAIN_STEP`] goes on from there.
pub const PAGE_STEP: &str = "pdf page";

/// The step name of the second reading of the pages, which a file with type in its own fonts may
/// need. With `i` of `n` pages read again it reports `n * (n - 1) + i` of `n * n`: both the count and
/// its share of the total go on from the last [`PAGE_STEP`]. [`pages_read_again`] gives the pages.
pub const PAGE_AGAIN_STEP: &str = "pdf page, second reading";

/// `(pages read again, pages picked)` for the counts of a [`PAGE_AGAIN_STEP`].
pub fn pages_read_again(done: u64, total: u64) -> (u64, u64) {
    let pages = total.isqrt();
    (done.saturating_sub(pages.saturating_mul(pages.saturating_sub(1))).min(pages), pages)
}

thread_local! {
    static IMPORTING: Cell<bool> = const { Cell::new(false) };
}

/// Marks the thread as importing until the work returns or unwinds.
struct Importing(bool);

impl Importing {
    fn enter() -> Self {
        Self(IMPORTING.replace(true))
    }
}

impl Drop for Importing {
    fn drop(&mut self) {
        IMPORTING.set(self.0);
    }
}

/// Run `read` on a deep stack ([`with_deep_stack`]) with the calling thread and the worker marked
/// as importing. An import that starts while another one is under way keeps the cancel token and
/// reports no steps, so only the pages of the outermost file are counted.
fn import_on_deep_stack(read: impl Fn() -> Result<ImportReport, PdfError> + Sync) -> Result<ImportReport, PdfError> {
    cancel::check().map_err(|_| PdfError::Cancelled)?;
    let importing = Importing::enter();
    let run = || {
        with_deep_stack(|| {
            let _importing = Importing::enter();
            read()
        })
    };
    let result = if importing.0 { cancel::quiet(run) } else { run() };
    cancel::check().map_err(|_| PdfError::Cancelled)?;
    result
}

/// Reports `done` of `total` pages read as [`PAGE_STEP`] when there is more than one page.
/// Returns `Err(Cancelled)` if the import is cancelled before or during the report.
/// Opening a PDF's pages as links takes the same steps.
pub fn page_step(done: usize, total: usize) -> Result<(), PdfError> {
    let importing = Importing::enter();
    PageSteps { pages: if importing.0 { 0 } else { total }, again: false }.report(done)
}

/// The steps that one reading of `pages` pages reports, the second one when `again`.
#[derive(Clone, Copy)]
struct PageSteps {
    pages: usize,
    again: bool,
}

impl PageSteps {
    /// Reports `read` pages read, when there is more than one page.
    fn report(self, read: usize) -> Result<(), PdfError> {
        cancel::check().map_err(|_| PdfError::Cancelled)?;
        if self.pages > 1 {
            let (read, pages) = (read as u64, self.pages as u64);
            if self.again {
                let first = pages.saturating_mul(pages - 1);
                cancel::progress(first.saturating_add(read), pages.saturating_mul(pages), PAGE_AGAIN_STEP);
            } else {
                cancel::progress(read, pages, PAGE_STEP);
            }
            cancel::check().map_err(|_| PdfError::Cancelled)?;
        }
        Ok(())
    }

    /// Reports the `read` pages before the one that starts.
    fn start_page(self, read: usize) -> Result<(), PdfError> {
        // Each reading reports zero before its first page, which still checks cancellation.
        if read == 0 { cancel::check().map_err(|_| PdfError::Cancelled) } else { self.report(read) }
    }
}

/// Stands for the group of art whose group couldn't be told (see [`Builder::unsure`]): it goes
/// to a hidden, non-printing layer of its page.
pub(super) const UNSORTED: usize = usize::MAX;

/// Import a PDF (or PDF-compatible `.ai`) with default options.
pub fn import(bytes: &[u8]) -> Result<Document, PdfError> {
    import_with_report(bytes, &ImportOptions::default()).map(|r| r.document)
}

/// A layer of the imported document, in paint order.
pub(super) enum Slot {
    /// A page's art outside optional content groups.
    Page(Box<Node>),
    /// An optional content group (index into [`Ocgs::list`]).
    Group(usize),
}

/// What each group's layer holds, in paint order: its sublayers (their groups) and, where its
/// own group is listed, the next run of its art.
pub(super) type Nesting = HashMap<usize, Vec<usize>>;

/// Group `g` paints (its first art): note where its art goes in its layer, and where that layer
/// goes when it is new: in its parent's layer (placed the same way) or, for a top-level group, in
/// `slots`.
fn place_group(g: usize, ocgs: &Ocgs, slots: &mut Vec<Slot>, nesting: &mut Nesting) {
    let placed = nesting.contains_key(&g);
    nesting.entry(g).or_default().push(g);
    if placed {
        return;
    }
    let mut child = g;
    // Each parent is placed before its sublayers, so the chain ends (within the nesting depth).
    for _ in 0..=MAX_NESTING {
        let Some(parent) = ocgs.list.get(child).and_then(|o| o.parent) else { break };
        let placed = nesting.contains_key(&parent);
        nesting.entry(parent).or_default().push(child);
        if placed {
            return;
        }
        child = parent;
    }
    slots.push(Slot::Group(child));
}

/// Add empty layers for groups that have no layer of their own or a copy. Insert each empty top-level
/// layer below the next placed group in `order`, or at the end if none follows. Placed layers keep their
/// positions among the page layers. Fill in empty sublayers with [`nest_marked_groups`].
fn with_empty_groups(slots: Vec<Slot>, order: &[usize], sublayers: &Sublayers, ocgs: &Ocgs, nesting: &mut Nesting) -> Vec<Slot> {
    // The first layer of each group: its own comes before the copies.
    let mut layers = HashMap::new();
    for g in (0..ocgs.list.len()).filter(|g| nesting.contains_key(g)) {
        layers.entry(ocgs.group_of_layer(g)).or_insert(g);
    }
    let has_layer: HashSet<usize> = layers.keys().copied().collect();
    nest_marked_groups(sublayers, layers, ocgs, nesting);
    let with_art: HashSet<usize> = slots.iter().filter_map(|s| if let Slot::Group(g) = s { Some(*g) } else { None }).collect();
    let mut below: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut empty = vec![];
    let mut added = HashSet::new();
    for &g in order {
        if with_art.contains(&g) {
            below.insert(g, std::mem::take(&mut empty));
            continue;
        }
        let nested = nesting.contains_key(&g);
        // A copy has the print state of the content it was marked in: an empty layer is the group's own.
        let own = if nested { g } else { top_group(ocgs.group_of_layer(g), ocgs) };
        if (nested || !has_layer.contains(&own)) && added.insert(own) {
            empty.push(own);
        }
    }
    let mut all = Vec::with_capacity(slots.len());
    for slot in slots {
        if let Slot::Group(g) = &slot {
            all.extend(below.remove(g).into_iter().flatten().map(Slot::Group));
        }
        all.push(slot);
    }
    all.extend(empty.into_iter().map(Slot::Group));
    all
}

/// The groups that the pages mark, or that have a marked one listed under them, by the group they are
/// listed under: bottom first, and as a set.
type Sublayers = HashMap<usize, (Vec<usize>, HashSet<usize>)>;

/// Create empty sublayers for groups that have no layer, including ancestors the pages mark through
/// their descendants. Visit parents before their children and use the first layer of each parent.
/// Place each empty sublayer below the next group in mark order that has a layer there, its own or that of
/// a group listed under it, or at the end of the parent's contents if none follows.
fn nest_marked_groups(sublayers: &Sublayers, mut layers: HashMap<usize, usize>, ocgs: &Ocgs, nesting: &mut Nesting) {
    // Each group comes after the one it is listed under.
    let mut parents: Vec<usize> = sublayers.keys().copied().filter(|&g| ocgs.list.get(g).is_some_and(|o| o.parent.is_none())).collect();
    while let Some(parent) = parents.pop() {
        let Some((order, _)) = sublayers.get(&parent) else { continue };
        // A top-level group without a layer is in the stacking order ([`marked_groups`]).
        let layer = *layers.entry(parent).or_insert(parent);
        let held = nesting.remove(&layer).unwrap_or_default();
        // The first layer there of each group, a copy too, or of one listed under it.
        let mut first = HashMap::new();
        for (at, &c) in held.iter().enumerate() {
            let mut group = Some(ocgs.group_of_layer(c));
            for _ in 0..=MAX_NESTING {
                let Some(g) = group.filter(|&g| g != parent) else { break };
                first.entry(g).or_insert(at);
                group = ocgs.list.get(g).and_then(|o| o.parent);
            }
        }
        // The groups without a layer, each with the place in `held` it goes right below.
        let mut made = vec![];
        let mut above = held.len();
        for &g in order.iter().rev() {
            if let Entry::Vacant(own) = layers.entry(g) {
                own.insert(g);
                nesting.insert(g, vec![]);
                made.push((above, g));
            }
            above = first.get(&g).copied().unwrap_or(above);
        }
        made.reverse();
        made.sort_by_key(|&(at, _)| at);
        let mut made = made.into_iter().peekable();
        let mut all = Vec::with_capacity(held.len() + made.len());
        for (at, c) in held.into_iter().enumerate() {
            all.extend(std::iter::from_fn(|| made.next_if(|&(below, _)| below == at)).map(|(_, g)| g));
            all.push(c);
        }
        all.extend(made.map(|(_, g)| g));
        nesting.insert(layer, all);
        parents.extend(order);
    }
}

/// Merge the groups that a page marks, its empty ones too, into `sublayers`: those listed under the same
/// group in the order it first marks each, or one listed under it.
fn merge_sublayers(scan: &Scan<'_>, ocgs: &Ocgs, sublayers: &mut Sublayers) {
    let mut page: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut seen = HashSet::new();
    for layer in scan.tags.iter().filter_map(|&(_, layer)| layer) {
        let mut group = ocgs.group_of_layer(layer);
        // The groups round one that was seen were seen with it.
        while seen.insert(group) {
            let Some(parent) = ocgs.list.get(group).and_then(|o| o.parent) else { break };
            page.entry(parent).or_default().push(group);
            group = parent;
        }
    }
    for (parent, marked) in page {
        let (order, known) = sublayers.entry(parent).or_default();
        merge_order(order, known, &marked);
    }
}

/// The top-level group that group `g` is listed under (`g` itself when it isn't a sublayer).
fn top_group(g: usize, ocgs: &Ocgs) -> usize {
    let mut top = g;
    for _ in 0..=MAX_NESTING {
        match ocgs.list.get(top).and_then(|o| o.parent) {
            Some(parent) => top = parent,
            None => break,
        }
    }
    top
}

/// Order top-level groups by their first page mark. Place an unmarked ancestor's top group just
/// before the top group of the layer that skipped it.
fn marked_groups(scan: &Scan<'_>, ocgs: &Ocgs) -> Vec<usize> {
    let mut layers = HashSet::new();
    let mut tops = HashSet::new();
    let mut marked = Vec::new();
    let mut before = HashMap::<usize, Vec<usize>>::new();
    for g in scan.tags.iter().filter_map(|&(_, g)| g).filter(|&g| layers.insert(g)) {
        let top = top_group(g, ocgs);
        if tops.insert(top) {
            marked.push(top);
        }
        for &ancestor in ocgs.left_out(g) {
            before.entry(top).or_default().push(top_group(ancestor, ocgs));
        }
    }
    let mut order = Vec::new();
    for top in marked {
        for ancestor in before.remove(&top).into_iter().flatten() {
            if tops.insert(ancestor) {
                order.push(ancestor);
            }
        }
        order.push(top);
    }
    order
}

/// Merge the groups a page marks (`page`, in the order it first marks each, its empty
/// ones too) into the stacking order of the pages before (`order`, bottom first; `known`: its
/// groups). A group new to it goes right below the first group the page marks after it that it
/// has: a layer whose art starts on a later page keeps its place among the others (#508).
fn merge_order(order: &mut Vec<usize>, known: &mut HashSet<usize>, page: &[usize]) {
    let mut above = None;
    for &g in page.iter().rev() {
        if known.insert(g) {
            let at = above.and_then(|a| order.iter().position(|&x| x == a)).unwrap_or(order.len());
            order.insert(at, g);
        }
        above = Some(g);
    }
}

/// The layer of group `g`, in `color`: its art and sublayers, cut by its clipping path in `clips` when
/// it has one there. `None` for a group that isn't read.
fn group_layer(
    b: &mut Builder<'_>,
    g: usize,
    ocgs: &Ocgs,
    nesting: &Nesting,
    art: &mut GroupArt,
    clips: &mut HashMap<usize, Node>,
    color: LayerColor,
) -> Option<Node> {
    let ocg = ocgs.list.get(g)?;
    let mut l = Node::layer(b.id(), &ocg.name, color);
    (l.visible, l.locked) = (ocg.on, ocg.locked);
    let clipping_path = clips.remove(&g);
    let clips_art = clipping_path.is_some();
    let mut children: Vec<Arc<Node>> = clipping_path.into_iter().map(Arc::new).collect();
    for &c in nesting.get(&g).into_iter().flatten() {
        if c == g {
            children.extend(art.get_mut(&g).and_then(VecDeque::pop_front).unwrap_or_default());
        } else if let Some(sub) = group_layer(b, c, ocgs, nesting, art, clips, color) {
            children.push(Arc::new(sub));
        }
    }
    if let NodeKind::Layer { children: c, printable, clip, .. } = &mut l.kind {
        *c = children;
        *printable = ocg.print;
        *clip = clips_art;
    }
    Some(l)
}

/// How far round the artboard of a `.ai` page its art is drawn, in points: farther than an
/// artboard's own art reaches, and less than the ±32767 box a form with no extent of its own has,
/// so that box covers the whole view and clips nothing.
pub(super) const AI_VIEW: f64 = 16_384.0;

/// The note on a file carrying an editor's private data (#472): its PDF part, the one read, holds
/// only the art on its artboards (art on the pasteboard is in the private data alone).
pub const OFF_ARTBOARD_NOTE: &str =
    "only the PDF-compatible part of this file was read: art outside its artboards is kept in the editor's private data alone, so it doesn't open";

/// Warning: art reaching past the page box was clipped to it.
pub const PAST_PAGE_NOTE: &str = "art reaching past the page was clipped to it, as PDF viewers show it";

/// How far past its page box, in points, a page's art may reach and still import unclipped.
pub const PAGE_EDGE_TOLERANCE: f64 = 0.01;

/// Warning: glyphs were kept as outlines rather than read as type.
pub const OUTLINED_TEXT_NOTE: &str = "text was converted to outlines";

/// Warning: text drawn invisibly (text rendering mode 3, as a scanned page's OCR layer is) that
/// can't come in as type (text read as outlines, or a Type 3 font) was left out: as outlines it
/// would draw nothing (#2675).
pub const INVISIBLE_TEXT_NOTE: &str = "invisible text (such as a scanned page's searchable OCR layer) that couldn't be read as type was left out";

/// Warning: glyphs that differ from the installed font of their name were kept as outlines.
pub const UNMATCHED_GLYPHS_NOTE: &str = "text whose glyphs differ from the installed font of the same name was kept as outlines";

/// Warning: type in a script whose letters reorder and join (Indic scripts) that, set again from
/// its characters, wouldn't draw the glyphs where the file drew them was kept as outlines (#5235).
pub const RESHAPED_TEXT_NOTE: &str =
    "text that would not look as it does in the file if set as type (a script whose letters join) was kept as outlines";

/// Warning: type in a font the file carries that draws a character with a different glyph than
/// the rest of the file does in that font (an alternate letter) was kept as outlines: the font kept
/// with the document has one glyph per character ([`crate::import_fonts`]).
pub const CONFLICTING_GLYPHS_NOTE: &str =
    "text that uses a different glyph for a character than the rest of its font (such as an alternate letter) was kept as outlines";

/// Warning: see-through, blended or masked type whose glyphs overlap and show through each other (text
/// knockout off, or glyphs of two text objects, ISO 32000-1, 9.3.8) was kept as outlines: one type object
/// draws its glyphs as one.
pub const OVERLAPPING_GLYPHS_NOTE: &str = "text whose overlapping letters show through each other was kept as outlines";

/// [`OVERLAPPING_GLYPHS_NOTE`] where the steps to tell whether the glyphs overlap ran out
/// ([`super::overlap`]).
pub(super) const UNTOLD_OVERLAPS_NOTE: &str = "text too complex to tell whether its overlapping letters show through each other was kept as outlines";

/// The end of the warning that glyphs whose characters the file doesn't name were kept as
/// outlines, after "text in" and the font's name.
pub const UNNAMED_CHARACTERS_NOTE: &str = "whose characters the file doesn't name (U+FFFD) was kept as outlines";

/// Is `note` one of the warnings that glyphs were kept as outlines ([`OUTLINED_TEXT_NOTE`],
/// [`UNMATCHED_GLYPHS_NOTE`], [`RESHAPED_TEXT_NOTE`], [`CONFLICTING_GLYPHS_NOTE`],
/// [`OVERLAPPING_GLYPHS_NOTE`], [`UNNAMED_CHARACTERS_NOTE`])?
pub fn is_outlines_note(note: &str) -> bool {
    note == OUTLINED_TEXT_NOTE
        || note == UNMATCHED_GLYPHS_NOTE
        || note == RESHAPED_TEXT_NOTE
        || note == CONFLICTING_GLYPHS_NOTE
        || note == OVERLAPPING_GLYPHS_NOTE
        || note == UNTOLD_OVERLAPS_NOTE
        || note.starts_with("text in ") && note.ends_with(UNNAMED_CHARACTERS_NOTE)
}

/// Warning: a color that mixes several inks can't link to one swatch, so it was imported as RGB.
pub const MIXED_INKS_NOTE: &str = "colours mixing several inks (DeviceN) were imported as RGB";

/// Warning: a gradient's inks change between its stops in a way that no stop holds.
pub const STOP_INKS_NOTE: &str = "gradients that mix several inks (DeviceN) between their stops were imported with the inks of the stops only";

/// Is `note` one of the warnings that colors mixing several inks lost some of them
/// ([`MIXED_INKS_NOTE`], [`STOP_INKS_NOTE`])?
pub fn is_inks_note(note: &str) -> bool {
    note == MIXED_INKS_NOTE || note == STOP_INKS_NOTE
}

/// Is `n` glyphs kept as outlines (a path the import names `<Text Outlines>`), or the outline of
/// their line ([`is_glyph_line_outlines`])?
pub fn is_glyph_outlines(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. }) && (n.name.as_deref() == Some(TEXT_OUTLINES) || is_glyph_line_outlines(n))
}

/// Is `n` the outline of the line round glyphs kept as outlines, filled in place of a stroke (a path
/// the import names `<Text Stroke Outlines>`)?
pub fn is_glyph_line_outlines(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. }) && n.name.as_deref() == Some(TEXT_LINE_OUTLINES)
}

/// Does `doc` hold glyphs kept as outlines ([`is_glyph_outlines`])?
pub fn holds_outlines(doc: &Document) -> bool {
    let mut any = false;
    doc.walk(|n| any |= is_glyph_outlines(n));
    any
}

/// Import a PDF, returning the document plus warnings about content that was approximated or skipped.
pub fn import_with_report(bytes: &[u8], opts: &ImportOptions) -> Result<ImportReport, PdfError> {
    // The interpreter draws forms, patterns, glyphs and masks inside one another by recursion, in
    // large stack frames: it caps that (50 deep), and gets room for the cap whatever thread asks.
    import_on_deep_stack(|| read(bytes, opts))
}

/// [`import_with_report`] of `opened`, the PDF `bytes` already read and checked
/// ([`crate::open_pdf`] with `opts`' password), so the file isn't read again.
pub fn import_opened(bytes: &[u8], opened: &crate::Opened, opts: &ImportOptions) -> Result<ImportReport, PdfError> {
    import_on_deep_stack(|| read_opened(bytes, opts, &crate::pages::open_options(bytes.len()), &opened.pdf))
}

/// [`import_with_report`] on the thread that asks.
pub(crate) fn read(bytes: &[u8], opts: &ImportOptions) -> Result<ImportReport, PdfError> {
    read_with_reader_options(bytes, opts, &crate::pages::open_options(bytes.len()))
}

#[cfg(test)]
pub(crate) fn import_with_reader_options(bytes: &[u8], opts: &ImportOptions, reader: &craft::pdf::OpenOptions) -> Result<ImportReport, PdfError> {
    import_on_deep_stack(|| read_with_reader_options(bytes, opts, reader))
}

fn read_with_reader_options(bytes: &[u8], opts: &ImportOptions, reader: &craft::pdf::OpenOptions) -> Result<ImportReport, PdfError> {
    let original = crate::pages::open_with_options(bytes, opts.password.as_deref(), reader)?;
    read_opened(bytes, opts, reader, &original)
}

/// How many times each buffer's pages have been imported, by its address (tests).
#[cfg(any(test, feature = "read-count"))]
static IMPORTS: std::sync::Mutex<std::collections::BTreeMap<usize, usize>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Adds an import of the pages of `bytes` (tests).
#[cfg(any(test, feature = "read-count"))]
fn note_import(bytes: &[u8]) {
    if let Ok(mut imports) = IMPORTS.lock() {
        let n = imports.entry(bytes.as_ptr() as usize).or_default();
        *n = n.saturating_add(1);
    }
}

/// How many times the pages of `bytes`, at its address, have been imported on any thread (tests).
#[cfg(any(test, feature = "read-count"))]
pub fn imports_of(bytes: &[u8]) -> usize {
    IMPORTS.lock().ok().and_then(|i| i.get(&(bytes.as_ptr() as usize)).copied()).unwrap_or(0)
}

/// The work the imports of each buffer took, by its address (tests): the function evaluations of
/// its function-based shadings, and the bytes of form content its pages' scans walked.
#[cfg(any(test, feature = "read-count"))]
static WORK: std::sync::Mutex<std::collections::BTreeMap<usize, (usize, usize)>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Adds `evaluations` and `form_content` to the work of the imports of `bytes` (tests).
#[cfg(any(test, feature = "read-count"))]
fn note_work(bytes: &[u8], evaluations: usize, form_content: usize) {
    if let Ok(mut work) = WORK.lock() {
        let (e, f) = work.entry(bytes.as_ptr() as usize).or_default();
        (*e, *f) = (e.saturating_add(evaluations), f.saturating_add(form_content));
    }
}

/// How many function evaluations the function-based shadings of `bytes`, at its address, have
/// taken in its imports on any thread (tests).
#[cfg(any(test, feature = "read-count"))]
pub fn function_evaluations_of(bytes: &[u8]) -> usize {
    WORK.lock().ok().and_then(|w| w.get(&(bytes.as_ptr() as usize)).map(|w| w.0)).unwrap_or(0)
}

/// How many bytes of form content the pages of `bytes`, at its address, have walked in its imports
/// on any thread, up to [`crate::import_scan::form_content_limit`] a page (tests).
#[cfg(any(test, feature = "read-count"))]
pub fn form_content_of(bytes: &[u8]) -> usize {
    WORK.lock().ok().and_then(|w| w.get(&(bytes.as_ptr() as usize)).map(|w| w.1)).unwrap_or(0)
}

#[cfg(test)]
thread_local! {
    /// The pages [`reopen_with_groups_on`] walked on this thread.
    pub(crate) static VISIBILITY_READS: Cell<usize> = const { Cell::new(0) };
}

/// The notes on colors that mix several inks, in solid paint or at or between gradient stops.
fn warn_mixed_inks(b: &mut Builder) {
    if b.colors.mixed {
        b.warn(MIXED_INKS_NOTE);
    }
    if b.colors.lost_tints {
        b.warn(STOP_INKS_NOTE);
    }
}

/// Warns when the import could have missed a form or could not draw a form it found.
fn warn_lost_forms(b: &mut Builder) {
    if b.forms.is_cut_short() || b.lines.values().any(|line| line.lost_forms) {
        b.warn(crate::import_forms::LOST_FORMS_NOTE);
    }
}

/// The notes on the fonts the file draws with that aren't available: type in a font the file
/// carries keeps its look until it is edited; the rest shows in the fallback font, or in the closest
/// style of its family when only the style isn't available.
fn warn_missing_fonts(b: &mut Builder, doc: &Document) {
    let mut bound = std::collections::HashSet::new();
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            for font in t.file_fonts_in_use() {
                if t.file_fonts.as_ref().and_then(|fonts| fonts.face(&font.key)).is_some() {
                    bound.insert(font.family.clone());
                }
            }
        }
    });
    // The families are those the pages draw with, type that came in as outlines included. The styles
    // are those of the document's type.
    let (carried, missing): (Vec<String>, Vec<String>) = std::mem::take(&mut b.missing_fonts).into_iter().partition(|family| bound.contains(family));
    let fonts = vectorcraft_text::UnavailableFonts { carried, missing, ..vectorcraft_text::FontDb::global().unavailable_fonts(doc) };
    for note in fonts.notes() {
        b.warn(&note);
    }
}

/// The widest bleed of `pages` on each side (`[top, bottom, left, right]`, see [`crate::pages::bleed`]).
fn widest_bleed<'p, 'd: 'p>(pages: impl Iterator<Item = &'p craft::pdf::syntax::page::Page<'d>>) -> [f64; 4] {
    pages.fold([0.0; 4], |widest, page| {
        let bleed = crate::pages::bleed(page);
        std::array::from_fn(|i| widest[i].max(bleed[i]))
    })
}

/// Returns cancellation in place of a page error if the token is raised during the read.
fn page_read_result<T>(result: Result<T, PdfError>) -> Result<T, PdfError> {
    result.or_else(|error| {
        cancel::check().map_err(|_| PdfError::Cancelled)?;
        Err(error)
    })
}

/// The document a PDF is read into, with no artboards and layers yet.
fn blank_document(opts: &ImportOptions) -> Document {
    let mut doc = Document::new(1.0, 1.0);
    doc.title = "Imported PDF".into();
    doc.artboards.clear();
    doc.layers.clear();
    if !opts.default_swatches {
        doc.swatches.clear();
        doc.swatch_groups.clear();
    }
    doc
}

/// Makes `doc` a CMYK document, with the CMYK default swatches when `opts` has it take the defaults.
fn make_cmyk(doc: &mut Document, opts: &ImportOptions) {
    doc.color_mode = ColorMode::Cmyk;
    if opts.default_swatches {
        let (swatches, groups) = vectorcraft_color::default_swatches(ColorMode::Cmyk.model());
        (doc.swatches, doc.swatch_groups) = (swatches.into(), groups.into());
    }
}

/// [`read_with_reader_options`] of `original`, the PDF `bytes` read with `reader`.
fn read_opened(
    bytes: &[u8],
    opts: &ImportOptions,
    reader: &craft::pdf::OpenOptions,
    original: &craft::pdf::syntax::Pdf,
) -> Result<ImportReport, PdfError> {
    let mut groups = None;
    let mut reading = read_pages(bytes, opts, reader, original, &mut groups, None)?;
    loop {
        reading = match reading {
            Reading::Done(report) => return Ok(*report),
            Reading::Again(retry) => read_pages(bytes, opts, reader, original, &mut groups, Some(*retry))?,
        };
    }
}

/// The layer information the first reading supplies to the second.
struct LayerGroups {
    /// The art of a group goes to its own layer.
    route: bool,
    /// See [`Builder::unsure`].
    unsure: bool,
    /// What [`reopen_with_groups_on`] gives: the copy with every group on, whether there is one and
    /// the notes for the report.
    turned_on: Option<craft::pdf::syntax::Pdf>,
    all_on: bool,
    notes: Vec<String>,
    /// Groups the visibility walk adds, in list order.
    added_ids: Vec<ObjectIdentifier>,
}

impl LayerGroups {
    fn read(
        bytes: &[u8],
        opts: &ImportOptions,
        reader: &craft::pdf::OpenOptions,
        original: &craft::pdf::syntax::Pdf,
        picked: &[usize],
    ) -> Result<(Self, Ocgs), PdfError> {
        let mut ocgs = Ocgs::read(original);
        let route = opts.layers && !ocgs.list.is_empty();
        let catalog_len = ocgs.list.len();
        let (turned_on, all_on, notes) = reopen_with_groups_on(bytes, opts, reader, original, picked, &mut ocgs, route)?;
        let added_ids = ocgs.added_ids(catalog_len);
        // The art of a group that is off (drawn as `all_on` turned it on) or doesn't print mustn't
        // show or print on its page's layer.
        let unsure = route && ocgs.list.iter().any(|g| (all_on && !g.on) || !g.print);
        Ok((Self { route, unsure, turned_on, all_on, notes, added_ids }, ocgs))
    }

    /// Restores the groups for a second reading.
    fn retry(self, original: &craft::pdf::syntax::Pdf) -> (Self, Ocgs) {
        let mut ocgs = Ocgs::read(original);
        ocgs.note_ids(original, &self.added_ids);
        (self, ocgs)
    }
}

/// What a reading of a PDF's pages gives ([`read_pages`]).
enum Reading {
    Done(Box<ImportReport>),
    /// The pages are to be read again with what only all of them together give.
    Again(Box<Retry>),
}

/// What the first reading of a PDF's pages gives to the second one.
struct Retry {
    /// The fonts of the file in which type that came in as outlines draws as the file does.
    fonts: Option<KeptFonts>,
    /// The installed face of each embedded font ([`Builder::faces_to_read_with`]). The second reading takes it
    /// for all the type in the font.
    faces: HashMap<u128, Arc<vectorcraft_text::FontFace>>,
    /// What is left of [`MAX_LINE_PAIRS`](crate::import_reach::MAX_LINE_PAIRS).
    line_pairs_left: usize,
}

/// Gives `doc` the color mode, the profile, the swatches and the patterns of the art that `b` read
/// from `original`, imported with `opts`.
fn take_colors(original: &craft::pdf::syntax::Pdf, opts: &ImportOptions, doc: &mut Document, b: &mut Builder<'_>) {
    // A file painted mostly in CMYK opens as a CMYK document (with CMYK default swatches).
    if b.colors.cmyk_document() {
        make_cmyk(doc, opts);
    }
    // CMYK colors painted in `ICCBased` spaces of one profile: the document takes that profile.
    if b.colors.icc_cmyk {
        crate::import_profile::adopt_cmyk(original, || true, doc, &mut b.warnings);
    }
    doc.swatches.extend(b.colors.swatches());
    // Tiling patterns are pattern swatches.
    for p in b.patterns.drain(..) {
        doc.swatches.push(Swatch {
            name: p.name.clone(),
            paint: Paint::Pattern { pattern: p.name.clone(), xf: Affine::IDENTITY },
            global: false,
            spot: false,
        });
        doc.patterns.push(p);
    }
}

/// One reading of the pages of [`read_opened`]. A `retry` uses the layer groups that the first reading left
/// in `kept_groups`, and always gives [`Reading::Done`] on success.
fn read_pages(
    bytes: &[u8],
    opts: &ImportOptions,
    reader: &craft::pdf::OpenOptions,
    original: &craft::pdf::syntax::Pdf,
    kept_groups: &mut Option<LayerGroups>,
    retry: Option<Retry>,
) -> Result<Reading, PdfError> {
    #[cfg(any(test, feature = "read-count"))]
    note_import(bytes);
    let picked = crate::pages::picked(opts, original.pages().len())?;
    let steps = PageSteps { pages: picked.len(), again: retry.is_some() };
    steps.report(0)?;
    let (groups, mut ocgs) = match kept_groups.take() {
        Some(groups) => groups.retry(original),
        None => LayerGroups::read(bytes, opts, reader, original, &picked)?,
    };
    let groups = kept_groups.insert(groups);
    let (route, all_on) = (groups.route, groups.all_on);
    let pdf = groups.turned_on.as_ref().unwrap_or(original);
    let pages = pdf.pages();

    let sink: Arc<Mutex<Vec<String>>> = Arc::default();
    let incomplete = Arc::new(AtomicBool::new(false));
    let mut settings = interpreter_settings(sink.clone(), incomplete.clone());
    ocgs.set_interpreter_visibility(&mut settings, all_on);

    let mut doc = blank_document(opts);
    let taken: Vec<String> = doc.swatches_iter().map(|s| s.name.clone()).chain(doc.swatch_groups.iter().map(|g| g.name.clone())).collect();
    let chunks = import_chunks(bytes, opts);
    let mut b = Builder::new(doc.peek_next_id(), Colors::new(original, taken), opts.text_as, route)
        .with_embedded_fonts(opts.embedded_fonts)
        .in_chunks(chunks);
    if let Some(retry) = retry {
        b.again = true;
        b.carried.fonts = retry.fonts;
        b.matched.extend(retry.faces.into_iter().map(|(font, face)| (font, Some(face))));
        b.line_pairs_left = retry.line_pairs_left;
    }
    b.strokes_in_range = opts.strokes_in_range;
    b.unsure = groups.unsure;
    b.warnings.clone_from(&groups.notes);
    b.line_outlines = opts.line_outlines;
    b.intent_cmyk = crate::import_image::output_intent_cmyk(pdf);
    b.written_here = crate::file_info::written_here(original);
    b.pdf_a_here = b.written_here && crate::file_info::is_pdf_a(original);
    let any_picked = |has: fn(&craft::pdf::syntax::page::Page<'_>) -> bool| picked.iter().filter_map(|&n| pages.get(n)).any(has);
    b.colors.uncalibrated_rgb = opts.uncalibrated_rgb && any_picked(crate::pages::has_private_data);
    // The page's art can come in beside art of the editing data, in the profile that has.
    let in_profile = opts.placed || any_picked(crate::pages::has_editing_data);
    b.colors.rgb_apart = in_profile;
    b.colors.picked = Some(picked.clone());
    b.colors.all_layers = all_on;
    let cache = InterpreterCache::new();
    let mut x = 0.0;
    // Where the next page's art may begin (a `.ai` page's art reaches past its artboard).
    let mut clear = f64::NEG_INFINITY;
    // Every page only text over private data: a file saved without its PDF part shows a notice
    // there, not its art. A page that states where its art is isn't that notice.
    let (mut only_text, mut art_boxes) = (true, false);
    let mut slots: Vec<Slot> = vec![];
    let mut group_art: HashMap<usize, Vec<Arc<Node>>> = HashMap::new();
    let mut nesting = Nesting::new();
    let mut turns = Turns::default();
    // The empty layers of the pages of a `.ai` that draw nothing.
    let mut blank_pages = HashSet::new();
    let mut links = Links::new(original, opts, route);
    let mut bounding_source = None;
    let (mut first_trim_transform, mut trims_apart) = (None, false);
    // The top-level groups in the order the pages mark them, bottom first.
    let (mut order, mut known) = (vec![], HashSet::new());
    // Those listed under another one, in the order the pages mark them in its layer.
    let mut sublayers = Sublayers::new();
    // Artboards on the trim boxes have the bleed boxes round them as the document's bleed, so the
    // art there shows and prints as bleed.
    if opts.crop == CropTo::Trim {
        doc.setup.bleed = widest_bleed(picked.iter().filter_map(|&n| pages.get(n)));
    }
    // The artboards are the gap apart plus the document's bleed on both sides, which export adds
    // round every artboard, so no page's bleed reaches into the next artboard.
    let [_, _, bleed_left, bleed_right] = doc.setup.bleed;
    let spacing = opts.artboard_gap + bleed_left + bleed_right;
    b.shared_pages = picked.len() > 1;
    b.fits_art = opts.crop == CropTo::Bounding;
    for (i, &number) in picked.iter().enumerate() {
        steps.start_page(i)?;
        let Some(page) = pages.get(number) else { continue };
        // The chosen box sits at (x, 0); the page draws round it.
        let (init, frame) = crate::pages::frame(page, opts.crop);
        let mut ab = Rect::new(x, 0.0, x + frame.width(), frame.height());
        let xf = Affine::translate((x - frame.x0, -frame.y0)) * init;
        let trim = crate::pages::page_box(page, CropTo::Trim);
        let unit = f64::from(page.user_unit());
        let into_trim = Affine::new([unit, 0.0, 0.0, -unit, -trim.x0 * unit, trim.y1 * unit]);
        let trim_transform = Affine::translate((-x, 0.0)) * xf * into_trim.inverse();
        let first: Affine = *first_trim_transform.get_or_insert(trim_transform);
        trims_apart |= (trim_transform.translation() - first.translation()).hypot() > 0.5;
        // A PDF-compatible `.ai` (the editor's private data next to the PDF art).
        let ai = crate::pages::has_private_data(page);
        let shown = xf.transform_rect_bbox(crate::pages::page_box(page, CropTo::Crop));
        let view = b.place_page(ab, shown, ai.then(|| crate::pages::boxes(page, xf)));
        // The first id of this page's art.
        let first_id = b.next;
        b.pages.starts.push(vectorcraft_doc::NodeId(first_id));
        #[cfg(any(test, feature = "read-count"))]
        crate::import_scan::FORM_CONTENT_WALKED.set(0);
        let scan = scan_page(page, &mut ocgs, all_on, &mut b.fonts, pdf.decode_limits().max_decoded_stream(), chunks);
        #[cfg(any(test, feature = "read-count"))]
        note_work(bytes, 0, crate::import_scan::FORM_CONTENT_WALKED.take());
        let mut scan = page_read_result(scan)?;
        // The walk's ink names pick between spaces of inks that look the same to the interpreter. A
        // page keeps them only when it uses such an ink and the interpreter draws as many paths
        // there as the walk counts.
        let tied = scan.inks.iter().any(|n| b.colors.tied(n));
        let placed = ai && !scan.shadings.is_empty();
        let drawn = || drawn_paths(page, Context::new(xf, view, &cache, pdf.xref(), settings.clone()));
        let counted = (tied || placed) && drawn() == Some(scan.paints.len());
        scan.shadings_placed = counted;
        if !(tied && counted) {
            scan.inks.clear();
        }
        if route {
            merge_order(&mut order, &mut known, &marked_groups(&scan, &ocgs));
            merge_sublayers(&scan, &ocgs, &mut sublayers);
        }
        scan.bind_type3_image_glyphs(pdf.xref(), &cache, &settings);
        b.measure_type3(&mut scan, pdf.xref(), &settings);
        let mut ctx = Context::new(xf, view, &cache, pdf.xref(), settings.clone());
        b.begin_page(scan);
        let drawn = craft::pdf::interpret_page(page, &mut ctx, &mut b);
        // The page's shadings take their evaluations while it is drawn: they count even when the
        // import stops on this page or a later one.
        #[cfg(any(test, feature = "read-count"))]
        note_work(bytes, b.function_budget.take_spent(), 0);
        page_read_result(drawn.map_err(|e| PdfError::Parse(e.to_string())))?;
        if incomplete.load(Ordering::Relaxed) {
            return page_read_result(Err(crate::import_scan::incomplete_content()));
        }
        let mut parts = b.end_page();
        if ai {
            drop_page_fill(&mut parts, xf.transform_rect_bbox(crate::pages::page_box(page, CropTo::Crop)));
            b.warn(OFF_ARTBOARD_NOTE);
        }
        // A file with several artboards writes, on each page, the art of its neighbors that
        // reaches into the page's box: art lying wholly outside this page is theirs (each page
        // draws it shifted by its own artboard spacing), so keep it only where it belongs.
        if picked.len() > 1 {
            for (_, art) in &mut parts {
                art.retain(|n| b.shows_on(ab, n));
            }
            parts.retain(|(_, art)| !b.only_unpainted_lines(art));
        }
        let page_turns = paint_turns(&b.drawn, &parts);
        // Viewers show a page through its crop box, so art reaching past it (a mock-up backdrop
        // around the page, say) never showed. A clip to the page box that the file states is
        // dropped as redundant (by hayro and by `push_clip_path`), so restore the box here:
        // each object reaching past it keeps its own clip, which Fit to Artwork Bounds and
        // `CropTo::Bounding` then respect.
        // The crop box is what viewers show, whichever box the artboard takes. Not in a
        // PDF-compatible `.ai`: its PDF part stands in for the editable document, whose art
        // crossing the artboard edge isn't clipped, so it opens whole (#646).
        let page_box = shown.inflate(PAGE_EDGE_TOLERANCE, PAGE_EDGE_TOLERANCE);
        if !ai && clip_past_page(&mut parts, &mut b, shown, page_box) {
            b.warn(PAST_PAGE_NOTE);
        }
        if b.out_of_memory() {
            return page_read_result(Err(crate::import_scan::no_memory()));
        }
        // A `.ai` page keeps its art past the artboard edge, unclipped (#646), so a page whose art
        // reaches far to the left would lay it over the page before it in the row: there it would
        // be taken for that page's art (by the check against the editing data, which then finds
        // art its layers don't have there, and by `place_pages`). Such a page moves right until its
        // art clears the art before it.
        let mut art_right = f64::NEG_INFINITY;
        if ai
            && let Some(art) = parts
                .iter()
                .flat_map(|(_, v)| v.iter())
                .filter_map(|n| crate::import_lines::page_art_bounds(n, &b.pages.round_strokes))
                .reduce(|a, b| a.union(b))
        {
            let dx = shift_ai_page(&mut parts, &mut b, first_id, clear, art);
            ab = Rect::new(ab.x0 + dx, ab.y0, ab.x1 + dx, ab.y1);
            art_right = art.x1 + dx;
        }
        let moved = Affine::translate((ab.x0 - x, 0.0));
        let children: Vec<Arc<Node>> = parts.iter().flat_map(|(_, v)| v.iter().cloned()).collect();
        only_text &= ai && is_only_text(&children);
        art_boxes |= only_text && crate::pages::states_art(page);
        let mut right = ab.x1;
        if opts.crop == CropTo::Bounding
            && let Some(art) = shown_bounds(&children, &b.outlined_lines)
        {
            let art = on_page(art, shown, ai);
            right = right.max(art.x1);
            if ai && pages.len() == 1 {
                bounding_source = Some(ab);
            }
            ab = art;
        }
        x = right + spacing;
        clear = right.max(art_right) + opts.artboard_gap;
        doc.artboards.push(Artboard {
            id: i as u32 + 1,
            name: format!("Artboard {}", i + 1),
            rect: ab,
            locked: false,
            show_center_mark: false,
            show_cross_hairs: false,
            show_video_safe_areas: false,
            video_ruler_pixel_aspect_ratio: 1.0,
            color: None,
            guide_label: None,
        });
        let page_layer = |b: &mut Builder<'_>, art: Vec<Arc<Node>>, shown: bool| {
            let name = if shown { format!("Page {}", number + 1) } else { format!("Page {} (unsorted)", number + 1) };
            let mut layer = Node::layer(b.id(), &name, LayerColor::Preset((i % 27) as u8));
            layer.visible = shown;
            if let NodeKind::Layer { children: c, printable, .. } = &mut layer.kind {
                (*c, *printable) = (art, shown);
            }
            layer
        };
        if parts.is_empty() {
            let layer = page_layer(&mut b, vec![], true);
            if ai {
                blank_pages.insert(layer.id);
            }
            slots.push(Slot::Page(Box::new(layer)));
        }
        let mut page_layers = vec![];
        for (key, art) in parts {
            match key {
                None | Some(UNSORTED) => {
                    let layer = page_layer(&mut b, art, key.is_none());
                    page_layers.push((key, layer.id));
                    slots.push(Slot::Page(Box::new(layer)));
                }
                Some(g) => {
                    let into = group_art.entry(g).or_insert_with(|| {
                        place_group(g, &ocgs, &mut slots, &mut nesting);
                        vec![]
                    });
                    into.extend(art);
                }
            }
        }
        turns.add_page(i, page_turns, &page_layers);
        let place = PageRects::new(&doc.setup, moved.transform_rect_bbox(shown), ab, picked.len() == 1);
        links.read_page(page, &ocgs, moved * xf, place, slots.last());
    }
    #[cfg(test)]
    if let Some(token) = tests::CANCEL_PAGE_READ.take() {
        token.cancel();
    }
    cancel::check().map_err(|_| PdfError::Cancelled)?;
    if only_text && !art_boxes {
        return Err(PdfError::PlaceholderOnly);
    }
    // The first id after the pages' own objects.
    let art_end = vectorcraft_doc::NodeId(b.next);
    // The groups' layers stack as the pages mark them (the art outside them stays where it was
    // drawn): a group that first paints on a later page doesn't go on top of the others. Art that
    // overlaps keeps the order the pages paint it in, where some order of the layers does that.
    stack_groups(&mut slots, &order);
    let mut group_art = turns.restack(&mut b, &ocgs, &mut slots, &mut nesting, group_art);
    // A group the pages mark but draw nothing in is an empty layer, as the editor had it.
    let slots = with_empty_groups(slots, &order, &sublayers, &ocgs, &mut nesting);
    // The fonts the file carries for families that aren't available, kept with the document: the
    // type set in them is drawn in them and spaced from the file's own widths.
    let faces = b.faces_to_read_with();
    let kept = b.keep_fonts();
    #[cfg(test)]
    if let Some(token) = tests::CANCEL_FONT_READ.take() {
        token.cancel();
    }
    cancel::check().map_err(|_| PdfError::Cancelled)?;
    let kept = match (kept, faces) {
        (Ok(kept), None) => kept,
        (kept, faces) => {
            let fonts = kept.err().map(|fonts| *fonts);
            return Ok(Reading::Again(Box::new(Retry { fonts, faces: faces.unwrap_or_default(), line_pairs_left: b.line_pairs_left })));
        }
    };
    #[cfg(test)]
    tests::ASSEMBLES_PAGES.set(true);
    let mut clips = clip_layers(&mut group_art, &std::mem::take(&mut b.shared_clips), &ocgs);
    // The import has no room for another knockout group of type, on any layer.
    let mut full = false;
    for (n, slot) in slots.into_iter().enumerate() {
        let mut layer = match slot {
            Slot::Page(l) => *l,
            // Sublayers take their top-level layer's colour.
            Slot::Group(g) => match group_layer(&mut b, g, &ocgs, &nesting, &mut group_art, &mut clips, LayerColor::Preset((n % 27) as u8)) {
                Some(l) => l,
                None => continue,
            },
        };
        if let Some(art) = layer.children_mut() {
            keep_file_fonts(art, &b.lines, &kept, &b.images);
            let lines = std::mem::take(&mut b.lines);
            let pages = std::mem::take(&mut b.pages);
            let outlined_lines = std::mem::take(&mut b.outlined_lines);
            let mut ids = || {
                let id = if full { None } else { b.group_id() };
                full = id.is_none();
                id
            };
            crate::import_lines::rebuild(art, &lines, &pages, &outlined_lines, &mut ids);
            b.lines = lines;
            b.pages = pages;
            b.outlined_lines = outlined_lines;
        }
        doc.layers.push(Arc::new(layer));
    }
    // The layers of a `.ai` are the editor's: a blank page adds none to them. Without them each page has its
    // own.
    if route && doc.layers.iter().any(|l| !blank_pages.contains(&l.id)) {
        doc.layers.retain(|l| !blank_pages.contains(&l.id));
    }
    if full {
        b.warn(TYPE_STROKES_SHOW_FILLS);
    }
    for (k, blob) in b.images.drain() {
        doc.images.insert(k, blob);
    }
    let srgb_but = b.colors.srgb_but(|| if in_profile { crate::import_profile::rgb_profile(original) } else { None });
    take_colors(original, opts, &mut doc, &mut b);
    warn_mixed_inks(&mut b);
    warn_lost_forms(&mut b);
    // Before anything walks the tree by recursion (`fix_next_id` does): nested clips can be deeper
    // than the stack goes.
    let mut depth_notes = vec![];
    doc.limit_depth_noting(&mut depth_notes);
    warn_missing_fonts(&mut b, &doc);
    doc.fix_next_id();
    doc.reserve_ids(b.next);
    let art_pages = crate::ArtPages::new(std::mem::take(&mut b.pages.starts), art_end);
    // Before the fonts of the file are bound below, which drops the boxes the type was measured with.
    let links = links.add_to(&mut doc, &mut b, &art_pages, opts.links);
    doc.recenter_canvas();
    // The layers and groups made of what the pages draw need memory too.
    if b.out_of_memory() {
        return Err(crate::import_scan::no_memory());
    }

    let mut warnings = b.warnings;
    warnings.extend(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut doc));
    if let Ok(v) = sink.lock() {
        for w in v.iter() {
            if !warnings.contains(w) {
                warnings.push(w.clone());
            }
        }
    }
    warnings.extend(depth_notes);
    let mut picked_pages = picked.iter().filter_map(|&n| pages.get(n));
    let first = picked_pages.next();
    let user_unit = first.map_or(1.0, |page| f64::from(page.user_unit()));
    let same_axes = first.is_some_and(|first| {
        let rotation = std::mem::discriminant(&first.rotation());
        picked_pages.all(|page| std::mem::discriminant(&page.rotation()) == rotation && f64::from(page.user_unit()) == user_unit)
    });
    let graphic_style_trim_transform = first_trim_transform.filter(|_| same_axes);
    let apart = srgb_but.as_ref().filter(|numbers| numbers.any_moved()).map(|numbers| {
        let apart = Box::new(doc.clone());
        doc.art_roots_mut().for_each(|n| numbers.move_back(Arc::make_mut(n)));
        apart
    });
    let native = crate::editing::editing_in(pdf);
    steps.report(picked.len())?;
    Ok(Reading::Done(Box::new(ImportReport {
        document: doc,
        warnings,
        native,
        only_text,
        bounding_source,
        graphic_style_trim_transform,
        trims_apart,
        user_unit,
        srgb_but,
        apart,
        art_pages,
        links,
    })))
}

/// The page a PDF-compatible `.ai` paints under its layers is the editor's page, not art: an opaque
/// white rectangle the size of the page (`page`, document space), outside every layer and before
/// any of them. Drop it from the page's art (`parts`, as [`Builder::end_page`] gives them).
fn drop_page_fill(parts: &mut Vec<(Option<usize>, Vec<Arc<Node>>)>, page: Rect) {
    let layered = parts.iter().any(|(g, _)| g.is_some());
    let Some((None, art)) = parts.first_mut() else { return };
    // Not a spot colour: a white ink is art. So is a shape whose line comes next, as its outline, and
    // one that isolates its blending.
    let fill = art.first().is_some_and(|n| {
        layered
            && n.name.as_deref() != Some(STROKED_FILL)
            && n.blend == BlendMode::Normal
            && !n.isolate
            && white_cover(n, page)
            && n.appearance.fill().is_some_and(|f| matches!(f.paint, Paint::Solid { swatch: None, .. }))
            && n.geometric_bounds().is_some_and(|b| contains(page.inflate(0.5, 0.5), b))
    });
    if fill {
        art.remove(0);
        if art.is_empty() {
            parts.remove(0);
        }
    }
}

/// Union of the geometric bounds of `nodes`, without the clip groups in them whose clip has no area,
/// which show none of their art. The outline of a line (`outlined`) is measured by the path the line
/// goes along, as a stroke is.
fn shown_bounds(nodes: &[Arc<Node>], outlined: &OutlinedLines) -> Option<Rect> {
    let bounds = nodes.iter().filter_map(|n| match &n.kind {
        NodeKind::Group { children, clip: false } => shown_bounds(children, outlined),
        NodeKind::Group { clip: true, .. } => n.geometric_bounds().filter(|b| b.area() > 0.0),
        _ => n.geometric_bounds().map(|b| outlined.get(&n.id).map_or(b, |(along, _)| along.bounding_box())),
    });
    bounds.reduce(|a, b| a.union(b))
}

/// `art`, the box of a page's art, limited to the page's box, `shown`. Type may reach past the page
/// with its own box and not be clipped ([`clip_past_page`]). A box within the page edge tolerance is
/// kept, and one that shares no area with the page gives `shown`. Art of a PDF-compatible `.ai` (`ai`)
/// isn't clipped to the page (#646), so its box is kept.
fn on_page(art: Rect, shown: Rect, ai: bool) -> Rect {
    if ai || contains(shown.inflate(PAGE_EDGE_TOLERANCE, PAGE_EDGE_TOLERANCE), art) {
        return art;
    }
    let on_page = art.intersect(shown);
    if on_page.area() > 0.0 { on_page } else { shown }
}

/// Is this art text and nothing else (in groups and clips), with some text?
fn is_only_text(nodes: &[Arc<Node>]) -> bool {
    fn walk(nodes: &[Arc<Node>], text: &mut bool) -> bool {
        nodes.iter().all(|n| match &n.kind {
            NodeKind::Path { clipping: true, .. } => true,
            NodeKind::Path { .. } if is_glyph_outlines(n) => {
                *text = true;
                true
            }
            NodeKind::Text(_) => {
                *text = true;
                true
            }
            NodeKind::Group { children, .. } => walk(children, text),
            _ => false,
        })
    }
    let mut text = false;
    walk(nodes, &mut text) && text
}

/// Opens the file again with every layer group turned on when the pages hide art in groups that are
/// off, and tells whether it did. Gives the turned-on copy (`None`: read `original`), whether there
/// is one, and the notes for the import's report.
fn reopen_with_groups_on(
    bytes: &[u8],
    opts: &ImportOptions,
    reader: &craft::pdf::OpenOptions,
    original: &craft::pdf::syntax::Pdf,
    picked: &[usize],
    ocgs: &mut Ocgs,
    route: bool,
) -> Result<(Option<craft::pdf::syntax::Pdf>, bool, Vec<String>), PdfError> {
    cancel::check().map_err(|_| PdfError::Cancelled)?;
    // An update can recover hidden layers when every visibility change can be routed to
    // a document layer. Keep the original configuration when reopening would change other art.
    let hide = route && ocgs.skips_any();
    let mut visibility_changes = false;
    if hide {
        let chunks = import_chunks(bytes, opts);
        for page in picked.iter().filter_map(|&n| original.pages().get(n)) {
            // This walk of the pages reports no steps of its own; Cancel stops it between pages.
            cancel::check().map_err(|_| PdfError::Cancelled)?;
            let read = reopen_changes_visibility(page, ocgs, original.decode_limits().max_decoded_stream(), chunks);
            #[cfg(test)]
            VISIBILITY_READS.set(VISIBILITY_READS.get() + 1);
            #[cfg(test)]
            if let Some(token) = tests::CANCEL_VISIBILITY_READ.take() {
                token.cancel();
            }
            visibility_changes |= page_read_result(read)?;
            if visibility_changes {
                break;
            }
        }
    }
    cancel::check().map_err(|_| PdfError::Cancelled)?;
    let turned_on = (hide && !visibility_changes)
        .then(|| all_on(bytes, original))
        .flatten()
        .and_then(|b| crate::pages::open_with_options(&b, opts.password.as_deref(), reader).ok())
        .filter(|p| Ocgs::read(p).list.is_empty());
    let mut notes = vec![];
    if hide && turned_on.is_none() {
        let note = if visibility_changes { HIDDEN_LAYERS_LEFT_OUT } else { HIDDEN_LAYERS_UNREAD };
        notes.push(note.to_string());
    }
    let all_on = turned_on.is_some();
    Ok((turned_on, all_on, notes))
}

/// The import uses the whole file's chunk count even when it reads an excerpt.
fn import_chunks(bytes: &[u8], opts: &ImportOptions) -> Chunks {
    Chunks::of_art(opts.original_len.unwrap_or(0).max(bytes.len() as u64))
}

/// The interpreter's settings, its warnings noted once each in `sink` (truncated content in `incomplete`).
fn interpreter_settings(sink: Arc<Mutex<Vec<String>>>, incomplete: Arc<AtomicBool>) -> InterpreterSettings {
    InterpreterSettings {
        warning_sink: Arc::new(move |w| {
            let msg = match w {
                InterpreterWarning::UnsupportedFont => super::note_kind::FONT_SKIPPED,
                InterpreterWarning::ImageDecodeFailure => super::note_kind::IMAGE_SKIPPED,
                InterpreterWarning::ContentTruncated => {
                    incomplete.store(true, Ordering::Relaxed);
                    return;
                }
            };
            if let Ok(mut v) = sink.lock()
                && !v.iter().any(|x| x == msg)
            {
                v.push(msg.to_string());
            }
        }),
        render_annotations: false,
        ..Default::default()
    }
}

/// Mask art that several objects use, by its address: as it was read, and moved. The first is kept so
/// that no other art gets its address.
type MovedMasks = HashMap<*const Node, (Arc<Node>, Arc<Node>)>;

/// Moves `n` by `shift` with its masks, which imported objects are all linked to. Mask art that several
/// objects use ([`Builder::fresh_mask`]) is moved once, and they still share it.
fn shift_art(n: &mut Arc<Node>, shift: Affine, moved: &mut MovedMasks) {
    let n = Arc::make_mut(n);
    shift_masks(n, shift, moved);
    n.transform(shift, false);
    link_masks(n);
}

/// Moves the masks of `n` and of the objects in it by `shift`, and unlinks them, so that they stay there
/// when `n` moves.
fn shift_masks(n: &mut Node, shift: Affine, moved: &mut MovedMasks) {
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        if Arc::strong_count(&m.art) == 1 {
            shift_art(&mut m.art, shift, moved);
        } else {
            let read = Arc::clone(&m.art);
            m.art = match moved.get(&Arc::as_ptr(&read)) {
                Some((_, art)) => Arc::clone(art),
                None => {
                    let mut art = Arc::clone(&read);
                    shift_art(&mut art, shift, moved);
                    moved.insert(Arc::as_ptr(&read), (read, Arc::clone(&art)));
                    art
                }
            };
        }
        m.linked = false;
    }
    for c in n.children_mut().into_iter().flatten() {
        shift_masks(Arc::make_mut(c), shift, moved);
    }
}

/// Links the masks of `n` and of the objects in it again ([`shift_masks`]).
fn link_masks(n: &mut Node) {
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        m.linked = true;
    }
    for c in n.children_mut().into_iter().flatten() {
        link_masks(Arc::make_mut(c));
    }
}

/// Moves a `.ai` page's art (`art`, its bounds) right until it clears the art before it (at
/// `clear`), and its lines of type with it. Gives how far.
fn shift_ai_page(parts: &mut [(Option<usize>, Vec<Arc<Node>>)], b: &mut Builder<'_>, first_id: u64, clear: f64, art: Rect) -> f64 {
    // Art at a coordinate that isn't a number (a damaged file) moves nothing.
    let dx = Some((clear - art.x0).max(0.0)).filter(|dx| dx.is_finite()).unwrap_or(0.0);
    if dx > 0.0 {
        let shift = Affine::translate((dx, 0.0));
        let mut moved = MovedMasks::new();
        for (_, v) in parts.iter_mut() {
            for n in v.iter_mut() {
                shift_art(n, shift, &mut moved);
            }
        }
        // What the page's lines of type were is told where their glyphs are (the outlines
        // stroked on them are looked for there), so that moves with them.
        for (_, facts) in b.lines.iter_mut().filter(|(id, _)| id.0 >= first_id) {
            for ink in facts.ink.iter_mut().chain(&mut facts.painted).chain(&mut facts.undrawn_ink) {
                *ink = *ink + kurbo::Vec2::new(dx, 0.0);
            }
            for ink in &mut facts.ink_turned {
                ink.rect = ink.rect + ink.to_local(kurbo::Point::new(dx, 0.0)).to_vec2();
            }
        }
        for (_, ink) in b.pages.round_strokes.iter_mut().filter(|(id, _)| id.0 >= first_id) {
            *ink = *ink + kurbo::Vec2::new(dx, 0.0);
        }
        for (_, (along, _)) in b.outlined_lines.iter_mut().filter(|(id, _)| id.0 >= first_id) {
            along.apply_affine(shift);
        }
    }
    dx
}

/// Clips each object that [paints past](Builder::paints_past) `page_box` to `shown`. Tells whether any did.
fn clip_past_page(parts: &mut [(Option<usize>, Vec<Arc<Node>>)], b: &mut Builder<'_>, shown: Rect, page_box: Rect) -> bool {
    let mut clipped = false;
    for (_, art) in parts.iter_mut() {
        for n in art.iter_mut() {
            if b.out_of_memory() {
                return clipped;
            }
            if b.paints_past(page_box, n) {
                let clip = Arc::new(b.clip_node(&shown.to_path(0.1), FillRule::NonZero));
                *n = Arc::new(Node::new(b.id(), NodeKind::Group { children: vec![clip, n.clone()], clip: true }));
                b.pages.clips.insert(n.id);
                clipped = true;
            }
        }
    }
    clipped
}

/// The groups' layers stack as the pages mark them (`order`, bottom first).
fn stack_groups(slots: &mut [Slot], order: &[usize]) {
    let rank: HashMap<usize, usize> = order.iter().enumerate().map(|(i, &g)| (g, i)).collect();
    let at: Vec<usize> = slots.iter().enumerate().filter(|(_, s)| matches!(s, Slot::Group(_))).map(|(i, _)| i).collect();
    let mut stacked: Vec<usize> = slots.iter().filter_map(|s| if let Slot::Group(g) = s { Some(*g) } else { None }).collect();
    stacked.sort_by_key(|g| rank.get(g).copied().unwrap_or(usize::MAX));
    for (i, g) in at.into_iter().zip(stacked) {
        if let Some(s) = slots.get_mut(i) {
            *s = Slot::Group(g);
        }
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf, pdf_with_catalog};

    use super::*;

    thread_local! {
        // Raises the token before the visibility read returns its result to the importer.
        pub(super) static CANCEL_VISIBILITY_READ: Cell<Option<cancel::CancelToken>> = const { Cell::new(None) };
        // Raises the token after the pages are read, before their layers and text are assembled.
        pub(super) static CANCEL_PAGE_READ: Cell<Option<cancel::CancelToken>> = const { Cell::new(None) };
        // Raises the token as the font comparison returns its result to the importer.
        pub(super) static CANCEL_FONT_READ: Cell<Option<cancel::CancelToken>> = const { Cell::new(None) };
        pub(super) static ASSEMBLES_PAGES: Cell<bool> = const { Cell::new(false) };
    }

    /// Mask art that several objects use is moved once with them, the art of a mask in it too, and is still
    /// shared afterwards. A copy of its own moves as well.
    #[test]
    fn a_page_moves_mask_art_that_its_objects_share_once() {
        use craft_geom::PathData;
        use vectorcraft_doc::{Appearance, NodeId, OpacityMask};
        let square = |id: u64| {
            let path = PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1));
            Node::path(NodeId(id), path, Appearance::default())
        };
        let masked = |id: u64, art: &Arc<Node>| {
            let mut n = square(id);
            n.extras_mut().mask = Some(Box::new(OpacityMask { art: Arc::clone(art), ..OpacityMask::new(square(0), true) }));
            Arc::new(n)
        };
        let inner = Arc::new(square(1));
        let shared = Arc::new(Node::group(NodeId(2), vec![masked(3, &inner), masked(4, &inner)]));
        let own = Arc::new(square(5));
        let page = vec![masked(6, &shared), Arc::new(Node::group(NodeId(7), vec![masked(8, &shared)])), masked(9, &own)];
        drop(own);
        let opened = crate::open_pdf(&pdf(&[PdfPage::new(100.0, 100.0, "")], None), None).unwrap();
        let mut b = Builder::new(10, Colors::new(&opened.pdf, vec![]), crate::TextAs::default(), false);
        let mut parts = [(None, page)];
        assert_eq!(shift_ai_page(&mut parts, &mut b, 0, 30.0, Rect::new(0.0, 0.0, 10.0, 10.0)), 30.0);
        let [(_, art)] = parts;
        let mask = |n: &Arc<Node>| n.extras().mask.as_deref().cloned().unwrap();
        let first = |n: &Arc<Node>| n.children().and_then(|c| c.first()).cloned().unwrap();
        let (a, b, c) = (mask(&art[0]), mask(&first(&art[1])), mask(&art[2]));
        assert!(Arc::ptr_eq(&a.art, &b.art), "one art for both objects");
        let (x, y) = (mask(&a.art.children().unwrap()[0]), mask(&a.art.children().unwrap()[1]));
        assert!(Arc::ptr_eq(&x.art, &y.art), "one art for both objects of the mask");
        let to = Some(Rect::new(30.0, 0.0, 40.0, 10.0));
        for (what, n) in [("object", &art[0]), ("mask", &a.art), ("mask in the mask", &x.art), ("mask of its own", &c.art)] {
            assert_eq!(n.geometric_bounds(), to, "{what}");
        }
        assert!([a, b, c, x, y].iter().all(|m| m.linked));
        assert_eq!(shared.geometric_bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)), "the art read stays");
    }

    #[test]
    fn a_cancelled_import_returns_cancellation_for_malformed_bytes() {
        let bytes = b"not a pdf";
        let token = cancel::CancelToken::new();
        let result = cancel::scope(&token, None, || import(bytes));
        assert!(matches!(result, Err(error) if error != PdfError::Cancelled));

        token.cancel();
        let result = cancel::scope(&token, None, || import(bytes));
        assert!(matches!(result, Err(PdfError::Cancelled)));
    }

    #[test]
    fn a_completed_read_returns_cancellation_when_the_token_is_raised() {
        let bytes = pdf(&[PdfPage::new(200.0, 100.0, "0 0 1 rg 10 10 20 20 re f")], None);
        let token = cancel::CancelToken::new();
        let result = cancel::scope(&token, None, || {
            import_on_deep_stack(|| {
                let report = read(&bytes, &ImportOptions::default()).unwrap();
                assert!(ASSEMBLES_PAGES.get());
                token.cancel();
                Ok(report)
            })
        });
        assert!(matches!(result, Err(PdfError::Cancelled)));

        let token = cancel::CancelToken::new();
        ASSEMBLES_PAGES.set(false);
        CANCEL_PAGE_READ.set(Some(token.clone()));
        let result = cancel::scope(&token, None, || read(&bytes, &ImportOptions::default()));
        assert!(matches!(result, Err(PdfError::Cancelled)));
        assert!(!ASSEMBLES_PAGES.get(), "cancellation stops before layers and text are assembled");
    }

    #[test]
    fn cancellation_at_the_end_of_font_comparison_stops_assembly() {
        let bytes = pdf(&[PdfPage::new(200.0, 100.0, "0 0 1 rg 10 10 20 20 re f")], None);
        let token = cancel::CancelToken::new();
        ASSEMBLES_PAGES.set(false);
        CANCEL_FONT_READ.set(Some(token.clone()));
        let result = cancel::scope(&token, None, || read(&bytes, &ImportOptions::default()));
        assert!(matches!(result, Err(PdfError::Cancelled)));
        assert!(!ASSEMBLES_PAGES.get(), "cancellation stops before layers and text are assembled");
    }

    /// Art that ends within the tolerance keeps its box, other art stops at the page, and art wholly off
    /// the page has the page's box.
    #[test]
    fn the_box_of_a_pages_art_stops_at_the_page() {
        let page = Rect::new(0.0, 0.0, 100.0, 50.0);
        for (art, want) in [
            (Rect::new(-0.005, 10.0, 40.0, 20.0), Rect::new(-0.005, 10.0, 40.0, 20.0)),
            (Rect::new(10.0, 10.0, 20.0, 10.0), Rect::new(10.0, 10.0, 20.0, 10.0)),
            (Rect::new(-10.0, 10.0, 40.0, 60.0), Rect::new(0.0, 10.0, 40.0, 50.0)),
            (Rect::new(200.0, 10.0, 240.0, 20.0), page),
        ] {
            assert_eq!(on_page(art, page, false), want, "{art:?}");
            assert_eq!(on_page(art, page, true), art, "the art of an .ai keeps its box");
        }
    }

    #[test]
    fn a_second_read_requires_at_least_half_the_stroke_overlap_budget() {
        let opened = crate::open_pdf(&pdf(&[PdfPage::new(100.0, 100.0, "")], None), None).unwrap();
        let mut b = Builder::new(1, Colors::new(&opened.pdf, vec![]), crate::TextAs::default(), false);
        b.line_pairs_left = crate::import_reach::MAX_LINE_PAIRS.div_ceil(2);
        assert!(b.can_read_again());
        b.line_pairs_left -= 1;
        assert!(!b.can_read_again());
    }

    /// Type is measured on the import's own thread in the composite fonts lent where the import
    /// starts, not in the front document's.
    #[test]
    fn an_import_reads_type_in_the_composite_fonts_lent_to_it() {
        const NAME: &str = "PDF Import Front Composite";
        let bytes = pdf(&[PdfPage::new(200.0, 100.0, "0 0 1 rg 10 10 20 20 re f")], None);
        let db = vectorcraft_text::FontDb::global();
        db.set_composite_font(&vectorcraft_doc::CompositeFont::new(NAME, "Inter", "Regular"));
        let seen = Mutex::new(Vec::new());
        let import = || {
            import_on_deep_stack(|| {
                seen.lock().unwrap().push(db.composite_font(NAME).is_some());
                read(&bytes, &ImportOptions::default())
            })
            .unwrap();
        };
        import();
        let lent = db.lend_document_composite_fonts(&[]);
        import();
        drop(lent);
        db.remove_composite_font(NAME);
        assert_eq!(*seen.lock().unwrap(), [true, false]);
    }

    #[test]
    fn a_failed_visibility_read_returns_cancellation_when_the_token_is_raised() {
        let group = first_extra(1);
        let catalog = format!("/OCProperties << /OCGs [{group} 0 R] /D << /OFF [{group} 0 R] >> >>");
        let page = PdfPage::new(200.0, 100.0, "0 0 1 rg 10 10 20 20 re f (unfinished");
        let bytes = pdf_with_catalog(&[page], &["<< /Type /OCG /Name (Hidden) >>"], &catalog, None);
        let opened = crate::open_pdf(&bytes, None).unwrap();
        let opts = ImportOptions::default();
        let reader = crate::pages::open_options(bytes.len());
        let read = || {
            let mut ocgs = Ocgs::read(&opened.pdf);
            assert!(ocgs.skips_any());
            reopen_with_groups_on(&bytes, &opts, &reader, &opened.pdf, &[0], &mut ocgs, true)
        };
        assert!(matches!(read(), Err(PdfError::Parse(_))));

        let token = cancel::CancelToken::new();
        CANCEL_VISIBILITY_READ.set(Some(token.clone()));
        assert!(matches!(cancel::scope(&token, None, read), Err(PdfError::Cancelled)));
    }

    #[test]
    fn a_failed_page_read_returns_cancellation_when_the_token_is_raised() {
        let bytes = pdf(&[PdfPage::new(200.0, 100.0, "0 0 1 rg 10 10 20 20 re f (unfinished")], None);
        let opened = crate::open_pdf(&bytes, None).unwrap();
        let token = cancel::CancelToken::new();
        cancel::scope(&token, None, || {
            let pdf = &opened.pdf;
            let most = pdf.decode_limits().max_decoded_stream();
            let read = || scan_page(&pdf.pages()[0], &mut Ocgs::read(pdf), false, &mut HashMap::new(), most, Chunks::default());
            assert!(matches!(page_read_result(read()), Err(PdfError::Parse(_))));

            let failed = read();
            assert!(matches!(&failed, Err(PdfError::Parse(_))));
            // Raise the token after the scan and before the reader propagates the error.
            token.cancel();
            assert!(matches!(page_read_result(failed), Err(PdfError::Cancelled)));
        });
    }
}
