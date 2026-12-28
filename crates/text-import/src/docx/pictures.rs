//! The pictures and text boxes of a Word document's drawings: DrawingML ones (`w:drawing`, ECMA-376
//! Part 1 §20.4 and §20.2) and VML ones (`w:pict`, ECMA-376 Part 4), inline or anchored.
//!
//! - The picture's relationship (§15.2.14) names a part of the package. A picture that is linked to
//!   a file outside the package is left out: such a file is never read.
//! - Its size is its extent (`wp:extent`, or the `a:ext` of a turned picture), or the width and
//!   height of a VML shape's style. Its crop (`a:srcRect`, or `cropleft` and the like), turn and
//!   flip are read. Its outline, effects and recoloring are not.
//! - Its opacity is the fixed alpha of its image (`a:alphaModFix`, §20.1.8.6), or the `opacity` of
//!   the VML fill it is, which is that of the shape when the fill has none. The other effects that
//!   change an image's alpha, such as `a:alphaBiLevel` and `a:clrChange`, are not read. A picture at
//!   an opacity of 0 is placed: it takes its room in the document too.
//! - A drawing can hold any number of pictures and text boxes in groups and drawing canvases. A
//!   picture in a group has the size, turn and flip that the groups around it give it (`a:xfrm`,
//!   §20.1.7.5, or `coordsize`); where it is in its group is not read. Shapes are not placed.
//! - A picture that is stretched to fill a shape or a drawing canvas (`a:blipFill`, §20.1.8.14, or
//!   `v:fill`) is placed as the picture of that size, turn and flip, whatever the shape's outline.
//!   `a:fillRect` (§20.1.8.30) says which part of the shape it covers: what is outside the shape is
//!   cropped, and an inset picture has the size it covers. A picture that is repeated as tiles, that
//!   a group shares among its shapes or that doesn't turn with its shape is left out with a warning.
//!   The image of a VML pattern (`type="pattern"`) only tells where the fill's two colors go, so it
//!   is left out with the shape like the other fills that are not pictures.
//! - A shape without a fill of its own has the theme's fill that its style names (`a:fillRef`,
//!   §20.1.4.2.10), which can be a picture too. The theme's fills that are not pictures are left out
//!   with the shape.
//! - A locked canvas (`lc:lockedCanvas`, §20.3.2.1) is a group whose pictures are `a:pic` and whose
//!   text boxes are the DrawingML text of its shapes (`a:txSp`) and its tables (`a:tbl`). A table that
//!   another drawing holds is a text box too.
//! - A picture bullet (`w:numPicBullet`, §17.9.20) is the first picture of its drawing that can be
//!   placed, at the size it has there ([`Drawings::bullet`]). The text in its drawing isn't placed, and
//!   a form of it with only text is passed over.
//! - `mc:AlternateContent` holds a drawing, or a part of one, in several forms (ECMA-376 Part 3): the
//!   first form with a text box or a picture that can be read is the one placed, and a form with
//!   something hidden, or shown in a way that isn't placed, is not replaced by another. When its only
//!   pictures fill shapes, what it lacks can be in the next form: the text boxes when it has none, and
//!   the fills when none of its own can be read. [`super::alternate`] tells which forms of whole
//!   drawings can be placed.
//! - An embedded object (`w:object`, Part 1 §17.3.3.19) holds a picture of what it looks like, as
//!   VML shapes or drawings. Its shapes together are read as one form of that picture, then each
//!   drawing as another, then those in alternate content, and the object itself never is.
//! - PNG, JPEG, GIF, WebP, BMP, TIFF and the other raster files whose header gives their size are
//!   read, and EMF, WMF and PICT pictures as vector art. A part's bytes tell its format, not its
//!   name.
//! - A compressed metafile (`.emz`, `.wmz`) is an EMF or WMF file in gzip data (RFC 1952,
//!   <https://www.rfc-editor.org/rfc/rfc1952>). Nothing else is read from gzip data.
//!
//! A part is read once however many pictures show it. A picture counts towards [`Limits`], and a
//! picture past them, in another format, or in a damaged or missing part is left out with a warning,
//! while the text is placed.

use std::collections::HashMap;
use std::io::Read;

use craft_geom::Anchor;
use flate2::bufread::GzDecoder;
use vectorcraft_doc::source::{Chunks, need_memory};
use vectorcraft_doc::{MAX_RASTER_ALLOC, cancel};
use vectorcraft_import::load::{kept_unread, raster_image, readable};

use super::super::pictures::{Art, Loaded, Metafile, Picture, Pictures, Readers, Source};
use super::super::{Affine, Format, Rect, file_name, pt_per_px};
use super::shape_text::{has_text, table_has_text};
use super::{Archive, El, Result, Room, attr, font_name, local, measure, parse, rels_part, resolve, sized_part};

/// The most bytes one picture's file may unpack to, and the most the gzip data in it may, for each chunk
/// of the document. More than this needs free memory.
pub(crate) const MAX_PICTURE: usize = 64 << 20;
/// How many bytes of gzip data are unpacked to tell whether it is a metafile. The signature of an
/// EMF file ends here, and that of a WMF file before it.
const HEAD: u64 = 44;
/// The most notes on what the pictures' own files hold that are passed on.
const MAX_NOTES: usize = 16;
/// The largest width or height a picture is placed at, in points (200 inches).
const MAX_SIDE: f64 = 14_400.0;
/// EMUs (English Metric Units) in a point.
const EMU: f64 = 12_700.0;

/// The most a document's pictures may take.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// The most pictures placed, the most picture bullets besides them, and the most of the document's
    /// files read for them all.
    pub(crate) pictures: usize,
    /// The most bytes one picture's file may unpack to.
    pub(crate) picture: usize,
    /// The most bytes the files read and their decoded pixels take together.
    pub(crate) bytes: u64,
}

impl Default for Limits {
    /// The pictures of one chunk of a document take at most what the pixels of one placed image may on
    /// any computer.
    fn default() -> Self {
        Self { pictures: 1000, picture: MAX_PICTURE, bytes: MAX_RASTER_ALLOC }
    }
}

impl Limits {
    /// The limits of a document of `chunks`.
    pub(crate) fn of(chunks: Chunks) -> Self {
        let one = Self::default();
        Self { pictures: chunks.count(one.pictures), picture: chunks.count(one.picture), bytes: chunks.most(one.bytes) }
    }
}

/// Why a picture is left out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LeftOut {
    /// Its file is outside the document.
    Linked,
    /// Its file is in a format that isn't placed from a Word document.
    Format,
    /// It is repeated in the shape it fills.
    Tiled,
    /// It fills a shape in another way that isn't placed.
    Fitted,
    /// Its file is missing from the document or damaged.
    Unreadable,
    /// It is past the limits on a document's pictures.
    Limit,
    /// It is past the limits of one chunk of the document, and there isn't enough free memory for it.
    Memory,
}

impl LeftOut {
    const ALL: [Self; 7] = [Self::Linked, Self::Format, Self::Tiled, Self::Fitted, Self::Unreadable, Self::Limit, Self::Memory];

    /// What the picture is, for a warning. It is within `limits` unless it is past them.
    fn reason(self, limits: Limits) -> String {
        match self {
            Self::Linked => "linked to a file outside the document".to_string(),
            Self::Format => "in a format that isn't placed from a Word document".to_string(),
            Self::Tiled => "repeated as tiles to fill a shape".to_string(),
            Self::Fitted => "filling a shape in a way that isn't placed, such as without turning with it".to_string(),
            Self::Unreadable => "missing from the document or damaged".to_string(),
            Self::Limit => format!(
                "past the limits for a Word document (at most {} pictures, {} MB in a picture's file and {} MB in all of them unpacked)",
                limits.pictures,
                limits.picture >> 20,
                limits.bytes >> 20
            ),
            Self::Memory => "too large for the free memory".to_string(),
        }
    }

    /// One picture left out for this reason.
    fn once(self) -> LeftOutCounts {
        Self::ALL.map(|why| usize::from(why == self))
    }
}

/// How a picture shows its image, the number of its art not known yet, or why it isn't placed.
type Shown = std::result::Result<Picture, LeftOut>;

/// How many pictures are left out for each reason, in the order of [`LeftOut::ALL`].
pub(super) type LeftOutCounts = [usize; LeftOut::ALL.len()];

/// What is read of a form of a drawing, each one less than the one before: the rest is that of
/// another form.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Reads {
    #[default]
    All,
    /// The text boxes and the pictures that fill shapes.
    Fills,
    /// The text boxes.
    Boxes,
}

/// What a drawing holds, in the file's order.
#[derive(Default)]
pub(super) struct Found<'e> {
    /// The numbers in [`Pictures::pictures`] of its pictures.
    pub(super) pictures: Vec<usize>,
    /// The contents of its text boxes (`w:txbxContent`, or `a:txBody` in a locked canvas), and its
    /// DrawingML tables (`a:tbl`).
    pub(super) boxes: Vec<&'e El>,
    /// Part of it isn't shown in the document: it is hidden, or a picture cropped away.
    unseen: bool,
    /// It has a picture, placed or left out, that doesn't fill a shape.
    pictured: bool,
    /// A picture fills a shape in a way that isn't placed, or that shows nothing of it.
    unplaced: bool,
    left_out: LeftOutCounts,
}

impl Found<'_> {
    /// Is nothing of it placed, though the document shows something of it? Something else can be in its
    /// place in another form then.
    pub(super) fn unread(&self) -> bool {
        let shows_nothing = self.unseen || (self.unplaced && self.left_out == LeftOutCounts::default());
        self.pictures.is_empty() && self.boxes.is_empty() && !shows_nothing
    }

    /// Does it say which pictures the drawing shows? Those of another form aren't placed then. One
    /// that can't be read can be in another form.
    fn settles_pictures(&self) -> bool {
        let unread = |(n, why)| n > 0 && !matches!(why, LeftOut::Tiled | LeftOut::Fitted);
        !self.pictures.is_empty() || self.unseen || (self.unplaced && !self.left_out.into_iter().zip(LeftOut::ALL).any(unread))
    }

    /// Does it say which text boxes the drawing has? The picture that fills a shape doesn't.
    fn settles_boxes(&self) -> bool {
        !self.boxes.is_empty() || self.unseen || (self.pictured && !self.pictures.is_empty())
    }

    fn append(&mut self, mut other: Self) {
        self.pictures.append(&mut other.pictures);
        self.boxes.append(&mut other.boxes);
        self.unseen |= other.unseen;
        self.pictured |= other.pictured;
        self.unplaced |= other.unplaced;
        add(&mut self.left_out, other.left_out);
    }
}

/// Adds the counts `more` to `counts`.
fn add(counts: &mut LeftOutCounts, more: LeftOutCounts) {
    for (count, n) in counts.iter_mut().zip(more) {
        *count += n;
    }
}

/// What the drawing and the groups around a shape do to it.
#[derive(Clone, Copy)]
pub(crate) struct Space {
    /// The points in one unit of a width and of a height: a point of DrawingML, or a number without
    /// a unit in VML.
    scale: (f64, f64),
    /// The clockwise turn, in degrees, and the flips before it.
    pub(crate) turn: f64,
    pub(crate) flip: (bool, bool),
    /// The size the drawing gives the one thing it holds, in points.
    extent: Option<(f64, f64)>,
    /// A picture fills the group, and the shapes in it that take the group's fill show parts of it.
    group_fill: bool,
}

impl Space {
    pub(crate) const DRAWING: Self = Self { scale: (1.0, 1.0), turn: 0.0, flip: (false, false), extent: None, group_fill: false };
    /// A VML length without a unit is in pixels, 96 to an inch.
    const VML: Self = Self { scale: (0.75, 0.75), ..Self::DRAWING };

    /// The space of the sides of a shape in this one with a `turn` and `flip` of its own. A turned
    /// shape in a stretched group is stretched along its own sides, not skewed (ECMA-376 Part 1
    /// §L.4.7.5).
    pub(crate) fn turned(self, turn: f64, flip: (bool, bool)) -> Self {
        // A shape nearer to a quarter turn than to none has its width along the group's height.
        let quarter = (turn.rem_euclid(180.0) - 90.0).abs() < 45.0;
        let (x, y) = self.scale;
        // A mirrored group turns what it holds the other way.
        let mirrored = self.flip.0 != self.flip.1;
        Self {
            scale: if quarter { (y, x) } else { (x, y) },
            turn: (self.turn + if mirrored { -turn } else { turn }) % 360.0,
            flip: (self.flip.0 != flip.0, self.flip.1 != flip.1),
            ..self
        }
    }

    /// Is what is in it drawn as if it were neither turned nor flipped? Both flips are half a turn.
    pub(crate) fn upright(self) -> bool {
        let turn = self.turn.rem_euclid(360.0);
        (turn == 0.0 && self.flip == (false, false)) || (turn == 180.0 && self.flip == (true, true))
    }

    /// A width and height of this space in points.
    pub(crate) fn scaled(self, (w, h): (f64, f64)) -> Option<(f64, f64)> {
        Some((w * self.scale.0, h * self.scale.1)).filter(usable)
    }

    /// The space of what is in a group of a `.doc` document `size` points large, whose sides are in this
    /// one, and which is `units` of its own coordinate system across and down. Without either, what is in
    /// it has no size.
    pub(crate) fn of_group(self, size: Option<(f64, f64)>, units: Option<(f64, f64)>) -> Self {
        let scale = size.zip(units).map_or((0.0, 0.0), |((w, h), (across, down))| (w / across, h / down));
        Self { scale, ..self }
    }
}

/// A relationship of the part being read.
struct Target {
    /// The part it names, as it is written: a name with the folder in it for each relationship could
    /// take far more memory than the package. None: a file outside the package.
    part: Option<String>,
    /// The number of its art, or why it has none, once a picture has asked for it.
    art: Option<std::result::Result<usize, LeftOut>>,
}

/// The folder, the relationships and the VML shape types of a part whose pictures are shown in other
/// parts, as [`Drawings::folder`], [`Drawings::targets`] and [`Drawings::filled`] are those of the part
/// being read.
#[derive(Default)]
struct Aside {
    folder: String,
    targets: HashMap<String, Target>,
    filled: HashMap<String, bool>,
}

/// A picture bullet (`w:numPicBullet`), and the number of its picture, or why it has none, once a
/// paragraph has asked for it.
struct Bullet<'a> {
    /// Its definition, or the forms of it in alternate content.
    forms: Vec<&'a El>,
    picture: Option<std::result::Result<usize, LeftOut>>,
}

