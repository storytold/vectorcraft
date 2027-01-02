//! Cut jobs: what a vinyl cutter or pen plotter traces for a document, where it lies on the
//! media, and the program that traces it.
//!
//! [`plan`] takes the objects to cut and [`Options`] and gives a [`Plan`]:
//!
//! 1. [`collect`] walks the objects (groups, compound paths and layers down to their paths) and
//!    flattens every visible path's line into straight moves. Fills and strokes are not looked at:
//!    a filled shape is its closed outline and a stroked path is its center line. Type, images,
//!    symbols and live art are left out, each kind with a warning.
//! 2. [`Layout`] places the design on the media: points become millimeters, then the design is
//!    scaled, mirrored and turned about its center, moved so that its top-left corner or its center
//!    lands at the given position, and repeated as copies in rows and columns.
//! 3. [`order`] orders the paths: a path is cut only after every path inside it (a letter's counter
//!    before the letter), and each next path is the nearest of those free to cut.
//! 4. The result is checked against [`Limits`] (media size, passes and overcut a machine takes)
//!    and the [`Machine`] when one is given (its languages, tools, media size, speed and force
//!    ranges), and becomes a [`craft_plotter::Job`]: one operation in tool holder 1, with the
//!    [`Tooling`].
//!
//! Media coordinates are millimeters, `x` right and `y` down from the media's top-left corner, as
//! craft-plotter takes them. [`Plan::to_document`] maps them back to document points, for drawing
//! the toolpaths over the art. [`program`] gives the program in the plan's cutter language, and
//! [`encode`] its bytes.
//!
//! A print-and-cut job ([`PrintAndCut`]) cuts the art where it lies on the printed page instead of
//! laying it out, and measures from the page's [registration marks](marks): the job carries the
//! marks, and the Silhouette program has the machine search for them before it cuts. The CAMM-GL
//! III program for the Roland GX cutters asks for the search in a PJL header instead; its mark
//! positions and origin have not been checked on a machine, and the plan says so in a warning.
//!
//! [`gcc`] has the commands that write a GCC cutter's panel settings and the queries that read
//! them, its model name and its media size back, with the parsers of the replies.
//!
//! [`send`] sends a program to a connected cutter through a [`send::Port`], and [`panel`] reads and
//! writes a GCC cutter's panel settings through one; `device` (the `device` feature, desktop only)
//! opens the USB, serial, network and file ports. Nothing else here reads or writes files or talks
//! to a device.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod collect;
#[cfg(all(feature = "device", not(target_arch = "wasm32")))]
pub mod device;
mod ending;
pub mod gcc;
mod layout;
mod machines;
pub mod marks;
mod order;
pub mod panel;
pub mod send;

#[cfg(test)]
mod tests;

pub use collect::{Design, collect, ignored_appearance, straight_curve};
pub use craft_plotter::gpgl::silhouette::Generation;
pub use layout::{Layout, Origin};
pub use machines::{Conditions, MACHINES, Machine, Network, ROLAND_USB_VENDOR, Tool, machine};
pub use marks::{MarkSystem, Marks};
pub use order::order;

use std::ops::RangeInclusive;

pub use craft_plotter::Program;
use craft_plotter::gpgl::silhouette;
use kurbo::Affine;
use vectorcraft_doc::Node;

/// Millimeters per point.
pub const MM_PER_PT: f64 = 25.4 / 72.0;
/// The curve tolerance on the media by default, mm.
pub const DEFAULT_TOLERANCE_MM: f64 = 0.05;
/// The curve tolerances taken, mm.
pub const TOLERANCE_MM: RangeInclusive<f64> = 0.005..=1.0;
/// The passes taken: craft-plotter's limit.
pub const PASSES: RangeInclusive<u8> = 1..=craft_plotter::MAX_PASSES;
/// The overcuts taken, mm: craft-plotter's limit.
pub const OVERCUT_MM: RangeInclusive<f64> = 0.0..=craft_plotter::MAX_OVERCUT_MM;
/// The media sizes taken as limits, mm.
pub const MEDIA_MM: RangeInclusive<f64> = 1.0..=100_000.0;
/// The blade offsets taken, mm.
pub const BLADE_OFFSET_MM: RangeInclusive<f64> = 0.0..=2.0;
/// The tool speeds and forces taken without a machine, in the machine's own steps: what one byte of
/// a cutter command holds.
pub const STEPS: RangeInclusive<u32> = 1..=255;
/// The tool conditions plain GP-GL selects without a machine: `J` takes 1 to 8.
pub const GPGL_CONDITIONS: u8 = 8;
/// How far a laid-out point may lie outside the media before the layout is refused, mm: what
/// rounding leaves of a point placed on the edge.
const EDGE_SLACK_MM: f64 = 1e-6;
/// The warning of a print-and-cut job with the Roland GX circles.
pub const ROLAND_MARKS_UNVERIFIED: &str = "print and cut on the Roland GX cutters has not been tried on a machine: the circle positions and the point the cut is measured from are not confirmed";

/// Why a cut job was refused. Nothing is planned or encoded from a refused job.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Error {
    /// A setting is outside the values it takes; the message names it.
    #[error("{0}")]
    Invalid(String),
    /// The objects hold no path to cut.
    #[error("nothing to cut: the objects hold no paths (type, images, symbols and live art are left out)")]
    NothingToCut,
    /// The objects hold more points than a job may.
    #[error("the paths hold more than {} points once flattened", craft_plotter::MAX_POINTS)]
    TooManyPoints,
    /// The toolpaths, with every pass and the overcut, hold more points than a job may.
    #[error(
        "the toolpaths hold more than {} points with every pass and the overcut counted: use fewer passes or copies, or a larger tolerance",
        craft_plotter::MAX_POINTS
    )]
    TooManyToolpathPoints,
    /// The laid-out job does not fit the machine's limits; the message says how.
    #[error("{0}")]
    PastLimits(String),
    /// craft-plotter refused the job.
    #[error(transparent)]
    Plotter(#[from] craft_plotter::Error),
}

/// What a machine takes, as far as a cut job is checked against it. `None` leaves a value
/// unchecked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Limits {
    /// Width of the media across the machine, mm ([`MEDIA_MM`]).
    pub media_width_mm: Option<f64>,
    /// Length of the media along the feed, mm ([`MEDIA_MM`]).
    pub media_length_mm: Option<f64>,
    /// The widest the machine cuts across, mm, when that is narrower than the media it loads: the
    /// cut is checked against it as well as against the media's width. Set from the machine.
    pub cut_width_mm: Option<f64>,
    /// The most passes the machine takes ([`PASSES`]).
    pub max_passes: Option<u8>,
    /// The largest overcut the machine takes, mm ([`OVERCUT_MM`]).
    pub max_overcut_mm: Option<f64>,
}

