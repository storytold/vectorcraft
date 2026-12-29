//! Content that a Word document holds in several forms: `mc:AlternateContent` (ECMA-376 Part 3), with
//! an `mc:Choice` for each form and an `mc:Fallback` for readers that know none of them.
//!
//! - `Requires` of a Choice names namespaces by their prefixes. The form taken is the first Choice
//!   whose namespaces are all read here, else the Fallback, and it stands in the place of the whole
//!   element: nothing of the other forms is read. A form taken can be empty.
//! - The namespaces read are those of [`NAMESPACES`] and [`SHAPES`]. A Choice that names no
//!   namespace, a prefix that isn't declared, or more than [`MAX_REQUIRED`] prefixes, is never taken.
//!
//! The rest is VectorCraft's own, for the forms of what is inside a run:
//!
//! - A form that holds only drawings or symbols none of which can be placed isn't taken, so that the
//!   next one can be. When none is taken, what is left out is that of the first such form.
//! - A Choice of other namespaces that holds only drawings is taken when one of them can be read. The
//!   forms in it are read by these rules too, but nothing other than its drawings is placed: it holds
//!   only drawings when each alternate content in it has a form of drawings before its first form of
//!   something else that could be taken, and that form isn't taken even when no drawing can be read.
//! - Forms next to each other that hold only drawings are those of one drawing
//!   ([`super::pictures::Drawings::read_forms`]): when the pictures of the one taken only fill shapes,
//!   the text boxes can be those of a later one, and the pictures too when none of its own can be read.
//! - Elements that aren't read, such as a page break, empty text or the mark of a comment, don't count
//!   in either. Field characters and the marks of notes do.
//! - Run properties in a form (`w:rPr`) are those of what that form holds. The ones of the first form
//!   whose namespaces are read are also those of what the run holds outside its forms. A form of drawings
//!   with properties, in it or in a form in it, isn't read as one of the same drawing as the others.

use craft_xml::Scope;

use super::pictures::LeftOutCounts;
use super::{Chars, El, NAMESPACES, Reader, attr, child};

/// The namespaces, besides [`NAMESPACES`], of the shapes, groups and canvases, locked ones included,
/// whose text boxes and pictures are read.
const SHAPES: [&str; 5] = [
    "http://schemas.microsoft.com/office/word/2010/wordprocessingShape",
    "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup",
    "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas",
    "http://schemas.openxmlformats.org/drawingml/2006/lockedCanvas",
    "http://purl.oclc.org/ooxml/drawingml/lockedCanvas",
];
/// The most prefixes read of one `Requires`.
const MAX_REQUIRED: usize = 16;
/// What [`requires`] makes of a `Requires` whose namespaces are all read.
const READ: &str = "read";
/// What it makes of one with a namespace that isn't read.
const OTHER: &str = "other";

/// The value that a `Requires` is parsed to, while its prefixes are known: [`READ`], [`OTHER`], or
/// nothing when it isn't a list of 1 to [`MAX_REQUIRED`] declared prefixes. None: another attribute,
/// which keeps its value.
pub(super) fn requires(element: &str, name: &str, value: &str, scope: &Scope) -> Option<String> {
    if (element, name) != ("mc:Choice", "Requires") {
        return None;
    }
    let is_read = |uri: &str| NAMESPACES.iter().any(|(_, u)| *u == uri) || SHAPES.contains(&uri);
    let uris: Option<Vec<&str>> = value.split_whitespace().take(MAX_REQUIRED + 1).map(|prefix| scope.uri(prefix)).collect();
    let list = uris.filter(|uris| (1..=MAX_REQUIRED).contains(&uris.len()));
    Some(list.map_or("", |uris| if uris.into_iter().all(is_read) { READ } else { OTHER }).to_string())
}

fn is_alternate(n: &El) -> bool {
    n.name == "mc:AlternateContent"
}

/// Does a form of what is inside a run of `n` hold a field character? The text after it can then be a
/// field's instructions or not, depending on the pictures that can be read.
pub(super) fn field_in_form(n: &El) -> bool {
    n.descendants().filter(|n| is_alternate(n)).flat_map(forms).flat_map(El::elements).any(|c| c.name == "w:fldChar")
}

