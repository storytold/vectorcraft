//! The document's ICC profile: in the `/Document` dictionary, a `/Binary` dictionary under
//! `AI12 Document Profile Data`, the profile's file as ASCII85 in comment lines, each after one `%`,
//! up to `~>`, and beside it its size in bytes, `AI12 Document Profile Size` (`/Int`). It is the
//! profile of the document's color mode, whose colors are numbers in it: the document is tagged
//! with it and keeps its bytes. One that is damaged, isn't as long as its size says, holds colors
//! of the other mode or can't be used leaves the document untagged, with a note.

use vectorcraft_color::cms::icc::MAX_PROFILE;

use super::document::{find_holder, find_keyed, typed};
use super::{Document, Lexer, Obj, V};

/// The key of the profile's bytes.
const DATA: &str = "AI12 Document Profile Data";
/// The key of their count.
const SIZE: &str = "AI12 Document Profile Size";
/// Most bytes of a profile read: the most that can be used.
const MAX_ICC: usize = MAX_PROFILE - 1;
/// Most characters of ASCII85 read: what [`MAX_ICC`] bytes take, five for four.
const MAX_ENCODED: usize = MAX_ICC / 4 * 5 + 5;

/// The profile as far as it is read, its data left in the editing data until [`Self::tag`].
#[derive(Default)]
pub(super) struct ProfileRead<'a> {
    record: Option<Record<'a>>,
}

/// The profile of a `/Document` dictionary.
struct Record<'a> {
    /// Its ASCII85 lines; `None` when the entry isn't binary data.
    data: Option<&'a [u8]>,
    /// Its size as the file gives it, when it does; `Some(None)`: not as a whole number.
    size: Option<Option<f64>>,
}

impl<'a> ProfileRead<'a> {
    /// Keep the profile of the `/Document` dictionary `o`, read with `lex`, unless one before it had
    /// one. An entry that is a dictionary goes before one that isn't.
    pub(super) fn document(&mut self, o: &Obj, lex: &Lexer<'a>) {
        if self.record.is_none()
            && let Some(holder) = find_holder(o, DATA, 0).or_else(|| find_keyed(o, DATA, 0))
        {
            let data = match holder.get(DATA) {
                Some([V::Obj(binary)]) => binary.data.as_ref().map(|at| lex.slice(at.start, at.end)),
                _ => None,
            };
            self.record = Some(Record { data, size: holder.get(SIZE).map(|_| typed(holder, SIZE, "Int")) });
        }
    }

    /// Tag `doc`, its color mode set, with the profile → a note when the file has one that isn't
    /// used.
    pub(super) fn tag(&mut self, doc: &mut Document) -> Option<String> {
        let Record { data, size } = self.record.take()?;
        let mode = doc.color_mode;
        let damaged = || format!("its data is damaged or takes {} MB or more", MAX_PROFILE >> 20);
        let tagged = data.and_then(decode).ok_or_else(damaged).and_then(|icc| {
            if size.is_some_and(|size| size != Some(icc.len() as f64)) {
                return Err(format!("its data is {} bytes long, not as long as the file says", icc.len()));
            }
            vectorcraft_pdf::tag_icc(doc, &icc, mode).map_err(|e| e.to_string())
        });
        tagged.err().map(|why| format!("the color profile in the file's editing data can't be used: {why}"))
    }
}