#[cfg(test)]
thread_local! {
    /// Tests: how many times an image of an `a:blipFill` was looked at on this thread.
    static BLIPS_SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One image of an `a:blipFill` (`a:blip`), which can have several, such as one in each format.
struct Blip<'e> {
    /// The relationship that names its part. None: it is only linked to a file.
    embed: Option<&'e str>,
    opacity: f32,
}

impl<'e> Blip<'e> {
    /// The image `blip` (`a:blip`). None: it names no file.
    fn of(blip: &'e El) -> Option<Self> {
        #[cfg(test)]
        BLIPS_SEEN.with(|seen| seen.set(seen.get() + 1));
        let embed = blip.attr("r:embed").filter(|id| !id.is_empty());
        (embed.is_some() || blip.attr("r:link").is_some()).then(|| Self { embed, opacity: fixed_alpha(blip) })
    }
}

/// A picture fill of the theme (`a:blipFill`), read once however many shapes name it.
struct ThemeFill<'a> {
    stretch: Stretch,
    blips: Vec<Blip<'a>>,
    /// How many of `blips`, from the first on, no shape can have a new picture of: they can't be read,
    /// or another copy of their art is past the limits, which stays so.
    passed: usize,
    /// Why the first of those is left out.
    why: Option<LeftOut>,
    /// The places in `blips` of those whose art was read, by the number of the art and the bits of the
    /// opacity: a shape can still share a picture of them that another one has.
    read: HashMap<(usize, u32), usize>,
}

impl<'a> ThemeFill<'a> {
    fn of(fill: &'a El) -> Self {
        Self { stretch: Stretch::of(fill), blips: blips(fill).collect(), passed: 0, why: None, read: HashMap::new() }
    }
}

/// The pictures read from a document so far. Those of a Word 97-2003 document
/// ([`super::super::doc`]) have no package: their files are read with [`Drawings::read_file`].
#[derive(Default)]
pub(crate) struct Drawings<'a> {
    package: Option<&'a Archive<'a>>,
    /// The picture bullets by their numbers, and the numbering part they are in.
    bullets: HashMap<u32, Bullet<'a>>,
    numbering: Aside,
    /// The picture bullets placed. They count apart from the other pictures, so that a long list
    /// doesn't keep those out.
    bullet_count: usize,
    /// Why the first of the picture bullets placed as characters isn't a picture.
    bullet_unplaced: Option<LeftOut>,
    /// The fills and the background fills of the theme, None for one that isn't a picture, and the theme
    /// part when one is.
    theme_fills: [Vec<Option<ThemeFill<'a>>>; 2],
    theme: Aside,
    /// The folder of the part being read (`""` or ending in `/`), and its relationships by id.
    folder: String,
    targets: HashMap<String, Target>,
    /// The number of the art of each part read, or why it has none.
    parts: HashMap<String, std::result::Result<usize, LeftOut>>,
    pub(crate) limits: Limits,
    /// None: no picture's file is read.
    readers: Option<Readers>,
    /// The pictures found that are placed.
    count: usize,
    /// The bytes taken of [`Limits::bytes`].
    pub(crate) spent: u64,
    /// The bytes given back for the pixels of damaged images, and for compressed data that is left
    /// out.
    given_back: u64,
    /// Why no more metafiles are read: the art of one was past the limit, or didn't fit in the free memory.
    no_metafiles: Option<LeftOut>,
    /// No more gzip data is unpacked: what some of it unpacked to was past the limit.
    no_gzip: bool,
    /// What is read of the form of a drawing being read.
    reads: Reads,
    /// The drawing being read is that of a picture bullet: nothing is read after the first picture that
    /// can be placed.
    only_first: bool,
    /// Whether the shapes of each VML shape type of the part being read that says so are filled, by the
    /// type's id.
    filled: HashMap<String, bool>,
    pub(super) left_out: LeftOutCounts,
    notes: Vec<String>,
    pub(crate) found: Pictures,
}

impl<'a> Drawings<'a> {
    /// No pictures yet, of a document that isn't a package, within `limits`.
    pub(crate) fn within(limits: Limits, readers: Readers) -> Self {
        Self { limits, readers: Some(readers), ..Self::default() }
    }

    /// The pictures of the part `main` of the package `zip`, within `limits`.
    pub(super) fn new(zip: &'a Archive<'a>, main: &str, limits: Limits, readers: Readers, cmd: &str) -> Result<Self> {
        let (folder, targets) = (rels_part(main).0.to_string(), targets(zip, main, cmd)?);
        Ok(Self { package: Some(zip), folder, targets, limits, readers: Some(readers), ..Self::default() })
    }

    /// Reads the drawings of the part `source`, parsed as `doc`, from here on. When its relationships
    /// can't be read, its pictures are left out.
    pub(super) fn enter(&mut self, source: &str, doc: &El, cmd: &str) {
        self.folder = rels_part(source).0.to_string();
        self.targets = self.package.and_then(|zip| targets(zip, source, cmd).ok()).unwrap_or_default();
        self.define(doc);
    }

    /// The relationships and the shape types of the part `source`, parsed as `doc`, whose pictures are
    /// shown in other parts. When the relationships don't fit in `room` or can't be read, there are none.
    fn aside(&self, source: &str, doc: &El, room: &mut Room, cmd: &str) -> Aside {
        let targets = self.package.filter(|zip| room.take_rels(zip, source)).and_then(|zip| targets(zip, source, cmd).ok());
        Aside { folder: rels_part(source).0.to_string(), targets: targets.unwrap_or_default(), filled: filled_types(doc) }
    }

    /// What `read` gives with the folder, the relationships and the shape types of `part` in place of
    /// those of the part being read.
    fn with<T>(&mut self, part: fn(&mut Self) -> &mut Aside, read: impl FnOnce(&mut Self) -> T) -> T {
        let mut aside = std::mem::take(part(self));
        let mut swap = |d: &mut Self| {
            std::mem::swap(&mut d.folder, &mut aside.folder);
            std::mem::swap(&mut d.targets, &mut aside.targets);
            std::mem::swap(&mut d.filled, &mut aside.filled);
        };
        swap(self);
        let out = read(self);
        swap(self);
        *part(self) = aside;
        out
    }

