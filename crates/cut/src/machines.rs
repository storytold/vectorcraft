//! The cutters and plotters a cut job can be set up for: each machine's languages, media size,
//! speed and force ranges and tools.
//!
//! The rows follow the machine table of storytold/stencilcraft (`crates/machine/machines.toml`,
//! Apache-2.0), which gives the source of each value. The speed and force ranges of the CAMEO 5
//! line and the Portrait 3 and 4 follow the machine profiles of OpenCutter
//! (<https://github.com/MortyNiners/opencutter>, `src/opencutter/machines/`), and the CAMEO 5 Alpha
//! rows Silhouette America's specifications of each machine. No row has been checked on the machine
//! itself ([`Machine::verified`]).

use std::ops::RangeInclusive;

use craft_plotter::gpgl::silhouette::Generation;

use crate::Language;

/// A tool a machine holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    /// A drag knife in a holder.
    Blade,
    /// A blade whose depth is set by turning its cap.
    Ratchet,
    /// A blade whose depth the machine sets.
    AutoBlade,
    /// A blade for thick media.
    DeepCut,
    /// A blade for card and kraft board.
    Kraft,
    /// A rolling blade for fabric.
    Rotary,
    /// A punch.
    Punch,
    /// A pen: no blade offset.
    Pen,
}

impl Tool {
    pub const ALL: [Self; 8] = [Self::Blade, Self::Ratchet, Self::AutoBlade, Self::DeepCut, Self::Kraft, Self::Rotary, Self::Punch, Self::Pen];

    /// The `tool` param value.
    pub fn id(self) -> &'static str {
        match self {
            Self::Blade => "blade",
            Self::Ratchet => "ratchet",
            Self::AutoBlade => "autoblade",
            Self::DeepCut => "deepCut",
            Self::Kraft => "kraft",
            Self::Rotary => "rotary",
            Self::Punch => "punch",
            Self::Pen => "pen",
        }
    }

    /// The tool with id `s`, exactly.
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == s)
    }

    /// The tool's English name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Blade => "Drag Blade",
            Self::Ratchet => "Ratchet Blade",
            Self::AutoBlade => "AutoBlade",
            Self::DeepCut => "Deep-Cut Blade",
            Self::Kraft => "Kraft Blade",
            Self::Rotary => "Rotary Blade",
            Self::Punch => "Punch",
            Self::Pen => "Pen",
        }
    }

    /// Whether the tool draws rather than cuts: a pen has no blade offset.
    pub fn is_pen(self) -> bool {
        self == Self::Pen
    }

    /// The blade depths a program may set for the tool, in the machine's own steps; `None`: the
    /// machine does not set its depth. Only the AutoBlade's depth is set by the machine; the
    /// deep-cut and Kraft blades, like the ratchet blade, are adjusted by hand
    /// (<https://silhouetteamerica.freshdesk.com/support/solutions/articles/35000206321-blade-maintenance>).
    pub fn depth(self) -> Option<RangeInclusive<u8>> {
        match self {
            Self::AutoBlade => Some(1..=10),
            Self::Blade | Self::Ratchet | Self::DeepCut | Self::Kraft | Self::Rotary | Self::Punch | Self::Pen => None,
        }
    }
}

/// A machine a cut job can be set up for.
#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    /// The `machine` param value.
    pub id: &'static str,
    /// The machine's name.
    pub name: &'static str,
    /// The languages it reads; the first is the one a job uses when none is given. Empty: no
    /// program is written for the machine yet, and a job for it is refused.
    pub languages: &'static [Language],
    /// The widest media it cuts across, mm; `None` when not published.
    pub media_width_mm: Option<f64>,
    /// The longest cut along the feed, mm; `None` when not published.
    pub media_length_mm: Option<f64>,
    /// The speeds a program may set, in the machine's own steps; `None`: set on the machine's panel.
    pub speed: Option<RangeInclusive<u32>>,
    /// The forces a program may set, in the machine's own steps; `None`: set on the machine's panel.
    pub force: Option<RangeInclusive<u32>>,
    /// The tool holders it has.
    pub holders: u8,
    /// The tools a job in tool holder 1 can use; the first is the one a job uses when none is given.
    pub tools: &'static [Tool],
    /// The USB vendor and product ids, where published.
    pub usb: Option<(u16, u16)>,
    /// Whether the row has been checked on the machine itself.
    pub verified: bool,
    /// What to set on the machine, or what is not known.
    pub notes: &'static str,
}