/// The tool a job cuts with and how it is driven.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tooling {
    pub tool: Tool,
    /// Speed in the machine's own steps, cm/s for a machine with [`Conditions`]; `None` leaves it
    /// to the machine's panel. HP-GL and the GP-GL languages can set it ([`Language::sets_speed`]).
    pub speed: Option<u32>,
    /// Force in the machine's own steps; `None` leaves it to the machine's panel. HP-GL and the
    /// GP-GL languages can set it ([`Language::sets_force`]); plain GP-GL sets it with acceleration.
    pub force: Option<u32>,
    /// Acceleration in the machine's own steps; `None` leaves it to the machine's panel. Only plain
    /// GP-GL sets it ([`Language::sets_acceleration`]), with the force.
    pub acceleration: Option<u32>,
    /// The machine's tool condition the job cuts with, from 1; `None` cuts with the one selected
    /// on the machine. Only plain GP-GL selects one ([`Language::sets_condition`]), and the speed,
    /// force and acceleration given are set on it.
    pub condition: Option<u8>,
    /// Blade swivel offset, mm ([`BLADE_OFFSET_MM`]); a pen has none. When omitted, HP-GL keeps
    /// the machine's setting and the Silhouette dialect uses craft-plotter's 0.9 mm.
    pub blade_offset_mm: Option<f64>,
    /// Blade depth in the machine's own steps, within the tool's range ([`Tool::depth`]); `None`
    /// leaves it to the machine. Only the Silhouette dialect of the CAMEO 3 and later sets it
    /// ([`Language::sets_depth`]).
    pub depth: Option<u8>,
}

impl Default for Tooling {
    fn default() -> Self {
        Self { tool: Tool::Blade, speed: None, force: None, acceleration: None, condition: None, blade_offset_mm: None, depth: None }
    }
}

/// Everything [`plan`] takes besides the objects.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// How far a flattened curve may lie from the curve on the media, mm ([`TOLERANCE_MM`]).
    pub tolerance_mm: f64,
    pub layout: Layout,
    /// Times each path is traced ([`PASSES`]).
    pub passes: u8,
    /// Line-segment overcut at sharp corners, mm ([`OVERCUT_MM`]).
    pub overcut_mm: f64,
    pub limits: Limits,
    /// The language the program is written in.
    pub language: Language,
    pub tooling: Tooling,
    /// The machine the job is for: its languages, tools, ranges and media size are checked, and its
    /// media size stands in for a limit left out.
    pub machine: Option<&'static Machine>,
    /// Cut the art where it lies on a printed page with registration marks, instead of laying it
    /// out: [`Options::layout`] must then be left at its default.
    pub print_and_cut: Option<PrintAndCut>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            tolerance_mm: DEFAULT_TOLERANCE_MM,
            layout: Layout::default(),
            passes: 1,
            overcut_mm: 0.0,
            limits: Limits::default(),
            language: Language::default(),
            tooling: Tooling::default(),
            machine: None,
            print_and_cut: None,
        }
    }
}

/// A printed page with registration marks, which the cut follows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrintAndCut {
    /// The page's top-left corner, document points: the media's top-left corner.
    pub page_origin_pt: (f64, f64),
    /// The marks on the page.
    pub marks: Marks,
}

/// A cutter language [`program`] writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    /// HP-GL (`IN`, `SP`, `PU`, `PD`), 40 units to the millimeter, y up.
    #[default]
    Hpgl,
    /// DMPL (`EC1`, `A`, `U`, `D`), 0.001 in steps, y up.
    Dmpl,
    /// GP-GL (`M`, `D`), 0.1 mm steps, each command followed by ETX.
    Gpgl,
    /// The GP-GL dialect of Silhouette cutters, 0.05 mm steps, with its setup preamble.
    Silhouette(Generation),
    /// CAMM-GL III for Roland's GX cutters (`IN`, `PA`, `PU`, `PD`, `!PG`), 40 units to the
    /// millimeter, y up, one command per CR LF line; with registration marks, in a PJL header and
    /// trailer.
    Camm(Camm),
}

/// The Roland GX cutters a CAMM-GL III program is framed for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Camm {
    /// The GX-24.
    Gx24,
    /// The GX-300, GX-400, GX-500 and GX-640: the program starts with 64 semicolons.
    GxPro,
}

impl Language {
    pub const ALL: [Self; 8] = [
        Self::Hpgl,
        Self::Dmpl,
        Self::Gpgl,
        Self::Silhouette(Generation::Legacy),
        Self::Silhouette(Generation::Cameo3),
        Self::Silhouette(Generation::Cameo4),
        Self::Camm(Camm::Gx24),
        Self::Camm(Camm::GxPro),
    ];

    /// The `language` param value.
    pub fn id(self) -> &'static str {
        match self {
            Self::Hpgl => "hpgl",
            Self::Dmpl => "dmpl",
            Self::Gpgl => "gpgl",
            Self::Silhouette(Generation::Legacy) => "silhouetteLegacy",
            Self::Silhouette(Generation::Cameo3) => "silhouetteCameo3",
            Self::Silhouette(Generation::Cameo4) => "silhouetteCameo4",
            Self::Camm(Camm::Gx24) => "cammGx24",
            Self::Camm(Camm::GxPro) => "cammGxPro",
        }
    }

    /// The language with id `s`, exactly.
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.id() == s)
    }

    /// The language's English name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Hpgl => "HP-GL",
            Self::Dmpl => "DMPL",
            Self::Gpgl => "GP-GL",
            Self::Silhouette(Generation::Legacy) => "GP-GL, Silhouette",
            Self::Silhouette(Generation::Cameo3) => "GP-GL, Silhouette CAMEO 3",
            Self::Silhouette(Generation::Cameo4) => "GP-GL, Silhouette CAMEO 4 and later",
            Self::Camm(Camm::Gx24) => "CAMM-GL III, Roland GX-24",
            Self::Camm(Camm::GxPro) => "CAMM-GL III, Roland GX-300 to GX-640",
        }
    }

    /// The file extension a program in this language is saved with.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Hpgl | Self::Camm(_) => "plt",
            Self::Dmpl => "dmpl",
            Self::Gpgl | Self::Silhouette(_) => "gpgl",
        }
    }

    /// The length of one step of the program's coordinates, mm.
    pub fn step_mm(self) -> f64 {
        1.0 / self.units_per_mm()
    }

    /// The program's coordinate steps to the millimeter.
    fn units_per_mm(self) -> f64 {
        match self {
            Self::Hpgl | Self::Camm(_) => craft_plotter::hpgl::UNITS_PER_MM,
            Self::Dmpl => craft_plotter::dmpl::UNITS_PER_MM,
            Self::Gpgl => craft_plotter::gpgl::UNITS_PER_MM,
            Self::Silhouette(_) => silhouette::SU_PER_MM,
        }
    }

    /// A coordinate rounded to the language's device step, in millimeters.
    fn round_coordinate_mm(self, mm: f64) -> f64 {
        let per_mm = self.units_per_mm();
        (mm * per_mm).round() / per_mm
    }

    /// Whether the program sets the tool's speed.
    pub fn sets_speed(self) -> bool {
        matches!(self, Self::Hpgl | Self::Gpgl | Self::Silhouette(_))
    }

    /// Whether the program sets the tool's force.
    pub fn sets_force(self) -> bool {
        matches!(self, Self::Hpgl | Self::Gpgl | Self::Silhouette(_))
    }

    /// Whether the program sets the tool's acceleration: plain GP-GL sets it with the force.
    pub fn sets_acceleration(self) -> bool {
        matches!(self, Self::Gpgl)
    }

    /// Whether the program selects one of the machine's tool conditions.
    pub fn sets_condition(self) -> bool {
        matches!(self, Self::Gpgl)
    }

    /// Whether the program sets the blade offset.
    pub fn sets_blade_offset(self) -> bool {
        matches!(self, Self::Hpgl | Self::Silhouette(_))
    }

    /// Whether the program sets the depth of a blade the machine adjusts ([`Tool::depth`]).
    pub fn sets_depth(self) -> bool {
        matches!(self, Self::Silhouette(Generation::Cameo3 | Generation::Cameo4))
    }
}

