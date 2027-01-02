//! How deep objects may nest.
//!
//! The tree is walked by recursion everywhere (drawing, bounds, hit tests, saving, exporting), so
//! a tree of unbounded depth overflows the stack: an abort no guard catches. No document deeper
//! than [`MAX_DEPTH`] is ever kept, nor one whose symbols and patterns draw deeper than
//! [`MAX_DRAWN_DEPTH`] (a symbol holding an instance of itself, or a pattern painting its own
//! tile, draws without end): importers and the native reader merge deeper objects into the group
//! around them and leave such instances and paints out
//! ([`Document::limit_depth`], with [`merged_note`] and [`symbols_note`] as their warnings), and
//! the engine refuses an edit that would nest deeper ([`Document::too_deep`]). All of it holds for
//! the art of the layers, the symbols, the patterns, the graph designs and the pattern that pattern
//! editing's Cancel puts back.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{FillRule, PathData};
use vectorcraft_color::{BlendMode, Paint};

use crate::placed_document::{self, ReadDocument};
use crate::{CanvasKind, Document, Knockout, Node, NodeKind, PatternDef, ShapeMode, Symbol};

/// The deepest an object may be: a top-level layer is 1 deep, what it holds 2, and so on (the art
/// of an opacity mask is one deeper than the object it masks). A symbol's, pattern's or graph
/// design's art counts from 1 again.
///
/// A native file writes three levels of JSON for each level of objects, and its reader stops at
/// 128 levels: 32 leaves the deepest object 29 of them for its own data, so every document that
/// can be made can be saved to a native file and opened again.
pub const MAX_DEPTH: usize = 32;

/// Most objects the symbol instances drawn in one frame or written in one export may hold
/// together. Instances of symbols that hold instances of others draw every level for each instance
/// above it, so a few levels of a few instances each multiply past what [`MAX_DEPTH`] stops; past
/// it, further instances aren't drawn.
pub const MAX_SYMBOL_NODES: u64 = 16_000_000;

/// The deepest an object may be drawn: as [`MAX_DEPTH`], the art of a symbol counted under its
/// instance and a pattern's tile under the object it paints (and what those use, under them).
/// Symbols a few objects deep nest in one another dozens deep within it.
pub const MAX_DRAWN_DEPTH: usize = 4 * MAX_DEPTH;

/// The template of [`merged_note`]: `{depth}` is [`MAX_DEPTH`].
pub(crate) const MERGED_NOTE: &str = "objects nested more than {depth} deep were merged into the group around them";

/// The template of [`symbols_note`]: `{depth}` is [`MAX_DRAWN_DEPTH`].
pub(crate) const SYMBOLS_NOTE: &str =
    "symbol instances and pattern paints inside their own symbol or pattern, or drawn more than {depth} objects deep, were left out";

/// The warning of a file whose objects were nested deeper than [`MAX_DEPTH`].
pub fn merged_note() -> String {
    MERGED_NOTE.replace("{depth}", &MAX_DEPTH.to_string())
}

/// The warning of a file with symbols or patterns that use themselves or are drawn deeper than
/// [`MAX_DRAWN_DEPTH`].
pub fn symbols_note() -> String {
    SYMBOLS_NOTE.replace("{depth}", &MAX_DRAWN_DEPTH.to_string())
}

/// The per-operation state that this crate keeps on a thread and that [`with_deep_stack`] carries to
/// the thread that runs the work: read here before it starts, set there, and read back there when the
/// work ends and set here again, so what the work counts or notes is what this thread sees after it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct Carried {
    outline: crate::stroke_geometry::OutlineState,
    lost: Option<crate::lost::Lost>,
    marked_frames_left_out: bool,
    output: Option<crate::placed_document::OutputTries>,
    coord_limit: f64,
    reads: crate::placed_document::ReadScopes,
}

#[cfg(not(target_arch = "wasm32"))]
impl Carried {
    /// The state of this thread.
    fn here() -> Self {
        Self {
            outline: crate::stroke_geometry::outline_state(),
            lost: crate::lost::counted(),
            marked_frames_left_out: crate::marks::marked_frames_left_out(),
            output: crate::placed_document::output_tries(),
            coord_limit: crate::canvas::coord_limit(),
            reads: crate::placed_document::read_scopes(),
        }
    }

    /// Puts this state on this thread.
    fn set(&self) {
        crate::stroke_geometry::set_outline_state(&self.outline);
        crate::lost::set_counted(self.lost);
        crate::marks::set_marked_frames_left_out(self.marked_frames_left_out);
        crate::placed_document::set_output_tries(self.output.clone());
        crate::canvas::set_coord_limit(self.coord_limit);
        crate::placed_document::set_read_scopes(&self.reads);
    }
}

/// Does `doc` draw deeper than [`MAX_DEPTH`] anywhere: in its layers, in its graph designs or in the
/// original of the pattern being edited, or through the symbols and patterns those use, the symbols that
/// type draws in its lines included? Such a document recurses as deep as [`MAX_DRAWN_DEPTH`] allows, and
/// again for each symbol in a line of type ([`crate::MAX_INLINE_DEPTH`]), which a small stack may not hold,
/// so its exports run on [`with_deep_stack`]. Any other document stays on the thread that asks, as it did
/// before.
pub fn draws_past_max_depth(doc: &Document) -> bool {
    drawn_height(doc, None).is_none_or(|height| height > MAX_DEPTH)
}

/// How deep `doc` draws, as [`draws_past_max_depth`] counts it, and `art`, which has its resources in
/// `doc`. `None` when a symbol or pattern draws itself, or draws deeper than [`MAX_DRAWN_DEPTH`].
fn drawn_height(doc: &Document, art: Option<&Arc<Node>>) -> Option<usize> {
    let heights = heights_by(&doc.symbols, &doc.patterns, uses_with_lines);
    let mut deepest = 0;
    for height in heights.values() {
        deepest = deepest.max((*height)?);
    }
    let original = doc.pattern_edit.as_ref().and_then(|e| e.original.as_ref());
    let roots = doc.layers.iter().chain(doc.graph_designs.iter().map(|g| &g.art)).chain(original.iter().flat_map(|p| &p.art)).chain(art);
    // Without recursion, as the document may be drawn too deep for it here.
    let mut stack: Vec<(&Node, usize)> = roots.map(|n| (&**n, 1)).collect();
    while let Some((n, d)) = stack.pop() {
        let used = uses_with_lines(n).filter_map(|used| heights.get(&used).copied().flatten()).max();
        deepest = deepest.max(d + used.unwrap_or(0));
        stack.extend(held(n).map(|c| (c, d + 1)));
    }
    Some(deepest)
}

/// Does `doc` draw deeper than [`MAX_DEPTH`] ([`draws_past_max_depth`]), or do its symbols and patterns use
/// one another in a chain of more than `levels` ([`nests_art_past`]), with the art of the files it places?
/// The art of a file counts under the deepest object and the longest chain of the document that places it,
/// wherever it is placed there, and the file itself counts as one more of each. The files that count are
/// those read already: no file is read here. A file that places itself has no end.
pub fn draws_deep_with_files(doc: &Document, levels: usize) -> bool {
    let size = size_with_files(doc, None, levels + 1, placed_document::MAX_DEPTH, &mut HashMap::new());
    size.is_none_or(|[height, chain]| height > MAX_DEPTH || chain > levels)
}

/// What [`size_with_files`] gave for each file, by the address of its read, which the map keeps alive.
/// `None` while the file is measured, and for one without a size.
type FileSizes = HashMap<*const ReadDocument, (Arc<ReadDocument>, Option<[usize; 2]>)>;

/// How deep `doc` draws and how long the longest chain of its symbols and patterns is, as
/// [`draws_deep_with_files`] counts them, each document's own chain up to `most`. `file` is the key and the
/// art of the file that `doc` has the resources of. `None` without an end, and with more than `files_left`
/// files placed in one another.
fn size_with_files(doc: &Document, file: Option<(&str, &Arc<Node>)>, most: usize, files_left: usize, sizes: &mut FileSizes) -> Option<[usize; 2]> {
    let (height, chain) = (drawn_height(doc, file.map(|(_, art)| art))?, art_levels(doc, most));
    let mut deepest = [0, 0];
    for (key, read) in placed_document::reads_at_hand(doc, file) {
        let at = Arc::as_ptr(&read);
        let size = match sizes.get(&at) {
            Some((_, size)) => *size,
            None => {
                sizes.insert(at, (read.clone(), None));
                let size = size_with_files(&read.doc, Some((key.as_str(), &read.art)), most, files_left.checked_sub(1)?, sizes);
                sizes.insert(at, (read, size));
                size
            }
        };
        let [height, chain] = size?;
        deepest = [deepest[0].max(height + 1), deepest[1].max(chain + 1)];
    }
    Some([height + deepest[0], chain + deepest[1]])
}

/// Do symbols and patterns of `doc` use one another in a chain of more than `levels`, the symbols that type
/// draws in its lines included? One that uses itself makes a chain without an end.
pub fn nests_art_past(doc: &Document, levels: usize) -> bool {
    art_levels(doc, levels + 1) > levels
}

/// How many symbols and patterns the longest chain of [`nests_art_past`] has in `doc`, counted up to `most`.
fn art_levels(doc: &Document, most: usize) -> usize {
    let mut uses_of: HashMap<Def, HashSet<Def>> = HashMap::new();
    for (def, art) in definitions(&doc.symbols, &doc.patterns) {
        let mut used = HashSet::new();
        // Without recursion, as in [`draws_past_max_depth`].
        let mut stack: Vec<&Node> = art.iter().map(|n| &**n).collect();
        while let Some(n) = stack.pop() {
            used.extend(uses_with_lines(n));
            stack.extend(held(n));
        }
        // (The first of two of one name is the one drawn.)
        uses_of.entry(def).or_insert(used);
    }
    // Those that start a chain of one, then of two, and so on.
    let mut starts: HashSet<Def> = uses_of.keys().copied().collect();
    let mut levels = 0;
    while levels < most && !starts.is_empty() {
        levels += 1;
        starts = uses_of.iter().filter(|(_, used)| !used.is_disjoint(&starts)).map(|(def, _)| *def).collect();
    }
    levels
}

/// Work that needs a deep stack could not get one: no thread with room for it could be started
/// ([`try_with_deep_stack`]). The work did not run. The web has no threads, so it never gets this: its
/// work runs on the caller's stack, as it always has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoDeepStack;

impl std::fmt::Display for NoDeepStack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "this document is nested too deeply to export here: the export needs a thread with more stack room, and none could be started. Ungroup its deepest objects, then try again",
        )
    }
}

impl std::error::Error for NoDeepStack {}

/// Run `f` where recursion has room, as [`try_with_deep_stack`] does. Where no such thread can be started
/// (the web has none, and a thread that can't be created is left out), `f` runs here as it always has, so
/// this is for work that is fine on any stack. Work that can't be, such as an export of a document that
/// draws past [`MAX_DEPTH`], uses [`try_with_deep_stack`], which refuses it instead.
pub fn with_deep_stack<T: Send>(f: impl Fn() -> T + Sync) -> T {
    let f = with_room(f);
    on_deep_thread(&f).unwrap_or_else(f)
}

/// [`with_deep_stack`] for work that can't run on the stack of the thread that asks: where no thread with room
/// for it can be started, the work is refused ([`NoDeepStack`]) and does not run. The web has no threads, so there
/// the work runs on the caller's stack and is not refused. Whether that stack has room for a document of
/// [`MAX_DEPTH`] is not verified on the web: the 16 MB thread and the refusal are native only.
pub fn try_with_deep_stack<T: Send>(f: impl Fn() -> T + Sync) -> Result<T, NoDeepStack> {
    let f = with_room(f);
    #[cfg(target_arch = "wasm32")]
    {
        Ok(f())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        on_deep_thread(&f).ok_or(NoDeepStack)
    }
}

/// `f`, with the memory a test leaves for images on this thread left on the thread that runs it too.
#[cfg(any(test, feature = "image-room"))]
fn with_room<T>(f: impl Fn() -> T + Sync) -> impl Fn() -> T + Sync {
    let room = crate::cmyk::image_room();
    move || crate::cmyk::with_image_room(room, &f)
}

