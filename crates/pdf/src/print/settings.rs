//! The Print dialog's model ([`PrintSettings`]): camelCase JSON whose every field is optional and
//! falls back to its default, the checks that refuse values out of range, and the inks of a
//! separation ([`PrintInk`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use vectorcraft_color::cms::{self, Intent, ProfileKind};

use crate::settings::{Choice, choice, within};
use crate::{BleedSettings, MarkSettings, PdfError};

choice! {
    /// Which artboards print.
    PrintArtboards {
        All = "all", "All";
        /// The 1-based artboards [`PrintSettings::range`] names.
        Range = "range", "Range";
        /// All the art as one page, whatever the artboards.
        Ignore = "ignore", "Ignore Artboards";
    } default All
}

/// The paper (portrait sizes; [`Media::Custom`] is [`PrintSettings::width`] ×
/// [`PrintSettings::height`]).
///
/// `B4` and `B5` keep their ISO 216 dimensions (250 × 353 mm and 176 × 250 mm) so settings saved
/// before the Japanese papers existed keep their paper, and their dialogs say "(ISO)". Japanese
/// printing uses the JIS sizes, which are separate choices: `b4 (jis)` 257 × 364 mm, `b5 (jis)`
/// 182 × 257 mm and `b6 (jis)` 128 × 182 mm. The other Japanese papers are はがき
/// (`japanese postcard`, 100 × 148 mm), 往復はがき (`japanese double postcard`, 148 × 200 mm),
/// 封筒 長形3号/長形4号/角形2号/角形3号 and 四六判 (`yonroku-ban`, 127 × 188 mm).
///
/// Written out rather than through the `choice!` macro because a paper also comes from a person:
/// [`Media::from_name`] accepts a JSON id or a dialog label, any case and spacing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Media {
    #[default]
    Letter,
    Legal,
    Tabloid,
    A3,
    A4,
    A5,
    B4,
    B5,
    A6,
    B4Jis,
    B5Jis,
    B6Jis,
    JapanesePostcard,
    JapaneseDoublePostcard,
    JapaneseEnvelope3,
    JapaneseEnvelope4,
    Kaku2,
    Kaku3,
    YonrokuBan,
    Custom,
}

impl Media {
    /// The paper size in points, portrait (`None` for a custom size).
    pub fn size(self) -> Option<(f64, f64)> {
        let mm = |w: f64, h: f64| Some((w * 72.0 / 25.4, h * 72.0 / 25.4));
        match self {
            Self::Letter => Some((612.0, 792.0)),
            Self::Legal => Some((612.0, 1008.0)),
            Self::Tabloid => Some((792.0, 1224.0)),
            Self::A3 => mm(297.0, 420.0),
            Self::A4 => mm(210.0, 297.0),
            Self::A5 => mm(148.0, 210.0),
            Self::A6 => mm(105.0, 148.0),
            // ISO 216.
            Self::B4 => mm(250.0, 353.0),
            Self::B5 => mm(176.0, 250.0),
            // JIS B (JIS X 6310): the Japanese B sizes print a little larger than ISO's.
            Self::B4Jis => mm(257.0, 364.0),
            Self::B5Jis => mm(182.0, 257.0),
            Self::B6Jis => mm(128.0, 182.0),
            // はがき, 往復はがき, 封筒 長形3号/長形4号, 角形2号/角形3号, 四六判.
            Self::JapanesePostcard => mm(100.0, 148.0),
            Self::JapaneseDoublePostcard => mm(148.0, 200.0),
            Self::JapaneseEnvelope3 => mm(120.0, 235.0),
            Self::JapaneseEnvelope4 => mm(90.0, 225.0),
            Self::Kaku2 => mm(240.0, 332.0),
            Self::Kaku3 => mm(216.0, 277.0),
            Self::YonrokuBan => mm(127.0, 188.0),
            Self::Custom => None,
        }
    }

