//! The inline pictures of a Word 97-2003 document: the character U+0001 whose `sprmCPicLocation`
//! gives a position in the `Data` stream (\[MS-DOC\] §1.3.5 and §2.6.1).
//!
//! - A picture is a PICFAndOfficeArtData (§2.9.192): a PICF (§2.9.190), the name of a linked file for
//!   `MM_SHAPEFILE`, and an OfficeArtInlineSpContainer (\[MS-ODRAW\] §2.2.15), which holds the
//!   shape and the files it shows (its BLIPs). The shape's `pib` property tells which of them is the
//!   picture.
//! - Its size is the PICF's: `dxaGoal` by `dyaGoal` twips, scaled by `mx` and `my` thousandths. It
//!   is the size of the part a crop leaves. The shape's crop, rotation and flip are read. Its
//!   outline, the PICF's borders, effects and recoloring are not.
//! - A BLIP is PNG, JPEG, TIFF, a BMP file without its file header (DIB), EMF, WMF or PICT, the last
//!   three compressed with zlib or not. The bytes tell its format, not the record's type.
//!
//! These rules are VectorCraft's own: a turned picture has the size the PICF gives before its turn;
//! of a picture both linked and embedded, the embedded copy is placed; and a picture that is only
//! linked is left out, and its file is never read.
//!
//! The pictures share the limits of a `.docx` document's ([`super::super::docx::pictures`]), which
//! the `Data` stream counts towards as well. A picture is read once however many characters show it,
//! and so is a file that several pictures hold a copy of. The records of one picture are read to a
//! fixed depth, the shape's and those of a BLIP, and no more than [`MAX_RECORDS`] of either.

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::io::Read;

use craft_cfb::CompoundFile;
use flate2::read::ZlibDecoder;
use vectorcraft_doc::cancel;

use super::super::docx::pictures::{Drawings, LeftOut, Limits, MAX_PICTURE, kept_crop};
use super::super::pictures::{Picture, Pictures, Source};
use super::{bytes_at, u16_at, u32_at};

/// The size of a PICF.
const PICF: usize = 0x44;
/// `mfpf.mm` of a picture that is a shape, and of one that names a linked file before the shape.
const MM_SHAPE: u16 = 0x64;
const MM_SHAPEFILE: u16 = 0x66;
/// The most records read of a shape, and the most BLIPs after it.
const MAX_RECORDS: usize = 256;

/// The types of the records read (\[MS-ODRAW\] §2.2).
const SP_CONTAINER: u16 = 0xF004;
const FBSE: u16 = 0xF007;
const FSP: u16 = 0xF00A;
const FOPT: u16 = 0xF00B;
const TERTIARY_FOPT: u16 = 0xF122;
/// The types of an OfficeArtBlip, and of the kinds read.
const BLIPS: std::ops::RangeInclusive<u16> = 0xF018..=0xF117;
const EMF: u16 = 0xF01A;
const WMF: u16 = 0xF01B;
const PICT: u16 = 0xF01C;
const JPEG: u16 = 0xF01D;
const PNG: u16 = 0xF01E;
const DIB: u16 = 0xF01F;
const TIFF: u16 = 0xF029;
const JPEG_CMYK: u16 = 0xF02A;

/// The properties read of a shape (\[MS-ODRAW\] §2.3).
const ROTATION: u16 = 0x0004;
const CROP_TOP: u16 = 0x0100;
const CROP_BOTTOM: u16 = 0x0101;
const CROP_LEFT: u16 = 0x0102;
const CROP_RIGHT: u16 = 0x0103;
const PIB: u16 = 0x0104;
const PIB_FLAGS: u16 = 0x0106;
const GROUP_SHAPE_BOOLEANS: u16 = 0x03BF;
/// The properties that name a BLIP: `pib`, `pibPrint`, `fillBlip` and the `fillBlip`s of the line
/// and of its left, top, right and bottom sides. An inline shape's BLIPs are in the order of these
/// properties, whatever their values.
const BLIP_PROPERTIES: [u16; 8] = [PIB, 0x010F, 0x0186, 0x01C5, 0x0545, 0x0585, 0x05C5, 0x0605];