/// A planned cut job.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The job craft-plotter encodes.
    pub job: craft_plotter::Job,
    /// The language [`program`] writes the job in.
    pub language: Language,
    /// The machine has a second tool holder, so the Silhouette dialect selects holder 1.
    pub two_holders: bool,
    /// The requested tooling. Plain GP-GL uses it for tool conditions and HP-GL uses it to tell
    /// whether the blade offset was supplied.
    pub tooling: Tooling,
    /// The machine takes its speeds in cm/s ([`Conditions`]): plain GP-GL writes 100 plus the cm/s.
    pub speed_in_cm_s: bool,
    /// The job was planned for plain GP-GL, so its operations leave out the speed in `tooling`.
    pub speed_in_tooling: bool,
    /// The generation and force validated against a machine's range when the job was planned.
    pub validated_force: Option<(Generation, u32)>,
    /// Media millimeters to document points, for the first copy: other copies map beside the art.
    pub to_document: Affine,
    /// What the blade traces, in order, media mm: each path once per pass, with the overcut.
    pub toolpaths: Vec<craft_plotter::Path>,
    /// The head-up moves every language makes, media mm: from the end of each path to the start of
    /// the next. [`Plan::travel_in`] adds the moves a language starts and ends the job with.
    pub travel: Vec<[(f64, f64); 2]>,
    /// The paths cut, counting each copy and not the passes.
    pub path_count: usize,
    /// How far the blade cuts, mm.
    pub cut_length_mm: f64,
    /// The length of [`Plan::travel`], mm.
    pub travel_length_mm: f64,
    /// The box of everything cut on the media, mm: `[x0, y0, x1, y1]`.
    pub bounds_mm: [f64; 4],
    /// The media's width when the job was given one, or its machine has one.
    pub media_width_mm: Option<f64>,
    /// The media's length when the job was given one, or its machine has one: HP-GL measures `y`
    /// up from it.
    pub media_length_mm: Option<f64>,
    /// The widest the machine cuts across, when narrower than the media it loads ([`Limits::cut_width_mm`]).
    pub cut_width_mm: Option<f64>,
    /// The registration marks of a print-and-cut job. Its toolpaths and bounds are measured from
    /// the marks' origin ([`Marks::origin_mm`]), as the machine measures them once it has found the
    /// marks.
    pub marks: Option<Marks>,
    /// What was left out or done only in part.
    pub warnings: Vec<String>,
}

impl Plan {
    /// The head-up move `language` starts the job with, media mm: from the program's origin to the
    /// start of the first path. The origin of HP-GL and DMPL is the bottom-left corner that
    /// [`encode`] measures `y` up from; GP-GL's, and the Silhouette dialect's, is the media's
    /// top-left corner, less the job's origin offsets, which craft-plotter adds to every point. In a
    /// print-and-cut job the Silhouette dialect's origin is the first registration mark, which the
    /// machine measures from once it has found the marks. CAMM-GL III's origin is the point on the
    /// media's left edge level with the lowest point the cut reaches, or the mark origin
    /// for a job with registration marks.
    pub fn opening_move(&self, language: Language) -> Option<[(f64, f64); 2]> {
        let first = *self.toolpaths.iter().find_map(|p| p.first())?;
        let job = &self.job;
        let origin = match language {
            Language::Hpgl | Language::Dmpl => (0.0, self.y_up_bottom_mm()),
            Language::Camm(_) if self.marks.is_some() => (0.0, 0.0),
            Language::Camm(_) => (0.0, self.bounds_mm[3]),
            Language::Gpgl | Language::Silhouette(_) => (-job.origin_right_mm, -job.origin_down_mm),
        };
        Some([origin, first])
    }

    /// The head-up move `language` ends the job with, media mm: DMPL returns the head to its
    /// bottom-left origin, and GP-GL and the Silhouette dialect park the head below the cut at the
    /// media's left edge, as craft-plotter writes them. HP-GL and CAMM-GL III lift the head where
    /// the last path ends, so they have none.
    pub fn closing_move(&self, language: Language) -> Option<[(f64, f64); 2]> {
        let end = *self.toolpaths.iter().rev().find_map(|p| p.last())?;
        let job = &self.job;
        // craft-plotter adds the job's origin offsets to every media point, and parks at `right` 0
        // and the box's bottom plus the offset and the end feed, which GP-GL keeps from going negative.
        let end_feed_mm = match language {
            Language::Hpgl | Language::Camm(_) => return None,
            Language::Dmpl => return Some([end, (0.0, self.y_up_bottom_mm())]),
            Language::Gpgl => job.end_feed_mm.max(0.0),
            Language::Silhouette(_) => job.end_feed_mm,
        };
        Some([end, (-job.origin_right_mm, self.bounds_mm[3] + end_feed_mm)])
    }

    /// The head-up moves in `language`, media mm: [`Plan::opening_move`], [`Plan::travel`], then
    /// [`Plan::closing_move`].
    pub fn travel_in(&self, language: Language) -> Vec<[(f64, f64); 2]> {
        self.opening_move(language).into_iter().chain(self.travel.iter().copied()).chain(self.closing_move(language)).collect()
    }

    /// How far the head moves up in `language`, mm.
    pub fn travel_length_in(&self, language: Language) -> f64 {
        let length = |m: Option<[(f64, f64); 2]>| m.map_or(0.0, |[a, b]| dist(a, b));
        length(self.opening_move(language)) + self.travel_length_mm + length(self.closing_move(language))
    }

    /// The media `y` HP-GL and DMPL measure up from, mm: the media's length when the plan has it,
    /// else the lowest point the cut reaches.
    fn y_up_bottom_mm(&self) -> f64 {
        self.media_length_mm.unwrap_or(self.bounds_mm[3])
    }

    /// The HP-GL and DMPL job's `origin_down_mm`: craft-plotter puts the cut's lowest point that far
    /// above the device origin, which is that far up from [`Plan::y_up_bottom_mm`].
    fn y_up_origin_down_mm(&self) -> f64 {
        self.y_up_bottom_mm() - self.bounds_mm[3]
    }

    /// Seconds to cut the job in `language` when the head cuts and travels at `speed_mm_s`.
    pub fn estimated_seconds(&self, speed_mm_s: f64, language: Language) -> f64 {
        (self.cut_length_mm + self.travel_length_in(language)) / speed_mm_s
    }
}

