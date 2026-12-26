//! The on-canvas value box: the sizes and angles a drawing tool lets the user type while it draws.
//!
//! The box shows one cell per value. A cell nothing has been typed in shows the value the pointer
//! gives; a cell with text holds that value. One cell is active and takes what is typed, Tab moves
//! to the next one, and Backspace takes off the last character. The tool owns the box and asks it
//! for the typed values ([`ValueBox::typed`]); the host routes typed text to it
//! ([`crate::Tool::text_input`]) and draws [`crate::Overlay::ValueBox`].

use craft_geom::{Point, Vec2};
use vectorcraft_doc::{ascii_digits, decimal_point, parse_number};

use crate::ToolContext;

/// The most characters a cell holds.
const MAX_CHARS: usize = 64;

/// The unit suffixes a length takes ([`vectorcraft_doc::Unit::parse`]).
const SUFFIXES: [&str; 13] = ["pt", "px", "in", "mm", "cm", "m", "ft", "yd", "p", "pc", "q", "h", "ha"];

/// An edit of the active cell that is not typed text ([`crate::Tool::value_box_edit`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueEdit {
    /// Select the typed text, so the next character replaces it ([`ValueBox::select_all`]).
    SelectAll,
    /// Empty the active cell, as Cut does ([`ValueBox::clear_active`]). The host reads the cell's
    /// text before, and copies it once this has succeeded.
    Clear,
}

/// What a cell holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    /// A length: a number with an optional unit, and arithmetic, as the length fields read it.
    Length,
    /// An angle in degrees, with arithmetic.
    Angle,
}

/// What is typed in a cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Typed {
    /// Nothing: the pointer gives the value.
    Nothing,
    /// A value: points for a length, degrees for an angle.
    Value(f64),
    /// Text that reads as no value (`30+`).
    Unreadable,
}

/// One value of the box as the host shows it ([`crate::Overlay::ValueBox`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ValueCell {
    /// The value's name, an English UI string the host translates.
    pub name: &'static str,
    /// The typed text, or the value the pointer gives. Its decimal sign is a point.
    pub text: String,
    /// `text` was typed.
    pub typed: bool,
    /// The cell takes what is typed.
    pub active: bool,
    /// The next character typed replaces `text`.
    pub selected: bool,
    /// The typed text gives nothing to draw.
    pub invalid: bool,
}

#[derive(Clone, Debug)]
struct Cell {
    name: &'static str,
    kind: ValueKind,
    text: String,
    /// The next character typed replaces `text`, as in a field Tab moved to.
    replace: bool,
}

/// The box's state: its cells and which one is active.
#[derive(Clone, Debug)]
pub struct ValueBox {
    cells: Vec<Cell>,
    active: usize,
}

