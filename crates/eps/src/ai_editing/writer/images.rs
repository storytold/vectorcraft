//! Images: embedded ones as a raster with its samples, linked ones as a placed file with a preview
//! (see [`crate::ai_editing`] for the form).

#[cfg(test)]
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect, Shape};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{FillLayer, ImageBlob, ImageObject, LinkInfo, Node, NodeKind};

use super::{Writer, Xy};
use crate::{ai_ops, ps};

pub(in crate::ai_editing) const IMAGES: &str = "images that can't be decoded or have more than 33,554,432 pixels are written as their outlines filled mid gray in the editing data for other apps";
pub(in crate::ai_editing) const IMAGE_DEPTH: &str = "images of 16 bits a channel are written at 8 bits a channel in the editing data for other apps";
pub(in crate::ai_editing) const COLORIZED: &str =
    "images colorized with a process color, and linked colorized images, are written in their own gray in the editing data for other apps";
pub(in crate::ai_editing) const LINKS_EMBEDDED: &str =
    "linked images in opacity masks, pattern tiles and symbols are written as embedded images in the editing data for other apps";

pub(in crate::ai_editing) const IMAGE_DATA: &str = "copies of images past 512 MB of image data in all are left out of the editing data for other apps, with the opacity masks and pattern tiles they are in";

/// The most bytes of image data (samples and placed files' previews) the copies of images may bring
/// the data to: half of what the reader decompresses. The first copy of each image is written past
/// it too.
const MAX_IMAGE_DATA: usize = 512 << 20;
/// What ends the `XI` line before an image's samples.
const RASTER_LEAD: &[u8] = b"\r\n";
/// The most pixels an image is written with: as many as the reader reads.
pub(super) const MAX_PIXELS: u64 = 1 << 25;
/// The longer side of a placed file's preview at most (a smaller image's preview is its own
/// pixels): the files users sent have previews 256 pixels wide.
const PREVIEW_SIDE: u32 = 256;
/// What marks a binary payload in the program text: `\u{1}`, its index, `\u{1}`
/// ([`super::super::splice`] puts the bytes in its place). Strings never hold the byte unescaped.
pub(in crate::ai_editing) const PAYLOAD: char = '\u{1}';
/// What starts the line of an image's samples: `XI` and its payload, then `%%EndData`.
pub(super) const SAMPLES_LINE: &str = "XI\u{1}";

/// An image's pixels as the data holds them, and whether it had 16 bits a channel ([`Samples::of`]).
pub(super) type Read = Arc<(Samples, bool)>;

/// The most bytes of samples a save keeps read ([`SampleCache`]): color and alpha together.
const KEPT_SAMPLE_BYTES: usize = 256 << 20;
/// The most images whose samples a save keeps read ([`SampleCache`]), those that can't be read
/// included.
const KEPT_IMAGES: usize = 256;

#[cfg(test)]
thread_local! {
    /// How many times [`Samples::of`] has read an image on this thread.
    pub(in crate::ai_editing) static SAMPLE_READS: Cell<usize> = const { Cell::new(0) };
    /// Whether [`Writer::samples`] keeps only the image read last on this thread, to compare its
    /// file with the one [`SampleCache`] gives.
    pub(in crate::ai_editing) static LAST_SAMPLES_ONLY: Cell<bool> = const { Cell::new(false) };
    /// The bytes of samples and the images [`SampleCache`] keeps at most on this thread.
    pub(in crate::ai_editing) static SAMPLE_LIMITS: Cell<(usize, usize)> = const { Cell::new((KEPT_SAMPLE_BYTES, KEPT_IMAGES)) };
    /// The most bytes of samples and images a [`SampleCache`] kept on this thread, and whether one
    /// held an image beside them.
    pub(in crate::ai_editing) static SAMPLES_KEPT: Cell<(usize, usize, bool)> = const { Cell::new((0, 0, false)) };
    /// The bytes of image data copies of images may bring the data to on this thread.
    pub(in crate::ai_editing) static IMAGE_DATA_LIMIT: Cell<usize> = const { Cell::new(MAX_IMAGE_DATA) };
}

/// The bytes of image data copies of images may bring the data to.
#[cfg(not(test))]
const fn max_image_data() -> usize {
    MAX_IMAGE_DATA
}

#[cfg(test)]
fn max_image_data() -> usize {
    IMAGE_DATA_LIMIT.with(Cell::get)
}

/// The bytes of samples and the images [`SampleCache`] keeps at most.
#[cfg(not(test))]
const fn sample_limits() -> (usize, usize) {
    (KEPT_SAMPLE_BYTES, KEPT_IMAGES)
}

#[cfg(test)]
fn sample_limits() -> (usize, usize) {
    SAMPLE_LIMITS.with(Cell::get)
}