/// Plans the cut of `nodes` (paint order) with `options`.
pub fn plan(nodes: &[&Node], options: &Options) -> Result<Plan, Error> {
    check_options(options)?;
    let limits = machine_limits(options)?;
    let layout = &options.layout;
    // The tolerance holds on the media: the design is flattened finer when it is scaled up.
    let tolerance_pt = options.tolerance_mm / (MM_PER_PT * layout.scale);
    let design = collect(nodes, tolerance_pt)?;
    let placed = match &options.print_and_cut {
        None => layout.place(&design.paths)?,
        Some(page) => on_page(&design.paths, page)?,
    };
    let start = match (options.language, options.print_and_cut, limits.media_length_mm) {
        (Language::Hpgl | Language::Dmpl, None, Some(length)) => (0.0, length),
        // HP-GL and DMPL measure up from the cut's bottom when no media length is set. Overcut
        // can change that bottom when an open path reverses, so only use it when it is fixed.
        (Language::Hpgl | Language::Dmpl, None, None) if options.overcut_mm == 0.0 => {
            (0.0, craft_plotter::find_bbox(&placed.paths).map_or(0.0, |(_, _, bottom, _)| bottom))
        }
        _ => (0.0, 0.0),
    };
    let mut warnings = design.warnings;
    let marks = options.print_and_cut.map(|p| p.marks);
    let (ox, oy) = marks.map_or((0.0, 0.0), |m| m.origin_mm());
    let overcut_box = |path: &craft_plotter::Path| craft_plotter::find_bbox(&[craft_plotter::overcut_path(path, options.overcut_mm)]);
    let fits_overcut = |(y0, x0, y1, x1): craft_plotter::BBoxMm| {
        let bounds = [x0 - ox, y0 - oy, x1 - ox, y1 - oy];
        // Across the media, each path rounds from the same origin as the whole cut.
        let round_x = |x| options.language.round_coordinate_mm(x) + ox;
        check_cut_bounds(&bounds, options, &limits).is_ok() && check_media(&[round_x(bounds[0]), y0, round_x(bounds[2]), y1], &limits).is_ok()
    };
    let (paths, partly) = if options.overcut_mm > 0.0 {
        order::order_fitting(placed.paths, start, |path| overcut_box(path).is_none_or(fits_overcut))
    } else {
        order(placed.paths, start)
    };
    let path_count = paths.len();
    check_toolpath_points(&paths, options)?;
    let tooling = &options.tooling;
    // Plain GP-GL writes the speed with the tool condition ([`gpgl_tool_commands`]), not as
    // craft-plotter writes it.
    let job_speed = if options.language == Language::Gpgl { None } else { tooling.speed };
    let mut job = craft_plotter::Job {
        operations: vec![craft_plotter::Operation {
            pen: tooling.tool.is_pen(),
            holder: 1,
            paths,
            settings: craft_plotter::ToolSettings {
                passes: options.passes,
                overcut_mm: options.overcut_mm,
                speed: job_speed,
                force: tooling.force,
                blade_offset_mm: tooling.blade_offset_mm.unwrap_or(craft_plotter::ToolSettings::default().blade_offset_mm),
                depth: tooling.depth,
                ..craft_plotter::ToolSettings::default()
            },
        }],
        registration: options.print_and_cut.map(|p| p.marks.registration()),
        ..craft_plotter::Job::default()
    };
    let mut prepared = job.prepare()?.ok_or(Error::NothingToCut)?;
    let feed_warning = match (options.language, limits.media_length_mm, marks) {
        (Language::Hpgl | Language::Dmpl, Some(length), None) if options.overcut_mm > 0.0 => {
            fit_overcut_feed(&mut job, &mut prepared, start, length, options, |path| {
                overcut_box(path).filter(|&bounds| fits_overcut(bounds)).map(|(top, _, bottom, _)| (top, bottom))
            })?
        }
        _ => None,
    };
    warnings.extend(partly.or(feed_warning).map(str::to_string));
    warnings.extend(worked_out(options));
    // The box of the toolpaths, overcut included: an overcut can reach past the laid-out paths.
    let (y0, x0, y1, x1) = prepared.bbox_mm;
    let bounds_mm = [x0, y0, x1, y1];
    check_cut_bounds(&bounds_mm, options, &limits)?;
    if marks.is_some_and(|m| m.system().is_roland()) {
        warnings.push(ROLAND_MARKS_UNVERIFIED.to_string());
    }
    // A print-and-cut job's toolpaths are measured from the marks' origin; the document sees them
    // where they lie on the page.
    let to_document = match marks {
        None => placed.to_document,
        Some(m) => placed.to_document * Affine::translate(m.origin_mm()),
    };
    let toolpaths: Vec<craft_plotter::Path> = prepared.operations.into_iter().flatten().collect();
    let (mut travel, mut at) = (Vec::with_capacity(toolpaths.len()), None);
    for path in &toolpaths {
        if let (Some(&first), Some(&last)) = (path.first(), path.last()) {
            if let Some(at) = at {
                travel.push([at, first]);
            }
            at = Some(last);
        }
    }
    let length = |p: &[(f64, f64)]| p.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>();
    let cut_length_mm = toolpaths.iter().map(|p| length(p)).sum();
    let travel_length_mm = travel.iter().map(|[a, b]| dist(*a, *b)).sum();
    Ok(Plan {
        job,
        language: options.language,
        two_holders: options.machine.is_some_and(|m| m.holders > 1),
        tooling: *tooling,
        speed_in_cm_s: options.machine.is_some_and(|m| m.conditions.is_some()),
        speed_in_tooling: options.language == Language::Gpgl,
        validated_force: match (options.language, options.machine, tooling.force) {
            (Language::Silhouette(generation), Some(_), Some(force)) => Some((generation, force)),
            _ => None,
        },
        to_document,
        toolpaths,
        travel,
        path_count,
        cut_length_mm,
        travel_length_mm,
        bounds_mm,
        media_width_mm: limits.media_width_mm,
        media_length_mm: limits.media_length_mm,
        cut_width_mm: limits.cut_width_mm,
        marks,
        warnings,
    })
}

/// Try other open-path directions only when the rounded feed coordinates of the first cut fail.
fn fit_overcut_feed(
    job: &mut craft_plotter::Job,
    prepared: &mut craft_plotter::Prepared,
    start: (f64, f64),
    length: f64,
    options: &Options,
    span: impl Fn(&craft_plotter::Path) -> Option<(f64, f64)>,
) -> Result<Option<&'static str>, Error> {
    let units = options.language.units_per_mm();
    let fits = |top, bottom| {
        rounded_feed_y(top, bottom, length, units) >= -EDGE_SLACK_MM && rounded_feed_y(bottom, bottom, length, units) <= length + EDGE_SLACK_MM
    };
    let (top, _, bottom, _) = prepared.bbox_mm;
    if fits(top, bottom) {
        return Ok(None);
    }
    let Some(operation) = job.operations.first_mut() else { return Ok(None) };
    if !operation.paths.iter().any(|path| path.len() > 2 && path.first() != path.last()) {
        return Ok(None);
    }
    let Some(directions) = order::fitting_feed_directions(&operation.paths, span, fits) else { return Ok(None) };
    let (paths, warning) = order::order_directions(std::mem::take(&mut operation.paths), start, &directions);
    check_toolpath_points(&paths, options)?;
    operation.paths = paths;
    *prepared = job.prepare()?.ok_or(Error::NothingToCut)?;
    Ok(warning)
}

/// An error when the toolpaths craft-plotter would make of `paths`, each pass and the overcut
/// counted, hold more than [`craft_plotter::MAX_POINTS`] points. Checked before they are made.
fn check_toolpath_points(paths: &[craft_plotter::Path], options: &Options) -> Result<(), Error> {
    let mut per_pass = 0usize;
    for path in paths.iter().filter(|p| p.len() >= 2) {
        per_pass += if options.overcut_mm > 0.0 { craft_plotter::overcut_path(path, options.overcut_mm).len() } else { path.len() };
        if per_pass.saturating_mul(usize::from(options.passes.max(1))) > craft_plotter::MAX_POINTS {
            return Err(Error::TooManyToolpathPoints);
        }
    }
    Ok(())
}

