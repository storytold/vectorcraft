//! The headers and footers of an RTF file: which of them a page of the document can show, and their
//! text ("Headers and Footers" in the specification [`super`] names).
//!
//! - A section's headers are `\headerf` for its first page, `\headerr` for right (odd) pages,
//!   `\headerl` for left (even) pages and `\header` for all pages, and its footers are the same. One
//!   that a section doesn't give is that of the section before.
//! - Those of left pages show in a document with `\facingp`, and those of a first page in a section
//!   with `\titlepg`, which the sections after it take over until `\sectd`. Without `\facingp`,
//!   `\headerr` shows on every page when the section has no `\header`.
//!
//! The document's text is read first. A header is only located then, and it is read once it is known
//! whether a page shows it.

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::rc::Rc;

use super::merged::covered_cells;
use super::{CharStyle, Chars, Flow, Group, Para, Reader};

/// The control words of a section's headers and footers, in the order they are placed in.
const WORDS: [&str; 2 * KINDS] = ["headerf", "headerr", "header", "headerl", "footerf", "footerr", "footer", "footerl"];
/// How many kinds of headers a section has, and as many of footers; and the place of each in
/// [`WORDS`] among its headers or footers.
const KINDS: usize = 4;
const FIRST: usize = 0;
const RIGHT: usize = 1;
const ALL: usize = 2;
const LEFT: usize = 3;
/// No note counted yet ([`Reader::header`]).
const NO_NOTES: ([u32; 2], usize) = ([0; 2], 0);

/// A header or footer of the file.
#[derive(Clone, Copy)]
struct Header {
    /// The number of its section, from 0.
    section: usize,
    /// Its place in [`WORDS`].
    slot: usize,
    /// The bytes of its text.
    start: usize,
    end: usize,
    /// The document's code page and the `\uN` fallback characters of the text around it.
    page: u16,
    uc: usize,
    /// It is for a first page, and a section that has one shows it.
    first_page: bool,
}

/// Whether a page shows a header or footer.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Yes,
    /// It is for first or left pages, and none has its own.
    Unused,
    /// Its pages show another one of the same section.
    Replaced,
}

/// The headers and footers read so far, and what says which pages show them.
#[derive(Default)]
pub(super) struct Headers {
    /// Left and right pages have their own (`\facingp`).
    pub(super) facing: bool,
    /// The first page of the current section has its own (`\titlepg`).
    pub(super) title_page: bool,
    section: usize,
    /// The first page's header and footer in the current section, in `list`.
    first: [Option<usize>; 2],
    list: Vec<Header>,
}

impl Headers {
    /// The place in [`WORDS`] of control word `w`.
    pub(super) fn slot(w: &str) -> Option<usize> {
        WORDS.iter().position(|word| *word == w)
    }

    /// Adds the current section's header or footer `slot`, whose text is the bytes `start` to `end`.
    pub(super) fn add(&mut self, slot: usize, (start, end): (usize, usize), page: u16, uc: usize) {
        if slot % KINDS == FIRST
            && let Some(first) = self.first.get_mut(slot / KINDS)
        {
            *first = Some(self.list.len());
        }
        self.list.push(Header { section: self.section, slot, start, end, page, uc, first_page: false });
    }

    /// Ends the current section; the next one takes over what it doesn't set itself.
    pub(super) fn end_section(&mut self) {
        if self.title_page {
            for first in self.first.into_iter().flatten() {
                if let Some(h) = self.list.get_mut(first) {
                    h.first_page = true;
                }
            }
        }
        self.section += 1;
    }

    /// The headers and footers in the order they are placed in, and whether a page shows each.
    fn shown(mut self) -> Vec<(Header, Shown)> {
        self.end_section();
        // Of two with the same control word in one section, the later one stays the later one.
        self.list.sort_by_key(|h| (h.section, h.slot));
        let mut out = Vec::with_capacity(self.list.len());
        for part in self.list.chunk_by(|a, b| (a.section, a.slot / KINDS) == (b.section, b.slot / KINDS)) {
            let has = |kind: usize| part.iter().any(|h| h.slot % KINDS == kind);
            let (right, all) = (has(RIGHT), has(ALL));
            for (i, h) in part.iter().enumerate() {
                let shown = match h.slot % KINDS {
                    _ if part.get(i + 1).is_some_and(|next| next.slot == h.slot) => Shown::Replaced,
                    FIRST if !h.first_page => Shown::Unused,
                    LEFT if !self.facing => Shown::Unused,
                    RIGHT if !self.facing && all => Shown::Replaced,
                    ALL if self.facing && right => Shown::Replaced,
                    _ => Shown::Yes,
                };
                out.push((*h, shown));
            }
        }
        out
    }
}

