//! The print option classes of scripts.

use vectorcraft_js::{Data, HostError};

use super::{num, text};

pub const PRINT_COLOR_PROFILE: &[&str] = &["CUSTOMPROFILE", "PRINTERPROFILE", "OLDSTYLEPROFILE", "SOURCEPROFILE"];

pub const PRINT_COLOR_INTENT: &[&str] = &["ABSOLUTECOLORIMETRIC", "PERCEPTUALINTENT", "RELATIVECOLORIMETRIC", "SATURATIONINTENT"];

pub const PRINT_COLOR_SEPARATION_MODE: &[&str] = &["COMPOSITE", "HOSTBASEDSEPARATION", "INRIPSEPARATION"];

pub const PRINT_ORIENTATION: &[&str] = &["AUTOROTATE", "LANDSCAPE", "PORTRAIT", "REVERSELANDSCAPE", "REVERSEPORTRAIT"];

pub const PRINT_POSITION: &[&str] = &[
    "TRANSLATEBOTTOM",
    "TRANSLATEBOTTOMLEFT",
    "TRANSLATEBOTTOMRIGHT",
    "TRANSLATECENTER",
    "TRANSLATELEFT",
    "TRANSLATERIGHT",
    "TRANSLATETOP",
    "TRANSLATETOPLEFT",
    "TRANSLATETOPRIGHT",
];

pub const PRINT_TILING: &[&str] = &["TILEFULLPAGES", "TILESINGLEFULLPAGE", "TILEIMAGEABLEAREAS"];

pub const PRINT_ARTWORK_DESIGNATION: &[&str] = &["ALLLAYERS", "VISIBLELAYERS", "VISIBLEPRINTABLELAYERS"];

pub const PRINTING_BOUNDS: &[&str] = &["ARTBOARDBOUNDS", "ARTWORKBOUNDS"];

pub const PRINT_FONT_DOWNLOAD_MODE: &[&str] = &["DOWNLOADNONE", "DOWNLOADCOMPLETE", "DOWNLOADSUBSET"];

pub const FONT_SUBSTITUTION_POLICY: &[&str] = &["SUBSTITUTEDEVICE", "SUBSTITUTEOBLIQUE", "SUBSTITUTETINT"];

pub const PAGE_MARKS_TYPES: &[&str] = &["Japanese", "Roman"];

pub const PDF_OVERPRINT: &[&str] = &["DISCARDPDFOVERPRINT", "PRESERVEPDFOVERPRINT"];

pub const POSTSCRIPT_IMAGE_COMPRESSION: &[&str] = &["IMAGECOMPRESSIONNONE", "JPEG", "RLE"];

pub const POSTSCRIPT_LEVEL: &[&str] = &["PSLEVEL1", "PSLEVEL2", "PSLEVEL3"];

/// The enumerations these members use, as `dom`'s are made. `PDFOverprint` and `PageMarksTypes`
/// come from [`super::save_options::ENUMS`].
pub const ENUMS: &[(&str, &[&str])] = &[
    ("PrintColorProfile", PRINT_COLOR_PROFILE),
    ("PrintColorIntent", PRINT_COLOR_INTENT),
    ("PrintColorSeparationMode", PRINT_COLOR_SEPARATION_MODE),
    ("PrintOrientation", PRINT_ORIENTATION),
    ("PrintPosition", PRINT_POSITION),
    ("PrintTiling", PRINT_TILING),
    ("PrintArtworkDesignation", PRINT_ARTWORK_DESIGNATION),
    ("PrintingBounds", PRINTING_BOUNDS),
    ("PrintFontDownloadMode", PRINT_FONT_DOWNLOAD_MODE),
    ("FontSubstitutionPolicy", FONT_SUBSTITUTION_POLICY),
    ("PostScriptImageCompressionType", POSTSCRIPT_IMAGE_COMPRESSION),
    ("PrinterPostScriptLevelEnum", POSTSCRIPT_LEVEL),
];

