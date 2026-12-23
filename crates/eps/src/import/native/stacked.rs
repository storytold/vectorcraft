//! Stacked copies of a text object that the page draws in part as pieces of their own and in part
//! along a line it draws as one piece: the copies matched one-to-one with what the page draws there.

use super::{
    Affine, Arc, Content, LineBox, LooseType, Node, NodeKind, OUTLINE_REACH, PageLine, PageRects, Placed, Rect, ThreadedShares, WordDemand,
    assign_all_demands, drawn_in_place, extent, in_its_own_font, ligature_letters, line_cost, line_type, page_line, plain_text, private_use, reaches,
    same_glyphs, spelling, turn, written_as,
};

/// Made type along a line that may take words of the page, and whether it holds a piece already.
struct Copy {
    line: LooseType,
    seen: bool,
    /// Its characters are filled and stroked: the page can draw it as one piece with both.
    both: bool,
    /// Its words [`spelled_out`].
    spelled: Vec<String>,
}

/// An object of the page with where it draws its words.
struct PageObject {
    index: usize,
    line: PageLine,
    /// Its words [`spelled_out`], and whether each is filled and stroked.
    spelled: Vec<String>,
    both: Vec<bool>,
}

/// The page's type near the copies: the objects with their words placed, and the pieces with a word
/// that has no known place (on a path, set vertically, in a font that isn't there), each spelled whole.
struct PageType<'a> {
    objects: Vec<PageObject>,
    unplaced: Vec<(&'a Arc<Node>, String)>,
}

/// Give the lines that [`match_page_lines`] left to stacked copies. Made type that holds a piece of
/// its own isn't looked at there, but where copies are stacked every copy holds each piece the page
/// draws of any of them, and the page can draw one of them along a line it draws as one piece. Copies
/// take the words of such a line only while each copy the page draws there, as a piece of its own or
/// along a line, has a text object of its own ([`copies_suffice`]): when the layers have fewer, the
/// line keeps the loss note. All of an object's words that are left are taken, or none.
pub(super) fn match_copies(
    content: &mut [Content],
    shown: &[Vec<Arc<Node>>],
    objects: &mut [(PageRects, Placed, bool)],
    missing: &mut [Vec<bool>],
    unresolved: &[bool],
    shares: &ThreadedShares,
    mut budget: usize,
) {
    let open: Vec<usize> = objects
        .iter()
        .enumerate()
        .filter(|(k, (_, words, _))| !unresolved[*k] && !words.is_empty() && shown.get(*k).is_some_and(|o| o.iter().all(|n| in_its_own_font(n))))
        .map(|(k, _)| k)
        .collect();
    let Some(mut copies) = copies_near(content, shown, &open, shares, &mut budget) else { return };
    if !copies.iter().any(|c| c.seen) {
        return;
    }
    // Made type that holds no piece goes first: it needs no count.
    copies.sort_by_key(|c| c.seen);
    let Some(mut page) = page_type(shown, objects, unresolved, &copies, &mut budget) else { return };
    for at in 0..page.objects.len() {
        let k = page.objects[at].index;
        if open.binary_search(&k).is_err() {
            continue;
        }
        let (_, words, held) = &mut objects[k];
        let Some(rest) = budget.checked_sub(line_cost(&shown[k], words, copies.iter().map(|c| &c.line))) else { continue };
        budget = rest;
        let before = page.objects[at].line.claimed.clone();
        let mut left: Vec<String> = words.iter().map(|(s, _)| s.clone()).collect();
        let mut takers = vec![];
        for (i, copy) in copies.iter().enumerate() {
            let (_, made, written, _, glyphs) = &copy.line;
            let kept = (page.objects[at].line.claimed.clone(), left.clone());
            if !page.objects[at].line.take(&mut left, written, *made, glyphs) {
                continue;
            }
            if copy.seen && copies_suffice(&copy.spelled, &copies, &page, &mut budget) != Some(true) {
                (page.objects[at].line.claimed, left) = kept;
                continue;
            }
            takers.push(i);
        }
        if !left.is_empty() || takers.is_empty() {
            page.objects[at].line.claimed = before;
            continue;
        }
        for (_, at) in words.iter() {
            missing[k][at.piece] = false;
        }
        words.clear();
        *held = true;
        for i in takers {
            copies[i].seen = true;
            if let Some(Content::Made(_, _, seen)) = content.get_mut(copies[i].line.0) {
                *seen = true;
            }
        }
    }
}