/// What a picture character shows: the number of its picture, or why it is left out. None: nothing
/// is missed (a hidden picture, or one that is all cropped away), or it is a drawn shape.
type Found = Option<Result<usize, LeftOut>>;

/// The inline pictures read from a document so far.
#[derive(Default)]
pub(super) struct Inline<'a> {
    file: Option<&'a CompoundFile<'a>>,
    /// The `Data` stream, or why it can't be read, once a picture has asked for it.
    data: Option<Result<Vec<u8>, LeftOut>>,
    /// What is at each position of the stream that a character has named.
    found: HashMap<usize, Found>,
    files: Files,
    drawings: Drawings<'a>,
    /// A shape without a picture was left out.
    pub(super) shapes: bool,
}

impl<'a> Inline<'a> {
    /// The pictures of the document `file`, within `limits`.
    pub(super) fn new(file: &'a CompoundFile<'a>, limits: Limits) -> Self {
        Self { file: Some(file), drawings: Drawings::within(limits), ..Self::default() }
    }

    /// The number of the picture at `location` in the `Data` stream (the operand of
    /// `sprmCPicLocation`). None: it is left out, which is counted.
    pub(super) fn read(&mut self, location: Option<i32>) -> Option<usize> {
        let found = match location.and_then(|at| usize::try_from(at).ok()) {
            Some(at) => self.find(at),
            None => Some(Err(LeftOut::Unreadable)),
        };
        self.drawings.counted(found)
    }

    /// What was left out, and the notes on the pictures' own files.
    pub(super) fn warnings(&self) -> impl Iterator<Item = String> {
        self.drawings.warnings()
    }

    /// The pictures read.
    pub(super) fn take(&mut self) -> Pictures {
        std::mem::take(&mut self.drawings.found)
    }

    fn find(&mut self, at: usize) -> Found {
        match self.found.get(&at) {
            Some(Some(Ok(_))) if self.drawings.is_full() => return Some(Err(LeftOut::Limit)),
            Some(found) => return *found,
            None if self.found.len() >= self.drawings.limits.pictures => return Some(Err(LeftOut::Limit)),
            None => {}
        }
        let found = self.picture(at);
        self.found.insert(at, found);
        found
    }

    /// What is at `at` of the `Data` stream, read for the first time.
    fn picture(&mut self, at: usize) -> Found {
        let data = match self.data.get_or_insert_with(|| data(self.file, &mut self.drawings)) {
            Ok(data) => data,
            Err(why) => return Some(Err(*why)),
        };
        let shape = match Shape::read(data, at) {
            Ok(shape) if shape.hidden => return None,
            Ok(shape) => shape,
            Err(why) => return Some(Err(why)),
        };
        if !shape.has_picture {
            self.shapes = true;
            return None;
        }
        let Some(blip) = shape.blip else {
            // One that is cropped away shows nothing in the document, so it has no warning.
            let why = if shape.linked { LeftOut::Linked } else { LeftOut::Unreadable };
            return kept_crop(shape.picture.crop).map(|_| Err(why));
        };
        // The name its notes give it.
        let name = format!("image{}", self.found.len() + 1);
        let files = &mut self.files;
        self.drawings.show(shape.picture, |drawings| {
            let body = after_identifiers(blip).ok_or(LeftOut::Unreadable)?;
            let key = files.key(blip.kind, body, drawings.limits.bytes);
            if let Some(art) = key.and_then(|key| files.art.get(&key)) {
                return *art;
            }
            let art = load(blip.kind, body, &name, drawings).map(|source| drawings.add_art(source));
            files.art.extend(key.map(|key| (key, art)));
            art
        })
    }
}

/// The `Data` stream of `file`, whose bytes count towards the limit on all pictures.
fn data(file: Option<&CompoundFile<'_>>, drawings: &mut Drawings<'_>) -> Result<Vec<u8>, LeftOut> {
    let file = file.ok_or(LeftOut::Unreadable)?;
    let data = file.read_path_capped("Data", drawings.limits.bytes).map_err(|error| match error {
        craft_cfb::Error::LimitExceeded(_) => LeftOut::Limit,
        _ => LeftOut::Unreadable,
    })?;
    drawings.spend(data.len() as u64)?;
    Ok(data)
}

