//! Separated images: an image whose inks come as one plate each (a DCS file placed linked), kept
//! as a TIFF of several images. The first is the composite, the plates mixed into CMYK
//! ([`Separated::composite`]), which every reader of a CMYK TIFF sees. Each later image is one
//! plate's ink amounts in grayscale (0 is no ink), with its ink's name and CMYK equivalent in its
//! ImageDescription. Print separations take each plate from these ([`Separated::coverage`]).

use std::io::Cursor;
use std::sync::Arc;

use craft_geom::PathData;
use vectorcraft_color::cms::PROCESS_PLATES;

use crate::ImageBlob;
use crate::cancel::Cancelled;
use crate::cmyk::{Inks, TooLarge};

/// Most plates a separated image holds.
pub const MAX_PLATES: usize = 64;
/// Most directories a separated image's TIFF holds: its composite and its plates.
const MAX_DIRECTORIES: usize = MAX_PLATES + 1;
/// Longest ink name kept (bytes).
pub const MAX_NAME: usize = 255;
/// Most ink amounts the plates of one image hold together (512 MB).
pub const MAX_SAMPLES: u64 = 1 << 29;
/// Most pixels a separated image has: its composite takes four bytes a pixel (256 MB) besides
/// its plates.
pub const MAX_PIXELS: u64 = 1 << 26;
/// How a plate's ImageDescription starts.
const MARK: &str = "VectorCraft plate ";
/// One plate name in hex, four decimal equivalents and the marker fit in this ASCII tag.
const MAX_PLATE_DESCRIPTION: usize = 1024;

/// How the composite's ImageDescription starts when plates were read from files of their own.
const FILES_MARK: &str = "VectorCraft plate files";
const PSD_MARK: &str = "VectorCraft PSD spot channels";
const PSD_INK_MARK: &str = "VectorCraft PSD spot equivalents";

/// An optional separate line so older readers still find the original plate-file stamps.
const HASHES_MARK: &str = "VectorCraft plate hashes";