/// The shown made type along a line ([`line_type`]) near the page's objects `open`. A frame of a
/// threaded story that holds a piece has its words counted elsewhere ([`Takes`]), so it isn't one.
/// None past `budget`.
fn copies_near(content: &[Content], shown: &[Vec<Arc<Node>>], open: &[usize], shares: &ThreadedShares, budget: &mut usize) -> Option<Vec<Copy>> {
    let near: Vec<Rect> = open.iter().filter_map(|&k| extent(&shown[k])).map(|r| r.inflate(OUTLINE_REACH, OUTLINE_REACH)).collect();
    if near.is_empty() {
        return None;
    }
    *budget = budget.checked_sub(near.len().checked_mul(content.len())?)?;
    let mut copies = vec![];
    for (at, c) in content.iter().enumerate() {
        let Content::Made(node, Some(region), seen) = c else { continue };
        if shares.unknown.contains(&at) || (*seen && shares.known.contains_key(&at)) || near.iter().all(|r| r.intersect(*region).is_zero_area()) {
            continue;
        }
        let Some(line) = line_type(at, node, shares, budget) else { continue };
        let spelled = line.2.iter().map(|w| spelled_out(w)).collect();
        copies.push(Copy { line, seen: *seen, both: filled_and_stroked(node), spelled });
    }
    Some(copies)
}

/// The page's type that `copies` reach. None past `budget`.
fn page_type<'a>(
    shown: &'a [Vec<Arc<Node>>],
    objects: &[(PageRects, Placed, bool)],
    unresolved: &[bool],
    copies: &[Copy],
    budget: &mut usize,
) -> Option<PageType<'a>> {
    let mut page = PageType { objects: vec![], unplaced: vec![] };
    for (index, o) in shown.iter().enumerate() {
        *budget = budget.checked_sub(o.len().checked_mul(copies.len())?)?;
        if !copies.iter().any(|c| reaches(o, c.line.1)) {
            continue;
        }
        let texts: Vec<String> = o.iter().map(|n| plain_text(n)).collect();
        *budget = budget.checked_sub(texts.iter().map(|t| t.len().max(1)).sum())?;
        // A word of an unresolved object may be any copy's: it counts as drawn.
        let line = page_line(o, if unresolved[index] { &[] } else { &objects[index].1 });
        let own_font: Vec<bool> = o.iter().map(|n| in_its_own_font(n)).collect();
        let mut placed = vec![0; o.len()];
        for &piece in &line.pieces {
            placed[piece] += 1;
        }
        for (piece, (n, text)) in o.iter().zip(&texts).enumerate() {
            if !own_font[piece] || placed[piece] < text.split_whitespace().count() {
                page.unplaced.push((n, spelled_out(text)));
            }
        }
        let both = filled_and_stroked_pieces(o, budget)?;
        page.objects.push(PageObject {
            index,
            spelled: line.words.iter().map(|(w, _)| spelled_out(w)).collect(),
            both: line.pieces.iter().map(|&p| both[p]).collect(),
            line,
        });
    }
    Some(page)
}

/// The [`spelling`] of `s` with its ligatures as their letters ([`ligature_letters`]): words that are
/// [`written_as`] one another have the same.
fn spelled_out(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match ligature_letters(c) {
            Some(letters) => out.push_str(letters),
            None => out.push(c),
        }
    }
    spelling(&out)
}

