//! The headers and footers of a Word document (ECMA-376 Part 1 §17.10): the parts that its sections
//! refer to, and their place after the document's text.
//!
//! - A section's properties (`w:sectPr`, §17.6) are in its last paragraph's (§17.6.18), and those of
//!   the last section are at the end of the body (§17.6.17). `w:headerReference` and
//!   `w:footerReference` refer to a part by its relationship, for the first page, for even pages, or
//!   for odd pages, which is every page when even pages have none of their own. A section without a
//!   reference of one kind takes the one of the section before it.
//! - The first page has its own when the section says so (`w:titlePg`, §17.10.6), and even pages have
//!   their own when the document's settings do (`w:evenAndOddHeaders`, §17.10.1).
//!
//! The rest is VectorCraft's own. The headers and footers go after the notes, each from a new
//! paragraph: section after section, first the headers and then the footers, of the first page, of odd
//! pages and of even pages. A part is placed once, with the first section whose pages show it, however
//! many sections refer to it or take it from the section before. The text boxes anchored in
//! the headers and footers come after all of them. The lists start again in each header or footer, and
//! in the text boxes of each one. One that no page shows is left out with its text boxes. Of two
//! references in a section for the same pages, the first is read. A `w:type` that §17.18.36 doesn't
//! list, or none, is read as `default`. A `w:sectPr` in a table, a text box, a note, a header or a
//! footer ends no section, and neither does one whose paragraph mark was deleted or moved away with
//! Track Changes: its text belongs to the next section, which takes its headers and footers where it
//! has none of its own.

use std::collections::HashSet;

use super::super::limits;
use super::alternate::contents;
use super::pictures::Drawings;
use super::{Archive, El, MAX_DEPTH, MAX_FILES, Reader, Room, attr, child, local, on};

/// The headers and the footers of a section, each for the first page, odd pages and even pages, in
/// the order they are placed.
const SLOTS: usize = 6;
/// The slots of the headers, and of the footers.
const PAGES: usize = 3;
/// The places of the first page's and the even pages' among a section's headers, or footers.
const FIRST: usize = 0;
const EVEN: usize = 2;

/// A header or footer part.
struct Part {
    name: String,
    doc: El,
}

/// The headers and footers of a document.
#[derive(Default)]
pub(super) struct Headers {
    /// The ones that a page shows, in the order they are placed.
    parts: Vec<Part>,
    /// One for first or even pages that no page shows has text or a picture.
    unused: bool,
    /// One for odd pages that no page shows, of a deleted section break, has text or a picture.
    deleted: bool,
    /// Why the first of the ones left out can't be read.
    unread: Option<String>,
}

/// A reference to a header or footer.
struct Reference<'a> {
    /// The id of its part's relationship.
    id: &'a str,
    /// It is for odd pages, which every section has.
    odd: bool,
    /// How many others a page of the document shows before the first page that shows it. None: no page
    /// shows it.
    shown: Option<usize>,
}

impl<'a> Reference<'a> {
    /// The reference to `id` in the place `slot` among [`SLOTS`], before a page shows it.
    fn new(id: &'a str, slot: usize) -> Self {
        Self { id, odd: !matches!(slot % PAGES, FIRST | EVEN), shown: None }
    }
}

/// The place among [`SLOTS`] of the header or footer that `n`, a child of a section's properties,
/// refers to.
fn slot(n: &El) -> Option<usize> {
    let kind = match local(n)? {
        "headerReference" => 0,
        "footerReference" => PAGES,
        _ => return None,
    };
    let page = match attr(n, "type") {
        Some("first") => FIRST,
        Some("even") => EVEN,
        _ => 1,
    };
    Some(kind + page)
}

