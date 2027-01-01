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
//! - A shape without a `pib` can be filled with a picture: its `fillType` (\[MS-ODRAW\] §2.3.7.1,
//!   <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-odraw/80b34530-4d17-4acc-baeb-e61e2932b5c4>)
//!   says so, and its `fillBlip` (§2.3.7.7) names the picture as `pib` does.
//!
//! These rules are VectorCraft's own: a turned picture has the size the PICF gives before its turn;
//! of a picture both linked and embedded, the embedded copy is placed; and a picture that is only
//! linked is left out, and its file is never read. A picture that is stretched to fill a shape is placed
//! as the picture of that size, turn and flip, at the fill's opacity, whatever the shape's outline. One
//! that is repeated as tiles, that is behind the shape's own picture, that has a size or place of its
//! own, or that doesn't turn with its shape is left out with a warning, as in a `.docx` document. The
//! image of a pattern only tells where the fill's two colors go, so it is left out with the shape.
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

use super::super::docx::pictures::{Drawings, LeftOut, Limits, Space, unless_cropped};
use super::super::pictures::{Picture, Pictures, Readers, Source};
use super::{bytes_at, u16_at, u32_at};

/// The size of a PICF.
const PICF: usize = 0x44;
/// `mfpf.mm` of a picture that is a shape, and of one that names a linked file before the shape.
const MM_SHAPE: u16 = 0x64;
const MM_SHAPEFILE: u16 = 0x66;
/// The most records read of a shape, and the most BLIPs after it.
const MAX_RECORDS: usize = 256;

/// The types of the records read (\[MS-ODRAW\] §2.2).
pub(super) const SP_CONTAINER: u16 = 0xF004;
pub(super) const FBSE: u16 = 0xF007;
const FSPGR: u16 = 0xF009;
const FSP: u16 = 0xF00A;
const FOPT: u16 = 0xF00B;
/// The text of a shape that is a text box (\[MS-DOC\] §2.9.170).
const CLIENT_TEXTBOX: u16 = 0xF00D;
const CHILD_ANCHOR: u16 = 0xF00F;
const SECONDARY_FOPT: u16 = 0xF121;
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
const GEOMETRY_BOOLEANS: u16 = 0x017F;
const FILL_TYPE: u16 = 0x0180;
const FILL_OPACITY: u16 = 0x0182;
const FILL_BLIP: u16 = 0x0186;
const FILL_BLIP_FLAGS: u16 = 0x0188;
const FILL_DZTYPE: u16 = 0x0195;
/// `fillOriginX`, `fillOriginY`, `fillShapeOriginX` and `fillShapeOriginY`.
const FILL_ORIGINS: std::ops::RangeInclusive<u16> = 0x0198..=0x019B;
const FILL_STYLE_BOOLEANS: u16 = 0x01BF;
const GROUP_SHAPE_BOOLEANS: u16 = 0x03BF;
/// The properties that name a BLIP: `pib`, `pibPrint`, `fillBlip` and the `fillBlip`s of the line
/// and of its left, top, right and bottom sides. An inline shape's BLIPs are in the order of these
/// properties in its primary and tertiary tables, whatever their values.
const BLIP_PROPERTIES: [u16; 8] = [PIB, 0x010F, FILL_BLIP, 0x01C5, 0x0545, 0x0585, 0x05C5, 0x0605];
/// The values of `fillType` whose image is a picture (\[MS-ODRAW\] §2.4.11): one repeated as tiles, and
/// one stretched.
const TEXTURE: i32 = 2;
const PICTURE: i32 = 3;
/// The type of a shape that is the frame of a picture (`msosptPictureFrame`), which is filled only when
/// it says so.
const PICTURE_FRAME: u16 = 75;

/// The width and height of a shape. None: it has none, and its picture has the size of its file.
pub(super) type Size = Option<(f64, f64)>;

/// What a picture character shows: the number of its picture, or why it is left out. None: nothing
/// is missed (a hidden picture, or one that is cropped away), or it is a drawn shape.
type Found = Option<Result<usize, LeftOut>>;