/// The forms of the alternate content `n`, in the file's order.
pub(super) fn forms(n: &El) -> impl Iterator<Item = &El> {
    n.elements().filter(|c| matches!(c.name.as_str(), "mc:Choice" | "mc:Fallback"))
}

/// Is `form` the Fallback, or a Choice whose namespaces are all read?
fn is_read(form: &El) -> bool {
    form.name == "mc:Fallback" || form.attr("Requires") == Some(READ)
}

/// Is `form`, a form of what is inside a run, a Choice of other namespaces?
fn is_other(form: &El) -> bool {
    form.attr("Requires") == Some(OTHER)
}

/// Is `form`, a form of what is inside a run, a Choice of other namespaces that holds only drawings?
fn is_drawn(form: &El) -> bool {
    is_other(form) && drawings(form).is_some_and(|n| n > 0)
}

/// Can `form`, a form of what is inside a run, be taken?
pub(super) fn can_be_taken(form: &El) -> bool {
    is_read(form) || is_drawn(form)
}

/// Has `form`, a form of what is inside a run, or a form in it, run properties of its own?
fn has_rpr(form: &El) -> bool {
    form.elements().any(|c| c.name == "w:rPr" || is_alternate(c) && forms(c).any(has_rpr))
}

/// How a form of what is inside a run is read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// Together with the ones next to it, as a form of the same drawing: it holds drawings, and nothing
    /// else can be placed of it.
    Drawing,
    /// With nothing in it: as the form taken when it is the first, and not at all after a drawing.
    Empty,
    /// For itself. A form whose namespaces are read and that holds alternate content with something
    /// other than a drawing is one, since that can be placed.
    Content,
}

impl Form {
    /// How `form` is read; None when it can't be taken.
    fn of(form: &El) -> Option<Self> {
        match held(form) {
            (Some(1..), _) if is_other(form) => Some(Self::Drawing),
            _ if !is_read(form) => None,
            (Some(1..), true) => Some(Self::Drawing),
            (Some(0), true) => Some(Self::Empty),
            _ => Some(Self::Content),
        }
    }
}

/// Is `form`, a form of what is inside a run, read for itself, and not as a form of a drawing?
pub(super) fn is_content(form: &El) -> bool {
    Form::of(form) == Some(Form::Content)
}

/// The forms of the alternate content `n`, in a form of a drawing, that are read: those that hold
/// drawings, up to the first one of something else that would be taken, or to an empty one that is.
pub(super) fn drawn_forms(n: &El) -> Vec<&El> {
    let mut drawn = vec![];
    for form in forms(n) {
        let read = is_read(form);
        if !read && !is_other(form) {
            continue;
        }
        match drawings(form) {
            Some(0) if read && drawn.is_empty() => break,
            Some(0) => {}
            Some(_) => drawn.push(form),
            None if read => break,
            // A Choice of other namespaces with anything else isn't taken.
            None => {}
        }
    }
    drawn
}

/// The child elements of `n`, with those of the form taken in the place of alternate content.
pub(super) fn contents(n: &El) -> impl Iterator<Item = &El> {
    let mut open = vec![n.elements()];
    std::iter::from_fn(move || {
        while let Some(children) = open.last_mut() {
            match children.next() {
                Some(c) if is_alternate(c) => open.extend(forms(c).find(|form| is_read(form)).map(El::elements)),
                Some(c) => return Some(c),
                None => {
                    open.pop();
                }
            }
        }
        None
    })
}

/// Adds to `found` the field characters that [`Reader::run_content`] can come to in `r`, a run or a form of
/// what is in one, in the file's order. Whether the pictures and symbols of a form can be read isn't known
/// here, so those of every form up to the first one that is taken in any case are added. Is something of `r`
/// always read?
pub(super) fn field_characters<'a>(r: &'a El, found: &mut Vec<&'a El>) -> bool {
    let mut read = false;
    for c in r.elements() {
        if !is_alternate(c) {
            if c.name == "w:fldChar" {
                found.push(c);
            }
            read |= always_read(c);
            continue;
        }
        let mut first = true;
        for form in forms(c) {
            match Form::of(form) {
                None => continue,
                // It has none.
                Some(Form::Drawing) => {}
                // Only the first one is taken.
                Some(Form::Empty) if first => break,
                Some(Form::Empty) => {}
                Some(Form::Content) => {
                    if field_characters(form, found) {
                        read = true;
                        break;
                    }
                }
            }
            first = false;
        }
    }
    read
}