/// The runs of a text that has ended, its paragraphs' formatting ([`Flow`]), and the bytes of the whole
/// text that are automatic numbers of notes. The numbers' places tell them from typed digits, which stay
/// as they are when the notes are numbered after those of the document's text.
type Ended = (Vec<(String, Chars)>, Vec<Para>, Vec<Range<usize>>);

/// What was read of a header or footer: its text, its footnotes and its endnotes.
#[derive(PartialEq, Eq, Hash)]
struct Content([Ended; 3]);

impl Content {
    fn is_empty(&self) -> bool {
        self.0.iter().all(|(spans, ..)| spans.is_empty())
    }
}

/// The font and color numbers that stand for all those that set text the same, by which headers and
/// footers are compared: a font can have several numbers, and no number is the default font's or color's.
struct Numbers {
    default_font: i32,
    fonts: HashMap<i32, i32>,
    colors: HashMap<i32, i32>,
    /// Those of a font and a color that the file's tables don't give, which set text as the
    /// default formatting ([`CharStyle::default`]) does.
    no_font: i32,
    no_color: i32,
}

impl Numbers {
    /// Those of the tables of `r`, which has read the whole file.
    fn new(r: &Reader) -> Self {
        let no_font = (i32::MIN..0).find(|n| !r.fonts.contains_key(n)).unwrap_or_default();
        let no_color = -1;
        let mut names = HashMap::from([(CharStyle::default().font_family, no_font)]);
        let fonts = r.fonts.iter().map(|(n, name)| (*n, *names.entry(name.clone()).or_insert(*n))).collect();
        // The default color is black.
        let mut values = HashMap::from([([0; 3], no_color)]);
        let colors = (0..).zip(r.colors.iter()).filter_map(|(n, rgb)| rgb.map(|rgb| (n, *values.entry(rgb).or_insert(n)))).collect();
        Self { default_font: r.default_font, fonts, colors, no_font, no_color }
    }

    /// Formatting `c` with these numbers.
    fn of(&self, c: Chars) -> Chars {
        let font = self.fonts.get(&c.font.unwrap_or(self.default_font)).unwrap_or(&self.no_font);
        Chars { font: Some(*font), color: *self.colors.get(&c.color).unwrap_or(&self.no_color), ..c }
    }
}

/// Adds `item` to `items` with its place in the order they come in and what `with` gives, unless they
/// hold an equal one.
fn add_once<T: Eq + Hash, U>(items: &mut HashMap<T, (usize, U)>, item: T, with: impl FnOnce() -> U) {
    let next = items.len();
    items.entry(item).or_insert_with(|| (next, with()));
}

impl Reader {
    /// The text of the headers and footers that pages show, each different one once, and their
    /// notes added to those of the document's text. `bytes` is the file.
    pub(super) fn place_headers(&mut self, bytes: &[u8]) -> Flow {
        let mut out = Flow::default();
        // Each one as read with its notes numbered from 1, by which they are compared, and as placed
        // when it has numbered notes.
        let mut placed: HashMap<Content, (usize, Option<Content>)> = HashMap::new();
        let mut left_out = vec![];
        let same = Numbers::new(self);
        for (h, shown) in std::mem::take(&mut self.headers).shown() {
            if shown != Shown::Yes {
                left_out.push((h, shown));
                continue;
            }
            let mut r = self.header(bytes, &h, NO_NOTES);
            let lists = std::mem::take(&mut r.lists);
            self.hidden_notes |= r.hidden_notes;
            self.nested_notes |= r.nested_notes;
            self.nested_headers |= r.nested_headers;
            self.revisions |= r.revisions;
            self.unstored |= r.unstored;
            self.fields_left_out |= r.fields_left_out;
            if r.full {
                self.full = true;
                // Its own numbers can be past the most.
                self.numbers = self.numbers.max(r.numbers);
                self.lists.end_header(&lists);
                return out;
            }
            let numbered = r.counts != NO_NOTES.0;
            self.cells.kept_in_notes |= r.cells.kept_in_notes;
            let kept_deleted = r.cells.kept_deleted;
            let content = r.content(&same);
            // Blank text is left out, and its deleted cells with it.
            let Content([(text, ..), ..]) = &content;
            self.cells.kept_deleted |= kept_deleted && !text.is_empty();
            add_once(&mut placed, content, || {
                numbered.then(|| {
                    let r = self.header(bytes, &h, (self.counts, self.numbers));
                    (self.counts, self.numbers) = (r.counts, r.numbers);
                    self.full |= r.full;
                    r.content(&same)
                })
            });
            // Its markers count once, though it can have been read twice.
            self.lists.end_header(&lists);
            if self.full {
                return out;
            }
        }
        for (h, shown) in left_out {
            let seen = if shown == Shown::Unused { self.unused_headers } else { self.replaced_headers };
            if seen {
                continue;
            }
            // One that is blank, or the same as a placed one, is not missed.
            let content = self.header(bytes, &h, NO_NOTES).content(&same);
            if !content.is_empty() && !placed.contains_key(&content) {
                *(if shown == Shown::Unused { &mut self.unused_headers } else { &mut self.replaced_headers }) = true;
            }
        }
        let mut placed: Vec<_> = placed.into_iter().collect();
        placed.sort_unstable_by_key(|(_, (place, _))| *place);
        for (content, (_, numbered)) in placed {
            let Content([text, notes @ ..]) = numbered.unwrap_or(content);
            for (kind, (spans, paras, _)) in self.notes.iter_mut().zip(notes) {
                kind.append(Flow { spans, paras, ..Flow::default() });
            }
            let (spans, paras, _) = text;
            out.append(Flow { spans, paras, ..Flow::default() });
        }
        out
    }

