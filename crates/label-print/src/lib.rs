//! Label printing: puts a gray picture on a label as black dots and writes it as a job in a label
//! printer's language.
//!
//! [`Options::layout`] gives the size of the label in the printer's dots. The caller draws the art
//! at [`Layout::scale`] as a [`Gray`] picture, [`picture`] turns it and places it on the label as a
//! [`Bitmap`], and [`job`] writes the bitmap in the [`Language`] of the printer. [`send`] sends a
//! job over a port, and `device` (the feature of that name, desktop only) opens network and serial
//! ports.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

#[cfg(all(feature = "device", not(target_arch = "wasm32")))]
pub mod device;
mod escpos;
mod job;
pub mod send;
mod tspl;
mod zpl;

#[cfg(test)]
mod tests;

use std::ops::RangeInclusive;

pub use job::Job;

/// The millimeters in an inch.
pub const MM_PER_INCH: f64 = 25.4;
/// The points in an inch.
const PT_PER_INCH: f64 = 72.0;
/// The resolutions taken, dots per inch.
pub const DPI: RangeInclusive<f64> = 100.0..=1200.0;
/// The resolutions that label printers are sold with, and the dots per mm that their heads have.
const HEADS: [(f64, f64); 3] = [(203.0, 8.0), (300.0, 12.0), (600.0, 24.0)];
/// The label widths and lengths taken, mm.
pub const SIDE_MM: RangeInclusive<f64> = 3.0..=2000.0;
/// The gaps between labels taken, mm.
pub const GAP_MM: RangeInclusive<f64> = 0.5..=25.0;
/// The numbers of copies taken.
pub const COPIES: RangeInclusive<u32> = 1..=1000;
/// The thresholds taken: a pixel darker than the threshold prints.
pub const THRESHOLD: RangeInclusive<u8> = 1..=255;
/// The threshold when none is given: half way between black and white.
pub const DEFAULT_THRESHOLD: u8 = 128;
/// The most dots a label may have.
pub const MAX_DOTS: u64 = 64_000_000;
/// The most bytes of pictures a job may hold, where a language sends one for each copy.
const MAX_PICTURES: u64 = 64_000_000;
/// The most dots drawn for a point of the art, so that a tiny object is not drawn without limit.
const MAX_SCALE: f64 = 64.0;
/// The fewest dots drawn for a point of the art: the least that a picture can be drawn at.
const MIN_SCALE: f64 = 0.01;

/// Why a label could not be laid out or written.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("the resolution must be from 100 to 1,200 dots per inch")]
    Dpi,
    #[error("the label's width must be from 3 to 2,000 mm")]
    Width,
    #[error("the label's length must be from 3 to 2,000 mm")]
    Length,
    #[error("the gap between labels must be from 0.5 to 25 mm")]
    Gap,
    #[error("the copies must be from 1 to 1,000")]
    Copies,
    #[error("the darkness must be from {0} to {1} in this printer language")]
    Darkness(u8, u8),
    #[error("this printer language does not set the darkness")]
    NoDarkness,
    #[error("this printer language does not set how labels are separated")]
    NoStock,
    #[error("the art has no size")]
    NoArt,
    #[error("the art is {art_width:.1} × {art_length:.1} mm on the label and does not fit: fit it to the label, or use a larger label")]
    TooLarge { art_width: f64, art_length: f64 },
    #[error("the art is too large for this label")]
    TooSmallScale,
    #[error("the label is {dots} dots long and the printer language takes {most} at most: use a shorter label")]
    TooLong { dots: u32, most: u32 },
    #[error("the label has too many dots: use a smaller label or a lower resolution")]
    TooManyDots,
    #[error("the job is too large: print fewer copies at a time")]
    TooManyCopies,
    #[error("the label is blank: nothing on it is dark enough to print")]
    Blank,
}

/// A label printer language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    /// TSPL and TSPL2.
    #[default]
    Tspl,
    /// ZPL II.
    Zpl,
    /// ESC/POS raster pictures.
    EscPos,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::Tspl, Self::Zpl, Self::EscPos];

    /// The name commands and saved settings use.
    pub fn id(self) -> &'static str {
        match self {
            Self::Tspl => "tspl",
            Self::Zpl => "zpl",
            Self::EscPos => "escpos",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.id() == s)
    }

    /// The name shown.
    pub fn name(self) -> &'static str {
        match self {
            Self::Tspl => "TSPL",
            Self::Zpl => "ZPL",
            Self::EscPos => "ESC/POS",
        }
    }

    /// The darkness settings the language takes; `None` when it sets none.
    pub fn darkness(self) -> Option<RangeInclusive<u8>> {
        match self {
            Self::Tspl => Some(0..=15),
            Self::Zpl => Some(0..=30),
            Self::EscPos => None,
        }
    }

    /// Whether the language tells the printer how the labels are separated ([`Stock`]).
    pub fn sets_stock(self) -> bool {
        self != Self::EscPos
    }

    /// The longest label the language takes, in dots.
    fn max_length(self) -> u32 {
        match self {
            Self::Zpl => zpl::MAX_LENGTH,
            Self::Tspl | Self::EscPos => u32::MAX,
        }
    }
}