/// `f` as it is, where no test leaves memory for images.
#[cfg(not(any(test, feature = "image-room")))]
fn with_room<T>(f: impl Fn() -> T + Sync) -> impl Fn() -> T + Sync {
    f
}

// Tests: the next starts of a deep thread on this thread fail, as they do where the system has no room for one.
#[cfg(any(test, feature = "deep-thread-fails"))]
thread_local! {
    static DEEP_THREAD_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes the next starts of a deep thread on this thread fail while `on` is set, as they do where the system has no
/// room for a thread: [`try_with_deep_stack`] then refuses its work and [`with_deep_stack`] runs it here. For other
/// crates' tests (dev-dependencies only).
#[cfg(any(test, feature = "deep-thread-fails"))]
pub fn fail_deep_threads(on: bool) {
    DEEP_THREAD_FAILS.set(on);
}

/// Run `f` on a thread of its own with a 16 MB stack (the main thread has 1 MB on Windows): `None` when
/// that thread can't be started, and always on the web, which has no threads. The cancel token in effect
/// here is in effect on that thread too, and the progress `f` reports there reaches the sink in effect
/// here ([`crate::cancel::scope`]). So are the color settings in effect here
/// ([`vectorcraft_color::cms::with_active`]), and the inks `f` turns into RGB there are noted here
/// ([`crate::source_icc::watch_inks`]). The files `f` may read there are those that may be read here
/// ([`crate::placed_document::capture_scope`]). The outlining, counting, output and read state of this
/// crate in effect here is too (what `f` counts or notes there is counted or noted here when it ends; the
/// prepared reads and the kept reads come back the same way). State of the crates above this one is carried
/// by the callers that own it. A panic in `f` goes on to the caller.
#[cfg(not(target_arch = "wasm32"))]
fn on_deep_thread<T: Send>(f: &(impl Fn() -> T + Sync)) -> Option<T> {
    #[cfg(any(test, feature = "deep-thread-fails"))]
    if DEEP_THREAD_FAILS.get() {
        return None;
    }
    use crate::source_icc::Handed;
    let carried = crate::cancel::carried();
    let colors = Handed::over();
    let scoped = crate::placed_document::capture_scope();
    let inherited = Carried::here();
    let threaded = std::thread::scope(|s| {
        let (relay, handover) = crate::cancel::relay();
        let run = move || {
            let mut done = None;
            scoped(&mut || {
                inherited.set();
                done = Some((f(), Carried::here()));
            });
            done
        };
        let work = move || crate::cancel::run_carried(carried, relay, || colors.run(run));
        let thread = std::thread::Builder::new().stack_size(16 << 20).spawn_scoped(s, work).ok()?;
        // Returns once the thread has ended.
        handover.pass_on();
        let (done, inks) = thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        Handed::take_back(inks);
        done
    });
    threaded.map(|(done, ended)| {
        ended.set();
        done
    })
}

/// The web has no threads, so no deep thread is ever started: [`try_with_deep_stack`] runs its work on the caller's stack.
#[cfg(target_arch = "wasm32")]
fn on_deep_thread<T: Send>(_: &(impl Fn() -> T + Sync)) -> Option<T> {
    None
}

/// Is anything in `now` (each `depth` deep) deeper than [`MAX_DEPTH`], or `over` (given its
/// depth)? Without recursion: the trees may be of any depth. With `before` (the same list before
/// an edit, within the caps), only what the edit changed is looked at: a subtree still shared with
/// it, in the same place, is as it was.
fn deeper(now: &[Arc<Node>], before: Option<&[Arc<Node>]>, depth: usize, over: &dyn Fn(&Node, usize) -> bool) -> bool {
    type Pending<'a> = Vec<(&'a Node, Option<&'a Node>, usize)>;
    fn push<'a>(stack: &mut Pending<'a>, now: &'a [Arc<Node>], before: Option<&'a [Arc<Node>]>, depth: usize) {
        for (i, n) in now.iter().enumerate() {
            let was = before.and_then(|b| b.get(i));
            if !was.is_some_and(|w| Arc::ptr_eq(w, n)) {
                stack.push((n, was.map(|w| &**w), depth));
            }
        }
    }
    let mut stack = vec![];
    push(&mut stack, now, before, depth);
    while let Some((n, was, d)) = stack.pop() {
        if d > MAX_DEPTH || over(n, d) {
            return true;
        }
        if let Some(ch) = n.children() {
            push(&mut stack, ch, was.and_then(Node::children).map(Vec::as_slice), d + 1);
        }
        if let Some(m) = &n.extras().mask {
            let was = was.and_then(|w| w.extras().mask.as_ref()).map(|m| std::slice::from_ref(&m.art));
            push(&mut stack, std::slice::from_ref(&m.art), was, d + 1);
        }
    }
    false
}

/// Is anything in `now` (each `depth` deep), the art of opacity masks included, deeper than
/// [`MAX_DEPTH`]?
pub fn nested_deeper(now: &[Arc<Node>], depth: usize) -> bool {
    deeper(now, None, depth, &|_, _| false)
}

/// Most pairs of members a compound shape at the cap may have for its area to be worked out: as
/// many pairs of overlapping paths as `vectorcraft-effects` takes in to draw one.
const MAX_SHAPE_PAIRS: usize = 16_384;

/// Most pairs of path segments the compound shapes at the cap may have together, in one document,
/// for their areas to be worked out. A file may hold any number of shapes whose segments all cross:
/// together they take no longer than one operation at `craft-pathops`' own limit, which counts the
/// pairs that overlap.
const MAX_SHAPE_WORK: usize = 1 << 22;

/// What [`compound_shape_area`] may work out in one document.
struct ShapeLimits {
    /// What is left of [`MAX_SHAPE_WORK`].
    room: usize,
    /// The document's canvas. A member beyond it is left for [`Document::drop_beyond_canvas`],
    /// which would remove the path of the whole shape for it.
    canvas: CanvasKind,
}

/// Does `n` draw, as a member of a group: is it visible, and no guide?
fn draws(n: &Node) -> bool {
    n.visible && !n.is_guide()
}

/// Make `n` a path of `path`, filled under `rule`. It keeps its appearance, and the mark of a
/// clipping path if it has one.
fn become_path(n: &mut Node, path: PathData, rule: FillRule) {
    let clipping = n.is_clipping_path();
    n.kind = NodeKind::Path { path, rule, live: None, clipping: false, guide: false };
    n.set_clipping_path(clipping);
}

/// The area compound shape `n` draws, as `vectorcraft-effects` evaluates it, where its members'
/// own paths tell: each visible member's area combined with the area of those below it by the
/// member's shape mode, the backmost one starting it. `None` when `n` is no compound shape, when a
/// visible member is no path or compound path of paths, has a visible effect (which may reshape it)
/// or reaches beyond the canvas, and when the paths are too many or too complex to combine.
fn compound_shape_area(n: &Node, limits: &mut ShapeLimits) -> Option<PathData> {
    if !n.is_compound_shape() {
        return None;
    }
    let (mut parts, mut modes) = (vec![], vec![]);
    // Each member counts as one segment more, so that many empty ones are limited too.
    let mut segments = 0;
    let pairs = |n: usize| n.saturating_mul(n.saturating_sub(1)) / 2;
    for c in n.children()?.iter().filter(|c| draws(c)) {
        let paths = match &c.kind {
            NodeKind::Compound { children, .. } => children.iter().all(|c| c.path_data().is_some()),
            _ => true,
        };
        if !paths || c.appearance.effects.iter().any(|e| e.visible) {
            return None;
        }
        let (path, rule, _) = crate::blend::node_path(c)?;
        if path.bounds().is_some_and(|b| !limits.canvas.contains_rect(b)) {
            return None;
        }
        segments += 1 + path.subpaths.iter().map(|s| s.segment_count()).sum::<usize>();
        // A member without points takes no part, and does not start the area.
        if !path.is_empty() {
            parts.push((path, rule));
            modes.push(c.extras().shape_mode);
        }
        if pairs(segments) > limits.room || pairs(parts.len()) > MAX_SHAPE_PAIRS {
            return None;
        }
    }
    limits.room -= pairs(segments);
    let parts: Vec<(&PathData, FillRule)> = parts.iter().map(|(p, r)| (p, *r)).collect();
    craft_pathops::try_boolean_n(&parts, |inside| {
        modes.iter().enumerate().fold(false, |area, (i, mode)| {
            // `inside` is ascending.
            let here = inside.binary_search(&i).is_ok();
            match mode {
                _ if i == 0 => here,
                ShapeMode::Add => area || here,
                ShapeMode::Subtract => area && !here,
                ShapeMode::Intersect => area && here,
                ShapeMode::Exclude => area != here,
            }
        })
    })
    .ok()
}

/// Give the opacity, blend mode and isolation of `n`, a group or layer about to be replaced by
/// `held`, to what it held, where that draws the same: when it held one object that draws, and has
/// no fill, stroke, effect or knockout of its own. Several objects would show through one another.
/// `held` may be of any depth: nothing in it is looked into.
fn pass_transparency(n: &Node, held: &mut [Arc<Node>]) {
    let plain = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        && n.knockout == Knockout::Neutral
        && !n.knockout_shape
        && !n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none())
        && !n.appearance.effects.iter().any(|e| e.visible);
    if !plain || n.has_default_transparency() {
        return;
    }
    let mut drawn = held.iter_mut().filter(|c| draws(c));
    let (Some(c), None) = (drawn.next(), drawn.next()) else { return };
    // The object's own blend mode shows only what the group's lets through: two modes, or a mode
    // inside an isolated group, are no one mode.
    if c.knockout_shape || (c.blend != BlendMode::Normal && (n.blend != BlendMode::Normal || n.isolate)) {
        return;
    }
    // Isolation has nothing to do for an object that is not a container, shows no art by name, and
    // whose fills and strokes do not blend. What a container holds can be of any depth, so it isn't
    // looked into, and neither is the art of a symbol, a placed document or a brush.
    let container = c.children().is_some() && !matches!(c.kind, NodeKind::Compound { .. });
    let isolates = n.isolate && (container || c.shows_named_art() || c.blends_through());
    let c = Arc::make_mut(c);
    c.opacity *= n.opacity;
    if n.blend != BlendMode::Normal {
        c.blend = n.blend;
    }
    c.isolate |= isolates;
}