/// What a picture character shows, and why the picture that fills its shape behind that is left out, if
/// it has one.
type Seen = (Found, Option<LeftOut>);

/// The pictures read from a document so far: the inline ones, and the floating ones that
/// [`super::floating`] finds.
#[derive(Default)]
pub(super) struct Inline<'a> {
    file: Option<&'a CompoundFile<'a>>,
    /// The `Data` stream, or why it can't be read, once a picture has asked for it.
    data: Option<Result<Vec<u8>, LeftOut>>,
    /// What is at each position of the stream that a character has named.
    found: HashMap<usize, Seen>,
    files: Files,
    drawings: Drawings<'a>,
    /// A shape that is no picture was left out.
    pub(super) shapes: bool,
}

impl<'a> Inline<'a> {
    /// The pictures of the document `file`, within `limits`.
    pub(super) fn new(file: &'a CompoundFile<'a>, limits: Limits, readers: Readers) -> Self {
        Self { file: Some(file), drawings: Drawings::within(limits, readers), ..Self::default() }
    }

    /// The pictures of a document whose files are given to [`Self::floating`], within the usual limits.
    #[cfg(test)]
    pub(super) fn reading() -> Self {
        Self { drawings: Drawings::within(Limits::default(), crate::tests::READERS), ..Self::default() }
    }

    /// The number of the picture at `location` in the `Data` stream (the operand of
    /// `sprmCPicLocation`). None: it is left out, which is counted.
    pub(super) fn read(&mut self, location: Option<i32>) -> Option<usize> {
        let seen = match location.and_then(|at| usize::try_from(at).ok()) {
            Some(at) => self.find(at),
            None => (Some(Err(LeftOut::Unreadable)), None),
        };
        self.counted(seen)
    }

    /// The number of the picture of `seen`. What is left out is counted.
    fn counted(&mut self, (found, behind): Seen) -> Option<usize> {
        self.drawings.counted(behind.map(Err));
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

    /// The number of the picture `shows` of a floating shape, whose file is `file`. None: it is left out,
    /// which is counted.
    pub(super) fn floating(&mut self, shows: Shows<'_>, file: Option<Record<'_>>) -> Option<usize> {
        let entry = match shows.blip {
            Blip::Store(number) => Entry::Store(number),
            Blip::Held(bytes) => Entry::Shape(bytes.as_ptr() as usize),
        };
        let found = self.show(shows, file, Some(entry));
        self.counted((found, shows.behind))
    }

    /// The positions of the `Data` stream and the files of floating pictures read so far.
    fn reads(&self) -> usize {
        self.found.len() + self.files.entries.len()
    }

    fn find(&mut self, at: usize) -> Seen {
        match self.found.get(&at) {
            Some((Some(Ok(_)), behind)) if self.drawings.is_full() => return (Some(Err(LeftOut::Limit)), *behind),
            Some(seen) => return *seen,
            None if self.reads() >= self.drawings.limits.pictures => return (Some(Err(LeftOut::Limit)), None),
            None => {}
        }
        let seen = self.picture(at);
        self.found.insert(at, seen);
        seen
    }

    /// What is at `at` of the `Data` stream, read for the first time.
    fn picture(&mut self, at: usize) -> Seen {
        let data = self.data.take().unwrap_or_else(|| data(self.file, &mut self.drawings));
        let seen = match data.as_deref().map_err(|why| *why).and_then(|data| Shape::read(data, at)) {
            Ok((shape, _, _)) if shape.hidden => (None, None),
            Ok((_, Some(shows), _)) if shows.before.is_none() && !shows.linked => (Some(Err(LeftOut::Unreadable)), shows.behind),
            Ok((_, Some(shows), file)) => (self.show(shows, file, None), shows.behind),
            Ok((_, None, _)) => {
                self.shapes = true;
                (None, None)
            }
            Err(why) => (Some(Err(why)), None),
        };
        self.data = Some(data);
        seen
    }

    /// The picture `shows` of a shape, whose file is `file`; `entry`: where a floating picture has it.
    fn show(&mut self, shows: Shows<'_>, file: Option<Record<'_>>, entry: Option<Entry>) -> Found {
        let (picture, file) = match (shows.picture, file) {
            (Ok(picture), Some(file)) => (picture, file),
            // What isn't placed isn't read.
            (Err(why), file) => return Some(Err(if shows.linked && file.is_none() { LeftOut::Linked } else { why })),
            (picture, None) => return unless_cropped(picture, if shows.linked { LeftOut::Linked } else { LeftOut::Unreadable }),
        };
        let reads = self.reads();
        // The name its notes give it.
        let name = format!("image{}", reads + 1);
        let files = &mut self.files;
        self.drawings.show(picture, |drawings| {
            let Some(entry) = entry else { return files.read(file, &name, drawings) };
            if let Some(art) = files.entries.get(&entry) {
                return *art;
            }
            if reads >= drawings.limits.pictures {
                return Err(LeftOut::Limit);
            }
            let art = files.read(file, &name, drawings);
            files.entries.insert(entry, art);
            art
        })
    }
}

/// The `Data` stream of `file`, whose bytes count towards the limit on all pictures.
fn data(file: Option<&CompoundFile<'_>>, drawings: &mut Drawings<'_>) -> Result<Vec<u8>, LeftOut> {
    let file = file.ok_or(LeftOut::Unreadable)?;
    let size = file.find("Data").ok().and_then(|id| file.entry(id)).ok_or(LeftOut::Unreadable)?.size;
    // Taken before the stream is read, which can need more memory than is free.
    drawings.spend(size)?;
    file.read_path_capped("Data", size).map_err(|error| {
        drawings.give_back(size);
        match error {
            craft_cfb::Error::LimitExceeded(_) => LeftOut::Limit,
            _ => LeftOut::Unreadable,
        }
    })
}

/// A record of \[MS-ODRAW\] (§2.2.1).
#[derive(Clone, Copy)]
pub(super) struct Record<'d> {
    instance: u16,
    pub(super) kind: u16,
    pub(super) body: &'d [u8],
}