/// The images read during a save and their pixels ([`Samples::of`], `None` when they can't be
/// read), so that an image placed again is read once: up to [`KEPT_IMAGES`] images and
/// [`KEPT_SAMPLE_BYTES`] of samples, and beside them the image read last that they have no room
/// for. An image is known by the address of its data and its MIME type; each entry keeps the
/// image, so no other data takes that address while the entry is kept.
#[derive(Default)]
pub(super) struct SampleCache {
    /// By the address of the image's data, each image with that data and its pixels.
    kept: HashMap<usize, Vec<(ImageBlob, Option<Read>)>>,
    /// How many images `kept` holds.
    images: usize,
    /// The bytes of samples `kept` holds.
    bytes: usize,
    /// The image read last that `kept` had no room for, and its pixels.
    last: Option<(ImageBlob, Option<Read>)>,
}

/// Whether `a` is the image `b`: the same data and MIME type.
fn same_image(a: &ImageBlob, b: &ImageBlob) -> bool {
    Arc::ptr_eq(&a.bytes, &b.bytes) && a.mime == b.mime
}

impl SampleCache {
    /// The pixels kept for `blob`, when it was read.
    fn get(&self, blob: &ImageBlob) -> Option<Option<Read>> {
        let kept = self.kept.get(&(Arc::as_ptr(&blob.bytes) as usize)).and_then(|v| v.iter().find(|(b, _)| same_image(b, blob)));
        kept.or(self.last.as_ref().filter(|(b, _)| same_image(b, blob))).map(|(_, read)| read.clone())
    }

    /// Keep `read`, the pixels of `blob`: with the others while both limits allow, else beside them
    /// in place of the image read last.
    fn keep(&mut self, blob: &ImageBlob, read: Option<Read>) {
        let size = read.as_deref().map_or(0, |(s, _)| s.bytes());
        let (most_bytes, most_images) = sample_limits();
        match self.bytes.checked_add(size).filter(|b| *b <= most_bytes) {
            Some(bytes) if self.images < most_images => {
                self.bytes = bytes;
                self.images += 1;
                self.kept.entry(Arc::as_ptr(&blob.bytes) as usize).or_default().push((blob.clone(), read));
            }
            _ => self.last = Some((blob.clone(), read)),
        }
        #[cfg(test)]
        SAMPLES_KEPT.with(|k| {
            let (b, n, last) = k.get();
            k.set((b.max(self.bytes), n.max(self.images), last || self.last.is_some()));
        });
    }
}

/// A copy of an image written as the part of it that its regions show ([`Writer::image`]).
pub(super) struct Windowed {
    /// Where its raster is in the body.
    at: std::ops::Range<usize>,
    /// The index of its samples in [`Writer::payloads`].
    payload: usize,
    /// The image's pixels.
    samples: Read,
    /// What places the image's whole pixel grid in the document.
    xf: Affine,
}

/// An image's pixels as the data holds them.
pub(super) struct Samples {
    /// `/DeviceGray`, `/DeviceRGB` or `/DeviceCMYK`.
    space: &'static str,
    /// The image type of `XI` (§8.1): 1 gray, 3 RGB, 4 CMYK.
    kind: u8,
    width: u32,
    height: u32,
    /// The color samples, 8 bits each, rows from the top.
    color: Vec<u8>,
    /// The alpha channel, a byte a pixel, when a pixel isn't opaque.
    alpha: Option<Vec<u8>>,
    /// The operands of `XC` that put the samples in one ink's Separation space (`1 [… (name)
    /// /Separation]`), when they are that ink's tints ([`Samples::tints`]).
    ink: Option<String>,
}

