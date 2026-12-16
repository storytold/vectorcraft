use super::layers::closed_where_ends_meet;
use super::slots::{
    Content, MAX_PAIRS, OUTLINE_REACH, PAGE_TYPE_LEFT_OUT, PAGE_TYPE_UNCHECKED, SlotInfo, assign, covered, extent, join_pieces, letters, matched_box,
    region_boxes, same_type, word_pieces, words,
};
use super::{Affine, Arc, Node, NodeId, NodeKind, Point, Rect, Story, TextKind};

/// A slot's type made from the file's text document, and roughly where it lies on the document.
pub(super) type Made = (Box<Node>, Option<Rect>);

/// Match page objects to the nearest slot that `open` (the slots whose type wasn't made) has and
/// whose story describes them, including hidden slots.
fn match_page_objects(infos: &[SlotInfo], lines: &[Option<Vec<(String, Point)>>], open: &[bool], shown: &[Vec<Arc<Node>>]) -> Vec<Option<usize>> {
    let mut pairs: Vec<(f64, usize, usize)> = vec![];
    for (k, _) in infos.iter().enumerate() {
        if !open.get(k).copied().unwrap_or(false) {
            continue;
        }
        let Some(l) = lines.get(k).and_then(Option::as_ref) else { continue };
        for (j, object) in shown.iter().enumerate() {
            if let Some(d) = object.iter().filter_map(|n| same_type(n, l)).min_by(f64::total_cmp) {
                pairs.push((d, k, j));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut owner = vec![None; shown.len()];
    for (_, k, j) in pairs {
        if let Some(o) = owner.get_mut(j).filter(|o| o.is_none()) {
            *o = Some(k);
        }
    }
    owner
}

fn frame_text_from_art(info: &SlotInfo, node: &mut Node, region: &mut Option<Rect>) {
    if let (Some(path), NodeKind::Text(text)) = (&info.art_path, &mut node.kind) {
        let size = text.runs.iter().map(|r| r.style.size).fold(0.0, f64::max);
        match &mut text.kind {
            TextKind::Area { frame } => {
                // The object's path is on the page; turned area type keeps its frame in its own
                // (turned) space.
                *frame = path.transformed(text.xf.inverse());
                *region = path.bounds();
            }
            TextKind::OnPath { path: on, .. } => {
                *on = closed_where_ends_meet(path.clone());
                *region = path.bounds().map(|r| r.inflate(size * 1.5, size * 1.5));
            }
            TextKind::Point => {}
        }
    }
}

/// Each of `infos`' slots' type made from the file's text document, once: `None` where the text
/// document can't make it (no story, a frame of a kind it doesn't read, mirrored type, no text).
pub(super) fn make_slots(
    infos: &[SlotInfo],
    stories: &[Option<Arc<Story>>],
    template: Option<(f64, f64)>,
    to_doc: Affine,
    warn: &mut Vec<String>,
) -> Vec<Option<Made>> {
    let (mut taller, mut deeper, mut tabs_left_out, mut kinsoku_left_out, mut mojikumi_left_out) = (0, 0, false, false, false);
    let made = infos
        .iter()
        .enumerate()
        .map(|(k, info)| {
            let t = template?;
            let story = stories.get(k)?.as_ref()?;
            let node = story.node(NodeId(0), info.frame, t, to_doc)?;
            tabs_left_out |= story.tabs_left_out();
            kinsoku_left_out |= story.kinsoku_sets_left_out();
            mojikumi_left_out |= story.mojikumi_sets_left_out();
            let (mut node, region) = placed(info, story, node, t, to_doc);
            if let NodeKind::Text(text) = &mut node.kind
                && story.fit_first_line(text)
            {
                taller += 1;
            }
            if let NodeKind::Text(text) = &mut node.kind
                && story.fit_last_lines(text)
            {
                deeper += 1;
            }
            Some((Box::new(node), region))
        })
        .collect();
    if taller > 0 {
        warn.push(format!(
            "area type in frames too short for a line of the font it shows in got taller frames ({taller}): their type wouldn't show otherwise"
        ));
    }
    if deeper > 0 {
        warn.push(format!(
            "area type whose last lines the file sets in frames too short for them here got taller frames ({deeper}): those lines wouldn't show otherwise"
        ));
    }
    if tabs_left_out {
        warn.push(crate::import::ate::TABS_LEFT_OUT.into());
    }
    if kinsoku_left_out {
        warn.push(crate::import::ate::KINSOKU_SETS_LEFT_OUT.into());
    }
    if mojikumi_left_out {
        warn.push(crate::import::ate::MOJIKUMI_SETS_LEFT_OUT.into());
    }
    made
}

/// The empty text object a slot of a blank story in an area frame or on a path comes in as, placed
/// as [`make_slots`] places made type: its frame or path, the object's own where it has one
/// ([`Story::blank_frame_node`]). `None` for any other slot.
pub(super) fn blank_frame(info: &SlotInfo, story: &Story, template: (f64, f64), to_doc: Affine) -> Option<Made> {
    let node = story.blank_frame_node(NodeId(0), info.frame, template, to_doc)?;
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
    (node, region)
}

/// Does the file's text document make the type of every slot that shows (at least one does)? Type
/// that a look draws doesn't count: only the page has it.
pub(super) fn readable_all(infos: &[SlotInfo], made: &[Option<Made>]) -> bool {
    let counted = |i: &SlotInfo| i.shown && i.look.is_none();
    infos.iter().any(counted) && infos.iter().zip(made).all(|(i, m)| !counted(i) || m.is_some())
}

/// Each slot's made type, where its slot is (the page's type that shows isn't put anywhere, but for
/// the type of the copies that looks draw, see [`fill_look_slots`]). Shown made type with none of
/// the page's type where it draws is weighed against the page (see `prune_unseen`); the page's type
/// that no made type takes, shown or not, is left out with a note in `warn`. Slots that don't show
/// and whose type isn't made take the page's type that doesn't show (`pages`: the page's text
/// objects that show and that don't), by painting order.
pub(super) fn made_only(
    infos: &[SlotInfo],
    stories: &[Option<Arc<Story>>],
    made: Vec<Option<Made>>,
    pages: [&[Vec<Arc<Node>>]; 2],
    warn: &mut Vec<String>,
) -> Vec<Content> {
    let [shown, hidden] = pages;
    // Every text object that shows has made type: each is matched with the page's type where it draws.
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
                && has_made_words(o, &content, &kept, &spelled, &mut checks).unwrap_or_else(|| {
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
    match see_page_type(&mut content, &boxes, untaken) {
        Some(0) => {}
        Some(_) => warn.push(PAGE_TYPE_LEFT_OUT.into()),
        None => note_unchecked(warn),
    }
    drop_look_slots(infos, &mut content);
    fill_hidden(infos, stories, &mut content, hidden);
    content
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

/// Has made type that shows and draws where the page's text object `object` lies (where `held`
/// says, see [`covered`]) every word of it ([`spelling`], each slot's in `spelled`), in any order?
/// `None` once `checks` runs out before that is known.
fn has_made_words(object: &[Arc<Node>], content: &[Content], held: &[Option<Rect>], spelled: &[String], checks: &mut WordChecks) -> Option<bool> {
    let Some(r) = extent(object) else { return Some(true) };
    if checks.spent() {
        return None;
    }
    let near: Vec<&String> = content
        .iter()
        .zip(spelled)
        .enumerate()
        .filter(|(k, (c, _))| {
            let Content::Made(_, Some(region), _) = c else { return false };
            held.get(*k).copied().unwrap_or(Some(*region)).is_some_and(|h| !h.intersect(r).is_zero_area())
        })
        .map(|(_, (_, s))| s)
        .collect();
    for w in object_words(object) {
        let mut found = false;
        for s in &near {
            checks.spend()?;
            if s.contains(w.as_str()) {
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
fn spelling(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The text of `n`, if it is a text object.
fn plain_text(n: &Node) -> String {
    if let NodeKind::Text(t) = &n.kind { t.plain_text() } else { String::new() }
}

/// The words of a text object of the page ([`object_words`]), each with where it is ([`At`]).
fn placed_words(o: &[Arc<Node>]) -> Placed {
    o.iter()
        .flat_map(|n| {
            let (xf, size) = match &n.kind {
                NodeKind::Text(t) => (t.xf.as_coeffs(), t.runs.first().map_or(0.0, |r| r.style.size)),
                _ => ([0.0; 6], 0.0),
            };
            word_pieces(&plain_text(n)).map(spelling).filter(|w| !w.is_empty()).enumerate().map(|(k, w)| (w, (xf, size, k))).collect::<Vec<_>>()
        })
        .collect()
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
/// both. A piece only the second box (type on a path's glyphs) holds takes each of its words from
/// the made type's text once, after the pieces the first box holds have taken theirs ([`Takes`]):
/// a word the made type spells once holds one object.
/// How many of the page's text objects no made type takes, shown or not: none that holds a piece
/// of the object has its words ([`spelling`]). Past `MAX_PAIRS` comparisons nothing is marked or
/// counted (`None`).
///
/// The page can draw two text objects as one word: a word and a letter set apart from it (a swash
/// "h" after "Spirit") come out of the page as one piece, "Spirith", that neither spells. A word
/// left that is the last word of one text object holding the piece joined to the first word of
/// another that holds it and draws after it, along the first one's lines, is theirs
/// ([`joined_by_two`]).
fn see_page_type(content: &mut [Content], boxes: &[Option<[Rect; 2]>], shown: &[Vec<Arc<Node>>]) -> Option<usize> {
    let texts = |o: &[Arc<Node>]| o.iter().filter_map(|n| if let NodeKind::Text(_) = &n.kind { Some(n.clone()) } else { None }).collect::<Vec<_>>();
    // Each object's pieces of type, and the words of them (with where they are) that no made type
    // holding it has yet.
    let mut objects: Vec<(Vec<Rect>, Placed, bool)> =
        shown.iter().map(|o| (texts(o).iter().filter_map(|n| n.visual_bounds()).collect(), placed_words(o), false)).collect();
    let pieces: usize = objects.iter().map(|o| o.0.len()).sum();
    let mut budget = MAX_PAIRS.checked_sub(content.len().checked_mul(pieces)?)?;
    // The area of `r` in either box, each grown as far as strokes round type reach.
    let holds = |[a, b]: [Rect; 2], r: &Rect| {
        let [a, b] = [a, b].map(|x| x.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(*r));
        a.area() + b.area() - a.intersect(b).area() >= 0.5 * r.area().max(1e-9)
    };
    // The made type holding each object, in order: where it draws and its words.
    let mut holders: Vec<Vec<Arc<Holder>>> = vec![vec![]; objects.len()];
    let mut seen_slots = Vec::new();
    for (slot, c) in content.iter().enumerate() {
        let Content::Made(node, region, _) = c else { continue };
        // Hidden made type has no region: where it draws, shown, is its own box.
        let Some(drawn) = region.or_else(|| node.visual_bounds()) else { continue };
        let parts = region.map_or([drawn, drawn], |r| region_boxes(boxes, slot, r));
        let (spelled, holder) = match &node.kind {
            NodeKind::Text(t) => {
                let text = t.plain_text();
                let [a, b, ..] = t.xf.as_coeffs();
                // Its centre is that of where it drew before its glyphs had a box.
                let at = parts[0].center();
                (spelling(&text), Some(Arc::new((at, (a, b), word_pieces(&text).map(spelling).filter(|w| !w.is_empty()).collect()))))
            }
            _ => (String::new(), None),
        };
        // With a second box (type on a path's glyphs), what the first box holds is matched first, as
        // before, and takes its words from the made type's text without being refused; what only
        // the glyphs' box holds takes what is left ([`Takes`]).
        let two = parts[0] != parts[1];
        let mut takes = Takes::default();
        for first in [true, false].into_iter().take(if two { 2 } else { 1 }) {
            for ((rects, words, held), by) in objects.iter_mut().zip(&mut holders) {
                let by_box = |b: [Rect; 2]| rects.iter().any(|r| holds(b, r));
                let before = by_box([parts[0], parts[0]]);
                if before != first || !(before || by_box(parts)) {
                    continue;
                }
                *held = true;
                if region.is_some() && seen_slots.last() != Some(&slot) {
                    seen_slots.push(slot);
                }
                if !before {
                    takes.take(words, &spelled);
                } else {
                    words.retain(|(w, at)| {
                        let has = spelled.contains(w.as_str());
                        if has && two {
                            takes.take_one(w, *at, &spelled);
                        }
                        !has
                    });
                }
                by.extend(holder.clone());
            }
        }
    }
    for ((_, words, _), by) in objects.iter_mut().zip(&holders) {
        if !words.is_empty() && !by.is_empty() {
            // Each unmatched word can visit every ordered pair of holders, plus the first-holder scan.
            budget = budget.checked_sub(words.len().checked_mul(by.len())?.checked_mul(by.len().checked_add(1)?)?)?;
            words.retain(|(w, _)| !joined_by_two(w, by));
        }
    }
    for slot in seen_slots {
        if let Content::Made(_, _, seen) = &mut content[slot] {
            *seen = true;
        }
    }
    Some(objects.iter().filter(|(_, words, held)| !held || !words.is_empty()).count())
}

/// Where one of the page's words is: its piece of type's matrix (where it starts on the page, how it
/// is scaled and turned) and size, and which word of the piece it is.
type At = ([f64; 6], f64, usize);

/// Words of the page, each with where it is.
type Placed = Vec<(String, At)>;

/// The size (points) of the cells the page's pieces of type start in: two that start in one cell or
/// in cells next to each other are at one place. So copies less than a cell apart are always at one
/// place, and copies two cells (a point) apart or more never are.
const SAME_PLACE: f64 = 0.5;

/// The page's words that made type's text (a made text object's, or a threaded frame's share) has
/// taken. A word is taken as many times as the text spells it ([`spelling`], one time after another,
/// never two overlapping), so a word the text shows once is one of the page's text objects that draw
/// it, and another one is left. It is found in the text's spelling, as made type is matched, so a
/// piece of a word, or two words the page joined, is found too, and words don't take from each
/// other: a word inside another the text spells is found there too, and the order the page gives
/// them in doesn't change what is found. The page's copies of a word at one place (it paints type
/// once for its fill and again for its stroke, line by line or in two passes) take it once.
#[derive(Default)]
struct Takes(std::collections::HashMap<String, Taken>);

/// One word made type's text has taken: where in the text's spelling the next time it spells it is
/// looked for, and the places on the page that took it ([`Place`]).
#[derive(Default)]
struct Taken {
    next: usize,
    places: std::collections::HashSet<Place>,
}

/// One of the page's words where it is ([`At`]), as a key: the cells ([`SAME_PLACE`]) its piece
/// starts in, its piece's scale and turn and size to a hundredth, and which word of the piece it is.
type Place = (i64, i64, [i64; 5], usize);

impl Takes {
    /// Take the words of one of the page's text objects that made type's text, spelled `spelled`,
    /// has left, leaving the others in `words`.
    fn take(&mut self, words: &mut Placed, spelled: &str) {
        words.retain(|(w, at)| !self.take_one(w, *at, spelled));
    }

    /// Take the page's word `w` at `at`, if a copy of it there took it already or made type's text
    /// spells it once more.
    fn take_one(&mut self, w: &str, ([a, b, c, d, x, y], size, k): At, spelled: &str) -> bool {
        let taken = match self.0.get_mut(w) {
            Some(taken) => taken,
            None => self.0.entry(w.to_owned()).or_default(),
        };
        // Whole steps of `v`, kept far from where adding one would overflow (NaN is 0).
        let steps = |v: f64, step: f64| (v / step).round().clamp(-1e15, 1e15) as i64;
        let look = [a, b, c, d, size].map(|v| steps(v, 0.01));
        // The place's cell, and those round it: copies a cell apart are at one place too.
        let (cx, cy) = (steps(x, SAME_PLACE), steps(y, SAME_PLACE));
        if (-1..=1).any(|dx| (-1..=1).any(|dy| taken.places.contains(&(cx + dx, cy + dy, look, k)))) {
            return true;
        }
        match spelled.get(taken.next..).and_then(|rest| rest.find(w)) {
            Some(i) => {
                taken.next += i + w.len();
                taken.places.insert((cx, cy, look, k));
                true
            }
            None => {
                // Spelled no more times: don't look again.
                taken.next = spelled.len();
                false
            }
        }
    }
}

/// A made text object that holds a piece of the page's type: the centre of where it draws, the
/// way its lines run (the first column of its transform) and its words ([`spelling`]).
type Holder = (Point, (f64, f64), Vec<String>);

/// Is `word` (a [`spelling`]) the last word of one of `by` joined to the first word of another of
/// them that draws after it, along the first one's lines? Each part is a whole word of its text
/// object, so a piece is never made up of bits of words.
fn joined_by_two(word: &str, by: &[Arc<Holder>]) -> bool {
    by.iter().map(Arc::as_ref).any(|(at, (a, b), first)| {
        let Some(head) = first.last().filter(|h| word.len() > h.len() && word.starts_with(h.as_str())) else { return false };
        let tail = &word[head.len()..];
        by.iter()
            .map(Arc::as_ref)
            .any(|(next, _, second)| (next.x - at.x) * a + (next.y - at.y) * b > 0.0 && second.first().is_some_and(|w| w == tail))
    })
}

/// What goes into each of `infos`' slots when the file's text document can't make the type of every
/// slot that shows: type made from the text document (`made`) where it can, else the page's type that
/// the text document puts where the page has it, else the page's type in a copy that a layer's or
/// group's look draws (see [`fill_look_slots`]), else the page's type in painting order. The page's
/// type that lies where made type draws and has its words is that type as the page draws it; the
/// rest goes only into slots without made type.
pub(super) fn plan(
    infos: &[SlotInfo],
    stories: &[Option<Arc<Story>>],
    made: Vec<Option<Made>>,
    template: Option<(f64, f64)>,
    to_doc: Affine,
    pages: [&[Vec<Arc<Node>>]; 2],
    warn: &mut Vec<String>,
) -> Vec<Content> {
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
    let open: Vec<bool> = infos.iter().zip(&made).map(|(i, m)| m.is_none() && i.story.is_none_or(|s| !made_stories.contains(&s))).collect();
    let owner = match_page_objects(infos, &lines, &open, shown);
    // Where the made type that doesn't show lies, and the letters of its lines (it has lines).
    let hidden_at: Vec<(Rect, Vec<String>)> = infos
        .iter()
        .zip(&made)
        .enumerate()
        .filter_map(|(k, (info, m))| {
            let place = m.as_ref().filter(|_| !info.shown)?.1?;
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
    let spelled: Vec<String> = content
        .iter()
        .map(|c| match c {
            Content::Made(node, Some(_), _) => match &node.kind {
                NodeKind::Text(t) => spelling(&t.plain_text()),
                _ => String::new(),
            },
            _ => String::new(),
        })
        .collect();
    let mut spare: Vec<Vec<Arc<Node>>> = vec![];
    // The word searches below are held to their own budget: past it, type where made type that shows
    // draws is taken to be that type (made type is there either way), and type where only made type
    // that doesn't show lies is spare type, as any type no text object takes: it goes into a slot
    // or with another text object's type, else it is left out with a note (taken as the hidden
    // type, it would be dropped unnoted).
    let (mut checks, mut unchecked) = (WordChecks::new(), false);
    for (j, object) in shown.iter().enumerate() {
        match owner.get(j).copied().flatten() {
            Some(k) => match content.get_mut(k) {
                Some(Content::Page(p)) => p.extend(object.iter().cloned()),
                Some(c) => *c = Content::Page(object.clone()),
                None => {}
            },
            None => {
                // What lies where made type draws, with its words, is that type as the page draws it
                // (in another font, maybe, and in any script).
                let theirs = covered(object, &content, &[], |_| true)
                    && has_made_words(object, &content, &[], &spelled, &mut checks).unwrap_or_else(|| {
                        unchecked = true;
                        true
                    });
                let hidden = !theirs
                    && hidden_type(object, &mut checks).unwrap_or_else(|| {
                        unchecked = true;
                        false
                    });
                if !theirs && !hidden {
                    spare.push(object.clone());
                }
            }
        }
    }
    if unchecked {
        note_unchecked(warn);
    }
    // The page's type that no made type takes is the spare type below.
    let _ = see_page_type(&mut content, &boxes, shown);
    for (k, c) in content.iter_mut().enumerate() {
        if let (Content::Page(parts), Some(Some(l))) = (c, lines.get(k)) {
            join_pieces(parts, l);
        }
    }
    fill_look_slots(infos, &mut content, &mut spare);
    // What is left of the page goes by painting order into the shown slots the file can't say.
    let loose = readable_first(
        stories,
        infos.iter().enumerate().filter(|(k, i)| i.shown && matches!(content.get(*k), Some(Content::Empty))).map(|(k, _)| k).collect(),
    );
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
            warn.push("the text is on the layers in the order the page paints it, so a text object may be in another group than it was".into());
        }
    }
    fill_hidden(infos, stories, &mut content, hidden);
    content
}

/// The slots `open` that are to take the page's type left over, by painting order: those of blank
/// stories (nothing but spaces and line ends) only when no other slot is open, as such a story has
/// no type of its own; the blank ones left out come in empty or not at all (see
/// `settle_blank_stories`).
fn readable_first(stories: &[Option<Arc<Story>>], open: Vec<usize>) -> Vec<usize> {
    let blank = |k: &usize| stories.get(*k).and_then(Option::as_ref).is_some_and(|s| s.is_blank());
    if open.iter().all(blank) { open } else { open.into_iter().filter(|k| !blank(k)).collect() }
}

/// The page's type that doesn't show (`hidden`) goes by painting order into the slots that don't
/// show and have nothing yet ([`readable_first`]), but for what is the type of made type that doesn't show: a page object
/// with words and at least half of it where such type draws, while the type has all its words left
/// (each word an object takes is the type's no longer). Past `MAX_PAIRS` comparisons all of it goes.
fn fill_hidden(infos: &[SlotInfo], stories: &[Option<Arc<Story>>], content: &mut [Content], hidden: &[Vec<Arc<Node>>]) {
    let unread = readable_first(
        stories,
        infos.iter().enumerate().filter(|(k, i)| !i.shown && matches!(content.get(*k), Some(Content::Empty))).map(|(k, _)| k).collect(),
    );
    if unread.is_empty() {
        return;
    }
    // Where each made type that doesn't show draws, and the letters it has left.
    let mut made: Vec<(Rect, String)> = content
        .iter()
        .filter_map(|c| match c {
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
    use vectorcraft_doc::{CharStyle, TextObject};

    fn text(id: u64, s: &str) -> Node {
        let style = CharStyle { size: 12.0, ..CharStyle::default() };
        Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(100.0, 100.0), s, style))))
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
        assert_eq!(has_made_words(&missing, &content, &[], &spelled, &mut short), None, "past the budget the answer isn't known");
        assert!(short.spent());
        let mut enough = WordChecks(one_word_everywhere);
        assert_eq!(has_made_words(&missing, &content, &[], &spelled, &mut enough), Some(false));
        // Words that the first made type has are found there, without searching the others.
        let present = vec![Arc::new(text(1001, "other TYPE"))];
        let mut few = WordChecks(one_word_everywhere);
        assert_eq!(has_made_words(&present, &content, &[], &spelled, &mut few), Some(true));
        assert!(one_word_everywhere - few.0 < one_word_everywhere / 2, "{} searches", one_word_everywhere - few.0);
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
        let info = || SlotInfo { story: Some(0), frame: 0, shown: true, art_path: None, look: None, group: None };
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
            let look = SlotInfo { story: Some(1), frame: 0, shown: true, art_path: None, look: Some(copy), group: Some(NodeId(9)) };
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
        let look = SlotInfo { story: Some(1), frame: 0, shown: true, art_path: None, look: Some(copy), group: Some(NodeId(9)) };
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
        let info = SlotInfo { story: Some(0), frame: 0, shown: true, art_path: None, look: None, group: None };
        let look = SlotInfo { story: Some(1), frame: 0, shown: true, art_path: None, look: Some(copy), group: Some(NodeId(9)) };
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
            let info = SlotInfo { story: Some(0), frame: 0, shown: true, art_path: None, look: None, group: None };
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
            let info = SlotInfo { story: Some(0), frame: 0, shown: true, art_path: None, look: None, group: None };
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
        let info = || SlotInfo { story: Some(0), frame: 0, shown: true, art_path: None, look: None, group: None };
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
        let info = SlotInfo { story: Some(0), frame: 0, shown: true, art_path: Some(on_page.clone()), look: None, group: None };
        let mut region = None;
        frame_text_from_art(&info, &mut node, &mut region);
        let NodeKind::Text(t) = &node.kind else { panic!("type") };
        let (drawn, want) = (t.bounds().unwrap(), on_page.bounds().unwrap());
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(near(drawn.x0, want.x0) && near(drawn.y0, want.y0) && near(drawn.x1, want.x1) && near(drawn.y1, want.y1), "{drawn:?} {want:?}");
        assert_eq!(region, Some(want));
    }
}