/// The record at the start of `bytes`, which then starts after it. None: it isn't all there.
fn record<'d>(bytes: &mut &'d [u8]) -> Option<Record<'d>> {
    let all: &'d [u8] = bytes;
    let (instance, kind) = (u16_at(all, 0)? >> 4, u16_at(all, 2)?);
    let body = bytes_at(all, 8, u32_at(all, 4)? as usize)?;
    *bytes = all.get(8 + body.len()..)?;
    Some(Record { instance, kind, body })
}

/// The record at the start of `bytes`, which then starts after it, taken of the `left` ones to read.
/// None: there is none, it isn't all there, or none are left to read.
pub(super) fn next_record<'d>(bytes: &mut &'d [u8], left: &mut usize) -> Option<Record<'d>> {
    if bytes.is_empty() {
        return None;
    }
    *left = left.checked_sub(1)?;
    record(bytes)
}

/// What the `pib` or the `fillBlip` of a shape gives.
#[derive(Clone, Copy)]
pub(super) enum Blip<'d> {
    /// The number of a file in the drawing's BLIP store, from 1 on. That of an inline shape is not
    /// used: its files are in the order of its properties.
    Store(u32),
    /// The record of the file, which the property holds.
    Held(&'d [u8]),
}

/// The image of a shape, its picture or its fill.
#[derive(Clone, Copy, Default)]
struct Image<'d> {
    /// It names a file outside the document.
    linked: bool,
    /// Its `pib` or `fillBlip`. None: it has none.
    blip: Option<Blip<'d>>,
    /// The index in the inline shape's BLIP list, if the property has a file there.
    before: Option<usize>,
}

impl Image<'_> {
    /// The image of a shape whose files are in a BLIP store. 0 is no file's number, and an image that
    /// names a file outside the document isn't in the store.
    fn with_store(self) -> Self {
        Self { blip: self.blip.filter(|blip| self.linked || !matches!(blip, Blip::Store(0))), ..self }
    }

    /// The image of a shape, also when it names a file outside the document without a `pib` or `fillBlip`.
    fn with_link(self) -> Self {
        Self { blip: self.blip.or(self.linked.then_some(Blip::Store(0))), ..self }
    }
}