/// How the labels follow each other on the roll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stock {
    /// Separate labels with a gap between them.
    Gap,
    /// One unbroken strip: the printer feeds the label's length.
    Continuous,
}

impl Stock {
    pub const ALL: [Self; 2] = [Self::Gap, Self::Continuous];

    pub fn id(self) -> &'static str {
        match self {
            Self::Gap => "gap",
            Self::Continuous => "continuous",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.id() == s)
    }
}

/// How far the picture is turned on the label, clockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Turn {
    #[default]
    None,
    Right,
    Half,
    Left,
}

impl Turn {
    /// The turn by `degrees` clockwise: 0, 90, 180 or 270.
    pub fn from_degrees(degrees: f64) -> Option<Self> {
        let turns = [(0.0, Self::None), (90.0, Self::Right), (180.0, Self::Half), (270.0, Self::Left)];
        turns.into_iter().find(|(d, _)| *d == degrees).map(|(_, turn)| turn)
    }

    /// Whether the picture's width lies along the label's length.
    fn sideways(self) -> bool {
        matches!(self, Self::Right | Self::Left)
    }
}

/// How large the art prints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    /// As large as fits on the label.
    #[default]
    Fit,
    /// At its own size.
    Actual,
}

/// A label and the printer it is made for.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub language: Language,
    /// Dots per inch. 203, 300 and 600 stand for print heads of 8, 12 and 24 dots per mm.
    pub dpi: f64,
    /// The label's width, across the roll, mm.
    pub width_mm: f64,
    /// The label's length, along the roll, mm; `None`: as long as the picture.
    pub length_mm: Option<f64>,
    pub size: Size,
    pub turn: Turn,
    pub copies: u32,
    /// How dark to print, in the language's own steps ([`Language::darkness`]); `None`: as the
    /// printer is set.
    pub darkness: Option<u8>,
    /// `None`: as the printer is set.
    pub stock: Option<Stock>,
    /// The gap between separate labels, mm, where the language takes it.
    pub gap_mm: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            language: Language::default(),
            dpi: 203.0,
            width_mm: 50.0,
            length_mm: None,
            size: Size::default(),
            turn: Turn::default(),
            copies: 1,
            darkness: None,
            stock: None,
            gap_mm: 2.0,
        }
    }
}

/// The size of a label in the printer's dots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub width: u32,
    pub length: u32,
    /// The dots to draw for each point of the art.
    pub scale: f64,
}

impl Options {
    fn dots_per_mm(&self) -> f64 {
        HEADS.into_iter().find(|(dpi, _)| *dpi == self.dpi).map_or(self.dpi / MM_PER_INCH, |(_, dots)| dots)
    }

    fn check(&self) -> Result<(), Error> {
        if !DPI.contains(&self.dpi) {
            return Err(Error::Dpi);
        }
        if !SIDE_MM.contains(&self.width_mm) {
            return Err(Error::Width);
        }
        if self.length_mm.is_some_and(|l| !SIDE_MM.contains(&l)) {
            return Err(Error::Length);
        }
        if !GAP_MM.contains(&self.gap_mm) {
            return Err(Error::Gap);
        }
        if !COPIES.contains(&self.copies) {
            return Err(Error::Copies);
        }
        if let Some(darkness) = self.darkness {
            let range = self.language.darkness().ok_or(Error::NoDarkness)?;
            if !range.contains(&darkness) {
                return Err(Error::Darkness(*range.start(), *range.end()));
            }
        }
        if self.stock.is_some() && !self.language.sets_stock() {
            return Err(Error::NoStock);
        }
        Ok(())
    }

    /// The label's size in dots, and the scale to draw art of `width` × `height` points at.
    pub fn layout(&self, width: f64, height: f64) -> Result<Layout, Error> {
        self.check()?;
        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
            return Err(Error::NoArt);
        }
        let per_mm = self.dots_per_mm();
        let dots = |mm: f64| (mm * per_mm).round() as u32;
        let (label_width, label_length) = (dots(self.width_mm), self.length_mm.map(dots));
        let (across, along) = if self.turn.sideways() { (height, width) } else { (width, height) };
        let scale = match self.size {
            Size::Actual => per_mm * MM_PER_INCH / PT_PER_INCH,
            Size::Fit => {
                let by_width = f64::from(label_width) / across;
                label_length.map_or(by_width, |l| by_width.min(f64::from(l) / along)).min(MAX_SCALE)
            }
        };
        if scale < MIN_SCALE {
            return Err(Error::TooSmallScale);
        }
        let fits = |art: f64, dots: u32| (art * scale).round() <= f64::from(dots);
        if !fits(across, label_width) || label_length.is_some_and(|l| !fits(along, l)) {
            let mm = |pt: f64| pt * MM_PER_INCH / PT_PER_INCH;
            return Err(Error::TooLarge { art_width: mm(across), art_length: mm(along) });
        }
        let length = label_length.unwrap_or_else(|| ((along * scale).round() as u32).max(1));
        let most = self.language.max_length();
        if length > most {
            return Err(Error::TooLong { dots: length, most });
        }
        if u64::from(label_width) * u64::from(length) > MAX_DOTS {
            return Err(Error::TooManyDots);
        }
        Ok(Layout { width: label_width, length, scale })
    }
}