/// Adds the section properties in the paragraphs of `n`, those that [`Reader::block`] reads outside
/// tables, to `ends`, each with whether its paragraph mark was deleted or moved away.
pub(super) fn section_ends<'a>(n: &'a El, depth: usize, ends: &mut Vec<(Option<&'a El>, bool)>) {
    if depth > MAX_DEPTH {
        return;
    }
    for c in contents(n) {
        match local(c) {
            Some("p") => {
                let Some(ppr) = child(c, "pPr") else { continue };
                let deleted = child(ppr, "rPr").is_some_and(|rpr| contents(rpr).any(|c| matches!(local(c), Some("del" | "moveFrom"))));
                ends.extend(child(ppr, "sectPr").map(|section| (Some(section), deleted)));
            }
            Some("sdt") => {
                if let Some(content) = child(c, "sdtContent") {
                    section_ends(content, depth + 1, ends);
                }
            }
            Some("customXml" | "ins" | "moveTo") => section_ends(c, depth + 1, ends),
            _ => {}
        }
    }
}

/// The headers and footers that the sections of the main part `main`, parsed as `doc`, refer to by the
/// relationships in `drawings`, as far as they fit in `room`. Each part is read at most once, and the
/// ones that no page shows are read last, until one of each kind has text or a picture.
pub(super) fn read(zip: &Archive, (main, doc): (&str, &El), drawings: &Drawings, room: &mut Room, cmd: &str) -> Headers {
    let mut out = Headers::default();
    let Some(body) = child(doc, "body") else { return out };
    let mut sections: Vec<(Option<&El>, bool)> = vec![];
    section_ends(body, 0, &mut sections);
    // The last section can have no properties.
    sections.push((child(body, "sectPr"), false));
    // The settings are read when a section has a header or footer for even pages.
    let mut even_pages = false;
    if sections.iter().filter_map(|(section, _)| *section).flat_map(contents).filter_map(slot).any(|slot| slot % PAGES == EVEN) {
        match room.settings(zip, main, cmd) {
            Ok(settings) => even_pages = settings.even_and_odd,
            Err(why) => out.unread = Some(why),
        }
    }
    let mut references: Vec<Reference> = vec![];
    // The number of references that a page shows.
    let mut count = 0;
    // The references of the section being read, its own or taken from the sections before it.
    let mut current: [Option<usize>; SLOTS] = [None; SLOTS];
    // The ids that deleted section breaks give the next section, for the ones it has none of its own for.
    let mut carried: [Option<&str>; SLOTS] = [None; SLOTS];
    // The ids of the second references of a section for the same pages.
    let mut second: HashSet<&str> = HashSet::new();
    for (section, deleted) in sections {
        let mut own: [Option<&str>; SLOTS] = [None; SLOTS];
        for n in section.into_iter().flat_map(contents) {
            let Some(own) = slot(n).and_then(|slot| own.get_mut(slot)) else { continue };
            let id = n.attr("r:id").unwrap_or_default();
            if *own.get_or_insert(id) != id {
                second.insert(id);
            }
        }
        let title_page = section.and_then(|section| child(section, "titlePg")).is_some_and(on);
        for (slot, (own, (current, carried))) in own.into_iter().zip(current.iter_mut().zip(&mut carried)).enumerate() {
            if own.is_some() {
                // This one is in the place of the deleted section break's.
                references.extend(carried.take().map(|id| Reference::new(id, slot)));
            }
            if deleted {
                *carried = own.or(*carried);
                continue;
            }
            if let Some(id) = own.or(carried.take()) {
                *current = Some(references.len());
                references.push(Reference::new(id, slot));
            }
            let shown = match slot % PAGES {
                FIRST => title_page,
                EVEN => even_pages,
                _ => true,
            };
            if shown
                && let Some(reference) = current.and_then(|i| references.get_mut(i))
                && reference.shown.is_none()
            {
                reference.shown = Some(count);
                count += 1;
            }
        }
    }
    // One that a section takes from the section before it can be shown there first, after the others of
    // the section before.
    references.sort_by_key(|r| r.shown.unwrap_or(usize::MAX));
    // The relationships looked at, each one once: the names of their parts can be long. At most as many
    // are looked at as a package can hold files.
    let most = limits::packed(MAX_FILES);
    let mut looked_at: HashSet<&str> = HashSet::new();
    // The package's parts found, in lowercase: it matches names in any ASCII case.
    let mut seen: HashSet<String> = HashSet::new();
    for shown in [true, false] {
        for reference in references.iter().filter(|r| r.shown.is_some() == shown) {
            let found = if reference.odd { out.deleted } else { out.unused };
            if found || !looked_at.insert(reference.id) {
                continue;
            }
            if looked_at.len() > most {
                if shown {
                    out.unread.get_or_insert_with(|| format!("it refers to more than {most}"));
                }
                break;
            }
            let Some(name) = drawings.target(reference.id) else {
                if shown {
                    out.unread.get_or_insert_with(|| "its package names no part for one".to_string());
                }
                continue;
            };
            // A name that isn't in the package is not kept: many long ones would take much memory.
            if zip.contains(&name) && !seen.insert(name.to_ascii_lowercase()) {
                continue;
            }
            match room.read(zip, &name, &["hdr", "ftr"], "a header or a footer", cmd) {
                Ok(doc) if shown => out.parts.push(Part { name, doc }),
                Ok(doc) if reference.odd => out.deleted = holds_something(&doc),
                Ok(doc) => out.unused = holds_something(&doc),
                Err(why) if shown => {
                    out.unread.get_or_insert(why);
                }
                Err(_) => {}
            }
        }
        // Is the part that `id` names none of those looked for, under this id or another one?
        let other = |id: &&str| !looked_at.contains(id) && drawings.target(id).is_none_or(|name| !seen.contains(&name.to_ascii_lowercase()));
        // The names of at most as many parts as a package can hold are compared.
        if shown && (second.len() > most || second.iter().any(other)) {
            out.unread.get_or_insert_with(|| "a section refers to two for the same pages".to_string());
        }
    }
    out
}

