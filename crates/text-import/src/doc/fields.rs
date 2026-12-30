//! The fields of a Word 97-2003 document: which of its text is a field's instructions, and is not placed.
//!
//! - A field goes from a U+0013 to a U+0015, and its instructions go to the U+0014 between them, or to its
//!   end when it has no result (\[MS-DOC\] §2.8.25). Fields nest in each other. The specification requires
//!   a field to have an end, so a U+0013 with neither a U+0014 nor a U+0015 in its story starts no field,
//!   and the text after it is placed, as in a `.docx` document. A story is the main text, a text box, a
//!   note, a header or a footer.
//! - Tracked changes can delete some characters of a field and not the others. A deleted U+0014 or U+0015
//!   still ends the instructions of its field, whose other text is placed. A deleted U+0013 hides no text
//!   that is not deleted. Pairing first ignores deletions, then starts over at the first field without an
//!   end and keeps the earlier pairs. In the second pass, a kept U+0014 or U+0015 skips open deleted starts.
//!   A kept U+0014 serves as the enclosing field's separator if it needs one. A kept U+0015 can pass a
//!   skipped field's separator to the enclosing field if it has none.
//! - A field in the results of [`MAX_FIELDS`] others is left out with its result. One that its story doesn't
//!   end hides only its instructions, and is not one of the others.
//!
//! What a deleted character does to a field, and how many fields nest, are VectorCraft's own rules.
//!
//! - <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/751b09bb-72f0-45ef-8e87-666dea68219f>

use std::num::NonZeroU32;
use std::ops::Range;

use super::merged::MAX_READ;
use super::{Char, MAX_FIELDS, Reader, Run, limits, run_at};

/// A field, by the places of its characters in the text. The two after the first are never at its start.
#[derive(Debug, PartialEq)]
struct Field {
    begin: u32,
    separator: Option<NonZeroU32>,
    end: Option<NonZeroU32>,
}

/// What a U+0013 of the text starts.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Begun {
    /// No field.
    Nothing,
    /// A field with a result.
    Result,
    /// A field without one, or nested too deep.
    LeftOut,
}

/// The fields of the story a [`Reader`] reads.
#[derive(Default)]
pub(super) struct Fields {
    /// In the order they begin.
    story: Vec<Field>,
    /// How far they are read.
    open: Open,
    /// Where the last story they have been looked for in ends.
    found: usize,
    /// The bytes of properties read for them in all stories.
    read: usize,
}

impl Fields {
    /// Is the character `at` of the text in a field's instructions, or in a field nested too deep?
    pub(super) fn hides(&self, at: usize) -> bool {
        self.open.hides(at)
    }

    /// Starts the field whose U+0013 is the character `at` of the text, which is after the last one asked for.
    pub(super) fn begin(&mut self, at: usize) -> Begun {
        self.open.begin(&self.story, at)
    }

    /// The fields open after the last one that began, to look ahead in the story from there with
    /// [`Self::begin_ahead`].
    pub(super) fn open(&self) -> Open {
        self.open.clone()
    }

    /// [`Self::begin`] for a look ahead, whose open fields are `open`.
    pub(super) fn begin_ahead(&self, open: &mut Open, at: usize) {
        open.begin(&self.story, at);
    }
}

/// The fields open at a character of a story.
#[derive(Clone, Default)]
pub(super) struct Open {
    /// The first field of the story that doesn't begin before the last character asked for.
    next: usize,
    /// The ends of the fields around the last one that began, the outermost one first.
    around: Vec<usize>,
    /// The text before this character is left out with a field.
    until: usize,
}

impl Open {
    /// [`Fields::hides`].
    pub(super) fn hides(&self, at: usize) -> bool {
        at < self.until
    }

    /// [`Fields::begin`] for the fields `story`.
    fn begin(&mut self, story: &[Field], at: usize) -> Begun {
        while story.get(self.next).is_some_and(|field| (field.begin as usize) < at) {
            self.next += 1;
        }
        let Some(field) = story.get(self.next).filter(|field| field.begin as usize == at) else { return Begun::Nothing };
        let place = |at: Option<NonZeroU32>| at.map(|at| at.get() as usize);
        let (separator, end) = (place(field.separator), place(field.end));
        let Some(instructions) = separator.or(end) else { return Begun::Nothing };
        while self.around.pop_if(|end| *end < at).is_some() {}
        let deep = self.around.len() >= MAX_FIELDS;
        let until = if deep { end.unwrap_or(instructions) } else { instructions };
        self.until = self.until.max(until);
        if !deep {
            self.around.extend(end);
        }
        if deep || separator.is_none() { Begun::LeftOut } else { Begun::Result }
    }
}