    /// The paper an id or a dialog label names, ignoring case and anything but letters and digits:
    /// `"b5 (jis)"`, `"B5 (JIS)"` and `"b5jis"` all mean [`Media::B5Jis`], and `"b5"` stays the ISO
    /// size that settings and presets already use. `None` for a name that is no paper.
    pub fn from_name(name: &str) -> Option<Self> {
        let norm = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect::<String>();
        let n = norm(name);
        if n.is_empty() {
            return None;
        }
        let at = |names: &'static [&'static str]| names.iter().position(|name| norm(name) == n);
        at(Self::IDS).or_else(|| at(Self::LABELS)).and_then(|i| Self::ALL.get(i).copied())
    }
}

impl Choice for Media {
    const ALL: &'static [Self] = &[
        Self::Letter,
        Self::Legal,
        Self::Tabloid,
        Self::A3,
        Self::A4,
        Self::A5,
        Self::B4,
        Self::B5,
        Self::A6,
        Self::B4Jis,
        Self::B5Jis,
        Self::B6Jis,
        Self::JapanesePostcard,
        Self::JapaneseDoublePostcard,
        Self::JapaneseEnvelope3,
        Self::JapaneseEnvelope4,
        Self::Kaku2,
        Self::Kaku3,
        Self::YonrokuBan,
        Self::Custom,
    ];
    const IDS: &'static [&'static str] = &[
        "letter",
        "legal",
        "tabloid",
        "a3",
        "a4",
        "a5",
        "b4",
        "b5",
        "a6",
        "b4 (jis)",
        "b5 (jis)",
        "b6 (jis)",
        "japanese postcard",
        "japanese double postcard",
        "japanese envelope #3",
        "japanese envelope #4",
        "kaku #2",
        "kaku #3",
        "yonroku-ban",
        "custom",
    ];
    const LABELS: &'static [&'static str] = &[
        "Letter",
        "Legal",
        "Tabloid",
        "A3",
        "A4",
        "A5",
        "B4 (ISO)",
        "B5 (ISO)",
        "A6",
        "B4 (JIS)",
        "B5 (JIS)",
        "B6 (JIS)",
        "Japanese Postcard",
        "Japanese Double Postcard",
        "Japanese Envelope #3",
        "Japanese Envelope #4",
        "Kaku #2",
        "Kaku #3",
        "Yonroku-ban",
        "Custom",
    ];
}

impl Media {
    /// The label shown in the Print dialogs.
    pub fn label(self) -> &'static str {
        Self::ALL.iter().position(|m| *m == self).and_then(|i| Self::LABELS.get(i)).copied().unwrap_or_default()
    }

    /// The JSON id.
    pub fn id(self) -> &'static str {
        Self::ALL.iter().position(|m| *m == self).and_then(|i| Self::IDS.get(i)).copied().unwrap_or_default()
    }
}

impl Serialize for Media {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.id())
    }
}

impl<'de> Deserialize<'de> for Media {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        let name = String::deserialize(deserializer)?;
        Self::from_name(&name).ok_or_else(|| D::Error::custom(format!("unknown paper `{name}` ({})", Self::IDS.join("|"))))
    }
}

choice! {
    /// How the paper is turned.
    Orientation {
        Portrait = "portrait", "Portrait";
        Landscape = "landscape", "Landscape";
        /// Portrait, the art upside down.
        PortraitFlipped = "portraitFlipped", "Portrait (flipped)";
        /// Landscape, the art upside down.
        LandscapeFlipped = "landscapeFlipped", "Landscape (flipped)";
    } default Portrait
}

impl Orientation {
    pub fn landscape(self) -> bool {
        matches!(self, Self::Landscape | Self::LandscapeFlipped)
    }

    pub fn flipped(self) -> bool {
        matches!(self, Self::PortraitFlipped | Self::LandscapeFlipped)
    }
}

choice! {
    /// Which layers print (template layers never do).
    PrintLayers {
        VisiblePrintable = "visiblePrintable", "Visible & Printable Layers";
        Visible = "visible", "Visible Layers";
        /// Hidden layers and layers whose Print option is off too.
        All = "all", "All Layers";
    } default VisiblePrintable
}