    /// Reads which picture bullets the numbering part `name`, parsed as `doc`, has: the first of each
    /// number. Alternate content can hold a bullet in several forms.
    pub(super) fn bullets(&mut self, doc: &'a El, name: &str, room: &mut Room, cmd: &str) {
        let is_bullet = |n: &&El| local(n) == Some("numPicBullet");
        for n in doc.elements() {
            let forms: Vec<&'a El> = if n.name == "mc:AlternateContent" {
                let forms = n.elements().filter(|c| matches!(c.name.as_str(), "mc:Choice" | "mc:Fallback"));
                forms.flat_map(El::elements).filter(is_bullet).collect()
            } else {
                Some(n).into_iter().filter(is_bullet).collect()
            };
            let mut held: HashMap<u32, Vec<&'a El>> = HashMap::new();
            for form in forms {
                if let Some(id) = attr(form, "numPicBulletId").and_then(|v| v.trim().parse().ok()) {
                    held.entry(id).or_default().push(form);
                }
            }
            for (id, forms) in held {
                self.bullets.entry(id).or_insert(Bullet { forms, picture: None });
            }
        }
        if !self.bullets.is_empty() {
            self.numbering = self.aside(name, doc, room, cmd);
        }
    }

    /// Reads the fills of the theme part `name`, parsed as `doc`.
    pub(super) fn theme(&mut self, doc: &'a El, name: &str, room: &mut Room, cmd: &str) {
        let Some(formats) = get(doc, "a:themeElements").and_then(|n| get(n, "a:fmtScheme")) else { return };
        let picture = |fill: &'a El| (fill.name == "a:blipFill").then(|| ThemeFill::of(fill));
        self.theme_fills =
            ["a:fillStyleLst", "a:bgFillStyleLst"].map(|list| get(formats, list).into_iter().flat_map(El::elements).map(picture).collect());
        if self.theme_fills.iter().flatten().any(Option::is_some) {
            self.theme = self.aside(name, doc, room, cmd);
        }
    }

    /// The number of the picture that is the picture bullet `id`, when it can be placed `times` times
    /// in the marker of a paragraph. The picture is read the first time a paragraph has it.
    ///
    /// <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.levelpicturebulletid>
    pub(super) fn bullet(&mut self, id: u32, times: usize) -> Option<usize> {
        // A picture read here is placed, so that each symbol made is shown.
        let count = self.bullet_count.saturating_add(times);
        let placed = if count > self.limits.pictures { Err(LeftOut::Limit) } else { self.bullet_picture(id) };
        match placed {
            Ok(picture) => {
                self.bullet_count = count;
                Some(picture)
            }
            Err(why) => {
                self.bullet_unplaced.get_or_insert(why);
                None
            }
        }
    }

    /// The number of the picture of the picture bullet `id`, or why it has none.
    fn bullet_picture(&mut self, id: u32) -> std::result::Result<usize, LeftOut> {
        let Some(bullet) = self.bullets.get_mut(&id) else { return Err(LeftOut::Unreadable) };
        if let Some(picture) = bullet.picture {
            return picture;
        }
        let forms = std::mem::take(&mut bullet.forms);
        // It counts each time a paragraph has it, apart from the pictures in the text.
        let count = std::mem::take(&mut self.count);
        self.only_first = true;
        let mut found = Found::default();
        self.with(
            |d| &mut d.numbering,
            |d| {
                let drawings = |form: &'a El| form.elements().filter(|n| matches!(n.name.as_str(), "w:drawing" | "w:pict" | "mc:AlternateContent"));
                d.first(forms.into_iter(), |d, form, held| drawings(form).for_each(|n| d.shape(n, Space::DRAWING, held)), &mut found);
            },
        );
        (self.count, self.only_first) = (count, false);
        let why = found.left_out.into_iter().zip(LeftOut::ALL).find_map(|(n, why)| (n > 0).then_some(why));
        let picture = found.pictures.first().copied().ok_or(why.unwrap_or(LeftOut::Unreadable));
        if let Some(bullet) = self.bullets.get_mut(&id) {
            bullet.picture = Some(picture);
        }
        picture
    }

    /// Reads which of the VML shape types in `doc`, all the text of the part being read, are filled,
    /// in place of those of the part before: a shape can name one that is in a drawing that isn't read,
    /// or further on in its part.
    pub(super) fn define(&mut self, doc: &El) {
        self.filled = filled_types(doc);
    }

    /// The part that the relationship `id` of the part being read names. None: it names a file outside
    /// the package, or there is no such relationship.
    pub(super) fn target(&self, id: &str) -> Option<String> {
        self.targets.get(id)?.part.as_deref().map(|target| resolve(&self.folder, target))
    }

    /// The pictures of the same part, whose text is `doc`, within the same limits, with none read yet.
    /// Those of the theme and the picture bullets aren't in it.
    pub(super) fn unread(&self, doc: &El) -> Self {
        let targets = self.targets.iter().map(|(id, target)| (id.clone(), Target { part: target.part.clone(), art: None })).collect();
        let (folder, filled) = (self.folder.clone(), filled_types(doc));
        Self { package: self.package, folder, targets, filled, limits: self.limits, readers: self.readers, ..Self::default() }
    }

    /// The number of the picture `found`, counted as placed, or None for one that is left out, which
    /// is counted for its reason.
    pub(crate) fn counted(&mut self, found: Option<std::result::Result<usize, LeftOut>>) -> Option<usize> {
        match found? {
            Ok(i) => {
                self.count += 1;
                Some(i)
            }
            Err(why) => {
                add(&mut self.left_out, why.once());
                None
            }
        }
    }

    /// What the drawing `n` (`w:drawing`, `w:pict` or `w:object`) holds. The pictures that are left out
    /// are counted.
    pub(super) fn read<'e>(&mut self, n: &'e El) -> Found<'e> {
        let mut found = Found::default();
        self.shape(n, Space::DRAWING, &mut found);
        add(&mut self.left_out, found.left_out);
        found
    }

    /// What `forms`, the forms of one drawing in a run, hold together ([`Self::first`]). The pictures
    /// that are left out are counted.
    pub(super) fn read_forms<'e>(&mut self, forms: Vec<&'e El>) -> Found<'e> {
        let mut found = Found::default();
        self.first(forms.into_iter(), Self::form, &mut found);
        add(&mut self.left_out, found.left_out);
        found
    }

    /// Adds what the drawings of the form `form` of a run hold to `found`, those of the alternate content
    /// in it included.
    fn form<'e>(&mut self, form: &'e El, found: &mut Found<'e>) {
        for c in form.elements() {
            match c.name.as_str() {
                "w:drawing" | "w:pict" | "w:object" => self.shape(c, Space::DRAWING, found),
                "mc:AlternateContent" => self.first(super::alternate::drawn_forms(c).into_iter(), Self::form, found),
                _ => {}
            }
        }
    }

    /// Adds what the drawing, group, canvas or shape `n` in `space` holds to `found`. The text of a
    /// text box is not read, so each element of a drawing is read once. Nothing is read once Cancel is
    /// pressed: the document isn't placed then.
    fn shape<'e>(&mut self, n: &'e El, space: Space, found: &mut Found<'e>) {
        if cancel::check().is_err() || (self.only_first && self.count > 0) {
            return;
        }
        match n.name.as_str() {
            "w:txbxContent" => found.boxes.push(n),
            // A shape without text can have a blank one, which says nothing of the drawing's text boxes.
            "a:txSp" => found.boxes.extend(get(n, "a:txBody").filter(|body| has_text(body))),
            "a:tbl" => found.boxes.extend(Some(n).filter(|table| table_has_text(table))),
            "mc:AlternateContent" => {
                self.first(super::alternate::forms(n), |d, form, held| d.shapes(form, space, held), found);
            }
            "w:object" => {
                // The VML shapes are the parts of one form.
                let named = |name: &'static str| n.elements().filter(move |c| c.name == name).map(|c| vec![c]);
                let shapes = n.elements().filter(|c| !matches!(c.name.as_str(), "w:drawing" | "mc:AlternateContent")).collect();
                let forms = std::iter::once(shapes).chain(named("w:drawing")).chain(named("mc:AlternateContent"));
                self.first(forms, |d, form, held| form.into_iter().for_each(|c| d.shape(c, Space::VML, held)), found);
            }
            "w:drawing" => {
                let Some(frame) = shown_frame(n) else { return };
                if hidden(frame) {
                    found.unseen = true;
                } else if let Some(data) = graphic(frame) {
                    self.shapes(data, Space { extent: get(frame, "wp:extent").and_then(extent), ..Space::DRAWING }, found);
                }
            }
            "w:pict" => self.shapes(n, Space::VML, found),
            // The definition of a shape that others are made from.
            "v:shapetype" => {}
            _ if hidden(n) => found.unseen = true,
            "pic:pic" | "a:pic" => {
                if self.reads == Reads::All {
                    found.pictured = true;
                    let picture = self.drawing(n, space);
                    self.keep(picture, found);
                    self.fill(n, space, true, found);
                }
            }
            "v:group" => self.shapes(n, vml_group(n, space), found),
            _ => {
                let data = get(n, "v:imagedata");
                if let Some(data) = data.filter(|_| self.reads == Reads::All) {
                    found.pictured = true;
                    let picture = self.vml(n, data, space);
                    self.keep(picture, found);
                }
                if self.reads == Reads::All || (self.reads == Reads::Fills && data.is_none()) {
                    self.fill(n, space, data.is_some(), found);
                }
                self.shapes(n, drawing_group(n, space), found);
            }
        }
    }

    /// Adds what the children of `n` hold to `found`.
    fn shapes<'e>(&mut self, n: &'e El, space: Space, found: &mut Found<'e>) {
        for c in n.elements() {
            self.shape(c, space, found);
        }
    }

    /// Adds what the first of `forms` with a text box or a picture that can be read, or that the
    /// document doesn't show, holds, each read by `read`. When its only pictures fill shapes, it can
    /// share the drawing with another form: when they are left out, the pictures are those that fill
    /// the shapes of the next form that has one that is placed, and when it has no text box, the text
    /// boxes are those of the next form that has one. A picture that isn't a fill can show the whole
    /// drawing, its text included, so it doesn't join the text boxes of another form. When no picture
    /// is placed, those left out are those of the first form that has any. The text boxes of a picture
    /// bullet aren't placed, so a form of one with only text doesn't keep the next one from being read.
    fn first<'e, T>(&mut self, forms: impl Iterator<Item = T>, mut read: impl FnMut(&mut Self, T, &mut Found<'e>), found: &mut Found<'e>) {
        let reads = self.reads;
        let any = |counts: LeftOutCounts| counts.iter().any(|n| *n > 0);
        let mut used = Found::default();
        // Whether the pictures and the text boxes of `used` are settled.
        let (mut pictures, mut boxes) = (false, false);
        for form in forms {
            let mut held = Found::default();
            let rest = if pictures {
                Reads::Boxes
            } else if boxes {
                Reads::Fills
            } else {
                Reads::All
            };
            self.reads = reads.max(rest);
            read(self, form, &mut held);
            self.reads = reads;
            let settles_pictures = if boxes { !held.pictures.is_empty() } else { held.settles_pictures() };
            if !boxes && !self.only_first && held.settles_boxes() {
                used.boxes = std::mem::take(&mut held.boxes);
                boxes = true;
            }
            if !pictures && settles_pictures {
                held.boxes = std::mem::take(&mut used.boxes);
                used = held;
                pictures = true;
            } else if !pictures && !any(used.left_out) {
                (used.left_out, used.pictured) = (held.left_out, held.pictured);
            }
            // Only the fills that are left out can be in a form after that of the text boxes.
            pictures |= boxes && (used.pictured || !any(used.left_out));
            if pictures && boxes {
                break;
            }
        }
        found.append(used);
    }

    /// Adds `picture`, or why it is left out, to `found`. None: all of it is cropped away.
    fn keep(&mut self, picture: Option<std::result::Result<usize, LeftOut>>, found: &mut Found) {
        match picture {
            Some(Ok(i)) => {
                self.count += 1;
                found.pictures.push(i);
            }
            Some(Err(why)) => add(&mut found.left_out, why.once()),
            None => found.unseen = true,
        }
    }

    /// Adds the picture that fills the shape, picture or drawing canvas `n` in `space`, if one does,
    /// to `found`. One that is `behind` a picture isn't placed, and whether another form is placed
    /// depends on the picture alone.
    fn fill(&mut self, n: &El, space: Space, behind: bool, found: &mut Found) {
        let picture = if let Some(props) = n.elements().find(|c| matches!(c.local(), "spPr" | "bg")) {
            if let Some(fill) = get(props, "a:blipFill") {
                let (sides, size) = sides(get(props, "a:xfrm"), space);
                Stretch::of(fill).shown(sides, size.filter(|_| !behind)).and_then(|shown| self.blip(fill, shown))
            } else if space.group_fill && get(props, "a:grpFill").is_some() {
                Some(Err(LeftOut::Fitted))
            } else if !behind && !has_fill(props) {
                let mut fills = std::mem::take(&mut self.theme_fills);
                let picture = theme_fill(&mut fills, n).map(|fill| {
                    let (sides, size) = sides(get(props, "a:xfrm"), space);
                    fill.stretch.shown(sides, size).and_then(|shown| self.with(|d| &mut d.theme, |d| d.theme_picture(fill, shown)))
                });
                self.theme_fills = fills;
                let Some(picture) = picture else { return };
                picture
            } else {
                return;
            }
        } else if let Some(fill) = get(n, "v:fill")
            && self.is_filled(n, fill)
            && let Some(shown) = vml_filled(n, fill, space)
        {
            self.vml_image(fill, shown.and_then(|p| if behind { Err(LeftOut::Fitted) } else { Ok(p) }))
        } else {
            return;
        };
        if !behind {
            found.unplaced |= matches!(picture, None | Some(Err(LeftOut::Tiled | LeftOut::Fitted)));
        }
        if picture.is_some() {
            self.keep(picture, found);
        }
    }

    /// Is the VML shape `n`, with the fill `fill` (`v:fill`), filled? The fill's `on` goes before the
    /// shape's `filled` (<https://www.w3.org/TR/NOTE-VML>). A shape with neither is as its type says, and
    /// the type of pictures, which isn't filled, can be missing.
    fn is_filled(&self, n: &El, fill: &El) -> bool {
        if let Some(filled) = fill.attr("on").or_else(|| n.attr("filled")) {
            return !off(Some(filled));
        }
        let kind = n.attr("type").unwrap_or_default().trim_start_matches('#');
        self.filled.get(kind).copied().unwrap_or(kind != "_x0000_t75")
    }

    /// The picture of a `pic:pic`, or an `a:pic` of a locked canvas, in `space`.
    fn drawing(&mut self, pic: &El, space: Space) -> Option<std::result::Result<usize, LeftOut>> {
        let part = |name: &str| pic.elements().find(|c| c.local() == name);
        let Some(fill) = part("blipFill") else { return Some(Err(LeftOut::Unreadable)) };
        let (sides, size) = sides(part("spPr").and_then(|p| get(p, "a:xfrm")), space);
        let crop = offsets(get(fill, "a:srcRect"));
        self.blip(fill, Ok(Picture { art: 0, size, crop, turn: sides.turn, flip: sides.flip, opacity: 1.0 }))
    }

    /// The picture that `shown` makes of the image of `fill` (`a:blipFill`), at the image's opacity, or
    /// why it is left out.
    fn blip(&mut self, fill: &El, shown: Shown) -> Option<std::result::Result<usize, LeftOut>> {
        let mut left_out = None;
        for blip in blips(fill) {
            match self.image(&blip, shown) {
                Some(Err(why)) => left_out = left_out.or(Some(why)),
                // It is placed, or all of it is cropped away.
                found => return found,
            }
        }
        unless_cropped(shown, left_out.unwrap_or(LeftOut::Unreadable))
    }

    /// The picture that `shown` makes of the image `blip`, or why it is left out.
    fn image(&mut self, blip: &Blip, shown: Shown) -> Option<std::result::Result<usize, LeftOut>> {
        let shown = shown.map(|picture| Picture { opacity: blip.opacity, ..picture });
        match blip.embed {
            Some(id) => self.shown(id, shown),
            None => unless_cropped(shown, LeftOut::Linked),
        }
    }

    /// The picture that `shown` makes of the image of `fill`, whose part's relationships are those being
    /// read, or why it is left out: what [`Self::blip`] gives, without going through the images that no
    /// shape can have for each shape again.
    fn theme_picture(&mut self, fill: &mut ThemeFill, shown: Shown) -> Option<std::result::Result<usize, LeftOut>> {
        let Some(first) = fill.blips.first() else { return unless_cropped(shown, LeftOut::Unreadable) };
        let picture = match shown {
            Ok(picture) if self.count < self.limits.pictures => picture,
            // None of the images is placed, and the first one tells why.
            _ => return self.image(first, shown),
        };
        if !fill.read.is_empty() {
            let picture = fitted(picture)?;
            let alike = |p: &Picture| Picture { art: p.art, opacity: p.opacity, ..picture } == *p;
            let place = |p: &Picture| fill.read.get(&(p.art, p.opacity.to_bits())).filter(|_| alike(p)).copied();
            let shared = self.found.pictures.iter().enumerate().filter_map(|(i, p)| Some((place(p)?, i)));
            // Of several, the picture of the first image.
            if let Some((_, same)) = shared.min() {
                return Some(Ok(same));
            }
        }
        while let Some(blip) = fill.blips.get(fill.passed) {
            #[cfg(test)]
            BLIPS_SEEN.with(|seen| seen.set(seen.get() + 1));
            match self.image(blip, shown) {
                Some(Err(why)) => {
                    fill.why.get_or_insert(why);
                    if let Some(Ok(art)) = blip.embed.and_then(|id| self.targets.get(id)?.art) {
                        fill.read.entry((art, blip.opacity.to_bits())).or_insert(fill.passed);
                    }
                    fill.passed += 1;
                }
                found => return found,
            }
        }
        Some(Err(fill.why.unwrap_or(LeftOut::Unreadable)))
    }

    /// The picture `data` (`v:imagedata`) of the VML shape `shape` in `space`.
    fn vml(&mut self, shape: &El, data: &El, space: Space) -> Option<std::result::Result<usize, LeftOut>> {
        let (turn, flip) = vml_orientation(shape);
        let sides = space.turned(turn, flip);
        let crop = ["cropleft", "croptop", "cropright", "cropbottom"].map(|name| data.attr(name).and_then(vml_fraction).unwrap_or_default());
        self.vml_image(data, Ok(Picture { art: 0, size: vml_size(shape, sides.scale), crop, turn: sides.turn, flip: sides.flip, opacity: 1.0 }))
    }

    /// The picture that `shown` makes of the image that `data` (`v:imagedata` or `v:fill`) names, or
    /// why it is left out.
    fn vml_image(&mut self, data: &El, shown: Shown) -> Option<std::result::Result<usize, LeftOut>> {
        match data.attr("r:id").filter(|id| !id.is_empty()) {
            Some(id) => self.shown(id, shown),
            None if data.attr("r:href").or_else(|| data.attr("src")).is_some() => unless_cropped(shown, LeftOut::Linked),
            None => unless_cropped(shown, LeftOut::Unreadable),
        }
    }

    /// The picture that `shown` makes of the relationship `id`, or why it is left out: a file outside
    /// the package is linked however it is shown, and a part that isn't placed isn't read.
    fn shown(&mut self, id: &str, shown: Shown) -> Option<std::result::Result<usize, LeftOut>> {
        match shown {
            Ok(picture) => self.picture(id, picture),
            Err(_) if self.targets.get(id).is_some_and(|target| target.part.is_none()) => Some(Err(LeftOut::Linked)),
            Err(why) => Some(Err(why)),
        }
    }

    /// `picture` with the art of the relationship `id`. None: all of it is cropped away.
    fn picture(&mut self, id: &str, picture: Picture) -> Option<std::result::Result<usize, LeftOut>> {
        self.show(picture, |d| d.art(id))
    }

    /// Are as many pictures placed as may be?
    pub(crate) fn is_full(&self) -> bool {
        self.count >= self.limits.pictures
    }

    /// `picture` with the art whose number `art` gives. None: all of it is cropped away.
    pub(crate) fn show(
        &mut self,
        picture: Picture,
        art: impl FnOnce(&mut Self) -> std::result::Result<usize, LeftOut>,
    ) -> Option<std::result::Result<usize, LeftOut>> {
        let mut picture = fitted(picture)?;
        if self.is_full() {
            return Some(Err(LeftOut::Limit));
        }
        picture.art = match art(self) {
            Ok(art) => art,
            Err(why) => return Some(Err(why)),
        };
        if let Some(same) = self.found.pictures.iter().position(|p| *p == picture) {
            return Some(Ok(same));
        }
        // Each different picture of the same art has a copy of it.
        let cost = self.found.art.get(picture.art).map_or(0, |art| art.copy);
        if self.found.pictures.iter().any(|p| p.art == picture.art)
            && let Err(why) = self.spend(cost)
        {
            return Some(Err(why));
        }
        self.found.pictures.push(picture);
        Some(Ok(self.found.pictures.len() - 1))
    }

    /// The number of the art of the relationship `id`, read the first time it is asked for.
    fn art(&mut self, id: &str) -> std::result::Result<usize, LeftOut> {
        let Some(target) = self.targets.get(id) else { return Err(LeftOut::Unreadable) };
        if let Some(art) = target.art {
            return art;
        }
        let Some(name) = self.target(id) else { return Err(LeftOut::Linked) };
        // The package finds a part in any ASCII case.
        let key = name.to_ascii_lowercase();
        let art = match self.parts.get(&key) {
            Some(art) => *art,
            None if self.parts.len() >= self.limits.pictures => Err(LeftOut::Limit),
            None => {
                let art = self.load(&name).map(|source| self.add_art(source));
                self.parts.insert(key, art);
                art
            }
        };
        if let Some(target) = self.targets.get_mut(id) {
            target.art = Some(art);
        }
        art
    }

    /// The number of the art `source`, which pictures can now show.
    pub(crate) fn add_art(&mut self, source: Source) -> usize {
        self.found.art.push(source);
        self.found.art.len() - 1
    }

    /// Takes `bytes` of the limit on all pictures. They need free memory past the limit of one chunk.
    pub(crate) fn spend(&mut self, bytes: u64) -> std::result::Result<(), LeftOut> {
        self.spend_bytes(bytes, false)
    }

    /// Takes `bytes` of the total, checking memory once if either first chunk is exceeded.
    fn spend_bytes(&mut self, bytes: u64, large_file: bool) -> std::result::Result<(), LeftOut> {
        let spent = self.spent.saturating_add(bytes);
        if spent > self.limits.bytes {
            return Err(LeftOut::Limit);
        }
        if large_file || spent > MAX_RASTER_ALLOC {
            need_memory(bytes).map_err(|_| LeftOut::Memory)?;
        }
        self.spent = spent;
        Ok(())
    }

    /// Takes the `bytes` that a picture's file unpacks to of the limits on one file and on all pictures.
    pub(crate) fn spend_file(&mut self, bytes: usize) -> std::result::Result<(), LeftOut> {
        if bytes > self.limits.picture {
            return Err(LeftOut::Limit);
        }
        self.spend_bytes(bytes as u64, bytes > MAX_PICTURE)
    }

    /// Gives back `bytes` taken for the pixels of an image that proved damaged, or for compressed
    /// data that is left out, so that it doesn't keep out the pictures after it. No more than the
    /// limit is given back in all, which bounds what is decoded and unpacked to twice the limit.
    pub(crate) fn give_back(&mut self, bytes: u64) {
        let given_back = self.given_back.saturating_add(bytes);
        if given_back <= self.limits.bytes {
            self.given_back = given_back;
            self.spent = self.spent.saturating_sub(bytes);
        }
    }

    /// The picture in the part `name`.
    fn load(&mut self, name: &str) -> std::result::Result<Source, LeftOut> {
        // The document isn't placed once Cancel is pressed.
        cancel::check().map_err(|_| LeftOut::Unreadable)?;
        let Some(zip) = self.package else { return Err(LeftOut::Unreadable) };
        let size = zip.size(name).ok_or(LeftOut::Unreadable)?;
        self.spend_file(size)?;
        // A part that unpacks to more than the size it gives is damaged, and isn't unpacked further.
        let bytes = zip.read(name, size).ok().flatten().ok_or(LeftOut::Unreadable)?;
        self.read_file(name, &bytes)
    }

    /// The picture in the file `name` that holds `bytes`, already taken of the limits
    /// ([`Self::spend_file`]).
    pub(crate) fn read_file(&mut self, name: &str, bytes: &[u8]) -> std::result::Result<Source, LeftOut> {
        // The placed picture's name, kept as short as a font's.
        let file = font_name(&file_name(name));
        let Some(readers) = self.readers else { return Err(LeftOut::Unreadable) };
        // `is_svgz` looks for the signature of gzip data, whatever it holds.
        if vectorcraft_svg::is_svgz(bytes) {
            let bytes = self.unpacked(bytes)?;
            let format = (readers.detect)(&bytes).filter(|f| matches!(f.id, "emf" | "wmf")).ok_or(LeftOut::Format);
            let read = format.and_then(|format| self.metafile(file, format, &bytes, readers));
            if read.is_err() {
                self.give_back(bytes.len() as u64);
            }
            return read;
        }
        // The bytes alone tell the format: a file's name can say anything.
        let format = (readers.detect)(bytes).ok_or(LeftOut::Format)?;
        if matches!(format.id, "emf" | "wmf" | "pict") {
            return self.metafile(file, format, bytes, readers);
        }
        let kind = craft_image_codecs::detect(bytes).filter(|_| format.raster).ok_or(LeftOut::Format)?;
        let (w, h, px) = vectorcraft_doc::decode::decoded_layout(bytes, kind).ok_or(LeftOut::Unreadable)?;
        // The renderers draw every image as RGBA.
        let pixels = u64::from(w).saturating_mul(u64::from(h)).saturating_mul(px.max(4));
        self.spend(pixels)?;
        let read = raster_image(bytes).and_then(|mut img| {
            img.blob = readable(img.blob, kept_unread(bytes), false)?;
            Ok(img)
        });
        let Ok(img) = read else {
            self.give_back(pixels);
            return Err(LeftOut::Unreadable);
        };
        let (sx, sy) = pt_per_px(img.ppi);
        let natural = Rect::new(0.0, 0.0, f64::from(img.width) * sx, f64::from(img.height) * sy);
        let clip = img.clip.clone().map(|(path, _)| path);
        // Each copy of the art has the file's clipping path.
        let copy = clip.as_ref().map_or(0, |path| (path.anchor_count() as u64).saturating_mul(size_of::<Anchor>() as u64));
        // The orientations `raster_image` applies.
        let orientation =
            matches!(format.id, "png" | "jpg" | "gif" | "webp" | "tiff").then(|| vectorcraft_doc::cmyk::exif_orientation(bytes)).flatten();
        let stored = orientation.map_or(Affine::IDENTITY, |o| unturned(o.to_exif(), natural.width(), natural.height()));
        source(file, format, Art::Image(img, clip), natural, stored, copy)
    }

    /// The metafile in the gzip data `packed`. The bytes unpacked count towards the limit on all
    /// pictures.
    fn unpacked(&mut self, packed: &[u8]) -> std::result::Result<Vec<u8>, LeftOut> {
        if let Some(why) = self.no_metafiles.or(self.no_gzip.then_some(LeftOut::Limit)) {
            return Err(why);
        }
        let left = self.limits.bytes.saturating_sub(self.spent);
        let unchecked = MAX_RASTER_ALLOC.saturating_sub(self.spent).min(MAX_PICTURE as u64);
        let (bytes, why) = unpack(packed, left.min(self.limits.picture as u64) as usize, unchecked as usize);
        let size = bytes.len() as u64;
        if why == Some(LeftOut::Limit) && size == left {
            // What gzip data unpacks to is known only once it is unpacked, so none is after this.
            self.no_gzip = true;
            return Err(LeftOut::Limit);
        }
        self.spent += size;
        if let Some(why) = why {
            self.give_back(size);
            return Err(why);
        }
        Ok(bytes)
    }

    /// The EMF, WMF or PICT picture `bytes` as vector art, clipped to its frame.
    fn metafile(&mut self, name: String, format: &'static Format, bytes: &[u8], readers: Readers) -> std::result::Result<Source, LeftOut> {
        if let Some(why) = self.no_metafiles {
            return Err(why);
        }
        let Metafile { src, nodes, frame, copy: art, warnings } = (readers.metafile)(format, bytes)?;
        let pixels = src.images.values().fold(0_u64, |sum, blob| {
            let (w, h) = vectorcraft_doc::header_size(&blob.bytes).unwrap_or_default();
            sum.saturating_add(u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4))
        });
        if let Err(why) = self.spend(art.saturating_add(pixels)) {
            // What a metafile draws is known only once it is read, so none is read after this one.
            self.no_metafiles = Some(why);
            return Err(why);
        }
        for note in warnings {
            let note = format!("{name}: {note}");
            if self.notes.len() < MAX_NOTES && !self.notes.contains(&note) {
                self.notes.push(note);
            }
        }
        source(name, format, Art::Vector { src, nodes, clip: frame }, frame, Affine::IDENTITY, art)
    }

    /// What was left out, and the notes on the pictures' own files.
    pub(crate) fn warnings(&self) -> impl Iterator<Item = String> {
        let limits = self.limits;
        let bullets = self
            .bullet_unplaced
            .map(|why| format!("picture bullets in the Word document were placed as characters: the first of them is {}", why.reason(limits)));
        let left_out = self.left_out.into_iter().zip(LeftOut::ALL).filter(|&(n, _)| n > 0).map(move |(n, why)| {
            let (pictures, were) = if n == 1 { ("picture", "was") } else { ("pictures", "were") };
            format!("{n} {pictures} in the Word document {were} left out: {}", why.reason(limits))
        });
        bullets.into_iter().chain(left_out).chain(self.notes.clone())
    }
}