/// A record of \[MS-ODRAW\] (§2.2.1).
#[derive(Clone, Copy)]
struct Record<'d> {
    instance: u16,
    kind: u16,
    body: &'d [u8],
}

/// The record at the start of `bytes`, which then starts after it. None: it isn't all there.
fn record<'d>(bytes: &mut &'d [u8]) -> Option<Record<'d>> {
    let all: &'d [u8] = bytes;
    let (instance, kind) = (u16_at(all, 0)? >> 4, u16_at(all, 2)?);
    let body = bytes_at(all, 8, u32_at(all, 4)? as usize)?;
    *bytes = all.get(8 + body.len()..)?;
    Some(Record { instance, kind, body })
}

/// The shape of a PICFAndOfficeArtData.
struct Shape<'d> {
    /// How it shows its art, whose number isn't known yet.
    picture: Picture,
    hidden: bool,
    /// It names a file outside the document.
    linked: bool,
    /// It has a `pib`: it is a picture rather than a drawn shape.
    has_picture: bool,
    /// The picture's file. None: it isn't in the document.
    blip: Option<Record<'d>>,
}

impl<'d> Shape<'d> {
    /// The PICFAndOfficeArtData at `at` of the `Data` stream `data`.
    fn read(data: &'d [u8], at: usize) -> Result<Self, LeftOut> {
        let broken = LeftOut::Unreadable;
        // lcb, a signed size: a negative one is past the end of any stream.
        let size = u32_at(data, at).ok_or(broken)? as usize;
        let picf = bytes_at(data, at, size).filter(|p| p.len() >= PICF && u16_at(p, 4) == Some(PICF as u16)).ok_or(broken)?;
        let (name, linked) = match u16_at(picf, 6) {
            Some(MM_SHAPE) => (0, false),
            // cchPicName, then the name.
            Some(MM_SHAPEFILE) => (1 + usize::from(*picf.get(PICF).ok_or(broken)?), true),
            _ => return Err(LeftOut::Format),
        };
        let mut rest = picf.get(PICF + name..).ok_or(broken)?;
        let container = record(&mut rest).filter(|r| r.kind == SP_CONTAINER).ok_or(broken)?;
        let mut shape = Self {
            picture: Picture { art: 0, size: size_of_picture(picf), crop: [0.0; 4], turn: 0.0, flip: (false, false) },
            hidden: false,
            linked,
            has_picture: false,
            blip: None,
        };
        // The first of each kind of property table: the shape has one of each.
        let mut tables = [None; 2];
        let mut inside = container.body;
        let mut left = MAX_RECORDS;
        while !inside.is_empty() {
            left = left.checked_sub(1).ok_or(broken)?;
            let r = record(&mut inside).ok_or(broken)?;
            match r.kind {
                FSP => {
                    let flags = u32_at(r.body, 4).ok_or(broken)?;
                    shape.picture.flip = (flags & 0x40 != 0, flags & 0x80 != 0);
                }
                FOPT => tables[0] = tables[0].or(Some(r)),
                TERTIARY_FOPT => tables[1] = tables[1].or(Some(r)),
                _ => {}
            }
        }
        // How many BLIPs come before the picture's.
        let (mut pib, mut blips) = (None, 0);
        for table in tables.into_iter().flatten() {
            let entries = bytes_at(table.body, 0, 6 * usize::from(table.instance)).ok_or(broken)?;
            for &[a, b, op @ ..] in entries.as_chunks::<6>().0 {
                // The property's number is in the low 14 bits.
                let id = u16::from_le_bytes([a, b]) & 0x3FFF;
                shape.set(id, i32::from_le_bytes(op));
                if id == PIB {
                    pib = Some(blips);
                }
                blips += usize::from(BLIP_PROPERTIES.contains(&id));
            }
        }
        shape.has_picture = pib.is_some();
        let file = pib.and_then(|n| {
            let files = std::iter::from_fn(|| record(&mut rest).filter(|r| r.kind == FBSE || BLIPS.contains(&r.kind)));
            files.take(MAX_RECORDS).nth(n)
        });
        shape.blip = file.and_then(embedded);
        Ok(shape)
    }