/// The fill of a shape (\[MS-ODRAW\] §2.3.7).
#[derive(Clone, Copy)]
struct Fill<'d> {
    image: Image<'d>,
    /// Its `fillType`.
    kind: i32,
    /// The shape is filled.
    on: bool,
    /// The shape's geometry allows its fill to be displayed.
    allowed: bool,
    /// How the image is sized (`fillDztype`).
    sizing: i32,
    /// The properties [`FILL_ORIGINS`], which give the image a place of its own in the shape.
    origins: [i32; 4],
    /// The image is aligned with the shape (`fillShape`).
    aligned: bool,
    /// It fills a rectangle of its own (`fillUseRect`).
    in_rect: bool,
    /// It turns with the shape.
    turns: bool,
    opacity: f64,
}

impl Fill<'_> {
    /// The image has a size or a place of its own in the shape. Of the ways to size it,
    /// msodztypeDefault stretches it to the shape.
    fn moved(&self) -> bool {
        self.sizing != 0 || self.origins != [0; 4] || !self.aligned || self.in_rect
    }

    /// Why the image isn't placed in a shape that is `upright` or not, or Ok. None: it isn't a picture.
    fn placed(&self, upright: bool) -> Option<Result<(), LeftOut>> {
        match self.kind {
            _ if !self.on || !self.allowed || self.image.blip.is_none() => None,
            TEXTURE => Some(Err(LeftOut::Tiled)),
            PICTURE => Some(if self.moved() || !(upright || self.turns) { Err(LeftOut::Fitted) } else { Ok(()) }),
            _ => None,
        }
    }
}

/// The picture a shape shows.
#[derive(Clone, Copy)]
pub(super) struct Shows<'d> {
    pub(super) blip: Blip<'d>,
    /// The index in the inline shape's BLIP list, if the picture has a file there.
    before: Option<usize>,
    /// It names a file outside the document.
    linked: bool,
    /// How it shows its art, whose number isn't known yet, or why it isn't placed.
    picture: Result<Picture, LeftOut>,
    /// Why the picture that fills the shape behind this one is left out. None: there is none.
    behind: Option<LeftOut>,
}

/// A shape (OfficeArtSpContainer, \[MS-ODRAW\] §2.2.14).
#[derive(Clone, Copy)]
pub(super) struct Shape<'d> {
    /// Its identifier (`OfficeArtFSP.spid`). None: it has no OfficeArtFSP.
    pub(super) id: Option<u32>,
    pub(super) deleted: bool,
    pub(super) hidden: bool,
    /// It has text of its own.
    pub(super) text: bool,
    /// The width and height that its anchor in a group gives it, in units of the group.
    pub(super) anchor: Size,
    /// The width and height of the group it stands for, in the units of what is in the group.
    pub(super) units: Size,
    /// The clockwise turn, in degrees, and the flips before it.
    turn: f64,
    flip: (bool, bool),
    /// The crop of its picture.
    crop: [f64; 4],
    /// Its picture. One without a `pib` is a drawn shape, which a picture can fill.
    image: Image<'d>,
    fill: Fill<'d>,
}

impl<'d> Shape<'d> {
    /// The shape of the PICFAndOfficeArtData at `at` of the `Data` stream `data`, the picture it shows,
    /// or None for a drawn shape, and that picture's file; None: the file isn't in the document.
    fn read(data: &'d [u8], at: usize) -> Result<(Self, Option<Shows<'d>>, Option<Record<'d>>), LeftOut> {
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
        let mut left = MAX_RECORDS;
        let mut shape = Self::of(container.body, &mut left, false).ok_or(broken)?;
        shape.image.linked |= linked;
        shape = shape.with_links();
        let shows = shape.shows(shape.sides(Space::DRAWING), size_of_picture(picf));
        let files = std::iter::from_fn(|| record(&mut rest).filter(|r| r.kind == FBSE || BLIPS.contains(&r.kind)));
        let file = shows.and_then(|shows| files.take(MAX_RECORDS).nth(shows.before?));
        Ok((shape, shows, file.and_then(embedded)))
    }

