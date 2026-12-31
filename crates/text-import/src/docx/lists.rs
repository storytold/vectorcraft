//! The lists of a Word document (ECMA-376 Part 1, §17.9): the numbering part's definitions, the
//! number each paragraph of a list has, and the marker (the number or bullet) it is placed with.
//!
//! A marker that a VectorCraft list draws too makes its paragraph one of a list
//! ([`ParaList`]): a number in Arabic digits, letters, roman numerals or two or three digits with
//! a period after it, or a dot, circle, square or dash bullet, followed by a tab. Every other
//! marker (`1)`, `2.1`, `Step 4:`) is placed as text at the start of the paragraph, at most
//! [`MAX_MARKER`] bytes of it. The definitions kept stop at [`MAX_LISTS`] bytes for each chunk of the
//! document.
//!
//! The marker of a level with a picture bullet (`w:lvlPicBulletId`, §17.9.9) is the text that its
//! picture replaces, a picture for each character of it. [`Reader::marker`] places the pictures, or
//! that text when the picture can't be placed.
//!
//! The lists start again in each note, text box, header and footer, and the main text's don't count what
//! is in one. ECMA-376 doesn't say so. In a `.doc` document a paragraph's number counts those before it in
//! one such text only (\[MS-DOC\] §2.4.6.4,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/361e48e1-ae56-4b62-a950-01664b2cc006>,
//! and §2.2.3,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/8d8fece5-bdbc-4258-8457-916540075e3f>).
//!
//! The RTF reader (`rtf/lists.rs`) fills [`Lists`] from an RTF file's list tables and counts and
//! writes its markers with it, and so does the reader of `.doc` documents (`doc/lists.rs`).

use std::collections::HashMap;

use craft_xml::El;
use vectorcraft_doc::text::{Bullet, LIST_LEVELS, ListCounts, MAX_LIST_START, NumberStyle, ParaList};
use vectorcraft_doc::{TabAlign, TabStop};

use super::super::limits;
use super::{MAX_STYLE_ID, NumProps, ParaProps, Reader, RunProps, attr, child, local, on, para_props};

/// The most bytes the list definitions kept from one chunk of a Word document take, counting every
/// definition, number instance and level and their text; the ones after that are ignored.
const MAX_LISTS: usize = 16 << 20;
/// The most bytes of a list level's text read, and of the marker written from it.
pub(crate) const MAX_MARKER: usize = 256;

/// How a list level writes its number (`w:numFmt`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Format {
    /// The level's text is the marker.
    #[default]
    Bullet,
    /// The number is left out of the marker.
    None,
    Number(NumberStyle),
    /// A format VectorCraft's lists don't have, written in Arabic digits.
    Other,
}

/// Which numbers in a level's marker are in Arabic digits instead of their own formats.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Legal {
    #[default]
    No,
    /// Those of the levels before it (`\levellegal` in an RTF file).
    Before,
    /// Every one (`w:isLgl`).
    All,
    /// Every one but those in two digits (`fLegal` in a `.doc` document).
    AllButTwoDigits,
}

impl Legal {
    /// Is a number in `format`, the marker's own one or that of a level before it, in Arabic digits?
    fn in_arabic(self, own: bool, format: Format) -> bool {
        match self {
            Legal::No => false,
            Legal::Before => !own,
            Legal::All => true,
            Legal::AllButTwoDigits => format != Format::Number(NumberStyle::TwoDigits),
        }
    }
}

/// A level of a list definition (`w:lvl`).
#[derive(Default)]
pub(crate) struct Level {
    /// 0 to 8.
    pub(crate) index: usize,
    pub(crate) start: u32,
    pub(crate) format: Format,
    /// The marker, `%1` to `%9` standing for the numbers of levels 1 to 9. In the text of a number,
    /// U+0000 is a `%` that stands for itself (an RTF file's; a Word document's text has none).
    pub(crate) text: String,
    /// The number of the picture bullet that replaces each character of the marker.
    pub(crate) picture: Option<u32>,
    /// What is between the marker and the paragraph's text: a tab, a space or nothing.
    pub(crate) suffix: &'static str,
    /// The marker ends at the first line's start instead of starting there.
    pub(crate) right: bool,
    pub(crate) legal: Legal,
    /// The level starts again after a paragraph at one of this many first levels.
    pub(crate) restart: Option<usize>,
    /// The paragraph style that puts its paragraphs at this level.
    pub(crate) style: Option<String>,
    pub(crate) para: ParaProps,
    pub(crate) run: RunProps,
}

/// A list definition (`w:abstractNum`).
#[derive(Default)]
struct Definition {
    levels: Vec<Level>,
    /// The numbering style whose list this definition stands for.
    stands_for: Option<String>,
    /// The number of the last paragraph at each level.
    counts: [Option<u32>; LIST_LEVELS],
    /// The [`Lists::story`] that `counts` are of.
    story: u32,
}

/// A list instance (`w:num`), which paragraphs name.
#[derive(Default)]
struct Num {
    /// Its definition's place in [`Lists::definitions`].
    definition: usize,
    /// The number each level starts at in this instance instead of its definition's.
    starts: [Option<u32>; LIST_LEVELS],
    /// The levels of [`Self::starts`] a paragraph has started at.
    started: [bool; LIST_LEVELS],
    /// The [`Lists::story`] that `started` is of.
    story: u32,
    /// The levels it replaces.
    levels: Vec<Level>,
}