/// Is the text object `n` filled and stroked, by its characters or its appearance?
fn filled_and_stroked(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    (n.appearance.has_visible_fill() || t.runs.iter().any(|r| !r.style.fill.is_none()))
        && (n.appearance.painted_strokes().next().is_some() || t.runs.iter().any(|r| r.style.has_stroke()))
}

/// Whether each piece of the page's object `o` is filled and stroked. A stroke round type can come as
/// the outlines of its letters, art of the object: it is the stroke of each piece it covers,
/// one of those in one place, or of one piece it meets when it covers none (the outline of a single
/// letter). Those before it that have no stroke yet come first, the last of them first. None past
/// `budget`.
fn filled_and_stroked_pieces(o: &[Arc<Node>], budget: &mut usize) -> Option<Vec<bool>> {
    *budget = budget.checked_sub(o.len().checked_mul(o.len())?)?;
    let mut both: Vec<bool> = o.iter().map(|n| filled_and_stroked(n)).collect();
    let boxes: Vec<Rect> = o.iter().map(|n| n.geometric_bounds().or_else(|| n.visual_bounds()).unwrap_or_default()).collect();
    let is_type = |i: usize| matches!(o[i].kind, NodeKind::Text(_));
    let share = |a: usize, b: usize| boxes[a].intersect(boxes[b]).area() / boxes[b].area().max(1e-9);
    // Type's box is a line high, the outlines of its letters often half that.
    let covers = |art: usize, piece: usize| share(art, piece) >= 0.25;
    let in_one_place = |a: usize, b: usize| share(a, b) >= 0.5 && share(b, a) >= 0.5;
    for art in (0..o.len()).filter(|&i| !is_type(i)) {
        let mut theirs: Vec<usize> = vec![];
        let mut met = None;
        for piece in (0..art).rev().chain(art + 1..o.len()).filter(|&i| is_type(i)) {
            if both[piece] {
                continue;
            }
            *budget = budget.checked_sub(theirs.len())?;
            if covers(art, piece) && !theirs.iter().any(|&t| in_one_place(t, piece)) {
                theirs.push(piece);
            } else if met.is_none() && !boxes[art].intersect(boxes[piece]).is_zero_area() {
                met = Some(piece);
            }
        }
        for piece in theirs.iter().copied().chain(met.filter(|_| theirs.is_empty())) {
            both[piece] = true;
        }
    }
    Some(both)
}