/// `paths` (document points) where they lie on the page of `page`, mm: the print-and-cut layout.
fn on_page(paths: &[Vec<kurbo::Point>], page: &PrintAndCut) -> Result<layout::Placed, Error> {
    let points: usize = paths.iter().map(Vec::len).sum();
    if points > craft_plotter::MAX_POINTS {
        return Err(Error::TooManyPoints);
    }
    let (x, y) = page.page_origin_pt;
    let to_media = Affine::scale(MM_PER_PT) * Affine::translate((-x, -y));
    let paths = paths.iter().map(|path| path.iter().map(|&p| to_media * p).map(|q| (q.x, q.y)).collect()).collect();
    Ok(layout::Placed { paths, to_document: to_media.inverse() })
}

/// The program that cuts `plan`, in its language, and any warnings added by the encoding.
///
/// HP-GL and DMPL are `y` up: their `y` is measured up from the media's bottom edge when the plan
/// has the media's length, else from the lowest point the cut reaches, and their `x` from the
/// media's left edge. GP-GL keeps the media's own axes, feed first. The Silhouette dialect announces
/// a cutting region of the media's size, or of the cut's reach with the job's origin offsets added
/// where the plan has no media size.
///
/// With registration marks, the region also reaches the printed marks, and the program searches for
/// them after the setup ([`wait_at_byte`]). CAMM-GL III with the Roland circles asks for the search
/// in its PJL header ([`camm_gl3`]).
///
/// An error when a coordinate, rounded to the language's units, falls outside the media. A
/// print-and-cut plan is refused in a language that does not search for its marks
/// ([`MarkSystem::searched_in`]): HP-GL, DMPL and plain GP-GL for every system.
pub fn program(plan: &Plan) -> Result<(Program, Vec<String>), Error> {
    if let Some(marks) = plan.marks.filter(|m| !m.system().searched_in(plan.language)) {
        return Err(Error::Invalid(format!(
            "{} registration marks need {}: {} does not search for them",
            marks.system().id(),
            marks.system().needs(),
            plan.language.name()
        )));
    }
    check_rounded_fit(plan)?;
    match plan.language {
        Language::Hpgl => hpgl(plan),
        Language::Camm(camm) => Ok((camm_gl3(plan, camm), Vec::new())),
        Language::Dmpl => {
            // DMPL measures `x` from the media's left edge, as HP-GL does: the job's offset across is
            // not written.
            let job = craft_plotter::Job { origin_down_mm: plan.y_up_origin_down_mm(), origin_right_mm: 0.0, ..plan.job.clone() };
            Ok((craft_plotter::dmpl::encode(&job)?, Vec::new()))
        }
        Language::Gpgl => {
            let mut program = craft_plotter::gpgl::encode(&plan.job)?;
            program.commands.splice(0..0, gpgl_tool_commands(plan).into_iter().map(craft_plotter::Command::Raw));
            Ok((program, Vec::new()))
        }
        Language::Silhouette(generation) => {
            let (area_right_mm, area_down_mm) = silhouette_area(plan)?;
            let setup = silhouette::Setup { generation, two_holders: plan.two_holders, area_down_mm, area_right_mm, ..silhouette::Setup::default() };
            // A plan made for plain GP-GL holds its speed in the tooling, not in the job. Operations
            // with no speed of their own take it, when it is a speed every Silhouette machine of
            // the generation accepts: a speed in cm/s, or one past that range, is refused.
            let inherited = plan.tooling.speed.filter(|_| plan.speed_in_tooling && plan.job.operations.iter().any(|o| o.settings.speed.is_none()));
            if let Some(speed) = inherited {
                let top = MACHINES
                    .iter()
                    .filter(|m| m.languages.contains(&Language::Silhouette(generation)))
                    .filter_map(|m| m.speed.as_ref().map(|r| *r.end()))
                    .min()
                    .unwrap_or(0);
                if plan.speed_in_cm_s || !(1..=top).contains(&speed) {
                    return Err(Error::Invalid(format!(
                        "the speed {speed} was planned for {}: plan the job for {} or give each operation its speed",
                        Language::Gpgl.name(),
                        plan.language.name()
                    )));
                }
            }
            // A machine-specific force applies only to the value and generation validated during
            // planning. Other forces must fit every machine of the target generation, regardless
            // of where the source language stores its speed.
            let strongest = silhouette_max_force(generation);
            let mut carried =
                plan.job.operations.iter().filter_map(|o| o.settings.force).filter(|force| plan.validated_force != Some((generation, *force)));
            if let Some(force) = carried.find(|f| !(1..=strongest).contains(f)) {
                return Err(Error::Invalid(format!("the force {force} is outside 1 to {strongest}, the forces {} takes", plan.language.name())));
            }
            let job = if inherited.is_some() {
                let mut job = plan.job.clone();
                for operation in &mut job.operations {
                    operation.settings.speed = operation.settings.speed.or(plan.tooling.speed);
                }
                std::borrow::Cow::Owned(job)
            } else {
                std::borrow::Cow::Borrowed(&plan.job)
            };
            Ok((silhouette::encode(&setup, &job)?, Vec::new()))
        }
    }
}

/// The commands plain GP-GL sets the tool up with before the moves, as the GP-GL command list
/// gives them: `J` selects the tool condition, `!` sets the speed and `*` the acceleration and the
/// force, the last two on the selected condition when one is given. A speed in cm/s is written as
/// 100 plus the cm/s.
fn gpgl_tool_commands(plan: &Plan) -> Vec<String> {
    let t = &plan.tooling;
    let on = t.condition.map_or_else(String::new, |n| format!(",{n}"));
    let mut commands = Vec::new();
    if let Some(n) = t.condition {
        commands.push(format!("J{n}"));
    }
    if let Some(speed) = t.speed {
        let l = if plan.speed_in_cm_s { speed + 100 } else { speed };
        commands.push(format!("!{l}{on}"));
    }
    if let (Some(a), Some(f)) = (t.acceleration, t.force) {
        commands.push(format!("*{a},{f}{on}"));
    }
    commands
}

/// The warning that the machine replaces the job's speed and acceleration with its own, when the
/// job sets a pair that the machine works out for itself.
fn worked_out(o: &Options) -> Option<String> {
    let (m, t) = (o.machine?, &o.tooling);
    let (from, acceleration) = m.conditions?.worked_out?;
    let speed = t.speed.filter(|&s| s >= from && t.acceleration == Some(acceleration) && o.language.sets_acceleration())?;
    Some(format!(
        "the {} works out its own speed and acceleration for a speed of {speed} cm/s with acceleration {acceleration}, instead of the values set",
        m.name
    ))
}

/// The bytes of [`program`], and its warnings.
pub fn encode(plan: &Plan) -> Result<(Vec<u8>, Vec<String>), Error> {
    program(plan).map(|(program, warnings)| (program.to_stream(), warnings))
}

/// For a program with a registration-mark search: how many bytes of its stream go to the machine
/// before it searches for the marks. A sender waits for the machine to report the marks found
/// before it sends the rest.
pub fn wait_at_byte(program: &Program) -> Option<usize> {
    program.registration_wait.map(|_| craft_plotter::stream(program.split_at_registration().0, program.framing).len())
}

