//! The document's ICC profile: in the `/Document` dictionary, a `/Binary` dictionary under
//! `AI12 Document Profile Data`, the profile's file as ASCII85 in comment lines, each after one `%`,
//! up to `~>`, and beside it its size in bytes, `AI12 Document Profile Size` (`/Int`). It is the
//! profile of the document's color mode, whose colors are numbers in it: the document is tagged
//! with it and keeps its bytes. One that is damaged, isn't as long as its size says, holds colors
//! of the other mode or can't be used leaves the document untagged, with a note.
//!
//! The samples of the RGB images are numbers in that profile too, and carry none of their own, so
//! the images are tagged with it ([`IntoProfile`]). Data VectorCraft wrote says when its images'
//! are ([`crate::ai_editing::IMAGES_IN_PROFILE`]): without that entry they can be sRGB numbers,
//! and stay untagged, which reads as sRGB. Non-native art comes in from its PDF, whose calibrated
//! RGB colors are read as sRGB numbers: those are converted to the profile.

use vectorcraft_brush::{Brush, BrushKind};
use vectorcraft_color::cms::icc::MAX_PROFILE;
use vectorcraft_doc::source::{Chunks, need_memory};
use vectorcraft_doc::swatches::walk_with_masks;

use super::super::brush::tile_object;
use super::document::{find_holder, find_keyed, typed};
use super::{Arc, Document, HashMap, HashSet, Lexer, Node, NodeId, NodeKind, Obj, V};
use crate::import::rgb_profile::{self, RgbProfile};
use vectorcraft_pdf::RgbNumbers;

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
    /// The `/Document` dictionary has [`crate::ai_editing::IMAGES_IN_PROFILE`].
    pub images: bool,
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
            self.images = typed(holder, crate::ai_editing::IMAGES_IN_PROFILE, "Int") == Some(1.0);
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

/// The colors of a group of non-native art, as its PDF was read
/// ([`vectorcraft_pdf::ImportReport::srgb_but`]).
pub(super) type ForeignColors = Option<Arc<RgbNumbers>>;

/// What of an object of the art read is non-native art, with that art's colors.
#[derive(Clone)]
pub(super) enum Foreign {
    /// The objects in it: it is the group they came in as.
    Members(ForeignColors),
    /// All of it: an object taken out of its group ([`super::Reader::note_ungrouped`]).
    Whole(ForeignColors),
    /// Its paint only: a compound path painted as an object of such art in it is.
    Paint(ForeignColors),
}

impl Foreign {
    /// The colors of the art.
    pub(super) fn colors(&self) -> &ForeignColors {
        match self {
            Self::Members(colors) | Self::Whole(colors) | Self::Paint(colors) => colors,
        }
    }
}

/// The most bytes that the profile takes in the images of a document, each of which holds a copy, for each
/// chunk of the editing data ([`Chunks::of_art`]).
const MAX_TAGS: usize = 256 << 20;
/// The images would take more than that.
const TOO_MANY: &str = "the RGB images don't carry the document's color profile, which is too large for their number: they were converted to sRGB";

/// Puts the art read into the RGB profile the document is tagged with: its RGB images take the
/// profile, and the sRGB colors of non-native art are converted to it. Each object holding the art
/// goes through [`Self::node`], then [`Self::finish`] drops the images no longer used.
pub(super) struct IntoProfile<'a> {
    /// A note when the images don't take the profile.
    pub note: Option<&'static str>,
    /// `None` for a document whose art needs no conversion: the colors of non-native art go back to
    /// the numbers they came in with ([`RgbNumbers::move_back`]).
    profile: Option<RgbProfile>,
    /// The objects that hold non-native art or are some, by their ids.
    foreign: &'a HashMap<NodeId, Foreign>,
    /// The objects that are non-native art themselves, by their ids: those in the tiles of its
    /// patterns.
    tiles: Option<&'a HashMap<NodeId, ForeignColors>>,
    /// The keys of the images with the profile, or in sRGB in its place, by the keys of the images
    /// as they were read.
    keys: HashMap<String, String>,
    /// The images non-native art shows, which stay as they are.
    kept: HashSet<String>,
}

impl<'a> IntoProfile<'a> {
    /// For `doc`, tagged, whose images of keys `images` have samples in its profile and whose
    /// objects `foreign` hold non-native art or are some: `None` when nothing in it changes. The
    /// images with the profile, or converted to sRGB ([`Self::within`]), are added to `doc`'s.
    pub(super) fn new(doc: &mut Document, images: &HashSet<String>, foreign: &'a HashMap<NodeId, Foreign>, chunks: Chunks) -> Option<Self> {
        Self::within(doc, images, foreign, [MAX_TAGS, chunks.count(MAX_TAGS)])
    }