/// The frame of a `w:drawing` that is shown: of several, Word shows the last one ([MS-OI29500] §2.1, on
/// Part 1 §17.3.3.9).
fn shown_frame(drawing: &El) -> Option<&El> {
    drawing.elements().filter(|c| matches!(c.name.as_str(), "wp:inline" | "wp:anchor")).last()
}

/// What the frame of a `w:drawing` holds.
fn graphic(frame: &El) -> Option<&El> {
    get(frame, "a:graphic").and_then(|g| get(g, "a:graphicData"))
}

/// Does the theme or the numbering part `doc` hold pictures that the text of other parts shows: those
/// that fill shapes, or picture bullets?
pub(super) fn shown_in_other_parts(doc: &El) -> bool {
    doc.descendants().any(|n| n.name == "a:blipFill" || local(n) == Some("numPicBullet"))
}

/// Can a picture in `body` decide whether a text box ([`Drawings::first`]), or a reference to a note or
/// a field character ([`super::alternate`]), is read? One in a form can when the text box, reference or
/// field character is in a later form and no form up to the picture's is sure to have one: the text
/// boxes of the first form that has any are placed whatever its pictures are, and a form with a
/// reference or a field character is taken whatever they are. One in another element of that form, such
/// as alternate content, isn't sure to be read. A picture that fills a shape decides on these two, but
/// not on a text box ([`Found::settles_boxes`]), unless something other than drawings is next to it.
/// What a text box holds is in drawings of its own. The forms of a run that are never taken decide on
/// nothing; those in a drawing are all read.
pub(super) fn decide_references(body: &El) -> bool {
    #[derive(Clone, Copy, Default)]
    struct Holds {
        /// A picture that isn't a fill.
        picture: bool,
        fill: bool,
        /// A text box with WordprocessingML text.
        text_box: bool,
        /// A reference to a note or a field character, in a run of the text.
        reference: bool,
        /// One of these last two is sure to be read where the element is.
        settled: bool,
    }
    /// What `n`, which is in a drawing or not (`drawing`), holds; None: a picture in it decides on such
    /// a text box, reference or field character.
    fn held(n: &El, drawing: bool) -> Option<Holds> {
        // What a text box holds is text again.
        let drawing = n.name != "w:txbxContent" && (drawing || matches!(n.name.as_str(), "w:drawing" | "w:pict" | "w:object"));
        let alternate = n.name == "mc:AlternateContent";
        // Only what [`Drawings::shape`] reads of a drawing counts.
        let read = match n.name.as_str() {
            "v:shapetype" => return Some(Holds::default()),
            "w:drawing" => shown_frame(n).and_then(graphic),
            _ => Some(n),
        };
        let mut all = Holds {
            picture: matches!(n.name.as_str(), "pic:pic" | "a:pic" | "v:imagedata"),
            // The theme's fill can be a picture.
            fill: matches!(n.name.as_str(), "a:blipFill" | "v:fill" | "a:fillRef"),
            ..Holds::default()
        };
        for c in read.into_iter().flat_map(El::elements) {
            if alternate && !drawing && !super::alternate::can_be_taken(c) {
                continue;
            }
            let next = held(c, drawing)?;
            // The forms are the children, in their order.
            // A form with something other than drawings isn't one of the shape's.
            let shares = || drawing || !super::alternate::is_content(c);
            let decides = ((all.picture || all.fill) && next.reference) || (next.text_box && (all.picture || (all.fill && !shares())));
            if alternate && !all.settled && decides {
                return None;
            }
            all = Holds {
                picture: all.picture || next.picture,
                fill: all.fill || next.fill,
                text_box: all.text_box || next.text_box,
                reference: all.reference || next.reference,
                settled: all.settled || next.settled,
            };
        }
        match n.name.as_str() {
            "w:txbxContent" => Some(Holds { text_box: true, settled: true, ..Holds::default() }),
            "w:footnoteReference" | "w:endnoteReference" | "w:fldChar" => Some(Holds { reference: true, settled: true, ..Holds::default() }),
            // Its forms aren't in the order of its children.
            "w:object" if all.picture && all.text_box => None,
            // The forms of a drawing are all read, unless they are hidden, and so is what a form of a run holds itself.
            _ if drawing && !hidden(n) && !shown_frame(n).is_some_and(hidden) => Some(all),
            "mc:Choice" | "mc:Fallback" if !drawing => Some(all),
            // Another form can be the one taken, and an element that isn't read can hold others.
            _ => Some(Holds { settled: false, ..all }),
        }
    }
    held(body, false).is_none()
}

/// The images of `fill` (`a:blipFill`) that name a file. They can be in alternate content too.
fn blips(fill: &El) -> impl Iterator<Item = Blip<'_>> {
    let forms = fill.elements().filter(|c| c.name == "mc:AlternateContent").flat_map(El::elements).flat_map(El::elements);
    fill.elements().chain(forms).filter(|c| c.name == "a:blip").filter_map(Blip::of)
}

/// The theme's picture that the style of the shape `n` fills it with, of the theme's fills and its
/// background fills in `lists`: an index from 1 on is one of the first, an index from 1001 on one of the
/// second, and 0 and 1000 are no fill.
///
/// <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.fillreference>
fn theme_fill<'l, 'a>(lists: &'l mut [Vec<Option<ThemeFill<'a>>>; 2], n: &El) -> Option<&'l mut ThemeFill<'a>> {
    let style = n.elements().find(|c| c.local() == "style")?;
    let index = get(style, "a:fillRef")?.attr("idx")?.trim().parse::<usize>().ok()?;
    let [fills, backgrounds] = lists;
    let (list, index) = if index > 1000 { (backgrounds, index - 1000) } else { (fills, index) };
    list.get_mut(index.checked_sub(1)?)?.as_mut()
}

/// Do the shape properties, or the properties of a shape's text, `props` say how it is filled?
pub(super) fn has_fill(props: &El) -> bool {
    props.elements().any(|c| matches!(c.name.as_str(), "a:noFill" | "a:solidFill" | "a:gradFill" | "a:blipFill" | "a:pattFill" | "a:grpFill"))
}

/// The bytes unpacked of the EMF or WMF file in the gzip data `packed`, and why the file can't be
/// used, if it can't. It is unpacked no further than its first [`HEAD`] bytes when they are not a
/// metafile's. A byte past `most` is read only to tell whether the file is too large. The buffer
/// needs free memory to grow past `unchecked` bytes.
///
/// Gzip data can hold several files, one after the other (RFC 1952 §2.2): data with a second one is
/// refused, since the first would be part of a picture. Other bytes after the file are ignored.
fn unpack(packed: &[u8], most: usize, unchecked: usize) -> (Vec<u8>, Option<LeftOut>) {
    let mut gzip = GzDecoder::new(packed);
    let mut bytes = vec![];
    if let Err(why) = inflate_to(&mut gzip, &mut bytes, (HEAD as usize).min(most), unchecked) {
        return (bytes, Some(why));
    }
    if vectorcraft_metafile::sniff(&bytes).is_none() {
        let why = match gzip.read(&mut [0]) {
            Ok(1) if bytes.len() == most => LeftOut::Limit,
            Err(_) if bytes.len() == most => LeftOut::Unreadable,
            _ => LeftOut::Format,
        };
        return (bytes, Some(why));
    }
    if let Err(why) = inflate_to(&mut gzip, &mut bytes, most, unchecked) {
        return (bytes, Some(why));
    }
    let why = match gzip.read(&mut [0]) {
        Ok(0) if !vectorcraft_svg::is_svgz(gzip.get_ref()) => None,
        Ok(1) => Some(LeftOut::Limit),
        _ => Some(LeftOut::Unreadable),
    };
    (bytes, why)
}

