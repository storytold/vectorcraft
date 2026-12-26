//! The pictures in the text of a Word document ([`super::docx`], [`super::doc`]). Each one is an
//! inline graphic of the text ([`TextRun::inline`]). The engine makes the symbols they show when it
//! places the text.

use std::collections::HashSet;

use craft_geom::PathData;
use vectorcraft_doc::{CharPosition, CharStyle, Document, InlineArt, Node, TextRun};
use vectorcraft_import::load::RasterImage;

pub use super::docx::pictures::LeftOut;
use super::{Affine, Format, Rect};

/// The engine's readers of the files that pictures show.
#[derive(Clone, Copy)]
pub struct Readers {
    /// The format of a file, told from its bytes alone.
    pub detect: fn(&[u8]) -> Option<&'static Format>,
    /// The art of the EMF, WMF or PICT file `bytes`, whose format `detect` gave.
    pub metafile: fn(&'static Format, &[u8]) -> Result<Metafile, LeftOut>,
}

/// The art of a metafile.
pub struct Metafile {
    /// The document it was read as, without its layers: the source of the art's resources.
    pub src: Box<Document>,
    /// The art that lies on `frame`.
    pub nodes: Vec<Node>,
    /// The picture's frame.
    pub frame: Rect,
    /// About how many bytes a copy of `nodes` takes.
    pub copy: u64,
    /// What reading it left out or changed.
    pub warnings: Vec<String>,
}

/// The art of a file that pictures show.
pub enum Art {
    /// An image, with the clipping path its file names, in its pixel space.
    Image(RasterImage, Option<PathData>),
    /// A metafile's objects.
    Vector {
        /// The source of the art's resources.
        src: Box<Document>,
        /// The objects, from the bottom up.
        nodes: Vec<Node>,
        /// The frame the art is clipped to.
        clip: Rect,
    },
}

/// A file's art at its natural size.
pub struct Loaded {
    /// The file name.
    pub name: String,
    /// The file's format.
    pub format: &'static Format,
    /// What the file shows.
    pub art: Art,
    /// The art's natural box.
    pub natural: Rect,
}

/// How a picture shows its art.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture {
    /// The art's number in [`Pictures::art`].
    pub art: usize,
    /// The width and height before it is turned, in points. None: the art's natural size.
    pub size: Option<(f64, f64)>,
    /// The parts of the art's width and height left out at the left, top, right and bottom. A
    /// negative one adds space.
    pub crop: [f64; 4],
    /// The clockwise turn about the center, in degrees.
    pub turn: f64,
    /// Mirrored left to right, and top to bottom.
    pub flip: (bool, bool),
    /// From 0, which shows nothing, to 1.
    pub opacity: f32,
}

/// A file that pictures show.
pub struct Source {
    /// The file's art.
    pub loaded: Loaded,
    /// Turns the art, as it is loaded, the way the file stores it: a photo is loaded as its camera
    /// was held, and a document's sizes, crops and turns are of the pixels as they are stored.
    pub stored: Affine,
    /// About how many bytes a copy of the art takes. The copies of an image share its pixels.
    pub(crate) copy: u64,
}

/// The pictures of a text.
#[derive(Default)]
pub struct Pictures {
    /// The files the pictures show, each read once.
    pub art: Vec<Source>,
    /// The different pictures.
    pub pictures: Vec<Picture>,
    /// The number in `pictures` of the picture each inline graphic of the text shows, in order.
    pub shown: Vec<usize>,
    /// The places in `shown` of the ones that are the marker of a list.
    pub markers: HashSet<usize>,
}

/// The inline graphic of a picture among text of the formatting `style`, which raises or lowers it
/// and draws no line through or under it. Its size and symbol are known when it is placed.
pub(super) fn run(style: CharStyle) -> TextRun {
    let art = InlineArt { baseline_shift: style.baseline_shift, ..InlineArt::new("") };
    let plain = CharPosition::Normal;
    TextRun::inline(art, CharStyle { baseline_shift: 0.0, underline: false, strikethrough: false, small_caps: None, position: plain, ..style })
}