choice! {
    /// The point of the printed area that sits on the same point of the imageable area.
    Origin {
        TopLeft = "topLeft", "Top Left";
        Top = "top", "Top";
        TopRight = "topRight", "Top Right";
        Left = "left", "Left";
        Center = "center", "Center";
        Right = "right", "Right";
        BottomLeft = "bottomLeft", "Bottom Left";
        Bottom = "bottom", "Bottom";
        BottomRight = "bottomRight", "Bottom Right";
    } default Center
}

impl Origin {
    /// Where the point lies across and down a box (0, ½ or 1).
    pub fn factors(self) -> (f64, f64) {
        match self {
            Self::TopLeft => (0.0, 0.0),
            Self::Top => (0.5, 0.0),
            Self::TopRight => (1.0, 0.0),
            Self::Left => (0.0, 0.5),
            Self::Center => (0.5, 0.5),
            Self::Right => (1.0, 0.5),
            Self::BottomLeft => (0.0, 1.0),
            Self::Bottom => (0.5, 1.0),
            Self::BottomRight => (1.0, 1.0),
        }
    }
}

choice! {
    /// How the art is sized on the paper.
    PrintScaling {
        None = "none", "Do Not Scale";
        /// As large as fits the imageable area with its marks, keeping its proportions.
        Fit = "fit", "Fit to Page";
        /// [`PrintSettings::scale`].
        Custom = "custom", "Custom Scale";
        /// Pages the size of the paper, overlapping by [`PrintSettings::overlap`].
        TileFull = "tileFull", "Tile Full Pages";
        /// Pages the size of the imageable area.
        TileImageable = "tileImageable", "Tile Imageable Areas";
    } default None
}

impl PrintScaling {
    pub fn tiles(self) -> bool {
        matches!(self, Self::TileFull | Self::TileImageable)
    }
}

choice! {
    /// Composite colour, or one page per ink.
    OutputMode {
        Composite = "composite", "Composite";
        Separations = "separations", "Separations";
        /// One composite page that PostScript output asks the output device to separate.
        InRip = "inRipSeparations", "In-RIP Separations";
    } default Composite
}

impl OutputMode {
    /// Whether the job separates into inks, on pages of its own or in the output device: the ink
    /// list, Convert All Spot Colors to Process and Overprint Black apply.
    pub fn separates(self) -> bool {
        self != Self::Composite
    }

    /// The ids of the modes that separate ([`Self::separates`]).
    pub fn separating_ids() -> impl Iterator<Item = &'static str> {
        Self::ALL.iter().filter(|m| m.separates()).map(|m| m.id())
    }
}

choice! {
    /// Which side of the film the image is read from: Down mirrors the page.
    Emulsion {
        Up = "up", "Up (right reading)";
        Down = "down", "Down (right reading)";
    } default Up
}

choice! {
    /// Positive, or a film negative (the page inverted).
    PrintImage {
        Positive = "positive", "Positive";
        Negative = "negative", "Negative";
    } default Positive
}

choice! {
    /// Which fonts are sent to the printer.
    FontDownload {
        None = "none", "None";
        Subset = "subset", "Subset";
        Complete = "complete", "Complete";
    } default Subset
}

/// The most printer driver options the settings keep ([`PrintSettings::printer_options`]).
pub const MAX_PRINTER_OPTIONS: usize = 400;

/// Whether `s` can be a printer driver's keyword (a PPD option or choice name): 1–64 visible
/// ASCII characters without `/`, `:`, `=` or `"`, which the print spooler reads as separators.
pub fn driver_keyword(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'/' | b':' | b'=' | b'"'))
}