impl Samples {
    /// The pixels of `blob`: a CMYK image's ink amounts, else gray samples when every pixel is gray
    /// or RGB samples, with an alpha channel when they need one. `None` when they can't be decoded or are more than
    /// [`MAX_PIXELS`]; the flag is set when the image had 16 bits a channel.
    fn of(blob: &ImageBlob) -> Option<(Samples, bool)> {
        #[cfg(test)]
        SAMPLE_READS.with(|n| n.set(n.get() + 1));
        // The header's size is checked before the inks are decoded.
        if blob.is_cmyk()
            && blob.header_size().is_some_and(|(w, h)| u64::from(w) * u64::from(h) <= MAX_PIXELS)
            && let Some(inks) = blob.cmyk()
            && u64::from(inks.width) * u64::from(inks.height) <= MAX_PIXELS
        {
            let s = Samples { space: "/DeviceCMYK", kind: 4, width: inks.width, height: inks.height, color: inks.data, alpha: None, ink: None };
            return Some((s, blob.is_cmyk16()));
        }
        let img = super::decode_bounded(&blob.bytes, MAX_PIXELS)?;
        let deep = matches!(
            img.color(),
            image::ColorType::L16
                | image::ColorType::La16
                | image::ColorType::Rgb16
                | image::ColorType::Rgba16
                | image::ColorType::Rgb32F
                | image::ColorType::Rgba32F
        );
        let rgba = img.to_rgba8();
        // Gray when every pixel is, whatever the file's color type (an image read back from the data
        // is RGBA): the same pixels are written the same way.
        let gray = rgba.pixels().all(|p| p.0[0] == p.0[1] && p.0[1] == p.0[2]);
        let (width, height) = rgba.dimensions();
        if width == 0 || height == 0 {
            return None;
        }
        let opaque = rgba.pixels().all(|p| p.0[3] == 255);
        let alpha = (!opaque).then(|| rgba.pixels().map(|p| p.0[3]).collect());
        let color = if gray { rgba.pixels().map(|p| p.0[0]).collect() } else { rgba.pixels().flat_map(|p| [p.0[0], p.0[1], p.0[2]]).collect() };
        let (space, kind) = if gray { ("/DeviceGray", 1) } else { ("/DeviceRGB", 3) };
        Some((Samples { space, kind, width, height, color, alpha, ink: None }, deep))
    }

    /// These gray or RGB pixels as the tints of the ink `ink` (the operands of `XC`) at `tint`: how
    /// much of the ink each pixel lays, 255 at 100 %, as a colorize color covers it (255 minus the
    /// pixel's luminance, [`ImageBlob::coverage`]) times `tint`. The alpha channel stays as it is.
    /// `None` for CMYK samples.
    fn tints(&self, ink: String, tint: f32) -> Option<Samples> {
        let n = match self.kind {
            1 => 1,
            3 => 3,
            _ => return None,
        };
        let tint = tint.clamp(0.0, 1.0);
        let color = self
            .color
            .chunks_exact(n)
            .map(|p| {
                let luma = match p {
                    [g] => f32::from(*g),
                    [r, g, b] => 0.2126 * f32::from(*r) + 0.7152 * f32::from(*g) + 0.0722 * f32::from(*b),
                    _ => 255.0,
                };
                ((255.0 - luma).clamp(0.0, 255.0) * tint).round() as u8
            })
            .collect();
        Some(Samples { space: "/DeviceGray", kind: 1, width: self.width, height: self.height, color, alpha: self.alpha.clone(), ink: Some(ink) })
    }

    /// The bytes of these samples, color and alpha together.
    fn bytes(&self) -> usize {
        self.color.len().saturating_add(self.alpha.as_ref().map_or(0, Vec::len))
    }

    /// The bytes that `pixels` pixels of these samples take.
    fn bytes_of(&self, pixels: usize) -> usize {
        pixels.saturating_mul(usize::from(self.kind) + usize::from(self.alpha.is_some()))
    }

    /// Whether every pixel is opaque.
    pub(super) fn opaque(&self) -> bool {
        self.alpha.is_none()
    }

    /// The pixels of `window` (`[x0, y0, x1, y1]`, within the image) alone.
    fn window(&self, window: [u32; 4]) -> Samples {
        let [x0, y0, x1, y1] = window;
        Samples {
            space: self.space,
            kind: self.kind,
            width: x1 - x0,
            height: y1 - y0,
            color: ai_ops::window_samples(&self.color, self.width, usize::from(self.kind), window),
            alpha: self.alpha.as_ref().map(|a| ai_ops::window_samples(a, self.width, 1, window)),
            ink: self.ink.clone(),
        }
    }

    /// `XI`'s fourth flag as the files users sent have it: 0 gray, 1 RGB, 2 CMYK, 16 more with an
    /// alpha channel.
    fn reserved(&self) -> u8 {
        let space = match self.kind {
            1 => 0,
            4 => 2,
            _ => 1,
        };
        space + if self.alpha.is_some() { 16 } else { 0 }
    }
}