/// The field characters of the story `story` of `text`, each with its place in the text.
fn field_chars(text: &[Char], story: Range<usize>) -> impl Iterator<Item = (usize, &Char)> {
    let chars = text.get(story.clone()).unwrap_or_default();
    (story.start..).zip(chars).filter(|(_, ch)| matches!(ch.0, '\u{13}'..='\u{15}'))
}

/// Pairs the field characters `chars` using their positions and deletion flags. A kept separator or end
/// skips open deleted starts. The enclosing field takes the current separator if it has none. If the
/// current character ends a field with no separator, the field takes the outermost skipped separator.
fn pair(chars: impl Iterator<Item = (usize, char, bool)>) -> Vec<Field> {
    let mut fields: Vec<Field> = vec![];
    let mut open: Vec<(u32, bool)> = vec![];
    for (at, c, deleted) in chars {
        // A text has fewer characters than its file has bytes, whose places are 32-bit numbers.
        let at = u32::try_from(at).unwrap_or(u32::MAX);
        if c == '\u{13}' {
            open.push((fields.len() as u32, deleted));
            fields.push(Field { begin: at, separator: None, end: None });
            continue;
        }
        let mut separator = None;
        while let Some((i, _)) = open.pop_if(|(_, start_deleted)| *start_deleted && !deleted) {
            separator = fields.get(i as usize).and_then(|field| field.separator).or(separator);
        }
        let Some(field) = open.last().and_then(|&(i, _)| fields.get_mut(i as usize)) else { continue };
        let ends = c == '\u{15}';
        if ends {
            field.separator = field.separator.or(separator);
            field.end = NonZeroU32::new(at);
            open.pop();
        } else {
            field.separator = field.separator.or(NonZeroU32::new(at));
        }
    }
    fields
}