    /// The shape of the OfficeArtSpContainer with `body`. At most [`MAX_RECORDS`] records of it are read,
    /// which are taken from `left`. When `charge_properties` is set, each full set of 256 entries
    /// across its property tables costs one more record. None: the shape is damaged or exceeds a limit.
    pub(super) fn of(body: &'d [u8], left: &mut usize, charge_properties: bool) -> Option<Self> {
        let fill = Fill {
            image: Image::default(),
            kind: 0,
            on: true,
            allowed: true,
            sizing: 0,
            origins: [0; 4],
            aligned: true,
            in_rect: false,
            turns: false,
            opacity: 1.0,
        };
        let mut shape = Self {
            id: None,
            deleted: false,
            hidden: false,
            text: false,
            anchor: None,
            units: None,
            turn: 0.0,
            flip: (false, false),
            crop: [0.0; 4],
            image: Image::default(),
            fill,
        };
        // The first table of each kind, in primary, secondary, and tertiary order.
        let mut tables = [None; 3];
        let mut inside = body;
        let mut own = MAX_RECORDS;
        while !inside.is_empty() {
            own = own.checked_sub(1)?;
            let r = next_record(&mut inside, left)?;
            match r.kind {
                FSP => {
                    shape.id = Some(u32_at(r.body, 0)?);
                    let flags = u32_at(r.body, 4)?;
                    shape.deleted = flags & 0x8 != 0;
                    shape.flip = (flags & 0x40 != 0, flags & 0x80 != 0);
                    shape.fill.on = r.instance != PICTURE_FRAME;
                }
                FSPGR => shape.units = extent(r.body.get(..16)?),
                CHILD_ANCHOR => shape.anchor = extent(r.body.get(..16)?),
                CLIENT_TEXTBOX => shape.text = true,
                FOPT => tables[0] = tables[0].or(Some(r)),
                SECONDARY_FOPT => tables[1] = tables[1].or(Some(r)),
                TERTIARY_FOPT => tables[2] = tables[2].or(Some(r)),
                _ => {}
            }
        }
        if charge_properties {
            let entries: usize = tables.iter().flatten().map(|table| usize::from(table.instance)).sum();
            *left = left.checked_sub(entries / 256)?;
        }
        let mut blips = 0;
        for table in tables.into_iter().flatten() {
            shape.set_all(table, &mut blips)?;
        }
        Some(shape)
    }

    /// The shape of a drawing whose files are in a BLIP store.
    pub(super) fn with_store(self) -> Self {
        Self { image: self.image.with_store(), fill: Fill { image: self.fill.image.with_store(), ..self.fill }, ..self }.with_links()
    }

    /// The shape with its images that only name a file outside the document. Its own picture without a `pib`
    /// is one only when no picture fills the shape, since it would cover that one.
    fn with_links(self) -> Self {
        let fill = Fill { image: self.fill.image.with_link(), ..self.fill };
        let image = if fill.placed(true).is_some() { self.image } else { self.image.with_link() };
        Self { image, fill, ..self }
    }

    /// The space of its sides, when it is in `space`.
    pub(super) fn sides(&self, space: Space) -> Space {
        space.turned(self.turn, self.flip)
    }