/// The numbering part.
#[derive(Default)]
pub(crate) struct Lists {
    definitions: Vec<Definition>,
    nums: Vec<Num>,
    /// The place in [`Self::nums`] of each `w:numId`.
    num_ids: HashMap<u32, usize>,
    /// The number of the story being read, whose lists count by themselves ([`Self::start_again`],
    /// [`Self::set_story`]). Story 0 is the main text.
    story: u32,
    /// While another story is read, [`Num::started`] and [`Definition::counts`] in the main text of
    /// those that the other story has counted, by their places.
    main_started: HashMap<usize, [bool; LIST_LEVELS]>,
    main_counts: HashMap<usize, [Option<u32>; LIST_LEVELS]>,
    /// The bytes `definitions` and `nums` take.
    kept: usize,
    /// What the markers placed changed.
    changed: Changed,
    /// The budget when the first definition or instance was left out.
    left_out: Option<usize>,
}

/// What the text of a marker changed.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Changed {
    /// A number is in Arabic digits instead of its own format ([`Format::Other`]).
    number: bool,
    /// A symbol font's bullet that no list bullet is like is a dot.
    bullet: bool,
}

/// The marker of a paragraph of a list.
pub(crate) struct Marker {
    /// The list that draws this marker, when VectorCraft has one; a numbered one starts at the
    /// paragraph's number.
    pub(crate) list: Option<ParaList>,
    pub(crate) text: String,
    /// The number of the picture bullet that replaces the marker's characters, and how many it
    /// replaces.
    pub(super) picture: Option<(u32, usize)>,
    /// What `text` changed, for the reader to give to [`Lists::tell`] when it places the text. A marker
    /// with a picture bullet has the text placed only when the picture isn't.
    pub(crate) changed: Changed,
    /// What is between the marker and the paragraph's text.
    pub(crate) suffix: &'static str,
    /// The marker ends at the first line's start instead of starting there.
    pub(crate) right: bool,
    /// The level's run properties, which apply over the paragraph mark's.
    pub(crate) run: RunProps,
    /// The paragraph mark's font is a symbol font, which doesn't have the text's characters.
    pub(crate) not_in_mark_font: bool,
}

impl Lists {
    /// Counts `bytes` more kept; false when they are past [`MAX_LISTS`] for each chunk of the file whose
    /// memory is free.
    pub(crate) fn keep(&mut self, bytes: usize) -> bool {
        let kept = self.kept.saturating_add(bytes);
        if limits::left_out(kept, MAX_LISTS) {
            self.left_out.get_or_insert_with(|| limits::allowed(MAX_LISTS));
            return false;
        }
        self.kept = kept;
        true
    }

    /// Every list starts again at its next paragraph. [`Self::count`] forgets a list's numbers when it
    /// counts one, so this costs the same for any number of lists.
    pub(crate) fn start_again(&mut self) {
        self.story = self.story.saturating_add(1);
    }

    /// Reads story `story` on: in the main text, story 0, every list goes on where it was, and in
    /// another one, which hasn't been read before, every list starts again.
    pub(crate) fn set_story(&mut self, story: u32) {
        self.story = story;
    }

    /// A marker is placed whose text `changed` something.
    pub(crate) fn tell(&mut self, changed: Changed) {
        self.changed.number |= changed.number;
        self.changed.bullet |= changed.bullet;
    }

    /// Takes over what the markers of `other` changed, and that lists of it were left out.
    pub(crate) fn tell_of(&mut self, other: &Lists) {
        self.tell(other.changed);
        self.left_out = self.left_out.or(other.left_out);
    }

    /// What the markers written changed, and that lists were left out, in the words for `file` ("RTF
    /// file").
    pub(crate) fn warnings(&self, file: &str) -> Vec<String> {
        let mut warnings: Vec<_> = [
            (self.changed.number, format!("the {file}'s list numbers in a format VectorCraft doesn't have were written in Arabic digits")),
            (self.changed.bullet, format!("the {file}'s list bullets from a symbol font that no list bullet is like were placed as dots")),
        ]
        .into_iter()
        .filter_map(|(told, warning)| told.then_some(warning))
        .collect();
        warnings.extend(self.left_out.map(|most| list_limit_warning(file, most)));
        warnings
    }

    /// Adds a list definition with `levels`, and returns its place. None: it is past [`MAX_LISTS`].
    pub(crate) fn define(&mut self, levels: Vec<Level>) -> Option<usize> {
        let bytes: usize = levels.iter().map(|l| size_of::<Level>() + l.text.len()).sum();
        if !self.keep(size_of::<Definition>() + bytes) {
            return None;
        }
        self.definitions.push(Definition { levels, ..Definition::default() });
        Some(self.definitions.len() - 1)
    }

    /// Adds an instance of the list at `definition`, whose levels start at `starts` where it gives a
    /// number and are replaced by those of `levels`, and returns its place. None: it is past
    /// [`MAX_LISTS`].
    pub(crate) fn instance(&mut self, definition: usize, starts: [Option<u32>; LIST_LEVELS], levels: Vec<Level>) -> Option<usize> {
        let bytes: usize = levels.iter().map(|l| size_of::<Level>() + l.text.len()).sum();
        if !self.keep(size_of::<Num>() + bytes) {
            return None;
        }
        self.nums.push(Num { definition, starts, levels, ..Num::default() });
        Some(self.nums.len() - 1)
    }

    /// Puts `level` in place of the level with its index in the definition of list instance `num`.
    /// `restart`: the level's next paragraph starts it again.
    pub(crate) fn set_level(&mut self, num: usize, level: Level, restart: bool) {
        if restart {
            self.restart(num, level.index);
        }
        let Some(definition) = self.nums.get(num).and_then(|n| self.definitions.get_mut(n.definition)) else { return };
        match definition.levels.iter_mut().find(|l| l.index == level.index) {
            Some(l) => *l = level,
            None => definition.levels.push(level),
        }
    }