    /// Header or footer `h` as read from the file's `bytes`, in the default formatting and in the code
    /// pages of the document and its fonts. Its notes are numbered after those already counted:
    /// `counts` of each kind, whose numbers take `numbers` bytes.
    fn header(&self, bytes: &[u8], h: &Header, (counts, numbers): ([u32; 2], usize)) -> Reader {
        let text = bytes.get(h.start..h.end).unwrap_or_default();
        let reader = || Reader {
            in_header: true,
            ansicpg: Some(h.page),
            default_font: self.default_font,
            fonts: Rc::clone(&self.fonts),
            font_sets: Rc::clone(&self.font_sets),
            colors: Rc::clone(&self.colors),
            lists: self.lists.for_header(),
            group: Group { uc: h.uc, ..Group::default() },
            stack: vec![Group::default()],
            counts,
            numbers,
            ..Reader::default()
        };
        let mut r = Reader { cells: covered_cells(text, reader), ..reader() };
        r.read(text);
        r.end_reading();
        r
    }

    /// What was read, without blank paragraphs at the end of the text; a blank text is empty. Fonts
    /// and colors have the numbers that `same` gives for them.
    fn content(mut self, same: &Numbers) -> Content {
        if self.flow.end() {
            self.flow = Flow::default();
        }
        let [footnotes, endnotes] = self.notes;
        Content([self.flow, footnotes, endnotes].map(|mut flow| {
            // The bytes before the run that the number read last is in; the numbers are in their order.
            let (mut run, mut before) = (0, 0);
            let numbers = std::mem::take(&mut flow.numbers).into_iter().map(|(of, at)| {
                before += flow.spans.iter().take(of).skip(run).map(|(s, _)| s.len()).sum::<usize>();
                run = of;
                before + at.start..before + at.end
            });
            let numbers = numbers.collect();
            // Runs that hold no text, and runs split by them, don't make two texts different.
            flow.spans.retain(|(s, _)| !s.is_empty());
            flow.spans.iter_mut().for_each(|(_, chars)| *chars = same.of(*chars));
            flow.spans.dedup_by(|next, last| {
                let same = next.1 == last.1;
                if same {
                    last.0.push_str(&next.0);
                }
                same
            });
            // The words that gave a paragraph its marker, which is placed, and an indent of 0 that the
            // file writes out don't either.
            for p in &mut flow.paras {
                (p.ls, p.ilvl, p.pn, p.table, p.itap) = (0, 0, None, false, 0);
                for indent in [&mut p.left, &mut p.right, &mut p.first] {
                    indent.get_or_insert(0);
                }
            }
            (flow.spans, flow.paras, numbers)
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::hash::Hasher;

    use super::super::{MAX_PARAGRAPHS, MAX_RUNS, Paint, import, text};
    use super::*;

    const PLACED: &str = "the RTF file's headers and footers were placed after its text, each one once";
    const UNUSED: &str = "the RTF file's headers and footers for first or even pages that no section uses were left out";
    const REPLACED: &str = "the RTF file's headers and footers in place of which another one of the same section shows were left out";
    const NESTED: &str = "the RTF file's headers and footers in its notes or in other headers and footers were left out";

    /// The text of an RTF document holding `body`, and the warnings.
    fn placed(body: &str) -> (String, Vec<String>) {
        let (story, warnings) = import(format!("{{\\rtf1\\ansi {body}}}").as_bytes(), "file.place").unwrap();
        let text: String = story.runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(story.paras.len(), text.split('\n').count(), "a paragraph's attributes for each paragraph: {body}");
        (text, warnings)
    }

    /// Checks the text and the warnings of the document `body`.
    #[track_caller]
    fn check(body: &str, text: &str, warnings: &[&str]) {
        assert_eq!(placed(body), (text.to_string(), warnings.iter().map(ToString::to_string).collect()), "{body}");
    }

    #[test]
    fn headers_and_footers_place_after_the_text_and_its_notes_with_their_formatting() {
        let rtf = concat!(
            r"{\rtf1\facingp{\footerr\pard\plain O\par}{\headerl E\par}{\header\qc{\b H}\par}{\headerf F}\sectd\titlepg\b\qr ",
            r"a\chftn{\footnote x}\par\par}"
        );
        let (s, warnings) = import(rtf.as_bytes(), "file.place").unwrap();
        let runs: Vec<_> = s.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str())).collect();
        assert_eq!(runs, [("a1\n", "Bold"), ("x\nF\n", "Regular"), ("H\n", "Bold"), ("E\nO", "Regular")]);
        use vectorcraft_doc::Justify::{Center, Left, Right};
        let justify: Vec<_> = s.paras.iter().map(|p| p.justify).collect();
        assert_eq!(justify, [Right, Left, Left, Center, Left, Left]);
        assert_eq!(warnings, [PLACED]);
    }

    #[test]
    fn a_header_places_only_when_a_page_shows_it() {
        let all = r"{\headerf f}{\headerl e}{\headerr o}{\footerf F}{\footerl E}{\footerr O}";
        for (before, after, text, warnings) in [
            ("", "a", "a\no\nO", &[PLACED, UNUSED][..]),
            (r"\facingp", "a", "a\no\ne\nO\nE", &[PLACED, UNUSED]),
            (r"\titlepg", "a", "a\nf\no\nF\nO", &[PLACED, UNUSED]),
            (r"\facingp\titlepg", "a", "a\nf\no\ne\nF\nO\nE", &[PLACED]),
            // Section formatting can follow the headers, and `\facingp` the text.
            ("", r"a\titlepg\facingp", "a\nf\no\ne\nF\nO\nE", &[PLACED]),
            // A later section shows the first page's.
            (r"\facingp", r"a\sect\titlepg b", "a\nb\nf\no\ne\nF\nO\nE", &[PLACED]),
            // `\sectd` ends the section's formatting, but not that of the section around a note.
            (r"\facingp\titlepg", r"\sectd a", "a\no\ne\nO\nE", &[PLACED, UNUSED]),
            (r"\facingp\titlepg", r"a{\footnote\sectd\pard\plain n}", "a\nn\nf\no\ne\nF\nO\nE", &[PLACED]),
        ] {
            check(&format!("{before}{all}{after}"), text, warnings);
        }
        // Neither a blank one nor one with the text of a placed one is missed.
        check(r"{\headerf\pard\par}{\headerl  }{\header h}a", "a\nh", &[PLACED]);
        check(r"{\headerf h}{\headerl h}{\headerr h}a", "a\nh", &[PLACED]);
        check(r"{\header\pard\plain\par}a", "a", &[]);
    }

    #[test]
    fn sections_take_over_first_page_headers_and_formatting() {
        // `\titlepg` holds until `\sectd`.
        check(r"\titlepg{\headerf 1}a\sect{\headerf 2}b", "a\nb\n1\n2", &[PLACED]);
        check(r"\titlepg{\headerf 1}a\sect\sectd{\headerf 2}b", "a\nb\n1", &[PLACED, UNUSED]);
        // The third section shows the second one's, and none shows the first one's.
        check(r"{\headerf 1}a\sect{\headerf 2}b\sect\titlepg c", "a\nb\nc\n2", &[PLACED, UNUSED]);
        // A section break in hidden or deleted text is one all the same.
        check(
            r"{\headerf 1}a{\v\sect}{\deleted\sect}\titlepg{\headerf 2}b",
            "ab\n2",
            &["the RTF file's tracked changes were accepted: deleted text was left out and inserted text kept", PLACED, UNUSED],
        );
    }

    #[test]
    fn the_header_of_all_pages_and_that_of_right_pages_stand_in_for_each_other() {
        check(r"{\header h}{\headerr r}a", "a\nh", &[PLACED, REPLACED]);
        check(r"\facingp{\header h}{\headerr r}a", "a\nr", &[PLACED, REPLACED]);
        check(r"\facingp{\header h}{\headerl l}a", "a\nh\nl", &[PLACED]);
        // The later one of two with the same control word.
        check(r"{\footer 1}{\footer 2}a", "a\n2", &[PLACED, REPLACED]);
        check(r"\titlepg{\footerf 1}{\footerf 2}a", "a\n2", &[PLACED, REPLACED]);
    }

    #[test]
    fn headers_that_are_the_same_place_once() {
        check(r"{\header h\par}{\footer h}a\sect{\header{\insrsid1 h}}b\sect{\header{}h{\b\par}}c", "a\nb\nc\nh", &[PLACED]);
        // Other formatting of the text or of its paragraph makes another one.
        check(r"{\header h}a\sect{\header\b h}b\sect{\header\qc h}c\sect{\header\qc h}d", "a\nb\nc\nd\nh\nh\nh", &[PLACED]);
        check(r"{\header h}a\sect{\header i}b\sect{\header h}c", "a\nb\nc\nh\ni", &[PLACED]);
    }

    #[test]
    fn headers_in_the_same_font_and_color_are_the_same_whatever_their_numbers() {
        // Fonts 0 and 1 are one font, colors 1 and 2 one color, and color 3 is the default one.
        let tables = concat!(
            r"\deff0{\fonttbl{\f0 Arial;}{\f1 Arial;}{\f2 Bodoni;}{\f3 Source Sans 3;}}",
            r"{\colortbl;\red9\green9\blue9;\red9\green9\blue9;\red0\green0\blue0;\red8\green8\blue8;}"
        );
        for (header, footer, same) in [
            ("hi", r"\f0 hi", true),
            ("hi", r"\f1 hi", true),
            ("hi", r"h{\f0 i}", true),
            ("hi", r"\f2 hi", false),
            // Numbers that the tables don't give.
            (r"\f7 hi", r"\f8 hi", true),
            (r"\f7 hi", r"\f3 hi", true),
            ("hi", r"\f7 hi", false),
            (r"\cf1 hi", r"\cf2 hi", true),
            (r"\cf1 hi", r"\cf4 hi", false),
            ("hi", r"\cf1 hi", false),
            ("hi", r"\cf3 hi", true),
            ("hi", r"\cf9 hi", true),
        ] {
            let text = if same { "a\nhi" } else { "a\nhi\nhi" };
            check(&format!("{tables}{{\\header {header}}}{{\\footer {footer}}}a"), text, &[PLACED]);
            // One that no page shows is not missed when it is the same as a placed one.
            let warnings: &[&str] = if same { &[PLACED] } else { &[PLACED, UNUSED] };
            check(&format!("{tables}{{\\header {header}}}{{\\headerf {footer}}}a"), "a\nhi", warnings);
        }
        // The formatting is that of the file, and in its notes too.
        let body = r"{\header\f1\cf2 h{\footnote\f2 n}}{\footer\f0\cf1 h{\footnote\f2 n}}a";
        let (story, _) = import(format!("{{\\rtf1{tables}{body}}}").as_bytes(), "file.place").unwrap();
        let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str())).collect();
        assert_eq!(runs, [("a\n", "Arial"), ("n\n", "Bodoni"), ("h", "Arial")]);
        let gray = Paint::solid(vectorcraft_color::Color::rgb8(9, 9, 9));
        assert_eq!(story.runs.last().map(|r| &r.style.fill), Some(&gray));
    }

