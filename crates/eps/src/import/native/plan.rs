use super::layers::closed_where_ends_meet;
use super::slots::{
    Content, MAX_PAIRS, OUTLINE_REACH, PAGE_TYPE_LEFT_OUT, PAGE_TYPE_UNCHECKED, SlotInfo, assign, covered, drawn_box, extent, join_pieces, letters,
    same_type, word_pieces, words,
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
    let mut content = made_content(infos, made, true);
    // The page's type where no made type draws, in the copies that looks draw, is theirs (past
    // `MAX_PAIRS` comparisons it isn't looked for).
    let looks = infos.iter().any(|i| i.shown && i.look.is_some());
    let mut taken = std::collections::HashSet::new();
    if looks && infos.len().saturating_mul(shown.len()) <= MAX_PAIRS {
        let spelled: Vec<String> =
            content.iter().map(|c| if let Content::Made(node, ..) = c { spelling(&plain_text(node)) } else { String::new() }).collect();
        // Past the word searches, type where made type draws is taken to be that type.
        let (mut checks, mut unchecked) = (WordChecks::new(), false);
        let mut made_type = |o: &[Arc<Node>]| {
            covered(o, &content, |_| true)
                && has_made_words(o, &content, &spelled, &mut checks).unwrap_or_else(|| {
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
    match see_page_type(&mut content, untaken, true) {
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

/// Has made type that shows and draws where the page's text object `object` lies every word of it
/// ([`spelling`], each slot's in `spelled`), in any order? `None` once `checks` runs out before
/// that is known.
fn has_made_words(object: &[Arc<Node>], content: &[Content], spelled: &[String], checks: &mut WordChecks) -> Option<bool> {
    let Some(r) = extent(object) else { return Some(true) };
    if checks.spent() {
        return None;
    }
    let near: Vec<&String> = content
        .iter()
        .zip(spelled)
        .filter(|(c, _)| matches!(c, Content::Made(_, Some(region), _) if !region.intersect(r).is_zero_area()))
        .map(|(_, s)| s)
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

/// The words of the page's text object `o` (see [`word_pieces`]), each as its [`spelling`], the
/// empty ones left out.
fn object_words(o: &[Arc<Node>]) -> Vec<String> {
    o.iter().flat_map(|n| word_pieces(&plain_text(n)).map(spelling).collect::<Vec<_>>()).filter(|w| !w.is_empty()).collect()
}

/// Each slot's made type as its content, else nothing yet. Made type that shows has where it draws,
/// or where its story lies when it draws nothing. `laid`: point type is laid out for its box
/// ([`drawn_box`]); without it the box is that of type without a layout, as it always was.
fn made_content(infos: &[SlotInfo], made: Vec<Option<Made>>, laid: bool) -> Vec<Content> {
    infos
        .iter()
        .zip(made)
        .map(|(info, m)| match m {
            Some((node, region)) => {
                // Type that doesn't show has no region: it isn't laid out for one.
                let own = || if laid { drawn_box(&node) } else { node.visual_bounds() };
                let drawn = info.shown.then(|| own().filter(|b| !b.is_zero_area() && b.is_finite()).or(region)).flatten();
                Content::Made(node, drawn, false)
            }
            None => Content::Empty,
        })
        .collect()
}

/// Mark the made type that has at least half of a piece of the page's type where it draws (or round
/// it, as far as strokes round type reach) as type the page draws. How many of the page's text
/// objects no made type takes, shown or not: none that holds a piece of the object has its words
/// ([`spelling`]). Past `MAX_PAIRS` comparisons nothing is marked or counted (`None`).
///
/// The page can draw two text objects as one word: a word and a letter set apart from it (a swash
/// "h" after "Spirit") come out of the page as one piece, "Spirith", that neither spells. A word
/// left that is the last word of one text object holding the piece joined to the first word of
/// another that holds it and draws after it, along the first one's lines, is theirs
/// ([`joined_by_two`]).
///
/// The page can draw the type of several text objects as one piece (one line, the text objects
/// apart along it): none of them holds half of the piece. With `lines` (not from [`plan`], which
/// puts the page's pieces into slots too), after the passes above, shown made type
/// that holds no piece and lays out on one line ([`single_line_box`]: the box of stacked or
/// overflowing type spans its lines, so it doesn't show that its words lie along the page's line)
/// takes the words of an object that are still left where the page draws them
/// ([`take_words_drawn_at`]): the words that follow one another along the piece, written as the
/// made type shows them (All Caps in capitals), in about the place where it draws. Where such text objects take every
/// word the object has left, they are marked and the words are no longer left; where some word
/// stays, nothing changes. Words another text object took (from where the page draws them, so
/// two text objects stacked on one word don't take two), words drawn elsewhere along the piece,
/// and words written another way (other case, other marks) aren't taken: type the page doesn't
/// draw there stays unmarked, to be weighed against the page (see `prune_unseen`). An object that
/// no such made type reaches ([`reaches`]), or any run of which with text is set in a font neither
/// installed nor carried by the file ([`in_its_own_font`]), isn't looked at this way. The others
/// count against `MAX_PAIRS` what looking at them costs (laying them out, a step a character, and
/// the comparisons of words), before it runs: an object the comparisons left can't cover is weighed
/// as it is, and the next one is still looked at.
fn see_page_type(content: &mut [Content], shown: &[Vec<Arc<Node>>], lines: bool) -> Option<usize> {
    let texts = |o: &[Arc<Node>]| o.iter().filter_map(|n| if let NodeKind::Text(_) = &n.kind { Some(n.clone()) } else { None }).collect::<Vec<_>>();
    // Each object's pieces of type, and the words of them that no made type holding it has yet.
    let mut objects: Vec<(Vec<Rect>, Vec<String>, bool)> =
        shown.iter().map(|o| (texts(o).iter().filter_map(|n| n.visual_bounds()).collect(), object_words(o), false)).collect();
    let pieces: usize = objects.iter().map(|o| o.0.len()).sum();
    let mut budget = MAX_PAIRS.checked_sub(content.len().checked_mul(pieces)?)?;
    let holds = |drawn: Rect, r: &Rect| drawn.inflate(OUTLINE_REACH, OUTLINE_REACH).intersect(*r).area() >= 0.5 * r.area().max(1e-9);
    // The made type holding each object, in order: where it draws and its words.
    let mut holders: Vec<Vec<Arc<Holder>>> = vec![vec![]; objects.len()];
    let mut seen_slots = Vec::new();
    for (slot, c) in content.iter().enumerate() {
        let Content::Made(node, region, _) = c else { continue };
        // Hidden made type has no region: where it draws, shown, is its own box.
        let Some(drawn) = region.or_else(|| node.visual_bounds()) else { continue };
        let (spelled, holder) = match &node.kind {
            NodeKind::Text(t) => {
                let text = t.plain_text();
                let [a, b, ..] = t.xf.as_coeffs();
                (spelling(&text), Some(Arc::new((drawn.center(), (a, b), word_pieces(&text).map(spelling).filter(|w| !w.is_empty()).collect()))))
            }
            _ => (String::new(), None),
        };
        for ((rects, words, held), by) in objects.iter_mut().zip(&mut holders) {
            if rects.iter().any(|r| holds(drawn, r)) {
                *held = true;
                if region.is_some() && seen_slots.last() != Some(&slot) {
                    seen_slots.push(slot);
                }
                words.retain(|w| !spelled.contains(w.as_str()));
                by.extend(holder.clone());
            }
        }
    }
    for ((_, words, _), by) in objects.iter_mut().zip(&holders) {
        if !words.is_empty() && !by.is_empty() {
            // Each unmatched word can visit every ordered pair of holders, plus the first-holder scan.
            budget = budget.checked_sub(words.len().checked_mul(by.len())?.checked_mul(by.len().checked_add(1)?)?)?;
            words.retain(|w| !joined_by_two(w, by));
        }
    }
    for slot in seen_slots {
        if let Content::Made(_, _, seen) = &mut content[slot] {
            *seen = true;
        }
    }
    if !lines {
        return Some(objects.iter().filter(|(_, words, held)| !held || !words.is_empty()).count());
    }
    // The shown made type that holds no piece (set along a line: not on a path, not vertical, laid
    // out on one line), with where it draws in its own space and its words as it shows them (see
    // [`shown_text`]), split at spaces as the page's words are ([`words_drawn`]): a private-use
    // character stays in its word on both sides ([`written_as`]). And how many pieces those words
    // have ([`word_pieces`]): a run of the page's words written as them has as many, each looked
    // for among the words left when the run is taken.
    let mut loose: Vec<(usize, Placed, Vec<String>, usize)> = content
        .iter()
        .enumerate()
        .filter_map(|(at, c)| match c {
            Content::Made(node, Some(_), false) => match &node.kind {
                NodeKind::Text(t) if !t.vertical && !matches!(t.kind, TextKind::OnPath { .. }) => {
                    let chars = t.runs.iter().fold(0usize, |n, r| n.saturating_add(r.text.len()));
                    budget = budget.checked_sub(chars.max(1))?;
                    let placed = (t.xf, single_line_box(t)?);
                    let written: Vec<String> = shown_text(t).split_whitespace().map(str::to_string).collect();
                    let pieces = written.iter().map(|w| word_pieces(w).count().max(1)).fold(0usize, usize::saturating_add);
                    Some((at, placed, written, pieces))
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    for (k, (_, words, held)) in objects.iter_mut().enumerate() {
        if words.is_empty() || loose.is_empty() {
            continue;
        }
        // An object no loose made type reaches has no words where one draws: it isn't laid out. These
        // checks, one per made type and piece, are within the comparisons counted at the start.
        let Some(o) = shown.get(k).filter(|o| loose.iter().any(|(_, made, ..)| reaches(o, *made))) else { continue };
        // Where the page draws the object's words comes from laying it out: in a font that isn't
        // there (nor carried by the file), the fallback's, which would make the result depend on the
        // fonts of the machine. Such an object isn't looked at this way.
        if !o.iter().all(|n| in_its_own_font(n)) {
            continue;
        }
        // What the pass does for the object, counted before it runs: laying it out, a step a
        // character; each text object comparing its words with every run of as many of the
        // object's words (no more than its text has); and, for the run it takes, each piece of its
        // words (a word with private-use characters in it is several, [`word_pieces`]) looked for
        // among those left. An object the budget left can't cover is weighed as it is, and the
        // pass goes on to the next.
        let (laying, most) = o.iter().fold((0usize, 0usize), |(chars, count), n| match &n.kind {
            NodeKind::Text(t) => (
                chars.saturating_add(t.runs.iter().map(|r| r.text.len()).sum::<usize>().max(1)),
                count.saturating_add(t.runs.iter().map(|r| r.text.split_whitespace().count()).sum::<usize>()),
            ),
            _ => (chars, count),
        });
        let matching = loose.iter().fold(0usize, |sum, (.., written, pieces)| {
            sum.saturating_add(most.saturating_mul(written.len().max(1))).saturating_add(pieces.saturating_mul(words.len()))
        });
        let Some(rest) = budget.checked_sub(laying.saturating_add(matching)) else { continue };
        budget = rest;
        // All of the object's words that are left, or none: a piece the text objects only partly
        // account for isn't theirs (the page may be of another state of the file).
        let page = words_drawn(o);
        let (mut left, mut claimed, mut takers) = (words.clone(), vec![false; page.len()], vec![]);
        for (i, (_, made, written, _)) in loose.iter().enumerate() {
            if take_words_drawn_at(&page, &mut claimed, &mut left, written, *made) {
                takers.push(i);
            }
        }
        if left.is_empty() && !takers.is_empty() {
            (*words, *held) = (left, true);
            for i in takers.into_iter().rev() {
                let (at, ..) = loose.remove(i);
                if let Some(Content::Made(_, _, seen)) = content.get_mut(at) {
                    *seen = true;
                }
            }
        }
    }
    Some(objects.iter().filter(|(_, words, held)| !held || !words.is_empty()).count())
}

/// The text of `t` as it shows: the runs set in All Caps in capitals, as the layout sets them.
fn shown_text(t: &vectorcraft_doc::TextObject) -> String {
    t.runs.iter().map(|r| if r.style.all_caps { r.text.to_uppercase() } else { r.text.clone() }).collect()
}

/// A box in the space of type (its text space) with the transform that puts it on the document.
type Placed = (Affine, Rect);

/// The way the lines of type placed by `xf` run on the document: the angle of its baseline, in
/// radians.
fn turn(xf: Affine) -> f64 {
    let [a, b, ..] = xf.as_coeffs();
    b.atan2(a)
}

/// Where made type draws one line in its own space. An aggregate box for stacked or overflowing
/// text does not establish that its words lie along the page's line.
fn single_line_box(t: &vectorcraft_doc::TextObject) -> Option<Rect> {
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    (laid.lines.len() == 1 && !laid.overflow && !laid.glyphs.is_empty()).then_some(laid.bounds)
}

/// Can made type that draws at `made` take any word of the page's text object `o`
/// ([`take_words_drawn_at`])? Not when, square to its lines, where it draws (round it as far as
/// strokes reach) meets none of the object's pieces as the import laid them out, each grown by an
/// em: a word's box is its glyphs' advances, an em above the baseline, and lies in that. A piece
/// that wasn't laid out may draw anywhere, so it is reached.
fn reaches(o: &[Arc<Node>], made: Placed) -> bool {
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
fn words_drawn(o: &[Arc<Node>]) -> Vec<(String, Placed)> {
    let mut out = vec![];
    for n in o {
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
        for (word, _, place) in words {
            if let Some(r) = place.filter(|r| r.is_finite()) {
                out.push((word.to_string(), (t.xf, r)));
            }
        }
    }
    out
}

/// Take from `left` (the [`spelling`]s of a page object's words that no text object has yet) the
/// words `written` (a made text object's, as it shows them) where `page` (the object's words with
/// where the page draws each, [`words_drawn`]) has them following one another, none of them one
/// another text object took there (`claimed`, by the index of the page's word), each still left,
/// written the same (case and marks too, a ligature Unicode gives the letters of standing for
/// them, a private-use character for nothing but itself: [`written_as`]), running the way the made
/// type's lines run (within about a degree), and drawn in about the place `made` where the made
/// type draws: it holds half of each word's box and the words half of it, or round them across the
/// line as far as strokes reach.
/// The boxes are compared square to the made type's lines, so on a slanted line they don't grow
/// along it. Whether they were taken (and their places marked in `claimed`); nothing is otherwise.
fn take_words_drawn_at(page: &[(String, Placed)], claimed: &mut [bool], left: &mut Vec<String>, written: &[String], made: Placed) -> bool {
    if written.is_empty() || written.len() > page.len() || claimed.len() != page.len() {
        return false;
    }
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
    for (first, run) in page.windows(written.len()).enumerate() {
        let places = first..first + written.len();
        if claimed.get(places.clone()).is_none_or(|c| c.iter().any(|&c| c)) {
            continue;
        }
        if !run.iter().zip(written).all(|((word, (xf, _)), w)| written_as(word, w) && same_way(*xf)) {
            continue;
        }
        // Where the made type draws holds half of each word (so type stacked where the page sets
        // the words along a line doesn't take them), and the words half of where it draws.
        let boxes: Vec<Rect> = run.iter().map(|(_, (xf, r))| (square * *xf).transform_rect_bbox(*r)).collect();
        let Some(place) = boxes.iter().copied().reduce(|a, b| a.union(b)) else { continue };
        if !boxes.iter().all(|r| holds(*r)) || !half(place, drawn) {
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
    let mut content = made_content(infos, made, false);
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
                let theirs = covered(object, &content, |_| true)
                    && has_made_words(object, &content, &spelled, &mut checks).unwrap_or_else(|| {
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
    // Not the lines the page draws as one piece: here the page's pieces also go into slots without
    // made type, and a piece given to one would be drawn again by the text objects along it.
    let _ = see_page_type(&mut content, shown, false);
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
        assert_eq!(has_made_words(&missing, &content, &spelled, &mut short), None, "past the budget the answer isn't known");
        assert!(short.spent());
        let mut enough = WordChecks(one_word_everywhere);
        assert_eq!(has_made_words(&missing, &content, &spelled, &mut enough), Some(false));
        // Words that the first made type has are found there, without searching the others.
        let present = vec![Arc::new(text(1001, "other TYPE"))];
        let mut few = WordChecks(one_word_everywhere);
        assert_eq!(has_made_words(&present, &content, &spelled, &mut few), Some(true));
        assert!(one_word_everywhere - few.0 < one_word_everywhere / 2, "{} searches", one_word_everywhere - few.0);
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
            take_words_drawn_at(&page, claimed, left, &written, level(Rect::new(x0, 0.0, x1, 14.0)))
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
            assert_eq!(take_words_drawn_at(&lig_page, &mut claimed, &mut left, &w, made), taken, "{written}");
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
            assert!(!take_words_drawn_at(&page, &mut claimed, &mut left, &twenty, made), "{turned}");
        }
        // A line "A … A … B" with two "A"s stacked on the first: the second finds the first's place
        // taken, and doesn't take the other "A" from where the page draws it.
        let page = [word("A", 0.0), word("A", 100.0), word("B", 200.0)];
        let (mut left, mut claimed) = (vec!["a".to_string(), "a".to_string(), "b".to_string()], vec![false; 3]);
        let a = ["A".to_string()];
        assert!(take_words_drawn_at(&page, &mut claimed, &mut left, &a, level(Rect::new(0.0, 0.0, 20.0, 14.0))));
        assert!(!take_words_drawn_at(&page, &mut claimed, &mut left, &a, level(Rect::new(0.0, 0.0, 20.0, 14.0))));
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
            assert!(!take_words_drawn_at(&page, &mut claimed, &mut left, &stacked, (xf, Rect::new(20.0, 0.0, 34.0, 31.5))), "{degrees}");
            // The same type placed by its own transform, its box at its origin, is the same place.
            let (mut left2, mut claimed2) = (left.clone(), claimed.clone());
            let own = (xf * Affine::translate((20.0, 0.0)), Rect::new(0.0, 0.0, 36.0, 17.5));
            assert!(take_words_drawn_at(&page, &mut claimed2, &mut left2, &stacked, own), "{degrees}");
            assert!(take_words_drawn_at(&page, &mut claimed, &mut left, &stacked, (xf, Rect::new(20.0, 0.0, 56.0, 17.5))), "{degrees}");
            // Narrow words close together, which boxes square to the page would let stacked type take.
            let at = |w: &str, x: f64| (w.to_string(), (xf, Rect::new(x, 0.0, x + 2.0, 10.0)));
            let page = [at("20", 0.0), at("24", 2.1), at("28", 20.0)];
            let (mut left, mut claimed) = (vec!["20".to_string(), "24".to_string(), "28".to_string()], vec![false; 3]);
            assert!(!take_words_drawn_at(&page, &mut claimed, &mut left, &stacked, (xf, Rect::new(0.0, 0.0, 2.0, 20.0))), "{degrees}");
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
        assert!(!take_words_drawn_at(&page, &mut claimed, &mut left, &stacked, level(Rect::new(20.0, 0.0, 28.0, 20.0))));
        assert!(take_words_drawn_at(&page, &mut claimed, &mut left, &stacked, level(Rect::new(20.0, 0.0, 37.0, 10.0))));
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
            see_page_type(&mut content, &shown, true)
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
        assert_eq!(see_page_type(&mut content, &shown, true), Some(0), "the page's line keeps a loss note");
        assert_eq!(content.each_ref().map(|c| matches!(c, Content::Made(_, _, true))), [true; 2]);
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
            assert_eq!(see_page_type(&mut content, &shown, true), left, "{pieces} pieces a word");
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
            assert_eq!(see_page_type(&mut content, &shown, true), Some(left), "{first} / {second}, {bound} bound");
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
        assert_eq!(single_line_box(&level), Some(laid.bounds));
        let combined = a.union(*long);
        let aggregate = Rect::new(combined.x0, combined.y0, combined.x1, combined.y1 + 7.0);
        let mut left = object_words(&shown[0]);
        let mut claimed = [false; 3];
        assert!(take_words_drawn_at(&words, &mut claimed, &mut left, &["A".into(), "LONG".into()], (*xf, aggregate)));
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
        assert_eq!(see_page_type(&mut content, &shown, true), Some(1), "the page's unmatched line must remain visible to the loss check");
        assert_eq!(content.each_ref().map(|c| matches!(c, Content::Made(_, _, true))), [false; 2]);
    }
}