/// Appends up to `end` bytes of gzip output, checking before the buffer grows past `unchecked`.
fn inflate_to(gzip: &mut impl Read, bytes: &mut Vec<u8>, end: usize, unchecked: usize) -> std::result::Result<(), LeftOut> {
    let mut chunk = [0; 8 << 10];
    while bytes.len() < end {
        let stop = if bytes.len() < unchecked { end.min(unchecked) } else { end };
        let count = (stop - bytes.len()).min(chunk.len());
        let read = gzip.read(&mut chunk[..count]).map_err(|_| LeftOut::Unreadable)?;
        if read == 0 {
            break;
        }
        let needed = bytes.len() + read;
        if needed > bytes.capacity() {
            let capacity = bytes.capacity().saturating_mul(2).max(needed).min(stop);
            let capacity = if capacity > unchecked && need_memory(capacity as u64).is_err() {
                need_memory(needed as u64).map_err(|_| LeftOut::Memory)?;
                needed
            } else {
                capacity
            };
            bytes.try_reserve_exact(capacity - bytes.len()).map_err(|_| LeftOut::Memory)?;
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    Ok(())
}

/// The art of the file `name`, whose natural box is `natural`.
fn source(name: String, format: &'static Format, art: Art, natural: Rect, stored: Affine, copy: u64) -> std::result::Result<Source, LeftOut> {
    if ![natural.width(), natural.height()].iter().all(|v| v.is_finite() && *v > 0.0) {
        return Err(LeftOut::Unreadable);
    }
    Ok(Source { loaded: Loaded { name, format, art, natural }, stored, copy })
}

/// Is the drawing or shape `n` hidden: by its properties (`wp:docPr`, or the `cNvPr` of a DrawingML
/// shape), or by the style of a VML shape?
fn hidden(n: &El) -> bool {
    let props = |n: &El| n.elements().any(|c| matches!(c.local(), "docPr" | "cNvPr") && on(c, "hidden"));
    // A `wps:wsp` holds its `cNvPr` itself, and other shapes, pictures and groups in an `nvSpPr` or
    // the like.
    let held = |n: &El| n.elements().any(|c| c.local().starts_with("nv") && props(c));
    props(n) || held(n) || css(n, "visibility").is_some_and(|v| v.eq_ignore_ascii_case("hidden"))
}

/// The space of what is in `n`, a DrawingML group in `space`, or another element, which has no
/// size, turn or flip of its own for what is in it.
fn drawing_group(n: &El, space: Space) -> Space {
    let outer = space.extent;
    let space = Space { extent: None, ..space };
    let Some(props) = n.elements().find(|c| c.local() == "grpSpPr") else { return space };
    // The group's own fill, or the one it takes from the group around it.
    let group_fill = get(props, "a:blipFill").is_some() || (space.group_fill && get(props, "a:grpFill").is_some());
    let space = Space { group_fill, ..space };
    let Some(xfrm) = get(props, "a:xfrm") else { return space };
    let (turn, flip) = orientation(xfrm);
    let space = space.turned(turn, flip);
    let size = get(xfrm, "a:ext").and_then(extent).or(outer);
    let units = get(xfrm, "a:chExt").and_then(extent);
    let Some(((w, h), (across, down))) = size.zip(units) else { return space };
    Space { scale: (space.scale.0 * w / across, space.scale.1 * h / down), ..space }
}

/// The space of what is in the VML group `n`, which is in `space`.
fn vml_group(n: &El, space: Space) -> Space {
    let (turn, flip) = vml_orientation(n);
    let space = space.turned(turn, flip);
    // Without a size the group gives its shapes none, and its pictures have their natural size.
    let (w, h) = vml_size(n, space.scale).unwrap_or_default();
    let mut units = n.attr("coordsize").unwrap_or_default().split(',').map(|v| v.trim().parse::<f64>().ok().filter(|v| *v > 0.0));
    let mut unit = || units.next().flatten().unwrap_or(1000.0);
    Space { scale: (w / unit(), h / unit()), ..space }
}

/// The clockwise turn, in degrees, and the flips of an `a:xfrm`.
fn orientation(xfrm: &El) -> (f64, (bool, bool)) {
    (number(xfrm, "rot").unwrap_or_default() / 60_000.0, (on(xfrm, "flipH"), on(xfrm, "flipV")))
}

/// The clockwise turn, in degrees, and the flips of a VML shape or group.
fn vml_orientation(n: &El) -> (f64, (bool, bool)) {
    let turn = css(n, "rotation").and_then(|v| match v.strip_suffix("fd") {
        Some(v) => v.trim().parse::<f64>().ok().map(|v| v / 65_536.0),
        None => v.parse().ok(),
    });
    let flip = css(n, "flip").unwrap_or_default();
    (turn.filter(|v| v.is_finite()).unwrap_or_default(), (flip.contains(['x', 'X']), flip.contains(['y', 'Y'])))
}

/// The width and height of a VML shape or group in points, where numbers without a unit are in
/// units of `scale` points.
fn vml_size(n: &El, scale: (f64, f64)) -> Option<(f64, f64)> {
    let side = |name: &str, unit: f64| css(n, name).and_then(|v| vml_length(v, unit));
    side("width", scale.0).zip(side("height", scale.1)).filter(usable)
}

/// The property `name` of the style of the VML element `n`.
fn css<'e>(n: &'e El, name: &str) -> Option<&'e str> {
    let style = n.attr("style")?;
    style.split(';').filter_map(|p| p.split_once(':')).find_map(|(k, v)| k.trim().eq_ignore_ascii_case(name).then_some(v.trim()))
}

/// Can something be drawn at this size?
fn usable(&(w, h): &(f64, f64)) -> bool {
    [w, h].iter().all(|v| v.is_finite() && *v > 0.0)
}

/// The crop of a picture, as the fractions of its image cut from the left, top, right and bottom.
/// None: it is cropped away, which is a crop that leaves less than a thousandth of the image's width
/// or height.
fn kept_crop(crop: [f64; 4]) -> Option<[f64; 4]> {
    // Of a crop past ten times the picture's size, that much is kept.
    let crop = crop.map(|v| v.clamp(-10.0, 1.0));
    let [l, t, r, b] = crop;
    ((1.0 - l - r).min(1.0 - t - b) >= 1e-3).then_some(crop)
}

/// `picture` with its crop and its size within their limits. None: all of it is cropped away.
fn fitted(picture: Picture) -> Option<Picture> {
    let size = picture.size.map(|(w, h)| {
        let k = (MAX_SIDE / w.max(h)).min(1.0);
        ((w * k).max(0.01), (h * k).max(0.01))
    });
    Some(Picture { crop: kept_crop(picture.crop)?, size, ..picture })
}

/// The picture `shown` that has no image to place, which is left out because of `why`. None: it is
/// cropped away ([`kept_crop`]).
pub(crate) fn unless_cropped(shown: Shown, why: LeftOut) -> Option<std::result::Result<usize, LeftOut>> {
    if let Ok(picture) = shown {
        kept_crop(picture.crop)?;
    }
    Some(Err(why))
}

/// The space of the sides of a DrawingML shape in `space` with the transform `xfrm`, and its size.
fn sides(xfrm: Option<&El>, space: Space) -> (Space, Option<(f64, f64)>) {
    let (turn, flip) = xfrm.map(orientation).unwrap_or_default();
    let sides = space.turned(turn, flip);
    // The extent of a turned shape can be that of the box around it.
    let mut sizes = [space.extent, xfrm.and_then(|x| get(x, "a:ext")).and_then(extent).and_then(|size| sides.scaled(size))];
    if turn % 360.0 != 0.0 {
        sizes.reverse();
    }
    (sides, sizes[0].or(sizes[1]))
}

/// The left, top, right and bottom of the rectangle `rect` (`a:srcRect` or `a:fillRect`), as
/// fractions from the sides of what it is in.
fn offsets(rect: Option<&El>) -> [f64; 4] {
    ["l", "t", "r", "b"].map(|side| rect.and_then(|r| r.attr(side)).and_then(percentage).unwrap_or_default())
}

/// How an `a:blipFill` shows its image in the shapes it fills. A fill that is neither stretched nor tiled
/// is stretched, as a picture's is.
#[derive(Clone, Copy)]
struct Stretch {
    /// The crop of the image. None: all of it is cropped away.
    source: Option<[f64; 4]>,
    tiled: bool,
    /// The part of the shape that the image covers.
    rect: [f64; 4],
    /// It turns with its shape, as a fill does unless it says otherwise.
    turns: bool,
}

impl Stretch {
    fn of(fill: &El) -> Self {
        Self {
            source: kept_crop(offsets(get(fill, "a:srcRect"))),
            tiled: get(fill, "a:tile").is_some(),
            rect: offsets(get(fill, "a:stretch").and_then(|s| get(s, "a:fillRect"))).map(|v| v.clamp(-1e6, 1e6)),
            turns: !off(fill.attr("rotWithShape")),
        }
    }

    /// How the image is shown in a shape `size` large whose sides are in `sides`. None: all of the image
    /// is cropped away, or it covers less than a thousandth of the shape.
    fn shown(self, sides: Space, size: Option<(f64, f64)>) -> Option<Shown> {
        let (source, rect) = (self.source?, self.rect);
        if self.tiled {
            return Some(Err(LeftOut::Tiled));
        }
        let covered = |start: f64, end: f64| Some(1.0 - start - end).filter(|v| *v >= 1e-3);
        // Along a width or height: the part of the shape the image covers, and what the shape's sides cut
        // from the image besides its crop.
        let along = |start: usize, end: usize| {
            let scale = covered(source[start], source[end])? / covered(rect[start], rect[end])?;
            let part = covered(rect[start].max(0.0), rect[end].max(0.0))?;
            Some((part, [start, end].map(|side| source[side] - rect[side].min(0.0) * scale)))
        };
        let ((across, [l, r]), (down, [t, b])) = (along(0, 2)?, along(1, 3)?);
        let turned = sides.upright() || self.turns;
        // A shape that shows less than a thousandth of the image isn't placed either.
        let crop = kept_crop([l, t, r, b]).filter(|_| turned);
        let Some(((w, h), crop)) = size.zip(crop) else { return Some(Err(LeftOut::Fitted)) };
        Some(Ok(Picture { art: 0, size: Some((w * across, h * down)), crop, turn: sides.turn, flip: sides.flip, opacity: 1.0 }))
    }
}

/// Whether the shapes of each VML shape type in `doc` that says so are filled, by the type's id. Of two
/// types with one id, the first that says so is read.
fn filled_types(doc: &El) -> HashMap<String, bool> {
    let mut types = HashMap::new();
    for n in doc.descendants().filter(|n| n.name == "v:shapetype") {
        if let (Some(id), Some(filled)) = (n.attr("id"), n.attr("filled")) {
            types.entry(id.to_string()).or_insert(!off(Some(filled)));
        }
    }
    types
}

/// How `fill` (`v:fill`) shows its image in the VML shape `shape`, which is filled, in `space`. None:
/// the fill isn't an image.
///
/// The types of a fill: <https://learn.microsoft.com/en-us/windows/win32/vml/type-attribute--fill--vml>.
fn vml_filled(shape: &El, fill: &El, space: Space) -> Option<Shown> {
    let kind = fill.attr("type").map(str::trim)?;
    if kind.eq_ignore_ascii_case("tile") {
        return Some(Err(LeftOut::Tiled));
    }
    if !kind.eq_ignore_ascii_case("frame") {
        return None;
    }
    let (turn, flip) = vml_orientation(shape);
    let sides = space.turned(turn, flip);
    // An image with a size or place of its own, or that keeps its proportions, isn't stretched.
    let unset = |name: &str| fill.attr(name).is_none_or(|v| v.split(',').all(|v| v.trim().is_empty() || vml_length(v, 1.0) == Some(0.0)));
    let whole = ["size", "origin", "position"].into_iter().all(unset)
        && fill.attr("aspect").is_none_or(|v| v.trim().eq_ignore_ascii_case("ignore"))
        && !off(fill.attr("alignshape"));
    // The image turns with the shape only when the fill says so.
    let turned = sides.upright() || fill.attr("rotate").is_some_and(|v| !off(Some(v)));
    let size = vml_size(shape, sides.scale).filter(|_| whole && turned);
    // The shape's own opacity is that of a fill that has none.
    let opacity = opacity([fill, shape].into_iter().find_map(|n| n.attr("opacity").and_then(vml_fraction)));
    let picture = |size| Picture { art: 0, size: Some(size), crop: [0.0; 4], turn: sides.turn, flip: sides.flip, opacity };
    Some(size.map(picture).ok_or(LeftOut::Fitted))
}

/// The opacity of the image `blip` (`a:blip`): the product of its fixed alphas (`a:alphaModFix`), each
/// 100% when it gives no amount.
///
/// <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.alphamodulationfixed>
fn fixed_alpha(blip: &El) -> f32 {
    blip.elements().filter(|c| c.name == "a:alphaModFix").map(|c| opacity(c.attr("amt").and_then(percentage))).product()
}

/// The opacity `v`, from 0 to 1. None: a picture that doesn't give one, which is opaque.
fn opacity(v: Option<f64>) -> f32 {
    v.map_or(1.0, |v| v.clamp(0.0, 1.0) as f32)
}

/// Is a DrawingML or VML attribute that can be on or off there, and off?
pub(super) fn off(v: Option<&str>) -> bool {
    v.is_some_and(|v| ["f", "false", "0", "off"].iter().any(|off| v.trim().eq_ignore_ascii_case(off)))
}

/// Is `n`'s DrawingML attribute `name` on?
fn on(n: &El, name: &str) -> bool {
    n.attr(name).is_some_and(|v| matches!(v, "1" | "true" | "on"))
}