    /// Makes the next paragraph at level `index` of list instance `num` start the level again.
    pub(crate) fn restart(&mut self, num: usize, index: usize) {
        let definition = self.nums.get(num).and_then(|n| self.definitions.get_mut(n.definition));
        if let Some(count) = definition.and_then(|d| d.counts.get_mut(index)) {
            *count = None;
        }
    }

    /// Counts the paragraph last counted at level `index` of list instance `num` next again, to the
    /// number in `text`, its marker without the spaces around it. False: no number in the level's format
    /// is there, and the count stays.
    pub(crate) fn count_again(&mut self, num: usize, index: usize, text: &str) -> bool {
        let written = self.level(num, index).and_then(|level| {
            let Format::Number(style) = level.format else { return None };
            let (before, after) = level.text.split_once(&format!("%{}", index + 1))?;
            let part = |text: &str| self.number_text(num, level, text, index, 0).0;
            number_of(text.strip_prefix(part(before).trim_start())?.strip_suffix(part(after).trim_end())?, style)
        });
        // Only a list that starts at 0 has that number.
        let Some(number) = written.filter(|&n| n > 0 || self.start(num, index) == 0) else { return false };
        let definition = self.nums.get(num).and_then(|n| self.definitions.get_mut(n.definition));
        let Some(count) = definition.and_then(|d| d.counts.get_mut(index)) else { return false };
        // A list that starts at 0 starts there.
        *count = number.checked_sub(1);
        true
    }

    /// Level `index` of list instance `num`.
    fn level(&self, num: usize, index: usize) -> Option<&Level> {
        let num = self.nums.get(num)?;
        let defined = || self.definitions.get(num.definition)?.levels.iter().find(|l| l.index == index);
        num.levels.iter().find(|l| l.index == index).or_else(defined)
    }

    /// The paragraph properties of level `index` of list instance `num`.
    pub(crate) fn para(&self, num: usize, index: usize) -> Option<&ParaProps> {
        self.level(num, index).map(|l| &l.para)
    }

    /// The bytes of the text of level `index` of list instance `num`.
    pub(crate) fn text_len(&self, num: usize, index: usize) -> usize {
        self.level(num, index).map_or(0, |l| l.text.len())
    }

    /// The number a paragraph at level `index` of list instance `num` starts the level at.
    fn start(&self, num: usize, index: usize) -> u32 {
        let given = self.nums.get(num).and_then(|n| n.starts.get(index).copied().flatten());
        given.or_else(|| self.level(num, index).map(|l| l.start)).unwrap_or(1)
    }

    /// Counts a paragraph at level `index` of list instance `num`, and its number. The instances of
    /// one definition count on from each other, except that one which gives the level a
    /// `w:startOverride` takes it at its first paragraph there. The `w:start` of a level that an
    /// instance replaces is only for a level that hasn't started or starts again, as in a `.doc`
    /// document, whose list takes a new start only from an override flagged as one
    /// (<https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/361e48e1-ae56-4b62-a950-01664b2cc006>).
    /// A level before this one that no paragraph has counted is at its start, and the next
    /// paragraph there counts on from it. The levels after this one start again, unless their
    /// `w:lvlRestart` says otherwise.
    pub(crate) fn count(&mut self, num: usize, index: usize) -> Option<u32> {
        let start = self.start(num, index);
        let level_starts: [u32; LIST_LEVELS] = std::array::from_fn(|l| self.start(num, l));
        let restarts: [bool; LIST_LEVELS] =
            std::array::from_fn(|l| l > index && index < self.level(num, l).and_then(|v| v.restart).filter(|&r| r <= l).unwrap_or(l));
        let n = self.nums.get_mut(num)?;
        switch_story(&mut n.started, &mut n.story, self.story, &mut self.main_started, num);
        let starts = n.starts.get(index)?.is_some() && !std::mem::replace(n.started.get_mut(index)?, true);
        let definition = self.definitions.get_mut(n.definition)?;
        switch_story(&mut definition.counts, &mut definition.story, self.story, &mut self.main_counts, n.definition);
        let counts = &mut definition.counts;
        let count = counts.get_mut(index)?;
        let number = match *count {
            Some(c) if !starts => c.saturating_add(1),
            _ => start,
        };
        *count = Some(number);
        for ((count, started), start) in counts.iter_mut().zip(&mut n.started).zip(level_starts).take(index) {
            if count.is_none() {
                (*count, *started) = (Some(start), true);
            }
        }
        for (count, _) in counts.iter_mut().zip(restarts).filter(|(_, restart)| *restart) {
            *count = None;
        }
        Some(number)
    }

