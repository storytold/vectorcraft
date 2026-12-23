//! The pictures of a Word document: a DrawingML picture (`w:drawing`, ECMA-376 Part 1 §20.4 and
//! §20.2) and a VML one (`w:pict`, ECMA-376 Part 4), inline or anchored.
//!
//! - The picture's relationship (§15.2.14) names a part of the package. A picture that is linked to
//!   a file outside the package is left out: such a file is never read.
//! - Its size is its extent (`wp:extent`, or the `a:ext` of a turned picture), or the width and
//!   height of a VML shape's style. Its crop (`a:srcRect`, or `cropleft` and the like), turn and
//!   flip are read. Its outline, effects and recoloring are not.
//! - `mc:AlternateContent` holds one drawing in several forms (ECMA-376 Part 3): the first form with
//!   a picture that can be read is the one placed.
//! - An embedded object (`w:object`, Part 1 §17.3.3.19) holds a picture of what it looks like, in
//!   either form. That picture is read, and the object itself never is.
//! - PNG, JPEG, GIF, WebP, BMP, TIFF and the other raster files whose header gives their size are
//!   read, and EMF, WMF and PICT pictures as vector art. A part's bytes tell its format, not its
//!   name.
//! - A compressed metafile (`.emz`, `.wmz`) is an EMF or WMF file in gzip data (RFC 1952,
//!   <https://www.rfc-editor.org/rfc/rfc1952>). Nothing else is read from gzip data.
//!
//! A part is read once however many pictures show it. A picture counts towards [`Limits`], and a
//! picture past them, in another format, in a damaged or missing part, or inside a shape, a
//! group or a drawing canvas is left out with a warning, while the text is placed.

use std::collections::HashMap;
use std::io::Read as _;

use craft_geom::Anchor;
use flate2::bufread::GzDecoder;
use vectorcraft_doc::{MAX_RASTER_ALLOC, cancel};

use super::super::pictures::{Picture, Pictures, Source};
use super::super::symbols::copied_bytes;
use super::super::{Affine, Art, Loaded, Rect, on_artboard, pt_per_px};
use super::{Archive, El, Result, fileio, font_name, measure, parse, part, rels_part, resolve};
use crate::cmd::links;

/// The most bytes one picture's part may unpack to, and the most the gzip data in it may.
const MAX_PICTURE: usize = 64 << 20;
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
pub(super) struct Limits {
    /// The most pictures placed, and the most of the package's parts read for them.
    pub(super) pictures: usize,
    /// The most bytes the parts read and their decoded pixels take together.
    pub(super) bytes: u64,
}

impl Default for Limits {
    /// The pictures of one document take at most what the pixels of one placed image may.
    fn default() -> Self {
        Self { pictures: 1000, bytes: MAX_RASTER_ALLOC }
    }
}

/// Why a picture is left out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LeftOut {
    Linked,
    Format,
    Unreadable,
    Limit,
    Group,
}

impl LeftOut {
    const ALL: [Self; 5] = [Self::Linked, Self::Format, Self::Unreadable, Self::Limit, Self::Group];
}

/// A relationship of the main part.
struct Target {
    /// The part it names. None: a file outside the package.
    part: Option<String>,
    /// The number of its art, or why it has none, once a picture has asked for it.
    art: Option<std::result::Result<usize, LeftOut>>,
}

/// The pictures read from a document so far.
#[derive(Default)]
pub(super) struct Drawings<'a> {
    package: Option<&'a Archive<'a>>,
    /// The main part's relationships by id.
    targets: HashMap<String, Target>,
    /// The number of the art of each part read, or why it has none.
    parts: HashMap<String, std::result::Result<usize, LeftOut>>,
    limits: Limits,
    /// The pictures found that are placed.
    count: usize,
    /// The bytes taken of [`Limits::bytes`].
    spent: u64,
    /// The bytes given back for the pixels of damaged images, and for gzip data that is left out.
    given_back: u64,
    /// No more metafiles are read: the art of one was past the limit.
    no_metafiles: bool,
    /// No more gzip data is unpacked: what some of it unpacked to was past the limit.
    no_gzip: bool,
    /// How many pictures are left out for each reason, in the order of [`LeftOut::ALL`].
    left_out: [usize; LeftOut::ALL.len()],
    notes: Vec<String>,
    pub(super) found: Pictures,
}