/// What reading an element of a run, or a form of one, has come to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Held {
    /// It has nothing to place.
    Nothing,
    /// It is a drawing or a symbol that can't be placed. Nothing is.
    Unread,
    /// Something in it is placed, is hidden or belongs to a field.
    Read,
}

impl<'a> Reader<'a> {
    /// The alternate content `n` of a run in formatting `chars`. Each element in it is read once at
    /// most.
    pub(super) fn alternate(&mut self, n: &'a El, chars: Chars) -> Held {
        let before = self.left_out_so_far();
        let (mut held, mut first) = (Held::Nothing, None);
        // Properties that the run has from a form of `n` are not those of the other forms.
        let run_rpr = self.run_rpr;
        let first_read = forms(n).find(|form| is_read(form)).and_then(|form| child(form, "rPr"));
        let from_form = run_rpr.zip(first_read).is_some_and(|(run, form)| std::ptr::eq(run, form));
        let chars = if from_form { self.run_chars(None) } else { chars };
        // The forms that can be taken, and whether each has properties of its own.
        let mut forms = forms(n).filter(|form| can_be_taken(form)).map(|form| (form, has_rpr(form))).peekable();
        while let Some((form, own)) = forms.next() {
            // The fonts of a form that isn't reached don't count toward the limit on fonts.
            let rpr = child(form, "rPr").filter(|_| own);
            let chars = rpr.map_or(chars, |rpr| self.run_chars(Some(rpr)));
            // The drawings of text that isn't shown aren't read.
            let shown = !self.skipped(&chars);
            if !shown && !is_read(form) {
                continue;
            }
            // Tells a symbol left out of this form from one before it.
            self.symbols.left_out = false;
            let read = if shown && Form::of(form) == Some(Form::Drawing) && !(own && is_read(form)) {
                // Forms with properties of their own are read apart from the others.
                let next = std::iter::from_fn(|| forms.next_if(|(form, other)| !own && !other && !is_content(form)));
                let rest = next.map(|(form, _)| form).filter(|form| Form::of(form) == Some(Form::Drawing));
                let found = self.pictures.read_forms(std::iter::once(form).chain(rest).collect());
                self.found(found, chars)
            } else {
                self.run_rpr = rpr.or(run_rpr);
                let read = self.run_content(form, chars);
                self.run_rpr = run_rpr;
                read
            };
            let changed = self.symbols.left_out || self.pictures.left_out != before.0;
            self.symbols.left_out |= before.1;
            // An empty form after one that can't be read doesn't stand for it.
            if read == Held::Read || held.max(read) == Held::Nothing {
                return read;
            }
            held = Held::Unread;
            let left_out = self.left_out_so_far();
            self.set_left_out(before);
            if changed {
                first.get_or_insert(left_out);
            }
        }
        if let Some(left_out) = first {
            self.set_left_out(left_out);
        }
        held
    }

    /// What has been left out so far: how many pictures, and whether a symbol has been.
    fn left_out_so_far(&self) -> (LeftOutCounts, bool) {
        (self.pictures.left_out, self.symbols.left_out)
    }

    fn set_left_out(&mut self, left_out: (LeftOutCounts, bool)) {
        (self.pictures.left_out, self.symbols.left_out) = left_out;
    }
}

/// How many drawings `form` holds, those of alternate content in it included; None when it holds
/// anything else that [`Reader::run_content`] reads.
fn drawings(form: &El) -> Option<usize> {
    held(form).0
}