    /// The marker of a paragraph at level `index` of list instance `num`, which it counts. `fonts`
    /// is [`Reader::fonts`] and `mark` the number there of the paragraph mark's font, which a level
    /// without a font of its own has. Its text is empty when the level is blank or hidden. None:
    /// the list has no such level.
    pub(crate) fn marker(&mut self, num: usize, index: usize, mark: Option<usize>, fonts: &[String]) -> Option<Marker> {
        let number = self.count(num, index)?;
        let level = self.level(num, index)?;
        let mut run = level.run;
        if run.hidden == Some(true) {
            let (suffix, text) = (level.suffix, String::new());
            let changed = Changed::default();
            return Some(Marker { list: None, text, picture: None, changed, suffix, right: false, run, not_in_mark_font: false });
        }
        let replaced = |text: &str| level.picture.zip(Some(text.chars().count())).filter(|(_, n)| *n > 0);
        let list_level = u8::try_from(index + 1).ok()?;
        let mut changed = Changed::default();
        let name = |font: Option<usize>| font.and_then(|i| fonts.get(i)).map_or("", String::as_str);
        let picture;
        let (list, text) = if level.format == Format::Bullet {
            picture = replaced(&level.text);
            match bullet(&level.text, name(run.font.or(mark))) {
                _ if blank(&level.text) => (None, String::new()),
                Some((b, alike)) => {
                    // The bullet's own character is in the text's font.
                    run.font = None;
                    changed.bullet = !alike;
                    (Some(ParaList::bulleted(b)), b.character().to_string())
                }
                None => (None, level.text.clone()),
            }
        } else {
            let (text, other) = self.number_text(num, level, &level.text, index, number);
            changed.number = other;
            picture = replaced(&text);
            let style = match level.format {
                Format::Number(style) if !level.legal.in_arabic(true, level.format) => style,
                _ => NumberStyle::Arabic,
            };
            let list = ParaList::numbered(style).starting_at(Some(number));
            let drawn = (1..=MAX_LIST_START).contains(&number) && list.marker(number) == text;
            (drawn.then_some(list), if blank(&text) { String::new() } else { text })
        };
        let list = list.filter(|_| level.suffix == "\t").map(|l| l.at_level(list_level));
        // A symbol font has only the characters at its own codes.
        let symbols = text.chars().all(|c| matches!(c, '\0'..='\u{FF}' | '\u{F000}'..='\u{F0FF}'));
        run.font = run.font.filter(|_| symbols || symbol_font(name(run.font)).is_none());
        let not_in_mark_font = !symbols && symbol_font(name(mark)).is_some();
        Some(Marker { list, text, picture, changed, suffix: level.suffix, right: level.right, run, not_in_mark_font })
    }

    /// What `text`, the text of `level` or a part of it, is in a paragraph numbered `number` at that
    /// level, level `index` of list instance `num`, cut before the character or number that would
    /// take it past [`MAX_MARKER`] bytes, and whether a number in it is in Arabic digits instead of
    /// its own format.
    fn number_text(&self, num: usize, level: &Level, text: &str, index: usize, number: u32) -> (String, bool) {
        let counts = self.nums.get(num).and_then(|n| self.definitions.get(n.definition)).map(|d| d.counts).unwrap_or_default();
        let (mut out, mut other) = (String::new(), false);
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let placeholder = if c == '%' { chars.peek().and_then(|d| d.to_digit(10)).filter(|d| *d > 0) } else { None };
            let (piece, in_arabic) = if let Some(digit) = placeholder {
                chars.next();
                let of = digit as usize - 1;
                // A level's marker holds its own number and those of the levels before it.
                let Some(l) = (if of == index { Some(level) } else { self.level(num, of) }).filter(|_| of <= index) else { continue };
                let n = if of == index { number } else { counts.get(of).copied().flatten().unwrap_or_else(|| self.start(num, of)) };
                let arabic = level.legal.in_arabic(of == index, l.format);
                match l.format {
                    Format::Number(_) | Format::Other if arabic => (n.to_string(), false),
                    Format::Number(style) => (style.format(n), false),
                    Format::Other => (n.to_string(), true),
                    Format::Bullet | Format::None => continue,
                }
            } else {
                (if c == '\0' { '%' } else { c }.to_string(), false)
            };
            if out.len() + piece.len() > MAX_MARKER {
                break;
            }
            out.push_str(&piece);
            other |= in_arabic;
        }
        (out, other)
    }
}

/// The warning for list definitions left out at a budget of `bytes`.
fn list_limit_warning(file: &str, bytes: usize) -> String {
    let most = bytes >> 20;
    format!("the {file}'s list definitions past {most} MB were not read, so list numbers and bullets can be missing")
}

/// Makes `state`, which the list or list definition at `place` has in story `of`, that of story
/// `story`. `main` keeps those of the main text, story 0; no other story goes on after it has been left.
fn switch_story<T: Default>(state: &mut T, of: &mut u32, story: u32, main: &mut HashMap<usize, T>, place: usize) {
    if *of == story {
        return;
    }
    let own = if story == 0 { main.remove(&place).unwrap_or_default() } else { T::default() };
    let left = std::mem::replace(state, own);
    if std::mem::replace(of, story) == 0 {
        main.insert(place, left);
    }
}

/// Leaves out the number of each paragraph that its list counts to by itself, and gives the
/// paragraph, the characters and the formatting (its first character's) of each right-aligned
/// marker. `text` is the story's text, and `spans` holds its characters in runs of one formatting.
/// Each of `paras` has its list, whether its marker is text that ends at its first tab, and whether
/// the marker is right-aligned.
pub(crate) fn settle<'p, C: Copy + Default>(
    text: &str,
    spans: &[(String, C)],
    paras: impl Iterator<Item = (&'p mut Option<ParaList>, bool, bool)>,
) -> Vec<(usize, String, C)> {
    let mut right = vec![];
    let mut spans = spans
        .iter()
        .scan(0, |end, (s, chars)| {
            *end += s.len();
            Some((*end, *chars))
        })
        .peekable();
    // A numbered paragraph is given its number only where the list counts to another one.
    let (mut counts, mut lines, mut at) = (ListCounts::default(), text.split('\n'), 0);
    for (i, (para_list, marker_tab, right_marker)) in paras.enumerate() {
        let line = lines.next().unwrap_or_default();
        let empty = line.is_empty();
        if let Some(list) = para_list {
            let mut next = counts;
            ParaList::next_marker(Some(list.starting_at(None)), empty, &mut next);
            if empty || next.0.get(list.depth() - 1).copied() == list.start {
                list.start = None;
            }
        }
        let marker = ParaList::next_marker(*para_list, empty, &mut counts);
        if right_marker {
            while spans.next_if(|&(end, _)| end <= at).is_some() {}
            // A marker placed as text ends at the paragraph's first tab.
            let text = marker.or_else(|| line.split('\t').next().filter(|_| marker_tab).map(str::to_string));
            right.push((i, text.unwrap_or_default(), spans.peek().map(|&(_, chars)| chars).unwrap_or_default()));
        }
        at += line.len() + 1;
    }
    right
}