fn valid_plate_hash(hash: &str) -> bool {
    hash.strip_prefix("img").is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A plate file of its own that a separated image was read from, as it was then: a change to it
/// changes the image as a change to the DCS file does.
#[derive(Clone, Debug, PartialEq)]
pub struct PlateFile {
    /// Its file name, in the DCS file's folder.
    pub name: String,
    /// Its size (bytes).
    pub size: u64,
    /// Its modification time (ms since the Unix epoch; 0 when the file system keeps none).
    pub modified: u64,
    /// The hash of the plate bytes, when recorded by the reader.
    pub hash: Option<String>,
}

/// `text` in hexadecimal (TIFF text is ASCII).
fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

/// The text [`hex`] wrote, of at most `max` bytes.
fn unhex(hex: &str, max: usize) -> Option<String> {
    if !hex.len().is_multiple_of(2) || hex.len() > max * 2 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect();
    String::from_utf8(bytes?).ok()
}

/// One ink's plate: its ink amounts, one byte a pixel (0 is none, 255 is solid), row by row from
/// the top.
#[derive(Clone, Debug, PartialEq)]
pub struct InkPlate {
    /// "Cyan", "Magenta", "Yellow", "Black", or a spot ink's name.
    pub name: String,
    /// The process inks the ink stands for (C, M, Y, K, 0..1): one process ink at 100% for a
    /// process plate.
    pub cmyk: [f32; 4],
    pub data: Vec<u8>,
}

impl InkPlate {
    /// Is it a spot ink's plate (not one of the four process inks)?
    pub fn spot(&self) -> bool {
        !PROCESS_PLATES.contains(&self.name.as_str())
    }
}

/// The plates of a separated image, all of one size.
#[derive(Clone, Debug, PartialEq)]
pub struct Separated {
    pub width: u32,
    pub height: u32,
    pub plates: Vec<InkPlate>,
    /// Spot equivalents in the PSD's embedded CMYK profile, when it could be used.
    psd_equivalents: Vec<(String, [f32; 4])>,
}

impl Separated {
    /// `plates` as a `width` × `height` image; `None` when there are none or more than
    /// [`MAX_PLATES`], two have the same name, a name is empty or longer than [`MAX_NAME`], a plate
    /// doesn't hold that many pixels, an equivalent isn't within 0..1, or the image is empty, has
    /// more than [`MAX_PIXELS`], or its plates together hold more than [`MAX_SAMPLES`]
    /// ([`Self::fits`]). A process plate's equivalent is its own ink.
    pub fn new(width: u32, height: u32, mut plates: Vec<InkPlate>) -> Option<Self> {
        let n = u64::from(width) * u64::from(height);
        if !Self::fits(width, height, plates.len()) {
            return None;
        }
        for p in plates.iter_mut() {
            if p.name.is_empty() || p.name.len() > MAX_NAME || p.data.len() as u64 != n {
                return None;
            }
            if let Some(j) = PROCESS_PLATES.iter().position(|q| *q == p.name) {
                p.cmyk = [0.0; 4];
                p.cmyk[j] = 1.0;
            }
            if !p.cmyk.iter().all(|v| (0.0..=1.0).contains(v)) {
                return None;
            }
        }
        let mut names = std::collections::HashSet::new();
        if !plates.iter().all(|p| names.insert(p.name.as_str())) {
            return None;
        }
        Some(Self { width, height, plates, psd_equivalents: vec![] })
    }

    /// May an image of `width` × `height` pixels hold `plates` plates? Not when it is empty, has
    /// more than [`MAX_PIXELS`], has no plate or more than [`MAX_PLATES`], or the plates
    /// together would hold more than [`MAX_SAMPLES`].
    pub fn fits(width: u32, height: u32, plates: usize) -> bool {
        let n = u64::from(width) * u64::from(height);
        n > 0 && n <= MAX_PIXELS && (1..=MAX_PLATES).contains(&plates) && n * plates as u64 <= MAX_SAMPLES
    }

    /// The plates of spot inks.
    pub fn spots(&self) -> impl Iterator<Item = &InkPlate> {
        self.plates.iter().filter(|p| p.spot())
    }

    /// Keep the PSD's profile-specific fallback equivalents alongside the display swatches.
    pub fn with_psd_equivalents(mut self, equivalents: Vec<(String, [f32; 4])>) -> Self {
        for (name, inks) in equivalents {
            if inks.iter().all(|v| (0.0..=1.0).contains(v)) && self.spots().any(|p| p.name == name) && self.psd_equivalent(&name).is_none() {
                self.psd_equivalents.push((name, inks));
            }
        }
        self
    }

    /// Whether the importer recorded the equivalents in the image's embedded CMYK space.
    pub fn has_psd_equivalents(&self) -> bool {
        !self.psd_equivalents.is_empty()
    }

    /// The fallback process inks in the embedded PSD profile, when recorded by the importer.
    pub fn psd_equivalent(&self, name: &str) -> Option<[f32; 4]> {
        self.psd_equivalents.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }

    /// The plates mixed into process inks: each plate's ink amount times its equivalent, the
    /// plates over one another as inks print (`1 − (1 − a)(1 − b)` for each process ink).
    pub fn composite(&self) -> Inks {
        self.composite_until(|| false)
    }

    /// [`Self::composite`], without ink from the first row for which `stopped` is true.
    fn composite_until(&self, stopped: impl Fn() -> bool) -> Inks {
        let mut data = vec![0u8; self.data_len() * 4];
        let equivalents = self.plates.iter().map(|p| self.psd_equivalent(&p.name).unwrap_or(p.cmyk)).collect::<Vec<_>>();
        let width = (self.width as usize).max(1);
        for (y, row) in data.chunks_mut(width * 4).enumerate() {
            if stopped() {
                break;
            }
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let mut clear = [1.0f32; 4];
                for (p, inks) in self.plates.iter().zip(&equivalents) {
                    let t = f32::from(p.data[y * width + x]) / 255.0;
                    for (c, e) in clear.iter_mut().zip(inks) {
                        *c *= 1.0 - t * e;
                    }
                }
                for (o, c) in px.iter_mut().zip(clear) {
                    *o = ((1.0 - c) * 255.0).round() as u8;
                }
            }
        }
        Inks { width: self.width, height: self.height, data }
    }

    /// The ink amounts that print on plate `plate` (a process ink's name or a spot ink's), one byte
    /// a pixel. A spot plate for which `own` is true prints on its own plate only; every other spot
    /// plate (the job prints no plate of that name) prints as its process equivalent, mixed as
    /// [`Self::composite`] mixes it. A plate name the image has no plate for, and a spot plate that
    /// prints as process, print nothing.
    pub fn coverage(&self, plate: &str, own: &dyn Fn(&str) -> bool) -> Vec<u8> {
        self.coverage_as(plate, own, &|p| p.cmyk)
    }

    /// [`Self::coverage`], a spot plate that prints as process printing as the process inks
    /// `equivalent` gives it (the document's swatch of its ink, when there is one).
    pub fn coverage_as(&self, plate: &str, own: &dyn Fn(&str) -> bool, equivalent: &dyn Fn(&InkPlate) -> [f32; 4]) -> Vec<u8> {
        let n = self.data_len();
        if let Some(j) = PROCESS_PLATES.iter().position(|q| *q == plate) {
            let mixed: Vec<(&InkPlate, f32)> = self
                .plates
                .iter()
                .filter(|p| !p.spot() || !own(&p.name))
                .map(|p| (p, if p.spot() { equivalent(p)[j].clamp(0.0, 1.0) } else { p.cmyk[j] }))
                .filter(|(_, e)| *e > 0.0)
                .collect();
            return (0..n)
                .map(|i| {
                    let clear = mixed.iter().fold(1.0f32, |c, (p, e)| c * (1.0 - f32::from(p.data[i]) / 255.0 * e));
                    ((1.0 - clear) * 255.0).round() as u8
                })
                .collect();
        }
        match self.plates.iter().find(|p| p.name == plate && p.spot() && own(&p.name)) {
            Some(p) => p.data.clone(),
            None => vec![0; n],
        }
    }

    /// Interleave the four process plates, including spots that are printed as process inks.
    pub fn process_inks(&self, own: &dyn Fn(&str) -> bool, equivalent: &dyn Fn(&InkPlate) -> [f32; 4]) -> Inks {
        let mut data = vec![0; self.data_len() * 4];
        for (index, plate) in PROCESS_PLATES.into_iter().enumerate() {
            let channel = self.coverage_as(plate, own, equivalent);
            for (pixel, amount) in data.as_chunks_mut::<4>().0.iter_mut().zip(channel) {
                pixel[index] = amount;
            }
        }
        Inks { width: self.width, height: self.height, data }
    }

    /// [`Self::coverage_as`] as a grayscale PNG, black for solid ink and white for none, as a plate
    /// prints; `None` when it can't be written.
    pub fn plate_png(&self, plate: &str, own: &dyn Fn(&str) -> bool, equivalent: &dyn Fn(&InkPlate) -> [f32; 4]) -> Option<ImageBlob> {
        self.coverage_png(self.coverage_as(plate, own, equivalent))
    }

    /// Encode one plate's coverage as grayscale, with black for solid ink.
    pub fn coverage_png(&self, mut coverage: Vec<u8>) -> Option<ImageBlob> {
        for v in &mut coverage {
            *v = 255 - *v;
        }
        let img = image::GrayImage::from_raw(self.width, self.height, coverage)?;
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        Some(ImageBlob::png(png))
    }

    fn data_len(&self) -> usize {
        self.width as usize * self.height as usize
    }
}