impl<'a> Drawings<'a> {
    /// The pictures of the part `main` of the package `zip`, within `limits`.
    pub(super) fn new(zip: &'a Archive<'a>, main: &str, limits: Limits, cmd: &str) -> Result<Self> {
        let (folder, rels) = rels_part(main);
        let mut targets = HashMap::new();
        if let Some(xml) = part(zip, &rels, cmd)? {
            for n in parse(&xml, &rels, cmd)?.elements().filter(|n| n.local() == "Relationship") {
                if let (Some(id), Some(target)) = (n.attr("Id"), n.attr("Target")) {
                    let part = (n.attr("TargetMode") != Some("External")).then(|| resolve(folder, target));
                    targets.entry(id.to_string()).or_insert(Target { part, art: None });
                }
            }
        }
        Ok(Self { package: Some(zip), targets, limits, ..Self::default() })
    }

    /// The number in [`Pictures::pictures`] of the picture that the drawing `n` (`w:drawing`,
    /// `w:pict`, `w:object` or `mc:AlternateContent`) shows. None: it has no picture, or its picture
    /// is left out, which is counted.
    pub(super) fn read(&mut self, n: &El) -> Option<usize> {
        match self.find(n)? {
            Ok(i) => {
                self.count += 1;
                Some(i)
            }
            Err(why) => {
                if let Some(count) = self.left_out.iter_mut().zip(LeftOut::ALL).find_map(|(count, w)| (w == why).then_some(count)) {
                    *count += 1;
                }
                None
            }
        }
    }

    fn find(&mut self, n: &El) -> Option<std::result::Result<usize, LeftOut>> {
        match n.name.as_str() {
            "w:drawing" => self.drawing(n),
            "w:pict" => self.vml(n),
            "w:object" => self.object(n),
            "mc:AlternateContent" => {
                let mut left_out = None;
                let forms = n.elements().filter(|c| matches!(c.name.as_str(), "mc:Choice" | "mc:Fallback"));
                for c in forms.flat_map(El::elements).filter(|c| matches!(c.name.as_str(), "w:drawing" | "w:pict" | "w:object")) {
                    match self.find(c) {
                        Some(Ok(i)) => return Some(Ok(i)),
                        Some(Err(why)) => left_out = left_out.or(Some(Err(why))),
                        None => {}
                    }
                }
                left_out
            }
            _ => None,
        }
    }