impl Writer<'_> {
    /// Whether [`Self::image`] can read `im`'s pixels, rather than write its gray outline.
    pub(super) fn image_readable(&mut self, im: &ImageObject) -> bool {
        let doc = self.doc;
        doc.image_blob(im).and_then(|b| self.samples(b)).is_some()
    }

    /// Image object `im` of node `n`, of transparency `xy`: embedded, a raster ([`Self::raster`]); linked, a
    /// placed file with a preview ([`Self::placed_file`]), except in a part of the data written on
    /// `%_` lines (other than a styled object's copy on the layers, [`Self::styled_object`]) and in
    /// a symbol's art. One whose pixels can't be read is its outline filled mid gray. Where the art is
    /// cut to a clipping path, the image is in a clipping group of that path; a raster of pixels
    /// written whole already is then the part of them that the path shows ([`ai_ops::image_window`]).
    /// An embedded image colorized with a spot ink or Registration is written in that ink's
    /// Separation space ([`Self::inked`]), with the overprint of its color.
    /// A copy of an image written already is left out where its pixels would go past the limit on
    /// image data ([`Self::image_data_fits`]), except in a styled image, which is written or left
    /// out as a whole ([`Self::styled_image_fits`]).
    /// True when the image is written as an image.
    pub(super) fn image(&mut self, n: &Node, im: &ImageObject, xy: Xy) -> bool {
        let doc = self.doc;
        let blob = doc.image_blob(im);
        let read = blob.and_then(|b| self.samples(b));
        let placed = im.link.is_some() && (self.hidden == 0 || self.styled_copy) && !self.in_symbol;
        let inked = match (&read, blob) {
            (Some(read), Some(blob)) => self.inked(n, blob, read, placed),
            _ => None,
        };
        let read = inked.or(read);
        let Some((samples, deep)) = read.as_deref() else {
            let bounds = PathData::from_bezpath(&(im.xf * Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)).to_path(0.1)));
            self.warn(IMAGES);
            self.fill_object(&bounds, FillRule::NonZero, &FillLayer::new(Paint::solid(Color::gray(0.5))), xy);
            return false;
        };
        // A region that has nothing left hides the image.
        if self.clip.as_ref().is_some_and(|c| c.subpaths.iter().all(|sp| sp.anchors.is_empty())) {
            return false;
        }
        // The object places the image's own pixel grid (its width × height) wherever the file's is.
        let fit =
            Affine::scale_non_uniform(f64::from(im.width.max(1)) / f64::from(samples.width), f64::from(im.height.max(1)) / f64::from(samples.height));
        let data = blob.map(|b| &b.bytes);
        let copied = self.image_written(data, placed);
        // An image written whole already: the part its region shows, placed where it is in the image
        // (the pieces of a warped image each show a small part of the same one). An object's
        // editable original (on `%_` lines) and an image in an opacity mask's art are written whole.
        let window = (copied && !placed && self.hidden == 0)
            .then(|| {
                let clips: Vec<_> = self.shown.iter().cloned().chain(self.clip.iter().map(PathData::to_bezpath)).collect();
                ai_ops::image_window(&clips, im.xf * fit, (samples.width, samples.height))
            })
            .flatten();
        let bytes = match window {
            _ if placed => preview_bytes(samples),
            Some([x0, y0, x1, y1]) => RASTER_LEAD.len() + samples.bytes_of((x1 - x0) as usize * (y1 - y0) as usize),
            None => RASTER_LEAD.len() + samples.bytes(),
        };
        if copied && !self.images_fit && !self.image_data_fits(bytes) {
            return false;
        }
        // The image, and where it is cut, the clipping group and its clipping path.
        let clipping = self.clip.as_ref().map_or(0, |c| 1 + super::object_count(c.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count()));
        if !self.take_objects(1 + clipping) {
            return false;
        }
        if *deep {
            self.warn(IMAGE_DEPTH);
        }
        let cut = self.clip.take();
        let at_q = (self.state, self.gs);
        if cut.is_some() {
            self.line("q");
        }
        self.set_object_xy(xy.object());
        // The reader takes an ink image's overprint from the fill's (`O`) in force.
        if samples.ink.is_some() {
            self.line(if n.colorize_overprints() { "1 O" } else { "0 O" });
        }
        match &im.link {
            Some(link) if placed => {
                // Cut to a region, the placed file is in a clipping group.
                self.placed = cut.is_none();
                if let Some(d) = data {
                    // `placed_file` adds the preview as the next payload.
                    let next = self.payloads.len();
                    self.placed_images.entry(Arc::as_ptr(d) as usize).or_insert_with(|| (d.clone(), next));
                }
                self.placed_file(link, samples, (im.width.max(1), im.height.max(1)), im.xf);
            }
            other => {
                if other.is_some() {
                    self.warn(LINKS_EMBEDDED);
                }
                match (window, &read) {
                    (Some(window), Some(read)) => {
                        let at = self.body.len();
                        self.raster(&samples.window(window), im.xf * fit * Affine::translate((f64::from(window[0]), f64::from(window[1]))));
                        self.windowed =
                            Some(Windowed { at: at..self.body.len(), payload: self.payloads.len() - 1, samples: read.clone(), xf: im.xf * fit });
                    }
                    _ => {
                        if let Some(d) = data {
                            // `raster` adds the samples as the next payload. A copy written whole on
                            // `%_` lines after an earlier whole copy keeps the earlier one's entry.
                            let next = self.payloads.len();
                            self.whole_images.entry(Arc::as_ptr(d) as usize).or_insert_with(|| (d.clone(), next));
                        }
                        self.raster(samples, im.xf * fit);
                    }
                }
            }
        }
        if let Some(region) = &cut {
            self.line("0 XR");
            // Several subpaths clip as one compound path (`*u` … `*U`), as a clipping group's do.
            let subpaths: Vec<_> = region.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).collect();
            let several = subpaths.len() > 1;
            if several {
                self.line("*u");
            }
            for sp in subpaths {
                crate::ai_ops::subpath(&mut self.body, self.to_art, sp);
                self.line("h\nW\nn");
            }
            if several {
                self.line("*U");
            }
            (self.state, self.gs) = at_q;
            self.end_group("Q", Xy::PLAIN);
        }
        self.clip = cut;
        true
    }

    /// An embedded image whose pixels `xf` places in the document: `%AI5_File:`,
    /// `%AI5_BeginRaster`, `() 1 XG` (no file), the color space `XN`, `[matrix] w h 0 Xh`,
    /// `[matrix] 0 0 w h w h 8 type alpha reserved 1 0 4 4 0 0`, or for an ink's tints its
    /// Separation space `XC` and 3 in place of both zeros (in the files users sent, 3 marks samples
    /// that are the ink's tints, 255 at 100 %, and 2 the gray the ink shows; a reader that reads
    /// every `XC` image as tints and one that tells 2 from 3 both read these back the same way),
    /// `%%BeginData:` counting `XI`, its
    /// line end and the color samples, `XI`, the color samples then the alpha channel in binary,
    /// `%%EndData`, `XH`, `%AI5_EndRaster`, `N`. The matrix is an art-space matrix applied to the
    /// pixels with their rows running downwards, `(u, -v)`, as §8.1's image matrix; in a symbol's
    /// art (outside a pattern's tile in it), a matrix in the canvas's space turned y up about art
    /// space's origin there, as an instance's matrix in it is. In a pattern's tile it is in the
    /// canvas's space turned y up about art space's origin as well, reached from the tile's own y-down
    /// space ([`Self::tile_grad_space`]), as the reader takes it.
    fn raster(&mut self, s: &Samples, xf: Affine) {
        let space = if !self.defining.is_empty() {
            self.tile_grad_space
        } else if self.in_symbol {
            self.instance_space
        } else {
            self.to_art
        };
        let m = matrix(space * xf * Affine::FLIP_Y);
        let (w, h) = (s.width, s.height);
        let alpha = u8::from(s.alpha.is_some());
        let mut payload = Vec::with_capacity(2 + s.color.len() + s.alpha.as_ref().map_or(0, Vec::len));
        payload.extend_from_slice(RASTER_LEAD);
        payload.extend_from_slice(&s.color);
        if let Some(a) = &s.alpha {
            payload.extend_from_slice(a);
        }
        let mark = self.payload(payload);
        let (space, flag) = match &s.ink {
            Some(ink) => (format!("{ink} XC"), 3),
            None => (format!("{} XN", s.space), 0),
        };
        let _ = writeln!(
            self.body,
            "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n{space}\n{m} {w} {h} {flag} Xh\n{m} 0 0 {w} {h} {w} {h} 8 {} {alpha} {} 1 {flag} 4 4 0 0\n%%BeginData: {}\nXI{mark}%%EndData\nXH\n%AI5_EndRaster\nN",
            s.kind,
            s.reserved(),
            // `XI`, CR LF.
            4 + s.color.len(),
        );
    }

    /// The pixels `read` of image `blob` of node `n` as the tints of the ink that colorizes `n`
    /// ([`Samples::tints`]): a spot ink or Registration, as the PDF part writes the image in it, when
    /// the pixels take the color ([`ImageBlob::takes_colorize`]). `None` for an image not colorized;
    /// also, with a warning, for one colorized with another color (the data has no Separation space
    /// the reader reads for it), with CMYK pixels, or `placed` as a linked file, which keeps no ink.
    /// The last one made is kept for the next copy of the same pixels in the same ink.
    fn inked(&mut self, n: &Node, blob: &ImageBlob, read: &Read, placed: bool) -> Option<Read> {
        let paint = n.extras().colorize.as_deref().filter(|p| matches!(p, Paint::Solid { .. }) && blob.takes_colorize())?;
        let tinted = self.separation(paint).filter(|_| !placed);
        let Some((ink, tint)) = tinted else {
            self.warn(COLORIZED);
            return None;
        };
        if let Some((from, key, inked)) = &self.last_inked
            && Arc::ptr_eq(from, read)
            && *key == (ink.clone(), tint.to_bits())
        {
            return Some(inked.clone());
        }
        let Some(samples) = read.0.tints(ink.clone(), tint) else {
            self.warn(COLORIZED);
            return None;
        };
        let inked = Arc::new((samples, read.1));
        self.last_inked = Some((read.clone(), (ink, tint.to_bits()), inked.clone()));
        Some(inked)
    }

    /// The operands of `XC` for solid paint `p`'s ink (`1 [c m y k /DeviceCMYK (name) /Separation]`
    /// for a CMYK spot color, the RGB values with `/DeviceRGB` for another, Registration's in every
    /// process ink) and the tint of it `p` paints. `None` for a color that isn't a spot color or
    /// Registration.
    fn separation(&self, p: &Paint) -> Option<(String, f32)> {
        let Paint::Solid { swatch: Some(name), tint, .. } = p else { return None };
        let mut s = String::from("1 [");
        if name == REGISTRATION {
            s.push_str("1 1 1 1 /DeviceCMYK ");
        } else {
            let sw = self.doc.swatch(name).filter(|s| s.spot)?;
            let Paint::Solid { color: full, swatch: None, .. } = sw.paint else { return None };
            match ai_ops::as_written(full) {
                Color::Cmyk { c, m, y, k } => {
                    ps::push_nums(&mut s, &[c, m, y, k].map(|v| f64::from(v.clamp(0.0, 1.0))));
                    s.push_str("/DeviceCMYK ");
                }
                other => {
                    ps::push_nums(&mut s, &ai_ops::rgb_values(other).map(f64::from));
                    s.push_str("/DeviceRGB ");
                }
            }
        }
        s.push_str(&ps::bytes(name.as_bytes()));
        s.push_str(" /Separation]");
        Some((s, *tint))
    }

    /// A linked image whose pixels `xf` places in the document: `%AI5_BeginPlace`,
    /// `%%FileType: 1`, `[matrix] llx lly urx ury 4 4 0` and the file's path with `` ` ``,
    /// `%%IncludeFile:` and the path, the folder relative to the document's between
    /// `%AI28_BeginPlacedRelativePath` and its end (`()` for the document's own folder), the preview between
    /// `%AI26_BeginPlacedObjectPreview` and its end (`w h rowBytes 32 17 ` and rows of
    /// premultiplied ARGB, the top one first, of the pixels `s`), `~`, `%AI5_EndPlace`. The box is
    /// as large as the file has pixels (`w` × `h`, the object's pixel grid, which `xf` places in the
    /// document), at art space's origin on the canvas (y down); the matrix takes it from there into
    /// art space. Each marked part newer releases read is in versioned content, as in the files
    /// users sent.
    fn placed_file(&mut self, link: &LinkInfo, s: &Samples, (w, h): (u32, u32), xf: Affine) {
        let (x, y) = self.canvas_origin;
        let m = matrix(self.to_art * xf * Affine::translate((-x, -y)));
        let (w, h) = (f64::from(w), f64::from(h));
        let path = ps::bytes(link.path.as_bytes());
        let _ = write!(self.body, "%AI5_BeginPlace\n%%FileType: 1\n{m} ");
        ps::push_nums(&mut self.body, &[x, y, x + w, y + h, 4.0, 4.0, 0.0]);
        self.body.pop();
        let _ = writeln!(self.body, "\n{path}`");
        if !link.path.chars().any(char::is_control) {
            let _ = writeln!(self.body, "%%IncludeFile:{}", link.path);
        }
        // The section holds a folder only, the file's name comes from the path: a relative path to a
        // file of another name isn't written. On Windows and macOS, whose file names ignore letter
        // case, names that differ only in case are the same file.
        let same_name = |r: &&str| r.rsplit(['/', '\\']).next().is_some_and(|n| same_file_name(n, link.name()));
        if let Some(folder) = link.relative.as_deref().filter(same_name).map(relative_folder) {
            let _ = writeln!(
                self.body,
                "%AI17_Begin_Content_if_version_gt:24 12\n%AI28_BeginPlacedRelativePath\n{}\n%AI28_EndPlacedRelativePath\n%AI17_Alternate_Content\n%AI17_End_Versioned_Content",
                ps::bytes(folder.as_bytes())
            );
        }
        let (pw, ph, rows) = preview(s);
        let mark = self.payload(rows);
        let _ = writeln!(
            self.body,
            "%AI17_Begin_Content_if_version_gt:24 5\n%AI26_BeginPlacedObjectPreview\n{pw} {ph} {} 32 17 {mark}\n%AI26_EndPlacedObjectPreview\n%AI17_End_Versioned_Content\n~\n%AI5_EndPlace",
            pw * 4
        );
    }

    /// The pixels of `blob` ([`Samples::of`]), read once in a save for each image the
    /// [`SampleCache`] has room for.
    pub(super) fn samples(&mut self, blob: &ImageBlob) -> Option<Read> {
        #[cfg(test)]
        if LAST_SAMPLES_ONLY.with(Cell::get) {
            if let Some((last, read)) = &self.read_samples.last
                && Arc::ptr_eq(&last.bytes, &blob.bytes)
                && last.mime == blob.mime
            {
                return read.clone();
            }
            let read = Samples::of(blob).map(Arc::new);
            self.read_samples.last = Some((blob.clone(), read.clone()));
            return read;
        }
        if let Some(read) = self.read_samples.get(blob) {
            return read;
        }
        let read = Samples::of(blob).map(Arc::new);
        self.read_samples.keep(blob, read.clone());
        read
    }

    /// Whether the image whose data is `data` is written already: whole ([`Writer::whole_images`]),
    /// or when `placed`, as a placed file ([`Writer::placed_images`]).
    fn image_written(&self, data: Option<&Arc<Vec<u8>>>, placed: bool) -> bool {
        let written = if placed { &self.placed_images } else { &self.whole_images };
        data.is_some_and(|d| written.contains_key(&(Arc::as_ptr(d) as usize)))
    }

    /// Whether one more copy of an image, of `bytes`, stays within [`MAX_IMAGE_DATA`] with the image
    /// data written so far. Past it the copy is left out, with a warning: the art it is in is not
    /// whole ([`Writer::left_out_since`]).
    fn image_data_fits(&mut self, bytes: usize) -> bool {
        if self.payload_bytes.saturating_add(bytes) <= max_image_data() {
            return true;
        }
        self.warn(IMAGE_DATA);
        self.left_out += 1;
        false
    }

    /// Whether image `im`, about to be written with its art style, may be written with the images of
    /// its drawn `look` and the copy of its own pixels on `%_` lines ([`Self::image_data_fits`]).
    /// The look's pieces of one image count as one whole copy when written as the parts they show.
    /// Pieces written as placed files each count with their whole preview.
    /// An image not written yet is written whatever its size, as the first copy of any image is.
    pub(super) fn styled_image_fits(&mut self, im: &ImageObject, look: &Node) -> bool {
        let doc = self.doc;
        let placed = im.link.is_some() && self.hidden == 0 && !self.in_symbol;
        if !self.image_written(doc.image_blob(im).map(|b| &b.bytes), placed) {
            return true;
        }
        let mut images = vec![];
        look.walk(&mut |n| {
            if let NodeKind::Image(shown) = &n.kind {
                images.push(doc.shown_image(n, shown));
            }
        });
        let mut counted = HashSet::new();
        let mut bytes = self.image_bytes(im);
        for shown in &images {
            let placed = shown.link.is_some() && (self.hidden == 0 || self.styled_copy) && !self.in_symbol;
            if placed || doc.image_blob(shown).is_some_and(|b| counted.insert(Arc::as_ptr(&b.bytes) as usize)) {
                bytes = bytes.saturating_add(self.image_bytes(shown));
            }
        }
        self.image_data_fits(bytes)
    }

    /// The bytes image `im` adds to the image data, written whole here: as a placed file's preview
    /// for a linked image on the layers, else its samples.
    fn image_bytes(&mut self, im: &ImageObject) -> usize {
        let placed = im.link.is_some() && self.hidden == 0 && !self.in_symbol;
        let doc = self.doc;
        let Some(read) = doc.image_blob(im).and_then(|b| self.samples(b)) else { return 0 };
        if placed { preview_bytes(&read.0) } else { RASTER_LEAD.len() + read.0.bytes() }
    }

    /// The copy `w`, written as a window, written whole in its place, with fresh samples; its
    /// window's samples are emptied. Where the whole copy would go past the limit on image data
    /// ([`Self::image_data_fits`]), the window stays.
    pub(super) fn write_whole(&mut self, w: Windowed) {
        let window = self.payloads.get(w.payload).map_or(0, Vec::len);
        if !self.image_data_fits((RASTER_LEAD.len() + w.samples.0.bytes()).saturating_sub(window)) {
            return;
        }
        let tail = self.body.split_off(w.at.end);
        self.body.truncate(w.at.start);
        if let Some(p) = self.payloads.get_mut(w.payload) {
            self.payload_bytes -= std::mem::take(p).len();
        }
        self.raster(&w.samples.0, w.xf);
        self.body.push_str(&tail);
    }

    /// Keep `bytes` to go in the program where the mark this returns is.
    fn payload(&mut self, bytes: Vec<u8>) -> String {
        self.payload_bytes += bytes.len();
        self.payloads.push(bytes);
        format!("{PAYLOAD}{}{PAYLOAD}", self.payloads.len() - 1)
    }
}

