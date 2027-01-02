//! The footnotes and endnotes of a Word document (ECMA-376 Part 1 §17.11): what the notes parts
//! hold, the marks that refer to the notes, and the notes' place after the document's text.
//!
//! - The main part's relationships name the footnotes part (`w:footnotes`) and the endnotes part
//!   (`w:endnotes`), else `footnotes.xml` and `endnotes.xml` next to it. A part is opened only when
//!   the main part refers to its notes in text that is read ([`Reader::refers`]), and a part that
//!   can't be read is left out with a warning.
//! - `w:footnoteReference` and `w:endnoteReference` refer to a note by its `w:id`. Their marks have
//!   the document's own number formats, starting numbers and restarts ([`super::numbers`]), and
//!   `w:footnoteRef` and `w:endnoteRef` in the note show the same mark. A reference with
//!   `w:customMarkFollows` isn't counted: its mark is the text or the symbol character (`w:sym`) after
//!   it.
//! - The separators (`w:type`) are not notes.
//!
//! The rest is VectorCraft's own. The footnotes, then the endnotes, go after the main text and its
//! text boxes, in the order of the first references to them, each from a new paragraph and followed
//! by the text boxes anchored in it. A note is placed once: another reference to it repeats its mark.
//! Of two notes with one id, the first is read. A reference to no note, and one in a note, a header
//! or a footer, which §17.11 doesn't allow, is left out.

use std::collections::HashMap;

use super::alternate::field_in_form;
use super::numbers::{Numbering, Numbers};
use super::{Archive, El, Reader, Room, attr, local, pictures, reason, relationship};

/// The names of footnotes or endnotes.
struct Kind {
    /// The root element of their part, its relationship and its default name, and what warnings call
    /// them.
    notes: &'static str,
    note: &'static str,
    /// Refers to a note in the text.
    reference: &'static str,
    /// Shows a note's mark in the note.
    mark: &'static str,
}

const KINDS: [Kind; 2] = [
    Kind { notes: "footnotes", note: "footnote", reference: "footnoteReference", mark: "footnoteRef" },
    Kind { notes: "endnotes", note: "endnote", reference: "endnoteReference", mark: "endnoteRef" },
];

/// A notes part.
pub(super) struct Part {
    name: String,
    doc: El,
}

/// The notes parts, in the order of [`KINDS`]. None: the main part refers to none of its notes.
/// An error is why the part can't be read.
pub(super) type Parts = [Option<Result<Part, String>>; KINDS.len()];

/// The kinds of notes, in the order of [`KINDS`], that a text refers to ([`Reader::refers`]).
pub(super) type Referred = [bool; KINDS.len()];

/// The notes parts that the main part `main` refers to, of the kinds `referred`, as far as they fit in
/// `room`.
pub(super) fn read(zip: &Archive, main: &str, referred: Referred, room: &mut Room, cmd: &str) -> Parts {
    let mut referred = referred.into_iter();
    KINDS.map(|kind| {
        referred.next().unwrap_or_default().then(|| {
            let folder = main.rfind('/').and_then(|i| main.get(..=i)).unwrap_or_default();
            let name = relationship(zip, main, kind.notes, cmd).map_err(reason)?.unwrap_or_else(|| format!("{folder}{}.xml", kind.notes));
            let doc = room.read(zip, &name, &[kind.notes], kind.notes, cmd)?;
            Ok(Part { name, doc })
        })
    })
}

/// A note of a notes part.
struct Note<'a> {
    text: &'a El,
    /// The text refers to it.
    referred: bool,
    /// Its automatic mark, once a reference shows it.
    number: Option<String>,
}

/// The footnotes or the endnotes.
#[derive(Default)]
struct List<'a> {
    /// Their part. None: it isn't read.
    part: Option<&'a Part>,
    /// Why the part can't be read.
    unread: Option<&'a str>,
    notes: HashMap<i64, Note<'a>>,
    /// The ids of the notes the text refers to, in the order of the first references.
    order: Vec<i64>,
    /// The automatic marks given.
    numbers: Numbers,
    /// A reference to no note, or in a note, a header or a footer, has been left out.
    unfound: bool,
    /// A note with text or a picture has been placed.
    placed: bool,
}

/// The notes of a document.
#[derive(Default)]
pub(super) struct Notes<'a> {
    /// In the order of [`KINDS`].
    lists: [List<'a>; KINDS.len()],
    /// How the document numbers them.
    pub(super) numbering: Numbering<'a>,
    /// The note being read: the number of its kind in [`KINDS`], and its automatic mark.
    reading: Option<(usize, Option<String>)>,
    /// The notes have been read: what is read now is a header or a footer.
    pub(super) over: bool,
}

impl<'a> Notes<'a> {
    pub(super) fn new(parts: &'a Parts) -> Self {
        let mut notes = Self::default();
        for ((list, part), kind) in notes.lists.iter_mut().zip(parts).zip(&KINDS) {
            match part {
                Some(Ok(part)) => {
                    list.part = Some(part);
                    for n in part.doc.elements().filter(|n| local(n) == Some(kind.note) && matches!(attr(n, "type"), None | Some("normal"))) {
                        if let Some(id) = id(n) {
                            list.notes.entry(id).or_insert(Note { text: n, referred: false, number: None });
                        }
                    }
                }
                Some(Err(why)) => list.unread = Some(why),
                None => {}
            }
        }
        notes
    }