/// Bring `nodes` within the cap. An object that only its opacity mask takes past it stays without
/// the mask. At the cap, a compound path of paths becomes one path of the contours it draws, and a
/// compound shape one path of its area ([`compound_shape_area`]), each with its paint, and a group
/// of one object gives it its transparency ([`pass_transparency`]). Other art is merged as follows.
///
/// Merge what is deeper than [`MAX_DEPTH`] in `nodes` (each `depth` deep) into the group around
/// it: a container at the cap is replaced by what it holds (a clipping group's clipping path and
/// an opacity mask too deep are left out); what it held stays hidden or locked as it was. The
/// first object of a container marked as a clipping path takes its mark. Returns whether anything
/// changed. Recurses no deeper than the cap. With `clips`, one of `nodes` is the clipping path of
/// the object that holds them: the marked one, else the first. With `file`, a clip's clipping path
/// is its first member whatever is marked.
fn limit(nodes: &mut Vec<Arc<Node>>, depth: usize, clips: bool, file: bool, limits: &mut ShapeLimits) -> bool {
    if !nested_deeper(nodes, depth) {
        return false;
    }
    let by_mark = !file && nodes.iter().any(|c| c.is_clipping_path());
    // The list is rebuilt in order rather than spliced in place: replacing one container of many
    // by what it holds would move all the siblings after it each time.
    let mut out = Vec::with_capacity(nodes.len());
    // What is left to look at, the next one last.
    let mut left: Vec<Arc<Node>> = std::mem::take(nodes);
    left.reverse();
    while let Some(mut a) = left.pop() {
        if !nested_deeper(std::slice::from_ref(&a), depth) {
            out.push(a);
            continue;
        }
        let n = Arc::make_mut(&mut a);
        if n.extras().mask.as_ref().is_some_and(|m| nested_deeper(std::slice::from_ref(&m.art), depth + 1)) {
            n.extras_mut().mask = None;
        }
        // Only the mask was too deep: the object holds nothing that could take its place.
        if n.children().is_none_or(Vec::is_empty) {
            out.push(a);
            continue;
        }
        // The members of a compound path have no paint of their own, so it becomes one path of the
        // contours it draws, painted as it was (members made into guides are drawn too). One from a
        // damaged file that holds anything but paths is merged like a group, so nothing is lost.
        if depth == MAX_DEPTH
            && let NodeKind::Compound { children, .. } = &n.kind
            && children.iter().all(|c| c.path_data().is_some())
            && let Some((path, rule, _)) = crate::blend::node_path(n)
        {
            become_path(n, path, rule);
            out.push(a);
            continue;
        }
        if depth < MAX_DEPTH {
            let clips = n.clips();
            if let Some(ch) = n.children_mut() {
                limit(ch, depth + 1, clips, file, limits);
            }
            out.push(a);
            continue;
        }
        let clip = if file { n.clips().then_some(0) } else { n.clipping_path_index() };
        let (visible, locked) = (n.visible, n.locked);
        let area = compound_shape_area(n, limits);
        let clipping = !file && n.is_clipping_path();
        let clips_holder = clips && if by_mark { clipping && !out.iter().any(|c| c.is_clipping_path()) } else { out.is_empty() };
        let mut held = n.children_mut().map(std::mem::take).unwrap_or_default();
        if let Some(k) = clip.filter(|&k| k < held.len()) {
            held.remove(k);
        }
        // The first object of a clipping path that is merged clips in its place. A compound shape
        // that becomes a path keeps the mark.
        if clipping
            && area.is_none()
            && let Some(first) = held.iter_mut().find(|c| !c.is_ruler_guide())
        {
            Arc::make_mut(first).set_clipping_path(true);
        }
        let stays = area.is_some();
        if let Some(area) = area {
            // The members that made the area are in the path now. The others (hidden ones and
            // guides) are kept above it.
            held.retain(|c| !draws(c));
            become_path(n, area, FillRule::NonZero);
            n.appearance.contents_index = None;
            // A clipping path paints its fills and strokes when it is a path, and not when it is a
            // compound shape ([`Node::clip_paint`]).
            if clips_holder {
                n.appearance.items.clear();
            }
            n.extras_mut().compound_shape = false;
        } else if clip.is_none() {
            pass_transparency(n, &mut held);
        }
        for c in &mut held {
            if (!visible && c.visible) || (locked && !c.locked) {
                let c = Arc::make_mut(c);
                c.visible &= visible;
                c.locked |= locked;
            }
        }
        if stays {
            out.push(a);
        }
        // What it held takes its place, and is looked at in its turn.
        left.extend(held.into_iter().rev());
    }
    // The ruler guides of a sublayer merged into its parent layer go above the parent's art, with
    // the parent's own.
    if out.iter().any(|c| c.is_ruler_guide()) {
        let (guides, art): (Vec<_>, Vec<_>) = out.into_iter().partition(|c| c.is_ruler_guide());
        out = art;
        out.extend(guides);
    }
    *nodes = out;
    true
}

/// [`limit`] for art that is one object (a symbol's, a graph design's). The object itself is 1
/// deep, so it stays the one object it is.
fn limit_one(art: &mut Arc<Node>, file: bool, limits: &mut ShapeLimits) -> bool {
    let mut held = vec![art.clone()];
    if limit(&mut held, 1, false, file, limits)
        && let Some(one) = held.pop()
    {
        *art = one;
        return true;
    }
    false
}

/// A symbol (`false`) or a pattern (`true`) of the document, by name: what art draws by name, an
/// instance its symbol's art and a pattern paint its tile's.
pub(crate) type Def<'a> = (bool, &'a str);

/// How deep each symbol's and pattern's art is drawn, the art of the symbols and patterns it uses
/// included (drawn under the object that uses them): `None` for one that uses itself, in its art
/// or through what that uses, or is drawn deeper than [`MAX_DRAWN_DEPTH`].
type Heights<'a> = HashMap<Def<'a>, Option<usize>>;

/// What `n` itself draws by name: the symbol it is an instance of, the patterns that paint it.
pub(crate) fn uses(n: &Node) -> impl Iterator<Item = Def<'_>> {
    let symbol = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => Some((false, symbol.as_str())),
        _ => None,
    };
    symbol.into_iter().chain(crate::swatches::node_paints(n).filter_map(pattern_used))
}

/// The pattern `p` paints with.
pub(crate) fn pattern_used(p: &Paint) -> Option<Def<'_>> {
    match p {
        Paint::Pattern { pattern, .. } => Some((true, pattern.as_str())),
        _ => None,
    }
}

/// [`uses`], and the symbols that `n` draws in its lines of type.
fn uses_with_lines(n: &Node) -> impl Iterator<Item = Def<'_>> {
    let runs = match &n.kind {
        NodeKind::Text(t) => t.runs.as_slice(),
        _ => &[],
    };
    uses(n).chain(runs.iter().filter_map(|r| r.inline.as_ref()).map(|art| (false, art.symbol.as_str())))
}

/// The objects one deeper than `n`: what it holds, and the art of its opacity mask.
fn held(n: &Node) -> impl Iterator<Item = &Node> {
    n.children().into_iter().flatten().chain(n.extras().mask.as_ref().map(|m| &m.art)).map(|c| &**c)
}

/// Each of a document's `symbols` and `patterns` with its art.
fn definitions<'a>(symbols: &'a [Symbol], patterns: &'a [PatternDef]) -> impl Iterator<Item = (Def<'a>, &'a [Arc<Node>])> {
    (symbols.iter().map(|s| ((false, s.name.as_str()), std::slice::from_ref(&s.art))))
        .chain(patterns.iter().map(|p| ((true, p.name.as_str()), &p.art[..])))
}

/// [`Heights`] of a document's `symbols` and `patterns`, with what an object [`uses`].
fn heights<'a>(symbols: &'a [Symbol], patterns: &'a [PatternDef]) -> Heights<'a> {
    heights_by(symbols, patterns, uses)
}

/// [`Heights`] of a document's `symbols` and `patterns`, where an object draws what `uses` gives for it.
/// Without recursion: they may use one another in a chain of any length. Their own art is within
/// [`MAX_DEPTH`].
fn heights_by<'a, U: Iterator<Item = Def<'a>>>(symbols: &'a [Symbol], patterns: &'a [PatternDef], uses: impl Fn(&'a Node) -> U) -> Heights<'a> {
    // Each one's own depth, and what its art uses with the deepest use of each.
    type Own<'a> = (usize, Vec<(Def<'a>, usize)>);
    let mut own: HashMap<Def, Own> = HashMap::new();
    for (def, art) in definitions(symbols, patterns) {
        let (mut deepest, mut used) = (0, HashMap::<Def, usize>::new());
        let mut stack: Vec<(&Node, usize)> = art.iter().map(|n| (&**n, 1)).collect();
        while let Some((n, d)) = stack.pop() {
            deepest = deepest.max(d);
            for u in uses(n) {
                let at = used.entry(u).or_default();
                *at = (*at).max(d);
            }
            stack.extend(held(n).map(|c| (c, d + 1)));
        }
        // (The first of two of one name is the one drawn.)
        own.entry(def).or_insert((deepest, used.into_iter().collect()));
    }
    // Depth first over what uses what. One met again while it is being worked out (`None` in its
    // entry) uses itself.
    let mut found: HashMap<Def, Option<Option<usize>>> = HashMap::new();
    let starts: Vec<Def> = own.keys().copied().collect();
    for start in starts {
        if found.contains_key(&start) {
            continue;
        }
        // (which, the next of its uses to look at, the deepest found so far: `None` once it can't be drawn)
        let mut path: Vec<(Def, usize, Option<usize>)> = vec![(start, 0, own.get(&start).map(|o| o.0))];
        found.insert(start, None);
        while let Some(&(def, next, deepest)) = path.last() {
            let used = own.get(&def).map_or(&[][..], |o| &o.1);
            let Some(&(other, at)) = used.get(next) else {
                // Everything it uses is worked out.
                let deepest = deepest.filter(|d| *d <= MAX_DRAWN_DEPTH);
                found.insert(def, Some(deepest));
                path.pop();
                if let Some((user, next, held)) = path.last_mut() {
                    let at = own.get(user).and_then(|o| o.1.get(next.wrapping_sub(1))).map_or(1, |u| u.1);
                    *held = held.zip(deepest).map(|(h, d)| h.max(at + d));
                }
                continue;
            };
            let known = found.get(&other).copied();
            if known.is_none() && own.contains_key(&other) {
                found.insert(other, None);
            }
            let Some((_, next, deepest)) = path.last_mut() else { break };
            *next += 1;
            match known {
                // Not in the document: it draws nothing.
                None if !own.contains_key(&other) => {}
                None => path.push((other, 0, own.get(&other).map(|o| o.0))),
                Some(Some(Some(d))) => *deepest = deepest.map(|h| h.max(at + d)),
                // It uses itself (it is on the way down here), or can't be drawn.
                Some(None | Some(None)) => *deepest = None,
            }
        }
    }
    found.into_iter().map(|(def, h)| (def, h.flatten())).collect()
}

/// Can't `used`, by an object `depth` deep, be drawn there?
fn undrawable(heights: &Heights, used: Def, depth: usize) -> bool {
    heights.get(&used).is_some_and(|h| h.is_none_or(|h| depth + h > MAX_DRAWN_DEPTH))
}

/// How deep the art of a document's symbols and patterns draws, to measure objects that use them
/// outside the document's layers ([`Self::deepest`]).
#[derive(Clone, Debug, Default)]
pub struct DrawnHeights {
    symbols: HashMap<String, usize>,
    patterns: HashMap<String, usize>,
}

impl DrawnHeights {
    /// The heights of `doc`'s symbols and patterns, as [`Document::too_deep`] counts them: the art
    /// is 1 deep, and what it uses is counted under it. A symbol or pattern that uses itself, or
    /// draws deeper than [`MAX_DRAWN_DEPTH`], has none.
    pub fn of(doc: &Document) -> Self {
        let mut out = Self::default();
        for ((pattern, name), h) in heights(&doc.symbols, &doc.patterns) {
            if let Some(h) = h {
                let map = if pattern { &mut out.patterns } else { &mut out.symbols };
                map.insert(name.to_string(), h);
            }
        }
        out
    }

    /// The deepest `n`, placed `depth` deep, draws: its own objects and the art of their opacity
    /// masks, and under the objects the art of the symbols and patterns they use. A use of a
    /// symbol or pattern without a height ([`Self::of`]) counts as the object alone. `n`'s own
    /// nesting may pass [`MAX_DEPTH`]. Without recursion.
    pub fn deepest(&self, n: &Node, depth: usize) -> usize {
        let mut out = depth;
        let mut stack = vec![(n, depth)];
        while let Some((n, d)) = stack.pop() {
            let used = uses(n).filter_map(|(pattern, name)| if pattern { self.patterns.get(name) } else { self.symbols.get(name) }).max();
            out = out.max(d + used.copied().unwrap_or(0));
            stack.extend(held(n).map(|c| (c, d + 1)));
        }
        out
    }
}

/// Take out of `nodes` (each `depth` deep) the uses `bad` picks (given the depth of the object):
/// an instance goes, a pattern paint becomes no paint. Returns whether anything changed. For trees
/// within [`MAX_DEPTH`].
fn strip(nodes: &mut Vec<Arc<Node>>, depth: usize, bad: &dyn Fn(Def, usize) -> bool) -> bool {
    let any = |n: &Node, d: usize| uses(n).any(|u| bad(u, d));
    let before = nodes.len();
    nodes.retain(|n| !matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if bad((false, symbol.as_str()), depth)));
    let mut changed = nodes.len() != before;
    for n in nodes.iter_mut() {
        if !deeper(std::slice::from_ref(n), None, depth, &any) {
            continue;
        }
        changed = true;
        let n = Arc::make_mut(n);
        if uses(n).any(|u| bad(u, depth)) {
            for p in crate::swatches::node_paints_mut(n) {
                if matches!(p, Paint::Pattern { pattern, .. } if bad((true, pattern.as_str()), depth)) {
                    *p = Paint::None;
                }
            }
        }
        // An opacity mask whose art is such an instance goes with it.
        let mut mask = n.extras().mask.as_ref().map(|m| vec![m.art.clone()]);
        if let Some(art) = &mut mask
            && strip(art, depth + 1, bad)
        {
            match art.pop() {
                Some(art) => {
                    if let Some(m) = n.extras_mut().mask.as_mut() {
                        m.art = art;
                    }
                }
                None => n.extras_mut().mask = None,
            }
        }
        if let Some(ch) = n.children_mut() {
            strip(ch, depth + 1, bad);
        }
    }
    changed
}