/// `[a b c d tx ty]`, each number to ten decimals ([`ps::num`] writes four).
pub(super) fn matrix(m: Affine) -> String {
    let n: Vec<String> = m.as_coeffs().iter().map(|v| precise(*v)).collect();
    format!("[{}]", n.join(" "))
}

/// `v` rounded to ten decimals, without trailing zeros (0 when not finite).
pub(super) fn precise(v: f64) -> String {
    let r = (v * 1e10).round() / 1e10;
    if !r.is_finite() {
        return if v.is_finite() { format!("{}", v + 0.0) } else { "0".into() };
    }
    format!("{}", r + 0.0)
}

/// The folder of a path relative to the document's (`src/checker.png` → `src/`); empty when the file
/// is in the document's own folder. `\` separators are read as `/`.
fn relative_folder(relative: &str) -> String {
    match relative.replace('\\', "/").rsplit_once('/') {
        Some((folder, _)) if !folder.is_empty() => format!("{folder}/"),
        _ => String::new(),
    }
}

/// Do file names `a` and `b` name the same file in one folder: equal, or on Windows and macOS equal
/// but for letter case?
fn same_file_name(a: &str, b: &str) -> bool {
    a == b || (cfg!(any(windows, target_os = "macos")) && a.to_lowercase() == b.to_lowercase())
}