impl Machine {
    /// The language a job for this machine uses when none is given.
    pub fn default_language(&self) -> Language {
        self.languages.first().copied().unwrap_or_default()
    }

    /// The tool a job for this machine uses when none is given.
    pub fn default_tool(&self) -> Tool {
        self.tools.first().copied().unwrap_or(Tool::Blade)
    }
}

/// The machine with id `id`, exactly.
pub fn machine(id: &str) -> Option<&'static Machine> {
    MACHINES.iter().find(|m| m.id == id)
}

const HPGL_GPGL: &[Language] = &[Language::Hpgl, Language::Gpgl];
const GPGL: &[Language] = &[Language::Gpgl];
const HPGL: &[Language] = &[Language::Hpgl];
const LEGACY: &[Language] = &[Language::Silhouette(Generation::Legacy)];
const CAMEO3: &[Language] = &[Language::Silhouette(Generation::Cameo3)];
const CAMEO4: &[Language] = &[Language::Silhouette(Generation::Cameo4)];

const BLADE_PEN: &[Tool] = &[Tool::Blade, Tool::Pen];
const RATCHET_PEN: &[Tool] = &[Tool::Ratchet, Tool::Pen];
const AUTOBLADE_PEN: &[Tool] = &[Tool::AutoBlade, Tool::Pen];
const PORTRAIT3_TOOLS: &[Tool] = &[Tool::AutoBlade, Tool::Ratchet, Tool::Pen];
const CAMEO3_TOOLS: &[Tool] = &[Tool::AutoBlade, Tool::Ratchet, Tool::DeepCut, Tool::Pen];
const CAMEO4_TOOLS: &[Tool] = &[Tool::AutoBlade, Tool::Ratchet, Tool::DeepCut, Tool::Pen];

const GRAPHTEC_NOTES: &str =
    "Set the machine's command mode to the language chosen here (GP-GL with 0.1 mm steps). Force and speed are set on the machine's panel.";

/// A Graphtec cutting plotter of media width `width` mm.
const fn graphtec(id: &'static str, name: &'static str, width: f64) -> Machine {
    Machine {
        id,
        name,
        languages: HPGL_GPGL,
        media_width_mm: Some(width),
        media_length_mm: None,
        speed: None,
        force: None,
        holders: 1,
        tools: BLADE_PEN,
        usb: None,
        verified: false,
        notes: GRAPHTEC_NOTES,
    }
}

/// A Silhouette cutter.
#[allow(clippy::too_many_arguments)]
const fn silhouette(
    id: &'static str,
    name: &'static str,
    languages: &'static [Language],
    width: f64,
    length: f64,
    max_speed: u32,
    max_force: u32,
    holders: u8,
    tools: &'static [Tool],
    product: u16,
) -> Machine {
    Machine {
        id,
        name,
        languages,
        media_width_mm: Some(width),
        media_length_mm: Some(length),
        speed: Some(1..=max_speed),
        force: Some(1..=max_force),
        holders,
        tools,
        usb: Some((0x0b4d, product)),
        verified: false,
        notes: "",
    }
}

/// The USB vendor id of the CAMEO 5 Alpha line, which differs from the other Silhouette machines'.
const ALPHA_VENDOR: u16 = 0x3844;

const ALPHA_NOTES: &str = "Speed 1 to 30 is cm per second: the cutting speeds up to 300 mm/s in the published specifications. The faster sketch-pen speed is not set by the program.";