/// Takes an image `w` by `h`, seen as its EXIF `orientation` says, back to how it is stored.
fn unturned(orientation: u8, w: f64, h: f64) -> Affine {
    Affine::new(match orientation {
        2 => [-1.0, 0.0, 0.0, 1.0, w, 0.0],
        3 => [-1.0, 0.0, 0.0, -1.0, w, h],
        4 => [1.0, 0.0, 0.0, -1.0, 0.0, h],
        5 => [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        6 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
        7 => [0.0, -1.0, -1.0, 0.0, h, w],
        8 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
        _ => return Affine::IDENTITY,
    })
}

/// The relationships of the part `source` by id.
fn targets(zip: &Archive, source: &str, cmd: &str) -> Result<HashMap<String, Target>> {
    let (_, rels) = rels_part(source);
    let mut targets = HashMap::new();
    if let Some(xml) = sized_part(zip, &rels, cmd)? {
        for n in parse(&xml, &rels, cmd)?.elements().filter(|n| n.local() == "Relationship") {
            if let (Some(id), Some(target)) = (n.attr("Id"), n.attr("Target")) {
                let part = (n.attr("TargetMode") != Some("External")).then(|| target.to_string());
                targets.entry(id.to_string()).or_insert(Target { part, art: None });
            }
        }
    }
    Ok(targets)
}

/// `n`'s first child element named `name`, prefix included.
pub(super) fn get<'e>(n: &'e El, name: &str) -> Option<&'e El> {
    n.elements().find(|c| c.name == name)
}