/// How far a tint transform may show a process ink from what the inks it stands for give together
/// ([`mixes_inks`]): two steps of an 8-bit sample.
const MIX_TOLERANCE: f32 = 2.0 / 255.0;

/// Does a file's tint transform show the ink amounts `amounts` as the inks printed together? It
/// gives the process inks `shown` for them, and each ink alone at 100 % the process inks
/// `equivalents` holds for it (all 0..1). Each process ink must lie between the inks mixed as
/// [`Separated::composite`] mixes them and their sum, at most 1: files use either, and both show
/// one ink alone the same. `false` when there isn't one equivalent per amount.
pub fn mixes_inks(amounts: &[f32], equivalents: &[[f32; 4]], shown: [f32; 4]) -> bool {
    let (mut clear, mut sum) = ([1.0f32; 4], [0.0f32; 4]);
    for (t, equivalent) in amounts.iter().zip(equivalents) {
        for ((c, s), e) in clear.iter_mut().zip(&mut sum).zip(equivalent) {
            *c *= 1.0 - t * e;
            *s += t * e;
        }
    }
    amounts.len() == equivalents.len()
        && shown.iter().zip(clear).zip(sum).all(|((v, c), s)| (1.0 - c - MIX_TOLERANCE..=s.min(1.0) + MIX_TOLERANCE).contains(v))
}

/// A plate's ImageDescription: the mark, its equivalent and its name in hexadecimal (TIFF text is
/// ASCII).
fn description(p: &InkPlate) -> String {
    format!("{MARK}{}", ink_description(&p.name, p.cmyk))
}

fn ink_description(name: &str, [c, m, y, k]: [f32; 4]) -> String {
    format!("{c} {m} {y} {k} {}", hex(name))
}

/// A plate's name and equivalent from its ImageDescription; `None` when it isn't one.
fn parse_description(s: &str) -> Option<(String, [f32; 4])> {
    parse_ink(s.strip_prefix(MARK)?)
}

fn parse_ink(s: &str) -> Option<(String, [f32; 4])> {
    let mut words = s.split(' ');
    let mut cmyk = [0.0f32; 4];
    for v in &mut cmyk {
        *v = words.next()?.parse().ok().filter(|v: &f32| v.is_finite())?;
    }
    let name = unhex(words.next()?, MAX_NAME)?;
    words.next().is_none().then_some((name, cmyk))
}

/// Longest plate file name kept (bytes).
const MAX_FILE_NAME: usize = 4096;

/// The composite's ImageDescription line for `files`: the mark, then each file's name in
/// hexadecimal, its size and its modification time.
fn files_description(files: &[PlateFile]) -> String {
    let mut out = String::from(FILES_MARK);
    for f in files.iter().take(MAX_PLATES) {
        out.push_str(&format!(" {} {} {}", hex(&f.name), f.size, f.modified));
    }
    if files.iter().take(MAX_PLATES).any(|f| f.hash.as_deref().is_some_and(valid_plate_hash)) {
        out.push('\n');
        out.push_str(HASHES_MARK);
        for f in files.iter().take(MAX_PLATES) {
            out.push(' ');
            out.push_str(f.hash.as_deref().filter(|hash| valid_plate_hash(hash)).unwrap_or("-"));
        }
    }
    out
}

/// How the composite's ImageDescription line holding the clipping path starts.
const CLIP_MARK: &str = "VectorCraft clip ";

/// Longest clipping path kept (bytes of its JSON).
const MAX_CLIP: usize = 16 << 20;

/// The maximum first-directory description, including the path, ink and linked plate metadata.
pub(crate) const MAX_DESCRIPTION: usize = MAX_CLIP * 2 + MAX_PLATES * (MAX_FILE_NAME * 2 + 48) + 128 * 1024;

fn composite_description(d: &mut crate::cmyk::ShownDecoder<'_>) -> Option<String> {
    use tiff::tags::{Tag, Type};

    let mut ifd = d.image_ifd();
    let entry = ifd.find_entry(Tag::ImageDescription)?;
    if entry.field_type() != Type::ASCII || entry.count() > MAX_DESCRIPTION as u64 {
        return None;
    }
    let mut bytes = vec![0; entry.count() as usize];
    ifd.find_tag_bytes(Tag::ImageDescription, &mut bytes, 0).ok()??;
    if bytes.last() == Some(&0) {
        bytes.pop();
    }
    String::from_utf8(bytes).ok()
}

/// The composite's ImageDescription line for clipping path `clip`: the mark, then the path's JSON
/// in hexadecimal; `None` when it is longer than [`MAX_CLIP`].
fn clip_description(clip: &PathData) -> Option<String> {
    let json = serde_json::to_string(clip).ok().filter(|j| j.len() <= MAX_CLIP)?;
    Some(format!("{CLIP_MARK}{}", hex(&json)))
}

/// The plate files of a composite's ImageDescription; none when it isn't one.
fn parse_files(s: &str) -> Vec<PlateFile> {
    let Some(rest) = s.lines().find_map(|l| l.strip_prefix(FILES_MARK)) else { return vec![] };
    let words: Vec<&str> = rest.split_ascii_whitespace().take(MAX_PLATES * 3).collect();
    let mut hashes = s.lines().find_map(|l| l.strip_prefix(HASHES_MARK)).unwrap_or_default().split_ascii_whitespace();
    words
        .chunks(3)
        .filter_map(|w| {
            // Each token belongs to one stamp even when a malformed stamp is discarded.
            let hash = hashes.next().filter(|word| valid_plate_hash(word));
            Some(PlateFile {
                name: unhex(w.first()?, MAX_FILE_NAME)?,
                size: w.get(1)?.parse().ok()?,
                modified: w.get(2)?.parse().ok()?,
                hash: hash.map(str::to_owned),
            })
        })
        .collect()
}