/// The cutting region the Silhouette dialect announces, `(across, along the feed)` mm: the media's
/// size when the plan has it, else the cut's reach. craft-plotter adds the job's origin offsets to
/// every point, so the cut reaches that much farther. With registration marks the region taken from
/// the cut also reaches the printed marks, rounded out to the next 0.05 mm step. An error when a
/// media size given rounds to a step that ends short of the marks: the machine would not reach them.
fn silhouette_area(plan: &Plan) -> Result<(f64, f64), Error> {
    let cut = (plan.bounds_mm[2] + plan.job.origin_right_mm.max(0.0), plan.bounds_mm[3] + plan.job.origin_down_mm.max(0.0));
    let Some(m) = plan.marks else {
        return Ok((plan.media_width_mm.unwrap_or(cut.0), plan.media_length_mm.unwrap_or(cut.1)));
    };
    check_mark_region(&m, plan.media_width_mm, plan.media_length_mm)?;
    let extent = m.extent();
    let (ox, oy) = m.origin_mm();
    Ok((
        plan.media_width_mm.unwrap_or_else(|| region_step_out((cut.0 + ox).max(extent[2]))),
        plan.media_length_mm.unwrap_or_else(|| region_step_out((cut.1 + oy).max(extent[3]))),
    ))
}

/// `mm` rounded out to the next 0.05 mm step of the Silhouette cutting region.
fn region_step_out(mm: f64) -> f64 {
    ((mm * silhouette::SU_PER_MM - EDGE_SLACK_MM).ceil() / silhouette::SU_PER_MM).max(0.0)
}

/// An error when a media size given rounds to a Silhouette cutting region, in 0.05 mm steps, that
/// ends short of the printed marks `m`: the machine would not reach them.
fn check_mark_region(m: &Marks, media_width_mm: Option<f64>, media_length_mm: Option<f64>) -> Result<(), Error> {
    let extent = m.extent();
    let given = [(media_width_mm, extent[2], "width", "across"), (media_length_mm, extent[3], "length", "along the feed")];
    for (media, reach, name, way) in given {
        let Some(media) = media else { continue };
        let announced = silhouette::su(media) as f64 / silhouette::SU_PER_MM;
        if announced < reach - EDGE_SLACK_MM {
            return Err(Error::PastLimits(format!(
                "the registration marks reach {reach:.2} mm {way}, past the cutting region of {announced:.2} mm that the media's {name} of {media} mm rounds to in 0.05 mm steps: give a media {name} of at least {:.2} mm, or move the marks in",
                region_step_out(reach)
            )));
        }
    }
    Ok(())
}

/// An error when the plan's box, with each coordinate rounded as its language writes it, reaches
/// outside the media. HP-GL and DMPL round `y` measured up from the bottom edge [`hpgl`] and the
/// DMPL job use. Each coordinate is multiplied by the units to the millimeter and rounded, as the
/// writers do. GP-GL and the Silhouette dialect add the job's origin offsets to every point first,
/// as craft-plotter writes them; HP-GL and DMPL measure from the bottom edge instead. CAMM-GL III
/// without marks compares the cut's rounded height with the media's top edge, both measured up from
/// the cut's bottom and rounded as [`camm_gl3`] rounds them, and with the media's length.
/// A print-and-cut plan's coordinates are rounded from the marks' origin, then placed on the page.
pub fn check_rounded_fit(plan: &Plan) -> Result<(), Error> {
    let per_mm = plan.language.units_per_mm();
    let q = |mm| plan.language.round_coordinate_mm(mm);
    let (right, down) = match plan.language {
        Language::Hpgl | Language::Dmpl | Language::Camm(_) => (0.0, 0.0),
        Language::Gpgl | Language::Silhouette(_) => (plan.job.origin_right_mm, plan.job.origin_down_mm),
    };
    let [x0, y0, x1, y1] = plan.bounds_mm;
    let [x0, y0, x1, y1] = [x0 + right, y0 + down, x1 + right, y1 + down];
    let (top, bottom) = match plan.language {
        // Without the media's length, HP-GL and DMPL measure up from the cut's own bottom edge,
        // and only the width is checked.
        // `y` is rounded with the encoders' own operation order, which can round one step
        // differently from `from - y`.
        Language::Hpgl | Language::Dmpl => match plan.media_length_mm {
            Some(from) => {
                let cut_bottom = plan.bounds_mm[3];
                (rounded_feed_y(y0, cut_bottom, from, per_mm), rounded_feed_y(y1, cut_bottom, from, per_mm))
            }
            None => (y0, y1),
        },
        Language::Camm(_) if plan.marks.is_some() => (-q(-y0), -q(-y1)),
        // Unmarked CAMM-GL III measures up from the cut's own bottom edge: the top fits when its
        // rounded height is no more than the media's top edge rounded the same way, and the rounded
        // height is checked against the media's length too.
        Language::Camm(_) => (q(y1) - q(y1 - y0), y1.max(q(y1 - y0))),
        Language::Gpgl | Language::Silhouette(_) => (q(y0), q(y1)),
    };
    let (ox, oy) = plan.marks.map_or((0.0, 0.0), |m| m.origin_mm());
    let limits =
        Limits { media_width_mm: plan.media_width_mm, media_length_mm: plan.media_length_mm, cut_width_mm: plan.cut_width_mm, ..Limits::default() };
    check_media(&[q(x0) + ox, top + oy, q(x1) + ox, bottom + oy], &limits)
}

/// The media `y` of a written HP-GL or DMPL coordinate. The encoders subtract from the cut's
/// bottom before adding the job offset and rounding.
fn rounded_feed_y(y: f64, cut_bottom: f64, media_bottom: f64, per_mm: f64) -> f64 {
    let origin_down = media_bottom - cut_bottom;
    let units = ((cut_bottom - y + origin_down) * per_mm).round();
    media_bottom - units / per_mm
}

/// The plan's job as HP-GL, written by [`craft_plotter::hpgl::encode_with`]: `IN;` and `SP1;`, then
/// requested speed, force and blade offset as `VS`, `FS` and `FC`. The writer uses
/// `PUx,y;` to each path's start and `PDx,y,…;` along it, then `PU;` and `SP0;`, one command per
/// line, 40 units to the millimeter. `y` is measured up from [`Plan::y_up_bottom_mm`]: the cut's
/// lowest point, [`Plan::bounds_mm`]'s bottom, goes that far above the device origin. The job's
/// origin offsets are not used. A warning when a written coordinate is past 32,767 units.
fn hpgl(plan: &Plan) -> Result<(Program, Vec<String>), Error> {
    use craft_plotter::Command;
    const CLASSIC_RANGE: RangeInclusive<i64> = -32_768..=32_767;
    const PAST_CLASSIC_RANGE: &str =
        "the job has coordinates past 32,767 plotter units (about 819 mm) from the origin, which older HP-GL devices may not read";
    let job = craft_plotter::Job { origin_right_mm: 0.0, origin_down_mm: plan.y_up_origin_down_mm(), ..plan.job.clone() };
    let setup = craft_plotter::hpgl::Setup { blade_offset: plan.tooling.blade_offset_mm.is_some(), ..Default::default() };
    let program = craft_plotter::hpgl::encode_with(&setup, &job)?;
    // The coordinates of `PUx,y;` and `PDx,y,…;`, as written.
    let coordinates = |text: &str| {
        let list = text.strip_prefix("PU").or_else(|| text.strip_prefix("PD")).and_then(|t| t.strip_suffix(';')).unwrap_or("");
        list.split(',').filter_map(|n| n.parse::<i64>().ok()).collect::<Vec<_>>()
    };
    let past_classic_range = program.commands.iter().any(|c| match c {
        Command::Raw(text) => coordinates(text).iter().any(|n| !CLASSIC_RANGE.contains(n)),
        _ => false,
    });
    let warnings = if past_classic_range { vec![PAST_CLASSIC_RANGE.to_string()] } else { Vec::new() };
    Ok((program, warnings))
}