/// The finite number in `n`'s attribute `name`.
pub(super) fn number(n: &El, name: &str) -> Option<f64> {
    n.attr(name)?.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A length of DrawingML in points: EMUs, or a number with a unit.
pub(super) fn emu(n: &El, name: &str) -> Option<f64> {
    n.attr(name).and_then(|v| measure(v, EMU)).map(|v| v / EMU)
}

/// The width and height of a DrawingML extent in points.
fn extent(n: &El) -> Option<(f64, f64)> {
    emu(n, "cx").zip(emu(n, "cy")).filter(usable)
}

/// A percentage of DrawingML as a fraction: thousandths of a percent, or a number with `%`.
pub(super) fn percentage(v: &str) -> Option<f64> {
    let v = v.trim();
    let n = match v.strip_suffix('%') {
        Some(v) => v.trim().parse::<f64>().ok()? / 100.0,
        None => v.parse::<f64>().ok()? / 100_000.0,
    };
    n.is_finite().then_some(n)
}

/// A length of VML in points: a number of units of `unit` points, of pixels (`px`, 96 to an inch)
/// or of another unit.
fn vml_length(v: &str, unit: f64) -> Option<f64> {
    let v = v.trim();
    let (number, unit) = v.strip_suffix("px").map_or((v, unit), |px| (px.trim(), 0.75));
    number.parse::<f64>().ok().map(|n| n * unit).or_else(|| measure(v, 1.0)).filter(|v| v.is_finite())
}

/// A fraction of VML: a number, 65,536ths with `f`, or a percentage.
fn vml_fraction(v: &str) -> Option<f64> {
    let v = v.trim();
    let (n, unit) = if let Some(v) = v.strip_suffix('f') {
        (v, 65_536.0)
    } else if let Some(v) = v.strip_suffix('%') {
        (v, 100.0)
    } else {
        (v, 1.0)
    };
    n.trim().parse::<f64>().ok().map(|n| n / unit).filter(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_family = "wasm"))]
    use vectorcraft_doc::source::{SPARE_MEMORY, with_free};
    use vectorcraft_zip as zip;

    use super::super::{FileSource, import_within};
    use super::*;
    use crate::tests::{READERS, png, rectangle_file};

    /// The files of a Word document's package that holds `media` and shows the pictures of the
    /// parts `shown`, one after the other.
    fn files(media: &[(&str, &[u8])], shown: &[&str]) -> Vec<(String, Vec<u8>)> {
        let ns = |kind: &str| format!("http://schemas.openxmlformats.org/drawingml/2006/{kind}");
        let runs: String = shown
            .iter()
            .map(|part| {
                format!(
                    r#"<w:r><w:drawing><wp:inline><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="{part}"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
                )
            })
            .collect();
        let main = format!(
            r#"<w:document xmlns:w="{}" xmlns:wp="{}" xmlns:a="{}" xmlns:pic="{}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body><w:p>{runs}</w:p></w:body></w:document>"#,
            super::super::W[0],
            ns("wordprocessingDrawing"),
            ns("main"),
            ns("picture")
        );
        let rels: String = media.iter().map(|(name, _)| format!(r#"<Relationship Id="{name}" Type="image" Target="{name}"/>"#)).collect();
        let rels = format!("<Relationships>{rels}</Relationships>");
        let mut files = vec![("word/document.xml".to_string(), main.into_bytes()), ("word/_rels/document.xml.rels".to_string(), rels.into_bytes())];
        files.extend(media.iter().map(|(name, bytes)| (format!("word/{name}"), bytes.to_vec())));
        files
    }

    /// What is placed of the document `zip` within `limits`: the number of files its pictures
    /// show, the picture each character shows, and the warnings.
    fn placed(zip: &[u8], limits: Limits) -> (usize, Vec<usize>, Vec<String>) {
        let (story, warnings) = import_within(FileSource::Borrowed(zip), limits, READERS, "file.place").unwrap();
        (story.pictures.art.len(), story.pictures.shown, warnings)
    }

    /// [`placed`] of a package of [`files`].
    fn within(limits: Limits, media: &[(&str, &[u8])], shown: &[&str]) -> (usize, Vec<usize>, Vec<String>) {
        placed(&zip::store(&files(media, shown)).unwrap(), limits)
    }

    /// The relationships of a part in a folder with a long name take no copy of the name each, and
    /// name their parts in that folder.
    #[test]
    fn relationships_keep_their_targets_as_they_are_written() {
        let folder = format!("{}/", "f".repeat(1000));
        let one = |id: usize| format!(r#"<Relationship Id="{id}" Type="image" Target="a.png"/>"#);
        let rels = format!("<Relationships>{}</Relationships>", (0..100).map(one).collect::<String>());
        let zip = zip::store(&[(format!("{folder}_rels/document.xml.rels"), rels)]).unwrap();
        let zip = Archive::open(&zip, 1).unwrap();
        let mut drawings = Drawings::new(&zip, &format!("{folder}document.xml"), Limits::default(), READERS, "test").unwrap();
        let kept: usize = drawings.targets.values().map(|target| target.part.as_ref().map_or(0, String::len)).sum();
        assert_eq!((drawings.targets.len(), kept), (100, 100 * "a.png".len()));
        assert_eq!(drawings.target("99"), Some(format!("{folder}a.png")));
        drawings.enter("word/none.xml", &parse("<none/>", "word/none.xml", "test").unwrap(), "test");
        assert_eq!(drawings.target("99"), None);
    }

    #[test]
    fn pictures_past_the_most_placed_are_left_out() {
        let image = png(4, 4, [9, 9, 9]);
        let media = [("a.png", image.as_slice()), ("b.png", image.as_slice()), ("c.png", image.as_slice())];
        let limits = Limits { pictures: 2, ..Limits::default() };
        let (read, shown, warnings) = within(limits, &media, &["a.png", "a.png", "a.png", "b.png"]);
        assert_eq!((read, shown), (1, vec![0, 0]), "each time a picture is shown counts");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("2 pictures in the Word document were left out: past the limits for a Word document (at most 2 pictures"));
    }

    #[test]
    fn each_picture_of_one_drawing_counts() {
        let image = png(4, 4, [9, 9, 9]);
        let mut files = files(&[("a.png", image.as_slice())], &["a.png"; 4]);
        // The four pictures in one drawing.
        let between = "</a:graphicData></a:graphic></wp:inline></w:drawing></w:r><w:r><w:drawing><wp:inline><a:graphic><a:graphicData>";
        let main = String::from_utf8(files[0].1.clone()).unwrap();
        assert_eq!(main.matches(between).count(), 3);
        files[0].1 = main.replace(between, "").into_bytes();
        let (read, shown, warnings) = placed(&zip::store(&files).unwrap(), Limits { pictures: 3, ..Limits::default() });
        assert_eq!((read, shown), (1, vec![0, 0, 0]));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("1 picture in the Word document was left out: past the limits"), "{}", warnings[0]);
    }

    /// A picture that fills a shape counts as the others do, and shares its part and its place in the
    /// list with them. One that isn't placed as it is shown isn't read.
    #[test]
    fn pictures_that_fill_shapes_count_towards_the_limits() {
        let image = png(4, 4, [9, 9, 9]);
        let media = [("a.png", image.as_slice()), ("b.png", image.as_slice())];
        // The pictures of `shown` as the fills of shapes 20 by 20 points, with `mode` in the first.
        let filled = |shown: &[&str], mode: &str| {
            let mut files = files(&media, shown);
            let main = String::from_utf8(files[0].1.clone()).unwrap();
            assert_eq!(main.matches("<pic:pic>").count(), shown.len());
            let main = main
                .replace("<wp:inline>", r#"<wp:inline><wp:extent cx="254000" cy="254000"/>"#)
                .replace("<pic:pic><pic:blipFill>", "<s:wsp><s:spPr><a:blipFill>")
                .replacen("</pic:blipFill>", &format!("{mode}</pic:blipFill>"), 1)
                .replace("</pic:blipFill></pic:pic>", "</a:blipFill></s:spPr></s:wsp>")
                .replace("<w:document ", r#"<w:document xmlns:s="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" "#);
            files[0].1 = main.into_bytes();
            zip::store(&files).unwrap()
        };
        let limits = |pictures: usize| Limits { pictures, ..Limits::default() };
        assert_eq!(placed(&filled(&["a.png", "a.png", "b.png"], ""), limits(3)), (2, vec![0, 0, 1], vec![]));
        let (read, shown, warnings) = placed(&filled(&["a.png", "a.png", "b.png"], ""), limits(2));
        assert_eq!((read, shown), (1, vec![0, 0]));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("1 picture in the Word document was left out: past the limits"), "{}", warnings[0]);
        // The one part that may be read is that of the second shape.
        let (read, shown, warnings) = placed(&filled(&["a.png", "b.png"], "<a:tile/>"), limits(1));
        assert_eq!((read, shown), (1, vec![0]));
        assert_eq!(warnings, ["1 picture in the Word document was left out: repeated as tiles to fill a shape"]);
    }

    /// Picture bullets count apart from the pictures in the text, one for each character they replace,
    /// and the ones past the limit are characters, whose picture isn't read. Nothing is read of a
    /// bullet's drawing after its first picture that can be placed, which is read once however many
    /// paragraphs have it.
    #[test]
    fn picture_bullets_have_a_limit_of_their_own() {
        let [image, other] = [[9, 9, 9], [7, 7, 7]].map(|color| png(4, 4, color));
        let mut files = files(&[("a.png", image.as_slice()), ("b.png", other.as_slice())], &["b.png"; 2]);
        let item = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Text</w:t></w:r></w:p>"#;
        let main = String::from_utf8(files[0].1.clone()).unwrap();
        files[0].1 = main.replacen("<w:body>", &format!("<w:body>{}", item.repeat(3)), 1).into_bytes();
        let image = |part: &str| format!(r#"<v:shape><v:imagedata r:id="{part}"/></v:shape>"#);
        let numbering = format!(
            r#"<w:numbering xmlns:w="{}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:numPicBullet w:numPicBulletId="0"><w:pict>{}{}</w:pict></w:numPicBullet><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="==" /><w:lvlPicBulletId w:val="0"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#,
            super::super::W[0],
            image("a.png"),
            image("b.png")
        );
        let rels = files[1].1.clone();
        files.extend([("word/numbering.xml".to_string(), numbering.into_bytes()), ("word/_rels/numbering.xml.rels".to_string(), rels)]);
        let zip = zip::store(&files).unwrap();
        // Two of the three markers, of two pictures each, are within the limit, and so are both pictures
        // in the text.
        let limits = Limits { pictures: 5, ..Limits::default() };
        let (story, warnings) = import_within(FileSource::Borrowed(&zip), limits, READERS, "file.place").unwrap();
        let text: Vec<&str> = story.runs.iter().filter(|r| r.inline.is_none()).map(|r| r.text.trim_start()).collect();
        assert_eq!(text, ["Text\n", "Text\n==\tText\n"]);
        assert_eq!(story.pictures.shown, [0, 0, 0, 0, 1, 1]);
        assert_eq!(story.pictures.pictures.len(), 2);
        assert_eq!(warnings.len(), 1);
        let start = "picture bullets in the Word document were placed as characters: the first of them is past the limits";
        assert!(warnings[0].starts_with(start), "{}", warnings[0]);
        // With no room for the first marker, the bullet's picture makes no symbol.
        let (story, warnings) =
            import_within(FileSource::Borrowed(&zip), Limits { pictures: 1, ..Limits::default() }, READERS, "file.place").unwrap();
        assert_eq!((story.pictures.shown, story.pictures.pictures.len(), story.pictures.art.len()), (vec![0], 1, 1));
        assert!(warnings[0].starts_with(start), "{warnings:?}");
        // The second picture of the bullet, which the text doesn't show here, isn't read.
        let main = String::from_utf8(files[0].1.clone()).unwrap();
        let (start, _) = main.split_once("<w:body>").unwrap();
        files[0].1 = format!("{start}<w:body>{item}</w:body></w:document>").into_bytes();
        assert_eq!(placed(&zip::store(&files).unwrap(), Limits::default()), (1, vec![0, 0], vec![]));
    }

    /// The drawing of a shape for each of `sizes`, its width and height in points, without a fill of its
    /// own, whose style names the theme's first fill.
    fn styled(sizes: &[u32]) -> String {
        let shape = |size: &u32| {
            let side = size * 12_700;
            format!(r#"<s:wsp><s:spPr><a:xfrm><a:ext cx="{side}" cy="{side}"/></a:xfrm></s:spPr><s:style><a:fillRef idx="1"/></s:style></s:wsp>"#)
        };
        let shapes: String = sizes.iter().map(shape).collect();
        format!("<w:drawing><wp:inline><a:graphic><a:graphicData>{shapes}</a:graphicData></a:graphic></wp:inline></w:drawing>")
    }

    /// A document that holds `media` and the paragraph content `body`, whose theme's first fill is a
    /// picture with the images `blips`, and whose list part, if any, holds `numbering`.
    fn themed(media: &[(&str, &[u8])], blips: &str, body: &str, numbering: &str) -> Vec<u8> {
        let ns = r#"xmlns:s="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
        let mut files = files(media, &["none"]);
        let main = String::from_utf8(files[0].1.clone()).unwrap();
        let (start, _) = main.split_once("<w:body>").unwrap();
        let start = start.replace("<w:document ", &format!("<w:document {ns} "));
        let root = |name: &str| start.replace("<w:document ", &format!("<{name} "));
        files[0].1 = format!("{start}<w:body><w:p>{body}</w:p></w:body></w:document>").into_bytes();
        let theme = format!(
            "{}<a:themeElements><a:fmtScheme><a:fillStyleLst><a:blipFill>{blips}<a:stretch/></a:blipFill></a:fillStyleLst></a:fmtScheme></a:themeElements></a:theme>",
            root("a:theme")
        );
        // The parts beside the main one, and one outside the package.
        let rels: String = media.iter().map(|(name, _)| format!(r#"<Relationship Id="{name}" Type="image" Target="../{name}"/>"#)).collect();
        let rels = format!(r#"<Relationships>{rels}<Relationship Id="out" Type="image" Target="out.png" TargetMode="External"/></Relationships>"#);
        let mut add = |name: &str, xml: String| files.push((format!("word/{name}"), xml.into_bytes()));
        add("theme/theme1.xml", theme);
        add("theme/_rels/theme1.xml.rels", rels);
        if !numbering.is_empty() {
            add("numbering.xml", format!("{}{numbering}</w:numbering>", root("w:numbering")));
        }
        zip::store(&files).unwrap()
    }

    /// The images of a theme's fill are gone through once, however many shapes name the fill: also when
    /// none of them can be placed, in the text or in the drawing of a picture bullet. Each shape counts as
    /// a picture left out, for the reason of the first image that names a file.
    #[test]
    fn a_fill_of_the_theme_is_read_once_for_all_its_shapes() {
        let bad = r#"<a:blip/><a:blip r:embed="none"/><a:blip r:link="out"/><a:blip r:embed="out"/><a:blip r:embed="bad.png"><a:alphaModFix amt="50000"/></a:blip><mc:AlternateContent><mc:Choice><a:blip r:embed="bad.png"/></mc:Choice></mc:AlternateContent>"#;
        let blips = bad.repeat(10);
        let media = [("bad.png", b"text".as_slice())];
        let numbering = |shapes: &str| {
            format!(
                r#"<w:numPicBullet w:numPicBulletId="0">{shapes}</w:numPicBullet><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="=="/><w:lvlPicBulletId w:val="0"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#
            )
        };
        let item = r#"<w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Text</w:t></w:r>"#;
        // How many times an image was looked at, and the warnings.
        let read = |zip: &[u8]| {
            BLIPS_SEEN.with(|seen| seen.set(0));
            let (images, shown, warnings) = placed(zip, Limits::default());
            assert_eq!((images, shown), (0, vec![]));
            (BLIPS_SEEN.with(std::cell::Cell::get), warnings)
        };
        let in_text = |shapes: usize| read(&themed(&media, &blips, &format!("<w:r>{}</w:r>", styled(&vec![20; shapes])), ""));
        let in_bullet = |shapes: usize| read(&themed(&media, &blips, item, &numbering(&styled(&vec![20; shapes]))));
        let (few, warnings) = in_text(2);
        assert_eq!(few, 60 + 50, "each image once in the theme, and once for a shape when it names a file");
        assert_eq!(warnings, ["2 pictures in the Word document were left out: missing from the document or damaged"]);
        let (many, warnings) = in_text(200);
        assert_eq!(many, few);
        assert_eq!(warnings, ["200 pictures in the Word document were left out: missing from the document or damaged"]);
        let as_characters =
            "picture bullets in the Word document were placed as characters: the first of them is missing from the document or damaged";
        for shapes in [2, 200] {
            assert_eq!(in_bullet(shapes), (few, vec![as_characters.to_string()]), "{shapes} shapes in a bullet");
        }
    }

    /// Once another copy of an image of the theme's fill is past the limits, a shape has the next image
    /// that is within them, or shares the picture of a shape like it.
    #[test]
    fn a_shape_shares_a_picture_of_the_theme_that_no_other_copy_fits_beside() {
        let (wmf, image) = (wmf(), png(1, 1, [9, 9, 9]));
        let media = [("a.wmf", wmf.as_slice()), ("b.png", image.as_slice())];
        let zip = zip::store(&files(&media, &[])).unwrap();
        let archive = Archive::open(&zip, 10).unwrap();
        let mut d = Drawings::new(&archive, "word/document.xml", Limits::default(), READERS, "test").unwrap();
        assert_eq!(d.art("a.wmf"), Ok(0));
        // The metafile and its art, and then the image's file and its pixel.
        let bytes = d.spent + image.len() as u64 + 4;
        let copy = d.found.art[0].copy;
        assert!(copy > image.len() as u64 + 4, "no room for another copy of the metafile: {copy}");
        let limits = Limits { bytes, ..Limits::default() };
        let blips = r#"<a:blip r:embed="a.wmf"/><a:blip r:embed="b.png"/>"#;
        let body = format!("<w:r>{}</w:r>", styled(&[20, 30, 20, 30]));
        assert_eq!(placed(&themed(&media, blips, &body, ""), limits), (2, vec![0, 1, 0, 1], vec![]));
        // With no other image, the shapes of another size have no picture.
        let (read, shown, warnings) =
            placed(&themed(&media, r#"<a:blip r:embed="a.wmf"/>"#, &body, ""), Limits { bytes: bytes - image.len() as u64 - 4, ..limits });
        assert_eq!((read, shown), (1, vec![0, 0]));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("2 pictures in the Word document were left out: past the limits"), "{}", warnings[0]);
    }

    /// A shape that can share the pictures of several images of the theme's fill has that of the first of
    /// the images, whichever was placed first.
    #[test]
    fn a_shape_shares_the_picture_of_the_first_image_of_the_theme() {
        let wmf = wmf();
        let media = [("a.wmf", wmf.as_slice()), ("b.wmf", wmf.as_slice())];
        let zip = zip::store(&files(&media, &[])).unwrap();
        let archive = Archive::open(&zip, 10).unwrap();
        let mut d = Drawings::new(&archive, "word/document.xml", Limits::default(), READERS, "test").unwrap();
        assert_eq!((d.art("a.wmf"), d.art("b.wmf")), (Ok(0), Ok(1)));
        // Both files are read, and no copy of either is within the limits.
        let limits = Limits { bytes: d.spent, ..Limits::default() };
        let direct =
            |part: &str| styled(&[20]).replace("</s:spPr>", &format!(r#"<a:blipFill><a:blip r:embed="{part}"/><a:stretch/></a:blipFill></s:spPr>"#));
        let body = format!("<w:r>{}{}{}</w:r>", direct("b.wmf"), direct("a.wmf"), styled(&[40, 20]));
        let blips = r#"<a:blip r:embed="a.wmf"/><a:blip r:embed="b.wmf"/>"#;
        let (read, shown, warnings) = placed(&themed(&media, blips, &body, ""), limits);
        assert_eq!((read, shown), (2, vec![0, 1, 1]));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("1 picture in the Word document was left out: past the limits"), "{}", warnings[0]);
    }

    /// No drawing is read once Cancel is pressed, also when none of its pictures names a part to read.
    #[test]
    fn drawings_arent_read_after_cancel() {
        let zip = zip::store(&files(&[], &["none"; 3])).unwrap();
        let archive = Archive::open(&zip, 10).unwrap();
        let main = "word/document.xml";
        let doc = parse(&sized_part(&archive, main, "test").unwrap().unwrap(), main, "test").unwrap();
        let drawings: Vec<&El> = doc.descendants().filter(|n| n.name == "w:drawing").collect();
        assert_eq!(drawings.len(), 3);
        let mut d = Drawings::new(&archive, main, Limits::default(), READERS, "test").unwrap();
        BLIPS_SEEN.with(|seen| seen.set(0));
        let token = cancel::CancelToken::new();
        cancel::scope(&token, None, || {
            for (i, n) in drawings.into_iter().enumerate() {
                if i == 1 {
                    token.cancel();
                }
                d.read(n);
                assert_eq!((BLIPS_SEEN.with(std::cell::Cell::get), d.left_out.iter().sum::<usize>()), (1, 1), "after drawing {i}");
            }
        });
    }

    #[test]
    fn pictures_that_cant_be_read_count_towards_the_parts_read() {
        let image = png(4, 4, [9, 9, 9]);
        let media = [("a.txt", b"text".as_slice()), ("b.txt", b"text".as_slice()), ("c.png", image.as_slice())];
        let limits = Limits { pictures: 2, ..Limits::default() };
        let (read, shown, warnings) = within(limits, &media, &["a.txt", "b.txt", "c.png"]);
        assert_eq!((read, shown), (0, vec![]));
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].starts_with("2 pictures"), "{}", warnings[0]);
        assert!(warnings[1].starts_with("1 picture in the Word document was left out: past the limits"), "{}", warnings[1]);
    }

    #[test]
    fn all_pictures_share_one_limit_on_bytes() {
        let (a, b) = (png(100, 50, [200, 0, 0]), png(100, 50, [0, 0, 200]));
        let media = [("a.png", a.as_slice()), ("b.png", b.as_slice())];
        // The file's bytes, and four bytes for each pixel.
        let cost = |file: &[u8]| file.len() as u64 + 100 * 50 * 4;
        let limits = |bytes: u64| Limits { bytes, ..Limits::default() };
        let (read, shown, warnings) = within(limits(cost(&a) + cost(&b)), &media, &["a.png", "b.png", "a.png"]);
        assert_eq!((read, shown, warnings), (2, vec![0, 1, 0], vec![]), "a picture shown again takes no more");
        let (read, shown, warnings) = within(limits(cost(&a) + cost(&b) - 1), &media, &["a.png", "b.png", "a.png"]);
        assert_eq!((read, shown), (1, vec![0, 0]), "the picture past the limit is left out");
        assert_eq!(warnings.len(), 1);
        let (read, _, _) = within(limits(cost(&a) - 1), &media, &["a.png"]);
        assert_eq!(read, 0, "a small file's pixels count");
        let (read, _, _) = within(limits(a.len() as u64 - 1), &media, &["a.png"]);
        assert_eq!(read, 0, "and so do the file's bytes");
    }

    #[test]
    fn each_copy_of_a_metafile_counts() {
        let wmf = wmf();
        let zip = zip::store(&files(&[("a.wmf", &wmf)], &[])).unwrap();
        let archive = Archive::open(&zip, 10).unwrap();
        let picture = |crop: f64| Picture { art: 0, size: None, crop: [crop, 0.0, 0.0, 0.0], turn: 0.0, flip: (false, false), opacity: 1.0 };
        let within = |bytes: u64| Drawings::new(&archive, "word/document.xml", Limits { bytes, ..Limits::default() }, READERS, "file.place").unwrap();
        let mut d = within(MAX_RASTER_ALLOC);
        assert_eq!(d.picture("a.wmf", picture(0.0)), Some(Ok(0)));
        let once = d.spent;
        assert!(once > wmf.len() as u64, "the art counts as well as the file");
        assert_eq!(d.picture("a.wmf", picture(0.1)), Some(Ok(1)));
        let twice = d.spent;
        assert_eq!(twice, once + (once - wmf.len() as u64), "a copy counts as the art did");
        assert_eq!((d.picture("a.wmf", picture(0.1)), d.spent), (Some(Ok(1)), twice), "the same picture is not copied again");
        let mut d = within(twice);
        let found = [0.0, 0.1, 0.2, 0.1].map(|crop| d.picture("a.wmf", picture(crop)));
        assert_eq!(found, [Some(Ok(0)), Some(Ok(1)), Some(Err(LeftOut::Limit)), Some(Ok(1))]);
        let mut d = within(once - 1);
        assert_eq!(d.picture("a.wmf", picture(0.0)), Some(Err(LeftOut::Limit)));
        assert_eq!(d.no_metafiles, Some(LeftOut::Limit), "no other metafile is read");
        assert_eq!(d.spent, wmf.len() as u64, "the rest of the limit is left for images");
    }

    /// The metafiles after one that didn't fit in the free memory are left out for that reason too, packed or
    /// not.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn metafiles_after_one_without_memory_are_left_out_for_memory() {
        let (plain, packed) = (wmf(), gzip(&wmf()));
        let mut d = Drawings::within(Limits::of(Chunks::of(2, 1)), READERS);
        d.spent = MAX_RASTER_ALLOC;
        let read = with_free(Some(0), None, || [&plain, &plain, &packed].map(|bytes| d.read_file("a.wmf", bytes).err()));
        assert_eq!(read, [Some(LeftOut::Memory); 3]);
    }

    /// The pictures of a document of two chunks may take twice as much, when there is the memory for them.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_longer_document_may_have_more_pictures() {
        let limits = Limits::of(Chunks::of(2, 1));
        assert_eq!((limits.pictures, limits.picture, limits.bytes), (2000, 2 * MAX_PICTURE, 2 * MAX_RASTER_ALLOC));
        let mut d = Drawings::within(limits, READERS);
        let free = |free: u64| Some(SPARE_MEMORY + free);
        with_free(Some(0), None, || assert_eq!(d.spend(MAX_RASTER_ALLOC), Ok(()), "one chunk asks for no memory"));
        with_free(free(9), None, || assert_eq!((d.spend(10), d.spend(9)), (Err(LeftOut::Memory), Ok(()))));
        assert_eq!(d.spent, MAX_RASTER_ALLOC + 9);
        with_free(free(u64::MAX / 2), None, || assert_eq!(d.spend(MAX_RASTER_ALLOC), Err(LeftOut::Limit)));

        let mut d = Drawings::within(limits, READERS);
        with_free(Some(0), None, || {
            assert_eq!(d.spend_file(MAX_PICTURE), Ok(()));
            assert_eq!(d.spend_file(MAX_PICTURE + 1), Err(LeftOut::Memory));
            assert_eq!(d.spend_file(2 * MAX_PICTURE + 1), Err(LeftOut::Limit));
        });
        with_free(free(MAX_PICTURE as u64 + 1), None, || assert_eq!(d.spend_file(MAX_PICTURE + 1), Ok(())));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn gzip_checks_memory_before_crossing_the_total_picture_chunk() {
        let mut file = wmf();
        let unchecked = file.len();
        with_free(Some(0), None, || {
            assert_eq!(unpack(&gzip(&file), MAX_PICTURE, unchecked), (file.clone(), None));
        });
        file.push(0);
        let packed = gzip(&file);
        let limits = Limits::of(Chunks::of(2, 1));
        let mut d = Drawings::within(limits, READERS);
        d.spent = MAX_RASTER_ALLOC - unchecked as u64;
        let before = d.spent;

        with_free(Some(0), None, || {
            let (bytes, why) = unpack(&packed, limits.picture, unchecked);
            assert_eq!((bytes.len(), why), (unchecked, Some(LeftOut::Memory)));
            assert_eq!(d.unpacked(&packed), Err(LeftOut::Memory));
            assert_eq!(d.spent, before);
        });
        with_free(Some(SPARE_MEMORY + file.len() as u64), None, || {
            assert_eq!(d.unpacked(&packed).unwrap(), file);
        });
        assert_eq!(d.spent, MAX_RASTER_ALLOC + 1);
    }

    /// `bytes` as gzip data.
    fn gzip(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        let mut out = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        out.write_all(bytes).unwrap();
        out.finish().unwrap()
    }

    /// A WMF file of a rectangle on a page of 100 by 100 points.
    fn wmf() -> Vec<u8> {
        rectangle_file((100.0, 100.0), Rect::new(10.0, 10.0, 50.0, 40.0), vectorcraft_metafile::Kind::Wmf)
    }

    #[test]
    fn gzip_data_is_unpacked_only_as_far_as_its_limit() {
        let mut large = wmf();
        large.resize(1 << 20, 0);
        let packed = gzip(&large);
        assert_eq!(unpack(&packed, 1 << 20, MAX_PICTURE), (large.clone(), None), "exactly the limit");
        for most in [(1 << 20) - 1, 1000, 10] {
            let (bytes, why) = unpack(&packed, most, MAX_PICTURE);
            assert_eq!((bytes.len(), why), (most, Some(LeftOut::Limit)));
        }
        // The first bytes show that this is no metafile.
        for other in [vec![b' '; 1 << 20], png(300, 200, [1, 2, 3]), gzip(&wmf()), b"<svg/>".to_vec()] {
            let (bytes, why) = unpack(&gzip(&other), 1 << 20, MAX_PICTURE);
            assert_eq!((bytes.len(), why), (other.len().min(HEAD as usize), Some(LeftOut::Format)));
        }
    }

    #[test]
    fn damaged_gzip_data_is_refused() {
        let (file, packed) = (wmf(), gzip(&wmf()));
        let refused = |packed: &[u8]| unpack(packed, 1 << 20, MAX_PICTURE).1;
        assert_eq!(refused(&packed), None);
        // Data of another format that ends at the limit, without its checksum.
        let other = gzip(b"other");
        for (end, why) in [(other.len(), LeftOut::Format), (other.len() - 1, LeftOut::Unreadable)] {
            assert_eq!(unpack(&other[..end], 5, MAX_PICTURE).1, Some(why));
        }
        for end in [3, 12, packed.len() - 8, packed.len() - 1] {
            assert_eq!(refused(&packed[..end]), Some(LeftOut::Unreadable), "cut at {end}");
        }
        // Its checksum, then its size.
        for at in [packed.len() - 8, packed.len() - 4] {
            let mut bad = packed.clone();
            bad[at] ^= 1;
            assert_eq!(refused(&bad), Some(LeftOut::Unreadable), "changed at {at}");
        }
        assert_eq!(refused(&[&packed[..], &packed].concat()), Some(LeftOut::Unreadable), "a second file");
        assert_eq!(unpack(&[&packed[..], &[0; 9]].concat(), 1 << 20, MAX_PICTURE), (file, None), "bytes after the file");
    }

    #[test]
    fn a_compressed_metafile_counts_packed_and_unpacked() {
        let (file, packed) = (wmf(), gzip(&wmf()));
        let (size, small) = (file.len() as u64, packed.len() as u64);
        let mut damaged = packed.clone();
        damaged[packed.len() - 8] ^= 1;
        let text = gzip(&[b' '; 500]);
        // The header of a WMF file without any records.
        let empty = gzip(&[1_u16, 9, 0x300, 0, 0, 0, 0, 0, 0].map(u16::to_le_bytes).concat());
        let media: [(&str, &[u8]); 5] = [("a.wmf", &file), ("a.wmz", &packed), ("bad.wmz", &damaged), ("text.wmz", &text), ("empty.wmz", &empty)];
        let zip = zip::store(&files(&media, &[])).unwrap();
        let archive = Archive::open(&zip, 10).unwrap();
        let within = |bytes: u64| Drawings::new(&archive, "word/document.xml", Limits { bytes, ..Limits::default() }, READERS, "file.place").unwrap();
        // What the art takes, however the file is stored.
        let mut d = within(MAX_RASTER_ALLOC);
        assert_eq!(d.art("a.wmf"), Ok(0));
        let art = d.spent - size;
        let mut d = within(MAX_RASTER_ALLOC);
        assert_eq!((d.art("a.wmz"), d.spent), (Ok(0), small + size + art));
        // One that is left out gives back what it unpacked to.
        let mut d = within(MAX_RASTER_ALLOC);
        assert_eq!((d.art("bad.wmz"), d.spent, d.given_back), (Err(LeftOut::Unreadable), small, size), "damaged");
        let mut d = within(MAX_RASTER_ALLOC);
        assert_eq!((d.art("text.wmz"), d.spent, d.given_back), (Err(LeftOut::Format), text.len() as u64, HEAD), "not a metafile");
        let mut d = within(MAX_RASTER_ALLOC);
        assert_eq!((d.art("empty.wmz"), d.spent, d.given_back), (Err(LeftOut::Unreadable), empty.len() as u64, 18), "a metafile of nothing");
        // One byte less than the unpacked file takes. No more gzip data is unpacked, and a metafile
        // that isn't compressed is still read.
        let mut d = within(small + size - 1);
        assert_eq!((d.art("a.wmz"), d.spent), (Err(LeftOut::Limit), small));
        assert_eq!((d.art("text.wmz"), d.given_back), (Err(LeftOut::Limit), 0));
        assert_eq!((d.no_gzip, d.no_metafiles), (true, None));
    }

    /// What damaged gzip data unpacked to is given back until that reaches the limit.
    #[test]
    fn damaged_gzip_data_does_not_keep_out_the_pictures_after_it() {
        let mut large = wmf();
        large.resize(100_000, 0);
        let mut bad = gzip(&large);
        let crc = bad.len() - 8;
        bad[crc] ^= 1;
        let good = png(100, 50, [200, 0, 0]);
        let media = [("a.wmz", bad.as_slice()), ("b.wmz", bad.as_slice()), ("c.png", good.as_slice())];
        let unpacked = large.len() as u64;
        // Room for the first damaged file, and then for the image in its place.
        let limits = Limits { bytes: bad.len() as u64 + unpacked, ..Limits::default() };
        assert!(good.len() as u64 + 100 * 50 * 4 < unpacked);
        let (read, shown, _) = within(limits, &media, &["a.wmz", "c.png"]);
        assert_eq!((read, shown), (1, vec![0]), "the image is within the limit");
        // The second damaged file reaches the limit on what is given back, and leaves no room.
        let limits = Limits { bytes: 2 * bad.len() as u64 + unpacked, ..Limits::default() };
        let (read, _, warnings) = within(limits, &media, &["a.wmz", "b.wmz", "c.png"]);
        assert_eq!(read, 0);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert_eq!(warnings[0], "2 pictures in the Word document were left out: missing from the document or damaged");
        assert!(warnings[1].contains("past the limits"), "{}", warnings[1]);
    }

    #[test]
    fn a_compressed_metafile_past_the_limit_on_one_file_is_left_out() {
        let mut large = wmf();
        large.resize(MAX_PICTURE + 1, 0);
        let packed = gzip(&large);
        let zip = zip::store(&files(&[("a.wmz", &packed), ("b.wmz", &gzip(&wmf()))], &[])).unwrap();
        let archive = Archive::open(&zip, 10).unwrap();
        let mut d = Drawings::new(&archive, "word/document.xml", Limits::default(), READERS, "file.place").unwrap();
        assert_eq!((d.art("a.wmz"), d.spent, d.given_back), (Err(LeftOut::Limit), packed.len() as u64, MAX_PICTURE as u64));
        assert_eq!(d.art("b.wmz"), Ok(0), "the next one is within the limits");
    }

    #[test]
    fn a_damaged_part_takes_only_its_size() {
        let (bad, good) = (png(30, 30, [1, 2, 3]), png(100, 50, [200, 0, 0]));
        let mut package = zip::store(&files(&[("a.png", &bad), ("b.png", &good)], &["a.png", "b.png"])).unwrap();
        // The last byte of the first picture's file, which its CRC covers.
        let at = package.windows(bad.len()).position(|w| w == bad).unwrap() + bad.len() - 1;
        package[at] ^= 1;
        let bytes = (bad.len() + good.len()) as u64 + 100 * 50 * 4;
        let (read, shown, warnings) = placed(&package, Limits { bytes, ..Limits::default() });
        assert_eq!((read, shown), (1, vec![0]), "the other picture is within the limit");
        assert_eq!(warnings, ["1 picture in the Word document was left out: missing from the document or damaged"]);
    }

    /// An image whose pixels can't be read takes only its file's size, until what is given back for
    /// such images reaches the limit.
    #[test]
    fn a_damaged_image_gives_its_pixels_back() {
        let good = png(100, 50, [200, 0, 0]);
        let mut bad = good.clone();
        // The header of the compressed pixels.
        let at = bad.windows(4).position(|w| w == b"IDAT").unwrap() + 4;
        bad[at..at + 2].copy_from_slice(&[0xFF, 0xFF]);
        let pixels = 100 * 50 * 4;
        let media = [("a.png", bad.as_slice()), ("b.png", bad.as_slice()), ("c.png", good.as_slice())];
        let bytes = bad.len() as u64 + good.len() as u64 + pixels;
        let (read, shown, warnings) = within(Limits { bytes, ..Limits::default() }, &media, &["a.png", "c.png"]);
        assert_eq!((read, shown), (1, vec![0]), "the picture after it is within the limit");
        assert_eq!(warnings, ["1 picture in the Word document was left out: missing from the document or damaged"]);
        // Two damaged images hold more pixels than the limit, so those of the second are not given back.
        let bytes = 2 * bad.len() as u64 + good.len() as u64 + pixels;
        assert!(bytes < 2 * pixels);
        let (read, _, warnings) = within(Limits { bytes, ..Limits::default() }, &media, &["a.png", "b.png", "c.png"]);
        assert_eq!(read, 0);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert_eq!(warnings[0], "2 pictures in the Word document were left out: missing from the document or damaged");
        assert!(warnings[1].contains("past the limits"), "{}", warnings[1]);
    }

    #[test]
    fn a_part_larger_than_it_says_is_damaged() {
        let (bomb, good) = (vec![0; 1 << 20], png(100, 50, [200, 0, 0]));
        let mut package = zip::deflate(&files(&[("a.png", &bomb), ("b.png", &good)], &["a.png", "b.png"]), (0, 0), || false).unwrap();
        // Its size in its central directory record, 22 bytes before its name.
        let name = b"word/a.png";
        let at = package.windows(name.len()).rposition(|w| w == name).unwrap() - 22;
        assert_eq!(package[at..at + 4], (1_u32 << 20).to_le_bytes());
        package[at..at + 4].copy_from_slice(&100_u32.to_le_bytes());
        let bytes = 100 + good.len() as u64 + 100 * 50 * 4;
        let (read, shown, warnings) = placed(&package, Limits { bytes, ..Limits::default() });
        assert_eq!((read, shown), (1, vec![0]));
        assert_eq!(warnings, ["1 picture in the Word document was left out: missing from the document or damaged"]);
    }

    /// Each orientation is undone: the corner that shows the first stored pixel goes to the top left,
    /// and the corner of the last pixel of the first stored row to the top right.
    #[test]
    fn a_turned_photo_goes_back_to_how_it_is_stored() {
        let (w, h) = (30.0, 20.0);
        let corners = [
            (1, (0.0, 0.0), (w, 0.0)),
            (2, (w, 0.0), (0.0, 0.0)),
            (3, (w, h), (0.0, h)),
            (4, (0.0, h), (w, h)),
            (5, (0.0, 0.0), (0.0, h)),
            (6, (w, 0.0), (w, h)),
            (7, (w, h), (w, 0.0)),
            (8, (0.0, h), (0.0, 0.0)),
        ];
        for (orientation, first, row_end) in corners {
            let xf = unturned(orientation, w, h);
            let width = if orientation >= 5 { h } else { w };
            let point = |(x, y): (f64, f64)| xf * craft_geom::Point::new(x, y);
            assert_eq!(point(first), craft_geom::Point::ORIGIN, "orientation {orientation}");
            assert_eq!(point(row_end), craft_geom::Point::new(width, 0.0), "orientation {orientation}");
        }
    }

    #[test]
    fn lengths_and_fractions_read_their_units() {
        let ext = |cx: &str| El { name: "a:ext".into(), attrs: vec![("cx".into(), cx.into())], children: vec![] };
        assert_eq!(emu(&ext("914400"), "cx"), Some(72.0));
        assert_eq!(emu(&ext("1in"), "cx"), Some(72.0));
        assert_eq!((emu(&ext("wide"), "cx"), emu(&ext("1"), "cy")), (None, None));
        assert_eq!((percentage("25000"), percentage("25%"), percentage("-50000")), (Some(0.25), Some(0.25), Some(-0.5)));
        assert_eq!((percentage("1e999"), percentage("")), (None, None));
        assert_eq!(
            (vml_length("96px", 2.0), vml_length("96", 0.75), vml_length("1.5in", 0.75), vml_length("10pt", 2.0)),
            (Some(72.0), Some(72.0), Some(108.0), Some(10.0))
        );
        assert_eq!((vml_length("auto", 0.75), vml_length("2em", 0.75)), (None, None));
        assert_eq!((vml_fraction("16384f"), vml_fraction(".25"), vml_fraction("25%"), vml_fraction("f")), (Some(0.25), Some(0.25), Some(0.25), None));
    }
}