    #[test]
    fn headers_are_read_as_the_text_is() {
        check(r"{\header\trowd l\cell r\cell\row{\field{\*\fldinst PAGE}{\fldrslt 7}}{\v x}{\*\zz y}{\b{\i z}}\par}a", "a\nl\tr\n7z", &[PLACED]);
        // `\u` then 26085: the first character of "日本", with two fallback characters outside.
        check(concat!(r"\uc2{\header\u", "26085", r"??\'e9 \{\\}a"), "a\n日é {\\", &[PLACED]);
        check(r"\mac{\header\'8e}a", "a\né", &[PLACED]);
        check(r"{\header\bin2 }}h}a", "a\nh", &[PLACED]);
        check(r"{\upr{\header n}{\*\ud{\header y}}}a", "a\ny", &[PLACED]);
        // The text around it goes on as before, in a table row and at a note's number too.
        check(r"\trowd a\cell{\header h}b\cell\row c\chftn{\header i}{\footnote n}", "a\tb\nc1\nn\ni", &[PLACED, REPLACED]);
        // Past the deepest group read too, where one in a header ends with its group.
        let deep = format!("{}a{{\\header h{{\\footer f}}i}}b{}c", "{".repeat(600), "}".repeat(600));
        crate::tests::with_stack(1 << 20, || check(&deep, "abc\nhi", &[PLACED, NESTED]));
        let deep = format!("{{\\header {}h{{\\footer f}}i{}}}a", "{".repeat(600), "}".repeat(600));
        crate::tests::with_stack(1 << 20, || check(&deep, "a\nhi", &[PLACED, NESTED]));
        // The hidden and deleted text around it doesn't hide it.
        check(r"a{\v{\header h}}", "a\nh", &[PLACED]);
        // Text that is blank gives way to it.
        check(r"{\header h}\par", "h", &[PLACED]);
    }