impl ImageBlob {
    /// A TIFF of separated image `s`: its composite in CMYK, then its plates (Deflate-compressed),
    /// declaring the resolution `ppi` when it is given and both are finite and above 0, and noting
    /// `files`, the plate files of their own the plates were read from ([`Self::plate_files`]);
    /// `None` when it can't be written.
    pub fn separated_tiff(s: &Separated, ppi: Option<(f64, f64)>, files: &[PlateFile]) -> Option<Self> {
        Self::separated_tiff_clipped(s, ppi, files, None)
    }

    /// [`Self::separated_tiff`], noting `clip` too, the clipping path its file draws it through, in
    /// its pixel space ([`Self::separated_clip`]).
    pub fn separated_tiff_clipped(s: &Separated, ppi: Option<(f64, f64)>, files: &[PlateFile], clip: Option<&PathData>) -> Option<Self> {
        Self::write_separated_tiff(s, ppi, files, clip, false, None, false)
    }

    /// [`Self::separated_tiff_clipped`] for a file that is being read: it stops between the plates, with
    /// an error, when the current job is canceled.
    pub fn separated_tiff_cancellable(
        s: &Separated,
        ppi: Option<(f64, f64)>,
        files: &[PlateFile],
        clip: Option<&PathData>,
    ) -> Result<Option<Self>, Cancelled> {
        let blob = Self::write_separated_tiff(s, ppi, files, clip, false, None, true);
        crate::cancel::check()?;
        Ok(blob)
    }

    /// A separated image read from a PSD, which can be embedded and whose clip uses even-odd fill.
    pub fn psd_separated_tiff(s: &Separated, ppi: Option<(f64, f64)>, clip: Option<&PathData>, icc: Option<&[u8]>) -> Option<Self> {
        Self::write_separated_tiff(s, ppi, &[], clip, true, icc, false)
    }

    /// [`Self::psd_separated_tiff`] for a file that is being read: it stops between the plates, with an
    /// error, when the current job is canceled.
    pub fn psd_separated_tiff_cancellable(
        s: &Separated,
        ppi: Option<(f64, f64)>,
        clip: Option<&PathData>,
        icc: Option<&[u8]>,
    ) -> Result<Option<Self>, Cancelled> {
        let blob = Self::write_separated_tiff(s, ppi, &[], clip, true, icc, true);
        crate::cancel::check()?;
        Ok(blob)
    }

    /// The TIFF of `s`. A canceled job gets `None` when `cancellable`.
    fn write_separated_tiff(
        s: &Separated,
        ppi: Option<(f64, f64)>,
        files: &[PlateFile],
        clip: Option<&PathData>,
        psd: bool,
        icc: Option<&[u8]>,
        cancellable: bool,
    ) -> Option<Self> {
        use tiff::encoder::{Compression, Rational, TiffEncoder, colortype, compression::DeflateLevel};
        use tiff::tags::{ResolutionUnit, Tag};
        let stopped = || cancellable && crate::cancel::is_cancelled();
        if stopped() {
            return None;
        }
        let ppi = ppi.filter(|(x, y)| [x, y].iter().all(|v| v.is_finite() && **v > 0.0));
        // Ten-thousandths of a pixel per inch.
        let r = |v: f64| Rational { n: (v * 10_000.0).round() as u32, d: 10_000 };
        let mut out = Cursor::new(Vec::new());
        let mut enc = TiffEncoder::new(&mut out).ok()?.with_compression(Compression::Deflate(DeflateLevel::Balanced));
        let mut img = enc.new_image::<colortype::CMYK8>(s.width, s.height).ok()?;
        if let Some(icc) = icc.filter(|icc| icc.len() <= crate::cmyk::MAX_ICC) {
            img.encoder().write_tag(Tag::IccProfile, icc).ok()?;
        }
        if let Some((x, y)) = ppi {
            img.encoder().write_tag(Tag::XResolution, r(x)).ok()?;
            img.encoder().write_tag(Tag::YResolution, r(y)).ok()?;
            img.encoder().write_tag(Tag::ResolutionUnit, ResolutionUnit::Inch).ok()?;
        }
        // Put the PSD marker first so it can be read without loading the clipping path.
        // Separate lines keep the file stamps, optional fingerprints and clipping path compatible with older readers.
        let lines: Vec<String> =
            [psd.then(|| PSD_MARK.to_string()), (!files.is_empty()).then(|| files_description(files)), clip.and_then(clip_description)]
                .into_iter()
                .flatten()
                .chain(s.psd_equivalents.iter().map(|(name, inks)| format!("{PSD_INK_MARK} {}", ink_description(name, *inks))))
                .collect();
        if !lines.is_empty() {
            img.encoder().write_tag(Tag::ImageDescription, lines.join("\n").as_str()).ok()?;
        }
        let composite = s.composite_until(stopped);
        if stopped() {
            return None;
        }
        img.write_data(&composite.data).ok()?;
        drop(composite);
        for p in &s.plates {
            if stopped() {
                return None;
            }
            // White is no ink, so a viewer that shows a plate shows it as it prints.
            let mut img = enc.new_image::<colortype::Gray8>(s.width, s.height).ok()?;
            let desc = description(p);
            if desc.len() >= MAX_PLATE_DESCRIPTION {
                return None;
            }
            img.encoder().write_tag(Tag::ImageDescription, desc.as_str()).ok()?;
            let inverted: Vec<u8> = p.data.iter().map(|v| 255 - v).collect();
            img.write_data(&inverted).ok()?;
            if cancellable {
                crate::cancel::progress_step("Reading image plates");
            }
        }
        Some(Self::new("image/tiff", out.into_inner()))
    }

    /// Whether the image stores named spot channels read from a PSD or PSB file.
    pub fn is_psd_separated(&self) -> bool {
        self.mime == "image/tiff" && is_psd_separated_tiff(&self.bytes)
    }