    /// [`Self::new`], with at most `limit` bytes of the profile in the images, and memory for them when
    /// they are more than `one_chunk`: else none takes it and their pixels are converted to sRGB.
    fn within(doc: &mut Document, images: &HashSet<String>, foreign: &'a HashMap<NodeId, Foreign>, [one_chunk, limit]: [usize; 2]) -> Option<Self> {
        if images.is_empty() && foreign.values().all(|art| art.colors().is_none()) {
            return None;
        }
        let profile = RgbProfile::of(doc);
        if profile.is_none() && !foreign.values().filter_map(|art| art.colors().as_ref()).any(|numbers| numbers.any_moved()) {
            return None;
        }
        let mut keys = HashMap::new();
        let chunk = profile.as_ref().filter(|_| !images.is_empty()).and_then(RgbProfile::png_chunk);
        let copies = chunk.as_ref().map_or(0, |chunk| chunk.len().saturating_mul(images.len()));
        let fits = copies <= limit
            && (copies <= one_chunk || {
                // The images are written again with the profile while those read are still held.
                let read = images.iter().filter_map(|key| doc.images.get(key)).map(|blob| blob.bytes.len() as u64).fold(0, u64::saturating_add);
                need_memory(read.saturating_add(copies as u64)).is_ok()
            });
        if let Some((profile, chunk)) = profile.as_ref().zip(chunk) {
            for key in images {
                let shown = |blob| if fits { rgb_profile::tagged(blob, &chunk) } else { profile.image_in_srgb(blob) };
                let Some(blob) = doc.images.get(key).and_then(shown) else { continue };
                let shown = blob.content_key();
                // Pixels sRGB has as the same numbers, such as white ones, stay the same image.
                if shown != *key {
                    doc.images.insert(shown.clone(), blob);
                    keys.insert(key.clone(), shown);
                }
            }
        }
        Some(Self { note: (!fits).then_some(TOO_MANY), profile, foreign, tiles: None, keys, kept: HashSet::new() })
    }

    /// `self` for art whose patterns come from non-native art too: `tiles` are the objects in their
    /// tiles.
    pub(super) fn with_tiles(self, tiles: &'a HashMap<NodeId, ForeignColors>) -> Self {
        Self { tiles: Some(tiles), ..self }
    }

    /// Put `node` and its subtree, the art of opacity masks included, into the profile.
    pub(super) fn node(&mut self, node: &mut Node) {
        if let Some(colors) = self.tiles.and_then(|tiles| tiles.get(&node.id)) {
            return self.foreign(node, colors);
        }
        let foreign = self.foreign.get(&node.id);
        match foreign {
            Some(Foreign::Whole(colors)) => return self.foreign(node, colors),
            Some(Foreign::Paint(colors)) => self.foreign_paint(node, colors),
            Some(Foreign::Members(_)) | None => {}
        }
        if let NodeKind::Image(image) = &mut node.kind
            && let Some(key) = self.keys.get(&image.key)
        {
            image.key.clone_from(key);
        }
        if let Some(mask) = node.extras_if_any().and_then(|e| e.mask.as_mut()) {
            self.node(Arc::make_mut(&mut mask.art));
        }
        for child in node.children_mut().into_iter().flatten() {
            let child = Arc::make_mut(child);
            match foreign {
                Some(Foreign::Members(colors)) => self.foreign(child, colors),
                _ => self.node(child),
            }
        }
    }

    /// Put the paint of `node` into the profile as that of non-native art of the colors `colors`, not the
    /// objects in it nor its opacity mask's art.
    fn foreign_paint(&mut self, node: &mut Node, colors: &ForeignColors) {
        let children = node.children_mut().map(std::mem::take);
        let mask = node.extras_if_any().and_then(|e| e.mask.take());
        self.foreign(node, colors);
        if let Some((held, children)) = node.children_mut().zip(children) {
            *held = children;
        }
        if mask.is_some() {
            node.extras_mut().mask = mask;
        }
    }

    /// Put the art of the brushes `lib`, read from the sections `art`, into the profile.
    pub(super) fn brushes(&mut self, lib: &mut [Brush], art: &HashMap<String, Node>) {
        // The only object of a Pattern brush's framed tile has the tile's id there. It gets its own
        // back meanwhile: non-native art is known by it.
        let tiles: HashMap<NodeId, NodeId> = art.values().filter_map(|tile| Some((tile.id, tile_object(tile)?))).collect();
        for brush in lib {
            let pattern = matches!(brush.kind, BrushKind::Pattern(_));
            for n in brush.art_mut() {
                let id = n.id;
                n.id = tiles.get(&id).filter(|_| pattern).copied().unwrap_or(id);
                self.node(n);
                n.id = id;
            }
        }
    }