    #[test]
    fn headers_are_read_in_the_code_page_of_the_document_or_their_font() {
        check(r"\ansicpg1251{\header\'c8}a", "a\nИ", &[PLACED]);
        check(r"\ansicpg932{\header\'93\'fa\'96\'7b{\footnote\'93\'fa}}a", "a\n日\n日本", &[PLACED]);
        // The page of the text around the header, whatever comes after it.
        check(r"\pc{\header\'82}a\ansicpg1251\'c8", "aИ\né", &[PLACED]);
        // Font 0 is the default one and Greek, and font 1 is Cyrillic.
        let fonts = r"\deff0{\fonttbl{\f0\fcharset161 A;}{\f1\fcharset204 B;}}";
        check(&format!(r"{fonts}{{\header\'c8{{\f1\'c8}}{{\footnote\'c8{{\f1\'c8}}}}}}a"), "a\nΘИ\nΘИ", &[PLACED]);
        // A font table in a header doesn't change the file's.
        check(&format!(r"{fonts}{{\header{{\fonttbl{{\f1\fcharset0 C;}}}}\f1\'c8}}{{\footer\f1\'c8 f}}a"), "a\nИ\nИ f", &[PLACED]);
        // A lead byte that the end of the header, of its note or of the file cuts off, or that deleted
        // text follows.
        check(r"\ansicpg932{\header h\'93}\'fa a", "\u{FFFD} a\nh\u{FFFD}", &[PLACED]);
        check(r"\ansicpg932{\header h{\footnote n\'93}}a", "a\nn\u{FFFD}\nh", &[PLACED]);
        check(
            r"\ansicpg932{\header\'93\deleted\'fa\'93\deleted0 h}a",
            "a\n\u{FFFD}h",
            &["the RTF file's tracked changes were accepted: deleted text was left out and inserted text kept", PLACED],
        );
        let (story, _) = import(br"{\rtf1\ansicpg932 a{\header h\'93", "file.place").unwrap();
        assert_eq!(story.runs.iter().map(|r| r.text.as_str()).collect::<String>(), "a\nh\u{FFFD}");
    }

