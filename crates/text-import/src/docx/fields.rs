//! The complex fields of a Word document (`w:fldChar`, ECMA-376 Part 1 §17.16.18): which of its text is
//! a field's codes, and is not placed.
//!
//! - A field's codes go from its `begin` to its `separate`, or to its `end` when it has no result. Fields
//!   nest in each other.
//! - A field that no `end` closes before its story ends is no field: §17.16.18 reads the story as if the
//!   field's characters did not exist, without the codes in `w:instrText`, which is never placed. A story is
//!   the main text, a text box, a note, a header or a footer.
//! - The field characters of a table cell that is left out ([`super::merged`]) count for the fields around
//!   it: a field can go from its codes to its result there, or end there. The codes of a field that begins in
//!   a cell merged into another go on after the cell. One that begins in a deleted cell or row hides no text
//!   after it. Either has its other characters after the cell too, unless its end is then missing for a
//!   field around the cell. These are VectorCraft's own rules.
//! - Field characters in deleted text (`w:del`, `w:moveFrom`) and in what is nested too deep to be read do
//!   not count.
//! - Of content in several forms ([`super::alternate`]), the characters of the form taken count. In a run
//!   whose first forms are pictures or symbols, the fields are paired with the characters of each form that
//!   can be taken when those can't be read, and only the ones of the form taken are then read.
//!
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.fieldchar>

use std::collections::HashSet;

use super::alternate::{self, contents};
use super::merged::{Content, word_rows};
use super::{El, MAX_DEPTH, Reader, attr, child, items, local};

/// Where the field characters added to the steps of a story are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// In text that is read.
    Read,
    /// In a merged cell, which is left out.
    Covered,
    /// In a deleted row or cell.
    Deleted,
}

/// What a story has, as its fields see it.
#[derive(Clone, Copy)]
enum Step<'a> {
    /// A field character. true: it is in a deleted row or cell.
    Char(&'a El, bool),
    /// The start of a row or a cell that is left out. true: it is a deleted one.
    Out(bool),
    /// Its end.
    In,
}

/// Adds the field characters that [`Reader::block`] comes to in `n`, and those of the cells it leaves out.
/// `part`: where `n` is.
fn blocks<'a>(n: &'a El, depth: usize, part: Part, steps: &mut Vec<Step<'a>>) {
    if depth > MAX_DEPTH {
        return;
    }
    for c in contents(n) {
        match local(c) {
            Some("p") => inline(c, depth + 1, part, steps),
            Some("tbl") => {
                for content in word_rows(c, depth).into_iter().flatten() {
                    if let Content::Placed(cell) = content {
                        blocks(cell, depth + 1, part, steps);
                    } else {
                        steps.push(Step::Out(matches!(content, Content::Deleted(_))));
                        left_out(content, depth, part, steps);
                        steps.push(Step::In);
                    }
                }
            }
            Some("sdt") => {
                if let Some(content) = child(c, "sdtContent") {
                    blocks(content, depth + 1, part, steps);
                }
            }
            Some("customXml" | "ins" | "moveTo") => blocks(c, depth + 1, part, steps),
            _ => {}
        }
    }
}

/// Adds the field characters of the `content` of a table at `depth` that is left out: none of a cell that is
/// placed. `part`: where the table is.
fn left_out<'a>(content: Content<'a>, depth: usize, part: Part, steps: &mut Vec<Step<'a>>) {
    let (n, part) = match content {
        Content::Placed(_) => return,
        Content::Covered(n) | Content::Across(n) => (n, if part == Part::Deleted { part } else { Part::Covered }),
        Content::Deleted(n) => (n, Part::Deleted),
    };
    match local(n) {
        Some("tr") => {
            for cell in items(n, "tc", depth) {
                blocks(cell, depth + 1, part, steps);
            }
        }
        Some("tc") => blocks(n, depth + 1, part, steps),
        // DrawingML has no field characters.
        _ => {}
    }
}

/// Adds the field characters that [`Reader::inline`] comes to in `n`. `part`: where it is.
fn inline<'a>(n: &'a El, depth: usize, part: Part, steps: &mut Vec<Step<'a>>) {
    if depth > MAX_DEPTH {
        return;
    }
    for c in contents(n) {
        match local(c) {
            Some("r") => run(c, part, steps),
            Some("hyperlink" | "ins" | "moveTo" | "smartTag" | "customXml" | "fldSimple" | "dir" | "bdo") => {
                inline(c, depth + 1, part, steps);
            }
            Some("sdt") => {
                if let Some(content) = child(c, "sdtContent") {
                    inline(content, depth + 1, part, steps);
                }
            }
            _ => {}
        }
    }
}

/// Adds the field characters of the run `r`. Where none is read, those of a form whose namespaces aren't
/// read don't count, and neither do the ones of the forms after the first that is.
fn run<'a>(r: &'a El, part: Part, steps: &mut Vec<Step<'a>>) {
    let mut found = vec![];
    if part == Part::Read {
        alternate::field_characters(r, &mut found);
    } else {
        found.extend(contents(r).filter(|n| local(n) == Some("fldChar")));
    }
    steps.extend(found.into_iter().map(|c| Step::Char(c, part == Part::Deleted)));
}