/// The tab stop that takes the text after a marker placed as text (`marker_tab`) to the start
/// indent, at `left`, when the first line hangs (`first`) before it; both in twips.
pub(crate) fn marker_stop(marker_tab: bool, first: f64, left: f64) -> Option<TabStop> {
    // No tab stop is before the frame's edge, where a negative start indent is.
    (marker_tab && first < 0.0).then(|| TabStop {
        position: (left.max(0.0) / 20.0).min(1296.0),
        align: TabAlign::Left,
        leader: String::new(),
        align_on: '.',
    })
}

/// The number that [`NumberStyle::format`] writes as `text` in `style`, except for its zeros before the
/// number and the case of its letters. None: it writes none that way ("AB", "IIII", "+7").
fn number_of(text: &str, style: NumberStyle) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    let is_written = |n: &u32| style.format(*n).trim_start_matches('0').eq_ignore_ascii_case(text.trim_start_matches('0'));
    // Large letter and roman numbers are written in Arabic digits.
    if let Some(number) = text.parse().ok().filter(is_written) {
        return Some(number);
    }
    let digit = |c: char| match c.to_ascii_uppercase() {
        'M' => Some(1000),
        'D' => Some(500),
        'C' => Some(100),
        'L' => Some(50),
        'X' => Some(10),
        'V' => Some(5),
        'I' => Some(1),
        _ => None,
    };
    let number = match style {
        // Digits are read above.
        NumberStyle::Arabic | NumberStyle::TwoDigits | NumberStyle::ThreeDigits => return None,
        NumberStyle::UpperLetters | NumberStyle::LowerLetters => {
            let letter = text.chars().next()?.to_ascii_uppercase();
            let of = u32::from(letter).checked_sub(u32::from('A')).filter(|n| *n < 26)?;
            let round = u32::try_from(text.len()).ok()?.checked_sub(1)?;
            round.checked_mul(26)?.checked_add(of + 1)?
        }
        NumberStyle::UpperRoman | NumberStyle::LowerRoman => {
            let (mut number, mut largest) = (0_u32, 0);
            for c in text.chars().rev() {
                let value = digit(c)?;
                number = if value < largest { number.checked_sub(value)? } else { number.checked_add(value)? };
                largest = largest.max(value);
            }
            number
        }
    };
    Some(number).filter(is_written)
}

/// The symbol font that `font` names. Wingdings 2 and 3 are both "Wingdings 2": [`bullet`] knows no
/// code of either.
pub(crate) fn symbol_font(font: &str) -> Option<&'static str> {
    Some(match font.to_ascii_lowercase().as_str() {
        "symbol" | "symbolmt" | "symbol mt" => "Symbol",
        "wingdings" | "wingdings-regular" => "Wingdings",
        "wingdings 2" | "wingdings2" | "wingdings 3" | "wingdings3" => "Wingdings 2",
        "webdings" => "Webdings",
        _ => return None,
    })
}

/// Does the marker `text` hold only spaces (no-break spaces and a symbol font's code for one
/// included), or nothing?
fn blank(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace() || c == '\u{F020}')
}

/// The bullet of VectorCraft's lists that stands for the bullet character `text` in font `font`,
/// and whether they are alike; None: the character is placed as it is. The characters of symbol
/// fonts, whose codes are not what they draw (Symbol's and Wingdings' dots, circles and squares),
/// are looked up by font and code, and the ones without a bullet of their own (arrows, check marks,
/// Symbol's letters and card suits, Wingdings 2 and 3) are dots.
fn bullet(text: &str, font: &str) -> Option<(Bullet, bool)> {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
    let private = ('\u{F000}'..='\u{F0FF}').contains(&c);
    let family = symbol_font(font);
    if private || (u32::from(c) < 0x100 && family.is_some()) {
        // A code whose symbol font isn't named is Symbol's dot or dash, or one of Wingdings'.
        let bullet = match (family, u32::from(c) & 0xFF) {
            (Some("Symbol") | None, 0xB7) => Some(Bullet::Dot),
            (Some("Symbol") | None, 0x2D) => Some(Bullet::Dash),
            (Some("Wingdings") | None, 0x6E | 0x6F | 0x71 | 0xA7 | 0xA8) => Some(Bullet::Square),
            (Some("Wingdings") | None, 0xA1) => Some(Bullet::Circle),
            (Some("Wingdings") | None, 0x6C | 0x9E | 0x9F) | (Some("Webdings"), 0x6E) => Some(Bullet::Dot),
            _ => None,
        };
        return Some(bullet.map_or((Bullet::Dot, false), |b| (b, true)));
    }
    let bullet = match c {
        '\u{2022}' | '\u{25CF}' | '\u{B7}' => Bullet::Dot,
        '\u{25E6}' | '\u{25CB}' => Bullet::Circle,
        // Word's second-level bullet.
        'o' if font.get(.."Courier New".len()).is_some_and(|f| f.eq_ignore_ascii_case("Courier New")) => Bullet::Circle,
        '\u{25AA}' | '\u{25A0}' => Bullet::Square,
        '-' | '\u{2013}' | '\u{2014}' => Bullet::Dash,
        _ => return None,
    };
    Some((bullet, true))
}