    #[test]
    fn page_numbers_and_dates_without_a_stored_result_are_named() {
        let unstored = "the RTF file's page numbers, section numbers, dates and times without a stored result were left out";
        check(r"{\header Page \chpgn}a", "a\nPage ", &[PLACED, unstored]);
        for word in ["chpgn", "sectnum", "chdate", "chdpl", "chdpa", "chtime"] {
            check(&format!(r"a\{word}"), "a", &[unstored]);
        }
        check(r"a{\v\chpgn}{\*\zz\chpgn}{\headerf\chpgn}", "a", &[]);
    }

    #[test]
    fn fields_without_a_result_are_named() {
        let fields = "the RTF file's fields without a result were left out";
        check(r"{\footer Page {\field{\*\fldinst PAGE}}}a", "a\nPage ", &[PLACED, fields]);
        check(r"{\footer Page {\field{\*\fldinst PAGE}{\fldrslt }}}a", "a\nPage ", &[PLACED, fields]);
        check(r"a{\field{\*\fldinst PAGE}{\fldrslt{\b}}}b", "ab", &[fields]);
        // One in the result of another has one of its own or not.
        check(r"a{\field{\*\fldinst X}{\fldrslt r{\field{\*\fldinst Y}{\fldrslt}}}}b", "arb", &[fields]);
        for body in [
            r"a{\field{\*\fldinst X{\field{\*\fldinst Y}}}{\fldrslt{\field{\*\fldinst Z}{\fldrslt b}}}}",
            // A field that is hidden, or in a part of the file that is not text.
            r"a{\v{\field{\*\fldinst X}}}b{\*\zz{\field{\*\fldinst X}}}",
            // Its result is there, though it is not placed.
            r"a{\field{\*\fldinst X}{\fldrslt{\v h}}}{\field{\*\fldinst X}{\fldrslt{\pict 00}}}{\field{\*\fldinst X}{\fldrslt{\*\shppict{\pict 00}}}}b",
        ] {
            check(body, "ab", &[]);
        }
        // A file cut short in a field, also in one of a note or a header.
        for (rtf, text, warnings) in [
            (r"{\rtf1 a{\field{\*\fldinst PAGE", "a", vec![fields]),
            (r"{\rtf1 a{\field{\*\fldinst PAGE}{\fldrslt b", "ab", vec![]),
            (r"{\rtf1 a{\footnote x{\field{\*\fldinst PAGE", "a\nx", vec![fields]),
            (r"{\rtf1 a{\header h{\field{\*\fldinst PAGE", "a\nh", vec![PLACED, fields]),
        ] {
            let (story, given) = import(rtf.as_bytes(), "file.place").unwrap();
            let placed: String = story.runs.iter().map(|r| r.text.as_str()).collect();
            assert_eq!(placed, text, "{rtf}");
            assert_eq!(given, warnings, "{rtf}");
        }
    }