/// [`strip`] for art that is one object (a symbol's, a graph design's): an instance alone was the
/// whole art, so an empty group stands in for it.
fn strip_one(art: &mut Arc<Node>, bad: &dyn Fn(Def, usize) -> bool) -> bool {
    let mut held = vec![art.clone()];
    if !strip(&mut held, 1, bad) {
        return false;
    }
    *art = held.pop().unwrap_or_else(|| Arc::new(Node::group(art.id, vec![])));
    true
}

impl Document {
    /// Is anything in the layers nested deeper than [`MAX_DEPTH`], so that [`Self::limit_depth`]
    /// merges some of their objects into the group around them? How deep their symbols and patterns
    /// draw doesn't count.
    pub fn layers_too_deep(&self) -> bool {
        nested_deeper(&self.layers, 1)
    }

    /// Is anything nested deeper than [`MAX_DEPTH`], or drawn deeper than [`MAX_DRAWN_DEPTH`]
    /// (a symbol or pattern that uses itself is), in the art of the layers, symbols, patterns,
    /// graph designs or the original of the pattern being edited? With `before` (this document
    /// before an edit, itself within the caps), only what the edit changed is looked at, and every
    /// use of symbols and patterns when one of them changed.
    pub fn too_deep(&self, before: Option<&Document>) -> bool {
        fn symbol(d: &Document, i: usize) -> Option<&[Arc<Node>]> {
            d.symbols.get(i).map(|s| std::slice::from_ref(&s.art))
        }
        fn pattern(d: &Document, i: usize) -> Option<&[Arc<Node>]> {
            d.patterns.get(i).map(|p| &p.art[..])
        }
        fn design(d: &Document, i: usize) -> Option<&[Arc<Node>]> {
            d.graph_designs.get(i).map(|g| std::slice::from_ref(&g.art))
        }
        fn original(d: &Document) -> Option<&[Arc<Node>]> {
            d.pattern_edit.as_ref()?.original.as_ref().map(|p| &p.art[..])
        }
        // The art nothing draws by name: the layers, the graph designs, the pattern being edited
        // as it was.
        let unnamed = |before: Option<&Document>, over: &dyn Fn(&Node, usize) -> bool| {
            deeper(&self.layers, before.map(|b| &b.layers[..]), 1, over)
                || (0..self.graph_designs.len()).any(|i| design(self, i).is_some_and(|art| deeper(art, before.and_then(|b| design(b, i)), 1, over)))
                || original(self).is_some_and(|art| deeper(art, before.and_then(original), 1, over))
        };
        let nested = |_: &Node, _: usize| false;
        if (0..self.symbols.len()).any(|i| symbol(self, i).is_some_and(|art| deeper(art, before.and_then(|b| symbol(b, i)), 1, &nested)))
            || (0..self.patterns.len()).any(|i| pattern(self, i).is_some_and(|art| deeper(art, before.and_then(|b| pattern(b, i)), 1, &nested)))
        {
            return true;
        }
        if self.symbols.is_empty() && self.patterns.is_empty() {
            return unnamed(before, &nested);
        }
        let heights = heights(&self.symbols, &self.patterns);
        if heights.values().any(Option::is_none) {
            return true;
        }
        // Symbols and patterns draw as deep as before when none changed; else every use of them
        // is looked at again.
        let same = |x: &[Arc<Node>], y: &[Arc<Node>]| x.len() == y.len() && x.iter().zip(y).all(|(x, y)| Arc::ptr_eq(x, y));
        let before = before.filter(|b| {
            b.symbols.len() == self.symbols.len()
                && b.patterns.len() == self.patterns.len()
                && b.symbols.iter().zip(&self.symbols).all(|(x, y)| x.name == y.name && Arc::ptr_eq(&x.art, &y.art))
                && b.patterns.iter().zip(&self.patterns).all(|(x, y)| x.name == y.name && same(&x.art, &y.art))
        });
        let over = |n: &Node, d: usize| uses(n).any(|u| undrawable(&heights, u, d));
        unnamed(before, &over)
    }

    /// [`Self::limit_depth`] → whether objects were merged, and whether uses of symbols and
    /// patterns were left out. With `file`, the first member of each clip is its clipping path
    /// ([`Self::limit_file_depth_noting`]).
    fn limit_depths(&mut self, file: bool) -> (bool, bool) {
        let mut limits = ShapeLimits { room: MAX_SHAPE_WORK, canvas: self.canvas };
        let mut merged = limit(&mut self.layers, 1, false, file, &mut limits);
        for art in self.symbols.iter_mut().map(|s| &mut s.art).chain(self.graph_designs.iter_mut().map(|g| &mut g.art)) {
            merged |= limit_one(art, file, &mut limits);
        }
        let original = self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut());
        for p in self.patterns.iter_mut().chain(original) {
            merged |= limit(&mut p.art, 1, false, file, &mut limits);
        }
        if self.symbols.is_empty() && self.patterns.is_empty() {
            return (merged, false);
        }
        // The symbols and patterns that can't be drawn lose what their art uses: each is then as
        // deep as its own art, and what uses it can be drawn.
        let (symbols, patterns): (Vec<usize>, Vec<usize>) = {
            let heights = heights(&self.symbols, &self.patterns);
            let bad = |def: Def| heights.get(&def).is_some_and(Option::is_none);
            (
                (0..self.symbols.len()).filter(|i| self.symbols.get(*i).is_some_and(|s| bad((false, s.name.as_str())))).collect(),
                (0..self.patterns.len()).filter(|i| self.patterns.get(*i).is_some_and(|p| bad((true, p.name.as_str())))).collect(),
            )
        };
        let mut left_out = !(symbols.is_empty() && patterns.is_empty());
        let all = |_: Def, _: usize| true;
        for i in symbols {
            if let Some(s) = self.symbols.get_mut(i) {
                strip_one(&mut s.art, &all);
            }
        }
        for i in patterns {
            if let Some(p) = self.patterns.get_mut(i) {
                strip(&mut p.art, 1, &all);
            }
        }
        // Then the uses drawn too deep where they are.
        let heights = heights(&self.symbols, &self.patterns);
        let bad = |used: Def, depth: usize| undrawable(&heights, used, depth);
        left_out |= strip(&mut self.layers, 1, &bad);
        for g in &mut self.graph_designs {
            left_out |= strip_one(&mut g.art, &bad);
        }
        if let Some(p) = self.pattern_edit.as_mut().and_then(|pe| pe.original.as_mut()) {
            left_out |= strip(&mut p.art, 1, &bad);
        }
        (merged, left_out)
    }

    /// Bring the document within the caps: merge the objects nested deeper than [`MAX_DEPTH`]
    /// into the group around them, and leave out the uses of symbols and patterns that can't be
    /// drawn (inside their own symbol or pattern, or deeper than [`MAX_DRAWN_DEPTH`]). What an
    /// importer does to what it read. Returns whether anything changed.
    pub fn limit_depth(&mut self) -> bool {
        let (merged, left_out) = self.limit_depths(false);
        merged || left_out
    }

    /// [`Self::limit_depth`], adding [`merged_note`] and [`symbols_note`] to an importer's
    /// `warnings` for what it did, each once however often an import does it.
    pub fn limit_depth_noting(&mut self, warnings: &mut Vec<String>) {
        self.limit_depth_noting_order(warnings, false);
    }

    /// Recover file trees using the first member as the mask, before stale marks are cleared.
    pub fn limit_file_depth_noting(&mut self, warnings: &mut Vec<String>) {
        self.limit_depth_noting_order(warnings, true);
    }

    fn limit_depth_noting_order(&mut self, warnings: &mut Vec<String>, file: bool) {
        let (merged, left_out) = self.limit_depths(file);
        note_once(merged, left_out, warnings);
    }

    /// Brings `nodes` within the caps for a place in this document's layers where each is `depth`
    /// deep (at most [`MAX_DEPTH`]), as [`Self::limit_depth`] does to what the layers hold. The
    /// notes of what it did go to `warnings`, each once. Returns whether anything changed.
    pub fn limit_art_noting(&self, nodes: &mut Vec<Arc<Node>>, depth: usize, warnings: &mut Vec<String>) -> bool {
        let merged = limit(nodes, depth, false, false, &mut ShapeLimits { room: MAX_SHAPE_WORK, canvas: self.canvas });
        let left_out = !(self.symbols.is_empty() && self.patterns.is_empty()) && {
            let heights = heights(&self.symbols, &self.patterns);
            strip(nodes, depth, &|used: Def, at: usize| undrawable(&heights, used, at))
        };
        note_once(merged, left_out, warnings);
        merged || left_out
    }
}

