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
//! 4. The result is checked against [`Limits`] (media size, passes and overcut a machine takes),
//!    and becomes a [`craft_plotter::Job`]: one operation in tool holder 1.
//!
//! Media coordinates are millimeters, `x` right and `y` down from the media's top-left corner, as
//! craft-plotter takes them. [`Plan::to_document`] maps them back to document points, for drawing
//! the toolpaths over the art. [`encode`] and [`encode_silhouette`] write the program in a cutter
//! language.
//!
//! A print-and-cut job ([`PrintAndCut`]) cuts the art where it lies on the printed page instead of
//! laying it out, and measures from the page's [registration marks](marks): the job carries the
//! marks, and the Silhouette program has the machine search for them before it cuts.
//!
//! Nothing here reads or writes files or talks to a device.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod collect;
mod layout;
pub mod marks;
mod order;

#[cfg(test)]
mod tests;

pub use collect::{Design, collect, ignored_appearance};
pub use craft_plotter::gpgl::silhouette::Generation;
pub use layout::{Layout, Origin};
pub use marks::{MarkSystem, Marks};
pub use order::order;

use std::ops::RangeInclusive;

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
/// How far a laid-out point may lie outside the media before the layout is refused, mm: what
/// rounding leaves of a point placed on the edge.
const EDGE_SLACK_MM: f64 = 1e-6;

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
    /// The most passes the machine takes ([`PASSES`]).
    pub max_passes: Option<u8>,
    /// The largest overcut the machine takes, mm ([`OVERCUT_MM`]).
    pub max_overcut_mm: Option<f64>,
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

/// A cutter language [`encode`] writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    /// HP-GL (`IN`, `SP`, `PU`, `PD`), 40 units to the millimeter, y up.
    #[default]
    Hpgl,
    /// GP-GL (`M`, `D`), 0.1 mm steps, each command followed by ETX.
    Gpgl,
    /// The GP-GL dialect of Silhouette machines: a setup preamble, the registration-mark search
    /// when the job has marks, then the cut, in 0.05 mm steps ([`encode_silhouette`]).
    Silhouette,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::Hpgl, Self::Gpgl, Self::Silhouette];

    /// The `language` param value.
    pub fn id(self) -> &'static str {
        match self {
            Self::Hpgl => "hpgl",
            Self::Gpgl => "gpgl",
            Self::Silhouette => "silhouette",
        }
    }

    /// The language with id `s`, exactly.
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.id() == s)
    }

    /// The file extension a program in this language is saved with.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Hpgl => "plt",
            Self::Gpgl | Self::Silhouette => "gpgl",
        }
    }
}

/// A planned cut job.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The job craft-plotter encodes.
    pub job: craft_plotter::Job,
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
    /// The media's length when the job was given one ([`Limits::media_length_mm`]): HP-GL measures
    /// `y` up from it.
    pub media_length_mm: Option<f64>,
    /// The media's width when the job was given one ([`Limits::media_width_mm`]): [`encode`]
    /// checks the rounded coordinates against it.
    pub media_width_mm: Option<f64>,
    /// The registration marks of a print-and-cut job. Its toolpaths and bounds are measured from
    /// the first mark, as the machine measures them once it has found the marks.
    pub marks: Option<Marks>,
    /// What was left out or done only in part.
    pub warnings: Vec<String>,
}

/// A program [`encode`] or [`encode_silhouette`] wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    /// Warnings the encoding added.
    pub warnings: Vec<String>,
    /// For a job with registration marks: how many of [`Encoded::bytes`] go to the machine before
    /// it searches for the marks. A sender waits for the machine to report the marks found before
    /// it sends the rest.
    pub wait_at_byte: Option<usize>,
}

impl Plan {
    /// The head-up move `language` starts the job with, media mm: from the program's origin to the
    /// start of the first path. HP-GL's origin is the bottom-left corner that [`encode`] measures
    /// `y` up from; GP-GL's is the media's top-left corner, less the job's origin offsets, which
    /// craft-plotter adds to every point. The Silhouette dialect's origin is GP-GL's, and in a
    /// print-and-cut job it is the first registration mark, which the machine measures from once
    /// it has found the marks.
    pub fn opening_move(&self, language: Language) -> Option<[(f64, f64); 2]> {
        let first = *self.toolpaths.iter().find_map(|p| p.first())?;
        let job = &self.job;
        let origin = match language {
            Language::Hpgl => (0.0, self.hpgl_bottom_mm()),
            Language::Gpgl | Language::Silhouette => (-job.origin_right_mm, -job.origin_down_mm),
        };
        Some([origin, first])
    }