    /// The picture it shows with its sides in `sides`, at `size` in points: its own, or the one that fills
    /// it. None: it is a drawn shape.
    pub(super) fn shows(&self, sides: Space, size: Size) -> Option<Shows<'d>> {
        let picture = Picture { art: 0, size, crop: self.crop, turn: sides.turn, flip: sides.flip, opacity: 1.0 };
        let fill = self.fill.placed(sides.upright());
        let of = |image: Image<'d>, picture, behind| Some(Shows { blip: image.blip?, before: image.before, linked: image.linked, picture, behind });
        if self.image.blip.is_some() {
            return of(self.image, Ok(picture), fill.map(|placed| placed.err().unwrap_or(LeftOut::Fitted)));
        }
        // The shape's size isn't known, so the picture's isn't either.
        let placed = fill?.and_then(|()| if size.is_some() { Ok(()) } else { Err(LeftOut::Fitted) });
        of(self.fill.image, placed.map(|()| Picture { crop: [0.0; 4], opacity: self.fill.opacity as f32, ..picture }), None)
    }

    /// Takes the properties of `table` and adds its BLIP properties to `blips` for primary and tertiary tables.
    /// None: it is damaged.
    fn set_all(&mut self, table: Record<'d>, blips: &mut usize) -> Option<()> {
        let has_inline_files = table.kind != SECONDARY_FOPT;
        // The entries, then the data of those whose value is the size of it (`fComplex`), in order.
        let (entries, mut data) = table.body.split_at_checked(6 * usize::from(table.instance))?;
        for &[a, b, op @ ..] in entries.as_chunks::<6>().0 {
            let (number, op) = (u16::from_le_bytes([a, b]), i32::from_le_bytes(op));
            // The property's number is in the low 14 bits.
            let id = number & 0x3FFF;
            self.set(id, op);
            let mut blip = Blip::Store(op as u32);
            if number & 0x8000 != 0 {
                // Data that isn't all there is none.
                let (held, rest) = data.split_at_checked(op as u32 as usize).unwrap_or_default();
                (blip, data) = (Blip::Held(held), rest);
            }
            let image = match id {
                PIB => Some(&mut self.image),
                FILL_BLIP => Some(&mut self.fill.image),
                _ => None,
            };
            if let Some(image) = image {
                image.blip = Some(blip);
                if has_inline_files {
                    image.before = Some(*blips);
                }
            }
            *blips += usize::from(has_inline_files && BLIP_PROPERTIES.contains(&id));
        }
        Some(())
    }

    /// Takes the property `id` whose value is `op`.
    fn set(&mut self, id: u16, op: i32) {
        // A fixed-point number with 16 fraction bits.
        let fixed = f64::from(op) / 65_536.0;
        let [l, t, r, b] = &mut self.crop;
        let fill = &mut self.fill;
        // A flag of a set of them, which is given when the one 16 bits above it is on.
        let flag = |bit: i32| (op & (bit << 16) != 0).then_some(op & bit != 0);
        match id {
            ROTATION => self.turn = fixed,
            CROP_LEFT => *l = fixed,
            CROP_TOP => *t = fixed,
            CROP_RIGHT => *r = fixed,
            CROP_BOTTOM => *b = fixed,
            // msoblipflagLinkToFile.
            PIB_FLAGS => self.image.linked = op & 0x8 != 0,
            FILL_BLIP_FLAGS => fill.image.linked = op & 0x8 != 0,
            // fFillOK.
            GEOMETRY_BOOLEANS => fill.allowed = flag(0x1).unwrap_or(fill.allowed),
            FILL_TYPE => fill.kind = op,
            FILL_OPACITY => fill.opacity = fixed.clamp(0.0, 1.0),
            FILL_DZTYPE => fill.sizing = op,
            FILL_STYLE_BOOLEANS => {
                fill.turns = flag(0x20).unwrap_or(fill.turns);
                fill.on = flag(0x10).unwrap_or(fill.on);
                fill.aligned = flag(0x4).unwrap_or(fill.aligned);
                fill.in_rect = flag(0x2).unwrap_or(fill.in_rect);
            }
            // fHidden.
            GROUP_SHAPE_BOOLEANS => self.hidden = flag(0x2).unwrap_or(self.hidden),
            _ => {
                if let Some(origin) = id.checked_sub(*FILL_ORIGINS.start()).and_then(|i| fill.origins.get_mut(usize::from(i))) {
                    *origin = op;
                }
            }
        }
    }
}