    /// Put an object of a group of non-native art, its colors as `colors` says, into the profile.
    fn foreign(&mut self, node: &mut Node, colors: &ForeignColors) {
        match (&self.profile, colors) {
            (Some(profile), Some(own)) => profile.convert(node, own),
            (None, Some(own)) => own.move_back(node),
            (_, None) => {}
        }
        walk_with_masks(node, &mut |n| {
            if let NodeKind::Image(image) = &n.kind {
                self.kept.insert(image.key.clone());
            }
        });
    }

    /// Drop from `doc` the images that only objects now showing the ones put in their place used.
    /// An image as it was read can be what another one is in sRGB, and stays then.
    pub(super) fn finish(self, doc: &mut Document) {
        let shown: HashSet<_> = self.keys.values().collect();
        for key in self.keys.keys().filter(|key| !self.kept.contains(*key) && !shown.contains(key)) {
            doc.images.remove(key);
        }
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
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::cms::{self, DISPLAY_P3, GENERIC_CMYK};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::source::with_free;
    use vectorcraft_doc::{Appearance, ColorMode};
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

    /// A document in Display P3 with an RGB image without a profile, and the image's key.
    fn with_image() -> (Document, String) {
        let samples = craft_image_codecs::Image::from_u8(1, 1, craft_image_codecs::ChannelLayout::Rgb, vec![200, 60, 40]).unwrap();
        let png = craft_image_codecs::encode(&samples, craft_image_codecs::Format::Png, &Default::default()).unwrap();
        let mut doc = Document::new(100.0, 100.0);
        doc.color_profiles.rgb = Some(DISPLAY_P3.into());
        let blob = vectorcraft_doc::ImageBlob::new("image/png", png);
        let key = blob.content_key();
        doc.images.insert(key.clone(), blob);
        (doc, key)
    }

    /// The images take the profile while its copies in them are within the limit; past it, each is
    /// converted to sRGB, which shows its pixels the same, and a note says so.
    #[test]
    fn images_take_the_profile_within_a_limit() {
        let (mut doc, key) = with_image();
        // White is the same in both spaces: past the limit, the image is the one that was read.
        let white = craft_image_codecs::Image::from_u8(1, 1, craft_image_codecs::ChannelLayout::Rgb, vec![255; 3]).unwrap();
        let white = vectorcraft_doc::ImageBlob::new("image/png", crate::import::png(&white).unwrap());
        let white_key = white.content_key();
        doc.images.insert(white_key.clone(), white);
        let images = HashSet::from([key.clone(), white_key.clone()]);
        let copies = 2 * RgbProfile::of(&doc).unwrap().png_chunk().unwrap().len();
        // Display P3's (200, 60, 40) in sRGB, worked out from the primaries of both.
        let (tagged, plain) = ([200u8, 60, 40], [217, 42, 23]);
        for (limits, free, want, carries) in [
            ([copies; 2], 0, tagged, true),
            ([copies - 1; 2], 1 << 40, plain, false),
            ([copies - 1, copies], 1 << 40, tagged, true),
            ([copies - 1, copies], 0, plain, false),
        ] {
            let limit = format!("{limits:?}, {free} bytes free");
            let (mut doc, foreign) = (doc.clone(), HashMap::new());
            let into = with_free(Some(free), None, || IntoProfile::within(&mut doc, &images, &foreign, limits)).unwrap();
            assert_eq!(into.note.is_none(), carries, "{limit}");
            let keys = [&key, &white_key].map(|key| into.keys.get(key).unwrap_or(key).clone());
            into.finish(&mut doc);
            assert_eq!(doc.images.len(), 2, "{limit}: the images as they were read go");
            for (key, want) in keys.iter().zip([want, [255; 3]]) {
                let img = craft_image_codecs::decode(&doc.images[key].bytes).unwrap();
                assert!(img.data().iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2), "{limit}: {:?} for {want:?}", img.data());
                assert_eq!(img.icc.is_some(), carries, "{limit}");
            }
        }
    }

    /// An image is converted from a profile with bytes past the size its header gives too.
    #[test]
    fn an_image_is_converted_to_srgb_from_a_padded_profile() {
        let icc = icc(DISPLAY_P3);
        let [before, _, after] = program(ColorMode::Rgb, &icc);
        let padded = [&icc[..], &[0; 3]].concat();
        let (opened, _) = open(&format!("{before}{}{after}", lines(&padded, &padded.len().to_string())));
        let (mut doc, key) = with_image();
        doc.color_profiles.rgb = opened.color_profiles.rgb;
        let shown = RgbProfile::of(&doc).unwrap().image_in_srgb(&doc.images[&key]).unwrap();
        let img = craft_image_codecs::decode(&shown.bytes).unwrap();
        // Display P3's (200, 60, 40) in sRGB, worked out from the primaries of both.
        assert_eq!(img.data().len(), 3);
        assert!(img.data().iter().zip([217u8, 42, 23]).all(|(a, b)| a.abs_diff(b) <= 2), "{:?}", img.data());
    }