/// What a property takes.
#[derive(Clone, Copy)]
pub enum Kind {
    Bool,
    /// A finite number from the first to the second.
    Number(f64, f64),
    /// A whole number from the first to the second.
    Whole(u64, u64),
    /// A paper side in points: 0 (not assigned) or a custom size from 3 to 14,400.
    PaperSize,
    Text,
    /// A value of the enumeration (its name and members); only the members in the last list are
    /// available.
    Choice(&'static str, &'static [&'static str], &'static [&'static str]),
    /// An option object of the class named.
    Child(&'static str),
    File,
}

/// The default a property reads as before it is assigned.
#[derive(Clone, Copy)]
pub enum Start {
    None,
    Bool(bool),
    Num(f64),
    Text(&'static str),
    /// An enumerated value, by its member name.
    Member(&'static str),
}

impl Start {
    pub fn value(self, kind: Kind) -> Data {
        match (self, kind) {
            (Start::Bool(b), _) => Data::Bool(b),
            (Start::Num(n), _) => num(n),
            (Start::Text(s), _) => text(s),
            (Start::Member(m), Kind::Choice(e, ..)) => text(format!("{e}.{m}")),
            _ => Data::Undefined,
        }
    }

    pub fn matches(self, kind: Kind, d: &Data) -> bool {
        match (self, d) {
            (Start::Num(a), Data::Number(b)) => a == *b,
            (Start::None, _) => false,
            _ => self.value(kind) == *d,
        }
    }
}

/// A property: its name, what it takes, its default, and whether `print` maps it.
pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    pub start: Start,
    pub mapped: bool,
}

pub const fn f(name: &'static str, kind: Kind, start: Start) -> Field {
    Field { name, kind, start, mapped: true }
}

pub const fn kept(name: &'static str, kind: Kind, start: Start) -> Field {
    Field { name, kind, start, mapped: false }
}

pub struct Class {
    pub name: &'static str,
    pub fields: &'static [Field],
}

pub const fn choice(e: &'static str, all: &'static [&'static str], ok: &'static [&'static str]) -> Kind {
    Kind::Choice(e, all, ok)
}

pub const PRINT_OPTIONS: Class = Class {
    name: "PrintOptions",
    fields: &[
        f("colorManagementOptions", Kind::Child("PrintColorManagementOptions"), Start::None),
        f("colorSeparationOptions", Kind::Child("PrintColorSeparationOptions"), Start::None),
        f("coordinateOptions", Kind::Child("PrintCoordinateOptions"), Start::None),
        f("flattenerOptions", Kind::Child("PrintFlattenerOptions"), Start::None),
        f("flattenerPreset", Kind::Text, Start::None),
        f("fontOptions", Kind::Child("PrintFontOptions"), Start::None),
        f("jobOptions", Kind::Child("PrintJobOptions"), Start::None),
        f("pageMarksOptions", Kind::Child("PrintPageMarksOptions"), Start::None),
        f("paperOptions", Kind::Child("PrintPaperOptions"), Start::None),
        f("postScriptOptions", Kind::Child("PrintPostScriptOptions"), Start::None),
        kept("PPDName", Kind::Text, Start::Text("")),
        f("printerName", Kind::Text, Start::Text("")),
        f("printPreset", Kind::Text, Start::None),
    ],
};

pub const JOB: Class = Class {
    name: "PrintJobOptions",
    fields: &[
        f("artboardRange", Kind::Text, Start::Text("1-")),
        f("bitmapResolution", Kind::Number(0.0, vectorcraft_pdf::MAX_BITMAP_RESOLUTION), Start::Num(0.0)),
        f("collate", Kind::Bool, Start::Bool(false)),
        f("copies", Kind::Whole(1, 999), Start::Num(1.0)),
        f(
            "designation",
            choice("PrintArtworkDesignation", PRINT_ARTWORK_DESIGNATION, PRINT_ARTWORK_DESIGNATION),
            Start::Member("VISIBLEPRINTABLELAYERS"),
        ),
        f("file", Kind::File, Start::None),
        kept("name", Kind::Text, Start::None),
        f("printAllArtboards", Kind::Bool, Start::Bool(true)),
        f("printArea", choice("PrintingBounds", PRINTING_BOUNDS, &["ARTBOARDBOUNDS"]), Start::Member("ARTBOARDBOUNDS")),
        f("printAsBitmap", Kind::Bool, Start::Bool(false)),
        f("reversePages", Kind::Bool, Start::Bool(false)),
    ],
};

pub const COLOR: Class = Class {
    name: "PrintColorManagementOptions",
    fields: &[
        f("colorProfileMode", choice("PrintColorProfile", PRINT_COLOR_PROFILE, &["CUSTOMPROFILE", "SOURCEPROFILE"]), Start::Member("SOURCEPROFILE")),
        f("intent", choice("PrintColorIntent", PRINT_COLOR_INTENT, PRINT_COLOR_INTENT), Start::Member("RELATIVECOLORIMETRIC")),
        f("name", Kind::Text, Start::None),
    ],
};

pub const SEPARATION: Class = Class {
    name: "PrintColorSeparationOptions",
    fields: &[
        f(
            "colorSeparationMode",
            choice("PrintColorSeparationMode", PRINT_COLOR_SEPARATION_MODE, PRINT_COLOR_SEPARATION_MODE),
            Start::Member("COMPOSITE"),
        ),
        f("convertSpotColors", Kind::Bool, Start::Bool(false)),
        kept("inkList", Kind::Text, Start::None),
        f("overPrintBlack", Kind::Bool, Start::Bool(false)),
    ],
};

pub const COORDINATE: Class = Class {
    name: "PrintCoordinateOptions",
    fields: &[
        f("emulsion", Kind::Bool, Start::Bool(false)),
        f("fitToPage", Kind::Bool, Start::Bool(false)),
        f("horizontalScale", Kind::Number(1.0, 10_000.0), Start::Num(100.0)),
        f("orientation", choice("PrintOrientation", PRINT_ORIENTATION, PRINT_ORIENTATION), Start::Member("PORTRAIT")),
        f("position", choice("PrintPosition", PRINT_POSITION, PRINT_POSITION), Start::Member("TRANSLATECENTER")),
        f("tiling", choice("PrintTiling", PRINT_TILING, PRINT_TILING), Start::Member("TILESINGLEFULLPAGE")),
        f("verticalScale", Kind::Number(1.0, 10_000.0), Start::Num(100.0)),
    ],
};

pub const FLATTENER: Class = Class {
    name: "PrintFlattenerOptions",
    fields: &[
        kept("clipComplexRegions", Kind::Bool, Start::Bool(false)),
        kept("convertStrokesToOutlines", Kind::Bool, Start::Bool(false)),
        kept("convertTextToOutlines", Kind::Bool, Start::Bool(false)),
        kept("flatteningBalance", Kind::Number(0.0, 100.0), Start::Num(100.0)),
        kept("gradientResolution", Kind::Number(1.0, 9600.0), Start::Num(300.0)),
        f("overprint", choice("PDFOverprint", PDF_OVERPRINT, PDF_OVERPRINT), Start::Member("PRESERVEPDFOVERPRINT")),
        kept("rasterizationResolution", Kind::Number(1.0, 9600.0), Start::Num(300.0)),
    ],
};

pub const FONT: Class = Class {
    name: "PrintFontOptions",
    fields: &[
        kept("downloadFonts", choice("PrintFontDownloadMode", PRINT_FONT_DOWNLOAD_MODE, &[]), Start::Member("DOWNLOADSUBSET")),
        kept("fontSubstitution", choice("FontSubstitutionPolicy", FONT_SUBSTITUTION_POLICY, &[]), Start::Member("SUBSTITUTEOBLIQUE")),
    ],
};

pub const MARKS: Class = Class {
    name: "PrintPageMarksOptions",
    fields: &[
        kept("bleedOffsetRect", Kind::Text, Start::None),
        f("colorBars", Kind::Bool, Start::Bool(false)),
        kept("marksOffsetRect", Kind::Text, Start::None),
        f("pageInfoMarks", Kind::Bool, Start::Bool(false)),
        f("pageMarksType", choice("PageMarksTypes", PAGE_MARKS_TYPES, PAGE_MARKS_TYPES), Start::Member("Roman")),
        f("registrationMarks", Kind::Bool, Start::Bool(false)),
        f("trimMarks", Kind::Bool, Start::Bool(false)),
        f("trimMarksWeight", Kind::Number(0.0, 1000.0), Start::Num(0.125)),
    ],
};

pub const PAPER: Class = Class {
    name: "PrintPaperOptions",
    fields: &[
        f("height", Kind::PaperSize, Start::Num(0.0)),
        f("name", Kind::Text, Start::None),
        kept("offset", Kind::Number(0.0, 14_400.0), Start::Num(0.0)),
        f("transverse", Kind::Bool, Start::Bool(false)),
        f("width", Kind::PaperSize, Start::Num(0.0)),
    ],
};

/// The custom paper sizes `file.print` takes, in points.
pub const MIN_PAPER: f64 = vectorcraft_pdf::MIN_PAPER_SIDE;

pub const MAX_PAPER: f64 = vectorcraft_pdf::MAX_PAPER_SIDE;

pub const POSTSCRIPT: Class = Class {
    name: "PrintPostScriptOptions",
    fields: &[
        kept("binaryPrinting", Kind::Bool, Start::Bool(false)),
        kept("compatibleShading", Kind::Bool, Start::Bool(false)),
        kept("forceContinuousTone", Kind::Bool, Start::Bool(false)),
        kept("imageCompression", choice("PostScriptImageCompressionType", POSTSCRIPT_IMAGE_COMPRESSION, &[]), Start::Member("IMAGECOMPRESSIONNONE")),
        f("negativePrinting", Kind::Bool, Start::Bool(false)),
        f("postScriptLevel", choice("PrinterPostScriptLevelEnum", POSTSCRIPT_LEVEL, &["PSLEVEL2", "PSLEVEL3"]), Start::Member("PSLEVEL2")),
        kept("shadingResolution", Kind::Number(1.0, 9600.0), Start::Num(300.0)),
    ],
};

/// The option classes, `PrintOptions` first.
pub const CLASSES: &[Class] = &[PRINT_OPTIONS, JOB, COLOR, SEPARATION, COORDINATE, FLATTENER, FONT, MARKS, PAPER, POSTSCRIPT];

pub fn class_index(name: &str) -> Option<usize> {
    CLASSES.iter().position(|c| c.name == name)
}

pub fn not_available(class: &str, name: &str) -> HostError {
    HostError::Error(format!("{class}.{name} is not available yet"))
}