/// The line that leaves the language in use and resets PJL, before and after a job with marks.
const CAMM_UEL: &str = "\x1b%-12345X@PJL RESET";
/// The line after which a job with marks is read as CAMM-GL III.
const CAMM_ENTER: &str = "@PJL ENTER LANGUAGE = CAMMGL3";
/// The last line of a job with marks.
const CAMM_RESET: &str = "@PJL ENTER LANGUAGE = RESET";

/// The plan's toolpaths as CAMM-GL III for a Roland GX cutter: `IN;` and `PA;`, then `PUx,y;` to
/// each path's start and `PDx,y;` to each further point, then `PU;` and `!PG;`, each command on
/// its own CR LF line, 40 units to the millimeter. Without marks, a program for the GX-300 to
/// GX-640 starts with 64 semicolons. `x` is then measured from the media's left edge and `y` up from
/// the lowest point the cut reaches, so the cut starts at the origin set on the machine. No speed, force or blade offset
/// is written: they are set on the machine's panel.
///
/// With the Roland circles ([`MarkSystem::RolandThree`] or [`MarkSystem::RolandFour`]) the program
/// is wrapped in PJL with CR LF line endings: `ESC E` and `ESC %-12345X@PJL RESET`,
/// `@PJL DO CROPMARK 0,0,W,L,N;` with the distances between circle centers in device units
/// and the number of marks, then `@PJL ENTER LANGUAGE = CAMMGL3`,
/// then the program, then `ESC %-12345X@PJL RESET` and `@PJL ENTER LANGUAGE = RESET`. `x` and `y`
/// are then measured right and up from [`Marks::origin_mm`], the bottom-left corner of the square
/// around the bottom-left circle.
fn camm_gl3(plan: &Plan, camm: Camm) -> Program {
    use craft_plotter::{Command, Framing};
    // Framing::Newline ends each command with LF; the CR makes each line end in CR LF.
    let line = |command: String| Command::Raw(format!("{command}\r"));
    let marks = plan.marks.filter(|m| m.system().is_roland());
    // With marks the toolpaths are already measured from the marks' origin, `y` down.
    let bottom = if marks.is_some() { 0.0 } else { plan.bounds_mm[3] };
    let unit = |mm: f64| (mm * craft_plotter::hpgl::UNITS_PER_MM).round() as i64;
    let at = |&(x, y): &(f64, f64)| format!("{},{}", unit(x), unit(bottom - y));
    let padding = match camm {
        Camm::Gx24 => String::new(),
        Camm::GxPro => ";".repeat(64),
    };
    let mut commands = Vec::new();
    match marks {
        Some(m) => {
            let count = m.system().count();
            commands.push(line(format!("\x1bE{CAMM_UEL}")));
            commands.push(line(format!("@PJL DO CROPMARK 0,0,{},{},{count};", unit(m.width_mm()), unit(m.length_mm()))));
            commands.push(line(CAMM_ENTER.into()));
            commands.push(line("IN;".into()));
        }
        None => commands.push(line(format!("{padding}IN;"))),
    }
    commands.push(line("PA;".into()));
    for path in &plan.toolpaths {
        let Some((first, rest)) = path.split_first() else { continue };
        commands.push(line(format!("PU{};", at(first))));
        commands.extend(rest.iter().map(|p| line(format!("PD{};", at(p)))));
    }
    commands.push(line("PU;".into()));
    commands.push(line("!PG;".into()));
    if marks.is_some() {
        commands.push(line(CAMM_UEL.into()));
        commands.push(line(CAMM_RESET.into()));
    }
    Program { commands, framing: Framing::Newline, ..Program::default() }
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    (b.0 - a.0).hypot(b.1 - a.1)
}

fn check_options(o: &Options) -> Result<(), Error> {
    let invalid = |m: &str| Err(Error::Invalid(m.to_string()));
    if !TOLERANCE_MM.contains(&o.tolerance_mm) {
        return invalid("the curve tolerance must be from 0.005 to 1 mm");
    }
    if !PASSES.contains(&o.passes) {
        return invalid("passes must be from 1 to 10");
    }
    if !OVERCUT_MM.contains(&o.overcut_mm) {
        return invalid("the overcut must be from 0 to 2 mm");
    }
    o.layout.check()?;
    if o.print_and_cut.is_some() && o.layout != Layout::default() {
        return invalid("a job with registration marks cuts the art where it lies on the page: leave the layout settings out");
    }
    let l = &o.limits;
    for (v, name) in [(l.media_width_mm, "media width"), (l.media_length_mm, "media length")] {
        if v.is_some_and(|v| !MEDIA_MM.contains(&v)) {
            return Err(Error::Invalid(format!("the {name} must be from 1 to 100,000 mm")));
        }
    }
    if l.max_passes.is_some_and(|m| !PASSES.contains(&m)) {
        return invalid("the machine's most passes must be from 1 to 10");
    }
    if l.max_overcut_mm.is_some_and(|m| !OVERCUT_MM.contains(&m)) {
        return invalid("the machine's largest overcut must be from 0 to 2 mm");
    }
    if let Some(max) = l.max_passes.filter(|&m| o.passes > m) {
        return Err(Error::PastLimits(format!("{} passes is more than the machine takes ({max})", o.passes)));
    }
    if let Some(max) = l.max_overcut_mm.filter(|&m| o.overcut_mm > m) {
        return Err(Error::PastLimits(format!("an overcut of {} mm is more than the machine takes ({max} mm)", o.overcut_mm)));
    }
    check_tooling(o)
}

/// The strongest force every Silhouette machine of `generation` takes, in its own steps: the range
/// a force planned without a machine is held to.
fn silhouette_max_force(generation: Generation) -> u32 {
    MACHINES
        .iter()
        .filter(|m| m.languages.contains(&Language::Silhouette(generation)))
        .filter_map(|m| m.force.as_ref().map(|r| *r.end()))
        .min()
        .unwrap_or(0)
}

