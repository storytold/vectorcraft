use super::layers::closed_where_ends_meet;
use super::slots::{
    Content, MAX_PAIRS, OUTLINE_REACH, PAGE_TYPE_LEFT_OUT, PAGE_TYPE_UNCHECKED, SlotInfo, assign, covered, drawn_box, extent, join_pieces, letters,
    private_use, same_type, word_pieces,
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
        let spelled = made_evidence(&content);
        // Past the word searches, type where made type draws is taken to be that type.
        let (mut checks, mut unchecked) = (WordChecks::new(), false);
        let mut made_type = |o: &[Arc<Node>]| {
            covered(o, &content, |_| true)
                && has_made_words(o, &content, &spelled, &mut checks).unwrap_or_else(|| {
                    unchecked = true;
                    !has_private_use(o)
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
    match see_page_type(&mut content, untaken) {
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
fn has_made_words(object: &[Arc<Node>], content: &[Content], spelled: &[WordEvidence], checks: &mut WordChecks) -> Option<bool> {
    let Some(r) = extent(object) else { return Some(!has_private_use(object)) };
    if checks.spent() {
        return None;
    }
    let near: Vec<_> = content
        .iter()
        .zip(spelled)
        .filter(|(c, _)| matches!(c, Content::Made(_, Some(region), _) if !region.intersect(r).is_zero_area()))
        .map(|(_, s)| s)
        .collect();
    contains_words(near.iter().copied(), &page_words(object), checks)
}

/// Has a hidden text object with a matching frame accounted for every word of the page object?
fn has_hidden_words(object: &[Arc<Node>], hidden_at: &[(Rect, Vec<WordEvidence>)], checks: &mut WordChecks) -> Option<bool> {
    let Some(r) = extent(object) else { return Some(false) };
    let mut words = Vec::new();
    for node in object {
        if let NodeKind::Text(t) = &node.kind {
            let next = text_words(&t.plain_text(), letters);
            if next.is_empty() {
                return Some(false);
            }
            words.extend(next);
        }
    }
    if words.is_empty() {
        return Some(false);
    }
    for (place, lines) in hidden_at {
        if place.intersect(r).area() >= 0.5 * r.area().max(1e-9) && contains_words(lines.iter(), &words, checks)? {
            return Some(true);
        }
    }
    Some(false)
}

fn contains_words<'a>(evidence: impl Iterator<Item = &'a WordEvidence> + Clone, words: &[PageWord], checks: &mut WordChecks) -> Option<bool> {
    'words: for word in words {
        for text in evidence.clone() {
            checks.spend()?;
            if text.contains(word) {
                continue 'words;
            }
        }
        return Some(false);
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

fn has_private_use(o: &[Arc<Node>]) -> bool {
    o.iter().any(|n| match &n.kind {
        NodeKind::Text(t) => t.runs.iter().any(|run| run.text.chars().any(private_use)),
        _ => false,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum PageTextDisposition {
    Made,
    Hidden,
    Spare,
}

#[derive(Clone, Copy)]
enum TextMatch {
    Made,
    Hidden,
}

fn page_text_disposition(mut matches: impl FnMut(TextMatch) -> bool) -> PageTextDisposition {
    if matches(TextMatch::Made) {
        PageTextDisposition::Made
    } else if matches(TextMatch::Hidden) {
        PageTextDisposition::Hidden
    } else {
        PageTextDisposition::Spare
    }
}

/// Ordinary words keep the partial spelling match. A word with a private-use glyph requires
/// exact normalized evidence that retains that glyph.
enum PageWord {
    Existing(String),
    UnknownPrivateUse(String),
}

#[derive(Default)]
struct WordEvidence {
    partial: String,
    private_use_words: std::collections::BTreeSet<String>,
}

impl WordEvidence {
    fn new(text: &str, partial: fn(&str) -> String) -> Self {
        let private_use_words = text.split_whitespace().filter(|token| token.chars().any(private_use)).map(word_spelling).collect();
        Self { partial: partial(text), private_use_words }
    }

    fn contains(&self, word: &PageWord) -> bool {
        match word {
            PageWord::Existing(word) => self.partial.contains(word.as_str()),
            PageWord::UnknownPrivateUse(word) => self.private_use_words.contains(word),
        }
    }
}

fn made_evidence(content: &[Content]) -> Vec<WordEvidence> {
    content
        .iter()
        .map(|c| match c {
            Content::Made(node, Some(_), _) => WordEvidence::new(&plain_text(node), spelling),
            _ => WordEvidence::default(),
        })
        .collect()
}

fn text_words(text: &str, partial: fn(&str) -> String) -> Vec<PageWord> {
    text.split_whitespace()
        .filter_map(|token| {
            if token.chars().any(private_use) {
                Some(PageWord::UnknownPrivateUse(word_spelling(token)))
            } else {
                let word = partial(token);
                (!word.is_empty()).then_some(PageWord::Existing(word))
            }
        })
        .collect()
}

fn page_words(o: &[Arc<Node>]) -> Vec<PageWord> {
    o.iter().flat_map(|n| text_words(&plain_text(n), spelling)).collect()
}

/// Normalize one whole word while retaining private-use glyphs and expanding only the standard
/// Unicode presentation ligatures whose letters are defined by Unicode.
fn word_spelling(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if private_use(c) {
            out.push(c);
        } else if let Some(letters) = unicode_ligature_letters(c) {
            out.push_str(letters);
        } else if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        }
    }
    out
}

fn word_spellings(s: &str) -> Vec<String> {
    s.split_whitespace().map(word_spelling).filter(|w| !w.is_empty()).collect()
}

fn unicode_ligature_letters(c: char) -> Option<&'static str> {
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
fn see_page_type(content: &mut [Content], shown: &[Vec<Arc<Node>>]) -> Option<usize> {
    let texts = |o: &[Arc<Node>]| o.iter().filter_map(|n| if let NodeKind::Text(_) = &n.kind { Some(n.clone()) } else { None }).collect::<Vec<_>>();
    // Each object's pieces of type, and the words of them that no made type holding it has yet.
    let mut objects: Vec<(Vec<Rect>, Vec<PageWord>, bool)> =
        shown.iter().map(|o| (texts(o).iter().filter_map(|n| n.visual_bounds()).collect(), page_words(o), false)).collect();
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
        let (spelled, exact_words, holder) = match &node.kind {
            NodeKind::Text(t) => {
                let text = t.plain_text();
                let [a, b, ..] = t.xf.as_coeffs();
                (
                    spelling(&text),
                    word_spellings(&text),
                    Some(Arc::new((drawn.center(), (a, b), word_pieces(&text).map(spelling).filter(|w| !w.is_empty()).collect()))),
                )
            }
            _ => (String::new(), Vec::new(), None),
        };
        for ((rects, words, held), by) in objects.iter_mut().zip(&mut holders) {
            if rects.iter().any(|r| holds(drawn, r)) {
                *held = true;
                if region.is_some() && seen_slots.last() != Some(&slot) {
                    seen_slots.push(slot);
                }
                words.retain(|word| match word {
                    PageWord::Existing(w) => !spelled.contains(w.as_str()),
                    PageWord::UnknownPrivateUse(w) => !exact_words.contains(w),
                });
                by.extend(holder.clone());
            }
        }
    }
    for ((_, words, _), by) in objects.iter_mut().zip(&holders) {
        let joined_words = words.iter().filter(|word| matches!(word, PageWord::Existing(_))).count();
        if joined_words > 0 && !by.is_empty() {
            // Each unmatched word can visit every ordered pair of holders, plus the first-holder scan.
            budget = budget.checked_sub(joined_words.checked_mul(by.len())?.checked_mul(by.len().checked_add(1)?)?)?;
            words.retain(|word| match word {
                PageWord::Existing(w) => !joined_by_two(w, by),
                PageWord::UnknownPrivateUse(_) => true,
            });
        }
    }
    for slot in seen_slots {
        if let Content::Made(_, _, seen) = &mut content[slot] {
            *seen = true;
        }
    }
    Some(objects.iter().filter(|(_, words, held)| !held || !words.is_empty()).count())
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
    // Where the made type that doesn't show lies, and its lines' ordinary and exact word evidence.
    let hidden_at: Vec<(Rect, Vec<WordEvidence>)> = infos
        .iter()
        .zip(&made)
        .enumerate()
        .filter_map(|(k, (info, m))| {
            let place = m.as_ref().filter(|_| !info.shown)?.1?;
            Some((place, lines.get(k)?.as_ref()?.iter().map(|(text, _)| WordEvidence::new(text, letters)).collect()))
        })
        .collect();
    // Type the text document makes, shown or not: the page's pieces of it aren't needed. Its box
    // stays that of type without a layout here: with text objects whose type isn't made stacked on
    // made type that has their words (the copies of an outlined heading), the page's pieces in the
    // box where the made type draws are theirs too, and the made type would take them all.
    let mut content = made_content(infos, made, false);
    let spelled = made_evidence(&content);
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
                let disposition = page_text_disposition(|kind| match kind {
                    TextMatch::Made => {
                        covered(object, &content, |_| true)
                            && has_made_words(object, &content, &spelled, &mut checks).unwrap_or_else(|| {
                                unchecked = true;
                                !has_private_use(object)
                            })
                    }
                    TextMatch::Hidden => has_hidden_words(object, &hidden_at, &mut checks).unwrap_or_else(|| {
                        unchecked = true;
                        false
                    }),
                });
                if disposition == PageTextDisposition::Spare {
                    spare.push(object.clone());
                }
            }
        }
    }
    if unchecked {
        note_unchecked(warn);
    }
    // The page's type that no made type takes is the spare type below.
    let _ = see_page_type(&mut content, shown);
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

fn object_words(o: &[Arc<Node>]) -> Vec<String> {
    o.iter().flat_map(|n| word_pieces(&plain_text(n)).map(spelling).collect::<Vec<_>>()).filter(|w| !w.is_empty()).collect()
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
        let spelled = made_evidence(&content);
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

    #[test]
    fn known_unicode_ligatures_expand_but_private_use_words_stay_literal() {
        assert_eq!(word_spellings("of\u{FB01}ce"), ["office"]);
        assert_eq!(word_spellings("Qual\u{E028}y here"), ["qual\u{E028}y", "here"]);
        assert_ne!(word_spellings("Qual\u{E028}y"), word_spellings("Qualify"));
        assert_eq!(word_spellings("Qual\u{E028}y"), word_spellings("Qual\u{E028}y"));
    }

    #[test]
    fn page_type_accounting_requires_the_same_private_use_word() {
        let everywhere = Rect::new(-1e4, -1e4, 1e4, 1e4);
        for (made, accounted) in [("Qual\u{E028}y", true), ("Quality", false), ("Qualify", false)] {
            let mut content = vec![Content::Made(Box::new(text(1, made)), Some(everywhere), false)];
            let mut shown_text = text(2, "Qual\u{E028}y");
            let NodeKind::Text(t) = &mut shown_text.kind else { panic!("text") };
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)) };
            let shown = vec![vec![Arc::new(shown_text)]];
            assert_eq!(see_page_type(&mut content, &shown), if accounted { Some(0) } else { Some(1) }, "{made}");
            let Content::Made(_, _, seen) = &content[0] else { panic!("made type") };
            assert!(seen, "{made}");
        }
    }

    #[test]
    fn mixed_text_keeps_exact_private_use_matches_in_their_own_slots() {
        let frame = Rect::new(0.0, 0.0, 120.0, 120.0);
        let far = Rect::new(1000.0, 1000.0, 1010.0, 1010.0);
        for (page, made, hidden, hidden_place, want) in [
            ("Qual\u{E028}y here", "Qual\u{E028}y here", "", frame, PageTextDisposition::Made),
            ("Qual\u{E028}y here", "Quality here", "Qual\u{E028}y here", frame, PageTextDisposition::Hidden),
            ("Qual\u{E028}y", "Qualify", "Qualify", frame, PageTextDisposition::Spare),
            ("Qual\u{E028}y", "Qual\u{E029}y", "Qual\u{E029}y", frame, PageTextDisposition::Spare),
            ("Qual\u{E028}y", "", "Qual\u{E028}y", far, PageTextDisposition::Spare),
            ("Quality", "Quality here", "", frame, PageTextDisposition::Made),
            ("Quality", "Other text", "Quality here", frame, PageTextDisposition::Hidden),
        ] {
            let mut object = text(2, page);
            let NodeKind::Text(t) = &mut object.kind else { panic!("text") };
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)) };
            let object = vec![Arc::new(object)];
            assert!(extent(&object).is_some_and(|r| r.area() > 0.0));
            let content = vec![Content::Made(Box::new(text(1, made)), Some(frame), false)];
            let spelled = made_evidence(&content);
            let hidden_at = [(hidden_place, vec![WordEvidence::new(hidden, letters)])];
            let mut checks = WordChecks::new();
            let disposition = page_text_disposition(|kind| match kind {
                TextMatch::Made => has_made_words(&object, &content, &spelled, &mut checks).unwrap(),
                TextMatch::Hidden => has_hidden_words(&object, &hidden_at, &mut checks).unwrap(),
            });
            assert_eq!(disposition, want, "{page}, made: {made}, hidden: {hidden}");
        }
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