/// The [`drawings`] of `form`, and whether nothing else can be placed of it or of the forms of
/// alternate content in it that can be taken. Each element is looked at once.
fn held(form: &El) -> (Option<usize>, bool) {
    let (mut found, mut only) = (0, true);
    for c in form.elements() {
        let held = match c.name.as_str() {
            "w:drawing" | "w:pict" | "w:object" => (Some(1), true),
            "mc:AlternateContent" => alternate_held(c),
            "w:sym" | "w16se:symEx" => (None, false),
            _ => ((!always_read(c)).then_some(0), true),
        };
        let (Some(n), all) = held else { return (None, false) };
        found += n;
        only &= all;
    }
    (Some(found), only)
}

/// How many drawings the forms of the alternate content `n` hold that can be taken before one that
/// holds anything else, None when that one is the first that can be; and whether nothing else can be
/// placed of the forms that can be taken.
fn alternate_held(n: &El) -> (Option<usize>, bool) {
    let (mut found, mut only) = (0, true);
    for form in forms(n) {
        let read = is_read(form);
        if !read && !is_other(form) {
            continue;
        }
        match held(form) {
            (Some(n), all) => {
                found += n;
                // Only the drawings of a Choice of other namespaces are placed.
                only &= all || !read;
                // An empty form is taken when it is the first.
                if read && found == 0 {
                    break;
                }
            }
            (None, _) if read => return ((found > 0).then_some(found), false),
            // A Choice of other namespaces with anything else isn't taken.
            (None, _) => {}
        }
    }
    (Some(found), only)
}