    /// The automatic mark that the element `n` shows: a reference to a note, or the mark in the note
    /// being read.
    pub(super) fn number(&mut self, n: &El) -> Option<String> {
        let name = local(n)?;
        if let Some((kind, number)) = &self.reading
            && KINDS.get(*kind).is_some_and(|k| k.mark == name)
        {
            return number.clone();
        }
        let (kind, (list, _)) = self.lists.iter_mut().zip(&KINDS).enumerate().find(|(_, (_, k))| k.reference == name)?;
        let found = id(n).filter(|_| self.reading.is_none() && !self.over).and_then(|id| list.notes.get_mut(&id).map(|note| (id, note)));
        let Some((id, note)) = found else {
            list.unfound = true;
            return None;
        };
        if !std::mem::replace(&mut note.referred, true) {
            list.order.push(id);
        }
        if attr(n, "customMarkFollows").is_some_and(|v| !matches!(v, "false" | "0" | "off")) {
            return None;
        }
        Some(note.number.get_or_insert_with(|| list.numbers.add(self.numbering.rule(kind))).clone())
    }

    /// What has been moved or left out.
    pub(super) fn warnings(&self) -> Vec<String> {
        let mut warnings = vec![];
        for (list, kind) in self.lists.iter().zip(&KINDS) {
            let notes = kind.notes;
            if list.placed {
                let numbered = list.numbers.run_from().map(|first| format!(", numbered from {first}")).unwrap_or_default();
                warnings.push(format!("the Word document's {notes} were placed after its text{numbered}"));
            }
            warnings.extend(list.numbers.warnings(notes, self.numbering.unread()));
            match list.unread {
                Some(why) if list.unfound => warnings.push(format!("the Word document's {notes} were left out: {why}")),
                None if list.unfound => {
                    warnings.push(format!(
                        "references to {notes} that the Word document doesn't hold, or that are in a note, a header or a footer, were left out"
                    ));
                }
                _ => {}
            }
        }
        warnings
    }
}

/// The id of a note, or of the note that a reference refers to.
fn id(n: &El) -> Option<i64> {
    attr(n, "id")?.trim().parse().ok()
}

impl<'a> Reader<'a> {
    /// The kinds of notes that `body`, the main text, refers to where it is read: not in hidden or
    /// deleted text or in a field's instructions, for example. The text is read for this in a reader of
    /// its own with these styles, which tell the hidden text, and with these fonts, so that it has no
    /// more runs of one formatting than the text placed. The font table tells which symbols can be read,
    /// and so which form of one is placed. Pictures are read there only when they can decide which text
    /// boxes or references are, in the forms after theirs, and when the document shows no others
    /// (`alone`): with those of its theme or its picture bullets, the text placed can come to a limit on
    /// pictures before this reading does. When they aren't read then, a reference in a form that a
    /// picture takes the place of counts too, and every reference counts when a form in a run holds a
    /// field character, since the form taken tells which text is a field's instructions.
    pub(super) fn refers(&self, body: &'a El, alone: bool) -> Referred {
        let held = KINDS.map(|kind| body.descendants().any(|n| local(n) == Some(kind.reference)));
        if held == Referred::default() {
            return held;
        }
        let drawn = pictures::decide_references(body);
        if drawn && !alone && field_in_form(body) {
            return held;
        }
        let drawn = drawn && alone;
        let mut text = Reader {
            theme: self.theme.clone(),
            fonts: self.fonts.clone(),
            font_numbers: self.font_numbers.clone(),
            styles: self.styles.clone(),
            pictures: if drawn { self.pictures.unread(body) } else { pictures::Drawings::default() },
            symbols: self.symbols.unplaced(),
            default_run: self.default_run,
            default_style: self.default_style.clone(),
            default_char_style: self.default_char_style.clone(),
            ..Reader::default()
        };
        text.read_story(body);
        text.text_boxes();
        // What is read up to a limit doesn't tell what is after it.
        if text.full {
            return held;
        }
        // It has no notes, so each reference that is read is one to no note.
        text.notes.lists.map(|list| list.unfound)
    }