    /// The picture of a `w:drawing`.
    fn drawing(&mut self, n: &El) -> Option<std::result::Result<usize, LeftOut>> {
        let frame = n.elements().find(|c| matches!(c.name.as_str(), "wp:inline" | "wp:anchor"))?;
        if get(frame, "wp:docPr").and_then(|p| p.attr("hidden")).is_some_and(|v| matches!(v, "1" | "true" | "on")) {
            return None;
        }
        let data = get(get(frame, "a:graphic")?, "a:graphicData")?;
        let Some(pic) = get(data, "pic:pic") else {
            return holds_picture(data).then_some(Err(LeftOut::Group));
        };
        let Some(fill) = get(pic, "pic:blipFill") else { return Some(Err(LeftOut::Unreadable)) };
        let xfrm = get(pic, "pic:spPr").and_then(|p| get(p, "a:xfrm"));
        let turn = xfrm.and_then(|x| number(x, "rot")).unwrap_or_default() / 60_000.0;
        let flip = |name: &str| xfrm.and_then(|x| x.attr(name)).is_some_and(|v| matches!(v, "1" | "true" | "on"));
        // The extent of a turned picture can be that of the box around it.
        let sizes = [get(frame, "wp:extent"), xfrm.and_then(|x| get(x, "a:ext"))];
        let mut sizes = sizes.map(|e| e.and_then(|e| Some((emu(e, "cx")?, emu(e, "cy")?))).filter(|&(w, h)| w > 0.0 && h > 0.0));
        if turn % 360.0 != 0.0 {
            sizes.reverse();
        }
        let rect = get(fill, "a:srcRect");
        let crop = ["l", "t", "r", "b"].map(|side| rect.and_then(|r| r.attr(side)).and_then(percentage).unwrap_or_default());
        let picture = Picture { art: 0, size: sizes[0].or(sizes[1]), crop, turn, flip: (flip("flipH"), flip("flipV")) };
        // The image can be in several formats too.
        let forms = fill.elements().filter(|c| c.name == "mc:AlternateContent").flat_map(El::elements).flat_map(El::elements);
        let mut left_out = None;
        for blip in fill.elements().chain(forms).filter(|c| c.name == "a:blip") {
            let found = match blip.attr("r:embed").filter(|id| !id.is_empty()) {
                Some(id) => self.picture(id, picture),
                None => blip.attr("r:link").map(|_| Err(LeftOut::Linked)),
            };
            match found {
                Some(Err(why)) => left_out = left_out.or(Some(why)),
                Some(Ok(_)) => return found,
                // All of it is cropped away.
                None if blip.attr("r:embed").is_some_and(|id| !id.is_empty()) => return None,
                None => {}
            }
        }
        Some(Err(left_out.unwrap_or(LeftOut::Unreadable)))
    }

    /// The preview picture of a `w:object`: the first of its VML shapes and drawings that can be
    /// read, those in alternate content last.
    fn object(&mut self, n: &El) -> Option<std::result::Result<usize, LeftOut>> {
        let alternate = |c: &&El| c.name == "mc:AlternateContent";
        let forms = n.elements().filter(alternate).flat_map(El::elements).flat_map(El::elements);
        let mut left_out = None;
        for c in n.elements().filter(|c| !alternate(c)).chain(forms) {
            let found = if c.name == "w:drawing" {
                self.drawing(c)
            } else if let Some(data) = get(c, "v:imagedata") {
                self.shape(c, data)
            } else {
                holds_picture(c).then_some(Err(LeftOut::Group))
            };
            match found {
                Some(Ok(i)) => return Some(Ok(i)),
                Some(Err(why)) => left_out = left_out.or(Some(Err(why))),
                None => {}
            }
        }
        left_out
    }

    /// The picture of a `w:pict`.
    fn vml(&mut self, n: &El) -> Option<std::result::Result<usize, LeftOut>> {
        match n.elements().find_map(|shape| Some((shape, get(shape, "v:imagedata")?))) {
            Some((shape, data)) => self.shape(shape, data),
            None => holds_picture(n).then_some(Err(LeftOut::Group)),
        }
    }

    /// The picture `data` (`v:imagedata`) of a VML `shape`.
    fn shape(&mut self, shape: &El, data: &El) -> Option<std::result::Result<usize, LeftOut>> {
        let style = shape.attr("style").unwrap_or_default();
        let property = |name: &str| {
            style.split(';').filter_map(|p| p.split_once(':')).find_map(|(k, v)| k.trim().eq_ignore_ascii_case(name).then_some(v.trim()))
        };
        if property("visibility").is_some_and(|v| v.eq_ignore_ascii_case("hidden")) {
            return None;
        }
        let side = |name: &str| property(name).and_then(vml_length).filter(|v| *v > 0.0);
        let turn = property("rotation").and_then(|v| match v.strip_suffix("fd") {
            Some(v) => v.trim().parse::<f64>().ok().map(|v| v / 65_536.0),
            None => v.parse().ok(),
        });
        let flip = property("flip").unwrap_or_default();
        let crop = ["cropleft", "croptop", "cropright", "cropbottom"].map(|name| data.attr(name).and_then(vml_fraction).unwrap_or_default());
        let picture = Picture {
            art: 0,
            size: side("width").zip(side("height")),
            crop,
            turn: turn.filter(|v| v.is_finite()).unwrap_or_default(),
            flip: (flip.contains(['x', 'X']), flip.contains(['y', 'Y'])),
        };
        match data.attr("r:id").filter(|id| !id.is_empty()) {
            Some(id) => self.picture(id, picture),
            None if data.attr("r:href").or_else(|| data.attr("src")).is_some() => Some(Err(LeftOut::Linked)),
            None => Some(Err(LeftOut::Unreadable)),
        }
    }

