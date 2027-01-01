#[path = "paint.rs"]
mod paint;
#[path = "stacked.rs"]
mod stacked;

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use super::ai::PaintRoom;
use super::layers::closed_where_ends_meet;
use super::slots::{
    Content, MAX_PAIRS, OUTLINE_REACH, OutOfWork, PAGE_TYPE_LEFT_OUT, PAGE_TYPE_UNCHECKED, PageType, SlotInfo, assign, box_with_line, covered,
    extent, join_pieces, letters, lines_of_letters, matched_box, path_glyph_box, private_use, region_boxes, word_pieces, words,
};
use super::{Affine, Arc, Node, NodeId, NodeKind, Point, Rect, Story, TextKind, Texts};

/// A slot's type made from the file's text document, and roughly where it lies on the document.
pub(super) type Made = (Box<Node>, Option<Rect>);

/// The stories of a file's text document as its text objects name them, each decoded once however
/// many name it, with their sizes known before they are decoded.
pub(super) struct StoryReads<'a> {
    texts: Option<&'a Texts>,
    sizes: BTreeMap<u32, Option<(usize, usize)>>,
    read: BTreeMap<u32, Option<Arc<Story>>>,
    /// What the notes say about the type made from these stories, in the layers, the opacity masks
    /// and the symbols together.
    pub(super) notes: TypeNotes,
}

/// What [`make_slots`] and [`blank_frame`] changed or left out of the type they made, added up over
/// every call for a file.
#[derive(Default)]
pub(super) struct TypeNotes {
    /// How many text objects got a taller frame for their first line, and for their last lines.
    taller: usize,
    deeper: usize,
    tabs_left_out: bool,
    kinsoku_left_out: bool,
    mojikumi_left_out: bool,
    paints_left_out: bool,
    font_names_cut: bool,
}

impl TypeNotes {
    /// Adds what `other` says, about other type of the file.
    pub(super) fn merge(&mut self, other: &Self) {
        self.taller += other.taller;
        self.deeper += other.deeper;
        self.tabs_left_out |= other.tabs_left_out;
        self.kinsoku_left_out |= other.kinsoku_left_out;
        self.mojikumi_left_out |= other.mojikumi_left_out;
        self.paints_left_out |= other.paints_left_out;
        self.font_names_cut |= other.font_names_cut;
    }

    /// Counts the paragraph settings and paints left out of `story`, which a text object has just been
    /// made from (making it can leave out more tab stops and paints, see [`Story::tabs_left_out`] and
    /// [`Story::paints_left_out`]).
    fn left_out_of(&mut self, story: &Story) {
        self.paints_left_out |= story.paints_left_out();
        self.tabs_left_out |= story.tabs_left_out();
        self.kinsoku_left_out |= story.kinsoku_sets_left_out();
        self.mojikumi_left_out |= story.mojikumi_sets_left_out();
        self.font_names_cut |= story.font_names_cut();
    }

    /// Adds the notes to `warn`, each once for the file, with the whole count.
    pub(super) fn add_to(&self, warn: &mut Vec<String>) {
        if self.taller > 0 {
            warn.push(format!(
                "area type in frames too short for a line of the font it shows in got taller frames ({}): their type wouldn't show otherwise",
                self.taller
            ));
        }
        if self.deeper > 0 {
            warn.push(format!(
                "area type whose last lines the file sets in frames too short for them here got taller frames ({}): those lines wouldn't show otherwise",
                self.deeper
            ));
        }
        for (left_out, note) in [
            (self.tabs_left_out, crate::import::ate::TABS_LEFT_OUT),
            (self.kinsoku_left_out, crate::import::ate::KINSOKU_SETS_LEFT_OUT),
            (self.mojikumi_left_out, crate::import::ate::MOJIKUMI_SETS_LEFT_OUT),
            (self.paints_left_out, super::ai::TYPE_PAINTS_LEFT_OUT),
            (self.font_names_cut, super::ai::FONT_NAMES_CUT),
        ] {
            // Legacy text has the same note on its tab stops. The symbols and the layers share the room
            // for paints, so the file has that note once.
            if left_out && !warn.iter().any(|w| w == note) {
                warn.push(note.into());
            }
        }
    }
}

impl<'a> StoryReads<'a> {
    /// The stories of `texts`: none without a text document.
    pub(super) fn of(texts: Option<&'a Texts>) -> Self {
        Self { texts, sizes: BTreeMap::new(), read: BTreeMap::new(), notes: TypeNotes::default() }
    }

    /// Stories of these `sizes`, by their numbers, none of which can be read.
    #[cfg(test)]
    pub(super) fn of_sizes(sizes: &[(u32, usize)]) -> Self {
        Self { sizes: sizes.iter().map(|(n, size)| (*n, Some((1, *size)))).collect(), ..Self::of(None) }
    }

    /// The frames and size of the story slot `info` names ([`Texts::story_size`]).
    pub(super) fn size(&mut self, info: &SlotInfo) -> Option<(usize, usize)> {
        let n = info.story?;
        *self.sizes.entry(n).or_insert_with(|| self.texts?.story_size(n as usize))
    }

    /// The sizes of the stories `infos` name, added up for each slot.
    pub(super) fn size_of_all<'i>(&mut self, infos: impl IntoIterator<Item = &'i SlotInfo>) -> usize {
        infos.into_iter().filter_map(|i| self.size(i)).fold(0, |sum, (_, size)| sum.saturating_add(size))
    }

    /// The story each of `infos` names, where the text document makes it.
    pub(super) fn stories(&mut self, infos: &[SlotInfo]) -> Vec<Option<Arc<Story>>> {
        let story = |i: &SlotInfo| {
            let n = i.story?;
            self.read.entry(n).or_insert_with(|| self.texts?.story(n as usize).map(Arc::new)).clone()
        };
        infos.iter().map(story).collect()
    }

    /// What `f` makes from the stories, the type it makes being measured and dropped ([`Texts::measured`]).
    pub(super) fn measured<T>(&self, f: impl FnOnce() -> T) -> T {
        match self.texts {
            Some(texts) => texts.measured(f),
            None => f(),
        }
    }

    /// The room that the file has now for the paints of its type ([`Texts::paint_room`]).
    pub(super) fn paint_room(&self) -> Option<PaintRoom> {
        self.texts?.paint_room()
    }

    /// Puts that room back to `room`, where the type made since is dropped ([`Texts::set_paint_room`]).
    pub(super) fn set_paint_room(&self, room: Option<PaintRoom>) {
        if let Some(texts) = self.texts {
            texts.set_paint_room(room);
        }
    }

    /// The own scale ([`Story::own_scale`]) of the text object made from frame `frame` of story
    /// `story`, once [`Self::stories`] has read it.
    pub(super) fn own_scale(&self, story: u32, frame: usize) -> Option<f64> {
        self.read.get(&story)?.as_ref()?.own_scale(frame)
    }

    /// How much of its text the file shows in `t`, made from story `story` ([`Story::shown_text`]).
    pub(super) fn shown_text(&self, story: u32, t: &vectorcraft_doc::TextObject) -> Option<vectorcraft_doc::ShownText> {
        self.read.get(&story)?.as_ref()?.shown_text(t)
    }
}

/// Match page objects to the nearest slot that `open` (the slots whose type wasn't made) has and
/// whose story describes them, including hidden slots. Fails once `work` runs out, as a slot not looked at
/// could be nearer than those found.
fn match_page_objects(
    lines: &[Option<Vec<(String, Point)>>],
    open: &[bool],
    shown: &[Vec<Arc<Node>>],
    mut work: usize,
) -> Result<Vec<Option<usize>>, OutOfWork> {
    let mut owner = vec![None; shown.len()];
    let slots: Vec<_> = lines
        .iter()
        .zip(open)
        .enumerate()
        .filter(|(_, (_, open))| **open)
        .filter_map(|(k, (l, _))| Some((k, lines_of_letters(l.as_ref()?))))
        .filter(|(_, l)| !l.is_empty())
        .collect();
    if slots.is_empty() {
        return Ok(owner);
    }
    let objects: Vec<Vec<PageType>> = shown.iter().map(|object| object.iter().filter_map(|n| PageType::of(n)).collect()).collect();
    let mut pairs: Vec<(f64, usize, usize)> = vec![];
    for (k, l) in &slots {
        for (j, object) in objects.iter().enumerate() {
            let mut nearest: Option<f64> = None;
            for piece in object {
                nearest = piece.along(l, &mut work)?.into_iter().chain(nearest).min_by(f64::total_cmp);
            }
            pairs.extend(nearest.map(|d| (d, *k, j)));
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, k, j) in pairs {
        if let Some(o) = owner.get_mut(j).filter(|o| o.is_none()) {
            *o = Some(k);
        }
    }
    Ok(owner)
}

fn frame_text_from_art(info: &SlotInfo, node: &mut Node, region: &mut Option<Rect>) {
    if let (Some(path), NodeKind::Text(text)) = (&info.art_path, &mut node.kind) {
        let size = text.runs.iter().map(|r| r.style.size).fold(0.0, f64::max);
        match &mut text.kind {
            TextKind::Area { .. } => {
                // The object's path is on the page; turned area type keeps its frame in its own
                // (turned) space.
                let own = path.transformed(text.xf.inverse());
                text.reframe(own);
                *region = path.bounds();
            }
            TextKind::OnPath { path: on, .. } => {
                // Stretched or mirrored type on a path keeps its path in its own space, and stands
                // off it by as much as the stretch takes it. The brackets are places on the frame's
                // path: an own path that is the same curve drawn from another anchor would carry
                // them elsewhere, so the frame's path is kept, with its start and direction, as the
                // page draws it (#13186).
                let own = closed_where_ends_meet(path.clone()).transformed(text.xf.inverse());
                if !redrawn_from_elsewhere(on, &own) {
                    *on = own;
                }
                let reach = size * 1.5 * text.xf.spectral_norm();
                *region = path.bounds().map(|r| r.inflate(reach, reach));
            }
            TextKind::Point => {}
        }
    }
}

/// How near (in points) an own path's control points must lie to its frame's for the two to count
/// as one curve ([`redrawn_from_elsewhere`]).
const SAME_CURVE: f64 = 0.05;

/// The most segments an own path is compared with its frame's in [`redrawn_from_elsewhere`]: type
/// paths have far fewer, and a longer one keeps its own path, as before.
const MAX_SAME_CURVE_SEGMENTS: usize = 512;

/// Is `own`, a text object's own path in the art, the closed curve of `frame`, the text document's
/// path for it, drawn from another anchor (either way round)? Each is one closed subpath; the same
/// segments, in turn from some anchor, forwards or backwards, with their control points within
/// [`SAME_CURVE`], make the same curve. A straight segment counts as its ends, wherever its handles
/// lie along it, and a segment that goes nowhere (no point of it farther than [`SAME_CURVE`] from its
/// start, such as a line back to the start before the path closes) isn't counted. An own path that
/// starts at the frame's start anchor is not one, even when it runs the other way: nothing yet shows
/// whether the page follows the frame or the own path there, so it is taken as before.
fn redrawn_from_elsewhere(frame: &craft_geom::PathData, own: &craft_geom::PathData) -> bool {
    use kurbo::PathSeg;
    let cubics = |p: &craft_geom::PathData| -> Option<Vec<[Point; 4]>> {
        let [sub] = p.subpaths.as_slice() else { return None };
        if !sub.closed || sub.anchors.len() > MAX_SAME_CURVE_SEGMENTS {
            return None;
        }
        // Handles on the chord between its ends make a straight segment.
        let straight = |c: &[Point; 4]| {
            let line = kurbo::Line::new(c[0], c[3]);
            [c[1], c[2]].iter().all(|h| kurbo::ParamCurveNearest::nearest(&line, *h, 1e-9).distance_sq.sqrt() <= SAME_CURVE)
        };
        let c: Vec<[Point; 4]> = p
            .to_bezpath()
            .segments()
            .map(|s| match s {
                PathSeg::Line(l) => [l.p0, l.p0, l.p1, l.p1],
                PathSeg::Quad(q) => {
                    let c = q.raise();
                    [c.p0, c.p1, c.p2, c.p3]
                }
                PathSeg::Cubic(c) => [c.p0, c.p1, c.p2, c.p3],
            })
            .map(|c| if straight(&c) { [c[0], c[0], c[3], c[3]] } else { c })
            .filter(|c| c.iter().any(|p| p.distance(c[0]) > SAME_CURVE))
            .collect();
        let finite = c.iter().flatten().all(|p| p.x.is_finite() && p.y.is_finite());
        (finite && c.len() >= 2).then_some(c)
    };
    // The paths' own first anchors, before any short segment is left out of the comparison.
    let start = |p: &craft_geom::PathData| p.subpaths.first().and_then(|s| s.anchors.first()).map(|a| a.p);
    match (start(frame), start(own)) {
        (Some(a), Some(b)) if a.distance(b) > SAME_CURVE => {}
        _ => return false,
    }
    let (Some(f), Some(o)) = (cubics(frame), cubics(own)) else { return false };
    if f.len() != o.len() {
        return false;
    }
    let near = |a: &[Point; 4], b: &[Point; 4]| a.iter().zip(b).all(|(p, q)| p.distance(*q) <= SAME_CURVE);
    let back: Vec<[Point; 4]> = o.iter().rev().map(|c| [c[3], c[2], c[1], c[0]]).collect();
    let n = f.len();
    // Only the anchors where the frame's first segment could start are tried.
    [&o, &back].into_iter().any(|o| (0..n).filter(|&k| near(&f[0], &o[k])).any(|k| (0..n).all(|i| near(&f[i], &o[(i + k) % n]))))
}

/// Each of `infos`' slots' type made from the file's text document, once: `None` where the text
/// document can't make it (no story, a frame of a kind it doesn't read, type with no size, no text).
/// What the notes say about that type is added to `notes`.
pub(super) fn make_slots(
    infos: &[SlotInfo],
    stories: &[Option<Arc<Story>>],
    template: Option<(f64, f64)>,
    to_doc: Affine,
    notes: &mut TypeNotes,
    mut bind_fonts: impl FnMut(&mut vectorcraft_doc::TextObject) -> bool,
) -> Vec<Option<Made>> {
    // Which of them are set in fonts of the file.
    let mut bound = vec![false; infos.len()];
    let mut made: Vec<Option<Made>> = infos
        .iter()
        .zip(&mut bound)
        .enumerate()
        .map(|(k, (info, bound))| {
            let t = template?;
            let story = stories.get(k)?.as_ref()?;
            let mut node = story.node(NodeId(0), info.frame, t, to_doc)?;
            if let NodeKind::Text(text) = &mut node.kind {
                *bound = bind_fonts(text);
            }
            notes.left_out_of(story);
            let (node, region) = placed(info, story, node, t, to_doc);
            Some((Box::new(node), region))
        })
        .collect();
    share_line_shift(infos, stories, &mut made);
    // Each frame is fitted with its lines at their final height.
    for ((story, made), bound) in stories.iter().zip(&mut made).zip(bound) {
        let (Some(story), Some((node, _))) = (story, made) else { continue };
        let NodeKind::Text(text) = &mut node.kind else { continue };
        notes.taller += usize::from(story.fit_first_line(text));
        notes.deeper += usize::from(story.fit_last_lines(text));
        if bound {
            crate::import::file_fonts::remeasure(text);
        }
    }
    made
}

/// The file keeps where the lines of a story's first frame are, and those of no other. The frames after
/// it in `made`, the type of the slots `infos` with their `stories`, set their lines as much lower as
/// the first one does ([`Story::place_first_line`]) where they have its First Baseline with its measure
/// and its vertical alignment, are area type and have no saved shift of their own.
fn share_line_shift(infos: &[SlotInfo], stories: &[Option<Arc<Story>>], made: &mut [Option<Made>]) {
    let mut shifts: BTreeMap<u32, vectorcraft_doc::LineShift> = BTreeMap::new();
    for ((info, story), made) in infos.iter().zip(stories).zip(made.iter()) {
        if info.frame == 0
            && story.as_ref().is_some_and(|s| s.has_line_starts())
            && let (Some(index), Some((node, _))) = (info.story, made)
            && let NodeKind::Text(t) = &node.kind
            && matches!(t.kind, TextKind::Area { .. })
            && let Some(shift) = t.area.line_shift
        {
            shifts.insert(index, shift);
        }
    }
    for (info, made) in infos.iter().zip(made) {
        if info.frame > 0
            && let Some(shift) = info.story.and_then(|index| shifts.get(&index))
            && let Some((node, _)) = made
            && let NodeKind::Text(t) = &mut node.kind
            && matches!(t.kind, TextKind::Area { .. })
            && t.area.line_shift.is_none()
            && (t.area.first_baseline, t.area.measure()) == (shift.first_baseline, shift.first_baseline_measure)
            && t.area.vertical_align == shift.vertical_align
        {
            t.area.line_shift = Some(*shift);
        }
    }
}

/// The empty text object that a slot of a story that draws nothing in an area frame or on a path comes in
/// as, placed as [`make_slots`] places made type: its frame or path, the object's own where it has one
/// ([`Story::blank_frame_node`]). `None` for any other slot. The settings left out of its paragraphs
/// are added to `notes`, as made type's are.
pub(super) fn blank_frame(info: &SlotInfo, story: &Story, template: (f64, f64), to_doc: Affine, notes: &mut TypeNotes) -> Option<Made> {
    let node = story.blank_frame_node(NodeId(0), info.frame, template, to_doc)?;
    notes.left_out_of(story);
    let (node, region) = placed(info, story, node, template, to_doc);
    Some((Box::new(node), region))
}

/// `node`, made from `story` for slot `info`, placed where the file has it, with the region it
/// draws in: the first line where the file has it, in the text document's frame (that of a copied
/// object is its original's, as its lines are); area type and type on a path in the object's own
/// frame (the text document's frame of a copied object keeps its original's path); type on a path
/// flipped as its frame keeps it.
fn placed(info: &SlotInfo, story: &Story, mut node: Node, template: (f64, f64), to_doc: Affine) -> (Node, Option<Rect>) {
    let mut region = story.region(template, to_doc);
    story.place_first_line(&mut node, info.frame, template, to_doc);
    frame_text_from_art(info, &mut node, &mut region);
    story.flip_on_path(&mut node, info.frame);
    story.space_on_path(&mut node, info.frame, to_doc);
    (node, region)
}

/// Does the file's text document make the type of every slot that shows (at least one does)? Type
/// that a look draws doesn't count: only the page has it.
pub(super) fn readable_all(infos: &[SlotInfo], made: &[Option<Made>]) -> bool {
    let counted = |i: &SlotInfo| i.shown && i.look.is_none();
    infos.iter().any(counted) && infos.iter().zip(made).all(|(i, m)| !counted(i) || m.is_some())
}

/// Is slot `k` one of a blank story (nothing but spaces and line ends)? The page has no type for such a
/// story.
fn blank_slot(stories: &[Option<Arc<Story>>], k: usize) -> bool {
    stories.get(k).and_then(Option::as_ref).is_some_and(|s| s.is_blank())
}

/// Does every slot that shows (at least one does) have made type or a blank story ([`blank_slot`])?
/// Type that a look draws doesn't count, as in [`readable_all`].
pub(super) fn made_or_blank(infos: &[SlotInfo], stories: &[Option<Arc<Story>>], made: &[Option<Made>]) -> bool {
    let counted = |i: &SlotInfo| i.shown && i.look.is_none();
    infos.iter().any(counted) && infos.iter().zip(made).enumerate().all(|(k, (i, m))| !counted(i) || m.is_some() || blank_slot(stories, k))
}

/// Does made type that shows have any characters?
pub(super) fn shows_made_words(infos: &[SlotInfo], made: &[Option<Made>]) -> bool {
    infos.iter().zip(made).any(|(i, m)| i.shown && m.as_ref().is_some_and(|(node, _)| !plain_text(node).trim().is_empty()))
}

/// The places in `shown` of the page's pieces with a word that no made type where they draw
/// has by itself (two made text objects joined may spell it), and with more of a sign or mark
/// than the made type there has: the "-" of "-2014" where "20" and "14" are made. [`spelling`] leaves
/// those characters out of the word comparisons. A sign or mark with spaces around it ("- 2014") is
/// compared too, unless the made type spells it another way: one made text object has all the piece's
/// letters and digits, or the word beside it and another mark to stand for it ([`marks_have_makers`]).
/// Pieces with only signs or marks are missing if made type, with the room strokes round it take,
/// covers less than half of them, or if the made type itself does and has fewer of one of them. Made
/// type draws in the two boxes it has in `boxes` ([`region_boxes`]), not between them. Pieces already
/// kept aren't looked at.
/// The second result says whether the check was left unfinished.
fn words_with_unmade_marks(
    shown: &[Vec<Arc<Node>>],
    content: &[Content],
    boxes: &[Option<[Rect; 2]>],
    stories: &[Option<Arc<Story>>],
    shown_in_frames: &std::collections::HashMap<usize, String>,
    kept: &BTreeMap<usize, Vec<bool>>,
) -> (Vec<(usize, usize)>, bool) {
    let mut pieces = vec![];
    for (j, object) in shown.iter().enumerate() {
        for (k, node) in object.iter().enumerate() {
            if kept.get(&j).is_some_and(|pieces| pieces[k]) {
                continue;
            }
            let text = plain_text(node);
            if text.chars().any(is_mark) {
                pieces.push((j, k, node, text));
                if content.len().saturating_mul(pieces.len()) > MAX_PAIRS {
                    return (vec![], true);
                }
            }
        }
    }
    // How many of each sign or mark a text has.
    let marks = |text: &str| {
        let mut counts: BTreeMap<char, usize> = BTreeMap::new();
        for c in text.chars().filter(|&c| is_mark(c)) {
            *counts.entry(c).or_default() += 1;
        }
        counts
    };
    // Only made type that shows counts: a frame of a flowed story with the text it shows
    // (`shown_in_frames`), other type with its story's text (a later frame of a thread holds none
    // itself), once a story however many of its frames the piece is on.
    let made: Vec<MadeText> = content
        .iter()
        .enumerate()
        .filter_map(|(k, c)| {
            let Content::Made(node, Some(region), _) = c else { return None };
            let drawn = region_boxes(boxes, k, *region);
            let in_frame = shown_in_frames.get(&k);
            let story = stories.get(k).and_then(Option::as_ref).filter(|_| in_frame.is_none());
            let text = match (in_frame, story) {
                (Some(shown), _) => std::borrow::Cow::Borrowed(shown.as_str()),
                (None, Some(story)) => story.characters().into(),
                (None, None) => plain_text(node).into(),
            };
            Some(MadeText { drawn, story: story.map(Arc::as_ptr), spelled: spelling(&text), marks: marks(&text), words: Default::default(), text })
        })
        .collect();
    let mut budget = MAX_PAIRS;
    let mut found = vec![];
    for (j, k, node, text) in pieces {
        let Some(r) = node.visual_bounds() else { continue };
        let frames = || made.iter().filter(|m| m.drawn.iter().any(|b| !b.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(r).is_zero_area()));
        let mut seen = std::collections::HashSet::new();
        let near: Vec<_> = frames().filter(|m| m.story.is_none_or(|s| seen.insert(s))).collect();
        // Do the made texts together have fewer of one of `counts`' marks? `None` past the budget.
        let too_few = |counts: BTreeMap<char, usize>, budget: &mut usize| {
            for (c, mut left) in counts {
                for m in &near {
                    *budget = budget.checked_sub(1)?;
                    left = left.saturating_sub(m.marks.get(&c).copied().unwrap_or(0));
                    if left == 0 {
                        break;
                    }
                }
                if left > 0 {
                    return Some(true);
                }
            }
            Some(false)
        };
        if !text.chars().any(char::is_alphanumeric) {
            let half = 0.5 * r.area().max(1e-9);
            let inside = |reach: f64| frames().map(|m| area_in(m.drawn.map(|b| b.inflate(reach, reach)), r)).sum::<f64>();
            let mut unmade = inside(OUTLINE_REACH) < half;
            if !unmade && inside(0.0) < half {
                let Some(missing) = too_few(marks(&text), &mut budget) else { return (found, true) };
                unmade = missing;
            }
            if unmade {
                found.push((j, k));
            }
            continue;
        }
        // Does one made text have all of `spelled`? `None` past the budget.
        let in_one = |spelled: &str, budget: &mut usize| {
            for m in &near {
                *budget = budget.checked_sub(m.spelled.len().saturating_add(spelled.len()).max(1))?;
                if m.spelled.contains(spelled) {
                    return Some(true);
                }
            }
            Some(false)
        };
        // The marks no made text has by a word: those that stand apart from the letters and digits (the
        // "-" of "- 2014"), and those of the words that only made texts joined may spell.
        let mut needed = std::collections::BTreeSet::new();
        for word in word_pieces(&text).filter(|w| w.chars().any(|c| !c.is_alphanumeric())) {
            let spelled = spelling(word);
            if !spelled.is_empty() {
                let Some(whole) = in_one(&spelled, &mut budget) else { return (found, true) };
                if whole {
                    continue;
                }
            }
            needed.extend(word.chars().filter(|&c| is_mark(c)));
        }
        if needed.is_empty() {
            continue;
        }
        // They are counted with the same marks elsewhere in the piece: a made mark is one of the page's,
        // not two. The made type may spell them another way: one made text has all the piece's letters
        // and digits, or each has a made mark to stand for it ([`marks_have_makers`]).
        let counts = marks(&text).into_iter().filter(|(c, _)| needed.contains(c)).collect();
        let Some(missing) = too_few(counts, &mut budget) else { return (found, true) };
        if missing {
            let Some(whole) = in_one(&spelling(&text), &mut budget) else { return (found, true) };
            if !whole {
                let Some(made) = marks_have_makers(&text, &needed, &near, &mut budget) else { return (found, true) };
                if !made {
                    found.push((j, k));
                }
            }
        }
    }
    (found, false)
}

/// The area of `r` that lies in either of two boxes.
fn area_in(boxes: [Rect; 2], r: Rect) -> f64 {
    let [a, b] = boxes.map(|x| x.intersect(r));
    a.area() + b.area() - a.intersect(b).area()
}

/// Made type that shows, as [`words_with_unmade_marks`] compares it with the page's.
struct MadeText<'a> {
    /// The two boxes it draws in ([`region_boxes`]), without the room strokes round it take.
    drawn: [Rect; 2],
    /// The story it has all the text of, to tell the frames of one story: not set for a frame that has
    /// only the text it shows.
    story: Option<*const Story>,
    text: std::borrow::Cow<'a, str>,
    /// Its text as [`spelling`] has it.
    spelled: String,
    /// How many of each sign or mark it has.
    marks: BTreeMap<char, usize>,
    /// Its words, once they are looked for ([`MadeText::words`]).
    words: std::cell::OnceCell<std::collections::BTreeSet<String>>,
}

impl MadeText<'_> {
    /// The [`spelling`] of each of the text's words, those without letters or digits left out.
    fn words(&self) -> &std::collections::BTreeSet<String> {
        // A line break within a paragraph is a control character.
        let words = || self.text.split(char::is_control).flat_map(word_pieces).map(spelling).filter(|w| !w.is_empty()).collect();
        self.words.get_or_init(words)
    }
}

/// Is `c` a sign or mark: not a letter, a digit, a space or a line break?
fn is_mark(c: char) -> bool {
    !c.is_alphanumeric() && !c.is_whitespace() && !c.is_control()
}

/// The made marks a mark of the page can take in [`marks_have_makers`], in the order the marks have
/// their turns.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Maker {
    /// The same mark of made type that has the word it is part of, if there is one left.
    Own,
    /// The same mark, if there is one left: it isn't looked for.
    Spare,
    /// The same mark, or another of made type that has a word it stands with.
    Any,
}

/// Can every sign or mark of the page's `text` that is one of `needed` be given a mark of the made
/// texts in `near`, each made mark given once? A mark takes the same mark of any made text, or another
/// mark of a made text that has the word the mark stands with: the one it is part of, or the nearest
/// on either side of it. A made text that spells that word within others counts when no made text has
/// the word by itself, or when the page draws a longer word of it in parts, of which that word is one:
/// its "- 55 55" can be the made "+5555", also beside a made "55". The page's "- 5555 USD" is the made
/// "+ 5555" and "USD"; its "- 5555 77 %" isn't the made "++5555" and "77", as nothing made with "77"
/// stands for the "%". `None` past the budget.
fn marks_have_makers(text: &str, needed: &std::collections::BTreeSet<char>, near: &[&MadeText], budget: &mut usize) -> Option<bool> {
    let words: Vec<(&str, String)> = word_pieces(text).map(|w| (w, spelling(w))).collect();
    // The nearest word with letters or digits before each word, and after it.
    let nearest = |words: &mut dyn Iterator<Item = usize>, spelled: &[(&str, String)]| {
        let mut last = None;
        let mut found = vec![None; spelled.len()];
        for w in words {
            found[w] = last;
            if !spelled[w].1.is_empty() {
                last = Some(w);
            }
        }
        found
    };
    let before = nearest(&mut (0..words.len()), &words);
    let after = nearest(&mut (0..words.len()).rev(), &words);
    // Does the page draw the made word `whole` in parts, one of them its word at `part`: do words next to
    // each other, that one among them, spell it? `None` past the budget.
    let in_parts = |whole: &str, part: usize, budget: &mut usize| {
        // From that word backwards, as long as the words up to it are no longer than `whole`: then the
        // words that spell `whole` don't end before it.
        let mut length = 0;
        for first in (0..=part).rev() {
            *budget = budget.checked_sub(1)?;
            length += words[first].1.len();
            if length > whole.len() {
                break;
            }
            if words[first].1.is_empty() {
                continue;
            }
            let mut rest = whole;
            for (_, spelled) in &words[first..] {
                *budget = budget.checked_sub(1)?;
                let Some(after) = rest.strip_prefix(spelled.as_str()) else { break };
                rest = after;
                if rest.is_empty() {
                    return Some(true);
                }
            }
        }
        Some(false)
    };
    // By spelling: the made texts that have a word, and the longer words of the others that have it
    // within them, to be looked for on the page.
    type Having<'a> = (Vec<bool>, Vec<(usize, &'a str)>);
    let mut spellings: BTreeMap<&str, Having> = BTreeMap::new();
    // The made texts that have a word a mark of `needed` stands with, by the word's place, where that
    // place tells: for the others `spellings` has them.
    let mut makers: BTreeMap<usize, Vec<bool>> = BTreeMap::new();
    // The page's marks: which, the made ones each can take, and the places of the words it stands with.
    let mut signs: Vec<(char, Maker, [Option<usize>; 2])> = vec![];
    for (w, (word, spelled)) in words.iter().enumerate() {
        let with = if spelled.is_empty() { [before[w], after[w]] } else { [Some(w), None] };
        for c in word.chars().filter(|&c| is_mark(c)) {
            let needed = needed.contains(&c);
            for beside in with.into_iter().flatten().filter(|_| needed) {
                if makers.contains_key(&beside) {
                    continue;
                }
                let part = words[beside].1.as_str();
                let (has, longer) = match spellings.entry(part) {
                    Entry::Occupied(known) => known.into_mut(),
                    Entry::Vacant(new) => {
                        *budget = budget.checked_sub(near.len())?;
                        let mut has: Vec<bool> = near.iter().map(|m| m.words().contains(part)).collect();
                        let by_itself = has.contains(&true);
                        let mut longer = vec![];
                        for (t, m) in near.iter().enumerate() {
                            if has[t] {
                                continue;
                            }
                            *budget = budget.checked_sub(m.spelled.len().saturating_add(part.len()).max(1))?;
                            if by_itself {
                                longer.extend(m.words().iter().filter(|w| w.contains(part)).map(|w| (t, w.as_str())));
                            } else {
                                has[t] = m.spelled.contains(part);
                            }
                        }
                        new.insert((has, longer))
                    }
                };
                if longer.is_empty() {
                    continue;
                }
                *budget = budget.checked_sub(near.len().saturating_add(longer.len()))?;
                let mut has = has.clone();
                for &(t, whole) in longer.iter() {
                    has[t] = has[t] || in_parts(whole, beside, budget)?;
                }
                makers.insert(beside, has);
            }
            let maker = match (needed, spelled.is_empty()) {
                (false, _) => Maker::Spare,
                (true, false) => Maker::Own,
                (true, true) => Maker::Any,
            };
            signs.push((c, maker, with));
        }
    }
    // The made marks: the text each is in, and how many of it.
    let mut supply: Vec<(usize, char, usize)> = vec![];
    for (t, m) in near.iter().enumerate() {
        *budget = budget.checked_sub(m.marks.len())?;
        supply.extend(m.marks.iter().map(|(&c, &n)| (t, c, n)));
    }
    signs.sort_by_key(|(_, maker, _)| *maker);
    let fits = |(c, maker, with): &(char, Maker, [Option<usize>; 2]), (t, made, _): &(usize, char, usize)| {
        let of = |w: &usize| makers.get(w).or_else(|| spellings.get(words[*w].1.as_str()).map(|(has, _)| has));
        let has = || with.iter().flatten().any(|w| of(w).is_some_and(|has| has[*t]));
        match maker {
            Maker::Own => c == made && has(),
            Maker::Spare => c == made,
            Maker::Any => c == made || has(),
        }
    };
    // Each mark in turn takes a made one that is left, or one whose taker can take another instead. One
    // that has a made mark keeps one.
    let mut taken: Vec<Option<usize>> = vec![None; signs.len()];
    let mut takers: Vec<Vec<usize>> = vec![vec![]; supply.len()];
    let mut gone = std::collections::BTreeSet::new();
    let mut turns: std::collections::VecDeque<usize> = (0..signs.len()).collect();
    while let Some(sign) = turns.pop_front() {
        let (c, maker, _) = signs[sign];
        if maker == Maker::Spare && gone.contains(&c) {
            continue;
        }
        // Who asked for each made mark first.
        let mut from: BTreeMap<usize, usize> = BTreeMap::new();
        let mut asked = vec![sign];
        let mut next = 0;
        let mut free = None;
        'search: while let Some(&who) = asked.get(next) {
            next += 1;
            let mut full = vec![];
            for (s, made) in supply.iter().enumerate() {
                *budget = budget.checked_sub(1)?;
                if from.contains_key(&s) || !fits(&signs[who], made) {
                    continue;
                }
                from.insert(s, who);
                if takers[s].len() < made.2 {
                    free = Some(s);
                    break 'search;
                }
                full.push(s);
            }
            for s in full {
                *budget = budget.checked_sub(takers[s].len())?;
                asked.extend(&takers[s]);
            }
        }
        if free.is_none() {
            match maker {
                // Any other made mark will do, after the marks that have their own.
                Maker::Own => {
                    signs[sign].1 = Maker::Any;
                    turns.push_back(sign);
                }
                Maker::Spare => {
                    gone.insert(c);
                }
                Maker::Any => return Some(false),
            }
        }
        while let Some((s, who)) = free.and_then(|s| Some((s, *from.get(&s)?))) {
            takers[s].push(who);
            free = taken[who].replace(s);
            if let Some(given_up) = free {
                *budget = budget.checked_sub(takers[given_up].len())?;
                takers[given_up].retain(|t| *t != who);
            }
        }
    }
    Some(true)
}

/// The note that the page's type went into the text objects in the order the page paints it.
const IN_PAINTING_ORDER: &str = "the text is on the layers in the order the page paints it, so a text object may be in another group than it was";

/// Actual flowed glyph regions of visible threaded paths, by their story and frame.
pub(super) type FlowedPathMatches = Vec<((u32, usize), FlowedRegion)>;

/// The visible share of a flowed path and the glyphs that drew it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FlowedRegion {
    pub text: String,
    pub glyphs: Rect,
}

/// Each slot's made type, where its slot is (the page's type that shows isn't put anywhere, but for
/// the type of the copies that looks draw, see [`fill_look_slots`], and type no made type takes).
/// Shown made type with none of the page's type where it draws is weighed against the page (see
/// `prune_unseen`). The page's shown type that no made type takes goes by painting order
/// into the shown slots of blank stories, so that it still shows; with no such slot, or without
/// `blanks_open`, it is left out with a note in `warn`. The page's type that made type takes never goes into a blank story's slot:
/// it would be there twice, over the art above the made type (#13834). [`fill_hidden`] puts hidden
/// page type into hidden slots whose type isn't made, by painting order (`pages`: the page's text
/// objects that show and that don't).
pub(super) fn made_only(
    infos: &[SlotInfo],
    stories: &[Option<Arc<Story>>],
    made: Vec<Option<Made>>,
    pages: [&[Vec<Arc<Node>>]; 2],
    blanks_open: bool,
    warn: &mut Vec<String>,
) -> (Vec<Content>, FlowedPathMatches) {
    let [shown, hidden] = pages;
    // Every text object that shows has made type or a blank story: each made one is matched with the
    // page's type where it draws.
    let (mut content, boxes, kept) = made_content(infos, made, true);
    // The page's type where no made type draws, in the copies that looks draw, is theirs (past
    // `MAX_PAIRS` comparisons it isn't looked for).
    let looks = infos.iter().any(|i| i.shown && i.look.is_some());
    let mut taken = std::collections::HashSet::new();
    if looks && infos.len().saturating_mul(shown.len()) <= MAX_PAIRS {
        let spelled: Vec<String> =
            content.iter().map(|c| if let Content::Made(node, ..) = c { spelling(&plain_text(node)) } else { String::new() }).collect();
        // Past the word searches, type where made type draws is taken to be that type. Here type on a
        // path draws where it did before its glyphs had a box (`kept`): a piece that the glyphs alone
        // and a copy hold is the copy's (the page's type no copy takes is still held by the glyphs,
        // below).
        let (mut checks, mut unchecked) = (WordChecks::new(), false);
        let mut made_type = |o: &[Arc<Node>]| {
            covered(o, &content, &kept, |_| true)
                && has_made_words(o, &content, &kept, &spelled, &mut checks, None, None).unwrap_or_else(|| {
                    unchecked = true;
                    true
                })
        };
        let mut spare: Vec<Vec<Arc<Node>>> = shown.iter().filter(|o| !made_type(o)).cloned().collect();
        if unchecked {
            note_unchecked(warn);
        }
        fill_look_slots(infos, &mut content, &mut spare);
        for c in &content {
            if let Content::Page(parts) = c {
                taken.extend(parts.iter().map(|n| n.id));
            }
        }
    }
    let rest: Vec<Vec<Arc<Node>>>;
    let untaken = if taken.is_empty() {
        shown
    } else {
        rest = shown.iter().filter(|o| !o.iter().any(|n| taken.contains(&n.id))).cloned().collect();
        &rest
    };
    let comparison = see_page_type(&mut content, &boxes, untaken, Some(infos));
    let blank: Vec<usize> = infos
        .iter()
        .zip(&content)
        .enumerate()
        .filter(|(k, (i, c))| blanks_open && i.shown && i.look.is_none() && matches!(c, Content::Empty) && blank_slot(stories, *k))
        .map(|(k, _)| k)
        .collect();
    let mut unchecked = comparison.unchecked;
    if blank.is_empty() {
        if comparison.left_out > 0 {
            warn.push(PAGE_TYPE_LEFT_OUT.into());
        }
    } else {
        // The page's text objects that no made type takes, by their places, each with the pieces that
        // the made type doesn't have.
        let mut left = BTreeMap::new();
        if !comparison.left.is_empty() {
            // A piece that several made text objects cover between them, each less than half of it, and
            // that has only their words is their type too. Threaded type and type on a path are left
            // out: how often they spell a word was counted above.
            let threaded: std::collections::BTreeSet<u32> = infos.iter().filter(|i| i.frame > 0).filter_map(|i| i.story).collect();
            let (spelled, ordinary): (Vec<String>, Vec<bool>) = infos
                .iter()
                .zip(&content)
                .map(|(i, c)| match c {
                    Content::Made(node, ..)
                        if i.frame == 0
                            && i.story.is_none_or(|s| !threaded.contains(&s))
                            && matches!(&node.kind, NodeKind::Text(t) if !matches!(t.kind, TextKind::OnPath { .. })) =>
                    {
                        (spelling(&plain_text(node)), true)
                    }
                    _ => (String::new(), false),
                })
                .unzip();
            let mut checks = WordChecks::new();
            let mut budget = MAX_PAIRS;
            let ordinary = |k: usize| ordinary.get(k).copied().unwrap_or(false);
            for (j, missing) in &comparison.left {
                let Some(object) = untaken.get(*j) else { continue };
                let mut kept = vec![false; object.len()];
                for &k in missing {
                    let piece = std::slice::from_ref(&object[k]);
                    kept[k] = !(covered(piece, &content, &[], ordinary)
                        && has_made_words(piece, &content, &[], &spelled, &mut checks, None, Some(&mut budget)).unwrap_or_else(|| {
                            unchecked = true;
                            true
                        }));
                }
                if kept.iter().any(|&keep| keep) {
                    left.insert(*j, kept);
                }
            }
        }
        let (mut boxes, mut shown_in_frames) = (comparison.boxes, comparison.shown_in_frames);
        if comparison.unchecked {
            // A comparison that ran out of work can lack what the frames show, and where: the stories
            // are flowed with a budget of their own, so that signs no frame shows aren't counted.
            let mut budget = MAX_PAIRS;
            let shares = threaded_shares(infos, &content, &mut budget, true);
            shares.set_glyph_boxes(&mut content, &mut boxes);
            shown_in_frames.extend(shares.known);
        }
        let (marked, unfinished) = words_with_unmade_marks(untaken, &content, &boxes, stories, &shown_in_frames, &left);
        for (j, k) in marked {
            left.entry(j).or_insert_with(|| vec![false; untaken[j].len()])[k] = true;
        }
        unchecked |= unfinished;
        let left: Vec<Vec<Arc<Node>>> = left.into_iter().map(|(j, kept)| with_type_outlines(&untaken[j], &kept)).collect();
        for (slot, parts) in blank.iter().zip(assign(&left, blank.len())) {
            if let Some(c) = content.get_mut(*slot).filter(|_| !parts.is_empty()) {
                *c = Content::Page(parts.into_iter().flat_map(|p| p.iter().cloned()).collect());
            }
        }
        if !left.is_empty() && left.len() != blank.len() {
            warn.push(IN_PAINTING_ORDER.into());
        }
    }
    if unchecked {
        note_unchecked(warn);
    }
    drop_look_slots(infos, &mut content);
    fill_hidden(infos, stories, &mut content, hidden);
    let flowed = comparison
        .flowed_paths
        .into_iter()
        .filter_map(|(slot, glyphs)| {
            let info = &infos[slot];
            Some(((info.story?, info.frame), glyphs))
        })
        .collect();
    (content, flowed)
}

/// Keep the outlines of the retained pieces of a page text object, in painting order. The page
/// can draw a stroke before or after its text. Between two pieces, use the neighboring piece
/// whose bounds hold the stroke, as in `text_objects`. If neither or both hold it, keep the stroke
/// if any piece of the object is kept. A fill and its outlined line go together ([`box_with_line`]).
fn with_type_outlines(object: &[Arc<Node>], kept: &[bool]) -> Vec<Arc<Node>> {
    let mut text = object
        .iter()
        .enumerate()
        .filter(|(_, n)| matches!(n.kind, NodeKind::Text(_)))
        .map(|(k, n)| (k, n.visual_bounds().map(|r| r.inflate(OUTLINE_REACH, OUTLINE_REACH))))
        .peekable();
    let mut before = None;
    let mut parts = vec![];
    for (k, n) in object.iter().enumerate() {
        let keep = if matches!(n.kind, NodeKind::Text(_)) {
            before = text.next();
            kept[k]
        } else {
            let bounds = box_with_line(object, k, |n| n.visual_bounds());
            let holds = |(_, around): &(usize, Option<Rect>)| {
                around.zip(bounds).is_some_and(|(a, b)| b.x0 >= a.x0 && b.y0 >= a.y0 && b.x1 <= a.x1 && b.y1 <= a.y1)
            };
            match (before.as_ref().filter(|p| holds(p)), text.peek().filter(|p| holds(p))) {
                (Some((piece, _)), None) | (None, Some((piece, _))) => kept[*piece],
                _ => true,
            }
        };
        if keep {
            parts.push(n.clone());
        }
    }
    parts
}

/// Give the page's type in `spare` that lies in a copy that a layer's or group's look draws (at least
/// half of it in the box of the copy's other art, or round it as far as strokes round type reach; of
/// overlapping copies, the one that holds the most of it, else the smallest) to that copy's text
/// slots that show, by painting order, taking it out of `spare`. Type further out than that stays in
/// `spare`. The other text objects in a copy's group that have
/// nothing yet take its type with them, in their order. Where the page's type outside the copies is
/// too little for the other text objects that have nothing yet, a copy with more of the page's text
/// objects than slots leaves the extra ones in `spare` for them. The look's other slots are dropped
/// ([`drop_look_slots`]).
fn fill_look_slots(infos: &[SlotInfo], content: &mut [Content], spare: &mut Vec<Vec<Arc<Node>>>) {
    // Each copy's group and box, the slots in it that show and have nothing yet, in order, and the
    // page's text objects (by their place in `spare`) it holds.
    // A group has one box: that of its art, or of the group around it.
    type Copy = (Option<NodeId>, Rect, Vec<usize>, Vec<usize>);
    let mut copies: Vec<Copy> = vec![];
    let mut by_group: std::collections::HashMap<Option<NodeId>, usize> = Default::default();
    for info in infos {
        let Some(copy) = info.look.filter(|r| info.shown && !r.is_zero_area()) else { continue };
        by_group.entry(info.group).or_insert_with(|| {
            copies.push((info.group, copy, vec![], vec![]));
            copies.len() - 1
        });
    }
    if copies.is_empty() || spare.is_empty() {
        return drop_look_slots(infos, content);
    }
    for (k, (info, c)) in infos.iter().zip(content.iter()).enumerate() {
        if let Some(copy) = by_group.get(&info.group).and_then(|i| copies.get_mut(*i)).filter(|_| info.shown && matches!(c, Content::Empty)) {
            copy.2.push(k);
        }
    }
    for (j, object) in spare.iter().enumerate() {
        let Some(r) = extent(object) else { continue };
        let share = |copy: &Rect| copy.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(r).area() / r.area().max(1e-9);
        let best = copies
            .iter_mut()
            .map(|c| (share(&c.1), c))
            .filter(|(s, c)| *s >= 0.5 && !c.2.is_empty())
            .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.1.area().total_cmp(&a.1.1.area())));
        if let Some((_, (.., held))) = best {
            held.push(j);
        }
    }
    // Copies with the same box share its type, by painting order.
    let mut boxes: Vec<(Rect, Vec<usize>, Vec<usize>)> = vec![];
    for (_, copy, slots, held) in copies {
        match boxes.iter_mut().find(|b| b.0 == copy) {
            Some(b) => {
                b.1.extend(slots);
                b.2.extend(held);
            }
            None => boxes.push((copy, slots, held)),
        }
    }
    // Other text objects that show and have nothing yet, outside the copies.
    let in_copy: std::collections::BTreeSet<usize> = boxes.iter().flat_map(|b| b.1.iter().copied()).collect();
    let others: Vec<usize> = infos
        .iter()
        .zip(content.iter())
        .enumerate()
        .filter(|(k, (i, c))| i.shown && i.look.is_none() && matches!(c, Content::Empty) && !in_copy.contains(k))
        .map(|(k, _)| k)
        .collect();
    // How many of them the page's type outside the copies leaves without any.
    let outside = spare.len().saturating_sub(boxes.iter().map(|b| b.2.len()).sum());
    let mut short = others.len().saturating_sub(outside);
    let mut taken = vec![false; spare.len()];
    for (_, slots, held) in &mut boxes {
        held.sort_unstable();
        // The page paints in the order of the layers: the extra ones go first to the other text objects
        // before the copy, from the start, then to those after it, from the end.
        let first = slots.first().copied().unwrap_or(0);
        let extra = held.len().saturating_sub(slots.len()).min(short);
        short -= extra;
        let before = others.iter().filter(|k| **k < first).count().min(extra);
        held.drain(..before);
        held.truncate(held.len() - (extra - before));
        let objects: Vec<Vec<Arc<Node>>> = held.iter().filter_map(|j| spare.get(*j).cloned()).collect();
        for j in held.iter() {
            if let Some(t) = taken.get_mut(*j) {
                *t = true;
            }
        }
        for (slot, parts) in slots.iter().zip(assign(&objects, slots.len())) {
            if let Some(c) = content.get_mut(*slot).filter(|_| !parts.is_empty()) {
                *c = Content::Page(parts.into_iter().flat_map(|p| p.iter().cloned()).collect());
            }
        }
    }
    let mut kept = taken.iter();
    spare.retain(|_| !kept.next().copied().unwrap_or(false));
    drop_look_slots(infos, content);
}

/// How many more times a word of the page's type may be looked for in a text object's type. The
/// page's type is weighed against where every text object lies up to `MAX_PLACE_PAIRS` pairs, a box
/// against a box, but each text object a piece of it lies on can be searched for each of its words:
/// those searches are held to `MAX_PAIRS` of their own.
struct WordChecks(usize);

impl WordChecks {
    fn new() -> Self {
        WordChecks(MAX_PAIRS)
    }

    /// One more search, if any are left.
    fn spend(&mut self) -> Option<()> {
        self.0 = self.0.checked_sub(1)?;
        Some(())
    }

    /// Are no searches left?
    fn spent(&self) -> bool {
        self.0 == 0
    }
}

/// State of the budgeted threaded comparison across page objects.
#[derive(Default)]
struct FallbackMatches {
    takes: std::collections::HashMap<usize, Takes>,
    holders: std::collections::HashMap<usize, PageHolder>,
}

struct ThreadMatch<'a> {
    budget: &'a mut usize,
    matches: &'a mut FallbackMatches,
    unknown: &'a std::collections::HashSet<usize>,
    known: &'a std::collections::HashMap<usize, String>,
    words: Option<&'a Placed>,
}

/// Has made type that shows and draws where the page's text object `object` lies every word of it
/// ([`spelling`], each slot's in `spelled`), in any order? `None` once the answer cannot be checked.
/// When given, `byte_budget` also limits the bytes compared in ordinary word searches.
fn has_made_words(
    object: &[Arc<Node>],
    content: &[Content],
    held: &[Option<Rect>],
    spelled: &[String],
    checks: &mut WordChecks,
    thread: Option<ThreadMatch<'_>>,
    mut byte_budget: Option<&mut usize>,
) -> Option<bool> {
    let Some(r) = extent(object) else { return Some(true) };
    if checks.spent() {
        return None;
    }
    let near: Vec<(usize, &String)> = content
        .iter()
        .zip(spelled)
        .enumerate()
        .filter(|(k, (c, _))| {
            let Content::Made(_, Some(region), _) = c else { return false };
            held.get(*k).copied().unwrap_or(Some(*region)).is_some_and(|h| !h.intersect(r).is_zero_area())
        })
        .map(|(slot, (_, s))| (slot, s))
        .collect();
    let own_words;
    let words = if let Some(prepared) = thread.as_ref().and_then(|t| t.words) {
        prepared
    } else {
        own_words = placed_words(object);
        &own_words
    };
    if let Some(thread) = thread {
        return has_threaded_words(words, &near, content, spelled, checks, thread);
    }
    for (word, _) in words {
        let mut found = false;
        for (_, s) in &near {
            checks.spend()?;
            if let Some(budget) = byte_budget.as_deref_mut() {
                *budget = budget.checked_sub(s.len().saturating_add(word.len()).max(1))?;
            }
            if s.contains(word.as_str()) {
                found = true;
                break;
            }
        }
        if !found {
            return Some(false);
        }
    }
    Some(true)
}

/// Preserve unlimited ordinary evidence first. The remaining words in counted holders use the
/// same whole-object direct and joined reservation as the all-readable plan.
fn has_threaded_words(
    words: &Placed,
    near: &[(usize, &String)],
    content: &[Content],
    spelled: &[String],
    checks: &mut WordChecks,
    thread: ThreadMatch<'_>,
) -> Option<bool> {
    let mut remaining = vec![];
    for entry in words {
        let (word, _) = entry;
        let mut ordinary = false;
        for (_, s) in near.iter().filter(|(slot, _)| !thread.unknown.contains(slot) && !thread.matches.takes.contains_key(slot)) {
            checks.spend()?;
            *thread.budget = thread.budget.checked_sub(s.len().saturating_add(word.len()).max(1))?;
            if s.contains(word.as_str()) {
                ordinary = true;
                break;
            }
        }
        if !ordinary {
            remaining.push(entry);
        }
    }
    if remaining.is_empty() {
        return Some(true);
    }
    if near.iter().any(|(slot, _)| thread.unknown.contains(slot) || (thread.words.is_none() && thread.matches.takes.contains_key(slot))) {
        return None;
    }
    if !near.iter().any(|(slot, _)| thread.matches.takes.contains_key(slot)) {
        return Some(false);
    }
    // The original comparison charges per search; the shared counted matcher also charges its
    // exact spelling and repaint work against the threaded layout budget.
    let counted = near.iter().filter(|(slot, _)| thread.matches.takes.contains_key(slot)).count();
    checks.0 = checks.0.checked_sub(remaining.len().checked_mul(counted)?)?;
    let holders =
        fallback_page_holders(near.iter().map(|(slot, _)| *slot), content, spelled, thread.known, &mut thread.matches.holders, thread.budget)?;
    let by: Vec<_> = holders.iter().collect();
    match match_page_object(remaining.into_iter(), &by, &mut thread.matches.takes, thread.unknown, thread.budget, false)? {
        ThreadReservation::Matched => Some(true),
        ThreadReservation::Unchecked => None,
        _ => Some(false),
    }
}

/// Note once in `warn` that some of the page's type wasn't checked against the text objects.
fn note_unchecked(warn: &mut Vec<String>) {
    if !warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED) {
        warn.push(PAGE_TYPE_UNCHECKED.into());
    }
}

/// The text slots for type that a look draws and that have nothing have no type of their own to hold
/// (the page has it, or the text document of such type isn't read): they go, and aren't counted as
/// text objects that couldn't be read.
fn drop_look_slots(infos: &[SlotInfo], content: &mut [Content]) {
    for (info, c) in infos.iter().zip(content) {
        if info.look.is_some() && matches!(c, Content::Empty) {
            *c = Content::Merged;
        }
    }
}

/// The letters and digits of `s`, in any script, in lower case: what is compared of the page's type
/// and made type (the page may spell a mark another way).
pub(super) fn spelling(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The text of `n`, if it is a text object.
fn plain_text(n: &Node) -> String {
    if let NodeKind::Text(t) = &n.kind { t.plain_text() } else { String::new() }
}

/// The words of a text object of the page ([`object_words`]), each with where it is in its text
/// ([`At`]), not yet laid out ([`lay_out_words`]).
fn placed_words(o: &[Arc<Node>]) -> Placed {
    o.iter()
        .enumerate()
        .flat_map(|(piece, n)| {
            let NodeKind::Text(t) = &n.kind else { return vec![] };
            let text = t.plain_text();
            word_pieces(&text)
                .filter_map(|w| {
                    // The word is a slice of the text: where in it the word starts.
                    let byte = (w.as_ptr() as usize).saturating_sub(text.as_ptr() as usize);
                    let len = w.len();
                    let w = spelling(w);
                    (!w.is_empty()).then_some((w, At { piece, byte, len, start: None, look: None, glyph_positions: vec![] }))
                })
                .collect()
        })
        .collect()
}

/// Where each of `words`, the page's words of its text object `o`, starts to draw on the page, and
/// how its glyphs are drawn: each piece of type with one of them is laid out once, as the import set
/// it. The word starts where the glyph of its first character is drawn. Its look includes the face
/// and em of each of its glyphs in turn ([`Look`]). Where no glyph starts there, its start stays unknown; where
/// a glyph's font isn't known, its look does.
fn lay_out_words(o: &[Arc<Node>], words: &mut Placed) {
    // Each piece's glyphs by the byte their character starts at: position, face and em.
    type Drawn = Vec<(usize, Point, u32, u32, Option<[f64; 4]>, usize)>;
    let db = vectorcraft_text::FontDb::global();
    let mut pieces: std::collections::HashMap<usize, Drawn> = std::collections::HashMap::new();
    let mut ems: std::collections::HashMap<u32, Option<f64>> = std::collections::HashMap::new();
    for (_, at) in words.iter_mut() {
        let drawn = pieces.entry(at.piece).or_insert_with(|| {
            let Some(NodeKind::Text(t)) = o.get(at.piece).map(|n| &n.kind) else { return vec![] };
            let layout = vectorcraft_text::layout(db, t);
            let text = t.plain_text();
            let bytes = text.len();
            let mut offsets = vec![0; bytes];
            let mut normalized = 0;
            for (byte, c) in text.char_indices() {
                offsets[byte] = normalized;
                if c.is_alphanumeric() {
                    normalized += c.to_lowercase().map(char::len_utf8).sum::<usize>();
                }
            }
            let mut by_byte = Vec::with_capacity(layout.glyphs.len());
            for g in &layout.glyphs {
                let xf = t.xf * g.xf;
                let em = *ems.entry(g.font_id).or_insert_with(|| db.face_by_id(g.font_id).map(|f| f.units_per_em()));
                let [a, b, c, d, ..] = xf.as_coeffs();
                let em = em.map(|u| [a, b, c, d].map(|v| v * u)).filter(|m| m.iter().all(|v| v.is_finite()));
                if g.byte < bytes {
                    by_byte.push((g.byte, xf * Point::ZERO, g.font_id, g.gid, em, offsets[g.byte]));
                }
            }
            // Glyphs of one cluster share a byte. Keep them all, in their original order.
            by_byte.sort_by_key(|g| g.0);
            by_byte
        });
        let first = drawn.partition_point(|g| g.0 < at.byte);
        let Some(&(byte, start, _, _, _, normalized)) = drawn.get(first) else { continue };
        if byte != at.byte {
            continue;
        }
        at.start = Some(start);
        let glyphs = drawn[first..].iter().take_while(|g| g.0 < at.byte + at.len);
        // Each glyph's face, identity, em, and position relative to the start of the word.
        let step = |v: f64| steps(v, 0.01);
        at.glyph_positions = glyphs.clone().map(|g| (g.5.saturating_sub(normalized), g.1)).collect();
        at.look = glyphs.map(|&(_, p, face, gid, em, _)| em.map(|m| (face, gid, m.map(step), [step(p.x - start.x), step(p.y - start.y)]))).collect();
    }
}

/// Whole steps of `v`, kept far from where adding one would overflow (NaN is 0).
fn steps(v: f64, step: f64) -> i64 {
    (v / step).round().clamp(-1e15, 1e15) as i64
}

/// The words of the page's text object `o` (see [`word_pieces`]), each as its [`spelling`], the
/// empty ones left out.
fn object_words(o: &[Arc<Node>]) -> Vec<String> {
    o.iter().flat_map(|n| word_pieces(&plain_text(n)).map(spelling).collect::<Vec<_>>()).filter(|w| !w.is_empty()).collect()
}

/// [`made_content`]'s slots: their content, the boxes that hold the page's type for each, and where
/// each drew before type on a path had the box of its glyphs.
type MadeContent = (Vec<Content>, Vec<Option<[Rect; 2]>>, Vec<Option<Rect>>);

/// Each slot's made type as its content, else nothing yet. Made type that shows has where it draws,
/// or where its story lies when it draws nothing. `laid`: point type and type on a path are laid out
/// for their box ([`matched_box`]); without it the box is that of type without a layout, as it
/// always was. With each slot, where it drew before type on a path had the box of its glyphs:
/// `drawn_box` (the path's box), else the region where its story lies (round a level or upright
/// straight path, whose box has no area); the copies that looks draw take the page's type by it
/// ([`made_only`]). And the boxes that hold the page's type for it ([`see_page_type`]): that box and
/// the glyphs' for type on a path, else its box twice. Where it draws is the box round them.
fn made_content(infos: &[SlotInfo], made: Vec<Option<Made>>, laid: bool) -> MadeContent {
    let ok = |b: &Rect| !b.is_zero_area() && b.is_finite();
    let mut out: MadeContent = (vec![], vec![], vec![]);
    for (info, m) in infos.iter().zip(made) {
        let Some((node, region)) = m else {
            out.0.push(Content::Empty);
            out.1.push(None);
            out.2.push(None);
            continue;
        };
        // Type that doesn't show has no region: it isn't laid out for one.
        let own = || if laid { matched_box(&node) } else { node.visual_bounds().map(|b| [b, b]) };
        let mut boxes = info.shown.then(|| own().filter(|[a, b]| ok(&a.union(*b)))).flatten();
        // `drawn_box` is the first of `matched_box` but for type on a path, whose box is its visual box.
        let on_path = matches!(&node.kind, NodeKind::Text(t) if matches!(t.kind, TextKind::OnPath { .. }));
        let before = if on_path { node.visual_bounds() } else { boxes.map(|[a, _]| a) };
        let kept = info.shown.then(|| before.filter(ok).or(region)).flatten();
        // Type on a path holds what it held before beside its glyphs: its path's box, or the region.
        if let Some([path, _]) = boxes.as_mut().filter(|_| on_path)
            && let Some(k) = kept
        {
            *path = k;
        }
        let drawn = info.shown.then(|| boxes.map(|[a, b]| a.union(b)).or(region)).flatten();
        out.2.push(kept);
        out.1.push(boxes.or(drawn.map(|b| [b, b])));
        out.0.push(Content::Made(node, drawn, false));
    }
    out
}

/// Mark the made type that has at least half of a piece of the page's type where it draws (or round
/// it, as far as strokes round type reach) as type the page draws. Where it draws is either of its
/// two `boxes` (`None`: its box, or its own box for made type that doesn't show), not the box round
/// both. How many of the page's text objects no made type takes, shown or not: none that holds a
/// piece of the object has its words ([`spelling`]). Made type in a frame of a story threaded
/// through several (`count`: the slots) has the words that frame shows ([`threaded_shares`]), as
/// many times as it spells them ([`Takes`]). A piece only the second box (type on a path's glyphs)
/// holds takes each of its words from the made type's text once, after the pieces the first box
/// holds have taken theirs ([`Takes`]): a word the made type spells once holds one object. Past
/// `MAX_PAIRS` comparisons, the characters of the page's type laid out for that
/// ([`lay_out_words`]) among them, unavailable comparisons are unchecked, but coverage and confirmed omissions are preserved. Without `count` no words
/// are matched and no story is flowed: the made type is marked all the same, and the count is only
/// of the objects no made type holds.
///
/// The page can draw two text objects as one word: a word and a letter set apart from it (a swash
/// "h" after "Spirit") come out of the page as one piece, "Spirith", that neither spells. A word
/// left that is the last word of one text object holding the piece joined to the first word of
/// another that holds it and draws after it, along the first one's lines, is theirs
/// ([`joined_by_two`]).
struct PageComparison {
    /// How many of the page's text objects no made type takes.
    left_out: usize,
    /// Which those are: their places among the page's text objects, in order, each with the places of
    /// its pieces that no made type takes.
    left: Vec<(usize, Vec<usize>)>,
    unchecked: bool,
    flowed_paths: Vec<(usize, FlowedRegion)>,
    /// The text each frame of a flowed story shows, by slot ([`ThreadedShares`]).
    shown_in_frames: std::collections::HashMap<usize, String>,
    /// The slots' boxes, with those of the glyphs measured on flowed paths.
    boxes: Vec<Option<[Rect; 2]>>,
}

fn see_page_type(content: &mut [Content], boxes: &[Option<[Rect; 2]>], shown: &[Vec<Arc<Node>>], count: Option<&[SlotInfo]>) -> PageComparison {
    let mut boxes = boxes.to_vec();
    let nothing_left =
        |unchecked| PageComparison { left_out: 0, left: vec![], unchecked, flowed_paths: vec![], shown_in_frames: Default::default(), boxes: vec![] };
    if shown.is_empty() {
        return PageComparison { boxes, ..nothing_left(false) };
    }
    let mut measured = std::collections::HashMap::new();
    let infos = count.unwrap_or_default();
    if let Some(result) = compare_page_type_measured(content, &mut boxes, shown, count, infos, &mut measured) {
        return PageComparison { boxes, ..result };
    }
    // If word comparison runs out of work, preserve coverage marks and the omissions that can
    // be established from geometry alone. The unavailable text comparisons remain unchecked.
    let retry = count.and_then(|_| compare_page_type_measured(content, &mut boxes, shown, None, infos, &mut measured));
    match retry {
        Some(result) => PageComparison { unchecked: true, boxes, ..result },
        None => PageComparison { boxes, ..nothing_left(true) },
    }
}

type PageRects = Vec<(usize, Rect)>;

/// Allocate competing counted holders together, including threaded shares and glyph-only regions.
/// Carry the actual assigned occurrences forward, leaving unresolved allocations conservative.
fn apply_counted_reservations(
    objects: &mut [(PageRects, Placed, bool)],
    holders: &[Vec<PageHolder>],
    allocation_unresolved: &mut [bool],
    takes: &mut std::collections::HashMap<usize, Takes>,
    order: &[usize],
    budget: &mut usize,
) -> (bool, std::collections::HashSet<usize>) {
    let mut eligible = vec![vec![]; objects.len()];
    let mut labels = std::collections::HashMap::new();
    for (j, (_, words, _)) in objects.iter().enumerate() {
        if allocation_unresolved[j] || words.is_empty() {
            continue;
        }
        for page in &holders[j] {
            if page.counted && (words.len() != 1 || page.covers(&words[0].1)) {
                eligible[j].push(page.holder.slot);
                labels.entry(page.holder.slot).or_insert(&page.holder.spelled);
            }
        }
        eligible[j].sort_unstable();
    }
    if !eligible.iter().any(|slots| slots.len() > 1) {
        return (false, Default::default());
    }
    let slots = labels.keys().max().map_or(0, |&slot| slot + 1);
    let spelled: Vec<_> = (0..slots).map(|i| labels.get(&i).map_or_else(String::new, |s| s.to_string())).collect();
    let remaining: Vec<Vec<_>> = objects.iter().map(|(_, words, _)| words.iter().collect()).collect();
    let (reservations, usage) = reserve_threaded_matches_with_usage(&remaining, &eligible, order, &spelled, budget, Some(takes), Some(holders));
    // Each allocated demand group is one distinct occurrence, including a group of matching repaints.
    // The allocator already measured the matching suffix, so carry its cursor without searching again.
    commit_assigned_occurrences(takes, usage);
    let mut unchecked = false;
    let mut uncertain = std::collections::HashSet::new();
    for (j, reservation) in reservations.into_iter().enumerate() {
        match reservation {
            ThreadReservation::Matched => objects[j].1.clear(),
            ThreadReservation::Unchecked => {
                uncertain.extend(eligible[j].iter().copied());
                allocation_unresolved[j] = true;
                unchecked = true;
            }
            ThreadReservation::Unmatched | ThreadReservation::Unmanaged => {}
        }
    }
    (unchecked, uncertain)
}

#[cfg(test)]
fn compare_page_type(
    content: &mut [Content],
    boxes: &mut Vec<Option<[Rect; 2]>>,
    shown: &[Vec<Arc<Node>>],
    count: Option<&[SlotInfo]>,
) -> Option<PageComparison> {
    compare_page_type_measured(content, boxes, shown, count, count.unwrap_or_default(), &mut std::collections::HashMap::new())
}

/// The box a piece of the page's type is matched by: its type's, without its strokes. The visual box
/// allows for mitered corners as long as the miter limit, so round a wide stroke it can be more than
/// twice as large as the type, and the text object with that type held less than half of it. Type whose
/// box has no area keeps its visual box.
fn piece_box(n: &Node) -> Option<Rect> {
    n.geometric_bounds().filter(|r| !r.is_zero_area()).or_else(|| n.visual_bounds())
}

fn compare_page_type_measured(
    content: &mut [Content],
    boxes: &mut Vec<Option<[Rect; 2]>>,
    shown: &[Vec<Arc<Node>>],
    count: Option<&[SlotInfo]>,
    infos: &[SlotInfo],
    measured: &mut std::collections::HashMap<usize, FlowedRegion>,
) -> Option<PageComparison> {
    // Each object's pieces of type, and the words of them that no made type holding it has yet,
    // each with where it is.
    let mut objects: Vec<(PageRects, Placed, bool)> = shown
        .iter()
        .map(|o| {
            (
                o.iter()
                    .enumerate()
                    .filter_map(|(piece, n)| if matches!(n.kind, NodeKind::Text(_)) { piece_box(n).map(|r| (piece, r)) } else { None })
                    .collect(),
                if count.is_some() { placed_words(o) } else { vec![] },
                false,
            )
        })
        .collect();
    let pieces: usize = objects.iter().map(|o| o.0.len()).sum();
    let mut budget = MAX_PAIRS.checked_sub(content.len().checked_mul(pieces)?)?;
    // The area of `r` in either box, each grown as far as strokes round type reach.
    let holds = |parts: [Rect; 2], r: &Rect| area_in(parts.map(|x| x.inflate(OUTLINE_REACH, OUTLINE_REACH)), *r) >= 0.5 * r.area().max(1e-9);
    let shares = match count {
        Some(infos) => threaded_shares(infos, content, &mut budget, true),
        None => Default::default(),
    };
    measured.extend(
        shares.glyph_boxes.iter().filter_map(|(&slot, &glyphs)| Some((slot, FlowedRegion { text: shares.known.get(&slot)?.clone(), glyphs }))),
    );
    // The geometry-only retry observes the same boxes without flowing a second time.
    shares.set_glyph_boxes(content, boxes);
    // The made type holding each object, in order: where it draws and its words.
    let mut holders: Vec<Vec<PageHolder>> = vec![vec![]; objects.len()];
    // Establish a stable matching order before any frame or glyph-only region spends an occurrence.
    let regions: Vec<_> = if count.is_some() {
        content
            .iter()
            .enumerate()
            .filter_map(|(slot, c)| {
                let Content::Made(node, region, _) = c else { return None };
                if shares.unknown.contains(&slot) {
                    return None;
                }
                let drawn = region.or_else(|| node.visual_bounds())?;
                let parts = region.map_or([drawn, drawn], |r| region_boxes(boxes, slot, r));
                (shares.known.contains_key(&slot) || parts[0] != parts[1]).then_some(parts)
            })
            .collect()
    } else {
        vec![]
    };
    let order = if !regions.is_empty() {
        budget = budget.checked_sub(regions.len().checked_mul(pieces)?)?;
        for ((rects, words, _), object) in objects.iter_mut().zip(shown) {
            if regions.iter().any(|drawn| rects.iter().any(|(_, r)| holds(*drawn, r))) {
                let bytes = object.iter().try_fold(0usize, |n, node| n.checked_add(plain_text(node).len()))?;
                budget = budget.checked_sub(bytes)?;
                lay_out_words(object, words);
            }
        }
        canonical_order(objects.iter().map(|(_, words, _)| words), &mut budget)?
    } else {
        (0..objects.len()).collect()
    };
    let mut seen_slots = Vec::new();
    let mut allocation_unresolved = vec![false; objects.len()];
    // The geometry retry must still know which pieces contain words, without comparing
    // their spellings to the holders. Clear these flags as the geometry is found.
    let mut missing_pieces: Vec<Vec<bool>> = shown
        .iter()
        .zip(&objects)
        .map(|(o, (_, words, _))| {
            if count.is_some() {
                let mut pieces = vec![false; o.len()];
                for (_, at) in words {
                    pieces[at.piece] = true;
                }
                pieces
            } else {
                o.iter().map(|n| plain_text(n).chars().any(char::is_alphanumeric)).collect()
            }
        })
        .collect();
    let mut takes = std::collections::HashMap::new();
    // The page draws the steps of a blend, not its key objects' type, which holds none of the page's.
    let mut slots: Vec<_> = (0..content.len()).filter(|&slot| infos.get(slot).is_none_or(|i| !i.key)).collect();
    slots.sort_by_key(|slot| {
        if shares.unknown.contains(slot) {
            0
        } else if shares.known.contains_key(slot) {
            3
        } else if boxes.get(*slot).and_then(|pair| *pair).is_some_and(|[a, b]| a != b) {
            2
        } else {
            1
        }
    });
    for slot in slots {
        let c = &content[slot];
        let Content::Made(node, region, _) = c else { continue };
        // Hidden made type has no region: where it draws, shown, is its own box.
        let Some(drawn) = region.or_else(|| node.visual_bounds()) else { continue };
        let parts = region.map_or([drawn, drawn], |r| region_boxes(boxes, slot, r));
        let unavailable = shares.unknown.contains(&slot);
        let threaded = shares.known.contains_key(&slot);
        let holder = if count.is_some()
            && !unavailable
            && let NodeKind::Text(t) = &node.kind
        {
            let text = shares.known.get(&slot).map_or_else(|| t.plain_text(), Clone::clone);
            let [a, b, ..] = t.xf.as_coeffs();
            Some(Arc::new(Holder {
                slot,
                at: parts[1].center(),
                direction: (a, b),
                words: word_pieces(&text).map(spelling).filter(|w| !w.is_empty()).collect(),
                spelled: spelling(&text),
            }))
        } else {
            None
        };
        let two = parts[0] != parts[1] && count.is_some();
        if threaded || two {
            takes.entry(slot).or_default();
        }
        for &index in &order {
            let (rects, words, held) = &mut objects[index];
            let mut covered = rects.iter().filter_map(|&(piece, r)| holds(parts, &r).then_some(piece));
            let Some(first) = covered.next() else { continue };
            *held = true;
            if region.is_some() && seen_slots.last() != Some(&slot) {
                seen_slots.push(slot);
            }
            // A single-piece object, or one held in its entirety, needs no retained list of pieces.
            missing_pieces[index][first] = false;
            if count.is_none() {
                for piece in covered {
                    missing_pieces[index][piece] = false;
                }
                continue;
            }
            let covered = if shown[index].len() == 1 {
                None
            } else {
                let covered: Vec<_> = std::iter::once(first).chain(covered).collect();
                for &piece in covered.iter().skip(1) {
                    missing_pieces[index][piece] = false;
                }
                (covered.len() != shown[index].len()).then_some(covered)
            };
            if unavailable {
                // An unavailable frame can defer only the words in the pieces its regions hold.
                if let Some(covered) = covered {
                    budget = budget.checked_sub(words.len())?;
                    words.retain(|(_, at)| covered.binary_search(&at.piece).is_err());
                } else {
                    words.clear();
                }
                continue;
            }
            if let Some(holder) = &holder {
                let counted = threaded || two;
                // Ordinary matches do not change any occurrence table. A path-box match must
                // remain in the object transaction until every piece has been accepted.
                if !counted {
                    budget =
                        words.iter().try_fold(budget, |left, (word, _)| left.checked_sub(holder.spelled.len().saturating_add(word.len()).max(1)))?;
                    words.retain(|(word, at)| {
                        covered.as_ref().is_some_and(|pieces| pieces.binary_search(&at.piece).is_err()) || !holder.spelled.contains(word.as_str())
                    });
                }
                let path_pieces = if two && !threaded {
                    rects.iter().filter_map(|&(piece, r)| holds([parts[0]; 2], &r).then_some(piece)).collect()
                } else {
                    vec![]
                };
                holders[index].push(PageHolder { holder: Arc::clone(holder), counted, path_pieces, covered_pieces: covered });
            }
        }
    }
    // Completed original path-box transactions spend their available occurrences first. The connected allocation can then
    // reserve direct words across every counted holder, including glyph-only regions.
    let allocation_unchecked = if count.is_some() {
        let unlimited = reserve_page_objects(&mut objects, &holders, &allocation_unresolved, &order, &mut takes, MatchPass::Unlimited, &mut budget)?;
        let (threaded, uncertain) = apply_counted_reservations(&mut objects, &holders, &mut allocation_unresolved, &mut takes, &order, &mut budget);
        let remaining =
            reserve_page_objects(&mut objects, &holders, &allocation_unresolved, &order, &mut takes, MatchPass::All(&uncertain), &mut budget)?;
        unlimited || threaded || remaining
    } else {
        false
    };
    let flowed_paths = seen_slots.iter().filter_map(|&slot| measured.remove(&slot).map(|region| (slot, region))).collect();
    for slot in seen_slots {
        if let Content::Made(_, _, seen) = &mut content[slot] {
            *seen = true;
        }
    }
    match_page_lines(content, shown, &mut objects, &mut missing_pieces, &allocation_unresolved, &shares, count.map(|_| budget));
    let left: Vec<_> = objects
        .iter()
        .zip(allocation_unresolved)
        .zip(missing_pieces)
        .enumerate()
        .filter(|(_, (((_, words, held), unknown), missing))| !held || (!words.is_empty() && !unknown) || missing.iter().any(|&piece| piece))
        .map(|(j, (((_, words, held), unknown), mut missing))| {
            if !held {
                for (piece, n) in shown[j].iter().enumerate() {
                    missing[piece] = !plain_text(n).trim().is_empty();
                }
            } else if !unknown {
                for (_, at) in words {
                    missing[at.piece] = true;
                }
            }
            (j, missing.into_iter().enumerate().filter_map(|(piece, left)| left.then_some(piece)).collect())
        })
        .collect();
    let unchecked = allocation_unchecked || !shares.unknown.is_empty();
    Some(PageComparison { left_out: left.len(), left, unchecked, flowed_paths, shown_in_frames: shares.known, boxes: vec![] })
}

/// Made type the line pass looks at.
struct LooseType {
    slot: usize,
    /// Where it draws.
    made: LineBox,
    /// Its words as it shows them.
    written: Vec<String>,
    /// How many pieces they have ([`word_pieces`]).
    pieces: usize,
    /// What the private-use characters of each word stand for.
    glyphs: Vec<WordGlyphs>,
    /// How the letters of each word are painted.
    paint: Vec<Vec<paint::Inks>>,
}

/// Shown made type set along a line (not on a path, not vertical, laid out on one line), with where it
/// draws in its own space and its words as it shows them (see [`shown_text`]), split at spaces as the
/// page's words are ([`positioned_line_words`]): a private-use character stays in its word on both
/// sides ([`written_as`]). And how many pieces those words have ([`word_pieces`]): a run of the page's
/// words written as them has as many, each looked for among the words left when the run is taken. And
/// the glyph that draws each private-use character of its words ([`private_use_glyphs`]), a word's list
/// a word. None for other type, or when laying it out would go past `budget`.
fn line_type(at: usize, node: &Node, shares: &ThreadedShares, budget: &mut usize) -> Option<LooseType> {
    let NodeKind::Text(t) = &node.kind else { return None };
    if t.vertical || matches!(t.kind, TextKind::OnPath { .. }) {
        return None;
    }
    // A thread stores its story in the first frame. Lay out only this
    // frame's styled runs, including the paragraph settings it inherited.
    let frame = shares.frames.get(&at).unwrap_or(t);
    let chars = frame.runs.iter().fold(0usize, |n, r| n.saturating_add(r.text.len()));
    *budget = budget.checked_sub(chars.max(1))?;
    let (line, laid) = single_line_box(frame)?;
    let placed = (frame.xf, line);
    let visible = shares.known.get(&at).map_or(chars, String::len);
    let written: Vec<String> = shown_text(frame, visible).split_whitespace().map(str::to_string).collect();
    let pieces = written.iter().map(|w| word_pieces(w).count().max(1)).fold(0usize, usize::saturating_add);
    // Capitals don't change a private-use character, so the shown words have the
    // text's private-use characters in the same order: each word takes as many of
    // them as it has, and one the text doesn't have is drawn by no known glyph.
    let text = frame.plain_text();
    let by_byte = private_use_glyphs(frame, &text, &laid);
    let mut drawn =
        text.char_indices().take_while(|&(byte, _)| byte < visible).filter(|&(_, c)| private_use(c)).map(|(byte, _)| by_byte.get(&byte).copied());
    let glyphs = written.iter().map(|w| w.chars().filter(|&c| private_use(c)).map(|_| drawn.next().flatten()).collect()).collect();
    let paint = paint::made_paint(node, frame, visible, budget)?;
    Some(LooseType { slot: at, made: placed, written, pieces, glyphs, paint })
}

/// Account for a line drawn as one piece only after the regular allocation has
/// finished. A geometry-only retry cannot establish any word matches.
fn match_page_lines(
    content: &mut [Content],
    shown: &[Vec<Arc<Node>>],
    objects: &mut [(PageRects, Placed, bool)],
    missing: &mut [Vec<bool>],
    unresolved: &[bool],
    shares: &ThreadedShares,
    word_budget: Option<usize>,
) {
    let Some(mut budget) = word_budget else { return };
    // The shown made type that holds no piece.
    let mut loose: Vec<LooseType> = content
        .iter()
        .enumerate()
        .filter_map(|(at, c)| match c {
            Content::Made(node, Some(_), false) if !shares.unknown.contains(&at) => line_type(at, node, shares, &mut budget),
            _ => None,
        })
        .collect();
    for (k, (_, words, held)) in objects.iter_mut().enumerate() {
        if unresolved[k] || words.is_empty() || loose.is_empty() {
            continue;
        }
        // An object no loose made type reaches has no words where one draws: it isn't laid out. These
        // checks, one per made type and piece, are within the comparisons counted at the start.
        let Some(o) = shown.get(k).filter(|o| loose.iter().any(|l| reaches(o, l.made))) else { continue };
        // Where the page draws the object's words comes from laying it out: in a font that isn't
        // there (nor carried by the file), the fallback's, which would make the result depend on the
        // fonts of the machine. Such an object isn't looked at this way.
        if !o.iter().all(|n| in_its_own_font(n)) {
            continue;
        }
        // An object the budget left can't cover is weighed as it is, and the pass goes on to the next.
        let Some(rest) = budget.checked_sub(line_cost(o, words, loose.iter())) else { continue };
        budget = rest;
        // All of the object's words that are left, or none: a piece the text objects only partly
        // account for isn't theirs (the page may be of another state of the file).
        let mut line = page_line(o, words);
        let Some(drawn) = paint::page_paint(o, &line, &mut budget) else { continue };
        let mut left: Vec<String> = words.iter().map(|(s, _)| s.clone()).collect();
        let mut takers = vec![];
        for (i, l) in loose.iter().enumerate() {
            let before = (line.claimed.clone(), left.clone());
            if !line.take(&mut left, l) {
                continue;
            }
            // The page draws each letter filled, stroked or both: the made type's has to be painted so.
            let taken = (0..line.claimed.len()).filter(|&w| line.claimed[w] && !before.0[w]);
            if taken.zip(&l.paint).all(|(w, made)| paint::can_draw(made, &drawn[w])) {
                takers.push(i);
            } else {
                (line.claimed, left) = before;
            }
        }
        if left.is_empty() && !takers.is_empty() {
            for (_, at) in words.iter() {
                missing[k][at.piece] = false;
            }
            words.clear();
            *held = true;
            for i in takers.into_iter().rev() {
                if let Some(Content::Made(_, _, seen)) = content.get_mut(loose.remove(i).slot) {
                    *seen = true;
                }
            }
        }
    }
    stacked::match_copies(content, shown, objects, missing, unresolved, shares, budget);
}

/// What looking at the page's object `o`, of which `words` are left, costs with made type `types`:
/// laying it out, a step a character; each text object comparing its words with every run of as many
/// of the object's words (no more than its text has); and, for the run it takes, each piece of its
/// words (a word with private-use characters in it is several, [`word_pieces`]) looked for among
/// those left.
fn line_cost<'a>(o: &[Arc<Node>], words: &Placed, types: impl Iterator<Item = &'a LooseType>) -> usize {
    let (laying, most) = o.iter().fold((0usize, 0usize), |(chars, count), n| match &n.kind {
        NodeKind::Text(t) => (
            chars.saturating_add(t.runs.iter().map(|r| r.text.len()).sum::<usize>().max(1)),
            count.saturating_add(t.runs.iter().map(|r| r.text.split_whitespace().count()).sum::<usize>()),
        ),
        _ => (chars, count),
    });
    types.fold(laying, |sum, l| sum.saturating_add(most.saturating_mul(l.written.len().max(1))).saturating_add(l.pieces.saturating_mul(words.len())))
}

/// The words of an object of the page where it draws them ([`positioned_line_words`]), each with its
/// piece of type, whether a text object has it, and what its private-use characters stand for.
struct PageLine {
    words: Vec<(String, LineBox)>,
    pieces: Vec<usize>,
    /// The byte of its piece's text each word starts at.
    starts: Vec<usize>,
    claimed: Vec<bool>,
    glyphs: Vec<WordGlyphs>,
}

/// The words of the page's object `o`, those not in `left` claimed. A spelling may occur twice: only
/// occurrences still available after the earlier passes, identified by their source piece and byte,
/// are left.
fn page_line(o: &[Arc<Node>], left: &[(String, At)]) -> PageLine {
    let mut remaining = left.iter().map(|(_, at)| (at.piece, at.byte)).peekable();
    let (mut pieces, mut starts, mut claimed, mut page_glyphs) = (vec![], vec![], vec![], vec![]);
    let words = positioned_line_words(o, |piece, start, word, glyphs| {
        pieces.push(piece);
        starts.push(start);
        page_glyphs.push(glyphs);
        let mut available = true;
        for part in word_pieces(word).filter(|part| !spelling(part).is_empty()) {
            let byte = start + (part.as_ptr() as usize).saturating_sub(word.as_ptr() as usize);
            while remaining.next_if(|&pos| pos < (piece, byte)).is_some() {}
            available &= remaining.next_if_eq(&(piece, byte)).is_some();
        }
        claimed.push(!available);
    });
    PageLine { words, pieces, starts, claimed, glyphs: page_glyphs }
}

impl PageLine {
    /// [`take_words_drawn_at`] for the made type `l`. A private-use character is the same glyph on both
    /// sides only when the same glyph of the same face draws it ([`same_glyphs`]).
    fn take(&mut self, left: &mut Vec<String>, l: &LooseType) -> bool {
        let same = |p: usize, w: usize| self.glyphs.get(p).zip(l.glyphs.get(w)).is_some_and(|(a, b)| same_glyphs(a, b));
        take_words_drawn_at(&self.words, &mut self.claimed, left, &l.written, l.made, &same)
    }
}

/// The text of `t` as it shows: the runs set in All Caps in capitals, as the layout sets them.
fn shown_text(t: &vectorcraft_doc::TextObject, mut visible: usize) -> String {
    let mut result = String::new();
    for r in &t.runs {
        let Some(text) = r.text.get(..visible.min(r.text.len())) else { break };
        visible -= text.len();
        if r.style.all_caps {
            result.push_str(&text.to_uppercase());
        } else {
            result.push_str(text);
        }
        if visible == 0 {
            break;
        }
    }
    result
}

/// A box in the space of type (its text space) with the transform that puts it on the document.
type LineBox = (Affine, Rect);

/// The way the lines of type placed by `xf` run on the document: the angle of its baseline, in
/// radians.
fn turn(xf: Affine) -> f64 {
    let [a, b, ..] = xf.as_coeffs();
    b.atan2(a)
}

/// Where made type draws one line in its own space, with its layout. An aggregate box for stacked
/// or overflowing text does not establish that its words lie along the page's line.
fn single_line_box(t: &vectorcraft_doc::TextObject) -> Option<(Rect, vectorcraft_text::TextLayout)> {
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    (laid.lines.len() == 1 && !laid.overflow && !laid.glyphs.is_empty()).then_some((laid.bounds, laid))
}

/// What a private-use character of a run stands for: the face of the font its run is set in
/// ([`vectorcraft_text::FontFace::id`]), and the face and glyph id the layout draws it with (a
/// face without the character falls back to another's glyph).
type Glyph = (u32, u32, u32);

/// What each private-use character of a word stands for, in turn ([`private_use_glyphs`]).
type WordGlyphs = Vec<Option<Glyph>>;

/// The glyph that draws each private-use character of `t` (whose text is `text`) as `laid` lays it
/// out, by the byte the character starts at: the first glyph of the cluster that holds it, with the
/// face of its run's own font, the one the file carries for the run or the one installed in the
/// family and style it names. A private-use character means whatever glyph its run's font puts
/// there, so the character alone doesn't say what is drawn ([`written_as`]); the run's font and the
/// glyph do. A character whose run's font isn't there has none. Linear in the text and its glyphs.
fn private_use_glyphs(t: &vectorcraft_doc::TextObject, text: &str, laid: &vectorcraft_text::TextLayout) -> std::collections::HashMap<usize, Glyph> {
    let mut out = std::collections::HashMap::new();
    if !text.chars().any(private_use) {
        return out;
    }
    let db = vectorcraft_text::FontDb::global();
    let carried = db.file_faces(t);
    // Each family and style looked up once: a line may have a run per character.
    let mut installed: Vec<(&str, &str, Option<u32>)> = vec![];
    let mut own: Vec<Option<u32>> = Vec::with_capacity(t.runs.len());
    for (i, r) in t.runs.iter().enumerate() {
        let (family, style) = (r.style.font_family.as_str(), r.style.font_style.as_str());
        let face = match carried.get(i).and_then(|f| f.as_ref().map(|f| f.id())) {
            Some(id) => Some(id),
            None => match installed.iter().find(|(f, s, _)| *f == family && *s == style) {
                Some(&(.., id)) => id,
                None => {
                    let id = db.resolve(family, style).filter(|(_, m)| *m == vectorcraft_text::FontMatch::Exact).map(|(f, _)| f.id());
                    installed.push((family, style, id));
                    id
                }
            },
        };
        own.push(face);
    }
    for g in &laid.glyphs {
        let Some(font) = own.get(g.run).copied().flatten() else { continue };
        // A cluster of no bytes is the character it starts at.
        let len = if g.len == 0 { text.get(g.byte..).and_then(|rest| rest.chars().next()).map_or(0, char::len_utf8) } else { g.len };
        let Some(cluster) = text.get(g.byte..g.byte.saturating_add(len).min(text.len())) else { continue };
        for (at, _) in cluster.char_indices().filter(|&(_, c)| private_use(c)) {
            out.entry(g.byte + at).or_insert((font, g.font_id, g.gid));
        }
    }
    out
}

/// Do a page word and a made word written the same ([`written_as`]) draw their private-use
/// characters alike? Each is, on both sides and in turn, in a run set in the same font and drawn by
/// the same glyph of the same face. The same character in two fonts may be two different glyphs
/// (even where both fall back to one face that has it), and one whose run's font isn't there may
/// be any: either keeps the page's word (and its loss note). A word without one does.
fn same_glyphs(page: &[Option<Glyph>], made: &[Option<Glyph>]) -> bool {
    page.len() == made.len() && page.iter().zip(made).all(|(a, b)| a.is_some() && a == b)
}

/// Can made type that draws at `made` take any word of the page's text object `o`
/// ([`take_words_drawn_at`])? Not when, square to its lines, where it draws (round it as far as
/// strokes reach) meets none of the object's pieces as the import laid them out, each grown by an
/// em: a word's box is its glyphs' advances, an em above the baseline, and lies in that. A piece
/// that wasn't laid out may draw anywhere, so it is reached.
fn reaches(o: &[Arc<Node>], made: LineBox) -> bool {
    let square = Affine::rotate(-turn(made.0));
    let drawn = (square * made.0).transform_rect_bbox(made.1).inflate(OUTLINE_REACH, OUTLINE_REACH);
    o.iter().any(|n| {
        let NodeKind::Text(t) = &n.kind else { return false };
        let Some(laid) = t.cached_bounds else { return true };
        let em = t.runs.iter().map(|r| r.style.size).fold(0.0, f64::max);
        let piece = (square * t.xf).transform_rect_bbox(laid.inflate(em, em));
        drawn.x0 <= piece.x1 && piece.x0 <= drawn.x1 && drawn.y0 <= piece.y1 && piece.y0 <= drawn.y1
    })
}

/// Is the page's text object `n` set in its own font: one the file carries, or one installed in the
/// family and style it names? Where the page draws its words is then where this machine lays them
/// out, as on any other.
fn in_its_own_font(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return true };
    let db = vectorcraft_text::FontDb::global();
    let carried = db.file_faces(t);
    t.runs.iter().enumerate().all(|(i, r)| {
        r.text.is_empty()
            || carried.get(i).is_some_and(Option::is_some)
            || matches!(db.resolve(&r.style.font_family, &r.style.font_style), Some((_, vectorcraft_text::FontMatch::Exact)))
    })
}

/// Is `page` (a word of the page's type) `made` (a made text object's word, as it shows)? Written the
/// same, case and marks too, where a ligature the page names by a character Unicode gives its
/// letters ([`ligature_letters`]: "\u{FB01}ne" for "fine") stands for those letters, or for itself.
/// A private-use character, which a page names a ligature glyph by when its font gives the glyph no
/// letters ("Qual\u{E028}y", see [`word_pieces`]), is only itself: which letters it draws isn't
/// known, so a word round it with the same letters either side ("Quality", "Qualify") isn't taken
/// as the page's, and the page's word keeps the loss note. Linear in the words' length.
fn written_as(page: &str, made: &str) -> bool {
    let mut rest = made;
    for c in page.chars() {
        // Made type has the ligature's letters, or the ligature's character itself.
        let Some(after) = ligature_letters(c).and_then(|letters| rest.strip_prefix(letters)).or_else(|| rest.strip_prefix(c)) else {
            return false;
        };
        rest = after;
    }
    rest.is_empty()
}

/// The letters of `c` if it is one of the Latin ligatures Unicode has a character for (U+FB00 to
/// U+FB04 and U+FB06: ff, fi, fl, ffi, ffl, st), which a page names a font's ligature glyph by (the
/// glyph names `fi` and `fl` read so).
fn ligature_letters(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{FB00}' => "ff",
        '\u{FB01}' => "fi",
        '\u{FB02}' => "fl",
        '\u{FB03}' => "ffi",
        '\u{FB04}' => "ffl",
        '\u{FB06}' => "st",
        _ => return None,
    })
}

/// Each word of the page's text object `o` as it is written (split at spaces) with where the
/// page draws it in its text space, in the order of its pieces: the glyphs' advances along each
/// line, a line high. Nothing for a piece on a path or set vertically, whose words don't lie along
/// a line this way.
fn positioned_line_words(o: &[Arc<Node>], mut visit: impl FnMut(usize, usize, &str, WordGlyphs)) -> Vec<(String, LineBox)> {
    let mut out = vec![];
    for (piece, n) in o.iter().enumerate() {
        let NodeKind::Text(t) = &n.kind else { continue };
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        if layout.vertical || layout.on_path {
            continue;
        }
        let text = t.plain_text();
        // Each word with the bytes of `text` it spans, in order (`word` is a slice of `text` after
        // the words before it). A ligature glyph stays in its word, whatever character the page
        // names it by ([`written_as`]).
        let mut words: Vec<(&str, std::ops::Range<usize>, Option<Rect>)> = vec![];
        let mut at = 0;
        for word in text.split_whitespace() {
            let Some(start) = text.get(at..).and_then(|rest| rest.find(word)).map(|i| at + i) else { break };
            at = start + word.len();
            words.push((word, start..at, None));
        }
        // Each glyph to the word whose bytes hold it, if any: the box of its advance, a line high.
        for g in &layout.glyphs {
            let Some(i) = words.partition_point(|(_, bytes, _)| bytes.start <= g.byte).checked_sub(1) else { continue };
            let Some((.., place)) = words.get_mut(i).filter(|(_, bytes, _)| bytes.contains(&g.byte)) else { continue };
            let size = t.runs.get(g.run).map_or(0.0, |r| r.style.size);
            let r = Rect::new(g.origin.x, g.origin.y - size, g.origin.x + g.advance, g.origin.y + 0.25 * size);
            *place = Some(place.map_or(r, |p| p.union(r)));
        }
        let by_byte = private_use_glyphs(t, &text, &layout);
        for (word, bytes, place) in words {
            if let Some(r) = place.filter(|r| r.is_finite()) {
                let glyphs = word.char_indices().filter(|&(_, c)| private_use(c)).map(|(at, _)| by_byte.get(&(bytes.start + at)).copied()).collect();
                visit(piece, bytes.start, word, glyphs);
                out.push((word.to_string(), (t.xf, r)));
            }
        }
    }
    out
}

/// Does the page draw `run`, words following one another, where made type draws at `made`: running the
/// way its lines run, its box holding half of each word (so type stacked where the page sets the words
/// along a line doesn't take them), and the words half of its box?
fn drawn_in_place(run: &[(String, LineBox)], made: LineBox) -> bool {
    // Square to the made type's lines: there its box and the words' boxes, a line high, lie along
    // the line as the type does, however the line is turned on the page.
    let turned = turn(made.0);
    let square = Affine::rotate(-turned);
    let drawn = (square * made.0).transform_rect_bbox(made.1);
    // A word's box can reach past the type's ink across its line, so that way it is taken round as
    // far as strokes reach; along the line it isn't, so the word just past the end of stacked type
    // isn't one it draws.
    let holds = |r: Rect| drawn.inflate(0.0, OUTLINE_REACH).intersect(r).area() >= 0.5 * r.area().max(1e-9);
    let half = |a: Rect, b: Rect| a.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(b).area() >= 0.5 * b.area().max(1e-9);
    // The same way round, whichever of the two turns is the shorter.
    let same_way = |xf: Affine| (turn(xf) - turned).sin().abs() < 0.02 && (turn(xf) - turned).cos() > 0.0;
    let boxes = || run.iter().map(|(_, (xf, r))| (square * *xf).transform_rect_bbox(*r));
    run.iter().all(|(_, (xf, _))| same_way(*xf)) && boxes().all(holds) && boxes().reduce(|a, b| a.union(b)).is_some_and(|place| half(place, drawn))
}

/// Take from `left` (the [`spelling`]s of a page object's words that no text object has yet) the
/// words `written` (a made text object's, as it shows them) where `page` (the object's words with
/// where the page draws each, [`positioned_line_words`]) has them following one another, none of them one
/// another text object took there (`claimed`, by the index of the page's word), each still left,
/// written the same (case and marks too, a ligature Unicode gives the letters of standing for
/// them, a private-use character for nothing but itself: [`written_as`], and then only where
/// `same_glyphs`, given the index of the page's word and of the made word, says the same glyph
/// draws it on both sides: [`same_glyphs`]), running the way the made
/// type's lines run (within about a degree), and drawn in about the place `made` where the made
/// type draws: it holds half of each word's box and the words half of it, or round them across the
/// line as far as strokes reach.
/// The boxes are compared square to the made type's lines, so on a slanted line they don't grow
/// along it. Whether they were taken (and their places marked in `claimed`); nothing is otherwise.
fn take_words_drawn_at(
    page: &[(String, LineBox)],
    claimed: &mut [bool],
    left: &mut Vec<String>,
    written: &[String],
    made: LineBox,
    same_glyphs: &dyn Fn(usize, usize) -> bool,
) -> bool {
    if written.is_empty() || written.len() > page.len() || claimed.len() != page.len() {
        return false;
    }
    for (first, run) in page.windows(written.len()).enumerate() {
        let places = first..first + written.len();
        if claimed.get(places.clone()).is_none_or(|c| c.iter().any(|&c| c)) {
            continue;
        }
        if !run.iter().zip(written).enumerate().all(|(i, ((word, _), w))| written_as(word, w) && same_glyphs(first + i, i)) {
            continue;
        }
        if !drawn_in_place(run, made) {
            continue;
        }
        // Every word of the run is still left (each piece of it, as [`object_words`] has them), as
        // many times as the run has it. The runs written as the made type writes them are the same
        // words, so the first in place decides: the words left are looked for once a call.
        let mut rest = left.clone();
        let spelled: Vec<String> = run.iter().flat_map(|(word, _)| word_pieces(word).map(spelling)).filter(|w| !w.is_empty()).collect();
        let all_left = spelled.iter().all(|w| rest.iter().position(|l| l == w).map(|i| rest.remove(i)).is_some());
        if all_left && !spelled.is_empty() {
            *left = rest;
            claimed.get_mut(places).into_iter().flatten().for_each(|c| *c = true);
        }
        return all_left && !spelled.is_empty();
    }
    false
}

/// Where one of the page's words is: its piece of type (its place in its text object), the bytes of
/// the piece's text it takes (where it starts, and how many), and, once laid out
/// ([`lay_out_words`]), where it starts to draw on the page and how its glyphs are drawn ([`Look`]).
#[derive(Clone, Debug)]
struct At {
    piece: usize,
    byte: usize,
    len: usize,
    start: Option<Point>,
    look: Option<Look>,
    glyph_positions: Vec<(usize, Point)>,
}

/// How a word's glyphs are drawn on the page: each glyph in turn, its font face, glyph ID, and em (the piece's matrix times the
/// glyph's own, in points: its size, Horizontal and Vertical Scale, turn and slant) and where it is
/// drawn from where the word's first glyph is (in points on the page), each number to a hundredth of
/// a point. A word drawn twice the same way has the same look, a word on a curve or in runs of
/// different sizes included, and a word drawn at another size, with any of its glyphs at another
/// size, or with its glyphs spaced otherwise (tracking, kerning) has another. The places are on the
/// page, not in the word's em: copies with the same look have the same ems, so they are turned
/// alike. The numbers are compared exactly once rounded, not with the cells round them as places
/// are: copies painted twice are the same numbers through the same reader and layout, so they round
/// alike, and two that only fall either side of a hundredth are taken as two copies, which keeps the
/// note.
type Look = Vec<(u32, u32, [i64; 4], [i64; 2])>;

/// Words of the page, each with where it is.
type Placed = Vec<(String, At)>;

/// The size (points) of the cells the page's words start to draw in. A repaint group occupies
/// at most two neighbouring cells per axis; copies two cells apart are never the same repaint.
const SAME_PLACE: f64 = 0.5;
type Cell = (i64, i64);
impl At {
    /// Split a joined word at a boundary in its normalized spelling. A missing cluster start or
    /// unknown glyph appearance cannot identify either constituent as an existing repaint.
    fn joined_parts(&self, boundary: usize) -> [At; 2] {
        let unknown = || At { piece: self.piece, byte: self.byte, len: self.len, start: None, look: None, glyph_positions: vec![] };
        let Some(look) = &self.look else { return [unknown(), unknown()] };
        let Some(split) = self.glyph_positions.iter().position(|(byte, _)| *byte == boundary) else { return [unknown(), unknown()] };
        if split == 0 || split >= look.len() || self.glyph_positions.len() != look.len() {
            return [unknown(), unknown()];
        }
        let make = |range: std::ops::Range<usize>| {
            let start = self.glyph_positions[range.start].1;
            let look = look[range.clone()]
                .iter()
                .zip(&self.glyph_positions[range])
                .map(|(&(face, gid, em, _), &(_, point))| (face, gid, em, [steps(point.x - start.x, 0.01), steps(point.y - start.y, 0.01)]))
                .collect();
            At { start: Some(start), look: Some(look), ..unknown() }
        };
        [make(0..split), make(split..look.len())]
    }

    fn cell(&self) -> Option<Cell> {
        self.start
            .filter(|p| p.x.is_finite() && p.y.is_finite())
            .zip(self.look.as_ref())
            .map(|(p, _)| (steps(p.x, SAME_PLACE), steps(p.y, SAME_PLACE)))
    }
}

/// A repaint group includes only accepted copies and spans at most one cell on either axis.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PlaceBounds {
    min: Cell,
    max: Cell,
}

impl PlaceBounds {
    fn including(self, cell: Cell) -> Option<Self> {
        let min = (self.min.0.min(cell.0), self.min.1.min(cell.1));
        let max = (self.max.0.max(cell.0), self.max.1.max(cell.1));
        (max.0 - min.0 <= 1 && max.1 - min.1 <= 1).then_some(Self { min, max })
    }
}

/// Match objects at known repaint positions in stable geometric order, independent of paint order.
fn canonical_order<'a>(objects: impl Iterator<Item = &'a Placed>, budget: &mut usize) -> Option<Vec<usize>> {
    let objects: Vec<_> = objects.collect();
    let weight = objects
        .iter()
        .flat_map(|words| words.iter())
        .try_fold(0usize, |n, (w, at)| n.checked_add(w.len().checked_add(at.look.as_ref().map_or(0, Vec::len))?.checked_add(1)?))?;
    let levels = usize::BITS - objects.len().max(1).leading_zeros();
    *budget = budget.checked_sub(weight.checked_mul(levels as usize)?)?;
    let positions: Vec<_> = objects.iter().enumerate().filter(|(_, words)| words.iter().any(|(_, at)| at.cell().is_some())).map(|(i, _)| i).collect();
    let mut sorted = positions.clone();
    sorted.sort_by(|&a, &b| objects[a].iter().map(|(w, at)| (at.cell(), w, &at.look)).cmp(objects[b].iter().map(|(w, at)| (at.cell(), w, &at.look))));
    let mut order: Vec<_> = (0..objects.len()).collect();
    for (position, object) in positions.into_iter().zip(sorted) {
        order[position] = object;
    }
    Some(order)
}

/// A competing set of threaded holders is allocated separately from the usual per-frame Takes.
/// If a complex or exhausted allocation cannot establish a match, it stays explicitly unchecked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ThreadReservation {
    Unmanaged,
    Matched,
    Unmatched,
    Unchecked,
}

struct WordDemand<'a> {
    objects: Vec<usize>,
    slots: Vec<usize>,
    look: Option<&'a Look>,
    bounds: Option<PlaceBounds>,
}

/// Direct word needs of page objects that still require a joined match. These are
/// tentative: they can guide competing assignments but cannot spend an occurrence
/// before the whole object has matched.
type JoinNeeds<'a> = std::collections::HashMap<&'a str, Vec<Vec<usize>>>;

fn joined_object_needs<'a>(
    words: &[&'a (String, At)],
    eligible: &[usize],
    by: &[&PageHolder],
    needs: &mut JoinNeeds<'a>,
    budget: &mut usize,
) -> Option<bool> {
    if !has_join_candidate(words.iter().copied(), by, false, budget)? {
        return Some(false);
    }
    for &entry in words {
        let (word, at) = entry;
        // Keep join-capable words in the whole-object transaction. Its other
        // direct words must still be represented in competing assignments.
        if has_join_candidate(std::iter::once(entry), by, false, budget)? {
            continue;
        }
        let mut candidates = vec![];
        for page in by {
            *budget = budget.checked_sub(page.holder.spelled.len().saturating_add(word.len()).max(1))?;
            if page.counted && page.covers(at) && eligible.binary_search(&page.holder.slot).is_ok() && page.holder.spelled.contains(word.as_str()) {
                candidates.push(page.holder.slot);
            }
        }
        if !candidates.is_empty() {
            needs.entry(word).or_default().push(candidates);
        }
    }
    Some(true)
}

/// Assign one group to a holder with remaining capacity, moving earlier assignments along an
/// alternating path when needed. The iterative search is bounded by the same comparison budget.
fn assign_demand(
    group: usize,
    demands: &[WordDemand<'_>],
    capacities: &std::collections::HashMap<usize, usize>,
    assigned: &mut [Option<usize>],
    occupants: &mut std::collections::HashMap<usize, Vec<usize>>,
    budget: &mut usize,
) -> Option<bool> {
    let mut queue = std::collections::VecDeque::from([group]);
    let mut parents = std::collections::HashMap::new();
    let mut seen = std::collections::HashSet::from([group]);
    while let Some(current) = queue.pop_front() {
        for &slot in &demands[current].slots {
            *budget = budget.checked_sub(1)?;
            if let std::collections::hash_map::Entry::Vacant(parent) = parents.entry(slot) {
                parent.insert(current);
            } else {
                continue;
            }
            let holders = occupants.entry(slot).or_default();
            if holders.len() < capacities.get(&slot).copied().unwrap_or_default() {
                // Free capacity found. Walk the alternating path back to the unmatched demand.
                let mut available = slot;
                loop {
                    *budget = budget.checked_sub(1)?;
                    let moved = *parents.get(&available)?;
                    let previous = assigned[moved].replace(available);
                    occupants.entry(available).or_default().push(moved);
                    let Some(previous) = previous else { return Some(true) };
                    let entries = occupants.get_mut(&previous)?;
                    *budget = budget.checked_sub(entries.len())?;
                    let position = entries.iter().position(|&entry| entry == moved)?;
                    entries.swap_remove(position);
                    available = previous;
                }
            }
            *budget = budget.checked_sub(holders.len())?;
            for &holder in holders.iter() {
                if seen.insert(holder) {
                    queue.push_back(holder);
                }
            }
        }
    }
    Some(false)
}

/// The connected sets of page objects that compete for at least one threaded holder. A separate
/// holder with no shared candidates must keep its own budget and matching state. Candidate edges
/// were already bounded by the geometry checks; each edge is visited once here.
fn competing_components(eligible: &[Vec<usize>], order: &[usize]) -> Vec<Vec<usize>> {
    let mut by_slot = std::collections::HashMap::<usize, Vec<usize>>::new();
    for (j, slots) in eligible.iter().enumerate() {
        for &slot in slots {
            by_slot.entry(slot).or_default().push(j);
        }
    }
    let mut component_of = vec![None; eligible.len()];
    let mut components = Vec::new();
    for &start in order {
        if eligible[start].len() < 2 || component_of[start].is_some() {
            continue;
        }
        let id = components.len();
        components.push(Vec::new());
        component_of[start] = Some(id);
        let mut pending = std::collections::VecDeque::from([start]);
        while let Some(j) = pending.pop_front() {
            for slot in &eligible[j] {
                if let Some(objects) = by_slot.remove(slot) {
                    for object in objects {
                        if component_of[object].is_none() {
                            component_of[object] = Some(id);
                            pending.push_back(object);
                        }
                    }
                }
            }
        }
    }
    for &j in order {
        if let Some(id) = component_of[j] {
            components[id].push(j);
        }
    }
    components
}

#[cfg(test)]
fn reserve_threaded_matches(
    words: &[Vec<&(String, At)>],
    eligible: &[Vec<usize>],
    order: &[usize],
    spelled: &[String],
    budget: &mut usize,
) -> Vec<ThreadReservation> {
    reserve_threaded_matches_with_usage(words, eligible, order, spelled, budget, None, None).0
}

struct AssignedOccurrence<'a> {
    slot: usize,
    word: &'a str,
    end: Option<usize>,
    place: Option<(&'a Look, Cell, PlaceBounds)>,
}

fn commit_assigned_occurrences(takes: &mut std::collections::HashMap<usize, Takes>, usage: Vec<AssignedOccurrence<'_>>) {
    for AssignedOccurrence { slot, word, end, place } in usage {
        let taken = takes.entry(slot).or_default().0.entry(word.to_owned()).or_default();
        if let Some(end) = end {
            taken.next = end;
        }
        if let Some((look, anchor, bounds)) = place {
            taken.places.entry(look.clone()).or_default().insert(anchor, bounds);
        }
    }
}

type StagedRepaints<'a> = std::collections::HashMap<(usize, &'a str, &'a Look, Cell), PlaceBounds>;

/// A single-word object can use a repaint already accepted in the original path-box pass. Stage only the group
/// bounds, keeping the cursor and distinct occurrences available for other objects. The component commits the
/// staged groups along with its fresh assignments, or drops both on exhaustion.
fn committed_repaint<'a>(
    word: &'a str,
    at: &'a At,
    eligible: &[usize],
    initial: &std::collections::HashMap<usize, Takes>,
    staged: &mut StagedRepaints<'a>,
    budget: &mut usize,
) -> Option<(Option<AssignedOccurrence<'a>>, bool)> {
    let Some((cell @ (x, y), look)) = at.cell().zip(at.look.as_ref()) else { return Some((None, false)) };
    let mut contested = false;
    for &slot in eligible {
        *budget = budget.checked_sub(word.len().max(1))?;
        let Some(taken) = initial.get(&slot).and_then(|takes| takes.0.get(word)) else { continue };
        *budget = budget.checked_sub(look.len().max(1))?;
        let Some(groups) = taken.places.get(look) else { continue };
        for anchor in (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (x + dx, y + dy))) {
            *budget = budget.checked_sub(1)?;
            let Some(original) = groups.get(&anchor).filter(|bounds| bounds.including(cell).is_some()) else { continue };
            *budget = budget.checked_sub(look.len().saturating_add(word.len()).max(1))?;
            let key = (slot, word, look, anchor);
            let before = staged.get(&key).unwrap_or(original);
            if let Some(bounds) = before.including(cell) {
                *budget = budget.checked_sub(look.len().saturating_add(word.len()).max(1).saturating_mul(2))?;
                staged.insert(key, bounds);
                return Some((Some(AssignedOccurrence { slot, word, end: None, place: Some((look, anchor, bounds)) }), contested));
            }
            // Another compatible copy already extended the group. A remaining lack of capacity is ambiguous.
            contested = true;
        }
    }
    Some((None, contested))
}

fn reserve_threaded_matches_with_usage<'a>(
    words: &[Vec<&'a (String, At)>],
    eligible: &[Vec<usize>],
    order: &[usize],
    spelled: &[String],
    budget: &mut usize,
    initial: Option<&std::collections::HashMap<usize, Takes>>,
    holders: Option<&[Vec<PageHolder>]>,
) -> (Vec<ThreadReservation>, Vec<AssignedOccurrence<'a>>) {
    let mut result = vec![ThreadReservation::Unmanaged; words.len()];
    let mut usage = Vec::new();
    for component in competing_components(eligible, order) {
        // A valid joined alternative can release a direct occurrence needed by an exclusive
        // copy. Keep its candidate edges for the component, but leave its object for the final
        // transactional comparison. An exhausted detection affects this component alone.
        let mut join_needs = JoinNeeds::new();
        let local_words: Option<Vec<_>> = component
            .iter()
            .map(|&j| {
                if let Some(holders) = holders {
                    let by: Vec<_> = holders[j].iter().collect();
                    if joined_object_needs(&words[j], &eligible[j], &by, &mut join_needs, budget)? {
                        return Some(vec![]);
                    }
                }
                Some(words[j].clone())
            })
            .collect();
        let Some(local_words) = local_words else {
            for j in component {
                if !words[j].is_empty() {
                    result[j] = ThreadReservation::Unchecked;
                }
            }
            continue;
        };
        let local_eligible: Vec<_> = component.iter().map(|&j| eligible[j].clone()).collect();
        let local_holders = holders.map(|holders| component.iter().map(|&j| holders[j].as_slice()).collect::<Vec<_>>());
        let (reservations, allocated) =
            reserve_competing_words(&local_words, &local_eligible, spelled, budget, initial, local_holders.as_deref(), &join_needs);
        usage.extend(allocated);
        for (j, reservation) in component.into_iter().zip(reservations) {
            result[j] = reservation;
        }
    }
    (result, usage)
}

/// Reserve the remaining words in competing holders. Copies with equal candidate sets and
/// compatible repaint bounds consume one occurrence. Each word of a multiword object is a demand
/// of its own among the holders that hold its piece, after the single words: the object is matched
/// only when every one of its words has an occurrence, and only then are they spent. Unresolved
/// allocations are unchecked instead of spending another object's known occurrence.
fn reserve_competing_words<'a>(
    words: &[Vec<&'a (String, At)>],
    eligible: &[Vec<usize>],
    spelled: &[String],
    budget: &mut usize,
    initial: Option<&std::collections::HashMap<usize, Takes>>,
    holders: Option<&[&[PageHolder]]>,
    join_needs: &JoinNeeds<'a>,
) -> (Vec<ThreadReservation>, Vec<AssignedOccurrence<'a>>) {
    // Initialize every competing demand to unchecked. An exhausted allocation cannot claim a
    // match or omission for a demand it has not resolved.
    let mut result: Vec<_> = words.iter().map(|w| if w.is_empty() { ThreadReservation::Unmanaged } else { ThreadReservation::Unchecked }).collect();
    let mut usage = Vec::new();
    let allocated = (|| {
        let mut by_word = std::collections::BTreeMap::<&str, Vec<WordDemand<'_>>>::new();
        // The words of multiword objects, each with its object, and the objects short of a word.
        let mut several = std::collections::BTreeMap::<&str, Vec<(usize, WordDemand<'_>)>>::new();
        let mut several_objects = vec![];
        let mut short = std::collections::HashSet::<usize>::new();
        let mut ambiguous_words = std::collections::HashSet::<&str>::new();
        let mut staged = StagedRepaints::new();
        for (j, object_words) in words.iter().enumerate() {
            if result[j] != ThreadReservation::Unchecked {
                continue;
            }
            if object_words.len() != 1 {
                // A multiword allocation is all or nothing: its words are allocated after the single
                // words, and a shortage among them leaves it unchecked, never unmatched, as another
                // allocation might have fitted it. A word absent from all possible holders is a
                // confirmed omission even without that allocation.
                if every_word_has_a_candidate(object_words, &eligible[j], spelled, holders.map(|holders| holders[j]), budget)? {
                    ambiguous_words.extend(object_words.iter().map(|(word, _)| word.as_str()));
                    for (word, demand) in word_demands(object_words, &eligible[j], holders.map(|holders| holders[j]), budget)? {
                        several.entry(word).or_default().push((j, demand));
                    }
                    several_objects.push(j);
                } else {
                    result[j] = ThreadReservation::Unmatched;
                }
                continue;
            }
            let (word, at) = object_words[0];
            if let Some(initial) = initial {
                let (repaint, contested) = committed_repaint(word, at, &eligible[j], initial, &mut staged, budget)?;
                if let Some(repaint) = repaint {
                    usage.push(repaint);
                    result[j] = ThreadReservation::Matched;
                    continue;
                }
                if contested {
                    ambiguous_words.insert(word);
                }
            }
            let demands = by_word.entry(word).or_default();
            let cell = at.cell();
            let mut repaint = None;
            if let Some(cell) = cell {
                for (k, demand) in demands.iter().enumerate() {
                    let cost = demand.slots.len().saturating_add(at.look.as_ref().map_or(0, Vec::len)).saturating_add(1);
                    *budget = budget.checked_sub(cost)?;
                    if demand.look == at.look.as_ref()
                        && let Some(bounds) = demand.bounds.and_then(|b| b.including(cell))
                    {
                        // A different compatible grouping might alter which copies consume an
                        // occurrence. Do not claim a shortage from an ambiguous grouping.
                        ambiguous_words.insert(word);
                        if demand.slots == eligible[j] && repaint.is_none() {
                            repaint = Some((k, bounds));
                        }
                    }
                }
            }
            if let Some((k, bounds)) = repaint {
                demands[k].objects.push(j);
                demands[k].bounds = Some(bounds);
            } else {
                demands.push(WordDemand {
                    objects: vec![j],
                    slots: eligible[j].clone(),
                    look: at.look.as_ref(),
                    bounds: cell.map(|c| PlaceBounds { min: c, max: c }),
                });
            }
        }
        let repainted = repainted_objects(&several, &by_word, eligible, initial, budget)?;
        let all_words: std::collections::BTreeSet<&str> = by_word.keys().chain(several.keys()).copied().collect();
        let mut allocations = vec![];
        for word in all_words {
            let mut demands = by_word.remove(word).unwrap_or_default();
            let direct_count = demands.len();
            if let Some(needs) = join_needs.get(word) {
                for slots in needs {
                    *budget = budget.checked_sub(slots.len())?;
                    demands.push(WordDemand { objects: vec![], slots: slots.clone(), look: None, bounds: None });
                }
            }
            // The multiword objects' words come last: they are measured with the others, but only
            // fill what the single words and the joined words leave, through augmenting paths
            // that never unassign them, so those are assigned exactly as without them.
            let mut owners = vec![];
            for (object, demand) in several.remove(word).unwrap_or_default().into_iter().filter(|(object, _)| !repainted.contains(object)) {
                owners.push(object);
                demands.push(demand);
            }
            let (capacities, ends) = competing_capacities(&mut demands, word, spelled, budget, initial)?;
            let several_demands = demands.split_off(demands.len() - owners.len());
            let (mut assigned, joined) = assign_with_join_needs(&mut demands, direct_count, &capacities, budget)?;
            settle_single_words(&demands[..direct_count], &assigned, ambiguous_words.contains(word), &mut result);
            // Joined words whose demands couldn't all be assigned hold no occurrences here: the
            // multiword objects that need this word could take one a joined word needs, so they
            // take none and stay unchecked.
            let several_demands = if joined || join_needs.get(word).is_none_or(Vec::is_empty) {
                several_demands
            } else {
                short.extend(owners.drain(..));
                vec![]
            };
            let first = assign_several(&mut demands, several_demands, &mut assigned, joined.then_some(direct_count), &capacities, budget)?;
            short.extend(assigned[first..].iter().zip(&owners).filter(|(slot, _)| slot.is_none()).map(|(_, object)| *object));
            let owners: Vec<_> = std::iter::repeat_n(None, first).chain(owners.into_iter().map(Some)).collect();
            allocations.push((word, demands, assigned, owners, ends));
        }
        short.extend(repainted);
        for object in several_objects {
            if !short.contains(&object) {
                result[object] = ThreadReservation::Matched;
            }
        }
        if initial.is_some() {
            for allocation in allocations {
                spend_assigned(allocation, &short, &mut usage, budget)?;
            }
        }
        Some(())
    })();
    if allocated.is_none() {
        usage.clear();
        // Discard partial results if the complete reservation could not be established.
        for item in &mut result {
            if matches!(item, ThreadReservation::Matched | ThreadReservation::Unmatched) {
                *item = ThreadReservation::Unchecked;
            }
        }
    }
    (result, usage)
}

/// The single words' objects of `demands`, by whether each demand is `assigned` a holder: matched,
/// or unmatched where the word had no holder or no other grouping of its copies could change that
/// (`ambiguous`).
fn settle_single_words(demands: &[WordDemand<'_>], assigned: &[Option<usize>], ambiguous: bool, result: &mut [ThreadReservation]) {
    for (demand, slot) in demands.iter().zip(assigned) {
        for &object in &demand.objects {
            if slot.is_some() {
                result[object] = ThreadReservation::Matched;
            } else if demand.slots.is_empty() || !ambiguous {
                result[object] = ThreadReservation::Unmatched;
            }
        }
    }
}

/// A word of a multiword object and its demand: the eligible holders that hold its piece.
fn word_demands<'a>(
    object_words: &[&'a (String, At)],
    eligible: &[usize],
    holders: Option<&[PageHolder]>,
    budget: &mut usize,
) -> Option<Vec<(&'a str, WordDemand<'a>)>> {
    let mut demands = vec![];
    for &(word, at) in object_words {
        let mut slots = vec![];
        for &slot in eligible {
            if let Some(holders) = holders {
                *budget = budget.checked_sub(holders.len())?;
                if !holders.iter().any(|page| page.holder.slot == slot && page.covers(at)) {
                    continue;
                }
            }
            slots.push(slot);
        }
        let bounds = at.cell().map(|c| PlaceBounds { min: c, max: c });
        demands.push((word.as_str(), WordDemand { objects: vec![], slots, look: at.look.as_ref(), bounds }));
    }
    Some(demands)
}

/// The multiword objects a word of which may repaint another copy of it (drawn alike, at a
/// neighbouring place: one of the single words, another multiword object's or its own, or an
/// occurrence accepted before this allocation, in `initial`): it might share that copy's
/// occurrence, so such an object stays unchecked rather than spend a second one.
fn repainted_objects(
    several: &std::collections::BTreeMap<&str, Vec<(usize, WordDemand<'_>)>>,
    by_word: &std::collections::BTreeMap<&str, Vec<WordDemand<'_>>>,
    eligible: &[Vec<usize>],
    initial: Option<&std::collections::HashMap<usize, Takes>>,
    budget: &mut usize,
) -> Option<std::collections::HashSet<usize>> {
    let near = |a: Cell, b: Cell| (a.0 - b.0).abs() <= 2 && (a.1 - b.1).abs() <= 2;
    let mut repainted = std::collections::HashSet::new();
    for (&word, list) in several {
        for (k, (object, demand)) in list.iter().enumerate() {
            let (Some(look), Some(cell)) = (demand.look, demand.bounds.map(|b| b.min)) else { continue };
            let singles = by_word.get(word).into_iter().flatten().map(|d| (d.look, d.bounds));
            let others = list.iter().enumerate().filter(|(i, _)| *i != k).map(|(_, (_, d))| (d.look, d.bounds));
            let mut seen = false;
            for (other, bounds) in singles.chain(others) {
                *budget = budget.checked_sub(look.len().max(1))?;
                seen |= other == Some(look) && bounds.is_some_and(|b| near(b.min, cell) || near(b.max, cell));
            }
            for slot in &eligible[*object] {
                let Some(groups) = initial.and_then(|t| t.get(slot)).and_then(|t| t.0.get(word)).and_then(|t| t.places.get(look)) else {
                    continue;
                };
                *budget = budget.checked_sub(groups.len().max(1))?;
                seen |= groups.keys().any(|&anchor| near(anchor, cell));
            }
            if seen {
                repainted.insert(*object);
            }
        }
    }
    Some(repainted)
}

/// Add the multiword objects' demands for a word after the others in `demands`, already
/// `assigned`, and fill what those leave. The joined words' demands, kept assigned meanwhile so
/// that their occurrences stay theirs, start at `joined` and are dropped after. Where the
/// multiword demands start.
fn assign_several<'a>(
    demands: &mut Vec<WordDemand<'a>>,
    several: Vec<WordDemand<'a>>,
    assigned: &mut Vec<Option<usize>>,
    joined: Option<usize>,
    capacities: &std::collections::HashMap<usize, usize>,
    budget: &mut usize,
) -> Option<usize> {
    let first = demands.len();
    demands.extend(several);
    assign_more(demands, first, capacities, assigned, budget)?;
    let Some(joined) = joined else { return Some(first) };
    demands.drain(joined..first);
    assigned.drain(joined..first);
    Some(joined)
}

/// One word's allocation: its demands, the holder each is assigned, the multiword object each is
/// a word of, if any, and where each holder's occurrences of it end.
type WordAllocation<'a> = (&'a str, Vec<WordDemand<'a>>, Vec<Option<usize>>, Vec<Option<usize>>, std::collections::HashMap<usize, Vec<usize>>);

/// Spend the occurrences assigned to a word, but none of those given to a multiword object `short`
/// of another word.
fn spend_assigned<'a>(
    (word, demands, assigned, owners, ends): WordAllocation<'a>,
    short: &std::collections::HashSet<usize>,
    usage: &mut Vec<AssignedOccurrence<'a>>,
    budget: &mut usize,
) -> Option<()> {
    let mut used = std::collections::HashMap::<usize, usize>::new();
    for ((demand, slot), owner) in demands.iter().zip(assigned).zip(owners) {
        let Some(slot) = slot.filter(|_| owner.is_none_or(|object| !short.contains(&object))) else { continue };
        let n = used.entry(slot).or_default();
        let place = demand.look.zip(demand.bounds).map(|(look, bounds)| (look, bounds.min, bounds));
        *budget = budget.checked_sub(place.map_or(1, |(look, _, _)| look.len().max(1)))?;
        usage.push(AssignedOccurrence { slot, word, end: Some(*ends.get(&slot)?.get(*n)?), place });
        *n += 1;
    }
    Some(())
}

/// Try an assignment that leaves every tentative joined object's direct demand
/// available. Commit only the original single-word groups. If this complete
/// assignment is impossible (including a potential repaint of a tentative
/// demand), retain the original competing allocation and its shortage checks.
/// Where it is complete, the joined demands stay in `demands`, assigned, so that
/// later demands can't take what they hold; the flag says so, and the caller
/// drops them after.
fn assign_with_join_needs(
    demands: &mut Vec<WordDemand<'_>>,
    direct_count: usize,
    capacities: &std::collections::HashMap<usize, usize>,
    budget: &mut usize,
) -> Option<(Vec<Option<usize>>, bool)> {
    let mut assigned = assign_all_demands(demands, capacities, budget)?;
    if demands.len() > direct_count {
        if assigned.iter().all(Option::is_some) {
            return Some((assigned, true));
        }
        demands.truncate(direct_count);
        assigned = assign_all_demands(demands, capacities, budget)?;
    }
    Some((assigned, false))
}

fn assign_all_demands(
    demands: &[WordDemand<'_>],
    capacities: &std::collections::HashMap<usize, usize>,
    budget: &mut usize,
) -> Option<Vec<Option<usize>>> {
    let mut assigned = vec![None; demands.len()];
    let mut occupants = std::collections::HashMap::new();
    for group in 0..demands.len() {
        assign_demand(group, demands, capacities, &mut assigned, &mut occupants, budget)?;
    }
    Some(assigned)
}

/// Assign the demands from `first` on to holders with remaining capacity, after those before it,
/// moving earlier assignments along alternating paths but never unassigning one.
fn assign_more(
    demands: &[WordDemand<'_>],
    first: usize,
    capacities: &std::collections::HashMap<usize, usize>,
    assigned: &mut Vec<Option<usize>>,
    budget: &mut usize,
) -> Option<()> {
    let mut occupants = std::collections::HashMap::<usize, Vec<usize>>::new();
    for (group, slot) in assigned.iter().enumerate() {
        if let Some(slot) = slot {
            *budget = budget.checked_sub(1)?;
            occupants.entry(*slot).or_default().push(group);
        }
    }
    assigned.resize(demands.len(), None);
    for group in first..demands.len() {
        assign_demand(group, demands, capacities, assigned, &mut occupants, budget)?;
    }
    Some(())
}

/// Independently check each remaining word of a multiword object, without allocating any occurrences.
/// In the all-made comparison, a holder is a candidate only for the piece its own boxes cover.
fn every_word_has_a_candidate(
    words: &[&(String, At)],
    eligible: &[usize],
    spelled: &[String],
    holders: Option<&[PageHolder]>,
    budget: &mut usize,
) -> Option<bool> {
    'word: for (word, at) in words {
        for &slot in eligible {
            if let Some(holders) = holders {
                *budget = budget.checked_sub(holders.len())?;
                if !holders.iter().any(|page| page.holder.slot == slot && page.covers(at)) {
                    continue;
                }
            }
            let text = spelled.get(slot)?;
            *budget = budget.checked_sub(text.len().saturating_add(word.len()).max(1))?;
            if text.contains(word.as_str()) {
                continue 'word;
            }
        }
        return Some(false);
    }
    Some(true)
}

/// Measure each candidate holder once for the word. When the counting pass needs its assignments
/// later, keep only as many occurrence boundaries as candidate demand edges can actually use.
type Capacities = (std::collections::HashMap<usize, usize>, std::collections::HashMap<usize, Vec<usize>>);

fn competing_capacities(
    demands: &mut [WordDemand<'_>],
    word: &str,
    spelled: &[String],
    budget: &mut usize,
    initial: Option<&std::collections::HashMap<usize, Takes>>,
) -> Option<Capacities> {
    let mut capacities = std::collections::HashMap::new();
    let mut ends = std::collections::HashMap::new();
    let mut needed = std::collections::HashMap::<usize, usize>::new();
    if initial.is_some() {
        for demand in demands.iter() {
            *budget = budget.checked_sub(demand.slots.len())?;
            for &slot in &demand.slots {
                *needed.entry(slot).or_default() += 1;
            }
        }
    }
    for demand in demands.iter_mut() {
        for &slot in &demand.slots {
            if let std::collections::hash_map::Entry::Vacant(entry) = capacities.entry(slot) {
                let text = spelled.get(slot)?;
                *budget = budget.checked_sub(text.len().saturating_add(word.len()).max(1))?;
                if let Some(takes) = initial {
                    let start = takes.get(&slot).and_then(|t| t.0.get(word)).map_or(0, |taken| taken.next);
                    let remaining = text.get(start..)?;
                    let positions: Vec<_> = remaining.match_indices(word).take(*needed.get(&slot)?).map(|(at, _)| start + at + word.len()).collect();
                    entry.insert(positions.len());
                    ends.insert(slot, positions);
                } else {
                    entry.insert(text.match_indices(word).count());
                }
            }
        }
        demand.slots.retain(|slot| capacities.get(slot).is_some_and(|&n| n > 0));
    }
    Some((capacities, ends))
}

/// The page's words that made type's text (a threaded frame's share, or the text of type on a path
/// for the pieces its glyphs' box holds) has taken. A word is taken as many times as the text
/// spells it ([`spelling`], one time after another, never two overlapping), so a word the text
/// shows once is one of the page's text objects that draw it, and another one is left. It is found
/// in the text's spelling, as other made type finds it, so a piece of a word, or two words the page
/// joined, is found too, and words don't take from each other: the order the page gives them in
/// doesn't change what is found. The page's copies of a word that start to draw at one place, their
/// glyphs drawn alike (it paints type once for its fill and again for its stroke, line by line or in
/// two passes, in pieces cut alike or not), take it once. A copy whose start or look isn't known is
/// taken on its own: it is never at one place with another.
#[derive(Default)]
struct Takes(std::collections::HashMap<String, Taken>);

/// One word made type's text has taken: where in the text's spelling the next time it spells it is
/// looked for, and the places on the page that took it: by how the copy there is drawn ([`Look`]),
/// the cells ([`SAME_PLACE`]) it starts to draw in.
#[derive(Default)]
struct Taken {
    next: usize,
    places: std::collections::HashMap<Look, std::collections::HashMap<Cell, PlaceBounds>>,
}

/// The state changed by one attempted occurrence. Reversing these in order restores only the
/// changed cursors and group bounds, without copying a frame's accumulated match table.
struct TakeUndo<'a> {
    word: &'a str,
    previous: Option<usize>,
    place: Option<PlaceUndo>,
}

struct PlaceUndo {
    anchor: Cell,
    look: Look,
    previous: Option<PlaceBounds>,
}

impl Takes {
    /// Take the words of one of the page's text objects that made type's text, spelled `spelled`,
    /// has left, leaving the others in `words`.
    #[cfg(test)]
    fn take(&mut self, words: &mut Placed, spelled: &str, budget: &mut usize) -> Option<()> {
        let mut remaining = Some(());
        words.retain(|(w, at)| {
            if remaining.is_none() {
                return true;
            }
            match self.take_one(w, at, spelled, budget) {
                Some(taken) => !taken,
                None => {
                    remaining = None;
                    true
                }
            }
        });
        remaining
    }

    /// Take the page's word `w` at `at`, if a copy of it there took it already or made type's text
    /// spells it once more.
    #[cfg(test)]
    fn take_one(&mut self, w: &str, at: &At, spelled: &str, budget: &mut usize) -> Option<bool> {
        self.take_one_recording(w, at, spelled, budget, None)
    }

    fn take_one_recording<'a>(
        &mut self,
        w: &'a str,
        at: &At,
        spelled: &str,
        budget: &mut usize,
        undo: Option<&mut Vec<TakeUndo<'a>>>,
    ) -> Option<bool> {
        let previous = self.0.get(w).map(|taken| taken.next);
        // An unknown place or look never identifies a repaint.
        let place = at.cell().zip(at.look.as_ref());
        if let Some((cell @ (x, y), look)) = place {
            *budget = budget.checked_sub(look.len().max(1))?;
            if let Some(groups) = self.0.get_mut(w).and_then(|taken| taken.places.get_mut(look)) {
                // A compatible group anchor is in one of the nine neighboring cells. Choose
                // the earliest one if a cell can join more than one group.
                let matching = (-1..=1)
                    .flat_map(|dx| (-1..=1).map(move |dy| (x + dx, y + dy)))
                    .filter_map(|anchor| groups.get(&anchor).and_then(|bounds| bounds.including(cell).map(|next| (anchor, *bounds, next))))
                    .min_by_key(|(anchor, _, _)| *anchor);
                if let Some((anchor, before, after)) = matching {
                    if before != after {
                        groups.insert(anchor, after);
                        if let Some(changes) = undo {
                            changes.push(TakeUndo {
                                word: w,
                                previous,
                                place: Some(PlaceUndo { anchor, look: look.clone(), previous: Some(before) }),
                            });
                        }
                    }
                    return Some(true);
                }
            }
        }
        let next = previous.unwrap_or_default();
        let rest = spelled.get(next..)?;
        // Each distinct word can scan a different suffix of this frame's spelling. Charge that
        // work before searching, including the needle, even when the word occurs nowhere.
        *budget = budget.checked_sub(rest.len().saturating_add(w.len()).max(1))?;
        let taken = match self.0.get_mut(w) {
            Some(taken) => taken,
            None => self.0.entry(w.to_owned()).or_default(),
        };
        let mut inserted = None;
        let found = match rest.find(w) {
            Some(i) => {
                taken.next = next + i + w.len();
                if let Some((cell, look)) = place {
                    taken.places.entry(look.clone()).or_default().insert(cell, PlaceBounds { min: cell, max: cell });
                    if undo.is_some() {
                        inserted = Some(PlaceUndo { anchor: cell, look: look.clone(), previous: None });
                    }
                }
                true
            }
            None => {
                // Spelled no more times: don't look again.
                taken.next = spelled.len();
                false
            }
        };
        if let Some(changes) = undo {
            changes.push(TakeUndo { word: w, previous, place: inserted });
        }
        Some(found)
    }

    fn restore(&mut self, changes: Vec<TakeUndo<'_>>) {
        for change in changes.into_iter().rev() {
            let Some(next) = change.previous else {
                self.0.remove(change.word);
                continue;
            };
            if let Some(taken) = self.0.get_mut(change.word) {
                taken.next = next;
                if let Some(place) = change.place
                    && let Some(groups) = taken.places.get_mut(&place.look)
                {
                    if let Some(bounds) = place.previous {
                        groups.insert(place.anchor, bounds);
                    } else {
                        groups.remove(&place.anchor);
                    }
                    if groups.is_empty() {
                        taken.places.remove(&place.look);
                    }
                }
            }
        }
    }
}

/// The text each frame of a story threaded through several frames shows, by slot: the story is made
/// whole in its first frame's text object, and the later frames, empty here, are threaded to it after
/// this and show the rest of it, as the opened document flows it through them
/// ([`vectorcraft_text::thread::distribute`], in the fonts the import has), the overflow that the
/// last frame doesn't show left out ([`vectorcraft_text::thread::shown_bytes`]). A story with a frame
/// whose type isn't made, or that a look draws, or two slots of one frame, isn't flowed: each of its
/// frames has its own text.
#[derive(Default)]
struct ThreadedShares {
    /// Styled slices for line matching, kept only on the word comparison pass.
    frames: std::collections::HashMap<usize, vectorcraft_doc::TextObject>,
    known: std::collections::HashMap<usize, String>,
    /// Eligible frames of stories whose layout exceeded the remaining comparison budget.
    unknown: std::collections::HashSet<usize>,
    glyph_boxes: std::collections::HashMap<usize, Rect>,
}

impl ThreadedShares {
    /// Put the glyph boxes measured on the flowed path frames in `boxes` and in the regions of `content`.
    /// The original path or region geometry is preserved: only the glyph box is extended.
    fn set_glyph_boxes(&self, content: &mut [Content], boxes: &mut Vec<Option<[Rect; 2]>>) {
        for (&slot, &glyphs) in &self.glyph_boxes {
            let Content::Made(node, region, _) = &mut content[slot] else { continue };
            let path = region.map(|r| region_boxes(boxes, slot, r)[0]).or_else(|| node.visual_bounds()).unwrap_or(glyphs);
            // region_boxes accepts the pair only when its union equals the recorded region.
            *region = Some(path.union(glyphs));
            boxes.resize(boxes.len().max(slot + 1), None);
            boxes[slot] = Some([path, glyphs]);
        }
    }
}

fn threaded_shares(infos: &[SlotInfo], content: &[Content], budget: &mut usize, measure_paths: bool) -> ThreadedShares {
    #[cfg(test)]
    tests::FLOWS.with(|n| n.set(n.get() + 1));
    // Each story's frames and slots, in frame order.
    let mut stories: std::collections::BTreeMap<u32, Vec<(usize, usize)>> = Default::default();
    for (slot, info) in infos.iter().enumerate() {
        if let Some(story) = info.story {
            stories.entry(story).or_default().push((info.frame, slot));
        }
    }
    let mut shares = ThreadedShares::default();
    for mut frames in stories.into_values().filter(|f| f.len() > 1) {
        frames.sort_unstable();
        if frames.windows(2).any(|w| w[0].0 == w[1].0) {
            continue;
        }
        let texts: Option<Vec<&vectorcraft_doc::TextObject>> = frames
            .iter()
            .map(|&(_, slot)| match (infos.get(slot), content.get(slot)) {
                (Some(info), Some(Content::Made(node, ..))) if info.look.is_none() => match &node.kind {
                    NodeKind::Text(t) => Some(&**t),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let Some(texts) = texts else { continue };
        let paths: Vec<_> = frames
            .iter()
            .zip(&texts)
            .map(|(&(_, slot), frame)| {
                if measure_paths
                    && infos[slot].shown
                    && matches!(frame.kind, TextKind::OnPath { .. })
                    && let Content::Made(node, ..) = &content[slot]
                {
                    Some(node.as_ref())
                } else {
                    None
                }
            })
            .collect();
        let Some(flowed) = measure_thread_with(&texts, &paths, budget, |k, frame, slice| {
            if measure_paths && !frame.vertical && !matches!(frame.kind, TextKind::OnPath { .. }) {
                let mut shown = frame.clone();
                shown.runs.clone_from(&slice.runs);
                shown.set_paragraph_styles(slice.paras.clone());
                shown.first_para_continues = slice.continues;
                shown.polytonic_ends = slice.polytonic_ends;
                shown.list_count = slice.list_count;
                shown.list_level_counts.clone_from(&slice.list_level_counts);
                shares.frames.insert(frames[k].1, shown);
            }
        }) else {
            shares.unknown.extend(frames.iter().map(|&(_, slot)| slot));
            continue;
        };
        for (&(_, slot), (text, glyphs)) in frames.iter().zip(flowed) {
            if let Some(glyphs) = glyphs {
                shares.glyph_boxes.insert(slot, glyphs);
            }
            shares.known.insert(slot, text);
        }
    }
    shares
}

/// A story's visible frame shares, measuring only the path nodes requested by the comparison.
pub(super) fn measure_thread(
    texts: &[&vectorcraft_doc::TextObject],
    paths: &[Option<&Node>],
    budget: &mut usize,
) -> Option<Vec<(String, Option<Rect>)>> {
    measure_thread_with(texts, paths, budget, |_, _, _| {})
}

fn measure_thread_with(
    texts: &[&vectorcraft_doc::TextObject],
    paths: &[Option<&Node>],
    budget: &mut usize,
    mut visit: impl FnMut(usize, &vectorcraft_doc::TextObject, &vectorcraft_text::thread::Slice),
) -> Option<Vec<(String, Option<Rect>)>> {
    // Flowing a story can lay out its remaining text in each preceding frame. Bound this work before laying
    // out any of it, reserving the final frame layout and the disjoint earlier glyph-measurement slices.
    let bytes = texts.iter().flat_map(|text| &text.runs).try_fold(0usize, |sum, run| sum.checked_add(run.text.len()))?;
    let cost = bytes.max(1).checked_mul(texts.len().saturating_add(1))?;
    *budget = budget.checked_sub(cost)?;
    let runs = vectorcraft_text::thread::story(texts);
    let paras = vectorcraft_text::thread::story_paras(texts, &[]);
    let db = vectorcraft_text::FontDb::global();
    let slices = vectorcraft_text::thread::distribute(db, texts, &runs, &paras);
    let last = slices.len().saturating_sub(1);
    let mut measured = Vec::with_capacity(texts.len());
    for (k, ((frame, path), slice)) in texts.iter().zip(paths).zip(slices).enumerate() {
        visit(k, frame, &slice);
        let mut text: String = slice.runs.iter().map(|r| r.text.as_str()).collect();
        let mut glyphs = None;
        // The last frame also has the story's overflow. On a visible path, the layout that identifies the
        // overflow also provides the glyph bounds, so it is measured just once.
        if k == last || path.is_some() {
            let mut shown = (*frame).clone();
            shown.runs = slice.runs;
            shown.set_paragraph_styles(slice.paras);
            shown.first_para_continues = slice.continues;
            shown.polytonic_ends = slice.polytonic_ends;
            shown.list_count = slice.list_count;
            shown.list_level_counts = slice.list_level_counts;
            let layout = path.map(|_| vectorcraft_text::layout(db, &shown));
            if k == last {
                let fits = layout.as_ref().map_or_else(
                    || vectorcraft_text::thread::shown_bytes(db, &shown),
                    |laid| if laid.overflow { laid.lines.last().map_or(0, |line| line.end) } else { text.len() },
                );
                if text.is_char_boundary(fits) {
                    text.truncate(fits);
                }
            }
            if let Some((node, laid)) = path.zip(layout.as_ref()) {
                glyphs = path_glyph_box(node, &shown, laid);
            }
        }
        measured.push((text, glyphs));
    }
    Some(measured)
}

/// A made text object holding a piece of the page's type, with the text and direction used for joins.
struct Holder {
    slot: usize,
    at: Point,
    direction: (f64, f64),
    words: Vec<String>,
    spelled: String,
}

#[derive(Clone)]
struct PageHolder {
    holder: Arc<Holder>,
    counted: bool,
    path_pieces: Vec<usize>,
    /// Pieces covered by either box in the all-made comparison. None means every piece is eligible, including the
    /// fallback planner's cached holders that use its own object-level placement test.
    covered_pieces: Option<Vec<usize>>,
}

impl PageHolder {
    fn covers(&self, at: &At) -> bool {
        self.covered_pieces.as_ref().is_none_or(|pieces| pieces.binary_search(&at.piece).is_ok())
    }

    fn permissive(&self, at: &At) -> bool {
        !self.counted || self.path_pieces.binary_search(&at.piece).is_ok()
    }
}

enum MatchPass<'a> {
    Unlimited,
    All(&'a std::collections::HashSet<usize>),
}

/// Every tentative direct or joined occurrence in one page object. On rejection all holders' changes
/// are restored in reverse order, including repaint group bounds.
type ObjectUndo<'a> = std::collections::HashMap<usize, Vec<TakeUndo<'a>>>;

fn restore_object(takes: &mut std::collections::HashMap<usize, Takes>, undo: ObjectUndo<'_>) {
    for (slot, changes) in undo {
        if let Some(take) = takes.get_mut(&slot) {
            take.restore(changes);
        }
    }
}

/// Match each object's remaining direct and joined words together, after unknown coverage and the
/// original path box's priority have been established. An unlimited-only attempt that cannot confirm
/// every word leaves the whole object for the complete comparison.
fn reserve_page_objects(
    objects: &mut [(PageRects, Placed, bool)],
    holders: &[Vec<PageHolder>],
    allocation_unresolved: &[bool],
    order: &[usize],
    takes: &mut std::collections::HashMap<usize, Takes>,
    pass: MatchPass<'_>,
    budget: &mut usize,
) -> Option<bool> {
    let empty = std::collections::HashSet::new();
    let (unlimited_only, uncertain) = match pass {
        MatchPass::Unlimited => (true, &empty),
        MatchPass::All(uncertain) => (false, uncertain),
    };
    let mut unchecked = false;
    for &index in order {
        let (_, words, _) = &mut objects[index];
        if words.is_empty() || allocation_unresolved[index] {
            continue;
        }
        let has_counted = holders[index].iter().any(|h| h.counted);
        // The unlimited pass already has every candidate for objects with no counted holder.
        if !unlimited_only && !has_counted {
            continue;
        }
        let by: Vec<_> = holders[index].iter().collect();
        if by.is_empty() || (unlimited_only && !by.iter().any(|page| !page.counted || !page.path_pieces.is_empty())) {
            continue;
        }
        // A whole object with an original-path match has priority even when its
        // other words must be taken from counted glyph regions. Keep that attempt
        // transactional: a rejected object leaves every occurrence available.
        let mut result = match_page_object(words.iter(), &by, takes, uncertain, budget, unlimited_only)?;
        if unlimited_only && has_counted && result == ThreadReservation::Unmatched && has_path_match(words, &by, budget)? {
            result = match_page_object(words.iter(), &by, takes, uncertain, budget, false)?;
        }
        match result {
            ThreadReservation::Matched => words.clear(),
            ThreadReservation::Unchecked if !unlimited_only || !has_counted => {
                unchecked = true;
                words.clear();
            }
            _ => {}
        }
    }
    Some(unchecked)
}

fn has_path_match(words: &Placed, by: &[&PageHolder], budget: &mut usize) -> Option<bool> {
    if !by.iter().any(|page| page.counted && !page.path_pieces.is_empty()) {
        return Some(false);
    }
    for (word, at) in words {
        *budget = budget.checked_sub(by.len())?;
        for page in by.iter().filter(|page| page.counted && page.permissive(at)) {
            *budget = budget.checked_sub(page.holder.spelled.len().saturating_add(word.len()).max(1))?;
            if page.holder.spelled.contains(word.as_str()) {
                return Some(true);
            }
        }
    }
    has_join_candidate(words, by, true, budget)
}

fn match_page_object<'a>(
    words: impl Iterator<Item = &'a (String, At)>,
    by: &[&PageHolder],
    takes: &mut std::collections::HashMap<usize, Takes>,
    uncertain: &std::collections::HashSet<usize>,
    budget: &mut usize,
    unlimited: bool,
) -> Option<ThreadReservation> {
    // The original path box spends its available words before glyph-only words, regardless of
    // the order in which the page paints its pieces. Both sets share one rollback log.
    let (mut priority, mut remaining) = (Vec::new(), Vec::new());
    if by.iter().any(|page| !page.path_pieces.is_empty()) {
        for entry @ (_, at) in words {
            *budget = budget.checked_sub(by.len())?;
            if by.iter().any(|page| page.counted && page.permissive(at)) {
                priority.push(entry);
            } else {
                remaining.push(entry);
            }
        }
    } else {
        remaining.extend(words);
    }
    let mut undo = ObjectUndo::new();
    let accepted = (|| {
        let mut result = ThreadReservation::Matched;
        for (word, at) in priority.into_iter().chain(remaining) {
            *budget = budget.checked_sub(by.len())?;
            let eligible: Vec<_> = by.iter().copied().filter(|page| page.covers(at) && (!unlimited || page.permissive(at))).collect();
            let direct = reserve_direct(word, at, &eligible, takes, uncertain, &mut undo, budget)?;
            if direct == ThreadReservation::Matched {
                continue;
            }
            let joined = joined_by_two(word, at, &eligible, takes, uncertain, &mut undo, budget)?;
            if joined == ThreadReservation::Matched {
                continue;
            }
            if direct == ThreadReservation::Unchecked || joined == ThreadReservation::Unchecked {
                result = ThreadReservation::Unchecked;
            } else {
                return Some(ThreadReservation::Unmatched);
            }
        }
        Some(result)
    })();
    if accepted != Some(ThreadReservation::Matched) {
        restore_object(takes, undo);
    }
    accepted
}

fn reserve_direct<'a>(
    word: &'a str,
    at: &'a At,
    by: &[&PageHolder],
    takes: &mut std::collections::HashMap<usize, Takes>,
    uncertain: &std::collections::HashSet<usize>,
    undo: &mut ObjectUndo<'a>,
    budget: &mut usize,
) -> Option<ThreadReservation> {
    let mut result = ThreadReservation::Unmatched;
    // Legacy path-box matching accepts the word even when its occurrence is exhausted,
    // but spends any available occurrence inside the same undo log as the other pieces.
    for page in by.iter().filter(|page| page.permissive(at)) {
        let holder = &page.holder;
        *budget = budget.checked_sub(holder.spelled.len().saturating_add(word.len()).max(1))?;
        if holder.spelled.contains(word) {
            if page.counted {
                takes.get_mut(&holder.slot)?.take_one_recording(word, at, &holder.spelled, budget, Some(undo.entry(holder.slot).or_default()))?;
            }
            return Some(ThreadReservation::Matched);
        }
    }
    for page in by.iter().filter(|page| !page.permissive(at)) {
        let holder = &page.holder;
        if uncertain.contains(&holder.slot) {
            *budget = budget.checked_sub(holder.spelled.len().saturating_add(word.len()).max(1))?;
            if holder.spelled.contains(word) {
                result = ThreadReservation::Unchecked;
            }
        } else if takes.get_mut(&holder.slot)?.take_one_recording(word, at, &holder.spelled, budget, Some(undo.entry(holder.slot).or_default()))? {
            return Some(ThreadReservation::Matched);
        }
    }
    Some(result)
}

fn join_start<'a>(word: &'a str, holder: &Holder) -> Option<(&'a str, &'a str)> {
    let head = holder.words.last().filter(|head| word.len() > head.len() && word.starts_with(head.as_str()))?;
    Some(word.split_at(head.len()))
}

fn join_follows(first: &Holder, second: &Holder, tail: &str) -> bool {
    let (a, b) = first.direction;
    (second.at.x - first.at.x) * a + (second.at.y - first.at.y) * b > 0.0 && second.words.first().is_some_and(|w| w == tail)
}

/// Whether any word can use two holders' adjoining words. This identifies alternatives before
/// spending direct occurrences, without reserving anything from either holder.
fn has_join_candidate<'a>(words: impl IntoIterator<Item = &'a (String, At)>, by: &[&PageHolder], path: bool, budget: &mut usize) -> Option<bool> {
    if by.len() < 2 {
        return Some(false);
    }
    for (word, at) in words {
        for first in by {
            *budget = budget.checked_sub(word.len().max(1))?;
            if !first.covers(at) {
                continue;
            }
            let Some((_, tail)) = join_start(word, &first.holder) else { continue };
            for second in by {
                *budget = budget.checked_sub(tail.len().max(1))?;
                if second.covers(at)
                    && (!path || (first.counted && first.permissive(at)) || (second.counted && second.permissive(at)))
                    && join_follows(&first.holder, &second.holder, tail)
                {
                    return Some(true);
                }
            }
        }
    }
    Some(false)
}

/// A last word joined to the next holder's first word in the first one's line direction. Ordinary
/// original regions remain unlimited. Counted regions reserve both parts within the whole object's
/// transaction; when capacity cannot be confirmed, the join remains unchecked.
fn joined_by_two<'a>(
    word: &'a str,
    at: &'a At,
    by: &[&PageHolder],
    takes: &mut std::collections::HashMap<usize, Takes>,
    uncertain: &std::collections::HashSet<usize>,
    undo: &mut ObjectUndo<'a>,
    budget: &mut usize,
) -> Option<ThreadReservation> {
    let mut result = ThreadReservation::Unmatched;
    for first in by {
        let h = &first.holder;
        *budget = budget.checked_sub(word.len().max(1))?;
        let Some((head, tail)) = join_start(word, h) else { continue };
        for second in by {
            *budget = budget.checked_sub(tail.len().max(1))?;
            if !join_follows(h, &second.holder, tail) {
                continue;
            }
            if (!first.permissive(at) && uncertain.contains(&h.slot)) || (!second.permissive(at) && uncertain.contains(&second.holder.slot)) {
                result = ThreadReservation::Unchecked;
                continue;
            }
            if reserve_join([(first, head), (second, tail)], at, takes, undo, budget)? {
                return Some(ThreadReservation::Matched);
            }
            result = ThreadReservation::Unchecked;
        }
    }
    Some(result)
}

fn reserve_join<'a>(
    parts: [(&PageHolder, &'a str); 2],
    at: &'a At,
    takes: &mut std::collections::HashMap<usize, Takes>,
    undo: &mut ObjectUndo<'a>,
    budget: &mut usize,
) -> Option<bool> {
    *budget = budget.checked_sub(at.glyph_positions.len().max(1))?;
    let positions = at.joined_parts(parts[0].1.len());
    let mut attempt = ObjectUndo::new();
    let accepted = (|| {
        for ((page, word), at) in parts.into_iter().zip(&positions) {
            if page.counted {
                let holder = &page.holder;
                let taken = takes.get_mut(&holder.slot)?.take_one_recording(
                    word,
                    at,
                    &holder.spelled,
                    budget,
                    Some(attempt.entry(holder.slot).or_default()),
                )?;
                if !taken && !page.permissive(at) {
                    return Some(false);
                }
            }
        }
        Some(true)
    })();
    if accepted == Some(true) {
        for (slot, changes) in attempt {
            undo.entry(slot).or_default().extend(changes);
        }
    } else {
        restore_object(takes, attempt);
    }
    accepted
}

/// Prepare only page objects whose ownership is undecided. Already-owned objects bypass the
/// comparison and must not spend its layout or sorting budget.
struct PreparedWords {
    words: Vec<Placed>,
    order: Vec<usize>,
    eligible: Vec<Vec<usize>>,
}

fn prepare_threaded_words(shown: &[Vec<Arc<Node>>], owner: &[Option<usize>], regions: &[(usize, Rect)], budget: &mut usize) -> Option<PreparedWords> {
    let mut placed = Vec::with_capacity(shown.len());
    let mut eligible = vec![vec![]; shown.len()];
    let unowned = shown.iter().enumerate().filter(|(j, _)| owner.get(*j).copied().flatten().is_none()).count();
    *budget = budget.checked_sub(unowned.checked_mul(regions.len())?)?;
    for (j, object) in shown.iter().enumerate() {
        if owner.get(j).copied().flatten().is_some() {
            placed.push(vec![]);
            continue;
        }
        let bytes = object.iter().try_fold(0usize, |n, node| n.checked_add(plain_text(node).len()))?;
        *budget = budget.checked_sub(bytes)?;
        let mut words = placed_words(object);
        if let Some(r) = extent(object) {
            eligible[j] = regions.iter().filter(|(_, region)| !region.intersect(r).is_zero_area()).map(|(slot, _)| *slot).collect();
            eligible[j].sort_unstable();
        }
        if !eligible[j].is_empty() {
            *budget = budget.checked_sub(bytes)?;
            lay_out_words(object, &mut words);
        }
        placed.push(words);
    }
    let order = canonical_order(placed.iter(), budget)?;
    Some(PreparedWords { words: placed, order, eligible })
}

/// The actual flowed words and the drawing direction of a made text slot. Fallback uses its
/// original frame region, without laying out its glyphs again.
fn fallback_page_holder(
    content: &[Content],
    spelled: &[String],
    known: &std::collections::HashMap<usize, String>,
    slot: usize,
    budget: &mut usize,
) -> Option<PageHolder> {
    let Content::Made(node, Some(region), _) = content.get(slot)? else { return None };
    let NodeKind::Text(t) = &node.kind else { return None };
    let plain;
    let text = if let Some(share) = known.get(&slot) {
        share.as_str()
    } else {
        plain = t.plain_text();
        plain.as_str()
    };
    let spelled = spelled.get(slot)?;
    *budget = budget.checked_sub(text.len().saturating_add(spelled.len()).max(1))?;
    let [a, b, ..] = t.xf.as_coeffs();
    Some(PageHolder {
        holder: Arc::new(Holder {
            slot,
            at: region.center(),
            direction: (a, b),
            words: word_pieces(text).map(spelling).filter(|w| !w.is_empty()).collect(),
            spelled: spelled.clone(),
        }),
        counted: known.contains_key(&slot),
        path_pieces: vec![],
        covered_pieces: None,
    })
}

fn fallback_page_holders(
    slots: impl Iterator<Item = usize>,
    content: &[Content],
    spelled: &[String],
    known: &std::collections::HashMap<usize, String>,
    cache: &mut std::collections::HashMap<usize, PageHolder>,
    budget: &mut usize,
) -> Option<Vec<PageHolder>> {
    slots
        .map(|slot| {
            let holder = match cache.entry(slot) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => entry.insert(fallback_page_holder(content, spelled, known, slot, budget)?),
            };
            Some(holder.clone())
        })
        .collect()
}

/// Check ordinary evidence and covered regions only for competing candidates, component by
/// component. An exhausted component stays unchecked without disabling unrelated prepared words.
fn reserve_fallback_matches(
    p: &PreparedWords,
    shown: &[Vec<Arc<Node>>],
    content: &[Content],
    spelled: &[String],
    shares: &ThreadedShares,
    matches: &mut FallbackMatches,
    budget: &mut usize,
) -> (Vec<ThreadReservation>, std::collections::HashSet<usize>) {
    let mut result = vec![ThreadReservation::Unmanaged; shown.len()];
    let mut uncertain = std::collections::HashSet::new();
    for component in competing_components(&p.eligible, &p.order) {
        let allocated = (|| {
            let mut eligible = vec![vec![]; component.len()];
            let mut remaining = vec![vec![]; component.len()];
            let mut local_holders = vec![vec![]; component.len()];
            for (local, &j) in component.iter().enumerate() {
                let object = &shown[j];
                // Each coverage/near scan is charged only for an object that needs it.
                *budget = budget.checked_sub(content.len())?;
                if !covered(object, content, &[], |_| true) {
                    continue;
                }
                let Some(r) = extent(object) else { continue };
                *budget = budget.checked_sub(content.len())?;
                let near: Vec<_> = content
                    .iter()
                    .enumerate()
                    .filter_map(|(slot, c)| {
                        let Content::Made(_, Some(region), _) = c else { return None };
                        (!region.intersect(r).is_zero_area()).then_some(slot)
                    })
                    .collect();
                if near.iter().any(|slot| shares.unknown.contains(slot)) {
                    continue;
                }
                for word in &p.words[j] {
                    let mut ordinary = false;
                    for &slot in near.iter().filter(|slot| !shares.known.contains_key(slot)) {
                        let text = &spelled[slot];
                        *budget = budget.checked_sub(text.len().saturating_add(word.0.len()).max(1))?;
                        if text.contains(word.0.as_str()) {
                            ordinary = true;
                            break;
                        }
                    }
                    if !ordinary {
                        remaining[local].push(word);
                    }
                }
                if !remaining[local].is_empty() {
                    eligible[local] = p.eligible[j].clone();
                    local_holders[local] =
                        fallback_page_holders(near.iter().copied(), content, spelled, &shares.known, &mut matches.holders, budget)?;
                }
            }
            let order: Vec<_> = (0..component.len()).collect();
            Some(reserve_threaded_matches_with_usage(&remaining, &eligible, &order, spelled, budget, Some(&matches.takes), Some(&local_holders)))
        })();
        if let Some((reservations, usage)) = allocated {
            commit_assigned_occurrences(&mut matches.takes, usage);
            for (j, reservation) in component.into_iter().zip(reservations) {
                if reservation == ThreadReservation::Unchecked {
                    uncertain.extend(p.eligible[j].iter().copied());
                }
                result[j] = reservation;
            }
        } else {
            for j in component {
                uncertain.extend(p.eligible[j].iter().copied());
                result[j] = ThreadReservation::Unchecked;
            }
        }
    }
    (result, uncertain)
}

/// What goes into each of `infos`' slots when the file's text document can't make the type of every
/// slot that shows: type made from the text document (`made`) where it can, else the page's type that
/// the text document puts where the page has it, else the page's type in a copy that a layer's or
/// group's look draws (see [`fill_look_slots`]), else the page's type in painting order. The page's
/// type that lies where made type draws and has its words is that type as the page draws it; the
/// spare type goes by painting order into shown slots without made type, excluding blank stories,
/// or with the nearest text object that has page type, else it is left out with a note. A look's
/// copy is assigned separately by [`fill_look_slots`]. (When blank stories are all that isn't made,
/// [`made_only`] fills the slots instead.) Fails when matching the page's type with the stories' lines
/// takes more than `line_work`.
pub(super) fn plan(
    infos: &[SlotInfo],
    stories: &[Option<Arc<Story>>],
    made: Vec<Option<Made>>,
    (template, to_doc): (Option<(f64, f64)>, Affine),
    pages: [&[Vec<Arc<Node>>]; 2],
    warn: &mut Vec<String>,
    line_work: usize,
) -> Result<Vec<Content>, OutOfWork> {
    let [shown, hidden] = pages;
    let lines: Vec<Option<Vec<(String, Point)>>> = stories
        .iter()
        .map(|s| {
            let (s, t) = (s.as_ref()?, template?);
            Some(s.line_starts(t).into_iter().map(|(text, (x, y))| (text, to_doc * Point::new(x, y))).collect())
        })
        .collect();
    // A story's lines are its first frame's: a frame of a story whose type is made in another
    // text object can't say that the page's type there is its own.
    let made_stories: std::collections::BTreeSet<u32> = infos.iter().zip(&made).filter(|(_, m)| m.is_some()).filter_map(|(i, _)| i.story).collect();
    // The page draws the steps of a blend, not its key objects' type.
    let open: Vec<bool> = infos.iter().zip(&made).map(|(i, m)| m.is_none() && !i.key && i.story.is_none_or(|s| !made_stories.contains(&s))).collect();
    let owner = match_page_objects(&lines, &open, shown, line_work)?;
    // Where the made type that doesn't show lies, and the letters of its lines (it has lines).
    let hidden_at: Vec<(Rect, Vec<String>)> = infos
        .iter()
        .zip(&made)
        .enumerate()
        .filter_map(|(k, (info, m))| {
            let place = m.as_ref().filter(|_| !info.shown && !info.key)?.1?;
            Some((place, lines.get(k)?.as_ref()?.iter().map(|(text, _)| letters(text)).collect()))
        })
        .collect();
    // Type the text document makes, shown or not: the page's pieces of it aren't needed. Its box
    // stays that of type without a layout here: with text objects whose type isn't made stacked on
    // made type that has their words (the copies of an outlined heading), the page's pieces in the
    // box where the made type draws are theirs too, and the made type would take them all.
    let (mut content, boxes, _) = made_content(infos, made, false);
    // Is `object` the type of a text object that doesn't show, as the page draws it: in its frame,
    // with its words? (A copied object's lines are where its original's are, so they don't say.)
    // `None` once `checks` runs out before that is known.
    let hidden_type = |object: &[Arc<Node>], checks: &mut WordChecks| -> Option<bool> {
        let Some(r) = extent(object) else { return Some(false) };
        let texts: Vec<Vec<String>> =
            object.iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(words(&t.plain_text())) } else { None }).collect();
        if texts.is_empty() || texts.iter().any(Vec::is_empty) {
            return Some(false);
        }
        for (place, l) in &hidden_at {
            if place.intersect(r).area() < 0.5 * r.area().max(1e-9) {
                continue;
            }
            let mut all = true;
            'words: for w in texts.iter().flatten() {
                for text in l {
                    checks.spend()?;
                    if text.contains(w.as_str()) {
                        continue 'words;
                    }
                }
                all = false;
                break;
            }
            if all {
                return Some(true);
            }
        }
        Some(false)
    };
    // The letters and digits of each slot's made type that shows, in any script, in lower case.
    let mut flow_budget = MAX_PAIRS;
    let shares = if shown.is_empty() { Default::default() } else { threaded_shares(infos, &content, &mut flow_budget, false) };
    if !shares.unknown.is_empty() {
        note_unchecked(warn);
    }
    let spelled: Vec<String> = content
        .iter()
        .enumerate()
        .map(|(slot, c)| match c {
            Content::Made(node, Some(_), _) => match &node.kind {
                NodeKind::Text(t) => shares.known.get(&slot).map_or_else(|| spelling(&t.plain_text()), |s| spelling(s)),
                _ => String::new(),
            },
            _ => String::new(),
        })
        .collect();
    let mut threaded_matches =
        FallbackMatches { takes: shares.known.keys().map(|&slot| (slot, Takes::default())).collect(), holders: Default::default() };
    let prepared = if shares.known.is_empty() {
        None
    } else {
        let regions: Vec<_> = shares
            .known
            .keys()
            .filter_map(|&slot| match content.get(slot) {
                Some(Content::Made(_, Some(region), _)) => Some((slot, *region)),
                _ => None,
            })
            .collect();
        prepare_threaded_words(shown, &owner, &regions, &mut flow_budget)
    };
    let ordinary_order: Vec<_> = (0..shown.len()).collect();
    let order = prepared.as_ref().map_or(&ordinary_order, |p| &p.order);
    let mut unknown = shares.unknown.clone();
    let reservations = prepared.as_ref().map(|p| {
        let (reservations, uncertain) = reserve_fallback_matches(p, shown, &content, &spelled, &shares, &mut threaded_matches, &mut flow_budget);
        unknown.extend(uncertain);
        reservations
    });
    let mut is_spare = vec![false; shown.len()];
    // The word searches below are held to their own budget: past it, type where made type that shows
    // draws is taken to be that type (made type is there either way), and type where only made type
    // that doesn't show lies is spare type, as any type no text object takes: it goes into a slot
    // or with another text object's type, else it is left out with a note (taken as the hidden
    // type, it would be dropped unnoted).
    let (mut checks, mut unchecked) = (WordChecks::new(), false);
    // Objects assigned to an unread slot retain their original painting order.
    for (j, object) in shown.iter().enumerate() {
        if let Some(k) = owner.get(j).copied().flatten() {
            match content.get_mut(k) {
                Some(Content::Page(p)) => p.extend(object.iter().cloned()),
                Some(c) => *c = Content::Page(object.clone()),
                None => {}
            }
        }
    }
    for &j in order {
        let object = &shown[j];
        match owner.get(j).copied().flatten() {
            Some(_) => {}
            None => {
                // What lies where made type draws, with its words, is that type as the page draws it
                // (in another font, maybe, and in any script).
                let theirs = covered(object, &content, &[], |_| true)
                    && match reservations.as_ref().and_then(|r| r.get(j)).copied().unwrap_or(ThreadReservation::Unmanaged) {
                        ThreadReservation::Matched => true,
                        ThreadReservation::Unmatched => false,
                        ThreadReservation::Unchecked => {
                            unchecked = true;
                            true
                        }
                        ThreadReservation::Unmanaged => has_made_words(
                            object,
                            &content,
                            &[],
                            &spelled,
                            &mut checks,
                            (!shares.known.is_empty() || !shares.unknown.is_empty()).then_some(ThreadMatch {
                                budget: &mut flow_budget,
                                matches: &mut threaded_matches,
                                unknown: &unknown,
                                known: &shares.known,
                                words: prepared.as_ref().and_then(|p| p.words.get(j)),
                            }),
                            None,
                        )
                        .unwrap_or_else(|| {
                            unchecked = true;
                            true
                        }),
                    };
                let hidden = !theirs
                    && hidden_type(object, &mut checks).unwrap_or_else(|| {
                        unchecked = true;
                        false
                    });
                if !theirs && !hidden {
                    is_spare[j] = true;
                }
            }
        }
    }
    let mut spare: Vec<_> = shown.iter().zip(is_spare).filter(|(_, spare)| *spare).map(|(object, _)| object.clone()).collect();
    if unchecked {
        note_unchecked(warn);
    }
    // The page's type that no made type takes is the spare type below.
    // Only the marking is used: the words aren't matched, nor threaded stories flowed for them.
    let _ = see_page_type(&mut content, &boxes, shown, None);
    for (k, c) in content.iter_mut().enumerate() {
        if let (Content::Page(parts), Some(Some(l))) = (c, lines.get(k)) {
            join_pieces(parts, l);
        }
    }
    fill_look_slots(infos, &mut content, &mut spare);
    // What is left of the page goes by painting order into the shown slots the file can't say. A blank
    // story's slot isn't one: the story says it has no type (#13834).
    let loose: Vec<usize> = infos
        .iter()
        .enumerate()
        .filter(|(k, i)| i.shown && matches!(content.get(*k), Some(Content::Empty)) && !blank_slot(stories, *k))
        .map(|(k, _)| k)
        .collect();
    if loose.is_empty() {
        // Type of the page that no text object says it owns goes with the nearest text object that has
        // type of the page (never into made type); with none, it is left out.
        let mut left_out = false;
        for object in &spare {
            let (centre, near) = (extent(object).map(|r| r.center()), |c: &Content| match c {
                Content::Page(parts) => extent(parts).map(|r| r.center()),
                _ => None,
            });
            let nearest = content
                .iter_mut()
                .filter_map(|c| near(c).zip(centre).map(|(p, q)| ((p.x - q.x).hypot(p.y - q.y), c)))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            match nearest {
                Some((_, Content::Page(parts))) => parts.extend(object.iter().cloned()),
                _ => left_out = true,
            }
        }
        if !spare.is_empty() {
            warn.push(
                if left_out {
                    PAGE_TYPE_LEFT_OUT
                } else {
                    "some of the page's type has no text object of its own in the layers, so it is with another's"
                }
                .into(),
            );
        }
    } else {
        for (slot, parts) in loose.iter().zip(assign(&spare, loose.len())) {
            if let Some(c) = content.get_mut(*slot) {
                // A text object the page shows as part of another's has nothing to hold of its own.
                *c = if parts.is_empty() && !spare.is_empty() {
                    Content::Merged
                } else {
                    Content::Page(parts.into_iter().flat_map(|p| p.iter().cloned()).collect())
                };
            }
        }
        if !spare.is_empty() && spare.len() != loose.len() {
            warn.push(IN_PAINTING_ORDER.into());
        }
    }
    fill_hidden(infos, stories, &mut content, hidden);
    Ok(content)
}

/// The slots `open` that don't show and are to take the page's hidden type left over, by painting
/// order: those of blank stories ([`blank_slot`]) only when no other slot is open, as the page has no
/// type for such a story; the blank ones left out come in empty or not at all (see
/// `settle_blank_stories`).
fn readable_first(stories: &[Option<Arc<Story>>], open: Vec<usize>) -> Vec<usize> {
    let blank = |k: &usize| blank_slot(stories, *k);
    if open.iter().all(blank) { open } else { open.into_iter().filter(|k| !blank(k)).collect() }
}

/// The page's type that doesn't show (`hidden`) goes by painting order into the slots that don't
/// show and have nothing yet ([`readable_first`]), but for what is the type of made type that doesn't show: a page object
/// with words and at least half of it where such type draws, while the type has all its words left
/// (each word an object takes is the type's no longer). Past `MAX_PAIRS` comparisons all of it goes.
/// The slots in a blend's key objects take none, as the page doesn't draw their type.
fn fill_hidden(infos: &[SlotInfo], stories: &[Option<Arc<Story>>], content: &mut [Content], hidden: &[Vec<Arc<Node>>]) {
    let open = infos.iter().enumerate().filter(|(k, i)| !i.shown && !i.key && matches!(content.get(*k), Some(Content::Empty)));
    let unread = readable_first(stories, open.map(|(k, _)| k).collect());
    if unread.is_empty() {
        return;
    }
    // Where each made type that doesn't show draws, and the letters it has left.
    let mut made: Vec<(Rect, String)> = content
        .iter()
        .zip(infos)
        .filter(|(_, i)| !i.key)
        .filter_map(|(c, _)| match c {
            Content::Made(node, None, _) => node.visual_bounds().map(|b| (b.inflate(OUTLINE_REACH, OUTLINE_REACH), spelling(&plain_text(node)))),
            _ => None,
        })
        .collect();
    let pairs = made.len().saturating_mul(hidden.len());
    // Is `o` the type of made type that doesn't show? That type's letters for it are taken.
    let mut theirs = |o: &[Arc<Node>]| {
        let words = object_words(o);
        let Some(r) = extent(o).filter(|_| !words.is_empty()) else { return false };
        let found = made.iter_mut().find_map(|(b, s)| {
            if b.intersect(r).area() < 0.5 * r.area().max(1e-9) {
                return None;
            }
            let mut left = s.clone();
            for w in &words {
                let at = left.find(w.as_str())?;
                left.replace_range(at..at + w.len(), "");
            }
            Some((s, left))
        });
        found.map(|(s, left)| *s = left).is_some()
    };
    let hidden: Vec<Vec<Arc<Node>>> = if pairs > MAX_PAIRS { hidden.to_vec() } else { hidden.iter().filter(|o| !theirs(o)).cloned().collect() };
    for (slot, parts) in unread.iter().zip(assign(&hidden, unread.len())) {
        if let Some(c) = content.get_mut(*slot) {
            *c = Content::Page(parts.into_iter().flat_map(|p| p.iter().cloned()).collect());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The notes on made type come in one order, each with its whole count, and a note the file
    /// already has from its legacy text isn't added again. Without anything to say there are none.
    #[test]
    fn the_notes_on_made_type_are_added_once() {
        use crate::import::ate::{KINSOKU_SETS_LEFT_OUT, MOJIKUMI_SETS_LEFT_OUT, TABS_LEFT_OUT};
        let mut warn = vec![TABS_LEFT_OUT.to_string()];
        TypeNotes::default().add_to(&mut warn);
        assert_eq!(warn, [TABS_LEFT_OUT]);
        let notes = TypeNotes {
            taller: 3,
            deeper: 1,
            tabs_left_out: true,
            kinsoku_left_out: true,
            mojikumi_left_out: true,
            paints_left_out: true,
            font_names_cut: true,
        };
        notes.add_to(&mut warn);
        assert_eq!(
            warn,
            [
                TABS_LEFT_OUT,
                "area type in frames too short for a line of the font it shows in got taller frames (3): their type wouldn't show otherwise",
                "area type whose last lines the file sets in frames too short for them here got taller frames (1): those lines wouldn't show otherwise",
                KINSOKU_SETS_LEFT_OUT,
                MOJIKUMI_SETS_LEFT_OUT,
                super::super::ai::TYPE_PAINTS_LEFT_OUT,
                super::super::ai::FONT_NAMES_CUT,
            ]
        );
    }

    /// An own path that starts at the frame's start anchor is not one redrawn from elsewhere, even
    /// when the frame's first segments are too short to be compared: the start is the paths' own
    /// first anchor, not the first one left after those segments. The same path reversed from
    /// another anchor is.
    #[test]
    fn an_own_path_from_the_frames_start_anchor_is_not_redrawn_after_short_first_segments() {
        let polygon = |points: &[(f64, f64)]| {
            let mut bp = kurbo::BezPath::new();
            for (i, (x, y)) in points.iter().enumerate() {
                let p = Point::new(*x, *y);
                if i == 0 { bp.move_to(p) } else { bp.line_to(p) }
            }
            bp.close_path();
            craft_geom::PathData::from_bezpath(&bp)
        };
        let frame = polygon(&[(0.0, 0.0), (0.04, 0.0), (0.08, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        let reversed_from_start = polygon(&[(0.0, 0.0), (0.0, 100.0), (100.0, 100.0), (100.0, 0.0), (0.08, 0.0), (0.04, 0.0)]);
        assert!(!redrawn_from_elsewhere(&frame, &frame.clone()));
        assert!(!redrawn_from_elsewhere(&frame, &reversed_from_start));
        let reversed_from_corner = polygon(&[(100.0, 100.0), (100.0, 0.0), (0.08, 0.0), (0.04, 0.0), (0.0, 0.0), (0.0, 100.0)]);
        assert!(redrawn_from_elsewhere(&frame, &reversed_from_corner));
    }

    /// [`super::plan`] of type within its limit.
    fn plan(
        infos: &[SlotInfo],
        stories: &[Option<Arc<Story>>],
        made: Vec<Option<Made>>,
        template: Option<(f64, f64)>,
        to_doc: Affine,
        pages: [&[Vec<Arc<Node>>]; 2],
        warn: &mut Vec<String>,
    ) -> Vec<Content> {
        super::plan(infos, stories, made, (template, to_doc), pages, warn, super::super::slots::MAX_LINE_WORK).unwrap()
    }

    fn made_only(
        infos: &[SlotInfo],
        stories: &[Option<Arc<Story>>],
        made: Vec<Option<Made>>,
        pages: [&[Vec<Arc<Node>>]; 2],
        warn: &mut Vec<String>,
    ) -> Vec<Content> {
        super::made_only(infos, stories, made, pages, true, warn).0
    }

    thread_local! {
        /// How many times [`threaded_shares`] ran on this test's thread.
        pub(super) static FLOWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    use vectorcraft_doc::{CharStyle, TextObject, TextRun};

    fn text(id: u64, s: &str) -> Node {
        let style = CharStyle { size: 12.0, ..CharStyle::default() };
        Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(100.0, 100.0), s, style))))
    }

    /// The shown slot of `frame` of `story`, with no look, group or path of its own.
    fn slot_info(story: Option<u32>, frame: usize) -> SlotInfo {
        SlotInfo { id: NodeId(0), story, frame, shown: true, art_path: None, look: None, group: None, key: false }
    }

    /// The page's hidden type goes into the hidden slot that lacks its type, never into the slots of a
    /// blend's key objects, wherever they lie in painting order.
    #[test]
    fn hidden_type_of_the_page_goes_to_no_key_object_of_a_blend() {
        let hidden = |key| SlotInfo { shown: false, key, ..slot_info(None, 0) };
        for own in 0..3 {
            let infos = [0, 1, 2].map(|k| hidden(k != own));
            let mut content = [Content::Empty, Content::Empty, Content::Empty];
            fill_hidden(&infos, &[None, None, None], &mut content, &[vec![Arc::new(text(7, "Word"))]]);
            for (k, c) in content.iter().enumerate() {
                let filled = matches!(c, Content::Page(parts) if parts.iter().map(|n| n.id).eq([NodeId(7)]));
                assert_eq!((filled, matches!(c, Content::Empty)), (k == own, k != own), "slot {k}, the hidden layer's is {own}");
            }
        }
    }

    /// The page's shown type goes into a blank story's slot where only a blend's key object, which the
    /// page doesn't draw, has its words; other hidden type with them keeps it out. So does the
    /// comparison by the type's places alone, once the words take too much work.
    #[test]
    fn shown_type_of_the_page_is_never_a_blends_key_object_s() {
        let [blank] = [" \r"].map(Story::of_characters).map(Arc::new).map(Some);
        let page = [vec![Arc::new(text(7, "Word"))]];
        for key in [true, false] {
            let infos = [SlotInfo { shown: false, key, ..slot_info(None, 0) }, slot_info(Some(0), 0)];
            let made = || vec![Some((Box::new(text(1, "Word")), None)), None];
            let content = made_only(&infos, &[None, blank.clone()], made(), [&page, &[]], &mut vec![]);
            let filled = matches!(&content[1], Content::Page(parts) if parts.iter().map(|n| n.id).eq([NodeId(7)]));
            assert_eq!(filled, key, "a key object: {key}");
            let (mut content, mut boxes, _) = made_content(&infos, made(), true);
            let places = compare_page_type_measured(&mut content, &mut boxes, &page, None, &infos, &mut Default::default());
            assert_eq!(places.map(|c| c.left_out), Some(usize::from(key)), "by its place, a key object: {key}");
        }
    }

    /// The page's type is searched for in every made text object that draws where it lies, word by
    /// word: those searches stop when their budget runs out, saying they didn't finish, however many
    /// made text objects lie there. A word is searched for only until a text object has it.
    #[test]
    fn word_searches_of_the_page_s_type_stop_when_their_budget_runs_out() {
        let everywhere = Rect::new(-1e4, -1e4, 1e4, 1e4);
        let slots = 50;
        let content: Vec<Content> = (0..slots).map(|k| Content::Made(Box::new(text(k, "Other type")), Some(everywhere), false)).collect();
        let spelled: Vec<String> =
            content.iter().map(|c| if let Content::Made(n, ..) = c { spelling(&plain_text(n)) } else { String::new() }).collect();
        // A word no made type has is searched for in each of them.
        let missing = vec![Arc::new(text(1000, "Alpha beta"))];
        let one_word_everywhere = slots as usize;
        let mut short = WordChecks(one_word_everywhere - 1);
        assert_eq!(has_made_words(&missing, &content, &[], &spelled, &mut short, None, None), None, "past the budget the answer isn't known");
        assert!(short.spent());
        let mut enough = WordChecks(one_word_everywhere);
        assert_eq!(has_made_words(&missing, &content, &[], &spelled, &mut enough, None, None), Some(false));
        // Words that the first made type has are found there, without searching the others.
        let present = vec![Arc::new(text(1001, "other TYPE"))];
        let mut few = WordChecks(one_word_everywhere);
        assert_eq!(has_made_words(&present, &content, &[], &spelled, &mut few, None, None), Some(true));
        assert!(one_word_everywhere - few.0 < one_word_everywhere / 2, "{} searches", one_word_everywhere - few.0);
    }

    /// Does [`words_with_unmade_marks`] keep the page's piece `page`, drawn where every one of `made`
    /// draws? Each made text object is its text and its story, if it has one.
    fn keeps_marks(made: &[(&str, Option<Arc<Story>>)], page: &str) -> bool {
        let everywhere = Rect::new(-1e4, -1e4, 1e4, 1e4);
        let content: Vec<Content> = made.iter().zip(1..).map(|((s, _), id)| Content::Made(Box::new(text(id, s)), Some(everywhere), false)).collect();
        let stories: Vec<_> = made.iter().map(|(_, story)| story.clone()).collect();
        let (found, unfinished) =
            words_with_unmade_marks(&[vec![Arc::new(text(1000, page))]], &content, &[], &stories, &Default::default(), &BTreeMap::new());
        assert!(!unfinished, "{page:?}");
        !found.is_empty()
    }

    /// A sign the page draws between the path of made type and its glyphs, where neither draws, isn't
    /// that type's, though the box round both holds it. One over the glyphs is.
    #[test]
    fn a_sign_between_a_path_and_its_glyphs_is_not_the_made_type_s() {
        let (path, glyphs) = (Rect::new(0.0, 0.0, 60.0, 100.0), Rect::new(300.0, 0.0, 400.0, 100.0));
        let unmade = |x: f64| {
            let mut content = vec![Content::Made(Box::new(text(1, "TOP -")), Some(path.union(glyphs)), false)];
            // The page's text object has the made word too, over the path.
            let page = [vec![review_page_piece(10, "TOP", 10.0), review_page_piece(11, "-", x)]];
            let compared = see_page_type(&mut content, &[Some([path, glyphs])], &page, Some(&[slot_info(None, 0)]));
            assert_eq!((compared.left_out, compared.unchecked), (0, false), "at {x}");
            let (found, unfinished) = words_with_unmade_marks(&page, &content, &compared.boxes, &[None], &compared.shown_in_frames, &BTreeMap::new());
            assert!(!unfinished, "at {x}");
            found
        };
        assert_eq!(unmade(180.0), [(0, 1)]);
        assert!(unmade(350.0).is_empty());
    }

    /// One made sign isn't two signs of the page's piece, also where each is part of a word that two
    /// made text objects spell together, or one of the words is a made text object's own.
    #[test]
    fn a_made_sign_is_one_of_the_signs_in_the_page_s_words() {
        for (made, page, kept) in [
            (&["-20", "14", "56", "78"][..], "-2014 5678", false),
            (&["-20", "14", "56", "78"], "-2014 -5678", true),
            (&["-20", "14", "-56", "78"], "-2014 -5678", false),
            (&["-20", "14", "56"], "-20 -1456", true),
            (&["-20", "-14", "56"], "-20 -1456", false),
            // "-2014" has the letters and digits of the page's "-20" too, and comes first.
            (&["-2014", "-20", "55", "66"], "-20 -2014 -5566", true),
            (&["-2014", "-20", "-55", "66"], "-20 -2014 -5566", false),
            // The made "+" stands for the sign of the page's "-20".
            (&["+20", "-55", "66"], "-20 -5566", false),
            (&["20", "-55", "66"], "-20 -5566", true),
        ] {
            let made: Vec<_> = made.iter().map(|s| (*s, None)).collect();
            assert_eq!(keeps_marks(&made, page), kept, "{page:?}");
        }
    }

    /// A long piece of type whose words one made text object has is checked to its end: its marks are
    /// counted without looking for each word a second time, which would be past `MAX_PAIRS`.
    #[test]
    fn a_long_piece_with_a_mark_in_every_word_is_checked_to_its_end() {
        // Each word is looked for in as many letters as there are words.
        let words = 1500;
        assert!(words * (words + 1) < MAX_PAIRS && 2 * words * (words + 1) > MAX_PAIRS);
        let long = "A- ".repeat(words);
        // `keeps_marks` fails when the check is left unfinished.
        assert!(!keeps_marks(&[(&long, None)], &long));
    }

    /// A sign of a threaded story that no frame shows, or that only a frame elsewhere shows, isn't one
    /// the page draws in a frame: the page's "-2014" over a frame's "20" and another text object's "14"
    /// goes to the blank text object, and a "2014" doesn't. That also holds when words elsewhere use up
    /// the comparison before it looks at the thread.
    #[test]
    fn a_threaded_story_s_overflow_has_no_sign_for_the_page_s_type() {
        let frame = |id: u64, s: &str, r: Rect| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        // Each frame has room for one line, so the thread's frames show "20" and "TWO".
        let (first, second) = (Rect::new(0.0, 0.0, 250.0, 20.0), Rect::new(0.0, 200.0, 250.0, 220.0));
        let beside = Rect::new(100.0, 0.0, 350.0, 20.0);
        let elsewhere = Rect::new(0.0, 400.0, 250.0, 500.0);
        let infos = [slot_info(Some(0), 0), slot_info(Some(0), 1), slot_info(Some(1), 0), slot_info(Some(2), 0), slot_info(None, 0)];
        let [thread, other, blank] = ["20\rTWO\r-\r", "14\r", " \r"].map(Story::of_characters).map(Arc::new).map(Some);
        let stories = [thread.clone(), thread, other, blank, None];
        let taken = |drawn: &str, long: &str| {
            let piece = |id: u64, s: &str, y: f64| {
                let mut piece = text(id, s);
                let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
                t.xf = Affine::translate((150.0, y));
                vec![Arc::new(piece)]
            };
            let made = vec![frame(1, "20\nTWO\n-", first), frame(2, "", second), frame(3, "14", beside), None, frame(4, long, elsewhere)];
            let mut warn = vec![];
            let content = made_only(&infos, &stories, made, [&[piece(10, drawn, 14.0), piece(11, "X X X X", 450.0)], &[]], &mut warn);
            assert_eq!(warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), long.len() > 1, "{drawn}: {warn:?}");
            matches!(&content[3], Content::Page(parts) if parts.iter().any(|n| plain_text(n) == drawn))
        };
        // Each of the four words elsewhere is looked for in the long type.
        for long in ["X".to_string(), "X".repeat(MAX_PAIRS / 4 + 1)] {
            assert!(!taken("2014", &long));
            assert!(taken("-2014", &long));
        }
    }

    /// The frames of a threaded story hold its signs once between them, however many of them the
    /// page's piece is on.
    #[test]
    fn a_threaded_story_s_sign_counts_once_for_all_its_frames() {
        let [thread, other, beside] = ["-55\r", "-55\r", "77\r"].map(Story::of_characters).map(Arc::new).map(Some);
        assert!(keeps_marks(&[("-55", thread.clone()), ("", thread.clone()), ("77", beside.clone())], "- 55 - 77"));
        // Two stories have a sign each.
        assert!(!keeps_marks(&[("-55", thread), ("-55", other), ("77", beside)], "- 55 - 77"));
    }

    /// A sign beside part of a word that the page draws in parts can be a sign of the made text with
    /// the whole word, also where another made text is that part.
    #[test]
    fn a_page_sign_beside_part_of_a_made_word_is_that_word_s() {
        assert!(!keeps_marks(&[("+5555", None), ("55", None), ("77", None)], "- 55 55 55 77"));
        // The sign is beside another "55" than the two that spell "5555".
        assert!(keeps_marks(&[("+5555", None), ("55", None), ("77", None)], "55 55 77 - 55"));
        // The page has the longer word too: the sign beside the "55" isn't that word's.
        assert!(keeps_marks(&[("5555+", None), ("55$", None)], "5555 55 $ %"));
        // Nor is it that of a longer word that the page's words don't spell.
        assert!(keeps_marks(&[("55", None), ("77", None), ("+1770", None)], "55 77 %"));
    }

    /// A sign in a page word gives up its made sign for one of another made text with that word, when
    /// the sign beside it can only have the first.
    #[test]
    fn a_sign_in_a_page_word_can_take_another_made_sign() {
        assert!(!keeps_marks(&[("-A B", None), ("-A C+", None)], "- C -A B %"));
        // Without the "+" there are three signs for two.
        assert!(keeps_marks(&[("-A B", None), ("-A C", None)], "- C -A B %"));
    }

    /// The page's type is matched by its own box, not by how far the mitered corners of its stroke
    /// could reach: the text object with that type holds it, and one beside it still doesn't.
    #[test]
    fn a_wide_mitered_stroke_doesnt_keep_the_page_s_type_from_its_text_object() {
        use vectorcraft_color::{Color, Paint};
        let left_out = |made_at: Point| {
            let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 60.0, ..CharStyle::default() };
            let mut page = Node::new(NodeId(2), NodeKind::Text(Box::new(TextObject::point(Point::new(100.0, 100.0), "TOP", style.clone()))));
            page.appearance = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0).into();
            let (own, reach) = (page.geometric_bounds().unwrap(), page.visual_bounds().unwrap());
            assert!(own.area() < 0.25 * reach.area(), "the stroke's corners could reach far past the type: {own:?} {reach:?}");
            let made = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(made_at, "TOP", style))));
            let mut warn = vec![];
            let _ = made_only(&[slot_info(Some(0), 0)], &[None], vec![Some((Box::new(made), None))], [&[vec![Arc::new(page)]], &[]], &mut warn);
            warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT)
        };
        assert!(!left_out(Point::new(100.0, 100.0)));
        assert!(left_out(Point::new(300.0, 100.0)));
    }

    /// Made type on a path holds the page's type where its glyphs draw and along its path, not in
    /// the box round both: the same word the page draws beside the glyphs, above a path that runs on
    /// past them and then bends, is noted as type with no text object, and in the copy a look draws there it is the
    /// copy's type. Where the glyphs draw, the word is the copy's too when a copy holds it.
    #[test]
    fn type_on_a_path_doesnt_hold_the_page_s_type_beside_its_glyphs() {
        // GUARDS: the box round the path's and the glyphs' boxes held the word there, and it was
        // left out of the layers without a note.
        let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 30.0, ..CharStyle::default() };
        let mut t = TextObject::point(Point::ZERO, "TOP", style);
        t.xf = Affine::IDENTITY;
        // Level from (5, 100) to (195, 100), then down to (198, 110): "TOP" stands on its start.
        let points = [Point::new(5.0, 100.0), Point::new(195.0, 100.0), Point::new(198.0, 110.0)];
        t.kind = TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        assert!(!laid.glyphs.is_empty(), "the glyphs are laid out");
        let made = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        let (path, glyphs) = (made.visual_bounds().unwrap(), laid.bounds);
        let info = || slot_info(Some(0), 0);
        let left_out = |at: Point| {
            let page = TextObject::point(at, "TOP", CharStyle { size: 8.0, ..CharStyle::default() });
            let page = vec![Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(page))))];
            let mut warn = vec![];
            let _ = made_only(&[info()], &[None], vec![Some((Box::new(made.clone()), None))], [&[page], &[]], &mut warn);
            warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT)
        };
        // Where the glyphs draw the word is the type on the path's.
        assert!(!left_out(Point::new(glyphs.x0 + 5.0, glyphs.center().y)));
        // Beside them, above the path, it lies in the box round both and in neither box.
        let beside = Point::new(glyphs.x1 + 40.0, glyphs.center().y);
        let piece = Node::new(NodeId(3), NodeKind::Text(Box::new(TextObject::point(beside, "TOP", CharStyle { size: 8.0, ..CharStyle::default() }))));
        let piece = piece.visual_bounds().unwrap();
        let near = |b: Rect| b.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(piece).area();
        assert!(path.union(glyphs).contains(piece.center()) && near(path) == 0.0 && near(glyphs) == 0.0, "{piece:?} {path:?} {glyphs:?}");
        assert!(left_out(beside));
        // GUARDS: the box round both counted it as the type on the path's, so the copy a look draws
        // there had no type, and the word was left out with a note.
        let in_copy = |at: Point| {
            let page = TextObject::point(at, "TOP", CharStyle { size: 8.0, ..CharStyle::default() });
            let page = Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(page))));
            let copy = page.visual_bounds().unwrap().inflate(2.0, 2.0);
            let look = SlotInfo { look: Some(copy), group: Some(NodeId(9)), ..slot_info(Some(1), 0) };
            let mut warn = vec![];
            let content =
                made_only(&[info(), look], &[None, None], vec![Some((Box::new(made.clone()), None)), None], [&[vec![page]], &[]], &mut warn);
            assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
            matches!(content.get(1), Some(Content::Page(parts)) if parts.iter().any(|n| n.id == NodeId(2)))
        };
        assert!(in_copy(beside));
        // GUARDS: where the glyphs draw, outside the path's box, the glyphs' box kept the word from a
        // copy that holds it too, and the copy was dropped without a note.
        let on_glyphs = Point::new(glyphs.x0 + 5.0, glyphs.center().y);
        let piece =
            Node::new(NodeId(3), NodeKind::Text(Box::new(TextObject::point(on_glyphs, "TOP", CharStyle { size: 8.0, ..CharStyle::default() }))));
        let piece = piece.visual_bounds().unwrap();
        assert!(path.intersect(piece).is_zero_area() && glyphs.contains(piece.center()), "{piece:?} {path:?} {glyphs:?}");
        assert!(in_copy(on_glyphs));
        // Two pieces "TOP" where the glyphs draw, one in a copy's box: the copy takes that one, and the
        // type on the path the other, so it is seen and nothing is left out.
        let word = |id, at| {
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(at, "TOP", CharStyle { size: 8.0, ..CharStyle::default() })))))
        };
        let (first, second) = (word(2, on_glyphs), word(3, Point::new(on_glyphs.x + 20.0, on_glyphs.y)));
        let (a, b) = (first.visual_bounds().unwrap(), second.visual_bounds().unwrap());
        let copy = a.inflate(2.0, 2.0);
        assert!(copy.intersect(b).is_zero_area() && glyphs.contains(b.center()) && path.intersect(b).is_zero_area(), "{a:?} {b:?} {glyphs:?}");
        let look = SlotInfo { look: Some(copy), group: Some(NodeId(9)), ..slot_info(Some(1), 0) };
        let mut warn = vec![];
        let content = made_only(
            &[info(), look],
            &[None, None],
            vec![Some((Box::new(made.clone()), None)), None],
            [&[vec![first], vec![second]], &[]],
            &mut warn,
        );
        assert!(matches!(content.get(1), Some(Content::Page(parts)) if parts.iter().map(|n| n.id).eq([NodeId(2)])), "{warn:?}");
        assert!(matches!(content.first(), Some(Content::Made(_, _, true))), "{warn:?}");
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
    }

    /// Type on a level straight path, whose box has no area, keeps the page's type where its glyphs
    /// draw from a look's copy that holds it too, as it did before its glyphs had a box: by the
    /// region where its story lies round the path. It is seen on the page.
    #[test]
    fn type_on_a_level_path_keeps_the_page_s_type_from_a_look_copy() {
        // GUARDS: the path's box alone held nothing, so the copy took the word and the type on the
        // path was left unseen, to be weighed against the page, without a note.
        let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 30.0, ..CharStyle::default() };
        let mut t = TextObject::point(Point::ZERO, "TOP", style);
        t.xf = Affine::IDENTITY;
        let points = [Point::new(5.0, 100.0), Point::new(195.0, 100.0)];
        t.kind = TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
        let glyphs = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds;
        let made = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        let path = made.visual_bounds().unwrap();
        assert!(path.is_zero_area() && !glyphs.is_zero_area(), "{path:?} {glyphs:?}");
        // The region the import gives type on the object's own path: its box grown by 1.5 times the size.
        let region = path.inflate(45.0, 45.0);
        let page = TextObject::point(Point::new(glyphs.x0 + 5.0, glyphs.center().y), "TOP", CharStyle { size: 8.0, ..CharStyle::default() });
        let page = Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(page))));
        let copy = page.visual_bounds().unwrap().inflate(2.0, 2.0);
        let info = slot_info(Some(0), 0);
        let look = SlotInfo { look: Some(copy), group: Some(NodeId(9)), ..slot_info(Some(1), 0) };
        let mut warn = vec![];
        let content = made_only(&[info, look], &[None, None], vec![Some((Box::new(made), Some(region))), None], [&[vec![page]], &[]], &mut warn);
        assert!(matches!(content.first(), Some(Content::Made(_, _, true))), "{warn:?}");
        assert!(!matches!(content.get(1), Some(Content::Page(_))), "{warn:?}");
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
    }

    /// Type on a level or upright straight path, whose box has no area, holds the page's type in the
    /// region where its story lies round the path, as it did before its glyphs had a box: the page's
    /// type past its glyphs (where the layout sets them tighter than the page) is its own.
    #[test]
    fn type_on_a_straight_path_holds_the_page_s_type_round_the_path() {
        // GUARDS: the path's box had no area and the glyphs' box ends where the layout's glyphs do, so
        // the page's type past them was noted as left out and the type on the path left unseen.
        let seen_past = |from: Point, to: Point, past: &dyn Fn(Rect) -> Point| {
            let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 30.0, ..CharStyle::default() };
            let mut t = TextObject::point(Point::ZERO, "TOP", style);
            t.xf = Affine::IDENTITY;
            t.kind =
                TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&[from, to], false)), start: 0.0, end: None };
            let glyphs = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds;
            let made = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
            let path = made.visual_bounds().unwrap();
            // The region the import gives type on the object's own path: its box grown by 1.5 times the size.
            let region = path.inflate(45.0, 45.0);
            let page = TextObject::point(past(glyphs), "TOP", CharStyle { size: 30.0, ..CharStyle::default() });
            let page = Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(page))));
            let piece = page.visual_bounds().unwrap();
            let near = |b: Rect| b.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(piece).area();
            let alone = path.is_zero_area()
                && !glyphs.is_zero_area()
                && region.union(piece) == region
                && near(glyphs) == 0.0
                && near(path) < 0.5 * piece.area();
            assert!(alone, "{path:?} {glyphs:?} {piece:?}");
            let info = slot_info(Some(0), 0);
            let mut warn = vec![];
            let content = made_only(&[info], &[None], vec![Some((Box::new(made), Some(region)))], [&[vec![page]], &[]], &mut warn);
            assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
            matches!(content.first(), Some(Content::Made(_, _, true)))
        };
        // Level: the page's word after the glyphs, on the same baseline.
        assert!(seen_past(Point::new(5.0, 100.0), Point::new(195.0, 100.0), &|g| Point::new(g.x1 + 7.0, 100.0)));
        // Upright: the page's word under the glyphs, across the path.
        assert!(seen_past(Point::new(100.0, 5.0), Point::new(100.0, 195.0), &|g| Point::new(75.0, g.y1 + 35.0)));
    }

    /// Type on a path holds one object of the page's type by its glyphs' box for each time it spells
    /// its words: a second "TOP" the page draws apart from the first, only where the glyphs draw, is
    /// noted as left out; the same word drawn twice at one place (its fill, then its stroke) is not.
    #[test]
    fn type_on_a_path_holds_a_word_by_its_glyphs_once_for_each_time_it_spells_it() {
        // GUARDS: each piece the glyphs' box held cleared its words against the same text, so a
        // second object with the same words, which no layer draws, was taken for that type.
        let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 30.0, ..CharStyle::default() };
        let mut t = TextObject::point(Point::ZERO, "TOP", style);
        t.xf = Affine::IDENTITY;
        let points = [Point::new(5.0, 100.0), Point::new(195.0, 100.0), Point::new(198.0, 110.0)];
        t.kind = TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
        let glyphs = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds;
        let made = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        let path = made.visual_bounds().unwrap();
        let word = |id, at| {
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(at, "TOP", CharStyle { size: 8.0, ..CharStyle::default() })))))
        };
        let left_out = |page: Vec<Arc<Node>>| {
            for n in &page {
                let b = n.visual_bounds().unwrap();
                assert!(!glyphs.is_zero_area() && path.intersect(b).is_zero_area() && glyphs.contains(b.center()), "{b:?} {path:?} {glyphs:?}");
            }
            let info = slot_info(Some(0), 0);
            let page: Vec<Vec<Arc<Node>>> = page.into_iter().map(|n| vec![n]).collect();
            let mut warn = vec![];
            let _ = made_only(&[info], &[None], vec![Some((Box::new(made.clone()), None))], [&page, &[]], &mut warn);
            warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT)
        };
        let (first, second) = (Point::new(glyphs.x0 + 5.0, glyphs.center().y), Point::new(glyphs.x0 + 25.0, glyphs.center().y));
        assert!(!left_out(vec![word(2, first)]));
        assert!(left_out(vec![word(2, first), word(3, second)]));
        assert!(!left_out(vec![word(2, first), word(3, first)]));
        // GUARDS: a smaller copy at the same start was taken for the same word drawn twice.
        let small = Arc::new(Node::new(
            NodeId(3),
            NodeKind::Text(Box::new(TextObject::point(first, "TOP", CharStyle { size: 6.0, ..CharStyle::default() }))),
        ));
        assert!(left_out(vec![word(2, first), small]));
        // So is a copy at the same start turned a little.
        let mut turned = TextObject::point(first, "TOP", CharStyle { size: 8.0, ..CharStyle::default() });
        turned.xf = Affine::new([0.998, 0.05, -0.05, 0.998, first.x, first.y]);
        assert!(left_out(vec![word(2, first), Arc::new(Node::new(NodeId(3), NodeKind::Text(Box::new(turned))))]));
    }

    /// The page's word that type on a path's own box holds takes the word from its text first: a
    /// second "TOP" only its glyphs' box holds is noted as left out, as it was before the glyphs had
    /// a box.
    #[test]
    fn a_word_the_path_s_box_holds_leaves_none_for_the_glyphs_box() {
        // GUARDS: the word the path's box held used nothing up, so the one only the glyphs' box held
        // took the same word and nothing was noted.
        let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 30.0, ..CharStyle::default() };
        let mut t = TextObject::point(Point::ZERO, "TOP", style);
        t.xf = Affine::IDENTITY;
        let points = [Point::new(5.0, 100.0), Point::new(195.0, 100.0), Point::new(198.0, 110.0)];
        t.kind = TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
        let glyphs = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds;
        let made = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        let path = made.visual_bounds().unwrap();
        let word = |id, at| {
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(at, "TOP", CharStyle { size: 8.0, ..CharStyle::default() })))))
        };
        let (on_path, on_glyphs) = (word(2, Point::new(150.0, 108.0)), word(3, Point::new(glyphs.x0 + 5.0, glyphs.center().y)));
        let (a, b) = (on_path.visual_bounds().unwrap(), on_glyphs.visual_bounds().unwrap());
        let near = |r: Rect, p: Rect| r.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(p).area();
        assert!(near(path, a) >= 0.5 * a.area() && near(path, b) == 0.0 && glyphs.contains(b.center()), "{a:?} {b:?} {path:?} {glyphs:?}");
        let info = || slot_info(Some(0), 0);
        let left_out = |page: &[Vec<Arc<Node>>]| {
            let mut warn = vec![];
            let _ = made_only(&[info()], &[None], vec![Some((Box::new(made.clone()), None))], [page, &[]], &mut warn);
            warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT)
        };
        assert!(!left_out(&[vec![on_path.clone()]]));
        assert!(left_out(&[vec![on_path.clone()], vec![on_glyphs.clone()]]));
        // The path's box takes its words first, whatever the order of the page's objects.
        assert!(left_out(&[vec![on_glyphs], vec![on_path.clone()]]));
        // What the path's box holds is never refused: two words there clear against one, as before.
        let again = word(4, Point::new(60.0, 108.0));
        let c = again.visual_bounds().unwrap();
        assert!(near(path, c) >= 0.5 * c.area() && c.intersect(a).is_zero_area(), "{a:?} {c:?}");
        assert!(!left_out(&[vec![on_path], vec![again]]));
    }

    /// Type on a path in a story threaded through two frames takes the page's words as many times as
    /// its share spells them in both of its boxes, as threaded frames do: two "TOP"s the path's box
    /// holds, where the frame shows "TOP" once, leave one out. Outside a thread they clear against
    /// the one word, as on `main` ([`a_word_the_path_s_box_holds_leaves_none_for_the_glyphs_box`]).
    #[test]
    fn threaded_type_on_a_path_counts_the_words_its_path_s_box_holds() {
        let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 30.0, ..CharStyle::default() };
        let on_path = |id, s: &str, y: f64| {
            let mut t = TextObject::point(Point::ZERO, s, style.clone());
            t.xf = Affine::IDENTITY;
            let points = [Point::new(5.0, y), Point::new(195.0, y), Point::new(198.0, y + 10.0)];
            t.kind = TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), None))
        };
        let word = |id, at| {
            vec![Arc::new(Node::new(
                NodeId(id),
                NodeKind::Text(Box::new(TextObject::point(at, "TOP", CharStyle { size: 8.0, ..CharStyle::default() }))),
            ))]
        };
        // Both in the first path's box, as in `a_word_the_path_s_box_holds_leaves_none_for_the_glyphs_box`.
        let page = [word(3, Point::new(150.0, 108.0)), word(4, Point::new(60.0, 108.0))];
        let info = |frame| slot_info(Some(0), frame);
        let left_out = |infos: &[SlotInfo], made: Vec<Option<Made>>| {
            let mut warn = vec![];
            let _ = made_only(infos, &vec![None; infos.len()], made, [&page, &[]], &mut warn);
            warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT)
        };
        assert!(!left_out(&[info(0)], vec![on_path(1, "TOP", 100.0)]));
        // The story is whole in the first frame's text object; the second frame, far below, shows none of it.
        assert!(left_out(&[info(0), info(1)], vec![on_path(1, "TOP", 100.0), on_path(2, "", 300.0)]));
    }

    /// Type on a path's glyphs hold a line the page paints for its fill as one piece ("ON TOP") and
    /// for its stroke in two pieces cut elsewhere ("ON", then "TOP" where the fill's "TOP" starts) as
    /// one copy of each word: the copies start to draw at one place.
    #[test]
    fn type_on_a_path_s_glyphs_take_a_line_painted_in_pieces_cut_differently_once() {
        // GUARDS: a word was at one place with another by its piece's start and its place in the
        // piece, so the stroke's "TOP", first in a piece of its own, was a second copy and noted.
        let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 30.0, ..CharStyle::default() };
        let mut t = TextObject::point(Point::ZERO, "ON TOP", style);
        t.xf = Affine::IDENTITY;
        let points = [Point::new(5.0, 100.0), Point::new(195.0, 100.0), Point::new(198.0, 110.0)];
        t.kind = TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
        let glyphs = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds;
        let made = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        let path = made.visual_bounds().unwrap();
        let piece = |id, s: &str, at| {
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(at, s, CharStyle { size: 8.0, ..CharStyle::default() })))))
        };
        let first = Point::new(glyphs.x0 + 5.0, glyphs.center().y);
        let fill = piece(2, "ON TOP", first);
        let NodeKind::Text(f) = &fill.kind else { panic!("type") };
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), f);
        let top = laid.glyphs.iter().find(|g| g.byte == 3).map(|g| f.xf * g.origin).expect("a glyph");
        let stroke = vec![piece(3, "ON", first), piece(4, "TOP", top)];
        for n in std::iter::once(&fill).chain(&stroke) {
            let b = n.visual_bounds().unwrap();
            assert!(path.intersect(b).is_zero_area() && glyphs.contains(b.center()), "{b:?} {path:?} {glyphs:?}");
        }
        let info = slot_info(Some(0), 0);
        let mut warn = vec![];
        let _ = made_only(&[info], &[None], vec![Some((Box::new(made), None))], [&[vec![fill], stroke], &[]], &mut warn);
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
    }

    /// How many of the page's text objects no made type takes, where a story threaded through two
    /// frames shows all of `share` in its first frame (400 by 100 points, at the top left) and the
    /// page draws `objects` there, each as pieces of type `(text, x, y)`.
    fn left_out_of_a_thread(share: &str, objects: &[&[(&str, f64, f64)]]) -> Option<usize> {
        let objects: Vec<Vec<(&str, Affine)>> =
            objects.iter().map(|o| o.iter().map(|(s, x, y)| (*s, Affine::translate((*x, *y)))).collect()).collect();
        left_out_of_a_thread_drawn(share, &objects.iter().map(Vec::as_slice).collect::<Vec<_>>())
    }

    /// [`left_out_of_a_thread`] with each piece of type drawn by its matrix.
    fn left_out_of_a_thread_drawn(share: &str, objects: &[&[(&str, Affine)]]) -> Option<usize> {
        let mut id = 10;
        let shown: Vec<Vec<Arc<Node>>> = objects
            .iter()
            .map(|o| {
                o.iter()
                    .map(|(s, xf)| {
                        id += 1;
                        let mut piece = text(id, s);
                        let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
                        t.xf = *xf;
                        Arc::new(piece)
                    })
                    .collect()
            })
            .collect();
        left_out_of_a_thread_nodes(share, &shown)
    }

    /// [`left_out_of_a_thread`] with the page's text objects as they are.
    fn left_out_of_a_thread_nodes(share: &str, shown: &[Vec<Arc<Node>>]) -> Option<usize> {
        let frame = |id: u64, s: &str, r: Rect| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Content::Made(Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r), false)
        };
        let (first, second) = (Rect::new(0.0, 0.0, 400.0, 100.0), Rect::new(0.0, 200.0, 400.0, 300.0));
        let mut content = vec![frame(1, share, first), frame(2, "", second)];
        let infos: Vec<SlotInfo> = (0..2).map(|frame| slot_info(Some(0), frame)).collect();
        let result = see_page_type(&mut content, &[], shown, Some(&infos));
        (!result.unchecked).then_some(result.left_out)
    }

    fn review_page_piece(id: u64, s: &str, x: f64) -> Arc<Node> {
        let mut piece = text(id, s);
        let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
        t.xf = Affine::translate((x, 50.0));
        Arc::new(piece)
    }

    fn review_page_comparison(frames: &[(u32, usize, &str, [Rect; 2])], page: &[(&str, f64)]) -> PageComparison {
        let shown: Vec<_> = page.iter().enumerate().map(|(i, &(s, x))| vec![review_page_piece(i as u64 + 100, s, x)]).collect();
        review_page_comparison_nodes(frames, &shown)
    }

    fn review_page_comparison_nodes(frames: &[(u32, usize, &str, [Rect; 2])], shown: &[Vec<Arc<Node>>]) -> PageComparison {
        let mut content = Vec::new();
        let mut infos = Vec::new();
        let mut boxes = Vec::new();
        for (i, &(story, frame, s, parts)) in frames.iter().enumerate() {
            let region = parts[0].union(parts[1]);
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(region) };
            content.push(Content::Made(Box::new(Node::new(NodeId(i as u64 + 1), NodeKind::Text(Box::new(t)))), Some(region), false));
            infos.push(slot_info(Some(story), frame));
            boxes.push(Some(parts));
        }
        compare_page_type(&mut content, &mut boxes, shown, Some(&infos)).unwrap()
    }

    /// A fill and its outlined line between two pieces of type are kept together: here the line
    /// reaches out of both pieces, and the fill alone is by the first one.
    #[test]
    fn a_fill_is_kept_with_its_outlined_line_between_pieces_of_type() {
        use crate::import::graphics::{LINE_OUTLINE, STROKED_FILL};
        let piece = |id: u64, r: Rect| {
            let mut piece = text(id, "TOP");
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            (t.xf, t.kind) = (Affine::IDENTITY, TextKind::Area { frame: craft_geom::shapes::rectangle(r) });
            Arc::new(piece)
        };
        let art = |id: u64, name: &str, r: Rect| {
            let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default());
            n.name = Some(name.into());
            Arc::new(n)
        };
        let object = [
            piece(1, Rect::new(0.0, 0.0, 20.0, 10.0)),
            art(2, STROKED_FILL, Rect::new(5.0, 2.0, 15.0, 8.0)),
            art(3, LINE_OUTLINE, Rect::new(-8.0, -11.0, 28.0, 21.0)),
            piece(4, Rect::new(40.0, 0.0, 60.0, 10.0)),
        ];
        let kept = |first: bool, second: bool| {
            let parts = with_type_outlines(&object, &[first, false, false, second]);
            parts.iter().map(|n| n.id.0).collect::<Vec<_>>()
        };
        assert_eq!(kept(false, true), [2, 3, 4]);
        assert_eq!(kept(true, false), [1, 2, 3]);
    }

    #[test]
    fn outlined_page_pieces_do_not_exhaust_text_pair_budget() {
        let region = Rect::new(0.0, 0.0, 400.0, 100.0);
        let outline = Arc::new(Node::path(
            NodeId(4),
            craft_geom::shapes::rectangle(region),
            vectorcraft_doc::Appearance::basic(
                vectorcraft_doc::color::Paint::None,
                vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK),
                1.0,
            ),
        ));
        let piece = review_page_piece(3, "TOP", 20.0);
        let shown = vec![vec![Arc::clone(&outline), Arc::clone(&piece)]; 1001];
        let mut content: Vec<_> = (0..2000).map(|_| Content::Empty).collect();
        content[0] = Content::Made(Box::new(text(1, "TOP")), Some(region), false);
        let infos: Vec<_> = (0..2000).map(|_| slot_info(None, 0)).collect();
        let compared = see_page_type(&mut content, &[], &shown, Some(&infos));
        assert_eq!((compared.left_out, compared.unchecked), (0, false));
        assert!(matches!(content[0], Content::Made(_, _, true)));
    }

    #[test]
    fn geometry_retry_keeps_an_uncovered_piece_of_a_held_page_object() {
        let held = Rect::new(0.0, 0.0, 100.0, 100.0);
        let shown = [vec![review_page_piece(10, "TOP", 20.0), review_page_piece(11, "EXTRA", 200.0)]];
        let info = slot_info(None, 0);
        let mut ordinary = vec![Content::Made(Box::new(text(1, "TOP")), Some(held), false)];
        let compared = see_page_type(&mut ordinary, &[], &shown, Some(std::slice::from_ref(&info)));
        assert_eq!((compared.left_out, compared.unchecked), (1, false));
        let mut large = vec![Content::Made(Box::new(text(1, &"X".repeat(MAX_PAIRS + 1))), Some(held), false)];
        let retried = see_page_type(&mut large, &[], &shown, Some(std::slice::from_ref(&info)));
        assert_eq!((retried.left_out, retried.unchecked), (1, true));
        assert!(matches!(large[0], Content::Made(_, _, true)));
    }

    #[test]
    fn an_unavailable_piece_cannot_hide_another_pieces_confirmed_word_omission() {
        let unknown = Rect::new(0.0, 0.0, 100.0, 100.0);
        let ordinary = Rect::new(150.0, 0.0, 300.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let large = "X".repeat(MAX_PAIRS / 3 + 1);
        let mut frames = [(0, 0, large.as_str(), [unknown; 2]), (0, 1, "", [far; 2]), (1, 0, "OTHER", [ordinary; 2])];
        let shown = [vec![review_page_piece(10, "TOP", 20.0), review_page_piece(11, "EXTRA", 200.0)]];
        let compared = review_page_comparison_nodes(&frames, &shown);
        assert_eq!((compared.left_out, compared.unchecked), (1, true));
        frames[2].2 = "EXTRA";
        let found = review_page_comparison_nodes(&frames, &shown);
        assert_eq!((found.left_out, found.unchecked), (0, true));
    }

    #[test]
    fn complete_mixed_path_object_spends_occurrence_before_glyph_only_copy() {
        let path = Rect::new(250.0, 0.0, 400.0, 100.0);
        let glyphs = Rect::new(0.0, 0.0, 230.0, 100.0);
        let frames = [(0, 0, "TOP END", [path, glyphs])];
        let standalone = vec![review_page_piece(10, "TOP", 20.0)];
        let mixed = vec![review_page_piece(11, "TOP", 280.0), review_page_piece(12, "END", 120.0)];
        for shown in [[standalone.clone(), mixed.clone()], [mixed.clone(), standalone.clone()]] {
            let compared = review_page_comparison_nodes(&frames, &shown);
            assert_eq!((compared.left_out, compared.unchecked), (1, false));
        }
        let rejected = vec![review_page_piece(11, "TOP", 280.0), review_page_piece(12, "EXTRA", 120.0)];
        let compared = review_page_comparison_nodes(&frames, &[standalone, rejected]);
        assert_eq!((compared.left_out, compared.unchecked), (1, false));
    }

    #[test]
    fn joined_object_keeps_its_exclusive_direct_demand() {
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let alternative = Rect::new(0.0, 0.0, 120.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let frames =
            [(0, 0, "END IN", [first; 2]), (0, 1, "", [far; 2]), (1, 0, "END", [alternative; 2]), (1, 1, "", [far; 2]), (2, 0, "A", [second; 2])];
        let page = [("END", 30.0), ("END INA", 150.0)];
        let compared = review_page_comparison(&frames, &page);
        assert_eq!((compared.left_out, compared.unchecked), (0, false));
        let shortage = review_page_comparison(&[frames[0], frames[1], frames[4]], &page);
        assert_eq!((shortage.left_out, shortage.unchecked), (1, false));
    }

    #[test]
    fn unknown_holder_does_not_spend_the_ordinary_glyph_only_occurrence() {
        let path = Rect::new(0.0, 200.0, 400.0, 220.0);
        let glyphs = Rect::new(0.0, 0.0, 400.0, 100.0);
        let unknown = Rect::new(0.0, 0.0, 70.0, 100.0);
        let far = Rect::new(0.0, 300.0, 400.0, 320.0);
        let large = "X".repeat(MAX_PAIRS / 3 + 1);
        let frames = [(0, 0, "TOP", [path, glyphs]), (1, 0, large.as_str(), [unknown; 2]), (1, 1, "", [far; 2])];
        let page = [("TOP", 20.0), ("TOP", 200.0)];
        let result = review_page_comparison(&frames, &page);
        assert_eq!((result.left_out, result.unchecked), (0, true));
        let result = review_page_comparison(&frames[..1], &page);
        assert_eq!((result.left_out, result.unchecked), (1, false));
    }

    #[test]
    fn direct_and_joined_words_commit_the_same_page_object() {
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let frames = [(0, 0, "END IN", [first; 2]), (0, 1, "", [far; 2]), (1, 0, "A", [second; 2])];
        let result = review_page_comparison(&frames, &[("END INA", 150.0)]);
        assert_eq!((result.left_out, result.unchecked), (0, false));
    }

    #[test]
    fn original_path_box_debit_is_rolled_back_when_another_word_is_absent() {
        let path = Rect::new(0.0, 0.0, 100.0, 100.0);
        let glyphs = Rect::new(120.0, 0.0, 400.0, 100.0);
        let frames = [(0, 0, "TOP", [path, glyphs])];
        let result = review_page_comparison(&frames, &[("TOP EXTRA", 20.0), ("TOP", 200.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false));
        let result = review_page_comparison(&frames, &[("TOP", 20.0), ("TOP", 200.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false));
    }

    #[test]
    fn original_path_box_priority_is_applied_to_each_page_piece() {
        let path = Rect::new(0.0, 0.0, 100.0, 100.0);
        let glyphs = Rect::new(120.0, 0.0, 400.0, 100.0);
        let region = path.union(glyphs);
        let info = slot_info(Some(0), 0);
        let page_piece = |id, x| {
            let mut n = text(id, "TOP");
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t.xf = Affine::translate((x, 50.0));
            Arc::new(n)
        };
        let result = |s, x, reverse| {
            let mut content = vec![Content::Made(Box::new(text(1, s)), Some(region), false)];
            let mut shown = [vec![page_piece(2, 20.0), page_piece(3, x)]];
            if reverse {
                shown[0].reverse();
            }
            see_page_type(&mut content, &[Some([path, glyphs])], &shown, Some(std::slice::from_ref(&info)))
        };
        for reverse in [false, true] {
            let mixed = result("TOP", 200.0, reverse);
            assert_eq!((mixed.left_out, mixed.unchecked), (1, false));
            let enough = result("TOP TOP", 200.0, reverse);
            assert_eq!((enough.left_out, enough.unchecked), (0, false));
            let legacy = result("TOP", 60.0, reverse);
            assert_eq!((legacy.left_out, legacy.unchecked), (0, false));
            let gap = result("TOP TOP", 450.0, reverse);
            assert_eq!((gap.left_out, gap.unchecked), (1, false), "a holder cannot take words from an uncovered piece");
        }
    }

    #[test]
    fn a_join_on_one_page_piece_cannot_use_the_holder_of_another_piece() {
        let first = Rect::new(0.0, 0.0, 100.0, 100.0);
        let second = Rect::new(200.0, 0.0, 400.0, 100.0);
        let info = |story| slot_info(Some(story), 0);
        let infos = [info(0), info(1)];
        let piece = |id, value, x| {
            let mut node = text(id, value);
            let NodeKind::Text(t) = &mut node.kind else { panic!("text") };
            t.xf = Affine::translate((x, 50.0));
            Arc::new(node)
        };
        let page = [vec![piece(3, "OK", 20.0), piece(4, "INA", 250.0)]];
        let compare = |glyphs: Rect| {
            let mut content = vec![
                Content::Made(Box::new(text(1, "OK IN")), Some(first.union(glyphs)), false),
                Content::Made(Box::new(text(2, "A")), Some(second), false),
            ];
            see_page_type(&mut content, &[Some([first, glyphs]), Some([second; 2])], &page, Some(&infos))
        };
        let separate = compare(first);
        assert_eq!((separate.left_out, separate.unchecked), (1, false));
        let shared = compare(Rect::new(150.0, 0.0, 330.0, 100.0));
        assert_eq!((shared.left_out, shared.unchecked), (0, false));
    }

    #[test]
    fn path_join_spends_its_occurrence_before_glyph_only_words() {
        let path = Rect::new(0.0, 0.0, 200.0, 100.0);
        let glyphs = Rect::new(0.0, 0.0, 400.0, 100.0);
        let ordinary = Rect::new(130.0, 0.0, 300.0, 100.0);
        let frames = [(0, 0, "IN", [path, glyphs]), (1, 0, "A", [ordinary; 2])];
        let joined = review_page_comparison(&frames, &[("INA", 150.0)]);
        assert_eq!((joined.left_out, joined.unchecked), (0, false));
        let result = review_page_comparison(&frames, &[("INA", 150.0), ("IN", 350.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false));
        let result = review_page_comparison(&frames, &[("INA EXTRA", 150.0), ("IN", 350.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false));
    }

    #[test]
    fn joined_path_order_uses_the_glyph_region() {
        let path = Rect::new(300.0, 200.0, 400.0, 220.0);
        let glyphs = Rect::new(0.0, 0.0, 250.0, 100.0);
        let ordinary = Rect::new(100.0, 0.0, 350.0, 100.0);
        let frames = [(0, 0, "IN", [path, glyphs]), (1, 0, "A", [ordinary; 2])];
        let result = review_page_comparison(&frames, &[("INA", 150.0)]);
        assert_eq!((result.left_out, result.unchecked), (0, false));
    }

    #[test]
    fn join_budget_charges_only_the_holders_it_examines() {
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let mut frames = vec![(0, 0, "IN", [first; 2]), (1, 0, "A", [second; 2])];
        frames.extend((2..2000).map(|id| (id, 0, "OTHER", [first; 2])));
        let result = review_page_comparison(&frames, &[("INA", 150.0), ("ABSENT", 1000.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false));
    }

    #[test]
    fn joined_part_reuses_its_own_glyphs_at_the_same_position() {
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let frames = [(0, 0, "IN", [first; 2]), (0, 1, "", [far; 2]), (1, 0, "A", [second; 2])];
        let result = review_page_comparison(&frames, &[("IN", 150.0), ("INA", 150.0)]);
        assert_eq!((result.left_out, result.unchecked), (0, false));
        let distinct = review_page_comparison(&frames, &[("IN", 150.0), ("INA", 185.0)]);
        assert!(distinct.left_out > 0 || distinct.unchecked);

        // The counted holder can instead be the tail. Derive its page start from the actual
        // joined glyph layout, not the start of the first character of the word.
        let glyph_start = |s, byte| {
            let mut piece = text(1, s);
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::IDENTITY;
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            layout.glyphs.iter().find(|g| g.byte == byte).map(|g| t.xf * g.xf * Point::ZERO).unwrap()
        };
        let tail_x = 150.0 + glyph_start("INA", 2).x - glyph_start("A", 0).x;
        let frames = [(0, 0, "A", [second; 2]), (0, 1, "", [far; 2]), (1, 0, "IN", [first; 2])];
        let repaint = review_page_comparison(&frames, &[("A", tail_x), ("INA", 150.0)]);
        assert_eq!((repaint.left_out, repaint.unchecked), (0, false));
        let distinct = review_page_comparison(&frames, &[("A", tail_x + 35.0), ("INA", 150.0)]);
        assert!(distinct.left_out > 0 || distinct.unchecked);
    }

    fn flowed_path_fixture() -> (Vec<SlotInfo>, Vec<Option<Made>>, Vec<Arc<Node>>) {
        let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 30.0, ..CharStyle::default() };
        let first_rect = Rect::new(0.0, 0.0, 200.0, 40.0);
        let mut first = TextObject::point(Point::ZERO, "ONE\nTOP", style.clone());
        first.xf = Affine::IDENTITY;
        first.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(first_rect) };
        let path_frame = |s| {
            let mut t = TextObject::point(Point::ZERO, s, style.clone());
            t.xf = Affine::IDENTITY;
            let points = [Point::new(5.0, 200.0), Point::new(195.0, 200.0), Point::new(198.0, 210.0)];
            t.kind = TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
            Node::new(NodeId(2), NodeKind::Text(Box::new(t)))
        };
        let path = path_frame("");
        let [path_box, glyph_box] = matched_box(&path_frame("TOP")).unwrap();
        let mut word = text(3, "TOP");
        let NodeKind::Text(t) = &mut word.kind else { panic!("type") };
        t.xf = Affine::IDENTITY;
        let before = word.visual_bounds().unwrap();
        let NodeKind::Text(t) = &mut word.kind else { panic!("type") };
        t.xf = Affine::translate(glyph_box.center() - before.center());
        let page_box = word.visual_bounds().unwrap();
        assert!(
            path_box.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(page_box).area() < 0.5 * page_box.area(),
            "the page word lies outside original path geometry"
        );
        assert!(glyph_box.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(page_box).area() >= 0.5 * page_box.area());
        let infos: Vec<_> = (0..2).map(|frame| slot_info(Some(0), frame)).collect();
        let made = vec![Some((Box::new(Node::new(NodeId(1), NodeKind::Text(Box::new(first)))), Some(first_rect))), Some((Box::new(path), None))];
        (infos, made, vec![Arc::new(word)])
    }

    #[test]
    fn flowed_path_uses_the_already_budgeted_final_layout() {
        let (infos, made, _) = flowed_path_fixture();
        let (measured, _, _) = made_content(&infos, made, true);
        let mut budget = "ONE\nTOP".len() * 3;
        let shares = threaded_shares(&infos, &measured, &mut budget, true);
        assert_eq!(shares.known.get(&1).map(String::as_str), Some("TOP"), "the already budgeted final layout gives its visible word");
        assert!(shares.glyph_boxes.contains_key(&1), "the same final layout gives its glyph bounds");
        assert!(!shares.unknown.contains(&1));
    }

    #[test]
    fn geometry_retry_returns_the_flowed_glyph_region_it_used() {
        let (mut infos, made, page) = flowed_path_fixture();
        let (mut measured, boxes, _) = made_content(&infos, made, true);
        let mut budget = MAX_PAIRS;
        let glyph_box = threaded_shares(&infos, &measured, &mut budget, true).glyph_boxes[&1];
        infos.push(slot_info(None, 0));
        measured.push(Content::Made(Box::new(text(4, &"X".repeat(MAX_PAIRS + 1))), Some(glyph_box), false));
        let retried = see_page_type(&mut measured, &boxes, &[page], Some(&infos));
        assert!(retried.unchecked, "the long unrelated word exhausts the comparison budget");
        assert_eq!(retried.left_out, 0);
        assert_eq!(
            retried.flowed_paths,
            [(1, FlowedRegion { text: "TOP".into(), glyphs: glyph_box })],
            "the geometry retry returns the flowed region it used"
        );
    }

    #[test]
    fn later_threaded_path_frame_matches_the_glyphs_it_flows() {
        let (infos, made, page) = flowed_path_fixture();
        let mut warn = vec![];
        let shown = [page];
        let content = made_only(&infos, &[None], made, [&shown, &[]], &mut warn);
        assert!(matches!(content[1], Content::Made(_, _, true)), "the flowed frame must be seen");
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
    }

    /// The editing-data-only import has no page word to compare, even when it contains threaded paths.
    #[test]
    fn no_page_text_needs_no_thread_measurement() {
        let region = Rect::new(0.0, 0.0, 200.0, 100.0);
        let mut content =
            vec![Content::Made(Box::new(text(1, "ONE TOP")), Some(region), false), Content::Made(Box::new(text(2, "")), Some(region), false)];
        let infos: Vec<_> = (0..2).map(|frame| slot_info(Some(0), frame)).collect();
        FLOWS.with(|n| n.set(0));
        let compared = see_page_type(&mut content, &[], &[], Some(&infos));
        assert_eq!((compared.left_out, compared.unchecked), (0, false));
        assert_eq!(FLOWS.with(std::cell::Cell::get), 0, "without page text no story is measured");
    }

    #[test]
    fn rejected_glyph_only_object_cannot_spend_an_occurrence() {
        let path = Rect::new(0.0, 200.0, 400.0, 220.0);
        let glyphs = Rect::new(0.0, 0.0, 400.0, 100.0);
        let result = review_page_comparison(&[(0, 0, "TOP", [path, glyphs])], &[("TOP EXTRA", 20.0), ("TOP", 200.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false));
    }

    #[test]
    fn rejected_join_cannot_spend_both_threaded_occurrences() {
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let frames = [(0, 0, "IN", [first; 2]), (0, 1, "", [far; 2]), (1, 0, "A", [second; 2]), (1, 1, "", [far; 2])];
        let result = review_page_comparison(&frames, &[("INA EXTRA", 110.0), ("INA", 200.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false));
    }

    #[test]
    fn confirmed_competing_assignment_leaves_other_words_available_for_join() {
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let frames = [(0, 0, "IN", [first; 2]), (0, 1, "", [far; 2]), (1, 0, "A TWO", [second; 2]), (1, 1, "", [far; 2])];
        let result = review_page_comparison(&frames, &[("TWO", 150.0), ("INA", 200.0)]);
        assert_eq!((result.left_out, result.unchecked), (0, false));
    }

    #[test]
    fn allocated_word_repaint_remains_available_in_a_mixed_joined_object() {
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let ordinary = Rect::new(100.0, 0.0, 400.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let frames =
            [(0, 0, "TWO IN", [first; 2]), (0, 1, "", [far; 2]), (1, 0, "NO", [second; 2]), (1, 1, "", [far; 2]), (2, 0, "A", [ordinary; 2])];
        let result = review_page_comparison(&frames, &[("TWO", 150.0), ("TWO INA", 150.0)]);
        assert_eq!((result.left_out, result.unchecked), (0, false));
        let result = review_page_comparison(&frames, &[("TWO", 150.0), ("TWO INA", 180.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false), "a distinct TWO spends another occurrence");
    }

    #[test]
    fn a_shared_join_does_not_take_an_exclusive_direct_occurrence() {
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let frames = [(0, 0, "IN", [first; 2]), (0, 1, "", [far; 2]), (1, 0, "A INA", [second; 2]), (1, 1, "", [far; 2])];
        let result = review_page_comparison(&frames, &[("INA", 150.0), ("INA", 300.0)]);
        assert_eq!((result.left_out, result.unchecked), (0, false));
        let result = review_page_comparison(&frames, &[("INA", 150.0), ("INA", 300.0), ("INA", 325.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false), "the genuinely distinct exclusive copy has no join");
    }

    #[test]
    fn rejected_mixed_direct_and_joined_object_restores_both_occurrences() {
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let frames = [(0, 0, "END IN", [first; 2]), (0, 1, "", [far; 2]), (1, 0, "A", [second; 2])];
        let result = review_page_comparison(&frames, &[("END INA EXTRA", 105.0), ("END INA", 185.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false));
    }

    #[test]
    fn unknown_holder_leaves_direct_and_join_capacity_for_the_exclusive_copy() {
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let unknown = Rect::new(100.0, 0.0, 180.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let large = "X".repeat(MAX_PAIRS / 3 + 1);
        let frames = [
            (0, 0, "END IN", [first; 2]),
            (0, 1, "", [far; 2]),
            (1, 0, "A", [second; 2]),
            (2, 0, large.as_str(), [unknown; 2]),
            (2, 1, "", [far; 2]),
        ];
        let result = review_page_comparison(&frames, &[("END INA", 110.0), ("END INA", 185.0)]);
        assert_eq!((result.left_out, result.unchecked), (0, true));
    }

    #[test]
    fn competing_glyph_only_holders_reserve_the_exclusive_copy() {
        let path = Rect::new(0.0, 200.0, 400.0, 220.0);
        let first = Rect::new(0.0, 0.0, 400.0, 100.0);
        let second = Rect::new(0.0, 0.0, 70.0, 100.0);
        let frames = [(0, 0, "TOP", [path, first]), (1, 0, "TOP", [path, second])];
        let result = review_page_comparison(&frames, &[("TOP", 20.0), ("TOP", 200.0)]);
        assert_eq!((result.left_out, result.unchecked), (0, false));
    }

    #[test]
    fn competing_glyph_only_holders_keep_the_original_path_box_reservation() {
        let path = Rect::new(0.0, 0.0, 70.0, 100.0);
        let first = Rect::new(100.0, 0.0, 400.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 220.0);
        let second = Rect::new(100.0, 0.0, 250.0, 100.0);
        let frames = [(0, 0, "TOP", [path, first]), (1, 0, "TOP", [far, second])];
        let result = review_page_comparison(&frames, &[("TOP", 20.0), ("TOP", 150.0)]);
        assert_eq!((result.left_out, result.unchecked), (0, false));
        let result = review_page_comparison(&frames, &[("TOP", 20.0), ("TOP", 150.0), ("TOP", 350.0)]);
        assert_eq!((result.left_out, result.unchecked), (1, false));
    }

    #[test]
    fn competing_glyph_only_holders_reuse_the_committed_path_box_repaint() {
        let mut word = text(1, "TOP");
        let NodeKind::Text(t) = &mut word.kind else { panic!("text") };
        t.xf = Affine::translate((20.0, 50.0));
        let mid = word.visual_bounds().unwrap().center().x;
        // The repaint crosses the 50% path-box coverage threshold but stays in a compatible glyph cell.
        let path = Rect::new(0.0, 0.0, mid + 0.05 - OUTLINE_REACH, 100.0);
        let glyphs = Rect::new(0.0, 0.0, 250.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 220.0);
        let frames = [(0, 0, "TOP TOP", [path, glyphs]), (1, 0, "NO", [far, glyphs])];
        let result = review_page_comparison(&frames, &[("TOP", 20.0), ("TOP", 20.1), ("TOP", 150.0)]);
        assert_eq!((result.left_out, result.unchecked), (0, false));
        let distinct = review_page_comparison(&frames, &[("TOP", 20.0), ("TOP", 20.1), ("TOP", 150.0), ("TOP", 200.0)]);
        assert_eq!((distinct.left_out, distinct.unchecked), (1, false));
    }

    #[test]
    fn rejected_counted_object_cannot_spend_a_threaded_occurrence() {
        assert_eq!(left_out_of_a_thread("TWO", &[&[("TWO EXTRA", 20.0, 50.0)], &[("TWO", 100.0, 50.0)]]), Some(1));
    }

    #[test]
    fn unknown_two_box_holder_is_considered_before_known_occurrences() {
        let frame = |id, s: &str, r: Rect| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Content::Made(Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r), false)
        };
        let known = Rect::new(0.0, 0.0, 400.0, 100.0);
        let path = Rect::new(0.0, 0.0, 70.0, 100.0);
        let glyphs = Rect::new(0.0, 120.0, 70.0, 150.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let unavailable = "X".repeat(MAX_PAIRS / 3 + 1);
        let mut content = vec![frame(1, "TWO", known), frame(2, "", far), frame(3, &unavailable, path.union(glyphs)), frame(4, "", far)];
        let mut boxes = vec![None, None, Some([path, glyphs]), None];
        let infos: Vec<_> = (0..4).map(|i| slot_info(Some((i / 2) as u32), i % 2)).collect();
        let page = |id, x| {
            let mut piece = text(id, "TWO");
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, 50.0));
            vec![Arc::new(piece)]
        };
        let shown = [page(10, 20.0), page(11, 200.0)];
        let result = compare_page_type(&mut content, &mut boxes, &shown, Some(&infos)).unwrap();
        assert!(result.unchecked);
        assert_eq!(result.left_out, 0);
    }

    #[test]
    fn joined_threaded_words_cannot_confirm_two_distinct_copies() {
        let frame = |id, s: &str, r: Rect| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Content::Made(Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r), false)
        };
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let make = || vec![frame(1, "IN", first), frame(2, "", far), frame(3, "A", second), frame(4, "", far)];
        let infos: Vec<_> = (0..4).map(|i| slot_info(Some((i / 2) as u32), i % 2)).collect();
        let page = |id, x| {
            let mut piece = text(id, "INA");
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, 50.0));
            vec![Arc::new(piece)]
        };
        let first = page(10, 150.0);
        let single = compare_page_type(&mut make(), &mut vec![], std::slice::from_ref(&first), Some(&infos)).unwrap();
        assert_eq!((single.left_out, single.unchecked), (0, false));
        let repaint = compare_page_type(&mut make(), &mut vec![], &[first.clone(), page(12, 150.0)], Some(&infos)).unwrap();
        assert_eq!((repaint.left_out, repaint.unchecked), (0, false));
        let repeated = compare_page_type(&mut make(), &mut vec![], &[first, page(11, 200.0)], Some(&infos)).unwrap();
        assert!(repeated.left_out == 1 || repeated.unchecked, "distinct copies cannot both be confirmed");
    }

    #[test]
    fn fallback_plan_keeps_path_only_bounds_without_glyph_layout() {
        let mut t = TextObject::point(Point::ZERO, "TOP", CharStyle { size: 30.0, ..CharStyle::default() });
        t.xf = Affine::IDENTITY;
        let points = [Point::new(5.0, 100.0), Point::new(195.0, 100.0), Point::new(198.0, 110.0)];
        t.kind = TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
        let node = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        let path = node.visual_bounds().unwrap();
        let info = slot_info(Some(0), 0);
        let (content, boxes, _) = made_content(&[info], vec![Some((Box::new(node), None))], false);
        assert_eq!(boxes, [Some([path, path])]);
        assert!(matches!(&content[0], Content::Made(_, Some(region), _) if *region == path));
    }

    /// A word in a later run of a piece of type starts where that run's glyphs put it: "ONE " then
    /// "TWO" spaced wide, as one piece, and the stroke's "TWO", spaced as wide, on its own where the
    /// wide "TWO" starts, are one copy; where "TWO" would start without the spacing, another.
    #[test]
    fn a_word_in_a_later_run_starts_where_that_run_puts_it() {
        let style = CharStyle { size: 12.0, ..CharStyle::default() };
        let piece = |id: u64, runs: Vec<TextRun>, x: f64| {
            let mut t = TextObject::point(Point::ZERO, "", style.clone());
            t.runs = runs;
            t.xf = Affine::translate((20.0 + x, 50.0));
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
        };
        let wide = CharStyle { tracking: 400.0, ..style.clone() };
        let whole = piece(11, vec![TextRun::new("ONE ", wide.clone()), TextRun::new("TWO", wide.clone())], 0.0);
        let NodeKind::Text(t) = &whole.kind else { panic!("type") };
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let at = |b: usize| layout.glyphs.iter().find(|g| g.byte == b).map(|g| (g.xf * Point::ZERO).x).expect("a glyph");
        let (two, plain) = (at(4) - at(0), drawn_at("ONE TWO", 4));
        assert!(two - plain > 2.0, "{two} {plain}");
        let alone = |id, x| piece(id, vec![TextRun::new("TWO", wide.clone())], x);
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[vec![whole.clone()], vec![alone(12, two)]]), Some(0));
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[vec![whole], vec![alone(12, plain)]]), Some(1));
    }

    /// `plan` flows the threaded story once for its actual word matching, and the separate
    /// marking pass does not repeat that work. `made_only` also flows once.
    #[test]
    fn plan_marks_threaded_type_without_flowing_its_stories_twice() {
        let frame = |id: u64, s: &str, r: Rect| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let (first, second) = (Rect::new(0.0, 0.0, 400.0, 100.0), Rect::new(0.0, 200.0, 400.0, 300.0));
        let infos: Vec<SlotInfo> = (0..2).map(|frame| slot_info(Some(0), frame)).collect();
        let page = |id: u64, s: &str, y: f64| {
            let mut piece = text(id, s);
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((20.0, y));
            vec![Arc::new(piece)]
        };
        let shown = [page(10, "ONE", 50.0), page(11, "TWO", 250.0)];
        let seen = |content: &[Content]| content.iter().map(|c| matches!(c, Content::Made(_, _, true))).collect::<Vec<_>>();
        FLOWS.with(|n| n.set(0));
        let content =
            plan(&infos, &[None], vec![frame(1, "ONE TWO", first), frame(2, "", second)], None, Affine::IDENTITY, [&shown, &[]], &mut vec![]);
        assert_eq!((seen(&content), FLOWS.with(std::cell::Cell::get)), (vec![true, true], 1));
        let content = made_only(&infos, &[None], vec![frame(1, "ONE TWO", first), frame(2, "", second)], [&shown, &[]], &mut vec![]);
        assert_eq!((seen(&content), FLOWS.with(std::cell::Cell::get)), (vec![true, true], 2));
    }

    /// Without a template box the fallback planner still recognizes the word the story flows
    /// into its later frame and does not leave that page text spare.
    #[test]
    fn fallback_plan_matches_threaded_later_frame_words() {
        let frame = |id, s, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let (first, second) = (Rect::new(0.0, 0.0, 200.0, 20.0), Rect::new(0.0, 200.0, 200.0, 220.0));
        let infos: Vec<_> = (0..2).map(|frame| slot_info(Some(0), frame)).collect();
        let page = |id, s, y| {
            let mut piece = text(id, s);
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((10.0, y));
            vec![Arc::new(piece)]
        };
        let shown = [page(10, "ONE", 14.0), page(11, "TWO", 214.0)];
        let mut warn = vec![];
        let content =
            plan(&infos, &[None], vec![frame(1, "ONE\nTWO", first), frame(2, "", second)], None, Affine::IDENTITY, [&shown, &[]], &mut warn);
        assert_eq!(content.len(), 2);
        assert!(content.iter().all(|c| matches!(c, Content::Made(_, _, true))));
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
        let shown = [page(10, "ONE", 14.0), page(11, "TWO", 214.0), page(12, "TWO", 217.0)];
        let mut warn = vec![];
        plan(&infos, &[None], vec![frame(1, "ONE\nTWO", first), frame(2, "", second)], None, Affine::IDENTITY, [&shown, &[]], &mut warn);
        assert!(warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "the second distinct copy must remain unmatched: {warn:?}");
    }

    #[test]
    fn fallback_plan_matches_joined_threaded_words_before_spare_placement() {
        let frame = |id, s, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let (first, second) = (Rect::new(0.0, 0.0, 200.0, 20.0), Rect::new(100.0, 0.0, 300.0, 20.0));
        let mut infos: Vec<_> = (0..2).map(|frame| slot_info(Some(0), frame)).collect();
        infos.push(slot_info(Some(1), 0));
        let page = |id, x| {
            let mut piece = text(id, "INA");
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, 14.0));
            vec![Arc::new(piece)]
        };
        for (shown, unchecked) in
            [(vec![page(10, 150.0)], false), (vec![page(10, 150.0), page(11, 150.0)], false), (vec![page(10, 150.0), page(11, 175.0)], true)]
        {
            let mut warn = vec![];
            let content = plan(
                &infos,
                &[None, None],
                vec![frame(1, "IN\nA", first), frame(2, "", second), None],
                None,
                Affine::IDENTITY,
                [&shown, &[]],
                &mut warn,
            );
            assert!(!matches!(&content[2], Content::Page(parts) if !parts.is_empty()), "the unread slot must not take joined threaded type");
            assert_eq!(warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), unchecked, "{warn:?}");
        }
    }

    #[test]
    fn fallback_plan_reuses_an_allocated_repaint_in_a_joined_page_object() {
        let frame = |id, s, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let ordinary = Rect::new(100.0, 0.0, 400.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let mut infos: Vec<_> = (0..2).flat_map(|story| (0..2).map(move |frame| slot_info(Some(story), frame))).collect();
        infos.extend((2..4).map(|story| slot_info(Some(story), 0)));
        let make = || vec![frame(1, "TWO IN", first), frame(2, "", far), frame(3, "NO", second), frame(4, "", far), frame(5, "A", ordinary), None];
        let page = |id, s, x| {
            let mut piece = text(id, s);
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, 50.0));
            vec![Arc::new(piece)]
        };
        for (x, spare) in [(150.0, false), (180.0, true)] {
            let shown = [page(10, "TWO", 150.0), page(11, "TWO INA", x)];
            let mut warn = vec![];
            let content = plan(&infos, &[None, None, None, None], make(), None, Affine::IDENTITY, [&shown, &[]], &mut warn);
            let parts = match &content[5] {
                Content::Page(parts) => parts.as_slice(),
                _ => &[],
            };
            assert_eq!(parts.iter().map(|n| n.id).collect::<Vec<_>>(), if spare { vec![NodeId(11)] } else { vec![] });
            assert!(!warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), "{warn:?}");
        }
    }

    #[test]
    fn fallback_plan_keeps_the_joined_objects_exclusive_direct_demand() {
        let frame = |id, s, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let first = Rect::new(0.0, 0.0, 250.0, 100.0);
        let second = Rect::new(100.0, 0.0, 350.0, 100.0);
        let alternative = Rect::new(0.0, 0.0, 120.0, 100.0);
        let far = Rect::new(0.0, 200.0, 400.0, 300.0);
        let mut infos: Vec<_> = (0..2).flat_map(|story| (0..2).map(move |frame| slot_info(Some(story), frame))).collect();
        infos.extend((2..4).map(|story| slot_info(Some(story), 0)));
        let shown = [vec![review_page_piece(10, "END", 30.0)], vec![review_page_piece(11, "END INA", 150.0)]];
        let make =
            || vec![frame(1, "END IN", first), frame(2, "", far), frame(3, "END", alternative), frame(4, "", far), frame(5, "A", second), None];
        let mut warn = vec![];
        let content = plan(&infos, &[None, None, None, None], make(), None, Affine::IDENTITY, [&shown, &[]], &mut warn);
        assert!(!matches!(&content[5], Content::Page(parts) if !parts.is_empty()), "both page objects belong to the made type");
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), "{warn:?}");
    }

    #[test]
    fn rejected_page_object_does_not_spend_the_threaded_occurrence() {
        let frame = |id, s, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let (first, second) = (Rect::new(0.0, 0.0, 200.0, 20.0), Rect::new(0.0, 200.0, 200.0, 240.0));
        let mut infos: Vec<_> = (0..2).map(|frame| slot_info(Some(0), frame)).collect();
        infos.push(slot_info(Some(1), 0));
        let page = |id, s, y| {
            let mut piece = text(id, s);
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((10.0, y));
            vec![Arc::new(piece)]
        };
        let shown = [page(10, "ONE", 14.0), page(11, "TWO EXTRA", 214.0), page(12, "TWO", 229.0)];
        let mut warn = vec![];
        let content = plan(
            &infos,
            &[None, None],
            vec![frame(1, "ONE\nTWO", first), frame(2, "", second), None],
            None,
            Affine::IDENTITY,
            [&shown, &[]],
            &mut warn,
        );
        let Some(Content::Page(parts)) = content.get(2) else { panic!("expected spare point text: {warn:?}") };
        assert_eq!(parts.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(11)]);
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), "{warn:?}");
    }

    #[test]
    fn neighbouring_repaint_cells_match_independent_of_paint_order() {
        let left = [("TWO", 20.0, 50.0)];
        let middle = [("TWO", 20.5, 50.0)];
        let right = [("TWO", 21.0, 50.0)];
        for order in [[&left[..], &middle[..], &right[..]], [&middle[..], &left[..], &right[..]], [&right[..], &middle[..], &left[..]]] {
            assert_eq!(left_out_of_a_thread("ONE TWO", &order), Some(1));
        }
    }

    #[test]
    fn unavailable_threaded_share_preserves_coverage_without_claiming_text_loss() {
        let first = Rect::new(0.0, 0.0, 200.0, 20.0);
        let last = Rect::new(0.0, 200.0, 200.0, 240.0);
        let frame = |id, s: &str, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        // This story's byte-by-frame estimate exceeds the matching budget, before any flow is attempted.
        let story = "ONE ".repeat(550) + "TWO";
        let count = 2000;
        let infos: Vec<_> = (0..count).map(|frame| slot_info(Some(0), frame)).collect();
        let make = || {
            (0..count).map(|i| frame(i as u64 + 1, if i == 0 { &story } else { "" }, if i == count - 1 { last } else { first })).collect::<Vec<_>>()
        };
        let mut piece = text(3000, "TWO");
        let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
        t.xf = Affine::translate((10.0, 214.0));
        let shown = [vec![Arc::new(piece)]];
        let mut warn = vec![];
        let content = plan(&infos, &[None], make(), None, Affine::IDENTITY, [&shown, &[]], &mut warn);
        assert!(warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), "{warn:?}");
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
        assert!(matches!(content.last(), Some(Content::Made(_, _, true))));
        let (mut content, boxes, _) = made_content(&infos, make(), true);
        let comparison = see_page_type(&mut content, &boxes, &shown, Some(&infos));
        assert!(comparison.unchecked);
        assert_eq!(comparison.left_out, 0);
        assert!(matches!(content.last(), Some(Content::Made(_, _, true))));
    }

    #[test]
    fn unrelated_missing_page_type_is_reported_with_an_unchecked_thread() {
        let first = Rect::new(0.0, 0.0, 200.0, 20.0);
        let last = Rect::new(0.0, 200.0, 200.0, 240.0);
        let story = "ONE ".repeat(550) + "TWO";
        let count = 2000;
        let infos: Vec<_> = (0..count).map(|frame| slot_info(Some(0), frame)).collect();
        let made = (0..count)
            .map(|i| {
                let r = if i == count - 1 { last } else { first };
                let mut t =
                    TextObject::point(Point::ZERO, if i == 0 { story.as_str() } else { "" }, CharStyle { size: 12.0, ..CharStyle::default() });
                t.xf = Affine::IDENTITY;
                t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
                Some((Box::new(Node::new(NodeId(i as u64 + 1), NodeKind::Text(Box::new(t)))), Some(r)))
            })
            .collect();
        let page = |id, s, y| {
            let mut piece = text(id, s);
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((10.0, y));
            vec![Arc::new(piece)]
        };
        let shown = [page(3000, "TWO", 214.0), page(3001, "MISSING", 500.0)];
        let mut warn = vec![];
        made_only(&infos, &[None], made, [&shown, &[]], &mut warn);
        assert!(warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), "{warn:?}");
        assert!(warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
    }

    #[test]
    fn ordinary_holder_leaves_threaded_occurrence_for_its_only_copy() {
        let frame = |id, s, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let (first, second, ordinary) = (Rect::new(0.0, 0.0, 200.0, 100.0), Rect::new(0.0, 200.0, 200.0, 240.0), Rect::new(10.0, 30.0, 65.0, 65.0));
        let mut infos: Vec<_> = (0..2).map(|frame| slot_info(Some(0), frame)).collect();
        infos.push(slot_info(Some(1), 0));
        let make = || vec![frame(1, "TWO", first), frame(2, "", second), frame(3, "TWO", ordinary)];
        let page = |id, x| {
            let mut piece = text(id, "TWO");
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, 50.0));
            vec![Arc::new(piece)]
        };
        let shown = [page(10, 100.0), page(11, 20.0)];
        let mut warn = vec![];
        made_only(&infos, &[None, None], make(), [&shown, &[]], &mut warn);
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT || w == PAGE_TYPE_UNCHECKED), "{warn:?}");
        let mut warn = vec![];
        plan(&infos, &[None, None], make(), None, Affine::IDENTITY, [&shown, &[]], &mut warn);
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT || w == PAGE_TYPE_UNCHECKED), "{warn:?}");
    }

    #[test]
    fn rejected_object_does_not_anchor_a_repaint_group() {
        let frame = |id, s, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let (first, second) = (Rect::new(0.0, 0.0, 200.0, 20.0), Rect::new(0.0, 200.0, 200.0, 240.0));
        let mut infos: Vec<_> = (0..2).map(|frame| slot_info(Some(0), frame)).collect();
        infos.push(slot_info(Some(1), 0));
        let page = |id, s, x, y| {
            let mut piece = text(id, s);
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, y));
            vec![Arc::new(piece)]
        };
        let shown = [page(10, "ONE", 10.0, 14.0), page(11, "TWO EXTRA", 20.0, 214.0), page(12, "TWO", 20.5, 214.0), page(13, "TWO", 21.0, 214.0)];
        let mut warn = vec![];
        let content = plan(
            &infos,
            &[None, None],
            vec![frame(1, "ONE\nTWO", first), frame(2, "", second), None],
            None,
            Affine::IDENTITY,
            [&shown, &[]],
            &mut warn,
        );
        let Some(Content::Page(parts)) = content.get(2) else { panic!("expected spare page text: {warn:?}") };
        assert_eq!(parts.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(11)]);
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), "{warn:?}");
    }

    #[test]
    fn owned_page_text_does_not_spend_threaded_preparation_budget() {
        let owned = vec![Arc::new(text(10, &"owned ".repeat(100)))];
        let mut piece = text(11, "TWO");
        let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
        t.xf = Affine::translate((20.0, 50.0));
        let shown = [owned, vec![Arc::new(piece)]];
        let mut budget = 100;
        let prepared = prepare_threaded_words(&shown, &[Some(0), None], &[(0, Rect::new(0.0, 0.0, 200.0, 100.0))], &mut budget).unwrap();
        let PreparedWords { words, order, eligible } = prepared;
        assert_eq!(eligible, [vec![], vec![0]]);
        assert_eq!(order, [0, 1]);
        assert_eq!(words.len(), 2);
        assert!(words[0].is_empty());
        assert_eq!(words[1].len(), 1);
        assert_eq!(words[1][0].0, "two");
        assert!(words[1][0].1.look.is_some());
        assert!(budget > 0);
    }

    #[test]
    fn competing_threaded_holders_reserve_the_copy_only_one_can_match() {
        let frame = |id, s, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let wide = Rect::new(0.0, 0.0, 200.0, 100.0);
        let narrow = Rect::new(10.0, 30.0, 65.0, 65.0);
        let tail_a = Rect::new(0.0, 200.0, 200.0, 240.0);
        let tail_b = Rect::new(0.0, 300.0, 200.0, 340.0);
        let infos: Vec<_> = (0..2).flat_map(|story| (0..2).map(move |frame| slot_info(Some(story), frame))).collect();
        let make = || vec![frame(1, "TWO", wide), frame(2, "", tail_a), frame(3, "TWO", narrow), frame(4, "", tail_b)];
        let page = |id, x| {
            let mut piece = text(id, "TWO");
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, 50.0));
            vec![Arc::new(piece)]
        };
        let shown = [page(10, 100.0), page(11, 20.0)];
        let mut warn = vec![];
        made_only(&infos, &[None, None], make(), [&shown, &[]], &mut warn);
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT || w == PAGE_TYPE_UNCHECKED), "{warn:?}");
        let mut warn = vec![];
        plan(&infos, &[None, None], make(), None, Affine::IDENTITY, [&shown, &[]], &mut warn);
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT || w == PAGE_TYPE_UNCHECKED), "{warn:?}");
    }

    /// A piece of the page's type with several words that the frames of two threaded stories both
    /// hold (a roster column drawn as one string) takes its words from their occurrences: it is
    /// matched when they suffice, and stays unchecked, not left out, when they don't.
    #[test]
    fn competing_threaded_holders_match_a_piece_of_several_words() {
        let frame = |id, s, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let wide = Rect::new(0.0, 0.0, 200.0, 100.0);
        let narrow = Rect::new(10.0, 30.0, 150.0, 65.0);
        let tail_a = Rect::new(0.0, 200.0, 200.0, 240.0);
        let tail_b = Rect::new(0.0, 300.0, 200.0, 340.0);
        let infos: Vec<_> = (0..2).flat_map(|story| (0..2).map(move |frame| slot_info(Some(story), frame))).collect();
        let make = || vec![frame(1, "ONE TWO", wide), frame(2, "", tail_a), frame(3, "ONE TWO", narrow), frame(4, "", tail_b)];
        let page = |id, x| {
            let mut piece = text(id, "ONE TWO");
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, 50.0));
            vec![Arc::new(piece)]
        };
        let shown = [page(10, 20.0), page(11, 24.0)];
        let mut warn = vec![];
        made_only(&infos, &[None, None], make(), [&shown, &[]], &mut warn);
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT || w == PAGE_TYPE_UNCHECKED), "{warn:?}");
        // Three copies where the frames spell the words twice: one is short, which another
        // allocation can't rule out.
        let shown = [page(10, 20.0), page(11, 24.0), page(12, 28.0)];
        let mut warn = vec![];
        made_only(&infos, &[None, None], make(), [&shown, &[]], &mut warn);
        assert!(warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), "{warn:?}");
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
    }

    #[test]
    fn unknown_holder_does_not_spend_another_frames_known_occurrence() {
        let frame = |id, s: &str, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let narrow = Rect::new(10.0, 30.0, 65.0, 65.0);
        let wide = Rect::new(0.0, 0.0, 200.0, 100.0);
        let tail = Rect::new(0.0, 200.0, 200.0, 240.0);
        let story = "ONE ".repeat(550) + "TWO";
        let count = 2000;
        let mut infos: Vec<_> = (0..count).map(|frame| slot_info(Some(0), frame)).collect();
        infos.extend((0..2).map(|frame| slot_info(Some(1), frame)));
        let make = || {
            let mut made: Vec<_> =
                (0..count).map(|i| frame(i as u64 + 1, if i == 0 { &story } else { "" }, if i == 0 { narrow } else { tail })).collect();
            made.extend([frame(3000, "TWO", wide), frame(3001, "", tail)]);
            made
        };
        let page = |id, text_value, x| {
            let mut piece = text(id, text_value);
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, 50.0));
            vec![Arc::new(piece)]
        };
        let shown = [page(4000, "TWO EXTRA", 20.0), page(4001, "TWO", 100.0)];
        let mut warn = vec![];
        made_only(&infos, &[None, None], make(), [&shown, &[]], &mut warn);
        assert!(warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), "{warn:?}");
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
        // Even a whole word that could match the known frame must be reserved for its unknown
        // holder, so the exclusive known copy keeps the occurrence in the fallback planner.
        let shown = [page(4000, "TWO", 20.0), page(4001, "TWO", 100.0)];
        let mut warn = vec![];
        plan(&infos, &[None, None], make(), None, Affine::IDENTITY, [&shown, &[]], &mut warn);
        assert!(warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), "{warn:?}");
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
    }

    #[test]
    fn competing_reservation_can_reassign_along_more_than_one_holder() {
        let at = At { piece: 0, byte: 0, len: 3, start: None, look: None, glyph_positions: vec![] };
        let placed = [vec![("two".to_owned(), at.clone())], vec![("two".to_owned(), at.clone())], vec![("two".to_owned(), at)]];
        let words: Vec<Vec<_>> = placed.iter().map(|p| p.iter().collect()).collect();
        let eligible = [vec![0, 1], vec![1, 2], vec![0]];
        let spelled = vec!["two".to_owned(); 3];
        let mut budget = 1000;
        let result = reserve_threaded_matches(&words, &eligible, &[0, 1, 2], &spelled, &mut budget);
        assert!(matches!(result.as_slice(), [ThreadReservation::Matched, ThreadReservation::Matched, ThreadReservation::Matched]));
        let mut budget = 0;
        let result = reserve_threaded_matches(&words, &eligible, &[0, 1, 2], &spelled, &mut budget);
        assert!(matches!(result.as_slice(), [ThreadReservation::Unchecked, ThreadReservation::Unchecked, ThreadReservation::Unchecked]));
        let mut budget = 1000;
        let shortage = [vec![0, 1], vec![0], vec![1]];
        let result = reserve_threaded_matches(&words, &shortage, &[0, 1, 2], &spelled[..2], &mut budget);
        assert_eq!(result.iter().filter(|&&r| r == ThreadReservation::Matched).count(), 2);
        assert_eq!(result.iter().filter(|&&r| r == ThreadReservation::Unmatched).count(), 1);
    }

    #[test]
    fn rejected_multiword_object_does_not_hide_a_confirmed_shortage() {
        let at = At { piece: 0, byte: 0, len: 3, start: None, look: None, glyph_positions: vec![] };
        let placed = [
            vec![("two".to_owned(), at.clone()), ("extra".to_owned(), at.clone())],
            vec![("two".to_owned(), at.clone())],
            vec![("two".to_owned(), at)],
        ];
        let words: Vec<Vec<_>> = placed.iter().map(|p| p.iter().collect()).collect();
        let eligible = [vec![0, 1], vec![0], vec![0]];
        let spelled = vec!["two".to_owned(); 2];
        let mut budget = 1000;
        let result = reserve_threaded_matches(&words, &eligible, &[0, 1, 2], &spelled, &mut budget);
        assert!(matches!(result.as_slice(), [ThreadReservation::Unmatched, ThreadReservation::Matched, ThreadReservation::Unmatched]));
    }

    /// Two copies of a piece of several words, each holder spelling its words once: apart, each
    /// copy takes one holder's words; painted again in one place, they don't take both.
    #[test]
    fn a_piece_of_several_words_painted_again_does_not_spend_a_second_occurrence() {
        let at = |x: f64| At {
            piece: 0,
            byte: 0,
            len: 3,
            start: Some(Point::new(x, 50.0)),
            look: Some(vec![(0, 0, [0; 4], [0; 2])]),
            glyph_positions: vec![],
        };
        let copies = |second: f64| {
            [
                vec![("one".to_owned(), at(20.0)), ("two".to_owned(), at(40.0))],
                vec![("one".to_owned(), at(second)), ("two".to_owned(), at(second + 20.0))],
            ]
        };
        let eligible = [vec![0, 1], vec![0, 1]];
        let spelled = vec!["onetwo".to_owned(); 2];
        let apart = copies(220.0);
        let words: Vec<Vec<_>> = apart.iter().map(|p| p.iter().collect()).collect();
        let mut budget = 1000;
        let result = reserve_threaded_matches(&words, &eligible, &[0, 1], &spelled, &mut budget);
        assert!(matches!(result.as_slice(), [ThreadReservation::Matched, ThreadReservation::Matched]));
        let again = copies(20.0);
        let words: Vec<Vec<_>> = again.iter().map(|p| p.iter().collect()).collect();
        let mut budget = 1000;
        let result = reserve_threaded_matches(&words, &eligible, &[0, 1], &spelled, &mut budget);
        assert!(!result.contains(&ThreadReservation::Matched), "a repaint took a second occurrence");
    }

    /// A word that another piece of the page needs, joined to the next holder's first word, keeps
    /// its occurrence: a piece of several words takes the same word from another holder.
    #[test]
    fn a_piece_of_several_words_leaves_a_joined_word_its_occurrence() {
        let at = At { piece: 0, byte: 0, len: 1, start: None, look: None, glyph_positions: vec![] };
        let placed = [("w".to_owned(), at.clone()), ("x".to_owned(), at)];
        let words = [placed.iter().collect::<Vec<_>>()];
        let spelled = ["w".to_owned(), "wx".to_owned()];
        let join_needs: JoinNeeds = [("w", vec![vec![0]])].into_iter().collect();
        let initial = std::collections::HashMap::new();
        let mut budget = 1000;
        let (result, usage) = reserve_competing_words(&words, &[vec![0, 1]], &spelled, &mut budget, Some(&initial), None, &join_needs);
        assert!(matches!(result.as_slice(), [ThreadReservation::Matched]));
        assert!(usage.iter().any(|u| u.word == "w" && u.slot == 1), "the piece took its word from the other holder");
        assert!(!usage.iter().any(|u| u.word == "w" && u.slot == 0), "the joined word's occurrence was spent");
    }

    /// Joined words that need more occurrences of a word than its holders have hold none of them:
    /// a piece of several words then takes no occurrence a joined word might need, and stays
    /// unchecked.
    #[test]
    fn a_piece_of_several_words_takes_nothing_joined_words_compete_for() {
        let at = At { piece: 0, byte: 0, len: 1, start: None, look: None, glyph_positions: vec![] };
        let placed = [("w".to_owned(), at.clone()), ("x".to_owned(), at)];
        let words = [placed.iter().collect::<Vec<_>>()];
        let spelled = ["w".to_owned(), "wx".to_owned()];
        let join_needs: JoinNeeds = [("w", vec![vec![0], vec![0]])].into_iter().collect();
        let initial = std::collections::HashMap::new();
        let mut budget = 1000;
        let (result, usage) = reserve_competing_words(&words, &[vec![0, 1]], &spelled, &mut budget, Some(&initial), None, &join_needs);
        assert!(matches!(result.as_slice(), [ThreadReservation::Unchecked]));
        assert!(!usage.iter().any(|u| u.word == "w" && u.slot == 0), "the joined words' occurrence was spent");
        assert!(usage.is_empty(), "an unchecked piece spent an occurrence");
    }

    #[test]
    fn unrelated_page_objects_do_not_exhaust_competing_reservation_preflight() {
        let frame = |id, s, r| {
            let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Some((Box::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t)))), Some(r)))
        };
        let wide = Rect::new(0.0, 0.0, 200.0, 100.0);
        let narrow = Rect::new(10.0, 30.0, 65.0, 65.0);
        let tail_a = Rect::new(0.0, 200.0, 200.0, 240.0);
        let tail_b = Rect::new(0.0, 300.0, 200.0, 340.0);
        let distant = Rect::new(10000.0, 10000.0, 10200.0, 10100.0);
        let mut infos: Vec<_> = (0..2).flat_map(|story| (0..2).map(move |frame| slot_info(Some(story), frame))).collect();
        infos.extend((0..1000).map(|_| slot_info(None, 0)));
        let mut made = vec![frame(1, "TWO", wide), frame(2, "", tail_a), frame(3, "TWO", narrow), frame(4, "", tail_b)];
        made.extend((0..1000).map(|i| frame(i + 100, "", distant)));
        let page = |id, value, x, y| {
            let mut piece = text(id, value);
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, y));
            vec![Arc::new(piece)]
        };
        let mut shown = vec![page(2000, "TWO", 100.0, 50.0), page(2001, "TWO", 20.0, 50.0)];
        shown.extend((0..2000).map(|i| page(i + 3000, "X", 500.0, 500.0)));
        let mut warn = vec![];
        plan(&infos, &[None, None], made, None, Affine::IDENTITY, [&shown, &[]], &mut warn);
        // Outside page objects are genuinely missing, but they must not consume the independent
        // reservation preflight for the two covered copies.
        assert!(warn.iter().any(|w| w == PAGE_TYPE_LEFT_OUT), "{warn:?}");
        assert!(!warn.iter().any(|w| w == PAGE_TYPE_UNCHECKED), "{warn:?}");
    }

    #[test]
    fn exhausted_reservation_component_does_not_disable_unrelated_holder() {
        let mut content = Vec::new();
        let regions = [Rect::new(0.0, 0.0, 200.0, 100.0), Rect::new(10.0, 30.0, 65.0, 65.0), Rect::new(300.0, 0.0, 500.0, 100.0)];
        for (slot, &region) in regions.iter().enumerate() {
            content.push(Content::Made(Box::new(text(slot as u64 + 1, "TWO")), Some(region), false));
        }
        let page = |id, x| {
            let mut piece = text(id, "TWO");
            let NodeKind::Text(t) = &mut piece.kind else { panic!("type") };
            t.xf = Affine::translate((x, 50.0));
            vec![Arc::new(piece)]
        };
        let shown = [page(10, 20.0), page(11, 100.0), page(12, 350.0)];
        let mut budget = 1000;
        let regions: Vec<_> = regions.into_iter().enumerate().collect();
        let p = prepare_threaded_words(&shown, &[None, None, None], &regions, &mut budget).unwrap();
        assert_eq!(p.eligible, [vec![0, 1], vec![0], vec![2]]);
        let shares = ThreadedShares { known: [(0, "TWO".into()), (1, "TWO".into()), (2, "TWO".into())].into_iter().collect(), ..Default::default() };
        let mut budget = 0;
        let spelled = vec!["two".to_owned(); 3];
        let mut matches = FallbackMatches::default();
        let (result, uncertain) = reserve_fallback_matches(&p, &shown, &content, &spelled, &shares, &mut matches, &mut budget);
        assert!(matches!(result.as_slice(), [ThreadReservation::Unchecked, ThreadReservation::Unchecked, ThreadReservation::Unmanaged]));
        assert!(!uncertain.contains(&2));
    }

    #[test]
    fn completed_reservation_component_survives_another_components_budget_exhaustion() {
        let at = At { piece: 0, byte: 0, len: 3, start: None, look: None, glyph_positions: vec![] };
        let placed = vec![vec![("two".to_owned(), at)]; 4];
        let words: Vec<Vec<_>> = placed.iter().map(|p| p.iter().collect()).collect();
        let eligible = [vec![0, 1], vec![0], vec![2, 3], vec![2]];
        let spelled = vec!["two".to_owned(); 4];
        let mut budget = 1000;
        let first = reserve_threaded_matches(&words[..2], &eligible[..2], &[0, 1], &spelled, &mut budget);
        assert!(matches!(first.as_slice(), [ThreadReservation::Matched, ThreadReservation::Matched]));
        let mut budget = 1000 - budget;
        let result = reserve_threaded_matches(&words, &eligible, &[0, 1, 2, 3], &spelled, &mut budget);
        assert!(matches!(
            result.as_slice(),
            [ThreadReservation::Matched, ThreadReservation::Matched, ThreadReservation::Unchecked, ThreadReservation::Unchecked]
        ));
    }

    /// A threaded frame takes a word of the page as many times as it shows it: the page's "TWO" in
    /// two text objects, where the frame shows it once, leaves one of them out. The page's words
    /// don't take from each other: "NET" doesn't take the letters across "ONE" and "TWO" run
    /// together, so they are still found after it.
    #[test]
    fn a_threaded_frame_takes_a_word_as_many_times_as_it_shows_it() {
        assert_eq!(left_out_of_a_thread("ONE TWO", &[&[("TWO", 20.0, 50.0)], &[("TWO", 20.0, 70.0)]]), Some(1));
        assert_eq!(left_out_of_a_thread("ONE TWO TWO", &[&[("TWO", 20.0, 50.0)], &[("TWO", 20.0, 70.0)]]), Some(0));
        assert_eq!(left_out_of_a_thread("ONE TWO NET", &[&[("NET ONE TWO", 20.0, 50.0)]]), Some(0));
        // One piece of type with the word twice is two copies of it.
        assert_eq!(left_out_of_a_thread("ONE TWO", &[&[("TWO TWO", 20.0, 50.0)]]), Some(1));
    }

    /// Copies of a word are at one place where their pieces of type start less than a cell
    /// ([`SAME_PLACE`]) apart and are as big and turned the same: a copy 2 points along, or smaller
    /// where the other starts, is another copy, that the frame showing the word once leaves out.
    #[test]
    fn copies_of_a_word_at_one_place_start_together_as_big_and_turned_the_same() {
        assert_eq!(left_out_of_a_thread("ONE TWO", &[&[("TWO", 20.0, 50.0)], &[("TWO", 20.3, 50.0)]]), Some(0));
        assert_eq!(left_out_of_a_thread("ONE TWO", &[&[("TWO", 20.0, 50.0)], &[("TWO", 22.0, 50.0)]]), Some(1));
        let at = Affine::translate((20.0, 50.0));
        assert_eq!(left_out_of_a_thread_drawn("ONE TWO", &[&[("TWO", at)], &[("TWO", at)]]), Some(0));
        assert_eq!(left_out_of_a_thread_drawn("ONE TWO", &[&[("TWO", at)], &[("TWO", at * Affine::scale(0.3))]]), Some(1));
        assert_eq!(left_out_of_a_thread_drawn("ONE TWO", &[&[("TWO", at)], &[("TWO", at * Affine::rotate(0.5))]]), Some(1));
    }

    /// A piece of type that starts far out, or nowhere, takes a word as any other does, without
    /// overflowing where its place is worked out.
    #[test]
    fn a_word_far_out_on_the_page_is_taken_as_any_other() {
        let left = |start: Option<Point>| {
            let at = At { piece: 0, byte: 0, len: 3, start, look: Some(vec![(0, 0, [1200, 0, 0, 1200], [0, 0]); 3]), glyph_positions: vec![] };
            let mut words = vec![("two".to_owned(), at.clone()), ("two".to_owned(), at.clone()), ("six".to_owned(), at)];
            let mut budget = MAX_PAIRS;
            Takes::default().take(&mut words, "onetwo", &mut budget).unwrap();
            words.into_iter().map(|(w, _)| w).collect::<Vec<_>>()
        };
        for x in [1e19, -1e19, f64::MAX] {
            assert_eq!(left(Some(Point::new(x, x))), ["six"], "{x}");
        }
        // Copies whose start isn't known, or isn't a point on the page, are never at one place: the
        // second is left.
        for x in [f64::INFINITY, f64::NAN] {
            assert_eq!(left(Some(Point::new(x, x))), ["two", "six"], "{x}");
        }
        assert_eq!(left(None), ["two", "six"]);
        // Nor are copies whose look isn't known.
        let at = At { piece: 0, byte: 0, len: 3, start: Some(Point::new(20.0, 50.0)), look: None, glyph_positions: vec![] };
        let mut words = vec![("two".to_owned(), at.clone()), ("two".to_owned(), at)];
        let mut budget = MAX_PAIRS;
        Takes::default().take(&mut words, "onetwo", &mut budget).unwrap();
        assert_eq!(words.len(), 1);
    }

    /// The page's type is matched with the stories whose lines are where it is, searching only the lines on
    /// its baseline. Nothing is matched once the work for it runs out.
    #[test]
    fn page_type_is_matched_with_story_lines_within_a_limit() {
        let count = 40;
        let place = |k: usize, line: usize| Point::new(20.0, (k * 10000 + line * 20) as f64);
        let story = |k: usize| -> Vec<(String, Point)> { (0..100).rev().map(|line| ("Har bor!".to_string(), place(k, line))).collect() };
        let lines: Vec<_> = (0..count).map(|k| Some(story(k))).collect();
        let shown: Vec<_> = (0..count).map(|j| sized(1 + j as u64, &[("Harbor", 12.0)], place(j, 0))).collect();
        let mut open = vec![true; count];
        // Each object looks up a window in every story and searches its one matching line.
        let work = count * count + count * (1 + 6 + 6);
        assert!(work < super::super::slots::MAX_LINE_WORK);
        let own: Vec<_> = (0..count).map(Some).collect();
        assert_eq!(match_page_objects(&lines, &open, &shown, work), Ok(own.clone()));
        assert_eq!(match_page_objects(&lines, &open, &shown, work - 1), Err(OutOfWork));
        // The type of a slot whose type is made isn't looked for.
        open[3] = false;
        let others: Vec<_> = own.into_iter().map(|k| k.filter(|k| *k != 3)).collect();
        assert_eq!(match_page_objects(&lines, &open, &shown, work), Ok(others));
    }

    /// A piece of a line lies along it from its start, on its baseline, and the nearest line counts.
    #[test]
    fn a_piece_of_a_line_is_found_along_its_baseline() {
        let lines = lines_of_letters(&[
            ("...".into(), Point::new(50.0, 50.0)),
            ("ONE TWO".into(), Point::new(20.0, 50.0)),
            ("ONE TWO".into(), Point::new(20.0, f64::NAN)),
            ("ONE TWO".into(), Point::new(f64::INFINITY, 50.0)),
        ]);
        let found = |text: &str, x: f64, y: f64| {
            let piece = PageType::of(&sized(1, &[(text, 12.0)], Point::new(x, y))[0]).unwrap();
            piece.along(&lines, &mut 1000).unwrap().is_some()
        };
        assert!(found("ONE", 20.0, 50.0) && found("TWO", 50.0, 50.0));
        assert!(!found("TWO", 50.0, 52.0), "off the baseline");
        assert!(!found("ONE", 50.0, 50.0), "the line's first word lies at its start");
        assert!(!found("TWO", 10.0, 50.0), "before the line");
        assert!(!found("SIX", 20.0, 50.0));
        for (x, y, cost) in [(50.0, 50.0, 11), (10.0, 50.0, 2), (5000.0, 50.0, 2), (50.0, 52.0, 1)] {
            let piece = PageType::of(&sized(1, &[("TWO", 12.0)], Point::new(x, y))[0]).unwrap();
            let mut work = cost;
            assert!(piece.along(&lines, &mut work).is_ok(), "at ({x}, {y})");
            assert_eq!(work, 0);
            assert_eq!(piece.along(&lines, &mut (cost - 1)), Err(OutOfWork));
        }
        for direction in [-1.0, 1.0] {
            let mut node = sized(1, &[("TWO", 12.0)], Point::ZERO).remove(0);
            let NodeKind::Text(t) = &mut Arc::make_mut(&mut node).kind else { panic!("type") };
            t.xf = Affine::new([0.0, direction, -direction, 0.0, 20.0, 50.0 + 30.0 * direction]);
            let piece = PageType::of(&node).unwrap();
            let mut work = 11;
            assert!(piece.along(&lines, &mut work).unwrap().is_some());
            assert_eq!(work, 0);
        }
        assert!(!found("TWO", 50.0, f64::NAN));
        assert!(PageType::of(&sized(1, &[("!", 12.0)], Point::ZERO)[0]).is_none(), "no letters");
    }

    /// How far along its line from its first glyph the glyph at byte `byte` of `s`, a piece of type,
    /// starts.
    fn drawn_at(s: &str, byte: usize) -> f64 {
        let piece = text(1, s);
        let NodeKind::Text(t) = &piece.kind else { panic!("type") };
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let at = |b: usize| layout.glyphs.iter().find(|g| g.byte == b).map(|g| (g.xf * Point::ZERO).x).expect("a glyph");
        at(byte) - at(0)
    }

    /// A line the page paints for its fill as one piece of type, and for its stroke in two pieces
    /// cut elsewhere ("ONE", then " TWO" where "ONE" ends), is one copy of each word: the copies start
    /// to draw at one place, though not in pieces that start together.
    #[test]
    fn a_threaded_frame_s_line_painted_in_pieces_cut_differently_takes_its_words_once() {
        let space = 20.0 + drawn_at("ONE TWO", 3);
        assert_eq!(left_out_of_a_thread("ONE TWO", &[&[("ONE TWO", 20.0, 50.0)], &[("ONE", 20.0, 50.0), (" TWO", space, 50.0)]]), Some(0));
    }

    /// The page's piece of type (`runs`, each its text and size) starting at `at`, as a text object.
    fn sized(id: u64, runs: &[(&str, f64)], at: Point) -> Vec<Arc<Node>> {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.runs = runs.iter().map(|(s, size)| TextRun::new(*s, CharStyle { size: *size, ..CharStyle::default() })).collect();
        t.xf = Affine::translate(at.to_vec2());
        vec![Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))]
    }

    /// Where the glyph at byte `byte` of the page's piece `o` starts to draw.
    fn starts_at(o: &[Arc<Node>], byte: usize) -> Point {
        let NodeKind::Text(t) = &o[0].kind else { panic!("type") };
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        layout.glyphs.iter().find(|g| g.byte == byte).map(|g| t.xf * g.xf * Point::ZERO).expect("a glyph")
    }

    /// Copies of a word in later runs of their pieces are as big as their own runs draw them, not as
    /// their pieces' first runs: "TWO" after "ONE " at 12 points and, where it starts, at 6, is two
    /// copies, though both pieces start with a 12 point run; and "TWO" at 12 points after a 6 point
    /// "A " and alone where it starts is one.
    #[test]
    fn copies_of_a_word_in_later_runs_are_as_big_as_their_runs_draw_them() {
        // GUARDS: a word was as big as its piece's first run, so a smaller "TWO" where the frame's
        // starts was the same copy, and a "TWO" after a smaller run another one.
        let at = Point::new(20.0, 50.0);
        let big = sized(11, &[("ONE ", 12.0), ("TWO", 12.0)], at);
        let small = sized(12, &[("ONE ", 12.0), ("TWO", 6.0)], at);
        assert!((starts_at(&big, 4) - starts_at(&small, 4)).hypot() < SAME_PLACE, "the two \"TWO\"s start in one cell");
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[big.clone(), big.clone()]), Some(0));
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[big, small]), Some(1));
        let after = sized(13, &[("A ", 6.0), ("TWO", 12.0)], at);
        let alone = sized(14, &[("TWO", 12.0)], starts_at(&after, 2));
        assert_eq!(left_out_of_a_thread_nodes("A TWO", &[after, alone]), Some(0));
    }

    /// Copies of a word drawn the same way are one, also where its glyphs are drawn at two sizes: a
    /// "TWO" with its "T" at 12 points and "WO" at 6, twice where it starts, is one copy, and with its
    /// "WO" at 8 points another.
    #[test]
    fn copies_of_a_word_drawn_at_two_sizes_are_one_where_drawn_alike() {
        let at = Point::new(20.0, 50.0);
        let mixed = |id, rest| sized(id, &[("T", 12.0), ("WO", rest)], at);
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[mixed(11, 6.0), mixed(12, 6.0)]), Some(0));
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[mixed(11, 6.0), mixed(12, 8.0)]), Some(1));
    }

    /// Painting the same letter in two faces at the same position is two copies. Repainting one
    /// face there for its fill and stroke is one.
    #[test]
    fn copies_of_a_word_in_different_faces_are_distinct() {
        let piece = |id, family: &str| {
            let style = CharStyle { font_family: family.into(), size: 12.0, ..CharStyle::default() };
            let mut t = TextObject::point(Point::ZERO, "I", style);
            t.xf = Affine::translate((20.0, 50.0));
            vec![Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))]
        };
        let sans = piece(11, "Source Sans 3");
        let serif = piece(12, "Source Serif 4");
        let face = |o: &[Arc<Node>]| {
            let NodeKind::Text(t) = &o[0].kind else { panic!("type") };
            vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).glyphs[0].font_id
        };
        assert_ne!(face(&sans), face(&serif), "both bundled faces must resolve");
        assert!((starts_at(&sans, 0) - starts_at(&serif, 0)).hypot() < SAME_PLACE);
        assert_eq!(left_out_of_a_thread_nodes("I", &[sans.clone(), piece(13, "Source Sans 3")]), Some(0));
        assert_eq!(left_out_of_a_thread_nodes("I", &[sans, serif]), Some(1));
    }

    fn glyph_piece(id: u64, s: &str) -> Vec<Arc<Node>> {
        let style = CharStyle { font_family: "Source Sans 3".into(), size: 12.0, ..CharStyle::default() };
        let mut t = TextObject::point(Point::ZERO, s, style);
        t.xf = Affine::translate((20.0, 50.0));
        vec![Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))]
    }

    /// Two different glyphs in one face at the same position are distinct, even if their spelling
    /// normalizes to the same word.
    #[test]
    fn copies_of_a_word_with_different_glyphs_are_distinct() {
        assert_eq!(left_out_of_a_thread_nodes("A", &[glyph_piece(11, "A"), glyph_piece(12, "A")]), Some(0));
        assert_eq!(left_out_of_a_thread_nodes("A", &[glyph_piece(11, "A"), glyph_piece(12, "a")]), Some(1));
    }

    #[test]
    fn copies_of_a_word_with_different_cluster_marks_are_distinct() {
        // Neither marked x has a precomposed glyph in the bundled face: both layout clusters
        // contain a base glyph followed by a combining mark.
        let marked = glyph_piece(13, "x\u{301}");
        let NodeKind::Text(t) = &marked[0].kind else { panic!("type") };
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        assert_eq!(layout.glyphs.len(), 2);
        assert_eq!(layout.glyphs[0].byte, layout.glyphs[1].byte);
        assert_eq!(left_out_of_a_thread_nodes("x", &[marked.clone(), glyph_piece(14, "x\u{301}")]), Some(0));
        assert_eq!(left_out_of_a_thread_nodes("x", &[marked, glyph_piece(15, "x\u{300}")]), Some(1));
    }

    /// A rejected spelling can scan a whole frame's share. Different absent words cannot each
    /// spend the entire comparison budget.
    #[test]
    fn threaded_word_search_stops_at_the_work_budget() {
        let at = At { piece: 0, byte: 0, len: 3, start: None, look: None, glyph_positions: vec![] };
        let mut words = vec![("one".to_owned(), at.clone()), ("two".to_owned(), at)];
        let mut budget = 8;
        assert!(Takes::default().take(&mut words, "xxxxx", &mut budget).is_none());
        assert_eq!(words.len(), 2);
    }

    #[test]
    fn threaded_story_flow_stops_before_the_layout_budget_runs_out() {
        let r = Rect::new(0.0, 0.0, 200.0, 30.0);
        let frame = |id, s| {
            let mut node = text(id, s);
            let NodeKind::Text(t) = &mut node.kind else { panic!("type") };
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(r) };
            Content::Made(Box::new(node), Some(r), false)
        };
        let infos: Vec<_> = (0..2).map(|frame| slot_info(Some(0), frame)).collect();
        let content = [frame(1, "ONE TWO"), frame(2, "")];
        let mut budget = 1;
        let shares = threaded_shares(&infos, &content, &mut budget, false);
        assert!(shares.known.is_empty());
        assert_eq!(shares.unknown, [0, 1].into_iter().collect());
        // A large story must not discard another eligible, affordable story's share.
        let mut infos = infos;
        infos.extend((0..2).map(|frame| slot_info(Some(1), frame)));
        let content = [frame(1, "ONE TWO"), frame(2, ""), frame(3, "X"), frame(4, "")];
        let mut budget = 4;
        let shares = threaded_shares(&infos, &content, &mut budget, false);
        assert_eq!(shares.unknown, [0, 1].into_iter().collect());
        assert_eq!(shares.known.len(), 2);
        assert_eq!(shares.known.get(&2).map(String::as_str), Some("X"));
        assert_eq!(shares.known.get(&3).map(String::as_str), Some(""));
    }

    /// Copies of a word spaced otherwise are two: "TWO" twice where it starts, as big, one with its
    /// letters tracked apart, is two copies, and the frame showing it once leaves one out.
    #[test]
    fn copies_of_a_word_spaced_otherwise_are_two() {
        // GUARDS: a word's look was its glyphs' ems alone, so a copy tracked wider at the same start
        // was the same copy, and the note wasn't given.
        let tracked = |id, tracking| {
            let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
            t.runs = vec![TextRun::new("TWO", CharStyle { size: 12.0, tracking, ..CharStyle::default() })];
            t.xf = Affine::translate((20.0, 50.0));
            vec![Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))]
        };
        let (plain, wide) = (tracked(11, 0.0), tracked(12, 200.0));
        assert!((starts_at(&plain, 0) - starts_at(&wide, 0)).hypot() < SAME_PLACE, "the two \"TWO\"s start in one cell");
        assert!(starts_at(&wide, 2).x - starts_at(&plain, 2).x > 1.0, "the wide one's \"O\" is further along");
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[plain.clone(), tracked(13, 0.0)]), Some(0));
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[plain, wide]), Some(1));
    }

    /// Copies of a word on a curve, each glyph turned along it, are one where drawn the same way: two
    /// "TWO"s on one arc are one copy.
    #[test]
    fn copies_of_a_word_on_a_curve_are_one_where_drawn_alike() {
        // GUARDS: a word's glyphs had to be drawn alike for it to have a look, so two copies of a
        // word on a curve were two.
        let on_arc = |id: u64| {
            let r = 40.0;
            let points: Vec<Point> = (0..=40)
                .map(|k| std::f64::consts::PI * (1.0 + f64::from(k) / 40.0))
                .map(|a| Point::new(100.0 + r * a.cos(), 90.0 + r * a.sin()))
                .collect();
            let mut t = TextObject::point(Point::ZERO, "TWO", CharStyle { size: 12.0, ..CharStyle::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
            vec![Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))]
        };
        let one = on_arc(11);
        let NodeKind::Text(t) = &one[0].kind else { panic!("type") };
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let turn = |k: usize| layout.glyphs.get(k).map(|g| g.angle).expect("a glyph");
        assert!((turn(0) - turn(2)).abs() > 0.05, "the glyphs are turned along the arc: {} {}", turn(0), turn(2));
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[one, on_arc(12)]), Some(0));
    }

    /// The page's text objects that the PDF reader makes of `content`, a page's content stream in
    /// the bundled Source Sans 3 (`/F`), embedded with its own widths, so that the reader lays the
    /// type out in the same font whatever fonts are installed: 400 by 100 points.
    fn read_from_pdf(content: &str) -> Vec<Vec<Arc<Node>>> {
        let font = crate::import::tests_composite::FONT;
        let face = vectorcraft_text::FontDb::global().find_postscript("SourceSans3-Regular").expect("the bundled font");
        let widths: Vec<String> =
            (32u8..=126).map(|c| (face.advance(face.glyph_for(char::from(c))) * 1000.0 / face.units_per_em()).to_string()).collect();
        let stream = |dict: &str, data: &[u8]| {
            let mut out = format!("<< /Length {} {dict} >>\nstream\n", data.len()).into_bytes();
            out.extend_from_slice(data);
            out.extend_from_slice(b"\nendstream");
            out
        };
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 100] /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
            stream("", content.as_bytes()),
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /SourceSans3-Regular /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R \
                 /FirstChar 32 /LastChar 126 /Widths [{}] >>",
                widths.join(" ")
            )
            .into_bytes(),
            b"<< /Type /FontDescriptor /FontName /SourceSans3-Regular /Flags 32 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 \
              /Ascent 1000 /Descent -300 /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>"
                .to_vec(),
            stream("", font),
        ];
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![];
        for (k, o) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            bytes.extend(format!("{} 0 obj\n", k + 1).bytes());
            bytes.extend_from_slice(o);
            bytes.extend_from_slice(b"\nendobj\n");
        }
        let xref = bytes.len();
        bytes.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for at in offsets {
            bytes.extend(format!("{at:010} 00000 n \n").bytes());
        }
        bytes.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).bytes());
        let doc = vectorcraft_pdf::import(&bytes).expect("a PDF");
        fn texts(n: &Arc<Node>, out: &mut Vec<Vec<Arc<Node>>>) {
            if let NodeKind::Text(_) = &n.kind {
                out.push(vec![n.clone()]);
            }
            for c in n.children().into_iter().flatten() {
                texts(c, out);
            }
        }
        let mut out = vec![];
        for layer in &doc.layers {
            for c in layer.children().into_iter().flatten() {
                texts(c, &mut out);
            }
        }
        out
    }

    /// The PDF reader joins a line's shows into one piece of type, a run for each size: "ONE " at 12
    /// points then "TWO" at 12, and "ONE " at 12 then "TWO" at 6 where the other "TWO" starts, read as
    /// two such pieces, are two copies of "TWO", though both pieces start with a 12 point run.
    #[test]
    fn copies_of_a_word_the_pdf_reader_puts_in_later_runs_are_as_big_as_their_runs() {
        let big = read_from_pdf("BT /F 12 Tf 1 0 0 1 20 40 Tm (ONE TWO) Tj ET");
        let small = read_from_pdf("BT /F 12 Tf 1 0 0 1 20 40 Tm (ONE ) Tj /F 6 Tf (TWO) Tj ET");
        let sizes = |o: &[Vec<Arc<Node>>]| match o {
            [piece] => match &piece[0].kind {
                NodeKind::Text(t) => t.runs.iter().map(|r| r.style.size).collect::<Vec<_>>(),
                _ => vec![],
            },
            _ => vec![],
        };
        assert_eq!(sizes(&big).first(), sizes(&small).first(), "{:?} {:?}", sizes(&big), sizes(&small));
        assert!(sizes(&small).iter().any(|s| *s < sizes(&small)[0]), "one piece, a smaller run in it: {:?}", sizes(&small));
        assert!((starts_at(&big[0], 4) - starts_at(&small[0], 4)).hypot() < SAME_PLACE, "the two \"TWO\"s start in one cell");
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[big[0].clone(), big[0].clone()]), Some(0));
        assert_eq!(left_out_of_a_thread_nodes("ONE TWO", &[big[0].clone(), small[0].clone()]), Some(1));
    }

    /// The same word after other words in two pieces of type that start together ("A TWO", "LONG
    /// TWO") draws at two places: two copies, of which a frame showing it once leaves one out.
    #[test]
    fn a_word_after_others_in_pieces_that_start_together_is_two_copies() {
        assert_eq!(left_out_of_a_thread("A LONG TWO", &[&[("A TWO", 20.0, 50.0)], &[("LONG TWO", 20.0, 50.0)]]), Some(1));
    }

    /// The page painting a threaded frame's lines twice, every line for the fill and then every line
    /// for the stroke, is one copy of each: copies of a word where one piece of type starts take it
    /// once, whichever text objects they are in.
    #[test]
    fn a_threaded_frame_s_lines_painted_in_two_passes_take_its_words_once() {
        let line = |s, y| [(s, 20.0, y)];
        let (one, two) = (line("ONE", 30.0), line("TWO", 50.0));
        assert_eq!(left_out_of_a_thread("ONE TWO", &[&one, &two, &one, &two]), Some(0));
    }

    /// Two words of a threaded frame the page joins ("INA" for "IN A"), or a word it draws in pieces,
    /// are found in the frame's text run together, as made type outside threads finds them, in
    /// whatever order the page gives them.
    #[test]
    fn a_threaded_frame_s_words_the_page_joins_or_breaks_are_found_in_any_order() {
        assert_eq!(left_out_of_a_thread("IN A FINAL", &[&[("INA FINAL", 20.0, 50.0)]]), Some(0));
        assert_eq!(left_out_of_a_thread("FINAL IN A", &[&[("FINAL INA", 20.0, 50.0)]]), Some(0));
        assert_eq!(left_out_of_a_thread("ON NO", &[&[("N", 20.0, 50.0), ("O", 30.0, 50.0), ("ON", 40.0, 50.0)]]), Some(0));
        assert_eq!(left_out_of_a_thread("THIS IS SO", &[&[("S", 20.0, 30.0), ("O", 30.0, 30.0)], &[("THIS IS", 20.0, 50.0)]]), Some(0));
    }

    /// The object's own path frames turned area type where the path is on the page: the frame is
    /// kept in the type's turned space.
    #[test]
    fn an_object_s_path_frames_turned_area_type_where_the_path_is() {
        // GUARDS: the path replaced the frame as it is on the page, and the type's turn then turned
        // it a second time.
        let mut node = text(1, "Turned");
        let NodeKind::Text(t) = &mut node.kind else { panic!("type") };
        t.xf = Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
        t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)) };
        let on_page = craft_geom::shapes::rectangle(Rect::new(50.0, 20.0, 150.0, 220.0));
        let info = SlotInfo { id: NodeId(1), art_path: Some(on_page.clone()), ..slot_info(Some(0), 0) };
        let mut region = None;
        frame_text_from_art(&info, &mut node, &mut region);
        let NodeKind::Text(t) = &node.kind else { panic!("type") };
        let (drawn, want) = (t.bounds().unwrap(), on_page.bounds().unwrap());
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(near(drawn.x0, want.x0) && near(drawn.y0, want.y0) && near(drawn.x1, want.x1) && near(drawn.y1, want.y1), "{drawn:?} {want:?}");
        assert_eq!(region, Some(want));
    }
    fn words_drawn(o: &[Arc<Node>]) -> Vec<(String, LineBox)> {
        positioned_line_words(o, |_, _, _, _| {})
    }

    /// A made text object takes words of a piece only where they follow one another, are written
    /// as it shows them, are still left, no other text object took them there, and are drawn about
    /// where it draws.
    #[test]
    fn made_type_takes_the_words_the_page_draws_where_it_draws() {
        let level = |r: Rect| (Affine::IDENTITY, r);
        let word = |w: &str, x: f64| (w.to_string(), level(Rect::new(x, 0.0, x + 20.0, 14.0)));
        let page = [word("DOWN", 0.0), word("TO", 100.0), word("GO", 125.0), word("20", 300.0)];
        // The words left, and which of the page's words a text object took.
        let all = || (vec!["down".to_string(), "to".to_string(), "go".to_string(), "20".to_string()], vec![false; 4]);
        let take = |(left, claimed): &mut (Vec<String>, Vec<bool>), written: &[&str], x0: f64, x1: f64| {
            let written: Vec<String> = written.iter().map(|w| w.to_string()).collect();
            take_words_drawn_at(&page, claimed, left, &written, level(Rect::new(x0, 0.0, x1, 14.0)), &|_, _| true)
        };
        let mut state = all();
        assert!(take(&mut state, &["TO", "GO"], 100.0, 145.0));
        assert_eq!(state, (vec!["down".to_string(), "20".to_string()], vec![false, true, true, false]));
        // Taken once: a copy stacked on it finds them gone.
        assert!(!take(&mut state, &["TO", "GO"], 100.0, 145.0));
        // Drawn elsewhere along the piece, written another way, not next to each other, part of a word.
        for (written, x0, x1) in [
            (&["20"][..], 0.0, 20.0),
            (&["Down"][..], 0.0, 20.0),
            (&["DOWN!"][..], 0.0, 20.0),
            (&["DOWN", "GO"][..], 0.0, 145.0),
            (&["DOW"][..], 0.0, 15.0),
        ] {
            let mut state = all();
            assert!(!take(&mut state, written, x0, x1), "{written:?}");
            assert_eq!(state, all());
        }
        // A ligature the page names by a character Unicode gives the letters of is those letters:
        // "Of\u{FB01}ce" is "Office", its piece taken from those left, but not "Offce" or "Ofce". One
        // named by a private-use character draws letters nobody knows: "Qual\u{E028}y" is neither
        // "Quality" nor "Qualify", which have the same letters round it, and its pieces stay left.
        // Only made type with that character itself is that word.
        let lig_page = [word("Of\u{FB01}ce", 0.0), word("Qual\u{E028}y", 100.0), word("here", 200.0)];
        let lig = || (["of\u{FB01}ce", "qual", "y", "here"].map(String::from).to_vec(), vec![false; 3]);
        for (written, x0, taken) in [
            ("Office", 0.0, true),
            ("Offce", 0.0, false),
            ("Ofce", 0.0, false),
            ("Of\u{FB01}ce", 0.0, true),
            ("Quality", 100.0, false),
            ("Qualify", 100.0, false),
            ("Qualy", 100.0, false),
            ("Qual\u{E028}y", 100.0, true),
        ] {
            let (mut left, mut claimed) = lig();
            let w = [written.to_string()];
            let made = level(Rect::new(x0, 0.0, x0 + 20.0, 14.0));
            assert_eq!(take_words_drawn_at(&lig_page, &mut claimed, &mut left, &w, made, &|_, _| true), taken, "{written}");
            let pieces = if x0 == 0.0 { 1 } else { 2 };
            assert_eq!(left.len(), if taken { 4 - pieces } else { 4 }, "{written}");
        }
        // A word in a box many times its size isn't the word.
        assert!(!take(&mut all(), &["20"], 0.0, 320.0));
        // Nor is a word whose line runs another way, where it draws: a quarter turn, upside down, or
        // turned a few degrees.
        for turned in [std::f64::consts::FRAC_PI_2, std::f64::consts::PI, 5f64.to_radians()] {
            let (mut left, mut claimed) = all();
            let twenty = ["20".to_string()];
            let made = (Affine::rotate_about(turned, super::Point::new(310.0, 7.0)), Rect::new(300.0, 0.0, 320.0, 14.0));
            assert!(!take_words_drawn_at(&page, &mut claimed, &mut left, &twenty, made, &|_, _| true), "{turned}");
        }
        // A line "A … A … B" with two "A"s stacked on the first: the second finds the first's place
        // taken, and doesn't take the other "A" from where the page draws it.
        let page = [word("A", 0.0), word("A", 100.0), word("B", 200.0)];
        let (mut left, mut claimed) = (vec!["a".to_string(), "a".to_string(), "b".to_string()], vec![false; 3]);
        let a = ["A".to_string()];
        assert!(take_words_drawn_at(&page, &mut claimed, &mut left, &a, level(Rect::new(0.0, 0.0, 20.0, 14.0)), &|_, _| true));
        assert!(!take_words_drawn_at(&page, &mut claimed, &mut left, &a, level(Rect::new(0.0, 0.0, 20.0, 14.0)), &|_, _| true));
        assert_eq!((left, claimed), (vec!["a".to_string(), "b".to_string()], vec![true, false, false]));
        // A line "20 24 28" and a made "20" over "24" stacked on its start: the made type doesn't
        // draw the "24" where the page does, though it covers half of where the two draw. Set along
        // the line, it does. On a line turned an eighth or a few degrees either way too: the boxes
        // are compared square to the line, where they don't grow along it.
        let stacked = ["20".to_string(), "24".to_string()];
        for degrees in [0.0, 45.0, -5.0, 3.0] {
            let xf = Affine::rotate(f64::to_radians(degrees));
            let at = |w: &str, x: f64| (w.to_string(), (xf, Rect::new(x, 0.0, x + 14.0, 17.5)));
            let page = [at("20", 20.0), at("24", 42.0), at("28", 100.0)];
            let (mut left, mut claimed) = (vec!["20".to_string(), "24".to_string(), "28".to_string()], vec![false; 3]);
            assert!(
                !take_words_drawn_at(&page, &mut claimed, &mut left, &stacked, (xf, Rect::new(20.0, 0.0, 34.0, 31.5)), &|_, _| true),
                "{degrees}"
            );
            // The same type placed by its own transform, its box at its origin, is the same place.
            let (mut left2, mut claimed2) = (left.clone(), claimed.clone());
            let own = (xf * Affine::translate((20.0, 0.0)), Rect::new(0.0, 0.0, 36.0, 17.5));
            assert!(take_words_drawn_at(&page, &mut claimed2, &mut left2, &stacked, own, &|_, _| true), "{degrees}");
            assert!(take_words_drawn_at(&page, &mut claimed, &mut left, &stacked, (xf, Rect::new(20.0, 0.0, 56.0, 17.5)), &|_, _| true), "{degrees}");
            // Narrow words close together, which boxes square to the page would let stacked type take.
            let at = |w: &str, x: f64| (w.to_string(), (xf, Rect::new(x, 0.0, x + 2.0, 10.0)));
            let page = [at("20", 0.0), at("24", 2.1), at("28", 20.0)];
            let (mut left, mut claimed) = (vec!["20".to_string(), "24".to_string(), "28".to_string()], vec![false; 3]);
            assert!(!take_words_drawn_at(&page, &mut claimed, &mut left, &stacked, (xf, Rect::new(0.0, 0.0, 2.0, 20.0)), &|_, _| true), "{degrees}");
            assert_eq!(left.len(), 3);
        }
        // Nor does it draw a "24" set a point past its end: strokes reach round it across its line,
        // not along it.
        let page = [
            ("20".to_string(), level(Rect::new(20.0, 0.0, 28.0, 10.0))),
            ("24".to_string(), level(Rect::new(29.0, 0.0, 37.0, 10.0))),
            ("28".to_string(), level(Rect::new(100.0, 0.0, 108.0, 10.0))),
        ];
        let (mut left, mut claimed) = (vec!["20".to_string(), "24".to_string(), "28".to_string()], vec![false; 3]);
        assert!(!take_words_drawn_at(&page, &mut claimed, &mut left, &stacked, level(Rect::new(20.0, 0.0, 28.0, 20.0)), &|_, _| true));
        assert!(take_words_drawn_at(&page, &mut claimed, &mut left, &stacked, level(Rect::new(20.0, 0.0, 37.0, 10.0)), &|_, _| true));
    }

    /// The line pass looks only at the page's objects that a loose made type reaches and that are
    /// set in their own font, and counts what it does for each against its budget before doing it:
    /// an object far from all made type costs nothing; a line made type would take is left as it is
    /// when laying it out is past the budget, or when its font isn't there; and an object the budget
    /// can't cover doesn't stop a later one from being looked at.
    #[test]
    fn the_line_pass_looks_at_objects_made_type_reaches_within_its_budget() {
        let laid = |family: &str, at: Point, s: &str| {
            let style = CharStyle { font_family: family.into(), font_style: "Regular".into(), size: 14.0, ..CharStyle::default() };
            let mut t = TextObject::point(at, s, style);
            t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
            t
        };
        let node = |id: u64, t: TextObject| Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))));
        // A line "AB … CD" the page draws as one piece, with `gap` spaces in it, and two made text
        // objects, "AB" and "CD", where the page draws each word. Before it: an object of many
        // one-letter pieces far from all made type, and with `big`, a long line where the made type
        // lies that it doesn't take (words are left).
        let case = |family: &str, gap: usize, big: bool, filler: usize| {
            let at = Point::new(100.0, 100.0);
            let line = node(1, laid(family, at, &format!("AB{}CD", " ".repeat(gap))));
            let cd = words_drawn(std::slice::from_ref(&line)).into_iter().find(|(w, _)| w == "CD").map(|(_, (_, r))| r.x0);
            let made = |id: u64, at: Point, s: &str| {
                let n = Node::new(NodeId(id), NodeKind::Text(Box::new(laid(family, at, s))));
                let region = n.visual_bounds();
                Content::Made(Box::new(n), region, false)
            };
            let mut content = vec![made(2, at, "AB"), made(3, Point::new(100.0 + cd?, 100.0), "CD")];
            content.resize_with(content.len() + filler, || Content::Empty);
            // The same number of pieces either way.
            let far: Vec<Arc<Node>> =
                (0..if big { 998 } else { 999 }).map(|i| node(10 + i, laid(family, Point::new(5000.0, 5000.0 + 20.0 * i as f64), "x"))).collect();
            let long = node(5, laid(family, at, &format!("AB CD{}", " zz".repeat(1000))));
            let shown = if big { vec![far, vec![long], vec![line]] } else { vec![far, vec![line]] };
            compare_page_type(&mut content, &mut vec![], &shown, Some(&[])).map(|r| r.left_out)
        };
        // The 1000 pieces (999 far and the line, or 998 and the long line) with every slot are
        // counted at the start; filler slots leave 5000 steps of the budget for the line pass. Looked
        // at, the far object would cost 4995 of them (a step to lay out each piece, and for each of
        // the two made text objects, one to compare its word with each word and one to look for it
        // among the words left), and the line 32, more than the 5 that would be left.
        let pieces = 1000;
        let filler = MAX_PAIRS / pieces - 5 - 2;
        let sans = "Source Sans 3";
        // The line is the made type's (the far object is left out either way), within the budget or
        // not, so long as looking at the far object isn't counted.
        assert_eq!(case(sans, 20, false, 0), Some(1));
        assert_eq!(case(sans, 20, false, filler), Some(1), "the far object was looked at");
        // A line of more characters than the budget has steps left isn't laid out, though the made
        // type takes it with the full budget.
        assert_eq!(case(sans, 5000, false, 0), Some(1));
        assert_eq!(case(sans, 5000, false, filler), Some(2), "laying out the line wasn't counted");
        // The long line costs more than the budget left, and the line after it is still the made
        // type's.
        assert_eq!(case(sans, 20, true, 0), Some(2));
        assert_eq!(case(sans, 20, true, filler), Some(2), "the pass stopped at the long line");
        // Set in a font that isn't installed, the line isn't looked at: where the page draws its
        // words would be where the fallback font draws them.
        assert_eq!(case("No Such Font Family", 20, false, 0), Some(2), "a line in a missing font was looked at");
    }

    /// Both pieces have a gap too wide for either word to hold the piece.
    /// The line pass must account for both and commit neither on a partial match.
    #[test]
    fn line_words_cover_each_piece_of_the_page_object() {
        let node = |id, at, s: &str| {
            let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 14.0, ..Default::default() };
            let mut t = TextObject::point(at, s, style);
            t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
            Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
        };
        let shown = [vec![
            Arc::new(node(1, Point::new(10.0, 100.0), "ONE                    TWO")),
            Arc::new(node(2, Point::new(300.0, 100.0), "THREE                    FOUR")),
        ]];
        let mut made: Vec<_> = words_drawn(&shown[0])
            .into_iter()
            .enumerate()
            .map(|(i, (word, (xf, r)))| {
                let n = node(10 + i as u64, xf * Point::new(r.x0, 0.0), &word);
                let bounds = n.visual_bounds();
                Content::Made(Box::new(n), bounds, false)
            })
            .collect();
        assert_eq!(made.len(), 4);
        let seen = |made: &[Content]| made.iter().filter(|c| matches!(c, Content::Made(_, _, true))).count();
        let partial = see_page_type(&mut made[..3], &[], &shown, Some(&[]));
        assert_eq!(partial.left_out, 1);
        assert_eq!(seen(&made), 0, "a partial match marked made type as seen");
        let all = see_page_type(&mut made, &[], &shown, Some(&[]));
        assert_eq!(all.left_out, 0);
        assert_eq!(seen(&made), 4);
    }

    /// Made type with a private-use character, which a page names a ligature glyph by, set along a
    /// page line drawn with the same character takes its words there: the word is whole on both
    /// sides, not split at the character on the made side only.
    #[test]
    fn made_type_with_a_private_use_character_takes_its_words_along_a_page_line() {
        let db = vectorcraft_text::FontDb::global();
        let laid = |at: Point, s: &str| {
            let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 14.0, ..CharStyle::default() };
            let mut t = TextObject::point(at, s, style);
            t.cached_bounds = Some(vectorcraft_text::layout(db, &t).bounds);
            t
        };
        let at = Point::new(100.0, 100.0);
        let line = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(laid(at, &format!("Top{}Qual\u{E028}y", " ".repeat(20)))))));
        let shown = [vec![line]];
        let words = words_drawn(&shown[0]);
        let [(top, (_, top_box)), (word, (_, word_box))] = words.as_slice() else { panic!("two positioned words: {words:?}") };
        assert_eq!((top.as_str(), word.as_str()), ("Top", "Qual\u{E028}y"));
        let made = |id, x: f64, s: &str| {
            let n = Node::new(NodeId(id), NodeKind::Text(Box::new(laid(Point::new(at.x + x, at.y), s))));
            let region = n.visual_bounds();
            Content::Made(Box::new(n), region, false)
        };
        let mut content = [made(2, top_box.x0, "Top"), made(3, word_box.x0, "Qual\u{E028}y")];
        assert_eq!(compare_page_type(&mut content, &mut vec![], &shown, Some(&[])).map(|r| r.left_out), Some(0), "the page's line keeps a loss note");
        assert_eq!(content.each_ref().map(|c| matches!(c, Content::Made(_, _, true))), [true; 2]);
    }

    /// The same private-use character in two fonts may be two different glyphs: made type that
    /// writes the page's word with it, drawn where the page draws the word but in another font,
    /// doesn't take it, and the page's line keeps its loss note. In the page's font it does.
    #[test]
    fn a_private_use_character_in_another_font_is_not_the_page_s_word() {
        // GUARDS: the line pass compared private-use characters by code point only, so made type
        // in another font took a page word whose glyph it may not draw.
        let db = vectorcraft_text::FontDb::global();
        let laid = |family: &str, at: Point, s: &str| {
            let style = CharStyle { font_family: family.into(), font_style: "Regular".into(), size: 14.0, ..CharStyle::default() };
            let mut t = TextObject::point(at, s, style);
            t.cached_bounds = Some(vectorcraft_text::layout(db, &t).bounds);
            t
        };
        let (sans, serif) = ("Source Sans 3", "Source Serif 4");
        let at = Point::new(100.0, 100.0);
        let line = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(laid(sans, at, &format!("Top{}Qual\u{E028}y", " ".repeat(20)))))));
        let shown = [vec![line]];
        let words = words_drawn(&shown[0]);
        let [(_, (_, top_box)), (_, (_, word_box))] = words.as_slice() else { panic!("two positioned words: {words:?}") };
        let made = |id, family: &str, x: f64, s: &str| {
            let n = Node::new(NodeId(id), NodeKind::Text(Box::new(laid(family, Point::new(at.x + x, at.y), s))));
            let region = n.visual_bounds();
            Content::Made(Box::new(n), region, false)
        };
        for (family, left_out) in [(serif, 1), (sans, 0)] {
            let mut content = [made(2, sans, top_box.x0, "Top"), made(3, family, word_box.x0, "Qual\u{E028}y")];
            let compared = compare_page_type(&mut content, &mut vec![], &shown, Some(&[])).map(|r| r.left_out);
            assert_eq!(compared, Some(left_out), "made word in {family}");
        }
    }

    /// Taking a run of the page's words looks for each piece of them among the words left, and a
    /// word with private-use characters in it is that many pieces: the line pass counts them
    /// against its budget before it runs. A line of two such words, each of more pieces than half
    /// the square root of the budget, is left as it is, though made type draws each word where the
    /// page does; the same line of short words is the made type's.
    #[test]
    fn the_line_pass_counts_each_piece_of_a_word_against_its_budget() {
        let db = vectorcraft_text::FontDb::global();
        let laid = |at: Point, s: &str| {
            let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 14.0, ..CharStyle::default() };
            let mut t = TextObject::point(at, s, style);
            t.cached_bounds = Some(vectorcraft_text::layout(db, &t).bounds);
            t
        };
        let at = Point::new(100.0, 100.0);
        // Each made word's pieces looked for among the 2n left: 4n² steps, past the budget.
        let past = (MAX_PAIRS as f64).sqrt() as usize / 2 + 100;
        for (pieces, left) in [(3, Some(0)), (past, Some(1))] {
            let word = vec!["a"; pieces].join("\u{E000}");
            let line = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(laid(at, &format!("{word}{}{word}", " ".repeat(20)))))));
            let shown = [vec![line]];
            let words = words_drawn(&shown[0]);
            let [(_, (_, first)), (_, (_, second))] = words.as_slice() else { panic!("two positioned words") };
            let made = |id, x: f64| {
                let n = Node::new(NodeId(id), NodeKind::Text(Box::new(laid(Point::new(at.x + x, at.y), &word))));
                let region = n.visual_bounds();
                Content::Made(Box::new(n), region, false)
            };
            let mut content = [made(2, first.x0), made(3, second.x0)];
            assert_eq!(compare_page_type(&mut content, &mut vec![], &shown, Some(&[])).map(|r| r.left_out), left, "{pieces} pieces a word");
        }
    }

    #[test]
    fn the_line_pass_requires_each_nonempty_page_run_to_have_its_own_font() {
        use vectorcraft_doc::{FILE_FONT_MIME, FileFont, FileFonts, ImageBlob, TextRun};
        use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font, layout};

        const CARRIED: &str = "Carried Page Line Regression";
        const MISSING: &str = "Missing Page Line Regression";
        const SANS: &str = "Source Sans 3";
        let db = vectorcraft_text::FontDb::global();
        let glyphs = ['A', 'B', ' '].map(|ch| FileGlyph {
            ch,
            outline: if ch == ' ' {
                craft_geom::BezPath::new()
            } else {
                craft_geom::shapes::rectangle(Rect::new(40.0, 0.0, 550.0, 700.0)).to_bezpath()
            },
            advance: if ch == ' ' { 320.0 } else { 600.0 },
        });
        let info = FileFontInfo { family: CARRIED.into(), style: "Regular".into(), ..Default::default() };
        let font = ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &glyphs).unwrap());
        let carried = FileFont { family: CARRIED.into(), style: "Regular".into(), key: "carried".into() };
        let missing = FileFont { family: MISSING.into(), style: "Regular".into(), key: "unbound".into() };
        let style = |family: &str| CharStyle { font_family: family.into(), font_style: "Regular".into(), size: 14.0, ..Default::default() };
        let node = |id, t| Node::new(NodeId(id), NodeKind::Text(Box::new(t)));
        let at = Point::new(100.0, 100.0);
        let cases = [
            (CARRIED, MISSING, vec![carried.clone()], 1, 1),
            (CARRIED, MISSING, vec![carried.clone(), missing], 1, 1),
            (CARRIED, CARRIED, vec![carried.clone()], 2, 0),
            (CARRIED, SANS, vec![carried], 1, 0),
            (SANS, SANS, vec![], 0, 0),
            (MISSING, MISSING, vec![], 0, 1),
        ];
        for (first, second, refs, bound, left) in cases {
            let mut page = TextObject::point(at, "A", style(first));
            page.runs.push(TextRun::new(format!("{}B", " ".repeat(20)), style(second)));
            // An unused empty run doesn't require an available font.
            page.runs.push(TextRun::new("", style(MISSING)));
            if !refs.is_empty() {
                page.file_fonts = Some(Box::new(FileFonts::new(refs, &page.plain_text())));
                db.bind_file_fonts(&mut page, |key| (key == "carried").then_some(&font));
            }
            assert_eq!(db.file_faces(&page).iter().flatten().count(), bound, "{first} / {second}");
            page.cached_bounds = Some(layout(db, &page).bounds);
            let shown = [vec![Arc::new(node(1, page))]];
            let glyph_words = words_drawn(&shown[0]);
            let [(a, (_, a_box)), (b, (_, b_box))] = glyph_words.as_slice() else { panic!("two positioned words: {glyph_words:?}") };
            assert_eq!((a.as_str(), b.as_str()), ("A", "B"));
            assert!(b_box.x0 > a_box.x1 + 30.0, "the words are far enough apart to need the line pass");
            let mut content = [("A", a_box.x0), ("B", b_box.x0)].map(|(word, x)| {
                let mut t = TextObject::point(Point::new(at.x + x, at.y), word, style(SANS));
                t.cached_bounds = Some(layout(db, &t).bounds);
                let n = node(if word == "A" { 2 } else { 3 }, t);
                let region = n.visual_bounds();
                Content::Made(Box::new(n), region, false)
            });
            assert_eq!(
                compare_page_type(&mut content, &mut vec![], &shown, Some(&[])).map(|r| r.left_out),
                Some(left),
                "{first} / {second}, {bound} bound"
            );
            assert_eq!(content.each_ref().map(|c| matches!(c, Content::Made(_, _, true))), [left == 0; 2]);
        }
    }

    #[test]
    fn a_made_object_must_lay_out_on_one_line_to_take_page_words() {
        let at = Point::ZERO;
        let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 14.0, ..CharStyle::default() };
        let db = vectorcraft_text::FontDb::global();
        let page = Arc::new(text(1, &format!("A LONG{}Z", " ".repeat(30))));
        let shown = [vec![page]];
        let words = words_drawn(&shown[0]);
        let [(_, (xf, a)), (_, (_, long)), (_, (_, z))] = words.as_slice() else { panic!("three positioned words: {words:?}") };
        let mut area = TextObject::point(at, "A    LONG", style.clone());
        area.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 38.0, 100.0)) };
        let stacked = TextObject::point(at, "A\nLONG", style.clone());
        for text in [stacked, area] {
            let laid = vectorcraft_text::layout(db, &text);
            assert_eq!(laid.lines.len(), 2);
            assert!(!laid.overflow);
            assert!(single_line_box(&text).is_none(), "the aggregate box hides the change in baseline");
        }
        let level = TextObject::point(at, "A LONG", style);
        let laid = vectorcraft_text::layout(db, &level);
        assert_eq!(laid.lines.len(), 1);
        assert_eq!(single_line_box(&level).map(|(r, _)| r), Some(laid.bounds));
        let combined = a.union(*long);
        let aggregate = Rect::new(combined.x0, combined.y0, combined.x1, combined.y1 + 7.0);
        let mut left = object_words(&shown[0]);
        let mut claimed = [false; 3];
        assert!(take_words_drawn_at(&words, &mut claimed, &mut left, &["A".into(), "LONG".into()], (*xf, aggregate), &|_, _| true));
        assert_eq!(left, ["z"], "the aggregate box alone would claim the horizontal words");

        let node = |id, mut t: TextObject, bounds: Rect| {
            t.xf = *xf * t.xf;
            t.cached_bounds = Some(bounds);
            let region = t.xf.transform_rect_bbox(bounds);
            let n = Node::new(NodeId(id), NodeKind::Text(Box::new(t)));
            Content::Made(Box::new(n), Some(region), false)
        };
        let stacked = TextObject::point(at, "A\nLONG", level.runs[0].style.clone());
        let trailing = TextObject::point(Point::new(z.x0, 0.0), "Z", level.runs[0].style.clone());
        let trailing_box = vectorcraft_text::layout(db, &trailing).bounds;
        let mut content = [node(2, stacked, aggregate), node(3, trailing, trailing_box)];
        assert_eq!(
            compare_page_type(&mut content, &mut vec![], &shown, Some(&[])).map(|r| r.left_out),
            Some(1),
            "the page's unmatched line must remain visible to the loss check"
        );
        assert_eq!(content.each_ref().map(|c| matches!(c, Content::Made(_, _, true))), [false; 2]);
    }

    /// The object's own path carries stretched type on a path where the path is on the page: it is
    /// kept in the type's own space, and the region reaches as far off it as the stretched type.
    #[test]
    fn an_object_s_path_carries_stretched_type_where_the_path_is() {
        // GUARDS: the path replaced the type's own as it is on the page, and the type's stretch then
        // stretched it a second time.
        let mut node = text(1, "Stretched");
        let NodeKind::Text(t) = &mut node.kind else { panic!("type") };
        let size = t.runs[0].style.size;
        t.xf = Affine::new([0.5, 0.0, 0.0, 2.0, 0.0, 0.0]);
        let line =
            |x0: f64, x1: f64| craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(x0, 20.0), Point::new(x1, 60.0)], false));
        t.kind = TextKind::OnPath { path: line(0.0, 10.0), start: 0.0, end: None };
        let on_page = line(50.0, 150.0);
        let info = SlotInfo { id: NodeId(1), art_path: Some(on_page.clone()), ..slot_info(Some(0), 0) };
        let mut region = None;
        frame_text_from_art(&info, &mut node, &mut region);
        let NodeKind::Text(t) = &node.kind else { panic!("type") };
        let (drawn, want) = (t.bounds().unwrap(), on_page.bounds().unwrap());
        let near = |a: Rect, b: Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|v| v.abs() < 1e-6);
        assert!(near(drawn, want), "{drawn:?} {want:?}");
        let reach = size * 1.5 * 2.0;
        assert!(near(region.unwrap(), want.inflate(reach, reach)), "{region:?}");
    }
}