    /// Ends the text read and reads the notes it refers to, each followed by the text boxes anchored
    /// in it.
    pub(super) fn place_notes(&mut self, cmd: &str) {
        if self.notes.lists.iter().all(|list| list.order.is_empty()) {
            return;
        }
        self.end_story();
        for kind in 0..KINDS.len() {
            let Some(list) = self.notes.lists.get(kind) else { return };
            let notes: Vec<(&'a El, Option<String>)> =
                list.order.iter().filter_map(|id| list.notes.get(id)).map(|note| (note.text, note.number.clone())).collect();
            // Only a part that is read has notes.
            let Some(part) = list.part.filter(|_| !notes.is_empty()) else { continue };
            self.pictures.enter(&part.name, &part.doc, cmd);
            let start = self.len;
            for (text, number) in notes {
                if self.full {
                    return;
                }
                self.notes.reading = Some((kind, number));
                self.lists.start_again();
                self.read_story(text);
                self.end_story();
                self.text_boxes();
            }
            self.notes.reading = None;
            // What is kept of a story is counted in `len`.
            let placed = self.len > start;
            if let Some(list) = self.notes.lists.get_mut(kind) {
                list.placed = placed;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_zip as zip;

    use vectorcraft_doc::text::NumberStyle;

    use super::super::{FileSource, MAX_BOXES, MAX_FILES, MAX_PARAGRAPHS, MAX_PART, MAX_RUNS, W, child, import, import_within, numbers, parse, text};
    use super::*;
    use crate::tests::{READERS, png};

    /// The paragraphs of the footnotes and of the endnotes count together with the main text's
    /// towards the most a document has.
    #[test]
    fn the_notes_and_the_main_text_share_the_most_paragraphs() {
        let places = |foot: usize, end: usize| {
            let main = format!(
                r#"<w:document xmlns:w="{}"><w:body><w:p><w:r><w:t>Text</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p></w:body></w:document>"#,
                W[0]
            );
            let part = |kind: &Kind, paragraphs: usize| {
                let blank = "<w:p/>".repeat(paragraphs - 1);
                format!(
                    r#"<w:{0} xmlns:w="{1}"><w:{2} w:id="1">{blank}<w:p><w:r><w:t>Note</w:t></w:r></w:p></w:{2}></w:{0}>"#,
                    kind.notes, W[0], kind.note
                )
            };
            let [foot, end] = [part(&KINDS[0], foot), part(&KINDS[1], end)];
            let files = [("word/document.xml", &main), ("word/footnotes.xml", &foot), ("word/endnotes.xml", &end)];
            import(FileSource::Borrowed(&zip::store(&files).unwrap()), READERS, "test").map(|(story, _)| story.paras.len())
        };
        let half = MAX_PARAGRAPHS / 2;
        assert_eq!(places(half, half - 1).unwrap(), MAX_PARAGRAPHS);
        let refused = places(half, half).map_err(|e| e.to_string());
        assert!(refused.as_ref().is_err_and(|e| e.contains("too much text")), "{refused:?}");
    }

    /// The pictures of a note count together with the main text's towards the most placed.
    #[test]
    fn the_notes_and_the_main_text_share_the_most_pictures() {
        let ns = |kind: &str| format!("http://schemas.openxmlformats.org/drawingml/2006/{kind}");
        let names = format!(
            r#"xmlns:w="{}" xmlns:wp="{}" xmlns:a="{}" xmlns:pic="{}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
            W[0],
            ns("wordprocessingDrawing"),
            ns("main"),
            ns("picture")
        );
        let picture = r#"<w:drawing><wp:inline><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="a"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#;
        let main = format!(r#"<w:document {names}><w:body><w:p><w:r>{picture}<w:footnoteReference w:id="1"/></w:r></w:p></w:body></w:document>"#);
        let foot = format!(r#"<w:footnotes {names}><w:footnote w:id="1"><w:p><w:r>{picture}</w:r></w:p></w:footnote></w:footnotes>"#);
        let rels = r#"<Relationships><Relationship Id="a" Type="image" Target="a.png"/></Relationships>"#;
        let image = png(4, 4, [9, 9, 9]);
        let files = [
            ("word/document.xml", main.as_bytes()),
            ("word/_rels/document.xml.rels", rels.as_bytes()),
            ("word/footnotes.xml", foot.as_bytes()),
            ("word/_rels/footnotes.xml.rels", rels.as_bytes()),
            ("word/a.png", image.as_slice()),
        ];
        let zip = zip::store(&files).unwrap();
        let shown = |pictures: usize| {
            let (story, warnings) =
                import_within(FileSource::Borrowed(&zip), pictures::Limits { pictures, ..pictures::Limits::default() }, READERS, "test").unwrap();
            (story.pictures.art.len(), story.pictures.shown.len(), warnings.iter().any(|w| w.contains("past the limits")))
        };
        assert_eq!(shown(2), (1, 2, false), "the image is read once for both parts");
        assert_eq!(shown(1), (1, 1, true));
    }

    /// The main part and the notes parts share the bytes they can unpack to, the footnotes before the
    /// endnotes.
    #[test]
    fn the_notes_parts_and_the_main_part_share_their_bytes() {
        let main = format!(
            r#"<w:document xmlns:w="{}"><w:body><w:p><w:r><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p></w:body></w:document>"#,
            W[0]
        );
        let [foot, end] = KINDS.map(|k| format!(r#"<w:{0} xmlns:w="{1}"><w:{2} w:id="1"><w:p/></w:{2}></w:{0}>"#, k.notes, W[0], k.note));
        let zip = zip::store(&[("word/document.xml", &main), ("word/footnotes.xml", &foot), ("word/endnotes.xml", &end)]).unwrap();
        let zip = Archive::open(&zip, MAX_FILES).unwrap();
        let held = |most: usize| {
            let mut room = Room::after(&zip, "word/document.xml", most);
            read(&zip, "word/document.xml", [true, true], &mut room, "test").map(|part| part.unwrap().is_ok())
        };
        let all = main.len() + foot.len() + end.len();
        assert_eq!(held(MAX_PART), [true, true]);
        assert_eq!(held(all), [true, true]);
        assert_eq!(held(all - 1), [true, false]);
        assert_eq!(held(main.len() + foot.len() - 1), [false, true]);
        assert_eq!(held(main.len()), [false, false]);
    }

    /// A notes part that only text that isn't read refers to is not opened, so its bytes are left for
    /// the endnotes. A reference in text that is read counts.
    #[test]
    fn references_in_text_that_is_not_read_do_not_open_a_notes_part() {
        let run = |props: &str| format!(r#"<w:r>{props}<w:footnoteReference w:id="1"/></w:r>"#);
        let table = |row: &str, cell: &str| format!("<w:tbl><w:tr>{row}<w:tc>{cell}<w:p>{}</w:p></w:tc></w:tr></w:tbl>", run(""));
        // A reference in the second of two cells, which `next` can put in a row of its own.
        let merged = |first: &str, next: &str, second: &str| {
            let cell = |props: &str, runs: &str| format!("<w:tc><w:tcPr>{props}</w:tcPr><w:p>{runs}</w:p></w:tc>");
            format!("<w:tbl><w:tr>{}{next}{}</w:tr></w:tbl>", cell(first, ""), cell(second, &run("")))
        };
        let hidden = |vanish: &str| format!("<w:p>{}</w:p>", run(&format!("<w:rPr>{vanish}</w:rPr>")));
        let field = |kind: &str| format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#);
        let boxed = |props: &str, p: &str| format!("<w:p><w:r>{props}<w:pict><w:txbxContent>{p}</w:txbxContent></w:pict></w:r></w:p>");
        let styles = format!(
            r#"<w:styles xmlns:w="{}"><w:style w:type="character" w:styleId="Hidden"><w:rPr><w:vanish/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Note"><w:rPr><w:vanish/></w:rPr></w:style></w:styles>"#,
            W[0]
        );
        let mut reader = Reader::default();
        reader.styles(&parse(&styles, "word/styles.xml", "test").unwrap());
        let opened = |body: &str| {
            let main =
                format!(r#"<w:document xmlns:w="{}"><w:body>{body}<w:p><w:r><w:endnoteReference w:id="1"/></w:r></w:p></w:body></w:document>"#, W[0]);
            let [foot, end] = KINDS.map(|k| format!(r#"<w:{0} xmlns:w="{1}"><w:{2} w:id="1"><w:p/></w:{2}></w:{0}>"#, k.notes, W[0], k.note));
            let zip = zip::store(&[("word/document.xml", &main), ("word/footnotes.xml", &foot), ("word/endnotes.xml", &end)]).unwrap();
            let zip = Archive::open(&zip, MAX_FILES).unwrap();
            let doc = parse(&main, "word/document.xml", "test").unwrap();
            // The main part and one notes part fit.
            let mut room = Room::after(&zip, "word/document.xml", main.len() + foot.len().max(end.len()));
            let referred = reader.refers(child(&doc, "body").unwrap(), true);
            let [foot, end] = read(&zip, "word/document.xml", referred, &mut room, "test");
            assert_eq!(foot.is_some(), end.unwrap().is_err(), "{body}");
            foot.is_some()
        };
        for left_out in [
            format!("<w:p><w:del>{}</w:del></w:p>", run("")),
            format!("<w:p><w:moveFrom>{}</w:moveFrom></w:p>", run("")),
            table("<w:trPr><w:del/></w:trPr>", ""),
            table("", "<w:tcPr><w:cellDel/></w:tcPr>"),
            merged(r#"<w:hMerge w:val="restart"/>"#, "", "<w:hMerge/>"),
            merged(r#"<w:vMerge w:val="restart"/>"#, "</w:tr><w:tr>", "<w:vMerge/>"),
            hidden("<w:vanish/>"),
            hidden(r#"<w:vanish w:val="0"/><w:vanish/>"#),
            hidden(r#"<w:rStyle w:val="Hidden"/>"#),
            format!(r#"<w:p><w:pPr><w:pStyle w:val="Note"/></w:pPr>{}</w:p>"#, run("")),
            format!("<w:p>{}{}{}{}</w:p>", field("begin"), run(""), field("separate"), field("end")),
            boxed("<w:rPr><w:vanish/></w:rPr>", &format!("<w:p>{}</w:p>", run(""))),
            boxed("", &hidden("<w:vanish/>")),
        ] {
            assert!(!opened(&left_out), "{left_out}");
        }
        for kept in [
            format!("<w:p>{}</w:p>", run("")),
            format!("<w:p><w:ins>{}</w:ins></w:p>", run("")),
            table("<w:trPr/>", "<w:tcPr/>"),
            merged("", "", "<w:hMerge/>"),
            hidden(r#"<w:vanish w:val="0"/>"#),
            hidden(r#"<w:vanish/><w:vanish w:val="false"/>"#),
            hidden(r#"<w:rStyle w:val="Hidden"/><w:vanish w:val="0"/>"#),
            format!("<w:p>{}{}{}{}</w:p>", field("begin"), field("separate"), run(""), field("end")),
            // The text of a field without an end is placed.
            format!("<w:p>{}{}</w:p>", field("begin"), run("")),
            boxed("", &format!("<w:p>{}</w:p>", run(""))),
        ] {
            assert!(opened(&kept), "{kept}");
        }
    }

    /// A reference in a form of alternate content that isn't taken doesn't open a notes part. One in a
    /// text box does, and so does one in a form that is taken when the symbols or pictures before it
    /// can't be read, as none can here.
    #[test]
    fn references_in_forms_that_are_not_taken_do_not_open_a_notes_part() {
        let refers = |inside: &str| {
            let xml = format!(
                r#"<w:document xmlns:w="{}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:new="urn:new"><w:body>{inside}</w:body></w:document>"#,
                W[0]
            );
            let doc = parse(&xml, "word/document.xml", "test").unwrap();
            Reader::default().refers(child(&doc, "body").unwrap(), true)
        };
        let forms = |forms: &[(&str, &str)]| {
            let form = |(prefix, inside): &(&str, &str)| match *prefix {
                "" => format!("<mc:Fallback>{inside}</mc:Fallback>"),
                prefix => format!(r#"<mc:Choice Requires="{prefix}">{inside}</mc:Choice>"#),
            };
            format!("<mc:AlternateContent>{}</mc:AlternateContent>", forms.iter().map(form).collect::<String>())
        };
        let (foot, end) = (r#"<w:footnoteReference w:id="1"/>"#, r#"<w:endnoteReference w:id="1"/>"#);
        let run = |inside: &str| format!("<w:p><w:r>{inside}</w:r></w:p>");
        let (foot_run, end_run) = (run(foot), run(end));
        let symbol = format!("<w:sym/>{foot}");
        let boxed = format!("<w:pict><w:txbxContent>{foot_run}</w:txbxContent></w:pict>");
        // A field that starts in the Fallback of a picture, and a reference in its codes.
        let begin = forms(&[("w", "<w:pict><v:shape><v:imagedata/></v:shape></w:pict>"), ("", r#"<w:fldChar w:fldCharType="begin"/>"#)]);
        let field = format!(r#"{begin}{foot}<w:fldChar w:fldCharType="end"/>"#);
        let unused_field = forms(&[("w", "<w:t>a</w:t>"), ("", r#"<w:fldChar w:fldCharType="begin"/>"#)]);
        let hidden = |vanish: &str| format!("<w:p><w:r><w:rPr><w:vanish/>{vanish}</w:rPr>{foot}</w:r></w:p>");
        let cases = [
            ("the first of two that are read", run(&forms(&[("w", foot), ("", end)])), [true, false]),
            ("one with other namespaces", run(&forms(&[("new", foot), ("", "")])), [false, false]),
            ("the Fallback after it", run(&forms(&[("new", foot), ("", end)])), [false, true]),
            ("an empty one", run(&forms(&[("w", ""), ("", end)])), [false, false]),
            ("after a symbol", run(&forms(&[("w", "<w:sym/>"), ("", end)])), [false, true]),
            ("after an empty one after a symbol", run(&forms(&[("w", "<w:sym/>"), ("w", ""), ("", end)])), [false, true]),
            ("with a symbol", run(&forms(&[("w", &symbol), ("", end)])), [true, false]),
            ("a drawing of other namespaces", run(&forms(&[("new", &boxed), ("", end)])), [true, false]),
            ("after a picture", run(&forms(&[("new", "<w:pict><v:shape><v:imagedata/></v:shape></w:pict>"), ("", end)])), [false, true]),
            ("in a field that starts in the form taken after a picture", run(&field), [false, false]),
            ("after a field's start there that has no end", run(&format!("{begin}{foot}")), [true, false]),
            ("hidden, and a field character of a form that isn't taken", [hidden(""), run(&unused_field)].concat(), [false, false]),
            ("a drawing without a list of prefixes", run(&forms(&[(" ", &boxed), ("", end)])), [false, true]),
            ("a form in a form", run(&forms(&[("w", &forms(&[("new", foot), ("", end)]))])), [false, true]),
            ("forms of a drawing", run(&format!("<w:pict>{}</w:pict>", forms(&[("new", &boxed), ("", end)]))), [true, false]),
            ("paragraphs", forms(&[("new", &foot_run), ("w", &end_run), ("", &foot_run)]), [false, true]),
            ("paragraphs of a text box", run(&boxed.replace(&foot_run, &forms(&[("new", &foot_run), ("", &end_run)]))), [false, true]),
            ("a run shown by a form of its properties", hidden(&forms(&[("w", r#"<w:vanish w:val="0"/>"#)])), [true, false]),
            ("one hidden aside from a form that isn't taken", hidden(&forms(&[("new", r#"<w:vanish w:val="0"/>"#)])), [false, false]),
        ];
        for (case, inside, expected) in cases {
            assert_eq!(refers(&inside), expected, "{case}");
        }
    }

    /// The font table tells whether a symbol can be read, and so whether the reference in the form after
    /// it counts.
    #[test]
    fn references_after_a_symbol_of_the_font_table_do_not_open_a_notes_part() {
        let table = format!(r#"<w:fonts xmlns:w="{}"><w:font w:name="Marks"><w:charset w:val="02"/></w:font></w:fonts>"#, W[0]);
        let zip = zip::store(&[("word/fontTable.xml", &table)]).unwrap();
        let zip = Archive::open(&zip, MAX_FILES).unwrap();
        let refers = |font: &str| {
            let forms = format!(
                r#"<mc:AlternateContent><mc:Choice Requires="w"><w:sym w:font="{font}" w:char="85"/></mc:Choice><mc:Fallback><w:footnoteReference w:id="1"/></mc:Fallback></mc:AlternateContent>"#
            );
            let main = format!(
                r#"<w:document xmlns:w="{}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><w:body><w:p><w:r>{forms}</w:r></w:p></w:body></w:document>"#,
                W[0]
            );
            let reader = Reader { symbols: super::super::symbols::Symbols::new(&zip, "word/document.xml", "test"), ..Reader::default() };
            reader.refers(child(&parse(&main, "part", "test").unwrap(), "body").unwrap(), true)
        };
        assert_eq!(refers("Marks"), [false, false]);
        assert_eq!(refers("Arial"), [true, false]);
    }

    /// The references after the place where reading the text for them comes to a limit count too.
    #[test]
    fn references_past_a_limit_open_their_notes_part() {
        let referred = |boxes: usize| {
            let boxes = "<w:txbxContent/>".repeat(boxes);
            let reference = r#"<w:p><w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#;
            let main =
                format!(r#"<w:document xmlns:w="{}"><w:body><w:p><w:r><w:pict>{boxes}</w:pict></w:r></w:p>{reference}</w:body></w:document>"#, W[0]);
            Reader::default().refers(child(&parse(&main, "part", "test").unwrap(), "body").unwrap(), true)
        };
        assert_eq!(referred(1), [true, false]);
        assert_eq!(referred(MAX_BOXES + 1), [true, false]);
    }

    /// Reading the text for its references tells its fonts apart as placing it does: runs that name one
    /// font in a style and in their own formatting are one run, and don't come to the limit on runs.
    #[test]
    fn reading_the_text_for_references_takes_the_fonts_of_its_styles() {
        let fonts = |name: &str| format!(r#"<w:rPr><w:rFonts w:ascii="{name}"/></w:rPr>"#);
        let style = |id: &str| format!(r#"<w:style w:type="character" w:styleId="{id}">{}</w:style>"#, fonts(id));
        let styles = format!(r#"<w:styles xmlns:w="{}">{}{}</w:styles>"#, W[0], style("First"), style("Second"));
        let mut reader = Reader::default();
        reader.styles(&parse(&styles, "word/styles.xml", "test").unwrap());
        let referred = |own: &str| {
            let pair = format!(r#"<w:r><w:rPr><w:rStyle w:val="Second"/></w:rPr><w:t>a</w:t></w:r><w:r>{}<w:t>a</w:t></w:r>"#, fonts(own))
                .repeat(MAX_RUNS / 2);
            let hidden = r#"<w:r><w:rPr><w:vanish/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
            let main = format!(r#"<w:document xmlns:w="{}"><w:body><w:p>{pair}<w:r><w:t>b</w:t></w:r>{hidden}</w:p></w:body></w:document>"#, W[0]);
            reader.refers(child(&parse(&main, "part", "test").unwrap(), "body").unwrap(), true)
        };
        assert_eq!(referred("Second"), [false, false]);
        assert_eq!(referred("Third"), [true, false], "the limit on runs");
    }

    /// A reference in a form of a drawing counts when that form is placed: when the picture of the form
    /// before it can't be read.
    #[test]
    fn references_in_a_form_that_a_picture_takes_the_place_of_do_not_count() {
        let ns = |kind: &str| format!("http://schemas.openxmlformats.org/drawingml/2006/{kind}");
        let picture = r#"<w:drawing><wp:inline><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="a"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#;
        let boxed = r#"<w:pict><w:txbxContent><w:p><w:r><w:footnoteReference w:id="1"/></w:r></w:p></w:txbxContent></w:pict>"#;
        let forms = |first: &str, second: &str| {
            format!("<mc:AlternateContent><mc:Choice Requires=\"v\">{first}</mc:Choice><mc:Fallback>{second}</mc:Fallback></mc:AlternateContent>")
        };
        let image = png(4, 4, [9, 9, 9]);
        // The references that count, and whether a picture can decide, in a document whose text shows the
        // only pictures (`alone`) or not.
        let referred_when = |alone: bool, drawing: &str, image: &[u8]| {
            let main = format!(
                r#"<w:document xmlns:w="{}" xmlns:wp="{}" xmlns:a="{}" xmlns:pic="{}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><w:body><w:p><w:r>{drawing}</w:r></w:p></w:body></w:document>"#,
                W[0],
                ns("wordprocessingDrawing"),
                ns("main"),
                ns("picture")
            );
            let rels = r#"<Relationships><Relationship Id="a" Type="image" Target="a.png"/></Relationships>"#;
            let files = [("word/document.xml", main.as_bytes()), ("word/_rels/document.xml.rels", rels.as_bytes()), ("word/a.png", image)];
            let zip = zip::store(&files).unwrap();
            let zip = Archive::open(&zip, MAX_FILES).unwrap();
            let drawings = pictures::Drawings::new(&zip, "word/document.xml", pictures::Limits::default(), READERS, "test").unwrap();
            let reader = Reader { pictures: drawings, ..Reader::default() };
            let doc = parse(&main, "word/document.xml", "test").unwrap();
            let body = child(&doc, "body").unwrap();
            (reader.refers(body, alone), pictures::decide_references(body))
        };
        let referred = |drawing: &str, image: &[u8]| referred_when(true, drawing, image);
        assert_eq!(referred(&forms(picture, boxed), &image), ([false, false], true));
        assert_eq!(referred(&forms(picture, boxed), b"damaged"), ([true, false], true));
        // So is one in the run itself.
        let reference = r#"<w:t>a</w:t><w:endnoteReference w:id="1"/>"#;
        assert_eq!(referred(&forms(picture, reference), &image), ([false, false], true));
        assert_eq!(referred(&forms(picture, reference), b"damaged"), ([false, true], true));
        assert_eq!(referred(&forms(&format!("{picture}{reference}"), reference), &image), ([false, true], false));
        // A form before the picture that is never taken decides nothing.
        let untaken = |form: &str| forms(picture, reference).replacen("<mc:Choice", &format!("{form}<mc:Choice"), 1);
        for requires in ["", r#" Requires="undeclared""#, r#" xmlns:new="urn:new" Requires="new""#] {
            let three = untaken(&format!("<mc:Choice{requires}>{reference}</mc:Choice>"));
            assert_eq!(referred(&three, &image), ([false, false], true), "{requires}");
            assert_eq!(referred(&three, b"damaged"), ([false, true], true), "{requires}");
        }
        // The picture tells whether the text after the forms is in a field that starts in the second.
        let begin = forms(picture, r#"<w:fldChar w:fldCharType="begin"/>"#);
        let field = format!(r#"{begin}{reference}<w:fldChar w:fldCharType="end"/>"#);
        assert_eq!(referred(&field, &image), ([false, true], true));
        assert_eq!(referred(&field, b"damaged"), ([false, false], true));
        for image in [&image[..], b"damaged"] {
            assert_eq!(referred_when(false, &field, image), ([false, true], true));
        }
        // So does one next to a reference that isn't read: in a form that isn't taken, or in ruby text.
        for unread in [forms("", reference), format!("<w:ruby><w:rt><w:r>{reference}</w:r></w:rt></w:ruby>")] {
            let next_to = field.replacen(picture, &format!("{picture}{unread}"), 1);
            assert_eq!(referred(&next_to, &image), ([false, true], true), "{unread}");
            assert_eq!(referred(&next_to, b"damaged"), ([false, false], true), "{unread}");
        }
        // The pictures of the theme or of picture bullets could keep that picture out.
        assert_eq!(referred_when(false, &forms(picture, boxed), &image), ([true, false], true));
        // A picture that fills a shape shows with the text boxes of the next form.
        let filled = r#"<w:drawing><wp:inline><a:graphic><a:graphicData><a:sp><a:spPr><a:xfrm><a:ext cx="12700" cy="12700"/></a:xfrm><a:blipFill><a:blip r:embed="a"/></a:blipFill></a:spPr></a:sp></a:graphicData></a:graphic></wp:inline></w:drawing>"#;
        assert_eq!(referred(&forms(filled, boxed), &image), ([true, false], false));
        // Not with those of a form with text.
        let with_text = forms(filled, &format!("<w:t>a</w:t>{boxed}"));
        assert_eq!(referred(&with_text, &image), ([false, false], true));
        assert_eq!(referred(&with_text, b"damaged"), ([true, false], true));
        // It takes the place of a reference in the run.
        assert_eq!(referred(&forms(filled, reference), &image), ([false, false], true));
        assert_eq!(referred(&forms(filled, reference), b"damaged"), ([false, true], true));
        // So can a picture of the theme, which isn't read here: every reference counts.
        let styled = r#"<w:drawing><wp:inline><a:graphic><a:graphicData><a:sp><a:style><a:fillRef idx="1"/></a:style></a:sp></a:graphicData></a:graphic></wp:inline></w:drawing>"#;
        assert_eq!(referred_when(false, &field.replacen(picture, styled, 1), &image), ([false, true], true));
        let object = format!(r#"<w:object><v:shape><v:imagedata r:id="a"/></v:shape>{}</w:object>"#, forms(boxed, ""));
        assert_eq!(referred(&object, &image), ([false, false], true));
        assert_eq!(referred(&object, b"damaged"), ([true, false], true));
        // A text box that isn't read, in a frame that isn't shown or a shape's definition, is none of its form's.
        let frame = "<wp:inline><a:graphic><a:graphicData><w:txbxContent/></a:graphicData></a:graphic></wp:inline>";
        let framed = picture.replacen("<w:drawing>", &format!("<w:drawing>{frame}"), 1);
        assert_eq!(referred(&forms(&framed, boxed), &image), ([false, false], true));
        let defined = format!("<w:pict><v:shapetype><w:txbxContent/></v:shapetype></w:pict>{picture}");
        assert_eq!(referred(&forms(&defined, boxed), &image), ([false, false], true));
        // A picture doesn't decide on a text box next to the drawing or in its own form, or on the one it is in.
        assert_eq!(referred(&format!("{picture}{boxed}"), &image), ([true, false], false));
        assert_eq!(referred(&forms(&format!("{picture}{boxed}"), boxed), &image), ([true, false], false));
        let inside = format!("<w:pict><w:txbxContent><w:p><w:r>{picture}<w:footnoteReference w:id=\"1\"/></w:r></w:p></w:txbxContent></w:pict>");
        assert_eq!(referred(&forms(&inside, boxed), &image), ([true, false], false));
    }

    /// However often the text and the notes refer to a note, it is read once.
    #[test]
    fn a_note_is_listed_once_however_often_it_is_referred_to() {
        let element = |xml: &str| parse(&xml.replacen(' ', &format!(r#" xmlns:w="{}" "#, W[0]), 1), "part", "test").unwrap();
        let doc = element(r#"<w:footnotes w:x=""><w:footnote w:id="1"/><w:footnote w:id="1"/><w:footnote w:id="2"/></w:footnotes>"#);
        let parts = [Some(Ok(Part { name: "word/footnotes.xml".into(), doc })), None];
        let mut notes = Notes::new(&parts);
        let [second, first] = [2, 1].map(|id| element(&format!(r#"<w:footnoteReference w:id="{id}"/>"#)));
        for _ in 0..1000 {
            assert_eq!(notes.number(&second).as_deref(), Some("1"));
            assert_eq!(notes.number(&first).as_deref(), Some("2"));
        }
        let [list, _] = &notes.lists;
        let last = Some((2, NumberStyle::Arabic));
        assert_eq!((list.order.as_slice(), list.numbers.last, list.notes.len()), (&[2, 1][..], last, 2));
        notes.reading = Some((0, Some("1".into())));
        assert_eq!(notes.number(&first), None);
        let [list, _] = &notes.lists;
        assert_eq!((list.order.len(), list.numbers.last, list.unfound), (2, last, true));
    }

    /// Long numbers count towards the most text a document has, at each reference that shows them. The
    /// notes referred to past it are not numbered.
    #[test]
    fn long_note_numbers_count_towards_the_most_text() {
        // 3,978 is the letter z 153 times.
        let shown = text::MAX_TEXT / 153;
        let main = |then: &str| {
            let references = [r#"<w:footnoteReference w:id="1"/>"#.repeat(shown), then.to_string()].concat();
            let format = r#"<w:footnotePr><w:numFmt w:val="lowerLetter"/><w:numStart w:val="3978"/></w:footnotePr>"#;
            let xml = format!(
                r#"<w:document xmlns:w="{}"><w:body><w:p><w:r>{references}</w:r></w:p><w:sectPr>{format}</w:sectPr></w:body></w:document>"#,
                W[0]
            );
            parse(&xml, "word/document.xml", "test").unwrap()
        };
        let foot = r#"<w:footnote w:id="1"/><w:footnote w:id="2"/><w:footnote w:id="3"/>"#;
        let foot = parse(&format!(r#"<w:footnotes xmlns:w="{}">{foot}</w:footnotes>"#, W[0]), "part", "test").unwrap();
        let parts = [Some(Ok(Part { name: "word/footnotes.xml".into(), doc: foot })), None];
        let zip = zip::store(&[("word/document.xml", "")]).unwrap();
        let zip = Archive::open(&zip, MAX_FILES).unwrap();
        let read = |doc: &El| {
            let numbering = numbers::read(&zip, "word/document.xml", doc, &mut Room::after(&zip, "", MAX_PART), "test");
            let mut r = Reader { notes: Notes { numbering, ..Notes::new(&parts) }, ..Reader::default() };
            r.block(child(doc, "body").unwrap(), 0);
            let [list, _] = &r.notes.lists;
            (r.len, r.full, [1, 2, 3].map(|id| list.notes[&id].number.as_ref().map(String::len)))
        };
        assert_eq!(read(&main("")), (153 * shown, false, [Some(153), None, None]));
        let (_, full, lengths) = read(&main(r#"<w:footnoteReference w:id="2"/><w:footnoteReference w:id="3"/>"#));
        assert_eq!((full, lengths), (true, [Some(153), Some(154), None]), "the second number doesn't fit");
    }
}