/// The bytes of the ASCII85 `text`, the comment lines after a `/Binary : /ASCII85Decode ,` up to
/// their end; `None` when it is malformed or holds more than [`MAX_ICC`] bytes.
fn decode(text: &[u8]) -> Option<Vec<u8>> {
    let end = crate::import::lex::ascii85_end(text)?;
    let mut lines = text.get(..end.start)?.split(|b| matches!(b, b'\r' | b'\n'));
    // The rest of the line the entry is on.
    if !lines.next()?.trim_ascii().is_empty() {
        return None;
    }
    let mut encoded: Vec<u8> = vec![];
    for line in lines.filter(|line| !line.is_empty()) {
        // White space isn't data, so it doesn't count.
        let characters = line.strip_prefix(b"%")?.iter().filter(|b| !b.is_ascii_whitespace());
        if encoded.len() + characters.clone().count() > MAX_ENCODED {
            return None;
        }
        encoded.extend(characters);
    }
    encoded.extend_from_slice(b"~>");
    crate::ps::ascii85_decode_within(std::str::from_utf8(&encoded).ok()?, MAX_ICC)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::cms::{self, DISPLAY_P3, GENERIC_CMYK};
    use vectorcraft_doc::ColorMode;
    use vectorcraft_testkit::ai;

    const START: &str = "%_/Binary : /ASCII85Decode ,\r\n";
    const END: &str = "/Int (AI12 Document Profile Size) ,\r\n";

    /// The file of the built-in profile `name` with another creation date: no available profile is
    /// the same.
    fn icc(name: &str) -> Vec<u8> {
        let mut icc = cms::icc_bytes(name).unwrap().to_vec();
        icc[30] ^= 1;
        icc
    }

    /// The editing data of a document of a square in `mode`, which holds the profile `icc`, cut into
    /// what comes before the profile's lines, those lines and what follows them.
    fn program(mode: ColorMode, icc: &[u8]) -> [String; 3] {
        let model = if mode == ColorMode::Cmyk { 2 } else { 1 };
        let square = format!("0 1 1 0 1 0 0 Xa\n{}f\n", ai::rect(10.0, 10.0, 60.0, 60.0));
        let text = ai::editing_data(100.0, 100.0, &ai::layer("Art", &square));
        let text = text.replacen("%%EndComments\n", &format!("%AI9_ColorModel: {model}\n%%EndComments\n"), 1);
        let (head, art) = text.split_once("%%EndSetup\n").unwrap();
        [
            format!("{head}%%EndSetup\n%AI9_BeginDocumentData\r\n%_/Document :\r\n%_/Dictionary :\r\n"),
            lines(icc, &icc.len().to_string()),
            format!("%_; /NotRecorded ,\r\n%_;\r\n%AI9_EndDocumentData\r\n{art}"),
        ]
    }

    /// The profile's lines for the bytes `icc` and the size `size`.
    fn lines(icc: &[u8], size: &str) -> String {
        let mut encoded = String::new();
        crate::ps::push_ascii85_comments(&mut encoded, icc);
        format!("{START}{}%_; ({DATA}) ,\r\n%_{size} {END}", encoded.replace('\n', "\r\n"))
    }

    /// The document `text` opens as, its square read, with the notes on its profile.
    fn open(text: &str) -> (Document, Vec<String>) {
        let (doc, mut notes) = crate::ai_alone(text.as_bytes()).unwrap();
        assert_eq!(doc.layers[0].children().map(Vec::len), Some(1), "the square is read");
        notes.retain(|note| note.contains("color profile"));
        (doc, notes)
    }

    fn profile_bytes(name: Option<&String>) -> Option<Vec<u8>> {
        name.map(|name| cms::icc_bytes(name).unwrap().to_vec())
    }

    /// The profile tags the document in the slot of its color mode, and the document keeps its bytes:
    /// nothing else has them here. Its end may be split across two lines, and the size may be left out.
    #[test]
    fn the_documents_profile_tags_it_in_its_color_mode() {
        for (mode, name) in [(ColorMode::Rgb, DISPLAY_P3), (ColorMode::Cmyk, GENERIC_CMYK)] {
            let icc = icc(name);
            let [before, lines, after] = program(mode, &icc);
            let split = lines.replacen("~>", "~\r\n%>", 1);
            let unsized_lines = lines.replacen(&format!("%_{} {END}", icc.len()), "", 1);
            assert!(split != lines && unsized_lines != lines);
            for (what, lines) in [("written", &lines), ("a split end", &split), ("no size", &unsized_lines)] {
                let (doc, notes) = open(&format!("{before}{lines}{after}"));
                assert_eq!(notes, Vec::<String>::new(), "{name}, {what}");
                let (rgb, cmyk) = (profile_bytes(doc.color_profiles.rgb.as_ref()), profile_bytes(doc.color_profiles.cmyk.as_ref()));
                let want = if mode == ColorMode::Rgb { (Some(icc.clone()), None) } else { (None, Some(icc.clone())) };
                assert!((rgb, cmyk) == want, "{name}, {what}: {:?}", doc.color_profiles);
            }
        }
    }

    /// Another file of the sRGB profile is the built-in sRGB: the document isn't in a space of its own
    /// that only looks the same. So is one with bytes past the size its header gives, or fewer than it.
    #[test]
    fn another_file_of_srgb_tags_the_document_with_the_built_in_one() {
        let srgb = icc(cms::SRGB);
        assert!(srgb != cms::icc_bytes(cms::SRGB).unwrap().to_vec());
        let padded = [&srgb[..], &[0; 3]].concat();
        let larger = [&u32::try_from(srgb.len() + 3).unwrap().to_be_bytes()[..], &srgb[4..]].concat();
        let [before, _, after] = program(ColorMode::Rgb, &icc(DISPLAY_P3));
        for (what, srgb) in [("another date", srgb), ("padded", padded), ("a larger size", larger)] {
            let (doc, notes) = open(&format!("{before}{}{after}", lines(&srgb, &srgb.len().to_string())));
            assert_eq!((doc.color_profiles.rgb.as_deref(), notes), (Some(cms::SRGB), vec![]), "{what}");
        }
    }

    /// The profile's lines under the same key in a dictionary before the `/Document` dictionary aren't
    /// the document's.
    #[test]
    fn only_the_document_dictionary_holds_the_profile() {
        let icc = icc(DISPLAY_P3);
        let [before, own, after] = program(ColorMode::Rgb, &icc);
        let elsewhere = format!("%_/Dictionary :\r\n{}%_;\r\n%AI9_BeginDocumentData", lines(b"not a profile", "13"));
        let before = before.replacen("%AI9_BeginDocumentData", &elsewhere, 1);
        assert_eq!(before.matches(DATA).count(), 1);
        let (doc, notes) = open(&format!("{before}{own}{after}"));
        assert_eq!(notes, Vec::<String>::new());
        assert!(profile_bytes(doc.color_profiles.rgb.as_ref()) == Some(icc));
        let (doc, notes) = open(&format!("{before}{after}"));
        assert_eq!((doc.color_profiles.is_empty(), notes), (true, vec![]));
    }

    /// The data of a `/Binary` dictionary that isn't the entry's value isn't the profile's: the entry
    /// holds none, and a note says so.
    #[test]
    fn data_of_another_dictionary_isnt_the_profiles() {
        let [before, own, after] = program(ColorMode::Rgb, &icc(DISPLAY_P3));
        let (binary, _) = own.split_once("%_; (").unwrap();
        let loose = format!("{binary}%_;\r\n");
        let empty = format!("%_/Binary :\r\n%_; ({DATA}) ,\r\n");
        let document = format!("{loose}%_/Document :\r\n{empty}%_;\r\n%AI9_BeginDocumentData");
        for (what, text) in [
            ("one before the document's", before.replacen("%AI9_BeginDocumentData", &document, 1) + &after),
            ("one beside the value", format!("{before}{loose}{empty}{after}")),
            ("one in the value", format!("{before}%_/Dictionary :\r\n{loose}%_; ({DATA}) ,\r\n{after}")),
        ] {
            assert_eq!((text.matches(START).count(), text.matches(DATA).count()), (1, 1), "{what}");
            let (doc, notes) = open(&text);
            assert!(doc.color_profiles.is_empty(), "{what}: {:?}", doc.color_profiles);
            assert!(notes.len() == 1 && notes[0].contains("damaged"), "{what}: {notes:?}");
        }
    }

    /// A profile's own header may give another size than its file has, as some writers leave it: it is
    /// used and keeps its bytes, as a profile loaded from such a file does.
    #[test]
    fn a_padded_profile_is_kept_as_it_is() {
        let mut icc = icc(DISPLAY_P3);
        let [before, _, after] = program(ColorMode::Rgb, &icc);
        icc.extend([0; 3]);
        let (doc, notes) = open(&format!("{before}{}{after}", lines(&icc, &icc.len().to_string())));
        assert_eq!(notes, Vec::<String>::new());
        assert!(profile_bytes(doc.color_profiles.rgb.as_ref()) == Some(icc));
    }

    /// A profile that is damaged, isn't as long as the file says, isn't one of the document's color
    /// mode or isn't a profile leaves the document untagged, with one note that says why.
    #[test]
    fn a_profile_that_cant_be_used_leaves_the_document_untagged_with_a_note() {
        let icc = icc(DISPLAY_P3);
        let len = icc.len().to_string();
        let [before, own, after] = program(ColorMode::Rgb, &icc);
        let row = own.lines().nth(2).unwrap();
        let longer = (icc.len() + 1).to_string();
        let not_binary = format!("%_/Dictionary :\r\n%_; ({DATA}) ,\r\n%_{len} {END}");
        let disagrees = "not as long as the file says";
        for (what, lines, why) in [
            ("a size that disagrees", lines(&icc, &longer), disagrees),
            ("a size that isn't a number", lines(&icc, &format!("({len})")), disagrees),
            ("a fractional size", lines(&icc, &format!("{len}.5")), disagrees),
            ("data cut short", lines(&icc[..icc.len() - 4], &len), disagrees),
            ("a character that isn't ASCII85", own.replacen(row, &format!("%{{{}", &row[2..]), 1), "damaged"),
            ("a line that isn't a comment", own.replacen(row, &format!("x{row}"), 1), "damaged"),
            ("another dictionary", not_binary, "damaged"),
            ("a string", format!("%_(profile) /String ({DATA}) ,\r\n%_{len} {END}"), "damaged"),
            ("a number", format!("%_{len} /Int ({DATA}) ,\r\n%_{len} {END}"), "damaged"),
            ("no bytes", lines(b"", "0"), "invalid ICC profile"),
            ("other bytes", lines(&[7; 200], "200"), "invalid ICC profile"),
            (
                "a CMYK profile",
                lines(&cms::icc_bytes(GENERIC_CMYK).unwrap(), &cms::icc_bytes(GENERIC_CMYK).unwrap().len().to_string()),
                "is not an RGB profile",
            ),
        ] {
            assert_ne!(lines, own, "{what}");
            let (doc, notes) = open(&format!("{before}{lines}{after}"));
            assert!(doc.color_profiles.is_empty(), "{what}: {:?}", doc.color_profiles);
            assert!(notes.len() == 1 && notes[0].contains(why), "{what}: {notes:?}");
        }
        // The same RGB profile in CMYK data.
        let cmyk = before.replacen("%AI9_ColorModel: 1", "%AI9_ColorModel: 2", 1);
        let (doc, notes) = open(&format!("{cmyk}{own}{after}"));
        assert_eq!(doc.color_mode, ColorMode::Cmyk);
        assert!(doc.color_profiles.is_empty(), "{:?}", doc.color_profiles);
        assert!(notes.len() == 1 && notes[0].contains("is not a CMYK profile"), "{notes:?}");
    }

    /// Data of as many bytes as a profile can't have isn't decoded, in its short form for zeros too.
    #[test]
    fn data_past_the_limit_is_refused() {
        let text = |count: usize, rest: &str| [b"\r\n%", "z".repeat(count).as_bytes(), rest.as_bytes(), b"~>"].concat();
        // Four digits are three bytes.
        assert_eq!(decode(&text(MAX_PROFILE / 4 - 1, "!!!!")).map(|icc| icc.len()), Some(MAX_PROFILE - 1));
        assert_eq!(decode(&text(MAX_PROFILE / 4, "")), None);
    }

    /// White space between the characters of the data doesn't count toward the limit, however much
    /// there is.
    #[test]
    fn white_space_in_the_data_isnt_counted() {
        let blanks = " \t".repeat(MAX_ENCODED / 2 + 1);
        assert_eq!(decode(format!("\r\n%zz{blanks}z\r\n%{blanks}z~>").as_bytes()), Some(vec![0; 16]));
    }
}