/// Adds [`merged_note`] when objects were `merged`, and [`symbols_note`] when uses of symbols or
/// patterns were `left_out`, to `warnings`, unless it has them.
fn note_once(merged: bool, left_out: bool, warnings: &mut Vec<String>) {
    for note in [merged.then(merged_note), left_out.then(symbols_note)].into_iter().flatten() {
        if !warnings.contains(&note) {
            warnings.push(note);
        }
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::cms;

    use super::*;
    use crate::{CharStyle, InlineArt, NodeId, OpacityMask, TextObject, TextRun};

    /// A thread with a deep stack converts colors as the thread that asked for it does.
    #[test]
    fn a_deep_stack_thread_keeps_the_color_settings() {
        let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
        let green = vectorcraft_color::Color::rgb(0.2, 0.7, 0.3);
        let usual = with_deep_stack(|| green.to_rgb());
        let (here, there) = cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || (green.to_rgb(), with_deep_stack(|| green.to_rgb())));
        assert_ne!(here, usual);
        assert_eq!(there, here);
    }

    /// What the work of a deep stack counts on its thread is counted by the scope that asked for it, and
    /// that scope's own counts are there for the work.
    #[test]
    fn what_a_deep_stack_thread_counts_comes_back_to_the_scope() {
        let ((), lost) = crate::lost::counting(|| {
            crate::lost::count(|l| l.blends += 1);
            with_deep_stack(|| crate::lost::count(|l| l.mockups += 1));
        });
        assert_eq!((lost.mockups, lost.blends), (1, 1));
    }

    /// The placed reads that an output prepares are in scope on a deep stack, as they are on the thread that
    /// prepared them.
    #[test]
    fn prepared_placed_reads_are_in_scope_on_a_deep_stack() {
        let d = doc(nested(0));
        let _reads = d.use_prepared_placed_reads();
        assert!(crate::placed_document::prepared_placed_reads_in_scope());
        assert!(with_deep_stack(crate::placed_document::prepared_placed_reads_in_scope));
    }

    /// Where no deep thread can be started, [`try_with_deep_stack`] refuses the work and does not run it, and
    /// [`with_deep_stack`] runs it here as it always did.
    #[test]
    fn work_that_needs_a_deep_stack_is_refused_where_none_can_be_started() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let runs = AtomicUsize::new(0);
        let work = || {
            runs.fetch_add(1, Ordering::SeqCst);
            7
        };
        assert_eq!(try_with_deep_stack(work), Ok(7));
        DEEP_THREAD_FAILS.set(true);
        let refused = try_with_deep_stack(work);
        let shallow = with_deep_stack(work);
        DEEP_THREAD_FAILS.set(false);
        assert_eq!(refused, Err(NoDeepStack));
        assert_eq!(shallow, 7);
        assert_eq!(runs.load(Ordering::SeqCst), 2, "the refused work did not run, the shallow work ran once");
    }

    /// Work that is nested in a deep thread gets a deep thread of its own, and what it counts comes back to the
    /// scope that asked for it, as the counts of a deep stack do.
    #[test]
    fn nested_deep_work_counts_toward_the_scope_that_asked() {
        let ((), lost) = crate::lost::counting(|| {
            let got = try_with_deep_stack(|| try_with_deep_stack(|| crate::lost::count(|l| l.mockups += 1)));
            assert_eq!(got, Ok(Ok(())));
        });
        assert_eq!(lost.mockups, 1);
    }

    /// Only a document that draws past [`MAX_DEPTH`] is deep, so that the exports of the others stay where
    /// they are asked.
    #[test]
    fn only_a_document_drawing_past_max_depth_is_deep() {
        assert!(!draws_past_max_depth(&doc(nested(MAX_DEPTH - 2))));
        assert!(draws_past_max_depth(&doc(nested(MAX_DEPTH))));
    }

    /// A chain of symbols is as long as the symbols in it, whether an instance or a line of type draws the
    /// next one and however many groups are around it. One that draws itself has no end.
    #[test]
    fn a_chain_of_symbols_is_measured_in_symbols() {
        let typed = |id: u64, name: &str| {
            let mut t = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
            t.runs.push(TextRun::inline(InlineArt::new(name), CharStyle::default()));
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
        };
        for (what, groups, in_type) in [("instances", 0, false), ("instances in groups", 3, false), ("type", 0, true)] {
            for (count, past) in [(9, false), (10, true)] {
                let mut d = Document::new(100.0, 100.0);
                for i in 0..count {
                    let next = format!("s{}", i + 1);
                    let art = match i + 1 == count {
                        true => nested(0),
                        false if in_type => typed(1, &next),
                        false => instance(1, &next),
                    };
                    let art = (0..groups).fold(art, |inner, _| Arc::new(Node::group(NodeId(2), vec![inner])));
                    d.symbols.push(Symbol { dynamic: false, name: format!("s{i}"), art });
                }
                assert_eq!(nests_art_past(&d, 9), past, "{count} symbols, {what}");
            }
        }
        let mut d = Document::new(100.0, 100.0);
        d.symbols.push(Symbol { dynamic: false, name: "a".into(), art: instance(1, "a") });
        assert!(nests_art_past(&d, 9), "a symbol that draws itself");
    }

    /// The symbols and the objects of a placed file count under those of the document that places it, and so
    /// do those of a file in a file. A file that places itself has no end.
    #[test]
    fn placed_files_count_toward_a_deep_document() {
        let placed = |key: &str| crate::PlacedDocument {
            link: crate::LinkInfo::new("part.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 10.0,
            height: 10.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        };
        // `count` symbols in one another around `art`.
        let chained = |count: usize, art: Arc<Node>| {
            let mut d = Document::new(100.0, 100.0);
            let mut art = art;
            for i in 0..count {
                d.symbols.push(Symbol { dynamic: false, name: format!("s{i}"), art });
                art = instance(1, &format!("s{i}"));
            }
            (d, art)
        };
        let shows = |key: &str| Arc::new(Node::new(NodeId(3), NodeKind::PlacedDocument(Box::new(placed(key)))));
        // `d` with the file `key` of the art `art`, which has its resources in `file`.
        let with_file = |mut d: Document, key: &str, (file, art): (Document, Arc<Node>)| {
            d.keep_placed_read(&placed(key), Arc::new(vec![1]), (file, Node::clone(&art), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)));
            d
        };
        // The file is one level itself.
        for (own, in_file, past) in [(0, 8, false), (0, 9, true), (4, 4, false), (5, 4, true)] {
            let (host, _) = chained(own, shows("depth-file"));
            let host = with_file(host, "depth-file", chained(in_file, nested(0)));
            assert!(!nests_art_past(&host, 9), "{own} symbols, {in_file} in the file");
            assert_eq!(draws_deep_with_files(&host, 9), past, "{own} symbols, {in_file} in the file");
        }
        for (in_inner, past) in [(4, false), (5, true)] {
            let (outer, art) = chained(3, shows("depth-inner"));
            let outer = with_file(outer, "depth-inner", chained(in_inner, nested(0)));
            let host = with_file(doc(shows("depth-outer")), "depth-outer", (outer, art));
            assert_eq!(draws_deep_with_files(&host, 9), past, "3 symbols in a file, {in_inner} in the file it places");
        }
        for (levels, past) in [(MAX_DEPTH - 6, false), (MAX_DEPTH, true)] {
            let host = with_file(doc(shows("depth-groups")), "depth-groups", chained(0, nested(levels)));
            assert!(!draws_past_max_depth(&host), "{levels} groups in the file");
            assert_eq!(draws_deep_with_files(&host, 9), past, "{levels} groups in the file");
        }
        // Only the file read for drawing is found again in its own art.
        let own = placed("depth-itself");
        let read = (Document::new(100.0, 100.0), Node::clone(&shows("depth-itself")), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        crate::placed_document::prime(&own, Arc::new(vec![1]), read);
        assert!(draws_deep_with_files(&doc(shows("depth-itself")), 9), "a file that places itself");
    }

    /// A symbol in a line of type is drawn under the type, and so is one in the type of that symbol.
    #[test]
    fn symbols_in_lines_of_type_count_toward_a_deep_document() {
        // `levels` groups around type that draws the symbol `name`.
        let typed = |levels: usize, name: &str| {
            let mut t = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
            t.runs.push(TextRun::inline(InlineArt::new(name), CharStyle::default()));
            let text = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(t))));
            (0..levels).fold(text, |inner, _| Arc::new(Node::group(NodeId(2), vec![inner])))
        };
        let deep = |art: Arc<Node>, symbols: [Arc<Node>; 2]| {
            let mut d = doc(art);
            d.symbols.extend(["a", "b"].into_iter().zip(symbols).map(|(name, art)| Symbol { dynamic: false, name: name.into(), art }));
            draws_past_max_depth(&d)
        };
        // The layer, 14 groups and the type are 16 deep.
        for (levels, past) in [(15, false), (16, true)] {
            assert_eq!(deep(typed(14, "a"), [nested(levels), nested(0)]), past, "one symbol, {levels} groups");
        }
        // The type is 2 deep, and the type in the first symbol is 12 deep.
        for (levels, past) in [(19, false), (20, true)] {
            assert_eq!(deep(typed(0, "a"), [typed(9, "b"), nested(levels)]), past, "a symbol in the type of a symbol, {levels} groups");
        }
        assert!(deep(nested(0), [typed(0, "a"), nested(0)]), "type that draws its own symbol");
    }

    /// A fallback that the work of a deep stack reports is reported to the outline scope that asked for it.
    #[test]
    fn a_lobe_fallback_the_work_of_a_deep_stack_reports_is_reported_to_its_scope() {
        let ((), fallback) = crate::stroke_geometry::with_lobe_fallback(|| with_deep_stack(crate::stroke_geometry::note_lobe_fallback));
        assert!(fallback);
    }

    /// A clip merged at the depth cap loses its first member when read from a file, where a mark
    /// on another member can be stale, and its marked member otherwise.
    #[test]
    fn depth_recovery_uses_file_order_only_for_files() {
        let mut limits = ShapeLimits { room: MAX_SHAPE_WORK, canvas: CanvasKind::Standard };
        for file in [false, true] {
            let leaf = |id| Arc::new(Node::path(NodeId(id), craft_geom::PathData::default(), crate::Appearance::default()));
            let mut marked = leaf(2);
            Arc::make_mut(&mut marked).set_clipping_path(true);
            let mut nodes = vec![Arc::new(Node::new(NodeId(3), NodeKind::Group { children: vec![leaf(1), marked], clip: true }))];
            assert!(limit(&mut nodes, MAX_DEPTH, false, file, &mut limits));
            assert_eq!(nodes.iter().map(|n| n.id.0).collect::<Vec<_>>(), [if file { 2 } else { 1 }]);
            assert!(!limit(&mut nodes, MAX_DEPTH, false, file, &mut limits), "recovery is stable");
        }
    }

    /// A clipping path at the depth cap is merged into its clip, and its first object clips there
    /// though the art lies under it.
    #[test]
    fn what_replaces_a_deep_clipping_path_still_clips() {
        let leaf = |id| Arc::new(Node::path(NodeId(id), craft_geom::PathData::default(), crate::Appearance::default()));
        let mut mask = Node::group(NodeId(2), vec![leaf(3), leaf(4)]);
        mask.set_clipping_path(true);
        let mut nodes = vec![Arc::new(Node::new(NodeId(5), NodeKind::Group { children: vec![leaf(1), Arc::new(mask)], clip: true }))];
        let mut limits = ShapeLimits { room: MAX_SHAPE_WORK, canvas: CanvasKind::Standard };
        assert!(limit(&mut nodes, MAX_DEPTH - 1, false, false, &mut limits));
        let ids: Vec<u64> = nodes[0].children().unwrap().iter().map(|n| n.id.0).collect();
        assert_eq!(ids, [1, 3, 4]);
        assert_eq!(nodes[0].clipping_path().map(|n| n.id), Some(NodeId(3)));
    }

    /// One path in `levels` groups, each holding a second path beside the next group.
    fn nested(levels: usize) -> Arc<Node> {
        let mut id = 0;
        let mut next = || {
            id += 1;
            NodeId(id)
        };
        let path = |id| Arc::new(Node::path(id, Default::default(), Default::default()));
        let mut inner = path(next());
        for _ in 0..levels {
            inner = Arc::new(Node::group(next(), vec![inner, path(next())]));
        }
        inner
    }

    fn doc(art: Arc<Node>) -> Document {
        let mut d = Document::new(100.0, 100.0);
        if let Some(ch) = d.layers.first_mut().and_then(|l| Arc::make_mut(l).children_mut()) {
            ch.push(art);
        }
        d
    }

    #[test]
    fn a_document_at_the_cap_is_left_alone() {
        // The layer, the groups and the path in them: MAX_DEPTH deep.
        let mut d = doc(nested(MAX_DEPTH - 2));
        let before = d.clone();
        assert!(!d.too_deep(None));
        assert!(!d.limit_depth());
        assert_eq!(d, before);
    }

    #[test]
    fn deeper_objects_are_merged_into_the_group_around_them() {
        for levels in [MAX_DEPTH - 1, MAX_DEPTH + 5, 100_000] {
            let mut d = doc(nested(levels));
            assert!(d.too_deep(None) && d.layers_too_deep(), "{levels}");
            assert!(d.limit_depth(), "{levels}");
            assert!(!d.too_deep(None) && !d.layers_too_deep(), "{levels}");
            // Every path is kept, under the layer and the groups down to the cap.
            assert_eq!(d.node_count(), 1 + (MAX_DEPTH - 2) + (levels + 1), "{levels}");
            assert!(!d.limit_depth(), "nothing more to merge");
        }
    }

    #[test]
    fn many_containers_at_the_cap_are_merged_in_order() {
        // A group just above the cap holding many groups of two paths each: every group is
        // replaced by its two paths, in order (in time linear in their number).
        const PAIRS: u64 = 50_000;
        let path = |id| Arc::new(Node::path(NodeId(id), Default::default(), Default::default()));
        let pairs = (0..PAIRS).map(|i| Arc::new(Node::group(NodeId(1_000_000 + i), vec![path(2 * i + 1), path(2 * i + 2)]))).collect();
        let mut art = Arc::new(Node::group(NodeId(500_000), pairs));
        for i in 0..MAX_DEPTH - 3 {
            art = Arc::new(Node::group(NodeId(600_000 + i as u64), vec![art]));
        }
        let mut d = doc(art);
        assert!(d.limit_depth());
        assert!(!d.too_deep(None));
        let holder = d.node(NodeId(500_000)).and_then(Node::children).map(|c| c.iter().map(|c| c.id.0).collect::<Vec<_>>());
        assert_eq!(holder, Some((1..=2 * PAIRS).collect()));
    }

    #[test]
    fn a_clipping_path_and_a_mask_too_deep_are_left_out_and_hidden_art_stays_hidden() {
        let mut inner = Node::new(NodeId(9000), NodeKind::Group { children: vec![nested(0), nested(0)], clip: true });
        inner.visible = false;
        let mut art = Arc::new(inner);
        for i in 0..MAX_DEPTH {
            art = Arc::new(Node::group(NodeId(9001 + i as u64), vec![art]));
        }
        let mut masked = Node::group(NodeId(8000), vec![]);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new((*nested(MAX_DEPTH)).clone(), true)));
        let mut d = doc(art);
        if let Some(ch) = d.layers.first_mut().and_then(|l| Arc::make_mut(l).children_mut()) {
            ch.push(Arc::new(masked));
        }
        assert!(d.limit_depth());
        assert!(!d.too_deep(None));
        let mut leaves = vec![];
        d.walk(|n| {
            if n.children().is_none() {
                leaves.push(n.visible);
            }
        });
        assert_eq!(leaves, [false], "the clipping path is gone, what it clipped is still hidden");
        assert!(d.node(NodeId(8000)).is_some_and(|n| n.extras().mask.is_none()));
    }

    /// An object at the cap whose opacity mask's art is a level deeper stays, without its mask.
    #[test]
    fn an_object_at_the_cap_stays_when_its_mask_is_left_out() {
        let mut masked = Node::path(NodeId(8000), Default::default(), Default::default());
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new((*nested(0)).clone(), true)));
        let mut art = Arc::new(masked);
        for i in 0..MAX_DEPTH - 2 {
            art = Arc::new(Node::group(NodeId(9000 + i as u64), vec![art]));
        }
        let mut d = doc(art);
        assert!(d.limit_depth());
        assert!(!d.too_deep(None));
        assert!(d.node(NodeId(8000)).is_some_and(|n| n.extras().mask.is_none()));
    }

    /// A path at the cap whose opacity mask is too deep stays, painted as it was, without the mask.
    /// One object less deep, it keeps the mask.
    #[test]
    fn an_object_at_the_cap_loses_only_its_mask() {
        let mut masked = (*painted(700, "none")).clone();
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new((*nested(0)).clone(), true)));
        // The layer, the groups and the path in them.
        let mut fits = doc(in_groups(MAX_DEPTH - 3, Arc::new(masked.clone())));
        assert!(!fits.limit_depth());
        assert!(fits.node(NodeId(700)).is_some_and(|n| n.extras().mask.is_some()));

        let mut d = doc(in_groups(MAX_DEPTH - 2, Arc::new(masked.clone())));
        let objects = d.node_count();
        assert!(d.too_deep(None) && d.limit_depth() && !d.too_deep(None));
        assert_eq!(d.node_count(), objects, "no object is lost");
        let kept = d.node(NodeId(700)).expect("the path stays");
        assert!(kept.extras().mask.is_none());
        assert_eq!((&kept.kind, &kept.appearance), (&masked.kind, &masked.appearance));
    }

    /// A compound path at the cap becomes one path with the contours, fill rule and paint it drew
    /// with, hidden members included, and still clips the group it is the clipping path of.
    #[test]
    fn a_compound_path_at_the_cap_becomes_one_path() {
        let square = |id, side| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, side, side));
            Node::path(NodeId(id), path, Default::default())
        };
        let mut hole = square(702, 4.0);
        hole.visible = false;
        let members = vec![Arc::new(square(701, 10.0)), Arc::new(hole)];
        let mut compound = Node::new(NodeId(700), NodeKind::Compound { children: members, rule: craft_geom::FillRule::EvenOdd });
        compound.appearance = painted(1, "none").appearance.clone();
        compound.set_clipping_path(true);
        compound.extras_mut().mask = Some(Box::new(OpacityMask::new((*nested(0)).clone(), true)));

        let clip = Node::new(NodeId(703), NodeKind::Group { children: vec![Arc::new(compound.clone()), Arc::new(square(704, 20.0))], clip: true });
        let mut d = doc(in_groups(MAX_DEPTH - 3, Arc::new(clip)));
        assert!(d.too_deep(None) && d.limit_depth() && !d.too_deep(None));
        let held: Vec<_> = d.node(NodeId(703)).and_then(Node::children).into_iter().flatten().map(|n| n.id).collect();
        assert_eq!(held, [NodeId(700), NodeId(704)], "the whole compound path is still the clipping path");
        let kept = d.node(NodeId(700)).expect("the compound path stays");
        assert!(matches!(kept.kind, NodeKind::Path { rule: craft_geom::FillRule::EvenOdd, .. }), "{:?}", kept.kind);
        assert_eq!(kept.stroke_path(), compound.stroke_path());
        assert_eq!(kept.appearance, compound.appearance);
        assert!(kept.is_clipping_path() && kept.extras().mask.is_none());
    }

    /// A compound path paints and clips with members made into guides, so the path made of it at the
    /// cap is not a guide, which would do neither.
    #[test]
    fn a_compound_path_of_guides_at_the_cap_still_paints() {
        let mut member = Node::path(NodeId(701), Default::default(), Default::default());
        if let NodeKind::Path { guide, .. } = &mut member.kind {
            *guide = true;
        }
        let compound = Node::new(NodeId(700), NodeKind::Compound { children: vec![Arc::new(member)], rule: Default::default() });
        let mut d = doc(in_groups(MAX_DEPTH - 2, Arc::new(compound)));
        assert!(d.limit_depth());
        let kept = d.node(NodeId(700)).expect("the compound path stays");
        assert!(kept.path_data().is_some() && !kept.is_guide());
    }

    /// A compound path of a damaged file that holds a group is merged like a group: the paths in
    /// it are all kept.
    #[test]
    fn a_compound_path_holding_a_group_at_the_cap_keeps_its_paths() {
        let path = |id| Arc::new(Node::path(NodeId(id), Default::default(), Default::default()));
        let members = vec![path(701), Arc::new(Node::group(NodeId(702), vec![path(703)]))];
        let compound = Node::new(NodeId(700), NodeKind::Compound { children: members, rule: Default::default() });
        let mut d = doc(in_groups(MAX_DEPTH - 2, Arc::new(compound)));
        assert!(d.limit_depth() && !d.too_deep(None));
        assert!(d.node(NodeId(701)).is_some() && d.node(NodeId(703)).is_some());
    }

    /// A 10 pt high rectangle from `x0` to `x1`.
    fn bar(id: u64, x0: f64, x1: f64) -> Node {
        Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, 0.0, x1, 10.0)), Default::default())
    }

    /// Compound shape 700, painted, of `members`.
    fn compound_shape(members: Vec<Node>) -> Node {
        let mut shape = Node::group(NodeId(700), members.into_iter().map(Arc::new).collect());
        shape.extras_mut().compound_shape = true;
        shape.appearance = painted(1, "none").appearance.clone();
        shape
    }

    fn effect() -> crate::Effect {
        crate::Effect { id: "distort.transform".into(), params: Default::default(), visible: true }
    }

    /// The group that holds the object given to [`in_group_at_cap`], once the document is limited:
    /// the ids in it.
    fn held(d: &Document) -> Vec<u64> {
        d.node(NodeId(705)).and_then(Node::children).into_iter().flatten().map(|n| n.id.0).collect()
    }

    /// `n` at the cap, in group 705, with the document limited.
    fn in_group_at_cap(n: Node) -> Document {
        let mut d = doc(in_groups(MAX_DEPTH - 3, Arc::new(Node::group(NodeId(705), vec![Arc::new(n)]))));
        assert!(d.too_deep(None) && d.limit_depth() && !d.too_deep(None));
        d
    }

    /// A compound shape at the cap becomes one path of the area its modes make, with its paint.
    #[test]
    fn a_compound_shape_at_the_cap_becomes_one_path_of_its_area() {
        // From 0 to 10 and from 5 to 15: what each mode leaves, and its area.
        for (mode, (x0, x1), area) in [
            (ShapeMode::Add, (0.0, 15.0), 150.0),
            (ShapeMode::Subtract, (0.0, 5.0), 50.0),
            (ShapeMode::Intersect, (5.0, 10.0), 50.0),
            (ShapeMode::Exclude, (0.0, 15.0), 100.0),
        ] {
            let (mut back, mut front) = (bar(701, 0.0, 10.0), bar(702, 5.0, 15.0));
            // The backmost member's mode does not matter.
            back.extras_mut().shape_mode = ShapeMode::Subtract;
            front.extras_mut().shape_mode = mode;
            let shape = compound_shape(vec![back, front]);
            let d = in_group_at_cap(shape.clone());
            assert_eq!(held(&d), [700], "{mode:?}");
            let kept = d.node(NodeId(700)).expect("the shape stays");
            assert_eq!(kept.appearance, shape.appearance, "{mode:?}");
            assert!(!kept.extras().compound_shape);
            let path = kept.path_data().expect("one path");
            let b = path.bounds().expect("an area");
            let off = [b.x0 - x0, b.x1 - x1, b.y0, b.y1 - 10.0, craft_pathops::area(path, FillRule::NonZero) - area];
            assert!(off.iter().fold(0.0, |m: f64, v: &f64| m.max(v.abs())) < 1e-6, "{mode:?}: {off:?}");
        }
    }

    /// A member without points takes no part in the area, under another member or over it.
    #[test]
    fn a_compound_shape_at_the_cap_leaves_out_a_member_without_points() {
        let empty = || Node::path(NodeId(702), PathData::default(), Default::default());
        for (mode, at) in [(ShapeMode::Intersect, 1), (ShapeMode::Subtract, 0)] {
            let mut bar = bar(701, 0.0, 10.0);
            bar.extras_mut().shape_mode = mode;
            let mut members = vec![bar];
            members.insert(at, empty());
            members[at].extras_mut().shape_mode = mode;
            let d = in_group_at_cap(compound_shape(members));
            assert_eq!(held(&d), [700], "{mode:?}");
            let kept = d.node(NodeId(700)).expect("the shape stays");
            let area = craft_pathops::area(kept.path_data().expect("one path"), FillRule::NonZero).abs();
            assert!((area - 100.0).abs() < 1e-6, "{mode:?}: {area}");
        }
    }

    /// A compound path in a compound shape takes part with its hole. A hidden member and a guide
    /// take no part and stay. The shape still clips the group it is the clipping path of, and
    /// paints nothing there, as before.
    #[test]
    fn a_compound_shape_at_the_cap_keeps_what_its_area_leaves_out() {
        let ring = NodeKind::Compound { children: vec![Arc::new(bar(710, 0.0, 10.0)), Arc::new(bar(711, 2.0, 4.0))], rule: FillRule::EvenOdd };
        let (mut hidden, mut guide) = (bar(702, 5.0, 15.0), bar(703, 20.0, 30.0));
        hidden.visible = false;
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let mut shape = compound_shape(vec![hidden, Node::new(NodeId(701), ring), guide]);
        shape.set_clipping_path(true);
        shape.locked = true;
        assert!(shape.clip_paint().fill.is_none());
        let clip = Node::new(NodeId(705), NodeKind::Group { children: vec![Arc::new(shape), Arc::new(bar(704, 0.0, 50.0))], clip: true });
        let mut d = doc(in_groups(MAX_DEPTH - 3, Arc::new(clip)));
        assert!(d.limit_depth() && !d.too_deep(None));
        assert_eq!(held(&d), [700, 702, 703, 704]);
        assert!(d.node(NodeId(702)).is_some_and(|n| !n.visible && n.locked));
        assert!(d.node(NodeId(703)).is_some_and(|n| n.is_guide() && n.locked));
        let kept = d.node(NodeId(700)).expect("the shape stays");
        assert!(kept.is_clipping_path() && kept.locked && kept.clip_paint().fill.is_none());
        let area = craft_pathops::area(kept.path_data().expect("one path"), FillRule::NonZero);
        assert!((area - 80.0).abs() < 1e-6, "{area}");
    }

    /// A compound shape whose area its members' paths alone do not tell, or with too many members
    /// to combine, is merged like a group: every member is kept.
    #[test]
    fn a_compound_shape_at_the_cap_that_cannot_be_combined_keeps_its_members() {
        let mut warped = bar(702, 5.0, 15.0);
        warped.appearance.effects.push(effect());
        let group = Node::group(NodeId(702), vec![]);
        let broken =
            Node::new(NodeId(702), NodeKind::Compound { children: vec![Arc::new(Node::group(NodeId(703), vec![]))], rule: FillRule::NonZero });
        for (member, left) in [(warped, [701, 702]), (group, [701, 702]), (broken, [701, 703])] {
            let d = in_group_at_cap(compound_shape(vec![bar(701, 0.0, 10.0), member]));
            assert_eq!(held(&d), left);
        }
        // 181 members make 16,290 pairs, 182 make 16,471.
        let members = |count: u64| (0..count).map(|i| bar(1000 + i, i as f64 * 20.0, i as f64 * 20.0 + 10.0)).collect();
        assert_eq!(held(&in_group_at_cap(compound_shape(members(181)))), [700]);
        assert_eq!(held(&in_group_at_cap(compound_shape(members(182)))).len(), 182);
    }

    /// The areas of a document's compound shapes share one limit. Two rectangles are 2 members of 4
    /// segments each, 10 in all, and make 45 pairs: with room for 60, the first shape becomes a path
    /// and the second is merged like a group.
    #[test]
    fn compound_shapes_at_the_cap_share_the_room_for_their_areas() {
        let shape = || Arc::new(compound_shape(vec![bar(701, 0.0, 10.0), bar(702, 5.0, 15.0)]));
        let (mut nodes, mut limits) = (vec![shape(), shape()], ShapeLimits { room: 60, canvas: CanvasKind::Standard });
        assert!(limit(&mut nodes, MAX_DEPTH, false, false, &mut limits));
        assert_eq!(nodes.iter().map(|n| n.id.0).collect::<Vec<_>>(), [700, 701, 702]);
        assert_eq!(limits.room, 15);
    }

    /// A compound shape at the cap with a member beyond the canvas is merged like a group, so that
    /// only that member goes when a file is opened.
    #[test]
    fn a_compound_shape_at_the_cap_with_a_member_beyond_the_canvas_keeps_the_others() {
        let far = CanvasKind::Standard.coord_limit() + 1000.0;
        let shape = compound_shape(vec![bar(701, 0.0, 10.0), bar(702, far, far + 10.0)]);
        let mut d = in_group_at_cap(shape.clone());
        assert_eq!(held(&d), [701, 702]);
        assert_eq!(d.drop_beyond_canvas().objects, 1);
        assert_eq!(held(&d), [701]);

        // On an infinite canvas the member is within it, and the shape becomes one path.
        let mut nodes = vec![Arc::new(shape)];
        assert!(limit(&mut nodes, MAX_DEPTH, false, false, &mut ShapeLimits { room: MAX_SHAPE_WORK, canvas: CanvasKind::Infinite }));
        assert_eq!(nodes.iter().map(|n| n.id.0).collect::<Vec<_>>(), [700]);
    }

    /// The one object a group at the cap draws takes the group's transparency, through each group
    /// it is in; the group's hidden objects do not.
    #[test]
    fn the_one_object_of_a_group_at_the_cap_takes_its_transparency() {
        let (mut one, mut hidden) = (bar(701, 0.0, 10.0), bar(702, 5.0, 15.0));
        one.opacity = 0.5;
        hidden.visible = false;
        let mut inner = Node::group(NodeId(703), vec![Arc::new(one), Arc::new(hidden)]);
        inner.opacity = 0.5;
        inner.blend = BlendMode::Multiply;
        let mut outer = Node::group(NodeId(704), vec![Arc::new(inner)]);
        outer.opacity = 0.5;
        let d = in_group_at_cap(outer);
        assert_eq!(held(&d), [701, 702]);
        let look = |id| d.node(NodeId(id)).map(|n| (n.opacity, n.blend, n.isolate));
        assert_eq!(look(701), Some((0.125, BlendMode::Multiply, false)));
        assert_eq!(look(702), Some((1.0, BlendMode::Normal, false)));

        // Isolation has nothing to do for an object that blends with nothing below it.
        let mut isolated = Node::group(NodeId(703), vec![Arc::new(bar(701, 0.0, 10.0))]);
        (isolated.opacity, isolated.isolate) = (0.5, true);
        let d = in_group_at_cap(isolated);
        assert_eq!(d.node(NodeId(701)).map(|n| (n.opacity, n.isolate)), Some((0.5, false)));

        // A path whose own fill blends isolates it as the group around it did, through an inner group.
        let mut fill = bar(701, 0.0, 10.0);
        fill.appearance = painted(1, "none").appearance.clone();
        if let Some(crate::AppearanceItem::Fill(f)) = fill.appearance.items.first_mut() {
            f.blend = BlendMode::Multiply;
        }
        assert!(fill.blends_through());
        let mut inner = Node::group(NodeId(703), vec![Arc::new(fill)]);
        inner.opacity = 0.5;
        let mut fills = Node::group(NodeId(704), vec![Arc::new(inner)]);
        fills.isolate = true;
        let d = in_group_at_cap(fills);
        assert_eq!(d.node(NodeId(701)).map(|n| (n.opacity, n.blend, n.isolate)), Some((0.5, BlendMode::Normal, true)));
    }

    /// The art of a symbol may blend with what is below it, so an instance or type with an inline
    /// graphic isolates it when the group around it did.
    #[test]
    fn what_shows_a_symbol_in_an_isolated_group_at_the_cap_isolates_it() {
        let instance = NodeKind::SymbolInstance { symbol: "Art".into(), xf: Default::default() };
        let mut t = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
        t.runs = vec![TextRun::inline(InlineArt::new("Art"), CharStyle::default())];
        for (name, kind) in [("instance", instance), ("type", NodeKind::Text(Box::new(t)))] {
            for isolate in [false, true] {
                let mut g = Node::group(NodeId(703), vec![Arc::new(Node::new(NodeId(701), kind.clone()))]);
                (g.opacity, g.isolate) = (0.5, isolate);
                let d = in_group_at_cap(g);
                assert_eq!(d.node(NodeId(701)).map(|n| (n.opacity, n.isolate)), Some((0.5, isolate)), "{name}");
            }
        }
    }

    /// Objects keep their own look when a group at the cap holds several, or paints, blends or
    /// knocks out so that no one opacity and blend mode of an object would draw the same.
    #[test]
    fn a_group_at_the_cap_keeps_its_transparency_from_objects_it_would_change() {
        let group = |members: Vec<Node>| {
            let mut g = Node::group(NodeId(703), members.into_iter().map(Arc::new).collect());
            g.opacity = 0.5;
            g
        };
        let one = || bar(701, 0.0, 10.0);
        let blended = || {
            let mut n = one();
            n.blend = BlendMode::Screen;
            n
        };
        let (mut paints, mut warps, mut knocks) = (group(vec![one()]), group(vec![one()]), group(vec![one()]));
        paints.appearance = painted(1, "none").appearance.clone();
        warps.appearance.effects.push(effect());
        knocks.knockout = Knockout::On;
        let (mut blends, mut isolates) = (group(vec![blended()]), group(vec![blended()]));
        blends.blend = BlendMode::Multiply;
        isolates.isolate = true;
        let two = group(vec![one(), bar(702, 5.0, 15.0)]);
        for (case, g) in [("two", two), ("paints", paints), ("warps", warps), ("knocks", knocks), ("blends", blends), ("isolates", isolates)] {
            assert_eq!(in_group_at_cap(g).node(NodeId(701)).map(|n| n.opacity), Some(1.0), "{case}");
        }
        // The object's own blend mode shows through a group that has only an opacity.
        let d = in_group_at_cap(group(vec![blended()]));
        assert_eq!(d.node(NodeId(701)).map(|n| (n.opacity, n.blend)), Some((0.5, BlendMode::Screen)));
    }

    #[test]
    fn an_edit_is_checked_by_what_it_changed() {
        let before = doc(nested(MAX_DEPTH - 2));
        let mut wrapped = before.clone();
        if let Some(ch) = wrapped.layers.first_mut().and_then(|l| Arc::make_mut(l).children_mut()) {
            let all = std::mem::take(ch);
            ch.push(Arc::new(Node::group(NodeId(7000), all)));
        }
        assert!(wrapped.too_deep(Some(&before)), "the same art, one deeper");
        let mut beside = before.clone();
        if let Some(ch) = beside.layers.first_mut().and_then(|l| Arc::make_mut(l).children_mut()) {
            ch.push(nested(3));
        }
        assert!(!beside.too_deep(Some(&before)));
        assert!(!before.too_deep(Some(&before)));
    }

    #[test]
    fn symbols_and_patterns_are_limited_too() {
        let mut d = Document::new(10.0, 10.0);
        d.symbols.push(crate::Symbol { dynamic: false, name: "s".into(), art: nested(MAX_DEPTH + 3) });
        assert!(d.too_deep(None) && !d.layers_too_deep(), "only the symbol is too deep");
        assert!(d.limit_depth());
        assert!(!d.too_deep(None));
        assert!(d.symbols.first().is_some_and(|s| s.art.children().is_some()), "still one object");
    }

    fn design(art: Arc<Node>) -> crate::GraphDesign {
        crate::GraphDesign { name: "g".into(), art }
    }

    /// Pattern editing of `p`, whose art was `art`.
    fn editing(art: Arc<Node>) -> Option<crate::PatternEdit> {
        Some(crate::PatternEdit { pattern: "p".into(), layer: NodeId(1), original: Some(crate::PatternDef::new("p", vec![art])) })
    }

    /// The one object of the first graph design, or of the original of the pattern being edited.
    fn kept_art(d: &Document) -> &Arc<Node> {
        let original = d.pattern_edit.iter().filter_map(|pe| pe.original.as_ref()).flat_map(|p| &p.art);
        d.graph_designs.iter().map(|g| &g.art).chain(original).next().expect("the art is still there")
    }

    /// Puts art in a document where only a graph design or only pattern editing's original holds it.
    type Place = fn(&mut Document, Arc<Node>);
    const PLACES: [(&str, Place); 2] =
        [("graph design", |d, art| d.graph_designs = vec![design(art)]), ("pattern being edited", |d, art| d.pattern_edit = editing(art))];

    #[test]
    fn graph_designs_and_the_original_of_an_edited_pattern_are_limited_too() {
        for (what, place) in PLACES {
            let mut before = Document::new(10.0, 10.0);
            place(&mut before, nested(MAX_DEPTH - 1));
            assert!(!before.too_deep(None) && !before.clone().limit_depth(), "{what}: at the cap");
            let mut d = before.clone();
            place(&mut d, nested(MAX_DEPTH + 3));
            assert!(d.too_deep(None), "{what}");
            assert!(d.too_deep(Some(&before)), "{what}: an edit that nests it deeper");
            let mut warnings = vec![];
            d.limit_depth_noting(&mut warnings);
            assert_eq!(warnings, [merged_note()], "{what}");
            assert!(!d.too_deep(None), "{what}");
            let mut paths = 0;
            kept_art(&d).walk(&mut |n: &Node| paths += usize::from(n.children().is_none()));
            assert_eq!(paths, MAX_DEPTH + 4, "{what}: every path is kept, in the one object");
        }
        // A second design is looked at too, beside one an edit left as it was.
        let mut before = Document::new(10.0, 10.0);
        before.graph_designs = vec![design(nested(1))];
        let mut after = before.clone();
        after.graph_designs.push(design(nested(MAX_DEPTH)));
        assert!(after.too_deep(Some(&before)));
        // So is every object of the original.
        let mut d = Document::new(10.0, 10.0);
        d.pattern_edit = editing(nested(1));
        let original = d.pattern_edit.as_mut().and_then(|pe| pe.original.as_mut()).expect("the original");
        original.art.push(nested(MAX_DEPTH));
        assert!(d.too_deep(None) && d.limit_depth() && !d.too_deep(None));
    }

    #[test]
    fn graph_designs_and_the_original_of_an_edited_pattern_lose_what_is_drawn_too_deep() {
        // s0 draws as deep as anything may, so nothing can hold it; s1 draws 4 less, so an instance
        // of it can be 4 deep.
        let mut base = symbols(MAX_DRAWN_DEPTH / 4, 3, "none");
        base.layers.clear();
        assert!(!base.too_deep(None));
        for (what, place) in PLACES {
            let mut fits = base.clone();
            place(&mut fits, in_groups(3, instance(1, "s1")));
            assert!(!fits.too_deep(None) && !fits.clone().limit_depth(), "{what}");
            let mut d = fits.clone();
            place(&mut d, Arc::new(Node::group(NodeId(5), vec![instance(1, "s0"), instance(2, "s1")])));
            assert!(d.too_deep(None) && d.too_deep(Some(&fits)), "{what}");
            let mut warnings = vec![];
            d.limit_depth_noting(&mut warnings);
            assert_eq!(warnings, [symbols_note()], "{what}");
            assert!(!d.too_deep(None), "{what}");
            let left: Vec<_> = kept_art(&d).children().into_iter().flatten().map(|n| n.id).collect();
            assert_eq!(left, [NodeId(2)], "{what}: only the instance drawn too deep goes");
            // An edit of a symbol alone can make the art that uses it draw too deep.
            let mut before = symbols(MAX_DRAWN_DEPTH / 4 - 1, 3, "none");
            before.layers.clear();
            place(&mut before, instance(1, "s0"));
            let mut after = before.clone();
            let last = after.symbols.last_mut().expect("the last symbol");
            last.art = in_groups(4, last.art.clone());
            assert!(!before.too_deep(None) && after.too_deep(Some(&before)), "{what}");
        }
        // One object deeper than an instance of s1 can be.
        let mut d = base.clone();
        d.graph_designs = vec![design(in_groups(4, instance(1, "s1")))];
        assert!(d.too_deep(None));
        // A design that is nothing but such an instance stays, as an empty group.
        let mut d = base.clone();
        d.graph_designs = vec![design(instance(1, "s0"))];
        assert!(d.limit_depth() && !d.too_deep(None));
        assert_eq!(d.graph_designs.len(), 1);
        assert!(d.graph_designs[0].art.children().is_some_and(|c| c.is_empty()) && d.graph_designs[0].art.id == NodeId(1));
    }

    #[test]
    fn graph_designs_and_the_original_of_an_edited_pattern_lose_pattern_paints_drawn_too_deep() {
        // q0 is painted with q1 and so on, each tile `last` or MAX_DEPTH deep.
        let chain = |last: usize| {
            let mut d = Document::new(10.0, 10.0);
            for i in 0..4 {
                let deep = if i == 3 { last } else { MAX_DEPTH };
                let tile = in_groups(deep - 1, painted(2, &format!("q{}", i + 1)));
                d.patterns.push(crate::PatternDef::new(&format!("q{i}"), vec![tile]));
            }
            d
        };
        for (what, place) in PLACES {
            // Together one less than anything may draw: an object of its own can be painted with q0.
            let mut before = chain(MAX_DEPTH - 1);
            place(&mut before, painted(1, "q0"));
            assert!(!before.too_deep(None) && !before.clone().limit_depth(), "{what}");
            // An edit of the last tile alone makes the paint draw too deep.
            let mut after = before.clone();
            after.patterns = chain(MAX_DEPTH).patterns;
            assert!(after.too_deep(Some(&before)), "{what}");
            let mut warnings = vec![];
            after.limit_depth_noting(&mut warnings);
            assert_eq!(warnings, [symbols_note()], "{what}");
            assert!(!after.too_deep(None), "{what}");
            assert_eq!(uses(kept_art(&after)).count(), 0, "{what}: the object is kept without the paint");
        }
    }

    /// `art` in `levels` groups.
    fn in_groups(levels: usize, art: Arc<Node>) -> Arc<Node> {
        (0..levels).fold(art, |art, _| Arc::new(Node::group(NodeId(4), vec![art])))
    }

    fn instance(id: u64, of: &str) -> Arc<Node> {
        Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: of.into(), xf: Default::default() }))
    }

    /// `count` symbols, each `levels` groups around an instance of the next; the last one's of `last`.
    fn symbols(count: usize, levels: usize, last: &str) -> Document {
        let mut d = doc(instance(1, "s0"));
        for i in 0..count {
            let mut art = instance(2, &if i + 1 < count { format!("s{}", i + 1) } else { last.to_string() });
            for _ in 0..levels {
                art = Arc::new(Node::group(NodeId(3), vec![art]));
            }
            d.symbols.push(crate::Symbol { dynamic: false, name: format!("s{i}"), art });
        }
        d
    }

    fn instances(d: &Document) -> usize {
        let mut n = 0;
        let mut count = |x: &Node| n += usize::from(matches!(x.kind, NodeKind::SymbolInstance { .. }));
        d.walk(&mut count);
        d.symbols.iter().for_each(|s| s.art.walk(&mut count));
        n
    }

    #[test]
    fn symbols_in_symbols_are_drawn_only_so_deep() {
        // Three objects deep each (two groups and the instance), under the instance on the layer.
        let fits = MAX_DRAWN_DEPTH / 3 - 1;
        let mut d = symbols(fits, 2, "none");
        assert!(!d.too_deep(None) && !d.limit_depth());
        let mut d = symbols(fits + 2, 2, "none");
        assert!(d.too_deep(None));
        let before = instances(&d);
        assert!(d.limit_depth() && !d.too_deep(None));
        assert!(instances(&d) < before && instances(&d) > 0, "only the instances drawn too deep go");
        // A chain of any length is measured, not walked by recursion.
        let mut d = symbols(100_000, 0, "none");
        assert!(d.too_deep(None) && d.limit_depth() && !d.too_deep(None));
    }

    #[test]
    fn art_is_limited_for_the_depth_it_goes_to() {
        // s0 draws one object less deep than is allowed: its instance fits only 1 deep.
        let mut d = symbols(1, MAX_DEPTH - 1, "s1");
        while d.symbols.len() < MAX_DRAWN_DEPTH / MAX_DEPTH {
            let i = d.symbols.len();
            // The last one is a path, one object less deep.
            let last = i + 1 == MAX_DRAWN_DEPTH / MAX_DEPTH;
            let mut art = if last { painted(4, "none") } else { instance(4, &format!("s{}", i + 1)) };
            for _ in 0..MAX_DEPTH - 1 - usize::from(last) {
                art = Arc::new(Node::group(NodeId(5), vec![art]));
            }
            d.symbols.push(crate::Symbol { dynamic: false, name: format!("s{i}"), art });
        }
        let mut warnings = vec![];
        for (depth, kept) in [(1, 1), (2, 0), (3, 0)] {
            let mut art = vec![instance(6, "s0")];
            assert_eq!(d.limit_art_noting(&mut art, depth, &mut warnings), kept == 0, "{depth}");
            assert_eq!(art.len(), kept, "{depth}");
        }
        assert_eq!(warnings, [symbols_note()], "each note once");
        // Groups around a path, which is MAX_DEPTH deep in the first place and merged in the next.
        for (depth, merged) in [(3, false), (4, true)] {
            let mut art = vec![nested(MAX_DEPTH - 3)];
            assert_eq!(d.limit_art_noting(&mut art, depth, &mut warnings), merged, "{depth}");
            assert!(!nested_deeper(&art, depth), "{depth}");
        }
        assert_eq!(warnings, [symbols_note(), merged_note()]);
    }

    /// An import can bring its document within the caps again after it adds objects.
    #[test]
    fn a_document_limited_twice_has_the_note_once() {
        let mut d = Document::new(10.0, 10.0);
        let mut warnings = vec![];
        for id in [1, 2] {
            d.layers = vec![Arc::new(Node::group(NodeId(id), vec![nested(MAX_DEPTH + 3)]))];
            assert!(d.too_deep(None), "{id}");
            d.limit_depth_noting(&mut warnings);
            assert!(!d.too_deep(None), "{id}");
        }
        assert_eq!(warnings, [merged_note()]);
    }

    #[test]
    fn a_symbol_holding_itself_loses_the_instance() {
        for (count, last) in [(1, "s0"), (3, "s0"), (3, "s1")] {
            let mut d = symbols(count, 1, last);
            assert!(d.too_deep(None), "{count} {last}");
            let mut warnings = vec![];
            d.limit_depth_noting(&mut warnings);
            assert_eq!(warnings, [symbols_note()]);
            assert!(!d.too_deep(None), "{count} {last}");
            assert_eq!(d.symbols.len(), count, "every symbol is kept");
            assert!(d.symbols.iter().all(|s| s.art.children().is_some()), "the art is still a group");
        }
        // An edit that makes one hold itself is seen, whatever else stayed as it was.
        let before = symbols(2, 1, "none");
        let mut after = before.clone();
        after.symbols[1].art = Arc::new(Node::group(NodeId(9), vec![instance(8, "s0")]));
        assert!(!before.too_deep(None) && after.too_deep(Some(&before)));
    }

    /// A path painted with the pattern named `with`.
    fn painted(id: u64, with: &str) -> Arc<Node> {
        let fill = Paint::Pattern { pattern: with.into(), xf: Default::default() };
        Arc::new(Node::path(NodeId(id), Default::default(), crate::Appearance::basic(fill, Paint::None, 0.0)))
    }

    fn pattern_fills(d: &Document) -> usize {
        let mut n = 0;
        d.visit_paints(&mut |p| n += usize::from(matches!(p, Paint::Pattern { .. })));
        n
    }

    #[test]
    fn a_pattern_painting_its_own_tile_loses_the_paint() {
        // One that paints its own tile; two that paint each other's; one in a symbol it holds.
        let itself = |d: &mut Document| d.patterns.push(crate::PatternDef::new("p", vec![painted(2, "p")]));
        let each_other = |d: &mut Document| {
            d.patterns.push(crate::PatternDef::new("p", vec![painted(2, "q")]));
            d.patterns.push(crate::PatternDef::new("q", vec![painted(3, "p")]));
        };
        let through_a_symbol = |d: &mut Document| {
            d.patterns.push(crate::PatternDef::new("p", vec![instance(2, "s")]));
            d.symbols.push(crate::Symbol { dynamic: false, name: "s".into(), art: painted(3, "p") });
        };
        for make in [&itself as &dyn Fn(&mut Document), &each_other, &through_a_symbol] {
            let mut d = doc(painted(1, "p"));
            make(&mut d);
            assert!(d.too_deep(None));
            let mut warnings = vec![];
            d.limit_depth_noting(&mut warnings);
            assert_eq!(warnings, [symbols_note()]);
            assert!(!d.too_deep(None));
            assert_eq!(pattern_fills(&d), 1, "the object on the layer keeps its pattern");
        }
        // A pattern whose tile is painted with another is fine.
        let mut d = doc(painted(1, "p"));
        d.patterns.push(crate::PatternDef::new("p", vec![painted(2, "q")]));
        d.patterns.push(crate::PatternDef::new("q", vec![painted(3, "none")]));
        assert!(!d.too_deep(None) && !d.limit_depth());
    }

    #[test]
    fn drawn_heights_measure_objects_outside_the_layers() {
        // s0 holds s1 two groups deep, which holds s2, which holds an instance of nothing known:
        // s2 draws 3 deep, s1 6 and s0 9.
        let d = symbols(3, 2, "none");
        let heights = DrawnHeights::of(&d);
        let on_layer = instance(1, "s0");
        assert_eq!(heights.deepest(&on_layer, 2), 2 + 9);
        // An object's own nesting and its mask's art count past MAX_DEPTH.
        let mut deep = Node::group(NodeId(5), vec![nested(MAX_DEPTH + 10)]);
        deep.extras_mut().mask = Some(Box::new(OpacityMask::new((*instance(6, "s2")).clone(), true)));
        assert_eq!(heights.deepest(&deep, 1), 1 + 1 + MAX_DEPTH + 10);
        let shallow = Node::group(NodeId(5), vec![instance(7, "s1")]);
        assert_eq!(heights.deepest(&shallow, 100), 101 + 6);
        // A symbol that holds itself has no height, so its instance counts alone.
        let looped = DrawnHeights::of(&symbols(2, 1, "s0"));
        assert_eq!(looped.deepest(&instance(1, "s0"), 2), 2);
    }
}