/// File → Print settings (the dialog's sections; what [`vectorcraft_doc::Document::print_setup`]
/// stores).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrintSettings {
    // General.
    /// Copies of the whole job (1–999).
    pub copies: u32,
    /// Copies as whole sets (1 2 3, 1 2 3), not page by page (1 1, 2 2, 3 3).
    pub collate: bool,
    /// Last page first.
    pub reverse: bool,
    pub artboards: PrintArtboards,
    /// 1-based artboards with [`PrintArtboards::Range`] (`"1-3, 5"`).
    pub range: String,
    /// Leave out artboards with no art that prints.
    pub skip_blank: bool,
    /// Send the job to a printer whose driver reads PostScript as RAW PostScript, so the named
    /// inks (a `CutContour` spot colour) reach the RIP by name. Off: the job goes through the
    /// driver as a PDF. Only used when the printer's driver is a PostScript driver.
    pub send_as_postscript: bool,
    pub media: Media,
    /// Custom paper size (pt), each side from [`MIN_PAPER_SIDE`] to [`MAX_PAPER_SIDE`].
    pub width: f64,
    pub height: f64,
    pub orientation: Orientation,
    /// Turn the paper to the art's orientation, artboard by artboard (the orientation is ignored).
    pub auto_rotate: bool,
    /// Turn the page a quarter turn on the paper (roll-fed devices).
    pub transverse: bool,
    pub print_layers: PrintLayers,
    pub placement: Placement,
    pub scaling: PrintScaling,
    /// Width and height in percent, with custom scale and tiling.
    pub scale: PrintScale,
    /// How much tiles overlap (pt).
    pub overlap: f64,
    /// 1-based tiles to print (`"1-3, 5"`, numbered across then down); empty: every tile.
    pub tile_range: String,
    /// Print as many copies of the artboard as fit the imageable area on each sheet, in a grid
    /// (not when tiling).
    pub copies_per_sheet: bool,
    /// The space between copies on a sheet (pt).
    pub gutter: f64,
    /// The device's unprintable margin around the paper (pt): the imageable area is inside it.
    pub margin: f64,
    /// The unprintable edges a printer description gives the paper, `[left, top, right, bottom]`
    /// (pt, the paper upright); `None`: [`PrintSettings::margin`] on every side. The app sets it
    /// from [`PrintSettings::ppd`] before laying a job out; it isn't saved.
    #[serde(skip)]
    pub imageable: Option<[f64; 4]>,
    /// The PostScript Printer Description (PPD) the paper and its imageable area come from.
    pub ppd: PrintPpd,
    // Marks and Bleed.
    pub marks: MarkSettings,
    pub bleed: BleedSettings,
    pub output: PrintOutput,
    pub graphics: PrintGraphics,
    pub color: PrintColor,
    /// Where the Print Tiling tool put the pages.
    pub tile_origin: TileOrigin,
    // Advanced.
    pub advanced: PrintAdvanced,
    /// The printer driver's own job options, by keyword (`InputSlot` → `Tray2`): the paper tray,
    /// the media type and the other options the printer's driver offers (CUPS: its PPD). They go
    /// with the job as they are; a choice that is empty leaves the option to the printer.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub printer_options: BTreeMap<String, String>,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            copies: 1,
            collate: true,
            reverse: false,
            artboards: PrintArtboards::All,
            range: String::new(),
            skip_blank: false,
            send_as_postscript: false,
            media: Media::Letter,
            width: 612.0,
            height: 792.0,
            orientation: Orientation::Portrait,
            auto_rotate: true,
            transverse: false,
            print_layers: PrintLayers::VisiblePrintable,
            placement: Placement::default(),
            scaling: PrintScaling::None,
            scale: PrintScale::default(),
            overlap: 0.0,
            tile_range: String::new(),
            copies_per_sheet: false,
            gutter: 0.0,
            margin: 0.0,
            imageable: None,
            ppd: PrintPpd::default(),
            marks: MarkSettings::default(),
            // The document's bleed (Document Setup) unless other values are given.
            bleed: BleedSettings { use_document: true, ..Default::default() },
            output: PrintOutput::default(),
            graphics: PrintGraphics::default(),
            color: PrintColor::default(),
            tile_origin: TileOrigin::default(),
            advanced: PrintAdvanced::default(),
            printer_options: BTreeMap::new(),
        }
    }
}

/// The PPD a job prints with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrintPpd {
    /// The `.ppd` file; empty: none (the paper is [`PrintSettings::media`], the imageable area is
    /// inside [`PrintSettings::margin`]).
    pub path: String,
    /// One of its `*PageSize` options (the keyword); empty: its `*DefaultPageSize`.
    pub page_size: String,
}