    /// Takes the property `id` whose value is `op`.
    fn set(&mut self, id: u16, op: i32) {
        // A fixed-point number with 16 fraction bits.
        let fixed = f64::from(op) / 65_536.0;
        let [l, t, r, b] = &mut self.picture.crop;
        match id {
            ROTATION => self.picture.turn = fixed,
            CROP_LEFT => *l = fixed,
            CROP_TOP => *t = fixed,
            CROP_RIGHT => *r = fixed,
            CROP_BOTTOM => *b = fixed,
            // msoblipflagLinkToFile.
            PIB_FLAGS => self.linked |= op & 0x8 != 0,
            // fHidden, when fUsefHidden says that it is given.
            GROUP_SHAPE_BOOLEANS if op & 0x2_0000 != 0 => self.hidden = op & 0x2 != 0,
            _ => {}
        }
    }
}

/// The width and height in points that the PICF `picf` gives. None: it gives none, and the
/// picture has the size of its file.
fn size_of_picture(picf: &[u8]) -> Option<(f64, f64)> {
    let side = |goal: usize, scale: usize| {
        let twips = f64::from(u16_at(picf, goal)? as i16) * f64::from(u16_at(picf, scale)?) / 1000.0;
        (twips > 0.0).then_some(twips / 20.0)
    };
    side(28, 32).zip(side(30, 34))
}