/// `n`'s child `name`'s value as a whole number.
fn number(n: &El, name: &str) -> Option<u32> {
    child(n, name).and_then(|c| attr(c, "val")).and_then(|v| v.trim().parse().ok())
}

/// `n`'s child `name`'s value as a style id.
fn style_id(n: &El, name: &str) -> Option<String> {
    child(n, name).and_then(|c| attr(c, "val")).filter(|v| v.len() <= MAX_STYLE_ID).map(str::to_string)
}

/// The list level `n`'s attribute `w:ilvl` gives, 0 to 8.
fn level_index(n: &El) -> Option<usize> {
    attr(n, "ilvl").and_then(|v| v.trim().parse::<usize>().ok()).filter(|l| *l < LIST_LEVELS)
}

/// The number format of level `lvl`: its first `w:numFmt`, which is inside a compatibility block
/// when the format is `custom` (001, 002, 003).
fn format(lvl: &El) -> Format {
    lvl.descendants().find(|n| local(n) == Some("numFmt")).map_or(Format::Number(NumberStyle::Arabic), number_format)
}

/// The number format the `w:numFmt` element `n` gives.
pub(super) fn number_format(n: &El) -> Format {
    Format::Number(match attr(n, "val") {
        Some("bullet") => return Format::Bullet,
        Some("none") => return Format::None,
        Some("upperLetter") => NumberStyle::UpperLetters,
        Some("lowerLetter") => NumberStyle::LowerLetters,
        Some("upperRoman") => NumberStyle::UpperRoman,
        Some("lowerRoman") => NumberStyle::LowerRoman,
        Some("decimalZero") => NumberStyle::TwoDigits,
        Some("custom") if attr(n, "format").is_some_and(|f| f.starts_with("001,")) => NumberStyle::ThreeDigits,
        Some("decimal") | None => NumberStyle::Arabic,
        Some(_) => return Format::Other,
    })
}

/// The text of level `lvl` without control characters, cut at the last character, or `%` and its
/// digit, that ends within [`MAX_MARKER`] bytes.
fn level_text(lvl: &El) -> String {
    let mut out = String::new();
    for c in child(lvl, "lvlText").and_then(|t| attr(t, "val")).unwrap_or_default().chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > MAX_MARKER {
            if matches!(c, '1'..='9') && out.ends_with('%') {
                out.pop();
            }
            break;
        }
        out.push(c);
    }
    out.shrink_to_fit();
    out
}