    /// Past the limit, an image read with the numbers that another one takes in sRGB stays for that
    /// other one, though its own objects show it converted.
    #[test]
    fn an_image_that_another_one_becomes_in_srgb_stays() {
        let (mut doc, key) = with_image();
        let other = RgbProfile::of(&doc).unwrap().image_in_srgb(&doc.images[&key]).unwrap();
        let other_key = other.content_key();
        doc.images.insert(other_key.clone(), other);
        let foreign = HashMap::new();
        let into = IntoProfile::within(&mut doc, &HashSet::from([key.clone(), other_key.clone()]), &foreign, [0; 2]).unwrap();
        let converted = into.keys[&other_key].clone();
        assert_eq!(into.keys[&key], other_key);
        into.finish(&mut doc);
        let left: HashSet<_> = doc.images.keys().cloned().collect();
        assert_eq!(left, HashSet::from([other_key, converted]));
    }

    /// An image that both the art read and non-native art show takes the profile in the art read
    /// only: the document keeps it both ways.
    #[test]
    fn an_image_that_non_native_art_shows_too_stays_as_it_is_there() {
        let (mut doc, key) = with_image();
        let image = |doc: &mut Document| {
            let im = vectorcraft_doc::ImageObject {
                key: key.clone(),
                width: 1,
                height: 1,
                xf: Default::default(),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im)))
        };
        let (mut own, shown) = (image(&mut doc), image(&mut doc));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(shown)]);
        let foreign = HashMap::from([(group.id, Foreign::Members(None))]);
        let mut into = IntoProfile::new(&mut doc, &HashSet::from([key.clone()]), &foreign, Chunks::default()).unwrap();
        into.node(&mut own);
        into.node(&mut group);
        into.finish(&mut doc);
        let key_of = |n: &Node| match &n.kind {
            NodeKind::Image(im) => im.key.clone(),
            other => panic!("{other:?}"),
        };
        let (own, shown) = (key_of(&own), key_of(&group.children().unwrap()[0]));
        assert_eq!(shown, key);
        let icc = |key: &str| craft_image_codecs::decode(&doc.images[key].bytes).unwrap().icc;
        assert_eq!(icc(&shown), None);
        assert!(icc(&own) == profile_bytes(doc.color_profiles.rgb.as_ref()));
    }

    /// The only object of a framed tile is non-native art in a Pattern brush, where it has the tile's
    /// id, and in another brush, where it is in the tile: the art goes into the profile, and its
    /// opacity mask, which is in it already, stays.
    #[test]
    fn a_framed_tiles_non_native_art_goes_into_the_profile_without_its_mask() {
        let (mut doc, _) = with_image();
        let red = Color::rgb(0.8, 0.2, 0.1);
        let square = |doc: &mut Document, side: f64, paint: Paint| {
            let look = Appearance::basic(paint, Paint::None, 0.0);
            Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look)
        };
        let frame = square(&mut doc, 9.0, Paint::None);
        let [art, mask] = [0, 1].map(|_| square(&mut doc, 4.0, Paint::solid(red)));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
        group.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        let tile = Node::group(doc.alloc_id(), vec![Arc::new(frame), Arc::new(group.clone())]);
        assert_eq!(tile_object(&tile), Some(group.id));
        let foreign = HashMap::from([(group.id, Foreign::Members(Some(Arc::new(RgbNumbers::default()))))]);
        group.id = tile.id;
        let brush = |kind| Brush { name: "Post".into(), kind };
        let mut lib = [
            brush(BrushKind::Pattern(vectorcraft_brush::PatternBrush { side: group, ..Default::default() })),
            brush(BrushKind::Scatter(vectorcraft_brush::Scatter { art: tile.clone(), ..Default::default() })),
        ];
        let mut into = IntoProfile::new(&mut doc, &HashSet::new(), &foreign, Chunks::default()).unwrap();
        into.brushes(&mut lib, &HashMap::from([("Post art".to_string(), tile.clone())]));
        let fill = |n: &Node| n.appearance.fill().and_then(|f| f.paint.color());
        for (b, group) in lib.iter().zip([lib[0].art()[0], &*lib[1].art()[0].children().unwrap()[1]]) {
            assert_eq!(b.art()[0].id, tile.id, "{b:?}");
            let art = fill(&group.children().unwrap()[0]);
            assert!(art.is_some_and(|c| c != red), "{art:?}");
            assert_eq!(fill(&group.extras().mask.as_ref().unwrap().art), Some(red));
        }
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