/// The BLIP `file`, or the one in the FBSE `file`. None: the FBSE holds none, as that of a picture
/// that is only linked can.
fn embedded(file: Record<'_>) -> Option<Record<'_>> {
    if file.kind != FBSE {
        return Some(file);
    }
    // 36 bytes, the 34th of them the size of the name after them, then the BLIP.
    let name = usize::from(*file.body.get(33)?);
    record(&mut file.body.get(36 + name..)?).filter(|r| BLIPS.contains(&r.kind))
}

/// The bytes of `blip` after its unique identifiers of 16 bytes: one, or two when the instance is
/// odd. Copies of one file can have different ones.
fn after_identifiers(blip: Record<'_>) -> Option<&[u8]> {
    blip.body.get(16 + 16 * usize::from(blip.instance & 1)..)
}

/// The files read, so that the copies of one that several pictures hold are read once.
#[derive(Default)]
struct Files {
    /// The number of the art of each, or why it has none, by the BLIP's type and the size and hash
    /// of its bytes after its identifiers.
    art: HashMap<(u16, usize, u64), Result<usize, LeftOut>>,
    hasher: RandomState,
    /// The bytes hashed. Pictures can overlap, so they can be more than the stream has.
    hashed: u64,
}

impl Files {
    /// What the BLIP of type `kind` with `body` after its identifiers is found by. None: more than
    /// `limit` bytes would be hashed.
    fn key(&mut self, kind: u16, body: &[u8], limit: u64) -> Option<(u16, usize, u64)> {
        self.hashed = self.hashed.saturating_add(body.len() as u64);
        (self.hashed <= limit).then(|| (kind, body.len(), self.hasher.hash_one(body)))
    }
}

/// The picture in the BLIP of type `kind` with `body` after its identifiers, called `name`.
fn load(kind: u16, body: &[u8], name: &str, drawings: &mut Drawings<'_>) -> Result<Source, LeftOut> {
    let broken = LeftOut::Unreadable;
    // The document isn't placed once Cancel is pressed.
    cancel::check().map_err(|_| broken)?;
    let bytes = match kind {
        EMF | WMF | PICT => return metafile(body, name, drawings),
        JPEG | JPEG_CMYK | PNG | TIFF | DIB => {
            // After a tag of one byte.
            let bytes = stored(body.get(1..).ok_or(broken)?, drawings)?;
            if kind == DIB {
                let layout = craft_image_codecs::bmp_probe::dib_layout(bytes.to_vec());
                Cow::Owned(craft_image_codecs::bmp_probe::dib_to_bmp(&layout).map_err(|_| broken)?)
            } else {
                Cow::Borrowed(bytes)
            }
        }
        _ => return Err(LeftOut::Format),
    };
    drawings.read_file(name, &bytes)
}

/// The file `bytes`, taken of the limits.
fn stored<'d>(bytes: &'d [u8], drawings: &mut Drawings<'_>) -> Result<&'d [u8], LeftOut> {
    if bytes.len() > MAX_PICTURE {
        return Err(LeftOut::Limit);
    }
    drawings.spend(bytes.len() as u64)?;
    Ok(bytes)
}

/// The metafile after the OfficeArtMetafileHeader (\[MS-ODRAW\] §2.2.31) at the start of `body`,
/// called `name`.
fn metafile(body: &[u8], name: &str, drawings: &mut Drawings<'_>) -> Result<Source, LeftOut> {
    let broken = LeftOut::Unreadable;
    // cbSize and cbSave: its size, and that of its bytes as they are stored.
    let (size, saved) = (u32_at(body, 0).ok_or(broken)? as usize, u32_at(body, 28).ok_or(broken)? as usize);
    let bytes = bytes_at(body, 34, saved).ok_or(broken)?;
    match body.get(32) {
        Some(0xFE) => {
            let bytes = stored(bytes, drawings)?;
            return drawings.read_file(name, bytes);
        }
        Some(0) => {}
        _ => return Err(broken),
    }
    // Compressed bytes that unpack to little take as long to read as ones that unpack to more.
    let cost = size.max(bytes.len());
    if cost > MAX_PICTURE {
        return Err(LeftOut::Limit);
    }
    drawings.spend(cost as u64)?;
    // A metafile that unpacks to more than the size it gives is damaged, and isn't unpacked further.
    let mut unpacked = vec![];
    let read = ZlibDecoder::new(bytes).take(size as u64 + 1).read_to_end(&mut unpacked);
    let read = if read.is_err() || unpacked.len() > size { Err(broken) } else { drawings.read_file(name, &unpacked) };
    if read.is_err() {
        drawings.give_back(cost as u64);
    }
    read
}

#[cfg(test)]
mod tests {
    use vectorcraft_metafile::Kind;

    use super::*;
    use crate::tests_links::png;
    use crate::tests_textimport::compound_file;
    use crate::tests_textimport::doc_pictures::{
        EMF as EMF_BLIP, PIB as PIB_PROPERTY, Stored, WMF as WMF_BLIP, blip, metafile, metafile_blip, png_blip, record, zlib,
    };

    const DAMAGED: &str = "1 picture in the Word document was left out: missing from the document or damaged";

    /// The pictures at `at` of a document whose `Data` stream is `data`, within `limits`: the
    /// number of each picture placed, how many files they show, the bytes taken and the warnings.
    fn placed(data: &[u8], limits: Limits, at: &[usize]) -> (Vec<Option<usize>>, usize, u64, Vec<String>) {
        let bytes = compound_file(&[("Data", data)]);
        let file = CompoundFile::open(&bytes).unwrap();
        let mut inline = Inline::new(&file, limits);
        let shown = at.iter().map(|&at| inline.read(Some(at as i32))).collect();
        let warnings = inline.warnings().collect();
        (shown, inline.drawings.found.art.len(), inline.drawings.spent, warnings)
    }

    /// The bytes of `pictures` one after the other, and where each starts.
    fn stream(pictures: &[Stored]) -> (Vec<u8>, Vec<usize>) {
        let (mut data, mut at) = (vec![], vec![]);
        for picture in pictures {
            at.push(data.len());
            data.extend(picture.bytes());
        }
        (data, at)
    }

    /// A picture of `png(side, side, …)`, and the size of that file.
    fn square(side: u32) -> (Stored, u64) {
        let file = png(side, side, [9, 9, 9]);
        (Stored::of(png_blip(&file)), file.len() as u64)
    }

    #[test]
    fn pictures_past_the_most_placed_or_read_are_left_out() {
        let (a, b, c) = (square(4).0, square(5).0, square(6).0);
        let limits = Limits { pictures: 2, ..Limits::default() };
        let (data, at) = stream(&[a, b, c]);
        let (shown, files, _, warnings) = placed(&data, limits, &[at[0], at[0], at[0], at[1]]);
        assert_eq!((shown, files), (vec![Some(0), Some(0), None, None], 1), "each time a picture is shown counts");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("2 pictures in the Word document were left out: past the limits for a Word document (at most 2 pictures"));
        // Positions that hold no picture count towards the ones read.
        let past = data.len();
        let (shown, files, _, warnings) = placed(&data, limits, &[past, past + 1, at[0]]);
        assert_eq!((shown, files), (vec![None, None, None], 0));
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].starts_with("2 pictures") && warnings[1].starts_with("1 picture in the Word document was left out: past the limits"));
    }

    /// The stream, each file and the pixels of each image count towards one limit.
    #[test]
    fn pictures_past_the_most_bytes_are_left_out() {
        let ((small, small_file), (large, large_file)) = (square(4), square(40));
        let (data, at) = stream(&[small, large]);
        let one = data.len() as u64 + small_file + 4 * 4 * 4;
        let both = one + large_file + 40 * 40 * 4;
        for (bytes, expected, spent) in [
            (both, [Some(0), Some(1)], both),
            // The file of the second one is taken before its pixels are too many.
            (both - 1, [Some(0), None], one + large_file),
            (data.len() as u64, [None, None], data.len() as u64),
            // A stream past the limit isn't read.
            (data.len() as u64 - 1, [None, None], 0),
        ] {
            let (shown, _, taken, warnings) = placed(&data, Limits { bytes, ..Limits::default() }, &at);
            assert_eq!((&shown[..], taken), (&expected[..], spent), "{bytes}");
            assert_eq!(warnings.iter().filter(|w| w.contains("past the limits")).count(), usize::from(expected.contains(&None)), "{bytes}");
        }
    }

    /// Each picture has a copy of its file. The copies are read, and taken of the limits, once.
    #[test]
    fn copies_of_a_file_are_read_once() {
        let (picture, file) = square(40);
        let smaller = Stored { goal: [200, 200], ..picture.clone() };
        let (data, at) = stream(&[picture.clone(), smaller, picture]);
        let taken = data.len() as u64 + file + 40 * 40 * 4;
        let (shown, files, spent, warnings) = placed(&data, Limits { bytes: taken, ..Limits::default() }, &at);
        assert_eq!((shown, files, spent, warnings), (vec![Some(0), Some(1), Some(0)], 1, taken, vec![]));
        // So are copies whose BLIPs have one and two identifiers.
        let red = png(40, 40, [200, 0, 0]);
        let (data, at) = stream(&[0x6E0, 0x6E1].map(|instance| Stored::of(blip(instance, PNG, &red))));
        let (shown, files, spent, warnings) = placed(&data, Limits::default(), &at);
        let taken = (data.len() + red.len()) as u64 + 40 * 40 * 4;
        assert_eq!((shown, files, spent, warnings), (vec![Some(0), Some(0)], 1, taken, vec![]));
        // So are the copies of one that can't be placed.
        let file = b"no metafile";
        let other = Stored::of(metafile_blip(EMF_BLIP, file.len(), 0xFE, file));
        let (data, at) = stream(&[other.clone(), other]);
        let (shown, files, spent, warnings) = placed(&data, Limits::default(), &at);
        assert_eq!((shown, files, spent, warnings.len()), (vec![None, None], 0, (data.len() + file.len()) as u64, 1));
        assert!(warnings[0].starts_with("2 pictures in the Word document were left out: in a format"), "{warnings:?}");
    }

    /// A compressed metafile is unpacked no further than the size it gives, which is taken of the
    /// limits first.
    #[test]
    fn a_metafile_is_not_unpacked_past_the_size_it_gives() {
        let emf = metafile(Kind::Emf);
        let packed = zlib(&emf);
        // The metafile that gives its size as `size`, with `left` bytes of the limit for it.
        let read = |size: usize, left: usize| {
            let data = Stored::of(metafile_blip(EMF_BLIP, size, 0, &packed)).bytes();
            let (shown, _, spent, warnings) = placed(&data, Limits { bytes: (data.len() + left) as u64, ..Limits::default() }, &[0]);
            (shown[0], spent - data.len() as u64, warnings)
        };
        assert_eq!(read(emf.len(), 2 * MAX_PICTURE).0, Some(0));
        // One byte short: it is damaged, and what it took is given back.
        assert_eq!(read(emf.len() - 1, 2 * MAX_PICTURE), (None, 0, vec![DAMAGED.to_string()]));
        // More than one file may be, and more than is left for all of them.
        for (size, left) in [(MAX_PICTURE + 1, 2 * MAX_PICTURE), (emf.len(), emf.len() - 1)] {
            let (shown, spent, warnings) = read(size, left);
            assert_eq!((shown, spent, warnings.len()), (None, 0, 1), "{size}");
            assert!(warnings[0].contains("past the limits for a Word document"), "{warnings:?}");
        }
        // One that unpacks to something else gives back what it took: its size, or that of its
        // compressed bytes when they are more.
        for file in [&[7; 5000][..], b""] {
            let packed = zlib(file);
            let cost = file.len().max(packed.len());
            let data = Stored::of(metafile_blip(EMF_BLIP, file.len(), 0, &packed)).bytes();
            for (left, why) in [(cost, "in a format that isn't placed"), (cost - 1, "past the limits for a Word document")] {
                let (shown, _, spent, warnings) = placed(&data, Limits { bytes: (data.len() + left) as u64, ..Limits::default() }, &[0]);
                assert_eq!((shown, spent, warnings.len()), (vec![None], data.len() as u64, 1), "{} and {left}", file.len());
                assert!(warnings[0].contains(why), "{warnings:?}");
            }
        }
        // Bytes that aren't compressed as the header says, and a compression that there isn't.
        for (compression, bytes) in [(0, &emf), (1, &packed)] {
            let data = Stored::of(metafile_blip(WMF_BLIP, emf.len(), compression, bytes)).bytes();
            let (shown, _, spent, warnings) = placed(&data, Limits::default(), &[0]);
            assert_eq!((shown, spent, warnings), (vec![None], data.len() as u64, vec![DAMAGED.to_string()]), "{compression}");
        }
    }

    /// Gzip data in a BLIP is read as that of a `.docx` document is: only a metafile in it is placed,
    /// and what it unpacks to counts.
    #[test]
    fn gzip_data_in_a_blip_is_read_only_as_a_metafile() {
        let gzip = |bytes: &[u8]| {
            let mut out = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
            std::io::Write::write_all(&mut out, bytes).unwrap();
            out.finish().unwrap()
        };
        // What is placed of `file`, stored as it is, and the bytes taken after the stream's.
        let read = |file: &[u8], limit: u64| {
            let data = Stored::of(metafile_blip(EMF_BLIP, file.len(), 0xFE, file)).bytes();
            let len = data.len() as u64;
            let (shown, _, spent, warnings) = placed(&data, Limits { bytes: limit.saturating_add(len), ..Limits::default() }, &[0]);
            (shown[0], spent - len, warnings)
        };
        let (emf, plenty) = (metafile(Kind::Emf), MAX_PICTURE as u64);
        let packed = gzip(&emf);
        let (shown, plain, _) = read(&emf, plenty);
        assert_eq!(shown, Some(0));
        assert_eq!(read(&packed, plenty), (Some(0), plain + packed.len() as u64, vec![]));
        let (shown, spent, warnings) = read(&packed, (packed.len() + emf.len() - 1) as u64);
        assert_eq!((shown, spent, warnings.len()), (None, packed.len() as u64, 1));
        assert!(warnings[0].contains("past the limits for a Word document"), "{warnings:?}");
        let image = gzip(&png(4, 4, [9, 9, 9]));
        let (shown, spent, warnings) = read(&image, plenty);
        assert_eq!((shown, spent, warnings.len()), (None, image.len() as u64, 1));
        assert!(warnings[0].contains("in a format that isn't placed"), "{warnings:?}");
    }

    /// No more than [`MAX_RECORDS`] records of a shape are read, and none of those inside them.
    #[test]
    fn a_shape_of_too_many_records_is_left_out() {
        let of = |records: usize| Stored { records: vec![record(0, 0xF011, &[0; 4]); records], ..square(4).0 }.bytes();
        // The shape and its properties are the other two.
        assert_eq!(placed(&of(MAX_RECORDS - 2), Limits::default(), &[0]).0, [Some(0)]);
        let (shown, _, _, warnings) = placed(&of(MAX_RECORDS - 1), Limits::default(), &[0]);
        assert_eq!((shown, warnings), (vec![None], vec![DAMAGED.to_string()]));
        // Containers inside one another are one record of the shape.
        let nested = (0..5000).fold(vec![], |inside, _| record(0xF, 0xF004, &inside));
        let picture = Stored { records: vec![nested], ..square(4).0 };
        assert_eq!(placed(&picture.bytes(), Limits::default(), &[0]).0, [Some(0)]);
    }

    /// The BLIPs are in the order of the properties that name them, those of the tertiary table
    /// last, and `pib` names the picture's.
    #[test]
    fn a_picture_is_the_blip_its_pib_names() {
        let width = |picture: &Stored| {
            let data = picture.bytes();
            let bytes = compound_file(&[("Data", &data)]);
            let file = CompoundFile::open(&bytes).unwrap();
            let mut inline = Inline::new(&file, Limits::default());
            inline.read(Some(0))?;
            Some(inline.take().art[0].loaded.natural.width().round() as u32)
        };
        let pixels = width(&square(4).0).unwrap();
        let files: Vec<_> = [4, 8, 12].into_iter().map(|side| png_blip(&png(side, side, [9, 9, 9]))).collect();
        let fill = (0x4186, 1);
        for (props, tertiary, side) in [
            (vec![PIB_PROPERTY, fill], vec![], 4),
            (vec![fill, PIB_PROPERTY], vec![], 8),
            // One of the outline too, and one with another number.
            (vec![(0x410F, 1), (0x0181, 7), (0x41C5, 1), PIB_PROPERTY], vec![], 12),
            (vec![fill], vec![PIB_PROPERTY], 8),
        ] {
            let picture = Stored { props: props.clone(), tertiary, files: files.clone(), ..square(4).0 };
            assert_eq!(width(&picture), Some(pixels * side / 4), "{props:x?}");
        }
    }

    /// Every way a picture can be cut short is one picture left out.
    #[test]
    fn a_picture_that_is_cut_short_is_left_out() {
        let whole = square(4).0.bytes();
        for len in 0..whole.len() {
            // As it is, and with the size its PICF gives made to fit.
            let mut fitted = whole[..len].to_vec();
            if let Some(size) = fitted.get_mut(..4) {
                size.copy_from_slice(&(len as u32).to_le_bytes());
            }
            for data in [&whole[..len], &fitted[..]] {
                // A stream of no bytes is one that a picture is past the end of.
                assert_eq!(placed(data, Limits::default(), &[0]).0, [None], "{len} of {}", whole.len());
            }
        }
        assert_eq!(placed(&whole, Limits::default(), &[0]).0, [Some(0)]);
        // Sizes past the end of what they are in, the largest there are among them.
        let picf_header = 4;
        let shape = PICF + 4;
        let (tables, properties) = (PICF + 8 + 16, PICF + 8 + 16 + 4);
        for (at, value) in [
            (0, vec![0xFF; 4]),
            (0, vec![0; 4]),
            (picf_header, vec![0xFF; 2]),
            (shape, vec![0xFF; 4]),
            (tables, vec![0xF3, 0xFF]),
            (properties, vec![0xFF; 4]),
        ] {
            let mut data = whole.clone();
            data[at..at + value.len()].copy_from_slice(&value);
            let (shown, _, _, warnings) = placed(&data, Limits::default(), &[0]);
            assert_eq!((shown, warnings), (vec![None], vec![DAMAGED.to_string()]), "{at}: {value:x?}");
        }
    }
}