    #[test]
    fn notes_in_headers_follow_those_of_the_text() {
        check(r"{\header h\chftn{\footnote\chftn  y}}a\chftn{\footnote\chftn  x}", "a1\n1 x\n2 y\nh2", &[PLACED]);
        check(
            r"{\header h{\footnote\ftnalt e}{\v{\footnote z}}}a",
            "a\ne\nh",
            &["the RTF file's notes in hidden or deleted text were left out", PLACED],
        );
        // Those of each kind stay together: the footnotes of the text and of the header, then the endnotes.
        check(r"{\header h{\footnote\ftnalt e}{\footnote f}}a{\footnote\ftnalt d}{\footnote x}", "a\nx\nf\nd\ne\nh", &[PLACED]);
        // The notes of a header that is left out, or of one that is there already, are too.
        check(r"{\headerf h\chftn{\footnote y}}a\chftn{\footnote x}", "a1\nx", &[UNUSED]);
        check(r"{\header h{\footnote y}}a\sect{\header h{\footnote y}}b", "a\nb\ny\nh", &[PLACED]);
        // The numbers of their notes don't make two headers different, and only placed ones count.
        let h = r"h\chftn{\footnote\chftn  y}";
        check(&format!(r"{{\header {h}}}a\chftn{{\footnote x}}\sect{{\header {h}}}b"), "a1\nb\nx\n2 y\nh2", &[PLACED]);
        check(&format!(r"{{\headerf {h}}}{{\header {h}}}a\sect{{\footer {h}z}}b"), "a\nb\n1 y\n2 y\nh1\nh2z", &[PLACED]);
    }

    #[test]
    fn a_header_with_a_note_number_is_not_the_one_with_that_digit_typed() {
        let (number, digit) = (r"h\chftn{\footnote\chftn n}", r"h1{\footnote 1n}");
        let text = r"b\chftn{\footnote x}";
        check(&format!("{{\\header {number}}}{{\\footer {digit}}}{text}"), "b1\nx\n2n\n1n\nh2\nh1", &[PLACED]);
        // The digit typed in the note alone, and in an endnote after another one.
        check(&format!(r"{{\header {number}}}{{\footer h\chftn{{\footnote 1n}}}}{text}"), "b1\nx\n2n\n1n\nh2\nh3", &[PLACED]);
        let ends = |mark: &str| format!(r"h{{\footnote\ftnalt a}}{{\footnote\ftnalt{{\b b}}{mark}}}");
        let body = format!("{{\\header {}}}{{\\footer {}}}{{\\footerf {}}}a", ends(r"\chftn"), ends("i"), ends(r"\chftn"));
        check(&body, "a\na\nbi\na\nbi\nh\nh", &[PLACED]);
        // One that no page shows is missed when only its digits are the same.
        check(&format!("{{\\header {number}}}{{\\headerf {digit}}}a"), "a\n1n\nh1", &[PLACED, UNUSED]);
    }

    #[test]
    fn headers_in_notes_and_in_other_headers_are_left_out() {
        check(r"a{\footnote x{\header h}y}", "a\nxy", &[NESTED]);
        check(r"{\header h{\footer f}i}a", "a\nhi", &[PLACED, NESTED]);
        check(r"a{\*\zz{\header h}}{\field{\*\fldinst{\header h}}{\fldrslt b}}{\*\header h}", "ab", &[]);
    }