/// Where the printed area (the artboard with its bleed and marks) sits on the paper.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Placement {
    pub origin: Origin,
    /// Moves it right and down from there (pt).
    pub x: f64,
    pub y: f64,
}

/// Custom scale, in percent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrintScale {
    pub width: f64,
    pub height: f64,
    /// The link between the width and the height: on, both are the same percentage. On for new
    /// settings; a saved scale without it reads as off, so its width and height stay as saved.
    #[serde(default)]
    pub linked: bool,
}

impl Default for PrintScale {
    fn default() -> Self {
        Self { width: 100.0, height: 100.0, linked: true }
    }
}

/// The Output section.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrintOutput {
    pub mode: OutputMode,
    pub emulsion: Emulsion,
    pub image: PrintImage,
    /// Separate spot colours into process inks: no spot plates.
    pub spots_to_process: bool,
    /// Separations ([`OutputMode::separates`]): solid 100% black fills and strokes overprint, the
    /// characters' too, in the printed copy only ([`super::printed_document`]). Composite output
    /// leaves it unused.
    pub overprint_black: bool,
    /// Per-ink options, by ink name; inks not listed print with their defaults.
    pub inks: Vec<InkSettings>,
}

/// One ink's options in the ink list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InkSettings {
    /// "Cyan", "Magenta", "Yellow", "Black" or a spot swatch's name.
    pub name: String,
    /// Print this ink's plate.
    pub print: bool,
    /// Halftone screen ruling (lpi); `None`: the ink's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency: Option<f64>,
    /// Halftone screen angle (degrees); `None`: the ink's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
    /// A spot ink prints as process inks: no plate of its own, its color on the process plates.
    /// Off by default. [`PrintOutput::spots_to_process`] converts every spot ink whatever this
    /// says; process inks and Registration ignore it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub convert_to_process: bool,
}

impl Default for InkSettings {
    fn default() -> Self {
        Self { name: String::new(), print: true, frequency: None, angle: None, convert_to_process: false }
    }
}

/// An ink of a separation, with its options resolved ([`super::print_inks`],
/// [`super::document_inks`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintInk {
    pub name: String,
    pub spot: bool,
    pub print: bool,
    pub frequency: f64,
    pub angle: f64,
    /// A spot ink printing as process inks (its own option or Convert All Spot Colors to
    /// Process): it has no plate.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub convert_to_process: bool,
}

/// The default halftone screen ruling (lpi).
pub const DEFAULT_FREQUENCY: f64 = 60.0;

impl PrintInk {
    /// The default screen angle of ink `name`: the classic process angles (Cyan 15°, Magenta 75°,
    /// Yellow 0°, Black 45°), 45° for spot inks.
    pub fn default_angle(name: &str) -> f64 {
        match name {
            "Cyan" => 15.0,
            "Magenta" => 75.0,
            "Yellow" => 0.0,
            _ => 45.0,
        }
    }
}

/// The Graphics section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrintGraphics {
    /// Let the device pick the flatness curves are drawn with.
    pub auto_flatness: bool,
    /// The flatness without it (device pixels, 0.2–100: higher is faster and coarser).
    pub flatness: f64,
    pub fonts: FontDownload,
    /// The PostScript language level a PostScript file is written at.
    pub postscript: PostScriptLevel,
    /// How a PostScript file carries its image data.
    pub data_format: PrintDataFormat,
}

impl Default for PrintGraphics {
    fn default() -> Self {
        Self {
            auto_flatness: true,
            flatness: 1.0,
            fonts: FontDownload::Subset,
            postscript: PostScriptLevel::default(),
            data_format: PrintDataFormat::default(),
        }
    }
}

choice! {
    /// The PostScript language level of a PostScript file.
    PostScriptLevel {
        Two = "2", "Language Level 2";
        Three = "3", "Language Level 3";
    } default Three
}

choice! {
    /// How a PostScript file carries its image data.
    PrintDataFormat {
        /// ASCII85 text.
        Ascii = "ascii", "ASCII";
        /// The bytes as they are: smaller, for devices that read 8-bit data.
        Binary = "binary", "Binary";
    } default Ascii
}