/// Are there as many text objects with the words `spelled` as copies of them the page draws where they
/// draw, each drawn copy with one of its own that draws there ([`drawn_in_place`])? The page's words
/// that no text object has aren't counted. A piece the page fills and strokes is one copy when a text
/// object there is filled and stroked, else two: a filled one and a stroked one over it, which the page
/// reads as one piece. When a copy is drawn in some other way there (in parts, joined to other type,
/// or in a place that isn't known), how many the page draws isn't known: no. None past `budget`.
fn copies_suffice(spelled: &[String], copies: &[Copy], page: &PageType<'_>, budget: &mut usize) -> Option<bool> {
    let same: Vec<usize> = copies.iter().enumerate().filter(|(_, c)| c.spelled == spelled).map(|(i, _)| i).collect();
    let words: usize = page.objects.iter().map(|o| o.spelled.len()).sum();
    let letters = page.objects.iter().flat_map(|o| &o.spelled).chain(page.unplaced.iter().map(|(_, text)| text)).map(String::len).sum::<usize>();
    // Each word is compared with each copy, alone and as the start of a run, and its letters with
    // those of the copies' words.
    let near = words.checked_add(page.unplaced.len())?.checked_mul(same.len())?;
    *budget = budget.checked_sub(near.checked_add(letters)?.checked_mul(spelled.len().checked_add(1)?)?)?;
    let whole = spelled.concat();
    let related = |word: &str| !word.is_empty() && (whole.contains(word) || spelled.iter().any(|w| !w.is_empty() && word.contains(w.as_str())));
    if page.unplaced.iter().any(|(n, text)| related(text) && same.iter().any(|&i| reaches(std::slice::from_ref(*n), copies[i].line.1))) {
        return Some(false);
    }
    let (mut drawn, mut filled_and_stroked) = (vec![], vec![]);
    for o in &page.objects {
        let near = |word: &(String, LineBox)| same.iter().any(|&i| overlaps(word.1, copies[i].line.1));
        let mut counted = vec![false; o.spelled.len()];
        for (first, run) in o.spelled.windows(spelled.len()).enumerate() {
            let places = first..first + run.len();
            let theirs = places.clone().all(|i| o.line.claimed[i] || o.spelled[i].is_empty());
            let boxes = &o.line.words[places.clone()];
            if run != spelled || !theirs || !boxes.iter().any(near) {
                continue;
            }
            counted[places.clone()].fill(true);
            // The copies written and drawn as the page writes it (case, marks and private-use glyphs too).
            let written = |i: usize| {
                let (.., words, _, glyphs) = &copies[i].line;
                boxes.iter().zip(words).all(|((word, _), w)| written_as(word, w))
                    && o.line.glyphs[places.clone()].iter().zip(glyphs).all(|(a, b)| same_glyphs(a, b))
            };
            let slots = same.iter().copied().filter(|&i| written(i) && drawn_in_place(boxes, copies[i].line.1)).collect();
            let demand = WordDemand { objects: vec![], slots, look: None, bounds: None };
            if places.into_iter().any(|i| o.both[i]) { filled_and_stroked.push(demand) } else { drawn.push(demand) }
        }
        // A private-use character may stand for any letters.
        let may_be = |i: usize| related(&o.spelled[i]) || o.line.words[i].0.chars().any(private_use);
        if (0..counted.len()).any(|i| !counted[i] && o.line.claimed[i] && may_be(i) && near(&o.line.words[i])) {
            return Some(false);
        }
    }
    let one_each: std::collections::HashMap<usize, usize> = same.iter().map(|&i| (i, usize::from(copies[i].both))).collect();
    let as_one = assign_all_demands(&filled_and_stroked, &one_each, budget)?;
    for (demand, one) in filled_and_stroked.into_iter().zip(as_one) {
        if one.is_none() {
            drawn.push(WordDemand { objects: vec![], slots: demand.slots.clone(), look: None, bounds: None });
        }
        drawn.push(demand);
    }
    let one_each = same.iter().map(|&i| (i, 1)).collect();
    Some(assign_all_demands(&drawn, &one_each, budget)?.iter().all(Option::is_some))
}