    #[test]
    fn a_header_cut_short_places() {
        let cut = |rtf: &str| import(rtf.as_bytes(), "file.place").unwrap().0.runs.iter().map(|r| r.text.as_str()).collect::<String>();
        assert_eq!(cut(r"{\rtf1 a{\header h{\footnote n{\b o"), "a\nno\nh");
        assert_eq!(cut(r"{\rtf1 a{\header h\bin9 }}"), "a\nh");
    }

    #[test]
    fn headers_count_toward_the_limits_of_the_text() {
        let import =
            |body: String| import(format!("{{\\rtf1 {body}}}").as_bytes(), "file.place").map(|(s, _)| s.paras.len()).map_err(|e| e.to_string());
        // `n` paragraphs in the text and `m` in a header.
        let paragraphs = |n: usize, m: usize| format!("{{\\header {}x}}{}x", "x\\par ".repeat(m - 1), "a\\par ".repeat(n - 1));
        assert_eq!(import(paragraphs(MAX_PARAGRAPHS - 5, 5)), Ok(MAX_PARAGRAPHS));
        for (n, m) in [(MAX_PARAGRAPHS - 5, 6), (1, MAX_PARAGRAPHS), (1, MAX_PARAGRAPHS + 2)] {
            assert!(import(paragraphs(n, m)).unwrap_err().contains("at most 100000 paragraphs"), "{n} and {m}");
        }
        // A header that is there already, and one that no page shows, are not counted.
        let half = "x\\par ".repeat(MAX_PARAGRAPHS / 2);
        let same = format!("{{\\headerl {half}y}}{{\\headerf {half}z}}{{\\header {half}x}}{{\\footer {half}x}}a");
        assert_eq!(import(same), Ok(MAX_PARAGRAPHS / 2 + 2));
        let runs = |n: usize, m: usize| format!("{{\\header {}}}{}", "{\\b a}b".repeat(m / 2), "{\\b a}b".repeat(n / 2));
        assert_eq!(import(runs(MAX_RUNS / 2, MAX_RUNS / 2)), Ok(2));
        assert!(import(runs(MAX_RUNS / 2, MAX_RUNS / 2 + 2)).unwrap_err().contains("100000 runs"));
        // Endnote 3888 of a header is numbered with 15 letters each of the `n` times it writes its number.
        let numbers =
            |n: usize| format!("a{{\\header h{}{{\\footnote\\ftnalt {}}}}}", "{\\footnote\\ftnalt\\chftn}".repeat(3887), "\\chftn".repeat(n));
        assert_eq!(import(numbers(1)), Ok(3890));
        assert!(import(numbers(text::MAX_TEXT / 15)).unwrap_err().contains("too many note numbers"));
    }

    #[test]
    fn many_sections_with_headers_compare_each_one_a_few_times() {
        thread_local! {
            static COMPARED: Cell<usize> = const { Cell::new(0) };
        }
        struct Counted(usize);
        impl PartialEq for Counted {
            fn eq(&self, other: &Self) -> bool {
                COMPARED.set(COMPARED.get() + 1);
                self.0 == other.0
            }
        }
        impl Eq for Counted {}
        impl Hash for Counted {
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.0.hash(state);
            }
        }
        let n = 20_000;
        let mut items = HashMap::new();
        for i in 0..2 * n {
            add_once(&mut items, Counted(i % n), || ());
        }
        assert_eq!(items.len(), n);
        assert!(COMPARED.get() < 8 * n, "{} comparisons of {} items", COMPARED.get(), 2 * n);

        // As many sections, whose headers repeat after half of them and whose footers are all equal.
        let sections: Vec<String> = (0..n).map(|i| format!("{{\\header {}}}{{\\footer f}}a", i % (n / 2))).collect();
        let (text, warnings) = placed(&sections.join("\\sect"));
        let headers: Vec<&str> = text.split('\n').skip(n).collect();
        assert_eq!((headers.len(), warnings), (n / 2 + 1, vec![PLACED.to_string()]));
        assert_eq!(headers.get(..4), Some(&["0", "f", "1", "2"][..]));
    }

    #[test]
    fn first_page_headers_of_many_sections_without_one_are_left_out_with_one_warning() {
        let sections = "{\\headerf f}a\\sect".repeat(20_000);
        let (text, warnings) = placed(&sections);
        assert_eq!(text.split('\n').count(), 20_000);
        assert_eq!(warnings, [UNUSED]);
    }
}