impl Reader<'_> {
    /// Finds the fields of `story` in `text` once per story. Keeps the first pass's fields before the first
    /// field without an end and pairs the rest again using revision flags. `chpx` and `papx` are the runs of
    /// character and paragraph properties, and `ends` identifies paragraph ends.
    pub(super) fn find_fields(&mut self, text: &[Char], story: Range<usize>, chpx: &[Run], papx: &[Run], ends: impl Fn(&Char) -> bool) {
        if story.start < self.fields.found {
            return;
        }
        self.fields.found = story.end;
        self.fields.open.next = 0;
        self.fields.story = pair(field_chars(text, story.clone()).map(|(at, ch)| (at, ch.0, false)));
        if let Some((first, field)) = self.fields.story.iter().enumerate().find(|(_, field)| field.end.is_none()) {
            let start = field.begin as usize;
            self.fields.story.truncate(first);
            self.fields.story.shrink_to_fit();
            // The properties read here don't count toward those of the tables' marks.
            std::mem::swap(&mut self.cells.read, &mut self.fields.read);
            // The end of the last character's paragraph: the last one of a story ends with it.
            let (mut end, last) = (start, story.end.saturating_sub(1));
            let chars = field_chars(text, start..story.end).map(|(at, ch)| {
                if end <= at {
                    end = (at..last).find(|i| text.get(*i).is_some_and(&ends)).unwrap_or(last);
                }
                (at, ch.0, self.deleted_field_char(ch, text.get(end).unwrap_or(ch), chpx, papx))
            });
            let fields = pair(chars);
            self.fields.story.extend(fields);
            std::mem::swap(&mut self.cells.read, &mut self.fields.read);
        }
    }

    /// Is the field character `ch`, whose paragraph `end` ends, deleted? Not when the properties read so far
    /// are more than [`MAX_READ`].
    fn deleted_field_char(&mut self, ch: &Char, end: &Char, chpx: &[Run], papx: &[Run]) -> bool {
        if limits::left_out(self.cells.read, MAX_READ) {
            return false;
        }
        // `deleted` counts the other properties that it reads.
        let paragraph = run_at(papx, end.1).and_then(|i| papx.get(i));
        self.cells.read += paragraph.map_or(0, |r| r.grpprl.len()) + self.modifier(end.3).map_or(0, |m| m.para.len());
        self.deleted(ch, end, chpx, papx)
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::super::Sheet;
    use super::*;

    #[test]
    fn field_characters_pair_from_the_innermost_field_on() {
        let field = |begin, separator, end| Field { begin, separator: NonZeroU32::new(separator), end: NonZeroU32::new(end) };
        let paired = |chars: &str| pair(chars.chars().enumerate().map(|(at, c)| (at, c, false)));
        assert_eq!(paired("\u{13}\u{14}\u{15}\u{13}\u{15}"), [field(0, 1, 2), field(3, 0, 4)]);
        assert_eq!(paired("\u{13}\u{13}\u{15}\u{14}\u{15}"), [field(0, 3, 4), field(1, 0, 2)]);
        // The first separator of a field counts, and characters without a field don't.
        assert_eq!(paired("\u{14}\u{15}\u{13}\u{14}\u{14}"), [field(2, 3, 0)]);
        assert_eq!(paired("\u{13}\u{13}\u{14}\u{15}"), [field(0, 0, 0), field(1, 2, 3)]);
    }

    #[test]
    fn a_kept_separator_takes_precedence_over_a_deleted_fields_separator() {
        let paired = |chars: &str, deleted: Range<usize>| pair(chars.chars().enumerate().map(|(at, c)| (at, c, deleted.contains(&at))));
        let field = |begin, separator, end| Field { begin, separator: NonZeroU32::new(separator), end: NonZeroU32::new(end) };
        assert_eq!(paired("\u{13}\u{13}\u{14}\u{14}\u{15}", 1..3), [field(0, 3, 4), field(1, 2, 0)]);
        assert_eq!(paired("\u{13}\u{13}\u{14}\u{15}", 1..3), [field(0, 2, 3), field(1, 2, 0)]);
        assert_eq!(paired("\u{13}\u{14}\u{13}\u{14}\u{15}", 2..4), [field(0, 1, 4), field(2, 3, 0)]);
    }

    /// Where the first field ends in a story of a kept start, separators, a deleted start and an end, and how
    /// many bytes of properties are then counted for the tables' marks, which start at `cells`. The `before`
    /// characters before the deleted start are paragraphs with 64 KB of properties each.
    fn first_end(before: usize, cells: usize) -> (Option<u32>, usize) {
        // A sprmTDefTable without cells, and sprmCFRMarkDel.
        let mut shared = vec![0u8; SHARED];
        shared[..4].copy_from_slice(&[0x08, 0xD6, 0xFD, 0xFF]);
        let deleted = [0x00, 0x08, 1];
        let chars = std::iter::once('\u{13}').chain(std::iter::repeat_n('\u{14}', before - 1)).chain(['\u{13}', '\u{15}']);
        let text: Vec<Char> = chars.zip(0..).map(|(c, fc)| (c, fc, 1, 0)).collect();
        let run = |start: usize, end: usize, grpprl| Run { start: start as u32, end: end as u32, istd: 0, grpprl: Cow::Borrowed(grpprl) };
        let (chpx, papx) = ([run(before, before + 1, &deleted)], [run(0, before, &shared)]);
        let sheet = Sheet::default();
        let mut reader = Reader::new(&sheet, &[], &[]);
        reader.cells.read = cells;
        reader.find_fields(&text, 0..text.len(), &chpx, &papx, |_| true);
        (reader.fields.story[0].end.map(NonZeroU32::get), reader.cells.read)
    }

    /// The bytes of properties of each paragraph of [`first_end`].
    const SHARED: usize = 1 << 16;

    #[test]
    fn no_field_characters_are_deleted_after_the_most_bytes_of_properties() {
        let most = MAX_READ / SHARED;
        // The end belongs to the first field when the start before it is deleted, and otherwise to that start.
        assert_eq!(first_end(most, 0), (Some(most as u32 + 1), 0));
        assert_eq!(first_end(most + 1, 0), (None, 0));
    }

    #[test]
    fn the_properties_read_for_fields_count_apart_from_those_of_table_marks() {
        assert_eq!(first_end(2, MAX_READ + 1), (Some(3), MAX_READ + 1));
    }
}