/// Does the page draw a word at `word` over made type that draws at `made`? The made type's box, grown
/// as far as strokes round it reach, covers half of the word's, or as much as half of its own size.
fn overlaps(word: LineBox, made: LineBox) -> bool {
    let square = Affine::rotate(-turn(made.0));
    let [word, made] = [word, made].map(|(xf, r)| (square * xf).transform_rect_bbox(r));
    let made_reach = made.inflate(OUTLINE_REACH, OUTLINE_REACH);
    made_reach.intersect(word).area() >= 0.5 * word.area().min(made.area()).max(1e-9)
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_PAIRS, Point, placed_words, positioned_line_words, see_page_type};
    use super::*;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, NodeId, TextObject};

    /// How type is painted: filled, stroked.
    const FILL: (bool, bool) = (true, false);
    const STROKE: (bool, bool) = (false, true);
    const BOTH: (bool, bool) = (true, true);
    /// Two words that the page draws as one piece, far enough apart that neither holds half of it.
    const LINE: &str = "ONE                    TWO";

    /// Point type in the bundled Source Sans 3 at 14 points: where it draws doesn't hang on the
    /// fonts installed.
    fn node(id: u64, s: &str, (x, y): (f64, f64), (fill, stroke): (bool, bool)) -> Node {
        let ink = |on| if on { Paint::solid(Color::BLACK) } else { Paint::None };
        let style = CharStyle {
            font_family: "Source Sans 3".into(),
            font_style: "Regular".into(),
            size: 14.0,
            fill: ink(fill),
            stroke: ink(stroke),
            stroke_width: 1.0,
            ..Default::default()
        };
        let mut t = TextObject::point(Point::new(x, y), s, style);
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
        Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
    }

    /// Where the second word of [`LINE`] starts when the line is set from `x`.
    fn second(x: f64) -> f64 {
        let line = [Arc::new(node(1, LINE, (x, 100.0), FILL))];
        let words = positioned_line_words(&line, |_, _, _, _| {});
        (words[1].1.0 * Point::new(words[1].1.1.x0, 0.0)).x
    }

    type Type<'a> = (&'a str, (f64, f64), (bool, bool));

    /// How many of the `page`'s objects are left out of layers with the text objects `made`.
    fn left_out(made: &[Type<'_>], page: &[Type<'_>]) -> usize {
        let mut content: Vec<Content> = (100..)
            .zip(made)
            .map(|(id, (s, at, paint))| {
                let n = node(id, s, *at, *paint);
                let bounds = n.visual_bounds();
                Content::Made(Box::new(n), bounds, false)
            })
            .collect();
        let shown: Vec<_> = (1..).zip(page).map(|(id, (s, at, paint))| vec![Arc::new(node(id, s, *at, *paint))]).collect();
        see_page_type(&mut content, &[], &shown, Some(&[])).left_out
    }

    const Y: f64 = 100.0;

    /// The page draws one copy of two stacked words as pieces of their own and the other along one
    /// line: with two copies of each in the layers nothing is left out, whichever it draws first.
    /// With a copy of either missing from the layers the line is.
    #[test]
    fn stacked_copies_are_matched_one_to_one_with_what_the_page_draws() {
        let b = second(10.0);
        let (one, two, line) = (("ONE", (10.0, Y), FILL), ("TWO", (b, Y), FILL), (LINE, (10.0, Y), FILL));
        assert_eq!(left_out(&[one, two, one, two], &[one, two, line]), 0);
        assert_eq!(left_out(&[one, two, one, two], &[line, one, two]), 0);
        assert_eq!(left_out(&[one, two, one], &[one, two, line]), 1, "a missing TWO wasn't noted");
        assert_eq!(left_out(&[one, two, two], &[one, two, line]), 1, "a missing ONE wasn't noted");
        assert_eq!(left_out(&[one, two], &[one, two, line]), 1, "a missing line wasn't noted");
        // Two lines need a copy each too.
        assert_eq!(left_out(&[one, two, one, two, one, two], &[one, two, line, line]), 0);
        assert_eq!(left_out(&[one, two, one, two], &[one, two, line, line]), 1, "one copy took two lines");
        // Only one of the words is stacked.
        assert_eq!(left_out(&[one, two, one], &[one, line]), 0);
        assert_eq!(left_out(&[one, two], &[one, line]), 1);
    }

    /// Copies set a little off one another (a drop shadow) are counted together, wherever the page
    /// draws each. A copy of the word somewhere else on the page is no copy of these.
    #[test]
    fn copies_a_little_apart_are_counted_together_and_copies_elsewhere_arent() {
        let b = second(10.0);
        let (one, two) = (("ONE", (10.0, Y), FILL), ("TWO", (b, Y), FILL));
        let (one_off, two_off) = (("ONE", (12.0, Y + 2.0), FILL), ("TWO", (b + 2.0, Y + 2.0), FILL));
        for line in [(LINE, (10.0, Y), FILL), (LINE, (12.0, Y + 2.0), FILL)] {
            assert_eq!(left_out(&[one, two, one_off, two_off], &[one, two, line]), 0);
            assert_eq!(left_out(&[one, two, one_off, two_off], &[one_off, two_off, line]), 0);
            assert_eq!(left_out(&[one, two, one_off], &[one, two, line]), 1);
        }
        let away = ("TWO", (b, Y + 60.0), FILL);
        let line = (LINE, (10.0, Y), FILL);
        assert_eq!(left_out(&[one, two, one, away], &[one, two, line, away]), 1, "a copy elsewhere was counted");
        assert_eq!(left_out(&[one, two, one, two, away], &[one, two, line, away]), 0);
    }

    /// Copies are counted whatever their paint. A piece the page fills and strokes is one text object
    /// that is filled and stroked, or a filled one with a stroked one over it, which counts as two.
    #[test]
    fn copies_that_differ_in_paint_are_counted_by_what_draws_each_piece() {
        let b = second(10.0);
        let one = |paint| ("ONE", (10.0, Y), paint);
        let two = |paint| ("TWO", (b, Y), paint);
        let line = (LINE, (10.0, Y), FILL);
        let outlined = [one(BOTH), two(BOTH), line];
        assert_eq!(left_out(&[one(BOTH), two(BOTH), one(FILL), two(FILL)], &outlined), 0);
        assert_eq!(left_out(&[one(BOTH), two(BOTH), one(FILL)], &outlined), 1);
        assert_eq!(left_out(&[one(STROKE), two(STROKE), one(FILL), two(FILL)], &[one(STROKE), two(STROKE), line]), 0);
        // The fill and the stroke are two text objects: the line's copies are missing.
        let apart = [one(FILL), two(FILL), one(STROKE), two(STROKE)];
        assert_eq!(left_out(&apart, &outlined), 1, "a filled and a stroked copy left one for the line");
        assert_eq!(left_out(&[&apart[..], &[one(FILL), two(FILL)]].concat(), &outlined), 0);
    }

    /// Where the page draws a copy in parts, or joined to the type beside it, how many copies it draws
    /// isn't known: the line stays left out.
    #[test]
    fn copies_drawn_in_parts_leave_the_line_noted() {
        let b = second(10.0);
        let (one, two, line) = (("ONE", (10.0, Y), FILL), ("TWO", (b, Y), FILL), (LINE, (10.0, Y), FILL));
        let made = [one, two, one, two];
        let ne = 10.0 + node(1, "O", (0.0, 0.0), FILL).geometric_bounds().unwrap().width();
        assert_eq!(left_out(&made, &[("O", (10.0, Y), FILL), ("NE", (ne, Y), FILL), two, line]), 1);
    }

    /// A ligature the page names by its own character is its letters when the copies are counted too:
    /// one "fine" doesn't take every "\u{FB01}ne" the page draws.
    #[test]
    fn copies_drawn_with_a_ligature_are_counted() {
        let line = [Arc::new(node(1, "\u{FB01}ne                    TWO", (10.0, Y), FILL))];
        let words = positioned_line_words(&line, |_, _, _, _| {});
        let b = (words[1].1.0 * Point::new(words[1].1.1.x0, 0.0)).x;
        let (fine, two) = (("fine", (10.0, Y), FILL), ("TWO", (b, Y), FILL));
        let page = [("\u{FB01}ne", (10.0, Y), FILL), ("\u{FB01}ne                    TWO", (10.0, Y), FILL)];
        assert_eq!(left_out(&[fine, two, fine], &page), 0);
        assert_eq!(left_out(&[fine, two], &page), 1, "one text object took both");
    }

    /// The outlines of a stroke are of the piece they are drawn over or, first on the page, under: each
    /// of one piece, so a line over all of them has none.
    #[test]
    fn outlines_are_the_stroke_of_one_piece_each() {
        let type_at = |id, s| Arc::new(node(id, s, (10.0, Y), FILL));
        let outline = |id, n: &Node| {
            let shape = craft_geom::shapes::rectangle(n.geometric_bounds().unwrap());
            let look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            Arc::new(Node::path(NodeId(id), shape, look))
        };
        let (one, line) = (type_at(1, "ONE"), type_at(2, LINE));
        let of = |o: &[&Arc<Node>]| -> Vec<bool> {
            let o: Vec<_> = o.iter().map(|n| (*n).clone()).collect();
            filled_and_stroked_pieces(&o, &mut { MAX_PAIRS }).unwrap()
        };
        let stroke = outline(3, &one);
        assert_eq!(of(&[&one, &stroke, &line]), [true, false, false]);
        assert_eq!(of(&[&stroke, &one, &line]), [false, true, false]);
        assert_eq!(of(&[&stroke, &one, &stroke, &one]), [false, true, false, true]);
        // One outline of two pieces side by side is the stroke of both; that of a letter, of one piece.
        let two = Arc::new(node(6, "TWO", (40.0, Y), FILL));
        // As high as small letters are in a line.
        let both = one.geometric_bounds().unwrap().union(two.geometric_bounds().unwrap());
        let shape = craft_geom::shapes::rectangle(Rect::new(both.x0, Y - 7.0, both.x1, Y));
        let joined = Arc::new(Node::path(NodeId(7), shape, (*stroke.appearance).clone()));
        assert_eq!(of(&[&one, &two, &joined]), [true, true, false]);
        let letter = outline(8, &node(9, "O", (10.0, Y), FILL));
        assert_eq!(of(&[&one, &letter, &line]), [true, false, false]);
        let away = outline(4, &node(5, "ONE", (10.0, Y + 80.0), FILL));
        assert_eq!(of(&[&one, &away, &line]), [false, false, false]);
    }

    /// Text objects stacked with other case are no copies of what the page draws.
    #[test]
    fn a_text_object_written_another_way_is_no_copy() {
        let b = second(10.0);
        let (one, two, line) = (("ONE", (10.0, Y), FILL), ("TWO", (b, Y), FILL), (LINE, (10.0, Y), FILL));
        assert_eq!(left_out(&[one, ("One", (10.0, Y), FILL), two], &[one, line]), 1);
        assert_eq!(left_out(&[one, ("One", (10.0, Y), FILL), one, two], &[one, line]), 0);
    }

    /// Past the comparison budget the line stays as it is.
    #[test]
    fn copies_past_the_budget_leave_the_line_noted() {
        let b = second(10.0);
        let (one, two) = (("ONE", (10.0, Y), FILL), ("TWO", (b, Y), FILL));
        let count = |budget: usize| {
            let mut content: Vec<Content> = [one, two, one, two]
                .iter()
                .map(|(s, at, paint)| {
                    let n = node(9, s, *at, *paint);
                    let bounds = n.visual_bounds();
                    Content::Made(Box::new(n), bounds, true)
                })
                .collect();
            let shown: Vec<_> = [one, two, (LINE, (10.0, Y), FILL)].iter().map(|(s, at, p)| vec![Arc::new(node(1, s, *at, *p))]).collect();
            let mut objects = vec![(vec![], vec![], true), (vec![], vec![], true), (vec![], placed_words(&shown[2]), false)];
            let mut missing = vec![vec![false], vec![false], vec![true]];
            match_copies(&mut content, &shown, &mut objects, &mut missing, &[false; 3], &ThreadedShares::default(), budget);
            (objects[2].1.len(), missing[2][0])
        };
        assert_eq!(count(MAX_PAIRS), (0, false));
        let least = (0..5000).find(|&b| count(b) == (0, false)).unwrap();
        assert!(least > 0);
        assert_eq!((0..least).filter(|&b| count(b) == (2, true)).count(), least, "a smaller budget changed something");
    }
}