/// Is `c`, an element of a run, one that [`Reader::run_content`] reads whatever it holds, unlike a
/// drawing or a symbol?
fn always_read(c: &El) -> bool {
    match c.name.as_str() {
        "w:t" => !c.text().is_empty(),
        "w:br" => matches!(attr(c, "type"), None | Some("textWrapping")),
        "w:tab" | "w:ptab" | "w:noBreakHyphen" | "w:softHyphen" | "w:cr" | "w:fldChar" => true,
        "w:footnoteReference" | "w:endnoteReference" | "w:footnoteRef" | "w:endnoteRef" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_NESTING, W, parse};
    use super::*;

    /// A run holding `inside`, with the prefixes `w`, `mc`, `v`, `sx` (extended symbols), `wps` and
    /// `new` (a namespace that isn't read).
    fn run(inside: &str) -> El {
        let xml = format!(
            r#"<w:r xmlns:w="{}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:sx="{}" xmlns:wps="{}" xmlns:new="urn:new">{inside}</w:r>"#,
            W[0], NAMESPACES[12].1, SHAPES[0]
        );
        parse(&xml, "part", "test").unwrap()
    }

    /// Whether a Choice of a drawing with the attributes `attrs` is read, and whether it is one of other
    /// namespaces.
    fn drawn(attrs: &str) -> (bool, bool) {
        let r = run(&format!("<mc:AlternateContent><mc:Choice {attrs}><w:pict/></mc:Choice></mc:AlternateContent>"));
        (r.elements().flat_map(forms).any(is_read), r.elements().flat_map(forms).any(is_drawn))
    }

    /// Whether a Choice with the attributes `attrs` is read.
    fn choice(attrs: &str) -> bool {
        drawn(attrs).0
    }

    /// Only a list of 1 to [`MAX_REQUIRED`] declared prefixes makes a Choice one of other namespaces.
    #[test]
    fn a_choice_without_a_list_of_prefixes_is_not_taken_for_its_drawings() {
        assert_eq!(drawn(r#"Requires="sx""#), (true, false));
        assert_eq!(drawn(r#"Requires="sx new""#), (false, true));
        assert_eq!(drawn(&format!(r#"Requires="{}""#, "new ".repeat(MAX_REQUIRED))), (false, true));
        let many = format!(r#"Requires="{}""#, "sx ".repeat(MAX_REQUIRED + 1));
        for attrs in ["", r#"Requires="""#, r#"Requires=" ""#, r#"Requires="undeclared""#, r#"Requires="new undeclared""#, &many] {
            assert_eq!(drawn(attrs), (false, false), "{attrs:?}");
        }
    }

    /// The namespaces count, whatever their prefixes are and wherever those are declared.
    #[test]
    fn a_choice_is_read_when_all_its_namespaces_are() {
        let many = |n: usize| format!(r#"Requires="{}""#, "sx ".repeat(n));
        assert_eq!(NAMESPACES[12].0, "w16se");
        assert!(choice(r#"Requires="sx""#));
        assert!(choice("Requires=\" wps\n sx \""));
        for canvas in [SHAPES[2], SHAPES[3], SHAPES[4]] {
            assert!(choice(&format!(r#"xmlns:new="{canvas}" Requires="new""#)), "{canvas}");
        }
        assert!(choice(&many(MAX_REQUIRED)));
        assert!(!choice(&many(MAX_REQUIRED + 1)));
        assert!(!choice(r#"Requires="sx new""#));
        assert!(!choice(r#"xmlns:sx="urn:new" Requires="sx""#));
        assert!(!choice(r#"Requires="undeclared""#));
        for attrs in ["", r#"Requires="""#, r#"Requires=" ""#] {
            assert!(!choice(attrs), "{attrs:?}");
        }
        // A value that is no list of prefixes doesn't pass for one that is read.
        assert!(!choice(&format!(r#"Requires="{READ}""#)));
    }

    /// What is left out when no form is taken is that of the first one, whether a symbol before it has
    /// been left out or not.
    #[test]
    fn the_first_form_that_is_not_read_tells_what_is_left_out() {
        let forms = r#"<mc:AlternateContent><mc:Choice Requires="sx"><w:sym/></mc:Choice><mc:Fallback><w:pict><v:shape><v:imagedata/></v:shape></w:pict></mc:Fallback></mc:AlternateContent>"#;
        for before in ["", "<w:sym/>"] {
            let r = run(&format!("{before}{forms}"));
            let mut reader = Reader::default();
            assert_eq!(reader.run_content(&r, Chars::default()), Held::Unread, "{before:?}");
            assert_eq!((reader.pictures.left_out.iter().sum::<usize>(), reader.symbols.left_out), (0, true), "{before:?}");
        }
    }

    /// Alternate content nested as deep as a part may nest elements is read once at each level: its
    /// text, and the text boxes of a form of drawings.
    #[test]
    fn nested_alternate_content_is_read_once() {
        let nested_in = |prefix: &str, levels: usize, choice: &str, inside: &str| {
            let open = format!(r#"<mc:AlternateContent><mc:Choice Requires="{prefix}">{choice}"#);
            let close = format!("</mc:Choice><mc:Fallback>{choice}</mc:Fallback></mc:AlternateContent>");
            run(&[open.repeat(levels), inside.to_string(), close.repeat(levels)].concat())
        };
        let nested = |levels: usize, choice: &str, inside: &str| nested_in("sx", levels, choice, inside);
        // The run and the element inside the deepest form are the other two levels.
        let levels = (MAX_NESTING - 2) / 2;
        let text = nested(levels, "<w:t>a</w:t>", "<w:t>b</w:t>");
        let mut r = Reader::default();
        assert_eq!(r.run_content(&text, Chars::default()), Held::Read);
        assert_eq!((r.len, r.spans.len()), (levels + 1, 1));
        let boxed = "<w:pict><v:shape><v:textbox><w:txbxContent/></v:textbox></v:shape></w:pict>";
        for prefix in ["sx", "new"] {
            let boxes = nested_in(prefix, (MAX_NESTING - 5) / 2, "", boxed);
            let mut r = Reader::default();
            assert_eq!(r.run_content(&boxes, Chars::default()), Held::Read, "{prefix}");
            assert_eq!((r.box_count, r.boxes.len()), (1, 1), "{prefix}");
        }
        // One that can't be read is left out once, though every level looks for another form.
        let damaged = nested((MAX_NESTING - 4) / 2, "", r#"<w:pict><v:shape><v:imagedata/></v:shape></w:pict>"#);
        let mut r = Reader::default();
        assert_eq!(r.run_content(&damaged, Chars::default()), Held::Unread);
        assert_eq!(r.pictures.left_out.iter().sum::<usize>(), 1);
    }
}