    /// `picture` with the art of the relationship `id`. None: all of it is cropped away.
    fn picture(&mut self, id: &str, mut picture: Picture) -> Option<std::result::Result<usize, LeftOut>> {
        // Of a crop past ten times the picture's size, that much is kept.
        picture.crop = picture.crop.map(|v| v.clamp(-10.0, 1.0));
        let [l, t, r, b] = picture.crop;
        if (1.0 - l - r).min(1.0 - t - b) < 1e-3 {
            return None;
        }
        picture.size = picture.size.map(|(w, h)| {
            let k = (MAX_SIDE / w.max(h)).min(1.0);
            ((w * k).max(0.01), (h * k).max(0.01))
        });
        if self.count >= self.limits.pictures {
            return Some(Err(LeftOut::Limit));
        }
        picture.art = match self.art(id) {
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
        let Some(name) = target.part.clone() else { return Err(LeftOut::Linked) };
        // The package finds a part in any ASCII case.
        let key = name.to_ascii_lowercase();
        let art = match self.parts.get(&key) {
            Some(art) => *art,
            None if self.parts.len() >= self.limits.pictures => Err(LeftOut::Limit),
            None => {
                let art = self.load(&name).map(|source| {
                    self.found.art.push(source);
                    self.found.art.len() - 1
                });
                self.parts.insert(key, art);
                art
            }
        };
        if let Some(target) = self.targets.get_mut(id) {
            target.art = Some(art);
        }
        art
    }

    /// Takes `bytes` of the limit on all pictures.
    fn spend(&mut self, bytes: u64) -> std::result::Result<(), LeftOut> {
        let spent = self.spent.saturating_add(bytes);
        if spent > self.limits.bytes {
            return Err(LeftOut::Limit);
        }
        self.spent = spent;
        Ok(())
    }

    /// Gives back `bytes` taken for the pixels of an image that proved damaged, or for gzip data
    /// that is left out, so that it doesn't keep out the pictures after it. No more than the limit is
    /// given back in all, which bounds what is decoded and unpacked to twice the limit.
    fn give_back(&mut self, bytes: u64) {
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
        if size > MAX_PICTURE {
            return Err(LeftOut::Limit);
        }
        self.spend(size as u64)?;
        // A part that unpacks to more than the size it gives is damaged, and isn't unpacked further.
        let bytes = zip.read(name, size).ok().flatten().ok_or(LeftOut::Unreadable)?;
        // The placed picture's name, kept as short as a font's.
        let file = font_name(&fileio::file_name(name));
        // `is_svgz` looks for the signature of gzip data, whatever it holds.
        if vectorcraft_svg::is_svgz(&bytes) {
            let bytes = self.unpacked(&bytes)?;
            let format = fileio::detect("", &bytes).filter(|f| matches!(f.id, "emf" | "wmf")).ok_or(LeftOut::Format);
            let read = format.and_then(|format| self.metafile(file, format, &bytes));
            if read.is_err() {
                self.give_back(bytes.len() as u64);
            }
            return read;
        }
        // The bytes alone tell the format: a part's name can say anything.
        let format = fileio::detect("", &bytes).ok_or(LeftOut::Format)?;
        if matches!(format.id, "emf" | "wmf" | "pict") {
            return self.metafile(file, format, &bytes);
        }
        let kind = craft_image_codecs::detect(&bytes).filter(|_| format.raster).ok_or(LeftOut::Format)?;
        let (w, h, px) = vectorcraft_doc::decode::decoded_layout(&bytes, kind).ok_or(LeftOut::Unreadable)?;
        // The renderers draw every image as RGBA.
        let pixels = u64::from(w).saturating_mul(u64::from(h)).saturating_mul(px.max(4));
        self.spend(pixels)?;
        let read = fileio::raster_image(&bytes).and_then(|mut img| {
            img.blob = links::readable(img.blob, links::kept_unread(&bytes), false)?;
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
            matches!(format.id, "png" | "jpg" | "gif" | "webp" | "tiff").then(|| vectorcraft_doc::cmyk::exif_orientation(&bytes)).flatten();
        let stored = orientation.map_or(Affine::IDENTITY, |o| unturned(o.to_exif(), natural.width(), natural.height()));
        source(file, format, Art::Image(img, clip), natural, stored, copy)
    }

    /// The metafile in the gzip data `packed`. The bytes unpacked count towards the limit on all
    /// pictures.
    fn unpacked(&mut self, packed: &[u8]) -> std::result::Result<Vec<u8>, LeftOut> {
        if self.no_metafiles || self.no_gzip {
            return Err(LeftOut::Limit);
        }
        let left = self.limits.bytes.saturating_sub(self.spent);
        let (bytes, why) = unpack(packed, left.min(MAX_PICTURE as u64));
        let size = bytes.len() as u64;
        if size > left {
            // What gzip data unpacks to is known only once it is unpacked, so none is after this.
            self.no_gzip = true;
            return Err(LeftOut::Limit);
        }
        self.spend(size)?;
        if let Some(why) = why {
            self.give_back(size);
            return Err(why);
        }
        Ok(bytes)
    }

    /// The EMF, WMF or PICT picture `bytes` as vector art, clipped to its frame.
    fn metafile(&mut self, name: String, format: &'static fileio::Format, bytes: &[u8]) -> std::result::Result<Source, LeftOut> {
        if self.no_metafiles {
            return Err(LeftOut::Limit);
        }
        // Only this format's reader is used. Others, such as that of SVG, can read files outside the
        // package.
        let file = format!("picture.{}", format.id);
        if fileio::detect(&file, bytes).is_none_or(|f| f.id != format.id) {
            return Err(LeftOut::Format);
        }
        let read = fileio::load_with(&file, bytes, &fileio::LoadOptions::default()).map_err(|_| LeftOut::Unreadable)?;
        let mut doc = read.doc;
        let frame = doc.artboards.first().map(|a| a.rect).ok_or(LeftOut::Unreadable)?;
        let layers = std::mem::take(&mut doc.layers);
        let nodes = on_artboard(&doc.symbol_boxes(), &layers, frame);
        let art = nodes.iter().map(copied_bytes).fold(0, u64::saturating_add);
        let pixels = doc.images.values().fold(0_u64, |sum, blob| {
            let (w, h) = vectorcraft_doc::header_size(&blob.bytes).unwrap_or_default();
            sum.saturating_add(u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4))
        });
        if let Err(why) = self.spend(art.saturating_add(pixels)) {
            // What a metafile draws is known only once it is read, so none is read after this one.
            self.no_metafiles = true;
            return Err(why);
        }
        for note in read.warnings {
            let note = format!("{name}: {note}");
            if self.notes.len() < MAX_NOTES && !self.notes.contains(&note) {
                self.notes.push(note);
            }
        }
        source(name, format, Art::Vector { src: Box::new(doc), nodes, clip: Some(frame) }, frame, Affine::IDENTITY, art)
    }

    /// What was left out, and the notes on the pictures' own files.
    pub(super) fn warnings(&self) -> impl Iterator<Item = String> {
        let Limits { pictures, bytes } = self.limits;
        let left_out = self.left_out.into_iter().zip(LeftOut::ALL).filter(|&(n, _)| n > 0).map(move |(n, why)| {
            let why = match why {
                LeftOut::Linked => "linked to a file outside the document".to_string(),
                LeftOut::Format => "in a format that isn't placed from a Word document".to_string(),
                LeftOut::Unreadable => "missing from the document or damaged".to_string(),
                LeftOut::Limit => format!(
                    "past the limits for a Word document (at most {pictures} pictures, {} MB in a picture's file and {} MB in all of them unpacked)",
                    MAX_PICTURE >> 20,
                    bytes >> 20
                ),
                LeftOut::Group => "inside a shape, a group or a drawing canvas".to_string(),
            };
            let (pictures, were) = if n == 1 { ("picture", "was") } else { ("pictures", "were") };
            format!("{n} {pictures} in the Word document {were} left out: {why}")
        });
        left_out.chain(self.notes.clone())
    }
}

/// The bytes unpacked of the EMF or WMF file in the gzip data `packed`, and why the file can't be
/// used, if it can't. It is unpacked no further than its first [`HEAD`] bytes when they are not a
/// metafile's, and no further than the first byte past `most` when it is larger.
///
/// Gzip data can hold several files, one after the other (RFC 1952 §2.2): data with a second one is
/// refused, since the first would be part of a picture. Other bytes after the file are ignored.
fn unpack(packed: &[u8], most: u64) -> (Vec<u8>, Option<LeftOut>) {
    let mut gzip = GzDecoder::new(packed);
    let mut bytes = vec![];
    let most_read = most.saturating_add(1);
    let mut intact = gzip.by_ref().take(HEAD.min(most_read)).read_to_end(&mut bytes).is_ok();
    if intact && vectorcraft_metafile::sniff(&bytes).is_none() {
        return (bytes, Some(LeftOut::Format));
    }
    if intact {
        let more = most_read.saturating_sub(bytes.len() as u64);
        intact = gzip.by_ref().take(more).read_to_end(&mut bytes).is_ok();
    }
    let why = if bytes.len() as u64 > most {
        Some(LeftOut::Limit)
    } else if !intact || vectorcraft_svg::is_svgz(gzip.get_ref()) {
        Some(LeftOut::Unreadable)
    } else {
        None
    };
    (bytes, why)
}

/// The art of the file `name`, whose natural box is `natural`.
fn source(name: String, format: &'static fileio::Format, art: Art, natural: Rect, stored: Affine, copy: u64) -> std::result::Result<Source, LeftOut> {
    if ![natural.width(), natural.height()].iter().all(|v| v.is_finite() && *v > 0.0) {
        return Err(LeftOut::Unreadable);
    }
    Ok(Source { loaded: Loaded { name, format, art, natural, warnings: vec![], link: None, board: None }, stored, copy })
}

/// Does the shape, group or canvas `n` hold a picture? Its text can hold one of either kind.
fn holds_picture(n: &El) -> bool {
    n.descendants().any(|d| matches!(d.name.as_str(), "pic:pic" | "v:imagedata"))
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

/// `n`'s first child element named `name`, prefix included.
fn get<'e>(n: &'e El, name: &str) -> Option<&'e El> {
    n.elements().find(|c| c.name == name)
}

/// The finite number in `n`'s attribute `name`.
fn number(n: &El, name: &str) -> Option<f64> {
    n.attr(name)?.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A length of DrawingML in points: EMUs, or a number with a unit.
fn emu(n: &El, name: &str) -> Option<f64> {
    n.attr(name).and_then(|v| measure(v, EMU)).map(|v| v / EMU)
}

/// A percentage of DrawingML as a fraction: thousandths of a percent, or a number with `%`.
fn percentage(v: &str) -> Option<f64> {
    let v = v.trim();
    let n = match v.strip_suffix('%') {
        Some(v) => v.trim().parse::<f64>().ok()? / 100.0,
        None => v.parse::<f64>().ok()? / 100_000.0,
    };
    n.is_finite().then_some(n)
}

/// A length of VML in points: pixels (96 to an inch), or a number with a unit.
fn vml_length(v: &str) -> Option<f64> {
    let v = v.trim();
    let px = v.strip_suffix("px").unwrap_or(v).trim();
    px.parse::<f64>().ok().map(|px| px * 0.75).or_else(|| measure(v, 1.0)).filter(|v| v.is_finite())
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
    use super::*;
    use crate::cmd::fileio::zip;
    use crate::tests_links::png;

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
        let (story, warnings) = super::super::import_within(zip, limits, "file.place").unwrap();
        (story.pictures.art.len(), story.pictures.shown, warnings)
    }

    /// [`placed`] of a package of [`files`].
    fn within(limits: Limits, media: &[(&str, &[u8])], shown: &[&str]) -> (usize, Vec<usize>, Vec<String>) {
        placed(&zip::store(&files(media, shown)).unwrap(), limits)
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
        let picture = |crop: f64| Picture { art: 0, size: None, crop: [crop, 0.0, 0.0, 0.0], turn: 0.0, flip: (false, false) };
        let within = |bytes: u64| Drawings::new(&archive, "word/document.xml", Limits { bytes, ..Limits::default() }, "file.place").unwrap();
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
        assert!(d.no_metafiles, "no other metafile is read");
        assert_eq!(d.spent, wmf.len() as u64, "the rest of the limit is left for images");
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
        let mut s = crate::Session::new();
        s.execute("file.new", &serde_json::json!({"width": 100, "height": 100})).unwrap();
        s.execute("shape.rectangle", &serde_json::json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        vectorcraft_metafile::export(&s.doc().unwrap().doc, page, vectorcraft_metafile::Kind::Wmf).unwrap().bytes
    }

    #[test]
    fn gzip_data_is_unpacked_only_as_far_as_its_limit() {
        let mut large = wmf();
        large.resize(1 << 20, 0);
        let packed = gzip(&large);
        assert_eq!(unpack(&packed, 1 << 20), (large.clone(), None), "exactly the limit");
        for most in [(1 << 20) - 1, 1000, 10] {
            let (bytes, why) = unpack(&packed, most);
            assert_eq!((bytes.len() as u64, why), (most + 1, Some(LeftOut::Limit)));
        }
        // The first bytes show that this is no metafile.
        for other in [vec![b' '; 1 << 20], png(300, 200, [1, 2, 3]), gzip(&wmf()), b"<svg/>".to_vec()] {
            let (bytes, why) = unpack(&gzip(&other), 1 << 20);
            assert_eq!((bytes.len(), why), (other.len().min(HEAD as usize), Some(LeftOut::Format)));
        }
    }

    #[test]
    fn damaged_gzip_data_is_refused() {
        let (file, packed) = (wmf(), gzip(&wmf()));
        let refused = |packed: &[u8]| unpack(packed, 1 << 20).1;
        assert_eq!(refused(&packed), None);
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
        assert_eq!(unpack(&[&packed[..], &[0; 9]].concat(), 1 << 20), (file, None), "bytes after the file");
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
        let within = |bytes: u64| Drawings::new(&archive, "word/document.xml", Limits { bytes, ..Limits::default() }, "file.place").unwrap();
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
        assert_eq!((d.no_gzip, d.no_metafiles), (true, false));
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
        let mut d = Drawings::new(&archive, "word/document.xml", Limits::default(), "file.place").unwrap();
        assert_eq!((d.art("a.wmz"), d.spent, d.given_back), (Err(LeftOut::Limit), packed.len() as u64, MAX_PICTURE as u64 + 1));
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
            (vml_length("96px"), vml_length("96"), vml_length("1.5in"), vml_length("10pt")),
            (Some(72.0), Some(72.0), Some(108.0), Some(10.0))
        );
        assert_eq!((vml_length("auto"), vml_length("2em")), (None, None));
        assert_eq!((vml_fraction("16384f"), vml_fraction(".25"), vml_fraction("25%"), vml_fraction("f")), (Some(0.25), Some(0.25), Some(0.25), None));
    }
}