/// The width and height of the rectangle at the start of `bytes`: its left, top, right and bottom. None:
/// it isn't all there, or it is empty.
pub(super) fn extent(bytes: &[u8]) -> Size {
    let side = |from: usize, to: usize| {
        let side = f64::from(u32_at(bytes, to)? as i32) - f64::from(u32_at(bytes, from)? as i32);
        (side > 0.0).then_some(side)
    };
    side(0, 8).zip(side(4, 12))
}

/// The width and height in points that the PICF `picf` gives. None: it gives none, and the
/// picture has the size of its file.
fn size_of_picture(picf: &[u8]) -> Size {
    let side = |goal: usize, scale: usize| {
        let twips = f64::from(u16_at(picf, goal)? as i16) * f64::from(u16_at(picf, scale)?) / 1000.0;
        (twips > 0.0).then_some(twips / 20.0)
    };
    side(28, 32).zip(side(30, 34))
}

/// The BLIP `file`, or the one in the FBSE `file`. None: it is neither, or the FBSE holds none, as
/// that of a picture that is only linked can.
pub(super) fn embedded(file: Record<'_>) -> Option<Record<'_>> {
    if file.kind != FBSE {
        return Some(file).filter(|r| BLIPS.contains(&r.kind));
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

/// Where a floating picture has its file: at this number of the drawings' BLIP store, or in its shape,
/// whose bytes are at this address: damaged shapes can share an identifier.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Entry {
    Store(u32),
    Shape(usize),
}

/// The files read, so that the copies of one that several pictures hold are read once.
#[derive(Default)]
struct Files {
    /// The number of the art of the file of each floating picture read, or why it has none: many
    /// shapes can show one, and its bytes are looked at once.
    entries: HashMap<Entry, Result<usize, LeftOut>>,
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

    /// The number of the art of the BLIP `file`, called `name`, among those of `drawings`.
    fn read(&mut self, file: Record<'_>, name: &str, drawings: &mut Drawings<'_>) -> Result<usize, LeftOut> {
        let body = after_identifiers(file).ok_or(LeftOut::Unreadable)?;
        let key = self.key(file.kind, body, drawings.limits.bytes);
        if let Some(art) = key.and_then(|key| self.art.get(&key)) {
            return *art;
        }
        let art = load(file.kind, body, name, drawings).map(|source| drawings.add_art(source));
        self.art.extend(key.map(|key| (key, art)));
        art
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
    drawings.spend_file(bytes.len())?;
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
    drawings.spend_file(cost)?;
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
    use crate::docx::pictures::MAX_PICTURE;
    use crate::tests::{
        EMF as EMF_BLIP, PIB as PIB_PROPERTY, READERS, Stored, WMF as WMF_BLIP, blip, compound_file, metafile, metafile_blip, png, png_blip, record,
        shape, zlib,
    };

    const DAMAGED: &str = "1 picture in the Word document was left out: missing from the document or damaged";

    /// The pictures at `at` of a document whose `Data` stream is `data`, within `limits`: the
    /// number of each picture placed, how many files they show, the bytes taken and the warnings.
    fn placed(data: &[u8], limits: Limits, at: &[usize]) -> (Vec<Option<usize>>, usize, u64, Vec<String>) {
        let bytes = compound_file(&[("Data", data)]);
        let file = CompoundFile::open(&bytes).unwrap();
        let mut inline = Inline::new(&file, limits, READERS);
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

    /// The bytes of a file that several floating pictures show are looked at, read and taken of the
    /// limits once. Each picture shown and each file read counts towards the limits.
    #[test]
    fn a_file_of_several_floating_pictures_is_read_once() {
        let file = png(40, 40, [200, 0, 0]);
        let (good, bad) = (png_blip(&file), png_blip(b"no image"));
        let float = |inline: &mut Inline<'_>, number: i32, side: f64, file: &[u8]| {
            let container = shape(1025, 0, &[(0x4104, number)], &[]);
            let mut left = MAX_RECORDS;
            let shape = Shape::of(&container[8..], &mut left, false).unwrap();
            let shows = shape.shows(Space::DRAWING, Some((side, side))).unwrap();
            inline.floating(shows, next_record(&mut &file[..], &mut 1))
        };
        let mut inline = Inline { drawings: Drawings::within(Limits { pictures: 4, ..Limits::default() }, READERS), ..Inline::default() };
        assert_eq!([10.0, 20.0, 10.0].map(|side| float(&mut inline, 1, side, &good)), [Some(0), Some(1), Some(0)]);
        // The BLIP's bytes after its identifier are a tag and the file.
        let (hashed, taken) = (1 + file.len() as u64, file.len() as u64 + 40 * 40 * 4);
        assert_eq!((inline.files.hashed, inline.drawings.spent, inline.drawings.found.art.len()), (hashed, taken, 1));
        // A copy of it at another number is looked at, but not read again.
        assert_eq!(float(&mut inline, 2, 10.0, &good), Some(0));
        assert_eq!((inline.files.hashed, inline.drawings.spent), (2 * hashed, taken));
        assert_eq!(float(&mut inline, 1, 10.0, &good), None, "four are shown");
        // Files that can't be placed count towards the ones read, each once.
        let mut inline = Inline { drawings: Drawings::within(Limits { pictures: 2, ..Limits::default() }, READERS), ..Inline::default() };
        assert_eq!([1, 1, 2, 3].map(|number| float(&mut inline, number, 10.0, if number == 3 { &good } else { &bad })), [None; 4]);
        let warnings: Vec<_> = inline.warnings().collect();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].starts_with("3 pictures") && warnings[1].starts_with("1 picture in the Word document was left out: past the limits"));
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

    /// The BLIPs follow the primary and tertiary properties that name them, in that order.
    /// `pib` names the picture's BLIP, or `fillBlip` in a shape that a picture fills.
    /// A secondary table's properties have no files in the list and leave later indexes unchanged.
    #[test]
    fn a_picture_is_the_blip_its_pib_names() {
        let width = |picture: &Stored| {
            let data = picture.bytes();
            let bytes = compound_file(&[("Data", &data)]);
            let file = CompoundFile::open(&bytes).unwrap();
            let mut inline = Inline::new(&file, Limits::default(), READERS);
            inline.read(Some(0))?;
            Some(inline.take().art[0].loaded.natural.width().round() as u32)
        };
        let pixels = width(&square(4).0).unwrap();
        let files: Vec<_> = [4, 8, 12].into_iter().map(|side| png_blip(&png(side, side, [9, 9, 9]))).collect();
        let fill = (0x4186, 1);
        let secondary = record(1, SECONDARY_FOPT, &[&PIB_PROPERTY.0.to_le_bytes()[..], &2i32.to_le_bytes()].concat());
        for (props, records, tertiary, side) in [
            (vec![PIB_PROPERTY, fill], vec![], vec![], 4),
            (vec![fill, PIB_PROPERTY], vec![], vec![], 8),
            (vec![PIB_PROPERTY], vec![secondary.clone()], vec![], 4),
            // One of the outline too, and one with another number.
            (vec![(0x410F, 1), (0x0181, 7), (0x41C5, 1), PIB_PROPERTY], vec![], vec![], 12),
            (vec![fill], vec![], vec![PIB_PROPERTY], 8),
            (vec![(0x410F, 1)], vec![secondary.clone()], vec![PIB_PROPERTY], 8),
            // A picture fills the shape: its fillType, and fFilled as given.
            (vec![(0x0180, 3), (0x410F, 1), fill, (0x41C5, 1), (0x01BF, 0x10_0010)], vec![], vec![], 8),
        ] {
            let picture = Stored { props: props.clone(), records, tertiary, files: files.clone(), ..square(4).0 };
            assert_eq!(width(&picture), Some(pixels * side / 4), "{props:x?}");
        }
        let picture = Stored { props: vec![(0x410F, 1)], records: vec![secondary], files, ..square(4).0 };
        let (shown, _, _, warnings) = placed(&picture.bytes(), Limits::default(), &[0]);
        assert_eq!((shown, warnings), (vec![None], vec![DAMAGED.to_string()]));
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