/// Does the header or footer `doc` have text, a symbol character or a picture?
fn holds_something(doc: &El) -> bool {
    doc.descendants().any(|n| match local(n) {
        Some("t") => !n.text().trim().is_empty(),
        Some("sym" | "drawing" | "pict" | "object") => true,
        _ => n.name == "w16se:symEx",
    })
}

impl Headers {
    /// What has been moved or left out; `placed`: a header or footer has been placed.
    pub(super) fn warnings(&self, placed: bool) -> Vec<String> {
        let mut warnings = vec![];
        if placed {
            warnings.push("the Word document's headers and footers were placed after its text, each one once".to_string());
        }
        if self.unused {
            warnings.push("the Word document's headers and footers for first or even pages that no section uses were left out".to_string());
        }
        if self.deleted {
            warnings.push("the headers and footers of section breaks deleted from the Word document were left out".to_string());
        }
        if let Some(why) = &self.unread {
            warnings.push(if placed {
                format!("some of the Word document's headers and footers were left out: {why}")
            } else {
                format!("the Word document's headers and footers were left out: {why}")
            });
        }
        warnings
    }
}

impl<'a> Reader<'a> {
    /// Ends the text read and reads the headers and footers, then the text boxes anchored in them. Has
    /// text or a picture of theirs been placed?
    pub(super) fn place_headers(&mut self, headers: &'a Headers, cmd: &str) -> bool {
        if headers.parts.is_empty() {
            return false;
        }
        self.end_story();
        self.notes.over = true;
        // What is kept of a story is counted in `len`.
        let start = self.len;
        let mut boxes: Vec<(&'a Part, Vec<&'a El>)> = vec![];
        for part in &headers.parts {
            if self.full {
                break;
            }
            self.pictures.enter(&part.name, &part.doc, cmd);
            self.lists.start_again();
            self.read_story(&part.doc);
            self.end_story();
            if !self.boxes.is_empty() {
                boxes.push((part, std::mem::take(&mut self.boxes)));
            }
        }
        for (part, found) in boxes {
            // The pictures and shape types in a text box are its part's.
            self.pictures.enter(&part.name, &part.doc, cmd);
            self.boxes = found;
            self.text_boxes();
        }
        self.len > start
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_family = "wasm"))]
    use vectorcraft_doc::source::{SourceError, with_free};
    use vectorcraft_zip as zip;

    use super::super::{FileSource, MAX_PARAGRAPHS, MAX_PART, W, import, import_package, parse, pictures};
    use super::*;
    use crate::tests::READERS;

    const MAIN: &str = "word/document.xml";
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    /// A main part of a paragraph that ends a section, with the properties `sections` give, for each of
    /// them.
    fn main_part(sections: &[String]) -> String {
        let ends: String = sections.iter().map(|s| format!("<w:p><w:pPr><w:sectPr>{s}</w:sectPr></w:pPr></w:p>")).collect();
        format!(r#"<w:document xmlns:w="{}" xmlns:r="{R}"><w:body>{ends}</w:body></w:document>"#, W[0])
    }

    fn header(id: &str, page: &str) -> String {
        format!(r#"<w:headerReference w:type="{page}" r:id="{id}"/>"#)
    }

    fn part_of(root: &str, inside: &str) -> String {
        format!(r#"<w:{root} xmlns:w="{}">{inside}</w:{root}>"#, W[0])
    }

    fn rels(targets: impl IntoIterator<Item = (String, String)>) -> String {
        let one = |(id, target): (String, String)| format!(r#"<Relationship Id="{id}" Type="{R}/header" Target="{target}"/>"#);
        format!("<Relationships>{}</Relationships>", targets.into_iter().map(one).collect::<String>())
    }

    /// The headers and footers of the package of `files`, whose first file is the main part, and the
    /// bytes of `most` that are left.
    fn read_within(files: &[(&str, &str)], most: usize) -> (Headers, usize) {
        let zip = zip::store(files).unwrap();
        let zip = Archive::open(&zip, MAX_FILES).unwrap();
        let doc = parse(files[0].1, MAIN, "test").unwrap();
        let drawings = Drawings::new(&zip, MAIN, pictures::Limits::default(), READERS, "test").unwrap();
        let mut room = Room::after(&zip, MAIN, most);
        let headers = read(&zip, (MAIN, &doc), &drawings, &mut room, "test");
        (headers, room.left)
    }

    fn names(headers: &Headers) -> Vec<&str> {
        headers.parts.iter().map(|p| p.name.as_str()).collect()
    }

    /// However many sections, references and relationships name a part, it is read once.
    #[test]
    fn a_header_part_is_read_once_however_often_it_is_referred_to() {
        let section = [header("a", "default"), header("b", "first"), "<w:titlePg/>".to_string()].concat();
        let main = main_part(&vec![section; 1000]);
        let rels = rels([("a".to_string(), "h.xml".to_string()), ("b".to_string(), "x/../H.XML".to_string())]);
        let part = part_of("hdr", "<w:p/>");
        let (headers, left) = read_within(&[(MAIN, &main), ("word/_rels/document.xml.rels", &rels), ("word/h.xml", &part)], MAX_PART);
        assert_eq!(names(&headers), ["word/H.XML"], "the first page's header comes first");
        assert_eq!(left, MAX_PART - main.len() - part.len());
        assert_eq!((headers.unused, headers.unread), (false, None));
    }

    /// A document that refers to more parts than a package can hold has only that many looked for.
    #[test]
    fn at_most_as_many_header_parts_as_a_package_holds_are_looked_for() {
        let refers_to = |n: usize| {
            let main = main_part(&(0..n).map(|i| header(&format!("r{i}"), "default")).collect::<Vec<_>>());
            // The last of the parts is the only one there.
            let last = format!("word/h{}.xml", n - 1);
            let rels = rels((0..n).map(|i| (format!("r{i}"), format!("h{i}.xml"))));
            let part = part_of("hdr", "<w:p/>");
            read_within(&[(MAIN, &main), ("word/_rels/document.xml.rels", &rels), (&last, &part)], MAX_PART).0
        };
        let headers = refers_to(MAX_FILES);
        assert_eq!(headers.parts.len(), 1);
        assert_eq!(headers.unread.as_deref(), Some("its package has no `word/h0.xml`"));
        assert_eq!(refers_to(MAX_FILES + 1).parts.len(), 0);
    }

    /// A part that unpacks to more than the size the package gives it is damaged: it isn't unpacked
    /// further, and its packed bytes count when there are more of them.
    #[test]
    fn a_header_part_with_an_understated_size_is_damaged() {
        let part = " ".repeat(MAX_PART + 1);
        let mut package = zip::deflate(&[("word/h.xml", &part)], zip::FIXED_TIME, || false).unwrap();
        // The packed and the unpacked size in the only record of the central directory.
        let record = package.windows(4).rposition(|w| w == 0x0201_4b50u32.to_le_bytes()).unwrap();
        let packed = u32::from_le_bytes(package[record + 20..record + 24].try_into().unwrap()) as usize;
        package[record + 24..record + 28].copy_from_slice(&1u32.to_le_bytes());
        let archive = Archive::open(&package, MAX_FILES).unwrap();
        let mut room = Room::after(&archive, MAIN, MAX_PART);
        let why = room.read(&archive, "word/h.xml", &["hdr"], "a header", "test").unwrap_err();
        assert!(why.contains("damaged"), "{why}");
        assert_eq!(room.left, MAX_PART - packed);
    }

    /// The parts of a longer package may share more than [`MAX_PART`] bytes, when there is the memory for
    /// them.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn the_parts_past_the_first_chunk_need_their_memory() {
        let (main, part) = (" ".repeat(MAX_PART), part_of("hdr", ""));
        let package = zip::deflate(&[(MAIN, &main), ("word/h.xml", &part)], zip::FIXED_TIME, || false).unwrap();
        let archive = Archive::open(&package, MAX_FILES).unwrap();
        let read = |free: u64| {
            let mut room = Room::after(&archive, MAIN, 2 * MAX_PART);
            with_free(Some(free), None, || room.read(&archive, "word/h.xml", &["hdr"], "a header", "test")).map(|_| room.left)
        };
        assert_eq!(read(0), Err(SourceError::Memory.to_string()));
        assert_eq!(read(1 << 40), Ok(MAX_PART - archive.work("word/h.xml").unwrap()));
    }

    /// Without the memory for a part past the first chunk's bytes, the ones that fit in those are still read,
    /// as when no package could have more.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn parts_within_the_first_chunk_are_read_when_memory_is_short() {
        let small = part_of("hdr", "");
        let large = [small.as_str(), &" ".repeat(MAX_PART)].concat();
        let parts = [(MAIN, " "), ("word/a.xml", large.as_str()), ("word/b.xml", small.as_str())];
        let package = zip::deflate(&parts, zip::FIXED_TIME, || false).unwrap();
        let archive = Archive::open(&package, MAX_FILES).unwrap();
        let after = MAX_PART - 1 - archive.work("word/b.xml").unwrap();
        // A package of three chunks, one of whose parts may unpack to more than one chunk's bytes.
        let checked = limits::reading_package((3 * 64) << 10, || {
            assert_eq!(limits::unpack(MAX_PART), 3 * MAX_PART);
            for (free, read) in [(0, Err(SourceError::Memory.to_string())), (1 << 40, Ok(()))] {
                let mut room = Room::after(&archive, MAIN, 3 * MAX_PART);
                let mut part =
                    |name: &str, free: u64| with_free(Some(free), None, || room.read(&archive, name, &["hdr"], "a header", "test")).map(drop);
                assert_eq!(part("word/a.xml", free), read);
                assert_eq!(part("word/b.xml", 0), Ok(()));
                assert_eq!((room.most, room.left), (MAX_PART, after), "{free}");
            }
            Ok(())
        });
        checked.unwrap();
    }

    /// The headers, the settings and the relationships of the headers share the bytes that the main part
    /// leaves. The ones that a page shows come before the others.
    #[test]
    fn header_parts_share_the_bytes_of_the_main_part() {
        let main = main_part(&[[header("a", "first"), header("b", "default"), header("c", "even")].concat()]);
        let rels = rels(["a", "b", "c"].map(|id| (id.to_string(), format!("{id}.xml"))));
        let text = part_of("hdr", "<w:p><w:r><w:t>Text</w:t></w:r></w:p>");
        let settings = part_of("settings", "<w:evenAndOddHeaders/>");
        let own_rels = "<Relationships/>";
        let files = [
            (MAIN, main.as_str()),
            ("word/_rels/document.xml.rels", &rels),
            ("word/settings.xml", &settings),
            ("word/a.xml", &text),
            ("word/b.xml", &text),
            ("word/_rels/b.xml.rels", own_rels),
            ("word/c.xml", &text),
        ];
        let within = |most: usize| {
            let (headers, _) = read_within(&files, most);
            (headers.parts.iter().map(|p| p.name.clone()).collect::<Vec<_>>(), headers.unused, headers.unread.is_some())
        };
        let [b, c] = ["word/b.xml", "word/c.xml"].map(str::to_string);
        let shown = main.len() + settings.len() + 2 * text.len() + own_rels.len();
        let all = shown + text.len();
        assert_eq!(within(all), (vec![b.clone(), c.clone()], true, false));
        assert_eq!(within(all - 1), (vec![b.clone(), c.clone()], false, false), "the unused one isn't read");
        assert_eq!(within(shown - 1), (vec![b], false, true));
        assert_eq!(within(shown - text.len() - 1), (vec![c], false, true), "without the relationships of the first one it fits");
        assert_eq!(within(main.len()), (vec![], false, true));
    }

    /// The settings come before the headers when a section has one for even pages. When only the page
    /// background asks for them, the headers come first: their text is placed, and the settings only
    /// tell whether the background has a warning.
    #[test]
    fn the_settings_for_a_background_come_after_the_headers() {
        let text = "<w:p><w:r><w:t>Text</w:t></w:r></w:p>";
        let settings = part_of("settings", "<w:displayBackgroundShape/><w:evenAndOddHeaders/>");
        let rels = rels([("a".to_string(), "h.xml".to_string())]);
        // The paragraphs and the warnings of a document whose header takes all that the main part leaves.
        let places = |page: &str| {
            let main = main_part(&[header("a", page)]).replace("<w:body>", &format!(r#"<w:background w:color="C0504D"/><w:body>{text}"#));
            let mut part = part_of("hdr", text);
            part.push_str(&" ".repeat(MAX_PART - main.len() - part.len()));
            let files = [(MAIN, &main), ("word/_rels/document.xml.rels", &rels), ("word/settings.xml", &settings), ("word/h.xml", &part)];
            let package = zip::store(&files).unwrap();
            // Its parts have the room of a short package.
            let zip = Archive::open(&package, MAX_FILES).unwrap();
            let (story, warnings) = import_package(zip, pictures::Limits::default(), READERS, "test").unwrap();
            (story.paras.len(), warnings)
        };
        let past = |name: &str| format!("with the parts before it, `word/{name}.xml` unpacks to more than 16 MB");
        let background = "the Word document's page background was left out";
        let placed = "the Word document's headers and footers were placed after its text, each one once";
        let unknown = format!("{background}, and whether its pages show one isn't known: {}", past("settings"));
        assert_eq!(places("default"), (2, vec![placed.to_string(), unknown]));
        let left_out = format!("the Word document's headers and footers were left out: {}", past("h"));
        assert_eq!(places("even"), (1, vec![left_out, format!("{background}: placed type has no pages")]));
    }

    /// The paragraphs of the headers count together with the main text's towards the most a document
    /// has.
    #[test]
    fn the_headers_and_the_main_text_share_the_most_paragraphs() {
        let places = |paragraphs: usize| {
            let main = main_part(&[header("a", "default")]).replace("<w:body>", "<w:body><w:p><w:r><w:t>Text</w:t></w:r></w:p>");
            let rels = rels([("a".to_string(), "h.xml".to_string())]);
            let part = part_of("hdr", &["<w:p/>".repeat(paragraphs - 1), "<w:p><w:r><w:t>Header</w:t></w:r></w:p>".to_string()].concat());
            let files = [(MAIN, &main), ("word/_rels/document.xml.rels", &rels), ("word/h.xml", &part)];
            import(FileSource::Borrowed(&zip::store(&files).unwrap()), READERS, "test").map(|(story, _)| story.paras.len())
        };
        // The main text's second paragraph is blank: it is dropped, and counts too.
        assert_eq!(places(MAX_PARAGRAPHS - 2).unwrap(), MAX_PARAGRAPHS - 1);
        let refused = places(MAX_PARAGRAPHS - 1).map_err(|e| e.to_string());
        assert!(refused.as_ref().is_err_and(|e| e.contains("too much text")), "{refused:?}");
    }
}