/// An error when the tooling sets what the language does not, or what the machine leaves to its
/// panel, or a value outside the range taken.
fn check_tooling(o: &Options) -> Result<(), Error> {
    let (t, language) = (&o.tooling, o.language);
    let name = language.name();
    if let Some(m) = o.machine {
        if m.languages.is_empty() {
            return Err(Error::Invalid(format!("no program is written for the {} yet: {}", m.name, m.notes)));
        }
        if !m.languages.contains(&language) {
            return Err(Error::Invalid(format!("the {} does not read {name}", m.name)));
        }
        if !m.tools.contains(&t.tool) {
            return Err(Error::Invalid(format!("the {} holds no {}", m.name, t.tool.name().to_lowercase())));
        }
    }
    let steps = |value: Option<u32>, what: &str, sets: bool, range: Option<&RangeInclusive<u32>>| -> Result<(), Error> {
        let Some(v) = value else { return Ok(()) };
        if !sets {
            return Err(Error::Invalid(format!("{name} sets no {what}: set it on the machine's panel")));
        }
        let range = match (o.machine, range) {
            (Some(m), None) => return Err(Error::Invalid(format!("the {} takes its {what} from its panel", m.name))),
            (_, Some(r)) => r.clone(),
            (None, None) => STEPS,
        };
        if !range.contains(&v) {
            return Err(Error::Invalid(format!("the {what} must be from {} to {}: {what} {v} was given", range.start(), range.end())));
        }
        Ok(())
    };
    steps(t.speed, "speed", language.sets_speed(), o.machine.and_then(|m| m.speed.as_ref()))?;
    let force_range = match (o.machine, language) {
        (None, Language::Silhouette(generation)) => Some(1..=silhouette_max_force(generation)),
        _ => o.machine.and_then(|m| m.force.clone()),
    };
    steps(t.force, "force", language.sets_force(), force_range.as_ref())?;
    let conditions = o.machine.and_then(|m| m.conditions);
    steps(t.acceleration, "acceleration", language.sets_acceleration(), conditions.map(|c| &c.acceleration))?;
    if let (Some(c), Some(m), Some(speed)) = (conditions, o.machine, t.speed)
        && !c.takes_speed(speed)
    {
        let speeds: Vec<String> = c.speeds.iter().map(u32::to_string).collect();
        return Err(Error::Invalid(format!("the {} takes no speed of {speed} cm/s: it takes {} cm/s", m.name, speeds.join(", "))));
    }
    if language.sets_acceleration() && t.force.is_some() != t.acceleration.is_some() {
        return Err(Error::Invalid(format!("{name} sets the force and the acceleration together: give both, or neither")));
    }
    if let Some(n) = t.condition {
        if !language.sets_condition() {
            return Err(Error::Invalid(format!("{name} selects no tool condition: select it on the machine's panel")));
        }
        let count = match (o.machine, conditions) {
            (_, Some(c)) => c.count,
            (Some(m), None) => return Err(Error::Invalid(format!("the {} has no tool conditions a program selects", m.name))),
            (None, None) => GPGL_CONDITIONS,
        };
        if !(1..=count).contains(&n) {
            return Err(Error::Invalid(format!("the tool condition must be from 1 to {count}")));
        }
    }
    if let Some(offset) = t.blade_offset_mm {
        if !language.sets_blade_offset() {
            return Err(Error::Invalid(format!("{name} sets no blade offset: set it on the machine's panel")));
        }
        if t.tool.is_pen() {
            return Err(Error::Invalid("a pen has no blade offset".to_string()));
        }
        if !BLADE_OFFSET_MM.contains(&offset) {
            return Err(Error::Invalid("the blade offset must be from 0 to 2 mm".to_string()));
        }
    }
    if let Some(depth) = t.depth {
        if !language.sets_depth() {
            return Err(Error::Invalid(format!("{name} sets no blade depth")));
        }
        let tool = t.tool.name().to_lowercase();
        let Some(range) = t.tool.depth() else {
            return Err(Error::Invalid(format!("the machine does not set the depth of the {tool}")));
        };
        if !range.contains(&depth) {
            return Err(Error::Invalid(format!("the depth of the {tool} must be from {} to {}", range.start(), range.end())));
        }
    }
    Ok(())
}

/// The limits the job is checked against: the given ones, with the machine's media size standing
/// in for a size left out. An error when a given size is past the machine's.
fn machine_limits(o: &Options) -> Result<Limits, Error> {
    let mut limits = o.limits;
    let Some(m) = o.machine else { return Ok(limits) };
    // A machine that loads wider media than it cuts takes that media, and its cut is checked
    // against the narrower width.
    let widths = [
        (&mut limits.media_width_mm, m.media_load_mm.or(m.media_width_mm), m.media_width_mm, "width"),
        (&mut limits.media_length_mm, m.media_length_mm, m.media_length_mm, "length"),
    ];
    for (given, most, default, what) in widths {
        match (*given, most) {
            (Some(v), Some(most)) if v > most + EDGE_SLACK_MM => {
                return Err(Error::PastLimits(format!("a media {what} of {v} mm is more than the {} takes ({most} mm)", m.name)));
            }
            (None, _) => *given = default,
            _ => {}
        }
    }
    if m.media_load_mm.is_some() {
        limits.cut_width_mm = m.media_width_mm;
    }
    Ok(limits)
}

/// Validate both candidate overcuts and the final prepared cut against the same boundaries.
fn check_cut_bounds(bounds_mm: &[f64; 4], options: &Options, limits: &Limits) -> Result<(), Error> {
    let [x0, y0, x1, y1] = *bounds_mm;
    match options.print_and_cut.map(|p| p.marks) {
        None => check_media(bounds_mm, limits)?,
        Some(marks) => {
            // The toolpaths are measured from the marks' origin: on the page they lie that far on.
            let (ox, oy) = marks.origin_mm();
            let on_page = [x0 + ox, y0 + oy, x1 + ox, y1 + oy];
            let inside = marks.inside();
            let slack = EDGE_SLACK_MM;
            if on_page[0] < inside[0] - slack || on_page[1] < inside[1] - slack || on_page[2] > inside[2] + slack || on_page[3] > inside[3] + slack {
                return Err(Error::PastLimits("the art to cut reaches outside the registration marks: keep it between the marks".into()));
            }
            // The machine reads the marks too: they and the art must fit the media.
            let extent = marks.extent();
            let reach = [on_page[0].min(extent[0]), on_page[1].min(extent[1]), on_page[2].max(extent[2]), on_page[3].max(extent[3])];
            check_media(&reach, limits)?;
            if matches!(options.language, Language::Silhouette(_)) {
                check_mark_region(&marks, limits.media_width_mm, limits.media_length_mm)?;
            }
        }
    }
    Ok(())
}

/// An error when the laid-out design reaches left of or above the media's top-left corner, or
/// past the media's width or length.
fn check_media(b: &[f64; 4], limits: &Limits) -> Result<(), Error> {
    let past = |m: &str| Err(Error::PastLimits(m.to_string()));
    if b[0] < -EDGE_SLACK_MM || b[1] < -EDGE_SLACK_MM {
        return past("the layout reaches left of or above the media's top-left corner: move it right or down");
    }
    if let Some(w) = limits.media_width_mm.filter(|&w| b[2] > w + EDGE_SLACK_MM) {
        return Err(Error::PastLimits(format!("the layout reaches {:.2} mm across, past the media's width of {w} mm", b[2])));
    }
    if let Some(w) = limits.cut_width_mm.filter(|&w| b[2] > w + EDGE_SLACK_MM) {
        return Err(Error::PastLimits(format!("the layout reaches {:.2} mm across, past the {w} mm the machine cuts across", b[2])));
    }
    if let Some(l) = limits.media_length_mm.filter(|&l| b[3] > l + EDGE_SLACK_MM) {
        return Err(Error::PastLimits(format!("the layout reaches {:.2} mm along the feed, past the media's length of {l} mm", b[3])));
    }
    Ok(())
}