/// Every machine, generic ones first.
pub static MACHINES: [Machine; 25] = [
    Machine {
        id: "generic-hpgl",
        name: "Generic HP-GL cutter",
        languages: HPGL,
        media_width_mm: None,
        media_length_mm: None,
        speed: None,
        force: None,
        holders: 1,
        tools: BLADE_PEN,
        usb: None,
        verified: false,
        notes: "Most sign cutters read HP-GL. Force and speed are set on the machine's panel. Give the loaded media's size.",
    },
    Machine {
        id: "generic-gpgl",
        name: "Generic GP-GL cutter",
        languages: GPGL,
        media_width_mm: None,
        media_length_mm: None,
        speed: Some(1..=10),
        force: None,
        holders: 1,
        tools: BLADE_PEN,
        usb: None,
        verified: false,
        notes: "Any GP-GL cutter at 0.1 mm steps. Speed 1 to 10 is a share of the machine's top speed; force is set on its panel. Give the loaded media's size.",
    },
    graphtec("graphtec-ce6000-40", "Graphtec CE6000-40", 484.0),
    graphtec("graphtec-ce6000-60", "Graphtec CE6000-60", 712.0),
    graphtec("graphtec-ce6000-120", "Graphtec CE6000-120", 1346.0),
    graphtec("graphtec-ce7000-40", "Graphtec CE7000-40", 484.0),
    graphtec("graphtec-ce7000-60", "Graphtec CE7000-60", 712.0),
    graphtec("graphtec-ce7000-130", "Graphtec CE7000-130", 1372.0),
    graphtec("graphtec-ce7000-160", "Graphtec CE7000-160", 1626.0),
    silhouette("silhouette-portrait", "Silhouette Portrait", LEGACY, 206.0, 3000.0, 10, 33, 1, RATCHET_PEN, 0x1123),
    silhouette("silhouette-portrait-2", "Silhouette Portrait 2", LEGACY, 203.0, 3000.0, 10, 33, 1, AUTOBLADE_PEN, 0x1132),
    silhouette("silhouette-portrait-3", "Silhouette Portrait 3", CAMEO4, 203.0, 18290.0, 10, 33, 1, PORTRAIT3_TOOLS, 0x113a),
    silhouette("silhouette-portrait-4", "Silhouette Portrait 4", CAMEO4, 216.0, 18290.0, 10, 33, 1, PORTRAIT3_TOOLS, 0x113f),
    silhouette("silhouette-cameo", "Silhouette CAMEO", LEGACY, 304.0, 3000.0, 10, 33, 1, RATCHET_PEN, 0x1121),
    silhouette("silhouette-cameo-2", "Silhouette CAMEO 2", LEGACY, 304.0, 3000.0, 10, 33, 1, RATCHET_PEN, 0x112b),
    silhouette("silhouette-cameo-3", "Silhouette CAMEO 3", CAMEO3, 304.8, 3000.0, 10, 33, 2, CAMEO3_TOOLS, 0x112f),
    silhouette("silhouette-cameo-4", "Silhouette CAMEO 4", CAMEO4, 304.8, 3000.0, 30, 33, 2, CAMEO4_TOOLS, 0x1137),
    silhouette("silhouette-cameo-4-plus", "Silhouette CAMEO 4 Plus", CAMEO4, 372.0, 3000.0, 30, 33, 2, CAMEO4_TOOLS, 0x1138),
    silhouette("silhouette-cameo-4-pro", "Silhouette CAMEO 4 Pro", CAMEO4, 600.0, 3000.0, 30, 33, 2, CAMEO4_TOOLS, 0x1139),
    silhouette("silhouette-cameo-5", "Silhouette CAMEO 5", CAMEO4, 330.2, 3000.0, 30, 40, 2, CAMEO4_TOOLS, 0x1140),
    silhouette("silhouette-cameo-5-plus", "Silhouette CAMEO 5 Plus", CAMEO4, 372.0, 3000.0, 30, 40, 2, CAMEO4_TOOLS, 0x1141),
    silhouette("silhouette-cameo-pro-mk2", "Silhouette CAMEO Pro MK-II", CAMEO4, 609.6, 3000.0, 30, 40, 2, CAMEO4_TOOLS, 0x1146),
    Machine {
        usb: Some((ALPHA_VENDOR, 0x0001)),
        notes: ALPHA_NOTES,
        ..silhouette("silhouette-cameo-5-alpha", "Silhouette CAMEO 5 Alpha", CAMEO4, 304.8, 4877.0, 30, 40, 2, CAMEO4_TOOLS, 0)
    },
    Machine {
        usb: Some((ALPHA_VENDOR, 0x0002)),
        notes: ALPHA_NOTES,
        ..silhouette("silhouette-cameo-5-alpha-plus", "Silhouette CAMEO 5 Alpha Plus", CAMEO4, 370.8, 4877.0, 30, 40, 2, CAMEO4_TOOLS, 0)
    },
    Machine {
        id: "silhouette-curio-2",
        name: "Silhouette Curio 2",
        languages: &[],
        media_width_mm: None,
        media_length_mm: None,
        speed: None,
        force: None,
        holders: 2,
        tools: AUTOBLADE_PEN,
        usb: Some((0x0b4d, 0x113d)),
        verified: false,
        notes: "Listed by its USB ids only. No program is written for the Curio 2 yet: how it takes its bed's work area, tool height and media thickness is not known.",
    },
];