    /// Does the image hold plates ([`ImageBlob::separated_tiff`]), at most [`MAX_PLATES`] of them?
    /// One with more, or with more directories than its composite and [`MAX_PLATES`] plates, is the
    /// CMYK image of its composite only, as [`Self::separated`] refuses it. Reads only the TIFF's
    /// directories, at most [`MAX_DIRECTORIES`].
    pub fn is_separated(&self) -> bool {
        let Some((_, mut d)) = crate::cmyk::tiff(&self.bytes) else { return false };
        let (mut plates, mut directories) = (0usize, 1usize);
        while d.more_images() {
            directories += 1;
            if directories > MAX_DIRECTORIES || d.next_image().is_err() {
                return false;
            }
            if d.get_tag_ascii_string(tiff::tags::Tag::ImageDescription).ok().is_some_and(|s| s.starts_with(MARK)) {
                plates += 1;
                if plates > MAX_PLATES {
                    return false;
                }
            }
        }
        plates > 0
    }

    /// The plate files of their own a separated image was read from, as they were then; none for
    /// other images. Reads only the TIFF's first directory.
    pub fn plate_files(&self) -> Vec<PlateFile> {
        let Some((_, mut d)) = crate::cmyk::tiff(&self.bytes) else { return vec![] };
        composite_description(&mut d).as_deref().map(parse_files).unwrap_or_default()
    }

    /// The clipping path a separated image's file draws it through, in its pixel space, as
    /// [`Self::separated_tiff_clipped`] noted it; `None` for other images. Reads only the TIFF's
    /// first directory.
    pub fn separated_clip(&self) -> Option<PathData> {
        let (_, mut d) = crate::cmyk::tiff(&self.bytes)?;
        let text = composite_description(&mut d)?;
        let json = unhex(text.lines().find_map(|l| l.strip_prefix(CLIP_MARK))?, MAX_CLIP)?;
        serde_json::from_str(&json).ok()
    }

    /// The spot inks a separated image has plates for, each with its CMYK equivalent; none for
    /// other images. Reads only the TIFF's directories.
    pub fn spot_plates(&self) -> Vec<(String, [f32; 4])> {
        self.ink_plates().into_iter().filter(|(name, _)| !PROCESS_PLATES.contains(&name.as_str())).collect()
    }

    /// The process and spot inks a separated image has plates for, in the order of its plates, each
    /// with its CMYK equivalent; none for other images. Reads only the TIFF's directories.
    pub fn ink_plates(&self) -> Vec<(String, [f32; 4])> {
        if !self.is_separated() {
            return vec![];
        }
        let Some((_, mut d)) = crate::cmyk::tiff(&self.bytes) else { return vec![] };
        let mut inks = vec![];
        while d.more_images() && inks.len() < MAX_PLATES {
            if d.next_image().is_err() {
                break;
            }
            inks.extend(d.get_tag_ascii_string(tiff::tags::Tag::ImageDescription).ok().as_deref().and_then(parse_description));
        }
        inks
    }

    /// The plates of a separated image; `None` for other images, and ones whose plates can't be
    /// read or are larger than the free memory. The plates of the last image read are kept for the
    /// next call (print separates one image plate after plate).
    pub fn separated(&self) -> Option<Arc<Separated>> {
        self.try_separated().ok().flatten()
    }

    /// [`Self::separated`], with an error when there isn't enough memory for the plates: for callers
    /// that would otherwise show or write the image's composite in their place.
    pub fn try_separated(&self) -> Result<Option<Arc<Separated>>, TooLarge> {
        self.read_separated(false)
    }

    /// [`Self::separated`], stopping between planes if the current job is canceled, with an error
    /// when it was and when there isn't enough memory for the plates.
    pub fn separated_cancellable(&self) -> Result<Option<Arc<Separated>>, PlatesStopped> {
        crate::cancel::check().map_err(|_| PlatesStopped::Cancelled)?;
        let plates = self.read_separated(true);
        crate::cancel::check().map_err(|_| PlatesStopped::Cancelled)?;
        plates.map_err(|TooLarge| PlatesStopped::TooLarge)
    }

    fn read_separated(&self, cancellable: bool) -> Result<Option<Arc<Separated>>, TooLarge> {
        thread_local! {
            static LAST: std::cell::RefCell<Option<(String, Arc<Separated>)>> = const { std::cell::RefCell::new(None) };
        }
        if !self.is_separated() {
            return Ok(None);
        }
        let key = self.content_key();
        if let Some(cached) = LAST.with_borrow(|last| last.as_ref().filter(|(k, _)| *k == key).map(|(_, s)| s.clone())) {
            return Ok(Some(cached));
        }
        let Some(plates) = read_plates(&self.bytes, cancellable).transpose()?.map(Arc::new) else { return Ok(None) };
        LAST.with_borrow_mut(|last| *last = Some((key, plates.clone())));
        Ok(Some(plates))
    }
}

/// Why [`ImageBlob::separated_cancellable`] stopped before it had every plate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatesStopped {
    /// The job that reads them was canceled.
    Cancelled,
    /// There isn't enough memory for them ([`TooLarge`]).
    TooLarge,
}

/// Whether these bytes of an ImageDescription contain the marker of a stored spot PSD.
pub(crate) fn psd_description(bytes: &[u8]) -> bool {
    let marker = PSD_MARK.as_bytes();
    let mut lines = bytes.split(|&b| b == b'\n' || b == 0);
    match lines.next() {
        Some(line) if line == marker => true,
        // Older PSDs with a clipping path put the marker after the path.
        Some(line) if line.starts_with(CLIP_MARK.as_bytes()) => lines.any(|line| line == marker),
        _ => false,
    }
}