/// The width and height of a placed file's preview of `s` ([`preview`]).
fn preview_size(s: &Samples) -> (u32, u32) {
    let longer = s.width.max(s.height);
    if longer <= PREVIEW_SIDE {
        return (s.width, s.height);
    }
    let k = f64::from(PREVIEW_SIDE) / f64::from(longer);
    let side = |v: u32| ((f64::from(v) * k).round() as u32).clamp(1, PREVIEW_SIDE);
    (side(s.width), side(s.height))
}

/// The bytes of a placed file's preview of `s` ([`preview`]).
fn preview_bytes(s: &Samples) -> usize {
    let (w, h) = preview_size(s);
    4 * w as usize * h as usize
}

/// A placed file's preview of `s`: its width, height and rows of premultiplied ARGB, the top one
/// first; the image's own pixels when neither side is longer than [`PREVIEW_SIDE`], else scaled
/// down to it, each preview pixel the average of the premultiplied pixels it covers.
fn preview(s: &Samples) -> (u32, u32, Vec<u8>) {
    let (w, h) = (u64::from(s.width), u64::from(s.height));
    let (pw, ph) = preview_size(s);
    let n = usize::from(channels(s.kind));
    let cmyk_memo = std::cell::RefCell::new(std::collections::HashMap::new());
    // Pixel `i` premultiplied: r, g, b, a.
    let pixel = |i: usize| -> [u64; 4] {
        let c = |k: usize| s.color.get(i * n + k).copied().unwrap_or(0);
        let rgb = match s.kind {
            1 => [c(0); 3],
            4 => {
                let mut memo = cmyk_memo.borrow_mut();
                if memo.len() > 1 << 16 {
                    memo.clear();
                }
                *memo.entry([c(0), c(1), c(2), c(3)]).or_insert_with(|| {
                    let f = |v: u8| f32::from(v) / 255.0;
                    let [r, g, b, _] = Color::cmyk(f(c(0)), f(c(1)), f(c(2)), f(c(3))).to_rgba8(1.0);
                    [r, g, b]
                })
            }
            _ => [c(0), c(1), c(2)],
        };
        let a = u64::from(s.alpha.as_ref().and_then(|a| a.get(i)).copied().unwrap_or(255));
        let pre = |v: u8| (u64::from(v) * a + 127) / 255;
        [pre(rgb[0]), pre(rgb[1]), pre(rgb[2]), a]
    };
    let (pw64, ph64) = (u64::from(pw), u64::from(ph));
    let mut rows = Vec::with_capacity((pw64 * ph64 * 4) as usize);
    for py in 0..ph64 {
        let (y0, y1) = (py * h / ph64, ((py + 1) * h / ph64).max(py * h / ph64 + 1));
        for px in 0..pw64 {
            let (x0, x1) = (px * w / pw64, ((px + 1) * w / pw64).max(px * w / pw64 + 1));
            let mut sum = [0u64; 4];
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let p = pixel((y * w + x) as usize);
                    for (t, v) in sum.iter_mut().zip(p) {
                        *t += v;
                    }
                }
            }
            let count = ((y1.min(h) - y0) * (x1.min(w) - x0)).max(1);
            let [r, g, b, a] = sum.map(|t| ((t + count / 2) / count).min(255) as u8);
            rows.extend_from_slice(&[a, r, g, b]);
        }
    }
    (pw, ph, rows)
}

/// The samples a pixel of image type `kind` has.
fn channels(kind: u8) -> u8 {
    match kind {
        1 => 1,
        4 => 4,
        _ => 3,
    }
}
