//! Stacked copies of a text object that the page draws in part as pieces of their own and in part
//! along a line it draws as one piece: the copies matched one-to-one with what the page draws there.

use super::{
    Affine, Arc, Content, LineBox, LooseType, Node, OUTLINE_REACH, PageLine, PageRects, Placed, Rect, ThreadedShares, WordDemand, assign_all_demands,
    drawn_in_place, extent, in_its_own_font, ligature_letters, line_cost, line_type, page_line, paint, plain_text, private_use, reaches, same_glyphs,
    spelling, turn, written_as,
};
use paint::Inks;

/// Made type along a line that may take words of the page, and whether it holds a piece already.
struct Copy {
    line: LooseType,
    seen: bool,
    /// How its letters are painted, those of its words one after another.
    paint: Vec<Inks>,
    /// Its words [`spelled_out`].
    spelled: Vec<String>,
}

/// An object of the page with where it draws its words.
struct PageObject {
    index: usize,
    line: PageLine,
    /// Its words [`spelled_out`], and how the letters of each are painted.
    spelled: Vec<String>,
    paint: Vec<Vec<Inks>>,
}

/// The page's type near the copies: the objects with their words placed, and the pieces with a word
/// that has no known place (on a path, set vertically, in a font that isn't there), each spelled whole
/// (None: with a character that isn't known, [`unnamed`]).
struct PageType<'a> {
    objects: Vec<PageObject>,
    unplaced: Vec<(&'a Arc<Node>, Option<String>)>,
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
    if copies.is_empty() {
        return;
    }
    // Made type that holds no piece goes first: the line may be all it draws.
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
            let kept = (page.objects[at].line.claimed.clone(), left.clone());
            if !page.objects[at].line.take(&mut left, &copy.line) {
                continue;
            }
            if copies_suffice(&copy.spelled, &copies, &page, &mut budget) != Some(true) {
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
            if let Some(Content::Made(_, _, seen)) = content.get_mut(copies[i].line.slot) {
                *seen = true;
            }
        }
    }
}

/// The shown made type along a line ([`line_type`]) near the page's objects `open`. A frame of a
/// threaded story that holds a piece has its words counted elsewhere ([`Takes`]), so it isn't one, nor
/// is type in a font that isn't there.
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
        // In a font that isn't there it draws where the fallback puts it, which depends on the machine.
        if !in_its_own_font(node) {
            continue;
        }
        let Some(line) = line_type(at, node, shares, budget) else { continue };
        let spelled = line.written.iter().map(|w| spelled_out(w)).collect();
        copies.push(Copy { paint: line.paint.concat(), line, seen: *seen, spelled });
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
        if !copies.iter().any(|c| reaches(o, c.line.made)) {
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
                page.unplaced.push((n, (!text.chars().any(unnamed)).then(|| spelled_out(text))));
            }
        }
        let paint = paint::page_paint(o, &line, budget)?;
        page.objects.push(PageObject { index, spelled: line.words.iter().map(|(w, _)| spelled_out(w)).collect(), paint, line });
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

/// May `c` stand for any letters: a private-use character, or the one for characters without a name?
/// [`spelled_out`] leaves it out.
fn unnamed(c: char) -> bool {
    private_use(c) || c == char::REPLACEMENT_CHARACTER
}