impl Reader<'_> {
    /// The list definitions and instances of the numbering part.
    pub(super) fn numbering(&mut self, doc: &El) {
        let id = |n: &El, name: &str| attr(n, name).and_then(|v| v.trim().parse::<u32>().ok());
        let mut ids: HashMap<u32, usize> = HashMap::new();
        // The definition of each numbering style.
        let mut styles: HashMap<String, usize> = HashMap::new();
        for n in doc.elements().filter(|n| local(n) == Some("abstractNum")) {
            let Some(id) = id(n, "abstractNumId").filter(|id| !ids.contains_key(id)) else { continue };
            let (style, stands_for) = (style_id(n, "styleLink"), style_id(n, "numStyleLink"));
            let text = [&style, &stands_for].into_iter().flatten().map(String::len).sum::<usize>();
            if !self.lists.keep(size_of::<(Definition, u32, usize, String, usize)>() + text) {
                break;
            }
            let levels = self.levels(n);
            let at = self.lists.definitions.len();
            if let Some(s) = style {
                styles.entry(s).or_insert(at);
            }
            ids.insert(id, at);
            self.lists.definitions.push(Definition { levels, stands_for, ..Definition::default() });
        }
        for n in doc.elements().filter(|n| local(n) == Some("num")) {
            // Paragraphs in no list name number 0.
            let Some(num_id) = id(n, "numId").filter(|id| *id != 0 && !self.lists.num_ids.contains_key(id)) else { continue };
            let Some(&definition) = number(n, "abstractNumId").and_then(|d| ids.get(&d)) else { continue };
            // A definition that stands for a numbering style's list has no levels of its own.
            let of_style = self.lists.definitions.get(definition).filter(|d| d.levels.is_empty()).and_then(|d| d.stands_for.as_ref());
            let definition = of_style.and_then(|s| styles.get(s)).copied().unwrap_or(definition);
            if !self.lists.keep(size_of::<(Num, u32, usize)>()) {
                break;
            }
            let mut num = Num { definition, starts: [None; LIST_LEVELS], started: [false; LIST_LEVELS], story: 0, levels: vec![] };
            for over in n.elements().filter(|n| local(n) == Some("lvlOverride")) {
                if let Some(start) = level_index(over).and_then(|i| num.starts.get_mut(i)) {
                    *start = start.or(number(over, "startOverride"));
                }
                for level in self.levels(over) {
                    if !num.levels.iter().any(|l| l.index == level.index) {
                        num.levels.push(level);
                    }
                }
            }
            num.levels.shrink_to_fit();
            self.lists.num_ids.insert(num_id, self.lists.nums.len());
            self.lists.nums.push(num);
        }
    }

    /// The levels that are `n`'s children, the first of each index.
    fn levels(&mut self, n: &El) -> Vec<Level> {
        let mut levels: Vec<Level> = vec![];
        for lvl in n.elements().filter(|n| local(n) == Some("lvl")) {
            let Some(index) = level_index(lvl).filter(|i| !levels.iter().any(|l| l.index == *i)) else { continue };
            let (text, style) = (level_text(lvl), style_id(lvl, "pStyle"));
            if !self.lists.keep(size_of::<Level>() + text.len() + style.as_ref().map_or(0, String::len)) {
                break;
            }
            levels.push(Level {
                index,
                start: number(lvl, "start").unwrap_or(0),
                format: format(lvl),
                text,
                picture: number(lvl, "lvlPicBulletId"),
                suffix: match child(lvl, "suff").and_then(|s| attr(s, "val")) {
                    Some("space") => " ",
                    Some("nothing") => "",
                    _ => "\t",
                },
                right: child(lvl, "lvlJc").and_then(|j| attr(j, "val")).is_some_and(|v| matches!(v, "right" | "end")),
                legal: if child(lvl, "isLgl").is_some_and(on) { Legal::All } else { Legal::No },
                restart: number(lvl, "lvlRestart").map(|r| r as usize),
                style,
                para: child(lvl, "pPr").map(para_props).unwrap_or_default(),
                run: child(lvl, "rPr").map(|r| self.run_props(r)).unwrap_or_default(),
            });
        }
        // Only the levels counted by [`Lists::keep`] take memory.
        levels.shrink_to_fit();
        levels
    }

    /// The list the paragraph properties `ppr` give: a paragraph style's (`style`: its id), whose
    /// level is the one that names the style, or a paragraph's own.
    pub(super) fn num_props(&self, ppr: &El, style: Option<&str>) -> NumProps {
        let Some(n) = child(ppr, "numPr") else { return NumProps::default() };
        let level = number(n, "ilvl").map(|l| (l as usize).min(LIST_LEVELS - 1));
        let Some(id) = child(n, "numId").map(|_| number(n, "numId").and_then(|id| self.lists.num_ids.get(&id)).copied()) else {
            return NumProps { num: None, level };
        };
        let of_style = style
            .zip(id)
            .and_then(|(style, id)| (0..LIST_LEVELS).find(|&l| self.lists.level(id, l).is_some_and(|l| l.style.as_deref() == Some(style))));
        NumProps { num: Some(id), level: of_style.or(level) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader with the lists of a numbering part holding `inside`.
    fn reader(inside: &str) -> Reader<'static> {
        let xml = format!(r#"<w:numbering xmlns:w="{}">{inside}</w:numbering>"#, super::super::W[0]);
        let mut r = Reader::default();
        r.numbering(&super::super::parse(&xml, "word/numbering.xml", "file.place").unwrap());
        r
    }

    #[test]
    fn list_definitions_past_the_bytes_kept_are_ignored() {
        let definition = |i: usize| format!(r#"<w:abstractNum w:abstractNumId="{i}"><w:lvl w:ilvl="0"/></w:abstractNum>"#);
        // One definition more than fits, each taking at least a level.
        let many = MAX_LISTS / size_of::<Level>() + 1;
        let r = reader(&(0..many).map(definition).collect::<String>());
        assert!(r.lists.kept <= MAX_LISTS, "{} bytes kept", r.lists.kept);
        assert!(!r.lists.definitions.is_empty() && r.lists.definitions.len() < many, "{} of {many} definitions", r.lists.definitions.len());
        let spare = |levels: &Vec<Level>| levels.capacity() - levels.len();
        assert_eq!(r.lists.definitions.iter().map(|d| spare(&d.levels)).sum::<usize>(), 0, "room for levels that aren't counted");
        // The levels that list instances replace count toward the same total.
        let num = |i: usize| {
            format!(r#"<w:num w:numId="{i}"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:lvl w:ilvl="0"/></w:lvlOverride></w:num>"#)
        };
        let r = reader(&format!("{}{}", definition(0), (1..=many).map(num).collect::<String>()));
        assert!(r.lists.kept <= MAX_LISTS, "{} bytes kept", r.lists.kept);
        assert!(!r.lists.nums.is_empty() && r.lists.nums.len() < many, "{} of {many} instances", r.lists.nums.len());
        assert_eq!(r.lists.nums.iter().map(|n| spare(&n.levels)).sum::<usize>(), 0, "room for levels that aren't counted");
        assert_eq!(r.lists.warnings("Word document"), [list_limit_warning("Word document", MAX_LISTS)]);
        assert_eq!(reader(&definition(0)).lists.warnings("Word document"), Vec::<String>::new());
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn list_warning_keeps_the_budget_used_before_later_parts() {
        use super::super::{W, parse, text};

        let xml = format!(r#"<w:numbering xmlns:w="{}"><w:abstractNum w:abstractNumId="0"/></w:numbering>"#, W[0]);
        let doc = parse(&xml, "word/numbering.xml", "test").unwrap();
        limits::reading_package(0, || {
            limits::unpacked("word/numbering.xml", xml.len());
            let mut r = Reader { lists: Lists { kept: MAX_LISTS, ..Lists::default() }, ..Reader::default() };
            r.numbering(&doc);
            assert!(r.lists.definitions.is_empty());
            limits::unpacked("word/styles.xml", text::MAX_TEXT);
            assert!(limits::count(MAX_LISTS) > MAX_LISTS);
            assert_eq!(r.lists.warnings("Word document"), [list_limit_warning("Word document", MAX_LISTS)]);
            Ok(())
        })
        .unwrap();
    }

    /// List definitions past one chunk's are read while there is memory. Without it the document opens
    /// without them, with the warning of a document of one chunk.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn list_definitions_past_one_chunk_are_left_out_without_free_memory() {
        use vectorcraft_doc::source::with_free;

        let read = |free: u64| {
            with_free(Some(free), None, || {
                limits::reading(2 * super::super::text::MAX_TEXT as u64, || {
                    let mut lists = Lists::default();
                    let kept = [MAX_LISTS, 1].map(|bytes| lists.keep(bytes));
                    Ok((kept, lists.warnings("Word document")))
                })
            })
            .map_err(|e| e.to_string())
        };
        assert_eq!(read(0), Ok(([true, false], vec![list_limit_warning("Word document", MAX_LISTS)])));
        assert_eq!(read(1 << 40), Ok(([true, true], vec![])));
    }

    #[test]
    fn a_number_is_read_back_as_its_style_writes_it() {
        for style in NumberStyle::ALL {
            for number in [1, 4, 26, 27, 49, 999, 3999, 4000, 4001, u32::MAX] {
                assert_eq!(number_of(&style.format(number), style), Some(number), "{number} in {style:?}");
            }
        }
        // A smaller number in digits is no letter or roman number.
        for style in [NumberStyle::UpperLetters, NumberStyle::LowerLetters, NumberStyle::UpperRoman, NumberStyle::LowerRoman] {
            assert_eq!(number_of("3999", style), None, "{style:?}");
        }
        // Neither is a text that is only like a number.
        let (upper, lower, roman) = (NumberStyle::UpperLetters, NumberStyle::LowerLetters, NumberStyle::UpperRoman);
        for (style, text) in [(upper, "AB"), (lower, "ab"), (roman, "IC"), (roman, "IIII"), (roman, ""), (NumberStyle::Arabic, "+7")] {
            assert_eq!(number_of(text, style), None, "{text:?} in {style:?}");
        }
        // Zeros before a number and the case of letters make no other number.
        let others = [(NumberStyle::Arabic, "05"), (NumberStyle::TwoDigits, "5"), (upper, "e"), (lower, "E"), (roman, "v")];
        for (style, text) in others {
            assert_eq!(number_of(text, style), Some(5), "{text:?} in {style:?}");
        }
        for (text, style, number) in [
            ("IV", NumberStyle::LowerRoman, Some(4)),
            ("B", NumberStyle::LowerLetters, Some(2)),
            ("07", NumberStyle::Arabic, Some(7)),
            ("7", NumberStyle::TwoDigits, Some(7)),
            ("iiii", NumberStyle::LowerRoman, None),
            ("", NumberStyle::LowerRoman, None),
            ("ab", NumberStyle::LowerLetters, None),
        ] {
            assert_eq!(number_of(text, style), number, "{text:?} in {style:?}");
        }
    }

    #[test]
    fn level_text_and_markers_are_cut_and_levels_past_the_ninth_are_ignored() {
        let long = "é".repeat(1000);
        let mut r = reader(&format!(
            concat!(
                r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="{}"/></w:lvl>"#,
                r#"<w:lvl w:ilvl="1"><w:start w:val="3999"/><w:numFmt w:val="upperLetter"/><w:lvlText w:val="{}"/></w:lvl>"#,
                r#"<w:lvl w:ilvl="9"><w:lvlText w:val="%1."/></w:lvl><w:lvl w:ilvl="99999999999999999999"/></w:abstractNum>"#,
                r#"<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#
            ),
            long,
            "%2".repeat(1000)
        ));
        assert_eq!(r.lists.definitions[0].levels.len(), 2);
        assert_eq!(r.lists.marker(0, 0, None, &[]).unwrap().text, "é".repeat(MAX_MARKER / 2));
        let letters = NumberStyle::UpperLetters.format(3999);
        assert_eq!(r.lists.marker(0, 1, None, &[]).unwrap().text, letters.repeat(MAX_MARKER / letters.len()), "only whole numbers that fit");
        assert!(r.lists.marker(0, 9, None, &[]).is_none());
        // The last byte that fits is the `%` of a number.
        let filler = "x".repeat(MAX_MARKER - 1);
        let mut r = reader(&format!(
            concat!(
                r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:lvlText w:val="{}%1"/></w:lvl></w:abstractNum>"#,
                r#"<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#
            ),
            filler
        ));
        assert_eq!(r.lists.marker(0, 0, None, &[]).unwrap().text, filler, "a number is cut with its `%`");
    }

    #[test]
    fn bullet_characters_are_the_nearest_list_bullet() {
        for (text, font, expected) in [
            ("\u{F0B7}", "Symbol", Some((Bullet::Dot, true))),
            ("o", "Courier New", Some((Bullet::Circle, true))),
            ("\u{F0A7}", "Wingdings", Some((Bullet::Square, true))),
            ("\u{A7}", "Wingdings", Some((Bullet::Square, true))),
            ("\u{F0D8}", "Wingdings", Some((Bullet::Dot, false))),
            ("n", "Wingdings", Some((Bullet::Square, true))),
            ("\u{F0A1}", "Wingdings", Some((Bullet::Circle, true))),
            ("\u{F0A7}", "Calibri", Some((Bullet::Square, true))),
            // A clock face, a club, a diamond, a Greek letter, a triangle and a disk.
            ("\u{F0B7}", "Wingdings", Some((Bullet::Dot, false))),
            ("\u{F0A7}", "Symbol", Some((Bullet::Dot, false))),
            ("\u{F0A8}", "Symbol", Some((Bullet::Dot, false))),
            ("l", "Symbol", Some((Bullet::Dot, false))),
            ("\u{F071}", "Wingdings 3", Some((Bullet::Dot, false))),
            ("n", "Webdings", Some((Bullet::Dot, true))),
            ("*", "Symbola", None),
            ("-", "Symbol", Some((Bullet::Dash, true))),
            ("\u{F0B7}", "", Some((Bullet::Dot, true))),
            ("-", "Calibri", Some((Bullet::Dash, true))),
            ("\u{25CB}", "", Some((Bullet::Circle, true))),
            ("o", "Arial", None),
            ("\u{2713}", "Arial", None),
            ("--", "Arial", None),
            ("", "Symbol", None),
        ] {
            assert_eq!(bullet(text, font), expected, "{text:?} in {font}");
        }
    }
}