impl ValueBox {
    /// An empty box with a cell for each name and kind, the first one active.
    pub fn new(cells: &[(&'static str, ValueKind)]) -> Self {
        let cells = cells.iter().map(|&(name, kind)| Cell { name, kind, text: String::new(), replace: false }).collect();
        ValueBox { cells, active: 0 }
    }

    /// Would [`Self::type_text`] take a character of `text` now?
    pub fn takes(&self, text: &str) -> bool {
        self.cells.get(self.active).is_some_and(|cell| text.chars().any(|c| accepted(cell.kind, cell.held(), c).is_some()))
    }

    /// Type `text` in the active cell: digits, a decimal sign, operators and, after a digit, the
    /// letters of a unit. Every other character is left out. Returns whether one was taken.
    pub fn type_text(&mut self, text: &str) -> bool {
        let Some(cell) = self.cells.get_mut(self.active) else { return false };
        let mut taken = false;
        for c in text.chars() {
            let Some(c) = accepted(cell.kind, cell.held(), c) else { continue };
            if std::mem::take(&mut cell.replace) {
                cell.text.clear();
            }
            if cell.text.chars().count() < MAX_CHARS {
                cell.text.push(c);
            }
            taken = true;
        }
        taken
    }

    /// Backspace in the active cell: its last character goes, or all of the text Tab or Select All selected.
    pub fn erase(&mut self) {
        if let Some(cell) = self.cells.get_mut(self.active) {
            if std::mem::take(&mut cell.replace) {
                cell.text.clear();
            } else {
                cell.text.pop();
            }
        }
    }

    /// Tab: the next cell becomes active, the previous one with `back`, and its text is selected.
    pub fn next(&mut self, back: bool) {
        let n = self.cells.len().max(1);
        self.active = (self.active + if back { n - 1 } else { 1 }) % n;
        if let Some(cell) = self.cells.get_mut(self.active) {
            cell.replace = !cell.text.is_empty();
        }
    }

    /// Select All in the active cell: its typed text is selected, so the next character or
    /// Backspace replaces it. Returns whether that changed the cell; an empty cell already shows
    /// the pointer's value selected.
    pub fn select_all(&mut self) -> bool {
        let Some(cell) = self.cells.get_mut(self.active) else { return false };
        let select = !cell.text.is_empty() && !cell.replace;
        cell.replace |= select;
        select
    }

    /// Empty the active cell, as a Cut of its text does. Returns whether it held text.
    pub fn clear_active(&mut self) -> bool {
        self.clear(self.active)
    }

    /// Empty cell `index`, keeping the active cell. Returns whether it held text.
    pub fn clear(&mut self, index: usize) -> bool {
        let Some(cell) = self.cells.get_mut(index) else { return false };
        let typed = !cell.text.is_empty();
        cell.text.clear();
        cell.replace = false;
        typed
    }

    /// Empty every cell and make the first one active.
    pub fn reset(&mut self) {
        for cell in &mut self.cells {
            cell.text.clear();
            cell.replace = false;
        }
        self.active = 0;
    }

    /// Is anything typed?
    pub fn is_typed(&self) -> bool {
        self.cells.iter().any(|cell| !cell.text.is_empty())
    }

    /// What is typed in cell `index`. A length without a unit is in [`ToolContext::bare_unit`]'s unit.
    pub fn typed(&self, cx: &ToolContext, index: usize) -> Typed {
        let Some(cell) = self.cells.get(index).filter(|cell| !cell.text.is_empty()) else { return Typed::Nothing };
        let value = match cell.kind {
            ValueKind::Length => cx.bare_unit().parse_with_decimal_comma(&cell.text),
            ValueKind::Angle => parse_number(&decimal_point(&cell.text)),
        };
        value.filter(|v| v.is_finite()).map_or(Typed::Unreadable, Typed::Value)
    }

    /// The cells as the host shows them: `live` gives the text of each cell nothing is typed in,
    /// and whether what is typed in it gives nothing to draw.
    pub fn shown(&self, live: impl Fn(usize) -> (String, bool)) -> Vec<ValueCell> {
        let cell = |(i, cell): (usize, &Cell)| {
            let (text, invalid) = live(i);
            let (typed, active) = (!cell.text.is_empty(), i == self.active);
            ValueCell {
                name: cell.name,
                text: if typed { cell.text.clone() } else { text },
                typed,
                active,
                selected: active && (!typed || cell.replace),
                invalid: typed && invalid,
            }
        };
        self.cells.iter().enumerate().map(cell).collect()
    }
}

impl Cell {
    /// The text the next character joins: none of it when that character replaces it.
    fn held(&self) -> &str {
        if self.replace { "" } else { &self.text }
    }
}

/// The character a cell of `kind` holding `text` takes for the typed `c`, if it takes it.
fn accepted(kind: ValueKind, text: &str, c: char) -> Option<char> {
    let number = text.chars().any(|c| c.is_ascii_digit());
    let length = kind == ValueKind::Length;
    match c {
        '.' | ',' | '+' | '-' => Some(c),
        '\u{066B}' => Some('.'),
        '\u{2212}' => Some('-'),
        // A capital X always multiplies, also after a `p` (`2pX3`).
        '*' | '/' | '×' | 'X' if number => Some(c),
        '÷' if number => Some('/'),
        '%' | '"' | '\'' if number && length => Some(c),
        '″' if number && length => Some('"'),
        '′' if number && length => Some('\''),
        _ if c.is_ascii_alphabetic() => letter(text, c.to_ascii_lowercase()).filter(|c| number && (length || *c == 'x')),
        _ => ascii_digits(c.encode_utf8(&mut [0; 4])).and_then(|d| d.chars().next()).filter(char::is_ascii_digit),
    }
}

/// The letter `c` after `text`, when it goes on a unit suffix or multiplies (`10x2`).
fn letter(text: &str, c: char) -> Option<char> {
    let tail = text.strip_prefix(text.trim_end_matches(|c: char| c.is_ascii_alphabetic())).unwrap_or_default();
    let suffix = SUFFIXES.iter().any(|s| s.strip_prefix(tail).is_some_and(|rest| rest.starts_with(c)));
    let times = c == 'x' && (tail.is_empty() || SUFFIXES.contains(&tail));
    (suffix || times).then_some(c)
}

/// The direction `degrees` counterclockwise from the x axis, as seen on the page, with length 1:
/// exact at the quarter turns.
pub fn direction(degrees: f64) -> Vec2 {
    match degrees.rem_euclid(360.0) {
        0.0 => Vec2::new(1.0, 0.0),
        90.0 => Vec2::new(0.0, -1.0),
        180.0 => Vec2::new(-1.0, 0.0),
        270.0 => Vec2::new(0.0, 1.0),
        a => {
            let (sn, cs) = a.to_radians().sin_cos();
            Vec2::new(cs, -sn)
        }
    }
}

/// The point `length` from `from` in [`direction`] `degrees`.
pub fn point_at(from: Point, length: f64, degrees: f64) -> Point {
    from + direction(degrees) * length
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::{Selection, Unit};

    fn sized() -> ValueBox {
        ValueBox::new(&[("Diameter", ValueKind::Length), ("Angle", ValueKind::Angle)])
    }

    fn text(b: &ValueBox) -> String {
        b.shown(|_| (String::new(), false)).iter().find(|c| c.active).unwrap().text.clone()
    }

    /// A length cell reads units, arithmetic and either decimal sign, and a number without a unit
    /// in the context's unit. Text that is no length reads as none.
    #[test]
    fn a_length_reads_units_math_and_decimal_signs() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let cx = ToolContext { unit: Unit::Millimeters, ..cx(&d, &s, &p) };
        let mm = |v: f64| Unit::Millimeters.to_pt(v);
        for (typed, points) in
            [("30", mm(30.0)), ("1in", 72.0), ("10+5.5", mm(15.5)), ("2,5", mm(2.5)), ("10x2", mm(20.0)), ("2P6", 30.0), ("2pX3", 72.0)]
        {
            let mut b = sized();
            assert!(b.type_text(typed));
            let Typed::Value(v) = b.typed(&cx, 0) else { panic!("{typed} is a length") };
            assert!((v - points).abs() < 1e-9, "{typed}: {v}");
        }
        for typed in ["30+", "1,000"] {
            let mut b = sized();
            b.type_text(typed);
            assert_eq!(b.typed(&cx, 0), Typed::Unreadable, "{typed}");
        }
        assert_eq!(sized().typed(&cx, 0), Typed::Nothing);
        // In picas, Numbers Without Units Are Points decides what a bare number counts.
        for (bare_numbers_are_points, points) in [(true, 12.0), (false, 144.0)] {
            let picas = ToolContext { unit: Unit::Picas, bare_numbers_are_points, ..cx };
            let mut b = sized();
            b.type_text("12");
            assert_eq!(b.typed(&picas, 0), Typed::Value(points));
        }
    }

    /// Letters go to a length only where they spell a unit after a digit, so the other keys stay
    /// the tools'; spaces never do.
    #[test]
    fn only_what_a_value_can_hold_is_taken() {
        let mut b = sized();
        for key in ["m", "v", " ", "*", "%"] {
            assert!(!b.takes(key) && !b.type_text(key), "{key:?} before a digit");
        }
        assert!(b.type_text("3"));
        assert!(!b.takes("v") && !b.takes(" ") && b.takes("m"));
        b.type_text("0 mmv");
        assert_eq!(text(&b), "30mm");
        assert!(!b.takes("m"));
        b.next(false);
        b.type_text("45");
        assert!(!b.takes("m"), "an angle has no unit");
        b.type_text(&"1".repeat(200));
        assert_eq!(text(&b).len(), MAX_CHARS);
    }

    /// Select All selects the active cell's typed text, which the next character replaces whole;
    /// a second Select All and one in an empty cell change nothing. Clearing the active cell
    /// empties it and leaves the other cell's text.
    #[test]
    fn select_all_selects_the_typed_text_and_clear_empties_the_active_cell() {
        let mut b = sized();
        assert!(!b.select_all(), "nothing typed");
        b.type_text("12");
        assert!(!b.shown(|_| (String::new(), false))[0].selected);
        assert!(b.select_all());
        assert!(b.shown(|_| (String::new(), false))[0].selected);
        assert!(!b.select_all(), "already selected");
        b.type_text("7");
        assert_eq!(text(&b), "7");
        b.next(false);
        b.type_text("45");
        assert!(b.clear_active());
        assert!(!b.clear_active(), "already empty");
        assert_eq!(text(&b), "");
        assert!(b.is_typed(), "the diameter keeps its text");
    }

    /// Tab goes through the cells in a circle and selects the text it finds, which the next
    /// character or Backspace replaces whole. Backspace otherwise takes off one character.
    #[test]
    fn tab_selects_the_text_of_the_cell_it_reaches() {
        let mut b = sized();
        b.type_text("125");
        b.erase();
        assert_eq!(text(&b), "12");
        b.next(false);
        assert_eq!(text(&b), "");
        b.next(false);
        assert!(b.shown(|_| (String::new(), false))[0].selected);
        b.type_text("7");
        assert_eq!(text(&b), "7");
        b.next(true);
        b.next(true);
        b.erase();
        assert!(!b.is_typed());
    }

    /// An angle turns counterclockwise as seen on the page, and a quarter turn is exact.
    #[test]
    fn a_direction_turns_counterclockwise_on_the_page() {
        assert_eq!(point_at(Point::new(10.0, 10.0), 5.0, 90.0), Point::new(10.0, 5.0));
        assert_eq!(point_at(Point::ORIGIN, 5.0, -90.0), Point::new(0.0, 5.0));
        let p = point_at(Point::ORIGIN, 2.0, 30.0);
        assert!((p.x - 3f64.sqrt()).abs() < 1e-12 && (p.y + 1.0).abs() < 1e-12, "{p:?}");
    }
}