/// The Color Management section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrintColor {
    /// How colours outside the press gamut are separated.
    pub intent: Intent,
    /// CMYK colours print with their own values; off, they go through the colour settings too.
    pub preserve_numbers: bool,
    /// The printer profile (an RGB or CMYK profile by name): composite output converts colours to
    /// it with the intent (CMYK colours keep their numbers with `preserve_numbers`), and
    /// separations separate with it when it is a CMYK one. Empty: composite output writes the
    /// document's colors as [`DocumentColors`] says.
    pub profile: String,
}

impl Default for PrintColor {
    fn default() -> Self {
        Self { intent: Intent::RelativeColorimetric, preserve_numbers: true, profile: String::new() }
    }
}

choice! {
    /// How composite PDF output writes the colors of a CMYK document that has no printer profile
    /// ([`PrintColor::profile`]), by where the job goes. RGB documents, separations, PostScript and
    /// jobs with a printer profile are written the same way with each.
    DocumentColors {
        /// With their own numbers, tagged with the document's CMYK profile. Art with overprints
        /// that are kept stays device CMYK, which overprints ink by ink, and the profile is the
        /// file's output intent.
        Profile = "profile", "Document Profile";
        /// With their own numbers as device CMYK, for a printer that interprets the PDF itself.
        Device = "device", "Device CMYK";
        /// Converted to sRGB, for a route that draws the pages in RGB. Spot and Registration colors
        /// and printer's marks are converted too, and overprints knock out unless they are simulated.
        Srgb = "srgb", "sRGB";
    } default Profile
}

choice! {
    /// What composite output does with overprinting fills and strokes (separations always
    /// honour them).
    PrintOverprints {
        Preserve = "preserve", "Preserve";
        /// They knock out.
        Discard = "discard", "Discard";
        /// Composited as Overprint Preview shows them.
        Simulate = "simulate", "Simulate";
    } default Preserve
}

/// The Advanced section (with [`PrintSettings::margin`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrintAdvanced {
    /// Composite pages print as one image each of the art, at [`Self::bitmap_resolution`] (the
    /// app renders them before printing).
    pub print_as_bitmap: bool,
    /// The resolution Print as Bitmap renders at (ppi, 1–[`MAX_BITMAP_RESOLUTION`]); 0: the
    /// document's raster effects resolution. Other output leaves it unused.
    #[serde(skip_serializing_if = "is_zero")]
    pub bitmap_resolution: f64,
    pub overprints: PrintOverprints,
    /// The transparency flattener preset transparency is flattened with (a built-in or saved
    /// one, by name; the app flattens before printing). Empty: transparency prints live.
    pub flattener_preset: String,
}

/// Where the Print Tiling tool put the pages (View → Show Print Tiling).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TileOrigin {
    /// The tool placed the pages: the top-left corner of the first page's imageable area is at
    /// (`x`, `y`) from the top-left corner of the art that prints (the artboard, or all the art
    /// with artboards ignored), in document points. It replaces the placement, and tiles start
    /// there (and go on to the left and up as far as the art does). Off: the placement places the
    /// art and tiles start at the top-left corner of the art with its bleed and marks.
    pub placed: bool,
    pub x: f64,
    pub y: f64,
}

/// Whether `v` is 0 (a field left at its default is not written).
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Most copies of a job.
pub const MAX_COPIES: u32 = 999;

/// The highest [`PrintAdvanced::bitmap_resolution`] (ppi).
pub const MAX_BITMAP_RESOLUTION: f64 = 9600.0;

/// The shortest side a custom paper can have (pt): the smallest page side PDF allows (ISO
/// 32000-1, Annex C.2).
pub const MIN_PAPER_SIDE: f64 = 3.0;

/// The longest side a custom paper can have (pt): 200 in, the largest page side PDF allows
/// without a `UserUnit`.
pub const MAX_PAPER_SIDE: f64 = 14_400.0;