/// Are there as many text objects with the words `spelled` as copies of them the page draws where they
/// draw, each drawn copy with one of its own that draws there ([`drawn_in_place`]) in that paint (filled,
/// stroked; not the colors)? The page's words
/// that no text object has aren't counted. A piece the page fills and strokes is one copy when a text
/// object there is filled and stroked, else two: a filled one and a stroked one over it, which the page
/// reads as one piece. When a copy is drawn in some other way there (in parts, joined to other type,
/// in a place that isn't known, or maybe by characters that aren't, [`unnamed`]), how many the page draws isn't known: no. None past `budget`.
fn copies_suffice(spelled: &[String], copies: &[Copy], page: &PageType<'_>, budget: &mut usize) -> Option<bool> {
    let same: Vec<usize> = copies.iter().enumerate().filter(|(_, c)| c.spelled == spelled).map(|(i, _)| i).collect();
    let words: usize = page.objects.iter().map(|o| o.spelled.len()).sum();
    let letters = page
        .objects
        .iter()
        .flat_map(|o| &o.spelled)
        .chain(page.unplaced.iter().filter_map(|(_, text)| text.as_ref()))
        .map(String::len)
        .sum::<usize>();
    // Each word is compared with each copy, alone and as the start of a run, and its letters with
    // those of the copies' words.
    let near = words.checked_add(page.unplaced.len())?.checked_mul(same.len())?;
    *budget = budget.checked_sub(near.checked_add(letters.checked_mul(same.len().checked_add(1)?)?)?.checked_mul(spelled.len().checked_add(1)?)?)?;
    let whole = spelled.concat();
    let related = |word: &str| !word.is_empty() && (whole.contains(word) || spelled.iter().any(|w| !w.is_empty() && word.contains(w.as_str())));
    if page
        .unplaced
        .iter()
        .any(|(n, text)| text.as_deref().is_none_or(related) && same.iter().any(|&i| reaches(std::slice::from_ref(*n), copies[i].line.made)))
    {
        return Some(false);
    }
    // A drawn copy whose letters are painted `drawn`, for one of the copies `slots` that can draw it.
    let demand = |slots: &[usize], drawn: &[Inks]| WordDemand {
        objects: vec![],
        slots: slots.iter().copied().filter(|&i| paint::can_draw(&copies[i].paint, drawn)).collect(),
        look: None,
        bounds: None,
    };
    let (mut drawn, mut filled_and_stroked) = (vec![], vec![]);
    for o in &page.objects {
        let near = |word: &(String, LineBox)| same.iter().any(|&i| overlaps(word.1, copies[i].line.made));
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
                let copy = &copies[i].line;
                boxes.iter().zip(&copy.written).all(|((word, _), w)| written_as(word, w))
                    && o.line.glyphs[places.clone()].iter().zip(&copy.glyphs).all(|(a, b)| same_glyphs(a, b))
            };
            let slots: Vec<usize> = same.iter().copied().filter(|&i| written(i) && drawn_in_place(boxes, copies[i].line.made)).collect();
            let paint = o.paint[places].concat();
            if paint.iter().any(|l| l.filled) && paint.iter().any(|l| l.stroked) {
                filled_and_stroked.push((slots, paint));
            } else {
                drawn.push(demand(&slots, &paint));
            }
        }
        // A word of unnamed characters alone is no text object's and isn't left either.
        let may_be = |i: usize| (o.line.claimed[i] && related(&o.spelled[i])) || o.line.words[i].0.chars().any(unnamed);
        if (0..counted.len()).any(|i| !counted[i] && may_be(i) && near(&o.line.words[i])) {
            return Some(false);
        }
    }
    let one_each: std::collections::HashMap<usize, usize> = same.iter().map(|&i| (i, 1)).collect();
    let as_one: Vec<WordDemand<'_>> = filled_and_stroked.iter().map(|(slots, paint)| demand(slots, paint)).collect();
    let assigned = assign_all_demands(&as_one, &one_each, budget)?;
    for ((one, (slots, paint)), slot) in as_one.into_iter().zip(&filled_and_stroked).zip(assigned) {
        if slot.is_some() {
            drawn.push(one);
        } else {
            let only = |inks: Inks| paint.iter().map(|l| l.and(inks)).collect::<Vec<_>>();
            drawn.extend([demand(slots, &only(Inks::FILL)), demand(slots, &only(Inks::STROKE))]);
        }
    }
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
    use vectorcraft_doc::{CharStyle, NodeId, NodeKind, TextKind, TextObject};

    const FILL: Inks = Inks::FILL;
    const STROKE: Inks = Inks::STROKE;
    const BOTH: Inks = Inks::BOTH;
    /// Two words that the page draws as one piece, far enough apart that neither holds half of it.
    const LINE: &str = "ONE                    TWO";

    /// Point type in the bundled Source Sans 3 at 14 points: where it draws doesn't hang on the
    /// fonts installed.
    fn node(id: u64, s: &str, (x, y): (f64, f64), inks: Inks) -> Node {
        let ink = |on| if on { Paint::solid(Color::BLACK) } else { Paint::None };
        let style = CharStyle {
            font_family: "Source Sans 3".into(),
            font_style: "Regular".into(),
            size: 14.0,
            fill: ink(inks.filled),
            stroke: ink(inks.stroked),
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

    type Type<'a> = (&'a str, (f64, f64), Inks);

    /// Type at `at` in runs painted each in its own way.
    fn painted(id: u64, at: (f64, f64), runs: &[(&str, Inks)]) -> Node {
        let mut n = node(id, &runs.iter().map(|(s, _)| *s).collect::<String>(), at, FILL);
        if let NodeKind::Text(t) = &mut n.kind {
            let ink = |on| if on { Paint::solid(Color::BLACK) } else { Paint::None };
            let first = t.runs[0].clone();
            t.runs.clear();
            for (s, inks) in runs {
                let mut r = first.clone();
                r.text = (*s).into();
                (r.style.fill, r.style.stroke) = (ink(inks.filled), ink(inks.stroked));
                t.runs.push(r);
            }
        }
        n
    }

    /// The outline of the letters of `n` as art, stroked: a contour over each of `spans` (across the page).
    fn outline(id: u64, n: &Node, spans: &[(f64, f64)]) -> Node {
        let b = n.geometric_bounds().unwrap();
        // As high as small letters are in a line.
        let contour = |&(x0, x1): &(f64, f64)| {
            let corners = [(x0, b.y0 + 7.0), (x1, b.y0 + 7.0), (x1, b.y0 + 14.0), (x0, b.y0 + 14.0)].map(Point::from);
            craft_geom::SubPath::polyline(&corners, true)
        };
        let look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        Node::path(NodeId(id), craft_geom::PathData::new(spans.iter().map(contour).collect()), look)
    }

    /// Where the words of `n` start and end across the page.
    fn spans(n: &Node) -> Vec<(f64, f64)> {
        let words = positioned_line_words(&[Arc::new(n.clone())], |_, _, _, _| {});
        words.iter().map(|(_, (xf, r))| ((*xf * Point::new(r.x0, 0.0)).x, (*xf * Point::new(r.x1, 0.0)).x)).collect()
    }

    /// How many of the `page`'s objects are left out of layers with the text objects `made`.
    fn left_out(made: &[Type<'_>], page: &[Type<'_>]) -> usize {
        left_out_with(made, page, vec![])
    }

    /// [`left_out`], where the page also draws each of `more`.
    fn left_out_with(made: &[Type<'_>], page: &[Type<'_>], more: Vec<Node>) -> usize {
        let made = (100..).zip(made).map(|(id, (s, at, paint))| node(id, s, *at, *paint)).collect();
        left_out_of(made, page, more)
    }

    /// [`left_out_with`] of the text objects `made`.
    fn left_out_of(made: Vec<Node>, page: &[Type<'_>], more: Vec<Node>) -> usize {
        let nodes = (1..).zip(page).map(|(id, (s, at, paint))| node(id, s, *at, *paint)).chain(more);
        left_out_objects(made, nodes.map(|n| vec![n]).collect())
    }

    /// How many of the page's objects `shown` are left out of layers with the text objects `made`.
    fn left_out_objects(made: Vec<Node>, shown: Vec<Vec<Node>>) -> usize {
        let mut content: Vec<Content> = made
            .into_iter()
            .map(|n| {
                let bounds = n.visual_bounds();
                Content::Made(Box::new(n), bounds, false)
            })
            .collect();
        let shown: Vec<Vec<_>> = shown.into_iter().map(|o| o.into_iter().map(Arc::new).collect()).collect();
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

    /// Copies are counted by what they can draw: filled, stroked or both, in any color. A piece the page fills and strokes is one text object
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
        // Enough copies, but none that draws the stroke, or the fill.
        let three = |paint| [one(paint), two(paint)].repeat(3);
        assert_eq!(left_out(&three(FILL), &outlined), 1, "filled copies stood in for a stroked one");
        assert_eq!(left_out(&three(STROKE), &outlined), 1, "stroked copies stood in for a filled one");
        assert_eq!(left_out(&[one(FILL), two(FILL)].repeat(2), &[one(STROKE), two(STROKE), line]), 1);
        // Nor does a text object that holds no piece take the line's word in another paint.
        assert_eq!(left_out(&[one(FILL), one(FILL), two(FILL)], &[one(FILL), line]), 0);
        assert_eq!(left_out(&[one(FILL), one(FILL), two(STROKE)], &[one(FILL), line]), 1);
    }

    /// A line whose words no text object has yet is the type of text objects painted as the page draws
    /// it: filled, stroked, or both, by one text object or a filled one with a stroked one over it.
    #[test]
    fn a_line_is_no_type_of_text_objects_painted_another_way() {
        let b = second(10.0);
        let one = |paint| ("ONE", (10.0, Y), paint);
        let two = |paint| ("TWO", (b, Y), paint);
        for (drawn, other) in [(FILL, STROKE), (STROKE, FILL), (BOTH, FILL), (BOTH, STROKE)] {
            let page = [(LINE, (10.0, Y), drawn)];
            assert_eq!(left_out(&[one(drawn), two(drawn)], &page), 0);
            assert_eq!(left_out(&[one(drawn), two(other)], &page), 1);
            assert_eq!(left_out(&[one(other), two(other)], &page), 1);
        }
        assert_eq!(left_out(&[one(BOTH), two(BOTH)], &[(LINE, (10.0, Y), FILL)]), 0);
        assert_eq!(left_out(&[one(FILL), two(FILL), one(STROKE), two(STROKE)], &[(LINE, (10.0, Y), BOTH)]), 0);
    }

    /// The paint is compared letter by letter: a line with only one word, or part of one, stroked is the
    /// type of text objects painted so, whether each has a word or one has two.
    #[test]
    fn a_line_painted_letter_by_letter_is_the_type_of_text_objects_painted_so() {
        let at = (10.0, Y);
        let b = second(10.0);
        let gap = " ".repeat(LINE.len() - 6);
        let two = |inks| node(101, "TWO", (b, Y), inks);
        let left = |one: &[(&str, Inks)], other: Inks, line: &[(&str, Inks)]| {
            left_out_objects(vec![painted(100, at, one), two(other)], vec![vec![painted(1, at, line)]])
        };
        // Only the second word stroked.
        let line = [("ONE", FILL), (gap.as_str(), FILL), ("TWO", BOTH)];
        assert_eq!(left(&[("ONE", FILL)], BOTH, &line), 0);
        assert_eq!(left(&[("ONE", FILL)], FILL, &line), 1);
        // Only the "O" of "ONE" stroked. The spaces don't show, whatever their paint.
        let line = [("O", BOTH), ("NE", FILL), (gap.as_str(), BOTH), ("TWO", FILL)];
        assert_eq!(left(&[("O", BOTH), ("NE", FILL)], FILL, &line), 0, "painted alike within the word");
        assert_eq!(left(&[("ONE", BOTH)], FILL, &line), 0, "it can draw a letter that is only filled");
        assert_eq!(left(&[("ONE", FILL)], FILL, &line), 1, "nothing draws the stroke of the O");
        assert_eq!(left(&[("ON", FILL), ("E", BOTH)], FILL, &line), 1, "another letter is stroked");
        // "ONE TWO" in one text object, along a line with a third word far off.
        let far = " ".repeat(60);
        let page = painted(1, at, &[("ONE ", FILL), ("TWO", BOTH), (far.as_str(), FILL), ("SIX", FILL)]);
        let six = || node(101, "SIX", (spans(&page)[2].0, Y), FILL);
        let left = |made: &[(&str, Inks)]| left_out_objects(vec![painted(100, at, made), six()], vec![vec![page.clone()]]);
        assert_eq!(left(&[("ONE ", FILL), ("TWO", BOTH)]), 0);
        assert_eq!(left(&[("ONE TWO", FILL)]), 1);
    }

    /// Stacked copies too: one with only some of its letters stroked draws what the page draws so, and
    /// isn't what it draws stroked whole.
    #[test]
    fn a_copy_stroked_in_part_is_a_copy_of_what_is_drawn_so() {
        let at = (10.0, Y);
        let two = |id| node(id, "TWO", (second(10.0), Y), FILL);
        let part = [("O", BOTH), ("NE", FILL)];
        let left = |piece: &[(&str, Inks)]| {
            let made = vec![painted(100, at, &part), node(101, "ONE", at, FILL), two(102)];
            left_out_objects(made, vec![vec![painted(1, at, piece)], vec![node(2, LINE, at, FILL)]])
        };
        assert_eq!(left(&part), 0);
        assert_eq!(left(&[("ONE", BOTH)]), 1);
    }

    /// A stroke that comes as the outlines of letters is theirs alone, not the rest of their piece's,
    /// and counts beside a stroke of another word's own.
    #[test]
    fn outlines_are_the_stroke_of_the_letters_they_cover() {
        let at = (10.0, Y);
        let gap = " ".repeat(LINE.len() - 6);
        let made = |one, two| vec![node(100, "ONE", at, one), node(101, "TWO", (second(10.0), Y), two)];
        let line = |two| painted(1, at, &[("ONE", FILL), (gap.as_str(), FILL), ("TWO", two)]);
        let words = spans(&line(FILL));
        // Round "TWO" only: "ONE" is filled.
        let page = || vec![vec![line(FILL), outline(2, &line(FILL), &words[1..])]];
        assert_eq!(left_out_objects(made(FILL, BOTH), page()), 0, "the outlines of one word were the other's too");
        assert_eq!(left_out_objects(made(FILL, FILL), page()), 1);
        // Round "ONE", where "TWO" has a stroke of its own.
        let page = || vec![vec![line(BOTH), outline(2, &line(BOTH), &words[..1])]];
        assert_eq!(left_out_objects(made(BOTH, BOTH), page()), 0);
        assert_eq!(left_out_objects(made(FILL, BOTH), page()), 1, "the outlines of one word were dropped");
        // Round one letter.
        let o = (words[0].0, words[0].0 + 8.0);
        let page = || vec![vec![line(FILL), outline(2, &line(FILL), &[o])]];
        let part = |two| vec![painted(100, at, &[("O", BOTH), ("NE", FILL)]), node(101, "TWO", (second(10.0), Y), two)];
        assert_eq!(left_out_objects(part(FILL), page()), 0);
        assert_eq!(left_out_objects(made(FILL, FILL), page()), 1);
        // One art with a contour round each end of a line leaves the word between them.
        let far = " ".repeat(30);
        let three = painted(1, at, &[("ONE", FILL), (far.as_str(), FILL), ("TWO", FILL), (far.as_str(), FILL), ("SIX", FILL)]);
        let ends = spans(&three);
        let made = |two| {
            let words = [("ONE", BOTH), ("TWO", two), ("SIX", BOTH)];
            (100..).zip(words).zip(&ends).map(|((id, (s, inks)), (x, _))| node(id, s, (*x, Y), inks)).collect::<Vec<_>>()
        };
        let page = || vec![vec![three.clone(), outline(2, &three, &[ends[0], ends[2]])]];
        assert_eq!(left_out_objects(made(FILL), page()), 0);
        assert_eq!(left_out_objects(made(STROKE), page()), 1);
    }

    /// A rule along type is not the outline of its letters.
    #[test]
    fn a_rule_along_type_is_no_stroke_of_its_letters() {
        let line = node(1, LINE, (10.0, Y), FILL);
        let words = spans(&line);
        let ends = [Point::new(words[0].0, Y + 1.5), Point::new(words[1].1, Y + 1.5)];
        let look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.5);
        let rule = Node::path(NodeId(2), craft_geom::PathData::single(craft_geom::SubPath::polyline(&ends, false)), look);
        let made = vec![node(100, "ONE", (10.0, Y), FILL), node(101, "TWO", (words[1].0, Y), FILL)];
        assert_eq!(left_out_objects(made, vec![vec![line, rule]]), 0);
    }

    /// Reading the paint of type goes once through its runs and its letters, and is charged for it.
    #[test]
    fn reading_paint_costs_as_much_as_the_type_is_long() {
        let cost = |words: usize| {
            let n = painted(1, (10.0, Y), &vec![("A ", BOTH); words]);
            let NodeKind::Text(t) = &n.kind else { panic!("type") };
            let mut budget = MAX_PAIRS;
            assert_eq!(paint::made_paint(&n, t, usize::MAX, &mut budget).unwrap().len(), words);
            let made = MAX_PAIRS - budget;
            assert!(paint::made_paint(&n, t, usize::MAX, &mut { made - 1 }).is_none(), "past the budget");
            let o = [Arc::new(n)];
            let line = page_line(&o, &[]);
            let mut budget = MAX_PAIRS;
            assert_eq!(paint::page_paint(&o, &line, &mut budget).unwrap().len(), words);
            (made, MAX_PAIRS - budget)
        };
        // With a contour round each word: near the letters it is over, not each letter of the piece.
        let outlined = |words: usize| {
            let n = painted(1, (10.0, Y), &vec![("A ", FILL); words]);
            let art = outline(2, &n, &spans(&n));
            let o = [Arc::new(n), Arc::new(art)];
            let mut budget = MAX_PAIRS;
            let paint = paint::page_paint(&o, &page_line(&o, &[]), &mut budget).unwrap();
            assert_eq!(paint, vec![vec![BOTH]; words]);
            MAX_PAIRS - budget
        };
        assert!(outlined(200) <= 11 * outlined(20), "{} {}", outlined(20), outlined(200));
        let (few, many) = (cost(20), cost(200));
        assert!(few.0 >= 20 && few.1 >= 20, "each run is charged");
        assert!(many.0 <= 10 * few.0 && many.1 <= 10 * few.1, "{few:?} {many:?}");
    }

    /// A ligature the page names by one character has the paint of each of its letters, as has a letter
    /// that All Caps shows as two.
    #[test]
    fn letters_written_as_one_character_are_painted_each() {
        let letters = |n: &Node| {
            let NodeKind::Text(t) = &n.kind else { panic!("type") };
            paint::made_paint(n, t, usize::MAX, &mut { MAX_PAIRS }).unwrap()
        };
        let whole = letters(&node(1, "\u{FB01}ne", (10.0, Y), FILL));
        assert_eq!(whole, letters(&node(1, "fine", (10.0, Y), FILL)));
        assert!(!paint::can_draw(&whole[0], &letters(&painted(1, (10.0, Y), &[("f", FILL), ("ine", BOTH)]))[0]));
        let mut caps = node(1, "stra\u{DF}e", (10.0, Y), FILL);
        if let NodeKind::Text(t) = &mut caps.kind {
            t.runs[0].style.all_caps = true;
        }
        assert_eq!(letters(&caps), letters(&node(1, "STRASSE", (10.0, Y), FILL)));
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
        let over = |id, n: &Node| Arc::new(outline(id, n, &[(n.geometric_bounds().unwrap().x0, n.geometric_bounds().unwrap().x1)]));
        let (one, line) = (type_at(1, "ONE"), type_at(2, LINE));
        // Which of the objects' nodes has a stroked letter.
        let of = |o: &[&Arc<Node>]| -> Vec<bool> {
            let o: Vec<_> = o.iter().map(|n| (*n).clone()).collect();
            let line = page_line(&o, &[]);
            let paint = paint::page_paint(&o, &line, &mut { MAX_PAIRS }).unwrap();
            let stroked = |piece| line.pieces.iter().zip(&paint).any(|(p, word)| *p == piece && word.contains(&BOTH));
            (0..o.len()).map(stroked).collect()
        };
        let stroke = over(3, &one);
        assert_eq!(of(&[&one, &stroke, &line]), [true, false, false]);
        assert_eq!(of(&[&stroke, &one, &line]), [false, true, false]);
        assert_eq!(of(&[&stroke, &one, &stroke, &one]), [false, true, false, true]);
        // A fill whose stroke is the outline after it is not a second stroke.
        let mut fill = Arc::unwrap_or_clone(over(10, &one));
        fill.name = Some(crate::import::graphics::STROKED_FILL.into());
        assert_eq!(of(&[&one, &one, &Arc::new(fill), &stroke]), [false, true, false, false]);
        // One outline of two pieces side by side is the stroke of both; that of a letter, of one piece.
        let two = Arc::new(node(6, "TWO", (40.0, Y), FILL));
        let joined = Arc::new(outline(7, &one, &[(one.geometric_bounds().unwrap().x0, two.geometric_bounds().unwrap().x1)]));
        assert_eq!(of(&[&one, &two, &joined]), [true, true, false]);
        let letter = over(8, &node(9, "O", (10.0, Y), FILL));
        assert_eq!(of(&[&one, &letter, &line]), [true, false, false]);
        // The two contours of an "O" are one letter's.
        let ring = Arc::new(outline(10, &one, &[(10.0, 19.0), (12.0, 17.0)]));
        assert_eq!(of(&[&one, &ring, &line]), [true, false, false]);
        let away = over(4, &node(5, "ONE", (10.0, Y + 80.0), FILL));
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

    /// `s` along a path where the first word of the line draws: level under it, then a little down, so
    /// that the path's box, which type on a path has, isn't flat.
    fn on_a_path(s: &str) -> Node {
        let mut n = node(50, s, (0.0, 0.0), FILL);
        if let NodeKind::Text(t) = &mut n.kind {
            let line = craft_geom::SubPath::polyline(&[Point::new(10.0, Y), Point::new(45.0, Y), Point::new(47.0, Y + 4.0)], false);
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::OnPath { path: craft_geom::PathData::single(line), start: 0.0, end: None };
            t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
        }
        n
    }

    /// A copy the page draws along a path, where its words have no known place, may be any of those
    /// there: the line stays left out.
    #[test]
    fn a_copy_drawn_along_a_path_leaves_the_line_noted() {
        let b = second(10.0);
        let (one, two, line) = (("ONE", (10.0, Y), FILL), ("TWO", (b, Y), FILL), (LINE, (10.0, Y), FILL));
        let (made, page) = ([one, two, one, two], [one, two, line]);
        assert_eq!(left_out_with(&made, &page, vec![]), 0);
        assert_eq!(left_out_with(&made, &page, vec![on_a_path("ONE")]), 1);
        assert_eq!(left_out_with(&[one, two, one, two, one], &page, vec![on_a_path("ONE")]), 1, "a third copy could draw it");
        // Type that spells nothing of a copy is none.
        assert_eq!(left_out_with(&[one, two, one, two, ("XXX", (10.0, Y), FILL)], &page, vec![on_a_path("XXX")]), 0);
    }

    /// `n` in a font that is neither installed nor carried.
    fn in_a_missing_font(mut n: Node) -> Node {
        if let NodeKind::Text(t) = &mut n.kind {
            t.runs[0].style.font_family = "No Such Font Family".into();
        }
        n
    }

    /// A text object in a font that isn't there draws where the fallback puts it on this machine: it is
    /// no copy.
    #[test]
    fn a_text_object_in_a_missing_font_is_no_copy() {
        let b = second(10.0);
        let (one, two, line) = (("ONE", (10.0, Y), FILL), ("TWO", (b, Y), FILL), (LINE, (10.0, Y), FILL));
        let spare = || node(200, "ONE", (10.0, Y), FILL);
        let made = |spare| {
            let mut made: Vec<Node> = (100..).zip([one, two, two]).map(|(id, (s, at, paint))| node(id, s, at, paint)).collect();
            made.push(spare);
            made
        };
        assert_eq!(left_out_of(made(spare()), &[one, two, line], vec![]), 0);
        assert_eq!(left_out_of(made(in_a_missing_font(spare())), &[one, two, line], vec![]), 1);
    }

    /// A copy the page draws in a font that isn't there, whose words another font would place, may be any
    /// of those there too.
    #[test]
    fn a_copy_drawn_in_a_missing_font_leaves_the_line_noted() {
        let b = second(10.0);
        let (one, two, line) = (("ONE", (10.0, Y), FILL), ("TWO", (b, Y), FILL), (LINE, (10.0, Y), FILL));
        let missing_font = in_a_missing_font(node(50, "ONE", (10.0, Y), FILL));
        assert!(!in_its_own_font(&missing_font));
        assert_eq!(left_out_with(&[one, two, one, two], &[one, two, line], vec![missing_font.clone()]), 1);
        assert_eq!(left_out_with(&[one, two, one, two, one], &[one, two, line], vec![missing_font]), 1, "a third copy could draw it");
    }

    /// A private-use character may stand for any letters, so type with one where the copies are may be
    /// one more of them: the line stays left out.
    #[test]
    fn private_use_characters_along_a_path_leave_the_line_noted() {
        let b = second(10.0);
        let (one, two, line) = (("ONE", (10.0, Y), FILL), ("TWO", (b, Y), FILL), (LINE, (10.0, Y), FILL));
        for s in ["O\u{E028}E", "\u{E028}"] {
            assert_eq!(left_out_with(&[one, two, one, two], &[one, two, line], vec![on_a_path(s)]), 1, "{s:?}");
        }
    }

    /// The same along a line, where a word of private-use characters alone is no text object's.
    #[test]
    fn private_use_characters_along_a_line_leave_the_line_noted() {
        let b = second(10.0);
        let (one, two, line) = (("ONE", (10.0, Y), FILL), ("TWO", (b, Y), FILL), (LINE, (10.0, Y), FILL));
        let made = [one, two, one, two];
        for s in ["O\u{E028}E", "\u{E028}"] {
            assert_eq!(left_out(&made, &[one, two, line, (s, (10.0, Y), FILL)]), 1, "{s:?}");
            // Away from the copies it is none of them.
            assert_eq!(left_out(&[&made[..], &[("OE", (10.0, Y + 60.0), FILL)]].concat(), &[one, two, line, (s, (10.0, Y + 60.0), FILL)]), 0);
        }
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