/// A gray picture, a byte a pixel in rows from the top: 0 is black and 255 white.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gray {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Gray {
    /// `None` when `pixels` does not hold `width` × `height` bytes.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        (u64::from(width) * u64::from(height) == pixels.len() as u64).then_some(Self { width, height, pixels })
    }

    fn at(&self, x: u32, y: u32) -> u8 {
        self.pixels.get(y as usize * self.width as usize + x as usize).copied().unwrap_or(u8::MAX)
    }
}

/// The dots of a label: rows from the top, each padded with white to a whole number of bytes. The
/// leftmost dot is the highest bit of a byte, and a set bit prints black.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bitmap {
    width: u32,
    length: u32,
    bits: Vec<u8>,
}

impl Bitmap {
    /// A blank label of `width` × `length` dots.
    fn blank(width: u32, length: u32) -> Self {
        Self { width, length, bits: vec![0; width.div_ceil(8) as usize * length as usize] }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn length(&self) -> u32 {
        self.length
    }

    /// The bytes of a row.
    fn row_bytes(&self) -> usize {
        self.width.div_ceil(8) as usize
    }

    /// The rows from the top.
    fn rows(&self) -> impl Iterator<Item = &[u8]> {
        self.bits.chunks(self.row_bytes().max(1))
    }

    /// Whether the dot at `x`, `y` prints black. Outside the label nothing does.
    pub fn dot(&self, x: u32, y: u32) -> bool {
        self.place(x, y).and_then(|at| self.bits.get(at)).is_some_and(|byte| byte & (0x80 >> (x % 8)) != 0)
    }

    /// The byte that holds the dot at `x`, `y`; `None` outside the label.
    fn place(&self, x: u32, y: u32) -> Option<usize> {
        (x < self.width && y < self.length).then(|| y as usize * self.row_bytes() + x as usize / 8)
    }

    /// Prints the dot at `x`, `y` black.
    fn set(&mut self, x: u32, y: u32) {
        if let Some(at) = self.place(x, y)
            && let Some(byte) = self.bits.get_mut(at)
        {
            *byte |= 0x80 >> (x % 8);
        }
    }

    /// The number of dots that print black.
    pub fn black(&self) -> u64 {
        self.bits.iter().map(|b| u64::from(b.count_ones())).sum()
    }
}

/// `art`, turned by `turn`, in the middle of the label of `layout`. Each pixel darker than
/// `threshold` prints black. Pixels past the label's edges, where the drawing's size was rounded
/// up, are left out.
pub fn picture(art: &Gray, layout: &Layout, turn: Turn, threshold: u8) -> Bitmap {
    let (w, h) = (art.width, art.height);
    let (across, along) = if turn.sideways() { (h, w) } else { (w, h) };
    let (left, top) = (layout.width.saturating_sub(across) / 2, layout.length.saturating_sub(along) / 2);
    let mut out = Bitmap::blank(layout.width, layout.length);
    for y in 0..along.min(layout.length) {
        for x in 0..across.min(layout.width) {
            let shade = match turn {
                Turn::None => art.at(x, y),
                Turn::Right => art.at(y, h - 1 - x),
                Turn::Half => art.at(w - 1 - x, h - 1 - y),
                Turn::Left => art.at(w - 1 - y, x),
            };
            if shade < threshold {
                out.set(left + x, top + y);
            }
        }
    }
    out
}

/// The job that prints `label` with `options`, whose layout it was made for. A blank label is an
/// error.
pub fn job(label: &Bitmap, options: &Options) -> Result<Job, Error> {
    options.check()?;
    if label.black() == 0 {
        return Err(Error::Blank);
    }
    match options.language {
        Language::Tspl => Ok(tspl::job(label, options)),
        Language::Zpl => Ok(zpl::job(label, options)),
        Language::EscPos if label.bits.len() as u64 * u64::from(options.copies) > MAX_PICTURES => Err(Error::TooManyCopies),
        Language::EscPos => Ok(escpos::job(label, options)),
    }
}