impl PrintSettings {
    /// Refuse values out of range (ranges and tile overlap are checked against the document when
    /// it prints).
    pub fn check(&self) -> Result<(), PdfError> {
        within("copies", self.copies as f64, 1.0, MAX_COPIES as f64, "")?;
        if self.media == Media::Custom {
            within("width", self.width, MIN_PAPER_SIDE, MAX_PAPER_SIDE, " pt")?;
            within("height", self.height, MIN_PAPER_SIDE, MAX_PAPER_SIDE, " pt")?;
        }
        within("placement.x", self.placement.x, -14_400.0, 14_400.0, " pt")?;
        within("placement.y", self.placement.y, -14_400.0, 14_400.0, " pt")?;
        within("scale.width", self.scale.width, 1.0, 1000.0, "%")?;
        within("scale.height", self.scale.height, 1.0, 1000.0, "%")?;
        if self.scale.linked && self.scale.width != self.scale.height {
            return Err(PdfError::BadSetting(format!(
                "scale: width ({}%) and height ({}%) must be equal while scale.linked is on",
                self.scale.width, self.scale.height
            )));
        }
        within("overlap", self.overlap, 0.0, 720.0, " pt")?;
        within("gutter", self.gutter, 0.0, 720.0, " pt")?;
        within("margin", self.margin, 0.0, 144.0, " pt")?;
        if let Some(edges) = self.imageable {
            for (side, v) in ["left", "top", "right", "bottom"].iter().zip(edges) {
                within(&format!("the PPD's {side} edge"), v, 0.0, 14_400.0, " pt")?;
            }
        }
        within("tileOrigin.x", self.tile_origin.x, -14_400.0, 14_400.0, " pt")?;
        within("tileOrigin.y", self.tile_origin.y, -14_400.0, 14_400.0, " pt")?;
        self.marks.check()?;
        self.bleed.check()?;
        within("graphics.flatness", self.graphics.flatness, 0.2, 100.0, "")?;
        if self.advanced.bitmap_resolution != 0.0 {
            within("advanced.bitmapResolution", self.advanced.bitmap_resolution, 1.0, MAX_BITMAP_RESOLUTION, " ppi")?;
        }
        let profile = self.color.profile.trim();
        if !profile.is_empty() && cms::profile(profile).is_none_or(|p| p.kind == ProfileKind::Gray) {
            return Err(PdfError::BadSetting(format!("color.profile: no RGB or CMYK profile is called “{profile}”")));
        }
        if self.printer_options.len() > MAX_PRINTER_OPTIONS {
            return Err(PdfError::BadSetting(format!("printerOptions: at most {MAX_PRINTER_OPTIONS} options")));
        }
        for (key, value) in &self.printer_options {
            if !driver_keyword(key) {
                return Err(PdfError::BadSetting(format!("printerOptions: `{key}` is not a printer option's keyword (such as InputSlot)")));
            }
            if !value.is_empty() && !driver_keyword(value) {
                return Err(PdfError::BadSetting(format!("printerOptions.{key}: `{value}` is not a choice's keyword (such as Tray2)")));
            }
        }
        for ink in &self.output.inks {
            if let Some(f) = ink.frequency {
                within(&format!("output.inks[{}].frequency", ink.name), f, 1.0, 1000.0, " lpi")?;
            }
            if let Some(a) = ink.angle {
                within(&format!("output.inks[{}].angle", ink.name), a, -360.0, 360.0, "°")?;
            }
        }
        Ok(())
    }

    /// The paper size in points, portrait as chosen (before orientation).
    pub fn paper(&self) -> (f64, f64) {
        self.media.size().unwrap_or((self.width, self.height))
    }

    /// The unprintable edges of the paper, `[left, top, right, bottom]` (pt): the PPD's
    /// ([`PrintSettings::imageable`]), else the margin on every side. A landscape paper is the
    /// upright one turned a quarter turn clockwise, so its left edge was the bottom one.
    pub fn insets(&self, landscape: bool) -> [f64; 4] {
        match self.imageable {
            None => [self.margin; 4],
            Some([l, t, r, b]) if landscape => [b, l, t, r],
            Some(edges) => edges,
        }
    }
}