    /// The head-up move `language` ends the job with, media mm: GP-GL and its Silhouette dialect
    /// park the head below the cut at the left edge, as craft-plotter writes it. HP-GL lifts the
    /// head where the last path ends, so it has none.
    pub fn closing_move(&self, language: Language) -> Option<[(f64, f64); 2]> {
        let end = *self.toolpaths.iter().rev().find_map(|p| p.last())?;
        let job = &self.job;
        match language {
            Language::Hpgl => None,
            // craft-plotter parks at `right` 0 and the box's bottom plus the down offset and the end
            // feed, which GP-GL keeps from going negative.
            Language::Gpgl => Some([end, (-job.origin_right_mm, self.bounds_mm[3] + job.end_feed_mm.max(0.0))]),
            // The Silhouette dialect adds the end feed as it is.
            Language::Silhouette => Some([end, (-job.origin_right_mm, self.bounds_mm[3] + job.end_feed_mm)]),
        }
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

    /// The media `y` HP-GL measures up from, mm: the media's length when the plan has it, else the
    /// lowest point the cut reaches.
    fn hpgl_bottom_mm(&self) -> f64 {
        self.media_length_mm.unwrap_or(self.bounds_mm[3])
    }

    /// Seconds to cut the job in `language` when the head cuts and travels at `speed_mm_s`.
    pub fn estimated_seconds(&self, speed_mm_s: f64, language: Language) -> f64 {
        (self.cut_length_mm + self.travel_length_in(language)) / speed_mm_s
    }
}

/// Plans the cut of `nodes` (paint order) with `options`.
pub fn plan(nodes: &[&Node], options: &Options) -> Result<Plan, Error> {
    check_options(options)?;
    let layout = &options.layout;
    // The tolerance holds on the media: the design is flattened finer when it is scaled up.
    let tolerance_pt = options.tolerance_mm / (MM_PER_PT * layout.scale);
    let design = collect(nodes, tolerance_pt)?;
    let placed = match &options.print_and_cut {
        None => layout.place(&design.paths)?,
        Some(page) => on_page(&design.paths, page)?,
    };
    let mut warnings = design.warnings;
    let (paths, partly) = order(placed.paths);
    warnings.extend(partly.map(str::to_string));
    let path_count = paths.len();
    check_toolpath_points(&paths, options)?;
    let job = craft_plotter::Job {
        operations: vec![craft_plotter::Operation {
            holder: 1,
            paths,
            settings: craft_plotter::ToolSettings {
                passes: options.passes,
                overcut_mm: options.overcut_mm,
                ..craft_plotter::ToolSettings::default()
            },
            ..craft_plotter::Operation::default()
        }],
        registration: options.print_and_cut.map(|p| p.marks.registration()),
        ..craft_plotter::Job::default()
    };
    let prepared = job.prepare()?.ok_or(Error::NothingToCut)?;
    // The box of the toolpaths, overcut included: an overcut can reach past the laid-out paths.
    let (y0, x0, y1, x1) = prepared.bbox_mm;
    let bounds_mm = [x0, y0, x1, y1];
    let marks = options.print_and_cut.map(|p| p.marks);
    match marks {
        None => check_media(&bounds_mm, &options.limits)?,
        Some(marks) => {
            // The toolpaths are measured from the first mark: on the page they lie that far on.
            let (ox, oy) = marks.origin_mm;
            let on_page = [x0 + ox, y0 + oy, x1 + ox, y1 + oy];
            let inside = marks.inside();
            let slack = EDGE_SLACK_MM;
            if on_page[0] < inside[0] - slack || on_page[1] < inside[1] - slack || on_page[2] > inside[2] + slack || on_page[3] > inside[3] + slack {
                return Err(Error::PastLimits("the art to cut reaches outside the registration marks: keep it between the marks".into()));
            }
            // The machine reads the marks too: they and the art must fit the media.
            let extent = marks.extent();
            let reach = [on_page[0].min(extent[0]), on_page[1].min(extent[1]), on_page[2].max(extent[2]), on_page[3].max(extent[3])];
            check_media(&reach, &options.limits)?;
        }
    }
    // A print-and-cut job's toolpaths are measured from the first mark; the document sees them
    // where they lie on the page.
    let to_document = match marks {
        None => placed.to_document,
        Some(m) => placed.to_document * Affine::translate((m.origin_mm.0, m.origin_mm.1)),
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
        to_document,
        toolpaths,
        travel,
        path_count,
        cut_length_mm,
        travel_length_mm,
        bounds_mm,
        media_length_mm: options.limits.media_length_mm,
        media_width_mm: options.limits.media_width_mm,
        marks,
        warnings,
    })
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

/// The program `plan` cuts, in `language`, with any warnings added by the encoding. A Silhouette
/// program is written for a Cameo 4 line machine ([`encode_silhouette`] picks another).
///
/// HP-GL is `y` up: its `y` is measured up from the media's bottom edge when the plan has the
/// media's length, else from the lowest point the cut reaches, and its `x` from the media's left
/// edge. GP-GL keeps the media's own axes, feed first.
///
/// An error when a coordinate, rounded to the language's units, falls outside the media. A
/// print-and-cut plan is refused in HP-GL and plain GP-GL, which have no command that makes the
/// machine search for the marks.
pub fn encode(plan: &Plan, language: Language) -> Result<Encoded, Error> {
    let plain = |bytes, warnings| Encoded { bytes, warnings, wait_at_byte: None };
    if plan.marks.is_some() && language != Language::Silhouette {
        return Err(Error::Invalid(format!(
            "registration marks need the \"silhouette\" language: {} has no command that searches for the marks",
            language.id()
        )));
    }
    match language {
        Language::Hpgl => {
            check_rounded(plan, language)?;
            let (bytes, warnings) = hpgl(plan);
            Ok(plain(bytes, warnings))
        }
        Language::Gpgl => {
            check_rounded(plan, language)?;
            Ok(plain(craft_plotter::gpgl::encode(&plan.job)?.to_stream(), Vec::new()))
        }
        Language::Silhouette => encode_silhouette(plan, Generation::Cameo4),
    }
}

/// The program `plan` cuts in the GP-GL dialect of Silhouette machines of `generation`. The
/// cutting region it announces is the media's size when the plan has it, else the extent of the
/// cut and any registration marks on the page. With marks the program searches for them after
/// the setup, and [`Encoded::wait_at_byte`] says where. An error when a coordinate, rounded to
/// 0.05 mm, falls outside the media.
pub fn encode_silhouette(plan: &Plan, generation: Generation) -> Result<Encoded, Error> {
    use craft_plotter::gpgl::silhouette::{SU_PER_MM, Setup, encode};
    check_rounded(plan, Language::Silhouette)?;
    // The cut reaches as far as the encoder writes it, the job's origin offsets added.
    let (cut_right, cut_down) = (plan.bounds_mm[2] + plan.job.origin_right_mm, plan.bounds_mm[3] + plan.job.origin_down_mm);
    let (right, down) = match plan.marks {
        Some(m) => {
            let extent = m.extent();
            ((cut_right + m.origin_mm.0).max(extent[2]), (cut_down + m.origin_mm.1).max(extent[3]))
        }
        None => (cut_right.max(0.0), cut_down.max(0.0)),
    };
    // An extent taken from the cut and the marks is rounded out to the next 0.05 mm step, so the
    // region the encoder announces reaches all of it. A media size given is passed on as it is.
    let out = |mm: f64| ((mm * SU_PER_MM - EDGE_SLACK_MM).ceil() / SU_PER_MM).max(0.0);
    // The encoder rounds a media size given to the nearest 0.05 mm step. When that step ends short
    // of the printed marks, the machine does not reach them, and no step that reaches them fits on
    // the media.
    if let Some(m) = plan.marks {
        let extent = m.extent();
        let given = [(plan.media_width_mm, extent[2], "width", "across"), (plan.media_length_mm, extent[3], "length", "along the feed")];
        for (media, reach, name, way) in given {
            let Some(media) = media else { continue };
            let announced = craft_plotter::gpgl::silhouette::su(media) as f64 / SU_PER_MM;
            if announced < reach - EDGE_SLACK_MM {
                return Err(Error::PastLimits(format!(
                    "the registration marks reach {reach:.2} mm {way}, past the cutting region of {announced:.2} mm that the media's {name} of {media} mm rounds to in 0.05 mm steps: give a media {name} of at least {:.2} mm, or move the marks in",
                    out(reach)
                )));
            }
        }
    }
    let setup = Setup {
        generation,
        area_down_mm: plan.media_length_mm.unwrap_or_else(|| out(down)),
        area_right_mm: plan.media_width_mm.unwrap_or_else(|| out(right)),
        ..Setup::default()
    };
    let program = encode(&setup, &plan.job)?;
    let wait_at_byte = program.registration_wait.map(|_| craft_plotter::stream(program.split_at_registration().0, program.framing).len());
    Ok(Encoded { bytes: program.to_stream(), warnings: Vec::new(), wait_at_byte })
}

/// An error when the plan's box, with each coordinate rounded as `language` writes it, reaches
/// outside the media. HP-GL rounds `y` measured up from the bottom edge [`hpgl`] uses. GP-GL and
/// the Silhouette dialect round each coordinate with the job's origin offsets added. A
/// print-and-cut plan's coordinates are rounded from the first mark, then placed on the page.
fn check_rounded(plan: &Plan, language: Language) -> Result<(), Error> {
    let per_mm = match language {
        Language::Hpgl => craft_plotter::hpgl::UNITS_PER_MM,
        Language::Gpgl => craft_plotter::gpgl::UNITS_PER_MM,
        Language::Silhouette => craft_plotter::gpgl::silhouette::SU_PER_MM,
    };
    let (ox, oy) = plan.marks.map_or((0.0, 0.0), |m| m.origin_mm);
    let q = |mm: f64| (mm * per_mm).round() / per_mm;
    let [x0, y0, x1, y1] = plan.bounds_mm;
    let (left, top, right, bottom) = match language {
        // Without the media's length, HP-GL measures up from the cut's own bottom edge, and only
        // the width is checked.
        Language::Hpgl => match plan.media_length_mm {
            Some(from) => (q(x0), from - q(from - y0), q(x1), from - q(from - y1)),
            None => (q(x0), y0, q(x1), y1),
        },
        // craft-plotter adds the job's origin offsets to every point, then rounds it.
        Language::Gpgl | Language::Silhouette => {
            let (r, d) = (plan.job.origin_right_mm, plan.job.origin_down_mm);
            (q(x0 + r), q(y0 + d), q(x1 + r), q(y1 + d))
        }
    };
    let limits = Limits { media_width_mm: plan.media_width_mm, media_length_mm: plan.media_length_mm, ..Limits::default() };
    check_media(&[left + ox, top + oy, right + ox, bottom + oy], &limits)
}

/// The plan's toolpaths as HP-GL: `IN;` and `SP1;`, then `PUx,y;` to each path's start and
/// `PDx,y,…;` along it, then `PU;` and `SP0;`, one command per line, 40 units to the millimeter.
fn hpgl(plan: &Plan) -> (Vec<u8>, Vec<String>) {
    use craft_plotter::{Command, Framing, Program};
    const CLASSIC_RANGE: RangeInclusive<i64> = -32_768..=32_767;
    const PAST_CLASSIC_RANGE: &str =
        "the job has coordinates past 32,767 plotter units (about 819 mm) from the origin, which older HP-GL devices may not read";
    let bottom = plan.hpgl_bottom_mm();
    let unit = |mm: f64| (mm * craft_plotter::hpgl::UNITS_PER_MM).round() as i64;
    let mut past_classic_range = false;
    let mut at = |&(x, y): &(f64, f64)| {
        let (x, y) = (unit(x), unit(bottom - y));
        past_classic_range |= !CLASSIC_RANGE.contains(&x) || !CLASSIC_RANGE.contains(&y);
        format!("{x},{y}")
    };
    let mut commands = vec![Command::Raw("IN;".into()), Command::Raw("SP1;".into())];
    for path in &plan.toolpaths {
        let Some((first, rest)) = path.split_first() else { continue };
        commands.push(Command::Raw(format!("PU{};", at(first))));
        commands.push(Command::Raw(format!("PD{};", rest.iter().map(&mut at).collect::<Vec<_>>().join(","))));
    }
    commands.push(Command::Raw("PU;".into()));
    commands.push(Command::Raw("SP0;".into()));
    let warnings = if past_classic_range { vec![PAST_CLASSIC_RANGE.to_string()] } else { Vec::new() };
    (Program { commands, framing: Framing::Newline, ..Program::default() }.to_stream(), warnings)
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
    if let Some(l) = limits.media_length_mm.filter(|&l| b[3] > l + EDGE_SLACK_MM) {
        return Err(Error::PastLimits(format!("the layout reaches {:.2} mm along the feed, past the media's length of {l} mm", b[3])));
    }
    Ok(())
}