/// Whether the first directory identifies a TIFF as a stored PSD with spot channels.
fn is_psd_separated_tiff(bytes: &[u8]) -> bool {
    use tiff::tags::{Tag, Type};

    let Some((_, mut d)) = crate::cmyk::tiff(bytes) else { return false };
    let mut ifd = d.image_ifd();
    let Some(entry) = ifd.find_entry(Tag::ImageDescription) else { return false };
    if entry.field_type() != Type::ASCII || entry.count() > MAX_DESCRIPTION as u64 {
        return false;
    }
    let mut head = [0; PSD_MARK.len() + 1];
    let Ok(Some(n)) = ifd.find_tag_bytes(Tag::ImageDescription, &mut head, 0) else { return false };
    let header = &head[..n];
    if header.strip_prefix(PSD_MARK.as_bytes()).is_some_and(|ending| matches!(ending, b"\0" | b"\n")) {
        return true;
    }
    // Older PSDs with a clipping path put the marker after the path.
    header.starts_with(CLIP_MARK.as_bytes()) && composite_description(&mut d).is_some_and(|s| s.lines().any(|line| line == PSD_MARK))
}

/// The plates of TIFF `bytes`, each the size of its first image. An error when there isn't enough
/// memory for one.
fn read_plates(bytes: &[u8], cancellable: bool) -> Option<Result<Separated, TooLarge>> {
    let (_, mut d) = crate::cmyk::tiff(bytes)?;
    let (w, h) = d.dimensions().ok()?;
    let description = composite_description(&mut d).unwrap_or_default();
    let equivalents =
        description.lines().filter_map(|line| parse_ink(line.strip_prefix(PSD_INK_MARK)?.strip_prefix(' ')?)).take(MAX_PLATES).collect();
    let n = usize::try_from(u64::from(w) * u64::from(h)).ok()?;
    let mut plates = vec![];
    // Every plate is read: a file with more than [`MAX_PLATES`] is refused ([`Separated::fits`]),
    // not cut short, and so is one with more than [`MAX_DIRECTORIES`] directories.
    let mut directories = 1usize;
    while d.more_images() {
        if cancellable {
            crate::cancel::check().ok()?;
        }
        directories += 1;
        if directories > MAX_DIRECTORIES {
            return None;
        }
        d.next_image().ok()?;
        let Some((name, cmyk)) = d.get_tag_ascii_string(tiff::tags::Tag::ImageDescription).ok().as_deref().and_then(parse_description) else {
            continue;
        };
        // Checked before the plate is decoded.
        if d.dimensions().ok()? != (w, h) || !matches!(d.colortype().ok()?, tiff::ColorType::Gray(8)) || !Separated::fits(w, h, plates.len() + 1) {
            return None;
        }
        let mut data = match crate::cmyk::gray_samples(&mut d, n)? {
            Ok(data) => data,
            Err(e) => return Some(Err(e)),
        };
        data.iter_mut().for_each(|v| *v = 255 - *v);
        plates.push(InkPlate { name, cmyk, data });
        if cancellable {
            crate::cancel::progress_step("Reading image plates");
        }
    }
    if cancellable {
        crate::cancel::check().ok()?;
    }
    Some(Ok(Separated::new(w, h, plates)?.with_psd_equivalents(equivalents)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plate(name: &str, cmyk: [f32; 4], data: &[u8]) -> InkPlate {
        InkPlate { name: name.into(), cmyk, data: data.to_vec() }
    }

    /// Two pixels: cyan 100% and a spot ink at 50% on the first, nothing on the second.
    fn two() -> Separated {
        let plates = vec![plate("Cyan", [0.0; 4], &[255, 0]), plate("Spot Orange", [0.0, 0.6, 1.0, 0.0], &[128, 0])];
        Separated::new(2, 1, plates).unwrap()
    }

    #[test]
    fn a_canceled_plate_read_stops_before_the_next_plane_and_can_be_retried() {
        let blob = ImageBlob::separated_tiff(&two(), None, &[]).unwrap();
        let token = crate::cancel::CancelToken::new();
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink: crate::cancel::ProgressSink = {
            let token = token.clone();
            let seen = seen.clone();
            std::rc::Rc::new(move |done, _, _| {
                seen.borrow_mut().push(done);
                token.cancel();
            })
        };
        let result = crate::cancel::scope(&token, Some(sink), || blob.separated_cancellable());
        assert_eq!(result, Err(PlatesStopped::Cancelled));
        assert_eq!(*seen.borrow(), [1]);
        assert_eq!(*blob.separated().unwrap(), two());
    }

    #[test]
    fn a_canceled_plate_write_stops_before_the_next_plane() {
        let written = ImageBlob::psd_separated_tiff(&two(), None, None, None).unwrap();
        for stop_at in [1, 2] {
            let token = crate::cancel::CancelToken::new();
            let seen = std::rc::Rc::new(std::cell::Cell::new(0));
            let sink: crate::cancel::ProgressSink = {
                let (token, seen) = (token.clone(), seen.clone());
                std::rc::Rc::new(move |done, _, _| {
                    seen.set(done);
                    if done == stop_at {
                        token.cancel();
                    }
                })
            };
            let write = || ImageBlob::psd_separated_tiff_cancellable(&two(), None, None, None);
            assert_eq!(crate::cancel::scope(&token, Some(sink), write), Err(Cancelled));
            assert_eq!(seen.get(), stop_at);
            // The composite isn't mixed for a job that was canceled before, and the other writer goes on.
            let sink: crate::cancel::ProgressSink = std::rc::Rc::new(|done, _, _| panic!("plate {done} was written"));
            assert_eq!(crate::cancel::scope(&token, Some(sink), write), Err(Cancelled));
            assert_eq!(crate::cancel::scope(&token, None, || ImageBlob::psd_separated_tiff(&two(), None, None, None)).as_ref(), Some(&written));
            assert_eq!(write().unwrap().as_ref(), Some(&written));
        }
        let files = [PlateFile { name: "a.C".into(), size: 1, modified: 2, hash: None }];
        let plain = ImageBlob::separated_tiff_cancellable(&two(), Some((72.0, 72.0)), &files, None).unwrap();
        assert_eq!(plain, ImageBlob::separated_tiff(&two(), Some((72.0, 72.0)), &files));
    }

    /// Plates without the memory for one of them are refused, and read once there is enough.
    #[test]
    fn plates_without_the_memory_for_one_are_refused() {
        use crate::cmyk::with_image_room;
        let mut own = two();
        own.plates[0].data = vec![9, 90];
        let blob = ImageBlob::separated_tiff(&own, None, &[]).unwrap();
        assert_eq!(with_image_room(1, || blob.separated_cancellable()), Err(PlatesStopped::TooLarge));
        assert_eq!(with_image_room(1, || blob.try_separated()), Err(TooLarge));
        assert_eq!(with_image_room(2, || blob.separated_cancellable()).unwrap().as_deref(), Some(&own));
    }

    #[test]
    fn a_canceled_scope_keeps_default_plate_queries_available() {
        let blob = ImageBlob::separated_tiff(&two(), None, &[]).unwrap();
        let token = crate::cancel::CancelToken::new();
        token.cancel();
        let result = crate::cancel::scope(&token, None, || blob.separated());
        assert_eq!(result.as_deref(), Some(&two()));
    }

    #[test]
    fn plate_progress_counts_more_than_one_image_in_the_same_scope() {
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let counts = seen.clone();
        let sink: crate::cancel::ProgressSink = std::rc::Rc::new(move |done, _, _| counts.borrow_mut().push(done));
        let mut other = two();
        other.plates[0].data.reverse();
        let images = [ImageBlob::separated_tiff(&two(), None, &[]).unwrap(), ImageBlob::separated_tiff(&other, None, &[]).unwrap()];
        crate::cancel::scope(&crate::cancel::CancelToken::new(), Some(sink), || {
            for image in &images {
                assert!(image.separated_cancellable().unwrap().is_some());
            }
        });
        assert_eq!(*seen.borrow(), [1, 2, 3, 4]);
    }

    #[test]
    fn plates_mix_into_the_composite_as_inks_print() {
        let s = two();
        assert_eq!(s.plates[0].cmyk, [1.0, 0.0, 0.0, 0.0], "a process plate stands for its own ink");
        let c = s.composite();
        // Magenta: 0.6 × 128/255; yellow: 128/255.
        assert_eq!(&c.data[..4], &[255, 77, 128, 0]);
        assert_eq!(&c.data[4..], &[0, 0, 0, 0]);
    }

    /// Half of cyan and half of an ink of 60 % cyan and 100 % yellow: 65 % cyan mixed as the
    /// composite mixes them, 80 % added up. A transform within that range shows both inks.
    #[test]
    fn a_tint_transform_shows_the_inks_mixed_or_added_up() {
        let equivalents = [[1.0, 0.0, 0.0, 0.0], [0.6, 0.0, 1.0, 0.0]];
        let shows = |cyan: f32, yellow: f32| mixes_inks(&[0.5, 0.5], &equivalents, [cyan, 0.0, yellow, 0.0]);
        assert!(shows(0.65, 0.5), "mixed as the composite");
        assert!(shows(0.8, 0.5), "added up");
        assert!(!shows(0.5, 0.5), "the second ink left out of the cyan");
        assert!(!shows(0.9, 0.5), "more than the inks hold");
        assert!(!shows(0.65, 0.25), "a tint that isn't proportional");
        assert!(!mixes_inks(&[0.5, 0.5], &equivalents, [0.65, 0.2, 0.5, 0.0]), "an ink neither holds");
        assert!(!mixes_inks(&[0.5], &equivalents, [0.5, 0.0, 0.0, 0.0]), "an equivalent without an amount");
        // Three quarters of each add up past 1: the sum stops there.
        assert!(mixes_inks(&[0.75, 0.75], &equivalents, [1.0, 0.0, 0.75, 0.0]));
    }

    #[test]
    fn a_spot_plate_prints_on_its_own_plate_or_as_process() {
        let s = two();
        let own = |_: &str| true;
        assert_eq!(s.coverage("Spot Orange", &own), [128, 0]);
        assert_eq!(s.coverage("Magenta", &own), [0, 0], "nothing of the spot on a process plate");
        assert_eq!(s.coverage("Cyan", &own), [255, 0]);
        assert_eq!(s.coverage("Black", &own), [0, 0]);
        let process = |_: &str| false;
        assert_eq!(s.coverage("Spot Orange", &process), [0, 0]);
        assert_eq!(s.coverage("Magenta", &process), [77, 0]);
        assert_eq!(s.coverage("Yellow", &process), [128, 0]);
        assert_eq!(s.coverage("Other", &own), [0, 0]);
    }

    #[test]
    fn the_tiff_keeps_every_plate_and_shows_the_composite() {
        let s = two();
        let files = [
            PlateFile { name: "pic (1).C".into(), size: 1234, modified: 1_700_000_000_000, hash: Some(crate::links::hash_bytes(b"plate")) },
            PlateFile { name: "ü.K".into(), size: 0, modified: 0, hash: None },
        ];
        let b = ImageBlob::separated_tiff(&s, Some((300.0, 300.0)), &files).unwrap();
        assert_eq!(b.plate_files(), files);
        assert!(ImageBlob::separated_tiff(&s, None, &[]).unwrap().plate_files().is_empty());
        assert!(b.is_separated());
        assert!(b.is_cmyk(), "readers of a CMYK TIFF see the composite");
        assert_eq!(b.cmyk(), Some(s.composite()));
        assert_eq!(*b.separated().unwrap(), s);
        assert_eq!(b.spot_plates(), [("Spot Orange".to_string(), [0.0, 0.6, 1.0, 0.0])]);
        assert_eq!(b.ink_plates(), [("Cyan".to_string(), [1.0, 0.0, 0.0, 0.0]), ("Spot Orange".to_string(), [0.0, 0.6, 1.0, 0.0])]);
        assert!(ImageBlob::cmyk_tiff(&s.composite()).unwrap().ink_plates().is_empty());
        assert!(ImageBlob::cmyk_tiff(&s.composite()).unwrap().spot_plates().is_empty());
        assert!(!ImageBlob::cmyk_tiff(&s.composite()).unwrap().is_separated());
    }

    #[test]
    fn the_tiff_keeps_the_clipping_path_beside_the_plate_files() {
        let s = two();
        let clip = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 1.5, 1.0));
        let files = [PlateFile { name: "a.C".into(), size: 1, modified: 2, hash: None }];
        let b = ImageBlob::separated_tiff_clipped(&s, None, &files, Some(&clip)).unwrap();
        assert_eq!(b.separated_clip(), Some(clip.clone()));
        assert_eq!(b.plate_files(), files);
        let alone = ImageBlob::separated_tiff_clipped(&s, None, &[], Some(&clip)).unwrap();
        assert_eq!(alone.separated_clip(), Some(clip));
        assert!(alone.plate_files().is_empty());
        assert_eq!(ImageBlob::separated_tiff(&s, None, &files).unwrap().separated_clip(), None);
    }

    #[test]
    fn a_tiff_with_more_plates_than_are_read_is_refused() {
        use tiff::encoder::{TiffEncoder, colortype};
        let tiff = |plates: usize| {
            let mut out = Cursor::new(Vec::new());
            let mut enc = TiffEncoder::new(&mut out).unwrap();
            enc.write_image::<colortype::CMYK8>(1, 1, &[0, 0, 0, 0]).unwrap();
            for i in 0..plates {
                let mut img = enc.new_image::<colortype::Gray8>(1, 1).unwrap();
                img.encoder().write_tag(tiff::tags::Tag::ImageDescription, description(&plate(&format!("S{i}"), [0.0; 4], &[0])).as_str()).unwrap();
                img.write_data(&[255]).unwrap();
            }
            ImageBlob::new("image/tiff", out.into_inner())
        };
        assert_eq!(tiff(MAX_PLATES).separated().map(|s| s.plates.len()), Some(MAX_PLATES));
        let over = tiff(MAX_PLATES + 1);
        assert!(over.separated().is_none(), "not cut short to the first {MAX_PLATES}");
        assert!(!over.is_separated() && over.spot_plates().is_empty(), "the CMYK image of its composite only");
        assert!(tiff(MAX_PLATES).is_separated());
    }

    #[test]
    fn a_tiff_with_more_directories_than_a_composite_and_its_plates_is_refused() {
        use tiff::encoder::{TiffEncoder, colortype};
        let tiff = |others: usize| {
            let mut out = Cursor::new(Vec::new());
            let mut enc = TiffEncoder::new(&mut out).unwrap();
            enc.write_image::<colortype::CMYK8>(1, 1, &[0, 0, 0, 0]).unwrap();
            let mut img = enc.new_image::<colortype::Gray8>(1, 1).unwrap();
            img.encoder().write_tag(tiff::tags::Tag::ImageDescription, description(&plate("S", [0.0; 4], &[0])).as_str()).unwrap();
            img.write_data(&[255]).unwrap();
            // Directories that are not plates.
            for _ in 0..others {
                enc.write_image::<colortype::Gray8>(1, 1, &[255]).unwrap();
            }
            ImageBlob::new("image/tiff", out.into_inner())
        };
        let most = tiff(MAX_PLATES - 1);
        assert!(most.is_separated() && most.separated().is_some());
        let over = tiff(MAX_PLATES);
        assert!(!over.is_separated() && over.separated().is_none() && over.spot_plates().is_empty());
        assert!(read_plates(&over.bytes, false).is_none(), "read_plates stops at the limit too");
    }

    #[test]
    fn names_that_are_not_ascii_are_kept() {
        let s = Separated::new(1, 1, vec![plate("Grün 100 % (A)", [0.5, 0.0, 1.0, 0.0], &[9])]).unwrap();
        let b = ImageBlob::separated_tiff(&s, None, &[]).unwrap();
        assert_eq!(b.separated().unwrap().plates[0].name, "Grün 100 % (A)");
    }

    #[test]
    fn bad_plates_are_refused() {
        assert!(Separated::new(2, 1, vec![]).is_none(), "no plates");
        assert!(Separated::new(2, 1, vec![plate("Cyan", [0.0; 4], &[1])]).is_none(), "too few pixels");
        assert!(Separated::new(1, 1, vec![plate("A", [0.0; 4], &[1]), plate("A", [0.0; 4], &[1])]).is_none(), "the same name twice");
        assert!(Separated::new(1, 1, vec![plate("", [0.0; 4], &[1])]).is_none(), "no name");
        assert!(Separated::new(1, 1, vec![plate("A", [2.0, 0.0, 0.0, 0.0], &[1])]).is_none(), "equivalent past 100%");
        assert!(Separated::new(0, 1, vec![plate("A", [0.0; 4], &[])]).is_none(), "empty");
        let many: Vec<InkPlate> = (0..=MAX_PLATES).map(|i| plate(&format!("S{i}"), [0.0; 4], &[1])).collect();
        assert!(Separated::new(1, 1, many).is_none(), "too many plates");
        assert!(Separated::fits(1 << 13, 1 << 13, 8), "512 MB of ink amounts");
        assert!(!Separated::fits(1 << 13, 1 << 13, 9), "more than 512 MB together");
        assert!(!Separated::fits(1 << 14, 1 << 13, 1), "more pixels than a separated image has");
    }
}