/// A field that has begun and not ended.
struct Begun {
    /// The place of its `begin` in the story's steps.
    step: usize,
    /// It begins in a row or cell that is left out: the place of the innermost one's start in the steps.
    left_out: Option<usize>,
    /// How many fields [`pair`] had listed as ended when it began.
    ended: usize,
}

/// Pairs the field characters in `steps`. Gives the fields without an end, and the `begin`s of those that
/// begin in a row or cell that is left out and end after it, in the order of their ends. One that begins and
/// ends in the same deleted row or cell is not listed, as both are deleted with it. A field of `forgotten`,
/// in ascending order, is one no more after the row or cell it begins in.
fn pair(steps: &[Step<'_>], forgotten: &[usize]) -> (Vec<Begun>, Vec<usize>) {
    let (mut open, mut ended): (Vec<Begun>, Vec<usize>) = (vec![], vec![]);
    // The rows and cells left out around the step, the innermost one last: the place of its start, whether
    // it is deleted, and how many of the fields open before it still are.
    let mut around: Vec<(usize, bool, usize)> = vec![];
    for (step, what) in steps.iter().enumerate() {
        match what {
            Step::Out(deleted) => around.push((step, *deleted, open.len())),
            Step::In => {
                let Some((.., before)) = around.pop() else { continue };
                if !forgotten.is_empty() {
                    let begun = open.split_off(before);
                    open.extend(begun.into_iter().filter(|field| forgotten.binary_search(&field.step).is_err()));
                }
                if let Some((.., outer)) = around.last_mut() {
                    *outer = before.min(*outer);
                }
            }
            Step::Char(c, _) => match attr(c, "fldCharType") {
                Some("begin") => open.push(Begun { step, left_out: around.last().map(|(start, ..)| *start), ended: ended.len() }),
                Some("end") => {
                    if let Some(field) = open.pop()
                        && let Some(its) = field.left_out
                        && !around.iter().any(|&(start, deleted, _)| start == its || (deleted && start < field.step))
                    {
                        ended.push(field.step);
                    }
                    if let Some((.., before)) = around.last_mut() {
                        *before = open.len().min(*before);
                    }
                }
                _ => {}
            },
        }
    }
    (open, ended)
}

/// The fields to forget after the row or cell that is left out in which they begin: each one that has the
/// end of a field that begins in no such place, and would have none. That one gets the first such end after
/// its `begin`, so the fields after it stay whole, and those that begin between it and the one that had the
/// end are forgotten too.
///
/// Then the same for the fields that begin in a merged cell, which get the ends that fields of deleted rows
/// and cells still have.
fn to_forget(steps: &[Step<'_>]) -> Vec<usize> {
    let deleted = |step: usize| matches!(steps.get(step), Some(Step::Char(_, true)));
    let mut forgotten = give_back(steps, &[], |field| field.left_out.is_none(), |_| true);
    let more = give_back(steps, &forgotten, |field| field.left_out.is_some() && !deleted(field.step), deleted);
    forgotten.extend(more);
    forgotten.sort_unstable();
    forgotten.dedup();
    forgotten
}

/// [`to_forget`] for the fields that `gets` holds for, with the ends of those that `gives` holds for, after
/// the fields `forgotten` are.
fn give_back(steps: &[Step<'_>], forgotten: &[usize], gets: impl Fn(&Begun) -> bool, gives: impl Fn(usize) -> bool) -> Vec<usize> {
    let (open, mut ended) = pair(steps, forgotten);
    // The fields that may be forgotten, in the order they begin. One that ends and keeps its end is whole.
    let without_end = open.iter().filter(|f| f.left_out.is_some() && !gets(f)).map(|f| f.step);
    let mut left_out: Vec<usize> = ended.iter().copied().filter(|step| gives(*step)).chain(without_end).collect();
    left_out.sort_unstable();
    // The fields that get an end back, the last one first, each with the field that had it; and those that
    // end after the field and had the end of none in it, the first one last.
    let (mut recovered, mut after) = (vec![], vec![]);
    for field in open.iter().rev().filter(|f| gets(f)) {
        after.extend(ended.drain(field.ended..).rev().filter(|step| gives(*step)));
        if let Some(had) = after.pop() {
            recovered.push((field.step, had));
        }
    }
    // The last field that had the end of one that begins before the field looked at.
    let mut reach = 0;
    left_out.retain(|&step| {
        while let Some((_, had)) = recovered.pop_if(|(begin, _)| *begin < step) {
            reach = reach.max(had);
        }
        step <= reach
    });
    left_out
}

/// Field characters, told apart by where they are in memory, not by what they hold.
#[derive(Default)]
struct Characters<'a> {
    places: HashSet<*const El>,
    /// They live as long as the document.
    of: std::marker::PhantomData<&'a El>,
}

impl<'a> Characters<'a> {
    /// The ones at the `steps` numbered `at`.
    fn at(steps: &[Step<'a>], at: impl Iterator<Item = usize>) -> Self {
        let place = |step: usize| if let Some(Step::Char(c, _)) = steps.get(step) { Some(std::ptr::from_ref::<El>(c)) } else { None };
        Self { places: at.filter_map(place).collect(), of: std::marker::PhantomData }
    }

    fn contains(&self, c: &El) -> bool {
        self.places.contains(&std::ptr::from_ref(c))
    }
}

/// The fields of the story being read.
#[derive(Default)]
pub(super) struct Fields<'a> {
    /// The ones open, the inner ones last.
    open: Vec<Open>,
    /// How many of them hide the text.
    hiding: usize,
    /// How many of them begin in no deleted row or cell.
    nested: usize,
    /// The characters that begin the fields without an end. One in a form that isn't taken is never read.
    unended: Characters<'a>,
    /// Those that begin the fields to forget ([`to_forget`]).
    forgotten: Characters<'a>,
    /// The rows and cells left out that are being read, the innermost one last: how many of the fields open
    /// before it still are.
    around: Vec<usize>,
}

/// An open field.
struct Open {
    /// The text is in its codes.
    hides: bool,
    /// It begins in a deleted row or cell.
    deleted: bool,
    /// It is nested deeper than [`MAX_DEPTH`], so its result is not read either.
    deep: bool,
    /// It is no field after the row or cell that it begins in.
    forgotten: bool,
}

impl<'a> Fields<'a> {
    /// The fields of a story with `steps`.
    fn new(steps: &[Step<'a>]) -> Self {
        let forgotten = to_forget(steps);
        let (open, _) = pair(steps, &forgotten);
        Self {
            unended: Characters::at(steps, open.iter().map(|field| field.step)),
            forgotten: Characters::at(steps, forgotten.iter().copied()),
            ..Self::default()
        }
    }

    /// Is the text in the codes of a field?
    pub(super) fn hide_text(&self) -> bool {
        self.hiding > 0
    }

    /// The field character `c`, which is in a deleted row or cell or not.
    pub(super) fn read(&mut self, c: &El, deleted: bool) {
        match attr(c, "fldCharType") {
            Some("begin") => {
                if self.unended.contains(c) {
                    return;
                }
                let forgotten = self.forgotten.contains(c);
                // The text after a deleted row or cell isn't in the codes of a field that begins in it.
                let field = Open { hides: !deleted, deleted, deep: self.nested >= MAX_DEPTH, forgotten };
                self.hiding += usize::from(field.hides);
                self.nested += usize::from(!deleted);
                self.open.push(field);
            }
            Some("separate") => {
                if let Some(field) = self.open.last_mut().filter(|field| field.hides && !field.deep) {
                    field.hides = false;
                    self.hiding -= 1;
                }
            }
            Some("end") => {
                if let Some(field) = self.open.pop() {
                    self.closed(&field);
                }
                if let Some(before) = self.around.last_mut() {
                    *before = self.open.len().min(*before);
                }
            }
            _ => {}
        }
    }

    /// Counts `field`, which is open no more.
    fn closed(&mut self, field: &Open) {
        self.hiding -= usize::from(field.hides);
        self.nested -= usize::from(!field.deleted);
    }

    /// The end of a row or cell that is left out: the fields to forget that begin in it are none after it.
    fn leave(&mut self) {
        let Some(before) = self.around.pop() else { return };
        for field in self.open.split_off(before) {
            if field.forgotten {
                self.closed(&field);
            } else {
                self.open.push(field);
            }
        }
        if let Some(outer) = self.around.last_mut() {
            *outer = before.min(*outer);
        }
    }

    /// A step of the story in a row or cell that is left out, or its start or end.
    fn step(&mut self, step: Step<'_>) {
        match step {
            Step::Char(c, deleted) => self.read(c, deleted),
            Step::Out(_) => self.around.push(self.open.len()),
            Step::In => self.leave(),
        }
    }
}

impl<'a> Reader<'a> {
    /// Reads the paragraphs and tables of the story `n`.
    pub(super) fn read_story(&mut self, n: &'a El) {
        let mut steps = vec![];
        blocks(n, 0, Part::Read, &mut steps);
        self.fields = Fields::new(&steps);
        self.block(n, 0);
    }

    /// The field characters of the `content` of a table at `depth` that is left out. A cell that is placed is
    /// not read here.
    pub(super) fn left_out(&mut self, content: Content<'_>, depth: usize) {
        if matches!(content, Content::Placed(_)) {
            return;
        }
        let mut steps = vec![Step::Out(matches!(content, Content::Deleted(_)))];
        left_out(content, depth, Part::Covered, &mut steps);
        steps.push(Step::In);
        for step in steps {
            self.fields.step(step);
        }
    }
}
